//! The private indexes of threads long done. A thread's snapshots go through an index of its own in its checkout's git dir
//! (git.rs `own_index`), and nothing took it away when the thread was over: one each, for good. One not written for a week goes.
//! Nothing is lost with it: every snapshot makes it again from the repository's own index before it reads it (`git::seed_in`).
use super::git;
use crate::hub::Hub;
use std::{path::{Path, PathBuf}, sync::Arc, time::{Duration, SystemTime}};

const OLD: Duration = Duration::from_secs(7 * 24 * 3600);
/// After the hub's start, between two looks for a quiet moment, and between two rounds over all checkouts.
const FIRST: Duration = Duration::from_secs(600);
const LOOK: Duration = Duration::from_secs(20);
const ROUND: Duration = Duration::from_secs(24 * 3600);
/// At most this many files at a time, then the next quiet moment.
const AT_ONCE: usize = 200;

pub fn start(hub: &Arc<Hub>) {
    // a copy of the hub removes nothing in a real repository
    if crate::copy::on() { return }
    let hub = Arc::downgrade(hub);
    tokio::spawn(async move {
        tokio::time::sleep(FIRST).await;
        loop {
            let roots: Vec<PathBuf> = { let Some(h) = hub.upgrade() else { return }; let m = h.model().await; super::share::projects_of(&m).into_iter().map(|p| p.1).collect() };
            let mut seen = std::collections::HashSet::new(); let mut gone = (0, 0);
            for root in roots {
                let Ok(Some(d)) = git::dirs_of(&root.to_string_lossy()).await else { continue };
                if !seen.insert(d.common.clone()) { continue }
                for gd in git_dirs(Path::new(&d.common)) { loop {
                    // one checkout at a time, and only while no snapshot is being made
                    while git::snapshot_running() { tokio::time::sleep(LOOK).await }
                    let (n, bytes) = clean(&gd, SystemTime::now(), AT_ONCE).await; gone.0 += n; gone.1 += bytes;
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    if n < AT_ONCE { break }
                } }
            }
            if gone.0 > 0 { eprintln!("files: removed {} private indexes no snapshot used for a week ({} MB)", gone.0, gone.1 / 1_000_000); }
            tokio::time::sleep(ROUND).await;
        }
    });
}
/// A repository's own git dir and those of its linked worktrees.
fn git_dirs(common: &Path) -> Vec<PathBuf> {
    let linked = std::fs::read_dir(common.join("worktrees")).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path());
    std::iter::once(common.to_path_buf()).chain(linked).collect()
}
/// Whether `name` is a thread's index as `own_index` spells it: `backplane-<b64url(thread)>.index`. Not the repository's own, nor the ones
/// named in words (`backplane-snap-turn.index`, `backplane-design.index`), nor a step's (`.steps.index`, not wholly made again).
fn threads_own(name: &str) -> bool {
    let Some(id) = name.strip_prefix("backplane-").and_then(|n| n.strip_suffix(".index")) else { return false };
    let Some(thread) = plain(id) else { return false };
    thread.starts_with(|c: char| c.is_ascii_alphanumeric()) && thread.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.:~".contains(&c)) && git::b64url(&thread) == id
}
/// What `git::b64url` was given.
fn plain(id: &str) -> Option<String> {
    let (mut out, mut bits, mut held) = (vec![], 0u32, 0);
    for c in id.bytes() {
        let v = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'-' => 62, b'_' => 63, _ => return None };
        bits = (bits << 6 | v as u32) & 0xffff; held += 6;
        if held >= 8 { held -= 8; out.push((bits >> held) as u8) }
    }
    String::from_utf8(out).ok()
}
/// Not written for `OLD` at `now`. An index copied from the repository's carries that one's time, so on Unix the time it was changed counts too.
fn old(p: &Path, now: SystemTime) -> Option<u64> {
    let m = std::fs::symlink_metadata(p).ok().filter(|m| m.is_file())?; let at = m.modified().ok()?;
    #[cfg(unix)] let at = { use std::os::unix::fs::MetadataExt; at.max(SystemTime::UNIX_EPOCH + Duration::from_secs(m.ctime().max(0) as u64)) };
    #[cfg(not(unix))] let at = m.created().map_or(at, |c| at.max(c));
    now.duration_since(at).is_ok_and(|a| a > OLD).then_some(m.len())
}
/// Removes at most `most` of the old thread indexes in `gd`, each held as a snapshot holds it: how many, and their bytes.
async fn clean(gd: &Path, now: SystemTime, most: usize) -> (usize, u64) {
    let dir = gd.to_path_buf();
    let found = tokio::task::spawn_blocking(move || std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_str().is_some_and(threads_own)).map(|e| e.path()).filter(|p| old(p, now).is_some()).take(most).collect::<Vec<_>>()).await.unwrap_or_default();
    let (mut n, mut bytes) = (0, 0);
    for p in found {
        let idx = p.to_string_lossy().into_owned();
        // a git may be at work on it, or was killed there: `own_index` settles that when the thread snapshots again
        let Some(_held) = git::hold_index(&idx) else { continue };
        if Path::new(&format!("{idx}.lock")).exists() { continue }
        if let Some(len) = old(&p, now) { if std::fs::remove_file(&p).is_ok() { n += 1; bytes += len } }
    }
    (n, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn repo(name: &str) -> (crate::plat::tmp::TempDir, String) {
        let d = crate::plat::tmp::dir(name); let s = d.to_string_lossy().into_owned();
        for a in [&["init", "-q"][..], &["config", "user.email", "t@example.com"], &["config", "user.name", "t"]] { assert_eq!(git::run(&s, a).await.code, 0) }
        std::fs::write(d.join("a.txt"), "one\n").unwrap(); std::fs::write(d.join("b.txt"), "two\n").unwrap();
        for a in [&["add", "-A"][..], &["commit", "-qm", "first"]] { let r = git::run(&s, a).await; assert_eq!(r.code, 0, "{}", r.out) }
        (d, s)
    }
    fn week() -> SystemTime { SystemTime::now() + OLD + Duration::from_secs(60) }

    #[test] fn only_a_threads_own_index_has_such_a_name() {
        for t in ["t1", "t12", "t1700000000-7", "th"] { assert!(threads_own(&format!("backplane-{}.index", git::b64url(t))), "{t}") }
        for n in ["index", "backplane-.index", "backplane-design.index", "backplane-snap-turn.index", "backplane-snap-status.index", "backplane-snap-first.index", "backplane-snap-branch.index"] { assert!(!threads_own(n), "{n}") }
        let id = git::b64url("t1700000000-7");
        for n in [format!("backplane-{id}.steps.index"), format!("backplane-{id}.rv.index"), format!("backplane-{id}.index.lock"), format!("backplane-{id}.index.7-1"), format!("backplane-restore-{id}.index"), format!("backplane-{id}="), format!("x-backplane-{id}.index")] { assert!(!threads_own(&n), "{n}") }
    }
    #[tokio::test] async fn an_old_index_goes_and_the_next_snapshot_is_the_same() {
        let (d, s) = repo("old-index").await; let gd = d.join(".git");
        std::fs::write(d.join("a.txt"), "changed\n").unwrap(); std::fs::write(d.join("new.txt"), "new\n").unwrap(); std::fs::remove_file(d.join("b.txt")).unwrap();
        let before = git::snapshot(&s, "t1").await.unwrap(); let own = gd.join(format!("backplane-{}.index", git::b64url("t1"))); assert!(own.is_file());
        let real = std::fs::read(gd.join("index")).unwrap();
        // beside it: other kinds, one with a lock, a folder of such a name
        let others = ["backplane-snap-turn.index".to_string(), "backplane-design.index".into(), format!("backplane-{}.steps.index", git::b64url("t1")), format!("backplane-{}.index", git::b64url("t2")), format!("backplane-{}.index.lock", git::b64url("t2"))];
        for o in &others { std::fs::write(gd.join(o), "x").unwrap() }
        let folder = gd.join(format!("backplane-{}.index", git::b64url("t3"))); std::fs::create_dir(&folder).unwrap();
        assert_eq!(clean(&gd, SystemTime::now(), 9).await, (0, 0), "one just written stays"); assert!(own.is_file());
        // the repository's index untouched for long, the thread's a copy of it made now
        #[cfg(unix)] { std::fs::OpenOptions::new().write(true).open(&own).unwrap().set_modified(SystemTime::now() - 2 * OLD).unwrap(); assert_eq!(clean(&gd, SystemTime::now(), 9).await, (0, 0), "an old time copied is not an old file"); }
        // in use: left alone
        { let _held = git::hold_index(&own.to_string_lossy()).unwrap(); assert_eq!(clean(&gd, week(), 9).await.0, 0); assert!(git::snapshot_running()); }
        let (n, bytes) = clean(&gd, week(), 9).await; assert_eq!(n, 1); assert!(bytes > 0 && !own.exists());
        for o in &others { assert!(gd.join(o).is_file(), "{o}") } assert!(folder.is_dir());
        assert_eq!(std::fs::read(gd.join("index")).unwrap(), real, "the repository's own index is as it was");
        assert_eq!(git::snapshot(&s, "t1").await.unwrap(), before, "made again, the same tree"); assert!(own.is_file());
        assert_eq!(std::fs::read(gd.join("index")).unwrap(), real);
    }
    #[tokio::test] async fn a_linked_worktrees_indexes_go_too_a_few_at_a_time() {
        let (d, s) = repo("old-index-linked").await; let w = d.join("linked"); let w = w.to_string_lossy().into_owned();
        let r = git::run(&s, &["worktree", "add", "-q", "--detach", &w]).await; assert_eq!(r.code, 0, "{}", r.out);
        let mut trees = vec![]; for t in ["t1", "t2", "t3"] { trees.push(git::snapshot(&w, t).await.unwrap()) }
        let dirs = git_dirs(&d.join(".git")); assert_eq!(dirs.len(), 2);
        assert_eq!(clean(&dirs[1], week(), 2).await.0, 2); assert_eq!(clean(&dirs[1], week(), 2).await.0, 1); assert_eq!(clean(&dirs[1], week(), 2).await.0, 0);
        for (t, tree) in ["t1", "t2", "t3"].iter().zip(&trees) { assert_eq!(&git::snapshot(&w, t).await.unwrap(), tree) }
    }
}
