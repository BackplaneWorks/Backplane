//! Claude's stream-json lines -> the events the JS hub writes (src/core/hub: Claude.line.k,
//! Claude.assistant, Claude.result, Usage.*, Turn.claude, Speed.*, Mu.*, Lim.claude). Pure: a `Cx` (the
//! thread's slice of the read model these rules look at) and a line in, events and live text out.
use super::bg;
use serde_json::{json, Value};

pub fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
pub fn n(v: &Value, k: &str) -> u64 { v.get(k).and_then(Value::as_u64).unwrap_or(0) }
/// J.Json.as_raw: the text of a JSON number ("" when absent), as hub reads it.
pub fn raw(v: &Value, k: &str) -> String { match v.get(k) { Some(Value::Number(x)) => x.to_string(), Some(Value::String(x)) => x.clone(), _ => String::new() } }

/// Digits only, as M.Switch.num reads a setting (anything else ends the number).
pub fn num(s: &str) -> u64 { let mut a = 0u64; for c in s.chars() { match c.to_digit(10) { Some(d) => a = a.saturating_mul(10).saturating_add(d as u64), None => break } } a }
/// M.Tok.part: the i-th "/"-separated number of a setting.
pub fn part(v: &str, i: usize) -> u64 { v.split('/').nth(i).map(num).unwrap_or(0) }

/// Turn.nusd: dollars as written ("0.00070325", "7.5e-7") in nano-dollars.
pub fn nusd(rawv: &str) -> u64 {
    let mut it = rawv.splitn(2, 'e'); let m = it.next().unwrap_or(""); let e = it.next().unwrap_or("");
    let mant = |m: &str| { let mut p = m.splitn(2, '.'); let a = num(p.next().unwrap_or("")); let f = format!("{}000000000", p.next().unwrap_or("")); a.saturating_mul(1_000_000_000).saturating_add(num(&f[..9])) };
    if let Some(neg) = e.strip_prefix('-') { let mut v = mant(m); for _ in 0..num(neg) { v /= 10 } v } else { mant(m) }
}

/// Tracks in-process Claude Code scheduled jobs (`CronCreate`/`CronDelete`) and one-shot wakeups (`ScheduleWakeup`)
/// so the hub's idle reaper never kills a parked `claude` process that owns an active timer (#2258).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sched {
    pending: std::collections::HashMap<String, SchedKind>,
    cron_jobs: u32,
    wake_at: Option<std::time::Instant>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SchedKind {
    CronCreate,
    CronDelete,
    Wake(u64),
    WakeStop,
}
const WAKE_GRACE: std::time::Duration = std::time::Duration::from_secs(60);
impl Sched {
    pub fn active(&self) -> bool { self.active_at(std::time::Instant::now()) }
    pub fn active_at(&self, now: std::time::Instant) -> bool {
        self.cron_jobs > 0 || self.wake_at.is_some_and(|t| now < t + WAKE_GRACE)
    }
    /// When a one-shot `ScheduleWakeup` guard expires (so `Actor::run` wakes up to arm idle reaping if no other event arrives).
    pub fn next_expiry(&self) -> Option<std::time::Instant> {
        if self.cron_jobs > 0 { return None }
        self.wake_at.map(|t| t + WAKE_GRACE)
    }
    pub fn clear(&mut self) { self.pending.clear(); self.cron_jobs = 0; self.wake_at = None; }
    /// Observes a main-agent stream-json line (`parent_tool_use_id` empty) to track scheduled tools and their results.
    pub fn see(&mut self, o: &Value) { self.see_at(o, std::time::Instant::now()) }
    pub fn see_at(&mut self, o: &Value, now: std::time::Instant) {
        if !s(o, "parent_tool_use_id").is_empty() { return }
        match s(o, "type") {
            "assistant" => {
                let Some(bs) = o.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) else { return };
                for b in bs {
                    if s(b, "type") != "tool_use" { continue }
                    let id = s(b, "id"); if id.is_empty() { continue }
                    let kind = match s(b, "name") {
                        "CronCreate" => SchedKind::CronCreate,
                        "CronDelete" => SchedKind::CronDelete,
                        "ScheduleWakeup" => {
                            let inp = b.get("input").unwrap_or(&Value::Null);
                            if inp.get("stop").and_then(Value::as_bool).unwrap_or(false) {
                                SchedKind::WakeStop
                            } else {
                                let delay = inp.get("delaySeconds").and_then(Value::as_u64).unwrap_or(60).clamp(60, 3600);
                                SchedKind::Wake(delay)
                            }
                        }
                        _ => continue,
                    };
                    if self.pending.len() >= 128 { self.pending.clear(); }
                    self.pending.insert(id.to_string(), kind);
                }
            }
            "user" => {
                if self.pending.is_empty() { return }
                let Some(bs) = o.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) else { return };
                for b in bs {
                    if s(b, "type") != "tool_result" { continue }
                    let Some(kind) = self.pending.remove(s(b, "tool_use_id")) else { continue };
                    if b.get("is_error").and_then(Value::as_bool).unwrap_or(false) { continue }
                    match kind {
                        SchedKind::CronCreate => self.cron_jobs = self.cron_jobs.saturating_add(1),
                        SchedKind::CronDelete => self.cron_jobs = self.cron_jobs.saturating_sub(1),
                        SchedKind::Wake(delay) => self.wake_at = Some(now + std::time::Duration::from_secs(delay)),
                        SchedKind::WakeStop => self.wake_at = None,
                    }
                }
            }
            _ => {}
        }
    }
}

/// The thread's state these rules read and write. `tok_*`, `speed`, `models` are the settings of the same names.
#[derive(Clone, Debug, Default)]
pub struct Cx {
    pub thread: String, pub running: bool, pub session: String, pub model: String, pub think: bool,
    pub used: u64, pub window: u64,
    pub tok_basis: String, pub tok_key: String, pub speed: String, pub models: String,
    pub tok_epoch_set: bool, pub tok_recount_set: bool,
    pub limits: std::collections::HashMap<String, String>,
    pub seq: u64,
    /// the thread's background work rows (a WorkSet "bg"), as text and parsed
    pub bg: Vec<String>, pub bg_text: String,
    /// work.deadline.<thread>.<task> keys already set, and the work.timeout.seconds setting
    pub deadlines: std::collections::HashSet<String>, pub timeout_setting: String,
    /// the allowance.claude setting, and whether the thread uses the default account (named accounts keep their own collector)
    pub allowance: String, pub default_account: bool,
    /// Sub.fg: the Agent/Task calls of this process that run in the foreground; their tool result is what the subagent answered
    pub fg_subs: std::collections::HashSet<String>,
    /// Codex: the commands of this process that run, by their item id, and the row each has
    pub commands: std::collections::HashMap<String, String>,
    /// Turn.live: this turn's model calls so far (message id, [input, cache read, cache write, output], model) and the `turn.live.<thread>` value last written
    pub live: Vec<(String, [u64; 4], String)>, pub live_v: String,
    /// the speed dial (agents/speed.rs): the mode this process was started at, what its last result said it ran at (`turn.tier.<thread>`), and the last
    /// reason given for not running fast (told once)
    pub tier_want: String, pub tier: String, pub tier_why: String,
}

/// How a line is judged by the command ledger (cmds.rs): the legacy rule (the result ends the turn), or the ledger's:
/// quiet (a stopped or foreign turn's line) and stream (current work) change no turn from a result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flow { Legacy, Quiet, Stream }

#[derive(Debug, Default, PartialEq)]
pub struct Fx { pub events: Vec<Value>, pub deltas: Vec<String>, pub delta_end: bool,
    /// The program is done with the message it was streaming: text that no finished block has taken by now was thrown away (the connection dropped, the API was
    /// busy). It asks again and the reply comes anew, streamed or whole.
    pub cut: bool,
    /// Codex: the row of a command that has ended now (its row came as it started)
    pub ended: Option<String>,
    /// Claude: whether it is compacting the conversation now, when the line says
    pub compacting: Option<bool> }

