//! The desk's side of alerts: the window tells the hub which thread it shows and whether
//! it has the focus (`desk.look`) when either changes and at most once a minute while focused; a `{"t":"notify"}` frame the hub sends to the desk used
//! last becomes a native desktop notification (Windows 10/11 WinRT toast, macOS Notification Center via `osascript`, Linux `notify-send`, or the program
//! `BACKPLANE_GPUI_NOTIFY_CMD` names for tests and custom setups).
use crate::{hub::Command, Backplane};
use gpui::{Context, Window};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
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
            let dir = std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("Backplane");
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

/// Static PowerShell 5.1 script for Windows 10/11 native WinRT Toast notifications.
/// Reads every dynamic string from environment variables (`BP_NOTIFY_*`) and populates DOM text nodes via
/// `CreateTextNode`, preventing both shell and XML injection.
const WIN_SHOW_PS: &str = concat!(
    "$ErrorActionPreference='Stop';",
    "$a=$env:BP_NOTIFY_AUMID;",
    "$r=\"HKCU:\\Software\\Classes\\AppUserModelId\\$a\";",
    "if(-not(Test-Path $r)){New-Item -Path $r -Force|Out-Null};", // i18n-ok: a system name or script, never drawn
    "if((Get-ItemProperty -Path $r -Name DisplayName -ErrorAction SilentlyContinue).DisplayName -ne 'Backplane'){New-ItemProperty -Path $r -Name DisplayName -Value 'Backplane' -PropertyType String -Force|Out-Null};", // i18n-ok: a system name or script, never drawn
    "if($env:BP_NOTIFY_ICON -and (Test-Path $env:BP_NOTIFY_ICON)){if((Get-ItemProperty -Path $r -Name IconUri -ErrorAction SilentlyContinue).IconUri -ne $env:BP_NOTIFY_ICON){New-ItemProperty -Path $r -Name IconUri -Value $env:BP_NOTIFY_ICON -PropertyType String -Force|Out-Null}};", // i18n-ok: a system name or script, never drawn
    "[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;",
    "[Windows.Data.Xml.Dom.XmlDocument,Windows.Data.Xml.Dom.XmlDocument,ContentType=WindowsRuntime]|Out-Null;",
    "$dur=if($env:BP_NOTIFY_DURATION -eq 'long'){'long'}else{'short'};", // i18n-ok: a system name or script, never drawn
    "$x=New-Object Windows.Data.Xml.Dom.XmlDocument;", // i18n-ok: a system name or script, never drawn
    "$x.LoadXml(\"<toast duration=`\"$dur`\"><visual><binding template=`\"ToastGeneric`\"><text/><text/></binding></visual><audio silent=`\"true`\"/></toast>\");", // i18n-ok: a system name or script, never drawn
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
        Some((payload(thread, focused, interacted), next))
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
pub fn payload(thread: &str, focused: bool, interacted_at_ms: u64) -> Value {
    json!({"thread": thread, "focused": focused, "interacted_at_ms": interacted_at_ms, "kind": "desktop"})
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
    if tx.try_send(Command::Rpc("desk.look".into(), crate::screens::settings::Secret(payload(&thread, true, t_ms)), "desk")).is_ok() {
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
    if tx.try_send(Command::Rpc("desk.look".into(), crate::screens::settings::Secret(payload(&thread, true, interacted)), "desk")).is_ok() {
        l.last_sent_ms = t_ms;
    }
}

fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) }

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

