//! What a turn would have cost at a model's API rates, for the agents that count tokens but report no cost (Antigravity, Codex, and the
//! ACP agents on the same path: agents/codex.rs `codex_usage`). Claude's own `total_cost_usd`, pi's and omp's costs are what those CLIs say
//! and never come through here. A turn priced here carries `e` (estimated) beside `c` in its TurnUsage `known`; a model no source knows
//! stays unpriced (cost 0, no `c`), so no number is ever made up for it.
//!
//! The rates come from OpenRouter's public model list (`GET https://openrouter.ai/api/v1/models`, asked with no key: settings/claude_usage.rs
//! `curl_models_list`), read at most once a day (`start`: at the hub's start when the copy kept under the home is older than a day, then
//! daily) and kept at `<home>/prices/openrouter.json`, so pricing works offline and no turn ever waits for it. Until that list has been read
//! once, the built-in `TABLE` below is used instead.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// When the built-in rates were last checked against their sources.
pub const CHECKED: &str = "2026-12-07";
/// OpenRouter's API: its public models list is `<this>/v1/models`.
pub const SOURCE: &str = "https://openrouter.ai/api";
/// Where the last list read is kept, under the hub's home.
pub const CACHE: &str = "prices/openrouter.json";
/// At most one read of the list a day.
pub const EVERY_S: u64 = 86_400;

/// USD per 1M tokens of each kind. `input` is uncached input; `cread` input read from the cache; `cwrite` input written to it; `output`
/// counts reasoning, which every agent's `output` already includes (docs/telemetry.md, docs/usage-page.md), so reasoning is never priced twice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rate { pub input: f64, pub cread: f64, pub cwrite: f64, pub output: f64 }

/// No cache-write price listed: priced as input (Google and OpenAI bill none; Codex and Antigravity report none).
const fn plain(input: f64, cread: f64, output: f64) -> Rate { Rate { input, cread, cwrite: input, output } }
/// Anthropic: cache writes at 1.25 times input (the 5-minute cache, as agents/lines.rs `weigh` counts them).
const fn anthropic(input: f64, cread: f64, output: f64) -> Rate { Rate { input, cread, cwrite: input * 1.25, output } }

/// The fallback, used only while OpenRouter's list has never been read, by OpenRouter id.
///
/// NOTE: these rates come from third-party pricing pages (OpenRouter's list, read by hand), not from Google's, OpenAI's or Anthropic's own
/// price lists, and were last checked on `CHECKED`. Providers change prices (Gemini 4 Carbon went from $2/$10 to $4/$20 on 2026-12-01), so
/// check them again every month or so and move `CHECKED` when you do. gpt-6.2-sol bills a whole request at 4 / 0.20 / 15 once its input
/// passes 272,000 tokens; Codex reports a turn's sums, not each request's input, so the base rate is used and a long-context turn reads low.
pub const TABLE: &[(&str, Rate)] = &[
    ("google/gemini-4-neon", plain(3.00, 0.15, 15.00)),
    ("google/gemini-4-carbon", plain(4.00, 0.20, 20.00)), // $2/$10 before 2026-12-01
    ("google/gemini-4-hydrogen", plain(1.50, 0.075, 7.50)),
    ("google/gemini-3.1-pro", plain(2.00, 0.20, 12.00)),
    ("google/gemini-3-flash", plain(0.50, 0.05, 3.00)),
    ("openai/gpt-6.2-sol", plain(2.00, 0.10, 10.00)),
    ("openai/gpt-6.2-astra", plain(8.00, 0.40, 40.00)),
    ("openai/gpt-6.1-terra", plain(1.00, 0.05, 5.00)),
    ("openai/gpt-6.1-sol", plain(2.00, 0.10, 10.00)),
    ("openai/gpt-6-luna", plain(0.10, 0.01, 0.50)),
    ("openai/gpt-5.4", plain(2.50, 0.25, 15.00)),
    ("openai/gpt-5.3-codex", plain(1.75, 0.175, 14.00)),
    ("openai/gpt-5.2-codex", plain(1.75, 0.175, 14.00)),
    ("openai/gpt-5.1-codex", plain(1.25, 0.125, 10.00)),
    ("anthropic/claude-fable-5.2", anthropic(8.00, 0.20, 40.00)),
    ("anthropic/claude-sonnet-5.5", anthropic(2.00, 0.10, 10.00)),
    ("anthropic/claude-opus-5.5", anthropic(4.00, 0.20, 20.00)), // Anthropic's own API price list
    ("anthropic/claude-haiku-4.5", anthropic(1.00, 0.10, 5.00)),
    ("anthropic/claude-opus-4.6", anthropic(5.00, 0.50, 25.00)),
    ("anthropic/claude-sonnet-4.6", anthropic(3.00, 0.30, 15.00)),
    ("anthropic/claude-opus-4.5", anthropic(5.00, 0.50, 25.00)),
    ("anthropic/claude-sonnet-4.5", anthropic(3.00, 0.30, 15.00)),
];

