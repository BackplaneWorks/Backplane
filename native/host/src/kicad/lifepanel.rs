//! The Lifecycle management panel (docs/MANAGEMENT.md, "Lifecycle"): each BOM part's lifecycle (active, NRND, EOL, unknown) and its stock
//! and price over time, from the parts history (kicad/parthist.rs), which starts when Backplane first looks a part up. Published as info
//! `mgmt.life.<digest>`: {badge, counts: {active, nrnd, eol, unknown}, samples, since, parts: [{key, id, refs, mpn, lifecycle, stock, price,
//! n, first, last}], bom: {cost: [[day, $ a board]], instock: [[day, lines in stock]], lines}}. A part's own series come on demand:
//! `mgmt.life.part {project, key}` -> {key, samples: [{at, stock, price, lifecycle}]}.
//!
//! Lifecycle readings: the distributors' lookups (pcbparts' mouser_get_part, up to 10 parts a call; a shared daily allowance, so at most
//! LIFE_PER_DAY calls a day and each part once a day), recorded in the same history.
use super::{mgmt, parthist, parts};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap}, path::Path, sync::{Arc, Mutex, OnceLock, Weak}, time::Duration};

pub const LIFE_PER_DAY: usize = 40;
/// Between two lifecycle calls (12 a minute at most; what is shared is the day's allowance, LIFE_PER_DAY).
const LIFE_GAP: Duration = Duration::from_secs(5);
/// How often the parts due are looked for when no BOM brings a new one (it reads each part's history).
const LIFE_IDLE: Duration = Duration::from_secs(60);
/// The wait after a call an outage ended: this, doubled for each in a row, at most RETRY_MAX.
const RETRY: u64 = 300;
const RETRY_MAX: u64 = 3600;
const DAY: u64 = 86400;
const MAX_PARTS: usize = 400;

/// A distributor's lifecycle words as one of active | nrnd | eol | unknown.
pub fn lifecycle_of(s: &str) -> &'static str {
    let l = s.to_ascii_lowercase();
    if l.is_empty() { "unknown" }
    else if l.contains("not recommended") || l.contains("nrnd") || l.contains("not for new designs") { "nrnd" }
    else if l.contains("end of life") || l.contains("obsolete") || l.contains("discontinued") || l.contains("eol") || l.contains("last time buy") { "eol" }
    else if l.contains("active") || l.contains("new product") || l.contains("production") { "active" }
    else { "unknown" }
}
/// The latest lifecycle a part's samples say ("unknown" when none has said one).
pub fn last_life(samples: &[Value], key: &str, mpn: &str, mfr: &str) -> &'static str {
    samples.iter().rev().filter(|s| parthist::life_matches(s, key, mpn, mfr)).find_map(|s| s["lifecycle"].as_str().filter(|l| !l.is_empty())).map(lifecycle_of).unwrap_or("unknown")
}

