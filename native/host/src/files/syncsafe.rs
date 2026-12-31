//! The safety core under every mirror of a design on another machine (remote KiCad, remote SolidCraft): what a file's three hashes mean,
//! one way to write a file that a reader never sees half-written, one writer at a time per folder, and when a folder being saved has
//! settled enough to send. Editor-agnostic and free of the transport (net/farblob.rs moves the bytes; kicad/remote.rs and the SolidCraft
//! mirror decide with this).
//!
//! The three hashes of a file (`None`: the file is not there):
//!   - base:   what both sides last agreed it was (the mirror's record, written after every pull and every accepted push);
//!   - local:  what the mirror's folder holds now (the person's editor saves here);
//!   - remote: what the owning machine holds now (its agents' `kicad_edit` / `solidcraft_*` save there).
//! A side that still equals base did not change, so the other side's version wins without loss; when both moved to different contents
//! neither is overwritten: that is a conflict, kept for the person to resolve (Reload the remote copy, or save theirs as a labelled copy).
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, AtomicUsize, Ordering}, Arc, LazyLock, Mutex},
};

/// What to do with one file, from its three hashes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// both sides hold the same (or neither has it): only the record moves to it
    InSync,
    /// only the owning machine changed it (or made or removed it): take its version (delete the local file when it is gone there)
    TakeRemote,
    /// only the mirror changed it (or made or removed it): send it
    PushLocal,
    /// both changed it differently: touch neither, ask the person
    Conflict,
}

/// The three-way decision. Never answers TakeRemote over a local change, nor PushLocal over a remote one.
pub fn decide(base: Option<&str>, local: Option<&str>, remote: Option<&str>) -> Decision {
    if local == remote { return Decision::InSync }
    if local == base { return Decision::TakeRemote }
    if remote == base { return Decision::PushLocal }
    Decision::Conflict
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Write `bytes` to `path` so that a reader (the editor, a watcher, a manifest) sees the old file or the new one, never part of one: a
/// temporary file beside it (its own name: two writes into one folder never share one), flushed, renamed over, the folder flushed.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_unflushed(path, bytes)?;
    let _ = sync_dir(folder(path));
    Ok(())
}

fn folder(path: &Path) -> &Path { path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new(".")) }

/// The bytes of this one file to the disk, before it gets its name: a half-written file under its name would look like the person's own edit after a power cut.
fn flush(f: &std::fs::File, _tmp: &Path) -> std::io::Result<()> {
    if !cfg!(test) { f.sync_all()?; } // (tests go by `SAFE`: a real flush waits for whatever else the disk writes)
    #[cfg(test)] tests::flushed_file(_tmp);
    Ok(())
}

/// `write_atomic` without the flush of the folder: for a pull of many files, which flushes each folder once (`Folders`).
pub fn write_unflushed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(test)] tests::before_write(path)?;
    let tmp = temp_beside(path);
    let r = write_temp(path, &tmp, bytes).and_then(|()| name(&tmp, path));
    if r.is_err() { let _ = std::fs::remove_file(&tmp); }
    #[cfg(test)] tests::snap(path);
    r
}

