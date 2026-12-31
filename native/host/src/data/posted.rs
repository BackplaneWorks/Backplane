//! Which messages with a client id this hub posted, and where in its log: a phone that lost the answer sends the message again, perhaps days and
//! thousands of rows later, and a look through the whole thread costs seconds (3.3 s for 56,000 rows).
//!
//! Before a message is posted its place is noted (`note`: the log's length then), after it the line it got (`done`). A second try finds:
//! - the line itself: one read;
//! - only the place (the hub was killed in between, or the post failed): the log from there on is read, up to where the hub that noted it had ended,
//!   the log's length at the next hub's start (`Cut`), or, for this hub's own, up to now. The log has one order for all threads and nothing is ever put in before its end, so a message
//!   posted after its note is in that part however many threads write, and one that is not there was not posted. What was read once is not read again.
//!
//! What is found is only believed when the log's line is that message of that thread, so a hash that two share posts a message, never drops one.
//! A removed message's line stays in the log: it is found too, and not posted again.
//!
//! `<home>/sent-ids`: one line of 38 characters for each note, `hash a b`, the last one of a hash holds. Added to without a disk sync, written new
//! only when it holds `4 * CAP` lines. Whatever is wrong with it (cut, unreadable, no space) costs the memory of old ids, never a message.
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicU32, Ordering::Relaxed}, Arc, Mutex};
use serde_json::Value;
use crate::{hub::Hub, store::Store};

/// How many of the newest ids are known.
const CAP: usize = 20_000;
/// Lines of the log read at once.
const CHUNK: usize = 512;
const FILE: &str = "sent-ids";

#[derive(Clone, Copy, PartialEq, Debug)]
enum At {
    /// posted: its line in the log, from 1
    Line(u32),
    /// to be posted from this index of the log on, by this hub
    Open(u32),
    /// the same by a hub that ended: before the second index, or not at all
    Cut(u32, u32),
}
impl At {
    fn pair(self) -> (u32, u32) { match self { At::Line(l) => (l, 0), At::Open(a) => (a, u32::MAX), At::Cut(a, b) => (a, b) } }
    fn of((a, b): (u32, u32)) -> At { match b { 0 => At::Line(a), u32::MAX => At::Open(a), b => At::Cut(a, b) } }
}
/// FNV-1a: the same in every build, as the file outlives the program.
fn hash(thread: &str, id: &str) -> u64 {
    thread.bytes().chain([0]).chain(id.bytes()).fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}
fn line_of(h: u64, at: At) -> String { let (a, b) = at.pair(); format!("{h:016x} {a:010} {b:010}\n") }
fn parse(l: &[u8]) -> Option<(u64, At)> {
    if l.len() != 38 || l[16] != b' ' || l[27] != b' ' { return None } // a cut line is shorter
    let l = std::str::from_utf8(l).ok()?;
    Some((u64::from_str_radix(&l[..16], 16).ok()?, At::of((l[17..27].parse().ok()?, l[28..].parse().ok()?))))
}

struct List { cap: usize, map: HashMap<u64, At>, order: VecDeque<u64>, path: Option<PathBuf>, file: Option<std::fs::File>, lines: usize, torn: bool }
impl List {
    /// `path` None: in memory only. `len`: the log's length when this hub started.
    fn open(path: Option<PathBuf>, len: u32, cap: usize) -> List {
        let mut l = List { cap, map: HashMap::new(), order: VecDeque::new(), path: None, file: None, lines: 0, torn: false };
        let Some(path) = path else { return l };
        let old = std::fs::read(&path).unwrap_or_default();
        for x in old.split(|b| *b == b'\n') { if x.is_empty() { continue } l.lines += 1; if let Some((h, at)) = parse(x) { l.keep(h, at) } }
        // what the hub before this one noted and did not finish is before this hub's start: nobody posts it any more
        let ended: Vec<(u64, At)> = l.map.iter().filter_map(|(h, at)| match at { At::Open(a) => Some((*h, At::Cut(*a, len))), _ => None }).collect();
        l.path = Some(path);
        if old.last().is_some_and(|b| *b != b'\n') { l.add("\n") }
        for (h, at) in ended { l.set(h, at) }
        l
    }
    fn keep(&mut self, h: u64, at: At) {
        if self.map.insert(h, at).is_none() { self.order.push_back(h) }
        while self.order.len() > self.cap { if let Some(o) = self.order.pop_front() { self.map.remove(&o); } }
    }
    fn set(&mut self, h: u64, at: At) {
        if self.map.get(&h) == Some(&at) { return }
        self.keep(h, at); self.add(&line_of(h, at)); self.lines += 1;
        if self.lines > 4 * self.cap { self.write_new() }
    }
    /// (the file is made with the first line, not by a hub that has nothing to note)
    fn add(&mut self, s: &str) {
        if self.file.is_none() { self.file = self.path.as_deref().and_then(append_to) }
        if let Some(f) = &mut self.file {
            // A short note must not swallow the completed post's line. A blank
            // line is harmless if the failed write put down no bytes at all.
            if self.torn && f.write_all(b"\n").is_err() { return }
            self.torn = f.write_all(s.as_bytes()).is_err();
        }
    }
    /// The file with one line for each id known, put in the old one's place.
    fn write_new(&mut self) {
        let Some(path) = self.path.clone() else { self.lines = 0; return };
        let all: String = self.order.iter().filter_map(|h| self.map.get(h).map(|at| line_of(*h, *at))).collect();
        self.lines = self.map.len(); // (also when it fails: tried again only after as many more)
        let tmp = path.with_extension("new");
        let ok = (|| { let _ = std::fs::remove_file(&tmp); append_to(&tmp)?.write_all(all.as_bytes()).ok()?; Some(()) })().is_some();
        if ok { self.file = None; let _ = crate::plat::fs::rename(&tmp, &path); self.file = append_to(&path) } // (closed first: Windows)
    }
}
fn append_to(path: &Path) -> Option<std::fs::File> {
    let mut o = std::fs::OpenOptions::new(); o.create(true).append(true);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
    o.open(path).ok()
}

