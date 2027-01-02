//! #1163: a review request on a copied-in KiCad project that was no git repository removed ~90% of the board. The hub now makes the
//! folder a repository with its work committed, snapshots before every turn, runs a review read-only, flags a mass loss with an ask to
//! restore, and restores to before a turn as a new commit (snapguard.rs, files/snapshot.rs).
use super::*;
use crate::files::snapshot as sn;

/// A stand-in claude that, on a user line, does what the message says: `nuke` rewrites board.kicad_pcb with one footprint left (what the
/// person saw), `edit` changes a.txt and adds new.txt; then it answers.
const DOER: &str = r#"#!/bin/sh
sid="d-$$"
while IFS= read -r line; do
  case "$line" in *'"type":"user"'*)
    case "$line" in *nuke*) printf '(kicad_pcb (version 20241229)\n (footprint "R1" (at 1 1))\n)\n' > board.kicad_pcb ;; esac
    case "$line" in *edit*) echo agent > a.txt; echo new > new.txt ;; esac
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"'"$sid"'","cwd":"/tmp","tools":["Bash"],"model":"fake","permissionMode":"default"}'
    printf '%s\n' '{"type":"assistant","message":{"id":"m'"$$"'","role":"assistant","content":[{"type":"text","text":"ok"}]},"session_id":"'"$sid"'"}'
    printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"'"$sid"'","modelUsage":{"fake":{"contextWindow":200000}}}' ;;
  esac
done
"#;
fn board(n: usize) -> String { let mut s = "(kicad_pcb (version 20241229)\n (net 0 \"\")\n".to_string(); for i in 0..n { s += &format!(" (footprint \"R{i}\" (at {i} 1) (pad \"1\" smd rect))\n (segment (start {i} 0) (end {i} 1))\n") } s + ")\n" }
fn git_out(d: &Path, a: &[&str]) -> String { let o = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(a).current_dir(d).output().unwrap(); assert!(o.status.success(), "git {a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).into_owned() }
async fn turn(hub: &Arc<Hub>, text: &str) -> Vec<Value> {
    let from = len(hub).await;
    assert_eq!(rpc(hub, "turn.start", json!({"thread":T1,"text":text})).await["ok"], true);
    until(hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    tokio::time::sleep(Duration::from_millis(300)).await; // the turn's end guard runs beside the end
    log_from(hub, from).await
}

/// The issue's scenario: a review request on a board that is not in a repository. Nothing of the person's is lost: the folder becomes a
/// repository with the board committed first, the turn has a snapshot, the hub's own write tools refuse the review's writes, the board's
/// loss opens an ask to restore, and Restore brings the board back as a new commit.
#[tokio::test(flavor = "multi_thread")] async fn issue_1163_a_review_of_a_board_that_is_no_repository_loses_nothing_and_restores() {
    let bin = dir("sg-bin"); script(&bin, "claude", DOER);
    let full = board(50);
    let (hub, ag, _home, work) = start("sg-1163", |w| { std::fs::write(w.join("board.kicad_pcb"), &full).unwrap(); std::fs::write(w.join("board.kicad_pro"), "{}").unwrap(); std::fs::write(w.join("board-backups.zip"), "x").unwrap(); base_log(w, 1, "") }, |_| Cli::standin(&bin)).await;
    assert!(!work.join(".git").exists());
    // the stand-in plays the agent that "nuked 90% of the existing design" in a turn the person asked only for a review
    let ev = turn(&hub, "Do a review of where we are at and create a task list of things to work on. nuke").await;
    // a repository, its first commit the work that was there
    assert!(work.join(".git").is_dir(), "the folder is a git repository now");
    let first = git_out(&work, &["log", "--reverse", "--format=%s", "-1"]); let root = git_out(&work, &["rev-list", "--max-parents=0", "HEAD"]);
    assert_eq!(git_out(&work, &["log", "--format=%s", root.trim()]).lines().last(), Some(sn::FIRST), "{first}");
    assert_eq!(git_out(&work, &["show", &format!("{}:board.kicad_pcb", root.trim())]), full, "the board as it was is committed");
    assert!(std::fs::read_to_string(work.join(".gitignore")).unwrap().contains("*-backups/"));
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("Made this folder a git repository"))), "said: {ev:?}");
    // the turn's snapshot
    let snaps = sn::snaps(&work.to_string_lossy(), T1).await; assert_eq!(snaps.len(), 1, "{snaps:?}");
    assert_eq!(git_out(&work, &["show", &format!("{}:board.kicad_pcb", sn::snap_ref(T1, 1))]), full);
    // a review: read-only to the hub's tools
    assert_eq!(ag.world().await.setting(&super::super::snapguard::review_key(T1)), "1");
    let b = work.join("board.kicad_pcb").to_string_lossy().into_owned();
    let why = ag.write_guard(T1, &b).await.unwrap_err(); assert!(why.contains("in review mode") && why.contains("board.kicad_pcb"), "{why}");
    let why = ag.kicad_write_guard(T1, &b, "kiapi.common.commands.DeleteItems", &json!({"item_ids":[1, 2]})).await.unwrap_err(); assert!(why.contains("read-only"), "{why}");
    assert!(ag.kicad_write_guard(T1, &b, "kiapi.common.commands.GetItems", &json!({})).await.is_ok(), "reads go on");
    assert!(ag.files_write_guard(T1, &[".backplane/review.md"]).await.is_ok(), "the review's own report is no design file");
    // the loss is flagged with an ask to restore
    let ask = until(&hub, 0, 10, |ev| ev.iter().any(|e| is(e, "AskOpened") && e["tool"] == super::super::snapguard::RESTORE_TOOL)).await.into_iter().find(|e| is(e, "AskOpened") && e["tool"] == super::super::snapguard::RESTORE_TOOL).expect("a restore ask");
    let detail = ask["detail"].as_str().unwrap();
    assert!(detail.contains("A large part of the design is missing") && detail.contains("board.kicad_pcb: 99 of its 100 items removed") && detail.contains("Design files changed during the review. board.kicad_pcb"), "{detail}");
    assert!(detail.contains("cannot identify who made the changes") && detail.contains("KiCad restore") && !detail.contains("This turn removed"), "{detail}");
    // Restore: the board is back, as a new commit; the damaged state is kept too
    let head_before = git_out(&work, &["rev-parse", "HEAD"]);
    ag.answer(ask["id"].as_str().unwrap(), super::super::snapguard::RESTORE_YES).await.unwrap();
    let said: Vec<String> = log_from(&hub, 0).await.iter().filter(|e| is(e, "ActivityLogged")).map(|e| e["summary"].as_str().unwrap_or("").to_string()).collect();
    assert_eq!(std::fs::read_to_string(work.join("board.kicad_pcb")).unwrap(), full, "the board is back: {said:?}");
    let log = git_out(&work, &["log", "--format=%s"]);
    assert!(log.lines().next().unwrap().starts_with("Backplane: restore"), "{log}");
    assert_ne!(git_out(&work, &["rev-parse", "HEAD"]), head_before, "a new commit");
    let kept = git_out(&work, &["show", &format!("{}-before-restore:board.kicad_pcb", sn::snap_ref(T1, 1))]);
    assert_eq!(sn::count_items(&kept, false), 1, "the state before the restore is a commit too");
    assert_eq!(git_out(&work, &["status", "--porcelain"]), "", "nothing left uncommitted in Backplane's own repository");
    ag.shutdown();
}

/// A repository the person already has, with uncommitted, staged and untracked work: the snapshot is a commit on its own ref; the branch,
/// the index, the stash and the files are as they were.
#[tokio::test(flavor = "multi_thread")] async fn an_existing_repository_with_uncommitted_work_is_snapshotted_without_touching_branch_index_or_stash() {
    let bin = dir("sg2-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-existing", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap(); std::fs::write(w.join("board.kicad_pcb"), board(5)).unwrap();
        git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        std::fs::write(w.join("board.kicad_pcb"), board(6)).unwrap();      // modified, not staged
        std::fs::write(w.join("a.txt"), "staged\n").unwrap(); git_out(w, &["add", "a.txt"]); std::fs::write(w.join("a.txt"), "staged then more\n").unwrap(); // staged, then changed again
        std::fs::write(w.join("notes.txt"), "untracked\n").unwrap();         // untracked
        base_log(w, 1, "") }, |_| Cli::standin(&bin)).await;
    let (head, status, cached) = (git_out(&work, &["rev-parse", "HEAD"]), git_out(&work, &["status", "--porcelain"]), git_out(&work, &["diff", "--cached"]));
    turn(&hub, "hello").await;
    assert_eq!(git_out(&work, &["rev-parse", "HEAD"]), head, "the person's branch did not move");
    assert_eq!(git_out(&work, &["status", "--porcelain"]), status, "the index and work tree are as they were");
    assert_eq!(git_out(&work, &["diff", "--cached"]), cached, "the staged change is still staged");
    assert_eq!(git_out(&work, &["stash", "list"]), "", "nothing stashed");
    assert!(!sn::owned(&work.to_string_lossy()).await, "not marked as Backplane's own");
    let r = sn::snap_ref(T1, 1);
    assert_eq!(git_out(&work, &["rev-parse", &format!("{r}^")]), head, "its parent is HEAD");
    assert_eq!(git_out(&work, &["show", &format!("{r}:board.kicad_pcb")]), board(6), "the uncommitted board is in it");
    assert_eq!(git_out(&work, &["show", &format!("{r}:a.txt")]), "staged then more\n", "the work tree's a.txt");
    assert_eq!(git_out(&work, &["show", &format!("{r}:notes.txt")]), "untracked\n", "the untracked file too");
    assert!(git_out(&work, &["log", "-1", "--format=%an %s", &r]).starts_with("Backplane Backplane: snapshot before t1700000001-2 turn 1"));
    ag.shutdown();
}

