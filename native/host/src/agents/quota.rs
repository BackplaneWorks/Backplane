//! Optional unattended usage-window stop threshold (OFF / disabled by default).
//!
//! Global settings (both empty / "0" / "off" by default):
//! - `quota.stop.five_hour_pct`: integer 1..=99 — pause unattended agents when the account's
//!   5-hour window reaches this percentage used (keeping `100 - N%` in reserve).
//! - `quota.stop.weekly_pct`: integer 1..=99 — pause unattended agents when the account's
//!   weekly window reaches this percentage used.
//!
//! Per-thread state:
//! - `quota.stop.override.<thread>`: empty = follow global settings; `"off"` / `"unlimited"` =
//!   bypass for this thread; JSON `{"until": <unix_s>}` = bypass until that window resets.
//! - `quota.stop.paused.<thread>`: JSON `{"window":"five_hour"|"weekly","label":..,"used_pct":..,
//!   "limit_pct":..,"resets_at":..,"provider":..,"at":..}`, empty when not paused.
//!
//! When disabled (the default), nothing is paused and `thread.quota` is `null` (zero UI clutter).
use serde_json::{json, Value};

/// Global unattended 5-hour usage stop threshold in percent (1..=99; empty or "0" = off).
pub const FIVE_HOUR_KEY: &str = "quota.stop.five_hour_pct";
/// Global unattended weekly usage stop threshold in percent (1..=99; empty or "0" = off).
pub const WEEKLY_KEY: &str = "quota.stop.weekly_pct";
/// Global default thinking effort for delegated tasks/subagents when none is specified explicitly ("" = inherit, "low" | "medium" | "high").
pub const TASK_EFFORT_KEY: &str = "task.effort.default";

/// Settings form field names (`@f.q5h`, `@f.qwk`).
pub const FIVE_HOUR_FIELD: &str = "q5h";
pub const WEEKLY_FIELD: &str = "qwk";
/// Settings action names (`quota-stop-5h`, `quota-stop-weekly`, `plan-guardrail`).
pub const FIVE_HOUR_ACTION: &str = "quota-stop-5h";
pub const WEEKLY_ACTION: &str = "quota-stop-weekly";
pub const PRESET_ACTION: &str = "plan-guardrail";

/// Parse and normalize `task.effort.default` (empty/"inherit"/"auto"/"off" -> "", else "low" | "medium" | "high").
pub fn parse_task_effort(raw: &str) -> Result<&'static str, &'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "inherit" | "auto" | "off" | "default" => Ok(""),
        "low" => Ok("low"),
        "med" | "medium" => Ok("medium"),
        "high" => Ok("high"),
        _ => Err("Choose inherit, low, medium, or high."),
    }
}

/// Lenient stored reader for `task.effort.default`.
pub fn stored_task_effort(raw: &str) -> &'static str {
    parse_task_effort(raw).unwrap_or("")
}

/// Effective effort for a delegated subagent: explicit effort always wins; otherwise apply `task.effort.default` if set.
pub fn resolve_delegated_effort(explicit: &str, default_raw: &str) -> String {
    let e = explicit.trim();
    if !e.is_empty() {
        return e.to_string();
    }
    stored_task_effort(default_raw).to_string()
}

/// One-click guardrail preset entries as `(setting_key, value)` pairs.
/// Returns `None` for unknown preset names.
pub fn preset_entries(name: &str) -> Option<[(&'static str, &'static str); 4]> {
    use super::budget::DEFAULT_KEY as BUDGET_KEY;
    match name.trim().to_ascii_lowercase().as_str() {
        "small" => Some([
            (FIVE_HOUR_KEY, "80"),
            (WEEKLY_KEY, "85"),
            (BUDGET_KEY, "2"),
            (TASK_EFFORT_KEY, "medium"),
        ]),
        "balanced" => Some([
            (FIVE_HOUR_KEY, "90"),
            (WEEKLY_KEY, "90"),
            (BUDGET_KEY, "5"),
            (TASK_EFFORT_KEY, "medium"),
        ]),
        "off" => Some([
            (FIVE_HOUR_KEY, ""),
            (WEEKLY_KEY, ""),
            (BUDGET_KEY, ""),
            (TASK_EFFORT_KEY, ""),
        ]),
        _ => None,
    }
}

