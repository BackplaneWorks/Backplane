//! The thread's top panels as the native client draws them (client `Todos.*`, subs `Subs.*`; build's phones take the same rows through `Mob.todos`
//! and `Mob.subs`): the agent's to-do list ("To-do 3/7") and its background work and subagents ("2 at work"). Pure over the model's settings: `todos.<t>` (the list),
//! `todos.visible.<t>` and `bg.<t>` (rows "id TAB doing TAB call TAB title TAB kind TAB tokens"; `doing` starting with the ended mark is a finished one).
//! Whether a panel is open is the client's own (kept per thread on the device); the rows are always sent.
use crate::agents::{bg, lockrec::{age, Lock}};
use crate::missions::{self, Mission};
use crate::state::State;
use serde_json::{json, Value};

fn set<'a>(st: &'a State, k: String) -> &'a str { st.settings.get(&k).map(String::as_str).unwrap_or("") }

/// `{count: "3/7", head: "To-do 3/7", now: "the step in progress", rows: [{text, status}]}`, or null while the list is empty or hidden (a new turn of the agent hides a finished list: `todos.visible.<t>` is "0").
pub fn todos(st: &State, thread: &str) -> Value {
    prof!("present.panels");
    let list: Value = serde_json::from_str(set(st, format!("todos.{thread}"))).unwrap_or(Value::Null);
    let items: Vec<&Value> = list.as_array().into_iter().flatten().collect();
    if items.is_empty() || set(st, format!("todos.visible.{thread}")) == "0" { return Value::Null }
    let status = |x: &Value| match x["status"].as_str().unwrap_or("") { "completed" => "completed", "in_progress" => "in_progress", _ => "pending" };
    let done = items.iter().filter(|x| status(x) == "completed").count();
    let now = items.iter().find(|x| status(x) == "in_progress").map(|x| { let f = x["form"].as_str().unwrap_or(""); if f.is_empty() { x["text"].as_str().unwrap_or("") } else { f } }).unwrap_or("");
    let count = format!("{}/{}", done, items.len());
    json!({"count": count, "head": format!("To-do {count}"), "now": now, "rows": items.iter().map(|x| json!({"id": x["id"].as_str().unwrap_or(""), "text": x["text"].as_str().unwrap_or(""), "status": status(x)})).collect::<Vec<_>>()})
}

