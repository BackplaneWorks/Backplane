//! Usage over time: what each account had used of each limit window, and the tokens and turns of each provider, over the last [`KEEP_S`] (nine days), and
//! the charts of it that Settings › Accounts draws on the desktop, in the browser and on the phones.
//!
//! Kept beside the log in `<home>/usage-history.json`, not in it: a reading every five minutes of every account is not something a restart needs to replay.
//! A reading equal to the last one only lengthens it ([`Run`]), so a quiet account costs one entry; [`MAX_RUNS`], [`MAX_BUCKETS`] and nine days bound the rest.
//! Nothing in the file says whose account it is: an account is a hash of its provider, email and organization ([`hist_key`]), and so is a limit's name this hub
//! does not know ([`family_of`]). The turns are the log's: `seq` says up to which line of it they are counted, so none is counted twice or missed over a restart.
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
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex, Weak}};

/// How far back readings are kept: the longest chart (7 days) and what its first point needs.
pub const KEEP_S: u64 = 9 * 86_400;
/// Two readings further apart than this have a gap between them (they are taken every five minutes).
pub const GAP_S: u64 = 20 * 60;
/// Tokens and turns are counted in quarters of an hour.
pub const BUCKET_S: u64 = 900;
const MAX_RUNS: usize = 3000;
const MAX_BUCKETS: usize = (KEEP_S / BUCKET_S) as usize + 2;
const MAX_LINES: usize = 160;
const MAX_PROVIDERS: usize = 32;
/// No file of [`MAX_LINES`] full lines is larger; one that is was not written here.
const MAX_FILE: u64 = 32 << 20;
/// A window this many minutes long, or a reset this far ahead, is a provider's mistake: the window has no length, or no reset, then.
const MAX_MINUTES: f64 = 1e6;
const MAX_AHEAD_S: u64 = 400 * 86_400;
/// How far a reading's time may be ahead of this machine's clock.
const SKEW_S: u64 = 600;
/// The clients' line colours (`--series-1`..): one more account than that is drawn in the neutral one, told apart by its name.
pub const SLOTS: u8 = 6;
pub const NEUTRAL: u8 = 255;
/// The slot a provider's first account takes while it is free: the colour nearest its mark, so Claude's line is as orange as Claude's mark.
const OWN: &[(&str, u8)] = &[("antigravity", 0), ("claude", 1), ("codex", 2)];
/// The order the others are given out in.
const FREE: [u8; SLOTS as usize] = [3, 4, 5, 0, 1, 2];
/// An account last read longer ago than this has no pace now.
const STALE_S: u64 = 3600;
/// A rising line has a point at least this many times over a chart's range.
const POINTS: u64 = 36;
/// ... and never closer in time than this, however short the range: nearer readings of a slow climb are the steps of its whole percents.
const LEAST_S: u64 = 1800;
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
    /// the log's lines up to here have their turns in `tokens`; a file that does not say so cannot be added to, and is made again
    pub seq: u64,
}

