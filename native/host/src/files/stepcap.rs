//! Git.step.capture in the hub (#2310), for a folder inside a git repository: what scripts/step.sh does there, with git started directly
//! and only where a git is needed. Through sh a step was bp-sh, sh and some 75 more processes (18 of them git), 1.2 s after every tool call
//! on a Windows machine with Defender on; here it is three reads at once, then `add`, `write-tree` and, when the files changed, the commit,
//! its ref and its file list. In a repository without a design file even those reads are not started again until its index changes (`bare`). A folder outside git (its steps in `.backplane/history.git`, the trust registry) is still the script's: `capture`
//! answers None for it.
//!
//! The answer is the script's, line for line: the step's commit, the one before (or nothing), the git dir and the top, then
//! `git diff-tree -r -z --no-commit-id --name-status --root`; "" when nothing changed or there is nothing to step.
use super::{exclusive, git::{self, Ran}};
use crate::agents::proc::file_work;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The KiCad pattern and Altium's (any case), as step.sh names them.
const SPEC: &str = "*.kicad_[ps][cr][boh]";
const ALTIUM: [(&str, &str); 3] = [(":(icase)*.pcbdoc", ".pcbdoc"), (":(icase)*.schdoc", ".schdoc"), (":(icase)*.prjpcb", ".prjpcb")];
/// Left out of every step: KiCad's autosaves and backups, Altium's own History/ backups (a KiCad file in a folder of that name stays).
const EXCLUDE: [&str; 8] = [":(exclude)*_autosave-*", ":(exclude)*-backups/*", ":(exclude,icase)History/*.schdoc", ":(exclude,icase)*/History/*.schdoc",
    ":(exclude,icase)History/*.pcbdoc", ":(exclude,icase)*/History/*.pcbdoc", ":(exclude,icase)History/*.prjpcb", ":(exclude,icase)*/History/*.prjpcb"];
const BACKPLANE: [(&str, &str); 4] = [("GIT_AUTHOR_NAME", "Backplane"), ("GIT_AUTHOR_EMAIL", "backplane@localhost"), ("GIT_COMMITTER_NAME", "Backplane"), ("GIT_COMMITTER_EMAIL", "backplane@localhost")];

/// `name` (a file name, no folder) is one SPEC matches: `.kicad_` then [ps][cr][boh].
fn kicad(path: &str) -> bool {
    let Some(i) = path.rfind(".kicad_") else { return false };
    let e = path[i + 7..].as_bytes();
    e.len() == 3 && b"ps".contains(&e[0]) && b"cr".contains(&e[1]) && b"boh".contains(&e[2])
}
/// Which patterns the listed paths match (step.sh: a pattern that matches nothing makes `git add` refuse): SPEC, then each of Altium's.
pub fn specs_of<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<&'static str> {
    let mut hit = [false; 4];
    for p in paths {
        let low = p.to_ascii_lowercase();
        let mut any = false;
        for (i, (_, ext)) in ALTIUM.iter().enumerate() { if low.ends_with(ext) { hit[i + 1] = true; any = true } }
        // git listed it, so some pattern matched: when it is no Altium file, the KiCad one did (whatever case git compared in)
        if kicad(p) || !any { hit[0] = true }
    }
    std::iter::once(SPEC).chain(ALTIUM.iter().map(|x| x.0)).zip(hit).filter_map(|(s, h)| h.then_some(s)).collect()
}