fn setting(k: String, v: String, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
pub fn hub_id(prefix: &str, now: u64, seq: u64) -> String { format!("{prefix}{now}-{seq}") }

/// Claude.tool_summary.any / TodoWrite is not ported (its summary reads the list).
pub fn tool_summary(name: &str, input: &Value) -> String {
    let pick = |k: &str| input.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string);
    // s02: a row says what the call did; a task's update says which and what became of it ("#3 completed")
    if name == "TaskUpdate" { let id = input.get("taskId").map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).unwrap_or_default(); let st = pick("status").unwrap_or_default();
        let t = format!("{}{}", if id.is_empty() || id == "null" { String::new() } else { format!("#{id} ") }, st); if !t.trim().is_empty() { return t.trim().to_string() } }
    if let Some(c) = super::providers::acp::extract_command(input, super::providers::acp::is_shell_name(name)) { return c }
    pick("file_path").or_else(|| pick("filePath")).or_else(|| pick("path")).or_else(|| pick("pattern")).or_else(|| pick("description")).or_else(|| pick("question"))
        .or_else(|| pick("query")).or_else(|| pick("url")).or_else(|| pick("subject")).or_else(|| pick("keyword")).or_else(|| pick("q")).unwrap_or_else(|| name.to_string())
}

/// Claude's prices keep one ratio between token kinds (input 1, cache read 0.1, cache write 1.25, output 5): [in, cread, cwrite, out] in input tokens' worth.
fn weigh(q: &[u64; 4]) -> f64 { q[0] as f64 + q[1] as f64 * 0.1 + q[2] as f64 * 1.25 + q[3] as f64 * 5.0 }
/// A model's cost per input token's worth in this session (`turn.models`: "name|in|out|cacheRead|cacheWrite|cost|..." lines), once a result priced it.
fn rate(models: &str, model: &str) -> Option<f64> {
    if model.is_empty() { return None }
    models.split('\n').find_map(|l| { let p: Vec<&str> = l.split('|').collect(); let g = |i: usize| p.get(i).map_or(0, |x| num(x));
        let w = weigh(&[g(1), g(3), g(4), g(2)]);
        (p.first().map_or(false, |name| *name == model || name.starts_with(&format!("{model}["))) && w > 0. && g(5) > 0).then(|| g(5) as f64 / w) })
}

/// Claude.uid: a line's uuid adds its first 8 characters to a block's id.
fn uid(uuid: &str) -> String { if uuid.is_empty() { String::new() } else { format!(":{}", uuid.chars().take(8).collect::<String>()) } }

impl Cx {
    pub fn new(thread: &str) -> Cx { Cx { thread: thread.into(), default_account: true, ..Default::default() } }

    pub(super) fn used_event(&mut self, used: u64, at: u64, out: &mut Vec<Value>) {
        if used > 0 && used != self.used { self.used = used; out.push(json!({"$":"UsageSet","thread":self.thread,"used":used,"window":0,"at":at})) }
    }

    /// Claude.init: the session id, recorded once; a new session's cost and speed start at 0.
    pub(super) fn init(&mut self, o: &Value, at: u64, out: &mut Vec<Value>) {
        let sid = s(o, "session_id"); let same = self.session == sid;
        if !same { out.push(json!({"$":"SessionSet","id":self.thread,"session":sid,"at":at})); }
        if !same && !sid.is_empty() {
            self.tok_basis = "c:0".into(); out.push(setting(format!("tok.basis.{}", self.thread), "c:0".into(), at));
            let o = &self.speed; let v = ["0".to_string(), "0".into(), part(o, 2).to_string(), part(o, 3).to_string(), part(o, 4).to_string(), part(o, 5).to_string(), part(o, 6).to_string(), part(o, 7).to_string()].join("/");
            self.speed = v.clone(); out.push(setting(format!("turn.speed.{}", self.thread), v, at));
        }
        if !same { self.session = sid.to_string() }
    }

    fn blocks(&mut self, m: &Value, uuid: &str, at: u64, out: &mut Vec<Value>) {
        let msg = { let i = s(m, "id"); if i.is_empty() { "msg" } else { i } };
        let Some(bs) = m.get("content").and_then(Value::as_array) else { return };
        for (i, b) in bs.iter().enumerate() {
            match s(b, "type") {
                "text" => out.push(json!({"$":"MessagePosted","thread":self.thread,"msg":format!("{msg}:{i}{}", uid(uuid)),"role":"assistant","text":s(b, "text"),"at":at})),
                "tool_use" => {
                    let id = { let x = s(b, "id"); if x.is_empty() { hub_id("a", at, self.seq) } else { x.to_string() } };
                    let name = { let x = s(b, "name"); if x.is_empty() { "tool" } else { x } };
                    let input = b.get("input").unwrap_or(&Value::Null); let summary = if name == "TodoWrite" { todo_summary(input) } else { tool_summary(name, input) };
                    out.push(json!({"$":"ActivityLogged","thread":self.thread,"act":id,"tone":"tool","kind":name,"summary":summary,"at":at}));
                    self.sub_about(b, at, out);
                }
                // a thinking row whenever the CLI said what the model thought (always, with --thinking-display summarized): a
                // turn that thinks for minutes before its first tool is not silence in the thread. Empty blocks (a CLI without
                // the flag, an off dial's old process) stay unshown.
                "thinking" if !s(b, "thinking").trim().is_empty() =>
                    out.push(json!({"$":"ActivityLogged","thread":self.thread,"act":format!("think:{msg}:{i}{}", uid(uuid)),"tone":"thinking","kind":"thinking","summary":s(b, "thinking"),"at":at})),
                _ => {}
            }
        }
    }

    /// Turn.live: the running turn's tokens after each model call (each call once, by its message id), so the thread's numbers move before the
    /// result; "in/cread/cwrite/out/cost", the cost (nano-dollars) by this session's own rate for each call's model, "" when no result priced it yet.
    /// The result's TurnUsage then counts the turn and this goes back to "".
    fn live_usage(&mut self, m: &Value, at: u64, out: &mut Vec<Value>) {
        let (id, u) = (s(m, "id"), m.get("usage").unwrap_or(&Value::Null));
        if !self.running || id.is_empty() || u.get("output_tokens").is_none() { return }
        let p = [n(u, "input_tokens"), n(u, "cache_read_input_tokens"), n(u, "cache_creation_input_tokens"), n(u, "output_tokens")];
        match self.live.iter_mut().find(|x| x.0 == id) { Some(x) => { x.1 = p; x.2 = s(m, "model").to_string() } None => self.live.push((id.to_string(), p, s(m, "model").to_string())) }
        let (mut t, mut cost, mut priced) = ([0u64; 4], 0f64, true);
        for (_, q, mo) in &self.live { for i in 0..4 { t[i] += q[i] } match rate(&self.models, mo) { Some(r) => cost += weigh(q) * r, None => priced = false } }
        let v = format!("{}/{}/{}/{}/{}", t[0], t[1], t[2], t[3], if priced { (cost as u64).to_string() } else { String::new() });
        if v != self.live_v { self.live_v = v.clone(); out.push(setting(format!("turn.live.{}", self.thread), v, at)) }
    }

    /// Usage.window / Usage.widest: the result's widest context window.
    fn window(&mut self, o: &Value, at: u64, out: &mut Vec<Value>) {
        let w = o.get("modelUsage").and_then(Value::as_object).map(|m| m.values().map(|v| n(v, "contextWindow")).max().unwrap_or(0)).unwrap_or(0);
        if w > 0 && w != self.window { self.window = w; out.push(json!({"$":"UsageSet","thread":self.thread,"used":0,"window":w,"at":at})) }
    }

