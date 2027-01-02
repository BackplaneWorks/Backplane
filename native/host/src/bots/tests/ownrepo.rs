//! A bot's folder is a repository, and so is the folder of each thread of its own inside it: what the bot's chat does with git (Changes, Review,
//! Commit, Discard, Revert) works, and neither shows, takes in nor touches anything under `threads/`.
use super::*;
use crate::bots::own::{make, THREADS};
use std::{collections::BTreeMap, path::{Path, PathBuf}};

fn git(d: &Path, a: &[&str]) -> String {
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, "git").args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(a).current_dir(d).output().unwrap();
    assert!(o.status.success(), "git {a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).into_owned()
}
/// Every file under `d` with its bytes, the threads' own `.git` too: one that is gone or changed shows.
fn all(d: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let (mut m, mut todo) = (BTreeMap::new(), vec![d.to_path_buf()]);
    while let Some(p) = todo.pop() { for e in std::fs::read_dir(&p).unwrap().flatten() { let p = e.path(); if p.is_dir() { todo.push(p) } else { m.insert(p.clone(), std::fs::read(&p).unwrap()); } } }
    m
}
/// A bot on a hub with the git calls, its chat and its folder, which has one commit.
async fn with_bot(name: &str) -> (crate::hub::TestHub, Arc<Bots>, String, String, PathBuf) {
    let (hub, bots, _) = start(name, "").await; crate::files::register_for_test(&hub);
    let b = bot(&hub, "bo").await; let chat = bots.world().await.bot(&b).unwrap().thread.clone(); let d = super::super::relocate::root(&hub.cfg.home).join(&b);
    for (k, v) in [("user.name", "t"), ("user.email", "t@example.com"), ("core.autocrlf", "false")] { git(&d, &["config", k, v]); }
    std::fs::write(d.join("notes.md"), "one\n").unwrap(); git(&d, &["add", "notes.md"]); git(&d, &["commit", "-qm", "notes"]);
    (hub, bots, b, chat, d)
}
/// Work in a thread's folder: a file, and with `commit` a commit of it.
fn work(d: &Path, commit: bool) { std::fs::write(d.join("answer.md"), "three stays\n").unwrap(); if commit { git(d, &["add", "-A"]); git(d, &["commit", "-qm", "answer"]); std::fs::write(d.join("later.md"), "not committed\n").unwrap(); } }
/// A thread's folder as 3417b0f1b1 made it: nothing told the bot's repository of it.
fn before_the_line(d: &Path, th: &str, commit: bool) -> PathBuf { let t = d.join("threads").join(th); std::fs::create_dir_all(&t).unwrap(); git(&t, &["init", "-q"]); work(&t, commit); t }
fn without_the_line(d: &Path) { let f = d.join(".git/info/exclude"); let s = std::fs::read_to_string(&f).unwrap(); std::fs::write(&f, s.replace(&format!("{THREADS}\n"), "")).unwrap(); }
async fn ok(hub: &Arc<Hub>, m: &str, p: Value) -> String { let r = rpc(hub, m, p.clone()).await; assert_eq!(r["ok"], true, "{m} {p}: {r}"); r.to_string() }

/// Changes, Review, Commit and Discard in the bot's chat; `threads/` is in none of them, and as it was after each.
async fn the_chat_works(hub: &Arc<Hub>, chat: &str, d: &Path) {
    let was = all(&d.join("threads")); let same = |after: &str| assert!(all(&d.join("threads")) == was, "{after} changed something under threads/");
    assert!(crate::files::git::checkpoint_capture(&d.to_string_lossy(), chat, 0).await.is_ok());
    std::fs::write(d.join("notes.md"), "one\ntwo\n").unwrap();
    let diff = ok(hub, "git.diff", json!({"thread":chat})).await; assert!(diff.contains("+two") && !diff.contains("threads/"), "{diff}");
    for scope in ["thread", "unstaged", "staged"] { let page = ok(hub, "git.review", json!({"thread":chat,"scope":scope})).await; assert!(!page.contains("threads/") && (scope == "staged" || page.contains("notes.md")), "{scope}: {page}"); }
    same("a look");
    ok(hub, "git.hunk", json!({"thread":chat,"scope":"thread","action":"discard","file":"notes.md","hunk":""})).await;
    assert_eq!(std::fs::read_to_string(d.join("notes.md")).unwrap(), "one\n"); same("Discard");
    std::fs::write(d.join("notes.md"), "one\ntwo\n").unwrap();
    ok(hub, "git.act", json!({"thread":chat,"action":"commit","message":"two"})).await; same("Commit");
    let held = git(d, &["ls-tree", "-r", "--name-only", "HEAD"]); assert!(held.contains("notes.md") && !held.contains("threads"), "{held}");
    assert_eq!(git(d, &["status", "--porcelain"]), "");
    ok(hub, "git.revert", json!({"thread":chat,"turn":0})).await;
    assert_eq!(std::fs::read_to_string(d.join("notes.md")).unwrap(), "one\n"); same("Revert");
}

