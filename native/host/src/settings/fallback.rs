//! The failover order (the fallback chain): one ordered list of providers, or `provider/model`, per hub; on unless the person turns it off, and Claude, Codex, Antigravity,
//! Grok when they never set one (`DEFAULT_CHAIN`). A limit moves work to another account of its provider first, then to the first provider of the order that has an account
//! free (from the top: one that has reset is taken again), and with everything out it waits for the earliest reset. Ported here: parsing, validity against the installed models, editing and picking; the outage classifier (`classify`: only a provider's own
//! error envelope, never arbitrary text); holds on a provider or model; and the planner over named accounts (core/account-fallback: which account is
//! eligible, the one with the most allowance left, when a hold ends, the thread's preference). What is NOT here is the driver: reading a failed turn,
//! writing the hold, switching the thread to the next account or provider and starting it again is settings/driver.rs, which the agents' actor calls.
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Target { pub provider: String, pub model: String }
impl Target {
    pub fn key(&self) -> String { format!("{}/{}", self.provider, self.model) }
    /// Target.parse: the provider is the text before the first `/`, the model everything after it.
    /// What a person reads: the provider alone when no model is named ("codex"), else `provider/model`.
    pub fn label(&self) -> String { if self.model.is_empty() { self.provider.clone() } else { self.key() } }
    pub fn parse(s: &str) -> Target { let mut p = s.split('/'); let provider = p.next().unwrap_or("").to_string(); Target { provider, model: p.collect::<Vec<_>>().join("/") } }
}

/// Chain.parse
pub fn parse(s: &str) -> Vec<Target> { if s.is_empty() { vec![] } else { s.split(',').map(Target::parse).collect() } }
/// Chain.show
pub fn show(xs: &[Target]) -> String { xs.iter().map(Target::label).collect::<Vec<_>>().join(",") }
/// The order a hub starts with: each provider on its own default model.
pub const DEFAULT_CHAIN: &str = "claude,codex,antigravity,grok";
/// The order in force: the person's (`fallback.chain`, even an empty one), else the default.
pub fn chain_of(raw: Option<&str>) -> Vec<Target> { parse(raw.unwrap_or(DEFAULT_CHAIN)) }
/// The order is followed unless the person turned it off (`fallback.on` = off).
pub fn chain_on(raw: Option<&str>) -> bool { raw != Some("off") }
/// A display name for a provider id.
pub fn provider_name(p: &str) -> String { crate::present::tokstats::agent_name(p) }
pub fn has(xs: &[Target], key: &str) -> bool { xs.iter().any(|t| t.key() == key) }

/// Caps.valid: the provider lists models and the target names one of them (or none).
pub fn caps_valid(caps: &Value, t: &Target) -> bool {
    let xs = caps.get(&t.provider).and_then(Value::as_array).cloned().unwrap_or_default();
    !xs.is_empty() && (t.model.is_empty() || xs.iter().any(|m| m.as_str() == Some(t.model.as_str())))
}
/// Chain.valid: every target is offered, none twice.
pub fn valid(xs: &[Target], caps: &Value) -> bool { xs.iter().enumerate().all(|(i, t)| caps_valid(caps, t) && !has(&xs[i + 1..], &t.key())) }

/// Chain.remove / Chain.up (the Settings lists' edits).
pub fn remove(xs: &[Target], key: &str) -> Vec<Target> { xs.iter().filter(|t| t.key() != key).cloned().collect() }
pub fn up(xs: &[Target], key: &str) -> Vec<Target> { let mut v = xs.to_vec(); if let Some(i) = v.iter().position(|t| t.key() == key) { if i > 0 { v.swap(i, i - 1) } } v }


// ---- outages: what counts as a quota signal, and a held scope ----
use serde_json::json;

/// Limit: a hold on a provider login (scope = the provider) or on a model (scope = `provider/model`). Unknown reset (0) stays held until cleared;
/// no retry time is invented. No credential or account identifier is stored.
/// `auth`: the login failed rather than ran out; it is held the same way, and only a fresh sign-in check or the person's own choice ends it.
/// `start`: the CLI could not start on this machine ([`missing_limit`]); nothing ran out.
#[derive(Clone, Debug, PartialEq)]
pub struct Limit { pub scope: String, pub reason: String, pub reset: u64, pub auth: bool, pub start: bool }
impl Limit {
    /// Limit.json: the record kept as the setting `fallback.outage.<scope>` (the reason cut to 400 characters).
    pub fn json(&self, now: u64) -> String { let mut o = json!({"scope":self.scope,"reason":self.reason.chars().take(400).collect::<String>(),"reset":self.reset,"at":now}); if self.auth { o["auth"] = json!(true) } if self.start { o["start"] = json!(true) } o.to_string() }
    pub fn key(scope: &str) -> String { format!("fallback.outage.{scope}") }
}
/// Target.held: the provider or the `provider/model` is held (`get` reads a setting).
pub fn target_held(get: &dyn Fn(&str) -> String, t: &Target, now: u64) -> bool {
    let rec = |scope: &str| serde_json::from_str::<Value>(&get(&Limit::key(scope))).unwrap_or(Value::Null);
    hold_active(&rec(&t.provider), now) || hold_active(&rec(&t.key()), now)
}