    /// Turn.claude: a result's turn usage once (by the result's uuid), with the speed and per-model settings.
    fn turn_usage(&mut self, o: &Value, at: u64, out: &mut Vec<Value>) {
        let u = o.get("usage").unwrap_or(&Value::Null);
        if u.get("output_tokens").is_none() || s(o, "uuid").is_empty() || s(o, "uuid") == self.tok_key { return }
        let has_cost = o.get("total_cost_usd").is_some();
        let total = nusd(&raw(o, "total_cost_usd"));
        let base = if self.tok_basis.starts_with("c:") { num(&self.tok_basis[2..]) } else { 0 };
        let basis_known = self.tok_basis.starts_with("c:");
        let hasc = has_cost && basis_known && total >= base;
        let think = u.get("output_tokens_details").map_or(false, |d| d.get("thinking_tokens").is_some());
        if !self.tok_epoch_set { self.tok_epoch_set = true; out.push(setting("tok.epoch".into(), "1".into(), at)) }
        if !self.tok_recount_set { self.tok_recount_set = true; out.push(setting("tok.recount".into(), "b".into(), at)) }
        let model = if !self.model.is_empty() { self.model.clone() } else { // Turn.main: the widest window
            let mut best = (String::new(), 0u64);
            if let Some(m) = o.get("modelUsage").and_then(Value::as_object) { for (k, v) in m { if best.0.is_empty() || n(v, "contextWindow") > best.1 { best = (k.clone(), n(v, "contextWindow")) } } }
            best.0 };
        let new_basis = if has_cost { format!("c:{total}") } else { self.tok_basis.clone() };
        out.push(json!({"$":"TurnUsage","thread":self.thread,"provider":"claude","model":model,"key":s(o, "uuid"),
            "input":n(u, "input_tokens"),"cread":n(u, "cache_read_input_tokens"),"cwrite":n(u, "cache_creation_input_tokens"),
            "output":n(u, "output_tokens"),"reasoning":u.get("output_tokens_details").map_or(0, |d| n(d, "thinking_tokens")),
            "cost":if hasc { total - base } else { 0 },"known":format!("irwo{}{}", if think { "t" } else { "" }, if hasc { "c" } else { "" }),"basis":new_basis,"at":at}));
        self.tok_key = s(o, "uuid").to_string(); self.tok_basis = new_basis;
        // Speed.claude
        if o.get("duration_api_ms").is_some() {
            let outt: u64 = o.get("modelUsage").and_then(Value::as_object).map_or(0, |m| m.values().map(|v| n(v, "outputTokens")).sum());
            let v = speed_value(&self.speed, n(o, "duration_api_ms"), outt, n(o, "duration_ms"), n(o, "num_turns"));
            self.speed = v.clone(); out.push(setting(format!("turn.speed.{}", self.thread), v, at));
        }
        // Mu.claude: the session's totals per model, logged when they change
        if let Some(m) = o.get("modelUsage").and_then(Value::as_object) {
            let lines: Vec<String> = m.iter().map(|(k, v)| format!("{k}|{}", [n(v, "inputTokens"), n(v, "outputTokens"), n(v, "cacheReadInputTokens"), n(v, "cacheCreationInputTokens"), nusd(&raw(v, "costUSD")), n(v, "webSearchRequests"), n(v, "contextWindow")].iter().map(u64::to_string).collect::<Vec<_>>().join("|"))).collect();
            let v = lines.join("\n");
            if !v.is_empty() && v != self.models { self.models = v.clone(); out.push(setting(format!("turn.models.{}", self.thread), v, at)) }
        }
    }

    /// Claude Code's result says what speed it served (`fast_mode_state` on | cooldown | off, `fast_mode_disabled_reason`): the thread's usage shows that, and
    /// a thread turned to Fast that ran at standard speed says why, once a reason.
    fn fast_state(&mut self, o: &Value, at: u64, out: &mut Vec<Value>) {
        let Some(state) = o.get("fast_mode_state").and_then(Value::as_str) else { return };
        let tier = if state == "on" { "fast" } else { "" };
        if tier != self.tier { self.tier = tier.to_string(); out.push(setting(format!("turn.tier.{}", self.thread), tier.to_string(), at)) }
        if self.tier_want != "fast" || state == "on" { return }
        let why = match (state, s(o, "fast_mode_disabled_reason")) { ("cooldown", _) => "fast mode is cooling down after its rate limit".to_string(), (_, "") => "Claude Code did not turn it on".to_string(), (_, r) => r.replace('_', " ") };
        if why != self.tier_why { self.tier_why = why.clone(); self.seq += 1;
            out.push(json!({"$":"ActivityLogged","thread":self.thread,"act":hub_id("f", at, self.seq),"tone":"info","kind":"speed","summary":format!("This turn ran at standard speed: {why}."),"at":at})) }
    }