#[tokio::test] async fn a_bots_chat_has_its_changes_review_and_commit_beside_threads_of_its_own() {
    // an empty repository, one with a commit, both, and a folder whose `git init` failed: there its files would be the bot's own to git
    for kinds in ["e", "c", "ec", "n"] {
        let (hub, _bots, b, chat, d) = with_bot("ownrepo-new").await;
        for (i, k) in kinds.chars().enumerate() { let t = make(&hub.cfg.home, &b, &format!("t1798849243-{i}")).unwrap(); assert!(t.join(".git").is_dir()); if k == 'n' { std::fs::remove_dir_all(t.join(".git")).unwrap() } work(&t, k == 'c'); }
        the_chat_works(&hub, &chat, &d).await;
    }
}

/// The line is in the bot's repository before the thread's folder is there; where it cannot be written there is no folder, and the launch says why.
#[tokio::test] async fn no_thread_folder_is_made_in_a_bots_repository_that_would_take_it_in() {
    let (hub, _bots, b, _chat, d) = with_bot("ownrepo-order").await; without_the_line(&d);
    let info = d.join(".git/info"); std::fs::rename(&info, d.join(".git/info-away")).unwrap(); std::fs::write(&info, "a file").unwrap();
    let e = make(&hub.cfg.home, &b, "t1-1").unwrap_err(); assert!(e.contains("could not be told to leave its threads' folders alone"), "{e}"); assert!(!d.join("threads").exists());
    std::fs::remove_file(&info).unwrap(); std::fs::rename(d.join(".git/info-away"), &info).unwrap();
    make(&hub.cfg.home, &b, "t1-1").unwrap(); assert!(std::fs::read_to_string(info.join("exclude")).unwrap().lines().any(|l| l == THREADS));
}

/// The bots of a hub that had the fault: the next start repairs them, the person's own lines stay, and so does what the bot keeps in a `threads` folder itself.
#[tokio::test] async fn a_bot_that_has_threads_already_is_repaired_at_the_next_start() {
    let (hub, bots, _b, chat, d) = with_bot("ownrepo-old").await; without_the_line(&d);
    let f = d.join(".git/info/exclude"); let mut own = std::fs::read_to_string(&f).unwrap(); own.push_str("# mine\n*.scratch"); std::fs::write(&f, &own).unwrap(); // (no line end)
    before_the_line(&d, "t1-1", true); before_the_line(&d, "t1-2", false); let was = all(&d.join("threads"));
    assert!(rpc(&hub, "git.act", json!({"thread":chat,"action":"commit","message":"x"})).await.to_string().contains("does not have a commit checked out"), "the fault");
    let other = bot(&hub, "keep").await; let o = d.with_file_name(&other); without_the_line(&o); let has = |d: &Path| std::fs::read_to_string(d.join(".git/info/exclude")).unwrap().lines().any(|l| l == THREADS);
    bots.homes_left().await; bots.homes_left().await;
    assert!(!has(&o), "a bot with no threads is not written to at a start"); make(&hub.cfg.home, &other, "t1-1").unwrap(); assert!(has(&o), "its first thread brings the line");
    let now = std::fs::read_to_string(&f).unwrap(); assert!(now.contains(&format!("{own}\n")) && now.lines().filter(|l| *l == THREADS).count() == 1, "{now}");
    assert!(all(&d.join("threads")) == was); the_chat_works(&hub, &chat, &d).await;
    std::fs::create_dir_all(d.join("threads/topics")).unwrap();
    for n in ["threads/notes.md", "threads/topics/n.md"] { std::fs::write(d.join(n), "the bot's own\n").unwrap(); }
    let diff = ok(&hub, "git.diff", json!({"thread":chat})).await; assert!(diff.contains("threads/notes.md") && diff.contains("threads/topics/n.md") && !diff.contains("threads/t1"), "{diff}");
}