/// Error.code
fn quota_code(c: &str) -> bool { matches!(c, "rate_limit_error" | "rate_limit_exceeded" | "insufficient_quota" | "usage_limit_reached" | "budget_exceeded" | "quota_exceeded" | "billing_hard_limit_reached" | "insufficient_credits" | "resource_exhausted" | "429") }
/// Error.words (on the lower-cased reason)
fn quota_words(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| part == "429") ||
    ["hit your usage limit", "you've hit your limit", "you have hit your limit", "weekly limit", "usage limit reached",
     "usage limit has been reached", "insufficient quota", "rate limit", "rate-limit", "too many requests", "quota exceeded",
     "quota exhausted", "exceeded your current quota", "resource_exhausted", "out of capacity", "at capacity",
     "no capacity available", "insufficient credits", "credit balance is too low", "billing hard limit", "billing limit",
     "billing error", "billing is disabled", "budget exceeded"].iter().any(|w| s.contains(w))
}
/// Error.no: sign-in and cancellation words are never a capacity signal.
fn not_quota(s: &str) -> bool { ["authentication", "authenticate", "unauthorized", "log in", "login required", "cancelled", "canceled", "invalid api key", "keyring"].iter().any(|w| s.contains(w)) }
fn s_of<'a>(o: &'a Value, k: &str) -> &'a str { o.get(k).and_then(Value::as_str).unwrap_or("") }
fn rejected(o: &Value) -> bool { s_of(o, "type") == "rate_limit_event" && s_of(&o["rate_limit_info"], "status") == "rejected" }
fn assistant(o: &Value) -> bool { s_of(o, "type") == "assistant" && s_of(o, "error") == "rate_limit" }
fn envelope(o: &Value) -> bool { s_of(o, "type") == "turn.failed" || s_of(o, "type") == "error" || (s_of(o, "type") == "result" && o["is_error"].as_bool().unwrap_or(false)) }
/// Error.reason: the provider's own words for it.
pub fn reason(o: &Value) -> String {
    if rejected(o) { return format!("Provider usage limit ({})", { let t = s_of(&o["rate_limit_info"], "rateLimitType"); if t.is_empty() { "account" } else { t } }) }
    for v in [&o["error"]["message"], &o["message"], &o["result"]] { if let Some(s) = v.as_str().filter(|s| !s.trim().is_empty()) { return s.to_string() } }
    let mut parts: Vec<String> = o["errors"].as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    parts.extend(o["message"]["content"].as_array().map(|a| a.iter().map(|x| s_of(x, "text").to_string()).collect::<Vec<_>>()).unwrap_or_default());
    if parts.is_empty() {
        for v in [&o["error"], &o["error"]["code"], &o["error"]["type"], &o["error"]["status"], &o["status"], &o["status_code"]] {
            if let Some(code) = v.as_str() { return code.to_string() }
            if let Some(n) = v.as_u64() { return format!("status {n}") }
        }
    }
    parts.join("; ")
}
/// Error.reset: the provider's reset time (0 unknown): its own field, else the time Claude Code puts after a bar ("Claude AI usage limit reached|1700000000"),
/// else Google/Antigravity's `quotaResetTimeStamp` / `quotaResetDelay` / `retryDelay`, else Claude Code's "resets ..." words.
pub fn reset_of(o: &Value) -> u64 {
    let now = crate::hub::now_ms() / 1000;
    o["error"]["resets_at"].as_u64().or(o["resets_at"].as_u64()).or(o["rate_limit_info"]["resetsAt"].as_u64()).or_else(|| reason(o).rsplit_once('|').and_then(|(_, t)| t.trim().parse().ok()))
        .unwrap_or_else(|| { let r = reason(o); let g = reset_google(&r, now); if g > 0 { g } else { reset_words(&r, now, &|z| crate::bots::clock::TzRule::parse(&super::zone::rule(z))) } })
}
/// Google/Antigravity's reset metadata in a rate-limit or quota error: `quotaResetTimeStamp:<ISO>`, `quotaResetDelay:<go-duration>`, or `retryDelay:<go-duration>`.
pub fn reset_google(text: &str, now: u64) -> u64 {
    let token_after = |key: &str| -> Option<&str> {
        let i = text.find(key)?;
        let rest = &text[i + key.len()..];
        let tok = rest.split(|c: char| c.is_whitespace() || matches!(c, ']' | '}' | ',' | '"' | '\'')).next()?;
        if tok.is_empty() { None } else { Some(tok) }
    };
    if let Some(ts) = token_after("quotaResetTimeStamp:") {
        if let Some(secs) = super::accounts_io::parse_iso(ts) { return secs }
    }
    let Some(dur) = token_after("quotaResetDelay:").or_else(|| token_after("retryDelay:")) else { return 0 };
    let ms = parse_go_duration_ms(dur);
    if ms > 0 { now.saturating_add((ms + 999) / 1000) } else { 0 }
}
/// Parses a Go duration string like `1h2m3.5s`, `45s`, `500ms`, `250µs` into milliseconds (0 if invalid).
pub fn parse_go_duration_ms(s: &str) -> u64 {
    let bytes = s.as_bytes(); let mut i = 0; let mut total_ms: f64 = 0.0; let mut any = false;
    while i < bytes.len() {
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') { i += 1 }
        if i == start { return 0 }
        let Ok(num) = s[start..i].parse::<f64>() else { return 0 };
        let rest = &s[i..];
        let (unit_len, mult) = if rest.starts_with("ns") { (2, 1e-6) }
            else if rest.starts_with("us") { (2, 1e-3) }
            else if rest.starts_with("µs") { ("µs".len(), 1e-3) }
            else if rest.starts_with("μs") { ("μs".len(), 1e-3) }
            else if rest.starts_with("ms") { (2, 1.0) }
            else if rest.starts_with('h') { (1, 3_600_000.0) }
            else if rest.starts_with('m') { (1, 60_000.0) }
            else if rest.starts_with('s') { (1, 1_000.0) }
            else { return 0 };
        total_ms += num * mult; i += unit_len; any = true;
    }
    if any && total_ms > 0.0 && total_ms.is_finite() { total_ms.round() as u64 } else { 0 }
}
/// Reset.words: the time Claude Code writes after "resets" ("You've hit your weekly limit · resets Nov 12, 3am (America/New_York)", "resets 4:30pm (Europe/Paris)"), in
/// unix seconds; 0 when there is none or its zone is not known here (no zone is guessed). A date-less time is the next one to come; a date earlier than now is next year's.
pub fn reset_words(text: &str, now: u64, zone: &dyn Fn(&str) -> Option<crate::bots::clock::TzRule>) -> u64 {
    use crate::bots::clock::days;
    let low = text.to_ascii_lowercase();
    let Some(i) = low.rfind("resets ") else { return 0 };
    let rest = &low[i + 7..];
    let (z_name, body) = match (rest.find('('), rest.find(')')) { (Some(a), Some(b)) if b > a => (&text[i + 7 + a + 1..i + 7 + b], rest[..a].trim()), _ => return 0 };
    let Some(rule) = zone(z_name.trim()) else { return 0 };
    const MON: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let (date, clock) = match body.split_once(',') { Some((d, c)) => (Some(d.trim()), c.trim()), None => (None, body) };
    let pm = clock.ends_with("pm"); let am = clock.ends_with("am");
    let digits = clock.trim_end_matches("am").trim_end_matches("pm").trim();
    let (h, m): (u64, u64) = match digits.split_once(':') { Some((h, m)) => (h.parse().unwrap_or(99), m.parse().unwrap_or(99)), None => (digits.parse().unwrap_or(99), 0) };
    if m > 59 || (am || pm) && !(1..=12).contains(&h) || h > 23 { return 0 }
    let h = if pm && h != 12 { h + 12 } else if am && h == 12 { 0 } else { h };
    let wall_now = rule.wall(now); let (y, _, _) = crate::bots::clock::civil(wall_now / 86400);
    let at = |d: u64| rule.at(d * 86400 + h * 3600 + m * 60);
    match date {
        Some(d) => {
            let mut it = d.split_whitespace(); let (Some(mo), Some(day)) = (it.next(), it.next()) else { return 0 };
            let Some(mi) = MON.iter().position(|x| mo.starts_with(x)) else { return 0 };
            let Ok(day) = day.parse::<u64>() else { return 0 };
            let t = at(days(y, mi as u64 + 1, day));
            if t + 86400 < now {
                at(days(y + 1, mi as u64 + 1, day))
            } else if t > now + 180 * 86400 {
                at(days(y.saturating_sub(1), mi as u64 + 1, day))
            } else {
                t
            }
        }
        None => { let today = wall_now / 86400; let t = at(today); if t > now { t } else { at(today + 1) } }
    }
}
/// Error.scope: an account-wide limit holds the provider; a model limit holds `provider/model`. An explicit protocol scope wins over wording.
pub fn scope_of(p: &str, m: &str, o: &Value) -> String {
    let explicit = o["error"]["scope"].as_str().or(o["scope"].as_str()).unwrap_or("");
    let low = reason(o).to_lowercase();
    let billing = ["billing", "credit balance", "insufficient credits", "exceeded your current quota"].iter().any(|w| low.contains(w))
        || matches!(s_of(&o["error"], "code"), "insufficient_quota" | "billing_hard_limit_reached" | "insufficient_credits");
    let account = explicit != "model" && (explicit == "account" || billing || rejected(o) || assistant(o) || (!low.contains("hit your usage limit for ") && (low.contains("weekly limit") || low.contains("usage limit") || low.contains("hit your limit"))));
    if account { p.to_string() } else { format!("{p}/{m}") }
}
/// Error.classify: only a provider error envelope is read, never arbitrary text. Auth, cancellations and network failures are not capacity signals.
pub fn classify(p: &str, m: &str, o: &Value) -> Option<Limit> {
    let low = reason(o).to_lowercase();
    let code = o["error"]["code"].as_str().or(o["error"]["type"].as_str()).unwrap_or("");
    let signal = rejected(o) || assistant(o) || envelope(o);
    let limited = [&o["status"], &o["status_code"], &o["error"]["code"], &o["error"]["status"]].iter().any(|v| **v == 429 || **v == "429");
    if signal && !not_quota(&low) && (limited || rejected(o) || assistant(o) || quota_code(code) || quota_words(&low)) { Some(Limit { scope: scope_of(p, m, o), reason: reason(o), reset: reset_of(o), auth: false, start: false }) } else { None }
}
/// A transport failure the provider's side ends on its own (Nov 11: agy's "http2: server sent GOAWAY and closed the connection ... server_shutting_down" while
/// Google drained a frontend): the turn is resumed after a pause, never shown failed until the tries are spent. Only the provider's error envelope is read.
pub fn transient_text(s: &str) -> bool {
    let low = s.to_lowercase();
    if not_quota(&low) || quota_words(&low) || missing_text(&low) { return false }
    ["goaway", "server_shutting_down", "connection reset", "reset by peer", "econnreset", "unexpected eof", "unexpected end of", "stream reading error", "stream error", "broken pipe",
     "connection closed", "connection was closed", "socket hang up", "connection refused", "timed out", "deadline exceeded", "temporarily unavailable",
     "stream disconnected", "network error", "fetch failed", "mid-turn 404", "502", "503", "504", "529", "bad gateway", "service unavailable", "gateway timeout", "overloaded", "server is busy", "internal server error", "unavailable: "].iter().any(|w| low.contains(w))
}
/// The turn's failure line, when it is a transient transport failure: its words.
pub fn transient(o: &Value) -> Option<String> { if envelope(o) && transient_text(&reason(o)) { Some(reason(o)) } else { None } }
/// Tries for one request after a transient failure, and the pause before each (doubling from TRANSIENT_BASE_S, plus up to half again of jitter): about 1.5 minutes in all.
pub const TRANSIENT_TRIES: u64 = 4;
pub const TRANSIENT_BASE_S: u64 = 4;
pub fn transient_key(th: &str) -> String { format!("fallback.transient.{th}") }
/// The pause before try `n` (1-based), in ms, with `jitter` in 0..1.
pub fn transient_delay_ms(n: u64, jitter: f64) -> u64 { let base = TRANSIENT_BASE_S * 1000 * (1u64 << (n.saturating_sub(1)).min(6)); base + (base as f64 * 0.5 * jitter.clamp(0.0, 1.0)) as u64 }
/// After the tries are spent the provider is held this long, so the order moves the request on.
pub const TRANSIENT_HOLD_S: u64 = 300;
/// How long a provider whose CLI is not installed here is held before a turn tries it again (it may be installed, or the home may come back to a machine that has it).
pub const MISSING_HOLD_S: u64 = 900;
/// Words that say a provider's CLI is not on this machine: the hub's own (`<cli> is not installed (looked in ...)`, a runner's "Antigravity is not installed: ..."),
/// or a start whose program vanished; or that the OS would not start it with what it was given ([`too_long_text`]). Never a usage limit, never the agent's own reply.
pub fn missing_text(s: &str) -> bool {
    let low = s.to_lowercase();
    low.contains(" is not installed") || low.contains("not installed for the person") || (low.starts_with("could not start") && low.contains("no such file or directory")) || too_long_text(&low)
}
/// A start the OS refused for its command line's or environment's size (agents/proc.rs `check_cmdline`, `check_env`, or execve's E2BIG): the
/// provider cannot take this turn here, so it is held as a missing one is and the turn goes down the order, saying why.
pub fn too_long_text(s: &str) -> bool {
    let low = s.to_lowercase();
    low.starts_with("could not start") && (low.contains(crate::agents::proc::CMDLINE_TOO_LONG) || low.contains("argument list too long"))
}
/// A turn that failed because its provider is not installed here: held like a limit on the whole provider, for [`MISSING_HOLD_S`], so the order moves the request on.
pub fn missing(p: &str, o: &Value, now: u64) -> Option<Limit> {
    if s_of(o, "type") != "turn.failed" { return None }
    let msg = o["message"].as_str().or(o["error"]["message"].as_str()).unwrap_or("");
    if missing_text(msg) { Some(missing_limit(p, msg, now)) } else { None }
}
pub fn missing_limit(p: &str, why: &str, now: u64) -> Limit { Limit { scope: p.to_string(), reason: why.chars().take(400).collect(), reset: now + MISSING_HOLD_S, auth: false, start: true } }
/// Error.auth_code / Error.auth_words: what a provider's error envelope says when the login itself failed.
fn auth_code(c: &str) -> bool { matches!(c, "authentication_error" | "invalid_api_key" | "permission_error" | "unauthorized" | "token_expired") }
/// Claude Code 2.1.319 says "Failed to authenticate: OAuth session expired and could not be refreshed" when its refresh token is dead (OAuthRefreshDeadError: "OAuth refresh token is
/// no longer valid; run /login"), and "API Error: 401" for a token the API refused. Its refresh-lock timeout ("could not be refreshed: another Claude Code process is holding the
/// refresh lock") is a moment's contention, never a failed login: the next request refreshes.
fn auth_words(s: &str) -> bool {
    if s.contains("refresh lock") { return false }
    ["missing credentials", "no credentials", "missing api key", "api key is missing", "no api key", "api key not found",
     "not authenticated", "unauthenticated", "not signed in", "signed out", "authentication required", "please sign in",
     "please run /login", "run /login", "invalid api key", "oauth token has expired", "authentication failed", "authentication_error", "not logged in", "login required", "unauthorized", "token has been revoked",
     "failed to authenticate", "oauth session expired", "refresh token is no longer valid", "api error: 401", "http 401", "status code 401", "401 unauthorized", "no browser is available here"].iter().any(|w| s.contains(w))
}
/// Words a provider CLI's refusal (a control request's error, a status line) says when the login itself is dead: what [`auth_failure`] reads, on any text.
pub fn auth_text(s: &str) -> bool { let low = s.to_lowercase(); !low.contains("cancelled") && !low.contains("canceled") && auth_words(&low) }
/// Error.auth: a failed login on a provider's error envelope, never arbitrary text: an assistant message saying the words is not one, and a cancelled turn is not one.
/// The whole login is held (the provider's scope); nobody reports when it comes back, so the reset is unknown.
pub fn auth_failure(p: &str, o: &Value) -> Option<Limit> {
    if s_of(o, "type") == "assistant" && s_of(o, "error") == "authentication_failed" { return Some(Limit { scope: p.to_string(), reason: reason(o), reset: 0, auth: true, start: false }) }
    if !envelope(o) { return None }
    let low = reason(o).to_lowercase();
    let code = o["error"]["code"].as_str().or(o["error"]["type"].as_str()).unwrap_or("");
    let unauthorized = [&o["status"], &o["status_code"], &o["error"]["code"], &o["error"]["status"]].iter().any(|v| **v == 401 || **v == "401");
    if low.contains("cancelled") || low.contains("canceled") || !(unauthorized || auth_code(code) || auth_words(&low)) { return None }
    Some(Limit { scope: p.to_string(), reason: reason(o), reset: 0, auth: true, start: false })
}
/// A process that ended without a line saying why: what it left on stderr, read as the provider's own error envelope (its last 2000 characters; the limit or sign-in message is at the end).
pub fn from_stderr(p: &str, m: &str, stderr: &str) -> Option<Limit> {
    let n = stderr.chars().count(); let tail: String = stderr.chars().skip(n.saturating_sub(2000)).collect();
    let o = json!({"type":"error","message":tail.trim()});
    classify(p, m, &o).or_else(|| auth_failure(p, &o))
}