/// A day's latest stock and price need not be the same sample. The supplier's older stock
/// changes have no prices. At the same time, prefer a direct supplier-code reading.
type Reading<'a> = ((u64, bool, &'a str), &'a Value);
#[derive(Default)]
struct Pool<'a> { qty: u64, lines: u64, stock: Option<Reading<'a>>, price: Option<Reading<'a>> }
impl<'a> Pool<'a> {
    fn record(slot: &mut Option<Reading<'a>>, key: &'a str, direct: bool, s: &'a Value) {
        let rank = (s["at"].as_u64().unwrap_or(0), direct, key);
        if slot.is_none_or(|(old, _)| rank > old) { *slot = Some((rank, s)) }
    }
}
/// The cost of one board and how many lines were in stock for `boards` boards each day.
/// The quantity break and stock check apply to the total across a code's populated lines.
pub fn bom_series(lines: &[(String, u64)], hist: &HashMap<String, Vec<Value>>, boards: u64) -> (Vec<(u64, f64)>, Vec<(u64, u64)>) {
    let mut days: Vec<u64> = hist.values().flatten().filter_map(|s| s["at"].as_u64()).map(|a| a / DAY * DAY).collect();
    days.sort(); days.dedup();
    let (mut cost, mut instock) = (vec![], vec![]);
    let resolved: Vec<_> = lines.iter().map(|(k, q)| (k, hist.get(k).map(Vec::as_slice).unwrap_or(&[]), *q)).collect();
    // a day counts once every line that has a price now had one by then: before that the sum would be some lines' only (the fab's
    // recorded stock changes reach back months for parts that ran low, but carry no price), and the graphs would climb for no reason
    let mut priced = 0usize;
    let mut all_priced_after = 0u64;
    for &(_, ss, _) in &resolved {
        let mut has_price = false;
        let mut first_at = u64::MAX;
        for s in ss {
            if !s["life_at"].is_u64() && s["price"].is_f64() {
                has_price = true;
                if let Some(a) = s["at"].as_u64() { first_at = first_at.min(a); }
            }
        }
        if has_price {
            if first_at == u64::MAX { return (cost, instock) }
            priced += 1;
            all_priced_after = all_priced_after.max(first_at);
        }
    }
    if priced == 0 { return (cost, instock) }
    let boards = boards.max(1);
    fn before<'a>(ss: &'a [Value], f: &str, end: u64) -> Option<&'a Value> {
        ss.iter().rev().find(|s| !s["life_at"].is_u64() && s["at"].as_u64().is_some_and(|a| a < end) && !s[f].is_null())
    }
    for d in days {
        let end = d.saturating_add(DAY);
        if end <= all_priced_after { continue }
        let mut pools = BTreeMap::<_, Pool>::new();
        for &(key, ss, q) in &resolved {
            // the stock that day (the fab's recorded changes count too), and the last price known by then (only Backplane's own readings have one)
            let Some(s) = before(ss, "stock", end).filter(|s| s["stock"].is_i64()) else { continue };
            // Pool only codes known on this day. A later catalogue match must not
            // retroactively change which parts competed for yesterday's stock.
            let id = parts::key_of(s["fab"].as_str().unwrap_or(""), "").unwrap_or_else(|| key.clone());
            let direct = key == &id;
            let pool = pools.entry(id).or_default();
            pool.qty = pool.qty.saturating_add(q);
            pool.lines += 1;
            Pool::record(&mut pool.stock, key, direct, s);
            // Only apply price samples matching the current stock reading's supplier code.
            let stock_fab = s["fab"].as_str().unwrap_or("").trim();
            if let Some(p) = ss.iter().rev().find(|p| {
                !p["life_at"].is_u64() && p["at"].as_u64().is_some_and(|a| a < end) && !p["price"].is_null() && {
                    let pf = p["fab"].as_str().unwrap_or("").trim();
                    stock_fab.is_empty() || pf.is_empty() || pf.eq_ignore_ascii_case(stock_fab)
                }
            }) { Pool::record(&mut pool.price, key, direct, p) }
        }
        if !pools.is_empty() {
            let (mut c, mut n) = (0.0, 0);
            for pool in pools.values() {
                let need = pool.qty.saturating_mul(boards);
                let Some((_, s)) = pool.stock else { continue };
                if s["missing"] == true { continue }
                if s["stock"].as_u64().is_some_and(|stock| stock >= need) { n += pool.lines }
                if let Some((_, p)) = pool.price {
                    let breaks: Vec<_> = p["breaks"].as_array().into_iter().flatten()
                        .filter_map(|b| Some((b[0].as_u64()?, b[1].as_f64()?))).collect();
                    if let Some(price) = parts::unit_price(&breaks, need).or_else(|| p["price"].as_f64()) { c += price * pool.qty as f64 }
                }
            }
            cost.push((d, (c * 10000.0).round() / 10000.0)); instock.push((d, n));
        }
    }
    (cost, instock)
}

