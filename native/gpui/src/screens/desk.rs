//! The desk's side of alerts: the window tells the hub which thread it shows and whether
//! it has the focus (`desk.look`) when either changes and at most once a minute while focused; a `{"t":"notify"}` frame the hub sends to the desk used
//! last becomes a desktop notification (`notify-send`, or the program BACKPLANE_GPUI_NOTIFY_CMD names: a test sets it to record the call).
use crate::{hub::Command, Backplane};
use gpui::{Context, Window};
use serde_json::{json, Value};
use std::sync::Mutex;

pub const BEAT_S: u64 = 60;
static LAST: Mutex<(String, String, bool, u64)> = Mutex::new((String::new(), String::new(), false, 0));

pub fn said(thread: &str, focused: bool) -> String { format!("{} {}", if focused { "1" } else { "0" }, thread) }
/// Desk.due: when the thread or the focus changed since it last spoke (or never has), or a beat has passed with the focus.
pub fn due(last: &str, last_at: u64, thread: &str, focused: bool, now: u64) -> bool { last.is_empty() || last != said(thread, focused) || (focused && now >= last_at + BEAT_S) }
/// The thread actually on screen in this window: empty while a project home page, swarm room, settings, or setup covers it.
pub fn viewed_thread(selected: &str, project_page: bool, swarm_over: bool, settings_open: bool, setup_open: bool) -> String {
    if project_page || swarm_over || settings_open || setup_open { String::new() } else { crate::screens::attach::raw_id(selected).to_string() }
}
/// Clear remembered state (called on hub reconnect) so the next frame reports `desk.look` immediately.
pub fn reset() {
    let mut l = LAST.lock().unwrap();
    *l = (String::new(), String::new(), false, 0);
}
/// Periodic heartbeat while the window stays focused on a thread with no root repaints (zero UI invalidation).
pub fn heartbeat(tx: &tokio::sync::mpsc::Sender<Command>) {
    let t = now();
    let mut l = LAST.lock().unwrap();
    if l.0.is_empty() || !l.2 || t < l.3 + BEAT_S { return }
    let thread = l.1.clone();
    if tx.try_send(Command::Rpc("desk.look".into(), crate::screens::settings::Secret(json!({"thread": thread, "focused": true})), "desk")).is_ok() {
        l.3 = t;
    }
}

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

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
    let (focused, t) = (window.is_window_active(), now());
    let mut l = LAST.lock().unwrap();
    if !due(&l.0, l.3, &thread, focused, t) { return }
    if this.tx.try_send(Command::Rpc("desk.look".into(), crate::screens::settings::Secret(json!({"thread": thread, "focused": focused})), "desk")).is_ok() {
        *l = (said(&thread, focused), thread, focused, t);
    }
}

