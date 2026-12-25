//! What the last snapshot's `git add -A` hashed, used again by the next (files/git.rs `snapshot`). Each snapshot starts from a copy of the
//! repository's real index, as it always has: that index alone decides which paths are in it. But the copy knows nothing of an untracked or
//! modified file, and git does not trust an entry written in the same second as its file (most of a fresh clone or a new worktree), so `add -A`
//! read all of those again at every turn's end and the answer was thrown away with the copy.
//!
//! Here the entries the last add left are put into the copy, each only while everything its hash came from is the same: the file (`lstat`
//! now is the entry's, to the nanosecond), the real index's own entry for the path, git's config, every attributes file on the way to it, and
//! for an untracked file that it is not ignored and in no nested repository. Anything else stays as the real index has it, and git looks.
//! Keeping the whole private index instead gives wrong trees (a path ignored since stays in, one tracked but ignored is lost once deleted).
//!
//! Time: an entry counts only when its file was last touched `QUIET` before that add began, by the clock of the file system both are on. A
//! file written again after git read it then has another time, on a disk that keeps whole seconds or two (HFS+, FAT) as well.
//! Checked where it runs: a checkout's first remembered snapshots, then one in 50, are made the plain way too, in the background; another tree
//! switches all of this off until the hub restarts (git.rs `look_later`).
//! Kept in memory: a restarted hub starts from the real index.
//! On by itself only where the test with random work (git.rs `random_work_gives_the_same_trees`) has run (`TESTED`); `BACKPLANE_CHECKPOINT_INDEX`
//! turns it `on` elsewhere, and `off` anywhere: as it was before.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SWITCH: &str = "BACKPLANE_CHECKPOINT_INDEX";
/// The systems that test has run on for long as the code is now, without a different tree.
/// Not macOS yet: its long run (144 seeds) was before `Dir::own`.
/// Not Windows: git's index has a file's creation time there where others have the time of its last change, so one written again with the same
/// size and its old time put back looks untouched, and its old content would be kept.
pub const TESTED: bool = cfg!(target_os = "linux");
pub fn on() -> bool { !wrong() && wanted(std::env::var(SWITCH).ok().as_deref(), TESTED || cfg!(test)) }
pub fn wanted(switch: Option<&str>, tested: bool) -> bool { match switch { Some("on" | "1" | "true") => true, Some("off" | "0" | "false") => false, _ => tested } }

/// How long before the add began a file must have been left alone; how far ahead the seeded index is dated (tests only).
#[derive(Clone, Copy)]
pub struct Clock { pub quiet: Duration, pub ahead: Duration, /** fewer files than this, and fewer bytes than `WORTH_BYTES`, to read again are not worth two more gits */ pub files: usize }
pub const CLOCK: Clock = Clock { quiet: Duration::from_secs(3), ahead: Duration::ZERO, files: WORTH_FILES };
const WORTH_BYTES: u64 = 1 << 20;
const WORTH_FILES: usize = 256;
/// An index past this is left alone (parsing it is no longer small).
const INDEX_MAX: usize = 64 << 20;

