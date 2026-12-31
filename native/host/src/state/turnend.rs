//! What a turn's end writes: the thread's
//! summary clock `summary.at.<t>` when a summary is due, the alert record `alert.<t>` (done, fail, or the quiet record that moves the settle
//! memory), and one `told.<id>` mark for every alert record that has a kind. Pure over the state BEFORE the batch.
//! Deliberate or open (docs/PARITY.md): `Triage.managed` reads false until mail lands; `notify.all` (the older `Notice.of` rule) reads off and, on, alerts every completed or failed turn end (room exchanges stay quiet);
//! the ask alert records of `Alerts.asks`; `Run.settle` (mail runs); the summary text itself (`Sum.out`, a seam of the agents lane).
use super::json::*;
use crate::state::{State, Thread, Turn};
use serde_json::{json, Value};

fn take(s: &str, n: usize) -> String { s.chars().take(n).collect() }
/// String.trim: Char.is_space is only the space and 9..13 (tab, newline, vertical tab, form feed, carriage return)
pub fn trim_ws(s: &str) -> &str { s.trim_matches(|c: char| c == ' ' || ('\t'..='\r').contains(&c)) }

/// Policy.direct: a message the person typed (no sender thread; not an envelope unless it is the person's own)
pub fn policy_direct(id: &str, text: &str) -> bool { crate::state::link_from(id).is_empty() && (!text.starts_with('[') || text.starts_with("[message from person@")) }
/// Told.first: the first line of a reply, at most 200 characters
pub fn told_first(text: &str) -> String { take(take(trim_ws(text), 400).split('\n').next().map_or("", trim_ws), 200) }
fn told_line(title: &str, line: &str) -> String { if line.is_empty() { title.to_string() } else { format!("{title}: {line}") } }
fn text_cut(t: &str) -> String { trim_ws(&take(trim_ws(t), 280)).to_string() }
/// Told.key.norm: trimmed, lower case, each run of other characters one "-", at most 120 characters
pub fn key_norm(s: &str) -> String {
    let (mut n, mut dash, mut out) = (0usize, false, String::new());
    for c in trim_ws(s).chars() {
        if n >= 120 { break }
        let l = if c.is_ascii_uppercase() { c.to_ascii_lowercase() } else { c };
        if l.is_ascii_lowercase() || l.is_ascii_digit() || matches!(l, '.' | '_' | ':' | '-') { out.push(l); n += 1; dash = false; }
        else if !dash { out.push('-'); n += 1; dash = true; }
    }
    out
}
fn fr_local(thread: &str) -> &str { thread.split_once('~').map_or(thread, |(_, t)| t) }

/// Told.stamp.id: the time in a record's id "k<time>-<sequence>" (None when the id is not one of ours)
pub fn told_stamp(id: &str) -> Option<u64> {
    let rest = id.strip_prefix('k')?;
    let (mut acc, mut any) = (0u64, false);
    for c in rest.chars() {
        if c.is_ascii_digit() { acc = acc.wrapping_mul(10).wrapping_add(c as u64 - 48); any = true; }
        else if c == '-' && any { return Some(acc) }
        else { return None }
    }
    None // never reached a dash: Told.stamp.of wants the state "done"
}
pub const TOLD_KEEP_S: u64 = 2_592_000; // 30 days
pub const TOLD_MAX: usize = 2000;
/// Told.prune: a record older than 30 days, and the oldest ones beyond the newest 2000, are blanked. Reads only the keys (a record's time is in
/// its id; a record written by hand with another id is read from its value's "at"), newest first.
/// Also returns the earliest `now` at which an entry will expire if nothing changes (`u64::MAX` if empty).
/// Uses `PebbleIndex`'s incremental `told_by_age` BTreeSet: O(1) when clean, O(k) when pruning `k` entries.
pub fn told_prune_with_due(st: &State, now: u64) -> (Vec<Value>, u64) {
    let count = st.pebble.told_len();
    let Some(min_at) = st.pebble.told_oldest_at() else {
        return (Vec::new(), u64::MAX);
    };
    if count <= TOLD_MAX && min_at.saturating_add(TOLD_KEEP_S) >= now {
        let next_due = min_at.saturating_add(TOLD_KEEP_S).saturating_add(1);
        return (Vec::new(), next_due);
    }
    let overflow = count.saturating_sub(TOLD_MAX);
    let mut pruned: Vec<&str> = Vec::with_capacity(overflow.max(1));
    for (rev_idx, (at, k)) in st.pebble.told_oldest_first().enumerate() {
        if rev_idx < overflow || at.saturating_add(TOLD_KEEP_S) < now {
            pruned.push(k);
        } else {
            break;
        }
    }
    // Reverse so emitted events match the original newest-first, ascending-key sort order.
    pruned.reverse();
    let ev = pruned
        .into_iter()
        .map(|k| json!({"$": "SettingSet", "key": k, "value": "", "at": now}))
        .collect();
    (ev, now)
}