fn hashed(parts: &[&str], n: usize) -> String { use sha2::{Digest, Sha256}; hex::encode(Sha256::digest(parts.join("\n").as_bytes()))[..n].to_string() }
/// The account of a people entry's login, as the history names it: `<provider>:` and a hash of the entry's key (an email, or the hub's id of an account that has
/// none) with `.<hash>` of the organization when it is known; `<provider>:<key>` for the CLI's own login of nobody known, and for a provider without accounts.
pub fn hist_key(provider: &str, entry: &str, org: &str) -> String {
    if ["cli", "provider"].iter().any(|k| entry.strip_prefix(k).and_then(|x| x.strip_prefix(':')) == Some(provider)) { return format!("{provider}:{entry}") }
    let h = hashed;
    let who = format!("{provider}:{}", h(&["backplane usage", provider, &entry.to_lowercase()], 16));
    if org.is_empty() { who } else { format!("{who}.{}", h(&["org", &org.to_lowercase()], 8)) }
}
/// A window's length in minutes (0: not said).
pub fn minutes_of(w: &Value) -> u64 {
    let n = |k: &str| w[k].as_f64().filter(|m| *m > 0.0 && *m <= MAX_MINUTES).map(|m| m.round() as u64);
    n("window_minutes").or_else(|| n("duration_minutes")).unwrap_or_else(|| match s(w, "scope") { x if x.starts_with("five_hour") => 300, x if x.starts_with("seven_day") => 10_080, "day" => 1440, "month" => 43_200, _ => 0 })
}
/// The families of a limit this hub has a word for. Any other name is a provider's own text, which may name a person: the history keeps a hash of it.
const FAMILIES: &[&str] = &["opus", "sonnet", "haiku", "fable", "gemini", "claude_gpt", "cowork", "oauth_apps"];
/// What a window is of within its account: "" the whole account's, else the model or family it binds ("opus", "gemini"). Codex names both its windows by one
/// limit id, so the length is always part of a window's own key ([`window_key`]).
pub fn family_of(w: &Value) -> String {
    let scope = s(w, "scope");
    // provider_usage.rs `span_scope`: "2880m" for a length with no word of its own
    let odd = scope.trim_start_matches(|c: char| c.is_ascii_digit()); let odd = (odd.len() < scope.len()).then(|| odd.strip_prefix('m')).flatten().filter(|x| x.is_empty() || x.starts_with('_'));
    let f = odd.or_else(|| scope.strip_prefix("five_hour")).or_else(|| scope.strip_prefix("seven_day")).or_else(|| scope.strip_prefix("day_")).or_else(|| scope.strip_prefix("month_"));
    let f = match f { Some(x) => x.trim_start_matches('_'), None if matches!(scope, "shared" | "codex" | "day" | "month" | "period" | "") => "", None => scope };
    let f = f.to_lowercase();
    if f.is_empty() || FAMILIES.contains(&f.as_str()) { f } else { format!("x{}", hashed(&["limit", &f], 10)) }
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
        let free = |n: &u8| !self.slots.values().any(|x| x == n);
        let own = OWN.iter().find(|o| Some(o.0) == key.split(':').next()).map(|o| o.1).filter(free);
        let n = own.or_else(|| FREE.into_iter().find(free)).unwrap_or(NEUTRAL);
        self.slots.insert(key.into(), n); n
    }
    /// With no room for another account or provider, what has run out goes first.
    fn room(&mut self, now: u64) { if self.lines.len() >= MAX_LINES || self.tokens.len() >= MAX_PROVIDERS { self.trim(now) } }
    /// One reading of one window. True when it said something new.
    fn put(&mut self, key: String, at: u64, pct: f64, reset: u64) -> bool {
        if !pct.is_finite() || self.lines.len() >= MAX_LINES && !self.lines.contains_key(&key) { return false }
        let reset = if reset > at.saturating_add(MAX_AHEAD_S) { 0 } else { reset };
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
                new |= self.put(format!("{hist}/{w}"), at, u, b["resets_at"].as_u64().unwrap_or(0));
                if leads(w, &bars) && self.lines.contains_key(&format!("{hist}/{w}")) { let f = w.split_once('.').map_or("", |x| x.1); self.slot(&format!("{hist}|{f}")); }
            }
        }
        new
    }
    /// A turn's tokens (`TurnUsage`): in, cached, out.
    pub fn count(&mut self, e: &Value) -> bool {
        let (pv, at) = (s(e, "provider"), e["at"].as_u64().unwrap_or(0));
        let n = ["input", "cread", "cwrite", "output"].iter().fold(0u64, |n, k| n.saturating_add(e[*k].as_u64().unwrap_or(0)));
        // an old Antigravity turn's numbers are its conversation's so far, not the turn's (state/fam.rs `turn_usage`)
        if pv.is_empty() || at == 0 || (pv == "antigravity" && s(e, "basis").is_empty() && s(e, "key").starts_with("t:")) { return false }
        if self.tokens.len() >= MAX_PROVIDERS && !self.tokens.contains_key(pv) { return false }
        if self.counted == 0 || at < self.counted { self.counted = at }
        if !self.slots.keys().any(|k| k.split(':').next() == Some(pv)) { self.slot(&format!("{pv}:turns|")); }
        let (t, line) = (at - at % BUCKET_S, self.tokens.entry(pv.into()).or_default());
        match line.binary_search_by_key(&t, |b| b.0) {
            Ok(i) => { line[i].1 = line[i].1.saturating_add(n); line[i].2 = line[i].2.saturating_add(1) }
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
        // `<account>|` while it has a line, `<account>|<family>` while that family has one
        let here: BTreeSet<String> = self.lines.keys().filter_map(|k| k.split_once('/')).flat_map(|(a, w)| [format!("{a}|"), format!("{a}|{}", w.split_once('.').map_or("", |x| x.1))]).collect();
        self.slots.retain(|k, _| here.contains(k) || k.split(':').next().is_some_and(|p| k.ends_with(":turns|") && self.tokens.contains_key(p)));
        if self.counted > 0 { self.counted = self.counted.max(from) }
    }
    /// What was read while this machine's clock was ahead goes: it would hold up every reading until the clock is there again.
    fn mend(&mut self, now: u64) {
        let end = now.saturating_add(SKEW_S);
        for l in self.lines.values_mut() { while l.last().is_some_and(|r| r.0 > end) { l.pop(); } if let Some(r) = l.last_mut() { r.1 = r.1.min(end) } }
        for b in self.tokens.values_mut() { while b.last().is_some_and(|b| b.0 > end) { b.pop(); } }
        self.counted = self.counted.min(now);
        self.lines.retain(|_, l| !l.is_empty()); self.tokens.retain(|_, b| !b.is_empty());
    }
    fn ahead(&self, now: u64) -> bool { let end = now.saturating_add(SKEW_S); self.counted > end || self.lines.values().any(|l| l.last().is_some_and(|r| r.1 > end)) || self.tokens.values().any(|b| b.last().is_some_and(|b| b.0 > end)) }
    /// A file's history, with only what [`put`](Self::put) and [`count`](Self::count) could have made: in order, in bounds.
    fn sound(mut self, now: u64) -> History {
        self.lines = std::mem::take(&mut self.lines).into_iter().take(MAX_LINES).map(|(k, l)| {
            let mut out: Vec<Run> = vec![];
            for r in l { if r.0 <= r.1 && r.2 <= 1000 && r.3 <= r.1.saturating_add(MAX_AHEAD_S) && out.last().map_or(true, |p| r.0 > p.1) { out.push(r) } }
            if out.len() > MAX_RUNS { let d = out.len() - MAX_RUNS; out.drain(..d); }
            (k, out)
        }).collect();
        self.tokens = std::mem::take(&mut self.tokens).into_iter().take(MAX_PROVIDERS).map(|(k, l)| {
            let mut out: Vec<Bucket> = vec![];
            for b in l { if b.0 % BUCKET_S == 0 && out.last().map_or(true, |p| b.0 > p.0) { out.push(b) } }
            if out.len() > MAX_BUCKETS { let d = out.len() - MAX_BUCKETS; out.drain(..d); }
            (k, out)
        }).collect();
        self.slots.retain(|_, n| *n < SLOTS || *n == NEUTRAL);
        self.mend(now); self.trim(now); self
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
    let tm = crate::settings::zone::local_tm(zone, t);
    let (y, m, d) = (tm.tm_year as i64 + 1900, tm.tm_mon as i64 + 1, tm.tm_mday as i64);
    let y = if m <= 2 { y - 1 } else { y }; let era = y.div_euclid(400); let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    days * 86_400 + tm.tm_hour as i64 * 3600 + tm.tm_min as i64 * 60 - (t - t % 60) as i64
}
/// The person's clock over a chart's range, asked for once: `[[from, offset]]`, one entry, or two when the clocks change in it.
struct Clock(Vec<(u64, i64)>);
impl Clock {
    fn of(zone: &str, a: u64, b: u64) -> Clock {
        let (x, y) = (offset(zone, a), offset(zone, b));
        if x == y { return Clock(vec![(a, x)]) }
        let (mut lo, mut hi) = (a, b);
        while hi - lo > 60 { let m = lo + (hi - lo) / 2; if offset(zone, m) == x { lo = m } else { hi = m } }
        Clock(vec![(a, x), (hi - hi % 60, y)])
    }
    fn off(&self, t: u64) -> i64 { self.0.iter().rev().find(|x| t >= x.0).or(self.0.first()).map_or(0, |x| x.1) }
    fn local(&self, t: u64) -> i64 { t as i64 + self.off(t) }
    /// The last moment up to `t` that is a whole `step` of this clock ("06:00" for six hours). One on the far side of a change of the clocks is found by its own offset.
    fn floor(&self, t: u64, step: u64) -> u64 {
        let step = step as i64; let c = t as i64 - self.local(t).rem_euclid(step);
        if self.local(c as u64).rem_euclid(step) == 0 { c as u64 } else { (c + self.off(t) - self.off(c as u64)) as u64 }
    }
    /// The first one from `t` on.
    fn next(&self, t: u64, step: u64) -> u64 {
        let step = step as i64; let past = self.local(t).rem_euclid(step); if past == 0 { return t }
        let c = t as i64 + step - past;
        if self.local(c as u64).rem_euclid(step) == 0 { c as u64 } else { (c + self.off(t) - self.off(c as u64)).max(t as i64 + 1) as u64 }
    }
}
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// "Dec 24" of a day counted from 1970.
fn day(days: i64) -> String {
    let z = days + 719_468; let doe = z.rem_euclid(146_097); let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    format!("{} {}", MONTHS[(if mp < 10 { mp + 2 } else { mp - 10 }) as usize], doy - (153 * mp + 2) / 5 + 1)
}
/// The time axis: `[at, words]` on whole hours of the person's clock, `step` hours apart; a day's first tick names the day.
fn ticks(clock: &Clock, from: u64, to: u64) -> Vec<(u64, String)> {
    let hours = (to - from) / 3600;
    let step: i64 = match hours { 0..=8 => 1, 9..=14 => 2, 15..=40 => 4, 41..=72 => 12, _ => 24 };
    let mut out = vec![]; let mut t = clock.next(from, 3600);
    while t <= to {
        let l = clock.local(t); let h = l.div_euclid(3600).rem_euclid(24);
        if h % step == 0 { out.push((t, if h == 0 { day(l.div_euclid(86_400)) } else { format!("{h:02}:00") })) }
        t = clock.next(t + 1, 3600);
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

/// Where a line's open window (`r`: its readings since the last reset) stood at `t`, and when that was read: the reading that held then, or the last one before it, no
/// longer than `slack` seconds before. None where nobody had looked: a value is never carried over a gap as if it had been read there.
fn stood(r: &[Run], t: u64, slack: u64) -> Option<(u64, f64)> {
    let x = &r[r.partition_point(|x| x.t0() <= t).checked_sub(1)?]; let at = t.min(x.t1());
    (t - at <= slack).then(|| (at, x.pct()))
}
/// How fast a window fills now, in percent an hour: over the last hour of it (a day for a long one; longer where nobody looked an hour ago), or since it opened while
/// there is less than that to go by.
fn rate_of(cycle: &[Run], minutes: u64) -> Option<f64> {
    let l = cycle.last()?; let at = l.t1();
    let (back, least) = if minutes > 0 && minutes <= 1440 { (3600, 900) } else { (86_400, 7200) };
    let (since, was) = stood(cycle, at.saturating_sub(back).max(cycle[0].t0()), u64::MAX)?;
    if at - since >= least { return Some(((l.pct() - was) / ((at - since) as f64 / 3600.0)).max(0.0)) }
    let opened = l.reset().checked_sub(minutes.saturating_mul(60)).filter(|_| minutes > 0 && l.reset() > at)?;
    (at >= opened.saturating_add(600)).then(|| l.pct() / ((at - opened) as f64 / 3600.0))
}
/// The runs of the window that is open now: from the last reset on.
fn cycle_of(line: &[Run]) -> &[Run] { let i = (1..line.len()).rev().find(|i| renewed(&line[i - 1], &line[*i])).unwrap_or(0); &line[i..] }

/// A reading is never further than this from the curve, in percent: rounding is a half, twice.
const OFF: f64 = 1.5;
/// The curve between two readings at `t`, as a client draws it: a cubic Bézier, its handles a third of the way along on the slopes.
fn curve_at(a: (u64, f64, f64), ma: f64, b: (u64, f64, f64), mb: f64, t: u64) -> f64 {
    let (h, u) = ((b.0 - a.0) as f64 / 3600.0, (t - a.0) as f64 / (b.0 - a.0) as f64); let v = 1.0 - u;
    v * v * v * a.1 + 3.0 * v * v * u * (a.1 + ma * h / 3.0) + 3.0 * v * u * u * (b.1 - mb * h / 3.0) + u * u * u * b.1
}
/// The readings that say something: accounts are read in whole percent, so one within a percent of the straight way between its neighbours is only its rounding, and a
/// curve through every one of them trembles. Corners and jumps stay where they were read, a rising line keeps a reading at least every `every` seconds, and so is every
/// one the curve would pass by more than [`OFF`].
fn telling(p: &[(u64, f64, f64)], every: u64) -> Vec<(u64, f64, f64)> {
    // of the readings about the middle, the one nearest the straight way; the middle one where there is none
    let between = |a: usize, b: usize, off: &dyn Fn(usize) -> f64| {
        let (mid, near) = ((p[a].0 + p[b].0) / 2, (p[b].0 - p[a].0) / 4); let by = |i: &usize| p[*i].0.abs_diff(mid);
        (a + 1..b).filter(|i| by(i) <= near).min_by(|i, j| off(*i).total_cmp(&off(*j)).then(by(i).cmp(&by(j)))).or((a + 1..b).min_by_key(by)).unwrap_or(a + 1)
    };
    let mut keep = vec![false; p.len()]; let mut todo = vec![(0, p.len().saturating_sub(1), 0)];
    if let Some(b) = p.len().checked_sub(1) { keep[0] = true; keep[b] = true }
    while let Some((a, b, deep)) = todo.pop() {
        if b <= a + 1 { continue }
        let (p0, p1) = (p[a], p[b]); let long = (p1.0 - p0.0).max(1) as f64;
        let off = |i: usize| (p[i].1 - p0.1 - (p1.1 - p0.1) * (p[i].0 - p0.0) as f64 / long).abs();
        let far = (a + 1..b).max_by(|i, j| off(*i).total_cmp(&off(*j))).unwrap_or(a + 1);
        // (a line that goes up and down at every reading would be taken apart from its ends, one at a time: past some depth it is halved)
        let at = if off(far) > 1.0 { if deep < 48 { far } else { (a + b) / 2 } } else if p1.0 - p0.0 > every && p1.1 != p0.1 { between(a, b, &off) } else { continue };
        keep[at] = true; todo.push((a, at, deep + 1)); todo.push((at, b, deep + 1));
    }
    for _ in 0..12 {
        let on: Vec<usize> = (0..p.len()).filter(|i| keep[*i]).collect(); let m = slopes(&on.iter().map(|i| (p[*i].0 as f64, p[*i].1)).collect::<Vec<_>>());
        let mut more = false;
        for (k, w) in on.windows(2).enumerate() {
            let missed = |i: usize| (curve_at(p[w[0]], m[k], p[w[1]], m[k + 1], p[i].0) - p[i].1).abs();
            if let Some(i) = (w[0] + 1..w[1]).filter(|i| missed(*i) > OFF).max_by(|i, j| missed(*i).total_cmp(&missed(*j))) { keep[i] = true; more = true }
        }
        if !more { break }
    }
    p.iter().zip(keep).filter(|x| x.1).map(|x| *x.0).collect()
}
/// Points as the wire has them: `[seconds after from, y, slope an hour, d]`, only the [`telling`] ones.
fn points(p: &[(u64, f64, f64)], from: u64, len: u64) -> Vec<Value> {
    let keep = telling(p, (len / POINTS).max(LEAST_S));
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
    if a.1 == b.1 {
        let at = (opened.min(b.0), b.1, b.2); let rest = if at.0 == b.0 { i + 1 } else { i };
        return vec![(p[..i].iter().copied().chain([at]).collect(), 0), ([at].into_iter().chain(p[rest..].iter().copied()).collect(), reset)]
    }
    if i == 1 { return vec![(p, reset)] }
    vec![(p[..i].to_vec(), 0), (p[i - 1..].to_vec(), reset)]
}

/// One window's line over `from..now`: its stretches (`segs`, each with the reset it ran to), and the resets between them.
fn draw(line: &[Run], minutes: u64, from: u64, now: u64) -> (Vec<Value>, Vec<u64>) {
    let len = (now - from).max(1);
    let back: u64 = if minutes > 0 && minutes <= 1440 { 3600 } else { 86_400 }; let slack = (back / 12).max(GAP_S);
    let (mut segs, mut resets, mut cur): (Vec<Value>, Vec<u64>, Vec<(u64, f64, f64)>) = (vec![], vec![], vec![]);
    let mut opened = 0; // the index the open window's readings start at
    // how much of a reading the hour (the day) before it added; 0, which no client says anything of, where nobody looked then
    let added = |i: usize, opened: usize, at: u64| {
        let (r, t) = (&line[opened..=i], at.saturating_sub(back)); let is = line[i].pct();
        match stood(r, t, slack) { Some((_, was)) => is - was, None if t < r[0].t0() && opened > 0 && line[opened - 1].t1() + slack >= t => is, None => 0.0 }
    };
    let flush = |cur: &mut Vec<(u64, f64, f64)>, segs: &mut Vec<Value>, reset: u64| {
        for (p, reset) in idle(std::mem::take(cur), reset, minutes.saturating_mul(60)) { segs.push(json!({"reset":reset,"pts":points(&p, from, len)})) }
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
        // a reading that held is its two ends, so the curve is flat between them and a jump after it is where it was read
        cur.push((a, r.pct(), added(i, opened, a)));
        if b > a { cur.push((b, r.pct(), added(i, opened, b))) }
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
    let from = now.saturating_sub(len); let clock = Clock::of(zone, from, now + len);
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
            let reset = b["resets_at"].as_u64().filter(|r| *r > now && *r <= now.saturating_add(MAX_AHEAD_S)).unwrap_or(0);
            let mut line = h.lines.get(&format!("{hist}/{w}")).cloned().unwrap_or_default();
            // the reading on the card is on the chart too, whatever the file has
            let at = l["at"].as_u64().filter(|a| *a > 0 && *a <= now).unwrap_or(0);
            if at > 0 && line.last().map_or(true, |r| at > r.t1()) { line.push(Run(at, at, (used.clamp(0.0, 100.0) * 10.0).round() as u16, reset)) }
            if let Some(r) = line.first() { oldest = oldest.min(r.t0()) }
            let (segs, resets) = draw(&line, minutes, from, now);
            let cycle = cycle_of(&line);
            // the window is open and was read lately: only then does it have a pace, and a way to its reset
            let live = cycle.last().copied().filter(|r| (r.reset() == 0 || r.reset() > now) && now.saturating_sub(r.t1()) <= STALE_S);
            // an account is out by one of its windows, or by a start that failed: only a full window is what it waits for
            let (full, out) = (used >= 100.0, l["out"] == true || used >= 100.0);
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
            } else if full && reset > 0 { note = format!("Out until {}", crate::agents::rules::when(zone, reset, now)) }
            let pace = rate.filter(|_| !out).map(|v| if short { (v, "h") } else { (v * 24.0, "day") });
            let tone = match s(b, "tone") { "ok" if runs_out > 0 => "warn", t => t };
            let lead = leads(w, &bars);
            let slot = h.slots.get(&format!("{hist}|{}", if lead { f } else { "" })).copied().unwrap_or(NEUTRAL);
            // two accounts of one email are told apart by the name the person gave one of them
            let two = e["logins"].as_array().into_iter().flatten().any(|x| x["provider"] == l["provider"] && !s(x, "hist").is_empty() && h.known_as(s(x, "hist")) != hist);
            let (title, label) = (s(e, "title"), s(l, "label"));
            let who = if title == s(l, "title") { String::new() } else if two && !label.is_empty() && !label.eq_ignore_ascii_case(title) { format!("{title} · {label}") } else { title.to_string() };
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
            "from":from,"to":to,"xticks":ticks(&clock, from, to),"series":g.series})
    }).collect();
    // the first hours of a new install say why the line is short, and nothing is drawn that was not read
    let hint = if !out.is_empty() && now.saturating_sub(oldest) < 1800 && (h.counted == 0 || now.saturating_sub(h.counted) < 1800) { "Usage is read every 5 minutes. The line grows from here." } else { "" };
    if let Some(t) = tokens(h, people, &clock, now, frame, len) { out.push(t) }
    json!({"now":now,"frame":frame,"frames":FRAMES.iter().map(|f| f.0).collect::<Vec<_>>(),"tz":clock.0,"groups":out,"hint":hint})
}

