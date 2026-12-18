//! Alert delivery: when an `alert.<thread>` record with a kind is committed,
//! the webhook (settings::webhook) is posted, and the desk used last gets `{"t":"notify"}` as a desktop notification, unless a focused desk in use
//! is showing the thread and the kind is one a watching desk holds (ask, done, fail, merged: never a note or a reminder).
//! A desk (the GPUI window, the web page) says where it is with `desk.look {thread, focused}` on connect, on a change and every `BEAT_S` seconds
//! while in use. The same record is a phone push of its own unless a focused desk in use shows the thread (0.14's rule; push/mod.rs `alert` holds the push policy);
//! the uberbot's own orders reach the phones as before. Not ported here: the Live Activity, and the owner's other machines
//! (`Far.note.*`, the net lane). The body of a done/fail alert with no text of its own is "Finished"/"Failed".
use crate::{api::{Caller, Fut, Observer, RpcHandler}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, Mutex}};

/// Desk.window: how long a focused desk counts as watching with no input (seconds).
pub const WINDOW_S: u64 = 180;
/// Desk.beat: how often a desk in use says its look again.
pub const BEAT_S: u64 = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub thread: String,
    pub focused: bool,
    pub at: u64,
    /// Last user interaction timestamp (unix seconds); defaults to `at` when focused for legacy clients.
    pub active_at: u64,
    /// Client surface: `"desktop"`, `"web"`, `"mobile"`, or `""` (treated as `"desktop"`).
    pub kind: String,
}
impl Look {
    /// True for desktop/web clients that can suppress/defer mobile pushes (`"mobile"` never suppresses itself).
    pub fn is_desk(&self) -> bool { self.kind != "mobile" }
    /// Look.sees: a focused desk showing the thread, heard from inside the window.
    pub fn sees(&self, thread: &str, now: u64) -> bool { self.is_desk() && self.focused && self.thread == thread && now < self.at + WINDOW_S }
    /// True when this desktop/web session is focused AND had user interaction within `timeout_s` seconds.
    /// When `timeout_s == 0`, active-session deferral is disabled (always returns false).
    pub fn active(&self, now: u64, timeout_s: u64) -> bool {
        if timeout_s == 0 || !self.is_desk() || !self.focused || self.active_at == 0 { return false }
        let hb_window = WINDOW_S.max(timeout_s.saturating_add(BEAT_S));
        now < self.active_at.saturating_add(timeout_s) && now < self.at.saturating_add(hb_window)
    }
    /// True when this desktop/web session is actively focused on `thread` within `timeout_s`.
    pub fn sees_active(&self, thread: &str, now: u64, timeout_s: u64) -> bool {
        !thread.is_empty() && self.thread == thread && self.active(now, timeout_s)
    }
}
/// Presence classification of connected desktop/web sessions relative to a target thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    /// No desktop/web session is focused and active within `timeout_s` (or `timeout_s == 0`).
    Away,
    /// At least one active focused desktop/web session is currently viewing `thread`.
    ActiveSameThread,
    /// At least one active focused desktop/web session is open, viewing a different thread (or none).
    ActiveOtherThread,
}
/// Evaluate desktop/web presence for `thread` at `now` with `timeout_s`.
pub fn presence_state(desks: &[(u64, Look)], thread: &str, now: u64, timeout_s: u64) -> Presence {
    if timeout_s == 0 { return Presence::Away }
    let mut any_active = false;
    for (_, l) in desks {
        if l.active(now, timeout_s) {
            if !thread.is_empty() && l.thread == thread { return Presence::ActiveSameThread }
            any_active = true;
        }
    }
    if any_active { Presence::ActiveOtherThread } else { Presence::Away }
}
/// Desk.seen over every desk.
pub fn seen(desks: &[(u64, Look)], thread: &str, now: u64) -> bool { desks.iter().any(|(_, l)| l.sees(thread, now)) }
/// All threads currently viewed on any focused client within `WINDOW_S`.
pub fn viewed(desks: &[(u64, Look)], now: u64) -> std::collections::HashSet<String> {
    desks.iter().filter(|(_, l)| l.focused && !l.thread.is_empty() && now < l.at + WINDOW_S).map(|(_, l)| l.thread.clone()).collect()
}
/// What a phone says of an alert (0.14's Push.alert.body): the record's own text (an ask, a merge, a note), else the last reply's first line, "Finished" when there is
/// none, "Failed" for a failure.
pub fn phone_body(kind: &str, text: &str, last: &str) -> String {
    if matches!(kind, "ask" | "merged") || !text.is_empty() { return body(kind, text) }
    if kind == "fail" { return "Failed".into() }
    let line: String = last.trim().lines().next().unwrap_or("").trim().chars().take(180).collect();
    if line.is_empty() { "Finished".into() } else { line }
}
/// Desk.lead: the desk used last.
pub fn lead(desks: &[(u64, Look)]) -> Option<u64> { desks.iter().fold(None::<(u64, u64)>, |best, (c, l)| match best { Some((_, at)) if l.at <= at => best, _ => Some((*c, l.at)) }).map(|(c, _)| c) }
/// Alert.holds: kinds a watching desk holds.
pub fn holds(kind: &str) -> bool { matches!(kind, "ask" | "done" | "fail" | "merged") }
/// The record `kind\tkey\tsettled\tstamp\ttext`.
pub fn parse(v: &str) -> (String, String, String) { let mut f = v.splitn(5, '\t'); let kind = f.next().unwrap_or("").to_string(); let key = f.next().unwrap_or("").to_string(); let text = f.nth(2).unwrap_or("").to_string(); (kind, key, text) }
/// Full parse of `kind\tkey\tsettled\tstamp\ttext`, preserving `stamp` so distinct turns on the same thread get distinct deterministic IDs while replays share the same ID.
pub fn parse_stamped(v: &str) -> (String, String, String, String) {
    let mut f = v.splitn(5, '\t');
    let kind = f.next().unwrap_or("").to_string();
    let key = f.next().unwrap_or("").to_string();
    let _settled = f.next();
    let stamp = f.next().unwrap_or("").to_string();
    let text = f.next().unwrap_or("").to_string();
    (kind, key, stamp, text)
}
/// Push.alert.body.k without the last reply's line: a note, an ask or a merge says its own text.
pub fn body(kind: &str, text: &str) -> String {
    match kind {
        "merged" => format!("Merged: {}", if text.is_empty() { "its branch" } else { text }),
        "ask" => if text.is_empty() { "Needs you".into() } else { format!("Needs you: {text}") },
        "fail" => if text.is_empty() { "Failed".into() } else { text.into() },
        _ => if text.is_empty() { "Finished".into() } else { text.lines().next().unwrap_or("").chars().take(180).collect() },
    }
}
/// Canonical `backplane://` deep-link URL for a notification target (`account:<id>`, `backplane://...`,
/// `room`, or `thread` with optional `ask` / `sub` query parameters).
pub fn deep_link(thread: &str, ask: &str, sub: &str, room: &str, link: &str) -> String {
    use crate::md::refs::pct;
    let link = link.trim();
    if let Some(acct) = link.strip_prefix("account:").filter(|s| !s.is_empty()) {
        return format!("backplane://account/{}", pct(acct));
    }
    if link.starts_with("backplane://") || link.starts_with("bpgpui://") || link.starts_with("backplane-gpui://") {
        return link.to_string();
    }
    if !room.trim().is_empty() {
        return format!("backplane://room/{}", pct(room.trim()));
    }
    let thread = thread.trim();
    if thread.is_empty() {
        return String::new();
    }
    let mut u = format!("backplane://thread/{}", pct(thread));
    let mut sep = '?';
    if !ask.trim().is_empty() {
        u.push(sep);
        u.push_str("ask=");
        u.push_str(&pct(ask.trim()));
        sep = '&';
    }
    if !sub.trim().is_empty() {
        u.push(sep);
        u.push_str("sub=");
        u.push_str(&pct(sub.trim()));
    }
    u
}

