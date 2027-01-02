//! A folder that does not answer, made here: whoever asks a silenced folder waits until it is let go, as on a drive that is gone.
use super::*;
use crate::files::git;
use std::{path::PathBuf, process::Command, sync::atomic::{AtomicBool, Ordering::SeqCst}};

/// `WAIT` for a silenced folder: well over what a busy computer adds to an answer that does not wait for it.
pub const WAIT: Duration = Duration::from_secs(8);
static SILENT: Mutex<Option<HashMap<String, Duration>>> = Mutex::new(None);
/// The folders a check was started for, one entry a check.
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());
fn set<T>(f: impl FnOnce(&mut HashMap<String, Duration>) -> T) -> T { f(SILENT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default)) }
pub fn silent(dir: &str) -> bool { most(dir).is_some() }
/// How long a silenced folder is waited for.
pub fn most(dir: &str) -> Option<Duration> { set(|s| s.get(dir).copied()) }
/// Where a folder is asked: held while it is silenced.
pub fn held(dir: &str) { if silent(dir) { ASKED.lock().unwrap().push(dir.into()); while silent(dir) { std::thread::sleep(Duration::from_millis(5)) } } }
/// `held` for a look at a file or folder in one of the silenced ones: `key` names them, a line each (present/offdisk.rs).
pub fn held_in(key: &str) { for l in key.lines() { let of = set(|s| s.keys().find(|d| l == d.as_str() || l.starts_with(&format!("{d}/")) || l.starts_with(&format!("{d}\\"))).cloned()); if let Some(d) = of { held(&d) } } }
pub struct Silence(String);
pub fn silence(dir: &str) -> Silence { silence_for(dir, WAIT) }
/// `silence`, given up after `most`: for a test that waits for that end, and measures nothing against `WAIT`.
pub fn silence_for(dir: &str, most: Duration) -> Silence { set(|s| s.insert(dir.into(), most)); Silence(dir.into()) }
impl Drop for Silence { fn drop(&mut self) { set(|s| s.remove(&self.0)); } }
pub fn asked(dir: &str) -> usize { ASKED.lock().unwrap().iter().filter(|d| *d == dir).count() }

fn sh(dir: &str, a: &[&str]) { let o = Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "core.autocrlf=false"]).args(a).current_dir(dir).output().unwrap(); assert!(o.status.success(), "{a:?} {}", String::from_utf8_lossy(&o.stderr)); }
fn repo(dir: &str) { std::fs::create_dir_all(dir).unwrap(); sh(dir, &["init", "-q", "-b", "main"]); std::fs::write(format!("{dir}/a.txt"), "one\n").unwrap(); sh(dir, &["add", "."]); sh(dir, &["commit", "-qm", "1"]); std::fs::write(format!("{dir}/a.txt"), "two\n").unwrap(); }