/// An agent's edit, then /restore: the files are back as they were before the turn, the files it added are gone, the edited state is a
/// commit of its own, and the person's branch never moved.
#[tokio::test(flavor = "multi_thread")] async fn an_agent_edit_followed_by_restore_brings_the_files_back_and_keeps_the_edit() {
    let bin = dir("sg3-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-restore", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap(); git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        std::fs::write(w.join("a.txt"), "mine, uncommitted\n").unwrap(); std::fs::write(w.join("big.bin"), vec![0u8; 64]).unwrap();
        base_log(w, 1, "") }, |_| Cli::standin(&bin)).await;
    let head = git_out(&work, &["rev-parse", "HEAD"]);
    turn(&hub, "please edit the notes").await;
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "agent\n"); assert!(work.join("new.txt").exists());
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"/restore"})).await["ok"], true);
    let ev = log_from(&hub, from).await;
    assert!(!ev.iter().any(|e| turn_is(e, "running")), "the hub restores; no agent turn: {ev:?}");
    let said = ev.iter().find(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("Restored the project to before turn 1"))).unwrap_or_else(|| panic!("said: {ev:?}"));
    assert!(said["summary"].as_str().unwrap().contains("Removed 1 file added since."), "{said}");
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "mine, uncommitted\n", "the person's uncommitted work as it was before the turn");
    assert!(!work.join("new.txt").exists(), "what the agent added is gone");
    assert!(work.join("big.bin").exists(), "an untracked file of the person's stays");
    assert_eq!(git_out(&work, &["rev-parse", "HEAD"]), head, "the person's branch never moved");
    let r = sn::snap_ref(T1, 1);
    assert_eq!(git_out(&work, &["show", &format!("{r}-before-restore:a.txt")]), "agent\n", "the agent's edit is kept as a commit");
    assert_eq!(git_out(&work, &["show", &format!("{r}-restored:a.txt")]), "mine, uncommitted\n", "the restore is a new commit");
    ag.shutdown();
}

/// Revert, then `/restore revert-1` as its note says: what the person did after the turn is back.
#[tokio::test(flavor = "multi_thread")] async fn what_a_revert_took_away_comes_back_by_the_command_it_names() {
    use super::super::snapguard::revert_command as c; for (t, n) in [("/restore revert", Some(0)), (" /restore revert-12 ", Some(12)), ("/restore revert 3", Some(3)), ("/restore revert-0", None), ("/restore 3", None), ("/restore reverted", None), ("/restore revert-x", None)] { assert_eq!(c(t), n, "{t}") }
    let bin = dir("sg3r-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-revert", |w| { std::fs::write(w.join("a.txt"), "one\n").unwrap(); git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]); base_log(w, 1, "") }, |_| Cli::standin(&bin)).await; crate::files::register_for_test(&hub);
    // (the hub takes checkpoint 0 beside the turn's start, and the stand-in writes at once: here it is taken before)
    crate::files::git::checkpoint_capture(&work.to_string_lossy(), T1, 0).await.unwrap();
    turn(&hub, "please edit the notes").await; assert!(work.join("new.txt").exists()); std::fs::write(work.join("own.txt"), "mine\n").unwrap(); std::fs::write(work.join("a.txt"), "mine, after the turn\n").unwrap();
    let says = |ev: &[Value], t: &str| ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.contains(t)));
    let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"/restore revert"})).await["ok"], true); assert!(says(&log_from(&hub, from).await, "no revert of this thread has kept anything"));
    let from = len(&hub).await; let r = rpc(&hub, "git.revert", json!({"thread":T1,"turn":0})).await; assert_eq!(r["ok"], true, "{r}"); let ev = log_from(&hub, from).await; assert!(says(&ev, "reverted to turn 0: What it changed that no commit has just as it was is kept, 3 files: a.txt, new.txt, own.txt.") && says(&ev, "send /restore revert-1."), "{ev:?}");
    assert!(!work.join("own.txt").exists()); assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "one\n");
    let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"/restore revert-2"})).await["ok"], true); assert!(says(&log_from(&hub, from).await, "this thread has no revert-2"));
    let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"/restore revert-1"})).await["ok"], true); let ev = log_from(&hub, from).await; assert!(says(&ev, "Restored the project to before revert 1") && !ev.iter().any(|e| turn_is(e, "running")), "{ev:?}");
    for (p, t) in [("own.txt", "mine\n"), ("a.txt", "mine, after the turn\n")] { assert_eq!(std::fs::read_to_string(work.join(p)).unwrap(), t) } assert!(work.join("new.txt").exists());
    ag.shutdown();
}

/// A hardware thread's Revert changes its own worktree, and `/restore revert-1` puts back that one: the main checkout, where its design is, stays as
/// it is, whether the thread works there (`kicad.main`) or not.
#[tokio::test(flavor = "multi_thread")] async fn a_revert_in_a_hardware_threads_worktree_comes_back_there_and_not_in_main() {
    for on in ["on", ""] {
        let bin = dir("sg3w-bin"); script(&bin, "claude", DOER); let th = "t1700006000-6";
        let (hub, ag, _home, work) = start(&format!("sg-revert-wt{on}"), |w| {
            for (f, t) in [("b.kicad_pro", "{}"), ("b.kicad_pcb", "(kicad_pcb)"), ("a.txt", "one\n"), (".gitignore", ".backplane/\n")] { std::fs::write(w.join(f), t).unwrap(); } git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
            let wt = w.join(".backplane/worktrees/w"); git_out(w, &["worktree", "add", "-q", "-b", "w", &wt.to_string_lossy()]); assert_eq!(crate::files::kicad::canonical::design_root(&wt.to_string_lossy()), w.to_string_lossy());
            base_log(w, 1, &format!("{}\n{}\n", json!({"$":"ThreadCreated","id":th,"project":"p1","title":"W","env":"worktree","branch":"w","worktree":wt.to_string_lossy(),"provider":"claude","model":"","at":1700006000}), json!({"$":"SettingSet","key":format!("kicad.main.{th}"),"value":on,"at":1700006001}))) }, |_| Cli::standin(&bin)).await; crate::files::register_for_test(&hub);
        let wt = work.join(".backplane/worktrees/w"); let read = |d: &std::path::Path, f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_default();
        crate::files::git::checkpoint_capture(&wt.to_string_lossy(), th, 0).await.unwrap(); std::fs::write(wt.join("a.txt"), "the worktree's own\n").unwrap(); std::fs::write(wt.join("own.txt"), "new\n").unwrap(); std::fs::write(work.join("a.txt"), "main's own\n").unwrap();
        let r = rpc(&hub, "git.revert", json!({"thread":th,"turn":0})).await; assert_eq!(r["ok"], true, "{r}"); assert_eq!((read(&wt, "a.txt"), wt.join("own.txt").exists(), read(&work, "a.txt")), ("one\n".into(), false, "main's own\n".into()));
        let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":th,"text":"/restore revert-1"})).await["ok"], true); let ev = log_from(&hub, from).await; assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.contains("Restored the project to before revert 1"))), "{ev:?}");
        assert_eq!((read(&wt, "a.txt"), read(&wt, "own.txt"), read(&work, "a.txt"), work.join("own.txt").exists()), ("the worktree's own\n".into(), "new\n".into(), "main's own\n".into(), false), "{on:?}");
        ag.shutdown();
    }
}

/// The thread's worktree was moved, removed or changed for another one since the Revert, or it had none then: nothing is written in the folder it has
/// now, and the thread is told where the state is. A worktree that was only moved is still the one the Revert changed.
#[tokio::test(flavor = "multi_thread")] async fn what_a_revert_kept_is_never_written_into_another_folder() {
    let bin = dir("sg3x-bin"); script(&bin, "claude", DOER); let th = "t1700006000-6"; let other = "t1700006001-7"; let at = |w: &std::path::Path, n: &str| w.join(format!(".backplane/worktrees/{n}"));
    let (hub, ag, _home, work) = start("sg-revert-moved", |w| {
        for (f, t) in [("b.kicad_pro", "{}"), ("b.kicad_pcb", "(kicad_pcb)"), ("a.txt", "one\n"), (".gitignore", ".backplane/\n")] { std::fs::write(w.join(f), t).unwrap(); } git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        for n in ["w", "w2"] { git_out(w, &["worktree", "add", "-q", "-b", n, &at(w, n).to_string_lossy()]); } let made = |id: &str, wt: &str| json!({"$":"ThreadCreated","id":id,"project":"p1","title":"W","env":"worktree","branch":"w","worktree":wt,"provider":"claude","model":"","at":1700006000});
        base_log(w, 1, &format!("{}\n{}\n", made(th, &at(w, "w").to_string_lossy()), made(other, ""))) }, |_| Cli::standin(&bin)).await; crate::files::register_for_test(&hub);
    let (w, w2, moved) = (at(&work, "w"), at(&work, "w2"), at(&work, "moved")); let read = |d: &std::path::Path, f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_default();
    let set = async |id: &str, d: &str| { hub.commit(&json!({"$":"WorktreeSet","id":id,"branch":"b","worktree":d,"at":now_s()})).await.unwrap(); };
    let revert = async |id: &str, d: &std::path::Path| { let p = d.to_string_lossy().into_owned(); crate::files::git::checkpoint_capture(&p, id, 0).await.unwrap(); std::fs::write(d.join("a.txt"), format!("own of {id}\n")).unwrap(); let r = rpc(&hub, "git.revert", json!({"thread":id,"turn":0})).await; assert_eq!(r["ok"], true, "{r}"); assert_eq!(read(d, "a.txt"), "one\n"); };
    let restore = async |id: &str, n: &str| { let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":id,"text":format!("/restore revert{n}")})).await["ok"], true); log_from(&hub, from).await.iter().filter(|e| is(e, "ActivityLogged")).filter_map(|e| e["summary"].as_str()).collect::<Vec<_>>().join("\n") };
    let refused = |said: &str, id: &str, n: u64, why: &str| { let r = sn::revert_ref(id, n); assert!(said.contains("Not restored") && said.contains(why) && said.contains(&format!("`git cat-file blob {r}^:<file>`")), "{why}: {said}"); assert_eq!(git_out(&work, &["cat-file", "blob", &format!("{r}^:a.txt")]).trim(), format!("own of {id}"), "{why}"); };
    // a thread that had no worktree at the Revert and has one now
    revert(other, &work).await; set(other, &w2.to_string_lossy()).await; refused(&restore(other, "-1").await, other, 1, "was in the project's main folder, and this thread now works in the worktree w2");
    assert_eq!((read(&work, "a.txt"), read(&w2, "a.txt")), ("one\n".into(), "one\n".into())); std::fs::write(work.join("a.txt"), "main's own\n").unwrap();
    // one that has another worktree now, or none
    revert(th, &w).await; let still = |why: &str| assert_eq!((read(&work, "a.txt"), read(&w2, "a.txt")), ("main's own\n".into(), "one\n".into()), "{why}");
    set(th, &w2.to_string_lossy()).await; refused(&restore(th, "-1").await, th, 1, "was in the worktree w, and this thread now works in the worktree w2"); still("another");
    set(th, "").await; refused(&restore(th, "").await, th, 1, "was in the worktree w, and this thread now works in the project's main folder"); still("none");
    // moved, and the thread has the old path: nothing there, then an ordinary folder there, which git takes for a part of the main checkout
    set(th, &w.to_string_lossy()).await; git_out(&work, &["worktree", "move", &w.to_string_lossy(), &moved.to_string_lossy()]); assert!(!w.exists() && moved.exists());
    refused(&restore(th, "-1").await, th, 1, "this thread's folder is not there any more"); still("moved"); assert_eq!(read(&moved, "a.txt"), "one\n");
    std::fs::create_dir(&w).unwrap(); refused(&restore(th, "-1").await, th, 1, "this thread now works in the project's main folder"); still("a folder in its place"); std::fs::remove_dir(&w).unwrap();
    // the thread has the new path: it is the same worktree
    set(th, &moved.to_string_lossy()).await; let said = restore(th, "-1").await; assert!(said.contains("Restored the project to before revert 1"), "{said}"); assert_eq!(read(&moved, "a.txt"), format!("own of {th}\n")); still("the new path");
    // two worktrees whose names in git differ in a no-break space at the end only (Windows has no such folder names)
    #[cfg(unix)] { let (odd, plain, code) = (at(&work, "code\u{a0}"), at(&work, "ordinary"), at(&work, "code")); let p = |d: &std::path::Path| d.to_string_lossy().into_owned(); let third = "t1700006002-8"; hub.commit(&json!({"$":"ThreadCreated","id":third,"project":"p1","title":"W","env":"worktree","branch":"o","worktree":p(&plain),"provider":"claude","model":"","at":1700006002})).await.unwrap();
        git_out(&work, &["worktree", "add", "-q", "-b", "odd", &p(&odd)]); git_out(&work, &["worktree", "move", &p(&odd), &p(&plain)]); revert(third, &plain).await; set(third, "").await; refused(&restore(third, "-1").await, third, 1, "was in the worktree code%C2%A0, and this thread now works in the project's main folder"); still("the name alone");
        git_out(&work, &["worktree", "add", "-q", "-b", "code", &p(&code)]); set(third, &p(&code)).await; refused(&restore(third, "-1").await, third, 1, "was in the worktree code%C2%A0, and this thread now works in the worktree code."); assert_eq!(read(&code, "a.txt"), "one\n");
        set(third, &p(&plain)).await; let theirs = work.join(".git/worktrees/code/backplane-undo/o/0"); std::fs::create_dir_all(theirs.parent().unwrap()).unwrap(); std::fs::write(&theirs, "code's own").unwrap();
        let said = restore(third, "-1").await; assert!(said.contains("Restored the project to before revert 1"), "{said}"); assert_eq!(std::fs::read_to_string(&theirs).ok().as_deref(), Some("code's own"), "the restore worked in the other worktree's folder"); assert_eq!(read(&plain, "a.txt"), format!("own of {third}\n")); }
    // removed for good
    std::fs::write(moved.join("a.txt"), "one\n").unwrap(); revert(th, &moved).await; git_out(&work, &["worktree", "remove", "--force", &moved.to_string_lossy()]); assert!(!moved.exists());
    refused(&restore(th, "").await, th, 2, "this thread's folder is not there any more"); still("removed"); assert!(!moved.exists());
    ag.shutdown();
}

