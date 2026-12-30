//! Phone push: what may reach a phone, when, and how it is cleared.
//!
//! One rule, enforced here: a push starts only from a `PushOrdered` event, and a `PushOrdered` can only be built from a `Source`, whose fields are private. The two ways
//! to get one are `Source::notify` (the uberbot's own notify_person) and `Source::reminder` (a reminder the person scheduled, or the uberbot's remind_person). Nothing else
//! holds one: worker threads, other bots, routines' turns, the mailroom, webhooks and turn ends write the `alert.<thread>` record, which reaches a desk (settings::alerts) and is a push of its own (`alert`, below),
//! and their news goes to the uberbot as mail, which decides. No RPC commits a client's event, and `setting.set` refuses `push.book` (`reserved`). The worker checks the
//! event again against the world when it arrives (`admit`), so a wrong commit in this hub is refused too.
//!
//! Respect, in order: a repeat is refused before it is ordered, against the told records (`repeat`); quiet hours in the person's zone hold an order until they end, a needs_you
//! passing only when the person allows it (`notify.quiet`, `notify.quiet.urgent`); a burst is held and collapsed into one (`route`, `collapse`); a muted device hears only
//! what the person let through. What is waiting is the book (`push.book`): the badge counts it with the open asks, and an item leaves it when its ask closes or, with no ask,
//! when the person writes in its thread or any device opens it (`push.seen`); every device then gets a silent clear. Android also receives the same keys via FCM and periodic push.state reconciliation.
//!
//! One more way, 0.14's rule (src/server/push.bend: "an alert is a push of its own, raised when a thread's alert record is written, unless a desk in use is showing the
//! thread"): a thread's `alert.<thread>` record with a kind (done, fail, ask, merged, a note, a reminder) reaches the phones too, unless a focused desk in use shows the
//! thread (settings/alerts.rs decides that, as it does for the desk itself; `alert` below). Each is one order, through the same respect, book and collapsing as any other;
//! the uberbot's own orders are unchanged.
mod android;
pub mod glance;
pub mod risk;
mod island;
pub mod widgets;
pub mod apns;
pub mod enterprise;
pub mod page;

use crate::{bots::{rpc::Bots, world::{Device, Routine, World}}, hub::{now_ms, Hub}, settings::alerts::Presence};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::{HashMap, HashSet}, sync::{Arc, Mutex}, time::Duration};
use tokio::sync::mpsc;

pub const BOOK: &str = "push.book";
pub const DIAG: &str = "push.diag";
/// Threads the person muted for a while: `{thread: until}` in seconds. Requests still come through; news does not.
pub const MUTES: &str = "push.mutes";
pub const MUTE_MAX_S: u64 = 7 * 86400;
pub const QUIET: &str = "notify.quiet";
pub const QUIET_URGENT: &str = "notify.quiet.urgent";
pub const SOUND: &str = "notify.sound";
/// Notification chime volume percentage (`0..=100`, default `100`; `0` mutes).
pub const SOUND_VOLUME: &str = "notify.sound.volume";
pub const SOUND_VOLUME_DEFAULT: u8 = 100;
/// Active desktop/web session suppression & deferral timeout in seconds (`0` = Off / immediate push).
pub const DESK_TIMEOUT: &str = "notify.desk.timeout.s";
pub const DESK_TIMEOUT_DEFAULT_S: u64 = 60;
pub const DESK_TIMEOUT_MAX_S: u64 = 3600;
/// Granular notification category keys (all under `notify.*` so `settings_sync` syncs them).
pub const CAT_NEEDS: &str = "notify.needs";
pub const CAT_MAILROOM: &str = "notify.mailroom";
pub const CAT_TURNS: &str = "notify.turns";
pub const CAT_SETTLED: &str = "notify.settled";
pub const CAT_SWARM: &str = "notify.swarm";
pub const CAT_SYSTEM: &str = "notify.system";
pub const CAT_REMINDERS: &str = "notify.reminders";
pub const CAT_ALL: &str = "notify.all";
/// Whether notification sounds are enabled (on by default; only explicit `"off"` mutes).
pub fn sound_on(v: Option<&str>) -> bool { v != Some("off") }
/// Parse the notification sound volume percentage (`0..=100`, default `100`).
pub fn sound_volume(v: Option<&str>) -> u8 {
    match v.map(str::trim) {
        None | Some("") => SOUND_VOLUME_DEFAULT,
        Some(s) => s.parse::<i64>().map(|n| n.clamp(0, 100) as u8).unwrap_or(SOUND_VOLUME_DEFAULT),
    }
}
/// Validate a `notify.sound.volume` value (`""` or integer `0..=100`).
pub fn sound_volume_ok(v: &str) -> bool {
    let s = v.trim();
    s.is_empty() || s.parse::<u8>().is_ok_and(|n| n <= 100)
}
/// Whether notification sound should audibly chime (enabled and volume > 0).
pub fn sound_audible(on: Option<&str>, vol: Option<&str>) -> bool {
    sound_on(on) && sound_volume(vol) > 0
}
/// Parse the active desktop/web suppression timeout in seconds (`0` = Off, default `60`, max `3600`).
pub fn desk_timeout_s(v: Option<&str>) -> u64 {
    match v.map(str::trim) {
        None | Some("") => DESK_TIMEOUT_DEFAULT_S,
        Some("off") | Some("0") => 0,
        Some(s) => s.parse::<u64>().map(|n| n.min(DESK_TIMEOUT_MAX_S)).unwrap_or(DESK_TIMEOUT_DEFAULT_S),
    }
}
/// Validate a `notify.desk.timeout.s` value (`""`, `"off"`, or integer `0..=3600`).
pub fn desk_timeout_ok(v: &str) -> bool {
    let s = v.trim();
    s.is_empty() || s == "off" || s.parse::<u64>().is_ok_and(|n| n <= DESK_TIMEOUT_MAX_S)
}
/// Whether a notification category is enabled (`notify.turns` and `notify.all` default off; all other categories default on).
pub fn category_on(v: Option<&str>, key: &str) -> bool {
    let dflt = !matches!(key, CAT_TURNS | CAT_ALL);
    match v { Some("on") => true, Some("off") => false, _ => dflt }
}
/// Classify a push order into its controlling notification category setting key.
pub fn category_of(how: &str, reason: &str, id: &str, kind: &str, is_swarm: bool) -> &'static str {
    if how == "alwayson" || how == "import" || id.starts_with("signin-") { return CAT_SYSTEM }
    if how == "reminder" || reason == "reminder" || reason == "digest" { return CAT_REMINDERS }
    if secret_item(id) || kind == "ask" { return CAT_NEEDS }
    if how == "notify" { return CAT_MAILROOM }
    if is_swarm { return CAT_SWARM }
    CAT_TURNS
}
/// Deterministic APNs collapse ID bounded to APNs's 64-byte ASCII header limit.
pub fn collapse_id(raw: &str) -> String {
    if !raw.is_empty() && raw.len() <= 64 && raw.bytes().all(|b| b.is_ascii_graphic()) {
        return raw.to_string();
    }
    let hex: String = Sha256::digest(raw.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("push-{hex}")
}
pub const BURST: &str = "push.burst.s";
/// Quiet hours until the person sets their own ("off" turns them off).
pub const QUIET_DEFAULT: &str = "22:00-07:00";
/// The person's zone when the hub knows no other (the rule of America/New_York).
pub const ZONE_DEFAULT: &str = "EST5EDT,M3.2.0,M11.1.0";
pub const BURST_S: u64 = 120;
/// Why the last alert to the registered phones reached none of them, in the person's words; empty once one gets through (Push.undelivered). notify_person reads it.
pub const UNDELIVERED: &str = "push.undelivered";
/// How far back a repeat is looked for, in days.
pub const REPEAT_DAYS: u64 = 1;
const KEEP_S: u64 = 7 * 86400;
const OPEN_MAX: usize = 200;
const DEDUP_KEEP_S: u64 = 24 * 3600;
const DEDUP_MAX: usize = 512;

/// The proof that an order may be made. Its fields are private: `notify` and `reminder` are the only ways to one.
#[derive(Clone, Debug, PartialEq)]
pub struct Source { how: &'static str, bot: String }
impl Source {
    /// The uberbot, and only the uberbot.
    pub fn notify(w: &World, bot: &str) -> Option<Source> { w.triage_owner(bot).then(|| Source { how: "notify", bot: bot.into() }) }
    /// A reminder the person scheduled (no bot's name on it), or one the uberbot set with remind_person.
    pub fn reminder(w: &World, r: &Routine) -> Option<Source> { (r.kind == "remind" && (r.by.is_empty() || w.triage_owner(&r.by))).then(|| Source { how: "reminder", bot: r.by.clone() }) }
    /// The hub's own word that bringing a 0.14 home across is over (import014): one notice, to the phones that were away. Nothing else may use it.
    pub(crate) fn import_done() -> Source { Source { how: "import", bot: String::new() } }
    /// The hub's own word that its always-on machine has stayed down (net/alwayson, once until it is back): it cannot be the uberbot's,
    /// which may be on that machine. Nothing else may use it.
    pub(crate) fn alwayson_down() -> Source { Source { how: "alwayson", bot: String::new() } }
    /// A thread's alert record that no desk in use is showing (`alert`). Nothing else may use it.
    fn alert() -> Source { Source { how: "alert", bot: String::new() } }
    /// The one event a push starts from.
    pub fn order(&self, id: &str, reason: &str, thread: &str, ask: &str, text: &str, at: u64) -> Value {
        json!({"$":"PushOrdered","id":id,"how":self.how,"bot":self.bot,"reason":reason,"thread":thread,"ask":ask,"text":plain(text, 500),"at":at})
    }
}
/// The worker's own check of an order: a known way, and the uberbot's name on a notify.
pub fn admit(e: &Value, w: &World) -> bool {
    let (how, bot) = (e["how"].as_str().unwrap_or(""), e["bot"].as_str().unwrap_or(""));
    match how { "notify" => w.triage_owner(bot), "reminder" => bot.is_empty() || w.triage_owner(bot), "import" => bot.is_empty() && e["reason"] == "import",
        "alwayson" => bot.is_empty() && e["reason"] == "needs_you" && e["thread"].as_str().map_or(true, str::is_empty),
        // a thread's alert record: the hub's own, about a thread
        "alert" => bot.is_empty() && matches!(e["reason"].as_str(), Some("done" | "needs_you" | "reminder"))
            && alert_may(w, e["thread"].as_str().unwrap_or(""), e["kind"].as_str().unwrap_or(match e["reason"].as_str() { Some("needs_you") => "ask", Some("reminder") => "reminder", _ => "done" })),
        _ => false }
}
/// Deterministic logical order ID for a thread alert (no timestamp suffix when `ask` or `key` is present, so retries/restarts dedup cleanly).
pub fn alert_order_id(thread: &str, kind: &str, key: &str, ask: &str, at: u64) -> String {
    if !ask.is_empty() { format!("alert-ask-{ask}") }
    else if !key.is_empty() { format!("alert-{thread}-{kind}-{key}") }
    else { format!("alert-{thread}-{kind}-{at}") }
}
/// A thread's alert record (`kind`: done, fail, ask with the open ask's id in `ask` when known, merged, note, reminder; `key` its own) that no focused desk in use is
/// showing: the phones hear of it (settings/alerts.rs calls this; `body` is what 0.14's phone said). One order a record; the burst rule collapses a run.
pub async fn alert(hub: &Arc<Hub>, thread: &str, kind: &str, key: &str, body: &str, ask: &str, at: u64) {
    let reason = match kind { "ask" => "needs_you", "reminder" => "reminder", "" => return, _ => "done" };
    // the mailroom's own work and the uberbot's own thread never reach a phone this way (`alert_may`); a hub with no bots lane has neither
    if let Some(b) = crate::bots::api::of(hub) { if !alert_may(&*b.world_read().await, thread, kind) { return } }
    let id = alert_order_id(thread, kind, key, ask, at);
    let mut e = Source::alert().order(&id, reason, thread, ask, body, at); e["kind"] = json!(kind);
    let _ = hub.commit(&e).await;
}
/// Whether a thread's alert record may reach the phones by itself (`alert`). Never:
/// - a mail run's or a back office's (`mailcoord-`) thread: the mailroom's own work, between bots, even when its brief reads like the person's message (Nov 10: seven
///   runs' "I couldn't dispose of input …" and "this needs no action from me" reached the phone);
/// - the uberbot's own thread: its notify_person, its own ask and its reminders order their own push, and a tell_person from its back office is private-lane output
///   (its ride tells it no phone alert went out);
/// - a reminder: `Source::reminder` orders the ones that may push (the person's, the uberbot's), and no other bot's;
/// - a note on another bot's thread: a bot's notify_person reaches the uberbot as mail, which decides;
/// - a live swarm member's done or fail: its swarm's row stands for it.
/// A room's post is no thread's record: at most the room reads unread.
pub fn alert_may(w: &World, thread: &str, kind: &str) -> bool {
    if thread.is_empty() || kind.is_empty() || kind == "reminder" { return false }
    if w.mail.run_of(thread).is_some() || w.private_is(thread) || thread.starts_with("mailcoord-") { return false }
    if w.chat_is(thread) { return false }
    // a swarm member's own ends: its swarm's row in Needs you says what it wants, in one line (present/swarm_need.rs), and its starter hears of it
    if kind != "ask" && w.rooms.values().any(|r| !r.deleted && r.swarm() && !r.ended() && r.members.iter().any(|m| m.strip_prefix("thread:") == Some(thread))) { return false }
    !(kind == "note" && w.bots.values().any(|b| !b.deleted && b.thread == thread))
}
/// What a client may not write (`setting.set`).
/// This hub's own address as a phone reaches it, carried in every push (`hub`): a phone with several hubs opens the one that sent it.
static HUB_URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
pub fn hub_url() -> String { HUB_URL.get().cloned().unwrap_or_default() }
pub fn set_hub_url(u: &str) { let _ = HUB_URL.set(crate::net::homemove::public_url(u)); }
pub fn reserved(key: &str) -> bool { key == BOOK || key == DIAG || key == MUTES || key.starts_with(widgets::KEY) || key.starts_with(SIGNIN) }
/// The hub's record that a provider's sign-in expired with no account to take over (settings/accounts_hub.rs `signin_alert`): written, the uberbot's one needs_you alert goes
/// (the uberbot cannot say it itself: it runs on an account too, and on Nov 7 it was the one that had expired); emptied, the alert is dealt with.
pub const SIGNIN: &str = "account.signin.alert.";
/// The order a sign-in record makes, in the uberbot's name, to its own thread; `link` opens the account's sign-in on a phone.
pub fn signin_order(w: &World, key: &str, rec: &Value, at: u64) -> Option<Value> {
    let src = Source::notify(w, &w.uber_bot())?;
    let provider = key.strip_prefix(SIGNIN).unwrap_or("");
    let mut e = src.order(&format!("signin-{provider}-{at}"), "needs_you", &w.triage_thread(), "", rec["text"].as_str().unwrap_or("Sign-in expired: tap to sign in again"), at);
    e["link"] = json!(rec["link"].as_str().unwrap_or("")); Some(e)
}
/// A secret an agent asked for (`secret.ask.<name>` = {purpose, thread}, settings/secret.rs `tool_request`): an alert in the uberbot's name to the asking thread, whose
/// composer shows the masked box (a tap opens it there), and one reminder an hour later while it is still unanswered. Emptied (the secret is set, or dismissed), both
/// leave every phone. Seeing the thread is not answering it: like an approval, it stays until it is dealt with. Nov 17: a thread waited on `tailscale-winbuild` for hours
/// and the person heard nothing until they asked.
pub const SECRET: &str = "secret.ask.";
pub const SECRET_AGAIN_S: u64 = 3600;
pub fn secret_id(name: &str) -> String { format!("secret-{name}-") }
pub fn secret_item(id: &str) -> bool { id.starts_with("secret-") }
/// What the alert says: the secret, what for, and the thread that waits on it.
pub fn secret_say(name: &str, purpose: &str, title: &str, again: bool) -> String {
    let who = if title.is_empty() { "A thread".to_string() } else { title.to_string() };
    let what = purpose.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let lead = if again { "Still waiting: " } else { "" };
    if what.is_empty() { format!("{lead}{who} needs the secret {name}. Tap to enter it.") } else { format!("{lead}{who} needs the secret {name}: {what}. Tap to enter it.") }
}
/// The order a secret request makes (`None` when there is no uberbot: the thread's desk alert and its own box still show it).
pub fn secret_order(w: &World, name: &str, thread: &str, text: &str, at: u64) -> Option<Value> {
    let src = Source::notify(w, &w.uber_bot())?;
    Some(src.order(&format!("{}{at}", secret_id(name)), "needs_you", thread, "", text, at))
}
/// What the uberbot's conversation shows of it: the ask, and a link to the thread's masked box.
pub fn secret_tell(name: &str, purpose: &str, title: &str, thread: &str) -> String {
    let what = purpose.trim(); let who = if title.is_empty() { thread } else { title };
    format!("**Needs you:** [{who}](backplane://thread/{thread}) is waiting for the secret `{name}`{}. Open it and enter the secret in the masked box there; it is never shown in chat.",
        if what.is_empty() { String::new() } else { format!(" ({what})") })
}
/// Whether needs_you or done text was already said (a reminder or digest repeats by design).
pub fn repeat(reason: &str, told: &[crate::bots::ledger::Told], now: u64, text: &str) -> bool {
    matches!(reason, "needs_you" | "done") && !crate::bots::ledger::check(told, now, "", text, REPEAT_DAYS).is_empty()
}
/// One line, cut to `max` characters at a word when it can be.
pub fn short(t: &str, max: usize) -> String {
    let line = t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if line.chars().count() <= max { return line.to_string() }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a).trim_end())
}

