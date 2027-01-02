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
/// Whether the person has a desk in front of them now, whatever it shows: a question then waits in its thread and the sidebar's mark, with no alert over the app.
pub fn in_front(desks: &[(u64, Look)], now: u64) -> bool { desks.iter().any(|(_, l)| l.is_desk() && l.focused && now < l.at + WINDOW_S) }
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
/// Desk.lead: the desk used last (ignoring mobile clients so a phone never steals desktop notifications).
pub fn lead(desks: &[(u64, Look)]) -> Option<u64> { desks.iter().filter(|(_, l)| l.is_desk()).fold(None::<(u64, u64)>, |best, (c, l)| match best { Some((_, at)) if l.at <= at => best, _ => Some((*c, l.at)) }).map(|(c, _)| c) }
/// Alert.holds: kinds a watching desk holds.
pub fn holds(kind: &str) -> bool { matches!(kind, "ask" | "done" | "fail" | "merged") }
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

/// Mark all as read: whatever the desk still shows goes. A client that does not know `all` finds no notification of no key.
pub fn clear_all_frame() -> Value { json!({"t":"notify.clear","thread":"","key":"","all":true}) }
/// The clear frame a desk gets when the need it was told about is answered: it closes that notification.
pub fn clear_frame(thread: &str, key: &str) -> Value { json!({"t":"notify.clear","thread":thread,"key":key}) }

#[derive(Default)]
pub struct Desks { /** the tray's Quit, and the Desktops it waits for */ pub quitting: crate::tray::Quitting, looks: Mutex<HashMap<u64, Look>>, needs: Mutex<Needs>, secrets: Mutex<HashMap<String, (u64, String)>>,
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
    pub fn forget(&self, client: u64) { self.looks.lock().unwrap().remove(&client); self.quitting.forget(client); }
}

pub fn start(hub: &Arc<Hub>) -> Arc<Desks> {
    let d = hub.desks.clone();
    hub.register_rpc(Arc::new(DeskRpc(d.clone())));
    hub.register_observer(Arc::new(Alerts(d.clone())));
    d
}

/// How long after the person last did something in a focused window what it shows counts as read by them.
async fn read_window(hub: &Hub) -> u64 {
    match crate::push::desk_timeout_s(hub.setting(crate::push::DESK_TIMEOUT).await.as_deref()) { 0 => WINDOW_S, t => t }
}
impl Desks {
    /// The person has the thread's newest reply in front of them: the marks of a read thread (`Policy::read`), none when it is read already or is another
    /// machine's. The write follows; nobody waits for it.
    async fn mark_read(&self, hub: &Arc<Hub>, thread: &str, now: u64) {
        if hub.far().map_or(false, |f| f.has(thread)) { return }
        let evs = if let Some(pol) = crate::statehost::policy_of(hub) { pol.read(thread, now) }
            else if let Some(pol) = crate::statehost::policies() { pol.read(thread, now).await }
            else { vec![] };
        if evs.is_empty() { return }
        let hub = hub.clone();
        #[cfg(test)] let held = self.held();
        tokio::spawn(async move {
            #[cfg(test)] let _held = held;
            let _ = hub.commit_many(&evs).await;
        });
    }
}

