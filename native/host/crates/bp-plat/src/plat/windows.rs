//! Windows: the nearest meaning of each Unix call. No modes (a file is read-only or not), no inodes, no signals: a process group is a
//! named Job Object per leader (`Local\backplane-group-<pid>`), and every signal ends the group (TerminateJobObject).
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

pub mod fs {
    use std::{fs, io, path::Path, time::UNIX_EPOCH};
    pub const O_NOFOLLOW: i32 = 0;
    pub const O_NONBLOCK: i32 = 0;
    /// No user ids: an owner check always passes.
    pub fn uid() -> u32 { 0 }
    /// A program is a file (its extension decides, not a bit).
    pub fn runnable(m: &fs::Metadata) -> bool { m.is_file() }
    pub fn name_bytes(s: &std::ffi::OsStr) -> Vec<u8> { s.to_string_lossy().as_bytes().to_vec() }
    pub fn name_from(b: &[u8]) -> std::ffi::OsString { String::from_utf8_lossy(b).into_owned().into() }
    pub fn random(b: &mut [u8]) -> io::Result<()> {
        use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
        for c in b.chunks_mut(1 << 20) { if unsafe { BCryptGenRandom(std::ptr::null_mut(), c.as_mut_ptr(), c.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) } != 0 { return Err(io::Error::other("BCryptGenRandom failed")) } }
        Ok(())
    }
    /// The full path with links resolved, as Windows writes it for people: without the `\\?\` prefix std gives.
    /// The real path of an open file, from the handle itself (GetFinalPathNameByHandleW), written as `canonicalize` writes it.
    pub fn path_of(f: &fs::File) -> io::Result<std::path::PathBuf> {
        use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED, VOLUME_NAME_DOS};
        let mut b = vec![0u16; 32768];
        let n = unsafe { GetFinalPathNameByHandleW(f.as_raw_handle() as _, b.as_mut_ptr(), b.len() as u32, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS) };
        if n == 0 || n as usize >= b.len() { return Err(io::Error::last_os_error()) }
        let s = std::ffi::OsString::from_wide(&b[..n as usize]).to_string_lossy().into_owned();
        Ok(if let Some(r) = s.strip_prefix(r"\\?\UNC\") { format!(r"\\{r}").into() } else if let Some(r) = s.strip_prefix(r"\\?\") { r.into() } else { s.into() })
    }
    /// Number of directory entries (hard links) pointing to a path without following symlinks (`BY_HANDLE_FILE_INFORMATION.nNumberOfLinks`).
    pub fn file_nlink(p: &Path) -> io::Result<u64> {
        use std::os::windows::fs::OpenOptionsExt as W;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
        let mut o = fs::OpenOptions::new();
        W::access_mode(&mut o, 0);
        W::custom_flags(&mut o, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
        let f = o.open(p)?;
        Ok(u64::from(handle_info(&f)?.nNumberOfLinks))
    }
    /// Query the file already open, even if its name has since been reused.
    pub fn handle_info(f: &fs::File) -> io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info)
    }
    /// Open an existing entry without following a final link. Callers that
    /// replace contents must truncate only after this returns.
    pub fn open_no_link(p: &Path, options: &fs::OpenOptions) -> io::Result<fs::File> {
        use std::os::windows::{fs::OpenOptionsExt as W, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandleEx, FileAttributeTagInfo,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_OPEN_REPARSE_POINT};
        let first = W::custom_flags(&mut options.clone(), FILE_FLAG_OPEN_REPARSE_POINT).open(p)?;
        let mut tag: FILE_ATTRIBUTE_TAG_INFO = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandleEx(first.as_raw_handle() as _, FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(), std::mem::size_of_val(&tag) as u32) } == 0 {
            return Err(io::Error::last_os_error())
        }
        if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 { return Ok(first) }
        // Cloud and compressed data need the normal filesystem filter.
        // Never create a replacement if the entry vanishes during reopen.
        reopen_tagged(first, tag.ReparseTag, || options.clone().create(false).open(p))
    }

    fn reopen_tagged(first: fs::File, tag: u32, reopen: impl FnOnce() -> io::Result<fs::File>) -> io::Result<fs::File> {
        // IsReparseTagNameSurrogate: symbolic links and junctions.
        if tag & 0x2000_0000 != 0 { return Err(io::Error::from_raw_os_error(super::errno::ELOOP)) }
        let second = reopen()?;
        let id = |i: windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION|
            (i.dwVolumeSerialNumber, i.nFileIndexHigh, i.nFileIndexLow);
        let original = id(handle_info(&first)?);
        if (original.1, original.2) == (0, 0) || original != id(handle_info(&second)?) {
            return Err(io::Error::other("file changed while opening"))
        }
        Ok(second)
    }

    #[test]
    fn tagged_files_reopen_only_the_same_entry() {
        use std::io::Read;
        let d = crate::plat::tmp::dir("tagged");
        let p = d.join("file");
        fs::write(&p, b"whole file").unwrap();
        fs::write(d.join("other"), b"other").unwrap();
        let first = || fs::File::open(&p).unwrap();
        for tag in [0xa000_000c, 0xa000_0003] {
            assert!(reopen_tagged(first(), tag, || panic!("followed a link")).is_err());
        }
        for tag in [0x9000_001a, 0x9000_f01a, 0x8000_0017] {
            let mut s = String::new();
            reopen_tagged(first(), tag, || fs::File::open(&p)).unwrap().read_to_string(&mut s).unwrap();
            assert_eq!(s, "whole file");
            assert!(reopen_tagged(first(), tag, || fs::File::open(d.join("other"))).is_err());
        }
    }
    pub fn canonicalize<P: AsRef<Path>>(p: P) -> io::Result<std::path::PathBuf> {
        let c = fs::canonicalize(p)?; let s = c.to_string_lossy();
        Ok(if let Some(r) = s.strip_prefix(r"\\?\UNC\") { format!(r"\\{r}").into() } else if let Some(r) = s.strip_prefix(r"\\?\") { r.into() } else { c })
    }
    /// A name the hub made (a terminal's key, `x:t1:...`) as a file name: Windows refuses `<>:"|?*` in one (`:` names a stream), so each is `%XX`.
    pub fn file_name(name: &str) -> std::borrow::Cow<'_, str> {
        if !name.contains(['<', '>', ':', '"', '|', '?', '*']) { return name.into() }
        name.chars().map(|c| if "<>:\"|?*".contains(c) { format!("%{:02X}", c as u32) } else { c.to_string() }).collect::<String>().into()
    }
    /// What tells a file's change: its modification time and its size (Windows stamps a write with a clock that can tick once in 16 ms, so two quick writes share a time).
    pub fn change_stamp(p: &Path) -> u128 { fs::metadata(p).ok().map_or(0, |m| m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()) ^ ((m.len() as u128) << 96)) }
    /// Whether no part of an absolute path is a link or junction (Windows' real path can differ by a short 8.3 name or case, so each part is asked).
    pub fn no_link_on(p: &Path) -> io::Result<bool> {
        fs::metadata(p)?;
        Ok(p.ancestors().filter(|a| a.parent().is_some()).all(|a| fs::symlink_metadata(a).map_or(false, |m| !m.file_type().is_symlink() && !std::os::windows::fs::FileTypeExt::is_symlink_dir(&m.file_type()))))
    }
    /// Whether a path in text is absolute: C:\ or C:/, a share (\\host), or a slash (the current drive's root, and Git's shell's /c/...).
    pub fn is_abs(p: &str) -> bool { let b = p.as_bytes(); p.starts_with('/') || p.starts_with('\\') || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')) }
    /// The ways a folder's path may be written: as it is, with forward slashes (C:/x), and as Git's shell writes it (/c/x).
    pub fn path_forms(p: &str) -> Vec<String> {
        let f = p.replace('\\', "/"); let mut v = vec![p.to_string()]; if f != p { v.push(f.clone()) }
        let b = f.as_bytes(); if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() { v.push(format!("/{}{}", (b[0] as char).to_ascii_lowercase(), &f[2..])) }
        v
    }
    /// What separates a path's parts in text: either slash.
    pub const SEPS: &[char] = &['/', '\\'];
    /// A path as written into a script or a string literal: forward slashes (Windows takes them, and no `\t` in it turns into a tab).
    pub fn script_path(p: &Path) -> String { p.to_string_lossy().replace('\\', "/") }
    /// A file's mode bits as a test compares them: Windows keeps none, so the wanted ones stand.
    pub fn mode_bits(_actual: u32, want: u32) -> u32 { want }
    /// Rename over a file: as std's, but a moment of "access denied" (another rename onto it, a program opening it) is waited out, up to a second;
    /// on Unix the replace is one atomic step and never meets this.
    pub fn rename<P: AsRef<Path>, Q: AsRef<Path>>(from: P, to: Q) -> io::Result<()> {
        let mut n = 0;
        loop { match fs::rename(&from, &to) { Err(e) if n < 100 && matches!(e.raw_os_error(), Some(5) | Some(32)) => { n += 1; std::thread::sleep(std::time::Duration::from_millis(10)) } r => return r } }
    }
    /// Flush a folder: Windows opens one only with backup semantics, and flushes it with write access.
    pub fn sync_dir(d: &Path) -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt as W;
        let mut o = fs::OpenOptions::new(); o.write(true); W::custom_flags(&mut o, 0x0200_0000 /* FILE_FLAG_BACKUP_SEMANTICS */); o.open(d)?.sync_all()
    }
    /// A link to a folder or to a file (Windows makes them differently).
    pub fn symlink<P: AsRef<Path>, Q: AsRef<Path>>(original: P, link: Q) -> io::Result<()> {
        let dir = link.as_ref().parent().map_or_else(|| original.as_ref().to_path_buf(), |p| p.join(original.as_ref())).is_dir();
        if dir { std::os::windows::fs::symlink_dir(original, link) } else { std::os::windows::fs::symlink_file(original, link) }
    }
    fn secs(t: io::Result<std::time::SystemTime>) -> (i64, i64) { t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or((0, 0), |d| (d.as_secs() as i64, d.subsec_nanos() as i64)) }

    /// Modes: only the write bits mean anything (read-only or not).
    pub trait PermissionsExt { fn mode(&self) -> u32; fn set_mode(&mut self, mode: u32); fn from_mode(mode: u32) -> Self; }
    impl PermissionsExt for fs::Permissions {
        fn mode(&self) -> u32 { if self.readonly() { 0o500 } else { 0o700 } } // the owner's alone: a profile's folders are private, and anything may run
        fn set_mode(&mut self, mode: u32) { self.set_readonly(mode & 0o222 == 0) }
        fn from_mode(mode: u32) -> Self {
            // Permissions has no constructor on Windows: take a plain file's attributes (this program's) and set read-only from the mode
            let mut p = std::env::current_exe().and_then(fs::metadata).or_else(|_| fs::metadata(std::env::temp_dir())).map(|m| m.permissions()).expect("a file to read attributes from");
            p.set_readonly(mode & 0o222 == 0); p
        }
    }
    pub trait OpenOptionsExt { fn mode(&mut self, mode: u32) -> &mut Self; fn custom_flags(&mut self, flags: i32) -> &mut Self; }
    impl OpenOptionsExt for fs::OpenOptions { fn mode(&mut self, _: u32) -> &mut Self { self } fn custom_flags(&mut self, _: i32) -> &mut Self { self } }
    pub trait DirBuilderExt { fn mode(&mut self, mode: u32) -> &mut Self; }
    impl DirBuilderExt for fs::DirBuilder { fn mode(&mut self, _: u32) -> &mut Self { self } }
    pub trait FileTypeExt { fn is_socket(&self) -> bool; }
    impl FileTypeExt for fs::FileType { fn is_socket(&self) -> bool { false } }
    /// Change stamps from the times Windows keeps: ctime is the last write (Windows has no change time), dev and ino are 0.
    pub trait MetadataExt {
        fn mode(&self) -> u32; fn mtime(&self) -> i64; fn mtime_nsec(&self) -> i64; fn ctime(&self) -> i64; fn ctime_nsec(&self) -> i64;
        fn ino(&self) -> u64; fn dev(&self) -> u64; fn uid(&self) -> u32; fn nlink(&self) -> u64; fn size(&self) -> u64; fn blocks(&self) -> u64;
    }
    impl MetadataExt for fs::Metadata {
        fn mode(&self) -> u32 { (if self.is_dir() { 0o040000 } else { 0o100000 }) | self.permissions().mode() }
        fn mtime(&self) -> i64 { secs(self.modified()).0 }
        fn mtime_nsec(&self) -> i64 { secs(self.modified()).1 }
        fn ctime(&self) -> i64 { secs(self.modified()).0 }
        fn ctime_nsec(&self) -> i64 { secs(self.modified()).1 }
        fn ino(&self) -> u64 { 0 }
        fn dev(&self) -> u64 { 0 }
        fn uid(&self) -> u32 { 0 }
        fn nlink(&self) -> u64 { 1 }
        fn size(&self) -> u64 { self.len() }
        fn blocks(&self) -> u64 { self.len().div_ceil(512) }
    }
    /// Positioned reads and writes (they move the file's cursor on Windows; the hub keeps such a handle for these alone).
    pub trait FileExt { fn read_exact_at(&self, buf: &mut [u8], off: u64) -> io::Result<()>; fn write_all_at(&self, buf: &[u8], off: u64) -> io::Result<()>; }
    impl FileExt for fs::File {
        fn read_exact_at(&self, mut buf: &mut [u8], mut off: u64) -> io::Result<()> {
            use std::os::windows::fs::FileExt as W;
            while !buf.is_empty() { match self.seek_read(buf, off) { Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()), Ok(n) => { buf = &mut buf[n..]; off += n as u64 } Err(e) if e.kind() == io::ErrorKind::Interrupted => {} Err(e) => return Err(e) } }
            Ok(())
        }
        fn write_all_at(&self, mut buf: &[u8], mut off: u64) -> io::Result<()> {
            use std::os::windows::fs::FileExt as W;
            while !buf.is_empty() { match self.seek_write(buf, off) { Ok(0) => return Err(io::ErrorKind::WriteZero.into()), Ok(n) => { buf = &buf[n..]; off += n as u64 } Err(e) if e.kind() == io::ErrorKind::Interrupted => {} Err(e) => return Err(e) } }
            Ok(())
        }
    }
}

