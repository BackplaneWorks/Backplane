//! The composer's token chip and the Context panel behind it (`usage`): what the thread holds in its context now, what its turns cost and, for a bot's chat,
//! what feeds each turn and what its side lanes ran. Read from the settings the agents lane and the fold write (`usage.<t>`, `turn.last.<t>`, `turn.live.<t>`,
//! `tok.<epoch>.t.<t>`, `.td.` the thread's day, `.tr.` its last turns, `.bl.` a mailroom lane's day; `turn.speed.<t>`, `turn.models.<t>`).
use serde_json::{json, Value};

fn part(v: &str, i: usize) -> u64 { v.split('/').nth(i).and_then(|s| s.parse().ok()).unwrap_or(0) }
/// Ts.num: 1234567 as "1,234,567".
pub fn num(n: u64) -> String { let s = n.to_string(); let mut o = String::new(); for (i, c) in s.chars().enumerate() { if i > 0 && (s.len() - i) % 3 == 0 { o.push(',') } o.push(c) } o }
fn pct(part: u64, whole: u64) -> String { format!("{}%", part * 100 / whole.max(1)) }
/// Tk.usd: nano-dollars, to the cent from $1, else to a hundredth of a cent.
pub fn usd(c: u64) -> String { if c >= 1_000_000_000 { format!("${}.{:02}", num(c / 1_000_000_000), (c % 1_000_000_000) / 10_000_000) } else { format!("$0.{:04}", c / 100_000) } }
fn tenths(x10: u64) -> String { format!("{}.{}", x10 / 10, x10 % 10) }
/// Ts.secs: milliseconds as "1.4 s" or "2m 05s"
fn secs(ms: u64) -> String { if ms < 60000 { format!("{} s", tenths(ms / 100)) } else { format!("{}m {:02}s", ms / 60000, (ms % 60000) / 1000) } }
/// Ts.rate: output tokens a second, to a tenth
fn rate(out: u64, ms: u64) -> String { format!("{} tok/s", tenths(out * 10000 / ms.max(1))) }
/// Use.tokens: 950, 5.9k, 62k, 1.2M, 4.6B
pub fn short(n: u64) -> String {
    let t = |x10: u64| if x10 % 10 == 0 { (x10 / 10).to_string() } else { format!("{}.{}", x10 / 10, x10 % 10) };
    if n < 1000 { n.to_string() }
    else if n < 9950 { t((n + 50) / 100) + "k" }
    else if n < 999_500 { ((n + 500) / 1000).to_string() + "k" }
    else if n < 9_950_000 { t((n + 50_000) / 100_000) + "M" }
    else if n < 999_500_000 { ((n + 500_000) / 1_000_000).to_string() + "M" }
    else if n < 9_950_000_000 { t((n + 50_000_000) / 100_000_000) + "B" }
    else if n < 999_500_000_000 { ((n + 500_000_000) / 1_000_000_000).to_string() + "B" }
    else if n < 9_950_000_000_000 { t((n + 50_000_000_000) / 100_000_000_000) + "T" }
    else { ((n.saturating_add(500_000_000_000)) / 1_000_000_000_000).to_string() + "T" }
}

/// Computes `(added_cost_nano, any_estimated, any_repriced)` for historical unpriced turns in `mixes` when `price_fn` knows their model's rate.
fn repriced_mix_delta_multi(mixes: &[&str], price_fn: Option<&dyn Fn(&str, u64, u64, u64, u64) -> Option<u64>>) -> (u64, bool, bool) {
    let Some(est_fn) = price_fn else { return (0, false, false) };
    let (mut added, mut est, mut any) = (0u64, false, false);
    let mut raw_buf = String::new();
    for mix in mixes {
        for l in mix_iter(mix) {
            if l.unpriced_tokens == 0 { continue }
            let raw: &str = if l.mo.is_empty() || l.mo == "default" {
                l.pv
            } else {
                raw_buf.clear();
                raw_buf.push_str(l.pv);
                raw_buf.push('|');
                raw_buf.push_str(l.mo);
                raw_buf.as_str()
            };
            if let Some(full_est) = est_fn(raw, l.input, l.cread, l.cwrite, l.output) {
                let tok = l.input + l.cread + l.cwrite + l.output;
                let add = if l.cost_turns == 0 || l.est_turns > 0 {
                    full_est.saturating_sub(l.cost)
                } else if tok > 0 {
                    ((full_est as u128) * (l.unpriced_tokens as u128) / (tok as u128)) as u64
                } else { 0 };
                added = added.saturating_add(add);
                est = true;
                any = true;
            }
        }
    }
    (added, est, any)
}

/// The composer's token button (0.14's Ts.chip): the thread's tokens, its cost and the context held, each only once known ("18k tok · $0.0123 · ctx 9%"), "" for none.
/// `tv` and `usage` as in `sections`; `live` the running turn's "in/cread/cwrite/out/cost" so far (agents/lines.rs, "" when none), counted in at once:
/// its cost is an estimate ("~$0.0150"), or "+" after the counted cost while no result has priced the turn's model yet.
/// `mix` the thread's turns by agent and model (`mix_lines`): a cost Backplane estimated is "~" too, and one that leaves out unpriced tokens "+".
pub fn chip(usage: &str, tv: &str, live: &str, mix: &str) -> String {
    let (used, window) = (part(usage, 0), part(usage, 1));
    let lt = part(live, 0) + part(live, 1) + part(live, 2) + part(live, 3);
    let lc = live.split('/').nth(4).filter(|c| !c.is_empty()).map(|_| part(live, 4));
    let (est, unpriced) = mix_flags(mix);
    let mut v = vec![];
    if part(tv, 0) > 0 || lt > 0 { v.push(format!("{} tok", short(part(tv, 1) + part(tv, 2) + part(tv, 3) + part(tv, 4) + lt))) }
    if part(tv, 7) > 0 || lc.is_some() {
        let (live_est, live_open) = (lt > 0 && lc.is_some(), lt > 0 && lc.is_none());
        v.push(format!("{}{}{}", if est || live_est { "~" } else { "" }, money(part(tv, 6) + if lt > 0 { lc.unwrap_or(0) } else { 0 }), if unpriced || live_open { "+" } else { "" }))
    }
    if used > 0 { v.push(if window == 0 { format!("{} ctx", short(used)) } else { format!("ctx {}", pct(used, window)) }) }
    v.join(" · ")
}

/// Composer chip aligned with the Context popover (`usage()`): applies the same `price_fn` historical re-pricing and omits the noisy trailing `+`
/// for historical unpriced tokens (keeping `+` only while an in-flight running turn has no rate yet).
pub fn chip_with_prices(usage: &str, tv: &str, live: &str, mix: &str, price_fn: Option<&dyn Fn(&str, u64, u64, u64, u64) -> Option<u64>>) -> String {
    chip_with_prices_mixes(usage, tv, live, &[mix], price_fn)
}

/// Like `chip_with_prices`, accepting multiple mix slices directly to avoid concatenating `self_mix` and `kid_mix`.
pub(crate) fn chip_with_prices_mixes(usage: &str, tv: &str, live: &str, mixes: &[&str], price_fn: Option<&dyn Fn(&str, u64, u64, u64, u64) -> Option<u64>>) -> String {
    let (used, window) = (part(usage, 0), part(usage, 1));
    let lt = part(live, 0) + part(live, 1) + part(live, 2) + part(live, 3);
    let lc = live.split('/').nth(4).filter(|c| !c.is_empty()).map(|_| part(live, 4));
    let (est_mix, _) = mix_flags_multi(mixes);
    let (repriced_add, repriced_est, any_repriced) = repriced_mix_delta_multi(mixes, price_fn);
    let mut v = vec![];
    if part(tv, 0) > 0 || lt > 0 { v.push(format!("{} tok", short(part(tv, 1) + part(tv, 2) + part(tv, 3) + part(tv, 4) + lt))) }
    if part(tv, 7) > 0 || any_repriced || lc.is_some() {
        let (live_est, live_open) = (lt > 0 && lc.is_some(), lt > 0 && lc.is_none());
        let total_cost = part(tv, 6).saturating_add(repriced_add).saturating_add(if lt > 0 { lc.unwrap_or(0) } else { 0 });
        v.push(format!("{}{}{}", if est_mix || repriced_est || live_est { "~" } else { "" }, money(total_cost), if live_open { "+" } else { "" }))
    }
    if used > 0 { v.push(if window == 0 { format!("{} ctx", short(used)) } else { format!("ctx {}", pct(used, window)) }) }
    v.join(" · ")
}

/// Use.human: 4, 950, 4.9k, 95.3k, 312k, 2.24M, 12.3M, 4.63B (the panel's figures; the exact count is in the tip)
pub fn human(n: u64) -> String {
    let d = |x: f64, p: usize| { let s = format!("{x:.p$}"); if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s } };
    let f = n as f64;
    if n < 1000 { n.to_string() }
    else if n < 99_950 { d(f / 1e3, 1) + "k" }
    else if n < 999_500 { d(f / 1e3, 0) + "k" }
    else if n < 9_995_000 { d(f / 1e6, 2) + "M" }
    else if n < 99_950_000 { d(f / 1e6, 1) + "M" }
    else if n < 999_500_000 { d(f / 1e6, 0) + "M" }
    else if n < 9_995_000_000 { d(f / 1e9, 2) + "B" }
    else if n < 99_950_000_000 { d(f / 1e9, 1) + "B" }
    else if n < 999_500_000_000 { d(f / 1e9, 0) + "B" }
    else if n < 9_995_000_000_000 { d(f / 1e12, 2) + "T" }
    else if n < 99_950_000_000_000 { d(f / 1e12, 1) + "T" }
    else { d(f / 1e12, 0) + "T" }
}
/// Model.nice: "claude-fable-5-2[1m]" as ("Fable 5.2", "1M"): the family and version, and the window a `[..]` suffix names
pub fn model_nice(model: &str) -> (String, String) {
    let m = model.split('|').last().unwrap_or(model);
    let (base, tag) = match m.find('[') { Some(i) => (&m[..i], m[i + 1..].trim_end_matches(']')), None => (m, "") };
    (if base.is_empty() || base == "default" { "Default model".into() } else { super::keys::model_short(base) }, tag.to_uppercase())
}
pub(crate) fn ago_str(now: u64, at: u64) -> String { ago(now, at) }
fn ago(now: u64, at: u64) -> String { let s = now.saturating_sub(at); match s { 0..=89 => "just now".into(), 90..=5399 => format!("{} min ago", (s + 30) / 60), 5400..=129_599 => format!("{} h ago", (s + 1800) / 3600), _ => { let d = (s + 43_200) / 86_400; format!("{d} day{} ago", if d == 1 { "" } else { "s" }) } } }
/// Use.money: the panel's cost, to the cent from 10 cents (the exact figure is in its tip), else as `usd`
pub fn money(c: u64) -> String { if c >= 100_000_000 { let cents = c.saturating_add(5_000_000) / 10_000_000; format!("${}.{:02}", num(cents / 100), cents % 100) } else { usd(c) } }