struct DeskRpc(Arc<Desks>);
impl RpcHandler for DeskRpc {
    fn methods(&self) -> &'static [&'static str] { &["desk.look", "tray.quit"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if m == "tray.quit" { self.0.quitting.said(who.client, p["asking"] == true); return vec![json!({"t":"reply","id":id,"ok":true})] }
            if p["kind"] == "desktop" { self.0.quitting.desktop(who.client) }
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
            if focused && !thread.is_empty() && active_at > 0 && now < active_at.saturating_add(read_window(hub).await) {
                if let Some(h) = hub.rpc_for("push.seen") { let _ = h.call(hub, who, &Value::Null, "push.seen", &json!({"thread":thread})).await; }
                self.0.mark_read(hub, thread, now).await;
            }
            vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}

struct Alerts(Arc<Desks>);
impl Observer for Alerts {
    fn committed(&self, hub: &Arc<Hub>, events: &[Value], first: u32) {
        for (e, line) in events.iter().zip(first as usize..) {
            // a need answered: the desk that was told about it closes its notification
            if e["$"] == "AskOpened" { if let (Some(id), Some(th)) = (e["id"].as_str(), e["thread"].as_str()) { self.0.needs.lock().unwrap().opened(id, th); } continue }
            if e["$"] == "AskClosed" { if let Some((th, c, key)) = e["id"].as_str().and_then(|id| self.0.needs.lock().unwrap().closed(id)) { hub.push(c, clear_frame(&th, &key)); } continue }
            // a turn that ends in front of the person: the reply that is not announced to them (`seen`) is read. A window nobody has touched for a while still
            // holds the notification but reads nothing, as its `desk.look` does. From the turn, not its alert: alerts can be off, and a turn that goes on by
            // itself has none.
            if e["$"] == "TurnChanged" && matches!(e["state"].as_str(), Some("completed" | "failed")) {
                let (Some(thread), now) = (e["thread"].as_str(), now_ms() / 1000) else { continue };
                if !seen(&self.0.live(hub), thread, now) || tokio::runtime::Handle::try_current().is_err() { continue }
                let (hub, desks, thread) = (hub.clone(), self.0.clone(), thread.to_string());
                #[cfg(test)] let held = desks.held();
                tokio::spawn(async move {
                    #[cfg(test)] let _held = held;
                    if presence_state(&desks.live(&hub), &thread, now, read_window(&hub).await) == Presence::ActiveSameThread { desks.mark_read(&hub, &thread, now).await }
                });
                continue
            }
            // Mark all as read: every desk takes away what it still shows
            if e["$"] == "PushCleared" { if e["all"] == true { hub.push_all(&clear_all_frame()) } continue }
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
                    let title = { let m = hub.model().await; m.threads.get(&thread).map(|t| t.title.clone()).unwrap_or_default() };
                    let Some(c) = lead(&desks.live(&hub)) else { return };
                    let mut f = secret_frame(&name, &purpose, &thread, &title);
                    let vol = crate::push::sound_volume(hub.setting(crate::push::SOUND_VOLUME).await.as_deref());
                    f["sound"] = json!(crate::push::sound_on(hub.setting(crate::push::SOUND).await.as_deref()) && vol > 0);
                    f["soundVolume"] = json!(vol);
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
                let title = { let m = hub.model().await; m.threads.get(&thread).map(|t| t.title.clone()).unwrap_or_default() };
                let title = if title.is_empty() { "Backplane".to_string() } else { title };
                // Bot.backend: a bot's turn that was not the person's (a restart's wake, a report, another bot, a routine, a webhook) alerts no one by its end; the bot
                // tells the person through notify_person, which orders its own push
                if kind == "done" && crate::data::bot_chat(&thread) { if crate::data::bot_turn_before(&hub, &thread, line).await.backend { return } }
                let text_body = body(&kind, &text);
                let ask = if kind == "ask" { desks.needs.lock().unwrap().ask_of(&thread) } else { String::new() };
                let now = now_ms() / 1000;
                let looks = desks.live(&hub);
                let watched = holds(&kind) && seen(&looks, &thread, now) || kind == "ask" && in_front(&looks, now);
                if !watched {
                    if let Some(c) = lead(&looks) {
                        let mut f = frame_target(&thread, &title, &text_body, &kind, &key, &ask, "", "", "");
                        let vol = crate::push::sound_volume(hub.setting(crate::push::SOUND_VOLUME).await.as_deref());
                        f["sound"] = json!(crate::push::sound_on(hub.setting(crate::push::SOUND).await.as_deref()) && vol > 0);
                        f["soundVolume"] = json!(vol);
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
        // a question never pops up while a desk is in front, whatever thread it shows; once none is, it does
        hub.commit(&json!({"$":"SettingSet","key":"alert.t2","value":"ask\tq1\tm1\t1.2\t","at":3})).await.unwrap();
        assert!(recv_notify(&mut o2).await.is_none() && recv_notify(&mut o1).await.is_none(), "a question over the app");
        hub.request(&mut c1, &json!({"id":2,"m":"desk.look","p":{"thread":"t1","focused":false}})).await;
        hub.commit(&json!({"$":"SettingSet","key":"alert.t2","value":"ask\tq2\tm1\t1.3\t","at":3})).await.unwrap();
        let f = recv_notify(&mut o1).await.or(recv_notify(&mut o2).await).expect("nobody is at the app"); assert_eq!(f["kind"], "ask");
        // a record with no kind (the quiet memory) tells nobody
        hub.commit(&json!({"$":"SettingSet","key":"alert.t1","value":"\t\tm2\t1.3\t","at":4})).await.unwrap();
        assert!(recv_notify(&mut o2).await.is_none());
        let _ = (&mut c1, &mut c2);
    }
    /// An answer that ends in front of the person is read; one that ends with nobody there, or in a window behind or left alone, is not.
    #[tokio::test(flavor = "multi_thread")] async fn an_answer_that_ends_on_show_is_read() {
        let n = crate::net::peering::tests::node_extra("alerts-read", false, false, None).await;
        let hub = n.hub.clone(); let d = start(&hub);
        let pol = crate::statehost::start_unshared(hub.clone()); for _ in 0..500 { if pol.booted() { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await } assert!(pol.booted());
        hub.commit(&json!({"$":"ThreadCreated","id":"t1","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap();
        let (mut c1, _) = hub.connect(false); let _o1 = hub.attach(c1.client); let (mut c2, _) = hub.connect(false); let _o2 = hub.attach(c2.client);
        let marks = || hub.store.all().iter().filter(|l| l.contains("\"autosettle.read.t1\"")).count();
        // (window 1, window 2, the setting notify.settled) and whether the answer that ends then is read
        let look = |th: &str, focused: bool, idle_s: u64| json!({"thread":th,"focused":focused,"interacted_at_ms":now_ms() - idle_s * 1000});
        let cases = [
            ("on show in front", ("t1", true, 0), ("t9", false, 0), "on", true),
            ("alerts are off", ("t1", true, 0), ("t9", false, 0), "off", true),
            ("the other window shows it", ("t9", false, 0), ("t1", true, 0), "on", true),
            ("the window is behind", ("t1", false, 0), ("t9", true, 0), "on", false),
            ("another thread is on show", ("t9", true, 0), ("t9", false, 0), "on", false),
            ("nobody has touched the window for ten minutes", ("t1", true, 600), ("t9", false, 0), "on", false),
        ];
        for (i, (what, one, two, alerts, read)) in cases.into_iter().enumerate() {
            let at = now_ms() / 1000;
            hub.commit(&json!({"$":"SettingSet","key":"notify.settled","value":alerts,"at":at})).await.unwrap();
            for (c, (th, focused, idle_s)) in [(&mut c1, one), (&mut c2, two)] { let r = hub.request(c, &json!({"id":1,"m":"desk.look","p":look(th, focused, idle_s)})).await; assert_eq!(r[0]["ok"], true, "{r:?}"); }
            d.idle().await; let before = marks();
            hub.commit_many(&[json!({"$":"MessagePosted","thread":"t1","msg":format!("u{i}"),"role":"user","text":"go","at":at}), json!({"$":"TurnChanged","thread":"t1","state":"running","at":at})]).await.unwrap();
            for part in 0..5 { hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":format!("a{i}-{part}"),"role":"assistant","text":"a paragraph","at":at})).await.unwrap(); }
            d.idle().await; assert_eq!(marks(), before, "{what}: nothing is written while it runs");
            hub.commit(&json!({"$":"TurnChanged","thread":"t1","state":"completed","at":at})).await.unwrap();
            d.idle().await;
            assert_eq!(hub.setting("autosettle.output.t1").await.unwrap_or_default(), format!("a{i}-4"));
            assert_eq!(hub.setting("autosettle.read.t1").await.unwrap_or_default() == format!("a{i}-4"), read, "{what}");
            assert_eq!(marks(), before + read as usize, "{what}: one line for the turn at most");
        }
    }

    #[test] fn lead_ignores_mobile_clients_so_a_phone_cannot_steal_desktop_notices() {
        let desk = Look { thread: "t1".into(), focused: true, at: 100, active_at: 100, kind: "desktop".into() };
        let phone = Look { thread: "t2".into(), focused: true, at: 200, active_at: 200, kind: "mobile".into() };
        assert_eq!(lead(&[(1, desk.clone()), (2, phone.clone())]), Some(1));
        assert_eq!(lead(&[(2, phone)]), None);
    }
}
