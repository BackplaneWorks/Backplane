//! One thread that watches every memory scope (memscope.rs) for kernel memory kills. Linux only.
//!
//! The kernel says when something happened: a cgroup's `memory.events` (a kill, or the cap reached) and `cgroup.events` (its last process gone,
//! before systemd removes the scope), held open, wake an epoll (EPOLLPRI) when they change. The killed process is found right then: it is still
//! going down (SIGKILL pending, or its memory already taken away), or it is one of the processes of the last look that is not there any more. So a
//! look at the processes is needed only for their sizes, and is taken when the scope's memory moved since the last one (`MOVED`), as often as the
//! room left asks for (`pace`): once a second far from every limit, ten times a second near one (the scope's cap, the slice's, the machine's
//! memory), and at once when the scope says it reached its cap.
//!
//! A scope whose files cannot be held or listened to (no descriptor left, a kernel that refuses) is polled every `FAST` instead, `CLOSE` near a limit (`Scope::polled`),
//! and every scope is checked every `FULL` whatever the kernel said. Two descriptors for a scope, given back with it, and two for the thread.
//! A scope whose watch ends before the scope does is watched again, with a word in the log (memscope.rs `watch_k`).
use crate::memscope::{human, kills, ooms, scope_max, why, Big, Kill, Why};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const FAST: Duration = Duration::from_millis(100);
const SLOW: Duration = Duration::from_secs(1);
/// A scope that is polled, near a limit: one that dies is gone by the time its kill is seen, so its last look is all there is to know it by.
const CLOSE: Duration = Duration::from_millis(50);
/// Everything is looked at again after this long, moved or not.
const FULL: Duration = Duration::from_secs(10);
/// How fast memory is taken to fill at most, in bytes per second.
const RATE: u64 = 8 << 30;
/// A scope's memory has moved: by this much, and by 1/32 of what it was.
const MOVED: u64 = 4 << 20;
/// How long a kill waits to learn whether the watched process goes with it.
const SETTLE: Duration = Duration::from_millis(300);
const MISSED: u32 = 3;
/// A kill that no watched scope accounts for is laid to a scope that vanishes within two of these; a vanished one is noticed in a tenth of a second.
const WINDOW: Duration = Duration::from_secs(2);
/// The files of a scope that are listened to.
const HEARD: [&str; 2] = ["memory.events", "cgroup.events"];
/// The wake-up's own mark in the epoll.
const WAKE: u64 = u64::MAX;

struct New { dir: PathBuf, pid: u32, tx: UnboundedSender<Kill>, told: Arc<AtomicU64> }
struct Inbox { new: Mutex<Vec<New>>, wake: i32 }

/// Watches the scope at `dir` that `pid` runs in; the kills come out of the receiver, which ends with the scope. `told`: how many of the
/// scope's kills were said, kept by the caller, so a watch started again says none twice. Ended while the scope is `live`: start it again.
pub fn add(dir: PathBuf, pid: u32, told: &Arc<AtomicU64>) -> UnboundedReceiver<Kill> {
    static INBOX: OnceLock<Inbox> = OnceLock::new();
    static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
    let ib = INBOX.get_or_init(|| Inbox { new: Mutex::default(), wake: unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) } });
    let (tx, rx) = unbounded_channel();
    lock(&ib.new).push(New { dir, pid, tx, told: told.clone() });
    let mut t = lock(&THREAD);
    if t.as_ref().map_or(true, |t| t.is_finished()) { match std::thread::Builder::new().name("memwatch".into()).spawn(move || run(ib)) {
        Ok(h) => *t = Some(h),
        Err(e) => { eprintln!("memscope: no watcher thread ({e})"); lock(&ib.new).clear() } // their receivers end, so each is tried again
    } }
    drop(t);
    let one = 1u64; unsafe { libc::write(ib.wake, &one as *const u64 as *const libc::c_void, 8); }
    rx
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
/// Whether the scope still has processes, and counts its kills: its watch should not have ended.
pub fn live(dir: &Path) -> bool {
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    read("cgroup.events").lines().any(|l| l == "populated 1") && kills(&read("memory.events")).is_some()
}

fn run(ib: &'static Inbox) {
    let mut w = Watch::new(); let wake_ok = w.hear(ib.wake, WAKE, libc::EPOLLIN).is_ok();
    loop {
        let next = w.round(|w| { for n in std::mem::take(&mut *lock(&ib.new)) { w.add(n, Instant::now()); } });
        let mut ms = next.map_or(-1, |t| t.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000) as i32);
        if !wake_ok || ib.wake < 0 || w.ep < 0 { ms = if ms < 0 { 100 } else { ms.min(100) } } // no way to be woken: new scopes are looked for
        w.wait(ms);
        let mut n = 0u64; unsafe { libc::read(ib.wake, &mut n as *mut u64 as *mut libc::c_void, 8); }
    }
}

/// How long until the next look, with `room` bytes left before a limit.
fn pace(room: u64) -> Duration { Duration::from_millis((room as u128 * 1000 / RATE as u128).min(SLOW.as_millis()) as u64).clamp(FAST, SLOW) }

fn ago(now: Instant) -> Instant { now.checked_sub(FULL).unwrap_or(now) }

/// Reads kernel files (each made whole for one read), and counts the reads.
struct Io { buf: Vec<u8>, reads: u64, slice: Option<Counts> }
impl Io {
    fn one(&mut self, p: impl AsRef<Path>) -> std::io::Result<&str> {
        self.held(&std::fs::File::open(p)?)
    }
    fn held(&mut self, f: &std::fs::File) -> std::io::Result<&str> {
        self.reads += 1;
        let n = loop { match std::os::unix::fs::FileExt::read_at(f, &mut self.buf, 0) { Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue, r => break r? } };
        Ok(std::str::from_utf8(&self.buf[..n]).unwrap_or(""))
    }
    /// A slice's counts now.
    fn counts(&mut self, slice: &Path) -> Option<Counts> {
        let (kills, oom) = { let s = self.one(slice.join("memory.events")).ok()?; (kills(s)?, ooms(s).unwrap_or(0)) };
        Some(Counts { kills, oom, own: self.one(slice.join("memory.events.local")).ok().and_then(ooms).unwrap_or(0) })
    }
    fn num(&mut self, p: impl AsRef<Path>) -> Option<u64> { self.one(p).ok()?.trim().parse().ok() }
    /// The processes of a cgroup (a list as long as it is: read to its end).
    fn pids(&mut self, dir: &Path) -> Option<Vec<u32>> {
        let mut f = std::fs::File::open(dir.join("cgroup.procs")).ok()?; let mut s = Vec::new();
        loop { self.reads += 1; match f.read(&mut self.buf) { Ok(0) => break, Ok(n) => s.extend_from_slice(&self.buf[..n]), Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {} Err(_) => return None } }
        Some(String::from_utf8_lossy(&s).lines().filter_map(|l| l.trim().parse().ok()).collect())
    }
    fn proc(&mut self, pid: u32) -> Option<Proc> { Some(status(pid, self.one(format!("/proc/{pid}/status")).ok()?)) }
    fn alive(&mut self, pid: u32) -> bool { self.one(format!("/proc/{pid}/status")).is_ok_and(|s| !s.contains("\nState:\tZ")) }
}