/// A bot's chat, for its panel: what feeds each of its turns and what ran beside it. Only what is true of this bot is filled in.
#[derive(Default)]
pub struct Bot {
    pub name: String,
    /// the uberbot: mail, routines and reports are triaged in lanes of their own
    pub uber: bool,
    /// the mailroom files its routines (`mail.on`, or the uberbot): they do not run in this chat
    pub routines_filed: bool,
    /// its memories: (kind, characters of its <memory> line)
    pub mems: Vec<(String, u64)>,
    /// handovers waiting for its next turn: (why, text)
    pub waiting: Vec<(String, String)>,
    /// its lanes' day ("<day>|<totals>|<provider>|<account id>" as the fold keeps it, `tok.bl.`) with the account's name: (lane, value, account)
    pub lanes: Vec<(String, String, String)>,
    /// its lanes' all-time per-model mix (`tok.bm.<bot>|<lane>`): (lane, mix) where lane is "runs" | "routines" | "office"
    pub role_mix: Vec<(String, String)>,
}
/// What the panel reads for one thread (each a setting's text as the agents lane or the fold wrote it).
#[derive(Default)]
pub struct In<'a> {
    pub provider: &'a str, pub model: &'a str, pub usage: &'a str, pub last: &'a str, pub tv: &'a str, pub speed: &'a str, pub models: &'a str,
    /// the speed dial's mode the last turn ran at (`turn.tier.<thread>`, agents/speed.rs): "" Normal
    pub tier: &'a str,
    /// the running turn's numbers so far ("" when no turn runs)
    pub live: &'a str,
    /// the thread's last turns ("tok/cost/ctx[/at/model] ..." `tok.tr.`) and its day ("<day>|<totals>|" `tok.td.`), and today's day
    pub ring: &'a str, pub today: &'a str, pub day: &'a str,
    /// when its session last began afresh, and when it was last handed the conversation and why (0: never)
    pub began: u64, pub handed: (u64, &'a str), pub now: u64, pub running: bool,
    pub bot: Option<Bot>,
    /// the tasks this thread delegated (and theirs): their totals summed as `tv` is, how many (present/keys.rs `task_tree`), and their lines by
    /// agent and model as `mix`; ("", 0, "") for none
    pub tasks: (String, usize, String),
    /// the thread's turns by agent and model (`tok.tm.<t>`, state/fam.rs `mix_add`)
    pub mix: &'a str,
    /// real wall-time duration (ms) of the last completed turn (`state/ext.rs`), 0 when unknown
    pub last_dur_ms: u64,
    /// optional price estimator `(model, input, cread, cwrite, output) -> Option<nano_usd>` for re-pricing historical unpriced turns
    pub price_fn: Option<&'a dyn Fn(&str, u64, u64, u64, u64) -> Option<u64>>,
    /// the thread's configured reasoning effort (`effort.<t>`, "" for provider default)
    pub effort: &'a str,
    /// lowest remaining percentage across applicable plan quota windows (None when unknown)
    pub quota_left: Option<u64>,
    /// label of that binding quota window (e.g. "5-hour", "Weekly")
    pub quota_window: &'a str,
    /// formatted reset time for that quota window ("" when unknown)
    pub quota_reset: &'a str,
    /// whether automatic unattended Quota Stop is enabled in Settings
    pub quota_stop_on: bool,
}
/// Totals ("turns/in/cread/cwrite/out/reasoning/cost/costs known/tokens known", state/fam.rs `tok_add`) of several threads, added field by field.
pub fn tv_sum(vs: &[&str]) -> String {
    let mut sums: Vec<u64> = Vec::with_capacity(9);
    let mut any_nonempty = false;
    for v in vs {
        if v.is_empty() { continue }
        any_nonempty = true;
        for (i, seg) in v.split('/').enumerate() {
            if i == sums.len() {
                sums.push(0);
            }
            if let Ok(val) = seg.parse::<u64>() {
                sums[i] += val;
            }
        }
    }
    if !any_nonempty { return String::new() }
    use std::fmt::Write as _;
    let mut out = String::with_capacity(sums.len() * 8);
    for (i, val) in sums.iter().enumerate() {
        if i > 0 { out.push('/'); }
        let _ = write!(&mut out, "{val}");
    }
    out
}

/// Zero-allocation borrowed view of one `tok.tm.*` line (`<pv>[|<mo>]\t<t0>/<t1>/.../<t10>`).
pub(crate) struct MixLineRef<'a> {
    pub pv: &'a str,
    pub mo: &'a str,
    pub turns: u64,
    pub input: u64,
    pub cread: u64,
    pub cwrite: u64,
    pub output: u64,
    pub cost: u64,
    pub cost_turns: u64,
    pub tok_turns: u64,
    pub est_turns: u64,
    pub unpriced_tokens: u64,
}

/// Zero-allocation iterator over `tok.tm.*` lines, parsing all numeric fields in a single pass.
pub(crate) fn mix_iter(mix: &str) -> impl Iterator<Item = MixLineRef<'_>> {
    mix.split('\n').filter_map(|l| {
        let (k, v) = l.split_once('\t')?;
        let (pv, mo) = k.split_once('|').unwrap_or((k, ""));
        let mut f = [0u64; 11];
        for (i, seg) in v.split('/').take(11).enumerate() {
            if let Ok(n) = seg.parse::<u64>() {
                f[i] = n;
            }
        }
        Some(MixLineRef {
            pv,
            mo,
            turns: f[0],
            input: f[1],
            cread: f[2],
            cwrite: f[3],
            output: f[4],
            cost: f[6],
            cost_turns: f[7],
            tok_turns: f[8],
            est_turns: f[9],
            unpriced_tokens: f[10],
        })
    })
}

/// Tok.mix (state/fam.rs `mix_add`): a thread's lines as (provider, model, its totals as `tv`, turns Backplane priced, tokens no one priced).
pub fn mix_lines(mix: &str) -> Vec<(String, String, String, u64, u64)> {
    mix.split('\n').filter_map(|l| { let (k, v) = l.split_once('\t')?; let (pv, mo) = k.split_once('|').unwrap_or((k, ""));
        Some((pv.to_string(), mo.to_string(), v.split('/').take(9).collect::<Vec<_>>().join("/"), part(v, 9), part(v, 10))) }).collect()
}

fn mix_flags_multi(mixes: &[&str]) -> (bool, bool) {
    let (mut est, mut unp) = (false, false);
    for mix in mixes {
        for l in mix_iter(mix) {
            if l.est_turns > 0 { est = true; }
            if l.unpriced_tokens > 0 { unp = true; }
            if est && unp { return (true, true) }
        }
    }
    (est, unp)
}

/// Whether any of a thread's costs is Backplane's estimate, and whether it has tokens no one priced.
pub fn mix_flags(mix: &str) -> (bool, bool) { mix_flags_multi(&[mix]) }
/// A total's cost as the panel says it: "~" when Backplane estimated some of it; "—" when nothing was priced. Never appends "+ unpriced" inline.
fn cost_words_clean(cost: u64, priced: bool, est: bool) -> String {
    if !priced { return "—".into() }
    format!("{}{}", if est { "~" } else { "" }, money(cost))
}
/// An agent's name for a person ("antigravity" is "Antigravity"); settings/fallback.rs `provider_name` says the same.
pub fn agent_name(p: &str) -> String { match p { "claude" => "Claude".into(), "codex" => "Codex".into(), "antigravity" => "Antigravity".into(), "grok" => "Grok".into(), "muse" => "Muse".into(), "opencode" => "OpenCode".into(), "pi" => "Pi".into(), "omp" => "Oh My Pi".into(), x => x.into() } }
pub fn totals(tv: &str) -> (u64, u64) { (part(tv, 1) + part(tv, 2) + part(tv, 3) + part(tv, 4), part(tv, 6)) }
/// Tone.ctx: how a context reading reads as it fills ("" fine, "warn" from 60%, "bad" from 85%)
pub fn ctx_tone(pct: u64) -> &'static str { if pct >= 85 { "bad" } else if pct >= 60 { "warn" } else { "" } }
/// Ctx.runway: whole turns left at the context's recent growth (the last eight readings after a turn), None when it does not grow
fn runway(ring: &str, used: u64, window: u64) -> Option<u64> {
    let xs: Vec<u64> = ring.split(' ').filter(|x| !x.is_empty()).map(|x| part(x, 2)).filter(|x| *x > 0).collect();
    let xs = &xs[xs.len().saturating_sub(8)..];
    // the context shrank since (a new session, a compaction): the past rate says nothing about it
    if xs.len() < 3 || window <= used || xs.last().map_or(false, |l| used < *l) { return None }
    let (a, b) = (xs[0], xs[xs.len() - 1]);
    if b <= a { return None }
    let grow = (b - a) / (xs.len() as u64 - 1);
    (grow > 0).then(|| (window - used) / grow)
}
fn parts_of(i: u64, r: u64, w: u64, o: u64, kn: &str) -> Value {
    let all = (i + r + w + o).max(1) as f64;
    let p = |key: &str, label: &str, n: u64, k: char| json!({"key": key, "label": label, "short": if kn.is_empty() || kn.contains(k) { human(n) } else { "—".into() }, "exact": format!("{} tokens", num(n)), "frac": n as f64 / all});
    json!([p("input", "Input", i, 'i'), p("cread", "Cache read", r, 'r'), p("cwrite", "Cache write", w, 'w'), p("output", "Output", o, 'o')])
}
/// Build the `"This turn so far"` entry for a running turn's `turn.live.*` reading (`None` when zero tokens).
pub(crate) fn live_turn_json(live: &str) -> Option<Value> {
    let lv = [part(live, 0), part(live, 1), part(live, 2), part(live, 3)];
    let sum = lv[0] + lv[1] + lv[2] + lv[3];
    if sum == 0 { return None; }
    let cost = match live.split('/').nth(4).filter(|c| !c.is_empty()) {
        Some(_) => format!("~{}", money(part(live, 4))),
        None => String::new(),
    };
    Some(json!({
        "title": "This turn so far",
        "live": true,
        "parts": parts_of(lv[0], lv[1], lv[2], lv[3], ""),
        "total": human(sum),
        "totalTip": format!("{} tokens", num(sum)),
        "cost": cost,
        "costTip": if cost.is_empty() { "Priced when the turn ends".to_string() } else { "An estimate at this session's rate for the model, until the turn's result prices it".into() },
        "meta": "",
    }))
}

