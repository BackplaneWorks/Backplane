//! Unix: exactly what the hub always called.

pub mod fs {
    pub use std::os::unix::fs::{symlink, DirBuilderExt, FileExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    pub const O_NOFOLLOW: i32 = libc::O_NOFOLLOW;
    pub const O_NONBLOCK: i32 = libc::O_NONBLOCK;
    /// This process's user (an owner check on a private folder).
    pub fn uid() -> u32 { unsafe { libc::getuid() } }
    /// Whether a file is a program this user may run.
    pub fn runnable(m: &std::fs::Metadata) -> bool { m.is_file() && m.permissions().mode() & 0o111 != 0 }
    /// Raw bytes of a file name, and back.
    pub fn name_bytes(s: &std::ffi::OsStr) -> Vec<u8> { use std::os::unix::ffi::OsStrExt; s.as_bytes().to_vec() }
    pub fn name_from(b: &[u8]) -> std::ffi::OsString { use std::os::unix::ffi::OsStrExt; std::ffi::OsStr::from_bytes(b).to_os_string() }
    /// A file's mode bits as a test compares them: the real ones.
    pub fn mode_bits(actual: u32, _want: u32) -> u32 { actual }
    pub use std::fs::{canonicalize, rename};
    /// What tells a file's change: its modification time (ns since 1970), 0 when it has none.
    /// The modified time with the size folded in, as on Windows: the kernel stamps files from a coarse clock (a few ms), so two writes in a row can share
    /// a time, and only the size tells them apart (the skills index served a SKILL.md's old text on a fast sandbox).
    pub fn change_stamp(p: &std::path::Path) -> u128 { std::fs::metadata(p).ok().map_or(0, |m| m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()) ^ ((m.len() as u128) << 96)) }
    /// Whether no part of an absolute path is a link (it is its own real path).
    pub fn no_link_on(p: &std::path::Path) -> std::io::Result<bool> { Ok(canonicalize(p)? == p) }
    /// Whether a path in text is absolute: it starts at /.
    pub fn is_abs(p: &str) -> bool { p.starts_with('/') }
    /// The ways a folder's path may be written: as it is.
    pub fn path_forms(p: &str) -> Vec<String> { vec![p.to_string()] }
    /// What separates a path's parts in text.
    pub const SEPS: &[char] = &['/'];
    /// A name the hub made (a terminal's key) as a file name: itself.
    pub fn file_name(name: &str) -> std::borrow::Cow<'_, str> { name.into() }
    /// A path as written into a script or a string literal: as it is.
    pub fn script_path(p: &std::path::Path) -> String { p.to_string_lossy().into_owned() }
    /// Flush a folder (a rename in it is on disk).
    pub fn sync_dir(d: &std::path::Path) -> std::io::Result<()> { std::fs::File::open(d)?.sync_all() }
    /// Random bytes from the OS (no fallback).
    pub fn random(b: &mut [u8]) -> std::io::Result<()> { use std::io::Read; std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(b)) }
    /// The real path of an open file, from the handle itself (what was opened, whatever the path's links do after): Linux `/proc/self/fd`,
    /// macOS `F_GETPATH`.
    pub fn path_of(f: &std::fs::File) -> std::io::Result<std::path::PathBuf> {
        use std::os::fd::AsRawFd;
        #[cfg(target_os = "macos")] {
            let mut b = vec![0u8; libc::PATH_MAX as usize + 1];
            if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPATH, b.as_mut_ptr()) } == -1 { return Err(std::io::Error::last_os_error()) }
            let n = b.iter().position(|c| *c == 0).unwrap_or(b.len());
            return Ok(std::path::PathBuf::from(name_from(&b[..n])))
        }
        #[cfg(not(target_os = "macos"))] { std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())) }
    }
    /// Number of directory entries (hard links) pointing to a path without following symlinks.
    pub fn file_nlink(p: &std::path::Path) -> std::io::Result<u64> {
        Ok(std::fs::symlink_metadata(p)?.nlink())
    }
}

/// The OS error numbers the hub names.
pub mod errno {
    pub use libc::{EACCES, EADDRINUSE, EADDRNOTAVAIL, EDQUOT, EINVAL, EIO, EISDIR, ELOOP, EMFILE, ENFILE, ENOSPC, ENOTDIR, ENOTSUP, EPERM, EROFS, ETXTBSY};
}

