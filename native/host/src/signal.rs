//! The thread signal: what a sidebar dot and status word say (src/core/signal `Signal.index`, `Signal.name`,
//! `Signal.display.name`). The index is a pure function of threads, tasks, settings, queues and asks.
//! Values: bits 1 = actual work, 2 = needs the person; 3 = both; 4 settled; 5 finished; 6 waiting (active only through
//! owned work or children's); 7 waiting (finished or idle with something still out).
use crate::shelf::{shelf_of, Shelf};
use crate::state::{State, Thread, Turn};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

pub fn compose(blocked: bool, active: bool, settled: bool) -> u8 {
    match (blocked, active, settled) { (true, true, _) => 3, (true, false, _) => 2, (false, true, _) => 1, (false, false, true) => 4, (false, false, false) => 0 }
}
/// Signal.done: a finished thread (last turn completed, nothing queued) that has nothing else to show
pub fn done(finished: bool, n: u8) -> u8 { if finished && n == 0 { 5 } else { n } }
pub fn bits(n: u8) -> u8 { if n < 4 { n } else if n == 6 { 1 } else { 0 } }
pub fn waits_is(n: u8) -> bool { n == 6 || n == 7 }
pub fn active(n: u8) -> bool { bits(n) % 2 == 1 }
pub fn blocked(n: u8) -> bool { bits(n) >= 2 }
pub fn merge(a: u8, b: u8) -> u8 { (if active(a) || active(b) { 1 } else { 0 }) + (if blocked(a) || blocked(b) { 2 } else { 0 }) }
/// Signal.out.k: idle (0) or finished (5) with work out waits (7)
pub fn out_k(out: bool, n: u8) -> u8 { if out && (n == 0 || n == 5) { 7 } else { n } }
/// Signal.waits: active (1) with its own turn not running waits (6) on the work it started or its children's
pub fn waits(n: u8, running: bool) -> u8 { if n == 1 && !running { 6 } else { n } }
/// Signal.name: the word, which is also the colour everywhere
pub fn name(n: u8) -> &'static str {
    if blocked(n) { "blocked" } else if waits_is(n) { "waiting" } else if active(n) { "active" } else if n == 4 { "settled" } else if n == 5 { "finished" } else { "inactive" }
}
/// Signal.shown.k: how the last turn ended can say more than the signal
pub fn shown_k(name: &'static str, turn: Turn, pending: u64) -> &'static str {
    match turn { Turn::Interrupted if name == "inactive" => "stopped", Turn::Failed if name == "blocked" && pending == 0 => "failed", _ => name }
}
/// Signal.dot.name: a failed turn keeps the interaction colour with its own truthful name
pub fn dot_name(name: &'static str, turn: Turn, pending: u64) -> &'static str { if shown_k(name, turn, pending) == "failed" { "failed" } else { name } }

fn held(q: &[(String, String)]) -> bool { q.iter().any(|(id, _)| id.starts_with("fallback:held:")) }

/// Liveness.read: the stalled flag of "liveness.<thread>"
pub fn stalled(st: &State, id: &str) -> bool {
    if !st.pebble.is_stalled(id) {
        return false;
    }
    st.threads.get(id).is_some_and(|t| !t.archived && !t.deleted)
}

/// The setting `<prefix><id>`, its key written into `key` (one buffer for a whole pass over the threads).
fn setting_in<'a>(st: &'a State, key: &mut String, prefix: &str, id: &str) -> &'a str { key.clear(); key.push_str(prefix); key.push_str(id); st.settings.get(key.as_str()).map(|s| s.as_str()).unwrap_or("") }

/// Signal.own via PebbleIndex: O(1), zero allocations, zero BTreeMap lookups.
fn own_pebble(st: &State, id: &str, t: &Thread) -> u8 {
    if t.deleted { return 0 }
    let owned = st.pebble.has_active_bg(id) || st.pebble.has_watching_watch(id);
    let q: &[(String, String)] = st.queue.get(id).map(|v| v.as_slice()).unwrap_or(&[]);
    let is_blocked = t.turn == Turn::Failed
        || t.pending > 0
        || st.pebble.has_open_ask(id)
        || st.pebble.has_auth_wait(id)
        || st.pebble.has_secret_ask(id)
        || held(q);
    let is_active = owned || (t.turn == Turn::Running && !is_blocked);
    let settled = shelf_of(t) == Shelf::Settled;
    let base = done(t.turn == Turn::Completed && q.is_empty(), compose(is_blocked, is_active, settled));
    let out = st.pebble.active_task_count(id) > 0
        || st.pebble.has_nonempty_bg(id)
        || st.pebble.has_nonempty_watch(id)
        || st.pebble.has_order_wait(id);
    out_k(out, base)
}

/// Signal for a single thread, identical to `signal::index(st).get(id).copied()`, computed in O(reachable descendants)
/// instead of O(all threads) by walking only active task children and non-bot launched children via `PebbleIndex`.
pub fn of_thread(st: &State, id: &str) -> Option<u8> {
    let t = st.threads.get(id)?;
    Some(of_thread_ref(st, id, t))
}

/// Same as `of_thread` when the caller already holds `&Thread`, avoiding a `st.threads` HashMap lookup.
pub fn of_thread_ref(st: &State, id: &str, t: &Thread) -> u8 {
    let val = own_pebble(st, id, t);
    let mut combined = bits(val);
    let is_bot = |x: &str| st.bot_threads_has(x) || st.bots_nav.values().any(|b| b.thread == x);
    let has_tasks = st.pebble.task_active_children(id).is_some();
    let has_launches = st.pebble.launch_children(id).is_some() && !is_bot(id);
    if combined < 3 && (has_tasks || has_launches) {
        let mut visited: std::collections::HashSet<&str> = std::collections::HashSet::new();
        visited.insert(id);
        let mut stack: Vec<&str> = vec![id];
        while let Some(u) = stack.pop() {
            if combined == 3 { break }
            if let Some(kids) = st.pebble.task_active_children(u) {
                for c in kids.keys() {
                    let cs = c.as_str();
                    if let Some(ct) = st.threads.get(cs) {
                        if visited.insert(cs) {
                            combined |= bits(own_pebble(st, cs, ct));
                            if combined == 3 { break }
                            stack.push(cs);
                        }
                    }
                }
            }
            if combined == 3 { break }
            if st.pebble.launch_children(u).is_some() && !is_bot(u) {
                if let Some(kids) = st.pebble.launch_children(u) {
                    for c in kids {
                        let cs = c.as_str();
                        if let Some(ct) = st.threads.get(cs) {
                            if visited.insert(cs) {
                                combined |= bits(own_pebble(st, cs, ct));
                                if combined == 3 { break }
                                stack.push(cs);
                            }
                        }
                    }
                }
            }
        }
    }
    let merged = merge(val, combined);
    let pre_waits = if bits(val) != merged { merged } else { val };
    waits(pre_waits, t.turn == Turn::Running)
}

/// Signal.index: every thread's signal. Own values first, then bits flow from children (delegated tasks, launches) to their parents.
pub fn index(st: &State) -> HashMap<String, u8> {
    let mut ids: Vec<&String> = st.threads.keys().collect(); ids.sort();
    let mut m: HashMap<String, u8> = HashMap::with_capacity(ids.len());
    for id in &ids { m.insert((*id).clone(), own_pebble(st, id, &st.threads[*id])); }
    // edges child -> parents (newest edge first, as Signal.edge prepends)
    let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut tasks: Vec<_> = st.tasks.values().filter(|t| !t.2).collect();
    tasks.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    for (p, c, _, _) in tasks {
        if st.threads.contains_key(c.as_str()) && st.threads.contains_key(p.as_str()) {
            parents.entry(c.as_str()).or_default().insert(0, p.as_str());
        }
    }
    let is_bot = |id: &str| st.bot_threads_has(id) || st.bots_nav.values().any(|b| b.thread == id);
    for (k, v) in st.settings_prefix("launch.") {
        let Some(id) = k.strip_prefix("launch.") else { continue };
        let by = v.get(1..).unwrap_or("");
        if !by.is_empty() && st.threads.contains_key(id) && st.threads.contains_key(by) && !is_bot(by) {
            parents.entry(id).or_default().insert(0, by);
        }
    }
    // drain: each node can acquire each of two bits once, so three visits per node suffice (the fuel also stops malformed cycles)
    // Only seed nodes that actually have parents to propagate to.
    if !parents.is_empty() {
        let mut queue: VecDeque<&str> = ids.iter().map(|s| s.as_str()).filter(|id| parents.contains_key(id)).collect();
        let mut fuel = 3 * ids.len();
        while fuel > 0 {
            let Some(id) = queue.pop_front() else { break };
            fuel -= 1;
            let Some(ps) = parents.get(id) else { continue };
            let b = bits(m[id]);
            if b == 0 { continue }
            for &p in ps {
                let old = m.get(p).copied().unwrap_or(0); let value = merge(old, b);
                if bits(old) != value {
                    if let Some(v) = m.get_mut(p) { *v = value; } else { m.insert(p.to_string(), value); }
                    if parents.contains_key(p) { queue.push_front(p); }
                }
            }
        }
    }
    // Signal.waits: active (1) with its own turn not running waits (6) on the work it started or its children's
    for id in &ids { if let Some(v) = m.get_mut(id.as_str()) { *v = waits(*v, st.threads[*id].turn == Turn::Running); } }
    m
}

/// Signal.display.name: "stalled" when the liveness overlay says so, else the dot's word
pub fn display_name(st: &State, n: u8, id: &str) -> &'static str {
    match st.threads.get(id) {
        Some(t) => display_name_of_thread(st, n, id, t),
        None => name(n),
    }
}