    /// Claude.result.why
    pub fn why(o: &Value) -> String {
        let r = s(o, "result").trim().to_string(); if !r.is_empty() { return r }
        let es = o.get("errors").and_then(Value::as_array).map(|a| a.iter().map(|e| e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())).collect::<Vec<_>>().join("; ")).unwrap_or_default();
        let es = es.trim().to_string(); if es.is_empty() { s(o, "subtype").to_string() } else { es }
    }

    /// Lim.claude: plan windows, logged when they change.
    fn limits(&mut self, o: &Value, at: u64, out: &mut Vec<Value>) {
        let info = o.get("rate_limit_info").unwrap_or(&Value::Null); let status = s(info, "status").to_string();
        let wins = info.get("unifiedWindows").unwrap_or(&Value::Null);
        for name in ["five_hour", "seven_day"] {
            let w = wins.get(name).unwrap_or(&Value::Null);
            if w.get("utilization").is_none() { continue }
            let permille = nusd(&raw(w, "utilization")) / 1_000_000 / 10 * 10;
            let v = format!("{permille}/{}/{status}", raw(w, "resetsAt")); let k = format!("limit.claude.{name}");
            if self.limits.get(&k) != Some(&v) { self.limits.insert(k.clone(), v.clone()); out.push(setting(k, v, at)) }
        }
    }

    // ---- background work, subagents, todos, allowance ----
    fn bg_put(&mut self, rows: Vec<String>, at: u64, out: &mut Vec<Value>) {
        let after = bg::show(&rows);
        if after != self.bg_text { out.push(json!({"$":"WorkSet","thread":self.thread,"kind":"bg","rows":after,"at":at})); self.bg_text = after }
        self.bg = rows;
    }
    /// Bg.mark: a mark in a task's log (it started, or ended with a status); none for one no tool call started
    fn bg_mark(&self, call: &str, kind: &str, text: &str, at: u64, out: &mut Vec<Value>) {
        if !call.is_empty() { out.push(json!({"$":"ActivityLogged","thread":bg::log(&self.thread),"act":format!("{call}/{kind}"),"tone":call,"kind":kind,"summary":text,"at":at})) }
    }
    /// WorkTimeout.start: a deadline for the task, reported only (never signalled): "work.deadline.<thread>.<id>" once.
    fn bg_deadline(&mut self, id: &str, o: &Value, at: u64, out: &mut Vec<Value>) {
        let key = format!("work.deadline.{}.{id}", self.thread); if self.deadlines.contains(&key) { return }
        let parse = |raw: &str, fb: u64| if !raw.is_empty() && raw.len() <= 10 && raw.chars().all(|c| c.is_ascii_digit()) { num(raw) } else { fb };
        let secs = parse(&raw(o, "timeoutSec"), parse(&self.timeout_setting, 1200));
        out.push(setting(key.clone(), if secs == 0 { "0".into() } else { (at + secs).to_string() }, at)); out.push(setting(format!("{key}.noted"), String::new(), at)); self.deadlines.insert(key);
    }
    /// Bg.outcome: what a task reported as it ended, noted in its log beside its end
    fn bg_outcome(&self, o: &Value, at: u64, out: &mut Vec<Value>) {
        let call = s(o, "tool_use_id"); let sum = s(o, "summary"); let usage = o.get("usage").cloned().unwrap_or(Value::Null);
        if call.is_empty() || (sum.is_empty() && usage.is_null()) { return }
        let summary = if sum.chars().count() > 600 { format!("{}…", sum.chars().take(600).collect::<String>()) } else { sum.to_string() };
        out.push(json!({"$":"ActivityLogged","thread":bg::log(&self.thread),"act":format!("{call}/outcome"),"tone":call,"kind":"outcome","summary":json!({"summary":summary,"usage":usage}).to_string(),"at":at}));
    }
    /// Bg.system
    fn bg_system(&mut self, o: &Value, at: u64, out: &mut Vec<Value>) {
        match s(o, "subtype") {
            "task_started" if bg::listed(o) => {
                let call = s(o, "tool_use_id"); let what = o.get("description").and_then(Value::as_str).unwrap_or("Subagent"); let kind = bg::kind(s(o, "task_type")); let id = s(o, "task_id");
                let rows = bg::start(&self.bg, id, what, call, what, kind); self.bg_put(rows, at, out);
                self.bg_mark(call, &format!("start:{kind}"), what, at, out); self.bg_deadline(id, o, at, out);
            }
            "task_progress" => { let rows = bg::progress_line(&self.bg, o); self.bg_put(rows, at, out) }
            "task_notification" => {
                let rows = bg::drop(&self.bg, s(o, "task_id")); self.bg_put(rows, at, out);
                let status = o.get("status").and_then(Value::as_str).unwrap_or("completed"); self.bg_mark(s(o, "tool_use_id"), "end", status, at, out); self.bg_outcome(o, at, out);
            }
            "task_updated" => {
                let patch = o.get("patch").unwrap_or(&Value::Null); let status = s(patch, "status"); let id = s(o, "task_id");
                if ["completed", "failed", "killed", "stopped", "cancelled"].contains(&status) { let rows = bg::end(&self.bg, id, status); self.bg_put(rows, at, out) }
                else if patch.get("is_backgrounded").and_then(Value::as_bool).unwrap_or(false) { let rows = bg::start(&self.bg, id, "Background shell", "", "Background shell", "shell"); self.bg_put(rows, at, out); self.bg_deadline(id, &Value::Null, at, out) }
            }
            "background_tasks_changed" => { let ids: Vec<String> = o.get("tasks").and_then(Value::as_array).map(|a| a.iter().map(|t| s(t, "task_id").to_string()).collect()).unwrap_or_default(); let rows = bg::sync(&self.bg, &ids); self.bg_put(rows, at, out) }
            _ => {}
        }
    }
    /// A burst of held progress lines, written once (Prog.flush).
    pub fn progress(&mut self, lines: &[Value], at: u64) -> Vec<Value> { let mut rows = self.bg.clone(); for l in lines { rows = bg::progress_line(&rows, l) } let mut out = vec![]; self.bg_put(rows, at, &mut out); out }
    /// What a task at work is said to do, set by the hub itself (a stop it did not take: bg::STOP_IGNORED).
    pub fn bg_doing(&mut self, id: &str, doing: &str, at: u64) -> Vec<Value> { let rows = bg::progress(&self.bg, id, doing); let mut out = vec![]; self.bg_put(rows, at, &mut out); out }
    pub fn bg_clear(&mut self, at: u64) -> Vec<Value> { let mut out = vec![]; self.bg_put(vec![], at, &mut out); out }
    pub fn bg_replace(&mut self, rows: Vec<String>, at: u64) -> Vec<Value> { let mut out = vec![]; self.bg_put(rows, at, &mut out); out }
    /// Bg.settle: a turn ended: the outcomes of the rows that ended are the agent's now
    pub fn bg_settle(&mut self, at: u64) -> Vec<Value> { let rows = bg::unended(&self.bg); let mut out = vec![]; self.bg_put(rows, at, &mut out); out }
    /// Bg.stop.outs: the control requests that stop each task still at work
    pub fn bg_stop_lines(&self, rid: &str) -> Vec<String> {
        self.bg.iter().filter(|l| !bg::ended(l)).map(|l| { let id = bg::field(l, 0); json!({"type":"control_request","request_id":format!("{rid}-{id}"),"request":{"subtype":"stop_task","task_id":id}}).to_string() }).collect()
    }
    /// Sub.blocks: a subagent's own text and tool calls go to its task's log, not the thread's timeline
    fn sub_blocks(&self, o: &Value, call: &str, at: u64) -> Vec<Value> {
        let m = o.get("message").unwrap_or(&Value::Null); let msg = { let i = s(m, "id"); if i.is_empty() { "msg" } else { i } }; let log = bg::log(&self.thread); let mut out = vec![];
        for (n, b) in m.get("content").and_then(Value::as_array).into_iter().flatten().enumerate() {
            match s(b, "type") {
                "text" => out.push(json!({"$":"ActivityLogged","thread":log,"act":format!("{call}/{msg}:{n}"),"tone":call,"kind":"say","summary":s(b, "text"),"at":at})),
                "tool_use" => { let name = { let x = s(b, "name"); if x.is_empty() { "tool" } else { x } }; let id = { let x = s(b, "id"); if x.is_empty() { format!("{msg}:{n}") } else { x.to_string() } };
                    out.push(json!({"$":"ActivityLogged","thread":log,"act":format!("{call}/{id}"),"tone":call,"kind":name,"summary":tool_summary(name, b.get("input").unwrap_or(&Value::Null)),"at":at})) }
                _ => {}
            }
        }
        out
    }
    /// Sub.results: a subagent's tool results, each in its log beside its call (`{use, text, error}`; the text cut at RESULT_MAX characters)
    fn sub_results(&self, o: &Value, call: &str, at: u64) -> Vec<Value> {
        let log = bg::log(&self.thread);
        o.get("message").and_then(|m| m.get("content")).and_then(Value::as_array).into_iter().flatten().filter(|b| s(b, "type") == "tool_result" && !s(b, "tool_use_id").is_empty()).map(|b| {
            let id = s(b, "tool_use_id"); let err = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            json!({"$":"ActivityLogged","thread":log,"act":format!("{call}/{id}/result"),"tone":call,"kind":"result","summary":json!({"use":id,"text":cut(&all_text(b.get("content").unwrap_or(&Value::Null)), RESULT_MAX),"error":err}).to_string(),"at":at})
        }).collect()
    }
    /// Sub.reply: a foreground subagent's answer is its Agent call's result in the agent's own line; noted in its log (`{text, error}`) as it ends
    fn sub_replies(&mut self, o: &Value, at: u64, out: &mut Vec<Value>) {
        if self.fg_subs.is_empty() { return }
        for b in o.get("message").and_then(|m| m.get("content")).and_then(Value::as_array).into_iter().flatten() {
            let id = s(b, "tool_use_id"); if s(b, "type") != "tool_result" || !self.fg_subs.remove(id) { continue }
            let err = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            out.push(json!({"$":"ActivityLogged","thread":bg::log(&self.thread),"act":format!("{id}/reply"),"tone":id,"kind":"reply","summary":json!({"text":cut(&all_text(b.get("content").unwrap_or(&Value::Null)), RESULT_MAX),"error":err}).to_string(),"at":at}));
        }
    }
    /// Sub.about: what an Agent call's subagent was asked, its type and model, noted in its log
    fn sub_about(&mut self, b: &Value, at: u64, out: &mut Vec<Value>) {
        let name = s(b, "name"); let id = s(b, "id"); if !is_sub_tool(name) || id.is_empty() { return }
        let i = b.get("input").unwrap_or(&Value::Null); let p = s(i, "prompt"); let p = if p.chars().count() > 1500 { format!("{}…", p.chars().take(1500).collect::<String>()) } else { p.to_string() };
        let mut about = json!({"type":s(i, "subagent_type"),"model":s(i, "model"),"prompt":p});
        // a foreground one has no task_started to name it (Bg.mark's start): its description is its title
        if !i.get("run_in_background").and_then(Value::as_bool).unwrap_or(false) { if self.fg_subs.len() > 256 { self.fg_subs.clear() } self.fg_subs.insert(id.to_string()); about["description"] = json!(s(i, "description")); }
        out.push(json!({"$":"ActivityLogged","thread":bg::log(&self.thread),"act":format!("{id}/about"),"tone":id,"kind":"about","summary":about.to_string(),"at":at}));
    }
    /// Claude.todos: an assistant message's todo tools, for the model to fold into the thread's list
    fn todos_of(&self, m: &Value, at: u64, out: &mut Vec<Value>) {
        let bs: Vec<&Value> = m.get("content").and_then(Value::as_array).into_iter().flatten().filter(|b| s(b, "type") == "tool_use" && ["TodoWrite", "TaskCreate", "TaskUpdate"].contains(&s(b, "name"))).collect();
        if !bs.is_empty() { out.push(json!({"$":"TodosChanged","thread":self.thread,"who":"tools","data":Value::Array(bs.into_iter().cloned().collect()).to_string(),"at":at})) }
    }
    /// Claude.named: a "user" line carries tool results; a TaskCreate's names its step
    fn named(&self, o: &Value, at: u64, out: &mut Vec<Value>) {
        let mut v: Vec<Value> = vec![];
        for b in o.get("message").and_then(|m| m.get("content")).and_then(Value::as_array).into_iter().flatten() {
            let n = todo_result(&result_text(b.get("content").unwrap_or(&Value::Null)));
            if !n.is_empty() { v.push(json!({"name":"TaskNamed","use":s(b, "tool_use_id"),"number":n})) }
        }
        if !v.is_empty() { out.push(json!({"$":"TodosChanged","thread":self.thread,"who":"tools","data":Value::Array(v).to_string(),"at":at})) }
    }
    /// AllowanceStream.changes: passive readings of the plan windows, never zero when missing
    fn allowance(&mut self, o: &Value, at: u64, out: &mut Vec<Value>) {
        if !self.default_account { return }
        let w = o.get("rate_limit_info").and_then(|r| r.get("unifiedWindows")).cloned().unwrap_or(Value::Null); let mut ws: Vec<Value> = vec![];
        for (key, name, scope, minutes) in [("five_hour", "5 h", "shared", 300u64), ("seven_day", "7 d", "shared", 10080), ("seven_day_opus", "7 d · Opus", "opus", 10080), ("seven_day_sonnet", "7 d · Sonnet", "sonnet", 10080)] {
            let Some(win) = w.get(key) else { continue };
            let used: f32 = match win.get("utilization") { Some(Value::Number(x)) => x.to_string().parse().unwrap_or(-1.0), _ => -1.0 };
            let resets = win.get("resetsAt").cloned().unwrap_or(Value::Null);
            ws.push(if (0.0..=1.0).contains(&used) { json!({"name":name,"scope":scope,"shared":true,"duration_minutes":minutes,"used_permille":(used * 1000.0).ceil() as u64,"reported_utilization":win["utilization"],"resets_at":resets}) }
                    else { json!({"name":name,"scope":scope,"shared":true,"duration_minutes":minutes,"used_permille":Value::Null,"resets_at":resets}) });
        }
        let old: Value = serde_json::from_str(&self.allowance).unwrap_or(Value::Null);
        let old_at = n(&old, "at").max(n(&old, "attempted_at"));
        if !ws.is_empty() {
            let candidate = json!({"provider":"claude","source":"Claude stream","auth":"unknown","state":"ok","at":at,"windows":ws});
            let same_windows = old.get("windows").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
                && allowance_windows_fp(&old) == allowance_windows_fp(&candidate);
            let should_write = if old_at > 0 && at < old_at && same_windows {
                false
            } else if same_windows {
                at.saturating_sub(old_at) >= ALLOWANCE_KEEP_S
            } else {
                true
            };
            if should_write {
                let snap = candidate.to_string();
                self.allowance = snap.clone();
                out.push(setting("allowance.claude".into(), snap, at));
            }
        }
    }

    /// One main-agent line judged by the legacy rule. `at` is the clock in seconds.
    pub fn line(&mut self, o: &Value, at: u64) -> Fx { self.line_flow(o, at, Flow::Legacy) }

    /// Claude.line.k / Claude.line.r: one line; `flow` says whether the command ledger lets its text stream and whether a result may end the turn.
    pub fn line_flow(&mut self, o: &Value, at: u64, flow: Flow) -> Fx {
        let mut fx = Fx::default();
        let call = s(o, "parent_tool_use_id");
        if !call.is_empty() { match s(o, "type") { "assistant" => fx.events = self.sub_blocks(o, call, at), "user" => fx.events = self.sub_results(o, call, at), _ => {} } return fx } // Sub.line
        self.seq += 1;
        match s(o, "type") {
            "system" => {
                let mut ev = vec![];
                match s(o, "subtype") {
                    "init" => self.init(o, at, &mut ev),
                    "api_retry" => fx.cut = true, // a subagent's retry is not told in the agent's own stream (2.1.356)
                    // "compacting" as it begins; null as it ends, however it ended, and "requesting" before each call to the model (2.1.356)
                    "status" => fx.compacting = Some(s(o, "status") == "compacting"),
                    "compact_boundary" => { let post = o.get("compact_metadata").map_or(0, |m| n(m, "post_tokens")); self.used_event(post, at, &mut ev) }
                    _ => {}
                }
                self.bg_system(o, at, &mut ev); fx.events = ev;
            }
            "stream_event" => {
                let run = match flow { Flow::Legacy => self.running, Flow::Quiet => false, Flow::Stream => true };
                if run { let ev = o.get("event").unwrap_or(&Value::Null); let d = ev.get("delta").unwrap_or(&Value::Null);
                    if s(ev, "type") == "content_block_delta" && s(d, "type") == "text_delta" { fx.deltas.push(s(d, "text").to_string()) }
                    // a finished block's line comes before this one, also when the person cuts in or stops; not every lost connection has an api_retry
                    if s(ev, "type") == "message_stop" { fx.cut = true } }
            }
            "assistant" => {
                let m = o.get("message").unwrap_or(&Value::Null); let mut ev = vec![];
                self.blocks(m, s(o, "uuid"), at, &mut ev); self.todos_of(m, at, &mut ev);
                let u = m.get("usage").unwrap_or(&Value::Null);
                let used = n(u, "input_tokens") + n(u, "cache_creation_input_tokens") + n(u, "cache_read_input_tokens") + n(u, "output_tokens");
                self.used_event(used, at, &mut ev); self.live_usage(m, at, &mut ev);
                if self.running && !s(o, "error").is_empty() { // Claude.api.err
                    let text = m.get("content").and_then(Value::as_array).and_then(|a| a.iter().find(|b| s(b, "type") == "text")).map(|b| s(b, "text")).unwrap_or("");
                    let text = if text.trim().is_empty() { s(o, "error") } else { text };
                    ev.push(json!({"$":"ActivityLogged","thread":self.thread,"act":hub_id("api", at, self.seq),"tone":"error","kind":"api","summary":super::rules::sign_in_lock_say(text.to_string()),"at":at}));
                }
                fx.events = ev; fx.delta_end = true;
            }
            "result" => {
                let mut ev = vec![];
                if flow == Flow::Legacy && self.running {
                    if o.get("is_error").and_then(Value::as_bool).unwrap_or(false) {
                        ev.push(json!({"$":"ActivityLogged","thread":self.thread,"act":hub_id("e", at, 0),"tone":"error","kind":"result","summary":super::rules::sign_in_lock_say(Cx::why(o)),"at":at}));
                        ev.push(json!({"$":"TurnChanged","thread":self.thread,"state":"failed","at":at}));
                    } else { ev.push(json!({"$":"TurnChanged","thread":self.thread,"state":"completed","at":at})) }
                    self.running = false;
                }
                self.window(o, at, &mut ev); self.turn_usage(o, at, &mut ev); self.fast_state(o, at, &mut ev);
                self.live.clear(); if !self.live_v.is_empty() { self.live_v.clear(); ev.push(setting(format!("turn.live.{}", self.thread), String::new(), at)) }
                fx.events = ev;
            }
            "user" => { let mut ev = vec![]; self.named(o, at, &mut ev); self.sub_replies(o, at, &mut ev); fx.events = ev }
            "rate_limit_event" => { let mut ev = vec![]; self.limits(o, at, &mut ev); self.allowance(o, at, &mut ev); fx.events = ev }
            _ => {}
        }
        fx
    }

    /// Claude.line.v.k 6: Claude started a turn by itself (a background task ended, a wakeup): the thread runs again, with an Act saying why.
    /// `newest` is the thread's newest entry (the turn's start mark).
    pub fn wake_start(&mut self, why: &str, newest: &str, seq: u64, at: u64) -> Vec<Value> {
        let th = self.thread.clone(); self.running = true;
        vec![json!({"$":"TurnChanged","thread":th,"state":"running","at":at}), setting(format!("turn.from.{th}"), format!("@{newest}"), at), setting(format!("restart.retry.{th}"), String::new(), at), setting(format!("provider.resume.{th}"), String::new(), at),
            json!({"$":"ActivityLogged","thread":th,"act":hub_id("k", at, seq),"tone":"info","kind":"wake","summary":why,"at":at})]
    }
    /// The ledger ended the turn (verdicts 3 ok, 4 failed, 5 stopped): the turn's own events, then the rows settled.
    pub fn end(&mut self, verdict: u8, text: &str, at: u64) -> Vec<Value> {
        let mut ev = vec![];
        match verdict {
            3 => ev.push(json!({"$":"TurnChanged","thread":self.thread,"state":"completed","at":at})),
            4 => { ev.push(json!({"$":"ActivityLogged","thread":self.thread,"act":hub_id("e", at, 0),"tone":"error","kind":"result","summary":super::rules::sign_in_lock_say(text.to_string()),"at":at})); ev.push(json!({"$":"TurnChanged","thread":self.thread,"state":"failed","at":at})) }
            5 => ev.push(json!({"$":"TurnChanged","thread":self.thread,"state":"interrupted","at":at})),
            _ => return ev,
        }
        self.running = false; ev.extend(self.bg_settle(at)); ev
    }
}

