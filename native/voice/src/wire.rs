//! What `serve` listens on and `--server` names: a Unix socket (0600), or on Windows a named pipe that is only this user's.
//! Both ends read and write it like a stream.

#[cfg(unix)]
pub use sock::*;
#[cfg(windows)]
pub use pipe::*;

#[cfg(unix)]
mod sock {
    use std::io;
    use std::os::unix::net::UnixListener;
    pub type Stream = std::os::unix::net::UnixStream;

    pub fn connect(at: &str) -> io::Result<Stream> {
        Stream::connect(at)
    }
    pub struct Listener(UnixListener);
    impl Listener {
        pub fn bind(at: &str) -> io::Result<Listener> {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::remove_file(at);
            let l = UnixListener::bind(at)?;
            let _ = std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o600));
            Ok(Listener(l))
        }
        pub fn accept(&mut self) -> io::Result<Stream> {
            self.0.accept().map(|(s, _)| s)
        }
    }
    /// The server is going: nothing is left at AT.
    pub fn gone(at: &str) {
        let _ = std::fs::remove_file(at);
    }
    /// Before the server closes S: what was written still reaches the client.
    pub fn last(_: &Stream) {}
}

#[cfg(windows)]
mod pipe {
    use std::ffi::c_void;
    use std::io::{self, ErrorKind, Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::sync::Mutex;
    use std::time::Duration;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::*;
    use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows::Win32::Security::{EqualSid, GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::Storage::FileSystem::*;
    use windows::Win32::System::Pipes::*;
    use windows::Win32::System::Threading::*;
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    fn code(e: &windows::core::Error) -> WIN32_ERROR {
        WIN32_ERROR((e.code().0 & 0xffff) as u32)
    }
    fn err(e: windows::core::Error) -> io::Error {
        io::Error::from_raw_os_error(code(&e).0 as i32)
    }

    /// One end of the pipe. Every read and write can be given up after a while, which only an overlapped handle allows.
    pub struct Stream {
        h: OwnedHandle,
        wait: Mutex<Option<Duration>>,
    }

    impl Stream {
        fn new(h: OwnedHandle) -> Stream {
            Stream { h, wait: Mutex::new(None) }
        }
        fn raw(&self) -> HANDLE {
            HANDLE(self.h.as_raw_handle())
        }
        pub fn try_clone(&self) -> io::Result<Stream> {
            Ok(Stream { h: self.h.try_clone()?, wait: Mutex::new(*self.wait.lock().unwrap()) })
        }
        /// None: a read or write waits for as long as it takes.
        pub fn set_read_timeout(&self, d: Option<Duration>) -> io::Result<()> {
            *self.wait.lock().unwrap() = d;
            Ok(())
        }
        fn run(&self, start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>) -> io::Result<usize> {
            run(self.raw(), *self.wait.lock().unwrap(), start)
        }
    }

    /// Starts an overlapped call and waits for its end. The call is over when this returns, also when it was given up: it writes to memory of ours.
    fn run(h: HANDLE, wait: Option<Duration>, start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>) -> io::Result<usize> {
        unsafe {
            let ev = CreateEventW(None, true, false, None).map_err(err)?;
            let _ev = OwnedHandle::from_raw_handle(ev.0);
            let mut o = OVERLAPPED { hEvent: ev, ..Default::default() };
            if let Err(e) = start(h, &mut o) {
                if code(&e) != ERROR_IO_PENDING {
                    return Err(err(e));
                }
            }
            let late = WaitForSingleObject(ev, wait.map_or(INFINITE, |d| d.as_millis() as u32)) != WAIT_OBJECT_0;
            if late {
                let _ = CancelIoEx(h, Some(&o));
            }
            let mut n = 0u32;
            match GetOverlappedResult(h, &o, &mut n, true) {
                Ok(()) => Ok(n as usize),
                Err(_) if late => Err(ErrorKind::TimedOut.into()),
                Err(e) => Err(err(e)),
            }
        }
    }

    impl AsRawHandle for Stream {
        fn as_raw_handle(&self) -> *mut c_void {
            self.h.as_raw_handle()
        }
    }
    impl Read for Stream {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            match self.run(|h, o| unsafe { ReadFile(h, Some(b), None, Some(o)) }) {
                // the other end is gone: the end, as on a socket
                Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE.0 as i32) => Ok(0),
                r => r,
            }
        }
    }
    impl Write for Stream {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.run(|h, o| unsafe { WriteFile(h, Some(b), None, Some(o)) })
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The user a process runs as: a TOKEN_USER with the SID it points to, in one aligned buffer.
    struct User(Vec<u64>);
    impl User {
        fn of(process: HANDLE) -> io::Result<User> {
            unsafe {
                let mut t = HANDLE::default();
                OpenProcessToken(process, TOKEN_QUERY, &mut t).map_err(err)?;
                let _t = OwnedHandle::from_raw_handle(t.0);
                let (mut b, mut n) = (vec![0u64; 32], 0u32); // a TOKEN_USER and the longest SID (68 bytes) fit in 256
                GetTokenInformation(t, TokenUser, Some(b.as_mut_ptr() as *mut c_void), 256, &mut n).map_err(err)?;
                Ok(User(b))
            }
        }
        fn me() -> io::Result<User> {
            User::of(unsafe { GetCurrentProcess() })
        }
        fn sid(&self) -> PSID {
            unsafe { (*(self.0.as_ptr() as *const TOKEN_USER)).User.Sid }
        }
    }