/// The tokens and turns of each provider, in even steps of the person's clock over the range; the step still running is `proj` (dashed), as it is not over, or a lone
/// reading where there is none before it. A step is drawn when its middle is in the range; the total beside the name is of the range, to the quarter hour.
fn tokens(h: &History, people: &[Value], clock: &Clock, now: u64, frame: &str, len: u64) -> Option<Value> {
    let step: u64 = match frame { "5h" => 900, "24h" => 3600, _ => 6 * 3600 };
    let from = now.saturating_sub(len); let since = from.max(h.counted);
    let first = clock.floor(since, step); let start = if first + step / 2 < from { clock.next(first + 1, step) } else { first }; let running = clock.floor(now, step);
    let mut series = vec![]; let mut top = 0.0f64;
    for (pv, line) in &h.tokens {
        let sum = |a: u64, b: u64| line.iter().filter(|x| x.0 >= a && x.0 < b).fold((0u64, 0u64), |s, x| (s.0.saturating_add(x.1), s.1 + x.2 as u64));
        let (all, turns) = sum(since - since % BUCKET_S, now + 1);
        if turns == 0 { continue }
        let mut p = vec![]; let mut t = start;
        while t < running { let end = clock.next(t + 1, step); let (n, k) = sum(t, end); p.push((t + (end - t) / 2, n as f64, k as f64)); top = top.max(n as f64); t = end; }
        let (n, k) = sum(running, now + 1); top = top.max(n as f64);
        let live = if let Some(x) = p.last() { json!([[x.0, x.1], [now, n]]) } else { json!([]) };
        if p.is_empty() { p.push((now, n as f64, k as f64)) }
        let m = slopes(&p.iter().map(|x| (x.0 as f64, x.1)).collect::<Vec<_>>());
        let pts: Vec<Value> = p.iter().zip(m).map(|(x, m)| json!([x.0 - from, x.1 as u64, r3(m), x.2 as u64])).collect();
        // the colour of the provider's first account
        let slot = h.slots.iter().filter(|(a, _)| a.split(':').next() == Some(pv)).map(|(_, n)| *n).min().unwrap_or(NEUTRAL);
        let name = people.iter().flat_map(|e| e["logins"].as_array().into_iter().flatten()).find(|l| l["provider"] == pv.as_str() && l["kind"] != "sync").map(|l| s(l, "title").to_string()).unwrap_or_else(|| super::fallback::provider_name(pv));
        let id = format!("{pv}:/tokens");
        series.push(json!({"id":id,"ids":[id],"provider":pv,"name":name,"who":"","window":"","slot":slot,"main":true,"used":n,"text":human(all as f64),"tone":"","at":now,"reset":0,"resets":"","pace":"",
            "note":format!("{turns} {}", if turns == 1 { "turn" } else { "turns" }),"turns":k,"out_at":0,"segs":[{"reset":0,"pts":pts}],"resets_at":[],"proj":live}));
    }
    if series.is_empty() { return None }
    let mag = 10f64.powf(top.max(1.0).log10().floor());
    let max = [1.0, 2.0, 4.0, 5.0, 10.0].iter().map(|k| k * mag).find(|m| *m >= top).unwrap_or(top).max(4.0);
    let yticks: Vec<Value> = (0..=4).map(|i| { let v = max * i as f64 / 4.0; json!([v.round() as u64, human(v)]) }).collect();
    Some(json!({"id":"tokens","label":"Tokens","unit":"tokens","step":step,"max":max.round() as u64,"yticks":yticks,"from":from,"to":now + len * 3 / 100,"xticks":ticks(clock, from, now),"series":series}))
}