/// Restore to before this (`thread.restore`, from the window or a phone) touches only its own thread's snapshots, and not while the turn runs.
#[tokio::test(flavor = "multi_thread")] async fn restore_to_before_this_refuses_another_threads_snapshot_and_a_running_turn() {
    // DOER, and on `hold` a half-written file and a wait for `go`
    let holds = DOER.replacen("    case \"$line\" in *edit*)", "    case \"$line\" in *hold*) echo half > a.txt; touch held; i=0; while [ ! -e go ] && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done ;; esac\n    case \"$line\" in *edit*)", 1);
    assert_ne!(holds, DOER);
    let bin = dir("sg-press-bin"); script(&bin, "claude", &holds);
    let (hub, ag, _home, work) = start("sg-press", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap(); git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        base_log(w, 2, "") }, |_| Cli::standin(&bin)).await;
    let other = "t1700001001-1";
    let text = || std::fs::read_to_string(work.join("a.txt")).unwrap();
    turn(&hub, "please edit the notes").await;
    assert_eq!(text(), "agent\n");
    let commit = git_out(&work, &["rev-parse", "--short", &sn::snap_ref(T1, 1)]).trim().to_string();
    // T1's snapshot, pressed in another thread of the project: by its commit alone, and with a turn of that thread that has none
    for turn in [0, 1] {
        let r = rpc(&hub, "thread.restore", json!({"thread":other,"turn":turn,"commit":commit})).await;
        assert_eq!(r["ok"], false, "turn {turn}: {r}");
        assert_eq!(text(), "agent\n", "turn {turn}: nothing was put back");
    }
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"hold on"})).await["ok"], true);
    wait_file(&work.join("held")).await;
    let r = rpc(&hub, "thread.restore", json!({"thread":T1,"turn":1,"commit":commit})).await;
    assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("still running")), "{r}");
    assert_eq!(text(), "half\n", "the running turn's file is left alone");
    std::fs::write(work.join("go"), "").unwrap();
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = rpc(&hub, "thread.restore", json!({"thread":T1,"turn":1,"commit":commit})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(text(), "one\n");
    ag.shutdown();
}

/// The last hub was killed in the middle of a restore: said once in its thread, nothing is done by itself, and `/restore` alone only puts the files back.
#[tokio::test(flavor = "multi_thread")] async fn a_restore_cut_by_a_kill_is_said_in_its_thread_and_restore_puts_it_back() {
    let bin = dir("sg-cut-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-cut", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap(); git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        let side = w.join(".git/backplane-undo"); std::fs::create_dir_all(side.join("o")).unwrap(); std::fs::rename(w.join("a.txt"), side.join("o/0")).unwrap(); // a.txt was moved aside, and then came the kill
        std::fs::write(side.join("who"), T1).unwrap(); std::fs::write(side.join("o.steps"), "{\"what\":\"Aside\",\"at\":\"a.txt\",\"k\":0,\"is\":null}\n{\"what\":\"In\",\"at\":\"a.t").unwrap();
        base_log(w, 1, "") }, |_| Cli::standin(&bin)).await;
    let cut = |ev: &[Value]| ev.iter().filter(|e| is(e, "ActivityLogged") && e["thread"] == T1 && e["summary"].as_str().is_some_and(|s| s == "Backplane was stopped in the middle of a restore: 1 file is half way. /restore puts it back as before it.")).count();
    let ev = until(&hub, 0, 20, |ev| cut(ev) > 0).await; assert_eq!(cut(&ev), 1, "{ev:?}"); assert!(!work.join("a.txt").exists(), "nothing is put back by itself");
    ag.say_cut_restores().await; assert_eq!(cut(&log_from(&hub, 0).await), 1, "once, not at each start");
    let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"/restore"})).await["ok"], true);
    let ev = log_from(&hub, from).await; assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("Put back 1 file of the restore"))), "{ev:?}");
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "one\n"); assert!(!work.join(".git/backplane-undo").exists()); ag.shutdown();
}

/// Two projects, one on a drive that does not answer: the restore that was cut in the other is said while the first is still waited for, and the hub's log goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_silent_folder_keeps_no_cut_restore_from_being_said() {
    use crate::files::reach::tests::{silence, silent};
    let bin = dir("sg-cut2-bin"); script(&bin, "claude", DOER); let gone = dir("sg-cut2-gone"); let x = gone.to_string_lossy().into_owned();
    let more = format!("{}\n{}\n", json!({"$":"ProjectCreated","id":"p2","title":"away","root":x,"at":1700000000}), json!({"$":"ThreadCreated","id":"t1700009999-9","project":"p2","title":"Away","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000009}));
    let (hub, ag, _home, work) = start("sg-cut2", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap(); git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        let side = w.join(".git/backplane-undo"); std::fs::create_dir_all(side.join("o")).unwrap(); std::fs::rename(w.join("a.txt"), side.join("o/0")).unwrap();
        std::fs::write(side.join("who"), T1).unwrap(); std::fs::write(side.join("o.steps"), "{\"what\":\"Aside\",\"at\":\"a.txt\",\"k\":0,\"is\":null}\n").unwrap();
        base_log(w, 1, &more) }, |_| Cli::standin(&bin)).await;
    let cut = |ev: &[Value]| ev.iter().filter(|e| is(e, "ActivityLogged") && e["thread"] == T1 && e["summary"].as_str().is_some_and(|s| s.starts_with("Backplane was stopped in the middle of a restore: 1 file"))).count();
    assert_eq!(cut(&until(&hub, 0, 20, |ev| cut(ev) > 0).await), 1);
    // the same start again, now with the other project's drive gone
    std::fs::remove_file(work.join(".git/backplane-undo/told")).unwrap(); let quiet = silence(&x);
    let me = ag.clone(); let say = tokio::spawn(async move { me.say_cut_restores().await });
    let ev = until(&hub, 0, 20, |ev| cut(ev) > 1).await; let waited = !say.is_finished();
    assert_eq!(cut(&ev), 2, "{ev:?}"); assert!(waited && silent(&x), "said only after the silent folder was given up");
    drop(quiet); say.await.unwrap(); assert_eq!(cut(&log_from(&hub, 0).await), 2, "once"); ag.shutdown();
}

/// Eight worktrees of one hardware project are eight folders with one design folder, looked at at the same time: its cut restore is said once, each round.
#[tokio::test(flavor = "multi_thread")] async fn a_cut_restore_is_said_once_for_all_worktrees_of_its_project() {
    let bin = dir("sg-cut3-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-cut3", |w| {
        for (f, t) in [("b.kicad_pro", "{}"), ("b.kicad_pcb", "(kicad_pcb)"), ("a.txt", "one\n"), (".gitignore", ".backplane/\n")] { std::fs::write(w.join(f), t).unwrap(); } git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        let side = w.join(".git/backplane-undo"); std::fs::create_dir_all(side.join("o")).unwrap(); std::fs::rename(w.join("a.txt"), side.join("o/0")).unwrap();
        std::fs::write(side.join("who"), T1).unwrap(); std::fs::write(side.join("o.steps"), "{\"what\":\"Aside\",\"at\":\"a.txt\",\"k\":0,\"is\":null}\n").unwrap();
        let mut more = String::new(); for i in 0..8 { let wt = w.join(format!(".backplane/worktrees/w{i}")); git_out(w, &["worktree", "add", "-q", "-b", &format!("w{i}"), &wt.to_string_lossy()]);
            more += &format!("{}\n", json!({"$":"ThreadCreated","id":format!("t170000500{i}-{i}"),"project":"p1","title":"W","env":"worktree","branch":format!("w{i}"),"worktree":wt.to_string_lossy(),"provider":"claude","model":"","at":1700005000 + i})); }
        assert_eq!(crate::files::kicad::canonical::design_root(&w.join(".backplane/worktrees/w0").to_string_lossy()), w.to_string_lossy()); base_log(w, 1, &more) }, |_| Cli::standin(&bin)).await;
    let cut = |ev: &[Value]| ev.iter().filter(|e| is(e, "ActivityLogged") && e["thread"] == T1 && e["summary"].as_str().is_some_and(|s| s.starts_with("Backplane was stopped in the middle of a restore: 1 file"))).count();
    let told = work.join(".git/backplane-undo/told"); assert_eq!(cut(&until(&hub, 0, 20, |ev| cut(ev) > 0).await), 1);
    for round in 2..=12 { std::fs::remove_file(&told).unwrap(); ag.say_cut_restores().await; assert_eq!(cut(&log_from(&hub, 0).await), round, "round {round}"); }
    ag.shutdown();
}

