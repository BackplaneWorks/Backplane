//! Linux: Bubblewrap's command line (a mount, PID and IPC namespace of the agent's own, a network one when the network is off) and
//! Landlock (the kernel's own file and network rules, applied by this program to itself just before it becomes the agent, exec.rs).
//! Either works without the other; together a hole in one is covered by the other. Landlock goes through raw syscalls (libc has the
//! numbers), so the hub needs no crate for it and builds offline.
use super::Spec;
use std::path::{Path, PathBuf};

/// What Strict reads of the system. Workspace reads everything.
pub const SYSTEM_RO: &[&str] = &["/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/nix", "/snap", "/sys", "/run/systemd/resolve", "/run/resolvconf", "/run/NetworkManager", "/run/current-system", "/var/lib/snapd", "/var/lib/flatpak"];

fn s(p: &Path) -> String { p.to_string_lossy().into_owned() }
fn depth(p: &Path) -> usize { p.components().count() }

/// bwrap's arguments (after `bwrap`, before `--`). `net_ns`: bwrap can make a network namespace here. `helper`: this hub's program,
/// which must be there inside to apply Landlock. Mounts are laid from the outside in, so a later one lies over an earlier one:
/// the root, then devices and temp, then what is readable, then what is writable, and logins and keys last of all.
pub fn bwrap_args(sp: &Spec, net_ns: bool, helper: Option<&Path>) -> Vec<String> {
    let mut a: Vec<String> = ["--die-with-parent", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--unshare-cgroup-try"].iter().map(|x| x.to_string()).collect();
    if !sp.net && net_ns { a.push("--unshare-net".into()) }
    let mut made: Vec<PathBuf> = vec![];
    if sp.strict {
        a.extend(["--tmpfs".into(), "/".into()]);
        for r in SYSTEM_RO { let p = Path::new(r);
            match std::fs::read_link(p) { Ok(t) => a.extend(["--symlink".into(), s(&t), r.to_string()]), Err(_) => if p.exists() { a.extend(["--ro-bind".into(), r.to_string(), r.to_string()]) } } }
        a.extend(["--dev".into(), "/dev".into(), "--proc".into(), "/proc".into(), "--tmpfs".into(), "/tmp".into(), "--dir".into(), "/var/tmp".into(), "--dir".into(), s(&sp.home)]);
        let mut ro: Vec<&PathBuf> = sp.ro.iter().collect(); let h = helper.and_then(super::real); if let Some(h) = &h { if !ro.contains(&h) { ro.push(h) } }
        ro.sort_by_key(|p| depth(p));
        for p in ro { a.extend(["--ro-bind".into(), s(p), s(p)]); made.push(p.clone()) }
    } else {
        a.extend(["--ro-bind".into(), "/".into(), "/".into(), "--dev-bind".into(), "/dev".into(), "/dev".into(), "--proc".into(), "/proc".into()]);
        // a /tmp of the agent's own, as in Strict: other programs' temporary files and sockets are not there to read, change or connect to
        for t in super::SHARED_TMP { if Path::new(t).is_dir() { a.extend(["--tmpfs".into(), t.to_string()]) } }
        let mut ro: Vec<&PathBuf> = sp.ro.iter().collect(); let h = helper.and_then(super::real); if let Some(h) = &h { if super::SHARED_TMP.iter().any(|t| h.starts_with(t)) && !ro.contains(&h) { ro.push(h) } }
        ro.sort_by_key(|p| depth(p));
        for p in ro { a.extend(["--ro-bind".into(), s(p), s(p)]) }
    }
    let mut rw: Vec<&PathBuf> = sp.rw.iter().collect(); rw.sort_by_key(|p| depth(p));
    for p in rw { a.extend(["--bind".into(), s(p), s(p)]) }
    // logins and keys: read-only where they can be read (Workspace), an empty read-only folder or file where they cannot (Strict);
    // the hub's vault is that empty folder in every profile
    let blank = |a: &mut Vec<String>, p: &Path| if p.is_dir() { a.extend(["--tmpfs".into(), s(p), "--remount-ro".into(), s(p)]) } else { a.extend(["--ro-bind".into(), "/dev/null".into(), s(p)]) };
    let there = |p: &Path| !sp.strict || sp.rw.iter().chain(made.iter()).any(|w| p.starts_with(w));
    let mut deny: Vec<&PathBuf> = sp.deny.iter().collect(); deny.sort_by_key(|p| depth(p));
    for p in deny { if !there(p) { continue } if sp.strict { blank(&mut a, p) } else { a.extend(["--ro-bind".into(), s(p), s(p)]) } }
    let mut hide: Vec<&PathBuf> = sp.hide.iter().collect(); hide.sort_by_key(|p| depth(p));
    for p in hide { if there(p) { blank(&mut a, p) } }
    // the socket that leads to the hub's port, wherever it lies (the agent's /tmp is its own)
    if let Some(b) = sp.bridge.as_ref().filter(|_| !sp.net && net_ns) { a.extend(["--ro-bind".into(), s(b), s(b)]) }
    if sp.strict { a.extend(["--remount-ro".into(), "/".into()]) }
    // no capability inside, whoever runs the hub: an unprivileged bwrap has none to give, a privileged one gives none
    a.extend(["--cap-drop".into(), "ALL".into()]);
    a.extend(["--chdir".into(), s(&sp.cwd)]);
    a
}

// Landlock's ABI (include/uapi/linux/landlock.h): the numbers are the kernel's, the same on every architecture.
#[cfg(any(target_os = "linux", test))]
pub const FS_EXECUTE: u64 = 1 << 0;
#[cfg(any(target_os = "linux", test))]
pub const FS_WRITE_FILE: u64 = 1 << 1;
#[cfg(any(target_os = "linux", test))]
pub const FS_READ_FILE: u64 = 1 << 2;
#[cfg(any(target_os = "linux", test))]
pub const FS_READ_DIR: u64 = 1 << 3;
#[cfg(any(target_os = "linux", test))]
pub const FS_REMOVE_DIR: u64 = 1 << 4;
#[cfg(any(target_os = "linux", test))]
pub const FS_REMOVE_FILE: u64 = 1 << 5;
#[cfg(any(target_os = "linux", test))]
pub const FS_MAKE_CHAR: u64 = 1 << 6;
#[cfg(any(target_os = "linux", test))]
pub const FS_MAKE_DIR: u64 = 1 << 7;
#[cfg(any(target_os = "linux", test))]
pub const FS_MAKE_REG: u64 = 1 << 8;
#[cfg(any(target_os = "linux", test))]
pub const FS_MAKE_SOCK: u64 = 1 << 9;
#[cfg(any(target_os = "linux", test))]
pub const FS_MAKE_FIFO: u64 = 1 << 10;
#[cfg(any(target_os = "linux", test))]
pub const FS_MAKE_BLOCK: u64 = 1 << 11;
#[cfg(any(target_os = "linux", test))]
pub const FS_MAKE_SYM: u64 = 1 << 12;
#[cfg(any(target_os = "linux", test))]
pub const FS_REFER: u64 = 1 << 13;
#[cfg(any(target_os = "linux", test))]
pub const FS_TRUNCATE: u64 = 1 << 14;
/// Network and scope bits, and the rights a rule on a file may carry: read only where the rules are applied (Linux).
#[cfg(target_os = "linux")]
mod more {
    pub const NET_BIND_TCP: u64 = 1 << 0; pub const NET_CONNECT_TCP: u64 = 1 << 1;
    pub const SCOPE_ABSTRACT_UNIX: u64 = 1 << 0; pub const SCOPE_SIGNAL: u64 = 1 << 1;
}
#[cfg(target_os = "linux")]
pub use more::*;
#[cfg(any(target_os = "linux", test))]
const FS_READ: u64 = FS_EXECUTE | FS_READ_FILE | FS_READ_DIR;
/// The rights a rule on a file (not a folder) may carry: the kernel refuses any other with EINVAL.
#[cfg(target_os = "linux")]
const FS_FILE: u64 = FS_EXECUTE | FS_WRITE_FILE | FS_READ_FILE | FS_TRUNCATE;

/// Every file right this kernel's Landlock knows (ABI 1: the first 13; 2 adds moving between folders; 3 truncating).
#[cfg(any(target_os = "linux", test))]
pub fn fs_all(abi: i32) -> u64 { let mut m = FS_READ | FS_WRITE_FILE | FS_REMOVE_DIR | FS_REMOVE_FILE | FS_MAKE_CHAR | FS_MAKE_DIR | FS_MAKE_REG | FS_MAKE_SOCK | FS_MAKE_FIFO | FS_MAKE_BLOCK | FS_MAKE_SYM; if abi >= 2 { m |= FS_REFER } if abi >= 3 { m |= FS_TRUNCATE } m }

/// What to apply: built by the hub, carried to the child as JSON (exec.rs).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// Everything is readable (Workspace, and Strict inside bwrap, where only what may be read is there at all); else `ro` and the system.
    pub read_all: bool,
    pub rw: Vec<PathBuf>, pub ro: Vec<PathBuf>,
    /// Never writable, even inside an `rw` folder (Landlock has no "but not": the folder is opened child by child around them).
    pub deny: Vec<PathBuf>,
    /// Never readable, even inside an `ro` folder (when not everything is readable): opened around, the same way.
    pub hide: Vec<PathBuf>,
    /// Block TCP but for `port` (ABI 4 and up; below it the caller has said the network is not blocked).
    pub block_net: bool, pub port: Option<u16>,
    /// Strict: no talking to abstract sockets or signalling processes outside (ABI 6).
    pub scope: bool,
}