/// The panel's data from the BOM's lines (as published: id, refs, mpn, key, qty) and each key's samples.
/// How much a part's lifecycle matters, by its reference's letters (0 first): ICs, crystals and modules (often single-source), then
/// connectors and switches, diodes and LEDs, inductors and ferrites, and the jellybean resistors and capacitors last.
pub fn risk(reference: &str) -> u8 {
    let p: String = reference.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_uppercase();
    match p.as_str() { "U" | "IC" | "Q" | "Y" | "X" | "M" | "MOD" | "ANT" | "AE" => 0, "J" | "P" | "CN" | "SW" | "S" | "BT" | "K" => 1, "D" | "LED" | "TVS" | "F" => 2, "L" | "FB" | "T" => 3, _ => 4 }
}
/// The parts list's order: EOL, NRND, out of stock, low, then the rest as the BOM has them.
pub fn order(p: &Value) -> u8 {
    match (p["lifecycle"].as_str(), p["stock_status"].as_str()) { (Some("eol"), _) => 0, (Some("nrnd"), _) => 1, (_, Some("out")) => 2, (_, Some("low")) => 3, _ => 4 }
}
pub fn data(lines: &[Value], hist: &HashMap<String, Vec<Value>>, boards: u64) -> Value {
    let mut counts: BTreeMap<&str, usize> = [("active", 0), ("nrnd", 0), ("eol", 0), ("unknown", 0)].into_iter().collect();
    let (mut ps, mut total, mut since, mut unchecked) = (vec![], 0usize, u64::MAX, 0usize);
    for l in lines {
        let Some(k) = super::bompanel::lifecycle_key(l) else { continue };
        let ss = hist.get(k).map(Vec::as_slice).unwrap_or(&[]);
        let mpn = l["mpn"].as_str().unwrap_or("");
        let mfr = super::bompanel::line_mfr(l);
        let life = last_life(ss, k, mpn, mfr); *counts.get_mut(life).unwrap() += 1;
        if life == "unknown" && !ss.iter().any(|s| s["life_at"].is_u64() && parthist::life_matches(s, k, mpn, mfr)) { unchecked += 1 }
        total += ss.len();
        if let Some(a) = ss.first().and_then(|s| s["at"].as_u64()) { since = since.min(a) }
        let last = ss.iter().rev().find(|s| s["stock"].is_i64());
        let current = if l["stock"].is_object() { Some(&l["stock"]) } else { last };
        ps.push(json!({"key": k, "id": l["id"], "refs": l["refs"], "mpn": if l["mpn"].as_str().map_or(true, str::is_empty) { last.map_or(json!(""), |s| s["model"].clone()) } else { l["mpn"].clone() },
            "lifecycle": life, "stock_status": l["stock"]["status"], "risk": risk(l["refs"][0].as_str().unwrap_or("")), "stock": current.map(|s| &s["stock"]), "price": current.map(|s| &s["price"]), "n": ss.len(),
            "first": ss.first().map_or(json!(null), |s| s["at"].clone()), "last": ss.last().map_or(json!(null), |s| s["at"].clone())}));
    }
    ps.sort_by_key(order);
    ps.truncate(MAX_PARTS);
    let keyed: Vec<(String, u64)> = lines.iter().filter_map(|l| Some((super::bompanel::lifecycle_key(l)?.to_string(), l["qty"].as_u64().unwrap_or(1)))).collect();
    let (cost, instock) = bom_series(&keyed, hist, boards);
    let bad = counts["eol"]; let n = bad + counts["nrnd"];
    json!({"badge": {"n": n, "tone": if bad > 0 { "bad" } else if n > 0 { "warn" } else { "" }}, "counts": counts, "unchecked": unchecked, "samples": total, "since": if since == u64::MAX { json!(null) } else { json!(since) },
        "parts": ps, "more": keyed.len().saturating_sub(ps.len()), "boards": boards.max(1), "bom": {"cost": cost, "instock": instock, "lines": keyed.len()}})
}

/// Publish the panel for a project from its BOM's published data (bompanel calls it after each BOM it publishes).
pub async fn publish(hub: &Arc<Hub>, pro: &str, bom: &Value, hist: &HashMap<String, Vec<Value>>) {
    let lines = bom["lines"].as_array().map(Vec::as_slice).unwrap_or_default();
    let boards = bom["boards"].as_u64().unwrap_or(1);
    mgmt::publish(hub, "life", pro, data(lines, hist, boards)).await;
    let mut new = false;
    let mut w = wanted().lock().unwrap();
    for l in lines {
        if let (Some(k), Some(m)) = (super::bompanel::lifecycle_key(l), l["mpn"].as_str().filter(|m| !m.trim().is_empty())) {
            let mfr = super::bompanel::line_mfr(l).to_string();
            let entry = (m.to_string(), mfr.clone());
            new |= w.insert(k.to_string(), entry.clone()).as_ref() != Some(&entry);
            dk_wanted().lock().unwrap().insert(k.to_string(), (m.to_string(), mfr, risk(l["refs"][0].as_str().unwrap_or(""))));
        }
    }
    drop(w);
    if new { wake().notify_one() }
}

