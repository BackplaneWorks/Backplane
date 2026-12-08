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

/// Global default per-task budget in USD (empty or "0" = off/unlimited).
pub const DEFAULT_KEY: &str = "task.budget.default_usd";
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

// ── Whole-bot dual-rail guardrails (USD/day + tokens/day + 10-min loop breaker) ─────────────────

/// Default safety caps suggested when creating a new bot (users can raise or turn any of them Off).
pub const BOT_DEFAULT_DAILY_USD: &str = "5";
pub const BOT_DEFAULT_DAILY_TOKENS: &str = "2M";
pub const BOT_DEFAULT_LOOP_TURNS: &str = "15";
/// Sliding window for autonomous loop detection (10 minutes).
pub const BOT_LOOP_WINDOW_S: u64 = 600;
/// Maximum configurable tokens/day cap (10 billion tokens).
pub const MAX_DAILY_TOKENS: u64 = 10_000_000_000;
/// Maximum configurable loop-breaker turns per 10-minute window.
pub const MAX_LOOP_TURNS: u64 = 500;
pub const BAD_TOKENS: &str = "Enter a token count such as 500k, 2M, or 2000000, or leave empty for unlimited.";
pub const BAD_LOOP: &str = "Enter a positive turn count (1 to 500) per 10 minutes, or leave empty for off.";

pub fn bot_daily_usd_key(bot: &str) -> String { format!("bot.budget.daily_usd.{bot}") }
pub fn bot_daily_tokens_key(bot: &str) -> String { format!("bot.budget.daily_tokens.{bot}") }
pub fn bot_loop_turns_key(bot: &str) -> String { format!("bot.budget.max_turns_10m.{bot}") }
pub fn bot_paused_key(bot: &str) -> String { format!("bot.budget.paused.{bot}") }

/// Parse a token cap string (e.g. "500k", "2M", "2.5M", "2000000", "off", "") into a token count.
pub fn parse_tokens(raw: &str) -> Result<Option<u64>, &'static str> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("unlimited") {
        return Ok(None);
    }
    let clean = t.replace([',', '_', ' '], "");
    let (num_s, mult): (&str, f64) = match clean.as_bytes().last().copied() {
        Some(b'k' | b'K') => (&clean[..clean.len() - 1], 1_000.0),
        Some(b'm' | b'M') => (&clean[..clean.len() - 1], 1_000_000.0),
        Some(b'b' | b'B') => (&clean[..clean.len() - 1], 1_000_000_000.0),
        _ => (clean.as_str(), 1.0),
    };
    if num_s.is_empty() || num_s.starts_with('-') || num_s.starts_with('+') {
        return Err(BAD_TOKENS);
    }
    let v: f64 = num_s.parse().map_err(|_| BAD_TOKENS)?;
    if !v.is_finite() || v < 0.0 {
        return Err(BAD_TOKENS);
    }
    let n = (v * mult).round();
    if n <= 0.0 {
        return Ok(None);
    }
    if n > MAX_DAILY_TOKENS as f64 {
        return Err(BAD_TOKENS);
    }
    Ok(Some(n as u64))
}

/// Lenient token cap parser for stored settings.
pub fn parse_tokens_opt(raw: &str) -> Option<u64> { parse_tokens(raw).ok().flatten() }

/// Canonical short token cap label (e.g. "500k", "2M", "1.5M").
pub fn canonical_tokens(n: u64) -> String { tokstats::short(n) }

/// Validate user input for a bot's daily token cap.
pub fn validate_tokens(raw: &str) -> Result<String, &'static str> {
    match parse_tokens(raw)? {
        None => Ok(String::new()),
        Some(n) => Ok(canonical_tokens(n)),
    }
}

/// Parse a loop-breaker turn cap ("15", "30", "off", "").
pub fn parse_loop_turns(raw: &str) -> Result<Option<u64>, &'static str> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("unlimited") {
        return Ok(None);
    }
    if !t.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD_LOOP);
    }
    let n: u64 = t.parse().map_err(|_| BAD_LOOP)?;
    if n == 0 { return Ok(None) }
    if n > MAX_LOOP_TURNS { return Err(BAD_LOOP) }
    Ok(Some(n))
}

/// Lenient loop-turn parser for stored settings.
pub fn parse_loop_turns_opt(raw: &str) -> Option<u64> { parse_loop_turns(raw).ok().flatten() }

/// Validate user input for a bot's 10-minute loop-breaker cap.
pub fn validate_loop_turns(raw: &str) -> Result<String, &'static str> {
    match parse_loop_turns(raw)? {
        None => Ok(String::new()),
        Some(n) => Ok(n.to_string()),
    }
}

/// Count how many turns in a bot's sliding ring (`tok.bh.<bot>`, space-separated `at:tok`) fall within `window_s` of `now`.
pub fn turns_in_window(ring: &str, now: u64, window_s: u64) -> (u64, u64) {
    let cutoff = now.saturating_sub(window_s);
    let (mut turns, mut toks) = (0u64, 0u64);
    for item in ring.split_whitespace() {
        let mut it = item.split(':');
        let at = it.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let t = it.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        if at >= cutoff && at <= now.saturating_add(60) {
            turns += 1;
            toks = toks.saturating_add(t);
        }
    }
    (turns, toks)
}

