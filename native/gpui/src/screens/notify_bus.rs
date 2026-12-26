//! Linux, where `notify-send` cannot tell of a click (Ubuntu's AppArmor profile for it, or older than 0.8): a notification shown over a D-Bus
//! connection of its own, which then hears the click. `waiters.rs` owns them.
//! GNOME Shell keeps the newest ten of a process, and takes all of them away when a process that owns a window lets go of its connection (read in
//! 50.1's js/ui/notificationDaemon.js). It asks the bus for the process, and the bus names the one that called connect(), which must still run then.
//! So a short-lived run of this program connects each socket, the window does the rest, and the run ends when the notification is shown.
//! Were a later bus to name another process, the notification is not sent this way: the bus is asked first, every time.
use std::{
    ffi::OsString,
    io::{Error, ErrorKind, Read, Result, Write},
    os::{fd::{AsRawFd, FromRawFd, OwnedFd, RawFd}, unix::{ffi::{OsStrExt, OsStringExt}, net::UnixStream}},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// `backplane-gpui --notify-connect ADDRESS`: the short-lived run. Its input is the socket to connect, its output the way to the window.
const CONNECT: &str = "--notify-connect"; // i18n-ok: CLI flag
/// How long one notification may take, from the start of the run to the shown notification.
const WAIT: Duration = Duration::from_secs(2);
/// More than any message meant for us; a longer one ends the connection.
const LONGEST: usize = 1 << 20;
const CONNECTED: u8 = 6;
type To = (&'static str, &'static str);
const BUS: To = ("org.freedesktop.DBus", "/org/freedesktop/DBus"); // i18n-ok: D-Bus names
const SERVER: To = ("org.freedesktop.Notifications", "/org/freedesktop/Notifications"); // i18n-ok: D-Bus names

fn bad(why: &str) -> Error { Error::new(ErrorKind::InvalidData, why) }

/// First in main: in the short-lived run its exit code, in the window nothing.
pub fn connecting() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != CONNECT { return None }
    Some(match args.next().map(|to| connect_and_wait(&to)) { Some(Ok(())) => 0, _ => 1 })
}
fn connect_and_wait(to: &OsString) -> Result<()> {
    let name = to.as_bytes();
    let mut a: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    a.sun_family = libc::AF_UNIX as _;
    if name.is_empty() || name.len() >= a.sun_path.len() { return Err(bad("address")) } // i18n-ok: not shown
    for (to, b) in a.sun_path.iter_mut().zip(name) { *to = *b as _; }
    let mut len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + name.len();
    if name[0] == b'@' { a.sun_path[0] = 0; } else { len += 1; }
    if unsafe { libc::connect(0, (&raw const a).cast(), len as _) } != 0 { return Err(Error::last_os_error()) }
    let mut window = std::mem::ManuallyDrop::new(unsafe { UnixStream::from_raw_fd(1) });
    window.write_all(&[CONNECTED])?;
    while !matches!(window.read(&mut [0; 8]), Ok(0) | Err(_)) {}
    Ok(())
}

/// The session bus as the short-lived run takes it: a path, or `@` and an abstract name.
fn address(var: Option<OsString>, run_dir: Option<OsString>) -> Option<OsString> {
    let Some(var) = var.filter(|v| !v.is_empty()) else { return run_dir.map(|d| std::path::Path::new(&d).join("bus").into()) };
    var.as_bytes().split(|b| *b == b';').find_map(|one| {
        one.strip_prefix(b"unix:")?.split(|b| *b == b',').find_map(|kv| {
            let (sign, v) = kv.strip_prefix(b"path=").map(|v| (&b""[..], v)).or_else(|| kv.strip_prefix(b"abstract=").map(|v| (&b"@"[..], v)))?;
            let (mut out, mut i) = (sign.to_vec(), 0);
            while i < v.len() {
                if v[i] == b'%' { out.push(u8::from_str_radix(std::str::from_utf8(v.get(i + 1..i + 3)?).ok()?, 16).ok()?); i += 3; } else { out.push(v[i]); i += 1; }
            }
            Some(OsString::from_vec(out))
        })
    })
}

