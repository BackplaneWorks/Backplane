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
            let p = e.path(); let rel = p.strip_prefix(top).unwrap().to_string_lossy().into_owned(); if e.file_name() == ".git" { if d != top { out.push((rel, "repository".into(), vec![])) } continue } let m = fs::symlink_metadata(&p).unwrap();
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
    let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap(); (d, top)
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
        // the way the message gives brings the file back
        let Some(run) = e.split('`').nth(1) else { assert!(required && what == "changed", "{e}"); continue }; let a: Vec<&str> = run.split(' ').skip(1).map(|x| x.trim_matches('"')).collect(); git(&d, &a); assert_eq!(fs::read_to_string(d.join("a.enc")).unwrap(), "secret\n", "{run}");
    } }
}
#[tokio::test] async fn a_file_with_a_filter_that_is_held_as_it_was_on_disk_is_restored_byte_for_byte() {
    let odd = if cfg!(windows) { "it's ü q.enc" } else { "it's ü \"q\".enc" }; // Windows has no " in a name
    let (d, top) = filtered("undo-exact", false).await; put(&d, "a.enc", "mine\r\nnot committed"); put(&d, odd, "odd name\n"); put(&d, "c.enc", "c\n"); let was = disk(&d); let head = git(&d, &["rev-parse", "HEAD"]);
    let s = snapshot(&top, "t", &snap_ref("t", 2), "m", true).await.unwrap(); assert!(s.made);
    assert_eq!(listed(&d, &s.reference).into_iter().map(|x| x.0).collect::<Vec<_>>(), ["a.enc", "c.enc", odd]); assert!(git(&d, &["rev-parse", &s.reference]).starts_with(&s.commit));
    a_turn(&d); put(&d, "a.enc", "the turn's\n"); put(&d, odd, "x"); fs::remove_file(d.join("c.enc")).unwrap(); put(&d, "b.enc", "new\n"); let turn = disk(&d);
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
    // as the message says: moved out of the project, the restore goes on
    fs::remove_file(d.join("b.enc")).unwrap(); restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap();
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
        put(&d, ".gitattributes", if attr { "*.enc filter=enc\n" } else { "*.none filter=enc\n" }); put(&d, "a.enc", "a\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); let head = git(&d, &["rev-parse", "HEAD"]);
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
        git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap();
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

/// Going back to before a file was ignored: its text now is in no snapshot (and must not be put into one), so the file stays unless git has that text.
#[tokio::test] async fn an_ignored_file_whose_text_is_saved_nowhere_is_left_and_named() {
    for revert in [false, true] { for (n, now) in ["mine, new\n", "old\n", "kept elsewhere\n"].into_iter().enumerate() {
        let d = crate::plat::tmp::dir(&format!("restore-ignored-{revert}-{n}")); git(&d, &["init", "-q", "-b", "main"]); put(&d, "a.txt", "one\n"); put(&d, "in the way/x", "x\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]);
        let folder = "J\u{f6}rg's"; let env = format!("{folder}/.env"); put(&d, &env, "old\n"); put(&d, "place", "a file\n"); put(&d, "logs/a.log", "log\n");
        let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap();
        if revert { git::checkpoint_capture(&top, "t", 0).await.unwrap(); } else { snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap(); }
        // ignored since; a folder of ignored files stands where a file was, and a file where a folder was
        put(&d, ".gitignore", ".env\n/place/\n/logs\n"); git(&d, &["add", ".gitignore"]); git(&d, &["commit", "-qm", "ignore"]);
        put(&d, &env, now); fs::remove_file(d.join("place")).unwrap(); put(&d, "place/secret", "s3\n"); fs::remove_dir_all(d.join("logs")).unwrap(); put(&d, "logs", "one file\n");
        put(&d, "a.txt", "two\n"); put(&d, "elsewhere.txt", "kept elsewhere\n"); git(&d, &["add", "elsewhere.txt"]);
        let left = if n == 0 { format!("{folder}/.env, logs, place/secret") } else { "logs, place/secret".into() };
        let want = format!("Left as they are, because git ignores them now and their text is saved nowhere: {left}. They stay ignored (.git/info/exclude).");
        if revert { assert_eq!(plain(git::checkpoint_revert(&top, "t", 0).await), want) } else { let r = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert_eq!((r.left_note(), r.unsaved.as_str()), (format!(" {want}"), "")) }
        let at = |p: &str| fs::read_to_string(d.join(p)).unwrap_or_else(|_| "<gone>".into());
        assert_eq!((at(&env).as_str(), at("a.txt").as_str(), at("place/secret").as_str(), at("logs").as_str()), (if n == 0 { now } else { "old\n" }, "one\n", "s3\n", "one file\n"), "{revert} {n}");
        // and the text is in no object the hub made, now or by the next snapshot, though the old .gitignore is back
        assert!(!d.join(".gitignore").exists());
        assert_eq!(git(&d, &["check-ignore", "place/secret"]), "place/secret");
        snapshot(&top, "t", &snap_ref("t", 9), "m", true).await.unwrap(); git::checkpoint_capture(&top, "t", 9).await.unwrap();
        let id = git(&d, &["hash-object", "place/secret"]); assert!(!Command::new("git").arg("-C").arg(&*d).args(["cat-file", "-e", &id]).output().unwrap().status.success(), "an ignored file's text was stored"); // (a password)
    } }
}

/// Only the case of a name differs, or how an accent is spelt (one name on macOS): on a disk where both are one file it is neither lost nor left out.
#[tokio::test] async fn a_name_that_changed_only_in_case_is_restored_with_its_file() {
    for (then, now) in [("README.md", "readme.md"), ("Docs/a", "docs/a"), ("caf\u{e9}.txt", "cafe\u{301}.txt")] { for edited in [false, true] {
        let d = crate::plat::tmp::dir("undo-case"); git(&d, &["init", "-q", "-b", "main"]); put(&d, then, "text\n"); put(&d, "other", "o\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]);
        let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap();
        // two steps, as a person must on such a disk; the folder on the way too
        let (a, b) = (then.split('/').next().unwrap(), now.split('/').next().unwrap()); fs::rename(d.join(a), d.join("between")).unwrap(); fs::rename(d.join("between"), d.join(b)).unwrap();
        if edited { put(&d, now, "new text\n") } git(&d, &["-c", "core.ignorecase=false", "-c", "core.precomposeunicode=false", "rm", "-q", "--cached", then]); git(&d, &["-c", "core.ignorecase=false", "-c", "core.precomposeunicode=false", "add", "."]); git(&d, &["commit", "-qm", "renamed"]);
        let r = restore(&top, "t", &snap_ref("t", 1), "t", true).await; println!("{then} edited {edited}: {r:?} {:?}", disk(&d).iter().map(|f| &f.0).collect::<Vec<_>>()); r.unwrap();
        assert_eq!(fs::read_to_string(d.join(then)).ok().as_deref(), Some("text\n"), "{then}, edited {edited}"); assert_eq!(disk(&d).iter().filter(|f| f.1 != "dir").count(), 2, "{then}: one file, not two"); assert!(!left(&d));
        // an accent's spelling stays as it is where nothing else changed: to macOS, and to git there, it is the same name
        if !then.contains('/') && then.is_ascii() { assert!(fs::read_dir(&*d).unwrap().flatten().any(|e| e.file_name().to_string_lossy() == then), "{then}: the name as the snapshot has it") }
        restore(&top, "t", &format!("{}-before-restore", snap_ref("t", 1)), "t", true).await.unwrap(); assert_eq!(fs::read_to_string(d.join(now)).unwrap(), if edited { "new text\n" } else { "text\n" }, "and back");
    } }
}
/// Both spellings committed (made where they are two files): on a disk where they are one, removing one of them must not take the other.
#[tokio::test] async fn a_file_is_not_removed_by_another_spelling_of_its_name() {
    let d = crate::plat::tmp::dir("undo-twins"); git(&d, &["init", "-q", "-b", "main"]); put(&d, "A.txt", "text\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]);
    let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap();
    if !d.join("a.txt").exists() { put(&d, "a.txt", "text\n") } let id = git(&d, &["rev-parse", "HEAD:A.txt"]); git(&d, &["-c", "core.ignorecase=false", "update-index", "--add", "--cacheinfo", &format!("100644,{id},a.txt")]); git(&d, &["commit", "-qm", "both"]);
    restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert_eq!(disk(&d).into_iter().map(|f| (f.0, f.2)).collect::<Vec<_>>(), [("A.txt".to_string(), b"text\n".to_vec())]);
}
/// A big file under another spelling of a small one's name stays, and is named once.
#[tokio::test] async fn a_big_file_is_left_whatever_the_case_of_its_name() {
    let d = crate::plat::tmp::dir("undo-case-big"); git(&d, &["init", "-q", "-b", "main"]); put(&d, "Readme.bin", "small\n"); put(&d, "a.txt", "one\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap();
    let one = d.join("readme.bin").exists(); fs::rename(d.join("Readme.bin"), d.join("between")).unwrap(); fs::rename(d.join("between"), d.join("readme.bin")).unwrap();
    git(&d, &["-c", "core.ignorecase=false", "rm", "-q", "--cached", "Readme.bin"]); git(&d, &["-c", "core.ignorecase=false", "add", "."]); git(&d, &["commit", "-qm", "renamed"]); fs::OpenOptions::new().write(true).open(d.join("readme.bin")).unwrap().set_len(BIG + 1).unwrap(); put(&d, "a.txt", "two\n");
    let r = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert_eq!(r.left, ["readme.bin"]); assert_eq!(fs::metadata(d.join("readme.bin")).unwrap().len(), BIG + 1); assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "one\n");
    assert_eq!(fs::metadata(d.join("Readme.bin")).unwrap().len(), if one { BIG + 1 } else { 6 });
}
/// Windows: another program has the file open and shares nothing, so it can be neither read nor moved.
#[cfg(windows)] #[tokio::test] async fn a_file_another_program_holds_open_ends_a_restore_with_every_file_as_it_was() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = crate::plat::tmp::dir("undo-held"); git(&d, &["init", "-q", "-b", "main"]); for p in ["a.txt", "m/held.txt", "z.txt"] { put(&d, p, "one\n") } git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]);
    let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap(); for p in ["a.txt", "m/held.txt", "z.txt", "new.txt"] { put(&d, p, "two, longer\n") } let was = disk(&d);
    for committed in [false, true] {
        if committed { std::thread::sleep(std::time::Duration::from_millis(1100)); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "two"]); } // git need not read it for the snapshot: the swap meets it
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(d.join("m/held.txt")).unwrap(); let e = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap_err(); drop(held);
        println!("committed {committed}: {e}"); assert!(e.contains("No file was changed."), "{e}"); assert_eq!(disk(&d), was); assert!(!left(&d));
    }
    restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert_eq!(fs::read_to_string(d.join("m/held.txt")).unwrap(), "one\n");
}

