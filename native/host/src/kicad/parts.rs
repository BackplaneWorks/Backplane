//! Parts lookups for the BOM panel (docs/MANAGEMENT.md, "Stock"): each BOM line's part in the fab's stock, through the person's `pcbparts`
//! MCP server (its tools jlc_get_parts, jlc_get_part, jlc_stock_check, jlc_find_alternatives; Settings > Agents > MCP servers can turn it off: `mcp.pcbparts`).
//! A line is looked up by its fab part number when it has one, else by its MPN. Answers are cached (6 h; a failure 15 min) and asked by one
//! worker, at most one call every GAP and PER_HOUR an hour: never per keystroke, never on the caller's time. The BOM shows "checking"
//! meanwhile. What waits is asked up to BATCH parts in one call (jlc_get_parts, the fab's daily snapshot); a part that call does not settle
//! for certain, and every part of a call that failed, is looked up alone (`fetch`). The parts' histories come after all stock, one a call.
//! BACKPLANE_PARTS_BATCH=0: every part alone, its history right after it. A 429 pauses every lookup for the retry_after it names (doubling on each one in a row, to 30 min; the
//! key goes back to the queue's head, never retried in a loop) and the BOM says the check is paused. Answers outlive a restart: a part's
//! last history sample younger than FRESH is used as its answer. Each fresh answer is also a sample in the part's history (kicad/parthist.rs).
use crate::hub::Hub;
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet, VecDeque}, future::Future, pin::Pin, sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex, OnceLock, Weak}, time::{Duration, Instant}};

pub const FRESH: Duration = Duration::from_secs(6 * 3600);
pub const RETRY: Duration = Duration::from_secs(15 * 60);
pub const GAP: Duration = Duration::from_secs(3);
pub const PER_HOUR: usize = 300;
/// The most parts one jlc_get_parts call takes.
pub const BATCH: usize = 50;
/// A part's identity (its MPN's fab number) is kept this long: a refresh then asks for the fab number's stock only, one call.
pub const KNOWN: u64 = 7 * 86400;
/// A part not wanted by any shown BOM for this long is not refreshed any more.
const FORGET: Duration = Duration::from_secs(24 * 3600);

/// What the fab's stock says of one part.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Quote {
    /// the fab's part number and the maker's, as the fab lists them
    pub fab: String, pub model: String, pub mfr: String,
    /// units in stock (-1 unknown); basic | preferred | extended | ""
    pub stock: i64, pub class: String,
    /// (quantity from, unit price in USD), ascending
    pub breaks: Vec<(u64, f64)>,
    /// unix seconds of the answer; why it failed ("" when it did not); not found in the fab's stock
    pub at: u64, #[serde(default)] pub err: String, #[serde(default)] pub missing: bool,
}

/// The key a line is looked up by: `fab:<number>` or `mpn:<number>`; None for a line with neither.
pub fn key_of(fab: &str, mpn: &str) -> Option<String> {
    let (f, m) = (fab.trim(), mpn.trim());
    if !f.is_empty() { Some(format!("fab:{}", f.to_ascii_uppercase())) } else if !m.is_empty() { Some(format!("mpn:{m}")) } else { None }
}
/// "1000+" or 1000 as a number.
fn qty_of(v: &Value) -> Option<u64> { v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().trim_end_matches('+').replace(',', "").parse().ok())) }
/// A part's price breaks: `prices` [{qty: "1+", price}] or `price_breaks` [{qty, price}], else its one `price` at 1.
pub fn breaks_of(it: &Value) -> Vec<(u64, f64)> {
    let mut v: Vec<(u64, f64)> = it["prices"].as_array().or(it["price_breaks"].as_array()).into_iter().flatten()
        .filter_map(|b| Some((qty_of(&b["qty"])?, b["price"].as_f64()?))).collect();
    if v.is_empty() { if let Some(p) = it["price"].as_f64() { v.push((1, p)) } }
    v.sort_by_key(|b| b.0); v.dedup_by_key(|b| b.0); v
}
/// The unit price when buying `need`: the break for the largest quantity not above it (the first break when `need` is below them all).
pub fn unit_price(breaks: &[(u64, f64)], need: u64) -> Option<f64> { breaks.iter().rev().find(|b| b.0 <= need.max(1)).or(breaks.first()).map(|b| b.1) }
/// in | low | out | unknown for `need` units: out when the fab has fewer than needed, low under five builds' worth.
pub fn status(stock: i64, need: u64) -> &'static str {
    if stock < 0 { return "unknown" }
    let (s, n) = (stock as u64, need.max(1));
    if s < n { "out" } else if s < n.saturating_mul(5) { "low" } else { "in" }
}
fn class_of(it: &Value) -> String {
    match it["library_type"].as_str().unwrap_or("") { "basic" => "basic".into(), _ if it["preferred"] == true => "preferred".into(), "" => String::new(), t => t.to_string() }
}
fn quote_of(it: &Value, at: u64) -> Quote {
    Quote { fab: it["lcsc"].as_str().unwrap_or("").into(), model: it["model"].as_str().unwrap_or("").into(), mfr: it["manufacturer"].as_str().unwrap_or("").into(),
        stock: it["stock"].as_i64().unwrap_or(-1), class: class_of(it), breaks: breaks_of(it), at, err: String::new(), missing: false }
}
/// Two part numbers that are the same part ("RC0603FR-0710KL" and "rc0603fr 0710kl").
pub fn same_mpn(a: &str, b: &str) -> bool { let n = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase(); !a.is_empty() && n(a) == n(b) }
/// Normalized manufacturer name for catalogue identity checks. Some catalogues append a full
/// manufacturer name in parentheses after the brand printed on the part.
pub fn maker(name: &str) -> String {
    let s: String = name.split('(').next().unwrap_or("").chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    match s.as_str() {
        "ti" | "texasinstrumentsinc" | "texasinstrumentsincorporated" => "texasinstruments".into(),
        "adi" | "analogdevicesinc" => "analogdevices".into(),
        "st" => "stmicroelectronics".into(),
        "onsemiconductor" => "onsemi".into(),
        _ => s,
    }
}
/// Whether two manufacturer names refer to the same maker.
pub fn same_maker(a: &str, b: &str) -> bool { let (na, nb) = (maker(a), maker(b)); !na.is_empty() && na == nb }
/// The part an answer names: an object with `lcsc`, or the `results` entry whose model is `mpn` (any results' first for a fab number).
pub fn pick(v: &Value, mpn: &str, at: u64) -> Option<Quote> {
    if v["lcsc"].is_string() { return Some(quote_of(v, at)) }
    let rs = v["results"].as_array()?;
    let it = if mpn.is_empty() { rs.first() } else { rs.iter().find(|r| same_mpn(r["model"].as_str().unwrap_or(""), mpn)) }?;
    Some(quote_of(it, at))
}
/// A line's stock as the BOM publishes it: {status, stock, class, price (at `need`), need, fab, at}, or {status: "checking"}.
pub fn line_stock(q: Option<&Quote>, need: u64) -> Value {
    match q {
        None => json!({"status": "checking"}),
        Some(q) if !q.err.is_empty() => json!({"status": "unknown", "why": q.err, "at": q.at}),
        Some(q) if q.missing => json!({"status": "unknown", "why": "not in the fab's stock", "at": q.at}),
        Some(q) => json!({"status": status(q.stock, need), "stock": q.stock, "class": q.class, "price": unit_price(&q.breaks, need), "need": need, "fab": q.fab, "at": q.at}),
    }
}