/// A process as its status says it now. `dying`: killed or on its way out, its memory being taken away.
#[derive(Clone, Debug, PartialEq)]
struct Proc { big: Big, dying: bool }
fn status(pid: u32, st: &str) -> Proc {
    let of = |k: &str| st.lines().find_map(|l| l.strip_prefix(k)).map(str::trim);
    let rss = of("VmRSS:").and_then(|v| v.trim_end_matches("kB").trim().parse::<u64>().ok());
    let sig = |k| of(k).and_then(|v| u64::from_str_radix(v, 16).ok()).unwrap_or(0) & (1 << (libc::SIGKILL - 1)) != 0;
    // a zombie that is still listed is a main thread that ended before its others: not going down
    let dying = !of("State:").is_some_and(|s| s.starts_with('Z')) && (rss.is_none() || sig("SigPnd:") || sig("ShdPnd:"));
    Proc { big: Big { name: of("Name:").unwrap_or("").to_string(), pid, mb: rss.unwrap_or(0) >> 10 }, dying }
}

/// The processes `n` kills took, from the last look (`old`) and the processes now: the largest that are going down, then those
/// that are gone: all, when no more are gone than were killed, else the largest, and only when none is going down. Never one that goes on. `told`: those already said.
fn victims(old: &[Big], now: &[Proc], told: &[u32], n: usize) -> Vec<Big> {
    let was = |pid: u32| old.iter().find(|b| b.pid == pid).map_or(0, |b| b.mb);
    let mut v: Vec<Big> = now.iter().filter(|p| p.dying && !told.contains(&p.big.pid)).map(|p| Big { mb: p.big.mb.max(was(p.big.pid)), ..p.big.clone() }).collect();
    v.sort_by_key(|b| std::cmp::Reverse(b.mb)); v.truncate(n);
    let mut gone: Vec<Big> = old.iter().filter(|b| !told.contains(&b.pid) && !now.iter().any(|p| p.big.pid == b.pid)).cloned().collect();
    gone.sort_by_key(|b| std::cmp::Reverse(b.mb));
    if gone.len() > n - v.len() { gone.truncate(v.is_empty() as usize) } // more gone than killed: some ended by themselves
    v.extend(gone);
    v
}

/// What a slice counts: the kills in it, how often a cap in it was hit (its scopes' too), and how often its own was.
#[derive(Clone, Copy, Debug, Default)]
struct Counts { kills: u64, oom: u64, own: u64 }
/// How often the slice's own cap was hit while the scope was seen to be well.
#[derive(Clone, Copy)]
struct Base { at: Instant, own: u64 }

/// A limit several scopes share (the slice's cap; the machine's memory: `dir` None): the room under it, and when to look again.
struct Limit {
    dir: Option<PathBuf>, due: Instant, every: Duration, counts: Option<Counts>,
    /// The slice's kills, and hits of its scopes' own caps, that were seen in scopes watched no more.
    past: Seen,
    /// The slice's counts less what was seen in its scopes, at the lowest since each of two moments (`WINDOW` apart). A kill is in the slice's
    /// count a moment before it is seen in the scope's, never after: the lowest is what no watched scope can account for.
    low: Option<[(Instant, Seen); 2]>,
}
/// Kills, and hits of scopes' own caps.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Seen { kills: i64, caps: i64 }
impl Seen {
    fn less(self, o: Seen) -> Seen { Seen { kills: self.kills - o.kills, caps: self.caps - o.caps } }
    fn low(self, o: Seen) -> Seen { Seen { kills: self.kills.min(o.kills), caps: self.caps.min(o.caps) } }
}
impl Limit {
    fn has(&self, s: &Scope) -> bool { self.dir.is_some() && self.dir.as_deref() == s.dir.parent() }
    /// What of the slice's counts was not seen in a scope.
    fn unseen(&self, c: Counts, scopes: &[Scope]) -> Seen {
        let mut u = Seen { kills: c.kills as i64, caps: c.oom as i64 - c.own as i64 }.less(self.past);
        for s in scopes.iter().filter(|s| self.has(s)) { u = u.less(s.counted) } u
    }
    fn note(&mut self, now: Instant, u: Seen) {
        self.low = Some(match self.low { None => [(now, u); 2], Some([_, b]) if now.saturating_duration_since(b.0) >= WINDOW => [b, (now, u)], Some([a, b]) => [a, (b.0, b.1.low(u))] });
    }
    fn room(&self, io: &mut Io) -> Option<u64> {
        let Some(d) = &self.dir else {
            return io.one("/proc/meminfo").ok()?.lines().find_map(|l| l.strip_prefix("MemAvailable:")).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).map(|kb| kb << 10)
        };
        let max = io.num(d.join("memory.max"))?; let cur = io.num(d.join("memory.current"))?; let room = max.saturating_sub(cur);
        if pace(room) == SLOW { return Some(room) }
        // idle page cache fills any slice up to its cap; the kernel drops it before it kills
        let st = io.one(d.join("memory.stat")).ok()?;
        let of = |k: &str| st.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(' ')).and_then(|n| n.trim().parse::<u64>().ok()).unwrap_or(0);
        Some(room + of("inactive_file") + of("slab_reclaimable"))
    }
}

