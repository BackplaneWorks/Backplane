//! What git is asked for at a message and by the Diff page: nothing twice, and the same answers as asking one after the other.
use super::{git::{self, Ran}, hunks::{self, Scope}, snapshot as sn};
use std::path::Path;

fn tmp(n: &str) -> crate::plat::tmp::TempStr { crate::plat::tmp::dir_str(&format!("once-{n}")) }
async fn g(cwd: &str, a: &[&str]) -> Ran { git::proc("git", a, cwd, &sn::AUTHOR).await }
async fn repo(d: &str) { g(d, &["init", "-q", "-b", "main"]).await; g(d, &["config", "core.autocrlf", "false"]).await; g(d, &["config", "user.name", "t"]).await; g(d, &["config", "user.email", "t@t"]).await; }
/// As git names a folder, whatever the platform's temporary folder is a link to.
fn real(p: &str) -> String { let p = std::fs::canonicalize(p).unwrap().to_string_lossy().replace('\\', "/"); p.strip_prefix("//?/").map(str::to_string).unwrap_or(p) }
fn asked(cwd: &str, from: usize) -> Vec<String> { git::started(cwd)[from..].iter().map(|a| a.join(" ")).collect() }

#[tokio::test] async fn a_kept_top_folder_goes_when_the_folders_git_changes() {
    let d = tmp("top"); let d: &str = &d; let sub = format!("{d}/a/b"); std::fs::create_dir_all(&sub).unwrap(); repo(d).await;
    let top = |p: String| async move { sn::top_of(&p).await.unwrap().map(|t| real(&t)) };
    assert_eq!(top(sub.clone()).await, Some(real(d)));
    let n = git::started(&sub).len();
    assert_eq!(top(sub.clone()).await, Some(real(d))); assert_eq!(git::started(&sub).len(), n, "asked once");
    // a repository made in a folder between, after the first turn
    let mid = format!("{d}/a"); repo(&mid).await; assert_eq!(top(sub.clone()).await, Some(real(&mid)), "a nested one appears");
    std::fs::remove_dir_all(format!("{mid}/.git")).unwrap(); assert_eq!(top(sub.clone()).await, Some(real(d)), "and goes");
    repo(&sub).await; assert_eq!(top(sub.clone()).await, Some(real(&sub)), "one in the folder itself"); std::fs::remove_dir_all(format!("{sub}/.git")).unwrap();
    assert_eq!(top(sub.clone()).await, Some(real(d)));
    // its settings name another work tree
    let other = tmp("top-other"); g(d, &["config", "core.worktree", &other]).await;
    assert_ne!(top(d.to_string()).await, Some(real(d)), "core.worktree moved it"); g(d, &["config", "--unset", "core.worktree"]).await; assert_eq!(top(d.to_string()).await, Some(real(d)));
    // a worktree: its .git is a file, here replaced by one of another repository, then by a folder
    std::fs::write(format!("{d}/f"), "f").unwrap(); g(d, &["add", "f"]).await; g(d, &["commit", "-qm", "1"]).await;
    let wt = format!("{}/wt", &*tmp("top-wt")); assert_eq!(g(d, &["worktree", "add", "-q", &wt]).await.code, 0);
    assert_eq!(top(wt.clone()).await, Some(real(&wt))); let had = git::dirs_of(&wt).await.unwrap().unwrap().git_dir;
    let second = tmp("top-second"); repo(&second).await; std::fs::write(format!("{}/f", &*second), "f").unwrap(); g(&second, &["add", "f"]).await; g(&second, &["commit", "-qm", "1"]).await;
    let wt2 = format!("{}/longer-name", &*tmp("top-wt2")); assert_eq!(g(&second, &["worktree", "add", "-q", &wt2]).await.code, 0);
    std::fs::copy(format!("{wt2}/.git"), format!("{wt}/.git")).unwrap(); assert_ne!(git::dirs_of(&wt).await.unwrap().map(|d| d.git_dir), Some(had), "another repository's");
    std::fs::remove_file(format!("{wt}/.git")).unwrap(); assert_eq!(top(wt.clone()).await, None, "none any more"); repo(&wt).await; assert_eq!(top(wt.clone()).await, Some(real(&wt)));
    // the project moved: nothing at the old place, and what comes there next is asked for afresh
    let from = format!("{}/p", &*tmp("top-move")); std::fs::create_dir_all(&from).unwrap(); repo(&from).await; assert!(top(from.clone()).await.is_some());
    let to = format!("{from}-2"); std::fs::rename(&from, &to).unwrap(); assert_eq!(top(from.clone()).await, None); assert_eq!(top(to.clone()).await, Some(real(&to)));
    std::fs::create_dir_all(&from).unwrap(); assert_eq!(top(from.clone()).await, None, "a folder of that name in no repository");
}

