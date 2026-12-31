//! What the merge check (merge.rs) found for a lane that is not merged, used again while nothing behind it moved. It asks about every
//! unmerged worktree once a minute, for ever, and each time that was three to six programs to hear the same.
//!
//! The answer is kept with a hash of the files git made it from: the worktree's `.git`, HEAD, HEAD's reflog and own config, the branches
//! HEAD and the lane name with their reflogs, the four mains, packed-refs, the repository's config and the person's. Each by its content
//! or its first lines, and by its file's times, size and number. Only what is read here is known to be complete: another way to keep refs
//! (reftable), a config that includes another file, a ref that names a ref, a `.git` that is a link, or any error, and git is asked as before.
//!
//! Time: a file (or for one that is not there, its folder) touched within `YOUNG` of now, or dated in the future, keeps nothing and answers
//! nothing. So a second change within one tick of the file system's clock cannot hide behind the first.
//! An answer counts once git gave it twice for the same files: a git that was killed looks like one that said no.
//!
//! It can only make a merge show late, by an hour at most (`merge::NotIn`), never remove anything: "landed" is not kept, and once one lane of
//! a thread has landed the others are asked again without this (`merge::states`).
use super::merge::{self, Key, Lane, NotIn, MAINS};
use std::collections::{hash_map::DefaultHasher, HashMap};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const YOUNG: Duration = Duration::from_secs(3);
/// A config, HEAD or loose ref larger than this is not one we know.
const SMALL: u64 = 256 << 10;

struct Kept { files: u64, lane: Lane, /** the mains it was found not to be in */ not_in: Vec<Key>, at: Instant, twice: bool }
pub struct Quiet { kept: std::sync::Mutex<HashMap<(String, String, String), Kept>>, young: Duration }
impl Default for Quiet { fn default() -> Self { Quiet { kept: Default::default(), young: YOUNG } } }

// Move tests use a fixed observation time (2100-01-01 UTC) after all fixture writes.
// Even with no minimum age a fresh Windows timestamp can be ahead of the wall clock.
#[cfg(test)]
fn fixture_now() -> SystemTime { UNIX_EPOCH + Duration::from_secs(4_102_444_800) }

impl Quiet {
    #[cfg(test)] pub(super) fn at_once() -> Quiet { Quiet { young: Duration::ZERO, ..Default::default() } }
    /// `merge::lane`, and whether the answer is a kept one.
    pub async fn lane(&self, not_in: &NotIn, root: &str, branch: &str, wt: &str) -> (Lane, bool) {
        let k = (root.to_string(), branch.to_string(), wt.to_string());
        let before = self.files(&k).await;
        if let Some(files) = before {
            if let Some(q) = self.kept.lock().unwrap().get(&k) {
                if q.twice && q.files == files && q.at.elapsed() < not_in.keep && q.not_in.iter().all(|m| not_in.has(m)) { return (q.lane, true) }
            }
        }
        let (lane, sure) = merge::ask(not_in, root, branch, wt).await;
        // the files read again: what git was asked about is what they said the whole time
        let after = if before.is_some() && sure.is_some() { self.files(&k).await } else { None };
        let mut m = self.kept.lock().unwrap();
        let old = m.remove(&k);
        if let (Some(files), Some(not_in_), true) = (before, sure, before == after) {
            let twice = old.is_some_and(|o| o.files == files && o.lane == lane && o.at.elapsed() < not_in.keep);
            m.retain(|_, q| q.at.elapsed() < not_in.keep);
            m.insert(k, Kept { files, lane, not_in: not_in_, at: Instant::now(), twice });
        }
        (lane, false)
    }
    /// The hash of a lane's files, None when they are not all of a kind we know. On a thread for slow reads: the folder may be on a network drive.
    async fn files(&self, (root, branch, wt): &(String, String, String)) -> Option<u64> {
        let (r, b, w, young) = (root.clone(), branch.clone(), wt.clone(), self.young);
        tokio::task::spawn_blocking(move || files(&r, &b, &w, young)).await.ok()?
    }
}