#[cfg(test)]
pub fn told_prune(st: &State, now: u64) -> Vec<Value> {
    told_prune_with_due(st, now).0
}

pub const INPUT_MAX: usize = 200;
/// Input.prune: the removals of the turn inputs (launch.input.<t>, then fallback.input.<t>, each in key order) of threads at rest (not running,
/// nothing queued), at most 200 a tick. Reads only the keys via `PebbleIndex` (zero BTreeMap scans when empty).
pub fn input_prune(st: &State, now: u64) -> Vec<Value> {
    if !st.pebble.has_any_turn_inputs() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for th in st.pebble.launch_input_threads() {
        if out.len() >= INPUT_MAX { return out; }
        let busy = st.threads.get(th).map_or(false, |t| t.turn == Turn::Running || t.pending > 0);
        if !busy {
            out.push(json!({"$": "SettingSet", "key": format!("launch.input.{th}"), "value": "", "at": now}));
        }
    }
    for th in st.pebble.fallback_input_threads() {
        if out.len() >= INPUT_MAX { return out; }
        let busy = st.threads.get(th).map_or(false, |t| t.turn == Turn::Running || t.pending > 0);
        if !busy {
            out.push(json!({"$": "SettingSet", "key": format!("fallback.input.{th}"), "value": "", "at": now}));
        }
    }
    out
}

/// Sum.due: never made, or made 600 seconds ago or more
pub fn sum_due(st: &State, id: &str, now: u64) -> bool {
    let at = st.get(&format!("summary.at.{id}"), "");
    at.is_empty() || now.saturating_sub(num(&at)) >= 600
}
/// The marker the writer of an end sets on its TurnChanged event (`"_end": true`) when hub runs `Ended.out` for that end: only the
/// agent line handlers and agent-gone do. A Stop (Retire.turn.f), a spawn failure
/// (Hub.spawned.fail), a restart cut and a task cancel commit their TurnChanged without it and get no summary clock and no alert record.
/// `Policy::before_commit` removes the marker before the batch is written.
pub const END_MARK: &str = "_end";
pub fn is_end(c: &Value) -> bool { gstr(c, "$", "") == "TurnChanged" && c.get(END_MARK).and_then(|v| v.as_bool()) == Some(true) }
/// the batch without the end markers (what is written)
pub fn strip_marks(events: &mut [Value]) { for e in events { if let Some(o) = e.as_object_mut() { o.remove(END_MARK); } } }

/// Ended.state: how the thread's turn ended in the batch ("" for none), over the ends the writer marked. A stop already ended its turn; only a
/// turn still running is interrupted.
pub fn ended_state(batch: &[Value], thread: &str, was_running: bool) -> &'static str {
    for c in batch {
        if !is_end(c) || gstr(c, "thread", "") != thread { continue }
        match gstr(c, "state", "") { "completed" => return "completed", "failed" => return "failed", "interrupted" if was_running => return "interrupted", _ => {} }
    }
    ""
}

pub fn has_failed_end(events: &[Value]) -> bool {
    events.iter().any(|c| is_end(c) && gstr(c, "state", "") == "failed")
}