/// A project where a restore of turn 1 has every kind of step: a changed file, a new, a removed one, a file for a folder and back, a link, one that can be run.
async fn every_kind(d: &Path) -> String {
    git(d, &["init", "-q", "-b", "main"]); for (p, t) in [(".gitignore", "*.log\n"), ("a.txt", "one\n"), ("gone/deep/g", "g\n"), ("to-dir", "file\n"), ("to-file/x", "x\n"), ("README.md", "r\n"), ("same", "s\n")] { put(d, p, t) }
    git(d, &["add", "."]); git(d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap();
    put(d, "a.txt", "two\n"); fs::remove_dir_all(d.join("gone")).unwrap(); fs::remove_file(d.join("to-dir")).unwrap(); put(d, "to-dir/y", "y\n"); fs::remove_dir_all(d.join("to-file")).unwrap(); put(d, "to-file", "f\n"); put(d, "new/n", "n\n"); put(d, "new/kept.log", "ignored\n");
    fs::rename(d.join("README.md"), d.join("between")).unwrap(); fs::rename(d.join("between"), d.join("readme.md")).unwrap(); #[cfg(unix)] std::os::unix::fs::symlink("a.txt", d.join("link")).unwrap();
    top
}
/// No third result: as it was, or restored.
#[tokio::test] async fn whichever_step_of_a_restore_fails_it_is_whole_or_nothing() {
    let d = crate::plat::tmp::dir("undo-each"); let top = every_kind(&d).await; let was = disk(&d); let mut n = 0;
    loop {
        n += 1; super::super::swap::fault::set(Path::new(&top), &[n], false); let r = restore(&top, "t", &snap_ref("t", 1), "t", true).await; let seen = super::super::swap::fault::clear(Path::new(&top)); assert!(!left(&d), "{n}");
        if seen < n { r.unwrap(); break } let e = r.unwrap_err(); assert!(e.ends_with("No file was changed."), "{n}: {e}"); assert_eq!(disk(&d), was, "{n}: {e}");
    }
    assert!(n > 15, "{n}"); assert_eq!(fs::read_to_string(d.join("README.md")).unwrap(), "r\n"); assert_eq!(fs::read_to_string(d.join("to-dir")).unwrap(), "file\n"); assert!(!d.join("link").exists() && d.join("new/kept.log").exists()); println!("{} steps", n - 1);
}
#[tokio::test] async fn the_restore_that_is_killed() {
    let Ok(top) = std::env::var("BP_KILL_TOP") else { return }; super::super::swap::fault::set(Path::new(&top), &[std::env::var("BP_KILL_AT").unwrap().parse().unwrap()], true);
    restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); println!("not killed");
}
/// The hub is killed there: whether it was, or the restore was done before.
fn killed(top: &str, test: &str, at: usize) -> bool {
    let o = Command::new(std::env::current_exe().unwrap()).args(["--exact", &format!("files::snapshot::restore_tests::{test}"), "--nocapture"]).env("BP_KILL_TOP", top).env("BP_KILL_AT", at.to_string()).output().unwrap();
    let ended = String::from_utf8_lossy(&o.stdout).contains("not killed"); assert_eq!(o.status.success(), ended, "{test} {at}: {}", String::from_utf8_lossy(&o.stderr)); !ended
}
fn cut_here(top: &str) -> Option<(String, usize)> { super::super::swap::cut(Path::new(top), &Path::new(top).join(".git/backplane-undo")) }
/// The hub is killed at each step: no file's text is lost, what is half way is known, and it is put back as it was, or the restore run again does that first and ends as it should have.
#[tokio::test] async fn a_restore_killed_at_any_step_is_put_back() {
    let mut n = 0; let mut half = vec![];
    loop {
        n += 1; let d = crate::plat::tmp::dir("undo-kill"); let top = every_kind(&d).await; let was = disk(&d); if !killed(&top, "the_restore_that_is_killed", n) { break }
        let now = disk(&d); let kept = d.join(".git/backplane-undo/o"); let aside: Vec<Vec<u8>> = if kept.exists() { disk(&kept).into_iter().map(|f| f.2).collect() } else { vec![] };
        for f in was.iter().filter(|f| f.1 != "dir") { assert!(now.contains(f) || aside.contains(&f.2), "{n}: {} is lost", f.0) }
        let cut = cut_here(&top); if now != was { half.push(n); if !d.join(".git/backplane-undo/o.done").exists() { assert!(cut.as_ref().is_some_and(|c| c.0 == "t" && c.1 > 0) || now.iter().filter(|f| f.1 != "dir").eq(was.iter().filter(|f| f.1 != "dir")), "{n}: {cut:?}") } }
        let done = d.join(".git/backplane-undo/o.done").exists();
        if n % 2 == 0 { let k = put_cut_back(&top).await.unwrap(); assert_eq!(k, cut.map_or(0, |c| c.1), "{n}"); if !done { assert_eq!(disk(&d), was, "{n}: as before the restore"); } assert_eq!(cut_here(&top), None) }
        let r = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert!(n % 2 == 1 || r.back == 0); for (p, t) in [("a.txt", "one\n"), ("gone/deep/g", "g\n"), ("to-dir", "file\n"), ("to-file/x", "x\n"), ("README.md", "r\n")] { assert_eq!(fs::read_to_string(d.join(p)).unwrap(), t, "{n}: {p}") } assert!(!d.join("new/n").exists() && !left(&d), "{n}");
        // the state kept is the one before the restore that was cut, not the half way one
        if !done { restore(&top, "t", &format!("{}-before-restore", snap_ref("t", 1)), "t", true).await.unwrap(); assert_eq!(disk(&d), was, "{n}: kept") }
    }
    println!("KILL {} steps, half restored after {half:?}", n - 1); assert!(n > 15 && half.len() > 5);
}
#[tokio::test] async fn the_putting_back_that_is_killed() {
    let Ok(top) = std::env::var("BP_KILL_TOP") else { return }; super::super::swap::fault::set(Path::new(&top), &[std::env::var("BP_KILL_AT").unwrap().parse().unwrap()], true);
    put_cut_back(&top).await.unwrap(); println!("not killed");
}
/// Killed in the restore, and again at each step of putting it back: the next one goes on from there.
#[tokio::test] async fn putting_back_may_itself_be_killed() {
    let mut seen = 0;
    for at in [12, 18, 24] { let mut n = 0; loop {
        n += 1; let d = crate::plat::tmp::dir("undo-kill2"); let top = every_kind(&d).await; let was = disk(&d); assert!(killed(&top, "the_restore_that_is_killed", at)); let cut = cut_here(&top);
        if !killed(&top, "the_putting_back_that_is_killed", n) { assert_eq!(disk(&d), was, "{at}"); break }
        let steps = fs::read_to_string(d.join(".git/backplane-undo/o.steps")).unwrap_or_default(); seen += 1; let k = put_cut_back(&top).await.unwrap(); assert!(cut.is_some_and(|c| k <= c.1)); let now = disk(&d); let differ: Vec<_> = now.iter().filter(|f| !was.contains(f)).map(|f| ("now", f)).chain(was.iter().filter(|f| !now.contains(f)).map(|f| ("was", f))).collect(); assert!(differ.is_empty(), "{at}, {n}: {differ:?}, the steps:\n{steps}"); assert!(!d.join(".git/backplane-undo").exists(), "{at}, {n}");
    } }
    println!("PUTBACK killed {seen} times"); assert!(seen > 8);
}
/// One of the files was changed since the kill (written, removed, a link or a folder in its place): nothing is touched, the old files are kept under their names, and the next call goes on.
#[tokio::test] async fn nothing_is_put_back_over_what_the_person_changed_since() {
    for how in ["written", "removed", "folder", "link", "elsewhere"] {
        if how == "link" && cfg!(windows) { continue }
        let d = crate::plat::tmp::dir("undo-since"); let top = every_kind(&d).await; let was = disk(&d);
        // killed at the last step, where the restore is declared done: every file is moved
        let at = { let e = crate::plat::tmp::dir("undo-since-count"); let t = every_kind(&e).await; super::super::swap::fault::set(Path::new(&t), &[], false); restore(&t, "t", &snap_ref("t", 1), "t", true).await.unwrap(); super::super::swap::fault::clear(Path::new(&t)) };
        assert!(killed(&top, "the_restore_that_is_killed", at)); let (_, n) = cut_here(&top).unwrap(); let a = d.join("a.txt"); assert_eq!(fs::read_to_string(&a).unwrap(), "one\n");
        match how { "written" => put(&d, "a.txt", "new\n"), "removed" => fs::remove_file(&a).unwrap(), "folder" => { fs::remove_file(&a).unwrap(); fs::create_dir(&a).unwrap() } "link" => { #[cfg(unix)] { fs::remove_file(&a).unwrap(); std::os::unix::fs::symlink("nowhere", &a).unwrap() } } _ => put(&d, "mine.txt", "mine\n") }
        let now = disk(&d);
        if how == "elsewhere" { assert_eq!(put_cut_back(&top).await, Ok(n)); let mut w = was; w.push(now.iter().find(|f| f.0 == "mine.txt").unwrap().clone()); w.sort(); assert_eq!(disk(&d), w, "a file of their own stays"); continue }
        let e = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap_err(); assert!(e.contains("changed since then: a.txt") && e.ends_with("No file was changed."), "{how}: {e}"); assert_eq!(disk(&d), now, "{how}");
        let kept = std::path::PathBuf::from(e.split_once("they are in ").unwrap().1.split_once(". Do this again").unwrap().0); assert!(was.iter().any(|f| f.0 == "to-file" && fs::read(kept.join("to-file")).is_ok_and(|t| t == f.2)), "{how}: {:?}", disk(&kept));
        restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); assert_eq!(fs::read_to_string(&a).unwrap(), "one\n", "{how}");
    }
}
/// The second hub came to the folder before it came to the lock in it: it moved away or removed what the first had put aside.
#[tokio::test] async fn a_restore_another_hub_begins_is_not_cleared_away() {
    for revert in [false, true] { let d = crate::plat::tmp::dir("undo-begins"); let top = every_kind(&d).await; snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap(); put(&d, "a.txt", "three\n"); let now = disk(&d);
        // (what a look at the files writes: the snapshot before the restore, and the thread's index)
        let index = || fs::read_dir(d.join(".git")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".index")).map(|e| (e.path(), fs::read(e.path()).unwrap())).collect::<std::collections::BTreeMap<_, _>>(); let index0 = index();
        let go = || async { if revert { git::checkpoint_revert(&top, "t", 0).await } else { restore(&top, "t", &snap_ref("t", 1), "t", true).await.err().unwrap_or_default() } };
        let other = fs::File::create(d.join(".git/backplane-undo-lock")).unwrap(); other.try_lock().unwrap();
        // it is at work in the folder, then it holds the lock and has not made the folder yet
        for made in [true, false] { if made { put(&d, ".git/backplane-undo/o/0", "an old file"); } else { fs::remove_dir_all(d.join(".git/backplane-undo")).unwrap(); }
            let e = go().await; assert_eq!(d.join(".git/backplane-undo/o/0").exists(), made, "the other's file: {e}"); assert_eq!(disk(&d), now); assert!(e.contains("another Backplane is restoring"), "{made} {e}");
            assert!(index() == index0 && git::run_ro(&top, &["rev-parse", "--verify", "-q", &format!("{}-before-restore", snap_ref("t", 1))]).await.code != 0, "looked at the files before it had the lock: {made}"); }
        other.unlock().unwrap(); let e = go().await; assert!(!e.contains("another Backplane"), "{e}"); assert_ne!(disk(&d), now);
    }
}
/// The second took its snapshot before the first had written: the first one's file was in neither list, and stayed.
#[tokio::test] async fn of_two_restores_at_once_the_later_one_is_whole() {
    let d = crate::plat::tmp::dir("undo-both"); let top = every_kind(&d).await;
    for (n, f) in [(1, "first.txt"), (2, "second.txt")] { put(&d, f, "x\n"); snapshot(&top, "t", &snap_ref("t", n), "m", true).await.unwrap(); fs::remove_file(d.join(f)).unwrap(); }
    let (r1, r2) = (snap_ref("t", 1), snap_ref("t", 2)); let (a, b) = tokio::join!(restore(&top, "t", &r1, "one", true), restore(&top, "t", &r2, "two", true)); a.unwrap(); b.unwrap();
    assert_ne!(d.join("first.txt").exists(), d.join("second.txt").exists(), "the files of both");
}
/// Another hub is at work there: it is not taken for one that was cut, and not put back.
#[tokio::test] async fn a_restore_another_hub_is_at_is_left_alone() {
    let d = crate::plat::tmp::dir("undo-other"); let top = every_kind(&d).await; assert!(killed(&top, "the_restore_that_is_killed", 18)); let now = disk(&d); let side = d.join(".git/backplane-undo"); assert!(cut_here(&top).is_some());
    let other = fs::OpenOptions::new().write(true).open(side.join("lock")).unwrap(); other.try_lock().unwrap(); assert_eq!(cut_here(&top), None);
    let e = restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap_err(); assert!(e.contains("another Backplane is restoring"), "{e}"); assert_eq!(disk(&d), now); other.unlock().unwrap(); assert!(put_cut_back(&top).await.unwrap() > 0);
    // said once, whatever folder of the project the thread is in
    assert!(killed(&top, "the_restore_that_is_killed", 18)); let f = [top.clone(), format!("{top}/new"), "/nowhere".into()].into_iter().collect(); assert_eq!(cut_restores(&f).len(), 1); assert!(cut_restores(&f).is_empty() && cut_here(&top).is_some());
}
/// Two worktrees whose names in git differ in a no-break space at the end only: each has its own git folder, however it is asked for.
#[cfg(unix)] #[tokio::test] async fn a_worktrees_git_folder_is_never_another_ones() {
    let d = crate::plat::tmp::dir("undo-nbsp"); let top = every_kind(&d).await;
    let (odd, plain, code) = (format!("{top}/wt/code\u{a0}"), format!("{top}/wt/plain"), format!("{top}/wt/code"));
    git(&d, &["worktree", "add", "-q", "--detach", &odd]); git(&d, &["worktree", "move", &odd, &plain]); git(&d, &["worktree", "add", "-q", "--detach", &code]);
    for (w, name) in [(&plain, "code\u{a0}"), (&code, "code")] { for g in [git_dir_fast(w).await.unwrap(), git::own_git_dir(w).await.unwrap()] { assert!(g.ends_with(&format!("/worktrees/{name}")), "{w}: {g:?}") } }
}

