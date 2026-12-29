use super::*;
use crate::plat::fs::PermissionsExt;
use serde_json::json;

fn put(p: PathBuf, t: &str) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap() }
fn plenty(_: &Path) -> Option<u64> { Some(1 << 40) }
fn left(home: &Path) -> usize { std::fs::read_dir(place(home)).map_or(0, |d| d.count()) }
/// A project with an order of these files in mfg/1, a home for the hub beside it, and what the question keeps. The folder goes with the first value.
fn asked(name: &str, files: &[&str]) -> (crate::plat::tmp::TempDir, PathBuf, PathBuf, String, Sums) {
    let t = crate::plat::tmp::dir(name); let (home, cwd) = (t.join("home"), t.join("project")); std::fs::create_dir_all(&home).unwrap(); let o = cwd.join("mfg/1");
    for f in files { put(o.join(f), &format!("this is {f}")) }
    let names: Vec<String> = files.iter().map(|f| f.to_string()).collect();
    let m = json!({"files": names.iter().map(|f| (f.clone(), json!(""))).collect::<serde_json::Map<_, _>>()}); put(o.join("manifest.json"), &m.to_string());
    let s = sums(&o, &m, &names).unwrap(); (t, home, cwd, sum(&o.join("manifest.json")).unwrap(), s)
}

