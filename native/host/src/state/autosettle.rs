//! Automatic settling: which completed, idle threads settle by themselves, and
//! which wake subscriptions end. Pure: the caller hands the folded `State` and the time, and commits the events returned.
//! The legacy upgrade (`Auto.upgrade`, `autosettle.version` below "1") is ported too: until it has run, a launched thread's report receipts are
//! read from the launch mails the log holds (`ext.reports`, `Auto.old.reports`), and `upgrade` turns them into `autosettle.delivery.*` and sets
//! the version, as hub does at start. The tick runs it first on such a home.
use super::ext::Sum;
use super::json::*;
use crate::state::{FastMap, FastSet, Override, State, Thread, Turn};
use crate::shelf::{shelf_of, Shelf};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::HashMap;

fn lines(text: &str) -> Vec<&str> { text.split('\n').filter(|l| !l.is_empty()).collect() }
fn num_setting(st: &State, key: &str, fallback: u64) -> u64 { nat_read(&st.get(key, "")).unwrap_or(fallback) }
/// Auto.seconds: minutes (at most a year) as seconds
fn seconds(st: &State, key: &str, fallback_min: u64) -> u64 { num_setting(st, key, fallback_min).min(525600) * 60 }

fn improvement(th: &str) -> bool {
    th.strip_prefix("improvement-").map_or(false, |k| k.chars().count() == 32 && k.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)))
}
/// Auto.seed.id: the prompt id a task-backed child was started with ("t<stamp>-<seq>" has "m<stamp>-<seq+1>")
fn seed_id(known: bool, th: &str) -> String {
    if !known { return String::new() }
    let Some(rest) = th.strip_prefix('t') else { return String::new() };
    let ps: Vec<&str> = rest.split('-').collect();
    if ps.len() != 2 { return String::new() }
    match (nat_read(ps[0]), nat_read(ps[1])) { (Some(_), Some(n)) => format!("m{}-{}", ps[0], n + 1), _ => String::new() }
}
#[inline]
fn get_prefixed<'a>(st: &'a State, pre: &str, th: &str, kbuf: &mut String) -> &'a str {
    kbuf.clear();
    kbuf.push_str(pre);
    kbuf.push_str(th);
    st.settings.get(kbuf.as_str()).map_or("", String::as_str)
}
#[inline]
fn num_setting_ref(st: &State, pre: &str, th: &str, kbuf: &mut String) -> u64 {
    nat_read(get_prefixed(st, pre, th, kbuf)).unwrap_or(0)
}
fn seed_for_ref<'a>(st: &'a State, th: &str, workers: &FastMap<&str, &str>, kbuf: &mut String) -> Cow<'a, str> {
    let v = get_prefixed(st, "autosettle.seed.", th, kbuf);
    if !v.is_empty() {
        return Cow::Borrowed(v);
    }
    if improvement(th) {
        Cow::Owned(format!("improvement-request-{}", &th[12..]))
    } else {
        Cow::Owned(seed_id(workers.contains_key(th), th))
    }
}
/// Auto.direct.seed: the seed message is not the person's own word
fn direct_seed(id: &str, text_is_direct: bool, seed: &str) -> bool { if !seed.is_empty() && id == seed { false } else { text_is_direct } }

/// Launch.by: who launched a thread (the setting launch.<id> is the report flag and then the launcher)
fn launch_by<'a>(st: &'a State, th: &str) -> &'a str { st.pebble.launch_parent(th) }

pub struct Index<'a> {
    workers: FastMap<&'a str, &'a str>,
    owned: FastSet<Cow<'a, str>>,
    work: FastSet<&'a str>,
    working: FastSet<&'a str>,
}