/// One worker for everything, so whatever holds it stops the other folder too. The other folder's whole work is done before the silent one is even given up.
#[tokio::test] async fn a_silent_folder_stops_no_other() {
    let t = crate::plat::tmp::dir("silent"); let (x, y) = (t.join("x").to_string_lossy().into_owned(), t.join("y").to_string_lossy().into_owned()); repo(&x); repo(&y);
    assert!(git::dirs_of(&x).await.unwrap().is_some()); // known, so its kept folders are what is asked next
    let quiet = silence(&x); let t0 = Instant::now();
    let mut waits = vec![];
    for i in 0..12 { let x = x.clone(); waits.push(tokio::spawn(async move { match i % 6 {
        0 => git::is_repo(&x).await.err(), 1 => git::dirs_of(&x).await.err(), 2 => git::refs(&x, "t").await.err(), 3 => crate::files::snapshot::top_of(&x).await.err(), 4 => git::repo_dirs(&x).await.err(),
        _ => { let c = x.clone(); apart(&x, move || async move { git::status(&c).await }).await.err() }
    } })); }
    // and one that is past the check when the drive goes: it holds its own thread, no lock and no worker
    let (x2, done) = (x.clone(), std::sync::Arc::new(AtomicBool::new(false))); let d2 = done.clone();
    let mid = tokio::spawn(blocking(move || { git::dirs_kept(&x2); d2.store(true, SeqCst); }));
    while asked(&x) < 2 { assert!(t0.elapsed() < WAIT, "asked {} times", asked(&x)); tokio::time::sleep(Duration::from_millis(5)).await }
    assert!(git::is_repo(&y).await.unwrap()); assert!(git::status(&y).await.contains(" M a.txt")); assert!(git::refs(&y, "t").await.unwrap().contains("branch\tmain\t"));
    git::checkpoint_capture(&y, "t", 0).await.unwrap(); std::fs::write(format!("{y}/a.txt"), "three\n").unwrap(); assert!(git::diff(&y, "t", "0", "-1").await.contains("+three"));
    assert_eq!(crate::files::filelist::list(&y, "").await.unwrap().0, ["a.txt"]);
    assert!(!waits.iter().any(|w| w.is_finished()) && t0.elapsed() < WAIT, "the other folder had its answers while this one was still waited for ({:?})", t0.elapsed());
    for w in waits { assert_eq!(w.await.unwrap(), Some(Silent(x.clone()))) }
    // from now on at once, and still one check
    let t1 = Instant::now(); for _ in 0..50 { assert_eq!(git::is_repo(&x).await, Err(Silent(x.clone()))) } assert!(t1.elapsed() < WAIT / 2, "{:?}", t1.elapsed());
    assert_eq!(asked(&x), 2, "one check, and the one that was past it"); assert!(!done.load(SeqCst));
    // the drive is back
    drop(quiet); mid.await.unwrap(); while ask(&x).await.is_err() { tokio::time::sleep(Duration::from_millis(5)).await }
    assert!(git::is_repo(&x).await.unwrap()); assert!(git::status(&x).await.contains(" M a.txt"));
}
#[tokio::test] async fn a_folder_that_is_missing_is_no_silent_one() {
    let t = crate::plat::tmp::dir("silent-none"); let none = t.join("none").to_string_lossy().into_owned();
    assert_eq!(ask(&none).await, Ok(false)); assert_eq!(git::is_repo(&none).await, Ok(false)); assert_eq!(git::dirs_of(&none).await, Ok(None)); assert_eq!(git::is_repo(&t.to_string_lossy()).await, Ok(false));
    // a silent one is never made a repository, and never walked
    let s = t.join("s").to_string_lossy().into_owned(); std::fs::create_dir(&s).unwrap(); std::fs::write(format!("{s}/f"), "x").unwrap(); let quiet = silence_for(&s, Duration::from_millis(1500));
    let (a, b) = tokio::join!(crate::files::snapshot::ensure_repo(&s, None, false), crate::files::filelist::list(&s, ""));
    for e in [a.err().unwrap(), b.err().unwrap()] { assert_eq!(e, Silent(s.clone()).to_string()) } assert!(!Path::new(&s).join(".git").exists()); drop(quiet);
}