// ---- the planner over named accounts: holds, eligibility, the best account, the thread's preference ----

/// Hold.key: the hold on one profile at one epoch (`""` profile is the CLI's own login); the per-model hold adds `model:<model>`. Parts are length-prefixed.
pub fn part(s: &str) -> String { format!("{}:{s}", s.chars().count()) }
pub fn hold_key(provider: &str, id: &str, epoch: u64) -> String { format!("account.limit.{}{}{epoch}:", part(provider), part(id)) }
pub fn hold_model_key(provider: &str, id: &str, epoch: u64, model: &str) -> String { format!("{}model:{}", hold_key(provider, id, epoch), part(model)) }
fn rec(get: &dyn Fn(&str) -> String, key: &str) -> Value { serde_json::from_str(&get(key)).unwrap_or(Value::Null) }
/// How long a limit that named no reset holds before a turn is let try again (a turn is the test: still out, it is held again). A failed sign-in has no such end: the
/// account's own sign-in state ends it (accounts_io `after`).
pub const UNKNOWN_HOLD_S: u64 = 3600;
/// Hold.end: when a hold ends: its reset, else an hour after it was met; 0 for a failed sign-in (until a sign-in or a proof).
pub fn hold_end(o: &Value) -> u64 {
    let r = o["reset"].as_u64().unwrap_or(0);
    if r > 0 { r } else if o["auth"] == true { 0 } else { o["at"].as_u64().unwrap_or(0) + UNKNOWN_HOLD_S }
}
/// Hold.active: a record holds from when it was met until its end (`hold_end`).
pub fn hold_active(o: &Value, now: u64) -> bool { !o["scope"].as_str().unwrap_or("").is_empty() && { let e = hold_end(o); e == 0 || now < e } }
/// Hold.current: the profile (or this model on it) is held now.
pub fn hold_current(get: &dyn Fn(&str) -> String, provider: &str, id: &str, epoch: u64, model: &str, now: u64) -> bool {
    hold_active(&rec(get, &hold_key(provider, id, epoch)), now) || hold_active(&rec(get, &hold_model_key(provider, id, epoch, model)), now)
}
/// Hold.until: when the holds on this profile and model end (0: a failed sign-in, held until it is signed in again).
pub fn hold_until(get: &dyn Fn(&str) -> String, provider: &str, id: &str, epoch: u64, model: &str) -> u64 {
    let (a, b) = (rec(get, &hold_key(provider, id, epoch)), rec(get, &hold_model_key(provider, id, epoch, model)));
    let end = |o: &Value| if o["scope"].as_str().unwrap_or("").is_empty() { Some(0) } else { match hold_end(o) { 0 => None, e => Some(e) } };
    match (end(&a), end(&b)) { (Some(x), Some(y)) => x.max(y), _ => 0 }
}
/// Hold.mark: the setting a limit on this thread's login writes (the provider hold, or the model's).
pub fn hold_mark(provider: &str, id: &str, epoch: u64, lim: &Limit, now: u64, at: u64) -> Value {
    let model = Target::parse(&lim.scope).model;
    let key = if lim.scope == provider { hold_key(provider, id, epoch) } else { hold_model_key(provider, id, epoch, &model) };
    json!({"$":"SettingSet","key":key,"value":lim.json(now),"at":at})
}
/// Profile.model: the profile's catalog offers the model (an empty catalog or model does not exclude). A catalog lists aliases ("opus", "fable") where a thread names
/// the model in full ("claude-opus-5-5"): an alias offers every model of its family (`same_model`). Nov 11: an exact match only made every Claude account with usage left
/// ineligible for a thread on claude-opus-5-5, and its failover went straight to Codex.
pub fn profile_model(profile: &Value, model: &str) -> bool { let xs = profile["catalog"].as_array().cloned().unwrap_or_default(); model.is_empty() || xs.is_empty() || xs.iter().any(|x| x["id"].as_str().map_or(false, |id| same_model(id, model))) }
/// A model's family: "claude-opus-5-5" and "opus" are "opus", "claude-fable-5-2[1m]" is "fable".
pub fn model_family(m: &str) -> String { let m = m.trim().to_lowercase(); let m = m.strip_prefix("claude-").unwrap_or(&m); m.split(|c: char| c == '-' || c == '[' || c == '.' || c == ' ').next().unwrap_or("").to_string() }
/// The same model, or an alias and a model of its family (an alias is a bare word: two full ids that differ are two models).
pub fn same_model(a: &str, b: &str) -> bool {
    if a == b { return true }
    let bare = |s: &str| !s.contains('-') && !s.contains('[') && !s.is_empty();
    (bare(a) || bare(b)) && !model_family(a).is_empty() && model_family(a) == model_family(b)
}
/// A window naming the models it binds (present/keys.rs `binds`).
pub use crate::present::keys::binds;
/// Usage.applies: a model-specific window counts only for that model.
fn applies(w: &Value, model: &str) -> bool {
    let scope = w["scope"].as_str().unwrap_or("");
    // a model's own weekly limit (claude_usage.rs), or a model family's (Antigravity's Gemini and its Claude and GPT windows, provider_usage.rs), binds those models only
    if let Some(b) = binds(w, &model.to_lowercase()) { return b }
    (!matches!(scope, "seven_day_opus" | "opus") || model.contains("opus")) && (!matches!(scope, "seven_day_sonnet" | "sonnet") || model.contains("sonnet"))
}
/// Usage.score: the remaining allowance in thousandths of a percent across the applicable live windows (the largest use counts); None when unknown.
/// Missing, stale and expired readings stay unknown, never zero, except a window that is full and resets later (`exhausted`): that is zero, whatever its age.
pub fn usage_score(profile: &Value, now: u64, model: &str) -> Option<u32> {
    if exhausted(profile, now, model).is_some() { return Some(0) }
    usage_score_live(profile, now, model)
}
/// A window of the login's reading that is full and resets later: the login is out until then, however old the reading (a window only fills further until its reset).
/// (scope, reset); the window that resets last when there are several.
pub fn exhausted(profile: &Value, now: u64, model: &str) -> Option<(String, u64)> {
    let a = &profile["allowance"];
    // "stale" is how the inventory publishes a reading over five minutes old: still a full window until its reset
    if !(a["state"] == "ok" || a["state"] == "stale") || a["at"].as_u64().unwrap_or(0) > now { return None }
    a["windows"].as_array().into_iter().flatten().filter(|w| applies(w, model) && w["resets_at"].as_u64().unwrap_or(0) > now && w["used_percent"].as_f64().map_or(false, |u| u >= 100.0))
        .map(|w| (w["scope"].as_str().unwrap_or("").to_string(), w["resets_at"].as_u64().unwrap_or(0))).max_by_key(|x| x.1)
}
fn usage_score_live(profile: &Value, now: u64, model: &str) -> Option<u32> {
    let a = &profile["allowance"];
    if a["state"] != "ok" || a["phase"].as_str().unwrap_or("complete") != "complete" || a["provider"].as_str().unwrap_or(profile["provider"].as_str().unwrap_or("")) != profile["provider"].as_str().unwrap_or("") { return None }
    let at = a["at"].as_u64().unwrap_or(0);
    if at == 0 || at > now || now - at > 300 { return None }
    let mut used: Option<u32> = None;
    for w in a["windows"].as_array().cloned().unwrap_or_default() {
        let reset = w["resets_at"].as_u64().unwrap_or(0);
        if !(applies(&w, model) && (reset == 0 || reset > now)) { continue }
        let n = w["used_percent"].as_f64().filter(|x| (0.0..=100.0).contains(x)).map(|x| (x * 1000.0) as u32).or_else(|| w["used_permille"].as_f64().filter(|x| (0.0..=1000.0).contains(x)).map(|x| (x * 100.0) as u32));
        used = match (used, n) { (Some(a), Some(b)) => Some(a.max(b)), (None, b) => b, (a, None) => a };
    }
    used.map(|u| 100_000u32.saturating_sub(u))
}
/// How old a reading may be for the choice between accounts: the inventory keeps one that does not change for [`KEEP_S`](super::provider_usage::KEEP_S), and the next look
/// comes up to five minutes and a little later.
const CHOICE_S: u64 = super::provider_usage::KEEP_S + 360;
/// Usage.rank: what the choice between accounts goes by: the score, and for a reading a few minutes old what it said. An account nobody uses reports the same numbers again
/// and again, so its reading is the one that is old: it is not to come after one that is nearly out.
fn rank(profile: &Value, now: u64, model: &str) -> u32 {
    usage_score(profile, now, model).or_else(|| {
        let at = profile["allowance"]["at"].as_u64().unwrap_or(0);
        if at == 0 || at > now || now - at > CHOICE_S || !matches!(profile["allowance"]["state"].as_str(), Some("ok" | "stale")) { return None }
        let mut p = profile.clone(); p["allowance"]["state"] = json!("ok"); p["allowance"]["at"] = json!(now);
        usage_score(&p, now, model)
    }).unwrap_or(0)
}
/// The other logins of the same identity as this one (`id` "" is the CLI's own login): an added account the inventory marks `sameAsDefault` (accounts_io `same_login`) is the
/// CLI's own login under another name, so the two are one account to failover: out on one is out on the other, and a request that ran out on one never moves to the other.
/// Nov 13: the default login and an added account were both person@example.com, and the menu showed them as two accounts.
pub fn same_logins(profiles: &[Value], provider: &str, id: &str, epoch: u64) -> Vec<(String, u64)> {
    let twin = |p: &&Value| p["provider"] == provider && p["sameAsDefault"] == true;
    let twins = || profiles.iter().filter(twin).map(|p| (p["id"].as_str().unwrap_or("").to_string(), p["epoch"].as_u64().unwrap_or(0)));
    if id.is_empty() { return twins().collect() }
    if !profiles.iter().any(|p| p["id"] == id && p["epoch"].as_u64().unwrap_or(0) == epoch && twin(&p)) { return vec![] }
    std::iter::once((String::new(), 0)).chain(twins().filter(|(i, e)| !(i == id && *e == epoch))).collect()
}
/// Hold.current for a login and every other login of its identity (`same_logins`).
pub fn login_held(get: &dyn Fn(&str) -> String, profiles: &[Value], provider: &str, id: &str, epoch: u64, model: &str, now: u64) -> bool {
    hold_current(get, provider, id, epoch, model, now) || same_logins(profiles, provider, id, epoch).iter().any(|(i, e)| hold_current(get, provider, i, *e, model, now))
}
/// Profile.eligible: connected, the provider's, offers the model, has allowance left, and is not held. A gateway account (accounts_io.rs `GATEWAY`) never is: it bills per
/// request and runs its own models, so it is used only by the threads that chose it, never as another account's failover or a one-shot's login.
pub fn eligible(get: &dyn Fn(&str) -> String, now: u64, provider: &str, model: &str, profile: &Value) -> bool {
    let id = profile["id"].as_str().unwrap_or("");
    profile["kind"] != crate::settings::accounts_io::GATEWAY && profile["provider"] == provider && profile["state"] == "connected" && !id.is_empty() && profile_model(profile, model) && usage_score(profile, now, model) != Some(0) && !hold_current(get, provider, id, profile["epoch"].as_u64().unwrap_or(0), model, now)
}
/// Pick.account: the eligible profile with the most remaining allowance. A reading that is unknown ranks as zero, so it comes after every known one; a tie goes to the
/// earliest saved profile.
pub fn pick_account(profiles: &[Value], get: &dyn Fn(&str) -> String, now: u64, provider: &str, model: &str) -> Option<Value> { pick_where(profiles, get, now, provider, model, &|_| true) }
/// Pick.account among the profiles `ok` lets through; every profile still counts for the holds of the ones of the same identity (`login_held`).
fn pick_where(profiles: &[Value], get: &dyn Fn(&str) -> String, now: u64, provider: &str, model: &str, ok: &dyn Fn(&Value) -> bool) -> Option<Value> {
    let xs: Vec<&Value> = profiles.iter().filter(|p| ok(p) && eligible(get, now, provider, model, p) && !login_held(get, profiles, provider, p["id"].as_str().unwrap_or(""), p["epoch"].as_u64().unwrap_or(0), model, now)).collect();
    let mut best = *xs.first()?; let mut score = rank(best, now, model);
    for p in xs.iter().skip(1) { let v = rank(p, now, model); if v > score { best = p; score = v } }
    Some(best.clone())
}
/// Pick.account without the accounts this request already ran out on: a request never goes back to one, whatever its hold says now. A profile of the same identity as one it
/// ran out on (`same_logins`: the CLI's own login under another name) counts as one it ran out on.
pub fn pick_untried(profiles: &[Value], tried: &[String], get: &dyn Fn(&str) -> String, now: u64, provider: &str, model: &str) -> Option<Value> {
    let out = |p: &Value| tried.contains(&accounts_id(p)) || same_logins(profiles, provider, p["id"].as_str().unwrap_or(""), p["epoch"].as_u64().unwrap_or(0)).iter().any(|(i, e)| tried.contains(&tried_id(i, *e)));
    pick_where(profiles, get, now, provider, model, &|p| !out(p))
}
fn accounts_id(p: &Value) -> String { format!("{}:{}", p["id"].as_str().unwrap_or(""), p["epoch"].as_u64().unwrap_or(0)) }
/// One entry of the list of logins a request has run out on.
pub fn tried_id(id: &str, epoch: u64) -> String { format!("{id}:{epoch}") }
/// Usage.reset: when a limit that came with no reset ends, from the login's own windows: the fullest window that applies and has a reset to come (0: none known).
/// A window's reading is used however old it is: a reset time does not go stale until it has passed.
pub fn window_reset(profile: &Value, model: &str, now: u64) -> u64 {
    let mut best = (-1.0f64, 0u64);
    for w in profile["allowance"]["windows"].as_array().cloned().unwrap_or_default() {
        let (reset, used) = (w["resets_at"].as_u64().unwrap_or(0), w["used_percent"].as_f64().or(w["used_permille"].as_f64().map(|x| x / 10.0)).unwrap_or(0.0));
        if applies(&w, model) && reset > now && used > best.0 { best = (used, reset) }
    }
    best.1
}
/// Hold.clearable: of `keys` (the hold records there are), the ones on this profile that are over or that a newer fact has ended: a hold past its end; a limit once a
/// reading taken after it shows allowance left in every window that applies (a weekly window still full keeps it); a failed login once the account's sign-in was checked
/// after it. The CLI's own login is the profile with id "" at epoch 0, its reading the default allowance (`allowance.claude`): its holds end the same ways.
pub fn clearable(profile: &Value, keys: &[String], get: &dyn Fn(&str) -> String, now: u64) -> Vec<String> {
    let (provider, id, epoch) = (profile["provider"].as_str().unwrap_or(""), profile["id"].as_str().unwrap_or(""), profile["epoch"].as_u64().unwrap_or(0));
    if profile["state"] != "connected" { return vec![] }
    let mine = hold_key(provider, id, epoch);
    keys.iter().filter(|k| k.starts_with(&mine)).filter(|k| {
        let o = rec(get, k);
        if o["scope"].as_str().unwrap_or("").is_empty() { return false }
        // one with no reset is gone once over; one past its known reset is left: it holds nothing, and the thread's return to its account reads when it ended (`preference_ready`)
        if !hold_active(&o, now) { return o["reset"].as_u64().unwrap_or(0) == 0 }
        let at = o["at"].as_u64().unwrap_or(0);
        let model = k.split_once("model:").map(|(_, m)| m.split_once(':').map_or(m, |(_, x)| x)).unwrap_or("");
        if o["auth"] == true { profile["checkedAt"].as_u64().unwrap_or(0) > at } else if o["start"] == true { false } else { profile["allowance"]["at"].as_u64().unwrap_or(0) > at && usage_score(profile, now, model).map_or(false, |s| s > 0) }
    }).cloned().collect()
}
/// The CLI's own login as a profile, for `clearable`: its reading is the default allowance the hub keeps (`allowance.claude`).
pub fn default_profile(provider: &str, allowance: &str) -> Value {
    json!({"provider":provider,"id":"","epoch":0,"state":"connected","allowance":serde_json::from_str::<Value>(allowance).unwrap_or(Value::Null)})
}
/// Hold.proven: a turn that completed on this login (and model) proves it is not out: every limit hold on it is over. A failed sign-in is left to the sign-in state.
pub fn proven(keys: &[String], get: &dyn Fn(&str) -> String, provider: &str, id: &str, epoch: u64, model: &str) -> Vec<String> {
    [hold_key(provider, id, epoch), hold_model_key(provider, id, epoch, model)].into_iter().filter(|k| keys.contains(k)).filter(|k| { let o = rec(get, k); !o["scope"].as_str().unwrap_or("").is_empty() && o["auth"] != true }).collect()
}
/// Pick.may_cross: a thread may leave its provider only when no account of it is eligible.
#[cfg(test)]
pub fn may_cross(profiles: &[Value], get: &dyn Fn(&str) -> String, now: u64, provider: &str, model: &str) -> bool { pick_account(profiles, get, now, provider, model).is_none() }
/// Reset.next: the earliest time any connected profile of the provider (or the thread's own login) is free again (0: none known).
pub fn next_reset(profiles: &[Value], get: &dyn Fn(&str) -> String, now: u64, provider: &str, model: &str, own_id: &str, own_epoch: u64) -> u64 {
    let earliest = |a: u64, b: u64| if a == 0 { b } else if b == 0 { a } else { a.min(b) };
    let mut best = hold_until(get, provider, own_id, own_epoch, model);
    for h in profiles {
        let r = hold_until(get, provider, h["id"].as_str().unwrap_or(""), h["epoch"].as_u64().unwrap_or(0), model);
        if h["provider"] == provider && h["state"] == "connected" && profile_model(h, model) && r > now { best = earliest(best, r) }
    }
    best
}
/// Preference: the thread's own provider, model, effort and binding before a failover, kept so it can return when the hold ends.
pub fn preference_key(thread: &str) -> String { format!("account.failover.preference.{thread}") }
/// Preference.save: the first failover of a run of them keeps what the thread was on; a later one (the record still describes where the thread is) only moves `active`.
pub fn preference_save(old: &str, provider: &str, model: &str, effort: &str, binding: &str, active: &str) -> String {
    let o: Value = serde_json::from_str(old).unwrap_or(Value::Null);
    let mut r = if o["activeProvider"] == provider && o["activeBinding"] == binding { o } else { json!({"provider":provider,"model":model,"effort":effort,"binding":binding}) };
    r["activeProvider"] = json!(provider); r["activeBinding"] = json!(active); r.to_string()
}
/// Preference.ready: the thread is still where the failover left it (`binding`), and the login it left has a reset that has come, is not held any more and can be used again. A hold
/// with no reset never reads as ready: it ends with a newer fact (`clearable`), and then `until` is 0 and nothing more is known, so the thread stays where it works.
pub fn preference_ready(rec_raw: &str, provider: &str, binding: &str, inventory: &[Value], get: &dyn Fn(&str) -> String, now: u64) -> Option<(String, u64)> {
    let o: Value = serde_json::from_str(rec_raw).ok()?;
    if o["activeProvider"] != provider || o["activeBinding"] != binding || o["provider"] != provider { return None }
    let b: Value = serde_json::from_str(o["binding"].as_str()?).ok()?;
    let (id, epoch, model) = (b["id"].as_str()?, b["epoch"].as_u64().unwrap_or(0), o["model"].as_str().unwrap_or(""));
    let until = hold_until(get, provider, id, epoch, model);
    if until == 0 || now < until || hold_current(get, provider, id, epoch, model, now) { return None }
    if !id.is_empty() && !inventory.iter().any(|p| p["id"] == id && p["epoch"] == epoch && p["provider"] == provider && p["state"] == "connected" && profile_model(p, model)) { return None }
    Some((id.to_string(), epoch))
}