/// Handoffs keep owners live but do not reopen settled threads. Open children
/// are already covered by tasks for ownership and are added separately for wakes.
fn working_ids<'a>(st: &'a State, mut handoff: impl FnMut(&'a str)) -> FastSet<&'a str> {
    let mut ids: FastSet<_> = st.pebble.busy_turn_threads()
        .chain(st.pebble.nonempty_bg_threads())
        .chain(st.pebble.nonempty_watch_threads())
        .chain(st.pebble.order_waits()).collect();
    for (id, working) in st.pebble.queued_threads() {
        if working { ids.insert(id); } else { handoff(id); }
    }
    ids
}

/// Auto.index: workers (tasks' children), the threads that hold something open, and the owners those pull in
pub fn index<'a>(st: &'a State) -> Index<'a> {
    let mut live: FastSet<Cow<'a, str>> = FastSet::default();
    let mut parents: FastMap<&'a str, &'a str> = FastMap::with_capacity_and_hasher(st.tasks.len(), Default::default());
    for (id, (p, c, terminal, _)) in &st.tasks {
        if !(*terminal && st.ext.delivered.contains(id)) {
            live.insert(Cow::Borrowed(c.as_str()));
            live.insert(Cow::Borrowed(p.as_str()));
        }
        parents.insert(c.as_str(), p.as_str());
    }
    let mut kbuf = String::with_capacity(64);
    // locks: holder and waiters (O(active_locks) via PebbleIndex)
    for name in st.pebble.active_lock_names() {
        kbuf.clear();
        kbuf.push_str("lock.");
        kbuf.push_str(name);
        let l = parse_or_null(st.settings.get(kbuf.as_str()).map_or("", String::as_str));
        if let h @ (Value::Object(_) | Value::String(_) | Value::Bool(_) | Value::Number(_) | Value::Array(_)) = gobj(&l, "holder") {
            let th = gstr(h, "thread", "");
            if !th.is_empty() { live.insert(Cow::Owned(th.to_string())); }
        }
        for w in elems(gobj(&l, "waiters")) {
            let th = gstr(w, "thread", "");
            if !th.is_empty() { live.insert(Cow::Owned(th.to_string())); }
        }
    }
    for th in st.pebble.open_ask_threads() { live.insert(Cow::Borrowed(th)); }
    for th in st.pebble.secret_ask_threads() { live.insert(Cow::Borrowed(th)); }
    let working = working_ids(st, |th| { live.insert(Cow::Borrowed(th)); });
    live.extend(working.iter().copied().map(Cow::Borrowed));
    let mut work = FastSet::default();
    for th in st.pebble.nonempty_bg_threads() {
        for row in get_prefixed(st, "bg.", th, &mut kbuf).split('\n').filter(|l| !l.is_empty()) {
            work.insert(row.split('\t').next().unwrap_or(""));
        }
    }
    for th in st.pebble.nonempty_watch_threads() {
        for row in get_prefixed(st, "watch.", th, &mut kbuf).split('\n').filter(|l| !l.is_empty()) {
            work.insert(row.split('\t').next().unwrap_or(""));
        }
    }
    // wake subscriptions: thread waits link, work waits keep the subscriber live while the work runs, unknown kinds hold
    let mut links: FastMap<String, Vec<String>> = FastMap::default();
    for (_, v) in st.settings_prefix("wakes.by.") {
        if v.is_empty() { continue }
        for id in lines(v) {
            kbuf.clear();
            kbuf.push_str("wake.");
            kbuf.push_str(id);
            let o = parse_or_null(st.settings.get(kbuf.as_str()).map_or("", String::as_str));
            let (kind, target, by) = (gstr(&o, "kind", ""), gstr(&o, "target", ""), gstr(&o, "by", ""));
            match kind {
                "thread" => links.entry(target.to_string()).or_default().insert(0, by.to_string()),
                "work" => if work.contains(target) && !by.is_empty() { live.insert(Cow::Owned(by.to_string())); },
                "file" | "pr" => {}
                _ => if !by.is_empty() { live.insert(Cow::Owned(by.to_string())); }
            }
        }
    }
    let mut owned: FastSet<Cow<'a, str>> = FastSet::with_capacity_and_hasher(live.len(), Default::default());
    let mut pending: Vec<Cow<'a, str>> = live.into_iter().collect();
    while let Some(id) = pending.pop() {
        if id.is_empty() || owned.contains(id.as_ref()) { continue }
        let by = launch_by(st, id.as_ref());
        let par = if !by.is_empty() { by } else { parents.get(id.as_ref()).copied().unwrap_or("") };
        if !par.is_empty() { pending.push(Cow::Borrowed(par)); }
        if let Some(ns) = links.remove(id.as_ref()) {
            pending.extend(ns.into_iter().map(Cow::Owned));
        }
        owned.insert(id);
    }
    Index { workers: parents, owned, work, working }
}

/// Auto.allow: a completed, idle, read, reported, quiet thread on the active shelf with no override settles
pub fn allow(turn: Turn, work: bool, ask: bool, unread: bool, delivered: bool, quiet: bool, shelf: Shelf, o: Override) -> bool {
    turn == Turn::Completed && !work && !ask && !unread && delivered && quiet && shelf == Shelf::Active && o == Override::None
}
/// Auto.wake.active.kind: a subscription that still holds its subscriber (work and thread waits while the target owns work; file and pr
/// subscriptions are passive; unknown kinds are held)
fn wake_active_kind(kind: &str, target: &str, work: &FastSet<&str>, owned: &FastSet<Cow<'_, str>>) -> bool {
    match kind { "work" => work.contains(target), "thread" => owned.contains(target), "file" | "pr" => false, _ => true }
}
/// Auto.expired.work: a work dependency whose target is no longer running work, past the worker grace
pub fn expired_work(kind: &str, live: bool, old: bool) -> bool { kind == "work" && !live && old }

#[derive(Clone, Copy)]
struct SettleCfg {
    idle: u64,
    personal_window: u64,
    settle_done: bool,
    v1: bool,
}
impl SettleCfg {
    fn from_state(st: &State) -> Self {
        Self {
            idle: seconds(st, "settle.idle.minutes", 15),
            personal_window: seconds(st, "settle.personal.minutes", 0),
            settle_done: st.settings.get("settle.done").map(String::as_str) == Some("on"),
            v1: st.settings.get("autosettle.version").map(String::as_str) == Some("1"),
        }
    }
}

#[inline]
fn worker(st: &State, th: &str, ix: &Index) -> bool {
    th.starts_with("run")
        || th.starts_with("mailcoord-")
        || improvement(th)
        || ix.workers.contains_key(th)
        || !launch_by(st, th).is_empty()
        || st.pebble.has_thread_parent(th)
}
fn addr(st: &State, by: &str) -> String {
    if let Some((bot, _)) = st.bot_threads.iter().find(|(_, t)| t.as_str() == by) { return format!("bot:{bot}") }
    if by.is_empty() || by == "person" || by == "you" { "person".into() } else if by == "backplane" { "backplane".into() } else if by.contains(':') { by.into() } else { format!("thread:{by}") }
}
/// Auto.report: a launched thread reports back to its launcher before it settles
fn reported_fast(st: &State, th: &str, sum: Option<&Sum>, activity: u64, v1: bool, kbuf: &mut String) -> bool {
    let by = launch_by(st, th);
    if by.is_empty() { return true }
    let lv = get_prefixed(st, "launch.", th, kbuf);
    if !(lv.starts_with('1') && lv.chars().count() > 1) { return true }
    let after = activity.max(sum.map_or(0, |s| s.output_at));
    let rep = get_prefixed(st, "autosettle.report.", th, kbuf);
    if !rep.is_empty() && nat_read(rep).unwrap_or(0) >= after { return true }
    let report = sum.and_then(|s| s.sent.get(by).copied()).unwrap_or(0);
    let a = addr(st, by);
    kbuf.clear();
    kbuf.push_str("autosettle.delivery.");
    kbuf.push_str(th);
    kbuf.push('\t');
    kbuf.push_str(&a);
    let delivery = st.settings.get(kbuf.as_str()).and_then(|v| nat_read(v)).unwrap_or(0);
    // Auto.old.reports: before the migration the launch mails themselves are the receipts
    let mail = if !v1 {
        kbuf.clear();
        kbuf.push_str(th);
        kbuf.push('\t');
        kbuf.push_str(&a);
        st.ext.reports.get(kbuf.as_str()).copied().unwrap_or(0)
    } else { 0 };
    report.max(mail.max(delivery)) >= after
}
fn snooze(st: &State, th: &str) -> u64 { st.snooze_until.get(th).copied().unwrap_or(0) }

