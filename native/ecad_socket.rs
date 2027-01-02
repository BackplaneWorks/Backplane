//! The private folder in which the Desktop's Backplane-eCAD editor listens, and in which the hub looks for it. Compiled into both, so
//! that they cannot disagree: without the socket agents do not edit the open document, and nobody knows of its unsaved edits.
use std::{
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

const NAME: &str = "backplane-blood";
/// The longest name in it: a project's 16 digits, the request socket and its events (`<socket>.events`).
#[cfg(any(target_os = "macos", test))]
const LONGEST: &str = "0123456789abcdef.sock.events";

/// `Ok(None)`: this session has no such folder, so no editor listens (Linux without XDG_RUNTIME_DIR). `Err`: there has to be one and it
/// cannot be used, so an editor may be open that nobody can ask. `make`: for who listens there.
#[cfg(not(target_os = "macos"))]
pub fn folder(make: bool) -> Result<Option<PathBuf>, String> {
    let Some(base) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute()) else { return Ok(None) };
    if make && !private(&base) {
        return Ok(None);
    }
    Ok(inside(&base, make).ok())
}

/// macOS sets no XDG_RUNTIME_DIR, and a shell that does reaches only one of the two. So it is never asked: the system names the same folder
/// to every process of this user. Not the temporary one beside it, which is emptied after days and which sandboxed agents may write in.
#[cfg(target_os = "macos")]
pub fn folder(_make: bool) -> Result<Option<PathBuf>, String> {
    let mut name = [0u8; libc::PATH_MAX as usize];
    // SAFETY: `name` is writable for the length given.
    let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_DIR, name.as_mut_ptr().cast(), name.len()) };
    if n < 2 || n > name.len() {
        return Err("macOS names no folder for this user's own files (getconf DARWIN_USER_DIR)".into()); // i18n-ok: for an agent
    }
    use std::os::unix::ffi::OsStrExt;
    let base = Path::new(std::ffi::OsStr::from_bytes(&name[..n - 1]));
    // Others may look into it, but only this user may change what is there.
    let own = std::fs::metadata(base).is_ok_and(|m| m.is_dir() && m.uid() == me() && m.mode() & 0o022 == 0);
    if !base.is_absolute() || !own {
        return Err(format!("{} is not this user's own folder", base.display())); // i18n-ok: for an agent
    }
    // The hub makes it too: whatever keeps the Desktop from it then keeps the hub from it as well, and the hub knows.
    let dir = inside(base, true)?;
    if !fits(&dir) {
        return Err(format!("{} is too long a path for a socket", dir.display())); // i18n-ok: for an agent
    }
    Ok(Some(dir))
}
/// A Mac's sockets have paths of 103 bytes at most.
#[cfg(any(target_os = "macos", test))]
fn fits(dir: &Path) -> bool {
    // SAFETY: all zeroes is a valid sockaddr_un.
    dir.join(LONGEST).as_os_str().len() < unsafe { std::mem::zeroed::<libc::sockaddr_un>() }.sun_path.len()
}

fn me() -> u32 {
    // SAFETY: geteuid has no arguments or preconditions.
    unsafe { libc::geteuid() }
}
/// A real folder that this user alone can enter.
fn private(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir() && m.mode() & 0o077 == 0 && m.uid() == me())
}

fn inside(base: &Path, make: bool) -> Result<PathBuf, String> {
    let dir = base.join(NAME);
    let made = if make { std::fs::DirBuilder::new().mode(0o700).create(&dir) } else { Ok(()) };
    if !private(&dir) {
        return Err(match made {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => format!("{} cannot be made: {e}", dir.display()), // i18n-ok: for an agent
            _ => format!("{} is not a folder that only this user can enter. Delete it, then open the editor again", dir.display()), // i18n-ok: for an agent
        });
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};

    fn base(name: &str) -> PathBuf {
        let d = PathBuf::from(format!("/tmp/ecad-sock-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::DirBuilder::new().mode(0o700).create(&d).unwrap();
        d
    }

    #[test]
    fn only_a_folder_of_this_user_alone_is_used() {
        let b = base("own");
        assert!(inside(&b, false).is_err(), "nobody made it yet");
        let dir = inside(&b, true).unwrap();
        assert_eq!(dir.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!((inside(&b, true).as_ref(), inside(&b, false).as_ref()), (Ok(&dir), Ok(&dir)));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(inside(&b, true).unwrap_err().contains("only this user"));
        std::fs::remove_dir(&dir).unwrap();
        // another folder under its name
        std::os::unix::fs::symlink("/tmp", &dir).unwrap();
        assert!(inside(&b, true).is_err());
        std::fs::remove_file(&dir).unwrap();
        std::fs::write(&dir, "").unwrap();
        assert!(inside(&b, true).is_err());
        std::fs::remove_dir_all(b).unwrap();
    }

    #[test]
    fn the_longest_name_is_checked_as_the_system_takes_it() {
        let b = base("long");
        let dir = inside(&b, true).unwrap();
        assert!(fits(&dir));
        drop(UnixListener::bind(dir.join(LONGEST)).unwrap());
        let deep = b.join("d".repeat(80));
        std::fs::create_dir(&deep).unwrap();
        assert!(!fits(&deep) && UnixListener::bind(deep.join(LONGEST)).is_err());
        std::fs::remove_dir_all(b).unwrap();
    }

    /// Run by the next test in a process of its own.
    #[test]
    fn says_the_folder() {
        if std::env::var_os("ECAD_SOCKET_SAY").is_some() {
            println!("folder={:?}", folder(true));
        }
    }

    /// A Mac has no XDG_RUNTIME_DIR. Started from Finder, launchd or a shell that has one, all find the same folder.
    #[cfg(target_os = "macos")]
    #[test]
    fn every_process_of_a_mac_user_finds_the_same_folder() {
        let dir = folder(true).unwrap().unwrap();
        assert!(private(&dir));
        let sock = dir.join(format!("{:016x}.sock.events", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        drop(UnixListener::bind(&sock).expect("the longest name fits"));
        std::fs::remove_file(&sock).unwrap();
        let name = std::thread::current().name().unwrap().replace("every_process_of_a_mac_user_finds_the_same_folder", "says_the_folder");
        for env in [None, Some("/tmp"), Some("")] {
            let mut c = std::process::Command::new(std::env::current_exe().unwrap());
            c.args(["--exact", &name, "--nocapture"]).env_clear().env("ECAD_SOCKET_SAY", "1");
            if let Some(v) = env {
                c.envs([("XDG_RUNTIME_DIR", v), ("TMPDIR", v)]);
            }
            let out = String::from_utf8(c.output().unwrap().stdout).unwrap();
            assert!(out.contains(&format!("folder={:?}", Ok::<_, String>(Some(&dir)))), "{env:?}: {out}");
        }
    }
}
