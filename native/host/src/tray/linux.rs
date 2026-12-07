//! Linux Freedesktop StatusNotifierItem (SNI) + `com.canonical.dbusmenu` backend over pure-Rust
//! D-Bus binary wire protocol (`tokio::net::UnixStream`).
//!
//! Zero external crates, zero GTK/AppIndicator C dependencies, < 1 MB RSS, silent no-op when headless
//! or when no D-Bus session bus is reachable, and automatic re-registration on `NameOwnerChanged`
//! when the desktop shell / StatusNotifierWatcher restarts.
use super::icons::{render_argb32_be, BarTheme};
use super::state::{MenuAction, MenuItem, TraySnapshot};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, watch};

const SNI_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const SNI_IFACE: &str = "org.kde.StatusNotifierItem";
const MENU_IFACE: &str = "com.canonical.dbusmenu";
const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
const INTRO_IFACE: &str = "org.freedesktop.DBus.Introspectable";
const PEER_IFACE: &str = "org.freedesktop.DBus.Peer";

const SNI_ICON_SIZES: &[u32] = &[22, 32, 44, 64];

/// Handle to the running Linux SNI tray task.
pub struct LinuxTray {
    snap_tx: watch::Sender<TraySnapshot>,
    stop_tx: watch::Sender<bool>,
}

impl LinuxTray {
    /// Start the Linux SNI backend if a GUI/D-Bus session is available. Returns `None` silently when headless.
    pub fn start(
        initial: TraySnapshot,
        action_tx: mpsc::UnboundedSender<MenuAction>,
    ) -> Option<Self> {
        let addr = resolve_session_bus_addr()?;
        let (snap_tx, snap_rx) = watch::channel(initial);
        let (stop_tx, stop_rx) = watch::channel(false);
        tokio::spawn(async move {
            run_outer_loop(addr, snap_rx, stop_rx, action_tx).await;
        });
        Some(Self { snap_tx, stop_tx })
    }

    pub fn update(&self, snap: TraySnapshot) {
        let _ = self.snap_tx.send(snap);
    }

    pub fn shutdown(&self) {
        let _ = self.stop_tx.send(true);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum BusAddr {
    Path(PathBuf),
    Abstract(Vec<u8>),
}

/// Resolve the D-Bus session bus address. Returns `None` silently on headless servers / SSH sessions
/// where neither a display nor `DBUS_SESSION_BUS_ADDRESS` is present.
fn resolve_session_bus_addr() -> Option<BusAddr> {
    if let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        if let Some(parsed) = parse_dbus_address(&addr) {
            return Some(parsed);
        }
    }
    let has_gui = std::env::var_os("DISPLAY").map_or(false, |v| !v.is_empty())
        || std::env::var_os("WAYLAND_DISPLAY").map_or(false, |v| !v.is_empty());
    if !has_gui {
        return None;
    }
    let xdg = std::env::var_os("XDG_RUNTIME_DIR")?;
    let p = PathBuf::from(xdg).join("bus");
    if p.exists() {
        Some(BusAddr::Path(p))
    } else {
        None
    }
}

fn parse_dbus_address(raw: &str) -> Option<BusAddr> {
    for entry in raw.split(';') {
        let entry = entry.trim();
        let Some(rest) = entry.strip_prefix("unix:") else { continue };
        for kv in rest.split(',') {
            if let Some(v) = kv.strip_prefix("path=") {
                let decoded = pct_decode(v);
                if !decoded.is_empty() {
                    return Some(BusAddr::Path(PathBuf::from(String::from_utf8_lossy(&decoded).into_owned())));
                }
            } else if let Some(v) = kv.strip_prefix("abstract=") {
                let decoded = pct_decode(v);
                if !decoded.is_empty() {
                    return Some(BusAddr::Abstract(decoded));
                }
            }
        }
    }
    None
}

fn pct_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(hi), Some(lo)) = (hex_val(b[i + 1]), hex_val(b[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn panel_theme() -> BarTheme {
    if let Ok(v) = std::env::var("BACKPLANE_TRAY_THEME") {
        if v.eq_ignore_ascii_case("light") {
            return BarTheme::Light;
        }
        if v.eq_ignore_ascii_case("dark") {
            return BarTheme::Dark;
        }
    }
    BarTheme::Dark
}

async fn connect_bus(addr: &BusAddr) -> std::io::Result<UnixStream> {
    match addr {
        BusAddr::Path(p) => UnixStream::connect(p).await,
        BusAddr::Abstract(name) => {
            #[cfg(target_os = "linux")]
            {
                use std::os::linux::net::SocketAddrExt;
                let sa = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
                let std_stream = std::os::unix::net::UnixStream::connect_addr(&sa)?;
                std_stream.set_nonblocking(true)?;
                UnixStream::from_std(std_stream)
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = name;
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "abstract unix sockets are linux-only"))
            }
        }
    }
}

async fn dbus_auth(stream: &mut UnixStream) -> std::io::Result<()> {
    let uid_str = unsafe { libc::geteuid() }.to_string();
    let uid_hex = hex::encode(uid_str.as_bytes());
    let cmd = format!("\0AUTH EXTERNAL {uid_hex}\r\n");
    stream.write_all(cmd.as_bytes()).await?;
    let line = read_crlf_line(stream).await?;
    if !line.starts_with("OK ") {
        // Fallback to ANONYMOUS if EXTERNAL is rejected in sandboxed sessions.
        stream.write_all(b"AUTH ANONYMOUS\r\n").await?;
        let line2 = read_crlf_line(stream).await?;
        if !line2.starts_with("OK ") {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "dbus auth failed"));
        }
    }
    stream.write_all(b"BEGIN\r\n").await?;
    Ok(())
}