pub struct LifePanel;
impl mgmt::Panel for LifePanel {
    fn id(&self) -> &'static str { "life" }
    fn label(&self) -> &'static str { "Lifecycle" }
    /// The BOM panel publishes this one with it (it has the lines): a project shown is the BOM's watch.
    fn watch(&self, _hub: &Arc<Hub>, _project: &str) {}
}

/// A new part is shown: its lifecycle need not wait for LIFE_IDLE.
fn wake() -> &'static tokio::sync::Notify { static W: OnceLock<tokio::sync::Notify> = OnceLock::new(); W.get_or_init(tokio::sync::Notify::new) }

/// A distributor's calls of a (UTC) day: at most `per_day`, whatever they answer. An outage waits, longer each time; anything else that
/// is no reading (a quota: the allowance is everyone's, so it is not tried again) ends the day.
struct Daily { per_day: usize, day: u64, calls: usize, fails: u32, next: u64 }
impl Daily {
    fn new(per_day: usize) -> Self { Daily { per_day, day: 0, calls: 0, fails: 0, next: 0 } }
    fn open(&mut self, now: u64) -> bool { if now / DAY != self.day { self.day = now / DAY; self.calls = 0; } self.calls < self.per_day && now >= self.next }
    fn stop(&mut self) { self.calls = self.per_day }
    fn failed(&mut self, e: &str, now: u64) {
        match outage(e) { Some(secs) => { self.next = now + secs.max((RETRY << self.fails.min(8)).min(RETRY_MAX)); self.fails += 1 } None => self.stop() }
    }
}
/// A call's error that is an outage on the way (no answer, no connection, the server's 5xx, its 429), not what the tool said: the seconds
/// the server asks to wait (0: it names none).
fn outage(e: &str) -> Option<u64> {
    if let Some(n) = crate::mcpx::health::retry_after(e) { return Some(n) }
    // curl's own errors: "(7) Failed to connect..."
    let curl = e.strip_prefix('(').and_then(|r| r.split_once(')')).is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (curl || e.starts_with("it answered HTTP 5") || e.starts_with("no answer")).then_some(0)
}
/// One call of a distributor's lookup.
async fn ask(tool: &str, args: Value) -> Result<Value, String> { crate::mcpx::health::call_tool(&parts::url(), tool, &args).await }

// Lifecycle readings ---------------------------------------------------------------------------------------------------

/// Parts (key -> MPN, manufacturer, risk) of the BOMs shown, for DigiKey's readings.
fn dk_wanted() -> &'static Mutex<HashMap<String, (String, String, u8)>> { static W: OnceLock<Mutex<HashMap<String, (String, String, u8)>>> = OnceLock::new(); W.get_or_init(Default::default) }
/// DigiKey's product status is read for a part once a month at most.
pub const DK_EVERY: u64 = 30 * DAY;
pub const DK_PER_DAY: usize = 30;
const DK_GAP: Duration = Duration::from_secs(300);
/// The next part DigiKey should be asked about: the most at risk (`risk`) with no DigiKey reading in DK_EVERY, by key for ties.
pub fn dk_next(home: &Path, wanted: &HashMap<String, (String, String, u8)>, now: u64) -> Option<(String, String, String)> {
    let mut v: Vec<(&String, &(String, String, u8))> = wanted.iter().collect();
    v.sort_by_key(|(k, (_, _, r))| (*r, (*k).clone()));
    v.into_iter().find(|(k, (m, mfr, _))| !parthist::read(home, k).iter().any(|s| s["source"] == "digikey" && parthist::life_matches(s, k, m, mfr)
        && s["life_at"].as_u64().map_or(false, |a| now.saturating_sub(a) < DK_EVERY))).map(|(k, (m, mfr, _))| (k.clone(), m.clone(), mfr.clone()))
}
/// Select the lifecycle text from distributor results matching `mpn` (and `mfr` when known).
/// If `mfr` is unknown and multiple manufacturers disagree on status, treat as ambiguous ("").
fn pick_lifecycle(rs: &[&Value], mpn: &str, mfr: &str, mpn_of: impl Fn(&Value) -> &str, status_of: impl Fn(&Value) -> &str) -> String {
    let matches: Vec<&Value> = rs.iter().copied().filter(|r| parts::same_mpn(mpn_of(r), mpn)).collect();
    let mfr = mfr.trim();
    let filtered: Vec<&Value> = if !mfr.is_empty() {
        matches.into_iter().filter(|r| r["manufacturer"].as_str().is_some_and(|rm| parts::same_maker(rm, mfr))).collect()
    } else {
        matches
    };
    let mut chosen: Option<&str> = None;
    for r in filtered {
        let w = status_of(r);
        if w.is_empty() { continue }
        match chosen {
            None => chosen = Some(w),
            Some(prev) if lifecycle_of(prev) != lifecycle_of(w) => return String::new(),
            _ => {}
        }
    }
    chosen.unwrap_or("").to_string()
}
/// DigiKey's answer: Some(words) for a reading ("" when it has the part but states no status, or has no such part), None for an answer
/// that is no reading (a quota, a limit, an outage: asked again later, and no more today).
pub fn dk_words(v: &Value, mpn: &str, mfr: &str) -> Option<String> {
    if let Some(e) = v["error"].as_str() { return e.to_ascii_lowercase().contains("not found").then(String::new) }
    let rs: Vec<&Value> = match v["results"].as_array() { Some(a) => a.iter().collect(), None => vec![v] };
    Some(pick_lifecycle(&rs, mpn, mfr,
        |r| r["mfr_part_number"].as_str().or(r["manufacturer_part_number"].as_str()).unwrap_or(""),
        |r| r["lifecycle"].as_str().or(r["product_status"].as_str()).unwrap_or("")))
}