/// The levels a model id may end in ("-high"), as Antigravity and Codex variants spell them.
const LEVELS: &[&str] = &["minimal", "low", "medium", "high", "xhigh", "max"];

/// A model as an agent names it, as OpenRouter's id: "gemini-4-neon" is "google/gemini-4-neon", "gpt-6.2-sol" "openai/gpt-6.2-sol",
/// "claude-sonnet-5-5" "anthropic/claude-sonnet-5.5" (the trailing version's dash a dot). A provider prefix, a "[1m]" window tag and a
/// dated suffix ("-20251101", "@20251101") are dropped; None for a family it cannot place.
pub fn openrouter_id(model: &str) -> Option<String> {
    let raw = model.trim().to_ascii_lowercase();
    let raw = raw.rsplit('|').next().unwrap_or(&raw);
    let raw = raw.strip_prefix("openrouter/").unwrap_or(raw);
    let raw = raw.split('[').next().unwrap_or(raw).trim();
    let raw = raw.split('@').next().unwrap_or(raw).trim();
    let m = raw.rsplit('/').next().unwrap_or(raw);
    let m = match m.rsplit_once('-') { Some((b, d)) if d.len() == 8 && d.bytes().all(|c| c.is_ascii_digit()) => b, _ => m };
    if m.is_empty() { return None }
    match m {
        "opus" => return Some("anthropic/claude-opus-5.5".into()),
        "sonnet" => return Some("anthropic/claude-sonnet-5.5".into()),
        "haiku" => return Some("anthropic/claude-haiku-4.5".into()),
        "fable" | "fable 5.2" | "fable-5.2" | "fable-5-2" => return Some("anthropic/claude-fable-5.2".into()),
        _ => {}
    }
    if m.starts_with("gemini-") { return Some(format!("google/{m}")) }
    if m.starts_with("gpt-") || m.starts_with("codex-") { return Some(format!("openai/{m}")) }
    if m.starts_with("claude-") {
        let ps: Vec<&str> = m.split('-').collect();
        let short_num = |p: &str| !p.is_empty() && p.len() <= 2 && p.bytes().all(|c| c.is_ascii_digit());
        let n = ps.len();
        if n >= 4 && short_num(ps[n - 2]) && short_num(ps[n - 1]) { return Some(format!("anthropic/{}.{}", ps[..n - 1].join("-"), ps[n - 1])) }
        return Some(format!("anthropic/{m}"))
    }
    // Preserve explicit OpenRouter / OpenCode `vendor/model` slugs (e.g. `openrouter/deepseek/deepseek-r1`, `x-ai/grok-4.7`)
    // so OpenCode models look up live OpenRouter pricing automatically.
    if let Some((vendor, slug)) = raw.split_once('/') {
        if !vendor.is_empty() && !slug.is_empty() && !slug.contains('/') {
            let slug = match slug.rsplit_once('-') { Some((b, d)) if d.len() == 8 && d.bytes().all(|c| c.is_ascii_digit()) => b, _ => slug };
            return Some(format!("{vendor}/{slug}"));
        }
    }
    None
}
/// The ids to look a model up by: its own, then without a level suffix ("gemini-4-carbon-high" takes gemini-4-carbon's rate).
fn ids(model: &str) -> Vec<String> {
    let mut v: Vec<String> = openrouter_id(model).into_iter().collect();
    let m = model.trim().split('[').next().unwrap_or("");
    if let Some((b, l)) = m.rsplit_once('-') { if !b.is_empty() && LEVELS.contains(&l.to_ascii_lowercase().as_str()) { v.extend(openrouter_id(b)) } }
    v
}