type Id = [u8; 24]; // mode and blob
/// One index entry: where it is in the file, its stat fields, and whether it is an ordinary one (stage 0, no assume-unchanged, skip-worktree or intent-to-add).
struct Entry { at: usize, end: usize, plain: bool, stage0: bool, path: Vec<u8> }
struct Index { b: Vec<u8>, v: u32, entries: Vec<Entry>, tail: usize }
fn be(b: &[u8], at: usize) -> u32 { u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) }
impl Index {
    /// A SHA-1 index of version 2 to 4 with no extension git must understand (a split or sparse one has it), else None.
    fn parse(b: Vec<u8>) -> Option<Index> {
        if b.len() < 32 || b.len() > INDEX_MAX || &b[..4] != b"DIRC" { return None }
        let (v, n) = (be(&b, 4), be(&b, 8) as usize);
        if !(2..=4).contains(&v) { return None }
        let end = b.len() - 20; let mut at = 12; let mut entries: Vec<Entry> = Vec::with_capacity(n.min(b.len() / 62)); let mut last: Vec<u8> = vec![];
        for _ in 0..n {
            let start = at; if start + 62 > end { return None }
            let flags = u16::from_be_bytes([b[at + 60], b[at + 61]]); let mut name = at + 62; let mut ext = 0;
            if flags & 0x8000 != 0 { return None } // assume-unchanged: git.rs `index_copyable`
            if flags & 0x4000 != 0 { if v < 3 || name + 2 > end { return None } ext = u16::from_be_bytes([b[name], b[name + 1]]); name += 2 }
            if v == 4 {
                let mut c = *b.get(name)?; name += 1; let mut strip = (c & 127) as usize;
                while c & 128 != 0 { c = *b.get(name)?; name += 1; strip = ((strip + 1) << 7) | (c & 127) as usize }
                last.truncate(last.len().checked_sub(strip)?);
            } else { last.clear() }
            let len = b[name..end].iter().position(|&c| c == 0)?; last.extend_from_slice(&b[name..name + len]);
            at = if v == 4 { name + len + 1 } else { start + ((name - start + len + 8) & !7) };
            if at > end { return None }
            entries.push(Entry { at: start, end: at, plain: flags & 0xb000 == 0 && ext == 0, stage0: flags & 0x3000 == 0, path: last.clone() });
        }
        let tail = at;
        while at < end { if at + 8 > end || b[at].is_ascii_lowercase() { return None } at += 8 + be(&b, at + 4) as usize }
        (at == end).then_some(Index { b, v, entries, tail })
    }
    fn id(&self, e: &Entry) -> Id { let mut i = [0; 24]; i[..4].copy_from_slice(&self.b[e.at + 24..e.at + 28]); i[4..].copy_from_slice(&self.b[e.at + 40..e.at + 60]); i }
    fn stat(&self, e: &Entry) -> Stat { let f = |k: usize| be(&self.b, e.at + k * 4); Stat { c: (f(0), f(1)), m: (f(2), f(3)), ino: f(5), uid: f(7), gid: f(8), size: f(9) } }
    /// A file or a link, whose content git hashed (not a repository in a folder).
    fn blob(&self, e: &Entry) -> bool { matches!(be(&self.b, e.at + 24), 0o100644 | 0o100755 | 0o120000) }
}

/// What git keeps of a file's `lstat`, as it keeps it.
#[derive(Clone, Copy, PartialEq)]
struct Stat { c: (u32, u32), m: (u32, u32), ino: u32, uid: u32, gid: u32, size: u32 }
fn split(t: SystemTime) -> (u32, u32) { t.duration_since(UNIX_EPOCH).map_or((0, 0), |d| (d.as_secs() as u32, d.subsec_nanos())) }
fn stat_of(m: &std::fs::Metadata) -> Stat {
    #[cfg(unix)] { use std::os::unix::fs::MetadataExt as M;
        return Stat { c: (m.ctime() as u32, m.ctime_nsec() as u32), m: (m.mtime() as u32, m.mtime_nsec() as u32), ino: m.ino() as u32, uid: m.uid(), gid: m.gid(), size: m.size() as u32 } }
    // git for Windows: the creation time for ctime, and no inode or owner
    #[cfg(not(unix))] { let t = |r: std::io::Result<SystemTime>| r.map_or((0, 0), split); Stat { c: t(m.created()), m: t(m.modified()), ino: 0, uid: 0, gid: 0, size: m.len() as u32 } }
}
/// The entry's own fields, compared where this system's git fills them.
fn same(now: &Stat, e: &Stat) -> bool { if cfg!(unix) { now == e } else { (now.c, now.m, now.size) == (e.c, e.m, e.size) } }
fn nanos(t: (u32, u32)) -> u128 { t.0 as u128 * 1_000_000_000 + t.1 as u128 }
fn quiet(s: &Stat, began: SystemTime, clock: Clock) -> bool { nanos(s.c).max(nanos(s.m)) + clock.quiet.as_nanos() <= nanos(split(began)) }
#[cfg(unix)] fn device(p: &Path) -> Option<u64> { use std::os::unix::fs::MetadataExt; std::fs::metadata(p).ok().map(|m| m.dev()) }
#[cfg(not(unix))] fn device(p: &Path) -> Option<u64> { // the drive or share
    let p = p.canonicalize().ok()?; let first = p.components().next()?.as_os_str().to_ascii_uppercase();
    use std::hash::{Hash, Hasher}; let mut h = std::hash::DefaultHasher::new(); first.hash(&mut h); Some(h.finish()) }