/// The Win32 error codes nearest each errno the hub names (raw_os_error on Windows is a Win32 code); negative ones have no Windows twin.
pub mod errno {
    pub const EACCES: i32 = 5; pub const EADDRINUSE: i32 = 10048; pub const EADDRNOTAVAIL: i32 = 10049; pub const EDQUOT: i32 = 1295;
    pub const EINVAL: i32 = 87; pub const EIO: i32 = 1117; pub const EISDIR: i32 = -21; pub const ELOOP: i32 = 1921; pub const EMFILE: i32 = 4; pub const ENFILE: i32 = -23;
    pub const ENOSPC: i32 = 112; pub const ENOTDIR: i32 = 267; pub const ENOTSUP: i32 = 50; pub const EPERM: i32 = -1; pub const EROFS: i32 = 19;
    /// "Text file busy": Windows' sharing violation (a program still open for writing).
    pub const ETXTBSY: i32 = 32;
}

pub mod proc {
    use super::{wide, CloseHandle, HANDLE};
    use windows_sys::Win32::System::{JobObjects::*, Threading::*};
    pub const HUP: i32 = 1; pub const KILL: i32 = 9; pub const TERM: i32 = 15;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200; const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    /// For every program the hub starts (proc.rs): a console program run with no console window.
    pub const NO_WINDOW: u32 = CREATE_NO_WINDOW;
    fn job_name(pid: u32) -> Vec<u16> { wide(&format!("Local\\backplane-group-{pid}")) }
    /// When each leader `adopt` took started (GetProcessTimes' creation time): Windows hands an ended process's pid to a new process within
    /// moments on a busy machine, so a pid kept for a later kill (`terminate`'s KILL after its grace, a cancelled work's) can name another
    /// program by then, a person's or another hub's. A kill by a pid recorded here ends only the process that started then.
    pub(super) static STARTED: std::sync::Mutex<Option<std::collections::HashMap<u32, u64>>> = std::sync::Mutex::new(None);
    /// When the process open as `h` started (100 ns since 1601).
    pub(super) unsafe fn started(h: HANDLE) -> Option<u64> {
        use windows_sys::Win32::Foundation::FILETIME;
        let z = || FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; let (mut c, mut e, mut k, mut u) = (z(), z(), z(), z());
        (GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0).then(|| (c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64)
    }
    /// Whether the process open as `h` is the one this hub knew by `pid`: true for a pid it never adopted (as before).
    unsafe fn same(pid: u32, h: HANDLE) -> bool {
        let Some(want) = STARTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&pid).copied()) else { return true };
        started(h) == Some(want)
    }
    /// Handles of groups that die with the hub (kill-on-close): the hub holds them until the group is killed, or it exits.
    static KEPT: std::sync::Mutex<Vec<(u32, usize)>> = std::sync::Mutex::new(Vec::new());

    /// Below-normal Windows process priority class for agent, shell, and browser children.
    pub const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    /// Its own process group and no console window. The Job Object that makes it a group is made by `adopt` after the spawn.
    pub fn own_group(c: &mut std::process::Command) { use std::os::windows::process::CommandExt; c.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW); }
    pub fn own_group_tokio(c: &mut tokio::process::Command) { c.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW); }
    pub fn agent_group(c: &mut tokio::process::Command) { c.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS); }
    /// No handle is handed to the child: a lock stays with the hub, which holds it for the job until the job ends.
    pub fn inherit(_c: &mut tokio::process::Command, _f: &std::fs::File) {}
    /// Put a just-started leader in its group's Job Object; with `die_with_hub` the job is killed when the hub exits (the PDEATHSIG of Linux).
    /// What the leader starts in the moment before this is not in the group.
    pub fn adopt(pid: u32, die_with_hub: bool) {
        if pid == 0 { return }
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), job_name(pid).as_ptr()); if job.is_null() { return }
            if die_with_hub {
                let mut l: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed(); l.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(job, JobObjectExtendedLimitInformation, &l as *const _ as *const _, std::mem::size_of_val(&l) as u32);
            }
            let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if !p.is_null() {
                if let Some(t) = started(p) { let mut g = STARTED.lock().unwrap_or_else(|e| e.into_inner()); let m = g.get_or_insert_with(Default::default);
                    // bounded: the leaders that have ended (their pid gone, or another process's now) are forgotten
                    if m.len() >= 4096 { m.retain(|q, at| { let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, *q); !h.is_null() && { let s = started(h) == Some(*at); CloseHandle(h); s } }); }
                    m.insert(pid, t); }
                AssignProcessToJobObject(job, p); CloseHandle(p);
            }
            if die_with_hub { KEPT.lock().unwrap_or_else(|e| e.into_inner()).push((pid, job as usize)) } else { CloseHandle(job); } // a closed handle leaves the job for as long as a process is in it
        }
    }
    /// The machine's physical memory in bytes.
    pub fn total_ram() -> Option<u64> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        unsafe { let mut m: MEMORYSTATUSEX = std::mem::zeroed(); m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32; (GlobalMemoryStatusEx(&mut m) != 0).then_some(m.ullTotalPhys) }
    }
    /// A memory limit on the Job Object `adopt` made for `pid` (JOB_OBJECT_LIMIT_JOB_MEMORY), keeping the limits it has (kill-on-close).
    pub fn cap_job_memory(pid: u32, bytes: u64) {
        if pid == 0 || bytes == 0 { return }
        unsafe {
            let j = OpenJobObjectW(0x0004 /* JOB_OBJECT_QUERY */ | 0x0002 /* JOB_OBJECT_SET_ATTRIBUTES */, 0, job_name(pid).as_ptr()); if j.is_null() { return }
            let mut l: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            let mut got = 0u32;
            QueryInformationJobObject(j, JobObjectExtendedLimitInformation, &mut l as *mut _ as *mut _, std::mem::size_of_val(&l) as u32, &mut got);
            l.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY; l.JobMemoryLimit = bytes as usize;
            SetInformationJobObject(j, JobObjectExtendedLimitInformation, &l as *const _ as *const _, std::mem::size_of_val(&l) as u32);
            CloseHandle(j);
        }
    }
    /// End the group a leader made (any signal ends it). True if anything was ended.
    pub fn kill_group(pid: u32, sig: i32) -> bool {
        if pid == 0 { return false }
        let ok = unsafe { let j = OpenJobObjectW(8 /* JOB_OBJECT_TERMINATE */, 0, job_name(pid).as_ptr()); if j.is_null() { false } else { let r = TerminateJobObject(j, 1) != 0; CloseHandle(j); r } };
        { let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner()); k.retain(|(p, h)| if *p == pid { unsafe { CloseHandle(*h as HANDLE); } false } else { true }); }
        ok || kill(pid, sig)
    }
    /// Unnamed Job Object scoped to a single bounded command (`output_in_group`): avoids polluting the global
    /// `STARTED` PID map or reusing `Local\backplane-group-<pid>` job names across frequent short-lived reads,
    /// and preserves any creation flags (`CREATE_NO_WINDOW`, priority class) already set on the command.
    #[allow(dead_code)] // bp-plot includes plat/windows.rs
    pub struct ScopedGroup(HANDLE);
    unsafe impl Send for ScopedGroup {}
    unsafe impl Sync for ScopedGroup {}
    #[allow(dead_code)]
    impl ScopedGroup {
        pub fn prepare(_c: &mut tokio::process::Command) {}
        pub fn attach(pid: u32) -> Self {
            if pid == 0 { return Self(std::ptr::null_mut()) }
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() { return Self(std::ptr::null_mut()) }
                let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
                if !p.is_null() {
                    let ok = AssignProcessToJobObject(job, p) != 0;
                    CloseHandle(p);
                    if ok { return Self(job) }
                }
                CloseHandle(job);
                Self(std::ptr::null_mut())
            }
        }
        pub fn disarm(&mut self) {
            if !self.0.is_null() {
                unsafe { CloseHandle(self.0); }
                self.0 = std::ptr::null_mut();
            }
        }
    }
    impl Drop for ScopedGroup {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    TerminateJobObject(self.0, 1);
                    CloseHandle(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }
    pub fn kill(pid: u32, _sig: i32) -> bool {
        if pid == 0 { return false }
        unsafe { let h = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid); if h.is_null() { return false }
            // the leader adopted under this pid has ended and another process has the pid now: not ours to end
            let r = same(pid, h) && TerminateProcess(h, 1) != 0; CloseHandle(h); r }
    }
    pub fn alive(pid: u32) -> bool {
        if pid == 0 { return false }
        unsafe { let h = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid); if h.is_null() { return false } let r = WaitForSingleObject(h, 0) == 0x102 && same(pid, h); CloseHandle(h); r } // WAIT_TIMEOUT: still running (and the one adopted under this pid)
    }
    /// Whether the group a leader made is still there: its leader (a Job Object has no cheap "anyone left" query here).
    pub fn group_alive(pid: u32) -> bool { alive(pid) }
    /// There, even if another user's (access denied).
    pub fn exists(pid: u32) -> bool {
        if pid == 0 { return false }
        if alive(pid) { return true }
        unsafe { let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid); if h.is_null() { return std::io::Error::last_os_error().raw_os_error() == Some(5) } CloseHandle(h); false }
    }
    pub fn signal(_: &std::process::ExitStatus) -> Option<i32> { None }
    /// No signal dispositions to inherit on Windows.
    pub fn default_signals(_: &mut std::process::Command) {}
    pub fn default_signals_tokio(_: &mut tokio::process::Command) {}
    /// Nothing here: below normal, a thread gets no processor beside busy programs at normal priority (measured: at least 4.7 s against 0.53 s).
    pub fn lower_thread_priority_now() {}
    #[allow(dead_code)]
    pub fn lower_priority(_: &mut std::process::Command) {}
    /// This process gets the processor only when nobody else wants it. (Not the background mode, PROCESS_MODE_BACKGROUND_BEGIN: that also keeps its memory tiny.)
    #[allow(dead_code)] // bp-plot includes plat/windows.rs
    pub fn lower_priority_now() { use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, IDLE_PRIORITY_CLASS}; unsafe { SetPriorityClass(GetCurrentProcess(), IDLE_PRIORITY_CLASS); } }
    #[allow(dead_code)]
    pub fn lower_priority_tokio(_: &mut tokio::process::Command) {}
    /// What a process has used so far: CPU seconds (kernel and user), bytes read and written, and seconds since it started (a KiCad
    /// start's timing log: a start held by real-time scanning shows a long age with little CPU and reading).
    pub fn usage(pid: u32) -> Option<(f64, u64, u64, f64)> {
        use windows_sys::Win32::{Foundation::FILETIME, System::{SystemInformation::GetSystemTimeAsFileTime, Threading::{GetProcessIoCounters, IO_COUNTERS}}};
        if pid == 0 { return None }
        let ft = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid); if h.is_null() { return None }
            let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; let (mut c, mut e, mut k, mut u) = (z, z, z, z);
            let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0;
            let mut io: IO_COUNTERS = std::mem::zeroed(); let io_ok = GetProcessIoCounters(h, &mut io) != 0;
            CloseHandle(h);
            if !ok { return None }
            let mut now = z; GetSystemTimeAsFileTime(&mut now);
            let cpu = (ft(k) + ft(u)) as f64 / 1e7; let age = ft(now).saturating_sub(ft(c)) as f64 / 1e7;
            Some((cpu, if io_ok { io.ReadTransferCount } else { 0 }, if io_ok { io.WriteTransferCount } else { 0 }, age))
        }
    }
    /// The program that lists every process, and its arguments; `image_names` reads its output.
    pub const PROCESS_LIST: (&str, &[&str]) = ("tasklist", &["/fo", "csv", "/nh"]);
    /// Each process's image name from PROCESS_LIST's output (lower case, without ".exe").
    pub fn image_names(out: &str) -> Vec<String> {
        out.lines().filter_map(|l| l.trim_start_matches('"').split('"').next().map(|n| n.to_ascii_lowercase()))
            .map(|n| n.strip_suffix(".exe").map(str::to_string).unwrap_or(n)).filter(|n| !n.is_empty()).collect()
    }
    /// When a process started (100 ns since 1601): with the pid it names one process.
    pub fn start_time(pid: u32) -> Option<u64> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid); if h.is_null() { return None }
            let z = windows_sys::Win32::Foundation::FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; let (mut c, mut e, mut k, mut u) = (z, z, z, z);
            let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0; let mut code = 0u32; let running = GetExitCodeProcess(h, &mut code) != 0 && code == 259; CloseHandle(h);
            (ok && running).then(|| (c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64)
        }
    }
}