/// step.sh's `find`: a design file within four folders of `dir`, hidden folders (but `.` itself), node_modules and photo/music libraries
/// not looked in. Only asked when the thread has no steps and git tracks no design file.
pub fn design_file_near(dir: &Path) -> bool {
    fn pruned(name: &str) -> bool {
        let l = name.to_ascii_lowercase();
        name.starts_with('.') || name == "node_modules" || [".photoslibrary", ".photolibrary", ".migratedphotolibrary", ".tvlibrary", ".musiclibrary"].iter().any(|x| l.ends_with(x))
            || l.starts_with("photo booth library") || l == "addressbook"
    }
    fn design(name: &str) -> bool {
        let l = name.to_ascii_lowercase();
        name.ends_with(".kicad_pcb") || name.ends_with(".kicad_sch") || name.ends_with(".kicad_pro") || [".pcbdoc", ".schdoc", ".prjpcb"].iter().any(|x| l.ends_with(x))
    }
    fn walk(d: &Path, depth: usize) -> bool {
        let Ok(rd) = std::fs::read_dir(d) else { return false };
        let mut subs = vec![];
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() { if !pruned(&name) { subs.push(e.path()) } } else if design(&name) { return true }
        }
        depth < 4 && subs.iter().any(|s| walk(s, depth + 1))
    }
    walk(dir, 1)
}

/// What a step's private index held when this hub last added the tracked design files to it: their list, and the index's own size and
/// time after. The same list and an index nobody else wrote since: they are in it already, and `add -f` is not started again.
static FORCED: std::sync::Mutex<Option<HashMap<String, (u64, Stamp)>>> = std::sync::Mutex::new(None);
type Stamp = (u64, Option<std::time::SystemTime>);
fn stamp(p: &str) -> Option<Stamp> { let m = std::fs::metadata(p).ok()?; Some((m.len(), m.modified().ok())) }
fn list_hash(v: &[String]) -> u64 { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); v.hash(&mut h); h.finish() }

/// A file as it was when looked at: its length, times, number on the disk and last bytes (an index ends in the sum of its content).
#[derive(Clone, PartialEq)]
struct Seen { len: u64, at: std::time::SystemTime, id: [i128; 3], tail: Vec<u8> }
/// `p` now; `Some(None)`: there is none. None is doubt: it cannot be read, or was written under `QUIET` ago (or ahead of the clock), when a
/// second write could leave the same time.
fn seen(p: &Path) -> Option<Option<Seen>> {
    use std::io::{ErrorKind, Read, Seek, SeekFrom};
    const QUIET: std::time::Duration = std::time::Duration::from_secs(3); // (longer than the coarsest file time, FAT's two seconds)
    let mut f = match std::fs::File::open(p) { Ok(f) => f, Err(e) if e.kind() == ErrorKind::NotFound => return Some(None), Err(_) => return None };
    let m = f.metadata().ok()?; let at = m.modified().ok()?;
    if at.elapsed().ok()? < QUIET { return None }
    #[cfg(unix)] let id = { use std::os::unix::fs::MetadataExt; [m.ino() as i128, m.ctime() as i128, m.ctime_nsec() as i128] };
    #[cfg(not(unix))] let id = [m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i128), 0, 0];
    let mut tail = vec![]; f.seek(SeekFrom::Start(m.len().saturating_sub(32))).ok()?; f.take(32).read_to_end(&mut tail).ok()?;
    Some(Some(Seen { len: m.len(), at, id, tail }))
}
/// What says that git tracks no design file and the thread has no step, read without git: the index, and `packed-refs` (the ref has no file of its
/// own). Whoever writes them, a second hub too, they are other files then. None is doubt, and git is asked: no index, one being written, a
/// step ref, refs kept another way (reftable), an index named in the hub's own environment.
#[derive(Clone, PartialEq)]
struct Bare { index: Seen, packed: Option<Seen> }
fn bare(git_dir: &str, common: &str, reference: &str) -> Option<Bare> {
    if git::git_env_set() || std::env::var_os("GIT_INDEX_FILE").is_some() { return None }
    let none = |p: String| matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    if !(none(format!("{git_dir}/index.lock")) && none(format!("{common}/reftable")) && none(format!("{common}/{reference}"))) { return None }
    Some(Bare { index: seen(Path::new(&format!("{git_dir}/index")))??, packed: seen(Path::new(&format!("{common}/packed-refs")))? })
}
/// The threads' folders where git said both, by private index and folder. While `bare` is the same, only `design_file_near` is asked: the three
/// git starts after every tool call in a repository of code alone told nothing new.
static BARE: std::sync::Mutex<Option<HashMap<(String, String), Bare>>> = std::sync::Mutex::new(None);
const BARE_MAX: usize = 1024;