#[test] fn the_manifests_sha256_has_to_be_the_files_own_and_a_missing_one_is_made() {
    let t = crate::plat::tmp::dir("of-sums"); put(t.join("a.drl"), "abc"); put(t.join("b/bom.csv"), "x"); let ps = vec!["a.drl".to_string(), "b/bom.csv".to_string()];
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"; // FIPS 180-2's own example
    for (a, b) in [(json!(ABC), Value::Null), (json!(ABC.to_uppercase()), json!("")), (Value::Null, json!(" "))] {
        let s = sums(&t, &json!({"files": {"a.drl": a, "b/bom.csv": b}}), &ps).unwrap(); assert_eq!((s.len(), s["a.drl"].as_str()), (2, ABC));
    }
    for wrong in [json!("abc"), json!(ABC.replace("ba", "bb")), json!(7), json!({"sha256": ABC})] {
        let e = sums(&t, &json!({"files": {"a.drl": wrong, "b/bom.csv": ""}}), &ps).unwrap_err(); assert!(e.contains("not that of the file for: a.drl. Nobody was asked"), "{e}");
    }
    let e = sums(&t, &json!({"files": {}}), &["gone.drl".into()]).unwrap_err(); assert!(e.contains("could not be read") && e.contains("gone.drl"), "{e}");
}
#[test] fn the_copies_are_private_whole_and_gone_after() {
    let (_t, home, cwd, m, s) = asked("of-take", &["a.drl", "b/bom.csv"]);
    let t = take(&home, &cwd, "mfg/1", &m, &s, &plenty).unwrap(); let dir = t.dir.clone();
    assert!(dir.starts_with(&home)); for f in ["a.drl", "b/bom.csv", "manifest.json"] { assert_eq!(std::fs::read(dir.join(f)).unwrap(), std::fs::read(cwd.join("mfg/1").join(f)).unwrap()) }
    let mode = |p: &Path, want| assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(p).unwrap().permissions().mode() & 0o777, want), want, "{}", p.display());
    for d in [place(&home), dir.clone(), dir.join("b")] { mode(&d, 0o700) } for f in ["a.drl", "b/bom.csv", "manifest.json"] { mode(&dir.join(f), 0o600) }
    // the project's files are nobody's concern from here on
    std::fs::write(cwd.join("mfg/1/a.drl"), "changed").unwrap(); assert_eq!(std::fs::read_to_string(dir.join("a.drl")).unwrap(), "this is a.drl");
    drop(t); assert!(!dir.exists()); assert_eq!(left(&home), 0);
}
#[test] fn what_changed_is_named_the_first_five_and_nothing_is_kept() {
    let names = ["1.drl", "2.drl", "3.drl", "4.drl", "5.drl", "6.drl", "7.drl"]; let (_t, home, cwd, m, s) = asked("of-named", &names); let o = cwd.join("mfg/1");
    let line = std::cell::Cell::new(String::new()); let no = || { let e = take(&home, &cwd, "mfg/1", &m, &s, &plenty).err().expect("not the files that were approved"); assert_eq!(left(&home), 0, "{e:?}"); line.set(e.line); e.told };
    std::fs::write(o.join("3.drl"), "this is 3.drI").unwrap(); let e = no(); assert!(e.ends_with("are not the ones the person was asked about: 3.drl has changed"), "the same length: {e}"); assert_eq!(line.take(), "Not sent: in mfg/1 these files are no longer as you approved them: 3.drl.");
    std::fs::remove_file(o.join("1.drl")).unwrap(); std::fs::remove_file(o.join("2.drl")).unwrap(); std::fs::create_dir(o.join("2.drl")).unwrap(); let e = no(); assert!(e.contains("1.drl is gone; 2.drl is no plain file; 3.drl has changed"), "{e}");
    for n in ["4.drl", "5.drl", "6.drl", "7.drl"] { std::fs::write(o.join(n), "x").unwrap() } let e = no(); assert!(e.ends_with("4.drl has changed; 5.drl has changed and 2 more") && !e.contains("6.drl"), "{e}"); assert_eq!(line.take(), "Not sent: in mfg/1 these files are no longer as you approved them: 1.drl, 2.drl, 3.drl, 4.drl, 5.drl and 2 more.");
    std::fs::write(o.join("manifest.json"), "{}").unwrap(); assert!(no().contains("about: manifest.json has changed; 1.drl"));
}
#[test] fn a_link_is_not_followed_wherever_it_is() {
    let (_t, home, cwd, m, s) = asked("of-link", &["a.drl", "b/bom.csv"]); let o = cwd.join("mfg/1"); let e = |home: &Path| take(home, &cwd, "mfg/1", &m, &s, &plenty).err().unwrap().told;
    // the very same content behind a link: still not what may be sent
    std::fs::rename(o.join("a.drl"), cwd.join("a.drl")).unwrap(); crate::plat::fs::symlink(cwd.join("a.drl"), o.join("a.drl")).unwrap(); assert!(e(&home).contains("a.drl is a link now"), "{}", e(&home));
    std::fs::remove_file(o.join("a.drl")).unwrap(); std::fs::rename(cwd.join("a.drl"), o.join("a.drl")).unwrap(); std::fs::rename(o.join("b"), cwd.join("b")).unwrap(); crate::plat::fs::symlink(cwd.join("b"), o.join("b")).unwrap(); assert!(e(&home).contains("b/bom.csv is a link now"));
    std::fs::remove_file(o.join("b")).or_else(|_| std::fs::remove_dir(o.join("b"))).unwrap(); std::fs::rename(cwd.join("b"), o.join("b")).unwrap(); crate::plat::fs::symlink(cwd.join("x"), o.join("other")).unwrap(); assert!(e(&home).contains("mfg/1 is or holds a link now"), "one that is not in the order");
    assert_eq!(left(&home), 0);
}
#[test] fn no_room_for_the_copy_sends_nothing_and_says_so() {
    let (_t, home, cwd, m, s) = asked("of-room", &["a.drl"]);
    let e = take(&home, &cwd, "mfg/1", &m, &s, &|_| Some(3 << 20)).err().unwrap(); assert_eq!(e.line, "Not sent: there is not enough space on the disk for a private copy of the files (65 MB needed, 3 MB free)."); assert_eq!(left(&home), 0);
    assert!(take(&home, &cwd, "mfg/1", &m, &s, &|_| None).is_ok(), "a system that does not say");
    // no folder can be made: its place is taken by a file
    let (_t, home, cwd, m, s) = asked("of-place", &["a.drl"]); put(place(&home), "x"); let e = take(&home, &cwd, "mfg/1", &m, &s, &plenty).err().unwrap().told; assert!(e.starts_with("the private folder for the files could not be made ("), "{e}");
}
#[cfg(unix)]
#[test] fn a_file_that_cannot_be_read_sends_nothing_and_says_so() {
    let (_t, home, cwd, m, s) = asked("of-unread", &["a.drl", "b.drl"]); let f = cwd.join("mfg/1/a.drl"); std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0)).unwrap();
    if std::fs::File::open(&f).is_ok() { return } // root reads everything
    let e = take(&home, &cwd, "mfg/1", &m, &s, &plenty).err().unwrap(); assert!(e.line.starts_with("Not sent: a file could not be copied for sending: a.drl could not be read (") && !e.told.contains("b.drl"), "{e:?}"); assert_eq!(left(&home), 0);
    let e = sums(&cwd.join("mfg/1"), &json!({"files": {}}), &["a.drl".into()]).unwrap_err(); assert!(e.contains("could not be read") && e.contains("a.drl ("), "{e}");
}
#[test] fn a_start_clears_what_an_earlier_run_left_and_no_more() {
    let (_t, home, cwd, m, s) = asked("of-clear", &["a.drl"]); clear(&home); // nothing there yet
    let t = take(&home, &cwd, "mfg/1", &m, &s, &plenty).unwrap(); put(place(&home).join("1a2b-3c-0/b/bom.csv"), "left"); assert_eq!(left(&home), 2);
    clear(&home); assert_eq!(left(&home), 1); assert!(t.dir.join("a.drl").is_file(), "an order being sent now keeps its copies");
}