/// Build the notification command specification for `os` (`"windows"`, `"macos"`, `"linux"`), honoring
/// `override_cmd` (`BACKPLANE_GPUI_NOTIFY_CMD`) first on every platform.
pub fn spec_for_with(f: &Value, os: &str, override_cmd: Option<&str>) -> NotifySpec {
    let title = sanitize_text(&crate::i18n::trs(f["title"].as_str().unwrap_or("Backplane")), 200);
    let title = if title.is_empty() { "Backplane".to_string() } else { title };
    let body = sanitize_text(&crate::i18n::trs(f["body"].as_str().unwrap_or("")), 400);
    if let Some(prog) = override_cmd.filter(|p| !p.is_empty()) {
        return NotifySpec {
            prog: prog.to_string(),
            args: vec!["--app-name=Backplane".into(), "--print-id".into(), "--".into(), title, body],
            env: vec![],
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
            if let Some(icon) = win_icon_path() {
                env.push(("BP_NOTIFY_ICON".into(), icon.to_string_lossy().into_owned())); // i18n-ok: a system name or script, never drawn
            }
            NotifySpec {
                prog: windows_powershell(),
                args: vec![
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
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
        _ => NotifySpec {
            prog: "notify-send".into(),
            args: vec!["--app-name=Backplane".into(), "--print-id".into(), "--".into(), title, body],
            env: vec![],
        },
    }
}
/// Build the notification command specification for `os`, reading `BACKPLANE_GPUI_NOTIFY_CMD` from the environment.
pub fn spec_for(f: &Value, os: &str) -> NotifySpec {
    let over = std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").ok();
    spec_for_with(f, os, over.as_deref())
}
/// The notify frame's command line: program and arguments for the current platform.
pub fn command(f: &Value) -> (String, Vec<String>) {
    let s = spec_for(f, current_os());
    (s.prog, s.args)
}
/// The notifications shown, by the alert's key: the id `notify-send` printed on Linux or the deterministic toast tag on Windows,
/// so an answered need can close its own (bounded).
static SHOWN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
fn remember_shown(key: String, id: String) {
    if key.is_empty() { return }
    let mut v = SHOWN.lock().unwrap();
    v.retain(|(k, _)| *k != key);
    v.push((key, id));
    if v.len() > 64 { v.remove(0); }
}
/// Shows the notification and keeps its id/tag under the alert's key; a missing notifier binary is not an error.
pub fn show(f: &Value) {
    if !is_enabled() {
        return;
    }
    if f["sound"].as_bool().unwrap_or(true) {
        super::sound::play_alert();
    }
    if crate::streamer::is_on() { return }
    let os = current_os();
    let spec = spec_for(f, os);
    eprintln!("GPUI_LOG {}", json!({"notify": f["kind"], "thread": f["thread"]}));
    let key = f["key"].as_str().unwrap_or("").to_string();
    let over = std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").ok().filter(|p| !p.is_empty()).is_some();
    if os == "windows" && !over && !key.is_empty() {
        remember_shown(key.clone(), win_tag(&key));
    }
    let mut cmd = std::process::Command::new(spec.prog);
    crate::launch::no_window(&mut cmd);
    for (k, v) in spec.env {
        cmd.env(k, v);
    }
    let _ = cmd.args(spec.args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().map(|c| {
        std::thread::spawn(move || {
            let Ok(o) = c.wait_with_output() else { return };
            if os == "windows" && !over { return }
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
/// The command that closes a shown notification on the current platform, or with `BACKPLANE_GPUI_NOTIFY_CMD` (`--close <key>`).
pub fn close_command(key: &str, id: &str) -> Option<(String, Vec<String>)> {
    close_spec_for(key, id, current_os()).map(|s| (s.prog, s.args))
}
/// `{"t":"notify.clear","key"}`: the need it told about was answered, so its notification goes.
pub fn clear(f: &Value) {
    let key = f["key"].as_str().unwrap_or("");
    let id = { let mut v = SHOWN.lock().unwrap(); let i = v.iter().position(|(k, _)| k == key); i.map(|i| v.remove(i).1) };
    eprintln!("GPUI_LOG {}", json!({"notify_clear": key, "shown": id.is_some()}));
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
    let _ = cmd.args(spec.args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map(|mut c| { std::thread::spawn(move || { let _ = c.wait(); }); });
}

#[cfg(test)]
mod tests { use super::*;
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
        assert_eq!(p["interacted_at_ms"], 123_456);
        assert_eq!(p["kind"], "desktop");
        assert_eq!(viewed_thread("p1|t1", false, false, false, false), "t1");
        assert_eq!(viewed_thread("p1|t1", true, false, false, false), "");
        assert_eq!(viewed_thread("p1|t1", false, true, false, false), "");
        assert_eq!(viewed_thread("p1|t1", false, false, true, false), "");
        assert_eq!(viewed_thread("p1|t1", false, false, false, true), "");
    }
    #[test] fn reconnect_preserves_stale_interacted_at_ms() {
        let s0 = DeskState::empty();
        // Initial focus sets interacted_at_ms = 1_000
        let (p1, mut s1) = s0.eval("t1", true, 1_000).expect("initial send");
        assert_eq!(p1["interacted_at_ms"], 1_000);
        // Simulate hub reconnect 2 hours later while window is still focused and user is away
        s1.needs_send = true;
        s1.last_sent_ms = 0;
        let (p2, s2) = s1.eval("t1", true, 7_201_000).expect("reconnect sends immediately");
        /* i18n-ok: test assertion */ assert_eq!(p2["interacted_at_ms"], 1_000, "reconnect must not fake fresh interaction");
        assert!(!s2.needs_send);
        // A real thread switch after reconnect DOES update interacted_at_ms
        let (p3, _) = s2.eval("t2", true, 7_205_000).expect("thread switch sends");
        assert_eq!(p3["interacted_at_ms"], 7_205_000);
    }
    /* i18n-ok: a name */ #[test] fn linux_command_carries_title_and_body_and_closes_by_id() {
        let s = spec_for_with(&json!({"title":"T","body":"B"}), "linux", None);
        assert_eq!(s.prog, "notify-send");
        assert_eq!(s.args[3..], ["T".to_string(), "B".to_string()]);
        assert!(s.args.contains(&"--print-id".to_string()), "the id, to close it later");
        let c = close_spec_for_with("ask-t1", "42", "linux", None).unwrap();
        assert_eq!(c.prog, "gdbus");
        assert_eq!(c.args.last().unwrap(), "42");
        assert!(c.args.contains(&"org.freedesktop.Notifications.CloseNotification".to_string()));
        /* i18n-ok: a name */ assert!(close_spec_for_with("ask-t1", "", "linux", None).is_none(), "no id printed: nothing to close");
    }
    /* i18n-ok: test assertion */ #[test] fn windows_toast_uses_env_vars_aumid_tag_and_dismisses_by_history() {
        let f = json!({"title":"Build <script> & \"quotes\"","body":"Needs you: Approve $(calc)\nline2","kind":"ask","key":"ask-t1"});
        let s = spec_for_with(&f, "windows", None);
        assert!(s.prog.to_ascii_lowercase().ends_with("powershell.exe"), "{}", s.prog);
        assert!(s.args.contains(&"-NoProfile".to_string()) && s.args.contains(&"-NonInteractive".to_string()));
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
        assert!(c.args.last().unwrap().contains("History.Remove"));
        assert_eq!(c.env.iter().find(|(k, _)| k == "BP_NOTIFY_TAG").unwrap().1, tag);
        assert_eq!(c.env.iter().find(|(k, _)| k == "BP_NOTIFY_AUMID").unwrap().1, WIN_AUMID);
        assert!(close_spec_for_with("", "", "windows", None).is_none());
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
    /* i18n-ok: test assertion */ #[test] fn enabled_toggle_roundtrips() {
        let was = is_enabled();
        set_enabled(false);
        assert!(!is_enabled());
        set_enabled(true);
        assert!(is_enabled());
        set_enabled(was);
    }
}
