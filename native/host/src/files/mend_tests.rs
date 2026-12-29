//! What a computer that went down hard leaves of the refs git had just written (it syncs neither them nor loose objects): files of 0 bytes.
//! Undo, checkpoints, design steps and recorded design commits go on after it by themselves.
use super::{git, snapshot as sn};
use std::path::{Path, PathBuf};

pub(super) fn sh(d: &Path, a: &[&str]) -> (bool, String) {
    let o = std::process::Command::new("git").arg("-C").arg(d).args(a).output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string())
}
pub(super) fn g(d: &Path, a: &[&str]) -> String { let (ok, s) = sh(d, a); assert!(ok, "git {a:?}: {s}"); s }
/// `p` as the crash left it.
pub(super) fn cut(p: &Path, with: &[u8]) { let _ = std::fs::remove_file(p); std::fs::write(p, with).unwrap() }
pub(super) fn object(d: &Path, id: &str) -> PathBuf { d.join(".git/objects").join(&id[..2]).join(&id[2..]) }
/// A repository with one commit, a remote that has a newer one, and work not committed.
pub(super) fn repo(name: &str) -> (crate::plat::tmp::TempDir, PathBuf, String) {
    let t = crate::plat::tmp::dir(name); let d = t.join("r"); let o = t.join("o.git"); std::fs::create_dir(&d).unwrap();
    g(&d, &["init", "-q", "-b", "main"]); for (k, v) in [("user.name", "t"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("gc.auto", "0")] { g(&d, &["config", k, v]); }
    std::fs::write(d.join("a.txt"), "one\n").unwrap(); std::fs::write(d.join("b.kicad_pcb"), "(kicad_pcb)\n").unwrap(); g(&d, &["add", "-A"]); g(&d, &["commit", "-qm", "first"]);
    g(&d, &["clone", "-q", "--bare", ".", &o.to_string_lossy()]); g(&d, &["remote", "add", "origin", &o.to_string_lossy()]);
    let c = g(&d, &["commit-tree", "-m", "newer", "-p", "HEAD", "HEAD^{tree}"]); g(&d, &["push", "-q", "origin", &format!("{c}:refs/heads/main")]);
    std::fs::write(d.join("a.txt"), "two\n").unwrap(); let top = d.to_string_lossy().into_owned(); (t, d, top)
}

#[tokio::test] async fn a_snapshot_ref_a_crash_emptied_does_not_end_a_threads_undo() {
    for with in [&b""[..], &[0u8; 41]] {
        let (_t, d, top) = repo("crash-snap");
        for n in 1..3 { std::fs::write(d.join("a.txt"), format!("before {n}\n")).unwrap(); assert_eq!(sn::snapshot_next(&top, "th", |n| format!("m{n}"), true).await.unwrap().turn, n) }
        let r = sn::snap_ref("th", 2); let c = g(&d, &["rev-parse", &r]); cut(&d.join(".git").join(&r), with); cut(&object(&d, &c), b"");
        assert!(!sh(&d, &["fetch", "-q"]).0, "the fault itself");
        std::fs::write(d.join("a.txt"), "after the crash\n").unwrap();
        let s = sn::snapshot_next(&top, "th", |n| format!("m{n}"), true).await.unwrap(); assert_eq!(s.turn, 2);
        std::fs::write(d.join("a.txt"), "later\n").unwrap(); sn::restore(&top, "th", &r, "back", true).await.unwrap();
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "after the crash\n"); g(&d, &["fetch", "-q"]);
    }
}
#[tokio::test] async fn a_checkpoint_ref_a_crash_emptied_is_written_again() {
    let (_t, d, top) = repo("crash-check"); for n in 0..2 { std::fs::write(d.join("a.txt"), format!("{n}")).unwrap(); git::checkpoint_next(&top, "th").await.unwrap(); }
    let r = git::checkpoint_ref("th", 1); cut(&d.join(".git").join(&r), b"");
    let c = git::checkpoint_next(&top, "th").await.unwrap(); assert_eq!(g(&d, &["rev-parse", &r]), c); g(&d, &["fetch", "-q"]);
}
#[tokio::test] async fn design_steps_go_on_after_a_crash() {
    for (what, with) in [("ref", &b""[..]), ("ref", &[0u8; 41]), ("commit", b""), ("index", b"")] {
        let (_t, d, top) = repo("crash-step"); let step = |x: &str| { std::fs::write(d.join("b.kicad_pcb"), format!("(kicad_pcb {x})\n")).unwrap(); };
        step("1"); assert!(git::step_capture(&top, "th", "").await.contains("b.kicad_pcb"));
        let r = format!("refs/backplane/checkpoints/{}/steps", git::b64url("th")); let c = g(&d, &["rev-parse", &r]);
        cut(&match what { "ref" => d.join(".git").join(&r), "commit" => object(&d, &c), _ => d.join(format!(".git/backplane-{}.steps.index", git::b64url("th"))) }, with);
        step("22"); let out = git::step_capture(&top, "th", "").await; assert!(out.contains("b.kicad_pcb"), "{what}: {out:?}");
        assert_eq!(g(&d, &["rev-parse", &r]), out.lines().next().unwrap()); g(&d, &["fetch", "-q"]);
    }
}
#[tokio::test] async fn recorded_design_commits_keep_their_chain_after_a_crash() {
    let (_t, d, top) = repo("crash-design"); let r = sn::design_ref("main"); let mut ids = vec![];
    for n in 0..3 {
        if n == 2 { let c = g(&d, &["rev-parse", &r]); cut(&d.join(".git").join(&r), b""); cut(&object(&d, &c), b""); }
        std::fs::write(d.join("b.kicad_pcb"), format!("(kicad_pcb {n}{n})\n")).unwrap();
        sn::record_on_ref(&top, &r, &["b.kicad_pcb".into()], |_, _| async move { format!("d{n}") }).await.unwrap().unwrap(); ids.push(g(&d, &["rev-parse", &r]));
    }
    assert_eq!(g(&d, &["rev-parse", &format!("{r}^")]), ids[0], "on the last commit that is whole"); g(&d, &["fetch", "-q"]);
}
