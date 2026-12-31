//! Locks that are a file only one can make, and clearing one whose owner is gone without taking another's new one with it.
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A process of this computer in a lock: its number and start time, "812 4711" (step.sh writes the same). A Windows hub's number says so
/// ("win-812 ..."): to Git's sh the number alone would be another process.
fn name(pid: u32) -> String { format!("{WIN}{pid} {}", born(pid).unwrap_or_default()) }
const WIN: &str = if cfg!(windows) { "win-" } else { "" };
fn mine() -> &'static str { static M: std::sync::OnceLock<String> = std::sync::OnceLock::new(); M.get_or_init(|| name(std::process::id())) }
/// When the process started, as step.sh's `born` says it; None when it is gone or cannot be read.
#[cfg(target_os = "linux")] fn born(pid: u32) -> Option<String> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?; let mut w = s.rsplit_once(") ")?.1.split(' ');
    (w.next()? != "Z").then(|| w.nth(18).map(str::to_string)).flatten()
}
#[cfg(all(unix, not(target_os = "linux")))] fn born(pid: u32) -> Option<String> {
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, "ps").args(["-o", "lstart=", "-p", &pid.to_string()]).env("LC_ALL", "C").env("TZ", "UTC0").stdin(std::process::Stdio::null()).output().ok()?;
    let mut t = String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').replace(' ', "_"); while t.contains("__") { t = t.replace("__", "_"); }
    (!t.is_empty()).then_some(t)
}
#[cfg(windows)] fn born(pid: u32) -> Option<String> { crate::plat::proc::start_time(pid).map(|t| t.to_string()) }

/// Makes the lock file with this hub's name in it; false when there is one already.
pub fn take(p: &Path) -> bool { try_take(p).unwrap_or(false) }
/// `take`, with an error where no lock can be made at all (a project that is read-only, a full disk): waiting for it would bring nothing.
pub fn try_take(p: &Path) -> std::io::Result<bool> {
    use std::io::{ErrorKind, Write};
    #[cfg(test)] crate::agents::proc::tests::note(p, "write");
    let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(p) {
        Ok(f) => f,
        // (Windows refuses a name whose file is just being removed: that one is there still)
        Err(e) if e.kind() == ErrorKind::AlreadyExists || cfg!(windows) && e.kind() == ErrorKind::PermissionDenied => return Ok(false),
        Err(e) => return Err(e),
    };
    if let Err(e) = writeln!(f, "{}", mine()) { drop(f); let _ = std::fs::remove_file(p); return Err(e) }
    Ok(true)
}
/// Lets go of a lock of `take`'s, when it is still this hub's.
pub fn release(p: &Path) {
    #[cfg(test)] crate::agents::proc::tests::note(p, "remove");
    if std::fs::read_to_string(p).is_ok_and(|s| s.trim_end_matches('\n') == mine()) { let _ = std::fs::remove_file(p); }
}
/// Whether the owner of a lock file (or of an older version's folder, its number in `pid`) is gone, or its number is another process's by now.
/// Never while it runs; `after` counts only where that cannot be told: no name or no start time in it, or one this system cannot look up.
pub fn dead(p: &Path, after: Duration) -> bool {
    let text = std::fs::read_to_string(if p.is_dir() { p.join("pid") } else { p.to_path_buf() }).unwrap_or_default();
    let (pid, start) = text.trim_end_matches('\n').split_once(' ').unwrap_or((text.trim(), ""));
    if let Some(pid) = pid.strip_prefix(WIN).and_then(|n| n.parse::<u32>().ok()) {
        if !crate::plat::proc::alive(pid) { return true }
        if let (false, Some(now)) = (start.is_empty(), born(pid)) { return now != start }
    }
    older(p, after)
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
    #[test] fn a_lock_is_free_when_its_owner_is_gone_and_never_while_it_runs() {
        let d = crate::plat::tmp::dir("bp-dead"); let lock = d.join("l"); let ten = Duration::from_secs(600);
        let put = |t: &str, old: bool| { std::fs::write(&lock, t).unwrap(); if old { std::fs::File::options().write(true).open(&lock).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(86400)).unwrap(); } dead(&lock, ten) };
        let me = std::process::id();
        assert!(born(me).is_some()); assert!(!put(mine(), true), "slow, and running"); assert!(put(&format!("{WIN}{me} 1"), false), "its number is another's");
        assert!(put(&format!("{WIN}4000000 1"), false), "gone");
        for t in ["", &format!("{WIN}{me}"), "far-12 3"] { assert!(!put(t, false) && put(t, true), "cannot be told: {t:?}"); }
        release(&lock); assert!(lock.exists(), "not ours"); std::fs::remove_file(&lock).unwrap(); assert!(take(&lock) && !take(&lock)); release(&lock); assert!(!lock.exists());
    }
    /// The hub and step.sh must read each other's locks.
    #[cfg(unix)] #[test] fn the_script_tells_start_times_as_the_hub_does() {
        let s = include_str!("scripts/step.sh"); let f = &s[s.find("\nborn()").unwrap()..s.find("\ntake()").unwrap()];
        let o = std::process::Command::new("sh").args(["-c", &format!("{f}\nborn {}", std::process::id())]).output().unwrap();
        assert_eq!(String::from_utf8(o.stdout).unwrap().trim_end_matches('\n'), born(std::process::id()).unwrap());
    }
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