/// A disk of 8 MB that is really full, with less or more room left (Linux, where a user may mount one for itself; elsewhere the failing steps stand for it).
#[cfg(target_os = "linux")] #[tokio::test] async fn a_restore_on_a_full_disk_is_whole_or_nothing() {
    if let Ok(d) = std::env::var("BP_FULL_DISK") {
        let d = Path::new(&d); let big = "a line that packs well\n".repeat(50_000); git(d, &["init", "-q", "-b", "main"]); put(d, "a.txt", "one\n"); put(d, "big", &big); put(d, "gone", "g\n"); git(d, &["add", "."]); git(d, &["commit", "-qm", "i"]);
        let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); snapshot(&top, "t", &snap_ref("t", 1), "m", true).await.unwrap(); let (mut no, mut yes) = (0, 0);
        for room in [0usize, 8, 40, 100, 300, 700, 1000, 1100, 1200, 1300, 1500, 2500] {
            put(d, "a.txt", "two\n"); put(d, "big", "small\n"); let _ = fs::remove_file(d.join("gone")); put(d, "new", "n\n"); let was = disk(d);
            // filled up to the last page, then `room` KB given back
            use std::io::Write; let mut f = fs::File::create(d.join(".git/fill")).unwrap(); while f.write_all(&[7; 4096]).is_ok() {} let n = f.metadata().unwrap().len(); f.set_len(n.saturating_sub(room as u64 * 1024)).unwrap();
            let r = restore(&top, "t", &snap_ref("t", 1), "t", true).await; fs::remove_file(d.join(".git/fill")).unwrap();
            match r { Ok(_) => { yes += 1; assert_eq!((fs::read_to_string(d.join("big")).unwrap(), fs::read_to_string(d.join("a.txt")).unwrap(), d.join("gone").exists(), d.join("new").exists()), (big.clone(), "one\n".into(), true, false), "{room}") } Err(e) => { no += 1; println!("room {room} KB: {}", e.lines().next().unwrap()); assert!(e.contains("No file was changed."), "{e}"); assert_eq!(disk(d), was, "{room}") } } assert!(!left(d), "{room}");
        }
        println!("FULL refused {no}, restored {yes}"); assert!(no > 2 && yes > 0); return
    }
    let d = crate::plat::tmp::dir("undo-full"); let o = Command::new("unshare").args(["-Urm", "sh", "-c", "mount -t tmpfs -o size=8m none \"$BP_FULL_DISK\" || exit 77; exec \"$0\" --exact files::snapshot::restore_tests::a_restore_on_a_full_disk_is_whole_or_nothing --nocapture"]).arg(std::env::current_exe().unwrap()).env("BP_FULL_DISK", &*d).output();
    match o { Ok(o) if o.status.success() => print!("{}", String::from_utf8_lossy(&o.stdout)), Ok(o) if o.status.code() == Some(101) => panic!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), o => println!("FULL not run: no disk of its own here ({:?})", o.map(|o| String::from_utf8_lossy(&o.stderr).into_owned())) }
}

