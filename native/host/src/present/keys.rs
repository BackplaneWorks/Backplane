//! The keys of `shown.thread` that follow the thread's own state: `state`, `tools`, `menu`,
//! `working` and `phase`, computed from `state::State` for a thread with no asks, task links, queue, background rows or
//! launch (`plain_signal` is `signal::own` for exactly that case). `None`: a case this does not compute (a failed or stopped turn, a stalled thread,
//! a forked thread whose fork record a lean State may have dropped): the caller refuses it, retryably.
use crate::signal;
use crate::state::{Override, State, Turn};
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};

/// Mob.state
pub fn state_word(t: Turn) -> &'static str { match t { Turn::Running => "run", Turn::Failed => "fail", Turn::Interrupted => "stop", _ => "idle" } }

fn tool(icon: &str, label: &str, tip: &str, action: &str, value: &str, on: bool, danger: bool) -> Value {
    json!({"icon": icon, "label": label, "tip": tip, "action": action, "value": value, "on": on, "danger": danger})
}

/// Tools.settled: settled by hand, or by itself (an answer the person has seen)
pub fn settled(st: &State, id: &str) -> bool {
    let Some(t) = st.threads.get(id) else { return false };
    match t.override_ { Override::ForcedSettled => true, Override::None => t.settled_at > t.unsettled_at, Override::ForcedActive => false }
}

/// Mob.head.loc: the turn's own button, pin, settle, archive, fork, and "back" for a forked thread (English)
pub fn tools(turn: Turn, pinned: bool, settled: bool, archived: bool, forked: bool) -> Vec<Value> {
    let mut v = Vec::new();
    match turn {
        Turn::Running => v.push(tool("stop", "Stop", "Stop the running turn · Ctrl+.", "interrupt", "", false, true)),
        Turn::Failed => v.push(tool("repeat", "Retry", "The turn failed: send your last message again", "retry", "", false, false)),
        _ => {}
    }
    v.push(if pinned { tool("pin", "Pinned", "Unpin: it leaves the sidebar when it is done", "unpin", "", true, false) } else { tool("pin", "Pin", "Keep it under its project in the sidebar. It never settles by itself", "pin", "", false, false) });
    v.push(if settled { tool("circle-check", "Settled", "Bring it back to the active threads", "unsettle", "", true, false) } else { tool("circle-check", "Settle", "Done for now: it leaves the active threads", "settle", "", false, false) });
    let _ = archived; // Archive is Settle now (state/mod.rs): no tool of its own
    v.push(tool("git-fork", "Fork thread", "A new thread that goes on from here", "fork", "", false, false));
    if forked { v.push(tool("undo", "Back to the original", "Go back to the thread this one forked from", "back", "", false, false)) }
    v
}

fn item(icon: &str, label: &str, action: &str, value: &str, on: bool, danger: bool, options: Value) -> Value {
    json!({"icon": icon, "label": label, "action": action, "value": value, "on": on, "danger": danger, "options": options})
}
/// Mob.menu.loc without the project card's "mini" items: diff, terminal, find, snooze (or wake), delete
pub fn menu(id: &str, snoozed: bool) -> Vec<Value> {
    vec![
        item("diff", "Diff", "diff", "", false, false, json!([])),
        item("terminal", "Terminal", "term-toggle", "", false, false, json!([])),
        item("search", "Find file", "find-open", "files", false, false, json!([])),
        if snoozed { item("clock", "Snoozed", "snooze", "off", true, false, json!([])) }
        else { item("clock", "Snooze", "snooze", "", false, false, json!([{"label": "1 hour", "value": "1h"}, {"label": "Tomorrow", "value": "tomorrow"}, {"label": "1 week", "value": "1w"}])) },
        item("trash", "Delete", "row-delete", id, false, true, json!([])),
    ]
}

/// The thread's signal, computed in O(reachable descendants) via `signal::of_thread` (`PebbleIndex`).
fn plain_signal(st: &State, id: &str) -> Option<u8> {
    let t = st.threads.get(id)?;
    if t.deleted { return None }
    signal::of_thread(st, id)
}

/// the sentence of Signal.label for a name (English); failed/stopped are not computed here
fn label(name: &str) -> Option<&'static str> {
    Some(match name {
        "active" => "Working: agent or owned work active", "inactive" => "Inactive: no confirmed active work", "finished" => "Finished: ready for you to look at",
        "settled" => "Settled", "waiting" => "Waiting: on subagents or work it started", "blocked" => "Blocked: needs interaction", _ => return None })
}


/// PM.Permissions.json: the permission mode chips (English); `rt` is the mode's name, absent for full access
pub fn permissions(rt: &str) -> Value {
    let modes = [("approval-required", "Approval required"), ("auto-accept-edits", "Auto-accept edits"), ("auto", "Auto"), ("full-access", "Full access")];
    let cur = if modes.iter().any(|(v, _)| *v == rt) { rt } else { "full-access" };
    let name = modes.iter().find(|(v, _)| *v == cur).map(|(_, n)| *n).unwrap_or("Full access");
    json!({"label": "Permissions", "current": format!("Permissions: {name}"),
        "choices": modes.iter().map(|(v, n)| json!({"label": n, "value": v, "on": *v == cur})).collect::<Vec<_>>()})
}

fn effort_label(e: &str) -> String { if e.is_empty() { "auto".into() } else { e.to_string() } }
/// Whether `e` is a well-formed effort level identifier from a provider CLI (ASCII lowercase/alphanumeric/`_`/`-`, never "default").
pub fn is_valid_effort(e: &str) -> bool {
    !e.is_empty() && e.len() <= 32 && e.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') && e != "default"
}
/// Fallback effort levels per provider when a CLI has not reported per-model efforts (`about.<provider>.efforts`).
pub fn levels(provider: &str) -> &'static [&'static str] {
    match provider { "claude" => &["low", "medium", "high", "xhigh", "max"], "codex" => &["low", "medium", "high", "xhigh", "max", "ultra", "persistent"], "grok" => &["low", "medium", "high"],
        "muse" => &["minimal", "low", "medium", "high", "xhigh", "max"], "pi" => &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
        "omp" => &["off", "auto", "minimal", "low", "medium", "high", "xhigh", "max"],
        "antigravity" => &["minimal", "low", "medium", "high", "xhigh", "max"], _ => &[] } // antigravity: each model shows only the variants agy has (about.efforts)
}
fn tokens(n: u64) -> String { if n >= 1_000_000 { format!("{}M", n / 1_000_000) } else if n >= 1000 { format!("{}k", n / 1000) } else { n.to_string() } }
/// Use.tail / Usage.text: the model chip's context tail from the thread's `usage.<id>` reading ("used/window")
fn usage_tail(provider: &str, reading: &str) -> String {
    let mut p = reading.split('/').map(|x| x.parse::<u64>().unwrap_or(0));
    let (used, window) = (p.next().unwrap_or(0), p.next().unwrap_or(0));
    if used > 0 { if window == 0 { format!(" · ctx {}", tokens(used)) } else { format!(" · ctx {}% of {}", used * 100 / window, tokens(window)) } }
    else if provider == "claude" { String::new() } else { " · ctx n/a".into() }
}
/// Upstream provider a multi-provider CLI window (such as Oh My Pi's `omp usage --json`) belongs to, when scoped to one.
/// Reads the explicit `"provider"` field or falls back to the `<provider>/<id>` prefix in `"scope"` for stored readings.
pub fn window_sub_provider(w: &Value) -> Option<&str> {
    w["provider"]
        .as_str()
        .or_else(|| w["scope"].as_str().and_then(|sc| sc.split_once('/')).map(|(p, _)| p))
        .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("omp"))
}
/// A window that names the models or upstream provider it binds (`provider` / `<provider>/<id>` scope, `model`: one word, `models`: several,
/// each matched inside the lower-cased model id `model`): whether `model` is one of them.
/// None: the window names none (the provider's rules decide). Failover and quota read windows the same way (settings/fallback.rs `applies`, agents/quota.rs).
pub fn binds(w: &Value, model: &str) -> Option<bool> {
    let sub = window_sub_provider(w);
    if let Some(provider) = sub {
        if !model.split_once('/').is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case(provider)) {
            return Some(false);
        }
    }
    let matches = |m: &str| !m.is_empty() && model.contains(&m.to_lowercase());
    if let Some(ms) = w["models"].as_array().filter(|m| !m.is_empty()) {
        return Some(ms.iter().filter_map(Value::as_str).any(matches));
    }
    w["model"].as_str().filter(|m| !m.is_empty()).map(matches).or(sub.map(|_| true))
}
/// The percentage and reset must travel together, including when two pools round to the same percentage.
#[derive(Clone, Copy)]
struct Allowance {
    left: u64,
    resets_at: Option<u64>,
    shared: bool,
}

fn applies_to(w: &Value, provider: &str, model: &str) -> bool {
    binds(w, model).unwrap_or_else(|| provider != "claude" || match w["scope"].as_str().unwrap_or("") {
        "shared" | "five_hour" | "seven_day" => true,
        "opus" | "seven_day_opus" => model.contains("opus"),
        "sonnet" | "seven_day_sonnet" => model.contains("sonnet"),
        _ => false,
    })
}

/// A default login's stream reports permille, saved accounts and CLI usage report percent.
fn used_permille(w: &Value) -> Option<f64> {
    w["used_permille"].as_f64().or_else(|| w["used_percent"].as_f64().map(|p| p * 10.0))
        .filter(|u| (0.0..=1000.0).contains(u))
}

fn reset_at(w: &Value) -> Option<u64> {
    w["resets_at"].as_f64().map(|r| r as u64).filter(|r| *r > 0)
}

fn limiting_allowance(snapshot: &Value, provider: &str, model: &str, now_s: u64, assume_provider_ok: bool) -> Option<Allowance> {
    if !assume_provider_ok && snapshot["provider"].as_str().is_some_and(|p| p != provider) { return None }
    let model = model.to_lowercase();
    let mut binding: Option<(f64, Option<u64>)> = None;
    let mut shared = true;
    for w in snapshot["windows"].as_array()? {
        if !applies_to(w, provider, &model) { continue }
        let reset = reset_at(w);
        if reset.is_some_and(|r| r <= now_s) { continue }
        let used = used_permille(w)?;
        // Preserve provider order on an exact tie. Never borrow another pool's reset.
        if binding.is_none_or(|(most_used, _)| used > most_used) {
            binding = Some((used, reset));
        }
        shared &= w["shared"].as_bool().unwrap_or(true);
    }
    let (used, resets_at) = binding?;
    Some(Allowance { left: ((1000.0 - used) / 10.0).floor() as u64, resets_at, shared })
}

fn allowance_label(limit: Option<Allowance>) -> String {
    limit.map(|a| format!("{}% left{}", a.left, if a.shared { " · shared" } else { "" })).unwrap_or_default()
}

#[cfg(test)]
fn allowance_text(snapshot: &Value, provider: &str, model: &str, now_s: u64) -> String {
    allowance_label(limiting_allowance(snapshot, provider, model, now_s, false))
}
pub(crate) fn accounts_inventory_cached_with_id(raw: &str) -> (u64, Option<Arc<Value>>) {
    if raw.is_empty() { return (0, None) }
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    static LAST: Mutex<Option<(String, u64, Arc<Value>)>> = Mutex::new(None);
    {
        let g = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, id, v)) = g.as_ref() {
            if k == raw { return (*id, Some(Arc::clone(v))); }
        }
    }
    let Ok(parsed) = serde_json::from_str::<Value>(raw) else { return (0, None) };
    let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let arc = Arc::new(parsed);
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((raw.to_string(), id, Arc::clone(&arc)));
    (id, Some(arc))
}
pub(crate) fn accounts_inventory_cached(raw: &str) -> Option<Arc<Value>> {
    accounts_inventory_cached_with_id(raw).1
}

thread_local! {
    static ALLOWANCE_JSON_CACHE: std::cell::RefCell<Vec<(String, Arc<Value>)>> = const { std::cell::RefCell::new(Vec::new()) };
    static PICKER_CACHE: std::cell::RefCell<Vec<PickerCacheEntry>> = const { std::cell::RefCell::new(Vec::new()) };
}

struct PickerCacheEntry {
    agents_id: u64,
    inv_id: u64,
    provider: String,
    catalog_bound: String,
    model: String,
    effort: String,
    usage: String,
    speed_want: String,
    ent_pol_raw: String,
    favorites_raw: String,
    value: Value,
}

/// Thread-local bounded cache (8 entries) for parsed `allowance.<provider>` JSON settings.
fn allowance_json_cached(raw: &str) -> Option<Arc<Value>> {
    if raw.is_empty() {
        return None;
    }
    const CAP: usize = 8;
    ALLOWANCE_JSON_CACHE.with(|cell| {
        let mut g = cell.borrow_mut();
        if let Some(pos) = g.iter().position(|(k, _)| k == raw) {
            let last = g.len() - 1;
            if pos != last {
                let entry = g.remove(pos);
                g.push(entry);
            }
            return Some(Arc::clone(&g.last().unwrap().1));
        }
        let parsed = serde_json::from_str::<Value>(raw).ok()?;
        let arc = Arc::new(parsed);
        if g.len() >= CAP {
            g.remove(0);
        }
        g.push((raw.to_string(), Arc::clone(&arc)));
        Some(arc)
    })
}

/// Thread-local bounded cache (16 entries) for the assembled `picker` JSON (`picker_with` -> `with_speed` -> `apply_to_picker` -> `with_favorites`),
/// keyed on every input that affects its output so repeated `present.keys` calls skip rebuilding the model/effort/provider/speed lists.
#[allow(clippy::too_many_arguments)]
fn picker_cached(
    st: &State,
    agents_id: u64,
    catalog_inv_id: u64,
    provider: &str,
    catalog_bound: &str,
    model: &str,
    effort_s: &str,
    usage_s: &str,
    speed_want: &str,
    mine_ref: Option<&Value>,
) -> Value {
    const CAP: usize = 16;
    let ent_pol_raw = st.settings.get("enterprise.policy").map(String::as_str).unwrap_or("");
    let favorites_raw = st.settings.get(crate::settings::models::FAVORITES_KEY).map(String::as_str).unwrap_or("");
    if let Some(hit) = PICKER_CACHE.with(|cell| {
        let mut g = cell.borrow_mut();
        if let Some(pos) = g.iter().position(|e| {
            e.agents_id == agents_id
                && e.inv_id == catalog_inv_id
                && e.provider == provider
                && e.catalog_bound == catalog_bound
                && e.model == model
                && e.effort == effort_s
                && e.usage == usage_s
                && e.speed_want == speed_want
                && e.ent_pol_raw == ent_pol_raw
                && e.favorites_raw == favorites_raw
        }) {
            let last = g.len() - 1;
            if pos != last {
                let entry = g.remove(pos);
                g.push(entry);
            }
            return Some(g.last().unwrap().value.clone());
        }
        None
    }) {
        return hit;
    }
    let p = with_speed(picker_with(provider, model, effort_s, usage_s, mine_ref), mine_ref, provider, model, speed_want);
    let ent_pol = crate::enterprise::policy::from_state_cached(st);
    let p = crate::enterprise::policy::apply_to_picker(p, &ent_pol, provider);
    let val = with_favorites(p, favorites_raw);
    PICKER_CACHE.with(|cell| {
        let mut g = cell.borrow_mut();
        if g.len() >= CAP {
            g.remove(0);
        }
        g.push(PickerCacheEntry {
            agents_id,
            inv_id: catalog_inv_id,
            provider: provider.to_string(),
            catalog_bound: catalog_bound.to_string(),
            model: model.to_string(),
            effort: effort_s.to_string(),
            usage: usage_s.to_string(),
            speed_want: speed_want.to_string(),
            ent_pol_raw: ent_pol_raw.to_string(),
            favorites_raw: favorites_raw.to_string(),
            value: val.clone(),
        });
    });
    val
}

#[cfg(test)]
fn clear_thread_local_caches() {
    ALLOWANCE_JSON_CACHE.with(|cell| cell.borrow_mut().clear());
    PICKER_CACHE.with(|cell| cell.borrow_mut().clear());
}

#[derive(serde::Deserialize, Default)]
struct BoundAccountId<'a> {
    #[serde(default)]
    id: std::borrow::Cow<'a, str>,
}
/// Extract the `"id"` string from an `account.thread.*` / `account.default.*` JSON blob without allocating a `serde_json::Value` map.
#[inline]
fn parse_bound_id(raw: &str) -> std::borrow::Cow<'_, str> {
    if raw.is_empty() {
        return std::borrow::Cow::Borrowed("");
    }
    serde_json::from_str::<BoundAccountId<'_>>(raw).map_or(std::borrow::Cow::Borrowed(""), |b| b.id)
}

/// The allowance snapshot a thread reads: its bound named profile's, else the default login's `allowance.<provider>` setting.
fn allowance_of_with_inv(st: &State, id: &str, provider: &str, inv: Option<&Value>) -> Value {
    let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let bound = parse_bound_id(get(&format!("account.thread.{id}.{provider}")));
    if bound.is_empty() {
        return allowance_json_cached(get(&format!("allowance.{provider}")))
            .map(|a| (*a).clone())
            .unwrap_or(Value::Null);
    }
    let owned_inv;
    let inv_ref = match inv {
        Some(v) => Some(v),
        None => { owned_inv = accounts_inventory_cached(get("accounts.inventory")); owned_inv.as_deref() }
    };
    let p = inv_ref.and_then(|v| v["profiles"].as_array()).and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(bound.as_ref()))).unwrap_or(&Value::Null);
    profile_allowance(p, provider)
}
fn allowance_of(st: &State, id: &str, provider: &str) -> Value { allowance_of_with_inv(st, id, provider, None) }
/// A saved account's allowance as a thread reads it: tagged with its provider while keeping each window's scope (e.g. five_hour vs seven_day).
fn profile_allowance(p: &Value, provider: &str) -> Value {
    let mut a = p["allowance"].clone();
    if a.is_object() { a["provider"] = json!(provider); }
    a
}
/// The account a thread runs on, as the combined chip names it: (short name, email, saved). A saved account is its label (an email label: its name part); the CLI's
/// own login is its email's name part when its reading says the email, else "default".
fn account_of_with_inv(st: &State, id: &str, provider: &str, snapshot: &Value, inv: Option<&Value>) -> (String, String, bool) {
    let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let short = |s: &str| s.split('@').next().unwrap_or("").to_string();
    let bound = parse_bound_id(get(&format!("account.thread.{id}.{provider}")));
    if bound.is_empty() { let e = snapshot["email"].as_str().unwrap_or(""); return (if e.is_empty() { "default".into() } else { short(e) }, e.to_string(), false) }
    let owned_inv;
    let inv_ref = match inv {
        Some(v) => Some(v),
        None => { owned_inv = accounts_inventory_cached(get("accounts.inventory")); owned_inv.as_deref() }
    };
    let p = inv_ref.and_then(|v| v["profiles"].as_array()).and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(bound.as_ref()))).unwrap_or(&Value::Null);
    let (label, email) = (p["label"].as_str().unwrap_or(""), p["identity"]["email"].as_str().unwrap_or(""));
    let name = if label.is_empty() { short(email) } else if label.contains('@') { short(label) } else { label.to_string() };
    (if name.is_empty() { "account".into() } else { name }, email.to_string(), true)
}
/// Model.short: the chip's name of a model. Claude's ids read as their family and version ("claude-opus-5-5" → "Opus 5.5", "sonnet" → "Sonnet", a dated id loses its
/// date); another provider's id is as it is; none is "default".
pub fn model_short(model: &str) -> String {
    if model.is_empty() { return "default".into() }
    // a window tag ("[1m]") says the window after the name: "claude-fable-5-2[1m]" is "Fable 5.2 (1M)"
    if let Some(i) = model.find('[').filter(|i| *i > 0) { let n = model_short(&model[..i]); return if n == model[..i] { model.to_string() } else { format!("{n} ({})", model[i..].trim_matches(['[', ']']).to_uppercase()) } }
    let m = model.strip_prefix("claude-").unwrap_or(model);
    let fam = ["opus", "sonnet", "haiku", "fable"];
    let mut parts = m.split('-');
    let first = parts.next().unwrap_or("");
    let base = first.split('[').next().unwrap_or(first);
    if !fam.contains(&base) { return model.to_string() }
    let ver: Vec<&str> = parts.filter(|x| !x.is_empty() && x.len() < 8 && x.chars().all(|c| c.is_ascii_digit())).collect();
    let mut name = format!("{}{}", base[..1].to_uppercase(), &base[1..]);
    if !ver.is_empty() { name = format!("{name} {}", ver.join(".")) }
    format!("{name}{}", &first[base.len()..])
}
/// Limit.tone: the colour a remaining percentage reads in ("" plain, "warn" under a quarter, "bad" under a tenth).
pub fn tone(left: Option<u64>) -> &'static str { match left { Some(l) if l < 10 => "bad", Some(l) if l < 25 => "warn", _ => "" } }
/// The combined chip of the composer (model, effort, account, the binding limit) and what its menu's Usage part lists, from the thread's allowance snapshot
/// (`allowance_of`). `full`/`mid`/`short` are the chip's words at each width; `left` the least remaining percent of the windows that apply (None: no current
/// reading); `resets_at` its reset in Unix seconds, if known; `windows` every current window of the account with its reset (`zone` words it); `extra` the extra-usage line; `tip` all of it for the hover.
pub fn combo(snapshot: &Value, provider: &str, model: &str, effort: &str, speed: &str, account: (&str, &str, bool), zone: &super::tz::Rule, now_s: u64) -> Value {
    let allow = limiting_allowance(snapshot, provider, model, now_s, false);
    combo_inner(snapshot, provider, model, effort, speed, account, zone, now_s, allow, false)
}
#[allow(clippy::too_many_arguments)]
fn combo_inner(snapshot: &Value, provider: &str, model: &str, effort: &str, speed: &str, account: (&str, &str, bool), zone: &super::tz::Rule, now_s: u64, limit: Option<Allowance>, assume_provider_ok: bool) -> Value {
    let accounts = matches!(provider, "claude" | "codex");
    let left = limit.map(|a| a.left);
    let (m, e) = (model_short(model), if effort.is_empty() { "auto".to_string() } else { effort.to_string() });
    let mut full = vec![m.clone(), e.clone()]; let mut mid = vec![m.clone()]; let mut short = vec![m.clone()];
    // the speed dial past Normal, at every width (agents/speed.rs): "Opus 5.5 · high · Fast"
    if !speed.is_empty() { let l = crate::agents::speed::label(speed).to_string(); full.push(l.clone()); mid.push(l.clone()); short.push(l); }
    if accounts { full.push(account.0.to_string()); mid.push(account.0.to_string()); }
    if let Some(l) = left { full.push(format!("{l}% left")); mid.push(format!("{l}%")); short.push(format!("{l}%")); }
    let ml = model.to_lowercase();
    let windows: Vec<Value> = if !assume_provider_ok && snapshot["provider"].as_str().is_some_and(|p| p != provider) { vec![] } else { snapshot["windows"].as_array().into_iter().flatten().filter_map(|w| {
        let reset = reset_at(w);
        if reset.is_some_and(|r| r <= now_s) { return None }
        let used = used_permille(w)?;
        let scope = w["scope"].as_str().unwrap_or("");
        let mins = w["duration_minutes"].as_f64().or_else(|| w["window_minutes"].as_f64()).map(|m| m.round() as u64);
        // Claude's live CLI stream reading emits both 5-hour and 7-day windows with scope "shared", distinguished by duration.
        let label = w["label"].as_str().filter(|l| !l.is_empty()).map(str::to_string).unwrap_or_else(|| match scope {
            "five_hour" => "5-hour".into(),
            "shared" if mins == Some(300) => "5-hour".into(),
            "seven_day" | "shared" => "Weekly".into(),
            "seven_day_opus" | "opus" => "Opus weekly".into(),
            "seven_day_sonnet" | "sonnet" => "Sonnet weekly".into(),
            o => match mins {
                Some(300) => "5-hour".into(),
                Some(10080) => "Weekly".into(),
                Some(1440) => "Daily".into(),
                _ => w["name"].as_str().unwrap_or(o).to_string(),
            },
        });
        let applies = applies_to(w, provider, &ml);
        if window_sub_provider(w).is_some() && !applies { return None }
        let l = ((1000.0 - used) / 10.0).floor() as u64;
        Some(json!({"label":label,"left":l,"tone":tone(Some(l)),"applies":applies,"resets_at":reset,"resets":reset.map(|r| super::thread::clock(r, now_s, zone)).unwrap_or_default()}))
    }).collect() };
    let x = &snapshot["extra"];
    let extra = if x.is_object() { format!("Extra usage {}{}{}", x["used"].as_str().unwrap_or("$0"), x["limit"].as_str().map(|l| format!(" of {l}")).unwrap_or_default(),
        if x["enabled"] == true { String::new() } else { let r = x["reason"].as_str().unwrap_or("").replace('_', " "); if r.is_empty() { " · off".into() } else { format!(" · off ({r})") } }) } else { String::new() };
    // a provider without accounts says why it has no windows when it knows ("usage not reported by Pi"), and nothing when it has no reading at all
    let note = if !windows.is_empty() { String::new() } else if accounts { snapshot["reason"].as_str().filter(|r| !r.is_empty()).unwrap_or("No limit reading yet.").to_string() } else { snapshot["reason"].as_str().unwrap_or("").to_string() };
    let mut tip = vec![];
    if accounts { let who = if account.1.is_empty() { account.0.to_string() } else { account.1.to_string() }; tip.push(if account.2 { format!("{who} (saved account)") } else { format!("{who} (the CLI's own login)") }) }
    for w in &windows { tip.push(format!("{}  {}% left{}", w["label"].as_str().unwrap_or(""), w["left"], w["resets"].as_str().filter(|r| !r.is_empty()).map(|r| format!(" · resets {r}")).unwrap_or_default())) }
    if !extra.is_empty() { tip.push(extra.clone()) }
    if !note.is_empty() { tip.push(note.clone()) }
    json!({"model":m,"effort":e,"speed":speed,"account":if accounts { account.0 } else { "" },"email":account.1,"saved":account.2,"left":left,"resets_at":limit.and_then(|a| a.resets_at),"tone":tone(left),
        "full":full.join(" · "),"mid":mid.join(" · "),"short":short.join(" · "),"windows":windows,"extra":extra,"note":note,"tip":tip.join("\n")})
}
/// Batch cache for `combo_of` across many threads of the same `State`: parses `accounts.inventory`, `allowance.<provider>`, `person_zone`, and `speed::info_now()` once per batch.
pub struct ComboCache {
    pub info: Value,
    zone: super::tz::Rule,
    now_s: u64,
    profiles: std::collections::HashMap<String, Value>,
    default_allowances: std::collections::HashMap<String, Value>,
}