/// One call at a time, at most one every `gap` and `per_hour` an hour.
pub struct Limiter { pub gap: Duration, pub per_hour: usize, calls: VecDeque<Instant> }
impl Limiter {
    pub fn new(gap: Duration, per_hour: usize) -> Self { Limiter { gap, per_hour, calls: VecDeque::new() } }
    /// How long to wait before the next call at `now` (zero: go).
    pub fn wait(&mut self, now: Instant) -> Duration {
        while self.calls.front().map_or(false, |t| now.duration_since(*t) >= Duration::from_secs(3600)) { self.calls.pop_front(); }
        let gap = self.calls.back().map_or(Duration::ZERO, |t| self.gap.saturating_sub(now.duration_since(*t)));
        let hour = if self.calls.len() >= self.per_hour { Duration::from_secs(3600).saturating_sub(now.duration_since(self.calls[0])) } else { Duration::ZERO };
        gap.max(hour)
    }
    pub fn took(&mut self, now: Instant) { self.calls.push_back(now) }
}

/// "2026-11-03" as the unix second its UTC day starts (Howard Hinnant's days_from_civil).
pub fn day_at(d: &str) -> Option<u64> {
    let mut it = d.split('-'); let (y, m, dd): (i64, i64, i64) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    let y = if m <= 2 { y - 1 } else { y }; let era = y.div_euclid(400); let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + dd - 1; let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    u64::try_from((era * 146097 + doe - 719468) * 86400).ok()
}
/// The fab's recorded stock changes (jlc_stock_history's events) as history samples newer than `after`: each change, new or reappear with
/// the stock it left; a "gone" (missing from a scrape, not a stockout) is not a sample. `now` marks when they were read (`hist_at`).
pub fn stock_history(v: &Value, key: &str, fab: &str, after: u64, now: u64) -> Vec<Value> {
    let mut out: Vec<Value> = v["events"].as_array().into_iter().flatten().filter_map(|e| {
        let at = day_at(e["date"].as_str()?)?; let stock = e["stock_after"].as_i64()?;
        (at > after && e["type"].as_str() != Some("gone")).then(|| json!({"at": at, "key": key, "stock": stock, "fab": fab, "source": "fab_history", "hist_at": now}))
    }).collect();
    out.sort_by_key(|s| s["at"].as_u64().unwrap_or(0));
    out
}
/// Whether a part's fab history is due a read (none in the last week), and the newest day it already holds.
pub fn history_due(samples: &[Value], now: u64) -> (bool, u64) {
    let read = samples.iter().filter_map(|s| s["hist_at"].as_u64()).max();
    let newest = samples.iter().filter(|s| s["source"] == "fab_history" && s["stock"].is_i64()).filter_map(|s| s["at"].as_u64()).max().unwrap_or(0);
    (read.map_or(true, |r| now.saturating_sub(r) >= 7 * 86400), newest)
}

/// The pause a rate limit asks for: its retry_after (at least a minute), doubled for each limit in a row, at most 30 minutes.
#[derive(Default, Debug)]
pub struct Backoff { pub until: Option<Instant>, strikes: u32 }
impl Backoff {
    pub fn limited(&mut self, retry_after: u64, now: Instant) -> Duration {
        let d = Duration::from_secs(retry_after.max(60).saturating_mul(1 << self.strikes.min(5)).min(1800));
        self.strikes += 1; self.until = Some(now + d); d
    }
    pub fn ok(&mut self) { self.strikes = 0; self.until = None; }
    pub fn wait(&self, now: Instant) -> Duration { self.until.map_or(Duration::ZERO, |u| u.saturating_duration_since(now)) }
}
/// A lookup's error that is a rate limit: the seconds to wait (the server's retry_after, 60 when it names none).
pub fn limit_secs(err: &str) -> Option<u64> {
    if let Some(n) = crate::mcpx::health::retry_after(err) { return Some(n) }
    let l = err.to_ascii_lowercase();
    if !(l.contains("rate limit") || l.contains("429") || l.contains("too many requests")) { return None }
    Some(l.split("retry_after").nth(1).and_then(|t| t.trim_start_matches(|c: char| !c.is_ascii_digit()).split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()).unwrap_or(60))
}

/// The cache and the queue (pure: the worker drives it).
#[derive(Default)]
pub struct Book { pub quotes: HashMap<String, (Quote, Instant)>, queue: VecDeque<String>, queued: HashSet<String>, wanted: HashMap<String, Instant>, asking: HashSet<String>,
    /// keys a batch did not settle: looked up alone, until they have an answer
    alone: HashSet<String> }
impl Book {
    /// A BOM shows these keys: each one not cached fresh is queued once.
    pub fn want(&mut self, keys: &[String], now: Instant) {
        for k in keys {
            self.wanted.insert(k.clone(), now);
            let stale = match self.quotes.get(k) { None => true, Some((q, at)) => now.duration_since(*at) >= if q.err.is_empty() { FRESH } else { RETRY } };
            if stale && !self.asking.contains(k) && self.queued.insert(k.clone()) { self.queue.push_back(k.clone()) }
        }
    }
    /// The schedule: every wanted key whose answer went stale is queued again; keys nobody showed for a day are dropped.
    pub fn sweep(&mut self, now: Instant) {
        self.wanted.retain(|_, t| now.duration_since(*t) < FORGET);
        let ks: Vec<String> = self.wanted.keys().cloned().collect();
        let held: Vec<(String, Instant)> = self.wanted.iter().map(|(k, t)| (k.clone(), *t)).collect();
        self.want(&ks, now);
        for (k, t) in held { self.wanted.insert(k, t); } // a sweep is not someone showing it
    }
    /// Force a fresh lookup for `keys` (dropping any cached answer and queueing them at the front).
    pub fn force_want(&mut self, keys: &[String], now: Instant) {
        for k in keys {
            self.wanted.insert(k.clone(), now);
            self.quotes.remove(k);
            if !self.asking.contains(k) && self.queued.insert(k.clone()) { self.queue.push_front(k.clone()) }
        }
    }
    /// The next key to ask (it is being asked until `put`: a BOM shown meanwhile does not queue it again).
    pub fn next(&mut self) -> Option<String> { let k = self.queue.pop_front()?; self.queued.remove(&k); self.asking.insert(k.clone()); Some(k) }
    /// Up to BATCH waiting keys for one call, each with what to ask for it (being asked until `put` or `again`). Empty when fewer than two
    /// can go together: a lone key's own lookup is one call too.
    pub fn take(&mut self, at: u64) -> Vec<(String, Value)> {
        let out: Vec<(String, Value)> = self.queue.iter().filter(|k| !self.alone.contains(*k)).filter_map(|k| Some((k.clone(), ask_of(k, self.get(k), at)?))).take(BATCH).collect();
        if out.len() < 2 { return vec![] }
        for (k, _) in &out { self.queued.remove(k); self.asking.insert(k.clone()); }
        self.queue.retain(|k| self.queued.contains(k));
        out
    }
    /// These keys are not asked in a batch again before they have an answer.
    pub fn alone(&mut self, keys: &[String]) { self.alone.extend(keys.iter().cloned()) }
    pub fn put(&mut self, k: &str, q: Quote, now: Instant) { self.asking.remove(k); self.alone.remove(k); self.quotes.insert(k.to_string(), (q, now)); }
    /// A key whose lookup was cut short (a rate limit): first in line again, its old answer kept.
    pub fn again(&mut self, k: &str) { self.asking.remove(k); if self.queued.insert(k.to_string()) { self.queue.push_front(k.to_string()) } }
    /// A key's answer from before (the history's last sample), taken when the book has none.
    pub fn seed(&mut self, k: &str, q: Quote, age: Duration, now: Instant) { if !self.quotes.contains_key(k) { self.quotes.insert(k.to_string(), (q, now.checked_sub(age).unwrap_or(now))); } }
    pub fn get(&self, k: &str) -> Option<&Quote> { self.quotes.get(k).map(|(q, _)| q) }
    pub fn pending(&self) -> usize { self.queue.len() }
}

