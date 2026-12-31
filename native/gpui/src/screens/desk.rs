//! The desk's side of alerts: the window tells the hub which thread it shows and whether
//! it has the focus (`desk.look`) when either changes and at most once a minute while focused; a `{"t":"notify"}` frame the hub sends to the desk used
//! last becomes a native desktop notification (Windows 10/11 WinRT toast, macOS Notification Center (with `osascript` fallback), Linux `notify-send`, or the program
//! `BACKPLANE_GPUI_NOTIFY_CMD` names for tests and custom setups).
use crate::{hub::Command, Backplane};
use gpui::{Context, Window};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
    time::Duration,
};

pub const BEAT_S: u64 = 30;
pub const INTERACT_THROTTLE_MS: u64 = 15_000;

/// Per-user Windows AppUserModelID registered under `HKCU\Software\Classes\AppUserModelId` so unpackaged
/// Win32 builds show native Action Center toasts titled "Backplane" and can dismiss answered asks by tag.
pub const WIN_AUMID: &str = "BackplaneWorks.Backplane"; // i18n-ok: a system name or script, never drawn
/// Windows ToastNotification History group name for Backplane alerts.
pub const WIN_GROUP: &str = "backplane";

/// Local "Desktop notifications" device toggle (`Local::notifications`, default On).
static ENABLED: AtomicBool = AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

#[cfg(target_os = "windows")]
const WIN_ICON_PNG: &[u8] = include_bytes!("../../../../assets/icon/backplane-desktop-128.png");

#[cfg(target_os = "windows")]
static WIN_ICON_PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();

#[cfg(target_os = "windows")]
fn win_icon_path() -> Option<std::path::PathBuf> {
    WIN_ICON_PATH
        .get_or_init(|| {
            #[cfg(test)]
            let dir = crate::tmp::base().join("Backplane");
            #[cfg(not(test))]
            let dir = crate::plat::win_local_root().unwrap_or_else(|| {
                let mut d = std::env::temp_dir();
                d.push("Backplane");
                d
            });
            std::fs::create_dir_all(&dir).ok()?;
            let path = dir.join("toast-icon.png");
            let needs_write = std::fs::metadata(&path)
                .map(|m| m.len() != WIN_ICON_PNG.len() as u64)
                .unwrap_or(true);
            if needs_write {
                std::fs::write(&path, WIN_ICON_PNG).ok()?;
            }
            Some(path)
        })
        .clone()
}

#[cfg(not(target_os = "windows"))]
fn win_icon_path() -> Option<std::path::PathBuf> {
    None
}

/// Process specification (program, arguments, extra environment variables) for showing or dismissing a desktop notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifySpec {
    pub prog: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Deterministic 16-hex-character Windows Toast tag derived from an alert key (empty when `key` is empty).