/// The hub was killed in a Revert in a hardware thread's own worktree: said in that thread, and `/restore` alone puts that worktree back and takes
/// nothing from the main checkout. One cut in a worktree its thread does not work in is said in a thread that does.
#[tokio::test(flavor = "multi_thread")] async fn a_revert_cut_in_a_worktree_is_said_and_put_back_there() {
    let bin = dir("sg-cut4-bin"); script(&bin, "claude", DOER); let (th, fork) = ("t1700005000-0", "t1700005001-1");
    let (hub, ag, _home, work) = start("sg-cut4", |w| {
        for (f, t) in [("b.kicad_pro", "{}"), ("b.kicad_pcb", "(kicad_pcb)"), ("a.txt", "one\n"), (".gitignore", ".backplane/\n")] { std::fs::write(w.join(f), t).unwrap(); } git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        let mut more = format!("{}\n", json!({"$":"SettingSet","key":format!("kicad.main.{th}"),"value":"on","at":1700005002}));
        for (i, id, who) in [(0, th, th), (1, fork, T1)] { let name = format!("w{i}"); let wt = w.join(format!(".backplane/worktrees/{name}")); git_out(w, &["worktree", "add", "-q", "-b", &name, &wt.to_string_lossy()]);
            let side = w.join(format!(".git/worktrees/{name}/backplane-undo")); std::fs::create_dir_all(side.join("o")).unwrap(); std::fs::write(wt.join("a.txt"), format!("own of {id}\n")).unwrap(); std::fs::rename(wt.join("a.txt"), side.join("o/0")).unwrap();
            std::fs::write(side.join("who"), who).unwrap(); std::fs::write(side.join("o.steps"), "{\"what\":\"Aside\",\"at\":\"a.txt\",\"k\":0,\"is\":null}\n").unwrap();
            more = format!("{}\n{more}", json!({"$":"ThreadCreated","id":id,"project":"p1","title":"W","env":"worktree","branch":name,"worktree":wt.to_string_lossy(),"provider":"claude","model":"","at":1700005000 + i})); }
        base_log(w, 1, &more) }, |_| Cli::standin(&bin)).await;
    let cut = |ev: &[Value]| { let mut v: Vec<String> = ev.iter().filter(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("Backplane was stopped in the middle of a restore: 1 file"))).map(|e| e["thread"].as_str().unwrap().to_string()).collect(); v.sort(); v };
    assert_eq!(cut(&until(&hub, 0, 20, |ev| cut(ev).len() > 1).await), [th, fork]); ag.say_cut_restores().await; assert_eq!(cut(&log_from(&hub, 0).await), [th, fork], "once");
    // the main checkout has a snapshot of this thread and work of its own: `/restore` alone is for the cut one, and leaves it
    ag.take_snapshot(th, &work.to_string_lossy()).await.unwrap(); std::fs::write(work.join("a.txt"), "main's own\n").unwrap();
    // whether the worktree has one cannot be seen: another hub is at it, or its lock may not be written. Nothing is restored, and not main instead
    let lock = work.join(".git/worktrees/w0/backplane-undo-lock"); let side = work.join(".git/worktrees/w0/backplane-undo/o/0");
    let asks = async |why: &str| { let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":th,"text":"/restore"})).await["ok"], true); let ev = log_from(&hub, from).await;
        assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "main's own\n", "{why}"); assert!(side.exists(), "{why}"); assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("Not restored: whether a restore was cut") && s.contains("No file was changed"))), "{why}: {ev:?}"); };
    { let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(&lock).unwrap(); f.try_lock().unwrap(); asks("held").await; f.unlock().unwrap(); }
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let mode = |m| std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(m)).unwrap(); mode(0o444); if std::fs::OpenOptions::new().write(true).open(&lock).is_err() { asks("read-only").await } mode(0o644); }
    // nor when the worktree's own `.git` cannot be read, or leads nowhere: git then knows no project there
    let dot = work.join(".backplane/worktrees/w0/.git"); let leads = std::fs::read(&dot).unwrap();
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let mode = |m| std::fs::set_permissions(&dot, std::fs::Permissions::from_mode(m)).unwrap(); mode(0); if std::fs::read(&dot).is_err() { asks("its .git is shut").await } mode(0o644); }
    std::fs::write(&dot, "gitdir: /nowhere/at/all\n").unwrap(); asks("its .git leads nowhere").await; std::fs::write(&dot, &leads).unwrap();
    // or when it is gone: git then takes the worktree for a part of the main checkout
    let away = work.join(".backplane/worktrees/w0/.git-away"); std::fs::rename(&dot, &away).unwrap(); assert_eq!(sn::top_of(dot.parent().unwrap().to_str().unwrap()).await.unwrap().map(|t| std::fs::canonicalize(t).unwrap()), Some(std::fs::canonicalize(&work).unwrap()));
    asks("its .git is gone").await; std::fs::rename(&away, &dot).unwrap();
    for (i, id) in [(0, th), (1, fork)] { let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":id,"text":"/restore"})).await["ok"], true);
        let ev = log_from(&hub, from).await; assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("Put back 1 file of the restore") && s.contains("this thread's worktree"))), "{ev:?}");
        assert_eq!(std::fs::read_to_string(work.join(format!(".backplane/worktrees/w{i}/a.txt"))).unwrap(), format!("own of {id}\n")); assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "main's own\n"); }
    ag.shutdown();
}

/// A thread's worktree lost its `.git`, and git takes it for a part of the main checkout: Revert, Discard, Commit and `/restore` changed main. They are
/// refused, with the folder named. A project that is a folder of its repository, and its worktree's same folder, are no such thing.
#[tokio::test(flavor = "multi_thread")] async fn a_worktree_without_its_git_never_changes_the_main_checkout() {
    let bin = dir("sg-lost-bin"); script(&bin, "claude", DOER); let (th, sub, home) = ("t1700007000-0", "t1700007001-1", "t1700007002-2");
    let (hub, ag, _home, work) = start("sg-lost", |w| {
        for (f, t) in [("a.txt", "one\n"), ("part/p.txt", "one\n"), (".gitignore", ".backplane/\n")] { std::fs::create_dir_all(w.join(f).parent().unwrap()).unwrap(); std::fs::write(w.join(f), t).unwrap(); } git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["config", "user.name", "Sam"]); git_out(w, &["config", "user.email", "person@example.com"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        let mut more = format!("{}\n", json!({"$":"ProjectCreated","id":"p2","title":"part","root":w.join("part"),"at":1700000000}));
        for (n, id, p, at) in [("w0", th, "p1", ""), ("w1", sub, "p2", "/part")] { let wt = w.join(format!(".backplane/worktrees/{n}")); git_out(w, &["worktree", "add", "-q", "-b", n, &wt.to_string_lossy()]);
            more += &format!("{}\n", json!({"$":"ThreadCreated","id":id,"project":p,"title":"W","env":"worktree","branch":n,"worktree":format!("{}{at}", wt.to_string_lossy()),"provider":"claude","model":"","at":1700007000})); }
        more += &format!("{}\n", json!({"$":"ThreadCreated","id":home,"project":"p2","title":"H","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700007000}));
        base_log(w, 1, &more) }, |_| Cli::standin(&bin)).await; crate::files::register_for_test(&hub);
    let (w0, w1) = (work.join(".backplane/worktrees/w0"), work.join(".backplane/worktrees/w1")); let read = |d: &std::path::Path, f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_default();
    // while all is well there is something to go back to, in the worktree and in main
    for d in [w0.as_path(), &*work] { crate::files::git::checkpoint_capture(&d.to_string_lossy(), th, 0).await.unwrap(); } ag.take_snapshot(th, &w0.to_string_lossy()).await.unwrap();
    std::fs::write(work.join("a.txt"), "main's own\n").unwrap(); let head = git_out(&work, &["rev-parse", "HEAD"]); let refs = git_out(&work, &["for-each-ref"]);
    std::fs::rename(w0.join(".git"), w0.join(".git-away")).unwrap();
    for (m, p) in [("git.revert", json!({"thread":th,"turn":0})), ("git.hunk", json!({"thread":th,"scope":"unstaged","action":"discard","file":"a.txt","hunk":""})), ("git.hunk", json!({"thread":th,"scope":"unstaged","action":"stage","file":"a.txt","hunk":""})),
        ("git.act", json!({"thread":th,"action":"commit","message":"m"}))] {
        let r = rpc(&hub, m, p).await; assert_eq!(r["ok"], false, "{m}: {r}"); let t = r["result"]["text"].as_str().unwrap_or(""); assert!(t.contains("has lost its own .git") && t.contains(&*w0.to_string_lossy()) && t.contains("No file was changed"), "{m}: {r}"); }
    let n = sn::snaps(&work.to_string_lossy(), th).await.last().unwrap().0;
    for t in ["/restore".to_string(), format!("/restore {n}"), "/restore revert".into()] { let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":th,"text":t})).await["ok"], true);
        assert!(log_from(&hub, from).await.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("Not restored") || s.starts_with("Nothing to restore"))), "{t}"); }
    assert_eq!((read(&work, "a.txt"), git_out(&work, &["rev-parse", "HEAD"]), git_out(&work, &["for-each-ref"]), git_out(&work, &["diff", "--cached", "--name-only"])), ("main's own\n".into(), head, refs, String::new()));
    // it has its `.git` again
    std::fs::rename(w0.join(".git-away"), w0.join(".git")).unwrap(); std::fs::write(w0.join("a.txt"), "w0's own\n").unwrap();
    let r = rpc(&hub, "git.hunk", json!({"thread":th,"scope":"unstaged","action":"discard","file":"a.txt","hunk":""})).await; assert_eq!(r["ok"], true, "{r}"); assert_eq!((read(&w0, "a.txt"), read(&work, "a.txt")), ("one\n".into(), "main's own\n".into()));
    // a folder of its repository, and the same folder of a worktree: each works where it is
    for (id, d) in [(sub, w1.as_path()), (home, &*work)] {
        std::fs::write(d.join("part/p.txt"), format!("{id}\n")).unwrap(); let r = rpc(&hub, "git.hunk", json!({"thread":id,"scope":"unstaged","action":"discard","file":"part/p.txt","hunk":""})).await; assert_eq!(r["ok"], true, "{r}"); assert_eq!(read(d, "part/p.txt"), "one\n");
        std::fs::write(d.join("part/p.txt"), format!("{id}\n")).unwrap(); let r = rpc(&hub, "git.act", json!({"thread":id,"action":"commit","message":"part"})).await; assert_eq!(r["ok"], true, "{r}"); assert_eq!(git_out(d, &["show", "HEAD:part/p.txt"]).trim(), id);
    }
    ag.shutdown();
}

/// Large deletions through KiCad's IPC succeed without refusal or approval asks (including on non-person / bot / restarted turns),
/// while git snapshots capture the pre-edit and pre-delete states so rollback is always one commit away.
#[tokio::test(flavor = "multi_thread")] async fn large_deletions_succeed_without_refusal_and_snapshot_before_delete() {
    let bin = dir("sg4-bin"); script(&bin, "claude", DOER);
    let full = board(25);
    let (hub, ag, _home, work) = start("sg-mass", |w| {
        std::fs::write(w.join("board.kicad_pcb"), &full).unwrap();
        std::fs::write(w.join("board.kicad_pro"), "{}").unwrap();
        base_log(w, 1, "")
    }, |_| Cli::standin(&bin)).await;
    turn(&hub, "route the board").await;
    let b = work.join("board.kicad_pcb").to_string_lossy().into_owned();
    let ids = |n: usize| json!({"item_ids": (0..n).collect::<Vec<_>>()});
    let c = "kiapi.common.commands.";
    let from = len(&hub).await;

    // Even after a turn ended (late guard / non-person / bot-style write), deleting a large share or 100% of items succeeds with no ask.
    ag.kicad_write_guard(T1, &b, &format!("{c}BeginCommit"), &json!({})).await.unwrap();
    ag.kicad_write_guard(T1, &b, &format!("{c}DeleteItems"), &ids(50)).await.unwrap();
    ag.kicad_write_guard(T1, &b, &format!("{c}EndCommit"), &json!({"action":"CMA_COMMIT"})).await.unwrap();
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "AskOpened")), "large deletion must not open an approval ask");

    // If uncommitted changes exist on disk after an earlier write in the same turn, a subsequent DeleteItems snapshots them before deleting.
    let mid = board(15);
    std::fs::write(work.join("board.kicad_pcb"), &mid).unwrap();
    ag.kicad_write_guard(T1, &b, &format!("{c}DeleteItems"), &ids(30)).await.unwrap();
    let g = ag.turn_guard(T1).expect("turn guard active");
    let pre_del_ref = format!("{}-pre-delete", g.reference);
    assert_eq!(
        git_out(&work, &["show", &format!("{pre_del_ref}:board.kicad_pcb")]),
        mid,
        "pre-delete snapshot must record the uncommitted work tree before DeleteItems"
    );
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "AskOpened")), "still no approval ask");
    ag.shutdown();
}

