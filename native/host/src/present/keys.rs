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

/// Mob.head.loc: the turn's own button, pin, settle, fork, and "back" for a forked thread (English)
pub fn tools(turn: Turn, pinned: bool, settled: bool, forked: bool) -> Vec<Value> {
    let mut v = Vec::new();
    match turn {
        Turn::Running => v.push(tool("stop", "Stop", "Stop the running turn · Ctrl+.", "interrupt", "", false, true)),
        Turn::Failed => v.push(tool("repeat", "Retry", "The turn failed: send your last message again", "retry", "", false, false)),
        _ => {}
    }
    v.push(if pinned { tool("pin", "Pinned", "Unpin: it leaves the sidebar when it is done", "unpin", "", true, false) } else { tool("pin", "Pin", "Keep it under its project in the sidebar. It never settles by itself", "pin", "", false, false) });
    v.push(if settled { tool("circle-check", "Settled", "Bring it back to the active threads", "unsettle", "", true, false) } else { tool("circle-check", "Settle", "Done for now: it leaves the active threads", "settle", "", false, false) });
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
    match provider { "claude" => &["low", "medium", "high", "xhigh", "max"], "codex" => &["low", "medium", "high", "xhigh", "max", "ultra", "persistent"], "grok" => &["low", "medium", "high"], "deepseek" => &["off", "low", "high", "max"],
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
        if let Some(pos) = g.iter().rposition(|(k, _)| k == raw) {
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
        if let Some(pos) = g.iter().rposition(|e| {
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
        let speed = if want.is_empty() {
            ""
        } else {
            let cat_opt = if matches!(t.provider.as_str(), "claude" | "codex") && !bound.is_empty() {
                self.profiles
                    .get(&bound)
                    .filter(|p| p["provider"] == t.provider)
                    .and_then(|p| p["catalog"].as_array())
                    .filter(|cat| cat.iter().any(|c| c["id"].as_str().map_or(false, |i| !i.is_empty() && i != "default")))
            } else {
                None
            };
            match cat_opt {
                Some(cat) => {
                    let overlaid = with_catalog(&self.info, &t.provider, cat);
                    crate::agents::speed::effective(&overlaid, &t.provider, &model, want)
                }
                None => crate::agents::speed::effective(&self.info, &t.provider, &model, want),
            }
        };
        combo(&snap, &t.provider, &model, effort, speed, (&acct.0, &acct.1, acct.2), &self.zone, self.now_s)
    }

    /// Fast batch helper returning `(short, resets_at)` with exact parity to `combo_for(st, id)`'s
    /// `short` and `resets_at` fields, without cloning cached allowance `Value`s, without per-lookup
    /// `format!()` allocations, and without constructing the full intermediate `combo` JSON object.
    pub fn short_and_reset_for(&mut self, st: &State, id: &str, kbuf: &mut String) -> (String, Option<u64>) {
        let Some(t) = st.threads.get(id) else { return (String::new(), None) };
        let model = crate::settings::models::sanitize_model(&t.provider, &t.model, self.info.is_object().then_some(&self.info));
        kbuf.clear();
        kbuf.push_str("account.thread.");
        kbuf.push_str(id);
        kbuf.push('.');
        kbuf.push_str(&t.provider);
        let bound = parse_bound_id(st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or(""));
        let (snap, assume_provider_ok): (&Value, bool) = if bound.is_empty() {
            if !self.default_allowances.contains_key(&t.provider) {
                kbuf.clear();
                kbuf.push_str("allowance.");
                kbuf.push_str(&t.provider);
                let v: Value = serde_json::from_str(st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or(""))
                    .unwrap_or(Value::Null);
                self.default_allowances.insert(t.provider.clone(), v);
            }
            (self.default_allowances.get(&t.provider).unwrap_or(&Value::Null), false)
        } else {
            let p = self.profiles.get(bound.as_ref()).unwrap_or(&Value::Null);
            let a = &p["allowance"];
            (a, a.is_object())
        };
        kbuf.clear();
        kbuf.push_str("speed.");
        kbuf.push_str(id);
        let want = st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("");
        let speed = if want.is_empty() {
            ""
        } else {
            let cat_opt = if matches!(t.provider.as_str(), "claude" | "codex") && !bound.is_empty() {
                self.profiles
                    .get(bound.as_ref())
                    .filter(|p| p["provider"] == t.provider)
                    .and_then(|p| p["catalog"].as_array())
                    .filter(|cat| cat.iter().any(|c| c["id"].as_str().map_or(false, |i| !i.is_empty() && i != "default")))
            } else {
                None
            };
            match cat_opt {
                Some(cat) => {
                    let overlaid = with_catalog(&self.info, &t.provider, cat);
                    crate::agents::speed::effective(&overlaid, &t.provider, &model, want)
                }
                None => crate::agents::speed::effective(&self.info, &t.provider, &model, want),
            }
        };
        let limit = limiting_allowance(snap, &t.provider, &model, self.now_s, assume_provider_ok);
        let mut short = model_short(&model);
        if !speed.is_empty() {
            short.push_str(" · ");
            short.push_str(crate::agents::speed::label(speed));
        }
        if let Some(a) = limit {
            use std::fmt::Write;
            let _ = write!(short, " · {}%", a.left);
        }
        (short, limit.and_then(|a| a.resets_at))
    }
}

/// The combined chip of a thread (`combo`), from the state.
pub fn combo_of(st: &State, id: &str, now_s: u64) -> Value {
    let info = crate::agents::speed::info_now_arc();
    let inv = accounts_inventory_cached(st.settings.get("accounts.inventory").map(String::as_str).unwrap_or(""));
    combo_of_with_info(st, id, now_s, info.is_object().then_some(info.as_ref()), None, inv.as_deref(), None)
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
    let speed = if want.is_empty() {
        ""
    } else {
        match info_ref {
            Some(i) => {
                let effective_info = info_for_thread_cow(st, id, i, inv);
                crate::agents::speed::effective(&effective_info, &t.provider, &model, want)
            }
            None => "",
        }
    };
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
        if let Some(pos) = g.iter().rposition(|((mid, iid, prov, b), _)| *mid == models_id && *iid == inv_id && prov == provider && b == bound) {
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

/// Zero-copy `Cow` overlay of a saved account profile's catalog onto `info` given its profile id (`""` = CLI's own login)
/// and `accounts.inventory`. Shared by presentation and agent launch (`agents/mod.rs`) so Fast-mode resolution always agrees.
pub fn info_for_profile<'a>(provider: &str, profile_id: &str, inventory: &str, info: &'a Value) -> std::borrow::Cow<'a, Value> {
    if profile_id.is_empty() || !matches!(provider, "claude" | "codex") { return std::borrow::Cow::Borrowed(info) }
    let Some(inv) = accounts_inventory_cached(inventory) else { return std::borrow::Cow::Borrowed(info) };
    let Some(cat) = inv["profiles"]
        .as_array()
        .and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(profile_id) && p["provider"] == provider))
        .and_then(|p| p["catalog"].as_array())
    else {
        return std::borrow::Cow::Borrowed(info);
    };
    if !cat.iter().any(|c| c["id"].as_str().map_or(false, |i| !i.is_empty() && i != "default")) {
        return std::borrow::Cow::Borrowed(info);
    }
    std::borrow::Cow::Owned(with_catalog(info, provider, cat))
}

/// Zero-copy `Cow` overlay for an existing thread's bound account (`account.thread.<id>.<provider>`).
/// Respects frozen empty bindings (`{"id":"","epoch":0}`) and legacy unbound threads (`""`): both stay on the CLI's own login,
/// matching `settings/accounts.rs` and `agents/mod.rs`.
pub fn info_for_binding<'a>(provider: &str, thread_bind: &str, inventory: &str, info: &'a Value) -> std::borrow::Cow<'a, Value> {
    let bound = parse_bound_id(thread_bind);
    info_for_profile(provider, bound.as_ref(), inventory, info)
}