// ---- D-Bus messages, as much as is needed here (little-endian: x64 and arm64) ----
struct Out(Vec<u8>);
impl Out {
    fn pad(&mut self, n: usize) -> &mut Self { while self.0.len() % n != 0 { self.0.push(0); } self }
    fn u32(&mut self, v: u32) -> &mut Self { self.pad(4).0.extend(v.to_le_bytes()); self }
    fn str(&mut self, s: &str) -> &mut Self { self.u32(s.len() as u32); self.0.extend(s.as_bytes()); self.0.push(0); self }
    fn sig(&mut self, s: &str) -> &mut Self { self.0.push(s.len() as u8); self.0.extend(s.as_bytes()); self.0.push(0); self }
}
/// `fields`: a header field's code, its type and its text.
fn message(kind: u8, serial: u32, fields: &[(u8, &str, &str)], reply_to: Option<u32>, body: &[u8]) -> Vec<u8> {
    let mut o = Out(vec![b'l', kind, 0, 1]); o.u32(body.len() as u32).u32(serial).u32(0);
    let from = o.0.len();
    for (code, ty, v) in fields { o.pad(8).0.push(*code); o.sig(ty); if *ty == "g" { o.sig(v); } else { o.str(v); } }
    if let Some(r) = reply_to { o.pad(8).0.push(5); o.sig("u").u32(r); }
    let n = (o.0.len() - from) as u32; o.0[12..16].copy_from_slice(&n.to_le_bytes());
    o.pad(8).0.extend(body); o.0
}
#[derive(Debug, Default, PartialEq)]
struct Message { kind: u8, serial: u32, reply_to: u32, member: String, sender: String, body: Vec<u8> }
fn word(b: &[u8], at: usize) -> Option<u32> { Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?)) }
fn text(b: &[u8], at: usize) -> Option<(String, usize)> {
    let n = word(b, at)? as usize; let to = (at + 4).checked_add(n)?;
    Some((String::from_utf8_lossy(b.get(at + 4..to)?).into_owned(), to + 1))
}
/// Takes the first whole message out of `b`; None when more has to come.
fn take(b: &mut Vec<u8>) -> Result<Option<Message>> {
    if b.len() < 16 { return Ok(None) }
    let (body, fields) = (word(b, 4).unwrap() as usize, word(b, 12).unwrap() as usize);
    if b[0] != b'l' || body > LONGEST || fields > LONGEST { return Err(bad("not a message for us")) } // i18n-ok: not shown
    let (end, start) = (16 + fields, (16 + fields).next_multiple_of(8));
    if b.len() < start + body { return Ok(None) }
    let mut m = Message { kind: b[1], serial: word(b, 8).unwrap(), body: b[start..start + body].to_vec(), ..Default::default() };
    let mut read = || {
        let mut at = 16;
        while at < end {
            at = at.next_multiple_of(8); if at >= end { break }
            let code = *b.get(at)?;
            let n = *b.get(at + 1)? as usize; let ty = b.get(at + 2..at + 2 + n)?; at += 3 + n;
            match ty {
                b"s" | b"o" => { let (v, to) = text(b, at.next_multiple_of(4))?; at = to; match code { 3 => m.member = v, 7 => m.sender = v, _ => {} } }
                b"u" => { at = at.next_multiple_of(4); let v = word(b, at)?; at += 4; if code == 5 { m.reply_to = v; } }
                b"g" => at += 2 + *b.get(at)? as usize,
                _ => return None,
            }
        }
        Some(())
    };
    if read().is_none() { return Err(bad("header")) } // i18n-ok: not shown
    b.drain(..start + body);
    Ok(Some(m))
}

/// A shown notification, and the connection that hears of it.
pub struct Shown { sock: UnixStream, /** Read and not yet looked at. */ buf: Vec<u8>, /** Signals that came before an answer. */ early: Vec<Message>, serial: u32, id: u32, server: String }
/// What a read brought: a click, and whether there is more to hear of this notification.
#[derive(Debug, Default, PartialEq)]
pub struct Heard { pub clicked: bool, pub closed: bool, pub lost: bool }

struct Run { child: Child, talk: Option<UnixStream> }
impl Run {
    /// Its end of the pair closes, so it ends by itself; one that does not is ended. Reaped either way.
    fn end(&mut self, by: Instant) {
        drop(self.talk.take());
        while Instant::now() < by { if !matches!(self.child.try_wait(), Ok(None)) { return } std::thread::sleep(Duration::from_millis(1)); }
        let _ = self.child.kill(); let _ = self.child.wait();
    }
}
impl Drop for Run { fn drop(&mut self) { if self.talk.is_some() { let _ = self.child.kill(); let _ = self.child.wait(); } } }