/// A failed end's mark (`failed.<msg>`): writes it (Stamp.fail.mark) AFTER the alert record, outside the state the policy decided on; the
/// agents put it in the batch next to the TurnChanged. Split the batch into what the end decides on and those marks, so the stamp, the order
/// and the told numbering are . Empty marks when no marked end failed.
pub fn split_fail_marks(events: &[Value]) -> (Vec<Value>, Vec<Value>) {
    if !has_failed_end(events) { return (events.to_vec(), vec![]) }
    let is_mark = |c: &Value| gstr(c, "$", "") == "SettingSet" && gstr(c, "key", "").starts_with("failed.");
    (events.iter().filter(|c| !is_mark(c)).cloned().collect(), events.iter().filter(|c| is_mark(c)).cloned().collect())
}

/// Policy.on: the setting notify.<name>; needs, settled and reminders default on, all off
fn notify_on(st: &State, name: &str) -> bool {
    let dflt = name != "all";
    match st.get(&format!("notify.{name}"), "").as_str() { "on" => true, "off" => false, _ => dflt }
}
/// Alert.get/parse: the record `kind \t key \t settled \t stamp \t text`
struct Rec<'a> { key: &'a str, settled: &'a str, text: &'a str }
fn parse(v: &str) -> Rec<'_> {
    let mut it = v.splitn(5, '\t');
    let (_kind, key, settled, _stamp) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
    Rec { key, settled, text: it.next().unwrap_or("") }
}
fn lines(text: &str) -> Vec<&str> { text.split('\n').filter(|l| !l.is_empty()).collect() }
fn rows(st: &State, th: &str) -> usize {
    let n = |k: &str| lines(&st.get(&format!("{k}{th}"), "")).len();
    n("bg.") + n("watch.") + if st.get(&format!("order.wait.{th}"), "").is_empty() { 0 } else { 1 }
}
/// Work.ready: not running, not starting, nothing out
fn work_ready(st: &State, th: &str) -> bool {
    let blank; let t = match st.threads.get(th) { Some(t) => t, None => { blank = Thread::blank(); &blank } };
    let waiting = st.queue.get(th).map_or(false, |q| q.iter().any(|(m, _)| !m.starts_with("handoff:")));
    let starting = waiting && t.worktree_mode && t.worktree.is_empty();
    t.turn != Turn::Running && !starting && super::ext::open_kids(st, th) + rows(st, th) == 0
}
/// Policy.ready: the thread's work is all done: no request open, no reporting helper it launched still works
fn ready(st: &State, th: &str) -> bool {
    if !work_ready(st, th) || st.pebble.has_open_ask(th) { return false }
    helpers_ready(st, th)
}
pub(crate) fn helpers_ready(st: &State, th: &str) -> bool {
    lines(&st.get(&format!("launched.{th}"), "")).iter().all(|id| {
        let v = st.get(&format!("launch.{id}"), ""); let reports = v.starts_with('1') && v.chars().count() > 1;
        !(reports && !work_ready(st, id))
    })
}
/// Alert.set: the thread's record with a stamp `<now>.<seq>` (seq: the changes the state had applied after the step's own: Alert.seq(post))
fn alert_set(seq: u64, now: u64, thread: &str, kind: &str, key: &str, settled: &str, text: &str) -> Value {
    json!({"$": "SettingSet", "key": format!("alert.{thread}"), "value": format!("{kind}\t{key}\t{settled}\t{now}.{seq}\t{text}"), "at": now})
}
/// Hub.order.ping: the note alert an order's progress raises (push, desktop, phones), keyed by the progress so each says it once; none when the person turned off alerts for settled work.
pub fn order_note(notify_settled: &str, prev: &str, seq: u64, now: u64, thread: &str, key: &str, text: &str) -> Option<Value> {
    if notify_settled == "off" { return None }
    Some(alert_set(seq, now, thread, "note", key, parse(prev).settled, &alert_text(text, 300)))
}
/// Policy.end: what a turn's end records, over the state after the batch: zero or one setting
pub fn policy_end(post: &State, seq: u64, now: u64, thread: &str, state: &str) -> Vec<Value> {
    // a mail run's or a back office's turn is the mailroom's own work: its brief is no message from the person, and its end tells neither a desk nor a phone (Nov 10:
    // "I couldn't dispose of input …" reached the phone). What it leaves undone goes to its bot privately (bots/mail/escalate.rs `run_ended`).
    // A swarm's unit of completion is the room. Peer asks still go through alert_asks.
    if post.runs.contains_key(thread) || post.private_thread(thread) || post.swarm_of.contains_key(thread) { return vec![] }
    // Triage.managed reads false until mail lands (open work)
    let pid = post.ext.sum.get(thread).map_or("", |s| s.person_id.as_str());
    let mem = parse(&post.get(&format!("alert.{thread}"), "")).settled.to_string();
    let fresh = !pid.is_empty() && pid != mem;
    let ready = ready(post, thread);
    let n = if !fresh { 0 } else if state == "completed" { if ready { 1 } else { 0 } } else if state == "failed" { 2 } else if ready && (state == "interrupted" || state == "stopped") { 3 } else { 0 };
    // the quiet record: the settle memory moves to the person's message
    let quiet = |mem: &str, old: &str| if mem == old { vec![] } else { vec![alert_set(seq, now, thread, "", "", mem, "")] };
    let settle = |on: bool, kind: &str| if on { vec![alert_set(seq, now, thread, kind, &format!("turn-{}", fr_local(thread)), pid, "")] } else { quiet(pid, &mem) };
    // notify.all (Notice.of, 0.14's older rule): every other end of a turn that completed or failed is an alert too, the settle memory untouched
    let all = notify_on(post, "all");
    let every = |kind: &str| vec![alert_set(seq, now, thread, kind, &format!("turn-{}", fr_local(thread)), &mem, "")];
    match n {
        0 if all && state == "completed" => every("done"),
        0 if all && state == "failed" => every("fail"),
        0 => vec![], // with mem == old the quiet record writes nothing
        1 => settle(notify_on(post, "settled") || all, "done"),
        2 => settle(notify_on(post, "settled") || all, "fail"),
        _ => quiet(pid, &mem),
    }
}

