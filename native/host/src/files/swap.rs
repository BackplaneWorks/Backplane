//! Files of a folder replaced and removed all together or not at all (`files/snapshot.rs` `restore`): the new ones are written beside first, so
//! a full disk or a filter that fails ends it before the folder is touched; then each old file is moved aside and the new one moved in, and
//! at the first step that fails every step is taken back. Each step is written down before it is done (`Line`), so the steps of a hub that
//! was killed on the way can be taken back later (`put_back`).
use std::{fs, io, path::{Path, PathBuf}};

enum Step { Aside(PathBuf, PathBuf), In(PathBuf, PathBuf), Folder(PathBuf) }
/// `kept`: where the old files go, an empty folder. It holds them until the caller removes it.
struct Swap<'a> { top: &'a Path, kept: &'a Path, log: Option<fs::File>, done: Vec<Step> }
/// Why nothing was changed, and the files (if any) that could not be moved back: those are still in `kept`.
#[derive(Debug)]
pub struct Undone { pub why: String, pub lost: Vec<PathBuf> }

/// The files, links and empty folders (a submodule's place) under `new`, relative to it.
pub fn written(new: &Path) -> io::Result<Vec<PathBuf>> {
    let (mut out, mut todo) = (vec![], vec![PathBuf::new()]);
    while let Some(d) = todo.pop() {
        let mut empty = true;
        for e in fs::read_dir(new.join(&d))? { let e = e?; empty = false; let p = d.join(e.file_name()); if e.file_type()?.is_dir() { todo.push(p) } else { out.push(p) } }
        if empty && !d.as_os_str().is_empty() { out.push(d) }
    }
    Ok(out)
}
/// Whether two paths are the same kind of file with the same bytes (and, on Unix, both or neither can be run).
pub fn same(a: &Path, b: &Path) -> bool {
    let (Ok(x), Ok(y)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else { return false };
    if x.file_type() != y.file_type() { return false }
    if x.is_dir() { return true }
    if x.file_type().is_symlink() { return matches!((fs::read_link(a), fs::read_link(b)), (Ok(p), Ok(q)) if p == q) }
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; if (x.permissions().mode() ^ y.permissions().mode()) & 0o100 != 0 { return false } }
    x.len() == y.len() && same_bytes(a, b).unwrap_or(false)
}
fn same_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    use io::Read;
    let (mut a, mut b) = (fs::File::open(a)?, fs::File::open(b)?); let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop { let n = a.read(&mut x)?; if n == 0 { return Ok(b.read(&mut y)? == 0) } if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] { return Ok(false) } }
}
/// Whether two spellings of a path (as `Docs/A` and `docs/a`) are one file on this disk: both are found, but some folder lists only one of the two
/// names. A link is not followed.
pub fn one_file(top: &Path, a: &Path, b: &Path) -> bool {
    if fs::symlink_metadata(top.join(a)).is_err() || fs::symlink_metadata(top.join(b)).is_err() || a.components().count() != b.components().count() { return false }
    let mut at = top.to_path_buf();
    for (x, y) in a.components().zip(b.components()) {
        if x != y {
            let Ok(d) = fs::read_dir(&at) else { return false }; let (x, y) = (x.as_os_str(), y.as_os_str());
            if d.flatten().filter(|e| e.file_name() == x || e.file_name() == y).count() != 1 { return false }
        }
        at.push(x);
    }
    true
}
/// Which file this is on its disk, whatever its name (a link not followed). None on Windows, where an accent spelt in two ways makes two files.
#[cfg(unix)] pub fn file_id(p: &Path) -> Option<(u64, u64)> { use std::os::unix::fs::MetadataExt; fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino())) }
#[cfg(not(unix))] pub fn file_id(_: &Path) -> Option<(u64, u64)> { None }
/// A file over `limit` bytes that putting `rel` into `top` would take away: `rel` itself, one where a folder on the way is to be, or one inside
/// a folder that is where the file is to be.
pub fn big_in_the_way(top: &Path, rel: &Path, limit: u64) -> Option<PathBuf> {
    fn inside(top: &Path, rel: PathBuf, limit: u64) -> Option<PathBuf> {
        let m = fs::symlink_metadata(top.join(&rel)).ok()?;
        if m.is_file() { return (m.len() > limit).then_some(rel) }
        if !m.is_dir() { return None }
        fs::read_dir(top.join(&rel)).ok()?.flatten().find_map(|e| inside(top, rel.join(e.file_name()), limit))
    }
    let mut at = PathBuf::new();
    for c in rel.components() { at.push(c); match fs::symlink_metadata(top.join(&at)) { Ok(m) if m.is_dir() => {} Ok(_) => return inside(top, at, limit), Err(_) => return None } }
    inside(top, at, limit)
}
/// What putting `rel` into `top` would take away and `known` does not have: the file or link at `rel`, one where a folder on the way is to be, and
/// those inside a folder that is where the file is to be.
pub fn unknown_in_the_way(top: &Path, rel: &Path, known: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    fn inside(top: &Path, rel: PathBuf, known: &dyn Fn(&Path) -> bool, out: &mut Vec<PathBuf>) {
        let Ok(m) = fs::symlink_metadata(top.join(&rel)) else { return }; if known(&rel) { return }
        if !m.is_dir() { return out.push(rel) }
        match fs::read_dir(top.join(&rel)) { Ok(d) => for e in d.flatten() { inside(top, rel.join(e.file_name()), known, out) }, Err(_) => out.push(rel) }
    }
    let mut at = PathBuf::new(); let mut out = vec![];
    for c in rel.components() { at.push(c); match fs::symlink_metadata(top.join(&at)) { Ok(m) if m.is_dir() => {} Ok(_) => break, Err(_) => return out } }
    // (a folder put where a folder is takes nothing away; what is put here is a file, or a submodule's empty folder)
    inside(top, at, known, &mut out); out
}
/// A rename, or a copy where the two are on different disks (a linked worktree away from its repository).
fn mv(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices && !fs::symlink_metadata(from)?.is_dir() => {
            let link = fs::symlink_metadata(from)?.file_type().is_symlink();
            // with its time: `Is` knows it by that
            let r = if link { copy_link(from, to) } else { fs::copy(from, to).map(|_| if let (Ok(t), Ok(f)) = (fs::metadata(from).and_then(|m| m.modified()), fs::File::open(to)) { let _ = f.set_modified(t); }) }.and_then(|_| fs::remove_file(from));
            if r.is_err() { let _ = fs::remove_file(to); }
            r
        }
        r => r,
    }
}
#[cfg(unix)] fn copy_link(from: &Path, to: &Path) -> io::Result<()> { std::os::unix::fs::symlink(fs::read_link(from)?, to) }
#[cfg(not(unix))] fn copy_link(_: &Path, _: &Path) -> io::Result<()> { Err(io::ErrorKind::Unsupported.into()) }

