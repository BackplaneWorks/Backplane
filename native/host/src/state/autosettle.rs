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
fn seed_for_ref<'a>(st: &'a State, th: &str, kbuf: &mut String) -> Cow<'a, str> {
    let v = get_prefixed(st, "autosettle.seed.", th, kbuf);
    if !v.is_empty() {
        return Cow::Borrowed(v);
    }
    if improvement(th) {
        Cow::Owned(format!("improvement-request-{}", &th[12..]))
    } else {
        Cow::Owned(seed_id(is_task_child_any(st, th), th))
    }
}
#[inline]
fn is_task_child_any(st: &State, th: &str) -> bool {
    if th.is_empty() {
        st.tasks.values().any(|(_, c, _, _)| c.is_empty())
    } else {
        st.pebble.is_task_child(th)
    }
}
/// Auto.direct.seed: the seed message is not the person's own word
fn direct_seed(id: &str, text_is_direct: bool, seed: &str) -> bool { if !seed.is_empty() && id == seed { false } else { text_is_direct } }

/// Launch.by: who launched a thread (the setting launch.<id> is the report flag and then the launcher)
fn launch_by<'a>(st: &'a State, th: &str) -> &'a str { st.pebble.launch_parent(th) }

struct ParsedWake<'a> {
    th: &'a str,
    id: &'a str,
    kind: &'a str,
    target: &'a str,
    /// `u64::MAX` when `"created"` is absent or invalid (matching `gnat(&o, "created", ...)`).
    created: u64,
}

pub struct Index<'a> {
    owned: FastSet<Cow<'a, str>>,
    work: FastSet<&'a str>,
    working: FastSet<&'a str>,
    parsed_wakes: Vec<ParsedWake<'a>>,
}

/// Static settle-candidate predicate matching `due_or_next_cfg` (independent of `now`, `cfg`, and `ix.owned`),
/// evaluated against an explicit `PebbleIndex` so `PebbleIndex::rebuild_from` can populate `settle_cands` in one pass.
pub(crate) fn is_settle_cand_with(st: &State, pebble: &crate::state::pebble::PebbleIndex, th: &str, t: &Thread) -> bool {
    if !(t.turn == Turn::Completed
        && shelf_of(t) == Shelf::Active
        && t.override_ == Override::None
        && t.pending == 0)
    {
        return false;
    }
    if !pebble.is_autosettle_unread(th) {
        return true;
    }
    let is_task_child = if th.is_empty() {
        st.tasks.values().any(|(_, c, _, _)| c.is_empty())
    } else {
        pebble.is_task_child(th)
    };
    let is_worker = th.starts_with("run")
        || th.starts_with("mailcoord-")
        || improvement(th)
        || is_task_child
        || !pebble.launch_parent(th).is_empty()
        || pebble.has_thread_parent(th);
    if !is_worker {
        return false;
    }
    let mut kbuf = String::with_capacity(24 + th.len());
    let sum = st.ext.sum.get(th);
    let personal = sum.is_some_and(|s| {
        !s.person.is_empty() && {
            let v = get_prefixed(st, "autosettle.seed.", th, &mut kbuf);
            let seed: Cow<'_, str> = if !v.is_empty() {
                Cow::Borrowed(v)
            } else if improvement(th) {
                Cow::Owned(format!("improvement-request-{}", &th[12..]))
            } else {
                Cow::Owned(seed_id(is_task_child, th))
            };
            s.person.iter().any(|id| direct_seed(id, true, &seed))
        }
    });
    if personal {
        return false;
    }
    let audience = get_prefixed(st, "autosettle.audience.", th, &mut kbuf);
    if audience == "person" || (!sum.is_some_and(|s| s.found) && audience.is_empty()) {
        return false;
    }
    true
}