/// Alert.clean / Alert.text: a text as one line (tab and newline become a space), cut to max characters after trimming
fn alert_text(t: &str, max: usize) -> String { take(trim_ws(t), max).chars().map(|c| if c == '\t' || c == '\n' { ' ' } else { c }).collect() }
/// Alert.ask.say: what an ask's alert says: a paused browser task its one-line question, an order's question or approval its detail, any other its tool and detail
pub fn ask_say(tool: &str, detail: &str) -> String {
    if tool == "task_pause" { return gstr(&parse_or_null(detail), "question", "").to_string() }
    // the files' approval: its question and where it ships, not its list of files
    if tool == "order_quote" { let mut l = detail.lines(); let q = l.next().unwrap_or("").trim(); let q = q.find('?').map_or(q, |i| &q[..=i]);
        return l.next().map(str::trim).filter(|s| !s.is_empty()).map_or(q.to_string(), |to| format!("{q} {to}")) }
    // the hub's own asks (agents/snapguard.rs: git missing, restore to before a turn, a mass deletion) say their text alone, never their tool id
    let plain = tool.starts_with("order_ask") || tool == "order_quote" || tool == "checks_ok" || matches!(tool, "settings_proposal" | "git_install" | "snapshot_restore" | "mass_delete");
    if plain || tool.is_empty() { detail.to_string() } else { format!("{tool} {detail}") }
}
pub fn alert_asks_iter<'a>(post: &State, seq: u64, list: impl IntoIterator<Item = &'a Value>) -> Vec<Value> {
    let mut out = vec![];
    for c in list {
        if gstr(c, "$", "") != "AskOpened" { continue }
        let (th, tool, detail, at) = (gstr(c, "thread", ""), gstr(c, "tool", ""), gstr(c, "detail", ""), gnat(c, "at", 0));
        let mem = parse(&post.get(&format!("alert.{th}"), "")).settled.to_string();
        let on = notify_on(post, "needs");
        out.push(if tool == "settings_proposal" {
            if on { alert_set(seq, at, th, "ask", &format!("ask-{}", fr_local(th)), &mem, &alert_text("A settings proposal needs your review.", 180)) } else { alert_set(seq, at, th, "", "", &mem, "") }
        } else if on { alert_set(seq, at, th, "ask", &format!("ask-{}", fr_local(th)), &mem, &alert_text(&ask_say(tool, detail), 180)) } else { alert_set(seq, at, th, "", "", &mem, "") });
    }
    out
}

