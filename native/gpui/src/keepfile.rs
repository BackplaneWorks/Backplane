//! The window's small files are each written whole from what it has in memory, so one that could not be taken in would be written over by the next
//! change. A missing file is empty. A damaged one, or one that cannot be read, is shown as empty too, but is remembered here: before the first write
//! it is put beside its place as `<name>.kept` (one, the newest), and while it cannot be read nothing is written over it (one there is no right to read is put beside too, or nothing would be kept from then on). Any other write costs a look in a list.
//! When two windows are open on one home, both write the same files: each puts only its own changes on what the file has, under `locked`.
use serde::de::DeserializeOwned;
use std::{collections::BTreeSet, io::{ErrorKind::{NotFound, PermissionDenied}, Read}, path::{Path, PathBuf}, sync::Mutex, time::Duration};

/// The files that are there and were not taken in.
static LEFT: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
fn left() -> std::sync::MutexGuard<'static, BTreeSet<PathBuf>> { LEFT.lock().unwrap_or_else(|e| e.into_inner()) }
pub fn kept_as(path: &Path) -> PathBuf { let mut p = path.as_os_str().to_owned(); p.push(".kept"); p.into() }

/// What is in `path`, or the default. One that cannot be read (a virus scanner has it open) is tried again for a third of a second, the first time only.
pub fn read<T: DeserializeOwned + Default>(path: &Path, max: u64) -> T {
    let once = || -> std::io::Result<Vec<u8>> { let mut b = Vec::new(); std::fs::File::open(path)?.take(max.saturating_add(1)).read_to_end(&mut b).map(|_| b) };
    let mut got = once();
    for ms in [50, 100, 200] {
        if !got.as_ref().is_err_and(|e| e.kind() != NotFound) || left().contains(path) { break }
        std::thread::sleep(Duration::from_millis(ms)); got = once();
    }
    let why = match got {
        Err(e) if e.kind() == NotFound => return T::default(),
        Err(e) => e.to_string(),
        // (not serde's own words: they can hold what is in the file)
        Ok(b) => match serde_json::from_slice(&b) { Ok(v) if b.len() as u64 <= max => { left().remove(path); return v } _ => "damaged".into() },
    };
    if left().insert(path.to_path_buf()) { eprintln!("{} is not used: {why}", path.display()); }
    T::default()
}

/// Asked before each write or removal of such a file. False: what is there cannot be read or put aside yet, and stays as it is.
pub fn may_write(path: &Path) -> bool {
    let mut left = left();
    if !left.contains(path) { return true }
    match std::fs::read(path) {
        Err(e) if e.kind() == NotFound => {}
        Err(e) if e.kind() != PermissionDenied || path.is_dir() => return false,
        Ok(b) if b.iter().all(|c| *c == 0 || c.is_ascii_whitespace()) => {} // (a power cut's: nothing to keep, and an older `.kept` stays)
        _ => {
            let to = kept_as(path);
            if std::fs::rename(path, &to).is_err() { return false }
            eprintln!("what was there is kept as {}", to.display());
        }
    }
    left.remove(path); true
}

