//! Liveness progress writes: a change that shows an agent is alive (its output, a tool act, a request,
//! a wait it set up) moves that thread's `liveness.<t>` record to now, ends an episode, clears a restart-retry count, and does the same for the
//! up-to-four owners above it that are themselves at work. Pure: `st` is the state BEFORE the batch, `now` the batch's time.
//! Not here (PARITY.md, open): the stalled-thread tick and its deliveries.
use super::json::*;
use super::liveness;
use crate::state::{State, Turn};
use serde_json::{json, Value};

fn take(s: &str, n: usize) -> String { s.chars().take(n).collect() }
const CARRY: &str = "Backplane restarted while you were working. Continue where you left off.";

/// Watchdog.source: the thread a change is output of ("" for none)
fn source(c: &Value) -> String {
    match gstr(c, "$", "") {
        "MessagePosted" => {
            let (th, msg, text) = (gstr(c, "thread", ""), gstr(c, "msg", ""), gstr(c, "text", ""));
            match gstr(c, "role", "") {
                "user" => if msg.contains(":lr-") || text.starts_with("[Backplane]") || take(text, CARRY.chars().count()) == CARRY { String::new() } else { th.into() },
                "assistant" => th.into(),
                _ => String::new(), // Role.of reads anything else as System
            }
        }
        "AskOpened" => gstr(c, "thread", "").into(),
        "WakeSet" => gstr(c, "by", "").into(),
        "ActivityLogged" => {
            let (kind, tone) = (gstr(c, "kind", ""), gstr(c, "tone", ""));
            if kind != "restart" && kind != "watchdog" && (kind == "provider-wait" || matches!(tone, "tool" | "error" | "progress" | "say")) { gstr(c, "thread", "").into() } else { String::new() }
        }
        _ => String::new(),
    }
}
/// Watchdog.reason
fn reason(c: &Value) -> String {
    match gstr(c, "$", "") {
        "ActivityLogged" => format!("{}: {}", gstr(c, "kind", ""), take(gstr(c, "summary", ""), 180)),
        "AskOpened" => format!("waiting for user ({}): {}", gstr(c, "kind", ""), gstr(c, "detail", "")),
        "WakeSet" => format!("waiting for {} {}", gstr(c, "kind", ""), gstr(c, "target", "")),
        _ => "agent output".into(),
    }
}
fn owner(th: &str) -> &str { th.strip_prefix("@sub:").unwrap_or(th) }

/// The precision a committed batch's progress writes keep (seconds): the record's only reader works on a gap of minutes
/// (liveness::DEFAULT_GAP, 1200) and its lock heartbeat renews at half a lease (default 10 minutes), so a record up to this stale
/// says all either reads. A busy turn's every-second batches wrote a record a step — and one for every owner above it, none of
/// which checked its own clock: a fifth of the person's log was these. The streamed path (`line`) keeps its five seconds.
pub const PROGRESS_PRECISION: u64 = 30;

fn get_prefixed<'a>(st: &'a State, kbuf: &mut String, prefix: &str, suffix: &str) -> &'a str {
    kbuf.clear();
    kbuf.push_str(prefix);
    kbuf.push_str(suffix);
    st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("")
}

