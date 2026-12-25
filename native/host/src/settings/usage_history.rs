//! Usage over time: what each account had used of each limit window, and the tokens and turns of each provider, over the last [`KEEP_S`] (nine days), and
//! the charts of it that Settings › Accounts draws on the desktop, in the browser and on the phones.
//!
//! Kept beside the log in `<home>/usage-history.json`, not in it: a reading every five minutes of every account is not something a restart needs to replay.
//! A reading equal to the last one only lengthens it ([`Run`]), so a quiet account costs one entry; [`MAX_RUNS`], [`MAX_BUCKETS`] and nine days bound the rest.
//! Nothing in the file says whose account it is: an account is a hash of its provider, email and organization ([`hist_key`]).
//!
//! Every point drawn is a reading a provider gave, or a count of turns the hub ran. A stretch with no readings (the hub was off) is a gap, a reset ends the line,
//! and what has not happened yet is `proj`, which a client draws dashed. A new install fills the file once from the readings the log's hot part still holds
//! ([`backfill`]): those are real past readings too.
//!
//! The clients hold no rule: which windows go together, the colour slot of each line, the ticks, the curve's slopes ([`slopes`]), the pace and its words all
//! come from here ([`view`]); docs/PHONE-DATA.md "Usage over time" has the wire shape.
use crate::{api::Observer, hub::Hub};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::{Arc, Mutex}};

/// How far back readings are kept: the longest chart (7 days) and what its first point needs.
pub const KEEP_S: u64 = 9 * 86_400;
/// Two readings further apart than this have a gap between them (they are taken every five minutes).
pub const GAP_S: u64 = 20 * 60;
/// Tokens and turns are counted in quarters of an hour.
pub const BUCKET_S: u64 = 900;
const MAX_RUNS: usize = 3000;
const MAX_BUCKETS: usize = (KEEP_S / BUCKET_S) as usize + 2;
const MAX_LINES: usize = 160;
/// The clients' line colours (`--series-1`..): one more account than that is drawn in the neutral one, told apart by its name.
pub const SLOTS: u8 = 6;
pub const NEUTRAL: u8 = 255;
/// A rising line has a point at least this many times over a chart's range.
const POINTS: u64 = 36;
/// The file is written at most this often: a hub that is killed loses less than [`GAP_S`], so its line goes on.
const SAVE_EVERY_S: u64 = 900;

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn r1(x: f64) -> f64 { (x * 10.0).round() / 10.0 }
fn r3(x: f64) -> f64 { (x * 1000.0).round() / 1000.0 }

/// Readings that said the same from `t0` to `t1`, with no gap between them: `u` the share used in permille, `r` when the window resets (0: not said).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run(pub u64, pub u64, pub u16, pub u64);
impl Run {
    fn t0(&self) -> u64 { self.0 }
    fn t1(&self) -> u64 { self.1 }
    fn pct(&self) -> f64 { self.2 as f64 / 10.0 }
    fn reset(&self) -> u64 { self.3 }
}
/// A quarter hour of a provider: its start, tokens, turns.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bucket(pub u64, pub u64, pub u32);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    pub v: u32,
    /// `<account>/<window>` -> its readings, oldest first
    pub lines: BTreeMap<String, Vec<Run>>,
    /// `<account>|<model family>` -> its colour slot, given once and kept, so a colour never moves to another account while its history is here
    pub slots: BTreeMap<String, u8>,
    /// provider -> its quarter hours with a turn in them
    pub tokens: BTreeMap<String, Vec<Bucket>>,
    /// since when turns are counted (0: not yet): before it the chart says nothing, not zero
    pub counted: u64,
}

/// The account of a people entry's login, as the history names it: `<provider>:` and a hash of the email (`entry` when it is one) with `.<hash>` of the
/// organization when it is known; `<provider>:<entry>` for a login that has no email.
pub fn hist_key(provider: &str, entry: &str, org: &str) -> String {
    let h = |parts: &[&str], n: usize| { use sha2::{Digest, Sha256}; hex::encode(Sha256::digest(parts.join("\n").as_bytes()))[..n].to_string() };
    if !entry.contains('@') { return format!("{provider}:{}", entry.replace(['/', '|'], "_")) }
    let who = format!("{provider}:{}", h(&["backplane usage", provider, &entry.to_lowercase()], 16));
    if org.is_empty() { who } else { format!("{who}.{}", h(&["org", &org.to_lowercase()], 8)) }
}
/// A window's length in minutes (0: not said).
pub fn minutes_of(w: &Value) -> u64 {
    let n = |k: &str| w[k].as_f64().filter(|m| *m > 0.0).map(|m| m.round() as u64);
    n("window_minutes").or_else(|| n("duration_minutes")).unwrap_or_else(|| match s(w, "scope") { x if x.starts_with("five_hour") => 300, x if x.starts_with("seven_day") => 10_080, "day" => 1440, "month" => 43_200, _ => 0 })
}
/// What a window is of within its account: "" the whole account's, else the model or family it binds ("opus", "gemini"). Codex names both its windows by one
/// limit id, so the length is always part of a window's own key ([`window_key`]).
pub fn family_of(w: &Value) -> String {
    let scope = s(w, "scope");
    let f = scope.strip_prefix("five_hour").or_else(|| scope.strip_prefix("seven_day")).or_else(|| scope.strip_prefix("day_")).or_else(|| scope.strip_prefix("month_"));
    let f = match f { Some(x) => x.trim_start_matches('_'), None if matches!(scope, "shared" | "codex" | "day" | "month" | "period" | "") => "", None => scope };
    f.to_lowercase().replace(['/', '|'], "_").chars().take(48).collect()
}
pub fn window_key(w: &Value) -> String { let (m, f) = (minutes_of(w), family_of(w)); if f.is_empty() { m.to_string() } else { format!("{m}.{f}") } }

/// Whether `n` is of a new window after `p`: the reset passed, or it moved on and the share fell, or the share fell too far to be the same window's.
fn renewed(p: &Run, n: &Run) -> bool {
    (p.3 > 0 && n.0 >= p.3) || (p.3 > 0 && n.3 > p.3 + 600 && n.2 < p.2) || n.2 + 50 < p.2
}