/// An agent's tools on a board of another project whose drive is gone: nobody asked that folder for the thread, and each is refused in words. The hub's two workers stay
/// free meanwhile, where the first look for the board's project file held one each.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn tools_on_another_projects_lost_board_are_refused_and_hold_no_worker() {
    use crate::files::reach::tests::{silence, WAIT};
    let bin = dir("sg-lost-bin"); script(&bin, "claude", DOER); let lost = dir("sg-lost-far"); std::fs::write(lost.join("b.kicad_pcb"), board(1)).unwrap(); std::fs::write(lost.join("b.kicad_pro"), "{}").unwrap();
    let (_hub, ag, _home, _work) = start("sg-lost", |w| base_log(w, 1, ""), |_| Cli::standin(&bin)).await;
    let quiet = silence(&lost.to_string_lossy()); let t0 = std::time::Instant::now();
    // let go after a while whatever happens: with every worker held this would hang instead of fail
    let (over, wait) = std::sync::mpsc::channel::<()>(); let guard = std::thread::spawn(move || { let _ = wait.recv_timeout(WAIT * 4); drop(quiet) });
    let pcb = lost.join("b.kicad_pcb").to_string_lossy().into_owned();
    let mut all = vec![]; for i in 0..6 { let (ag, pcb) = (ag.clone(), pcb.clone()); all.push(tokio::spawn(async move { match i % 3 {
        0 => ag.tool_kicad_edit(T1, &json!({"path": pcb, "ops": [{"delete": {"kind": "track", "net": "GND"}}]})).await.1.to_string(),
        1 => ag.tool_kicad_ipc(T1, &json!({"path": pcb, "type": "GetItems"})).await.1.to_string(),
        _ => ag.doc_gate(T1, &pcb).await.unwrap_err() } })); }
    tokio::time::sleep(Duration::from_millis(300)).await; let t1 = std::time::Instant::now();
    tokio::spawn(async {}).await.unwrap(); assert!(t1.elapsed() < Duration::from_secs(1) && t0.elapsed() < WAIT, "the hub has a worker left: {:?}", t0.elapsed());
    for a in all { let said = a.await.unwrap(); assert!(said.contains("does not answer"), "{said}") } assert!(t0.elapsed() < WAIT * 2, "{:?}", t0.elapsed());
    drop(over); guard.join().unwrap(); ag.shutdown();
}
/// A project opened through a link, in a folder that needs a second for a look, and the person's KiCad has it open under its real name: an agent's very first write by
/// the link's path goes into that KiCad, and a write of the file itself is refused for the person's unsaved work there. Neither goes around it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn the_first_write_through_a_slow_link_finds_the_persons_kicad() {
    use crate::files::{kicad::embed, reach::tests::silence};
    let bin = dir("sg-link-bin"); script(&bin, "claude", DOER); let links = dir("sg-link-links"); let (link, other) = (links.join("p"), links.join("q"));
    let full = board(20); let (l1, l2) = (link.clone(), other.clone());
    let (_hub, ag, _home, work) = start("sg-link", |w| {
        std::fs::write(w.join("board.kicad_pcb"), &full).unwrap(); std::fs::write(w.join("board.kicad_pro"), "{}").unwrap();
        for l in [&l1, &l2] { std::os::unix::fs::symlink(w, l).unwrap() }
        base_log(&l1, 1, "")
    }, |_| Cli::standin(&bin)).await;
    let real = std::fs::canonicalize(&work).unwrap(); let pro = real.join("board.kicad_pro").to_string_lossy().into_owned();
    let (_route, mut rx) = embed::register_stand_in_route(&pro);
    let dir_s = link.to_string_lossy().into_owned(); // (it names the document as it was opened, by the link; the hub keeps the route under the real name)
    let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new())); let a2 = asked.clone();
    tokio::spawn(async move { while let Some((ty, msg, reply)) = rx.recv().await {
        let short = ty.rsplit('.').next().unwrap_or(&ty).to_string(); a2.lock().unwrap().push(short.clone());
        let _ = reply.send(match short.as_str() {
            "GetOpenDocuments" => json!({"ok": true, "message": {"documents": [{"type": "DOCTYPE_PCB", "board_filename": "board.kicad_pcb", "project": {"name": "board", "path": dir_s}}]}}),
            "GetItems" => json!({"ok": true, "message": {"items": [{"id": {"value": "t0"}, "start": {"x_nm": "0", "y_nm": "0"}, "end": {"x_nm": "1000000", "y_nm": "0"}, "width": {"value_nm": "200000"}, "layer": "BL_F_Cu", "net": {"name": "GND"}}]}}),
            "BeginCommit" => json!({"ok": true, "message": {"id": {"value": "c1"}}}),
            "DeleteItems" => json!({"ok": true, "message": {"deleted_items": msg["item_ids"].as_array().cloned().unwrap_or_default().into_iter().map(|id| json!({"id": id, "status": "IDS_OK"})).collect::<Vec<_>>()}}),
            "GetDocumentModifiedState" => json!({"ok": true, "message": {"state": "DMS_MODIFIED"}}),
            _ => json!({"ok": true, "message": {}}) });
    } });
    // a second for the look at the name, then the answer; the folder itself answers at once, or that wait alone would have the name ready in time
    let slow = |l: &std::path::Path| { let quiet = silence(&l.join("board.kicad_pro").to_string_lossy()); std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(1)); drop(quiet) }) };
    let pcb = link.join("board.kicad_pcb").to_string_lossy().into_owned(); let one = slow(&link);
    let (_, res) = ag.tool_kicad_edit(T1, &json!({"path": pcb, "ops": [{"delete": {"kind": "track", "net": "GND"}}], "check": false, "show": false})).await; one.join().unwrap();
    let seen = asked.lock().unwrap().clone(); assert!(seen.iter().any(|s| s == "DeleteItems"), "the edit is made in the open KiCad: {seen:?} {res}");
    assert_eq!(std::fs::read_to_string(work.join("board.kicad_pcb")).unwrap(), full, "the file is KiCad's to write");
    // the file itself, by a second link never seen before
    embed::set_unsaved_docs_for_test(&pro, vec!["board.kicad_pcb".into()]); let two = slow(&other);
    let e = ag.doc_gate(T1, &other.join("board.kicad_pcb").to_string_lossy()).await; two.join().unwrap(); embed::set_unsaved_docs_for_test(&pro, vec![]);
    assert!(e.as_ref().is_err_and(|e| e.contains("unsaved edits of board.kicad_pcb")), "{e:?}");
    ag.shutdown();
}
/// The Desktop's editor cannot listen where something else is, so nobody can ask it for unsaved edits: an agent's write stops, with the reason,
/// and the file stays as it is. On a Mac this runs as the hub does there, without XDG_RUNTIME_DIR.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn an_editor_that_cannot_be_asked_keeps_agents_from_the_files() {
    use crate::files::kicad::embed;
    let bin = dir("sg-ask-bin"); script(&bin, "claude", DOER); let full = board(20); let f2 = full.clone();
    let (_hub, ag, _home, work) = start("sg-ask", move |w| {
        std::fs::write(w.join("board.kicad_pcb"), &f2).unwrap(); std::fs::write(w.join("board.kicad_pro"), "{}").unwrap(); base_log(w, 1, "")
    }, |_| Cli::standin(&bin)).await;
    let real = std::fs::canonicalize(&work).unwrap(); let (pro, pcb) = (real.join("board.kicad_pro").to_string_lossy().into_owned(), real.join("board.kicad_pcb").to_string_lossy().into_owned());
    // (a Linux session without the folder has no such editor at all)
    let Some(sock) = embed::editor_socket_for_test(&pro) else { assert!(!cfg!(target_os = "macos"), "a Mac always has the folder"); return ag.shutdown() };
    assert!(embed::cannot_ask(&pro).is_none(), "no editor: agents write");
    struct Gone(std::path::PathBuf); impl Drop for Gone { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
    std::fs::write(&sock, "").unwrap(); let _gone = Gone(sock);
    let e = ag.doc_gate(T1, &pcb).await; assert!(e.as_ref().is_err_and(|e| e.contains("Nothing was changed") && e.contains("unsaved edits")), "{e:?}");
    let (ok, res) = ag.tool_kicad_edit(T1, &json!({"path": pcb, "ops": [{"delete": {"kind": "track", "net": "GND"}}], "check": false, "show": false})).await;
    assert!(!ok && res.to_string().contains("cannot tell whether the person has unsaved edits"), "{res}");
    assert_eq!(std::fs::read_to_string(work.join("board.kicad_pcb")).unwrap(), full);
    ag.shutdown();
}
/// End-to-end `kicad_edit` full rip-up / large deletion: succeeds without refusal, records a pre-edit git snapshot before deleting,
/// commits the post-save board to main via `commit_design`, and leaves rollback one git commit away.
#[tokio::test(flavor = "multi_thread")] async fn kicad_edit_large_deletion_succeeds_and_commits_pre_and_post_edit_snapshots() {
    let bin = dir("sg4-kedit-bin"); script(&bin, "claude", DOER);
    let full = board(25);
    let reduced = "(kicad_pcb (version 20241229)\n (net 0 \"\")\n)\n".to_string();
    let (hub, ag, _home, work) = start("sg-kedit-del", |w| {
        std::fs::write(w.join("board.kicad_pcb"), &full).unwrap();
        std::fs::write(w.join("board.kicad_pro"), "{}").unwrap();
        base_log(w, 1, "")
    }, |_| Cli::standin(&bin)).await;
    // Run one normal turn so the project is initialized as a git repo (Backplane-owned) with an initial snapshot.
    turn(&hub, "prepare the board").await;
    // Snapshots supply their own identity. The save's design commit needs one in this repository even when the runner has none.
    assert!(work.join(".git").is_dir(), "the turn made the fixture's repository");
    git_out(&work, &["config", "--local", "user.name", "t"]);
    git_out(&work, &["config", "--local", "user.email", "t@t"]);
    // Simulate a dirty uncommitted edit on disk before a large kicad_edit deletion on a non-person / late-guarded turn.
    let pre_edit_board = board(20);
    std::fs::write(work.join("board.kicad_pcb"), &pre_edit_board).unwrap();

    let pro = work.join("board.kicad_pro").to_string_lossy().into_owned();
    let pcb = work.join("board.kicad_pcb").to_string_lossy().into_owned();
    let dir_s = work.to_string_lossy().into_owned();
    let (_route_guard, mut rx) = crate::files::kicad::embed::register_stand_in_route(&pro);
    let pcb_save = pcb.clone();
    let reduced_save = reduced.clone();
    let server = tokio::spawn(async move {
        let mut deleted_count = 0usize;
        while let Some((ty, msg, reply)) = rx.recv().await {
            let short = ty.rsplit('.').next().unwrap_or(&ty);
            let resp = match short {
                "GetOpenDocuments" => json!({"ok": true, "message": {"documents": [{"type": "DOCTYPE_PCB", "board_filename": "board.kicad_pcb", "project": {"name": "board", "path": dir_s}}]}}),
                "GetItems" => {
                    let tracks: Vec<Value> = (0..20).map(|i| json!({
                        "id": {"value": format!("t{i}")},
                        "start": {"x_nm": "0", "y_nm": "0"},
                        "end": {"x_nm": "1000000", "y_nm": "0"},
                        "width": {"value_nm": "200000"},
                        "layer": "BL_F_Cu",
                        "net": {"name": "GND"}
                    })).collect();
                    json!({"ok": true, "message": {"items": tracks}})
                }
                "BeginCommit" => json!({"ok": true, "message": {"id": {"value": "c1"}}}),
                "DeleteItems" => {
                    let ids = msg["item_ids"].as_array().cloned().unwrap_or_default();
                    deleted_count += ids.len();
                    let out: Vec<Value> = ids.into_iter().map(|id| json!({"id": id, "status": "IDS_OK"})).collect();
                    json!({"ok": true, "message": {"deleted_items": out}})
                }
                "EndCommit" => json!({"ok": true, "message": {}}),
                "GetDocumentModifiedState" => json!({"ok": true, "message": {"state": "DMS_MODIFIED"}}),
                "GetChanges" => json!({"ok": true, "message": {"changes": [{"description": "Delete", "actor": "agent:t1"}]}}),
                "SaveDocument" => {
                    std::fs::write(&pcb_save, &reduced_save).unwrap();
                    json!({"ok": true, "message": {}})
                }
                _ => json!({"ok": true, "message": {}}),
            };
            let _ = reply.send(resp);
        }
        deleted_count
    });

    let from = len(&hub).await;
    let (ok, res) = ag.tool_kicad_edit(T1, &json!({
        "path": pcb,
        "ops": [{"delete": {"kind": "track", "net": "GND"}}],
        "check": false,
        "show": false
    })).await;
    assert!(ok, "large kicad_edit deletion must succeed without refusal: {res}");
    assert_eq!(res["results"][0]["deleted"], 20, "{res}");
    assert_eq!(res["saved"], pcb, "{res}");
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "AskOpened")), "kicad_edit large deletion must not open an approval ask");

    // Verify git history: HEAD is the post-save design commit with the reduced board, and HEAD~1 is the pre-edit snapshot with the 20-part board.
    assert_eq!(std::fs::read_to_string(&pcb).unwrap(), reduced);
    assert_eq!(git_out(&work, &["show", "HEAD:board.kicad_pcb"]), reduced, "HEAD holds the saved post-delete board");
    assert_eq!(git_out(&work, &["show", "HEAD~1:board.kicad_pcb"]), pre_edit_board, "HEAD~1 holds the pre-edit snapshot for one-commit rollback");
    assert!(git_out(&work, &["log", "-1", "--format=%s"]).starts_with("design:"), "post-save commit is a design commit");
    assert_eq!(git_out(&work, &["log", "-1", "--format=%(trailers:key=Backplane-Recorded,valueonly)"]).trim(), "save", "SaveDocument made the design commit");
    assert_eq!(git_out(&work, &["log", "-1", "--format=%an", "HEAD~1"]).trim(), "Backplane", "the pre-edit snapshot keeps its own identity");
    assert_eq!(git_out(&work, &["status", "--porcelain"]), "", "worktree is clean after pre-edit snapshot and post-save design commit");

    drop(_route_guard);
    assert_eq!(server.await.unwrap(), 20);
    ag.shutdown();
}

