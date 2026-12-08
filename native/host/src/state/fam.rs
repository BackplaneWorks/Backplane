//! The settings families the first fold left out: uber ops, wake subscriptions, named locks,
//! token totals and the last turn, a reminder's Act, and the task tools' todo edits. Each is a pure fold over
//! `State` with no state of its own: bounded by the settings it writes, which fold keeps too. Equal to State.replay for
//! these events by the differential oracle (test/parity/oracle, `--skip none`).
#[path = "json.rs"] pub mod json;
#[path = "uber.rs"] mod uber;
#[path = "todo.rs"] mod todo;
#[path = "liveness.rs"] pub mod liveness;
#[path = "watchdog.rs"] pub mod watchdog;
#[path = "turnend.rs"] pub mod turnend;
#[path = "summary.rs"] pub mod summary;
#[path = "star.rs"] pub mod star;
#[path = "ext.rs"] pub mod ext;
#[path = "policy.rs"] pub mod policy;
#[path = "autosettle.rs"] pub mod autosettle;
pub use ext::{on_post, Ext};
use json::*;
use super::State;
use serde_json::{json, Value};

fn s<'a>(e: &'a Value, k: &str) -> &'a str { gstr(e, k, "") }
fn n(e: &Value, k: &str) -> u64 { gnat(e, k, 0) }

/// Kinds this module folds; `None` never (the decoder is lenient: every field defaults). Other kinds are not ours: `Some(())`.
pub fn fold(st: &mut State, kind: &str, e: &Value) -> Option<()> {
    match kind {
        "MailPosted" => ext::mail_posted(st, s(e, "id"), s(e, "to"), s(e, "kind"), n(e, "at")),
        "TaskDelivered" => ext::delivered(st, s(e, "task")),
        "Reminded" => { let (id, th, at) = (s(e, "id"), s(e, "thread"), n(e, "at")); let rid = format!("remind:{id}:{at}"); st.post(th, &rid); on_post(st, th, &rid, at, None); }
        "UberOp" => st.uberop(s(e, "uid"), s(e, "origin"), n(e, "n"), s(e, "stamp"), s(e, "op"), n(e, "at")),
        "TodosChanged" => st.todos_changed(s(e, "thread"), s(e, "who"), s(e, "data")),
        "WakeSet" => st.wake_set(e),
        "WakeDropped" => st.wake_drop(s(e, "id")),
        "LockChanged" => st.lock_changed(s(e, "name"), gobj(e, "lock")),
        "TurnUsage" => st.turn_usage(e),
        "MemorySaved" => { let (kind, key, text, tags) = (s(e, "kind"), s(e, "key"), s(e, "text"), s(e, "tags"));
            // Mem.line's characters: "- [kind] key: text (tags)"
            let chars = 7 + kind.chars().count() + key.chars().count() + text.chars().count() + if tags.is_empty() { 0 } else { 3 + tags.chars().count() };
            st.ext.mems.insert(format!("{}\u{1f}{key}", s(e, "bot")), (kind.into(), chars as u32, n(e, "at"))); }
        "MemoryForgot" => { st.ext.mems.remove(&format!("{}\u{1f}{}", s(e, "bot"), s(e, "key"))); }
        // DeployAsked and DeployBuilt: the Bend hub's deploy_main, which nothing writes now. Old logs still hold them; they count in seq and set nothing.
        // A hub moves to a new build only through its updater and the guard (update/, docs/deploy.md).
        _ => {}
    }
    Some(())
}

/// Launch.add: a line added to a list of lines once ("" has none)
fn add_line(v: &str, id: &str) -> String {
    if v.split('\n').any(|l| l == id) && !v.is_empty() { v.into() } else if v.is_empty() { id.into() } else { format!("{v}\n{id}") }
}