/// Zero-copy `Cow` variant of `info_for_thread`: borrows `info` directly when no saved-account catalog override applies.
fn info_for_thread_cow<'a>(st: &State, id: &str, info: &'a Value, inv: Option<&Value>) -> std::borrow::Cow<'a, Value> {
    let Some(t) = st.threads.get(id) else { return std::borrow::Cow::Borrowed(info) };
    let provider = t.provider.as_str();
    if !matches!(provider, "claude" | "codex") { return std::borrow::Cow::Borrowed(info) }
    let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let tb = get(&format!("account.thread.{id}.{provider}"));
    if inv.is_none() {
        return info_for_binding(provider, tb, get("accounts.inventory"), info);
    }
    let bound = parse_bound_id(tb);
    if bound.is_empty() { return std::borrow::Cow::Borrowed(info) }
    let Some(cat) = inv
        .and_then(|v| v["profiles"].as_array())
        .and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(bound.as_ref()) && p["provider"] == provider))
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
    if let Some(d) = cat.iter().find(|c| c["id"].as_str() == Some("default")) {
        if let Some(l) = d["label"].as_str().filter(|l| !l.is_empty() && *l != "default") { labels.insert("default".into(), json!(l)); }
        if let Some(e) = d.get("efforts").and_then(Value::as_array) { efforts.insert("default".into(), json!(e)); }
    }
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
pub const AGENTS: &[(&str, &str)] = &[("claude", "Claude Code"), ("codex", "Codex CLI"), ("grok", "Grok CLI"), ("muse", "Muse Code"), ("antigravity", "Google"), ("opencode", "OpenCode"), ("pi", "Pi"), ("omp", "Oh My Pi"), ("deepseek", "DeepSeek Harness")];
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
    if let Some(pos) = g.iter().rposition(|(k, _, _, _)| k == t) {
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
    usage_nonlive_thread_rev: u64,
    usage_kids_global_rev: u64,
    usage_kids_rev: u64,
    id: String,
    day_num: u64,
    next_quota_reset: u64,
    built_now_gt_zero: bool,
    was_running: bool,
    usage_s: String,
    chip_tv_sum: String,
    self_mix: String,
    kid_mix: String,
    lane_accts: [String; 3],
    quota_left: Option<u64>,
    quota_window: String,
    quota_reset: String,
    ago_meta: UsageAgoPatchMeta,
    valid_from: u64,
    valid_until: u64,
    usage_id: u64,
    usage: Arc<Value>,
    chip: String,
}