#[inline]
pub(crate) fn is_settle_cand(st: &State, th: &str, t: &Thread) -> bool {
    is_settle_cand_with(st, &st.pebble, th, t)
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
    for (p, c) in st.pebble.undelivered_tasks() {
        live.insert(Cow::Borrowed(c));
        live.insert(Cow::Borrowed(p));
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
    let mut links: FastMap<&'a str, Vec<&'a str>> = FastMap::default();
    let mut parsed_wakes: Vec<ParsedWake<'a>> = Vec::new();
    if st.pebble.has_any_wakes_by() {
        for th in st.pebble.wakes_by_nonempty() {
            let v = get_prefixed(st, "wakes.by.", th, &mut kbuf);
            if v.is_empty() { continue }
            for id in lines(v) {
                let (kind, target, by, created) = match st.pebble.parsed_wake(id) {
                    Some(w) => (w.kind.as_str(), w.target.as_str(), w.by.as_str(), w.created),
                    None => ("", "", "", u64::MAX),
                };
                match kind {
                    "thread" => links.entry(target).or_default().insert(0, by),
                    "work" => if work.contains(target) && !by.is_empty() { live.insert(Cow::Borrowed(by)); },
                    "file" | "pr" => {}
                    _ => if !by.is_empty() { live.insert(Cow::Borrowed(by)); }
                }
                parsed_wakes.push(ParsedWake { th, id, kind, target, created });
            }
        }
    }
    let mut owned: FastSet<Cow<'a, str>> = FastSet::with_capacity_and_hasher(live.len(), Default::default());
    let mut pending: Vec<Cow<'a, str>> = live.into_iter().collect();
    while let Some(id) = pending.pop() {
        if id.is_empty() || owned.contains(id.as_ref()) { continue }
        let by = launch_by(st, id.as_ref());
        let par = if !by.is_empty() { by } else { st.pebble.task_parent_of_child(id.as_ref()).unwrap_or("") };
        if !par.is_empty() { pending.push(Cow::Borrowed(par)); }
        if let Some(ns) = links.remove(id.as_ref()) {
            pending.extend(ns.into_iter().map(Cow::Borrowed));
        }
        owned.insert(id);
    }
    Index { owned, work, working, parsed_wakes }
}

/// Auto.allow: a completed, idle, read, reported, quiet thread on the active shelf with no override settles
#[cfg(test)]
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
fn worker(st: &State, th: &str) -> bool {
    th.starts_with("run")
        || th.starts_with("mailcoord-")
        || improvement(th)
        || is_task_child_any(st, th)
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
    let w = worker(st, th);
    let window = if w {
        if cfg.idle == 0 { return (false, u64::MAX) }
        if st.pebble.is_autosettle_unread(th) {
            let sum = st.ext.sum.get(th);
            let personal = sum.is_some_and(|s| !s.person.is_empty() && {
                let seed = seed_for_ref(st, th, kbuf);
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
    if !reported_fast(st, th, sum.map(|s| &**s), t.activity, cfg.v1, kbuf) {
        return (false, u64::MAX);
    }
    let sum_quiet = sum.map_or(0, |s| s.quiet);
    let quiet = num_setting_ref(st, "autosettle.quiet.", th, kbuf);
    let deadline = sum_quiet.max(t.activity).max(quiet.max(snooze(st, th))).saturating_add(window);
    (now >= deadline, deadline)
}


/// Auto.go: ThreadSettled for the threads that are due, plus earliest settle deadline across non-settled candidates.
fn settles_with_due(st: &State, now: u64, ix: &Index) -> (Vec<Value>, u64) {
    let cfg = SettleCfg::from_state(st);
    if (cfg.idle == 0 && cfg.personal_window == 0) || !st.pebble.has_any_settle_cand() {
        return (Vec::new(), u64::MAX);
    }
    let mut out = Vec::new();
    let mut next_due = u64::MAX;
    let mut kbuf = String::with_capacity(64);
    for th in st.pebble.settle_cands() {
        let Some(t) = st.threads.get(th) else { continue };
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
#[cfg(test)]
pub fn changes_with_due(st: &State, now: u64) -> (Vec<Value>, u64) {
    if !st.pebble.has_any_settle_cand() && !st.pebble.has_any_wakes_by() {
        return (Vec::new(), u64::MAX);
    }
    let ix = index(st);
    changes_with_due_indexed(st, now, &ix)
}

/// The minute tick shares one pass over busy threads, queues and work rows.
pub(super) fn tick_with_due(st: &State, now: u64) -> (Vec<Value>, u64) {
    if !st.pebble.has_any_settle_cand() && !st.pebble.has_any_wakes_by() {
        return (post_for(st, now, working_ids(st, |_| {})), u64::MAX);
    }
    let ix = index(st);
    let (mut events, due) = changes_with_due_indexed(st, now, &ix);
    events.extend(post_for(st, now, ix.working));
    (events, due)
}

fn changes_with_due_indexed(st: &State, now: u64, ix: &Index<'_>) -> (Vec<Value>, u64) {
    let (mut out, mut next_due) = settles_with_due(st, now, ix);
    if ix.parsed_wakes.is_empty() {
        return (out, next_due);
    }
    let window = seconds(st, "settle.idle.minutes", 15);
    let blank = Thread::blank();
    let mut last_th: Option<&str> = None;
    let mut retired = false;
    for w in &ix.parsed_wakes {
        if last_th != Some(w.th) {
            let t = st.threads.get(w.th).unwrap_or(&blank);
            retired = shelf_of(t) == Shelf::Settled && t.turn == Turn::Completed && !ix.owned.contains(w.th);
            last_th = Some(w.th);
        }
        let kind = w.kind;
        let target = w.target;
        let active = wake_active_kind(kind, target, &ix.work, &ix.owned);
        let created_or_now = if w.created == u64::MAX { now } else { w.created };
        let old = window > 0 && now >= created_or_now.saturating_add(window);
        let drop = if retired { !active } else { expired_work(kind, ix.work.contains(target), old) };
        if drop {
            out.push(json!({"$": "WakeDropped", "id": w.id, "at": now}));
        } else if !retired && kind == "work" && !ix.work.contains(target) && window > 0 && w.created < u64::MAX {
            next_due = next_due.min(w.created.saturating_add(window));
        }
    }
    (out, next_due)
}

/// Auto.changes: ThreadSettled for the threads that are due, WakeDropped for the subscriptions that ended
#[cfg(test)]
pub fn changes(st: &State, now: u64) -> Vec<Value> {
    changes_with_due(st, now).0
}

fn put(m: &mut HashMap<String, u64>, th: &str, at: u64) { let e = m.entry(th.to_string()).or_insert(0); *e = (*e).max(at); }
fn set_ev(key: String, value: String, at: u64) -> Value { json!({"$": "SettingSet", "key": key, "value": value, "at": at}) }
fn improvement_seed(th: &str) -> String { if improvement(th) { format!("improvement-request-{}", &th[12..]) } else { String::new() } }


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
    #[test] fn autosettle_ready() { assert!(allow(Turn::Completed, false, false, false, true, true, Shelf::Active, Override::None)); }
    #[test] fn autosettle_allow_needs_every_other_condition() { // beyond the laws: only the one input combination settles
        let mut ok = 0;
        for t in TURNS { for s in SHELVES { for o in OVERRIDES { each(|w, a, u, d| for q in B { if allow(t, w, a, u, d, q, s, o) { assert!(t == Turn::Completed && s == Shelf::Active && o == Override::None && !w && !a && !u && d && q); } }); ok += 1; } } }
        assert_eq!(ok, 75);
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

    fn ref_changes_with_due(st: &State, now: u64) -> (Vec<Value>, u64) {
        let ix = index(st);
        let cfg = SettleCfg::from_state(st);
        let mut out = Vec::new();
        let mut next_due = u64::MAX;
        let mut kbuf = String::with_capacity(64);
        if cfg.idle > 0 || cfg.personal_window > 0 {
            for (th, t) in &st.threads {
                let (is_due, deadline) = due_or_next_cfg(st, th, t, now, &ix, &cfg, &mut kbuf);
                if is_due {
                    out.push(json!({"$": "ThreadSettled", "id": th, "manual": false, "at": now}));
                } else if deadline < next_due {
                    next_due = deadline;
                }
            }
        }
        let window = seconds(st, "settle.idle.minutes", 15);
        for (key, val) in st.settings_prefix("wakes.by.") {
            if val.is_empty() { continue }
            let th = &key[9..];
            let blank = Thread::blank();
            let t = st.threads.get(th).unwrap_or(&blank);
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

    fn norm_events(mut evs: Vec<Value>) -> Vec<String> {
        let mut s: Vec<String> = evs.drain(..).map(|v| v.to_string()).collect();
        s.sort();
        s
    }

    fn assert_settle_cands_parity(st: &State, step: &str, now: u64) {
        let mut got_cands: Vec<String> = st.pebble.settle_cands().map(String::from).collect();
        got_cands.sort();
        let mut exp_cands: Vec<String> = st.threads.iter()
            .filter(|(id, t)| is_settle_cand(st, id, t))
            .map(|(id, _)| id.clone())
            .collect();
        exp_cands.sort();
        assert_eq!(got_cands, exp_cands, "settle_cands mismatch at step: {step}");

        let (got_ev, got_due) = changes_with_due(st, now);
        let (exp_ev, exp_due) = ref_changes_with_due(st, now);
        assert_eq!(got_due, exp_due, "next_due mismatch at step: {step}");
        assert_eq!(norm_events(got_ev), norm_events(exp_ev), "changes events mismatch at step: {step}");
    }

    #[test]
    fn settle_cands_and_tick_memo_parity_across_every_transition() {
        let mut st = State::new();
        st.lean = true;
        let steps: &[(&str, &str)] = &[
            ("v1", r#"{"$":"SettingSet","key":"autosettle.version","value":"1","at":1}"#),
            ("personal_win", r#"{"$":"SettingSet","key":"settle.personal.minutes","value":"15","at":1}"#),
            ("mk_boss", r#"{"$":"ThreadCreated","id":"boss","project":"p1","title":"Boss","at":1}"#),
            ("mk_t1", r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Personal","at":1}"#),
            ("mk_run1", r#"{"$":"ThreadCreated","id":"run-1","project":"","title":"Run1","at":1}"#),
            ("mk_mc1", r#"{"$":"ThreadCreated","id":"mailcoord-1","project":"","title":"MC1","at":1}"#),
            ("mk_kid", r#"{"$":"ThreadCreated","id":"t100-1","project":"p1","title":"Kid","at":1}"#),
            ("t1_run", r#"{"$":"TurnChanged","thread":"t1","state":"running","at":10}"#),
            ("t1_user", r#"{"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"hi","at":10}"#),
            ("t1_asst", r#"{"$":"MessagePosted","thread":"t1","msg":"a1","role":"assistant","text":"yo","at":11}"#),
            ("t1_done_unread", r#"{"$":"TurnChanged","thread":"t1","state":"completed","at":12}"#),
            ("t1_read", r#"{"$":"SettingSet","key":"autosettle.read.t1","value":"a1","at":13}"#),
            ("t1_pending1", r#"{"$":"PendingChanged","thread":"t1","count":1,"at":14}"#),
            ("t1_pending0", r#"{"$":"PendingChanged","thread":"t1","count":0,"at":15}"#),
            ("t1_pin", r#"{"$":"ThreadPinned","id":"t1","pinned":true,"at":16}"#),
            ("t1_unpin", r#"{"$":"ThreadPinned","id":"t1","pinned":false,"at":17}"#),
            ("t1_settle", r#"{"$":"ThreadSettled","id":"t1","manual":false,"at":18}"#),
            ("t1_unsettle", r#"{"$":"ThreadUnsettled","id":"t1","at":19}"#),
            ("t1_woke", r#"{"$":"ThreadWoke","id":"t1","at":20}"#),
            // Worker unread with audience transitions
            ("run1_asst", r#"{"$":"MessagePosted","thread":"run-1","msg":"ra1","role":"assistant","text":"ok","at":21}"#),
            ("run1_done", r#"{"$":"TurnChanged","thread":"run-1","state":"completed","at":22}"#),
            ("run1_aud_worker", r#"{"$":"SettingSet","key":"autosettle.audience.run-1","value":"worker","at":23}"#),
            ("run1_aud_person", r#"{"$":"SettingSet","key":"autosettle.audience.run-1","value":"person","at":24}"#),
            ("run1_read", r#"{"$":"SettingSet","key":"autosettle.read.run-1","value":"ra1","at":25}"#),
            // Task child with seed & direct user message
            ("kid_task", r#"{"$":"TaskDelegated","task":"tk1","parent":"boss","child":"t100-1","depth":1,"at":30}"#),
            ("kid_seed_msg", r#"{"$":"MessagePosted","thread":"t100-1","msg":"m100-2","role":"user","text":"seed","at":31}"#),
            ("kid_asst", r#"{"$":"MessagePosted","thread":"t100-1","msg":"ka1","role":"assistant","text":"res","at":32}"#),
            ("kid_done", r#"{"$":"TurnChanged","thread":"t100-1","state":"completed","at":33}"#),
            ("kid_aud", r#"{"$":"SettingSet","key":"autosettle.audience.t100-1","value":"worker","at":34}"#),
            ("kid_seed_override", r#"{"$":"SettingSet","key":"autosettle.seed.t100-1","value":"other","at":35}"#),
            ("kid_seed_restore", r#"{"$":"SettingSet","key":"autosettle.seed.t100-1","value":"m100-2","at":36}"#),
            ("kid_task_done", r#"{"$":"TaskStateSet","task":"tk1","state":"done","summary":"ok","at":37}"#),
            ("kid_task_deliv", r#"{"$":"TaskDelivered","task":"tk1","at":38}"#),
            // Wakes & inputs
            ("wake_set", r#"{"$":"WakeSet","id":"w1","by":"boss","kind":"work","target":"j1","created":40,"at":40}"#),
            ("input_launch", r#"{"$":"SettingSet","key":"launch.input.t1","value":"payload","at":41}"#),
            ("input_fallback", r#"{"$":"SettingSet","key":"fallback.input.run-1","value":"payload","at":41}"#),
            ("mc1_arch", r#"{"$":"ThreadArchived","id":"mailcoord-1","archived":true,"at":42}"#),
            ("t1_merged", r#"{"$":"ThreadMerged","id":"t1","url":"u","at":43}"#),
            ("run1_del", r#"{"$":"ThreadDeleted","id":"run-1","at":44}"#),
            ("wake_drop", r#"{"$":"WakeDropped","id":"w1","at":45}"#),
        ];
        for (name, line) in steps {
            assert!(st.apply_line(line), "failed to apply {name}: {line}");
            assert_settle_cands_parity(&st, name, 2_000);
            assert_settle_cands_parity(&st, name, 50);
        }

        // Verify input_prune parity
        let pruned = super::super::turnend::input_prune(&st, 100);
        let keys: Vec<&str> = pruned.iter().map(|e| e["key"].as_str().unwrap()).collect();
        assert_eq!(keys, vec!["launch.input.t1", "fallback.input.run-1"]);

        // Verify rebuild_pebble_index parity
        st.rebuild_pebble_index();
        assert_settle_cands_parity(&st, "after_rebuild", 2_000);

        // Verify trim_cold_run_settings keeps settle_cands exact
        st.apply_line(r#"{"$":"ThreadCreated","id":"run-cold","project":"","title":"Cold","at":1}"#);
        st.apply_line(r#"{"$":"MessagePosted","thread":"run-cold","msg":"ca1","role":"assistant","text":"x","at":2}"#);
        st.apply_line(r#"{"$":"TurnChanged","thread":"run-cold","state":"completed","at":3}"#);
        st.apply_line(r#"{"$":"SettingSet","key":"autosettle.audience.run-cold","value":"worker","at":4}"#);
        assert!(st.pebble.has_settle_cand("run-cold"));
        let cold: std::collections::HashSet<String> = ["run-cold".to_string()].into_iter().collect();
        st.trim_cold_run_settings(&cold);
        assert_settle_cands_parity(&st, "after_trim_cold_run_settings", 2_000);

        // Verify TickMemo invalidation on autosettle.quiet.*:
        // Unread non-cand thread must NOT bump tick_rev; real settle_cand thread MUST bump tick_rev.
        let mut core = super::super::policy::Core::new();
        for l in [
            r#"{"$":"SettingSet","key":"autosettle.version","value":"1","at":1}"#,
            r#"{"$":"SettingSet","key":"settle.personal.minutes","value":"15","at":1}"#,
            r#"{"$":"ThreadCreated","id":"unread-th","project":"p1","title":"U","at":1}"#,
            r#"{"$":"MessagePosted","thread":"unread-th","msg":"ua1","role":"assistant","text":"x","at":2}"#,
            r#"{"$":"TurnChanged","thread":"unread-th","state":"completed","at":3}"#,
            r#"{"$":"ThreadCreated","id":"cand-th","project":"p1","title":"C","at":1}"#,
            r#"{"$":"MessagePosted","thread":"cand-th","msg":"ca1","role":"assistant","text":"x","at":2}"#,
            r#"{"$":"TurnChanged","thread":"cand-th","state":"completed","at":3}"#,
            r#"{"$":"SettingSet","key":"autosettle.read.cand-th","value":"ca1","at":4}"#,
        ] { core.fold_next(l); }
        assert!(!core.st.pebble.has_settle_cand("unread-th"));
        assert!(core.st.pebble.has_settle_cand("cand-th"));
        assert!(core.tick(100).is_empty()); // primes TickMemo (next_due = 3 + 900 = 903)
        let rev0 = core.st.tick_rev;
        core.fold_next(r#"{"$":"SettingSet","key":"autosettle.quiet.unread-th","value":"500","at":500}"#);
        assert_eq!(core.st.tick_rev, rev0, "quiet mark on unread non-cand must not bump tick_rev");
        core.fold_next(r#"{"$":"SettingSet","key":"autosettle.quiet.cand-th","value":"500","at":500}"#);
        assert_ne!(core.st.tick_rev, rev0, "quiet mark on settle_cand must bump tick_rev");
        assert!(core.tick(950).is_empty(), "pushed deadline to 500 + 900 = 1400");
        let settled = core.tick(1400);
        assert!(settled.iter().any(|e| e["$"] == "ThreadSettled" && e["id"] == "cand-th"));
    }

    #[test]
    #[ignore = "production-scale microbenchmark"]
    fn bench_autosettle_tick_prod_scale() {
        let mut st = State::new();
        st.lean = true;
        st.apply_line(r#"{"$":"SettingSet","key":"autosettle.version","value":"1","at":1}"#);
        st.apply_line(r#"{"$":"SettingSet","key":"settle.idle.minutes","value":"15","at":1}"#);
        st.apply_line(r#"{"$":"SettingSet","key":"settle.personal.minutes","value":"60","at":1}"#);

        // 14,755 threads:
        // - 4,739 run* unread Active+Completed
        // - 5,458 mailcoord-* unread Active+Completed
        // - 297 t* unread Active+Completed
        // - 4,261 settled/archived/running
        for i in 0..4739u64 {
            let id = format!("run-{i}");
            st.apply_line(&format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"","title":"R","at":100}}"#));
            st.apply_line(&format!(r#"{{"$":"MessagePosted","thread":"{id}","msg":"a{i}","role":"assistant","text":"ok","at":101}}"#));
            st.apply_line(&format!(r#"{{"$":"TurnChanged","thread":"{id}","state":"completed","at":102}}"#));
        }
        for i in 0..5458u64 {
            let id = format!("mailcoord-{i}");
            st.apply_line(&format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"","title":"MC","at":100}}"#));
            st.apply_line(&format!(r#"{{"$":"MessagePosted","thread":"{id}","msg":"ma{i}","role":"assistant","text":"ok","at":101}}"#));
            st.apply_line(&format!(r#"{{"$":"TurnChanged","thread":"{id}","state":"completed","at":102}}"#));
        }
        for i in 0..297u64 {
            let id = format!("t{i}-1");
            st.apply_line(&format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"p1","title":"T","at":100}}"#));
            st.apply_line(&format!(r#"{{"$":"MessagePosted","thread":"{id}","msg":"ta{i}","role":"assistant","text":"ok","at":101}}"#));
            st.apply_line(&format!(r#"{{"$":"TurnChanged","thread":"{id}","state":"completed","at":102}}"#));
        }
        for i in 0..4261u64 {
            let id = format!("ts-{i}");
            st.apply_line(&format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"p1","title":"S","at":100}}"#));
            st.apply_line(&format!(r#"{{"$":"ThreadSettled","id":"{id}","manual":false,"at":200}}"#));
        }
        // 813 delivered terminal tasks
        for i in 0..813u64 {
            let tid = format!("tk-{i}");
            st.apply_line(&format!(r#"{{"$":"TaskDelegated","task":"{tid}","parent":"ts-0","child":"ts-{}","depth":1,"at":100}}"#, (i % 1000) + 1));
            st.apply_line(&format!(r#"{{"$":"TaskStateSet","task":"{tid}","state":"done","summary":"ok","at":101}}"#));
            st.apply_line(&format!(r#"{{"$":"TaskDelivered","task":"{tid}","at":102}}"#));
        }
        // 1 active wake
        st.apply_line(r#"{"$":"WakeSet","id":"w-live","by":"t0-1","kind":"file","target":"a.rs","created":100,"at":100}"#);
        // Pad settings to ~289,350 realistic keys
        let pad_needed = 289_350usize.saturating_sub(st.settings.len());
        for i in 0..pad_needed {
            st.settings.insert(format!("autosettle.quiet.pad-{i:06}"), "100".into());
        }
        st.rebuild_pebble_index();
        assert_eq!(st.threads.len(), 14_755);
        assert!(st.settings.len() >= 289_350);
        assert_eq!(st.tasks.len(), 813);
        assert_eq!(st.pebble.settle_cands().count(), 0);

        let now = 50_000;
        let iters = 30;
        let t0 = std::time::Instant::now();
        let mut ref_due_sum = 0u64;
        for _ in 0..iters {
            let (ev, due) = ref_changes_with_due(&st, now);
            let pr: Vec<&String> = st.settings_prefix("launch.input.").chain(st.settings_prefix("fallback.input.")).map(|(k, _)| k).collect();
            ref_due_sum = ref_due_sum.wrapping_add(due).wrapping_add(ev.len() as u64).wrapping_add(pr.len() as u64);
        }
        let d_ref = t0.elapsed();

        let t1 = std::time::Instant::now();
        let mut opt_due_sum = 0u64;
        for _ in 0..iters {
            let (ev, due) = tick_with_due(&st, now);
            let pr = super::super::turnend::input_prune(&st, now);
            opt_due_sum = opt_due_sum.wrapping_add(due).wrapping_add(ev.len() as u64).wrapping_add(pr.len() as u64);
        }
        let d_opt = t1.elapsed();
        assert_eq!(ref_due_sum, opt_due_sum);

        eprintln!(
            "BENCH autosettle tick_with_due + input_prune (14755 threads, {} settings, 813 tasks, 1 wake): ref={:.2}ms/op opt={:.3}ms/op speedup={:.1}x",
            st.settings.len(),
            d_ref.as_secs_f64() * 1e3 / iters as f64,
            d_opt.as_secs_f64() * 1e3 / iters as f64,
            d_ref.as_secs_f64() / d_opt.as_secs_f64().max(1e-9),
        );
    }

    #[test]
    fn autosettle_undelivered_tasks_wakes_and_told_isolation() {
        let mut core = super::super::policy::Core::new();
        core.st.lean = false;
        core.st.apply_line(r#"{"$":"SettingSet","key":"autosettle.version","value":"1","at":1}"#);
        core.st.apply_line(r#"{"$":"SettingSet","key":"settle.idle.minutes","value":"15","at":1}"#);
        core.st.apply_line(r#"{"$":"SettingSet","key":"settle.personal.minutes","value":"15","at":1}"#);
        for id in ["parent", "child1", "child2", "waker"] {
            core.st.apply_line(&format!(
                r#"{{"$":"ThreadCreated","id":"{id}","project":"p1","title":"T","at":10}}"#
            ));
            core.st.apply_line(&format!(
                r#"{{"$":"MessagePosted","thread":"{id}","msg":"a-{id}","role":"assistant","text":"ok","at":11}}"#
            ));
            core.st.apply_line(&format!(
                r#"{{"$":"TurnChanged","thread":"{id}","state":"completed","at":12}}"#
            ));
            core.st.apply_line(&format!(
                r#"{{"$":"SettingSet","key":"autosettle.read.{id}","value":"a-{id}","at":12}}"#
            ));
        }

        let norm = |(evs, due): (Vec<Value>, u64)| -> (Vec<String>, u64) {
            let mut s: Vec<String> = evs.into_iter().map(|e| e.to_string()).collect();
            s.sort();
            (s, due)
        };

        // 1. Undelivered task holds parent and child1 alive until BOTH terminal AND delivered.
        core.st.apply_line(r#"{"$":"TaskDelegated","task":"tk1","parent":"parent","child":"child1","depth":1,"at":15}"#);
        assert_eq!(core.st.pebble.undelivered_tasks().count(), 1);
        assert_eq!(norm(changes_with_due(&core.st, 50_000)), norm(ref_changes_with_due(&core.st, 50_000)));
        let evs = changes(&core.st, 50_000);
        assert!(!evs.iter().any(|e| e["id"] == "parent" || e["id"] == "child1"));

        // Terminal but not delivered yet -> still undelivered.
        core.st.apply_line(r#"{"$":"TaskStateSet","task":"tk1","state":"done","summary":"ok","at":16}"#);
        assert_eq!(core.st.pebble.undelivered_tasks().count(), 1);
        assert_eq!(norm(changes_with_due(&core.st, 50_000)), norm(ref_changes_with_due(&core.st, 50_000)));

        // Delivered -> removed from undelivered_tasks, parent & child1 can settle.
        core.st.apply_line(r#"{"$":"TaskDelivered","task":"tk1","at":17}"#);
        assert_eq!(core.st.pebble.undelivered_tasks().count(), 0);
        assert_eq!(norm(changes_with_due(&core.st, 50_000)), norm(ref_changes_with_due(&core.st, 50_000)));

        // 2. Out-of-order TaskDelivered before TaskStateSet(done).
        core.st.apply_line(r#"{"$":"TaskDelegated","task":"tk2","parent":"parent","child":"child2","depth":1,"at":18}"#);
        core.st.apply_line(r#"{"$":"TaskDelivered","task":"tk2","at":19}"#);
        assert_eq!(core.st.pebble.undelivered_tasks().count(), 1, "still non-terminal");
        core.st.apply_line(r#"{"$":"TaskStateSet","task":"tk2","state":"done","summary":"ok","at":20}"#);
        assert_eq!(core.st.pebble.undelivered_tasks().count(), 0, "now terminal+delivered");
        assert_eq!(norm(changes_with_due(&core.st, 50_000)), norm(ref_changes_with_due(&core.st, 50_000)));

        // 3. Wakes of various kinds + serde round-trip + rebuild_pebble_index.
        core.st.apply_line(r#"{"$":"WakeSet","id":"w1","by":"waker","kind":"work","target":"job-x","at":100}"#);
        core.st.apply_line(r#"{"$":"WakeSet","id":"w2","by":"waker","kind":"thread","target":"child1","at":100}"#);
        core.st.apply_line(r#"{"$":"WakeSet","id":"w3","by":"waker","kind":"file","target":"a.rs","at":100}"#);
        assert_eq!(norm(changes_with_due(&core.st, 500)), norm(ref_changes_with_due(&core.st, 500)));
        assert_eq!(norm(changes_with_due(&core.st, 50_000)), norm(ref_changes_with_due(&core.st, 50_000)));

        let raw = serde_json::to_string(&core.st).unwrap();
        let mut st2: State = serde_json::from_str(&raw).unwrap();
        st2.rebuild_pebble_index();
        assert_eq!(norm(changes_with_due(&st2, 500)), norm(ref_changes_with_due(&st2, 500)));
        assert_eq!(norm(changes_with_due(&st2, 50_000)), norm(ref_changes_with_due(&st2, 50_000)));

        // 4. `told.*` writes must bump `told_rev` ONLY and NOT bump `tick_rev`.
        let tick_rev_before = core.st.tick_rev;
        let told_rev_before = core.st.told_rev;
        core.st.apply_line(r#"{"$":"SettingSet","key":"told.k1000-1","value":"1","at":1000}"#);
        assert_eq!(core.st.tick_rev, tick_rev_before, "told.* must not invalidate autosettle tick_rev");
        assert_ne!(core.st.told_rev, told_rev_before, "told.* must bump told_rev");
        // Prime Core::tick memo at t=200 (before settle deadline), then write another told.* and verify tick works cleanly.
        assert!(core.tick(200).is_empty());
        core.st.apply_line(r#"{"$":"SettingSet","key":"told.k1001-2","value":"1","at":1001}"#);
        assert_eq!(core.st.tick_rev, tick_rev_before);
        assert!(core.tick(200).is_empty());
    }

    #[test]
    #[ignore = "production-scale microbenchmark"]
    fn bench_policy_tick_told_churn_scale() {
        let mut core = super::super::policy::Core::new();
        let now = 20_000_000u64;
        core.st.apply_line(r#"{"$":"SettingSet","key":"autosettle.version","value":"1","at":1}"#);
        core.st.apply_line(r#"{"$":"SettingSet","key":"settle.idle.minutes","value":"15","at":1}"#);
        for i in 0..905u64 {
            let tid = format!("tk-{i}");
            core.st.apply_line(&format!(
                r#"{{"$":"TaskDelegated","task":"{tid}","parent":"p0","child":"c{i}","depth":1,"at":100}}"#
            ));
            core.st.apply_line(&format!(
                r#"{{"$":"TaskStateSet","task":"{tid}","state":"done","summary":"ok","at":101}}"#
            ));
            core.st.apply_line(&format!(
                r#"{{"$":"TaskDelivered","task":"{tid}","at":102}}"#
            ));
        }
        for i in 0..77u64 {
            core.st.apply_line(&format!(
                r#"{{"$":"WakeSet","id":"w-{i}","by":"th-{i}","kind":"file","target":"f{i}.rs","at":100}}"#
            ));
        }
        for i in 0..2000u64 {
            core.st.apply_line(&format!(
                r#"{{"$":"SettingSet","key":"told.k{}-{i}","value":"1","at":1}}"#,
                now - 100 - i
            ));
        }
        core.st.rebuild_pebble_index();
        // Prime autosettle memo
        let _ = core.tick(now);

        let iters = 200u64;
        // Measure `autosettle::index` (old vs new)
        let t_idx0 = std::time::Instant::now();
        let mut idx_acc = 0usize;
        for _ in 0..iters {
            // Simulate old index: scan all 905 tasks + parse 77 wakes via serde_json
            let mut parents: FastMap<&str, &str> = FastMap::with_capacity_and_hasher(core.st.tasks.len(), Default::default());
            for (id, (p, c, term, _)) in &core.st.tasks {
                if !(*term && core.st.ext.delivered.contains(id)) { idx_acc += 1; }
                parents.insert(c.as_str(), p.as_str());
            }
            for th in core.st.pebble.wakes_by_nonempty() {
                for wid in lines(&core.st.get(&format!("wakes.by.{th}"), "")) {
                    let o = parse_or_null(&core.st.get(&format!("wake.{wid}"), ""));
                    idx_acc += gstr(&o, "kind", "").len();
                }
            }
            idx_acc += parents.len();
        }
        let d_idx_ref = t_idx0.elapsed();

        let t_idx1 = std::time::Instant::now();
        let mut idx_opt_acc = 0usize;
        for _ in 0..iters {
            let ix = index(&core.st);
            idx_opt_acc += ix.parsed_wakes.len() + ix.owned.len();
        }
        let d_idx_opt = t_idx1.elapsed();
        assert!(idx_acc > 0 && idx_opt_acc > 0);

        // Measure `Core::tick` after a `told.*` write at cap=2000 (2001 -> prune 1)
        let t_tick = std::time::Instant::now();
        let mut pruned = 0usize;
        for i in 0..iters {
            core.st.apply_line(&format!(
                r#"{{"$":"SettingSet","key":"told.k{}-new-{i}","value":"1","at":{}}}"#,
                now + i, now + i
            ));
            let evs = core.tick(now + i);
            pruned += evs.len();
            for e in evs { core.st.apply(&e); }
        }
        let d_tick_opt = t_tick.elapsed();
        assert_eq!(pruned, iters as usize);

        eprintln!(
            "BENCH autosettle::index (905 delivered tasks, 77 wakes): ref={:.2}us/op opt={:.2}us/op speedup={:.1}x | Core::tick on told.* cap-churn: {:.2}us/op",
            d_idx_ref.as_secs_f64() * 1e6 / iters as f64,
            d_idx_opt.as_secs_f64() * 1e6 / iters as f64,
            d_idx_ref.as_secs_f64() / d_idx_opt.as_secs_f64().max(1e-9),
            d_tick_opt.as_secs_f64() * 1e6 / iters as f64,
        );
    }
}