/// Append one `(at, tokens)` sample to a bot's sliding history ring, keeping the newest 32 turns.
pub fn push_bot_ring(old: &str, at: u64, tokens: u64) -> String {
    let mut items: Vec<&str> = old.split_whitespace().collect();
    let entry = format!("{at}:{tokens}");
    let keep = items.len().saturating_sub(31);
    let mut out: Vec<String> = items.drain(keep..).map(str::to_string).collect();
    out.push(entry);
    out.join(" ")
}

/// Whether `paused_raw` (`bot.budget.paused.<bot>`) records an active manual pause.
pub fn bot_manually_paused(paused_raw: &str) -> bool {
    serde_json::from_str::<Value>(paused_raw)
        .ok()
        .and_then(|v| v["why"].as_str().map(|w| w == "manual"))
        .unwrap_or(false)
}

/// Check whether a bot's whole-bot guardrails are currently breached.
/// Returns `Some((why, human_summary))` where `why` is `"daily_usd"`, `"daily_tokens"`, or `"loop"`.
pub fn bot_breach(
    daily_usd_raw: &str,
    daily_tok_raw: &str,
    loop_turns_raw: &str,
    today_cost_nano: u64,
    today_tokens: u64,
    recent_turns_10m: u64,
) -> Option<(&'static str, String)> {
    if let Some(lim) = parse_usd_nano(daily_usd_raw) {
        if today_cost_nano >= lim {
            return Some((
                "daily_usd",
                format!(
                    "Daily budget of {} reached ({} spent today). Autonomous turns paused.",
                    format_cap(lim),
                    tokstats::money(today_cost_nano)
                ),
            ));
        }
    }
    if let Some(lim) = parse_tokens_opt(daily_tok_raw) {
        if today_tokens >= lim {
            return Some((
                "daily_tokens",
                format!(
                    "Daily token cap of {} reached ({} tokens today). Autonomous turns paused.",
                    canonical_tokens(lim),
                    tokstats::short(today_tokens)
                ),
            ));
        }
    }
    if let Some(lim) = parse_loop_turns_opt(loop_turns_raw) {
        if recent_turns_10m >= lim {
            return Some((
                "loop",
                format!(
                    "Loop guard tripped: {recent_turns_10m} turns in 10 minutes (limit {lim}). Autonomous turns paused."
                ),
            ));
        }
    }
    None
}

/// Serialized JSON stored in `bot.budget.paused.<bot>`.
pub fn bot_paused_value(why: &str, detail: &str, at: u64) -> String {
    json!({"why": why, "detail": detail, "at": at}).to_string()
}

/// Events emitted when a bot trips a guardrail (pauses the bot and logs a warning activity on its thread).
pub fn bot_pause_events(bot: &str, thread: &str, why: &str, detail: &str, at: u64, act_id: String) -> Vec<Value> {
    vec![
        json!({"$": "SettingSet", "key": bot_paused_key(bot), "value": bot_paused_value(why, detail, at), "at": at}),
        json!({"$": "ActivityLogged", "thread": thread, "act": act_id, "tone": "warn", "kind": "budget", "summary": detail, "at": at}),
    ]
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
    fn bot_token_and_loop_caps_parse_and_trigger_cleanly() {
        assert_eq!(parse_tokens(""), Ok(None));
        assert_eq!(parse_tokens("off"), Ok(None));
        assert_eq!(parse_tokens("500k"), Ok(Some(500_000)));
        assert_eq!(parse_tokens("2M"), Ok(Some(2_000_000)));
        assert_eq!(parse_tokens("1.5m"), Ok(Some(1_500_000)));
        assert_eq!(parse_tokens("2,500,000"), Ok(Some(2_500_000)));
        assert!(parse_tokens("-100").is_err());
        assert!(parse_tokens("nope").is_err());
        assert_eq!(validate_tokens("2000000"), Ok("2M".into()));

        assert_eq!(parse_loop_turns("15"), Ok(Some(15)));
        assert_eq!(parse_loop_turns("off"), Ok(None));
        assert!(parse_loop_turns("999").is_err());

        // Sliding 10-minute ring counts only recent turns
        let mut ring = String::new();
        for (at, tok) in [(1000, 10_000), (1400, 20_000), (1800, 30_000), (1950, 40_000)] {
            ring = push_bot_ring(&ring, at, tok);
        }
        assert_eq!(turns_in_window(&ring, 2000, BOT_LOOP_WINDOW_S), (3, 90_000));

        // Dual-rail breach: token cap fires even when cost == 0 (e.g. unpriced OpenCode model!)
        let b = bot_breach("5", "2M", "15", 0, 2_100_000, 4).unwrap();
        assert_eq!(b.0, "daily_tokens");
        // Loop guard fires even when spend and tokens are small
        let b2 = bot_breach("5", "2M", "15", 100_000_000, 50_000, 15).unwrap();
        assert_eq!(b2.0, "loop");
        // Daily USD cap fires first when spend hits limit
        let b3 = bot_breach("5", "2M", "15", 5 * NANO_PER_USD, 50_000, 3).unwrap();
        assert_eq!(b3.0, "daily_usd");
        assert!(bot_breach("5", "2M", "15", 1_000_000_000, 500_000, 3).is_none());
    }
}
