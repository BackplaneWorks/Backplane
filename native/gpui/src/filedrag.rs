//! A file link dragged out of the window: the system's drag and drop carries the file itself (`text/uri-list`), so it drops into a file
//! manager, a browser's upload, a chat or another program as that file. The drag starts while the left button is held over the link and ends
//! where it is let go.
//!
//! Linux: the window is an X11 one, so the drag is XDND (freedesktop.org's protocol, version 5) from a window of our own on a second X
//! connection: no grab (the window keeps the press it got); the pointer is followed by asking the server, the drop happens when the button
//! comes up. GNOME and KDE carry an X11 drag on to Wayland programs. Hyprland does not (its XWayland bridge only takes Wayland drags into X11
//! windows), so under Hyprland the drag is a Wayland one instead, started by a connection of our own (`wl`): Hyprland starts any client's drag
//! while a button is held and drops it on the button's release, and carries it into X11 windows too.
//! macOS and Windows: not yet; a drag from a link selects text there as before.
use std::path::PathBuf;

/// Whether a drag from a file link carries the file on this system (otherwise it selects text, as before).
pub fn supported() -> bool { cfg!(target_os = "linux") }

/// The paths as a `text/uri-list` (RFC 2483): one `file://` address per line, CRLF, every byte outside unreserved and `/` escaped.
pub fn uri_list(paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for p in paths {
        out.push_str("file://");
        #[cfg(unix)]
        let bytes = { use std::os::unix::ffi::OsStrExt; p.as_os_str().as_bytes().to_vec() };
        #[cfg(not(unix))]
        let bytes = p.to_string_lossy().replace('\\', "/").into_bytes();
        for b in bytes {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') { out.push(b as char) } else { out.push_str(&format!("%{b:02X}")) }
        }
        out.push_str("\r\n");
    }
    out
}
/// The paths as plain text, one per line (a text field takes the path itself).
pub fn plain_list(paths: &[PathBuf]) -> String { paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n") }

/// Start dragging `paths` (the left button is down now). Runs on a thread of its own and returns at once; false when it could not start.
pub fn start(paths: Vec<PathBuf>) -> bool {
    if paths.is_empty() || !supported() { return false }
    #[cfg(target_os = "linux")]
    {
        let hypr = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() && std::env::var_os("WAYLAND_DISPLAY").is_some() && x11::on_xwayland();
        let r = std::thread::Builder::new().name("file-drag".into()).spawn(move || {
            let r = if hypr { wl::drag(&paths) } else { x11::drag(&paths) };
            if let Err(e) = r { eprintln!("file drag: {e}"); } // i18n-ok: a log line
        });
        return r.is_ok();
    }
    #[allow(unreachable_code)]
    false
}

#[cfg(target_os = "linux")]
mod x11 {
    use super::{plain_list, uri_list};
    use std::{path::PathBuf, time::{Duration, Instant}};
    use x11rb::{connection::Connection, protocol::{xproto::*, Event}, rust_connection::RustConnection, wrapper::ConnectionExt as _};

    /// Whether the X server is XWayland (a Wayland compositor's X11 server).
    pub fn on_xwayland() -> bool {
        let Ok((c, _)) = RustConnection::connect(None) else { return false };
        c.query_extension(b"XWAYLAND").ok().and_then(|r| r.reply().ok()).is_some_and(|r| r.present)
    }

    const NAMES: [&str; 16] = ["XdndAware", "XdndProxy", "XdndSelection", "XdndEnter", "XdndPosition", "XdndStatus", "XdndLeave", "XdndDrop",
        "XdndFinished", "XdndActionCopy", "XdndTypeList", "text/uri-list", "UTF8_STRING", "text/plain;charset=utf-8", "TARGETS", "TIMESTAMP"];
    struct A { aware: u32, proxy: u32, sel: u32, enter: u32, position: u32, status: u32, leave: u32, drop: u32, finished: u32, copy: u32, typelist: u32, uris: u32, utf8: u32, plain: u32, targets: u32, timestamp: u32 }
    fn atoms(c: &RustConnection) -> Result<A, String> {
        let cookies: Vec<_> = NAMES.iter().map(|n| c.intern_atom(false, n.as_bytes())).collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        let v: Vec<u32> = cookies.into_iter().map(|k| k.reply().map(|r| r.atom)).collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        Ok(A { aware: v[0], proxy: v[1], sel: v[2], enter: v[3], position: v[4], status: v[5], leave: v[6], drop: v[7], finished: v[8], copy: v[9], typelist: v[10], uris: v[11], utf8: v[12], plain: v[13], targets: v[14], timestamp: v[15] })
    }
    fn prop(c: &RustConnection, w: Window, p: u32, ty: impl Into<u32>) -> Option<u32> {
        c.get_property(false, w, p, ty, 0, 1).ok()?.reply().ok()?.value32()?.next()
    }
    /// The window under the pointer that takes drops (it has `XdndAware`), its version and the window to send to (its `XdndProxy`, or itself).
    fn target(c: &RustConnection, root: Window, a: &A, own: Window) -> Option<(Window, u32, Window)> {
        let mut w = root;
        for _ in 0..32 {
            let child = c.query_pointer(w).ok()?.reply().ok()?.child;
            if child == x11rb::NONE { return None }
            w = child;
            if w == own { return None }
            if let Some(v) = prop(c, w, a.aware, AtomEnum::ANY) { // any type: some toolkits (gpui) write it with a type of their own
                let to = prop(c, w, a.proxy, AtomEnum::ANY).filter(|&p| p != 0).unwrap_or(w);
                return Some((w, v, to));
            }
        }
        None
    }
    fn send(c: &RustConnection, to: Window, win: Window, ty: u32, data: [u32; 5]) {
        let ev = ClientMessageEvent::new(32, win, ty, data);
        let _ = c.send_event(false, to, EventMask::NO_EVENT, ev);
        let _ = c.flush();
    }

    pub fn drag(paths: &[PathBuf]) -> Result<(), String> {
        let (c, screen) = RustConnection::connect(None).map_err(|e| e.to_string())?;
        let root = c.setup().roots[screen].root;
        let a = atoms(&c)?;
        let own = c.generate_id().map_err(|e| e.to_string())?;
        c.create_window(0, own, root, -10, -10, 1, 1, 0, WindowClass::INPUT_ONLY, x11rb::COPY_FROM_PARENT, &CreateWindowAux::new()).map_err(|e| e.to_string())?;
        let types = [a.uris, a.utf8, a.plain];
        c.change_property32(PropMode::REPLACE, own, a.typelist, AtomEnum::ATOM, &types).map_err(|e| e.to_string())?;
        c.set_selection_owner(own, a.sel, x11rb::CURRENT_TIME).map_err(|e| e.to_string())?;
        c.flush().map_err(|e| e.to_string())?;
        let (uris, plain) = (uri_list(paths), plain_list(paths));
        let answer = |e: &SelectionRequestEvent| {
            let data: Option<(u32, Vec<u8>, u8)> = if e.target == a.targets {
                Some((AtomEnum::ATOM.into(), [a.targets, a.timestamp, a.uris, a.utf8, a.plain].iter().flat_map(|x| x.to_ne_bytes()).collect(), 32))
            } else if e.target == a.uris { Some((a.uris, uris.as_bytes().to_vec(), 8)) }
            else if e.target == a.utf8 || e.target == a.plain || e.target == u32::from(AtomEnum::STRING) { Some((e.target, plain.as_bytes().to_vec(), 8)) }
            else if e.target == a.timestamp { Some((AtomEnum::INTEGER.into(), 0u32.to_ne_bytes().to_vec(), 32)) }
            else { None };
            let property = e.property;
            let ok = data.is_some_and(|(ty, bytes, fmt)| {
                let n = bytes.len() as u32 / (fmt as u32 / 8);
                c.change_property(PropMode::REPLACE, e.requestor, property, ty, fmt, n, &bytes).is_ok()
            });
            let ev = SelectionNotifyEvent { response_type: SELECTION_NOTIFY_EVENT, sequence: 0, time: e.time, requestor: e.requestor, selection: e.selection, target: e.target, property: if ok { property } else { x11rb::NONE } };
            let _ = c.send_event(false, e.requestor, EventMask::NO_EVENT, ev);
            let _ = c.flush();
        };
        // (target, version, where to send) and whether it said it takes the drop
        let mut cur: Option<(Window, u32, Window)> = None;
        let mut accepted = false;
        let mut last = (i16::MIN, i16::MIN);
        let started = Instant::now();
        let mut dropped_at: Option<Instant> = None;
        loop {
            while let Some(ev) = c.poll_for_event().map_err(|e| e.to_string())? {
                match ev {
                    Event::SelectionRequest(e) if e.selection == a.sel => answer(&e),
                    Event::ClientMessage(m) if m.type_ == a.status => {
                        let d = m.data.as_data32();
                        if cur.is_some_and(|t| t.0 == d[0]) { accepted = d[1] & 1 == 1; }
                    }
                    Event::ClientMessage(m) if m.type_ == a.finished => { if dropped_at.is_some() { let _ = c.destroy_window(own); let _ = c.flush(); return Ok(()) } }
                    _ => {}
                }
            }
            if let Some(at) = dropped_at {
                // the target reads the files, then says it is done; one that never says so is given up on
                if at.elapsed() > Duration::from_secs(30) { break }
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            let p = c.query_pointer(root).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
            let held = u16::from(p.mask) & u16::from(KeyButMask::BUTTON1) != 0;
            if !held || started.elapsed() > Duration::from_secs(600) {
                match cur {
                    Some((w, _, to)) if accepted && held == false => { send(&c, to, w, a.drop, [own, 0, x11rb::CURRENT_TIME, 0, 0]); dropped_at = Some(Instant::now()); continue }
                    Some((w, _, to)) => send(&c, to, w, a.leave, [own, 0, 0, 0, 0]),
                    None => {}
                }
                break;
            }
            let now = target(&c, root, &a, own);
            if now.map(|t| t.0) != cur.map(|t| t.0) {
                if let Some((w, _, to)) = cur { send(&c, to, w, a.leave, [own, 0, 0, 0, 0]); }
                accepted = false;
                cur = now.filter(|t| t.1 >= 3);
                if let Some((w, v, to)) = cur { send(&c, to, w, a.enter, [own, v.min(5) << 24, types[0], types[1], types[2]]); }
                last = (i16::MIN, i16::MIN);
            }
            if let Some((w, _, to)) = cur {
                if (p.root_x, p.root_y) != last {
                    last = (p.root_x, p.root_y);
                    send(&c, to, w, a.position, [own, 0, ((p.root_x as u32) << 16) | (p.root_y as u16 as u32), x11rb::CURRENT_TIME, a.copy]);
                }
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        let _ = c.destroy_window(own);
        let _ = c.flush();
        Ok(())
    }
}

/// A Wayland drag started by a connection of our own (no toolkit: the few messages it needs, by hand). Only for Hyprland, which starts a
/// drag for a client whose own surface was not pressed: other compositors check that and refuse.
#[cfg(target_os = "linux")]
mod wl {
    use super::{plain_list, uri_list};
    use std::{collections::VecDeque, io::Write, os::{fd::{FromRawFd, RawFd}, unix::{io::AsRawFd, net::UnixStream}}, path::PathBuf, time::Duration};

    /// A request: object, opcode and its arguments, already encoded (`Args`).
    pub fn msg(obj: u32, op: u16, args: &[u8]) -> Vec<u8> {
        let size = 8 + args.len() as u32;
        let mut m = Vec::with_capacity(size as usize);
        m.extend_from_slice(&obj.to_ne_bytes());
        m.extend_from_slice(&((size << 16) | op as u32).to_ne_bytes());
        m.extend_from_slice(args);
        m
    }
    #[derive(Default)]
    pub struct Args(pub Vec<u8>);
    impl Args {
        pub fn u(mut self, v: u32) -> Self { self.0.extend_from_slice(&v.to_ne_bytes()); self }
        pub fn s(mut self, v: &str) -> Self {
            self.0.extend_from_slice(&(v.len() as u32 + 1).to_ne_bytes());
            self.0.extend_from_slice(v.as_bytes()); self.0.push(0);
            while self.0.len() % 4 != 0 { self.0.push(0) }
            self
        }
    }
    /// An event's string argument at `at` (and where the next argument starts).
    pub fn string(b: &[u8], at: usize) -> Option<(String, usize)> {
        let n = u32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize;
        let s = b.get(at + 4..at + 4 + n.saturating_sub(1))?;
        Some((String::from_utf8_lossy(s).into_owned(), at + 4 + n.div_ceil(4) * 4))
    }
    fn u32_at(b: &[u8], at: usize) -> u32 { b.get(at..at + 4).map_or(0, |x| u32::from_ne_bytes(x.try_into().unwrap())) }

    struct Conn { s: UnixStream, buf: Vec<u8>, fds: VecDeque<RawFd> }
    impl Conn {
        fn send(&mut self, m: Vec<u8>) -> Result<(), String> { self.s.write_all(&m).map_err(|e| e.to_string()) }
        /// The next event: (object, opcode, arguments); file descriptors that came with it are in `fds`.
        fn next(&mut self) -> Result<(u32, u16, Vec<u8>), String> {
            loop {
                if self.buf.len() >= 8 {
                    let size = (u32_at(&self.buf, 4) >> 16) as usize;
                    if size < 8 { return Err("bad message".into()) }
                    if self.buf.len() >= size {
                        let m: Vec<u8> = self.buf.drain(..size).collect();
                        return Ok((u32_at(&m, 0), (u32_at(&m, 4) & 0xffff) as u16, m[8..].to_vec()));
                    }
                }
                self.recv()?;
            }
        }
        fn recv(&mut self) -> Result<(), String> {
            let mut data = [0u8; 4096];
            let mut ctl = [0u8; 256];
            let mut iov = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: data.len() };
            // SAFETY: msghdr points at the live locals above, sized as given; recvmsg writes within them.
            let n = unsafe {
                let mut h: libc::msghdr = std::mem::zeroed();
                h.msg_iov = &mut iov; h.msg_iovlen = 1; h.msg_control = ctl.as_mut_ptr().cast(); h.msg_controllen = ctl.len() as _;
                let n = libc::recvmsg(self.s.as_raw_fd(), &mut h, libc::MSG_CMSG_CLOEXEC);
                if n > 0 {
                    let mut c = libc::CMSG_FIRSTHDR(&h);
                    while !c.is_null() {
                        if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                            let k = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / 4;
                            let p = libc::CMSG_DATA(c) as *const RawFd;
                            for i in 0..k { self.fds.push_back(p.add(i).read_unaligned()) }
                        }
                        c = libc::CMSG_NXTHDR(&h, c);
                    }
                }
                n
            };
            if n <= 0 { return Err("the compositor closed the connection".into()) }
            self.buf.extend_from_slice(&data[..n as usize]);
            Ok(())
        }
    }

    pub fn drag(paths: &[PathBuf]) -> Result<(), String> {
        let name = std::env::var("WAYLAND_DISPLAY").map_err(|_| "no WAYLAND_DISPLAY")?;
        let path = if name.starts_with('/') { PathBuf::from(name) } else { PathBuf::from(std::env::var("XDG_RUNTIME_DIR").map_err(|_| "no XDG_RUNTIME_DIR")?).join(name) };
        let s = UnixStream::connect(&path).map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(Duration::from_secs(600))).ok();
        let mut c = Conn { s, buf: vec![], fds: VecDeque::new() };
        // ids: 1 display, 2 registry, 3 sync callback, 4 compositor, 5 seat, 6 data device manager, 7 surface, 8 source, 9 device
        c.send(msg(1, 1, &Args::default().u(2).0))?;
        c.send(msg(1, 0, &Args::default().u(3).0))?;
        let (mut comp, mut seat, mut ddm) = (None, None, None);
        loop {
            let (obj, op, a) = c.next()?;
            match (obj, op) {
                (2, 0) => {
                    let gname = u32_at(&a, 0);
                    let Some((iface, at)) = string(&a, 4) else { continue };
                    let ver = u32_at(&a, at);
                    match iface.as_str() {
                        "wl_compositor" if comp.is_none() => comp = Some((gname, ver)),
                        "wl_seat" if seat.is_none() => seat = Some((gname, ver)),
                        "wl_data_device_manager" => ddm = Some((gname, ver)),
                        _ => {}
                    }
                }
                (3, 0) => break,
                (1, 0) => return Err(format!("compositor error: {}", string(&a, 8).map(|s| s.0).unwrap_or_default())),
                _ => {}
            }
        }
        let (Some(comp), Some(seat), Some(ddm)) = (comp, seat, ddm) else { return Err("the compositor has no drag and drop".into()) };
        let ddm_v = ddm.1.min(3);
        let bind = |g: (u32, u32), iface: &str, v: u32, id: u32| msg(2, 0, &Args::default().u(g.0).s(iface).u(v).u(id).0);
        c.send(bind(comp, "wl_compositor", comp.1.min(4), 4))?;
        c.send(bind(seat, "wl_seat", seat.1.min(5), 5))?;
        c.send(bind(ddm, "wl_data_device_manager", ddm_v, 6))?;
        c.send(msg(4, 0, &Args::default().u(7).0))?; // create_surface
        c.send(msg(6, 0, &Args::default().u(8).0))?; // create_data_source
        for m in ["text/uri-list", "text/plain;charset=utf-8", "text/plain"] { c.send(msg(8, 0, &Args::default().s(m).0))?; }
        if ddm_v >= 3 { c.send(msg(8, 2, &Args::default().u(1).0))?; } // set_actions(copy)
        c.send(msg(6, 1, &Args::default().u(9).u(5).0))?; // get_data_device(seat)
        c.send(msg(9, 0, &Args::default().u(8).u(7).u(0).u(0).0))?; // start_drag(source, origin, no icon, serial)
        let (uris, plain) = (uri_list(paths), plain_list(paths));
        loop {
            let (obj, op, a) = c.next()?;
            match (obj, op) {
                (8, 1) => { // send(mime, fd)
                    let Some(fd) = c.fds.pop_front() else { continue };
                    // SAFETY: the fd came to us with this event (SCM_RIGHTS); File owns and closes it.
                    let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
                    let mime = string(&a, 0).map(|s| s.0).unwrap_or_default();
                    let _ = f.write_all(if mime == "text/uri-list" { uris.as_bytes() } else { plain.as_bytes() });
                }
                (8, 2) | (8, 4) => return Ok(()), // cancelled, dnd_finished
                (1, 0) => return Err(format!("compositor error: {}", string(&a, 8).map(|s| s.0).unwrap_or_default())),
                _ => { for fd in c.fds.drain(..) { unsafe { libc::close(fd); } } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn uri_list_escapes_what_an_address_cannot_hold() {
        let l = uri_list(&[PathBuf::from("/home/a/My Boards/main #2.kicad_pcb"), PathBuf::from("/tmp/ünï.step")]);
        assert_eq!(l, "file:///home/a/My%20Boards/main%20%232.kicad_pcb\r\nfile:///tmp/%C3%BCn%C3%AF.step\r\n");
        assert_eq!(plain_list(&[PathBuf::from("/a b"), PathBuf::from("/c")]), "/a b\n/c");
    }
    #[cfg(target_os = "linux")]
    #[test] fn wayland_requests_are_framed_and_strings_padded() {
        let m = wl::msg(8, 0, &wl::Args::default().s("text/uri-list").0);
        // header 8, length 4, 14 bytes with NUL padded to 16
        assert_eq!(m.len(), 28);
        assert_eq!(u32::from_ne_bytes(m[4..8].try_into().unwrap()), (28 << 16) | 0);
        assert_eq!(u32::from_ne_bytes(m[8..12].try_into().unwrap()), 14);
        assert_eq!(&m[12..25], b"text/uri-list");
        assert!(m[25..28].iter().all(|&b| b == 0));
        assert_eq!(wl::string(&m[8..], 0), Some(("text/uri-list".to_string(), 20)));
        let start = wl::msg(9, 0, &wl::Args::default().u(8).u(7).u(0).u(0).0);
        assert_eq!(start.len(), 24);
    }
}
