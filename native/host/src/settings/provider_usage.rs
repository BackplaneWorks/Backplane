//! Remaining usage of the providers without named accounts: Antigravity, Grok, Muse, OpenCode, Pi and Oh My Pi (#1337). Each is read the way its own CLI offers,
//! with no model turn, and kept as the setting `allowance.<provider>`, the shape the Claude and Codex readings have (`provider`, `state`, `at`, `windows` of
//! `scope`, `label`, `used_percent`, `resets_at`), so Settings › Accounts, the model chip, `account_list` and failover read every provider the same way:
//! - Antigravity: `agy usage --json` (agy 1.5.22): `command.data.groups[].buckets[]`, a bucket a window (`window` "5h" or "weekly", `remaining_fraction`,
//!   `reset_time`), a group a model family ("Gemini Models", "Claude and GPT models"); its windows name the models they bind (`models`). No other command
//!   of agy's and no service of its own is asked. Only while turns run on the person's own agy: Backplane's
//!   pinned agent signs in on its own profile, which the CLI does not read.
//! - Grok: `_x.ai/billing` on `grok agent stdio` (ACP): `creditUsagePercent` of the current period (weekly), its end, the plan tier.
//! - Muse: `muse usage --json`: `allowance.window` (the 5-hour-class block) and `allowance.weekly`, used percent and reset in ms, the tier.
//! - Oh My Pi: `omp usage --json`: each signed-in provider account's limits (window, used fraction, reset).
//! - Pi and OpenCode report nothing: `state` "unreported", and the Accounts page says so beside what the hub saw itself (turns and tokens today, from
//!   the `tok.dv.<day>|<provider>` totals; the last rate limit a turn met, `allowance.seen.<provider>`, written by the failover driver).
//! Nothing here reads a token or a provider's files: only what the CLI prints, and no email or account id is kept from it.
use crate::{agents::proc::Cli, hub::Hub, proc::{self, Kind}};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

/// The providers this module reads, in the failover order's sense (Antigravity before Grok), then the rest.
pub const OTHERS: &[&str] = &["antigravity", "grok", "muse", "omp", "pi", "opencode"];
/// How often a reading is taken.
pub const EVERY: Duration = Duration::from_secs(300);
/// A reading the same as the last is written again only after this long: the log keeps the change, not every look.
pub const KEEP_S: u64 = 1800;
/// The CLI each provider runs.
pub fn cli_of(provider: &str) -> &str { if provider == "antigravity" { "agy" } else { provider } }
pub fn key(provider: &str) -> String { format!("allowance.{provider}") }
/// The last rate limit a turn of the provider met: `{scope, reason, reset, at}` (settings/driver.rs `on_limit`).
pub fn seen_key(provider: &str) -> String { format!("allowance.seen.{provider}") }
fn name(p: &str) -> String { super::fallback::provider_name(p) }
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn pct(x: f64) -> f64 { (x.clamp(0.0, 100.0) * 10.0).round() / 10.0 }
/// Epoch seconds from a provider's reset: ISO text, or a number in seconds or milliseconds.
fn when_of(v: &Value) -> Option<u64> {
    if let Some(t) = v.as_str() { return super::accounts_io::parse_iso(t) }
    let n = v.as_f64()?; if n <= 0.0 { return None }
    Some(if n > 1e11 { (n / 1000.0) as u64 } else { n as u64 })
}

// ---- what each CLI prints, as windows ----

/// The words of a window's length: "5-hour", "Weekly", "Monthly", "Daily", else "<n>h".
fn span_label(minutes: u64) -> String { match minutes { 300 => "5-hour".into(), 10080 => "Weekly".into(), 1440 => "Daily".into(), m if (40_000..=45_000).contains(&m) => "Monthly".into(), m if m % 1440 == 0 && m > 0 => format!("{}-day", m / 1440), m if m % 60 == 0 && m > 0 => format!("{}-hour", m / 60), m => format!("{m}-minute") } }
fn span_scope(minutes: u64) -> String { match minutes { 300 => "five_hour".into(), 10080 => "seven_day".into(), 1440 => "day".into(), m if (40_000..=45_000).contains(&m) => "month".into(), m => format!("{m}m") } }

