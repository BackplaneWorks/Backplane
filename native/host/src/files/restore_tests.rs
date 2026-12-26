//! `restore` is done whole or not at all, and in an ordinary repository leaves what the two git commands it was before left.
use super::*;
use std::{fs, process::Command};

fn git(d: &Path, a: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(d).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"]).args(a).output().unwrap();
    assert!(o.status.success(), "git {a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).trim_end().to_string()
}
fn put(d: &Path, p: &str, t: &str) { let p = d.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, t).unwrap() }
/// Everything on disk outside .git: the path, the kind, whether it can be run, the bytes.
fn disk(d: &Path) -> Vec<(String, String, Vec<u8>)> {
    fn walk(top: &Path, d: &Path, out: &mut Vec<(String, String, Vec<u8>)>) {
        for e in fs::read_dir(d).unwrap().flatten() {
            let p = e.path(); if e.file_name() == ".git" { continue } let m = fs::symlink_metadata(&p).unwrap(); let rel = p.strip_prefix(top).unwrap().to_string_lossy().into_owned();
            #[cfg(unix)] let x = { use std::os::unix::fs::PermissionsExt; m.permissions().mode() & 0o777 }; #[cfg(not(unix))] let x = 0;
            if m.is_dir() { out.push((rel, "dir".into(), vec![])); walk(top, &p, out) }
            else if m.file_type().is_symlink() { out.push((rel, "link".into(), fs::read_link(&p).unwrap().to_string_lossy().into_owned().into_bytes())) }
            else { out.push((rel, format!("file {x:o}"), fs::read(&p).unwrap())) }
        }
    }
    let mut v = vec![]; walk(d, d, &mut v); v.sort(); v
}
fn left(d: &Path) -> bool { d.join(".git/backplane-undo").exists() || fs::read_dir(d.join(".git")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("backplane-restore-")) }
/// A person's repository with one file that git keeps with `ENC:` before each line, by a filter of the repository's own config, and turn 1's snapshot.
async fn filtered(n: &str, required: bool) -> (crate::plat::tmp::TempDir, String) {
    let d = crate::plat::tmp::dir(n); git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["config", "filter.enc.clean", "sed 's/^/ENC:/'"]); git(&d, &["config", "filter.enc.smudge", "sed 's/^ENC://'"]); if required { git(&d, &["config", "filter.enc.required", "true"]); }
    for (p, t) in [(".gitattributes", "*.enc filter=enc\n"), ("a.enc", "secret\n"), ("a.txt", "one\n"), ("gone.txt", "back\n")] {
        put(&d, p, t); fs::OpenOptions::new().write(true).open(d.join(p)).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60)).unwrap(); // older than the index: git need not read it again
    }
    git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); assert_eq!(git(&d, &["show", "HEAD:a.enc"]), "ENC:secret");
    let top = top_of(&d.to_string_lossy()).await.unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap(); (d, top)
}
fn a_turn(d: &Path) { put(d, "a.txt", "two\n"); fs::remove_file(d.join("gone.txt")).unwrap(); put(d, "new/new.txt", "n\n"); }