/// `root` as the folders and files to allow so that nothing under a `deny` path is covered: itself when none is inside it, else its
/// children, opened the same way around the ones that hold one.
#[cfg(any(target_os = "linux", test))]
pub fn carve(root: &Path, deny: &[PathBuf]) -> Vec<PathBuf> {
    if deny.iter().any(|d| root == d || root.starts_with(d)) { return vec![] }
    if !deny.iter().any(|d| d.starts_with(root)) { return vec![root.to_path_buf()] }
    let mut out = vec![];
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() { out.extend(carve(&e.path(), deny)) }
    out
}

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    #[repr(C)] struct RulesetAttr { handled_access_fs: u64, handled_access_net: u64, scoped: u64 }
    #[repr(C, packed)] struct PathBeneath { allowed_access: u64, parent_fd: i32 }
    #[repr(C)] struct NetPort { allowed_access: u64, port: u64 }
    const RULE_PATH_BENEATH: libc::c_int = 1; const RULE_NET_PORT: libc::c_int = 2; const CREATE_VERSION: u32 = 1;
    fn err(what: &str) -> String { format!("{what}: {}", std::io::Error::last_os_error()) }

    /// The kernel's Landlock ABI, or why there is none (not built in, or not in the `lsm=` list).
    pub fn abi() -> Result<i32, String> {
        let v = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<libc::c_void>(), 0usize, CREATE_VERSION) };
        if v >= 1 { return Ok(v as i32) }
        let e = std::io::Error::last_os_error();
        Err(match e.raw_os_error() { Some(libc::ENOSYS) => "this kernel was built without Landlock".into(), Some(libc::EOPNOTSUPP) => "Landlock is in the kernel but not switched on (it is missing from the lsm= boot option)".into(), _ => e.to_string() })
    }
    fn open(p: &Path) -> Option<OwnedFd> {
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    }
    fn allow(ruleset: &OwnedFd, p: &Path, access: u64) -> Result<(), String> {
        let Some(fd) = open(p) else { return Ok(()) }; // gone since the hub looked: nothing to allow
        let is_dir = std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false);
        let access = if is_dir { access } else { access & FS_FILE };
        if access == 0 { return Ok(()) }
        let attr = PathBeneath { allowed_access: access, parent_fd: fd.as_raw_fd() };
        let r = unsafe { libc::syscall(libc::SYS_landlock_add_rule, ruleset.as_raw_fd(), RULE_PATH_BENEATH, &attr as *const PathBeneath, 0u32) };
        if r != 0 { return Err(err(&format!("a Landlock rule for {}", p.display()))) }
        Ok(())
    }
    /// Restrict this process (and everything it starts) for good. Returns the ABI used.
    pub fn apply(r: &Rules) -> Result<i32, String> {
        let abi = abi()?;
        let all = fs_all(abi);
        let net = if r.block_net && abi >= 4 { NET_BIND_TCP | NET_CONNECT_TCP } else { 0 };
        let scoped = if abi >= 6 { SCOPE_SIGNAL | if r.scope { SCOPE_ABSTRACT_UNIX } else { 0 } } else { 0 };
        let attr = RulesetAttr { handled_access_fs: all, handled_access_net: net, scoped };
        let size = if abi >= 6 { 24 } else if abi >= 4 { 16 } else { 8 };
        let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &attr as *const RulesetAttr, size as usize, 0u32) };
        if fd < 0 { return Err(err("Landlock's ruleset")) }
        let rs = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        let write = all;
        if r.read_all { allow(&rs, Path::new("/"), FS_READ & all)? } else {
            for p in SYSTEM_RO.iter().map(Path::new) { allow(&rs, p, FS_READ & all)? }
            for root in &r.ro { for p in carve(root, &r.hide) { allow(&rs, &p, FS_READ & all)? } }
        }
        // devices are used, never made; /proc is the kernel's to guard; shared memory is scratch
        allow(&rs, Path::new("/dev"), (FS_READ | FS_WRITE_FILE | FS_TRUNCATE) & all)?;
        allow(&rs, Path::new("/dev/shm"), write)?;
        allow(&rs, Path::new("/proc"), (FS_READ | FS_WRITE_FILE) & all)?;
        for root in &r.rw { for p in carve(root, &r.deny) { allow(&rs, &p, write)? } }
        if net != 0 { if let Some(port) = r.port {
            let a = NetPort { allowed_access: NET_CONNECT_TCP, port: port as u64 };
            if unsafe { libc::syscall(libc::SYS_landlock_add_rule, rs.as_raw_fd(), RULE_NET_PORT, &a as *const NetPort, 0u32) } != 0 { return Err(err("a Landlock rule for the hub's port")) }
        } }
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 { return Err(err("no_new_privs")) }
        if unsafe { libc::syscall(libc::SYS_landlock_restrict_self, rs.as_raw_fd(), 0u32) } != 0 { return Err(err("Landlock's restrict_self")) }
        Ok(abi)
    }
}
#[cfg(target_os = "linux")]
pub use sys::{abi, apply};
#[cfg(not(target_os = "linux"))]
pub fn abi() -> Result<i32, String> { Err("Landlock is Linux's".into()) }
#[cfg(not(target_os = "linux"))]
pub fn apply(_r: &Rules) -> Result<i32, String> { Err("Landlock is Linux's".into()) }