/// Same as `display_name` when the caller already holds `&Thread`, avoiding a `st.threads` HashMap lookup.
#[inline]
pub fn display_name_of_thread(st: &State, n: u8, id: &str, t: &Thread) -> &'static str {
    if !t.archived && !t.deleted && st.pebble.is_stalled(id) {
        return "stalled";
    }
    let w = dot_name(name(n), t.turn, t.pending);
    // A thread actively running its own turn with no open prompt/approval/secret of its own is working, not blocked.
    if w == "blocked" && t.turn == Turn::Running && !crate::state::visible::wants_person_of_thread(st, id, t) {
        "active"
    } else {
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fold(lines: &[&str]) -> State { let mut s = State::new(); for l in lines { s.apply_line(l); } s }
    const PC: &str = r#"{"$":"ProjectCreated","id":"p1","title":"proj","root":"/r","at":10}"#;
    fn tc(id: &str) -> String { format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":11}}"#) }

    // ---- laws, restated ----
    #[test] fn signal_finished_named() { assert_eq!(name(done(true, 0)), "finished"); }
    #[test] fn signal_finished_keeps_rest() { assert_eq!([1, 2, 3, 4].map(|n| done(true, n)), [1, 2, 3, 4]); }
    #[test] fn signal_finished_needs_completed() { for n in 0..=255u8 { assert_eq!(done(false, n), n); } }
    #[test] fn signal_finished_quiet() { assert!(!(active(5) || blocked(5))); }
    #[test] fn signal_waiting_named() { assert_eq!([name(6), name(7)], ["waiting", "waiting"]); }
    #[test] fn signal_waiting_active() { assert_eq!([active(6), blocked(6), active(7), blocked(7)], [true, false, false, false]); }
    #[test] fn signal_waiting_not_finished() { assert_eq!([out_k(true, done(true, 0)), out_k(true, 0)], [7, 7]); }
    #[test] fn signal_waiting_keeps_rest() { assert_eq!([1, 2, 3, 4].map(|n| out_k(true, n)), [1, 2, 3, 4]); }
    #[test] fn signal_waiting_turn_over() { assert_eq!([waits(1, false), waits(1, true), waits(3, false)], [6, 1, 3]); }
    #[test] fn signal_failed_dot_truthful() { assert_eq!(dot_name("blocked", Turn::Failed, 0), "failed"); }
    #[test] fn signal_asked_dot_stays_blocked() { assert_eq!(dot_name("blocked", Turn::Failed, 1), "blocked"); }
    #[test] fn signal_failed_display_name() {
        let s = fold(&[&tc("t"), r#"{"$":"TurnChanged","thread":"t","state":"failed","at":2}"#]); assert_eq!(display_name(&s, 2, "t"), "failed");
    }
    #[test] fn signal_pending_display_blocked() {
        let s = fold(&[&tc("t"), r#"{"$":"TurnChanged","thread":"t","state":"failed","at":2}"#, r#"{"$":"PendingChanged","thread":"t","count":1,"at":3}"#]); assert_eq!(display_name(&s, 2, "t"), "blocked");
    }
    #[test] fn the_value_table_names_its_words() {
        for (n, w) in [(0, "inactive"), (1, "active"), (2, "blocked"), (3, "blocked"), (4, "settled"), (5, "finished"), (6, "waiting"), (7, "waiting")] { assert_eq!(name(n), w, "n={n}"); }
        assert_eq!((bits(6), bits(7), bits(4), bits(5), bits(3)), (1, 0, 0, 0, 3));
        assert_eq!(merge(5, 1), 1); assert_eq!(merge(0, 2), 2); assert_eq!(merge(1, 2), 3);
    }
    #[test] fn failure_and_stop_keep_their_own_words() {
        assert_eq!(dot_name("blocked", Turn::Failed, 0), "failed"); assert_eq!(dot_name("blocked", Turn::Failed, 1), "blocked");
        assert_eq!(dot_name("inactive", Turn::Interrupted, 0), "inactive"); assert_eq!(shown_k("inactive", Turn::Interrupted, 0), "stopped");
    }
    #[test] fn a_running_thread_is_active_and_a_completed_one_finished_then_waiting_when_work_is_out() {
        let s = fold(&[PC, &tc("t1"), r#"{"$":"TurnChanged","thread":"t1","state":"running","at":12}"#]);
        assert_eq!(index(&s)["t1"], 1);
        let s = fold(&[PC, &tc("t1"), r#"{"$":"TurnChanged","thread":"t1","state":"completed","at":12}"#]); assert_eq!(index(&s)["t1"], 5);
        let s = fold(&[PC, &tc("t1"), r#"{"$":"TurnChanged","thread":"t1","state":"completed","at":12}"#, r#"{"$":"WorkSet","thread":"t1","kind":"bg","rows":"a\tx","at":13}"#]);
        assert_eq!(index(&s)["t1"], 6, "a running background row is owned work; the turn is over, so it waits");
        assert_eq!(display_name(&s, index(&s)["t1"], "t1"), "waiting");
    }
    #[test] fn an_open_ask_blocks_and_a_failed_turn_without_one_is_failed() {
        let s = fold(&[PC, &tc("t1"), r#"{"$":"AskOpened","id":"a1","thread":"t1","kind":"approval","tool":"Bash","detail":"","options":"","at":12}"#]);
        assert_eq!(name(index(&s)["t1"]), "blocked");
        let s = fold(&[PC, &tc("t1"), r#"{"$":"TurnChanged","thread":"t1","state":"failed","at":12}"#]);
        assert_eq!(display_name(&s, index(&s)["t1"], "t1"), "failed");
    }
    #[test] fn a_child_task_lights_its_parent_and_a_finished_one_does_not() {
        let d = r#"{"$":"TaskDelegated","task":"k1","parent":"t1","child":"t2","depth":1,"provider":"claude","model":"","at":12}"#;
        let s = fold(&[PC, &tc("t1"), &tc("t2"), d, r#"{"$":"TurnChanged","thread":"t2","state":"running","at":13}"#]);
        let ix = index(&s); assert_eq!(ix["t2"], 1); assert_eq!(name(ix["t1"]), "waiting");
        let s = fold(&[PC, &tc("t1"), &tc("t2"), d, r#"{"$":"TurnChanged","thread":"t2","state":"running","at":13}"#, r#"{"$":"TaskStateSet","task":"k1","state":"done","summary":"","at":14}"#]);
        assert_eq!(index(&s)["t1"], 0);
    }
    #[test] fn running_bot_or_thread_is_active_not_blocked_until_it_asks_the_person() {
        // Bub (bot thread) launched a child thread that later failed; Bub itself is actively running a turn.
        let bot = r#"{"$":"BotSet","id":"b1","name":"Bub","thread":"tbub","look":"a","color":"blue","about":"","created":10,"at":10}"#;
        let launch = r#"{"$":"ThreadLaunched","id":"tchild","by":"tbub","report":true,"at":12}"#;
        let s = fold(&[
            PC, &tc("tbub"), &tc("tchild"), bot, launch,
            r#"{"$":"TurnChanged","thread":"tchild","state":"failed","at":13}"#,
            r#"{"$":"TurnChanged","thread":"tbub","state":"running","at":14}"#,
        ]);
        let ix = index(&s);
        assert_eq!(display_name(&s, ix["tbub"], "tbub"), "active", "running bot must not inherit blocked from a failed launched thread");

        // When Bub itself opens an ask or secret request while running, it genuinely becomes blocked.
        let ask_open = r#"{"$":"AskOpened","id":"a1","thread":"tbub","kind":"question","tool":"ask_user","detail":"?","options":"","at":15}"#;
        let s_ask = fold(&[
            PC, &tc("tbub"), &tc("tchild"), bot, launch,
            r#"{"$":"TurnChanged","thread":"tchild","state":"failed","at":13}"#,
            r#"{"$":"TurnChanged","thread":"tbub","state":"running","at":14}"#,
            ask_open,
        ]);
        let ix = index(&s_ask);
        assert_eq!(display_name(&s_ask, ix["tbub"], "tbub"), "blocked");

        // Once the ask is answered and the turn is still running, Bub returns to active (never stale blocked).
        let ask_close = r#"{"$":"AskClosed","id":"a1","answer":"yes","at":16}"#;
        let s_resumed = fold(&[
            PC, &tc("tbub"), &tc("tchild"), bot, launch,
            r#"{"$":"TurnChanged","thread":"tchild","state":"failed","at":13}"#,
            r#"{"$":"TurnChanged","thread":"tbub","state":"running","at":14}"#,
            ask_open, ask_close,
        ]);
        let ix = index(&s_resumed);
        assert_eq!(display_name(&s_resumed, ix["tbub"], "tbub"), "active");

        // Same transition for a secret request.
        let sec_open = r#"{"$":"SettingSet","key":"secret.ask.k1","value":"{\"thread\":\"tbub\",\"purpose\":\"token\"}","at":17}"#;
        let sec_close = r#"{"$":"SettingSet","key":"secret.ask.k1","value":"","at":18}"#;
        let s_sec = fold(&[PC, &tc("tbub"), bot, r#"{"$":"TurnChanged","thread":"tbub","state":"running","at":14}"#, sec_open]);
        let ix = index(&s_sec);
        assert_eq!(display_name(&s_sec, ix["tbub"], "tbub"), "blocked");
        let s_sec_done = fold(&[PC, &tc("tbub"), bot, r#"{"$":"TurnChanged","thread":"tbub","state":"running","at":14}"#, sec_open, sec_close]);
        let ix = index(&s_sec_done);
        assert_eq!(display_name(&s_sec_done, ix["tbub"], "tbub"), "active");

        // Even for a non-bot parent thread with a delegated child that has an open ask: while parent's own turn runs, it is active; once parent finishes, it shows blocked.
        let d = r#"{"$":"TaskDelegated","task":"k1","parent":"t1","child":"t2","depth":1,"provider":"claude","model":"","at":12}"#;
        let child_ask = r#"{"$":"AskOpened","id":"ac","thread":"t2","kind":"approval","tool":"Bash","detail":"","options":"","at":13}"#;
        let s_par_run = fold(&[PC, &tc("t1"), &tc("t2"), d, child_ask, r#"{"$":"TurnChanged","thread":"t1","state":"running","at":14}"#]);
        assert_eq!(display_name(&s_par_run, index(&s_par_run)["t1"], "t1"), "active");
        let s_par_done = fold(&[PC, &tc("t1"), &tc("t2"), d, child_ask, r#"{"$":"TurnChanged","thread":"t1","state":"completed","at":15}"#]);
        assert_eq!(display_name(&s_par_done, index(&s_par_done)["t1"], "t1"), "blocked");
    }

    #[test] fn of_thread_matches_index_across_tasks_launches_bots_cycles_and_work() {
        let mut s = State::new();
        s.apply(&serde_json::json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/r","at":1}));
        for i in 0..20 {
            s.apply(&serde_json::json!({"$":"ThreadCreated","id":format!("t{i}"),"project":"p1","title":format!("T{i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":10 + i}));
        }
        // Bot thread, active & terminal tasks, launches (both from bot and non-bot), and a cycle
        s.apply(&serde_json::json!({"$":"BotSet","id":"b1","name":"Bot","thread":"t0","look":"a","color":"blue","about":"","created":10,"at":10}));
        s.apply(&serde_json::json!({"$":"ThreadLaunched","id":"t1","by":"t0","report":true,"at":20}));
        s.apply(&serde_json::json!({"$":"ThreadLaunched","id":"t2","by":"t3","report":true,"at":21}));
        s.apply(&serde_json::json!({"$":"TaskDelegated","task":"k1","parent":"t3","child":"t4","depth":1,"provider":"claude","model":"","at":22}));
        s.apply(&serde_json::json!({"$":"TaskDelegated","task":"k2","parent":"t4","child":"t5","depth":2,"provider":"claude","model":"","at":23}));
        // Cycle: t6 -> t7 -> t6 via active tasks
        s.apply(&serde_json::json!({"$":"TaskDelegated","task":"k3","parent":"t6","child":"t7","depth":1,"provider":"claude","model":"","at":24}));
        s.apply(&serde_json::json!({"$":"TaskDelegated","task":"k4","parent":"t7","child":"t6","depth":1,"provider":"claude","model":"","at":25}));
        // Terminal task should not propagate
        s.apply(&serde_json::json!({"$":"TaskDelegated","task":"k5","parent":"t8","child":"t9","depth":1,"provider":"claude","model":"","at":26}));
        s.apply(&serde_json::json!({"$":"TaskStateSet","task":"k5","state":"done","summary":"ok","at":27}));
        // Diverse states
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"t1","state":"failed","at":30}));
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"t2","state":"running","at":31}));
        s.apply(&serde_json::json!({"$":"AskOpened","id":"a1","thread":"t5","kind":"approval","tool":"Bash","detail":"","options":"","at":32}));
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"t3","state":"completed","at":33}));
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"t6","state":"completed","at":34}));
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"t7","state":"running","at":35}));
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"t9","state":"running","at":36}));
        s.apply(&serde_json::json!({"$":"WorkSet","thread":"t10","kind":"bg","rows":"a\tworking","at":37}));
        s.apply(&serde_json::json!({"$":"WorkSet","thread":"t11","kind":"bg","rows":"a\t\u{1}ended:0","at":38}));
        s.apply(&serde_json::json!({"$":"WorkSet","thread":"t12","kind":"watch","rows":"w\twatching","at":39}));
        s.apply(&serde_json::json!({"$":"WorkSet","thread":"t13","kind":"watch","rows":"w\tlaunching","at":40}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"auth.wait.t14","value":"1","at":41}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"order.wait.t15","value":"1","at":42}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"secret.ask.s1","value":"{\"thread\":\"t16\",\"purpose\":\"k\"}","at":43}));
        s.apply(&serde_json::json!({"$":"ThreadSettled","thread":"t17","at":44}));
        s.apply(&serde_json::json!({"$":"ThreadDeleted","thread":"t18","at":45}));
        let ix = index(&s);
        for id in s.threads.keys() {
            assert_eq!(of_thread(&s, id), ix.get(id).copied(), "mismatch for thread {id}");
        }
        assert_eq!(of_thread(&s, "nonexistent"), None);
    }
}