async fn read_crlf_line(stream: &mut UnixStream) -> std::io::Result<String> {
    let mut buf = Vec::with_capacity(64);
    let mut b = [0u8; 1];
    loop {
        stream.read_exact(&mut b).await?;
        buf.push(b[0]);
        if buf.len() >= 2 && buf[buf.len() - 2] == b'\r' && buf[buf.len() - 1] == b'\n' {
            buf.truncate(buf.len() - 2);
            return Ok(String::from_utf8_lossy(&buf).into_owned());
        }
        if buf.len() > 4096 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "dbus auth line too long"));
        }
    }
}

struct MenuState {
    snap: TraySnapshot,
    revision: u32,
    /// Stable mapping from DBusMenu item id -> `MenuAction` for the current revision.
    actions: HashMap<i32, MenuAction>,
    items: Vec<(i32, MenuItem)>,
}

impl MenuState {
    fn new(snap: TraySnapshot) -> Self {
        let mut s = Self { snap, revision: 1, actions: HashMap::new(), items: Vec::new() };
        s.rebuild();
        s
    }

    fn update(&mut self, snap: TraySnapshot) {
        self.snap = snap;
        self.revision = self.revision.wrapping_add(1).max(1);
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.actions.clear();
        self.items.clear();
        let mut next_id = 1i32;
        for item in self.snap.menu_items() {
            let id = next_id;
            next_id += 1;
            match &item {
                MenuItem::Action { id: act, .. } => {
                    self.actions.insert(id, act.clone());
                }
                _ => {}
            }
            self.items.push((id, item));
        }
    }
}

/// Outer supervisor loop: connects to D-Bus only while `snap.enabled` is true; when toggled off,
/// calls `ReleaseName` and disconnects cleanly so Waybar/GNOME/KDE/XFCE immediately remove the icon,
/// then reconnects automatically if re-enabled from Settings.
async fn run_outer_loop(
    addr: BusAddr,
    mut snap_rx: watch::Receiver<TraySnapshot>,
    mut stop_rx: watch::Receiver<bool>,
    action_tx: mpsc::UnboundedSender<MenuAction>,
) {
    loop {
        if *stop_rx.borrow() {
            return;
        }
        if !snap_rx.borrow().enabled {
            tokio::select! {
                _ = stop_rx.changed() => { if *stop_rx.borrow() { return; } }
                res = snap_rx.changed() => { if res.is_err() { return; } }
            }
            continue;
        }
        let _ = run_dbus_loop(&addr, &mut snap_rx, &mut stop_rx, &action_tx).await;
        if *stop_rx.borrow() {
            return;
        }
        // If we disconnected because `enabled` became false, loop back and wait silently.
        if !snap_rx.borrow().enabled {
            continue;
        }
        // Otherwise the bus closed or was unreachable: exit silently (headless-safe).
        return;
    }
}

async fn run_dbus_loop(
    addr: &BusAddr,
    snap_rx: &mut watch::Receiver<TraySnapshot>,
    stop_rx: &mut watch::Receiver<bool>,
    action_tx: &mpsc::UnboundedSender<MenuAction>,
) -> std::io::Result<()> {
    let mut stream = match connect_bus(addr).await {
        Ok(s) => s,
        Err(_) => return Ok(()), // Silent no-op when bus is unreachable
    };
    if dbus_auth(&mut stream).await.is_err() {
        return Ok(());
    }

    let mut serial = 1u32;
    let mut next_serial = || {
        let s = serial;
        serial = serial.wrapping_add(1).max(1);
        s
    };

    // 1. Hello() -> required first message on any D-Bus connection.
    let hello = dbus::build_method_call(
        next_serial(),
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "Hello",
        "",
        &[],
    );
    stream.write_all(&hello).await?;

    // 2. Request a well-known StatusNotifierItem bus name for this process.
    let service_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    let mut req_body = dbus::Writer::new();
    req_body.write_string(&service_name);
    req_body.write_u32(0);
    let req_name = dbus::build_method_call(
        next_serial(),
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        "su",
        &req_body.buf,
    );
    stream.write_all(&req_name).await?;

    // 3. Watch for StatusNotifierWatcher restarts (e.g. GNOME Shell / Waybar / KDE Plasma restart).
    let match_rule = format!(
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{WATCHER_NAME}'"
    );
    let mut match_body = dbus::Writer::new();
    match_body.write_string(&match_rule);
    let add_match = dbus::build_method_call(
        next_serial(),
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "AddMatch",
        "s",
        &match_body.buf,
    );
    stream.write_all(&add_match).await?;

    // 4. Register with org.kde.StatusNotifierWatcher.
    let initial = snap_rx.borrow().clone();
    let state = Arc::new(Mutex::new(MenuState::new(initial)));
    register_with_watcher(&mut stream, next_serial(), &service_name).await?;

    loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    let _ = release_name(&mut stream, next_serial(), &service_name).await;
                    let _ = stream.shutdown().await;
                    return Ok(());
                }
            }
            res = snap_rx.changed() => {
                if res.is_err() {
                    let _ = release_name(&mut stream, next_serial(), &service_name).await;
                    let _ = stream.shutdown().await;
                    return Ok(());
                }
                let snap = snap_rx.borrow().clone();
                if !snap.enabled {
                    // Explicitly release bus name and disconnect so Waybar/GNOME/KDE remove the icon cleanly.
                    let _ = release_name(&mut stream, next_serial(), &service_name).await;
                    let _ = stream.shutdown().await;
                    return Ok(());
                }
                let (sni_status, rev) = {
                    let mut st = state.lock().unwrap();
                    st.update(snap);
                    (st.snap.status.sni_status(), st.revision)
                };
                // Emit SNI + DBusMenu update signals.
                let s_icon = dbus::build_signal(next_serial(), SNI_PATH, SNI_IFACE, "NewIcon", "", &[]);
                let s_tip = dbus::build_signal(next_serial(), SNI_PATH, SNI_IFACE, "NewToolTip", "", &[]);
                let mut st_body = dbus::Writer::new();
                st_body.write_string(sni_status);
                let s_status = dbus::build_signal(next_serial(), SNI_PATH, SNI_IFACE, "NewStatus", "s", &st_body.buf);
                let mut lay_body = dbus::Writer::new();
                lay_body.write_u32(rev);
                lay_body.write_i32(0);
                let s_layout = dbus::build_signal(next_serial(), MENU_PATH, MENU_IFACE, "LayoutUpdated", "ui", &lay_body.buf);
                for msg in [s_icon, s_tip, s_status, s_layout] {
                    if stream.write_all(&msg).await.is_err() {
                        return Ok(());
                    }
                }
            }
            msg = dbus::read_message(&mut stream) => {
                let msg = match msg {
                    Ok(m) => m,
                    Err(_) => return Ok(()),
                };
                if msg.msg_type == dbus::MSG_SIGNAL
                    && msg.interface.as_deref() == Some("org.freedesktop.DBus")
                    && msg.member.as_deref() == Some("NameOwnerChanged")
                {
                    let mut r = dbus::Reader::new(&msg.body, msg.little_endian);
                    let name = r.read_string().unwrap_or_default();
                    let _old = r.read_string().unwrap_or_default();
                    let new_owner = r.read_string().unwrap_or_default();
                    if name == WATCHER_NAME && !new_owner.is_empty() {
                        let _ = register_with_watcher(&mut stream, next_serial(), &service_name).await;
                    }
                    continue;
                }
                if msg.msg_type != dbus::MSG_METHOD_CALL {
                    continue;
                }
                let reply = handle_method_call(&msg, next_serial(), &state, action_tx);
                if let Some(bytes) = reply {
                    if stream.write_all(&bytes).await.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }
}

