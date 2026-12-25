//! One thread that watches every memory scope (memscope.rs) for kernel memory kills. Linux only.
//!
//! The kernel says when something happened: inotify on each scope's `memory.events` (a kill, or the cap reached) and `cgroup.events` (its last
//! process gone, before systemd removes the scope). The killed process is found right then: it is still going down (SIGKILL pending, or its memory
//! already taken away), or it is one of the processes of the last look that is not there any more. So a look at the processes is needed only for
//! their sizes, and is taken when the scope's memory moved since the last one (`MOVED`), as often as the room left asks for (`pace`): once a second
//! far from every limit, ten times a second near one (the scope's cap, the slice's, the machine's memory).
//!
//! Without inotify (no instance or watch left, a kernel that refuses it) a scope is polled every `FAST` instead (`Scope::polled`), and every scope
//! is checked every `FULL` whatever inotify said. Two file descriptors in all; none is held per scope.
use crate::memscope::{human, kills, ooms, scope_max, why, Big, Kill, Why};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const FAST: Duration = Duration::from_millis(100);
const SLOW: Duration = Duration::from_secs(1);
/// Everything is looked at again after this long, moved or not.
const FULL: Duration = Duration::from_secs(10);
/// How fast memory is taken to fill at most, in bytes per second.
const RATE: u64 = 8 << 30;
/// A scope's memory has moved: by this much, and by 1/32 of what it was.
const MOVED: u64 = 4 << 20;
/// How long a kill waits to learn whether the watched process goes with it.
const SETTLE: Duration = Duration::from_millis(300);

struct New { dir: PathBuf, pid: u32, tx: UnboundedSender<Kill> }
struct Inbox { new: Mutex<Vec<New>>, wake: i32 }

/// Watches the scope at `dir` that `pid` runs in; the kills come out of the receiver, which ends with the scope.
pub fn add(dir: PathBuf, pid: u32) -> UnboundedReceiver<Kill> {
    static INBOX: OnceLock<Inbox> = OnceLock::new();
    static STARTED: Mutex<bool> = Mutex::new(false);
    let ib = INBOX.get_or_init(|| Inbox { new: Mutex::default(), wake: unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) } });
    let (tx, rx) = unbounded_channel();
    ib.new.lock().unwrap_or_else(|e| e.into_inner()).push(New { dir, pid, tx });
    let mut on = STARTED.lock().unwrap_or_else(|e| e.into_inner());
    if !*on { match std::thread::Builder::new().name("memwatch".into()).spawn(move || run(ib)) { Ok(_) => *on = true, Err(e) => eprintln!("memscope: no watcher thread ({e}); tried again with the next scope") } }
    drop(on);
    let one = 1u64; unsafe { libc::write(ib.wake, &one as *const u64 as *const libc::c_void, 8); }
    rx
}

fn run(ib: &'static Inbox) {
    let mut w = Watch::new(true);
    loop {
        // a panic in one round must not end the watch for every scope
        let next = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for n in std::mem::take(&mut *ib.new.lock().unwrap_or_else(|e| e.into_inner())) { w.add(n, Instant::now()); }
            w.step(Instant::now())
        })).unwrap_or_else(|_| { std::thread::sleep(FAST); Some(Instant::now()) });
        let mut ms = next.map_or(-1, |t| t.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000) as i32);
        if ib.wake < 0 { ms = if ms < 0 { 100 } else { ms.min(100) } } // no eventfd: new scopes are looked for
        let mut fds = [libc::pollfd { fd: ib.wake, events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: w.ino, events: libc::POLLIN, revents: 0 }]; // a negative fd is skipped
        unsafe { libc::poll(fds.as_mut_ptr(), 2, ms); }
        if fds[0].revents != 0 { let mut n = 0u64; unsafe { libc::read(ib.wake, &mut n as *mut u64 as *mut libc::c_void, 8); } }
    }
}

/// How long until the next look, with `room` bytes left before a limit.
fn pace(room: u64) -> Duration { Duration::from_millis((room as u128 * 1000 / RATE as u128).min(SLOW.as_millis()) as u64).clamp(FAST, SLOW) }