/// Fits every Windows 10/11 `ToastNotification.Tag` length limit with zero special characters.
pub fn win_tag(key: &str) -> String {
    let k = key.trim();
    if k.is_empty() {
        return String::new();
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in k.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn current_os() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

fn windows_powershell() -> String {
    if cfg!(target_os = "windows") {
        if let Some(root) = std::env::var_os("SystemRoot").filter(|v| !v.is_empty()) {
            let p = std::path::PathBuf::from(root)
                .join("System32") // i18n-ok: a system name or script, never drawn
                .join("WindowsPowerShell") // i18n-ok: a system name or script, never drawn
                .join("v1.0")
                .join("powershell.exe");
            if p.is_file() {
                return p.to_string_lossy().into_owned();
            }
        }
    }
    "powershell.exe".into()
}

/// Parsed deep-link target from a desktop notification or `backplane://` URL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotifyTarget {
    pub thread: String,
    pub ask: String,
    pub sub: String,
    pub room: String,
    pub account: String,
    pub settings: String,
    pub secret: bool,
    pub raw_url: String,
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

/// Build the canonical `backplane://` deep-link URL for a `{"t":"notify"}` frame.
pub fn deep_link_url(f: &Value) -> String {
    if let Some(u) = f["url"].as_str().map(str::trim).filter(|u| crate::pairing::is_open_link(u)) {
        return u.to_string();
    }
    let link = f["link"].as_str().unwrap_or("").trim();
    if let Some(acct) = link.strip_prefix("account:").filter(|s| !s.is_empty()) {
        return format!("backplane://account/{}", pct_encode(acct)); // i18n-ok: protocol scheme
    }
    if crate::pairing::is_open_link(link) {
        return link.to_string();
    }
    if let Some(room) = f["room"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return format!("backplane://room/{}", pct_encode(room)); // i18n-ok: protocol scheme
    }
    let thread = f["thread"].as_str().unwrap_or("").trim();
    if thread.is_empty() {
        return String::new();
    }
    let mut u = format!("backplane://thread/{}", pct_encode(thread)); // i18n-ok: protocol scheme
    let mut sep = '?';
    let ask = f["ask"].as_str().unwrap_or("").trim();
    let sub = f["sub"].as_str().unwrap_or("").trim();
    let key = f["key"].as_str().unwrap_or("").trim();
    if !ask.is_empty() {
        u.push(sep);
        u.push_str("ask="); // i18n-ok: query parameter
        u.push_str(&pct_encode(ask));
        sep = '&';
    }
    if !sub.is_empty() {
        u.push(sep);
        u.push_str("sub="); // i18n-ok: query parameter
        u.push_str(&pct_encode(sub));
        sep = '&';
    }
    if key.starts_with("secret-") { // i18n-ok: protocol key prefix
        u.push(sep);
        u.push_str("secret=1"); // i18n-ok: query parameter
    }
    u
}

/// Parse a `backplane://` / `bpgpui://` / `backplane-gpui://` deep-link URL into a structured `NotifyTarget`.
pub fn parse_target_url(url: &str) -> Option<NotifyTarget> {
    use crate::viewers::downloads::unpct as pct_decode;
    let raw = url.trim();
    if !crate::pairing::is_open_link(raw) { return None }
    let rest = ["backplane://", "bpgpui://", "backplane-gpui://"] // i18n-ok: protocol schemes
        .iter()
        .find_map(|p| raw.strip_prefix(p))?;
    let (without_frag, frag) = rest.split_once('#').unwrap_or((rest, ""));
    let (path, query) = without_frag.split_once('?').unwrap_or((without_frag, ""));
    let mut t = NotifyTarget {
        raw_url: raw.to_string(),
        secret: frag.starts_with("secret:"), // i18n-ok: fragment prefix
        ..Default::default()
    };
    for kv in query.split('&').filter(|s| !s.is_empty()) {
        if let Some((k, v)) = kv.split_once('=') {
            let val = pct_decode(v);
            match k {
                "ask" => t.ask = val, // i18n-ok: query key
                "sub" => t.sub = val, // i18n-ok: query key
                "thread" if path == "open" && t.thread.is_empty() => t.thread = val, // i18n-ok: query key
                "room" if path == "open" && t.room.is_empty() => t.room = val, // i18n-ok: query key
                "secret" if val == "1" || val == "true" => t.secret = true, // i18n-ok: query key
                _ => {}
            }
        }
    }
    if let Some(id) = path.strip_prefix("thread/").map(|s| s.trim_end_matches('/')).filter(|s| !s.is_empty()) { // i18n-ok: route prefix
        t.thread = pct_decode(id);
    } else if let Some(id) = path.strip_prefix("room/").map(|s| s.trim_end_matches('/')).filter(|s| !s.is_empty()) { // i18n-ok: route prefix
        t.room = pct_decode(id);
    } else if let Some(id) = path.strip_prefix("account/").map(|s| s.trim_end_matches('/')).filter(|s| !s.is_empty()) { // i18n-ok: route prefix
        t.account = pct_decode(id);
    } else if let Some(page) = path.strip_prefix("settings/").map(|s| s.trim_end_matches('/')).filter(|s| !s.is_empty()) { // i18n-ok: route prefix
        t.settings = pct_decode(page);
    }
    Some(t)
}

#[cfg(target_os = "macos")]
mod mac_notify {
    use std::ffi::{CStr, CString};
    use std::os::raw::c_char;

    unsafe extern "C" {
        fn bp_notify_mac_install(cb: extern "C" fn(*const c_char));
        fn bp_notify_mac_show(title: *const c_char, body: *const c_char, key: *const c_char, url: *const c_char) -> bool;
        fn bp_notify_mac_clear(key: *const c_char) -> bool;
    }

    extern "C" fn on_mac_click(url: *const c_char) {
        if url.is_null() { return }
        if let Ok(s) = unsafe { CStr::from_ptr(url) }.to_str() {
            if !s.is_empty() {
                crate::push_opened(s.to_string());
            }
        }
    }

    pub fn install() {
        unsafe { bp_notify_mac_install(on_mac_click); }
    }

    pub fn show(title: &str, body: &str, key: &str, url: &str) -> bool {
        let Ok(t) = CString::new(title) else { return false };
        let Ok(b) = CString::new(body) else { return false };
        let Ok(k) = CString::new(key) else { return false };
        let Ok(u) = CString::new(url) else { return false };
        unsafe { bp_notify_mac_show(t.as_ptr(), b.as_ptr(), k.as_ptr(), u.as_ptr()) }
    }

    pub fn clear(key: &str) -> bool {
        if key.is_empty() { return false }
        let Ok(k) = CString::new(key) else { return false };
        unsafe { bp_notify_mac_clear(k.as_ptr()) }
    }
}

/// Install platform-native notification click delegates (macOS `UNUserNotificationCenter`).
pub fn install_native_delegate() {
    #[cfg(target_os = "macos")]
    mac_notify::install();
}

/// Default per-user single-instance activation file (`gpui-instance.json`).
fn instance_file_path() -> Option<PathBuf> {
    crate::pairing::dir().map(|d| d.join("activation").join("gpui-instance.json")) // i18n-ok: cache path
}

static INSTANCE_FILE_ACTIVE: Mutex<Option<(PathBuf, u32)>> = Mutex::new(None);

fn random_hex_token() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(format!("{:032x}", u128::from_le_bytes(bytes)))
}

/// Bind a localhost activation listener for this running GPUI window and record `{pid, port, token}`
/// in `path` (user-private file) so protocol clicks (`backplane://...`) focus this window instead of spawning a second one.
pub fn start_instance_server_at(path: PathBuf, on_url: impl Fn(String) + Send + Sync + 'static) -> Option<(u16, String)> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let token = random_hex_token()?;
    let pid = std::process::id();
    if let Some(parent) = path.parent() {
        if !crate::plat::private_dir(parent) { return None }
    }
    let body = json!({"pid": pid, "port": port, "token": token}).to_string();
    let mut f = crate::plat::private_file(&path).ok()?;
    f.write_all(body.as_bytes()).ok()?;
    drop(f);
    let expected = token.clone();
    std::thread::Builder::new()
        .name("bp-instance-ipc".into()) // i18n-ok: thread name
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                let mut reader = BufReader::new((&stream).take(4131));
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line.len() > 4130 || !line.ends_with('\n') {
                    continue;
                }
                let trimmed = line.trim();
                let Some((tok, url)) = trimmed.split_once(' ') else { continue };
                if tok != expected || !crate::pairing::is_open_link(url) {
                    continue;
                }
                let mut w = &stream;
                let _ = w.write_all(b"OK\n"); // i18n-ok: IPC protocol ack
                on_url(url.to_string());
            }
        })
        .ok()?;
    Some((port, token))
}

/// Start the default per-user single-instance activation listener for this GPUI window.
pub fn start_instance_server() {
    let Some(path) = instance_file_path() else { return };
    if start_instance_server_at(path.clone(), |url| crate::push_opened(url)).is_some() {
        *INSTANCE_FILE_ACTIVE.lock().unwrap() = Some((path, std::process::id()));
    }
}

