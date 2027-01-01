//! A git that works and warns every time (a setting it no longer likes, in the person's own configuration): its warning is no part of any answer.
//! The setting is in each test's own repository, so no other test meets it.
use super::{git, hunks::{self, Scope}, kicad::canonical, snapshot as sn};
use crate::commands::worktree::thread_wt;

fn tmp(n: &str) -> crate::plat::tmp::TempStr { crate::plat::tmp::dir_str(&format!("warns-{n}")) }
/// git beside the hub's own runner: what it prints on stdout, and on stderr.
fn both(d: &str, a: &[&str]) -> (String, String) {
    let o = std::process::Command::new("git").args(a).current_dir(d).output().unwrap(); let t = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    assert!(o.status.success(), "{a:?}: {}", t(&o.stderr)); (t(&o.stdout), t(&o.stderr))
}
fn g(d: &str, a: &[&str]) -> String { both(d, a).0 }
fn put(d: &str, f: &str, t: &str) { std::fs::write(format!("{d}/{f}"), t).unwrap() }
fn has(d: &str, f: &str) -> String { std::fs::read_to_string(format!("{d}/{f}")).unwrap() }
/// A repository without a commit in which every git warns and works; None with a git that does not know the setting as an old one, which is said
/// past the test runner's capture: such a run proves nothing.
fn empty(name: &str) -> Option<crate::plat::tmp::TempStr> {
    let d = tmp(name);
    for a in [&["init", "-q", "-b", "main"][..], &["config", "core.autocrlf", "false"], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["config", "core.fsyncObjectFiles", "true"]] { g(&d, a); }
    let (out, err) = both(&d, &["rev-parse", "--is-inside-work-tree"]); assert_eq!(out, "true");
    if err.contains("warning: ") { return Some(d) }
    use std::io::Write; let _ = writeln!(std::io::stderr(), "NOT TESTED ({name}): {} does not warn of core.fsyncObjectFiles", g(&d, &["--version"]));
    None
}
/// `empty` with `f` ("1") and a board committed on main.
fn repo(name: &str) -> Option<crate::plat::tmp::TempStr> { let d = empty(name)?; put(&d, "f", "1\n"); put(&d, "b.kicad_pcb", "(one)"); g(&d, &["add", "-A"]); g(&d, &["commit", "-qm", "1"]); Some(d) }
async fn top(d: &str) -> String { let t = sn::top_of(d).await.unwrap().unwrap(); assert!(!t.contains("warning"), "the top folder: {t:?}"); t }