/// The rates in use: OpenRouter's list as last read (by its ids), when it fetched one, and when it last tried.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Prices { pub rates: HashMap<String, Rate>, pub fetched: u64, pub tried: u64 }
impl Prices {
    /// A model's rate: OpenRouter's when listed, else the built-in `TABLE` fallback; None when neither lists it.
    pub fn rate(&self, model: &str) -> Option<Rate> {
        ids(model).iter().find_map(|id| {
            self.rates.get(id).copied().or_else(|| TABLE.iter().find(|(k, _)| k == id).map(|(_, r)| *r))
        })
    }
    /// The copy kept under the home: compact, the rates only.
    pub fn to_cache(&self) -> String {
        let rates: serde_json::Map<String, Value> = self.rates.iter().map(|(k, r)| (k.clone(), json!([r.input, r.cread, r.cwrite, r.output]))).collect();
        json!({"source": SOURCE, "fetched": self.fetched, "tried": self.tried, "rates": rates}).to_string()
    }
    pub fn from_cache(text: &str) -> Option<Prices> {
        let v: Value = serde_json::from_str(text).ok()?;
        let rates = v["rates"].as_object()?.iter().filter_map(|(k, a)| { let f = |i: usize| a.get(i).and_then(Value::as_f64);
            Some((k.clone(), Rate { input: f(0)?, cread: f(1)?, cwrite: f(2)?, output: f(3)? })) }).collect();
        Some(Prices { rates, fetched: v["fetched"].as_u64().unwrap_or(0), tried: v["tried"].as_u64().unwrap_or(0) })
    }
    /// Whether the list is due another read: never read, or the last try is a day old.
    pub fn due(&self, now: u64) -> bool { now >= self.fetched.max(self.tried).saturating_add(EVERY_S) }
}

/// OpenRouter's models list as rates by id: `pricing.prompt`, `.completion`, `.input_cache_read`, `.input_cache_write` are USD a token
/// (strings). An entry without a price, or with a negative one (the auto router's "-1"), is left out. Variants (":batch", "-pro") are
/// entries of their own, so a model is only priced as one when it is literally that id.
pub fn parse(v: &Value) -> HashMap<String, Rate> {
    let num = |x: &Value| x.as_str().and_then(|s| s.trim().parse::<f64>().ok()).or_else(|| x.as_f64()).filter(|n| n.is_finite() && *n >= 0.0);
    v["data"].as_array().map(|a| a.iter().filter_map(|m| {
        let id = m["id"].as_str().filter(|i| !i.is_empty())?.to_ascii_lowercase(); let p = &m["pricing"];
        let (input, output) = (num(&p["prompt"])?, num(&p["completion"])?);
        let per_m = 1_000_000.0;
        Some((id, Rate { input: input * per_m, cread: num(&p["input_cache_read"]).unwrap_or(input) * per_m, cwrite: num(&p["input_cache_write"]).unwrap_or(input) * per_m, output: output * per_m }))
    }).collect()).unwrap_or_default()
}

static CURRENT: RwLock<Option<Arc<Prices>>> = RwLock::new(None);
fn current() -> Arc<Prices> { CURRENT.read().ok().and_then(|g| g.clone()).unwrap_or_default() }
fn set(p: Prices) { if let Ok(mut g) = CURRENT.write() { *g = Some(Arc::new(p)) } }

/// The rate for a model as an agent names it, from the source in use.
pub fn rate(model: &str) -> Option<Rate> { current().rate(model) }
/// A turn's cost in nano-dollars (`TurnUsage.cost`) at a rate.
pub fn cost(r: Rate, input: u64, cread: u64, cwrite: u64, output: u64) -> u64 {
    // USD per 1M tokens is 1,000 nano-dollars a token
    ((input as f64 * r.input + cread as f64 * r.cread + cwrite as f64 * r.cwrite + output as f64 * r.output) * 1000.0).round() as u64
}
/// A turn's cost in nano-dollars at the model's rate, None for a model no source in use lists.
pub fn estimate(model: &str, input: u64, cread: u64, cwrite: u64, output: u64) -> Option<u64> { rate(model).map(|r| cost(r, input, cread, cwrite, output)) }
/// Pure, deterministic cost estimate using only the built-in static `TABLE` (safe for deterministic event-log folds).
pub fn table_estimate(model: &str, input: u64, cread: u64, cwrite: u64, output: u64) -> Option<u64> {
    ids(model).iter().find_map(|id| TABLE.iter().find(|(k, _)| k == id).map(|(_, r)| cost(*r, input, cread, cwrite, output)))
}