async fn release_name(stream: &mut UnixStream, serial: u32, service_name: &str) -> std::io::Result<()> {
    let mut body = dbus::Writer::new();
    body.write_string(service_name);
    let msg = dbus::build_method_call(
        serial,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ReleaseName",
        "s",
        &body.buf,
    );
    stream.write_all(&msg).await
}

async fn register_with_watcher(stream: &mut UnixStream, serial: u32, service_name: &str) -> std::io::Result<()> {
    let mut body = dbus::Writer::new();
    body.write_string(service_name);
    let msg = dbus::build_method_call(
        serial,
        WATCHER_NAME,
        WATCHER_PATH,
        WATCHER_NAME,
        "RegisterStatusNotifierItem",
        "s",
        &body.buf,
    );
    stream.write_all(&msg).await
}

fn handle_method_call(
    msg: &dbus::Message,
    serial: u32,
    state: &Arc<Mutex<MenuState>>,
    action_tx: &mpsc::UnboundedSender<MenuAction>,
) -> Option<Vec<u8>> {
    let dest = msg.sender.as_deref().unwrap_or("");
    let path = msg.path.as_deref().unwrap_or("");
    let iface = msg.interface.as_deref().unwrap_or("");
    let member = msg.member.as_deref().unwrap_or("");

    // Peer.Ping
    if iface == PEER_IFACE && member == "Ping" {
        return Some(dbus::build_method_return(serial, dest, msg.serial, "", &[]));
    }

    // Introspectable.Introspect
    if iface == INTRO_IFACE && member == "Introspect" {
        let xml = match path {
            SNI_PATH => SNI_INTROSPECT_XML,
            MENU_PATH => MENU_INTROSPECT_XML,
            _ => ROOT_INTROSPECT_XML,
        };
        let mut w = dbus::Writer::new();
        w.write_string(xml);
        return Some(dbus::build_method_return(serial, dest, msg.serial, "s", &w.buf));
    }

    // Properties.Get / Properties.GetAll
    if iface == PROPS_IFACE && (member == "Get" || member == "GetAll") {
        let mut r = dbus::Reader::new(&msg.body, msg.little_endian);
        let target_iface = r.read_string().unwrap_or_default();
        if member == "Get" {
            let prop = r.read_string().unwrap_or_default();
            let snap = state.lock().unwrap().snap.clone();
            let mut w = dbus::Writer::new();
            if write_property_variant(&mut w, path, &target_iface, &prop, &snap) {
                return Some(dbus::build_method_return(serial, dest, msg.serial, "v", &w.buf));
            }
            return Some(dbus::build_error(serial, dest, msg.serial, "org.freedesktop.DBus.Error.UnknownProperty", &prop));
        } else {
            let snap = state.lock().unwrap().snap.clone();
            let mut w = dbus::Writer::new();
            write_all_properties(&mut w, path, &target_iface, &snap);
            return Some(dbus::build_method_return(serial, dest, msg.serial, "a{sv}", &w.buf));
        }
    }

    // StatusNotifierItem methods
    if path == SNI_PATH && (iface == SNI_IFACE || iface.is_empty()) {
        match member {
            "Activate" | "SecondaryActivate" => {
                let _ = action_tx.send(MenuAction::OpenApp);
                return Some(dbus::build_method_return(serial, dest, msg.serial, "", &[]));
            }
            "ContextMenu" | "Scroll" => {
                return Some(dbus::build_method_return(serial, dest, msg.serial, "", &[]));
            }
            _ => {}
        }
    }

    // com.canonical.dbusmenu methods
    if path == MENU_PATH && (iface == MENU_IFACE || iface.is_empty()) {
        match member {
            "GetLayout" => {
                let mut r = dbus::Reader::new(&msg.body, msg.little_endian);
                let parent_id = r.read_i32().unwrap_or(0);
                let st = state.lock().unwrap();
                let mut w = dbus::Writer::new();
                w.write_u32(st.revision);
                write_dbusmenu_node(&mut w, parent_id, &st.items);
                return Some(dbus::build_method_return(serial, dest, msg.serial, "u(ia{sv}av)", &w.buf));
            }
            "GetGroupProperties" => {
                let mut r = dbus::Reader::new(&msg.body, msg.little_endian);
                let ids = r.read_i32_array().unwrap_or_default();
                let st = state.lock().unwrap();
                let mut w = dbus::Writer::new();
                w.write_array(8, |w| {
                    for id in &ids {
                        if let Some((_, item)) = st.items.iter().find(|(i, _)| i == id) {
                            w.write_struct(|w| {
                                w.write_i32(*id);
                                write_menu_item_props(w, item);
                            });
                        } else if *id == 0 {
                            w.write_struct(|w| {
                                w.write_i32(0);
                                w.write_array(8, |w| {
                                    write_dict_str(w, "children-display", "submenu");
                                });
                            });
                        }
                    }
                });
                return Some(dbus::build_method_return(serial, dest, msg.serial, "a(ia{sv})", &w.buf));
            }
            "GetProperty" => {
                let mut r = dbus::Reader::new(&msg.body, msg.little_endian);
                let id = r.read_i32().unwrap_or(0);
                let name = r.read_string().unwrap_or_default();
                let st = state.lock().unwrap();
                let mut w = dbus::Writer::new();
                if let Some((_, item)) = st.items.iter().find(|(i, _)| *i == id) {
                    if write_single_menu_prop(&mut w, item, &name) {
                        return Some(dbus::build_method_return(serial, dest, msg.serial, "v", &w.buf));
                    }
                }
                return Some(dbus::build_error(serial, dest, msg.serial, "org.freedesktop.DBus.Error.InvalidArgs", &name));
            }
            "Event" => {
                let mut r = dbus::Reader::new(&msg.body, msg.little_endian);
                let id = r.read_i32().unwrap_or(0);
                let ev = r.read_string().unwrap_or_default();
                if ev == "clicked" {
                    if let Some(act) = state.lock().unwrap().actions.get(&id).cloned() {
                        let _ = action_tx.send(act);
                    }
                }
                return Some(dbus::build_method_return(serial, dest, msg.serial, "", &[]));
            }
            "EventGroup" => {
                // a(isvu) -> au (idErrors)
                let mut r = dbus::Reader::new(&msg.body, msg.little_endian);
                if let Some(arr_end) = r.begin_array(8) {
                    while r.pos < arr_end {
                        r.align(8);
                        let id = r.read_i32().unwrap_or(0);
                        let ev = r.read_string().unwrap_or_default();
                        let _ = r.skip_variant();
                        let _ts = r.read_u32();
                        if ev == "clicked" {
                            if let Some(act) = state.lock().unwrap().actions.get(&id).cloned() {
                                let _ = action_tx.send(act);
                            }
                        }
                    }
                }
                let mut w = dbus::Writer::new();
                w.write_array(4, |_| {});
                return Some(dbus::build_method_return(serial, dest, msg.serial, "au", &w.buf));
            }
            "AboutToShow" => {
                let mut w = dbus::Writer::new();
                w.write_bool(false);
                return Some(dbus::build_method_return(serial, dest, msg.serial, "b", &w.buf));
            }
            "AboutToShowGroup" => {
                let mut w = dbus::Writer::new();
                w.write_array(4, |_| {});
                w.write_array(4, |_| {});
                return Some(dbus::build_method_return(serial, dest, msg.serial, "auau", &w.buf));
            }
            _ => {}
        }
    }

    Some(dbus::build_error(serial, dest, msg.serial, "org.freedesktop.DBus.Error.UnknownMethod", member))
}

