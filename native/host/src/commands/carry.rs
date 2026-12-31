//! The folder's uncommitted code work, copied into a new worktree of a hardware project: what git says is changed, new, deleted or newly added there, without its design files (they
//! live once in the main folder: kicad/canonical.rs) and KiCad's backups. File to file, nothing in between, so a disk that can share blocks does (`std::fs::copy`: copy_file_range on Linux,
//! a clone on APFS). A file that is gone by its turn is left out, one that is written meanwhile is taken as it was read.
use crate::{files::git, present::viewer::size_text};
#[cfg(unix)] use std::collections::HashMap;
use std::{fs, io, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}, Mutex}};

fn design(low: &[u8]) -> bool {
    let has = |x: &[u8]| low.windows(x.len()).any(|w| w == x); let name = low.rsplit(|b| *b == b'/').next().unwrap_or(low);
    low.starts_with(b"mech/") || low.starts_with(b"mfg/") || has(b"/mech/") || has(b"/mfg/") || has(b".pretty/") || has(b".3dshapes/")
        || [".kicad_pcb", ".kicad_sch", ".kicad_pro", ".kicad_prl", ".kicad_sym", ".kicad_mod", ".kicad_dru", ".kicad_wks", ".kicad_mbsch", ".kicad_mbasm", ".step", ".stp", ".wrl", ".fcstd", ".fab.json"].iter().any(|x| low.ends_with(x.as_bytes()))
        || matches!(name, b"fp-lib-table" | b"sym-lib-table") || (name.len() > 15 && name.ends_with(b".backplane.json"))
}
/// Never carried: a design file, KiCad's backups, locks and autosaves.
fn left_out(p: &[u8]) -> bool {
    let has = |x: &[u8]| p.windows(x.len()).any(|w| w == x);
    has(b"-backups/") || has(b"_autosave-") || p.ends_with(b".lck") || p.ends_with(b"fp-info-cache") || design(&p.to_ascii_lowercase())
}
fn path_of(b: &[u8]) -> PathBuf {
    #[cfg(unix)] { use std::os::unix::ffi::OsStrExt; PathBuf::from(std::ffi::OsStr::from_bytes(b)) }
    #[cfg(not(unix))] { PathBuf::from(String::from_utf8_lossy(b).into_owned()) }
}
fn names(raw: &[u8]) -> impl Iterator<Item = &[u8]> { raw.split(|b| *b == 0).filter(|p| !p.is_empty()) }

#[derive(Default)]
struct Plan { dirs: Vec<(PathBuf, fs::Metadata)>, files: Vec<(PathBuf, fs::Metadata)>, links: Vec<(PathBuf, PathBuf)>, room: u64, bytes: u64, #[cfg(unix)] seen: HashMap<(u64, u64), PathBuf> }
impl Plan {
    /// `rel` as it stands in `top`: a file, a link, or a folder with all that is in it (a repository inside this one, which git names as one entry).
    fn add(&mut self, top: &Path, rel: PathBuf) -> Result<(), String> {
        let at = top.join(&rel); let gone = |e: io::Error| if missing(&at) { Ok(()) } else { Err(format!("{}: {e}", rel.display())) };
        let m = match fs::symlink_metadata(&at) { Ok(m) => m, Err(e) => return gone(e) };
        if m.is_dir() {
            let list = match fs::read_dir(&at) { Ok(l) => l, Err(e) => return gone(e) };
            for e in list { let e = e.map_err(|e| format!("{}: {e}", rel.display()))?; self.add(top, rel.join(e.file_name()))? }
            self.dirs.push((rel, m));
        } else if m.is_file() || m.is_symlink() {
            #[cfg(unix)] { use std::os::unix::fs::MetadataExt; if m.nlink() > 1 && m.is_file() {
                if let Some(first) = self.seen.get(&(m.dev(), m.ino())) { self.links.push((first.clone(), rel)); return Ok(()) }
                self.seen.insert((m.dev(), m.ino()), rel.clone());
            } }
            if m.is_file() { self.bytes += m.len(); self.room += m.len().div_ceil(4096) * 4096 }
            self.files.push((rel, m));
        } // a socket, a pipe or a device has nothing to copy
        Ok(())
    }
    fn what(&self) -> String { let n = self.files.len() + self.links.len(); format!("{n} file{}, {}", if n == 1 { "" } else { "s" }, size_text(self.bytes)) }
}
fn missing(p: &Path) -> bool { fs::symlink_metadata(p).is_err_and(|e| matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)) }

