//! KiCad's lock files, read by the hub before it lets a KiCad open a project or a document (the release check's Linux stall, Nov 16;
//! bp.13 opens over a lock without asking, so this is what keeps two KiCads from saving over each other).
//!
//! KiCad writes `~<file>.lck` beside the project, board and schematic it opens: JSON {"username","hostname","token"}, and holds a
//! `flock` on it while it runs (since 9ededb57e9, in bp.12.4: a lock nobody holds is one it reclaims by itself). So a lock is:
//!   - stale: written on this computer (its hostname is this host's) and nobody holds it (its KiCad died): the hub removes it and logs it.
//!     A lock naming another computer, or none (unreadable, no hostname), is never removed: on a shared or synced folder another
//!     computer's KiCad may hold it there, and no flock reaches across machines, so "not held" here proves nothing about it;
//!   - ours: held by a KiCad this hub started (`--parent-pid <this hub>`): the GUI session we have, or our headless server (retired first);
//!   - foreign: held by any other live process (the person's own KiCad, another Backplane's), or written by another computer (a shared
//!     folder: its holder is not ours to see): the person is asked in the pane, Open anyway or Cancel, before KiCad opens the document.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The lock file KiCad keeps for `doc`.
pub fn lock_path(doc: &str) -> Option<PathBuf> {
    let p = Path::new(doc);
    Some(p.parent()?.join(format!("~{}.lck", p.file_name()?.to_string_lossy())))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// no lock file
    Free,
    /// a lock file nobody holds: left by a KiCad that ended
    Stale,
    /// a lock file whose holder this platform cannot see (no flock test): left alone, KiCad decides
    Unknown,
    /// held by a KiCad this hub started (its pid)
    Ours(u32),
    /// held by a KiCad an earlier run of a Backplane hub started, whose hub is gone (`--parent-pid` names a process no longer there): left
    /// running when Backplane was killed (lane K's clean-box R3)
    Orphan(u32),
    /// held by another process here (its pid when known), or written on another computer
    Foreign { pid: Option<u32>, user: String, host: String, what: String },
}

#[derive(Clone, Debug, Default)]
pub struct Seen { pub user: String, pub host: String, pub held: Option<bool>, pub pid: Option<u32>, pub cmdline: String }

/// Whether a lock is one the hub may remove: nobody holds it here (the same test KiCad makes) AND it names this computer. A lock naming
/// another computer, or no computer at all (unreadable, an empty hostname), is not: its KiCad may run on another machine sharing the folder.
pub fn stale_here(s: &Seen, me_host: &str) -> bool { s.held == Some(false) && !s.host.is_empty() && !me_host.is_empty() && s.host.eq_ignore_ascii_case(me_host) }
/// What the lock of `doc` is, against this hub's pid and this computer's user and host.
pub fn classify(seen: Option<&Seen>, hub_pid: u32, _me_user: &str, me_host: &str) -> Verdict {
    let Some(s) = seen else { return Verdict::Free };
    let other_host = !s.host.is_empty() && !me_host.is_empty() && !s.host.eq_ignore_ascii_case(me_host);
    match s.held {
        // nobody holds it here, and it was written here: its KiCad ended. One naming another computer, or none, is foreign: it may still be
        // open there (a shared folder: no flock across machines); the person is asked, never the file removed
        Some(false) if stale_here(s, me_host) => Verdict::Stale,
        None if !other_host => Verdict::Unknown,
        Some(true) if s.pid.is_some() && parent_pid_arg(&s.cmdline) == Some(hub_pid) => Verdict::Ours(s.pid.unwrap_or(0)),
        _ => Verdict::Foreign { pid: s.pid, user: s.user.clone(), host: s.host.clone(), what: program_of(&s.cmdline) },
    }
}