/// Which one-click preset matches the current guardrail settings (`"small"`, `"balanced"`, `"off"`, or `"custom"`).
pub fn active_preset(q5h_raw: &str, qwk_raw: &str, budget_raw: &str, task_effort_raw: &str) -> &'static str {
    let q5 = parse_pct_stored(q5h_raw);
    let qw = parse_pct_stored(qwk_raw);
    let bdg = super::budget::parse_usd_nano(budget_raw);
    let eff = stored_task_effort(task_effort_raw);
    match (q5, qw, bdg, eff) {
        (None, None, None, "") => "off",
        (Some(80), Some(85), Some(2_000_000_000), "medium") => "small",
        (Some(90), Some(90), Some(5_000_000_000), "medium") => "balanced",
        _ => "custom",
    }
}

/// Compact human-readable summary of the active plan guardrails for Settings > Usage & Threads.
pub fn guardrails_summary(q5h_raw: &str, qwk_raw: &str, budget_raw: &str, task_effort_raw: &str) -> String {
    let q5 = parse_pct_stored(q5h_raw);
    let qw = parse_pct_stored(qwk_raw);
    let bdg = super::budget::parse_usd_nano(budget_raw);
    let eff = stored_task_effort(task_effort_raw);
    if q5.is_none() && qw.is_none() && bdg.is_none() && eff.is_empty() {
        return "Quota stop: off · Task budget: off · Subagent effort: inherit. Pick a preset below to protect smaller plans before unattended runs drain quota.".into();
    }
    let q_s = match (q5, qw) {
        (Some(a), Some(b)) => format!("5-hour {a}%, weekly {b}%"),
        (Some(a), None) => format!("5-hour {a}%"),
        (None, Some(b)) => format!("weekly {b}%"),
        (None, None) => "off".into(),
    };
    let b_s = bdg.map(super::budget::format_cap).unwrap_or_else(|| "off".into());
    let e_s = if eff.is_empty() { "inherit" } else { eff };
    format!("Quota stop: {q_s} · Default task budget: {b_s} · Subagent effort: {e_s}.")
}

pub const BAD: &str = "Enter a percentage from 1 to 99 (for example 80 or 80%), or leave empty for off.";

pub fn override_key(thread: &str) -> String { format!("quota.stop.override.{thread}") }
pub fn paused_key(thread: &str) -> String { format!("quota.stop.paused.{thread}") }

/// Which usage window triggered a quota stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    FiveHour,
    Weekly,
}

impl WindowKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WindowKind::FiveHour => "five_hour",
            WindowKind::Weekly => "weekly",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WindowKind::FiveHour => "5-hour",
            WindowKind::Weekly => "weekly",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "five_hour" => Some(WindowKind::FiveHour),
            "weekly" | "seven_day" => Some(WindowKind::Weekly),
            _ => None,
        }
    }
}

/// A live account usage window that reached or exceeded its configured stop threshold.
#[derive(Debug, Clone, PartialEq)]
pub struct Breach {
    pub window: WindowKind,
    pub used_pct: u64,
    pub limit_pct: u64,
    pub resets_at: u64,
    pub provider: String,
}

/// Parse a percentage threshold string (e.g. "80", "80%", "off", "").
/// Returns `Ok(None)` for empty / "0" / "off" / "none" / "disabled" (off).
/// Returns `Ok(Some(1..=99))` for valid stop percentages.
/// Returns `Err(BAD)` for negative, >= 100, fractional, or non-numeric inputs.
pub fn parse_pct(raw: &str) -> Result<Option<u64>, &'static str> {
    let t = raw.trim();
    if t.is_empty()
        || t.eq_ignore_ascii_case("off")
        || t.eq_ignore_ascii_case("none")
        || t.eq_ignore_ascii_case("disabled")
    {
        return Ok(None);
    }
    let t = t.strip_suffix('%').unwrap_or(t).trim();
    if t.is_empty() || t.starts_with('-') || t.starts_with('+') || !t.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD);
    }
    let n: u64 = t.parse().map_err(|_| BAD)?;
    if n == 0 {
        return Ok(None);
    }
    if n >= 100 {
        return Err(BAD);
    }
    Ok(Some(n))
}