/// The folder `rel` goes in, in the worktree: made of real folders only. A link there (the commit had one where the folder now has a folder) would lead out of the worktree.
fn parents(to: &Path, rel: &Path) -> io::Result<()> {
    let mut at = to.to_path_buf();
    for c in rel.components() {
        at.push(c);
        match fs::symlink_metadata(&at) { Ok(m) if m.is_dir() => continue, Ok(_) => fs::remove_file(&at)?, Err(_) => {} }
        if let Err(e) = fs::create_dir(&at) { if e.kind() != io::ErrorKind::AlreadyExists { return Err(e) } }
    }
    Ok(())
}
/// Nothing at `p`, so that what is written there is a new file and never goes through a link.
fn clear(p: &Path) -> io::Result<()> { match fs::symlink_metadata(p) { Ok(m) if m.is_dir() => fs::remove_dir_all(p), Ok(_) => fs::remove_file(p), Err(_) => Ok(()) } }
/// The time a file was last changed, a link's own too (`fs::copy` keeps the mode; Windows keeps the time as well).
fn same_time(p: &Path, m: &fs::Metadata) {
    #[cfg(unix)] { use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
        let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return };
        let t = [libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT as _ }, libc::timespec { tv_sec: m.mtime() as _, tv_nsec: m.mtime_nsec() as _ }];
        unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), t.as_ptr(), libc::AT_SYMLINK_NOFOLLOW); }
    }
    #[cfg(not(unix))] { let _ = (p, m); }
}
fn link(src: &Path, dst: &Path) -> io::Result<()> {
    let to = fs::read_link(src)?;
    #[cfg(unix)] { std::os::unix::fs::symlink(to, dst) }
    #[cfg(windows)] { std::os::windows::fs::symlink_file(to, dst).or_else(|e| if src.is_file() { fs::copy(src, dst).map(|_| ()) } else { Err(e) }) } // making a link takes a right most people do not have there
}
fn one(top: &Path, to: &Path, rel: &Path, m: &fs::Metadata) -> Result<(), String> {
    let (src, dst) = (top.join(rel), to.join(rel));
    let r = clear(&dst).and_then(|()| if m.is_symlink() { link(&src, &dst) } else { fs::copy(&src, &dst).map(|_| ()) });
    match r { Ok(()) => { same_time(&dst, m); Ok(()) } Err(_) if missing(&src) => { let _ = fs::remove_file(&dst); Ok(()) } Err(e) => Err(format!("{}: {e}", rel.display())) }
}
fn copy(top: &Path, to: &Path, plan: &Plan) -> Result<(), String> {
    let at = |rel: &Path, e: io::Error| format!("{}: {e}", rel.display());
    for (d, _) in &plan.dirs { parents(to, d).map_err(|e| at(d, e))? }
    let mut last = None;
    for rel in plan.files.iter().map(|f| &f.0).chain(plan.links.iter().map(|l| &l.1)) { let p = rel.parent().unwrap_or(Path::new("")); if last != Some(p) { parents(to, p).map_err(|e| at(rel, e))?; last = Some(p) } }
    let (next, stop, why) = (AtomicUsize::new(0), AtomicBool::new(false), Mutex::new(None));
    std::thread::scope(|s| for _ in 0..plan.files.len().min(4) { s.spawn(|| while !stop.load(Relaxed) {
        let Some((rel, m)) = plan.files.get(next.fetch_add(1, Relaxed)) else { break };
        if let Err(e) = one(top, to, rel, m) { stop.store(true, Relaxed); why.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(e); }
    }); });
    if let Some(e) = why.into_inner().unwrap_or_else(|e| e.into_inner()) { return Err(e) }
    for (first, rel) in &plan.links { let dst = to.join(rel); clear(&dst).map_err(|e| at(rel, e))?;
        if fs::hard_link(to.join(first), &dst).is_err() { if let Ok(m) = fs::symlink_metadata(top.join(rel)) { one(top, to, rel, &m)? } } }
    for (d, m) in &plan.dirs { let p = to.join(d); let _ = fs::set_permissions(&p, m.permissions()); same_time(&p, m) } // inner ones first; after what is in them
    Ok(())
}