/// Commit was pressed in the bot's chat before the line was there, so its repository holds the threads: one as a repository, one as files. The next start takes
/// them out of the index, once, and the next Commit leaves them out; a Revert, also to a commit's state that holds them, and its way back touch nothing there.
#[tokio::test] async fn a_bot_whose_repository_holds_its_threads_lets_go_of_them_at_the_next_start() {
    use crate::files::{git::checkpoint_capture, snapshot};
    for committed in [true, false] {
        let (hub, bots, _b, chat, d) = with_bot("ownrepo-held").await; without_the_line(&d); let c = d.to_string_lossy().into_owned();
        checkpoint_capture(&c, &chat, 0).await.unwrap();
        before_the_line(&d, "t1-1", true); let plain = before_the_line(&d, "t1-2", false); std::fs::remove_dir_all(plain.join(".git")).unwrap();
        std::fs::create_dir_all(d.join("threads/topics")).unwrap(); for n in ["threads/topics/n.md", "threads/t1.md"] { std::fs::write(d.join(n), "the bot's own\n").unwrap(); }
        git(&d, &["add", "-A"]); if committed { git(&d, &["commit", "-qm", "all"]); }
        let held = || git(&d, &["ls-files", "-s", "--", "threads"]); let h = held(); assert!(h.contains("160000 ") && h.contains("threads/t1-2/answer.md"), "the fault: {h}");
        checkpoint_capture(&c, &chat, 1).await.unwrap(); std::fs::write(plain.join("answer.md"), "three stays, and four\n").unwrap(); let was = all(&d.join("threads"));
        bots.homes_left().await; let once = std::fs::read(d.join(".git/index")).unwrap(); bots.homes_left().await; assert!(std::fs::read(d.join(".git/index")).unwrap() == once, "nothing to do the second time");
        let h = held(); assert!(!h.contains("threads/t1-") && h.contains("threads/topics/n.md") && h.contains("threads/t1.md"), "{h}");
        for n in [0, 1] {
            std::fs::write(d.join("notes.md"), format!("mine {n}\n")).unwrap(); // (in no commit: the revert keeps it, and so has a way back)
            ok(&hub, "git.revert", json!({"thread":chat,"turn":n})).await; for t in ["t1-1", "t1-2"] { let t = Path::new("threads").join(t); assert!(all(&d.join(&t)).iter().all(|(p, b)| was.get(p) == Some(b)) && all(&d.join(&t)).len() == was.keys().filter(|p| p.starts_with(d.join(&t))).count(), "the revert to {n} changed something in {}", t.display()); }
            let back = snapshot::last_revert(&c, &chat).await.unwrap(); snapshot::restore(&c, &chat, &snapshot::revert_ref(&chat, back), "the state before", true).await.unwrap_or_else(|e| panic!("turn {n}: {e}"));
            assert!(all(&d.join("threads")) == was, "the way back from {n}");
        }
        ok(&hub, "git.act", json!({"thread":chat,"action":"commit","message":"without them"})).await; assert!(all(&d.join("threads")) == was);
        assert!(!git(&d, &["ls-tree", "-r", "--name-only", "HEAD"]).contains("threads/t1-")); assert_eq!(git(&d, &["status", "--porcelain"]), "");
    }
}

/// A bot that was moved here arrives with no repository, and so do its threads: made by hand in its chat, the new one leaves them out from its first commit.
#[tokio::test] async fn a_repository_made_by_hand_in_a_bots_chat_leaves_its_threads_out() {
    let (hub, _bots, _b, chat, d) = with_bot("ownrepo-init").await; let t = before_the_line(&d, "t1-1", false);
    for d in [&t, &d] { std::fs::remove_dir_all(d.join(".git")).unwrap(); } let was = all(&d.join("threads"));
    let r = rpc(&hub, "git.act", json!({"thread":chat,"action":"init"})).await.to_string();
    if r.contains("does not know your name and email") { eprintln!("not tested here: git has no name and email on this machine"); return }
    assert!(r.contains("is a git repository now"), "{r}"); let held = git(&d, &["ls-tree", "-r", "--name-only", "HEAD"]); assert!(held.contains("notes.md") && !held.contains("threads/"), "{held}"); assert!(all(&d.join("threads")) == was);
}