/// A folder on the way to a remembered file. `own`: its attributes come from the folder alone. With no attributes file there (or a link, which git
/// does not follow) git reads the index's copy, but only until `add -A` has come to that entry: what a file is then hashed by depends on what
/// else changed, and is not remembered.
struct Dir { real: bool, quiet: Option<Stat>, attrs: Option<Stat>, own: bool, nested: bool }
fn dir_now(top: &Path, d: &str, in_index: impl Fn(&[u8]) -> bool) -> Dir {
    let p = if d.is_empty() { top.to_path_buf() } else { top.join(d) };
    let m = std::fs::symlink_metadata(&p).ok(); let a = std::fs::symlink_metadata(p.join(".gitattributes")).ok();
    let own = a.as_ref().map_or_else(|| !in_index(if d.is_empty() { ".gitattributes".into() } else { format!("{d}/.gitattributes") }.as_bytes()), |a| a.is_file());
    Dir { real: d.is_empty() || m.as_ref().is_some_and(|m| m.is_dir()), quiet: m.as_ref().map(stat_of), attrs: a.as_ref().map(stat_of), own,
        nested: !d.is_empty() && std::fs::symlink_metadata(p.join(".git")).is_ok() }
}
fn parents(path: &str) -> impl Iterator<Item = &str> { path.match_indices('/').map(|(i, _)| &path[..i]).chain([""]) }
/// Attributes files outside the work tree, `None` for one that is not there.
fn outer_attrs(top: &str, gd: &str, common: &str, config: &str) -> Vec<Option<Stat>> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    let xdg = std::env::var_os("XDG_CONFIG_HOME").filter(|x| !x.is_empty()).map_or_else(|| home.join(".config"), PathBuf::from);
    let mut files = vec![Path::new(gd).join("info/attributes"), Path::new(common).join("info/attributes"), xdg.join("git/attributes"), PathBuf::from("/etc/gitattributes")];
    for v in values(config, "core.attributesfile") { files.push(match v.strip_prefix("~/") { Some(r) => home.join(r), None => Path::new(top).join(v) }) }
    files.iter().map(|f| std::fs::metadata(f).ok().as_ref().map(stat_of)).collect()
}
/// A key's values in `git config --list -z` ("key\nvalue\0").
fn values<'a>(config: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> { config.split('\0').filter_map(move |e| { let (k, v) = e.split_once('\n').unwrap_or((e, "true")); (k == key).then_some(v) }) }
fn is_on(config: &str, key: &str) -> bool { values(config, key).last().is_some_and(|v| !matches!(v.to_ascii_lowercase().as_str(), "" | "false" | "no" | "off" | "0")) }

/// What is remembered of a checkout: the index the last add left, and what its hashes came from.
struct Memo { file: PathBuf, stamp: (SystemTime, u64), began: SystemTime, config: String, outer: Vec<Option<Stat>>, /** each folder's attributes file */ dirs: HashMap<String, Option<Stat>>,
    /** the real index's entry at that time, where the add left another */ from: HashMap<Vec<u8>, Option<Id>> }
fn memos() -> &'static Mutex<HashMap<String, Option<Arc<Memo>>>> { static M: OnceLock<Mutex<HashMap<String, Option<Arc<Memo>>>>> = OnceLock::new(); M.get_or_init(Default::default) }
const MEMOS_MAX: usize = if cfg!(test) { 4096 } else { 64 }; // the tests run side by side in one process
/// Whether a snapshot of this checkout should read git's config first: always the first time, then while there was something to remember.
pub fn wants(gd: &str) -> bool { memos().lock().unwrap_or_else(|e| e.into_inner()).get(gd).is_none_or(Option::is_some) }
pub fn forget(gd: &str) { memos().lock().unwrap_or_else(|e| e.into_inner()).remove(gd); }
fn remember(gd: &str, m: Option<Memo>) { let mut g = memos().lock().unwrap_or_else(|e| e.into_inner()); if g.len() >= MEMOS_MAX && !g.contains_key(gd) { g.clear() } g.insert(gd.to_string(), m.map(Arc::new)); }