/// Before each write, rename and removal: a test makes that one fail, or ends the process there.
pub fn step(_at: &Path) -> io::Result<()> { #[cfg(test)] fault::hit(_at)?; Ok(()) }
/// A step taken back is tried again for a moment, `until` at most: on Windows a program that looks into a new file (a virus scanner) holds it shortly.
fn again(until: std::time::Instant, f: impl Fn() -> io::Result<()>) -> bool {
    loop { match f() { Ok(()) => return true, Err(e) if e.kind() == io::ErrorKind::NotFound => return false, Err(_) if std::time::Instant::now() >= until => return false, Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)) } }
}

impl Swap<'_> {
    /// The step is written down before it is done: `old` the file moved aside or in.
    fn note(&mut self, what: What, at: &Path, k: usize, old: &Path) -> io::Result<()> {
        use io::Write; step(at)?; let at = at.strip_prefix(self.top).unwrap_or(at); let is = Is::of(old);
        let at = at.to_str().map_or_else(|| Name::Other(at.into()), |s| Name::Text(s.into())); let mut l = serde_json::to_vec(&Line { what, at, k, is })?; l.push(b'\n');
        self.log.as_mut().map_or(Ok(()), |f| f.write_all(&l))
    }
    fn aside(&mut self, p: &Path) -> io::Result<()> { let n = self.done.len(); let k = self.kept.join(n.to_string()); self.note(What::Aside, p, n, p)?; step(p)?; mv(p, &k)?; self.done.push(Step::Aside(p.into(), k)); Ok(()) }
    fn put(&mut self, top: &Path, rel: &Path, from: &Path) -> io::Result<()> {
        // the folders on the way are real ones, as git makes them: a link there would lead the write out of the project
        let mut at = top.to_path_buf();
        for c in rel.parent().into_iter().flat_map(Path::components) {
            at.push(c);
            match fs::symlink_metadata(&at) { Ok(m) if m.is_dir() => continue, Ok(_) => self.aside(&at)?, Err(e) if e.kind() == io::ErrorKind::NotFound => {} Err(e) => return Err(e) }
            self.note(What::Folder, &at, 0, &at)?; step(&at)?; fs::create_dir(&at)?; self.done.push(Step::Folder(at.clone()));
        }
        let to = top.join(rel);
        if fs::symlink_metadata(from)?.is_dir() { if fs::symlink_metadata(&to).is_ok_and(|m| m.is_dir()) { return Ok(()) } if fs::symlink_metadata(&to).is_ok() { self.aside(&to)? } self.note(What::Folder, &to, 0, &to)?; step(&to)?; fs::create_dir(&to)?; self.done.push(Step::Folder(to)); return Ok(()) }
        if fs::symlink_metadata(&to).is_ok() { self.aside(&to)? }
        self.note(What::In, &to, 0, from)?; step(&to)?; mv(from, &to)?; self.done.push(Step::In(to, from.into())); Ok(())
    }
    /// Every step taken back, the last first; the files that could not be moved back.
    fn back(&mut self) -> Vec<PathBuf> {
        let mut lost = vec![]; let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while let Some(s) = self.done.pop() { match s {
            // back where it came from, so that taking back can itself be cut and go on later
            Step::In(p, from) => if !again(until, || { step(&p)?; mv(&p, &from).or_else(|_| fs::remove_file(&p)) }) && fs::symlink_metadata(&p).is_ok() { lost.push(p) },
            Step::Folder(p) => { again(until, || { step(&p)?; fs::remove_dir(&p) }); }
            Step::Aside(p, k) => if !again(until, || { step(&p)?; if let Some(d) = p.parent() { fs::create_dir_all(d)? } mv(&k, &p) }) { lost.push(p) },
        } }
        lost
    }
}
/// `gone` removed from `top` and every file of `new` (`written`) moved in; what was there goes to `kept`. All of it, or nothing.
pub fn swap(top: &Path, new: &Path, files: &[PathBuf], gone: &[PathBuf], kept: &Path) -> Result<(), Undone> {
    let steps = kept.with_extension("steps");
    let log = fs::File::create(&steps).map_err(|e| Undone { why: format!("{} could not be written: {e}", steps.display()), lost: vec![] })?;
    let mut s = Swap { top, kept, log: Some(log), done: vec![] };
    let mut go = || -> Result<(), (PathBuf, io::Error)> {
        // the removed first: a name whose case alone changed, and a file where a folder is to be
        for p in gone { let at = top.join(p); if fs::symlink_metadata(&at).is_ok_and(|m| !m.is_dir()) { s.aside(&at).map_err(|e| (p.clone(), e))? } }
        for p in files { s.put(top, p, &new.join(p)).map_err(|e| (p.clone(), e))? }
        // from here on it is done, and nothing is to be taken back
        s.log = None; step(top).and_then(|_| fs::rename(&steps, kept.with_extension("done"))).map_err(|e| (steps.clone(), e))
    };
    let r = go();
    r.map_err(|(p, e)| Undone { why: format!("{} could not be replaced: {e}", p.display()), lost: s.back().into_iter().map(|p| p.strip_prefix(top).map(Path::to_path_buf).unwrap_or(p)).collect() })
}