/// The `--parent-pid` a KiCad of Backplane's was started with.
pub fn parent_pid_arg(cmdline: &str) -> Option<u32> {
    let mut it = cmdline.split('\0').flat_map(|a| a.split(' '));
    while let Some(a) = it.next() { if a == "--parent-pid" { return it.next()?.parse().ok() } }
    None
}

/// A foreign holder that is a Backplane KiCad (embedded, or a headless api-server) whose hub (`--parent-pid`) is gone: an orphan.
pub fn orphaned(v: Verdict, alive: impl Fn(u32) -> bool) -> Verdict {
    if let Verdict::Foreign { pid: Some(p), .. } = &v {
        let cmd = cmdline_of(*p);
        if let Some(parent) = parent_pid_arg(&cmd) {
            if (cmd.contains("--embedded") || cmd.contains("api-server")) && !alive(parent) { return Verdict::Orphan(*p) }
        }
    }
    v
}

/// What holds it, in words: "KiCad (pid 123)", "kicad-cli (pid 9)", "" unknown.
fn program_of(cmdline: &str) -> String {
    let first = cmdline.split('\0').next().unwrap_or("");
    Path::new(first).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()
}

/// Read the lock of `doc` on this computer: its owner (the JSON), whether a process holds its flock, and which (Linux: /proc/locks).
pub fn inspect(doc: &str) -> Option<Seen> { inspect_file(&lock_path(doc)?) }
/// The same for a lock file by its own path.
pub fn inspect_file(path: &Path) -> Option<Seen> {
    let path = path.to_path_buf();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        // An existing but unreadable lock is not an absent lock. Keep its owner unknown so the notice path asks instead of opening over it.
        Err(_) => String::new(),
    };
    let j: Value = serde_json::from_str(&text).unwrap_or(json!({}));
    let mut s = Seen { user: j["username"].as_str().unwrap_or("").into(), host: j["hostname"].as_str().unwrap_or("").into(), ..Default::default() };
    s.held = held(&path);
    if s.held == Some(true) {
        s.pid = holder_pid(&path);
        if let Some(pid) = s.pid { s.cmdline = cmdline_of(pid); }
    }
    Some(s)
}

/// Split a Windows command line into NUL-separated arguments (respecting double quotes) so `program_of` and `parent_pid_arg`
/// handle paths with spaces such as `"C:\Program Files\KiCad\10.0\bin\kicad.exe" --parent-pid 42`.
pub(crate) fn split_win_cmdline(raw: &str) -> String {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut any = false;
    for ch in raw.trim().chars() {
        match ch {
            '"' => { in_quotes = !in_quotes; any = true; }
            c if c.is_whitespace() && !in_quotes => {
                if any || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => { cur.push(c); any = true; }
        }
    }
    if any || !cur.is_empty() { args.push(cur); }
    args.join("\0")
}

/// Windows: read another process's command line directly via `NtQueryInformationProcess(ProcessCommandLineInformation)`
/// without spawning `powershell.exe` or touching WMI/CIM.
#[cfg(windows)]
fn win_cmdline_native(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
    const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005_u32 as i32;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
    const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023_u32 as i32;

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *const u16,
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryInformationProcess(
            process_handle: HANDLE,
            process_information_class: u32,
            process_information: *mut core::ffi::c_void,
            process_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    if pid == 0 { return None }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() { return None }
        let mut buf: Vec<usize> = vec![0usize; 512]; // 4 KiB aligned buffer
        let mut needed: u32 = 0;
        let mut status = NtQueryInformationProcess(
            h,
            PROCESS_COMMAND_LINE_INFORMATION,
            buf.as_mut_ptr().cast(),
            (buf.len() * std::mem::size_of::<usize>()) as u32,
            &mut needed,
        );
        if matches!(status, STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_TOO_SMALL | STATUS_BUFFER_OVERFLOW)
            && needed > 0
            && (needed as usize) <= (1 << 20)
        {
            let words = (needed as usize).div_ceil(std::mem::size_of::<usize>());
            buf.resize(words, 0);
            status = NtQueryInformationProcess(
                h,
                PROCESS_COMMAND_LINE_INFORMATION,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<usize>()) as u32,
                &mut needed,
            );
        }
        CloseHandle(h);
        if status < 0 || buf.len() * std::mem::size_of::<usize>() < std::mem::size_of::<UnicodeString>() {
            return None;
        }
        let us = &*(buf.as_ptr().cast::<UnicodeString>());
        if us.buffer.is_null() || us.length < 2 {
            return None;
        }
        let base = buf.as_ptr() as usize;
        let end = base + buf.len() * std::mem::size_of::<usize>();
        let ptr = us.buffer as usize;
        let byte_len = us.length as usize;
        if ptr < base || ptr > end || byte_len > end - ptr || ptr % std::mem::align_of::<u16>() != 0 {
            return None;
        }
        let slice = std::slice::from_raw_parts(us.buffer, byte_len / 2);
        let raw = String::from_utf16_lossy(slice);
        Some(split_win_cmdline(&raw))
    }
}