impl Shown {
    /// Shows it, or says why not; then nothing was shown, unless the server did not answer in time.
    pub fn show(title: &str, body: &str) -> Result<Self> {
        let to = address(std::env::var_os("DBUS_SESSION_BUS_ADDRESS"), std::env::var_os("XDG_RUNTIME_DIR")).ok_or_else(|| bad("no session bus"))?; // i18n-ok: not shown
        // by the kernel's link, so it is this build also right after an update has replaced the file
        let mut run = Command::new("/proc/self/exe"); // i18n-ok: a system path
        crate::launch::no_window(&mut run);
        run.arg(CONNECT).arg(to);
        Self::show_by(run, title, body, WAIT)
    }
    fn show_by(mut run: Command, title: &str, body: &str, wait: Duration) -> Result<Self> {
        let by = Instant::now() + wait;
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
        if fd < 0 { return Err(Error::last_os_error()) }
        let sock = unsafe { OwnedFd::from_raw_fd(fd) };
        let (talk, its) = UnixStream::pair()?;
        let child = run.stdin(Stdio::from(sock.try_clone()?)).stdout(Stdio::from(OwnedFd::from(its))).stderr(Stdio::null()).spawn();
        drop(run); // it holds the other ends
        let mut run = Run { child: child?, talk: Some(talk) };
        let mut b = [0u8; 1];
        while b[0] != CONNECTED { let talk = run.talk.as_mut().unwrap(); left(talk, by)?; if talk.read(&mut b)? == 0 { return Err(bad("not connected")) } } // i18n-ok: not shown
        let mut s = Self { sock: sock.into(), buf: vec![], early: vec![], serial: 0, id: 0, server: String::new() };
        s.greet(by)?;
        let me = text(&s.ask(BUS, "Hello", "", &[], by)?.body, 0).ok_or_else(|| bad("name"))?.0; // i18n-ok: a D-Bus method
        let mut a = Out(vec![]); a.str(&me);
        if word(&s.ask(BUS, "GetConnectionUnixProcessID", "s", &a.0, by)?.body, 0) != Some(run.child.id()) { return Err(bad("the bus names another process")) } // i18n-ok: a D-Bus method
        // a server that tells everyone (not GNOME Shell or dunst) is heard too
        let mut a = Out(vec![]); a.str("type='signal',interface='org.freedesktop.Notifications'"); // i18n-ok: a D-Bus rule
        s.ask(BUS, "AddMatch", "s", &a.0, by)?; // i18n-ok: a D-Bus method
        let mut a = Out(vec![]); a.str("Backplane").u32(0).str("").str(title).str(body);
        let mut acts = Out(vec![]); acts.str("default").str("Open"); a.u32(acts.0.len() as u32).0.extend(&acts.0); // i18n-ok: as notify-send's own --action=default=Open
        a.u32(0).pad(8).u32(-1i32 as u32); // no hints; the server's own time
        let r = s.ask(SERVER, "Notify", "susssasa{sv}i", &a.0, by)?; // i18n-ok: a D-Bus method
        s.id = word(&r.body, 0).ok_or_else(|| bad("id"))?; s.server = r.sender; // i18n-ok: not shown
        run.end(by.max(Instant::now() + Duration::from_millis(100)));
        s.sock.set_nonblocking(true)?;
        Ok(s)
    }
    fn greet(&mut self, by: Instant) -> Result<()> {
        let uid: String = unsafe { libc::getuid() }.to_string().bytes().map(|b| format!("{b:02x}")).collect();
        left(&self.sock, by)?;
        self.sock.write_all(format!("\0AUTH EXTERNAL {uid}\r\n").as_bytes())?; // i18n-ok: D-Bus
        let mut line = vec![]; let mut b = [0u8; 1];
        while !line.ends_with(b"\r\n") { left(&self.sock, by)?; if line.len() > 512 || self.sock.read(&mut b)? == 0 { return Err(bad("greeting")) } line.push(b[0]); } // i18n-ok: not shown
        if !line.starts_with(b"OK ") { return Err(bad("refused")) } // i18n-ok: not shown
        self.sock.write_all(b"BEGIN\r\n") // i18n-ok: D-Bus
    }
    fn call(&mut self, to: To, method: &str, sig: &str, body: &[u8]) -> Result<u32> {
        self.serial += 1;
        let mut f = vec![(1, "o", to.1), (6, "s", to.0), (2, "s", to.0), (3, "s", method)]; if !sig.is_empty() { f.push((8, "g", sig)); }
        self.sock.write_all(&message(1, self.serial, &f, None, body))?;
        Ok(self.serial)
    }
    fn ask(&mut self, to: To, method: &str, sig: &str, body: &[u8], by: Instant) -> Result<Message> {
        left(&self.sock, by)?;
        let n = self.call(to, method, sig, body)?; let mut b = [0u8; 4096];
        loop {
            while let Some(m) = take(&mut self.buf)? {
                if m.reply_to == n { return if m.kind == 2 { Ok(m) } else { Err(bad(method)) } }
                // D-Bus does not say which of the two a server sends first, and before its answer the id is not known: `heard` sorts them out
                if m.kind == 4 { self.early.push(m); }
            }
            left(&self.sock, by)?;
            match self.sock.read(&mut b)? { 0 => return Err(ErrorKind::UnexpectedEof.into()), k => self.buf.extend(&b[..k]) }
        }
    }
    /// Notification 7 of a server that said `with` right behind its answer, and the server's end.
    #[cfg(test)] pub fn stand_in(with: Vec<u8>) -> (Self, UnixStream) {
        let (sock, server) = UnixStream::pair().unwrap(); sock.set_nonblocking(true).unwrap();
        (Self { sock, buf: with, early: vec![], serial: 0, id: 7, server: ":1.2".into() }, server)
    }
    pub fn id(&self) -> String { self.id.to_string() }
    pub fn fd(&self) -> RawFd { self.sock.as_raw_fd() }
    /// What was read already, else what is there. To be called once after `show`, and then when there is something to read: `poll` does not know of
    /// what came with the answer.
    pub fn read(&mut self) -> Heard {
        let heard = self.heard(); if heard != Heard::default() { return heard }
        let mut b = [0u8; 4096];
        match self.sock.read(&mut b) {
            Ok(n) if n > 0 => self.buf.extend(&b[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => return Heard::default(),
            _ => return Heard { lost: true, ..Default::default() },
        }
        self.heard()
    }
    /// The whole messages that were read; a part of one stays.
    fn heard(&mut self) -> Heard {
        let mut heard = Heard::default(); let mut early = std::mem::take(&mut self.early).into_iter();
        loop {
            let m = match early.next().map_or_else(|| take(&mut self.buf), |m| Ok(Some(m))) { Ok(Some(m)) => m, Ok(None) => return heard, Err(_) => return Heard { lost: true, ..heard } };
            if m.kind != 4 || m.sender != self.server || word(&m.body, 0) != Some(self.id) { continue }
            match m.member.as_str() {
                "ActionInvoked" if text(&m.body, 4).is_some_and(|(a, _)| a == "default") => heard.clicked = true, // i18n-ok: D-Bus names
                "NotificationClosed" => heard.closed = true, // i18n-ok: a D-Bus signal
                _ => {}
            }
        }
    }
    /// Asks the server to close it; that it is closed is then heard.
    pub fn close(&mut self) { let id = self.id.to_le_bytes(); let _ = self.call(SERVER, "CloseNotification", "u", &id); } // i18n-ok: a D-Bus method
}
/// No read or write on `s` takes longer than until `by`.
fn left(s: &UnixStream, by: Instant) -> Result<()> {
    let t = by.saturating_duration_since(Instant::now()); if t.is_zero() { return Err(ErrorKind::TimedOut.into()) }
    s.set_read_timeout(Some(t))?; s.set_write_timeout(Some(t))
}

#[cfg(test)]
pub fn signal(member: &str, from: &str, id: u32, action: Option<&str>) -> Vec<u8> { let mut o = Out(vec![]); o.u32(id); match action { Some(a) => o.str(a), None => o.u32(2) }; message(4, 50, &[(1, "o", SERVER.1), (2, "s", SERVER.0), (3, "s", member), (7, "s", from)], None, &o.0) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixListener, sync::mpsc};
    #[test] fn the_bus_address() {
        let a = |v: &str| address(Some(v.into()), Some("/run/u".into())).map(|o| o.into_string().unwrap());
        assert_eq!(a("unix:path=/run/user/1000/bus").as_deref(), Some("/run/user/1000/bus"));
        assert_eq!(a("tcp:host=x;unix:abstract=/tmp/dbus-1,guid=ab").as_deref(), Some("@/tmp/dbus-1"));
        assert_eq!(a("unix:guid=ab,path=/tmp/a%20b").as_deref(), Some("/tmp/a b"));
        assert_eq!(a("").as_deref(), Some("/run/u/bus"));
        for v in ["tcp:host=x", "unix:path=/a%2", "unix:path=/a%zz", "autolaunch:"] { assert_eq!(a(v), None, "{v}"); }
        assert_eq!(address(None, None), None);
    }
    #[test] fn messages_whole_and_in_parts() {
        let m = message(4, 9, &[(1, "o", "/a"), (2, "s", "x.y"), (3, "s", "Said"), (7, "s", ":1.5"), (8, "g", "us")], Some(3), b"12345678");
        let want = Message { kind: 4, serial: 9, reply_to: 3, member: "Said".into(), sender: ":1.5".into(), body: b"12345678".to_vec() };
        let mut b = vec![];
        for (i, c) in m.iter().chain(&m).enumerate() { b.push(*c); let got = take(&mut b).unwrap(); if (i + 1) % m.len() == 0 { assert_eq!(got.as_ref(), Some(&want)); } else { assert_eq!(got, None); } }
        assert!(b.is_empty());
        assert!(take(&mut b"HTTP/1.1 400 Bad".to_vec()).is_err());
        let mut long = m.clone(); long[4..8].copy_from_slice(&u32::MAX.to_le_bytes()); assert!(take(&mut long).is_err());
        // any byte wrong: an answer or an error, never a panic
        for i in 0..m.len() { for v in [0, 1, 0x7f, 0xff] { let mut x = m.clone(); x[i] = v; let _ = take(&mut x); } }
    }
    /// A bus and a notification server in one, for one connection. It names the process the kernel does, or `lie`; what it was asked is told.
    fn bus(lie: Option<u32>, after: impl FnOnce(&mut UnixStream) + Send + 'static) -> (Command, mpsc::Receiver<String>) { bus_saying(lie, vec![], vec![], after) }
    /// The same, with `before` and `behind` in one write with the answer to Notify.
    fn bus_saying(lie: Option<u32>, before: Vec<u8>, behind: Vec<u8>, after: impl FnOnce(&mut UnixStream) + Send + 'static) -> (Command, mpsc::Receiver<String>) {
        let d = crate::tmp::dir("notify-bus"); let l = UnixListener::bind(d.join("b")).unwrap(); let (tx, rx) = mpsc::channel(); let run = run("connects", &d.join("b"));
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap(); let _d = d; let mut b = vec![]; let mut c = [0u8; 1];
            while !b.ends_with(b"\r\n") { s.read_exact(&mut c).unwrap(); b.push(c[0]); }
            s.write_all(b"OK 0123\r\n").unwrap(); let mut b = [0u8; 7]; s.read_exact(&mut b).unwrap();
            let (mut buf, mut n, mut after) = (vec![], 0, Some(after));
            loop {
                let Some(m) = take(&mut buf).unwrap() else { let mut c = [0u8; 512]; match s.read(&mut c) { Ok(k) if k > 0 => { buf.extend(&c[..k]); continue } _ => return } };
                n += 1; let _ = tx.send(m.member.clone()); let mut o = Out(vec![]); let mut from = "org.freedesktop.DBus";
                match m.member.as_str() {
                    "Hello" => { o.str(":1.9"); }
                    "GetConnectionUnixProcessID" => {
                        let mut u = libc::ucred { pid: 0, uid: 0, gid: 0 }; let mut len = size_of::<libc::ucred>() as u32;
                        assert_eq!(unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut u).cast(), &mut len) }, 0);
                        o.u32(lie.unwrap_or(u.pid as u32));
                    }
                    "Notify" => { let _ = tx.send(text(&m.body, m.body.windows(5).position(|w| w == b"title").unwrap() - 4).unwrap().0); o.u32(7); from = ":1.2"; }
                    _ => {}
                }
                let answer = message(2, n, &[(7, "s", from)], Some(m.serial), &o.0);
                s.write_all(&if m.member == "Notify" { [&before[..], &answer, &behind].concat() } else { answer }).unwrap();
                if m.member == "Notify" { after.take().unwrap()(&mut s); }
            }
        });
        (run, rx)
    }
    /// The short-lived run, as this test program: what libtest prints before it is passed over.
    fn run(test: &str, to: &std::path::Path) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--ignored", "--exact", &format!("screens::notify_bus::tests::{test}"), "--nocapture"]).env("BP_TEST_BUS", to); c
    }
    #[test] #[ignore = "the short-lived run of the tests below"] fn connects() { if let Some(to) = std::env::var_os("BP_TEST_BUS") { connect_and_wait(&to).unwrap(); } }
    #[test] #[ignore = "a run that never says it is connected"] fn hangs() { if std::env::var_os("BP_TEST_BUS").is_some() { std::thread::sleep(Duration::from_secs(60)); } }
    const LONG: Duration = Duration::from_secs(20);
    /// What the first read that brings anything brings.
    fn hear(s: &mut Shown) -> Heard {
        let t = Instant::now();
        loop { let h = s.read(); if h != Heard::default() { return h } assert!(t.elapsed() < LONG); std::thread::sleep(Duration::from_millis(5)); }
    }
    #[test] fn shown_by_a_run_that_has_ended_and_its_click_is_heard() {
        let (go, wait) = mpsc::channel::<()>();
        let (run, asked) = bus(None, move |s| {
            wait.recv().unwrap();
            // of another notification, another action, from another program: not ours
            for m in [signal("ActionInvoked", ":1.2", 8, Some("default")), signal("ActionInvoked", ":1.2", 7, Some("other")), signal("ActionInvoked", ":1.3", 7, Some("default")), signal("NotificationClosed", ":1.2", 8, None)] { s.write_all(&m).unwrap(); }
            s.write_all(&signal("ActionInvoked", ":1.2", 7, Some("default"))).unwrap();
        });
        let mut s = Shown::show_by(run, "title", "body", LONG).unwrap();
        assert_eq!((s.id().as_str(), asked.try_iter().collect::<Vec<_>>().join(" ").as_str()), ("7", "Hello GetConnectionUnixProcessID AddMatch Notify title"));
        assert_eq!(s.read(), Heard::default());
        go.send(()).unwrap();
        assert_eq!(hear(&mut s), Heard { clicked: true, ..Default::default() });
        s.close(); assert_eq!(asked.recv_timeout(LONG).as_deref(), Ok("CloseNotification"));
    }
    #[test] fn closed_or_the_bus_gone_is_the_end() {
        let (run, _asked) = bus(None, |s| { s.write_all(&[signal("ActionInvoked", ":1.2", 7, Some("default")), signal("NotificationClosed", ":1.2", 7, None)].concat()).unwrap(); });
        assert_eq!(hear(&mut Shown::show_by(run, "title", "", LONG).unwrap()), Heard { clicked: true, closed: true, lost: false });
        let (run, _asked) = bus(None, |s| { s.shutdown(std::net::Shutdown::Both).unwrap(); });
        assert!(hear(&mut Shown::show_by(run, "title", "", LONG).unwrap()).lost);
    }
    #[test] fn what_comes_in_one_piece_with_the_answer_is_heard() {
        let click = || signal("ActionInvoked", ":1.2", 7, Some("default")); let closed = || signal("NotificationClosed", ":1.2", 7, None);
        let heard = |before, behind: Vec<u8>, after: Vec<u8>| {
            let (run, _asked) = bus_saying(None, before, behind, move |s| { std::thread::sleep(Duration::from_millis(100)); s.write_all(&after).unwrap(); });
            let mut s = Shown::show_by(run, "title", "", LONG).unwrap(); hear(&mut s)
        };
        assert_eq!(heard(vec![], [click(), closed()].concat(), vec![]), Heard { clicked: true, closed: true, lost: false }, "behind it");
        // the end of the read in the middle of a message
        let both = [closed(), click()].concat(); let cut = closed().len() / 2;
        assert_eq!(heard(vec![], both[..cut].to_vec(), both[cut..].to_vec()), Heard { clicked: true, closed: true, lost: false }, "half behind it");
        assert_eq!(heard([signal("NotificationClosed", ":1.2", 8, None), closed()].concat(), vec![], vec![]), Heard { closed: true, ..Default::default() }, "before it");
    }
    #[test] fn nothing_is_sent_when_the_bus_names_another_process() {
        let (run, asked) = bus(Some(std::process::id()), |_| {});
        assert!(Shown::show_by(run, "title", "", LONG).is_err());
        assert_eq!(asked.recv_timeout(LONG).as_deref(), Ok("Hello")); assert_eq!(asked.recv_timeout(LONG).as_deref(), Ok("GetConnectionUnixProcessID"));
        assert!(asked.recv_timeout(LONG).is_err(), "the connection ends, no Notify");
    }
    #[test] fn a_run_that_hangs_or_finds_no_bus_costs_no_more_than_its_time() {
        let t = Instant::now();
        assert_eq!(Shown::show_by(run("hangs", "/nowhere".as_ref()), "t", "", Duration::from_millis(500)).err().map(|e| matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)), Some(true));
        assert!(t.elapsed() < Duration::from_secs(10));
        assert!(Shown::show_by(run("connects", "/nowhere/b".as_ref()), "t", "", LONG).is_err());
    }
}