impl State {
    // ---- wake subscriptions: indexes hold ids, records live under wake.<id> ----
    fn wake_index(&mut self, key: &str, id: &str) { let v = add_line(&self.get(key, ""), id); self.set(key, &v); }
    fn wake_set(&mut self, e: &Value) {
        let (id, by, kind, target) = (s(e, "id"), s(e, "by"), s(e, "kind"), s(e, "target"));
        let events: Vec<Value> = elems(gobj(e, "events")).iter().map(|x| Value::String(x.as_str().unwrap_or("").into())).collect();
        let rec = json!({"id": id, "by": by, "kind": kind, "target": target, "events": events, "once": gbool(e, "once", true), "note": s(e, "note"),
                         "created": serde_json::Number::from(n(e, "at"))});
        self.set(&format!("wake.{id}"), &show(&rec));
        self.wake_index(&format!("wakes.by.{by}"), id);
        self.wake_index(&format!("wakes.on.{kind}:{target}"), id);
        if kind == "pr" || kind == "file" { self.wake_index("wakes.poll", id); }
    }
    fn wake_unindex(&mut self, key: &str, id: &str) {
        let v = self.get(key, "");
        let kept: Vec<&str> = if v.is_empty() { vec![] } else { v.split('\n').filter(|x| *x != id).collect() };
        self.set(key, &kept.join("\n"));
    }
    fn wake_drop(&mut self, id: &str) {
        let o = parse_or_null(&self.get(&format!("wake.{id}"), ""));
        self.wake_unindex("wakes.poll", id);
        self.wake_unindex(&format!("wakes.by.{}", gstr(&o, "by", "")), id);
        self.wake_unindex(&format!("wakes.on.{}:{}", gstr(&o, "kind", ""), gstr(&o, "target", "")), id);
        self.set(&format!("wake.{id}"), "");
    }