/// `<name>.lock` for the reading and writing of one change. The other window has it for a moment only; if it hangs, this one goes on after a fifth of a second.
pub fn locked(path: &Path) -> Option<std::fs::File> {
    let mut o = std::fs::OpenOptions::new(); o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
    let f = o.open(path.with_extension("lock")).ok()?;
    for _ in 0..40 { if f.try_lock().is_ok() { return Some(f) } std::thread::sleep(Duration::from_millis(5)); }
    None
}
/// The temp file a write goes through: another window's has another name.
pub fn temp(path: &Path) -> PathBuf { path.with_extension(format!("tmp{}", std::process::id())) }

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    type Map = std::collections::BTreeMap<String, u32>;
    fn text(p: &Path) -> String { std::fs::read_to_string(p).unwrap() }
    #[test] fn a_missing_or_good_file_is_written_as_before() {
        let d = crate::tmp::dir("keepfile-good"); let f = d.join("a.json");
        assert_eq!(read::<Map>(&f, 99), Map::new()); assert!(may_write(&f));
        std::fs::write(&f, r#"{"a":1}"#).unwrap(); assert_eq!(read::<Map>(&f, 99)["a"], 1);
        assert!(may_write(&f)); assert!(f.exists() && !kept_as(&f).exists());
    }
    #[test] fn a_damaged_file_is_put_aside_once_and_the_newest_stays() {
        let d = crate::tmp::dir("keepfile-damaged"); let f = d.join("a.json");
        for bad in [r#"{"a":1,"b"#, r#"{"a":12345678901234567890}"#, r#"{"long":1,          "x":2}"#] {
            std::fs::write(&f, bad).unwrap(); assert_eq!(read::<Map>(&f, 20), Map::new()); assert_eq!(text(&f), bad, "reading changes nothing");
            assert!(may_write(&f)); assert_eq!(text(&kept_as(&f)), bad);
            std::fs::write(&f, "{}").unwrap(); assert!(may_write(&f)); assert_eq!(text(&f), "{}", "ours is not put aside"); assert_eq!(text(&kept_as(&f)), bad);
        }
        for blank in [&b""[..], &[0; 64]] {
            std::fs::write(&f, blank).unwrap(); assert_eq!(read::<Map>(&f, 99), Map::new()); assert!(may_write(&f));
            assert!(text(&kept_as(&f)).contains("long"), "nothing in it to keep");
        }
        assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 2, "one beside it, no pile");
    }
    /// A folder in its place cannot be read as a file on any system, by any user.
    #[test] fn what_cannot_be_read_is_not_written_over_and_is_kept_once_it_can() {
        let d = crate::tmp::dir("keepfile-unread"); let f = d.join("a.json"); std::fs::create_dir(&f).unwrap();
        assert_eq!(read::<Map>(&f, 99), Map::new()); assert!(!may_write(&f)); assert!(!may_write(&f)); assert!(f.is_dir());
        std::fs::remove_dir(&f).unwrap(); std::fs::write(&f, r#"{"a":1}"#).unwrap();
        assert!(may_write(&f)); assert_eq!(text(&kept_as(&f)), r#"{"a":1}"#, "nobody took it in"); assert!(!f.exists());
        // read in the meantime: it is taken in, and written like any other
        std::fs::create_dir(&f).unwrap(); read::<Map>(&f, 99); std::fs::remove_dir(&f).unwrap(); std::fs::write(&f, r#"{"a":2}"#).unwrap();
        assert_eq!(read::<Map>(&f, 99)["a"], 2); assert!(may_write(&f)); assert!(f.exists());
    }
    /// No right to read it, and none will come: it is put aside unread, and what is written from then on is kept.
    #[cfg(unix)] #[test] fn what_there_is_no_right_to_read_is_put_aside_unread() {
        use std::os::unix::fs::PermissionsExt; let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let d = crate::tmp::dir("keepfile-rights"); let f = d.join("a.json"); std::fs::write(&f, r#"{"a":1}"#).unwrap(); mode(&f, 0);
        if std::fs::read(&f).is_ok() { return } // (root reads everything)
        assert_eq!(read::<Map>(&f, 99), Map::new()); assert!(may_write(&f)); assert!(!f.exists());
        std::fs::write(&f, r#"{"b":2}"#).unwrap(); assert!(may_write(&f)); assert_eq!(read::<Map>(&f, 99)["b"], 2);
        mode(&kept_as(&f), 0o600); assert_eq!(text(&kept_as(&f)), r#"{"a":1}"#);
    }
    #[test] fn the_lock_is_one_windows_at_a_time_and_a_hung_one_does_not_stop_the_other() {
        let d = crate::tmp::dir("keepfile-lock"); let f = d.join("a.json");
        let one = locked(&f).unwrap(); assert!(locked(&f).is_none()); drop(one); assert!(locked(&f).is_some());
    }
}