/// What Told.alerts needs of the state before the step, for the threads whose alert records are in it
pub struct ToldCtx { pub seq: u64, items: std::collections::HashMap<String, (String, String, String)> }
pub fn told_ctx(pre: &State, batch: &[Value], extra_threads: &[String]) -> ToldCtx {
    let mut ths: Vec<String> = extra_threads.to_vec();
    for c in batch { if gstr(c, "$", "") == "SettingSet" { if let Some(t) = gstr(c, "key", "").strip_prefix("alert.") { ths.push(t.to_string()); } } }
    // the threads of the asks the step opens get an alert record (Alerts.asks) and so a told mark
    for c in batch { if gstr(c, "$", "") == "AskOpened" { ths.push(gstr(c, "thread", "").to_string()); } }
    let mut items = std::collections::HashMap::new();
    for th in ths {
        let title = pre.threads.get(&th).map_or(String::new(), |t| t.title.clone());
        // the reply this very batch posts, when the turn's end comes in the same batch (E2: the record quoted the reply before it); else the newest before it
        let posted = batch.iter().rev().find(|c| gstr(c, "$", "") == "MessagePosted" && gstr(c, "thread", "") == th && gstr(c, "role", "") == "assistant").map(|c| told_first(gstr(c, "text", "")));
        let reply = posted.unwrap_or_else(|| pre.ext.sum.get(&th).map_or(String::new(), |s| s.reply_line.clone()));
        let bot = pre.bot_threads.iter().find(|(_, t)| **t == th).map(|(b, _)| b.clone()).unwrap_or_default();
        items.insert(th, (title, reply, bot));
    }
    ToldCtx { seq: pre.seq, items }
}
pub fn told_marks_iter<'a>(ctx: &ToldCtx, list: impl IntoIterator<Item = &'a Value>) -> Vec<Value> {
    let mut out = vec![];
    for (i, c) in list.into_iter().enumerate() {
        if gstr(c, "$", "") != "SettingSet" { continue }
        let (k, v, at) = (gstr(c, "key", ""), gstr(c, "value", ""), gnat(c, "at", 0));
        let Some(th) = k.strip_prefix("alert.") else { continue };
        if v.is_empty() || v.starts_with('\t') { continue }
        let r = parse(v);
        let (title, reply, bot) = ctx.items.get(th).cloned().unwrap_or_default();
        let said = if r.text.is_empty() { told_line(&title, &reply) } else { told_line(&title, r.text) };
        let raw_key = if r.key.is_empty() { format!("turn-{th}") } else { r.key.to_string() };
        let key = key_norm(&raw_key);
        let id = format!("k{at}-{}-{i}", ctx.seq);
        let rec = json!({"key": key, "text": text_cut(&said), "channel": "alert", "bot": bot, "at": at});
        out.push(json!({"$": "SettingSet", "key": format!("told.{id}"), "value": show(&rec), "at": at}));
    }
    out
}