/// Windows' Credential Manager: a generic credential per target, kept for this user on this machine (the vault's master key).
pub mod creds {
    use super::wide;
    use windows_sys::Win32::Security::Credentials::*;
    pub fn get(target: &str) -> Option<String> {
        let t = wide(target); let mut c: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            if CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut c) == 0 || c.is_null() { return None }
            let b = std::slice::from_raw_parts((*c).CredentialBlob, (*c).CredentialBlobSize as usize).to_vec(); CredFree(c as *const _);
            String::from_utf8(b).ok()
        }
    }
    pub fn put(target: &str, secret: &str) -> bool {
        let (mut t, mut user) = (wide(target), wide("backplane"));
        let mut blob = secret.as_bytes().to_vec();
        let mut c: CREDENTIALW = unsafe { std::mem::zeroed() };
        c.Type = CRED_TYPE_GENERIC; c.TargetName = t.as_mut_ptr(); c.UserName = user.as_mut_ptr(); c.Persist = CRED_PERSIST_LOCAL_MACHINE;
        c.CredentialBlobSize = blob.len() as u32; c.CredentialBlob = blob.as_mut_ptr();
        unsafe { CredWriteW(&c, 0) != 0 }
    }
    /// Whether this logon has no credential store at all: an ssh (network) logon gets ERROR_NO_SUCH_LOGON_SESSION (1312) from CredWriteW,
    /// where a person's desktop logon and a runner service have one (tests: the vault then keeps its key in a file).
    #[allow(dead_code)] pub fn no_logon_session() -> bool {
        let t = "backplane-vault/probe-logon-session";
        if put(t, "x") { delete(t); return false }
        std::io::Error::last_os_error().raw_os_error() == Some(1312)
    }
    /// Gone from the store (tests).
    pub fn delete(target: &str) -> bool { let t = wide(target); unsafe { CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) != 0 } }
}

