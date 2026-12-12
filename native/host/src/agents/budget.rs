//! Optional per-task / per-thread spend budget (OFF / unlimited by default).
//!
//! Global default: `task.budget.default_usd` (empty or "0" = off/unlimited).
//! Per-thread override: `task.budget.thread.<thread>` (empty = inherit global default;
//! "off" / "unlimited" = unlimited for this thread; positive USD string = cap for this thread).
//! Pause state: `task.budget.paused.<thread>` (JSON `{"spent_nano":..,"limit_nano":..,"at":..}`,
//! empty when not paused). When an effective budget is reached, autonomous turns pause and the
//! thread shows a non-destructive prompt ("Task budget of $X reached — Raise budget / Continue
//! unlimited / Stop"). When the setting is off (the default), nothing is paused and no budget UI
//! is shown.
use crate::present::tokstats;
use serde_json::{json, Value};

/// Master switch for hub-enforced budgets and limits ("on" by default; "off" disables all
/// swarm/room budgets, room post/hop caps, per-task spend budgets, and unattended usage stops).
pub const ENABLED_KEY: &str = "limits.budgets";
/// Global default per-task budget in USD (empty or "0" = off/unlimited).
pub const DEFAULT_KEY: &str = "task.budget.default_usd";

/// Whether hub-enforced budgets and limits are active (default `true`; only `"off"` disables them).
pub fn enabled(raw: &str) -> bool { !raw.trim().eq_ignore_ascii_case("off") }
/// Settings form field name for custom dollar input (`@f.tbudget`).
pub const FIELD: &str = "tbudget";
/// Settings action name (`task-budget`).
pub const ACTION: &str = "task-budget";
/// Nano-dollars per US dollar (matches `present::tokstats::usd` and `TurnUsage.cost`).
pub const NANO_PER_USD: u64 = 1_000_000_000;
/// Maximum allowed budget in USD ($100,000).
pub const MAX_USD: u64 = 100_000;
pub const BAD: &str = "Enter a positive dollar amount (for example 5 or 12.50), or leave empty for unlimited.";

pub fn thread_key(thread: &str) -> String { format!("task.budget.thread.{thread}") }
pub fn paused_key(thread: &str) -> String { format!("task.budget.paused.{thread}") }

/// Parse a USD string (e.g. "5", "$12.50", "0.25") into nano-dollars.
/// Returns `Ok(None)` for empty / "0" / "off" / "unlimited" (meaning off/unlimited).
/// Returns `Err(BAD)` for negative, non-numeric, or out-of-range values.
pub fn parse_usd(raw: &str) -> Result<Option<u64>, &'static str> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("unlimited") {
        return Ok(None);
    }
    let t = t.strip_prefix('$').unwrap_or(t).trim();
    if t.is_empty() || t.starts_with('-') || t.starts_with('+') {
        return Err(BAD);
    }
    let mut parts = t.split('.');
    let whole_s = parts.next().unwrap_or("");
    let frac_s = parts.next();
    if parts.next().is_some() {
        return Err(BAD);
    }
    if whole_s.is_empty() && frac_s.map_or(true, str::is_empty) {
        return Err(BAD);
    }
    if !whole_s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD);
    }
    let whole: u64 = if whole_s.is_empty() { 0 } else { whole_s.parse().map_err(|_| BAD)? };
    let mut frac_nano: u64 = 0;
    if let Some(f) = frac_s {
        if !f.bytes().all(|b| b.is_ascii_digit()) {
            return Err(BAD);
        }
        // Take up to 9 fractional digits (nano-dollars); ignore digits beyond 9.
        let mut mul: u64 = 100_000_000;
        for b in f.bytes().take(9) {
            frac_nano += u64::from(b - b'0') * mul;
            mul /= 10;
        }
    }
    if whole == 0 && frac_nano == 0 {
        return Ok(None);
    }
    if whole > MAX_USD || (whole == MAX_USD && frac_nano > 0) {
        return Err(BAD);
    }
    Ok(Some(whole * NANO_PER_USD + frac_nano))
}