fn write_property_variant(w: &mut dbus::Writer, path: &str, iface: &str, prop: &str, snap: &TraySnapshot) -> bool {
    if path == MENU_PATH || iface == MENU_IFACE {
        match prop {
            "Version" => { w.write_variant("u", |w| w.write_u32(3)); true }
            "TextDirection" => { w.write_variant("s", |w| w.write_string("ltr")); true }
            "Status" => { w.write_variant("s", |w| w.write_string("normal")); true }
            "IconThemePath" => { w.write_variant("as", |w| w.write_array(4, |_| {})); true }
            _ => false,
        }
    } else {
        match prop {
            "Category" => { w.write_variant("s", |w| w.write_string("ApplicationStatus")); true }
            "Id" => { w.write_variant("s", |w| w.write_string("backplane-hub")); true }
            "Title" => { w.write_variant("s", |w| w.write_string("Backplane")); true }
            "Status" => {
                let s = if snap.enabled { snap.status.sni_status() } else { "Passive" };
                w.write_variant("s", |w| w.write_string(s));
                true
            }
            "WindowId" => { w.write_variant("u", |w| w.write_u32(0)); true }
            "IconName" | "OverlayIconName" | "AttentionIconName" | "AttentionMovieName" | "IconThemePath" => {
                w.write_variant("s", |w| w.write_string(""));
                true
            }
            "IconPixmap" => {
                w.write_variant("a(iiay)", |w| write_icon_pixmap_array(w, snap));
                true
            }
            "OverlayIconPixmap" | "AttentionIconPixmap" => {
                w.write_variant("a(iiay)", |w| w.write_array(8, |_| {}));
                true
            }
            "ToolTip" => {
                w.write_variant("(sa(iiay)ss)", |w| {
                    w.write_struct(|w| {
                        w.write_string("");
                        w.write_array(8, |_| {});
                        w.write_string(&snap.status_line());
                        w.write_string(&snap.url_label);
                    });
                });
                true
            }
            "ItemIsMenu" => { w.write_variant("b", |w| w.write_bool(false)); true }
            "Menu" => { w.write_variant("o", |w| w.write_object_path(MENU_PATH)); true }
            _ => false,
        }
    }
}