static NEXT_USAGE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[inline]
fn next_usage_id() -> u64 {
    NEXT_USAGE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

static USAGE_NULL_ARC: std::sync::LazyLock<Arc<Value>> =
    std::sync::LazyLock::new(|| Arc::new(Value::Null));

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
    let mut priced_idx: crate::state::FastMap<&str, usize> = Default::default();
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
    let (_, arc, _) = usage_and_chip_arc(st, id, now);
    (*arc).clone()
}
/// Combined `usage` + `tok_chip` sharing a single `task_tree_refs(st, id)` traversal, single `tok` prefix,
/// single `tv_sum` / `mix` assembly, and single `accounts.inventory` JSON parse, with fine-grained bounded caching
/// keyed on `(st_ptr, state_id, usage_global_rev, usage_acct_rev_if_bot, usage_thread_rev, id)` and exact `ago`/day validity bounds.
pub fn usage_and_chip(st: &State, id: &str, now: u64) -> (Value, String) {
    let (_, arc, chip) = usage_and_chip_arc(st, id, now);
    ((*arc).clone(), chip)
}
/// Zero-clone cached `usage` + `tok_chip`: returns `(usage_id, Arc<Value>, chip)` where `usage_id` is a monotonic
/// non-zero ID that changes whenever `usage` is rebuilt or patched in place (0 when the thread does not exist).
pub fn usage_and_chip_arc(st: &State, id: &str, now: u64) -> (u64, Arc<Value>, String) {
    use super::tokstats as ts;
    let Some(t) = st.threads.get(id) else { return (0, Arc::clone(&USAGE_NULL_ARC), String::new()) };
    let st_ptr = st as *const State as usize;
    let state_id = st.state_id.0;
    let usage_global_rev = st.usage_global_rev;
    let bot_id = st.pebble.bot_of_thread(id);
    let usage_acct_rev = if bot_id.is_some() { st.usage_acct_rev } else { 0 };
    let usage_thread_rev = st.usage_thread_rev(id);
    let usage_nonlive_thread_rev = st.usage_nonlive_thread_rev(id);
    let usage_kids_global_rev = st.usage_kids_global_rev;
    let usage_kids_rev = st.usage_kids_rev(id);
    let running = t.turn == crate::state::Turn::Running;
    let day_num = now / 86_400;
    let try_hit_entry = |hit: &mut UsageCacheEntry| -> Option<(u64, Arc<Value>, String)> {
        if hit.usage_thread_rev == usage_thread_rev {
            if now >= hit.valid_from && now < hit.valid_until {
                return Some((hit.usage_id, Arc::clone(&hit.usage), hit.chip.clone()));
            }
            // Fast in-place `ago`-only patch when only relative timestamps crossed a minute/hour/day
            // boundary while UTC day and quota window resets are unchanged.
            if now > 0 && hit.built_now_gt_zero && day_num == hit.day_num && now < hit.next_quota_reset {
                hit.ago_meta.patch_in_place(Arc::make_mut(&mut hit.usage), now);
                hit.usage_id = next_usage_id();
                hit.valid_from = now;
                hit.valid_until = hit.ago_meta.compute_valid_until(now).min(hit.next_quota_reset.max(now.saturating_add(1)));
                return Some((hit.usage_id, Arc::clone(&hit.usage), hit.chip.clone()));
            }
        } else if running
            && now > 0
            && hit.was_running
            && hit.built_now_gt_zero
            && hit.day_num == day_num
            && now < hit.next_quota_reset
            && hit.usage_nonlive_thread_rev == usage_nonlive_thread_rev
            && hit.usage_kids_global_rev == usage_kids_global_rev
            && hit.usage_kids_rev == usage_kids_rev
        {
            // O(1) in-place `turn.live.<id>` streaming patch for BOTH normal threads and bot
            // threads: reads only `turn.live.<id>` (1 BTreeMap lookup instead of 15) and skips
            // rebuilding `modelRoles`, `totals`, `sparkBars`, `feeds`/`mems`, `binding_quota_window`,
            // `efficiency`, and `insights`.
            let lv = live(st, id);
            let usage_mut = Arc::make_mut(&mut hit.usage);
            if let Some(turns) = usage_mut.get_mut("turns").and_then(Value::as_array_mut) {
                let has_live = turns.first().and_then(|v| v.get("live")).and_then(Value::as_bool) == Some(true);
                match (has_live, ts::live_turn_json(&lv)) {
                    (true, Some(lt)) => turns[0] = lt,
                    (false, Some(lt)) => turns.insert(0, lt),
                    (true, None) => { turns.remove(0); }
                    (false, None) => {}
                }
            }
            if now < hit.valid_from || now >= hit.valid_until {
                hit.ago_meta.patch_in_place(usage_mut, now);
                hit.valid_from = now;
                hit.valid_until = hit.ago_meta.compute_valid_until(now).min(hit.next_quota_reset.max(now.saturating_add(1)));
            }
            hit.usage_id = next_usage_id();
            let chip = if hit.kid_mix.is_empty() {
                ts::chip_with_prices_mixes(&hit.usage_s, &hit.chip_tv_sum, &lv, &[hit.self_mix.as_str()], Some(&crate::agents::prices::estimate))
            } else if hit.self_mix.is_empty() {
                ts::chip_with_prices_mixes(&hit.usage_s, &hit.chip_tv_sum, &lv, &[hit.kid_mix.as_str()], Some(&crate::agents::prices::estimate))
            } else {
                ts::chip_with_prices_mixes(&hit.usage_s, &hit.chip_tv_sum, &lv, &[hit.self_mix.as_str(), hit.kid_mix.as_str()], Some(&crate::agents::prices::estimate))
            };
            hit.usage_thread_rev = usage_thread_rev;
            hit.chip = chip;
            return Some((hit.usage_id, Arc::clone(&hit.usage), hit.chip.clone()));
        }
        None
    };
    let mut acct_check_snap: Option<([String; 3], Option<u64>, String, String)> = None;
    if let Ok(mut cache) = USAGE_CACHE.lock() {
        if let Some(pos) = cache.iter().position(|e| {
            e.st_ptr == st_ptr
                && e.state_id == state_id
                && e.usage_global_rev == usage_global_rev
                && e.id == id
        }) {
            let last = cache.len() - 1;
            if pos != last {
                let e = cache.remove(pos);
                cache.push(e);
            }
            let hit = cache.last_mut().unwrap();
            if hit.usage_acct_rev == usage_acct_rev {
                if let Some(res) = try_hit_entry(hit) {
                    return res;
                }
            } else if hit.day_num == day_num
                && ((hit.usage_thread_rev == usage_thread_rev && ((now >= hit.valid_from && now < hit.valid_until) || (now > 0 && hit.built_now_gt_zero)))
                    || (running
                        && now > 0
                        && hit.was_running
                        && hit.built_now_gt_zero
                        && hit.usage_nonlive_thread_rev == usage_nonlive_thread_rev
                        && hit.usage_kids_global_rev == usage_kids_global_rev
                        && hit.usage_kids_rev == usage_kids_rev))
            {
                acct_check_snap = Some((
                    hit.lane_accts.clone(),
                    hit.quota_left,
                    hit.quota_window.clone(),
                    hit.quota_reset.clone(),
                ));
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
    // When only `usage_acct_rev` changed (e.g. periodic `accounts.inventory` refresh every ~33s),
    // verify whether the display-relevant account names and binding quota window actually changed;
    // when unchanged, re-validate the cached entry in O(1) without rebuilding `tokstats::usage`.
    let mut precomputed_inv: Option<Option<Arc<Value>>> = None;
    let mut precomputed_quota: Option<(Option<u64>, String, String, u64)> = None;
    if let Some((old_lane_accts, old_qleft, old_qwin, old_qreset)) = acct_check_snap {
        let inv_parsed = accounts_inventory_cached(get_s("accounts.inventory"));
        let new_lane_accts = if let Some(b) = bot_id {
            let mut accts = [String::new(), String::new(), String::new()];
            for (idx, l) in ["runs", "routines", "office"].iter().enumerate() {
                kbuf.clear();
                kbuf.push_str(tok);
                kbuf.push_str("bl.");
                kbuf.push_str(b);
                kbuf.push('|');
                kbuf.push_str(l);
                let v = st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("");
                let mut it = v.split('|').skip(2);
                let (pv, acct) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
                accts[idx] = account_name_with_inv(st, pv, acct, inv_parsed.as_deref());
            }
            accts
        } else {
            [String::new(), String::new(), String::new()]
        };
        let (ql, qw, qr, nqr) = binding_quota_window_with_inv(st, id, &t.provider, &t.model, now, &mut kbuf, inv_parsed.as_deref());
        if new_lane_accts == old_lane_accts && ql == old_qleft && qw == old_qwin && qr == old_qreset {
            if let Ok(mut cache) = USAGE_CACHE.lock() {
                if let Some(hit) = cache.iter_mut().find(|e| {
                    e.st_ptr == st_ptr
                        && e.state_id == state_id
                        && e.usage_global_rev == usage_global_rev
                        && e.id == id
                }) {
                    hit.usage_acct_rev = usage_acct_rev;
                    hit.next_quota_reset = nqr;
                    hit.valid_until = hit.valid_until.min(nqr.max(now.saturating_add(1)));
                    if let Some(res) = try_hit_entry(hit) {
                        return res;
                    }
                }
            }
        }
        precomputed_inv = Some(inv_parsed);
        precomputed_quota = Some((ql, qw, qr, nqr));
    }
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
        get_p(&mut kbuf, crate::agents::budget::THREAD_PRE, id)
    } else {
        ""
    };

    let mut bot_inv_parsed: Option<Arc<Value>> = None;
    let mut lane_accts: [String; 3] = [String::new(), String::new(), String::new()];
    let bot = bot_id.map(|b| {
        let uber = get_s("uber.bot") == b;
        let pre = format!("{b}\u{1f}");
        let mems = st.ext.mems
            .range::<str, _>((std::ops::Bound::Included(pre.as_str()), std::ops::Bound::Unbounded))
            .take_while(|(k, _)| k.starts_with(&pre))
            .map(|(_, m)| (m.0.clone(), m.1 as u64))
            .collect();
        let waiting = st.queue.get(id).into_iter().flatten().filter(|(m, _)| m.starts_with("handoff:")).map(|(m, x)| (crate::state::fam::ext::handoff_why(m).to_string(), x.clone())).collect();
        let inv_parsed = precomputed_inv.take().unwrap_or_else(|| accounts_inventory_cached(get_s("accounts.inventory")));
        let lanes = ["runs", "routines", "office"].iter().enumerate().map(|(idx, l)| {
            let v = st.settings.get(&format!("{tok}bl.{b}|{l}")).map(String::as_str).unwrap_or("").to_string();
            let mut it = v.split('|').skip(2); let (pv, acct) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
            let aname = account_name_with_inv(st, pv, acct, inv_parsed.as_deref());
            lane_accts[idx] = aname.clone();
            (l.to_string(), v.clone(), aname)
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
    let (quota_left, quota_window, quota_reset, next_quota_reset) = precomputed_quota.unwrap_or_else(|| {
        binding_quota_window_with_inv(st, id, &t.provider, &t.model, now, &mut kbuf, bot_inv_parsed.as_deref())
    });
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
    let spent_nano = ts::effective_cost_nano(self_tv, &[self_mix], Some(&crate::agents::prices::estimate));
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
    let usage_id = next_usage_id();
    let usage_arc = Arc::new(out);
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
            usage_nonlive_thread_rev,
            usage_kids_global_rev,
            usage_kids_rev,
            id: id.to_string(),
            day_num,
            next_quota_reset,
            built_now_gt_zero: now > 0,
            was_running: running,
            usage_s: usage_s.to_string(),
            chip_tv_sum,
            self_mix: self_mix.to_string(),
            kid_mix,
            lane_accts,
            quota_left,
            quota_window,
            quota_reset,
            ago_meta,
            valid_from: now,
            valid_until,
            usage_id,
            usage: Arc::clone(&usage_arc),
            chip: chip.clone(),
        });
    }
    (usage_id, usage_arc, chip)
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
struct ProjectThreadsCacheEntry {
    st_ptr: usize,
    state_id: u64,
    ref_rev: u64,
    proj_rev: u64,
    threads_len: usize,
    pid: String,
    ids: Vec<String>,
}
const PROJECT_THREADS_CACHE_CAP: usize = 16;
static PROJECT_THREADS_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<ProjectThreadsCacheEntry>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::with_capacity(PROJECT_THREADS_CACHE_CAP)));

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
    let ref_rev = st.ref_rev;
    let proj_rev = st.proj_sidebar_rev(pid);
    let threads_len = st.threads.len();
    let cached_ids: Option<Vec<String>> = PROJECT_THREADS_CACHE.lock().ok().and_then(|mut tc| {
        let pos = tc.iter().position(|e| {
            e.st_ptr == st_ptr
                && e.state_id == state_id
                && e.ref_rev == ref_rev
                && e.proj_rev == proj_rev
                && e.threads_len == threads_len
                && e.pid == pid
        })?;
        let last = tc.len() - 1;
        if pos != last {
            let e = tc.remove(pos);
            tc.push(e);
        }
        Some(tc.last().unwrap().ids.clone())
    });
    let ids = match cached_ids {
        Some(ids) => ids,
        None => {
            let ids: Vec<String> = st.threads.iter()
                .filter(|(_, t)| t.project == pid)
                .map(|(id, _)| id.clone())
                .collect();
            if let Ok(mut tc) = PROJECT_THREADS_CACHE.lock() {
                tc.retain(|e| !(e.st_ptr == st_ptr && e.state_id == state_id && e.pid == pid));
                if tc.len() >= PROJECT_THREADS_CACHE_CAP {
                    tc.remove(0);
                }
                tc.push(ProjectThreadsCacheEntry {
                    st_ptr,
                    state_id,
                    ref_rev,
                    proj_rev,
                    threads_len,
                    pid: pid.to_string(),
                    ids: ids.clone(),
                });
            }
            ids
        }
    };
    let mut kbuf = String::with_capacity(tok.len() + 3 + 32);
    let mut mixes: Vec<&str> = Vec::with_capacity(ids.len().min(256));
    for id in &ids {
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
    let mut seen: crate::state::FastSet<&'a str> = crate::state::FastSet::with_capacity_and_hasher(16, Default::default());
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

/// Live local projects a Quick Chat can be promoted into, sorted by title then id.
pub fn move_project_targets(st: &State, qid: &str) -> Vec<Value> {
    let mut ps: Vec<(&str, &str)> = st.projects.iter()
        .filter(|(id, p)| !p.removed && id.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id) && !p.root.is_empty())
        .map(|(id, p)| (id.as_str(), p.title.as_str())).collect();
    ps.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(b.0)));
    ps.into_iter().map(|(pid, title)| json!({"id":"project","label":title,"action":"row-move-project","value":format!("{qid}\u{1f}{pid}")})).collect()
}

/// The 12 `shown.thread` keys produced by `keys_with_defer_arc` besides `"pickerAgents"` (which has its own deferred slot).
pub(crate) const DEFERRED_KEYS_FIELDS: &[&str] = &[
    "state",
    "tools",
    "menu",
    "working",
    "phase",
    "permissions",
    "picker",
    "claude",
    "planOnce",
    "planMode",
    "allowance",
    "combo",
];

struct KeysCacheKey {
    st_ptr: usize,
    state_id: u64,
    thread: String,
    turn: Turn,
    pinned: bool,
    settled: bool,
    forked: bool,
    bot: bool,
    is_chat: bool,
    chats_rev: u64,
    projects_len: usize,
    phase: &'static str,
    signal_n: u8,
    pending: u64,
    why: String,
    liveness_raw: String,
    snoozed: bool,
    runtime: String,
    provider: String,
    model: String,
    agents_id: u64,
    inv_id: u64,
    account_thread_raw: String,
    effort: String,
    usage: String,
    speed_want: String,
    ent_pol_raw: String,
    favorites_raw: String,
    plan_once: bool,
    plan_executing: bool,
    interaction: String,
    plan_ask_pending: bool,
    default_allow_raw: String,
    zone: super::tz::Rule,
    now_day: u64,
}