type Call = Arc<dyn Fn(String, Value) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send>> + Send + Sync>;
static BOOK: OnceLock<Mutex<Book>> = OnceLock::new();
pub fn book() -> &'static Mutex<Book> { BOOK.get_or_init(Default::default) }
/// Bumped at every answer, so the BOM panel republishes.
static GEN: AtomicU64 = AtomicU64::new(0);
pub fn generation() -> u64 { GEN.load(Ordering::Relaxed) }
/// Lookups are paused by a rate limit until this unix second (0: not paused).
static PAUSED: AtomicU64 = AtomicU64::new(0);
pub fn paused() -> bool { PAUSED.load(Ordering::Relaxed) > super::ipc::now_s() }
/// How long a review that asked for parts waits for a first sign of the service.
pub const QUIET: Duration = Duration::from_secs(8);
/// Why no answer is to be expected soon for what was asked at `asked`: the lookups are paused by a rate limit, the service failed two calls
/// in a row and the last of them since, or it has answered nothing at all for `QUIET`. None: it is worth waiting. The lookups go on.
pub fn no_answer(asked: Instant) -> Option<&'static str> { silent(asked, Instant::now(), paused(), &crate::mcpx::health::reach(&url())) }
fn silent(asked: Instant, now: Instant, paused: bool, r: &crate::mcpx::health::Reach) -> Option<&'static str> {
    if paused { Some("a rate limit") }
    else if r.failed >= 2 && r.failed_at.is_some_and(|t| t >= asked) { Some(if r.timed_out { "it did not answer" } else { "it failed the calls" }) }
    else if now.duration_since(asked) >= QUIET && r.heard.map_or(true, |t| t < asked) { Some("it did not answer") }
    else { None }
}
/// Something the panels show from the parts history changed (a lifecycle reading).
pub fn bump() { GEN.fetch_add(1, Ordering::Relaxed); }
static WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
fn wake() -> &'static tokio::sync::Notify { WAKE.get_or_init(tokio::sync::Notify::new) }

/// Lifecycle readings copy stock fields for the graph. They do not refresh a quote.
pub fn from_history(home: &std::path::Path, k: &str, now_s: u64) -> Option<(Quote, Duration)> {
    let s = super::parthist::read(home, k).into_iter().rev().find(|s| s["stock"].is_i64() && !s["life_at"].is_u64())?;
    let at = s["at"].as_u64()?;
    let breaks = s["breaks"].as_array().into_iter().flatten().filter_map(|b| Some((b[0].as_u64()?, b[1].as_f64()?))).collect();
    Some((Quote { fab: s["fab"].as_str().unwrap_or("").into(), model: s["model"].as_str().unwrap_or("").into(), mfr: s["mfr"].as_str().unwrap_or("").into(),
        stock: s["stock"].as_i64().unwrap_or(-1), class: s["class"].as_str().unwrap_or("").into(), breaks, at, err: String::new(), missing: s["missing"] == true },
        Duration::from_secs(now_s.saturating_sub(at))))
}
/// Queue lookups for a BOM's keys (cheap; answers come later). A key the book has no answer for takes its history's last one first.
pub fn want(keys: &[String]) {
    if keys.is_empty() { return }
    let home = HUB.lock().unwrap().as_ref().and_then(Weak::upgrade).map(|h| h.cfg.home.clone());
    let fresh: Vec<String> = { let b = book().lock().unwrap(); keys.iter().filter(|k| b.get(k).is_none()).cloned().collect() };
    let seeds: Vec<(String, Quote, Duration)> = match &home { Some(h) => fresh.iter().filter_map(|k| from_history(h, k, super::ipc::now_s()).map(|(q, a)| (k.clone(), q, a))).collect(), None => vec![] };
    let mut b = book().lock().unwrap(); let now = Instant::now();
    let seeded = !seeds.is_empty();
    for (k, q, a) in seeds { b.seed(&k, q, a, now) }
    b.want(keys, now); drop(b); wake().notify_one();
    // answers taken from the history are answers like any other: the BOM shows them (it was drawn as "checking" a moment ago)
    if seeded { GEN.fetch_add(1, Ordering::Relaxed); }
}
pub fn quote(k: &str) -> Option<Quote> { book().lock().unwrap().get(k).cloned() }

/// The pcbparts server's URL: `BACKPLANE_PCBPARTS_URL` (tests' stand-in), else the built-in one.
pub fn url() -> String { std::env::var("BACKPLANE_PCBPARTS_URL").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| crate::mcpx::gen::PCBPARTS.to_string()) }