/// One step at a time for each private index in this hub; step.sh's lock beside it keeps out a script running there too.
fn local_lock(idx: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    static L: std::sync::Mutex<Option<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>> = std::sync::Mutex::new(None);
    let mut g = L.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(Default::default).entry(idx.to_string()).or_default().clone()
}
/// The turn of a thread's steps in this hub, taken here or by the script (`git::step_capture`).
pub fn turn(name: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> { local_lock(&format!("thread {name}")) }
/// step.sh's lock file (`<git dir>/backplane-<name>.steps.lock`), removed when dropped. Taken over when its owner is gone, never while it
/// runs, however slow; ten minutes count where that cannot be told (`exclusive::dead`). Given up after a minute, as the script does, and at once
/// where none can be made (the step is then left out). Its file work runs on the blocking pool: a busy disk takes seconds for a new file, and a hub worker would wait them out.
struct StepLock(PathBuf);
impl StepLock {
    /// Let go, and the file is gone when this returns: the thread's next step would find it, and wait a turn of `step_lock`'s for nothing.
    async fn free(self) { let _ = file_work(move || drop(self)).await; }
}
/// (`free` was not reached: the step was given up on, or the hub is stopping)
impl Drop for StepLock { fn drop(&mut self) { exclusive::release(&self.0) } }
/// `stale`: a file a killed git left, removed with the lock held.
async fn step_lock(p: PathBuf, stale: PathBuf) -> Option<StepLock> {
    enum Look { Mine(StepLock), Cleared, Held, Never }
    for _ in 0..600 {
        let (p, stale) = (p.clone(), stale.clone());
        // (the lock is made inside the job: nobody left to take it, and it is let go there)
        let look = file_work(move || {
            match exclusive::try_take(&p) { Ok(true) => { let l = StepLock(p); let _ = std::fs::remove_file(&stale); return Look::Mine(l) } Ok(false) => {} Err(_) => return Look::Never }
            if exclusive::clear(&p, || exclusive::dead(&p, std::time::Duration::from_secs(600)), || {}) { Look::Cleared } else { Look::Held }
        }).await.ok()?;
        match look { Look::Mine(l) => return Some(l), Look::Cleared => {} Look::Never => return None, Look::Held => tokio::time::sleep(std::time::Duration::from_millis(100)).await }
    }
    None
}

fn ok(r: &Ran) -> Option<String> { (r.code == 0).then(|| r.out.trim().to_string()) }

/// The step, or None when the script must take it (no git repository here, or git's environment points elsewhere).
pub async fn capture(cwd: &str, name: &str) -> Option<String> {
    // a copy writes nothing in a real repository (step.sh through `sh` was refused there): no lock, no index, no ref
    if crate::copy::on() { return Some(String::new()) }
    // (a folder that does not answer has no step, and is not the script's to ask either)
    let d = match git::dirs_of(cwd).await { Ok(d) => d?, Err(_) => return Some(String::new()) };
    // step.sh's top: as opened when that is the same folder (dirs_of), and its git dir spelled through that top too
    let gd = match d.common.strip_suffix("/.git") { Some(real) if d.common.starts_with(real) && !d.top.is_empty() && real != d.top && same_dir(real, &d.top) => format!("{}/.git", d.top), _ => d.common.clone() };
    let pd = d.git_dir.clone();
    let reference = format!("refs/backplane/checkpoints/{name}/steps");
    let idx = format!("{pd}/backplane-{name}.steps.index");
    // the state is read before git is asked: written meanwhile, it is another one at the next call
    let key = (idx.clone(), cwd.to_string());
    let was = BARE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key).cloned());
    let (own, common, at, dir) = (pd.clone(), d.common.clone(), reference.clone(), PathBuf::from(cwd));
    let (now, nothing) = tokio::task::spawn_blocking(move || { let now = bare(&own, &common, &at); let same = now.is_some() && now == was; (now, same && !design_file_near(&dir)) }).await.unwrap_or((None, false));
    if nothing { return Some(String::new()) }
    let mut pathspecs: Vec<&str> = vec![SPEC]; pathspecs.extend(ALTIUM.iter().map(|x| x.0));
    let mut ls: Vec<&str> = vec!["ls-files", "-z", "-t", "--cached", "--others", "--exclude-standard", "--"]; ls.extend(&pathspecs);
    // three reads at once: the repository's own filters (blanked for `add`), the step ref with its tree, and the design files
    let fer = ["for-each-ref", "--format=%(objectname) %(tree)", reference.as_str()];
    let (safe, tip, listed) = tokio::join!(
        git::safe_env(cwd),
        git::proc_ro("git", &fer, cwd, &[]),
        git::run_stdout_bytes_ro(cwd, &ls),
    );
    let mut tip = tip; if tip.out.trim().is_empty() || tip.code != 0 { if super::mend::one(cwd, &reference).await { tip = git::proc_ro("git", &fer, cwd, &[]).await } } // broken by a crash
    let (prev, prev_tree) = match ok(&tip) { Some(t) => { let mut w = t.split_whitespace(); (w.next().unwrap_or("").to_string(), w.next().unwrap_or("").to_string()) } None => return None };
    let listed = listed.ok()?;
    let (mut cached, mut others, mut seen): (Vec<String>, Vec<String>, HashSet<String>) = (vec![], vec![], HashSet::new());
    for e in listed.split(|b| *b == 0).filter(|e| e.len() > 2) {
        let (tag, path) = (e[0], String::from_utf8_lossy(&e[2..]).into_owned());
        if tag == b'?' { others.push(path) } else if seen.insert(path.clone()) { cached.push(path) } // an unmerged file is listed once a stage
    }
    // nothing to step: no steps yet, no design file git tracks and none on disk near (step.sh's gate)
    if prev.is_empty() && cached.is_empty() {
        if let Some(now) = now { let mut g = BARE.lock().unwrap_or_else(|e| e.into_inner()); let m = g.get_or_insert_with(Default::default); if m.len() >= BARE_MAX { m.clear() } m.insert(key, now); }
        let dir = PathBuf::from(cwd); if !tokio::task::spawn_blocking(move || design_file_near(&dir)).await.unwrap_or(false) { return Some(String::new()) }
    }
    let specs = specs_of(cached.iter().chain(others.iter()).map(String::as_str));
    if specs.is_empty() { return Some(String::new()) }
    let held = local_lock(&idx); let _held = held.lock().await;
    let Some(lock) = step_lock(PathBuf::from(format!("{pd}/backplane-{name}.steps.lock")), PathBuf::from(format!("{idx}.lock"))).await else { return Some(String::new()) };
    let step = step_held(cwd, &d.top, gd, reference, idx, safe, specs, cached, prev, prev_tree).await;
    lock.free().await;
    step
}
/// `capture` with the thread's lock held: what is on disk goes into the private index, and becomes a commit when it differs from the last step.
#[allow(clippy::too_many_arguments)]
async fn step_held(cwd: &str, top: &str, gd: String, reference: String, idx: String, safe: Vec<(String, String)>, specs: Vec<&'static str>, cached: Vec<String>, prev: String, prev_tree: String) -> Option<String> {
    let env: Vec<(&str, &str)> = safe.iter().map(|(k, v)| (k.as_str(), v.as_str())).chain([("GIT_INDEX_FILE", idx.as_str())]).collect();
    // the tracked design files, ignored or not, into the step's index (`git ls-files | xargs git add -f`); not again while it holds them
    // a tracked file missing from the disk is out of the index after `add -A`, and must be forced in again once it is back: while one is
    // missing nothing is kept (the next step runs `add -f` again)
    // (only the ones on disk: one missing made the script's whole `add -f` refuse)
    let there: Vec<String> = { let (base, list) = (PathBuf::from(cwd), cached.clone()); tokio::task::spawn_blocking(move || list.into_iter().filter(|p| base.join(p).exists()).collect()).await.unwrap_or_default() };
    let all_there = there.len() == cached.len();
    let h = if all_there { list_hash(&cached) } else { 0 };
    let same = all_there && FORCED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&idx).copied()).is_some_and(|(lh, st)| lh == h && stamp(&idx) == Some(st));
    let mut forced = true;
    if !there.is_empty() && !same {
        let mut stdin = Vec::new(); for p in &there { stdin.extend_from_slice(p.as_bytes()); stdin.push(0) }
        forced = git::proc_in("git", &["--literal-pathspecs", "add", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"], cwd, &env, &stdin).await.code == 0;
    }
    let mut add: Vec<&str> = vec!["add", "-A", "--"]; add.extend(&specs); add.extend(EXCLUDE);
    let _ = git::proc("git", &add, cwd, &env).await;
    // an index a crash emptied, or one that names a file it lost, is refused for good: it goes, and the script makes it again
    let Some(tree) = ok(&git::proc("git", &["write-tree"], cwd, &env).await) else { let _ = std::fs::remove_file(&idx); return None };
    let tree = git::id_line(&tree); // the id without the warning git may print below it
    // kept only when every tracked file went in: one that could not be read is forced again next time
    if !forced { FORCED.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|m| m.remove(&idx)); }
    else if let Some(st) = stamp(&idx) { FORCED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(idx.clone(), (h, st)); }
    if if prev.is_empty() { tree == empty_tree(&tree) } else { tree == prev_tree } { return Some(String::new()) }
    let mut ct: Vec<&str> = vec!["commit-tree", "--no-gpg-sign", "-m", "backplane step"]; if !prev.is_empty() { ct.extend(["-p", prev.as_str()]) } ct.push(&tree);
    let c = ok(&git::proc("git", &ct, cwd, &BACKPLANE).await)?;
    let zero = "0".repeat(c.len());
    ok(&git::proc("git", &["update-ref", &reference, &c, if prev.is_empty() { &zero } else { &prev }], cwd, &[]).await)?;
    let mut dt: Vec<&str> = vec!["diff-tree", "-r", "-z", "--no-commit-id", "--name-status", "--root"]; if !prev.is_empty() { dt.push(&prev) } dt.push(&c);
    let files = git::run_stdout_bytes_ro(cwd, &dt).await.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    Some(format!("{c}\n{prev}\n{gd}\n{top}\n{files}"))
}
/// The empty tree of the hash `like` is spelled in (`git hash-object -t tree /dev/null`).
fn empty_tree(like: &str) -> &'static str { if like.len() == 64 { "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321" } else { "4b825dc642cb6eb9a060e54bf8d69288fbee4904" } }
fn same_dir(a: &str, b: &str) -> bool { matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y) }