struct KeysCacheLookup<'a> {
    st_ptr: usize,
    state_id: u64,
    thread: &'a str,
    turn: Turn,
    pinned: bool,
    settled: bool,
    forked: bool,
    bot: bool,
    is_chat: bool,
    chats_rev: u64,
    projects_len: usize,
    phase: &'static str,
    signal_n: u8,
    pending: u64,
    why: &'a str,
    liveness_raw: &'a str,
    snoozed: bool,
    runtime: &'a str,
    provider: &'a str,
    model: &'a str,
    agents_id: u64,
    inv_id: u64,
    account_thread_raw: &'a str,
    effort: &'a str,
    usage: &'a str,
    speed_want: &'a str,
    ent_pol_raw: &'a str,
    favorites_raw: &'a str,
    plan_once: bool,
    plan_executing: bool,
    interaction: &'a str,
    plan_ask_pending: bool,
    default_allow_raw: &'a str,
    zone: &'a super::tz::Rule,
    now_day: u64,
    now_s: u64,
}

impl KeysCacheLookup<'_> {
    #[inline]
    fn matches(&self, e: &KeysCacheEntry) -> bool {
        let k = &e.key;
        k.st_ptr == self.st_ptr
            && k.state_id == self.state_id
            && k.thread == self.thread
            && self.now_s >= e.valid_from
            && self.now_s < e.valid_until
            && k.now_day == self.now_day
            && k.turn == self.turn
            && k.pinned == self.pinned
            && k.settled == self.settled
            && k.forked == self.forked
            && k.bot == self.bot
            && k.is_chat == self.is_chat
            && k.chats_rev == self.chats_rev
            && k.projects_len == self.projects_len
            && k.phase == self.phase
            && k.signal_n == self.signal_n
            && k.pending == self.pending
            && k.snoozed == self.snoozed
            && k.agents_id == self.agents_id
            && k.inv_id == self.inv_id
            && k.plan_once == self.plan_once
            && k.plan_executing == self.plan_executing
            && k.plan_ask_pending == self.plan_ask_pending
            && k.provider == self.provider
            && k.model == self.model
            && k.effort == self.effort
            && k.usage == self.usage
            && k.speed_want == self.speed_want
            && k.account_thread_raw == self.account_thread_raw
            && k.runtime == self.runtime
            && k.interaction == self.interaction
            && k.why == self.why
            && k.liveness_raw == self.liveness_raw
            && k.default_allow_raw == self.default_allow_raw
            && k.ent_pol_raw == self.ent_pol_raw
            && k.favorites_raw == self.favorites_raw
            && &k.zone == self.zone
    }

    fn to_owned(&self) -> KeysCacheKey {
        KeysCacheKey {
            st_ptr: self.st_ptr,
            state_id: self.state_id,
            thread: self.thread.to_string(),
            turn: self.turn,
            pinned: self.pinned,
            settled: self.settled,
            forked: self.forked,
            bot: self.bot,
            is_chat: self.is_chat,
            chats_rev: self.chats_rev,
            projects_len: self.projects_len,
            phase: self.phase,
            signal_n: self.signal_n,
            pending: self.pending,
            why: self.why.to_string(),
            liveness_raw: self.liveness_raw.to_string(),
            snoozed: self.snoozed,
            runtime: self.runtime.to_string(),
            provider: self.provider.to_string(),
            model: self.model.to_string(),
            agents_id: self.agents_id,
            inv_id: self.inv_id,
            account_thread_raw: self.account_thread_raw.to_string(),
            effort: self.effort.to_string(),
            usage: self.usage.to_string(),
            speed_want: self.speed_want.to_string(),
            ent_pol_raw: self.ent_pol_raw.to_string(),
            favorites_raw: self.favorites_raw.to_string(),
            plan_once: self.plan_once,
            plan_executing: self.plan_executing,
            interaction: self.interaction.to_string(),
            plan_ask_pending: self.plan_ask_pending,
            default_allow_raw: self.default_allow_raw.to_string(),
            zone: self.zone.clone(),
            now_day: self.now_day,
        }
    }
}

struct KeysCacheEntry {
    key: KeysCacheKey,
    valid_from: u64,
    valid_until: u64,
    keys_id: u64,
    value: Arc<Map<String, Value>>,
}

const KEYS_CACHE_CAP: usize = 64;
static KEYS_CACHE: std::sync::LazyLock<Mutex<Vec<KeysCacheEntry>>> =
    std::sync::LazyLock::new(|| Mutex::new(Vec::with_capacity(KEYS_CACHE_CAP)));