#[tokio::test] async fn a_file_with_a_filter_of_the_repositorys_own_is_left_alone_while_it_is_unchanged() {
    for required in [true, false] {
        let (d, top) = filtered("undo-same", required).await; let was = disk(&d); a_turn(&d);
        let r = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert_eq!((r.removed, r.unsaved.as_str()), (1, ""));
        assert_eq!(disk(&d), was, "required {required}"); assert_eq!(git(&d, &["status", "--porcelain"]), ""); assert!(!left(&d));
        // the turn took the filter's line away: the snapshot has it
        a_turn(&d); fs::remove_file(d.join(".gitattributes")).unwrap();
        restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert_eq!(disk(&d), was, "required {required}, .gitattributes gone");
    }
}
fn message(d: &Path, r: &str) -> String { git(d, &["show", "-s", "--format=%B", r]) }
fn listed(d: &Path, r: &str) -> Vec<(String, String)> { serde_json::from_str(message(d, r).lines().last().unwrap().strip_prefix(NOTE).expect("a note")).unwrap() }
#[tokio::test] async fn a_file_held_as_the_filters_text_ends_a_restore_before_anything_changes() {
    for required in [true, false] { for (what, name) in [("changed", "a.enc"), ("deleted", "a.enc")] {
        let (d, top) = filtered("undo-filtered", required).await; assert_eq!(listed(&d, &snap_ref("t", 1)), []); a_turn(&d);
        if what == "deleted" { fs::remove_file(d.join(name)).unwrap() } else { put(&d, name, "other text\n") }
        let was = disk(&d); let e = restore(&top, "t", &snap_ref("t", 1), "t", true).await.expect_err(what);
        assert!(e.contains(name) && e.contains("No file was changed."), "required {required}, {what}: {e}"); assert_eq!(disk(&d), was, "required {required}, {what}"); assert!(!left(&d));
        if what == "deleted" { assert!(e.contains("has the text the filter made of it, not the file"), "{e}") }
    } }
}
#[tokio::test] async fn a_file_with_a_filter_that_is_held_as_it_was_on_disk_is_restored_byte_for_byte() {
    let (d, top) = filtered("undo-exact", false).await; put(&d, "a.enc", "mine\r\nnot committed"); put(&d, "it's ü \"q\".enc", "odd name\n"); put(&d, "c.enc", "c\n"); let was = disk(&d); let head = git(&d, &["rev-parse", "HEAD"]);
    let s = snapshot(&top, "t", &snap_ref("t", 2), "m", true).await.unwrap(); assert!(s.made);
    assert_eq!(listed(&d, &s.reference).into_iter().map(|x| x.0).collect::<Vec<_>>(), ["a.enc", "c.enc", "it's ü \"q\".enc"]); assert!(git(&d, &["rev-parse", &s.reference]).starts_with(&s.commit));
    a_turn(&d); put(&d, "a.enc", "the turn's\n"); put(&d, "it's ü \"q\".enc", "x"); fs::remove_file(d.join("c.enc")).unwrap(); put(&d, "b.enc", "new\n"); let turn = disk(&d);
    restore(&top, "t", &snap_ref("t", 2), "t", true).await.unwrap(); assert_eq!(disk(&d), was); assert!(!left(&d)); assert_eq!(git(&d, &["rev-parse", "HEAD"]), head);
    // the undo can be undone the same way
    restore(&top, "t", &format!("{}-before-restore", snap_ref("t", 2)), "t", true).await.unwrap(); assert_eq!(disk(&d), turn);
}
#[tokio::test] async fn a_snapshot_with_both_kinds_is_not_restored_at_all() {
    let (d, top) = filtered("undo-both", false).await; put(&d, "b.enc", "exact\n"); snapshot(&top, "t", &snap_ref("t", 2), "m", true).await.unwrap(); assert_eq!(listed(&d, &snap_ref("t", 2)).len(), 1);
    a_turn(&d); put(&d, "a.enc", "x\n"); put(&d, "b.enc", "y\n"); let was = disk(&d);
    let e = restore(&top, "t", &snap_ref("t", 2), "t", true).await.unwrap_err(); assert!(e.starts_with("a.enc (filter \"enc\") changed since"), "{e}"); assert_eq!(disk(&d), was); assert!(!left(&d));
    // the same bytes written again: the hub stores them as they are, so it cannot tell, and refuses
    put(&d, "a.enc", "secret\n"); assert!(restore(&top, "t", &snap_ref("t", 2), "t", true).await.is_err());
    // only the exact one changed: restored, and a.enc is left alone
    let (d, top) = filtered("undo-one", false).await; put(&d, "b.enc", "exact\n"); snapshot(&top, "t", &snap_ref("t", 2), "m", true).await.unwrap(); a_turn(&d); put(&d, "b.enc", "y\n");
    restore(&top, "t", &snap_ref("t", 2), "t", true).await.unwrap(); assert_eq!((fs::read_to_string(d.join("a.enc")).unwrap(), fs::read_to_string(d.join("b.enc")).unwrap()), ("secret\n".into(), "exact\n".into()));
}
/// The file's text now is only in the person's index, through the filter: removing it would lose it.
#[tokio::test] async fn a_file_now_held_as_the_filters_text_is_not_overwritten_or_removed() {
    let (d, top) = filtered("undo-now", false).await; put(&d, "b.enc", "staged\n"); fs::OpenOptions::new().write(true).open(d.join("b.enc")).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60)).unwrap();
    git(&d, &["add", "b.enc"]); git(&d, &["commit", "-qm", "b"]); let was = disk(&d);
    let e = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap_err(); assert!(e.starts_with("b.enc ") && e.contains("would be lost") && e.contains("No file was changed."), "{e}"); assert_eq!(disk(&d), was);
}
#[tokio::test] async fn a_snapshot_that_does_not_say_for_certain_is_not_restored() {
    let (d, top) = filtered("undo-unsure", false).await; put(&d, "a.enc", "exact\n"); let r = snap_ref("t", 2); snapshot(&top, "t", &r, "m", true).await.unwrap(); let (tree, m) = (format!("{r}^{{tree}}"), message(&d, &r)); let (_, id) = listed(&d, &r).remove(0);
    let old = git(&d, &["rev-parse", &r]); put(&d, "a.enc", "other\n"); put(&d, "a.txt", "two\n"); let was = disk(&d); let other = git(&d, &["rev-parse", "HEAD:a.enc"]);
    let line = |v: serde_json::Value| format!("m\n\n{NOTE}{v}"); let good = line(serde_json::json!([["a.enc", id]])); assert_eq!(m, good);
    let before = "from before the update";
    for (what, m, by, why) in [("no line", "m".to_string(), true, before), ("a person's commit", good.clone(), false, before), ("not the last line", format!("{good}\nmore"), true, before), ("broken", format!("m\n\n{NOTE}[[\"a.enc\""), true, "does not say which"),
        ("another blob", line(serde_json::json!([["a.enc", other]])), true, "text the filter made"), ("another name", line(serde_json::json!([["x\na.enc", id]])), true, "text the filter made"), ("too many", line(serde_json::json!("too many")), true, "too many"),
        ("a title", snap_msg("t", 2, &format!("x\n{NOTE}[[\"a.enc\",\"{id}\"]]"), ""), true, "does not say which")] {
        let mut c = Command::new("git"); c.arg("-C").arg(&*d).args(["-c", "user.name=t", "-c", "user.email=t@t", "commit-tree", "-m", &m, &tree]); if by { c.envs(AUTHOR); }
        let o = c.output().unwrap(); assert!(o.status.success()); git(&d, &["update-ref", &r, String::from_utf8_lossy(&o.stdout).trim()]);
        let e = restore(&top, "t", &r, "t", true).await.expect_err(what); assert!(e.starts_with("a.enc ") && e.contains(why) && e.contains("No file was changed."), "{what}: {e}"); assert_eq!(disk(&d), was, "{what}");
    }
    git(&d, &["update-ref", &r, &old]); restore(&top, "t", &r, "t", true).await.unwrap(); assert_eq!(fs::read_to_string(d.join("a.enc")).unwrap(), "exact\n");
}
#[tokio::test] async fn more_filtered_files_than_a_snapshot_lists_are_not_listed() {
    let (d, top) = filtered("undo-many", false).await; for i in 0..=NOTE_MAX { put(&d, &format!("m/{i}.enc"), "x\n") }
    snapshot(&top, "t", &snap_ref("t", 2), "m", true).await.unwrap(); assert_eq!(message(&d, &snap_ref("t", 2)), format!("m\n\n{NOTE}\"too many\""));
    fs::remove_file(d.join("m/0.enc")).unwrap(); snapshot(&top, "t", &snap_ref("t", 3), "m", true).await.unwrap(); assert_eq!(listed(&d, &snap_ref("t", 3)).len(), NOTE_MAX);
    let e = restore(&top, "t", &snap_ref("t", 2), "t", true).await.unwrap_err(); assert!(e.starts_with("m/0.enc ") && e.contains("too many"), "{e}");
}
/// Only a repository whose own filter is on one of its files gets the line, and never on the branch.
#[tokio::test] async fn a_snapshot_without_such_a_file_is_as_it_was() {
    for (what, conf, attr) in [("no filter", false, true), ("no file of the filter's", true, false)] {
        let d = crate::plat::tmp::dir("snap-plain"); git(&d, &["init", "-q", "-b", "main"]); if conf { git(&d, &["config", "filter.enc.clean", "sed 's/^/ENC:/'"]); }
        put(&d, ".gitattributes", if attr { "*.enc filter=enc\n" } else { "*.none filter=enc\n" }); put(&d, "a.enc", "a\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap(); let head = git(&d, &["rev-parse", "HEAD"]);
        snapshot(&top, "t", &snap_ref("t", 1), "m\n\nThread: x", true).await.unwrap(); assert_eq!(git(&d, &["rev-parse", &snap_ref("t", 1)]), head, "{what}");
        put(&d, "a.enc", "b\n"); let s = snapshot(&top, "t", &snap_ref("t", 2), "m\n\nThread: x", true).await.unwrap(); assert_eq!(message(&d, &s.reference), "m\n\nThread: x", "{what}"); assert_eq!(git(&d, &["rev-parse", &format!("{}^", s.reference)]), head, "{what}");
    }
    // a repository Backplane made: the snapshot is a commit of the branch, the line on one of the ref's own above it
    let d = crate::plat::tmp::dir("snap-owned"); put(&d, ".gitattributes", "*.enc filter=enc\n"); put(&d, "a.enc", "a\n"); let top = ensure_repo(&d.to_string_lossy(), None, false).await.unwrap().top; git(&d, &["config", "filter.enc.clean", "sed 's/^/ENC:/'"]);
    for (n, made) in [(1, true), (2, false)] {
        if made { put(&d, "a.enc", "b\n") } let s = snapshot(&top, "t", &snap_ref("t", n), "m", false).await.unwrap(); assert_eq!((s.made, s.on_branch), (made, true));
        assert!(!git(&d, &["log", "--format=%B", "HEAD"]).contains(NOTE.trim_end())); assert!(git(&d, &["rev-parse", "HEAD"]).starts_with(&s.commit)); assert_eq!(git(&d, &["rev-parse", &format!("{}^", s.reference)]), git(&d, &["rev-parse", "HEAD"])); assert_eq!(listed(&d, &s.reference).len(), 1);
    }
    let head = git(&d, &["rev-parse", "HEAD"]); put(&d, "a.enc", "c\n"); let r = restore(&top, "t", &snap_ref("t", 2), "t", false).await.unwrap(); assert!(head.starts_with(&r.to), "the commit shown is the branch's"); assert_eq!(fs::read_to_string(d.join("a.enc")).unwrap(), "b\n");
    assert!(!git(&d, &["log", "--format=%B", "HEAD"]).contains(NOTE.trim_end()));
}
#[tokio::test] async fn a_restore_that_cannot_write_its_files_changes_none() {
    let (d, top) = filtered("undo-nowhere", false).await; a_turn(&d); let was = disk(&d);
    put(&d, ".git/backplane-undo", "a file where the new files are to be written"); // stands in for a full disk
    let e = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap_err(); assert!(e.ends_with("No file was changed."), "{e}"); assert_eq!(disk(&d), was);
    // what a killed hub had moved aside is not thrown away
    fs::remove_file(d.join(".git/backplane-undo")).unwrap(); put(&d, ".git/backplane-undo/o/0", "an old file"); restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert!(!left(&d));
    let kept = fs::read_dir(d.join(".git")).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("backplane-undo.")).expect("kept"); assert_eq!(fs::read_to_string(kept.path().join("o/0")).unwrap(), "an old file");
}
#[cfg(unix)] #[tokio::test] async fn a_file_that_cannot_be_replaced_ends_a_restore_with_every_file_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let d = crate::plat::tmp::dir("undo-ro"); for p in ["a.txt", "ro/f", "z.txt"] { put(&d, p, "one\n") } let top = ensure_repo(&d.to_string_lossy(), None, true).await.unwrap().top;
    snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap(); for p in ["a.txt", "ro/f", "z.txt", "new.txt"] { put(&d, p, "two\n") } let was = disk(&d);
    let mode = |m| fs::set_permissions(d.join("ro"), fs::Permissions::from_mode(m)).unwrap(); mode(0o555);
    let root = fs::write(d.join("ro/probe"), "").is_ok(); // root writes anywhere: nothing to see then
    let r = if root { let _ = fs::remove_file(d.join("ro/probe")); None } else { Some(restore(&top, "t", &snap_ref("t", 1), "t", true).await) }; mode(0o755);
    if let Some(r) = r { let e = r.unwrap_err(); assert!(e.starts_with("ro/f could not be replaced: ") && e.ends_with("No file was changed."), "{e}"); assert_eq!(disk(&d), was); assert!(!left(&d)); }
}
/// The same project and the same turn twice: one restored, one with the git commands a restore ran before.
#[tokio::test] async fn an_ordinary_repository_is_restored_to_the_same_bytes_as_before() {
    let d = crate::plat::tmp::dir("undo-plain"); let mut got = vec![];
    for n in ["now", "before"] {
        let d = d.join(n); fs::create_dir(&d).unwrap(); git(&d, &["init", "-q", "-b", "main"]);
        for (p, t) in [(".gitattributes", "*.crlf text eol=crlf\n"), (".gitignore", "*.log\n"), ("a.txt", "one\n"), ("same.txt", "s\n"), ("t.crlf", "a\nb\n"), ("dir/deep/x", "x\n"), ("empty", ""), ("ünï code/f g", "n\n"), ("to-dir", "file\n"), ("to-file/x", "x\n"), ("run.sh", "#!/bin/sh\n")] { put(&d, p, t) }
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; fs::set_permissions(d.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap(); std::os::unix::fs::symlink("a.txt", d.join("link")).unwrap(); std::os::unix::fs::symlink("dir", d.join("dirlink")).unwrap(); }
        git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap();
        put(&d, "a.txt", "two\n"); fs::remove_dir_all(d.join("dir")).unwrap(); put(&d, "empty", "no more"); fs::remove_file(d.join("to-dir")).unwrap(); put(&d, "to-dir/y", "y\n"); fs::remove_dir_all(d.join("to-file")).unwrap(); put(&d, "to-file", "f\n");
        put(&d, "new/one/f", "1\n"); put(&d, "new/kept.log", "ignored\n"); put(&d, "t.crlf", "a\nb\nc\n"); fs::remove_file(d.join("ünï code/f g")).unwrap();
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; fs::set_permissions(d.join("run.sh"), fs::Permissions::from_mode(0o644)).unwrap(); fs::remove_file(d.join("link")).unwrap(); put(&d, "link", "a file now\n"); fs::remove_file(d.join("dirlink")).unwrap(); put(&d, "dirlink/in", "in\n"); }
        if n == "now" { let r = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert!(r.removed > 0); assert!(!left(&d)); }
        else {
            let to = snap_ref("t", 1); snapshot(&top, "t", &format!("{to}-before-restore"), "m", true).await.unwrap();
            let (now, want) = (files_of(&top, &format!("{to}-before-restore")).await.unwrap(), files_of(&top, &to).await.unwrap()); let idx = d.join(".git/old").to_string_lossy().into_owned();
            ok(g(&top, Some(&idx), &["read-tree", &to]).await, "read-tree").unwrap(); ok(g(&top, Some(&idx), &["checkout-index", "-a", "-f"]).await, "checkout-index").unwrap();
            let gone: Vec<&String> = now.difference(&want).collect(); for p in &gone { let _ = fs::remove_file(d.join(p)); }
            for p in &gone { let mut q = d.join(p); while q.pop() && q != d { if fs::remove_dir(&q).is_err() { break } } }
        }
        got.push(disk(&d));
    }
    assert!(got[0].iter().any(|f| f.0 == "new/kept.log" || f.0 == "new\\kept.log")); assert_eq!(got[0], got[1]);
}
/// A file over `BIG` is in no snapshot as it is now: whatever a restore would write there or remove, it stays and is named.
#[tokio::test] async fn a_restore_leaves_a_file_over_50_mb_as_it_is_and_names_it() {
    let big = |p: &Path, mark: &str| { use std::io::Write; fs::create_dir_all(p.parent().unwrap()).unwrap(); let mut f = fs::File::create(p).unwrap(); f.write_all(mark.as_bytes()).unwrap(); f.set_len(BIG + 1).unwrap() }; // sparse: no disk used
    let is = |p: &Path, mark: &str| { use std::io::Read; let mut b = vec![0; mark.len()]; fs::File::open(p).unwrap().read_exact(&mut b).unwrap(); b == mark.as_bytes() && fs::metadata(p).unwrap().len() == BIG + 1 };
    let (d, top) = filtered("undo-big", false).await; put(&d, "grows.bin", "small\n"); put(&d, "held.bin", "small\n"); put(&d, "way", "file\n"); put(&d, "deep/f", "f\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "more"]);
    // the snapshot of turn 2 leaves out held.bin (it keeps the committed text) and untracked.bin
    big(&d.join("held.bin"), "then"); big(&d.join("untracked.bin"), "mine"); assert_eq!(snapshot(&top, "t", &snap_ref("t", 2), "m", true).await.unwrap().skipped, ["held.bin", "untracked.bin"]);
    a_turn(&d); big(&d.join("grows.bin"), "grown"); big(&d.join("a.enc"), "filtered"); put(&d, "later.bin", "small\n"); git(&d, &["add", "later.bin"]); git(&d, &["commit", "-qm", "later"]); big(&d.join("later.bin"), "later");
    fs::remove_file(d.join("way")).unwrap(); big(&d.join("way/in.bin"), "in"); fs::remove_dir_all(d.join("deep")).unwrap(); big(&d.join("deep"), "deep");
    let r = restore(&top, "t", &snap_ref("t", 2), "t", true).await.unwrap(); assert_eq!(r.left.iter().map(|p| p.replace('\\', "/")).collect::<Vec<_>>(), ["a.enc", "deep", "grows.bin", "held.bin", "later.bin", "way/in.bin"]);
    assert_eq!(r.left_note(), format!(" Left as they are, over 50 MB each: {} and 1 more.", r.left[..5].join(", ")));
    for (p, mark) in [("grows.bin", "grown"), ("held.bin", "then"), ("untracked.bin", "mine"), ("a.enc", "filtered"), ("later.bin", "later"), ("way/in.bin", "in"), ("deep", "deep")] { assert!(is(&d.join(p), mark), "{p}") }
    assert_eq!((fs::read_to_string(d.join("a.txt")).unwrap(), d.join("gone.txt").exists(), d.join("new/new.txt").exists()), ("one\n".into(), true, false), "the rest is restored"); assert!(!left(&d));
}