impl ComboCache {
    /// Builds a cache for one `State` snapshot at `now_s`.
    pub fn new(st: &State, now_s: u64) -> Self {
        let info = crate::agents::speed::info_now();
        let zone = super::thread::person_zone(st).unwrap_or_else(super::tz::Rule::utc);
        let mut profiles = std::collections::HashMap::new();
        if let Some(raw) = st.settings.get("accounts.inventory") {
            if let Ok(v) = serde_json::from_str::<Value>(raw) {
                if let Some(arr) = v["profiles"].as_array() {
                    for p in arr {
                        if let Some(id) = p["id"].as_str() {
                            profiles.entry(id.to_string()).or_insert_with(|| p.clone());
                        }
                    }
                }
            }
        }
        Self { info, zone, now_s, profiles, default_allowances: std::collections::HashMap::new() }
    }

    /// Computes the combined chip JSON for `id`, identical to `combo_of(st, id, now_s)`.
    pub fn combo_for(&mut self, st: &State, id: &str) -> Value {
        let Some(t) = st.threads.get(id) else { return Value::Null };
        let model = crate::settings::models::sanitize_model(&t.provider, &t.model, self.info.is_object().then_some(&self.info));
        let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
        let bound = serde_json::from_str::<Value>(get(&format!("account.thread.{id}.{}", t.provider)))
            .ok().and_then(|b| b["id"].as_str().map(str::to_string)).unwrap_or_default();
        let snap = if bound.is_empty() {
            if let Some(v) = self.default_allowances.get(&t.provider) {
                v.clone()
            } else {
                let v: Value = serde_json::from_str(get(&format!("allowance.{}", t.provider))).unwrap_or(Value::Null);
                self.default_allowances.insert(t.provider.clone(), v.clone());
                v
            }
        } else {
            let p = self.profiles.get(&bound).unwrap_or(&Value::Null);
            profile_allowance(p, &t.provider)
        };
        let short = |s: &str| s.split('@').next().unwrap_or("").to_string();
        let acct: (String, String, bool) = if bound.is_empty() {
            let e = snap["email"].as_str().unwrap_or("");
            (if e.is_empty() { "default".into() } else { short(e) }, e.to_string(), false)
        } else {
            let p = self.profiles.get(&bound).unwrap_or(&Value::Null);
            let (label, email) = (p["label"].as_str().unwrap_or(""), p["identity"]["email"].as_str().unwrap_or(""));
            let name = if label.is_empty() { short(email) } else if label.contains('@') { short(label) } else { label.to_string() };
            (if name.is_empty() { "account".into() } else { name }, email.to_string(), true)
        };
        let effort = get(&format!("effort.{id}"));
        let want = get(&format!("speed.{id}"));
        let speed = if want.is_empty() { "" } else { crate::agents::speed::effective(&self.info, &t.provider, &model, want) };
        combo(&snap, &t.provider, &model, effort, speed, (&acct.0, &acct.1, acct.2), &self.zone, self.now_s)
    }
}

/// The combined chip of a thread (`combo`), from the state.
pub fn combo_of(st: &State, id: &str, now_s: u64) -> Value {
    let info = crate::agents::speed::info_now_arc();
    let inv = accounts_inventory_cached(st.settings.get("accounts.inventory").map(String::as_str).unwrap_or(""));
    combo_of_with_info(st, id, now_s, info.is_object().then_some(info.as_ref()), None, inv.as_deref(), None)
}

/// Fast zero-JSON-allocation extraction of `(quota_left, quota_window, quota_reset)` for `usage_and_chip`,
/// matching `combo_of(st, id, now_s)`'s binding window selection without cloning `models::info`, `allowance`,
/// `accounts.inventory`, or constructing the full `combo` JSON object.
#[cfg(test)]
fn binding_quota_window(
    st: &State,
    id: &str,
    provider: &str,
    raw_model: &str,
    now_s: u64,
    kbuf: &mut String,
) -> (Option<u64>, String, String) {
    let (l, w, r, _) = binding_quota_window_with_inv(st, id, provider, raw_model, now_s, kbuf, None);
    (l, w, r)
}
fn binding_quota_window_with_inv(
    st: &State,
    id: &str,
    provider: &str,
    raw_model: &str,
    now_s: u64,
    kbuf: &mut String,
    pre_inv: Option<&Value>,
) -> (Option<u64>, String, String, u64) {
    kbuf.clear();
    kbuf.push_str("account.thread.");
    kbuf.push_str(id);
    kbuf.push('.');
    kbuf.push_str(provider);
    let bound = parse_bound_id(st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or(""));
    let owned_default_allow: Option<Arc<Value>>;
    let owned_inv: Option<Arc<Value>>;
    let (snap, assume_provider_ok): (&Value, bool) = if bound.is_empty() {
        kbuf.clear();
        kbuf.push_str("allowance.");
        kbuf.push_str(provider);
        owned_default_allow = allowance_json_cached(st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or(""));
        (owned_default_allow.as_deref().unwrap_or(&Value::Null), false)
    } else {
        let inv_ref = match pre_inv {
            Some(v) => Some(v),
            None => {
                owned_inv = accounts_inventory_cached(st.settings.get("accounts.inventory").map(String::as_str).unwrap_or(""));
                owned_inv.as_deref()
            }
        };
        let pr = inv_ref
            .and_then(|v| v["profiles"].as_array())
            .and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(bound.as_ref())));
        match pr {
            Some(p) => {
                let a = &p["allowance"];
                (a, a.is_object())
            }
            None => (&Value::Null, false),
        }
    };
    if !assume_provider_ok && snap["provider"].as_str().is_some_and(|p| p != provider) {
        return (None, String::new(), String::new(), u64::MAX);
    }
    let Some(windows) = snap["windows"].as_array() else {
        return (None, String::new(), String::new(), u64::MAX);
    };
    if windows.is_empty() {
        return (None, String::new(), String::new(), u64::MAX);
    }
    let info = crate::agents::speed::info_now_arc();
    let info_ref = info.is_object().then_some(info.as_ref());
    let model = crate::settings::models::sanitize_model(provider, raw_model, info_ref);
    let ml = model.to_lowercase();
    let mut best: Option<(u64, &Value, Option<u64>)> = None;
    let mut next_reset: u64 = u64::MAX;
    for w in windows {
        let reset = reset_at(w);
        if reset.is_some_and(|r| r <= now_s) {
            continue;
        }
        let Some(used) = used_permille(w) else {
            continue;
        };
        if !applies_to(w, provider, &ml) {
            continue;
        }
        if let Some(r) = reset {
            next_reset = next_reset.min(r);
        }
        let left = ((1000.0 - used) / 10.0).floor() as u64;
        if best.is_none_or(|(best_left, _, _)| left < best_left) {
            best = Some((left, w, reset));
        }
    }
    let Some((left, w, reset)) = best else {
        return (None, String::new(), String::new(), next_reset);
    };
    let scope = w["scope"].as_str().unwrap_or("");
    let mins = w["duration_minutes"]
        .as_f64()
        .or_else(|| w["window_minutes"].as_f64())
        .map(|m| m.round() as u64);
    let label = w["label"]
        .as_str()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| match scope {
            "five_hour" => "5-hour".into(),
            "shared" if mins == Some(300) => "5-hour".into(),
            "seven_day" | "shared" => "Weekly".into(),
            "seven_day_opus" | "opus" => "Opus weekly".into(),
            "seven_day_sonnet" | "sonnet" => "Sonnet weekly".into(),
            o => match mins {
                Some(300) => "5-hour".into(),
                Some(10080) => "Weekly".into(),
                Some(1440) => "Daily".into(),
                _ => w["name"].as_str().unwrap_or(o).to_string(),
            },
        });
    let resets = match reset {
        Some(r) => {
            let zone = super::thread::person_zone(st).unwrap_or_else(super::tz::Rule::utc);
            super::thread::clock(r, now_s, &zone)
        }
        None => String::new(),
    };
    (Some(left), label, resets, next_reset)
}
/// `combo_of` reusing an already-parsed models info, allowance snapshot, inventory, and timezone when available.
fn combo_of_with_info(st: &State, id: &str, now_s: u64, info: Option<&Value>, pre_snap: Option<&Value>, inv: Option<&Value>, pre_zone: Option<&super::tz::Rule>) -> Value {
    let Some(t) = st.threads.get(id) else { return Value::Null };
    let owned_info;
    let info_ref = match info {
        Some(v) => v.is_object().then_some(v),
        None => { owned_info = crate::agents::speed::info_now(); owned_info.is_object().then_some(&owned_info) }
    };
    let model = crate::settings::models::sanitize_model(&t.provider, &t.model, info_ref);
    let owned_snap;
    let snap = match pre_snap {
        Some(s) => s,
        None => { owned_snap = allowance_of_with_inv(st, id, &t.provider, inv); &owned_snap }
    };
    let acct = account_of_with_inv(st, id, &t.provider, snap, inv);
    let effort = st.settings.get(&format!("effort.{id}")).map(String::as_str).unwrap_or("");
    let want = st.settings.get(&format!("speed.{id}")).map(String::as_str).unwrap_or("");
    let speed = if want.is_empty() { "" } else { match info_ref { Some(i) => crate::agents::speed::effective(i, &t.provider, &model, want), None => "" } };
    let owned_zone;
    let zone = match pre_zone {
        Some(z) => z,
        None => { owned_zone = super::thread::person_zone(st).unwrap_or_else(super::tz::Rule::utc); &owned_zone }
    };
    combo(snap, &t.provider, &model, effort, speed, (&acct.0, &acct.1, acct.2), zone, now_s)
}
/// The phones' picker for a thread on an account provider: an Account section (the CLI's own login, then each saved account of the provider, with what it has
/// left; a press is `thread.pick {action: account, value: "<profile>\u{1f}<epoch>"}`, "" the CLI's own) and a Usage section (the thread's account's windows with
/// their resets, its extra usage; rows to read, not to press). Empty for other providers.
pub fn account_sections(st: &State, id: &str, now_s: u64) -> Vec<Value> {
    let Some(t) = st.threads.get(id) else { return vec![] };
    let provider = t.provider.as_str();
    // a provider without accounts (Antigravity, Grok...) has no account to pick: its own login's usage only (#1337)
    if !matches!(provider, "claude" | "codex") { return usage_section(&combo_of(st, id, now_s)).into_iter().collect() }
    let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let binding: Value = serde_json::from_str(get(&format!("account.thread.{id}.{provider}"))).unwrap_or_default();
    let bound = binding["id"].as_str().unwrap_or("");
    let left = |a: &Value| limiting_allowance(a, provider, &t.model, now_s, false).map(|a| format!(" · {}% left", a.left)).unwrap_or_default();
    let dflt: Value = serde_json::from_str(get(&format!("allowance.{provider}"))).unwrap_or(Value::Null);
    let mut choices = vec![json!({"label":format!("Default (CLI login){}", left(&dflt)),"value":"","on":bound.is_empty(),"ok":true,"why":""})];
    for p in serde_json::from_str::<Value>(get("accounts.inventory")).ok().and_then(|v| v["profiles"].as_array().cloned()).unwrap_or_default().into_iter().filter(|p| p["provider"] == provider) {
        let ok = p["state"] == "connected";
        let why = match p["state"].as_str().unwrap_or("") { "connected" => "", "expired" => "Sign-in expired. Sign in again in Settings, Accounts.", "unchecked" => "Not checked yet.", "connecting" => "Signing in.", _ => "Not signed in." };
        // a gateway account says so (it has no allowance to show)
        let what = if p["kind"] == "gateway" { " \u{b7} gateway".to_string() } else { left(&profile_allowance(&p, provider)) };
        choices.push(json!({"label":format!("{}{}", p["label"].as_str().unwrap_or(""), what),"value":format!("{}\u{1f}{}", p["id"].as_str().unwrap_or(""), p["epoch"].as_u64().unwrap_or(0)),
            "on":p["id"] == bound && p["epoch"] == binding["epoch"],"ok":ok,"why":why}));
    }
    let mut out = vec![json!({"title":"Account","action":"account","choices":choices})];
    out.extend(usage_section(&combo_of(st, id, now_s)));
    out
}
/// The picker's Usage section of a combo: a row a window with its reset, then the extra usage and the note; None when there is nothing to read.
fn usage_section(c: &Value) -> Option<Value> {
    let mut usage: Vec<Value> = c["windows"].as_array().into_iter().flatten().map(|w| json!({"label":format!("{}  {}% left", w["label"].as_str().unwrap_or(""), w["left"]),"value":"","on":false,"ok":false,
        "why":w["resets"].as_str().filter(|r| !r.is_empty()).map(|r| format!("resets {r}")).unwrap_or_default()})).collect();
    for k in ["extra", "note"] { if let Some(x) = c[k].as_str().filter(|x| !x.is_empty()) { usage.push(json!({"label":x,"value":"","on":false,"ok":false,"why":""})) } }
    (!usage.is_empty()).then(|| json!({"title":"Usage","action":"usage","choices":usage}))
}
/// The models info as the thread's own account has it: a Claude or Codex thread bound to a saved account (else the provider's default account) lists that account's catalog
/// (`accounts.inventory`, read again each hour), each row with the catalog's label and efforts, so a model the account has shows on the desktop and the phones alike even
/// before the CLI's own list (the picker's detection) names it. No account, or an empty catalog: the info as it is.
/// Cached `with_catalog(info, provider, cat)` keyed by `(models_id, inv_id, provider, bound_profile_id)`,
/// avoiding deep-cloning the full `models` JSON tree on every `present.keys` call for bound saved accounts.
fn info_with_catalog_cached(models_id: u64, inv_id: u64, info: &Value, provider: &str, bound: &str, profile: &Value) -> Option<Arc<Value>> {
    let cat = profile["catalog"].as_array()?;
    if !cat.iter().any(|c| c["id"].as_str().map_or(false, |i| !i.is_empty() && i != "default")) {
        return None;
    }
    const CAP: usize = 8;
    static CACHE: Mutex<Vec<((u64, u64, String, String), Arc<Value>)>> = Mutex::new(Vec::new());
    {
        let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = g.iter().position(|((mid, iid, prov, b), _)| *mid == models_id && *iid == inv_id && prov == provider && b == bound) {
            let last = g.len() - 1;
            if pos != last {
                let entry = g.remove(pos);
                g.push(entry);
            }
            return Some(Arc::clone(&g.last().unwrap().1));
        }
    }
    let overlaid = Arc::new(with_catalog(info, provider, cat));
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= CAP {
        g.remove(0);
    }
    g.push(((models_id, inv_id, provider.to_string(), bound.to_string()), Arc::clone(&overlaid)));
    Some(overlaid)
}