/// Auto.due + earliest deadline timestamp when `due` could become true if state does not change (`u64::MAX` if never).
fn due_or_next_cfg(st: &State, th: &str, t: &Thread, now: u64, ix: &Index, cfg: &SettleCfg, kbuf: &mut String) -> (bool, u64) {
    if !(t.turn == Turn::Completed && shelf_of(t) == Shelf::Active && t.override_ == Override::None) { return (false, u64::MAX) }
    if t.pending > 0 || ix.owned.contains(th) { return (false, u64::MAX) }
    let w = worker(st, th, ix);
    let window = if w {
        if cfg.idle == 0 { return (false, u64::MAX) }
        if st.pebble.is_autosettle_unread(th) {
            let sum = st.ext.sum.get(th);
            let personal = sum.is_some_and(|s| !s.person.is_empty() && {
                let seed = seed_for_ref(st, th, &ix.workers, kbuf);
                s.person.iter().any(|id| direct_seed(id, true, &seed))
            });
            if personal { return (false, u64::MAX) }
            let audience = get_prefixed(st, "autosettle.audience.", th, kbuf);
            if audience == "person" || (!sum.is_some_and(|s| s.found) && audience.is_empty()) {
                return (false, u64::MAX);
            }
        }
        cfg.idle
    } else {
        if !cfg.settle_done && cfg.personal_window == 0 { return (false, u64::MAX) }
        if st.pebble.is_autosettle_unread(th) { return (false, u64::MAX) }
        let win = if cfg.settle_done { cfg.idle } else { cfg.personal_window };
        if win == 0 { return (false, u64::MAX) }
        win
    };
    let sum = st.ext.sum.get(th);
    if !reported_fast(st, th, sum, t.activity, cfg.v1, kbuf) {
        return (false, u64::MAX);
    }
    let sum_quiet = sum.map_or(0, |s| s.quiet);
    let quiet = num_setting_ref(st, "autosettle.quiet.", th, kbuf);
    let deadline = sum_quiet.max(t.activity).max(quiet.max(snooze(st, th))).saturating_add(window);
    (now >= deadline, deadline)
}

/// Auto.due: the thread settles now
pub fn due(st: &State, th: &str, t: &Thread, now: u64, ix: &Index) -> bool {
    let cfg = SettleCfg::from_state(st);
    let mut kbuf = String::with_capacity(64);
    due_or_next_cfg(st, th, t, now, ix, &cfg, &mut kbuf).0
}

/// Auto.go: ThreadSettled for the threads that are due, plus earliest settle deadline across non-settled candidates.
fn settles_with_due(st: &State, now: u64, ix: &Index) -> (Vec<Value>, u64) {
    let cfg = SettleCfg::from_state(st);
    if cfg.idle == 0 && cfg.personal_window == 0 {
        return (Vec::new(), u64::MAX);
    }
    let mut out = Vec::new();
    let mut next_due = u64::MAX;
    let mut kbuf = String::with_capacity(64);
    for (th, t) in &st.threads {
        let (is_due, deadline) = due_or_next_cfg(st, th, t, now, ix, &cfg, &mut kbuf);
        if is_due {
            out.push(json!({"$": "ThreadSettled", "id": th, "manual": false, "at": now}));
        } else if deadline < next_due {
            next_due = deadline;
        }
    }
    (out, next_due)
}

fn settles(st: &State, now: u64, ix: &Index) -> Vec<Value> {
    settles_with_due(st, now, ix).0
}
/// Auto.upgrade: on a home below version 1, the settles by the old (mail) receipts, the receipts of threads still on a shelf kept as
/// `autosettle.delivery.*`, and the version. Nothing at version 1.
pub fn upgrade(st: &State, now: u64) -> Vec<Value> {
    if st.get("autosettle.version", "") == "1" { return vec![] }
    let ix = index(st);
    let mut out = settles(st, now, &ix);
    let mut rs: Vec<(&String, &u64)> = st.ext.reports.iter().collect(); rs.sort();
    for (key, at) in rs {
        let th = key.split('\t').next().unwrap_or("");
        let blank = Thread::blank(); let t = st.threads.get(th).unwrap_or(&blank);
        if matches!(shelf_of(t), Shelf::Active | Shelf::Pinned | Shelf::Snoozed) { out.push(set_ev(format!("autosettle.delivery.{key}"), at.to_string(), now)); }
    }
    out.push(set_ev("autosettle.version".into(), "1".into(), now));
    out
}

/// Auto.changes: ThreadSettled for the threads that are due, WakeDropped for the subscriptions that ended,
/// plus the earliest timestamp `next_due` at which any settle or wake expiry could fire if `st` does not change.
pub fn changes_with_due(st: &State, now: u64) -> (Vec<Value>, u64) {
    let ix = index(st);
    changes_with_due_indexed(st, now, &ix)
}

/// The minute tick shares one pass over busy threads, queues and work rows.
pub(super) fn tick_with_due(st: &State, now: u64) -> (Vec<Value>, u64) {
    let ix = index(st);
    let (mut events, due) = changes_with_due_indexed(st, now, &ix);
    events.extend(post_for(st, now, ix.working));
    (events, due)
}