// ---- random work, the same in two copies: one restored as here, one as before this change (`old_way`)
struct Dice(u64);
impl Dice { fn roll(&mut self, n: usize) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 11) as usize % n } fn of<'a, T>(&mut self, v: &'a [T]) -> &'a T { let i = self.roll(v.len()); &v[i] } }
/// Git with a fixed time, so that both copies get the same commits; it may fail, in both.
fn try_git(d: &Path, a: &[&str]) -> bool { Command::new("git").arg("-C").arg(d).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", "-c", "advice.addEmbeddedRepo=false"]).args(a).env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z").env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z").output().unwrap().status.success() }
fn wipe(p: &Path) { match fs::symlink_metadata(p) { Ok(m) if m.is_dir() => { let _ = fs::remove_dir_all(p); } Ok(_) => { let _ = fs::remove_file(p); } Err(_) => {} } }
/// Room for `p`: whatever is there goes, and a file or link where a folder is to be.
fn room(d: &Path, p: &str) { let mut at = d.to_path_buf(); for c in Path::new(p).parent().into_iter().flat_map(Path::components) { at.push(c); if !fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) { wipe(&at); let _ = fs::create_dir(&at); } } wipe(&d.join(p)) }
const NAMES: [&str; 16] = ["a.txt", "B.txt", "sub/c", "sub/deep/d.crlf", "x y/ü.txt", "run.sh", "k.log", "dir", "dir/e", "dir/e/f", "sub", "z/1", "z/2", "z/n.log", "mod", "Docs/Read.me"];
/// One piece of work in both copies: `(what, for each copy)`.
fn work(r: &mut Dice, both: [&Path; 2]) -> &'static str {
    let files: Vec<String> = disk(both[0]).into_iter().filter(|f| f.1 != "dir" && !f.0.contains(".git")).map(|f| f.0.replace('\\', "/")).collect(); let any = if files.is_empty() { "a.txt".into() } else { r.of(&files).clone() }; let name = *r.of(&NAMES);
    let text = format!("{}\n{}", r.roll(1000), "line\n".repeat(r.roll(4))); let k = r.roll(20); let ignore = *r.of(&["*.log\n", "*.log\nz/\n", "\n"]); let to = *r.of(&["a.txt", "sub", "nowhere", "../out"]);
    let mut what = "";
    for d in both { what = match k {
        0..=5 => { room(d, name); fs::write(d.join(name), &text).unwrap(); "write" }
        6 | 7 => { if d.join(&any).is_file() { fs::write(d.join(&any), &text).unwrap() } "edit" }
        8 | 9 => { wipe(&d.join(&any)); "delete" }
        10 => { if name != any && !name.starts_with(&format!("{any}/")) && !any.starts_with(&format!("{name}/")) && fs::symlink_metadata(d.join(&any)).is_ok() { let hold = d.join("between"); fs::rename(d.join(&any), &hold).unwrap(); room(d, name); fs::rename(&hold, d.join(name)).unwrap(); } "rename" }
        11 | 12 => { let p = d.join(&any); if let (Ok(_), Some(n)) = (fs::symlink_metadata(&p), p.file_name()) { let n = n.to_string_lossy(); let o = if n.chars().any(|c| c.is_ascii_lowercase()) { n.to_ascii_uppercase() } else { n.to_ascii_lowercase() }; fs::rename(&p, d.join("between")).unwrap(); let q = p.with_file_name(&o); wipe(&q); fs::rename(d.join("between"), q).unwrap(); } "case" }
        13 => { #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let p = d.join(&any); if let Ok(m) = fs::symlink_metadata(&p) { if m.is_file() { fs::set_permissions(&p, fs::Permissions::from_mode(if m.permissions().mode() & 0o100 != 0 { m.permissions().mode() & !0o111 } else { m.permissions().mode() | (m.permissions().mode() & 0o444) >> 2 })).unwrap() } } } "chmod" }
        14 => { #[cfg(unix)] { room(d, name); std::os::unix::fs::symlink(to, d.join(name)).unwrap(); } "link" }
        15 => { try_git(d, &["add", "-A"]); try_git(d, &["commit", "-qm", "c"]); "commit" }
        16 => { try_git(d, &["add", "--", &any]); "stage" }
        17 => { fs::write(d.join(".gitignore"), ignore).unwrap(); "ignore" }
        18 => { if try_git(d, &["update-index", "--skip-worktree", "--", &any]) { wipe(&d.join(&any)) } "sparse" }
        _ => { room(d, "mod"); fs::create_dir_all(d.join("mod")).unwrap(); try_git(&d.join("mod"), &["init", "-q", "-b", "main"]); fs::write(d.join("mod/m"), &text).unwrap(); try_git(&d.join("mod"), &["add", "."]); try_git(&d.join("mod"), &["commit", "-qm", "m"]); try_git(d, &["add", "mod"]); "submodule" }
    } }
    let _ = to; what
}
/// A restore as it was before this change.
async fn old_way(top: &str, to: &str) -> Result<(), String> {
    snapshot(top, "t", &format!("{to}-before-restore"), "m", true).await?; let (now, want) = (files_of(top, &format!("{to}-before-restore")).await?, files_of(top, to).await?); let idx = format!("{top}/.git/old-way"); let d = Path::new(top); let _ = fs::remove_file(&idx);
    ok(g(top, Some(&idx), &["read-tree", to]).await, "read-tree")?; ok(g(top, Some(&idx), &["checkout-index", "-a", "-f"]).await, "checkout-index")?; let gone: Vec<&String> = now.difference(&want).collect();
    for p in &gone { let _ = fs::remove_file(d.join(p)); } for p in &gone { let mut q = d.join(p); while q.pop() && q != d { if fs::remove_dir(&q).is_err() { break } } }
    let _ = snapshot(top, "t", &format!("{to}-restored"), "m", true).await; Ok(()) // `restore` says so when this one fails, and is done all the same
}
fn same_again(from: &Path, to: &Path) { for e in fs::read_dir(to).unwrap().flatten() { if e.file_name() != ".git" { wipe(&e.path()) } } fn copy(a: &Path, b: &Path, top: bool) { for e in fs::read_dir(a).unwrap().flatten() { if top && e.file_name() == ".git" { continue } let (p, q) = (e.path(), b.join(e.file_name())); let m = fs::symlink_metadata(&p).unwrap(); if m.is_dir() { fs::create_dir(&q).unwrap(); copy(&p, &q, false) } else if m.file_type().is_symlink() { #[cfg(unix)] std::os::unix::fs::symlink(fs::read_link(&p).unwrap(), &q).unwrap(); } else { fs::copy(&p, &q).unwrap(); } } } copy(from, to, true) }
/// The same for "revert to turn".
async fn old_revert(top: &str, to: &str) -> Result<(), String> {
    let idx = format!("{top}/.git/old-way"); let _ = fs::remove_file(&idx); let real = format!("{top}/.git/index");
    // with its time, as the hub copies it: git reads a file again that is as young as its index
    if fs::copy(&real, &idx).is_ok() { fs::OpenOptions::new().write(true).open(&idx).unwrap().set_modified(fs::metadata(&real).unwrap().modified().unwrap()).unwrap() } ok(g(top, Some(&idx), &["add", "-A"]).await, "add")?; ok(g(top, Some(&idx), &["read-tree", "-u", "--reset", &format!("{to}^{{tree}}")]).await, "read-tree").map(|_| ())
}
async fn mark(top: &str, n: u64, revert: bool) -> Result<(), String> { if revert { git::checkpoint_capture(top, "t", n).await.map(|_| ()) } else { snapshot(top, "t", &snap_ref("t", n), "m", true).await.map(|_| ()) } }
fn said(e: String) -> Result<(), String> { if e.is_empty() { Ok(()) } else { Err(e) } }
/// (restores compared, those where only the old way lost a file to the case of its name, those both refused, those only refused here: `over`)
async fn random_work(seed: u64, steps: usize, revert: bool) -> (usize, usize, usize, usize) {
    let t = crate::plat::tmp::dir("undo-random"); let (a, b) = (t.join("here"), t.join("before")); let mut r = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1); let (mut n, mut case, mut no, mut kept) = (0, 0, 0, 0); let mut log: Vec<String> = vec![];
    for d in [&a, &b] { fs::create_dir(d).unwrap(); git(d, &["init", "-q", "-b", "main"]); put(d, ".gitattributes", "*.crlf text eol=crlf\n"); put(d, "a.txt", "one\n"); try_git(d, &["add", "."]); try_git(d, &["commit", "-qm", "i"]); }
    let (ta, tb) = (top_of(&a.to_string_lossy()).await.unwrap().unwrap(), top_of(&b.to_string_lossy()).await.unwrap().unwrap()); let ignores = a.join("A.TXT").exists(); let mut turns = 0;
    for s in 0..steps {
        for _ in 0..1 + r.roll(4) { log.push(work(&mut r, [&a, &b]).into()) } assert_eq!(disk(&a), disk(&b), "seed {seed} step {s}: the work itself {log:?}");
        if turns == 0 || r.roll(3) == 0 { let (x, y) = (mark(&ta, turns + 1, revert).await, mark(&tb, turns + 1, revert).await); assert_eq!(x.is_ok(), y.is_ok(), "seed {seed} step {s}: {log:?}\nhere {x:?}\nbefore {y:?}"); if x.is_ok() { turns += 1; log.push(format!("SNAPSHOT {turns}")) } continue }
        let k = 1 + r.roll(turns as usize) as u64; let to = if revert { git::checkpoint_ref("t", k) } else { snap_ref("t", k) }; let was = disk(&a); let index = [git(&a, &["ls-files", "-s", "-t"]), git(&b, &["ls-files", "-s", "-t"])]; log.push(format!("RESTORE {}", to.rsplit('/').next().unwrap()));
        let (x, y) = if revert { (said(plain(git::checkpoint_revert(&ta, "t", k).await)), old_revert(&tb, &to).await) } else { (restore(&ta, "t", &to, "t", true).await.map(|_| ()), old_way(&tb, &to).await) }; let (da, db) = (disk(&a), disk(&b)); let at = || format!("seed {seed} step {s}: {log:?}\nhere {x:?}\nbefore {y:?}");
        assert_eq!(index, [git(&a, &["ls-files", "-s", "-t"]), git(&b, &["ls-files", "-s", "-t"])], "the person's index, {}", at()); assert_eq!(index[0], index[1], "{}", at()); n += 1;
        // and a file of the person's in the place of a submodule left out, where the turn has something too: the old way wrote over it
        let over = |e: &String| revert && e.split_once(" was changed on disk, and git leaves it out").is_some_and(|(p, _)| { let p = p.trim_start_matches("error: "); let (l, is) = (git(&a, &["ls-files", "-s", "-t", "--", p]), fs::symlink_metadata(a.join(p))); !is.unwrap().is_dir() && l.starts_with("S 160000") });
        if let Err(e) = &x { assert!(y.is_err() || over(e), "{}", at()); if y.is_ok() { kept += 1 } else { no += 1 } assert_eq!(da, was, "{}", at()); same_again(&a, &b); continue }
        if da != db || y.is_err() {
            // only where the disk ignores case may they differ: the old way lost files there. Here each is there, with the snapshot's text
            let want = files_of(&ta, &to).await.unwrap(); let other: Vec<_> = da.iter().filter(|f| !db.contains(f)).map(|f| ("here", f)).chain(db.iter().filter(|f| !da.contains(f)).map(|f| ("before", f))).map(|(w, f)| (w, &f.0, &f.1, String::from_utf8_lossy(&f.2).into_owned())).collect(); assert!(ignores, "{}\ndiffer: {other:?}", at());
            for p in &want { if want.iter().any(|q| q != p && q.to_lowercase() == p.to_lowercase()) { continue }
                // left out by sparse checkout and the same in the turn: not touched, whatever is there
                if revert && git(&a, &["ls-files", "-s", "-t", "--", p]).starts_with(&format!("S {}", git(&a, &["ls-tree", &to, "--", p]).replace("blob ", "").replace("commit ", "").split('\t').next().unwrap())) { let q = p.replace('/', std::path::MAIN_SEPARATOR_STR); assert_eq!(da.iter().find(|f| f.0 == q), was.iter().find(|f| f.0 == q), "{p}, {}", at()); continue }
                assert!(fs::symlink_metadata(a.join(p)).is_ok(), "{p} is missing, {}", at()); if fs::symlink_metadata(a.join(p)).unwrap().is_file() { let h = git(&a, &["hash-object", p]); assert_eq!(h, git(&a, &["rev-parse", &format!("{to}:{p}")]), "{p}, {}", at()) } }
            case += 1; same_again(&a, &b);
        }
    }
    (n, case, no, kept)
}
async fn random_part(seeds: std::ops::Range<u64>, steps: usize, revert: bool) {
    let t = std::time::Instant::now(); let mut all = vec![]; for s in seeds { all.push(tokio::spawn(random_work(s, steps, revert))) } let mut sum = (0, 0, 0, 0); for j in all { let x = j.await.unwrap(); sum = (sum.0 + x.0, sum.1 + x.1, sum.2 + x.2, sum.3 + x.3) }
    println!("RANDOM {} {} the same as before, {} where the old way lost a file to the case of its name, {} refused by both, {} refused only here (the old way wrote over a file no checkpoint has), {} s", sum.0 - sum.1 - sum.2 - sum.3, if revert { "reverts" } else { "restores" }, sum.1, sum.2, sum.3, t.elapsed().as_secs());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn random_work_is_restored_as_before() { if cfg!(windows) { random_part(0..2, 8, false).await } else { random_part(0..4, 15, false).await } } // starting git is slow there
#[ignore = "about a minute each"] #[tokio::test(flavor = "multi_thread", worker_threads = 8)] async fn random_work_long_1() { random_part(100..108, 150, false).await }
#[ignore = "about a minute each"] #[tokio::test(flavor = "multi_thread", worker_threads = 8)] async fn random_work_long_2() { random_part(200..208, 150, false).await }
#[ignore = "about a minute each"] #[tokio::test(flavor = "multi_thread", worker_threads = 8)] async fn random_work_long_3() { random_part(300..308, 150, false).await }
#[ignore = "about a minute each"] #[tokio::test(flavor = "multi_thread", worker_threads = 8)] async fn random_work_long_4() { random_part(400..408, 150, false).await }
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn random_work_is_reverted_as_before() { if cfg!(windows) { random_part(0..2, 8, true).await } else { random_part(0..4, 15, true).await } } // starting git is slow there
#[ignore = "about a minute each"] #[tokio::test(flavor = "multi_thread", worker_threads = 8)] async fn random_reverts_long_1() { random_part(100..108, 150, true).await }
#[ignore = "about a minute each"] #[tokio::test(flavor = "multi_thread", worker_threads = 8)] async fn random_reverts_long_2() { random_part(200..208, 150, true).await }
#[ignore = "about a minute each"] #[tokio::test(flavor = "multi_thread", worker_threads = 8)] async fn random_reverts_long_3() { random_part(300..308, 150, true).await }
#[ignore = "about a minute each"] #[tokio::test(flavor = "multi_thread", worker_threads = 8)] async fn random_reverts_long_4() { random_part(400..408, 150, true).await }

/// "Revert to turn" (git.rs `checkpoint_revert`) stops as cleanly: the person committed a new text of the filtered file, or removed it, since.
#[tokio::test] async fn a_revert_to_a_turn_is_whole_or_changes_nothing() {
    for required in [true, false] {
        let (d, top) = filtered("revert-same", required).await; git::checkpoint_capture(&top, "t", 0).await.unwrap(); let was = disk(&d); a_turn(&d);
        assert_eq!(plain(git::checkpoint_revert(&top, "t", 0).await), ""); assert_eq!(disk(&d), was); assert!(!left(&d));
        for gone in [false, true] {
            a_turn(&d); if gone { git(&d, &["rm", "-qf", "a.enc"]); } else {
                put(&d, "a.enc", "a longer secret\n"); fs::OpenOptions::new().write(true).open(d.join("a.enc")).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60)).unwrap(); git(&d, &["add", "a.enc"]);
            }
            git(&d, &["commit", "-qm", "mine"]); let was = disk(&d); let e = plain(git::checkpoint_revert(&top, "t", 0).await);
            assert!(e.starts_with("error: a.enc (filter \"enc\") changed since") && e.ends_with("No file was changed."), "required {required}, gone {gone}: {e}"); assert_eq!(disk(&d), was);
            put(&d, "a.txt", "one\n"); put(&d, "gone.txt", "back\n"); let _ = fs::remove_dir_all(d.join("new"));
        }
    }
}
/// A turn's checkpoint says which filtered files it holds as they were on disk, as a snapshot does: those are reverted, others never.
#[tokio::test] async fn a_revert_writes_a_filtered_file_only_when_the_checkpoint_lists_it() {
    let (d, top) = filtered("revert-exact", false).await; put(&d, "sub/b.enc", "exact\r\n"); let was = disk(&d); let r = git::checkpoint_ref("t", 0);
    git::checkpoint_capture(&d.join("sub").to_string_lossy(), "t", 0).await.unwrap(); assert_eq!(listed(&d, &r).into_iter().map(|x| x.0).collect::<Vec<_>>(), ["sub/b.enc"], "also when taken in a folder of the project");
    assert_eq!(message(&d, &r).lines().next(), Some("backplane checkpoint t turn 0")); a_turn(&d); put(&d, "sub/b.enc", "the turn's\n"); assert_eq!(plain(git::checkpoint_revert(&top, "t", 0).await), ""); assert_eq!(disk(&d), was); assert!(!left(&d));
    // both kinds changed: refused as a whole
    a_turn(&d); put(&d, "sub/b.enc", "y\n"); put(&d, "a.enc", "x\n"); let now = disk(&d); let e = plain(git::checkpoint_revert(&top, "t", 0).await);
    assert!(e.starts_with("error: a.enc (filter \"enc\") changed since") && e.ends_with("No file was changed."), "{e}"); assert_eq!(disk(&d), now);
    // a checkpoint from before the list
    let o = Command::new("git").arg("-C").arg(&*d).args(["commit-tree", "-m", "backplane checkpoint t turn 0", &format!("{r}^{{tree}}")]).envs(AUTHOR).output().unwrap(); git(&d, &["update-ref", &r, String::from_utf8_lossy(&o.stdout).trim()]);
    let e = plain(git::checkpoint_revert(&top, "t", 0).await); assert!(e.contains("from before the update") && e.ends_with("No file was changed."), "{e}"); assert_eq!(disk(&d), now);
    // without the filter: as before
    git(&d, &["config", "--unset", "filter.enc.clean"]); git(&d, &["config", "--unset", "filter.enc.smudge"]); git::checkpoint_capture(&top, "t", 1).await.unwrap(); assert_eq!(message(&d, &git::checkpoint_ref("t", 1)), "backplane checkpoint t turn 1");
}
/// The same project and turn twice: one reverted, one with the git command a revert ran before.
#[tokio::test] async fn a_revert_of_an_ordinary_repository_gives_the_same_bytes_as_before() {
    let d = crate::plat::tmp::dir("revert-plain"); let mut got = vec![];
    for n in ["now", "before"] {
        let d = d.join(n); fs::create_dir(&d).unwrap(); git(&d, &["init", "-q", "-b", "main"]);
        for (p, t) in [(".gitattributes", "*.crlf text eol=crlf\n"), (".gitignore", "*.log\n"), ("a.txt", "one\n"), ("same.txt", "s\n"), ("t.crlf", "a\r\nb\r\n"), ("dir/deep/x", "x\n"), ("to-dir", "file\n"), ("to-file/x", "x\n"), ("ünï/f g", "n\n")] { put(&d, p, t) }
        git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap();
        put(&d, "a.txt", "two\n"); fs::remove_dir_all(d.join("dir")).unwrap(); fs::remove_file(d.join("to-dir")).unwrap(); put(&d, "to-dir/y", "y\n"); fs::remove_dir_all(d.join("to-file")).unwrap(); put(&d, "to-file", "f\n"); put(&d, "new/one", "1\n"); put(&d, "new/kept.log", "ignored\n"); put(&d, "t.crlf", "c\r\n"); fs::remove_file(d.join("ünï/f g")).unwrap();
        if n == "now" { assert_eq!(plain(git::checkpoint_revert(&top, "t", 0).await), "") } else {
            let idx = d.join(".git/old").to_string_lossy().into_owned(); fs::copy(d.join(".git/index"), &idx).unwrap(); ok(g(&top, Some(&idx), &["add", "-A"]).await, "add").unwrap();
            ok(g(&top, Some(&idx), &["read-tree", "-u", "--reset", &format!("{}^{{tree}}", git::checkpoint_ref("t", 0))]).await, "read-tree").unwrap();
        }
        got.push(disk(&d));
    }
    assert_eq!(got[0], got[1]);
}