/// Zero-copy `Cow` variant of `info_for_thread`: borrows `info` directly when no saved-account catalog override applies.
fn info_for_thread_cow<'a>(st: &State, id: &str, info: &'a Value, inv: Option<&Value>) -> std::borrow::Cow<'a, Value> {
    let Some(t) = st.threads.get(id) else { return std::borrow::Cow::Borrowed(info) };
    let provider = t.provider.as_str();
    if !matches!(provider, "claude" | "codex") { return std::borrow::Cow::Borrowed(info) }
    let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let bind = |k: String| serde_json::from_str::<Value>(get(&k)).ok().and_then(|b| b["id"].as_str().map(str::to_string)).filter(|b| !b.is_empty());
    let Some(bound) = bind(format!("account.thread.{id}.{provider}")).or_else(|| bind(format!("account.default.{provider}"))) else { return std::borrow::Cow::Borrowed(info) };
    let owned_inv;
    let inv_ref = match inv {
        Some(v) => Some(v),
        None => { owned_inv = accounts_inventory_cached(get("accounts.inventory")); owned_inv.as_deref() }
    };
    let Some(cat) = inv_ref
        .and_then(|v| v["profiles"].as_array())
        .and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(bound.as_str()) && p["provider"] == provider))
        .and_then(|p| p["catalog"].as_array())
    else {
        return std::borrow::Cow::Borrowed(info);
    };
    if !cat.iter().any(|c| c["id"].as_str().map_or(false, |i| !i.is_empty() && i != "default")) {
        return std::borrow::Cow::Borrowed(info);
    }
    std::borrow::Cow::Owned(with_catalog(info, provider, cat))
}
pub fn info_for_thread(st: &State, id: &str, info: &Value) -> Value {
    info_for_thread_cow(st, id, info, None).into_owned()
}
/// `info` with `provider`'s models, labels and efforts replaced by an account's catalog rows (`{id, label, efforts}`); "default" stays the picker's own first row.
pub fn with_catalog(info: &Value, provider: &str, cat: &[Value]) -> Value {
    let mut out = info.clone();
    let rows: Vec<&Value> = cat.iter().filter(|c| c["id"].as_str().map_or(false, |i| !i.is_empty() && i != "default")).collect();
    if rows.is_empty() { return out }
    out[provider] = Value::Array(rows.iter().map(|c| c["id"].clone()).collect());
    let (mut labels, mut efforts) = (serde_json::Map::new(), serde_json::Map::new());
    for (k, v) in out["about"][provider]["labels"].as_object().into_iter().flatten() { if k == "default" { labels.insert(k.clone(), v.clone()); } }
    for (k, v) in out["about"][provider]["efforts"].as_object().into_iter().flatten() { if k == "default" { efforts.insert(k.clone(), v.clone()); } }
    for c in rows {
        let id = c["id"].as_str().unwrap_or("");
        labels.insert(id.into(), json!(c["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(id)));
        if let Some(e) = c["efforts"].as_array() { efforts.insert(id.into(), json!(e)); }
    }
    if !out["about"][provider].is_object() { out["about"][provider] = json!({"cli":"","labels":{}}) }
    out["about"][provider]["labels"] = Value::Object(labels);
    if provider == "claude" || !efforts.is_empty() { out["about"][provider]["efforts"] = Value::Object(efforts) }
    out
}
/// The agents the picker offers, in its order, with what each is (dim beside its name: 0.14's ModelPick.product).
pub const AGENTS: &[(&str, &str)] = &[("claude", "Claude Code"), ("codex", "Codex CLI"), ("grok", "Grok CLI"), ("muse", "Muse Code"), ("antigravity", "Google"), ("opencode", "OpenCode"), ("pi", "Pi"), ("omp", "Oh My Pi")];
/// Effort.chips.about: the levels `model` of `provider` takes, its default ("") first: every valid level its CLI reports for that model
/// (or for `"default"` when the model has no entry of its own), falling back to `levels(provider)` when the CLI did not report any;
/// none when the model explicitly lists `[]` or the provider takes no effort.
pub fn model_efforts(models: Option<&Value>, provider: &str, model: &str) -> Vec<String> {
    let about_eff = models.and_then(|m| m["about"][provider].get("efforts"));
    let known = about_eff.and_then(|e| e.get(if model.is_empty() { "default" } else { model })).and_then(Value::as_array)
        .or_else(|| if model.is_empty() { None } else { about_eff.and_then(|e| e.get("default")).and_then(Value::as_array) });
    let take: Vec<String> = match known {
        Some(xs) => {
            let mut out = Vec::new();
            for x in xs.iter().filter_map(Value::as_str) {
                if is_valid_effort(x) && !out.iter().any(|y: &String| y == x) { out.push(x.to_string()); }
            }
            out
        }
        None => levels(provider).iter().map(|s| (*s).to_string()).collect(),
    };
    if take.is_empty() { vec![] } else { std::iter::once(String::new()).chain(take).collect() }
}
/// Optional CLI-provided description for an effort level on `(provider, model)` (e.g. Codex's `supported_reasoning_levels[].description`).
fn effort_note(models: Option<&Value>, provider: &str, model: &str, effort: &str) -> String {
    if effort.is_empty() { return String::new() }
    let notes = models.and_then(|m| m["about"][provider].get("effort_notes"));
    let key = if model.is_empty() { "default" } else { model };
    notes.and_then(|n| n.get(key)).and_then(|m| m.get(effort)).and_then(Value::as_str)
        .or_else(|| notes.and_then(|n| n.get("default")).and_then(|m| m.get(effort)).and_then(Value::as_str))
        .unwrap_or("")
        .to_string()
}
/// Whether `agent` can run here, by the models info: its CLI found by the last detection. Before the CLIs were asked (the built-in value, a test hub) nothing
/// is known to be missing and Claude's built-in aliases count. The one answer the picker, `&` mentions, Settings and a new thread's agent all read.
pub fn is_installed(models: &Value, agent: &str) -> bool {
    let found = models["about"][agent]["cli"].as_str().map_or(false, |c| !c.is_empty());
    found || (models["probed"] != true && agent == "claude")
}
/// Whether an agent can be used here, and why not: its CLI found by the last detection (`is_installed`, Claude included), the reason it lists nothing.
pub fn agent_ok(models: Option<&Value>, provider: &str) -> (bool, String) {
    let Some(m) = models.filter(|m| m["probed"] == true) else { return (true, String::new()) }; // not asked yet (the built-in list): nothing is known to be missing
    let about = &m["about"][provider];
    if !is_installed(m, provider) { return (false, if provider == "antigravity" { "not installed: install Google's Antigravity CLI (agy), or Settings > Agents installs it".into() } else { "not installed on this machine".into() }) }
    (true, about["error"].as_str().unwrap_or("").to_string())
}
/// An installed agent's version note (settings/agent_versions.rs, carried in the models info as `about.<agent>.support`): ("update needed: v0.1, needs ≥ v0.2", true)
/// for one older than Backplane supports, ("v3, newer than tested v2", false) for one newer than tested; None when it is a supported version or unknown.
pub fn support_note(models: Option<&Value>, provider: &str) -> Option<(String, bool)> {
    let s = &models?["about"][provider]["support"];
    let note = s["note"].as_str().filter(|n| !n.is_empty())?.to_string();
    match s["state"].as_str() { Some("old") => Some((note, true)), Some("newer") => Some((note, false)), _ => None }
}
/// The chip under the composer: "claude / opus / high", the effort left out for an agent whose model takes none (0.14's View.mp.text).
pub fn chip(provider: &str, model: &str, effort: &str, efforts: bool) -> String {
    format!("{provider} / {}{}", if model.is_empty() { "default" } else { model }, if efforts { format!(" / {}", effort_label(effort)) } else { String::new() })
}
/// Mob.picker.ctx.loc: the model chip and its label, the model menu (the thread's provider's models, each with what its CLI calls it), the efforts its model
/// takes and the agents (with what each is and whether it can be used). Without the hub's models info: the provider's default only.
pub fn picker_with(provider: &str, model: &str, effort: &str, reading: &str, models: Option<&Value>) -> Value {
    let model = crate::settings::models::sanitize_model(provider, model, models);
    let model = model.as_str();
    let label = format!("{} · {}{}{}", provider, if model.is_empty() { "default" } else { model }, if effort.is_empty() { String::new() } else { format!(" · {}", effort_label(effort)) }, usage_tail(provider, reading));
    let es = model_efforts(models, provider, model);
    let efforts: Vec<Value> = es.iter().map(|e| {
        let mut c = json!({"label": effort_label(e), "value": e, "on": e == effort || *e == format!("@{provider}")});
        let note = effort_note(models, provider, model, e);
        if !note.is_empty() { c["note"] = json!(note); }
        c
    }).collect();
    let providers: Vec<Value> = AGENTS.iter().map(|(p, what)| { let v = format!("@{p}"); let (ok, why) = agent_ok(models, p);
        let note = if !ok { if why.starts_with("not installed") { "not installed".to_string() } else { why.clone() } } else { support_note(models, p).map_or_else(|| what.to_string(), |(n, old)| if old { n } else { format!("{what} · {n}") }) };
        json!({"label": p, "value": v, "on": v == effort || *p == provider, "note": note, "ok": ok}) }).collect();
    let menu = match models { Some(ms) => model_choices(ms, provider, model), None => json!([{"label": "default", "value": "", "on": model.is_empty()}]) };
    json!({"label": label, "chip": chip(provider, model, effort, !es.is_empty()), "provider": provider, "models": menu, "efforts": efforts, "providers": providers})
}
pub fn picker(provider: &str, model: &str, effort: &str, reading: &str) -> Value { picker_with(provider, model, effort, reading, None) }
/// The speed dial on a picker (agents/speed.rs): `speeds`, the thread's model's detents with the one in force marked (none: Normal only, no dial), and its chip
/// and label saying a speed past Normal. `want` is the thread's `speed.<thread>`.
pub fn with_speed(mut p: Value, models: Option<&Value>, provider: &str, model: &str, want: &str) -> Value {
    let Some(info) = models else { p["speeds"] = json!([]); return p };
    let d = crate::agents::speed::detents(info, provider, model, want);
    let now = crate::agents::speed::effective(info, provider, model, want);
    if !now.is_empty() { let l = crate::agents::speed::label(now);
        for k in ["chip", "label"] { let x = format!("{}{}{l}", p[k].as_str().unwrap_or(""), if k == "chip" { " / " } else { " \u{b7} " }); p[k] = json!(x) } }
    p["speeds"] = json!(d); p
}
/// Attach persisted favorite model keys (`["provider/model", ...]`) onto the desktop picker payload.
pub fn with_favorites(mut p: Value, raw: &str) -> Value {
    p["favorites"] = json!(crate::settings::models::parse_favorite_keys(raw));
    p
}

/// The model menu once the hub's `models` info is known (Models.menu): the provider's default first, its models (each with its CLI's label as `note`, and the efforts it
/// takes when they differ from the default's), and the thread's own when the list lacks it.
pub fn model_choices(models: &Value, provider: &str, model: &str) -> Value {
    let labels = &models["about"][provider]["labels"];
    let base = model_efforts(Some(models), provider, "");
    let choice = |v: &str| { let mut c = json!({"label": if v.is_empty() { "default" } else { v }, "value": v, "on": v == model, "note": labels[if v.is_empty() { "default" } else { v }].as_str().unwrap_or("")});
        let es = model_efforts(Some(models), provider, v); if es != base { c["efforts"] = json!(es) }
        let sp = crate::agents::speed::detents(models, provider, v, ""); if !sp.is_empty() { c["speeds"] = json!(sp) } c };
    let mut v = vec![choice("")];
    for id in models[provider].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|m| !m.is_empty() && *m != "default") { v.push(choice(id)); }
    if !model.is_empty() && !v.iter().any(|c| c["value"] == model) { v.push(choice(model)); }
    Value::Array(v)
}

/// Every agent's models and efforts, by name: the desktop picker's cursor walks another agent's lists on the client, a key at a time, with no request (the thread's own lists stay in `picker`).
pub fn picker_agents(models: Option<&Value>) -> Value {
    Value::Object(AGENTS.iter().map(|(p, _)| {
        let k = with_speed(picker_with(p, "", "", "", models), models, p, "", "");
        let (ok, why) = agent_ok(models, p);
        let update = support_note(models, p).filter(|n| n.1).map_or(Value::Null, |n| json!(n.0)); // the picker's Update line: an old CLI, still offered
        (p.to_string(), json!({"models": if ok { k["models"].clone() } else { json!([]) }, "efforts": k["efforts"], "speeds": k["speeds"], "ok": ok, "why": why, "update": update}))
    }).collect())
}
/// The picker as the helper recorded it (the test fixtures): the chip, the agent and each row's note, state and efforts are Backplane's own.
#[cfg(test)]
pub fn as_helper(p: &Value) -> Value {
    let rows = |v: &Value| Value::Array(v.as_array().into_iter().flatten().map(|c| json!({"label":c["label"],"value":c["value"],"on":c["on"]})).collect());
    json!({"label":p["label"],"models":rows(&p["models"]),"efforts":rows(&p["efforts"]),"providers":rows(&p["providers"])})
}
/// `picker_agents` for the models info text in force, shared via `Arc` with a monotonic generation ID
/// so `present.keys` and `delta_reply` avoid deep-cloning and diffing hundreds of models on every `view.update`.
/// Keeps a small LRU cache so alternating between local threads and linked machines' threads preserves stable IDs.
pub fn picker_agents_of_arc(text: Option<&str>) -> (Option<Arc<Value>>, u64, Arc<Value>) {
    const CAP: usize = 8;
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    static EMPTY: std::sync::OnceLock<(u64, Arc<Value>)> = std::sync::OnceLock::new();
    static CACHE: Mutex<Vec<(String, Arc<Value>, u64, Arc<Value>)>> = Mutex::new(Vec::new());
    let empty = || {
        let (id, v) = EMPTY.get_or_init(|| (NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed), Arc::new(picker_agents(None))));
        (None, *id, Arc::clone(v))
    };
    let Some(t) = text else { return empty() };
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = g.iter().position(|(k, _, _, _)| k == t) {
        let last = g.len() - 1;
        if pos != last {
            let entry = g.remove(pos);
            g.push(entry);
        }
        let (_, m, id, a) = g.last().unwrap();
        return (Some(Arc::clone(m)), *id, Arc::clone(a));
    }
    let Ok(m) = serde_json::from_str::<Value>(t) else { return empty() };
    let a = Arc::new(picker_agents(Some(&m)));
    let m = Arc::new(m);
    let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if g.len() >= CAP {
        g.remove(0);
    }
    g.push((t.to_string(), Arc::clone(&m), id, Arc::clone(&a)));
    (Some(m), id, a)
}
/// `picker_agents` for the models info text in force, made once per text: every thread's picture carries it, and the lists run to hundreds of models.
pub fn picker_agents_of(text: Option<&str>) -> (Option<Arc<Value>>, Value) {
    let (m, _, a) = picker_agents_of_arc(text);
    (m, (*a).clone())
}

/// The Context panel for a thread (present/tokstats.rs `usage`), read from its settings; a bot's chat with what feeds its turns and its lanes.
#[inline]
fn tokstats_ago_next_change(now: u64, at: u64) -> u64 {
    if at == 0 || now < at {
        return now.saturating_add(1);
    }
    let s = now - at;
    if s < 90 {
        at.saturating_add(90)
    } else if s < 5400 {
        let k = (s + 30) / 60 + 1;
        at.saturating_add((k * 60 - 30).min(5400))
    } else if s < 129_600 {
        let k = (s + 1800) / 3600 + 1;
        at.saturating_add((k * 3600 - 1800).min(129_600))
    } else {
        let k = (s + 43_200) / 86_400 + 1;
        at.saturating_add(k * 86_400 - 43_200)
    }
}

struct UsageAgoPatchMeta {
    /// Non-live `"Last turn"` meta prefix (before `" · <ago>"`) and its `at` timestamp.
    last_turn: Option<(String, u64)>,
    /// Per-bar `(tip_prefix, at)` for `totals[0]["sparkBars"]`.
    spark_bars: Vec<(String, u64)>,
    /// Bot session `began` timestamp (0 if none).
    bot_began: u64,
    /// Bot session `(handed_at, why)` if `handed > 0`.
    bot_handed: Option<(u64, String)>,
}

impl UsageAgoPatchMeta {
    fn compute_valid_until(&self, now: u64) -> u64 {
        if now == 0 {
            return 1;
        }
        let mut vu = (now / 86_400 + 1).saturating_mul(86_400);
        let cap = |vu: &mut u64, at: u64| {
            if at > 0 {
                let nc = tokstats_ago_next_change(now, at);
                if nc > now && nc < *vu { *vu = nc; }
            }
        };
        if let Some((_, at)) = &self.last_turn {
            cap(&mut vu, *at);
        }
        for &(_, at) in &self.spark_bars {
            cap(&mut vu, at);
        }
        cap(&mut vu, self.bot_began);
        if let Some((at, _)) = &self.bot_handed {
            cap(&mut vu, *at);
        }
        vu.max(now.saturating_add(1))
    }

    fn patch_in_place(&self, usage: &mut Value, now: u64) {
        use super::tokstats as ts;
        if let Some((prefix, at)) = &self.last_turn {
            if let Some(turns) = usage.get_mut("turns").and_then(Value::as_array_mut) {
                if let Some(t) = turns.iter_mut().find(|t| t.get("live").and_then(Value::as_bool) == Some(false)) {
                    let age = ts::ago_str(now, *at);
                    let mut m = String::with_capacity(prefix.len() + 5 + age.len());
                    m.push_str(prefix);
                    m.push_str(" · ");
                    m.push_str(&age);
                    t["meta"] = Value::String(m);
                }
            }
        }
        if !self.spark_bars.is_empty() {
            if let Some(bars) = usage
                .get_mut("totals")
                .and_then(Value::as_array_mut)
                .and_then(|a| a.first_mut())
                .and_then(|t0| t0.get_mut("sparkBars"))
                .and_then(Value::as_array_mut)
            {
                for (bar, (tip_prefix, at)) in bars.iter_mut().zip(self.spark_bars.iter()) {
                    if *at > 0 && now > 0 {
                        let age = ts::ago_str(now, *at);
                        let mut tip = String::with_capacity(tip_prefix.len() + 5 + age.len());
                        tip.push_str(tip_prefix);
                        tip.push_str(" · ");
                        tip.push_str(&age);
                        bar["age"] = Value::String(age);
                        bar["tip"] = Value::String(tip);
                    }
                }
            }
        }
        if self.bot_began > 0 || self.bot_handed.is_some() {
            if let Some(sess) = usage.get_mut("session").and_then(Value::as_array_mut) {
                for row in sess.iter_mut() {
                    match row.get("label").and_then(Value::as_str) {
                        Some("Session") if self.bot_began > 0 => {
                            row["value"] = Value::String(format!("since {}", ts::ago_str(now, self.bot_began)));
                        }
                        Some("Last handover") => {
                            if let Some((at, why)) = &self.bot_handed {
                                row["value"] = Value::String(format!("{why} · {}", ts::ago_str(now, *at)));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

struct UsageCacheEntry {
    st_ptr: usize,
    state_id: u64,
    usage_global_rev: u64,
    usage_acct_rev: u64,
    usage_thread_rev: u64,
    usage_kids_global_rev: u64,
    usage_kids_rev: u64,
    id: String,
    day_num: u64,
    next_quota_reset: u64,
    built_now_gt_zero: bool,
    was_running: bool,
    is_bot: bool,
    nonlive_fp: u64,
    chip_tv_sum: String,
    self_mix: String,
    kid_mix: String,
    ago_meta: UsageAgoPatchMeta,
    valid_from: u64,
    valid_until: u64,
    usage: Value,
    chip: String,
}

fn hash_nonlive_inputs(
    provider: &str,
    model: &str,
    running: bool,
    usage_s: &str,
    last_s: &str,
    self_tv: &str,
    self_mix: &str,
    speed_s: &str,
    tier_s: &str,
    models_s: &str,
    ring_s: &str,
    today_s: &str,
    effort_s: &str,
    began: u64,
    handed: u64,
    why: &str,
    last_dur_ms: u64,
    budget_thread_s: &str,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    provider.hash(&mut h);
    model.hash(&mut h);
    running.hash(&mut h);
    usage_s.hash(&mut h);
    last_s.hash(&mut h);
    self_tv.hash(&mut h);
    self_mix.hash(&mut h);
    speed_s.hash(&mut h);
    tier_s.hash(&mut h);
    models_s.hash(&mut h);
    ring_s.hash(&mut h);
    today_s.hash(&mut h);
    effort_s.hash(&mut h);
    began.hash(&mut h);
    handed.hash(&mut h);
    why.hash(&mut h);
    last_dur_ms.hash(&mut h);
    budget_thread_s.hash(&mut h);
    h.finish()
}

static USAGE_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<UsageCacheEntry>>> =
    std::sync::LazyLock::new(Default::default);
const USAGE_CACHE_CAP: usize = 64;

struct KidRollup {
    kid_tv_sum: String,
    kid_mix: String,
    kids_count: usize,
}

struct KidRollupCacheEntry {
    st_ptr: usize,
    state_id: u64,
    usage_kids_global_rev: u64,
    usage_kids_rev: u64,
    id: String,
    rollup: std::sync::Arc<KidRollup>,
}

static KID_ROLLUP_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<KidRollupCacheEntry>>> =
    std::sync::LazyLock::new(Default::default);
const KID_ROLLUP_CACHE_CAP: usize = 64;

/// Compact `tok.tm.*` lines across children: collapse lines with `unpriced_tokens == 0` by `<pv>[|<mo>]`
/// key (preserving first-seen order and summing all 10 additive counters) while keeping any line with
/// `unpriced_tokens > 0` verbatim so `repriced_mix_delta_multi` rounding and branching remain bit-exact.
fn compact_kid_mix(raw_mixes: &[&str]) -> String {
    use std::fmt::Write as _;
    let mut priced: Vec<(&str, [u64; 10])> = Vec::new();
    let mut priced_idx: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut unpriced: Vec<&str> = Vec::new();
    for mix in raw_mixes {
        for line in mix.split('\n') {
            let Some((k, v)) = line.split_once('\t') else { continue };
            let mut f = [0u64; 11];
            for (i, seg) in v.split('/').take(11).enumerate() {
                if let Ok(n) = seg.parse::<u64>() {
                    f[i] = n;
                }
            }
            if f[10] != 0 {
                unpriced.push(line);
            } else if let Some(&idx) = priced_idx.get(k) {
                let acc = &mut priced[idx].1;
                for i in 0..10 {
                    acc[i] = acc[i].saturating_add(f[i]);
                }
            } else {
                let idx = priced.len();
                priced_idx.insert(k, idx);
                priced.push((k, [f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8], f[9]]));
            }
        }
    }
    let mut out = String::with_capacity(priced.len() * 64 + unpriced.iter().map(|s| s.len() + 1).sum::<usize>());
    for (k, f) in priced {
        if !out.is_empty() { out.push('\n'); }
        let _ = write!(out, "{k}\t{}/{}/{}/{}/{}/{}/{}/{}/{}/{}/0", f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8], f[9]);
    }
    for line in unpriced {
        if !out.is_empty() { out.push('\n'); }
        out.push_str(line);
    }
    out
}

/// Cached child-task token rollup `(kid_tv_sum, kid_mix, kids_count)` independent of `now`,
/// `usage_acct_rev`, and parent-self mutations (`turn.live.*`, parent `TurnUsage`, `MemorySaved`).
/// Invalidated only when `usage_kids_global_rev` (task-tree topology / `tok.epoch` / `tok.recount`)
/// or `usage_kids_rev(id)` (a descendant's `tok.*t.*` / `tok.*tm.*`) changes.
fn cached_kid_rollup(st: &State, id: &str, tok: &str) -> Option<std::sync::Arc<KidRollup>> {
    if st.pebble.task_all_children(id).is_none() && st.pebble.thread_children(id).is_none() {
        return None;
    }
    let st_ptr = st as *const State as usize;
    let state_id = st.state_id.0;
    let usage_kids_global_rev = st.usage_kids_global_rev;
    let usage_kids_rev = st.usage_kids_rev(id);
    if let Ok(mut cache) = KID_ROLLUP_CACHE.lock() {
        if let Some(pos) = cache.iter().position(|e| {
            e.st_ptr == st_ptr
                && e.state_id == state_id
                && e.usage_kids_global_rev == usage_kids_global_rev
                && e.usage_kids_rev == usage_kids_rev
                && e.id == id
        }) {
            let last = cache.len() - 1;
            if pos != last {
                let e = cache.remove(pos);
                cache.push(e);
            }
            return Some(std::sync::Arc::clone(&cache.last().unwrap().rollup));
        }
    }
    let kids = task_tree_refs(st, id);
    let rollup = if kids.is_empty() {
        std::sync::Arc::new(KidRollup { kid_tv_sum: String::new(), kid_mix: String::new(), kids_count: 0 })
    } else {
        let mut kbuf = String::with_capacity(tok.len() + 3 + 32);
        let mut kid_tvs: Vec<&str> = Vec::with_capacity(kids.len());
        let mut kid_mixes: Vec<&str> = Vec::with_capacity(kids.len());
        for k in &kids {
            kbuf.clear();
            kbuf.push_str(tok);
            kbuf.push_str("t.");
            kbuf.push_str(k);
            kid_tvs.push(st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or(""));
            kbuf.clear();
            kbuf.push_str(tok);
            kbuf.push_str("tm.");
            kbuf.push_str(k);
            if let Some(m) = st.settings.get(kbuf.as_str()).map(String::as_str).filter(|m| !m.is_empty()) {
                kid_mixes.push(m);
            }
        }
        std::sync::Arc::new(KidRollup {
            kid_tv_sum: super::tokstats::tv_sum(&kid_tvs),
            kid_mix: compact_kid_mix(&kid_mixes),
            kids_count: kids.len(),
        })
    };
    if let Ok(mut cache) = KID_ROLLUP_CACHE.lock() {
        cache.retain(|e| !(e.st_ptr == st_ptr && e.state_id == state_id && e.id == id));
        if cache.len() >= KID_ROLLUP_CACHE_CAP {
            cache.remove(0);
        }
        cache.push(KidRollupCacheEntry {
            st_ptr,
            state_id,
            usage_kids_global_rev,
            usage_kids_rev,
            id: id.to_string(),
            rollup: std::sync::Arc::clone(&rollup),
        });
    }
    Some(rollup)
}

struct ProjectUsageCacheEntry {
    st_ptr: usize,
    state_id: u64,
    usage_global_rev: u64,
    usage_proj_rev: u64,
    pid: String,
    value: Value,
}

static PROJECT_USAGE_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<ProjectUsageCacheEntry>>> =
    std::sync::LazyLock::new(Default::default);
const PROJECT_USAGE_CACHE_CAP: usize = 16;

pub fn usage(st: &State, id: &str, now: u64) -> Value {
    usage_and_chip(st, id, now).0
}
/// Combined `usage` + `tok_chip` sharing a single `task_tree_refs(st, id)` traversal, single `tok` prefix,
/// single `tv_sum` / `mix` assembly, and single `accounts.inventory` JSON parse, with fine-grained bounded caching
/// keyed on `(st_ptr, state_id, usage_global_rev, usage_acct_rev_if_bot, usage_thread_rev, id)` and exact `ago`/day validity bounds.
pub fn usage_and_chip(st: &State, id: &str, now: u64) -> (Value, String) {
    use super::tokstats as ts;
    let Some(t) = st.threads.get(id) else { return (Value::Null, String::new()) };
    let st_ptr = st as *const State as usize;
    let state_id = st.state_id.0;
    let usage_global_rev = st.usage_global_rev;
    let bot_id = st.pebble.bot_of_thread(id);
    let usage_acct_rev = if bot_id.is_some() { st.usage_acct_rev } else { 0 };
    let usage_thread_rev = st.usage_thread_rev(id);
    let day_num = now / 86_400;
    if let Ok(mut cache) = USAGE_CACHE.lock() {
        if let Some(pos) = cache.iter().position(|e| {
            e.st_ptr == st_ptr
                && e.state_id == state_id
                && e.usage_global_rev == usage_global_rev
                && e.usage_acct_rev == usage_acct_rev
                && e.usage_thread_rev == usage_thread_rev
                && e.id == id
        }) {
            let last = cache.len() - 1;
            if pos != last {
                let e = cache.remove(pos);
                cache.push(e);
            }
            let hit = cache.last_mut().unwrap();
            if now >= hit.valid_from && now < hit.valid_until {
                return (hit.usage.clone(), hit.chip.clone());
            }
            // Fast in-place `ago`-only patch when only relative timestamps crossed a minute/hour/day
            // boundary while UTC day and quota window resets are unchanged.
            if now > 0 && hit.built_now_gt_zero && day_num == hit.day_num && now < hit.next_quota_reset {
                hit.ago_meta.patch_in_place(&mut hit.usage, now);
                hit.valid_from = now;
                hit.valid_until = hit.ago_meta.compute_valid_until(now);
                return (hit.usage.clone(), hit.chip.clone());
            }
        }
    }
    let mut kbuf = String::with_capacity(64);
    let get_s = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let get_p = |buf: &mut String, pre: &str, suf: &str| -> &str {
        buf.clear();
        buf.push_str(pre);
        buf.push_str(suf);
        st.settings.get(buf.as_str()).map(String::as_str).unwrap_or("")
    };
    let tok_ep = get_s("tok.epoch");
    let tok_rc = get_s("tok.recount");
    let tok_owned: String;
    let tok: &str = if tok_ep.is_empty() && tok_rc.is_empty() {
        "tok."
    } else {
        tok_owned = format!("tok.{tok_ep}{tok_rc}.");
        tok_owned.as_str()
    };
    let running = t.turn == crate::state::Turn::Running;
    let lv = live(st, id);
    let sess_ref = st.ext.sess.get(id);
    let sess_began = sess_ref.map_or(0, |s| s.began);
    let sess_handed = sess_ref.map_or(0, |s| s.handed);
    let sess_why = sess_ref.map_or("", |s| s.why.as_str());
    let last_dur_ms = st.ext.last_dur_ms.get(id).copied().unwrap_or(0);
    let usage_s = get_p(&mut kbuf, "usage.", id);
    let mut tok_t_buf = String::with_capacity(tok.len() + 2 + id.len());
    tok_t_buf.push_str(tok); tok_t_buf.push_str("t."); tok_t_buf.push_str(id);
    let self_tv = get_s(&tok_t_buf);
    let mut tok_tm_buf = String::with_capacity(tok.len() + 3 + id.len());
    tok_tm_buf.push_str(tok); tok_tm_buf.push_str("tm."); tok_tm_buf.push_str(id);
    let self_mix = get_s(&tok_tm_buf);
    let last_s = get_p(&mut kbuf, "turn.last.", id);
    let speed_s = get_p(&mut kbuf, "turn.speed.", id);
    let tier_s = get_p(&mut kbuf, "turn.tier.", id);
    let models_s = get_p(&mut kbuf, "turn.models.", id);
    let mut tok_tr_buf = String::with_capacity(tok.len() + 3 + id.len());
    tok_tr_buf.push_str(tok); tok_tr_buf.push_str("tr."); tok_tr_buf.push_str(id);
    let ring_s = get_s(&tok_tr_buf);
    let mut tok_td_buf = String::with_capacity(tok.len() + 3 + id.len());
    tok_td_buf.push_str(tok); tok_td_buf.push_str("td."); tok_td_buf.push_str(id);
    let today_s = get_s(&tok_td_buf);
    let effort_s = get_p(&mut kbuf, "effort.", id);
    let budget_on = crate::agents::budget::enabled(get_s(crate::agents::budget::ENABLED_KEY));
    let budget_thread_s = if budget_on {
        get_p(&mut kbuf, "budget.thread.", id)
    } else {
        ""
    };
    let nonlive_fp = hash_nonlive_inputs(
        &t.provider, &t.model, running, usage_s, last_s, self_tv, self_mix,
        speed_s, tier_s, models_s, ring_s, today_s, effort_s,
        sess_began, sess_handed, sess_why, last_dur_ms, budget_thread_s,
    );
    let usage_kids_global_rev = st.usage_kids_global_rev;
    let usage_kids_rev = st.usage_kids_rev(id);

    // Fast in-place `turn.live.<id>` streaming patch: when only `turn.live.<id>` (and optionally `ago`)
    // changed on a running non-bot thread, patch `turns[0]` and recompute `chip` without rebuilding
    // `modelRoles`, `totals`, `sparkBars`, `binding_quota_window`, `efficiency`, or `insights`.
    if running && bot_id.is_none() && now > 0 {
        if let Ok(mut cache) = USAGE_CACHE.lock() {
            if let Some(pos) = cache.iter().position(|e| {
                e.st_ptr == st_ptr
                    && e.state_id == state_id
                    && e.usage_global_rev == usage_global_rev
                    && e.usage_acct_rev == usage_acct_rev
                    && e.usage_kids_global_rev == usage_kids_global_rev
                    && e.usage_kids_rev == usage_kids_rev
                    && e.id == id
                    && !e.is_bot
                    && e.was_running
                    && e.built_now_gt_zero
                    && e.day_num == day_num
                    && now < e.next_quota_reset
                    && e.nonlive_fp == nonlive_fp
            }) {
                let last = cache.len() - 1;
                if pos != last {
                    let e = cache.remove(pos);
                    cache.push(e);
                }
                let hit = cache.last_mut().unwrap();
                if let Some(turns) = hit.usage.get_mut("turns").and_then(Value::as_array_mut) {
                    let has_live = turns.first().and_then(|v| v.get("live")).and_then(Value::as_bool) == Some(true);
                    match (has_live, ts::live_turn_json(&lv)) {
                        (true, Some(lt)) => turns[0] = lt,
                        (false, Some(lt)) => turns.insert(0, lt),
                        (true, None) => { turns.remove(0); }
                        (false, None) => {}
                    }
                }
                if now < hit.valid_from || now >= hit.valid_until {
                    hit.ago_meta.patch_in_place(&mut hit.usage, now);
                    hit.valid_from = now;
                    hit.valid_until = hit.ago_meta.compute_valid_until(now);
                }
                let chip = if hit.kid_mix.is_empty() {
                    ts::chip_with_prices_mixes(usage_s, &hit.chip_tv_sum, &lv, &[hit.self_mix.as_str()], Some(&crate::agents::prices::estimate))
                } else if hit.self_mix.is_empty() {
                    ts::chip_with_prices_mixes(usage_s, &hit.chip_tv_sum, &lv, &[hit.kid_mix.as_str()], Some(&crate::agents::prices::estimate))
                } else {
                    ts::chip_with_prices_mixes(usage_s, &hit.chip_tv_sum, &lv, &[hit.self_mix.as_str(), hit.kid_mix.as_str()], Some(&crate::agents::prices::estimate))
                };
                hit.usage_thread_rev = usage_thread_rev;
                hit.chip = chip;
                return (hit.usage.clone(), hit.chip.clone());
            }
        }
    }

    let mut bot_inv_parsed: Option<Arc<Value>> = None;
    let bot = bot_id.map(|b| {
        let uber = get_s("uber.bot") == b;
        let pre = format!("{b}\u{1f}");
        let mems = st.ext.mems
            .range::<str, _>((std::ops::Bound::Included(pre.as_str()), std::ops::Bound::Unbounded))
            .take_while(|(k, _)| k.starts_with(&pre))
            .map(|(_, m)| (m.0.clone(), m.1 as u64))
            .collect();
        let waiting = st.queue.get(id).into_iter().flatten().filter(|(m, _)| m.starts_with("handoff:")).map(|(m, x)| (crate::state::fam::ext::handoff_why(m).to_string(), x.clone())).collect();
        let inv_parsed = accounts_inventory_cached(get_s("accounts.inventory"));
        let lanes = ["runs", "routines", "office"].iter().map(|l| {
            let v = st.settings.get(&format!("{tok}bl.{b}|{l}")).map(String::as_str).unwrap_or("").to_string();
            let mut it = v.split('|').skip(2); let (pv, acct) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
            (l.to_string(), v.clone(), account_name_with_inv(st, pv, acct, inv_parsed.as_deref()))
        }).collect();
        bot_inv_parsed = inv_parsed;
        let role_mix = ["runs", "routines", "office"].iter()
            .map(|l| (l.to_string(), st.settings.get(&format!("{tok}bm.{b}|{l}")).map(String::as_str).unwrap_or("").to_string()))
            .filter(|(_, m)| !m.is_empty())
            .collect();
        ts::Bot { name: st.bots_nav.get(b).map(|n| n.name.clone()).unwrap_or_default(), uber, routines_filed: uber || get_s("mail.on") == "on", mems, waiting, lanes, role_mix }
    });
    let kid_rollup = cached_kid_rollup(st, id, tok);
    let (kid_tv_sum, kid_mix, kids_count, chip_tv_sum) = match kid_rollup {
        Some(r) if r.kids_count > 0 => {
            let chip_tv = ts::tv_sum(&[self_tv, &r.kid_tv_sum]);
            (r.kid_tv_sum.clone(), r.kid_mix.clone(), r.kids_count, chip_tv)
        }
        _ => (String::new(), String::new(), 0, ts::tv_sum(&[self_tv])),
    };
    let chip = if kid_mix.is_empty() {
        ts::chip_with_prices_mixes(usage_s, &chip_tv_sum, &lv, &[self_mix], Some(&crate::agents::prices::estimate))
    } else if self_mix.is_empty() {
        ts::chip_with_prices_mixes(usage_s, &chip_tv_sum, &lv, &[&kid_mix], Some(&crate::agents::prices::estimate))
    } else {
        ts::chip_with_prices_mixes(usage_s, &chip_tv_sum, &lv, &[self_mix, &kid_mix], Some(&crate::agents::prices::estimate))
    };
    let day = crate::state::fam::day_of(now);
    let (quota_left, quota_window, quota_reset, next_quota_reset) = binding_quota_window_with_inv(st, id, &t.provider, &t.model, now, &mut kbuf, bot_inv_parsed.as_deref());
    let quota_stop_on = crate::agents::quota::parse_pct(get_s(crate::agents::quota::FIVE_HOUR_KEY)).ok().flatten().is_some()
        || crate::agents::quota::parse_pct(get_s(crate::agents::quota::WEEKLY_KEY)).ok().flatten().is_some();
    let x = ts::In { provider: &t.provider, model: &t.model, usage: usage_s, last: last_s, tv: self_tv, speed: speed_s, tier: tier_s,
        models: models_s, live: &lv, ring: ring_s, today: today_s, day: &day,
        began: sess_began, handed: (sess_handed, sess_why), now, running, bot,
        tasks: (kid_tv_sum, kids_count, kid_mix.clone()),
        mix: self_mix,
        last_dur_ms,
        price_fn: Some(&crate::agents::prices::estimate),
        effort: effort_s, quota_left, quota_window: &quota_window, quota_reset: &quota_reset, quota_stop_on };
    let mut out = ts::usage(&x);
    let spent_nano = ts::totals(self_tv).1;
    let b = if budget_on {
        crate::agents::budget::usage_summary(
            get_s(crate::agents::budget::DEFAULT_KEY),
            budget_thread_s,
            spent_nano,
        )
    } else { Value::Null };
    if !b.is_null() { out["budget"] = b; }
    let last_at = last_s.split('/').nth(6).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let last_turn_meta = if last_at > 0 {
        out.get("turns")
            .and_then(Value::as_array)
            .and_then(|arr| arr.iter().find(|t| t.get("live").and_then(Value::as_bool) == Some(false)))
            .filter(|t| t.get("parts").and_then(Value::as_array).is_some_and(|p| !p.is_empty()))
            .and_then(|t| t.get("meta").and_then(Value::as_str))
            .and_then(|m| m.rsplit_once(" · "))
            .map(|(prefix, _)| (prefix.to_string(), last_at))
    } else {
        None
    };
    let spark_bars_meta: Vec<(String, u64)> = if !ring_s.is_empty() {
        let ring_ats: Vec<u64> = ring_s.split(' ')
            .filter(|s| !s.is_empty())
            .map(|item| item.split('/').nth(3).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0))
            .collect();
        if let Some(bars) = out.get("totals")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|t0| t0.get("sparkBars"))
            .and_then(Value::as_array)
        {
            bars.iter().zip(ring_ats.iter()).map(|(bar, &at)| {
                let tip = bar.get("tip").and_then(Value::as_str).unwrap_or("");
                let prefix = if at > 0 && now > 0 {
                    tip.rsplit_once(" · ").map_or(tip, |(p, _)| p).to_string()
                } else {
                    tip.to_string()
                };
                (prefix, at)
            }).collect()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    let ago_meta = UsageAgoPatchMeta {
        last_turn: last_turn_meta,
        spark_bars: spark_bars_meta,
        bot_began: if bot_id.is_some() { sess_began } else { 0 },
        bot_handed: if bot_id.is_some() && sess_handed > 0 { Some((sess_handed, sess_why.to_string())) } else { None },
    };
    let valid_until = ago_meta.compute_valid_until(now).min(next_quota_reset.max(now.saturating_add(1)));
    if let Ok(mut cache) = USAGE_CACHE.lock() {
        cache.retain(|e| !(e.st_ptr == st_ptr && e.state_id == state_id && e.id == id));
        if cache.len() >= USAGE_CACHE_CAP {
            cache.remove(0);
        }
        cache.push(UsageCacheEntry {
            st_ptr,
            state_id,
            usage_global_rev,
            usage_acct_rev,
            usage_thread_rev,
            usage_kids_global_rev,
            usage_kids_rev,
            id: id.to_string(),
            day_num,
            next_quota_reset,
            built_now_gt_zero: now > 0,
            was_running: running,
            is_bot: bot_id.is_some(),
            nonlive_fp,
            chip_tv_sum,
            self_mix: self_mix.to_string(),
            kid_mix,
            ago_meta,
            valid_from: now,
            valid_until,
            usage: out.clone(),
            chip: chip.clone(),
        });
    }
    (out, chip)
}
/// An account's name for the panel: a saved account's label, else the CLI's own login
fn account_name_with_inv(st: &State, provider: &str, id: &str, inv_parsed: Option<&Value>) -> String {
    if provider.is_empty() { return String::new() }
    if id.is_empty() {
        let a = allowance_json_cached(st.settings.get(&format!("allowance.{provider}")).map(String::as_str).unwrap_or(""));
        return a.as_deref().and_then(|v| v["email"].as_str()).and_then(|e| e.split('@').next()).filter(|e| !e.is_empty()).unwrap_or("").to_string();
    }
    let p = inv_parsed.and_then(|v| v["profiles"].as_array()).and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(id)));
    let l = p.and_then(|p| p["label"].as_str().filter(|l| !l.is_empty()).or_else(|| p["identity"]["email"].as_str())).unwrap_or("saved account");
    l.split('@').next().unwrap_or(l).to_string()
}

/// The running turn's numbers so far (`turn.live.<t>`, agents/lines.rs), "" unless the thread's turn is running.
fn live(st: &State, id: &str) -> String {
    if st.threads.get(id).map_or(true, |t| t.turn != crate::state::Turn::Running) { return String::new() }
    st.settings.get(&format!("turn.live.{id}")).cloned().unwrap_or_default()
}

/// The composer's token button for a thread (present/tokstats.rs `chip`), from the same settings as its panel.
pub fn tok_chip(st: &State, id: &str) -> String {
    if !st.threads.contains_key(id) { return String::new() }
    let get_s = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let tok_ep = get_s("tok.epoch");
    let tok_rc = get_s("tok.recount");
    let tok_owned: String;
    let tok: &str = if tok_ep.is_empty() && tok_rc.is_empty() {
        "tok."
    } else {
        tok_owned = format!("tok.{tok_ep}{tok_rc}.");
        tok_owned.as_str()
    };
    // its delegated tasks counted in (each its own thread): the chip says what the thread's work cost, subagents' threads included
    let mut kbuf = String::with_capacity(tok.len() + 3 + id.len());
    kbuf.push_str(tok); kbuf.push_str("t."); kbuf.push_str(id);
    let self_tv = st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("");
    kbuf.clear(); kbuf.push_str(tok); kbuf.push_str("tm."); kbuf.push_str(id);
    let self_mix = st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("");
    kbuf.clear(); kbuf.push_str("usage."); kbuf.push_str(id);
    let usage_s = st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("");
    let lv = live(st, id);
    match cached_kid_rollup(st, id, tok) {
        Some(r) if r.kids_count > 0 => {
            let tv = super::tokstats::tv_sum(&[self_tv, &r.kid_tv_sum]);
            if r.kid_mix.is_empty() {
                super::tokstats::chip_with_prices_mixes(usage_s, &tv, &lv, &[self_mix], Some(&crate::agents::prices::estimate))
            } else if self_mix.is_empty() {
                super::tokstats::chip_with_prices_mixes(usage_s, &tv, &lv, &[&r.kid_mix], Some(&crate::agents::prices::estimate))
            } else {
                super::tokstats::chip_with_prices_mixes(usage_s, &tv, &lv, &[self_mix, &r.kid_mix], Some(&crate::agents::prices::estimate))
            }
        }
        _ => super::tokstats::chip_with_prices_mixes(usage_s, &super::tokstats::tv_sum(&[self_tv]), &lv, &[self_mix], Some(&crate::agents::prices::estimate)),
    }
}
/// A project's spend for its page (present/tokstats.rs `project`): every thread of the project, its subthreads and delegated tasks among them
/// (they are threads of the same project), deleted ones too (their turns were paid for), at the epoch the thread panels read.
pub fn project_usage(st: &State, pid: &str) -> Value {
    if pid.is_empty() { return Value::Null }
    let st_ptr = st as *const State as usize;
    let state_id = st.state_id.0;
    let usage_global_rev = st.usage_global_rev;
    let usage_proj_rev = st.usage_proj_rev(pid);
    if let Ok(mut cache) = PROJECT_USAGE_CACHE.lock() {
        if let Some(pos) = cache.iter().position(|e| {
            e.st_ptr == st_ptr
                && e.state_id == state_id
                && e.usage_global_rev == usage_global_rev
                && e.usage_proj_rev == usage_proj_rev
                && e.pid == pid
        }) {
            let last = cache.len() - 1;
            if pos != last {
                let e = cache.remove(pos);
                cache.push(e);
            }
            return cache.last().unwrap().value.clone();
        }
    }
    let get_s = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let tok_ep = get_s("tok.epoch");
    let tok_rc = get_s("tok.recount");
    let tok_owned: String;
    let tok: &str = if tok_ep.is_empty() && tok_rc.is_empty() {
        "tok."
    } else {
        tok_owned = format!("tok.{tok_ep}{tok_rc}.");
        tok_owned.as_str()
    };
    let mut kbuf = String::with_capacity(tok.len() + 3 + 32);
    let mut mixes: Vec<&str> = Vec::new();
    for (id, t) in &st.threads {
        if t.project != pid { continue; }
        kbuf.clear();
        kbuf.push_str(tok);
        kbuf.push_str("tm.");
        kbuf.push_str(id);
        if let Some(m) = st.settings.get(kbuf.as_str()).map(String::as_str).filter(|m| !m.is_empty()) {
            mixes.push(m);
        }
    }
    let val = super::tokstats::project(&mixes, Some(&crate::agents::prices::estimate));
    if let Ok(mut cache) = PROJECT_USAGE_CACHE.lock() {
        cache.retain(|e| !(e.st_ptr == st_ptr && e.state_id == state_id && e.pid == pid));
        if cache.len() >= PROJECT_USAGE_CACHE_CAP {
            cache.remove(0);
        }
        cache.push(ProjectUsageCacheEntry {
            st_ptr,
            state_id,
            usage_global_rev,
            usage_proj_rev,
            pid: pid.to_string(),
            value: val.clone(),
        });
    }
    val
}
/// Zero-allocation borrowed traversal of the threads `id` delegated tasks to or started as subthreads (`thread.parent.<id>`),
/// and theirs, every one once (at most 500).
pub(crate) fn task_tree_refs<'a>(st: &'a State, id: &'a str) -> Vec<&'a str> {
    if st.pebble.task_all_children(id).is_none() && st.pebble.thread_children(id).is_none() {
        return Vec::new();
    }
    let mut out: Vec<&'a str> = Vec::new();
    let mut todo: Vec<&'a str> = vec![id];
    let mut seen: std::collections::HashSet<&'a str> = std::collections::HashSet::with_capacity(16);
    seen.insert(id);
    let mut kids: Vec<&'a str> = Vec::new();
    while let Some(p) = todo.pop() {
        kids.clear();
        if let Some(m) = st.pebble.task_all_children(p) {
            kids.extend(m.keys().map(String::as_str));
        }
        if let Some(s) = st.pebble.thread_children(p) {
            for t in s {
                if t.as_str() != p && st.threads.contains_key(t.as_str()) {
                    kids.push(t.as_str());
                }
            }
        }
        kids.sort_unstable();
        kids.dedup();
        for &c in &kids {
            if out.len() >= 500 { return out }
            if seen.insert(c) {
                out.push(c);
                todo.push(c);
            }
        }
    }
    out
}
/// The threads a thread delegated tasks to or started as its subthreads (`thread.parent.<id>`), and theirs, every one once (at most 500).
/// Dec 5: a lead that ran its work in subthreads (no task) showed $293 of a $2,113 job: subthreads count as tasks do.
pub fn task_tree(st: &State, id: &str) -> Vec<String> {
    task_tree_refs(st, id).into_iter().map(str::to_string).collect()
}

/// Live local projects a Quick Chat can be promoted into, sorted by title then id.
pub fn move_project_targets(st: &State, qid: &str) -> Vec<Value> {
    let mut ps: Vec<(&str, &str)> = st.projects.iter()
        .filter(|(id, p)| !p.removed && id.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id) && !p.root.is_empty())
        .map(|(id, p)| (id.as_str(), p.title.as_str())).collect();
    ps.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(b.0)));
    ps.into_iter().map(|(pid, title)| json!({"id":"project","label":title,"action":"row-move-project","value":format!("{qid}\u{1f}{pid}")})).collect()
}

/// `state`, `tools`, `menu`, `working`, `phase` for a thread at clock `now_s`, or None for a case not computed here.
pub fn keys(st: &State, id: &str, now_s: u64, why: &str, models_text: Option<&str>) -> Option<Map<String, Value>> {
    keys_with_defer(st, id, now_s, why, models_text, None, false).map(|(m, _)| m)
}

/// Like `keys`, reusing `zone` when already computed and optionally deferring `pickerAgents` into an `Arc<Value>` handle
/// (inserting `Value::Null` at `"pickerAgents"` in exact key order for `delta::diff_with_snaps`).
pub fn keys_with_defer(
    st: &State,
    id: &str,
    now_s: u64,
    why: &str,
    models_text: Option<&str>,
    zone: Option<&super::tz::Rule>,
    defer_picker_agents: bool,
) -> Option<(Map<String, Value>, Option<(u64, Arc<Value>)>)> {
    prof!("present.keys");
    let t = st.threads.get(id)?;
    let mut kbuf = String::with_capacity(32 + id.len());
    let get_k = |buf: &mut String, pre: &str, suf: &str| -> &str {
        buf.clear();
        buf.push_str(pre);
        buf.push_str(suf);
        st.settings.get(buf.as_str()).map(String::as_str).unwrap_or("")
    };
    // a lean State may have dropped the fork record: then "forked" cannot be told
    kbuf.clear();
    kbuf.push_str("fork.");
    kbuf.push_str(id);
    if st.lean && !crate::state::fam::policy::lean_keeps(&kbuf) { return None }
    let forked = st.settings.get(kbuf.as_str()).map_or(false, |v| !v.is_empty());
    let n = plain_signal(st, id)?;
    let phase = signal::display_name(st, n, id);
    // Signal.label.shown: how the last turn ended says more than the signal when nothing else is going on
    let shown = signal::shown_k(signal::name(n), t.turn, t.pending);
    // Signal.display.note: a stalled thread says why, in the liveness record's own words (only parse JSON when stalled)
    let working = if phase == "stalled" {
        let stalled_reason = serde_json::from_str::<Value>(get_k(&mut kbuf, "liveness.", id)).ok().and_then(|v| v["reason"].as_str().map(str::to_string)).unwrap_or_default();
        format!("Stalled: {stalled_reason}")
    } else { match shown {
        "stopped" => "Stopped: nothing is running".to_string(),
        "failed" => format!("Failed{}{}", if why.is_empty() { String::new() } else { format!(": {why}") }, if signal::active(n) { "; work also active" } else { "" }),
        _ => label(phase)?.to_string(),
    } };
    let until = st.snooze_until.get(id).copied().unwrap_or(0);
    let mut m = Map::new();
    m.insert("state".into(), json!(state_word(t.turn)));
    // a bot's chat (its page): Stop and Retry only, and no Snooze or Delete in its menu; Pin, Settle, Archive, Fork are a project thread's
    let bot = st.bot_threads_has(id);
    let is_chat = t.project == crate::sidebar::CHATS;
    let mut tl = tools(t.turn, t.pinned, settled(st, id), t.archived, forked);
    let mut mn = menu(id, now_s < until);
    if bot { tl.retain(|x| matches!(x["action"].as_str(), Some("interrupt" | "retry"))); mn.retain(|x| !matches!(x["action"].as_str(), Some("snooze" | "row-delete"))); }
    if is_chat {
        mn.retain(|x| x["action"].as_str() != Some("diff"));
        let targets = move_project_targets(st, id);
        if !targets.is_empty() {
            let mv = json!({"id":"move","icon":"folder","label":"Move to project\u{2026}","action":"","value":"","on":false,"danger":false,"options":[],"sub":targets});
            let pos = mn.iter().position(|x| x["action"].as_str() == Some("row-delete")).unwrap_or(mn.len());
            mn.insert(pos, mv);
        }
    }
    m.insert("tools".into(), Value::Array(tl));
    m.insert("menu".into(), Value::Array(mn));
    m.insert("working".into(), json!(working)); m.insert("phase".into(), json!(phase));
    m.insert("permissions".into(), permissions(st.runtime.get(id).map(String::as_str).unwrap_or("")));
    let (inv_id, inv_arc) = accounts_inventory_cached_with_id(st.settings.get("accounts.inventory").map(String::as_str).unwrap_or(""));
    let inv_ref = inv_arc.as_deref();
    let (models, agents_id, agents_arc) = picker_agents_of_arc(models_text);
    // Resolve `account.thread.{id}.{provider}` and matching inventory profile ONCE (shared across catalog, allowance, and combo).
    let provider = t.provider.as_str();
    kbuf.clear();
    kbuf.push_str("account.thread.");
    kbuf.push_str(id);
    kbuf.push('.');
    kbuf.push_str(provider);
    let thread_bound = parse_bound_id(st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("")).into_owned();
    let profiles_arr = inv_ref.and_then(|v| v["profiles"].as_array());
    let thread_profile: Option<&Value> = if thread_bound.is_empty() {
        None
    } else {
        profiles_arr.and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(thread_bound.as_str())))
    };
    let (mine_arc, catalog_inv_id, catalog_bound): (Option<Arc<Value>>, u64, String) = if let Some(info) = models.as_deref() {
        if matches!(provider, "claude" | "codex") {
            if !thread_bound.is_empty() {
                match thread_profile
                    .filter(|p| p["provider"] == provider)
                    .and_then(|pr| info_with_catalog_cached(agents_id, inv_id, info, provider, &thread_bound, pr))
                {
                    Some(arc) => (Some(arc), inv_id, thread_bound.clone()),
                    None => (None, 0, String::new()),
                }
            } else {
                let dflt_b = parse_bound_id(get_k(&mut kbuf, "account.default.", provider));
                if dflt_b.is_empty() {
                    (None, 0, String::new())
                } else {
                    match profiles_arr
                        .and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(dflt_b.as_ref()) && p["provider"] == provider))
                        .and_then(|pr| info_with_catalog_cached(agents_id, inv_id, info, provider, dflt_b.as_ref(), pr))
                    {
                        Some(arc) => (Some(arc), inv_id, dflt_b.into_owned()),
                        None => (None, 0, String::new()),
                    }
                }
            }
        } else {
            (None, 0, String::new())
        }
    } else {
        (None, 0, String::new())
    };
    let mine_ref = mine_arc.as_deref().or_else(|| models.as_deref());
    let model = crate::settings::models::sanitize_model(provider, &t.model, mine_ref);
    let effort_s = get_k(&mut kbuf, "effort.", id).to_string();
    let usage_s = get_k(&mut kbuf, "usage.", id).to_string();
    let speed_want = get_k(&mut kbuf, "speed.", id).to_string();
    m.insert("picker".into(), picker_cached(st, agents_id, catalog_inv_id, provider, &catalog_bound, &model, &effort_s, &usage_s, &speed_want, mine_ref));
    let out_agents = if defer_picker_agents {
        m.insert("pickerAgents".into(), Value::Null);
        Some((agents_id, agents_arc))
    } else {
        m.insert("pickerAgents".into(), (*agents_arc).clone());
        None
    };
    m.insert("claude".into(), json!(provider == "claude"));
    // "Plan first, this turn only" set (commands/plan.rs thread.planonce): the picker's toggle is on until the turn it was set for ends
    m.insert("planOnce".into(), json!(!get_k(&mut kbuf, "plan.once.", id).is_empty()));
    m.insert("planMode".into(), plan_mode(st, id));
    // Single allowance & account resolution without cloning `p["allowance"]` or re-scanning `inv["profiles"]`.
    let owned_default_allow: Option<Arc<Value>>;
    let (allow_ref, assume_provider_ok): (&Value, bool) = if thread_bound.is_empty() {
        owned_default_allow = allowance_json_cached(get_k(&mut kbuf, "allowance.", provider));
        (owned_default_allow.as_deref().unwrap_or(&Value::Null), false)
    } else if let Some(pr) = thread_profile {
        let a = &pr["allowance"];
        if a.is_object() { (a, true) } else { (a, false) }
    } else {
        (&Value::Null, false)
    };
    let limit = limiting_allowance(allow_ref, provider, &model, now_s, assume_provider_ok);
    m.insert("allowance".into(), json!(allowance_label(limit)));
    // Combo uses `models` (base models info) for sanitize_model + speed, matching `combo_of_with_info(st, id, now_s, models.as_deref(), ...)`.
    let models_obj = models.as_deref().filter(|v| v.is_object());
    let combo_model = if mine_arc.is_none() { model.clone() } else { crate::settings::models::sanitize_model(provider, &t.model, models_obj) };
    let combo_limit = if combo_model == model {
        limit
    } else {
        limiting_allowance(allow_ref, provider, &combo_model, now_s, assume_provider_ok)
    };
    let short = |s: &str| s.split('@').next().unwrap_or("").to_string();
    let acct: (String, String, bool) = if thread_bound.is_empty() {
        let e = allow_ref["email"].as_str().unwrap_or("");
        (if e.is_empty() { "default".into() } else { short(e) }, e.to_string(), false)
    } else {
        let p = thread_profile.unwrap_or(&Value::Null);
        let (label, email) = (p["label"].as_str().unwrap_or(""), p["identity"]["email"].as_str().unwrap_or(""));
        let name = if label.is_empty() { short(email) } else if label.contains('@') { short(label) } else { label.to_string() };
        (if name.is_empty() { "account".into() } else { name }, email.to_string(), true)
    };
    let speed = if speed_want.is_empty() { "" } else { match models_obj { Some(i) => crate::agents::speed::effective(i, provider, &combo_model, &speed_want), None => "" } };
    let owned_zone;
    let zone_ref = match zone {
        Some(z) => z,
        None => { owned_zone = super::thread::person_zone(st).unwrap_or_else(super::tz::Rule::utc); &owned_zone }
    };
    m.insert("combo".into(), combo_inner(allow_ref, provider, &combo_model, &effort_s, speed, (&acct.0, &acct.1, acct.2), zone_ref, now_s, combo_limit, assume_provider_ok));
    Some((m, out_agents))
}