    // ---- named locks: lock.<name> is the record, locks.names the index ----
    fn lock_changed(&mut self, name: &str, l: &Value) {
        let party = |o: &Value| json!({"id": gstr(o, "id", ""), "kind": gstr(o, "kind", "thread"), "thread": gstr(o, "thread", ""), "note": gstr(o, "note", ""),
                                       "since": serde_json::Number::from(gnat(o, "since", 0)), "lease": serde_json::Number::from(gnat(o, "lease", 0))});
        let holder = match gobj(l, "holder") { Value::Null => Value::Null, o => party(o) };
        let waiters: Vec<Value> = elems(gobj(l, "waiters")).iter().map(party).collect();
        let mut m = serde_json::Map::new();
        m.insert("holder".into(), holder); m.insert("waiters".into(), Value::Array(waiters)); m.insert("ready".into(), Value::Bool(gbool(l, "ready", false)));
        if let o @ (Value::Object(_) | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_)) = gobj(l, "outside") {
            m.insert("outside".into(), json!({"pid": serde_json::Number::from(gnat(o, "pid", 0)), "cmd": gstr(o, "cmd", ""), "since": serde_json::Number::from(gnat(o, "since", 0))}));
        }
        self.set(&format!("lock.{name}"), &show(&Value::Object(m)));
        let v = add_line(&self.get("locks.names", ""), name); self.set("locks.names", &v);
    }

    // ---- token totals ----
    fn tok_sum(&mut self, key: &str, p: [u64; 6], ck: bool, kk: bool) { let v = tok_add(&self.get(key, ""), p, ck, kk); self.set(key, &v); }
    /// Tok.today: "<day>|<totals as tok_sum>|<tail>", the totals starting again on a new day
    fn tok_today(&mut self, key: &str, day: &str, p: [u64; 6], ck: bool, kk: bool, tail: &str) {
        let old = self.get(key, ""); let mut it = old.splitn(3, '|');
        let sum = if it.next() == Some(day) { it.next().unwrap_or("").to_string() } else { String::new() };
        let sum = tok_add(&sum, p, ck, kk);
        self.set(key, &format!("{day}|{sum}|{tail}"));
    }
    fn turn_usage(&mut self, e: &Value) {
        let (th, pv, mo, key, known, basis, at) = (s(e, "thread"), s(e, "provider"), s(e, "model"), s(e, "key"), s(e, "known"), s(e, "basis"), n(e, "at"));
        let mut p = [n(e, "input"), n(e, "cread"), n(e, "cwrite"), n(e, "output"), n(e, "reasoning"), n(e, "cost")];
        // Historical recovery: before agy_cli.rs stopped setting `"turn": true`, every Antigravity CLI turn emitted
        // cumulative conversation totals under key `"t:<sid>:<at>:<ci>/<co>"`. Recover true per-turn deltas on fold
        // so existing logs (and their totals, last turn, and 24-turn sparkline) telescope cleanly without double-counting.
        if pv == "antigravity" && basis.is_empty() {
            if let Some(sid) = key.strip_prefix("t:").and_then(|r| r.split(':').next()).filter(|s| !s.is_empty()) {
                let ck_key = format!("{th}\u{1f}{sid}");
                let raw = p;
                let mut stored = raw;
                if let Some(&prev) = self.ext.agy_cum.get(&ck_key) {
                    let prev_tok = prev[0] + prev[1] + prev[2] + prev[3];
                    let raw_tok = raw[0] + raw[1] + raw[2] + raw[3];
                    // Gate monotonicity on the 3 core cumulative counters (input, cache_read, output);
                    // optional counters (cwrite, reasoning/thinking_tokens) may be omitted (0) on a turn.
                    if prev_tok > 0
                        && raw[0] >= prev[0]
                        && raw[1] >= prev[1]
                        && raw[3] >= prev[3]
                        && raw_tok >= prev_tok
                    {
                        let d_in = raw[0] - prev[0];
                        let d_cr = raw[1] - prev[1];
                        let d_cw = raw[2].saturating_sub(prev[2]);
                        let d_out = raw[3] - prev[3];
                        let d_reas = raw[4].saturating_sub(prev[4]);
                        // Mid-session pricing cliff: if earlier turns were unpriced (prev[5] == 0) and this turn
                        // carries a cumulative cost (raw[5] > 0), price only this turn's delta instead of raw[5] - 0.
                        let d_cost = if prev[5] == 0 && raw[5] > 0 {
                            agy_cliff_cost(mo, d_in, d_cr, d_cw, d_out, raw[5], raw_tok)
                        } else if raw[5] >= prev[5] {
                            raw[5] - prev[5]
                        } else {
                            raw[5]
                        };
                        p = [d_in, d_cr, d_cw, d_out, d_reas, d_cost];
                        // Preserve high-water mark for optional counters omitted on this turn
                        stored[2] = raw[2].max(prev[2]);
                        stored[4] = raw[4].max(prev[4]);
                    }
                }
                self.ext.agy_cum.insert(ck_key, stored);
            }
        }
        if let Some(&start) = self.ext.turn_start.get(th) {
            if at > start && at - start < 86_400 {
                self.ext.last_dur_ms.insert(th.into(), (at - start) * 1000);
            } else {
                self.ext.last_dur_ms.remove(th);
            }
        }
        let x = { let ep = format!("{}{}", self.get("tok.epoch", ""), self.get("tok.recount", "")); if ep.is_empty() { "tok.".to_string() } else { format!("tok.{ep}.") } };
        let pj = self.threads.get(th).map(|t| t.project.clone()).unwrap_or_default();
        let pm = format!("{pv}|{}", if mo.is_empty() { "default" } else { mo });
        let (ck, kk) = (known.contains('c'), known.contains('o'));
        let (day, month) = (day_of(at), day_of(at).chars().take(7).collect::<String>());
        for k in [format!("{x}t.{th}"), format!("{x}d.{day}"), format!("{x}m.{month}"), format!("{x}mm.{month}|{pm}"), format!("{x}p.{pj}|{month}"),
                  format!("{x}dv.{day}|{}", pm.split('|').next().unwrap_or("")), format!("{x}dp.{day}|{pj}")] { self.tok_sum(&k, p, ck, kk); }
        let ds = format!("{x}daily.since"); if self.get(&ds, "").is_empty() { self.set(&ds, &at.to_string()); }
        let ml = format!("{x}ml.{month}"); let cur = self.get(&ml, "");
        let v = if cur.split('\n').any(|l| l == pm) { cur } else if cur.is_empty() { pm.clone() } else { format!("{cur}\n{pm}") }; self.set(&ml, &v);
        let sk = format!("{x}since"); if self.get(&sk, "").is_empty() { self.set(&sk, &at.to_string()); }
        // the Context panel's extra readings (present/tokstats.rs): the thread's day, its last turns (tokens/cost/context/at/model), and a mailroom lane's day + per-model mix
        self.tok_today(&format!("{x}td.{th}"), &day, p, ck, kk, "");
        // the thread's turns by agent and model (Tok.mix): the panel's per-model & role breakdown
        let mk = format!("{x}tm.{th}"); let v = mix_add(&self.get(&mk, ""), &pm, p, ck, kk, known.contains('e')); self.set(&mk, &v);
        let used = self.get(&format!("usage.{th}"), "").split('/').next().unwrap_or("0").parse::<u64>().unwrap_or(0);
        let rk = format!("{x}tr.{th}"); let ring = self.get(&rk, "");
        let safe_mo: String = (if mo.is_empty() { "default" } else { mo }).chars().map(|c| if c == ' ' || c == '/' { '_' } else { c }).collect();
        let me = format!("{}/{}/{used}/{at}/{safe_mo}", p[0] + p[1] + p[2] + p[3], p[5]);
        let mut r: Vec<&str> = ring.split(' ').filter(|x| !x.is_empty()).collect(); r.push(&me);
        let v = r[r.len().saturating_sub(24)..].join(" "); self.set(&rk, &v);
        let lane = if let Some(b) = self.runs.get(th).cloned() {
            let l = if self.ext.routine_runs.contains(th) { "routines" } else { "runs" };
            Some((b, l))
        } else {
            let o = self.get(&format!("mail.private.owner.{th}"), "");
            if o.is_empty() { None } else { Some((o, "office")) }
        };
        if let Some((bot, l)) = &lane {
            let acct = serde_json::from_str::<Value>(&self.get(&format!("account.thread.{th}.{pv}"), "")).ok().and_then(|b| b["id"].as_str().map(str::to_string)).unwrap_or_default();
            self.tok_today(&format!("{x}bl.{bot}|{l}"), &day, p, ck, kk, &format!("{pv}|{acct}"));
            let bmk = format!("{x}bm.{bot}|{l}");
            let bmv = mix_add(&self.get(&bmk, ""), &pm, p, ck, kk, known.contains('e'));
            self.set(&bmk, &bmv);
        }
        // Whole-bot rollup: chat + routines + mailroom runs + back-office + delegated child threads all roll up under the owning bot.
        let owner_bot = lane.as_ref().map(|(b, _)| b.clone()).or_else(|| self.owning_bot_of(th));
        if let Some(bot) = owner_bot {
            self.tok_sum(&format!("{x}bot.{bot}"), p, ck, kk);
            self.tok_today(&format!("{x}bd.{bot}"), &day, p, ck, kk, "");
            let bhk = format!("{x}bh.{bot}");
            let ring = crate::agents::budget::push_bot_ring(&self.get(&bhk, ""), at, p[0] + p[1] + p[2] + p[3]);
            self.set(&bhk, &ring);
        }
        self.set(&format!("tok.key.{th}"), key); self.set(&format!("tok.basis.{th}"), basis);
        self.set(&format!("turn.last.{th}"), &format!("{}/{}/{}/{}/{}/{}/{at}/{known}/{pm}", p[0], p[1], p[2], p[3], p[4], p[5]));
    }
    /// Resolve the bot that owns `th`: its main chat thread, a mailroom run, a private back-office thread, or an ancestor thread (delegated child).
    pub fn owning_bot_of(&self, th: &str) -> Option<String> {
        let mut cur = th.to_string();
        for _ in 0..6 {
            if cur.is_empty() { return None }
            if let Some(b) = self.bot_of_thread(&cur) { return Some(b) }
            if let Some(b) = self.runs.get(&cur) { return Some(b.clone()) }
            let o = self.get(&format!("mail.private.owner.{cur}"), "");
            if !o.is_empty() { return Some(o) }
            let next = {
                let p = self.get(&format!("thread.parent.{cur}"), "");
                if !p.is_empty() {
                    p
                } else {
                    self.tasks.values().find(|(_, c, _, _)| c == &cur).map(|(p, _, _, _)| p.clone()).unwrap_or_default()
                }
            };
            if next.is_empty() || next == cur { return None }
            cur = next;
        }
        None
    }
}