/// Only the case of a name differs: `/restore` has the cases, a revert goes the same way.
#[tokio::test] async fn a_revert_keeps_a_file_whose_name_changed_only_in_case() {
    for (then, now) in [("README.md", "readme.md"), ("Docs/a", "docs/a"), ("caf\u{e9}.txt", "cafe\u{301}.txt")] { for edited in [false, true] {
        let d = crate::plat::tmp::dir("revert-case"); git(&d, &["init", "-q", "-b", "main"]); put(&d, then, "text\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap();
        let (a, b) = (then.split('/').next().unwrap(), now.split('/').next().unwrap()); fs::rename(d.join(a), d.join("between")).unwrap(); fs::rename(d.join("between"), d.join(b)).unwrap(); if edited { put(&d, now, "new text\n") }
        git(&d, &["-c", "core.ignorecase=false", "-c", "core.precomposeunicode=false", "rm", "-q", "--cached", then]); git(&d, &["-c", "core.ignorecase=false", "-c", "core.precomposeunicode=false", "add", "."]); git(&d, &["commit", "-qm", "renamed"]);
        assert_eq!(plain(git::checkpoint_revert(&top, "t", 0).await), ""); assert_eq!(fs::read_to_string(d.join(then)).ok().as_deref(), Some("text\n"), "{then}, edited {edited}"); assert_eq!(disk(&d).iter().filter(|f| f.1 != "dir").count(), 1); assert!(!left(&d));
    } }
}
#[tokio::test] async fn whichever_step_of_a_revert_fails_it_is_whole_or_nothing() {
    let d = crate::plat::tmp::dir("revert-each"); let top = every_kind(&d).await; let was = disk(&d); let mut n = 0; // a checkpoint of what is there, then back to the start and on to it
    git::checkpoint_capture(&top, "t", 0).await.unwrap(); restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); let now = disk(&d);
    loop {
        n += 1; super::super::swap::fault::set(Path::new(&top), &[n], false); let e = plain(git::checkpoint_revert(&top, "t", 0).await); let seen = super::super::swap::fault::clear(Path::new(&top)); assert!(!left(&d), "{n}");
        if seen < n { assert_eq!(e, ""); break } assert!(e.ends_with("No file was changed."), "{n}: {e}"); assert_eq!(disk(&d), now, "{n}: {e}");
    }
    assert!(n > 12, "{n}"); assert_eq!(disk(&d), was); println!("{n} steps of a revert");
}
/// A file a sparse checkout leaves out: untouched while the turn has the same text, else written or removed, and nothing at all when the person changed it on disk.
#[tokio::test] async fn a_revert_treats_a_file_the_checkout_leaves_out_as_git_does() {
    for (on_disk, now, then) in [(None, "new\n", "old\n"), (Some("new\n"), "new\n", "old\n"), (Some("mine, longer\n"), "new\n", "old\n"), (Some("mine, longer\n"), "same\n", "same\n"), (None, "new\n", ""), (Some("new\n"), "new\n", ""), (Some("mine, longer\n"), "new\n", "")] {
        let d = crate::plat::tmp::dir("revert-sparse"); git(&d, &["init", "-q", "-b", "main"]); put(&d, "a.txt", "one\n"); if !then.is_empty() { put(&d, "sub/c", then) } git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap();
        put(&d, "a.txt", "two\n"); if now != then { put(&d, "sub/c", now) } git(&d, &["add", "."]); git(&d, &["commit", "-qm", "j"]); git(&d, &["update-index", "--skip-worktree", "sub/c"]);
        match on_disk { None => fs::remove_file(d.join("sub/c")).unwrap(), Some(t) if t != now => put(&d, "sub/c", t), _ => {} }
        let was = disk(&d); let e = plain(git::checkpoint_revert(&top, "t", 0).await); let has = fs::read_to_string(d.join("sub/c")).ok(); let at = format!("{on_disk:?} {now:?} {then:?}: {e}");
        if on_disk.is_some_and(|t| t != now) && now != then { assert!(e.contains("sub/c") && e.ends_with("No file was changed."), "{at}"); assert_eq!(disk(&d), was, "{at}"); continue }
        assert_eq!(e, "", "{at}"); assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "one\n"); assert_eq!(has.as_deref(), if now == then { on_disk } else if then.is_empty() { None } else { Some(then) }, "{at}");
    }
}
/// Something else is where the checkout leaves a file or a submodule out: it is in no checkpoint, so it is never written over.
#[tokio::test] async fn a_revert_keeps_what_is_in_the_place_of_something_left_out() {
    // (left out, what is there now, the turn has it, the revert is done)
    for (left, there, had, done) in [("file", "folder", true, false), ("file", "folder", false, false), ("submodule", "file", false, true), ("submodule", "file", true, false), ("submodule", "folder", false, true)] {
        let d = crate::plat::tmp::dir("revert-place"); git(&d, &["init", "-q", "-b", "main"]); put(&d, "a.txt", "one\n"); if had { put(&d, "p", "old\n") } git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap();
        put(&d, "a.txt", "two\n"); wipe(&d.join("p")); if left == "file" { put(&d, "p", "new\n") } else { put(&d, "p/m", "m\n"); let m = d.join("p"); git(&m, &["init", "-q", "-b", "main"]); git(&m, &["add", "."]); git(&m, &["commit", "-qm", "m"]); }
        try_git(&d, &["add", "."]); git(&d, &["commit", "-qm", "j"]); git(&d, &["update-index", "--skip-worktree", "p"]); wipe(&d.join("p")); if there == "file" { put(&d, "p", "mine\n") } else { fs::create_dir(d.join("p")).unwrap() }
        let was = disk(&d); let e = plain(git::checkpoint_revert(&top, "t", 0).await); let at = format!("{left} {there} {had}: {e}");
        if !done { assert!(e.starts_with("error: p was changed on disk") && e.ends_with("No file was changed."), "{at}"); assert_eq!(disk(&d), was, "{at}"); continue }
        assert_eq!(e, "", "{at}"); assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "one\n", "{at}"); if there == "file" { assert_eq!(fs::read_to_string(d.join("p")).unwrap(), "mine\n", "{at}") }
    }
}
/// The turn has a submodule where now a folder of files is, or the same submodule under another case: its folder is there again, empty, as git leaves it.
#[tokio::test] async fn a_revert_leaves_the_folder_of_a_submodule() {
    for now in ["p/x", "P"] {
        let d = crate::plat::tmp::dir("revert-sub"); git(&d, &["init", "-q", "-b", "main"]); put(&d, "a.txt", "one\n"); put(&d, "p/m", "m\n"); let m = d.join("p"); git(&m, &["init", "-q", "-b", "main"]); git(&m, &["add", "."]); git(&m, &["commit", "-qm", "m"]);
        try_git(&d, &["add", "."]); git(&d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap(); let id = git(&d, &["rev-parse", "HEAD:p"]);
        wipe(&m); git(&d, &["rm", "-q", "--cached", "p"]); put(&d, "a.txt", "two\n"); if now == "P" { fs::create_dir(d.join("P")).unwrap(); git(&d, &["update-index", "--add", "--cacheinfo", &format!("160000,{id},P")]); } else { put(&d, now, "x\n"); }
        assert_eq!(plain(git::checkpoint_revert(&top, "t", 0).await), "", "{now}"); assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "one\n", "{now}"); assert!(d.join("p").is_dir() && fs::read_dir(d.join("p")).unwrap().next().is_none(), "{now}: {:?}", disk(&d));
    }
}
#[tokio::test] async fn the_revert_that_is_killed() {
    let Ok(top) = std::env::var("BP_KILL_TOP") else { return }; super::super::swap::fault::set(Path::new(&top), &[std::env::var("BP_KILL_AT").unwrap().parse().unwrap()], true);
    assert_eq!(plain(git::checkpoint_revert(&top, "t", 0).await), ""); println!("not killed");
}
/// As for `/restore`: a revert killed at any step is put back as it was, or run again ends as it should have.
#[tokio::test] async fn a_revert_killed_at_any_step_is_put_back() {
    let mut n = 0; let mut half = 0;
    loop {
        n += 1; let d = crate::plat::tmp::dir("revert-kill"); let top = every_kind(&d).await; let was = disk(&d); git::checkpoint_capture(&top, "t", 1).await.unwrap(); restore(&top, "t", &snap_ref("t", 1), "t", true).await.unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap(); let first = disk(&d);
        assert_eq!(plain(git::checkpoint_revert(&top, "t", 1).await), ""); assert_eq!(disk(&d), was); if !killed(&top, "the_revert_that_is_killed", n) { assert_eq!(disk(&d), first); break }
        let now = disk(&d); let done = d.join(".git/backplane-undo/o.done").exists(); if now != was { half += 1; assert_eq!(git(&d, &["show", &format!("{}:a.txt", revert_ref("t", last_revert(&top, "t").await.unwrap()))]), "two", "{n}: kept before the first file changed") }
        if n % 2 == 0 { let cut = cut_here(&top); assert_eq!(put_cut_back(&top).await.unwrap(), cut.map_or(0, |c| { assert_eq!(c.0, "t"); c.1 }), "{n}"); if !done { assert_eq!(disk(&d), was, "{n}") } }
        assert_eq!(plain(git::checkpoint_revert(&top, "t", 0).await), "", "{n}"); assert_eq!(disk(&d), first, "{n}"); assert!(!d.join(".git/backplane-undo").exists(), "{n}");
    }
    println!("KILL {} steps of a revert, {half} half way", n - 1); assert!(n > 15 && half > 5);
}