    /// Who may open the pipe: this user, nobody else (no groups, no administrators, nothing inherited).
    struct Mine(PSECURITY_DESCRIPTOR);
    unsafe impl Send for Mine {}
    impl Mine {
        fn new() -> io::Result<Mine> {
            unsafe {
                let me = User::me()?;
                let mut s = PWSTR::null();
                ConvertSidToStringSidW(me.sid(), &mut s).map_err(err)?;
                let sid = s.to_string();
                LocalFree(Some(HLOCAL(s.0 as *mut c_void)));
                let sddl = wide(&format!("D:P(A;;GA;;;{})", sid.map_err(io::Error::other)?));
                let mut d = PSECURITY_DESCRIPTOR::default();
                ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut d, None).map_err(err)?;
                Ok(Mine(d))
            }
        }
    }
    impl Drop for Mine {
        fn drop(&mut self) {
            unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
        }
    }

    pub struct Listener {
        name: Vec<u16>,
        mine: Mine,
        next: Option<OwnedHandle>,
    }
    impl Listener {
        /// Fails when anybody has a pipe of this name already.
        pub fn bind(at: &str) -> io::Result<Listener> {
            let mut l = Listener { name: wide(at), mine: Mine::new()?, next: None };
            l.next = Some(l.instance(true)?);
            Ok(l)
        }
        fn instance(&self, first: bool) -> io::Result<OwnedHandle> {
            let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.mine.0 .0, bInheritHandle: false.into() };
            let how = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { Default::default() };
            unsafe {
                let h = CreateNamedPipeW(PCWSTR(self.name.as_ptr()), how, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 1 << 16, 1 << 16, 0, Some(&sa));
                if h.is_invalid() { Err(io::Error::last_os_error()) } else { Ok(OwnedHandle::from_raw_handle(h.0)) }
            }
        }
        /// The next client. Another instance waits before this one is handed over, so the name is never free while the server runs.
        pub fn accept(&mut self) -> io::Result<Stream> {
            let h = match self.next.take() {
                Some(h) => h,
                None => self.instance(false)?,
            };
            let r = run(HANDLE(h.as_raw_handle()), None, |h, o| unsafe { ConnectNamedPipe(h, Some(o)) });
            self.next = self.instance(false).ok();
            match r {
                Err(e) if e.raw_os_error() != Some(ERROR_PIPE_CONNECTED.0 as i32) => Err(e),
                _ => Ok(Stream::new(h)),
            }
        }
    }

    /// The pipe at AT, when the process that serves it runs as this user: a name that was given up could be anybody's.
    pub fn connect(at: &str) -> io::Result<Stream> {
        unsafe {
            let name = wide(at);
            // the server may learn who we are, not act as us
            let how = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
            let h = match CreateFileW(PCWSTR(name.as_ptr()), GENERIC_READ.0 | GENERIC_WRITE.0, FILE_SHARE_NONE, None, OPEN_EXISTING, how, None) {
                Ok(h) => OwnedHandle::from_raw_handle(h.0),
                // between two instances: there in a moment
                Err(e) if code(&e) == ERROR_PIPE_BUSY => return Err(ErrorKind::ConnectionRefused.into()),
                Err(e) => return Err(err(e)),
            };
            let mut pid = 0u32;
            GetNamedPipeServerProcessId(HANDLE(h.as_raw_handle()), &mut pid).map_err(err)?;
            let p = OwnedHandle::from_raw_handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(err)?.0);
            let (they, me) = (User::of(HANDLE(p.as_raw_handle()))?, User::me()?);
            if EqualSid(they.sid(), me.sid()).is_err() {
                return Err(io::Error::new(ErrorKind::PermissionDenied, "another user serves it"));
            }
            Ok(Stream::new(h))
        }
    }

    /// A pipe is gone with its last handle.
    pub fn gone(_: &str) {}
    /// Closing a pipe throws away what the client has not read yet.
    pub fn last(s: &Stream) {
        unsafe {
            let _ = FlushFileBuffers(s.raw());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Read, Write};
    use std::time::{Duration, Instant};

    fn name(dir: &std::path::Path) -> String {
        if cfg!(windows) { format!(r"\\.\pipe\bp-voice-test-{}-{}", std::process::id(), dir.file_name().unwrap().to_string_lossy()) } else { dir.join("s").to_string_lossy().into_owned() }
    }

    #[test]
    fn clients_come_one_after_the_other_and_a_silent_server_is_given_up() {
        let d = tempfile::tempdir().unwrap();
        let at = name(d.path());
        assert_eq!(connect(&at).err().unwrap().kind(), ErrorKind::NotFound, "nobody listens yet");
        let mut l = Listener::bind(&at).unwrap();
        let t = std::thread::spawn(move || {
            for i in 0..3u8 {
                let mut s = l.accept().unwrap();
                let mut b = vec![0u8; 1_300_000]; // more than the pipe holds: the longest segment
                s.read_exact(&mut b).unwrap();
                assert!(b.iter().all(|x| *x == i));
                s.write_all(&[i, 9]).unwrap();
                last(&s);
            }
            l.accept().map(|s| (s, l)).unwrap()
        });
        for i in 0..3u8 {
            let mut s = loop {
                match connect(&at) {
                    Err(e) if e.kind() == ErrorKind::ConnectionRefused => std::thread::sleep(Duration::from_millis(2)),
                    r => break r.unwrap(),
                }
            };
            s.write_all(&vec![i; 1_300_000]).unwrap();
            let mut got = vec![];
            s.read_to_end(&mut got).unwrap();
            assert_eq!(got, [i, 9], "the last words arrive, then the end");
        }
        let mut s = loop {
            match connect(&at) {
                Err(e) if e.kind() == ErrorKind::ConnectionRefused => std::thread::sleep(Duration::from_millis(2)),
                r => break r.unwrap(),
            }
        };
        let _held = t.join().unwrap();
        s.set_read_timeout(Some(Duration::from_millis(80))).unwrap();
        let t0 = Instant::now();
        let e = s.read(&mut [0u8; 4]).unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock), "{e}");
        assert!(t0.elapsed() < Duration::from_secs(5));
    }

    /// The pipe's own access list, read back: one entry, this user's, and a second server of the name is refused.
    #[cfg(windows)]
    #[test]
    fn the_pipe_is_this_users_alone() {
        use std::os::windows::io::AsRawHandle;
        use windows::core::PWSTR;
        use windows::Win32::Foundation::*;
        use windows::Win32::Security::Authorization::*;
        use windows::Win32::Security::*;
        let d = tempfile::tempdir().unwrap();
        let at = name(d.path());
        let l = Listener::bind(&at).unwrap();
        assert!(Listener::bind(&at).is_err(), "the name is taken");
        let c = connect(&at).unwrap();
        unsafe {
            let (mut sd, mut s) = (PSECURITY_DESCRIPTOR::default(), PWSTR::null());
            let h = HANDLE(c.as_raw_handle());
            assert_eq!(GetSecurityInfo(h, SE_KERNEL_OBJECT, DACL_SECURITY_INFORMATION, None, None, None, None, Some(&mut sd)), ERROR_SUCCESS);
            ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut s, None).unwrap();
            let s = s.to_string().unwrap();
            assert!(s.starts_with("D:P(A;;"), "{s}");
            assert_eq!(s.matches('(').count(), 1, "{s}");
            assert!(s.contains(";S-1-") || s.contains(";LA)"), "a user, not a group: {s}"); // LA: the built-in administrator's account
        }
        drop(l);
    }
}