#[cfg(test)]
mod outage_tests {
    use super::*;
    fn ny(z: &str) -> Option<crate::bots::clock::TzRule> { (z == "America/New_York").then(|| crate::bots::clock::TzRule::parse("EST5EDT,M3.2.0,M11.1.0")).flatten() }
    #[test] fn a_reset_in_claude_codes_words_is_read_in_its_zone() {
        let now = 1794092090; // 2026-11-07 17:54:50 EST
        assert_eq!(reset_words("You've hit your weekly limit · resets Nov 12, 3am (America/New_York)", now, &ny), 1794470400, "Nov 12 03:00 EST is 08:00 UTC");
        assert_eq!(reset_words("You've hit your limit · resets 8pm (America/New_York)", now, &ny), 1794099600, "today, still to come");
        assert_eq!(reset_words("You've hit your limit · resets 4:30pm (America/New_York)", now, &ny), 1794087000 + 86400, "passed today: tomorrow");
        assert_eq!(reset_words("You've hit your limit · resets Jan 2, 12am (America/New_York)", now, &ny), 1798866000, "a date already past is next year's");
        for t in ["You've hit your limit", "resets soon (America/New_York)", "resets 3am (Mars/Base)", "resets 13pm (America/New_York)", "resets 3am"] { assert_eq!(reset_words(t, now, &ny), 0, "{t}: no guess") }
    }
    #[test] fn reset_words_handles_both_directions_across_the_year_seam() {
        let ny_rule = ny("America/New_York").unwrap();
        let dec31_2300 = ny_rule.at(crate::bots::clock::days(2026, 12, 31) * 86400 + 23 * 3600);
        let dec31_2330 = ny_rule.at(crate::bots::clock::days(2026, 12, 31) * 86400 + 23 * 3600 + 1800);
        let jan01_0030 = ny_rule.at(crate::bots::clock::days(2027, 1, 1) * 86400 + 1800);
        let jan01_0300 = ny_rule.at(crate::bots::clock::days(2027, 1, 1) * 86400 + 3 * 3600);
        // On 31 Dec 2026 23:30 EST (already 2027 in UTC), "Jan 1, 3am" is 3.5 hours ahead (2027), not 364 days ago.
        assert_eq!(reset_words("You've hit your limit · resets Jan 1, 3am (America/New_York)", dec31_2330, &ny), jan01_0300);
        // On 1 Jan 2027 00:30 EST, "Dec 31, 11pm" is 90 minutes in the past (2026), not 365 days ahead (2027).
        assert_eq!(reset_words("You've hit your limit · resets Dec 31, 11pm (America/New_York)", jan01_0030, &ny), dec31_2300);
    }
    #[test] fn a_reading_with_allowance_or_a_completed_turn_ends_a_hold_on_any_login_the_default_too() {
        let now = 100_000;
        let ok = |used: f64| json!({"provider":"claude","state":"ok","at":now - 10,"windows":[{"scope":"five_hour","used_percent":used},{"scope":"seven_day","used_percent":40.0}]});
        let (named, dflt) = (hold_key("claude", "w", 2), hold_key("claude", "", 0));
        let rec = |reset: u64| json!({"scope":"claude","reset":reset,"at":now - 600}).to_string();
        let keys = vec![named.clone(), dflt.clone()];
        let get = |k: &str| if k == named || k == dflt { rec(0) } else { String::new() };
        let w = json!({"id":"w","provider":"claude","epoch":2,"state":"connected","allowance":ok(10.0)});
        assert_eq!(clearable(&w, &keys, &get, now), [named.clone()]);
        assert_eq!(clearable(&default_profile("claude", &ok(28.0).to_string()), &keys, &get, now), [dflt.clone()], "the CLI's own login: on Nov 7 it had 72% left and was held all the same");
        assert!(clearable(&default_profile("claude", &ok(100.0).to_string()), &keys, &get, now).is_empty(), "a window still full keeps it");
        assert!(clearable(&json!({"id":"w","provider":"claude","epoch":2,"state":"unchecked","allowance":ok(10.0)}), &keys, &get, now).is_empty(), "an unchecked login proves nothing yet");
        let far = |k: &str| if k == named { rec(now + 86400 * 4) } else { String::new() };
        assert_eq!(clearable(&w, &keys, &far, now), [named.clone()], "a weekly reset days away ends early when every window shows allowance");
        let gone = |k: &str| if k == named { json!({"scope":"claude","reset":0,"at":now - UNKNOWN_HOLD_S - 1}).to_string() } else { String::new() };
        assert_eq!(clearable(&json!({"id":"w","provider":"claude","epoch":2,"state":"connected"}), &keys, &gone, now), [named.clone()], "past its end, with no reading at all");
        let reset_past = |k: &str| if k == named { json!({"scope":"claude","reset":now - 1,"at":now - 9000}).to_string() } else { String::new() };
        assert!(clearable(&json!({"id":"w","provider":"claude","epoch":2,"state":"connected"}), &keys, &reset_past, now).is_empty() && !hold_current(&reset_past, "claude", "w", 2, "", now), "past a known reset it holds nothing, and its record is left for the thread's return");
        let start_hold = |k: &str| if k == named { missing_limit("claude", "could not start claude: claude is not installed", now - 60).json(now - 60) } else { String::new() };
        assert!(clearable(&w, &keys, &start_hold, now).is_empty(), "a usage reading does not clear a failed-start hold");
        let model = hold_model_key("claude", "w", 2, "opus"); let mk = vec![named.clone(), model.clone(), hold_key("claude", "a", 1)];
        let mixed = |k: &str| if k == named || k == model { rec(0) } else if k == hold_key("claude", "a", 1) { json!({"scope":"claude","reset":0,"at":1,"auth":true}).to_string() } else { String::new() };
        assert_eq!(proven(&mk, &mixed, "claude", "w", 2, "opus"), [named.clone(), model.clone()], "a completed turn ends the login's and its model's holds");
        assert!(proven(&mk, &mixed, "claude", "a", 1, "").is_empty(), "never a failed sign-in");
    }
    fn none(_: &str) -> String { String::new() }
    #[test] fn a_provider_error_envelope_with_a_quota_signal_is_a_limit_and_the_scope_follows_the_words() {
        let l = classify("codex", "gpt-6.1-sol", &json!({"type":"turn.failed","error":{"message":"You've hit your usage limit. Try again later.","resets_at":2000}})).unwrap();
        assert_eq!((l.scope.as_str(), l.reset), ("codex", 2000), "a bare usage limit is account capacity");
        let m = classify("codex", "gpt-6.1-sol", &json!({"type":"turn.failed","message":"You've hit your usage limit for gpt-6.1-sol"})).unwrap(); assert_eq!(m.scope, "codex/gpt-6.1-sol", "the 'for <model>' form is the model's");
        assert_eq!(classify("claude", "opus", &json!({"type":"result","is_error":true,"result":"Claude AI usage limit reached|1700000000"})).unwrap().scope, "claude");
        assert_eq!(classify("claude", "opus", &json!({"type":"result","is_error":true,"result":"You've hit your limit"})).unwrap().scope, "claude", "Claude Code's own words are the account's");
        let r = classify("claude", "opus", &json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"seven_day","resetsAt":3000}})).unwrap(); assert_eq!((r.reason.as_str(), r.reset), ("Provider usage limit (seven_day)", 3000));
        assert_eq!(classify("claude", "opus", &json!({"type":"assistant","error":"rate_limit","message":{"content":[{"text":"limit"}]}})).unwrap().reason, "limit");
        assert_eq!(classify("codex", "m", &json!({"type":"turn.failed","error":{"message":"x","scope":"model"},"scope":"account"})).map(|l| l.scope), None, "no quota words: not a limit");
        assert_eq!(classify("codex", "m", &json!({"type":"turn.failed","error":{"code":"rate_limit_exceeded","message":"slow down","scope":"model"}})).unwrap().scope, "codex/m", "an explicit protocol scope wins");
    }
    #[test] fn ordinary_text_and_non_quota_failures_are_never_a_limit() {
        assert_eq!(classify("claude", "o", &json!({"type":"assistant","message":{"content":[{"text":"the weekly limit of my patience"}]}})), None, "an assistant message is not an error envelope");
        assert_eq!(classify("claude", "o", &json!({"type":"result","is_error":true,"result":"authentication failed: usage limit"})), None);
        assert_eq!(classify("claude", "o", &json!({"type":"error","error":{"message":"turn cancelled: weekly limit"}})), None); assert_eq!(classify("claude", "o", &json!({"type":"result","is_error":false,"result":"usage limit reached"})), None);
    }
    #[test] fn a_failed_login_is_read_from_an_error_envelope_only_and_is_not_a_limit() {
        for o in [json!({"type":"result","is_error":true,"result":"Invalid API key · Please run /login"}), json!({"type":"error","error":{"type":"authentication_error","message":"nope"}}), json!({"type":"turn.failed","error":{"message":"OAuth token has expired"}})] {
            let l = auth_failure("claude", &o).unwrap(); assert!(l.auth && l.scope == "claude" && l.reset == 0, "{o}"); assert_eq!(classify("claude", "o", &o), None, "{o}: never a capacity signal"); }
        assert_eq!(auth_failure("claude", &json!({"type":"assistant","message":{"content":[{"text":"please run /login"}]}})), None, "an assistant saying it is not a failure");
        assert_eq!(auth_failure("claude", &json!({"type":"result","is_error":false,"result":"please run /login"})), None, "nor a good result");
        assert_eq!(auth_failure("claude", &json!({"type":"error","message":"turn cancelled: not logged in"})), None);
        assert_eq!(auth_failure("claude", &json!({"type":"result","is_error":true,"result":"Overloaded"})), None, "a provider's bad day is neither");
        // Nov 7: the words Claude Code 2.1.319 ended every turn with once its refresh token was dead; the lock timeout beside them is not one
        for t in ["Failed to authenticate: OAuth session expired and could not be refreshed", "OAuth refresh token is no longer valid; run /login to re-authenticate", "API Error: 401 {\"type\":\"error\",\"error\":{\"type\":\"authentication_error\"}}"] {
            let o = json!({"type":"result","is_error":true,"result":t}); assert!(auth_failure("claude", &o).unwrap().auth, "{t}"); assert_eq!(classify("claude", "o", &o), None, "{t}"); assert!(auth_text(t), "{t}"); }
        assert!(auth_failure("claude", &json!({"type":"assistant","error":"authentication_failed","message":{"content":[{"type":"text","text":"Failed to authenticate: OAuth session expired and could not be refreshed"}]}})).unwrap().auth);
        let lock = json!({"type":"result","is_error":true,"result":"OAuth access token could not be refreshed: another Claude Code process is holding the refresh lock"});
        assert_eq!(auth_failure("claude", &lock), None, "contention for the refresh lock is not a dead login"); assert!(!auth_text("OAuth access token could not be refreshed: another Claude Code process is holding the refresh lock"));
        let plain = Value::from(serde_json::from_str::<Value>(&Limit { scope: "c".into(), reason: "r".into(), reset: 0, auth: false, start: false }.json(1)).unwrap());
        assert!(!plain.as_object().unwrap().contains_key("auth") && !plain.as_object().unwrap().contains_key("start"), "the record of a plain limit is as it always was");
        let start = Value::from(serde_json::from_str::<Value>(&missing_limit("claude", "claude is not installed", 10).json(10)).unwrap());
        assert_eq!(start["start"], json!(true));
    }
    #[test] fn a_request_never_goes_back_to_an_account_it_ran_out_on() {
        let xs = vec![json!({"id":"a","epoch":1,"provider":"claude","state":"connected"}), json!({"id":"b","epoch":1,"provider":"claude","state":"connected"})];
        assert_eq!(pick_untried(&xs, &[tried_id("a", 1)], &none, 5, "claude", "m").unwrap()["id"], "b");
        assert_eq!(pick_untried(&xs, &[tried_id("a", 1), tried_id("b", 1)], &none, 5, "claude", "m"), None);
        // b is the CLI's own login added again: a request that ran out on the CLI's login does not take it, and a hold on the login holds it
        let mut ys = xs.clone(); ys[1]["sameAsDefault"] = json!(true);
        assert_eq!(same_logins(&ys, "claude", "", 0), vec![("b".to_string(), 1)]); assert_eq!(same_logins(&ys, "claude", "b", 1), vec![(String::new(), 0)]); assert!(same_logins(&ys, "claude", "a", 1).is_empty());
        assert_eq!(pick_untried(&ys, &[tried_id("", 0)], &none, 5, "claude", "m").unwrap()["id"], "a", "not b: the same account");
        let held = |k: &str| if k == hold_key("claude", "", 0) { json!({"scope":"claude","reset":99,"at":1}).to_string() } else { String::new() };
        assert!(login_held(&held, &ys, "claude", "b", 1, "m", 5) && !login_held(&held, &ys, "claude", "a", 1, "m", 5));
        assert_eq!(pick_account(&ys, &held, 5, "claude", "m").unwrap()["id"], "a");
    }
    fn prof(id: &str, epoch: u64, left: Option<f64>) -> Value {
        let allow = left.map(|u| json!({"state":"ok","provider":"claude","at":10,"windows":[{"scope":"five_hour","used_percent":u}]})).unwrap_or(Value::Null);
        json!({"id":id,"provider":"claude","state":"connected","epoch":epoch,"catalog":[{"id":"opus"}],"allowance":allow})
    }
    #[test] fn the_account_with_the_most_allowance_left_is_picked_and_unknown_comes_after_known() {
        let ps = vec![prof("a", 1, Some(80.0)), prof("b", 1, Some(20.0)), prof("c", 1, None)];
        assert_eq!(pick_account(&ps, &none, 10, "claude", "opus").unwrap()["id"], "b", "80 used leaves 20, 20 used leaves 80; the unknown one ranks last but is eligible");
        assert_eq!(pick_account(&[prof("c", 1, None), prof("d", 1, None)], &none, 10, "claude", "opus").unwrap()["id"], "c", "with nothing known the saved order stands");
        let known = vec![prof("a", 1, Some(80.0)), prof("b", 1, Some(20.0))]; assert_eq!(pick_account(&known, &none, 10, "claude", "opus").unwrap()["id"], "b");
        let spent = vec![prof("a", 1, Some(100.0)), prof("b", 1, Some(50.0))]; assert_eq!(pick_account(&spent, &none, 10, "claude", "opus").unwrap()["id"], "b", "an exhausted account is not eligible");
        assert!(pick_account(&[prof("a", 1, Some(100.0))], &none, 10, "claude", "opus").is_none()); assert!(may_cross(&[prof("a", 1, Some(100.0))], &none, 10, "claude", "opus"), "none eligible: the thread may leave the provider");
        assert!(!may_cross(&known, &none, 10, "claude", "opus"));
    }
}

