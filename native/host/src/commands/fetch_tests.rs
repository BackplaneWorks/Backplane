//! A new thread and the `git fetch` before its worktree (commands/fetch.rs), against a local origin that answers late, never, or refuses the
//! login. The checks are on order and counts: what the thread started from, whether the fetch was still running then, how many fetches reached origin.
use super::*;
use std::{io::{Read, Write}, net::{TcpListener, TcpStream}, os::fd::OwnedFd, path::Path, process::{Command, Stdio}, sync::{atomic::{AtomicUsize, Ordering::SeqCst}, Mutex}, time::{Duration, Instant}};

#[derive(Clone, Copy)]
enum Answer { Never, After(u64), Refused }
/// `asked`: connections taken; `open`: those neither side has ended yet.
struct Origin { port: u16, asked: Arc<AtomicUsize>, open: Arc<AtomicUsize>, how: Arc<Mutex<Answer>> }
fn origin(repo: &Path, how: Answer) -> Origin {
    let l = TcpListener::bind("127.0.0.1:0").unwrap(); let port = l.local_addr().unwrap().port();
    let (asked, open, how) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(how)));
    let (a, o, w, repo) = (asked.clone(), open.clone(), how.clone(), repo.to_path_buf());
    std::thread::spawn(move || for s in l.incoming().flatten() {
        a.fetch_add(1, SeqCst); o.fetch_add(1, SeqCst);
        let (o, how, repo) = (o.clone(), *w.lock().unwrap(), repo.clone());
        std::thread::spawn(move || { talk(s, how, &repo); o.fetch_sub(1, SeqCst); });
    });
    Origin { port, asked, open, how }
}
fn talk(mut s: TcpStream, how: Answer, repo: &Path) {
    let ms = match how {
        // to the end of the connection: it returns once the fetch is gone
        Answer::Never => { let _ = std::io::copy(&mut s, &mut std::io::sink()); return }
        Answer::Refused => { let _ = s.read(&mut [0; 4096]); let _ = s.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"o\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"); return }
        Answer::After(ms) => ms,
    };
    // git daemon's request: a length of 4 hex digits, then "git-upload-pack /o\0host=...\0"
    let mut n = [0; 4]; if s.read_exact(&mut n).is_err() { return }
    let n = usize::from_str_radix(std::str::from_utf8(&n).unwrap_or("0004"), 16).unwrap_or(4); let mut rest = vec![0; n.saturating_sub(4)]; if s.read_exact(&mut rest).is_err() { return }
    std::thread::sleep(Duration::from_millis(ms));
    let io = |s: &TcpStream| Stdio::from(OwnedFd::from(s.try_clone().unwrap()));
    let _ = Command::new("git").arg("upload-pack").arg(repo).stdin(io(&s)).stdout(io(&s)).stderr(Stdio::null()).status();
}
fn g(d: &Path, a: &[&str]) -> String {
    let o = Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main"]).args(a).current_dir(d).output().unwrap();
    assert!(o.status.success(), "{a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).trim().to_string()
}
/// A clone in `c` of `o`, last fetched at `old`; `o` has moved on to `new`.
struct Repos { d: crate::plat::tmp::TempDir, old: String, new: String, org: Origin }
fn repos(name: &str, how: Answer) -> Repos {
    let d = tmp(name); let o = d.join("o"); std::fs::create_dir_all(&o).unwrap();
    g(&o, &["init", "-q"]); std::fs::write(o.join("f"), "old").unwrap(); g(&o, &["add", "."]); g(&o, &["commit", "-qm", "old"]); let old = g(&o, &["rev-parse", "HEAD"]);
    g(&d, &["clone", "-q", "o", "c"]); g(&d.join("c"), &["fetch", "-q", "origin", "main"]);
    std::fs::write(o.join("f"), "new").unwrap(); g(&o, &["commit", "-qam", "new"]); let new = g(&o, &["rev-parse", "HEAD"]);
    let org = origin(&o, how);
    g(&d.join("c"), &["remote", "set-url", "origin", &format!("{}://127.0.0.1:{}/o", if matches!(how, Answer::Refused) { "http" } else { "git" }, org.port)]);
    Repos { d, old, new, org }
}
impl Repos {
    fn c(&self) -> std::path::PathBuf { self.d.join("c") }
    fn main(&self) -> String { g(&self.c(), &["rev-parse", "origin/main"]) }
}
async fn until(what: &str, f: impl Fn() -> bool) { let t = Instant::now(); while !f() { assert!(t.elapsed() < Duration::from_secs(60), "{what}"); tokio::time::sleep(Duration::from_millis(20)).await } }
/// The worktree job of new threads `ids`, all at once: what each one's log says, in order, and how many fetches origin still held when the last had its worktree.
async fn start(r: &Repos, name: &str, ids: &[&str], base: &str) -> (Vec<Vec<Value>>, usize) {
    let h = hub(name).await; let root = r.c().to_str().unwrap().to_string();
    h.commit(&json!({"$":"ProjectCreated","id":"pr","title":"r","root":root,"at":9})).await.unwrap();
    for th in ids { h.commit(&json!({"$":"ThreadCreated","id":th,"project":"pr","title":"x","env":"worktree","branch":"","worktree":"","provider":"claude","model":"","at":9})).await.unwrap(); }
    let fold = Arc::new(tokio::sync::Mutex::new(super::super::fold::Fold::default())); let n0 = h.store.len();
    for th in ids { super::super::worktree::spawn_with(false, h.clone(), fold.clone(), th.to_string(), root.clone(), "auto".into(), String::new(), "claude".into(), String::new(), super::super::worktree::Opts { base: base.into(), ..Default::default() }); }
    let log = || -> Vec<Value> { h.store.range(n0, h.store.len()).unwrap().iter().map(|l| serde_json::from_str(l).unwrap()).collect() };
    // a thread without one has said why: that ends the wait, and the test shows it
    until("every thread has its worktree", || log().iter().filter(|e| e["$"] == "WorktreeSet" || e["$"] == "WorktreeSkipped").count() == ids.len()).await;
    assert!(!log().iter().any(|e| e["$"] == "WorktreeSkipped"), "every thread has its worktree: {:?}", log());
    let open = r.org.open.load(SeqCst);
    // the line after a worktree is set comes last
    until("every thread says where it works", || log().iter().filter(|e| e["summary"].as_str().is_some_and(|s| s.starts_with("worktree "))).count() == ids.len()).await;
    let ev = log();
    (ids.iter().map(|th| ev.iter().filter(|e| e["id"] == *th || e["thread"] == *th).cloned().collect()).collect(), open)
}
fn wt(ev: &[Value]) -> std::path::PathBuf { ev.iter().find(|e| e["$"] == "WorktreeSet").unwrap()["worktree"].as_str().unwrap().into() }
fn head(ev: &[Value]) -> String { g(&wt(ev), &["rev-parse", "HEAD"]) }
fn warns(ev: &[Value]) -> Vec<&str> { ev.iter().filter(|e| e["tone"] == "warn").filter_map(|e| e["summary"].as_str()).collect() }

#[tokio::test] async fn threads_started_on_a_silent_origin_do_not_wait_for_it_and_ask_it_once() {
    let r = repos("fw-never", Answer::Never);
    let ids = ["t9101", "t9102", "t9103", "t9104", "t9105", "t9106"];
    let (ev, open) = start(&r, "fw-never", &ids, "").await;
    assert_eq!((r.org.asked.load(SeqCst), open), (1, 1), "one fetch for all of them, and it was still running when they started");
    for e in &ev {
        assert_eq!(head(e), r.old);
        // said before the thread's waiting messages start
        assert_eq!(e[0]["summary"], "Fetching origin/main took more than 2 s, so this thread starts from the copy fetched 1 min ago."); assert_eq!((&e[0]["tone"], &e[0]["kind"], &e[1]["$"]), (&json!("warn"), &json!("git"), &json!("WorktreeSet")));
    }
}
#[tokio::test] async fn an_origin_that_answers_in_a_second_is_waited_for() {
    let r = repos("fw-1s", Answer::After(1000));
    let (ev, open) = start(&r, "fw-1s", &["t9111"], "").await;
    assert_eq!((head(&ev[0]), warns(&ev[0]).len(), open), (r.new.clone(), 0, 0));
}
#[tokio::test] async fn a_slow_link_is_waited_for_until_it_was_too_slow_once() {
    use super::super::fetch::{base, running, Limits};
    // limits far from what the origin takes, whatever the machine is doing
    let r = repos("fw-slow", Answer::After(1000)); let c = r.c(); let git = c.join(".git"); let (top, git) = (c.to_str().unwrap(), git.to_str().unwrap());
    let go = |ms, hold| { *r.org.how.lock().unwrap() = Answer::After(ms); base(top, git, git, false, Limits { wait: Duration::from_millis(100), hold: Duration::from_millis(hold), end: Duration::from_secs(120) }) };
    let ended = || until("the fetch has ended", || !running(git, "origin/main"));
    let (a, b) = tokio::join!(go(1000, 60_000), go(1000, 60_000)); for x in [a, b] { assert_eq!((x.at.as_str(), x.late), ("origin/main", None)) }
    assert_eq!((r.main(), r.org.asked.load(SeqCst)), (r.new.clone(), 1), "both waited for one fetch"); ended().await;
    // one that was not waited for to its end: the next is given only the short wait, and as that one did answer in time the long one is back
    assert!(go(2000, 300).await.late.is_some()); ended().await;
    assert!(go(2000, 60_000).await.late.is_some()); ended().await;
    assert_eq!(go(1000, 60_000).await.late, None);
}
#[tokio::test] async fn a_fetch_that_ends_later_leaves_the_started_thread_where_it_is_and_the_next_one_fresh() {
    let r = repos("fw-5s", Answer::After(8000));
    let (ev, open) = start(&r, "fw-5s", &["t9121"], "").await;
    assert_eq!((head(&ev[0]), warns(&ev[0]).len(), open, r.main()), (r.old.clone(), 1, 1, r.old.clone()));
    let w = wt(&ev[0]); std::fs::write(w.join("mine"), "x").unwrap(); g(&w, &["add", "."]); g(&w, &["commit", "-qm", "mine"]); let mine = head(&ev[0]);
    until("the fetch ends in the background", || r.main() == r.new).await;
    // the thread did not move, and what is compared with its base finds the commit it began at
    assert_eq!((head(&ev[0]), g(&w, &["merge-base", "HEAD", "origin/main"])), (mine.clone(), r.old.clone()));
    let (root, branch) = (r.c(), g(&w, &["branch", "--show-current"]));
    let refs = crate::files::git::refs(w.to_str().unwrap(), "t9121").await.unwrap();
    assert!(refs.lines().any(|l| l == format!("base\torigin/main\t{}", r.old)), "{refs}");
    assert_eq!(super::super::merge::landed(root.to_str().unwrap(), &branch, w.to_str().unwrap()).await, None);
    g(&r.d.join("o"), &["fetch", "-q", "../c", &format!("{branch}:theirs")]); g(&r.d.join("o"), &["merge", "-q", "--no-edit", "theirs"]);
    *r.org.how.lock().unwrap() = Answer::After(0);
    // an origin that is quick again gets the long wait back
    { use super::super::fetch::{base, Limits}; let git = r.c().join(".git"); let git = git.to_str().unwrap(); let s = Duration::from_secs; assert!(base(r.c().to_str().unwrap(), git, git, false, Limits { wait: s(60), hold: s(60), end: s(120) }).await.late.is_none()); }
    let (ev2, _) = start(&r, "fw-5s-b", &["t9122"], "").await;
    assert_eq!((head(&ev2[0]), warns(&ev2[0]).len()), (g(&r.d.join("o"), &["rev-parse", "main"]), 0));
    assert_eq!(super::super::merge::landed(root.to_str().unwrap(), &branch, w.to_str().unwrap()).await, Some("ancestor"));
}
#[tokio::test] async fn a_refused_login_is_not_called_slow() {
    let r = repos("fw-401", Answer::Refused);
    let (ev, _) = start(&r, "fw-401", &["t9131"], "").await;
    assert_eq!((head(&ev[0]), warns(&ev[0]).len()), (r.old.clone(), 0)); assert!(r.org.asked.load(SeqCst) > 0);
}
#[tokio::test] async fn a_branch_never_fetched_is_waited_for() {
    let r = repos("fw-first", Answer::After(3000));
    g(&r.c(), &["update-ref", "-d", "refs/remotes/origin/main"]);
    let (ev, open) = start(&r, "fw-first", &["t9141"], "").await;
    assert_eq!((head(&ev[0]), warns(&ev[0]).len(), open), (r.new.clone(), 0, 0));
}
#[tokio::test] async fn a_named_base_and_carried_work_ask_origin_nothing() {
    let r = repos("fw-none", Answer::Never);
    let (ev, _) = start(&r, "fw-none", &["t9151"], "main").await;
    assert_eq!(head(&ev[0]), r.old);
    std::fs::write(r.c().join("f"), "uncommitted").unwrap();
    let w = super::super::worktree::thread_wt(r.c().to_str().unwrap(), true, "backplane/carry", "", &mut None).await;
    assert_eq!(std::fs::read_to_string(Path::new(&w).join("f")).unwrap(), "uncommitted");
    assert_eq!(r.org.asked.load(SeqCst), 0);
}
#[tokio::test] async fn a_fetch_past_its_limit_is_ended_with_all_it_started_and_the_next_thread_fetches_again() {
    use super::super::fetch::{base, Limits};
    let r = repos("fw-cut", Answer::Never); let c = r.c(); let git = c.join(".git"); let (top, git) = (c.to_str().unwrap(), git.to_str().unwrap());
    let go = |end| base(top, git, git, false, Limits { wait: Duration::from_millis(100), hold: Duration::from_millis(100), end: Duration::from_millis(end) });
    let b = go(1500).await; assert_eq!((b.at, b.name.as_str()), (r.old.clone(), "origin/main"));
    until("git is connected", || r.org.asked.load(SeqCst) == 1).await;
    until("git let go of the connection", || r.org.open.load(SeqCst) == 0).await;
    // (origin sees the connection close a moment before the cut is over)
    let t = Instant::now(); while r.org.asked.load(SeqCst) < 2 { assert!(t.elapsed() < Duration::from_secs(60), "another fetch starts"); let _ = go(1500).await; }
    until("and is ended too", || r.org.open.load(SeqCst) == 0).await;
    let left: Vec<_> = walk(Path::new(git)).into_iter().filter(|p| p.ends_with(".lock") || p.contains("tmp_pack")).collect(); assert!(left.is_empty(), "{left:?}");
}
fn walk(d: &Path) -> Vec<String> { std::fs::read_dir(d).into_iter().flatten().flatten().flat_map(|e| if e.path().is_dir() { walk(&e.path()) } else { vec![e.path().to_string_lossy().into_owned()] }).collect() }

#[test] fn the_line_is_in_the_catalogs_and_says_the_age_in_one_unit() {
    use super::super::fetch::line;
    for (s, w) in [(5, "1 min"), (3599, "59 min"), (3600, "1 h"), (47 * 3600, "47 h"), (48 * 3600, "2 d")] { assert!(line("origin/main", Some(s)).ends_with(&format!(" the copy fetched {w} ago.")), "{}", line("origin/main", Some(s))); }
    let en = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../i18n/en.msg")).unwrap();
    let msg = |k: &str| en.lines().find_map(|l| l.strip_prefix(&format!("{k} = "))).unwrap().to_string();
    assert_eq!(line("origin/main", None), msg("thread.fetch.late.undated").replace("{base}", "origin/main"));
    assert_eq!(line("origin/main", Some(7200)), msg("thread.fetch.late").replace("{base}", "origin/main").replace("{age}", "2 h"));
}