/// The fab number an MPN was found under before (within KNOWN).
fn known_fab(known: Option<&Quote>, at: u64) -> Option<&str> { known.filter(|k| !k.fab.is_empty() && k.err.is_empty() && at.saturating_sub(k.at) < KNOWN).map(|k| k.fab.as_str()) }
/// One lookup: a fab number by jlc_get_part; an MPN by jlc_get_part (the in-stock catalogue), else jlc_stock_check (what is out of stock
/// too), then the part's price breaks by its fab number when the first answer had one price only.
pub async fn fetch(call: &Call, key: &str, at: u64, known: Option<&Quote>) -> Quote {
    let fail = |e: String| Quote { stock: -1, at, err: e, ..Default::default() };
    if let Some(f) = key.strip_prefix("fab:") {
        return match call("jlc_get_part".into(), json!({"lcsc": f})).await { Ok(v) => pick(&v, "", at).unwrap_or(Quote { stock: -1, at, missing: true, ..Default::default() }), Err(e) => fail(e) }
    }
    let mpn = key.strip_prefix("mpn:").unwrap_or(key);
    // a part found before (within KNOWN): its fab number's stock and prices, one call
    if let Some(f) = known_fab(known, at) {
        match call("jlc_get_part".into(), json!({"lcsc": f})).await { Ok(v) => if let Some(q) = pick(&v, "", at) { return q }, Err(e) => return fail(e) }
    }
    let mut q = match call("jlc_get_part".into(), json!({"mpn": mpn})).await { Ok(v) => pick(&v, mpn, at), Err(e) => return fail(e) };
    if q.is_none() {
        q = match call("jlc_stock_check".into(), json!({"query": mpn, "min_stock": 0, "limit": 10})).await { Ok(v) => pick(&v, mpn, at), Err(e) => return fail(e) };
    }
    let Some(mut q) = q else { return Quote { stock: -1, at, missing: true, ..Default::default() } };
    if q.breaks.len() <= 1 && !q.fab.is_empty() {
        if let Ok(v) = call("jlc_get_part".into(), json!({"lcsc": q.fab})).await {
            if let Some(full) = pick(&v, "", at) {
                let same_fab = !full.fab.trim().is_empty() && full.fab.trim().eq_ignore_ascii_case(q.fab.trim());
                let same_model = full.model.trim().is_empty() || q.model.trim().is_empty() || same_mpn(&full.model, &q.model);
                let same_mfr = full.mfr.trim().is_empty() || q.mfr.trim().is_empty() || same_maker(&full.mfr, &q.mfr);
                if same_fab && same_model && same_mfr {
                    if q.model.trim().is_empty() && !full.model.trim().is_empty() { q.model = full.model }
                    if q.mfr.trim().is_empty() && !full.mfr.trim().is_empty() { q.mfr = full.mfr }
                    if full.breaks.len() > q.breaks.len() { q.breaks = full.breaks }
                    if full.stock >= 0 { q.stock = full.stock }
                }
            }
        }
    }
    q
}

/// `mgmt.bom.alts {project, fab}`: parts of the fab's stock that can stand in for a line's part (jlc_find_alternatives), asked now.
pub async fn alternatives(hub: &Arc<Hub>, fab: &str, need: u64) -> Result<Value, String> {
    if !enabled(hub).await { return Err("the parts search (pcbparts) is turned off in Settings > Agents > MCP servers".into()) }
    let v = crate::mcpx::health::call_tool(&url(), "jlc_find_alternatives", &json!({"lcsc": fab, "limit": 8, "board_quantity": need.max(1)})).await?;
    let list = v["alternatives"].as_array().or(v["results"].as_array()).or(v["verified_alternatives"].as_array()).cloned().unwrap_or_default();
    Ok(json!({"fab": fab, "alternatives": list.iter().take(8).map(|a| { let q = quote_of(a, 0); json!({"fab": q.fab, "model": q.model, "mfr": q.mfr, "stock": q.stock, "class": q.class, "price": unit_price(&q.breaks, need), "package": a["package"]}) }).collect::<Vec<_>>()}))
}
/// Normalize a `jlc_search` / `jlc_stock_check` response for the BOM catalog search UI.
pub fn search_results(v: &Value, need: u64, limit: usize) -> Value {
    let list = v["results"].as_array().cloned().unwrap_or_default();
    let results: Vec<Value> = list.iter().take(limit).map(|a| {
        let q = quote_of(a, 0);
        json!({
            "fab": q.fab,
            "model": q.model,
            "mfr": q.mfr,
            "package": a["package"].as_str().unwrap_or(""),
            "stock": q.stock,
            "status": status(q.stock, need),
            "class": q.class,
            "price": unit_price(&q.breaks, need),
            "pcba_type": a["pcba_type"].as_str().unwrap_or(""),
            "category": a["category"].as_str().unwrap_or(""),
            "subcategory": a["subcategory"].as_str().unwrap_or(""),
        })
    }).collect();
    let total = v["total"].as_u64().unwrap_or(results.len() as u64);
    let counts = v["library_type_counts"].clone();
    json!({
        "results": results,
        "total": total,
        "counts": if counts.is_object() { counts } else { json!({}) },
        "no_fee_available": v["no_fee_available"].as_bool().unwrap_or(false),
    })
}
/// `mgmt.bom.search {project, query, package?, library_type?, min_stock?, need?, limit?}`: interactive fab catalog search via `jlc_search` (falling back to `jlc_stock_check` for out-of-stock or exact-code queries).
pub async fn search(hub: &Arc<Hub>, query: &str, package: &str, library_type: &str, min_stock: u64, need: u64, limit: u64) -> Result<Value, String> {
    if !enabled(hub).await { return Err("the parts search (pcbparts) is turned off in Settings > Agents > MCP servers".into()) }
    let q = query.trim();
    if q.is_empty() { return Err("query: enter a part number, value, or keyword".into()) }
    let lim = limit.clamp(1, 50);
    let lt = match library_type { "basic" | "preferred" | "no_fee" | "extended" | "all" => library_type, _ => "all" };
    let mut args = json!({"query": q, "limit": lim, "min_stock": min_stock, "library_type": lt, "prefer_no_fee": true});
    if !package.trim().is_empty() { args["package"] = json!(package.trim()); }
    let mut v = crate::mcpx::health::call_tool(&url(), "jlc_search", &args).await?;
    let empty = v["results"].as_array().map_or(true, Vec::is_empty);
    let exact_code = q.len() >= 2 && q.starts_with(['C', 'c']) && q[1..].bytes().all(|b| b.is_ascii_digit());
    if empty && (min_stock == 0 || exact_code) {
        let mut live_args = json!({"query": q, "limit": lim, "min_stock": min_stock, "library_type": lt});
        if !package.trim().is_empty() { live_args["package"] = json!(package.trim()); }
        if let Ok(v2) = crate::mcpx::health::call_tool(&url(), "jlc_stock_check", &live_args).await { v = v2; }
    }
    let mut out = search_results(&v, need.max(1), lim as usize);
    out["query"] = json!(q);
    Ok(out)
}
/// What a jlc_get_parts call asks for a key: a fab number (also an MPN's known one) or {"mpn"}; None for a key only its own lookup can take.
fn ask_of(key: &str, known: Option<&Quote>, at: u64) -> Option<Value> {
    let code = |f: &str| (f.len() > 1 && f.starts_with(['C', 'c']) && f[1..].bytes().all(|b| b.is_ascii_digit())).then(|| json!(f));
    if let Some(f) = key.strip_prefix("fab:") { return code(f) }
    let mpn = key.strip_prefix("mpn:").unwrap_or(key);
    if let Some(f) = known_fab(known, at) { return code(f) }
    (!mpn.is_empty() && mpn.chars().count() <= 100).then(|| json!({"mpn": mpn}))
}
/// Whether an answer's entry is a part in stock now: not one the snapshot misses, has as gone, or failed on.
fn listed(it: &Value) -> bool {
    let flag = |v: &Value| !v.is_null() && *v != false;
    it.as_object().is_some_and(|o| !o.iter().any(|(k, v)| (k == "not_found" || k == "error" || k.starts_with("gone")) && flag(v))) && it["found"] != false
}
/// The keys a jlc_get_parts answer settles, each with the quote its own lookup (`fetch`) would give. An entry names what was asked in
/// `input`: a fab number's is the part itself, an MPN's holds its `results`. Not settled: a part not listed, one without its price steps
/// (its own lookup asks further), an MPN with several parts of that very number (whose order here is not known to be the lookup's) or
/// with results left out.
pub fn apply_batch(asks: &[(String, Value)], v: &Value, at: u64) -> Vec<(String, Quote)> {
    let items: Vec<&Value> = v["results"].as_array().into_iter().flatten().filter(|it| listed(it)).collect();
    // it counts fewer parts found than we read as found: an entry says so in a way not known here
    if v.pointer("/counts/found").and_then(Value::as_u64).is_some_and(|n| n < items.len() as u64) { return vec![] }
    asks.iter().filter_map(|(k, ask)| {
        let mpn = ask["mpn"].as_str();
        let it = items.iter().copied().find(|it| match (mpn, ask.as_str()) {
            (Some(m), _) => it["input"]["mpn"].as_str() == Some(m),
            (_, Some(f)) => it["lcsc"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(f)),
            _ => false,
        })?;
        let (it, steps) = match mpn {
            Some(m) => {
                let rs = it["results"].as_array()?;
                if it["total"].as_u64().is_some_and(|n| n > rs.len() as u64) { return None }
                let mut same = rs.iter().filter(|r| same_mpn(r["model"].as_str().unwrap_or(""), m));
                let one = same.next()?; if same.next().is_some() || !listed(one) { return None }
                (one, 2)
            }
            None => (it, 1),
        };
        let q = quote_of(it, at);
        (!q.fab.is_empty() && q.stock >= 0 && it["prices"].is_array() && q.breaks.len() >= steps).then(|| (k.clone(), q))
    }).collect()
}
/// The arguments of the jlc_get_parts call for `asks`, each part once.
fn batch_args(asks: &[(String, Value)]) -> Value {
    let mut parts: Vec<&Value> = vec![];
    for (_, a) in asks { if !parts.contains(&a) { parts.push(a) } }
    json!({"parts": parts})
}
/// `mgmt.bom.recheck`: fast batch stock check of a project's BOM keys via `jlc_get_parts` (up to 50 at once), queuing any unresolved keys for immediate live fallback.
pub async fn recheck_batch(hub: &Arc<Hub>, keys: &[String]) -> Result<Value, String> {
    if !enabled(hub).await { return Err("the parts search (pcbparts) is turned off in Settings > Agents > MCP servers".into()) }
    let mut uniq: Vec<String> = Vec::new();
    for k in keys { if !k.is_empty() && !uniq.contains(k) { uniq.push(k.clone()); } }
    if uniq.is_empty() { return Ok(json!({"checked": 0, "queued": 0, "total": 0})) }
    let now_s = super::ipc::now_s();
    let mut resolved: HashSet<String> = HashSet::new();
    let asks: Vec<(String, Value)> = uniq.iter().filter_map(|k| Some((k.clone(), ask_of(k, None, now_s)?))).collect();
    for chunk in asks.chunks(BATCH) {
        if let Ok(v) = crate::mcpx::health::call_tool(&url(), "jlc_get_parts", &batch_args(chunk)).await {
            let hits = apply_batch(chunk, &v, now_s);
            if !hits.is_empty() {
                let mut b = book().lock().unwrap();
                let now = Instant::now();
                for (k, q) in hits {
                    if q.err.is_empty() { super::parthist::record(&hub.cfg.home, &k, &q); }
                    b.put(&k, q, now);
                    resolved.insert(k);
                }
            }
        }
    }
    let remaining: Vec<String> = uniq.iter().filter(|k| !resolved.contains(*k)).cloned().collect();
    if !remaining.is_empty() {
        let mut b = book().lock().unwrap(); b.force_want(&remaining, Instant::now()); b.alone(&remaining); drop(b);
        wake().notify_one();
    }
    GEN.fetch_add(1, Ordering::Relaxed);
    Ok(json!({"checked": resolved.len(), "queued": remaining.len(), "total": uniq.len()}))
}