/// The Context panel (the composer's token chip opens it): a picture of the thread's numbers for the client to draw as it is. `kind` "thread" or "bot";
/// `ctx` the context meter (null when the provider has not said); `turns` this turn so far and the last one, each split four ways; `totals` the thread's
/// (and its day's) tokens and cost with a sparkline of its last turns; for a bot, `session` and `feeds` (what each turn starts with) and `lanes` (what ran beside
/// the chat today, each with its account); `actions` what the panel offers. Words with an exact figure carry it in `tip`.
pub fn usage(x: &In) -> Value {
    let (used, window) = (part(x.usage, 0), part(x.usage, 1));
    let last_model = if x.last.is_empty() { String::new() } else { x.last.split('/').skip(8).collect::<Vec<_>>().join("/") };
    let (name, tag) = model_nice(if x.model.is_empty() && !last_model.is_empty() { &last_model } else { x.model });
    let win_words = if window > 0 { format!("{} context", human(window)) } else if !tag.is_empty() { format!("{tag} context") } else { String::new() };
    let ctx = if used == 0 { Value::Null } else if window == 0 {
        json!({"pct": null, "frac": 0.0, "tone": "", "big": human(used), "line": "tokens held", "tip": format!("{} tokens held; {} does not say its window", num(used), x.provider), "hint": ""})
    } else {
        let pc = used * 100 / window;
        let hint = match runway(x.ring, used, window) { Some(0) => "nearly full at this rate".to_string(), Some(1) => "about 1 more turn at this rate".into(), Some(n) if n < 50 => format!("about {n} more turns at this rate"), Some(_) => "50+ more turns at this rate".into(), None => String::new() };
        json!({"pct": pc, "frac": (used as f64 / window as f64).min(1.0), "tone": ctx_tone(pc), "big": format!("{pc}%"), "line": format!("{} of {}", human(used), human(window)),
            "tip": format!("{} of {} tokens held · {} left", num(used), num(window), num(window - used)), "hint": hint, "room": format!("{} left", human(window.saturating_sub(used)))})
    };
    let ctx_note = if used > 0 { String::new() } else if x.provider == "claude" { "No reading yet: the first turn's result reports it.".into() } else { format!("{} does not report its context.", x.provider) };
    // this turn so far, then the last one
    let mut turns = vec![];
    if x.running {
        if let Some(lt) = live_turn_json(x.live) {
            turns.push(lt);
        }
    }
    if !x.last.is_empty() {
        let kn = x.last.split('/').nth(7).unwrap_or("");
        let (i, r, w, o) = (part(x.last, 0), part(x.last, 1), part(x.last, 2), part(x.last, 3));
        let mut meta = vec![model_nice(&last_model).0];
        let last_ins = i + r + w;
        let last_cache_pct = if last_ins > 0 && r > 0 { r * 100 / last_ins } else { 0 };
        if last_ins > 0 && r > 0 { meta.push(format!("{last_cache_pct}% cache")); }
        let is_claude = last_model.starts_with("claude|");
        if is_claude && part(x.speed, 2) > 0 { meta.push(rate(part(x.speed, 3), part(x.speed, 2))); }
        // Only use Claude's `turn.speed` duration for Claude turns; non-Claude turns use real wall-time `last_dur_ms`.
        if is_claude && part(x.speed, 4) > 0 { meta.push(secs(part(x.speed, 4))) }
        else if x.last_dur_ms > 0 { meta.push(secs(x.last_dur_ms)) }
        // a turn run past Normal says so where its cost is, with what that mode costs: "Fast ×2 cost"
        if !x.tier.is_empty() { let c = crate::agents::speed::cost(x.provider, x.tier); meta.push(format!("{}{}", crate::agents::speed::label(x.tier), if c.is_empty() { String::new() } else { format!(" {c}") })) }
        meta.push(ago(x.now, part(x.last, 6)));
        let (cost, cost_tip) = if kn.contains('e') {
            (format!("~{}", money(part(x.last, 5))), format!("{}: an estimate at the model's API rates; the agent reports no cost", usd(part(x.last, 5))))
        } else if kn.contains('c') {
            (money(part(x.last, 5)), format!("{}: what the agent reported, at the model's API rates", usd(part(x.last, 5))))
        } else if !kn.is_empty() {
            if let Some(est) = x.price_fn.and_then(|f| f(&last_model, i, r, w, o)) {
                (format!("~{}", money(est)), format!("{}: an estimate at the model's API rates", usd(est)))
            } else {
                ("—".into(), "No published rate for this model".into())
            }
        } else {
            (String::new(), String::new())
        };
        if kn.is_empty() { turns.push(json!({"title": "Last turn", "live": false, "parts": [], "total": "", "cost": "", "meta": "Not counted: the session ran before Backplane counted turns"})) }
        else { turns.push(json!({"title": "Last turn", "live": false, "parts": parts_of(i, r, w, o, kn), "total": human(i + r + w + o), "totalTip": format!("{} tokens{}", num(i + r + w + o), if part(x.last, 4) > 0 { format!(" ({} reasoning)", num(part(x.last, 4))) } else { String::new() }),
            "cacheHitPct": last_cache_pct, "cacheHitLabel": if last_ins > 0 && r > 0 { format!("{last_cache_pct}% cache") } else { String::new() },
            "cost": cost, "costTip": cost_tip, "meta": meta.join(" · ")})) }
    }
    // Build unified per-model & per-role table first so its re-priced costs and color indices feed both totals and sparkline.
    struct ModelAgg {
        provider: String,
        model: String,
        raw_model: String,
        unrecorded: bool,
        roles: Vec<&'static str>,
        role_tokens: Vec<(&'static str, u64)>,
        turns: u64,
        input: u64,
        cread: u64,
        cwrite: u64,
        output: u64,
        cost: u64,
        cost_turns: u64,
        est_turns: u64,
        unpriced_tokens: u64,
    }
    let mut agg_list: Vec<ModelAgg> = vec![];
    let mut agg_key_to_idx: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    let main_role: &'static str = if x.bot.is_some() { "Main chat" } else { "Main thread" };
    let (main_repriced_add, main_repriced_est, main_any_repriced) = repriced_mix_delta_multi(&[x.mix], x.price_fn);
    let main_has_priced = part(x.tv, 7) > 0 || main_any_repriced;
    let mut add_mix = |mix_str: &str, role: &'static str| {
        if mix_str.is_empty() { return }
        let mut raw_cache: std::collections::HashMap<(&str, &str), usize> = std::collections::HashMap::new();
        for l in mix_iter(mix_str) {
            let idx = if let Some(&i) = raw_cache.get(&(l.pv, l.mo)) {
                i
            } else {
                let unrecorded = l.mo.is_empty() || l.mo == "default";
                let disp = if unrecorded {
                    "Model not recorded".to_string()
                } else {
                    let d = model_nice(l.mo).0;
                    // Label bare unversioned family aliases honestly so they never look like a duplicate of a versioned row (e.g. "Opus" next to "Opus 5.5")
                    if matches!(d.as_str(), "Opus" | "Sonnet" | "Haiku" | "Fable") { format!("{d} (earlier)") } else { d }
                };
                let key = (l.pv.to_ascii_lowercase(), disp.to_ascii_lowercase());
                let i = if let Some(&existing) = agg_key_to_idx.get(&key) {
                    existing
                } else {
                    let new_idx = agg_list.len();
                    agg_key_to_idx.insert(key, new_idx);
                    agg_list.push(ModelAgg {
                        provider: agent_name(l.pv),
                        model: disp,
                        raw_model: if unrecorded { l.pv.to_string() } else { format!("{}|{}", l.pv, l.mo) },
                        unrecorded,
                        roles: vec![],
                        role_tokens: vec![],
                        turns: 0, input: 0, cread: 0, cwrite: 0, output: 0,
                        cost: 0, cost_turns: 0, est_turns: 0, unpriced_tokens: 0,
                    });
                    new_idx
                };
                raw_cache.insert((l.pv, l.mo), i);
                i
            };
            let e = &mut agg_list[idx];
            if !e.roles.contains(&role) { e.roles.push(role); }
            let t_tok = l.input + l.cread + l.cwrite + l.output;
            if let Some(rt) = e.role_tokens.iter_mut().find(|(r, _)| *r == role) {
                rt.1 = rt.1.saturating_add(t_tok);
            } else {
                e.role_tokens.push((role, t_tok));
            }
            e.turns += l.turns;
            e.input += l.input; e.cread += l.cread; e.cwrite += l.cwrite; e.output += l.output;
            e.cost += l.cost; e.cost_turns += l.cost_turns; e.est_turns += l.est_turns; e.unpriced_tokens += l.unpriced_tokens;
        }
    };
    add_mix(x.mix, main_role);
    if let Some(b) = &x.bot {
        for (lane, m) in &b.role_mix {
            let role = match lane.as_str() { "routines" => "Routines", "office" => "Back office", _ => "Mailroom triage" };
            add_mix(m, role);
        }
    }
    if !x.tasks.2.is_empty() { add_mix(&x.tasks.2, "Subthreads"); }

    struct ScoredRow {
        agg: ModelAgg,
        tok: u64,
        cost: u64,
        priced: bool,
        estimated: bool,
    }
    let mut rows: Vec<ScoredRow> = agg_list.into_iter().filter_map(|agg| {
        let tok = agg.input + agg.cread + agg.cwrite + agg.output;
        if tok == 0 && agg.cost == 0 { return None; }
        let mut cost = agg.cost;
        let mut estimated = agg.est_turns > 0;
        let mut unpriced = agg.unpriced_tokens;
        if unpriced > 0 {
            if let Some(est_fn) = x.price_fn {
                if let Some(full_est) = est_fn(&agg.raw_model, agg.input, agg.cread, agg.cwrite, agg.output) {
                    if agg.cost_turns == 0 || agg.est_turns > 0 {
                        cost = full_est;
                    } else if tok > 0 {
                        let add = ((full_est as u128) * (unpriced as u128) / (tok as u128)) as u64;
                        cost = cost.saturating_add(add);
                    }
                    estimated = true;
                    unpriced = 0;
                }
            }
        }
        let priced = cost > 0 || (agg.cost_turns > 0 && unpriced == 0);
        Some(ScoredRow { agg, tok, cost, priced, estimated })
    }).collect();
    rows.sort_by(|a, b| {
        b.cost.cmp(&a.cost)
            .then_with(|| b.tok.cmp(&a.tok))
            .then_with(|| b.agg.turns.cmp(&a.agg.turns))
            .then_with(|| a.agg.model.cmp(&b.agg.model))
    });
    let total_role_tokens_u64: u64 = rows.iter().map(|r| r.tok).sum();
    let total_role_tokens = total_role_tokens_u64.max(1) as f64;
    let total_role_cost: u64 = rows.iter().map(|r| r.cost).sum();
    let any_role_priced = rows.iter().any(|r| r.priced);
    let any_role_est = rows.iter().any(|r| r.estimated);
    let mut model_color: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    let mut prev_color: Option<u64> = None;
    let mut unpriced_names: Vec<String> = vec![];
    let mut unrecorded_tokens: u64 = 0;
    let mut model_roles: Vec<Value> = vec![];
    for (idx, r) in rows.iter().enumerate() {
        let mut color_idx = (idx % 6) as u64;
        let mkey = r.agg.model.to_ascii_lowercase();
        // Guarantee same model across two providers never shares a swatch, and adjacent rows never repeat a swatch
        if model_color.get(&mkey) == Some(&color_idx) { color_idx = (color_idx + 1) % 6; }
        if prev_color == Some(color_idx) { color_idx = (color_idx + 1) % 6; }
        prev_color = Some(color_idx);
        model_color.entry(mkey).or_insert(color_idx);
        if !r.priced {
            if r.agg.unrecorded {
                unrecorded_tokens = unrecorded_tokens.saturating_add(r.tok);
            } else if !unpriced_names.contains(&r.agg.model) {
                unpriced_names.push(r.agg.model.clone());
            }
        }
        let ins = r.agg.input + r.agg.cread + r.agg.cwrite;
        let cache_hit_pct = if ins > 0 && r.agg.cread > 0 { r.agg.cread * 100 / ins } else { 0 };
        let cache_hit_label = if ins > 0 && r.agg.cread > 0 { format!("{cache_hit_pct}% cache") } else { String::new() };
        let cost_str = cost_words_clean(r.cost, r.priced, r.estimated);
        let turns_label = format!("{} turn{}", num(r.agg.turns), if r.agg.turns == 1 { "" } else { "s" });
        let role_breakdown: Vec<Value> = if r.agg.role_tokens.len() > 1 {
            r.agg.role_tokens.iter().map(|(role, tok)| json!({"role": role, "tokens": human(*tok)})).collect()
        } else { vec![] };
        let role_breakdown_line = if r.agg.role_tokens.len() > 1 {
            r.agg.role_tokens.iter().map(|(role, tok)| format!("{role} {}", human(*tok))).collect::<Vec<_>>().join(" · ")
        } else { String::new() };
        let tip = format!(
            "{turns_label} · {} tokens ({} in · {} cache · {} out){}",
            num(r.tok), num(r.agg.input), num(r.agg.cread), num(r.agg.output),
            if r.priced { format!(" · {cost_str}") } else if r.agg.unrecorded { " · model not recorded".into() } else { " · no published rate".into() }
        );
        model_roles.push(json!({
            "model": r.agg.model,
            "provider": r.agg.provider,
            "unrecorded": r.agg.unrecorded,
            "roles": r.agg.roles,
            "roleBreakdown": role_breakdown,
            "roleBreakdownLine": role_breakdown_line,
            "turns": r.agg.turns,
            "turnsLabel": turns_label,
            "tokens": human(r.tok),
            "input": human(r.agg.input),
            "cacheRead": human(r.agg.cread),
            "output": human(r.agg.output),
            "cacheHitPct": cache_hit_pct,
            "cacheHitLabel": cache_hit_label,
            "cost": cost_str,
            "costUsd": if r.priced { json!((r.cost as f64) / 1_000_000_000.0) } else { Value::Null },
            "priced": r.priced,
            "share": r.tok as f64 / total_role_tokens,
            "colorIdx": color_idx,
            "tip": tip,
        }));
    }
    let chat_tok_for_scope = totals(x.tv).0;
    let model_roles_title = if let Some(b) = &x.bot {
        let has_extra = total_role_tokens_u64 > chat_tok_for_scope || !b.role_mix.is_empty() || !x.tasks.2.is_empty();
        if has_extra && !b.name.is_empty() {
            format!("All of {}'s work", b.name)
        } else if has_extra {
            "All bot work".into()
        } else {
            "Models & roles".into()
        }
    } else {
        "Models & roles".into()
    };
    let model_roles_total = if model_roles.is_empty() {
        String::new()
    } else {
        format!("{} · {}", human(total_role_tokens_u64), cost_words_clean(total_role_cost, any_role_priced, any_role_est))
    };
    let model_roles_more = if rows.len() > 5 {
        let rest = &rows[5..];
        let rest_tok: u64 = rest.iter().map(|r| r.tok).sum();
        let rest_cost: u64 = rest.iter().map(|r| r.cost).sum();
        let rest_priced = rest.iter().any(|r| r.priced);
        let rest_est = rest.iter().any(|r| r.estimated);
        let rest_cost_str = cost_words_clean(rest_cost, rest_priced, rest_est);
        json!({
            "count": rest.len(),
            "tokens": human(rest_tok),
            "cost": rest_cost_str,
            "label": format!("{} more model{} · {} · {rest_cost_str}", rest.len(), if rest.len() == 1 { "" } else { "s" }, human(rest_tok)),
        })
    } else {
        Value::Null
    };
    let named_list = match unpriced_names.len() {
        0 => String::new(),
        n if n <= 3 => unpriced_names.join(", "),
        n => format!("{}, +{} more", unpriced_names[..2].join(", "), n - 2),
    };
    let unpriced_note = match (unpriced_names.len(), unrecorded_tokens) {
        (0, 0) => String::new(),
        (0, u) => format!("{} tokens from earlier turns had no model recorded (not included in cost totals).", human(u)),
        (1, 0) => format!("1 model has no published rate: {named_list} (not included in cost totals)."),
        (n, 0) => format!("{n} models have no published rate: {named_list} (not included in cost totals)."),
        (1, u) => format!("1 model has no published rate ({named_list}) and {} tokens had no model recorded (not included in cost totals).", human(u)),
        (n, u) => format!("{n} models have no published rate ({named_list}) and {} tokens had no model recorded (not included in cost totals).", human(u)),
    };

    // the thread's totals (max 2 columns: This chat/thread + optional Today; delegated tasks shown as a compact delta on column 0)
    let mut tots = vec![];
    if part(x.tv, 0) > 0 {
        let (tok, raw_cost) = totals(x.tv); let ins = part(x.tv, 1) + part(x.tv, 2) + part(x.tv, 3);
        let mut sub = vec![format!("{} turn{}", num(part(x.tv, 0)), if part(x.tv, 0) == 1 { "" } else { "s" })];
        if ins > 0 && part(x.tv, 2) > 0 { sub.push(format!("{} cache hits", pct(part(x.tv, 2), ins))) }
        let ring_entries: Vec<&str> = x.ring.split(' ').filter(|s| !s.is_empty()).collect();
        let ring_vals: Vec<u64> = ring_entries.iter().map(|s| part(s, 0)).collect();
        let top = ring_vals.iter().copied().max().unwrap_or(0).max(1) as f64;
        let spark: Vec<f64> = if ring_vals.len() >= 2 { ring_vals.iter().map(|v| *v as f64 / top).collect() } else { vec![] };
        let mut spark_colors = model_color.clone();
        let mut next_color = spark_colors.len() as u64;
        let spark_bars: Vec<Value> = if ring_entries.len() >= 2 {
            ring_entries.iter().map(|entry| {
                let v = part(entry, 0);
                let at = part(entry, 3);
                let raw_mo = entry.split('/').nth(4).unwrap_or("");
                let mo_label = if raw_mo.is_empty() || raw_mo == "default" { name.clone() } else { model_nice(raw_mo).0 };
                let color_idx = *spark_colors.entry(mo_label.to_ascii_lowercase()).or_insert_with(|| { let c = next_color % 6; next_color += 1; c });
                let age_str = if at > 0 && x.now > 0 { ago(x.now, at) } else { String::new() };
                let tip = if age_str.is_empty() { format!("{} tok · {}", num(v), mo_label) } else { format!("{} tok · {} · {}", num(v), mo_label, age_str) };
                json!({"frac": v as f64 / top, "tokens": human(v), "exact": num(v), "model": mo_label, "age": age_str, "colorIdx": color_idx, "tip": tip})
            }).collect()
        } else { vec![] };
        let (est_mix, _) = mix_flags(x.mix);
        let main_cost = raw_cost.saturating_add(main_repriced_add);
        let main_est = est_mix || main_repriced_est;
        let task_delta = if x.tasks.1 > 0 && part(&x.tasks.0, 0) > 0 {
            let (ttok, tcost) = totals(&x.tasks.0);
            let (test_est, _) = mix_flags(&x.tasks.2);
            let tc = if part(&x.tasks.0, 7) > 0 { format!(" · {}", cost_words_clean(tcost, true, test_est)) } else { String::new() };
            format!("+{} in {} task{}{tc}", human(ttok), x.tasks.1, if x.tasks.1 == 1 { "" } else { "s" })
        } else { String::new() };
        tots.push(json!({"title": if x.bot.is_some() { "This chat" } else { "This thread" }, "tokens": human(tok), "cost": cost_words_clean(main_cost, main_has_priced, main_est), "sub": sub.join(" · "),
            "taskDelta": task_delta,
            "tip": format!("{} tokens: {} input, {} cache read, {} cache write, {} output{}", num(tok), num(part(x.tv, 1)), num(part(x.tv, 2)), num(part(x.tv, 3)), num(part(x.tv, 4)), if part(x.tv, 8) < part(x.tv, 0) { format!("; tokens unknown for {} turns", part(x.tv, 0) - part(x.tv, 8)) } else { String::new() }),
            "spark": spark, "sparkBars": spark_bars, "sparkTip": format!("Tokens of the last {} turns", ring_vals.len())}));
    }
    let day_of = |v: &str| -> Option<String> { let mut it = v.splitn(3, '|'); (it.next() == Some(x.day)).then(|| it.next().unwrap_or("").to_string()) };
    let today_main = day_of(x.today).unwrap_or_default();
    // a bot: its session, what each turn starts with, and its lanes
    let (mut session, mut feeds, mut lanes, mut lanes_note) = (vec![], vec![], vec![], String::new());
    let mut today_all = (totals(&today_main), part(&today_main, 0), part(&today_main, 7));
    if let Some(b) = &x.bot {
        if x.began > 0 { session.push(json!({"label": "Session", "value": format!("since {}", ago(x.now, x.began)), "tip": "When this chat's agent session last changed: a new one, or another account's or agent's taken up"})) }
        if x.handed.0 > 0 { session.push(json!({"label": "Last handover", "value": format!("{} · {}", x.handed.1, ago(x.now, x.handed.0)), "tip": "The conversation was handed to the session with the next message (at most 128 items)"})) }
        let users = b.mems.iter().filter(|m| m.0 == "user").count();
        let prefs: Vec<&(String, u64)> = b.mems.iter().filter(|m| m.0 == "pref").collect();
        let always: Vec<&(String, u64)> = b.mems.iter().filter(|m| m.0 == "user" || m.0 == "pref").collect();
        let other = b.mems.len().saturating_sub(always.len());
        let matched = other.min(6);
        let ach: u64 = always.iter().map(|m| m.1 + 1).sum::<u64>().min(2400);
        if !b.mems.is_empty() {
            let mem_val = if users == 0 && !prefs.is_empty() {
                if matched > 0 { format!("{} rule{} + {} matched", prefs.len(), if prefs.len() == 1 { "" } else { "s" }, matched) }
                else { format!("{} rule{}", prefs.len(), if prefs.len() == 1 { "" } else { "s" }) }
            } else if users > 0 && !prefs.is_empty() {
                if matched > 0 { format!("{users} user, {} rule{} + {} matched", prefs.len(), if prefs.len() == 1 { "" } else { "s" }, matched) }
                else { format!("{users} user, {} rule{}", prefs.len(), if prefs.len() == 1 { "" } else { "s" }) }
            } else if matched > 0 {
                format!("{} always + {} matched", always.len(), matched)
            } else {
                format!("{} always", always.len())
            };
            feeds.push(json!({"label": "Memory", "value": mem_val, "frac": ach as f64 / 2400.0, "meter": format!("{} / 2.4k", human(ach)), "sub": "",
                "tip": format!("Each turn starts with a <memory> block: {} user and {} pref memories ({} characters here), plus up to {} of the other {} saved that best match the message, as many as fit 2,400 characters", users, prefs.len(), num(ach), matched, other)}));
        }
        if b.uber && !prefs.is_empty() {
            let pc: u64 = prefs.iter().map(|m| m.1 + 1).sum::<u64>().min(6000);
            feeds.push(json!({"label": "Preferences", "value": format!("{} rule{}", prefs.len(), if prefs.len() == 1 { "" } else { "s" }), "frac": pc as f64 / 6000.0, "meter": format!("{} / 6k", human(pc)), "sub": "same rules · back office",
                "tip": format!("The same {} standing rules (pref memories, {} characters) also go to each back-office turn as <owner_preferences>, up to 6,000 characters", prefs.len(), num(pc))}));
        }
        if b.waiting.is_empty() { feeds.push(json!({"label": "Handover", "value": "none waiting", "frac": null, "meter": "", "sub": "", "tip": "A switch of account or agent hands the conversation the session has not seen to its next turn"})) }
        else {
            let n: usize = b.waiting.iter().map(|w| w.1.split("\n\n").count().saturating_sub(2)).sum(); let ch: u64 = b.waiting.iter().map(|w| w.1.chars().count() as u64).sum();
            feeds.push(json!({"label": "Handover", "value": format!("{n} item{} waiting", if n == 1 { "" } else { "s" }), "frac": null, "meter": format!("~{} tok", human(ch / 4)), "sub": b.waiting[0].0, "tip": "Goes with the next message, at most 128 items"}));
        }
        for (lane, v, acct) in &b.lanes {
            let Some(t) = day_of(v) else { continue };
            let (tok, cost) = totals(&t);
            if part(&t, 0) == 0 { continue }
            let label = match lane.as_str() { "office" => "Back office", "routines" => "Routines", _ if b.uber => "Mailroom triage", _ => "Mail runs" };
            let tip = match lane.as_str() {
                "office" => "Private coordination turns: they settle mail and reports and tell you what matters",
                "routines" => "Scheduled routine runs, each in its own session",
                _ => "A run of its own for each piece of mail, routine or report, triaged in its own session",
            };
            lanes.push(json!({"name": label, "tokens": human(tok), "cost": if part(&t, 7) == 0 { "—".into() } else { money(cost) }, "sub": format!("{} turn{}", num(part(&t, 0)), if part(&t, 0) == 1 { "" } else { "s" }), "account": acct, "tip": format!("{tip}. {} tokens, {}", num(tok), usd(cost))}));
            today_all = ((today_all.0 .0 + tok, today_all.0 .1 + cost), today_all.1 + part(&t, 0), today_all.2 + part(&t, 7));
        }
        lanes_note = if b.routines_filed { "Mail, routines and reports run in sessions of their own: they never fill this chat's context.".into() } else { "Routines run as turns of this chat.".into() };
    }
    // a thread's day says something only when the thread is older than it
    if today_all.1 > 0 && (x.bot.is_some() || today_all.1 < part(x.tv, 0)) {
        let ((tok, cost), n, priced_n) = today_all;
        let today_est = (part(&today_main, 0) > 0 && (mix_flags(x.mix).0 || main_repriced_est))
            || x.bot.as_ref().map_or(false, |b| b.role_mix.iter().any(|(_, m)| mix_flags(m).0));
        let scope = if x.bot.is_some() && !lanes.is_empty() {
            let mut extras: Vec<&str> = vec![];
            for l in &lanes {
                let s = match l["name"].as_str().unwrap_or("") {
                    "Routines" => "routines",
                    "Back office" => "back office",
                    _ => "mail",
                };
                if !extras.contains(&s) { extras.push(s); }
            }
            format!(" · chat + {}", extras.join(", "))
        } else {
            String::new()
        };
        tots.push(json!({"title": "Today", "tokens": human(tok), "cost": cost_words_clean(cost, priced_n > 0, today_est), "sub": format!("{} turn{}{scope}", num(n), if n == 1 { "" } else { "s" }),
            "taskDelta": "", "tip": format!("{} tokens since 00:00 UTC", num(tok)), "spark": [], "sparkBars": [], "sparkTip": ""}));
    }
    // more than one model this session: each one's share
    let mut models = vec![];
    for line in x.models.split('\n').filter(|l| !l.is_empty()) {
        let ps: Vec<&str> = line.split('|').collect(); let p = |i: usize| ps.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        models.push(json!({"name": model_nice(ps.first().copied().unwrap_or("")).0, "tokens": human(p(1) + p(2) + p(3) + p(4)), "cost": money(p(5)),
            "tip": format!("{} in · {} out · {} cache read · {} cache write{}", num(p(1)), num(p(2)), num(p(3)), num(p(4)), if p(6) == 0 { String::new() } else { format!(" · {} web searches", p(6)) })}));
    }
    if models.len() < 2 { models.clear() }
    // Legacy agents list kept empty when modelRoles covers it; unpriced spam wall replaced by single unpricedNote
    let agents: Vec<Value> = vec![];
    let unpriced: Vec<String> = vec![];
    let mut actions = vec![];
    if x.provider == "claude" && used > 0 && !x.running { actions.push(json!({"id": "compact", "label": "Compact", "tip": "Summarize the conversation to free context (/compact)"})) }
    actions.push(json!({"id": "model", "label": "Switch model", "tip": "Pick another model or agent for this thread"}));
    actions.push(json!({"id": "guardrails", "label": "Guardrails", "tip": "Open Settings > Accounts to set small-plan quota stops, task budgets, and default subagent effort"}));
    let eff = efficiency(x);
    let ins = insights(x);
    json!({"kind": if x.bot.is_some() { "bot" } else { "thread" }, "botName": x.bot.as_ref().map(|b| b.name.as_str()).unwrap_or(""), "model": name, "window": win_words, "provider": x.provider, "ctx": ctx, "ctxNote": ctx_note,
        "session": session, "feeds": feeds, "turns": turns, "totals": tots, "efficiency": eff, "insights": ins, "lanes": lanes, "lanesNote": lanes_note,
        "models": models, "modelRoles": model_roles, "modelRolesTitle": model_roles_title, "modelRolesTotal": model_roles_total, "modelRolesMore": model_roles_more,
        "agents": agents, "unpriced": unpriced, "unpricedNote": unpriced_note, "note": "Costs are estimates at the model's API rates.", "actions": actions})
}