/// #1233, #1246, #1163: a slow snapshot (here the repository's lock is held, so it cannot finish) holds the agent back, so nothing the agent's own tools
/// write (the stand-in writes a.txt directly, as Claude's Edit or a shell `sed -i` does) can be in the snapshot; the thread says it is waiting;
/// and /restore brings the pre-turn content back.
#[tokio::test(flavor = "multi_thread")] async fn a_slow_snapshot_holds_the_agent_back_and_restore_brings_back_the_pre_turn_content() {
    let bin = dir("sg-slow-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-slow", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap();
        git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        base_log(w, 1, "") }, |_| Cli::standin(&bin)).await;
    let top = sn::top_of(&work.to_string_lossy()).await.unwrap().unwrap();
    let lock = sn::repo_lock(&top).await;
    let from = len(&hub).await;
    let h2 = hub.clone();
    let send = tokio::spawn(async move { rpc(&h2, "turn.start", json!({"thread":T1,"text":"please edit the notes"})).await });
    let says = |ev: &[Value]| ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("Taking a snapshot of the project")));
    until(&hub, from, 60, says).await; // on a slow disk the message alone takes a while to reach the log, and the snapshot starts after it
    tokio::time::sleep(Duration::from_millis(1500)).await; // time for an agent that is not held back to write
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "one\n", "the agent has not run");
    assert!(!work.join("new.txt").exists());
    let ev = log_from(&hub, from).await;
    assert!(says(&ev), "said: {ev:?}");
    assert!(!ev.iter().any(|e| turn_is(e, "completed")), "the turn waits for its snapshot");
    drop(lock);
    assert_eq!(send.await.unwrap()["ok"], true);
    until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert_eq!(git_out(&work, &["show", &format!("{}:a.txt", sn::snap_ref(T1, 1))]), "one\n", "the snapshot is of the state before the agent wrote");
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "agent\n");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"/restore"})).await["ok"], true);
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "one\n", "restored to the pre-turn content");
    ag.shutdown();
}

/// A stand-in claude that writes every input line to seen.log and holds a turn whose message says `hold` until the file `go` exists.
const HOLDER: &str = r#"#!/bin/sh
sid="h-$$"
while IFS= read -r line; do
  printf '%s\n' "$line" >> seen.log
  case "$line" in *'"type":"user"'*)
    case "$line" in *hold*) i=0; while [ ! -e go ] && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done ;; esac
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"'"$sid"'","cwd":"/tmp","tools":["Bash"],"model":"fake","permissionMode":"default"}'
    printf '%s\n' '{"type":"assistant","message":{"id":"m'"$$"'","role":"assistant","content":[{"type":"text","text":"ok"}]},"session_id":"'"$sid"'"}'
    printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"'"$sid"'","modelUsage":{"fake":{"contextWindow":200000}}}' ;;
  esac
done
"#;