impl History {
    /// The name this history has the account under: an account first read without its organization keeps one line when the organization becomes known, and the
    /// other way round when only one organization of that email is here.
    fn known_as(&self, hist: &str) -> String {
        let has = |k: &str| self.slots.keys().any(|x| x.split('|').next() == Some(k));
        if has(hist) { return hist.to_string() }
        if hist.contains('.') { return hist.to_string() }
        let p = format!("{hist}.");
        let with: BTreeSet<&str> = self.slots.keys().filter_map(|k| k.split('|').next()).filter(|k| k.starts_with(&p)).collect();
        if with.len() == 1 { with.into_iter().next().unwrap().to_string() } else { hist.to_string() }
    }
    /// `hist` with its organization takes over the lines kept under the same email without one.
    fn adopt(&mut self, hist: &str) {
        let Some((bare, _)) = hist.split_once('.') else { return };
        if self.slots.keys().any(|k| k.split('|').next() == Some(hist)) { return }
        for k in self.slots.keys().filter(|k| k.split('|').next() == Some(bare)).cloned().collect::<Vec<_>>() { if let Some(v) = self.slots.remove(&k) { self.slots.insert(k.replacen(bare, hist, 1), v); } }
        for k in self.lines.keys().filter(|k| k.split('/').next() == Some(bare)).cloned().collect::<Vec<_>>() { if let Some(v) = self.lines.remove(&k) { self.lines.insert(k.replacen(bare, hist, 1), v); } }
    }
    fn slot(&mut self, key: &str) -> u8 {
        if let Some(n) = self.slots.get(key) { return *n }
        // a provider first seen by its turns alone keeps its colour when its account is read
        let turns = format!("{}:turns|", key.split(':').next().unwrap_or(""));
        if let Some(n) = self.slots.remove(&turns) { self.slots.insert(key.into(), n); return n }
        let n = (0..SLOTS).find(|n| !self.slots.values().any(|x| x == n)).unwrap_or(NEUTRAL);
        self.slots.insert(key.into(), n); n
    }
    /// One reading of one window. True when it said something new.
    fn put(&mut self, key: String, at: u64, pct: f64, reset: u64) -> bool {
        if self.lines.len() >= MAX_LINES && !self.lines.contains_key(&key) { return false }
        let line = self.lines.entry(key).or_default();
        let n = Run(at, at, (pct.clamp(0.0, 100.0) * 10.0).round() as u16, reset);
        match line.last_mut() {
            Some(l) if at <= l.1 => return false,
            // the same reading again, taken soon enough after it: it held over the time between (a window nothing was used of moves its reset with every look)
            Some(l) if l.2 == n.2 && at - l.1 <= GAP_S && !(l.3 > 0 && at >= l.3) => { l.1 = at; l.3 = reset; }
            _ => line.push(n),
        }
        if line.len() > MAX_RUNS { let d = line.len() - MAX_RUNS; line.drain(..d); }
        true
    }
    /// Every login's reading in the accounts by person (accounts_people.rs `people`: each login's `hist` and `at`, each bar's `window`, `used` and `resets_at`).
    pub fn note(&mut self, people: &[Value]) -> bool {
        let mut new = false;
        for l in people.iter().flat_map(|e| e["logins"].as_array().into_iter().flatten()) {
            let (hist, at) = (s(l, "hist"), l["at"].as_u64().unwrap_or(0));
            if hist.is_empty() || at == 0 { continue }
            self.adopt(hist);
            let hist = self.known_as(hist);
            let bars: Vec<&Value> = l["bars"].as_array().into_iter().flatten().filter(|b| !s(b, "window").is_empty()).collect();
            for b in &bars {
                let Some(u) = b["used"].as_f64() else { continue };
                let w = s(b, "window");
                if leads(w, &bars) { let f = w.split_once('.').map_or("", |x| x.1); self.slot(&format!("{hist}|{f}")); }
                new |= self.put(format!("{hist}/{w}"), at, u, b["resets_at"].as_u64().unwrap_or(0));
            }
        }
        new
    }
    /// A turn's tokens (`TurnUsage`): in, cached, out.
    pub fn count(&mut self, e: &Value) -> bool {
        let (pv, at) = (s(e, "provider"), e["at"].as_u64().unwrap_or(0));
        let n: u64 = ["input", "cread", "cwrite", "output"].iter().map(|k| e[*k].as_u64().unwrap_or(0)).sum();
        // an old Antigravity turn's numbers are its conversation's so far, not the turn's (state/fam.rs `turn_usage`)
        if pv.is_empty() || at == 0 || (pv == "antigravity" && s(e, "basis").is_empty() && s(e, "key").starts_with("t:")) { return false }
        if self.counted == 0 || at < self.counted { self.counted = at }
        if !self.slots.keys().any(|k| k.split(':').next() == Some(pv)) { self.slot(&format!("{pv}:turns|")); }
        let (t, line) = (at - at % BUCKET_S, self.tokens.entry(pv.into()).or_default());
        match line.binary_search_by_key(&t, |b| b.0) {
            Ok(i) => { line[i].1 = line[i].1.saturating_add(n); line[i].2 += 1 }
            Err(i) => line.insert(i, Bucket(t, n, 1)),
        }
        if line.len() > MAX_BUCKETS { let d = line.len() - MAX_BUCKETS; line.drain(..d); }
        true
    }
    /// What is older than [`KEEP_S`] goes, and the colour of an account with nothing left is free again.
    pub fn trim(&mut self, now: u64) {
        let from = now.saturating_sub(KEEP_S);
        for l in self.lines.values_mut() { l.retain(|r| r.t1() >= from) }
        self.lines.retain(|_, l| !l.is_empty());
        for b in self.tokens.values_mut() { b.retain(|b| b.0 >= from) }
        self.tokens.retain(|_, b| !b.is_empty());
        let here: BTreeSet<String> = self.lines.keys().filter_map(|k| k.split('/').next().map(str::to_string)).collect();
        self.slots.retain(|k, _| k.split('|').next().is_some_and(|a| here.contains(a)) || k.split(':').next().is_some_and(|p| k.ends_with(":turns|") && self.tokens.contains_key(p)));
        if self.counted > 0 { self.counted = self.counted.max(from) }
    }
}

/// Whether a window is one of its account's own lines: the whole account's, or each family's where the account has no window of that length for all of it
/// (Antigravity's "Gemini" and "Claude and GPT"). A model's extra limit beside it (Opus weekly) is drawn lighter, in the account's colour, and off at first.
fn leads(window: &str, bars: &[&Value]) -> bool {
    let (m, f) = window.split_once('.').unwrap_or((window, ""));
    f.is_empty() || !bars.iter().any(|b| s(b, "window") == m)
}

// ---- the curve ----

/// The slope at each point of the monotone cubic through them (Fritsch and Carlson), in y per hour: the curve passes every reading, never overshoots one, and is
/// flat where the readings are. A client draws point i to i+1 as the Bézier whose handles are a third of the way along x, on these slopes.
pub fn slopes(p: &[(f64, f64)]) -> Vec<f64> {
    let n = p.len();
    if n < 2 { return vec![0.0; n] }
    let d: Vec<f64> = p.windows(2).map(|w| { let h = (w[1].0 - w[0].0) / 3600.0; if h > 0.0 { (w[1].1 - w[0].1) / h } else { 0.0 } }).collect();
    let mut m: Vec<f64> = (0..n).map(|i| if i == 0 { d[0] } else if i == n - 1 { d[n - 2] } else if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 }).collect();
    for i in 0..n - 1 {
        if d[i] == 0.0 { m[i] = 0.0; m[i + 1] = 0.0; continue }
        let (a, b) = (m[i] / d[i], m[i + 1] / d[i]);
        let q = a * a + b * b;
        if q > 9.0 { let t = 3.0 / q.sqrt(); m[i] = t * a * d[i]; m[i + 1] = t * b * d[i]; }
    }
    m
}

// ---- time in the person's zone ----