/// Whatever git's version: a program with a line on each stream.
#[tokio::test] async fn what_a_program_that_worked_says_on_stderr_is_no_part_of_its_answer() {
    let d = tmp("runner"); let s = |code: u8| format!("cat > /dev/null; echo answer; echo aside >&2; exit {code}"); let day = std::time::Duration::from_secs(60);
    for (code, want) in [(1, "answer\naside\n"), (0, "answer\n")] {
        let s = s(code); let a = ["-c", s.as_str()];
        for (how, r) in [("proc", git::proc("sh", &a, &d, &[]).await), ("proc_ro", git::proc_ro("sh", &a, &d, &[]).await), ("proc_in", git::proc_in("sh", &a, &d, &[], b"x").await),
            ("read", git::read("sh", &a, &d, &[]).await), ("read_within", git::read_within(day, "sh", &a, &d, &[]).await)] { assert_eq!((r.code, r.out.as_str()), (code as i32, want), "{how}") }
    }
}
#[tokio::test] async fn a_capped_diff_ends_with_the_diff_and_a_failed_one_says_why() {
    let Some(d) = repo("capped") else { return }; put(&d, "f", "2\n"); g(&d, &["commit", "-qam", "2"]);
    let r = git::run_capped_env(&d, &["diff", "nosuch", "HEAD", "--"], &[]).await; assert!(r.code != 0 && r.out.contains("nosuch"), "{}", r.out);
    let r = git::run_capped_env(&d, &["diff", "HEAD~1", "HEAD", "--"], &[]).await; assert!(r.code == 0 && r.out.ends_with("\n-1\n+2\n"), "{}", r.out);
}
/// `rev-parse -q --verify HEAD` ends with 1 there and says nothing but the warning, which is no commit.
#[tokio::test] async fn a_repository_without_a_commit_has_none() {
    let Some(d) = empty("unborn") else { return }; put(&d, "b.kicad_pcb", "(one)"); let r = sn::design_ref("main"); let files = ["b.kicad_pcb".to_string()];
    let made = sn::record_on_ref(&d, &r, &files, |base, _| async move { assert_eq!(base, "", "no commit to start from"); "design: test".to_string() }).await.unwrap();
    assert_eq!(made.expect("a commit").1, files); assert_eq!(g(&d, &["log", "--format=%s,%P", &r]), "design: test,", "it has no parent");
}
#[tokio::test] async fn a_thread_gets_its_worktree() {
    let Some(d) = repo("worktree") else { return };
    let wt = thread_wt(&d, false, "backplane/lane", "", &mut None).await; assert!(!wt.contains("warning") && std::path::Path::new(&wt).join("f").is_file(), "{wt}");
    assert_eq!(g(&wt, &["symbolic-ref", "--short", "HEAD"]), "backplane/lane");
}
#[tokio::test] async fn a_turn_is_snapshotted_with_uncommitted_work_and_restored() {
    let Some(d) = repo("snapshot") else { return }; let top = top(&d).await; put(&d, "f", "2\n"); put(&d, "new", "n\n");
    let s = sn::snapshot_next(&top, "th", |n| format!("m{n}"), false).await.unwrap(); assert!(s.made, "{s:?}"); assert_eq!(g(&d, &["show", &format!("{}:f", s.reference)]), "2");
    put(&d, "f", "3\n"); std::fs::remove_file(format!("{d}/new")).unwrap();
    let back = sn::restore(&top, "th", &s.reference, "turn 1", false).await.unwrap(); assert_eq!((has(&d, "f"), has(&d, "new")), ("2\n".into(), "n\n".into())); assert_eq!(back.unsaved, "");
}
#[tokio::test] async fn a_turns_end_is_a_checkpoint_and_goes_back() {
    let Some(d) = repo("checkpoint") else { return };
    let ends = |r: Result<String, String>| { let c = r.unwrap(); assert_eq!(c.len(), 40, "{c}"); c };
    ends(git::checkpoint_next(&d, "th").await); put(&d, "f", "2\n"); let c = ends(git::checkpoint_next(&d, "th").await);
    assert_eq!(g(&d, &["rev-parse", &git::checkpoint_ref("th", 1)]), c); assert_eq!(g(&d, &["rev-parse", &format!("{c}^")]), g(&d, &["rev-parse", &git::checkpoint_ref("th", 0)]), "the last one is its parent");
    let t = git::diff(&d, "th", "0", "1").await; assert!(t.ends_with("\n-1\n+2\n"), "{t}");
    assert_eq!(crate::files::snapshot::plain(git::checkpoint_revert(&d, "th", 0).await), ""); assert_eq!(has(&d, "f"), "1\n");
}
#[tokio::test] async fn the_diff_page_shows_the_changes_and_nothing_else() {
    let Some(d) = repo("page") else { return }; git::checkpoint_capture(&d, "th", 0).await.unwrap(); put(&d, "f", "2\n");
    for scope in [Scope::Thread, Scope::Unstaged] {
        let (t, _, n) = hunks::page_text(&d, "th", scope, 3).await.unwrap_or_else(|e| panic!("{}: {e}", scope.name()));
        assert!(t.contains("\n-1\n+2") && !t.contains("warning"), "{}: {t}", scope.name()); assert_eq!(n, (1, 0), "{}", scope.name());
    }
    let s = git::status(&d).await; assert!(s.contains(" M f") && !s.contains("warning"), "{s}");
}
#[tokio::test] async fn a_design_change_is_recorded_on_the_branch_beside_it_and_upstream() {
    let Some(d) = repo("design") else { return }; let bare = tmp("bare"); g(&bare, &["init", "-q", "--bare", "-b", "main"]); g(&d, &["remote", "add", "origin", &bare]); g(&d, &["push", "-q", "-u", "origin", "main"]);
    let head = g(&d, &["rev-parse", "HEAD"]); put(&d, "b.kicad_pcb", "(two)");
    let r = canonical::commit_design(&d, "x", &[], false, true).await.unwrap(); assert_eq!((r.files, r.reference.as_str()), (vec!["b.kicad_pcb".to_string()], "refs/backplane/design/main"));
    assert_eq!((g(&d, &["show", "refs/backplane/design/main:b.kicad_pcb"]), g(&d, &["rev-parse", "HEAD"])), ("(two)".into(), head));
    let r = canonical::commit_design(&d, "x", &[], true, false).await.unwrap(); assert_eq!((r.files, r.pushed.as_str()), (vec!["b.kicad_pcb".to_string()], "origin/main"));
    assert_eq!((g(&bare, &["show", "main:b.kicad_pcb"]), g(&bare, &["rev-parse", "main"])), ("(two)".into(), g(&d, &["rev-parse", "HEAD"])));
}