/// Parts (key -> MPN, manufacturer) of the BOMs shown, for lifecycle readings.
fn wanted() -> &'static Mutex<HashMap<String, (String, String)>> { static W: OnceLock<Mutex<HashMap<String, (String, String)>>> = OnceLock::new(); W.get_or_init(Default::default) }
/// The most parts one Mouser call takes.
const LIFE_CALL: usize = 10;
/// Whether `n` due parts are worth one of the day's calls now: a full call is; a smaller one once in `every` seconds, so MPNs typed one
/// after another share calls.
fn worth(n: usize, last_small: u64, now: u64, every: u64) -> bool { n >= LIFE_CALL || (n > 0 && now.saturating_sub(last_small) >= every) }
/// The parts due a lifecycle reading: none in the last day, at most LIFE_CALL.
pub fn due(home: &Path, wanted: &HashMap<String, (String, String)>, now: u64) -> Vec<(String, String, String)> {
    let mut v: Vec<(String, String, String)> = wanted.iter().filter(|(k, (m, mfr))| !parthist::read(home, k).iter().rev().any(|s|
        parthist::life_matches(s, k, m, mfr) && s["life_at"].as_u64().map_or(false, |a| now.saturating_sub(a) < DAY))).map(|(k, (m, mfr))| (k.clone(), m.clone(), mfr.clone())).collect();
    v.sort(); v.truncate(LIFE_CALL); v
}
/// Whether a Mouser answer is one about the parts: not a bare text, nor an error without results (a quota, an outage). "Not found" is one.
pub fn answered(v: &Value) -> bool {
    if !v.is_object() { return false }
    v["results"].as_array().is_some_and(|r| !r.is_empty()) || v["error"].is_null() || v["error"].as_str().is_some_and(|e| e.to_ascii_lowercase().contains("not found"))
}
/// A Mouser answer's lifecycle for each asked part: (key, words) for those it matched (words "" when Mouser states none or manufacturers disagree).
pub fn readings(v: &Value, asked: &[(String, String, String)]) -> Vec<(String, String)> {
    let rs: Vec<&Value> = v["results"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    asked.iter().map(|(k, m, mfr)| (k.clone(), pick_lifecycle(&rs, m, mfr,
        |r| r["mfr_part_number"].as_str().unwrap_or(""),
        |r| r["lifecycle"].as_str().unwrap_or("")))).collect()
}

/// `mgmt.life.part {project, key}`: a part's samples.
pub fn part_samples(home: &Path, key: &str) -> Value {
    json!({"key": key, "samples": parthist::read(home, key).iter().map(|s| json!({"at": s["at"], "stock": s["stock"], "price": s["price"], "lifecycle": s["lifecycle"], "class": s["class"]})).collect::<Vec<_>>()})
}

static HUB: Mutex<Option<Weak<Hub>>> = Mutex::new(None);
pub fn start(hub: &Arc<Hub>) {
    *HUB.lock().unwrap() = Some(Arc::downgrade(hub));
    mgmt::register(Arc::new(LifePanel));
    hub.register_rpc(Arc::new(LifeRpc));
    if crate::copy::on() { return }
    dk_loop();
    tokio::spawn(async move {
        let mut daily = Daily::new(LIFE_PER_DAY);
        // BACKPLANE_PARTS_LIFE_GAP_S: the tests' wait between lifecycle readings
        let (gap, every) = std::env::var("BACKPLANE_PARTS_LIFE_GAP_S").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs).map_or((LIFE_GAP, LIFE_IDLE), |g| (g, g));
        let (mut idle, mut last_small) = (false, 0u64);
        loop {
            if idle { let _ = tokio::time::timeout(every, wake().notified()).await; }
            tokio::time::sleep(gap).await; idle = true;
            let Some(hub) = HUB.lock().unwrap().as_ref().and_then(Weak::upgrade) else { return };
            let now = super::ipc::now_s();
            if !daily.open(now) || hub.setting(crate::mcpx::svc::PCBPARTS_KEY).await.as_deref() == Some("off") { continue }
            let w = wanted().lock().unwrap().clone();
            let home = hub.cfg.home.clone();
            let asked = { let h = home.clone(); tokio::task::spawn_blocking(move || due(&h, &w, now)).await.unwrap_or_default() };
            if !worth(asked.len(), last_small, now, every.as_secs()) { continue }
            if asked.len() < LIFE_CALL { last_small = now }
            daily.calls += 1; idle = false;
            let q = asked.iter().map(|(_, m, _)| m.as_str()).collect::<Vec<_>>().join("|");
            match ask("mouser_get_part", json!({"part_number": q})).await {
                // an error said as an answer: nothing was checked, and no more today
                Ok(v) if !answered(&v) => daily.stop(),
                Ok(v) => {
                    daily.fails = 0;
                    let got = readings(&v, &asked);
                    for (k, mpn, mfr) in &asked {
                        let life = got.iter().find(|(g, _)| g == k).map(|(_, l)| l.clone()).unwrap_or_default();
                        // the reading goes on the part's latest stock sample's values, so the history stays one row a time
                        let last = parthist::read(&home, k).last().cloned().unwrap_or(json!({}));
                        let mut s = last.clone(); s["at"] = json!(now); s["life_at"] = json!(now); s["key"] = json!(k); s["lifecycle"] = json!(life); s["source"] = json!("mouser");
                        s["life_mpn"] = json!(mpn);
                        s["life_mfr"] = json!(mfr);
                        parthist::append(&home, k, &s);
                    }
                    parts::bump();
                }
                Err(e) => daily.failed(&e, now),
            }
        }
    });
}

