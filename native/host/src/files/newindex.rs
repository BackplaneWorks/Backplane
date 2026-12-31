//! The index of a new worktree, made one that git can go by. `git worktree add` writes the files and the index within the same second, and git trusts no
//! entry as young as its index: every `status` read all those files again (29,186 of 60,000 at each look), and the hub's own looks may not write what
//! they learned. So the index is copied, the copy refreshed once that second is over, and put in the place of the one it was copied from.
//!   * In the background, after the thread has its folder: no turn waits for it. One at a time, at the lowest priority.
//!   * An agent's git may run meanwhile. `index.lock` is taken only when all files are read, for one comparison and one rename, and the refreshed index is
//!     dropped when the lock is held or the index is not byte for byte the one that was copied.
//!   * Git reads the files and decides. The new index is dated when the reading began, so a file written since is as young as its index, and read again.
use super::git;
use std::{path::Path, time::{Duration, SystemTime, UNIX_EPOCH}};

/// Below this many files nothing is done: a look at 2,000 such files takes git about 25 ms, 5 ms without them.
const FEW: u32 = 2000;
/// The copy, in the worktree's own git folder.
const COPY: &str = "backplane-new.index";
/// How often the copy is made again because the index was written in the running second.
const TRIES: usize = 5;

/// See above. True: the worktree has a refreshed index.
pub async fn settle(cwd: String) -> bool { settle_from(&cwd, FEW).await }
async fn settle_from(cwd: &str, few: u32) -> bool {
    static ONE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    if crate::copy::on() { return false }
    let Ok(_one) = ONE.acquire().await else { return false };
    let Some(read) = refreshed(cwd, few).await else { return false };
    tokio::task::spawn_blocking(move || read.put()).await.unwrap_or(false)
}