/// Lenient parse for stored settings: returns `None` (unlimited) for empty/off/0/invalid.
pub fn parse_usd_nano(raw: &str) -> Option<u64> { parse_usd(raw).ok().flatten() }

/// Format a nano-dollar amount as a clean canonical USD number without `$` (e.g. "5", "2.50", "0.25").
pub fn canonical_usd(nano: u64) -> String {
    let whole = nano / NANO_PER_USD;
    let rem = nano % NANO_PER_USD;
    if rem == 0 {
        whole.to_string()
    } else if rem % 10_000_000 == 0 {
        format!("{whole}.{:02}", rem / 10_000_000)
    } else {
        let cents = (nano + 5_000_000) / 10_000_000;
        if cents == 0 {
            format!("0.{:04}", (nano / 100_000).max(1))
        } else if cents % 100 == 0 {
            (cents / 100).to_string()
        } else {
            format!("{}.{:02}", cents / 100, cents % 100)
        }
    }
}

/// Format a budget cap for display (e.g. "$5", "$2.50").
pub fn format_cap(nano: u64) -> String { format!("${}", canonical_usd(nano)) }

/// Validate user input for Settings or per-thread override.
/// Returns `Ok("")` for empty / "0" / "off" / "unlimited", `Ok(canonical)` for a positive cap.
pub fn validate_input(raw: &str) -> Result<String, &'static str> {
    match parse_usd(raw)? {
        None => Ok(String::new()),
        Some(nano) => Ok(canonical_usd(nano)),
    }
}

/// Effective per-thread budget limit in nano-dollars, or `None` when off/unlimited.
/// A thread override of `"off"` or `"unlimited"` explicitly disables a global default.
pub fn effective_limit_nano(default_raw: &str, thread_raw: &str) -> Option<u64> {
    let t = thread_raw.trim();
    if t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("unlimited") {
        return None;
    }
    if !t.is_empty() {
        return parse_usd_nano(t);
    }
    parse_usd_nano(default_raw)
}

/// Effective per-thread budget limit respecting the master `limits.budgets` toggle.
pub fn effective_limit_nano_when(budgets_on: bool, default_raw: &str, thread_raw: &str) -> Option<u64> {
    if !budgets_on {
        return None;
    }
    effective_limit_nano(default_raw, thread_raw)
}

/// Whether `spent_nano` has reached or exceeded the effective budget limit.
pub fn reached(spent_nano: u64, limit_nano: Option<u64>) -> bool {
    limit_nano.map_or(false, |lim| lim > 0 && spent_nano >= lim)
}

/// Suggested next raised cap (canonical USD string without `$`), always strictly above
/// `max(spent_nano, limit_nano)`.
pub fn next_raise_usd(spent_nano: u64, limit_nano: u64) -> String {
    let base = spent_nano.max(limit_nano);
    let doubled = limit_nano.saturating_mul(2);
    let target = doubled.max(base.saturating_add(NANO_PER_USD));
    let cap_nano = MAX_USD * NANO_PER_USD;
    let clamped = target.min(cap_nano);
    // Round up to whole dollars when >= $1 so the button label reads cleanly ("Raise budget to $10").
    let rounded = if clamped >= NANO_PER_USD {
        let dollars = (clamped + NANO_PER_USD - 1) / NANO_PER_USD;
        dollars.min(MAX_USD) * NANO_PER_USD
    } else {
        clamped
    };
    canonical_usd(rounded)
}

/// Serialized JSON value stored in `task.budget.paused.<thread>`.
pub fn paused_value(spent_nano: u64, limit_nano: u64, at: u64) -> String {
    json!({"spent_nano": spent_nano, "limit_nano": limit_nano, "at": at}).to_string()
}

/// Whether `paused_setting` already records a pause at `limit_nano`.
pub fn paused_at_limit(paused_setting: &str, limit_nano: u64) -> bool {
    serde_json::from_str::<Value>(paused_setting)
        .ok()
        .and_then(|v| v["limit_nano"].as_u64())
        == Some(limit_nano)
}