#[tokio::test]
async fn r126_commit_does_not_finish_a_conflicted_merge() {
    let d = crate::plat::tmp::dir("merge-busy");
    git(&d, &["init", "-qb", "main"]);
    git(&d, &["config", "user.name", "Test"]); git(&d, &["config", "user.email", "test@example.com"]);
    put(&d, "file", "original"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "base"]);
    git(&d, &["checkout", "-qb", "side"]); put(&d, "file", "side"); git(&d, &["commit", "-qam", "side"]);
    git(&d, &["checkout", "-q", "main"]); put(&d, "file", "main"); git(&d, &["commit", "-qam", "main"]);
    assert!(!try_git(&d, &["merge", "side"]));
    let top = d.to_str().unwrap();
    let state = || (git(&d, &["rev-parse", "HEAD"]), git(&d, &["ls-files", "-u"]), disk(&d));
    let before = state(); assert!(!before.1.is_empty());
    let result = git::act(top, "commit", "mine", "", "").await;
    assert!(git::failed(&result) && result.contains("git merge --abort"), "{result}");
    assert_eq!(state(), before); assert!(d.join(".git/MERGE_HEAD").exists());
}


#[tokio::test]
async fn r126_only_a_solved_merge_can_be_committed() {
    for keep_ours in [true, false] {
        let d = crate::plat::tmp::dir("merge-solved");
        git(&d, &["init", "-qb", "main"]);
        git(&d, &["config", "user.name", "Test"]); git(&d, &["config", "user.email", "test@example.com"]);
        put(&d, "file", "original\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "base"]);
        git(&d, &["checkout", "-qb", "side"]); put(&d, "file", "side\n"); git(&d, &["commit", "-qam", "side"]);
        git(&d, &["checkout", "-q", "main"]); put(&d, "file", "main\n"); git(&d, &["commit", "-qam", "main"]);
        assert!(!try_git(&d, &["merge", "side"]));
        let top = d.to_str().unwrap();
        git(&d, &["add", "file"]);
        let result = git::act(top, "commit", "mine", "", "").await;
        assert!(git::failed(&result) && result.contains("git merge --abort"), "{result}");
        put(&d, "file", if keep_ours { "main\n" } else { "both\n" }); git(&d, &["add", "file"]);
        let result = git::act(top, "commit", "mine", "", "").await;
        assert!(!git::failed(&result), "{result}");
        assert_eq!(git(&d, &["log", "-1", "--format=%P"]).split_whitespace().count(), 2);
        assert!(!d.join(".git/MERGE_HEAD").exists());
    }
}

#[tokio::test]
async fn r126_commit_leaves_paused_operations_unstaged() {
    let d = crate::plat::tmp::dir("commit-paused");
    git(&d, &["init", "-qb", "main"]);
    put(&d, "file", "base"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "base"]);
    put(&d, "file", "changes");
    for (marker, hint) in [("rebase-merge", "git rebase --continue"), ("rebase-apply", "git rebase --continue"),
        ("CHERRY_PICK_HEAD", "git cherry-pick --continue"), ("REVERT_HEAD", "git revert --continue"), ("BISECT_START", "git bisect")] {
        let p = d.join(".git").join(marker);
        fs::write(&p, "state").unwrap();
        let result = git::act(d.to_str().unwrap(), "commit", "mine", "", "").await;
        assert!(git::failed(&result) && result.contains(hint) && result.contains(&hint.replace("--continue", "--abort")), "{marker}: {result}");
        fs::remove_file(p).unwrap();
        assert_eq!(git(&d, &["diff", "--cached", "--name-only"]), "");
    }
}