fn changes_with_due_indexed(st: &State, now: u64, ix: &Index<'_>) -> (Vec<Value>, u64) {
    let (mut out, mut next_due) = settles_with_due(st, now, ix);
    let window = seconds(st, "settle.idle.minutes", 15);
    let mut kbuf = String::with_capacity(64);
    for (key, val) in st.settings_prefix("wakes.by.") {
        if val.is_empty() { continue }
        let th = &key[9..];
        let blank = Thread::blank(); let t = st.threads.get(th).unwrap_or(&blank);
        let retired = shelf_of(t) == Shelf::Settled && t.turn == Turn::Completed && !ix.owned.contains(th);
        for id in lines(val) {
            kbuf.clear();
            kbuf.push_str("wake.");
            kbuf.push_str(id);
            let o = parse_or_null(st.settings.get(kbuf.as_str()).map_or("", String::as_str));
            let (kind, target) = (gstr(&o, "kind", ""), gstr(&o, "target", ""));
            let active = wake_active_kind(kind, target, &ix.work, &ix.owned);
            let old = window > 0 && now >= gnat(&o, "created", now).saturating_add(window);
            let drop = if retired { !active } else { expired_work(kind, ix.work.contains(target), old) };
            if drop {
                out.push(json!({"$": "WakeDropped", "id": id, "at": now}));
            } else if !retired && kind == "work" && !ix.work.contains(target) && window > 0 {
                let created = gnat(&o, "created", u64::MAX);
                if created < u64::MAX {
                    next_due = next_due.min(created.saturating_add(window));
                }
            }
        }
    }
    (out, next_due)
}

/// Auto.changes: ThreadSettled for the threads that are due, WakeDropped for the subscriptions that ended
pub fn changes(st: &State, now: u64) -> Vec<Value> {
    changes_with_due(st, now).0
}

fn put(m: &mut HashMap<String, u64>, th: &str, at: u64) { let e = m.entry(th.to_string()).or_insert(0); *e = (*e).max(at); }
fn set_ev(key: String, value: String, at: u64) -> Value { json!({"$": "SettingSet", "key": key, "value": value, "at": at}) }
fn improvement_seed(th: &str) -> String { if improvement(th) { format!("improvement-request-{}", &th[12..]) } else { String::new() } }

/// Shelve.tick.post (as Shelve.auto.tick keeps it, only the wakes): a settled thread that works again wakes, unless its project is dormant. A manual
/// settle holds until a message came after it; an automatic one never holds against work. `working` is Lifecycle.working: a turn, a pending ask
/// count, a queued message, unfinished child tasks or rows.
pub fn tick_post(st: &State, now: u64) -> Vec<Value> {
    post_for(st, now, working_ids(st, |_| {}))
}

fn post_for<'a>(st: &'a State, now: u64, mut cands: FastSet<&'a str>) -> Vec<Value> {
    for (id, &n) in &st.ext.kids_open {
        if n > 0 { cands.insert(id.as_str()); }
    }
    if cands.is_empty() { return vec![] }
    let mut woke: Vec<&str> = Vec::new();
    let mut kbuf = String::with_capacity(48);
    for id in cands {
        let Some(t) = st.threads.get(id) else { continue };
        if shelf_of(t) != Shelf::Settled { continue }
        if t.override_ == Override::ForcedSettled && t.unsettled_at <= t.settled_at { continue }
        kbuf.clear();
        kbuf.push_str("project.dormant.");
        kbuf.push_str(&t.project);
        if st.settings.get(kbuf.as_str()).map(String::as_str) == Some("on") { continue }
        woke.push(id);
    }
    woke.sort_unstable();
    woke.into_iter().map(|id| json!({"$": "ThreadWoke", "id": id, "at": now})).collect()
}

/// Shelve.auto.messages: a settled thread reopens (ThreadWoke) when a message is posted to it, unless the settle is a manual one made after the message,
/// the batch settles it again (Shelve.held: a ThreadSettled or ThreadMerged for it), or the message was already posted (Shelve.input.seen). `pre` is the
/// state before the batch; `list` the batch as it stands. The step's own wakes (Shelve.step: a turn starting, work out again...) are not ported yet.
pub fn reopen(pre: &State, list: &[Value]) -> Vec<Value> {
    let mut out = vec![];
    for c in list {
        if gstr(c, "$", "") != "MessagePosted" { continue }
        let (th, id, at) = (gstr(c, "thread", ""), gstr(c, "msg", ""), gnat(c, "at", 0));
        let Some(t) = pre.threads.get(th) else { continue };
        if shelf_of(t) != Shelf::Settled { continue }
        let recent = if t.override_ == Override::ForcedSettled { at >= t.settled_at } else { true };
        let held = list.iter().any(|x| matches!(gstr(x, "$", ""), "ThreadSettled" | "ThreadMerged") && gstr(x, "id", "") == th);
        let seen = pre.ext.sum.get(th).map_or(false, |s| s.recent_msgs.iter().any(|m| m == id));
        if recent && !held && !seen { out.push(json!({"$": "ThreadWoke", "id": th, "at": at})); }
    }
    out
}

/// Auto.read: the person read the thread's newest reply (it opened in a viewer): the mark that stops it counting as unread. `st` is current.
pub fn read(st: &State, th: &str, now: u64) -> Vec<Value> {
    let o = st.get(&format!("autosettle.output.{th}"), "");
    let output = if o.is_empty() { st.ext.sum.get(th).map_or(String::new(), |s| s.output.clone()) } else { o };
    if !output.is_empty() && output != st.get(&format!("autosettle.read.{th}"), "") { vec![set_ev(format!("autosettle.read.{th}"), output, now)] } else { vec![] }
}