/// "Revert to turn" (git.rs `checkpoint_revert`) stops as cleanly: the person committed a new text of the filtered file, or removed it, since.
#[tokio::test] async fn a_revert_to_a_turn_is_whole_or_changes_nothing() {
    for required in [true, false] {
        let (d, top) = filtered("revert-same", required).await; git::checkpoint_capture(&top, "t", 0).await.unwrap(); let was = disk(&d); a_turn(&d);
        assert_eq!(git::checkpoint_revert(&top, "t", 0).await, ""); assert_eq!(disk(&d), was); assert!(!left(&d));
        for gone in [false, true] {
            a_turn(&d); if gone { git(&d, &["rm", "-qf", "a.enc"]); } else {
                put(&d, "a.enc", "a longer secret\n"); fs::OpenOptions::new().write(true).open(d.join("a.enc")).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60)).unwrap(); git(&d, &["add", "a.enc"]);
            }
            git(&d, &["commit", "-qm", "mine"]); let was = disk(&d); let e = git::checkpoint_revert(&top, "t", 0).await;
            assert!(e.starts_with("error: a.enc (filter \"enc\") changed since") && e.ends_with("No file was changed."), "required {required}, gone {gone}: {e}"); assert_eq!(disk(&d), was);
            put(&d, "a.txt", "one\n"); put(&d, "gone.txt", "back\n"); let _ = fs::remove_dir_all(d.join("new"));
        }
    }
}
/// A turn's checkpoint says which filtered files it holds as they were on disk, as a snapshot does: those are reverted, others never.
#[tokio::test] async fn a_revert_writes_a_filtered_file_only_when_the_checkpoint_lists_it() {
    let (d, top) = filtered("revert-exact", false).await; put(&d, "sub/b.enc", "exact\r\n"); let was = disk(&d); let r = git::checkpoint_ref("t", 0);
    git::checkpoint_capture(&d.join("sub").to_string_lossy(), "t", 0).await.unwrap(); assert_eq!(listed(&d, &r).into_iter().map(|x| x.0).collect::<Vec<_>>(), ["sub/b.enc"], "also when taken in a folder of the project");
    assert_eq!(message(&d, &r).lines().next(), Some("backplane checkpoint t turn 0")); a_turn(&d); put(&d, "sub/b.enc", "the turn's\n"); assert_eq!(git::checkpoint_revert(&top, "t", 0).await, ""); assert_eq!(disk(&d), was); assert!(!left(&d));
    // both kinds changed: refused as a whole
    a_turn(&d); put(&d, "sub/b.enc", "y\n"); put(&d, "a.enc", "x\n"); let now = disk(&d); let e = git::checkpoint_revert(&top, "t", 0).await;
    assert!(e.starts_with("error: a.enc (filter \"enc\") changed since") && e.ends_with("No file was changed."), "{e}"); assert_eq!(disk(&d), now);
    // a checkpoint from before the list
    let o = Command::new("git").arg("-C").arg(&*d).args(["commit-tree", "-m", "backplane checkpoint t turn 0", &format!("{r}^{{tree}}")]).envs(AUTHOR).output().unwrap(); git(&d, &["update-ref", &r, String::from_utf8_lossy(&o.stdout).trim()]);
    let e = git::checkpoint_revert(&top, "t", 0).await; assert!(e.contains("from before the update") && e.ends_with("No file was changed."), "{e}"); assert_eq!(disk(&d), now);
    // without the filter: as before
    git(&d, &["config", "--unset", "filter.enc.clean"]); git(&d, &["config", "--unset", "filter.enc.smudge"]); git::checkpoint_capture(&top, "t", 1).await.unwrap(); assert_eq!(message(&d, &git::checkpoint_ref("t", 1)), "backplane checkpoint t turn 1");
}
/// The same project and turn twice: one reverted, one with the git command a revert ran before.
#[tokio::test] async fn a_revert_of_an_ordinary_repository_gives_the_same_bytes_as_before() {
    let d = crate::plat::tmp::dir("revert-plain"); let mut got = vec![];
    for n in ["now", "before"] {
        let d = d.join(n); fs::create_dir(&d).unwrap(); git(&d, &["init", "-q", "-b", "main"]);
        for (p, t) in [(".gitattributes", "*.crlf text eol=crlf\n"), (".gitignore", "*.log\n"), ("a.txt", "one\n"), ("same.txt", "s\n"), ("t.crlf", "a\r\nb\r\n"), ("dir/deep/x", "x\n"), ("to-dir", "file\n"), ("to-file/x", "x\n"), ("ünï/f g", "n\n")] { put(&d, p, t) }
        git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap();
        put(&d, "a.txt", "two\n"); fs::remove_dir_all(d.join("dir")).unwrap(); fs::remove_file(d.join("to-dir")).unwrap(); put(&d, "to-dir/y", "y\n"); fs::remove_dir_all(d.join("to-file")).unwrap(); put(&d, "to-file", "f\n"); put(&d, "new/one", "1\n"); put(&d, "new/kept.log", "ignored\n"); put(&d, "t.crlf", "c\r\n"); fs::remove_file(d.join("ünï/f g")).unwrap();
        if n == "now" { assert_eq!(git::checkpoint_revert(&top, "t", 0).await, "") } else {
            let idx = d.join(".git/old").to_string_lossy().into_owned(); fs::copy(d.join(".git/index"), &idx).unwrap(); ok(g(&top, Some(&idx), &["add", "-A"]).await, "add").unwrap();
            ok(g(&top, Some(&idx), &["read-tree", "-u", "--reset", &format!("{}^{{tree}}", git::checkpoint_ref("t", 0))]).await, "read-tree").unwrap();
        }
        got.push(disk(&d));
    }
    assert_eq!(got[0], got[1]);
}
