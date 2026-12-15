//! The embedded KiCad and files changed on disk (Backplane KiCad bp.9: the fork watches the open board, schematic and its sheets). A file
//! written by an agent, a script or git is reloaded in place when nothing is unsaved (ET_DOCUMENT_RELOADED); over the person's unsaved
//! edits nothing is reloaded (ET_RELOAD_CONFLICT) and KiCad asks them in its own infobar. This module keeps what is waiting on the person
//! per project and publishes it as info `kicad.reload.<digest>` {project, conflicts: [file], last: {file, event, at}}, so the pane's row
//! says so too (and its Keep yours / Reload buttons answer through `editor.kicad.resolve` -> ResolveConflict).
use super::{embed, kserve as ks};
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{collections::{BTreeSet, HashMap}, sync::{Arc, Mutex, OnceLock, Weak}};

fn norm_file(p: &str) -> String {
    let mut s = p.replace('\\', "/");
    if s.as_bytes().get(1) == Some(&b':') && s.as_bytes()[0].is_ascii_alphabetic() {
        let lo = (s.as_bytes()[0].to_ascii_lowercase() as char).to_string();
        s.replace_range(0..1, &lo);
    }
    s
}

/// Per project: the files KiCad holds back because the person has unsaved edits in them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending { pub conflicts: BTreeSet<String>, pub last: Option<(String, &'static str)> }
impl Pending {
    /// An event from the fork: a conflict is waiting; a reload (by itself, or the person's Reload) clears that file.
    pub fn on(mut self, event: &str, file: &str) -> Self {
        if file.trim().is_empty() { return self }
        let nf = norm_file(file);
        match event {
            "conflict" => {
                if !self.conflicts.iter().any(|x| norm_file(x) == nf) { self.conflicts.insert(file.to_string()); }
                self.last = Some((file.to_string(), "conflict"));
            }
            "reloaded" => { self.conflicts.retain(|x| norm_file(x) != nf); self.last = Some((file.to_string(), "reloaded")); }
            "kept" => { self.conflicts.retain(|x| norm_file(x) != nf); self.last = Some((file.to_string(), "kept")); }
            _ => {}
        }
        self
    }
    pub fn to_json(&self, pro: &str, at: u64) -> Value {
        json!({"project": pro, "conflicts": self.conflicts.iter().collect::<Vec<_>>(),
               "last": self.last.as_ref().map(|(f, e)| json!({"file": f, "event": e, "at": at}))})
    }
}
/// The event kind of a fork event (ET_DOCUMENT_RELOADED=15, ET_RELOAD_CONFLICT=16), None for any other.
pub fn kind(ev: &Value) -> Option<&'static str> {
    match (ev["type"].as_str().unwrap_or(""), ev["type"].as_i64().unwrap_or(0)) { ("ET_DOCUMENT_RELOADED", _) | (_, 15) => Some("reloaded"), ("ET_RELOAD_CONFLICT", _) | (_, 16) => Some("conflict"), _ => None }
}

#[derive(Default)]
struct Entry {
    pending: Pending,
    at: u64,
    dirty: bool,
    publishing: bool,
}

static STATE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
fn state() -> &'static Mutex<HashMap<String, Entry>> { STATE.get_or_init(Default::default) }
static HUB: Mutex<Option<Weak<Hub>>> = Mutex::new(None);

#[cfg(test)]
pub(super) fn pending_for_test(pro: &str) -> Pending {
    state().lock().unwrap_or_else(|e| e.into_inner())[pro].pending.clone()
}

pub fn start(hub: &Arc<Hub>) { *HUB.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(hub)); hub.register_rpc(Arc::new(ReloadRpc)); }

struct PublishGuard {
    pro: String,
    armed: bool,
}
impl Drop for PublishGuard {
    fn drop(&mut self) {
        if self.armed {
            let mut m = state().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(e) = m.get_mut(&self.pro) {
                e.publishing = false;
            }
        }
    }
}