#[cfg(test)]
mod tests {
    use super::*;
    fn spec(strict: bool, net: bool) -> Spec { Spec { strict, net, rw: vec!["/w/proj/.backplane/worktrees/a".into(), "/w/proj".into(), "/home/user/.claude".into()], tmp: vec!["/tmp".into()], ro: vec!["/home/user/.cargo".into()], deny: vec![], hide: vec![], home: "/home/user".into(), cwd: "/w/proj/.backplane/worktrees/a".into(), hub_port: Some(4000), bridge: None } }
    fn pos(a: &[String], flag: &str, path: &str) -> usize { a.windows(2).position(|w| w[0] == flag && w[1] == path).unwrap_or_else(|| panic!("{flag} {path} in {a:?}")) }
    #[test] fn workspace_mounts_the_root_read_only_and_the_workspace_over_it() {
        let a = bwrap_args(&spec(false, true), true, None);
        assert!(a.windows(2).any(|w| w[0] == "--cap-drop" && w[1] == "ALL"), "{a:?}");
        assert!(a.contains(&"--die-with-parent".to_string()) && a.contains(&"--unshare-pid".to_string()) && a.contains(&"--unshare-ipc".to_string()) && !a.contains(&"--unshare-net".to_string()));
        let root = pos(&a, "--ro-bind", "/");
        // (a machine with no /tmp folder, as Windows building these arguments in a test, has none to cover)
        if Path::new("/tmp").is_dir() { assert!(root < pos(&a, "--tmpfs", "/tmp") && pos(&a, "--tmpfs", "/tmp") < pos(&a, "--bind", "/w/proj"), "the agent's own /tmp, under the workspace"); }
        assert!(!a.windows(3).any(|w| w[0] == "--bind" && (w[1] == "/tmp" || w[1] == "/var/tmp")), "the machine's shared temporary folders are never the agent's to write");
        assert!(pos(&a, "--bind", "/w/proj") < pos(&a, "--bind", "/w/proj/.backplane/worktrees/a"), "outer before inner");
        assert_eq!(&a[a.len() - 2..], ["--chdir", "/w/proj/.backplane/worktrees/a"]);
        assert!(!a.iter().any(|x| x == "/home/user"), "the home is never bound writable: {a:?}");
        assert!(bwrap_args(&spec(false, false), true, None).contains(&"--unshare-net".to_string()));
        assert!(!bwrap_args(&spec(false, false), false, None).contains(&"--unshare-net".to_string()), "a namespace bwrap cannot make is not asked for (status() has said so)");
    }
    #[test] fn strict_starts_from_nothing_and_ends_read_only() {
        let a = bwrap_args(&spec(true, true), true, None);
        assert_eq!(&a[5..7], ["--tmpfs", "/"]); assert!(!a.windows(3).any(|w| w[0] == "--ro-bind" && w[1] == "/" && w[2] == "/"));
        assert!(pos(&a, "--tmpfs", "/tmp") < pos(&a, "--ro-bind", "/home/user/.cargo") && pos(&a, "--ro-bind", "/home/user/.cargo") < pos(&a, "--bind", "/w/proj"));
        assert!(pos(&a, "--remount-ro", "/") > pos(&a, "--bind", "/home/user/.claude"), "the scratch root is sealed after everything is mounted");
        assert!(!a.iter().any(|x| x == "--dev-bind"), "Strict gets devices of its own");
    }
    #[test] fn a_writable_folder_is_opened_around_what_must_stay_closed() {
        let d = crate::plat::tmp::dir("sbx-carve"); for p in ["home/.ssh", "home/proj/src", "home/.config/gh", "home/.config/app"] { std::fs::create_dir_all(d.join(p)).unwrap() } std::fs::write(d.join("home/notes.txt"), "x").unwrap();
        let deny = vec![d.join("home/.ssh"), d.join("home/.config/gh")];
        let mut got = carve(&d.join("home"), &deny); got.sort();
        assert_eq!(got, vec![d.join("home/.config/app"), d.join("home/notes.txt"), d.join("home/proj")]);
        assert_eq!(carve(&d.join("home/proj"), &deny), vec![d.join("home/proj")]);
        assert!(carve(&d.join("home/.ssh"), &deny).is_empty());
        assert_eq!(fs_all(1).count_ones(), 13); assert!(fs_all(2) & FS_REFER != 0 && fs_all(3) & FS_TRUNCATE != 0 && fs_all(1) & FS_REFER == 0);
    }
}