/// The tool names that start a subagent (Claude's Task, renamed Agent)
pub fn is_sub_tool(name: &str) -> bool { name == "Agent" || name == "Task" }
/// Sub.result.max: how much of a subagent's tool result its log keeps
pub const RESULT_MAX: usize = 4000;
fn cut(t: &str, n: usize) -> String { if t.chars().count() > n { format!("{}…", t.chars().take(n).collect::<String>()) } else { t.to_string() } }
/// Every text block of a tool result, joined (a string result as it is)
fn all_text(c: &Value) -> String { match c { Value::Array(a) => a.iter().filter(|x| s(x, "type") == "text" || x.get("text").is_some()).map(|x| s(x, "text")).collect::<Vec<_>>().join("\n"), Value::String(x) => x.clone(), _ => String::new() } }
fn result_text(c: &Value) -> String { match c { Value::Array(a) => a.first().map(|x| s(x, "text").to_string()).unwrap_or_default(), Value::String(x) => x.clone(), _ => String::new() } }
/// Todo.result: the number in a TaskCreate result ("Task #3 created successfully: ..."), or "" for anything else
pub fn todo_result(text: &str) -> String { if !text.starts_with("Task #") { return String::new() } text.split('#').nth(1).map(|r| r.chars().take_while(|c| c.is_ascii_digit()).collect()).unwrap_or_default() }
/// Todo.summary of a TodoWrite call: "2 of 6 done · now: <the step in progress>"
pub fn todo_summary(input: &Value) -> String {
    let st = |x: &Value| match s(x, "status") { "completed" => "completed", "in_progress" => "in_progress", _ => "pending" };
    let ts: Vec<&Value> = input.get("todos").and_then(Value::as_array).into_iter().flatten().collect();
    let done = ts.iter().filter(|x| st(x) == "completed").count(); let now = ts.iter().find(|x| st(x) == "in_progress").map(|x| s(x, "content")).unwrap_or("");
    format!("{done} of {} done{}", ts.len(), if now.is_empty() { String::new() } else { format!(" · now: {now}") })
}