/// Run at most one serialized publisher task per project so rapid `conflict` -> `reloaded` bursts
/// coalesce and never overwrite a newer resolved state with an older out-of-order `hub.set_info`.
fn drain_publish(pro: String, hub: Arc<Hub>) -> impl std::future::Future<Output = ()> {
    // Arm before spawning so dropping an unpolled task also releases the publisher slot.
    let guard = PublishGuard { pro, armed: true };
    async move {
        let mut guard = guard;
        let key = format!("kicad.reload.{}", ks::digest(&guard.pro));
        loop {
            let payload = {
                let mut m = state().lock().unwrap_or_else(|e| e.into_inner());
                let Some(e) = m.get_mut(&guard.pro) else {
                    guard.armed = false;
                    break;
                };
                if !e.dirty {
                    e.publishing = false;
                    guard.armed = false;
                    break;
                }
                e.dirty = false;
                e.pending.to_json(&guard.pro, e.at).to_string()
            };
            hub.set_info(&key, &payload).await;
        }
    }
}

fn publish(pro: &str, event: &str, file: &str) {
    if file.trim().is_empty() || !matches!(event, "conflict" | "reloaded" | "kept") { return }
    let hub = HUB.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(Weak::upgrade);
    let spawn = {
        let mut m = state().lock().unwrap_or_else(|e| e.into_inner());
        let e = m.entry(pro.to_string()).or_default();
        e.pending = std::mem::take(&mut e.pending).on(event, file);
        e.at = crate::hub::now_ms();
        if hub.is_some() {
            e.dirty = true;
            if e.publishing { false } else { e.publishing = true; true }
        } else {
            false
        }
    };
    if spawn {
        if let Some(hub) = hub { tokio::spawn(drain_publish(pro.to_string(), hub)); }
    }
}

/// Clear any pending reload conflicts for `pro` (e.g. when its embedded KiCad session exits).
pub fn clear_project(pro: &str) {
    let hub = HUB.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(Weak::upgrade);
    let spawn = {
        let mut m = state().lock().unwrap_or_else(|e| e.into_inner());
        let Some(e) = m.get_mut(pro) else { return };
        if e.pending.conflicts.is_empty() && e.pending.last.is_none() { return }
        e.pending = Pending::default();
        e.at = crate::hub::now_ms();
        if hub.is_some() {
            e.dirty = true;
            if e.publishing { false } else { e.publishing = true; true }
        } else {
            false
        }
    };
    if spawn {
        if let Some(hub) = hub { tokio::spawn(drain_publish(pro.to_string(), hub)); }
    }
}
/// From the fork's events loop (embed.rs): true when the event was a reload one (handled here).
pub fn on_event(pro: &str, ev: &Value) -> bool {
    let Some(k) = kind(ev) else { return false };
    publish(pro, k, ev["detail"].as_str().unwrap_or(""));
    true
}