/// Thread Plan Mode snapshot (`present::keys::plan_mode`): driven from state, open asks, and settings across five phases.
pub fn plan_mode(st: &State, id: &str) -> Value {
    let Some(t) = st.threads.get(id) else { return Value::Null };
    let pending = st.ask_data.iter().any(|(_, th, k, _, _, _)| th == id && k == "plan");
    if t.provider != "claude" && !pending { return Value::Null }
    let interaction = st.interaction.get(id).map(String::as_str).unwrap_or("default");
    let once = !st.settings.get(&format!("plan.once.{id}")).map_or(true, String::is_empty);
    let exec = !st.settings.get(&format!("plan.executing.{id}")).map_or(true, String::is_empty);
    let running = matches!(t.turn, crate::state::Turn::Running);
    let phase = if pending { "pending" }
        else if interaction == "plan" { if running { "planning" } else { "armed" } }
        else if exec && running { "executing" }
        else { "off" };
    let scope = if interaction == "plan" { if once { "once" } else { "always" } } else { "off" };
    let label = match phase {
        "pending" => "Plan awaiting review",
        "executing" => "Building plan",
        "planning" => "Planning",
        "armed" => if once { "Plan (1 turn)" } else { "Plan" },
        _ => "",
    };
    json!({"phase": phase, "interaction": interaction, "once": once, "scope": scope, "label": label, "pending": pending, "executing": phase == "executing"})
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Nov 16: a thread that handed most of its work to tasks showed only its own spend; its chip counts its tasks' threads (and theirs) too
    #[test] fn a_threads_spend_counts_the_tasks_it_delegated() {
        let mut st = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Lead","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"Task","at":2}"#, r#"{"$":"ThreadCreated","id":"t3","project":"p1","title":"Sub-task","at":3}"#,
            r#"{"$":"TaskDelegated","task":"k1","parent":"t1","child":"t2","depth":1,"provider":"claude","model":"","at":2}"#,
            r#"{"$":"TaskDelegated","task":"k2","parent":"t2","child":"t3","depth":2,"provider":"claude","model":"","at":3}"#] { st.apply_line(l); }
        for (k, v) in [("tok.t.t1", "1/1000/0/0/1000/0/1000000000/1/1"), ("tok.t.t2", "2/3000/0/0/1000/0/2000000000/2/2"), ("tok.t.t3", "1/500/0/0/500/0/500000000/1/1")] { st.settings.insert(k.into(), v.into()); }
        assert_eq!(task_tree(&st, "t1"), ["t2", "t3"]); assert!(task_tree(&st, "t3").is_empty());
        assert_eq!(tok_chip(&st, "t1"), "7k tok · $3.50", "its own 2k tokens and $1.00, and its tasks'");
        assert_eq!(tok_chip(&st, "t2"), "5k tok · $2.50");
    }
    /// Dec 9: a project's page counts every thread of it from the log's turns: subthreads, tasks and deleted threads, never another project's
    #[test] fn a_projects_spend_counts_every_thread_of_it() {
        let mut st = State::new();
        let use_of = |t: &str, k: &str, p: &str, m: &str, i: u64, o: u64, c: u64, kn: &str| format!(r#"{{"$":"TurnUsage","thread":"{t}","provider":"{p}","model":"{m}","key":"{k}","input":{i},"cread":0,"cwrite":0,"output":{o},"reasoning":0,"cost":{c},"known":"{kn}","at":10}}"#);
        let mut ls: Vec<String> = [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ProjectCreated","id":"p2","title":"Q","folder":"/q","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Lead","at":1}"#, r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"Sub","at":2}"#,
            r#"{"$":"ThreadCreated","id":"t3","project":"p1","title":"Gone","at":3}"#, r#"{"$":"ThreadCreated","id":"t4","project":"p2","title":"Other","at":4}"#,
            r#"{"$":"ThreadParentSet","id":"t2","parent":"t1","at":2}"#].map(String::from).to_vec();
        ls.extend([use_of("t1", "a", "claude", "claude-opus-5-5", 1000, 1000, 1_000_000_000, "irwotc"), use_of("t2", "b", "claude", "claude-opus-5-5", 3000, 1000, 2_000_000_000, "irwotc"),
            use_of("t3", "c", "claude", "claude-opus-5-5", 500, 500, 500_000_000, "irwotc"), use_of("t4", "d", "claude", "claude-opus-5-5", 9000, 9000, 9_000_000_000, "irwotc")]);
        ls.push(r#"{"$":"ThreadDeleted","id":"t3","at":20}"#.into());
        for l in &ls { st.apply_line(l); }
        let v = project_usage(&st, "p1");
        assert_eq!((v["chip"].as_str(), v["complete"].as_bool()), (Some("7k tok · $3.50"), Some(true)), "{v}");
        assert_eq!(v["tip"], "7,000 tokens · 3 turns · 3 threads");
        assert_eq!(project_usage(&st, "p2")["chip"], "18k tok · $9.00"); assert!(project_usage(&st, "").is_null());
    }
    /// Dec 5: subthreads (ThreadParentSet, no TaskDelegated) count in their lead's spend too, theirs included; a detached one (empty parent) does not
    #[test] fn a_threads_spend_counts_its_subthreads() {
        let mut st = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Lead","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"Sub","at":2}"#, r#"{"$":"ThreadCreated","id":"t3","project":"p1","title":"Sub-sub","at":3}"#,
            r#"{"$":"ThreadCreated","id":"t4","project":"p1","title":"Detached","at":4}"#,
            r#"{"$":"ThreadParentSet","id":"t2","parent":"t1","at":2}"#, r#"{"$":"ThreadParentSet","id":"t3","parent":"t2","at":3}"#,
            r#"{"$":"ThreadParentSet","id":"t4","parent":"t1","at":4}"#, r#"{"$":"ThreadParentSet","id":"t4","parent":"","at":5}"#] { st.apply_line(l); }
        for (k, v) in [("tok.t.t1", "1/1000/0/0/1000/0/1000000000/1/1"), ("tok.t.t2", "2/3000/0/0/1000/0/2000000000/2/2"), ("tok.t.t3", "1/500/0/0/500/0/500000000/1/1"), ("tok.t.t4", "1/500/0/0/500/0/9000000000/1/1")] { st.settings.insert(k.into(), v.into()); }
        assert_eq!(task_tree(&st, "t1"), ["t2", "t3"]);
        assert_eq!(tok_chip(&st, "t1"), "7k tok · $3.50", "its own spend and its subthreads', not the detached one's");
    }
    #[test] fn allowance_is_the_least_remaining_window_and_never_invented() {
        let snap = json!({"provider":"claude","windows":[{"scope":"shared","shared":true,"used_permille":280},{"scope":"shared","shared":true,"used_permille":420},{"scope":"opus","shared":true,"used_permille":900}]});
        assert_eq!(allowance_text(&snap, "claude", "claude-sonnet-5-5", 100), "58% left · shared");
        assert_eq!(allowance_text(&snap, "claude", "claude-opus-5-5", 100), "10% left · shared");
        assert_eq!(allowance_text(&Value::Null, "claude", "", 100), "");
        assert_eq!(allowance_text(&json!({"windows":[{"scope":"shared","used_permille":null}]}), "claude", "", 100), "");
        assert_eq!(allowance_text(&json!({"windows":[{"scope":"shared","used_permille":100,"resets_at":50}]}), "claude", "", 100), "", "a passed reset is no current reading");
        assert_eq!(allowance_text(&snap, "grok", "", 100), "", "another provider's reading is not this one's");
        // a provider without accounts reads its own (provider_usage.rs): Antigravity's windows bind their model family
        let agy = json!({"provider":"antigravity","windows":[{"scope":"five_hour_gemini","models":["gemini"],"used_percent":10.0},{"scope":"five_hour_claude_gpt","models":["claude","gpt"],"used_percent":100.0,"resets_at":500}]});
        assert_eq!(allowance_text(&agy, "antigravity", "gemini-4-neon", 100), "90% left · shared");
        assert_eq!(allowance_text(&agy, "antigravity", "claude-opus-5-5-high", 100), "0% left · shared");
        assert_eq!(allowance_text(&json!({"provider":"grok","windows":[{"scope":"seven_day","used_percent":19.0,"resets_at":500}]}), "grok", "grok-4.7", 100), "81% left · shared");
    }
    #[test]
    fn chip_reset_never_borrows_another_windows_time() {
        let utc = super::super::tz::Rule::utc();
        for reset in [Value::Null, json!(0), json!("unknown")] {
            let snap = json!({"windows":[{"used_percent":90,"resets_at":reset},{"used_percent":90,"resets_at":500}]});
            let c = combo(&snap, "codex", "", "", "", ("default", "", false), &utc, 100);
            assert_eq!(c["short"], "default · 10%");
            assert!(c["resets_at"].is_null());
        }
        let snap = json!({"windows":[{"used_percent":90,"resets_at":100},{"used_percent":40,"resets_at":500}]});
        let c = combo(&snap, "codex", "", "", "", ("default", "", false), &utc, 100);
        assert_eq!(c["left"], 60);
        assert_eq!(c["resets_at"], 500);
        let expired = combo(&snap, "codex", "", "", "", ("default", "", false), &utc, 500);
        assert_eq!(expired["short"], "default");
        assert!(expired["resets_at"].is_null());
    }

    #[test] fn a_models_short_name_is_its_family_and_version() {
        for (id, want) in [("", "default"), ("claude-opus-5-5", "Opus 5.5"), ("opus", "Opus"), ("sonnet", "Sonnet"), ("claude-sonnet-4-5-20250929", "Sonnet 4.5"), ("claude-fable-5-1", "Fable 5.1"), ("opus[1m]", "Opus (1M)"), ("claude-fable-5-2[1m]", "Fable 5.2 (1M)"), ("gpt-5.1-codex", "gpt-5.1-codex"), ("claude-mystery-1", "claude-mystery-1")] {
            assert_eq!(model_short(id), want, "{id}")
        }
    }
    /// The recorded reading of a saved Max account (64% of the week used, nothing in the 5-hour window, a Fable weekly limit, extra usage off).
    fn reading() -> Value { json!({"provider":"claude","state":"ok","source":"claude-oauth-usage","windows":[
        {"scope":"shared","label":"Weekly","used_percent":64.0,"resets_at":1_794_416_400u64},
        {"scope":"seven_day_fable","label":"Fable weekly","model":"fable","used_percent":0.0,"resets_at":1_794_416_400u64}],
        "extra":{"enabled":false,"used":"$0.00","limit":"$50.00","percent":0.0,"reason":"out_of_credits"}}) }
    #[test] fn the_one_chip_says_model_effort_account_and_the_binding_limit_at_every_width() {
        let now = 1_794_175_561; let utc = super::super::tz::Rule::utc();
        let c = combo(&reading(), "claude", "claude-opus-5-5", "", "", ("alex", "alex@example.net", true), &utc, now);
        assert_eq!((c["full"].as_str().unwrap(), c["mid"].as_str().unwrap(), c["short"].as_str().unwrap()), ("Opus 5.5 · auto · alex · 36% left", "Opus 5.5 · alex · 36%", "Opus 5.5 · 36%"));
        assert_eq!((c["left"].clone(), c["tone"].clone()), (json!(36), json!("")));
        assert_eq!(c["windows"][0], json!({"label":"Weekly","left":36,"tone":"","applies":true,"resets_at":1_794_416_400u64,"resets":"Wed 11 Nov 17:00"}));
        assert_eq!((c["windows"][1]["label"].clone(), c["windows"][1]["applies"].clone()), (json!("Fable weekly"), json!(false)), "Fable's own limit does not bind Opus");
        assert_eq!(c["extra"], "Extra usage $0.00 of $50.00 · off (out of credits)");
        assert_eq!(c["tip"], "alex@example.net (saved account)\nWeekly  36% left · resets Wed 11 Nov 17:00\nFable weekly  100% left · resets Wed 11 Nov 17:00\nExtra usage $0.00 of $50.00 · off (out of credits)");
        // a Fable thread is bound by the fuller of the two; low and out read in their colours
        let mut r = reading(); r["windows"][1]["used_percent"] = json!(95.5);
        let f = combo(&r, "claude", "claude-fable-5-1", "high", "", ("default", "", false), &utc, now);
        assert_eq!((f["full"].as_str().unwrap(), f["tone"].as_str().unwrap()), ("Fable 5.1 · high · default · 4% left", "bad"));
        assert_eq!((tone(Some(24)), tone(Some(25)), tone(Some(0)), tone(None)), ("warn", "", "bad", ""));
        // no reading: no number is made up, and the tip says why
        let n = combo(&json!({"provider":"claude","state":"unavailable","windows":[],"reason":"Claude is limiting usage reads right now (429); the last reading stays."}), "claude", "", "", "", ("work", "w@x.com", true), &utc, now);
        assert_eq!((n["full"].as_str().unwrap(), n["short"].as_str().unwrap(), n["left"].clone()), ("default · auto · work", "default", Value::Null));
        assert!(n["tip"].as_str().unwrap().ends_with("(429); the last reading stays."));
        // an agent with no accounts: model and effort only
        let g = combo(&Value::Null, "grok", "grok-4", "low", "", ("default", "", false), &utc, now);
        assert_eq!((g["full"].as_str().unwrap(), g["account"].as_str().unwrap(), g["tip"].as_str().unwrap()), ("grok-4 · low", "", ""));
    }
    #[test] fn a_thread_reads_its_bound_accounts_numbers_or_the_cli_logins() {
        let mut st = State::new();
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-5-5","at":1}));
        let inv = json!({"version":1,"revision":1,"profiles":[{"id":"k","provider":"claude","label":"alex@example.net","epoch":2,"state":"connected","identity":{"email":"alex@example.net"},"allowance":{"state":"ok","windows":[{"scope":"seven_day","label":"Weekly","used_percent":64.0}]}},
            {"id":"w","provider":"claude","label":"Work","epoch":1,"state":"expired","identity":{"email":"w@x.com"},"allowance":null}]});
        for (k, v) in [("accounts.inventory", inv.to_string()), ("allowance.claude", json!({"provider":"claude","state":"ok","email":"me@home.org","windows":[{"scope":"five_hour","used_percent":10.0},{"scope":"seven_day","used_percent":37.0}]}).to_string())] {
            st.apply(&json!({"$":"SettingSet","key":k,"value":v,"at":2}));
        }
        let c = combo_of(&st, "t1", 100); assert_eq!(c["full"], "Opus 5.5 · auto · me · 63% left", "the CLI's own login: its email's name");
        st.apply(&json!({"$":"SettingSet","key":"account.thread.t1.claude","value":"{\"id\":\"k\",\"epoch\":2}","at":3}));
        let c = combo_of(&st, "t1", 100); assert_eq!(c["full"], "Opus 5.5 · auto · alex · 36% left"); assert_eq!(c["email"], "alex@example.net");
        let a = account_sections(&st, "t1", 100);
        assert_eq!(a[0]["choices"], json!([{"label":"Default (CLI login) · 63% left","value":"","on":false,"ok":true,"why":""},{"label":"alex@example.net · 36% left","value":"k\u{1f}2","on":true,"ok":true,"why":""},
            {"label":"Work","value":"w\u{1f}1","on":false,"ok":false,"why":"Sign-in expired. Sign in again in Settings, Accounts."}]));
        assert_eq!((a[1]["title"].clone(), a[1]["choices"][0]["label"].clone(), a[1]["choices"][0]["ok"].clone()), (json!("Usage"), json!("Weekly  36% left"), json!(false)));
        st.apply(&json!({"$":"SettingSet","key":"account.thread.t1.claude","value":"{\"id\":\"k\",\"epoch\":1}","at":4}));
        let stale = account_sections(&st, "t1", 100);
        let pick = &stale[0]["choices"][1];
        assert_eq!((pick["on"].as_bool(), pick["ok"].as_bool(), pick["value"].as_str()), (Some(false), Some(true), Some("k\u{1f}2")));
        st.apply(&json!({"$":"ThreadCreated","id":"t2","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"grok","model":"","at":1})); assert!(account_sections(&st, "t2", 100).is_empty());
    }
    #[test] fn claude_five_hour_live_cli_and_stream_windows_keep_5_hour_label() {
        let mut st = State::new();
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-5-5","at":1}));
        let live = json!({
            "provider": "claude",
            "source": "Claude stream",
            "state": "ok",
            "email": "me@home.org",
            "windows": [
                {"name": "5 h", "scope": "shared", "shared": true, "duration_minutes": 300, "used_permille": 100, "resets_at": 500},
                {"name": "7 d", "scope": "shared", "shared": true, "duration_minutes": 10080, "used_permille": 370, "resets_at": 5000}
            ]
        });
        st.apply(&json!({"$":"SettingSet","key":"allowance.claude","value":live.to_string(),"at":2}));
        let c = combo_of(&st, "t1", 100);
        assert_eq!(c["windows"][0]["label"], "5-hour");
        assert_eq!(c["windows"][0]["left"], 90);
        assert_eq!(c["windows"][1]["label"], "Weekly");
        assert_eq!(c["windows"][1]["left"], 63);
        assert_eq!(c["resets_at"], 5000);
        let tip = c["tip"].as_str().unwrap();
        assert!(tip.contains("5-hour  90% left"), "{tip}");
        assert!(tip.contains("Weekly  63% left"), "{tip}");
        assert_eq!(ComboCache::new(&st, 100).combo_for(&st, "t1"), c);

        // Saved profile passive stream (`observe` sets scope "five_hour" with no label/duration) and float window_minutes.
        let inv = json!({"version":1,"revision":1,"profiles":[
            {"id":"k","provider":"claude","label":"alex@example.net","epoch":2,"state":"connected","identity":{"email":"alex@example.net"},
             "allowance":{"state":"ok","windows":[
                 {"scope":"five_hour","used_percent":20.0},
                 {"scope":"shared","window_minutes":300.0,"used_percent":15.0},
                 {"scope":"seven_day_opus","used_percent":90.0}
             ]}}
        ]});
        st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv.to_string(),"at":3}));
        st.apply(&json!({"$":"SettingSet","key":"account.thread.t1.claude","value":"{\"id\":\"k\",\"epoch\":2}","at":4}));
        let bound = combo_of(&st, "t1", 100);
        assert_eq!(bound["windows"][0]["label"], "5-hour");
        assert_eq!(bound["windows"][1]["label"], "5-hour");
        assert_eq!(bound["windows"][2]["label"], "Opus weekly");
        assert_eq!(bound["windows"][2]["applies"], true);
        assert_eq!(bound["full"], "Opus 5.5 · auto · alex · 10% left");
        let a = account_sections(&st, "t1", 100);
        assert_eq!(a[1]["choices"][0]["label"], "5-hour  80% left");

        // `seven_day_opus` does not bind a Sonnet thread when `profile_allowance` preserves the scope.
        st.apply(&json!({"$":"ThreadCreated","id":"t3","project":"p","title":"T3","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":5}));
        st.apply(&json!({"$":"SettingSet","key":"account.thread.t3.claude","value":"{\"id\":\"k\",\"epoch\":2}","at":6}));
        let sonnet = combo_of(&st, "t3", 100);
        assert_eq!(sonnet["windows"][2]["applies"], false);
        assert_eq!(sonnet["full"], "Sonnet 4.5 · auto · alex · 80% left");
    }
    #[test] fn omp_sub_provider_windows_do_not_bleed_into_local_or_other_provider_models() {
        let now = 1_794_175_561;
        let utc = super::super::tz::Rule::utc();
        // Includes legacy stored `omp-usage` windows (only `<provider>/<id>` scope) and explicit `provider` windows.
        let snap = json!({
            "provider": "omp",
            "state": "ok",
            "source": "omp-usage",
            "windows": [
                {"scope": "zai/zai:credits:5h", "label": "zai 5 Hours", "used_percent": 100.0, "resets_at": now + 3600},
                {"scope": "zai/zai:credits:weekly", "label": "zai Weekly", "used_percent": 45.0, "resets_at": now + 86400},
                {"scope": "anthropic/5h", "provider": "anthropic", "label": "anthropic 5-hour", "used_percent": 20.0, "resets_at": now + 3600},
                {"scope": "anthropic/7d-opus", "provider": "anthropic", "label": "anthropic weekly", "used_percent": 75.0, "models": ["claude-opus"], "resets_at": now + 86400}
            ]
        });

        // Local/LAN OpenAI-compatible model under omp must show neither red 0% nor z.ai tooltip windows.
        assert_eq!(allowance_text(&snap, "omp", "local/qwen4-35b-a3b", now), "");
        let local = combo(&snap, "omp", "local/qwen4-35b-a3b", "", "", ("default", "", false), &utc, now);
        assert_eq!(local["left"], Value::Null);
        assert_eq!(local["tone"], "");
        assert_eq!(local["full"], "local/qwen4-35b-a3b · auto");
        assert_eq!(local["windows"], json!([]));
        assert_eq!(local["tip"], "");

        // Bare or unset model on omp also does not inherit unrelated upstream provider windows.
        assert_eq!(allowance_text(&snap, "omp", "", now), "");
        assert_eq!(allowance_text(&snap, "omp", "qwen4-35b-a3b", now), "");

        assert_eq!(allowance_text(&snap, "omp", "claude-opus", now), "");

        // A model on zai DOES receive zai's windows (and not anthropic's).
        assert_eq!(allowance_text(&snap, "omp", "zai/glm-4.5", now), "0% left · shared");
        let zai = combo(&snap, "omp", "zai/glm-4.5", "", "", ("default", "", false), &utc, now);
        assert_eq!(zai["left"], json!(0));
        assert_eq!(zai["tone"], "bad");
        assert_eq!(zai["windows"].as_array().unwrap().len(), 2);
        assert!(zai["tip"].as_str().unwrap().contains("zai 5 Hours"));
        assert!(!zai["tip"].as_str().unwrap().contains("anthropic"));

        // A model on anthropic receives only matching anthropic windows.
        let anth_opus = combo(&snap, "omp", "anthropic/claude-opus-4-6", "", "", ("default", "", false), &utc, now);
        assert_eq!(anth_opus["left"], json!(25));
        assert_eq!(anth_opus["windows"].as_array().unwrap().len(), 2);
        let anth_sonnet = combo(&snap, "omp", "anthropic/claude-sonnet-4-6", "", "", ("default", "", false), &utc, now);
        assert_eq!(anth_sonnet["left"], json!(80));
        assert_eq!(anth_sonnet["windows"].as_array().unwrap().len(), 1);
    }
    /// a choice list without the fields the helper did not have (`note`, `efforts`)
    fn strip(v: &Value) -> Value { Value::Array(v.as_array().unwrap().iter().map(|c| json!({"label":c["label"],"value":c["value"],"on":c["on"]})).collect()) }
    fn fx() -> Value { serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-variants.json"))).unwrap() }
    const T: &str = "t1700000003-8";
    /// every variant the helper was dumped for: a key not in a variant's diff is the base thread's (the helper's own dump of it)
    #[test] fn each_variants_state_keys_are_the_helpers() {
        let v = fx(); let log = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl"));
        let pair: Value = serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-pair.json"))).unwrap();
        let base = &pair["out"]["shown"]["thread"];
        let mut checked = 0;
        for (name, x) in v.as_object().unwrap() {
            if x["thread"].is_null() && x.get("diff").is_none() { continue }
            let mut st = State::new(); for l in log.lines() { st.apply_line(l); }
            for e in x["extra"].as_array().unwrap() { st.apply(e); }
            let Some(got) = keys(&st, T, 1_700_100_000, "", None) else { panic!("{name} should be computed"); };
            let diff = x["diff"].as_object().unwrap();
            for k in ["state", "tools", "menu", "working", "phase", "claude", "permissions"] { assert_eq!(Some(&got[k]), diff.get(k).or(base.get(k)), "{name}: {k}"); }
            // the picker is the helper's, plus what 0.14's web picker drew beside it (the chip, each agent's product and state)
            let want = diff.get("picker").or(base.get("picker")).unwrap();
            assert_eq!(got["picker"]["label"], want["label"], "{name}: picker.label");
            for k in ["models", "efforts"] { assert_eq!(strip(&got["picker"][k]), want[k], "{name}: picker.{k}"); }
            assert_eq!(got["picker"]["providers"].as_array().unwrap().iter().map(|p| json!({"label":p["label"],"value":p["value"],"on":p["on"]})).collect::<Vec<_>>(), want["providers"].as_array().unwrap().clone(), "{name}: picker.providers");
            checked += 1;
        }
        assert!(checked >= 14, "{checked}");
    }
    #[test] fn permission_modes_and_the_context_tail() {
        assert_eq!(permissions("approval-required")["current"], "Permissions: Approval required");
        assert_eq!(permissions("")["choices"][3]["on"], true);
        assert_eq!(usage_tail("claude", ""), ""); assert_eq!(usage_tail("codex", ""), " · ctx n/a");
        assert_eq!(usage_tail("claude", "45000/200000"), " · ctx 22% of 200k"); assert_eq!(usage_tail("claude", "900/0"), " · ctx 900");
        let p = picker("claude", "claude-opus-4", "high", "");
        let a = picker_agents(Some(&json!({"probed": true, "codex": ["gpt-6"], "about": {"codex": {"cli": "codex 1"}}})));
        assert_eq!(a["codex"]["models"].as_array().unwrap().iter().map(|m| m["value"].as_str().unwrap()).collect::<Vec<_>>(), ["", "gpt-6"], "the agent's default, then its models");
        assert_eq!(a["claude"]["efforts"][0]["value"], "", "auto first"); assert_eq!(a["grok"]["models"], json!([]), "an agent that is not installed lists nothing"); assert_eq!(a["grok"]["ok"], false);
        assert_eq!(picker_agents(None)["codex"]["models"].as_array().unwrap().len(), 1, "only the default before the hub has heard its models");
        assert_eq!(p["label"], "claude · claude-opus-4 · high"); assert_eq!(p["efforts"][3]["on"], true); assert_eq!(p["models"][0]["on"], false);
    }
    /// what a machine's CLIs reported (settings/models_probe.rs's shape): Claude with per-model efforts, Codex installed with labels, Grok not installed
    fn info() -> Value {
        json!({"probed": true, "claude": ["opus", "haiku"], "codex": ["gpt-6.1-sol", "gpt-6-luna"], "grok": [], "muse": [], "antigravity": [], "opencode": [], "pi": [], "omp": [],
            "about": {"claude": {"cli": "2.1", "labels": {"default": "Claude Code's own default", "opus": "Opus 5.5 · claude-opus-5-5", "haiku": "Haiku 4.5 · claude-haiku-4-5"}, "efforts": {"default": ["low", "high"], "opus": ["low", "high"], "haiku": []}},
                "codex": {"cli": "codex 1.2", "labels": {"default": "Codex's configured default", "gpt-6.1-sol": "GPT-6.1-Sol · Latest workhorse"}, "efforts": {"gpt-6.1-sol": ["low", "medium", "high", "xhigh", "max", "ultra"]}},
                "grok": {"cli": "", "labels": {}}, "opencode": {"cli": "1.0 · lists no models", "error": "lists no models: sign in with `opencode auth login`", "labels": {}}}})
    }
    #[test] fn every_agent_lists_its_models_in_a_bot_chat_with_the_info_and_default_only_without() {
        let mut m = info();
        for p in ["claude", "codex", "grok", "opencode", "muse", "antigravity", "pi", "omp"] { if !m[p].is_array() { m[p] = json!(["m1", "m2"]) } }
        for (p, _) in AGENTS {
            let with = picker_with(p, "", "", "", Some(&m));
            let n = m[*p].as_array().map_or(0, |a| a.iter().filter(|x| x.as_str().map_or(false, |s| !s.is_empty() && s != "default")).count());
            assert_eq!(with["models"].as_array().unwrap().len(), 1 + n, "{p}: default and its real models");
            assert_eq!(picker_with(p, "", "", "", None)["models"].as_array().unwrap().len(), 1, "{p}: no info is the bare default (the bug)");
            let a = picker_agents(Some(&m)); assert_eq!(a[*p]["models"].as_array().map_or(0, Vec::len) > 1 || n == 0 || a[*p]["ok"] == false, true, "{p}: agents list");
        }
    }
    #[test] fn an_accounts_catalog_lays_over_the_detected_list() {
        let info = json!({"claude":["fable","opus"],"about":{"claude":{"cli":"2","labels":{"default":"d","fable":"Fable 5.1"},"efforts":{"fable":["low"]}}}});
        let cat = vec![json!({"id":"default","label":"Default"}), json!({"id":"claude-fable-5-1[1m]","label":"Fable 5.1","efforts":["low","high"]}), json!({"id":"claude-fable-5-2[1m]","label":"Fable 5.2","efforts":["low","high"]})];
        let m = with_catalog(&info, "claude", &cat);
        assert_eq!(m["claude"], json!(["claude-fable-5-1[1m]","claude-fable-5-2[1m]"]));
        let p = picker_with("claude", "claude-fable-5-2[1m]", "high", "", Some(&m));
        assert!(p["models"].as_array().unwrap().iter().any(|c| c["value"] == "claude-fable-5-2[1m]" && c["note"] == "Fable 5.2"));
        assert_eq!(model_efforts(Some(&m), "claude", "claude-fable-5-2[1m]"), ["", "low", "high"]);
        assert_eq!(with_catalog(&info, "claude", &[]), info, "no catalog: the detected list");
    }
    #[test] fn the_picker_lists_each_agents_models_with_labels_and_the_efforts_its_model_takes() {
        let m = info();
        let p = picker_with("claude", "opus", "high", "", Some(&m));
        assert_eq!(p["models"].as_array().unwrap().iter().map(|c| (c["label"].as_str().unwrap(), c["note"].as_str().unwrap(), c["on"].as_bool().unwrap())).collect::<Vec<_>>(),
            [("default", "Claude Code's own default", false), ("opus", "Opus 5.5 · claude-opus-5-5", true), ("haiku", "Haiku 4.5 · claude-haiku-4-5", false)]);
        assert_eq!(p["efforts"].as_array().unwrap().iter().map(|c| c["value"].as_str().unwrap()).collect::<Vec<_>>(), ["", "low", "high"], "the model's own levels, auto first");
        assert_eq!(p["models"][2]["efforts"], json!([]), "a model that takes no effort says so"); assert!(p["models"][1].get("efforts").is_none(), "the same as the default's: not repeated");
        assert_eq!(p["chip"], "claude / opus / high"); assert_eq!(p["provider"], "claude");
        assert_eq!(picker_with("claude", "haiku", "", "", Some(&m))["chip"], "claude / haiku", "no effort for a model that takes none"); assert_eq!(picker_with("claude", "haiku", "", "", Some(&m))["efforts"], json!([]));
    }
    #[test] fn the_picker_carries_the_speed_dial_for_a_model_with_a_fast_mode_only() {
        let mut m = info(); m["about"]["codex"]["speeds"] = json!({"gpt-6.1-sol": ["fast", "ultrafast"]});
        let p = with_speed(picker_with("claude", "opus", "high", "", Some(&m)), Some(&m), "claude", "opus", "fast");
        assert_eq!(p["speeds"].as_array().unwrap().iter().map(|d| (d["value"].as_str().unwrap(), d["on"] == true)).collect::<Vec<_>>(), [("", false), ("fast", true)]);
        assert_eq!(p["speeds"][1]["cost"], "×2 cost"); assert_eq!(p["chip"], "claude / opus / high / Fast");
        let h = with_speed(picker_with("claude", "haiku", "", "", Some(&m)), Some(&m), "claude", "haiku", "fast");
        assert_eq!(h["speeds"], json!([]), "Normal only: no dial"); assert_eq!(h["chip"], "claude / haiku", "a speed the model does not take is not claimed");
        // every model row says its own detents, so the desktop's cursor turns the dial for a model before it is chosen
        let rows = model_choices(&m, "codex", ""); let sol = rows.as_array().unwrap().iter().find(|r| r["value"] == "gpt-6.1-sol").unwrap();
        assert_eq!(sol["speeds"].as_array().unwrap().len(), 3); assert_eq!(sol["speeds"][2]["label"], "UltraFast");
        assert!(picker_agents(Some(&m))["claude"]["speeds"].as_array().unwrap().is_empty(), "Claude's default (no alias known) is Normal only");
        // the chip says the speed at every width
        let utc = super::super::tz::Rule::utc();
        let c = combo(&Value::Null, "codex", "gpt-6.1-sol", "high", "ultrafast", ("default", "", false), &utc, 0);
        assert_eq!((c["full"].as_str().unwrap(), c["short"].as_str().unwrap(), c["speed"].as_str().unwrap()), ("gpt-6.1-sol · high · UltraFast · default", "gpt-6.1-sol · UltraFast", "ultrafast"));
    }
    #[test] fn each_agent_state_shows_in_the_agent_column() {
        let m = info(); let p = picker_with("codex", "gpt-6.1-sol", "xhigh", "", Some(&m));
        let row = |n: &str| p["providers"].as_array().unwrap().iter().find(|r| r["label"] == n).unwrap().clone();
        assert_eq!((row("codex")["on"].clone(), row("codex")["ok"].clone(), row("codex")["note"].clone()), (json!(true), json!(true), json!("Codex CLI")), "installed: what it is");
        assert_eq!((row("grok")["ok"].clone(), row("grok")["note"].clone()), (json!(false), json!("not installed")), "short beside its name; the model column says the rest");
        assert_eq!(row("antigravity")["note"], "not installed"); assert_eq!(picker_agents(Some(&m))["antigravity"]["why"], "not installed: install Google's Antigravity CLI (agy), or Settings > Agents installs it"); assert_eq!(row("claude")["ok"], true);
        assert_eq!(row("opencode")["ok"], true, "installed though it lists nothing: Settings says why");
        let mut unasked = m.clone(); unasked["probed"] = json!(false); assert_eq!(agent_ok(Some(&unasked), "grok"), (true, String::new()), "before the CLIs are asked nothing is missing");
        assert_eq!(p["efforts"].as_array().unwrap().iter().map(|c| c["value"].as_str().unwrap()).collect::<Vec<_>>(), ["", "low", "medium", "high", "xhigh", "max", "ultra"], "all CLI-reported Codex levels are offered");
        assert_eq!(p["chip"], "codex / gpt-6.1-sol / xhigh"); assert_eq!(p["models"][1]["note"], "GPT-6.1-Sol · Latest workhorse");
        let mut mp = m.clone();
        mp["about"]["codex"]["efforts"]["gpt-6.1-sol"] = json!(["low", "high", "ultra", "persistent", "deep_think"]);
        mp["about"]["codex"]["effort_notes"] = json!({"gpt-6.1-sol": {"persistent": "Keep working on long-running tasks"}});
        let pp = picker_with("codex", "gpt-6.1-sol", "persistent", "", Some(&mp));
        assert_eq!(pp["efforts"].as_array().unwrap().iter().map(|c| c["value"].as_str().unwrap()).collect::<Vec<_>>(), ["", "low", "high", "ultra", "persistent", "deep_think"]);
        let persist = pp["efforts"].as_array().unwrap().iter().find(|c| c["value"] == "persistent").unwrap();
        assert_eq!(persist["on"], true); assert_eq!(persist["note"], "Keep working on long-running tasks");
        assert_eq!(picker_with("opencode", "", "", "", Some(&m))["chip"], "opencode / default", "an agent with no efforts");
        let a = picker_agents(Some(&m)); assert_eq!(a["opencode"]["why"], "lists no models: sign in with `opencode auth login`"); assert_eq!(a["codex"]["models"].as_array().unwrap().len(), 3);
        let (parsed, cached) = picker_agents_of(Some(&m.to_string())); assert_eq!(cached, a); assert!(parsed.is_some()); assert_eq!(picker_agents_of(Some(&m.to_string())).1, a, "made once per text");
    }
    #[test] fn the_model_menu_lists_the_providers_models_default_first_and_keeps_the_threads_own() {
        let ms = json!({"claude": ["fable", "opus"], "codex": []});
        let v = model_choices(&ms, "claude", "opus"); let l: Vec<(String, bool)> = v.as_array().unwrap().iter().map(|c| (c["value"].as_str().unwrap().to_string(), c["on"].as_bool().unwrap())).collect();
        assert_eq!(l, [("".to_string(), false), ("fable".to_string(), false), ("opus".to_string(), true)]);
        let v = model_choices(&ms, "codex", "gpt-x"); assert_eq!(v.as_array().unwrap().len(), 2); assert_eq!(v[1]["value"], "gpt-x");
        assert_eq!(model_choices(&ms, "grok", "")[0]["on"], true);
    }
    #[test] fn plan_mode_tracks_all_five_phases_and_only_shows_for_claude_or_open_plan() {
        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Claude","provider":"claude","model":"","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"Codex","provider":"codex","model":"","at":1}"#,
        ] { st.apply_line(l); }
        assert!(plan_mode(&st, "t2").is_null());
        assert_eq!(plan_mode(&st, "t1")["phase"], "off");

        st.apply_line(r#"{"$":"ModesSet","id":"t1","runtime":"full-access","interaction":"plan","model":"","at":2}"#);
        assert_eq!((plan_mode(&st, "t1")["phase"].as_str(), plan_mode(&st, "t1")["scope"].as_str(), plan_mode(&st, "t1")["label"].as_str()), (Some("armed"), Some("always"), Some("Plan")));

        st.apply_line(r#"{"$":"SettingSet","key":"plan.once.t1","value":"1","at":3}"#);
        assert_eq!((plan_mode(&st, "t1")["phase"].as_str(), plan_mode(&st, "t1")["scope"].as_str(), plan_mode(&st, "t1")["label"].as_str()), (Some("armed"), Some("once"), Some("Plan (1 turn)")));

        st.apply_line(r#"{"$":"TurnChanged","thread":"t1","state":"running","at":4}"#);
        assert_eq!((plan_mode(&st, "t1")["phase"].as_str(), plan_mode(&st, "t1")["label"].as_str()), (Some("planning"), Some("Planning")));

        st.apply_line(r#"{"$":"AskOpened","id":"q1","thread":"t1","kind":"plan","tool":"ExitPlanMode","detail":"1. step","options":"","at":5}"#);
        assert_eq!((plan_mode(&st, "t1")["phase"].as_str(), plan_mode(&st, "t1")["pending"].as_bool()), (Some("pending"), Some(true)));

        st.apply_line(r#"{"$":"AskClosed","id":"q1","answer":"implement","at":6}"#);
        st.apply_line(r#"{"$":"ModesSet","id":"t1","runtime":"full-access","interaction":"default","model":"","at":6}"#);
        st.apply_line(r#"{"$":"SettingSet","key":"plan.once.t1","value":"","at":6}"#);
        st.apply_line(r#"{"$":"SettingSet","key":"plan.executing.t1","value":"1","at":6}"#);
        assert_eq!((plan_mode(&st, "t1")["phase"].as_str(), plan_mode(&st, "t1")["executing"].as_bool()), (Some("executing"), Some(true)));

        st.apply_line(r#"{"$":"TurnChanged","thread":"t1","state":"idle","at":7}"#);
        assert_eq!(plan_mode(&st, "t1")["phase"], "off");
        assert!(!st.settings.contains_key("plan.executing.t1"));
    }
    #[test] fn keys_includes_normalized_picker_favorites_and_as_helper_strips_them() {
        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"T","provider":"claude","model":"opus","at":1}"#,
            r#"{"$":"SettingSet","key":"models.favorites","value":"[\"@Claude/opus\",\"codex/gpt-6\"]","at":2}"#,
        ] { st.apply_line(l); }
        let k = keys(&st, "t1", 10, "", None).unwrap();
        assert_eq!(k["picker"]["favorites"], json!(["claude/opus", "codex/gpt-6"]));
        assert!(as_helper(&k["picker"]).get("favorites").is_none());
    }
    #[test] fn chat_keys_menu_drops_diff_and_inserts_move_before_delete() {
        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/a","at":1}"#,
            r#"{"$":"ProjectCreated","id":"p2","title":"Beta","root":"/b","at":1}"#,
            r#"{"$":"ThreadCreated","id":"c1","project":"chats","title":"Chat","env":"local","worktree":"/chats/c1","provider":"claude","model":"","at":1}"#,
        ] { st.apply_line(l); }
        let k = keys(&st, "c1", 10, "", None).unwrap();
        let mn = k["menu"].as_array().unwrap();
        assert!(!mn.iter().any(|x| x["action"] == "diff"), "chat menu drops Diff");
        let mv_pos = mn.iter().position(|x| x["id"] == "move").expect("Move to project item");
        let del_pos = mn.iter().position(|x| x["action"] == "row-delete").expect("Delete item");
        assert_eq!(mv_pos + 1, del_pos, "Move to project inserted before Delete");
        assert_eq!(mn[mv_pos]["sub"][0]["value"], "c1\u{1f}p1");
        assert_eq!(mn[mv_pos]["sub"][1]["value"], "c1\u{1f}p2");
    }
    #[test] fn combo_cache_matches_combo_of_for_default_and_bound_accounts() {
        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Default","provider":"claude","model":"claude-opus-5-5","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"Bound","provider":"claude","model":"claude-sonnet-4-5","at":1}"#,
            r#"{"$":"SettingSet","key":"effort.t1","value":"high","at":2}"#,
            r#"{"$":"SettingSet","key":"allowance.claude","value":"{\"email\":\"alex@example.com\",\"windows\":[{\"scope\":\"five_hour\",\"used_permille\":250}]}","at":2}"#,
            r#"{"$":"SettingSet","key":"accounts.inventory","value":"{\"profiles\":[{\"id\":\"prof1\",\"provider\":\"claude\",\"label\":\"Work\",\"identity\":{\"email\":\"sam@example.com\"},\"allowance\":{\"windows\":[{\"scope\":\"seven_day\",\"used_permille\":400}]}}]}","at":2}"#,
            r#"{"$":"SettingSet","key":"account.thread.t2.claude","value":"{\"id\":\"prof1\"}","at":2}"#,
        ] { st.apply_line(l); }
        let mut cache = ComboCache::new(&st, 1_700_000_000);
        for id in ["t1", "t2"] {
            assert_eq!(cache.combo_for(&st, id), combo_of(&st, id, 1_700_000_000), "mismatch for {id}");
        }
    }
    #[test] fn a_gateway_accounts_picker_lists_its_models_and_the_claude_ai_list_stays_as_it_is() {
        let mut m = info();
        let before = picker_with("claude", "opus", "", "", Some(&m))["models"].clone();
        // the hub's gateway models are accepted (settings/models.rs `accepts`), and listed only for a thread on that account
        m["accepts"] = json!({"claude": ["openai/gpt-6", "z-ai/glm-5"]});
        assert_eq!(picker_with("claude", "opus", "", "", Some(&m))["models"], before, "a thread on claude.ai sees what it saw");
        let cat = vec![json!({"id":"openai/gpt-6","label":"OpenAI: GPT-6 \u{b7} openai/gpt-6","efforts":["low","high"]}), json!({"id":"z-ai/glm-5","label":"Z.ai: GLM 5 \u{b7} z-ai/glm-5","efforts":[]})];
        let g = with_catalog(&m, "claude", &cat);
        let p = picker_with("claude", "z-ai/glm-5", "", "", Some(&g));
        assert_eq!(p["models"].as_array().unwrap().iter().map(|c| (c["value"].as_str().unwrap(), c["note"].as_str().unwrap(), c["on"].as_bool().unwrap())).collect::<Vec<_>>(),
            [("", "Claude Code's own default", false), ("openai/gpt-6", "OpenAI: GPT-6 \u{b7} openai/gpt-6", false), ("z-ai/glm-5", "Z.ai: GLM 5 \u{b7} z-ai/glm-5", true)]);
        assert!(p["chip"].as_str().unwrap().starts_with("claude / z-ai/glm-5"), "the model is kept, not sanitized away");
        assert_eq!(model_efforts(Some(&g), "claude", "openai/gpt-6"), ["", "low", "high"]); assert!(model_efforts(Some(&g), "claude", "z-ai/glm-5").is_empty(), "no effort chips for a model the CLI gave none");
        assert_eq!(crate::settings::models::sanitize_model("claude", "z-ai/glm-5", Some(&m)), "z-ai/glm-5", "kept at launch, where the hub's own list is read");
    }
    #[test] fn picker_agents_of_arc_keeps_stable_ids_across_local_and_peer_models() {
        let local = json!({"probed":true,"claude":["opus"],"about":{"claude":{"cli":"2.1"},"codex":{"cli":""}}}).to_string();
        let peer = json!({"probed":true,"codex":["gpt-6"],"about":{"claude":{"cli":""},"codex":{"cli":"codex 1"}}}).to_string();
        let (_, id_local_1, a_local_1) = picker_agents_of_arc(Some(&local));
        let (_, id_peer_1, a_peer_1) = picker_agents_of_arc(Some(&peer));
        let (_, id_none_1, a_none_1) = picker_agents_of_arc(None);
        assert_ne!(id_local_1, id_peer_1);
        assert_ne!(id_local_1, id_none_1);
        assert_ne!(id_peer_1, id_none_1);
        let (_, id_local_2, a_local_2) = picker_agents_of_arc(Some(&local));
        let (_, id_peer_2, a_peer_2) = picker_agents_of_arc(Some(&peer));
        let (_, id_none_2, a_none_2) = picker_agents_of_arc(None);
        assert_eq!(id_local_1, id_local_2, "alternating back to local keeps stable generation ID");
        assert_eq!(id_peer_1, id_peer_2, "alternating back to peer keeps stable generation ID");
        assert_eq!(id_none_1, id_none_2, "fallback None keeps stable generation ID");
        assert!(Arc::ptr_eq(&a_local_1, &a_local_2));
        assert!(Arc::ptr_eq(&a_peer_1, &a_peer_2));
        assert!(Arc::ptr_eq(&a_none_1, &a_none_2));
    }
    #[test] fn usage_and_chip_fine_grained_invalidation_and_mems_range() {
        let now: u64 = 1_780_000_000;
        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/a","at":1}"#,
            r#"{"$":"ProjectCreated","id":"p2","title":"Beta","root":"/b","at":1}"#,
            r#"{"$":"ThreadCreated","id":"lead","project":"p1","title":"Lead","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":10}"#,
            r#"{"$":"ThreadCreated","id":"child","project":"p1","title":"Child","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":11}"#,
            r#"{"$":"ThreadCreated","id":"grandchild","project":"p1","title":"Grandchild","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":12}"#,
            r#"{"$":"ThreadCreated","id":"other","project":"p2","title":"Other","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":13}"#,
            r#"{"$":"ThreadCreated","id":"tb1","project":"p1","title":"Bot1","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":14}"#,
            r#"{"$":"ThreadCreated","id":"tb2","project":"p1","title":"Bot2","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":15}"#,
            r#"{"$":"BotSet","id":"b1","name":"BotOne","thread":"tb1","look":0,"persona":"","at":16}"#,
            r#"{"$":"BotSet","id":"b2","name":"BotTwo","thread":"tb2","look":0,"persona":"","at":17}"#,
            r#"{"$":"TaskDelegated","task":"tk1","parent":"lead","child":"child","depth":1,"at":18}"#,
            r#"{"$":"ThreadParentSet","id":"grandchild","parent":"child","at":19}"#,
        ] { st.apply_line(l); }

        // Warm caches for `lead`, `tb1`, and `p1`
        let (u_lead_0, c_lead_0) = usage_and_chip(&st, "lead", now);
        let (u_bot_0, _) = usage_and_chip(&st, "tb1", now);
        let pu_p1_0 = project_usage(&st, "p1");

        // 1. Unrelated thread TurnUsage / UsageSet / TurnChanged must NOT bump lead's or p1's revs
        let ug0 = st.usage_global_rev;
        let ul0 = st.usage_thread_rev("lead");
        let ub0 = st.usage_thread_rev("tb1");
        let up1_0 = st.usage_proj_rev("p1");
        st.apply(&json!({"$":"UsageSet","thread":"other","used":12000,"window":200000,"at":now - 30}));
        st.apply(&json!({"$":"TurnUsage","thread":"other","provider":"claude","model":"claude-sonnet-4-5","key":"k1","input":1000,"cread":0,"cwrite":0,"output":200,"reasoning":0,"cost":5000000,"known":"irwoc","basis":"b","at":now - 20}));
        st.apply(&json!({"$":"TurnChanged","thread":"other","state":"running","at":now - 10}));
        assert_eq!(st.usage_global_rev, ug0, "unrelated thread TurnUsage must not bump usage_global_rev");
        assert_eq!(st.usage_thread_rev("lead"), ul0, "unrelated thread must not bump lead usage_thread_rev");
        assert_eq!(st.usage_thread_rev("tb1"), ub0, "unrelated thread must not bump bot usage_thread_rev");
        assert_eq!(st.usage_proj_rev("p1"), up1_0, "p2 thread must not bump p1 usage_proj_rev");
        assert_ne!(st.usage_proj_rev("p2"), 0, "p2 thread must bump p2 usage_proj_rev");
        assert_eq!(usage_and_chip(&st, "lead", now), (u_lead_0.clone(), c_lead_0.clone()));
        assert_eq!(project_usage(&st, "p1"), pu_p1_0);

        // 2. accounts.inventory / allowance.claude bump usage_acct_rev ONLY (affect bot thread, NOT non-bot thread)
        let ua0 = st.usage_acct_rev;
        st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":"{\"profiles\":[{\"id\":\"p1\",\"label\":\"Work\"}]}","at":now}));
        st.apply(&json!({"$":"SettingSet","key":"allowance.claude","value":"{\"email\":\"alex@example.com\"}","at":now}));
        assert_ne!(st.usage_acct_rev, ua0, "accounts.inventory/allowance must bump usage_acct_rev");
        assert_eq!(st.usage_global_rev, ug0, "accounts.inventory/allowance must not bump usage_global_rev");
        assert_eq!(st.usage_thread_rev("lead"), ul0, "accounts.inventory/allowance must not bump lead usage_thread_rev");

        // 3. Direct child TurnUsage propagates up to `lead` and invalidates immediately
        st.apply(&json!({"$":"TurnUsage","thread":"child","provider":"claude","model":"claude-sonnet-4-5","key":"k2","input":2000,"cread":0,"cwrite":0,"output":500,"reasoning":0,"cost":10000000,"known":"irwoc","basis":"b","at":now - 5}));
        assert_ne!(st.usage_thread_rev("lead"), ul0, "child TurnUsage must propagate to parent lead");
        assert_ne!(st.usage_proj_rev("p1"), up1_0, "p1 child TurnUsage must bump p1 usage_proj_rev");
        let (u_lead_1, c_lead_1) = usage_and_chip(&st, "lead", now);
        assert_ne!(c_lead_1, c_lead_0, "lead tok_chip must reflect child TurnUsage");
        assert_ne!(u_lead_1, u_lead_0, "lead usage must reflect child TurnUsage");
        assert_eq!(c_lead_1, tok_chip(&st, "lead"), "usage_and_chip chip must match tok_chip");
        let pu_p1_1 = project_usage(&st, "p1");
        assert_ne!(pu_p1_1, pu_p1_0, "project_usage(p1) must reflect child TurnUsage");

        // 4. Grandchild TurnUsage propagates 2 levels up to `child` and `lead`
        let ul1 = st.usage_thread_rev("lead");
        st.apply(&json!({"$":"TurnUsage","thread":"grandchild","provider":"claude","model":"claude-sonnet-4-5","key":"k3","input":3000,"cread":0,"cwrite":0,"output":500,"reasoning":0,"cost":20000000,"known":"irwoc","basis":"b","at":now - 4}));
        assert_ne!(st.usage_thread_rev("lead"), ul1, "grandchild TurnUsage must propagate to grandparent lead");
        let (_, c_lead_2) = usage_and_chip(&st, "lead", now);
        assert_ne!(c_lead_2, c_lead_1, "lead tok_chip must reflect grandchild TurnUsage");
        assert_eq!(c_lead_2, tok_chip(&st, "lead"));

        // 5. Bot MemorySaved / MemoryForgot: b2 memory does NOT invalidate b1; b1 memory DOES invalidate b1 and mems.range filters cleanly
        let ub1 = st.usage_thread_rev("tb1");
        st.apply(&json!({"$":"MemorySaved","bot":"b2","key":"k2","kind":"fact","text":"other bot","tags":"","at":now}));
        assert_eq!(st.usage_thread_rev("tb1"), ub1, "b2 MemorySaved must not invalidate b1");
        st.apply(&json!({"$":"MemorySaved","bot":"b1","key":"k1","kind":"pref","text":"stay concise","tags":"","at":now}));
        assert_ne!(st.usage_thread_rev("tb1"), ub1, "b1 MemorySaved must invalidate b1");
        let (u_bot_1, _) = usage_and_chip(&st, "tb1", now);
        assert_ne!(u_bot_1, u_bot_0, "bot usage must include newly saved memory");
        let feeds = u_bot_1["feeds"].as_array().unwrap();
        assert!(feeds.iter().any(|f| f["label"] == "Memory" && f["value"].as_str().unwrap_or("").contains("1")), "b1 should only count its own 1 memory (not b2's): {feeds:?}");

        // 6. Global epoch change bumps usage_global_rev and invalidates
        let ug1 = st.usage_global_rev;
        st.apply(&json!({"$":"SettingSet","key":"tok.epoch","value":"e2","at":now}));
        assert_ne!(st.usage_global_rev, ug1, "tok.epoch must bump usage_global_rev");
        let (_, c_lead_ep) = usage_and_chip(&st, "lead", now);
        assert_eq!(c_lead_ep, "", "new epoch has no turns yet");
    }
    #[test] fn usage_and_chip_no_false_invalidation_on_task_churn_and_child_live_bench() {
        let now: u64 = 1_780_000_000;
        let mut st = State::new();
        st.apply_line(r#"{"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/a","at":1}"#);
        st.apply_line(r#"{"$":"ThreadCreated","id":"bub","project":"p1","title":"Bub","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":2}"#);
        st.apply_line(r#"{"$":"BotSet","id":"b_bub","name":"Bub","thread":"bub","look":0,"persona":"","at":3}"#);
        st.apply_line(r#"{"$":"ThreadCreated","id":"unrelated_p","project":"p1","title":"UP","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":4}"#);
        for i in 0..499u64 {
            let cid = format!("kid-{i:04}");
            st.apply(&json!({"$":"ThreadCreated","id":cid,"project":"p1","title":"K","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":10 + i}));
            st.apply(&json!({"$":"TaskDelegated","task":format!("tk-{i}"),"parent":"bub","child":cid,"depth":1,"at":10 + i}));
            st.apply(&json!({"$":"TurnUsage","thread":cid,"provider":"claude","model":"claude-sonnet-4-5","key":format!("k-{i}"),"input":1000,"cread":500,"cwrite":100,"output":200,"reasoning":0,"cost":5_000_000,"known":"irwoc","basis":"b","at":now - 600}));
        }
        // Warm caches for bub
        let (u0, c0) = usage_and_chip(&st, "bub", now);
        assert!(!c0.is_empty());

        let ug0 = st.usage_global_rev;
        let ukg0 = st.usage_kids_global_rev;
        let ut0 = st.usage_thread_rev("bub");
        let uk0 = st.usage_kids_rev("bub");

        // 1. TaskStateSet on bub's child or unrelated task must NOT invalidate bub's USAGE_CACHE or KID_ROLLUP_CACHE
        st.apply(&json!({"$":"TaskStateSet","task":"tk-0","state":"running","summary":"","at":now}));
        st.apply(&json!({"$":"TaskStateSet","task":"tk-0","state":"done","summary":"ok","at":now}));
        assert_eq!(st.usage_global_rev, ug0);
        assert_eq!(st.usage_kids_global_rev, ukg0);
        assert_eq!(st.usage_thread_rev("bub"), ut0);
        assert_eq!(st.usage_kids_rev("bub"), uk0);

        // 2. Child streaming turn.live.* / TurnChanged / usage.* must NOT invalidate parent bub
        st.apply(&json!({"$":"TurnChanged","thread":"kid-0001","state":"running","at":now}));
        st.apply(&json!({"$":"SettingSet","key":"turn.live.kid-0001","value":"100/200/0/50/1000","at":now}));
        st.apply(&json!({"$":"UsageSet","thread":"kid-0001","used":50000,"window":200000,"at":now}));
        assert_eq!(st.usage_thread_rev("bub"), ut0, "child live streaming must not invalidate parent USAGE_CACHE");
        assert_eq!(st.usage_kids_rev("bub"), uk0);
        assert_ne!(st.usage_thread_rev("kid-0001"), 0, "child itself must still invalidate");

        // 3. Unrelated TaskDelegated / ThreadParentSet must NOT invalidate bub
        st.apply(&json!({"$":"ThreadCreated","id":"unrelated_c","project":"p1","title":"UC","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":now}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk-unrel","parent":"unrelated_p","child":"unrelated_c","depth":1,"at":now}));
        st.apply(&json!({"$":"ThreadParentSet","id":"unrelated_c","parent":"unrelated_p","at":now}));
        assert_eq!(st.usage_global_rev, ug0);
        assert_eq!(st.usage_kids_global_rev, ukg0);
        assert_eq!(st.usage_thread_rev("bub"), ut0);
        assert_eq!(st.usage_kids_rev("bub"), uk0);
        assert_eq!(usage_and_chip(&st, "bub", now), (u0.clone(), c0.clone()));

        // 4. Delegating a new child WITH token usage directly under bub MUST still invalidate bub
        st.apply(&json!({"$":"ThreadCreated","id":"kid-new","project":"p1","title":"KN","env":"local","provider":"claude","model":"claude-sonnet-4-5","at":now}));
        st.apply(&json!({"$":"TurnUsage","thread":"kid-new","provider":"claude","model":"claude-sonnet-4-5","key":"k-new","input":5000,"cread":0,"cwrite":0,"output":1000,"reasoning":0,"cost":50_000_000,"known":"irwoc","basis":"b","at":now - 600}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk-new","parent":"bub","child":"kid-new","depth":1,"at":now}));
        assert_ne!(st.usage_thread_rev("bub"), ut0, "delegating to bub must invalidate bub");
        assert_ne!(st.usage_kids_rev("bub"), uk0, "delegating to bub must invalidate bub's kid rollup");
        let (u1, c1) = usage_and_chip(&st, "bub", now);
        assert_ne!(c1, c0);
        assert_ne!(u1, u0);
        assert_eq!(c1, tok_chip(&st, "bub"));

        // Benchmark: 100 iterations simulating live hub (child turn.live + TaskStateSet + unrelated TaskDelegated)
        let iters = 100usize;
        // Baseline (old behavior): global rev bumped on every TaskStateSet/TaskDelegated -> full cache + kid rollup miss
        let t_old = std::time::Instant::now();
        for i in 0..iters {
            st.usage_global_rev = st.usage_global_rev.wrapping_add(1);
            st.usage_kids_global_rev = st.usage_kids_global_rev.wrapping_add(1);
            std::hint::black_box(usage_and_chip(&st, "bub", now + (i as u64 % 2)));
        }
        let old_us = t_old.elapsed().as_secs_f64() * 1e6 / iters as f64;

        // New behavior: same events fire, bub stays cached
        let _ = usage_and_chip(&st, "bub", now);
        let t_new = std::time::Instant::now();
        for i in 0..iters {
            st.apply(&json!({"$":"SettingSet","key":"turn.live.kid-0001","value":format!("{}/200/0/50/1000", 100 + i),"at":now}));
            st.apply(&json!({"$":"TaskStateSet","task":"tk-1","state":"running","summary":"","at":now}));
            std::hint::black_box(usage_and_chip(&st, "bub", now + (i as u64 % 2)));
        }
        let new_us = t_new.elapsed().as_secs_f64() * 1e6 / iters as f64;

        eprintln!(
            "PERF_USAGE_AND_CHIP_500KIDS (under child live + TaskStateSet churn): old_miss={old_us:.1}us -> new_cached={new_us:.2}us ({:.1}x)",
            old_us / new_us.max(0.01)
        );
    }
    #[test] fn usage_wires_live_quota_effort_and_speed_into_spend_insights() {
        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"DDR3","provider":"claude","model":"claude-opus-5-5","at":1}"#,
            r#"{"$":"SettingSet","key":"effort.t1","value":"xhigh","at":2}"#,
            r#"{"$":"SettingSet","key":"turn.tier.t1","value":"fast","at":2}"#,
            r#"{"$":"SettingSet","key":"tok.t.t1","value":"4/40000/120000/0/10000/0/1200000000/4/4","at":2}"#,
            r#"{"$":"SettingSet","key":"allowance.claude","value":"{\"provider\":\"claude\",\"windows\":[{\"scope\":\"five_hour\",\"used_percent\":88.0,\"resets_at\":1700003600}]}","at":2}"#,
        ] { st.apply_line(l); }
        let u = usage(&st, "t1", 1_700_000_000);
        let ins = u["insights"].as_array().unwrap();
        assert!(ins.iter().any(|i| i["title"].as_str().unwrap().contains("Fast speed")), "{ins:?}");
        assert!(ins.iter().any(|i| i["title"].as_str().unwrap().contains("5-hour quota low (12% left)")), "{ins:?}");
        assert!(ins.iter().any(|i| i["title"].as_str().unwrap().contains("High reasoning effort (xhigh)")), "{ins:?}");
        assert!(u["efficiency"]["line"].as_str().unwrap().contains("/turn"), "{}", u["efficiency"]);
    }

    #[test] fn picker_and_allowance_caches_match_uncached_byte_for_byte() {
        let now: u64 = 1_780_000_000;
        let models_json = json!({
            "probed": true,
            "claude": ["claude-opus-4-6", "claude-sonnet-4-6", "claude-haiku-4-5"],
            "codex": ["gpt-5.4", "gpt-5.4-mini"],
            "about": {
                "claude": {
                    "cli": "/usr/bin/claude",
                    "labels": {"claude-opus-4-6": "Opus 4.6", "claude-sonnet-4-6": "Sonnet 4.6"},
                    "efforts": {"claude-opus-4-6": ["low", "medium", "high", "max"], "claude-sonnet-4-6": ["low", "medium", "high"]}
                },
                "codex": {
                    "cli": "/usr/bin/codex",
                    "labels": {"gpt-5.4": "GPT-5.4"},
                    "efforts": {"gpt-5.4": ["low", "medium", "high", "xhigh"]}
                }
            }
        }).to_string();

        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","env":"local","provider":"claude","model":"claude-opus-4-6","at":10}"#,
        ] { st.apply_line(l); }

        let assert_parity = |st: &State, label: &str| {
            // Warm cache with a call, then take cached result
            let (warm, _) = keys_with_defer(st, "t1", now, "", Some(&models_json), None, true).unwrap();
            let (cached, _) = keys_with_defer(st, "t1", now, "", Some(&models_json), None, true).unwrap();
            // Clear caches and compute uncached
            clear_thread_local_caches();
            let (uncached, _) = keys_with_defer(st, "t1", now, "", Some(&models_json), None, true).unwrap();
            let s_warm = serde_json::to_string(&warm).unwrap();
            let s_cached = serde_json::to_string(&cached).unwrap();
            let s_uncached = serde_json::to_string(&uncached).unwrap();
            assert_eq!(s_cached, s_uncached, "cached vs uncached mismatch at step: {label}");
            assert_eq!(s_warm, s_uncached, "warm vs uncached mismatch at step: {label}");
        };

        // 1. Baseline
        st.settings.insert("allowance.claude".into(), json!({"provider":"claude","email":"alex@example.com","windows":[{"scope":"five_hour","used_permille":250,"resets_at":now+3600}]}).to_string());
        assert_parity(&st, "baseline");

        // 2. Effort change
        st.settings.insert("effort.t1".into(), "high".into());
        assert_parity(&st, "effort=high");

        // 3. Speed change
        st.settings.insert("speed.t1".into(), "fast".into());
        assert_parity(&st, "speed=fast");

        // 4. Usage context reading change
        st.settings.insert("usage.t1".into(), "45000/200000".into());
        assert_parity(&st, "usage=45000/200000");

        // 5. Favorites change
        st.settings.insert(crate::settings::models::FAVORITES_KEY.into(), r#"["claude/claude-opus-4-6","codex/gpt-5.4"]"#.into());
        assert_parity(&st, "favorites");

        // 6. Model change
        st.threads.get_mut("t1").unwrap().model = "claude-sonnet-4-6".into();
        assert_parity(&st, "model=sonnet");

        // 7. Allowance change
        st.settings.insert("allowance.claude".into(), json!({"provider":"claude","email":"sam@example.com","windows":[{"scope":"five_hour","used_permille":810,"resets_at":now+1800}]}).to_string());
        assert_parity(&st, "allowance updated");

        // 8. Saved account catalog override change
        st.settings.insert("accounts.inventory".into(), json!({"profiles":[{"id":"acc1","provider":"claude","label":"Work","catalog":[{"id":"claude-custom-1","label":"Custom 1","efforts":["low","high"]}]}]}).to_string());
        st.settings.insert("account.thread.t1.claude".into(), r#"{"id":"acc1"}"#.into());
        assert_parity(&st, "saved account catalog");
        // Verify custom catalog model actually appears in cached picker
        let (k, _) = keys_with_defer(&st, "t1", now, "", Some(&models_json), None, true).unwrap();
        assert!(serde_json::to_string(&k["picker"]).unwrap().contains("claude-custom-1"));

        // 9. Enterprise policy change (cached picker from step 8 must miss and recompute with revoked policy)
        st.settings.insert("enterprise.policy".into(), r#"{"enforced":true,"status":"revoked","error":"session revoked"}"#.into());
        assert_parity(&st, "enterprise policy revoked");
    }

    #[test] #[ignore] fn bench_present_keys_cached_vs_uncached() {
        let now: u64 = 1_780_000_000;
        // Realistic models payload with dozens of models across providers
        let claude_models: Vec<String> = (0..12).map(|i| format!("claude-model-{i}")).collect();
        let codex_models: Vec<String> = (0..12).map(|i| format!("gpt-5.{i}")).collect();
        let open_models: Vec<String> = (0..40).map(|i| format!("provider/model-{i}")).collect();
        let models_json = json!({
            "probed": true,
            "claude": claude_models,
            "codex": codex_models,
            "opencode": open_models,
            "about": {
                "claude": {"cli": "/usr/bin/claude", "labels": {}, "efforts": {}},
                "codex": {"cli": "/usr/bin/codex", "labels": {}, "efforts": {}},
                "opencode": {"cli": "/usr/bin/opencode", "labels": {}, "efforts": {}}
            }
        }).to_string();
        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","env":"local","provider":"claude","model":"claude-model-0","at":10}"#,
        ] { st.apply_line(l); }
        st.settings.insert("effort.t1".into(), "high".into());
        st.settings.insert("speed.t1".into(), "fast".into());
        st.settings.insert("usage.t1".into(), "45000/200000".into());
        st.settings.insert("allowance.claude".into(), json!({"provider":"claude","email":"alex@example.com","windows":[{"scope":"five_hour","used_permille":250,"resets_at":now+3600},{"scope":"seven_day","used_permille":410,"resets_at":now+86400}]}).to_string());

        // Warm picker_agents_of_arc so we measure PickerCache + AllowanceCache delta cleanly
        let _ = keys_with_defer(&st, "t1", now, "", Some(&models_json), None, true).unwrap();
        let iters = 5_000u32;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            clear_thread_local_caches();
            let _ = std::hint::black_box(keys_with_defer(&st, "t1", now, "", Some(&models_json), None, true));
        }
        let uncached_us = t0.elapsed().as_micros() as f64 / iters as f64;

        let _ = keys_with_defer(&st, "t1", now, "", Some(&models_json), None, true).unwrap();
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = std::hint::black_box(keys_with_defer(&st, "t1", now, "", Some(&models_json), None, true));
        }
        let cached_us = t1.elapsed().as_micros() as f64 / iters as f64;

        println!("bench present.keys ({iters} iters): uncached={uncached_us:.2} us/call, cached={cached_us:.2} us/call, speedup={:.2}x", uncached_us / cached_us);
    }

    #[test] fn kid_rollup_cache_invalidation_and_compaction_parity() {
        let now: u64 = 1_780_000_000;
        let mut st = State::new();
        for ev in [
            json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/p1","at":now - 1000}),
            json!({"$":"BotSet","id":"b1","name":"Bub","thread":"lead","at":now - 900}),
            json!({"$":"SettingSet","key":"uber.bot","value":"b1","at":now - 900}),
            json!({"$":"ThreadCreated","id":"lead","project":"p1","title":"Lead","env":"local","provider":"claude","model":"claude-opus-4-6","at":now - 800}),
            json!({"$":"TurnChanged","thread":"lead","state":"running","at":now - 50}),
            json!({"$":"ThreadCreated","id":"c1","project":"p1","title":"C1","env":"local","provider":"claude","model":"claude-opus-4-6","at":now - 700}),
            json!({"$":"ThreadCreated","id":"c2","project":"p1","title":"C2","env":"local","provider":"codex","model":"gpt-5.4","at":now - 700}),
            json!({"$":"ThreadCreated","id":"gc1","project":"p1","title":"GC1","env":"local","provider":"claude","model":"claude-sonnet-4-6","at":now - 600}),
            json!({"$":"TaskDelegated","task":"tk1","parent":"lead","child":"c1","depth":1,"at":now - 650}),
            json!({"$":"TaskDelegated","task":"tk2","parent":"lead","child":"c2","depth":1,"at":now - 650}),
            json!({"$":"TaskDelegated","task":"tk3","parent":"c1","child":"gc1","depth":2,"at":now - 550}),
        ] { st.apply(&ev); }

        // Populate mix with both priced (unpriced_tokens == 0) and unpriced (unpriced_tokens > 0) lines across children
        st.apply(&json!({"$":"SettingSet","key":"tok.t.lead","value":"2/10000/20000/0/1000/0/100000000/2/2","at":now - 100}));
        st.apply(&json!({"$":"SettingSet","key":"tok.tm.lead","value":"claude|claude-opus-4-6\t2/10000/20000/0/1000/0/100000000/2/2/0/0","at":now - 100}));
        st.apply(&json!({"$":"SettingSet","key":"tok.t.c1","value":"3/15000/30000/0/1500/0/150000000/3/3","at":now - 100}));
        st.apply(&json!({"$":"SettingSet","key":"tok.tm.c1","value":"claude|claude-opus-4-6\t2/10000/20000/0/1000/0/100000000/2/2/0/0\ncodex|gpt-5.4\t1/5000/10000/0/500/0/0/0/1/0/15500","at":now - 100}));
        st.apply(&json!({"$":"SettingSet","key":"tok.t.c2","value":"2/20000/40000/0/2000/0/200000000/2/2","at":now - 100}));
        st.apply(&json!({"$":"SettingSet","key":"tok.tm.c2","value":"claude|claude-opus-4-6\t2/20000/40000/0/2000/0/200000000/2/2/0/0","at":now - 100}));
        st.apply(&json!({"$":"SettingSet","key":"tok.t.gc1","value":"1/4000/8000/0/400/0/40000000/1/1","at":now - 100}));
        st.apply(&json!({"$":"SettingSet","key":"tok.tm.gc1","value":"claude|claude-sonnet-4-6\t1/4000/8000/0/400/0/40000000/1/1/0/0","at":now - 100}));

        // Reference uncached helper (raw concatenated kid_mix without compaction or KID_ROLLUP_CACHE)
        let uncached_usage_and_chip = |st: &State, id: &str, ts_now: u64| -> (Value, String) {
            // Clear both caches, then compare against raw uncompacted kid_mix via ts::usage + ts::chip_with_prices_mixes
            let _ = USAGE_CACHE.lock().map(|mut c| c.clear());
            let _ = KID_ROLLUP_CACHE.lock().map(|mut c| c.clear());
            let (u_cached, ch_cached) = usage_and_chip(st, id, ts_now);
            assert_eq!(ch_cached, tok_chip(st, id), "usage_and_chip chip must match tok_chip");
            // Verify compaction parity directly on tokstats
            let kids = task_tree_refs(st, id);
            let tok_ep = st.settings.get("tok.epoch").map(String::as_str).unwrap_or("");
            let tok_rc = st.settings.get("tok.recount").map(String::as_str).unwrap_or("");
            let tok = if tok_ep.is_empty() && tok_rc.is_empty() { "tok.".to_string() } else { format!("tok.{tok_ep}{tok_rc}.") };
            let mut raw_mix = String::new();
            let mut raw_tvs: Vec<&str> = vec![st.settings.get(&format!("{tok}t.{id}")).map(String::as_str).unwrap_or("")];
            for k in &kids {
                raw_tvs.push(st.settings.get(&format!("{tok}t.{k}")).map(String::as_str).unwrap_or(""));
                if let Some(m) = st.settings.get(&format!("{tok}tm.{k}")).map(String::as_str).filter(|m| !m.is_empty()) {
                    if !raw_mix.is_empty() { raw_mix.push('\n'); }
                    raw_mix.push_str(m);
                }
            }
            let self_mix = st.settings.get(&format!("{tok}tm.{id}")).map(String::as_str).unwrap_or("");
            let usage_s = st.settings.get(&format!("usage.{id}")).map(String::as_str).unwrap_or("");
            let raw_tv_sum = crate::present::tokstats::tv_sum(&raw_tvs);
            let raw_chip = if raw_mix.is_empty() {
                crate::present::tokstats::chip_with_prices_mixes(usage_s, &raw_tv_sum, &live(st, id), &[self_mix], Some(&crate::agents::prices::estimate))
            } else if self_mix.is_empty() {
                crate::present::tokstats::chip_with_prices_mixes(usage_s, &raw_tv_sum, &live(st, id), &[&raw_mix], Some(&crate::agents::prices::estimate))
            } else {
                crate::present::tokstats::chip_with_prices_mixes(usage_s, &raw_tv_sum, &live(st, id), &[self_mix, &raw_mix], Some(&crate::agents::prices::estimate))
            };
            assert_eq!(ch_cached, raw_chip, "compacted kid_mix chip must match raw uncompacted chip");
            (u_cached, ch_cached)
        };

        let (u0, c0) = uncached_usage_and_chip(&st, "lead", now);
        // Warm hit on KID_ROLLUP_CACHE when now ticks past valid_until
        let kr0 = st.usage_kids_rev("lead");
        let kg0 = st.usage_kids_global_rev;
        let (u_tick, c_tick) = usage_and_chip(&st, "lead", now + 120);
        assert_eq!(c_tick, c0);
        assert_eq!(st.usage_kids_rev("lead"), kr0);
        assert_eq!(st.usage_kids_global_rev, kg0);
        let _ = u_tick;

        // Parent self mutations (turn.live, parent TurnUsage, allowance, MemorySaved) must NOT bump usage_kids_rev("lead")
        st.apply(&json!({"$":"SettingSet","key":"turn.live.lead","value":"500/0/0/100/1000","at":now + 1}));
        st.apply(&json!({"$":"TurnUsage","thread":"lead","provider":"claude","model":"claude-opus-4-6","key":"lp1","input":1000,"cread":0,"cwrite":0,"output":200,"reasoning":0,"cost":5000000,"known":"irwoc","basis":"b","at":now + 2}));
        st.apply(&json!({"$":"SettingSet","key":"allowance.claude","value":r#"{"email":"alex@example.com"}"#,"at":now + 3}));
        st.apply(&json!({"$":"MemorySaved","bot":"b1","key":"m1","kind":"fact","text":"hi","tags":"","at":now + 4}));
        assert_eq!(st.usage_kids_rev("lead"), kr0, "parent self/bot/acct mutations must not invalidate child rollup cache");
        assert_eq!(st.usage_kids_global_rev, kg0, "parent self/bot/acct mutations must not bump usage_kids_global_rev");
        let (u_after_self, c_after_self) = usage_and_chip(&st, "lead", now + 5);
        let (u_ref_self, c_ref_self) = uncached_usage_and_chip(&st, "lead", now + 5);
        assert_eq!(u_after_self, u_ref_self, "cached kid rollup must match uncached after parent self mutations");
        assert_eq!(c_after_self, c_ref_self);

        // Child TurnUsage MUST bump usage_kids_rev("lead") and invalidate
        st.apply(&json!({"$":"TurnUsage","thread":"c1","provider":"claude","model":"claude-opus-4-6","key":"ck1","input":5000,"cread":0,"cwrite":0,"output":500,"reasoning":0,"cost":50000000,"known":"irwoc","basis":"b","at":now + 10}));
        assert_ne!(st.usage_kids_rev("lead"), kr0, "child TurnUsage must bump parent usage_kids_rev");
        let kr1 = st.usage_kids_rev("lead");
        let (u_c1, c_c1) = usage_and_chip(&st, "lead", now + 10);
        let (u_ref_c1, c_ref_c1) = uncached_usage_and_chip(&st, "lead", now + 10);
        assert_eq!(u_c1, u_ref_c1);
        assert_eq!(c_c1, c_ref_c1);
        assert_ne!(c_c1, c_after_self);

        // Grandchild tok.t.* SettingSet MUST bump usage_kids_rev("lead") and invalidate
        st.apply(&json!({"$":"SettingSet","key":"tok.t.gc1","value":"2/8000/16000/0/800/0/80000000/2/2","at":now + 15}));
        assert_ne!(st.usage_kids_rev("lead"), kr1, "grandchild tok.t.* must bump grandparent usage_kids_rev");
        let (u_gc1, c_gc1) = usage_and_chip(&st, "lead", now + 15);
        let (u_ref_gc1, c_ref_gc1) = uncached_usage_and_chip(&st, "lead", now + 15);
        assert_eq!(u_gc1, u_ref_gc1);
        assert_eq!(c_gc1, c_ref_gc1);

        // New child task MUST bump parent's usage_kids_rev (not global usage_kids_global_rev) and invalidate
        let kr2 = st.usage_kids_rev("lead");
        st.apply(&json!({"$":"ThreadCreated","id":"c3","project":"p1","title":"C3","env":"local","provider":"claude","model":"claude-opus-4-6","at":now + 20}));
        st.apply(&json!({"$":"SettingSet","key":"tok.t.c3","value":"1/10000/0/0/1000/0/90000000/1/1","at":now + 20}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk4","parent":"lead","child":"c3","depth":1,"at":now + 20}));
        assert_ne!(st.usage_kids_rev("lead"), kr2, "TaskDelegated must bump parent usage_kids_rev");
        assert_eq!(st.usage_kids_global_rev, kg0, "TaskDelegated must not globally invalidate unrelated threads");
        let kg1 = st.usage_kids_global_rev;
        let (u_c3, c_c3) = usage_and_chip(&st, "lead", now + 20);
        let (u_ref_c3, c_ref_c3) = uncached_usage_and_chip(&st, "lead", now + 20);
        assert_eq!(u_c3, u_ref_c3);
        assert_eq!(c_c3, c_ref_c3);
        assert_ne!(c_c3, c_gc1);

        // tok.epoch change MUST bump usage_kids_global_rev and invalidate
        st.apply(&json!({"$":"SettingSet","key":"tok.epoch","value":"e9","at":now + 30}));
        assert_ne!(st.usage_kids_global_rev, kg1, "tok.epoch must bump usage_kids_global_rev");
        let (u_ep, c_ep) = usage_and_chip(&st, "lead", now + 30);
        let (u_ref_ep, c_ref_ep) = uncached_usage_and_chip(&st, "lead", now + 30);
        assert_eq!(u_ep, u_ref_ep);
        assert_eq!(c_ep, c_ref_ep);
        assert_ne!(u_ep, u0);
    }

    #[test]
    fn binding_quota_window_matches_combo_of_across_accounts_and_timezones() {
        let now = 1_794_175_561u64;
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_dflt","project":"p1","title":"Default","env":"local","provider":"claude","model":"claude-opus-5-5","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_bound","project":"p1","title":"Bound","env":"local","provider":"claude","model":"claude-fable-5-1","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_agy","project":"p1","title":"Agy","env":"local","provider":"antigravity","model":"gemini-4-neon","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_none","project":"p1","title":"None","env":"local","provider":"grok","model":"grok-4","at":1}));
        // Non-UTC timezone rule (America/New_York)
        st.apply(&json!({"$":"SettingSet","key":"person.tz","value":"America/New_York","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"tz.rule.America/New_York","value":"EST5EDT,M3.2.0,M11.1.0","at":2}));
        // Default Claude allowance with expired + active 5h + active Weekly + tie
        let claude_allow = json!({
            "provider": "claude",
            "state": "ok",
            "email": "person@example.com",
            "windows": [
                {"scope": "shared", "duration_minutes": 300, "used_permille": 950, "resets_at": now - 10},
                {"scope": "shared", "duration_minutes": 300, "used_permille": 640, "resets_at": now + 3600},
                {"scope": "shared", "duration_minutes": 10080, "used_permille": 640, "resets_at": now + 86400}
            ]
        });
        // Saved account inventory with Fable-specific window that binds tighter than shared
        let inv = json!({
            "version": 1,
            "revision": 1,
            "profiles": [{
                "id": "prof-1",
                "provider": "claude",
                "label": "alex@example.com",
                "epoch": 2,
                "state": "connected",
                "identity": {"email": "alex@example.com"},
                "allowance": {
                    "state": "ok",
                    "windows": [
                        {"scope": "seven_day", "label": "Weekly", "used_percent": 30.0, "resets_at": now + 200_000},
                        {"scope": "seven_day_fable", "label": "Fable weekly", "model": "fable", "used_percent": 88.5, "resets_at": now + 100_000}
                    ]
                }
            }]
        });
        let agy_allow = json!({
            "provider": "antigravity",
            "windows": [
                {"scope": "five_hour_claude", "models": ["claude"], "used_percent": 99.0, "resets_at": now + 500},
                {"scope": "five_hour_gemini", "models": ["gemini"], "used_percent": 22.0, "resets_at": now + 1500}
            ]
        });
        st.apply(&json!({"$":"SettingSet","key":"allowance.claude","value":claude_allow.to_string(),"at":2}));
        st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv.to_string(),"at":2}));
        st.apply(&json!({"$":"SettingSet","key":"account.thread.t_bound.claude","value":"{\"id\":\"prof-1\",\"epoch\":2}","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"allowance.antigravity","value":agy_allow.to_string(),"at":2}));

        let mut kbuf = String::new();
        for tid in ["t_dflt", "t_bound", "t_agy", "t_none"] {
            let t = &st.threads[tid];
            let fast = binding_quota_window(&st, tid, &t.provider, &t.model, now, &mut kbuf);
            let combo = combo_of(&st, tid, now);
            let binding_win = combo["windows"].as_array().into_iter().flatten()
                .filter(|w| w["applies"] != false && w["left"].as_u64().is_some())
                .min_by_key(|w| w["left"].as_u64().unwrap_or(100));
            let expected = (
                binding_win.and_then(|w| w["left"].as_u64()).or_else(|| combo["left"].as_u64()),
                binding_win.and_then(|w| w["label"].as_str()).unwrap_or("").to_string(),
                binding_win.and_then(|w| w["resets"].as_str()).unwrap_or("").to_string(),
            );
            assert_eq!(fast, expected, "binding_quota_window parity mismatch for {tid}");
        }
        // Spot-check expected values
        assert_eq!(binding_quota_window(&st, "t_dflt", "claude", "claude-opus-5-5", now, &mut kbuf).0, Some(36));
        assert_eq!(binding_quota_window(&st, "t_dflt", "claude", "claude-opus-5-5", now, &mut kbuf).1, "5-hour");
        assert_eq!(binding_quota_window(&st, "t_bound", "claude", "claude-fable-5-1", now, &mut kbuf).0, Some(11));
        assert_eq!(binding_quota_window(&st, "t_bound", "claude", "claude-fable-5-1", now, &mut kbuf).1, "Fable weekly");
        assert_eq!(binding_quota_window(&st, "t_agy", "antigravity", "gemini-4-neon", now, &mut kbuf).0, Some(78));
        assert_eq!(binding_quota_window(&st, "t_none", "grok", "grok-4", now, &mut kbuf), (None, String::new(), String::new()));
    }

    #[test]
    fn perf_usage_and_chip_12k_realistic_ago_live_hit() {
        let now: u64 = 1_794_175_600;
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/home/user/p1","at":1}));
        // Populate 12,000 threads & ~247,000 settings (matching live dev-profile scale)
        for i in 0..12_000u64 {
            let tid = format!("t{i:05}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("T {i}"),"at":100 + i}));
            for j in 0..20u64 {
                st.settings.insert(format!("k.{j:02}.{tid}"), "v".into());
            }
        }
        // Lead thread with 67 delegated children, 30-turn staggered ring_s, allowance + inventory
        st.apply(&json!({"$":"ThreadCreated","id":"lead","project":"p1","title":"Lead","at":100}));
        st.apply(&json!({"$":"TurnChanged","thread":"lead","state":"running","at":now - 10}));
        for c in 0..67u64 {
            let cid = format!("kid-{c:02}");
            st.apply(&json!({"$":"ThreadCreated","id":cid,"project":"p1","title":"Kid","at":200 + c}));
            st.apply(&json!({"$":"TaskDelegated","task":format!("tk-{c}"),"parent":"lead","child":cid,"depth":1,"provider":"claude","model":"claude-opus-5-5","at":200 + c}));
            st.settings.insert(format!("tok.t.{cid}"), "3/2000/15000/1000/800/0/120000000/3/3".into());
            st.settings.insert(format!("tok.tm.{cid}"), "claude|claude-opus-5-5\t3/2000/15000/1000/800/0/120000000/3/3/0/0".into());
        }
        let ring: Vec<String> = (0..30u64).map(|k| {
            let at = now - 3000 + k * 97; // staggered across different at % 60 boundaries
            format!("{}/15000000/{}/{}/claude-opus-5-5", 12_000 + k * 500, 40_000 + k * 2000, at)
        }).collect();
        st.settings.insert("usage.lead".into(), "110000/200000".into());
        st.settings.insert("tok.t.lead".into(), "30/50000/800000/40000/25000/0/2500000000/30/30".into());
        st.settings.insert("tok.tm.lead".into(), "claude|claude-opus-5-5\t20/30000/500000/25000/15000/0/1800000000/20/20/0/0\nclaude|claude-sonnet-5-5\t10/20000/300000/15000/10000/0/700000000/10/10/0/0".into());
        st.settings.insert("tok.tr.lead".into(), ring.join(" "));
        st.settings.insert("turn.last.lead".into(), format!("1500/40000/2000/800/0/90000000/{}/irwotc/claude|claude-opus-5-5", now - 125));
        st.settings.insert("turn.live.lead".into(), "400/12000/500/200/15000000".into());
        st.settings.insert("allowance.claude".into(), json!({"provider":"claude","windows":[{"scope":"five_hour","used_percent":40.0,"resets_at":now + 3600}]}).to_string());
        st.settings.insert("accounts.inventory".into(), json!({"profiles":[{"id":"p-1","provider":"claude","label":"alex@example.com"}]}).to_string());

        let uncached = |st: &State, id: &str, ts: u64| -> (Value, String) {
            USAGE_CACHE.lock().unwrap().clear();
            usage_and_chip(st, id, ts)
        };

        // 1. Parity across 30 staggered `ago` ticks (crossing tokstats_ago_next_change boundaries)
        USAGE_CACHE.lock().unwrap().clear();
        let _ = usage_and_chip(&st, "lead", now);
        for step in [30u64, 65, 120, 300, 1800, 3599] {
            let ts = now + step;
            let got = usage_and_chip(&st, "lead", ts);
            let want = uncached(&st, "lead", ts);
            assert_eq!(got, want, "ago-only patch parity mismatch at +{step}s");
            // Re-prime cache for next step
            let _ = usage_and_chip(&st, "lead", now);
        }

        // 2. Parity across `turn.live.lead` streaming ticks (bumping usage_thread_rev)
        USAGE_CACHE.lock().unwrap().clear();
        let _ = usage_and_chip(&st, "lead", now);
        for k in 1..=5u64 {
            st.apply(&json!({"$":"SettingSet","key":"turn.live.lead","value":format!("{}/{}/500/{}/{}", 400 + k * 100, 12000 + k * 1000, 200 + k * 50, 15000000 + k * 1000000),"at":now + k}));
            let got = usage_and_chip(&st, "lead", now + k);
            let want = uncached(&st, "lead", now + k);
            assert_eq!(got, want, "turn.live streaming patch parity mismatch at tick {k}");
            let _ = usage_and_chip(&st, "lead", now + k);
        }

        // 3. Parity across quota reset boundary & UTC day rollover (must full-rebuild, not stale-patch)
        USAGE_CACHE.lock().unwrap().clear();
        let _ = usage_and_chip(&st, "lead", now);
        for ts in [now + 3600, now + 86_400] {
            let got = usage_and_chip(&st, "lead", ts);
            let want = uncached(&st, "lead", ts);
            assert_eq!(got, want, "boundary parity mismatch at ts={ts}");
            let _ = usage_and_chip(&st, "lead", now);
        }

        // 4. Microbenchmarks (12k threads, 247k settings, 67 children, 30-turn ring)
        let iters = 200u32;
        let t_miss = std::time::Instant::now();
        for i in 0..iters {
            USAGE_CACHE.lock().unwrap().clear();
            std::hint::black_box(usage_and_chip(&st, "lead", now + u64::from(i % 120)));
        }
        let miss_us = t_miss.elapsed().as_micros() as f64 / f64::from(iters);

        // Ago-only ticks (every call crosses an ago boundary -> patches in place)
        USAGE_CACHE.lock().unwrap().clear();
        let _ = usage_and_chip(&st, "lead", now);
        let t_ago = std::time::Instant::now();
        for i in 0..iters {
            std::hint::black_box(usage_and_chip(&st, "lead", now + u64::from((i % 2) * 65 + 1)));
        }
        let ago_us = t_ago.elapsed().as_micros() as f64 / f64::from(iters);

        // turn.live streaming ticks
        USAGE_CACHE.lock().unwrap().clear();
        let _ = usage_and_chip(&st, "lead", now);
        let t_live = std::time::Instant::now();
        for i in 0..iters {
            st.apply(&json!({"$":"SettingSet","key":"turn.live.lead","value":format!("{}/12000/500/200/15000000", 500 + i),"at":now + 1}));
            std::hint::black_box(usage_and_chip(&st, "lead", now + 1));
        }
        let live_us = t_live.elapsed().as_micros() as f64 / f64::from(iters);

        // Pure cache hit
        let _ = usage_and_chip(&st, "lead", now + 1);
        let t_hit = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(usage_and_chip(&st, "lead", now + 1));
        }
        let hit_us = t_hit.elapsed().as_micros() as f64 / f64::from(iters);

        eprintln!(
            "PERF_USAGE_12K (12k threads, {} settings, 67 kids, 30-turn ring): full_miss={miss_us:.1}us | ago_patch={ago_us:.1}us ({:.1}x) | live_patch={live_us:.1}us ({:.1}x) | hit={hit_us:.1}us ({:.1}x)",
            st.settings.len(),
            miss_us / ago_us.max(0.1),
            miss_us / live_us.max(0.1),
            miss_us / hit_us.max(0.1),
        );
    }
}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
pub(crate) fn census(meter: &crate::memory_meter::Run) {
    *USAGE_CACHE.lock().unwrap() = Vec::new();
    *PROJECT_USAGE_CACHE.lock().unwrap() = Vec::new();
    *KID_ROLLUP_CACHE.lock().unwrap() = Vec::new();
    meter.sample("without_usage");
}