/// The hub process itself.
pub mod hub {
    /// One hub per home: an exclusive lock, not waited for. False if another process holds it. Windows locks are mandatory, so a lock on
    /// the whole file (std's try_lock) kept every other process from reading it (the client reads `<pid> <port>` from hub.lock to find a
    /// running hub); the lock is on one byte far past the end instead, which excludes the same way and leaves the text readable.
    pub fn lock(f: &std::fs::File) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY};
        let mut o: windows_sys::Win32::System::IO::OVERLAPPED = unsafe { std::mem::zeroed() };
        o.Anonymous.Anonymous.OffsetHigh = 1 << 30; // byte 2^62
        unsafe { LockFileEx(f.as_raw_handle() as _, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &mut o) != 0 }
    }
    /// No descriptor limit to raise.
    pub fn raise_nofile() {}
    /// No signals to inherit (unix.rs: a blocked or ignored SIGCHLD, #1456).
    pub fn reset_inherited_signals() -> Option<String> { None }
    /// Windows waits on process handles, never on a signal: nothing to watch.
    pub fn watch_reaping(_every: std::time::Duration) {}
    /// This machine's host name via `GetComputerNameExW(ComputerNameDnsHostname)` (falling back to `COMPUTERNAME`): no child process (#1607).
    pub fn hostname() -> String {
        use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};
        let mut n: u32 = 256;
        let mut buf = vec![0u16; n as usize];
        let ok = unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &mut n) } != 0;
        if ok && n > 0 {
            return String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())]).trim().to_string()
        }
        if !ok && n > buf.len() as u32 {
            let mut buf = vec![0u16; n as usize];
            if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &mut n) } != 0 && n > 0 {
                return String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())]).trim().to_string()
            }
        }
        std::env::var("COMPUTERNAME").unwrap_or_default().trim().to_string()
    }
    /// Monotonic awake seconds since first call (`QueryUnbiasedInterruptTime` excludes standby/hibernation, unlike `Instant`/QPC).
    pub fn awake_s() -> u64 {
        #[link(name = "kernel32")] extern "system" { fn QueryUnbiasedInterruptTime(unbiased_time: *mut u64) -> i32; }
        static T0: std::sync::OnceLock<(Option<u64>, std::time::Instant)> = std::sync::OnceLock::new();
        let read = || { let mut t = 0u64; (unsafe { QueryUnbiasedInterruptTime(&mut t) } != 0).then_some(t / 10_000_000) };
        let (base, fallback) = *T0.get_or_init(|| (read(), std::time::Instant::now()));
        match (base, read()) { (Some(b), Some(now)) => now.saturating_sub(b), _ => fallback.elapsed().as_secs() }
    }
    /// Ctrl+C or Ctrl+Break, the console closing, logoff or shutdown end the hub, said in hub.log, exit 130 (as SIGINT).
    pub fn exit_on_signals(on_exit: fn()) {
        tokio::spawn(async move { if tokio::signal::ctrl_c().await.is_ok() { let _ = tokio::task::spawn_blocking(on_exit).await; eprintln!("backplane-hub: Ctrl+C received, exiting"); std::process::exit(130) } });
        use tokio::signal::windows as w;
        macro_rules! on { ($name:expr, $s:expr) => { if let Ok(mut s) = $s { tokio::spawn(async move { s.recv().await; let _ = tokio::task::spawn_blocking(on_exit).await; eprintln!("backplane-hub: {} received, exiting", $name); std::process::exit(130) }); } } }
        on!("Ctrl+Break", w::ctrl_break()); on!("close", w::ctrl_close()); on!("shutdown", w::ctrl_shutdown()); on!("logoff", w::ctrl_logoff());
    }
    /// The hub's scripts are POSIX shell: `sh`/`bash` mean Git for Windows' (on PATH, or beside git.exe), which Windows agents need anyway.
    pub fn program(p: &std::ffi::OsStr) -> std::ffi::OsString {
        let name = match p.to_str() { Some("sh") | Some("/bin/sh") => "sh.exe", Some("bash") | Some("/bin/bash") => "bash.exe", _ => return p.to_os_string() };
        // a miss is looked for again: Git installed from setup's button after the hub started is found without a restart (0.16.0: one
        // look kept for the hub's life left every `sh` as a bare `sh.exe`, and bp-sh answered "program not found")
        static SH: crate::plat::Found<std::path::PathBuf> = crate::plat::Found::new(); static BASH: crate::plat::Found<std::path::PathBuf> = crate::plat::Found::new();
        let found = if name == "sh.exe" { &SH } else { &BASH };
        found.get(|| shell_path(name)).map_or_else(|| name.into(), |f| f.into_os_string())
    }
    /// What to start for `p`, and the arguments that go before the caller's: a `#!` script (no Windows program by itself) runs through the
    /// interpreter its first line names, as a Unix kernel would; `sh`, `bash` and `/usr/bin/env sh` are Git for Windows' shell.
    pub fn launch(p: &std::ffi::OsStr) -> (std::ffi::OsString, Vec<std::ffi::OsString>) {
        let mapped = program(p); if mapped != p { return through_bp_sh(mapped, vec![]) }
        let path = std::path::Path::new(p);
        let script = if path.components().count() > 1 || path.is_absolute() { Some(path.to_path_buf()).filter(|f| shebang(f).is_some()) } else {
            // a bare name: the first PATH folder that has it as a program or as a script decides
            let pathv = std::env::var_os("PATH").unwrap_or_default();
            std::env::split_paths(&pathv).find_map(|d| { let exe = ["exe", "com", "cmd", "bat"].iter().any(|x| d.join(path).with_extension(x).is_file()); if exe { Some(None) } else { let f = d.join(path); shebang(&f).map(|_| Some(f)) } }).flatten()
        };
        let Some(f) = script else { return (p.to_os_string(), vec![]) };
        let line = shebang(&f).unwrap_or_default(); let mut t: Vec<&str> = line.split_whitespace().collect();
        if t.first().is_some_and(|x| x.ends_with("/env")) { t.remove(0); if t.first() == Some(&"-S") { t.remove(0); } }
        let Some(interp) = t.first().map(|x| x.rsplit('/').next().unwrap_or(x).to_string()) else { return (p.to_os_string(), vec![]) };
        let prog = match interp.as_str() { "sh" | "bash" | "dash" => program(std::ffi::OsStr::new(if interp == "bash" { "bash" } else { "sh" })), other => other.into() };
        let mut pre: Vec<std::ffi::OsString> = t[1..].iter().map(|x| x.into()).collect(); pre.push(f.into_os_string());
        if matches!(interp.as_str(), "sh" | "bash" | "dash") { through_bp_sh(prog, pre) } else { (prog, pre) }
    }
    /// Git's sh by way of `bp-sh` (beside this program, or one folder up for a test binary in target/*/deps), which passes its arguments
    /// unchanged; without it the shell is started directly.
    fn through_bp_sh(sh: std::ffi::OsString, pre: Vec<std::ffi::OsString>) -> (std::ffi::OsString, Vec<std::ffi::OsString>) {
        static BP_SH: crate::plat::Found<std::path::PathBuf> = crate::plat::Found::new();
        match BP_SH.get(|| crate::plat::helper("bp-sh")) { Some(t) => { let mut a = vec![sh]; a.extend(pre); (t.into_os_string(), a) } None => (sh, pre) }
    }
    /// The Path a new logon gets (the machine's, then the user's, `%VAR%`s expanded), read now: an installer's change after the hub started.
    fn registry_path() -> Vec<std::path::PathBuf> {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        fn read(root: HKEY, key: &str) -> Option<String> {
            let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>(); let (k, v) = (w(key), w("Path"));
            let mut n: u32 = 0;
            // RRF_RT_REG_SZ: a REG_EXPAND_SZ value comes expanded
            unsafe {
                if RegGetValueW(root, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut n) != 0 { return None }
                let mut b = vec![0u16; n as usize / 2 + 1];
                if RegGetValueW(root, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), b.as_mut_ptr().cast(), &mut n) != 0 { return None }
                Some(String::from_utf16_lossy(&b[..(n as usize / 2).min(b.len())]).trim_end_matches('\0').to_string())
            }
        }
        [(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"), (HKEY_CURRENT_USER, "Environment")].into_iter()
            .filter_map(|(r, k)| read(r, k)).flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).filter(|d| !d.as_os_str().is_empty()).collect()
    }
    /// A file's `#!` line, without the `#!`.
    fn shebang(f: &std::path::Path) -> Option<String> {
        if f.extension().is_some_and(|x| ["exe", "com", "cmd", "bat"].iter().any(|e| x.eq_ignore_ascii_case(e))) { return None }
        let mut b = [0u8; 256]; let n = std::io::Read::read(&mut std::fs::File::open(f).ok()?, &mut b).ok()?;
        let l = b[..n].strip_prefix(b"#!")?; let end = l.iter().position(|c| *c == b'\n').unwrap_or(l.len());
        Some(String::from_utf8_lossy(&l[..end]).trim_end_matches('\r').trim().to_string())
    }
    fn shell_path(name: &str) -> Option<std::path::PathBuf> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let own: Vec<std::path::PathBuf> = std::env::split_paths(&path).collect();
        // and the Path a new logon would get: Git installed while the hub runs is on the registry's, not the hub's. Its folders count only as
        // a Git's: <Git>\usr\bin\sh.exe started off the hub's PATH has no /usr/bin (no cygpath: "cannot resolve Windows folder", bp-win
        // Nov 17), while <Git>\bin\sh.exe sets the shell's PATH up
        let reg = registry_path();
        // git.exe in <Git>\cmd or <Git>\bin, or the registry's <Git>\usr\bin: its sh.exe is in <Git>\bin
        let from_git = own.iter().chain(&reg).filter(|d| d.join("git.exe").is_file()).filter_map(|d| d.parent().map(|g| g.join("bin")))
            .chain(reg.iter().filter(|d| d.ends_with("usr/bin")).filter_map(|d| d.parent()?.parent().map(|g| g.join("bin"))));
        let installed = ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"].iter().filter_map(|v| std::env::var_os(v)).flat_map(|r| { let r = std::path::PathBuf::from(r); [r.join("Git").join("bin"), r.join("Programs").join("Git").join("bin")] });
        // PATH first, but not System32's bash.exe (WSL's, another machine's shell)
        own.iter().filter(|d| !d.to_string_lossy().to_ascii_lowercase().contains("system32")).cloned().chain(from_git).chain(installed).map(|d| d.join(name)).find(|f| f.is_file())
    }
}