/// The check that runs with the memory (git.rs `look_later`): how often a checkout's remembered snapshots were, and are to be, made the plain way too.
#[derive(Default)]
struct Watch { turn: u64, known: u64, done: u64 }
fn watches() -> std::sync::MutexGuard<'static, HashMap<String, Watch>> { static W: OnceLock<Mutex<HashMap<String, Watch>>> = OnceLock::new(); W.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()) }
/// A snapshot of this checkout begins: its number.
pub fn began(gd: &str) -> u64 { let mut w = watches(); if w.len() >= 1024 && !w.contains_key(gd) { w.clear() } let x = w.entry(gd.to_string()).or_default(); x.turn += 1; x.turn }
pub fn turn(gd: &str) -> u64 { watches().get(gd).map_or(0, |x| x.turn) }
/// A remembered snapshot was made; whether it is to be checked: the first `FIRST`, one in `EACH`, and one in ten until `FIRST` have been to the end.
pub fn due(gd: &str) -> bool { let mut w = watches(); let x = w.entry(gd.to_string()).or_default(); x.known += 1; x.known <= FIRST || x.known % if x.done < FIRST { 10 } else { EACH } == 0 }
pub fn checked(gd: &str) { if let Some(x) = watches().get_mut(gd) { x.done += 1 } }
const FIRST: u64 = 3;
const EACH: u64 = 50;
// a test's own thread, so one test does not switch it off for the others
#[cfg(test)] thread_local! { static WRONG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(not(test))] static WRONG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A check found a wrong tree in this checkout: the memory is not used again, for any, in this run of the hub (a test leaves the others' alone).
pub fn distrust(gd: &str) { #[cfg(test)] WRONG.set(true); #[cfg(not(test))] WRONG.store(true, std::sync::atomic::Ordering::Relaxed); let _ = gd;
    let mut g = memos().lock().unwrap_or_else(|e| e.into_inner()); #[cfg(test)] g.remove(gd); #[cfg(not(test))] g.clear(); }
fn wrong() -> bool { #[cfg(test)] { WRONG.get() } #[cfg(not(test))] { WRONG.load(std::sync::atomic::Ordering::Relaxed) } }

/// The checkout a snapshot is of.
#[derive(Clone)]
pub struct Place { pub top: String, pub gd: String, pub common: String }
/// An entry to put into the copy: from the remembered index, over the real index's entry `over` or as a new path.
struct Take { e: usize, over: Option<usize> }
/// A seed being made: what `write` needs once git has said which paths are ignored.
pub struct Plan { real: Index, when: SystemTime, old: Option<(Index, Arc<Memo>)>, take: Vec<Take>, dirs: HashMap<String, Option<Stat>>, /** untracked paths to ask `git check-ignore` about */ pub ask: Vec<String> }
impl Plan { pub fn taken(&self) -> usize { self.take.len() } }
/// What `learn` compares the finished index with.
pub struct Seeded { began: SystemTime, ids: HashMap<Vec<u8>, Option<Id>>, racy: HashSet<Vec<u8>>, config: String, outer: Vec<Option<Stat>>, dirs: HashMap<String, Option<Stat>> }

fn read_at(p: &Path) -> Option<(Vec<u8>, SystemTime)> { // the time first: bytes written meanwhile are then newer than it, which only makes git look again
    let when = std::fs::metadata(p).ok()?.modified().ok()?; Some((std::fs::read(p).ok()?, when)) }
/// Which remembered entries hold now. None: this repository is left to the plain way.
pub fn plan(p: &Place, config: &str, clock: Clock) -> Option<Plan> {
    if is_on(config, "core.sparsecheckout") || is_on(config, "core.splitindex") { return None }
    let disk = device(Path::new(&p.gd))?; if device(Path::new(&p.top))? != disk { return None } // another disk, another clock
    let index = Path::new(&p.gd).join("index");
    let (b, when) = if index.exists() { read_at(&index)? } else { (b"DIRC\0\0\0\x02\0\0\0\0".iter().copied().chain([0; 20]).collect(), UNIX_EPOCH) }; // a new repository has none yet
    let real = Index::parse(b)?;
    let mut plan = Plan { real, when, old: None, take: vec![], dirs: HashMap::new(), ask: vec![] };
    let memo = memos().lock().unwrap_or_else(|e| e.into_inner()).get(&p.gd).cloned().flatten();
    let Some(memo) = memo.filter(|m| m.config == config && m.outer == outer_attrs(&p.top, &p.gd, &p.common, config)) else { return Some(plan) };
    let Some(old) = std::fs::metadata(&memo.file).ok().filter(|m| m.modified().is_ok_and(|t| (t, m.len()) == memo.stamp)).and_then(|_| std::fs::read(&memo.file).ok())
        .filter(|b| b.len() as u64 == memo.stamp.1).and_then(Index::parse) else { return Some(plan) };
    let top = Path::new(&p.top); let fold = is_on(config, "core.ignorecase");
    let have: HashMap<&[u8], usize> = plan.real.entries.iter().enumerate().map(|(i, e)| (e.path.as_slice(), i)).collect();
    let mut folders: Option<HashSet<&[u8]>> = None; let mut now: HashMap<String, Dir> = HashMap::new(); let mut names: HashMap<String, HashSet<std::ffi::OsString>> = HashMap::new();
    let racy_from = split(when).0;
    for (i, e) in old.entries.iter().enumerate() {
        if !e.plain || !old.blob(e) { continue }
        let (id, st) = (old.id(e), old.stat(e));
        let over = have.get(e.path.as_slice()).copied(); let was = memo.from.get(&e.path).copied().unwrap_or(Some(id));
        match over {
            Some(r) => { let r = &plan.real.entries[r];
                if !r.plain || was != Some(plan.real.id(r)) { continue }
                let rs = plan.real.stat(r); if id == plan.real.id(r) && rs == st && rs.m.0 < racy_from { continue } // git trusts it as it is
            }
            None => { if was.is_some() || plan.real.v == 4 { continue } }
        }
        if !quiet(&st, memo.began, clock) { continue }
        let Ok(path) = std::str::from_utf8(&e.path) else { continue };
        let ok = parents(path).all(|d| { let x = now.entry(d.to_string()).or_insert_with(|| dir_now(top, d, |f| have.contains_key(f))); x.real && !x.nested && x.own && memo.dirs.get(d) == Some(&x.attrs) });
        if !ok || !std::fs::symlink_metadata(top.join(path)).is_ok_and(|m| (m.is_file() || m.file_type().is_symlink()) && same(&stat_of(&m), &st) && same_device(&m, disk)) { continue }
        if over.is_none() {
            // a file in the real index where this one has a folder, or the other way round: git sorts that out
            if parents(path).any(|d| have.contains_key(d.as_bytes())) || folders.get_or_insert_with(|| have.keys().filter_map(|k| std::str::from_utf8(k).ok()).flat_map(parents).map(str::as_bytes).collect()).contains(path.as_bytes()) { continue }
            // a disk that ignores case answers for a file renamed only in case: the name must be there as it is written
            if fold && !std::iter::once(path).chain(parents(path)).filter(|x| !x.is_empty()).all(|x| { let (d, n) = x.rsplit_once('/').unwrap_or(("", x));
                names.entry(d.to_string()).or_insert_with(|| std::fs::read_dir(top.join(d)).map(|r| r.flatten().map(|e| e.file_name()).collect()).unwrap_or_default()).contains(std::ffi::OsStr::new(n)) }) { continue }
            plan.ask.push(path.to_string());
        }
        plan.take.push(Take { e: i, over });
    }
    plan.dirs = now.into_iter().map(|(d, x)| (d, x.attrs)).collect();
    plan.old = Some((old, memo));
    Some(plan)
}
#[cfg(unix)] fn same_device(m: &std::fs::Metadata, disk: u64) -> bool { use std::os::unix::fs::MetadataExt; m.dev() == disk }
#[cfg(not(unix))] fn same_device(_: &std::fs::Metadata, _: u64) -> bool { true }

/// Write the seed to `idx`: the real index with the entries that hold. `ignored`: git's answer to `ask`, None when it gave none (no untracked
/// path is taken then).
pub fn write(p: &Place, idx: &str, plan: Plan, ignored: Option<&HashSet<String>>, config: String, clock: Clock) -> Option<Seeded> {
    let Plan { real, when, old, take, dirs, .. } = plan;
    let racy_from = split(when).0;
    let mut ids = HashMap::new(); let mut racy = HashSet::new();
    for e in &real.entries {
        if e.plain { ids.insert(e.path.clone(), Some(real.id(e))); if real.blob(e) && real.stat(e).m.0 >= racy_from { racy.insert(e.path.clone()); } }
        else { ids.insert(e.path.clone(), None); } // never remembered: see `learn`
    }
    let tmp = format!("{idx}.seed"); let _ = std::fs::remove_file(&tmp);
    std::fs::write(&tmp, b"").ok()?; let began = std::fs::metadata(&tmp).ok()?.modified().ok()?; // the time by this disk's clock
    let done = (|| {
        let mut b = real.b.clone(); let mut date = when; let mut tail = real.tail; let end = b.len() - 20; let mut keep_ext = true; let mut new: Vec<&Entry> = vec![];
        if let Some((o, memo)) = &old {
            let mut held: HashSet<usize> = HashSet::new();
            for t in &take {
                let e = &o.entries[t.e];
                match t.over {
                    Some(r) => { let r = &real.entries[r]; held.insert(r.at); if o.id(e) != real.id(r) { keep_ext = false; } b[r.at..r.at + 60].copy_from_slice(&o.b[e.at..e.at + 60]); }
                    None => if ignored.is_some_and(|g| !g.contains(std::str::from_utf8(&e.path).unwrap_or(""))) { new.push(e) }
                }
            }
            if held.is_empty() && new.is_empty() { /* the plain copy, with its own time */ } else {
                // dated by the add that hashed them, so git trusts them; what the real index's own time left in doubt is marked as git marks it (size 0)
                date = when.max(memo.began) + clock.ahead;
                for e in real.entries.iter().filter(|e| real.blob(e) && !held.contains(&e.at) && real.stat(e).m.0 >= racy_from) { b[e.at + 36..e.at + 40].fill(0) }
            }
            if !new.is_empty() {
                let n = real.entries.len() + new.len(); let mut out = b[..12].to_vec(); let mut new = new.into_iter().peekable();
                for r in &real.entries {
                    while let Some(e) = new.next_if(|e| e.path < r.path) { out.extend_from_slice(&fresh(o, e)) }
                    out.extend_from_slice(&b[r.at..r.end]);
                }
                for e in new { out.extend_from_slice(&fresh(o, e)) }
                out[8..12].copy_from_slice(&(n as u32).to_be_bytes()); tail = out.len(); b = out; keep_ext = false;
            }
        }
        // the extensions (trees already written, among others) describe the entries as they were
        if keep_ext { b.truncate(end) } else { b.truncate(tail) }
        use sha1::Digest; let sum = sha1::Sha1::digest(&b); b.extend_from_slice(&sum);
        std::fs::write(&tmp, &b).ok()?; std::fs::OpenOptions::new().write(true).open(&tmp).ok()?.set_modified(date).ok()?;
        std::fs::rename(&tmp, idx).ok()
    })();
    if done.is_none() { let _ = std::fs::remove_file(&tmp); return None }
    let outer = outer_attrs(&p.top, &p.gd, &p.common, &config);
    Some(Seeded { began, ids, racy, config, outer, dirs })
}
/// An entry as version 2 and 3 write it.
fn fresh(o: &Index, e: &Entry) -> Vec<u8> {
    let mut v = o.b[e.at..e.at + 60].to_vec(); v.extend_from_slice(&(e.path.len().min(0xfff) as u16).to_be_bytes()); v.extend_from_slice(&e.path);
    let len = (62 + e.path.len() + 8) & !7; v.resize(len, 0); v
}

/// After the add and the tree: what this index can answer next time.
pub fn learn(p: &Place, idx: &str, s: Seeded, clock: Clock) {
    remember(&p.gd, (|| {
        let file = PathBuf::from(idx); let (b, at) = read_at(&file)?; let len = b.len() as u64; let ix = Index::parse(b)?;
        let mut from = HashMap::new(); let mut paths = vec![]; let mut bytes = 0u64;
        for e in &ix.entries {
            if !e.plain || !ix.blob(e) { if !e.stage0 { return None } continue }
            let id = ix.id(e);
            match s.ids.get(&e.path) {
                Some(None) => { from.insert(e.path.clone(), Some([0; 24])); continue } // unmerged, skipped or intent-to-add there: matches nothing
                Some(Some(r)) if *r == id => if !s.racy.contains(&e.path) { continue },
                Some(Some(r)) => { from.insert(e.path.clone(), Some(*r)); }
                None => { from.insert(e.path.clone(), None); }
            }
            bytes += ix.stat(e).size as u64; paths.push(&e.path);
        }
        if bytes < WORTH_BYTES && paths.len() < clock.files { return None }
        if outer_attrs(&p.top, &p.gd, &p.common, &s.config) != s.outer { return None }
        // a folder's attributes file counts when it was the same before the add, or neither it nor the folder was touched for a while before
        let top = Path::new(&p.top); let mut dirs = HashMap::new(); let mut seen = HashSet::new();
        for path in paths { let Ok(path) = std::str::from_utf8(path) else { continue };
            for d in parents(path) { if !seen.insert(d) { continue }
                let x = dir_now(top, d, |f| s.ids.contains_key(f)); if !x.own { continue }
                if s.dirs.get(d) == Some(&x.attrs) || (x.quiet.is_some_and(|q| quiet(&q, s.began, clock)) && x.attrs.is_none_or(|a| quiet(&a, s.began, clock))) { dirs.insert(d.to_string(), x.attrs); } } }
        Some(Memo { file, stamp: (at, len), began: s.began, config: s.config, outer: s.outer, dirs, from })
    })());
}
/// After a plain snapshot of a checkout where nothing was worth keeping: whether the next should remember (large untracked files have come since).
pub fn look_again(gd: &str, idx: &str) {
    let read = |p: &Path| read_at(p).and_then(|(b, t)| Some((Index::parse(b)?, t)));
    let (Some((real, when)), Some((ix, _))) = (read(&Path::new(gd).join("index")), read(Path::new(idx))) else { return };
    let have: HashMap<&[u8], &Entry> = real.entries.iter().map(|e| (e.path.as_slice(), e)).collect(); let from = split(when).0;
    let (mut files, mut bytes) = (0, 0u64);
    for e in ix.entries.iter().filter(|e| ix.blob(e) && have.get(e.path.as_slice()).is_none_or(|r| real.id(r) != ix.id(e) || real.stat(r).m.0 >= from)) { files += 1; bytes += ix.stat(e).size as u64; }
    if bytes >= WORTH_BYTES || files >= WORTH_FILES { forget(gd) }
}
/// How many entries the next snapshot would take over.
#[cfg(test)] pub fn taken(top: &str, gd: &str, clock: Clock) -> usize {
    let c = crate::proc::std_cmd(crate::proc::Kind::Local, "git").args(["config", "--list", "-z"]).current_dir(top).envs(super::git::GIT_ENV).output().unwrap();
    plan(&Place { top: top.into(), gd: gd.into(), common: gd.into() }, &String::from_utf8_lossy(&c.stdout), clock).map_or(0, |p| p.take.len())
}
/// Give `path`'s remembered entry another file's content, as a fault here would.
#[cfg(test)] pub fn spoil(gd: &str, path: &str, other: &str) {
    let memo = memos().lock().unwrap().get(gd).cloned().flatten().unwrap(); let ix = Index::parse(std::fs::read(&memo.file).unwrap()).unwrap();
    let at = |p: &str| ix.entries.iter().find(|e| e.path == p.as_bytes()).unwrap().at; let (a, o) = (at(path), at(other)); let mut b = ix.b.clone();
    b.copy_within(o + 40..o + 60, a + 40); b.truncate(ix.tail); use sha1::Digest; let sum = sha1::Sha1::digest(&b); b.extend_from_slice(&sum); std::fs::write(&memo.file, &b).unwrap();
    let m = std::fs::metadata(&memo.file).unwrap(); let Ok(mut memo) = Arc::try_unwrap(memo).or_else(|m| Ok::<Memo, ()>(Memo { file: m.file.clone(), stamp: m.stamp, began: m.began, config: m.config.clone(), outer: m.outer.clone(), dirs: m.dirs.clone(), from: m.from.clone() })) else { return };
    memo.stamp = (m.modified().unwrap(), m.len()); remember(gd, Some(memo));
}