/// DigiKey's slow schedule: one part every DK_GAP, at most DK_PER_DAY a day (the allowance is shared), the most at risk first.
fn dk_loop() {
    tokio::spawn(async move {
        let gap = std::env::var("BACKPLANE_PARTS_DK_GAP_S").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs).unwrap_or(DK_GAP);
        let mut daily = Daily::new(DK_PER_DAY);
        loop {
            tokio::time::sleep(gap).await;
            let Some(hub) = HUB.lock().unwrap().as_ref().and_then(Weak::upgrade) else { return };
            let now = super::ipc::now_s();
            if !daily.open(now) || hub.setting(crate::mcpx::svc::PCBPARTS_KEY).await.as_deref() == Some("off") { continue }
            let w = dk_wanted().lock().unwrap().clone(); let home = hub.cfg.home.clone();
            let Some((k, mpn, mfr)) = ({ let h = home.clone(); tokio::task::spawn_blocking(move || dk_next(&h, &w, now)).await.ok().flatten() }) else { continue };
            daily.calls += 1;
            match ask("digikey_get_part", json!({"product_number": mpn})).await {
                Ok(v) => match dk_words(&v, &mpn, &mfr) {
                    Some(words) => {
                        daily.fails = 0;
                        let mut s = parthist::read(&home, &k).into_iter().rev().find(|s| s["stock"].is_i64()).unwrap_or(json!({}));
                        s["at"] = json!(now); s["life_at"] = json!(now); s["key"] = json!(k); s["lifecycle"] = json!(words); s["source"] = json!("digikey");
                        s["life_mpn"] = json!(mpn);
                        s["life_mfr"] = json!(mfr);
                        parthist::append(&home, &k, &s); parts::bump();
                    }
                    // a quota or another failure said as an answer: no reading, and no more today
                    None => daily.stop(),
                },
                Err(e) => daily.failed(&e, now),
            }
        }
    });
}