/// git started in the root and sent to the folder with -C gives the same bytes as one started in the folder.
#[test] fn git_sent_to_a_folder_answers_as_one_started_in_it() {
    let t = crate::plat::tmp::dir("silent-c"); let base = t.to_string_lossy().into_owned(); let mut dirs: Vec<PathBuf> = vec![];
    for n in ["plain", "with a space", "-dash", "\u{e9} 'q'"] { let d = t.join(n); repo(&d.to_string_lossy()); std::fs::create_dir_all(d.join("sub/deep")).unwrap(); std::fs::write(d.join("sub/new \u{e9}.txt"), "n\n").unwrap(); dirs.push(d.join("sub")); dirs.push(d); }
    let plain = t.join("plain"); sh(&plain.to_string_lossy(), &["worktree", "add", "-q", &format!("{base}/linked wt"), "-b", "w"]); dirs.push(t.join("linked wt")); std::fs::write(t.join("linked wt/a.txt"), "w\n").unwrap();
    #[cfg(unix)] { std::os::unix::fs::symlink(&plain, t.join("link")).unwrap(); dirs.push(t.join("link")); dirs.push(t.join("link/sub")); }
    dirs.push(t.to_path_buf()); // in no repository
    std::fs::write(t.join("specs"), "sub\0").unwrap(); let specs = format!("--pathspec-from-file={base}/specs");
    let run = |d: &Path, a: &[&str], new: bool, env: &[(&str, &str)]| { let mut c = tokio::process::Command::new("git"); if new { git::git_in(&mut c, &d.to_string_lossy()); } else { c.current_dir(d); }
        c.args(a).envs(git::GIT_ENV).envs(env.iter().copied()).env("GIT_OPTIONAL_LOCKS", "0"); let o = c.as_std_mut().output().unwrap(); (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()) };
    let reads: &[&[&str]] = &[&["rev-parse", "--show-toplevel", "--show-cdup", "--show-prefix", "--git-dir", "--git-common-dir", "--absolute-git-dir"], &["rev-parse", "--path-format=absolute", "--git-common-dir", "--git-path", "index"], &["rev-parse", "--git-path", "index"],
        &["rev-parse", "--is-inside-work-tree"], &["-c", "core.quotepath=false", "status", "--porcelain=v1", "--branch", "-uall"], &["status", "--porcelain=v1", "-z", "--ignored=matching"], &["status"], &["diff"], &["diff", "--relative"], &["diff", "HEAD", "--", "."], &["diff", "--", "a.txt"],
        &["diff", "--no-index", "--", "a.txt", "sub/new \u{e9}.txt"], &["ls-files", "-z", "--cached", "--others", "--exclude-standard"], &["ls-files", "--full-name", "--stage", "-z", "--", ":/"], &["for-each-ref"], &["log", "-n", "4", "--format=%H", "--", "*.txt"],
        &["show", "HEAD:./a.txt"], &["show", "HEAD:a.txt"], &["worktree", "list", "--porcelain"], &["config", "--show-scope", "--show-origin", "--list", "--local"], &["-c", "alias.here=!pwd", "here"], &["add", "-n", &specs, "--pathspec-file-nul"], &["add", "-n", "-A", "."], &["no-such-command"]];
    let mut n = 0;
    for d in &dirs { for a in reads { let (old, new) = (run(d, a, false, &[]), run(d, a, true, &[])); assert_eq!(old, new, "{a:?} in {}", d.display()); n += 1; }
        // variables that name something from the folder on
        let rel: &[&[(&str, &str)]] = &[&[("GIT_INDEX_FILE", "own.index")], &[("GIT_DIR", ".git")], &[("GIT_DIR", ".git"), ("GIT_WORK_TREE", ".")], &[("GIT_CEILING_DIRECTORIES", &base)], &[("GIT_LITERAL_PATHSPECS", "1")]];
        for e in rel { for a in [&["status", "--porcelain=v1"][..], &["ls-files", "-s"], &["rev-parse", "--show-toplevel"]] { assert_eq!(run(d, a, false, e), run(d, a, true, e), "{a:?} {e:?} in {}", d.display()); n += 1; } }
    }
    // writes: a snapshot's own index, and a commit whose hook says where it runs
    let (a, b) = (t.join("w1"), t.join("w2")); for d in [&a, &b] { repo(&d.to_string_lossy()); std::fs::create_dir_all(d.join(".git/hooks")).unwrap(); let h = d.join(".git/hooks/pre-commit"); std::fs::write(&h, "#!/bin/sh\n[ -f a.txt ] && echo \"at $(git rev-parse --show-prefix)|$GIT_INDEX_FILE\" >&2\n").unwrap(); #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&h, std::fs::Permissions::from_mode(0o755)).unwrap(); } }
    let who = [("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@example.invalid"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@example.invalid"), ("GIT_AUTHOR_DATE", "1700000000 +0000"), ("GIT_COMMITTER_DATE", "1700000000 +0000")];
    for w in [&["add", "-A"][..], &["write-tree"], &["-c", "core.hooksPath=.git/hooks", "commit", "-m", "2"], &["diff-tree", "-p", "HEAD~1", "HEAD", "--", "a.txt"], &["ls-files", "-s"]] { let (o, k) = (run(&a, w, false, &who), run(&b, w, true, &who)); assert_eq!((&o.0, &o.2), (&k.0, &k.2), "{w:?}"); if w[0] != "-c" { assert_eq!(o.1, k.1, "{w:?}"); } n += 1; }
    let want_dirs = if cfg!(unix) { 12 } else { 10 };
    assert_eq!(dirs.len(), want_dirs, "folders");
    let want = want_dirs * (reads.len() + 5 * 3) + 5;
    eprintln!("{n} pairs alike in {} folders", dirs.len()); assert_eq!(n, want, "{n}");
}

/// What a folder's check costs where nothing is wrong: BP_REACH_ROUNDS=2000 with --nocapture says it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_healthy_folder_answers_as_before() {
    let t = crate::plat::tmp::dir("silent-cost"); let d = t.to_string_lossy().into_owned(); repo(&d); assert!(git::dirs_of(&d).await.unwrap().is_some());
    let rounds: usize = std::env::var("BP_REACH_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(300); let (mut a, mut b, mut c) = (vec![], vec![], vec![]);
    for _ in 0..rounds { let t = Instant::now(); assert!(Path::new(&d).is_dir() && git::dirs_kept(&d).is_some()); a.push(t.elapsed()); let t = Instant::now(); assert!(git::is_repo(&d).await.unwrap()); b.push(t.elapsed()); let t = Instant::now(); assert_eq!(apart(&d, || async { 1 }).await, Ok(1)); c.push(t.elapsed()); }
    for v in [&mut a, &mut b, &mut c] { v.sort(); } let m = |v: &Vec<Duration>| (v[v.len() / 2], v[v.len() * 95 / 100]);
    eprintln!("REACH a known folder, median and 95 %: asked in place {:?}, is_repo {:?}, a request's work set apart {:?}", m(&a), m(&b), m(&c));
}

/// Who can go on without the folder never waits for it: what was seen last at once, one look however many ask, and what it brings once it is back.
#[tokio::test] async fn what_is_known_of_a_folder_is_there_while_it_is_silent() {
    use std::sync::{atomic::AtomicUsize, Arc}; let t = crate::plat::tmp::dir("silent-known"); let d = t.join("p").to_string_lossy().into_owned(); let looks = Arc::new(AtomicUsize::new(0));
    let look = |v: u32| { let l = looks.clone(); move || { l.fetch_add(1, SeqCst); v } };
    let quiet = silence(&d); let t0 = Instant::now(); assert_eq!(known("t-known", &d, SOON, look(1)).await, None, "never seen"); assert!(t0.elapsed() >= SOON && t0.elapsed() < WAIT, "{:?}", t0.elapsed());
    let t0 = Instant::now(); for _ in 0..200 { assert_eq!(known("t-known", &d, SOON, look(9)).await, None) } assert!(t0.elapsed() < WAIT / 2, "{:?}", t0.elapsed()); assert_eq!(looks.load(SeqCst), 0);
    drop(quiet); let t0 = Instant::now(); while looks.load(SeqCst) == 0 { assert!(t0.elapsed() < Duration::from_secs(20)); tokio::time::sleep(Duration::from_millis(5)).await }
    // there: looked at anew each time
    let long = Duration::from_secs(20); assert_eq!(known("t-known", &d, long, look(2)).await, Some(2)); assert_eq!(known("t-known", &d, long, look(3)).await, Some(3));
    let quiet = silence(&d); assert_eq!(known("t-known", &d, SOON, look(4)).await, Some(3)); assert_eq!(known("t-known", &d, SOON, look(5)).await, Some(3)); drop(quiet);
    // a look that panics is over too
    let _ = known("t-known-bad", &d, long, || -> u32 { panic!("a test's") }).await; assert_eq!(known("t-known-bad", &d, long, || 7u32).await, Some(7));
}

/// A runtime that ends while work in a folder waits for something of that runtime ends all the same (it waited for tokio's own threads, for ever). And a panic
/// in the work is the caller's, as it was.
#[test] fn a_runtime_ends_while_work_in_a_folder_is_under_way() {
    let t = crate::plat::tmp::dir("reach-ends"); let d = t.to_string_lossy().into_owned(); let (tx, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let bad = d.clone(); let r = tokio::spawn(async move { apart(&bad, || async { panic!("a test's") }).await.map(|()| ()) }).await; assert!(r.unwrap_err().is_panic());
            let (began, begun) = tokio::sync::oneshot::channel(); tokio::spawn(async move { apart(&d, move || async move { let _ = began.send(()); std::future::pending::<()>().await }).await });
            begun.await.unwrap();
        });
        drop(rt); let _ = tx.send(());
    });
    assert!(ended.recv_timeout(Duration::from_secs(20)).is_ok(), "the runtime waits for the folder's work");
}