/// Pure deterministic delta cost for a historical Antigravity mid-session pricing cliff (prev cost == 0, raw cost > 0).
/// Kept self-contained in `state/fam.rs` so standalone state binaries (`rust-digest`, `screen-audit`) stay decoupled from `agents/`.
fn agy_cliff_cost(mo: &str, d_in: u64, d_cr: u64, d_cw: u64, d_out: u64, raw_cost: u64, raw_tok: u64) -> u64 {
    let base = mo.trim().to_ascii_lowercase();
    let base = base.rsplit('|').next().unwrap_or(&base);
    let base = base.rsplit('/').next().unwrap_or(base);
    let base = base.split('[').next().unwrap_or(base);
    let rates: Option<(u64, u64, u64, u64)> = if base.starts_with("gemini-4-neon") {
        Some((3_000, 150, 3_000, 15_000))
    } else if base.starts_with("gemini-4-carbon") {
        Some((4_000, 200, 4_000, 20_000))
    } else if base.starts_with("gemini-4-hydrogen") {
        Some((1_500, 75, 1_500, 7_500))
    } else {
        None
    };
    if let Some((ri, rcr, rcw, ro)) = rates {
        d_in.saturating_mul(ri)
            .saturating_add(d_cr.saturating_mul(rcr))
            .saturating_add(d_cw.saturating_mul(rcw))
            .saturating_add(d_out.saturating_mul(ro))
    } else if raw_tok > 0 {
        let d_tok = d_in.saturating_add(d_cr).saturating_add(d_cw).saturating_add(d_out);
        ((raw_cost as u128) * (d_tok as u128) / (raw_tok as u128)) as u64
    } else {
        0
    }
}