/// Kills waiting to be told: whether the watched process went with them is known a moment later. `more`: those beyond the ones found.
struct Pending { kills: Vec<(Option<Big>, Why)>, more: u64, until: Instant }
struct Scope {
    id: u64, dir: PathBuf, pid: u32, tx: UnboundedSender<Kill>, out: Arc<AtomicU64>,
    /// `HEARD`, held open and listened to; both or none (`polled`).
    ev: Option<[std::fs::File; 2]>,
    /// Kills found in a row that the kernel had not said.
    missed: u32,
    seen: u64, oom_seen: u64,
    /// What of that was seen since it is watched.
    counted: Seen,
    /// Gone before its counts were read (`Watch::settle_lost`).
    lost: bool,
    /// The older is a second old or more: what led to a kill is never in it.
    base: [Base; 2],
    cap: String, cap_b: u64,
    /// The processes at the last look, when that was, and the scope's memory then.
    procs: Vec<Big>, at: Instant, at_cur: u64,
    due: Instant, every: Duration, checked: Instant, pending: Option<Pending>, told: Vec<u32>, over: bool,
    #[cfg(test)] boom: bool,
}
impl Scope {
    fn polled(&self) -> bool { self.ev.is_none() }
    fn slice(&self) -> &Path { self.dir.parent().unwrap_or(&self.dir) }
    fn read_cap(&mut self, io: &mut Io) { if let Some(b) = io.num(self.dir.join("memory.max")) { if b != self.cap_b || self.cap.is_empty() { self.cap = human(b); self.cap_b = b } } else if self.cap.is_empty() { self.cap = scope_max() } }
    fn read<'a>(&self, io: &'a mut Io, i: usize) -> std::io::Result<&'a str> { match &self.ev { Some(f) => io.held(&f[i]), None => io.one(self.dir.join(HEARD[i])) } }

    /// Its counters, read now: a kill counted there that was not told is; the scope empty or gone ends the watch.
    fn check(&mut self, io: &mut Io, now: Instant) {
        #[cfg(test)] assert!(!std::mem::take(&mut self.boom), "a test's panic");
        self.checked = now;
        let empty = self.read(io, 1).is_ok_and(|s| s.lines().any(|l| l == "populated 0")); // read before the counts: nothing is killed after it
        let (k, o) = match self.read(io, 0) {
            Ok(s) => match kills(s) { Some(k) => (k, ooms(s).unwrap_or(0)), None => { self.over = true; return } },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ENODEV) => { self.lost = true; self.over = true; return }
            Err(_) => { self.ev = None; return } // no descriptor left, ...: looked at again, by its name
        };
        if k > self.seen { self.kill(io, now, k, o) }
        else if let Some(slice) = io.slice { if now.saturating_duration_since(self.base[1].at) >= SLOW { self.base = [self.base[1], Base { at: now, own: slice.own }] } }
        if empty { self.settle(io, now, true); self.over = true }
    }
    /// Its count of kills went up to `k`.
    fn kill(&mut self, io: &mut Io, now: Instant, k: u64, o: u64) {
        let n = k - self.seen; self.seen = k; self.counted.kills += n as i64; self.counted.caps += o.saturating_sub(self.oom_seen) as i64; let v = self.find(io, n as usize); self.read_cap(io);
        let own = io.counts(self.slice()).map_or(0, |c| c.own); let w = why((self.oom_seen, o), (self.base[0].own, own)); self.oom_seen = o;
        let p = self.pending.get_or_insert_with(|| Pending { kills: vec![], more: 0, until: now + SETTLE });
        p.more += n - v.len().max(1) as u64;
        if v.is_empty() { p.kills.push((None, w)) } else { p.kills.extend(v.into_iter().map(|b| (Some(b), w))) }
    }
    fn tell(&self, k: Kill) { if debug() { eprintln!("memscope: pid {}: killed {k:?}{}", self.pid, if self.polled() { " (polled)" } else { "" }) } let _ = self.tx.send(k); }
    /// The processes just killed. One that was never looked at has no size: what the others leave of the scope's memory.
    fn find(&mut self, io: &mut Io, n: usize) -> Vec<Big> {
        let pids = io.pids(&self.dir).unwrap_or_default(); let now: Vec<Proc> = pids.into_iter().filter_map(|p| io.proc(p)).collect();
        let mut v = victims(&self.procs, &now, &self.told, n);
        for b in &mut v {
            if b.mb == 0 {
                let cur = io.num(self.dir.join("memory.current")).unwrap_or(0).max(self.at_cur);
                b.mb = (cur >> 20).saturating_sub(now.iter().filter(|p| !p.dying).map(|p| p.big.mb).sum()).max(1);
            }
            self.told.push(b.pid);
        }
        let old = self.told.len().saturating_sub(16); self.told.drain(..old);
        v
    }
    /// Pending kills are told once the watched process is seen to be gone too (`whole`), or was given its time: the largest last (what keeps one keeps that).
    fn settle(&mut self, io: &mut Io, now: Instant, empty: bool) {
        let Some(mut p) = self.pending.take() else { return };
        for k in &mut p.kills { if k.0.is_none() { k.0 = self.find(io, 1).pop() } } // counted a moment before it was killed
        let whole = empty || p.kills.iter().any(|(b, _)| b.as_ref().is_some_and(|b| b.pid == self.pid)) || !io.alive(self.pid);
        if !whole && now < p.until { self.pending = Some(p); return }
        if p.more > 0 { eprintln!("memscope: pid {}: {} more killed for memory at the same moment, not known which", self.pid, p.more) }
        p.kills.sort_by_key(|(b, _)| b.as_ref().map_or(0, |b| b.mb));
        for (big, why) in p.kills { self.tell(Kill { big, cap: self.cap.clone(), cap_bytes: self.cap_b, why, whole }) }
        self.out.store(self.seen, Relaxed); self.at = ago(now); // its processes looked at again
    }
    /// Its processes of the last look that were not said to be killed, the largest first.
    fn left(&self) -> Vec<Big> { let mut v: Vec<Big> = self.procs.iter().filter(|b| !self.told.contains(&b.pid)).cloned().collect(); v.sort_by_key(|b| std::cmp::Reverse(b.mb)); v }
    /// A look at its processes. The counts are read after them: a process that is missing because it was killed is never taken for one that ended.
    fn sample(&mut self, io: &mut Io, now: Instant, cur: u64) {
        self.read_cap(io);
        let Some(pids) = io.pids(&self.dir) else { self.check(io, now); return };
        let (going, on): (Vec<Proc>, Vec<Proc>) = pids.into_iter().filter_map(|p| io.proc(p)).partition(|p| p.dying);
        let new: Vec<Big> = on.into_iter().map(|p| p.big).collect();
        // for a kill counted now: the old look with what this one adds to it
        self.procs.retain(|b| !new.iter().any(|n| n.pid == b.pid)); self.procs.extend(new.iter().cloned());
        for g in going { if !self.procs.iter().any(|b| b.pid == g.big.pid) { self.procs.push(g.big) } }
        self.check(io, now);
        if !self.over && self.pending.is_none() { self.procs = new; }
        self.at = now; self.at_cur = cur;
    }
    /// Its turn: the memory it uses, and its processes when that moved. Returns the room under its own cap.
    fn look(&mut self, io: &mut Io, now: Instant) -> u64 {
        let cur = io.num(self.dir.join("memory.current"));
        let c = cur.unwrap_or(0);
        if cur.is_none() || c.abs_diff(self.at_cur) >= MOVED.max(self.at_cur / 32) || now.saturating_duration_since(self.at) >= FULL { self.sample(io, now, c) }
        if self.cap_b > 0 { self.cap_b.saturating_sub(c) } else { u64::MAX }
    }
}