/// Events emitted when a thread reaches its budget cap: records the pause state and logs a warning activity.
pub fn pause_events(thread: &str, spent_nano: u64, limit_nano: u64, at: u64, act_id: String) -> Vec<Value> {
    let lim = format_cap(limit_nano);
    let spent = tokstats::money(spent_nano);
    vec![
        json!({"$": "SettingSet", "key": paused_key(thread), "value": paused_value(spent_nano, limit_nano, at), "at": at}),
        json!({"$": "ActivityLogged", "thread": thread, "act": act_id, "tone": "warn", "kind": "budget",
            "summary": format!("Task budget of {lim} reached ({spent} spent). Autonomous turns paused."), "at": at}),
    ]
}

/// The thread's non-destructive budget-reached prompt (`thread.budget`):
/// `null` when budgets are off or the thread is not paused at a budget cap.
pub fn picture(paused_setting: &str, default_raw: &str, thread_raw: &str, spent_nano: u64) -> Value {
    if paused_setting.is_empty() {
        return Value::Null;
    }
    let Ok(v) = serde_json::from_str::<Value>(paused_setting) else {
        return Value::Null;
    };
    let Some(limit_nano) = effective_limit_nano(default_raw, thread_raw) else {
        return Value::Null;
    };
    let spent = spent_nano.max(v["spent_nano"].as_u64().unwrap_or(0));
    if !reached(spent, Some(limit_nano)) {
        return Value::Null;
    }
    let lim_s = format_cap(limit_nano);
    let spent_s = tokstats::money(spent);
    let next = next_raise_usd(spent, limit_nano);
    json!({
        "head": format!("Task budget of {lim_s} reached"),
        "text": format!("Estimated spend is {spent_s}. Autonomous turns are paused until you choose how to proceed."),
        "spent": spent_s,
        "limit": lim_s,
        "at": v["at"],
        "buttons": [
            {"label": format!("Raise budget to ${next}"), "action": "budget-raise", "value": next, "primary": true},
            {"label": "Continue unlimited", "action": "budget-unlimited", "value": "", "primary": false},
            {"label": "Stop", "action": "budget-stop", "value": "", "primary": false},
        ]
    })
}

/// Optional budget section for the thread's Usage/Context popover (`usage.budget`).
/// Returns `null` when budgets are OFF globally AND no per-thread override is set (zero UI clutter by default).
pub fn usage_summary(default_raw: &str, thread_raw: &str, spent_nano: u64) -> Value {
    let default_lim = parse_usd_nano(default_raw);
    let thread_t = thread_raw.trim();
    if default_lim.is_none() && thread_t.is_empty() {
        return Value::Null;
    }
    let eff = effective_limit_nano(default_raw, thread_raw);
    let spent_s = tokstats::money(spent_nano);
    match eff {
        Some(lim) => {
            let next = next_raise_usd(spent_nano, lim);
            let frac = (spent_nano as f64 / lim as f64).clamp(0.0, 1.0);
            let mut btns = vec![
                json!({"label": format!("Raise to ${next}"), "action": "budget-raise", "value": next}),
                json!({"label": "Unlimited", "action": "budget-unlimited", "value": ""}),
            ];
            if !thread_t.is_empty() && default_lim.is_some() {
                btns.push(json!({"label": "Use default", "action": "budget-default", "value": ""}));
            }
            json!({
                "limit": format_cap(lim),
                "spent": spent_s,
                "frac": frac,
                "reached": reached(spent_nano, Some(lim)),
                "isDefault": thread_t.is_empty(),
                "buttons": btns,
            })
        }
        None => {
            // Global default is on, but this thread is explicitly set to unlimited.
            json!({
                "limit": "Unlimited",
                "spent": spent_s,
                "frac": 0.0,
                "reached": false,
                "isDefault": false,
                "buttons": [
                    {"label": "Use default", "action": "budget-default", "value": ""},
                ],
            })
        }
    }
}