/// Whether the log's line is this message of this thread.
fn is(line: &str, needle: &str, thread: &str, id: &str) -> bool {
    line.contains(needle) && serde_json::from_str::<Value>(line).is_ok_and(|v| v["$"] == "MessagePosted" && v["thread"] == thread && v["msg"] == id)
}
/// The message's line (from 1) among the log's `a..b`; an error: the log could not be read.
fn look(store: &Store, a: usize, b: usize, thread: &str, id: &str) -> anyhow::Result<Option<u32>> {
    let needle = Value::from(id).to_string(); let mut at = a;
    while at < b {
        let rows = store.range(at, b.min(at + CHUNK))?;
        if rows.is_empty() { break }
        if let Some(i) = rows.iter().position(|l| is(l, &needle, thread, id)) { return Ok(Some((at + i + 1) as u32)) }
        at += rows.len();
    }
    Ok(None)
}

/// One hub's list (`Hub::posted`), and the log's length when that hub started.
pub struct Posted { list: Mutex<Option<List>>, started: AtomicU32 }
impl Posted {
    pub fn new(started: usize) -> Posted { Posted { list: Mutex::new(None), started: AtomicU32::new(started as u32) } }
    /// Read at the hub's start, off its workers: what the last hub left open is written down with its end now, not only when a phone next sends.
    pub fn open(hub: &Arc<Hub>) { let hub = hub.clone(); tokio::task::spawn_blocking(move || hub.posted.with(&hub, |_| ())); }
    fn with<T>(&self, hub: &Hub, f: impl FnOnce(&mut List) -> T) -> T {
        let mut g = self.list.lock().unwrap_or_else(|e| e.into_inner());
        // a hub on a copied log keeps it in memory: its home may be the real one's folder by another name
        f(g.get_or_insert_with(|| List::open((!crate::copy::on()).then(|| hub.cfg.home.join(FILE)), self.started.load(Relaxed), CAP)))
    }
    fn find_now(&self, hub: &Hub, thread: &str, id: &str) -> Option<u32> {
        let h = hash(thread, id); let now = hub.store.len();
        let known = self.with(hub, |l| l.map.get(&h).copied())?;
        let (a, b) = match known {
            At::Line(n) => { let n = n as usize; return look(&hub.store, n.checked_sub(1)?, n, thread, id).ok().flatten() }
            At::Open(a) => (a as usize, now), At::Cut(a, b) => (a as usize, (b as usize).min(now)),
        };
        let found = look(&hub.store, a, b, thread, id).ok()?; // (outside the lock: others may send meanwhile)
        self.with(hub, |l| if l.map.get(&h) == Some(&known) { match found {
            Some(n) => l.set(h, At::Line(n)),
            // read once, in memory only: the place in the file is only earlier
            None => { l.keep(h, if let At::Cut(_, b) = known { At::Cut(b, b) } else { At::Open(b as u32) }) }
        } });
        found
    }
    fn note_now(&self, hub: &Hub, thread: &str, id: &str) {
        let (h, len) = (hash(thread, id), hub.store.len() as u32);
        // one of this hub's still open stays where it is: the same message may be on its way by another line, posted from there on
        self.with(hub, |l| if !matches!(l.map.get(&h), Some(At::Open(_))) { l.set(h, At::Open(len)) })
    }
}
/// The line (from 1) of the message `id` of `thread` in the log, when this hub posted it before.
pub async fn find(hub: &Arc<Hub>, thread: &str, id: &str) -> Option<u32> { off(hub, thread, id, |hub, t, i| hub.posted.find_now(hub, t, i)).await.flatten() }
/// The message is about to be posted.
pub async fn note(hub: &Arc<Hub>, thread: &str, id: &str) { off(hub, thread, id, |hub, t, i| hub.posted.note_now(hub, t, i)).await; }
/// The hub took the message: its line, one of the person's newest in the thread. Not logged yet (held for a machine or an agent): the note stays open.
pub async fn done(hub: &Arc<Hub>, thread: &str, id: &str) {
    let newest = { hub.model().await.recent_user_seqs(thread) };
    off(hub, thread, id, move |hub, t, i| {
        let needle = Value::from(i).to_string();
        let line = newest.into_iter().find(|n| *n > 0 && hub.store.get(*n as usize - 1).is_ok_and(|l| is(&l, &needle, t, i)));
        if let Some(n) = line { hub.posted.with(hub, |l| l.set(hash(t, i), At::Line(n))) }
    }).await;
}
/// Off the async threads: the file and the log are on a disk.
async fn off<T: Send + 'static>(hub: &Arc<Hub>, thread: &str, id: &str, f: impl FnOnce(&Hub, &str, &str) -> T + Send + 'static) -> Option<T> {
    let (hub, thread, id) = (hub.clone(), thread.to_string(), id.to_string());
    tokio::task::spawn_blocking(move || f(&hub, &thread, &id)).await.ok()
}