pub mod time {
    /// The fields of a broken-down time the hub reads (as libc's `tm`).
    pub struct Tm { pub tm_year: i32, pub tm_yday: i32, pub tm_mon: i32, pub tm_mday: i32, pub tm_hour: i32, pub tm_min: i32 }
    /// `at` broken down: UTC when no zone is known, else in the machine's zone (Windows reads no IANA zone names; the person's zone is the machine's).
    pub fn local_tm(zone: &str, at: u64) -> Tm {
        let t = at as i64 + if zone.is_empty() { 0 } else { local_offset(at) };
        let (days, secs) = (t.div_euclid(86400), t.rem_euclid(86400));
        // civil from days (H. Hinnant)
        let z = days + 719468; let era = z.div_euclid(146097); let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153; let d = doy - (153 * mp + 2) / 5 + 1; let m = if mp < 10 { mp + 3 } else { mp - 9 }; let y = yoe + era * 400 + i64::from(m <= 2);
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let before = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][(m - 1) as usize] + i64::from(leap && m > 2);
        Tm { tm_year: (y - 1900) as i32, tm_yday: (before + d - 1) as i32, tm_mon: (m - 1) as i32, tm_mday: d as i32, tm_hour: (secs / 3600) as i32, tm_min: (secs % 3600 / 60) as i32 }
    }
    /// The machine zone's offset from UTC at `now`, in seconds east (daylight saving included).
    pub fn local_offset(now: u64) -> i64 {
        use windows_sys::Win32::{Foundation::{FILETIME, SYSTEMTIME}, System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime}};
        let ft = (now + 11_644_473_600) * 10_000_000; let utc_ft = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
        unsafe {
            let (mut utc, mut local): (SYSTEMTIME, SYSTEMTIME) = (std::mem::zeroed(), std::mem::zeroed());
            if FileTimeToSystemTime(&utc_ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 { return 0 }
            let mut lf: FILETIME = std::mem::zeroed(); if SystemTimeToFileTime(&local, &mut lf) == 0 { return 0 }
            let l = (lf.dwHighDateTime as u64) << 32 | lf.dwLowDateTime as u64;
            (l as i64 - ft as i64) / 10_000_000
        }
    }
}