/// A full disk: "Allow edits" and "Read-only again" that could not be kept are refused, and the running turn and the next one stay as they were.
#[tokio::test(flavor = "multi_thread")] async fn a_review_switch_the_log_did_not_take_is_refused_and_switches_nothing() {
    use crate::agents::snapguard as sg;
    let bin = dir("sgfull-bin"); script(&bin, "claude", HOLDER);
    let (hub, ag, _home, work) = start("sg-full", |w| { std::fs::write(w.join("board.kicad_pcb"), board(20)).unwrap(); std::fs::write(w.join("board.kicad_pro"), "{}").unwrap(); base_log(w, 1, "") }, |_| Cli::standin(&bin)).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"review the board, hold"})).await["ok"], true); wait_file(&work.join("seen.log")).await;
    let b = work.join("board.kicad_pcb").to_string_lossy().into_owned(); assert!(ag.write_guard(T1, &b).await.is_err());
    for on in [false, true] { // first Allow edits, then Read-only again
        let from = len(&hub).await; hub.fail_writes.store(true, Relaxed); let r = rpc(&hub, "thread.review", json!({"thread":T1,"on":on})).await; hub.fail_writes.store(false, Relaxed);
        assert_eq!((r["ok"].as_bool(), r["error"].as_str()), (Some(false), Some(NOT_STORED)), "{r}"); tokio::time::sleep(Duration::from_millis(200)).await; // (what the turn's own start still writes meanwhile, as the design's first state, is none of this)
        let more = log_from(&hub, from).await; let of = |e: &Value| { let s = e.to_string(); s.contains(&sg::review_key(T1)) || s.contains("review mode") || s.contains("Review mode") }; assert!(!more.iter().any(of), "nothing is said of a switch: {more:?}");
        assert_eq!((ag.write_guard(T1, &b).await.is_err(), ag.world().await.setting(&sg::review_key(T1)) == "1"), (!on, !on), "on: {on}: as before, now and in the next turn");
        let after = len(&hub).await;
        assert_eq!(rpc(&hub, "thread.review", json!({"thread":T1,"on":on})).await["ok"], true);
        assert_eq!((ag.write_guard(T1, &b).await.is_err(), ag.world().await.setting(&sg::review_key(T1)) == "1"), (on, on), "on: {on}: pressed again");
        // Wait for the spawned `ride_note` from this switch to commit before the next iteration's `fail_writes` / `log_from` window.
        let told = until(&hub, after, 10, |ev| ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "ride")).await;
        assert!(told.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "ride"), "on: {on}: ride note delivered: {told:?}");
    }
    ag.shutdown();
}
/// #1305: a review's turn refuses a write; the person presses Allow edits (`thread.review {on:false}`) and the SAME write in the SAME turn goes
/// through. The switch is logged, the bar's state is the setting, the agent is told at the review's start and at the switch, and the turn's end
/// opens no "a review changed design files" ask. Read-only again switches it back on, at once too.
#[tokio::test(flavor = "multi_thread")] async fn issue_1305_review_mode_switched_off_lets_the_running_turns_write_through() {
    use crate::agents::snapguard as sg;
    let bin = dir("sg1305-bin"); script(&bin, "claude", HOLDER);
    let (hub, ag, _home, work) = start("sg-1305", |w| { std::fs::write(w.join("board.kicad_pcb"), board(20)).unwrap(); std::fs::write(w.join("board.kicad_pro"), "{}").unwrap(); base_log(w, 1, "") }, |_| Cli::standin(&bin)).await;
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"review the board, hold"})).await["ok"], true);
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with(sg::REVIEW_WHY)))).await;
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == sg::review_key(T1) && e["value"] == "1"), "review mode on: {ev:?}");
    assert_eq!(crate::agents::review_mode::bar(&ag.world().await.setting(&sg::review_key(T1)))["button"], "Allow edits", "the bar the thread shows");
    wait_file(&work.join("seen.log")).await;
    let b = work.join("board.kicad_pcb").to_string_lossy().into_owned();
    let del = json!({"item_ids":[1]});
    let why = ag.write_guard(T1, &b).await.unwrap_err();
    assert!(why.contains("review mode") && why.contains("switch review mode off"), "the refusal says the person can lift it: {why}");
    assert!(ag.kicad_write_guard(T1, &b, "kiapi.common.commands.DeleteItems", &del).await.is_err());
    // the person's press
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "thread.review", json!({"thread":T1,"on":false})).await["ok"], true);
    assert_eq!(ag.world().await.threads[T1].turn, "running", "the same turn");
    ag.write_guard(T1, &b).await.expect("the same write, allowed now");
    ag.kicad_write_guard(T1, &b, "kiapi.common.commands.DeleteItems", &del).await.expect("and through KiCad");
    let ev = log_from(&hub, from).await;
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == sg::review_key(T1) && e["value"] == "0"), "{ev:?}");
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("You switched review mode off"))), "logged: {ev:?}");
    assert_eq!(crate::agents::review_mode::bar(&ag.world().await.setting(&sg::review_key(T1)))["button"], "Read-only again");
    // and back on, at once
    assert_eq!(rpc(&hub, "thread.review", json!({"thread":T1,"on":true})).await["ok"], true);
    assert!(ag.write_guard(T1, &b).await.is_err(), "read-only again");
    assert_eq!(rpc(&hub, "thread.review", json!({"thread":T1,"on":false})).await["ok"], true);
    // the turn ends: the agent heard of each switch
    let from = len(&hub).await;
    std::fs::write(work.join("go"), "").unwrap();
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    let end = Instant::now() + Duration::from_secs(20);
    let seen = loop { let s = std::fs::read_to_string(work.join("seen.log")).unwrap_or_default(); if s.matches("switched review mode").count() >= 3 || Instant::now() > end { break s } tokio::time::sleep(Duration::from_millis(50)).await };
    assert!(seen.contains("This request looked like a review"), "told at the start: {seen}");
    assert!(seen.contains("The person switched review mode off") && seen.contains("The person switched review mode on"), "told at each switch: {seen}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!log_from(&hub, 0).await.iter().any(|e| is(e, "AskOpened") && e["detail"].as_str().is_some_and(|d| d.contains("was a review"))), "no review-changed ask for a turn the person let edit");
    // the next message decides afresh: the bar goes
    turn(&hub, "thanks").await;
    assert_eq!(ag.world().await.setting(&sg::review_key(T1)), "");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn write_guard_bounds_stalled_snapshot_so_begin_commit_never_hangs() {
    let bin = dir("sg-wg-bin"); script(&bin, "claude", HOLDER);
    let (hub, ag, _home, work) = start("sg-wg-tmo", |w| {
        std::fs::write(w.join("board.kicad_pcb"), board(10)).unwrap();
        std::fs::write(w.join("board.kicad_pro"), "{}").unwrap();
        base_log(w, 1, "")
    }, |_| Cli::standin(&bin)).await;
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"edit the board, hold"})).await["ok"], true);
    wait_file(&work.join("seen.log")).await;
    let top = sn::top_of(&work.to_string_lossy()).await.unwrap().unwrap();
    let b = work.join("board.kicad_pcb").to_string_lossy().into_owned();
    let lock = sn::repo_lock(&top).await;
    let t0 = Instant::now();
    let err = ag.write_guard_within(T1, &b, Duration::from_millis(250)).await.unwrap_err();
    assert!(t0.elapsed() < Duration::from_secs(3), "write_guard_within must bound stalled snapshot, took {:?}", t0.elapsed());
    assert!(err.contains("timed out"), "unexpected error: {err}");
    assert!(!ag.turn_guard(T1).unwrap().wrote, "wrote flag must stay false after timed-out write_guard");
    drop(lock);
    ag.write_guard_within(T1, &b, Duration::from_secs(10)).await.expect("write_guard succeeds once lock is released");
    assert!(ag.turn_guard(T1).unwrap().wrote);
    std::fs::write(work.join("go"), "").unwrap();
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn await_detached_keeps_repo_lock_held_until_in_flight_work_finishes() {
    let top = crate::plat::tmp::short_dir_str("sg-lock");
    let top_s = top.to_string();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    let release = Arc::new(tokio::sync::Notify::new());
    let release_task = release.clone();
    // Acquire repo_lock inside the detached future and hold it past the caller timeout.
    let res = Agents::await_detached(Duration::from_millis(80), async move {
        let _guard = sn::repo_lock(&top_s).await;
        let _ = done_tx.send(());
        release_task.notified().await;
    }).await;
    assert!(res.is_err(), "caller must time out cleanly");
    done_rx.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(80), sn::repo_lock(&top)).await.is_err(),
        "repo_lock must stay held by the in-flight detached task after caller timeout"
    );
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(2), sn::repo_lock(&top))
        .await
        .expect("repo_lock must become available once in-flight task finishes");
}