fn temp_beside(path: &Path) -> PathBuf {
    let name = path.file_name().map_or_else(|| "f".into(), |n| n.to_string_lossy().into_owned());
    folder(path).join(format!(".{name}.bp-tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)))
}
/// `bytes`, on their way to `path`, in `tmp` and on the disk.
fn write_temp(path: &Path, tmp: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(folder(path))?;
    let mut f = std::fs::File::create(tmp)?; f.write_all(bytes)?; flush(&f, tmp)
}
fn name(tmp: &Path, path: &Path) -> std::io::Result<()> { #[cfg(test)] tests::landed(tmp, path); crate::plat::fs::rename(tmp, path) }

fn sync_dir(d: &Path) -> std::io::Result<()> {
    #[cfg(test)] { tests::did("folder", d); tests::saved_now(d); tests::FLUSHED.lock().unwrap().push(d.to_path_buf()); if tests::BAD.lock().unwrap().iter().any(|b| b == d) { return Err(std::io::Error::other("no")) } }
    if cfg!(test) { Ok(()) } else { crate::plat::fs::sync_dir(d) }
}

/// The folders one pull has to flush before it saves its record. The record must never name a version whose file name is not on the disk yet:
/// after a power cut the old bytes under a new base would look like the person's own edit and be sent over the owner's.
#[derive(Default)]
pub struct Folders(std::collections::BTreeSet<PathBuf>);
impl Folders {
    /// `rel` of `root` is about to be written: its folder, and for each folder not made yet the one it will be in.
    pub fn writes(&mut self, root: &Path, rel: &str) { self.add(root, &root.join(rel), |d| !d.exists()) }
    /// `rel` is there already and only the record moves to it. A pull that was killed may have left it, so nothing above it is known to be flushed.
    pub fn found(&mut self, root: &Path, rel: &str) { self.add(root, &root.join(rel), |_| true) }
    fn add(&mut self, root: &Path, path: &Path, up: impl Fn(&Path) -> bool) {
        let mut d = folder(path);
        loop {
            self.0.insert(d.to_path_buf());
            match d.parent() { Some(p) if d != root && up(d) => d = p, _ => break }
        }
    }
    /// Each folder once, off the async threads and many at a time, as the files are.
    pub async fn flush(self) -> Result<(), String> { tokio::task::spawn_blocking(move || self.flush_here()).await.map_err(|e| e.to_string())? }
    /// The same, on this thread and some more. A folder that is gone holds no file to keep, and a disk that cannot flush a folder is left at that, as `write_atomic` does.
    fn flush_here(&self) -> Result<(), String> {
        use std::io::ErrorKind::{InvalidInput, NotFound, Unsupported};
        let dirs: Vec<&PathBuf> = self.0.iter().collect();
        at_once(dirs.len(), |i| match sync_dir(dirs[i]) {
            Err(e) if !matches!(e.kind(), NotFound | InvalidInput | Unsupported) => Err(format!("could not flush {} to the disk: {e}", dirs[i].display())),
            _ => Ok(()),
        })
    }
}

/// `f` of 0 to `n`, as many at a time as a pull writes files. After an error no more are begun; the first is the answer.
fn at_once(n: usize, f: impl Fn(usize) -> Result<(), String> + Sync) -> Result<(), String> {
    let (next, bad) = (AtomicUsize::new(0), Mutex::new(None));
    let work = || while bad.lock().unwrap().is_none() {
        let i = next.fetch_add(1, Ordering::Relaxed); if i >= n { break }
        if let Err(e) = f(i) { bad.lock().unwrap().get_or_insert(e); }
    };
    // (this thread works too, so a machine that gives no more threads still gets through)
    std::thread::scope(|s| { for _ in 1..n.min(super::mirrorfetch::WRITES) { if std::thread::Builder::new().spawn_scoped(s, &work).is_err() { break } } work() });
    bad.into_inner().unwrap().map_or(Ok(()), Err)
}

/// What a pull is bringing: a file and the owner's hash of it, None for one the owner removed. The record holds it from before the first file is touched
/// until the pull is whole.
pub type Incoming = BTreeMap<String, Option<String>>;

/// After a pull that was killed: a file here with exactly the hash that pull was bringing (or gone, as it was to be) came from the owner, so that hash is its
/// base. Without this it looks like the person's own edit. A file anybody edited has another hash, keeps its old base and stays theirs.
pub async fn take_arrived(root: &Path, bases: &mut BTreeMap<String, String>, incoming: &mut Incoming, local: &BTreeMap<String, String>) -> Result<(), String> {
    let mut folders = Folders::default();
    incoming.retain(|rel, sha| {
        if local.get(rel) != sha.as_ref() { return true }
        folders.found(root, rel);
        match sha { Some(sha) => { bases.insert(rel.clone(), sha.clone()); } None => { bases.remove(rel); } }
        false
    });
    folders.flush().await
}

/// Whether `name` is one of `write_atomic`'s temporary files (a manifest never lists one, a watcher never sends one).
pub fn is_temp(name: &str) -> bool { name.starts_with('.') && name.contains(".bp-tmp-") }

/// Exactly the names `write_atomic` makes (a dot, the file's name, `.bp-tmp-`, digits, `-`, digits), as git's ignore rules can say it: what begins like one,
/// but not with another character after `.bp-tmp-`, nor with a second dash. scripts/init.sh writes the same.
pub const IGNORE: &str = ".*.bp-tmp-[0-9]*-[0-9]*\n!.*.bp-tmp-*[!0-9-]*\n!.*.bp-tmp-*-*-*\n";
/// Before a snapshot or commit: `IGNORE` is at the top of the repository's own `info/exclude`, so git takes no temp file of a write under way for a file of the
/// project (and does not fail on one that is gone before it is read). A rule, not a pathspec on each `add`: it is for files git does not track, so one that an
/// earlier commit took in leaves with the next once it is gone, and the `add` itself stays as it is. At the top, as the last rule that fits a name decides:
/// the person's own lines there and in a `.gitignore` count for more. Their global ignore file (core.excludesFile) does not, git ranks it below this one: a name it
/// hides that starts with a dot, holds `.bp-tmp-` and is not one of ours (`.n.bp-tmp-1-2.bak` under a global `*.bak`) is shown again. A file that cannot be written leaves things as they were. `git_dir`: a checkout's own (a worktree's names the common one,
/// whose rules count).
pub fn keep_out_of_git(git_dir: &str) {
    let own = Path::new(git_dir);
    let common = std::fs::read_to_string(own.join("commondir")).map_or_else(|_| own.to_path_buf(), |c| own.join(c.trim()));
    let _ = change_exclude(&common, |have| (!have.windows(IGNORE.len()).any(|w| w == IGNORE.as_bytes())).then(|| [b"# Backplane: its files that are being written\n", IGNORE.as_bytes(), have].concat()));
}
/// `/.backplane/`, where the threads' worktrees are, in the `info/exclude` of a repository (its common git folder), once. A thread's worktree waits for it, so
/// where the file cannot be put in place whole (its folder takes no new file, a link to one that is not there yet) it is added to as it is.
pub fn keep_worktrees_out_of_git(common: &Path) -> std::io::Result<()> {
    const LINES: &[u8] = b"\n# Backplane thread worktrees\n/.backplane/\n";
    let whole = change_exclude(common, |have| (!have.split(|b| *b == b'\n').any(|l| l.strip_suffix(b"\r").unwrap_or(l) == b"/.backplane/")).then(|| [have, LINES].concat()));
    if whole.is_ok() || crate::copy::on() { return whole }
    let _one = EXCLUDE.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::OpenOptions::new().append(true).create(true).open(common.join("info/exclude")).and_then(|mut f| std::io::Write::write_all(&mut f, LINES))
}
/// One more line of `info/exclude`, once: a file Backplane keeps in a project and that is not the project's to track.
pub fn keep_line_out_of_git(common: &Path, line: &str) -> std::io::Result<()> {
    change_exclude(common, |have| (!have.split(|b| *b == b'\n').any(|l| l.strip_suffix(b"\r").unwrap_or(l) == line.as_bytes()))
        .then(|| [have, if have.is_empty() || have.ends_with(b"\n") { b"" } else { b"\n" }, line.as_bytes(), b"\n"].concat()))
}
/// One writer of an `info/exclude` at a time.
static EXCLUDE: Mutex<()> = Mutex::new(());
/// `info/exclude` as `to` makes it from what it holds now (None: nothing to do, which costs one read). One writer at a time, and never half a file. It stays
/// where a link leads, with its rights. Written meanwhile by another program, it is read again.
fn change_exclude(common: &Path, to: impl Fn(&[u8]) -> Option<Vec<u8>>) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind::NotFound, Write};
    let file = common.join("info/exclude");
    let read = || match std::fs::read(&file) { Err(e) if e.kind() == NotFound => Ok(vec![]), r => r };
    if to(&read()?).is_none() { return Ok(()) }
    if crate::copy::on() { return Err(Error::other("a hub on a copy writes in no repository")) }
    let _one = EXCLUDE.lock().unwrap_or_else(|e| e.into_inner());
    for _ in 0..5 {
        let have = read()?; let Some(new) = to(&have) else { return Ok(()) };
        std::fs::create_dir_all(common.join("info"))?;
        let real = if std::fs::symlink_metadata(&file).is_ok() { std::fs::canonicalize(&file)? } else { file.clone() };
        let tmp = folder(&real).join(format!(".exclude.bp-tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let done = (|| {
            let mut f = std::fs::File::create(&tmp)?; f.write_all(&new)?;
            if let Ok(m) = std::fs::metadata(&real) { f.set_permissions(m.permissions())?; }
            f.sync_all()?; drop(f);
            if read()? != have { return Ok(false) }
            crate::plat::fs::rename(&tmp, &real).map(|()| true)
        })();
        if !matches!(done, Ok(true)) { let _ = std::fs::remove_file(&tmp); }
        if done? { return Ok(()) }
    }
    Err(Error::other("info/exclude is being written by another program"))
}

/// The lock one folder's writers share: a push that checks the hashes and then writes holds it across both, so two pushes (two machines,
/// or a push and this machine's own pull) never interleave between the check and the rename.
pub async fn folder_guard(root: &Path) -> tokio::sync::OwnedMutexGuard<()> {
    static M: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
    let key = crate::plat::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let m = { let mut g = M.lock().unwrap(); if g.len() > 256 { g.retain(|_, v| Arc::strong_count(v) > 1) } g.entry(key).or_default().clone() };
    m.lock_owned().await
}

/// Why a set of writes was not done. The files are as they were.
#[derive(Debug)]
pub enum NotWritten {
    /// These (by their place in the set) were saved by somebody else in the meantime.
    Changed(Vec<usize>),
    Failed(String),
}
impl std::fmt::Display for NotWritten {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { match self { Self::Changed(_) => f.write_str("a file changed there while this was being saved"), Self::Failed(e) => f.write_str(e) } }
}

/// Temp files, each removed at the end unless it got its name (then its place is empty).
struct Temps(Vec<PathBuf>);
impl Drop for Temps { fn drop(&mut self) { for t in self.0.iter().filter(|t| !t.as_os_str().is_empty()) { let _ = std::fs::remove_file(t); } } }

/// The temp files a hub that is gone left in `dir` (a power cut in the middle of a set of writes): a commit of the project would take them in. One of
/// another process that is a minute old is no write under way; should it be one, that write fails and its files are put back.
fn sweep(dir: &Path) {
    let (me, old) = (std::process::id().to_string(), std::time::Duration::from_secs(60));
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name(); let name = name.to_string_lossy(); if !is_temp(&name) { continue }
        let Some((pid, seq)) = name.rsplit_once(".bp-tmp-").and_then(|n| n.1.split_once('-')) else { continue };
        if pid == me || [pid, seq].iter().any(|n| n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit())) { continue }
        if e.metadata().is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|t| t > old))) { let _ = std::fs::remove_file(e.path()); }
    }
}