/// `editor.kicad.resolve {project, file, choice: keep|reload}`: the person's answer from Backplane's row (KiCad's own infobar does the same).
pub struct ReloadRpc;
impl RpcHandler for ReloadRpc {
    fn methods(&self) -> &'static [&'static str] { &["editor.kicad.resolve"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let err = |e: &str| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
            let (raw, file, choice) = (p["project"].as_str().unwrap_or(""), p["file"].as_str().unwrap_or(""), p["choice"].as_str().unwrap_or(""));
            let cc = match choice { "keep" => "CC_KEEP", "reload" => "CC_RELOAD", _ => return err("choice is keep or reload") };
            let pro = match embed::resolve_pro(raw) { Ok(p) => p, Err(e) => return err(&e) };
            if !super::known_root(hub, std::path::Path::new(&pro).parent().and_then(|p| p.to_str()).unwrap_or(""), "").await { return err("not in a project this hub knows") }
            let Some(gui) = embed::gui_route(&pro) else { return err("KiCad is not running") };
            let o = embed::gui_call(&gui, "kiapi.backplane.embed.ResolveConflict", json!({"path": file, "choice": cc})).await;
            if !o["ok"].as_bool().unwrap_or(false) { return err(&format!("ResolveConflict: {}", o["error"].as_str().unwrap_or(""))) }
            publish(&pro, if choice == "keep" { "kept" } else { "reloaded" }, file);
            vec![json!({"t":"reply","id":id,"ok":true,"result":o["message"].clone()})]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn conflicts_wait_until_the_person_answers_or_kicad_reloads() {
        let p = Pending::default().on("conflict", "/p/a.kicad_pcb").on("conflict", "/p/a.kicad_sch");
        assert_eq!(p.conflicts.len(), 2);
        let p = p.on("kept", "/p/a.kicad_pcb"); assert_eq!(p.conflicts.iter().collect::<Vec<_>>(), ["/p/a.kicad_sch"]);
        let p = p.on("reloaded", "/p/a.kicad_sch"); assert!(p.conflicts.is_empty()); assert_eq!(p.last, Some(("/p/a.kicad_sch".into(), "reloaded")));
        assert_eq!(p.to_json("/p/a.kicad_pro", 5)["last"]["event"], "reloaded");
        let w = Pending::default().on("conflict", r"C:\bp\proj\a.kicad_pcb").on("kept", "c:/bp/proj/a.kicad_pcb");
        assert!(w.conflicts.is_empty());
    }
    #[test] fn only_the_forks_reload_events_are_ours() {
        assert_eq!(kind(&json!({"type": "ET_RELOAD_CONFLICT"})), Some("conflict")); assert_eq!(kind(&json!({"type": 15})), Some("reloaded"));
        assert_eq!(kind(&json!({"type": "ET_SELECTION_CHANGED"})), None);
    }
    #[test] fn empty_file_paths_are_ignored() {
        let p = Pending::default().on("conflict", "").on("conflict", "   ");
        assert!(p.conflicts.is_empty(), "empty paths must never enter conflicts");
        assert!(p.last.is_none());
    }
    #[tokio::test] async fn cancelling_before_the_first_poll_releases_the_publisher() {
        let home = crate::plat::tmp::dir("reload-guard");
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "test".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let pro = "/tmp/reload-guard-proj/board.kicad_pro";
        {
            let mut m = state().lock().unwrap_or_else(|e| e.into_inner());
            let e = m.entry(pro.to_string()).or_default();
            e.publishing = true;
        }
        drop(drain_publish(pro.to_string(), hub));
        let m = state().lock().unwrap_or_else(|e| e.into_inner());
        assert!(!m[pro].publishing, "drop guard must clear publishing so future updates are not wedged");
    }
    #[tokio::test] async fn rapid_conflict_then_reload_publishes_final_resolved_state_in_order() {
        use crate::{hub::Cfg, presenter::Canned};
        let home = crate::plat::tmp::dir("reload-order");
        let cfg = Cfg { home: home.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        start(&hub);
        let pro = "/tmp/reload-order-proj/board.kicad_pro";
        let key = format!("kicad.reload.{}", ks::digest(pro));
        for i in 0..20 {
            let f = format!("/tmp/reload-order-proj/s{i}.kicad_pcb");
            publish(pro, "conflict", &f);
            publish(pro, "reloaded", &f);
        }
        let dl = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut last_val = Value::Null;
        while tokio::time::Instant::now() < dl {
            if let Some(raw) = hub.log_info().get(&key).and_then(Value::as_str) {
                if let Ok(v) = serde_json::from_str::<Value>(raw) {
                    last_val = v;
                    if last_val["conflicts"].as_array().is_some_and(|a| a.is_empty())
                        && last_val["last"]["file"] == "/tmp/reload-order-proj/s19.kicad_pcb"
                        && last_val["last"]["event"] == "reloaded" {
                        break;
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(last_val["conflicts"], json!([]), "final published state must have no stale conflicts: {last_val}");
        assert_eq!(last_val["last"]["file"], "/tmp/reload-order-proj/s19.kicad_pcb");
        assert_eq!(last_val["last"]["event"], "reloaded");

        // Now add a conflict and verify clear_project clears it and publishes empty conflicts.
        publish(pro, "conflict", "/tmp/reload-order-proj/a.kicad_pcb");
        clear_project(pro);
        let dl = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while tokio::time::Instant::now() < dl {
            if let Some(raw) = hub.log_info().get(&key).and_then(Value::as_str) {
                if let Ok(v) = serde_json::from_str::<Value>(raw) {
                    last_val = v;
                    if last_val["conflicts"].as_array().is_some_and(|a| a.is_empty()) && last_val["last"].is_null() {
                        break;
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(last_val["conflicts"], json!([]), "clear_project must clear conflicts: {last_val}");
        assert!(last_val["last"].is_null(), "clear_project must clear last: {last_val}");
    }
}