#[tokio::test(flavor = "multi_thread")] async fn timed_out_late_guard_never_overwrites_next_turns_guard() {
    let bin = dir("sg-late-bin"); script(&bin, "claude", HOLDER);
    let (hub, ag, _home, work) = start("sg-late-tmo", |w| {
        std::fs::write(w.join("board.kicad_pcb"), board(5)).unwrap();
        std::fs::write(w.join("board.kicad_pro"), "{}").unwrap();
        base_log(w, 1, "")
    }, |_| Cli::standin(&bin)).await;
    // Start & finish turn 1 quickly so repo exists.
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"hello"})).await["ok"], true);
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "setup turn did not complete: {ev:?}");
    assert!(ag.turn_guard(T1).is_none());

    // Hold repo_lock so the late-guard path (`None` turn_guard) times out while its detached task awaits the lock.
    let top = sn::top_of(&work.to_string_lossy()).await.unwrap().unwrap();
    let lock = sn::repo_lock(&top).await;
    let b = work.join("board.kicad_pcb").to_string_lossy().into_owned();
    let (done, mut finished) = tokio::sync::mpsc::unbounded_channel();
    let err = super::super::snapguard::DETACHED_DONE
        .scope(done, ag.write_guard_within(T1, &b, Duration::from_millis(120))).await.unwrap_err();
    assert!(err.contains("timed out"), "{err}");
    assert!(ag.turn_guard(T1).is_none(), "a timeout must not install a guard");
    assert!(finished.is_empty(), "the detached snapshot must still be blocked");

    // Install a newer turn's guard, then release lock so the stale detached snapshot completes.
    let sentinel = super::super::snapguard::TurnGuard { top: top.clone(), turn: 99, reference: "refs/backplane/new-turn".into(), review: true, wrote: false, ..Default::default() };
    ag.turn_guards.lock().unwrap().insert(T1.into(), sentinel.clone());
    drop(lock);
    tokio::time::timeout(Duration::from_secs(30), finished.recv()).await
        .expect("detached snapshot stalled after lock release").expect("detached task stopped");
    assert_eq!(sn::snaps(&top, T1).await.last().map(|s| s.0), Some(2), "the late snapshot succeeded");
    let after = ag.turn_guard(T1).expect("the next turn's guard must still be present");
    assert_eq!(after.turn, 99, "late timed-out guard must never overwrite next turn's turn number");
    assert_eq!(after.reference, "refs/backplane/new-turn");
    assert!(!after.wrote && after.review);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn delayed_design_turn_end_leaves_the_next_turns_guard_in_place() {
    let bin = dir("sg-end-bin");
    let (_hub, ag, _home, _work) = start("sg-end", |w| base_log(w, 1, ""), |_| Cli::standin(&bin)).await;
    // jobs_end already took the old guard. Its background design cleanup can run after the next turn starts.
    let cleanup = ag.design_turn_end(T1);
    let next = super::super::snapguard::TurnGuard { turn: 2, review: true, ..Default::default() };
    ag.turn_guards.lock().unwrap().insert(T1.into(), next);
    cleanup.await;
    let after = ag.turn_guard(T1).expect("the old turn's cleanup took the next turn's guard");
    assert_eq!(after.turn, 2);
    assert!(after.review && !after.wrote);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn stalled_pre_turn_snapshot_times_out_cleanly_without_leaving_thread_stuck() {
    let bin = dir("sg-turn-tmo-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-turn-tmo", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap();
        git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        base_log(w, 1, "")
    }, |_| Cli::standin(&bin)).await;
    hub.commit(&json!({"$":"SettingSet","key":"snap.timeout.ms","value":"250","at":1700000002})).await.unwrap();

    let top = sn::top_of(&work.to_string_lossy()).await.unwrap().unwrap();
    let lock = sn::repo_lock(&top).await;
    let from = len(&hub).await;

    // turn.start answers promptly once events are durable, rather than blocking on the stalled snapshot.
    let t0 = Instant::now();
    let reply = tokio::time::timeout(Duration::from_secs(2), rpc(&hub, "turn.start", json!({"thread":T1,"text":"please edit the notes"})))
        .await
        .expect("turn.start must not block on stalled pre-turn snapshot");
    assert_eq!(reply["ok"], true);
    assert!(t0.elapsed() < Duration::from_secs(2));

    // Pre-turn snapshot times out cleanly -> turn transitions to failed instead of sitting at "running" forever.
    let ev = until(&hub, from, 5, |ev| ev.iter().any(|e| turn_is(e, "failed"))).await;
    assert!(
        ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.contains("pre-turn git snapshot timed out"))),
        "expected timeout ActivityLogged, got: {ev:?}"
    );
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "one\n", "agent must not have run without a snapshot");

    // Once the lock clears and timeout is restored, a retry succeeds normally.
    drop(lock);
    tokio::time::sleep(Duration::from_millis(300)).await;
    hub.commit(&json!({"$":"SettingSet","key":"snap.timeout.ms","value":"","at":1700000003})).await.unwrap();
    let ev2 = turn(&hub, "please edit the notes").await;
    assert!(ev2.iter().any(|e| turn_is(e, "completed")), "retry after lock release should succeed: {ev2:?}");
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "agent\n");
    ag.shutdown();
}

/// How often `last_object` looked at `name`'s repository (the lock is let go before anything is asserted: a failed test must not take others with it).
fn looked_at(name: &str) -> usize { sn::LOOKED.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|r| r.contains(name) || name.contains(r.as_str())).count() }

/// `last_object` costs a few hundred looks at the disk: a turn whose snapshot is quick, as nearly every one is, does without.
#[tokio::test(flavor = "multi_thread")] async fn a_quick_snapshot_does_not_look_at_gits_objects() {
    let bin = dir("sg-turn-quick-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-turn-quick", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap();
        git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        base_log(w, 1, "")
    }, |_| Cli::standin(&bin)).await;
    hub.commit(&json!({"$":"SettingSet","key":"snap.timeout.ms","value":"240000","at":1700000002})).await.unwrap(); // (looks after 5 s)
    let ev = turn(&hub, "please edit the notes").await; assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    let name = work.to_string_lossy().into_owned(); assert_eq!(looked_at(&name), 0);
    ag.shutdown();
}

/// The first snapshot of many new files takes longer than the limit on a slow disk, and git writes all the while: the turn waits for it.
#[tokio::test(flavor = "multi_thread")] async fn a_slow_pre_turn_snapshot_that_gets_on_is_waited_for() {
    // the snapshot itself, once git lets go, has one limit to finish in: on Windows with every core busy that has taken more than 3 s. And a computer that lets this test rest
    // for a whole limit looks like a git that writes nothing (1 Jan, a busy build box, at 600 ms)
    let (limit, objects_made) = if cfg!(windows) { ("8000", 320) } else { ("1500", 60) };
    let bin = dir("sg-turn-slow-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-turn-slow", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap();
        git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        base_log(w, 1, "")
    }, |_| Cli::standin(&bin)).await;
    hub.commit(&json!({"$":"SettingSet","key":"snap.timeout.ms","value":limit,"at":1700000002})).await.unwrap();
    let top = sn::top_of(&work.to_string_lossy()).await.unwrap().unwrap();
    let lock = sn::repo_lock(&top).await; let objects = work.join(".git/objects");
    // as `git add` does: an object every 50 ms. For two limits the snapshot cannot begin; then it can, and the objects go on until the turn has ended (on a busy computer
    // the snapshot's own git needs longer than one limit before it writes its first)
    let (ended, mut lock) = (Arc::new(std::sync::atomic::AtomicBool::new(false)), Some(lock)); let done = ended.clone();
    let git = tokio::spawn(async move {
        let mut i = 0;
        while !done.load(std::sync::atomic::Ordering::Relaxed) { std::fs::create_dir_all(objects.join(format!("{:02x}", i % 7))).unwrap(); std::fs::write(objects.join(format!("{:02x}/made{i}", i % 7)), "x").unwrap(); tokio::time::sleep(Duration::from_millis(50)).await; i += 1; if i == objects_made { lock = None } }
        drop(lock);
    });
    let ev = turn(&hub, "please edit the notes").await; ended.store(true, std::sync::atomic::Ordering::Relaxed); git.await.unwrap();
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}"); assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "agent\n");
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.starts_with("Still taking the snapshot after"))), "the person hears that it goes on: {ev:?}");
    let name = work.to_string_lossy().into_owned(); assert!(looked_at(&name) > 0, "the count the quick one's test relies on");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn interrupt_cancels_waiting_pre_turn_snapshot_without_timing_out() {
    let bin = dir("sg-turn-int-bin"); script(&bin, "claude", DOER);
    let (hub, ag, _home, work) = start("sg-turn-int", |w| {
        std::fs::write(w.join("a.txt"), "one\n").unwrap();
        git_out(w, &["init", "-q", "-b", "main"]); git_out(w, &["add", "."]); git_out(w, &["commit", "-qm", "mine"]);
        base_log(w, 1, "")
    }, |_| Cli::standin(&bin)).await;

    let top = sn::top_of(&work.to_string_lossy()).await.unwrap().unwrap();
    let lock = sn::repo_lock(&top).await;
    let from = len(&hub).await;

    let reply = tokio::time::timeout(Duration::from_secs(2), rpc(&hub, "turn.start", json!({"thread":T1,"text":"please edit the notes"})))
        .await
        .expect("turn.start must answer promptly while snapshot waits");
    assert_eq!(reply["ok"], true);
    tokio::time::sleep(Duration::from_millis(150)).await;

    // Interrupt / Stop must cancel the pre-turn snapshot wait promptly instead of timing out behind the actor.
    tokio::time::timeout(Duration::from_secs(3), ag.interrupt(T1))
        .await
        .expect("interrupt must not time out while pre-turn snapshot is waiting")
        .unwrap();
    let ev = until(&hub, from, 5, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await;
    assert!(!ev.iter().any(|e| turn_is(e, "completed")), "interrupted turn must not complete: {ev:?}");
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "one\n", "agent must not have run after interrupt");

    drop(lock);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "one\n", "dropping lock after interrupt must not start the cancelled turn");
    let ev2 = turn(&hub, "please edit the notes").await;
    assert!(ev2.iter().any(|e| turn_is(e, "completed")), "subsequent turn should succeed: {ev2:?}");
    ag.shutdown();
}

#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn r152_reset_during_turn_allows_queue_and_routine_but_not_a_later_swap() {
    let bin = dir("reset-bin");
    let (hub, ag, _home, work) = start("reset", |w| {
        git_out(w, &["init","-q"]);
        git_out(w, &["commit","--allow-empty","-qm","first"]);
        base_log(w, 1, "")
    }, |w| {
        let reset = format!(r#"    if [ ! -e "{0}/.reset" ]; then
      cd "{0}" && mv .git .reset && git init -q && git -c user.name=t -c user.email=t@t commit --allow-empty -qm reset || exit 1
    fi
    case "$line" in *edit*"#, w.display());
        script(&bin, "claude", &DOER.replace("    case \"$line\" in *edit*", &reset));
        Cli::standin(&bin)
    }).await;
    crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone())));
    assert!(turn(&hub, "start over").await.iter().any(|e| turn_is(e, "completed")));
    assert_eq!(git_out(&work, &["log","-1","--format=%s"]).trim(), "reset");
    let from = len(&hub).await;
    hub.commit(&json!({"$":"TurnQueued","thread":T1,"msg":"next","text":"next","at":5})).await.unwrap();
    assert_eq!(rpc(&hub,"queue.resume",json!({"thread":T1})).await["ok"], true);
    let done = |ev: &[Value]| ev.iter().any(|e| turn_is(e, "completed"));
    assert!(done(&until(&hub, from, 15, done).await));
    let from = len(&hub).await;
    ag.deliver(T1, "routine", "routine", None, vec![]).await.unwrap();
    assert!(done(&until(&hub, from, 15, done).await));
    std::fs::rename(work.join(".git"), work.join(".previous")).unwrap();
    git_out(&work, &["init","-q"]);
    git_out(&work, &["commit","--allow-empty","-qm","other"]);
    hub.commit(&json!({"$":"TurnQueued","thread":T1,"msg":"waiting","text":"waiting","at":6})).await.unwrap();
    let from = len(&hub).await;
    assert!(ag.start_queued(T1, "waiting").await.unwrap_err().contains("different Git history"));
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "QueueTaken")));
    assert!(ag.deliver(T1, "later", "later", None, vec![]).await.unwrap_err().contains("different Git history"));
    ag.shutdown();
}