/// The hub's reader: the copy under the home at once, then OpenRouter's list when it is a day old, and daily after. Never on a copy of a hub
/// or a hub on stand-in agents (a test). Nothing waits for it: a turn prices with what is there.
pub fn start(hub: Arc<crate::hub::Hub>) {
    let path = hub.cfg.home.join(CACHE);
    let kept = std::fs::read_to_string(&path).ok().as_deref().and_then(Prices::from_cache).unwrap_or_default();
    set(kept.clone());
    if crate::copy::on() || std::env::var("BACKPLANE_AGENTS").map_or(false, |d| !d.is_empty()) { return }
    tokio::spawn(async move {
        let mut p = kept;
        loop {
            let now = crate::hub::now_ms() / 1000;
            let wait = p.fetched.max(p.tried).saturating_add(EVERY_S).saturating_sub(now).max(30);
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            let now = crate::hub::now_ms() / 1000; p.tried = now;
            match crate::settings::claude_usage::curl_models_list(SOURCE.into(), None).await {
                Ok((200, body)) => { let rates = parse(&body); if rates.is_empty() { eprintln!("prices: OpenRouter's list had no prices") } else { eprintln!("prices: {} models from OpenRouter", rates.len()); p.rates = rates; p.fetched = now; set(p.clone()) } }
                Ok((code, _)) => eprintln!("prices: OpenRouter answered {code}"),
                Err(e) => eprintln!("prices: {e}"),
            }
            if let Some(d) = path.parent() { let _ = std::fs::create_dir_all(d); }
            let _ = crate::ckpt::write_atomic(&path, &[p.to_cache().as_bytes()]);
        }
    });
}