/// Remove the single-instance file on clean exit if it still belongs to this process.
pub fn stop_instance_server() {
    let Some((path, pid)) = INSTANCE_FILE_ACTIVE.lock().unwrap().take() else { return };
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if serde_json::from_str::<Value>(&raw).ok().and_then(|v| v["pid"].as_u64()) == Some(u64::from(pid)) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Forward a `backplane://...` URL to an already-running instance described by `path`.
/// Returns `true` iff the running instance acknowledged it (`OK`).
pub fn try_forward_to_running_at(path: &Path, url: &str) -> bool {
    if !crate::pairing::is_open_link(url) { return false }
    let Ok(raw) = std::fs::read_to_string(path) else { return false };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else { return false };
    let Some(port) = v["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|&p| p > 0) else { return false };
    let Some(token) = v["token"].as_str().filter(|t| !t.is_empty()) else { return false };
    #[cfg(target_os = "windows")]
    if let Some(pid) = v["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).filter(|&p| p > 0) {
        unsafe {
            let _ = windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
        }
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    if writeln!(stream, "{token} {url}").is_err() { // i18n-ok: IPC protocol wire line
        return false;
    }
    let mut resp = [0; 3];
    stream.read_exact(&mut resp).is_ok() && &resp == b"OK\n" // i18n-ok: IPC protocol ack
}

/// Forward a `backplane://...` URL to the default running GPUI instance if one is alive.
pub fn try_forward_to_running(url: &str) -> bool {
    let Some(path) = instance_file_path() else { return false };
    try_forward_to_running_at(&path, url)
}

/// Static PowerShell 5.1 script for Windows 10/11 native WinRT Toast notifications.
/// Reads every dynamic string from environment variables (`BP_NOTIFY_*`) and populates DOM text nodes and
/// attributes via `CreateTextNode` / `SetAttribute`, preventing both shell and XML injection.
/// Registers per-user `HKCU\Software\Classes\backplane` protocol handler and attaches
/// `activationType="protocol" launch="<backplane://...>"` so clicking the toast (immediately or later from
/// Action Center) focuses Backplane and deep-links straight to the target thread, sub-chat, or approval.
const WIN_SHOW_PS: &str = concat!(
    "$ErrorActionPreference='Stop';",
    "$a=$env:BP_NOTIFY_AUMID;",
    "$r=\"HKCU:\\Software\\Classes\\AppUserModelId\\$a\";",
    "if(-not(Test-Path $r)){New-Item -Path $r -Force|Out-Null};", // i18n-ok: a system name or script, never drawn
    "if((Get-ItemProperty -Path $r -Name DisplayName -ErrorAction SilentlyContinue).DisplayName -ne 'Backplane'){New-ItemProperty -Path $r -Name DisplayName -Value 'Backplane' -PropertyType String -Force|Out-Null};", // i18n-ok: a system name or script, never drawn
    "if($env:BP_NOTIFY_ICON -and (Test-Path $env:BP_NOTIFY_ICON)){if((Get-ItemProperty -Path $r -Name IconUri -ErrorAction SilentlyContinue).IconUri -ne $env:BP_NOTIFY_ICON){New-ItemProperty -Path $r -Name IconUri -Value $env:BP_NOTIFY_ICON -PropertyType String -Force|Out-Null}};", // i18n-ok: a system name or script, never drawn
    "if($env:BP_NOTIFY_EXE -and (Test-Path $env:BP_NOTIFY_EXE)){$pr='HKCU:\\Software\\Classes\\backplane';if(-not(Test-Path $pr)){New-Item -Path $pr -Force|Out-Null};New-ItemProperty -Path $pr -Name '(Default)' -Value 'URL:Backplane Protocol' -PropertyType String -Force|Out-Null;New-ItemProperty -Path $pr -Name 'URL Protocol' -Value '' -PropertyType String -Force|Out-Null;$pc=\"$pr\\shell\\open\\command\";if(-not(Test-Path $pc)){New-Item -Path $pc -Force|Out-Null};$cmd=\"`\"$($env:BP_NOTIFY_EXE)`\" `\"%1`\"\";if((Get-ItemProperty -Path $pc -Name '(Default)' -ErrorAction SilentlyContinue).'(Default)' -ne $cmd){New-ItemProperty -Path $pc -Name '(Default)' -Value $cmd -PropertyType String -Force|Out-Null}};", // i18n-ok: a system name or script, never drawn
    "[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;",
    "[Windows.Data.Xml.Dom.XmlDocument,Windows.Data.Xml.Dom.XmlDocument,ContentType=WindowsRuntime]|Out-Null;",
    "$dur=if($env:BP_NOTIFY_DURATION -eq 'long'){'long'}else{'short'};", // i18n-ok: a system name or script, never drawn
    "$x=New-Object Windows.Data.Xml.Dom.XmlDocument;", // i18n-ok: a system name or script, never drawn
    "$x.LoadXml(\"<toast duration=`\"$dur`\"><visual><binding template=`\"ToastGeneric`\"><text/><text/></binding></visual><audio silent=`\"true`\"/></toast>\");", // i18n-ok: a system name or script, never drawn
    "if($env:BP_NOTIFY_URL){$x.DocumentElement.SetAttribute('activationType','protocol');$x.DocumentElement.SetAttribute('launch',$env:BP_NOTIFY_URL)};", // i18n-ok: a system name or script, never drawn
    "$t=$x.GetElementsByTagName('text');",
    "$t.Item(0).AppendChild($x.CreateTextNode($env:BP_NOTIFY_TITLE))|Out-Null;",
    "$t.Item(1).AppendChild($x.CreateTextNode($env:BP_NOTIFY_BODY))|Out-Null;",
    "$n=[Windows.UI.Notifications.ToastNotification]::new($x);",
    "if($env:BP_NOTIFY_TAG){$n.Tag=$env:BP_NOTIFY_TAG;$n.Group=$env:BP_NOTIFY_GROUP};",
    "[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($a).Show($n)"
);

/// Static PowerShell 5.1 script to dismiss a previously shown Backplane toast from Windows Action Center.
const WIN_CLEAR_PS: &str = concat!(
    "$ErrorActionPreference='SilentlyContinue';",
    "[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;",
    "[Windows.UI.Notifications.ToastNotificationManager]::History.Remove($env:BP_NOTIFY_TAG,$env:BP_NOTIFY_GROUP,$env:BP_NOTIFY_AUMID)"
);

/// The same for every toast of ours (Mark all as read): one PowerShell, not one for each.
const WIN_CLEAR_ALL_PS: &str = concat!(
    "$ErrorActionPreference='SilentlyContinue';",
    "[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;",
    "[Windows.UI.Notifications.ToastNotificationManager]::History.RemoveGroup($env:BP_NOTIFY_GROUP,$env:BP_NOTIFY_AUMID)"
);

const MACOS_SHOW_AS: &str = "on run argv\ndisplay notification (item -1 of argv) with title (item -2 of argv)\nend run"; // i18n-ok: a system name or script, never drawn

fn sanitize_text(s: &str, max_chars: usize) -> String {
    s.chars()
        .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

struct DeskState {
    said: String,
    thread: String,
    focused: bool,
    last_sent_ms: u64,
    interacted_at_ms: u64,
    /// Set on hub reconnect so the next frame re-reports `desk.look` immediately
    /// without clearing `said` or faking a fresh user interaction.
    needs_send: bool,
}
impl DeskState {
    const fn empty() -> Self {
        Self { said: String::new(), thread: String::new(), focused: false, last_sent_ms: 0, interacted_at_ms: 0, needs_send: false }
    }
    /// Evaluate whether `desk.look` is due and compute the payload + next state.
    /// Reconnect (`needs_send`) re-sends immediately while preserving stale `interacted_at_ms`
    /// whenever focus and viewed thread did not change.
    fn eval(&self, thread: &str, focused: bool, t_ms: u64) -> Option<(Value, Self)> {
        let next_said = said(thread, focused);
        let changed = self.said != next_said;
        if !self.needs_send && !due(&self.said, self.last_sent_ms / 1000, thread, focused, t_ms / 1000) {
            return None;
        }
        // Gaining focus or switching threads while focused counts as interaction;
        // idle beats and hub reconnects preserve the real interaction timestamp.
        let interacted = if focused && (changed || self.interacted_at_ms == 0) { t_ms } else { self.interacted_at_ms };
        let next = Self {
            said: next_said,
            thread: thread.to_string(),
            focused,
            last_sent_ms: t_ms,
            interacted_at_ms: interacted,
            needs_send: false,
        };
        Some((payload(thread, focused, t_ms.saturating_sub(interacted)), next))
    }
}

static LAST: Mutex<DeskState> = Mutex::new(DeskState::empty());

pub fn said(thread: &str, focused: bool) -> String { format!("{} {}", if focused { "1" } else { "0" }, thread) }
/// Desk.due: when the thread or the focus changed since it last spoke (or never has), or a beat has passed with the focus.
pub fn due(last: &str, last_at_s: u64, thread: &str, focused: bool, now_s: u64) -> bool {
    last.is_empty() || last != said(thread, focused) || (focused && now_s >= last_at_s + BEAT_S)
}
/// Whether a fresh user interaction should flush `desk.look` now (throttled to `INTERACT_THROTTLE_MS` while focused).
pub fn interaction_due(focused: bool, last_sent_ms: u64, now_ms: u64) -> bool {
    focused && now_ms >= last_sent_ms.saturating_add(INTERACT_THROTTLE_MS)
}
/// Build the `desk.look` RPC payload (backward-compatible with hubs that only read `thread` and `focused`).
pub fn payload(thread: &str, focused: bool, idle_ms: u64) -> Value {
    json!({"thread": thread, "focused": focused, "idle_ms": idle_ms, "kind": "desktop"})
}
/// The thread actually on screen in this window: empty while a project home page, swarm room, settings, or setup covers it.
pub fn viewed_thread(selected: &str, project_page: bool, swarm_over: bool, settings_open: bool, setup_open: bool) -> String {
    if project_page || swarm_over || settings_open || setup_open { String::new() } else { crate::screens::attach::raw_id(selected).to_string() }
}
/// Mark remembered state for immediate re-send (called on hub reconnect) without clearing
/// `said` or faking a fresh user interaction.
pub fn reset() {
    let mut l = LAST.lock().unwrap();
    l.needs_send = true;
    l.last_sent_ms = 0;
}
/// Record real user activity (keyboard, mouse, scroll) without triggering any UI repaint.
/// Flushes a throttled `desk.look` at most once per `INTERACT_THROTTLE_MS` while focused.
pub fn note_interaction(tx: &tokio::sync::mpsc::Sender<Command>) {
    let t_ms = now_ms();
    let mut l = LAST.lock().unwrap();
    l.interacted_at_ms = t_ms;
    if !interaction_due(l.focused, l.last_sent_ms, t_ms) { return }
    let thread = l.thread.clone();
    if tx.try_send(Command::Rpc("desk.look".into(), crate::screens::settings::Secret(payload(&thread, true, 0)), "desk")).is_ok() {
        l.last_sent_ms = t_ms;
    }
}
/// Periodic heartbeat while the window stays focused with no root repaints (zero UI invalidation).
/// Preserves `interacted_at_ms` so an idle focused window naturally ages past the hub's active-session timeout.
pub fn heartbeat(tx: &tokio::sync::mpsc::Sender<Command>) {
    let t_ms = now_ms();
    let mut l = LAST.lock().unwrap();
    if l.said.is_empty() || !l.focused || t_ms < l.last_sent_ms.saturating_add(BEAT_S * 1000) { return }
    let (thread, interacted) = (l.thread.clone(), l.interacted_at_ms);
    if tx.try_send(Command::Rpc("desk.look".into(), crate::screens::settings::Secret(payload(&thread, true, t_ms.saturating_sub(interacted))), "desk")).is_ok() {
        l.last_sent_ms = t_ms;
    }
}

// Only differences leave the window. Keep zero for "no interaction yet".
fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    1 + START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// Called while drawing.
pub fn tick(this: &mut Backplane, window: &mut Window, _cx: &mut Context<Backplane>) {
    if !this.usable { return }
    let thread = viewed_thread(
        &this.selected,
        this.project_page.is_some(),
        crate::screens::swarm::over_thread(&this.data),
        crate::screens::settings::is_open(this),
        this.screens.setup.up,
    );
    let (focused, t_ms) = (window.is_window_active(), now_ms());
    let mut l = LAST.lock().unwrap();
    let Some((body, next)) = l.eval(&thread, focused, t_ms) else { return };
    if this.tx.try_send(Command::Rpc("desk.look".into(), crate::screens::settings::Secret(body), "desk")).is_ok() {
        *l = next;
    }
}

static LINUX_NOTIFY_ACTIONS: OnceLock<bool> = OnceLock::new();

/// Ubuntu (26.04's /etc/apparmor.d/notify-send) lets `notify-send` show a notification and no more: it drops the action, and hears of neither a
/// click nor the end of its notification, so with `--wait` it would wait for ever and keep GNOME Shell from closing the notification for us.
fn confined(label: &str) -> bool {
    label.trim().strip_suffix(" (enforce)").is_some_and(|profile| profile.rsplit('/').next() == Some("notify-send")) // i18n-ok: an AppArmor label
}

/// Whether `notify-send` can tell of a click: it knows the flags, and the system lets it.
fn linux_notify_supports_actions() -> bool {
    *LINUX_NOTIFY_ACTIONS.get_or_init(|| {
        if !cfg!(target_os = "linux") {
            return false;
        }
        let Ok(help) = std::process::Command::new("notify-send") // i18n-ok: system binary
            .arg("--help")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn() else { return false };
        // it runs the program by now (`spawn` returns after the exec), and its entry stays until it is waited for
        let label = std::fs::read_to_string(format!("/proc/{}/attr/current", help.id())).unwrap_or_default();
        help.wait_with_output().is_ok_and(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            s.contains("--action") && s.contains("--wait") // i18n-ok: CLI flags
        }) && !confined(&label)
    })
}

/// Build the notification command specification for `os` (`"windows"`, `"macos"`, `"linux"`), honoring
/// `override_cmd` (`BACKPLANE_GPUI_NOTIFY_CMD`) first on every platform.
#[cfg(test)]
pub fn spec_for_with(f: &Value, os: &str, override_cmd: Option<&str>) -> NotifySpec {
    spec_for_with_linux_actions(f, os, override_cmd, false)
}

/// Build the notification command specification with explicit Linux `--action`/`--wait` capability flag.
pub fn spec_for_with_linux_actions(f: &Value, os: &str, override_cmd: Option<&str>, linux_actions: bool) -> NotifySpec {
    let title = sanitize_text(&crate::i18n::trs(f["title"].as_str().unwrap_or("Backplane")), 200);
    let title = if title.is_empty() { "Backplane".to_string() } else { title };
    let body = sanitize_text(&crate::i18n::trs(f["body"].as_str().unwrap_or("")), 400);
    let url = deep_link_url(f);
    if let Some(prog) = override_cmd.filter(|p| !p.is_empty()) {
        return NotifySpec {
            prog: prog.to_string(),
            args: vec!["--app-name=Backplane".into(), "--print-id".into(), "--".into(), title, body],
            env: if url.is_empty() { vec![] } else { vec![("BP_NOTIFY_URL".into(), url)] }, // i18n-ok: env var name
        };
    }
    match os {
        "windows" => {
            let key = f["key"].as_str().unwrap_or("");
            let tag = win_tag(key);
            let duration = if f["kind"].as_str() == Some("ask") { "long" } else { "short" };
            let mut env = vec![
                ("BP_NOTIFY_AUMID".into(), WIN_AUMID.into()), // i18n-ok: a system name or script, never drawn
                ("BP_NOTIFY_GROUP".into(), WIN_GROUP.into()), // i18n-ok: a system name or script, never drawn
                ("BP_NOTIFY_TITLE".into(), title), // i18n-ok: a system name or script, never drawn
                ("BP_NOTIFY_BODY".into(), body), // i18n-ok: a system name or script, never drawn
                ("BP_NOTIFY_DURATION".into(), duration.into()), // i18n-ok: a system name or script, never drawn
                ("BP_NOTIFY_TAG".into(), tag), // i18n-ok: a system name or script, never drawn
            ];
            if !url.is_empty() {
                env.push(("BP_NOTIFY_URL".into(), url)); // i18n-ok: a system name or script, never drawn
            }
            if cfg!(target_os = "windows") {
                if let Ok(exe) = std::env::current_exe() {
                    env.push(("BP_NOTIFY_EXE".into(), exe.to_string_lossy().into_owned())); // i18n-ok: a system name or script, never drawn
                }
            }
            if let Some(icon) = win_icon_path() {
                env.push(("BP_NOTIFY_ICON".into(), icon.to_string_lossy().into_owned())); // i18n-ok: a system name or script, never drawn
            }
            NotifySpec {
                prog: windows_powershell(),
                args: vec![
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-WindowStyle".into(), // i18n-ok: a system name or script, never drawn
                    "Hidden".into(), // i18n-ok: a system name or script, never drawn
                    "-ExecutionPolicy".into(),
                    "Bypass".into(), // i18n-ok: a system name or script, never drawn
                    "-Command".into(),
                    WIN_SHOW_PS.into(),
                ],
                env,
            }
        }
        "macos" => NotifySpec {
            prog: "osascript".into(),
            args: vec!["-e".into(), MACOS_SHOW_AS.into(), "--".into(), title, body],
            env: vec![],
        },
        _ => {
            let mut args = vec!["--app-name=Backplane".into(), "--print-id".into()];
            if linux_actions && !url.is_empty() {
                args.push("--wait".into()); // i18n-ok: CLI flag
                args.push("--action=default=Open".into()); // i18n-ok: freedesktop notification action
            }
            args.push("--".into());
            args.push(title);
            args.push(body);
            NotifySpec {
                prog: "notify-send".into(),
                args,
                env: vec![],
            }
        }
    }
}
/// Build the notification command specification for `os`, reading `BACKPLANE_GPUI_NOTIFY_CMD` from the environment.
pub fn spec_for(f: &Value, os: &str) -> NotifySpec {
    let over = std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").ok();
    spec_for_with_linux_actions(f, os, over.as_deref(), os == "linux" && over.as_deref().unwrap_or("").is_empty() && linux_notify_supports_actions())
}
/// How many shown notifications are remembered and, on Linux, may wait for a click; an older one stays, but opens nothing and is not closed for you.
pub(super) const KEPT: usize = 100;
/// The notifications shown, by the alert's key: the id `notify-send` printed on Linux or the deterministic toast tag on Windows,
/// so an answered need can close its own (the newest `KEPT`).
static SHOWN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
fn remember_shown(key: String, id: String) {
    if key.is_empty() { return }
    let mut v = SHOWN.lock().unwrap();
    v.retain(|(k, _)| *k != key);
    v.push((key, id));
    if v.len() > KEPT { v.remove(0); }
}
/// Wait for a short-lived notification helper process up to `limit`, killing and reaping it if stalled
/// so background `powershell.exe` instances can never accumulate on Windows.
fn wait_bounded(mut child: std::process::Child, limit: Duration) {
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

const WIN_NOTIFY_TIMEOUT: Duration = Duration::from_secs(15);
/// Shows the notification and keeps its id/tag under the alert's key; a missing notifier binary is not an error.
pub fn show(f: &Value) {
    if !is_enabled() {
        return;
    }
    if let Some(v) = f["soundVolume"].as_u64() {
        super::sound::set_volume(v.min(100) as u8);
    }
    if f["sound"].as_bool().unwrap_or(true) {
        super::sound::play_alert();
    }
    if crate::streamer::is_on() { return }
    let os = current_os();
    let over = std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").ok().filter(|p| !p.is_empty()).is_some();
    let key = f["key"].as_str().unwrap_or("").to_string();
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let url = deep_link_url(f);
    eprintln!("GPUI_LOG {}", json!({"notify": f["kind"], "thread": f["thread"]}));
    #[cfg(target_os = "macos")]
    if !over {
        let title = sanitize_text(&crate::i18n::trs(f["title"].as_str().unwrap_or("Backplane")), 200);
        let title = if title.is_empty() { "Backplane".to_string() } else { title };
        let body = sanitize_text(&crate::i18n::trs(f["body"].as_str().unwrap_or("")), 400);
        if mac_notify::show(&title, &body, &key, &url) {
            if !key.is_empty() {
                remember_shown(key.clone(), key);
            }
            return;
        }
    }
    let spec = spec_for(f, os);
    #[cfg(target_os = "linux")]
    let linux_wait = !over && spec.args.iter().any(|a| a == "--wait"); // i18n-ok: CLI flag
    // `notify-send` cannot tell of a click: shown over the bus, or with it as before
    #[cfg(target_os = "linux")]
    let words = (!over && !linux_wait && !url.is_empty()).then(|| spec.args[spec.args.len() - 2..].to_vec()).map(|mut v| { let body = v.pop().unwrap_or_default(); (v.pop().unwrap_or_default(), body) });
    let win_toast = os == "windows" && !over;
    if win_toast && !key.is_empty() {
        remember_shown(key.clone(), win_tag(&key));
    }
    let mut cmd = std::process::Command::new(spec.prog);
    crate::launch::no_window(&mut cmd);
    for (k, v) in spec.env {
        cmd.env(k, v);
    }
    cmd.args(spec.args);
    #[cfg(target_os = "linux")]
    if linux_wait || words.is_some() {
        use super::waiters::{show, Said};
        show(cmd, words, move |said| match said {
            Said::Shown(id) => remember_shown(key.clone(), id),
            Said::Clicked if !url.is_empty() => crate::push_opened(url.clone()),
            Said::Clicked => {}
        });
        return;
    }
    let stdout = if win_toast { std::process::Stdio::null() } else { std::process::Stdio::piped() };
    let _ = cmd.stdin(std::process::Stdio::null()).stdout(stdout).stderr(std::process::Stdio::null()).spawn().map(|c| {
        std::thread::spawn(move || {
            if win_toast {
                wait_bounded(c, WIN_NOTIFY_TIMEOUT);
                return;
            }
            let Ok(o) = c.wait_with_output() else { return };
            let id = String::from_utf8_lossy(&o.stdout).trim().to_string();
            remember_shown(key, id);
        });
    });
}
/// Build the dismissal command specification for `os`, honoring `override_cmd` (`BACKPLANE_GPUI_NOTIFY_CMD`) first.
pub fn close_spec_for_with(key: &str, id: &str, os: &str, override_cmd: Option<&str>) -> Option<NotifySpec> {
    if let Some(p) = override_cmd.filter(|p| !p.is_empty()) {
        return Some(NotifySpec { prog: p.to_string(), args: vec!["--close".into(), key.into()], env: vec![] });
    }
    match os {
        "windows" => {
            let tag = if !id.is_empty() { id.to_string() } else { win_tag(key) };
            if tag.is_empty() { return None }
            Some(NotifySpec {
                prog: windows_powershell(),
                args: vec![
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-WindowStyle".into(), // i18n-ok: a system name or script, never drawn
                    "Hidden".into(), // i18n-ok: a system name or script, never drawn
                    "-ExecutionPolicy".into(),
                    "Bypass".into(), // i18n-ok: a system name or script, never drawn
                    "-Command".into(),
                    WIN_CLEAR_PS.into(),
                ],
                env: vec![
                    ("BP_NOTIFY_AUMID".into(), WIN_AUMID.into()), // i18n-ok: a system name or script, never drawn
                    ("BP_NOTIFY_GROUP".into(), WIN_GROUP.into()), // i18n-ok: a system name or script, never drawn
                    ("BP_NOTIFY_TAG".into(), tag), // i18n-ok: a system name or script, never drawn
                ],
            })
        }
        "macos" => None,
        _ => {
            let id: u32 = id.parse().ok()?;
            Some(NotifySpec {
                prog: "gdbus".into(),
                args: [
                    "call", "--session", "--dest", "org.freedesktop.Notifications",
                    "--object-path", "/org/freedesktop/Notifications",
                    "--method", "org.freedesktop.Notifications.CloseNotification",
                    &id.to_string(),
                ].iter().map(|s| s.to_string()).collect(),
                env: vec![],
            })
        }
    }
}
/// Build the dismissal command specification for `os`, reading `BACKPLANE_GPUI_NOTIFY_CMD` from the environment.
pub fn close_spec_for(key: &str, id: &str, os: &str) -> Option<NotifySpec> {
    let over = std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").ok();
    close_spec_for_with(key, id, os, over.as_deref())
}
/// What withdraws every notification at once, where the system has that: Windows, by our group. Elsewhere they are closed one by one.
fn close_all_spec(os: &str, override_cmd: Option<&str>) -> Option<NotifySpec> {
    if os != "windows" || override_cmd.is_some_and(|p| !p.is_empty()) { return None }
    let mut spec = close_spec_for_with("all", "all", os, None)?;
    *spec.args.last_mut()? = WIN_CLEAR_ALL_PS.into();
    Some(spec)
}
/// `{"t":"notify.clear","key"}`: the need it told about was answered, so its notification goes. With `all` (Mark all as read) every one shown goes.
pub fn clear(f: &Value) {
    if f["all"] != true { return clear_key(f["key"].as_str().unwrap_or("")) }
    let over = std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").ok();
    if let Some(spec) = close_all_spec(current_os(), over.as_deref()) {
        SHOWN.lock().unwrap().clear();
        eprintln!("GPUI_LOG {}", json!({"notify_clear": "*", "shown": true}));
        let mut cmd = std::process::Command::new(spec.prog);
        crate::launch::no_window(&mut cmd);
        cmd.envs(spec.env).args(spec.args);
        let _ = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map(|c| { std::thread::spawn(move || wait_bounded(c, WIN_NOTIFY_TIMEOUT)); });
        return;
    }
    for key in shown_keys() { clear_key(&key); }
}
fn shown_keys() -> Vec<String> { SHOWN.lock().unwrap().iter().map(|(k, _)| k.clone()).collect() }
fn clear_key(key: &str) {
    let id = { let mut v = SHOWN.lock().unwrap(); let i = v.iter().position(|(k, _)| k == key); i.map(|i| v.remove(i).1) };
    eprintln!("GPUI_LOG {}", json!({"notify_clear": key, "shown": id.is_some()}));
    #[cfg(target_os = "macos")]
    if !std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").is_ok_and(|p| !p.is_empty()) && mac_notify::clear(key) {
        return;
    }
    let os = current_os();
    let spec = id
        .as_deref()
        .and_then(|id| close_spec_for(key, id, os))
        .or_else(|| {
            std::env::var("BACKPLANE_GPUI_NOTIFY_CMD")
                .ok()
                .filter(|p| !p.is_empty())
                .map(|p| NotifySpec { prog: p, args: vec!["--close".into(), key.to_string()], env: vec![] })
        });
    let Some(spec) = spec else { return };
    let mut cmd = std::process::Command::new(spec.prog);
    crate::launch::no_window(&mut cmd);
    for (k, v) in spec.env {
        cmd.env(k, v);
    }
    cmd.args(spec.args);
    #[cfg(target_os = "linux")]
    if let Some(id) = id.filter(|_| !std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").is_ok_and(|p| !p.is_empty())) { // i18n-ok: env var name
        super::waiters::close(id, cmd);
        return;
    }
    if os == "windows" {
        let _ = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map(|c| { std::thread::spawn(move || wait_bounded(c, WIN_NOTIFY_TIMEOUT)); });
        return;
    }
    run_apart(cmd);
}
/// Starts `cmd` with no input or output and leaves it to a thread that only reaps it.
pub(super) fn run_apart(mut cmd: std::process::Command) {
    let _ = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map(|mut c| { std::thread::spawn(move || { let _ = c.wait(); }); });
}

#[cfg(test)]
mod tests { use super::*;
    #[test] fn a_confined_notify_send_is_not_asked_to_wait() {
        for l in ["notify-send (enforce)\n", "/usr/bin/notify-send (enforce)"] { assert!(confined(l), "{l}"); }
        for l in ["", "unconfined\n", "notify-send (complain)", "snap.shop.app (enforce)", "my-notify-send (enforce)"] { assert!(!confined(l), "{l}"); }
        let f = json!({"title":"T","body":"B","thread":"t1"});
        assert!(!spec_for_with_linux_actions(&f, "linux", None, false).args.iter().any(|a| a == "--wait" || a.starts_with("--action")));
    }
    #[test]
    fn r128_idle_beats_keep_elapsed_time_across_hubs() {
        let (_, desk) = DeskState::empty().eval("t", true, 1_800_000_000_000).unwrap();
        let (p, _) = desk.eval("t", true, 1_800_000_180_000).unwrap();
        assert_eq!(p["idle_ms"], 180_000);
        assert!(p.get("interacted_at_ms").is_none());
    }

    #[test] fn speaks_on_a_change_and_each_beat_only_while_focused() {
        let s = said("t1", true);
        /* i18n-ok: a name */ assert!(due("", 0, "t1", true, 10), "never spoke");
        /* i18n-ok: a name */ assert!(!due(&s, 10, "t1", true, 30)); assert!(due(&s, 10, "t1", true, 40), "a beat");
        /* i18n-ok: a name */ assert!(due(&s, 10, "t2", true, 11), "another thread"); assert!(due(&s, 10, "t1", false, 11), "lost the focus");
        /* i18n-ok: a name */ assert!(!due(&said("t1", false), 10, "t1", false, 500), "unfocused: no beat");
        /* i18n-ok: test assertion */ assert!(!interaction_due(false, 0, 100_000), "unfocused never sends interaction beat");
        /* i18n-ok: test assertion */ assert!(!interaction_due(true, 10_000, 20_000), "throttled within window");
        /* i18n-ok: test assertion */ assert!(interaction_due(true, 10_000, 25_000), "sends once throttle window passes");
        let p = payload("t1", true, 123_456);
        assert_eq!(p["thread"], "t1");
        assert_eq!(p["focused"], true);
        assert_eq!(p["idle_ms"], 123_456);
        assert_eq!(p["kind"], "desktop");
        assert_eq!(viewed_thread("p1|t1", false, false, false, false), "t1");
        assert_eq!(viewed_thread("p1|t1", true, false, false, false), "");
        assert_eq!(viewed_thread("p1|t1", false, true, false, false), "");
        assert_eq!(viewed_thread("p1|t1", false, false, true, false), "");
        assert_eq!(viewed_thread("p1|t1", false, false, false, true), "");
    }
    /* i18n-ok: test assertion */ #[test] fn windows_toast_uses_env_vars_aumid_tag_and_dismisses_by_history() {
        let f = json!({"title":"Build <script> & \"quotes\"","body":"Needs you: Approve $(calc)\nline2","kind":"ask","key":"ask-t1"});
        let s = spec_for_with(&f, "windows", None);
        assert!(s.prog.to_ascii_lowercase().ends_with("powershell.exe"), "{}", s.prog);
        assert!(s.args.contains(&"-NoProfile".to_string()) && s.args.contains(&"-NonInteractive".to_string()));
        assert!(s.args.windows(2).any(|w| w == ["-WindowStyle", "Hidden"]), "{:?}", s.args);
        // dynamic user/agent text must never be interpolated into the PowerShell script itself
        let script = s.args.last().unwrap();
        assert!(!script.contains("$(calc)") && !script.contains("<script>") && script.contains("ToastNotificationManager") && script.contains("CreateTextNode"));
        let env_val = |k: &str| s.env.iter().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str()).unwrap_or("");
        assert_eq!(env_val("BP_NOTIFY_AUMID"), WIN_AUMID);
        assert_eq!(env_val("BP_NOTIFY_GROUP"), WIN_GROUP);
        assert_eq!(env_val("BP_NOTIFY_TITLE"), "Build <script> & \"quotes\"");
        assert_eq!(env_val("BP_NOTIFY_BODY"), "Needs you: Approve $(calc) line2");
        assert_eq!(env_val("BP_NOTIFY_DURATION"), "long");
        let tag = env_val("BP_NOTIFY_TAG");
        assert_eq!(tag, win_tag("ask-t1"));
        assert_eq!(tag.len(), 16);
        assert!(tag.chars().all(|c| c.is_ascii_hexdigit()));
        // non-ask notifications use short duration
        let done = spec_for_with(&json!({"title":"T","body":"Finished","kind":"done","key":"done-1"}), "windows", None);
        assert_eq!(done.env.iter().find(|(k, _)| k == "BP_NOTIFY_DURATION").unwrap().1, "short");
        // answered ask dismisses the matching tag in Windows Action Center
        let c = close_spec_for_with("ask-t1", tag, "windows", None).unwrap();
        assert!(c.prog.to_ascii_lowercase().ends_with("powershell.exe"));
        assert!(c.args.windows(2).any(|w| w == ["-WindowStyle", "Hidden"]), "{:?}", c.args);
        assert!(c.args.last().unwrap().contains("History.Remove"));
        assert_eq!(c.env.iter().find(|(k, _)| k == "BP_NOTIFY_TAG").unwrap().1, tag);
        assert_eq!(c.env.iter().find(|(k, _)| k == "BP_NOTIFY_AUMID").unwrap().1, WIN_AUMID);
        assert!(close_spec_for_with("", "", "windows", None).is_none());
    }
    #[test] fn mark_all_as_read_withdraws_every_toast_with_one_command() {
        let c = close_all_spec("windows", None).unwrap();
        assert!(c.args.last().unwrap().contains("History.RemoveGroup"));
        assert_eq!(c.env.iter().find(|(k, _)| k == "BP_NOTIFY_GROUP").unwrap().1, WIN_GROUP);
        // elsewhere, and under the override, each one shown is closed by its key
        assert!(close_all_spec("linux", None).is_none() && close_all_spec("macos", None).is_none());
        assert!(close_all_spec("windows", Some("/tmp/fake-notify")).is_none());
        remember_shown("all-a".into(), "1".into()); remember_shown("all-b".into(), "2".into());
        let keys = shown_keys();
        assert!(["all-a", "all-b"].iter().all(|k| keys.iter().any(|s| s == k)), "{keys:?}");
    }
    /* i18n-ok: test assertion */ #[test] fn macos_uses_osascript_argv_and_override_cmd_wins_everywhere() {
        let f = json!({"title":"T \"quoted\"","body":"Needs you: check"});
        let m = spec_for_with(&f, "macos", None);
        assert_eq!(m.prog, "osascript");
        assert_eq!(&m.args[2..], ["--".to_string(), "T \"quoted\"".to_string(), "Needs you: check".to_string()]);
        assert!(close_spec_for_with("ask-t1", "1", "macos", None).is_none());
        for os in ["windows", "macos", "linux"] {
            let o = spec_for_with(&f, os, Some("/tmp/fake-notify"));
            assert_eq!(o.prog, "/tmp/fake-notify");
            assert_eq!(&o.args[3..], ["T \"quoted\"".to_string(), "Needs you: check".to_string()]);
            let oc = close_spec_for_with("ask-t1", "", os, Some("/tmp/fake-notify")).unwrap();
            assert_eq!(oc.prog, "/tmp/fake-notify");
            assert_eq!(oc.args, ["--close", "ask-t1"]);
        }
    }
    /* i18n-ok: test assertion */ #[test] fn deep_link_url_and_parse_roundtrip_all_targets() {
        let u = deep_link_url(&json!({"thread":"t1","ask":"a7","sub":"call_2","key":"ask-t1"}));
        assert_eq!(u, "backplane://thread/t1?ask=a7&sub=call_2");
        let t = parse_target_url(&u).unwrap();
        assert_eq!((t.thread.as_str(), t.ask.as_str(), t.sub.as_str(), t.secret), ("t1", "a7", "call_2", false));

        let su = deep_link_url(&json!({"thread":"t2","key":"secret-API_KEY"}));
        assert_eq!(su, "backplane://thread/t2?secret=1");
        let st = parse_target_url(&su).unwrap();
        assert_eq!((st.thread.as_str(), st.secret), ("t2", true));

        let ru = deep_link_url(&json!({"room":"r99","thread":"t1"}));
        assert_eq!(ru, "backplane://room/r99");
        assert_eq!(parse_target_url(&ru).unwrap().room, "r99");

        let au = deep_link_url(&json!({"link":"account:claude-1","thread":"t1"}));
        assert_eq!(au, "backplane://account/claude-1");
        assert_eq!(parse_target_url(&au).unwrap().account, "claude-1");

        let set_t = parse_target_url("backplane://settings/notifications").unwrap();
        assert_eq!(set_t.settings, "notifications");
    }
    /* i18n-ok: test assertion */ #[test] fn instance_server_forwards_deep_link_and_rejects_wrong_token() {
        let dir = crate::tmp::dir("instance-ipc");
        let file = dir.join("gpui-instance.json");
        let (tx, rx) = std::sync::mpsc::channel();
        let (port, _token) = start_instance_server_at(file.clone(), move |url| {
            let _ = tx.send(url);
        }).expect("server binds");

        // Wrong token must be ignored
        let mut bad = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let _ = writeln!(bad, "wrongtoken backplane://thread/evil");
        drop(bad);
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());

        // Even authenticated handoffs may only open a destination, never a pairing invitation.
        let mut pair = TcpStream::connect(("127.0.0.1", port)).unwrap();
        writeln!(pair, "{_token} backplane://pair?url=test").unwrap();
        drop(pair);
        assert!(!try_forward_to_running_at(&file, "backplane://thread/t1\nmore"));
        assert!(!try_forward_to_running_at(&file, &format!("backplane://thread/{}", "x".repeat(4096))));
        // Matching token via file forwards cleanly
        assert!(try_forward_to_running_at(&file, "backplane://thread/t1?ask=a7&sub=c1"));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "backplane://thread/t1?ask=a7&sub=c1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