/// Lenient parse for stored settings: returns `None` (off) for empty/0/off/invalid.
pub fn parse_pct_stored(raw: &str) -> Option<u64> { parse_pct(raw).ok().flatten() }

/// Validate Settings input: returns `Ok("")` for off, `Ok("<n>")` for 1..=99.
pub fn validate_input(raw: &str) -> Result<String, &'static str> {
    match parse_pct(raw)? {
        None => Ok(String::new()),
        Some(n) => Ok(n.to_string()),
    }
}

/// Settings action handler for `quota-stop-5h` / `quota-stop-weekly`.
pub fn settings_act(value: &str, typed: &str) -> Result<String, &'static str> {
    match value {
        "save" => validate_input(typed),
        "off" | "" => Ok(String::new()),
        preset => validate_input(preset),
    }
}

/// Whether a per-thread override is currently active at `now_s`.
pub fn override_active(raw: &str, now_s: u64) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return false;
    }
    if t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("unlimited") || t.eq_ignore_ascii_case("bypass") {
        return true;
    }
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        if let Some(until) = v["until"].as_u64() {
            return until == 0 || now_s < until;
        }
    }
    false
}

/// Build the per-thread override value for "Continue anyway":
/// if a future reset time is known, bypasses until that reset; otherwise bypasses for the thread.
pub fn continue_override_value(paused_setting: &str, now_s: u64) -> String {
    let resets_at = serde_json::from_str::<Value>(paused_setting)
        .ok()
        .and_then(|v| v["resets_at"].as_u64())
        .unwrap_or(0);
    if resets_at > now_s {
        json!({"until": resets_at}).to_string()
    } else {
        "off".to_string()
    }
}