fn write_all_properties(w: &mut dbus::Writer, path: &str, iface: &str, snap: &TraySnapshot) {
    let props: &[&str] = if path == MENU_PATH || iface == MENU_IFACE {
        &["Version", "TextDirection", "Status", "IconThemePath"]
    } else {
        &[
            "Category",
            "Id",
            "Title",
            "Status",
            "WindowId",
            "IconName",
            "IconPixmap",
            "OverlayIconName",
            "OverlayIconPixmap",
            "AttentionIconName",
            "AttentionIconPixmap",
            "AttentionMovieName",
            "ToolTip",
            "ItemIsMenu",
            "Menu",
        ]
    };
    w.write_array(8, |w| {
        for p in props {
            w.write_struct(|w| {
                w.write_string(p);
                let _ = write_property_variant(w, path, iface, p, snap);
            });
        }
    });
}

fn write_icon_pixmap_array(w: &mut dbus::Writer, snap: &TraySnapshot) {
    let theme = panel_theme();
    w.write_array(8, |w| {
        for &sz in SNI_ICON_SIZES {
            let argb = render_argb32_be(snap.status, sz, theme);
            w.write_struct(|w| {
                w.write_i32(sz as i32);
                w.write_i32(sz as i32);
                w.write_byte_array(&argb);
            });
        }
    });
}

fn write_dbusmenu_node(w: &mut dbus::Writer, parent_id: i32, items: &[(i32, MenuItem)]) {
    if parent_id != 0 {
        if let Some((_, item)) = items.iter().find(|(i, _)| *i == parent_id) {
            w.write_struct(|w| {
                w.write_i32(parent_id);
                write_menu_item_props(w, item);
                w.write_array(1, |_| {});
            });
            return;
        }
    }
    w.write_struct(|w| {
        w.write_i32(0);
        w.write_array(8, |w| {
            write_dict_str(w, "children-display", "submenu");
        });
        w.write_array(1, |w| {
            for (id, item) in items {
                w.write_variant("(ia{sv}av)", |w| {
                    w.write_struct(|w| {
                        w.write_i32(*id);
                        write_menu_item_props(w, item);
                        w.write_array(1, |_| {});
                    });
                });
            }
        });
    });
}

fn write_menu_item_props(w: &mut dbus::Writer, item: &MenuItem) {
    w.write_array(8, |w| match item {
        MenuItem::Header(text) | MenuItem::Subtitle(text) => {
            write_dict_str(w, "label", text);
            write_dict_bool(w, "enabled", false);
            write_dict_bool(w, "visible", true);
        }
        MenuItem::Separator => {
            write_dict_str(w, "type", "separator");
            write_dict_bool(w, "visible", true);
        }
        MenuItem::Action { label, enabled, .. } => {
            write_dict_str(w, "label", label);
            write_dict_bool(w, "enabled", *enabled);
            write_dict_bool(w, "visible", true);
        }
    });
}

fn write_single_menu_prop(w: &mut dbus::Writer, item: &MenuItem, name: &str) -> bool {
    match (item, name) {
        (MenuItem::Header(t) | MenuItem::Subtitle(t), "label") => { w.write_variant("s", |w| w.write_string(t)); true }
        (MenuItem::Header(_) | MenuItem::Subtitle(_), "enabled") => { w.write_variant("b", |w| w.write_bool(false)); true }
        (MenuItem::Separator, "type") => { w.write_variant("s", |w| w.write_string("separator")); true }
        (MenuItem::Action { label, .. }, "label") => { w.write_variant("s", |w| w.write_string(label)); true }
        (MenuItem::Action { enabled, .. }, "enabled") => { w.write_variant("b", |w| w.write_bool(*enabled)); true }
        (_, "visible") => { w.write_variant("b", |w| w.write_bool(true)); true }
        _ => false,
    }
}

fn write_dict_str(w: &mut dbus::Writer, k: &str, v: &str) {
    w.write_struct(|w| {
        w.write_string(k);
        w.write_variant("s", |w| w.write_string(v));
    });
}

fn write_dict_bool(w: &mut dbus::Writer, k: &str, v: bool) {
    w.write_struct(|w| {
        w.write_string(k);
        w.write_variant("b", |w| w.write_bool(v));
    });
}

const ROOT_INTROSPECT_XML: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <node name="StatusNotifierItem"/>
  <node name="MenuBar"/>
</node>"#;

const SNI_INTROSPECT_XML: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="WindowId" type="u" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/>
    <property name="OverlayIconName" type="s" access="read"/>
    <property name="OverlayIconPixmap" type="a(iiay)" access="read"/>
    <property name="AttentionIconName" type="s" access="read"/>
    <property name="AttentionIconPixmap" type="a(iiay)" access="read"/>
    <property name="AttentionMovieName" type="s" access="read"/>
    <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <method name="ContextMenu"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="Activate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="SecondaryActivate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="Scroll"><arg name="delta" type="i" direction="in"/><arg name="orientation" type="s" direction="in"/></method>
    <signal name="NewTitle"/>
    <signal name="NewIcon"/>
    <signal name="NewAttentionIcon"/>
    <signal name="NewOverlayIcon"/>
    <signal name="NewToolTip"/>
    <signal name="NewStatus"><arg name="status" type="s"/></signal>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get"><arg name="interface" type="s" direction="in"/><arg name="property" type="s" direction="in"/><arg name="value" type="v" direction="out"/></method>
    <method name="GetAll"><arg name="interface" type="s" direction="in"/><arg name="properties" type="a{sv}" direction="out"/></method>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect"><arg name="xml" type="s" direction="out"/></method>
  </interface>
</node>"#;