async fn enabled(hub: &Arc<Hub>) -> bool { hub.setting(crate::mcpx::svc::PCBPARTS_KEY).await.as_deref() != Some("off") }

/// The one worker's state: its limits, and the parts whose history is still to be read (key, fab number).
struct Worker { lim: Limiter, back: Backoff, past: VecDeque<(String, String)>, batch: bool }
impl Worker {
    fn new(gap: Duration, batch: bool) -> Self { Worker { lim: Limiter::new(gap, PER_HOUR), back: Backoff::default(), past: VecDeque::new(), batch } }
    fn idle(&self, book: &Mutex<Book>) -> bool { self.past.is_empty() && book.lock().unwrap().pending() == 0 }
    /// An answer: kept, a sample of the part's history, and the fab's own recorded stock changes due once a week a part (the graphs have a
    /// past from the first day).
    fn put(&mut self, book: &Mutex<Book>, home: &std::path::Path, k: &str, q: Quote) {
        if q.err.is_empty() { super::parthist::record(home, k, &q); }
        if !q.fab.is_empty() && history_due(&super::parthist::read(home, k), super::ipc::now_s()).0 && !self.past.iter().any(|p| p.0 == k) { self.past.push_back((k.to_string(), q.fab.clone())) }
        book.lock().unwrap().put(k, q, Instant::now());
    }
    /// One turn through the limits (not idle): a batch, one part's lookup, or one history when no stock is waited for. The pause a rate
    /// limit asked for, None otherwise.
    async fn turn(&mut self, book: &Mutex<Book>, home: &std::path::Path, call: &Call) -> Option<Duration> {
        let w = self.lim.wait(Instant::now()); if !w.is_zero() { tokio::time::sleep(w).await; }
        self.lim.took(Instant::now());
        let now = super::ipc::now_s();
        if !self.batch || book.lock().unwrap().pending() == 0 { if let Some((k, fab)) = self.past.pop_front() { return self.history(home, call, &k, &fab, now).await } }
        let asks = if self.batch { book.lock().unwrap().take(now) } else { vec![] };
        if !asks.is_empty() {
            let r = call("jlc_get_parts".into(), batch_args(&asks)).await;
            let hits = r.as_ref().map(|v| apply_batch(&asks, v, now)).unwrap_or_default();
            let done: HashSet<String> = hits.iter().map(|h| h.0.clone()).collect();
            for (k, q) in hits { self.put(book, home, &k, q) }
            // the rest alone, in their order and never in a batch again: a batch that fails cannot go round
            let rest: Vec<String> = asks.into_iter().map(|a| a.0).filter(|k| !done.contains(k)).collect();
            { let mut b = book.lock().unwrap(); b.alone(&rest); for k in rest.iter().rev() { b.again(k) } }
            if let Some(secs) = r.err().and_then(|e| limit_secs(&e)) { return Some(self.back.limited(secs, Instant::now())) }
            self.back.ok(); return None
        }
        let (k, known) = { let mut b = book.lock().unwrap(); let k = b.next()?; let q = b.get(&k).cloned(); (k, q) };
        let q = fetch(call, &k, now, known.as_ref()).await;
        if let Some(secs) = limit_secs(&q.err) { book.lock().unwrap().again(&k); return Some(self.back.limited(secs, Instant::now())) }
        self.back.ok();
        self.put(book, home, &k, q); None
    }
    async fn history(&mut self, home: &std::path::Path, call: &Call, k: &str, fab: &str, now: u64) -> Option<Duration> {
        match call("jlc_stock_history".into(), json!({"lcsc": fab, "days": 366})).await {
            Ok(v) => {
                let ss = stock_history(&v, k, fab, history_due(&super::parthist::read(home, k), now).1, now);
                // read, even with nothing new: a marker so the week is counted
                if ss.is_empty() { super::parthist::append(home, k, &json!({"at": now, "key": k, "source": "fab_history", "hist_at": now})); }
                for s in &ss { super::parthist::append(home, k, s); }
                self.back.ok(); None
            }
            Err(e) => limit_secs(&e).map(|secs| self.back.limited(secs, Instant::now())),
        }
    }
}