#[cfg(test)]
mod tests {
    #[test] fn only_antigravity_refusal_signals_quota_among_acp_stops() {
        use crate::agents::providers::{acp, agy};
        let out = agy::line(&mut agy::Acp::default(), &agy::AgyTurn::default(),
            &serde_json::json!({"id":3,"result":{"stopReason":"refusal","usage":{"outputTokens":7}}}));
        assert!(super::classify("antigravity", "model", &out.emit[0]).is_some());
        assert_eq!(out.emit[0]["usage"]["output_tokens"], 7);
        for reason in ["refusal", "cancelled", "max_turn_requests", "max_tokens"] {
            let rows = acp::finished_with(&mut acp::Acp::default(), &serde_json::json!({"stopReason":reason}));
            let msg = rows[0]["message"].as_str().unwrap();
            let failure = serde_json::json!({"type":"turn.failed","message":msg});
            assert!(super::classify("antigravity", "model", &failure).is_none(), "{msg}");
        }
    }
    #[test] fn a_full_window_is_out_until_its_reset_however_old_the_reading() {
        let p = |at: u64| serde_json::json!({"provider":"claude","allowance":{"state":"ok","at":at,"provider":"claude","windows":[{"scope":"seven_day","used_percent":100.0,"resets_at":5000}]}});
        assert_eq!(usage_score(&p(100), 1000, "opus"), Some(0), "a reading 900 s old"); assert_eq!(exhausted(&p(100), 1000, ""), Some(("seven_day".into(), 5000)));
        assert_eq!(usage_score(&p(100), 6000, "opus"), None, "its reset has come: unknown, not out");
    }

    use super::*; 

    #[test] fn an_idle_account_is_chosen_before_one_that_is_nearly_out_although_its_reading_is_older() {
        let p = |id: &str, used: f64, at: u64, state: &str| serde_json::json!({"id":id,"provider":"claude","epoch":1,"state":"connected","catalog":[],"allowance":{"state":state,"at":at,"windows":[{"scope":"five_hour","used_percent":used,"resets_at":99_000}]}});
        let none = |_: &str| String::new(); let pick = |ps: &[Value]| super::pick_account(ps, &none, 10_000, "claude", "").unwrap()["id"].as_str().unwrap().to_string();
        for (age, state) in [(301, "ok"), (330, "ok"), (361, "stale"), (1800, "ok"), (2160, "ok")] { assert_eq!(pick(&[p("low", 97.0, 9_990, "ok"), p("idle", 2.0, 10_000 - age, state)]), "idle", "read {age} s ago") }
        assert_eq!(pick(&[p("low", 97.0, 9_990, "ok"), p("old", 2.0, 10_000 - 2161, "ok")]), "low", "a reading this old says nothing");
        assert_eq!(pick(&[p("low", 97.0, 9_990, "ok"), p("failed", 2.0, 9_990, "unavailable")]), "low");
        assert!(super::usage_score(&p("idle", 2.0, 9_600, "ok"), 10_000, "").is_none(), "what is shown of it, and what ends a hold, still wants a new reading");
    }
    #[test] fn a_gateway_account_is_never_another_accounts_stand_in() {
        let ok = serde_json::json!({"state":"ok","at":1000,"windows":[{"scope":"five_hour","used_percent":10.0}]});
        let p = |id: &str, kind: &str| serde_json::json!({"id":id,"provider":"claude","kind":kind,"epoch":1,"state":"connected","catalog":[],"allowance":ok.clone()});
        let none = |_: &str| String::new();
        assert!(super::eligible(&none, 1000, "claude", "", &p("w", "")) && !super::eligible(&none, 1000, "claude", "", &p("g", "gateway")));
        let ps = vec![p("g", "gateway"), p("w", "")];
        assert_eq!(super::pick_account(&ps, &none, 1000, "claude", "").unwrap()["id"], "w", "the claude.ai account, never the gateway");
        assert!(super::pick_account(&ps[..1], &none, 1000, "claude", "").is_none());
    }

    #[test] fn reset_words_handles_length_changing_unicode_without_panic() {
        let utc = |z: &str| (z == "UTC").then(|| crate::bots::clock::TzRule::parse("UTC0").unwrap());
        let now = 1_760_000_000u64;
        // İ (U+0130, 2B -> 3B under Unicode to_lowercase) and K (U+212A, 3B -> 1B) before "resets "
        assert!(super::reset_words("İ limit · resets Nov 12, 3am (UTC)", now, &utc) > now);
        assert!(super::reset_words("K limit · resets Nov 12, 3am (UTC)", now, &utc) > now);
    }
}