static NEXT_KEYS_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[cfg(test)]
pub(crate) fn clear_keys_cache_for_test() {
    KEYS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[inline]
fn allowance_validity_bounds(snapshot: &Value, now_s: u64) -> (u64, u64) {
    let mut valid_from = 0u64;
    let mut valid_until = u64::MAX;
    if let Some(windows) = snapshot["windows"].as_array() {
        for w in windows {
            if let Some(r) = reset_at(w) {
                if r <= now_s {
                    if r > valid_from { valid_from = r; }
                } else if r < valid_until {
                    valid_until = r;
                }
            }
        }
    }
    (valid_from, valid_until)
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
    let (_, map_arc, agents_pair) = keys_with_defer_arc(st, id, now_s, why, models_text, zone)?;
    let mut m = (*map_arc).clone();
    if defer_picker_agents {
        Some((m, Some(agents_pair)))
    } else {
        m.insert("pickerAgents".into(), (*agents_pair.1).clone());
        Some((m, None))
    }
}

/// Cached core of `keys_with_defer`: returns `(keys_id, keys_map_with_null_picker_agents, (agents_id, agents_arc))`.
/// On cache hit, performs zero JSON allocations and returns an `Arc` handle usable directly for O(1) delta skipping.
pub(crate) fn keys_with_defer_arc(
    st: &State,
    id: &str,
    now_s: u64,
    why: &str,
    models_text: Option<&str>,
    zone: Option<&super::tz::Rule>,
) -> Option<(u64, Arc<Map<String, Value>>, (u64, Arc<Value>))> {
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
    if phase != "stalled" && !matches!(shown, "stopped" | "failed") && label(phase).is_none() {
        return None;
    }
    let liveness_raw = if phase == "stalled" { get_k(&mut kbuf, "liveness.", id) } else { "" };
    let why_key = if phase != "stalled" && shown == "failed" { why } else { "" };
    let until = st.snooze_until.get(id).copied().unwrap_or(0);
    let snoozed = now_s < until;
    let bot = st.bot_threads_has(id);
    let is_chat = t.project == crate::sidebar::CHATS;
    let is_settled = settled(st, id);
    let runtime = st.runtime.get(id).map(String::as_str).unwrap_or("");
    let (inv_id, inv_arc) = accounts_inventory_cached_with_id(st.settings.get("accounts.inventory").map(String::as_str).unwrap_or(""));
    let (models, agents_id, agents_arc) = picker_agents_of_arc(models_text);
    let provider = t.provider.as_str();
    kbuf.clear();
    kbuf.push_str("account.thread.");
    kbuf.push_str(id);
    kbuf.push('.');
    kbuf.push_str(provider);
    let account_thread_raw = st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("");
    let effort_s = get_k(&mut kbuf, "effort.", id);
    let usage_s = get_k(&mut kbuf, "usage.", id);
    let speed_want = get_k(&mut kbuf, "speed.", id);
    let ent_pol_raw = st.settings.get("enterprise.policy").map(String::as_str).unwrap_or("");
    let favorites_raw = st.settings.get(crate::settings::models::FAVORITES_KEY).map(String::as_str).unwrap_or("");
    let plan_once = !get_k(&mut kbuf, "plan.once.", id).is_empty();
    let plan_executing = !get_k(&mut kbuf, "plan.executing.", id).is_empty();
    let interaction = st.interaction.get(id).map(String::as_str).unwrap_or("default");
    let plan_ask_pending = !st.ask_data.is_empty()
        && st.pebble.has_open_ask(id)
        && st.ask_data.iter().any(|(_, th, k, _, _, _)| th == id && k == "plan");
    let default_allow_raw = get_k(&mut kbuf, "allowance.", provider);
    let owned_zone;
    let zone_ref = match zone {
        Some(z) => z,
        None => { owned_zone = super::thread::person_zone(st).unwrap_or_else(super::tz::Rule::utc); &owned_zone }
    };
    let now_day = zone_ref.wall(now_s) / 86400;
    let lookup = KeysCacheLookup {
        st_ptr: st as *const State as usize,
        state_id: st.state_id.0,
        thread: id,
        turn: t.turn,
        pinned: t.pinned,
        settled: is_settled,
        forked,
        bot,
        is_chat,
        chats_rev: if is_chat { st.chats_rev } else { 0 },
        projects_len: if is_chat { st.projects.len() } else { 0 },
        phase,
        signal_n: n,
        pending: t.pending,
        why: why_key,
        liveness_raw,
        snoozed,
        runtime,
        provider,
        model: t.model.as_str(),
        agents_id,
        inv_id,
        account_thread_raw,
        effort: effort_s,
        usage: usage_s,
        speed_want,
        ent_pol_raw,
        favorites_raw,
        plan_once,
        plan_executing,
        interaction,
        plan_ask_pending,
        default_allow_raw,
        zone: zone_ref,
        now_day,
        now_s,
    };
    {
        let mut g = KEYS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = g.iter().rposition(|e| lookup.matches(e)) {
            let last = g.len() - 1;
            if pos != last {
                let item = g.remove(pos);
                g.push(item);
            }
            let hit = g.last().unwrap();
            return Some((hit.keys_id, Arc::clone(&hit.value), (agents_id, agents_arc)));
        }
    }

    // Signal.display.note: a stalled thread says why, in the liveness record's own words (only parse JSON when stalled)
    let working = if phase == "stalled" {
        let stalled_reason = serde_json::from_str::<Value>(liveness_raw).ok().and_then(|v| v["reason"].as_str().map(str::to_string)).unwrap_or_default();
        format!("Stalled: {stalled_reason}")
    } else { match shown {
        "stopped" => "Stopped: nothing is running".to_string(),
        "failed" => format!("Failed{}{}", if why.is_empty() { String::new() } else { format!(": {why}") }, if signal::active(n) { "; work also active" } else { "" }),
        _ => label(phase)?.to_string(),
    } };
    let mut m = Map::with_capacity(14);
    m.insert("state".into(), json!(state_word(t.turn)));
    // a bot's chat (its page): Stop and Retry only, and no Snooze or Delete in its menu; Pin, Settle, Archive, Fork are a project thread's
    let mut tl = tools(t.turn, t.pinned, is_settled, forked);
    let mut mn = menu(id, snoozed);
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
    m.insert("permissions".into(), permissions(runtime));
    let inv_ref = inv_arc.as_deref();
    // Resolve `account.thread.{id}.{provider}` and matching inventory profile ONCE (shared across catalog, allowance, and combo).
    let thread_bound = parse_bound_id(account_thread_raw).into_owned();
    let profiles_arr = inv_ref.and_then(|v| v["profiles"].as_array());
    let thread_profile: Option<&Value> = if thread_bound.is_empty() {
        None
    } else {
        profiles_arr.and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(thread_bound.as_str())))
    };
    let (mine_arc, catalog_inv_id, catalog_bound): (Option<Arc<Value>>, u64, String) = if let Some(info) = models.as_deref() {
        if matches!(provider, "claude" | "codex") && !thread_bound.is_empty() {
            match thread_profile
                .filter(|p| p["provider"] == provider)
                .and_then(|pr| info_with_catalog_cached(agents_id, inv_id, info, provider, &thread_bound, pr))
            {
                Some(arc) => (Some(arc), inv_id, thread_bound.clone()),
                None => (None, 0, String::new()),
            }
        } else {
            (None, 0, String::new())
        }
    } else {
        (None, 0, String::new())
    };
    let mine_ref = mine_arc.as_deref().or_else(|| models.as_deref());
    let model = crate::settings::models::sanitize_model(provider, &t.model, mine_ref);
    m.insert("picker".into(), picker_cached(st, agents_id, catalog_inv_id, provider, &catalog_bound, &model, effort_s, usage_s, speed_want, mine_ref));
    m.insert("pickerAgents".into(), Value::Null);
    m.insert("claude".into(), json!(provider == "claude"));
    // "Plan first, this turn only" set (commands/plan.rs thread.planonce): the picker's toggle is on until the turn it was set for ends
    m.insert("planOnce".into(), json!(plan_once));
    m.insert("planMode".into(), plan_mode_from_parts(provider, t.turn, interaction, plan_once, plan_executing, plan_ask_pending));
    // Single allowance & account resolution without cloning `p["allowance"]` or re-scanning `inv["profiles"]`.
    let owned_default_allow: Option<Arc<Value>>;
    let (allow_ref, assume_provider_ok): (&Value, bool) = if thread_bound.is_empty() {
        owned_default_allow = allowance_json_cached(default_allow_raw);
        (owned_default_allow.as_deref().unwrap_or(&Value::Null), false)
    } else if let Some(pr) = thread_profile {
        let a = &pr["allowance"];
        if a.is_object() { (a, true) } else { (a, false) }
    } else {
        (&Value::Null, false)
    };
    let (valid_from, valid_until) = allowance_validity_bounds(allow_ref, now_s);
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
    let speed = if speed_want.is_empty() { "" } else { match mine_ref { Some(i) => crate::agents::speed::effective(i, provider, &combo_model, speed_want), None => "" } };
    m.insert("combo".into(), combo_inner(allow_ref, provider, &combo_model, effort_s, speed, (&acct.0, &acct.1, acct.2), zone_ref, now_s, combo_limit, assume_provider_ok));

    let keys_id = NEXT_KEYS_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let value = Arc::new(m);
    let owned_key = lookup.to_owned();
    {
        let mut g = KEYS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|e| !(e.key.st_ptr == owned_key.st_ptr && e.key.state_id == owned_key.state_id && e.key.thread == owned_key.thread));
        if g.len() >= KEYS_CACHE_CAP {
            g.remove(0);
        }
        g.push(KeysCacheEntry {
            key: owned_key,
            valid_from,
            valid_until,
            keys_id,
            value: Arc::clone(&value),
        });
    }
    Some((keys_id, value, (agents_id, agents_arc)))
}