/// Whether a copy of `src` in `to` shares its blocks and so takes no room: tried, as only the disk knows.
fn shares(src: &Path, to: &Path) -> bool {
    let probe = to.join(".bp-shares"); let _ = fs::remove_file(&probe);
    #[cfg(target_os = "linux")] let ok = { use std::os::fd::AsRawFd; matches!((fs::File::open(src), fs::File::create_new(&probe)), (Ok(a), Ok(b)) if unsafe { libc::ioctl(b.as_raw_fd(), 0x4004_9409 as _, a.as_raw_fd()) } == 0) }; // FICLONE
    #[cfg(target_os = "macos")] let ok = { use std::os::unix::ffi::OsStrExt; let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()); matches!((c(src), c(&probe)), (Ok(a), Ok(b)) if unsafe { libc::clonefile(a.as_ptr(), b.as_ptr(), 0) } == 0) };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))] let ok = { let _ = src; false };
    let _ = fs::remove_file(&probe); ok
}
/// Kept free on the disk beside the copy.
const SPARE: u64 = 64 << 20;
#[cfg(test)] tokio::task_local! { pub static FREE: u64; }

/// Copies the uncommitted work of the repository at `top` into its new worktree `to`; `say` is told what, before it starts. An error leaves `to` half made: the caller removes it.
pub async fn carry(top: &str, to: &str, say: &(dyn Fn(String) + Sync)) -> Result<(), String> {
    let q = [("GIT_OPTIONAL_LOCKS", "0")]; let diff = |f: &'static str| async move { git::run_ro_bytes(top, &["diff", "--no-renames", "--name-only", "-z", f, "HEAD", "--"], &q).await };
    git::with_safe(top, async {
        let (changed, new, deleted, added) = tokio::try_join!(diff("--diff-filter=d"), git::run_ro_bytes(top, &["ls-files", "-z", "-o", "--exclude-standard"], &q), diff("--diff-filter=D"), diff("--diff-filter=A"))?;
        let (t, d) = (PathBuf::from(top), PathBuf::from(to));
        #[cfg(test)] let known = FREE.try_with(|f| *f).ok(); #[cfg(not(test))] let known = None;
        let (plan, d) = tokio::task::spawn_blocking(move || {
            let mut p = Plan::default();
            for n in names(&changed).chain(names(&new)).filter(|n| !left_out(n)) { p.add(&t, path_of(n))? }
            if let (true, Some(f)) = (p.bytes > 0, known.or_else(|| crate::files::kicad::install::free_bytes(&d))) {
                if f < p.room + SPARE && !p.files.iter().max_by_key(|x| if x.1.is_file() { x.1.len() } else { 0 }).is_some_and(|x| shares(&t.join(&x.0), &d)) {
                    return Err(format!("the disk has too little room to copy this folder's uncommitted files into the thread's worktree: {}, and {} is free", p.what(), size_text(f)))
                }
            }
            // a design file that is gone stays, as strip_design takes them all out after this
            for n in names(&deleted).filter(|n| !design(&n.to_ascii_lowercase())) { let n = path_of(n); if missing(&t.join(&n)) { let p = d.join(&n); if fs::symlink_metadata(&p).is_ok() { clear(&p).map_err(|e| format!("{}: {e}", n.display()))? } } }
            Ok::<_, String>((p, d))
        }).await.map_err(|e| e.to_string())??;
        if !plan.files.is_empty() { say(plan.what()) }
        let t = PathBuf::from(top);
        let d = tokio::task::spawn_blocking(move || copy(&t, &d, &plan).map(|()| d)).await.map_err(|e| e.to_string())??;
        // files that were added there and not committed are so here
        let mut add = vec![]; for n in names(&added).filter(|n| !left_out(n)) { if fs::symlink_metadata(d.join(path_of(n))).is_ok() { add.extend(n); add.push(0) } }
        if !add.is_empty() { let r = git::run_env_in(to, &["--literal-pathspecs", "add", "-N", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"], &[], &add).await; if r.code != 0 { return Err(r.out.trim().to_string()) } }
        Ok(())
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::worktree::thread_wt;
    fn git(d: &Path, a: &[&str]) -> String { let o = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main"]).args(a).current_dir(d).output().unwrap(); assert!(o.status.success(), "git {a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).into_owned() }
    fn put(d: &Path, p: &str, x: &str) { let p = d.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, x).unwrap() }
    fn repo(name: &str) -> crate::plat::tmp::TempDir {
        let d = crate::plat::tmp::dir(name); git(&d, &["init", "-q"]);
        for p in ["b.kicad_pro", "kept", "gone", "edited", "turns/into/a/file", "mech/old.txt"] { put(&d, p, "committed") }
        git(&d, &["add", "."]); git(&d, &["commit", "-qm", "x"]); d
    }
    async fn go(d: &Path) -> String { thread_wt(d.to_str().unwrap(), true, "backplane/c", "", &mut None).await }
    fn nothing_left(d: &Path) { assert!(!d.join(".backplane/worktrees/backplane-c").exists()); assert_eq!(git(d, &["worktree", "list"]).lines().count(), 1); assert_eq!(git(d, &["branch", "--list", "backplane/*"]), ""); }

    #[tokio::test] async fn what_is_uncommitted_is_in_the_worktree_as_it_was() {
        // Windows disallows a literal '*'. Keep the bracket glob, leading space, quotes and Unicode there.
        let odd = if cfg!(windows) { " odd 'näme' [x]" } else { " odd 'näme' [x]*" };
        let d = repo("carry-all"); let r = |p: &str| fs::read_to_string(d.join(".backplane/worktrees/backplane-c").join(p));
        put(&d, "edited", "now"); fs::remove_file(d.join("gone")).unwrap(); fs::remove_file(d.join("mech/old.txt")).unwrap(); fs::remove_dir_all(d.join("turns")).unwrap(); put(&d, "turns", "a file");
        put(&d, "new/deep/one", "1"); put(&d, odd, "odd"); put(&d, "staged[1]", "s"); git(&d, &["--literal-pathspecs", "add", "staged[1]"]);
        for p in ["x.STEP", "lib.pretty/a", "sub/mfg/g", "b-backups/z", "a.lck", "q.fab.json", "m.backplane.json", "sub/fp-lib-table"] { put(&d, p, "design") }
        put(&d, ".backplane.json", "no design file"); put(&d, "ignored", "i"); put(&d, ".git/info/exclude", "/ignored\n");
        put(&d, "inner/f", "in a repository of its own"); git(&d.join("inner"), &["init", "-q"]); fs::create_dir(d.join("inner/empty")).unwrap();
        let w = go(&d).await; assert!(w.ends_with("backplane-c"), "{w}");
        for (p, x) in [("edited", "now"), ("kept", "committed"), ("turns", "a file"), ("new/deep/one", "1"), (odd, "odd"), ("staged[1]", "s"), (".backplane.json", "no design file"), ("inner/f", "in a repository of its own")] { assert_eq!(r(p).unwrap(), x, "{p}") }
        for p in ["gone", "ignored", "x.STEP", "lib.pretty/a", "sub/mfg/g", "b-backups/z", "a.lck", "q.fab.json", "m.backplane.json", "sub/fp-lib-table"] { assert!(r(p).is_err(), "{p}") }
        let w = Path::new(&w); assert!(w.join("inner/empty").is_dir() && w.join("inner/.git/HEAD").is_file() && w.join("mech/old.txt").is_file());
        let st = git(w, &["-c", "core.quotepath=false", "status", "--porcelain", "-uall"]); assert!(st.contains(" A staged[1]") && st.contains(" D gone") && st.contains(" M edited"), "{st}");
    }
    #[cfg(unix)] #[tokio::test] async fn links_modes_and_times_are_kept_and_no_link_leads_out_of_the_worktree() {
        use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
        let d = repo("carry-links"); let out = crate::plat::tmp::dir("carry-out"); symlink(&*out, d.join("dir")).unwrap(); symlink("kept", d.join("file")).unwrap(); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "links"]);
        fs::remove_file(d.join("dir")).unwrap(); put(&d, "dir/in", "inside"); fs::remove_file(d.join("file")).unwrap(); put(&d, "file", "a file now");
        put(&d, "run.sh", "#!"); fs::set_permissions(d.join("run.sh"), fs::Permissions::from_mode(0o750)).unwrap(); put(&d, "ro", "r"); fs::set_permissions(d.join("ro"), fs::Permissions::from_mode(0o444)).unwrap();
        symlink("nowhere", d.join("dangling")).unwrap(); fs::hard_link(d.join("run.sh"), d.join("same.sh")).unwrap(); put(&d, "inner/f", "x"); git(&d.join("inner"), &["init", "-q"]); symlink("f", d.join("inner/l")).unwrap();
        let odd = path_of(b"not-\xff-utf8"); let odd = fs::write(d.join(&odd), "bytes").is_ok().then_some(odd); // APFS takes no such name
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::new(1_000_000_000, 5_000_000); fs::File::open(d.join("ro")).unwrap().set_modified(old).unwrap();
        let w = go(&d).await; let w = PathBuf::from(w); let m = |p: &str| fs::symlink_metadata(w.join(p)).unwrap();
        assert_eq!((fs::read_to_string(w.join("dir/in")).unwrap().as_str(), fs::read_dir(&*out).unwrap().count()), ("inside", 0)); assert!(m("dir").is_dir() && m("file").is_file()); assert_eq!(fs::read_to_string(w.join("kept")).unwrap(), "committed");
        assert_eq!((m("run.sh").mode() & 0o777, m("ro").mode() & 0o777, m("ro").modified().unwrap()), (0o750, 0o444, old)); assert_eq!(m("run.sh").ino(), m("same.sh").ino());
        assert_eq!((fs::read_link(w.join("dangling")).unwrap(), fs::read_link(w.join("inner/l")).unwrap()), (PathBuf::from("nowhere"), PathBuf::from("f")));
        assert_eq!(m("dangling").mtime_nsec(), fs::symlink_metadata(d.join("dangling")).unwrap().mtime_nsec());
        if let Some(p) = odd { assert_eq!(fs::read_to_string(w.join(p)).unwrap(), "bytes") }
    }
    #[test] fn multi_board_files_are_not_carried_away_from_their_boards() {
        for f in ["system.kicad_mbsch", "sys/stack.kicad_mbasm", "a/b.kicad_pcb"] { assert!(left_out(f.as_bytes()), "{f}") }
        assert!(!left_out(b"src/main.c"));
    }
    #[test] fn a_file_gone_by_its_turn_is_left_out_and_one_written_meanwhile_is_taken() {
        let (a, b) = (crate::plat::tmp::dir("carry-a"), crate::plat::tmp::dir("carry-b")); for p in ["gone", "grows", "stays"] { put(&a, p, "1") } put(&b, "gone", "committed");
        let mut p = Plan::default(); for n in ["gone", "grows", "stays", "never"] { p.add(&a, n.into()).unwrap() }
        fs::remove_file(a.join("gone")).unwrap(); put(&a, "grows", "more than it was"); copy(&a, &b, &p).unwrap();
        assert!(!b.join("gone").exists()); assert_eq!((fs::read_to_string(b.join("grows")).unwrap().as_str(), fs::read_to_string(b.join("stays")).unwrap().as_str()), ("more than it was", "1"));
    }
    #[tokio::test] async fn too_little_room_is_said_before_the_copy_and_nothing_half_made_stays() {
        let d = repo("carry-room"); put(&d, "big", &"x".repeat(3 << 20)); let said = Mutex::new(vec![]);
        let shared = shares(&d.join("big"), &d); assert!(!d.join(".bp-shares").exists());
        let r = FREE.scope(SPARE + (2 << 20), crate::commands::worktree::thread_wt_say(d.to_str().unwrap(), true, "backplane/c", "", &mut None, &|x| said.lock().unwrap().push(x))).await;
        if shared { assert!(r.ends_with("backplane-c"), "a copy that shares its blocks needs no room: {r}"); return }
        assert_eq!(r, "error: the disk has too little room to copy this folder's uncommitted files into the thread's worktree: 1 file, 3.0 MB, and 66.0 MB is free");
        assert!(said.lock().unwrap().is_empty()); nothing_left(&d); assert_eq!(fs::metadata(d.join("big")).unwrap().len(), 3 << 20);
        let r = FREE.scope(SPARE + (3 << 20), crate::commands::worktree::thread_wt_say(d.to_str().unwrap(), true, "backplane/c", "", &mut None, &|x| said.lock().unwrap().push(x))).await;
        assert!(r.ends_with("backplane-c"), "{r}"); assert_eq!(*said.lock().unwrap(), ["1 file, 3.0 MB"]);
    }
    #[cfg(unix)] #[tokio::test] async fn a_copy_that_fails_half_way_leaves_no_worktree_and_no_branch() {
        use std::os::unix::fs::PermissionsExt;
        let d = repo("carry-half"); put(&d, "a", "1"); put(&d, "secret", "2"); fs::set_permissions(d.join("secret"), fs::Permissions::from_mode(0)).unwrap(); if fs::read(d.join("secret")).is_ok() { return } // root reads all
        let r = go(&d).await; assert!(r.starts_with("error: secret: "), "{r}"); nothing_left(&d);
        fs::set_permissions(d.join("secret"), fs::Permissions::from_mode(0o600)).unwrap(); assert!(go(&d).await.ends_with("backplane-c"));
    }
}