fn ago(now: Instant) -> Instant { now.checked_sub(FULL).unwrap_or(now) }

/// Reads kernel files (each made whole for one read), and counts the reads.
struct Io { buf: Vec<u8>, reads: u64 }
impl Io {
    fn one(&mut self, p: impl AsRef<Path>) -> std::io::Result<&str> {
        let mut f = std::fs::File::open(p)?; self.reads += 1;
        let n = loop { match f.read(&mut self.buf) { Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue, r => break r? } };
        Ok(std::str::from_utf8(&self.buf[..n]).unwrap_or(""))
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

/// The process a kill took, from the last look (`old`) and the processes now: the largest that is going down, else the largest that is gone.
/// Never one that goes on. `told`: those already said.
fn victim(old: &[Big], now: &[Proc], told: &[u32]) -> Option<Big> {
    let was = |pid: u32| old.iter().find(|b| b.pid == pid).map_or(0, |b| b.mb);
    now.iter().filter(|p| p.dying && !told.contains(&p.big.pid)).map(|p| Big { mb: p.big.mb.max(was(p.big.pid)), ..p.big.clone() }).max_by_key(|b| b.mb)
        .or_else(|| old.iter().filter(|b| !told.contains(&b.pid) && !now.iter().any(|p| p.big.pid == b.pid)).max_by_key(|b| b.mb).cloned())
}

/// A limit several scopes share (the slice's cap; the machine's memory: `dir` None): the room under it, and when to look again.
struct Limit { dir: Option<PathBuf>, due: Instant, every: Duration }
impl Limit {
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

/// A kill waiting to be told: whether the watched process went with it is known a moment later.
struct Pending { big: Option<Big>, why: Why, until: Instant }
struct Scope {
    dir: PathBuf, pid: u32, tx: UnboundedSender<Kill>, wds: [i32; 2],
    seen: u64, oom_seen: u64, slice0: Option<u64>, slice_oom0: u64,
    cap: String, cap_b: u64,
    /// The processes at the last look, when that was, and the scope's memory then.
    procs: Vec<Big>, at: Instant, at_cur: u64,
    due: Instant, checked: Instant, pending: Option<Pending>,
    /// One killed while another was still pending.
    held: Option<Big>,
    told: Vec<u32>, over: bool,
}
impl Scope {
    fn polled(&self) -> bool { self.wds.iter().any(|w| *w < 0) }
    fn slice(&self, f: &str) -> PathBuf { self.dir.parent().unwrap_or(&self.dir).join(f) }
    fn slice_oom(&self, io: &mut Io) -> u64 { io.one(self.slice("memory.events.local")).ok().and_then(ooms).unwrap_or(0) }
    fn read_cap(&mut self, io: &mut Io) { if let Some(b) = io.num(self.dir.join("memory.max")) { if b != self.cap_b || self.cap.is_empty() { self.cap = human(b); self.cap_b = b } } else if self.cap.is_empty() { self.cap = scope_max() } }

    /// Its counters, read now: a kill counted there that was not told is; the scope empty or gone ends the watch.
    fn check(&mut self, io: &mut Io, now: Instant) {
        self.checked = now;
        let empty = io.one(self.dir.join("cgroup.events")).is_ok_and(|s| s.lines().any(|l| l == "populated 0")); // read before the counts: nothing is killed after it
        let (k, o) = match io.one(self.dir.join("memory.events")) {
            Ok(s) => match kills(s) { Some(k) => (k, ooms(s).unwrap_or(0)), None => { self.over = true; return } },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ENODEV) => { self.gone(io); return }
            Err(_) => return, // no file descriptor left, ...: looked at again
        };
        if k > self.seen { self.kill(io, now, k, o) }
        if empty {
            self.settle(io, now, true);
            if k > self.seen { self.kill(io, now, k, o); self.settle(io, now, true) }
            self.over = true;
        }
    }
    /// Its count of kills went up to `k`.
    fn kill(&mut self, io: &mut Io, now: Instant, k: u64, o: u64) {
        let v = self.find(io);
        if self.pending.is_some() { if v.as_ref().map_or(0, |b| b.mb) >= self.held.as_ref().map_or(0, |b| b.mb) { self.held = v.or(self.held.take()) } return }
        self.seen = k; self.read_cap(io);
        let so = self.slice_oom(io); let w = why((self.oom_seen, o), (self.slice_oom0, so)); self.oom_seen = o;
        let big = self.held.take().or(v); if let Some(b) = &big { self.tell_once(b.pid) }
        self.pending = Some(Pending { big, why: w, until: now + SETTLE });
    }
    fn tell(&self, k: Kill) { if debug() { eprintln!("memscope: pid {}: killed {k:?}{}", self.pid, if self.polled() { " (polled)" } else { "" }) } let _ = self.tx.send(k); }
    fn tell_once(&mut self, pid: u32) { self.told.push(pid); if self.told.len() > 8 { self.told.remove(0); } }
    /// The process just killed. One that was never looked at has no size: what the others leave of the scope's memory.
    fn find(&mut self, io: &mut Io) -> Option<Big> {
        let pids = io.pids(&self.dir).unwrap_or_default(); let now: Vec<Proc> = pids.into_iter().filter_map(|p| io.proc(p)).collect();
        let mut v = victim(&self.procs, &now, &self.told)?;
        if v.mb == 0 {
            let cur = io.num(self.dir.join("memory.current")).unwrap_or(0).max(self.at_cur);
            v.mb = (cur >> 20).saturating_sub(now.iter().filter(|p| !p.dying).map(|p| p.big.mb).sum()).max(1);
        }
        Some(v)
    }
    /// A pending kill is told once the watched process is seen to be gone too (`whole`), or was given its time.
    fn settle(&mut self, io: &mut Io, now: Instant, empty: bool) {
        let Some(mut p) = self.pending.take() else { return };
        if p.big.is_none() { p.big = self.find(io); if let Some(b) = &p.big { self.tell_once(b.pid) } } // counted a moment before it was killed
        let whole = empty || p.big.as_ref().is_some_and(|b| b.pid == self.pid) || !io.alive(self.pid);
        if whole || now >= p.until { self.tell(Kill { big: p.big, cap: self.cap.clone(), cap_bytes: self.cap_b, why: p.why, whole }); self.checked = ago(now); self.at = self.checked } // its count and its processes read again: one killed meanwhile
        else { self.pending = Some(p) }
    }
    /// The scope went before its own counts were read. Its last process killed: the slice's (hierarchical) count went up by that kill.
    fn gone(&mut self, io: &mut Io) {
        self.over = true;
        if self.pending.is_some() { self.settle(io, Instant::now(), true); return }
        let big = self.procs.iter().max_by_key(|b| b.mb).cloned(); let now = io.one(self.slice("memory.events")).ok().and_then(kills);
        if self.seen == 0 && now.zip(self.slice0).is_some_and(|(n, t)| n > t) && big.is_some() {
            // its own counts went with it: the slice's own cap, or near the scope's cap at the last look, or the machine
            let near = self.cap_b > 0 && big.as_ref().is_some_and(|b| (b.mb << 20) * 10 >= self.cap_b * 8);
            let w = if self.slice_oom(io) > self.slice_oom0 { Why::Shared } else if near { Why::Cap } else { Why::Machine };
            self.tell(Kill { big, cap: self.cap.clone(), cap_bytes: self.cap_b, why: w, whole: true });
        }
    }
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

struct Watch { ino: i32, want_ino: bool, scopes: Vec<Scope>, limits: Vec<Limit>, io: Io }
impl Watch {
    fn new(want_ino: bool) -> Watch { Watch { ino: -1, want_ino, scopes: vec![], limits: vec![], io: Io { buf: vec![0; 16 << 10], reads: 0 } } }
    fn open(&mut self) { if self.want_ino && self.ino < 0 { self.ino = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) } } }
    /// Both watches of a scope, or as many as there are (-1: none, the scope is polled).
    fn arm(&mut self, dir: &Path, wds: &mut [i32; 2]) {
        self.open(); if self.ino < 0 { return }
        for (wd, f) in wds.iter_mut().zip(["memory.events", "cgroup.events"]) {
            use std::os::unix::ffi::OsStrExt;
            if *wd < 0 { if let Ok(p) = std::ffi::CString::new(dir.join(f).as_os_str().as_bytes()) { *wd = unsafe { libc::inotify_add_watch(self.ino, p.as_ptr(), libc::IN_MODIFY) } } }
        }
    }
    fn add(&mut self, n: New, now: Instant) {
        let mut wds = [-1, -1]; self.arm(&n.dir, &mut wds); // before the first check: a kill is either counted by then or said
        let mut s = Scope { dir: n.dir, pid: n.pid, tx: n.tx, wds, seen: 0, oom_seen: 0, slice0: None, slice_oom0: 0, cap: String::new(), cap_b: 0, procs: vec![], at: now, at_cur: 0,
            due: now, checked: now, pending: None, held: None, told: vec![], over: false };
        s.slice0 = self.io.one(s.slice("memory.events")).ok().and_then(kills); s.slice_oom0 = s.slice_oom(&mut self.io);
        for d in [None, s.dir.parent().map(Path::to_path_buf)] { if !self.limits.iter().any(|l| l.dir == d) { self.limits.push(Limit { dir: d, due: now, every: SLOW }) } }
        let cur = self.io.num(s.dir.join("memory.current")).unwrap_or(0);
        s.sample(&mut self.io, now, cur); // any kill counted there already is one to tell (a fast eater is killed before this first look)
        self.scopes.push(s);
    }
    /// The watches that said something since the last step; None: some were lost, so any may have.
    fn said(&self) -> Option<Vec<i32>> {
        let mut out = vec![]; let mut lost = false;
        #[repr(align(8))] struct B([u8; 4096]);
        let mut b = B([0; 4096]);
        while self.ino >= 0 {
            let n = unsafe { libc::read(self.ino, b.0.as_mut_ptr() as *mut libc::c_void, b.0.len()) };
            if n <= 0 { break }
            let (mut i, h) = (0usize, std::mem::size_of::<libc::inotify_event>());
            while i + h <= n as usize {
                let e = unsafe { std::ptr::read_unaligned(b.0.as_ptr().add(i) as *const libc::inotify_event) };
                if e.mask & libc::IN_Q_OVERFLOW != 0 { lost = true } else if !out.contains(&e.wd) { out.push(e.wd) }
                i += h + e.len as usize;
            }
        }
        (!lost).then_some(out)
    }
    /// Everything that is to be done by `now`; returns when there is more to do (None: no scope).
    fn step(&mut self, now: Instant) -> Option<Instant> {
        let said = self.said(); let io = &mut self.io;
        for s in &mut self.scopes {
            if !said.as_ref().map_or(true, |v| s.wds.iter().any(|w| v.contains(w))) { continue }
            s.check(io, now);
            // no kill: it reached its cap, so one may come
            if !s.over && s.pending.is_none() && now.saturating_duration_since(s.at) >= FAST { let c = io.num(s.dir.join("memory.current")).unwrap_or(s.at_cur); s.sample(io, now, c) }
        }
        for l in &mut self.limits { if l.due <= now + FAST / 2 { l.every = l.room(io).map_or(SLOW, pace); l.due = now + l.every } }
        let mut arm = vec![];
        for (i, s) in self.scopes.iter_mut().enumerate() {
            if s.over { continue }
            if s.pending.is_some() { s.settle(io, now, false) }
            let every = self.limits.iter().filter(|l| l.dir.is_none() || l.dir.as_deref() == s.dir.parent()).map(|l| l.every).min().unwrap_or(SLOW);
            s.due = s.due.min(now + every); // the shared limit came near
            if now.saturating_duration_since(s.checked) >= if s.polled() { FAST * 9 / 10 } else { FULL } { s.check(io, now) }
            if !s.over && s.due <= now + FAST / 2 { let room = s.look(io, now); s.due = now + every.min(pace(room)); if s.polled() { arm.push(i) } }
        }
        for i in arm { let (d, mut w) = (self.scopes[i].dir.clone(), self.scopes[i].wds); self.arm(&d, &mut w); self.scopes[i].wds = w }
        let ino = self.ino;
        self.scopes.retain(|s| {
            // the kernel keeps a removed cgroup's file for as long as it is watched
            if s.over { for w in s.wds { if w >= 0 { unsafe { libc::inotify_rm_watch(ino, w); } } } if debug() { eprintln!("memscope: pid {}: scope over ({} kills)", s.pid, s.seen) } }
            !s.over
        });
        let scopes = &self.scopes; self.limits.retain(|l| scopes.iter().any(|s| l.dir.is_none() || l.dir.as_deref() == s.dir.parent()));
        self.scopes.iter().map(|s| {
            let mut t = s.due.min(s.checked + FULL);
            if s.polled() { t = t.min(now + FAST) }
            if s.pending.is_some() { t = t.min(now + Duration::from_millis(25)) }
            t
        }).chain(self.limits.iter().map(|l| l.due)).min()
    }
}
impl Drop for Watch { fn drop(&mut self) { if self.ino >= 0 { unsafe { libc::close(self.ino); } } } }
fn debug() -> bool { static D: OnceLock<bool> = OnceLock::new(); *D.get_or_init(|| std::env::var_os("BACKPLANE_MEMSCOPE_DEBUG").is_some()) }

#[cfg(test)]
mod tests {
    use super::*;
    /// A slice of scopes made of plain files (inotify says a write to them as it does a kernel's change); their processes are real ones.
    struct Rig { d: crate::plat::tmp::TempDir, w: Watch, now: Instant, kids: Vec<std::process::Child> }
    const GB: u64 = 1 << 30;
    fn events(oom: u64, kill: u64) -> String { format!("low 0\nhigh 0\nmax 0\noom {oom}\noom_kill {kill}\noom_group_kill 0\n") }
    impl Rig {
        fn new(name: &str, ino: bool) -> Rig {
            let mut r = Rig { d: crate::plat::tmp::dir(&format!("memwatch-{name}")), w: Watch::new(ino), now: Instant::now(), kids: vec![] };
            r.put("memory.events", &events(0, 0)); r.put("memory.events.local", &events(0, 0)); r.put("memory.max", &(64 * GB).to_string()); r.put("memory.current", &GB.to_string());
            for _ in 0..40 { r.w.open(); if !ino || r.w.ino >= 0 { break } std::thread::sleep(Duration::from_millis(50)); } r
        }
        /// This machine has no inotify instance left (128 a user, and agents take many): the scopes are polled, and a test of the watched way says so.
        fn refused(&self) -> bool { if self.w.ino < 0 { eprintln!("memwatch: no inotify instance left here: not tested") } self.w.ino < 0 }
        fn put(&self, f: &str, s: &str) { std::fs::write(self.d.join(f), s).unwrap() }
        fn kid(&mut self) -> u32 { let c = std::process::Command::new("sleep").arg("300").spawn().unwrap(); let p = c.id(); self.kids.push(c); p }
        fn procs(&self, s: &str, p: &[u32]) { self.put(&format!("{s}/cgroup.procs"), &p.iter().map(|p| format!("{p}\n")).collect::<String>()) }
        fn scope(&mut self, s: &str, procs: &[u32], cap: u64) -> UnboundedReceiver<Kill> {
            std::fs::create_dir(self.d.join(s)).unwrap(); self.procs(s, procs);
            for (f, v) in [("memory.events", events(0, 0)), ("cgroup.events", "populated 1\nfrozen 0\n".into()), ("memory.max", cap.to_string()), ("memory.current", (100u64 << 20).to_string())] { self.put(&format!("{s}/{f}"), &v) }
            let (tx, rx) = unbounded_channel(); self.w.add(New { dir: self.d.join(s), pid: procs[0], tx }, self.now);
            self.w.limits.retain(|l| l.dir.is_some()); // not this machine's own memory
            rx
        }
        fn run(&mut self, d: Duration) { let end = self.now + d; while let Some(t) = self.w.step(self.now) { if t > end { break } assert!(t > self.now || self.w.scopes.iter().any(|s| s.checked < self.now), "no spinning"); self.now = t.max(self.now + Duration::from_millis(1)); } self.now = end; self.w.step(end); }
        fn watches(&self) -> usize { std::fs::read_to_string(format!("/proc/self/fdinfo/{}", self.w.ino)).unwrap().lines().filter(|l| l.starts_with("inotify wd:")).count() }
    }
    impl Drop for Rig { fn drop(&mut self) { for k in &mut self.kids { let _ = k.kill(); let _ = k.wait(); } } }