/// What a file is, to tell later whether it is still that one: a folder, or its kind, length and time.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
struct Is(u8, u64, u64);
impl Is {
    fn of(p: &Path) -> Option<Is> {
        let m = fs::symlink_metadata(p).ok()?; if m.is_dir() { return Some(Is(0, 0, 0)) }
        let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
        Some(Is(if m.file_type().is_symlink() { 2 } else { 1 }, m.len(), at))
    }
}
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)] enum What { Aside, In, Folder }
/// A path under the project; not every name is text.
#[derive(serde::Serialize, serde::Deserialize)] #[serde(untagged)] enum Name { Text(String), Other(std::ffi::OsString) }
#[derive(serde::Serialize, serde::Deserialize)] struct Line { what: What, at: Name, k: usize, is: Option<Is> }

/// The folder a restore works in: `n` the new files, `o` the old ones, `o.steps` its steps while it is at work, `who` its thread. Held by this
/// hub (`lock`, let go by the system when the hub is killed) until `Held` is dropped. The folder is new or empty.
pub fn begin(side: &Path, thread: &str) -> io::Result<Held> {
    for d in ["n", "o"] { step(side)?; fs::create_dir_all(side.join(d))? }
    fs::write(side.join("who"), thread)?; hold(side)
}
/// Let go by hand: a git started just then has the file too until it is on its way, and would hold on to the lock.
pub struct Held(fs::File);
impl Drop for Held { fn drop(&mut self) { let _ = self.0.unlock(); } }
/// Err(WouldBlock): another hub is at work there. A disk without locks has none.
fn hold(side: &Path) -> io::Result<Held> {
    let f = fs::OpenOptions::new().write(true).create(true).truncate(false).open(side.join("lock"))?;
    match f.try_lock() { Err(fs::TryLockError::WouldBlock) => Err(io::Error::new(io::ErrorKind::WouldBlock, "another Backplane is restoring this project")), _ => Ok(Held(f)) }
}
/// The git folder of the project `at` is in, and the project's own, read from the disk.
pub fn git_folder(at: &Path) -> Option<(PathBuf, PathBuf)> {
    at.ancestors().find_map(|d| { let g = d.join(".git"); if g.is_dir() { return Some((g, d.into())) } Some((d.join(fs::read_to_string(&g).ok()?.strip_prefix("gitdir:")?.trim()), d.into())) })
}
/// The steps a killed hub did in `top` and did not take back, and the files that are no longer as it left them. A step was done when its file
/// is no longer where it came from.
fn left_over(top: &Path, side: &Path) -> io::Result<(Vec<Step>, Vec<PathBuf>)> {
    let originals = match fs::read_dir(side.join("o")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((vec![], vec![])),
        Err(e) => return Err(e),
    };
    let mut originals = originals.peekable();
    let saved = originals.peek().is_some();
    let text = match fs::read(side.join("o.steps")) {
        Ok(text) => text,
        Err(_) if !saved => return Ok((vec![], vec![])),
        Err(e) => return Err(e),
    };
    // the last line may be cut short: its step was not begun
    let parsed = text.split_inclusive(|b| *b == b'\n').filter(|l| l.ends_with(b"\n")).map(serde_json::from_slice::<Line>).collect::<Result<Vec<_>, _>>();
    let lines: Vec<(What, PathBuf, usize, Option<Is>)> = match parsed {
        Ok(lines) => lines,
        Err(_) if !saved => return Ok((vec![], vec![])),
        Err(e) => return Err(e.into()),
    }.into_iter()
        .map(|l| (l.what, match l.at { Name::Text(s) => s.into(), Name::Other(s) => s.into() }, l.k, l.is)).collect();
    // A truncated log may have lost even a complete line for a saved original.
    let logged: std::collections::HashSet<_> = lines.iter().filter(|l| l.0 == What::Aside).map(|l| std::ffi::OsString::from(l.2.to_string())).collect();
    for entry in originals {
        if !logged.contains(&entry?.file_name()) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "missing restore step"))
        }
    }
    let is_there = |p: &Path| fs::symlink_metadata(p).is_ok(); let (mut done, mut changed) = (vec![], vec![]); let mut ours = std::collections::HashSet::new(); let mut made = std::collections::HashSet::new();
    for (what, p, _, is) in &lines { let at = top.join(p); match what {
        What::In => if !is_there(&side.join("n").join(p)) { if is.is_some() && Is::of(&at) == *is { ours.insert(*is); } else { changed.push(p.clone()) } },
        What::Folder => if Is::of(&at) == Some(Is(0, 0, 0)) { made.insert(at); }
        What::Aside => {}
    } }
    fn only(d: &Path, ours: &std::collections::HashSet<Option<Is>>) -> bool { fs::read_dir(d).is_ok_and(|e| e.flatten().all(|e| { let p = e.path(); match Is::of(&p) { Some(Is(0, ..)) => only(&p, ours), i => ours.contains(&i) } })) }
    for (what, p, k, is) in lines { let at = top.join(&p); match what {
        What::In => if ours.contains(&is) && !is_there(&side.join("n").join(&p)) { done.push(Step::In(at, side.join("n").join(p))) },
        What::Folder => if made.contains(&at) { done.push(Step::Folder(at)) },
        What::Aside => {
            let from = side.join("o").join(k.to_string()); let now = Is::of(&at);
            if !is_there(&from) { if now.is_none() { changed.push(p) } continue }
            // its place must be free, or have only what was put there; and no link of the person's on the way
            let free = match now { None => true, Some(Is(0, ..)) => made.contains(&at) && only(&at, &ours), i => ours.contains(&i) };
            let way = at.ancestors().skip(1).take_while(|d| *d != top).all(|d| match Is::of(d) { None | Some(Is(0, ..)) => true, i => ours.contains(&i) });
            // A changed destination blocks rollback, but its saved original
            // still needs its name in the recovery folder.
            if !free || !way {
                // Across disks a crash after copying can leave the original in place.
                if way && now == is { continue }
                changed.push(p)
            }
            done.push(Step::Aside(at, from))
        }
    } }
    changed.sort(); changed.dedup(); Ok((done, changed))
}
fn files_in(done: &[Step]) -> std::collections::HashSet<PathBuf> { done.iter().filter_map(|s| match s { Step::Aside(p, _) | Step::In(p, _) => Some(p.clone()), Step::Folder(_) => None }).collect() }
fn files_of(done: &[Step]) -> usize { files_in(done).len() }
/// A restore in `top` a killed hub did not end: its thread, and how many files are half way. None while a hub is at work there.
pub fn cut(top: &Path, side: &Path) -> Option<(String, usize)> {
    if !side.join("o.steps").is_file() { return None } let _l = hold(side).ok()?;
    // a file changed since then may have its step in `done` as well, and counts once; steps that cannot be read count as one
    let n = left_over(top, side).map_or(1, |(done, changed)| { let mut all = files_in(&done); all.extend(changed.iter().map(|p| top.join(p))); all.len() });
    (n > 0).then(|| (fs::read_to_string(side.join("who")).unwrap_or_default(), n))
}
/// The files of such a restore put back as they were before it: how many. When one was changed since, nothing is touched: the old files go to a
/// folder of their own, under their names, and Err says so; the next call then finds nothing to put back.
pub fn put_back(top: &Path, side: &Path) -> Result<usize, String> {
    if !side.is_dir() { return Ok(0) } let lock = hold(side).map_err(|e| e.to_string())?; if !side.join("o.steps").is_file() { return Ok(0) }
    let (done, changed) = match left_over(top, side) {
        Ok(pair) => pair,
        Err(e) => {
            drop(lock);
            let to = side.with_extension(crate::agents::now_s().to_string());
            fs::rename(side, &to).map_err(|err| err.to_string())?;
            return Err(format!("cannot read restore steps ({e}). The original files are in {}", to.join("o").display()))
        }
    };
    let n = files_of(&done); let some = |v: &[PathBuf]| format!("{}{}", v.iter().take(5).map(|p| p.to_string_lossy()).collect::<Vec<_>>().join(", "), if v.len() > 5 { format!(" and {} more", v.len() - 5) } else { String::new() });
    if !changed.is_empty() {
        // Retire the entire recovery folder first. Even if naming one file fails,
        // another attempt must never clean up a half-organized set of originals.
        drop(lock);
        let to = side.with_extension(crate::agents::now_s().to_string());
        fs::rename(side, &to).map_err(|e| e.to_string())?;
        for s in done.iter().rev() {
            if let Step::Aside(p, k) = s {
                let dest = to.join("files").join(p.strip_prefix(top).unwrap());
                let old = to.join(k.strip_prefix(side).unwrap());
                fs::create_dir_all(dest.parent().unwrap()).and_then(|_| fs::rename(old, dest))
                    .map_err(|e| format!("could not organize the saved originals in {}: {e}", to.display()))?;
            }
        }
        return Err(format!("an earlier restore was cut in the middle, and changed since then: {}. So its old files were not put back; they are in {}. Do this again to go on without them", some(&changed), to.join("files").display()))
    }
    let kept = side.join("o"); let mut s = Swap { top, kept: &kept, log: None, done }; let lost: Vec<PathBuf> = s.back().into_iter().map(|p| p.strip_prefix(top).map(Path::to_path_buf).unwrap_or(p)).collect();
    if !lost.is_empty() { return Err(format!("an earlier restore was cut in the middle, and these files could not be put back: {}. They are in {}", some(&lost), side.display())) }
    drop(lock); let _ = fs::remove_dir_all(side); Ok(n)
}

