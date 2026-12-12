//! XDND copy source for the Linux X11 desktop. A short-lived connection owns
//! the selection while the GPUI event loop keeps handling the original gesture.
use std::{error::Error, os::unix::ffi::OsStrExt, path::Path, time::{Duration, Instant}};
use x11rb::{connection::Connection, protocol::{Event, xproto::*}, wrapper::ConnectionExt as _, CURRENT_TIME, NONE};

x11rb::atom_manager! {
    Atoms: AtomCookies {
        XdndAware, XdndSelection, XdndEnter, XdndLeave, XdndPosition,
        XdndStatus, XdndDrop, XdndFinished, XdndActionCopy,
        TARGETS, uri: b"text/uri-list", plain: b"text/plain", utf8: b"text/plain;charset=utf-8", UTF8_STRING,
    }
}

fn uri(path: &Path) -> Vec<u8> {
    use std::fmt::Write;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) { out.push(b as char); }
        else { write!(out, "%{b:02X}").unwrap(); }
    }
    out.push_str("\r\n");
    out.into_bytes()
}

pub fn drag(path: &Path, origin: Window) -> Result<(), Box<dyn Error>> {
    send_drag(uri(path), path.as_os_str().as_bytes(), origin)
}

pub fn web(url: &str, origin: Window) -> Result<(), Box<dyn Error>> {
    if !url.starts_with("https://") && !url.starts_with("http://") || url.chars().any(char::is_control) {
        return Err("unsupported URL".into()) // i18n-ok: internal protocol error
    }
    send_drag(format!("{url}\r\n").into_bytes(),url.as_bytes(),origin)
}

fn send_drag(payload: Vec<u8>, text: &[u8], origin: Window) -> Result<(), Box<dyn Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let atoms = Atoms::new(&conn)?.reply()?;
    let source = conn.generate_id()?;
    conn.create_window(0, source, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &Default::default())?.check()?;
    conn.set_selection_owner(source, atoms.XdndSelection, CURRENT_TIME)?.check()?;
    let send = |window: Window, kind: Atom, data: [u32;5]| -> Result<(), Box<dyn Error>> {
        conn.send_event(false, window, EventMask::NO_EVENT, ClientMessageEvent::new(32, window, kind, data))?;
        conn.flush()?;
        Ok(())
    };
    let mut target = NONE;
    let mut accepted = false;
    let mut last_position = None;
    let mut finish_deadline = None;
    let gesture_deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < finish_deadline.unwrap_or(gesture_deadline) {
        while let Some(event) = conn.poll_for_event()? {
            match event {
                Event::ClientMessage(m) if m.window == source && m.data.as_data32()[0] == target => {
                    if m.type_ == atoms.XdndFinished && finish_deadline.is_some() { return Ok(()); }
                    if m.type_ == atoms.XdndStatus { accepted = m.data.as_data32()[1] & 1 != 0; }
                }
                Event::SelectionClear(_) => return Ok(()),
                Event::SelectionRequest(r) if r.selection == atoms.XdndSelection => {
                    let mut prop = if r.property == NONE { r.target } else { r.property };
                    if r.target == atoms.uri {
                        conn.change_property8(PropMode::REPLACE, r.requestor, prop, atoms.uri, &payload)?;
                    } else if [atoms.plain, atoms.utf8, atoms.UTF8_STRING].contains(&r.target) {
                        conn.change_property8(PropMode::REPLACE, r.requestor, prop, r.target, text)?;
                    } else if r.target == atoms.TARGETS {
                        conn.change_property32(PropMode::REPLACE, r.requestor, prop, AtomEnum::ATOM, &[atoms.uri, atoms.utf8, atoms.plain, atoms.UTF8_STRING, atoms.TARGETS])?;
                    } else { prop = NONE; }
                    let reply = SelectionNotifyEvent { response_type: SELECTION_NOTIFY_EVENT, sequence: 0,
                        time: r.time, requestor: r.requestor, selection: r.selection, target: r.target, property: prop };
                    conn.send_event(false, r.requestor, EventMask::NO_EVENT, reply)?;
                    conn.flush()?;
                }
                _ => {}
            }
        }
        if finish_deadline.is_none() {
            let pointer = conn.query_pointer(root)?.reply()?;
            let mut child = pointer.child;
            let mut destination = NONE;
            let mut version = 0;
            while child != NONE {
                if child == origin { destination = NONE; break; }
                let property = conn.get_property(false, child, atoms.XdndAware, AtomEnum::ATOM, 0, 1)?.reply()?;
                if let Some(v) = property.value32().and_then(|mut values| values.next()) {
                    if v >= 3 { destination = child; version = v.min(5); }
                }
                child = conn.query_pointer(child)?.reply()?.child;
            }
            if destination != target {
                if target != NONE { send(target, atoms.XdndLeave, [source,0,0,0,0])?; }
                target = destination;
                accepted = false;
                last_position = None;
                if target != NONE { send(target, atoms.XdndEnter, [source,version << 24,atoms.uri,atoms.utf8,atoms.plain])?; }
            }
            let xy = (u32::from(pointer.root_x as u16) << 16) | u32::from(pointer.root_y as u16);
            if target != NONE && last_position != Some(xy) {
                send(target, atoms.XdndPosition, [source,0,xy,CURRENT_TIME,atoms.XdndActionCopy])?;
                last_position = Some(xy);
            }
            if !pointer.mask.contains(KeyButMask::BUTTON1) {
                if target == NONE { return Ok(()); }
                if !accepted { send(target, atoms.XdndLeave, [source,0,0,0,0])?; return Ok(()); }
                send(target, atoms.XdndDrop, [source,0,CURRENT_TIME,0,0])?;
                finish_deadline = Some(Instant::now() + Duration::from_secs(5));
            }
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_drag_has_exactly_one_uri_even_with_newlines() {
        assert_eq!(uri(Path::new("/a b/é#\n")), b"file:///a%20b/%C3%A9%23%0A\r\n");
        assert!(web("https://example.test\nfile:///tmp/x", 0).is_err());
    }
    #[test]
    #[ignore = "run with test/files/xdnd-receive.py inside Xvfb"]
    fn gtk_drop() {
        let path = std::env::var_os("BP_XDND_FIXTURE").expect("fixture path");
        if let Ok(url) = std::env::var("BP_XDND_TEST_WEB") {
            super::web(&url,0).unwrap();
        } else {
            super::drag(std::path::Path::new(&path), 0).unwrap();
        }
    }
}
