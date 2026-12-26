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
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, Arc, LazyLock, Mutex},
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

/// `write_atomic` without the flush of the folder: for a pull of many files, which flushes each folder once (`Folders`).
pub fn write_unflushed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = folder(path);
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().map_or_else(|| "f".into(), |n| n.to_string_lossy().into_owned());
    let tmp = dir.join(format!(".{name}.bp-tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let r = (|| { let mut f = std::fs::File::create(&tmp)?; f.write_all(bytes)?; f.sync_all()?; drop(f); crate::plat::fs::rename(&tmp, path) })();
    if r.is_err() { let _ = std::fs::remove_file(&tmp); }
    r
}

fn sync_dir(d: &Path) -> std::io::Result<()> {
    #[cfg(test)] { tests::FLUSHED.lock().unwrap().push(d.to_path_buf()); if tests::BAD.lock().unwrap().iter().any(|b| b == d) { return Err(std::io::Error::other("no")) } }
    crate::plat::fs::sync_dir(d)
}

/// The folders one pull has to flush before it saves its record. The record must never name a version whose file name is not on the disk yet:
/// after a power cut the old bytes under a new base would look like the person's own edit and be sent over the owner's.
#[derive(Default)]
pub struct Folders(std::collections::BTreeSet<PathBuf>);
impl Folders {
    /// `rel` of `root` is about to be written: its folder, and for each folder not made yet the one it will be in.
    pub fn writes(&mut self, root: &Path, rel: &str) { self.add(root, rel, |d| !d.exists()) }
    /// `rel` is there already and only the record moves to it. A pull that was killed may have left it, so nothing above it is known to be flushed.
    pub fn found(&mut self, root: &Path, rel: &str) { self.add(root, rel, |_| true) }
    fn add(&mut self, root: &Path, rel: &str, up: impl Fn(&Path) -> bool) {
        let path = root.join(rel); let mut d = folder(&path);
        loop {
            self.0.insert(d.to_path_buf());
            match d.parent() { Some(p) if d != root && up(d) => d = p, _ => break }
        }
    }
    /// Each folder once, off the async threads. One that is gone holds no file to keep, and a disk that cannot flush a folder is left at that, as `write_atomic` does.
    pub async fn flush(self) -> Result<(), String> {
        use std::io::ErrorKind::{InvalidInput, NotFound, Unsupported};
        tokio::task::spawn_blocking(move || {
            for d in self.0 {
                match sync_dir(&d) { Err(e) if !matches!(e.kind(), NotFound | InvalidInput | Unsupported) => return Err(format!("could not flush {} to the disk: {e}", d.display())), _ => {} }
            }
            Ok(())
        }).await.map_err(|e| e.to_string())?
    }
}

/// Whether `name` is one of `write_atomic`'s temporary files (a manifest never lists one, a watcher never sends one).
pub fn is_temp(name: &str) -> bool { name.starts_with('.') && name.contains(".bp-tmp-") }

/// The lock one folder's writers share: a push that checks the hashes and then writes holds it across both, so two pushes (two machines,
/// or a push and this machine's own pull) never interleave between the check and the rename.
pub async fn folder_guard(root: &Path) -> tokio::sync::OwnedMutexGuard<()> {
    static M: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
    let key = crate::plat::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let m = { let mut g = M.lock().unwrap(); if g.len() > 256 { g.retain(|_, v| Arc::strong_count(v) > 1) } g.entry(key).or_default().clone() };
    m.lock_owned().await
}

/// A set of writes that either all land or none do: each file's previous bytes are kept, and put back if a later write fails.
pub fn write_all_or_none(files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    let before: Vec<Option<Vec<u8>>> = files.iter().map(|(p, _)| std::fs::read(p).ok()).collect();
    for (i, (p, b)) in files.iter().enumerate() {
        if let Err(e) = write_atomic(p, b) {
            for (j, (q, _)) in files.iter().enumerate().take(i) {
                let _ = match &before[j] { Some(old) => write_atomic(q, old), None => std::fs::remove_file(q) };
            }
            return Err(format!("write {}: {e}", p.display()));
        }
    }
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
        write_all_or_none(&[(d.join("new/3"), vec![]), (d.join("new/4"), vec![])]).unwrap();
        assert_eq!(flushed(&d), ["new"; 5], "a write outside a pull still flushes its folder at once");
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