/// Back to a turn from before the bot had a thread, to one that holds the thread's folder as an embedded repository, and to one made after turns that
/// got none: each is that turn's own state, and the threads' files stay, every byte.
#[tokio::test] async fn a_revert_in_a_bots_chat_leaves_its_threads_alone() {
    use crate::files::git::{checkpoint_next, checkpoint_ref};
    let (hub, bots, _b, chat, d) = with_bot("ownrepo-revert").await; without_the_line(&d); let c = d.to_string_lossy().into_owned();
    let note = |s: &str| std::fs::write(d.join("notes.md"), s).unwrap();
    checkpoint_next(&c, &chat).await.unwrap(); before_the_line(&d, "t1-1", true); note("one\n1\n"); checkpoint_next(&c, &chat).await.unwrap();
    assert!(git(&d, &["ls-tree", "-r", &checkpoint_ref(&chat, 1)]).contains("160000 "), "this one holds the folder");
    before_the_line(&d, "t1-2", false); note("missed\n"); assert!(checkpoint_next(&c, &chat).await.is_err(), "the fault: a turn without a checkpoint");
    bots.homes_left().await; note("one\n2\n"); checkpoint_next(&c, &chat).await.unwrap();
    let was = all(&d.join("threads"));
    for (n, text) in [(0, "one\n"), (1, "one\n1\n"), (2, "one\n2\n"), (0, "one\n")] {
        ok(&hub, "git.revert", json!({"thread":chat,"turn":n})).await;
        assert_eq!(std::fs::read_to_string(d.join("notes.md")).unwrap(), text, "turn {n}"); assert!(all(&d.join("threads")) == was, "the revert to {n} changed something under threads/");
    }
}

/// The move's marker is no change of the bot's: gone from Changes, and a Revert to a turn that holds it, and the way back, work as before.
#[tokio::test] async fn the_marker_of_the_move_is_in_no_changes_of_a_bots_chat() {
    use crate::files::{git::{checkpoint_capture, checkpoint_next}, snapshot}; const M: &str = crate::bots::relocate::MARKER;
    let (hub, bots, _b, chat, d) = with_bot("ownrepo-marker").await; let c = d.to_string_lossy().into_owned(); let read = |n: &str| std::fs::read_to_string(d.join(n)).unwrap();
    checkpoint_capture(&c, &chat, 0).await.unwrap(); std::fs::write(d.join(M), "{}").unwrap();
    assert!(ok(&hub, "git.diff", json!({"thread":chat})).await.contains(M), "the fault");
    checkpoint_next(&c, &chat).await.unwrap(); // (a turn that has it)
    let other = bot(&hub, "keep").await; let o = d.with_file_name(&other); std::fs::write(o.join(M), "{}").unwrap(); git(&o, &["add", M]); let was = std::fs::read_to_string(o.join(".git/info/exclude")).unwrap();
    bots.marks_left().await; bots.marks_left().await;
    assert_eq!(read(".git/info/exclude").lines().filter(|l| *l == format!("/{M}")).count(), 1); assert_eq!(std::fs::read_to_string(o.join(".git/info/exclude")).unwrap(), was, "one that has it in its repository stays as it is");
    std::fs::write(d.join("notes.md"), "one\ntwo\n").unwrap(); let diff = ok(&hub, "git.diff", json!({"thread":chat})).await; assert!(diff.contains("+two") && !diff.contains(M), "{diff}");
    for n in [1, 0] {
        std::fs::write(d.join("notes.md"), format!("mine {n}\n")).unwrap();
        ok(&hub, "git.revert", json!({"thread":chat,"turn":n})).await; assert_eq!((read("notes.md"), read(M)), ("one\n".into(), "{}".into()), "turn {n}");
        let back = snapshot::last_revert(&c, &chat).await.unwrap(); snapshot::restore(&c, &chat, &snapshot::revert_ref(&chat, back), "the state before", true).await.unwrap_or_else(|e| panic!("turn {n}: {e}"));
        assert_eq!((read("notes.md"), read(M)), (format!("mine {n}\n"), "{}".into()));
    }
}