/// Settings action handler for `task-budget` (`save`, `off`, or preset USD string like `"5"`, `"10"`).
pub fn settings_act(value: &str, typed: &str) -> Result<String, &'static str> {
    match value {
        "save" => validate_input(typed),
        "off" | "" => Ok(String::new()),
        preset => validate_input(preset),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_off_and_parsing() {
        assert_eq!(parse_usd(""), Ok(None));
        assert_eq!(parse_usd("0"), Ok(None));
        assert_eq!(parse_usd("0.00"), Ok(None));
        assert_eq!(parse_usd("off"), Ok(None));
        assert_eq!(parse_usd("unlimited"), Ok(None));
        assert_eq!(parse_usd("5"), Ok(Some(5 * NANO_PER_USD)));
        assert_eq!(parse_usd("$12.50"), Ok(Some(12_500_000_000)));
        assert_eq!(parse_usd("0.25"), Ok(Some(250_000_000)));
        assert!(parse_usd("-5").is_err());
        assert!(parse_usd("abc").is_err());
        assert!(parse_usd("999999").is_err());
        assert_eq!(effective_limit_nano("", ""), None);
        assert_eq!(effective_limit_nano("0", ""), None);
        assert!(!reached(50 * NANO_PER_USD, None), "off by default never triggers");
    }

    #[test]
    fn threshold_and_thread_override() {
        let lim = effective_limit_nano("5", "");
        assert_eq!(lim, Some(5 * NANO_PER_USD));
        assert!(!reached(4_999_999_999, lim));
        assert!(reached(5_000_000_000, lim));
        assert!(reached(6_000_000_000, lim));
        // Thread override: unlimited disables global default
        assert_eq!(effective_limit_nano("5", "off"), None);
        assert_eq!(effective_limit_nano("5", "unlimited"), None);
        // Thread override: higher cap raises limit
        assert_eq!(effective_limit_nano("5", "12.50"), Some(12_500_000_000));
        // Thread override works even when global default is off
        assert_eq!(effective_limit_nano("", "3"), Some(3 * NANO_PER_USD));
    }

    #[test]
    fn picture_and_usage_hidden_when_off_and_shown_when_paused() {
        assert!(picture("", "", "", 10 * NANO_PER_USD).is_null());
        assert!(usage_summary("", "", 10 * NANO_PER_USD).is_null(), "zero UI clutter when off");

        let paused = paused_value(5_120_000_000, 5 * NANO_PER_USD, 1000);
        let p = picture(&paused, "5", "", 5_120_000_000);
        assert_eq!(p["head"], "Task budget of $5 reached");
        let acts: Vec<&str> = p["buttons"].as_array().unwrap().iter().map(|b| b["action"].as_str().unwrap()).collect();
        assert_eq!(acts, ["budget-raise", "budget-unlimited", "budget-stop"]);
        assert_eq!(p["buttons"][0]["value"], "10");

        // After raising budget above spend, prompt disappears immediately
        assert!(picture(&paused, "5", "10", 5_120_000_000).is_null());
        // After continuing unlimited, prompt disappears immediately
        assert!(picture(&paused, "5", "off", 5_120_000_000).is_null());

        // Usage summary appears when global default is set
        let u = usage_summary("5", "", 2_500_000_000);
        assert_eq!(u["limit"], "$5");
        assert_eq!(u["reached"], false);
        assert_eq!(u["isDefault"], true);
    }

    #[test]
    fn next_raise_always_exceeds_spend_and_limit() {
        assert_eq!(next_raise_usd(5 * NANO_PER_USD, 5 * NANO_PER_USD), "10");
        assert_eq!(next_raise_usd(12_300_000_000, 5 * NANO_PER_USD), "14");
    }

    #[test]
    fn master_toggle_defaults_on_and_disables_all_limits_when_off() {
        assert!(enabled(""));
        assert!(enabled("on"));
        assert!(enabled("ON"));
        assert!(!enabled("off"));
        assert!(!enabled(" OFF "));
        assert_eq!(effective_limit_nano_when(true, "5", ""), Some(5 * NANO_PER_USD));
        assert_eq!(effective_limit_nano_when(true, "", "3"), Some(3 * NANO_PER_USD));
        assert_eq!(effective_limit_nano_when(false, "5", ""), None);
        assert_eq!(effective_limit_nano_when(false, "5", "3"), None);
    }
}