fn files(root: &str, branch: &str, wt: &str, young: Duration) -> Option<u64> {
    if crate::files::git::git_env_set() { return None }
    #[cfg(not(test))]
    let now = SystemTime::now();
    #[cfg(test)]
    let now = if young.is_zero() { fixture_now() } else { SystemTime::now() };
    let mut s = Files { h: DefaultHasher::new(), old: now.checked_sub(young)? };
    let (own, common) = s.checkout(Path::new(root))?;
    s.config(&own.join("config.worktree"))?;
    s.repository(&common)?;
    s.branch(&common, branch)?; s.lines(&common.join("logs/refs/heads").join(branch))?;
    let there = merge::has_wt(wt); there.hash(&mut s.h);
    if there {
        let (own, theirs) = s.checkout(Path::new(wt))?;
        s.config(&own.join("config.worktree"))?;
        // A linked checkout's commondir is canonical (on Windows it can have the verbatim prefix).
        let shared = theirs == common || std::fs::canonicalize(&common).is_ok_and(|p| p == theirs);
        if !shared { s.repository(&theirs)?; }
        let head = s.small(&own.join("HEAD"))??;
        match head.trim_end().strip_prefix("ref: ") {
            // its reflog too: git shows that one for a HEAD that has none of its own
            Some(r) => {
                let b = r.strip_prefix("refs/heads/")?;
                // The assigned branch and its reflog were read above. A switch makes both branches matter.
                if !shared || b != branch { s.branch(&theirs, b)?; s.lines(&theirs.join("logs/refs/heads").join(b))? }
            }
            None => oid(&head)?,
        }
        s.lines(&own.join("logs/HEAD"))?;
    }
    for f in persons_configs() { s.stat(&f)?; }
    Some(s.h.finish())
}
/// The person's own git configs. What one of them includes, and the computer's, are not looked at: those can only make a merge show late.
fn persons_configs() -> Vec<PathBuf> {
    if let Some(f) = std::env::var_os("GIT_CONFIG_GLOBAL") { return vec![f.into()] }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| Some(home.as_ref()?.join(".config")));
    [home.map(|h| h.join(".gitconfig")), xdg.map(|x| x.join("git/config"))].into_iter().flatten().collect()
}
fn oid(s: &str) -> Option<()> { let s = s.trim_end(); (matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(()) }

struct Files { h: DefaultHasher, /** a file touched after this is too young */ old: SystemTime }
impl Files {
    fn settled(&self, t: SystemTime) -> Option<()> { (t <= self.old).then_some(()) }
    /// The file's times, size and number; false when it is not there. None: too young, not a file, or an error.
    fn stat(&mut self, p: &Path) -> Option<bool> {
        #[cfg(test)] tests::LOOKS.with(|v| { if let Some(paths) = v.borrow_mut().as_mut() { paths.push(p.to_owned()); } });
        use std::io::ErrorKind::{NotADirectory, NotFound};
        let gone = |e: &std::io::Error| matches!(e.kind(), NotFound | NotADirectory);
        let m = match std::fs::metadata(p) {
            Ok(m) => m,
            Err(e) if gone(&e) => {
                // it may have been there a moment ago: then the nearest folder that is there was touched
                let up = p.ancestors().skip(1).find_map(|d| match std::fs::metadata(d) { Err(e) if gone(&e) => None, r => Some(r.ok()) })??;
                self.settled(up.modified().ok()?)?; 0u8.hash(&mut self.h); return Some(false)
            }
            Err(_) => return None,
        };
        if !m.is_file() { return None }
        let t = m.modified().ok()?; self.settled(t)?;
        1u8.hash(&mut self.h); m.len().hash(&mut self.h); t.duration_since(UNIX_EPOCH).ok()?.hash(&mut self.h);
        #[cfg(unix)] {
            use std::os::unix::fs::MetadataExt;
            // the time of the last change to the file's record: a file moved here with an old time is young too
            self.settled(UNIX_EPOCH + Duration::new(u64::try_from(m.ctime()).ok()?, m.ctime_nsec() as u32))?;
            (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()).hash(&mut self.h);
        }
        #[cfg(windows)] { use std::os::windows::fs::MetadataExt; m.creation_time().hash(&mut self.h); }
        Some(true)
    }
    /// A small text file, whole; Some(None) when it is not there.
    fn small(&mut self, p: &Path) -> Option<Option<String>> {
        if !self.stat(p)? { return Some(None) }
        let mut t = String::new(); std::fs::File::open(p).ok()?.take(SMALL + 1).read_to_string(&mut t).ok()?;
        if t.len() as u64 > SMALL { return None }
        t.hash(&mut self.h); Some(Some(t))
    }
    /// A reflog: its first lines, where the oldest commit is, and its size.
    fn lines(&mut self, p: &Path) -> Option<()> {
        if !self.stat(p)? { return Some(()) }
        let mut b = vec![]; std::fs::File::open(p).ok()?.take(4096).read_to_end(&mut b).ok()?; b.hash(&mut self.h); Some(())
    }
    /// A repository's or worktree's config: none that names another file, or another way to keep refs.
    fn config(&mut self, p: &Path) -> Option<()> {
        let Some(t) = self.small(p)? else { return Some(()) };
        let t = t.to_ascii_lowercase(); (!t.contains("[include") && !t.contains("refstorage")).then_some(())
    }
    /// A branch's own file, if it has one (else it is in packed-refs).
    fn branch(&mut self, common: &Path, name: &str) -> Option<()> {
        if name.split('/').any(|x| x.is_empty() || x.starts_with('.')) || name.contains(['\\', ':', '~', '^', '@', '*', '?', '[', ' ']) || name.contains("..") { return None }
        self.loose(&common.join("refs/heads").join(name))
    }
    fn loose(&mut self, p: &Path) -> Option<()> { match self.small(p)? { Some(t) => oid(&t), None => Some(()) } }
    fn repository(&mut self, common: &Path) -> Option<()> {
        if common.join("reftable").exists() || !common.join("objects").is_dir() { return None }
        if !common.join("config").is_file() { return None }
        self.config(&common.join("config"))?; self.stat(&common.join("packed-refs"))?;
        for m in MAINS { self.loose(&common.join(m))?; }
        Some(())
    }
    /// A checkout's own git folder and its repository's, by its `.git`: a folder, or a file that names one.
    fn checkout(&mut self, dir: &Path) -> Option<(PathBuf, PathBuf)> {
        let dot = dir.join(".git"); let m = std::fs::symlink_metadata(&dot).ok()?;
        if m.is_dir() { return (!dot.join("commondir").exists()).then(|| (dot.clone(), dot)) }
        if !m.is_file() { return None }
        let own = dir.join(self.small(&dot)??.strip_prefix("gitdir: ")?.trim_end_matches(['\n', '\r']));
        let common = match self.small(&own.join("commondir"))? { Some(c) => std::fs::canonicalize(own.join(c.trim_end_matches(['\n', '\r']))).ok()?, None => own.clone() };
        Some((own, common))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::git;
    fn try_sh(d: &Path, a: &[&str]) -> bool { std::process::Command::new("git").args(a).current_dir(d).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap().status.success() }
    fn sh(d: &Path, a: &[&str]) { assert!(try_sh(d, a), "{a:?}") }
    fn commit(d: &Path, file: &str, text: &str) { std::fs::write(d.join(file), text).unwrap(); sh(d, &["add", file]); sh(d, &["commit", "-q", "-m", text]); }
    /// A repository with a lane that has one commit main lacks.
    fn repo(name: &str) -> (crate::plat::tmp::TempDir, String) {
        let d = crate::plat::tmp::dir(&format!("quiet-{name}"));
        sh(&d, &["init", "-q", "-b", "main"]); commit(&d, "f", "a");
        let wt = format!("{}/.backplane/worktrees/w1", d.display()); sh(&d, &["worktree", "add", "-q", "-b", "w1", &wt]); commit(Path::new(&wt), "b", "b"); (d, wt)
    }
    thread_local! { pub(super) static LOOKS: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) }; }
    #[test]
    fn one_look_per_branch_and_reflog() {
        let (d, wt) = repo("once");
        for switched in [false, true] {
            if switched { sh(Path::new(&wt), &["switch", "-c", "other"]) }
            LOOKS.set(Some(vec![]));
            let got = files(d.to_str().unwrap(), "w1", &wt, Duration::ZERO);
            let paths = LOOKS.take().unwrap();
            assert!(got.is_some());
            for dir in [".git/refs/heads", ".git/logs/refs/heads"] {
                let count = |b: &str| paths.iter().filter(|p| p.ends_with(Path::new(dir).join(b))).count();
                assert_eq!(count("w1"), 1, "{dir}");
                assert_eq!(count("other"), usize::from(switched), "{dir}");
            }
        }
    }
    fn at_once() -> Quiet { Quiet::at_once() }
    fn programs(r: &str, wt: &str) -> usize { git::started(r).len() + git::started(wt).len() }
    struct Lanes { q: Quiet, n: NotIn, r: String, wt: String }
    impl Lanes {
        async fn ask(&self) -> (Lane, bool) { self.q.lane(&self.n, &self.r, "w1", &self.wt).await }
        /// Asked until the answer is a kept one, which must be the plain one.
        async fn settle(&self, why: &str) {
            for _ in 0..2 { assert!(!self.ask().await.1, "{why}: git is asked") }
            let (l, kept) = self.ask().await;
            assert!(kept, "{why}: and then it is known (files={:?})", self.q.files(&(self.r.clone(), "w1".into(), self.wt.clone())).await);
            assert_eq!(l, merge::lane(&NotIn::default(), &self.r, "w1", &self.wt).await, "{why}");
        }
    }

    #[tokio::test] async fn quiet_lanes_start_no_program() {
        let (d, wt) = repo("count"); let r = d.to_str().unwrap(); let (q, n) = (at_once(), NotIn::default());
        // unmerged; with no commit of its own; a name an agent wrote that is no branch
        let fresh = format!("{r}/.backplane/worktrees/w2"); sh(&d, &["worktree", "add", "-q", "-b", "w2", &fresh]);
        let lanes = [("w1", wt.as_str(), Lane::Pending), ("w2", &fresh, Lane::Empty), ("none", "", Lane::Empty)];
        let count = || programs(r, &wt) + git::started(&fresh).len();
        for _ in 0..2 { for (b, w, want) in lanes { assert_eq!(q.lane(&n, r, b, w).await, (want, false)) } }
        let n0 = count(); assert!(n0 >= 10);
        for _ in 0..10 { for (b, w, want) in lanes { assert_eq!(q.lane(&n, r, b, w).await, (want, true)) } }
        assert_eq!(count(), n0, "ten minutes in which nothing moved");
    }
    #[tokio::test] async fn whatever_moves_asks_git_again() {
        let (d, wt) = repo("moves"); let w = Path::new(&wt).to_path_buf(); let own = d.join(".git/worktrees/w1");
        let l = Lanes { q: at_once(), n: NotIn::default(), r: d.to_str().unwrap().into(), wt: wt.clone() };
        l.settle("the first time").await;
        commit(&w, "c", "c"); l.settle("a commit").await;
        sh(&w, &["reset", "-q", "--hard", "HEAD~1"]); l.settle("a reset").await;
        sh(&w, &["checkout", "-q", "-b", "other"]); l.settle("HEAD on another branch").await; commit(&w, "o", "o"); l.settle("a commit there").await;
        sh(&w, &["checkout", "-q", "--detach"]); l.settle("HEAD on no branch").await;
        sh(&w, &["checkout", "-q", "w1"]); l.settle("and back").await;
        sh(&d, &["update-ref", "refs/heads/w1", "other"]); l.settle("the branch moved from outside").await;
        commit(&d, "m", "m"); l.settle("main").await;
        sh(&d, &["update-ref", "refs/remotes/origin/main", "main~1"]); l.settle("a fetch").await;
        sh(&d, &["pack-refs", "--all"]); l.settle("refs packed").await;
        sh(&d, &["update-ref", "refs/remotes/origin/main", "main"]); sh(&d, &["pack-refs", "--all"]); l.settle("a packed ref").await;
        sh(&d, &["config", "diff.algorithm", "patience"]); l.settle("the repository's config").await;
        sh(&d, &["config", "extensions.worktreeConfig", "true"]); l.settle("worktrees with configs").await; sh(&w, &["config", "--worktree", "diff.algorithm", "minimal"]); l.settle("the worktree's config").await;
        std::fs::write(own.join("logs/HEAD"), std::fs::read_to_string(own.join("logs/HEAD")).unwrap().lines().last().unwrap().to_string() + "\n").unwrap(); l.settle("a reflog that was cut").await;
        sh(&d, &["config", "core.logAllRefUpdates", "false"]); std::fs::remove_file(own.join("logs/HEAD")).unwrap(); l.settle("a reflog switched off and gone").await;
        sh(&w, &["checkout", "-q", "other"]); l.settle("on another branch without a reflog").await;
        std::fs::write(d.join(".git/logs/refs/heads/other"), "").unwrap(); l.settle("the reflog of the branch HEAD is on, which git shows for HEAD").await;
        sh(&w, &["checkout", "-q", "--detach"]); l.settle("on no branch without a reflog").await; commit(&w, "h", "h"); l.settle("a commit only HEAD tells of").await;
        sh(&w, &["checkout", "-q", "w1"]); l.settle("back again").await; std::fs::write(d.join(".git/logs/refs/heads/w1"), "").unwrap(); l.settle("the lane's reflog emptied").await;
        sh(&d, &["config", "core.logAllRefUpdates", "true"]);
        sh(&d, &["worktree", "remove", "--force", &wt]); l.settle("the worktree gone").await;
        sh(&d, &["worktree", "add", "-q", &wt, "w1"]); l.settle("and made again under its name").await;
        sh(&d, &["worktree", "remove", "--force", &wt]); sh(&d, &["branch", "-D", "w1"]); l.settle("the branch gone too").await;
        sh(&d, &["worktree", "add", "-q", "-b", "w1", &wt]); l.settle("both made again, with no commit").await;
        assert_eq!(l.ask().await, (Lane::Empty, true));
        // it lands: seen at once and never kept
        commit(&w, "z", "z"); l.settle("work again").await; sh(&d, &["merge", "-q", "--no-edit", "w1"]);
        for _ in 0..3 { assert_eq!(l.ask().await, (Lane::Landed("ancestor"), false)) }
    }
    #[tokio::test] async fn anything_unusual_asks_git_each_time() {
        let (d, wt) = repo("odd"); let g = d.join(".git"); let r = d.to_str().unwrap().to_string();
        let l = Lanes { q: at_once(), n: NotIn::default(), r: r.clone(), wt };
        l.settle("as it is").await;
        let asks = |why: &'static str| { let l = &l; async move { for _ in 0..4 { let n0 = programs(&l.r, &l.wt); assert!(!l.ask().await.1, "{why}"); assert!(programs(&l.r, &l.wt) > n0, "{why}") } } };
        let config = std::fs::read_to_string(g.join("config")).unwrap();
        std::fs::write(g.join("more"), "").unwrap(); std::fs::write(g.join("config"), format!("{config}[Include]\n\tpath = more\n")).unwrap(); asks("a config that names another file").await;
        std::fs::write(g.join("config"), &config).unwrap();
        std::fs::create_dir(g.join("reftable")).unwrap(); asks("another way to keep refs").await; std::fs::remove_dir(g.join("reftable")).unwrap();
        sh(&d, &["symbolic-ref", "refs/remotes/origin/main", "refs/heads/main"]); asks("a ref that names a ref").await; sh(&d, &["symbolic-ref", "-d", "refs/remotes/origin/main"]);
        std::fs::create_dir_all(g.join("refs/remotes/origin")).unwrap(); std::fs::write(g.join("refs/remotes/origin/main"), "1234567890123456789012345678901234567890\n").unwrap(); asks("a main git cannot read").await;
        std::fs::remove_file(g.join("refs/remotes/origin/main")).unwrap(); l.settle("as it was").await;
        let real = crate::plat::tmp::dir("quiet-odd-none"); assert_eq!(l.q.lane(&l.n, real.to_str().unwrap(), "w1", "").await, (Lane::Empty, false)); assert_eq!(l.q.lane(&l.n, real.to_str().unwrap(), "w1", "").await.1, false, "no repository");
        for b in ["../x", "a~1", "a..b", "a:b", "a@{1}", "/a", ""] { for _ in 0..3 { assert!(!l.q.lane(&l.n, &r, b, "").await.1, "{b:?} is no name to look a file up by") } }
    }
    #[tokio::test] async fn a_change_a_moment_ago_keeps_nothing() {
        // the file system's clock may tick once in some milliseconds, or in two seconds: until the files are older than that, git is asked
        assert!(Quiet::default().young >= Duration::from_secs(2), "FAT keeps two seconds");
        // an hour here: however slow the computer is, the files are younger
        let (d, wt) = repo("young"); let l = Lanes { q: Quiet { young: Duration::from_secs(3600), ..Default::default() }, n: NotIn::default(), r: d.to_str().unwrap().into(), wt };
        for _ in 0..4 { assert!(!l.ask().await.1) }
        assert!(l.q.kept.lock().unwrap().is_empty());
        // Tomorrow is old enough for the fixture clock, but never known against the real one.
        let mut l = Lanes { q: at_once(), ..l }; l.settle("old enough").await;
        std::fs::File::options().append(true).open(d.join(".git/config")).unwrap().set_modified(SystemTime::now() + Duration::from_secs(86400)).unwrap();
        l.settle("ahead of the wall clock").await;
        l.q.young = Duration::from_nanos(1); // real clock, even with the smallest positive age
        for _ in 0..4 { assert!(!l.ask().await.1) }
        assert!(l.q.kept.lock().unwrap().is_empty());
    }
    #[tokio::test] async fn one_no_is_not_enough_and_an_hour_is() {
        let (d, wt) = repo("twice"); let mut l = Lanes { q: at_once(), n: NotIn::default(), r: d.to_str().unwrap().into(), wt }; let k = (l.r.clone(), "w1".to_string(), l.wt.clone());
        l.settle("known").await;
        // a git that was killed said there is no such branch: the next answer is another, and starts again
        { let mut m = l.q.kept.lock().unwrap(); let e = m.get_mut(&k).unwrap(); e.lane = Lane::Empty; e.not_in.clear(); e.twice = false; }
        assert_eq!(l.ask().await, (Lane::Pending, false)); assert_eq!(l.ask().await, (Lane::Pending, false)); assert_eq!(l.ask().await, (Lane::Pending, true));
        l.n.keep = Duration::ZERO; for _ in 0..3 { assert!(!l.ask().await.1, "the time is up") }
    }
    #[tokio::test] async fn random_work_gives_the_plain_answers() {
        let num = |k: &str, or: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
        random_work(num("QUIET_SEED", 1), num("QUIET_SEEDS", 2), 40).await
    }
    async fn random_work(seed0: u64, seeds: u64, steps: u64) {
        let (mut asked, mut kept_n) = (0, 0); let mut seen = std::collections::BTreeMap::new();
        for seed in seed0..seed0 + seeds {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1; let mut rnd = move |n: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) % n };
            let (d, wt) = repo(&format!("random{seed}")); let r = d.to_str().unwrap(); let w = Path::new(&wt).to_path_buf(); let young = Duration::from_millis(40);
            let (q, n) = (Quiet { young, ..Default::default() }, NotIn::default()); let mut did = vec![];
            // every other one without reflogs, which else tell of most moves by themselves
            if seed % 2 == 0 { sh(&d, &["config", "core.logAllRefUpdates", "false"]); std::fs::remove_file(d.join(".git/worktrees/w1/logs/HEAD")).unwrap(); }
            for i in 0..steps {
                for _ in 0..rnd(3) {
                    let op = rnd(40); did.push(op); let t = format!("{seed}.{i}.{}", rnd(1000)); let own = d.join(".git/worktrees/w1");
                    let add = |at: &Path| { if at.exists() { let _ = std::fs::write(at.join(format!("n{}", t.len() + i as usize % 7)), &t); try_sh(at, &["add", "-A", "--", ":!.backplane"]); try_sh(at, &["commit", "-q", "-m", &t]); } };
                    let git = |at: &Path, a: &[&str]| { if at.exists() { try_sh(at, a); } };
                    match op {
                        0..=3 | 30..=35 => add(&w), 4 | 5 => add(&d),
                        6 => git(&d, &["merge", "-q", "--no-edit", "w1"]), 7 => { git(&d, &["merge", "-q", "--squash", "w1"]); git(&d, &["commit", "-q", "-m", "squash"]) }
                        8 => { git(&d, &["cherry-pick", "w1"]); git(&d, &["cherry-pick", "--abort"]) } 9 => git(&w, &["reset", "-q", "--hard", "HEAD~1"]),
                        10 => git(&w, &["reset", "-q", "--hard", "main"]), 11 => git(&w, &["commit", "-q", "--amend", "-m", &t]), 12 => git(&d, &["reset", "-q", "--hard", "HEAD~1"]),
                        13 => git(&d, &["update-ref", "refs/remotes/origin/main", "main"]), 14 => git(&d, &["update-ref", "refs/remotes/origin/main", "w1"]), 15 => git(&d, &["update-ref", "-d", "refs/remotes/origin/main"]),
                        16 => git(&d, &["pack-refs", "--all"]), 17 => git(&d, &["update-ref", "refs/heads/w1", "main"]), 18 => git(&d, &["reflog", "expire", "--expire=now", "--all"]),
                        19 => { let _ = std::fs::remove_file(own.join("logs/HEAD")); } 20 => git(&d, &["config", "core.logAllRefUpdates", ["true", "false"][rnd(2) as usize]]),
                        21 => git(&d, &["config", "diff.algorithm", ["patience", "minimal", "myers"][rnd(3) as usize]]), 22 => git(&w, &["checkout", "-q", "-B", "other"]), 23 => git(&w, &["checkout", "-q", "--detach"]),
                        24 => git(&w, &["checkout", "-q", "w1"]), 25 => git(&d, &["worktree", "remove", "--force", &wt]), 26 => { git(&d, &["worktree", "remove", "--force", &wt]); git(&d, &["branch", "-D", "w1"]); git(&d, &["worktree", "add", "-q", "-b", "w1", &wt]) }
                        27 => { git(&d, &["worktree", "prune"]); if !try_sh(&d, &["worktree", "add", "-q", &wt, "w1"]) { git(&d, &["worktree", "add", "-q", "-b", "w1", &wt]) } }
                        36 | 37 => { git(&d, &["update-ref", "refs/remotes/origin/main", ["w1", "main"][rnd(2) as usize]]); git(&d, &["pack-refs", "--all"]) } 38 | 39 => git(&w, &["checkout", "-q", "--ignore-other-worktrees", ["w1", "other", "main"][rnd(3) as usize]]),
                        28 => { let _ = std::fs::remove_dir_all(&w); } _ => {}
                    }
                }
                if rnd(3) > 0 { tokio::time::sleep(young + Duration::from_millis(15)).await }
                for _ in 0..2 + rnd(3) { for (b, at) in [("w1", wt.as_str()), ("w1", ""), ("other", "")] {
                    let (got, kept) = q.lane(&n, r, b, at).await; asked += 1; kept_n += kept as usize;
                    if kept || rnd(4) == 0 { let want = merge::lane(&NotIn::default(), r, b, at).await; *seen.entry(format!("{want:?}{}", if kept { " kept" } else { "" })).or_insert(0) += 1; assert_eq!(got, want, "seed {seed}, step {i}, lane {b} {at:?}, kept {kept}, work {did:?}") }
                } }
            }
        }
        eprintln!("{asked} answers, {kept_n} kept; compared with git's: {seen:?}"); assert!(kept_n * 10 > asked, "{kept_n} of {asked}");
    }
}