/// A set of writes that either all land or none do. Every file is flushed under a temporary name, many at once, before the first gets its own; they get
/// their names in the order given; then each folder is flushed once. Only then is it done: whoever is told so counts on it after a power cut. (A cut before
/// that leaves each file whole, the old one or the new one.) A file that is no longer what it was when this began is somebody's save: then nothing is
/// written. If a name or a folder's flush fails, the previous bytes are put back, but for a file saved again since. The caller holds the folder's guard.
pub fn write_all_or_none(files: &[(PathBuf, Vec<u8>)]) -> Result<(), NotWritten> {
    let before: Vec<Option<Vec<u8>>> = files.iter().map(|(p, _)| {
        crate::kept::read(p).map_err(|e| NotWritten::Failed(format!("read {}: {e}", p.display())))
    }).collect::<Result<_, _>>()?;
    let (mut folders, mut made) = (Folders::default(), std::collections::BTreeSet::new());
    for dir in files.iter().map(|(p, _)| folder(p)).collect::<std::collections::BTreeSet<_>>() {
        sweep(dir);
        made.extend(dir.ancestors().take_while(|d| !d.as_os_str().is_empty() && !d.exists()).map(Path::to_path_buf));
    }
    for (p, _) in files { folders.add(Path::new(""), p, |d| !d.exists()) }
    let mut temps = Temps(files.iter().map(|(p, _)| temp_beside(p)).collect());
    let failed = |i: usize, e: std::io::Error| format!("write {}: {e}", files[i].0.display());
    // the files from 0 to `n` have their names already. One that no longer holds what this set wrote is somebody's save since, and stays
    let undo = |n: usize, temps: Temps| {
        for ((p, new), old) in files.iter().zip(&before).take(n) {
            if !std::fs::read(p).is_ok_and(|is| is == *new) { continue }
            let _ = match old { Some(old) => write_unflushed(p, old), None => std::fs::remove_file(p) };
        }
        drop(temps);
        for d in made.iter().rev() { let _ = std::fs::remove_dir(d); } // (a folder somebody put a file in stays)
        if n > 0 { let _ = folders.flush_here(); }
    };
    if let Err(e) = at_once(files.len(), |i| {
        #[cfg(test)] tests::before_write(&files[i].0).map_err(|e| failed(i, e))?;
        write_temp(&files[i].0, &temps.0[i], &files[i].1).map_err(|e| failed(i, e))
    }) { undo(0, temps); return Err(NotWritten::Failed(e)) }
    let changed: Vec<usize> = (0..files.len()).filter(|&i| crate::kept::read(&files[i].0).map_or(true, |now| now != before[i])).collect();
    if !changed.is_empty() { undo(0, temps); return Err(NotWritten::Changed(changed)) }
    for i in 0..files.len() {
        if let Err(e) = name(&temps.0[i], &files[i].0) { undo(i, temps); return Err(NotWritten::Failed(failed(i, e))) }
        temps.0[i] = PathBuf::new();
        #[cfg(test)] tests::snap(&files[i].0);
    }
    if let Err(e) = folders.flush_here() { undo(files.len(), temps); return Err(NotWritten::Failed(e)) }
    Ok(())
}