/// Subs.task.row: a task this thread delegated (its own thread, `delegate_task`) and not yet ended: the child's title, queued or working, what it
/// does now and how long ago it last did anything (its liveness record: a task at work never looks frozen), and Open, which shows the child thread.
/// What a child thread at work is doing and how long ago it last showed life (its liveness record).
fn child_live(st: &State, child: &str, now: u64) -> (String, String) {
    let live: Value = serde_json::from_str(set(st, format!("liveness.{child}"))).unwrap_or(Value::Null);
    let reason = live["reason"].as_str().unwrap_or("");
    let doing = if matches!(reason, "" | "agent output" | "agent tool or stream output") { String::new() } else { reason.lines().next().unwrap_or("").chars().take(120).collect() };
    (doing, live["last"].as_u64().filter(|l| *l > 0).map(|l| age(now, l)).unwrap_or_default())
}
/// The mission `thread` orchestrates (agents/mission.rs keeps it as a setting).
fn mission_of(st: &State, thread: &str) -> Option<Mission> {
    let id = set(st, format!("mission.of.{thread}")); if id.is_empty() { return None }
    serde_json::from_str::<Mission>(set(st, format!("mission.{id}"))).ok().filter(|m| m.thread == thread)
}
/// The threads the mission's own rows already stand for: the tasks of the milestone at work and its validator.
fn mission_threads(m: &Mission) -> Vec<String> {
    m.milestones.get(m.at).map(|x| x.tasks.iter().map(|t| t.thread.clone()).chain([x.validator.clone()]).filter(|t| !t.is_empty()).collect()).unwrap_or_default()
}
fn usd(nano: u64) -> String { format!("${:.2}", nano as f64 / 1e9) }
/// The word for a mission's state, as its head row and the panel's summary say it.
fn mission_word(m: &Mission) -> &'static str {
    match m.state { missions::State::Scoping => "planning", missions::State::Awaiting => "waiting for approval", missions::State::Running => "working", missions::State::Paused => "paused", missions::State::Done => "done", missions::State::Stopped => "stopped" }
}
/// A mission in its orchestrator's thread: the mission in a line (what is at work, how far, what it spent, or why it waits), each milestone with
/// how it stands, and the tasks of the milestone at work with their threads to open. Also how many of its threads are at work now.
/// Once the hub has read what its threads spent (`mission.spend.<id>`, with `mission.left.<id>`: agents/mission.rs keeps both while the
/// mission is pumped), two rows follow the head: what each role spent, and what is left of the budget and of each account its roles
/// run on. They are notes (state `note`): nothing is at work in them, nothing opens, and they are not counted as work that ended.
/// A milestone planned in rounds says which round it is at and lists that round's tasks only; between two rounds it says that the
/// orchestrator plans the next. (A person reads "round"; in the mission's data that is `wave`, and `round` is the fix round.)
/// The person's own controls are buttons on these rows (the hub's `mission.control` takes them, agents/mission.rs `mission_person`):
/// the head row carries Pause while the mission runs, Resume while it is paused, and Raise budget (`value`: the new budget in whole
/// dollars, `Mission::raise_to`, which the head also names) when it paused because its budget was spent. A paused mission has one
/// more row right under the head, a note with the button Stop, which ends it for good: only a paused mission offers it, so nothing
/// is stopped by one slip (a plan that waits for approval is answered where it is asked, and has no such row). A task that failed,
/// or whose thread stopped without ending and paused the mission, carries Retry in place of Open; `open` then names its thread, so
/// its title still opens it. A stopped mission keeps its head, its spend and its milestones, the ones not passed marked stopped.
fn mission_rows(st: &State, m: &Mission, now: u64) -> (Vec<Value>, usize) {
    use missions::{State as Ms, TaskState as Ts};
    let name = |x: &missions::Milestone| if x.title.trim().is_empty() { x.id.clone() } else { format!("{} {}", x.id, x.title.trim()) };
    let all: Vec<&missions::Task> = m.milestones.iter().flat_map(|x| &x.tasks).collect();
    let (total, done, spent) = (all.len(), all.iter().filter(|t| t.state == Ts::Done).count(), m.spent_all());
    let cost = if m.budget_nano > 0 { format!(" \u{b7} {} of {}", usd(spent), usd(m.budget_nano)) } else if spent > 0 { format!(" \u{b7} {} spent", usd(spent)) } else { String::new() };
    let cur = m.milestones.get(m.at);
    let doing = match m.state {
        Ms::Scoping => if m.contract.is_empty() { "planning: the validation contract comes first".to_string() } else { format!("planning: {} assertions in the contract", m.contract.len()) },
        Ms::Awaiting => format!("waiting for approval: {} milestones, {total} tasks", m.milestones.len()),
        Ms::Running => format!("{}{done} of {total} tasks done{cost}", cur.map(|x| format!("{} \u{b7} ", name(x))).unwrap_or_default()),
        Ms::Paused if m.by_person => "paused by you".to_string(),
        Ms::Paused if m.budget_paused() => format!("paused: {} \u{b7} Raise budget sets it to {}", m.why, usd(m.raise_to())),
        Ms::Paused => format!("paused: {}", m.why),
        Ms::Done => format!("done: {} milestones passed{cost}", m.milestones.len()),
        Ms::Stopped => format!("{}{cost}", if m.why.is_empty() { "stopped by you" } else { &m.why }),
    };
    let mut head = json!({"title": format!("Mission: {}", first_line(&m.brief, 80)), "kind": "mission", "state": mission_word(m), "doing": doing});
    let button = match m.state {
        Ms::Running => Some(("mission-pause", m.id.clone(), "Pause")),
        Ms::Paused if m.budget_paused() => Some(("mission-budget", (m.raise_to() / missions::DOLLAR).to_string(), "Raise budget")),
        Ms::Paused => Some(("mission-resume", m.id.clone(), "Resume")),
        Ms::Scoping | Ms::Awaiting => Some(("mission-abandon", m.id.clone(), "Abandon")),
        _ => None,
    };
    if let Some((act, value, label)) = button { head["act"] = json!(act); head["value"] = json!(value); head["label"] = json!(label); }
    let mut rows = vec![head];
    if m.state == Ms::Scoping { return (rows, 0) }
    if m.state == Ms::Paused { rows.push(acting("Stop this mission for good".to_string(), "mission", "note", "nothing more of it runs, and its threads at work are stopped".to_string(), "mission-stop", &m.id, "Stop")) }
    if let Ok(t) = serde_json::from_str::<missions::Tally>(set(st, format!("mission.spend.{}", m.id))) {
        // what is left is the hub's last reading too; an account whose provider reports nothing reads "not reported", never a figure
        let left: Vec<Value> = serde_json::from_str(set(st, format!("mission.left.{}", m.id))).unwrap_or_default();
        rows.push(json!({"title": "Spend by role", "kind": "spend", "state": "note", "doing": missions::brief::spend_text(&t)}));
        if !t.by_harness.is_empty() {
            rows.push(json!({"title": "Spend by harness", "kind": "spend", "state": "note", "doing": missions::brief::harness_text(&t)}));
        }
        rows.push(json!({"title": "Left", "kind": "spend", "state": "note", "doing": missions::brief::left_text(m, &left)}));
    }
    let mut live = 0;
    for (i, x) in m.milestones.iter().enumerate() {
        let here = i == m.at && !m.over() && m.state != Ms::Awaiting;
        let state = if x.passed { "passed" } else if m.state == Ms::Stopped { "stopped" } else if !here { "waiting" } else if x.fixing { "needs fixes" } else if !x.validator.is_empty() { "validating" } else { "in progress" };
        let earlier = x.tasks.iter().filter(|t| t.wave < x.wave).count();
        let doing = if here && x.round > 0 && !x.failed.is_empty() { format!("fix round {} of {}: {}", x.round, m.rounds(), missions::names(&x.failed)) }
            else if !here || !x.open { String::new() }
            else if x.tasks.is_empty() { "nothing planned yet: the orchestrator plans its first round".to_string() }
            else if matches!(m.next(), missions::Next::Plan(_)) { if x.rounds_had() >= m.waves() { format!("round {} ended (the last): the orchestrator closes it", x.wave + 1) } else { format!("round {} ended: the orchestrator plans the next", x.wave + 1) } }
            else if earlier == 0 { format!("round {}", x.wave + 1) }
            else { format!("round {} \u{b7} {earlier} task{} done earlier", x.wave + 1, if earlier == 1 { "" } else { "s" }) };
        rows.push(json!({"title": name(x), "kind": "milestone", "state": state, "doing": doing}));
        if !here { continue }
        for t in x.tasks.iter().filter(|t| !x.open || t.wave == x.wave) {
            let title = st.threads.get(&t.thread).map(|th| th.title.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{}: {}", t.id, if t.title.trim().is_empty() { t.role.as_str() } else { t.title.trim() }));
            let (state, (doing, ago)) = match t.state { Ts::Pending => ("waiting", (if t.needs.is_empty() { String::new() } else { format!("after {}", t.needs.join(", ")) }, String::new())),
                Ts::Running => { live += 1; let (doing, ago) = child_live(st, &t.thread, now);
                    // a watcher that is held (`Mission::held`) and does nothing of its own says what it waits for: it is parked, not stuck
                    let parked = m.held(&t.id) && (doing.is_empty() || !st.threads.get(&t.thread).is_some_and(|th| th.turn == crate::state::Turn::Running));
                    ("working", (if parked { format!("watching {}", t.watches) } else { doing }, ago)) }
                Ts::Done => ("done", Default::default()), Ts::Failed => ("failed", Default::default()) };
            // Retry: a failed task, and one whose thread stopped without ending when the mission paused over it (the person gives that run up)
            let (known, retry) = (st.threads.contains_key(&t.thread), t.state == Ts::Failed || (t.state == Ts::Running && m.state == Ms::Paused && m.why == missions::brief::idle_why(&t.id)));
            let mut r = if retry { acting(title, &t.role, state, doing, "mission-retry", &t.id, "Retry") } else if known { acting(title, &t.role, state, doing, "open-thread", &t.thread, "Open") } else { json!({"title": title, "kind": t.role, "state": state, "doing": doing}) };
            if retry && known { r["open"] = json!(t.thread); }
            if !ago.is_empty() { r["took"] = json!(format!("active {ago} ago")); }
            rows.push(r);
        }
        if !x.validator.is_empty() {
            live += 1; let (doing, ago) = child_live(st, &x.validator, now);
            let title = st.threads.get(&x.validator).map(|th| th.title.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("Validate {}", x.id));
            let mut r = acting(title, "validator", "working", doing, "open-thread", &x.validator, "Open");
            if !ago.is_empty() { r["took"] = json!(format!("active {ago} ago")); }
            rows.push(r);
        }
    }
    (rows, live)
}
fn task_rows(st: &State, thread: &str, now: u64, skip: &[String]) -> Vec<Value> {
    let mut v: Vec<(&String, &String, &crate::state::TaskSt)> = st.tasks.iter().filter(|(_, (p, c, term, _))| p == thread && !*term && !skip.contains(c)).map(|(k, (_, c, _, s))| (k, c, s)).collect();
    v.sort_by(|a, b| a.0.cmp(b.0));
    v.into_iter().map(|(_, child, s)| {
        let title = st.threads.get(child).map(|t| t.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Task".into());
        let (doing, ago) = child_live(st, child, now);
        let queued = *s == crate::state::TaskSt::Queued;
        let mut r = acting(title, "task", if queued { "queued" } else { "working" }, doing, "open-thread", child, "Open");
        if !ago.is_empty() && !queued { r["took"] = json!(format!("active {ago} ago")); }
        r
    }).collect()
}
/// A row of a thread's work the person may act on: `act` is what its button sends, with `value`; `label` the button's word.
fn acting(title: String, kind: &str, state: &str, doing: String, act: &str, value: &str, label: &str) -> Value { json!({"title": title, "kind": kind, "state": state, "doing": doing, "act": act, "value": value, "label": label}) }
/// Subs.watch.row: a job or a watch Backplane owns for the thread. Stop while it is at work and can still be stopped; a queued job's Stop takes it out of the queue.
fn watch_rows(st: &State, thread: &str) -> Vec<Value> {
    bg::lines(set(st, format!("watch.{thread}"))).iter().map(|l| {
        let ended = bg::ended(l); let doing = bg::doing(l);
        let word = if ended { doing.trim_start_matches(bg::ENDED).to_string() } else { doing };
        let stop = !ended && word != "cancelling" && word != "unknown";
        acting(format!("watch: {}", bg::work_title(l)), "watch", if ended { "ended" } else { "working" }, word, if stop { "work-cancel" } else { "" }, &bg::field(l, 0), if stop { "Stop" } else { "" })
    }).collect()
}
/// Who holds a lock, in words: its thread's title (a job's: "a job in <title>"), a shell helper's note, else its id.
fn holder_name(st: &State, l: &Lock) -> String {
    let Some(h) = &l.holder else { return String::new() };
    let title = st.threads.get(&h.thread).map(|t| t.title.clone()).filter(|t| !t.is_empty());
    match (h.kind.as_str(), title) { ("work", Some(t)) => format!("a job in {t}"), (_, Some(t)) => t, _ if !h.note.is_empty() => h.note.clone(), _ => h.id.clone() }
}
/// Subs.lock.row: a thread's own place on each lock, held (Release) or queued (Cancel). A job's place shows on its watch row.
fn lock_rows(st: &State, thread: &str) -> Vec<Value> {
    bg::lines(set(st, "locks.names".into())).iter().filter_map(|name| {
        let l = Lock::read(set(st, format!("lock.{name}"))); if !l.has(thread) { return None }
        let held = l.owner() == thread && l.ready;
        let doing = if held { "Release when done".to_string() } else if l.owner() == thread { "waiting for a flock outside Backplane".to_string() } else { format!("position {} · held by {}", l.position(thread), holder_name(st, &l)) };
        Some(acting(format!("lock: {name}"), "lock", if held { "held" } else { "waiting" }, doing, if l.owner() == thread { "lock-release" } else { "lock-cancel" }, name, if l.owner() == thread { "Release" } else { "Cancel" }))
    }).collect()
}
/// Elapsed seconds after which a quiet background shell is flagged as potentially hung.
const SHELL_STALL_S: u64 = 600;
/// Subs.window: how many entries of a thread's subagent log (`@sub:<thread>`) are read, newest first. Subs.shown: the steps an open row lists.
pub const SUB_WINDOW: usize = 600;
const SHOWN: usize = 6;
fn first_line(t: &str, n: usize) -> String { let l = t.trim().split('\n').next().unwrap_or("").trim(); if l.chars().count() > n { format!("{}…", l.chars().take(n).collect::<String>()) } else { l.to_string() } }
/// Subs.walk for every call at once: a thread's subagent log, its rows `(call, kind, text, at)` newest first (lines.rs's Sub.about, Sub.blocks,
/// Bg.mark and Bg.outcome write them), as each call's `{type, model, ask, since, until, steps, tokens, outcome, last, shown}`: what it was asked, its
/// type and model, when it started and ended, how many steps it took, its newest step and newest few (oldest first). Nothing guessed: a field the log has not got is empty.
pub fn sub_log(rows: &[(String, String, String, u64)]) -> Value {
    let mut m = serde_json::Map::new();
    for (call, kind, text, at) in rows {
        if call.is_empty() { continue }
        let o = m.entry(call.clone()).or_insert_with(|| json!({"type": "", "model": "", "ask": "", "since": 0, "until": 0, "steps": 0, "tokens": 0, "outcome": "", "last": null, "shown": [], "title": "", "kind": "", "end": "", "about": false}));
        // newest first: the oldest start stays, with what it was called and its kind ("start:subagent")
        if kind.starts_with("start") { o["since"] = json!(at); o["title"] = json!(first_line(text, 160)); o["kind"] = json!(kind.strip_prefix("start:").unwrap_or("")); continue }
        match kind.as_str() {
            "end" => { if o["until"] == 0 { o["until"] = json!(at); o["end"] = json!(text.trim()) } }
            "about" => { if o["ask"] == "" { let a: Value = serde_json::from_str(text).unwrap_or(Value::Null);
                o["type"] = json!(a["type"].as_str().unwrap_or("")); o["model"] = json!(a["model"].as_str().unwrap_or("")); o["ask"] = json!(a["prompt"].as_str().unwrap_or("").trim());
                o["about"] = json!(true); if o["title"] == "" { o["title"] = json!(first_line(a["description"].as_str().unwrap_or(""), 160)) }
                if o["since"] == 0 || o["since"].as_u64().unwrap_or(0) > *at { o["since"] = json!(at) } } }
            // a tool's result is no step of its own; a foreground subagent's answer ends it (Sub.reply)
            "result" => {}
            "reply" => { if o["until"] == 0 { let a: Value = serde_json::from_str(text).unwrap_or(Value::Null); o["until"] = json!(at);
                o["end"] = json!(if a["error"] == true { "failed" } else { "completed" }); if o["outcome"] == "" { o["outcome"] = json!(first_line(a["text"].as_str().unwrap_or(""), 600)) } } }
            "outcome" => { if o["outcome"] == "" { let a: Value = serde_json::from_str(text).unwrap_or(Value::Null);
                o["outcome"] = json!(a["summary"].as_str().unwrap_or("").trim()); o["tokens"] = json!(a["usage"]["total_tokens"].as_u64().unwrap_or(0)); } }
            _ => {
                let n = o["steps"].as_u64().unwrap_or(0); o["steps"] = json!(n + 1);
                if o["since"] == 0 || o["since"].as_u64().unwrap_or(0) > *at { o["since"] = json!(at) }
                let step = json!({"kind": if kind == "say" { "Said".to_string() } else { super::thread::shown_name(kind) }, "text": first_line(text, 200)});
                if n == 0 { o["last"] = step.clone() }
                if (n as usize) < SHOWN { if let Some(a) = o["shown"].as_array_mut() { a.insert(0, step) } }
            }
        }
    }
    Value::Object(m)
}
/// Subs.dur / Subs.took: how long it has been at work ("<1m", "12m", "1h 4m") or took ("45s", "4m"); "" with no start known.
fn took(live: bool, since: u64, until: u64, now: u64) -> String {
    let d = |s: u64| if s < 60 { format!("{s}s") } else if s < 3600 { format!("{}m", s / 60) } else if s < 86400 { let m = (s / 60) % 60; format!("{}h{}", s / 3600, if m == 0 { String::new() } else { format!(" {m}m") }) } else { format!("{}d", s / 86400) };
    if since == 0 { return String::new() }
    if live { if now <= since { return String::new() } let s = now - since; return if s < 60 { "<1m".into() } else { d(s) } }
    if until < since { String::new() } else { d(until - since) }
}
/// Subs.tokens: "812 tokens", "18.2k tokens", "1.4M tokens"
fn tokens_word(n: u64) -> String {
    let t = |w: u64, f: u64| if f == 0 { w.to_string() } else { format!("{w}.{f}") };
    if n == 0 { String::new() } else if n < 1000 { format!("{n} tokens") } else if n < 1_000_000 { format!("{}k tokens", t(n / 1000, (n % 1000) / 100)) } else { format!("{}M tokens", t(n / 1_000_000, (n % 1_000_000) / 100_000)) }
}
/// What a subagent row says beside its name (Subs.info): the harness and its type, the model, its steps and tokens; how long; its newest step;
/// and, for the open row, where it runs, what it was asked, its newest steps and what it reported. From its log entry `info` (sub_log) and its thread.
fn sub_info(st: &State, thread: &str, live: bool, line: &str, info: &Value, host: &str, now: u64) -> serde_json::Map<String, Value> {
    let t = st.threads.get(thread);
    let provider = t.map_or("claude", |t| if t.provider.is_empty() { "claude" } else { t.provider.as_str() });
    let harness = super::keys::AGENTS.iter().find(|a| a.0 == provider).map_or(provider, |a| a.1);
    let ty = info["type"].as_str().unwrap_or("");
    let model = { let m = info["model"].as_str().unwrap_or(""); let m = if m.is_empty() || m == "inherit" { t.map_or("", |t| t.model.as_str()) } else { m }; if m.is_empty() { String::new() } else { super::keys::model_short(m) } };
    let steps = info["steps"].as_u64().unwrap_or(0);
    let tok = { let live_t: u64 = bg::field(line, 5).trim().parse().unwrap_or(0); let o = info["tokens"].as_u64().unwrap_or(0); if o > 0 { o } else { live_t } };
    let parts: Vec<String> = [format!("{harness}{}", if ty.is_empty() { String::new() } else { format!(" · {ty}") }), model.clone(),
        if steps == 0 { String::new() } else { format!("{steps} step{}", if steps == 1 { "" } else { "s" }) }, tokens_word(tok)].into_iter().filter(|p| !p.is_empty()).collect();
    let mut o = serde_json::Map::new();
    o.insert("meta".into(), json!(parts.join(" · ")));
    o.insert("took".into(), json!(took(live, info["since"].as_u64().unwrap_or(0), info["until"].as_u64().unwrap_or(0), now)));
    let last = &info["last"];
    o.insert("last".into(), json!(if last.is_object() { format!("{} {}", last["kind"].as_str().unwrap_or(""), last["text"].as_str().unwrap_or("")).trim().to_string() } else { String::new() }));
    // where: the harness's subagent inside this thread's agent process, so on this thread's machine, in its worktree when it has one
    let wt = t.map_or("", |t| t.branch.as_str());
    let place = format!("{harness} subagent{} inside this thread's agent{}{}", if ty.is_empty() { String::new() } else { format!(" ({ty})") },
        if host.is_empty() { String::new() } else { format!(", on {host}") }, if wt.is_empty() { String::new() } else { format!(", worktree {wt}") });
    let ask = info["ask"].as_str().unwrap_or("");
    let ask = if ask.chars().count() > 600 { format!("{}…", ask.chars().take(600).collect::<String>()) } else { ask.to_string() };
    o.insert("detail".into(), json!({"where": place, "model": model, "ask": ask, "steps": info["shown"].clone(), "outcome": info["outcome"].clone(), "more": steps.saturating_sub(SHOWN as u64)}));
    o
}
/// `{busy: "2 at work" | "", word: "2 at work" | "3 done", hold?: true, rows: [{title, kind, state, doing, act?, value?, label?, open?}]}`, or null with nothing to show. A row is a subagent, a background shell, a monitor or a workflow the agent left running, a thread's lock, or work Backplane watches for it.
pub fn subs(st: &State, thread: &str) -> Value { subs_at(st, thread, &Value::Null, 0) }
/// `subs` with what the thread's subagent log says (`log`: `{host, calls: sub_log}`; null when it was not read): a subagent's row gets its `key` (the call
/// that started it, for the client's open/shut choice), `meta`, `took`, `last` and its `detail` (the drill-down); `now` in seconds.
pub fn subs_at(st: &State, thread: &str, log: &Value, now: u64) -> Value {
    let text = set(st, format!("bg.{thread}"));
    let lines = bg::lines(text);
    // a mission this thread orchestrates: its own rows first, and its threads are not listed a second time as plain tasks
    let mission = mission_of(st, thread);
    let (mrows, mlive) = mission.as_ref().map(|m| mission_rows(st, m, now)).unwrap_or_default();
    let own: Vec<Value> = task_rows(st, thread, now, &mission.as_ref().map(mission_threads).unwrap_or_default()).into_iter().chain(lock_rows(st, thread)).chain(watch_rows(st, thread)).collect();
    if lines.is_empty() && own.is_empty() && mrows.is_empty() && !log["calls"].as_object().map_or(false, |c| !c.is_empty()) { return Value::Null }
    // Sub.fg: a foreground subagent (an Agent call that is not backgrounded) is at work while its turn runs and it has not answered
    let running = st.threads.get(thread).map_or(false, |t| t.turn == crate::state::Turn::Running);
    let fg: Vec<(&String, &Value)> = if running { log["calls"].as_object().map(|c| c.iter().filter(|(_, i)| i["about"] == true && i["kind"] == "" && i["until"] == 0).collect()).unwrap_or_default() } else { vec![] };
    let live = bg::running(&lines) + own.iter().filter(|r| r["state"] != "ended").count() + fg.len() + mlive;
    let host = log["host"].as_str().unwrap_or("");
    let rows: Vec<Value> = lines.iter().map(|l| {
        let ended = bg::ended(l); let doing = bg::doing(l);
        let title = { let t = bg::field(l, 3); if t.is_empty() { bg::field(l, 0) } else { t } };
        let kind = { let k = bg::field(l, 4); if k.is_empty() { "subagent".to_string() } else { k } };
        let state = if !ended { "working".to_string() } else { doing.trim_start_matches(bg::ENDED).to_string() };
        let mut r = json!({"title": title, "kind": kind, "state": state, "doing": if ended || doing == title { String::new() } else { doing }});
        // a task at work can be stopped alone (agents' stop_task), the turn and the other tasks untouched
        if !ended { r["act"] = json!("task-stop"); r["value"] = json!(bg::field(l, 0)); r["label"] = json!("Stop"); }
        let call = bg::field(l, 2);
        if kind == "subagent" && log.is_object() {
            r["key"] = json!(if call.is_empty() { bg::field(l, 0) } else { call.clone() });
            for (k, v) in sub_info(st, thread, !ended, l, &log["calls"][call.as_str()], host, now) { r[k] = v; }
        } else if log.is_object() {
            let info = &log["calls"][call.as_str()];
            let since = info["since"].as_u64().unwrap_or(0);
            let until = info["until"].as_u64().unwrap_or(0);
            let t = took(!ended, since, until, now);
            if !t.is_empty() { r["took"] = json!(t); }
            if !ended && since > 0 && now.saturating_sub(since) >= SHELL_STALL_S && r["doing"].as_str().unwrap_or("").is_empty() {
                r["doing"] = json!("running long with no output \u{2014} may be hung");
            }
        }
        r
    }).chain(fg.iter().map(|(call, i)| {
        let mut r = json!({"title": i["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Subagent"), "kind": "subagent", "state": "working", "doing": "", "key": call});
        for (k, v) in sub_info(st, thread, true, "", i, host, now) { r[k] = v; }
        r
    })).chain(own).collect();
    // Subs.done: a subagent of the agent's own that ended in the last day stays listed after its turn (Bg.settle took its line), folded under the head
    // with what it reported, so what the subagents did can still be read; one whose start the log window no longer holds is left out
    let mut rows = rows;
    if !mrows.is_empty() { let mut r = mrows; r.append(&mut rows); rows = r }
    if let Some(calls) = log["calls"].as_object() {
        let listed: Vec<String> = lines.iter().map(|l| bg::field(l, 2)).collect();
        let mut done: Vec<(&String, &Value)> = calls.iter().filter(|(c, i)| !listed.contains(c) && (i["kind"] == "subagent" || i["about"] == true) && i["since"].as_u64().unwrap_or(0) > 0
            && i["until"].as_u64().map_or(false, |u| u > 0 && now.saturating_sub(u) < 86400)).collect();
        done.sort_by_key(|(_, i)| std::cmp::Reverse(i["until"].as_u64().unwrap_or(0)));
        for (call, i) in done {
            let end = i["end"].as_str().unwrap_or(""); let state = if end.is_empty() { "completed" } else { end };
            let title = i["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Subagent");
            let mut r = json!({"title": title, "kind": "subagent", "state": state, "doing": "", "key": call});
            for (k, v) in sub_info(st, thread, false, "", i, host, now) { r[k] = v; }
            rows.push(r);
        }
    }
    if rows.is_empty() { return Value::Null }
    let word = if live > 0 { format!("{live} at work") } else if let Some(m) = mission.as_ref().filter(|m| m.state != missions::State::Done) { format!("mission {}", mission_word(m)) } else { format!("{} done", rows.iter().filter(|r| r["state"] != "note").count()) };
    let mut out = json!({"busy": if live > 0 { format!("{live} at work") } else { String::new() }, "word": word, "live": live, "rows": rows});
    // a mission that waits for the person (paused, or its plan not yet approved): the panel stays open though nothing is at work (`hold`)
    if mission.as_ref().is_some_and(|m| matches!(m.state, missions::State::Paused | missions::State::Awaiting)) { out["hold"] = json!(true); }
    out
}
/// Subs.view.window: how many entries of the subagent log one subagent's view reads (newest first); Subs.view.shown: the entries it sends, newest kept.
pub const VIEW_WINDOW: usize = 4000;
pub const VIEW_SHOWN: usize = 300;
const VIEW_RESULT: usize = 1500;
fn clip(t: &str, n: usize) -> String { let t = t.trim(); if t.chars().count() > n { format!("{}…", t.chars().take(n).collect::<String>()) } else { t.to_string() } }
/// A fold's or a timeline's row that opens a subagent: the call that started it (an Agent or Task tool call's id), "" for any other tool.
/// (agents/lines.rs `is_sub_tool` says the same: this file is also built without the agents, by screen-audit)
pub fn sub_key<'a>(akind: &str, id: &'a str) -> &'a str { if akind == "Agent" || akind == "Task" { id } else { "" } }
/// Subs.view: one subagent's own timeline, what a fold's Agent row or a Subagents panel row opens. `rows` are the thread's subagent log newest first,
/// `(act, call, kind, text, at)` (lines.rs's Sub.about, Sub.blocks, Sub.results, Sub.reply, Bg.mark and Bg.outcome write them); `log` is `subs_at`'s.
/// `{key, thread, title, state, live, meta, took, where, model, ask, outcome, more, entries}`: its head as its panel row says it, and its steps as data/1
/// entries, oldest first: what it was asked (`user`), what it said (`assistant`), each tool call with its result (`tool`: `running` until the result
/// lands while it is at work, `failed` for an error result, the result's text in `tool.result`), what it reported and how it ended (`note`). Times in ms.
/// Null when the log has nothing of `key`.
pub fn sub_view(st: &State, thread: &str, key: &str, rows: &[(String, String, String, String, u64)], log: &Value, now: u64) -> Value {
    let mine: Vec<&(String, String, String, String, u64)> = rows.iter().rev().filter(|r| r.1 == key).collect();
    if key.is_empty() || mine.is_empty() { return Value::Null }
    let info = sub_log(&rows.iter().filter(|r| r.1 == key).map(|r| (r.1.clone(), r.2.clone(), r.3.clone(), r.4)).collect::<Vec<_>>())[key].clone();
    // its row in the panel (at work, ended, or the turn's foreground one) says the head; one the panel no longer lists is told from its log alone
    let panel = subs_at(st, thread, log, now); let row = panel["rows"].as_array().and_then(|a| a.iter().find(|r| r["key"] == key)).cloned();
    let host = log["host"].as_str().unwrap_or("");
    let head = match &row { Some(r) => r.clone(), None => { let end = info["end"].as_str().filter(|e| !e.is_empty()).unwrap_or("ended"); let mut r = json!({"title": info["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Subagent"), "state": end});
        for (k, v) in sub_info(st, thread, false, "", &info, host, now) { r[k] = v; } r } };
    let state = head["state"].as_str().unwrap_or("").to_string(); let live = state == "working";
    let ms = |at: u64| at.saturating_mul(1000);
    let mut out: Vec<Value> = vec![]; let mut said = String::new(); let mut ended: Option<Value> = None;
    for (act, _, kind, text, at) in mine {
        match kind.as_str() {
            k if k.starts_with("start") => {}
            "about" => { let a: Value = serde_json::from_str(text).unwrap_or(Value::Null); let p = a["prompt"].as_str().unwrap_or("").trim();
                if !p.is_empty() { out.push(json!({"id": act, "kind": "user", "text": p, "at": ms(*at)})) } }
            "say" => { said = text.trim().to_string(); out.push(json!({"id": act, "kind": "assistant", "text": text, "at": ms(*at)})) }
            "result" => { let a: Value = serde_json::from_str(text).unwrap_or(Value::Null); let call = format!("{key}/{}", a["use"].as_str().unwrap_or(""));
                if let Some(e) = out.iter_mut().rev().find(|e| e["id"] == call.as_str() && e["kind"] == "tool") {
                    e["tool"]["state"] = json!(if a["error"] == true { "failed" } else { "done" }); e["tool"]["result"] = json!(clip(a["text"].as_str().unwrap_or(""), VIEW_RESULT)); } }
            "reply" | "outcome" => { let a: Value = serde_json::from_str(text).unwrap_or(Value::Null); let t = if kind == "reply" { a["text"].as_str() } else { a["summary"].as_str() }.unwrap_or("").trim().to_string();
                // the answer it gave as its last words is said once
                if !t.is_empty() && t != said { out.push(json!({"id": act, "kind": "note", "label": "reported", "tone": "info", "text": t, "at": ms(*at)})) } }
            "end" => { let w = text.trim(); ended = Some(json!({"id": act, "kind": "note", "label": "ended", "tone": if w == "completed" || w.is_empty() { "info" } else { "error" }, "text": if w.is_empty() { "completed" } else { w }, "at": ms(*at)})) }
            k => { let name = super::thread::shown_name(k);
                out.push(json!({"id": act, "kind": "tool", "text": text, "at": ms(*at), "tool": {"name": name, "summary": if text == k { String::new() } else { clip(text, 200) }, "state": if live { "running" } else { "done" }}})) }
        }
    }
    // how it ended closes its timeline, after what it reported
    out.extend(ended);
    // a call still without its result once a later step came was answered (its result is outside what the log keeps): only the newest may run
    let last_tool = out.iter().rposition(|e| e["kind"] == "tool");
    for (i, e) in out.iter_mut().enumerate() { if e["kind"] == "tool" && e["tool"]["state"] == "running" && Some(i) != last_tool { e["tool"]["state"] = json!("done") } }
    let more = out.len().saturating_sub(VIEW_SHOWN); let entries: Vec<Value> = out.into_iter().skip(more).collect();
    let d = &head["detail"];
    json!({"key": key, "thread": thread, "title": head["title"], "state": state, "live": live, "meta": head["meta"].as_str().unwrap_or(""), "took": head["took"].as_str().unwrap_or(""),
        "where": d["where"].as_str().unwrap_or(""), "model": d["model"].as_str().unwrap_or(""), "ask": d["ask"].as_str().unwrap_or(""), "outcome": d["outcome"].as_str().unwrap_or(""),
        "act": head.get("act").cloned().unwrap_or(Value::Null), "value": head.get("value").cloned().unwrap_or(Value::Null), "label": head.get("label").cloned().unwrap_or(Value::Null),
        "more": more, "entries": entries})
}
/// Plane.lock.row for the clients: every lock with a holder or a queue, its holder's title, how long held, who waits. Clients draw these as they come.
pub fn locks(st: &State, now: u64, title: impl Fn(&str) -> String) -> Vec<Value> {
    bg::lines(set(st, "locks.names".into())).iter().filter_map(|name| {
        let l = Lock::read(set(st, format!("lock.{name}"))); if l.idle() { return None }
        let h = l.holder.clone().unwrap_or_default();
        let who = if h.thread.is_empty() { h.note.clone() } else { title(&h.thread) };
        let held = if let Some(o) = &l.outside { format!("held outside Backplane by pid {}", o["pid"]) } else if l.ready { format!("{who} · {}", age(now, h.since)) } else { format!("{who} · starting") };
        Some(json!({"name": name, "holder": who, "thread": h.thread, "line": held, "waiting": l.waiters.len()}))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn st(kv: &[(&str, &str)]) -> State { let mut s = State::new(); for (k, v) in kv { s.settings.insert(k.to_string(), v.to_string()); } s }
    #[test] fn a_todo_list_counts_its_done_steps_names_the_one_in_progress_and_hides_while_empty_or_hidden() {
        let list = r#"[{"id":"1","text":"Survey","form":"Surveying","status":"completed"},{"id":"2","text":"Route","form":"Routing","status":"in_progress"},{"id":"3","text":"DRC","form":"","status":"weird"}]"#;
        let v = todos(&st(&[("todos.t1", list), ("todos.visible.t1", "1")]), "t1");
        assert_eq!((v["count"].as_str(), v["head"].as_str(), v["now"].as_str()), (Some("1/3"), Some("To-do 1/3"), Some("Routing")));
        assert_eq!(v["rows"][2]["status"], "pending", "an unknown status is pending");
        assert!(todos(&st(&[("todos.t1", list), ("todos.visible.t1", "0")]), "t1").is_null());
        assert!(todos(&st(&[]), "t1").is_null() && todos(&st(&[("todos.t1", "[]")]), "t1").is_null());
    }
    #[test] fn background_work_counts_who_is_at_work_and_says_how_the_rest_ended() {
        let rows = format!("a1\tReading footprint 3\tc1\tSurvey the footprints\tsubagent\n{}\tc2\tnpm run watch\tshell", bg::line("b1", &format!("{}completed", bg::ENDED)));
        let v = subs(&st(&[("bg.t1", &rows)]), "t1");
        assert_eq!((v["busy"].as_str(), v["live"].as_u64()), (Some("1 at work"), Some(1)));
        assert_eq!((v["rows"][0]["title"].as_str(), v["rows"][0]["state"].as_str(), v["rows"][0]["doing"].as_str()), (Some("Survey the footprints"), Some("working"), Some("Reading footprint 3")));
        assert_eq!((v["rows"][1]["state"].as_str(), v["rows"][1]["kind"].as_str()), (Some("completed"), Some("shell")));
        let done = subs(&st(&[("bg.t1", &bg::line("b1", &format!("{}completed", bg::ENDED)))]), "t1"); assert_eq!((done["busy"].as_str(), done["word"].as_str()), (Some(""), Some("1 done")));
        assert!(subs(&st(&[]), "t1").is_null());
    }
    // 11-02: a subagent's row says which harness and type, its model, steps, tokens and how long; its drill-down where it runs, what it was asked, its newest steps
    #[test] fn a_subagents_row_says_what_it_is_where_it_runs_and_what_it_did() {
        let r = |c: &str, k: &str, t: &str, at: u64| (c.to_string(), k.to_string(), t.to_string(), at);
        let mut log = vec![r("c1", "about", r#"{"type":"Explore","model":"","prompt":"Find every footprint without a 3D model."}"#, 100), r("c1", "start:subagent", "Survey", 100)];
        for i in 0..8 { log.push(r("c1", if i == 7 { "say" } else { "Read" }, &format!("/p/f{i}.kicad_mod\nmore"), 110 + i)); }
        log.reverse(); // newest first, as the log is read
        let calls = sub_log(&log);
        assert_eq!((calls["c1"]["steps"].as_u64(), calls["c1"]["since"].as_u64(), calls["c1"]["type"].as_str()), (Some(8), Some(100), Some("Explore")));
        let shown = calls["c1"]["shown"].as_array().unwrap(); assert_eq!(shown.len(), 6); assert_eq!((shown[5]["kind"].as_str(), shown[5]["text"].as_str()), (Some("Said"), Some("/p/f7.kicad_mod")));
        let mut s = st(&[("bg.t1", "a1\tReading footprint 3\tc1\tSurvey the footprints\tsubagent\t18234")]);
        { let t = s.threads.entry("t1".into()).or_insert_with(crate::state::Thread::blank); t.provider = "claude".into(); t.model = "claude-opus-4-6".into(); t.branch = "bp/fix".into(); }
        let v = subs_at(&s, "t1", &json!({"host": "desk", "calls": calls}), 400);
        let row = &v["rows"][0];
        assert_eq!((row["key"].as_str(), row["title"].as_str(), row["doing"].as_str()), (Some("c1"), Some("Survey the footprints"), Some("Reading footprint 3")));
        assert_eq!(row["meta"], "Claude Code · Explore · Opus 4.6 · 8 steps · 18.2k tokens");
        assert_eq!((row["took"].as_str(), row["last"].as_str()), (Some("5m"), Some("Said /p/f7.kicad_mod")));
        assert_eq!((row["act"].as_str(), row["value"].as_str(), row["label"].as_str()), (Some("task-stop"), Some("a1"), Some("Stop")), "a subagent at work can be stopped alone");
        assert_eq!(row["detail"]["where"], "Claude Code subagent (Explore) inside this thread's agent, on desk, worktree bp/fix");
        assert_eq!((row["detail"]["ask"].as_str(), row["detail"]["more"].as_u64()), (Some("Find every footprint without a 3D model."), Some(2)));
        assert!(subs(&s, "t1")["rows"][0].get("detail").is_none(), "without its log a row is as before");
        // its turn over, its line gone (Bg.settle): it stays listed for a day with how it ended and what it reported; then it is gone
        let mut log2 = vec![r("c1", "outcome", r#"{"summary":"Two footprints lack models: TUBE, XFMR.","usage":{"total_tokens":20500}}"#, 130), r("c1", "end", "completed", 130)]; log2.extend(log.clone());
        let calls2 = sub_log(&log2); s.settings.insert("bg.t1".into(), String::new());
        let v = subs_at(&s, "t1", &json!({"host": "desk", "calls": calls2}), 400);
        assert_eq!((v["word"].as_str(), v["live"].as_u64(), v["rows"][0]["state"].as_str(), v["rows"][0]["took"].as_str()), (Some("1 done"), Some(0), Some("completed"), Some("30s")));
        assert_eq!((v["rows"][0]["title"].as_str(), v["rows"][0]["detail"]["outcome"].as_str()), (Some("Survey"), Some("Two footprints lack models: TUBE, XFMR.")));
        assert!(subs_at(&s, "t1", &json!({"host": "desk", "calls": calls2}), 130 + 86400).is_null(), "a day later it is gone");
    }
    // lane 2: a subagent opened from its fold row or panel row shows its own steps, live while it works and whole after it ends
    #[test] fn a_subagents_view_is_its_own_timeline_with_results_live_and_ended() {
        let r = |a: &str, c: &str, k: &str, t: &str, at: u64| (a.to_string(), c.to_string(), k.to_string(), t.to_string(), at);
        let mut log = vec![r("c1/about", "c1", "about", r#"{"type":"Explore","model":"haiku","prompt":"Find the footprints.","description":"Survey"}"#, 100), r("c1", "c1", "start:subagent", "Survey", 100),
            r("c1/st1", "c1", "Bash", "ls boards", 101), r("c1/st1/result", "c1", "result", r#"{"use":"st1","text":"main.kicad_pcb","error":false}"#, 102),
            r("c1/m1:0", "c1", "say", "One board.", 103), r("c1/st2", "c1", "Read", "main.kicad_pcb", 104),
            r("c2/about", "c2", "about", r#"{"prompt":"Other."}"#, 100), r("c2/x", "c2", "Bash", "other", 101)];
        log.reverse();
        let mut s = st(&[("bg.t1", "a1\tReading main\tc1\tSurvey\tsubagent\t900")]);
        { let t = s.threads.entry("t1".into()).or_insert_with(crate::state::Thread::blank); t.provider = "claude".into(); t.model = "claude-opus-4-6".into(); }
        let calls = |l: &[(String, String, String, String, u64)]| sub_log(&l.iter().map(|r| (r.1.clone(), r.2.clone(), r.3.clone(), r.4)).collect::<Vec<_>>());
        let v = sub_view(&s, "t1", "c1", &log, &json!({"host": "desk", "calls": calls(&log)}), 110);
        assert_eq!((v["title"].as_str(), v["state"].as_str(), v["live"].as_bool(), v["ask"].as_str()), (Some("Survey"), Some("working"), Some(true), Some("Find the footprints.")));
        assert_eq!((v["act"].as_str(), v["value"].as_str()), (Some("task-stop"), Some("a1")), "Stop, as its panel row has it");
        let kinds: Vec<&str> = v["entries"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["user", "tool", "assistant", "tool"], "only c1's steps, oldest first, the result folded into its call");
        let e = &v["entries"];
        assert_eq!((e[1]["tool"]["name"].as_str(), e[1]["tool"]["state"].as_str(), e[1]["tool"]["result"].as_str(), e[1]["at"].as_u64()), (Some("Bash"), Some("done"), Some("main.kicad_pcb"), Some(101000)));
        assert_eq!(e[3]["tool"]["state"], "running", "its newest call runs while it works");
        assert!(sub_view(&s, "t1", "nope", &log, &Value::Null, 110).is_null());
        // ended: its line gone, an end and what it reported; nothing runs any more
        let mut log2 = vec![r("c1/outcome", "c1", "outcome", r#"{"summary":"Two lack models.","usage":{"total_tokens":2000}}"#, 120), r("c1/end", "c1", "end", "completed", 120)]; log2.extend(log.clone());
        s.settings.insert("bg.t1".into(), String::new());
        let v = sub_view(&s, "t1", "c1", &log2, &json!({"host": "desk", "calls": calls(&log2)}), 130);
        assert_eq!((v["state"].as_str(), v["live"].as_bool(), v["outcome"].as_str()), (Some("completed"), Some(false), Some("Two lack models.")));
        let n = v["entries"].as_array().unwrap(); assert_eq!(n[3]["tool"]["state"], "done");
        assert_eq!((n[4]["label"].as_str(), n[4]["text"].as_str(), n[5]["label"].as_str()), (Some("reported"), Some("Two lack models."), Some("ended")));
    }
    #[test] fn a_foreground_subagent_works_while_its_turn_runs_and_ends_with_its_answer() {
        let r = |c: &str, k: &str, t: &str, at: u64| (c.to_string(), k.to_string(), t.to_string(), at);
        let log = vec![r("f1", "Grep", "TODO", 101), r("f1", "about", r#"{"type":"Explore","model":"","prompt":"Look.","description":"Look around"}"#, 100)];
        let mut s = st(&[]); { let t = s.threads.entry("t1".into()).or_insert_with(crate::state::Thread::blank); t.turn = crate::state::Turn::Running; }
        let v = subs_at(&s, "t1", &json!({"host": "", "calls": sub_log(&log)}), 130);
        assert_eq!((v["live"].as_u64(), v["rows"][0]["title"].as_str(), v["rows"][0]["state"].as_str(), v["rows"][0]["key"].as_str()), (Some(1), Some("Look around"), Some("working"), Some("f1")));
        let mut log2 = vec![r("f1", "reply", r#"{"text":"Nothing left.","error":false}"#, 140)]; log2.extend(log);
        s.threads.get_mut("t1").unwrap().turn = crate::state::Turn::Completed;
        let v = subs_at(&s, "t1", &json!({"host": "", "calls": sub_log(&log2)}), 150);
        assert_eq!((v["live"].as_u64(), v["rows"][0]["state"].as_str(), v["rows"][0]["detail"]["outcome"].as_str()), (Some(0), Some("completed"), Some("Nothing left.")));
        assert_eq!((sub_key("Agent", "x1"), sub_key("Task", "x2"), sub_key("Bash", "x3")), ("x1", "x2", ""));
    }
    #[test] fn a_waiter_reads_who_holds_by_name() {
        let lock = |h: &str| format!(r#"{{"holder":{h},"waiters":[{{"id":"t2","kind":"thread","thread":"t2","note":"","since":1,"lease":0}}],"ready":true}}"#);
        let mut s = st(&[("locks.names", "a"), ("lock.a", &lock(r#"{"id":"t1","kind":"thread","thread":"t1","note":"","since":1,"lease":0}"#))]);
        s.threads.entry("t1".into()).or_insert_with(crate::state::Thread::blank).title = "Board work".into();
        assert_eq!(subs(&s, "t2")["rows"][0]["doing"], "position 1 · held by Board work");
        s.settings.insert("lock.a".into(), lock(r#"{"id":"w-1","kind":"work","thread":"t1","note":"","since":1,"lease":0}"#)); assert_eq!(subs(&s, "t2")["rows"][0]["doing"], "position 1 · held by a job in Board work");
        s.settings.insert("lock.a".into(), lock(r#"{"id":"pid:9","kind":"client","thread":"","note":"render","since":1,"lease":0}"#)); assert_eq!(subs(&s, "t2")["rows"][0]["doing"], "position 1 · held by render");
    }
    // a mission is read in its orchestrator's thread: the mission in a line, each milestone, and the tasks of the milestone at work, each once
    #[test] fn a_mission_is_listed_in_its_orchestrators_thread_with_its_milestones_and_tasks() {
        use crate::missions::{Milestone, State as Ms, Task, TaskState as Ts};
        let mut s = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Orchestrator","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"s1: Power","at":2}"#, r#"{"$":"ThreadCreated","id":"t3","project":"p1","title":"s2: MCU","at":2}"#, r#"{"$":"ThreadCreated","id":"t4","project":"p1","title":"Validate M1","at":2}"#,
            r#"{"$":"TaskDelegated","task":"k1","parent":"t1","child":"t2","depth":1,"provider":"codex","model":"","at":2}"#, r#"{"$":"TaskStateSet","task":"k1","state":"done","summary":"drew it","at":3}"#,
            r#"{"$":"TaskDelegated","task":"k2","parent":"t1","child":"t3","depth":1,"provider":"codex","model":"","at":3}"#, r#"{"$":"TaskStateSet","task":"k2","state":"running","summary":"","at":3}"#] { s.apply_line(l); }
        let task = |id: &str, title: &str, state: Ts, thread: &str, needs: &[&str]| Task { id: id.into(), role: "schematic".into(), title: title.into(), prompt: "p".into(), state, thread: thread.into(), needs: needs.iter().map(|n| n.to_string()).collect(), ..Default::default() };
        let mut m = Mission { id: "mi1".into(), brief: "A small sensor board.\nFor a customer.".into(), thread: "t1".into(), state: Ms::Running, budget_nano: 50_000_000_000, ..Default::default() };
        m.milestones = vec![Milestone { id: "M1".into(), title: "Schematic".into(), gates: vec!["erc_zero".into(), "validator".into()], tasks: vec![task("s1", "Power", Ts::Done, "t2", &[]), task("s2", "MCU", Ts::Running, "t3", &[]), task("s3", "", Ts::Pending, "", &["s2"])], ..Default::default() },
            Milestone { id: "M2".into(), gates: vec!["drc_zero".into()], tasks: vec![task("l1", "Outline", Ts::Pending, "", &["s3"])], ..Default::default() }];
        m.milestones[0].tasks[0].spent_nano = 1_250_000_000;
        fn put(s: &mut State, m: &Mission) { s.settings.insert("mission.mi1".into(), serde_json::to_string(m).unwrap()); }
        fn read(v: &Value) -> Vec<String> { v["rows"].as_array().unwrap().iter().map(|r| format!("{} | {} | {} | {}", r["title"].as_str().unwrap(), r["kind"].as_str().unwrap(), r["state"].as_str().unwrap(), r["doing"].as_str().unwrap())).collect() }
        s.settings.insert("mission.of.t1".into(), "mi1".into()); s.settings.insert("mission.of.t3".into(), "mi1".into()); put(&mut s, &m);
        s.settings.insert("liveness.t3".into(), r#"{"last":1000,"reason":"mcp__backplane__kicad_edit: /p/a.kicad_sch"}"#.into());
        let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(read(&v), ["Mission: A small sensor board. | mission | working | M1 Schematic \u{b7} 1 of 4 tasks done \u{b7} $1.25 of $50.00", "M1 Schematic | milestone | in progress | ", "s1: Power | schematic | done | ",
            "s2: MCU | schematic | working | mcp__backplane__kicad_edit: /p/a.kicad_sch", "s3: schematic | schematic | waiting | after s2", "M2 | milestone | waiting | "], "the task at work is listed once, by the mission");
        let r = &v["rows"]; assert_eq!((v["live"].as_u64(), v["word"].as_str(), r[3]["act"].as_str(), r[3]["value"].as_str(), r[3]["took"].as_str(), r[2]["value"].as_str(), r[4]["act"].as_str()), (Some(1), Some("1 at work"), Some("open-thread"), Some("t3"), Some("active 12s ago"), Some("t2"), None));
        assert!(subs_at(&s, "t3", &Value::Null, 1012).is_null(), "a task's own thread lists no mission");
        // its tasks done, the milestone is with its validator, after a failed first validation
        s.apply_line(r#"{"$":"TaskStateSet","task":"k2","state":"done","summary":"","at":4}"#);
        for t in m.milestones[0].tasks.iter_mut() { t.state = Ts::Done } m.milestones[0].validator = "t4".into(); m.milestones[0].round = 1; m.milestones[0].failed = vec!["erc_zero".into()]; put(&mut s, &m);
        let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(read(&v)[1], "M1 Schematic | milestone | validating | fix round 1 of 3: erc_zero"); assert_eq!(read(&v)[5], "Validate M1 | validator | working | ");
        assert_eq!((v["live"].as_u64(), v["rows"][5]["value"].as_str()), (Some(1), Some("t4")));
        // paused: the head says why, and the panel's word is the mission's
        m.state = Ms::Paused; m.why = "the validator of milestone M1 ended without a verdict".into(); m.milestones[0].validator.clear(); put(&mut s, &m);
        let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(read(&v)[0], "Mission: A small sensor board. | mission | paused | paused: the validator of milestone M1 ended without a verdict"); assert_eq!((v["live"].as_u64(), v["word"].as_str(), v["busy"].as_str()), (Some(0), Some("mission paused"), Some("")));
        // waiting for the person, then done
        m.state = Ms::Awaiting; m.why.clear(); put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(read(&v), ["Mission: A small sensor board. | mission | waiting for approval | waiting for approval: 2 milestones, 4 tasks", "M1 Schematic | milestone | waiting | ", "M2 | milestone | waiting | "]);
        m.state = Ms::Done; for x in m.milestones.iter_mut() { x.passed = true } m.at = 2; put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(read(&v), ["Mission: A small sensor board. | mission | done | done: 2 milestones passed \u{b7} $1.25 of $50.00", "M1 Schematic | milestone | passed | ", "M2 | milestone | passed | "]); assert_eq!(v["word"], "3 done");
    }
    #[test] fn a_missions_rows_carry_the_persons_controls() {
        use crate::missions::{Milestone, State as Ms, Tally, Task, TaskState as Ts, BUDGET_WHY};
        let mut s = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Orchestrator","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"w1: Power","at":2}"#, r#"{"$":"ThreadCreated","id":"t3","project":"p1","title":"w2: MCU","at":2}"#] { s.apply_line(l); }
        let task = |id: &str, state: Ts, thread: &str| Task { id: id.into(), role: "worker".into(), prompt: "p".into(), state, thread: thread.into(), ..Default::default() };
        let mut m = Mission { id: "mi1".into(), brief: "A small board.".into(), thread: "t1".into(), state: Ms::Running, budget_nano: 50_000_000_000, ..Default::default() };
        m.milestones = vec![Milestone { id: "M1".into(), gates: vec!["validator".into()], tasks: vec![task("w1", Ts::Running, "t2"), task("w2", Ts::Running, "t3"), task("w3", Ts::Pending, "")], ..Default::default() }, Milestone { id: "M2".into(), gates: vec!["validator".into()], ..Default::default() }];
        fn put(s: &mut State, m: &Mission) { s.settings.insert("mission.mi1".into(), serde_json::to_string(m).unwrap()); }
        fn read(s: &State) -> Vec<String> { subs_at(s, "t1", &Value::Null, 1012)["rows"].as_array().unwrap().iter().map(|r| format!("{} | {} | {} | {}", r["title"].as_str().unwrap(), r["kind"].as_str().unwrap(), r["state"].as_str().unwrap(), r["doing"].as_str().unwrap())).collect() }
        let button = |r: &Value| (r["act"].as_str().unwrap_or("").to_string(), r["value"].as_str().unwrap_or("").to_string(), r["label"].as_str().unwrap_or("").to_string());
        let b = |a: &str, v: &str, l: &str| (a.to_string(), v.to_string(), l.to_string());
        s.settings.insert("mission.of.t1".into(), "mi1".into()); s.settings.insert("mission.spend.mi1".into(), serde_json::to_string(&Tally::default()).unwrap()); put(&mut s, &m);
        // running: Pause on the head, nothing to stop yet, each task opens its thread, and the panel is not held open
        let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(button(&v["rows"][0]), b("mission-pause", "mi1", "Pause")); assert!(v["hold"].is_null() && !v["rows"].as_array().unwrap().iter().any(|r| r["act"] == "mission-stop"));
        assert_eq!(button(&v["rows"][4]), b("open-thread", "t2", "Open")); assert!(v["rows"][4]["open"].is_null());
        // the person paused it: Resume on the head, then the row that stops it for good, before the spend and the milestones; held open
        m.pause_by("paused by you", true).unwrap(); put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(read(&s)[..4], ["Mission: A small board. | mission | paused | paused by you", "Stop this mission for good | mission | note | nothing more of it runs, and its threads at work are stopped",
            "Spend by role | spend | note | no thread has run yet", "Left | spend | note | budget $50.00"]);
        assert_eq!(button(&v["rows"][0]), b("mission-resume", "mi1", "Resume")); assert_eq!(button(&v["rows"][1]), b("mission-stop", "mi1", "Stop"));
        assert_eq!((v["hold"].as_bool(), v["word"].as_str(), v["live"].as_u64()), (Some(true), Some("2 at work"), Some(2)), "what was at work still ends");
        // a failed task carries Retry, and its title still opens its thread; the others are as they were
        m.resume().unwrap(); m.ended("w1", false, 1_000_000_000).unwrap(); m.pause("task w1 failed").unwrap(); put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(read(&s)[0], "Mission: A small board. | mission | paused | paused: task w1 failed"); assert_eq!(button(&v["rows"][0]), b("mission-resume", "mi1", "Resume"));
        assert_eq!(read(&s)[5], "w1: Power | worker | failed | "); assert_eq!((button(&v["rows"][5]), v["rows"][5]["open"].as_str()), (b("mission-retry", "w1", "Retry"), Some("t2")));
        assert_eq!((button(&v["rows"][6]), v["rows"][6]["open"].as_str()), (b("open-thread", "t3", "Open"), None)); assert_eq!(button(&v["rows"][7]), b("", "", ""));
        // a task whose thread stopped without ending, the mission paused over it: Retry gives that run up
        m.resume().unwrap(); m.retry("w1").unwrap(); m.pause(&crate::missions::brief::idle_why("w2")).unwrap(); put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!((read(&s)[6].as_str(), button(&v["rows"][6]), v["rows"][6]["open"].as_str()), ("w2: MCU | worker | working | ", b("mission-retry", "w2", "Retry"), Some("t3")));
        assert_eq!(button(&v["rows"][5]), b("", "", ""), "the task that waits to run again has no thread yet");
        // the budget is spent: the head names the new budget and its button carries it in whole dollars; more was spent than the budget, and the figure covers it
        m.resume().unwrap(); m.ended("w2", true, 60_000_000_000).unwrap(); m.pause(BUDGET_WHY).unwrap(); put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(read(&s)[0], "Mission: A small board. | mission | paused | paused: the mission's budget is spent \u{b7} Raise budget sets it to $92.00"); assert_eq!(button(&v["rows"][0]), b("mission-budget", "92", "Raise budget"));
        assert_eq!(button(&v["rows"][1]), b("mission-stop", "mi1", "Stop")); assert_eq!(v["hold"], true);
        // stopped for good: no button anywhere, what was not passed is marked, the spend stays, and the panel's word says it
        m.stop().unwrap(); put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(read(&s), ["Mission: A small board. | mission | stopped | stopped by you \u{b7} $61.00 of $50.00", "Spend by role | spend | note | no thread has run yet", "Left | spend | note | budget $0.00",
            "M1 | milestone | stopped | ", "M2 | milestone | stopped | "]);
        assert!(v["rows"].as_array().unwrap().iter().all(|r| r["act"].is_null()) && v["hold"].is_null()); assert_eq!((v["word"].as_str(), v["live"].as_u64()), (Some("mission stopped"), Some(0)));
        // a plan that waits for approval or is being scoped offers Abandon on its head row (so an unapproved mission never traps its thread)
        m.state = Ms::Awaiting; put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert!(v["hold"] == true && button(&v["rows"][0]) == b("mission-abandon", "mi1", "Abandon") && v["rows"].as_array().unwrap()[1..].iter().all(|r| r["act"].is_null()));
        m.state = Ms::Scoping; put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!(button(&v["rows"][0]), b("mission-abandon", "mi1", "Abandon"));
        m.state = Ms::Done; put(&mut s, &m); assert!(subs_at(&s, "t1", &Value::Null, 1012)["hold"].is_null());
    }
    // what a mission spent by role and what is left: two rows after the head, from what the hub last read; none before it has read anything
    #[test] fn a_mission_lists_spend_and_what_is_left() {
        use crate::missions::{Milestone, Row, State as Ms, Tally, Task, TaskState as Ts};
        let mut s = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Orchestrator","at":1}"#] { s.apply_line(l); }
        let mut m = Mission { id: "mi1".into(), brief: "A small board.".into(), thread: "t1".into(), state: Ms::Running, budget_nano: 50_000_000_000, seen_nano: 1_250_000_000, ..Default::default() };
        m.milestones = vec![Milestone { id: "M1".into(), gates: vec!["validator".into()], tasks: vec![Task { id: "s1".into(), role: "schematic".into(), prompt: "p".into(), state: Ts::Done, ..Default::default() }], ..Default::default() }];
        fn put(s: &mut State, m: &Mission) { s.settings.insert("mission.mi1".into(), serde_json::to_string(m).unwrap()); }
        fn read(s: &State) -> Vec<String> { subs_at(s, "t1", &Value::Null, 1012)["rows"].as_array().unwrap().iter().map(|r| format!("{} | {} | {} | {}", r["title"].as_str().unwrap(), r["kind"].as_str().unwrap(), r["state"].as_str().unwrap(), r["doing"].as_str().unwrap())).collect() }
        s.settings.insert("mission.of.t1".into(), "mi1".into()); put(&mut s, &m);
        // nothing read yet: the mission's rows are as they always were, and the head has what the mission knows it spent
        assert_eq!(read(&s), ["Mission: A small board. | mission | working | M1 \u{b7} 1 of 1 tasks done \u{b7} $1.25 of $50.00", "M1 | milestone | in progress | ", "s1: schematic | schematic | done | "]);
        // read: who spent what (a role with turns its provider gave no price for is marked, never shown as free), then what is left
        let row = |nano: u64, unpriced: bool| Row { nano, tokens: 10, turns: 1, threads: 1, unpriced };
        let mut t = Tally { total_nano: 1_250_000_000, ..Default::default() };
        for (k, r) in [("schematic", row(800_000_000, false)), ("layout", row(300_000_000, true)), ("validator", row(100_000_000, false)), ("orchestrator", row(50_000_000, false))] { t.by_role.insert(k.into(), r); }
        s.settings.insert("mission.spend.mi1".into(), serde_json::to_string(&t).unwrap());
        s.settings.insert("mission.left.mi1".into(), r#"[{"provider":"claude","label":"Default account","remainingPercent":62.4,"held":false,"heldUntil":0,"windows":[]},{"provider":"codex","label":"Default account","remainingPercent":null,"held":false,"heldUntil":0,"windows":[]}]"#.into());
        let rows = read(&s);
        assert_eq!(rows[..3], ["Mission: A small board. | mission | working | M1 \u{b7} 1 of 1 tasks done \u{b7} $1.25 of $50.00",
            "Spend by role | spend | note | layout $0.30+ \u{b7} schematic $0.80 \u{b7} validator $0.10 \u{b7} orchestrator $0.05", "Left | spend | note | budget $48.75 \u{b7} claude 62% \u{b7} codex not reported"]);
        assert_eq!(rows[3..], ["M1 | milestone | in progress | ", "s1: schematic | schematic | done | "], "the mission's own rows follow, unchanged");
        let v = subs_at(&s, "t1", &Value::Null, 1012); assert!(v["rows"][1]["act"].is_null() && v["rows"][2]["act"].is_null() && v["live"] == 0, "a note opens nothing and is not at work");
        // no reading of the accounts: the budget alone; no budget: said so
        s.settings.remove("mission.left.mi1"); assert_eq!(read(&s)[2], "Left | spend | note | budget $48.75");
        m.budget_nano = 0; put(&mut s, &m); assert_eq!(read(&s)[2], "Left | spend | note | no budget cap");
        // done: the notes are not counted as work that ended; while it waits for approval or is scoped again it has no such rows
        m.state = Ms::Done; m.milestones[0].passed = true; m.at = 1; put(&mut s, &m); let v = subs_at(&s, "t1", &Value::Null, 1012);
        assert_eq!((v["rows"].as_array().unwrap().len(), v["word"].as_str()), (4, Some("2 done")));
        m.state = Ms::Scoping; put(&mut s, &m); assert_eq!(read(&s).len(), 1, "a mission that is being scoped is one line");
        // a snapshot that cannot be read is no rows, not a broken panel
        m.state = Ms::Running; m.at = 0; m.milestones[0].passed = false; put(&mut s, &m); s.settings.insert("mission.spend.mi1".into(), "not json".into()); assert_eq!(read(&s).len(), 3);
    }
    #[test] fn a_mission_lists_spend_by_harness_when_present() {
        use crate::missions::{Milestone, Row, State as Ms, Tally, Task, TaskState as Ts};
        let mut s = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Orchestrator","at":1}"#] { s.apply_line(l); }
        let mut m = Mission { id: "mi1".into(), brief: "A small board.".into(), thread: "t1".into(), state: Ms::Running, budget_nano: 50_000_000_000, seen_nano: 1_100_000_000, ..Default::default() };
        m.milestones = vec![Milestone { id: "M1".into(), gates: vec!["validator".into()], tasks: vec![Task { id: "s1".into(), role: "schematic".into(), prompt: "p".into(), state: Ts::Done, ..Default::default() }], ..Default::default() }];
        s.settings.insert("mission.of.t1".into(), "mi1".into());
        s.settings.insert("mission.mi1".into(), serde_json::to_string(&m).unwrap());
        let row = |nano: u64, unpriced: bool| Row { nano, tokens: 10, turns: 1, threads: 1, unpriced };
        let mut t = Tally { total_nano: 1_100_000_000, ..Default::default() };
        t.by_role.insert("schematic".into(), row(800_000_000, false));
        t.by_role.insert("layout".into(), row(300_000_000, true));
        t.by_harness.insert("claude".into(), row(800_000_000, false));
        t.by_harness.insert("codex".into(), row(300_000_000, true));
        s.settings.insert("mission.spend.mi1".into(), serde_json::to_string(&t).unwrap());
        let rows: Vec<String> = subs_at(&s, "t1", &Value::Null, 1012)["rows"].as_array().unwrap().iter().map(|r| format!("{} | {} | {} | {}", r["title"].as_str().unwrap(), r["kind"].as_str().unwrap(), r["state"].as_str().unwrap(), r["doing"].as_str().unwrap())).collect();
        assert_eq!(rows[1], "Spend by role | spend | note | layout $0.30+ \u{b7} schematic $0.80");
        assert_eq!(rows[2], "Spend by harness | spend | note | Claude Code $0.80 \u{b7} Codex CLI $0.30+");
        assert_eq!(rows[3], "Left | spend | note | budget $48.90");
    }
    // a milestone planned in rounds: its row says the round, only that round's tasks are listed, and between two rounds it says who acts
    #[test] fn a_milestone_planned_in_rounds_lists_the_round_at_work() {
        use crate::missions::{Milestone, State as Ms, Task, TaskState as Ts};
        let mut s = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Orchestrator","at":1}"#] { s.apply_line(l); }
        let task = |id: &str, wave: u32, state: Ts| Task { id: id.into(), role: "layout".into(), prompt: "p".into(), state, wave, ..Default::default() };
        let mut m = Mission { id: "mi1".into(), brief: "A small board.".into(), thread: "t1".into(), state: Ms::Running, ..Default::default() };
        m.milestones = vec![Milestone { id: "M1".into(), title: "Layout".into(), open: true, gates: vec!["validator".into()], tasks: vec![task("a1", 0, Ts::Done), task("a2", 0, Ts::Running)], ..Default::default() },
            Milestone { id: "M2".into(), open: true, gates: vec!["validator".into()], covers: vec!["VAL-A-001".into()], ..Default::default() }];
        fn put(s: &mut State, m: &Mission) { s.settings.insert("mission.mi1".into(), serde_json::to_string(m).unwrap()); }
        fn read(s: &State) -> Vec<String> { subs_at(s, "t1", &Value::Null, 1012)["rows"].as_array().unwrap().iter().map(|r| format!("{} | {} | {} | {}", r["title"].as_str().unwrap(), r["kind"].as_str().unwrap(), r["state"].as_str().unwrap(), r["doing"].as_str().unwrap())).collect() }
        s.settings.insert("mission.of.t1".into(), "mi1".into()); put(&mut s, &m);
        assert_eq!(read(&s), ["Mission: A small board. | mission | working | M1 Layout \u{b7} 1 of 2 tasks done", "M1 Layout | milestone | in progress | round 1", "a1: layout | layout | done | ", "a2: layout | layout | working | ", "M2 | milestone | waiting | "]);
        // the second round: the first one's tasks are counted, not listed
        m.milestones[0].tasks[1].state = Ts::Done; m.milestones[0].tasks.push(task("b1", 1, Ts::Running)); m.milestones[0].wave = 1; put(&mut s, &m);
        assert_eq!(read(&s)[1..], ["M1 Layout | milestone | in progress | round 2 \u{b7} 2 tasks done earlier", "b1: layout | layout | working | ", "M2 | milestone | waiting | "]);
        // the round has ended: the orchestrator plans the next, or closes the milestone, which is then validated
        m.milestones[0].tasks[2].state = Ts::Done; put(&mut s, &m);
        assert_eq!(read(&s)[1..3], ["M1 Layout | milestone | in progress | round 2 ended: the orchestrator plans the next", "b1: layout | layout | done | "]);
        m.max_waves = 2; put(&mut s, &m); assert_eq!(read(&s)[1], "M1 Layout | milestone | in progress | round 2 ended (the last): the orchestrator closes it", "no round is promised that would be refused"); m.max_waves = 0;
        m.milestones[0].closing = true; m.milestones[0].validator = "t9".into(); put(&mut s, &m);
        assert_eq!(read(&s)[1..], ["M1 Layout | milestone | validating | round 2 \u{b7} 2 tasks done earlier", "b1: layout | layout | done | ", "Validate M1 | validator | working | ", "M2 | milestone | waiting | "]);
        // the next milestone begins with nothing planned
        m.milestones[0].validator.clear(); m.milestones[0].passed = true; m.at = 1; put(&mut s, &m);
        assert_eq!(read(&s)[1..], ["M1 Layout | milestone | passed | ", "M2 | milestone | in progress | nothing planned yet: the orchestrator plans its first round"]);
    }
    // a watcher that is held says which task it watches; once it does something of its own, or has been woken, it reads as any task
    #[test] fn a_held_watcher_says_what_it_watches() {
        use crate::missions::{Milestone, Role, State as Ms, Task, TaskState as Ts};
        let mut s = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Orchestrator","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t3","project":"p1","title":"w1: Check the route","at":2}"#] { s.apply_line(l); }
        let mut m = Mission { id: "mi1".into(), brief: "A small board.".into(), thread: "t1".into(), state: Ms::Running, parallel: 2, ..Default::default() };
        m.roles.insert("analyst".into(), Role { provider: "codex".into(), read_only: true, ..Default::default() });
        m.milestones = vec![Milestone { id: "M1".into(), gates: vec!["validator".into()], tasks: vec![
            Task { id: "r1".into(), role: "layout".into(), prompt: "p".into(), state: Ts::Running, thread: "t2".into(), ..Default::default() },
            Task { id: "w1".into(), role: "analyst".into(), prompt: "p".into(), state: Ts::Running, thread: "t3".into(), watches: "r1".into(), ..Default::default() }], ..Default::default() }];
        fn put(s: &mut State, m: &Mission) { s.settings.insert("mission.mi1".into(), serde_json::to_string(m).unwrap()); }
        fn read(s: &State) -> Vec<String> { subs_at(s, "t1", &Value::Null, 1012)["rows"].as_array().unwrap().iter().map(|r| format!("{} | {} | {} | {}", r["title"].as_str().unwrap(), r["kind"].as_str().unwrap(), r["state"].as_str().unwrap(), r["doing"].as_str().unwrap())).collect() }
        s.settings.insert("mission.of.t1".into(), "mi1".into()); put(&mut s, &m);
        assert_eq!(read(&s)[2..], ["r1: layout | layout | working | ", "w1: Check the route | analyst | working | watching r1"]);
        // its first turn looks on: what it does is said while that turn is at work, and what the turn left behind is not said after it
        s.settings.insert("liveness.t3".into(), r#"{"last":1000,"reason":"mcp__backplane__thread_wait: t2"}"#.into());
        s.threads.get_mut("t3").unwrap().turn = crate::state::Turn::Running; assert_eq!(read(&s)[3], "w1: Check the route | analyst | working | mcp__backplane__thread_wait: t2");
        s.threads.get_mut("t3").unwrap().turn = crate::state::Turn::Completed; assert_eq!(read(&s)[3], "w1: Check the route | analyst | working | watching r1");
        // the task it watches has ended: it is held until its wake has reached it, and then it is a task at its check
        m.milestones[0].tasks[0].state = Ts::Done; put(&mut s, &m); assert_eq!(read(&s)[2..], ["r1: layout | layout | done | ", "w1: Check the route | analyst | working | watching r1"]);
        m.told.push("wake-w1".into()); put(&mut s, &m); assert_eq!(read(&s)[3], "w1: Check the route | analyst | working | mcp__backplane__thread_wait: t2");
        // a task that watches nothing never says so
        m.told.clear(); m.milestones[0].tasks[1].watches.clear(); put(&mut s, &m); assert_eq!(read(&s)[3], "w1: Check the route | analyst | working | mcp__backplane__thread_wait: t2");
    }
    // 11-16: a delegated task is listed under its parent while it works, with what it does, how recently, and Open (its own thread)
    #[test] fn a_delegated_task_is_listed_with_what_it_does_and_opens_its_thread() {
        let mut s = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"P","folder":"/p","at":1}"#, r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Parent","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"Routing 1/2","at":2}"#, r#"{"$":"TaskDelegated","task":"k1","parent":"t1","child":"t2","depth":1,"provider":"claude","model":"fable","at":2}"#,
            r#"{"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":3}"#] { s.apply_line(l); }
        s.settings.insert("liveness.t2".into(), r#"{"last":1000,"reason":"mcp__backplane__kicad_edit: /p/b.kicad_pcb"}"#.into());
        let v = subs_at(&s, "t1", &Value::Null, 1012); let r = &v["rows"][0];
        assert_eq!((r["title"].as_str(), r["kind"].as_str(), r["state"].as_str(), r["doing"].as_str(), r["took"].as_str()), (Some("Routing 1/2"), Some("task"), Some("working"), Some("mcp__backplane__kicad_edit: /p/b.kicad_pcb"), Some("active 12s ago")));
        assert_eq!((r["act"].as_str(), r["value"].as_str(), r["label"].as_str(), v["live"].as_u64()), (Some("open-thread"), Some("t2"), Some("Open"), Some(1)));
        s.apply_line(r#"{"$":"TaskStateSet","task":"k1","state":"done","summary":"routed","at":4}"#);
        assert!(subs_at(&s, "t1", &Value::Null, 1012).is_null(), "an ended task reports in the thread and leaves the list");
        assert!(subs_at(&s, "t2", &Value::Null, 1012).is_null());
    }
    #[test] fn a_threads_locks_and_jobs_carry_what_their_buttons_send() {
        let held = r#"{"holder":{"id":"t1","kind":"thread","thread":"t1","note":"","since":1,"lease":0},"waiters":[{"id":"t2","kind":"thread","thread":"t2","note":"","since":2,"lease":0}],"ready":true}"#;
        let flock = r#"{"holder":{"id":"t1","kind":"thread","thread":"t1","note":"","since":1,"lease":0},"waiters":[],"ready":false,"outside":{"pid":7,"cmd":"flock x","since":1}}"#;
        let job = "w-1\twaiting for lock b (2nd)\t\tthe build\twatch\trun\t\\emake\t-\t0";
        let s1 = st(&[("locks.names", "a\nb"), ("lock.a", held), ("lock.b", flock), ("watch.t1", job)]);
        let v = subs(&s1, "t1"); let rows = v["rows"].as_array().unwrap();
        assert_eq!((rows[0]["act"].as_str(), rows[0]["value"].as_str(), rows[0]["label"].as_str(), rows[0]["state"].as_str()), (Some("lock-release"), Some("a"), Some("Release"), Some("held")));
        assert_eq!((rows[1]["act"].as_str(), rows[1]["state"].as_str()), (Some("lock-release"), Some("waiting")), "a holder held back by a flock can still let go");
        assert_eq!((rows[2]["act"].as_str(), rows[2]["value"].as_str(), rows[2]["label"].as_str(), rows[2]["doing"].as_str()), (Some("work-cancel"), Some("w-1"), Some("Stop"), Some("waiting for lock b (2nd)")));
        assert_eq!(v["live"], 3);
        let w = subs(&s1, "t2"); assert_eq!((w["rows"][0]["act"].as_str(), w["rows"][0]["label"].as_str(), w["rows"][0]["doing"].as_str()), (Some("lock-cancel"), Some("Cancel"), Some("position 1 · held by t1")));
        assert!(subs(&s1, "t3").is_null(), "another thread's lock is not its row");
        let ls = locks(&s1, 301, |t| format!("title of {t}"));
        assert_eq!((ls[0]["holder"].as_str(), ls[0]["line"].as_str(), ls[0]["waiting"].as_u64()), (Some("title of t1"), Some("title of t1 · 5m"), Some(1)));
        assert_eq!(ls[1]["line"], "held outside Backplane by pid 7");
    }
    #[test] fn background_shell_row_shows_elapsed_time_and_flags_long_quiet_runs() {
        let r = |c: &str, k: &str, t: &str, at: u64| (c.to_string(), k.to_string(), t.to_string(), at);
        let log = vec![r("call1", "start:shell", "Export KiCad project zip", 1000)];
        let s = st(&[("bg.t1", "bow1\tExport KiCad project zip\tcall1\tExport KiCad project zip\tshell")]);
        let calls = sub_log(&log);
        let early = subs_at(&s, "t1", &json!({"host": "desk", "calls": calls}), 1180);
        assert_eq!(early["rows"][0]["took"], "3m");
        assert_eq!(early["rows"][0]["doing"], "");
        let stalled = subs_at(&s, "t1", &json!({"host": "desk", "calls": calls}), 2200);
        assert_eq!(stalled["rows"][0]["took"], "20m");
        assert!(stalled["rows"][0]["doing"].as_str().unwrap().contains("may be hung"), "{stalled}");
    }
}