pub mod net {
    /// After an answer that refused a request whose body was not read: Windows resets a connection closed with unread input, and the
    /// client loses the answer, so the write side ends first and what the client still sends is read and dropped (2 s, 1 MB at most).
    pub async fn refused_close(s: &mut tokio::net::TcpStream) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let _ = s.shutdown().await; let mut b = vec![0u8; 16384]; let mut n = 0usize;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async { while n < (1 << 20) { match s.read(&mut b).await { Ok(0) | Err(_) => break, Ok(k) => n += k } } }).await;
    }
    /// The machine's IPv4 addresses that are not loopback, with an interface name (none here: Windows names adapters by
    /// GUID, so pairing's local network choice tells a VM's switch only by its address).
    pub fn v4_interfaces() -> Vec<(String, String)> { non_loopback_v4().into_iter().map(|ip| (String::new(), ip)).collect() }
    /// The machine's IPv4 addresses that are not loopback, of adapters that are up.
    pub fn non_loopback_v4() -> Vec<String> {
        interface_ips().into_iter().filter(|(_, ip)| ip.is_ipv4()).map(|(_, ip)| ip.to_string()).collect()
    }
    pub fn interface_ips() -> Vec<(String, std::net::IpAddr)> {
        use windows_sys::Win32::{NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp}, Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6}};
        let mut out = vec![]; let mut size: u32 = 16 << 10;
        for _ in 0..3 {
            let mut buf = vec![0u64; size as usize / 8 + 1]; let first = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
            let r = unsafe { GetAdaptersAddresses(AF_UNSPEC as u32, GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER, std::ptr::null(), first, &mut size) };
            if r == 111 { continue } // ERROR_BUFFER_OVERFLOW: size now says how much
            if r != 0 { return out }
            let mut a = first;
            while !a.is_null() { unsafe {
                if (*a).IfType != IF_TYPE_SOFTWARE_LOOPBACK && (*a).OperStatus == IfOperStatusUp {
                    let mut u = (*a).FirstUnicastAddress;
                    while !u.is_null() {
                        let sa = (*u).Address.lpSockaddr;
                        if !sa.is_null() {
                            let ip = match (*sa).sa_family {
                                AF_INET => Some(std::net::IpAddr::from((*(sa as *const SOCKADDR_IN)).sin_addr.S_un.S_addr.to_ne_bytes())),
                                AF_INET6 => Some(std::net::IpAddr::from((*(sa as *const SOCKADDR_IN6)).sin6_addr.u.Byte)),
                                _ => None,
                            };
                            if let Some(ip) = ip { out.push((String::new(), ip)); }
                        }
                        u = (*u).Next;
                    }
                }
                a = (*a).Next;
            } }
            return out
        }
        out
    }
}