#[tokio::test]
async fn r126_merge_ignores_attribute_whitespace_and_names_only_five_files() {
    let d = crate::plat::tmp::dir("merge-space");
    git(&d, &["init", "-qb", "main"]);
    git(&d, &["config", "user.name", "Test"]); git(&d, &["config", "user.email", "test@example.com"]);
    put(&d, ".gitattributes", "* whitespace=trailing-space\n");
    git(&d, &["add", "."]); git(&d, &["commit", "-qm", "base"]);
    git(&d, &["checkout", "-qb", "side"]); put(&d, "side", "side\n");
    git(&d, &["add", "."]); git(&d, &["commit", "-qm", "side"]);
    git(&d, &["checkout", "-q", "main"]); git(&d, &["merge", "--no-ff", "--no-commit", "side"]);
    put(&d, "blank", "trailing \n");
    for i in 1..=6 { put(&d, &format!("file{i}"), "<<<<<<< HEAD\n=======\n>>>>>>> side\n"); }
    git(&d, &["add", "."]);
    let top = d.to_str().unwrap();
    let result = git::act(top, "commit", "mine", "", "").await;
    assert!(git::failed(&result) && result.contains("file1, file2, file3, file4, file5"), "{result}");
    assert!(!result.contains("file6") && !result.contains("blank"), "{result}");
    for i in 1..=6 { put(&d, &format!("file{i}"), "resolved\n"); }
    let result = git::act(top, "commit", "mine", "", "").await;
    assert!(!git::failed(&result), "{result}");
    assert_eq!(git(&d, &["log", "-1", "--format=%P"]).split_whitespace().count(), 2);
}

#[tokio::test]
async fn r126_a_paused_rebase_keeps_the_resolution_on_both_restore_routes() {
    let d = crate::plat::tmp::dir("restore-busy");
    git(&d, &["init", "-qb", "main"]);
    put(&d, "file", "original"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "base"]);
    git(&d, &["update-ref", &git::checkpoint_ref("t", 0), "HEAD"]);
    fs::create_dir(d.join(".git/rebase-merge")).unwrap();
    let top = d.to_str().unwrap(); put(&d, "file", "resolution");
    let revert = plain(git::checkpoint_revert(top, "t", 0).await);
    let restore = restore(top, "t", "HEAD", "turn", true).await;
    assert!(git::failed(&revert) && revert.contains("git rebase --abort"), "{revert}");
    assert!(restore.err().is_some_and(|e| e.contains("git rebase --abort")));
    assert_eq!(fs::read(d.join("file")).unwrap(), b"resolution");
}