/// A process's command line, its arguments split by NUL (Linux /proc; Windows NtQueryInformationProcess; elsewhere `ps`, split at spaces).
pub fn cmdline_of(pid: u32) -> String {
    if let Ok(b) = std::fs::read(format!("/proc/{pid}/cmdline")) { return String::from_utf8_lossy(&b).to_string() }
    #[cfg(windows)]
    {
        return win_cmdline_native(pid).unwrap_or_default();
    }
    #[allow(unreachable_code)]
    crate::proc::std_cmd(crate::proc::Kind::Local, "ps").args(["-o", "command=", "-p", &pid.to_string()]).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().replace(' ', "\0")).unwrap_or_default()
}

/// Whether some process holds the lock file's flock (None: cannot tell on this platform).
#[cfg(unix)]
fn held(path: &Path) -> Option<bool> {
    use std::os::unix::io::AsRawFd;
    let f = std::fs::File::open(path).ok()?;
    // a shared, non-blocking try: refused while KiCad holds its exclusive lock; when free, released at once (the file closes)
    let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
    if r == 0 { unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN); } Some(false) }
    else if std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK) { Some(true) } else { None }
}
/// Windows (bp.13, 48440e2996): KiCad holds an exclusive byte-range lock on 1 byte at 0x40000000 of the .lck for its life (the file is
/// opened share read/write/delete, so the share mode says nothing); the test is KiCad's own FILE_LOCK::OpenForInspect (Carbon, Nov 16).
/// An older runtime takes no such lock: its lock reads as not held (stale), as KiCad itself would take it.
#[cfg(windows)]
fn held(path: &Path) -> Option<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{Foundation::{ERROR_IO_PENDING, ERROR_LOCK_VIOLATION, HANDLE}, Storage::FileSystem::{LockFileEx, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY}, System::IO::OVERLAPPED};
    use std::os::windows::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2 | 0x4).open(path).ok()?;
    let h = f.as_raw_handle() as HANDLE;
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.Anonymous.Anonymous.Offset = 0x4000_0000;
    let ok = unsafe { LockFileEx(h, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &mut ov) };
    if ok != 0 { unsafe { UnlockFileEx(h, 0, 1, 0, &mut ov); } return Some(false) }
    match std::io::Error::last_os_error().raw_os_error().map(|e| e as u32) { Some(ERROR_LOCK_VIOLATION) | Some(ERROR_IO_PENDING) => Some(true), _ => None }
}
#[cfg(not(any(unix, windows)))]
fn held(_path: &Path) -> Option<bool> { None }