static HUB: Mutex<Option<Weak<Hub>>> = Mutex::new(None);
pub fn start(hub: &Arc<Hub>) {
    *HUB.lock().unwrap() = Some(Arc::downgrade(hub));
    if crate::copy::on() { return }
    let call: Call = Arc::new(|tool: String, args: Value| Box::pin(async move { crate::mcpx::health::call_tool(&url(), &tool, &args).await }));
    tokio::spawn(async move {
        // BACKPLANE_PARTS_GAP_MS: the tests' stand-in server takes calls closer together
        let gap = std::env::var("BACKPLANE_PARTS_GAP_MS").ok().and_then(|s| s.parse().ok()).map(Duration::from_millis).unwrap_or(GAP);
        let mut me = Worker::new(gap, !matches!(std::env::var("BACKPLANE_PARTS_BATCH").as_deref(), Ok("0" | "off")));
        let mut swept = Instant::now();
        loop {
            if swept.elapsed() > Duration::from_secs(600) { book().lock().unwrap().sweep(Instant::now()); swept = Instant::now(); }
            // a rate limit: nothing is asked until its pause is over
            let w = me.back.wait(Instant::now()); if !w.is_zero() { tokio::time::sleep(w).await; }
            if PAUSED.load(Ordering::Relaxed) != 0 { PAUSED.store(0, Ordering::Relaxed); GEN.fetch_add(1, Ordering::Relaxed); }
            if me.idle(book()) { let _ = tokio::time::timeout(Duration::from_secs(60), wake().notified()).await; continue }
            let Some(hub) = HUB.lock().unwrap().as_ref().and_then(Weak::upgrade) else { return };
            if !enabled(&hub).await {
                me.past.clear();
                let mut b = book().lock().unwrap();
                if let Some(k) = b.next() { b.put(&k, Quote { stock: -1, at: super::ipc::now_s(), err: "the parts search is turned off".into(), ..Default::default() }, Instant::now()); }
                drop(b); GEN.fetch_add(1, Ordering::Relaxed); continue
            }
            if let Some(d) = me.turn(book(), &hub.cfg.home, &call).await { PAUSED.store(super::ipc::now_s() + d.as_secs(), Ordering::Relaxed); }
            GEN.fetch_add(1, Ordering::Relaxed);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_rate_limit_pauses_the_lookups_and_backs_off() {
        let t0 = Instant::now(); let mut b = Backoff::default();
        assert_eq!(b.wait(t0), Duration::ZERO);
        assert_eq!(b.limited(60, t0), Duration::from_secs(60), "the server's retry_after");
        assert_eq!(b.wait(t0 + Duration::from_secs(20)), Duration::from_secs(40));
        assert_eq!(b.limited(60, t0), Duration::from_secs(120), "a second limit in a row waits twice as long");
        assert_eq!(b.limited(5, t0), Duration::from_secs(240), "never under a minute, doubled");
        for _ in 0..6 { b.limited(60, t0); } assert_eq!(b.limited(60, t0), Duration::from_secs(1800), "at most 30 minutes");
        b.ok(); assert_eq!(b.wait(t0), Duration::ZERO); assert_eq!(b.limited(60, t0), Duration::from_secs(60), "an answer starts it over");
        assert_eq!(limit_secs("429 retry_after=90"), Some(90)); assert_eq!(limit_secs("Rate limit exceeded, retry_after 60"), Some(60));
        assert_eq!(limit_secs("Too Many Requests"), Some(60)); assert_eq!(limit_secs("it answered HTTP 500"), None); assert_eq!(limit_secs(""), None);
        // the key whose lookup was cut short goes first again, its old answer kept
        let mut k = Book::default(); k.want(&["mpn:A".into(), "mpn:B".into()], t0); let a = k.next().unwrap(); k.again(&a); assert_eq!(k.next().as_deref(), Some("mpn:A"));
    }

    #[test] fn a_wait_ends_early_only_when_no_answer_is_to_be_expected() {
        use crate::mcpx::health::Reach;
        let t = Instant::now(); let s = |n: u64| t + Duration::from_secs(n); let r = |heard, failed, failed_at| Reach { heard, failed, failed_at, timed_out: false };
        assert_eq!(silent(s(100), s(107), false, &r(None, 0, None)), None, "it has 8 s for a first sign");
        assert_eq!(silent(s(100), s(108), false, &r(Some(s(99)), 0, None)), Some("it did not answer"), "an answer from before does not count");
        assert_eq!(silent(s(100), s(119), false, &r(Some(s(107)), 0, None)), None, "slow, but it answers");
        assert_eq!(silent(s(100), s(103), false, &r(None, 1, Some(s(101)))), None, "one failed call: the next may do");
        assert_eq!(silent(s(100), s(103), false, &r(None, 2, Some(s(103)))), Some("it failed the calls"));
        assert_eq!(silent(s(100), s(103), false, &Reach { timed_out: true, ..r(None, 2, Some(s(103))) }), Some("it did not answer"), "calls that ran out of time are silence, not a refusal");
        assert_eq!(silent(s(100), s(103), false, &r(None, 9, Some(s(60)))), None, "it failed before this review: asked again");
        assert_eq!(silent(s(100), s(100), true, &r(Some(s(100)), 0, None)), Some("a rate limit"));
    }

    /// A jlc_get_parts answer of the real service (2026-12-25): a fab number, an MPN of one maker, one of three, a fab number and an MPN it has not.
    const REAL: &str = include_str!("parts_fixtures/batch.json");
    fn asks(keys: &[&str]) -> Vec<(String, Value)> { keys.iter().map(|k| (k.to_string(), ask_of(k, None, 0).unwrap())).collect() }
    #[test] fn a_real_batch_answer_settles_what_is_certain_only() {
        let v: Value = serde_json::from_str(REAL).unwrap();
        let ks = asks(&["fab:C25804", "mpn:0603WAF1002T5E", "mpn:NE555DR", "fab:C99999999", "mpn:NO-SUCH-PART-1"]);
        assert_eq!(batch_args(&ks), json!({"parts": ["C25804", {"mpn": "0603WAF1002T5E"}, {"mpn": "NE555DR"}, "C99999999", {"mpn": "NO-SUCH-PART-1"}]}));
        let got = apply_batch(&ks, &v, 7);
        assert_eq!(got.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["fab:C25804", "mpn:0603WAF1002T5E"], "several makers, and what it has not: their own lookup");
        for (_, q) in &got { assert_eq!((q.fab.as_str(), q.stock, q.class.as_str(), q.breaks.len(), q.missing), ("C25804", 44195954, "basic", 4, false)); }
        let mut odd = v.clone(); odd["counts"]["found"] = json!(2);
        assert!(apply_batch(&ks, &odd, 7).is_empty(), "it found fewer than we read: nothing is certain");
    }

    fn part(code: &str, model: &str, stock: i64, class: &str, steps: usize) -> Value {
        let mut v = json!({"lcsc": code, "model": model, "manufacturer": "Maker", "stock": stock, "price": 0.5, "library_type": class, "preferred": class == "preferred"});
        if steps > 0 { v["prices"] = (0..steps).map(|i| json!({"qty": format!("{}+", 10u64.pow(i as u32)), "price": 0.5 / (i + 1) as f64})).collect() }
        v
    }
    /// The service: a daily snapshot, and the live stock behind it. How it fails a batch: "" not, "error", "429", "old" (no such tool,
    /// answered as a value), "short" (its last entries left out).
    struct Fake { snap: Vec<Value>, live: Vec<Value>, bad: &'static str, book: Arc<Mutex<Book>>, log: Mutex<Vec<(String, Value)>> }
    impl Fake {
        fn mpn(&self, m: &str) -> Vec<Value> { let n = |s: &str| s.replace('-', "").to_ascii_lowercase(); self.snap.iter().filter(|p| n(p["model"].as_str().unwrap()).starts_with(&n(m))).cloned().collect() }
        fn code(of: &[Value], c: &str) -> Option<Value> { of.iter().find(|p| p["lcsc"] == c).cloned() }
        fn answer(&self, tool: &str, a: &Value) -> Result<Value, String> {
            self.log.lock().unwrap().push((tool.into(), a.clone()));
            match tool {
                "jlc_get_part" if a["lcsc"].is_string() => {
                    let c = a["lcsc"].as_str().unwrap(); if c == "C666" { return Err("it broke".into()) }
                    Ok(Self::code(&self.snap, c).filter(|p| p["prices"].is_array()).or(Self::code(&self.live, c)).unwrap_or(json!({"error": "not found"})))
                }
                "jlc_get_part" => { let r = self.mpn(a["mpn"].as_str().unwrap()); Ok(json!({"mpn": a["mpn"], "total": r.len(), "results": r})) }
                "jlc_stock_check" => { let q = a["query"].as_str().unwrap(); let r: Vec<&Value> = self.live.iter().filter(|p| p["model"].as_str().unwrap().starts_with(q)).collect(); Ok(json!({"total": r.len(), "results": r})) }
                "jlc_stock_history" => Ok(json!({"events": [{"date": "2026-10-01", "type": "change", "stock_after": 5}]})),
                "jlc_get_parts" => {
                    // a BOM shown meanwhile asks for the same parts again
                    let shown: Vec<String> = self.book.lock().unwrap().asking.iter().cloned().collect(); self.book.lock().unwrap().want(&shown, Instant::now());
                    match self.bad { "error" => return Err("Unknown tool: jlc_get_parts".into()), "429" => return Err("429 retry_after=90".into()), "old" => return Ok(json!({"error": "unknown tool"})), _ => {} }
                    let mut found = 0;
                    let mut rs: Vec<Value> = a["parts"].as_array().unwrap().iter().map(|p| {
                        if let Some(m) = p["mpn"].as_str() {
                            // its order of several makers is not the lookup's
                            let mut r = self.mpn(m); r.reverse();
                            if r.is_empty() { return json!({"input": p, "mpn": m, "total": 0, "results": [], "not_found": true}) }
                            found += 1; return json!({"input": p, "mpn": m, "total": r.len(), "exact": true, "ambiguous": r.len() > 1, "results": r})
                        }
                        let c = p.as_str().unwrap();
                        match (c, Self::code(&self.snap, c)) {
                            ("C666", _) => json!({"input": c, "lcsc": c, "error": "it broke"}),
                            ("C555", _) => json!({"input": c, "lcsc": c, "gone": true, "stock": 77, "prices": [{"qty": "1+", "price": 1}]}),
                            (_, None) => json!({"input": c, "lcsc": c, "not_found": true}),
                            (_, Some(mut it)) => { found += 1; it["input"] = json!(c); it }
                        }
                    }).collect();
                    if self.bad == "short" { rs.truncate(rs.len() / 2) }
                    Ok(json!({"total": rs.len(), "counts": {"found": found}, "results": rs}))
                }
                t => panic!("{t}"),
            }
        }
        fn count(&self, tool: &str) -> usize { self.log.lock().unwrap().iter().filter(|c| c.0 == tool).count() }
    }
    /// The worker over these keys until it is idle: the service with its calls, the answers (their time aside), the pauses asked for.
    async fn run(snap: &[Value], live: &[Value], bad: &'static str, batch: bool, keys: &[String]) -> (Arc<Fake>, HashMap<String, Quote>, Vec<Duration>) {
        let book: Arc<Mutex<Book>> = Default::default();
        // found before under its fab number
        book.lock().unwrap().quotes.insert("mpn:KNOWN".into(), (Quote { fab: "C105".into(), at: super::super::ipc::now_s() - 60, ..Default::default() }, Instant::now() - FRESH));
        let f = Arc::new(Fake { snap: snap.to_vec(), live: live.to_vec(), bad, book: book.clone(), log: Default::default() });
        let f2 = f.clone();
        let call: Call = Arc::new(move |t, a| { let f = f2.clone(); Box::pin(async move { f.answer(&t, &a) }) });
        let home = crate::plat::tmp::dir("partbatch");
        book.lock().unwrap().want(keys, Instant::now());
        let (mut w, mut pauses) = (Worker::new(Duration::ZERO, batch), vec![]);
        for _ in 0..1000 { if w.idle(&book) { break } pauses.extend(w.turn(&book, &home, &call).await) }
        assert!(w.idle(&book), "it does not go round");
        let b = book.lock().unwrap(); assert!(b.asking.is_empty() && b.alone.is_empty() && b.queued.is_empty());
        let got = b.quotes.iter().map(|(k, (q, _))| (k.clone(), Quote { at: 0, ..q.clone() })).collect(); drop(b);
        let _ = std::fs::remove_dir_all(&home);
        (f, got, pauses)
    }
    #[tokio::test] async fn a_batch_gives_each_part_what_its_own_lookup_gives() {
        let snap = [part("C101", "ONE-A", 500, "basic", 3), part("C102", "ONE-B", 60, "extended", 1), part("C103", "TWO", 900, "preferred", 2), part("C104", "TWO", 800, "extended", 3),
            part("C105", "KNOWN", 40, "basic", 2), part("C106", "KNOWN", 9000, "basic", 2), part("C107", "REEL-TR", 70, "extended", 3), part("C108", "BARE", 30, "extended", 0),
            part("C109", "CUT", 300, "extended", 2), part("C110", "CUT-TR", 200, "extended", 2), part("C1816", "C1815", 100, "extended", 2)];
        let live = [part("C108", "BARE", 31, "extended", 4), part("C201", "FEW", 3, "extended", 3), part("C555", "GONE", 0, "extended", 2), part("C107", "REEL-TR", 70, "extended", 3)];
        let long = format!("mpn:{}", "X".repeat(120));
        let keys: Vec<String> = ["fab:C101", "fab:C102", "fab:C108", "fab:C201", "fab:C555", "fab:C666", "fab:C404", "fab:ODD-1", "mpn:ONE-A", "mpn:one a", "mpn:ONE-B", "mpn:TWO", "mpn:KNOWN", "mpn:REEL",
            "mpn:CUT", "mpn:BARE", "mpn:FEW", "mpn:GONE", "mpn:NONE", "mpn:C1815", long.as_str()].map(String::from).to_vec();
        let (_, single, _) = run(&snap, &live, "", false, &keys).await;
        assert_eq!(single.len(), keys.len()); assert_eq!(single["mpn:TWO"].fab, "C103"); assert_eq!(single["mpn:KNOWN"].fab, "C105"); assert_eq!(single["fab:C201"].stock, 3);
        assert!(single["fab:C404"].missing && single["mpn:REEL"].missing && !single["fab:C666"].err.is_empty());
        for bad in ["", "error", "429", "old", "short"] {
            let (f, got, pauses) = run(&snap, &live, bad, true, &keys).await;
            for k in &keys { assert_eq!(got[k], single[k], "{k}, batch {bad:?}") }
            assert_eq!(f.count("jlc_get_parts"), 1, "{bad:?}: once, whatever it says");
            assert_eq!(pauses, if bad == "429" { vec![Duration::from_secs(90)] } else { vec![] }, "{bad:?}");
            if bad.is_empty() {
                let log = f.log.lock().unwrap();
                let alone = |a: Value| log.iter().any(|c| c.0 == "jlc_get_part" && c.1 == a);
                assert!(!alone(json!({"lcsc": "C101"})) && !alone(json!({"mpn": "ONE-A"})) && !alone(json!({"mpn": "CUT"})), "settled by the batch");
                assert!(alone(json!({"mpn": "TWO"})) && alone(json!({"lcsc": "C404"})), "not settled");
            }
        }
    }
    #[tokio::test] async fn a_hundred_new_parts_are_two_calls_and_the_histories_come_after() {
        let snap: Vec<Value> = (0..100).map(|i| part(&format!("C{}", 1000 + i), &format!("PART{i}Z"), 100 + i, "basic", 3)).collect();
        let keys: Vec<String> = (0..100).map(|i| if i % 2 == 0 { format!("fab:C{}", 1000 + i) } else { format!("mpn:PART{i}Z") }).collect();
        let (f, got, _) = run(&snap, &[], "", true, &keys).await;
        assert_eq!(keys.iter().filter(|k| got[*k].stock >= 100).count(), 100);
        let tools: Vec<String> = f.log.lock().unwrap().iter().map(|c| c.0.clone()).collect();
        assert_eq!(tools[..2], ["jlc_get_parts", "jlc_get_parts"]); assert_eq!(tools.len(), 102); assert!(tools[2..].iter().all(|t| t == "jlc_stock_history"));
        // the switch: each part alone, its history right after it; a part by itself is not a batch either
        let (f, _, _) = run(&snap, &[], "", false, &keys[..2]).await;
        assert_eq!(f.log.lock().unwrap().iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["jlc_get_part", "jlc_stock_history", "jlc_get_part", "jlc_stock_history"]);
        let (f, _, _) = run(&snap, &[], "", true, &keys[..1]).await; assert_eq!((f.count("jlc_get_parts"), f.count("jlc_get_part")), (0, 1));
    }
    #[tokio::test] async fn fetch_enrichment_rejects_mismatched_catalogue_identity() {
        for (bad_lcsc, bad_model, bad_mfr) in [
            ("C20", "ABC", "Texas Instruments"),
            ("C10", "XYZ", "Texas Instruments"),
            ("C10", "ABC", "TECH PUBLIC"),
        ] {
            let (lcsc, model, mfr) = (bad_lcsc.to_string(), bad_model.to_string(), bad_mfr.to_string());
            let call: Call = Arc::new(move |_tool, args| {
                let (lcsc, model, mfr) = (lcsc.clone(), model.clone(), mfr.clone());
                Box::pin(async move {
                    if args.get("mpn").is_some() {
                        Ok(json!({"lcsc": "C10", "model": "ABC", "manufacturer": "Texas Instruments", "stock": 0, "price": 0.5}))
                    } else {
                        Ok(json!({"lcsc": lcsc, "model": model, "manufacturer": mfr, "stock": 1000, "prices": [{"qty": 1, "price": 0.1}, {"qty": 10, "price": 0.05}]}))
                    }
                })
            });
            let q = fetch(&call, "mpn:ABC", 10, None).await;
            assert_eq!(q.stock, 0, "mismatched enrichment ({bad_lcsc}/{bad_model}/{bad_mfr}) must not overwrite stock");
            assert_eq!(q.breaks, vec![(1, 0.5)]);
        }
        // Matching enrichment (including normalized TI alias) updates stock and price breaks.
        let call: Call = Arc::new(|_tool, args| Box::pin(async move {
            if args.get("mpn").is_some() {
                Ok(json!({"lcsc": "C10", "model": "ABC", "manufacturer": "Texas Instruments", "stock": 0, "price": 0.5}))
            } else {
                Ok(json!({"lcsc": "c10", "model": "abc", "manufacturer": "TI", "stock": 50, "prices": [{"qty": 1, "price": 0.4}, {"qty": 10, "price": 0.2}]}))
            }
        }));
        let q = fetch(&call, "mpn:ABC", 10, None).await;
        assert_eq!(q.stock, 50);
        assert_eq!(q.breaks, vec![(1, 0.4), (10, 0.2)]);
        // When the initial quote lacks manufacturer, enrichment must preserve the returned manufacturer
        // so downstream BOM checks can catch a maker conflict (e.g. schematic TI vs catalogue TECH PUBLIC).
        let call: Call = Arc::new(|_tool, args| Box::pin(async move {
            if args.get("mpn").is_some() {
                Ok(json!({"lcsc": "C10", "model": "ABC", "manufacturer": "", "stock": 0, "price": 0.5}))
            } else {
                Ok(json!({"lcsc": "C10", "model": "ABC", "manufacturer": "TECH PUBLIC", "stock": 1000, "prices": [{"qty": 1, "price": 0.1}, {"qty": 10, "price": 0.05}]}))
            }
        }));
        let q = fetch(&call, "mpn:ABC", 10, None).await;
        assert_eq!(q.mfr, "TECH PUBLIC");
    }
}