/// Windows IPv4 loopback peer authentication via GetExtendedTcpTable and SCM/process identity checks.
pub mod browser_peer {
    use super::wide;
    use std::net::Ipv4Addr;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, INVALID_HANDLE_VALUE},
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
            MIB_TCP_STATE_ESTAB, TCP_TABLE_OWNER_PID_CONNECTIONS,
        },
        Networking::WinSock::AF_INET,
        Security::{CreateWellKnownSid, EqualSid, GetTokenInformation, TokenUser, WinLocalSystemSid, PSID, TOKEN_QUERY, TOKEN_USER},
        System::Threading::{OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    };

    #[repr(C)]
    struct ServiceStatusProcess {
        dw_service_type: u32,
        dw_current_state: u32,
        dw_controls_accepted: u32,
        dw_win32_exit_code: u32,
        dw_service_specific_exit_code: u32,
        dw_check_point: u32,
        dw_wait_hint: u32,
        dw_process_id: u32,
        dw_service_flags: u32,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenSCManagerW(machine_name: *const u16, database_name: *const u16, desired_access: u32) -> HANDLE;
        fn OpenServiceW(sc_manager: HANDLE, service_name: *const u16, desired_access: u32) -> HANDLE;
        fn QueryServiceStatusEx(
            service: HANDLE,
            info_level: i32,
            buffer: *mut u8,
            buf_size: u32,
            bytes_needed: *mut u32,
        ) -> i32;
        fn CloseServiceHandle(sc_object: HANDLE) -> i32;
    }

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(self.0); }
            }
        }
    }

    struct OwnedScHandle(HANDLE);
    impl Drop for OwnedScHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CloseServiceHandle(self.0); }
            }
        }
    }

    fn tailscale_service_pid() -> Option<u32> {
        const SC_MANAGER_CONNECT: u32 = 0x0001;
        const SERVICE_QUERY_STATUS: u32 = 0x0004;
        const SC_STATUS_PROCESS_INFO: i32 = 0;
        const SERVICE_RUNNING: u32 = 4;

        let scm = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
        if scm.is_null() {
            return None;
        }
        let _scm_guard = OwnedScHandle(scm);
        let name = wide("Tailscale");
        let svc = unsafe { OpenServiceW(scm, name.as_ptr(), SERVICE_QUERY_STATUS) };
        if svc.is_null() {
            return None;
        }
        let _svc_guard = OwnedScHandle(svc);
        let mut status: ServiceStatusProcess = unsafe { std::mem::zeroed() };
        let mut needed = 0u32;
        let ok = unsafe {
            QueryServiceStatusEx(
                svc,
                SC_STATUS_PROCESS_INFO,
                (&mut status as *mut ServiceStatusProcess).cast(),
                std::mem::size_of::<ServiceStatusProcess>() as u32,
                &mut needed,
            )
        };
        if ok == 0 || status.dw_current_state != SERVICE_RUNNING || status.dw_process_id == 0 {
            return None;
        }
        Some(status.dw_process_id)
    }

    fn owning_pid(local_port: u16, remote_port: u16) -> Option<u32> {
        let lo = u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets());
        let mut size = 16u32 * 1024;
        for _ in 0..4 {
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let rc = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    0,
                    AF_INET as u32,
                    TCP_TABLE_OWNER_PID_CONNECTIONS,
                    0,
                )
            };
            if rc == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            if rc != 0 {
                return None;
            }
            if (size as usize) < std::mem::size_of::<u32>() {
                return None;
            }
            let table = unsafe { &*(buf.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>()) };
            let count = table.dwNumEntries as usize;
            let needed = std::mem::size_of::<u32>() + count.saturating_mul(std::mem::size_of::<MIB_TCPROW_OWNER_PID>());
            if needed > buf.len() * 8 {
                return None;
            }
            let rows = unsafe { std::slice::from_raw_parts(table.table.as_ptr(), count) };
            for row in rows {
                if row.dwState == MIB_TCP_STATE_ESTAB as u32
                    && row.dwLocalAddr == lo
                    && row.dwRemoteAddr == lo
                    && u16::from_be(row.dwLocalPort as u16) == remote_port
                    && u16::from_be(row.dwRemotePort as u16) == local_port
                {
                    return Some(row.dwOwningPid);
                }
            }
            return None;
        }
        None
    }

    fn is_local_system_token(process: HANDLE) -> bool {
        let mut token: HANDLE = std::ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 || token.is_null() {
            return false;
        }
        let _token_guard = OwnedHandle(token);
        let mut len = 0u32;
        unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len); }
        if len == 0 || len > 4096 {
            return false;
        }
        let mut buf = vec![0u8; len as usize];
        if unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) } == 0 {
            return false;
        }
        let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
        let mut sys_sid = [0u8; 68];
        let mut sid_len = sys_sid.len() as u32;
        if unsafe { CreateWellKnownSid(WinLocalSystemSid, std::ptr::null_mut(), sys_sid.as_mut_ptr() as PSID, &mut sid_len) } == 0 {
            return false;
        }
        unsafe { EqualSid(user.User.Sid, sys_sid.as_ptr() as PSID) != 0 }
    }

    fn process_image_path(process: HANDLE) -> Option<String> {
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        if unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) } == 0 || len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }

    pub fn accepts(stream: &tokio::net::TcpStream) -> bool {
        let (Ok(local), Ok(remote)) = (stream.local_addr(), stream.peer_addr()) else {
            return false;
        };
        if local.ip() != Ipv4Addr::LOCALHOST || remote.ip() != Ipv4Addr::LOCALHOST {
            return false;
        }
        let Some(pid) = owning_pid(local.port(), remote.port()) else {
            return false;
        };
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        let verified = if tailscale_service_pid() == Some(pid) {
            true
        } else {
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if handle.is_null() {
                false
            } else {
                let _guard = OwnedHandle(handle);
                let Some(path) = process_image_path(handle) else {
                    return false;
                };
                if !crate::plat::is_tailscale_windows_exe_name(&path) {
                    return false;
                }
                let pf = std::env::var("ProgramFiles").ok();
                let pf86 = std::env::var("ProgramFiles(x86)").ok();
                // A Tailscale binary running under LocalSystem (custom install dir) or inside Program Files is trusted.
                crate::plat::is_trusted_tailscale_windows_path(&path, pf.as_deref(), pf86.as_deref())
                    || is_local_system_token(handle)
            }
        };
        // Re-check the established tuple after verification to guard against PID reuse.
        verified && owning_pid(local.port(), remote.port()) == Some(pid)
    }
}