#[cfg(test)] mod tests { use super::*;
    #[test] fn models_map_to_openrouter_ids() {
        let m = |x: &str| openrouter_id(x);
        assert_eq!(m("gemini-4-neon").as_deref(), Some("google/gemini-4-neon"));
        assert_eq!(m("gpt-6.2-sol").as_deref(), Some("openai/gpt-6.2-sol"));
        assert_eq!(m("claude-sonnet-5-5").as_deref(), Some("anthropic/claude-sonnet-5.5"));
        assert_eq!(m("claude-opus-5-5[1m]").as_deref(), Some("anthropic/claude-opus-5.5"), "a window tag is dropped");
        assert_eq!(m("claude-haiku-4-5-20251001").as_deref(), Some("anthropic/claude-haiku-4.5"), "a dated suffix is dropped");
        assert_eq!(m("claude-opus-4-5@20251101").as_deref(), Some("anthropic/claude-opus-4.5"));
        assert_eq!(m("claude-opus-5").as_deref(), Some("anthropic/claude-opus-5"), "a single version number stays");
        assert_eq!(m("anthropic/claude-sonnet-5-5").as_deref(), Some("anthropic/claude-sonnet-5.5"), "a provider prefix is dropped first");
        assert_eq!(m("antigravity|gemini-4-neon").as_deref(), Some("google/gemini-4-neon"), "a provider|model prefix is dropped");
        assert_eq!(m("claude|claude-fable-5-2[1m]").as_deref(), Some("anthropic/claude-fable-5.2"));
        assert_eq!(m("opus").as_deref(), Some("anthropic/claude-opus-5.5"));
        assert_eq!(m("Fable 5.2").as_deref(), Some("anthropic/claude-fable-5.2"));
        assert_eq!(m("Google/Gemini-4-Carbon").as_deref(), Some("google/gemini-4-carbon"));
        assert_eq!(m("openrouter/deepseek/deepseek-r1").as_deref(), Some("deepseek/deepseek-r1"), "OpenCode openrouter/ slugs stay priceable");
        assert_eq!(m("x-ai/grok-4.7").as_deref(), Some("x-ai/grok-4.7"));
        for x in ["grok-4.7", "default", "", "mystery", "codex"] { assert_eq!(m(x), None, "{x}") }
    }
    /// OpenRouter's list as it answers (trimmed): USD a token, as strings; a batch variant and a pro model listed apart; the auto router's -1.
    const CANNED: &str = r#"{"data":[
        {"id":"google/gemini-4-neon","pricing":{"prompt":"0.000003","completion":"0.000015","input_cache_read":"0.00000015"}},
        {"id":"google/gemini-4-neon:batch","pricing":{"prompt":"0.0000015","completion":"0.0000075"}},
        {"id":"openai/gpt-6.2-sol","pricing":{"prompt":"0.000002","completion":"0.00001","input_cache_read":"0.0000001"}},
        {"id":"openai/gpt-6.2-sol-pro","pricing":{"prompt":"0.00003","completion":"0.00018"}},
        {"id":"anthropic/claude-sonnet-5.5","pricing":{"prompt":"0.000002","completion":"0.00001","input_cache_read":"0.0000001","input_cache_write":"0.0000025"}},
        {"id":"openrouter/auto","pricing":{"prompt":"-1","completion":"-1"}},
        {"id":"x/no-price","pricing":{}}]}"#;
    fn fetched() -> Prices { Prices { rates: parse(&serde_json::from_str(CANNED).unwrap()), fetched: 1, tried: 1 } }
    #[test] fn the_list_is_read_as_rates_by_the_million() {
        let p = fetched(); assert_eq!(p.rates.len(), 5, "the auto router and a model without a price are left out");
        let r = p.rate("gemini-4-neon").unwrap(); assert!((r.input - 3.0).abs() < 1e-9 && (r.cread - 0.15).abs() < 1e-9 && (r.output - 15.0).abs() < 1e-9 && (r.cwrite - 3.0).abs() < 1e-9, "{r:?}");
        assert_eq!(cost(r, 1_000_000, 0, 0, 1_000_000), 18_000_000_000, "$3 + $15");
        assert!((p.rate("claude-sonnet-5-5").unwrap().cwrite - 2.5).abs() < 1e-9, "a listed cache-write price is used");
        assert!((p.rate("gpt-6.2-sol").unwrap().input - 2.0).abs() < 1e-9, "the base model, never its -pro or :batch entry");
        assert!((p.rate("gemini-4-neon:batch").unwrap().input - 1.5).abs() < 1e-9, "a variant only when the model is literally that id");
        assert!((p.rate("gemini-4-neon-high").unwrap().input - 3.0).abs() < 1e-9, "a level takes its base model's rate");
    }
    #[test] fn openrouter_overrides_table_and_table_backs_up_missing_models() {
        let p = fetched();
        assert_eq!(cost(p.rate("gpt-6.1-terra").unwrap(), 0, 0, 0, 1_000), 5_000_000, "missing from OpenRouter cache: falls back to TABLE");
        assert!(p.rate("claude-fable-5-2[1m]").is_some(), "fable-5-2 is covered by TABLE fallback");
        assert!(p.rate("opus").is_some(), "short alias resolves to TABLE");
        assert_eq!(p.rate("gemini-pro-orchestrator-7"), None, "truly unknown stays unpriced");
        let none = Prices::default();
        assert_eq!(cost(none.rate("gpt-6.1-terra").unwrap(), 0, 0, 0, 1_000), 5_000_000, "never read: the table; 1,000 out at $5/M");
        assert_eq!(cost(none.rate("claude-opus-5-5").unwrap(), 0, 0, 1_000_000, 0), 5_000_000_000, "cache write 1.25x");
        assert_eq!(cost(none.rate("claude-fable-5-2[1m]").unwrap(), 1_000_000, 0, 0, 1_000_000), 48_000_000_000, "$8 + $40");
        assert_eq!(none.rate("gemini-pro-orchestrator-7"), None, "in neither: unpriced");
        assert_eq!(none.rate("gpt-5.6-codex"), None);
    }
    #[test] fn the_kept_copy_round_trips_and_says_when_it_is_due() {
        let mut p = fetched(); p.fetched = 1_000; p.tried = 1_000;
        assert_eq!(Prices::from_cache(&p.to_cache()).unwrap(), p);
        assert!(!p.due(1_000 + EVERY_S - 1) && p.due(1_000 + EVERY_S), "at most once a day");
        let failed = Prices { tried: 5_000, ..p.clone() }; assert!(!failed.due(5_000 + 60), "a failed try waits a day too");
        assert!(Prices::default().due(EVERY_S), "never read: due"); assert!(Prices::from_cache("not json").is_none());
    }
    #[test] fn the_check_date_is_a_date() { assert_eq!(CHECKED.len(), 10); assert!(CHECKED.starts_with("20")) }
}