#[cfg(test)] thread_local! { /// how many texts `plain` cleaned on this thread
    pub(crate) static CLEANED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
/// What a phone shows of a text: its first line with something to say, in plain words, at most `max` characters, ended at a sentence when one fits. Markdown goes (a
/// link or image is its text; `**`, `*`, `__`, `~~`, backticks, headings, quotes and list marks are dropped), and so do backplane:// and file:// addresses and the hub's
/// own ids (`t1794347576-102`, `p1794357742-592218`): Nov 10, a body read "The [Boat thread](backplane://thread/t…) has answered my questions. … **You can…".
pub fn plain(t: &str, max: usize) -> String {
    #[cfg(test)] CLEANED.with(|n| n.set(n.get() + 1));
    let line = t.lines().map(unmark).find(|l| !l.is_empty()).unwrap_or_default();
    if line.chars().count() <= max { return line }
    let cut: String = line.chars().take(max).collect();
    // a whole sentence when one ends inside the limit, past its first quarter
    // (a list's "1." is no sentence's end)
    let end = cut.char_indices().filter(|&(i, c)| matches!(c, '.' | '!' | '?') && cut[i + c.len_utf8()..].starts_with(' ') && !cut[..i].ends_with(|p: char| p.is_ascii_digit()))
        .map(|(i, c)| i + c.len_utf8()).last();
    if let Some(i) = end.filter(|&i| cut[..i].chars().count() >= max / 4) { return cut[..i].to_string() }
    short(&line, max)
}
/// One line of markdown as plain words.
fn unmark(line: &str) -> String {
    let mut s = line.trim();
    loop { // headings, quotes and list marks, nested
        let t = s.trim_start_matches(|c| c == '#' || c == '>').trim_start();
        let t = ["- ", "* ", "+ "].iter().find_map(|m| t.strip_prefix(m)).unwrap_or(t);
        let t = match t.find(|c: char| !c.is_ascii_digit()) { Some(i) if i > 0 && i <= 3 && (t[i..].starts_with(". ") || t[i..].starts_with(") ")) => &t[i + 2..], _ => t };
        let t = t.trim_start(); if t.len() == s.len() { break } s = t;
    }
    // links and images: their text
    let c: Vec<char> = s.chars().collect(); let mut out = String::new(); let mut i = 0;
    while i < c.len() {
        if c[i] == '!' && c.get(i + 1) == Some(&'[') { i += 1; continue }
        if c[i] == '[' {
            if let Some(j) = (i + 1..c.len()).find(|&j| c[j] == ']') {
                if c.get(j + 1) == Some(&'(') { if let Some(k) = (j + 2..c.len()).find(|&k| c[k] == ')') { out.extend(&c[i + 1..j]); i = k + 1; continue } }
            }
        }
        out.push(c[i]); i += 1;
    }
    let out = out.replace("**", "").replace("__", "").replace("~~", "").replace(['`', '*'], "");
    // addresses a phone cannot open and the hub's own ids, keeping the sentence's own punctuation
    let words: Vec<String> = out.split_whitespace().filter_map(|w| {
        let core = w.trim_matches(|c: char| "()[]{}<>\"',;:.!?".contains(c));
        let gone = core.starts_with("backplane://") || core.starts_with("file://") || internal_id(core);
        if !gone { return Some(w.to_string()) }
        // what closed the sentence (or a bracket opened before the word) stays
        let opened = w.starts_with(['(', '[']);
        let tail: String = w.chars().rev().take_while(|c| ".,;:!?)]".contains(*c)).filter(|c| !(opened && matches!(c, ')' | ']'))).collect::<Vec<_>>().into_iter().rev().collect();
        (!tail.is_empty()).then_some(tail)
    }).collect();
    let mut s = String::new();
    for w in words { if !s.is_empty() && !w.chars().all(|c| ".,;:!?)]".contains(c)) { s.push(' ') } s.push_str(&w) }
    s.replace(" ()", "").replace("()", "").trim().to_string()
}
/// The hub's own ids: a few letters, then a run of at least nine digits (a time), then its numbering (`t1794347576-102`, `run1794357742-592223`, `m1794340800-571696.15`).
fn internal_id(w: &str) -> bool {
    let rest = w.trim_start_matches(|c: char| c.is_ascii_lowercase());
    if w.len() - rest.len() > 10 { return false }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    digits >= 9 && rest.chars().all(|c| c.is_ascii_digit() || "-.:".contains(c))
}

/// `HH:MM-HH:MM` as minutes of the day: None when off, empty of length, or not that shape.
pub fn window(spec: &str) -> Option<(u64, u64)> {
    let m = |s: &str| { let (h, m) = s.trim().split_once(':')?; let (h, m): (u64, u64) = (h.parse().ok()?, m.parse().ok()?); (h < 24 && m < 60).then_some(h * 60 + m) };
    let (a, b) = spec.split_once('-')?; let (a, b) = (m(a)?, m(b)?); (a != b).then_some((a, b))
}
/// Seconds from `wall` (seconds of the local day) to the end of the quiet window; None outside it. A window may cross midnight.
pub fn quiet_left(spec: &str, wall: u64) -> Option<u64> {
    let (a, b) = window(spec)?; let t = wall % 86400; let (a, b) = (a * 60, b * 60);
    if a < b { (t >= a && t < b).then(|| b - t) } else if t >= a { Some(86400 - t + b) } else if t < b { Some(b - t) } else { None }
}
/// When an order goes: now (None), or at the time it is held to. `quiet` is the quiet window's end, `through` that this order passes it.
pub fn route(now: u64, last: u64, burst: u64, quiet: Option<u64>, through: bool) -> Option<u64> {
    let q = quiet.filter(|_| !through); let b = (last > 0 && now < last + burst).then_some(last + burst);
    match (q, b) { (None, None) => None, (Some(x), None) | (None, Some(x)) => Some(x), (Some(x), Some(y)) => Some(x.max(y)) }
}