/// The local socket KiCad's API listens on (nng `ipc://<path>`): nng on Windows makes it the named pipe `\\.\pipe\<path>`.
pub mod ipc {
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
    pub type Stream = NamedPipeClient;
    pub fn pipe_name(path: &str) -> String { format!(r"\\.\pipe\{path}") }
    pub async fn connect(path: &str) -> std::io::Result<Stream> {
        for _ in 0..50 {
            match ClientOptions::new().open(pipe_name(path)) { Err(e) if e.raw_os_error() == Some(231) => tokio::time::sleep(std::time::Duration::from_millis(20)).await, r => return r } // ERROR_PIPE_BUSY: every instance taken, wait for one
        }
        ClientOptions::new().open(pipe_name(path))
    }
    /// Whether a pipe of this name is there and the process serving it runs as this user (a pipe has no owner to look at from outside).
    pub fn served_by_me(path: &str) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::CloseHandle, Security::EqualSid, System::{Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW}, Threading::{GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}}};
        let name = pipe_name(path); let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // no such pipe: false at once; every instance taken: a moment for the next one
        if unsafe { WaitNamedPipeW(wide.as_ptr(), 200) } == 0 { return false }
        let Ok(pipe) = std::fs::OpenOptions::new().read(true).write(true).open(&name) else { return false };
        let mut pid = 0u32;
        if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle().cast(), &mut pid) } == 0 { return false }
        let server = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if server.is_null() { return false }
        let theirs = token_user(server); unsafe { CloseHandle(server); }
        let (Some(theirs), Some(mine)) = (theirs, token_user(unsafe { GetCurrentProcess() })) else { return false };
        unsafe { EqualSid(sid(&theirs), sid(&mine)) != 0 }
    }
    /// A process's TOKEN_USER, with the SID it points to in the same (aligned) buffer.
    fn token_user(process: windows_sys::Win32::Foundation::HANDLE) -> Option<Vec<u64>> {
        use windows_sys::Win32::{Foundation::CloseHandle, Security::{GetTokenInformation, TokenUser, TOKEN_QUERY}, System::Threading::OpenProcessToken};
        let mut token = std::ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 { return None }
        let mut buf = vec![0u64; 32]; let mut len = 0u32; // a TOKEN_USER and the longest SID (68 bytes) fit in 256
        let ok = unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), 256, &mut len) } != 0;
        unsafe { CloseHandle(token); }
        ok.then_some(buf)
    }
    fn sid(user: &[u64]) -> windows_sys::Win32::Security::PSID { unsafe { (*user.as_ptr().cast::<windows_sys::Win32::Security::TOKEN_USER>()).User.Sid } }
    /// A test's stand-in server: one pipe instance waiting at a time.
    pub struct Listener { name: String, next: std::sync::Mutex<Option<NamedPipeServer>> }
    pub type Served = NamedPipeServer;
    pub fn bind(path: &str) -> std::io::Result<Listener> {
        let name = pipe_name(path); let first = ServerOptions::new().first_pipe_instance(true).create(&name)?;
        Ok(Listener { name, next: std::sync::Mutex::new(Some(first)) })
    }
    pub async fn accept(l: &Listener) -> std::io::Result<Served> {
        let s = match l.next.lock().unwrap().take() { Some(s) => s, None => ServerOptions::new().create(&l.name)? };
        s.connect().await?;
        *l.next.lock().unwrap() = Some(ServerOptions::new().create(&l.name)?);
        Ok(s)
    }
}

#[cfg(test)]
mod lock_tests {
    /// hub.lock: one holder; another cannot take it, but anyone can read the `<pid> <port>` it says.
    #[test] fn a_held_lock_excludes_and_its_text_stays_readable() {
        let p = crate::plat::tmp::file("lock", "hub.lock");
        std::fs::write(&p, "123 3800 flock\n").unwrap();
        let open = || std::fs::OpenOptions::new().read(true).write(true).open(&p).unwrap();
        let (a, b) = (open(), open());
        assert!(super::hub::lock(&a)); assert!(!super::hub::lock(&b), "a second holder");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "123 3800 flock\n", "readable while held");
        drop(a); assert!(super::hub::lock(&b), "free once the holder closes it");
        drop(b);
    }
}

#[cfg(test)]
mod pipe_owner_tests {
    #[tokio::test] async fn a_pipe_of_this_user_is_trusted_and_a_missing_one_is_not() {
        let name = format!("backplane-test-owner-{}", std::process::id());
        assert!(!super::ipc::served_by_me(&name));
        let _l = super::ipc::bind(&name).unwrap();
        assert!(super::ipc::served_by_me(&name));
    }
}

#[cfg(test)]
mod stale_pid_tests {
    use std::process::{Command, Stdio};
    fn ping() -> std::process::Child { Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap() }
    /// A pid kept for a later kill (an agent's KILL after its grace) when the process the hub adopted under it has ended and Windows gave the pid
    /// to another program: the kill ends nothing. On a loaded runner a test's voice helper got such a pid and was ended mid-dictation (always-on
    /// started it again and the stand-in said its words twice).
    #[test] fn a_kill_by_the_pid_of_an_adopted_process_that_ended_spares_the_program_that_has_the_pid_now() {
        let mut other = ping(); let pid = other.id();
        // as if a leader adopted under this pid had started earlier, ended, and its group gone with it
        let now = unsafe { let h = windows_sys::Win32::System::Threading::OpenProcess(windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION, 0, pid); let t = super::proc::started(h).unwrap(); super::CloseHandle(h); t };
        super::proc::STARTED.lock().unwrap().get_or_insert_with(Default::default).insert(pid, now - 10_000_000);
        assert!(!super::proc::kill_group(pid, super::proc::KILL), "nothing of ours to end"); assert!(!super::proc::kill(pid, super::proc::KILL));
        assert!(!super::proc::alive(pid), "the adopted process is gone, whoever has its pid");
        assert!(other.try_wait().unwrap().is_none(), "the program that has the pid now still runs");
        let _ = other.kill(); let _ = other.wait();
    }
}

#[cfg(test)]
mod f23_tests {
    use std::time::{Duration, Instant};
    /// The probe the test below starts as a stand-in hub: an agent group made the hub's way (own group, then adopted into a job that
    /// dies with this process), whose leader starts a child of its own; it writes the leader's pid, then waits to be killed.
    #[test] #[ignore] fn f23_hub_probe() {
        let Ok(out) = std::env::var("BP_F23_PROBE") else { return };
        let mut c = std::process::Command::new("cmd"); c.args(["/c", "ping -n 120 127.0.0.1 > nul"]); super::proc::own_group(&mut c);
        let child = c.spawn().unwrap(); super::proc::adopt(child.id(), true);
        std::fs::write(&out, child.id().to_string()).unwrap();
        std::thread::sleep(Duration::from_secs(120));
    }
    fn children(pid: u32) -> Vec<u32> {
        let o = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("(Get-CimInstance Win32_Process | ? {{ $_.ParentProcessId -eq {pid} }}).ProcessId")]).output().unwrap();
        String::from_utf8_lossy(&o.stdout).split_whitespace().filter_map(|s| s.parse().ok()).collect()
    }
    /// F23: a hub killed hard (TerminateProcess, as taskkill /F) leaves no agent behind: its leader and the leader's own child end with it.
    #[test] fn a_hub_killed_hard_takes_its_agents_and_their_children_with_it() {
        let out = crate::plat::tmp::file("f23", "out");
        let mut hub = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "plat::windows::f23_tests::f23_hub_probe", "--ignored", "--nocapture"])
            .env("BP_F23_PROBE", out.path()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        let t0 = Instant::now(); while !out.exists() && t0.elapsed() < Duration::from_secs(20) { std::thread::sleep(Duration::from_millis(100)) }
        let leader: u32 = std::fs::read_to_string(&out).expect("the probe made its agent").trim().parse().unwrap();
        let t0 = Instant::now(); let mut kids = vec![]; while kids.is_empty() && t0.elapsed() < Duration::from_secs(10) { kids = children(leader); }
        assert!(super::proc::alive(leader) && !kids.is_empty(), "the agent and its child run");
        hub.kill().unwrap(); let _ = hub.wait(); // TerminateProcess: no clean shutdown, as a crash or taskkill /F
        let t0 = Instant::now(); while (super::proc::alive(leader) || kids.iter().any(|k| super::proc::alive(*k))) && t0.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(100)) }
        assert!(!super::proc::alive(leader), "the agent outlived its hub"); for k in &kids { assert!(!super::proc::alive(*k), "the agent's child {k} outlived the hub") }
    }
}