/// Speed.value: "<api ms>/<out>/<turn api ms>/<turn out>/<turn wall ms>/<timed api ms>/<timed out>/<steps>": the running totals, the last turn's share and its
/// wall time, the thread's turns whose share was told, and the turn's model calls. A turn's share is the rise since the last result; a session unseen before is not told.
pub fn speed_value(old: &str, api: u64, out: u64, wall: u64, steps: u64) -> String {
    let known = !old.is_empty(); let rise = |nowv: u64, before: u64| if nowv >= before { nowv - before } else { nowv };
    let a = if known { rise(api, part(old, 0)) } else { 0 }; let o = if known { rise(out, part(old, 1)) } else { 0 };
    let told = a > 0 && o > 0; let tt = |x: u64| if told { x } else { 0 };
    [api, out, tt(a), tt(o), wall, part(old, 5) + tt(a), part(old, 6) + tt(o), steps].iter().map(u64::to_string).collect::<Vec<_>>().join("/")
}
/// Wake.text: what the Act of a turn Claude started by itself says. A task killed by a Stop woke the agent too, so the status is named.
pub fn wake_text(lifecycle: bool, rows: &[String], o: &Value) -> String {
    if lifecycle { return "Resumed after Stop".into() }
    let sum = s(o, "summary").to_string();
    let title = if !sum.is_empty() { sum } else { let id = bg::clean(s(o, "task_id")); let r = rows.iter().find(|r| bg::field(r, 0) == id).map(|r| { let t = bg::field(r, 3); if t.is_empty() { bg::doing(r) } else { t } }).unwrap_or_default(); if r.is_empty() { "background work".into() } else { r } };
    let status = s(o, "status"); format!("Woken: {title}{}", if status.is_empty() || status == "completed" { String::new() } else { format!(" ({status})") })
}