#[inline]
fn plan_mode_from_parts(provider: &str, turn: Turn, interaction: &str, once: bool, exec: bool, pending: bool) -> Value {
    if provider != "claude" && !pending { return Value::Null }
    let running = matches!(turn, crate::state::Turn::Running);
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

/// Thread Plan Mode snapshot (`present::keys::plan_mode`): driven from state, open asks, and settings across five phases.
pub fn plan_mode(st: &State, id: &str) -> Value {
    let mut kbuf = String::with_capacity(16 + id.len());
    plan_mode_with_buf(st, id, &mut kbuf)
}

/// Zero-allocation-key variant of `plan_mode` for batch callers that reuse `kbuf`.
pub fn plan_mode_with_buf(st: &State, id: &str, kbuf: &mut String) -> Value {
    let Some(t) = st.threads.get(id) else { return Value::Null };
    let pending = !st.ask_data.is_empty()
        && st.pebble.has_open_ask(id)
        && st.ask_data.iter().any(|(_, th, k, _, _, _)| th == id && k == "plan");
    if t.provider != "claude" && !pending { return Value::Null }
    let interaction = st.interaction.get(id).map(String::as_str).unwrap_or("default");
    kbuf.clear();
    kbuf.push_str("plan.once.");
    kbuf.push_str(id);
    let once = !st.settings.get(kbuf.as_str()).map_or(true, String::is_empty);
    kbuf.clear();
    kbuf.push_str("plan.executing.");
    kbuf.push_str(id);
    let exec = !st.settings.get(kbuf.as_str()).map_or(true, String::is_empty);
    plan_mode_from_parts(&t.provider, t.turn, interaction, once, exec, pending)
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn the_usage_sheet_shows_the_limit_the_thread_was_given() {
        use crate::agents::budget;
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/home/user/p1","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","at":2}));
        // set as `thread.budget` sets it, and read again each time: the sheet's cache has to follow
        for (key, value, limit, default) in [
            (budget::DEFAULT_KEY.to_string(), "5", "$5", true),
            (budget::thread_key("t1"), "10", "$10", false),
            (budget::thread_key("t1"), "off", "Unlimited", false),
            (budget::thread_key("t1"), "", "$5", true),
        ] {
            st.apply(&json!({"$":"SettingSet","key":key,"value":value,"at":3}));
            let b = usage(&st, "t1", 10)["budget"].clone();
            assert_eq!((b["limit"].as_str(), b["isDefault"].as_bool()), (Some(limit), Some(default)), "{key}={value}: {b}");
        }
    }
    #[test]
    fn usage_and_chip_patches_match_a_full_build() {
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
    }

    #[test]
    fn usage_and_chip_live_streaming_fast_path_matches_full_rebuild_for_thread_and_bot() {
        let now: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":now - 1000}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Work","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-5-5","at":now - 500}));
        st.apply(&json!({"$":"ThreadCreated","id":"tbub","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-5-5","at":now - 500}));
        st.apply(&json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tbub","look":0,"persona":"","at":now - 499}));
        st.apply(&json!({"$":"SettingSet","key":"uber.bot","value":"b1","at":now - 498}));
        for tid in ["t1", "tbub"] {
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now - 10}));
            st.apply(&json!({"$":"SettingSet","key":format!("usage.{tid}"),"value":"40000/200000","at":now - 20}));
            st.apply(&json!({"$":"SettingSet","key":format!("tok.t.{tid}"),"value":"5/10000/50000/2000/3000/0/800000000/5/5","at":now - 20}));
            st.apply(&json!({"$":"SettingSet","key":format!("tok.tm.{tid}"),"value":"claude|claude-opus-5-5\t5/10000/50000/2000/3000/0/800000000/5/5/0/0","at":now - 20}));
            st.apply(&json!({"$":"SettingSet","key":format!("turn.last.{tid}"),"value":"2000/10000/500/600/0/160000000/1779999900/c/claude|claude-opus-5-5","at":now - 20}));
        }
        st.apply(&json!({"$":"MemorySaved","bot":"b1","key":"k1","kind":"pref","text":"be concise","at":now - 100}));

        let check_parity = |st: &State, tid: &str, t_now: u64| {
            let cached = usage_and_chip(st, tid, t_now);
            let fresh_st = st.clone();
            let fresh = usage_and_chip(&fresh_st, tid, t_now);
            assert_eq!(cached, fresh, "streaming fast-path mismatch for {tid} at {t_now}");
        };

        for tid in ["t1", "tbub"] {
            // Prime cache
            check_parity(&st, tid, now);
            // Stream several turn.live updates (including ago boundary crossing + empty -> non-empty -> empty)
            for (step, (val, dt)) in [
                ("500/1000/0/100/5000000", 5u64),
                ("900/2000/100/250/9000000", 65),
                ("", 70),
                ("1200/3000/0/400/", 75),
            ].into_iter().enumerate() {
                let nl_before = st.usage_nonlive_thread_rev(tid);
                st.apply(&json!({"$":"SettingSet","key":format!("turn.live.{tid}"),"value":val,"at":now + dt}));
                assert_eq!(st.usage_nonlive_thread_rev(tid), nl_before, "turn.live must not bump usage_nonlive_thread_rev (step {step})");
                check_parity(&st, tid, now + dt);
            }
        }

        // Non-live bot mutation (MemorySaved) MUST bump usage_nonlive_thread_rev and invalidate cleanly
        let nl_bot = st.usage_nonlive_thread_rev("tbub");
        st.apply(&json!({"$":"MemorySaved","bot":"b1","key":"k2","kind":"user","text":"likes rust","at":now + 80}));
        assert_ne!(st.usage_nonlive_thread_rev("tbub"), nl_bot);
        check_parity(&st, "tbub", now + 80);
    }

    #[test]
    fn with_catalog_overlays_named_account_versioned_labels_and_default() {
        let base = json!({
            "claude": ["opus", "sonnet"],
            "about": {
                "claude": {
                    "cli": "2.1.357",
                    "labels": {"default": "Claude Code's own default", "opus": "Opus 5.5 \u{b7} claude-opus-5-5"},
                    "efforts": {"default": ["low", "high"]}
                }
            }
        });
        let cat = vec![
            json!({"id": "default", "label": "Default (recommended) \u{b7} claude-opus-5-6", "efforts": ["low", "medium", "high", "max"]}),
            json!({"id": "opus", "label": "Opus 5.6 \u{b7} claude-opus-5-6", "efforts": ["low", "medium", "high", "max"]}),
            json!({"id": "haiku", "label": "Haiku 4.5 \u{b7} claude-haiku-4-5-20251001", "efforts": []}),
        ];
        let overlaid = with_catalog(&base, "claude", &cat);
        assert_eq!(overlaid["about"]["claude"]["labels"]["default"], "Default (recommended) \u{b7} claude-opus-5-6");
        assert_eq!(overlaid["about"]["claude"]["labels"]["opus"], "Opus 5.6 \u{b7} claude-opus-5-6");
        assert_eq!(overlaid["about"]["claude"]["labels"]["haiku"], "Haiku 4.5 \u{b7} claude-haiku-4-5-20251001");
        assert_eq!(crate::agents::speed::takes(&overlaid, "claude", "opus"), ["fast"]);
        assert_eq!(crate::agents::speed::takes(&overlaid, "claude", ""), ["fast"]);
        assert!(crate::agents::speed::takes(&overlaid, "claude", "haiku").is_empty());

        // Legacy catalog with bare {"id":"default"} preserves existing default label and efforts
        let legacy = vec![json!({"id": "default"}), json!({"id": "opus", "label": "Opus 5.6 \u{b7} claude-opus-5-6", "efforts": ["high"]})];
        let kept = with_catalog(&base, "claude", &legacy);
        assert_eq!(kept["about"]["claude"]["labels"]["default"], "Claude Code's own default");
        assert_eq!(kept["about"]["claude"]["efforts"]["default"], json!(["low", "high"]));

        // Explicit empty default efforts `[]` means "no effort supported" and must NOT inherit global efforts
        let no_eff = vec![json!({"id": "default", "label": "Default \u{b7} claude-haiku-4-5-20251001", "efforts": []}), json!({"id": "haiku", "label": "Haiku 4.5 \u{b7} claude-haiku-4-5-20251001", "efforts": []})];
        let cleared = with_catalog(&base, "claude", &no_eff);
        assert_eq!(cleared["about"]["claude"]["efforts"]["default"], json!([]));
        assert!(model_efforts(Some(&cleared), "claude", "").is_empty());

        // Account-aware speed resolution via info_for_binding matches picker even when global default is non-Fast,
        // while frozen empty bindings ({"id":"","epoch":0}) and legacy unbound threads stay on the CLI's own login.
        let global_sonnet = json!({
            "claude": ["sonnet", "opus"],
            "about": {"claude": {"cli": "2.1.357", "labels": {"default": "Default (recommended) \u{b7} claude-sonnet-5", "sonnet": "Sonnet 5 \u{b7} claude-sonnet-5", "opus": "Opus 5.6 \u{b7} claude-opus-5-6"}}}
        });
        let inv = json!({"profiles": [{"id": "acc-1", "provider": "claude", "catalog": cat}]}).to_string();
        let acct_info = info_for_binding("claude", r#"{"id":"acc-1","epoch":1}"#, &inv, &global_sonnet);
        assert!(crate::agents::speed::effective(&global_sonnet, "claude", "", "fast").is_empty());
        assert_eq!(crate::agents::speed::effective(&acct_info, "claude", "", "fast"), "fast");
        let frozen_cli = info_for_binding("claude", r#"{"id":"","epoch":0}"#, &inv, &global_sonnet);
        assert!(crate::agents::speed::effective(&frozen_cli, "claude", "", "fast").is_empty());
        let legacy_cli = info_for_binding("claude", "", &inv, &global_sonnet);
        assert!(crate::agents::speed::effective(&legacy_cli, "claude", "", "fast").is_empty());
    }

    #[test]
    fn usage_and_chip_acct_rev_fast_path_parity() {
        USAGE_CACHE.lock().unwrap().clear();
        let now = 1_800_000_000u64;
        let mut st = State::default();
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t_bot","project":"","title":"Uberbot","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-5-5","at":now - 1000})));
        assert!(st.apply(&json!({"$":"BotSet","id":"b_ub","name":"Ada","thread":"t_bot","look":0,"persona":"","at":now - 1000})));
        assert!(st.apply(&json!({"$":"SettingSet","key":"uber.bot","value":"b_ub","at":now - 1000})));
        assert!(st.apply(&json!({"$":"SettingSet","key":"account.thread.t_bot.claude","value":"{\"id\":\"acc-1\",\"epoch\":1}","at":now - 900})));
        let day = crate::state::fam::day_of(now);
        assert!(st.apply(&json!({"$":"SettingSet","key":"tok.t.t_bot","value":"5/10000/50000/2000/3000/0/120000000/5/5","at":now - 500})));
        assert!(st.apply(&json!({"$":"SettingSet","key":"tok.bl.b_ub|runs","value":format!("{day}|2/4000/10000/0/1000/0/50000000/2/2|claude|acc-1"),"at":now - 500})));
        let inv1 = json!({
            "checked_at": now - 60,
            "profiles": [{
                "id": "acc-1",
                "provider": "claude",
                "label": "alex@example.com",
                "allowance": {
                    "provider": "claude",
                    "windows": [{"scope": "five_hour", "used_percent": 20.0, "resets_at": now + 3600}]
                }
            }]
        }).to_string();
        assert!(st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv1,"at":now - 60})));

        // Warm cache
        let (u1, c1) = usage_and_chip(&st, "t_bot", now);
        assert_eq!(u1["lanes"][0]["account"], "alex");

        // 1. Periodic accounts.inventory refresh with unchanged display fields (only checked_at bumped)
        let inv2 = json!({
            "checked_at": now - 10,
            "profiles": [{
                "id": "acc-1",
                "provider": "claude",
                "label": "alex@example.com",
                "allowance": {
                    "provider": "claude",
                    "windows": [{"scope": "five_hour", "used_percent": 20.0, "resets_at": now + 3600}]
                }
            }]
        }).to_string();
        assert!(st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv2,"at":now - 10})));
        let (u_fast, c_fast) = usage_and_chip(&st, "t_bot", now);
        USAGE_CACHE.lock().unwrap().clear();
        let (u_ref, c_ref) = usage_and_chip(&st, "t_bot", now);
        assert_eq!(u_fast, u_ref, "unchanged-display accounts.inventory fast path must match full rebuild");
        assert_eq!(c_fast, c_ref);
        assert_eq!(u_fast, u1);
        assert_eq!(c_fast, c1);

        // 2. accounts.inventory changes lane account label -> MUST rebuild and reflect new label
        let inv3 = json!({
            "checked_at": now,
            "profiles": [{
                "id": "acc-1",
                "provider": "claude",
                "label": "sam@example.com",
                "allowance": {
                    "provider": "claude",
                    "windows": [{"scope": "five_hour", "used_percent": 85.0, "resets_at": now + 3600}]
                }
            }]
        }).to_string();
        assert!(st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv3,"at":now})));
        let (u_changed, c_changed) = usage_and_chip(&st, "t_bot", now);
        assert_eq!(u_changed["lanes"][0]["account"], "sam");
        USAGE_CACHE.lock().unwrap().clear();
        let (u_changed_ref, c_changed_ref) = usage_and_chip(&st, "t_bot", now);
        assert_eq!(u_changed, u_changed_ref, "changed-display accounts.inventory must match full rebuild");
        assert_eq!(c_changed, c_changed_ref);
    }

    #[test]
    fn keys_cache_parity_across_edge_cases_and_bench() {
        let now = 1_800_000_000u64;
        let models_json = json!({
            "probed": true,
            "claude": ["opus", "sonnet", "haiku", "claude-opus-5-5", "claude-sonnet-5-5"],
            "codex": ["gpt-5.4", "gpt-5.4-mini"],
            "about": {
                "claude": {
                    "cli": "2.1.357",
                    "labels": {"default": "Default", "opus": "Opus 5.5", "sonnet": "Sonnet 5.5", "haiku": "Haiku 4.5"},
                    "efforts": {"default": ["low", "medium", "high", "max"]}
                },
                "codex": {"cli": "0.1.0", "labels": {"gpt-5.4": "GPT 5.4"}}
            }
        }).to_string();
        let inv = json!({
            "profiles": [
                {"id": "acc-1", "provider": "claude", "label": "alex@example.com", "epoch": 1, "state": "connected",
                 "identity": {"email": "alex@example.com"},
                 "allowance": {"state": "ok", "windows": [{"scope": "five_hour", "used_percent": 30.0, "resets_at": now + 600}]}}
            ]
        }).to_string();
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/home/user/alpha","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Work","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-opus-5-5","at":10}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_chat","project":crate::sidebar::CHATS,"title":"Chat","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-5-5","at":11}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_bot","project":"","title":"Bot","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-5-5","at":12}));
        st.apply(&json!({"$":"BotSet","id":"b1","name":"Helper","thread":"t_bot","look":0,"persona":"","at":13}));
        st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv,"at":14}));
        st.apply(&json!({"$":"SettingSet","key":"allowance.claude","value":json!({"provider":"claude","email":"me@example.com","windows":[{"scope":"five_hour","used_percent":20.0,"resets_at":now + 300}]}).to_string(),"at":15}));
        st.apply(&json!({"$":"SettingSet","key":"effort.t1","value":"high","at":16}));
        st.apply(&json!({"$":"SettingSet","key":"usage.t1","value":"40000/200000","at":17}));
        st.apply(&json!({"$":"SnoozeSet","thread":"t1","until":now + 120,"at":18}));

        let assert_exact_parity = |st: &State, id: &str, ts: u64, why: &str, defer: bool, label: &str| {
            let cached = keys_with_defer(st, id, ts, why, Some(&models_json), None, defer).unwrap();
            clear_keys_cache_for_test();
            let fresh = keys_with_defer(st, id, ts, why, Some(&models_json), None, defer).unwrap();
            assert_eq!(serde_json::to_string(&cached.0).unwrap(), serde_json::to_string(&fresh.0).unwrap(), "keys map parity: {label}");
            assert_eq!(cached.1.as_ref().map(|(i, v)| (*i, v.as_ref())), fresh.1.as_ref().map(|(i, v)| (*i, v.as_ref())), "pickerAgents parity: {label}");
        };

        // Warm & verify normal, defer=true/false, bot, chat
        for defer in [true, false] {
            let _ = keys_with_defer(&st, "t1", now, "", Some(&models_json), None, defer);
            assert_exact_parity(&st, "t1", now + 10, "", defer, "normal hit");
            assert_exact_parity(&st, "t_bot", now + 10, "", defer, "bot thread");
            assert_exact_parity(&st, "t_chat", now + 10, "", defer, "quick chat");
        }
        // Snooze expiry boundary
        let _ = keys_with_defer(&st, "t1", now + 119, "", Some(&models_json), None, true);
        assert_exact_parity(&st, "t1", now + 120, "", true, "snooze expired");
        // Allowance reset boundary & day rollover
        let _ = keys_with_defer(&st, "t1", now + 299, "", Some(&models_json), None, true);
        assert_exact_parity(&st, "t1", now + 300, "", true, "allowance reset");
        assert_exact_parity(&st, "t1", now + 86_400, "", true, "day rollover");
        // Account binding change
        let _ = keys_with_defer(&st, "t1", now, "", Some(&models_json), None, true);
        st.apply(&json!({"$":"SettingSet","key":"account.thread.t1.claude","value":"{\"id\":\"acc-1\",\"epoch\":1}","at":20}));
        assert_exact_parity(&st, "t1", now, "", true, "account bound");
        // Plan mode phases + plan ask
        st.apply(&json!({"$":"InteractionSet","thread":"t1","mode":"plan","at":21}));
        st.apply(&json!({"$":"SettingSet","key":"plan.once.t1","value":"1","at":22}));
        assert_exact_parity(&st, "t1", now, "", true, "plan armed once");
        st.apply(&json!({"$":"AskOpened","id":"ap1","thread":"t1","kind":"plan","tool":"ExitPlanMode","detail":"review","options":"","at":23}));
        assert_exact_parity(&st, "t1", now, "", true, "plan ask pending");
        st.apply(&json!({"$":"AskClosed","id":"ap1","answer":"ok","at":24}));
        assert_exact_parity(&st, "t1", now, "", true, "plan ask closed");
        // Chat move_project_targets invalidation on ProjectCreated
        let _ = keys_with_defer(&st, "t_chat", now, "", Some(&models_json), None, true);
        st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Beta","root":"/home/user/beta","at":25}));
        assert_exact_parity(&st, "t_chat", now, "", true, "chat move targets updated");
        // Failed turn why change
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"failed","at":26}));
        let _ = keys_with_defer(&st, "t1", now, "first error", Some(&models_json), None, true);
        assert_exact_parity(&st, "t1", now, "second error", true, "failed why changed");

        // Micro-benchmark: uncached vs cached keys_with_defer_arc
        let iters = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            clear_keys_cache_for_test();
            std::hint::black_box(keys_with_defer_arc(&st, "t1", now, "second error", Some(&models_json), None).unwrap());
        }
        let uncached_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let _ = keys_with_defer_arc(&st, "t1", now, "second error", Some(&models_json), None).unwrap();
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(keys_with_defer_arc(&st, "t1", now, "second error", Some(&models_json), None).unwrap());
        }
        let cached_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!("BENCH present.keys: uncached={uncached_us:.1}us cached={cached_us:.1}us speedup={:.1}x", uncached_us / cached_us.max(0.001));
    }

    #[test]
    fn usage_and_chip_arc_zero_clone_and_monotonic_id_parity() {
        let mut st = State::new();
        let now: u64 = 1_785_000_000;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/home/user/p","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"u1","project":"p1","title":"T","provider":"claude","model":"claude-opus-5-5","at":10}));
        st.apply(&json!({"$":"TurnChanged","thread":"u1","state":"running","at":now - 20}));
        let ring: Vec<String> = (0..30u64).map(|k| {
            let at = now - 3000 + k * 97;
            format!("{}/15000000/{}/{}/claude-opus-5-5", 12_000 + k * 500, 40_000 + k * 2000, at)
        }).collect();
        st.apply(&json!({"$":"SettingSet","key":"usage.u1","value":"110000/200000","at":now - 30}));
        st.apply(&json!({"$":"SettingSet","key":"tok.t.u1","value":"30/50000/800000/40000/25000/0/2500000000/30/30","at":now - 30}));
        st.apply(&json!({"$":"SettingSet","key":"tok.tm.u1","value":"claude|claude-opus-5-5\t20/30000/500000/25000/15000/0/1800000000/20/20/0/0\nclaude|claude-sonnet-5-5\t10/20000/300000/15000/10000/0/700000000/10/10/0/0","at":now - 30}));
        st.apply(&json!({"$":"SettingSet","key":"tok.tr.u1","value":ring.join(" "),"at":now - 30}));
        st.apply(&json!({"$":"SettingSet","key":"turn.last.u1","value":format!("1500/40000/2000/800/0/90000000/{}/irwotc/claude|claude-opus-5-5", now - 125),"at":now - 40}));
        st.apply(&json!({"$":"SettingSet","key":"turn.live.u1","value":"400/12000/500/200/15000000","at":now - 10}));

        USAGE_CACHE.lock().unwrap().clear();
        let (id1, arc1, chip1) = usage_and_chip_arc(&st, "u1", now);
        assert_ne!(id1, 0);
        // 1. Exact cache hit returns identical usage_id and Arc::ptr_eq (zero deep clone)
        let (id2, arc2, chip2) = usage_and_chip_arc(&st, "u1", now);
        assert_eq!(id1, id2, "cache hit must preserve usage_id");
        assert!(Arc::ptr_eq(&arc1, &arc2), "cache hit must return Arc::ptr_eq without cloning Value");
        assert_eq!(chip1, chip2);

        // 2. `ago`-only patch assigns fresh monotonic usage_id and matches cold rebuild
        let (id_ago, arc_ago, chip_ago) = usage_and_chip_arc(&st, "u1", now + 120);
        assert!(id_ago > id1, "ago patch must assign a fresh monotonic usage_id");
        assert!(!Arc::ptr_eq(&arc1, &arc_ago));
        USAGE_CACHE.lock().unwrap().clear();
        let (ref_ago, ref_chip_ago) = usage_and_chip(&st, "u1", now + 120);
        assert_eq!(*arc_ago, ref_ago, "ago patch must match fresh rebuild");
        assert_eq!(chip_ago, ref_chip_ago);

        // 3. `turn.live` streaming patch assigns fresh monotonic usage_id and matches cold rebuild
        let (id_pre, _, _) = usage_and_chip_arc(&st, "u1", now + 120);
        st.apply(&json!({"$":"SettingSet","key":"turn.live.u1","value":"900/25000/1200/400/30000000","at":now + 121}));
        let (id_live, arc_live, chip_live) = usage_and_chip_arc(&st, "u1", now + 121);
        assert!(id_live > id_pre, "turn.live patch must assign a fresh monotonic usage_id");
        USAGE_CACHE.lock().unwrap().clear();
        let (ref_live, ref_chip_live) = usage_and_chip(&st, "u1", now + 121);
        assert_eq!(*arc_live, ref_live, "turn.live patch must match fresh rebuild");
        assert_eq!(chip_live, ref_chip_live);

        // 4. Missing thread returns (0, Null, "")
        let (id_miss, arc_miss, chip_miss) = usage_and_chip_arc(&st, "no_such_thread", now);
        assert_eq!(id_miss, 0);
        assert!(arc_miss.is_null());
        assert!(chip_miss.is_empty());

        // 5. Micro-benchmark: deep-cloning usage_and_chip vs zero-clone usage_and_chip_arc on cache hit
        let _ = usage_and_chip_arc(&st, "u1", now + 121);
        let iters = 2000usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(usage_and_chip(&st, "u1", now + 121));
        }
        let clone_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(usage_and_chip_arc(&st, "u1", now + 121));
        }
        let arc_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!("BENCH present.unified.usage hit: clone={clone_us:.2}us arc={arc_us:.2}us speedup={:.1}x", clone_us / arc_us.max(0.001));
    }

    #[test]
    fn combo_cache_short_and_reset_matches_combo_for_and_benchmarks() {
        let now = 1_798_534_800u64;
        let mut st = State::new();
        let inv = json!({
            "version": 1,
            "revision": 1,
            "profiles": [
                {
                    "id": "prof1",
                    "provider": "claude",
                    "label": "alex@example.com",
                    "identity": {"email": "alex@example.com"},
                    "allowance": {
                        "state": "ok",
                        "windows": [
                            {"scope": "five_hour", "used_percent": 32.0, "resets_at": now + 1800},
                            {"scope": "seven_day", "used_percent": 65.0, "resets_at": now + 86400}
                        ]
                    }
                },
                {
                    "id": "prof2",
                    "provider": "codex",
                    "label": "Work",
                    "identity": {"email": "work@example.com"},
                    "allowance": {
                        "state": "ok",
                        "windows": [{"scope": "five_hour", "used_percent": 15.0, "resets_at": now + 900}]
                    }
                }
            ]
        });
        st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv.to_string(),"at":now}));
        st.apply(&json!({"$":"SettingSet","key":"allowance.claude","value":json!({"provider":"claude","email":"cli@example.com","windows":[{"scope":"five_hour","used_percent":20.0,"resets_at":now + 3600},{"scope":"opus","used_percent":75.0,"resets_at":now + 7200}]}).to_string(),"at":now}));
        st.apply(&json!({"$":"SettingSet","key":"allowance.codex","value":json!({"provider":"codex","windows":[{"scope":"five_hour","used_percent":40.0,"resets_at":now + 1200}]}).to_string(),"at":now}));
        st.apply(&json!({"$":"SettingSet","key":"allowance.grok","value":json!({"provider":"grok","windows":[{"scope":"seven_day","used_percent":19.0,"resets_at":now + 5000}]}).to_string(),"at":now}));

        let providers = [
            ("claude", "claude-opus-5-5"),
            ("claude", "claude-sonnet-5-5"),
            ("codex", "gpt-5.4"),
            ("grok", "grok-4.7"),
            ("antigravity", "gemini-4-neon"),
        ];
        let mut ids = Vec::with_capacity(3000);
        for i in 0..3000usize {
            let tid = format!("t_{i:04}");
            let (prov, model) = providers[i % providers.len()];
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p0","title":format!("Thread {i}"),"provider":prov,"model":model,"at":now - 100}));
            if i % 7 == 0 && prov == "claude" {
                st.apply(&json!({"$":"SettingSet","key":format!("account.thread.{tid}.claude"),"value":json!({"id":"prof1"}).to_string(),"at":now}));
            } else if i % 11 == 0 && prov == "codex" {
                st.apply(&json!({"$":"SettingSet","key":format!("account.thread.{tid}.codex"),"value":json!({"id":"prof2"}).to_string(),"at":now}));
            }
            if i % 5 == 0 {
                st.apply(&json!({"$":"SettingSet","key":format!("effort.{tid}"),"value":"high","at":now}));
            }
            if i % 13 == 0 {
                st.apply(&json!({"$":"SettingSet","key":format!("speed.{tid}"),"value":"fast","at":now}));
            }
            if i % 17 == 0 {
                st.apply(&json!({"$":"SettingSet","key":format!("plan.once.{tid}"),"value":"1","at":now}));
            }
            ids.push(tid);
        }
        // Include a missing thread id for edge-case parity.
        ids.push("t_missing".to_string());

        let mut c_ref = ComboCache::new(&st, now);
        let mut c_fast = ComboCache::new(&st, now);
        let mut kbuf = String::with_capacity(64);
        for id in &ids {
            let v = c_ref.combo_for(&st, id);
            let exp_short = v["short"].as_str().unwrap_or("").to_string();
            let exp_reset = v["resets_at"].as_u64();
            let (got_short, got_reset) = c_fast.short_and_reset_for(&st, id, &mut kbuf);
            assert_eq!(got_short, exp_short, "short mismatch for {id}");
            assert_eq!(got_reset, exp_reset, "resets_at mismatch for {id}");
            assert_eq!(plan_mode_with_buf(&st, id, &mut kbuf), plan_mode(&st, id), "plan_mode mismatch for {id}");
        }

        let t0 = std::time::Instant::now();
        let mut c0 = ComboCache::new(&st, now);
        for id in &ids {
            let v = c0.combo_for(&st, id);
            std::hint::black_box((v["short"].as_str(), v["resets_at"].as_u64()));
        }
        let before_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = std::time::Instant::now();
        let mut c1 = ComboCache::new(&st, now);
        for id in &ids {
            std::hint::black_box(c1.short_and_reset_for(&st, id, &mut kbuf));
        }
        let after_ms = t1.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "BENCH ComboCache (3000 threads): combo_for={before_ms:.3}ms -> short_and_reset_for={after_ms:.3}ms ({:.2}x)",
            before_ms / after_ms.max(0.001)
        );
    }
}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
pub(crate) fn census(meter: &crate::memory_meter::Run) {
    *USAGE_CACHE.lock().unwrap() = Vec::new();
    *PROJECT_USAGE_CACHE.lock().unwrap() = Vec::new();
    *KID_ROLLUP_CACHE.lock().unwrap() = Vec::new();
    *KEYS_CACHE.lock().unwrap() = Vec::new();
    meter.sample("without_usage");
}
