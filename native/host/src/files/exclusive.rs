//! Locks that are a file only one can make, and clearing one whose owner is gone without taking another's new one with it.
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Makes the lock file with this hub's pid in it; false when there is one already.
pub fn take(p: &Path) -> bool {
    use std::io::Write;
    let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(p) else { return false };
    if writeln!(f, "{}", std::process::id()).is_err() { drop(f); let _ = std::fs::remove_file(p); return false }
    true
}
pub fn older(p: &Path, than: Duration) -> bool { std::fs::symlink_metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > than) }
/// Removes `lock` (a file, or a folder as older versions made it) when `dead` says so, after `first`. One at a time, by `<lock>.taken`, and
/// `dead` is asked again there: the lock may be another's new one by then. True when it is gone.
pub fn clear(lock: &Path, dead: impl Fn() -> bool, first: impl FnOnce()) -> bool {
    if !dead() { return false }
    let turn = { let mut t = lock.as_os_str().to_owned(); t.push(".taken"); PathBuf::from(t) };
    if older(&turn, Duration::from_secs(60)) { let _ = std::fs::remove_file(&turn); }
    if !take(&turn) { return false }
    if dead() { first(); if std::fs::symlink_metadata(lock).is_ok_and(|m| m.is_dir()) { let _ = std::fs::remove_dir_all(lock); } else { let _ = std::fs::remove_file(lock); } }
    let _ = std::fs::remove_file(&turn);
    std::fs::symlink_metadata(lock).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    #[test] fn many_at_a_dead_lock_are_never_in_it_together() {
        let d = crate::plat::tmp::dir("bp-exclusive"); let lock = d.join("l");
        let (inside, bad, won) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
        for r in 0..150 {
            if r % 2 == 0 { std::fs::create_dir(&lock).unwrap(); std::fs::write(lock.join("pid"), "dead").unwrap(); } else { std::fs::write(&lock, "dead").unwrap(); }
            let dead = || std::fs::read_to_string(&lock).or_else(|_| std::fs::read_to_string(lock.join("pid"))).is_ok_and(|s| s == "dead");
            std::thread::scope(|s| for _ in 0..8 { s.spawn(|| for _ in 0..50 {
                if take(&lock) {
                    if inside.fetch_add(1, SeqCst) > 0 { bad.fetch_add(1, SeqCst); }
                    std::thread::yield_now(); inside.fetch_sub(1, SeqCst); won.fetch_add(1, SeqCst); std::fs::remove_file(&lock).unwrap(); break
                }
                clear(&lock, dead, || {});
            }); });
            assert!(!lock.exists(), "round {r}");
        }
        assert_eq!(bad.load(SeqCst), 0); assert!(won.load(SeqCst) >= 150);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "nothing left");
    }
}