/// Compact per-thread token efficiency metrics: avg tokens/cost per turn, cache reuse %, and delegated task share %.
/// Returns `Value::Null` when no turns have been counted yet.
pub fn efficiency(x: &In) -> Value {
    let turns = part(x.tv, 0);
    if turns == 0 { return Value::Null }
    let (tok, cost_nano) = totals(x.tv);
    let avg_tok = tok / turns;
    let avg_cost = if part(x.tv, 7) > 0 { cost_nano / part(x.tv, 7) } else { 0 };
    let ins = part(x.tv, 1) + part(x.tv, 2) + part(x.tv, 3);
    let cache_pct = (ins > 0 && (part(x.tv, 2) > 0 || part(x.tv, 3) > 0)).then(|| part(x.tv, 2) * 100 / ins);
    let task_tok = if x.tasks.1 > 0 { totals(&x.tasks.0).0 } else { 0 };
    let task_share = (task_tok > 0 && tok + task_tok > 0).then(|| task_tok * 100 / (tok + task_tok));
    let mut parts_s = vec![format!("{}/turn", human(avg_tok))];
    if avg_cost > 0 { parts_s.push(format!("{}/turn", money(avg_cost))); }
    if let Some(cp) = cache_pct { parts_s.push(format!("{cp}% cached")); }
    if let Some(ts) = task_share { parts_s.push(format!("tasks {ts}%")); }
    let mut out = json!({"avgTokens": human(avg_tok), "avgTokensRaw": avg_tok, "line": parts_s.join(" · ")});
    if avg_cost > 0 { out["avgCost"] = json!(money(avg_cost)); out["avgCostNano"] = json!(avg_cost); }
    if let Some(cp) = cache_pct { out["cacheHitPct"] = json!(cp); }
    if let Some(ts) = task_share { out["taskSharePct"] = json!(ts); }
    out
}