/// The zone's offset from UTC at `t`, in seconds east.
fn offset(zone: &str, t: u64) -> i64 {
    let tm = crate::plat::time::local_tm(zone, t);
    let (y, m, d) = (tm.tm_year as i64 + 1900, tm.tm_mon as i64 + 1, tm.tm_mday as i64);
    let y = if m <= 2 { y - 1 } else { y }; let era = y.div_euclid(400); let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    days * 86_400 + tm.tm_hour as i64 * 3600 + tm.tm_min as i64 * 60 - (t - t % 60) as i64
}
/// `[[from, offset]]` over a range: one entry, or two when the clocks change in it.
fn offsets(zone: &str, a: u64, b: u64) -> Vec<(u64, i64)> {
    let (x, y) = (offset(zone, a), offset(zone, b));
    if x == y { return vec![(a, x)] }
    let (mut lo, mut hi) = (a, b);
    while hi - lo > 60 { let m = lo + (hi - lo) / 2; if offset(zone, m) == x { lo = m } else { hi = m } }
    vec![(a, x), (hi - hi % 60, y)]
}
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// The time axis: `[at, words]` on whole hours of the person's clock, `step` hours apart; a day's first tick names the day.
fn ticks(zone: &str, from: u64, to: u64) -> Vec<(u64, String)> {
    let hours = (to - from) / 3600;
    let step: u64 = match hours { 0..=8 => 1, 9..=14 => 2, 15..=40 => 4, 41..=72 => 12, _ => 24 };
    let mut out = vec![]; let mut t = from.div_ceil(3600) * 3600;
    // a zone with a half-hour offset has its whole hours between UTC's
    let part = offset(zone, t).rem_euclid(3600) as u64; if part > 0 { t = (t + 3600 - part).max(from) }
    while t <= to {
        let tm = crate::plat::time::local_tm(zone, t);
        if tm.tm_hour as u64 % step == 0 && tm.tm_min == 0 {
            out.push((t, if tm.tm_hour == 0 { format!("{} {}", MONTHS[tm.tm_mon.clamp(0, 11) as usize], tm.tm_mday) } else { format!("{:02}:00", tm.tm_hour) }));
        }
        t += 3600;
    }
    out
}

// ---- words ----

/// "2d 3h", "4h 5m", "12m".
fn span(sec: u64) -> String { let m = sec.div_ceil(60).max(1); if m >= 1440 { format!("{}d {}h", m / 1440, m % 1440 / 60) } else if m >= 60 { format!("{}h {}m", m / 60, m % 60) } else { format!("{m}m") } }
fn window_word(minutes: u64) -> String {
    match minutes { 0 => "Billing period".into(), 300 => "5-hour".into(), 1440 => "Daily".into(), 10_080 => "Weekly".into(), 40_000..=45_000 => "Monthly".into(), m if m % 1440 == 0 => format!("{}-day", m / 1440), m if m % 60 == 0 => format!("{}-hour", m / 60), m => format!("{m}-minute") }
}
/// 1234567 -> "1.2M".
fn human(n: f64) -> String { if n >= 1e9 { format!("{}B", r1(n / 1e9)) } else if n >= 1e6 { format!("{}M", r1(n / 1e6)) } else if n >= 1e3 { format!("{}k", r1(n / 1e3)) } else { format!("{}", n.round()) } }

// ---- the charts ----