/// Ended.out for a batch: for each thread whose turn ended in it, the summary clock and the alert record. `post` is the state after the batch;
/// whether the turn was running and whether a summary was due are read before it (`pre_running`, `pre_due`); `seq` is the changes applied after it.
pub fn ended_events_from(post: &State, pre_running: &[(String, bool)], pre_due: &[(String, bool)], seq: u64, now: u64, batch: &[Value]) -> Vec<Value> {
    let mut seen: Vec<&str> = vec![]; let mut out = vec![];
    for th in ended_threads(batch) {
        if seen.contains(&th) { continue }
        seen.push(th);
        let running = pre_running.iter().find(|x| x.0 == th).map_or(false, |x| x.1);
        let state = ended_state(batch, th, running);
        if state.is_empty() { continue }
        if pre_due.iter().find(|x| x.0 == th).map_or(false, |x| x.1) { out.push(json!({"$": "SettingSet", "key": format!("summary.at.{th}"), "value": now.to_string(), "at": now})); }
        out.extend(policy_end(post, seq, now, th, state));
    }
    out
}
/// the threads with a marked end in the batch, in order
pub fn ended_threads(batch: &[Value]) -> Vec<&str> { batch.iter().filter(|c| is_end(c)).map(|c| gstr(c, "thread", "")).filter(|t| !t.is_empty()).collect() }
pub fn was_running(pre: &State, th: &str) -> bool { pre.threads.get(th).map_or(false, |t| t.turn == Turn::Running) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn told_ids_carry_their_time() {
        assert_eq!(told_stamp("k1793846698-190-3"), Some(1793846698)); assert_eq!(told_stamp("k5-1"), Some(5));
        assert_eq!(told_stamp("kabc"), None); assert_eq!(told_stamp("x5-1"), None); assert_eq!(told_stamp("k55"), None, "no dash: not one of ours"); assert_eq!(told_stamp("k-1"), None);
    }
    #[test] fn input_prune_removes_the_inputs_of_threads_at_rest_only() {
        let mut st = State::new(); st.lean = true;
        for l in [r#"{"$":"SettingSet","key":"launch.input.a","value":"x","at":1}"#, r#"{"$":"SettingSet","key":"fallback.input.a","value":"x","at":1}"#,
                  r#"{"$":"SettingSet","key":"launch.input.b","value":"x","at":1}"#, r#"{"$":"TurnChanged","thread":"b","state":"running","at":2}"#] { st.apply_line(l); }
        let gone: Vec<String> = input_prune(&st, 9).iter().map(|e| e["key"].as_str().unwrap().to_string()).collect();
        assert_eq!(gone, ["launch.input.a", "fallback.input.a"]);
    }
    #[test] fn told_prune_drops_the_old_and_all_but_the_newest_2000() {
        let mut st = State::new();
        let now = 10_000_000u64;
        st.apply_line(&format!(r#"{{"$":"SettingSet","key":"told.k{}-1","value":"x","at":1}}"#, now - TOLD_KEEP_S - 1)); // 30 days and a second old
        st.apply_line(&format!(r#"{{"$":"SettingSet","key":"told.k{}-1","value":"x","at":1}}"#, now - TOLD_KEEP_S)); // exactly 30 days: kept
        st.apply_line(&format!(r#"{{"$":"SettingSet","key":"told.hand","value":"{{\"at\":{}}}","at":1}}"#, now - TOLD_KEEP_S - 5)); // by hand: its value's time
        for i in 0..2001u64 { st.apply_line(&format!(r#"{{"$":"SettingSet","key":"told.k{}-{i}","value":"x","at":1}}"#, now - 100 - i)); }
        let gone: Vec<String> = told_prune(&st, now).iter().map(|e| e["key"].as_str().unwrap().to_string()).collect();
        assert!(gone.contains(&format!("told.k{}-1", now - TOLD_KEEP_S - 1))); assert!(gone.contains(&"told.hand".to_string()));
        // indexes (newest first): 0..=1999 the recent ones keep; 2000 (the 2001st recent), the exactly-30-days record (2001), the 30-days-and-a-second record
        // and the by-hand one go: the first by the cap, the others by the cap and by age
        assert!(gone.contains(&format!("told.k{}-1", now - TOLD_KEEP_S)), "past the newest 2000 the oldest go even when they are young enough");
        assert_eq!(gone.len(), 4, "{gone:?}");
        assert_eq!(told_prune(&st, now)[0]["value"], "");
    }

    /// Each Notify me for switch changes what a turn's end writes: Settled the record of the person's own work, Everything the record of any other end.
    #[test] fn the_notify_switches_change_what_an_end_records() {
        let mut st = State::new();
        st.apply_line(r#"{"$":"ThreadCreated","id":"t1","project":"","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}"#);
        st.apply_line(r#"{"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"do it","at":2}"#);
        let kind = |st: &State, state: &str| policy_end(st, 1, 9, "t1", state).first().map(|e| e["value"].as_str().unwrap().split('\t').next().unwrap().to_string()).unwrap_or_default();
        assert_eq!((kind(&st, "completed"), kind(&st, "failed")), ("done".into(), "fail".into()), "the person's work settles: on by default");
        st.apply_line(r#"{"$":"SettingSet","key":"notify.settled","value":"off","at":3}"#);
        assert_eq!((kind(&st, "completed"), kind(&st, "failed")), (String::new(), String::new()), "Settled off: the quiet record, no kind");
        st.apply_line(r#"{"$":"SettingSet","key":"notify.settled","value":"on","at":4}"#);
        // an end nobody asked for (the person's message was already settled): quiet until Everything is on
        st.apply_line(r#"{"$":"SettingSet","key":"alert.t1","value":"\t\tm1\t1.1\t","at":5}"#);
        assert_eq!((kind(&st, "completed"), kind(&st, "failed"), kind(&st, "stopped")), (String::new(), String::new(), String::new()));
        st.apply_line(r#"{"$":"SettingSet","key":"notify.all","value":"on","at":6}"#);
        assert_eq!((kind(&st, "completed"), kind(&st, "failed"), kind(&st, "stopped")), ("done".into(), "fail".into(), String::new()), "Everything: every completed or failed end, never a stop");
        let rec = policy_end(&st, 1, 9, "t1", "completed")[0]["value"].as_str().unwrap().to_string();
        assert_eq!(rec, "done\tturn-t1\tm1\t9.1\t", "the settle memory stays where it was");
        st.apply_line(r#"{"$":"RoomSet","id":"r1","name":"Board","kind":"swarm","members":"thread:t1","at":7}"#);
        for state in ["completed", "failed"] {
            assert!(policy_end(&st, 1, 9, "t1", state).is_empty(), "peer turns never alert, even with Everything on");
        }
    }

    fn ref_told_prune_with_due(st: &State, now: u64) -> (Vec<Value>, u64) {
        let mut count = 0usize;
        let mut min_at = u64::MAX;
        let mut any_expired = false;
        for (k, v) in st.settings_prefix("told.") {
            let Some(id) = k.strip_prefix("told.") else { continue };
            let at = told_stamp(id).unwrap_or_else(|| gnat(&parse_or_null(v), "at", 0));
            count += 1;
            if at < min_at { min_at = at; }
            if at.saturating_add(TOLD_KEEP_S) < now { any_expired = true; }
        }
        if count <= TOLD_MAX && !any_expired {
            let next_due = if min_at == u64::MAX {
                u64::MAX
            } else {
                min_at.saturating_add(TOLD_KEEP_S).saturating_add(1)
            };
            return (vec![], next_due);
        }
        let mut ks: Vec<(&str, u64)> = st.settings_prefix("told.").filter_map(|(k, v)| {
            let id = k.strip_prefix("told.")?;
            let at = told_stamp(id).unwrap_or_else(|| gnat(&parse_or_null(v), "at", 0));
            Some((k.as_str(), at))
        }).collect();
        ks.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let ev = ks.into_iter().enumerate().filter(|(i, (_, at))| *i >= TOLD_MAX || at.saturating_add(TOLD_KEEP_S) < now)
            .map(|(_, (k, _))| json!({"$": "SettingSet", "key": k, "value": "", "at": now})).collect();
        (ev, now)
    }

    #[test]
    fn told_prune_parity_ties_expiry_overwrite_clear_and_rebuild() {
        let mut st = State::new();
        let now = 20_000_000u64;
        assert_eq!(told_prune_with_due(&st, now), ref_told_prune_with_due(&st, now));
        assert_eq!(told_prune_with_due(&st, now).1, u64::MAX);

        // Insert 1,996 entries with distinct timestamps, plus 6 entries tied at the exact same oldest `at`
        // to exercise exact tie-breaking (`b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0))`) across TOLD_MAX=2000.
        for i in 0..1996u64 {
            st.apply_line(&format!(
                r#"{{"$":"SettingSet","key":"told.k{}-{i:04}","value":"x","at":1}}"#,
                now - 10 - i
            ));
        }
        let tie_at = now - 5000;
        for name in ["zeta", "alpha", "mu", "beta", "gamma", "delta"] {
            st.apply_line(&format!(
                r#"{{"$":"SettingSet","key":"told.tie-{name}","value":"{{\"at\":{tie_at}}}","at":1}}"#
            ));
        }
        // 2002 entries total -> 2 overflow among the 6 tied entries ("told.tie-mu" and "told.tie-zeta" must be pruned in exact order!)
        let opt = told_prune_with_due(&st, now);
        let rf = ref_told_prune_with_due(&st, now);
        assert_eq!(opt, rf, "exact tie-breaking and event order mismatch");
        assert_eq!(opt.0.len(), 2);
        assert_eq!(opt.0[0]["key"], "told.tie-mu");
        assert_eq!(opt.0[1]["key"], "told.tie-zeta");

        // Overwrite a hand-written entry to make it expired, then clear another.
        st.apply_line(&format!(
            r#"{{"$":"SettingSet","key":"told.tie-alpha","value":"{{\"at\":{}}}","at":2}}"#,
            now - TOLD_KEEP_S - 10
        ));
        st.apply_line(r#"{"$":"SettingSet","key":"told.tie-beta","value":"","at":3}"#);
        assert_eq!(told_prune_with_due(&st, now), ref_told_prune_with_due(&st, now));

        // Apply all prune events so count <= TOLD_MAX and none expired; check `next_due`.
        for ev in told_prune_with_due(&st, now).0 {
            st.apply(&ev);
        }
        let clean_opt = told_prune_with_due(&st, now);
        let clean_rf = ref_told_prune_with_due(&st, now);
        assert_eq!(clean_opt, clean_rf);
        assert!(clean_opt.0.is_empty());
        assert_eq!(clean_opt.1, tie_at + TOLD_KEEP_S + 1);

        // Serde round-trip + rebuild_pebble_index parity
        let raw = serde_json::to_string(&st).unwrap();
        let mut st2: State = serde_json::from_str(&raw).unwrap();
        st2.rebuild_pebble_index();
        assert_eq!(told_prune_with_due(&st2, now), ref_told_prune_with_due(&st2, now));
        // Advance now past expiry
        let later = tie_at + TOLD_KEEP_S + 1;
        assert_eq!(told_prune_with_due(&st2, later), ref_told_prune_with_due(&st2, later));
        assert!(!told_prune_with_due(&st2, later).0.is_empty());
    }

    #[test]
    #[ignore = "production-scale microbenchmark"]
    fn bench_told_prune_cap_scale() {
        let mut st = State::new();
        let now = 20_000_000u64;
        // Pad settings map to realistic 319k-entry scale
        for i in 0..317_000u64 {
            st.settings.insert(format!("tok.pad.{i:06}"), "1".into());
        }
        for i in 0..2001u64 {
            st.apply_line(&format!(
                r#"{{"$":"SettingSet","key":"told.k{}-{i}","value":"x","at":1}}"#,
                now - 10 - i
            ));
        }
        st.rebuild_pebble_index();
        assert_eq!(st.pebble.told_len(), 2001);

        let iters = 200;
        let t0 = std::time::Instant::now();
        let mut ref_n = 0usize;
        for _ in 0..iters {
            ref_n += ref_told_prune_with_due(&st, now).0.len();
        }
        let d_ref = t0.elapsed();

        let t1 = std::time::Instant::now();
        let mut opt_n = 0usize;
        for _ in 0..iters {
            opt_n += told_prune_with_due(&st, now).0.len();
        }
        let d_opt = t1.elapsed();
        assert_eq!(ref_n, iters);
        assert_eq!(opt_n, iters);

        eprintln!(
            "BENCH told_prune_with_due (319k settings, 2001 told.* at cap): ref={:.2}us/op opt={:.2}us/op speedup={:.1}x",
            d_ref.as_secs_f64() * 1e6 / iters as f64,
            d_opt.as_secs_f64() * 1e6 / iters as f64,
            d_ref.as_secs_f64() / d_opt.as_secs_f64().max(1e-9),
        );
    }
}
