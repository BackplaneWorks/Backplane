//! Files of a folder replaced and removed all together or not at all (`files/snapshot.rs` `restore`): the new ones are written beside first, so
//! a full disk or a filter that fails ends it before the folder is touched; then each old file is moved aside and the new one moved in, and
//! at the first step that fails every step is taken back.
use std::{fs, io, path::{Path, PathBuf}};

enum Step { Aside(PathBuf, PathBuf), In(PathBuf), Folder(PathBuf) }
/// `kept`: where the old files go, an empty folder. It holds them until the caller removes it.
struct Swap<'a> { kept: &'a Path, done: Vec<Step> }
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
/// A rename, or a copy where the two are on different disks (a linked worktree away from its repository).
fn mv(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices && !fs::symlink_metadata(from)?.is_dir() => {
            let link = fs::symlink_metadata(from)?.file_type().is_symlink();
            let r = if link { copy_link(from, to) } else { fs::copy(from, to).map(|_| ()) }.and_then(|_| fs::remove_file(from));
            if r.is_err() { let _ = fs::remove_file(to); }
            r
        }
        r => r,
    }
}
#[cfg(unix)] fn copy_link(from: &Path, to: &Path) -> io::Result<()> { std::os::unix::fs::symlink(fs::read_link(from)?, to) }
#[cfg(not(unix))] fn copy_link(_: &Path, _: &Path) -> io::Result<()> { Err(io::ErrorKind::Unsupported.into()) }

impl Swap<'_> {
    fn aside(&mut self, p: &Path) -> io::Result<()> { let k = self.kept.join(self.done.len().to_string()); mv(p, &k)?; self.done.push(Step::Aside(p.into(), k)); Ok(()) }
    fn put(&mut self, top: &Path, rel: &Path, from: &Path) -> io::Result<()> {
        // the folders on the way are real ones, as git makes them: a link there would lead the write out of the project
        let mut at = top.to_path_buf();
        for c in rel.parent().into_iter().flat_map(Path::components) {
            at.push(c);
            match fs::symlink_metadata(&at) { Ok(m) if m.is_dir() => continue, Ok(_) => self.aside(&at)?, Err(e) if e.kind() == io::ErrorKind::NotFound => {} Err(e) => return Err(e) }
            fs::create_dir(&at)?; self.done.push(Step::Folder(at.clone()));
        }
        let to = top.join(rel);
        if fs::symlink_metadata(from)?.is_dir() { if to.is_dir() { return Ok(()) } if fs::symlink_metadata(&to).is_ok() { self.aside(&to)? } fs::create_dir(&to)?; self.done.push(Step::Folder(to)); return Ok(()) }
        if fs::symlink_metadata(&to).is_ok() { self.aside(&to)? }
        mv(from, &to)?; self.done.push(Step::In(to)); Ok(())
    }
    /// Every step taken back, the last first; the files that could not be moved back.
    fn back(&mut self) -> Vec<PathBuf> {
        let mut lost = vec![];
        while let Some(s) = self.done.pop() { match s {
            Step::In(p) => { let _ = fs::remove_file(p); }
            Step::Folder(p) => { let _ = fs::remove_dir(p); }
            Step::Aside(p, k) => if mv(&k, &p).is_err() { lost.push(p) },
        } }
        lost
    }
}
/// `gone` removed from `top` and every file of `new` (`written`) moved in; what was there goes to `kept`. All of it, or nothing.
pub fn swap(top: &Path, new: &Path, files: &[PathBuf], gone: &[PathBuf], kept: &Path) -> Result<(), Undone> {
    let mut s = Swap { kept, done: vec![] };
    let mut go = || -> Result<(), (PathBuf, io::Error)> {
        // the removed first: a name whose case alone changed, and a file where a folder is to be
        for p in gone { let at = top.join(p); if fs::symlink_metadata(&at).is_ok_and(|m| !m.is_dir()) { s.aside(&at).map_err(|e| (p.clone(), e))? } }
        for p in files { s.put(top, p, &new.join(p)).map_err(|e| (p.clone(), e))? }
        Ok(())
    };
    let r = go();
    r.map_err(|(p, e)| Undone { why: format!("{} could not be replaced: {e}", p.display()), lost: s.back().into_iter().map(|p| p.strip_prefix(top).map(Path::to_path_buf).unwrap_or(p)).collect() })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tree(d: &Path) -> Vec<(PathBuf, Vec<u8>)> { let mut v: Vec<_> = written(d).unwrap().into_iter().map(|p| { let b = fs::read(d.join(&p)).unwrap_or_default(); (p, b) }).collect(); v.sort(); v }
    fn put(d: &Path, files: &[(&str, &str)]) { for (p, t) in files { let p = d.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, t).unwrap() } }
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
    }
    #[test] fn a_file_that_cannot_be_moved_back_is_named_and_kept() {
        let d = crate::plat::tmp::dir("swap-lost"); let top = d.join("top"); put(&top, &[("a", "old")]); let kept = d.join("kept"); fs::create_dir(&kept).unwrap();
        let mut s = Swap { kept: &kept, done: vec![] }; s.aside(&top.join("a")).unwrap(); fs::create_dir_all(top.join("a/in-the-way")).unwrap();
        assert_eq!(s.back(), [top.join("a")]); assert_eq!(fs::read_to_string(kept.join("0")).unwrap(), "old");
    }
}