/// The time ranges a client offers: id and length.
pub const FRAMES: &[(&str, u64)] = &[("5h", 5 * 3600), ("24h", 86_400), ("7d", 7 * 86_400)];
fn frame_of(id: &str) -> (&'static str, u64) { FRAMES.iter().find(|f| f.0 == id).copied().unwrap_or(FRAMES[1]) }

/// How fast a window fills now, in percent an hour: over the last hour of it (a day for a long one), or since it opened while there is less than that to go by.
fn rate_of(cycle: &[Run], minutes: u64) -> Option<f64> {
    let l = cycle.last()?; let at = l.t1();
    let (back, least) = if minutes > 0 && minutes <= 1440 { (3600, 900) } else { (86_400, 7200) };
    let since = at.saturating_sub(back).max(cycle[0].t0());
    if at - since >= least {
        let was = cycle.iter().take_while(|r| r.t0() <= since).last().unwrap_or(&cycle[0]).pct();
        return Some(((l.pct() - was) / ((at - since) as f64 / 3600.0)).max(0.0))
    }
    let opened = l.reset().checked_sub(minutes * 60).filter(|_| minutes > 0 && l.reset() > at)?;
    (at >= opened + 600).then(|| l.pct() / ((at - opened) as f64 / 3600.0))
}
/// The runs of the window that is open now: from the last reset on.
fn cycle_of(line: &[Run]) -> &[Run] { let i = (1..line.len()).rev().find(|i| renewed(&line[i - 1], &line[*i])).unwrap_or(0); &line[i..] }

/// The readings that say something: accounts are read in whole percent, so one within a percent of the straight way between its neighbours is only its rounding, and a
/// curve through every one of them trembles. Corners and jumps stay where they were read, and a rising line keeps a reading at least every `every` seconds.
fn telling(p: &[(u64, f64, f64)], every: u64) -> Vec<(u64, f64, f64)> {
    let mut keep = vec![false; p.len()]; let mut todo = vec![(0, p.len().saturating_sub(1))];
    if let Some(b) = p.len().checked_sub(1) { keep[0] = true; keep[b] = true }
    while let Some((a, b)) = todo.pop() {
        if b <= a + 1 { continue }
        let (p0, p1) = (p[a], p[b]); let long = (p1.0 - p0.0).max(1) as f64;
        let off = |i: usize| (p[i].1 - p0.1 - (p1.1 - p0.1) * (p[i].0 - p0.0) as f64 / long).abs();
        let far = (a + 1..b).max_by(|i, j| off(*i).total_cmp(&off(*j))).unwrap_or(a + 1);
        let at = if off(far) > 1.0 { far } else if p1.0 - p0.0 > every && p1.1 != p0.1 { let mid = (p0.0 + p1.0) / 2; (a + 1..b).min_by_key(|i| p[*i].0.abs_diff(mid)).unwrap_or(far) } else { continue };
        keep[at] = true; todo.push((a, at)); todo.push((at, b));
    }
    p.iter().zip(keep).filter(|x| x.1).map(|x| *x.0).collect()
}
/// Points as the wire has them: `[seconds after from, y, slope an hour, d]`, only the [`telling`] ones.
fn points(p: &[(u64, f64, f64)], from: u64, len: u64) -> Vec<Value> {
    let keep = telling(p, (len / POINTS).max(1));
    let m = slopes(&keep.iter().map(|x| (x.0 as f64, x.1)).collect::<Vec<_>>());
    keep.iter().zip(m).map(|(x, m)| json!([x.0 - from, r1(x.1), r3(m), r1(x.2)])).collect()
}

/// A stretch of a line that ran to `reset`, in two where it began before that window was open (`long` seconds before its reset): what was read while nothing was used is
/// of no window, so it has no reset. The two meet in one point, and the line goes on over it.
fn idle(p: Vec<(u64, f64, f64)>, reset: u64, long: u64) -> Vec<(Vec<(u64, f64, f64)>, u64)> {
    let opened = if long > 0 { reset.saturating_sub(long) } else { 0 };
    let Some(i) = p.iter().position(|x| x.0 + 600 >= opened) else { return if p.is_empty() { vec![] } else { vec![(p, 0)] } };
    if i == 0 { return vec![(p, reset)] }
    let (a, b) = (p[i - 1], p[i]);
    if a.1 == b.1 && a.0 < opened && opened < b.0 {
        let at = (opened, b.1, b.2);
        return vec![(p[..i].iter().copied().chain([at]).collect(), 0), ([at].into_iter().chain(p[i..].iter().copied()).collect(), reset)]
    }
    if i == 1 { return vec![(p, reset)] }
    vec![(p[..i].to_vec(), 0), (p[i - 1..].to_vec(), reset)]
}

/// One window's line over `from..now`: its stretches (`segs`, each with the reset it ran to), and the resets between them.
fn draw(line: &[Run], minutes: u64, from: u64, now: u64) -> (Vec<Value>, Vec<u64>) {
    let len = (now - from).max(1);
    // a reading that held a moment is one point; one that held long is its two ends, so the curve is flat between them
    let hold = (len / 60).max(BUCKET_S);
    let back: u64 = if minutes > 0 && minutes <= 1440 { 3600 } else { 86_400 };
    let (mut segs, mut resets, mut cur): (Vec<Value>, Vec<u64>, Vec<(u64, f64, f64)>) = (vec![], vec![], vec![]);
    let mut opened = 0; // the index the open window's readings start at
    let was = |i: usize, opened: usize, t: u64| { let r = &line[opened..=i]; r.iter().take_while(|r| r.t0() <= t).last().unwrap_or(&r[0]).pct() };
    let flush = |cur: &mut Vec<(u64, f64, f64)>, segs: &mut Vec<Value>, reset: u64| {
        for (p, reset) in idle(std::mem::take(cur), reset, minutes * 60) { segs.push(json!({"reset":reset,"pts":points(&p, from, len)})) }
    };
    for i in 0..line.len() {
        let r = line[i];
        if i > 0 {
            let p = line[i - 1];
            if renewed(&p, &r) {
                flush(&mut cur, &mut segs, p.reset());
                let at = if p.reset() >= p.t1() && p.reset() <= r.t0() { p.reset() } else { r.t0() };
                if at >= from { resets.push(at) }
                opened = i;
            } else if r.t0() - p.t1() > GAP_S { flush(&mut cur, &mut segs, p.reset()); }
        }
        if r.t1() < from || r.t0() > now { continue }
        let (a, b) = (r.t0().max(from), r.t1().min(now));
        let up = |t: u64| r.pct() - was(i, opened, t.saturating_sub(back));
        cur.push((a, r.pct(), up(a)));
        let ends = i + 1 == line.len() || renewed(&r, &line[i + 1]) || line[i + 1].t0() - r.t1() > GAP_S;
        if b > a && (b - a > hold || ends) { cur.push((b, r.pct(), up(b))) }
    }
    flush(&mut cur, &mut segs, line.last().map_or(0, Run::reset));
    (segs, resets)
}

/// The part of a projection up to `to`, where the chart ends.
fn cut(p: Vec<(u64, f64)>, to: u64) -> Vec<Value> {
    let mut out = vec![];
    for i in 0..p.len() {
        if p[i].0 <= to { out.push(json!([p[i].0, r1(p[i].1)])); continue }
        if i > 0 { let (a, b) = (p[i - 1], p[i]); out.push(json!([to, r1(a.1 + (b.1 - a.1) * (to - a.0) as f64 / (b.0 - a.0) as f64)])) }
        break
    }
    out
}

struct Group { minutes: u64, ahead: u64, series: Vec<Value>, proj: Vec<Vec<(u64, f64)>> }

/// The charts for one time range: `{now, frame, frames, tz, groups:[{id, label, unit, max, yticks, from, to, xticks, series}], hint}`. A group is a window length
/// ("5-hour", "Weekly") with every account that has one, or the tokens of each provider. `people`: accounts_people.rs, as of `now`.
pub fn view(h: &History, people: &[Value], zone: &str, now: u64, frame: &str) -> Value {
    let (frame, len) = frame_of(frame);
    let from = now - len;
    let mut groups: Vec<Group> = vec![];
    let mut drawn: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut oldest = now;
    for e in people { for l in e["logins"].as_array().into_iter().flatten() {
        let raw = s(l, "hist"); if raw.is_empty() { continue }
        let hist = h.known_as(raw);
        let bars: Vec<&Value> = l["bars"].as_array().into_iter().flatten().filter(|b| !s(b, "window").is_empty()).collect();
        for b in &bars {
            let (w, Some(used)) = (s(b, "window"), b["used"].as_f64()) else { continue };
            let (m, f) = w.split_once('.').unwrap_or((w, "")); let minutes: u64 = m.parse().unwrap_or(0);
            let id = format!("{raw}/{w}");
            // the same account signed in twice (a CLI login and a sync token of it) is one line
            if let Some((g, i)) = drawn.get(&format!("{hist}/{w}")) { if let Some(ids) = groups[*g].series[*i]["ids"].as_array_mut() { if !ids.contains(&json!(id)) { ids.push(json!(id)) } } continue }
            let reset = b["resets_at"].as_u64().filter(|r| *r > now).unwrap_or(0);
            let mut line = h.lines.get(&format!("{hist}/{w}")).cloned().unwrap_or_default();
            // the reading on the card is on the chart too, whatever the file has
            let at = l["at"].as_u64().filter(|a| *a > 0 && *a <= now).unwrap_or(0);
            if at > 0 && line.last().map_or(true, |r| at > r.t1()) { line.push(Run(at, at, (used * 10.0).round() as u16, reset)) }
            if let Some(r) = line.first() { oldest = oldest.min(r.t0()) }
            let (segs, resets) = draw(&line, minutes, from, now);
            let cycle = cycle_of(&line);
            let live = cycle.last().copied().filter(|r| r.reset() == 0 || r.reset() > now);
            let out = l["out"] == true || used >= 100.0;
            let rate = live.and_then(|_| rate_of(cycle, minutes));
            let short = minutes > 0 && minutes <= 1440;
            let (mut proj, mut note, mut runs_out) = (vec![], String::new(), 0u64);
            if let (Some(r), Some(v)) = (live.filter(|r| r.reset() > r.t1()), rate.filter(|_| !out)) {
                let (at, end) = (r.t1(), r.reset());
                let hits = if v > 0.0 { at as f64 + (100.0 - r.pct()) / v * 3600.0 } else { f64::INFINITY };
                if hits < end as f64 {
                    runs_out = (hits as u64).max(now);
                    proj = vec![(at, r.pct()), (runs_out, 100.0), (end, 100.0)];
                    note = format!("Runs out {}, {} before the reset", crate::agents::rules::when(zone, runs_out, now), span(end - runs_out));
                } else {
                    let last = r.pct() + v * (end - at) as f64 / 3600.0;
                    proj = vec![(at, r.pct()), (end, last)];
                    note = format!("On pace for {}% at the reset", last.round() as u64);
                }
            } else if out && reset > 0 { note = format!("Out until {}", crate::agents::rules::when(zone, reset, now)) }
            let pace = rate.filter(|_| !out).map(|v| if short { (v, "h") } else { (v * 24.0, "day") });
            let tone = match s(b, "tone") { "ok" if runs_out > 0 => "warn", t => t };
            let lead = leads(w, &bars);
            let slot = h.slots.get(&format!("{hist}|{}", if lead { f } else { "" })).copied().unwrap_or(NEUTRAL);
            let who = if s(e, "title") == s(l, "title") { "" } else { s(e, "title") };
            let one = json!({"id":id,"ids":[id],"provider":l["provider"],"name":l["title"],"who":who,"window":b["name"],"slot":slot,"main":lead,"used":used,"text":format!("{}%", used.round() as u64),"tone":tone,"at":at,
                "reset":reset,"resets":if reset > 0 { format!("resets in {}", span(reset - now)) } else { String::new() },
                "pace":pace.map_or(String::new(), |(v, u)| if v < 0.05 { "steady".to_string() } else { format!("+{}%/{u}", if v < 10.0 { r1(v).to_string() } else { v.round().to_string() }) }),
                "note":note,"out_at":runs_out,"segs":segs,"resets_at":resets,"proj":[]});
            let g = match groups.iter().position(|g| g.minutes == minutes) { Some(g) => g, None => { groups.push(Group { minutes, ahead: 0, series: vec![], proj: vec![] }); groups.len() - 1 } };
            if reset > 0 && lead { groups[g].ahead = groups[g].ahead.max(reset - now) }
            groups[g].series.push(one); groups[g].proj.push(proj);
            drawn.insert(format!("{hist}/{w}"), (g, groups[g].series.len() - 1));
        }
    } }
    // shortest window first; one with no length said (a billing period) last
    groups.sort_by_key(|g| if g.minutes == 0 { u64::MAX } else { g.minutes });
    let mut out: Vec<Value> = groups.into_iter().map(|mut g| {
        // room ahead of now for the way to the next reset, never over two fifths of the time behind it
        let to = now + g.ahead.clamp(len * 6 / 100, len * 2 / 5);
        for (x, p) in g.series.iter_mut().zip(g.proj) { x["proj"] = json!(cut(p, to)) }
        json!({"id":g.minutes.to_string(),"label":window_word(g.minutes),"unit":"%","max":100,"yticks":[[0, "0%"], [25, "25%"], [50, "50%"], [75, "75%"], [100, "100%"]],
            "from":from,"to":to,"xticks":ticks(zone, from, to),"series":g.series})
    }).collect();
    if let Some(t) = tokens(h, people, zone, now, frame, len) { out.push(t) }
    // the first hours of a new install say why the line is short, and nothing is drawn that was not read
    let hint = if !out.is_empty() && now - oldest < 1800 { "Usage is read every 5 minutes. The line grows from here." } else { "" };
    json!({"now":now,"frame":frame,"frames":FRAMES.iter().map(|f| f.0).collect::<Vec<_>>(),"tz":offsets(zone, from, now + len),"groups":out,"hint":hint})
}

/// The tokens and turns of each provider, in even steps over the range; the step still running is `proj` (dashed), as it is not over.
fn tokens(h: &History, people: &[Value], zone: &str, now: u64, frame: &str, len: u64) -> Option<Value> {
    let step: u64 = match frame { "5h" => 900, "24h" => 3600, _ => 6 * 3600 };
    let from = now - len;
    // whole steps of the person's clock, so "14:00" is where the hour starts
    let off = offset(zone, now); let floor = |t: u64| { let l = t as i64 + off; (l - l.rem_euclid(step as i64) - off) as u64 };
    let start = floor(from.max(h.counted)); let start = if start + step / 2 < from { start + step } else { start }; let running = floor(now);
    let mut series = vec![]; let mut top = 0.0f64;
    for (pv, line) in &h.tokens {
        let sum = |a: u64, b: u64| line.iter().filter(|x| x.0 >= a && x.0 < b).fold((0u64, 0u64), |s, x| (s.0 + x.1, s.1 + x.2 as u64));
        let (all, turns) = sum(start, now + 1);
        if turns == 0 { continue }
        let mut p = vec![]; let mut t = start;
        while t < running { let (n, k) = sum(t, t + step); p.push((t + step / 2, n as f64, k as f64)); top = top.max(n as f64); t += step; }
        let (n, k) = sum(running, now + 1); top = top.max(n as f64);
        let live = json!([[p.last().map_or(running.max(from), |x| x.0), p.last().map_or(0.0, |x| x.1)], [now, n]]);
        let m = slopes(&p.iter().map(|x| (x.0 as f64, x.1)).collect::<Vec<_>>());
        let pts: Vec<Value> = p.iter().zip(m).map(|(x, m)| json!([x.0 - from, x.1 as u64, m.round(), x.2 as u64])).collect();
        // the colour of the provider's first account
        let slot = h.slots.iter().filter(|(a, _)| a.split(':').next() == Some(pv)).map(|(_, n)| *n).min().unwrap_or(NEUTRAL);
        let name = people.iter().flat_map(|e| e["logins"].as_array().into_iter().flatten()).find(|l| l["provider"] == pv.as_str() && l["kind"] != "sync").map(|l| s(l, "title").to_string()).unwrap_or_else(|| super::fallback::provider_name(pv));
        let id = format!("{pv}:/tokens");
        series.push(json!({"id":id,"ids":[id],"provider":pv,"name":name,"who":"","window":"","slot":slot,"main":true,"used":n,"text":human(all as f64),"tone":"","at":now,"reset":0,"resets":"","pace":"",
            "note":format!("{turns} {}", if turns == 1 { "turn" } else { "turns" }),"turns":k,"out_at":0,"segs":if pts.is_empty() { vec![] } else { vec![json!({"reset":0,"pts":pts})] },"resets_at":[],"proj":live}));
    }
    if series.is_empty() { return None }
    let mag = 10f64.powf(top.max(1.0).log10().floor());
    let max = [1.0, 2.0, 4.0, 5.0, 10.0].iter().map(|k| k * mag).find(|m| *m >= top).unwrap_or(top).max(4.0);
    let yticks: Vec<Value> = (0..=4).map(|i| { let v = max * i as f64 / 4.0; json!([v.round() as u64, human(v)]) }).collect();
    Some(json!({"id":"tokens","label":"Tokens","unit":"tokens","step":step,"max":max.round() as u64,"yticks":yticks,"from":from,"to":now + len * 3 / 100,"xticks":ticks(zone, from, now),"series":series}))
}

// ---- the file, and who writes it ----

struct Inner { h: History, ready: bool, waiting: Vec<Vec<Value>>, turns: Vec<Value>, dirty: bool, saved: u64, saving: bool }
/// The one history of a hub's home. Readings that arrive while the file is read (or first filled from the log) wait for it, so they stay in order.
pub struct Book { path: PathBuf, inner: Mutex<Inner> }

impl Book {
    pub fn at(home: &Path) -> Arc<Book> { Arc::new(Book { path: home.join("usage-history.json"), inner: Mutex::new(Inner { h: History::default(), ready: false, waiting: vec![], turns: vec![], dirty: false, saved: 0, saving: false }) }) }
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> { self.inner.lock().unwrap_or_else(|e| e.into_inner()) }
    /// The file's history, or the log's (`fill`) when there is none yet; a file that cannot be read is started again, never repaired. Blocking.
    pub fn open(&self, fill: impl FnOnce() -> History) {
        let kept = std::fs::read(&self.path).ok().and_then(|b| serde_json::from_slice::<History>(&b).ok()).filter(|h| h.v == 1);
        let new = kept.is_none();
        let mut h = kept.unwrap_or_else(fill); h.v = 1;
        let mut g = self.lock();
        if g.ready { return }
        for p in std::mem::take(&mut g.waiting) { h.note(&p); }
        for e in std::mem::take(&mut g.turns) { h.count(&e); }
        g.h = h; g.ready = true; g.dirty = new;
    }
    /// The accounts by person, as just read.
    pub fn note(self: &Arc<Self>, people: Vec<Value>, now: u64) {
        let mut g = self.lock();
        if !g.ready { if g.waiting.len() < 256 { g.waiting.push(people) } return }
        if g.h.note(&people) { g.dirty = true }
        drop(g); self.save_soon(now);
    }
    fn turn(&self, e: &Value) {
        let mut g = self.lock();
        if !g.ready { if g.turns.len() < 4096 { g.turns.push(e.clone()) } return }
        if g.h.counted == 0 { g.h.counted = e["at"].as_u64().unwrap_or(0) }
        if g.h.count(e) { g.dirty = true }
    }
    pub fn view(&self, people: &[Value], zone: &str, now: u64, frame: &str) -> Value {
        let (h, ready) = { let g = self.lock(); (g.h.clone(), g.ready) };
        let mut v = view(&h, people, zone, now, frame); if !ready { v["filling"] = json!(true); v["hint"] = json!(""); } v
    }
    fn save_soon(self: &Arc<Self>, now: u64) {
        let h = {
            let mut g = self.lock();
            if !g.dirty || g.saving || now.saturating_sub(g.saved) < SAVE_EVERY_S { return }
            g.h.trim(now); g.dirty = false; g.saving = true; g.saved = now; g.h.clone()
        };
        let me = self.clone();
        tokio::task::spawn_blocking(move || { let ok = me.write(&h); let mut g = me.lock(); g.saving = false; if !ok { g.dirty = true } });
    }
    fn write(&self, h: &History) -> bool {
        match serde_json::to_vec(h).map_err(std::io::Error::other).and_then(|b| crate::ckpt::write_atomic(&self.path, &[&b])) { Ok(()) => true, Err(e) => { eprintln!("usage history: not written: {e}"); false } }
    }
}
impl Observer for Book {
    fn committed(&self, _hub: &Arc<Hub>, events: &[Value], _first_seq: u32) { for e in events.iter().filter(|e| e["$"] == "TurnUsage") { self.turn(e) } }
}

/// The readings and turns the log's hot part still holds, as the history they would have made. Once, when a home has no history file; the archived part of the
/// log is never opened for it.
pub fn backfill(store: &crate::store::Store, now: u64) -> History {
    let mut h = History::default(); let from = now.saturating_sub(KEEP_S);
    let mut who = json!({}); // each provider's CLI login, as the last inventory said
    let _ = store.for_each_chunk(store.archived_lines(), store.len(), 2048, |_, lines| {
        for l in lines { fold(&mut h, &mut who, l, from) }
        Ok(())
    });
    if h.counted > 0 { h.counted = h.counted.max(from) }
    h.trim(now); h
}
fn fold(h: &mut History, who: &mut Value, line: &str, from: u64) {
    let turn = line.contains("\"TurnUsage\"");
    if !turn && !(line.contains("\"SettingSet\"") && (line.contains("\"allowance.") || line.contains("\"accounts.inventory\""))) { return }
    let Ok(e) = serde_json::from_str::<Value>(line) else { return };
    let at = e["at"].as_u64().unwrap_or(0); if at < from { return }
    if turn { if e["$"] == "TurnUsage" { h.count(&e); } return }
    let key = s(&e, "key"); let v: Value = serde_json::from_str(s(&e, "value")).unwrap_or(Value::Null);
    if !v.is_object() { return }
    let snap = if key == "accounts.inventory" {
        for p in ["claude", "codex"] { if v["defaultLogin"][p]["state"] == "known" { who[p] = v["defaultLogin"][p].clone() } }
        json!({"profiles":v["profiles"],"default_login":v["defaultLogin"]})
    } else {
        let Some(p) = key.strip_prefix("allowance.").filter(|p| !p.contains('.')) else { return };
        if !super::accounts::supported(p) { json!({"others":[{"provider":p,"allowance":v}]}) } else {
            // whose reading it was: the login of the time. A reading that names another email is that one's; one nobody can be named for is left out
            let mut l = who[p].clone(); let email = s(&v, "email");
            if !email.is_empty() && !s(&l, "email").eq_ignore_ascii_case(email) { l = json!({"state":"known","email":email}) }
            if s(&l, "email").is_empty() { return }
            json!({"default_login":{p:l},"default_allowance":if p == "claude" { v.clone() } else { Value::Null },"default_allowance_codex":if p == "codex" { v } else { Value::Null }})
        }
    };
    h.note(&super::accounts_people::people(&snap, "", at));
}

/// This hub's history, opened off-thread at the first ask.
pub fn of(hub: &Arc<Hub>) -> Arc<Book> {
    hub.usage_history.get_or_init(|| {
        let book = Book::at(&hub.cfg.home);
        hub.register_observer(book.clone());
        let (b, store) = (book.clone(), hub.store.clone());
        tokio::task::spawn_blocking(move || b.open(|| backfill(&store, crate::hub::now_ms() / 1000)));
        book
    }).clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: u64 = 1_800_000_000; // on a whole UTC hour
    fn person(email: &str, org: &str, at: u64, bars: Value) -> Vec<Value> {
        let l = json!({"provider":"claude","title":"Claude","kind":"cli","hist":hist_key("claude", email, org),"at":at,"out":false,"bars":bars});
        vec![json!({"key":email,"title":email,"logins":[l]})]
    }
    fn bar(w: &str, used: f64, reset: u64) -> Value { json!({"name":w,"window":w,"used":used,"tone":"ok","resets_at":reset}) }
    fn group<'a>(v: &'a Value, id: &str) -> &'a Value { v["groups"].as_array().unwrap().iter().find(|g| g["id"] == id).unwrap_or(&Value::Null) }

    #[test] fn the_curve_passes_every_reading_and_never_overshoots() {
        let p = [(0.0, 0.0), (3600.0, 0.0), (7200.0, 40.0), (10_800.0, 42.0), (14_400.0, 90.0), (18_000.0, 90.0)];
        let m = slopes(&p);
        assert_eq!((m[0], m[1], m[4], m[5]), (0.0, 0.0, 0.0, 0.0), "flat where the readings are flat");
        for i in 0..p.len() - 1 {
            let (h, lo, hi) = ((p[i + 1].0 - p[i].0) / 3600.0, p[i].1.min(p[i + 1].1), p[i].1.max(p[i + 1].1));
            for k in 0..=50 {
                let t = k as f64 / 50.0; let (a, b, c, d) = (p[i].1, p[i].1 + m[i] * h / 3.0, p[i + 1].1 - m[i + 1] * h / 3.0, p[i + 1].1);
                let y = (1.0 - t).powi(3) * a + 3.0 * (1.0 - t).powi(2) * t * b + 3.0 * (1.0 - t) * t * t * c + t.powi(3) * d;
                assert!(y >= lo - 1e-9 && y <= hi + 1e-9, "{y} outside {lo}..{hi} between {i} and {}", i + 1);
            }
        }
        assert!(slopes(&[]).is_empty() && slopes(&[(1.0, 5.0)]) == [0.0]);
    }
    #[test] fn an_equal_reading_lengthens_the_last_a_gap_and_a_reset_do_not() {
        let mut h = History::default();
        for (k, u) in [(0, 10.0), (1, 10.0), (2, 10.0), (3, 12.5)] { assert!(h.put("a/300".into(), T + k * 300, u, T + 9000)); }
        assert_eq!(h.lines["a/300"], vec![Run(T, T + 600, 100, T + 9000), Run(T + 900, T + 900, 125, T + 9000)]);
        assert!(!h.put("a/300".into(), T + 900, 13.0, T + 9000), "a reading no newer than the last is not one");
        h.put("a/300".into(), T + 900 + GAP_S + 1, 12.5, T + 9000);
        assert_eq!(h.lines["a/300"].len(), 3, "the same share after a gap is a new stretch: nobody saw the time between");
        h.put("a/300".into(), T + 9000, 12.5, T + 27_000);
        assert_eq!(h.lines["a/300"].len(), 4, "the same share after the reset is the next window's");
        assert!(renewed(&Run(0, 1, 900, 0), &Run(2, 2, 30, 0)), "a window that says no reset has renewed when its share falls");
        assert!(!renewed(&Run(0, 1, 900, 0), &Run(2, 2, 880, 0)), "a small correction is the same window");
    }
    #[test] fn one_new_reading_is_a_point_and_its_way_to_the_reset_and_nothing_else() {
        let mut h = History::default(); let p = person("a@example.com", "", T, json!([bar("300", 40.0, T + 3 * 3600)]));
        h.note(&p);
        let v = view(&h, &p, "", T + 60, "24h"); let x = &group(&v, "300")["series"][0];
        assert_eq!(x["segs"][0]["pts"].as_array().unwrap().len(), 1, "one reading is one point: {x}");
        assert_eq!(x["segs"].as_array().unwrap().len(), 1);
        // two hours in at 40%: 20% an hour since the window opened, so out at the reset
        assert_eq!((x["pace"].clone(), x["note"].clone()), (json!("+20%/h"), json!("On pace for 100% at the reset")));
        assert_eq!(x["proj"], json!([[T, 40.0], [T + 3 * 3600, 100.0]]));
        assert!(!v["hint"].as_str().unwrap().is_empty());
        let empty = view(&History::default(), &[], "", T, "24h");
        assert_eq!((empty["groups"].clone(), empty["hint"].clone()), (json!([]), json!("")), "no account, no chart and no invented one");
    }
    #[test] fn a_reset_ends_the_line_and_a_fast_window_says_when_it_runs_out() {
        let mut h = History::default(); let r1 = T - 7200; let r2 = r1 + 5 * 3600; let key = format!("{}/300", hist_key("claude", "a@example.com", ""));
        for k in 0..12 { h.put(key.clone(), r1 - 3600 + k * 300, 50.0 + k as f64 * 3.0, r1); }
        for k in 0..=24 { h.put(key.clone(), r1 + k * 300, k as f64 * 3.0, r2); }
        let p = person("a@example.com", "", T, json!([bar("300", 72.0, r2)]));
        let v = view(&h, &p, "", T, "5h"); let x = &group(&v, "300")["series"][0];
        assert_eq!((x["segs"].as_array().unwrap().len(), x["resets_at"].clone()), (2, json!([r1])));
        assert_eq!(x["segs"][0]["reset"], r1);
        // 36% in the last hour, 28 to go: 46m40s
        let out = x["out_at"].as_u64().unwrap(); assert!((out as i64 - (T + 2800) as i64).abs() < 5, "{x}");
        assert_eq!(x["tone"], "warn"); assert_eq!(x["note"], format!("Runs out {}, 2h 14m before the reset", crate::agents::rules::when("", out, T)));
        assert_eq!(x["proj"].as_array().unwrap().len(), 3);
        let last = x["segs"][1]["pts"].as_array().unwrap().last().unwrap().clone();
        assert_eq!((last[0].clone(), last[1].as_f64(), last[3].as_f64()), (json!(5 * 3600), Some(72.0), Some(36.0)), "the last point is now, up 36 in the hour before it");
    }
    #[test] fn an_idle_stretch_has_no_reset_until_its_window_opens() {
        let mut h = History::default(); let key = format!("{}/300", hist_key("claude", "a@example.com", ""));
        // ten hours of nothing, then a window opened 50 minutes ago and is used
        let open = T - 3000; let reset = open + 5 * 3600;
        for k in 0..121u64 { let at = T - (120 - k) * 300; let (u, r) = if at < open { (0.0, 0) } else { ((at - open) as f64 / 300.0, reset) }; h.put(key.clone(), at, u, r); }
        let v = view(&h, &person("a@example.com", "", T, json!([bar("300", 10.0, reset)])), "", T, "24h"); let x = &group(&v, "300")["series"][0]; let segs = x["segs"].as_array().unwrap();
        assert_eq!(segs.iter().map(|s| s["reset"].as_u64().unwrap()).collect::<Vec<_>>(), [0, reset], "{x}"); assert_eq!(x["resets_at"], json!([]));
        let (last, first) = (segs[0]["pts"].as_array().unwrap().last().unwrap(), &segs[1]["pts"][0]);
        assert_eq!((last[0].clone(), last[1].clone()), (first[0].clone(), first[1].clone()), "the line goes on where the window opens"); assert_eq!(first[0], json!(open - (T - 86_400)));
        // used from the first reading on, or a length not known: one stretch, its own reset
        let used = vec![(T, 5.0, 0.0), (T + 300, 6.0, 1.0)]; assert_eq!(idle(used.clone(), T + 3600, 5 * 3600), [(used.clone(), T + 3600)]); assert_eq!(idle(used.clone(), T + 90_000, 0), [(used, T + 90_000)]);
        assert!(idle(vec![], 5, 300).is_empty());
    }
    #[test] fn a_curve_goes_through_what_readings_tell_and_not_through_their_rounding() {
        // idle, then 0.11 percent a minute read in whole percent, a heavy turn, then idle again
        let real = |m: u64| if m < 100 { 0.0 } else if m < 300 { (m - 100) as f64 * 0.11 } else { 40.0 };
        let all: Vec<(u64, f64, f64)> = (0..90).map(|i| (T + i * 300, real(i * 5).round(), 0.0)).collect();
        let kept = telling(&all, 1 << 40);
        assert!(kept.len() <= 9, "{kept:?}"); assert_eq!((kept[0], *kept.last().unwrap()), (all[0], all[89]));
        for x in &all {
            let i = kept.iter().position(|k| k.0 >= x.0).unwrap(); let (a, b) = (kept[i.saturating_sub(1)], kept[i]);
            let y = if b.0 == a.0 { b.1 } else { a.1 + (b.1 - a.1) * (x.0 - a.0) as f64 / (b.0 - a.0) as f64 }; assert!((y - x.1).abs() <= 1.0, "{x:?} is off the line ({y})");
        }
        let (was, now) = ((T + 59 * 300, 21.0, 0.0), (T + 60 * 300, 40.0, 0.0)); assert!(kept.contains(&was) && kept.contains(&now), "the heavy turn is one step, where it was read: {kept:?}");
        assert!(telling(&all, 1800).windows(2).all(|w| w[1].1 == w[0].1 || w[1].0 - w[0].0 <= 2100), "a rising line keeps a reading every half hour");
        assert!(telling(&[], 60).is_empty()); assert_eq!(telling(&all[..1], 60).len(), 1);
    }
    #[test] fn a_gap_splits_the_line_and_long_ranges_stay_small() {
        let mut h = History::default(); let key = format!("{}/10080", hist_key("claude", "a@example.com", "")); let reset = T + 86_400;
        for k in 0..1500u64 { if (600..700).contains(&k) { continue } h.put(key.clone(), T - (1499 - k) * 300, k as f64 * 0.06, reset); }
        let p = person("a@example.com", "", T, json!([bar("10080", 89.9, reset)]));
        let v = view(&h, &p, "", T, "7d"); let x = &group(&v, "10080")["series"][0];
        let segs = x["segs"].as_array().unwrap(); assert_eq!(segs.len(), 2);
        let n: usize = segs.iter().map(|s| s["pts"].as_array().unwrap().len()).sum(); assert!((POINTS as usize - 4..=2 * POINTS as usize + 8).contains(&n), "{n} points");
        assert!(x["pace"].as_str().unwrap().ends_with("%/day"));
    }
    #[test] fn colours_stay_with_their_account_and_an_organization_learned_later_is_the_same_account() {
        let mut h = History::default();
        let two = |at: u64, first: &str| { let mut v = person(first, "", at, json!([bar("300", 5.0, 0), bar("10080", 5.0, 0), bar("10080.opus", 1.0, 0)])); v.extend(person("b@example.com", "", at, json!([bar("300", 9.0, 0)]))); v };
        h.note(&two(T, "a@example.com"));
        let (a, b) = (hist_key("claude", "a@example.com", ""), hist_key("claude", "b@example.com", ""));
        assert_eq!((h.slots[&format!("{a}|")], h.slots[&format!("{b}|")]), (0, 1)); assert_eq!(h.slots.len(), 2, "a model's extra limit takes no colour of its own");
        h.note(&person("a@example.com", "org-1", T + 300, json!([bar("300", 6.0, 0)])));
        let with = hist_key("claude", "A@example.com", "ORG-1");
        assert_eq!((h.slots.get(&format!("{with}|")), h.lines[&format!("{with}/300")].len()), (Some(&0), 2));
        h.note(&person("a@example.com", "", T + 600, json!([bar("300", 7.0, 0)])));
        assert_eq!(h.lines[&format!("{with}/300")].len(), 3, "a login of it that names no organization is the same account");
        let v = view(&h, &two(T + 600, "a@example.com"), "", T + 600, "24h");
        let w = group(&v, "10080"); assert_eq!((w["series"][0]["main"].clone(), w["series"][1]["main"].clone(), w["series"][1]["slot"].clone()), (json!(true), json!(false), json!(0)));
        assert!(!serde_json::to_string(&h).unwrap().contains("example"), "the file names nobody");
        h.trim(T + KEEP_S + 1000); assert!(h.lines.is_empty() && h.slots.is_empty());
    }
    #[test] fn codex_windows_of_one_limit_are_told_apart_and_families_without_a_shared_window_each_lead() {
        let w = |scope: &str, m: Option<u64>| { let mut w = json!({"scope":scope}); if let Some(m) = m { w["window_minutes"] = json!(m) } window_key(&w) };
        assert_eq!((w("codex", Some(300)), w("codex", Some(10_080)), w("codex_mini", Some(300))), ("300".into(), "10080".into(), "300.codex_mini".into()));
        assert_eq!((w("five_hour", None), w("seven_day_opus", None), w("five_hour_claude_gpt", Some(300)), w("period", None)), ("300".into(), "10080.opus".into(), "300.claude_gpt".into(), "0".into()));
        assert_eq!(window_key(&json!({"scope":"shared","duration_minutes":300})), "300");
        let (g, c) = (bar("300.gemini", 1.0, 0), bar("300.claude_gpt", 1.0, 0)); assert!(leads("300.gemini", &[&g, &c]) && leads("300.claude_gpt", &[&g, &c]));
    }
    #[test] fn turns_are_counted_by_the_quarter_and_the_running_step_is_not_drawn_as_done() {
        let mut h = History::default(); let turn = |at: u64, n: u64| json!({"$":"TurnUsage","provider":"codex","at":at,"input":n,"cread":0,"cwrite":0,"output":0,"basis":"b","key":"k"});
        for (at, n) in [(T - 7000, 1000), (T - 6990, 500), (T - 3000, 4000), (T + 600, 700)] { assert!(h.count(&turn(at, n))); }
        assert_eq!(h.tokens["codex"].len(), 3);
        assert!(!h.count(&json!({"$":"TurnUsage","provider":"antigravity","at":T,"input":9,"basis":"","key":"t:s:1:2/3"})), "a conversation's running total is not a turn's");
        let v = view(&h, &[], "", T + 1200, "24h"); let g = group(&v, "tokens"); let x = &g["series"][0];
        assert_eq!((g["unit"].clone(), g["max"].clone(), x["text"].clone(), x["note"].clone()), (json!("tokens"), json!(4000), json!("6.2k"), json!("4 turns")));
        let pts = x["segs"][0]["pts"].as_array().unwrap(); assert_eq!(pts.iter().map(|p| p[1].as_u64().unwrap()).collect::<Vec<_>>(), [1500, 4000], "the hours before the first turn are not zeros");
        assert_eq!(x["proj"][1], json!([T + 1200, 700]));
    }
    #[test] fn ticks_are_on_the_persons_hours() {
        assert_eq!(offset("", T), 0);
        let t = ticks("", T - 5 * 3600, T); assert_eq!(t.len(), 6); assert!(t.iter().all(|x| x.0 % 3600 == 0));
        let d = ticks("", T - 7 * 86_400, T); assert!(d.len() >= 7 && d.iter().all(|x| x.0 % 86_400 == 0 && x.1.contains(' ')), "{d:?}");
        if cfg!(unix) {
            assert_eq!(offset("Asia/Kolkata", T), 19_800); assert!(ticks("Asia/Kolkata", T - 5 * 3600, T).iter().all(|x| (x.0 + 1800) % 3600 == 0));
            // the clocks went back in New York on 1 November 2026 at 06:00 UTC
            let c = 1_793_512_800; let o = offsets("America/New_York", c - 86_400, c + 86_400); assert_eq!(o.len(), 2, "{o:?}"); assert_eq!((o[0].1, o[1]), (-14_400, (c, -18_000)));
        }
    }
    #[test] fn a_first_start_takes_the_logs_own_readings() {
        let mut h = History::default(); let mut who = json!({});
        let set = |k: &str, v: Value, at: u64| json!({"$":"SettingSet","key":k,"value":v.to_string(),"at":at}).to_string();
        let al = |u: f64, at: u64| json!({"provider":"claude","state":"ok","at":at,"windows":[{"scope":"five_hour","used_percent":u,"window_minutes":300,"resets_at":T + 3600}]});
        fold(&mut h, &mut who, &set("allowance.claude", al(1.0, T - 900), T - 900), 0);
        assert!(h.lines.is_empty(), "a reading nobody can be named for is left out");
        fold(&mut h, &mut who, &set("accounts.inventory", json!({"defaultLogin":{"claude":{"state":"known","email":"a@example.com","org":"o"}},"profiles":[{"id":"w","provider":"claude","state":"connected","label":"Work","identity":{"email":"w@example.com"},"allowance":al(30.0, T - 700)}]}), T - 600), 0);
        fold(&mut h, &mut who, &set("allowance.claude", al(2.0, T - 300), T - 300), 0); fold(&mut h, &mut who, &set("allowance.claude", al(4.0, T), T), 0);
        fold(&mut h, &mut who, &set("allowance.grok", json!({"provider":"grok","state":"ok","at":T,"windows":[{"scope":"seven_day","label":"Weekly","used_percent":19.0,"window_minutes":10080}]}), T), 0);
        fold(&mut h, &mut who, &set("allowance.seen.grok", json!({"at":T}), T), 0);
        fold(&mut h, &mut who, &json!({"$":"TurnUsage","provider":"claude","at":T,"input":5,"basis":"b","key":"k"}).to_string(), 0);
        assert_eq!(h.lines.len(), 3, "{:?}", h.lines.keys());
        assert_eq!(h.lines[&format!("{}/300", hist_key("claude", "a@example.com", "o"))].len(), 2); assert_eq!(h.lines["grok:provider:grok/10080"].len(), 1);
        assert_eq!(h.tokens["claude"], vec![Bucket(T, 5, 1)]);
    }
    #[test] fn readings_wait_for_the_file_and_a_restart_reads_it_back() {
        let d = crate::plat::tmp::dir("usage-history"); let p = person("a@example.com", "", T, json!([bar("300", 40.0, T + 3600)]));
        let rt = tokio::runtime::Runtime::new().unwrap(); let _in = rt.enter();
        let b = Book::at(&d); b.note(p.clone(), T);
        assert_eq!(group(&b.view(&p, "", T, "5h"), "300")["series"][0]["slot"], NEUTRAL, "still reading the file"); assert_eq!(b.view(&p, "", T, "5h")["filling"], true);
        b.open(History::default); assert!(b.view(&p, "", T, "5h").get("filling").is_none()); assert_eq!(group(&b.view(&p, "", T, "5h"), "300")["series"][0]["slot"], 0);
        let h = b.lock().h.clone(); assert!(b.write(&h));
        let again = Book::at(&d); again.open(|| panic!("a home with a file is not filled from the log")); assert_eq!(again.lock().h, h);
        std::fs::write(d.join("usage-history.json"), b"{torn").unwrap(); let torn = Book::at(&d); torn.open(History::default); assert!(torn.lock().h.lines.is_empty());
    }
}