/// Desk.notify
pub fn frame(thread: &str, title: &str, body: &str, kind: &str, key: &str) -> Value {
    frame_target(thread, title, body, kind, key, "", "", "", "")
}

/// Desk.notify with full deep-link routing metadata (`ask`, `sub`, `room`, `link`, and canonical `url`).
pub fn frame_target(
    thread: &str,
    title: &str,
    body: &str,
    kind: &str,
    key: &str,
    ask: &str,
    sub: &str,
    room: &str,
    link: &str,
) -> Value {
    let mut url = deep_link(thread, ask, sub, room, link);
    if key.starts_with("secret-") && url.starts_with("backplane://thread/") {
        url.push_str(if url.contains('?') { "&secret=1" } else { "?secret=1" });
    }
    let mut f = json!({"t":"notify","thread":thread,"title":title,"body":body,"kind":kind,"key":key,"ask":ask,"link":link,"url":url});
    if !sub.is_empty() { f["sub"] = json!(sub); }
    if !room.is_empty() { f["room"] = json!(room); }
    f
}

/// The clear frame a desk gets when the need it was told about is answered: it closes that notification.
pub fn clear_frame(thread: &str, key: &str) -> Value { json!({"t":"notify.clear","thread":thread,"key":key}) }

#[derive(Default)]
pub struct Desks { looks: Mutex<HashMap<u64, Look>>, needs: Mutex<Needs>, secrets: Mutex<HashMap<String, (u64, String)>>,
    /// test only: the alert tasks in flight (`idle`)
    #[cfg(test)] busy: Arc<std::sync::atomic::AtomicUsize> }
/// Test only: an alert task in flight, counted from before it is spawned until it ends
#[cfg(test)] struct Held(Arc<std::sync::atomic::AtomicUsize>);
#[cfg(test)] impl Drop for Held { fn drop(&mut self) { self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); } }
#[cfg(test)] impl Desks {
    fn held(&self) -> Held { self.busy.fetch_add(1, std::sync::atomic::Ordering::SeqCst); Held(self.busy.clone()) }
    /// every alert task the records so far started is done (an order it makes is committed). Bounded at 180 s.
    pub async fn idle(&self) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(180);
        while self.busy.load(std::sync::atomic::Ordering::SeqCst) > 0 { assert!(std::time::Instant::now() < end, "the desk alerts never settled"); tokio::time::sleep(std::time::Duration::from_millis(30)).await }
    }
}
/// The desk notification of a secret an agent asked for (`secret.ask.<name>`): the secret, what for, the thread that waits; its key closes it when the request ends.
pub fn secret_frame(name: &str, purpose: &str, thread: &str, title: &str) -> Value {
    frame(thread, if title.is_empty() { "Backplane" } else { title }, &crate::push::secret_say(name, purpose, title, false).replace("Tap to enter it.", "Enter it in the masked box there."), "ask", &format!("secret-{name}"))
}
/// What a desk was told about asks: the open asks' threads, and per thread the desk and key of its ask notification (bounded).
#[derive(Default)]
pub struct Needs { open: HashMap<String, (String, u64)>, sequence: u64, told: HashMap<String, (u64, String)> }
impl Needs {
    pub fn opened(&mut self, id: &str, thread: &str) { if self.open.len() > 4096 { self.open.clear() } self.sequence += 1; self.open.insert(id.into(), (thread.into(), self.sequence)); }
    pub fn told(&mut self, thread: &str, client: u64, key: &str) { if self.told.len() > 4096 { self.told.clear() } self.told.insert(thread.into(), (client, key.into())); }
    /// An ask closed: the desk to clear and the key, once its thread has no other ask open.
    pub fn closed(&mut self, id: &str) -> Option<(String, u64, String)> {
        let (thread, _) = self.open.remove(id)?;
        if self.open.values().any(|(t, _)| *t == thread) { return None }
        self.told.remove(&thread).map(|(c, k)| (thread, c, k))
    }
    /// An open ask of the thread, if one is known (the phone's alert is cleared when it closes).
    pub fn ask_of(&self, thread: &str) -> String { self.open.iter().filter(|(_, (t, _))| t == thread).max_by_key(|(_, (_, seq))| *seq).map(|(id, _)| id.clone()).unwrap_or_default() }
}
impl Desks {
    pub fn new() -> Arc<Desks> { Arc::new(Desks::default()) }
    /// The looks of desks still connected.
    pub fn live(&self, hub: &Hub) -> Vec<(u64, Look)> { let mut m = self.looks.lock().unwrap(); m.retain(|c, _| hub.is_attached(*c)); let mut v: Vec<_> = m.iter().map(|(c, l)| (*c, l.clone())).collect(); v.sort_by_key(|(c, _)| *c); v }
    pub fn say(&self, client: u64, thread: &str, focused: bool, at: u64) {
        self.say_full(client, thread, focused, at, if focused { at } else { 0 }, "desktop");
    }
    pub fn say_full(&self, client: u64, thread: &str, focused: bool, at: u64, active_at: u64, kind: &str) {
        let k = match kind { "web" | "mobile" | "desktop" => kind, _ => "desktop" };
        self.looks.lock().unwrap().insert(client, Look { thread: thread.chars().take(200).collect(), focused, at, active_at, kind: k.into() });
    }
    pub fn presence(&self, hub: &Hub, thread: &str, now: u64, timeout_s: u64) -> Presence {
        presence_state(&self.live(hub), thread, now, timeout_s)
    }
    pub fn sessions_info(&self, hub: &Hub, now: u64, timeout_s: u64) -> Vec<Value> {
        self.live(hub).into_iter().filter(|(_, l)| l.is_desk()).map(|(_, l)| {
            let idle_s = if l.active_at == 0 { now } else { now.saturating_sub(l.active_at) };
            json!({
                "kind": if l.kind.is_empty() { "desktop" } else { &l.kind },
                "focused": l.focused,
                "thread": l.thread,
                "active": l.active(now, timeout_s),
                "idle_s": idle_s,
            })
        }).collect()
    }
    pub fn forget(&self, client: u64) { self.looks.lock().unwrap().remove(&client); }
}