pub mod proc {
    pub use libc::{SIGHUP as HUP, SIGKILL as KILL, SIGTERM as TERM};
    /// What a child starts with, whatever the hub has changed: every signal the hub ignores (SIGXFSZ, SIGPIPE, an inherited SIGCHLD or SIGHUP)
    /// back at its default, and an empty mask. A SIG_IGN survives exec (a handler does not), and an ignored SIGCHLD makes the child's own children
    /// auto-reap, so the child's wait() never sees them (KiCad's `which -a python3` under wxExecute, #1160; the hub's own missed exits, #1108).
    /// Async-signal-safe (sigaction, sigprocmask only): it runs between fork and exec.
    pub fn default_signals_now() {
        unsafe {
            let mut none: libc::sigset_t = std::mem::zeroed(); libc::sigemptyset(&mut none); libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            for sig in 1..32 {
                if sig == libc::SIGKILL || sig == libc::SIGSTOP { continue }
                let mut old: libc::sigaction = std::mem::zeroed();
                if libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN {
                    let mut dfl: libc::sigaction = std::mem::zeroed(); dfl.sa_sigaction = libc::SIG_DFL; libc::sigaction(sig, &dfl, std::ptr::null_mut());
                }
            }
        }
    }
    /// Whether a child needs the reset: the hub ignores SIGCHLD (inherited, and it changes how the child's own wait() behaves), or this thread blocks a
    /// signal. No other ignored signal counts: any
    /// `pre_exec` makes std fork the whole hub (800 MB, many threads) for every child instead of posix_spawn, and a hub started under nohup or a
    /// shell with SIGQUIT or SIGHUP ignored would pay that on every spawn (the full hub suite went from 71 s to over 200 s and timed out). std
    /// resets SIGPIPE itself on both of its spawn paths; the others (nohup's SIGHUP, SIGXFSZ) stay as the launcher left them.
    /// Also true when the spawning thread blocks a signal: std's posix_spawn path does not clear the mask (only its fork path does), so it would leak.
    fn ignores_inheritable() -> bool {
        unsafe {
            let mut m: libc::sigset_t = std::mem::zeroed(); libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut m);
            if (1..32).any(|s| libc::sigismember(&m, s) == 1) { return true }
        }
        unsafe { let mut old: libc::sigaction = std::mem::zeroed(); libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN }
    }
    /// `default_signals_now` in the child of `c`, when the hub ignores SIGCHLD; the reset then covers every ignored signal. Registered first (proc.rs), so a caller's
    /// own pre_exec (setsid, ...) runs after it.
    pub fn default_signals(c: &mut std::process::Command) { use std::os::unix::process::CommandExt; if ignores_inheritable() { unsafe { c.pre_exec(|| { default_signals_now(); Ok(()) }); } } }
    pub fn default_signals_tokio(c: &mut tokio::process::Command) { if ignores_inheritable() { unsafe { c.pre_exec(|| { default_signals_now(); Ok(()) }); } } }
    /// Lower CPU priority (nice +10) and, on Linux, I/O priority (best-effort lowest, level 7) of the current process.
    /// Used in `pre_exec` for agent, shell, and browser children so compiling, QEMU, and headless Chrome never starve
    /// `backplane-hub` or `backplane-gpui`. Never raises priority if the process is already nicer than +10.
    #[allow(dead_code)] // bp-plot includes plat/unix.rs
    pub fn lower_priority_now() {
        unsafe {
            let cur = libc::getpriority(libc::PRIO_PROCESS, 0);
            if cur < 10 {
                let _ = libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            }
            #[cfg(target_os = "linux")]
            {
                const IOPRIO_WHO_PROCESS: libc::c_int = 1;
                const IOPRIO_PRIO_BE_LOW: libc::c_int = (2 << 13) | 7;
                let _ = libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0 as libc::c_int, IOPRIO_PRIO_BE_LOW);
            }
        }
    }
    /// This thread, not the process, behind the hub's other threads, for work somebody waits for. On Linux nice 5, ahead of what agents run
    /// (10): at 19 it gets about 1/70 of a processor that a busy program shares with it, and nobody's wait ends.
    pub fn lower_thread_priority_now() {
        // on Linux "process 0" is the calling thread
        #[cfg(target_os = "linux")] unsafe { let _ = libc::setpriority(libc::PRIO_PROCESS, 0, 5); }
        #[cfg(target_os = "macos")] unsafe { let _ = libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0); }
    }
    #[allow(dead_code)]
    pub fn lower_priority(c: &mut std::process::Command) { use std::os::unix::process::CommandExt; unsafe { c.pre_exec(|| { lower_priority_now(); Ok(()) }); } }
    #[allow(dead_code)]
    pub fn lower_priority_tokio(c: &mut tokio::process::Command) { unsafe { c.pre_exec(|| { lower_priority_now(); Ok(()) }); } }
    /// A child in its own session and process group (setsid), so the group can be signalled as one and a signal to ours does not reach it.
    pub fn own_group(c: &mut std::process::Command) { use std::os::unix::process::CommandExt; unsafe { c.pre_exec(|| { libc::setsid(); Ok(()) }); } }
    pub fn own_group_tokio(c: &mut tokio::process::Command) { unsafe { c.pre_exec(|| { libc::setsid(); Ok(()) }); } }
    /// An agent: its own group, and on Linux the kernel kills it when the hub dies (PDEATHSIG).
    pub fn agent_group(c: &mut tokio::process::Command) { unsafe { c.pre_exec(|| { libc::setsid(); #[cfg(target_os = "linux")] libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL); Ok(()) }); } }
    /// The child keeps `f` open (its descriptor survives exec), so a lock on it lives as long as the child.
    pub fn inherit(c: &mut tokio::process::Command, f: &std::fs::File) { use std::os::fd::AsRawFd; let fd = f.as_raw_fd(); unsafe { c.pre_exec(move || { libc::fcntl(fd, libc::F_SETFD, 0); Ok(()) }); } }
    /// After the spawn of a child given `own_group` / `agent_group`: nothing to do on Unix (the group is the leader's pid).
    pub fn adopt(_pid: u32, _die_with_hub: bool) {}
    /// Process-group scope for a single bounded command (`output_in_group`): uses `process_group(0)` so spawns keep `posix_spawn`.
    #[allow(dead_code)] // bp-plot includes plat/unix.rs
    pub struct ScopedGroup(u32);
    #[allow(dead_code)]
    impl ScopedGroup {
        pub fn prepare(c: &mut tokio::process::Command) { c.process_group(0); }
        pub fn attach(pid: u32) -> Self { Self(pid) }
        pub fn disarm(&mut self) { self.0 = 0; }
    }
    impl Drop for ScopedGroup {
        fn drop(&mut self) {
            if self.0 > 0 { kill_group(self.0, KILL); self.0 = 0; }
        }
    }
    /// Signal the process group a leader made (`kill(-pid, sig)`). True if it was sent.
    /// Never 0 or 1 (`kill(0)`/`kill(-1)`: our own group, every process we may signal), never past i32 (it would wrap), never the hub's own pid or group (under the guard the hub
    /// leads its group: a stale pid equal to ours would end the hub with the signal, a SIGKILL the guard can only call "killed by signal 9").
    pub fn kill_group(pid: u32, sig: i32) -> bool { if !signalable(pid) { return false } unsafe { libc::kill(-(pid as i32), sig) == 0 } }
    /// Signal one process. True if it was sent. The same refusals as `kill_group`.
    pub fn kill(pid: u32, sig: i32) -> bool { if !signalable(pid) { return false } unsafe { libc::kill(pid as i32, sig) == 0 } }
    pub fn signalable(pid: u32) -> bool {
        let me = std::process::id();
        let ok = pid > 1 && pid <= i32::MAX as u32 && pid != me && pid as i32 != unsafe { libc::getpgrp() };
        if !ok && pid > 1 { eprintln!("backplane-hub: refused to signal pid {pid}: it is this hub or its process group"); }
        ok
    }
    /// Whether a process is there (kill 0).
    pub fn alive(pid: u32) -> bool { pid > 0 && unsafe { libc::kill(pid as i32, 0) } == 0 }
    /// State of a direct child PID polled with `WNOWAIT` (leaving the zombie in place so `pid` / its pgid cannot be recycled).
    #[allow(dead_code)] // bp-plot includes plat/unix.rs
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ChildWait {
        Running,
        Exited,
        NotChild,
    }

    /// Non-reaping status poll of child `pid`. `ECHILD` returns `NotChild` (distinct from `Exited`, so callers never signal an unowned PID).
    #[allow(dead_code)] // bp-plot includes plat/unix.rs
    pub fn poll_child_nowait(pid: u32) -> ChildWait {
        if pid == 0 || pid > i32::MAX as u32 { return ChildWait::NotChild }
        unsafe {
            let mut si: libc::siginfo_t = std::mem::zeroed();
            if libc::waitid(libc::P_PID, pid as libc::id_t, &mut si, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) != 0 {
                return match std::io::Error::last_os_error().raw_os_error() {
                    Some(libc::ECHILD) => ChildWait::NotChild,
                    _ => ChildWait::Running,
                };
            }
            if si.si_pid() == pid as libc::pid_t { ChildWait::Exited } else { ChildWait::Running }
        }
    }
    /// Whether anything is left in the process group a leader made (kill(-pid, 0)), or the leader itself.
    pub fn group_alive(pid: u32) -> bool { pid > 0 && (unsafe { libc::kill(-(pid as i32), 0) } == 0 || alive(pid)) }
    /// Whether a process is there, including another user's (kill 0 answering EPERM).
    pub fn exists(pid: u32) -> bool { pid > 0 && (unsafe { libc::kill(pid as i32, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)) }
    /// The signal that ended a child, if one did.
    pub fn signal(s: &std::process::ExitStatus) -> Option<i32> { use std::os::unix::process::ExitStatusExt; s.signal() }
    /// The program that lists every process of every user, and its arguments; `image_names` reads its output.
    pub const PROCESS_LIST: (&str, &[&str]) = ("ps", &["-A", "-o", "comm="]);
    /// Each process's program name from PROCESS_LIST's output (lower case, no folder).
    pub fn image_names(out: &str) -> Vec<String> {
        out.lines().map(|l| l.trim().rsplit('/').next().unwrap_or("").to_ascii_lowercase()).filter(|n| !n.is_empty()).collect()
    }
    /// Total physical RAM in bytes (Linux: `/proc/meminfo`; macOS/other Unix: `sysconf(_SC_PHYS_PAGES) * _SC_PAGESIZE`).
    #[allow(dead_code)] // bp-plot includes plat/unix.rs
    pub fn total_ram() -> Option<u64> {
        #[cfg(target_os = "linux")]
        if let Some(b) = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("MemTotal:")).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok()))
            .map(|k| k << 10)
        {
            return Some(b);
        }
        let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if pages > 0 && page_size > 0 {
            (pages as u64).checked_mul(page_size as u64)
        } else {
            None
        }
    }
}

/// The OS credential store Windows has; Unix has none here (its keyrings are reached through their own tools, settings/vault.rs).
pub mod creds {
    pub fn get(_target: &str) -> Option<String> { None }
    pub fn put(_target: &str, _secret: &str) -> bool { false }
}

/// The hub process itself.
pub mod hub {
    /// One hub per home: an exclusive flock, not waited for. False if another process holds it.
    pub fn lock(f: &std::fs::File) -> bool { use std::os::fd::AsRawFd; unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 } }
    /// True when the signal is currently ignored (inherited SIG_IGN from nohup or a background job).
    pub fn signal_ignored(sig: i32) -> bool {
        unsafe { let mut old: libc::sigaction = std::mem::zeroed(); libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN }
    }
    /// Every agent, terminal and socket is a few descriptors; macOS starts a process with a soft limit of 256. Raise it to the hard limit (macOS refuses more than 10240).
    pub fn raise_nofile() {
        unsafe {
            let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) != 0 { return }
            let want = if cfg!(target_os = "macos") { l.rlim_max.min(10240) } else { l.rlim_max };
            if l.rlim_cur < want { l.rlim_cur = want; libc::setrlimit(libc::RLIMIT_NOFILE, &l); }
        }
    }
    /// What the hub was started with that keeps it from seeing its children's exits, put right before any thread is made (threads take the
    /// mask of the thread that makes them): every signal unblocked, and an ignored SIGCHLD back at its default. Other ignored signals stay
    /// (nohup's SIGHUP is the launcher's choice, `exit_on_signals`). Some(what was found) when anything was changed, for hub.log.
    /// macOS (#1456): the desktop app starts the guard from a GCD worker thread, which blocks every catchable signal but the synchronous ones;
    /// std's posix_spawn passes that mask on, the guard passed it to the hub, and with SIGCHLD blocked tokio never learnt that a child had
    /// ended: zombies piled up, and a `wait()` or `output()` whose child closed its pipes before it exited waited forever (a turn's snapshot).
    pub fn reset_inherited_signals() -> Option<String> {
        let mut found = vec![];
        unsafe {
            let mut m: libc::sigset_t = std::mem::zeroed(); libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut m);
            let blocked: Vec<String> = (1..32).filter(|s| libc::sigismember(&m, *s) == 1).map(|s| s.to_string()).collect();
            if !blocked.is_empty() {
                found.push(format!("signals {} blocked{}", blocked.join(","), if libc::sigismember(&m, libc::SIGCHLD) == 1 { " (SIGCHLD among them)" } else { "" }));
                let mut none: libc::sigset_t = std::mem::zeroed(); libc::sigemptyset(&mut none); libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            }
            if signal_ignored(libc::SIGCHLD) {
                found.push("SIGCHLD ignored".into());
                let mut dfl: libc::sigaction = std::mem::zeroed(); dfl.sa_sigaction = libc::SIG_DFL; libc::sigaction(libc::SIGCHLD, &dfl, std::ptr::null_mut());
            }
        }
        (!found.is_empty()).then(|| found.join(", "))
    }
    /// One child of this process that has exited and is not reaped yet, left as it is (waitid WNOWAIT), or None.
    pub fn exited_child() -> Option<u32> {
        unsafe {
            let mut si: libc::siginfo_t = std::mem::zeroed();
            if libc::waitid(libc::P_ALL, 0, &mut si, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) != 0 { return None }
            let pid = si.si_pid(); (pid > 0).then_some(pid as u32)
        }
    }
    /// The hub's reaping does not hang on a SIGCHLD that never came (#1456). tokio reaps a child (and wakes its `wait()`) only when SIGCHLD
    /// arrives, so a thread of its own takes SIGCHLD whatever mask the others have, and every `every` it looks for a child that exited and was
    /// not reaped since the last look: then it says so in hub.log (once per child) and sends the hub a SIGCHLD, which makes tokio look again.
    /// A child std started and dropped unwaited stays a zombie; it is said once, and the extra SIGCHLD costs nothing.
    pub fn watch_reaping(every: std::time::Duration) {
        let _ = std::thread::Builder::new().name("reap-watch".into()).spawn(move || {
            unsafe { let mut s: libc::sigset_t = std::mem::zeroed(); libc::sigemptyset(&mut s); libc::sigaddset(&mut s, libc::SIGCHLD); libc::pthread_sigmask(libc::SIG_UNBLOCK, &s, std::ptr::null_mut()); }
            let (mut last, mut said) = (None::<u32>, std::collections::HashSet::<u32>::new());
            loop {
                std::thread::sleep(every);
                let now = exited_child();
                if let Some(pid) = now.filter(|p| last == Some(*p)) {
                    if said.insert(pid) {
                        eprintln!("proc: child {pid} exited more than {} s ago and is not reaped (its SIGCHLD was missed{}): waking the reaper", every.as_secs(),
                            if signal_ignored(libc::SIGCHLD) { "; SIGCHLD is ignored" } else { "" });
                    }
                    unsafe { libc::kill(libc::getpid(), libc::SIGCHLD); }
                }
                last = now;
            }
        });
    }
    /// A signal that ends the hub says so in hub.log and exits nonzero (128 + the signal); SIGKILL cannot be caught.
    /// SIGHUP and SIGINT stay as the parent left them when it ignored them (nohup, a background `&`): registering would override that.
    pub fn exit_on_signals(on_exit: fn()) {
        for (kind, name, n) in [(tokio::signal::unix::SignalKind::terminate(), "SIGTERM", 15), (tokio::signal::unix::SignalKind::interrupt(), "SIGINT", 2), (tokio::signal::unix::SignalKind::hangup(), "SIGHUP", 1)] {
            if n != 15 && signal_ignored(n) { continue }
            if let Ok(mut sig) = tokio::signal::unix::signal(kind) { tokio::spawn(async move { sig.recv().await; let _ = tokio::task::spawn_blocking(on_exit).await; eprintln!("backplane-hub: {name} received, exiting"); std::process::exit(128 + n) }); }
        }
    }
    /// A shell or other program by its Unix name: itself.
    pub fn program(p: &std::ffi::OsStr) -> std::ffi::OsString { p.to_os_string() }
    /// What to start for `p` and the arguments before the caller's: the program itself (the kernel reads `#!`).
    pub fn launch(p: &std::ffi::OsStr) -> (std::ffi::OsString, Vec<std::ffi::OsString>) { (p.to_os_string(), vec![]) }
    /// This machine's host name via `gethostname(2)`: no child process, no PATH lookup, no SIGCHLD wait (#1607).
    pub fn hostname() -> String {
        let mut buf = [0u8; 256];
        if unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) } != 0 { return String::new() }
        let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..n]).trim().to_string()
    }
    /// Monotonic awake seconds since first call (pauses while macOS/Linux sleeps, matching tokio timers).
    pub fn awake_s() -> u64 {
        static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        T0.get_or_init(std::time::Instant::now).elapsed().as_secs()
    }
}