    /// 20 scopes of 5 processes each at rest: the 100 ms loop read 9,600 times a second here (8 reads of each file, 80 x (scopes + processes)).
    #[test] fn scopes_at_rest_cost_a_read_a_second_each() {
        let mut r = Rig::new("rest", true); if r.refused() { return } let me = std::process::id();
        let _rx: Vec<_> = (0..20).map(|i| r.scope(&format!("s{i}"), &[me; 5], 24 * GB)).collect();
        let r0 = r.w.io.reads; r.run(Duration::from_secs(20)); let n = (r.w.io.reads - r0) / 20;
        assert!(n >= 20, "each is looked at: {n} reads a second"); assert!(n <= 60, "{n} reads a second");
    }
    #[test] fn looks_come_faster_near_a_limit() {
        assert_eq!((pace(0), pace(500 << 20), pace(4 * GB), pace(u64::MAX)), (FAST, FAST, SLOW / 2, SLOW));
        let mut r = Rig::new("near", true); if r.refused() { return } let me = std::process::id(); let _rx = r.scope("s", &[me], 24 * GB);
        let step = |r: &mut Rig| { let t = r.w.step(r.now).unwrap(); let d = t - r.now; r.now = t; d };
        for _ in 0..3 { step(&mut r); } assert!(step(&mut r) > SLOW / 2, "far from every limit");
        r.put("memory.current", &(64 * GB).to_string()); r.put("memory.stat", "anon 1\ninactive_file 34359738368\nslab_reclaimable 0\n");
        for _ in 0..4 { step(&mut r); } assert!(step(&mut r) > SLOW / 2, "a slice full of page cache is not near its cap");
        r.put("memory.stat", "anon 1\ninactive_file 1000\nslab_reclaimable 0\n");
        for _ in 0..4 { step(&mut r); } assert!(step(&mut r) <= FAST, "the slice is full: a small scope is looked at often too");
    }
    #[test] fn a_kill_is_told_once_with_the_process_that_died() {
        for ino in [true, false] {
            let mut r = Rig::new(&format!("kill{ino}"), ino); let (agent, small) = (r.kid(), r.kid()); let big = std::process::id(); // this test is larger than a sleep
            let mut rx = r.scope("s", &[agent, big, small], 24 * GB); let mut other = r.scope("o", &[agent], 24 * GB);
            r.run(Duration::from_secs(2)); assert!(rx.try_recv().is_err());
            r.put("s/memory.max", &(30 * GB).to_string()); // the cap raised while it runs
            r.procs("s", &[agent, big]); r.put("s/memory.events", &events(1, 1));
            if r.w.ino >= 0 { r.w.step(r.now); assert!(r.w.scopes[0].pending.is_some(), "seen at once, not at the next look") }
            r.run(Duration::from_millis(500)); let k = rx.try_recv().expect("told");
            assert_eq!((k.big.as_ref().unwrap().pid, k.big.as_ref().unwrap().name.as_str()), (small, "sleep"), "not the largest that goes on");
            assert_eq!((k.why, k.whole, k.cap_bytes), (Why::Cap, false, 30 * GB));
            // the shared cap: the slice's own count went up, not the scope's
            r.procs("s", &[agent]); r.put("memory.events.local", &events(1, 0)); r.put("s/memory.events", &events(1, 2));
            r.run(Duration::from_secs(30)); let k = rx.try_recv().expect("the second told"); assert_eq!((k.big.unwrap().pid, k.why), (big, Why::Shared));
            assert!(rx.try_recv().is_err() && other.try_recv().is_err(), "once, and only there");
        }
    }
    #[test] fn a_kill_that_empties_or_removes_the_scope_is_told_and_ends_the_watch() {
        for ino in [true, false] {
            let mut r = Rig::new(&format!("end{ino}"), ino); let (a, b, c) = (r.kid(), r.kid(), r.kid());
            let (mut empty, mut gone, mut fine) = (r.scope("a", &[a], GB), r.scope("b", &[b], GB), r.scope("c", &[c], GB));
            r.run(Duration::from_secs(1));
            r.put("memory.events", &events(1, 1)); // the slice's count, which every scope in it sees
            r.procs("a", &[]); r.put("a/memory.events", &events(1, 1)); r.put("a/cgroup.events", "populated 0\nfrozen 0\n"); // still there
            r.procs("c", &[]); r.put("c/cgroup.events", "populated 0\nfrozen 0\n"); // ended by itself
            r.run(FAST); let k = empty.try_recv().expect("told"); assert_eq!((k.big.unwrap().pid, k.why, k.whole), (a, Why::Cap, true));
            assert!(matches!(empty.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)));
            assert!(matches!(fine.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)), "no kill, nothing said, though the slice counted one");
            r.put("memory.events.local", &events(1, 0)); std::fs::remove_dir_all(r.d.join("b")).unwrap(); // gone before a read
            r.run(FAST); let k = gone.try_recv().expect("told from the slice's count"); assert_eq!((k.big.unwrap().pid, k.why, k.whole), (b, Why::Shared, true));
            assert!(r.w.scopes.is_empty() && r.w.limits.is_empty() && r.w.step(r.now).is_none(), "nothing left to wake for");
        }
    }
    #[test] fn a_kill_before_the_first_look_is_told() {
        let mut r = Rig::new("first", true); let a = r.kid(); std::fs::create_dir(r.d.join("s")).unwrap(); r.procs("s", &[a]); r.put("s/memory.events", &events(1, 1));
        let (tx, mut rx) = unbounded_channel(); r.w.add(New { dir: r.d.join("s"), pid: a, tx }, r.now); r.run(Duration::from_millis(400));
        assert_eq!(rx.try_recv().expect("told").big, None, "nobody seen dying: no other process is blamed");
    }
    #[test] fn scopes_that_come_and_go_leave_no_watch() {
        let mut r = Rig::new("churn", true); if r.refused() { return } let me = std::process::id();
        for i in 0..150 { let _rx = r.scope(&format!("s{i}"), &[me], GB); if i % 2 == 0 { r.put(&format!("s{i}/cgroup.events"), "populated 0\n") } else { std::fs::remove_dir_all(r.d.join(format!("s{i}"))).unwrap() } r.run(FAST); }
        assert_eq!((r.w.scopes.len(), r.watches()), (0, 0));
        let mut rx = { let (tx, rx) = unbounded_channel(); r.w.add(New { dir: r.d.join("never"), pid: me, tx }, r.now); r.w.step(r.now); rx };
        assert!(rx.try_recv().is_err() && r.w.scopes.is_empty(), "no cgroup files: nothing to watch");
    }
    #[test] fn a_process_going_down_is_seen_in_its_status() {
        let st = |state: &str, rss: &str, pnd: &str| format!("Name:\tpython3\nState:\t{state}\n{rss}SigPnd:\t0000000000000000\nShdPnd:\t{pnd}\n");
        let (rss, none, kill) = ("VmRSS:\t  409600 kB\n", "0000000000000000", "0000000000000100");
        assert!(!status(5, &st("R (running)", rss, none)).dying); assert!(status(5, &st("R (running)", rss, kill)).dying); assert!(status(5, &st("D (disk sleep)", "", none)).dying);
        assert!(!status(5, &st("Z (zombie)", "", none)).dying, "a main thread that ended before its others");
        assert_eq!(status(5, &st("R (running)", rss, kill)).big, Big { name: "python3".into(), pid: 5, mb: 400 });
        let b = |pid, mb| Big { name: "x".into(), pid, mb }; let old = [b(1, 900), b(2, 50), b(3, 70)];
        assert_eq!(victim(&old, &[Proc { big: b(1, 900), dying: false }, Proc { big: b(2, 0), dying: true }], &[]), Some(b(2, 50)), "going down before gone");
        assert_eq!(victim(&old, &[Proc { big: b(1, 900), dying: false }], &[3]), Some(b(2, 50)), "each once");
        assert_eq!(victim(&old, &old.clone().map(|big| Proc { big, dying: false }), &[]), None, "nobody that goes on");
    }
}