/// Presence-aware delivery decision for an incoming push item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceAction {
    /// No active desktop/web session (or timeout disabled): deliver immediately (0 added latency).
    DeliverNow,
    /// User is actively focused on this exact thread and item is non-urgent: suppress completely.
    Suppress,
    /// User is actively focused on desktop/web: defer until `due`; if unread/unanswered at `due`, deliver ONCE.
    DeferUntil(u64),
}
/// Pure presence suppression & deferral rule.
pub fn decide_presence(presence: Presence, is_urgent: bool, now: u64, timeout_s: u64) -> PresenceAction {
    if timeout_s == 0 { return PresenceAction::DeliverNow }
    match presence {
        Presence::Away => PresenceAction::DeliverNow,
        Presence::ActiveSameThread => if is_urgent { PresenceAction::DeferUntil(now.saturating_add(timeout_s)) } else { PresenceAction::Suppress },
        Presence::ActiveOtherThread => PresenceAction::DeferUntil(now.saturating_add(timeout_s)),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DedupEntry { pub id: String, pub at: u64 }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item { pub id: String, pub reason: String, pub thread: String, pub ask: String, pub text: String, pub at: u64, #[serde(default)] pub due: u64, #[serde(default)] pub key: String,
    /// What a tap opens instead of the thread ("account:<id>": that account's sign-in); empty for most.
    #[serde(default)] pub link: String,
    /// Optional subagent / sub-chat key on `thread` (feature `subview`).
    #[serde(default)] pub sub: String,
    /// Optional swarm / room ID when the notification targets a room directly.
    #[serde(default)] pub room: String,
    /// True while held specifically for active desktop/web grace timeout (not counted in phone badge until fired).
    #[serde(default)] pub deferred: bool,
    /// True once deferred, guaranteeing an item is never infinitely re-deferred after its grace timer expires.
    #[serde(default)] pub once_deferred: bool }
/// What is waiting: `open` was shown, `held` waits for its time. `last` is when a push last went. `seen_ids` is a bounded persisted dedup window.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Book { pub open: Vec<Item>, pub held: Vec<Item>, pub last: u64, #[serde(default)] pub seen_ids: Vec<DedupEntry>,
    /// Mark all as read: the open asks (by ask id) and secret requests (by item id) the person marked read while they still wait. They stay in Needs you and in
    /// the book until they are answered, but no badge counts them and no phone lists them. Each press writes it anew, so it holds only what was open then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub read: Vec<String> }
impl Book {
    pub fn next(&self) -> Option<u64> { self.held.iter().map(|i| i.due).min() }
    /// True if `item` (or its open `ask`) was already delivered, is already queued, or is within the persisted dedup window.
    pub fn is_duplicate(&self, item: &Item, now: u64) -> bool {
        if !item.id.is_empty() {
            if self.open.iter().any(|i| i.id == item.id)
                || self.held.iter().any(|i| i.id == item.id)
                || self.seen_ids.iter().any(|d| d.id == item.id && d.at.saturating_add(DEDUP_KEEP_S) > now)
            {
                return true;
            }
        }
        if !item.ask.is_empty() && (self.open.iter().any(|i| i.ask == item.ask) || self.held.iter().any(|i| i.ask == item.ask)) {
            return true;
        }
        false
    }
    /// Record an item ID in the bounded persisted dedup window.
    pub fn remember(&mut self, id: &str, now: u64) {
        if id.is_empty() { return }
        if let Some(e) = self.seen_ids.iter_mut().find(|d| d.id == id) { e.at = now; }
        else { self.seen_ids.push(DedupEntry { id: id.into(), at: now }); }
        self.trim_dedup(now);
    }
    fn trim_dedup(&mut self, now: u64) {
        self.seen_ids.retain(|d| d.at.saturating_add(DEDUP_KEEP_S) > now);
        let n = self.seen_ids.len();
        if n > DEDUP_MAX { self.seen_ids.drain(..n - DEDUP_MAX); }
    }
    /// Take what is due at `now`.
    pub fn due(&mut self, now: u64) -> Vec<Item> { let (d, h): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held).into_iter().partition(|i| i.due <= now); self.held = h; d }
    /// Drop what is dealt with: answers the keys no open item still shows, and whether anything left.
    pub fn deal(&mut self, dealt: impl Fn(&Item) -> bool) -> (Vec<String>, bool) {
        let n = self.open.len() + self.held.len();
        let gone: Vec<String> = self.open.iter().filter(|i| dealt(i)).map(|i| i.key.clone()).collect();
        self.open.retain(|i| !dealt(i)); self.held.retain(|i| !dealt(i));
        let mut keys: Vec<String> = gone.into_iter().filter(|k| !k.is_empty() && !self.open.iter().any(|i| &i.key == k)).collect();
        keys.sort(); keys.dedup();
        (keys, self.open.len() + self.held.len() != n)
    }
    /// Marked read and still waiting (`read`).
    pub fn is_read(&self, i: &Item) -> bool { !self.read.is_empty() && self.read.iter().any(|r| *r == i.id || !i.ask.is_empty() && *r == i.ask) }
    /// Mark all as read, with `asks` the asks open now: every notification leaves the book but what still waits on an answer, which stays and is `read`.
    /// A held alert about an open ask, and a secret's reminder, are still to come: no phone has said them yet. Answers the keys the phones may show and how
    /// many notifications were not read.
    pub fn read_all(&mut self, asks: &[String], now: u64) -> (Vec<String>, u64) {
        let unread = self.open.iter().chain(&self.held).filter(|i| !self.is_read(i) && !i.id.ends_with("-again")).count() as u64;
        let mut keys: Vec<String> = self.open.iter().filter(|i| !i.key.is_empty() && !self.is_read(i)).map(|i| i.key.clone()).collect();
        keys.sort(); keys.dedup();
        let waits = |i: &Item| if i.ask.is_empty() { secret_item(&i.id) } else { asks.contains(&i.ask) };
        let gone: Vec<String> = self.held.iter().filter(|i| !waits(i)).map(|i| i.id.clone()).collect();
        self.open.retain(waits); self.held.retain(waits);
        for id in &gone { self.remember(id, now); }
        self.read = asks.iter().cloned().chain(self.open.iter().filter(|i| i.ask.is_empty()).map(|i| i.id.clone())).collect();
        (keys, unread)
    }
    pub fn trim(&mut self, now: u64) {
        self.open.retain(|i| i.at + KEEP_S > now);
        let n = self.open.len();
        if n > OPEN_MAX { self.open.drain(..n - OPEN_MAX); }
        self.trim_dedup(now);
    }
    /// Authoritative badge count: every unique open ask, plus every unique non-ask undismissed item
    /// (excluding secret reminders waiting for their hour, items currently deferred for an active desktop/web session and what was marked read).
    /// `asks`: the open asks not marked read (`unread_asks`).
    pub fn badge(&self, asks: u64) -> u64 {
        let mut ids: HashSet<&str> = HashSet::new();
        let mut extra = 0u64;
        for i in self.open.iter().filter(|i| i.ask.is_empty() && !self.is_read(i))
            .chain(self.held.iter().filter(|i| i.ask.is_empty() && !i.deferred && !i.id.ends_with("-again")))
        {
            if i.id.is_empty() || ids.insert(i.id.as_str()) { extra += 1; }
        }
        asks + extra
    }
}
/// The open asks of this hub that Mark all as read has not covered.
pub fn unread_asks(hub: &Hub, book: &Book) -> u64 {
    if book.read.is_empty() { return crate::data::open_ask_total(hub) }
    crate::data::open_ask_index(hub).iter().filter(|(ask, ..)| !book.read.contains(ask)).count() as u64
}
/// The finished threads the sidebar lists as unread, each with the reply that is then read (`autosettle.read.<thread>`): the same ones, by the same rule
/// (present/sections.rs `recent-read-all`). A reply that comes after this is not covered: the mark names the one there now.
fn thread_marks(hub: &Arc<Hub>, now: u64) -> Vec<(String, String)> {
    use crate::present::{merged, sections};
    let Some(pol) = crate::statehost::policy_of(hub) else { return vec![] };
    let m = hub.mirrors();
    m.shown(|far| pol.with_state(|st| {
        if !st.pebble.has_any_autosettle_unread() { return None }
        merged::merged_of(st, far, m, |rows| sections::act(st, &rows, "recent-read-all", "*", &json!({}), now))
    })).flatten().map(|a| a.sets).unwrap_or_default()
}
/// What one push says. Several items collapse into one, whose link is their thread when they share one, else the uberbot's.
#[derive(Clone, Debug, PartialEq)]
pub struct Say { pub key: String, pub title: String, pub body: String, pub thread: String, pub ask: String, pub reason: String, pub link: String, pub sub: String, pub room: String }
pub fn collapse(items: &[Item], title: &str, home: &str, _stamp: &str) -> Say {
    if let [i] = items {
        return Say {
            key: collapse_id(&if thread_news(i) { format!("push-thread-{}", i.thread) } else { format!("push-{}", i.id) }),
            title: if title.is_empty() { "Backplane".into() } else { title.into() },
            body: plain(&i.text, 180),
            thread: i.thread.clone(),
            ask: i.ask.clone(),
            reason: i.reason.clone(),
            link: i.link.clone(),
            sub: i.sub.clone(),
            room: i.room.clone(),
        };
    }
    let same = !items.is_empty() && items.iter().all(|i| i.thread == items[0].thread);
    let same_sub = same && items.iter().all(|i| i.sub == items[0].sub);
    let same_room = !items.is_empty() && items.iter().all(|i| i.room == items[0].room);
    let need = items.iter().filter(|i| i.reason == "needs_you").count();
    let body = if need > 0 { format!("{need} of {} need you", items.len()) } else { format!("{} updates", items.len()) };
    let mut ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    Say {
        key: collapse_id(&format!("push-batch-{}", ids.join(","))),
        title: "Backplane".into(),
        body,
        thread: if same { items[0].thread.clone() } else { home.into() },
        ask: if same { items.iter().filter(|i| !i.ask.is_empty()).max_by_key(|i| i.at).map(|i| i.ask.clone()).unwrap_or_default() } else { String::new() },
        reason: if need > 0 { "needs_you".into() } else { "digest".into() },
        link: if !items.is_empty() && items.iter().all(|i| i.link == items[0].link) { items[0].link.clone() } else { String::new() },
        sub: if same_sub { items[0].sub.clone() } else { String::new() },
        room: if same_room { items[0].room.clone() } else { String::new() },
    }
}
/// How a phone treats one alert (`apns::Frame::treated`).
#[derive(Clone, Debug, PartialEq)]
pub struct Treat { pub category: &'static str, pub level: &'static str, pub relevance: f64, pub risk: &'static str }
/// Allow and Deny appear only on a request that fits in the alert whole and costs little to allow (`quick`); any other approval offers Review. A question takes a typed
/// answer. Only what waits on the person is time-sensitive; a digest is passive.
pub fn treat(say: &Say, ask_kind: &str, risk: &'static str, quick: bool) -> Treat {
    let t = |category, level, relevance, risk| Treat { category, level, relevance, risk };
    if !say.ask.is_empty() {
        return match ask_kind {
            "question" | "input" => t("THREAD_REPLY", "time-sensitive", 0.9, "reply"),
            _ if quick => t("APPROVAL_ASK", "time-sensitive", 1.0, risk),
            _ => t("APPROVAL_REVIEW", "time-sensitive", 1.0, if risk.is_empty() { "high" } else { risk }),
        };
    }
    match say.reason.as_str() {
        "needs_you" => t(if say.link.is_empty() && !say.thread.is_empty() { "THREAD_REPLY" } else { "OPEN" }, "time-sensitive", 0.9, ""),
        "digest" => t("OPEN", "passive", 0.1, ""),
        _ if say.thread.is_empty() => t("OPEN", "active", 0.4, ""),
        _ => t("THREAD_DONE", "active", 0.5, ""),
    }
}
/// What left the book, for the phone's own clearing (`apns::Frame::dismissing`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dealt { pub ask: String, pub thread: String }
/// A thread's own news (its alert record, not a request): the next one says what this one said and more, so it takes its place on the phone and in the book.
fn thread_news(i: &Item) -> bool { i.ask.is_empty() && !i.thread.is_empty() && i.reason != "needs_you" && i.id.starts_with("alert-") && !i.id.starts_with("alert-ask-") }
/// Threads still muted at `now`.
pub fn mutes(v: Option<&str>, now: u64) -> std::collections::BTreeMap<String, u64> {
    v.and_then(|v| serde_json::from_str::<std::collections::BTreeMap<String, u64>>(v).ok()).unwrap_or_default().into_iter().filter(|(_, until)| *until > now).collect()
}
/// Who hears it: a device that is not muted, and a muted one only for what the person let through.
pub fn hears(d: &Device, through: bool) -> bool { d.kind == "alert" && d.platform == "ios" && (!d.mute || through) }

/// A send's result. `Dead(reason)`: the token is retired AND the reason is preserved for diagnostics (never swallowed).
#[derive(Clone, Debug, PartialEq)]
pub enum Sent { Ok, Dead(String), Later(String) }
pub trait Carrier: Send + Sync { fn send(self: Arc<Self>, hub: Arc<Hub>, d: Device, frame: apns::Frame) -> futures_util::future::BoxFuture<'static, Sent>; }

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DeviceDiag {
    pub last_status: String,
    pub last_error: String,
    pub last_error_hint: String,
    pub last_raw_code: String,
    pub last_at: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LastDelivery {
    pub at: u64,
    pub status: String,
    pub sent: u64,
    pub failed: u64,
    pub reason: String,
    pub hint: String,
    pub raw_code: String,
    #[serde(default)]
    pub reason_code: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub fires_at: u64,
    #[serde(default)]
    pub fires_in_s: u64,
    pub suppressed: bool,
    pub deferred: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Diagnostics {
    #[serde(default)]
    pub devices: HashMap<String, DeviceDiag>,
    #[serde(default)]
    pub last: Option<LastDelivery>,
}
const DIAG_DEVICES_MAX: usize = 32;
impl Diagnostics {
    fn trim(&mut self) {
        while self.devices.len() > DIAG_DEVICES_MAX {
            if let Some(oldest) = self.devices.iter().min_by_key(|(_, v)| v.last_at).map(|(k, _)| k.clone()) {
                self.devices.remove(&oldest);
            } else { break }
        }
    }
}
async fn persist_diag(hub: &Arc<Hub>, diag: &Arc<Mutex<Diagnostics>>, now: u64) {
    let payload = {
        let mut g = diag.lock().unwrap();
        g.trim();
        serde_json::to_string(&*g).ok()
    };
    if let Some(v) = payload {
        let _ = hub.commit(&json!({"$":"SettingSet","key":DIAG,"value":v,"at":now})).await;
    }
}

enum Msg { Devices, Order(Value), Asked(String), Spoke(String), Seen(String), Clear, MarkAllRead(tokio::sync::oneshot::Sender<anyhow::Result<Value>>), Prefs, TimeoutChanged, SignIn(String, String), Secret(String, String), Widget(String), #[cfg(test)] RemindNow, #[cfg(test)] FlushNow, #[cfg(test)] Drained(tokio::sync::oneshot::Sender<()>) }
pub struct Push { tx: mpsc::UnboundedSender<Msg>, bots: Arc<Bots>, carrier: Arc<dyn Carrier>, diag: Arc<Mutex<Diagnostics>>, live: Arc<glance::Live> }
impl Push {
    /// `push.seen`: a device opened the thread.
    pub fn seen(&self, thread: &str) { let _ = self.tx.send(Msg::Seen(thread.into())); }
    /// `push.clear`: everything waiting that is not an open ask leaves the book (the person cleared the badge; once, Nov 10, the backlog the desktop never marked seen).
    pub fn clear(&self) { let _ = self.tx.send(Msg::Clear); }
    /// `push.mark_all_read`: nothing is unread any more, on any device. The book, the thread marks and the clear every client hears are one commit, so it is all
    /// of it or none. Nothing is answered: an open approval keeps its place in Needs you. `{badge: 0, before, notifications, threads}`; again, it writes nothing.
    pub async fn mark_all_read(&self) -> anyhow::Result<Value> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tx.send(Msg::MarkAllRead(tx)).map_err(|_| anyhow::anyhow!("hub is stopping"))?;
        rx.await?
    }
    /// Structured push status for `push.status` RPC and Settings → Notifications diagnostics.
    pub async fn status(&self, hub: &Arc<Hub>) -> Value {
        let now = now_s();
        let timeout_s = desk_timeout_s(hub.setting(DESK_TIMEOUT).await.as_deref());
        let sessions = hub.desks.sessions_info(hub, now, timeout_s);
        let any_active = sessions.iter().any(|s| s["active"] == true);
        let (transport, transport_source) = if std::env::var_os("BACKPLANE_PUSH_SINK").is_some() {
            ("sink", "env")
        } else if let Some((.., from)) = apns::credentials(hub).await {
            ("apns", from)
        } else if enterprise::credentials(hub).await.is_some() {
            ("enterprise", "enterprise.json")
        } else {
            ("unconfigured", "")
        };
        let raw_devices: Vec<Device> = { let w = self.bots.world_read().await; w.devices.values().cloned().collect() };
        let (dev_diags, mut last) = {
            let g = self.diag.lock().unwrap();
            (g.devices.clone(), g.last.clone())
        };
        let mut devices: Vec<(String, Value)> = raw_devices.iter().filter(|d| d.kind == "alert").map(|d| {
            let h = page::handle(&d.token);
            let dd = dev_diags.get(&h);
            let env = if d.platform == "android" && d.env.is_empty() { "fcm" } else { d.env.as_str() };
            (h.clone(), json!({
                "handle": h,
                "name": d.name,
                "platform": d.platform,
                "env": env,
                "bundle": d.bundle,
                "mute": d.mute,
                "registered_at": d.registered_at,
                "last_status": dd.map(|x| x.last_status.as_str()).filter(|s| !s.is_empty()).unwrap_or("none"),
                "last_error": dd.map(|x| x.last_error.as_str()).unwrap_or(""),
                "last_error_hint": dd.map(|x| x.last_error_hint.as_str()).unwrap_or(""),
                "last_raw_code": dd.map(|x| apns::canonical_code(&x.last_raw_code)).unwrap_or(""),
                "last_at": dd.map(|x| x.last_at).unwrap_or(0),
            }))
        }).collect();
        devices.sort_by(|a, b| a.0.cmp(&b.0));
        let book: Book = hub.setting(BOOK).await.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        let deferred_count = book.held.iter().filter(|i| i.deferred).count() as u64;
        let next_deferred_at = book.held.iter().filter(|i| i.deferred).map(|i| i.due).min();
        let next_deferred_in_s = next_deferred_at.map(|due| due.saturating_sub(now));
        let quiet = hub.setting(QUIET).await.unwrap_or_default();
        let onoff = |b: bool| if b { "on" } else { "off" };
        let c_needs = category_on(hub.setting(CAT_NEEDS).await.as_deref(), CAT_NEEDS);
        let c_mailroom = category_on(hub.setting(CAT_MAILROOM).await.as_deref(), CAT_MAILROOM);
        let c_turns = category_on(hub.setting(CAT_TURNS).await.as_deref(), CAT_TURNS);
        let c_swarm = category_on(hub.setting(CAT_SWARM).await.as_deref(), CAT_SWARM);
        let c_system = category_on(hub.setting(CAT_SYSTEM).await.as_deref(), CAT_SYSTEM);
        let c_reminders = category_on(hub.setting(CAT_REMINDERS).await.as_deref(), CAT_REMINDERS);
        let all_off = !c_needs && !c_mailroom && !c_turns && !c_swarm && !c_system && !c_reminders;
        let settings = json!({
            CAT_NEEDS: onoff(c_needs),
            CAT_MAILROOM: onoff(c_mailroom),
            CAT_TURNS: onoff(c_turns),
            CAT_SWARM: onoff(c_swarm),
            CAT_SYSTEM: onoff(c_system),
            CAT_REMINDERS: onoff(c_reminders),
            DESK_TIMEOUT: timeout_s.to_string(),
            SOUND: onoff(sound_on(hub.setting(SOUND).await.as_deref())),
            SOUND_VOLUME: sound_volume(hub.setting(SOUND_VOLUME).await.as_deref()).to_string(),
            QUIET: if quiet.is_empty() { QUIET_DEFAULT.to_string() } else { quiet },
            QUIET_URGENT: onoff(hub.setting(QUIET_URGENT).await.as_deref() == Some("on")),
        });
        let undelivered = hub.setting(UNDELIVERED).await.unwrap_or_default();
        if last.is_none() && !undelivered.is_empty() {
            let code = apns::canonical_code(&undelivered);
            let (summary, hint) = apns::diagnose(&undelivered);
            last = Some(LastDelivery { at: now, status: "error".into(), sent: 0, failed: 1, reason: summary, hint, raw_code: code.into(), ..Default::default() });
        }
        if let Some(ref mut l) = last {
            l.raw_code = apns::canonical_code(&l.raw_code).into();
            if l.deferred && l.fires_at > 0 { l.fires_in_s = l.fires_at.saturating_sub(now); }
        }
        json!({
            "transport": transport,
            "transport_source": transport_source,
            "timeout_s": timeout_s,
            "all_off": all_off,
            "deferred_count": deferred_count,
            "next_deferred_at": next_deferred_at,
            "next_deferred_in_s": next_deferred_in_s,
            "active_sessions": sessions,
            "any_active": any_active,
            "undelivered": undelivered,
            "settings": settings,
            "devices": devices.into_iter().map(|x| x.1).collect::<Vec<_>>(),
            "last_delivery": last.map(|l| serde_json::to_value(l).unwrap_or(Value::Null)).unwrap_or(Value::Null),
        })
    }
    /// `push.test`: send a test notification through the real carrier (ignores category toggles and quiet/burst).
    /// Unless `force == true`, reports `status: "suppressed"` when an active desktop/web session is within `timeout_s`.
    pub async fn test_push(&self, hub: &Arc<Hub>, force: bool) -> Value {
        let now = now_s();
        let timeout_s = desk_timeout_s(hub.setting(DESK_TIMEOUT).await.as_deref());
        let sessions = hub.desks.sessions_info(hub, now, timeout_s);
        let any_active = sessions.iter().any(|s| s["active"] == true);
        if !force && any_active {
            {
                let mut g = self.diag.lock().unwrap();
                g.last = Some(LastDelivery { at: now, status: "suppressed".into(), sent: 0, failed: 0, reason: "Held because you are active on desktop or web".into(), hint: "Use Send anyway to test delivery while active.".into(), raw_code: String::new(), reason_code: "suppressed_active_session".into(), category: String::new(), fires_at: 0, fires_in_s: 0, suppressed: true, deferred: false });
            }
            persist_diag(hub, &self.diag, now).await;
            return json!({
                "ok": true,
                "status": "suppressed",
                "reason_code": "suppressed_active_session",
                "suppressed": true,
                "timeout_s": timeout_s,
                "active_sessions": sessions,
                "sent": 0,
                "failed": 0,
                "results": [],
                "message": "Held because you are active on desktop or web"
            });
        }
        let devices: Vec<Device> = { let w = self.bots.world_read().await; w.devices.values().filter(|d| d.kind == "alert").cloned().collect() };
        let gate = if std::env::var_os("BACKPLANE_PUSH_SINK").is_none() && apns::credentials(hub).await.is_none() { enterprise::credentials(hub).await } else { None };
        let ios_devices: Vec<Device> = devices.iter().filter(|d| d.platform == "ios").cloned().collect();
        let android_devices: Vec<Device> = devices.iter().filter(|d| d.platform == "android").cloned().collect();
        let transport_name = if std::env::var_os("BACKPLANE_PUSH_SINK").is_some() {
            "sink"
        } else if apns::credentials(hub).await.is_some() {
            "apns"
        } else if gate.is_some() {
            "enterprise"
        } else {
            "unconfigured"
        };
        if gate.is_none() && ios_devices.is_empty() && android_devices.is_empty() {
            return json!({
                "ok": true,
                "status": "no_devices",
                "reason_code": "",
                "suppressed": false,
                "transport": transport_name,
                "sent": 0,
                "failed": 0,
                "results": [],
                "message": "No push devices are registered"
            });
        }
        let say = Say {
            key: collapse_id(&format!("push-test-{now}")),
            title: "Backplane".into(),
            body: "Test notification from Backplane".into(),
            thread: String::new(),
            ask: String::new(),
            reason: "test".into(),
            link: String::new(),
            sub: String::new(),
            room: String::new(),
        };
        let book: Book = hub.setting(BOOK).await.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        let badge = book.badge(unread_asks(hub, &book));
        let sound = sound_audible(hub.setting(SOUND).await.as_deref(), hub.setting(SOUND_VOLUME).await.as_deref());
        let frame = apns::Frame::alert_with_sound(&say, badge, sound);
        if let Some((url, token)) = gate {
            let (mut sent, mut failed, mut why, gw_res) = enterprise::send_detailed(hub, &url, &token, &frame, true).await;
            let known_by_handle: HashMap<String, &Device> = devices.iter().map(|d| (page::handle(&d.token), d)).collect();
            let mut results: Vec<Value> = gw_res.iter().map(|r| {
                let (summary, hint) = apns::diagnose(&r.reason);
                let code = apns::canonical_code(&r.reason);
                let known = known_by_handle.get(&r.handle);
                json!({
                    "handle": r.handle,
                    "name": known.map(|d| d.name.as_str()).unwrap_or(""),
                    "platform": known.map(|d| d.platform.as_str()).unwrap_or("ios"),
                    "env": known.map(|d| d.env.as_str()).filter(|e| !e.is_empty()).unwrap_or("production"),
                    "status": if r.status == 200 { "ok" } else { "error" },
                    "reason": summary,
                    "hint": hint,
                    "raw_code": code,
                })
            }).collect();
            if !android_devices.is_empty() {
                let _ = hub.commit(&json!({"$":"PushSent","key":say.key,"thread":"","ask":"","kind":"test","title":say.title,"body":say.body,"badge":badge,"through":true,"sound":sound,"sent":android_devices.len(),"why":"","link":"","at":now})).await;
                for d in &android_devices {
                    let h = page::handle(&d.token);
                    let error = match self.carrier.clone().send(hub.clone(), d.clone(), frame.clone()).await {
                        Sent::Ok => { sent += 1; None }
                        Sent::Later(raw) => Some(raw),
                        Sent::Dead(raw) => {
                            let _ = hub.commit(&crate::net::devices::dropped(&json!({"token":d.token}), now)).await;
                            Some(raw)
                        }
                    };
                    if let Some(raw) = &error { failed += 1; why = Some(raw.clone()); }
                    let status = if error.is_some() { "error" } else { "ok" };
                    let reason = error.unwrap_or_default();
                    self.diag.lock().unwrap().devices.insert(h.clone(), DeviceDiag { last_status: status.into(), last_error: reason.clone(), last_error_hint: String::new(), last_raw_code: reason.clone(), last_at: now });
                    results.push(json!({"handle": h, "name": d.name, "platform": "android", "env": "fcm", "status": status, "reason": reason, "hint": "", "raw_code": reason}));
                }
            }
            let (summary, hint) = why.as_deref().map(apns::diagnose).unwrap_or_default();
            let raw_code = why.as_deref().map(apns::canonical_code).unwrap_or("");
            {
                let mut g = self.diag.lock().unwrap();
                for r in &gw_res {
                    let (s, h) = apns::diagnose(&r.reason);
                    g.devices.insert(r.handle.clone(), DeviceDiag { last_status: if r.status == 200 { "ok".into() } else { "error".into() }, last_error: s, last_error_hint: h, last_raw_code: apns::canonical_code(&r.reason).into(), last_at: now });
                }
                g.last = Some(LastDelivery { at: now, status: if sent > 0 && failed == 0 { "ok".into() } else if failed > 0 { "error".into() } else { "no_devices".into() }, sent, failed, reason: summary.clone(), hint: hint.clone(), raw_code: raw_code.into(), ..Default::default() });
            }
            persist_diag(hub, &self.diag, now).await;
            return json!({
                "ok": true,
                "status": if sent > 0 && failed == 0 { "ok" } else if failed > 0 { "error" } else { "no_devices" },
                "reason_code": "",
                "suppressed": false,
                "transport": "enterprise",
                "sent": sent,
                "failed": failed,
                "reason": summary,
                "hint": hint,
                "raw_code": raw_code,
                "results": results,
            });
        }
        let (mut sent, mut failed, mut first_raw) = (0u64, 0u64, String::new());
        let mut results = Vec::new();
        for d in ios_devices.iter().chain(&android_devices) {
            let h = page::handle(&d.token);
            match self.carrier.clone().send(hub.clone(), d.clone(), frame.clone()).await {
                Sent::Ok => {
                    sent += 1;
                    self.diag.lock().unwrap().devices.insert(h.clone(), DeviceDiag { last_status: "ok".into(), last_error: String::new(), last_error_hint: String::new(), last_raw_code: String::new(), last_at: now });
                    results.push(json!({"handle": h, "name": d.name, "platform": d.platform, "env": d.env, "status": "ok", "reason": "", "hint": "", "raw_code": ""}));
                }
                Sent::Dead(raw) => {
                    failed += 1;
                    if first_raw.is_empty() { first_raw = raw.clone(); }
                    let (summary, hint) = apns::diagnose(&raw);
                    let code = apns::canonical_code(&raw);
                    let _ = hub.commit(&crate::net::devices::dropped(&json!({"token": d.token}), now)).await;
                    self.diag.lock().unwrap().devices.insert(h.clone(), DeviceDiag { last_status: "dead".into(), last_error: summary.clone(), last_error_hint: hint.clone(), last_raw_code: code.into(), last_at: now });
                    results.push(json!({"handle": h, "name": d.name, "platform": d.platform, "env": d.env, "status": "dead", "reason": summary, "hint": hint, "raw_code": code}));
                }
                Sent::Later(raw) => {
                    failed += 1;
                    if first_raw.is_empty() { first_raw = raw.clone(); }
                    let (summary, hint) = apns::diagnose(&raw);
                    let code = apns::canonical_code(&raw);
                    self.diag.lock().unwrap().devices.insert(h.clone(), DeviceDiag { last_status: "error".into(), last_error: summary.clone(), last_error_hint: hint.clone(), last_raw_code: code.into(), last_at: now });
                    results.push(json!({"handle": h, "name": d.name, "platform": d.platform, "env": d.env, "status": "error", "reason": summary, "hint": hint, "raw_code": code}));
                }
            }
        }
        if !android_devices.is_empty() {
            let _ = hub.commit(&json!({"$":"PushSent","key":say.key,"thread":"","ask":"","kind":"test","title":say.title,"body":say.body,"badge":badge,"through":true,"sound":sound,"sent":sent,"why":"","link":"","at":now})).await;
        }
        let (summary, hint) = apns::diagnose(&first_raw);
        let first_code = apns::canonical_code(&first_raw);
        self.diag.lock().unwrap().last = Some(LastDelivery { at: now, status: if sent > 0 && failed == 0 { "ok".into() } else { "error".into() }, sent, failed, reason: summary.clone(), hint: hint.clone(), raw_code: first_code.into(), ..Default::default() });
        persist_diag(hub, &self.diag, now).await;
        json!({
            "ok": true,
            "status": if sent > 0 && failed == 0 { "ok" } else { "error" },
            "reason_code": "",
            "suppressed": false,
            "transport": transport_name,
            "sent": sent,
            "failed": failed,
            "reason": summary,
            "hint": hint,
            "raw_code": first_code,
            "results": results,
        })
    }
    /// A test's explicit tick: every secret reminder waiting for its hour is due now, so no test waits on the clock.
    #[cfg(test)] pub fn remind_now(&self) { let _ = self.tx.send(Msg::RemindNow); }
    /// A test's explicit tick: every held/deferred item is due now, so deterministic timeline tests never sleep.
    #[cfg(test)] pub fn flush_now(&self) { let _ = self.tx.send(Msg::FlushNow); }
    /// Test only: returns once the worker has handled everything sent to it before this call (its messages are handled in order, one at a time)
    #[cfg(test)] pub async fn drained(&self) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tx.send(Msg::Drained(tx)).expect("the push worker stopped before draining");
        tokio::time::timeout(Duration::from_secs(180), rx).await.expect("the push worker never drained").expect("the push worker stopped while draining");
    }
}
struct Watch(Arc<Push>);
impl crate::api::Observer for Watch {
    fn committed(&self, _hub: &Arc<Hub>, events: &[Value], _first: u32) {
        for e in events { let tx = &self.0.tx; let _ = match e["$"].as_str() {
            Some("PushOrdered") => tx.send(Msg::Order(e.clone())),
            Some("DeviceRegistered" | "DeviceDropped" | "DevicePrefs") => tx.send(Msg::Devices),
            Some("AskClosed") => tx.send(Msg::Asked(e["id"].as_str().unwrap_or("").into())),
            Some("MessagePosted") if e["role"] == "user" && crate::state::fam::turnend::policy_direct(e["msg"].as_str().unwrap_or(""), e["text"].as_str().unwrap_or("")) => tx.send(Msg::Spoke(e["thread"].as_str().unwrap_or("").into())),
            Some("SettingSet") if matches!(e["key"].as_str(), Some(QUIET | QUIET_URGENT)) => tx.send(Msg::Prefs),
            Some("SettingSet") if e["key"].as_str() == Some(DESK_TIMEOUT) => tx.send(Msg::TimeoutChanged),
            // the person saw the import's summary: its notice leaves the book (it has no thread to be seen in)
            Some("SettingSet") if e["key"].as_str() == Some(crate::import014::ACK) => tx.send(Msg::Seen(String::new())),
            Some("SettingSet") if e["key"].as_str().map_or(false, |k| k.starts_with(SIGNIN)) => tx.send(Msg::SignIn(e["key"].as_str().unwrap_or("").into(), e["value"].as_str().unwrap_or("").into())),
            Some("SettingSet") if e["key"].as_str().map_or(false, |k| k.starts_with(SECRET)) => tx.send(Msg::Secret(e["key"].as_str().unwrap_or("").trim_start_matches(SECRET).into(), e["value"].as_str().unwrap_or("").into())),
            Some("SettingSet") if e["key"].as_str().is_some_and(|k| k.starts_with(widgets::KEY)) => tx.send(Msg::Widget(e["key"].as_str().unwrap_or("").trim_start_matches(widgets::KEY).into())),
            _ => Ok(()),
        }; }
    }
}

/// `push.seen {thread}`, `push.clear`, `push.mark_all_read`, `push.state`, `push.status`, `push.test`, `push.mute {thread, seconds}` (0 ends it), `glance.get`.
struct PushRpc(Arc<Push>);
impl crate::api::RpcHandler for PushRpc {
    fn methods(&self) -> &'static [&'static str] { &["push.seen", "push.state", "push.clear", "push.mark_all_read", "push.status", "push.test", "push.mute", "glance.get"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a crate::api::Caller, id: &'a Value, method: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if method == "push.clear" { self.0.clear(); return vec![json!({"t":"reply","id":id,"ok":true})] }
            if method == "push.mark_all_read" {
                return vec![match self.0.mark_all_read().await { Ok(r) => json!({"t":"reply","id":id,"ok":true,"result":r}), Err(e) => json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")}) }]
            }
            if method == "push.seen" { self.0.seen(p["thread"].as_str().unwrap_or("")); return vec![json!({"t":"reply","id":id,"ok":true})] }
            if method == "glance.get" { return vec![json!({"t":"reply","id":id,"ok":true,"result":glance::snapshot(hub, &self.0.bots, &self.0.live, p["private"] == true).await})] }
            if method == "push.mute" {
                let (thread, now) = (p["thread"].as_str().unwrap_or(""), now_s());
                if thread.is_empty() { return vec![json!({"t":"reply","id":id,"ok":false,"error":"a thread"})] }
                let mut m = mutes(hub.setting(MUTES).await.as_deref(), now);
                let until = match p["seconds"].as_u64().unwrap_or(3600).min(MUTE_MAX_S) { 0 => { m.remove(thread); 0 } s => { m.insert(thread.into(), now + s); now + s } };
                let v = if m.is_empty() { String::new() } else { serde_json::to_string(&m).unwrap_or_default() };
                return vec![match hub.commit(&json!({"$":"SettingSet","key":MUTES,"value":v,"at":now})).await { Ok(_) => json!({"t":"reply","id":id,"ok":true,"result":{"thread":thread,"until":until}}), Err(e) => json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")}) }];
            }
            if method == "push.status" { return vec![json!({"t":"reply","id":id,"ok":true,"result":self.0.status(hub).await})] }
            if method == "push.test" {
                let force = p.get("force").and_then(Value::as_bool).unwrap_or(false);
                return vec![json!({"t":"reply","id":id,"ok":true,"result":self.0.test_push(hub, force).await})];
            }
            let book: Book = hub.setting(BOOK).await.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
            let mut keys: Vec<String> = book.open.iter().filter(|i| !book.is_read(i)).map(|i| i.key.clone()).collect(); keys.sort(); keys.dedup();
            let quiet = hub.setting(QUIET).await.unwrap_or_default();
            let mut pending = Vec::new();
            if p["pending"] == true {
                let streamer = hub.setting("privacy.streamer").await.as_deref() == Some("on");
                let home = self.0.bots.world_read().await.triage_thread();
                let urgent = hub.setting(QUIET_URGENT).await.as_deref() == Some("on");
                let sound = sound_audible(hub.setting(SOUND).await.as_deref(), hub.setting(SOUND_VOLUME).await.as_deref());
                let items: Vec<(&String, Say, String)> = {
                    let m = hub.model().await;
                    keys.iter().rev().take(40).map(|key| {
                        let rows: Vec<_> = book.open.iter().filter(|i| &i.key == key).cloned().collect();
                        let title = m.threads.get(&rows[0].thread).map(|t| t.title.as_str()).unwrap_or("");
                        let mut say = collapse(&rows, title, &home, "");
                        let root = if streamer {
                            say.title = "Backplane".into();
                            say.body = "•••".into();
                            String::new()
                        } else {
                            crate::data::thread_root(&m, &say.thread)
                        };
                        (key, say, root)
                    }).collect()
                };
                for (key, say, root) in items {
                    let quick = if streamer {
                        String::new()
                    } else {
                        crate::data::quick_approval(hub, &root, &say.thread, &say.ask).unwrap_or_default()
                    };
                    pending.push(json!({"quick":quick,"through":urgent && say.reason=="needs_you","key":key,"title":say.title,"body":say.body,"thread":say.thread,"ask":say.ask,"subKey":say.sub,"room":say.room,"link":say.link,"kind":say.reason,"hub":hub_url(),"sound":sound}));
                }
            }
            vec![json!({"t":"reply","id":id,"ok":true,"result":{"pending":pending,"keys":keys,"badge":book.badge(unread_asks(hub, &book)),"mutes":mutes(hub.setting(MUTES).await.as_deref(), now_s()),"quiet":if quiet.is_empty() { QUIET_DEFAULT.to_string() } else { quiet },"urgent":hub.setting(QUIET_URGENT).await.as_deref() == Some("on"),"timeout_s":desk_timeout_s(hub.setting(DESK_TIMEOUT).await.as_deref())}})]
        })
    }
}
pub fn start(hub: &Arc<Hub>, bots: Arc<Bots>) -> Arc<Push> { start_with(hub, bots, Arc::new(apns::Apns::new())) }
pub fn start_with(hub: &Arc<Hub>, bots: Arc<Bots>, carrier: Arc<dyn Carrier>) -> Arc<Push> {
    let (tx, rx) = mpsc::unbounded_channel();
    let diag = Arc::new(Mutex::new(Diagnostics::default()));
    let live = Arc::new(glance::Live::default());
    hub.register_observer(live.clone());
    let p = Arc::new(Push { tx, bots: bots.clone(), carrier: carrier.clone(), diag: diag.clone(), live: live.clone() });
    island::start(hub, &bots, &carrier, &live);
    hub.register_rpc(Arc::new(widgets::Rpc(p.clone())));
    hub.register_observer(Arc::new(Watch(p.clone())));
    hub.register_rpc(Arc::new(PushRpc(p.clone())));
    hub.register_rpc(Arc::new(page::NotifyPage(bots.clone(), p.clone())));
    // said once at start, so a hub that cannot push says so in its log (never the values)
    { let hub = hub.clone(); tokio::spawn(async move { match apns::credentials(&hub).await { Some((.., from)) => eprintln!("backplane: push: APNs configured (from {from})"), None => match enterprise::credentials(&hub).await { Some((url, _)) => eprintln!("backplane: push: Enterprise push gateway configured ({url})"), None => eprintln!("backplane: push: APNs is not configured: set push.apns.key, push.apns.keyid and push.apns.team, or write ~/.config/backplane/apns.env") } } }); }
    tokio::spawn(Worker { hub: hub.clone(), bots, carrier, book: Book::default(), diag, widgets: Default::default() }.run(rx));
    p
}

struct Worker { hub: Arc<Hub>, bots: Arc<Bots>, carrier: Arc<dyn Carrier>, book: Book, diag: Arc<Mutex<Diagnostics>>, widgets: widgets::Told }
fn now_s() -> u64 { now_ms() / 1000 }
impl Worker {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Msg>) {
        self.book = self.hub.setting(BOOK).await.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        if let Some(d) = self.hub.setting(DIAG).await.and_then(|v| serde_json::from_str::<Diagnostics>(&v).ok()) {
            *self.diag.lock().unwrap() = d;
        } else if let Some(undeliv) = self.hub.setting(UNDELIVERED).await.filter(|s| !s.is_empty()) {
            let code = apns::canonical_code(&undeliv);
            let (summary, hint) = apns::diagnose(&undeliv);
            self.diag.lock().unwrap().last = Some(LastDelivery { at: now_s(), status: "error".into(), sent: 0, failed: 1, reason: summary, hint, raw_code: code.into(), ..Default::default() });
        }
        self.publish_devices().await;
        loop {
            // a timer only while something is held; nothing runs otherwise
            let wait = self.book.next().into_iter().chain(self.widgets.due()).min().map(|t| Duration::from_secs(t.saturating_sub(now_s())));
            let msg = match wait {
                Some(d) => tokio::select! { m = rx.recv() => m.map(Some), _ = tokio::time::sleep(d) => Some(None) },
                None => rx.recv().await.map(Some),
            };
            match msg { None => return, Some(None) => { self.tell_widgets().await; if self.book.next().is_some_and(|t| t <= now_s()) { self.flush().await } } Some(Some(m)) => self.on(m).await }
        }
    }
    /// The phones that hear a push, for the Notifications page (`info["push.devices"]`: handles, never tokens).
    async fn publish_devices(&self) { let v = { let w = self.bots.world_read().await; page::devices_info(w.devices.values()) }; self.hub.set_info("push.devices", &v).await; }
    async fn on(&mut self, m: Msg) {
        match m {
            Msg::Devices => self.publish_devices().await,
            Msg::Order(e) => self.order(e).await,
            Msg::Asked(id) => { let d = Dealt { ask: id.clone(), ..Default::default() }; self.deal(d, move |i| !id.is_empty() && i.ask == id).await }
            // an approval stays until it is answered: looking at it is not dealing with it
            // and so does a secret request: it leaves when the secret is set or dismissed (`Msg::Secret`)
            Msg::Spoke(t) | Msg::Seen(t) => self.deal(Dealt { thread: t.clone(), ..Default::default() }, move |i| i.thread == t && i.ask.is_empty() && !secret_item(&i.id)).await,
            Msg::Clear => self.deal(Dealt::default(), |i| i.ask.is_empty() && !secret_item(&i.id)).await,
            Msg::MarkAllRead(done) => self.mark_all_read(done).await,
            Msg::Secret(name, v) => self.secret(&name, &v).await,
            Msg::Widget(id) => { self.widgets.changed(&id, now_s()); self.tell_widgets().await }
            #[cfg(test)] Msg::Drained(done) => { let _ = done.send(()); }
            #[cfg(test)] Msg::RemindNow => { for i in &mut self.book.held { if i.id.ends_with("-again") { i.due = 0 } } self.flush().await }
            #[cfg(test)] Msg::FlushNow => { for i in &mut self.book.held { if !i.id.ends_with("-again") { i.due = 0 } } self.flush().await }
            // the record of an expired sign-in: the alert, once; its clearing (the account is back) takes it off every phone
            Msg::SignIn(key, v) => {
                let provider = key.strip_prefix(SIGNIN).unwrap_or("").to_string();
                if v.is_empty() { let pre = format!("signin-{provider}-"); return self.deal(Dealt::default(), move |i| i.id.starts_with(&pre)).await }
                let rec: Value = serde_json::from_str(&v).unwrap_or(Value::Null);
                let e = { let w = self.bots.world_read().await; signin_order(&w, &key, &rec, now_s()) };
                match e { Some(e) => { let _ = self.hub.commit(&e).await; } None => eprintln!("push: a sign-in expired and there is no uberbot to say so") }
            }
            Msg::Prefs => {
                let now = now_s();
                let q = self.quiet_end(now).await;
                // Only adjust quiet-held items; preserve active-session deferred timers and 1-hour secret reminders.
                for i in &mut self.book.held {
                    if !i.deferred && !i.id.ends_with("-again") {
                        i.due = q.unwrap_or(now).max(now);
                    }
                }
                self.save().await;
            }
            Msg::TimeoutChanged => {
                let now = now_s();
                let timeout_s = desk_timeout_s(self.hub.setting(DESK_TIMEOUT).await.as_deref());
                let mut any_due = false;
                for i in &mut self.book.held {
                    if i.deferred {
                        if timeout_s == 0 {
                            i.due = 0;
                            any_due = true;
                        } else {
                            i.due = i.due.min(i.at.saturating_add(timeout_s));
                            if i.due <= now { any_due = true; }
                        }
                    }
                }
                if any_due { self.flush().await; } else { self.save().await; }
            }
        }
    }
    /// A secret request: its alert, its line in the uberbot's conversation and its one reminder, once a request (asking again while it waits adds nothing); its end clears them.
    async fn secret(&mut self, name: &str, v: &str) {
        let pre = secret_id(name);
        if v.is_empty() { return self.deal(Dealt::default(), move |i| i.id.starts_with(&pre)).await }
        if self.book.open.iter().chain(&self.book.held).any(|i| i.id.starts_with(&pre)) { return }
        let b: Value = serde_json::from_str(v).unwrap_or(Value::Null);
        let (thread, purpose) = (b["thread"].as_str().unwrap_or("").to_string(), b["purpose"].as_str().unwrap_or("").to_string());
        let at = b["at"].as_u64().filter(|a| *a > 0).unwrap_or_else(now_s);
        let title = { let m = self.hub.model().await; m.threads.get(&thread).map(|t| t.title.clone()).unwrap_or_default() };
        let (e, home) = { let w = self.bots.world_read().await; (secret_order(&w, name, &thread, &secret_say(name, &purpose, &title, false), at), w.triage_thread()) };
        let Some(e) = e else { eprintln!("push: an agent asked for the secret {name} and there is no uberbot to alert the phones"); return };
        // the uberbot's conversation: the ask in its own words, linking to the masked box (a `tell:` line, as notify_person writes from a private turn)
        if !home.is_empty() && home != thread {
            let _ = self.hub.commit(&json!({"$":"MessagePosted","thread":home,"msg":format!("tell:{pre}{at}"),"role":"assistant","text":secret_tell(name, &purpose, &title, &thread),"at":at})).await;
        }
        // the reminder waits in the book: it survives a restart, and the request's end takes it out with the alert
        self.book.held.push(Item { id: format!("{pre}{at}-again"), reason: "needs_you".into(), thread: thread.clone(), text: plain(&secret_say(name, &purpose, &title, true), 500), at, due: at + SECRET_AGAIN_S, ..Default::default() });
        self.save().await;
        let _ = self.hub.commit(&e).await;
    }
    async fn quiet_end(&self, now: u64) -> Option<u64> {
        let spec = self.hub.setting(QUIET).await.unwrap_or_default();
        let spec = if spec.is_empty() { QUIET_DEFAULT.to_string() } else { spec };
        let rule = { let w = self.bots.world_read().await; let z = crate::bots::clock::Zones { settings: &w.settings }; let n = z.person();
            if n == "UTC" { crate::bots::clock::TzRule::parse(ZONE_DEFAULT) } else { z.rule(&n).or_else(|| crate::bots::clock::TzRule::parse(ZONE_DEFAULT)) } };
        let wall = rule.map_or(now, |r| r.wall(now));
        quiet_left(&spec, wall).map(|left| now + left)
    }
    async fn urgent_allowed(&self) -> bool {
        self.hub.setting(QUIET_URGENT).await.as_deref() == Some("on")
    }
    async fn through_quiet(&self, reason: &str) -> bool {
        reason == "needs_you" && self.urgent_allowed().await
    }
    async fn order(&mut self, e: Value) {
        let (ok, is_swarm) = {
            let w = self.bots.world_read().await;
            let th = e["thread"].as_str().unwrap_or("");
            let sw = !th.is_empty() && w.rooms.values().any(|r| !r.deleted && r.swarm() && r.members.iter().any(|m| m.strip_prefix("thread:") == Some(th)));
            (admit(&e, &w), sw)
        };
        if !ok { eprintln!("push: an order with no source was refused"); return }
        let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
        let now = now_s();
        let (how, kind) = (s("how"), s("kind"));
        let mut item = Item { id: s("id"), reason: s("reason"), thread: s("thread"), ask: s("ask"), text: s("text"), at: e["at"].as_u64().unwrap_or(now), due: 0, key: String::new(), link: s("link"), sub: s("sub"), room: s("room"), deferred: false, once_deferred: false };
        // Category enforcement: respect granular per-category hub settings on every push trigger.
        let cat = category_of(&how, &item.reason, &item.id, &kind, is_swarm);
        let cat_allowed = if cat == CAT_TURNS {
            category_on(self.hub.setting(CAT_TURNS).await.as_deref(), CAT_TURNS)
                || self.hub.setting(CAT_ALL).await.as_deref() == Some("on")
        } else {
            category_on(self.hub.setting(cat).await.as_deref(), cat)
        };
        if !cat_allowed {
            self.diag.lock().unwrap().last = Some(LastDelivery { at: now, status: "suppressed".into(), sent: 0, failed: 0, reason: "Notification category is turned off".into(), hint: String::new(), raw_code: String::new(), reason_code: "suppressed_category_off".into(), category: cat.into(), fires_at: 0, fires_in_s: 0, suppressed: true, deferred: false });
            persist_diag(&self.hub, &self.diag, now).await;
            return;
        }
        // Closed-ask guard: never push for an ask that is already answered/closed.
        if !item.ask.is_empty() && crate::data::ask_thread(&self.hub, &item.ask).is_none() { return }
        // Deterministic dedup: never double-deliver or double-count across retries/reconnects/restarts.
        if self.book.is_duplicate(&item, now) { return }
        // a thread the person muted keeps its news to itself; what waits on them still comes
        if item.ask.is_empty() && item.reason != "needs_you" && mutes(self.hub.setting(MUTES).await.as_deref(), now).contains_key(&item.thread) {
            self.book.remember(&item.id, now);
            self.diag.lock().unwrap().last = Some(LastDelivery { at: now, status: "suppressed".into(), reason: "The thread is muted".into(), reason_code: "suppressed_thread_muted".into(), suppressed: true, ..Default::default() });
            self.save().await;
            return persist_diag(&self.hub, &self.diag, now).await;
        }
        let quiet = self.quiet_end(now).await;
        let through = self.through_quiet(&item.reason).await;
        let burst = self.hub.setting(BURST).await.and_then(|v| v.parse().ok()).unwrap_or(BURST_S);
        let base_due = route(now, self.book.last, burst, quiet, through);
        // Presence-aware active desktop/web suppression & grace timeout.
        let timeout_s = desk_timeout_s(self.hub.setting(DESK_TIMEOUT).await.as_deref());
        let presence = self.hub.desks.presence(&self.hub, &item.thread, now, timeout_s);
        let is_urgent = !item.ask.is_empty() || secret_item(&item.id) || item.reason == "needs_you" || item.id.starts_with("signin-");
        match decide_presence(presence, is_urgent, now, timeout_s) {
            PresenceAction::Suppress => {
                self.book.remember(&item.id, now);
                self.diag.lock().unwrap().last = Some(LastDelivery { at: now, status: "suppressed".into(), sent: 0, failed: 0, reason: "Active desktop or web session viewing this thread".into(), hint: String::new(), raw_code: String::new(), reason_code: "suppressed_viewing_thread".into(), category: String::new(), fires_at: 0, fires_in_s: 0, suppressed: true, deferred: false });
                self.save().await;
                persist_diag(&self.hub, &self.diag, now).await;
            }
            PresenceAction::DeferUntil(defer_due) => {
                let due = base_due.map_or(defer_due, |r| r.max(defer_due));
                item.due = due;
                item.deferred = true;
                item.once_deferred = true;
                self.book.held.push(item);
                self.diag.lock().unwrap().last = Some(LastDelivery { at: now, status: "deferred".into(), sent: 0, failed: 0, reason: "Held while desktop or web session is active".into(), hint: String::new(), raw_code: String::new(), reason_code: "deferred_active_session".into(), category: String::new(), fires_at: due, fires_in_s: due.saturating_sub(now), suppressed: false, deferred: true });
                self.save().await;
                persist_diag(&self.hub, &self.diag, now).await;
            }
            PresenceAction::DeliverNow => match base_due {
                Some(t) => { item.due = t; self.book.held.push(item); self.save().await }
                None => self.deliver(vec![item]).await,
            },
        }
    }
    async fn flush(&mut self) {
        let now = now_s();
        let mut d = self.book.due(now);
        // a reminder due in quiet hours waits for their end, as any order does (`route`)
        if d.iter().any(|i| i.id.ends_with("-again")) {
            if let (Some(q), false) = (self.quiet_end(now).await, self.urgent_allowed().await) { let (wait, go): (Vec<Item>, Vec<Item>) = d.into_iter().partition(|i| i.id.ends_with("-again")); d = go; self.book.held.extend(wait.into_iter().map(|i| Item { due: q, ..i })); }
        }
        // Re-validate due items: drop already-closed asks and non-urgent deferred items whose thread is now actively viewed.
        // Never re-defer a once_deferred item (guarantees zero infinite deferral when user walks away).
        let timeout_s = desk_timeout_s(self.hub.setting(DESK_TIMEOUT).await.as_deref());
        let mut ready = Vec::with_capacity(d.len());
        for mut i in d {
            if !i.ask.is_empty() && crate::data::ask_thread(&self.hub, &i.ask).is_none() {
                self.book.remember(&i.id, now);
                continue;
            }
            if i.deferred {
                let is_urgent = !i.ask.is_empty() || secret_item(&i.id) || i.reason == "needs_you" || i.id.starts_with("signin-");
                if !is_urgent && self.hub.desks.presence(&self.hub, &i.thread, now, timeout_s) == Presence::ActiveSameThread {
                    self.book.remember(&i.id, now);
                    continue;
                }
                i.deferred = false;
            }
            ready.push(i);
        }
        if ready.is_empty() { return self.save().await }
        // a secret's reminder takes the place of the alert it repeats (one on the phone, one in the badge)
        let first: Vec<String> = ready.iter().filter_map(|i| i.id.strip_suffix("-again").map(str::to_string)).collect();
        if !first.is_empty() { self.deal(Dealt::default(), move |i| first.contains(&i.id)).await }
        self.deliver(ready).await
    }
    async fn deliver(&mut self, mut items: Vec<Item>) {
        let now = now_s();
        let (devices, home) = { let w = self.bots.world_read().await; (w.devices.values().cloned().collect::<Vec<_>>(), w.triage_thread()) };
        let title = { let m = self.hub.model().await; items.first().and_then(|i| m.threads.get(&i.thread)).map(|t| t.title.clone()).unwrap_or_default() };
        let mut say = collapse(&items, &title, &home, &format!("{now}-{}", items.len()));
        let streamer = self.hub.setting("privacy.streamer").await.as_deref() == Some("on");
        if streamer {
            say.title = "Backplane".into();
            say.body = "•••".into();
        }
        // a thread's newer news replaces its older on the phone (same collapse id), so the book holds one
        self.book.open.retain(|o| !(thread_news(o) && items.iter().any(|i| thread_news(i) && i.thread == o.thread)));
        for i in &mut items { i.key = say.key.clone(); i.deferred = false; self.book.remember(&i.id, now); }
        // an alert held past Mark all as read is news again now that a phone says it
        self.book.read.retain(|r| !items.iter().any(|i| i.ask == *r));
        self.book.open.extend(items.iter().cloned()); self.book.last = now; self.book.trim(now);
        let through = self.through_quiet(&say.reason).await;
        let badge = self.book.badge(self.asks());
        let sound = sound_audible(self.hub.setting(SOUND).await.as_deref(), self.hub.setting(SOUND_VOLUME).await.as_deref());
        let root = crate::data::thread_root(&*self.hub.model().await, &say.thread);
        let quick = if streamer { String::new() } else { crate::data::quick_approval(&self.hub,&root,&say.thread,&say.ask).unwrap_or_default() };
        let (kind, risk) = crate::data::ask_risk(&self.hub, &root, &say.ask);
        let needs = !say.ask.is_empty() || say.reason == "needs_you";
        let project = { let m = self.hub.model().await; m.threads.get(&say.thread).map(|t| t.project.clone()).unwrap_or_default() };
        let frame = apns::Frame::alert_with_sound(&say, badge, sound).treated(&treat(&say, &kind, risk, !quick.is_empty()), &quick).criteria(needs, &project, streamer);
        // for a phone whose own Focus hides names: the same alert, saying nothing
        let hidden = { let mut s = say.clone(); s.title = "Backplane".into(); s.body = "•••".into(); apns::Frame::alert_with_sound(&s, badge, sound).treated(&treat(&s, &kind, risk, false), "").criteria(needs, &project, true) };
        let bot = self.bots.world_read().await.bots.iter().find(|(_, b)| !b.deleted && b.thread == say.thread).map(|(id,_)|id.clone()).unwrap_or_default();
        let mut android_frame = frame.clone();
        android_frame.payload["quick"] = json!(quick);
        android_frame.payload["botId"] = json!(bot);
        android_frame.payload["through"] = json!(through);
        let (a, af, aw) = self.send(devices.iter().filter(|d| android::registered(d) && (!d.mute || through)), &android_frame).await;
        let hearing: Vec<&Device> = devices.iter().filter(|d| hears(d, through)).collect();
        // no APNs key of this hub's own: the person's Enterprise gateway holds it (the phone registers its token there). Test doubles and the sink keep the carrier's path.
        let gate = if std::env::var_os("BACKPLANE_PUSH_SINK").is_none() && apns::credentials(&self.hub).await.is_none() { enterprise::credentials(&self.hub).await } else { None };
        let (sent, failed, why) = match &gate {
            Some((url, token)) => {
                // the gateway sends one text to every phone, so one that hides names hides them on all
                let (s, f, w, res) = enterprise::send_detailed(&self.hub, url, token, if hearing.iter().any(|d| d.private) { &hidden } else { &frame }, through).await;
                let mut g = self.diag.lock().unwrap();
                for r in &res {
                    let (summary, hint) = apns::diagnose(&r.reason);
                    g.devices.insert(r.handle.clone(), DeviceDiag { last_status: if r.status == 200 { "ok".into() } else { "error".into() }, last_error: summary, last_error_hint: hint, last_raw_code: r.reason.clone(), last_at: now });
                }
                (s, f, w)
            }
            None => {
                let (a, af, aw) = self.send(hearing.iter().copied().filter(|d| !d.private), &frame).await;
                let (b, bf, bw) = self.send(hearing.iter().copied().filter(|d| d.private), &hidden).await;
                (a + b, af + bf, aw.or(bw))
            }
        };
        let (sent, failed, why) = (sent+a, failed+af, why.or(aw));
        {
            let raw = why.clone().unwrap_or_default();
            let (summary, hint) = apns::diagnose(&raw);
            let status = if sent > 0 && failed == 0 { "ok" } else if failed > 0 || why.is_some() { "error" } else { "no_devices" };
            self.diag.lock().unwrap().last = Some(LastDelivery { at: now, status: status.into(), sent, failed, reason: summary, hint, raw_code: apns::canonical_code(&raw).into(), ..Default::default() });
        }
        let url = crate::settings::alerts::deep_link(&say.thread, &say.ask, &say.sub, &say.room, &say.link);
        let ev = json!({"$":"PushSent","quick":quick,"key":say.key,"thread":say.thread,"ask":say.ask,"sub":say.sub,"room":say.room,"url":url,"kind":say.reason,"title":say.title,"body":say.body,"badge":badge,"through":through,"sound":sound,"sent":sent,"why":if sent > 0 { "" } else { why.as_deref().unwrap_or("") },"link":say.link,"at":now});
        let _ = self.hub.commit(&ev).await;
        if !hearing.is_empty() || sent > 0 || (gate.is_some() && why.is_some()) { self.undelivered(if sent > 0 { None } else { why }, &home, now).await }
        self.save().await;
        persist_diag(&self.hub, &self.diag, now).await;
    }
    /// Push.undelivered: phones are registered and an alert reached none of them (Nov 18: the wipe took the APNs key file, and for hours every push went to no phone while
    /// the hub only said so in its log). The person hears it once a cause, in the uberbot's conversation, and notify_person stops answering "sent"; the first alert that gets through clears it.
    async fn undelivered(&self, why: Option<String>, home: &str, now: u64) {
        let prev = self.hub.setting(UNDELIVERED).await.unwrap_or_default();
        let Some(why) = why else { if !prev.is_empty() { let _ = self.hub.commit(&json!({"$":"SettingSet","key":UNDELIVERED,"value":"","at":now})).await; } return };
        let text = apns::explain(&self.hub, &why).await;
        if text == prev { return }
        let mut evs = vec![json!({"$":"SettingSet","key":UNDELIVERED,"value":text,"at":now})];
        if !home.is_empty() { evs.push(json!({"$":"MessagePosted","thread":home,"msg":format!("tell:push-undelivered-{now}"),"role":"assistant","text":apns::undelivered_tell(&text),"at":now})) }
        for e in evs { let _ = self.hub.commit(&e).await; }
    }
    async fn deal(&mut self, what: Dealt, dealt: impl Fn(&Item) -> bool) {
        let now = now_s();
        let asks = self.asks();
        let old_badge = self.book.badge(asks);
        let cancelled_ids: Vec<String> = self.book.held.iter().filter(|i| dealt(i)).map(|i| i.id.clone()).collect();
        let (keys, changed) = self.book.deal(dealt);
        if !changed { return }
        for id in &cancelled_ids { self.book.remember(id, now); }
        self.save().await;
        let badge = self.book.badge(asks);
        // If only deferred (never-delivered) items were cancelled and the phone badge did not change, no silent clear push is needed.
        if keys.is_empty() && badge == old_badge { return }
        let frame = apns::Frame::clear(&keys, badge).dismissing(&what);
        // recorded first: a socket (Android, the desktop) hears the clear no later than a phone does
        let _ = self.hub.commit(&json!({"$":"PushCleared","keys":keys,"badge":badge,"at":now})).await;
        self.tell_cleared(&frame).await
    }
    /// `push.mark_all_read`. The worker owns the book, so nothing moves in it between what is read here and what is written; `done` hears it before the phones
    /// do, which may take their time.
    async fn mark_all_read(&mut self, done: tokio::sync::oneshot::Sender<anyhow::Result<Value>>) {
        let now = now_s();
        let before = self.book.badge(self.asks());
        let asks: Vec<String> = crate::data::open_ask_index(&self.hub).into_iter().map(|a| a.0).collect();
        let mut book = self.book.clone();
        let (keys, notifications) = book.read_all(&asks, now);
        let set = |k: &str, v: &str| json!({"$":"SettingSet","key":k,"value":v,"at":now});
        let mut evs = vec![];
        if book != self.book { match serde_json::to_string(&book) { Ok(v) => evs.push(set(BOOK, &v)), Err(e) => { let _ = done.send(Err(e.into())); return } } }
        let marks = thread_marks(&self.hub, now);
        evs.extend(marks.iter().map(|(k, v)| set(k, v)));
        // the mailroom's cards in the uberbot's conversation (its own Mark all read), when something was said there since the last time
        let home = self.bots.world_read().await.triage_thread();
        if !home.is_empty() {
            let key = crate::present::mailpush::ack_all_key(&home);
            let read_to = self.hub.setting(&key).await.and_then(|v| v.parse().ok()).unwrap_or(0u64);
            let said = self.hub.model().await.threads.get(&home).map_or(0, |t| t.activity);
            if said > read_to { evs.push(set(&key, &now.max(said).to_string())) }
        }
        // what the clients were last told: an ask answered with no alert of its own moves the count and tells nobody
        let told = crate::statehost::with_state_of(&self.hub, |st| st.push_badge).unwrap_or(0);
        let result = json!({"badge":0,"before":before,"notifications":notifications,"threads":marks.len()});
        if evs.is_empty() && told == 0 { let _ = done.send(Ok(result)); return }
        evs.push(json!({"$":"PushCleared","keys":keys,"badge":0,"all":true,"at":now}));
        if let Err(e) = self.hub.commit_many(&evs).await { let _ = done.send(Err(e)); return }
        self.book = book;
        let _ = done.send(Ok(result));
        if before > 0 || told > 0 || !keys.is_empty() { self.tell_cleared(&apns::Frame::clear(&keys, 0).all()).await }
    }
    /// A silent clear to every phone that hears one.
    async fn tell_cleared(&self, frame: &apns::Frame) {
        let devices = { let w = self.bots.world_read().await; w.devices.values().cloned().collect::<Vec<_>>() };
        let _ = self.send(devices.iter().filter(|d| android::registered(d)), frame).await;
        if std::env::var_os("BACKPLANE_PUSH_SINK").is_none() && apns::credentials(&self.hub).await.is_none() {
            if let Some((url, token)) = enterprise::credentials(&self.hub).await { let _ = enterprise::send(&self.hub, &url, &token, frame, false).await; return }
        }
        let _ = self.send(devices.iter().filter(|d| d.kind == "alert" && d.platform == "ios"), frame).await;
    }
    /// Tell the phones which widgets changed, at most once a minute: an agent may push data far more often than a phone will redraw.
    async fn tell_widgets(&mut self) {
        let ids = self.widgets.take(now_s());
        if ids.is_empty() { return }
        let frame = apns::Frame::widgets(&ids);
        if std::env::var_os("BACKPLANE_PUSH_SINK").is_none() && apns::credentials(&self.hub).await.is_none() {
            if let Some((url, token)) = enterprise::credentials(&self.hub).await { let _ = enterprise::send(&self.hub, &url, &token, &frame, false).await; return }
        }
        let devices: Vec<Device> = { let w = self.bots.world_read().await; w.devices.values().filter(|d| d.kind == "alert" && d.platform == "ios").cloned().collect() };
        let _ = self.send(devices.iter(), &frame).await;
    }
    fn asks(&self) -> u64 { unread_asks(&self.hub, &self.book) }
    /// How many phones it reached, how many failed, and why the last failure occurred (never swallows Dead/BadDeviceToken).
    async fn send(&self, devices: impl Iterator<Item = &Device>, frame: &apns::Frame) -> (u64, u64, Option<String>) {
        let now = now_s();
        let (mut n, mut failed, mut miss) = (0, 0, None);
        for d in devices {
            let h = page::handle(&d.token);
            match self.carrier.clone().send(self.hub.clone(), d.clone(), frame.clone()).await {
                Sent::Ok => {
                    n += 1;
                    self.diag.lock().unwrap().devices.insert(h, DeviceDiag { last_status: "ok".into(), last_error: String::new(), last_error_hint: String::new(), last_raw_code: String::new(), last_at: now });
                }
                Sent::Dead(why) => {
                    failed += 1;
                    let (summary, hint) = apns::diagnose(&why);
                    eprintln!("push: device {h} retired: APNs refused its token for good ({why})");
                    self.diag.lock().unwrap().devices.insert(h, DeviceDiag { last_status: "dead".into(), last_error: summary, last_error_hint: hint, last_raw_code: why.clone(), last_at: now });
                    miss = Some(why);
                    let _ = self.hub.commit(&crate::net::devices::dropped(&json!({"token":d.token}), now)).await;
                }
                Sent::Later(why) => {
                    failed += 1;
                    let (summary, hint) = apns::diagnose(&why);
                    eprintln!("push: not delivered: {why}");
                    self.diag.lock().unwrap().devices.insert(h, DeviceDiag { last_status: "error".into(), last_error: summary, last_error_hint: hint, last_raw_code: why.clone(), last_at: now });
                    miss = Some(why);
                }
            }
        }
        (n, failed, miss)
    }
    /// The book as it is now, unless the log's last one says the same (a press on Notifications mostly changes nothing in it, and a write waits for the
    /// disk). Compared with what is stored, not with what was last handed over: one that failed is written at the next call.
    async fn save(&self) { if let Ok(v) = serde_json::to_string(&self.book) { if self.hub.setting(BOOK).await.as_ref() == Some(&v) { return } let _ = self.hub.commit(&json!({"$":"SettingSet","key":BOOK,"value":v,"at":now_s()})).await; } }
}