fn live_buf(st: &State, th: &str, kbuf: &mut String) -> liveness::Live {
    liveness::read(get_prefixed(st, kbuf, "liveness.", th))
}
/// Watchdog.parent: who launched the thread, else the parent of its unfinished task
fn parent_buf(st: &State, th: &str, kbuf: &mut String) -> String {
    let by: String = get_prefixed(st, kbuf, "launch.", th).chars().skip(1).collect();
    if !by.is_empty() { return by }
    super::ext::task_of_child(st, th).map_or(String::new(), |(p, finished)| if finished { String::new() } else { p.to_string() })
}
fn rows_buf(st: &State, th: &str, kbuf: &mut String) -> usize {
    let bg = get_prefixed(st, kbuf, "bg.", th).split('\n').filter(|l| !l.is_empty()).count();
    let watch = get_prefixed(st, kbuf, "watch.", th).split('\n').filter(|l| !l.is_empty()).count();
    let order = if get_prefixed(st, kbuf, "order.wait.", th).is_empty() { 0 } else { 1 };
    bg + watch + order
}
/// Watchdog.active: a thread doing work the agent owns: not archived or deleted, not held or an ephemeral run or waiting on a provider's limit,
/// executing (a turn, a start waiting on its worktree, tasks or rows), nothing queued as pending, no open request
fn active_buf(st: &State, th: &str, kbuf: &mut String) -> bool {
    let blank; let t = match st.threads.get(th) { Some(t) => t, None => { blank = crate::state::Thread::blank(); &blank } };
    if t.archived || t.deleted { return false }
    let ephemeral = st.private_thread(th) || st.runs.contains_key(th) || th.starts_with("run") || th.starts_with("mailcoord-");
    if get_prefixed(st, kbuf, "thread.config.hold.", th) == "on" || ephemeral || !get_prefixed(st, kbuf, "provider.resume.", th).is_empty() { return false }
    let waiting = st.queue.get(th).map_or(false, |q| q.iter().any(|(m, _)| !m.starts_with("handoff:")));
    let starting = waiting && t.worktree_mode && t.worktree.is_empty();
    let kids = super::ext::open_kids(st, th);
    let executing = t.turn == Turn::Running || starting || kids + rows_buf(st, th, kbuf) > 0;
    executing && t.pending == 0 && !st.pebble.has_open_ask(th)
}
/// Locks.lease.seconds: the lock lease, the setting locks.lease.minutes (digits; 0 or unreadable: 20) in seconds
fn lease_seconds(st: &State) -> u64 {
    let raw = st.settings.get("locks.lease.minutes").map(String::as_str).unwrap_or("20");
    let m = super::json::nat_read(raw).unwrap_or(0);
    (if m == 0 { 20 } else { m }) * 60
}
/// Locks.heartbeat: progress renews the lease of every lock party the thread owns (not a client's), so a working holder is not told its lease went stale;
/// a party is renewed only once less than half its lease is left (or none, or one is unread), so a working thread writes a LockChanged about once a
/// half-lease, not on every step; a holder at work at least once a half-lease never reaches its lease
fn heartbeat_buf(st: &State, now: u64, th: &str, out: &mut Vec<Value>, kbuf: &mut String) {
    let locks = st.pebble.locks_for_thread(th);
    if locks.is_empty() { return }
    let span = lease_seconds(st); let lease = now + span;
    for name in locks {
        let old = get_prefixed(st, kbuf, "lock.", name);
        let mut l = parse_or_null(old);
        let mut changed = false;
        let mut renew = |p: &mut Value| {
            let due = p["lease"].as_u64().map_or(true, |at| at < now + span / 2); // Locks.heartbeat.half: half the lease or less is left
            if due && gstr(p, "thread", "") == th && gstr(p, "kind", "thread") != "client" { if let Some(o) = p.as_object_mut() { o.insert("lease".into(), serde_json::Value::Number(lease.into())); changed = true; } }
        };
        if let Some(o) = l.as_object_mut() {
            if let Some(h) = o.get_mut("holder") { if !h.is_null() { renew(h); } }
            if let Some(Value::Array(ws)) = o.get_mut("waiters") { for w in ws { renew(w); } }
        }
        if changed && show(&l) != old { out.push(json!({"$": "LockChanged", "name": name, "lock": l, "at": now})); }
    }
}