/// Auto.message.metadata: what a committed change leaves behind for the settle decision. `st` is the state before the change.
pub fn metadata(st: &State, c: &Value) -> Vec<Value> {
    let at = gnat(c, "at", 0);
    match gstr(c, "$", "") {
        "TaskDelegated" => { let child = gstr(c, "child", ""); vec![set_ev(format!("autosettle.seed.{child}"), seed_id(true, child), at)] }
        "MessagePosted" => {
            let (th, id) = (gstr(c, "thread", ""), gstr(c, "msg", ""));
            match gstr(c, "role", "") {
                "user" => {
                    let seed = st.get(&format!("autosettle.seed.{th}"), &improvement_seed(th));
                    let personal = direct_seed(id, super::ext::direct(id, gstr(c, "text", "")), &seed);
                    if personal || st.get(&format!("autosettle.audience.{th}"), "").is_empty() {
                        vec![set_ev(format!("autosettle.audience.{th}"), if personal { "person" } else { "worker" }.into(), at)]
                    } else { vec![] }
                }
                "assistant" => vec![set_ev(format!("autosettle.output.{th}"), id.into(), at)],
                _ => vec![],
            }
        }
        _ => vec![],
    }
}
/// Auto.quiet.collect + Auto.quiet.changes: a thread's quiet mark moves to the time of a change that shows it is alive.
/// `st` is the state before the batch. Sorted by thread for a stable order.
pub fn quiet(st: &State, batch: &[Value]) -> Vec<Value> {
    let mut m: HashMap<String, u64> = HashMap::new();
    let lock_parties = |m: &mut HashMap<String, u64>, l: &Value, at: u64| {
        if !matches!(gobj(l, "holder"), Value::Null) { put(m, gstr(gobj(l, "holder"), "thread", ""), at); }
        for w in elems(gobj(l, "waiters")) { put(m, gstr(w, "thread", ""), at); }
    };
    for c in batch {
        let at = gnat(c, "at", 0);
        match gstr(c, "$", "") {
            "MessagePosted" | "PendingChanged" => put(&mut m, gstr(c, "thread", ""), at),
            "WorkSet" => { let (th, kind) = (gstr(c, "thread", ""), gstr(c, "kind", "")); if gstr(c, "rows", "") != st.get(&format!("{kind}.{th}"), "") { put(&mut m, th, at); } }
            "TaskStateSet" | "TaskDelivered" => {
                let id = gstr(c, "task", "");
                let (p, ch) = st.tasks.get(id).map(|t| (t.0.clone(), t.1.clone())).unwrap_or_default();
                put(&mut m, &p, at); put(&mut m, &ch, at);
            }
            "AskClosed" => { let id = gstr(c, "id", ""); if let Some((th, _)) = st.asks.get(id) { put(&mut m, th, at); } }
            "WakeDropped" => { let by = gstr(&parse_or_null(&st.get(&format!("wake.{}", gstr(c, "id", "")), "")), "by", "").to_string(); put(&mut m, &by, at); }
            "LockChanged" => {
                let old = parse_or_null(&st.get(&format!("lock.{}", gstr(c, "name", "")), ""));
                lock_parties(&mut m, &old, at); lock_parties(&mut m, gobj(c, "lock"), at);
            }
            _ => {}
        }
    }
    let mut out: Vec<(String, u64)> = m.into_iter().filter(|(th, at)| !th.is_empty() && *at > num_setting(st, &format!("autosettle.quiet.{th}"), 0)).collect();
    out.sort();
    out.into_iter().map(|(th, at)| set_ev(format!("autosettle.quiet.{th}"), at.to_string(), at)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    const TURNS: [Turn; 5] = [Turn::Idle, Turn::Running, Turn::Completed, Turn::Interrupted, Turn::Failed];
    const SHELVES: [Shelf; 5] = [Shelf::Pinned, Shelf::Active, Shelf::Settled, Shelf::Hidden, Shelf::Snoozed];
    const OVERRIDES: [Override; 3] = [Override::None, Override::ForcedSettled, Override::ForcedActive];
    const B: [bool; 2] = [false, true];
    fn each(f: impl Fn(bool, bool, bool, bool)) { for a in B { for b in B { for c in B { for d in B { f(a, b, c, d) } } } } }

    #[test] fn autosettle_owned_work_held() { for t in TURNS { each(|a, u, d, q| { for s in SHELVES { for o in OVERRIDES { assert!(!allow(t, true, a, u, d, q, s, o)); } } }); } }
    #[test] fn autosettle_pending_ask_held() { each(|u, d, q, _| assert!(!allow(Turn::Completed, false, true, u, d, q, Shelf::Active, Override::None))); }
    #[test] fn autosettle_unread_held() { each(|d, q, _, _| assert!(!allow(Turn::Completed, false, false, true, d, q, Shelf::Active, Override::None))); }
    #[test] fn autosettle_failed_held() { each(|w, a, u, d| for q in B { assert!(!allow(Turn::Failed, w, a, u, d, q, Shelf::Active, Override::None)); }); }
    #[test] fn autosettle_interrupted_held() { each(|w, a, u, d| for q in B { assert!(!allow(Turn::Interrupted, w, a, u, d, q, Shelf::Active, Override::None)); }); }
    #[test] fn autosettle_report_held() { for q in B { assert!(!allow(Turn::Completed, false, false, false, false, q, Shelf::Active, Override::None)); } }
    #[test] fn autosettle_grace_held() { assert!(!allow(Turn::Completed, false, false, false, true, false, Shelf::Active, Override::None)); }
    #[test] fn autosettle_ready() { assert!(allow(Turn::Completed, false, false, false, true, true, Shelf::Active, Override::None)); }
    #[test] fn autosettle_allow_needs_every_other_condition() { // beyond the laws: only the one input combination settles
        let mut ok = 0;
        for t in TURNS { for s in SHELVES { for o in OVERRIDES { each(|w, a, u, d| for q in B { if allow(t, w, a, u, d, q, s, o) { assert!(t == Turn::Completed && s == Shelf::Active && o == Override::None && !w && !a && !u && d && q); } }); ok += 1; } } }
        assert_eq!(ok, 75);
    }
    #[test] fn autosettle_delegation_seed_not_personal() {
        for text in ["", "hello", "[message from person@box] hi", "More work"] { assert!(!direct_seed("m100-4", super::super::ext::direct("m100-4", text), "m100-4")); }
    }
    #[test] fn autosettle_human_followup_is_personal() { assert!(direct_seed("human-followup", super::super::ext::direct("human-followup", "More work"), "m100-4")); }
    #[test] fn autosettle_finished_work_wake_not_running() {
        let none = FastSet::default();
        for owned in [FastSet::default(), [Cow::Borrowed("ended")].into_iter().collect(), [Cow::Borrowed("x")].into_iter().collect()] { assert!(!wake_active_kind("work", "ended", &none, &owned)); }
    }
    #[test] fn autosettle_live_thread_wake_held() {
        let owned: FastSet<Cow<'_, str>> = [Cow::Borrowed("t")].into_iter().collect();
        assert!(wake_active_kind("thread", "t", &FastSet::default(), &owned));
    }
    #[test] fn autosettle_live_work_subscription_never_expires() { for old in B { assert!(!expired_work("work", true, old)); } }
    #[test] fn autosettle_active_file_subscription_never_expires() { for live in B { for old in B { assert!(!expired_work("file", live, old)); } } }
    #[test] fn a_settled_thread_that_works_wakes_unless_its_project_is_dormant() {
        let mk = |id: &str, p: &str| format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"{p}","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}}"#);
        let mut st = State::new();
        for l in [mk("auto", "p"), mk("manual", "p"), mk("msg", "p"), mk("idle", "p"), mk("dorm", "pd"), mk("queued", "p")] { st.apply_line(&l); }
        for (id, manual, at) in [("auto", false, 5), ("manual", true, 5), ("msg", true, 5), ("idle", false, 5), ("dorm", false, 5), ("queued", false, 5)] {
            st.apply_line(&format!(r#"{{"$":"ThreadSettled","id":"{id}","manual":{manual},"at":{at}}}"#));
        }
        for id in ["auto", "manual", "msg", "dorm"] { st.apply_line(&format!(r#"{{"$":"TurnChanged","thread":"{id}","state":"running","at":6}}"#)); }
        st.apply_line(r#"{"$":"TurnQueued","thread":"queued","msg":"q1","text":"x","at":6}"#);
        st.apply_line(r#"{"$":"MessagePosted","thread":"msg","msg":"m9","role":"user","text":"more","at":7}"#); // after the manual settle: it gives way
        st.apply_line(r#"{"$":"SettingSet","key":"project.dormant.pd","value":"on","at":1}"#);
        let woke: Vec<String> = tick_post(&st, 50).iter().map(|e| e["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(woke, vec!["auto".to_string(), "msg".to_string(), "queued".to_string()], "auto (never holds), msg (a message after the manual settle), queued; not manual (no message since), idle, or dormant");
    }
    #[test] fn the_legacy_upgrade_turns_launch_mails_into_receipts_and_sets_the_version() {
        let mk = |id: &str| format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}}"#);
        let mut st = State::new();
        for l in [mk("boss"), mk("w1"), mk("w2")] { st.apply_line(&l); }
        for w in ["w1", "w2"] {
            st.apply_line(&format!(r#"{{"$":"ThreadLaunched","id":"{w}","by":"boss","report":true,"at":2}}"#));
            st.apply_line(&format!(r#"{{"$":"MessagePosted","thread":"{w}","msg":"m{w}","role":"user","text":"go","at":3}}"#));
            st.apply_line(&format!(r#"{{"$":"MessagePosted","thread":"{w}","msg":"a{w}","role":"assistant","text":"done","at":4}}"#));
            st.apply_line(&format!(r#"{{"$":"TurnChanged","thread":"{w}","state":"completed","at":5}}"#));
            st.apply_line(&format!(r#"{{"$":"SettingSet","key":"autosettle.read.{w}","value":"a{w}","at":5}}"#));
        }
        // w1's launch mail came after its activity (a receipt), w2 has none
        st.apply_line(r#"{"$":"MailPosted","id":"t:w1:lr-1","conv":"c","from":"thread:w1","to":"thread:boss","kind":"launch","ref":"","want":"","head":"","size":0,"at":9}"#);
        st.apply_line(r#"{"$":"MailPosted","id":"t:w1:x","conv":"c","from":"thread:w1","to":"thread:boss","kind":"fyi","ref":"","want":"","head":"","size":0,"at":99}"#); // not a launch mail
        let up = upgrade(&st, 100_000);
        let settled: Vec<&str> = up.iter().filter(|e| e["$"] == "ThreadSettled").map(|e| e["id"].as_str().unwrap()).collect();
        assert_eq!(settled, vec!["w1"], "w2 never reported; w1's launch mail is its receipt");
        assert!(up.iter().any(|e| e["key"] == "autosettle.delivery.w1\tthread:boss" && e["value"] == "9"));
        assert_eq!(up.last().unwrap()["key"], "autosettle.version"); assert_eq!(up.last().unwrap()["value"], "1");
        st.apply_line(r#"{"$":"SettingSet","key":"autosettle.version","value":"1","at":9}"#);
        assert!(upgrade(&st, 100_000).is_empty(), "nothing at version 1");
        assert!(!changes(&st, 100_000).iter().any(|e| e["id"] == "w1" && e["$"] == "ThreadSettled"), "at version 1 the mail is no longer read: only the delivery setting counts, and it is not set here");
    }
    /// A pinned thread is the person's fixed row under its project: the clock never settles it, however long it is quiet. Unpinned, it settles as any other.
    #[test] fn a_pinned_thread_never_settles_by_the_clock_and_unpinned_it_does() {
        let mut st = State::new();
        for l in [r#"{"$":"ThreadCreated","id":"t1","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}"#,
            r#"{"$":"SettingSet","key":"autosettle.version","value":"1","at":1}"#, r#"{"$":"SettingSet","key":"settle.personal.minutes","value":"60","at":1}"#,
            r#"{"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"go","at":3}"#, r#"{"$":"MessagePosted","thread":"t1","msg":"a1","role":"assistant","text":"done","at":4}"#,
            r#"{"$":"TurnChanged","thread":"t1","state":"completed","at":5}"#, r#"{"$":"SettingSet","key":"autosettle.read.t1","value":"a1","at":5}"#] { assert!(st.apply_line(l), "{l}"); }
        let settles = |st: &State, now: u64| changes(st, now).iter().any(|e| e["$"] == "ThreadSettled" && e["id"] == "t1");
        assert!(!settles(&st, 600), "inside its grace"); assert!(settles(&st, 100_000), "read, complete and quiet: the clock settles it");
        st.apply_line(r#"{"$":"ThreadPinned","id":"t1","pinned":true,"at":10}"#);
        for now in [100_000, 10_000_000, 4_000_000_000] { assert!(!settles(&st, now), "pinned: never by the clock ({now})"); }
        st.apply_line(r#"{"$":"ThreadPinned","id":"t1","pinned":false,"at":40}"#);
        assert!(settles(&st, 100_000), "unpinned: the clock settles it again, as it does the rest");
        st.apply_line(r#"{"$":"ThreadPinned","id":"t1","pinned":true,"at":50}"#); st.apply_line(r#"{"$":"ThreadSettled","id":"t1","manual":true,"at":60}"#);
        assert_eq!(shelf_of(&st.threads["t1"]), Shelf::Settled, "by hand it settles, pinned or not");
    }
    #[test] fn a_message_reopens_a_settled_thread_unless_held_seen_or_older_than_a_manual_settle() {
        let mk = |id: &str| format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}}"#);
        let mut st = State::new();
        for id in ["auto", "manual", "active", "seen"] { st.apply_line(&mk(id)); }
        st.apply_line(r#"{"$":"MessagePosted","thread":"seen","msg":"dup","role":"user","text":"x","at":2}"#);
        for (id, manual) in [("auto", false), ("manual", true), ("seen", false)] { st.apply_line(&format!(r#"{{"$":"ThreadSettled","id":"{id}","manual":{manual},"at":10}}"#)); }
        let m = |th: &str, id: &str, at: u64| json!({"$":"MessagePosted","thread":th,"msg":id,"role":"assistant","text":"x","at":at});
        let woke = |l: &[Value]| reopen(&st, l).iter().map(|e| e["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(woke(&[m("auto", "a1", 11), m("active", "a2", 11), m("seen", "dup", 11), m("manual", "a3", 9), m("manual", "a4", 10)]), vec!["auto", "manual"], "auto: yes; active: not settled; seen: already posted; manual before its settle: no; at its settle second: yes");
        assert!(woke(&[m("auto", "a1", 11), json!({"$":"ThreadSettled","id":"auto","manual":false,"at":11})]).is_empty(), "the batch settles it again: held");
        assert!(woke(&[m("ghost", "a1", 11)]).is_empty());
    }
    #[test] fn auto_read_marks_the_newest_reply_once() {
        let mut st = State::new();
        st.apply_line(r#"{"$":"MessagePosted","thread":"t1","msg":"a1","role":"assistant","text":"x","at":5}"#);
        let ev = read(&st, "t1", 9); assert_eq!(ev.len(), 1);
        assert_eq!((ev[0]["key"].as_str(), ev[0]["value"].as_str()), (Some("autosettle.read.t1"), Some("a1")));
        st.apply(&ev[0]); assert!(read(&st, "t1", 10).is_empty());
        assert!(read(&st, "nothing", 10).is_empty());
    }
    /// Naive O(T log T) reference implementation of `tick_post` for parity & benchmark verification.
    fn tick_post_naive(st: &State, now: u64) -> Vec<Value> {
        let working_ref = |id: &str, t: &Thread| -> bool {
            let rows = |k: &str| st.get(&format!("{k}{id}"), "").split('\n').filter(|l| !l.is_empty()).count();
            let waiting = st.queue.get(id).map_or(false, |q| q.iter().any(|(m, _)| !m.starts_with("handoff:")));
            let busy = super::super::ext::open_kids(st, id) + rows("bg.") + rows("watch.") + if st.get(&format!("order.wait.{id}"), "").is_empty() { 0 } else { 1 };
            t.turn == Turn::Running || t.pending > 0 || waiting || busy > 0
        };
        let mut out: Vec<(&String, &Thread)> = st.threads.iter().filter(|(_, t)| {
            if shelf_of(t) != Shelf::Settled { return false }
            if t.override_ == Override::ForcedSettled { t.unsettled_at > t.settled_at } else { true }
        }).collect();
        out.sort_by(|a, b| a.0.cmp(b.0));
        out.into_iter().filter(|(id, t)| working_ref(id, t) && st.get(&format!("project.dormant.{}", t.project), "") != "on")
            .map(|(id, _)| json!({"$": "ThreadWoke", "id": id, "at": now})).collect()
    }
    #[test]
    fn lean_startup_trim_removes_cold_work_from_ownership_and_wakes() {
        let mut st = State::new();
        st.lean = true;
        for id in ["run-cold", "mailcoord-old", "run-live"] {
            assert!(st.apply(&json!({"$":"ThreadCreated","id":id,"project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})));
            assert!(st.apply(&json!({"$":"ThreadSettled","id":id,"manual":false,"at":10})));
            for pre in ["bg.", "watch.", "order.wait.", "mail.private.owner."] {
                assert!(st.apply(&json!({"$":"SettingSet","key":format!("{pre}{id}"),"value":"work"})));
            }
        }
        st.rebuild_pebble_index();
        assert_eq!(tick_post(&st, 20).len(), 3);
        st.trim_cold_run_settings(&["run-cold".into(), "mailcoord-old".into()].into_iter().collect());
        assert_eq!(tick_post(&st, 20), tick_post_naive(&st, 20));
        assert_eq!(tick_post(&st, 20), [json!({"$":"ThreadWoke","id":"run-live","at":20})]);
        let ix = index(&st);
        assert!(ix.owned.contains("run-live"));
        for id in ["run-cold", "mailcoord-old"] {
            assert!(!ix.owned.contains(id));
            assert_eq!(st.get(&format!("mail.private.owner.{id}"), ""), "work");
        }
    }
    #[test] fn tick_post_inverted_parity_all_working_sources() {
        let mut st = State::new();
        let mk = |id: &str, p: &str| format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"{p}","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}}"#);
        let ids = ["t_run", "t_pend", "t_queue", "t_handoff", "t_kid", "t_kid_child", "t_bg", "t_watch", "t_order", "t_dorm", "t_forced_held", "t_forced_lapsed", "t_active", "t_del", "t_idle"];
        for id in ids {
            let p = if id == "t_dorm" { "pd" } else { "p" };
            assert!(st.apply_line(&mk(id, p)));
        }
        st.apply_line(r#"{"$":"SettingSet","key":"project.dormant.pd","value":"on","at":1}"#);
        for id in ids {
            if id == "t_active" { continue }
            let manual = matches!(id, "t_forced_held" | "t_forced_lapsed");
            assert!(st.apply_line(&format!(r#"{{"$":"ThreadSettled","id":"{id}","manual":{manual},"at":10}}"#)));
        }
        assert!(st.apply_line(r#"{"$":"TurnChanged","thread":"t_run","state":"running","at":11}"#));
        assert!(st.apply_line(r#"{"$":"PendingChanged","thread":"t_pend","count":2,"at":11}"#));
        assert!(st.apply_line(r#"{"$":"TurnQueued","thread":"t_queue","msg":"q1","text":"hi","at":11}"#));
        assert!(st.apply_line(r#"{"$":"TurnQueued","thread":"t_handoff","msg":"handoff:fork","text":"hi","at":11}"#));
        assert!(st.apply_line(r#"{"$":"TaskDelegated","task":"tk1","parent":"t_kid","child":"t_kid_child","depth":1,"at":11}"#));
        assert!(st.apply_line(r#"{"$":"WorkSet","thread":"t_bg","kind":"bg","rows":"w1\trunning","at":11}"#));
        assert!(st.apply_line(r#"{"$":"WorkSet","thread":"t_watch","kind":"watch","rows":"w2\twatching","at":11}"#));
        assert!(st.apply_line(r#"{"$":"SettingSet","key":"order.wait.t_order","value":"1","at":11}"#));
        assert!(st.apply_line(r#"{"$":"TurnChanged","thread":"t_dorm","state":"running","at":11}"#));
        assert!(st.apply_line(r#"{"$":"TurnChanged","thread":"t_forced_held","state":"running","at":11}"#));
        assert!(st.apply_line(r#"{"$":"TurnChanged","thread":"t_forced_lapsed","state":"running","at":11}"#));
        assert!(st.apply_line(r#"{"$":"MessagePosted","thread":"t_forced_lapsed","msg":"m1","role":"user","text":"go","at":12}"#));
        assert!(st.apply_line(r#"{"$":"TurnChanged","thread":"t_active","state":"running","at":11}"#));
        assert!(st.apply_line(r#"{"$":"TurnChanged","thread":"t_del","state":"running","at":11}"#));
        assert!(st.apply_line(r#"{"$":"ThreadDeleted","id":"t_del","at":12}"#));

        assert_eq!(tick_post(&st, 100), tick_post_naive(&st, 100), "inverted tick_post must match naive O(T log T) exactly");
        let woke = tick_post(&st, 100);
        assert_eq!(woke.iter().map(|e| e["id"].as_str().unwrap()).collect::<Vec<_>>(),
            ["t_bg", "t_forced_lapsed", "t_kid", "t_order", "t_pend", "t_queue", "t_run", "t_watch"]);
        // Also verify parity after rebuild_pebble_index (checkpoint reload path).
        st.rebuild_pebble_index();
        assert_eq!(tick_post(&st, 100), woke);
        for event in [
            json!({"$":"TurnQueued","thread":"t_handoff","msg":"q2","text":"queued"}),
            json!({"$":"QueueTakenOne","thread":"t_handoff","msg":"q2"}),
            json!({"$":"QueueTaken","thread":"t_queue"}),
            json!({"$":"PendingChanged","thread":"t_run","count":1}),
            json!({"$":"TurnChanged","thread":"t_run","state":"completed","at":13}),
            json!({"$":"PendingChanged","thread":"t_run","count":0}),
            json!({"$":"WorkSet","thread":"t_bg","kind":"bg","rows":"\n"}),
            json!({"$":"SettingSet","key":"watch.t_watch","value":""}),
            json!({"$":"SettingSet","key":"order.wait.t_order","value":""}),
            json!({"$":"TaskStateSet","task":"tk1","state":"done","summary":""}),
        ] {
            assert!(st.apply(&event), "{event}");
            assert_eq!(tick_post(&st, 100), tick_post_naive(&st, 100), "{event}");
            let (mut events, due) = changes_with_due(&st, 100);
            events.extend(tick_post_naive(&st, 100));
            assert_eq!(tick_with_due(&st, 100), (events, due));
        }
    }
}