/// A window's length in minutes from Antigravity's `window` ("5h", "weekly", "daily", "<n>h", "<n>d", "<n>m"), else from the bucket's name ("Five Hour Limit Remaining").
fn agy_minutes(window: &str, name: &str) -> Option<u64> {
    let w = window.trim().to_lowercase();
    match w.as_str() { "weekly" | "week" => return Some(10080), "daily" | "day" => return Some(1440), "monthly" | "month" => return Some(43_200), _ => {} }
    if let Some(u) = w.chars().last().filter(|_| w.len() > 1) {
        let per = match u { 'm' => 1, 'h' => 60, 'd' => 1440, 'w' => 10080, _ => 0 };
        if let Some(n) = w[..w.len() - 1].parse::<u64>().ok().filter(|n| per > 0 && *n > 0 && *n <= 100_000) { return Some(n * per) }
    }
    let k = name.to_lowercase();
    if k.contains("five hour") || k.contains("5 hour") || k.contains("5-hour") { Some(300) } else if k.contains("week") { Some(10080) } else if k.contains("day") || k.contains("daily") { Some(1440) } else { None }
}
/// Antigravity's `agy usage --json` (agy 1.5.22): `command.data.groups[]` (a model family: "Gemini Models", "Claude and GPT models"), each with `buckets[]` of
/// `window` ("5h", "weekly"), `remaining_fraction` 0..=1 and `reset_time` (ISO; the Unix epoch's zero for a window not used yet, which has no reset to show).
/// A group's words name the models it binds: "Gemini Models" binds gemini, "Claude and GPT models" claude and gpt. Err: the CLI's own `status` is not SUCCESS.
pub fn agy_usage(v: &Value) -> Result<Vec<Value>, String> {
    let status = s(v, "status");
    if status != "SUCCESS" {
        let why = [s(&v["error"], "message"), s(v, "error"), s(v, "message"), s(v, "response")].into_iter().map(last_line).find(|w| !w.is_empty()).unwrap_or_default();
        return Err(match (status.is_empty(), why.is_empty()) { (true, true) => "agy usage reported no status".into(), (true, false) => format!("agy usage: {why}"), (false, true) => format!("agy usage: {}", last_line(status)), (false, false) => format!("agy usage: {} ({why})", last_line(status)) });
    }
    let mut out = vec![];
    for g in v["command"]["data"]["groups"].as_array().into_iter().flatten().take(20) {
        let group = s(g, "name").trim(); let group = group.trim_end_matches(" Models").trim_end_matches(" models").trim();
        let models: Vec<String> = group.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty() && !matches!(*w, "and" | "models" | "model")).map(str::to_string).collect();
        if models.is_empty() { continue }
        let slug = models.join("_");
        for b in g["buckets"].as_array().into_iter().flatten().take(20) {
            let Some(left) = b["remaining_fraction"].as_f64().filter(|f| f.is_finite()) else { continue };
            let Some(minutes) = agy_minutes(s(b, "window"), s(b, "name")) else { continue };
            let mut w = json!({"scope":format!("{}_{slug}", span_scope(minutes)),"label":format!("{group} {}", span_label(minutes).to_lowercase()),"used_percent":pct((1.0 - left.clamp(0.0, 1.0)) * 100.0),"window_minutes":minutes,"models":models});
            // 1970-01-01T00:00:00Z: the window has not been used, so nothing resets (never "56 years ago")
            if let Some(r) = super::accounts_io::parse_iso(s(b, "reset_time")).filter(|r| *r > 0) { w["resets_at"] = json!(r) }
            out.push(w);
        }
    }
    Ok(out)
}
/// The JSON object a CLI printed: its whole output, or its last line that is one (a notice printed before it is passed over).
fn json_out(out: &str) -> Option<Value> {
    serde_json::from_str::<Value>(out.trim()).ok().filter(Value::is_object)
        .or_else(|| out.lines().rev().map(str::trim).filter(|l| l.starts_with('{')).find_map(|l| serde_json::from_str::<Value>(l).ok()))
}
/// Grok's `_x.ai/billing` result: the period's credit use, and the plan tier.
pub fn grok_billing(r: &Value) -> (Vec<Value>, String) {
    let c = &r["config"];
    let tier = s(r, "subscription_tier").to_string();
    let Some(used) = c["creditUsagePercent"].as_f64() else { return (vec![], tier) };
    let kind = s(&c["currentPeriod"], "type").to_uppercase();
    let minutes = if kind.contains("WEEK") { 10080 } else if kind.contains("MONTH") { 43_200 } else if kind.contains("DAY") || kind.contains("DAILY") { 1440 } else { 0 };
    let end = when_of(&c["currentPeriod"]["end"]).or_else(|| when_of(&c["billingPeriodEnd"]));
    let mut w = json!({"scope":if minutes == 0 { "period".to_string() } else { span_scope(minutes) },"label":if minutes == 0 { "Billing period".to_string() } else { span_label(minutes) },"used_percent":pct(used)});
    if minutes > 0 { w["window_minutes"] = json!(minutes) }
    if let Some(e) = end { w["resets_at"] = json!(e) }
    (vec![w], tier)
}
/// Muse's `usage --json`: Ok(windows, tier), or why it has none (it sends none before the first use in a new window).
pub fn muse_usage(v: &Value) -> Result<(Vec<Value>, String), String> {
    let a = &v["allowance"];
    if !a.is_object() { return Err(if s(v, "reason") == "server_sent_no_usage" { "Muse has sent no usage yet: it does after the first use in a window".into() } else { let h = s(v, "hint"); if h.is_empty() { "Muse reported no usage".into() } else { format!("Muse: {h}") } }) }
    let mut ws = vec![];
    for (k, default) in [("window", 300u64), ("weekly", 10080)] {
        let b = &a[k]; let Some(u) = b["usedPercent"].as_f64() else { continue };
        let minutes = b["windowDurationMins"].as_u64().filter(|m| *m > 0).unwrap_or(default);
        let mut w = json!({"scope":span_scope(minutes),"label":span_label(minutes),"used_percent":pct(u),"window_minutes":minutes});
        if let Some(r) = when_of(&b["resetsAtMs"]) { w["resets_at"] = json!(r) }
        ws.push(w);
    }
    Ok((ws, s(a, "tier").to_string()))
}
/// Oh My Pi's `usage --json`: every report's limits, named by the provider they are of ("anthropic 5-hour"). No account email or id is kept.
pub fn omp_usage(v: &Value) -> Vec<Value> {
    let mut out = vec![];
    for r in v["reports"].as_array().into_iter().flatten().take(20) {
        for l in r["limits"].as_array().into_iter().flatten().take(20) {
            let a = &l["amount"];
            let frac = a["usedFraction"].as_f64()
                .or_else(|| match (a["used"].as_f64(), a["limit"].as_f64()) { (Some(u), Some(m)) if m > 0.0 => Some(u / m), _ => None })
                .or_else(|| (s(a, "unit") == "percent").then(|| a["used"].as_f64().map(|u| u / 100.0)).flatten())
                .or_else(|| a["remainingFraction"].as_f64().map(|r| 1.0 - r));
            let Some(frac) = frac else { continue };
            let provider = [s(&l["scope"], "provider"), s(r, "provider")].into_iter().find(|p| !p.is_empty()).unwrap_or("omp");
            let win = &l["window"];
            let minutes = win["durationMs"].as_f64().map(|m| (m / 60_000.0).round() as u64).unwrap_or(0);
            let what = [s(win, "label"), s(l, "label")].into_iter().find(|x| !x.is_empty()).map(str::to_string).unwrap_or_else(|| span_label(minutes));
            let mut w = json!({"scope":format!("{provider}/{}", s(l, "id")),"label":format!("{provider} {what}"),"used_percent":pct(frac * 100.0)});
            if !provider.eq_ignore_ascii_case("omp") { w["provider"] = json!(provider.to_lowercase()); }
            if minutes > 0 { w["window_minutes"] = json!(minutes) }
            if let Some(m) = l["scope"]["modelId"].as_str().filter(|m| !m.is_empty()) { w["models"] = json!([m.to_lowercase()]) }
            if let Some(t) = when_of(&win["resetsAt"]) { w["resets_at"] = json!(t) }
            out.push(w);
        }
    }
    out
}

/// One reading as the setting keeps it. `got`: Ok(windows, plan) or why there are none; `source` names how it was read.
pub fn reading(provider: &str, source: &str, got: Result<(Vec<Value>, String), String>, now: u64) -> Value {
    match got {
        Ok((ws, plan)) => {
            let mut a = json!({"provider":provider,"state":"ok","at":now,"attempted_at":now,"source":source,"windows":ws});
            if !plan.is_empty() { a["plan"] = json!(super::accounts_io::label(&plan)) }
            if a["windows"].as_array().map_or(true, Vec::is_empty) { a["reason"] = json!(format!("{} reported no limit windows", name(provider))) }
            a
        }
        Err(why) => json!({"provider":provider,"state":"unavailable","at":0,"attempted_at":now,"source":source,"reason":why.chars().take(200).collect::<String>(),"windows":[]}),
    }
}
/// A provider whose CLI tells nothing of its limits.
pub fn unreported(provider: &str, now: u64) -> Value { json!({"provider":provider,"state":"unreported","at":0,"attempted_at":now,"source":"none","reason":format!("usage not reported by {}", name(provider)),"windows":[]}) }
/// Whether a new reading is written: what it says changed (the times of the look aside), or the kept one is older than [`KEEP_S`]. A failed look never replaces a good reading's
/// windows (they stand, as a last reading, until their resets).
pub fn worth(old: &str, new: &Value, now: u64) -> bool {
    let o: Value = serde_json::from_str(old).unwrap_or(Value::Null);
    if o.is_null() { return true }
    if new["state"] == "unavailable" && o["state"] == "ok" && o["windows"].as_array().map_or(false, |w| !w.is_empty()) { return false }
    let bare = |v: &Value| { let mut v = v.clone(); if let Some(m) = v.as_object_mut() { m.remove("at"); m.remove("attempted_at"); } v };
    bare(&o) != bare(new) || now.saturating_sub(o["attempted_at"].as_u64().unwrap_or(0)) >= KEEP_S
}

// ---- reading the CLIs ----