/// Watchdog.progress.k: the record moves to `now`; a restart-retry count is cleared with it
fn progress_k_buf(st: &State, now: u64, th: &str, reason: &str, out: &mut Vec<Value>, kbuf: &mut String) {
    let l = liveness::progress(&live_buf(st, th, kbuf), now, &take(reason, 240));
    out.push(json!({"$": "SettingSet", "key": liveness::key(th), "value": liveness::write(&l), "at": now}));
    if !get_prefixed(st, kbuf, "restart.retry.", th).is_empty() || num(get_prefixed(st, kbuf, "restart.retry.n.", th)) > 0 {
        out.push(json!({"$": "SettingSet", "key": format!("restart.retry.{th}"), "value": "", "at": now}));
        out.push(json!({"$": "SettingSet", "key": format!("restart.retry.n.{th}"), "value": "0", "at": now}));
    }
    heartbeat_buf(st, now, th, out, kbuf); // B.Locks.heartbeat: the same step also renews the thread's lock leases
}
/// Watchdog.progress: the thread itself (if its record is `precision` stale, or an episode is open), then up to four owners that are
/// at work, each judged by its own record the same way (an owner whose clock is fresh says all its readers need without a rewrite).
/// `moved`: the records this batch has written (the gate reads the state BEFORE the batch, so two of the batch's own outputs would
/// each write otherwise); the first output's reason stands.
fn progress_buf(st: &State, now: u64, th: &str, why: &str, precision: u64, moved: &mut std::collections::HashSet<String>, out: &mut Vec<Value>, kbuf: &mut String) {
    // cap precision to a quarter of the lock lease so even a 1-minute lease (half-lease = 30 s) always gets renewed before lapsing
    let prec = precision.min((lease_seconds(st) / 4).max(1));
    // a thread with no record yet (last 0) writes its first at once: the stall math of a running thread measured from epoch would nudge it on the first tick
    let fresh = |t: &str, kb: &mut String| { let l = live_buf(st, t, kb); l.last == 0 || l.nudged > 0 || now >= l.last.saturating_add(prec) };
    if !moved.contains(th) && fresh(th, kbuf) { progress_k_buf(st, now, th, why, out, kbuf); moved.insert(th.to_string()); }
    let mut p = parent_buf(st, th, kbuf);
    if !p.is_empty() {
        let mut owner_why: Option<String> = None;
        for _ in 0..4 {
            if !moved.contains(&p) && active_buf(st, &p, kbuf) && fresh(&p, kbuf) {
                let w = owner_why.get_or_insert_with(|| format!("owned thread {th}: {why}"));
                progress_k_buf(st, now, &p, w, out, kbuf);
                moved.insert(p.clone());
            }
            p = parent_buf(st, &p, kbuf);
            if p.is_empty() { break }
        }
    }
}
/// Watchdog.after: the progress events for a batch. A batch that already writes a liveness record is the watchdog's own and adds nothing.
pub fn after(st: &State, now: u64, batch: &[Value]) -> Vec<Value> {
    let mut out = vec![];
    if batch.iter().any(|c| gstr(c, "$", "") == "SettingSet" && gstr(c, "key", "").starts_with("liveness.")) { return out }
    let mut moved: std::collections::HashSet<String> = Default::default();
    let mut kbuf = String::with_capacity(48);
    for c in batch {
        if gstr(c, "$", "") == "AskClosed" {
            let th = st.asks.get(gstr(c, "id", "")).map(|a| a.0.clone()).unwrap_or_default();
            if !th.is_empty() { progress_k_buf(st, now, &th, "request resolved", &mut out, &mut kbuf); } // an episode ends: written whatever the clock says
            continue;
        }
        let src = source(c);
        if !src.is_empty() { progress_buf(st, now, owner(&src), &reason(c), PROGRESS_PRECISION, &mut moved, &mut out, &mut kbuf); }
    }
    out
}

// ---- Watchdog.line: streamed output with no committed message ----