#[tokio::test] async fn nothing_is_asked_twice_at_a_message_or_by_the_diff_page() {
    let d = tmp("asked"); let d: &str = &d; repo(d).await; let top = sn::top_of(d).await.unwrap().unwrap();
    std::fs::write(format!("{d}/f"), "1\n").unwrap(); g(d, &["add", "f"]).await; g(d, &["commit", "-qm", "1"]).await;
    git::checkpoint_capture(d, "th", 0).await.unwrap();
    let once = |l: &[String]| { let mut s = l.to_vec(); s.sort(); s.dedup(); assert_eq!(s.len(), l.len(), "{l:?}") };
    sn::snapshot_next(&top, "th", |n| format!("m{n}"), false).await.unwrap();
    for (what, gits) in [("a change", 9), ("none", 5)] {
        if gits == 9 { std::fs::write(format!("{d}/f"), "2\n").unwrap() } else { g(d, &["commit", "-qam", "2"]).await; }
        let n = git::started(&top).len(); assert_eq!(sn::top_of(d).await.unwrap().as_ref(), Some(&top));
        sn::snapshot_next(&top, "th", |n| format!("m{n}"), false).await.unwrap(); let l = asked(&top, n); once(&l); assert_eq!(l.len(), gits, "{what}: {l:?}");
    }
    let n = git::started(d).len(); let (text, _, _) = hunks::page_text(d, "th", Scope::Thread, 3).await.unwrap(); assert!(text.contains("+2"), "{text}");
    let l = asked(d, n); once(&l); assert_eq!(l.iter().filter(|a| a.contains("--get-regexp")).count(), 1, "the filters are read once: {l:?}");
}

