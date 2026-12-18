//! The hub's loopback port for an agent whose network is off inside a network namespace. The namespace has its own, empty loopback,
//! so the hub's MCP endpoint (`BACKPLANE_MCP_URL`, 127.0.0.1) would be gone with the internet. Two halves put it back and nothing
//! else: the hub listens on a socket file and passes each connection to its own port (`outside`), and the launcher inside the
//! sandbox listens on that same port number on the namespace's loopback and passes each connection to the socket file (`inside`).
//! The agent's URL is unchanged. Only this one port of the hub is reachable: the socket leads nowhere else.
use std::path::{Path, PathBuf};

/// A socket's path has to fit `sockaddr_un` (108 bytes on Linux, 104 on macOS).
#[cfg(unix)]
const SOCK_MAX: usize = 100;

#[cfg(unix)]
mod unix {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::{Mutex, OnceLock};

    fn copy(mut from: impl Read, mut to: impl Write) { let mut b = [0u8; 16 * 1024]; loop { match from.read(&mut b) { Ok(0) | Err(_) => break, Ok(n) => if to.write_all(&b[..n]).is_err() { break } } } }
    /// Bytes both ways until either side closes; a half-close is passed on, so a request's end reaches the hub.
    fn join(t: TcpStream, u: UnixStream) {
        let (Ok(t2), Ok(u2)) = (t.try_clone(), u.try_clone()) else { return };
        let up = std::thread::spawn(move || { copy(&t2, &u2); let _ = u2.shutdown(Shutdown::Write); });
        copy(&u, &t); let _ = t.shutdown(Shutdown::Write);
        let _ = up.join();
    }

    static OUT: OnceLock<Mutex<Vec<(u16, PathBuf)>>> = OnceLock::new();

    /// The hub's half: a socket file under `dir` that leads to this machine's 127.0.0.1:`port`. Asked again, the same file.
    /// None when the file cannot be made (the launch then keeps the namespace and says the tools are unreachable).
    pub fn outside(dir: &Path, port: u16) -> Option<PathBuf> {
        let mut known = OUT.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, p)) = known.iter().find(|(q, p)| *q == port && p.starts_with(dir) && p.exists()) { return Some(p.clone()) }
        let mut at = dir.join("sandbox"); 
        if at.as_os_str().len() + 16 > SOCK_MAX { at = std::env::temp_dir().join(format!("backplane-sbx-{}", std::process::id())) }
        std::fs::create_dir_all(&at).ok()?;
        { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o700)); }
        let sock = at.join(format!("mcp-{port}.sock"));
        let _ = std::fs::remove_file(&sock);
        let l = UnixListener::bind(&sock).ok()?;
        std::thread::Builder::new().name("sandbox-bridge".into()).spawn(move || {
            for u in l.incoming().flatten() {
                let _ = std::thread::Builder::new().name("sandbox-bridge-conn".into()).spawn(move || { if let Ok(t) = TcpStream::connect(("127.0.0.1", port)) { join(t, u) } });
            }
        }).ok()?;
        known.push((port, sock.clone()));
        Some(sock)
    }

    /// The launcher's half, before it becomes the agent: listen on the namespace's 127.0.0.1:`port`, then leave a child behind that
    /// serves it. The child dies with the agent (its parent), and with the sandbox's PID namespace.
    pub fn inside(port: u16, sock: &Path) -> Result<(), String> {
        let l = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("the sandbox could not listen on its own loopback port {port}: {e}"))?;
        // SAFETY: this process has one thread (it is the launcher, started for this alone); the child only uses what it inherits.
        match unsafe { libc::fork() } {
            -1 => Err(format!("the sandbox could not start its bridge to the hub: {}", std::io::Error::last_os_error())),
            0 => {
                unsafe {
                    #[cfg(target_os = "linux")]
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                    // the agent's pipes are not this child's: the hub reads their end when the agent exits
                    let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
                    if null >= 0 { for fd in 0..3 { libc::dup2(null, fd); } if null > 2 { libc::close(null); } }
                }
                let sock = sock.to_path_buf();
                for t in l.incoming().flatten() {
                    let sock = sock.clone();
                    let _ = std::thread::spawn(move || { if let Ok(u) = UnixStream::connect(&sock) { join(t, u) } });
                }
                unsafe { libc::_exit(0) }
            }
            _ => Ok(()),
        }
    }
}
#[cfg(unix)]
pub use unix::{inside, outside};
#[cfg(not(unix))]
pub fn outside(_dir: &Path, _port: u16) -> Option<PathBuf> { None }
#[cfg(not(unix))]
pub fn inside(_port: u16, _sock: &Path) -> Result<(), String> { Err("a network namespace is Linux's".into()) }

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    #[test] fn the_socket_leads_to_the_port_and_back() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || { for mut s in l.incoming().flatten() { let mut b = String::new(); s.read_to_string(&mut b).unwrap(); s.write_all(format!("heard {b}").as_bytes()).unwrap(); } });
        let dir = crate::plat::tmp::dir("sbx-bridge"); // (a long folder: `outside` then keeps its socket in the short one it makes itself)
        let sock = outside(&dir, port).expect("a socket");
        assert_eq!(outside(&dir, port).as_ref(), Some(&sock), "asked again, the same socket");
        let mut u = std::os::unix::net::UnixStream::connect(&sock).unwrap();
        u.write_all(b"ping").unwrap(); u.shutdown(std::net::Shutdown::Write).unwrap();
        let mut back = String::new(); u.read_to_string(&mut back).unwrap();
        assert_eq!(back, "heard ping");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
