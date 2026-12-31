//! Reading a file that is changed and written back whole. One that is there and cannot be read must not be taken for an empty one:
//! what is written next would replace it.
use std::path::Path;

/// The file's bytes; None when there is no such file. Anything else that keeps it from being read is an error.
pub fn read(p: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(p) { Ok(b) => Ok(Some(b)), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None), Err(e) => Err(e) }
}
/// `read` as text; bytes that are no text are an error too.
pub fn text(p: &Path) -> std::io::Result<Option<String>> {
    read(p)?.map(|b| String::from_utf8(b).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))).transpose()
}
/// Replace an edited document only once every byte has been written. A link stays
/// a link and a file of two names one file: those are written in place, as ever.
pub fn replace_text(p: &Path, text: &str, mode: Option<u32>) -> std::io::Result<()> {
    use crate::plat::fs::{OpenOptionsExt, PermissionsExt};
    use std::{fs, io::Write, sync::atomic::{AtomicU64, Ordering}};
    let old = match fs::symlink_metadata(p) {
        Ok(m) => {
            if !m.is_file() || crate::plat::fs::file_nlink(p).is_ok_and(|n| n > 1) {
                fs::write(p, text)?;
                return mode.map_or(Ok(()), |m| fs::set_permissions(p, fs::Permissions::from_mode(m)))
            }
            // A writable parent alone never authorizes overwriting a read-only document.
            fs::OpenOptions::new().write(true).open(p)?;
            Some(m.permissions())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = p.with_file_name(format!(".edit.bp-tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut file = fs::OpenOptions::new().create_new(true).write(true)
        .mode(if old.is_some() { 0o600 } else { 0o666 }).open(&tmp)?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        if let Some(perms) = mode.map(fs::Permissions::from_mode).or(old) { file.set_permissions(perms)? }
        drop(file);
        crate::plat::fs::rename(&tmp, p)
    })();
    if result.is_err() { let _ = fs::remove_file(tmp); }
    result
}

#[cfg(all(test, unix))]
#[test]
fn replacing_text_keeps_private_modes_and_links() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let home = crate::plat::tmp::dir("edit");
    let f = home.join("original");
    replace_text(&f, "old", Some(0o600)).unwrap();
    replace_text(&f, "new", None).unwrap();
    assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
    let link = home.join("link");
    symlink(&f, &link).unwrap();
    replace_text(&link, "through the link", None).unwrap();
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "through the link");
    std::fs::hard_link(&f, home.join("other")).unwrap();
    replace_text(&f, "both names", None).unwrap();
    assert_eq!(std::fs::read_to_string(home.join("other")).unwrap(), "both names");
}

/// For a file read once, when the hub starts, and written whole later: what `parse` makes of it, None when there is none. One that cannot be read (tried
/// three times) or understood is moved aside to `<name>.unreadable-<seconds>`, and the hub's log says so.
pub fn or_aside<T>(p: &Path, parse: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let mut why = String::new();
    for n in 0..3 {
        if n > 0 { std::thread::sleep(std::time::Duration::from_millis(100)) }
        match read(p) {
            Ok(None) => return None,
            Ok(Some(b)) => { if let Some(v) = parse(&b) { return Some(v) } why = "it is damaged".into(); break }
            Err(e) => why = e.to_string(),
        }
    }
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut to = p.as_os_str().to_owned(); to.push(format!(".unreadable-{at}"));
    match std::fs::rename(p, &to) {
        Ok(()) => eprintln!("hub: {} could not be read ({why}); it is kept as {}", p.display(), Path::new(&to).display()),
        Err(e) => eprintln!("hub: {} could not be read ({why}) nor moved aside ({e})", p.display()),
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    /// What a folder holds of files moved aside: (name before the seconds, bytes).
    pub fn aside(d: &Path) -> Vec<(String, Vec<u8>)> {
        std::fs::read_dir(d).unwrap().flatten().filter_map(|e| { let n = e.file_name().to_string_lossy().into_owned(); n.split_once(".unreadable-").map(|(a, _)| (a.to_string(), std::fs::read(e.path()).unwrap())) }).collect()
    }
    #[test] fn a_missing_file_is_empty_and_any_other_failure_is_not() {
        let d = crate::plat::tmp::dir("kept"); let f = d.join("a.json");
        assert_eq!(read(&f).unwrap(), None); assert_eq!(or_aside(&f, |b| Some(b.len())), None); assert!(aside(&d).is_empty());
        std::fs::write(&f, b"abc").unwrap(); assert_eq!(text(&f).unwrap().as_deref(), Some("abc")); assert_eq!(or_aside(&f, |b| Some(b.len())), Some(3));
        std::fs::write(&f, [0xff, 0xfe]).unwrap(); assert!(text(&f).is_err()); assert_eq!(read(&f).unwrap().unwrap().len(), 2);
        assert_eq!(or_aside(&f, |_| None::<()>), None); assert!(!f.exists()); assert_eq!(aside(&d), [("a.json".to_string(), vec![0xff, 0xfe])]);
        std::fs::create_dir(&f).unwrap(); assert!(read(&f).is_err(), "there, and not to be read");
    }
}
#[cfg(test)] pub use tests::aside;