fn nonempty(o: &Value, k: &str) -> bool { !gstr(o, k, "").is_empty() }
/// Watchdog.block.content: a block with text, content (a string or a non-empty list) or a tool name
fn block_content(b: &Value) -> bool {
    nonempty(b, "text") || nonempty(b, "content") || !elems(gobj(b, "content")).is_empty() || nonempty(b, "name")
}
/// Watchdog.blocks: any block that is output (for a user line only tool results count)
fn blocks(xs: &[Value], user: bool) -> bool { xs.iter().any(|b| (!user || gstr(b, "type", "") == "tool_result") && block_content(b)) }
/// Whether a provider line carries only extended-thinking output (no assistant text, no tool call, no partial tool JSON).
/// Used so liveness records distinguish silent thinking monologues from concrete tool or text progress.
pub fn line_is_thinking_only(o: &Value) -> bool {
    match gstr(o, "type", "") {
        "stream_event" => {
            let d = gobj(gobj(o, "event"), "delta");
            nonempty(d, "thinking") && !nonempty(d, "text") && !nonempty(d, "partial_json")
        }
        "assistant" => {
            let bs = elems(gobj(gobj(o, "message"), "content"));
            !bs.is_empty() && bs.iter().all(|b| gstr(b, "type", "") == "thinking" && nonempty(b, "thinking"))
        }
        _ => false,
    }
}
fn mcp_tool_item(i: &Value) -> bool {
    gstr(i, "type", "") == "mcp_tool_call" && !gstr(i, "tool", "").trim().is_empty()
}
/// Watchdog.output: a provider line that is real output (text, thinking, partial tool input, a command, a tool call or its output), never a ping or a quota line
pub fn line_is_output(o: &Value) -> bool {
    match gstr(o, "type", "") {
        "assistant" => blocks(elems(gobj(gobj(o, "message"), "content")), false),
        "user" => blocks(elems(gobj(gobj(o, "message"), "content")), true),
        "stream_event" => { let d = gobj(gobj(o, "event"), "delta"); nonempty(d, "text") || nonempty(d, "thinking") || nonempty(d, "partial_json") }
        "item.delta" => nonempty(o, "text"),
        "item.started" => { let i = gobj(o, "item"); nonempty(i, "command") || mcp_tool_item(i) }
        "item.completed" => { let i = gobj(o, "item"); nonempty(i, "text") || nonempty(i, "aggregated_output") || nonempty(i, "command") || mcp_tool_item(i) }
        "item.updated" => nonempty(gobj(o, "item"), "text"),
        _ => false,
    }
}
/// Pure classification of a provider line into a liveness reason (no locks, no `State` access).
/// Returns `None` for non-output lines (pings, usage, metadata, `task_progress`).
pub fn line_why(o: &Value) -> Option<&'static str> {
    if !line_is_output(o) { return None }
    Some(if line_is_thinking_only(o) { "agent thinking" } else { "agent tool or stream output" })
}
/// Prog.is: a progress line of the thread's own agent (a subagent's goes to its log)
pub fn is_progress(o: &Value) -> bool { gstr(o, "type", "") == "system" && gstr(o, "subtype", "") == "task_progress" && gstr(o, "parent_tool_use_id", "").is_empty() }
/// Compute liveness/heartbeat events for a pre-classified `why` string AND, when empty because the
/// thread is within its 5-second freshness window, return `Some(next_due_s)` so callers can cache
/// freshness without acquiring `state.read`.
pub fn line_with_why_due(st: &State, now: u64, th: &str, why: &str) -> (Vec<Value>, Option<u64>) {
    let mut kbuf = String::with_capacity(48);
    let l = live_buf(st, th, &mut kbuf);
    if !(now >= l.last.saturating_add(5) || l.nudged > 0) {
        return (vec![], (l.last > 0).then_some(l.last.saturating_add(5)));
    }
    let mut out = vec![];
    let mut moved: std::collections::HashSet<String> = Default::default();
    progress_buf(st, now, th, why, 5, &mut moved, &mut out, &mut kbuf);
    (out, None)
}
/// Watchdog.line: the thread's record moves at five-second precision on real output, or on a task's progress line that says something new;
/// an open episode ends on the first real output at once. `st` is the current state. The agents lane calls this for each provider line and
/// commits the events it returns.
pub fn line(st: &State, now: u64, th: &str, o: &Value) -> Vec<Value> {
    if let Some(why) = line_why(o) {
        return line_with_why_due(st, now, th, why).0;
    }
    if is_progress(o) {
        let mut kbuf = String::with_capacity(48);
        let id = gstr(o, "task_id", "");
        let rows = get_prefixed(st, &mut kbuf, "bg.", th);
        let known = rows.split('\n').filter(|l| !l.is_empty()).find(|row| row.split('\t').next() == Some(id)).map_or("", |row| row.split('\t').nth(1).unwrap_or(""));
        if gstr(o, "description", "") != known {
            return line_with_why_due(st, now, th, "agent tool or stream output").0;
        }
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fold(lines: &[&str]) -> State { let mut s = State::new(); for l in lines { s.apply_line(l); } s }
    const BASE: [&str; 4] = [r#"{"$":"ProjectCreated","id":"p","title":"p","root":"/r","at":1}"#,
        r#"{"$":"ThreadCreated","id":"t1","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}"#,
        r#"{"$":"ThreadCreated","id":"t2","project":"p","title":"U","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}"#,
        r#"{"$":"TurnChanged","thread":"t1","state":"running","at":2}"#];
    fn m(th: &str, id: &str, role: &str, text: &str) -> Value { json!({"$":"MessagePosted","thread":th,"msg":id,"role":role,"text":text,"at":50}) }

    #[test] fn a_working_owner_is_moved_too_and_an_idle_one_is_not() {
        let st = fold(&[BASE[0], BASE[1], BASE[2], BASE[3], r#"{"$":"TaskDelegated","task":"k","parent":"t2","child":"t1","depth":1,"provider":"claude","model":"","at":3}"#]);
        // t2 has an unfinished child task: at work, so it is moved with "owned thread" as its reason
        let ev = after(&st, 60, &[m("t1", "a1", "assistant", "x")]);
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[1]["key"], "liveness.t2");
        assert!(ev[1]["value"].as_str().unwrap().contains("owned thread t1: agent output"));
        let st = fold(&[BASE[0], BASE[1], BASE[2], BASE[3], r#"{"$":"TaskDelegated","task":"k","parent":"t2","child":"t1","depth":1,"provider":"claude","model":"","at":3}"#, r#"{"$":"TaskStateSet","task":"k","state":"done","summary":""}"#]);
        assert_eq!(after(&st, 60, &[m("t1", "a1", "assistant", "x")]).len(), 1, "a finished task has no owner above it");
    }
    /// A committed batch's progress keeps a 30-second precision (the stall gap is 20 minutes): batches a few seconds apart write
    /// nothing, one past the precision writes, and an open episode (nudged) ends at once. Two outputs of one batch write one record:
    /// the first reason stands.
    #[test] fn a_batchs_progress_is_written_at_thirty_second_precision_and_once_a_batch() {
        let at = |s: u64| format!(r#"{{"$":"SettingSet","key":"liveness.t1","value":"{{\"last\":{s},\"nudged\":0,\"stalled\":false,\"reported\":false,\"reason\":\"r\"}}","at":{s}}}"#);
        let st = fold(&[BASE[0], BASE[1], BASE[3], &at(100)]);
        assert!(after(&st, 110, &[m("t1", "a1", "assistant", "x")]).is_empty(), "inside the precision");
        assert!(after(&st, 129, &[m("t1", "a2", "assistant", "x")]).is_empty());
        let ev = after(&st, 130, &[m("t1", "a3", "assistant", "x")]);
        assert_eq!(ev.len(), 1); assert!(ev[0]["value"].as_str().unwrap().contains(r#""last":130"#));
        let st2 = fold(&[BASE[0], BASE[1], BASE[3], r#"{"$":"SettingSet","key":"liveness.t1","value":"{\"last\":100,\"nudged\":101,\"stalled\":true,\"reported\":false,\"reason\":\"r\"}","at":100}"#]);
        assert_eq!(after(&st2, 105, &[m("t1", "a1", "assistant", "x")]).len(), 1, "an open episode ends at once");
        // two outputs of one batch: one record, the first output's reason
        let st3 = fold(&[BASE[0], BASE[1], BASE[3]]);
        let act = json!({"$":"ActivityLogged","thread":"t1","act":"g1","tone":"tool","kind":"Bash","summary":"ls","at":60});
        let msg = m("t1", "a1", "assistant", "x");
        let ev = after(&st3, 60, &[act, msg]);
        assert_eq!(ev.iter().filter(|e| e["key"] == "liveness.t1").count(), 1);
        assert!(ev[0]["value"].as_str().unwrap().contains("Bash: ls"), "the first output's reason stands");
    }
    fn held(th: &str, lease: u64) -> String { json!({"$":"LockChanged","name":"merge","lock":{"holder":{"id":th,"kind":"thread","thread":th,"note":"","since":1,"lease":lease},"waiters":[],"ready":true},"at":1}).to_string() }
    fn lock_events(ev: &[Value]) -> usize { ev.iter().filter(|e| e["$"] == "LockChanged").count() }
    #[test] fn a_lease_near_expiry_is_renewed_and_a_working_holder_never_goes_stale() {
        let st = fold(&[BASE[0], BASE[1], BASE[3], &held("t1", 1599)]);
        let ev = after(&st, 1000, &[m("t1", "a1", "assistant", "x")]);
        assert_eq!(lock_events(&ev), 1); assert_eq!(ev.iter().find(|e| e["$"] == "LockChanged").unwrap()["lock"]["holder"]["lease"], 2200, "under half left: renewed to now + 20 minutes");
        // a step every 9 minutes for 3 hours: each lease is still running when the next step comes
        let mut st = fold(&[BASE[0], BASE[1], BASE[3], &held("t1", 1000 + 1200)]);
        for k in 1..=20u64 {
            let now = 1000 + k * 540;
            let lease = parse_or_null(&st.get("lock.merge", ""))["holder"]["lease"].as_u64().unwrap();
            assert!(lease > now, "step {k}: the lease {lease} is still running at {now}");
            for e in after(&st, now, &[m("t1", &format!("a{k}"), "assistant", "x")]) { st.apply_line(&e.to_string()); }
        }
    }
    #[test] fn a_clients_or_another_threads_party_is_never_renewed() {
        let lock = r#"{"$":"LockChanged","name":"merge","lock":{"holder":{"id":"c","kind":"thread","thread":"t2","note":"","since":3,"lease":7},"waiters":[{"id":"b","kind":"client","thread":"t1","note":"","since":2,"lease":6},{"id":"w","kind":"work","thread":"t2","note":"","since":3,"lease":0}],"ready":true},"at":1}"#;
        let st = fold(&[BASE[0], BASE[1], BASE[3], lock]);
        for now in [1000, 5000, 100_000] { assert_eq!(lock_events(&after(&st, now, &[m("t1", "a1", "assistant", "x")])), 0, "at {now}: t1 works, but none of these parties is its own"); }
    }
    #[test] fn codex_mcp_tool_call_counts_as_output() {
        assert!(line_is_output(&json!({"type":"item.started","item":{"id":"i1","type":"mcp_tool_call","server":"backplane","tool":"kicad_sim"}})));
        assert!(line_is_output(&json!({"type":"item.completed","item":{"id":"i1","type":"mcp_tool_call","server":"backplane","tool":"kicad_sim","status":"completed"}})));
        assert!(!line_is_output(&json!({"type":"item.started","item":{"id":"i1","type":"mcp_tool_call","server":"backplane","tool":""}})));
        assert!(!line_is_output(&json!({"type":"item.started","item":{"id":"i1","type":"mcp_tool_call","server":"backplane","tool":"   "}})));
        assert!(!line_is_output(&json!({"type":"item.completed","item":{"id":"i1","type":"mcp_tool_call","server":"backplane","tool":""}})));
        assert!(!line_is_output(&json!({"type":"item.started","item":{"id":"i1","type":"other","tool":"kicad_sim"}})));
    }
}