/// The pid holding the flock on `path` (Linux: /proc/locks by the file's device and inode).
fn holder_pid(path: &Path) -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).ok()?;
        let (dev, ino) = (m.dev(), m.ino());
        let (maj, min) = (((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff), (dev & 0xff) | ((dev >> 12) & !0xff));
        let want = format!("{maj:02x}:{min:02x}:{ino}");
        let locks = std::fs::read_to_string("/proc/locks").ok()?;
        return locks.lines().find_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            // "1: FLOCK  ADVISORY  WRITE 1332987 103:02:12345 0 EOF" (a blocked waiter's line has "->" after the number)
            let f: Vec<&str> = f.into_iter().filter(|x| *x != "->").collect();
            (f.get(1) == Some(&"FLOCK") && f.get(5).is_some_and(|d| same_dev_ino(d, &want))).then(|| f.get(4)?.parse().ok()).flatten()
        });
    }
    // macOS: no /proc/locks; lsof on the one file names the processes that have it open (lane M: ~50 ms, no sudo for one's own)
    #[cfg(target_os = "macos")]
    {
        let me = std::process::id();
        let out = crate::proc::std_cmd(crate::proc::Kind::Local, "lsof").arg("-t").arg("--").arg(path).output().ok()?;
        return String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.trim().parse::<u32>().ok()).find(|p| *p != me);
    }
    // Windows: Restart Manager names every process with the file open (RmGetList; no admin). The holder keeps its .lck open for its life;
    // our own KiCad keeps its handle too while its lock is BUSY (bp.13's FILE_LOCK), so with several the one without `--parent-pid <hub>`
    // is the holder; when every one carries it, it is ours (lane B, Nov 16).
    #[cfg(windows)]
    {
        let me = std::process::id();
        let pids: Vec<u32> = rm_pids(path).into_iter().filter(|p| *p != me).collect();
        if pids.len() <= 1 { return pids.first().copied() }
        return pids.iter().copied().find(|p| parent_pid_arg(&cmdline_of(*p)) != Some(me)).or_else(|| pids.first().copied());
    }
    #[allow(unreachable_code)]
    { let _ = path; None }
}

/// The pids with `path` open (Restart Manager: RmStartSession, RmRegisterResources, RmGetList), [] when it cannot tell.
#[cfg(windows)]
fn rm_pids(path: &Path) -> Vec<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::RestartManager::{RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY, RM_PROCESS_INFO};
    let mut session = 0u32;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    if unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) } != 0 { return vec![] }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let files = [wide.as_ptr()];
    let mut out = vec![];
    if unsafe { RmRegisterResources(session, 1, files.as_ptr(), 0, std::ptr::null(), 0, std::ptr::null()) } == 0 {
        let (mut needed, mut have, mut reasons) = (0u32, 16u32, 0u32);
        let mut infos: Vec<RM_PROCESS_INFO> = vec![unsafe { std::mem::zeroed() }; 16];
        if unsafe { RmGetList(session, &mut needed, &mut have, infos.as_mut_ptr(), &mut reasons) } == 0 {
            out = infos[..have as usize].iter().map(|i| i.Process.dwProcessId).collect();
        }
    }
    unsafe { RmEndSession(session); }
    out
}
/// /proc/locks prints the device as hex major:minor with at least two digits each; compare numerically.
fn same_dev_ino(a: &str, b: &str) -> bool {
    let p = |s: &str| -> Option<(u64, u64, u64)> { let mut it = s.split(':'); Some((u64::from_str_radix(it.next()?, 16).ok()?, u64::from_str_radix(it.next()?, 16).ok()?, it.next()?.parse().ok()?)) };
    p(a).is_some() && p(a) == p(b)
}