pub fn start(hub: &Arc<Hub>) -> Arc<Desks> {
    let d = hub.desks.clone();
    hub.register_rpc(Arc::new(DeskRpc(d.clone())));
    hub.register_observer(Arc::new(Alerts(d.clone())));
    d
}

struct DeskRpc(Arc<Desks>);
impl RpcHandler for DeskRpc {
    fn methods(&self) -> &'static [&'static str] { &["desk.look"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let raw = p.get("thread").and_then(Value::as_str).unwrap_or("");
            let thread = raw.rsplit('|').next().unwrap_or(raw);
            let focused = p.get("focused").and_then(Value::as_bool).unwrap_or(false);
            let kind = p.get("kind").and_then(Value::as_str).unwrap_or("desktop");
            let now = now_ms() / 1000;
            let active_at = if let Some(ms) = p.get("interacted_at_ms").and_then(Value::as_u64) {
                if ms == 0 { 0 } else { (ms / 1000).min(now) }
            } else if let Some(idle_ms) = p.get("idle_ms").and_then(Value::as_u64) {
                now.saturating_sub(idle_ms / 1000)
            } else if let Some(idle_s) = p.get("idle_s").and_then(Value::as_u64) {
                now.saturating_sub(idle_s)
            } else if p.get("active").and_then(Value::as_bool) == Some(false) {
                0
            } else if focused {
                now
            } else {
                0
            };
            self.0.say_full(who.client, thread, focused, now, active_at, kind);
            // Only an actively interacting focused desk marks a thread seen/read (an unattended idle window heartbeat must NOT cancel deferred pushes or mark threads read).
            let active_now = if focused && !thread.is_empty() && active_at > 0 {
                let timeout_s = crate::push::desk_timeout_s(hub.setting(crate::push::DESK_TIMEOUT).await.as_deref());
                let read_window = if timeout_s > 0 { timeout_s } else { WINDOW_S };
                now < active_at.saturating_add(read_window)
            } else {
                false
            };
            if active_now {
                if let Some(h) = hub.rpc_for("push.seen") { let _ = h.call(hub, who, &Value::Null, "push.seen", &json!({"thread":thread})).await; }
                if !hub.far().map_or(false, |f| f.has(thread)) {
                    let evs = if let Some(pol) = crate::statehost::policy_of(hub) {
                        pol.read(thread, now)
                    } else if let Some(pol) = crate::statehost::policies() {
                        pol.read(thread, now).await
                    } else {
                        vec![]
                    };
                    if !evs.is_empty() {
                        if let Ok(rt) = tokio::runtime::Handle::try_current() {
                            let hub_c = hub.clone();
                            #[cfg(test)] let held = self.0.held();
                            rt.spawn(async move {
                                #[cfg(test)] let _held = held;
                                let _ = hub_c.commit_many(&evs).await;
                            });
                        } else {
                            let _ = hub.commit_many(&evs).await;
                        }
                    }
                }
            }
            vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}

struct Alerts(Arc<Desks>);
impl Observer for Alerts {
    fn committed(&self, hub: &Arc<Hub>, events: &[Value], _first: u32) {
        for e in events {
            // a need answered: the desk that was told about it closes its notification
            if e["$"] == "AskOpened" { if let (Some(id), Some(th)) = (e["id"].as_str(), e["thread"].as_str()) { self.0.needs.lock().unwrap().opened(id, th); } continue }
            if e["$"] == "AskClosed" { if let Some((th, c, key)) = e["id"].as_str().and_then(|id| self.0.needs.lock().unwrap().closed(id)) { hub.push(c, clear_frame(&th, &key)); } continue }
            if e["$"] != "SettingSet" { continue }
            // a secret an agent waits on: the desk used last is told, whatever it shows (the box is easy to miss in a thread not open); its end closes the notification
            if let Some(name) = e["key"].as_str().and_then(|k| k.strip_prefix(crate::push::SECRET)) {
                let v = e["value"].as_str().unwrap_or("");
                if v.is_empty() { if let Some((c, th)) = self.0.secrets.lock().unwrap().remove(name) { hub.push(c, clear_frame(&th, &format!("secret-{name}"))); } continue }
                let b: Value = serde_json::from_str(v).unwrap_or(Value::Null);
                let (name, thread, purpose) = (name.to_string(), b["thread"].as_str().unwrap_or("").to_string(), b["purpose"].as_str().unwrap_or("").to_string());
                if self.0.secrets.lock().unwrap().contains_key(&name) || tokio::runtime::Handle::try_current().is_err() { continue }
                let (hub, desks) = (hub.clone(), self.0.clone());
                #[cfg(test)] let held = desks.held();
                tokio::spawn(async move {
                    #[cfg(test)] let _held = held;
                    let title = { let m = hub.model.read().await; m.threads.get(&thread).map(|t| t.title.clone()).unwrap_or_default() };
                    let Some(c) = lead(&desks.live(&hub)) else { return };
                    let mut f = secret_frame(&name, &purpose, &thread, &title);
                    f["sound"] = json!(crate::push::sound_on(hub.setting(crate::push::SOUND).await.as_deref()));
                    hub.push(c, f);
                    let mut m = desks.secrets.lock().unwrap(); if m.len() > 256 { m.clear() } m.insert(name, (c, thread));
                });
                continue
            }
            let Some(thread) = e["key"].as_str().and_then(|k| k.strip_prefix("alert.")) else { continue };
            let Some(v) = e["value"].as_str() else { continue };
            let (kind, key, stamp, text) = parse_stamped(v);
            if kind.is_empty() { continue }
            let (hub, desks, thread) = (hub.clone(), self.0.clone(), thread.to_string());
            if tokio::runtime::Handle::try_current().is_err() { continue }
            #[cfg(test)] let held = desks.held();
            tokio::spawn(async move {
                #[cfg(test)] let _held = held;
                let title = { let m = hub.model.read().await; m.threads.get(&thread).map(|t| t.title.clone()).unwrap_or_default() };
                let title = if title.is_empty() { "Backplane".to_string() } else { title };
                // Bot.backend: a bot's turn that was not the person's (a restart's wake, a report, another bot, a routine, a webhook) alerts no one by its end; the bot
                // tells the person through notify_person, which orders its own push
                if kind == "done" && crate::data::bot_chat(&thread) { if crate::present::thread::last_input_backend(&hub.tail(&thread, 48).await) { return } }
                let text_body = body(&kind, &text);
                let ask = if kind == "ask" { desks.needs.lock().unwrap().ask_of(&thread) } else { String::new() };
                let now = now_ms() / 1000;
                let looks = desks.live(&hub);
                let watched = holds(&kind) && seen(&looks, &thread, now);
                if !watched {
                    if let Some(c) = lead(&looks) {
                        let mut f = frame_target(&thread, &title, &text_body, &kind, &key, &ask, "", "", "");
                        f["sound"] = json!(crate::push::sound_on(hub.setting(crate::push::SOUND).await.as_deref()));
                        hub.push(c, f);
                        if kind == "ask" { desks.needs.lock().unwrap().told(&thread, c, &key); }
                    }
                }
                // the phones: always route through push::alert so Worker::order + decide_presence is the single source of truth
                // for notify.desk.timeout.s, active_at, and category filters (if !watched applies only to desktop toasts above).
                {
                    let last = if kind == "done" && text.is_empty() { hub.page(&thread, 0, 8).await.ok().and_then(|p| p.rows.iter().find(|r| r.kind == "msg" && r.role == "assistant" && !r.text.trim().is_empty()).map(|r| r.text.clone())).unwrap_or_default() } else { String::new() };
                    let dedup_key = if stamp.is_empty() { key.clone() } else if key.is_empty() { stamp.clone() } else { format!("{key}:{stamp}") };
                    crate::push::alert(&hub, &thread, &kind, &dedup_key, &phone_body(&kind, &text, &last), &ask, now).await;
                }
                let state = match kind.as_str() { "fail" => "failed", "done" => "completed", _ => "" };
                let _ = crate::settings::webhook::deliver(&hub, &thread, &kind, state, "", "", &text_body, &title).await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn l(t: &str, f: bool, at: u64) -> Look { Look { thread: t.into(), focused: f, at, active_at: if f { at } else { 0 }, kind: "desktop".into() } }
    #[test] fn a_focused_desk_in_use_watches_its_thread_only() {
        assert!(l("t1", true, 100).sees("t1", 200));
        assert!(!l("t1", true, 100).sees("t1", 280), "stale after the window");
        assert!(!l("t1", true, 100).sees("t2", 110));
        assert!(!l("t1", false, 100).sees("t1", 110), "no focus");
        let v = viewed(&[(1, l("t1", true, 100)), (2, l("t2", false, 150)), (3, l("", true, 150)), (4, l("t3", true, 10))], 200);
        assert!(v.contains("t1") && !v.contains("t2") && !v.contains("t3") && v.len() == 1, "{v:?}");
    }
    #[test] fn an_answered_need_clears_its_notification_once_the_thread_has_no_other_ask() {
        let mut n = Needs::default();
        n.opened("q1", "t1"); n.opened("q2", "t1"); n.opened("q3", "t2"); n.told("t1", 7, "ask-t1");
        assert_eq!(n.closed("q1"), None, "t1 still has q2 open: the notification stays");
        assert_eq!(n.closed("q2"), Some(("t1".into(), 7, "ask-t1".into())), "the last ask of t1 closed: desk 7 clears ask-t1");
        assert_eq!(n.closed("q3"), None, "no desk was told about t2");
        assert_eq!(n.closed("q2"), None, "cleared once");
        assert_eq!(clear_frame("t1", "ask-t1"), json!({"t":"notify.clear","thread":"t1","key":"ask-t1"}));
    }
    #[test] fn the_latest_open_ask_is_selected_in_event_order() {
        let mut needs = Needs::default();
        needs.opened("q9", "t1"); needs.opened("q10", "t1");
        assert_eq!(needs.ask_of("t1"), "q10");
        needs.closed("q10");
        assert_eq!(needs.ask_of("t1"), "q9");
    }
    #[test] fn the_desk_used_last_leads() {
        assert_eq!(lead(&[(1, l("a", true, 10)), (2, l("b", false, 30)), (3, l("c", true, 20))]), Some(2));
        assert_eq!(lead(&[]), None);
    }
    #[test] fn a_phone_says_the_records_text_else_the_last_reply_as_014_did() {
        assert_eq!(phone_body("done", "", "Done: the board is routed.\nMore below."), "Done: the board is routed.");
        assert_eq!(phone_body("done", "", " "), "Finished"); assert_eq!(phone_body("fail", "", "half a reply"), "Failed");
        assert_eq!(phone_body("ask", "Bash rm x", "ignored"), "Needs you: Bash rm x"); assert_eq!(phone_body("note", "call mum", "x"), "call mum");
        assert_eq!(phone_body("merged", "", "x"), "Merged: its branch");
    }
    #[test] fn deep_link_encodes_thread_ask_sub_room_and_account_targets() {
        assert_eq!(secret_frame("test", "purpose", "t1", "")["url"], "backplane://thread/t1?secret=1");
        assert_eq!(deep_link("t1", "q&1", "a+b/c", "", ""), "backplane://thread/t1?ask=q%261&sub=a%2Bb%2Fc");
        assert_eq!(deep_link("t1", "", "", "", ""), "backplane://thread/t1");
        assert_eq!(deep_link("t1", "ask-9", "", "", ""), "backplane://thread/t1?ask=ask-9");
        assert_eq!(deep_link("t1", "ask-9", "call_1", "", ""), "backplane://thread/t1?ask=ask-9&sub=call_1");
        assert_eq!(deep_link("t1", "", "call_1", "", ""), "backplane://thread/t1?sub=call_1");
        assert_eq!(deep_link("t1", "", "", "r42", ""), "backplane://room/r42");
        assert_eq!(deep_link("t1", "", "", "", "account:claude-1"), "backplane://account/claude-1");
        assert_eq!(deep_link("t1", "", "", "", "backplane://settings/accounts"), "backplane://settings/accounts");
        let f = frame_target("t1", "Build", "Needs you: Approve", "ask", "ask-t1", "a7", "sub_2", "", "");
        assert_eq!(f["ask"], "a7");
        assert_eq!(f["sub"], "sub_2");
        assert_eq!(f["url"], "backplane://thread/t1?ask=a7&sub=sub_2");
    }
    #[test] fn only_ask_done_fail_merged_are_held() { for k in ["ask", "done", "fail", "merged"] { assert!(holds(k)) } for k in ["note", "reminder", ""] { assert!(!holds(k)) } }
    #[test] fn the_record_and_its_body() {
        assert_eq!(parse("note\tk1\tm\t1.2\tcall mum"), ("note".into(), "k1".into(), "call mum".into()));
        assert_eq!(body("ask", "ok?"), "Needs you: ok?"); assert_eq!(body("done", ""), "Finished"); assert_eq!(body("fail", ""), "Failed"); assert_eq!(body("note", "call mum"), "call mum");
    }

    async fn recv_notify(o: &mut crate::hub::Outbox) -> Option<Value> {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        while std::time::Instant::now() < end {
            match o.try_recv() { Ok(crate::hub::Out::Value(v)) if v["t"] == "notify" => return Some(v), Ok(_) => {}, Err(_) => tokio::time::sleep(std::time::Duration::from_millis(20)).await }
        }
        None
    }
    // end to end on a hub: the alert record reaches the desk used last, and a watched thread's done reaches nobody (a note always does)
    #[tokio::test(flavor = "multi_thread")] async fn an_alert_record_goes_to_the_desk_used_last_unless_a_desk_watches_the_thread() {
        let n = crate::net::peering::tests::node_extra("alerts", false, false, None).await;
        let hub = n.hub.clone(); let _d = start(&hub);
        hub.commit(&json!({"$":"ThreadCreated","id":"t1","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap();
        let (mut c1, _) = hub.connect(false); let mut o1 = hub.attach(c1.client);
        let (mut c2, _) = hub.connect(false); let mut o2 = hub.attach(c2.client);
        let r = hub.request(&mut c1, &json!({"id":1,"m":"desk.look","p":{"thread":"t1","focused":true}})).await; assert_eq!(r[0]["ok"], true, "{r:?}");
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        hub.request(&mut c2, &json!({"id":1,"m":"desk.look","p":{"thread":"t9","focused":false}})).await;
        // t1 is watched by desk 1: a done alerts nobody
        hub.commit(&json!({"$":"SettingSet","key":"alert.t1","value":"done\tturn-t1\tm1\t1.1\t","at":2})).await.unwrap();
        assert!(recv_notify(&mut o2).await.is_none() && recv_notify(&mut o1).await.is_none(), "a watched thread's done is held");
        // a note is never held: it goes to desk 2, used last
        hub.commit(&json!({"$":"SettingSet","key":"alert.t1","value":"note\tk7\tm1\t1.2\tcall mum","at":3})).await.unwrap();
        let f = recv_notify(&mut o2).await.expect("the desk used last gets the note");
        assert_eq!((f["thread"].as_str(), f["title"].as_str(), f["body"].as_str(), f["kind"].as_str(), f["key"].as_str()), (Some("t1"), Some("Bub"), Some("call mum"), Some("note"), Some("k7")));
        assert!(recv_notify(&mut o1).await.is_none(), "only one desk is told");
        // a record with no kind (the quiet memory) tells nobody
        hub.commit(&json!({"$":"SettingSet","key":"alert.t1","value":"\t\tm2\t1.3\t","at":4})).await.unwrap();
        assert!(recv_notify(&mut o2).await.is_none());
        let _ = (&mut c1, &mut c2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn desk_look_replies_immediately_and_commits_read_mark_asynchronously() {
        let n = crate::net::peering::tests::node_extra("desk-look-async", false, false, None).await;
        let hub = n.hub.clone();
        let _pol = crate::statehost::start_unshared(hub.clone());
        for _ in 0..100 {
            if crate::statehost::booted(&hub) { break; }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let _d = start(&hub);
        hub.commit_many(&[
            json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
            json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"assistant","text":"Done.","at":2}),
        ]).await.unwrap();
        let (mut c1, _) = hub.connect(false);
        let _o1 = hub.attach(c1.client);
        let r = hub.request(&mut c1, &json!({"id":1,"m":"desk.look","p":{"thread":"t1","focused":true}})).await;
        assert_eq!(r[0]["ok"], true, "{r:?}");
        assert!(hub.viewed_threads(now_ms() / 1000).contains("t1"), "viewed_threads updates synchronously");
        // Verify autosettle.read.t1 / sidebar.visit.p1 commit completes asynchronously.
        let mut saw_read = false;
        for _ in 0..100 {
            if hub.setting("autosettle.read.t1").await.as_deref() == Some("m1") {
                saw_read = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(saw_read, "desk.look must commit autosettle.read asynchronously");
    }
}