async fn run(cmd: &Path, args: &[&str], limit: Duration) -> Option<(i32, String, String)> { run_env_unset(cmd, args, limit, &[], &[]).await }
fn unshim_cmd(cmd: &Path) -> (std::path::PathBuf, Vec<String>) {
    if cfg!(windows) {
        if let Some((prog, pre)) = crate::agents::proc::unshim(cmd, &|| crate::agents::proc::find_in(crate::agents::proc::search_dirs(), "node", true)) {
            return (prog, pre);
        }
    }
    (cmd.to_path_buf(), vec![])
}
/// Extra environment variables for `agy usage --json`: disables CLI auto-update and passes
/// `SSH_CONNECTION=backplane` when a file-based refresh token is present with no SSH var set
/// (matching `agy.rs`, `models_probe.rs`, and `onboard.rs` after headless remote OAuth sign-in).
pub(crate) fn agy_usage_env(file: Option<&str>, var: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, &'static str)> {
    let mut env = vec![("AGY_CLI_DISABLE_AUTO_UPDATE", "1")];
    if crate::agents::providers::agy_cli::storage_need_ssh(file, var) {
        env.push(("SSH_CONNECTION", "backplane"));
    }
    env
}
fn agy_usage_env_here(home: &Path) -> Vec<(&'static str, &'static str)> {
    agy_usage_env(
        std::fs::read_to_string(crate::agents::providers::agy_cli::token_file(home)).ok().as_deref(),
        |k| std::env::var(k).ok(),
    )
}
/// [`run`] with `env` added and `unset` taken out of the CLI's environment (agy's sign-in store: agy_cli.rs `storage_unset` / `storage_need_ssh`).
async fn run_env_unset(cmd: &Path, args: &[&str], limit: Duration, env: &[(&str, &str)], unset: &[&str]) -> Option<(i32, String, String)> {
    let (prog, pre) = unshim_cmd(cmd);
    let mut c = proc::tokio_cmd_probe(Kind::Agent, &prog);
    for k in unset { c.env_remove(k); }
    for (k, v) in env { c.env(k, v); }
    if let Some(p) = Cli::from_env().child_path() { c.env("PATH", p); }
    // a read in its own scratch folder, so nothing the CLI writes beside its working folder lands in a project
    let tmp = std::env::temp_dir(); c.current_dir(&tmp);
    c.args(&pre).args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let child = tokio::time::timeout(limit, proc::spawn_off_worker(c)).await.ok()?.ok()?;
    let out = tokio::time::timeout(limit, child.wait_with_output()).await.ok()?.ok()?;
    Some((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
}
fn last_line(e: &str) -> String { e.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").chars().take(160).collect() }
/// JSON-RPC over stdio: each request sent once the answer to the one before it came (an ACP agent reads its `initialize` first); the last answer's `result`.
async fn rpc(cmd: &Path, args: &[&str], reqs: &[Value], limit: Duration) -> Result<Value, String> {
    let (prog, pre) = unshim_cmd(cmd);
    let mut c = proc::tokio_cmd_probe(Kind::Agent, &prog);
    if let Some(p) = Cli::from_env().child_path() { c.env("PATH", p); }
    c.current_dir(std::env::temp_dir());
    c.args(&pre).args(args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let mut child = proc::spawn_off_worker(c).await.map_err(|_| "it did not start".to_string())?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else { return Err("it did not start".into()) };
    let r = tokio::time::timeout(limit, async {
        let mut lines = tokio::io::BufReader::new(stdout).lines(); let mut last = Value::Null;
        for q in reqs {
            stdin.write_all(format!("{q}\n").as_bytes()).await.map_err(|_| "it closed its input".to_string())?; let _ = stdin.flush().await;
            loop {
                let Ok(Some(l)) = lines.next_line().await else { return Err("it ended before it answered".to_string()) };
                let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
                if v["id"] != q["id"] { continue }
                if v["error"].is_object() { return Err(s(&v["error"], "message").chars().take(160).collect()) }
                last = v["result"].clone(); break;
            }
        }
        Ok(last)
    }).await.unwrap_or_else(|_| Err("it did not answer in time".into()));
    let _ = child.start_kill(); let _ = child.wait().await;
    r
}
/// Whether the person's agy has a sign-in on record: either the legacy/SSH token file (`antigravity-oauth-token`),
/// agy 1.5.22+'s keyring scope marker (`credential-user-scope` in the user config dir), or a live `agy models` list already
/// discovered by `models_probe` (covers OS-keyring-only sign-ins on agy 1.5.10–1.5.21 where no marker file is written).
/// `standin`: stand-in CLIs (`BACKPLANE_AGENTS`, tests), which are always asked.
pub fn agy_signed_in_in(standin: bool, os: crate::plat::dirs::Os, home: &Path, env: crate::plat::dirs::Env) -> bool {
    standin || crate::agents::providers::agy_cli::has_sign_in_in(os, home, env)
}
/// [`agy_signed_in_in`] plus `has_models` (whether a live `agy models` scan already returned models for this sign-in).
pub fn agy_signed_in_or_models(standin: bool, has_models: bool, os: crate::plat::dirs::Os, home: &Path, env: crate::plat::dirs::Env) -> bool {
    has_models || agy_signed_in_in(standin, os, home, env)
}
/// [`agy_signed_in_in`] for this OS under `home` (no process env override, so temp-home tests stay isolated).
pub fn agy_signed_in(standin: bool, home: &Path) -> bool { agy_signed_in_in(standin, crate::plat::dirs::OS, home, &|_| None) }
/// Turn one `agy usage --json` process result into a reading, mapping both plain-text and JSON signed-out answers to `"Antigravity is not signed in"`.
fn agy_usage_reading(provider: &str, out: Option<(i32, String, String)>, now: u64) -> Value {
    let signed_out = || json!({"provider":provider,"state":"unreported","at":0,"attempted_at":now,"source":"none","reason":"Antigravity is not signed in","windows":[]});
    match out {
        Some((c, o, e)) => match json_out(&o) {
            Some(v) => match agy_usage(&v) {
                Ok(w) => reading(provider, "agy-usage", Ok((w, String::new())), now),
                Err(why) if crate::agents::providers::agy_cli::says_signed_out(&why, &e) => signed_out(),
                Err(why) => reading(provider, "agy-usage", Err(why), now),
            },
            None if c == 0 => reading(provider, "agy-usage", Err("agy usage printed no JSON".into()), now),
            None if crate::agents::providers::agy_cli::says_signed_out(&o, &e) => signed_out(),
            None => reading(provider, "agy-usage", Err(format!("agy usage failed: {}", { let l = last_line(&format!("{o}\n{e}")); if l.is_empty() { format!("exit {c}") } else { l } })), now),
        },
        None => reading(provider, "agy-usage", Err("agy usage did not answer in time".into()), now),
    }
}
/// One provider's reading now (None: its CLI is not on this machine). `home`: the Backplane home (Antigravity's pinned agent lives there).
pub async fn read(cli: &Cli, home: &str, provider: &str, now: u64) -> Option<Value> {
    let prog = cli.resolve(cli_of(provider)).ok()?;
    let user_home = std::path::PathBuf::from(crate::plat::dirs::home_or_empty());
    let agy_has_models = provider == "antigravity"
        && super::models::probed_here()
        && super::models::info_value()["antigravity"].as_array().is_some_and(|a| !a.is_empty());
    Some(match provider {
        "antigravity" if crate::agents::providers::agy::pinned(home) => json!({"provider":provider,"state":"unreported","at":0,"attempted_at":now,"source":"none","reason":"usage not reported by Backplane's pinned Antigravity agent","windows":[]}),
        // agy signed out: skip polling on machines where agy is installed and never signed in (never risk triggering interactive OAuth).
        "antigravity" if !agy_signed_in_or_models(cli.test_mode(), agy_has_models, crate::plat::dirs::OS, &user_home, &crate::plat::dirs::process_env) => json!({"provider":provider,"state":"unreported","at":0,"attempted_at":now,"source":"none","reason":"Antigravity is not signed in","windows":[]}),
        // `agy usage --json` and nothing else of agy's: no model turn, no local service, no file of its own. It answers in JSON when it fails too (`status`), so
        // its output is read before its exit code.
        "antigravity" => {
            let env = agy_usage_env_here(&user_home);
            let unset = crate::agents::providers::agy_cli::storage_unset_here(&user_home);
            agy_usage_reading(provider, run_env_unset(&prog, &["usage", "--json"], Duration::from_secs(30), &env, &unset).await, now)
        }
        "grok" => reading(provider, "grok-acp-billing", rpc(&prog, &["agent", "stdio"], &[json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"_x.ai/billing","params":{}})], Duration::from_secs(30)).await.map(|r| grok_billing(&r)).map_err(|e| format!("Grok did not report its usage: {e}")), now),
        "muse" => reading(provider, "muse-usage", match run(&prog, &["usage", "--json"], Duration::from_secs(30)).await {
            Some((0, o, _)) => serde_json::from_str::<Value>(o.trim()).map_err(|_| "muse usage printed no JSON".to_string()).and_then(|v| muse_usage(&v)),
            Some((c, _, e)) => Err(format!("muse usage failed: {}", { let l = last_line(&e); if l.is_empty() { format!("exit {c}") } else { l } })),
            None => Err("muse usage did not answer in time".into()),
        }, now),
        "omp" => reading(provider, "omp-usage", match run(&prog, &["usage", "--json"], Duration::from_secs(60)).await {
            Some((0, o, _)) => serde_json::from_str::<Value>(o.trim()).map(|v| (omp_usage(&v), String::new())).map_err(|_| "omp usage printed no JSON".to_string()),
            Some((c, _, e)) => Err(format!("omp usage failed: {}", { let l = last_line(&e); if l.is_empty() { format!("exit {c}") } else { l } })),
            None => Err("omp usage did not answer in time".into()),
        }, now),
        _ => unreported(provider, now),
    })
}
/// Every provider's reading, written as `allowance.<provider>` where it is worth it (`worth`).
pub async fn refresh(hub: &Arc<Hub>, cli: &Cli) -> usize {
    let home = hub.cfg.home.to_string_lossy().into_owned(); let mut n = 0;
    for p in OTHERS {
        let now = crate::hub::now_ms() / 1000;
        let Some(v) = read(cli, &home, p, now).await else { continue };
        let old = hub.setting(&key(p)).await.unwrap_or_default();
        if worth(&old, &v, now) { let _ = hub.commit(&json!({"$":"SettingSet","key":key(p),"value":v.to_string(),"at":now})).await; n += 1 }
    }
    n
}
/// At start, after a moment, and every [`EVERY`]. A copy of a real log with no stand-ins reads nothing (it would ask the person's own CLIs).
pub fn start(hub: Arc<Hub>) {
    if crate::copy::on() && std::env::var("BACKPLANE_AGENTS").map_or(true, |d| d.is_empty()) { return }
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop { let n = refresh(&hub, &Cli::from_env()).await; if n > 0 { eprintln!("provider usage: {n} reading(s) kept") } tokio::time::sleep(EVERY).await; }
    });
}