pub struct LifeRpc;
impl crate::api::RpcHandler for LifeRpc {
    fn methods(&self) -> &'static [&'static str] { &["mgmt.life.part"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a crate::api::Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let key = p["key"].as_str().unwrap_or("");
            if !(key.starts_with("fab:") || key.starts_with("mpn:")) || key.len() > 120 { return vec![json!({"t":"reply","id":id,"ok":false,"error":"key: a part's fab:<number> or mpn:<number>"})] }
            let (home, k) = (hub.cfg.home.clone(), key.to_string());
            let v = tokio::task::spawn_blocking(move || part_samples(&home, &k)).await.unwrap_or(json!({}));
            vec![json!({"t":"reply","id":id,"ok":true,"result":v})]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn history_and_rows_use_the_same_catalogue_item_and_price_break() {
        let hist = HashMap::from([
            ("fab:C1".into(), vec![json!({"at":10,"price":0.20,"stock":0,"fab":"C1"})]),
            ("mpn:A".into(), vec![json!({"at":20,"price":0.15,"stock":100,"fab":"C1","breaks":[[1,0.15],[10,0.10]]})]),
        ]);
        let lines: Vec<_> = ["fab:C1","mpn:A"].iter().map(|k| json!({"key":k,"mpn":"A","qty":1,
            "stock":{"status":"in","stock":100,"model":"A","price":0.10}})).collect();
        let d = data(&lines, &hist, 5);
        assert_eq!(d["bom"]["cost"], json!([[0,0.20]]));
        assert_eq!(d["bom"]["instock"], json!([[0,2]]));
        for p in d["parts"].as_array().unwrap() { assert_eq!(p["stock"], 100); assert_eq!(p["price"], 0.10); }
    }
    #[test] fn history_pools_stock_when_the_alias_becomes_known() {
        let lines = vec![("mpn:A".into(), 2), ("fab:C1".into(), 1)];
        let hist = HashMap::from([
            ("mpn:A".into(), vec![json!({"at":1,"price":0.2,"stock":12}), json!({"at":DAY+1,"stock":12,"fab":"c1"})]),
            ("fab:C1".into(), vec![json!({"at":1,"price":0.2,"stock":12}), json!({"at":2*DAY,"stock":15})]),
        ]);
        let (cost, stock) = bom_series(&lines, &hist, 5);
        assert_eq!(stock, vec![(0,2), (DAY,0), (2*DAY,2)]);
        assert_eq!(cost, vec![(0,0.6), (DAY,0.6), (2*DAY,0.6)]);
    }
    /// The calls of `days` days, looked at each minute, when each one ends as `end` says.
    fn calls(days: u64, end: impl Fn(&mut Daily, u64)) -> Vec<u64> {
        let (mut d, mut out) = (Daily::new(LIFE_PER_DAY), vec![]);
        for now in (100 * DAY..(100 + days) * DAY).step_by(60) { if d.open(now) { d.calls += 1; out.push((now - 100 * DAY) / 60); end(&mut d, now) } }
        out
    }
    #[test] fn an_outage_is_tried_again_with_growing_waits_and_a_quota_is_not() {
        assert_eq!(calls(1, |_, _| {}).len(), 40, "never more than the day's allowance");
        let down = calls(1, |d, now| d.failed("it answered HTTP 500", now));
        assert_eq!(down[..6], [0, 5, 15, 35, 75, 135], "5, 10, 20, 40 minutes, then each hour"); assert!(down.len() <= 40, "{}", down.len());
        assert_eq!(calls(2, |d, now| d.failed("Daily quota reached, retry_after 60", now)), [0, 1440], "what the tool itself refuses waits for the next day");
        assert_eq!(calls(1, |d, now| d.failed("429 retry_after=7200", now))[..2], [0, 120], "the server's own wait when it is longer");
        for e in ["no answer in 45 s", "no answer to tools/call", "(7) Failed to connect to host", "it answered HTTP 503"] { assert_eq!(outage(e), Some(0), "{e}") }
        for e in ["", "the tool failed", "it answered HTTP 400", "HTTP 401: unauthorized", "(part) not valid", "Daily limit reached"] { assert_eq!(outage(e), None, "{e}") }
    }
    #[test] fn a_full_call_goes_at_once_and_parts_typed_one_by_one_share_calls() {
        assert!(worth(10, 100, 101, 60) && worth(1, 0, 101, 60) && !worth(9, 100, 159, 60) && worth(9, 100, 160, 60) && !worth(0, 0, 101, 60));
        // ten minutes of a new MPN every 15 s, looked at every 5 s
        let (mut due, mut last, mut calls) = (0, 0, 0);
        for now in (1000..1600).step_by(5) { if now % 15 == 10 { due += 1 } if worth(due, last, now, 60) { last = now; calls += 1; due = 0 } }
        assert_eq!(calls, 10, "one a minute, not one a part (40)");
    }
    #[test] fn an_error_without_results_checks_nothing() {
        for v in [json!({"error": "daily limit reached", "results": []}), json!({"error": "daily limit reached"}), json!({"error": {"code": 5}}), json!("daily limit reached"), Value::Null] { assert!(!answered(&v), "{v}") }
        for v in [json!({"results": []}), json!({"error": "Not found", "results": []}), json!({"error": "one part failed", "results": [{"mfr_part_number": "A"}]}), json!({"mfr_part_number": "A"})] { assert!(answered(&v), "{v}") }
    }
    #[test] fn lifecycle_readings_distinguish_manufacturers_for_shared_mpn() {
        let mouser = json!({"results": [
            {"mfr_part_number": "NE555DR", "manufacturer": "Texas Instruments", "lifecycle": "Active"},
            {"mfr_part_number": "NE555DR", "manufacturer": "TECH PUBLIC", "lifecycle": "Obsolete"},
        ]});
        let got = readings(&mouser, &[
            ("fab:C1".into(), "NE555DR".into(), "TI".into()),
            ("fab:C2".into(), "NE555DR".into(), "TECH PUBLIC".into()),
            ("fab:C3".into(), "NE555DR".into(), "ON Semi".into()),
            ("mpn:NE555DR".into(), "NE555DR".into(), String::new()),
        ]);
        assert_eq!(got, vec![
            ("fab:C1".into(), "Active".into()),
            ("fab:C2".into(), "Obsolete".into()),
            ("fab:C3".into(), String::new()),
            ("mpn:NE555DR".into(), String::new()),
        ]);
        assert_eq!(dk_words(&mouser, "NE555DR", "TI").as_deref(), Some("Active"));
        assert_eq!(dk_words(&mouser, "NE555DR", "TECH PUBLIC").as_deref(), Some("Obsolete"));
        assert_eq!(dk_words(&mouser, "NE555DR", "").as_deref(), Some(""));
        // History matching respects manufacturer identity.
        let s_ti = json!({"key":"fab:C1","life_at":10,"life_mpn":"NE555DR","life_mfr":"Texas Instruments","lifecycle":"Active"});
        assert!(parthist::life_matches(&s_ti, "fab:C1", "NE555DR", "TI"));
        assert!(!parthist::life_matches(&s_ti, "fab:C1", "NE555DR", "TECH PUBLIC"));
    }
    #[test] fn history_does_not_apply_old_suppliers_price_to_new_supplier_or_count_life_prices() {
        let lines = vec![("mpn:A".into(), 1)];
        let hist = HashMap::from([
            ("mpn:A".into(), vec![
                json!({"at":1, "fab":"C10", "stock":100, "price":0.25}),
                json!({"at":DAY+1, "fab":"C20", "stock":100}),
            ]),
        ]);
        let (cost, _) = bom_series(&lines, &hist, 1);
        assert_eq!(cost, vec![(0, 0.25), (DAY, 0.0)]);
        // A lifecycle-only sample carrying a copied price must not make the series think a part is priced.
        let life_only = HashMap::from([
            ("mpn:A".into(), vec![json!({"at":10, "life_at":10, "stock":100, "price":0.5})]),
        ]);
        assert_eq!(bom_series(&lines, &life_only, 1), (vec![], vec![]));
    }
}