/// What a restart does to the list: it is read from its file again.
#[cfg(test)] pub(crate) fn forget(hub: &Hub) { let mut g = hub.posted.list.lock().unwrap(); hub.posted.started.store(hub.store.len() as u32, Relaxed); *g = None }

#[cfg(test)]
mod tests {
    use super::*;
    fn at(l: &List, id: &str) -> Option<At> { l.map.get(&hash("t", id)).copied() }

    #[test] fn a_line_is_read_back_and_a_cut_one_is_not() {
        for x in [At::Line(7), At::Open(0), At::Cut(3, 9)] { let s = line_of(u64::MAX, x); assert_eq!((s.len(), parse(s.trim_end().as_bytes())), (39, Some((u64::MAX, x)))); }
        let s = line_of(1, At::Line(1_234_567_890)); for n in 0..38 { assert_eq!(parse(&s.as_bytes()[..n]), None) }
        assert_ne!(hash("t", "a"), hash("ta", "")); assert_eq!(hash("t", "a"), hash("t", "a"));
    }
    #[test] fn the_file_outlives_the_hub_and_a_cut_last_line_costs_only_itself() {
        let d = crate::plat::tmp::dir("sent-ids-cut"); let p = d.join(FILE);
        { let mut l = List::open(Some(p.clone()), 5, 10); l.set(hash("t", "a"), At::Line(3)); l.set(hash("t", "b"), At::Open(5)); l.set(hash("t", "c"), At::Line(8)); }
        let len = std::fs::metadata(&p).unwrap().len(); std::fs::OpenOptions::new().write(true).open(&p).unwrap().set_len(len - 4).unwrap();
        { let mut l = List::open(Some(p.clone()), 9, 10); assert_eq!((at(&l, "a"), at(&l, "b"), at(&l, "c")), (Some(At::Line(3)), Some(At::Cut(5, 9)), None)); l.set(hash("t", "d"), At::Line(10)); }
        let l = List::open(Some(p.clone()), 20, 10); assert_eq!((at(&l, "a"), at(&l, "b"), at(&l, "c"), at(&l, "d")), (Some(At::Line(3)), Some(At::Cut(5, 9)), None, Some(At::Line(10))));
        std::fs::write(&p, [0xffu8, 0, 10, 10, 65]).unwrap(); assert!(List::open(Some(p), 1, 10).map.is_empty());
    }
    #[test] fn a_full_list_forgets_the_oldest_and_its_file_stays_small() {
        let d = crate::plat::tmp::dir("sent-ids-full"); let p = d.join(FILE); let mut l = List::open(Some(p.clone()), 0, 10);
        for i in 0..1000u32 { l.set(hash("t", &i.to_string()), At::Open(i)); l.set(hash("t", &i.to_string()), At::Line(i + 1)); assert!(std::fs::metadata(&p).unwrap().len() <= 41 * 39) }
        assert_eq!((l.map.len(), at(&l, "989"), at(&l, "990")), (10, None, Some(At::Line(991))));
        let l = List::open(Some(p), 2000, 10); assert_eq!((l.map.len(), at(&l, "989"), at(&l, "990"), at(&l, "999")), (10, None, Some(At::Line(991)), Some(At::Line(1000))));
    }
    #[test] fn a_file_that_cannot_be_used_costs_only_the_memory() {
        let d = crate::plat::tmp::dir("sent-ids-none"); let p = d.join(FILE); std::fs::create_dir(&p).unwrap();
        for path in [None, Some(p), Some(d.join("no/such/folder"))] { let mut l = List::open(path, 0, 2); for i in 1..20 { l.set(hash("t", "a"), At::Line(i)) } assert_eq!(at(&l, "a"), Some(At::Line(19))); }
    }
}