#[cfg(test)]
mod tests {
    use super::*;
    /// A lock a killed run left, its number another process's by now, or none written: in both forms, here and in the script.
    #[cfg(unix)] #[tokio::test] async fn a_lock_left_behind_does_not_stop_the_steps() {
        const STEP: &str = include_str!("scripts/step.sh");
        let (_d, top) = crate::files::snapshot::tests::a_repo_git_warns_in("left-lock", &["b.kicad_pcb"]).await;
        let lock = PathBuf::from(format!("{top}/.git/backplane-th.steps.lock")); let mut n = 0;
        for script in [false, true] { for folder in [false, true] { for pid in [std::process::id().to_string(), format!("{} 1\n", std::process::id()), String::new()] {
            if folder { std::fs::create_dir(&lock).unwrap(); std::fs::write(lock.join("pid"), &pid).unwrap(); } else { std::fs::write(&lock, &pid).unwrap(); }
            std::fs::File::open(&lock).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(700)).unwrap();
            n += 1; std::fs::write(format!("{top}/b.kicad_pcb"), format!("{n}")).unwrap();
            let out = if script { String::from_utf8(std::process::Command::new("sh").args(["-c", STEP, "sh", &top, "th", ""]).output().unwrap().stdout).unwrap() } else { capture(&top, "th").await.unwrap() };
            assert!(out.contains("b.kicad_pcb"), "script {script}, folder {folder}, pid {pid:?}: {out}"); assert!(!lock.exists());
        } } }
    }
    /// A read-only project (or a full disk): each step waited a minute for a lock that can never be made, and the next turn with it.
    #[cfg(unix)] #[tokio::test] async fn a_project_that_cannot_be_written_to_holds_no_step_up() {
        use std::os::unix::fs::PermissionsExt; const STEP: &str = include_str!("scripts/step.sh");
        let (_d, top) = crate::files::snapshot::tests::a_repo_git_warns_in("read-only", &["b.kicad_pcb"]).await; let mode = |m| std::fs::set_permissions(format!("{top}/.git"), std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555); if std::fs::write(format!("{top}/.git/x"), "").is_ok() { return } // (root)
        let began = std::time::Instant::now(); let here = capture(&top, "th").await; let t = top.clone();
        let there = tokio::task::spawn_blocking(move || std::process::Command::new("sh").args(["-c", STEP, "sh", &t, "th", ""]).output().unwrap()).await.unwrap(); let took = began.elapsed(); mode(0o755);
        assert_eq!((here.as_deref(), there.stdout.len()), (Some(""), 0)); assert!(took.as_secs() < 30, "{took:?}");
    }
    /// The whole test runs on this one thread: a lock it made or removed itself is one a hub worker waited for.
    #[cfg(unix)] #[tokio::test] async fn steps_take_and_leave_their_lock_off_the_runtimes_workers() {
        let (_d, top) = crate::files::snapshot::tests::a_repo_git_warns_in("pool-lock", &["b.kicad_pcb"]).await;
        let lock = PathBuf::from(format!("{top}/.git/backplane-th.steps.lock"));
        for n in 1..=5 {
            std::fs::write(format!("{top}/b.kicad_pcb"), format!("{n}")).unwrap(); let out = capture(&top, "th").await.unwrap();
            assert!(out.contains("b.kicad_pcb"), "{n}: {out}"); assert!(!lock.exists(), "{n}: the next step would find it");
        }
        let (took, left, here) = crate::agents::proc::tests::touched(&lock);
        assert_eq!((took, left), (5, 5), "one try a step: none waited for the lock of the one before");
        assert_eq!(here, 0, "{here} of {} held a hub worker", took + left);
    }
    /// However a step ends early, its lock goes, also when the pool has no thread to spare.
    #[test] fn a_step_given_up_on_leaves_no_lock() {
        let d = crate::plat::tmp::dir("step-drop"); let at = |n: &str| (d.join(format!("{n}.lock")), d.join(format!("{n}.index.lock")));
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).max_blocking_threads(1).enable_all().build().unwrap();
        let taken = || { let (go, held) = std::sync::mpsc::channel::<()>(); let (up, busy) = std::sync::mpsc::channel::<()>(); rt.spawn_blocking(move || { up.send(()).unwrap(); let _ = held.recv(); }); busy.recv().unwrap(); go };
        let take = |n: &str| { let (p, stale) = at(n); std::fs::write(&stale, "").unwrap(); let l = rt.block_on(step_lock(p.clone(), stale.clone())).unwrap(); assert!(p.exists() && !stale.exists()); (l, p) };
        let ((a, pa), (c, pc)) = (take("held"), take("stopping"));
        let go = taken(); drop(a); assert!(!pa.exists(), "given up on with the lock held");
        // given up on while the job that makes the lock is still in line
        let (pb, stale) = at("asked"); let mut f = Box::pin(step_lock(pb.clone(), stale));
        rt.block_on(std::future::poll_fn(|cx| { assert!(std::future::Future::poll(f.as_mut(), cx).is_pending()); std::task::Poll::Ready(()) })); drop(f); go.send(()).unwrap();
        rt.block_on(rt.spawn_blocking(|| {})).unwrap(); // (one thread: the job before this one is over)
        assert_eq!(crate::agents::proc::tests::touched(&pb).0, 1, "it was made after all"); assert!(!pb.exists());
        // the hub stops while the lock is on its way out
        let go = taken(); rt.spawn(c.free()); std::thread::sleep(std::time::Duration::from_millis(50));
        let end = std::thread::spawn(move || drop(rt)); std::thread::sleep(std::time::Duration::from_millis(50)); go.send(()).unwrap(); end.join().unwrap(); assert!(!pc.exists());
    }
    /// None hands the step to the script, a second way of the same work.
    #[cfg(unix)] #[tokio::test] async fn a_warning_does_not_hand_a_step_to_the_script() {
        let (_d, top) = crate::files::snapshot::tests::a_repo_git_warns_in("warn-step", &["b.kicad_pcb"]).await;
        let out = capture(&top, "th").await.expect("taken here"); assert_eq!(out.lines().next().map(str::len), Some(40), "{out}"); assert!(out.contains("b.kicad_pcb"), "{out}");
        assert_eq!(capture(&top, "th").await.as_deref(), Some(""), "nothing changed: no second step");
    }
    /// A repository with code alone, its index last written a minute ago; and git beside the hub, which `starts` does not count.
    async fn code_only(name: &str) -> crate::plat::tmp::TempStr {
        let d = crate::plat::tmp::dir_str(&format!("step-{name}")); std::fs::create_dir_all(format!("{d}/src")).unwrap(); std::fs::write(format!("{d}/src/main.c"), "int main(){}").unwrap();
        for a in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["add", "-A"], &["commit", "-qm", "1"]] { by_hand(&d, a); }
        let _ = git::dirs_of(&d).await; d
    }
    fn by_hand(d: &str, a: &[&str]) -> String { let o = std::process::Command::new("git").args(a).current_dir(d).output().unwrap(); assert!(o.status.success(), "{a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).trim().to_string() }
    /// Every git the hub started in `d`, those read as bytes too.
    fn starts(d: &str) -> usize { git::STARTED.lock().unwrap().iter().filter(|x| x.0 == d && x.1.starts_with("git")).count() }
    fn age(p: &str) { std::fs::OpenOptions::new().write(true).open(p).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60)).unwrap() }
    #[tokio::test] async fn thirty_tool_calls_in_a_repository_without_design_files_look_with_git_once() {
        let d = code_only("thirty").await; age(&format!("{d}/.git/index")); let n = starts(&d);
        for _ in 0..30 { assert_eq!(capture(&d, "th").await.as_deref(), Some("")); }
        assert_eq!(starts(&d) - n, 3, "the first call's three reads");
        // an index written this moment, or one being written, is looked at with git each time
        std::fs::write(format!("{d}/new.c"), "").unwrap(); by_hand(&d, &["add", "new.c"]); let n = starts(&d);
        for _ in 0..2 { assert_eq!(capture(&d, "th").await.as_deref(), Some("")); } assert_eq!(starts(&d) - n, 6);
        age(&format!("{d}/.git/index")); capture(&d, "th").await; std::fs::write(format!("{d}/.git/index.lock"), "").unwrap(); let n = starts(&d);
        assert_eq!(capture(&d, "th").await.as_deref(), Some("")); assert_eq!(starts(&d) - n, 3);
    }
    /// Whichever way it comes, the next call has it. Deeper than `design_file_near` looks, only git knows of it.
    #[tokio::test] async fn a_design_file_that_appears_is_stepped_at_the_next_call() {
        const DEEP: &str = "a/b/c/d/e/deep.kicad_pcb";
        let put = |d: &str, f: &str| { let p = PathBuf::from(d).join(f); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, "(kicad_pcb)").unwrap() };
        let mut looked = vec![];
        for way in ["untracked", "add", "add, not on disk", "checkout", "merge", "worktree", "another hub's step", "another hub's step, packed"] {
            let d = code_only("appears").await;
            by_hand(&d, &["checkout", "-qb", "hw"]); put(&d, DEEP); by_hand(&d, &["add", "-A"]); by_hand(&d, &["commit", "-qm", "board"]); by_hand(&d, &["checkout", "-q", "main"]);
            let wt = format!("{d}/.wt"); if way == "worktree" { by_hand(&d, &["worktree", "add", "-q", "-b", "side", &wt]); let _ = git::dirs_of(&wt).await; }
            let (at, index) = if way == "worktree" { (wt.as_str(), by_hand(&wt, &["rev-parse", "--path-format=absolute", "--git-path", "index"])) } else { (&*d, format!("{d}/.git/index")) };
            if way.starts_with("another") { put(&d, DEEP) } // too deep to begin a thread's steps, not to go on with them
            age(&index); for _ in 0..2 { assert_eq!(capture(at, "th").await.as_deref(), Some(""), "{way}: nothing yet"); }
            let n = starts(at); assert_eq!(capture(at, "th").await.as_deref(), Some("")); looked.push(starts(at) - n);
            let file = match way {
                "untracked" => { put(at, "b.kicad_pcb"); "b.kicad_pcb" }
                "add" => { put(at, DEEP); by_hand(at, &["add", DEEP]); DEEP }
                "add, not on disk" => { by_hand(at, &["update-index", "--add", "--cacheinfo", &format!("100644,{},{DEEP}", by_hand(at, &["rev-parse", "HEAD:src/main.c"]))]); "" }
                "checkout" => { by_hand(at, &["checkout", "-q", "hw"]); DEEP }
                "merge" | "worktree" => { by_hand(at, &["merge", "-q", "--no-edit", "hw"]); DEEP }
                _ => { by_hand(at, &["update-ref", "refs/backplane/checkpoints/th/steps", "HEAD"]); if way.ends_with("packed") { by_hand(at, &["pack-refs", "--all"]); assert!(!Path::new(&format!("{d}/.git/refs/backplane/checkpoints/th/steps")).exists()); } DEEP }
            };
            let n = starts(at); let out = capture(at, "th").await.unwrap();
            assert!(if file.is_empty() { starts(at) - n >= 3 } else { out.contains(file) }, "{way}: {out:?}");
        }
        assert_eq!(looked, [0; 8], "each was known to have nothing just before, or this proves nothing");
    }
    #[test] fn the_patterns_a_step_adds_are_the_ones_that_match() {
        assert_eq!(specs_of(["b.kicad_pcb", "s.kicad_sch", "p.kicad_pro"].into_iter()), vec![SPEC]);
        assert_eq!(specs_of(["hw/Board.PcbDoc", "x.KICAD_PCB"].into_iter()), vec![SPEC, ":(icase)*.pcbdoc"], "an upper-case KiCad name git listed is still KiCad's");
        assert_eq!(specs_of(["a.SchDoc", "b.PRJPCB"].into_iter()), vec![":(icase)*.schdoc", ":(icase)*.prjpcb"]);
        assert!(specs_of(std::iter::empty()).is_empty());
        assert!(kicad("a/b.kicad_sch") && kicad("x.kicad_pro") && kicad("x.kicad_prl") == false && !kicad("x.kicad_pcb.bak"));
    }
}