/// Marked to be run, by all who may read it, as git does it.
#[cfg(unix)] fn runs(f: &Path) { use std::os::unix::fs::PermissionsExt; let m = fs::metadata(f).unwrap().permissions().mode(); fs::set_permissions(f, fs::Permissions::from_mode(m | (m & 0o444) >> 2)).unwrap() }
/// Everything a person may have that no commit and no checkpoint has: files made and edited after the turn, among them those of which git's own tree holds another text.
fn after_the_turn(d: &Path) {
    for (p, t) in [("own.txt", "the person's own\n"), ("t.txt", "the person's edit\n"), ("turn.txt", "the person's edit of the turn's file\n"), ("mixed.eol", "1\r\n2\n"), ("lf.crlf", "one\ntwo\n"), ("id.id", "$Id: from the person $\n"), ("sub/a \"b\".txt", "quoted\n"), ("x.log", "ignored, the person's\n")] { if cfg!(windows) && p.contains('"') { continue } put(d, p, t) }
    fs::write(d.join("wide.wide"), [0x74, 0, 0x65, 0, 0x0a, 0]).unwrap(); fs::write(d.join("run.sh"), "#!/bin/sh\n").unwrap(); fs::remove_file(d.join("same")).unwrap();
    #[cfg(unix)] { runs(&d.join("run.sh")); runs(&d.join("t.txt")); std::os::unix::fs::symlink("nowhere", d.join("own-link")).unwrap(); put(d, "new\nline", "n\n"); }
}
async fn a_thread(d: &Path) -> String {
    git(d, &["init", "-q", "-b", "main"]); git(d, &["config", "core.autocrlf", "false"]); for (p, t) in [(".gitignore", "*.log\n"), (".gitattributes", "*.eol text eol=lf\n*.crlf text eol=crlf\n*.id ident\n*.wide working-tree-encoding=UTF-16LE text\n"), ("t.txt", "tracked\n"), ("same", "s\n"), ("x.log", "ignored\n")] { put(d, p, t) }
    git(d, &["add", "."]); git(d, &["commit", "-qm", "i"]); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap();
    put(d, "turn.txt", "made in the turn\n"); git::checkpoint_capture(&top, "t", 1).await.unwrap(); top
}
fn refs(d: &Path) -> Vec<String> { git(d, &["for-each-ref", "--format=%(refname)", "refs/backplane/snapshots"]).lines().map(str::to_string).collect() }
/// A press on Revert took a person's own uncommitted work away for good.
#[tokio::test] async fn a_revert_keeps_what_is_in_no_commit_and_restore_brings_it_back_byte_for_byte() {
    for to in [0, 1] {
        let d = crate::plat::tmp::dir("revert-keeps"); let top = a_thread(&d).await; let (head, status) = (git(&d, &["rev-parse", "HEAD"]), || git(&d, &["log", "--format=%s", "HEAD"])); let log = status();
        after_the_turn(&d); let was = disk(&d); let said = git::checkpoint_revert(&top, "t", to).await;
        assert!(said.contains("just as it was is kept, ") && !said.contains('\n') && said.ends_with("send /restore revert-1."), "{to}: {said}"); assert!(!d.join("own.txt").exists() && d.join("same").exists()); assert_eq!(fs::read_to_string(d.join("t.txt")).unwrap(), "tracked\n"); assert_eq!(d.join("turn.txt").exists(), to == 1);
        assert_eq!(fs::read_to_string(d.join("x.log")).unwrap(), "ignored, the person's\n", "an ignored file is nobody's business"); assert!(!git(&d, &["ls-tree", "-r", "--name-only", &revert_ref("t", 1)]).contains("x.log"));
        assert_eq!((git(&d, &["rev-parse", "HEAD"]), status(), git(&d, &["branch", "--format=%(refname)"])), (head, log, "refs/heads/main".into()));
        git(&d, &["reflog", "expire", "--expire=now", "--all"]); git(&d, &["gc", "-q", "--prune=now"]); // what no ref holds is gone now
        // a second one keeps its own, and not in place of the first
        put(&d, "second.txt", "made after the first revert\n"); let second = disk(&d); let said = git::checkpoint_revert(&top, "t", 0).await; assert!(said.ends_with("send /restore revert-2.") && said.contains("second.txt"), "{said}");
        assert_eq!(refs(&d).len(), 2); let r = restore(&top, "t", &revert_ref("t", 1), "t", true).await.unwrap(); assert_eq!((r.left_note(), r.unsaved.as_str()), (String::new(), "")); let now = disk(&d);
        let differ: Vec<_> = now.iter().filter(|f| !was.contains(f)).chain(was.iter().filter(|f| !now.contains(f))).filter(|f| f.1 != "dir").collect(); assert!(differ.is_empty(), "{to}: {differ:?}");
        restore(&top, "t", &revert_ref("t", 2), "t", true).await.unwrap(); assert_eq!(disk(&d), second, "{to}"); assert!(!left(&d)); assert_eq!(snaps(&top, "t").await, vec![], "it is no turn of the thread");
    }
}
/// All of it is in a commit, or nothing changes: no ref and no word.
#[tokio::test] async fn a_revert_keeps_nothing_when_nothing_would_be_lost() {
    let d = crate::plat::tmp::dir("revert-nothing"); let top = a_thread(&d).await;
    assert_eq!(git::checkpoint_revert(&top, "t", 1).await, "", "nothing changes"); git(&d, &["add", "."]); put(&d, "t.txt", "edit\n"); git(&d, &["commit", "-qam", "all of it"]);
    assert_eq!(git::checkpoint_revert(&top, "t", 0).await, ""); assert_eq!(fs::read_to_string(d.join("t.txt")).unwrap(), "tracked\n"); assert_eq!(refs(&d), Vec::<String>::new());
    // a repository without a commit yet has none of it
    let d = crate::plat::tmp::dir("revert-unborn"); git(&d, &["init", "-q"]); put(&d, "a", "1\n"); let top = top_of(&d.to_string_lossy()).await.unwrap().unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap(); put(&d, "a", "2\n");
    assert!(git::checkpoint_revert(&top, "t", 0).await.ends_with("1 file: a. To get everything back as it was before, send /restore revert-1.")); restore(&top, "t", &revert_ref("t", 1), "t", true).await.unwrap(); assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "2\n");
}
/// git calls a file unchanged whose bytes it cannot give back: a revert that changes it keeps it, and one that does not leaves it alone on both ways.
#[tokio::test] async fn a_file_git_would_write_otherwise_is_kept_or_left_as_it_is() {
    let d = crate::plat::tmp::dir("revert-eol"); let top = a_thread(&d).await; put(&d, "mixed.eol", "1\r\n2\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "mixed"]); git::checkpoint_capture(&top, "t", 2).await.unwrap(); let was = disk(&d);
    // only another file is in the way: the mixed one is as it was after the revert, and after the restore
    put(&d, "x", "x\n"); let with = disk(&d); let said = git::checkpoint_revert(&top, "t", 2).await; assert!(said.contains("1 file: x."), "{said}"); assert_eq!(disk(&d), was); restore(&top, "t", &revert_ref("t", 1), "t", true).await.unwrap(); assert_eq!(disk(&d), with);
    // to before it was made: all of it is committed, and git has other bytes
    fs::remove_file(d.join("x")).unwrap(); let said = git::checkpoint_revert(&top, "t", 0).await; assert!(said.contains("1 file: mixed.eol."), "{said}"); assert!(!d.join("mixed.eol").exists()); restore(&top, "t", &revert_ref("t", 2), "t", true).await.unwrap(); assert_eq!(disk(&d), was);
}
/// A fork's folder is made by the hub and then put back to the source's turn (commands/worktree.rs `job`), under the source's name: nothing in it is anybody's, and the source gets no revert it never made.
#[tokio::test] async fn a_fork_leaves_no_kept_state_with_its_source() {
    let d = crate::plat::tmp::dir("revert-fork"); let top = a_thread(&d).await; git(&d, &["config", "filter.enc.clean", "sed 's/^/ENC:/'"]); git(&d, &["config", "filter.enc.smudge", "sed 's/^ENC://'"]);
    put(&d, ".gitattributes", "*.eol text eol=lf\n*.id ident\n*.enc filter=enc\n"); put(&d, "mixed.eol", "1\r\n2\n"); put(&d, "id.id", "$Id: from the person $\n"); put(&d, "a.enc", "secret\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "three"]); assert_eq!(git(&d, &["show", "HEAD:a.enc"]), "ENC:secret");
    let w = d.join("w.log"); let r = git::worktree_add(&top, &["--no-track", "-b", "f", w.to_str().unwrap()]).await; assert_eq!(r.code, 0, "{}", r.out); assert!(w.join("a.enc").exists());
    assert_eq!(git::checkpoint_revert(&w.to_string_lossy(), "t", 0).await, ""); for f in ["mixed.eol", "id.id", "a.enc", "turn.txt"] { assert!(!w.join(f).exists(), "{f}") } assert_eq!(fs::read_to_string(w.join("t.txt")).unwrap(), "tracked\n"); assert_eq!(refs(&d), Vec::<String>::new());
}
/// An ignored file in the way of one the turn had, whose text git has in another form, or in an object nothing points to: it was replaced, and no ref had it.
#[tokio::test] async fn an_ignored_file_a_revert_replaces_is_kept_with_its_own_bytes() {
    let d = crate::plat::tmp::dir("revert-ignored"); let top = a_thread(&d).await; put(&d, "other", "1\n2\n"); git(&d, &["add", "."]); git(&d, &["commit", "-qm", "other"]); put(&d, "x.eol", "turn\n"); put(&d, "y", "turn\n"); git::checkpoint_capture(&top, "t", 2).await.unwrap();
    fs::create_dir_all(d.join(".git/info")).unwrap(); fs::write(d.join(".git/info/exclude"), "/x.eol\n/y\n/z\n").unwrap(); put(&d, "x.eol", "1\r\n2\n"); put(&d, "y", "only loose\n"); git(&d, &["hash-object", "-w", "--no-filters", "y"]); put(&d, "z", "not in the way\n"); let was = disk(&d);
    let said = git::checkpoint_revert(&top, "t", 2).await; assert!(said.contains("2 files: x.eol, y."), "{said}"); assert_eq!((fs::read(d.join("x.eol")).unwrap(), fs::read(d.join("y")).unwrap()), (b"turn\n".to_vec(), b"turn\n".to_vec()));
    git(&d, &["gc", "-q", "--prune=now"]); assert!(!git(&d, &["ls-tree", "-r", "--name-only", &revert_ref("t", 1)]).lines().any(|l| l == "z")); restore(&top, "t", &revert_ref("t", 1), "t", true).await.unwrap(); assert_eq!(disk(&d), was);
}
/// The repository ignores the executable mark; the disk has it.
#[cfg(unix)] #[tokio::test] async fn the_mark_of_a_file_comes_back_where_git_ignores_it() {
    let d = crate::plat::tmp::dir("revert-mode"); let top = a_thread(&d).await; git(&d, &["config", "core.fileMode", "false"]);
    for f in ["t.txt", "own.sh"] { put(&d, f, "#!/bin/sh\n"); runs(&d.join(f)) } let was = disk(&d);
    git::checkpoint_revert(&top, "t", 1).await; assert!(!d.join("own.sh").exists()); restore(&top, "t", &revert_ref("t", 1), "t", true).await.unwrap(); assert_eq!(disk(&d), was);
}
/// It cannot be kept: nothing is reverted.
#[tokio::test] async fn a_revert_that_cannot_keep_the_state_changes_nothing() {
    let d = crate::plat::tmp::dir("revert-refused"); let top = a_thread(&d).await; after_the_turn(&d); let was = disk(&d);
    let lock = d.join(format!(".git/{}.lock", revert_ref("t", 1))); fs::create_dir_all(lock.parent().unwrap()).unwrap(); fs::write(&lock, "").unwrap();
    let e = git::checkpoint_revert(&top, "t", 0).await; assert!(git::failed(&e) && e.contains("could not be kept") && e.ends_with("No file was changed."), "{e}"); assert_eq!(disk(&d), was); assert!(!left(&d) && refs(&d).is_empty());
    fs::remove_file(&lock).unwrap(); let e = git::checkpoint_revert(&top, "t", 0).await; assert!(e.ends_with("revert-1."), "{e}");
}
/// A thread in a worktree of a repository without files of its own; its restore points are the repository's.
#[tokio::test] async fn a_revert_in_a_worktree_of_a_bare_repository_keeps_it_too() {
    let h = crate::plat::tmp::dir("revert-bare"); let (o, b, w) = (h.join("o"), h.join("b.git"), h.join("w")); fs::create_dir(&o).unwrap(); git(&o, &["init", "-q", "-b", "main"]); put(&o, "t.txt", "tracked\n"); git(&o, &["add", "."]); git(&o, &["commit", "-qm", "i"]);
    git(&h, &["clone", "-q", "--bare", o.to_str().unwrap(), b.to_str().unwrap()]); git(&b, &["worktree", "add", "-q", "-b", "x", w.to_str().unwrap()]); let top = top_of(&w.to_string_lossy()).await.unwrap().unwrap(); git::checkpoint_capture(&top, "t", 0).await.unwrap();
    put(&w, "own.txt", "mine\n"); put(&w, "t.txt", "edit\n"); let was = disk(&w); let e = git::checkpoint_revert(&top, "t", 0).await; assert!(e.ends_with("2 files: own.txt, t.txt. To get everything back as it was before, send /restore revert-1."), "{e}"); assert!(!w.join("own.txt").exists());
    assert_eq!(git(&b, &["rev-parse", &revert_ref("t", 1)]), git(&w, &["rev-parse", &revert_ref("t", 1)])); restore(&top, "t", &revert_ref("t", 1), "t", true).await.unwrap(); let now = disk(&w); assert_eq!(now, was);
}
/// A file over the limit of a snapshot is kept as well; coming back, it is not written over another big one.
#[tokio::test] async fn a_revert_keeps_a_file_over_the_limit_too() {
    let d = crate::plat::tmp::dir("revert-big"); let top = a_thread(&d).await; let big = |p: &str, b: u8| { let mut v = vec![b; BIG as usize + 1]; v[0] = 0; fs::write(d.join(p), v).unwrap() };
    big("big.bin", 7); let e = git::checkpoint_revert(&top, "t", 0).await; assert!(e.contains("big.bin") && e.ends_with("revert-1."), "{e}"); assert!(!d.join("big.bin").exists());
    restore(&top, "t", &revert_ref("t", 1), "t", true).await.unwrap(); assert!(fs::read(d.join("big.bin")).unwrap()[1] == 7);
    git::checkpoint_revert(&top, "t", 0).await; big("big.bin", 9); let r = restore(&top, "t", &revert_ref("t", 1), "t", true).await.unwrap(); assert!(r.left == ["big.bin"] && fs::read(d.join("big.bin")).unwrap()[1] == 9, "{:?}", r.left);
}