struct Watch {
    ep: i32, scopes: Vec<Scope>, limits: Vec<Limit>, io: Io,
    /// The scopes the kernel said something of since the last step.
    said: Vec<u64>, ids: u64,
    /// The scope in hand, for a panic to be laid to.
    cur: Option<usize>, refused: bool, #[cfg(test)] fake: bool,
}
impl Watch {
    fn new() -> Watch {
        Watch { ep: unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) }, scopes: vec![], limits: vec![], io: Io { buf: vec![0; 16 << 10], reads: 0, slice: None }, said: vec![], ids: 0, cur: None, refused: false,
            #[cfg(test)] fake: false }
    }
    fn hear(&self, fd: i32, mark: u64, what: i32) -> std::io::Result<()> {
        let mut e = libc::epoll_event { events: what as u32, u64: mark };
        if unsafe { libc::epoll_ctl(self.ep, libc::EPOLL_CTL_ADD, fd, &mut e) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    }
    fn drop_fd(ep: i32, fd: i32) { unsafe { libc::epoll_ctl(ep, libc::EPOLL_CTL_DEL, fd, std::ptr::null_mut()); } } // before it closes: a child between fork and exec holds a copy
    /// The files of a scope, held and listened to; None: the scope is polled.
    fn arm(&mut self, dir: &Path, id: u64) -> Option<[std::fs::File; 2]> {
        let r = (|| {
            let f = [std::fs::File::open(dir.join(HEARD[0]))?, std::fs::File::open(dir.join(HEARD[1]))?];
            #[cfg(test)] if self.fake { return Ok(f) }
            for x in &f { self.hear(x.as_raw_fd(), id, libc::EPOLLPRI)? }
            Ok::<_, std::io::Error>(f)
        })();
        match r {
            Ok(f) => Some(f),
            Err(e) => { if e.kind() != std::io::ErrorKind::NotFound && !std::mem::replace(&mut self.refused, true) { eprintln!("memscope: a scope's kill count cannot be listened to ({e}): polled instead") } None }
        }
    }
    fn add(&mut self, n: New, now: Instant) {
        self.ids += 1; let (id, seen) = (self.ids, n.told.load(Relaxed));
        let ev = self.arm(&n.dir, id); // before the first check: a kill is either counted by then or said
        for d in [None, n.dir.parent().map(Path::to_path_buf)] { if !self.limits.iter().any(|l| l.dir == d) { self.limits.push(Limit { dir: d, due: now, every: SLOW, counts: None, past: Seen::default(), low: None }) } }
        self.io.slice = n.dir.parent().and_then(|d| self.io.counts(d));
        let b = Base { at: now, own: self.io.slice.unwrap_or_default().own };
        self.scopes.push(Scope { id, dir: n.dir, pid: n.pid, tx: n.tx, out: n.told, ev, missed: 0, seen, oom_seen: 0, counted: Seen::default(), lost: false, base: [b; 2], cap: String::new(), cap_b: 0, procs: vec![], at: now, at_cur: 0,
            due: now, every: SLOW, checked: now, pending: None, told: vec![], over: false, #[cfg(test)] boom: false });
        if let Some(c) = self.io.slice { for i in 0..self.limits.len() { if self.limits[i].dir.as_deref() == self.scopes.last().and_then(|s| s.dir.parent()) { let u = self.limits[i].unseen(c, &self.scopes); self.limits[i].note(now, u) } } }
        self.cur = Some(self.scopes.len() - 1);
        let (s, io) = (self.scopes.last_mut().unwrap(), &mut self.io);
        let cur = io.num(s.dir.join("memory.current")).unwrap_or(0);
        s.sample(io, now, cur); // any kill counted there already is one to tell (a fast eater is killed before this first look)
        self.cur = None;
    }
    /// Until the kernel says something, or `ms` went by.
    fn wait(&mut self, ms: i32) {
        let mut e = [libc::epoll_event { events: 0, u64: 0 }; 64];
        let n = if self.ep < 0 { std::thread::sleep(Duration::from_millis(ms.max(0) as u64)); 0 } else { unsafe { libc::epoll_wait(self.ep, e.as_mut_ptr(), 64, ms) } };
        for x in &e[..n.max(0) as usize] { let id = x.u64; if id != WAKE && !self.said.contains(&id) { self.said.push(id) } } // more than 64: they are still there the next time
    }
    /// `first`, then a step. A panic costs the scope in hand its watch, not the others theirs: its receiver ends, and it is watched again (`add`).
    fn round(&mut self, first: impl FnOnce(&mut Watch)) -> Option<Instant> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { first(self); self.step(Instant::now()) })).unwrap_or_else(|_| {
            match self.cur.take() {
                Some(i) if i < self.scopes.len() => { let s = self.scopes.remove(i); eprintln!("memscope: pid {}: its memory watch failed", s.pid); if let Some(l) = self.limits.iter_mut().find(|l| l.has(&s)) { l.past.kills += s.counted.kills; l.past.caps += s.counted.caps } Self::close(self.ep, &s) }
                _ => { eprintln!("memscope: the memory watch failed: every scope's starts again"); for s in self.scopes.drain(..) { Self::close(self.ep, &s) } }
            }
            Some(Instant::now())
        })
    }
    fn close(ep: i32, s: &Scope) { for f in s.ev.iter().flatten() { Self::drop_fd(ep, f.as_raw_fd()) } }
    /// Scopes that went before their own counts were read. The slice's count went up by the kills in them, and by those seen in the other scopes: what
    /// is left over is theirs, and what else went up says why: a scope's own cap, the slice's, or neither (the machine).
    fn settle_lost(&mut self, now: Instant) {
        for li in 0..self.limits.len() {
            if !self.scopes.iter().any(|s| s.lost && self.limits[li].has(s)) { continue }
            let Some(d) = self.limits[li].dir.clone() else { continue };
            let mut c = self.io.counts(&d);
            for _ in 0..3 { // the others' counts, until none is killed meanwhile
                self.io.slice = c;
                for i in 0..self.scopes.len() { if !self.scopes[i].over && self.limits[li].has(&self.scopes[i]) { self.cur = Some(i); self.scopes[i].check(&mut self.io, now) } }
                self.cur = None; let again = self.io.counts(&d); let same = again.map(|c| c.kills) == c.map(|c| c.kills); c = again; if same { break }
            }
            let mut lost: Vec<usize> = (0..self.scopes.len()).filter(|i| self.scopes[*i].lost && self.limits[li].has(&self.scopes[*i])).collect();
            for &i in &lost { self.scopes[i].settle(&mut self.io, now, true) }
            let (Some(c), Some(low)) = (c, self.limits[li].low) else { continue };
            let l = &self.limits[li]; let up = l.unseen(c, &self.scopes).less(low[0].1.low(low[1].1)); let mut n = up.kills.max(0) as usize;
            lost.sort_by_key(|i| std::cmp::Reverse(self.scopes[*i].left().first().map_or(0, |b| b.mb)));
            let many = lost.len();
            for i in lost {
                let s = &mut self.scopes[i]; let mut v = s.left(); if n == 0 || v.is_empty() { continue }
                if v.len() > n { v.truncate(1) } // more were there than were killed: the largest
                let k = v.len(); n -= k; let more = if many == 1 { std::mem::take(&mut n) } else { 0 };
                let why = if up.caps > 0 { Why::Cap } else if c.own > s.base[0].own { Why::Shared } else { Why::Machine };
                s.seen += (k + more) as u64; s.counted.kills += (k + more) as i64;
                s.pending = Some(Pending { kills: v.into_iter().map(|b| (Some(b), why)).collect(), more: more as u64, until: now });
                s.settle(&mut self.io, now, true);
            }
            if n > 0 { eprintln!("memscope: {n} more killed for memory in scopes that are gone, not known in which"); self.limits[li].past.kills += n as i64 }
            self.limits[li].past.caps += up.caps.max(0);
        }
    }
    /// Everything that is to be done by `now`; returns when there is more to do (None: no scope).
    fn step(&mut self, now: Instant) -> Option<Instant> {
        let said = std::mem::take(&mut self.said); let io = &mut self.io; self.cur = None;
        // read before any scope's own counts: a kill seen in the slice's and not in the scope's came later
        if !self.scopes.is_empty() { for l in &mut self.limits { if let Some(d) = &l.dir { l.counts = io.counts(d); if let Some(c) = l.counts { let u = l.unseen(c, &self.scopes); l.note(now, u) } } } }
        let counts = |l: &[Limit], s: &Scope| l.iter().find(|l| l.dir.is_some() && l.dir.as_deref() == s.dir.parent()).and_then(|l| l.counts);
        for (i, s) in self.scopes.iter_mut().enumerate() {
            if !said.contains(&s.id) { continue }
            self.cur = Some(i); io.slice = counts(&self.limits, s); let seen = s.seen; s.check(io, now); if s.seen > seen { s.missed = 0 }
            // no kill: it reached its cap, so one may come; its processes are looked at now, unless that was just done (many of them: less often)
            if !s.over && s.pending.is_none() && now.saturating_duration_since(s.at) >= Duration::from_millis(s.procs.len() as u64).clamp(FAST / 5, FAST) { let c = io.num(s.dir.join("memory.current")).unwrap_or(s.at_cur); s.sample(io, now, c) }
        }
        self.cur = None;
        for l in &mut self.limits { if l.due <= now + FAST / 2 { l.every = l.room(io).map_or(SLOW, pace); l.due = now + l.every } }
        let mut arm = vec![];
        for (i, s) in self.scopes.iter_mut().enumerate() {
            if s.over { continue }
            self.cur = Some(i); io.slice = counts(&self.limits, s);
            if s.pending.is_some() { s.settle(io, now, false) }
            let every = self.limits.iter().filter(|l| l.dir.is_none() || l.dir.as_deref() == s.dir.parent()).map(|l| l.every).min().unwrap_or(SLOW);
            s.due = s.due.min(now + every); // the shared limit came near
            let seen = s.seen;
            if now.saturating_duration_since(s.checked) >= if s.polled() { s.every.min(FAST) * 9 / 10 } else { FULL } { s.check(io, now) }
            if !s.over && s.due <= now + CLOSE / 2 {
                let room = s.look(io, now); s.every = every.min(pace(room));
                if s.polled() { if s.every == FAST { s.every = CLOSE } arm.push(i) }
                s.due = now + s.every;
            }
            // one can fall between the wake-up and this read; a row of them, and this kernel does not say
            if s.seen > seen && !s.polled() { s.missed += 1; if s.missed == MISSED { eprintln!("memscope: pid {}: its kills are not said by the kernel: polled from now on", s.pid); Self::close(self.ep, s); s.ev = None } }
        }
        self.cur = None;
        for i in arm { if self.scopes[i].missed < MISSED { let (d, id) = (self.scopes[i].dir.clone(), self.scopes[i].id); self.scopes[i].ev = self.arm(&d, id) } }
        if self.scopes.iter().any(|s| s.lost) { self.settle_lost(now) }
        for s in self.scopes.iter().filter(|s| s.over) { if let Some(l) = self.limits.iter_mut().find(|l| l.has(s)) { l.past.kills += s.counted.kills; l.past.caps += s.counted.caps } }
        let ep = self.ep;
        self.scopes.retain(|s| {
            if s.over { Self::close(ep, s); if debug() { eprintln!("memscope: pid {}: scope over ({} kills)", s.pid, s.seen) } }
            !s.over
        });
        let scopes = &self.scopes; self.limits.retain(|l| scopes.iter().any(|s| l.dir.is_none() || l.dir.as_deref() == s.dir.parent()));
        self.scopes.iter().map(|s| {
            let mut t = s.due.min(s.checked + FULL);
            if s.polled() { t = t.min(now + s.every.min(FAST)) }
            if s.pending.is_some() { t = t.min(now + Duration::from_millis(25)) }
            t
        }).chain(self.limits.iter().map(|l| l.due)).min()
    }
}
impl Drop for Watch { fn drop(&mut self) { if self.ep >= 0 { unsafe { libc::close(self.ep); } } } }
fn debug() -> bool { static D: OnceLock<bool> = OnceLock::new(); *D.get_or_init(|| std::env::var_os("BACKPLANE_MEMSCOPE_DEBUG").is_some()) }

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::error::TryRecvError::{Disconnected, Empty};
    /// A slice of scopes made of plain files; their processes are real ones. `heard`: its scopes' files are held as a cgroup's are, and `say` is
    /// the kernel's word (a plain file has none); else the scopes are polled.
    struct Rig { d: crate::plat::tmp::TempDir, w: Watch, now: Instant, kids: Vec<std::process::Child>, told: Arc<AtomicU64> }
    const GB: u64 = 1 << 30;
    fn events(oom: u64, kill: u64) -> String { format!("low 0\nhigh 0\nmax 0\noom {oom}\noom_kill {kill}\noom_group_kill 0\n") }
    impl Rig {
        fn new(name: &str, heard: bool) -> Rig {
            let mut r = Rig { d: crate::plat::tmp::dir(&format!("memwatch-{name}")), w: Watch::new(), now: Instant::now(), kids: vec![], told: Arc::default() };
            r.w.fake = heard; r.slice(0, 0, 0); r.put("memory.max", &(64 * GB).to_string()); r.put("memory.current", &GB.to_string()); r
        }
        fn put(&self, f: &str, s: &str) { std::fs::write(self.d.join(f), s).unwrap() }
        fn slice(&self, kills: u64, oom: u64, own: u64) { self.put("memory.events", &events(oom, kills)); self.put("memory.events.local", &events(own, 0)) }
        fn kid(&mut self) -> u32 { let c = std::process::Command::new("sleep").arg("300").spawn().unwrap(); let p = c.id(); self.kids.push(c); p }
        fn procs(&self, s: &str, p: &[u32]) { self.put(&format!("{s}/cgroup.procs"), &p.iter().map(|p| format!("{p}\n")).collect::<String>()) }
        fn make(&self, s: &str, procs: &[u32], cap: u64) {
            std::fs::create_dir(self.d.join(s)).unwrap(); self.procs(s, procs);
            for (f, v) in [("memory.events", events(0, 0)), ("cgroup.events", "populated 1\nfrozen 0\n".into()), ("memory.max", cap.to_string()), ("memory.current", (100u64 << 20).to_string())] { self.put(&format!("{s}/{f}"), &v) }
        }
        fn watch(&mut self, s: &str, pid: u32) -> UnboundedReceiver<Kill> {
            let (tx, rx) = unbounded_channel(); self.told = Arc::default(); self.again(s, pid, tx); rx
        }
        fn again(&mut self, s: &str, pid: u32, tx: UnboundedSender<Kill>) {
            self.w.add(New { dir: self.d.join(s), pid, tx, told: self.told.clone() }, self.now);
            self.w.limits.retain(|l| l.dir.is_some()); // not this machine's own memory
        }
        fn scope(&mut self, s: &str, procs: &[u32], cap: u64) -> UnboundedReceiver<Kill> { self.make(s, procs, cap); self.watch(s, procs[0]) }
        fn say(&mut self, s: &str) { let d = self.d.join(s); for x in &self.w.scopes { if x.dir == d && !x.polled() { self.w.said.push(x.id) } } }
        fn run(&mut self, d: Duration) { let end = self.now + d; let mut n = 0; while let Some(t) = self.w.step(self.now) { if t > end { break } n += 1; assert!(n < 100_000, "spinning"); self.now = t.max(self.now + Duration::from_millis(1)); } self.now = end; self.w.step(end); }
        /// The scopes' files this process holds open.
        fn held(&self) -> usize { std::fs::read_dir("/proc/self/fd").unwrap().flatten().filter(|f| std::fs::read_link(f.path()).is_ok_and(|l| l.starts_with(&*self.d.join("")))).count() }
    }
    impl Drop for Rig { fn drop(&mut self) { for k in &mut self.kids { let _ = k.kill(); let _ = k.wait(); } } }
    fn pid(k: &Kill) -> u32 { k.big.as_ref().unwrap().pid }

    /// 20 scopes of 5 processes each at rest: the 100 ms loop read 9,600 times a second here (8 reads of each file, 80 x (scopes + processes)).
    #[test] fn scopes_at_rest_cost_a_read_a_second_each() {
        let mut r = Rig::new("rest", true); let me = std::process::id();
        let _rx: Vec<_> = (0..20).map(|i| r.scope(&format!("s{i}"), &[me; 5], 24 * GB)).collect();
        let r0 = r.w.io.reads; r.run(Duration::from_secs(20)); let n = (r.w.io.reads - r0) / 20;
        assert!(n >= 20, "each is looked at: {n} reads a second"); assert!(n <= 60, "{n} reads a second");
    }
    #[test] fn looks_come_faster_near_a_limit() {
        assert_eq!((pace(0), pace(500 << 20), pace(4 * GB), pace(u64::MAX)), (FAST, FAST, SLOW / 2, SLOW));
        let mut r = Rig::new("near", true); let me = std::process::id(); let _rx = r.scope("s", &[me], 24 * GB);
        let step = |r: &mut Rig| { let t = r.w.step(r.now).unwrap(); let d = t - r.now; r.now = t; d };
        for _ in 0..3 { step(&mut r); } assert!(step(&mut r) > SLOW / 2, "far from every limit");
        r.put("memory.current", &(64 * GB).to_string()); r.put("memory.stat", "anon 1\ninactive_file 34359738368\nslab_reclaimable 0\n");
        for _ in 0..4 { step(&mut r); } assert!(step(&mut r) > SLOW / 2, "a slice full of page cache is not near its cap");
        r.put("memory.stat", "anon 1\ninactive_file 1000\nslab_reclaimable 0\n");
        for _ in 0..4 { step(&mut r); } assert!(step(&mut r) <= FAST, "the slice is full: a small scope is looked at often too");
    }
    #[test] fn a_kill_is_told_once_with_the_process_that_died() {
        for heard in [true, false] {
            let mut r = Rig::new(&format!("kill{heard}"), heard); let (agent, small) = (r.kid(), r.kid()); let big = std::process::id(); // this test is larger than a sleep
            let mut rx = r.scope("s", &[agent, big, small], 24 * GB); let mut other = r.scope("o", &[agent], 24 * GB);
            r.run(Duration::from_secs(2)); assert!(rx.try_recv().is_err());
            r.put("s/memory.max", &(30 * GB).to_string()); // the cap raised while it runs
            r.procs("s", &[agent, big]); r.put("s/memory.events", &events(1, 1)); r.slice(1, 1, 0); r.say("s");
            if heard { r.w.step(r.now); assert!(r.w.scopes[0].pending.is_some(), "seen at once, not at the next look") }
            r.run(Duration::from_millis(500)); let k = rx.try_recv().expect("told");
            assert_eq!((pid(&k), k.big.as_ref().unwrap().name.as_str()), (small, "sleep"), "not the largest that goes on");
            assert_eq!((k.why, k.whole, k.cap_bytes), (Why::Cap, false, 30 * GB));
            // the shared cap: the slice's own count went up, not the scope's
            r.run(Duration::from_secs(30)); r.procs("s", &[agent]); r.slice(2, 2, 1); r.put("s/memory.events", &events(1, 2)); r.say("s");
            r.run(Duration::from_secs(30)); let k = rx.try_recv().expect("the second told"); assert_eq!((pid(&k), k.why), (big, Why::Shared));
            // long after that, the machine's: neither count goes up
            let c = r.kid(); r.procs("s", &[agent, c]); r.run(Duration::from_secs(30)); r.procs("s", &[agent]); r.slice(3, 2, 1); r.put("s/memory.events", &events(1, 3)); r.say("s");
            r.run(Duration::from_secs(30)); let k = rx.try_recv().expect("the third told"); assert_eq!((pid(&k), k.why), (c, Why::Machine));
            assert!(rx.try_recv().is_err() && other.try_recv().is_err(), "once, and only there");
        }
    }
    #[test] fn a_kill_that_empties_or_removes_the_scope_is_told_and_ends_the_watch() {
        for heard in [true, false] {
            let mut r = Rig::new(&format!("end{heard}"), heard); let (a, c) = (r.kid(), r.kid());
            let (mut empty, mut fine) = (r.scope("a", &[a], GB), r.scope("c", &[c], GB));
            r.run(Duration::from_secs(1));
            r.slice(1, 1, 0); // the slice's count, which every scope in it sees
            r.procs("a", &[]); r.put("a/memory.events", &events(1, 1)); r.put("a/cgroup.events", "populated 0\nfrozen 0\n"); r.say("a"); // still there
            r.procs("c", &[]); r.put("c/cgroup.events", "populated 0\nfrozen 0\n"); r.say("c"); // ended by itself
            r.run(FAST); let k = empty.try_recv().expect("told"); assert_eq!((pid(&k), k.why, k.whole), (a, Why::Cap, true));
            assert_eq!(empty.try_recv(), Err(Disconnected)); assert_eq!(fine.try_recv(), Err(Disconnected), "no kill, nothing said, though the slice counted one");
            assert!(!live(&r.d.join("a")));
            assert!(r.w.scopes.is_empty() && r.w.limits.is_empty() && r.w.step(r.now).is_none(), "nothing left to wake for"); assert_eq!(r.held(), 0);
        }
    }
    /// The scope is gone before its counts are read: the slice's say that it was a kill, and why.
    #[test] fn a_scope_gone_before_it_is_read_is_told_from_the_slices_counts() {
        // the slice's `oom` counts its scopes' caps and its own
        for (oom, own, why) in [(1, 1, Some(Why::Shared)), (1, 0, Some(Why::Cap)), (0, 0, Some(Why::Machine)), (0, 0, None)] {
            let mut r = Rig::new(&format!("gone{oom}{own}{}", why.is_some()), false); r.slice(7, 7, 7); let b = r.kid(); let mut rx = r.scope("b", &[b], GB);
            r.run(Duration::from_secs(5)); r.slice(8, 8, 8); r.run(Duration::from_secs(5)); // a kill elsewhere, long ago
            if why.is_some() { r.slice(9, 8 + oom, 8 + own) } std::fs::remove_dir_all(r.d.join("b")).unwrap(); r.run(FAST);
            match why { Some(w) => { let k = rx.try_recv().expect("told"); assert_eq!((pid(&k), k.why, k.whole), (b, w, true)) } None => {} }
            assert_eq!(rx.try_recv(), Err(Disconnected), "{why:?}: nothing more, and nothing for a scope that just ended");
        }
    }
    /// A scope ends by itself and is gone before it is read, in the moment another's process is killed: that kill is not laid to it.
    #[test] fn a_scope_that_is_gone_is_not_told_another_scopes_kill() {
        for first in [false, true] { // whether the other's was seen by then
            let mut r = Rig::new(&format!("others{first}"), true); let (a, b, x) = (r.kid(), r.kid(), r.kid()); let mut other = r.scope("o", &[a, x], GB); r.w.fake = false; let mut rx = r.scope("s", &[b], GB);
            r.run(Duration::from_secs(1)); r.procs("o", &[a]); r.slice(1, 1, 0); r.put("o/memory.events", &events(1, 1)); if first { r.say("o"); r.w.step(r.now); }
            std::fs::remove_dir_all(r.d.join("s")).unwrap(); r.run(Duration::from_millis(500));
            assert_eq!(rx.try_recv(), Err(Disconnected)); assert_eq!(pid(&other.try_recv().expect("told")), x); assert_eq!(other.try_recv(), Err(Empty));
            // and its kill does not hide the next one that is a gone scope's
            let c = r.kid(); let mut rx = r.scope("t", &[c], GB); r.run(SLOW); r.slice(2, 2, 0); std::fs::remove_dir_all(r.d.join("t")).unwrap(); r.run(FAST);
            let k = rx.try_recv().expect("told"); assert_eq!((pid(&k), k.why), (c, Why::Cap)); assert_eq!(rx.try_recv(), Err(Disconnected));
        }
    }
    /// All its processes killed at once, and the scope gone with them: each is told, the largest last; none that was told before.
    #[test] fn a_scope_killed_whole_and_gone_is_told_in_full() {
        let mut r = Rig::new("whole", false); let (a, b, c) = (r.kid(), r.kid(), r.kid()); let me = std::process::id(); let mut rx = r.scope("s", &[a, b, c, me], GB); r.run(Duration::from_secs(1));
        r.procs("s", &[a, b, me]); r.slice(1, 1, 0); r.put("s/memory.events", &events(1, 1)); r.run(Duration::from_millis(500)); assert_eq!(pid(&rx.try_recv().unwrap()), c);
        r.slice(4, 4, 0); std::fs::remove_dir_all(r.d.join("s")).unwrap(); r.run(FAST);
        let got: Vec<u32> = (0..3).map(|_| pid(&rx.try_recv().expect("told"))).collect(); assert_eq!(got[2], me, "the largest last"); assert!(got.contains(&a) && got.contains(&b)); assert_eq!(rx.try_recv(), Err(Disconnected));
    }
    /// Its kill is seen, and it is gone before that is told.
    #[test] fn a_scope_that_ends_while_its_kill_is_handled_is_told_once() {
        let mut r = Rig::new("during", false); let (a, b) = (r.kid(), r.kid()); let mut rx = r.scope("s", &[a, b], GB); r.run(Duration::from_secs(1));
        r.procs("s", &[a]); r.slice(1, 1, 0); r.put("s/memory.events", &events(1, 1)); r.run(FAST); assert_eq!(rx.try_recv(), Err(Empty), "waiting for the agent's own end");
        std::fs::remove_dir_all(r.d.join("s")).unwrap(); r.run(FAST);
        let k = rx.try_recv().expect("told"); assert_eq!((pid(&k), k.why, k.whole), (b, Why::Cap, true)); assert_eq!(rx.try_recv(), Err(Disconnected));
    }
    #[test] fn kills_close_together_are_each_told() {
        let mut r = Rig::new("two", true); let (a, b, c) = (r.kid(), r.kid(), r.kid()); let mut rx = r.scope("s", &[a, b, c], GB); r.run(Duration::from_secs(1));
        for (left, n) in [(vec![a, c], 1), (vec![a], 2)] { r.procs("s", &left); r.put("s/memory.events", &events(n, n)); r.say("s"); r.w.step(r.now); }
        r.run(Duration::from_secs(20)); let mut got = vec![pid(&rx.try_recv().unwrap()), pid(&rx.try_recv().unwrap())]; got.sort();
        assert_eq!(got, { let mut v = vec![b, c]; v.sort(); v }); assert_eq!(rx.try_recv(), Err(Empty));
        // in one wake-up, and only one of them to be found: the other is counted, and the log says so
        let d = r.kid(); r.procs("s", &[a, d]); r.run(Duration::from_secs(12)); r.procs("s", &[a]); r.put("s/memory.events", &events(4, 4)); r.say("s"); r.w.step(r.now);
        assert_eq!(r.w.scopes[0].pending.as_ref().unwrap().more, 1); r.run(Duration::from_secs(1)); assert_eq!(pid(&rx.try_recv().unwrap()), d); assert_eq!(rx.try_recv(), Err(Empty));
    }
    #[test] fn a_kill_before_the_first_look_is_told() {
        let mut r = Rig::new("first", true); let a = r.kid(); r.make("s", &[a], GB); r.put("s/memory.events", &events(1, 1));
        let mut rx = r.watch("s", a); r.run(Duration::from_millis(400));
        assert_eq!(rx.try_recv().expect("told").big, None, "nobody seen dying: no other process is blamed"); assert_eq!(rx.try_recv(), Err(Empty));
    }
    /// The watch is on the scope, not on its name: one made again under a name in use is another.
    #[test] fn a_name_used_again_is_another_scope() {
        let mut r = Rig::new("name", true); let (a, b) = (r.kid(), r.kid()); let mut old = r.scope("s", &[a], GB); r.run(Duration::from_secs(1));
        std::fs::remove_dir_all(r.d.join("s")).unwrap(); let mut new = r.scope("s", &[b], GB);
        r.put("s/memory.events", &events(1, 1)); r.say("s"); r.run(Duration::from_secs(1));
        assert!(new.try_recv().is_ok()); assert_eq!(old.try_recv(), Err(Empty), "not the old one's kill");
    }
    /// A panic in the watcher's thread: the others go on, and the scope it was in is watched again without a kill lost or said twice.
    #[test] fn a_panic_costs_no_scope_its_watch() {
        let mut r = Rig::new("panic", true); let (a, b, c) = (r.kid(), r.kid(), r.kid()); let mut other = r.scope("o", &[b], GB); let mut rx = r.scope("s", &[a, c], GB);
        r.put("s/memory.events", &events(1, 1)); r.procs("s", &[a]); r.say("s"); r.run(Duration::from_secs(1)); assert_eq!(pid(&rx.try_recv().unwrap()), c);
        r.w.scopes[1].boom = true; r.say("s"); r.put("s/memory.events", &events(2, 2)); assert!(r.w.round(|_| {}).is_some());
        assert_eq!(rx.try_recv(), Err(Disconnected)); assert!(live(&r.d.join("s")), "so memscope.rs starts it again"); assert_eq!(r.held(), 2);
        let (tx, mut rx) = unbounded_channel(); r.again("s", a, tx); r.run(Duration::from_secs(1)); assert!(rx.try_recv().is_ok(), "the kill it failed on"); assert_eq!(rx.try_recv(), Err(Empty), "the first is not said again");
        r.put("o/memory.events", &events(1, 1)); r.say("o"); r.run(Duration::from_secs(1)); assert!(other.try_recv().is_ok());
        r.w.round(|_| panic!("outside any scope")); assert_eq!((other.try_recv(), rx.try_recv(), r.held()), (Err(Disconnected), Err(Disconnected), 0), "every one ends, to be started again");
    }
    #[test] fn a_kernel_that_does_not_say_its_kills_is_polled() {
        let mut r = Rig::new("mute", true); let a = r.kid(); let mut rx = r.scope("s", &[a], GB); r.run(Duration::from_secs(1));
        for n in 1..=MISSED as u64 { assert!(!r.w.scopes[0].polled()); r.put("s/memory.events", &events(n, n)); r.run(FULL * 2); assert!(rx.try_recv().is_ok(), "told all the same") }
        assert!(r.w.scopes[0].polled()); assert_eq!(r.held(), 0); r.run(SLOW); r.put("s/memory.events", &events(9, 9)); r.run(FAST + SETTLE * 2); assert!(rx.try_recv().is_ok(), "soon");
    }
    #[test] fn scopes_give_back_their_files() {
        let mut r = Rig::new("churn", true); let me = std::process::id();
        let _rx: Vec<_> = (0..300).map(|i| r.scope(&format!("s{i}"), &[me], GB)).collect(); assert_eq!(r.held(), 600, "two each");
        for i in 0..300 { r.put(&format!("s{i}/cgroup.events"), "populated 0\n"); r.say(&format!("s{i}")) } r.w.step(r.now);
        assert_eq!((r.w.scopes.len(), r.held()), (0, 0));
        let mut rx = r.watch("never", me); r.w.step(r.now); assert!(rx.try_recv().is_err() && r.w.scopes.is_empty() && !live(&r.d.join("never")), "no cgroup files: nothing to watch");
    }
    /// The epoll itself, with something that has a priority event as a cgroup's file does: a socket's out-of-band byte.
    #[test] fn a_priority_event_wakes_the_watch_for_its_scope() {
        let mut w = Watch::new(); let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let a = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap(); let (b, _) = l.accept().unwrap();
        w.hear(b.as_raw_fd(), 5, libc::EPOLLPRI).unwrap(); w.wait(0); assert!(w.said.is_empty(), "quiet");
        assert_eq!(unsafe { libc::send(a.as_raw_fd(), b"x".as_ptr() as *const libc::c_void, 1, libc::MSG_OOB) }, 1); w.wait(5000); assert_eq!(w.said, [5]);
        w.said.clear(); Watch::drop_fd(w.ep, b.as_raw_fd()); w.wait(0); assert!(w.said.is_empty(), "given back");
        // (never on a disk: on a build box whose home was still FUSE, epoll took the test program itself, 1 Jan)
        let f = std::fs::File::open("/proc/self/status").unwrap(); assert!(w.hear(f.as_raw_fd(), 6, libc::EPOLLPRI).is_err(), "a file with no events is refused: its scope is polled");
    }
    #[test] fn a_process_going_down_is_seen_in_its_status() {
        let st = |state: &str, rss: &str, pnd: &str| format!("Name:\tpython3\nState:\t{state}\n{rss}SigPnd:\t0000000000000000\nShdPnd:\t{pnd}\n");
        let (rss, none, kill) = ("VmRSS:\t  409600 kB\n", "0000000000000000", "0000000000000100");
        assert!(!status(5, &st("R (running)", rss, none)).dying); assert!(status(5, &st("R (running)", rss, kill)).dying); assert!(status(5, &st("D (disk sleep)", "", none)).dying);
        assert!(!status(5, &st("Z (zombie)", "", none)).dying, "a main thread that ended before its others");
        assert_eq!(status(5, &st("R (running)", rss, kill)).big, Big { name: "python3".into(), pid: 5, mb: 400 });
        let b = |pid, mb| Big { name: "x".into(), pid, mb }; let old = [b(1, 900), b(2, 50), b(3, 70)]; let p = |pid, mb, dying| Proc { big: b(pid, mb), dying };
        assert_eq!(victims(&old, &[p(1, 900, false), p(2, 0, true)], &[], 1), [b(2, 50)], "going down before gone");
        assert_eq!(victims(&old, &[p(1, 900, false), p(2, 0, true), p(3, 60, true)], &[], 2), [b(3, 70), b(2, 50)], "two at once");
        assert_eq!(victims(&old, &[p(1, 900, false)], &[3], 1), [b(2, 50)], "each once");
        assert_eq!(victims(&old, &[p(1, 900, true)], &[], 3), [b(1, 900), b(3, 70), b(2, 50)], "three killed, and just those are gone or going");
        assert_eq!(victims(&old, &[p(1, 900, true)], &[], 2), [b(1, 900)], "two gone and one more killed: which is not known");
        assert_eq!(victims(&old, &old.clone().map(|big| Proc { big, dying: false }), &[], 1), [], "nobody that goes on");
    }
}