/// The refreshed copy of an index, gone with it (its lock too, when git was cut).
struct Copy { gd: String, was: Vec<u8>, /** the date of that index */ dated: SystemTime, /** when the reading began, by the clock of the disk it is on */ began: SystemTime }
impl Drop for Copy { fn drop(&mut self) { let c = self.path(); for f in [format!("{c}.lock"), c] { let _ = std::fs::remove_file(f); } } }
fn secs(t: SystemTime) -> u64 { t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
impl Copy {
    fn path(&self) -> String { format!("{}/{COPY}", self.gd) }
    /// The index of git folder `gd`, copied with its own time (git judges an entry's age by it). None: few files, or no index to copy (a split one, SHA-256,
    /// a mark a copy would lose). `began` is younger than every file the index was written with, once it is of a later second.
    fn of(gd: &str, few: u32) -> Option<Copy> {
        let real = format!("{gd}/index"); let m = std::fs::symlink_metadata(&real).ok().filter(|m| m.is_file())?;
        let was = std::fs::read(&real).ok()?;
        if u32::from_be_bytes(was.get(8..12)?.try_into().ok()?) < few || git::split_index_in(gd) || git::index_copyable(&was) != Some(true) { return None }
        let mut c = Copy { gd: gd.into(), was, dated: m.modified().ok()?, began: UNIX_EPOCH }; let p = c.path();
        std::fs::write(&p, &c.was).ok()?; c.began = std::fs::metadata(&p).and_then(|m| m.modified()).ok()?;
        std::fs::File::options().write(true).open(&p).and_then(|f| f.set_modified(c.dated)).ok()?;
        Some(c)
    }
    /// Puts the copy in the place of the index it was made from, as git does it: the new one is `index.lock`, then `index`.
    fn put(&self) -> bool {
        let (copy, real, lock) = (self.path(), format!("{}/index", self.gd), format!("{}/index.lock", self.gd));
        let same = || std::fs::read(&real).is_ok_and(|b| b == self.was);
        // what git learned may be its date alone (every file was as it is listed: the same bytes, written later); not written: nothing to learn
        if std::fs::metadata(&copy).and_then(|m| m.modified()).map_or(true, |t| t == self.dated) || !same() { return false }
        if std::fs::File::options().write(true).open(&copy).and_then(|f| f.set_modified(self.began)).is_err() { return false }
        if std::fs::hard_link(&copy, &lock).is_err() { return false } // another git has it (or the disk has no links)
        let put = same() && std::fs::rename(&lock, &real).is_ok();
        if !put { let _ = std::fs::remove_file(&lock); }
        put
    }
}
/// The worktree's index copied, and git's look at every file the copy is not sure of written to it.
async fn refreshed(cwd: &str, few: u32) -> Option<Copy> {
    let d = git::dirs_of(cwd).await.ok()??; if d.object_format != "sha1" { return None }
    for _ in 0..TRIES {
        let gd = d.git_dir.clone();
        let c = tokio::task::spawn_blocking(move || Copy::of(&gd, few)).await.ok()??;
        let written = std::fs::metadata(format!("{}/index", c.gd)).and_then(|m| m.modified()).ok()?;
        if secs(c.began) <= secs(written) { drop(c); tokio::time::sleep(Duration::from_millis(1050)).await; continue }
        let idx = c.path();
        let r = git::LOW.scope((), git::with_safe_if_needed(cwd, git::run_idx(cwd, &idx, &["-c", "core.splitIndex=false", "status", "--porcelain", "--untracked-files=no", "--ignore-submodules=all"]))).await;
        return (r.code == 0).then_some(c)
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn g(d: &str, a: &[&str]) -> String { let r = git::run(d, a).await; assert_eq!(r.code, 0, "{a:?}: {}", r.out); r.out }
    /// A worktree of six files whose index is of the second its files are of, as `git worktree add` leaves it: (worktree, its git folder, what keeps both).
    async fn fresh(name: &str) -> (String, String, crate::plat::tmp::TempDir) {
        let kept = crate::plat::tmp::dir(name); let d = kept.to_string_lossy().into_owned();
        g(&d, &["init", "-q"]).await;
        for (k, v) in [("user.name", "Test"), ("user.email", "test@example.invalid"), ("core.autocrlf", "false"), ("core.trustctime", "false")] {
            g(&d, &["config", "--local", k, v]).await;
        }
        for i in 0..6 { std::fs::write(format!("{d}/f{i}.txt"), format!("text {i}\n")).unwrap(); }
        g(&d, &["add", "-A"]).await; g(&d, &["commit", "-qm", "i"]).await;
        let w = format!("{d}/w"); g(&d, &["worktree", "add", "-q", "--detach", &w]).await;
        let gd = g(&w, &["rev-parse", "--absolute-git-dir"]).await.trim().to_string();
        let t = UNIX_EPOCH + Duration::from_secs(secs(SystemTime::now()) - 20);
        for i in 0..6 { at(&format!("{w}/f{i}.txt"), t); }
        g(&w, &["update-index", "-q", "--refresh"]).await; at(&format!("{gd}/index"), t);
        assert_eq!(unsure(&w, &gd).await, 6);
        (w, gd, kept)
    }
    fn at(f: &str, t: SystemTime) { std::fs::File::options().write(true).open(f).unwrap().set_modified(t).unwrap(); }
    /// The entries git reads again at each look: not older than the index (git's own rule, in whole seconds).
    async fn unsure(w: &str, gd: &str) -> usize {
        let index = secs(std::fs::metadata(format!("{gd}/index")).unwrap().modified().unwrap());
        g(w, &["ls-files", "--debug"]).await.lines().filter_map(|l| l.trim().strip_prefix("mtime: ")?.split(':').next()?.parse::<u64>().ok()).filter(|m| *m >= index).count()
    }
    fn left(gd: &str) -> Vec<String> { std::fs::read_dir(gd).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(COPY) || n == "index.lock").collect() }
    async fn look(w: &str) -> String { let r = git::run_ro_env(w, &["status", "--porcelain"], &[("GIT_OPTIONAL_LOCKS", "0")]).await; assert_eq!(r.code, 0, "{}", r.out); r.out }

    #[tokio::test] async fn a_new_worktrees_files_are_read_once_more_and_then_known() {
        let (w, gd, _d) = fresh("newindex").await;
        let before = std::fs::read(format!("{gd}/index")).unwrap();
        assert!(!settle_from(&w, 7).await, "few files"); assert_eq!(std::fs::read(format!("{gd}/index")).unwrap(), before);
        assert!(settle_from(&w, 6).await);
        assert_eq!((unsure(&w, &gd).await, look(&w).await.as_str(), left(&gd)), (0, "", vec![]));
        let known = std::fs::read(format!("{gd}/index")).unwrap();
        assert!(!settle_from(&w, 6).await, "nothing left to learn"); assert_eq!(std::fs::read(format!("{gd}/index")).unwrap(), known);
    }
    /// The case git's rule is for: written again in the same second, as long as before. Neither its size nor its time tells.
    #[tokio::test] async fn a_file_changed_in_the_same_second_with_the_same_size_is_still_changed() {
        let (w, gd, _d) = fresh("newindex-same").await; let f = format!("{w}/f3.txt");
        let t = std::fs::metadata(&f).unwrap().modified().unwrap(); std::fs::write(&f, "TEXT 3\n").unwrap(); at(&f, t);
        assert_eq!(look(&w).await, " M f3.txt\n");
        assert!(settle_from(&w, 0).await);
        assert_eq!(look(&w).await, " M f3.txt\n");
        assert_eq!(git::run_ro(&w, &["diff", "--name-only"]).await.out.trim(), "f3.txt"); assert_eq!(left(&gd), Vec::<String>::new());
    }
    /// The index is dated when the reading began, not when it ended: a file written in between is read again by the next look.
    #[tokio::test] async fn the_index_is_as_old_as_the_beginning_of_the_reading() {
        let (w, gd, _d) = fresh("newindex-began").await; let index = format!("{gd}/index");
        let c = refreshed(&w, 0).await.unwrap(); let began = c.began; tokio::time::sleep(Duration::from_millis(1100)).await;
        assert!(c.put()); assert_eq!(secs(std::fs::metadata(&index).unwrap().modified().unwrap()), secs(began));
    }
    #[tokio::test] async fn an_index_another_git_wrote_or_holds_is_left_alone() {
        let (w, gd, _d) = fresh("newindex-busy").await; let (index, lock) = (format!("{gd}/index"), format!("{gd}/index.lock"));
        let c = refreshed(&w, 0).await.unwrap(); assert!(!Path::new(&lock).exists(), "not held while the files are read");
        std::fs::write(format!("{w}/new.txt"), "n\n").unwrap(); g(&w, &["add", "new.txt"]).await; let theirs = std::fs::read(&index).unwrap();
        assert!(!c.put()); drop(c);
        assert_eq!((std::fs::read(&index).unwrap() == theirs, look(&w).await.as_str(), left(&gd)), (true, "A  new.txt\n", vec![]));
        let (w, gd, _d2) = fresh("newindex-held").await; let (index, lock) = (format!("{gd}/index"), format!("{gd}/index.lock"));
        let c = refreshed(&w, 0).await.unwrap(); std::fs::write(&lock, "theirs").unwrap(); let was = std::fs::read(&index).unwrap();
        assert!(!c.put()); drop(c);
        assert_eq!((std::fs::read(&index).unwrap() == was, std::fs::read(&lock).unwrap(), left(&gd)), (true, b"theirs".to_vec(), vec!["index.lock".to_string()]));
    }
}