/// Delta.merge: within one read's lines a run of the main agent's text deltas to one block becomes one line,
/// every other line stays in its place. Returns the lines out. Text is never lost or reordered.
pub fn merge(lines: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut run: Option<(String, Vec<String>)> = None; // block index, texts
    let flush = |run: &mut Option<(String, Vec<String>)>, out: &mut Vec<String>| {
        if let Some((_, ts)) = run.take() { out.push(json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":ts.concat()}}}).to_string()) }
    };
    for l in lines {
        let delta = if l.starts_with("{\"type\":\"stream_event\"") { serde_json::from_str::<Value>(&l).ok().and_then(|o| {
            let ev = o.get("event")?; let d = ev.get("delta")?;
            (s(&o, "parent_tool_use_id").is_empty() && s(ev, "type") == "content_block_delta" && s(d, "type") == "text_delta").then(|| (ev.get("index").map(|i| i.to_string()).unwrap_or_default(), s(d, "text").to_string()))
        }) } else { None };
        match delta {
            Some((k, t)) => {
                let same = matches!(&run, Some((rk, _)) if *rk == k);
                if same { if let Some((_, ts)) = run.as_mut() { ts.push(t) } } else { flush(&mut run, &mut out); run = Some((k, vec![t])) }
            }
            None => { flush(&mut run, &mut out); out.push(l) }
        }
    }
    flush(&mut run, &mut out);
    out
}

/// Whether a line may wait for the end of a pause between reads: partial text, and the CLI's progress ticks (no row of theirs is ever due at once:
/// bg::Prog holds task progress for seconds). Every other line (a reply, a tool call or result, a question, a turn's end) ends the pause as it comes.
pub fn can_wait(l: &str) -> bool { l.starts_with("{\"type\":\"stream_event\"") || l.starts_with("{\"type\":\"system\",\"subtype\":\"task_progress\"") }

/// Whether a line that cannot wait ends the pause on any disk: a question (the agent does nothing until it is answered) and a turn's end. Nothing follows either
/// that could have shared its write, so reading at once costs no write more.
pub fn cannot_wait(l: &str) -> bool { ["{\"type\":\"control_", "{\"type\":\"result\""].iter().any(|p| l.starts_with(p)) }
/// A log write slower than this (µs, the hub's lately: `Hub::write_us`) lets finished rows wait out the pause after all: they then share one write, where each
/// on its own would queue for the disk.
pub const SLOW_WRITE_US: u64 = 15_000;

/// Delta.streaming: a read that ended in a stream event waits Delta.pace() before the next, unless a line that cannot wait comes first.
pub fn streaming(lines: &[String]) -> bool { lines.last().map_or(false, |l| l.starts_with("{\"type\":\"stream_event\"")) }
pub const PACE_MS: u64 = 200;

#[cfg(test)]
mod tests {
    use super::*;
    fn ev(l: &str) -> Value { serde_json::from_str(l).unwrap() }
    fn run(cx: &mut Cx, l: &str) -> Fx { cx.line(&ev(l), 100) }

    #[test] fn assistant_blocks_become_messages_and_tool_rows_with_usage() {
        let mut c = Cx::new("t1");
        let a = run(&mut c, r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"hi"},{"type":"tool_use","id":"tu1","name":"Bash","input":{"command":"ls"}}],"usage":{"input_tokens":10,"cache_read_input_tokens":100,"output_tokens":5}}}"#);
        assert_eq!(a.events[0], json!({"$":"MessagePosted","thread":"t1","msg":"m1:0","role":"assistant","text":"hi","at":100}));
        assert_eq!(a.events[1], json!({"$":"ActivityLogged","thread":"t1","act":"tu1","tone":"tool","kind":"Bash","summary":"ls","at":100}));
        assert_eq!(a.events[2], json!({"$":"UsageSet","thread":"t1","used":115,"window":0,"at":100})); assert!(a.delta_end);
        let again = run(&mut c, r#"{"type":"assistant","message":{"id":"m2","content":[],"usage":{"input_tokens":10,"cache_read_input_tokens":100,"output_tokens":5}}}"#);
        assert!(again.events.is_empty()); // usage_same_nothing
    }
    #[test] fn result_completes_only_a_running_turn_and_failed_results_log_their_error() {
        let mut c = Cx::new("t1");
        assert!(run(&mut c, r#"{"type":"result","subtype":"success","is_error":false}"#).events.is_empty()); // claude_result_after_stop_quiet
        c.running = true;
        assert_eq!(run(&mut c, r#"{"type":"result","subtype":"success","is_error":false}"#).events, [json!({"$":"TurnChanged","thread":"t1","state":"completed","at":100})]);
        c.running = true;
        let f = run(&mut c, r#"{"type":"result","subtype":"error_max_turns","is_error":true,"errors":["a","b"]}"#);
        assert_eq!(f.events[0]["summary"], "a; b"); assert_eq!(f.events[1]["state"], "failed");
    }
    #[test] fn a_subagents_lines_go_to_its_tasks_log_and_not_the_timeline() {
        let mut c = Cx::new("t1"); c.running = true;
        let a = run(&mut c, r#"{"type":"assistant","parent_tool_use_id":"call1","message":{"id":"ms1","content":[{"type":"text","text":"Checked it."},{"type":"tool_use","id":"st1","name":"Read","input":{"file_path":"/tmp/f.kicad_mod"}}],"usage":{"output_tokens":9}}}"#);
        assert_eq!(a.events, vec![json!({"$":"ActivityLogged","thread":"@sub:t1","act":"call1/ms1:0","tone":"call1","kind":"say","summary":"Checked it.","at":100}), json!({"$":"ActivityLogged","thread":"@sub:t1","act":"call1/st1","tone":"call1","kind":"Read","summary":"/tmp/f.kicad_mod","at":100})]);
        assert!(a.deltas.is_empty() && !a.delta_end && c.used == 0, "its text, partial text and usage are not the agent's");
        assert_eq!(run(&mut c, r#"{"type":"stream_event","parent_tool_use_id":"call1","event":{}}"#), Fx::default());
    }
    #[test] fn the_result_records_window_turn_usage_speed_and_models_once() {
        let mut c = Cx::new("t1"); c.running = true; c.tok_basis = "c:0".into();
        let l = r#"{"type":"result","subtype":"success","is_error":false,"uuid":"u1","duration_ms":10,"duration_api_ms":7,"num_turns":1,"total_cost_usd":0.0123,"usage":{"input_tokens":1200,"cache_creation_input_tokens":300,"cache_read_input_tokens":4000,"output_tokens":450},"modelUsage":{"m":{"inputTokens":10,"outputTokens":5,"contextWindow":200000}}}"#;
        let a = run(&mut c, l); let ks: Vec<&str> = a.events.iter().map(|e| e["$"].as_str().unwrap()).collect();
        assert_eq!(ks, ["TurnChanged", "UsageSet", "SettingSet", "SettingSet", "TurnUsage", "SettingSet", "SettingSet"]);
        let tu = &a.events[4]; assert_eq!(tu["cost"], 12_300_000u64); assert_eq!(tu["known"], "irwoc"); assert_eq!(tu["basis"], "c:12300000");
        assert!(run(&mut c, l).events.iter().all(|e| e["$"] != "TurnUsage")); // a result line seen again is not counted twice
    }
    // law delta_merge_exact: the text of the merged lines is the text of the lines, in order
    #[test] fn delta_merge_keeps_all_text_in_order() {
        let mut seed = 12345u64; let mut next = || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) as u32 };
        for _ in 0..200 {
            let k = 1 + next() % 40; let mut lines = vec![]; let mut want = String::new();
            for i in 0..k { if next() % 5 == 0 { lines.push(format!(r#"{{"type":"assistant","message":{{"id":"m{i}"}}}}"#)) } else { let t = format!("w{i} "); want += &t; lines.push(format!(r#"{{"type":"stream_event","event":{{"type":"content_block_delta","index":{},"delta":{{"type":"text_delta","text":"{t}"}}}}}}"#, next() % 2)) } }
            let others_in: Vec<&String> = lines.iter().filter(|l| !l.starts_with("{\"type\":\"stream_event\"")).collect();
            let out = merge(lines.clone());
            let got: String = out.iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|o| s(o, "type") == "stream_event").map(|o| s(&o["event"]["delta"], "text").to_string()).collect();
            assert_eq!(got, want); assert!(out.len() <= lines.len());
            let others_out: Vec<&String> = out.iter().filter(|l| !l.starts_with("{\"type\":\"stream_event\"")).collect(); assert_eq!(others_in, others_out);
        }
    }
    #[test] fn sched_tracks_cron_and_schedule_wakeup_across_results_and_deadlines() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let mut sc = Sched::default();
        assert!(!sc.active_at(t0));
        // Failed CronCreate does not mark scheduled
        sc.see_at(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c0","name":"CronCreate","input":{"cron":"*/5 * * * *"}}]}}), t0);
        sc.see_at(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c0","is_error":true,"content":"err"}]}}), t0);
        assert!(!sc.active_at(t0));
        // Successful CronCreate marks scheduled until CronDelete removes it
        sc.see_at(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c1","name":"CronCreate","input":{"cron":"*/5 * * * *"}}]}}), t0);
        sc.see_at(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c1","content":"ok"}]}}), t0);
        assert!(sc.active_at(t0 + Duration::from_secs(7200)));
        sc.see_at(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"d1","name":"CronDelete","input":{"id":"1"}}]}}), t0);
        sc.see_at(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"d1","content":"ok"}]}}), t0);
        assert!(!sc.active_at(t0));
        // ScheduleWakeup holds until delaySeconds (clamped 60..=3600) + 60s grace, unaffected by unrelated background turns
        sc.see_at(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"w1","name":"ScheduleWakeup","input":{"delaySeconds":1800}}]}}), t0);
        sc.see_at(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"w1","content":"ok"}]}}), t0);
        assert!(sc.active_at(t0 + Duration::from_secs(1800)));
        assert!(sc.active_at(t0 + Duration::from_secs(1859)));
        assert!(!sc.active_at(t0 + Duration::from_secs(1860)));
        assert_eq!(sc.next_expiry(), Some(t0 + Duration::from_secs(1860)));
        // delaySeconds: 0 clamps to 60s (it schedules, not cancels)
        sc.see_at(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"w2","name":"ScheduleWakeup","input":{"delaySeconds":0}}]}}), t0);
        sc.see_at(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"w2","content":"ok"}]}}), t0);
        assert!(sc.active_at(t0 + Duration::from_secs(119)));
        assert!(!sc.active_at(t0 + Duration::from_secs(120)));
        // stop: true cancels immediately
        sc.see_at(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"w3","name":"ScheduleWakeup","input":{"stop":true}}]}}), t0);
        sc.see_at(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"w3","content":"ok"}]}}), t0);
        assert!(!sc.active_at(t0));
    }

    #[test] fn tool_summary_extracts_shell_aliases_without_dumping_non_shell_code() {
        assert_eq!(tool_summary("Bash", &json!({"command":"cargo test"})), "cargo test");
        assert_eq!(tool_summary("shell_execute", &json!({"cmd":"git","args":["status","-s"]})), "git status -s");
        assert_eq!(tool_summary("execute", &json!({"argv":["bash","-c","ls -la"]})), "ls -la");
        // Non-shell code tools must not dump source code into the activity summary.
        assert_eq!(tool_summary("code_run", &json!({"code":"for i in range(1000): print(i)","description":"count"})), "count");
        assert_eq!(tool_summary("kicad_code", &json!({"code":"print(1)"})), "kicad_code");
    }

    #[test] fn allowance_stream_skips_cross_source_ping_pong_and_short_refreshes() {
        let t0 = 1_700_000_000u64;
        let mut cx = Cx { thread: "t1".into(), default_account: true, ..Default::default() };
        cx.allowance = json!({
            "provider": "claude",
            "source": "claude-oauth-usage",
            "auth": "oauth",
            "state": "ok",
            "at": t0,
            "attempted_at": t0,
            "windows": [{"name":"5 h","scope":"shared","used_permille":250,"resets_at":t0 + 3600}]
        }).to_string();
        let ev_same = json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "unifiedWindows": {
                    "five_hour": {"utilization": 0.25, "resetsAt": t0 + 3600}
                }
            }
        });
        // Within KEEP_S with identical windows from another source: no ping-pong SettingSet
        let fx1 = cx.line(&ev_same, t0 + 90);
        assert!(!fx1.events.iter().any(|e| e["key"] == "allowance.claude"), "must not ping-pong within KEEP_S: {:?}", fx1.events);
        // After KEEP_S (1800s): refreshes
        let fx2 = cx.line(&ev_same, t0 + 1800);
        assert!(fx2.events.iter().any(|e| e["key"] == "allowance.claude"), "must refresh after KEEP_S");
        // Changed utilization: writes immediately
        let ev_changed = json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "unifiedWindows": {
                    "five_hour": {"utilization": 0.30, "resetsAt": t0 + 3600}
                }
            }
        });
        let fx3 = cx.line(&ev_changed, t0 + 1805);
        assert!(fx3.events.iter().any(|e| e["key"] == "allowance.claude"), "must write on changed utilization");
    }

    #[tokio::test]
    async fn allowance_claude_hub_dedup_concurrent_threads_fresh_turns_and_holds() {
        let dir = crate::plat::tmp::dir("allowance-dedup");
        let hub = crate::hub::Hub::start(
            crate::hub::Cfg { home: dir.to_path_buf(), version: "0.17.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let t0 = 1_700_000_000u64;
        let mk_rate = |util: f64, reset: u64| json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "unifiedWindows": {
                    "five_hour": {"utilization": util, "resetsAt": reset}
                }
            }
        });

        // Two concurrent Claude threads starting with empty local `self.allowance`
        let mut cx1 = Cx { thread: "t1".into(), default_account: true, ..Default::default() };
        let mut cx2 = Cx { thread: "t2".into(), default_account: true, ..Default::default() };
        let mut ev1 = cx1.line(&mk_rate(0.25, t0 + 3600), t0).events;
        let mut ev2 = cx2.line(&mk_rate(0.25, t0 + 3600), t0 + 5).events;
        assert_eq!(ev1.iter().filter(|e| e["key"] == "allowance.claude").count(), 1);
        assert_eq!(ev2.iter().filter(|e| e["key"] == "allowance.claude").count(), 1);

        // First thread's event is accepted; second concurrent thread's identical event 5s later is dropped
        // even before `ev1` is committed to the store (hub-scoped cache catches in-flight race).
        filter_claude_stream_allowance(&hub, &mut ev1).await;
        assert_eq!(ev1.iter().filter(|e| e["key"] == "allowance.claude").count(), 1);
        filter_claude_stream_allowance(&hub, &mut ev2).await;
        assert_eq!(ev2.iter().filter(|e| e["key"] == "allowance.claude").count(), 0, "concurrent duplicate must be dropped");

        // Commit ev1 so stored setting matches.
        hub.commit_many(&ev1).await.unwrap();

        // Fresh turn on thread 3 with stale local `self.allowance` 20s later: still dropped.
        let mut cx3 = Cx { thread: "t3".into(), default_account: true, ..Default::default() };
        let mut ev3 = cx3.line(&mk_rate(0.25, t0 + 3600), t0 + 20).events;
        filter_claude_stream_allowance(&hub, &mut ev3).await;
        assert_eq!(ev3.iter().filter(|e| e["key"] == "allowance.claude").count(), 0, "fresh turn duplicate must be dropped");

        // Window utilization change on thread 3: accepted immediately.
        let mut ev4 = cx3.line(&mk_rate(0.30, t0 + 3600), t0 + 25).events;
        filter_claude_stream_allowance(&hub, &mut ev4).await;
        assert_eq!(ev4.iter().filter(|e| e["key"] == "allowance.claude").count(), 1, "changed utilization must pass");
        hub.commit_many(&ev4).await.unwrap();

        // After ALLOWANCE_KEEP_S (1800s) with identical windows: accepted to refresh.
        let mut cx4 = Cx { thread: "t4".into(), default_account: true, ..Default::default() };
        let mut ev5 = cx4.line(&mk_rate(0.30, t0 + 3600), t0 + 25 + ALLOWANCE_KEEP_S).events;
        filter_claude_stream_allowance(&hub, &mut ev5).await;
        assert_eq!(ev5.iter().filter(|e| e["key"] == "allowance.claude").count(), 1, "must refresh after ALLOWANCE_KEEP_S");
        hub.commit_many(&ev5).await.unwrap();

        // Active hold set at t_hold > last allowance `at`: identical windows with `new_a > hat` MUST pass so hold can clear!
        let t_last = t0 + 25 + ALLOWANCE_KEEP_S;
        let t_hold = t_last + 10;
        let hold_k = crate::settings::fallback::hold_key("claude", "", 0);
        hub.commit(&json!({"$":"SettingSet","key":hold_k,"value":json!({"at":t_hold,"reset":t_hold + 600}).to_string(),"at":t_hold})).await.unwrap();
        let mut cx5 = Cx { thread: "t5".into(), default_account: true, ..Default::default() };
        let mut ev6 = cx5.line(&mk_rate(0.30, t0 + 3600), t_hold + 5).events;
        filter_claude_stream_allowance(&hub, &mut ev6).await;
        assert_eq!(ev6.iter().filter(|e| e["key"] == "allowance.claude").count(), 1, "active hold must allow fresher reading");

        // Another duplicate 2s after ev6 (now old_a > hat): dropped again!
        let mut cx6 = Cx { thread: "t6".into(), default_account: true, ..Default::default() };
        let mut ev7 = cx6.line(&mk_rate(0.30, t0 + 3600), t_hold + 7).events;
        filter_claude_stream_allowance(&hub, &mut ev7).await;
        assert_eq!(ev7.iter().filter(|e| e["key"] == "allowance.claude").count(), 0, "post-hold duplicate must be dropped");
    }
}