// ---- the file, and who writes it ----

struct Inner { h: Arc<History>, ready: bool, waiting: Vec<(Vec<Value>, u64)>, turns: Vec<(u64, Value)>, dirty: bool, saved: u64, saving: bool, keep: bool }
/// The one history of a hub's home. Readings that arrive while the file is read (or first filled from the log) wait for it, so they stay in order.
pub struct Book { path: PathBuf, me: Weak<Book>, inner: Mutex<Inner>, /** the log's lines this has been told of */ seen: AtomicU64 }
/// What is in a home's file: ours; nothing that can be used; or what is not this version's to replace (a later version's, one larger than ours can be, one that
/// cannot be read just now), which stays as it is.
enum Kept { Ours(History), Nothing, Foreign }
fn read(path: &Path) -> Kept {
    use std::io::Read;
    let mut b = vec![];
    let f = match std::fs::File::open(path) { Ok(f) => f, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Kept::Nothing, Err(_) => return Kept::Foreign };
    match f.take(MAX_FILE + 1).read_to_end(&mut b) { Ok(n) if n as u64 <= MAX_FILE => {} _ => return Kept::Foreign }
    #[derive(Deserialize)] struct Version { v: u32 }
    match serde_json::from_slice::<Version>(&b) { Ok(v) if v.v > 1 => Kept::Foreign, _ => serde_json::from_slice::<History>(&b).ok().filter(|h| h.v == 1).map_or(Kept::Nothing, Kept::Ours) }
}