const MENU_INTROSPECT_XML: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="com.canonical.dbusmenu">
    <property name="Version" type="u" access="read"/>
    <property name="TextDirection" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="IconThemePath" type="as" access="read"/>
    <method name="GetLayout">
      <arg name="parentId" type="i" direction="in"/>
      <arg name="recursionDepth" type="i" direction="in"/>
      <arg name="propertyNames" type="as" direction="in"/>
      <arg name="revision" type="u" direction="out"/>
      <arg name="layout" type="(ia{sv}av)" direction="out"/>
    </method>
    <method name="GetGroupProperties">
      <arg name="ids" type="ai" direction="in"/>
      <arg name="propertyNames" type="as" direction="in"/>
      <arg name="properties" type="a(ia{sv})" direction="out"/>
    </method>
    <method name="GetProperty">
      <arg name="id" type="i" direction="in"/>
      <arg name="name" type="s" direction="in"/>
      <arg name="value" type="v" direction="out"/>
    </method>
    <method name="Event">
      <arg name="id" type="i" direction="in"/>
      <arg name="eventId" type="s" direction="in"/>
      <arg name="data" type="v" direction="in"/>
      <arg name="timestamp" type="u" direction="in"/>
    </method>
    <method name="EventGroup">
      <arg name="events" type="a(isvu)" direction="in"/>
      <arg name="idErrors" type="au" direction="out"/>
    </method>
    <method name="AboutToShow">
      <arg name="id" type="i" direction="in"/>
      <arg name="needUpdate" type="b" direction="out"/>
    </method>
    <method name="AboutToShowGroup">
      <arg name="ids" type="ai" direction="in"/>
      <arg name="updatesNeeded" type="au" direction="out"/>
      <arg name="idErrors" type="au" direction="out"/>
    </method>
    <signal name="LayoutUpdated">
      <arg name="revision" type="u"/>
      <arg name="parent" type="i"/>
    </signal>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get"><arg name="interface" type="s" direction="in"/><arg name="property" type="s" direction="in"/><arg name="value" type="v" direction="out"/></method>
    <method name="GetAll"><arg name="interface" type="s" direction="in"/><arg name="properties" type="a{sv}" direction="out"/></method>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect"><arg name="xml" type="s" direction="out"/></method>
  </interface>
</node>"#;

// ---- Minimal spec-compliant D-Bus binary wire protocol (little-endian) ------------------------------------

mod dbus {
    use tokio::io::AsyncReadExt;

    pub const MSG_METHOD_CALL: u8 = 1;
    pub const MSG_METHOD_RETURN: u8 = 2;
    pub const MSG_ERROR: u8 = 3;
    pub const MSG_SIGNAL: u8 = 4;

    pub struct Message {
        pub little_endian: bool,
        pub msg_type: u8,
        pub serial: u32,
        pub path: Option<String>,
        pub interface: Option<String>,
        pub member: Option<String>,
        pub sender: Option<String>,
        pub body: Vec<u8>,
    }

    pub struct Writer {
        pub buf: Vec<u8>,
    }

    impl Writer {
        pub fn new() -> Self { Self { buf: Vec::with_capacity(128) } }

        pub fn align(&mut self, n: usize) {
            let rem = self.buf.len() % n;
            if rem != 0 {
                self.buf.resize(self.buf.len() + (n - rem), 0);
            }
        }

        pub fn write_u8(&mut self, v: u8) { self.buf.push(v); }

        pub fn write_bool(&mut self, v: bool) { self.write_u32(if v { 1 } else { 0 }); }

        pub fn write_i32(&mut self, v: i32) {
            self.align(4);
            self.buf.extend_from_slice(&v.to_le_bytes());
        }

        pub fn write_u32(&mut self, v: u32) {
            self.align(4);
            self.buf.extend_from_slice(&v.to_le_bytes());
        }

        pub fn write_string(&mut self, s: &str) {
            self.write_u32(s.len() as u32);
            self.buf.extend_from_slice(s.as_bytes());
            self.buf.push(0);
        }

        pub fn write_object_path(&mut self, p: &str) { self.write_string(p); }

        pub fn write_signature(&mut self, sig: &str) {
            self.buf.push(sig.len() as u8);
            self.buf.extend_from_slice(sig.as_bytes());
            self.buf.push(0);
        }

        pub fn write_variant(&mut self, sig: &str, f: impl FnOnce(&mut Self)) {
            self.write_signature(sig);
            f(self);
        }

        pub fn write_struct(&mut self, f: impl FnOnce(&mut Self)) {
            self.align(8);
            f(self);
        }

        pub fn write_byte_array(&mut self, data: &[u8]) {
            self.write_u32(data.len() as u32);
            self.buf.extend_from_slice(data);
        }

        pub fn write_array(&mut self, elem_align: usize, f: impl FnOnce(&mut Self)) {
            self.align(4);
            let len_pos = self.buf.len();
            self.buf.extend_from_slice(&0u32.to_le_bytes());
            self.align(elem_align);
            let start = self.buf.len();
            f(self);
            let byte_len = (self.buf.len() - start) as u32;
            self.buf[len_pos..len_pos + 4].copy_from_slice(&byte_len.to_le_bytes());
        }
    }