pub(crate) const ALLOWANCE_KEEP_S: u64 = crate::settings::provider_usage::KEEP_S;

pub(crate) fn allowance_windows_fp(v: &Value) -> Vec<(String, Option<u64>, Option<u64>)> {
    let mut out: Vec<(String, Option<u64>, Option<u64>)> = v
        .get("windows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|w| {
            let scope = w["scope"].as_str().or_else(|| w["name"].as_str()).unwrap_or("").to_string();
            let used = w["used_permille"].as_u64().or_else(|| {
                w["used_percent"].as_f64().map(|p| (p * 10.0).ceil() as u64)
            });
            let resets = w["resets_at"].as_u64().or_else(|| w["resetsAt"].as_u64());
            (scope, used, resets)
        })
        .collect();
    out.sort_unstable();
    out
}

fn allowance_has_windows(v: &Value) -> bool {
    v.get("windows").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
}

fn allowance_ts(v: &Value) -> u64 {
    v["at"].as_u64().unwrap_or(0).max(v["attempted_at"].as_u64().unwrap_or(0))
}

/// Hub-scoped parity check for `"Claude stream"` `allowance.claude` commits, matching
/// `accounts_hub::allowance_worth`: compares against the newer of `stored` (hub setting)
/// and `cached` (in-memory hub-scoped last accepted commit), respects active holds and
/// `ALLOWANCE_KEEP_S`, and deduplicates identical semantic window fingerprints.
pub(crate) fn claude_stream_allowance_worth(
    stored: &str,
    cached: Option<&str>,
    hold_raw: &str,
    candidate: &Value,
    at: u64,
) -> bool {
    let stored_v = (!stored.is_empty()).then(|| serde_json::from_str::<Value>(stored).ok()).flatten();
    let cached_v = cached.and_then(|s| serde_json::from_str::<Value>(s).ok());
    let best_old = match (stored_v, cached_v) {
        (Some(s), Some(c)) => if allowance_ts(&c) > allowance_ts(&s) { Some(c) } else { Some(s) },
        (Some(s), None) => Some(s),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    };
    let Some(old) = best_old else { return true };
    if !hold_raw.is_empty() {
        if let Ok(h) = serde_json::from_str::<Value>(hold_raw) {
            let hat = h["at"].as_u64().unwrap_or(0);
            let old_a = old["at"].as_u64().unwrap_or(0);
            let new_a = candidate["at"].as_u64().unwrap_or(0);
            if hat > 0 && new_a > hat && old_a <= hat {
                return true;
            }
        }
    }
    let old_ts = allowance_ts(&old);
    let new_ts = allowance_ts(candidate);
    let old_has_wins = allowance_has_windows(&old);
    if old_ts > 0 && new_ts <= old_ts && old_has_wins {
        return false;
    }
    let same_windows = old_has_wins
        && allowance_has_windows(candidate)
        && allowance_windows_fp(&old) == allowance_windows_fp(candidate);
    if same_windows {
        at.saturating_sub(old_ts) >= ALLOWANCE_KEEP_S && new_ts > old_ts
    } else {
        true
    }
}

/// Deduplicate `"Claude stream"` `allowance.claude` `SettingSet` events at hub scope so concurrent
/// Claude actors and fresh turns do not commit identical window snapshots seconds apart.
pub(crate) async fn filter_claude_stream_allowance(hub: &crate::hub::Hub, ev: &mut Vec<Value>) {
    if !ev.iter().any(|e| e["$"] == "SettingSet" && e["key"] == "allowance.claude") {
        return;
    }
    let stored = hub.setting("allowance.claude").await.unwrap_or_default();
    let hold_raw = hub.setting(&crate::settings::fallback::hold_key("claude", "", 0)).await.unwrap_or_default();
    let mut guard = hub.claude_stream_allowance.lock().unwrap_or_else(|e| e.into_inner());
    ev.retain(|e| {
        if e["$"] != "SettingSet" || e["key"] != "allowance.claude" {
            return true;
        }
        let Some(val_str) = e["value"].as_str() else { return true };
        let Ok(cand) = serde_json::from_str::<Value>(val_str) else { return true };
        if cand["source"].as_str() != Some("Claude stream") {
            return true;
        }
        let at = e["at"].as_u64().unwrap_or_else(|| cand["at"].as_u64().unwrap_or(0));
        if claude_stream_allowance_worth(&stored, guard.as_deref(), &hold_raw, &cand, at) {
            *guard = Some(val_str.to_string());
            true
        } else {
            false
        }
    });
}