impl Book {
    pub fn at(home: &Path) -> Arc<Book> {
        Arc::new_cyclic(|me| Book { path: home.join("usage-history.json"), me: me.clone(), seen: AtomicU64::new(0), inner: Mutex::new(Inner { h: Default::default(), ready: false, waiting: vec![], turns: vec![], dirty: false, saved: 0, saving: false, keep: true }) })
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> { self.inner.lock().unwrap_or_else(|e| e.into_inner()) }
    /// The file's history with what the log has after it (`fill`, which a home without a file gets all of its history from); a file that cannot be read is started
    /// again, never repaired. Blocking.
    pub fn open(&self, now: u64, fill: impl FnOnce(History) -> History) {
        let (kept, keep) = match read(&self.path) { Kept::Ours(h) => (h.sound(now), true), Kept::Nothing => (History::default(), true), Kept::Foreign => (History::default(), false) };
        let mut h = fill(kept); h.v = 1;
        let mut g = self.lock();
        if g.ready { return }
        for (p, at) in std::mem::take(&mut g.waiting) { h.note(&p); if h.ahead(at) { h.mend(at) } }
        // a turn committed while the log was read is in it too: its line says so
        for (line, e) in std::mem::take(&mut g.turns) { if line >= h.seq { h.count(&e); h.seq = line + 1 } }
        if h.counted == 0 { h.counted = now }
        g.h = Arc::new(h); g.ready = true; g.dirty = true; g.keep = keep;
        drop(g); self.save_soon(now);
    }
    /// The accounts by person, as just read.
    pub fn note(&self, people: Vec<Value>, now: u64) {
        let mut g = self.lock();
        if !g.ready { if g.waiting.len() < 256 { g.waiting.push((people, now)) } return }
        let h = Arc::make_mut(&mut g.h);
        h.room(now); let new = h.note(&people); if h.ahead(now) { h.mend(now) }
        g.dirty |= new;
        drop(g); self.save_soon(now);
    }
    /// The turn on a line of the log.
    fn turn(&self, line: u64, e: &Value) {
        let mut g = self.lock();
        // (all of them: one left out here would be left out for good, as the next file says its line is counted)
        if !g.ready { g.turns.push((line, e.clone())); return }
        if line < g.h.seq { return }
        let h = Arc::make_mut(&mut g.h); h.seq = line + 1; h.room(e["at"].as_u64().unwrap_or(0));
        if h.count(e) { g.dirty = true }
    }
    /// [`view`], of this history. Not for an async task: it may ask the system for the zone.
    pub fn view(&self, people: &[Value], zone: &str, now: u64, frame: &str) -> Value {
        let (h, ready) = { let g = self.lock(); (g.h.clone(), g.ready) };
        let mut v = view(&h, people, zone, now, frame); if !ready { v["filling"] = json!(true); v["hint"] = json!(""); } v
    }
    fn save_soon(&self, now: u64) {
        let (Some(me), Ok(rt)) = (self.me.upgrade(), tokio::runtime::Handle::try_current()) else { return };
        let h = {
            let mut g = self.lock();
            if !g.ready || !g.keep || !g.dirty || g.saving || now.saturating_sub(g.saved) < SAVE_EVERY_S && now >= g.saved { return }
            let seen = self.seen.load(Ordering::Acquire);
            let h = Arc::make_mut(&mut g.h); h.trim(now); h.seq = h.seq.max(seen);
            g.dirty = false; g.saving = true; g.saved = now; g.h.clone()
        };
        rt.spawn_blocking(move || { let ok = me.write(&h); let mut g = me.lock(); g.saving = false; if !ok { g.dirty = true } });
    }
    fn write(&self, h: &History) -> bool {
        match serde_json::to_vec(h).map_err(std::io::Error::other).and_then(|b| crate::ckpt::write_atomic(&self.path, &[&b])) { Ok(()) => true, Err(e) => { eprintln!("usage history: not written: {e}"); false } }
    }
}
impl Observer for Book {
    fn committed(&self, _hub: &Arc<Hub>, events: &[Value], first_seq: u32) { self.told(events, first_seq) }
    /// A thread or a bot moved here from another home brings its turns with it.
    fn imported(&self, _hub: &Arc<Hub>, events: &[Value], first_seq: u32) { self.told(events, first_seq) }
}
impl Book {
    /// `first_seq` counts the log's lines from 1; a line's place in it ([`History::seq`]) is from 0.
    fn told(&self, events: &[Value], first_seq: u32) {
        let first = (first_seq as u64).saturating_sub(1); let mut at = 0;
        for (i, e) in events.iter().enumerate() { if e["$"] == "TurnUsage" { self.turn(first + i as u64, e); at = at.max(e["at"].as_u64().unwrap_or(0)) } }
        self.seen.fetch_max(first + events.len() as u64, Ordering::AcqRel);
        if at > 0 { self.save_soon(crate::hub::now_ms() / 1000) }
    }
}

/// `h` with the readings and turns of the log's lines after the ones it has (`h.seq`): what was committed since its file was last written, or, for a home that has no
/// file yet, all the log's hot part still holds. The archived part of the log is never opened for it.
pub fn backfill(store: &crate::store::Store, mut h: History, now: u64) -> History {
    let from = now.saturating_sub(KEEP_S); let (hot, end) = (store.archived_lines(), store.len());
    let mut who = json!({}); // each provider's CLI login, as the last inventory said
    // a file from before this log was put in its place knows lines this one does not have: nothing of it is counted again
    let mut at = usize::try_from(h.seq).unwrap_or(end).min(end).max(hot);
    let _ = store.for_each_chunk(at, end, 2048, |i, lines| {
        for l in lines { fold(&mut h, &mut who, l, from) }
        at = i + lines.len(); Ok(())
    });
    h.seq = at as u64;
    if h.counted > 0 { h.counted = h.counted.max(from) }
    h.trim(now); h
}
fn fold(h: &mut History, who: &mut Value, line: &str, from: u64) {
    let turn = line.contains("\"TurnUsage\"");
    if !turn && !(line.contains("\"SettingSet\"") && (line.contains("\"allowance.") || line.contains("\"accounts.inventory\""))) { return }
    let Ok(e) = serde_json::from_str::<Value>(line) else { return };
    let at = e["at"].as_u64().unwrap_or(0); if at < from { return }
    if e["$"] == "TurnUsage" { h.count(&e); return }
    if turn && e["$"] != "SettingSet" { return }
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
        tokio::task::spawn_blocking(move || { let now = crate::hub::now_ms() / 1000; b.open(now, |h| backfill(&store, h, now)) });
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
        assert!(kept.len() <= 10, "{kept:?}"); assert_eq!((kept[0], *kept.last().unwrap()), (all[0], all[89]));
        for x in &all {
            let i = kept.iter().position(|k| k.0 >= x.0).unwrap(); let (a, b) = (kept[i.saturating_sub(1)], kept[i]);
            let y = if b.0 == a.0 { b.1 } else { a.1 + (b.1 - a.1) * (x.0 - a.0) as f64 / (b.0 - a.0) as f64 }; assert!((y - x.1).abs() <= 1.0, "{x:?} is off the line ({y})");
        }
        let (was, now) = ((T + 59 * 300, 21.0, 0.0), (T + 60 * 300, 40.0, 0.0)); assert!(kept.contains(&was) && kept.contains(&now), "the heavy turn is one step, where it was read: {kept:?}");
        assert!(telling(&all, 1800).windows(2).all(|w| w[1].1 == w[0].1 || w[1].0 - w[0].0 <= 2100), "a rising line keeps a reading every half hour");
        let climb: Vec<_> = telling(&all, LEAST_S).into_iter().filter(|x| (T + 6300..=T + 17_700).contains(&x.0)).collect();
        assert!(climb.len() > 5 && climb.windows(2).all(|w| { let per_hour = (w[1].1 - w[0].1) / (w[1].0 - w[0].0) as f64 * 3600.0; (4.0..10.0).contains(&per_hour) }), "6.6 percent an hour all the way, with no steps: {climb:?}");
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
        assert_eq!((h.slots[&format!("{a}|")], h.slots[&format!("{b}|")]), (1, 3), "the first is the colour of Claude's mark"); assert_eq!(h.slots.len(), 2, "a model's extra limit takes no colour of its own");
        h.note(&person("a@example.com", "org-1", T + 300, json!([bar("300", 6.0, 0)])));
        let with = hist_key("claude", "A@example.com", "ORG-1");
        assert_eq!((h.slots.get(&format!("{with}|")), h.lines[&format!("{with}/300")].len()), (Some(&1), 2));
        h.note(&person("a@example.com", "", T + 600, json!([bar("300", 7.0, 0)])));
        assert_eq!(h.lines[&format!("{with}/300")].len(), 3, "a login of it that names no organization is the same account");
        let v = view(&h, &two(T + 600, "a@example.com"), "", T + 600, "24h");
        let w = group(&v, "10080"); assert_eq!((w["series"][0]["main"].clone(), w["series"][1]["main"].clone(), w["series"][1]["slot"].clone()), (json!(true), json!(false), json!(1)));
        assert!(!serde_json::to_string(&h).unwrap().contains("example"), "the file names nobody");
        h.trim(T + KEEP_S + 1000); assert!(h.lines.is_empty() && h.slots.is_empty());
    }
    #[test] fn codex_windows_of_one_limit_are_told_apart_and_families_without_a_shared_window_each_lead() {
        let w = |scope: &str, m: Option<u64>| { let mut w = json!({"scope":scope}); if let Some(m) = m { w["window_minutes"] = json!(m) } window_key(&w) };
        assert_eq!((w("codex", Some(300)), w("codex", Some(10_080)), w("codex_mini", Some(300))), ("300".into(), "10080".into(), w("codex_mini", Some(300))));
        // a limit named by a provider alone is kept as a hash of its name: it may name a person
        let named = w("omp/person@example.com", Some(300)); assert!(named.starts_with("300.x") && named.len() == 15 && named != w("codex_mini", Some(300)), "{named}");
        assert_eq!((w("2880m", Some(2880)), w("2880m_gemini", Some(2880)), w("five_hour", Some(300))), ("2880".into(), "2880.gemini".into(), "300".into()));
        assert_eq!(w("seven_day", Some(u64::MAX)), "10080", "a length no window has is not one");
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
        // a turn at the start of the range is in its total also where its hour's middle is before the range
        let mut h = History::default(); for (at, n) in [(T + 3000, 30), (T + 4000, 5)] { h.count(&turn(at, n)); }
        let v = view(&h, &[], "", T + 2700 + 86_400, "24h"); let x = &group(&v, "tokens")["series"][0]; assert_eq!((x["note"].clone(), x["text"].clone(), x["segs"][0]["pts"][0].clone()), (json!("2 turns"), json!("35"), json!([2700, 5, -5.0, 1])), "{x}");
        // the first turns of a hub are a reading of the step they are in, with no way there from a nothing nobody counted
        let mut h = History::default(); h.count(&turn(T + 60, 900)); let v = view(&h, &[], "", T + 300, "24h"); let x = &group(&v, "tokens")["series"][0];
        assert_eq!((x["segs"].clone(), x["proj"].clone()), (json!([{"reset":0,"pts":[[86_400, 900, 0.0, 1]]}]), json!([])));
    }
    #[test] fn ticks_are_on_the_persons_hours() {
        let ticks = |zone: &str, a: u64, b: u64| super::ticks(&Clock::of(zone, a, b), a, b);
        assert_eq!(offset("", T), 0); assert_eq!((day(0), day(19_782), day(-1)), ("Jan 1".into(), "Feb 29".into(), "Dec 31".into()));
        let t = ticks("", T - 5 * 3600, T); assert_eq!(t.len(), 6); assert!(t.iter().all(|x| x.0 % 3600 == 0));
        let d = ticks("", T - 7 * 86_400, T); assert!(d.len() >= 7 && d.iter().all(|x| x.0 % 86_400 == 0 && x.1.contains(' ')), "{d:?}");
        if cfg!(unix) {
            // half past in UTC is a whole hour in Kolkata, and a range from ten past has the one twenty minutes on
            let k = ticks("Asia/Kolkata", T + 600, T + 600 + 5 * 3600); assert_eq!((offset("Asia/Kolkata", T), k.len(), k[0].0), (19_800, 5, T + 1800)); assert!(k.windows(2).all(|w| w[1].0 - w[0].0 == 3600));
            // the clocks went back in New York on 1 November 2026 at 06:00 UTC: one o'clock comes twice, and the day's quarters are still at 00, 06, 12 and 18
            let c = 1_793_512_800; let o = Clock::of("America/New_York", c - 86_400, c + 86_400); assert_eq!(o.0, [(c - 86_400, -14_400), (c, -18_000)]);
            assert_eq!(super::ticks(&o, c - 7200, c + 7200).iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["Nov 1", "01:00", "01:00", "02:00", "03:00"]);
            let night = c - 2 * 3600; assert_eq!((o.next(night + 1, 21_600), o.floor(c + 4 * 3600, 21_600), o.next(night, 21_600)), (night + 7 * 3600, night, night));
            assert_eq!(super::ticks(&o, c - 86_400, c + 86_400).iter().filter(|x| x.1.contains(' ')).count(), 2);
            // and forward on 14 March 2027 at 07:00 UTC: that night has five hours up to six o'clock
            let f = 1_805_007_600; let o = Clock::of("America/New_York", f - 86_400, f + 86_400); assert_eq!(o.0[1], (f, -14_400)); assert_eq!((o.floor(f - 1, 86_400), o.next(f - 7199, 21_600)), (f - 7200, f + 3 * 3600));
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
    #[test] fn a_reading_is_never_far_from_the_curve() {
        let near = |p: &[(u64, f64, f64)]| {
            let on = telling(p, LEAST_S); let m = slopes(&on.iter().map(|x| (x.0 as f64, x.1)).collect::<Vec<_>>());
            for x in p { let k = on.windows(2).position(|w| w[0].0 <= x.0 && x.0 <= w[1].0).unwrap(); let y = curve_at(on[k], m[k], on[k + 1], m[k + 1], x.0); assert!((y - x.1).abs() <= OFF, "{x:?} is drawn at {y}") }
            on.len()
        };
        // 20% is on the straight way from 0% to 40%, but the curve that turns flat at 40% would leave it at 25%
        assert_eq!(near(&[(T, 0.0, 0.0), (T + 300, 20.0, 0.0), (T + 600, 40.0, 0.0), (T + 900, 40.0, 0.0)]), 4);
        // up and down at every reading for a week: all of it, and not in the square of its length
        let p: Vec<_> = (0..MAX_RUNS as u64).map(|i| (T + i * 300, if i % 2 == 0 { 10.0 } else { 14.0 }, 0.0)).collect();
        let t = std::time::Instant::now(); assert_eq!(near(&p), p.len()); assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
    }
    #[test] fn a_full_history_makes_room_for_a_new_account() {
        let mut h = History::default(); for k in 0..MAX_LINES { h.put(format!("claude:{k}/300"), T, 1.0, 0); }
        let d = crate::plat::tmp::dir("usage-history-room"); let b = Book::at(&d); b.open(T, |_| h);
        let p = |at: u64| person("a@example.com", "", at, json!([bar("300", 40.0, at + 3600)]));
        b.note(p(T + 60), T + 60); assert_eq!(b.lock().h.lines.len(), MAX_LINES, "all of them still count");
        let late = T + KEEP_S + 600; b.note(p(late), late); assert_eq!(b.lock().h.lines.len(), 1); assert!(b.lock().dirty);
    }
    #[test] fn every_turn_told_while_the_log_is_read_is_counted_an_imported_one_too() {
        let d = crate::plat::tmp::dir("usage-history-many"); let b = Book::at(&d);
        let turn = |n: u64| json!({"$":"TurnUsage","provider":"codex","at":T,"input":n,"basis":"b","key":"k"});
        b.told(&(0..5000).map(|_| turn(1)).collect::<Vec<_>>(), 1); b.open(T, |h| h);
        b.told(&[json!({"$":"Other"}), turn(7)], 5001); // `committed` and `imported` both come here
        let g = b.lock(); assert_eq!((g.h.tokens["codex"][0].1, g.h.tokens["codex"][0].2, g.h.seq), (5007, 5001, 5002));
    }
    #[test] fn two_accounts_of_one_email_are_two_named_lines_that_go_on_from_the_log() {
        let al = |used: u64| json!({"state":"ok","at":T - 600,"email":"sam@example.com","windows":[{"scope":"codex","window_minutes":300,"used_percent":used}]});
        let set = |k: &str, v: Value, at: u64| json!({"$":"SettingSet","key":k,"value":v.to_string(),"at":at}).to_string(); let who = json!({"state":"known","email":"sam@example.com","plan":"pro","account":"acct-1","org":""});
        let (mut h, mut w) = (History::default(), json!({}));
        fold(&mut h, &mut w, &set("accounts.inventory", json!({"defaultLogin":{"codex":who},"profiles":[]}), T - 700), 0); fold(&mut h, &mut w, &set("allowance.codex", al(10), T - 600), 0);
        assert_eq!(h.lines.len(), 1);
        let mut now = al(20); now["at"] = json!(T - 60); let mut other = al(70); other["at"] = json!(T - 60);
        let p = super::super::accounts_people::people(&json!({"default_login":{"codex":who},"default_allowance_codex":now,"profiles":[{"id":"b","provider":"codex","label":"Work","state":"connected","epoch":1,"identity":{"email":"sam@example.com","account":"acct-2"},"allowance":other}]}), "", T);
        h.note(&p); let v = view(&h, &p, "", T, "24h"); let s = group(&v, "300")["series"].as_array().unwrap().clone();
        assert_eq!(s.iter().map(|s| (s["who"].as_str().unwrap(), s["used"].as_f64().unwrap(), s["segs"][0]["pts"].as_array().unwrap().len())).collect::<Vec<_>>(), [("sam@example.com", 20.0, 2), ("sam@example.com · Work", 70.0, 1)], "the login's line goes on from the log's reading");
        assert_ne!(s[0]["slot"], s[1]["slot"]);
        // a sync token names no organization: it is the same account, and needs no name to be told by
        let c = |kind: &str, org: &str, label: &str| json!({"provider":"claude","title":"Claude","kind":kind,"hist":hist_key("claude", "a@example.com", org),"at":T,"out":false,"label":label,"bars":[bar("300", 10.0, T + 3600)]});
        let p = vec![json!({"key":"a@example.com","title":"a@example.com","logins":[c("cli", "o", ""), c("sync", "", "Laptop")]})]; let mut h = History::default(); h.note(&p); let v = view(&h, &p, "", T, "24h");
        assert_eq!(group(&v, "300")["series"].as_array().unwrap().iter().map(|s| s["who"].as_str().unwrap()).collect::<Vec<_>>(), ["a@example.com"]);
    }
    #[test] fn only_a_full_window_says_how_long_an_account_is_out() {
        let mut p = person("a@example.com", "", T, json!([bar("300", 100.0, T + 3600), bar("10080", 20.0, T + 400_000)])); p[0]["logins"][0]["out"] = json!(true);
        let v = view(&History::default(), &p, "", T, "24h"); let note = |id: &str| group(&v, id)["series"][0]["note"].as_str().unwrap().to_string();
        assert!(note("300").starts_with("Out until "), "{}", note("300")); assert_eq!(note("10080"), "", "the week is not what it waits for");
    }
    #[test] fn a_gap_is_no_reading_for_a_pace_or_a_rise() {
        let mut h = History::default(); let key = format!("{}/300", hist_key("claude", "a@example.com", "")); let reset = T + 5400;
        // 10% three hours ago, then nobody looked until it was 70%
        for k in 0..4 { h.put(key.clone(), T - 3 * 3600 - 900 + k * 300, 10.0, reset); } h.put(key.clone(), T, 70.0, reset);
        let p = person("a@example.com", "", T, json!([bar("300", 70.0, reset)])); let v = view(&h, &p, "", T, "24h"); let x = &group(&v, "300")["series"][0];
        assert_eq!((x["pace"].clone(), x["note"].clone(), x["out_at"].clone()), (json!("+20%/h"), json!("On pace for 100% at the reset"), json!(0)), "60% in the three hours between the two readings");
        assert_eq!(x["segs"][1]["pts"], json!([[86_400, 70.0, 0.0, 0.0]]), "nobody knows how much of it was the last hour's");
        // not read for over an hour: what it was, and no pace now
        let late = view(&h, &p, "", T + 4000, "24h"); let x = &group(&late, "300")["series"][0]; assert_eq!((x["pace"].clone(), x["note"].clone(), x["proj"].clone()), (json!(""), json!(""), json!([])));
    }
    #[test] fn what_held_is_flat_up_to_where_it_ended() {
        let mut h = History::default(); let key = format!("{}/10080", hist_key("claude", "a@example.com", "")); let reset = T + 86_400;
        for k in 0..13 { h.put(key.clone(), T - 7200 + k * 300, 10.0, reset); } h.put(key.clone(), T - 3300, 60.0, reset);
        let v = view(&h, &person("a@example.com", "", T - 3300, json!([bar("10080", 60.0, reset)])), "", T, "7d"); let from = T - 7 * 86_400;
        let pts: Vec<(i64, f64)> = group(&v, "10080")["series"][0]["segs"][0]["pts"].as_array().unwrap().iter().map(|p| (p[0].as_i64().unwrap() + from as i64 - T as i64, p[1].as_f64().unwrap())).collect();
        assert_eq!(pts, [(-7200, 10.0), (-3600, 10.0), (-3300, 60.0)], "an hour at 10%, then the jump in the five minutes it was read in");
    }
    #[test] fn a_provider_s_nonsense_and_a_wrong_clock_do_no_harm() {
        let mut h = History::default(); let who = hist_key("claude", "a@example.com", ""); let key = format!("{who}/300");
        assert!(!h.put(key.clone(), T, f64::NAN, 0)); h.put(key.clone(), T, 250.0, u64::MAX); assert_eq!(h.lines[&key], [Run(T, T, 1000, 0)], "in bounds, and no reset that far off");
        for (w, used, reset) in [("300", 1e300, u64::MAX), ("18446744073709551615", 5.0, u64::MAX), ("0", 5.0, 1), ("x.y", -4.0, T + 1)] { let p = person("a@example.com", "", T + 300, json!([bar(w, used, reset)])); h.note(&p); for f in ["5h", "24h", "7d", ""] { view(&h, &p, "", T + 400, f); view(&h, &p, "", 5, f); } }
        for n in [u64::MAX, u64::MAX] { h.count(&json!({"$":"TurnUsage","provider":"codex","at":T,"input":n,"output":n,"basis":"b","key":"k"})); } view(&h, &[], "", T + 400, "7d");
        for k in 0..300 { h.put(format!("claude:{k}/300"), T, 1.0, 0); h.count(&json!({"$":"TurnUsage","provider":format!("p{k}"),"at":T,"input":1,"basis":"b","key":"k"})); }
        assert_eq!((h.lines.len(), h.tokens.len()), (MAX_LINES, MAX_PROVIDERS)); assert!(h.slots.len() <= MAX_LINES + MAX_PROVIDERS);
        // read while the clock was a year ahead: gone once it is right, so readings are taken again
        let mut h = History::default(); h.put(key.clone(), T, 5.0, 0); h.put(key.clone(), T + 31_536_000, 6.0, 0); assert!(!h.put(key.clone(), T + 300, 7.0, 0)); assert!(h.ahead(T + 300)); h.mend(T + 300); assert!(!h.ahead(T + 300) && h.put(key.clone(), T + 300, 7.0, 0)); assert_eq!(h.lines[&key].len(), 2);
        // a file somebody edited: only what could have been read stays
        let bad = History { v: 1, lines: [(key.clone(), vec![Run(T - 600, T - 900, 5, 0), Run(T - 600, T - 300, 50, u64::MAX), Run(T - 600, T - 300, 50, 0), Run(T - 500, T, 60, 0), Run(T - 100, T, 5000, 0), Run(T - 100, T, 70, T + 60)])].into(), slots: [(format!("{who}|"), 77), (format!("{who}|gone"), 2)].into(), tokens: [("codex".into(), vec![Bucket(T, 5, 1), Bucket(T, 5, 1), Bucket(T - 900, 5, 1), Bucket(T + 7, 5, 1)])].into(), counted: u64::MAX, seq: 0 };
        let good = bad.sound(T); assert_eq!((good.lines[&key].clone(), good.tokens["codex"].clone(), good.slots.len(), good.counted), (vec![Run(T - 600, T - 300, 50, 0), Run(T - 100, T, 70, T + 60)], vec![Bucket(T, 5, 1)], 0, T));
    }
    #[test] fn a_turn_is_counted_once_over_a_first_start_and_a_restart() {
        let d = crate::plat::tmp::dir("usage-history-turns"); let turn = |n: u64| json!({"$":"TurnUsage","provider":"codex","at":T,"input":n,"basis":"b","key":"k"}); let sum = |b: &Book| b.lock().h.tokens.get("codex").map_or(0, |l| l.iter().map(|b| b.1).sum::<u64>());
        // committed while the log was read: line 4 was in what was read, line 5 was not
        let b = Book::at(&d); b.turn(4, &turn(10)); b.turn(5, &turn(100)); b.open(T, |mut h| { h.count(&turn(10)); h.seq = 5; h }); assert_eq!((sum(&b), b.lock().h.seq), (110, 6));
        b.turn(6, &turn(1000)); b.turn(6, &turn(1000)); assert_eq!(sum(&b), 1110);
        // written before line 6: the next start has it from the log, and only it
        let mut h = (*b.lock().h).clone(); h.seq = 6; h.tokens.get_mut("codex").unwrap()[0].1 = 110; assert!(b.write(&h));
        let again = Book::at(&d); again.open(T, |mut h| { assert_eq!(h.seq, 6); h.count(&turn(1000)); h.seq = 7; h }); assert_eq!(sum(&again), 1110);
        // a later version's file is left as it is, and nothing is written over it
        let f = d.join("usage-history.json"); std::fs::write(&f, r#"{"v":2,"lines":[],"more":true}"#).unwrap(); let rt = tokio::runtime::Runtime::new().unwrap(); let _in = rt.enter();
        let old = Book::at(&d); old.open(T, |h| h); old.turn(1, &turn(1)); old.save_soon(T + 9000); assert_eq!((sum(&old), old.lock().saving), (1, false)); assert!(std::fs::read_to_string(&f).unwrap().contains("more"));
        // one too large to be ours is not read in
        std::fs::File::create(&f).unwrap().set_len(MAX_FILE + 2).unwrap(); let old = Book::at(&d); old.open(T, |h| h); old.turn(1, &turn(1)); old.save_soon(T + 9000); assert!(matches!(read(&f), Kept::Foreign) && !old.lock().saving, "nor written over"); assert_eq!(std::fs::metadata(&f).unwrap().len(), MAX_FILE + 2);
        // one that does not say which turns it has would have them counted again: made again from the log
        std::fs::write(&f, r#"{"v":1,"lines":{},"slots":{},"tokens":{"codex":[[1800000000,5,1]]},"counted":1800000000}"#).unwrap(); assert!(matches!(read(&f), Kept::Nothing));
    }
    #[test] fn readings_wait_for_the_file_and_a_restart_reads_it_back() {
        let d = crate::plat::tmp::dir("usage-history"); let p = person("a@example.com", "", T, json!([bar("300", 40.0, T + 3600)]));
        let b = Book::at(&d); b.note(p.clone(), T);
        assert_eq!(group(&b.view(&p, "", T, "5h"), "300")["series"][0]["slot"], NEUTRAL, "still reading the file"); assert_eq!(b.view(&p, "", T, "5h")["filling"], true);
        b.open(T, |h| h); assert!(b.view(&p, "", T, "5h").get("filling").is_none()); assert_eq!(group(&b.view(&p, "", T, "5h"), "300")["series"][0]["slot"], 1);
        let h = b.lock().h.clone(); assert!(b.write(&h));
        let again = Book::at(&d); again.open(T, |kept| { assert_eq!(kept, *h, "the file's, for the log to add to"); kept }); assert_eq!(again.lock().h, h);
        std::fs::write(d.join("usage-history.json"), b"{torn").unwrap(); let torn = Book::at(&d); torn.open(T, |h| h); assert!(torn.lock().h.lines.is_empty());
    }
}