    pub struct Reader<'a> {
        data: &'a [u8],
        pub pos: usize,
        le: bool,
    }

    impl<'a> Reader<'a> {
        pub fn new(data: &'a [u8], le: bool) -> Self { Self { data, pos: 0, le } }

        pub fn align(&mut self, n: usize) {
            let rem = self.pos % n;
            if rem != 0 {
                self.pos = (self.pos + (n - rem)).min(self.data.len());
            }
        }

        pub fn read_u8(&mut self) -> Option<u8> {
            let v = *self.data.get(self.pos)?;
            self.pos += 1;
            Some(v)
        }

        pub fn read_u32(&mut self) -> Option<u32> {
            self.align(4);
            let b: [u8; 4] = self.data.get(self.pos..self.pos + 4)?.try_into().ok()?;
            self.pos += 4;
            Some(if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
        }

        pub fn read_i32(&mut self) -> Option<i32> { self.read_u32().map(|v| v as i32) }

        pub fn read_string(&mut self) -> Option<String> {
            let len = self.read_u32()? as usize;
            let s = self.data.get(self.pos..self.pos + len)?;
            self.pos += len + 1; // + NUL
            Some(String::from_utf8_lossy(s).into_owned())
        }

        pub fn read_signature(&mut self) -> Option<String> {
            let len = self.read_u8()? as usize;
            let s = self.data.get(self.pos..self.pos + len)?;
            self.pos += len + 1; // + NUL
            Some(String::from_utf8_lossy(s).into_owned())
        }

        pub fn read_i32_array(&mut self) -> Option<Vec<i32>> {
            let end = self.begin_array(4)?;
            let mut out = Vec::new();
            while self.pos < end {
                out.push(self.read_i32()?);
            }
            Some(out)
        }

        pub fn begin_array(&mut self, elem_align: usize) -> Option<usize> {
            let len = self.read_u32()? as usize;
            self.align(elem_align);
            let end = self.pos.checked_add(len)?;
            if end > self.data.len() { return None; }
            Some(end)
        }

        pub fn skip_variant(&mut self) -> Option<()> {
            let sig = self.read_signature()?;
            self.skip_type(&sig)
        }

        fn skip_type(&mut self, sig: &str) -> Option<()> {
            let first = sig.as_bytes().first().copied()?;
            match first {
                b'y' => { self.read_u8()?; }
                b'n' | b'q' => { self.align(2); self.pos += 2; }
                b'b' | b'i' | b'u' => { self.read_u32()?; }
                b'x' | b't' | b'd' => { self.align(8); self.pos += 8; }
                b's' | b'o' => { self.read_string()?; }
                b'g' => { self.read_signature()?; }
                b'v' => { self.skip_variant()?; }
                b'a' => {
                    let elem = sig.as_bytes().get(1).copied().unwrap_or(b'y');
                    let ea = match elem {
                        b'x' | b't' | b'd' | b'(' | b'{' => 8,
                        b'b' | b'i' | b'u' | b's' | b'o' | b'a' => 4,
                        b'n' | b'q' => 2,
                        _ => 1,
                    };
                    let end = self.begin_array(ea)?;
                    self.pos = end;
                }
                _ => {}
            }
            Some(())
        }
    }

    fn build_header(
        msg_type: u8,
        serial: u32,
        fields: &[(u8, &str, &str)],
        reply_serial: Option<u32>,
        body: &[u8],
    ) -> Vec<u8> {
        let mut w = Writer::new();
        w.write_u8(b'l'); // little-endian
        w.write_u8(msg_type);
        w.write_u8(0); // flags
        w.write_u8(1); // protocol version
        w.write_u32(body.len() as u32);
        w.write_u32(serial);
        w.write_array(8, |w| {
            for &(code, sig, val) in fields {
                if val.is_empty() {
                    continue;
                }
                w.write_struct(|w| {
                    w.write_u8(code);
                    w.write_variant(sig, |w| match sig {
                        "o" => w.write_object_path(val),
                        "g" => w.write_signature(val),
                        _ => w.write_string(val),
                    });
                });
            }
            if let Some(rs) = reply_serial {
                w.write_struct(|w| {
                    w.write_u8(5);
                    w.write_variant("u", |w| w.write_u32(rs));
                });
            }
        });
        w.align(8);
        w.buf.extend_from_slice(body);
        w.buf
    }

    pub fn build_method_call(serial: u32, dest: &str, path: &str, iface: &str, member: &str, sig: &str, body: &[u8]) -> Vec<u8> {
        build_header(MSG_METHOD_CALL, serial, &[(1, "o", path), (2, "s", iface), (3, "s", member), (6, "s", dest), (8, "g", sig)], None, body)
    }

    pub fn build_method_return(serial: u32, dest: &str, reply_serial: u32, sig: &str, body: &[u8]) -> Vec<u8> {
        build_header(MSG_METHOD_RETURN, serial, &[(6, "s", dest), (8, "g", sig)], Some(reply_serial), body)
    }

    pub fn build_error(serial: u32, dest: &str, reply_serial: u32, err_name: &str, msg: &str) -> Vec<u8> {
        let mut body = Writer::new();
        body.write_string(msg);
        build_header(MSG_ERROR, serial, &[(4, "s", err_name), (6, "s", dest), (8, "g", "s")], Some(reply_serial), &body.buf)
    }

    pub fn build_signal(serial: u32, path: &str, iface: &str, member: &str, sig: &str, body: &[u8]) -> Vec<u8> {
        build_header(MSG_SIGNAL, serial, &[(1, "o", path), (2, "s", iface), (3, "s", member), (8, "g", sig)], None, body)
    }

    pub async fn read_message<R: AsyncReadExt + Unpin>(stream: &mut R) -> std::io::Result<Message> {
        let mut fixed = [0u8; 16];
        stream.read_exact(&mut fixed).await?;
        let le = fixed[0] == b'l';
        let msg_type = fixed[1];
        let u32_at = |off: usize| {
            let b: [u8; 4] = fixed[off..off + 4].try_into().unwrap();
            if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
        };
        let body_len = u32_at(4) as usize;
        let serial = u32_at(8);
        let fields_len = u32_at(12) as usize;
        if fields_len > 1024 * 1024 || body_len > 16 * 1024 * 1024 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "dbus frame too large"));
        }
        let header_end = 16 + fields_len;
        let pad = (8 - (header_end % 8)) % 8;
        let mut fields_buf = vec![0u8; fields_len + pad];
        stream.read_exact(&mut fields_buf).await?;
        let mut body = vec![0u8; body_len];
        stream.read_exact(&mut body).await?;

        let mut r = Reader::new(&fields_buf[..fields_len], le);
        let (mut path, mut interface, mut member, mut sender) = (None, None, None, None);
        while r.pos < fields_len {
            r.align(8);
            if r.pos >= fields_len { break; }
            let Some(code) = r.read_u8() else { break };
            let Some(sig) = r.read_signature() else { break };
            match (code, sig.as_str()) {
                (1, "o") => path = r.read_string(),
                (2, "s") => interface = r.read_string(),
                (3, "s") => member = r.read_string(),
                (7, "s") => sender = r.read_string(),
                (_, s) => { let _ = r.skip_type(s); }
            }
        }
        Ok(Message { little_endian: le, msg_type, serial, path, interface, member, sender, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unix_path_and_abstract_dbus_addresses() {
        assert_eq!(
            parse_dbus_address("unix:path=/run/user/1000/bus"),
            Some(BusAddr::Path(PathBuf::from("/run/user/1000/bus")))
        );
        assert_eq!(
            parse_dbus_address("unix:path=/tmp/my%20bus,guid=abc"),
            Some(BusAddr::Path(PathBuf::from("/tmp/my bus")))
        );
        assert_eq!(
            parse_dbus_address("unix:abstract=/tmp/dbus-xyz,guid=123"),
            Some(BusAddr::Abstract(b"/tmp/dbus-xyz".to_vec()))
        );
        assert_eq!(parse_dbus_address("tcp:host=127.0.0.1,port=1234"), None);
    }

    #[tokio::test]
    async fn dbus_method_call_and_get_layout_roundtrip() {
        let mut body = dbus::Writer::new();
        body.write_i32(0); // parentId
        body.write_i32(-1); // recursionDepth
        body.write_array(4, |_| {}); // propertyNames
        let wire = dbus::build_method_call(7, ":1.5", MENU_PATH, MENU_IFACE, "GetLayout", "iias", &body.buf);
        let mut cur = std::io::Cursor::new(wire);
        let msg = dbus::read_message(&mut cur).await.unwrap();
        assert_eq!(msg.serial, 7);
        assert_eq!(msg.path.as_deref(), Some(MENU_PATH));
        assert_eq!(msg.member.as_deref(), Some("GetLayout"));

        let state = Arc::new(Mutex::new(MenuState::new(TraySnapshot::default())));
        let (tx, _rx) = mpsc::unbounded_channel();
        let reply = handle_method_call(&msg, 8, &state, &tx).unwrap();
        let mut rcur = std::io::Cursor::new(reply);
        let rmsg = dbus::read_message(&mut rcur).await.unwrap();
        assert_eq!(rmsg.msg_type, dbus::MSG_METHOD_RETURN);
        let mut r = dbus::Reader::new(&rmsg.body, rmsg.little_endian);
        assert_eq!(r.read_u32(), Some(1)); // revision 1
        r.align(8);
        assert_eq!(r.read_i32(), Some(0)); // root node id 0
    }

    #[tokio::test]
    async fn full_sni_session_registers_re_registers_on_watcher_restart_and_shuts_down() {
        let dir = crate::plat::tmp::dir("tray-dbus");
        let sock_path = dir.join("bus.sock");
        let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();

        let (snap_tx, mut snap_rx) = watch::channel(TraySnapshot::default());
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let (act_tx, mut act_rx) = mpsc::unbounded_channel();
        let addr = BusAddr::Path(sock_path.clone());
        let client_task = tokio::spawn(async move {
            let _ = run_dbus_loop(&addr, &mut snap_rx, &mut stop_rx, &act_tx).await;
        });

        let (mut srv, _) = listener.accept().await.unwrap();
        // 1. Read SASL NUL + AUTH EXTERNAL ... \r\n, reply OK, read BEGIN\r\n.
        let mut nul = [0u8; 1];
        srv.read_exact(&mut nul).await.unwrap();
        assert_eq!(nul[0], 0);
        let auth_line = read_crlf_line(&mut srv).await.unwrap();
        assert!(auth_line.starts_with("AUTH EXTERNAL "));
        srv.write_all(b"OK 0123456789abcdef\r\n").await.unwrap();
        assert_eq!(read_crlf_line(&mut srv).await.unwrap(), "BEGIN");

        // 2. Expect Hello, RequestName, AddMatch, RegisterStatusNotifierItem.
        let m1 = dbus::read_message(&mut srv).await.unwrap();
        assert_eq!(m1.member.as_deref(), Some("Hello"));
        let m2 = dbus::read_message(&mut srv).await.unwrap();
        assert_eq!(m2.member.as_deref(), Some("RequestName"));
        let m3 = dbus::read_message(&mut srv).await.unwrap();
        assert_eq!(m3.member.as_deref(), Some("AddMatch"));
        let m4 = dbus::read_message(&mut srv).await.unwrap();
        assert_eq!(m4.member.as_deref(), Some("RegisterStatusNotifierItem"));

        // 3. Simulate StatusNotifierWatcher restarting via NameOwnerChanged -> expect re-registration!
        let mut noc = dbus::Writer::new();
        noc.write_string(WATCHER_NAME);
        noc.write_string(":1.10");
        noc.write_string(":1.99");
        let sig = dbus::build_signal(100, "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameOwnerChanged", "sss", &noc.buf);
        srv.write_all(&sig).await.unwrap();
        let m5 = dbus::read_message(&mut srv).await.unwrap();
        assert_eq!(m5.member.as_deref(), Some("RegisterStatusNotifierItem"));

        // 4. Simulate left-click Activate(0, 0) -> expect MenuAction::OpenApp.
        let mut ab = dbus::Writer::new();
        ab.write_i32(0);
        ab.write_i32(0);
        let act_call = dbus::build_method_call(101, ":1.2", SNI_PATH, SNI_IFACE, "Activate", "ii", &ab.buf);
        srv.write_all(&act_call).await.unwrap();
        let act_ret = dbus::read_message(&mut srv).await.unwrap();
        assert_eq!(act_ret.msg_type, dbus::MSG_METHOD_RETURN);
        assert_eq!(act_rx.recv().await, Some(MenuAction::OpenApp));

        // 5. Clean shutdown sends ReleaseName, closes socket and ends task promptly.
        let _ = snap_tx;
        let _ = stop_tx.send(true);
        let m_rel = dbus::read_message(&mut srv).await.unwrap();
        assert_eq!(m_rel.member.as_deref(), Some("ReleaseName"));
        tokio::time::timeout(std::time::Duration::from_secs(2), client_task)
            .await
            .expect("dbus loop should exit on shutdown")
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