/// A person and an agent at work; after each step the way of before (asked one after the other) and the one of now give one tree, one number and one page.
#[tokio::test] async fn random_work_gives_the_same_snapshot_and_the_same_page() {
    let steps: usize = std::env::var("BP_ONCE_STEPS").ok().and_then(|v| v.parse().ok()).unwrap_or(60); let first: u64 = std::env::var("BP_ONCE_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let (mut done, mut made, mut pages, mut refused, mut odd, mut seed) = (0, 0, 0, 0, 0, first);
    while done < steps {
        let d = tmp("rand"); let d: &str = &d; repo(d).await; let top = sn::top_of(d).await.unwrap().unwrap(); let gd = format!("{top}/.git");
        let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1; let mut r = move |n: usize| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x % n as u64) as usize }; seed += 1;
        for i in 0..40 { std::fs::create_dir_all(format!("{d}/k{}", i % 4)).unwrap(); std::fs::write(format!("{d}/k{}/{i}", i % 4), format!("{i}\nx\ny\nz\n")).unwrap() }
        g(d, &["add", "k0", "k1", "k2"]).await; g(d, &["commit", "-qm", "0"]).await; git::checkpoint_capture(d, "th", 0).await.unwrap();
        let names = ["a", "b.txt", "c.log", "p/a", "p/c.log", "k1/1", "k1/5", "k2/2", "k3/3", "k3", "p", "\u{e9}.txt", "sp ace", ".gitignore", "p/.gitignore"]; let mut log = vec![];
        for _ in 0..30.min(steps - done) {
            for _ in 0..1 + r(3) {
                let f = names[r(names.len())]; let p = format!("{d}/{f}"); let k = r(16); log.push(format!("{k}:{f}"));
                let text = if f.ends_with("ignore") { ["*.log\n", "p\n", "", "k3/\n!k3/3\n"][r(4)] } else { ["1\n", "2\n", "a\r\nb\r\n", "", "x\ny\nz\n"][r(5)] };
                match k {
                    0..=5 => { let _ = Path::new(&p).parent().map(std::fs::create_dir_all); let _ = std::fs::write(&p, text); }
                    6 => { let _ = std::fs::remove_file(&p); let _ = std::fs::remove_dir_all(&p); }
                    7..=8 => { let to = format!("{d}/{}", names[r(names.len())]); let _ = Path::new(&to).parent().map(std::fs::create_dir_all); let _ = std::fs::rename(&p, to); }
                    #[cfg(unix)] 9 => { use std::os::unix::fs::PermissionsExt; if Path::new(&p).is_file() { let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode([0o644, 0o755][r(2)])); } }
                    #[cfg(not(unix))] 9 => { g(d, &["update-index", ["--chmod=+x", "--chmod=-x"][r(2)], "--", f]).await; }
                    10 => { g(d, &["add", "--", f]).await; }
                    11 => { g(d, &["add", "-A"]).await; }
                    12 => { g(d, &["commit", "-qam", "c"]).await; }
                    13 => { g(d, &["reset", "-q"]).await; }
                    14 => { g(d, &["rm", "-q", "--cached", "-r", "--", f]).await; }
                    _ => { let n = format!("{d}/k3"); if Path::new(&format!("{n}/.git")).exists() { let _ = std::fs::remove_dir_all(format!("{n}/.git")); } else if Path::new(&n).is_dir() { repo(&n).await; if r(2) == 0 { g(&n, &["add", "-A"]).await; g(&n, &["commit", "-qm", "n"]).await; } } }
                }
            }
            done += 1; assert_eq!(sn::top_of(d).await.unwrap().as_ref(), Some(&top));
            // the snapshot: before, a number, then the tree; now both in one. Which goes first changes, as they share an index
            let index = std::fs::read(format!("{gd}/index")).ok();
            let before = || async { let n = sn::next_turn(&top, "old").await; sn::snapshot(&top, "old", &sn::snap_ref("old", n), &format!("m{n}"), false).await };
            let now = || sn::snapshot_next(&top, "new", |n| format!("m{n}"), false);
            let (a, b) = if r(2) == 0 { let a = before().await; (a, now().await) } else { let b = now().await; (before().await, b) };
            assert_eq!(std::fs::read(format!("{gd}/index")).ok(), index, "the person's index is not touched");
            let at = &log[log.len().saturating_sub(12)..];
            match (a, b) {
                (Ok(a), Ok(b)) => {
                    let t = |s: String| { let top = top.clone(); async move { git::run_ro(&top, &["rev-parse", &format!("{s}^{{tree}}")]).await.out.trim().to_string() } };
                    let (ta, tb) = (t(a.reference.clone()).await, t(b.reference.clone()).await); assert_eq!(ta, tb, "seed {} {at:?}", seed - 1);
                    assert_eq!((a.turn, a.made, a.on_branch, &a.skipped), (b.turn, b.made, b.on_branch, &b.skipped), "{at:?}"); made += b.made as usize;
                    // and an index made from nothing, every file read again
                    let idx = format!("{gd}/once-plain.index"); let _ = std::fs::remove_file(&idx); git::index_seed(&top, &idx).await.unwrap();
                    if git::run_idx(&top, &idx, &["add", "-A"]).await.code == 0 && git::id_line(&git::run_idx(&top, &idx, &["write-tree"]).await.out) != tb { odd += 1; }
                }
                (Err(a), Err(b)) => { assert_eq!(a, b); refused += 1; let _ = std::fs::remove_dir_all(format!("{d}/k3/.git")); }
                (a, b) => panic!("seed {} {at:?}: {a:?} {b:?}", seed - 1),
            }
            // the page: before, one after the other
            for scope in [Scope::Thread, Scope::Unstaged, Scope::Staged] {
                let text = hunks::scope_text(d, "th", scope, 3).await;
                let new = hunks::page_text(d, "th", scope, 3).await;
                assert_eq!(std::fs::read(format!("{gd}/index")).ok(), index, "the page does not touch it either");
                if git::failed(&text) { assert!(new.is_err(), "{text}"); continue }
                let base = if scope == Scope::Thread && text.contains("diff --git ") { hunks::base_to_index(d, "th", 3, None).await.ok() } else { None };
                assert_eq!(new.unwrap(), (text, base, hunks::scope_counts(d).await), "seed {} {at:?}", seed - 1); pages += 1;
            }
        }
    }
    eprintln!("{done} rounds: {made} snapshots with a change, {pages} pages, refused by git both ways: {refused}, unlike an index made from nothing (before and now alike): {odd}");
    assert!(made * 3 > done, "{made} of {done}");
}