/// Actionable spend & quota diagnostics for a thread (especially helpful on smaller plans).
/// Returns at most 4 prioritized insights, and an empty list when nothing needs attention.
pub fn insights(x: &In) -> Vec<Value> {
    let mut out = vec![];
    let push = |out: &mut Vec<Value>, tone: &str, title: String, detail: String| {
        if out.len() < 4 { out.push(json!({"tone": tone, "title": title, "detail": detail})); }
    };
    // 1. Fast / UltraFast multiplier warning
    if !x.tier.is_empty() {
        let lbl = crate::agents::speed::label(x.tier);
        let c = crate::agents::speed::cost(x.provider, x.tier);
        let mult = if c.is_empty() { "extra quota".to_string() } else { c.to_string() };
        push(&mut out, "warn", format!("{lbl} speed ({mult})"),
            "Switch to Normal speed in the model chip when latency isn't critical to conserve plan quota.".into());
    }
    // 2. Low plan quota warning
    if let Some(left) = x.quota_left {
        if left <= 25 {
            let win = if x.quota_window.is_empty() { "Plan" } else { x.quota_window };
            let reset = if x.quota_reset.is_empty() { String::new() } else { format!(" (resets {})", x.quota_reset) };
            let stop_hint = if x.quota_stop_on { "Quota Stop is armed for unattended turns." } else { "Consider enabling Quota Stop in Settings to avoid hitting 0%." };
            push(&mut out, if left <= 10 { "bad" } else { "warn" },
                format!("{win} quota low ({left}% left)"),
                format!("Remaining allowance is {left}%{reset}. Lower effort or use Normal speed to stretch it. {stop_hint}"));
        }
    }
    // 3. High reasoning effort warning
    let turns = part(x.tv, 0);
    let (tok, cost_nano) = totals(x.tv);
    if matches!(x.effort, "xhigh" | "max" | "ultra" | "persistent") && (turns >= 3 || x.quota_left.is_some_and(|l| l <= 50)) {
        push(&mut out, "warn", format!("High reasoning effort ({})", x.effort),
            "Switch to medium or low effort for routine edits and checks to reduce token burn.".into());
    }
    // 4. Large context re-send drag
    let (used, window) = (part(x.usage, 0), part(x.usage, 1));
    if window > 0 && used > 0 {
        let pc = used * 100 / window;
        if pc >= 60 {
            push(&mut out, if pc >= 85 { "bad" } else { "warn" },
                format!("Large context ({pc}% full)"),
                format!("Each turn re-sends {} of history. Run /compact or start a fresh thread to cut token burn.", human(used)));
        }
    }
    // 5. Low prompt-cache reuse
    let ins = part(x.tv, 1) + part(x.tv, 2) + part(x.tv, 3);
    if turns >= 5 && ins >= 20_000 {
        let cache_pct = part(x.tv, 2) * 100 / ins;
        if cache_pct < 40 {
            push(&mut out, "warn", format!("Low cache reuse ({cache_pct}%)"),
                "Most input tokens are billed uncached. Avoid switching models mid-thread or resetting context frequently.".into());
        }
    }
    // 6. Delegated tasks dominating spend
    let task_tok = if x.tasks.1 > 0 { totals(&x.tasks.0).0 } else { 0 };
    if task_tok >= 50_000 && tok + task_tok > 0 {
        let share = task_tok * 100 / (tok + task_tok);
        if share >= 40 {
            push(&mut out, "info", format!("Delegated tasks used {share}% of tokens"),
                format!("{} across {} subtask{}. Assign low/medium effort and read-only mode on routine subtasks.", human(task_tok), x.tasks.1, if x.tasks.1 == 1 { "" } else { "s" }));
        }
    }
    // 7. Heavy average burn per turn
    if turns >= 3 {
        let avg_tok = tok / turns;
        let avg_cost = if part(x.tv, 7) > 0 { cost_nano / part(x.tv, 7) } else { 0 };
        if avg_tok >= 120_000 || avg_cost >= 250_000_000 {
            let cost_s = if avg_cost > 0 { format!(" ({}/turn)", money(avg_cost)) } else { String::new() };
            push(&mut out, "info", format!("Heavy turns ({}/turn)", human(avg_tok)),
                format!("Averaging {} tokens{cost_s} over {} turns.", human(avg_tok), num(turns)));
        }
    }
    out
}