#[cfg(test)]
pub mod fault {
    use super::*;
    /// The steps under a folder, counted from 1: these of them fail, or end the process.
    pub struct Fault { pub under: PathBuf, pub at: Vec<usize>, pub kill: bool, pub seen: usize }
    static ALL: std::sync::Mutex<Vec<Fault>> = std::sync::Mutex::new(vec![]);
    pub fn set(under: &Path, at: &[usize], kill: bool) { clear(under); ALL.lock().unwrap().push(Fault { under: under.into(), at: at.into(), kill, seen: 0 }) }
    /// How many steps there were.
    pub fn clear(under: &Path) -> usize { let mut a = ALL.lock().unwrap(); a.iter().position(|f| f.under == under).map_or(0, |i| a.remove(i).seen) }
    pub fn hit(p: &Path) -> io::Result<()> {
        let mut a = ALL.lock().unwrap(); let Some(f) = a.iter_mut().find(|f| p.starts_with(&f.under)) else { return Ok(()) };
        f.seen += 1; if !f.at.contains(&f.seen) { return Ok(()) } if f.kill { std::process::abort() } Err(io::Error::other("made to fail"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tree(d: &Path) -> Vec<(PathBuf, Vec<u8>)> { let mut v: Vec<_> = written(d).unwrap().into_iter().map(|p| { let b = fs::read(d.join(&p)).unwrap_or_default(); (p, b) }).collect(); v.sort(); v }
    fn put(d: &Path, files: &[(&str, &str)]) { for (p, t) in files { let p = d.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, t).unwrap() } }
    #[test] fn broken_restore_log_keeps_the_originals() {
        let d = crate::plat::tmp::dir("swap-log");
        let side = d.join("side");
        for (i, log) in ["broken\n", "cut short"].iter().enumerate() {
            let side = side.join(i.to_string());
            put(&side, &[("o/0", "original"), ("o.steps", log)]);
            let err = put_back(&d, &side).unwrap_err();
            let folder = Path::new(err.split_once("files are in ").unwrap().1);
            assert_eq!(fs::read_to_string(folder.join("0")).unwrap(), "original");
            assert_eq!(put_back(&d, &side), Ok(0));
        }
    }
    #[test] fn broken_restore_log_without_originals_can_be_cleaned_up() {
        let d = crate::plat::tmp::dir("swap-empty");
        let side = d.join("side");
        for empty in [false, true] {
            put(&side, &[("o.steps", "broken\n")]);
            if empty { fs::create_dir(side.join("o")).unwrap() }
            assert_eq!(put_back(&d, &side), Ok(0));
            assert!(!side.exists());
        }
    }
    #[test] fn files_and_folders_change_places_and_a_step_that_fails_takes_all_back() {
        let d = crate::plat::tmp::dir("swap"); let (top, new) = (d.join("top"), d.join("new"));
        put(&top, &[("a", "old"), ("was-file", "f"), ("was-dir/x", "x"), ("gone/deep", "g"), ("other", "o")]); put(&new, &[("a", "new"), ("was-file/in", "i"), ("was-dir", "d"), ("fresh/one", "1")]);
        let (files, gone) = (written(&new).unwrap(), ["gone/deep", "was-dir/x", "was-file", "not-there"].map(PathBuf::from));
        let before = tree(&top);
        // the last file's source is missing: everything before it is taken back
        let mut bad = files.clone(); bad.push("missing".into()); let kept = d.join("kept0"); fs::create_dir(&kept).unwrap();
        let copy = d.join("new2"); put(&copy, &[("a", "new"), ("was-file/in", "i"), ("was-dir", "d"), ("fresh/one", "1")]);
        let e = swap(&top, &copy, &bad, &gone, &kept).unwrap_err(); assert!(e.why.starts_with("missing could not be replaced: ") && e.lost.is_empty(), "{e:?}");
        assert_eq!(tree(&top), before); assert!(!top.join("fresh").exists()); assert_eq!(fs::read_dir(&kept).unwrap().count(), 0);
        let kept = d.join("kept1"); fs::create_dir(&kept).unwrap(); swap(&top, &new, &files, &gone, &kept).unwrap();
        assert_eq!(tree(&top).into_iter().filter(|(p, _)| p != Path::new("gone")).collect::<Vec<_>>(), [("a", "new"), ("fresh/one", "1"), ("other", "o"), ("was-dir", "d"), ("was-file/in", "i")].map(|(p, t)| (PathBuf::from(p), t.as_bytes().to_vec())));
    }
    #[cfg(unix)] #[test] fn a_link_on_the_way_is_replaced_and_never_followed() {
        let d = crate::plat::tmp::dir("swap-link"); let (top, new, out) = (d.join("top"), d.join("new"), d.join("out")); fs::create_dir_all(&top).unwrap(); put(&out, &[("f", "mine")]);
        std::os::unix::fs::symlink(&out, top.join("dir")).unwrap(); put(&new, &[("dir/f", "theirs")]); let kept = d.join("kept"); fs::create_dir(&kept).unwrap();
        swap(&top, &new, &written(&new).unwrap(), &[], &kept).unwrap();
        assert_eq!((fs::read_to_string(out.join("f")).unwrap(), fs::read_to_string(top.join("dir/f")).unwrap()), ("mine".into(), "theirs".into()));
        // a submodule's place, an empty folder, where a link to a folder is
        std::os::unix::fs::symlink(&out, top.join("mod")).unwrap(); fs::create_dir(new.join("mod")).unwrap(); let kept = d.join("kept2"); fs::create_dir(&kept).unwrap(); swap(&top, &new, &["mod".into()], &[], &kept).unwrap(); assert!(fs::symlink_metadata(top.join("mod")).unwrap().is_dir());
    }
    #[test] fn a_name_that_changes_only_in_case_is_put_and_taken_back_with_its_file() {
        let d = crate::plat::tmp::dir("swap-case"); let (top, new) = (d.join("top"), d.join("new")); put(&top, &[("readme.md", "old")]); put(&new, &[("README.md", "text")]); let was = tree(&top);
        let kept = d.join("kept0"); fs::create_dir(&kept).unwrap(); let e = swap(&top, &new, &["README.md".into(), "missing".into()], &["readme.md".into()], &kept).unwrap_err(); assert!(e.lost.is_empty(), "{e:?}"); assert_eq!(tree(&top), was);
        put(&new, &[("README.md", "text")]); let kept = d.join("kept1"); fs::create_dir(&kept).unwrap(); swap(&top, &new, &["README.md".into()], &["readme.md".into()], &kept).unwrap(); assert_eq!(tree(&top), [("README.md".into(), b"text".to_vec())]);
    }
    #[test] fn two_spellings_are_one_file_only_where_the_disk_says_so() {
        let d = crate::plat::tmp::dir("swap-one"); put(&d, &[("Docs/A", "x")]); let ignores = d.join("docs/a").exists(); let one = |a: &str, b: &str| one_file(&d, Path::new(a), Path::new(b));
        assert_eq!(one("Docs/A", "docs/a"), ignores); assert_eq!(one("Docs/A", "Docs/a"), ignores); assert!(!one("Docs/A", "Docs/b"));
        if !ignores { put(&d, &[("docs/a", "x")]); assert!(!one("Docs/A", "docs/a")); #[cfg(unix)] { std::os::unix::fs::symlink("A", d.join("Docs/a")).unwrap(); assert!(!one("Docs/A", "Docs/a")); } }
    }
    /// Each step fails in turn, and then one of the steps back as well: every file is as it was.
    #[test] fn whichever_step_fails_every_file_is_as_it_was() {
        let d = crate::plat::tmp::dir("swap-each"); let (top, new) = (d.join("top"), d.join("new"));
        let old = [("a", "old"), ("was-file", "f"), ("was-dir/x", "x"), ("gone/deep", "g"), ("readme.md", "r"), ("other", "o")]; let fresh = [("a", "new"), ("was-file/in/deep", "i"), ("was-dir", "d"), ("fresh/one", "1"), ("README.md", "R")];
        let gone = ["gone/deep", "was-dir/x", "was-file", "readme.md"].map(PathBuf::from); put(&top, &old); let was = tree(&top); let mut n = 0; let mut tried = 0;
        loop {
            n += 1; let mut m = 0;
            loop { // m: a step after n fails too, until there are no more
                let _ = fs::remove_dir_all(&new); put(&new, &fresh); let kept = d.join("kept"); let _ = fs::remove_dir_all(&kept); fs::create_dir(&kept).unwrap(); let files = written(&new).unwrap();
                fault::set(&top, &if m == 0 { vec![n] } else { vec![n, n + m] }, false); let r = swap(&top, &new, &files, &gone, &kept); let seen = fault::clear(&top); tried += 1;
                if seen < n { r.unwrap(); assert!(n > 12, "{n}"); println!("{} steps, {tried} ways to fail", n - 1); return }
                let e = r.unwrap_err(); assert!(e.lost.is_empty(), "{n} {m}: {e:?}"); assert_eq!(tree(&top), was, "{n} {m}"); assert_eq!(fs::read_dir(&kept).unwrap().count(), 0);
                if m > 0 && seen < n + m { break } m += 1;
            }
        }
    }
    #[test] fn interrupted_copy_leaves_the_original_and_rolls_back_the_rest() {
        let d = crate::plat::tmp::dir("swap-copy");
        let top = d.join("top");
        let side = d.join("undo");
        put(&top, &[("a", "first"), ("b", "second")]);
        drop(begin(&side, "t").unwrap());
        let kept = side.join("o");
        let mut swap = Swap { top: &top, kept: &kept, log: Some(fs::File::create(side.join("o.steps")).unwrap()), done: vec![] };
        swap.aside(&top.join("a")).unwrap();
        let b = top.join("b");
        swap.note(What::Aside, &b, 1, &b).unwrap();
        fs::copy(&b, kept.join("1")).unwrap();
        drop(swap);
        assert_eq!(put_back(&top, &side), Ok(1));
        assert_eq!(fs::read_to_string(top.join("a")).unwrap(), "first");
        assert_eq!(fs::read_to_string(b).unwrap(), "second");
    }
    #[test] fn edited_after_interruption_keeps_the_original_under_its_name() {
        let d = crate::plat::tmp::dir("swap-name");
        let top = d.join("top");
        let side = d.join("undo");
        put(&top, &[("a", "original")]);
        drop(begin(&side, "t").unwrap());
        let kept = side.join("o");
        let mut swap = Swap { top: &top, kept: &kept, log: Some(fs::File::create(side.join("o.steps")).unwrap()), done: vec![] };
        swap.aside(&top.join("a")).unwrap();
        drop(swap);
        put(&top, &[("a", "new edit")]);
        assert_eq!(cut(&top, &side), Some(("t".into(), 1)), "one file, counted once");
        let err = put_back(&top, &side).unwrap_err();
        let folder = err.split_once("they are in ").unwrap().1.split_once(". Do this again").unwrap().0;
        assert_eq!(fs::read_to_string(Path::new(folder).join("a")).unwrap(), "original");
        assert_eq!(fs::read_to_string(top.join("a")).unwrap(), "new edit");
    }
    #[test] fn a_file_that_cannot_be_moved_back_is_named_and_kept() {
        let d = crate::plat::tmp::dir("swap-lost"); let top = d.join("top"); put(&top, &[("a", "old")]); let kept = d.join("kept"); fs::create_dir(&kept).unwrap();
        let mut s = Swap { top: &top, kept: &kept, log: None, done: vec![] }; s.aside(&top.join("a")).unwrap(); fs::create_dir_all(top.join("a/in-the-way")).unwrap();
        assert_eq!(s.back(), [top.join("a")]); assert_eq!(fs::read_to_string(kept.join("0")).unwrap(), "old");
    }
}