/// Tok.sum: a turn added to "turns/in/cread/cwrite/out/reasoning/cost/costTurns/knownTurns"
fn tok_add(old: &str, p: [u64; 6], ck: bool, kk: bool) -> String {
    let part = |i: usize| num(old.split('/').nth(i).unwrap_or("0"));
    let mut v = vec![part(0) + 1];
    for (i, x) in p.iter().enumerate() { v.push(part(i + 1) + x); }
    v.push(part(7) + ck as u64); v.push(part(8) + kk as u64);
    v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("/")
}
/// Tok.mix: a turn added to a thread's lines by agent and model, "<provider>|<model>\t<tok_add's nine>/<estimated turns>/<unpriced tokens>" each,
/// in the order first seen. An estimated turn was priced by Backplane's table (`known` has `e`); an unpriced one counted tokens and no cost.
pub fn mix_add(old: &str, pm: &str, p: [u64; 6], ck: bool, kk: bool, est: bool) -> String {
    let unpriced = if ck { 0 } else { p[0] + p[1] + p[2] + p[3] };
    let add = |v: &str| { let t = tok_add(&v.split('/').take(9).collect::<Vec<_>>().join("/"), p, ck, kk); let part = |i: usize| num(v.split('/').nth(i).unwrap_or("0"));
        format!("{t}/{}/{}", part(9) + est as u64, part(10) + unpriced) };
    let mut found = false;
    let mut lines: Vec<String> = old.split('\n').filter(|l| !l.is_empty()).map(|l| match l.split_once('\t') {
        Some((k, v)) if k == pm => { found = true; format!("{k}\t{}", add(v)) }
        _ => l.to_string() }).collect();
    if !found { lines.push(format!("{pm}\t{}", add(""))) }
    lines.join("\n")
}
/// Tok.day: the UTC day of a moment, "2026-10-15" (H. Hinnant's civil_from_days)
pub fn day_of(at: u64) -> String {
    let z = (at / 86400) as i64 + 719468;
    let era = z.div_euclid(146097); let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fold_all(lines: &[String]) -> State { let mut st = State::new(); for l in lines { st.apply_line(l); } st }
    fn ev(v: Value) -> String { serde_json::to_string(&v).unwrap() }
    #[test] fn tok_day_matches_civil_dates() {
        // rust tok_day_matches_civil_dates
        assert_eq!(day_of(0), "1970-01-01"); assert_eq!(day_of(1_793_900_000), "2026-11-05"); assert_eq!(day_of(951_782_400), "2000-02-29"); assert_eq!(day_of(86399), "1970-01-01");
    }
    #[test] fn tok_totals_add_per_dimension_and_the_last_turn_is_kept() {
        // rust tok_totals_add_per_dimension_and_the_last_turn_is_kept
        let t = |k: &str| ev(json!({"$":"TurnUsage","thread":"t1","provider":"claude","model":"","key":k,"input":1,"cread":2,"cwrite":3,"output":4,"reasoning":5,"cost":6,"known":"co","basis":"b","at":1_793_900_000}));
        let st = fold_all(&[t("a"), t("b")]);
        assert_eq!(st.settings["tok.t.t1"], "2/2/4/6/8/10/12/2/2"); assert_eq!(st.settings["tok.d.2026-11-05"], "2/2/4/6/8/10/12/2/2");
        assert_eq!(st.settings["turn.last.t1"], "1/2/3/4/5/6/1793900000/co/claude|default"); assert_eq!(st.settings["tok.ml.2026-11"], "claude|default");
        assert_eq!(st.settings["tok.key.t1"], "b");
    }
    // a thread switched Claude → Antigravity → Codex: its totals, its project's and its day's add every agent's turns
    #[test] fn a_thread_run_by_three_agents_counts_all_of_them() {
        let pj = ev(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","provider":"claude","model":"","at":1}));
        let claude = ev(json!({"$":"TurnUsage","thread":"t1","provider":"claude","model":"claude-opus-5-5","key":"u1","input":100,"cread":0,"cwrite":0,"output":10,"reasoning":0,"cost":1000,"known":"irwoc","basis":"c:1000","at":1_793_900_000}));
        let agy = ev(json!({"$":"TurnUsage","thread":"t1","provider":"antigravity","model":"gemini-4-neon","key":"t:A:1:300/20","input":200,"cread":100,"cwrite":0,"output":20,"reasoning":5,"cost":2000,"known":"irwotce","at":1_793_900_100}));
        let codex = ev(json!({"$":"TurnUsage","thread":"t1","provider":"codex","model":"gpt-5.6-codex","key":"x:S:50/5","input":50,"cread":0,"cwrite":0,"output":5,"reasoning":0,"cost":0,"known":"irwo","basis":"x:S:50/0/0/5/0/0","at":1_793_900_200}));
        let st = fold_all(&[pj, claude, agy, codex]);
        assert_eq!(st.settings["tok.t.t1"], "3/350/100/0/35/5/3000/2/3", "tokens of all three, the cost of the two priced");
        assert_eq!(st.settings["tok.p.p1|2026-11"], "3/350/100/0/35/5/3000/2/3", "the project's month");
        assert_eq!(st.settings["tok.d.2026-11-05"], "3/350/100/0/35/5/3000/2/3", "the day");
        assert_eq!(st.settings["tok.tm.t1"], "claude|claude-opus-5-5\t1/100/0/0/10/0/1000/1/1/0/0\nantigravity|gemini-4-neon\t1/200/100/0/20/5/2000/1/1/1/0\ncodex|gpt-5.6-codex\t1/50/0/0/5/0/0/0/1/0/55",
            "by agent and model: the estimated turn and the unpriced tokens");
    }
    #[test] fn the_context_panel_gets_its_day_its_last_turns_and_its_lanes() {
        let t = |th: &str, at: u64| ev(json!({"$":"TurnUsage","thread":th,"provider":"claude","model":"","key":"k","input":1,"cread":2,"cwrite":3,"output":4,"reasoning":0,"cost":6,"known":"co","basis":"b","at":at}));
        let st = fold_all(&[ev(json!({"$":"UsageSet","thread":"t1","used":500,"window":1000,"at":1})), t("t1", 1_793_900_000), t("t1", 1_793_900_100),
            ev(json!({"$":"RunSet","thread":"run-b-1","bot":"b","conv":"c","mail":"m","at":1})), t("run-b-1", 1_793_800_000), t("run-b-1", 1_793_900_000),
            ev(json!({"$":"MemorySaved","bot":"b","key":"k1","kind":"pref","text":"quiet","tags":"","at":5})), ev(json!({"$":"MemorySaved","bot":"b","key":"k2","kind":"fact","text":"x","tags":"t","at":5})), ev(json!({"$":"MemoryForgot","bot":"b","key":"k2","at":6})),
            ev(json!({"$":"SessionSet","id":"t1","session":"S1","at":7})), ev(json!({"$":"TurnQueued","thread":"t1","msg":"handoff:switch:account9-1","text":"x","at":9}))]);
        assert_eq!(st.settings["tok.td.t1"], "2026-11-05|2/2/4/6/8/0/12/2/2|"); assert_eq!(st.settings["tok.tr.t1"], "10/6/500/1793900000/default 10/6/500/1793900100/default");
        assert_eq!(st.settings["tok.bl.b|runs"], "2026-11-05|1/1/2/3/4/0/6/1/1|claude|", "a new day starts the lane's count again");
        assert!(st.settings["tok.bm.b|runs"].starts_with("claude|default\t2/2/4/6/8/0/12/2/2/0/0"), "bot role mix tracks all turns for that role");
        assert_eq!(st.ext.mems.len(), 1); assert_eq!(st.ext.mems["b\u{1f}k1"], ("pref".to_string(), "- [pref] k1: quiet".chars().count() as u32, 5));
        let s = &st.ext.sess["t1"]; assert_eq!((s.began, s.handed, s.why.as_str()), (7, 9, "account switch"));
    }
    #[test] fn historical_antigravity_cumulative_turn_usage_recovers_true_deltas_and_handles_compaction() {
        // Reproduces the exact 920M/turn -> 231B bug: 5 historical Antigravity turns on one session emitting cumulative totals
        let mk = |at: u64, inp: u64, cread: u64, out: u64, cost: u64| ev(json!({
            "$":"TurnUsage","thread":"t-bot","provider":"antigravity","model":"gemini-4-neon",
            "key":format!("t:sid-1:{at}:{}/{out}", inp + cread),
            "input":inp,"cread":cread,"cwrite":0,"output":out,"reasoning":0,"cost":cost,"known":"irwotce","at":at
        }));
        let st = fold_all(&[
            ev(json!({"$":"TurnChanged","thread":"t-bot","state":"running","at":1000})),
            mk(1012, 100_000, 900_000, 1_000, 450_000_000),
            ev(json!({"$":"TurnChanged","thread":"t-bot","state":"running","at":1100})),
            mk(1108, 120_000, 1_500_000, 2_500, 622_500_000),
            ev(json!({"$":"TurnChanged","thread":"t-bot","state":"running","at":1200})),
            mk(1215, 130_000, 2_100_000, 3_000, 750_000_000),
            // Compaction/reset drops counters below previous cumulative reading -> takes new reading directly, no negative delta
            ev(json!({"$":"TurnChanged","thread":"t-bot","state":"running","at":1300})),
            mk(1305, 25_000, 100_000, 500, 97_500_000),
        ]);
        // Sum must telescope to (130k+25k) in, (2.1M+100k) cread, (3k+500) out, (750M+97.5M) cost — NOT the triangular sum!
        assert_eq!(st.settings["tok.t.t-bot"], "4/155000/2200000/0/3500/0/847500000/4/4");
        assert_eq!(st.settings["turn.last.t-bot"], "25000/100000/0/500/0/97500000/1305/irwotce/antigravity|gemini-4-neon");
        assert_eq!(st.ext.last_dur_ms.get("t-bot").copied(), Some(5_000));
        // Ring has 4 distinct, non-flat per-turn token counts with timestamps and model names
        let ring: Vec<&str> = st.settings["tok.tr.t-bot"].split(' ').collect();
        assert_eq!(ring, [
            "1001000/450000000/0/1012/gemini-4-neon",
            "621500/172500000/0/1108/gemini-4-neon",
            "610500/127500000/0/1215/gemini-4-neon",
            "125500/97500000/0/1305/gemini-4-neon",
        ]);
    }
    #[test] fn historical_antigravity_handles_mid_session_pricing_cliff_and_omitted_thinking_tokens() {
        let mk = |at: u64, inp: u64, cread: u64, out: u64, reas: u64, cost: u64, known: &str| ev(json!({
            "$":"TurnUsage","thread":"t-cliff","provider":"antigravity","model":"gemini-4-neon",
            "key":format!("t:sid-cliff:{at}:{}/{out}", inp + cread),
            "input":inp,"cread":cread,"cwrite":0,"output":out,"reasoning":reas,"cost":cost,"known":known,"at":at
        }));
        let st = fold_all(&[
            // Turn 1: pre-pricing era (cost=0), has thinking_tokens=5000
            mk(100, 60_000_000, 850_000_000, 2_000_000, 5_000, 0, "irwot"),
            // Turn 2: first turn AFTER pricing landed (cumulative cost=$340!), AND thinking_tokens omitted (0)!
            // Must NOT inject a +912M token spike (from reasoning 0 < 5000) AND must NOT assign $340 cumulative cost to Turn 2!
            mk(200, 60_100_000, 851_000_000, 2_002_000, 0, 340_000_000_000, "irwotce"),
        ]);
        // Delta for Turn 2: 100k in ($0.30) + 1M cread ($0.15) + 2k out ($0.03) = $0.48 = 480_000_000 nano-USD (NOT $340!)
        assert_eq!(st.settings["turn.last.t-cliff"], "100000/1000000/0/2000/0/480000000/200/irwotce/antigravity|gemini-4-neon");
        assert_eq!(st.settings["tok.t.t-cliff"], "2/60100000/851000000/0/2002000/5000/480000000/1/2");
    }
    #[test] fn routine_runs_attribute_separately_from_mailroom_triage() {
        let u = |th: &str, mo: &str, at: u64| ev(json!({"$":"TurnUsage","thread":th,"provider":"claude","model":mo,"key":"k","input":100,"cread":200,"cwrite":0,"output":50,"reasoning":0,"cost":500,"known":"irwoc","basis":"b","at":at}));
        let st = fold_all(&[
            ev(json!({"$":"RunSet","thread":"run-mail","bot":"b1","conv":"mail:m1","mail":"m1","at":1})),
            ev(json!({"$":"RunSet","thread":"run-rout","bot":"b1","conv":"routine:daily","mail":"m2","at":2})),
            u("run-mail", "claude-haiku-4-5", 1_793_900_000),
            u("run-rout", "claude-sonnet-5-5", 1_793_900_010),
        ]);
        assert!(st.settings["tok.bm.b1|runs"].starts_with("claude|claude-haiku-4-5\t1/100/200/0/50"));
        assert!(st.settings["tok.bm.b1|routines"].starts_with("claude|claude-sonnet-5-5\t1/100/200/0/50"));
    }
    #[test] fn wake_drop_unindexes_and_blanks_the_record() {
        // rust wake_drop_unindexes_and_blanks_the_record
        let st = fold_all(&[ev(json!({"$":"WakeSet","id":"w1","by":"t","kind":"pr","target":"5","events":["merged"],"once":true,"note":"n","at":9})),
                            ev(json!({"$":"WakeSet","id":"w2","by":"t","kind":"pr","target":"6","events":[],"at":9})), ev(json!({"$":"WakeDropped","id":"w1","at":10}))]);
        assert_eq!(st.settings["wakes.by.t"], "w2"); assert_eq!(st.settings["wakes.poll"], "w2"); assert_eq!(st.settings["wake.w1"], ""); assert_eq!(st.settings["wakes.on.pr:5"], "");
        assert!(st.settings["wake.w2"].contains("\"once\":true"));
    }
    #[test] fn lock_record_is_reprinted_in_shape() {
        // rust lock_record_is_reprinted_in_shape
        let st = fold_all(&[ev(json!({"$":"LockChanged","name":"merge","lock":{"holder":{"id":"a"},"waiters":[],"ready":true},"at":1}))]);
        assert_eq!(st.settings["lock.merge"], r#"{"holder":{"id":"a","kind":"thread","thread":"","note":"","since":0,"lease":0},"waiters":[],"ready":true}"#);
        assert_eq!(st.settings["locks.names"], "merge");
    }
    #[test] fn old_deploy_events_count_and_set_nothing() {
        let st = fold_all(&[ev(json!({"$":"DeployAsked","by":"a","note":"","commit":"","cover":"","at":1})), ev(json!({"$":"DeployBuilt","commit":"c1","state":"staged","version":"","detail":"","at":2}))]);
        assert_eq!(st.seq, 2); assert!(!st.settings.contains_key("deploy.ship"), "the updater and the guard move builds now");
    }
    #[test] fn reminded_files_an_act_under_its_thread() {
        // rust reminded_files_an_act_under_its_thread
        let st = fold_all(&[ev(json!({"$":"Reminded","id":"r","bot":"b","thread":"t1","text":"x","at":7}))]);
        assert_eq!(st.entries["t1"], vec!["remind:r:7".to_string()]); assert_eq!(st.seq, 1);
    }
    #[test] fn whole_bot_rollup_aggregates_chat_mailroom_and_delegated_children() {
        let u = |th: &str, inp: u64, cost: u64, at: u64| ev(json!({"$":"TurnUsage","thread":th,"provider":"opencode","model":"openrouter/deepseek/deepseek-r1","key":"k","input":inp,"cread":0,"cwrite":0,"output":10,"reasoning":0,"cost":cost,"known":"co","basis":"b","at":at}));
        let st = fold_all(&[
            ev(json!({"$":"ThreadCreated","id":"t-chat","project":"","title":"DRC","provider":"opencode","model":"","at":1})),
            ev(json!({"$":"BotSet","id":"b1","name":"DRC","thread":"t-chat","look":1,"persona":"","at":1})),
            ev(json!({"$":"RunSet","thread":"t-run","bot":"b1","conv":"c1","mail":"m1","at":2})),
            ev(json!({"$":"ThreadCreated","id":"t-child","project":"","title":"sub","provider":"opencode","model":"","at":3})),
            ev(json!({"$":"ThreadParentSet","id":"t-child","parent":"t-chat","at":3})),
            u("t-chat", 100, 500, 1_793_900_000),
            u("t-run", 200, 700, 1_793_900_060),
            u("t-child", 300, 800, 1_793_900_120),
        ]);
        assert_eq!(st.settings["tok.bot.b1"], "3/600/0/0/30/0/2000/3/3", "all three lanes roll up to tok.bot.b1");
        assert_eq!(st.settings["tok.bd.b1"], "2026-11-05|3/600/0/0/30/0/2000/3/3|");
        let (turns_10m, toks_10m) = crate::agents::budget::turns_in_window(&st.settings["tok.bh.b1"], 1_793_900_200, 600);
        assert_eq!((turns_10m, toks_10m), (3, 630));
    }
}
