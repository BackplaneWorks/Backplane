//! The optional GitHub star suggestion: one offer per hub home, after the fifth new human prompt, or after a few days of use
//! (`DAYS_S` since the first prompt, at a later prompt with at least two counted).
//! The ledger is the setting `star.nudge.v1`: at most five accepted message ids (bounded, however long the log), then `sent`;
//! `later` snoozes it for `SNOOZE_S` (status `snoozed`, `snoozeUntil`), after which it is out again under the same token;
//! opened/dismissed (the card's "Star on GitHub" / "Don't ask again") are terminal and only the offered token can decide. Pure: each function reads the setting's text
//! and returns the SettingSet events to commit (empty when nothing may be written).
use super::json::*;
use serde_json::{json, Value};

pub const KEY: &str = "star.nudge.v1";
pub const URL: &str = "https://github.com/BackplaneWorks/Backplane";
pub const BODY: &str = "Like Backplane? Give us a star on GitHub!";
/// the banner's link (it opens URL and decides `open`); its close decides `dismiss`
pub const LABEL: &str = "Star on GitHub";
/// the repository as the card names it, and the line on why a star helps
pub const REPO: &str = "BackplaneWorks/Backplane";
pub const WHY: &str = "Stars help other hardware designers find Backplane, and tell us what to keep building.";
/// "Later" puts it off for about a week
pub const SNOOZE_S: u64 = 7 * 86_400;
/// a few days of use: offered at a prompt this long after the first, with at least two prompts counted
pub const DAYS_S: u64 = 3 * 86_400;

/// Star.offer: what every client shows while the offer is out and undecided (`{token, text, url, label}`), else null. Clients show
/// exactly this: at the offer, on (re)connect (`star.offer`), and they hide it when a `{"t":"star","offer":null}` frame says it was decided.
/// A snoozed offer is out again from its `snoozeUntil`.
pub fn offer(raw: &str, now: u64) -> Value {
    let o = parse_or_null(raw); let token = gstr(&o, "token", "");
    if !out(&o, now) || token.is_empty() || ids(&o).is_empty() || ids(&o).len() > 5 { return Value::Null }
    json!({"token": token, "text": BODY, "url": URL, "label": LABEL, "repo": REPO, "why": WHY})
}
/// sent, or snoozed and past its snooze
fn out(o: &Value, now: u64) -> bool {
    match gstr(o, "status", "") { "sent" => true, "snoozed" => now >= o.get("snoozeUntil").and_then(Value::as_u64).unwrap_or(u64::MAX), _ => false }
}
/// whether a snoozed offer has come out again by now (the next prompt pushes it to the person's connection)
pub fn woke(raw: &str, now: u64) -> bool { let o = parse_or_null(raw); gstr(&o, "status", "") == "snoozed" && out(&o, now) }
/// Star.replay (Settings, Setup, Developer): the offer made again now, whatever was decided, under a fresh token so it is decided again like the first.
/// The ids are marked `dev-` (no person's prompt), so the ledger stays bounded and well formed.
pub fn replay(now: u64) -> Vec<Value> {
    let ids: Vec<String> = (1..=5).map(|i| format!("dev-{now}-{i}")).collect();
    let v = json!({"status": "sent", "ids": ids, "token": ids[4], "eligibleAt": now, "sentAt": now, "dev": true});
    vec![set(show(&v), now)]
}
/// Settings, Setup, Developer: where the suggestion stands, in a few words
pub fn standing(raw: &str) -> String {
    let o = parse_or_null(raw);
    match gstr(&o, "status", "") {
        "" if raw.is_empty() => "Not offered yet: 0 of 5 prompts".into(),
        "counting" => format!("Not offered yet: {} of 5 prompts", ids(&o).len()),
        "sent" => "Offered, not decided".into(),
        "snoozed" => "Snoozed (Later)".into(),
        "opened" => "Opened".into(),
        "dismissed" => "Dismissed".into(),
        _ => "Unreadable".into(),
    }
}
/// The frame that carries `offer` to clients (targeted at the fifth prompt; to every client when it is decided)
pub fn frame(offer: Value) -> Value { json!({"t": "star", "offer": offer}) }

fn ids(o: &Value) -> Vec<&str> { elems(gobj(o, "ids")).iter().filter_map(|x| x.as_str()).collect() }
fn valid_counting(o: &Value) -> bool {
    let ids = ids(o); let n = ids.len();
    gstr(o, "status", "") == "counting" && n > 0 && n < 5 && o.get("firstAt").map_or(true, |f| f.is_u64())
        && ids.iter().enumerate().all(|(i, x)| !x.is_empty() && !ids[i + 1..].contains(x))
        && n == elems(gobj(o, "ids")).len() && gstr(o, "token", "") == *ids.last().unwrap_or(&"")
}
/// Star.counting: an absent key is a pre-feature install; damaged state fails closed
fn counting(raw: &str) -> bool { raw.is_empty() || valid_counting(&parse_or_null(raw)) }
fn set(value: String, now: u64) -> Value { json!({"$": "SettingSet", "key": KEY, "value": value, "at": now}) }

/// Star.accept: an accepted message id (never an RPC id or a text hash), at most five remembered
pub fn accept(raw: &str, id: &str, now: u64) -> Vec<Value> {
    let o = parse_or_null(raw); let have = ids(&o);
    if !(counting(raw) && !id.is_empty() && have.len() < 5 && !have.contains(&id)) { return vec![] }
    // the first prompt's time (a ledger from before it was kept starts its days at this prompt)
    let first = if have.is_empty() { now } else { o.get("firstAt").and_then(Value::as_u64).unwrap_or(now) };
    let mut all: Vec<&str> = have; all.push(id); all.truncate(5);
    let sent = all.len() >= 5 || (all.len() >= 2 && now >= first.saturating_add(DAYS_S)); let t = if sent { now } else { 0 };
    let v = json!({"status": if sent { "sent" } else { "counting" }, "ids": all, "token": id, "eligibleAt": t, "sentAt": t, "firstAt": first});
    vec![set(show(&v), now)]
}
/// Star.decide: open and dismiss are terminal, later snoozes it for SNOOZE_S; only the offered token decides, and only while it is out
pub fn decide(raw: &str, token: &str, action: &str, now: u64) -> Vec<Value> {
    let o = parse_or_null(raw);
    if !(out(&o, now) && gstr(&o, "token", "") == token && !token.is_empty() && matches!(action, "dismiss" | "open" | "later")) { return vec![] }
    let status = match action { "open" => "opened", "later" => "snoozed", _ => "dismissed" };
    let mut v = json!({"status": status, "ids": gobj(&o, "ids"), "token": token,
                   "eligibleAt": gobj(&o, "eligibleAt"), "sentAt": gobj(&o, "sentAt"), "decidedAt": now});
    if action == "later" { v["snoozeUntil"] = json!(now + SNOOZE_S); }
    vec![set(show(&v), now)]
}