/// The notify frame's command line: program and arguments.
pub fn command(f: &Value) -> (String, Vec<String>) {
    let title = crate::i18n::trs(f["title"].as_str().unwrap_or("Backplane")); let body = crate::i18n::trs(f["body"].as_str().unwrap_or(""));
    let prog = std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").unwrap_or_else(|_| "notify-send".into());
    (prog, vec!["--app-name=Backplane".into(), "--print-id".into(), "--".into(), title.chars().take(200).collect(), body.chars().take(400).collect()])
}
/// The notifications shown, by the alert's key: the id notify-send printed, so an answered need can close its own (bounded).
static SHOWN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// Shows the notification and keeps its id under the alert's key; a missing notify-send is not an error.
pub fn show(f: &Value) {
    if f["sound"].as_bool().unwrap_or(true) {
        super::sound::play_alert();
    }
    let (prog, args) = command(f);
    eprintln!("GPUI_LOG {}", json!({"notify": f["kind"], "thread": f["thread"]}));
    let key = f["key"].as_str().unwrap_or("").to_string();
    let mut cmd = std::process::Command::new(prog);
    crate::launch::no_window(&mut cmd);
    let _ = cmd.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().map(|c| {
        std::thread::spawn(move || {
            let Ok(o) = c.wait_with_output() else { return };
            let id = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if key.is_empty() { return }
            let mut v = SHOWN.lock().unwrap(); v.retain(|(k, _)| *k != key); v.push((key, id)); if v.len() > 64 { v.remove(0); }
        });
    });
}
/// The command that closes a shown notification: the session bus's CloseNotification for its id, or, with BACKPLANE_GPUI_NOTIFY_CMD (a test's
/// recorder), that program with `--close <key>`.
pub fn close_command(key: &str, id: &str) -> Option<(String, Vec<String>)> {
    if let Ok(p) = std::env::var("BACKPLANE_GPUI_NOTIFY_CMD") { return Some((p, vec!["--close".into(), key.into()])) }
    let id: u32 = id.parse().ok()?;
    Some(("gdbus".into(), ["call", "--session", "--dest", "org.freedesktop.Notifications", "--object-path", "/org/freedesktop/Notifications", "--method",
        "org.freedesktop.Notifications.CloseNotification", &id.to_string()].iter().map(|s| s.to_string()).collect()))
}
/// `{"t":"notify.clear","key"}`: the need it told about was answered, so its notification goes.
pub fn clear(f: &Value) {
    let key = f["key"].as_str().unwrap_or("");
    let id = { let mut v = SHOWN.lock().unwrap(); let i = v.iter().position(|(k, _)| k == key); i.map(|i| v.remove(i).1) };
    eprintln!("GPUI_LOG {}", json!({"notify_clear": key, "shown": id.is_some()}));
    let Some((prog, args)) = id.as_deref().and_then(|id| close_command(key, id)).or_else(|| std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").ok().map(|p| (p, vec!["--close".into(), key.to_string()]))) else { return };
    let mut cmd = std::process::Command::new(prog);
    crate::launch::no_window(&mut cmd);
    let _ = cmd.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map(|mut c| { std::thread::spawn(move || { let _ = c.wait(); }); });
}

#[cfg(test)] mod tests { use super::*;
    #[test] fn speaks_on_a_change_and_each_beat_only_while_focused() {
        let s = said("t1", true);
        /* i18n-ok: a name */ assert!(due("", 0, "t1", true, 10), "never spoke");
        /* i18n-ok: a name */ assert!(!due(&s, 10, "t1", true, 50)); assert!(due(&s, 10, "t1", true, 70), "a beat");
        /* i18n-ok: a name */ assert!(due(&s, 10, "t2", true, 11), "another thread"); assert!(due(&s, 10, "t1", false, 11), "lost the focus");
        /* i18n-ok: a name */ assert!(!due(&said("t1", false), 10, "t1", false, 500), "unfocused: no beat");
        assert_eq!(viewed_thread("p1|t1", false, false, false, false), "t1");
        assert_eq!(viewed_thread("p1|t1", true, false, false, false), "");
        assert_eq!(viewed_thread("p1|t1", false, true, false, false), "");
        assert_eq!(viewed_thread("p1|t1", false, false, true, false), "");
        assert_eq!(viewed_thread("p1|t1", false, false, false, true), "");
    }
    /* i18n-ok: a name */ #[test] fn the_command_carries_title_and_body() { let (_, a) = command(&json!({"title":"T","body":"B"})); assert_eq!(a[3..], ["T".to_string(), "B".to_string()]); assert!(a.contains(&"--print-id".to_string()), "the id, to close it later"); }
    #[test] fn an_answered_need_closes_its_notification_by_id() {
        if std::env::var("BACKPLANE_GPUI_NOTIFY_CMD").is_ok() { return }
        let (p, a) = close_command("ask-t1", "42").unwrap(); assert_eq!(p, "gdbus"); assert_eq!(a.last().unwrap(), "42"); assert!(a.contains(&"org.freedesktop.Notifications.CloseNotification".to_string()));
        /* i18n-ok: a name */ assert!(close_command("ask-t1", "").is_none(), "no id printed: nothing to close");
    }
}