/// This computer's user and host as KiCad writes them (wxGetUserId, wxGetHostName: the short host name).
pub fn me() -> (String, String) {
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    let host = hostname();
    (user, host)
}
fn hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        if unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) } == 0 {
            let n = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
            return String::from_utf8_lossy(&buf[..n]).split('.').next().unwrap_or("").to_string();
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// Remove a stale lock, saying so in the hub log: only one this computer wrote (its hostname is this host's) that nobody holds (`stale_here`).
/// Never one that is held, one naming another computer, or one naming none.
pub fn clear_stale(doc: &str, why: &str) -> bool { lock_path(doc).is_some_and(|p| clear_stale_file(&p, why)) }
/// The same for a lock file by its own path (a sweep of a folder's `~*.lck`).
pub fn clear_stale_file(p: &Path, why: &str) -> bool {
    let me_host = me().1;
    match inspect_file(p) { Some(s) if stale_here(&s, &me_host) => {} Some(s) => {
        if s.held == Some(false) { eprintln!("kicad locks: left the lock {} ({why}): nobody holds it here, but it {}", p.display(), if s.host.is_empty() { "names no computer".to_string() } else { format!("was written on {}", s.host) }); }
        return false } None => return false }
    let ok = std::fs::remove_file(&p).is_ok();
    if ok { eprintln!("kicad locks: removed the stale lock {} ({why})", p.display()); }
    ok
}

/// The words for who holds a lock: "KiCad (pid 412) of h at desktop", "h at laptop".
pub fn holder_words(v: &Verdict) -> String {
    match v {
        Verdict::Foreign { pid, user, host, what } => {
            let prog = if what.is_empty() { "another KiCad".to_string() } else { what.trim_end_matches(".real").to_string() };
            let who = match (user.is_empty(), host.is_empty()) { (false, false) => format!(" of {user} at {host}"), (false, true) => format!(" of {user}"), (true, false) => format!(" at {host}"),
                // its lock file names no one (unreadable, or written without them): it may be another computer's
                (true, true) if pid.is_none() => " (its lock file does not say whose or on which computer)".to_string(), _ => String::new() };
            match pid { Some(p) => format!("{prog} (pid {p}){who}"), None => format!("{prog}{who}") }
        }
        _ => String::new(),
    }
}

/// The person's answer was Open anyway: the lock is removed so this KiCad opens without asking (the other KiCad keeps its own open
/// file and may save over this one's work: the pane said so).
pub fn override_lock(doc: &str, holder: &str) {
    if let Some(p) = lock_path(doc) {
        let _ = std::fs::remove_file(&p);
        eprintln!("kicad locks: the person chose Open anyway over {holder}'s lock {}", p.display());
    }
}

#[cfg(test)]
mod tests {
    fn seen_at(host: &str, held: Option<bool>) -> Seen { Seen { user: "h".into(), host: host.into(), held, ..Default::default() } }
    /// Only a lock this computer wrote and nobody holds is stale; another computer's, or one naming none, is foreign (asked, never removed).
    #[test] fn a_lock_from_another_computer_or_none_is_never_stale() {
        assert_eq!(classify(Some(&seen_at("desk", Some(false))), 1, "h", "desk"), Verdict::Stale);
        assert_eq!(classify(Some(&seen_at("DESK", Some(false))), 1, "h", "desk"), Verdict::Stale, "KiCad's host name, case aside");
        assert!(matches!(classify(Some(&seen_at("laptop", Some(false))), 1, "h", "desk"), Verdict::Foreign { .. }), "another computer's: it may hold it there");
        assert!(matches!(classify(Some(&seen_at("", Some(false))), 1, "h", "desk"), Verdict::Foreign { .. }), "one naming no computer");
        assert!(matches!(classify(Some(&seen_at("desk", Some(true))), 1, "h", "desk"), Verdict::Foreign { .. }), "held here");
        assert!(!stale_here(&seen_at("desk", Some(false)), ""), "this host unknown: nothing is proven");
        assert_eq!(holder_words(&classify(Some(&seen_at("", Some(false))), 1, "h", "desk")), "another KiCad of h");
        let none = Seen { held: Some(false), ..Default::default() };
        assert_eq!(holder_words(&classify(Some(&none), 1, "h", "desk")), "another KiCad (its lock file does not say whose or on which computer)");
    }
    /// The removal itself checks the same: another computer's lock file (nobody holds it here) and one naming no computer survive; this
    /// computer's stale one is removed; a held one is untouched.
    #[cfg(unix)]
    #[test] fn only_this_computers_unheld_lock_is_removed() {
        let d = crate::plat::tmp::dir("locks-host"); let me_host = me().1; assert!(!me_host.is_empty());
        let mk = |name: &str, host: &str| { let p = d.path().join(name); std::fs::write(&p, json!({"hostname": host, "username": "h", "token": "t"}).to_string()).unwrap(); p };
        let other = mk("~a.kicad_pro.lck", "some-other-computer"); let blank = mk("~b.kicad_pro.lck", ""); let mine = mk("~c.kicad_pro.lck", &me_host);
        let junk = d.path().join("~d.kicad_pro.lck"); std::fs::write(&junk, "not json").unwrap();
        let heldp = mk("~e.kicad_pro.lck", &me_host);
        let f = std::fs::File::open(&heldp).unwrap(); use std::os::unix::io::AsRawFd; assert_eq!(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
        // flock is per open file description: this process's own hold blocks a second open's try, as KiCad's does
        assert!(!clear_stale_file(&other, "test") && other.exists(), "another computer's lock survives");
        assert!(!clear_stale_file(&blank, "test") && blank.exists(), "a lock naming no computer survives");
        assert!(!clear_stale_file(&junk, "test") && junk.exists(), "an unreadable lock survives");
        assert!(!clear_stale_file(&heldp, "test") && heldp.exists(), "a held lock is untouched");
        assert!(clear_stale_file(&mine, "test") && !mine.exists(), "this computer's stale lock is removed");
        drop(f);
    }
    use super::*;
    #[test] fn a_lock_is_stale_ours_or_foreign() {
        let seen = |held: Option<bool>, pid: Option<u32>, cmd: &str, host: &str| Seen { user: "h".into(), host: host.into(), held, pid, cmdline: cmd.into() };
        assert_eq!(classify(None, 10, "h", "desktop"), Verdict::Free);
        assert_eq!(classify(Some(&seen(Some(false), None, "", "desktop")), 10, "h", "desktop"), Verdict::Stale, "nobody holds it: its KiCad ended");
        assert_eq!(classify(Some(&seen(Some(true), Some(77), "/rt/bin/kicad-cli.real\0api-server\0/p/a.kicad_pro\0--socket\0/s\0--parent-pid\0010\0", "desktop")), 10, "h", "desktop"), Verdict::Ours(77));
        assert_eq!(classify(Some(&seen(Some(true), Some(77), "/rt/bin/kicad.real\0--embedded\0--parent-pid\010\0/p/a.kicad_pro", "desktop")), 10, "h", "desktop"), Verdict::Ours(77));
        assert!(matches!(classify(Some(&seen(Some(true), Some(55), "/usr/bin/kicad\0/p/a.kicad_pro", "desktop")), 10, "h", "desktop"), Verdict::Foreign { pid: Some(55), .. }), "the person's own KiCad");
        assert!(matches!(classify(Some(&seen(Some(true), Some(55), "/rt/kicad.real\0--parent-pid\0999", "desktop")), 10, "h", "desktop"), Verdict::Foreign { .. }), "another Backplane's KiCad");
        assert!(matches!(classify(Some(&seen(Some(false), None, "", "laptop")), 10, "h", "desktop"), Verdict::Foreign { .. }), "written on another computer: open there, perhaps");
        assert_eq!(parent_pid_arg("a\0--parent-pid\042\0b"), Some(42));
        let win = split_win_cmdline(r#""C:\Program Files\KiCad\10.0\bin\kicad.exe" --embedded --parent-pid 42 "C:\work\a b.kicad_pro""#);
        assert_eq!(parent_pid_arg(&win), Some(42));
        assert_eq!(win.split('\0').next(), Some(r"C:\Program Files\KiCad\10.0\bin\kicad.exe"));
        assert!(win.contains("--embedded"));
    }
    #[cfg(windows)]
    #[test] fn windows_cmdline_of_reads_own_process_without_spawning_powershell() {
        let cmd = cmdline_of(std::process::id());
        assert!(!cmd.is_empty(), "NtQueryInformationProcess must return current process command line");
        let exe = std::env::current_exe().unwrap();
        let stem = exe.file_stem().unwrap().to_string_lossy().to_ascii_lowercase();
        assert!(cmd.to_ascii_lowercase().contains(&stem), "cmdline {cmd:?} should name {stem}");
    }
    /// Windows: a lock held the way bp.13's KiCad holds it (the .lck open, its byte at 0x40000000 locked) reads held, and Restart Manager
    /// names the process that has it open (here this test's own: holder_pid leaves the hub's own pid out, rm_pids does not)
    #[cfg(windows)]
    #[test] fn a_held_byte_lock_is_seen_and_restart_manager_names_who_has_it_open() {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::{Foundation::HANDLE, Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY}, System::IO::OVERLAPPED};
        let d = crate::plat::tmp::dir("locks win");
        let doc = d.join("a.kicad_pro"); let lck = lock_path(&doc.to_string_lossy()).unwrap();
        std::fs::write(&lck, r#"{"hostname":"desktop","username":"h","token":"t"}"#).unwrap();
        assert_eq!(held(&lck), Some(false), "nobody holds it");
        let f = std::fs::OpenOptions::new().read(true).write(true).share_mode(0x1 | 0x2 | 0x4).open(&lck).unwrap();
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.Anonymous.Anonymous.Offset = 0x4000_0000;
        assert_ne!(unsafe { LockFileEx(f.as_raw_handle() as HANDLE, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &mut ov) }, 0);
        assert_eq!(held(&lck), Some(true), "held: the byte at 0x40000000 is locked");
        assert!(rm_pids(&lck).contains(&std::process::id()), "Restart Manager names the process that has it open");
        assert_eq!(holder_pid(&lck), None, "the hub's own pid is never the holder it reports");
        drop(f);
        assert_eq!(held(&lck), Some(false), "released with its handle");
    }
    #[cfg(target_os = "linux")]
    #[test] fn a_held_flock_is_seen_with_its_holder_and_a_free_one_is_stale() {
        use std::os::unix::io::AsRawFd;
        let d = crate::plat::tmp::dir("locks");
        let doc = d.join("a.kicad_pro"); let lck = lock_path(&doc.to_string_lossy()).unwrap();
        std::fs::write(&lck, r#"{"hostname":"desktop","username":"h","token":"t"}"#).unwrap();
        let s = inspect(&doc.to_string_lossy()).unwrap();
        assert_eq!((s.held, s.user.as_str(), s.host.as_str()), (Some(false), "h", "desktop"));
        // held by another open file description (as another process's would be)
        let f = std::fs::File::open(&lck).unwrap();
        assert_eq!(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
        let s = inspect(&doc.to_string_lossy()).unwrap();
        assert_eq!(s.held, Some(true)); assert_eq!(s.pid, Some(std::process::id()), "/proc/locks names the holder");
        assert!(!clear_stale(&doc.to_string_lossy(), "test"), "a held lock is never removed");
        drop(f);
        // another test forking a child meanwhile shares this open file description until the child's exec closes it (close-on-exec):
        // the flock is free once that brief window ends
        for _ in 0..40 { if held(&lck) == Some(false) { break } std::thread::sleep(std::time::Duration::from_millis(50)); }
        std::fs::write(&lck, r#"{"hostname":"some-other-computer","username":"h","token":"t"}"#).unwrap();
        assert!(!clear_stale(&doc.to_string_lossy(), "test") && lck.exists(), "free, but written on another computer: left");
        std::fs::write(&lck, json!({"hostname": me().1, "username": "h", "token": "t"}).to_string()).unwrap();
        assert!(clear_stale(&doc.to_string_lossy(), "test") && !lck.exists(), "free and this computer's: removed");
    }
}