pub mod time {
    extern "C" { fn tzset(); }
    /// `at` in the person's zone, broken down (UTC when no zone is known).
    pub fn local_tm(zone: &str, at: u64) -> libc::tm {
        let t = at as libc::time_t; let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        static TZ: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = TZ.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            if zone.is_empty() { libc::gmtime_r(&t, &mut tm); }
            else { let old = std::env::var_os("TZ"); std::env::set_var("TZ", zone); tzset(); libc::localtime_r(&t, &mut tm); match old { Some(o) => std::env::set_var("TZ", o), None => std::env::remove_var("TZ") } tzset(); }
        }
        tm
    }
    /// The machine zone's offset from UTC at `now`, in seconds east.
    pub fn local_offset(now: u64) -> i64 {
        let t = now as libc::time_t; let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&t, &mut tm); tm.tm_gmtoff as i64 }
    }
}

pub mod net {
    /// After an answer that refused a request whose body was not read: the connection just closes (as it always has here).
    pub async fn refused_close(_s: &mut tokio::net::TcpStream) {}
    /// The machine's IPv4 addresses that are not loopback, each with its interface's name (pairing's local network choice
    /// leaves out a container's or a VM's bridge by name).
    pub fn v4_interfaces() -> Vec<(String, String)> {
        interface_ips().into_iter().filter(|(_, ip)| ip.is_ipv4()).map(|(name, ip)| (name, ip.to_string())).collect()
    }
    pub fn interface_ips() -> Vec<(String, std::net::IpAddr)> {
        let mut out = vec![];
        unsafe {
            let mut ifa: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut ifa) != 0 { return out }
            let mut p = ifa;
            while !p.is_null() {
                let a = &*p;
                if !a.ifa_addr.is_null() && a.ifa_flags & (libc::IFF_LOOPBACK as u32) == 0 && a.ifa_flags & (libc::IFF_UP as u32) != 0 {
                    let ip = match (*a.ifa_addr).sa_family as i32 {
                        libc::AF_INET => Some(std::net::IpAddr::from((*(a.ifa_addr as *const libc::sockaddr_in)).sin_addr.s_addr.to_ne_bytes())),
                        libc::AF_INET6 => Some(std::net::IpAddr::from((*(a.ifa_addr as *const libc::sockaddr_in6)).sin6_addr.s6_addr)),
                        _ => None,
                    };
                    if let Some(ip) = ip {
                        let name = if a.ifa_name.is_null() { String::new() } else { std::ffi::CStr::from_ptr(a.ifa_name).to_string_lossy().into_owned() };
                        out.push((name, ip));
                    }
                }
                p = a.ifa_next;
            }
            libc::freeifaddrs(ifa);
        }
        out
    }
    /// The machine's IPv4 addresses that are not loopback.
    pub fn non_loopback_v4() -> Vec<String> {
        let mut out = vec![];
        unsafe {
            let mut ifa: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut ifa) != 0 { return out }
            let mut p = ifa;
            while !p.is_null() {
                let a = &*p;
                if !a.ifa_addr.is_null() && (*a.ifa_addr).sa_family as i32 == libc::AF_INET && a.ifa_flags & (libc::IFF_LOOPBACK as u32) == 0 {
                    let sin = &*(a.ifa_addr as *const libc::sockaddr_in);
                    out.push(std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)).to_string());
                }
                p = a.ifa_next;
            }
            libc::freeifaddrs(ifa);
        }
        out
    }
}

/// The local socket KiCad's API listens on (nng `ipc://<path>`): a Unix socket at the path.
pub mod ipc {
    pub type Stream = tokio::net::UnixStream;
    pub async fn connect(path: &str) -> std::io::Result<Stream> { Stream::connect(path).await }
    /// A test's stand-in server.
    pub type Listener = tokio::net::UnixListener;
    pub type Served = tokio::net::UnixStream;
    pub fn bind(path: &str) -> std::io::Result<Listener> { Listener::bind(path) }
    pub async fn accept(l: &Listener) -> std::io::Result<Served> { l.accept().await.map(|(s, _)| s) }
}