/// Whoever sees a request wait is told so when it is a folder that does not answer, once, and that it is over, also when it ends in a refusal. Not for
/// what else a request waits for, nor in a folder that is known to be silent: that one is refused at once.
#[tokio::test] async fn a_request_that_waits_for_a_silent_folder_says_so_until_it_is_over() {
    let t = crate::plat::tmp::dir("silent-told"); let d = t.to_string_lossy().into_owned();
    let said = Arc::new(Mutex::new(Vec::<bool>::new())); let tell = || { let s = said.clone(); move |on| s.lock().unwrap().push(on) }; let had = || std::mem::take(&mut *said.lock().unwrap());
    assert_eq!(telling(tell(), async { let there = ask(&d).await; tokio::time::sleep(TOLD + Duration::from_millis(200)).await; there }).await, Ok(true)); assert!(had().is_empty(), "a slow push is no silent folder");
    let quiet = silence(&d); let t0 = Instant::now();
    // two looks of one request at once: one word
    let (a, b) = telling(tell(), async { tokio::join!(ask(&d), async { let r = ask(&d).await; assert_eq!(*said.lock().unwrap().first().unwrap(), true); r }) }).await;
    assert_eq!((a, b), (Err(Silent(d.clone())), Err(Silent(d.clone())))); assert!(t0.elapsed() >= WAIT); assert_eq!(had(), [true, false]);
    assert!(telling(tell(), ask(&d)).await.is_err()); assert!(had().is_empty(), "refused at once: nobody waits");
    // the drive comes back while one waits: the word ends there, and the work that follows is not blamed on the folder
    drop(quiet); while ask(&d).await.is_err() { tokio::time::sleep(Duration::from_millis(5)).await }
    let quiet = silence(&d); let after = Arc::new(Mutex::new(None)); let (s, a) = (said.clone(), after.clone());
    let f = telling(tell(), async { let r = ask(&d).await; *a.lock().unwrap() = Some(s.lock().unwrap().clone()); r });
    let (r, _) = tokio::join!(f, async { while said.lock().unwrap().is_empty() { tokio::time::sleep(Duration::from_millis(5)).await } drop(quiet); });
    assert_eq!(r, Ok(true)); assert_eq!(after.lock().unwrap().take().unwrap(), [true, false]);
    // one that nobody waits for any more takes its word back
    let quiet = silence(&d); had(); assert!(tokio::time::timeout(Duration::from_millis(900), telling(tell(), ask(&d))).await.is_err()); assert_eq!(had(), [true, false]); drop(quiet);
}