// ---- what the hub saw itself, and the Accounts page's entries ----

/// The observed facts of a provider for one view: today's turns and tokens (UTC day, `tok.dv`), and the last rate limit a turn met with its end.
/// `get` reads a setting.
pub fn observed(get: &dyn Fn(&str) -> String, provider: &str, now: u64) -> Value {
    let ep = format!("{}{}", get("tok.epoch"), get("tok.recount"));
    let x = if ep.is_empty() { "tok.".to_string() } else { format!("tok.{ep}.") };
    let day = crate::state::fam::day_of(now);
    let raw = get(&format!("{x}dv.{day}|{provider}"));
    let part = |i: usize| raw.split('/').nth(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let mut o = json!({"turns":part(0),"tokens":part(1) + part(2) + part(3) + part(4)});
    // the last limit: what the driver saw (`seen`), else the failover hold on the provider (or a model of it)
    let rec = |k: &str| serde_json::from_str::<Value>(&get(k)).unwrap_or(Value::Null);
    let seen = rec(&seen_key(provider));
    let hold = rec(&super::fallback::Limit::key(provider));
    let l = if seen["at"].as_u64().unwrap_or(0) >= hold["at"].as_u64().unwrap_or(0) { seen } else { hold };
    if !s(&l, "scope").is_empty() || !s(&l, "reason").is_empty() {
        let end = super::fallback::hold_end(&l);
        o["limit"] = json!({"reason":s(&l, "reason").chars().take(200).collect::<String>(),"at":l["at"],"until":end,"active":end == 0 || end > now});
    }
    o
}
fn tokens(n: u64) -> String { if n >= 1_000_000 { format!("{:.1}M", n as f64 / 1e6) } else if n >= 1000 { format!("{}k", n / 1000) } else { n.to_string() } }
/// The Accounts page's entries for these providers (accounts_people.rs `people` adds them after the accounts): one a provider whose CLI is here or that has a reading,
/// titled by the provider, its one login `kind: provider` (no account page, no default to choose). `others`: `[{provider, allowance, observed}]` (AccountsRpc).
pub fn people(others: &Value, zone: &str, now: u64) -> Vec<Value> {
    others.as_array().into_iter().flatten().filter_map(|o| {
        let (p, al, ob) = (s(o, "provider"), &o["allowance"], &o["observed"]);
        if p.is_empty() { return None }
        let lim = &ob["limit"];
        let out = lim["active"] == true;
        let hold = if !out { String::new() } else { let u = lim["until"].as_u64().unwrap_or(0); if u > now { format!("rate-limited until {}", crate::agents::rules::when(zone, u, now)) } else { "rate-limited".into() } };
        let bars = super::accounts_phone::bars(al, out, zone, now);
        let (state, line, tone) = match s(al, "state") {
            "ok" | "stale" => ("connected", "connected", "ok"),
            "unavailable" => ("unchecked", "Usage unavailable", "dim"),
            "unreported" => ("unchecked", "Usage not reported", "dim"),
            _ => ("unchecked", "Usage unavailable", "dim"),
        };
        let mut note: Vec<String> = vec![];
        if bars.is_empty() { let r = s(al, "reason"); note.push(if r.is_empty() { format!("usage not reported by {}", name(p)) } else { r.to_string() }) }
        let (turns, toks) = (ob["turns"].as_u64().unwrap_or(0), ob["tokens"].as_u64().unwrap_or(0));
        if turns > 0 { note.push(format!("Seen here today: {turns} turn{}{}", if turns == 1 { "" } else { "s" }, if toks > 0 { format!(", {} tokens", tokens(toks)) } else { String::new() })) }
        if !out && lim.is_object() { let at = lim["at"].as_u64().unwrap_or(0); if at > 0 { note.push(format!("Last rate limit {}", crate::agents::rules::when(zone, at, now))) } }
        let note = note.into_iter().map(|n| { let mut c = n.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }).collect::<Vec<_>>().join(". ");
        let login = json!({"provider":p,"title":name(p),"kind":"provider","profile":"","epoch":0,"plan":s(al, "plan"),"state":state,"line":line,"tone":tone,"hold":hold,"out":out,
            "default":false,"bars":bars,"note":note,"also":[],"label":""});
        Some(json!({"key":format!("provider:{p}"),"title":name(p),"logins":[login]}))
    }).collect()
}
/// `[{provider, allowance, observed}]` for every provider of [`OTHERS`] whose CLI was found by the last detection or that has a reading. `installed`: the provider ids found.
pub fn others(get: &dyn Fn(&str) -> String, installed: &[String], now: u64) -> Value {
    json!(OTHERS.iter().filter_map(|p| {
        let al: Value = serde_json::from_str(&get(&key(p))).unwrap_or(Value::Null);
        if al.is_null() && !installed.iter().any(|i| i == p) { return None }
        Some(json!({"provider":p,"allowance":al,"observed":observed(get, p, now)}))
    }).collect::<Vec<_>>())
}
/// What is left of a reading for `model` ("" every window): the least of its windows that bind the model and have not reset, in percent; None with no window.
/// A reading's age does not matter: a window only fills further until its reset.
pub fn remaining(al: &Value, model: &str, now: u64) -> Option<f64> {
    if !matches!(s(al, "state"), "ok" | "stale") { return None }
    let m = model.to_lowercase();
    al["windows"].as_array().into_iter().flatten().filter(|w| m.is_empty() || super::fallback::binds(w, &m).unwrap_or(true))
        .filter(|w| w["resets_at"].as_u64().map_or(true, |r| r > now)).filter_map(|w| w["used_percent"].as_f64()).map(|u| 100.0 - u.clamp(0.0, 100.0)).reduce(f64::min)
}
/// `account_list`'s row of a provider without accounts (`o`: one of [`others`]): its own login, the windows of its reading, what is left for `model`, and when it does not report
/// usage, that and what the hub saw (`seenToday`, `lastLimit`). `current`: the thread asked about runs on it.
pub fn account_row(o: &Value, model: &str, current: bool, now: u64) -> Value {
    let (p, al, ob) = (s(o, "provider"), &o["allowance"], &o["observed"]);
    let windows: Vec<Value> = al["windows"].as_array().into_iter().flatten().map(|w| json!({"scope":w["scope"],"label":w["label"],"usedPercent":w["used_percent"],"resetsAt":w["resets_at"],"models":w["models"]})).collect();
    let lim = &ob["limit"]; let held = lim["active"] == true;
    let reported = s(al, "state") == "ok" && !windows.is_empty();
    let mut row = json!({"id":"","label":"Default account","provider":p,"email":null,"plan":if s(al, "plan").is_empty() { Value::Null } else { json!(s(al, "plan")) },"state":"connected",
        "remainingPercent":remaining(al, model, now),"held":held,"heldUntil":if held { lim["until"].as_u64().unwrap_or(0) } else { 0 },"windows":windows,"current":current,"default":true,"sameAsDefault":false,
        "usageReported":reported,"seenToday":{"turns":ob["turns"],"tokens":ob["tokens"]}});
    if !reported { row["note"] = json!(if s(al, "reason").is_empty() { format!("usage not reported by {}", name(p)) } else { s(al, "reason").to_string() }) }
    if lim.is_object() { row["lastLimit"] = json!({"reason":lim["reason"],"at":lim["at"],"until":lim["until"]}) }
    row
}
/// The providers of [`OTHERS`] whose CLI the last detection found (`models::info`'s `about.<p>.cli`).
pub fn installed() -> Vec<String> {
    let m = super::models::info_value();
    OTHERS.iter().filter(|p| m["about"][**p]["cli"].as_str().map_or(false, |c| !c.is_empty())).map(|p| p.to_string()).collect()
}
/// The setting keys `others` and `observed` read from the hub log.
pub fn other_setting_keys() -> Vec<String> {
    let mut keys: Vec<String> = Vec::with_capacity(OTHERS.len() * 3);
    for p in OTHERS {
        keys.push(key(p));
        keys.push(seen_key(p));
        keys.push(super::fallback::Limit::key(p));
    }
    keys
}
/// Extract the `tok.*` daily totals for [`OTHERS`] from a live `State` snapshot.
pub fn other_tokens_from_state(st: &crate::state::State, now: u64) -> Vec<(String, String)> {
    let day = crate::state::fam::day_of(now);
    let g = |k: &str| st.settings.get(k).cloned().unwrap_or_default();
    let ep = format!("{}{}", g("tok.epoch"), g("tok.recount"));
    let x = if ep.is_empty() { "tok.".to_string() } else { format!("tok.{ep}.") };
    let mut v: Vec<(String, String)> = Vec::with_capacity(2 + OTHERS.len());
    v.push(("tok.epoch".into(), g("tok.epoch")));
    v.push(("tok.recount".into(), g("tok.recount")));
    for p in OTHERS {
        let k = format!("{x}dv.{day}|{p}");
        v.push((k.clone(), g(&k)));
    }
    v
}
/// Build `others` from pre-fetched hub settings and `tok.*` totals (avoids redundant `settings_batch` and `state.read` calls).
pub fn others_from(base_settings: &std::collections::BTreeMap<String, String>, tok: &[(String, String)], now: u64) -> Value {
    let get = |k: &str| -> String {
        if let Some((_, v)) = tok.iter().find(|(tk, _)| tk == k) {
            return v.clone();
        }
        base_settings.get(k).cloned().unwrap_or_default()
    };
    others(&get, &installed(), now)
}
/// The settings `others` and `observed` read, from the hub (single batched read).
pub async fn others_of(hub: &Arc<Hub>, now: u64) -> Value {
    let keys = other_setting_keys();
    let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let settings = hub.settings_batch(&[], &key_refs).await;
    // the token totals are the views' fold's (state/fam.rs `turn_usage`), not the log's settings: its epoch names their keys
    let tok = crate::statehost::with_state_of(hub, |st| other_tokens_from_state(st, now)).unwrap_or_default();
    others_from(&settings, &tok, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    // `agy usage --json` in agy 1.5.22's shape, the Claude and GPT models' 5-hour window spent
    const AGY: &str = r#"{"conversation_id":"","status":"SUCCESS","command":{"name":"usage","data":{"groups":[
        {"name":"Gemini Models","buckets":[
            {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.94,"reset_time":"2026-11-25T21:50:30Z"},
            {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.9,"reset_time":"2026-11-20T00:58:05Z"}]},
        {"name":"Claude and GPT models","buckets":[
            {"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"2026-11-26T21:20:45Z"},
            {"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0,"reset_time":"2026-11-20T02:20:45Z"}]}]}}}"#;
    // what agy 1.5.22 printed for `agy usage --json` (Dec 2), whole: the text form in `response`, the descriptions, and the Claude and GPT windows not used yet
    const AGY_LIVE: &str = r#"{"conversation_id":"","status":"SUCCESS","response":"Gemini Models\tWeekly Limit Remaining\t83%\t2026-12-08T07:13:05Z\nGemini Models\tFive Hour Limit Remaining\t98%\t2026-12-02T23:13:05Z\nClaude and GPT models\tWeekly Limit Remaining\t100%\t1970-01-01T00:00:00Z\nClaude and GPT models\tFive Hour Limit Remaining\t100%\t1970-01-01T00:00:00Z\n","duration_seconds":0,"num_turns":0,"usage":{"input_tokens":0,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":0},"command":{"name":"usage","data":{"description":"Within each group, models share a weekly limit and a 5-hour limit.","groups":[{"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon, Gemini 4 Carbon","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","description":"You have used some of your weekly limit, it will fully refresh in 5 days, 12 hours.","window":"weekly","remaining_fraction":0.8308103084564209,"reset_time":"2026-12-08T07:13:05Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","description":"You have used some of your 5-hour limit, it will fully refresh in 4 hours, 53 minutes.","window":"5h","remaining_fraction":0.9789300560951233,"reset_time":"2026-12-02T23:13:05Z"}]},{"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;
    fn agy(text: &str) -> Vec<Value> { agy_usage(&json_out(text).expect("JSON")).expect("SUCCESS") }
    #[test] fn a_signed_out_agy_is_not_asked_for_its_quota() {
        use crate::plat::dirs::Os;
        let home = crate::plat::tmp::dir("pu-agy-signin");
        assert!(!agy_signed_in(false, &home), "no token file or scope marker: never signed in");
        let f = crate::agents::providers::agy_cli::token_file(&home); std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(&f, "{}").unwrap();
        assert!(agy_signed_in(false, &home), "a legacy/SSH token file: signed in");
        assert!(agy_signed_in(true, Path::new("/nowhere")), "a stand-in agy is always asked");

        // agy 1.5.22+: keyring credentials write credential-user-scope under the OS config dir (no antigravity-oauth-token)
        let h_linux = crate::plat::tmp::dir("pu-agy-linux");
        assert!(!agy_signed_in_in(false, Os::Linux, &h_linux, &|_| None));
        let scope = h_linux.join(".config/antigravity/credential-user-scope");
        std::fs::create_dir_all(scope.parent().unwrap()).unwrap(); std::fs::write(&scope, "scope").unwrap();
        assert!(agy_signed_in_in(false, Os::Linux, &h_linux, &|_| None));

        // XDG_CONFIG_HOME override on Linux (temp dir path is only POSIX-absolute on Unix; also check pure path construction on all OSes)
        let xdg_paths = crate::agents::providers::agy_cli::credential_scope_files_in(Os::Linux, Path::new("/home/u"), &|k| (k == "XDG_CONFIG_HOME").then(|| "/xdg".into()));
        assert!(xdg_paths.iter().any(|p| p == Path::new("/xdg/antigravity/credential-user-scope")));
        assert!(xdg_paths.iter().any(|p| p == Path::new("/xdg/Antigravity/credential-user-scope")));
        #[cfg(unix)]
        {
            let h_xdg = crate::plat::tmp::dir("pu-agy-xdg");
            let xdg = crate::plat::tmp::dir("pu-agy-xdg-cfg");
            let xdg_s = xdg.to_string_lossy().into_owned();
            let env_xdg = |k: &str| (k == "XDG_CONFIG_HOME").then(|| xdg_s.clone());
            assert!(!agy_signed_in_in(false, Os::Linux, &h_xdg, &env_xdg));
            let xscope = xdg.join("antigravity/credential-user-scope");
            std::fs::create_dir_all(xscope.parent().unwrap()).unwrap(); std::fs::write(&xscope, "scope").unwrap();
            assert!(agy_signed_in_in(false, Os::Linux, &h_xdg, &env_xdg));
        }

        // macOS Library/Application Support
        let h_mac = crate::plat::tmp::dir("pu-agy-mac");
        assert!(!agy_signed_in_in(false, Os::Mac, &h_mac, &|_| None));
        let mscope = h_mac.join("Library/Application Support/antigravity/credential-user-scope");
        std::fs::create_dir_all(mscope.parent().unwrap()).unwrap(); std::fs::write(&mscope, "scope").unwrap();
        assert!(agy_signed_in_in(false, Os::Mac, &h_mac, &|_| None));

        // Windows AppData\Roaming (and APPDATA env path)
        let h_win = crate::plat::tmp::dir("pu-agy-win");
        assert!(!agy_signed_in_in(false, Os::Windows, &h_win, &|_| None));
        let wscope = h_win.join("AppData").join("Roaming").join("antigravity").join("credential-user-scope");
        std::fs::create_dir_all(wscope.parent().unwrap()).unwrap(); std::fs::write(&wscope, "scope").unwrap();
        assert!(agy_signed_in_in(false, Os::Windows, &h_win, &|_| None));
        let win_paths = crate::agents::providers::agy_cli::credential_scope_files_in(Os::Windows, Path::new(r"C:\Users\user"), &|k| (k == "APPDATA").then(|| r"C:\Users\user\AppData\Roaming".into()));
        assert!(win_paths.iter().any(|p| p.to_string_lossy().contains(r"AppData\Roaming\antigravity\credential-user-scope")));
        assert!(win_paths.iter().any(|p| p.to_string_lossy().contains(r"AppData\Roaming\Antigravity\credential-user-scope")));

        // Capitalized Antigravity config folder on case-sensitive Linux/macOS + models-discovered keyring fallback (1.5.10–1.5.21)
        let h_cap = crate::plat::tmp::dir("pu-agy-cap");
        assert!(!agy_signed_in_in(false, Os::Linux, &h_cap, &|_| None));
        assert!(agy_signed_in_or_models(false, true, Os::Linux, &h_cap, &|_| None), "discovered agy models confirm sign-in even without scope marker");
        let cap_scope = h_cap.join(".config/Antigravity/credential-user-scope");
        std::fs::create_dir_all(cap_scope.parent().unwrap()).unwrap(); std::fs::write(&cap_scope, "scope").unwrap();
        assert!(agy_signed_in_in(false, Os::Linux, &h_cap, &|_| None));

        // Signed-out answers from `agy usage --json` (both plain stderr and JSON error) map cleanly to unreported / not signed in
        let plain = agy_usage_reading("antigravity", Some((1, String::new(), "Error: Please sign in to view account usage.\n".into())), 5);
        assert_eq!((plain["state"].as_str(), plain["reason"].as_str()), (Some("unreported"), Some("Antigravity is not signed in")));
        let json_err = agy_usage_reading("antigravity", Some((1, r#"{"status":"ERROR","error":{"message":"not signed in"}}"#.into(), String::new())), 5);
        assert_eq!((json_err["state"].as_str(), json_err["reason"].as_str()), (Some("unreported"), Some("Antigravity is not signed in")));
    }
    #[test] fn antigravity_usage_buckets_are_windows_per_model_family() {
        let w = agy(AGY);
        assert_eq!(w.len(), 4);
        assert_eq!((w[0]["scope"].as_str(), w[0]["label"].as_str(), w[0]["used_percent"].as_f64(), w[0]["resets_at"].as_u64()), (Some("seven_day_gemini"), Some("Gemini weekly"), Some(6.0), Some(1795643430)));
        assert_eq!((w[1]["scope"].as_str(), w[1]["window_minutes"].as_u64()), (Some("five_hour_gemini"), Some(300)));
        assert_eq!(w[3]["models"], json!(["claude", "gpt"])); assert_eq!(w[3]["label"], "Claude and GPT 5-hour"); assert_eq!(w[3]["used_percent"], 100.0);
    }
    #[test] fn antigravitys_own_answer_reads_as_used_percent_and_a_window_not_used_yet_has_no_reset() {
        let w = agy(AGY_LIVE);
        assert_eq!(w.iter().map(|x| x["label"].as_str().unwrap()).collect::<Vec<_>>(), ["Gemini weekly", "Gemini 5-hour", "Claude and GPT weekly", "Claude and GPT 5-hour"]);
        assert_eq!(w.iter().map(|x| x["scope"].as_str().unwrap()).collect::<Vec<_>>(), ["seven_day_gemini", "five_hour_gemini", "seven_day_claude_gpt", "five_hour_claude_gpt"]);
        assert_eq!(w.iter().map(|x| x["used_percent"].as_f64().unwrap()).collect::<Vec<_>>(), [16.9, 2.1, 0.0, 0.0], "used is what is not remaining");
        assert_eq!((w[0]["resets_at"].as_u64(), w[1]["resets_at"].as_u64()), (Some(1796713985), Some(1796253185)));
        assert!(w[2].get("resets_at").is_none() && w[3].get("resets_at").is_none(), "the epoch's zero is no reset: {}", w[2]);
        assert!(!w.iter().any(|x| x.to_string().contains("1970") || x.to_string().contains("description")), "nothing but the window is kept");
        // every surface: the Accounts page's bars and the chip's windows say no reset for them, and their room counts for a Claude model
        let now = 1_796_240_000; let al = reading("antigravity", "agy-usage", Ok((w, String::new())), now);
        let bars = crate::settings::accounts_phone::bars(&al, false, "", now);
        assert_eq!((bars[2]["text"].as_str(), bars[2]["resets_at"].as_u64(), bars[2]["tone"].as_str()), (Some("0% used"), None, Some("ok")), "{}", bars[2]);
        assert!(bars[0]["text"].as_str().unwrap().starts_with("17% used · resets "), "{}", bars[0]);
        assert!(!bars.iter().any(|b| b.to_string().contains("1970") || b.to_string().contains("ago")));
        assert_eq!(remaining(&al, "claude-opus-5-5", now), Some(100.0), "a window with no reset still binds");
        assert_eq!(remaining(&al, "gemini-4-neon", now), Some(83.1));
    }
    #[test] fn antigravity_usage_that_is_not_a_success_or_has_no_windows_says_so() {
        assert_eq!(agy_usage(&json!({"status":"ERROR","error":{"message":"not signed in"}})).unwrap_err(), "agy usage: ERROR (not signed in)");
        assert_eq!(agy_usage(&json!({"status":"FAILED","response":"first line\nquota service unavailable\n"})).unwrap_err(), "agy usage: FAILED (quota service unavailable)");
        assert_eq!(agy_usage(&json!({"status":"FAILED"})).unwrap_err(), "agy usage: FAILED");
        assert_eq!(agy_usage(&json!({})).unwrap_err(), "agy usage reported no status");
        // a failed answer never has windows, whatever else it carries
        assert!(agy_usage(&json!({"status":"ERROR","command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.5}]}]}}})).is_err());
        let bad = reading("antigravity", "agy-usage", agy_usage(&json!({"status":"ERROR"})).map(|w| (w, String::new())), 5);
        assert_eq!((bad["state"].as_str(), bad["windows"].as_array().map(Vec::len)), (Some("unavailable"), Some(0)));
        // no groups, empty groups, empty buckets: a good answer with no windows
        for v in [json!({"status":"SUCCESS"}), json!({"status":"SUCCESS","command":{"name":"usage","data":{}}}), json!({"status":"SUCCESS","command":{"data":{"groups":[]}}}),
            json!({"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini Models","buckets":[]},{"name":"Claude and GPT models"}]}}}), json!({"status":"SUCCESS","command":{"data":{"groups":"none"}}})] {
            assert_eq!(agy_usage(&v), Ok(vec![]), "{v}");
        }
        assert_eq!(reading("antigravity", "agy-usage", Ok((vec![], String::new())), 5)["reason"], "Antigravity reported no limit windows");
        // a bucket without a fraction or a window it can name, and a group without a name, are left out; a fraction out of range is held to it
        let w = agy_usage(&json!({"status":"SUCCESS","command":{"data":{"groups":[
            {"name":"Gemini Models","buckets":[{"window":"5h"},{"window":"5h","remaining_fraction":"0.5"},{"window":"lifetime","name":"Credits","remaining_fraction":0.5},
                {"window":"5h","remaining_fraction":1.7},{"window":"daily","remaining_fraction":-0.2,"reset_time":"soon"},{"name":"Weekly Limit Remaining","remaining_fraction":0.25}]},
            {"buckets":[{"window":"5h","remaining_fraction":0.5}]}]}}})).unwrap();
        assert_eq!(w.iter().map(|x| (x["scope"].as_str().unwrap(), x["used_percent"].as_f64().unwrap(), x["resets_at"].as_u64())).collect::<Vec<_>>(),
            [("five_hour_gemini", 0.0, None), ("day_gemini", 100.0, None), ("seven_day_gemini", 75.0, None)]);
        assert_eq!((agy_minutes("5h", ""), agy_minutes("weekly", ""), agy_minutes("3d", ""), agy_minutes("90m", ""), agy_minutes("h", ""), agy_minutes("0h", ""), agy_minutes("", "Five Hour Limit Remaining")),
            (Some(300), Some(10080), Some(4320), Some(90), None, None, Some(300)));
    }
    #[test] fn a_clis_json_is_found_after_a_notice_and_not_in_other_text() {
        assert_eq!(json_out("A new version of agy is available.\n{\"status\":\"SUCCESS\"}\n").unwrap()["status"], "SUCCESS");
        assert_eq!(json_out(AGY_LIVE).unwrap()["command"]["name"], "usage");
        assert!(json_out("").is_none() && json_out("Gemini Models\tWeekly Limit Remaining\t94%\n").is_none() && json_out("[1]").is_none());
    }
    #[test]
    fn chip_reset_follows_the_limiting_provider_window() {
        use crate::{present::keys::combo, settings::accounts_io::Accounts};
        let utc = crate::present::tz::Rule::utc();
        let check = |provider: &str, model: &str, windows: &[Value], left: u64, at: u64| {
            let snap = json!({"provider":provider,"windows":windows});
            let c = combo(&snap, provider, model, "", "", ("default", "", false), &utc, 1_790_000_000);
            assert_eq!((c["left"].as_u64(), c["resets_at"].as_u64()), (Some(left), Some(at)), "{provider} {model}: {c}");
        };
        let claude = Accounts::claude_windows(&json!({"rate_limits_available":true,"rate_limits":{
            "five_hour":{"utilization":60,"resets_at":1800000000},
            "seven_day":{"utilization":55,"resets_at":1800086400},
            "seven_day_opus":{"utilization":85,"resets_at":1800043200}}}));
        check("claude", "sonnet", &claude, 40, 1800000000);
        check("claude", "opus", &claude, 15, 1800043200);
        let codex = Accounts::codex_windows(&json!({"rateLimits":{
            "primary":{"usedPercent":62.1,"resetsAt":1800000000,"windowDurationMins":300},
            "secondary":{"usedPercent":62.9,"resetsAt":1800086400,"windowDurationMins":10080}}}));
        check("codex", "gpt-6", &codex, 37, 1800086400);
        let agy = agy_usage(&json!({"status":"SUCCESS","command":{"data":{"groups":[
            {"name":"Gemini Models","buckets":[
                {"window":"weekly","remaining_fraction":0.38,"reset_time":"2026-11-25T21:50:30Z"},
                {"window":"5h","remaining_fraction":0.90,"reset_time":"2026-11-20T00:58:05Z"}]},
            {"name":"Claude and GPT models","buckets":[
                {"window":"5h","remaining_fraction":0.01,"reset_time":"2026-11-20T00:58:05Z"}]}]}}})).unwrap();
        check("antigravity", "gemini-4-neon", &agy, 38, 1795643430);
        check("antigravity", "claude-opus", &agy, 1, 1795136285);
        let (grok, _) = grok_billing(&json!({"config":{"creditUsagePercent":19,"currentPeriod":{"end":1800000000}}}));
        check("grok", "grok-4", &grok, 81, 1800000000);
        let (muse, _) = muse_usage(&json!({"allowance":{"window":{"usedPercent":60,"resetsAtMs":1800000000000u64},
            "weekly":{"usedPercent":25,"resetsAtMs":1800086400000u64}}})).unwrap();
        check("muse", "", &muse, 40, 1800000000);
        let omp = omp_usage(&json!({"reports":[{"limits":[
            {"scope":{"provider":"anthropic"},"window":{"resetsAt":1800000000000u64},"amount":{"usedFraction":0.25}},
            {"scope":{"provider":"other"},"window":{"resetsAt":1800086400000u64},"amount":{"usedFraction":0.99}}]}]}));
        check("omp", "anthropic/opus", &omp, 75, 1800000000);
    }

    #[test] fn grok_billing_is_the_periods_credit_use() {
        let r = json!({"config":{"creditUsagePercent":19.0,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2026-11-18T08:10:26.011+00:00","end":"2026-11-25T08:10:26.011+00:00"},"prepaidBalance":{"val":0}},"subscription_tier":"SuperGrok"});
        let (w, tier) = grok_billing(&r);
        assert_eq!(tier, "SuperGrok");
        assert_eq!((w[0]["scope"].as_str(), w[0]["label"].as_str(), w[0]["used_percent"].as_f64(), w[0]["resets_at"].as_u64()), (Some("seven_day"), Some("Weekly"), Some(19.0), Some(1795594226)));
        assert!(grok_billing(&json!({"config":{}})).0.is_empty(), "no percent, no window");
    }
    #[test] fn muse_usage_has_its_window_and_week_or_says_why_not() {
        let v = json!({"allowance":{"observedAtMs":1,"tier":"pro","weekly":{"resetsAtMs":1795643430000u64,"usedPercent":130},"window":{"resetsAtMs":1795600000000u64,"usedPercent":42,"windowDurationMins":300}},"schemaVersion":1});
        let (w, tier) = muse_usage(&v).unwrap();
        assert_eq!(tier, "pro"); assert_eq!((w[0]["scope"].as_str(), w[0]["used_percent"].as_f64(), w[0]["resets_at"].as_u64()), (Some("five_hour"), Some(42.0), Some(1795600000)));
        assert_eq!((w[1]["label"].as_str(), w[1]["used_percent"].as_f64()), (Some("Weekly"), Some(100.0)), "over the budget reads full");
        let none = json!({"allowance":null,"hint":"the server sent no usage data","reason":"server_sent_no_usage","schemaVersion":1});
        assert!(muse_usage(&none).unwrap_err().contains("first use"));
    }
    #[test] fn omp_reports_every_accounts_limits_without_who() {
        let v = json!({"generatedAt":1,"reports":[{"provider":"anthropic","metadata":{"email":"person@example.com"},"limits":[
            {"id":"5h","label":"5 hour","scope":{"provider":"anthropic","accountId":"acc-1"},"window":{"id":"5h","label":"5-hour","durationMs":18_000_000u64,"resetsAt":1795600000000u64},"amount":{"usedFraction":0.25,"unit":"percent"}},
            {"id":"7d-opus","label":"Opus weekly","scope":{"provider":"anthropic","modelId":"Claude-Opus"},"window":{"id":"7d","label":"weekly","durationMs":604_800_000u64},"amount":{"used":50,"limit":200,"unit":"requests"}},
            {"id":"x","label":"nothing","scope":{"provider":"anthropic"},"amount":{"unit":"unknown"}}]}]});
        let w = omp_usage(&v);
        assert_eq!(w.len(), 2, "a limit with no amount is left out");
        assert_eq!((w[0]["label"].as_str(), w[0]["provider"].as_str(), w[0]["used_percent"].as_f64(), w[0]["resets_at"].as_u64(), w[0]["window_minutes"].as_u64()), (Some("anthropic 5-hour"), Some("anthropic"), Some(25.0), Some(1795600000), Some(300)));
        assert_eq!((w[1]["used_percent"].as_f64(), &w[1]["models"]), (Some(25.0), &json!(["claude-opus"])));
        assert!(!w.iter().any(|x| x.to_string().contains("person@example.com") || x.to_string().contains("acc-1")), "no email or account id is kept");
    }
    #[test] fn a_reading_is_kept_when_it_changed_or_is_old_and_a_failed_look_keeps_the_last_good_one() {
        let ok = reading("grok", "grok-acp-billing", Ok((vec![json!({"scope":"seven_day","used_percent":19.0})], "SuperGrok".into())), 1000);
        assert_eq!((ok["state"].as_str(), ok["plan"].as_str()), (Some("ok"), Some("SuperGrok")));
        assert!(worth("", &ok, 1000));
        let same = reading("grok", "grok-acp-billing", Ok((vec![json!({"scope":"seven_day","used_percent":19.0})], "SuperGrok".into())), 1300);
        assert!(!worth(&ok.to_string(), &same, 1300), "the same reading five minutes on is not written again");
        assert!(worth(&ok.to_string(), &same, 1000 + KEEP_S), "but is after half an hour");
        let more = reading("grok", "grok-acp-billing", Ok((vec![json!({"scope":"seven_day","used_percent":20.0})], "SuperGrok".into())), 1300);
        assert!(worth(&ok.to_string(), &more, 1300));
        let bad = reading("grok", "grok-acp-billing", Err("it did not answer in time".into()), 1300);
        assert_eq!(bad["state"], "unavailable"); assert!(!worth(&ok.to_string(), &bad, 1300), "a failed look does not hide the windows");
        assert_eq!(reading("muse", "muse-usage", Ok((vec![], String::new())), 5)["reason"], "Muse reported no limit windows");
        assert_eq!(unreported("pi", 5)["reason"], "usage not reported by Pi");
    }
    #[test] fn observed_counts_todays_turns_and_tokens_and_the_last_limit() {
        let now = 1_795_100_000; let day = crate::state::fam::day_of(now);
        let set = std::collections::HashMap::from([
            (format!("tok.dv.{day}|pi"), "3/1000/200/0/500/0/0/0/3".to_string()),
            (seen_key("pi"), json!({"scope":"pi","reason":"429 Too Many Requests","reset":now + 600,"at":now - 60}).to_string()),
        ]);
        let get = |k: &str| set.get(k).cloned().unwrap_or_default();
        let o = observed(&get, "pi", now);
        assert_eq!((o["turns"].as_u64(), o["tokens"].as_u64()), (Some(3), Some(1700)));
        assert_eq!((o["limit"]["until"].as_u64(), o["limit"]["active"].as_bool()), (Some(now + 600), Some(true)));
        assert!(observed(&|_| String::new(), "pi", now)["limit"].is_null(), "no limit seen, none said");
    }
    #[test] fn account_list_has_each_providers_remaining_and_says_when_none_is_reported() {
        let now = 1_795_100_000;
        let o = json!({"provider":"antigravity","allowance":reading("antigravity", "agy-usage", Ok((agy(AGY), String::new())), now - 3000),"observed":{"turns":2,"tokens":10}});
        let r = account_row(&o, "gemini-4-neon", true, now);
        assert_eq!((r["remainingPercent"].as_f64(), r["usageReported"].as_bool(), r["current"].as_bool(), r["windows"].as_array().unwrap().len()), (Some(90.0), Some(true), Some(true), 4), "an hour-old reading still counts: {r}");
        assert_eq!(account_row(&o, "claude-opus-5-5-high", false, now)["remainingPercent"], 0.0, "its Claude and GPT window is full");
        assert_eq!(account_row(&o, "", false, now)["remainingPercent"], 0.0, "no model: the fullest window");
        let pi = account_row(&json!({"provider":"pi","allowance":unreported("pi", now),"observed":{"turns":0,"tokens":0,"limit":{"reason":"429","at":now - 5,"until":now + 60,"active":true}}}), "", false, now);
        assert_eq!((pi["usageReported"].as_bool(), pi["note"].as_str(), pi["held"].as_bool(), pi["heldUntil"].as_u64()), (Some(false), Some("usage not reported by Pi"), Some(true), Some(now + 60)));
        assert!(pi["remainingPercent"].is_null());
    }
    #[test] fn the_accounts_page_says_what_each_provider_reports_and_what_was_seen() {
        let now = 1_795_100_000;
        let others = json!([
            {"provider":"antigravity","allowance":reading("antigravity", "agy-usage", Ok((agy(AGY), String::new())), now),"observed":{"turns":0,"tokens":0}},
            {"provider":"pi","allowance":unreported("pi", now),"observed":{"turns":3,"tokens":1700,"limit":{"reason":"429","at":now - 60,"until":now + 600,"active":true}}},
            {"provider":"opencode","allowance":null,"observed":{"turns":0,"tokens":0}}]);
        let p = people(&others, "", now);
        assert_eq!(p.iter().map(|e| e["title"].as_str().unwrap()).collect::<Vec<_>>(), ["Antigravity", "Pi", "OpenCode"]);
        let agy = &p[0]["logins"][0];
        assert_eq!((agy["kind"].as_str(), agy["line"].as_str(), agy["bars"].as_array().unwrap().len()), (Some("provider"), Some("connected"), 4));
        assert_eq!(agy["bars"][3]["tone"], "bad", "a full window reads bad"); assert_eq!(agy["bars"][0]["name"], "Gemini weekly");
        let pi = &p[1]["logins"][0];
        assert_eq!((pi["out"].as_bool(), pi["line"].as_str()), (Some(true), Some("Usage not reported")));
        assert!(pi["hold"].as_str().unwrap().starts_with("rate-limited until "), "{pi}");
        assert_eq!(pi["note"], "Usage not reported by Pi. Seen here today: 3 turns, 1k tokens");
        assert_eq!(p[2]["logins"][0]["note"], "Usage not reported by OpenCode");
    }
    #[test] fn agy_usage_env_passes_ssh_connection_for_headless_file_token() {
        let full = r#"{"token":{"refresh_token":"rt-123"}}"#;
        let meta = r#"{"token":{"expiry":"2026-12-31T00:00:00Z"}}"#;
        let no_env = |_: &str| None;
        let has_ssh = |k: &str| (k == "SSH_CONNECTION").then(|| "1 2 3 4".to_string());
        assert_eq!(
            agy_usage_env(Some(full), no_env),
            vec![("AGY_CLI_DISABLE_AUTO_UPDATE", "1"), ("SSH_CONNECTION", "backplane")],
            "headless remote OAuth file token needs SSH_CONNECTION=backplane so agy usage reads the file store",
        );
        assert_eq!(agy_usage_env(Some(full), has_ssh), vec![("AGY_CLI_DISABLE_AUTO_UPDATE", "1")]);
        assert_eq!(agy_usage_env(Some(meta), no_env), vec![("AGY_CLI_DISABLE_AUTO_UPDATE", "1")]);
        assert_eq!(agy_usage_env(None, no_env), vec![("AGY_CLI_DISABLE_AUTO_UPDATE", "1")]);
    }
}