/// When a folder being saved has settled: an editor's save writes several files one after another (a schematic and each of its sheets,
/// a board and its project file), so the mirror sends only once the folder's signature has been seen unchanged twice in a row, and not
/// again until it moves. `observe` is given the signature of each look (the files' hashes, or names, sizes and times).
#[derive(Default)]
pub struct Settle { seen: Option<u64>, sent: Option<u64> }
impl Settle {
    /// true once: when `sig` is the same as the look before and has not been sent yet.
    pub fn observe(&mut self, sig: u64) -> bool {
        let steady = self.seen == Some(sig);
        self.seen = Some(sig);
        if steady && self.sent != Some(sig) { self.sent = Some(sig); true } else { false }
    }
    /// What was sent did not land (a refusal, the machine away): the same signature is sent again at the next steady look.
    pub fn retry(&mut self) { self.sent = None }
}

/// A folder's signature from its files' `(rel, hash)` pairs, order-free.
pub fn signature<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut v: Vec<_> = files.into_iter().collect(); v.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new(); v.hash(&mut h); h.finish()
}

/// A lock holder another machine asked for, made its own: always `pid:remote-<link>-<what it asked>`, so no machine can take over,
/// renew or release a lock held by this machine's agents, its shell helpers, or another machine.
pub fn remote_holder(link: &str, asked: &str) -> String {
    let prefix = format!("pid:remote-{link}-");
    let tail = asked.strip_prefix(&prefix).unwrap_or(asked);
    let tail: String = tail.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).take(96).collect();
    format!("{prefix}{}", if tail.is_empty() { "editor" } else { &tail })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use Decision::*;
    /// Every flush of a folder in this process, and the folders whose flush fails.
    pub static FLUSHED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    pub static BAD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    /// Writes to refuse: a path, and how many times.
    pub static REFUSE: Mutex<Vec<(PathBuf, usize)>> = Mutex::new(Vec::new());
    /// Mirrors of which a copy is kept before and after each write: exactly what a kill at that moment leaves on the disk.
    static SNAPS: Mutex<Vec<(PathBuf, PathBuf, usize)>> = Mutex::new(Vec::new());
    pub fn before_write(path: &Path) -> std::io::Result<()> {
        snap(path);
        match REFUSE.lock().unwrap().iter_mut().find(|(p, n)| p == path && *n > 0) { Some((_, n)) => { *n -= 1; Err(std::io::Error::other("refused")) } None => Ok(()) }
    }
    pub fn snap(path: &Path) {
        if let Some((root, to, n)) = SNAPS.lock().unwrap().iter_mut().find(|(root, ..)| path.starts_with(root)) { copy(root, &to.join(n.to_string())); *n += 1 }
    }
    /// Temp files whose bytes are on the disk, and files that got their name without that: after a power cut only half of such a file is there.
    pub static SAFE: Mutex<std::collections::BTreeSet<PathBuf>> = Mutex::new(std::collections::BTreeSet::new());
    static HALF: Mutex<std::collections::BTreeSet<PathBuf>> = Mutex::new(std::collections::BTreeSet::new());
    pub fn landed(tmp: &Path, path: &Path) { did("named", path); let safe = SAFE.lock().unwrap().remove(tmp); let mut h = HALF.lock().unwrap(); if safe { h.remove(path); } else { h.insert(path.to_path_buf()); } }
    /// In a folder being watched: what was done, in order ("flushed" a temp file, "named" a file, flushed a "folder").
    static DID: Mutex<Vec<(PathBuf, Vec<(&'static str, String)>)>> = Mutex::new(Vec::new());
    pub fn did(what: &'static str, p: &Path) { for (root, all) in DID.lock().unwrap().iter_mut() { if let Ok(r) = p.strip_prefix(root) { all.push((what, r.to_string_lossy().replace('\\', "/"))) } } }
    fn watched<T>(root: &Path, f: impl FnOnce() -> T) -> (T, Vec<(&'static str, String)>) {
        DID.lock().unwrap().push((root.to_path_buf(), vec![])); let t = f();
        let mut g = DID.lock().unwrap(); let i = g.iter().position(|d| d.0 == root).unwrap(); (t, g.remove(i).1)
    }
    /// Somebody else's save: when the first temp file under a folder is on the disk, this file gets these bytes.
    pub static EDITS: Mutex<Vec<(PathBuf, PathBuf, &'static str)>> = Mutex::new(Vec::new());
    /// Somebody else's save, when this folder is about to be flushed.
    static SAVES: Mutex<Vec<(PathBuf, PathBuf, &'static str)>> = Mutex::new(Vec::new());
    pub fn saved_now(dir: &Path) {
        let now = { let mut g = SAVES.lock().unwrap(); let (now, later) = std::mem::take(&mut *g).into_iter().partition::<Vec<_>, _>(|s| s.0 == dir); *g = later; now };
        for (_, path, text) in now { std::fs::create_dir_all(path.parent().unwrap()).unwrap(); std::fs::write(path, text).unwrap() }
    }
    /// Folders in which a flush takes a while: how many there are now, and the most there were.
    static SLOW: Mutex<Vec<(PathBuf, usize, usize)>> = Mutex::new(Vec::new());
    pub fn flushed_file(tmp: &Path) {
        let slow = |by: isize| SLOW.lock().unwrap().iter_mut().find(|s| tmp.starts_with(&s.0)).map(|s| { s.1 = s.1.wrapping_add_signed(by); s.2 = s.2.max(s.1) }).is_some();
        if slow(1) { std::thread::sleep(std::time::Duration::from_millis(20)); slow(-1); }
        let edit = { let mut g = EDITS.lock().unwrap(); g.iter().position(|e| tmp.starts_with(&e.0)).map(|i| g.remove(i)) };
        if let Some((_, path, text)) = edit { std::fs::create_dir_all(path.parent().unwrap()).unwrap(); std::fs::write(path, text).unwrap() }
        did("flushed", tmp); SAFE.lock().unwrap().insert(tmp.to_path_buf());
    }
    /// The folder as a power cut would leave it.
    pub fn copy(from: &Path, to: &Path) {
        let _ = std::fs::create_dir_all(to);
        for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
            let (p, q) = (e.path(), to.join(e.file_name())); if p.is_dir() { copy(&p, &q); continue }
            if HALF.lock().unwrap().contains(&p) { let b = std::fs::read(&p).unwrap_or_default(); let _ = std::fs::write(q, &b[..b.len() / 2]); } else { let _ = std::fs::copy(p, q); }
        }
    }
    pub fn put_back(from: &Path, to: &Path) { for e in std::fs::read_dir(to).unwrap().flatten() { let p = e.path(); if p.is_dir() { std::fs::remove_dir_all(p).unwrap() } else { std::fs::remove_file(p).unwrap() } } copy(from, to) }
    pub async fn killed_at_each_step<F: std::future::Future<Output = Result<serde_json::Value, String>>>(here: &Path, to: &Path, pull: &impl Fn() -> F) -> Vec<PathBuf> {
        SNAPS.lock().unwrap().push((here.to_path_buf(), to.to_path_buf(), 0));
        let r = pull().await; let mut g = SNAPS.lock().unwrap(); let i = g.iter().position(|s| s.0 == here).unwrap(); let n = g.remove(i).2; r.unwrap();
        (0..n).map(|i| to.join(i.to_string())).collect()
    }

    /// A pull killed, or cut off with the power, at every step, for both editors: the owner changes the same files again, goes back to the old ones, or does nothing; the person edits one
    /// file or none; then the next pull, or a push and then the pull. Nothing but the person's file is ever a conflict or sent, and theirs always stays.
    pub async fn a_killed_pull<P, S>(own: &Path, here: &Path, ext: &str, pull: impl Fn() -> P, push: impl Fn() -> S)
    where P: std::future::Future<Output = Result<serde_json::Value, String>>, S: std::future::Future<Output = Result<serde_json::Value, String>> {
        let d = crate::plat::tmp::dir("syncsafe-killed"); let f = |n: &str| format!("mech/{n}.{ext}");
        // what the owner has in each version: a, b and c change, `same` never does, `new` comes and `gone` goes with v2
        let version = |v: usize| {
            std::fs::write(own.join(f("same")), "same").unwrap();
            for n in ["a", "b", "c"] { std::fs::write(own.join(f(n)), format!("{n} v{v}{}", "+".repeat(v))).unwrap() }
            for (n, there) in [("new", v >= 2), ("gone", v != 2)] { let p = own.join(f(n)); if there { std::fs::write(p, format!("{n} v{v}{}", "+".repeat(v))).unwrap() } else { let _ = std::fs::remove_file(p); } }
        };
        let owned = || ["a", "b", "c", "new", "gone", "same"].map(|n| (n, std::fs::read_to_string(own.join(f(n))).ok()));
        std::fs::create_dir_all(own.join("mech")).unwrap(); version(1); pull().await.unwrap();
        version(2); let steps = killed_at_each_step(here, &d.join("first"), &pull).await;
        assert!(steps.len() >= 12, "the note, four files and the record, before and after each: {}", steps.len());
        for (i, step) in steps.iter().enumerate() { for v in [2, 3, 1] { for edited in [None, Some("a"), Some("same")] { for sent in [false, true] {
            put_back(step, here); version(v); let what = format!("killed at {i}, owner at {v}, edited {edited:?}, push first {sent}");
            if let Some(n) = edited { std::fs::write(here.join(f(n)), "the person's own").unwrap() }
            let before = owned();
            if sent {
                let r = push().await.unwrap_or_else(|e| panic!("{what}: {e}")); assert!(r["pushed"].as_u64().unwrap_or(0) <= edited.iter().count() as u64, "{what}: {r}");
                for ((n, was), (_, is)) in before.iter().zip(owned()) { if is != *was { assert_eq!((Some(*n), is.as_deref()), (edited, Some("the person's own")), "{what}: sent to the owner") } }
            }
            let r = pull().await.unwrap_or_else(|e| panic!("{what}: {e}"));
            for (n, theirs) in owned() {
                let is = std::fs::read_to_string(here.join(f(n))).ok();
                if edited == Some(n) { assert_eq!(is.as_deref(), Some("the person's own"), "{what}: {r}") } else { assert_eq!(is, theirs, "{what}, {n}: {r}") }
            }
            let c: Vec<&str> = r["conflicts"].as_array().unwrap().iter().map(|c| c["rel"].as_str().unwrap()).collect();
            // (with the owner back at v1 the edit is one the owner never touched, unless the record says v2 already: it waits to be sent)
            if edited == Some("a") && (v == 3 || v == 1 && i + 1 == steps.len()) { assert_eq!(c, [f("a")], "{what}: a real edit of a file both changed") } else if edited == Some("a") && v == 2 { assert!(c.iter().all(|c| *c == f("a")), "{what}: {c:?}") } else { assert_eq!(c, [""; 0], "{what}") }
        } } } }
        // a power cut with the note on the disk and none of the files, and one with the files there but an older note: what is fetched again is no conflict, and
        // what the note does not explain is asked about, never replaced or sent
        let record = here.join(".bp-sync.json"); let old = |p: &Path| std::fs::read_to_string(p.join(f("a"))).is_ok_and(|t| t.starts_with("a v1"));
        let note = steps.iter().find(|s| old(s) && std::fs::read_to_string(s.join(".bp-sync.json")).unwrap().contains("incoming")).expect("the note is there before the files");
        put_back(note, here); version(3); let r = pull().await.unwrap(); assert_eq!((r["pulled"].as_u64(), r["conflicts"].clone()), (Some(5), serde_json::json!([])), "{r}");
        for v in [3, 4] {
            put_back(note, here); version(3); for n in ["a", "b", "c", "new", "gone"] { std::fs::copy(own.join(f(n)), here.join(f(n))).unwrap(); }
            version(v); let before = owned(); let r = push().await; assert_eq!(owned(), before, "{r:?}"); let r = pull().await.unwrap();
            assert_eq!(r["conflicts"].as_array().unwrap().len(), if v == 3 { 0 } else { 5 }, "{r}");
            assert!(std::fs::read_to_string(here.join(f("a"))).unwrap().starts_with("a v3"), "{r}");
        }
        // killed twice in a row
        for i in [steps.len() / 3, steps.len() / 2, steps.len() - 2] {
            put_back(&steps[i], here); version(3); let again = killed_at_each_step(here, &d.join(format!("again{i}")), &pull).await;
            for (j, step) in again.iter().enumerate() { put_back(step, here); version(4); let r = pull().await.unwrap(); assert_eq!(r["conflicts"], serde_json::json!([]), "killed at {i}, then at {j}"); }
        }
        // the note cannot be saved: the pull goes on
        version(5); REFUSE.lock().unwrap().push((record.clone(), 1)); let r = pull().await.unwrap();
        assert_eq!((r["pulled"].as_u64(), r["conflicts"].clone()), (Some(5), serde_json::json!([])), "{r}"); assert!(REFUSE.lock().unwrap().iter().any(|r| r.0 == record && r.1 == 0), "it was refused");
        // one file fails without a kill: only that one stays noted, and a later edit of one that arrived is an edit
        version(6); REFUSE.lock().unwrap().push((here.join(f("b")), 1)); assert!(pull().await.is_err());
        let noted = |k: &str| serde_json::from_slice::<serde_json::Value>(&std::fs::read(&record).unwrap()).unwrap()[k].clone();
        assert!(noted("incoming").as_object().is_some_and(|o| o.contains_key(&f("b"))), "{}", noted("incoming"));
        for n in ["a", "c", "new", "gone"] { assert_eq!(noted("incoming").get(f(n)).is_none(), std::fs::read(here.join(f(n))).unwrap() == std::fs::read(own.join(f(n))).unwrap(), "{n}: noted only while it is not here") }
        pull().await.unwrap(); std::fs::write(here.join(f("a")), "the person's own").unwrap(); version(7); let r = pull().await.unwrap();
        assert_eq!((std::fs::read_to_string(here.join(f("a"))).unwrap(), r["conflicts"][0]["rel"].as_str()), ("the person's own".into(), Some(f("a").as_str())), "{r}");
        assert!(noted("incoming").is_null(), "nothing left once a pull is whole");
    }
    /// The folder flushes under `root` since the last question, as paths from there, sorted.
    pub fn flushed(root: &Path) -> Vec<String> {
        let mut out = vec![];
        FLUSHED.lock().unwrap().retain(|d| match d.strip_prefix(root) { Ok(r) => { out.push(r.to_string_lossy().replace('\\', "/")); false } Err(_) => true });
        out.sort(); out
    }

    #[tokio::test] async fn a_pull_flushes_a_folder_once_and_every_other_write_its_own() {
        let d = crate::plat::tmp::dir("syncsafe-folders"); std::fs::create_dir_all(d.join("old/x")).unwrap();
        let mut f = Folders::default();
        for rel in ["a", "old/x/1", "old/x/2", "new/y/1", "new/y/2"] { f.writes(&d, rel) }
        for rel in ["a", "old/x/1", "old/x/2", "new/y/1", "new/y/2"] { write_unflushed(&d.join(rel), b"x").unwrap() }
        assert_eq!(flushed(&d), [""; 0], "writing flushes no folder");
        f.flush().await.unwrap();
        assert_eq!(flushed(&d), ["", "new", "new/y", "old/x"], "each that got a file, and a new one's parent");
        let mut f = Folders::default(); f.found(&d, "new/y/1"); f.writes(&d, "gone/1"); f.flush().await.unwrap();
        assert_eq!(flushed(&d), ["", "gone", "new", "new/y"], "all above a file that was found; one that is not there is no error");
        BAD.lock().unwrap().push(d.join("old/x")); let mut f = Folders::default(); f.writes(&d, "old/x/1");
        assert!(f.flush().await.unwrap_err().contains("could not flush"));
        flushed(&d); for i in 0..3 { write_atomic(&d.join(format!("new/{i}")), b"x").unwrap() }
        assert_eq!(flushed(&d), ["new"; 3], "a write outside a pull still flushes its folder at once");
        write_all_or_none(&[(d.join("new/3"), vec![]), (d.join("new/4"), vec![])]).unwrap();
        assert_eq!(flushed(&d), ["new"], "a set of writes once, after the last of them");
    }

    #[test] fn three_way_never_loses_a_side_that_changed() {
        let (a, b, c) = (Some("a"), Some("b"), Some("c"));
        assert_eq!(decide(a, a, a), InSync);
        assert_eq!(decide(a, b, b), InSync, "both made the same change");
        assert_eq!(decide(a, a, b), TakeRemote, "only the owner changed it: fast-forward");
        assert_eq!(decide(a, b, a), PushLocal, "only the mirror changed it");
        assert_eq!(decide(a, b, c), Conflict, "both changed it");
        // made or removed on one side
        assert_eq!(decide(None, None, a), TakeRemote, "new on the owner");
        assert_eq!(decide(None, a, None), PushLocal, "new in the mirror");
        assert_eq!(decide(None, a, b), Conflict, "made on both sides, differently");
        assert_eq!(decide(a, a, None), TakeRemote, "removed on the owner, untouched here: remove here");
        assert_eq!(decide(a, None, a), PushLocal, "removed here, untouched there");
        assert_eq!(decide(a, b, None), Conflict, "edited here, removed there: keep the edit, ask");
        assert_eq!(decide(a, None, b), Conflict, "removed here, edited there");
        assert_eq!(decide(None, None, None), InSync);
    }

    #[test] fn atomic_writes_into_one_folder_never_share_a_temporary() {
        let d = crate::plat::tmp::dir("syncsafe-atomic");
        // the old write_atomic named both of these `board.bp-tmp-<pid>`
        let (pcb, sch) = (d.join("board.kicad_pcb"), d.join("board.kicad_sch"));
        std::thread::scope(|s| {
            for i in 0..8 { let (pcb, sch) = (pcb.clone(), sch.clone()); s.spawn(move || { write_atomic(&pcb, format!("pcb{i}").as_bytes()).unwrap(); write_atomic(&sch, format!("sch{i}").as_bytes()).unwrap(); }); }
        });
        assert!(String::from_utf8(std::fs::read(&pcb).unwrap()).unwrap().starts_with("pcb"));
        assert!(String::from_utf8(std::fs::read(&sch).unwrap()).unwrap().starts_with("sch"));
        let left: Vec<_> = std::fs::read_dir(&*d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| is_temp(n)).collect();
        assert!(left.is_empty(), "no temporary left behind: {left:?}");
        write_atomic(&d.join("deep/er/x.sc"), b"x").unwrap();
        assert_eq!(std::fs::read(d.join("deep/er/x.sc")).unwrap(), b"x");
    }

    #[cfg(unix)]
    #[test] fn r120_an_unreadable_original_survives_a_group_save() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::plat::tmp::dir("syncsafe-denied"); let p = d.join("original");
        std::fs::write(&p, b"mine").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0)).unwrap();
        if std::fs::read(&p).is_ok() { return } // privileged test process
        let result = write_all_or_none(&[(p.clone(), b"incoming".to_vec())]);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read(p).unwrap(), b"mine");
        assert!(result.is_err());
    }
    #[test] fn a_set_of_writes_that_fails_part_way_is_put_back() {
        let d = crate::plat::tmp::dir("syncsafe-all");
        std::fs::write(d.join("a"), b"old-a").unwrap();
        std::fs::create_dir_all(d.join("blocker")).unwrap();
        std::fs::write(d.join("blocker/f"), b"").unwrap();
        // "blocker" is a non-empty folder: renaming a file over it fails, after "a" and "b" were written
        let files = vec![(d.join("a"), b"new-a".to_vec()), (d.join("b"), b"new-b".to_vec()), (d.join("blocker"), b"x".to_vec())];
        assert!(write_all_or_none(&files).is_err());
        assert_eq!(std::fs::read(d.join("a")).unwrap(), b"old-a", "restored");
        assert!(!d.join("b").exists(), "a file that was not there is removed again");
        assert!(write_all_or_none(&files[..2]).is_ok());
        assert_eq!(std::fs::read(d.join("b")).unwrap(), b"new-b");
    }

    /// Names of our temp files, and a person's own that look like them.
    const MADE: [&str; 3] = [".x.kicad_mod.bp-tmp-12-3", ".größe 1.step.bp-tmp-4194304-77", "..hid.bp-tmp-1-0"];
    const THEIRS: [&str; 8] = ["notes.bp-tmp-x", "notes.bp-tmp-1-2", ".n.bp-tmp-x", ".n.bp-tmp-1", ".n.bp-tmp-12-3.bak", ".n.bp-tmp-12a-3", ".n.bp-tmp-1-x", ".n.bp-tmp-1-2-3"];
    const FOLDERS: [&str; 3] = ["", "lib.pretty/", "sub/deep/"];
    pub fn git(d: &Path, a: &[&str]) -> String {
        let o = std::process::Command::new("git").args(["-c", "core.quotepath=false", "-c", "core.excludesFile="]).args(a).current_dir(d).output().unwrap();
        assert!(o.status.success(), "{a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).into_owned()
    }
    /// A repository a hub of before committed two temp files into; one of them is gone now. A write is under way in three folders, and the person has files with names like it.
    pub fn a_write_under_way(tag: &str) -> crate::plat::tmp::TempDir {
        let d = crate::plat::tmp::dir(tag); let put = |f: &str, t: &str| { let p = d.join(f); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap() };
        for a in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["config", "commit.gpgsign", "false"], &["config", "core.autocrlf", "false"]] { git(&d, a); }
        for f in ["a.txt", "lib.pretty/a.kicad_mod", "lib.pretty/.gone.kicad_mod.bp-tmp-1-1", "lib.pretty/.still.kicad_mod.bp-tmp-1-2"] { put(f, "one") }
        git(&d, &["add", "-A"]); git(&d, &["commit", "-qm", "before"]);
        std::fs::remove_file(d.join("lib.pretty/.gone.kicad_mod.bp-tmp-1-1")).unwrap(); put("a.txt", "two two"); put("lib.pretty/a.kicad_mod", "two two");
        for at in FOLDERS { for n in MADE { put(&format!("{at}{n}"), "half") } for n in THEIRS { put(&format!("{at}{n}"), "theirs") } }
        d
    }
    /// Of the files a snapshot or commit of that holds (`names`, one a line): none under way, not the one that is gone, and all of the person's in `folders`.
    pub fn holds_no_temps(names: &str, folders: &[&str], what: &str) {
        let has: std::collections::BTreeSet<&str> = names.split(['\n', '\0']).collect();
        for at in FOLDERS { for n in MADE { assert!(!has.contains(format!("{at}{n}").as_str()), "{what}: {at}{n} was taken in") } }
        assert!(!has.contains("lib.pretty/.gone.kicad_mod.bp-tmp-1-1"), "{what}: one from history stays for good");
        for at in folders { for n in THEIRS { assert!(has.contains(format!("{at}{n}").as_str()), "{what}: the person's {at}{n} is left out") } }
        assert!(has.contains("lib.pretty/a.kicad_mod"), "{what}: {names}");
    }
    pub const EVERYWHERE: &[&str] = &FOLDERS;

    /// Files with old bytes, one of them in a folder below, and what is to be written: those, and two in folders that are not there yet.
    fn a_set(tag: &str) -> (impl std::ops::Deref<Target = Path>, Vec<(PathBuf, Vec<u8>)>) {
        let d = crate::plat::tmp::dir(tag); std::fs::create_dir_all(d.join("lib")).unwrap();
        for f in ["a", "lib/b", "z"] { std::fs::write(d.join(f), format!("old {f}")).unwrap() }
        let files = ["a", "lib/b", "new/deep/c", "new/deep/d", "z"].map(|f| (d.join(f), format!("new {f}").into_bytes())).to_vec();
        (d, files)
    }
    /// Every file below `d`, with its text.
    fn all(d: &Path) -> BTreeMap<String, String> {
        let (mut out, mut todo) = (BTreeMap::new(), vec![d.to_path_buf()]);
        while let Some(at) = todo.pop() { for e in std::fs::read_dir(at).unwrap().flatten() {
            let p = e.path(); if p.is_dir() { todo.push(p) } else { out.insert(p.strip_prefix(d).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read_to_string(p).unwrap()); }
        } }
        out
    }

    #[tokio::test] async fn a_set_of_writes_cut_off_at_any_step_leaves_each_file_whole() {
        let (d, files) = a_set("syncsafe-set-cut"); let to = crate::plat::tmp::dir("syncsafe-set-cuts"); let files = &files;
        let steps = killed_at_each_step(&d, &to, &|| async move { write_all_or_none(files).map(|_| serde_json::Value::Null).map_err(|_| "not written".to_string()) }).await;
        assert!(steps.len() >= 10, "before and after each: {}", steps.len());
        for (i, step) in steps.iter().enumerate() { for f in ["a", "lib/b", "new/deep/c", "new/deep/d", "z"] {
            let is = std::fs::read_to_string(step.join(f)).ok(); let old = (!f.starts_with("new")).then(|| format!("old {f}"));
            assert!(is == old || is == Some(format!("new {f}")), "cut at {i}: {f} is {is:?}");
        } }
    }

    #[test] fn a_set_of_writes_flushes_all_files_then_names_them_in_order_then_flushes_each_folder_once() {
        let (d, files) = a_set("syncsafe-set-order"); let (r, did) = watched(&d, || write_all_or_none(&files)); assert!(r.is_ok());
        let of = |w: &str| did.iter().filter(|x| x.0 == w).map(|x| x.1.as_str()).collect::<Vec<_>>();
        let kinds: Vec<_> = did.iter().map(|x| x.0).collect(); let mut runs = kinds.clone(); runs.dedup();
        assert_eq!((runs, of("flushed").len()), (vec!["flushed", "named", "folder"], 5), "{did:?}");
        assert_eq!(of("named"), ["a", "lib/b", "new/deep/c", "new/deep/d", "z"], "in the order given: a save's documents come last");
        let mut folders = of("folder"); folders.sort(); assert_eq!(folders, ["", "lib", "new", "new/deep"], "each once, and the parent of each new one, before the answer");
    }

    #[test] fn a_set_of_writes_whose_folder_cannot_be_flushed_is_an_error_and_put_back() {
        let (d, files) = a_set("syncsafe-set-bad"); let was = all(&d); BAD.lock().unwrap().push(d.join("lib"));
        assert!(write_all_or_none(&files).is_err(), "nothing is said to be written that a power cut can take back"); assert_eq!(all(&d), was);
        assert!(!d.join("new").exists(), "nor a folder left");
    }

    #[test] fn a_file_saved_by_somebody_else_after_it_got_its_name_stays_when_the_set_is_put_back() {
        // one that was there, and one the set made
        let (d, files) = a_set("syncsafe-set-late"); let mut was = all(&d); BAD.lock().unwrap().push(d.join("lib"));
        for f in ["a", "new/deep/c"] { was.insert(f.into(), "theirs".into()); SAVES.lock().unwrap().push((d.join("lib"), d.join(f), "theirs")) }
        assert!(write_all_or_none(&files).is_err()); assert_eq!(all(&d), was, "theirs stay, the others go back");
    }

    #[test] fn a_file_saved_by_somebody_else_during_a_set_of_writes_is_kept_and_nothing_is_written() {
        // one that was there, and one that was not
        for f in ["z", "new/deep/d"] {
            let (d, files) = a_set("syncsafe-set-edit"); let mut was = all(&d); was.insert(f.into(), "theirs".into());
            EDITS.lock().unwrap().push((d.to_path_buf(), d.join(f), "theirs"));
            let (r, did) = watched(&d, || write_all_or_none(&files)); assert!(r.is_err(), "{f}"); assert_eq!(all(&d), was, "{f}");
            assert!(did.iter().all(|x| x.0 != "named"), "{f}: {did:?}");
        }
    }

    #[test] fn a_set_of_writes_with_a_file_that_cannot_be_written_names_none() {
        let (d, files) = a_set("syncsafe-set-refused"); let was = all(&d); REFUSE.lock().unwrap().push((d.join("z"), 1));
        let (r, did) = watched(&d, || write_all_or_none(&files)); assert!(r.is_err()); assert_eq!(all(&d), was, "no file changed and no temp file left");
        assert!(did.iter().all(|x| x.0 != "named"), "{did:?}"); assert!(!d.join("new").exists(), "nor a folder left");
    }

    #[test] fn a_set_of_writes_flushes_many_files_at_once_but_not_all() {
        let d = crate::plat::tmp::dir("syncsafe-set-many"); let files: Vec<_> = (0..200).map(|i| (d.join(i.to_string()), vec![b'x'])).collect();
        SLOW.lock().unwrap().push((d.to_path_buf(), 0, 0)); assert!(write_all_or_none(&files).is_ok());
        let most = SLOW.lock().unwrap().iter().find(|s| s.0 == *d).unwrap().2; assert!((8..=crate::files::mirrorfetch::WRITES).contains(&most), "{most} at once");
    }

    #[test] fn temp_files_a_power_cut_left_go_with_the_next_set_of_writes() {
        let (d, files) = a_set("syncsafe-set-left"); let me = std::process::id();
        let put = |f: String, min: u64| { std::fs::write(d.join(&f), "x").unwrap(); std::fs::File::options().write(true).open(d.join(&f)).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(min * 60)).unwrap(); f };
        let gone = [put(format!(".z.bp-tmp-{}-0", me + 1), 60), put(format!("lib/.q.kicad_mod.bp-tmp-{}-7", me + 1), 60)];
        let stay = [put(format!(".z.bp-tmp-{me}-0"), 60), put(format!(".z.bp-tmp-{}-1", me + 1), 0), put("old.bp-tmp-1-1".into(), 60), put(".z.bp-tmp-mine".into(), 60)];
        assert!(write_all_or_none(&files).is_ok()); let now = all(&d);
        for f in &gone { assert!(!now.contains_key(f), "{f} was left by a hub that is gone") }
        for f in &stay { assert!(now.contains_key(f), "{f}: this hub's, one just written, or not such a file") }
    }

    #[tokio::test] async fn one_writer_per_folder() {
        let d = crate::plat::tmp::dir("syncsafe-guard");
        let g = folder_guard(&d).await;
        let d2 = d.to_path_buf();
        let h = tokio::spawn(async move { let _g = folder_guard(&d2).await; });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!h.is_finished(), "the second writer waits");
        drop(g); h.await.unwrap();
    }
}