/// A project's spend for its page: every thread of it (`mixes`: each thread's lines by agent and model, `tok.<epoch>.tm.<t>`, state/fam.rs
/// `mix_add`), added up. A turn no agent priced is priced at its model's API rate by `price_fn` when read, as the Context panel does, so turns
/// recorded before Backplane priced their model count too and the log never changes. What the total cannot say is said, not guessed:
/// the models no source has a rate for (their tokens count, their cost does not), tokens of turns whose model was not recorded, and turns
/// that ended without usage. `chip` is "" for a project with no recorded turn.
pub fn project(mixes: &[&str], price_fn: Option<&dyn Fn(&str, u64, u64, u64, u64) -> Option<u64>>) -> Value {
    #[derive(Default)]
    struct Row { provider: String, model: String, turns: u64, tok: u64, cost: u64, priced: bool, est: bool, unpriced: u64 }
    let mut row_list: Vec<Row> = Vec::new();
    let mut key_to_idx: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    let mut raw_cache: std::collections::HashMap<(&str, &str), usize> = std::collections::HashMap::new();
    let (mut threads, mut turns, mut no_usage, mut unrecorded) = (0u64, 0u64, 0u64, 0u64);
    let mut raw_buf = String::new();
    for mix in mixes {
        let mut thread_has_turn = false;
        for l in mix_iter(mix) {
            if l.turns > 0 { thread_has_turn = true; }
            let tok = l.input + l.cread + l.cwrite + l.output;
            turns += l.turns; no_usage += l.turns.saturating_sub(l.tok_turns);
            let none = l.mo.is_empty() || l.mo == "default";
            let (mut cost, mut est, mut unp) = (l.cost, l.est_turns > 0, l.unpriced_tokens);
            // the same re-pricing as the thread's panel (`usage`): a line no one priced at all, or one Backplane estimated, at the full rate; a
            // line the agent priced in part, its unpriced share of the tokens
            if unp > 0 && !none {
                if let Some(f) = price_fn {
                    raw_buf.clear();
                    raw_buf.push_str(l.pv);
                    raw_buf.push('|');
                    raw_buf.push_str(l.mo);
                    if let Some(full) = f(&raw_buf, l.input, l.cread, l.cwrite, l.output) {
                        let add = if l.cost_turns == 0 || l.est_turns > 0 { full.saturating_sub(l.cost) } else if tok > 0 { ((full as u128) * (unp as u128) / (tok as u128)) as u64 } else { 0 };
                        cost = cost.saturating_add(add); est = true; unp = 0;
                    }
                }
            }
            if none { unrecorded += unp; unp = 0 }
            let idx = if let Some(&i) = raw_cache.get(&(l.pv, l.mo)) {
                i
            } else {
                // a bare family alias ("opus") is named as the thread's panel names it, so it never reads as a second row of a versioned model
                let name = if none { "Model not recorded".to_string() } else { let d = model_nice(l.mo).0; if matches!(d.as_str(), "Opus" | "Sonnet" | "Haiku" | "Fable") { format!("{d} (earlier)") } else { d } };
                let key = (l.pv.to_ascii_lowercase(), name.to_ascii_lowercase());
                let i = if let Some(&existing) = key_to_idx.get(&key) {
                    existing
                } else {
                    let new_idx = row_list.len();
                    key_to_idx.insert(key, new_idx);
                    row_list.push(Row { provider: agent_name(l.pv), model: name, ..Default::default() });
                    new_idx
                };
                raw_cache.insert((l.pv, l.mo), i);
                i
            };
            let r = &mut row_list[idx];
            r.turns += l.turns; r.tok += tok; r.cost = r.cost.saturating_add(cost); r.est |= est; r.unpriced += unp;
            r.priced |= cost > 0 || (l.cost_turns > 0 && unp == 0);
        }
        if thread_has_turn { threads += 1; }
    }
    let mut rows: Vec<Row> = row_list.into_iter().filter(|r| r.tok > 0 || r.cost > 0).collect();
    rows.sort_by(|a, b| b.cost.cmp(&a.cost).then(b.tok.cmp(&a.tok)).then(a.model.cmp(&b.model)).then(a.provider.cmp(&b.provider)));
    let (tok, cost) = (rows.iter().map(|r| r.tok).sum::<u64>(), rows.iter().map(|r| r.cost).sum::<u64>());
    let (priced, est) = (rows.iter().any(|r| r.priced), rows.iter().any(|r| r.est));
    let missing: Vec<&Row> = rows.iter().filter(|r| r.unpriced > 0).collect();
    let left_out: u64 = missing.iter().map(|r| r.unpriced).sum();
    let mut notes: Vec<String> = vec![];
    match missing.len() {
        0 => {}
        1 => notes.push(format!("No cost data for {}: {} tokens not in the cost", missing[0].model, human(left_out))),
        n => notes.push(format!("No cost data for {n} models ({}): {} tokens not in the cost", missing.iter().map(|r| r.model.as_str()).collect::<Vec<_>>().join(", "), human(left_out))),
    }
    if unrecorded > 0 { notes.push(format!("{} tokens had no model recorded: not in the cost", human(unrecorded))) }
    if no_usage > 0 { notes.push(format!("{} turn{} ended without usage", num(no_usage), if no_usage == 1 { "" } else { "s" })) }
    let cost_s = cost_words_clean(cost, priced, est);
    let chip = if turns == 0 { String::new() } else if priced { format!("{} tok · {cost_s}{}", short(tok), if notes.is_empty() { "" } else { "+" }) } else { format!("{} tok", short(tok)) };
    let shown = 6;
    let more = (rows.len() > shown).then(|| { let rest = &rows[shown..];
        format!("{} more · {} · {}", rest.len(), human(rest.iter().map(|r| r.tok).sum()), cost_words_clean(rest.iter().map(|r| r.cost).sum(), rest.iter().any(|r| r.priced), rest.iter().any(|r| r.est))) });
    let models: Vec<Value> = rows.iter().take(shown).map(|r| json!({"model": r.model, "provider": r.provider, "tokens": human(r.tok), "turns": r.turns,
        "cost": cost_words_clean(r.cost, r.priced, r.est), "priced": r.priced, "share": r.tok as f64 / tok.max(1) as f64,
        "tip": format!("{} · {} turn{} · {} tokens", r.provider, num(r.turns), if r.turns == 1 { "" } else { "s" }, num(r.tok))})).collect();
    json!({"chip": chip, "tokens": human(tok), "cost": cost_s, "complete": notes.is_empty(), "estimate": est,
        "tip": format!("{} tokens · {} turn{} · {} thread{}", num(tok), num(turns), if turns == 1 { "" } else { "s" }, num(threads), if threads == 1 { "" } else { "s" }),
        "costTip": if priced { usd(cost) } else { String::new() }, "models": models, "more": more.unwrap_or_default(), "notes": notes,
        "note": "An estimate at each model's API rates, for every thread of the project."})
}