/// Resolve the allowance snapshot for a thread (bound named profile's allowance, else default `allowance.<provider>`).
pub fn thread_allowance(get: &dyn Fn(&str) -> String, thread: &str, provider: &str) -> Value {
    let p = if provider.is_empty() { "claude" } else { provider };
    let bound = serde_json::from_str::<Value>(&get(&format!("account.thread.{thread}.{p}")))
        .ok()
        .and_then(|b| b["id"].as_str().map(str::to_string))
        .unwrap_or_default();
    if bound.is_empty() {
        return serde_json::from_str(&get(&format!("allowance.{p}"))).unwrap_or(Value::Null);
    }
    let profile = serde_json::from_str::<Value>(&get("accounts.inventory"))
        .ok()
        .and_then(|v| v["profiles"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .find(|pr| pr["id"].as_str() == Some(bound.as_str()))
        .unwrap_or(Value::Null);
    let mut a = profile["allowance"].clone();
    if a.is_object() {
        a["provider"] = json!(p);
    }
    a
}

/// Classify a window object from an allowance snapshot as 5-hour or weekly, if applicable.
fn window_kind(w: &Value) -> Option<WindowKind> {
    let scope = w["scope"].as_str().unwrap_or("");
    let mins = w["duration_minutes"]
        .as_f64()
        .or_else(|| w["window_minutes"].as_f64())
        .map(|m| m.round() as u64);
    let label = w["label"].as_str().unwrap_or("").to_lowercase();

    if scope == "five_hour"
        || scope.starts_with("five_hour_")
        || mins == Some(300)
        || label.contains("5-hour")
        || label.contains("five hour")
        || label.contains("5 hour")
    {
        return Some(WindowKind::FiveHour);
    }
    if scope == "seven_day"
        || scope.starts_with("seven_day_")
        || matches!(scope, "opus" | "sonnet")
        || mins == Some(10080)
        || (scope == "shared" && mins != Some(300))
        || label.contains("weekly")
        || label.contains("7-day")
    {
        return Some(WindowKind::Weekly);
    }
    None
}

/// Whether window `w` applies to `(provider, model)` (matches `present/keys.rs` semantics).
fn window_applies(w: &Value, provider: &str, model_lower: &str) -> bool {
    let scope = w["scope"].as_str().unwrap_or("");
    match crate::present::keys::binds(w, model_lower) {
        Some(b) => b,
        None => {
            provider != "claude"
                || matches!(scope, "shared" | "five_hour" | "seven_day")
                || (matches!(scope, "opus" | "seven_day_opus") && model_lower.contains("opus"))
                || (matches!(scope, "sonnet" | "seven_day_sonnet") && model_lower.contains("sonnet"))
        }
    }
}

/// Check an allowance snapshot against configured 5-hour and weekly stop thresholds.
/// Returns `None` when both thresholds are off, when no active window applies, or when usage is below thresholds.
pub fn check_snapshot(
    snapshot: &Value,
    provider: &str,
    model: &str,
    five_hour_limit: Option<u64>,
    weekly_limit: Option<u64>,
    now_s: u64,
) -> Option<Breach> {
    if five_hour_limit.is_none() && weekly_limit.is_none() {
        return None;
    }
    let p = if provider.is_empty() { "claude" } else { provider };
    if snapshot["provider"].as_str().is_some_and(|sp| !sp.is_empty() && sp != p) {
        return None;
    }
    let state = snapshot["state"].as_str().unwrap_or("");
    if !state.is_empty() && state != "ok" && state != "stale" {
        return None;
    }
    let ml = model.to_lowercase();
    let mut best: Option<Breach> = None;
    for w in snapshot["windows"].as_array().map(Vec::as_slice).unwrap_or_default() {
        if !window_applies(w, p, &ml) {
            continue;
        }
        let resets_at = w["resets_at"].as_f64().map(|r| r as u64).unwrap_or(0);
        if (state == "stale" && resets_at == 0) || (resets_at > 0 && resets_at <= now_s) {
            continue;
        }
        let Some(kind) = window_kind(w) else { continue };
        let Some(lim) = (match kind {
            WindowKind::FiveHour => five_hour_limit,
            WindowKind::Weekly => weekly_limit,
        }) else {
            continue;
        };
        let used = w["used_percent"]
            .as_f64()
            .or_else(|| w["used_permille"].as_f64().map(|pm| pm / 10.0));
        let Some(used) = used.filter(|u| (0.0..=100.0).contains(u)) else { continue };
        if used >= lim as f64 {
            let cand = Breach {
                window: kind,
                used_pct: used.round().clamp(0.0, 100.0) as u64,
                limit_pct: lim,
                resets_at,
                provider: p.to_string(),
            };
            let replace = match &best {
                None => true,
                Some(cur) => cand.resets_at > cur.resets_at || (cand.resets_at == cur.resets_at && cand.window == WindowKind::Weekly && cur.window == WindowKind::FiveHour),
            };
            if replace {
                best = Some(cand);
            }
        }
    }
    best
}

/// Check whether a thread should pause before starting an unattended turn.
pub fn check_thread(
    get: &dyn Fn(&str) -> String,
    thread: &str,
    provider: &str,
    model: &str,
    now_s: u64,
) -> Option<Breach> {
    if !crate::agents::budget::enabled(&get(crate::agents::budget::ENABLED_KEY)) {
        return None;
    }
    let five_lim = parse_pct_stored(&get(FIVE_HOUR_KEY));
    let week_lim = parse_pct_stored(&get(WEEKLY_KEY));
    if five_lim.is_none() && week_lim.is_none() {
        return None;
    }
    if override_active(&get(&override_key(thread)), now_s) {
        return None;
    }
    let snap = thread_allowance(get, thread, provider);
    check_snapshot(&snap, provider, model, five_lim, week_lim, now_s)
}

/// Serialized JSON value stored in `quota.stop.paused.<thread>`.
pub fn paused_value(b: &Breach, at: u64) -> String {
    json!({
        "window": b.window.as_str(),
        "label": b.window.label(),
        "used_pct": b.used_pct,
        "limit_pct": b.limit_pct,
        "resets_at": b.resets_at,
        "provider": b.provider,
        "at": at,
    })
    .to_string()
}

/// Whether `paused_setting` already records a pause for the same window, threshold, and reset time.
pub fn paused_matches(paused_setting: &str, b: &Breach) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(paused_setting) else { return false };
    v["window"].as_str() == Some(b.window.as_str())
        && v["limit_pct"].as_u64() == Some(b.limit_pct)
        && v["resets_at"].as_u64().unwrap_or(0) == b.resets_at
}

/// Events emitted when an unattended turn pauses at the quota stop threshold.
pub fn pause_events(thread: &str, b: &Breach, at: u64, act_id: String, reset_text: &str) -> Vec<Value> {
    let reset_part = if reset_text.is_empty() {
        String::new()
    } else {
        format!("; resets {reset_text}")
    };
    let summary = format!(
        "Unattended turns paused at {}% of {} usage limit ({}% used{}).",
        b.limit_pct,
        b.window.label(),
        b.used_pct,
        reset_part,
    );
    vec![
        json!({"$": "SettingSet", "key": paused_key(thread), "value": paused_value(b, at), "at": at}),
        json!({"$": "ActivityLogged", "thread": thread, "act": act_id, "tone": "warn", "kind": "quota", "summary": summary, "at": at}),
    ]
}

/// The thread's non-destructive quota-stop prompt (`thread.quota`):
/// `null` when quota stop is off, overridden, the window has reset, or the thread is not paused.
pub fn picture(
    paused_setting: &str,
    five_raw: &str,
    week_raw: &str,
    override_raw: &str,
    now_s: u64,
    reset_clock: &dyn Fn(u64) -> String,
) -> Value {
    if paused_setting.is_empty() || override_active(override_raw, now_s) {
        return Value::Null;
    }
    let Ok(v) = serde_json::from_str::<Value>(paused_setting) else {
        return Value::Null;
    };
    let Some(kind) = v["window"].as_str().and_then(WindowKind::parse) else {
        return Value::Null;
    };
    let active_limit = match kind {
        WindowKind::FiveHour => parse_pct_stored(five_raw),
        WindowKind::Weekly => parse_pct_stored(week_raw),
    };
    let Some(limit_pct) = active_limit else {
        return Value::Null;
    };
    let used_pct = v["used_pct"].as_u64().unwrap_or(0);
    if used_pct < limit_pct {
        return Value::Null;
    }
    let resets_at = v["resets_at"].as_u64().unwrap_or(0);
    if resets_at > 0 && now_s >= resets_at {
        return Value::Null;
    }
    let reserve_pct = 100u64.saturating_sub(limit_pct);
    let reset_str = if resets_at > 0 { reset_clock(resets_at) } else { String::new() };
    let text = if reset_str.is_empty() {
        format!(
            "Account {} usage is at {used_pct}% (keeping {reserve_pct}% in reserve). Unattended turns are paused until the window resets or you continue anyway.",
            kind.label()
        )
    } else {
        format!(
            "Account {} usage is at {used_pct}% (resets {reset_str}, keeping {reserve_pct}% in reserve). Unattended turns are paused until reset or you continue anyway.",
            kind.label()
        )
    };
    json!({
        "head": format!("Paused at {limit_pct}% of {} usage limit", kind.label()),
        "text": text,
        "window": kind.as_str(),
        "usedPct": used_pct,
        "limitPct": limit_pct,
        "resetsAt": resets_at,
        "at": v["at"],
        "buttons": [
            {"label": "Continue anyway", "action": "quota-continue", "value": "", "primary": true},
            {"label": "Stop", "action": "quota-stop", "value": "", "primary": false},
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn default_off_and_parsing() {
        assert_eq!(parse_pct(""), Ok(None));
        assert_eq!(parse_pct("0"), Ok(None));
        assert_eq!(parse_pct("off"), Ok(None));
        assert_eq!(parse_pct("OFF"), Ok(None));
        assert_eq!(parse_pct("50"), Ok(Some(50)));
        assert_eq!(parse_pct("80%"), Ok(Some(80)));
        assert_eq!(parse_pct(" 99% "), Ok(Some(99)));
        assert_eq!(parse_pct("1"), Ok(Some(1)));
        assert!(parse_pct("100").is_err());
        assert!(parse_pct("101").is_err());
        assert!(parse_pct("-10").is_err());
        assert!(parse_pct("50.5").is_err());
        assert!(parse_pct("abc").is_err());

        // Off by default never triggers even at 99% usage.
        let snap = json!({
            "provider": "claude",
            "state": "ok",
            "windows": [
                {"scope": "five_hour", "used_percent": 99.0, "resets_at": 2000},
                {"scope": "seven_day", "used_percent": 99.0, "resets_at": 9000}
            ]
        });
        assert_eq!(check_snapshot(&snap, "claude", "opus", None, None, 1000), None);
    }

    #[test]
    fn five_hour_and_weekly_threshold_gating() {
        let snap = json!({
            "provider": "claude",
            "state": "ok",
            "windows": [
                {"scope": "five_hour", "used_percent": 55.0, "resets_at": 2000},
                {"scope": "seven_day", "used_percent": 82.0, "resets_at": 9000}
            ]
        });
        // Below 5-hour threshold (60%), weekly off -> allowed
        assert_eq!(check_snapshot(&snap, "claude", "opus", Some(60), None, 1000), None);
        // At/above 5-hour threshold (50%) -> breached on FiveHour
        let b5 = check_snapshot(&snap, "claude", "opus", Some(50), None, 1000).unwrap();
        assert_eq!(b5.window, WindowKind::FiveHour);
        assert_eq!(b5.used_pct, 55);
        assert_eq!(b5.limit_pct, 50);
        assert_eq!(b5.resets_at, 2000);

        // Weekly threshold (80%) breached on Weekly
        let bw = check_snapshot(&snap, "claude", "opus", Some(60), Some(80), 1000).unwrap();
        assert_eq!(bw.window, WindowKind::Weekly);
        assert_eq!(bw.used_pct, 82);
        assert_eq!(bw.limit_pct, 80);
        assert_eq!(bw.resets_at, 9000);

        // Expired window (now_s >= resets_at) does not block
        assert_eq!(check_snapshot(&snap, "claude", "opus", Some(50), None, 2000), None);
        // Stale snapshot without a reset timestamp does not block indefinitely
        let stale_no_reset = json!({"provider":"claude","state":"stale","windows":[{"scope":"five_hour","used_percent":95.0}]});
        assert_eq!(check_snapshot(&stale_no_reset, "claude", "opus", Some(50), None, 1000), None);

        // Claude live CLI stream uses scope "shared" + duration_minutes 300 / 10080 + used_permille
        let stream_snap = json!({
            "provider": "claude",
            "state": "ok",
            "windows": [
                {"scope": "shared", "duration_minutes": 300, "used_permille": 760, "resets_at": 3000},
                {"scope": "shared", "duration_minutes": 10080, "used_permille": 400, "resets_at": 9000}
            ]
        });
        let bs = check_snapshot(&stream_snap, "claude", "sonnet", Some(75), Some(80), 1000).unwrap();
        assert_eq!(bs.window, WindowKind::FiveHour);
        assert_eq!(bs.used_pct, 76);
    }

    #[test]
    fn thread_check_named_profile_and_override_resume() {
        let mut map: HashMap<String, String> = HashMap::new();
        map.insert(FIVE_HOUR_KEY.into(), "50".into());
        map.insert("account.thread.t1.claude".into(), json!({"id": "p1", "epoch": 1}).to_string());
        map.insert(
            "accounts.inventory".into(),
            json!({
                "profiles": [{
                    "id": "p1",
                    "provider": "claude",
                    "allowance": {
                        "state": "ok",
                        "windows": [{"scope": "five_hour", "used_percent": 65.0, "resets_at": 5000}]
                    }
                }]
            })
            .to_string(),
        );
        let get = |k: &str| map.get(k).cloned().unwrap_or_default();

        // Breaches before override
        let b = check_thread(&get, "t1", "claude", "opus", 1000).unwrap();
        assert_eq!(b.window, WindowKind::FiveHour);
        assert_eq!(b.used_pct, 65);

        // Continue anyway creates time-bounded override until resets_at
        let paused = paused_value(&b, 1000);
        let ov = continue_override_value(&paused, 1000);
        assert!(override_active(&ov, 1000));
        assert!(override_active(&ov, 4999));
        assert!(!override_active(&ov, 5000), "override expires when window resets");

        map.insert(override_key("t1"), ov);
        let get2 = |k: &str| map.get(k).cloned().unwrap_or_default();
        assert_eq!(check_thread(&get2, "t1", "claude", "opus", 1000), None);

        // Master limits.budgets = off bypasses quota stop even with no per-thread override
        map.remove(&override_key("t1"));
        map.insert(crate::agents::budget::ENABLED_KEY.into(), "off".into());
        let get3 = |k: &str| map.get(k).cloned().unwrap_or_default();
        assert_eq!(check_thread(&get3, "t1", "claude", "opus", 1000), None);
    }

    #[test]
    fn picture_hidden_when_off_or_overridden_or_reset() {
        let b = Breach {
            window: WindowKind::FiveHour,
            used_pct: 82,
            limit_pct: 80,
            resets_at: 5000,
            provider: "claude".into(),
        };
        let paused = paused_value(&b, 1000);
        let clk = |_: u64| "14:00".to_string();

        // Hidden when off
        assert!(picture(&paused, "", "", "", 1000, &clk).is_null());
        // Shown when paused and threshold active
        let p = picture(&paused, "80", "", "", 1000, &clk);
        assert_eq!(p["head"], "Paused at 80% of 5-hour usage limit");
        assert!(p["text"].as_str().unwrap().contains("82%"));
        assert!(p["text"].as_str().unwrap().contains("14:00"));
        let acts: Vec<&str> = p["buttons"].as_array().unwrap().iter().map(|b| b["action"].as_str().unwrap()).collect();
        assert_eq!(acts, ["quota-continue", "quota-stop"]);
        // Hidden when threshold raised above used_pct
        assert!(picture(&paused, "90", "", "", 1000, &clk).is_null());
        // Hidden when overridden
        assert!(picture(&paused, "80", "", "off", 1000, &clk).is_null());
        // Hidden once window resets
        assert!(picture(&paused, "80", "", "", 5000, &clk).is_null());
    }

    #[test]
    fn small_plan_presets_and_subagent_effort_helpers_work() {
        assert_eq!(active_preset("", "", "", ""), "off");
        assert_eq!(active_preset("80", "85", "2", "medium"), "small");
        assert_eq!(active_preset("90", "90", "$5", "med"), "balanced");
        assert_eq!(active_preset("75", "", "5", ""), "custom");

        let small = preset_entries("small").unwrap();
        assert_eq!(
            small,
            [
                (FIVE_HOUR_KEY, "80"),
                (WEEKLY_KEY, "85"),
                (crate::agents::budget::DEFAULT_KEY, "2"),
                (TASK_EFFORT_KEY, "medium"),
            ]
        );
        assert!(preset_entries("unknown").is_none());

        assert_eq!(parse_task_effort("inherit"), Ok(""));
        assert_eq!(parse_task_effort("MED"), Ok("medium"));
        assert!(parse_task_effort("xhigh").is_err());

        assert_eq!(resolve_delegated_effort("xhigh", "medium"), "xhigh");
        assert_eq!(resolve_delegated_effort("", "medium"), "medium");
        assert_eq!(resolve_delegated_effort("", ""), "");

        assert!(guardrails_summary("", "", "", "").contains("Pick a preset"));
        assert_eq!(
            guardrails_summary("80", "85", "2", "medium"),
            "Quota stop: 5-hour 80%, weekly 85% · Default task budget: $2 · Subagent effort: medium."
        );
    }
}