#[cfg(test)] mod tests { use super::*;
    /// Dec 9: a project page's total: every thread's lines added up, past turns no agent priced priced when read, and what it leaves out said
    #[test] fn a_projects_total_adds_every_thread_prices_old_turns_and_says_what_it_leaves_out() {
        // Gemini 4 Neon at $3 / $0.15 / $15 a million tokens (input, cache read, output): nano-dollars a token are 3000 / 150 / 15000
        let price = |m: &str, i: u64, r: u64, w: u64, o: u64| m.ends_with("gemini-4-neon").then(|| i * 3000 + r * 150 + w * 3000 + o * 15000);
        let a = "claude|claude-opus-5-5\t2/100/1000/0/50/0/2000000000/2/2/0/0\nantigravity|gemini-4-neon\t3/1000/10000/0/500/0/0/0/3/0/11500";
        let b = "codex|gpt-9-mystery\t1/200/0/0/100/0/0/0/1/0/300\ncodex|default\t2/400/0/0/100/0/0/0/1/0/500\nclaude|claude-opus-5-5\t1/10/0/0/5/0/50000000/1/1/0/0";
        let v = project(&[a, b], Some(&price));
        // $2.05 Claude said, and the Antigravity turns recorded with no cost: 1000 in, 10k cache, 500 out is $0.012
        assert_eq!(v["cost"], "~$2.06"); assert_eq!(v["costTip"], "$2.06");
        assert_eq!(v["tokens"], "13.5k"); assert_eq!(v["tip"], "13,465 tokens · 9 turns · 2 threads");
        assert_eq!(v["chip"], "13k tok · ~$2.06+", "\"+\": some of it has no cost");
        assert_eq!(v["complete"], false); assert_eq!(v["estimate"], true);
        let mystery = model_nice("gpt-9-mystery").0;
        assert_eq!(v["notes"], json!([format!("No cost data for {mystery}: 300 tokens not in the cost"), "500 tokens had no model recorded: not in the cost", "1 turn ended without usage"]));
        let rows: Vec<String> = v["models"].as_array().unwrap().iter().map(|r| format!("{}/{}={}/{}", r["provider"].as_str().unwrap(), r["model"].as_str().unwrap(), r["tokens"].as_str().unwrap(), r["cost"].as_str().unwrap())).collect();
        assert_eq!(rows, ["Claude/Opus 5.5=1.2k/$2.05".to_string(), "Antigravity/gemini-4-neon=11.5k/~$0.0120".to_string(), "Codex/Model not recorded=500/—".to_string(), format!("Codex/{mystery}=300/—")], "by cost then tokens, the same model of two threads one row");
        // with no rate to price by, the old turns stay out and say so
        let v = project(&[a], None);
        assert_eq!((v["chip"].as_str(), v["cost"].as_str()), (Some("13k tok · $2.00+"), Some("$2.00")));
        assert_eq!(v["notes"][0], "No cost data for gemini-4-neon: 11.5k tokens not in the cost");
        // a line its agent priced in part: the unpriced share of its tokens at the rate
        let v = project(&["antigravity|gemini-4-neon\t2/0/0/0/2000/0/10000000/1/2/0/1000"], Some(&price));
        assert_eq!((v["cost"].as_str(), v["complete"].as_bool()), (Some("~$0.0250"), Some(true)), "$0.01 said, and half of the $0.03 the rate gives");
        assert_eq!(v["chip"], "2k tok · ~$0.0250");
        // nothing run yet: nothing to show
        let v = project(&[], Some(&price)); assert_eq!((v["chip"].as_str(), v["complete"].as_bool()), (Some(""), Some(true)));
        let v = project(&["claude|opus\t1/10/0/0/5/0/1000/1/1/0/0"], None); assert_eq!(v["models"][0]["model"], "Opus (earlier)", "as the thread's panel names a bare alias");
    }
    #[test] fn the_token_button_says_tokens_cost_and_context_once_known() {
        assert_eq!(chip("45000/200000", "2/2000/14000/1000/1000/10/12300000/2/2", "", ""), "18k tok · $0.0123 · ctx 22%");
        assert_eq!(chip("", "", "", ""), ""); assert_eq!(chip("1200/0", "", "", ""), "1.2k ctx"); assert_eq!(chip("", "1/10/0/0/5/0/0/0/1", "", ""), "15 tok", "no cost told: none shown");
    }
    #[test] fn a_running_turn_counts_in_at_once_its_cost_estimated_or_marked_open() {
        let tv = "2/2000/14000/1000/1000/10/12300000/2/2";
        assert_eq!(chip("45000/200000", tv, "10/20000/3000/2000/2700000", ""), "43k tok · ~$0.0150 · ctx 22%");
        assert_eq!(chip("45000/200000", tv, "10/20000/3000/2000/", ""), "43k tok · $0.0123+ · ctx 22%", "no rate for the model yet: the counted cost and more to come");
        assert_eq!(chip("", "", "10/0/0/5/", ""), "15 tok", "a first turn shows its tokens before its result");
    }
    #[test] fn the_chip_and_the_panel_say_a_cost_alike() { assert_eq!(chip("", "1/10/0/0/5/0/880600000/1/1", "", ""), "15 tok · $0.88"); assert_eq!((money(96_600_000), money(1_555_000_000)), ("$0.0966".to_string(), "$1.56".to_string())); }
    #[test] fn formats() {
        assert_eq!((num(7), num(1234), num(1234567), usd(421_000_000), usd(1_200_000_000)), ("7".into(), "1,234".into(), "1,234,567".into(), "$0.4210".into(), "$1.20".into()));
    }
    #[test] fn figures_read_short_and_models_by_name() {
        assert_eq!([4, 950, 4854, 95292, 312_400, 2_240_000, 12_340_000].map(human), ["4", "950", "4.9k", "95.3k", "312k", "2.24M", "12.3M"]);
        assert_eq!(human(100_157), "100k"); assert_eq!(human(1_000_000), "1M");
        assert_eq!(model_nice("claude-fable-5-2[1m]"), ("Fable 5.2".to_string(), "1M".to_string())); assert_eq!(model_nice("claude|claude-opus-5-5").0, "Opus 5.5"); assert_eq!(model_nice("").0, "Default model");
    }
    fn thread<'a>(usage: &'a str, ring: &'a str) -> In<'a> {
        In { provider: "claude", model: "claude-fable-5-2[1m]", usage, last: "4/95292/4854/7/0/96600000/1793900000/iorwco/claude|claude-fable-5-2[1m]", tv: "143/1000/2000000/150000/50000/0/2380000000/143/143",
            ring, today: "2026-11-05|3/10/20/30/40/0/5000000/3/3|", day: "2026-11-05", now: 1_793_900_100, ..Default::default() }
    }
    #[test] fn a_threads_panel_has_one_meter_its_turns_and_totals() {
        let v = usage(&thread("100157/1000000", "10/1/90000 20/1/95000 30/1/100157"));
        assert_eq!((v["kind"].as_str(), v["model"].as_str(), v["window"].as_str()), (Some("thread"), Some("Fable 5.2"), Some("1M context")));
        assert_eq!((v["ctx"]["big"].as_str(), v["ctx"]["line"].as_str(), v["ctx"]["tone"].as_str()), (Some("10%"), Some("100k of 1M"), Some("")));
        assert_eq!(v["ctx"]["tip"], "100,157 of 1,000,000 tokens held · 899,843 left");
        assert_eq!(v["ctx"]["hint"], "50+ more turns at this rate", "growing 5k a turn: 177 turns of room");
        let t = &v["turns"][0]; assert_eq!(t["title"], "Last turn"); assert_eq!(t["parts"].as_array().unwrap().iter().map(|p| p["short"].as_str().unwrap()).collect::<Vec<_>>(), ["4", "95.3k", "4.9k", "7"]);
        assert_eq!(t["parts"][1]["exact"], "95,292 tokens"); assert_eq!(t["cost"], "$0.0966");
        let f = usage(&In { tier: "fast", ..thread("100157/1000000", "") }); assert!(f["turns"][0]["meta"].as_str().unwrap().contains("Fast ×2 cost"), "{}", f["turns"][0]["meta"]);
        assert_eq!(tv_sum(&["2/10/20/30/40/0/500/2/2", "1/1/2/3/4/0/50/1/1"]), "3/11/22/33/44/0/550/3/3"); assert_eq!(tv_sum(&["", ""]), ""); assert_eq!(tv_sum(&["", "1/1/1/1/1/0/5/1/1"]), "1/1/1/1/1/0/5/1/1");
        assert_eq!(v["totals"][0]["title"], "This thread"); assert_eq!((v["totals"][0]["tokens"].as_str(), v["totals"][0]["cost"].as_str()), (Some("2.2M"), Some("$2.38")));
        assert_eq!(v["totals"][0]["spark"].as_array().unwrap().len(), 3); assert_eq!(v["totals"][1]["title"], "Today");
        assert!(v["session"].as_array().unwrap().is_empty() && v["feeds"].as_array().unwrap().is_empty() && v["lanes"].as_array().unwrap().is_empty(), "a thread has no bot parts");
        assert_eq!(v["actions"][0]["id"], "compact");
        assert!(v["actions"].as_array().unwrap().iter().any(|a| a["id"] == "guardrails"));
        // near full: red, with the turns it has left
        let v = usage(&thread("930000/1000000", "1/1/870000 1/1/900000 1/1/930000")); assert_eq!((v["ctx"]["tone"].as_str(), v["ctx"]["hint"].as_str()), (Some("bad"), Some("about 2 more turns at this rate")));
        let v = usage(&thread("620000/1000000", "")); assert_eq!(v["ctx"]["tone"], "warn"); assert_eq!(v["ctx"]["hint"], "", "no growth known: no guess");
        let v = usage(&In { provider: "codex", ..Default::default() }); assert!(v["ctx"].is_null()); assert_eq!(v["ctxNote"], "codex does not report its context."); assert!(v["turns"].as_array().unwrap().is_empty());
    }
    // a thread run by Claude (its own cost), Antigravity on a model in the price table (an estimate) and Codex on one that is not (no cost)
    #[test] fn a_thread_of_priced_and_unpriced_models_uses_model_roles_and_single_footnote() {
        let mix = "claude|claude-opus-5-5\t1/100/0/0/10/0/1000000000/1/1/0/0\nantigravity|gemini-4-neon\t1/200/100/0/20/5/200000000/1/1/1/0\ncodex|gpt-5.6-codex\t1/50/0/0/5/0/0/0/1/0/55";
        let tv = "3/350/100/0/35/5/1200000000/2/3";
        let x = In { provider: "codex", model: "gpt-5.6-codex", tv, mix, last: "50/0/0/5/0/0/1793900000/irwo/codex|gpt-5.6-codex", now: 1_793_900_100, ..Default::default() };
        let v = usage(&x);
        assert_eq!((v["totals"][0]["tokens"].as_str(), v["totals"][0]["cost"].as_str()), (Some("485"), Some("~$1.20")), "clean cost without '+ unpriced' inline");
        assert!(v["unpriced"].as_array().unwrap().is_empty(), "legacy multi-line unpriced spam wall is empty");
        assert_eq!(v["unpricedNote"], "1 model has no published rate: gpt-5.6-codex (not included in cost totals).");
        let mr = v["modelRoles"].as_array().unwrap();
        let summary: Vec<String> = mr.iter().map(|r| format!("{}={}/{}", r["model"].as_str().unwrap(), r["tokens"].as_str().unwrap(), r["cost"].as_str().unwrap())).collect();
        assert_eq!(summary, ["Opus 5.5=110/$1.00", "gemini-4-neon=320/~$0.20", "gpt-5.6-codex=55/—"], "sorted by cost desc, unpriced shows em-dash");
        assert_eq!(mr[2]["priced"], false);
        assert_eq!(v["turns"][0]["cost"], "—", "the unpriced last turn shows em-dash");
        assert_eq!(chip("", tv, "", mix), "485 tok · ~$1.20+", "the chip: an estimate in it, and more left out");
        // one agent, every turn priced: no unpricedNote
        let one = In { tv: "1/100/0/0/10/0/1000000000/1/1", mix: "claude|claude-opus-5-5\t1/100/0/0/10/0/1000000000/1/1/0/0", ..Default::default() };
        let v = usage(&one); assert!(v["unpriced"].as_array().unwrap().is_empty() && v["unpricedNote"] == ""); assert_eq!(v["totals"][0]["cost"], "$1.00");
        // an Antigravity turn priced from the table says it is an estimate
        let est = In { last: "200/100/0/20/5/2000000/1793900000/irwotce/antigravity|gemini-4-neon", now: 1_793_900_100, ..Default::default() };
        let t = &usage(&est)["turns"][0]; assert_eq!(t["cost"], "~$0.0020"); assert!(t["costTip"].as_str().unwrap().contains("an estimate"));
    }
    #[test] fn historical_unpriced_models_reprice_cleanly_and_non_claude_ignores_stale_claude_speed() {
        // Historical mix where gemini-4-neon and gpt-6.2-sol were logged with 0 cost before pricing existed
        let mix = "antigravity|gemini-4-neon\t10/100000/900000/0/10000/0/0/0/10/0/1010000\ncodex|gpt-6.2-sol\t5/50000/200000/0/5000/0/0/0/5/0/255000";
        let tv = "15/150000/1100000/0/15000/0/0/0/15";
        let est = |m: &str, i: u64, r: u64, _w: u64, o: u64| match m {
            "antigravity|gemini-4-neon" => Some(i * 3_000 + r * 150 + o * 15_000),
            "codex|gpt-6.2-sol" => Some(i * 2_000 + r * 100 + o * 10_000),
            _ => None,
        };
        let x = In {
            provider: "antigravity",
            model: "gemini-4-neon",
            tv,
            mix,
            // Stale Claude speed ("0/0/100/50/600/...") must NOT leak 0.6 s onto an Antigravity turn!
            speed: "0/0/100/50/600/0/0/0",
            last: "10000/90000/0/1000/0/0/1793900000/irwo/antigravity|gemini-4-neon",
            last_dur_ms: 14_000,
            ring: "50000/0/10000/1793899000/gpt-6.2-sol 101000/0/20000/1793900000/gemini-4-neon",
            now: 1_793_900_100,
            price_fn: Some(&est),
            ..Default::default()
        };
        let v = usage(&x);
        assert_eq!(v["unpricedNote"], "", "both models are now priced via TABLE fallback");
        assert!(v["turns"][0]["meta"].as_str().unwrap().contains("90% cache"), "last turn includes cache hit %: {}", v["turns"][0]["meta"]);
        assert_eq!(v["turns"][0]["cacheHitPct"], 90);
        assert!(v["turns"][0]["meta"].as_str().unwrap().contains("14.0 s"), "uses real wall time, not stale 0.6 s: {}", v["turns"][0]["meta"]);
        assert!(!v["turns"][0]["meta"].as_str().unwrap().contains("0.6 s"));
        assert!(v["turns"][0]["cost"].as_str().unwrap().starts_with("~$"), "last turn repriced: {}", v["turns"][0]["cost"]);
        assert_eq!(v["totals"][0]["cost"].as_str().unwrap(), "~$0.76", "total repriced");
        assert_eq!(chip_with_prices("", tv, "", mix, Some(&est)), "1.3M tok · ~$0.76", "composer chip matches popover cost with no trailing +");
        let bars = v["totals"][0]["sparkBars"].as_array().unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0]["model"], "gpt-6.2-sol");
        assert_eq!(bars[1]["model"], "gemini-4-neon");
        assert_ne!(bars[0]["colorIdx"], bars[1]["colorIdx"], "distinct models get distinct sparkline colors");
    }
    #[test] fn a_running_turn_is_an_estimate() {
        let mut x = thread("100157/1000000", ""); x.running = true; x.live = "10/20000/3000/2000/2700000";
        let v = usage(&x); assert_eq!(v["turns"][0]["title"], "This turn so far"); assert_eq!(v["turns"][0]["cost"], "~$0.0027"); assert_eq!(v["turns"][1]["title"], "Last turn");
        assert!(v["actions"].as_array().unwrap().iter().all(|a| a["id"] != "compact"), "no compacting while a turn runs");
    }
    #[test] fn a_bots_panel_says_what_feeds_its_turns_and_its_lanes_and_model_roles() {
        let mut x = thread("100157/1000000", ""); x.began = 1_793_890_000; x.handed = (1_793_800_000, "account switch");
        x.mix = "antigravity|gemini-4-neon\t10/50000/450000/0/5000/0/292500000/10/10/10/0";
        x.tasks = ("2/10000/90000/0/1000/0/50000000/2/2".into(), 1, "claude|claude-fable-5-2[1m]\t2/10000/90000/0/1000/0/50000000/2/2/0/0".into());
        x.bot = Some(Bot { name: "Bub".into(), uber: true, routines_filed: true, mems: vec![("user".into(), 100), ("pref".into(), 300), ("fact".into(), 900)], waiting: vec![],
            lanes: vec![("runs".into(), "2026-11-05|12/100000/200000/0/5000/0/840000000/12/12|claude|".into(), "".into()), ("office".into(), "2026-11-04|1/1/1/1/1/0/1/1/1|claude|a1".into(), "kelly".into())],
            role_mix: vec![
                ("runs".into(), "antigravity|gemini-4-neon\t12/100000/200000/0/5000/0/405000000/12/12/12/0".into()),
                ("routines".into(), "claude|claude-haiku-4-5\t3/30000/60000/0/2000/0/46000000/3/3/0/0".into()),
            ] });
        let v = usage(&x);
        assert_eq!(v["kind"], "bot"); assert_eq!(v["botName"], "Bub"); assert_eq!(v["totals"][0]["title"], "This chat");
        assert_eq!(v["totals"].as_array().unwrap().len(), 2, "max 2 totals columns (This chat + Today), no duplicate With its 1 task column");
        assert!(v["totals"][0]["taskDelta"].as_str().unwrap().contains("+101k in 1 task"));
        assert_eq!(v["session"][0]["value"], "since 3 h ago"); assert_eq!(v["session"][1]["value"], "account switch · 28 h ago");
        let f: Vec<String> = v["feeds"].as_array().unwrap().iter().map(|f| format!("{}={}", f["label"].as_str().unwrap(), f["value"].as_str().unwrap())).collect();
        assert_eq!(f, ["Memory=1 user, 1 rule + 1 matched", "Preferences=1 rule", "Handover=none waiting"]);
        assert_eq!(v["feeds"][0]["meter"], "402 / 2.4k"); assert!(v["feeds"][0]["tip"].as_str().unwrap().contains("the other 1 saved"));
        assert_eq!(v["feeds"][1]["sub"], "same rules · back office");
        let l = v["lanes"].as_array().unwrap(); assert_eq!(l.len(), 1, "yesterday's back office is not today's: {l:?}"); assert_eq!((l[0]["name"].as_str(), l[0]["tokens"].as_str(), l[0]["account"].as_str()), (Some("Mailroom triage"), Some("305k"), Some("")));
        assert_eq!(v["totals"][1]["sub"], "15 turns · chat + mail");
        assert!(v["totals"][1]["cost"].as_str().unwrap().starts_with("~$"), "today cost carries ~ when estimated: {}", v["totals"][1]["cost"]);
        assert!(v["lanesNote"].as_str().unwrap().contains("never fill this chat's context"));
        let mr = v["modelRoles"].as_array().unwrap();
        assert_eq!(mr.len(), 3);
        assert_eq!(mr[0]["model"], "gemini-4-neon");
        assert_eq!(mr[0]["roles"], json!(["Main chat", "Mailroom triage"]));
        assert_eq!(mr[0]["roleBreakdownLine"], "Main chat 505k · Mailroom triage 305k");
        assert_eq!(v["modelRolesTitle"], "All of Bub's work");
        assert!(v["modelRolesTotal"].as_str().unwrap().contains("1M"), "{}", v["modelRolesTotal"]);
        assert!(v["modelRolesMore"].is_null());
        assert_eq!(mr[1]["model"], "Fable 5.2");
        assert_eq!(mr[1]["roles"], json!(["Subthreads"]));
        assert_eq!(mr[2]["model"], "Haiku 4.5");
        assert_eq!(mr[2]["roles"], json!(["Routines"]));
    }
    #[test] fn huge_token_and_cost_totals_format_compactly() {
        assert_eq!(
            [99_949_999, 100_000_000, 999_499_999, 999_500_000, 1_000_000_000, 4_634_100_000, 12_340_000_000, 123_400_000_000, 1_250_000_000_000].map(human),
            ["99.9M", "100M", "999M", "1B", "1B", "4.63B", "12.3B", "123B", "1.25T"]
        );
        assert_eq!(
            [999_499_999, 999_500_000, 4_634_100_000, 12_340_000_000, 1_250_000_000_000].map(short),
            ["999M", "1B", "4.6B", "12B", "1.3T"]
        );
        assert_eq!(money(1_957_120_000_000), "$1,957.12");
        assert_eq!(money(10_000_000_000_000), "$10,000.00");
        assert_eq!(money(123_456_784_000_000), "$123,456.78");
        assert_eq!(usd(1_957_120_000_000), "$1,957.12");
        assert_eq!(usd(10_000_000_000_000), "$10,000.00");
        assert!(human(u64::MAX).ends_with('T'));
        assert!(short(u64::MAX).ends_with('T'));
        assert!(money(u64::MAX).starts_with('$'));
        assert_eq!(
            chip("65200/1000000", "5071/1000000/4634100000/0/0/0/1957120000000/5071/5071", "", ""),
            "4.6B tok · $1,957.12 · ctx 6%"
        );

        let mut x = thread("65200/1000000", "10/1/50000 20/1/60000 30/1/65200");
        x.tv = "5071/1000000/4633100000/0/0/0/1957120000000/5071/5071";
        x.tasks = ("12/100000/109000/0/0/0/480000000/12/12".into(), 1, String::new());
        x.today = "2026-11-05|6/100000/17600000/0/0/0/760000000/6/6|";
        x.bot = Some(Bot {
            name: "Bub".into(),
            lanes: vec![("runs".into(), "2026-11-05|1200/100000/1330000/0/0/0/23500000/1200/1200|claude|".into(), "".into())],
            ..Default::default()
        });
        let v = usage(&x);
        let tots = v["totals"].as_array().unwrap();
        assert_eq!(tots.len(), 2);
        assert_eq!((tots[0]["title"].as_str(), tots[0]["tokens"].as_str(), tots[0]["cost"].as_str()), (Some("This chat"), Some("4.63B"), Some("$1,957.12")));
        assert!(tots[0]["tip"].as_str().unwrap().contains("4,634,100,000 tokens"));
        assert_eq!(tots[0]["taskDelta"], "+209k in 1 task · $0.48");
        assert_eq!((tots[1]["title"].as_str(), tots[1]["tokens"].as_str(), tots[1]["cost"].as_str()), (Some("Today"), Some("19.1M"), Some("$0.78")));
        assert_eq!(tots[1]["sub"], "1,206 turns · chat + mail");
        assert_eq!(v["lanes"][0]["sub"], "1,200 turns");
    }
    #[test] fn unrecorded_models_and_more_than_five_models_summarize_cleanly() {
        let mix = [
            "claude|claude-opus-5-5\t10/1000/0/0/100/0/5000000000/10/10/0/0",
            "antigravity|gemini-4-neon\t10/1000/0/0/100/0/4000000000/10/10/10/0",
            "codex|gpt-6.1-sol\t10/1000/0/0/100/0/3000000000/10/10/10/0",
            "claude|claude-fable-5-2[1m]\t5/1000/0/0/100/0/2000000000/5/5/0/0",
            "codex|gpt-6.2-sol\t5/1000/0/0/100/0/1000000000/5/5/5/0",
            "antigravity|default\t100/300000000/0/0/1000000/0/0/0/100/0/301000000",
            "codex|default\t9/3700000/0/0/50000/0/0/0/9/0/3750000",
        ].join("\n");
        let x = In { tv: "149/303705000/0/0/1050500/0/15000000000/40/149", mix: &mix, ..Default::default() };
        let v = usage(&x);
        let mr = v["modelRoles"].as_array().unwrap();
        assert_eq!(mr.len(), 7);
        assert_eq!(mr[5]["model"], "Model not recorded");
        assert_eq!(mr[5]["provider"], "Antigravity");
        assert_eq!(mr[5]["unrecorded"], true);
        assert_eq!(mr[6]["model"], "Model not recorded");
        assert_eq!(mr[6]["provider"], "Codex");
        assert_eq!(v["modelRolesMore"]["count"], 2);
        assert_eq!(v["modelRolesMore"]["label"], "2 more models · 305M · —");
        assert_eq!(v["unpricedNote"], "305M tokens from earlier turns had no model recorded (not included in cost totals).");
    }
    #[test] fn tv_sum_and_mix_helpers_match_reference_on_large_inputs() {
        // Heterogeneous lengths, empty strings, invalid tokens
        assert_eq!(tv_sum(&[]), "");
        assert_eq!(tv_sum(&["", ""]), "");
        assert_eq!(tv_sum(&["1/2", "", "3/4/5"]), "4/6/5");
        assert_eq!(tv_sum(&["bad/10", "5/20"]), "5/30");
        // 500-entry parity against naive reference
        let items: Vec<String> = (1..=500u64)
            .map(|i| format!("{i}/{}/{}/{}/{}/0/{}/{i}/{i}", i * 100, i * 200, i * 50, i * 25, i * 1_000_000))
            .collect();
        let refs: Vec<&str> = items.iter().map(String::as_str).collect();
        let got = tv_sum(&refs);
        let sum_i: u64 = (1..=500).sum();
        assert_eq!(
            got,
            format!("{sum_i}/{}/{}/{}/{}/0/{}/{sum_i}/{sum_i}", sum_i * 100, sum_i * 200, sum_i * 50, sum_i * 25, sum_i * 1_000_000)
        );
        // Split-sum associativity: tv_sum(&[self, &tv_sum(&kids)]) == tv_sum(&[self, kids...])
        let self_tv = "7/700/1400/350/175/0/7000000/7/7";
        let all_refs: Vec<&str> = std::iter::once(self_tv).chain(refs.iter().copied()).collect();
        assert_eq!(tv_sum(&[self_tv, &got]), tv_sum(&all_refs));

        // mix_flags and chip_with_prices_mixes equivalence
        let m1 = "claude|claude-sonnet-4-5\t2/1000/2000/0/500/0/10000000/2/2/0/0";
        let m2 = "codex|gpt-6\t1/500/0/0/100/0/5000000/1/1/1/0\nantigravity|default\t1/100/0/0/50/0/0/0/1/0/150";
        let combined = format!("{m1}\n{m2}");
        assert_eq!(mix_flags(m1), (false, false));
        assert_eq!(mix_flags(m2), (true, true));
        assert_eq!(mix_flags(&combined), mix_flags_multi(&[m1, m2]));
        let c_single = chip_with_prices("1000/200000", "4/1600/2000/0/650/0/15000000/3/4", "", &combined, None);
        let c_multi = chip_with_prices_mixes("1000/200000", "4/1600/2000/0/650/0/15000000/3/4", "", &[m1, m2], None);
        assert_eq!(c_single, c_multi);
    }
    #[test] fn spend_insights_flag_quota_speed_effort_cache_and_tasks_and_stay_quiet_when_healthy() {
        // Healthy small thread: zero insights, clean efficiency summary
        let clean = In { provider: "claude", model: "sonnet", usage: "15000/200000", tv: "2/5000/15000/1000/1000/0/40000000/2/2", effort: "medium", quota_left: Some(80), quota_window: "5-hour", ..Default::default() };
        let cv = usage(&clean);
        assert!(cv["insights"].as_array().unwrap().is_empty(), "healthy thread should not nag: {:?}", cv["insights"]);
        assert_eq!(cv["efficiency"]["avgTokens"], "11k");
        assert_eq!(cv["efficiency"]["cacheHitPct"], 71);
        assert!(cv["efficiency"]["line"].as_str().unwrap().contains("11k/turn"), "{}", cv["efficiency"]);

        // Heavy smaller-plan drain: Fast speed + 8% quota left + xhigh effort + 88% context -> capped at top 4 prioritized warnings
        let hot = In { provider: "codex", model: "gpt-6.1-sol", usage: "176000/200000", tv: "10/500000/100000/100000/50000/0/3500000000/10/10",
            tier: "ultrafast", effort: "xhigh", quota_left: Some(8), quota_window: "5-hour", quota_reset: "17:30", quota_stop_on: false, ..Default::default() };
        let hv = usage(&hot);
        let ins = hv["insights"].as_array().unwrap();
        assert_eq!(ins.len(), 4, "capped at top 4 insights: {ins:?}");
        assert_eq!(ins[0]["tone"], "warn"); assert!(ins[0]["title"].as_str().unwrap().contains("UltraFast"));
        assert_eq!(ins[1]["tone"], "bad"); assert!(ins[1]["title"].as_str().unwrap().contains("5-hour quota low (8% left)"));
        assert!(ins[1]["detail"].as_str().unwrap().contains("Quota Stop"));
        assert!(ins[2]["title"].as_str().unwrap().contains("High reasoning effort (xhigh)"));
        assert_eq!(ins[3]["tone"], "bad"); assert!(ins[3]["title"].as_str().unwrap().contains("Large context (88% full)"));

        // Low cache reuse + delegated tasks dominating spend
        let mut sub = In { provider: "claude", model: "opus", usage: "40000/200000", tv: "6/80000/10000/10000/5000/0/400000000/6/6", ..Default::default() };
        sub.tasks = ("4/100000/100000/0/5000/0/600000000/4/4".into(), 2, String::new());
        let sv = usage(&sub);
        let sins = sv["insights"].as_array().unwrap();
        assert!(sins.iter().any(|i| i["title"].as_str().unwrap().contains("Low cache reuse (10%)")), "{sins:?}");
        assert!(sins.iter().any(|i| i["title"].as_str().unwrap().contains("Delegated tasks used 66%")), "{sins:?}");
        assert_eq!(sv["efficiency"]["taskSharePct"], 66);
    }
}
