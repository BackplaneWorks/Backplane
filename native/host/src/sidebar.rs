//! The sidebar's `shown.projects` for the native clients (renderer `mobile`, locale English) from the Rust read model:
//! src/mobile/screen `Mob.projects`/`Mob.project`/`Mob.row`, core/client `Side.*`, core/subthreads `Tree.*`,
//! core/model `Sidebar.at`/`Archive.of`. code stays as the differential oracle (bp-policy on the same log).
//!
//! Covered: project order and live/quiet/older grouping, the five shelves with their order, thread tree rows (parents set by
//! `thread.parent.<id>`), status words, ago, lead and trail swipes, the Settled count, qualified ids (`<hub>|<id>`).
//! Not covered (listed by the comparison, never silent): manual order keys (ThreadOrdered/ProjectOrdered), threads of other
//! machines (far), bot and mail-run threads, Scratch, sync-off machines, other locales, search.
use crate::shelf::{shelf_at, Shelf};
use crate::signal;
use crate::state::{Override, State, Thread, Turn};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Fuzzy.score > 0: every character of the query is in the title, in order, whatever the case (an empty query matches all). For project names: there are few and they are short.
pub fn fuzzy_hit(title: &str, q: &str) -> bool {
    if q.is_empty() { return true; }
    let mut t = title.chars().flat_map(char::to_lowercase);
    q.chars().flat_map(char::to_lowercase).all(|c| t.any(|x| x == c))
}
/// Palette.hit: every word of the query is somewhere in the text, whatever the case. For thread titles: they are many and long, and letters in order would match most of them.
pub fn word_hit(text: &str, q: &str) -> bool {
    if q.is_empty() { return true; }
    let t = text.to_lowercase();
    q.to_lowercase().split_whitespace().all(|w| t.contains(w))
}
/// The Scratch project's id: conversations that belong to no project. Nothing starts there any more; its chats stay (`NO_PROJECT`).
pub const SCRATCH: &str = "scratch";
/// Project-free Quick Chats sentinel (`thread.project == CHATS`), with no `ProjectCreated` record.
pub const CHATS: &str = "chats";
pub const CHATS_TITLE: &str = "Chats";
/// Whether a project id (local or `<link>~chats`) is the Quick Chats sentinel.
pub fn is_chats(project: &str) -> bool { project == CHATS || project.split_once('~').is_some_and(|(_, l)| l == CHATS) }
/// What every client calls the Scratch chats and says as their place: they are chats that belong to no project (the old name, "Conversation
/// history", said nothing of what they are or why they are apart from the projects).
pub const NO_PROJECT: &str = "Chats with no project";
/// How many Scratch chats the palette is told of, newest first.
const JUMP_MAX: usize = 200;

pub struct Opts<'a> {
    /// the hub's key: ids are qualified `<hub>|<id>`
    pub hub: &'a str,
    /// seconds since the epoch
    pub now: u64,
    /// the open thread ("" for none)
    pub selected: &'a str,
    /// projects (and `arch:<project>`) the person opened
    pub open: &'a HashSet<String>,
    /// the "old-projects" flag: show the folded Older group
    pub older_open: bool,
    /// the sidebar's search: "" for none (`word_hit` on threads, `fuzzy_hit` on projects)
    pub query: &'a str,
}

const QUIET_DAYS: u64 = 259_200;

fn q(o: &Opts, id: &str) -> String { format!("{}|{}", o.hub, id) }

/// Time.ago (I18n.ago, English): "now", "5m", "3h", "9d"
pub fn ago(now: u64, at: u64) -> String {
    let s = now.saturating_sub(at);
    if s < 60 { "now".into() } else if s < 3600 { format!("{}m", s / 60) } else if s < 86400 { format!("{}h", s / 3600) } else { format!("{}d", s / 86400) }
}
fn state_word(t: &Thread) -> &'static str { match t.turn { crate::state::Turn::Running => "run", crate::state::Turn::Failed => "fail", crate::state::Turn::Interrupted => "stop", _ => "idle" } }

fn rank(t: &Thread) -> u64 { t.created.max(t.unsettled_at) }

// ---- manual order keys: a binary fraction 0.b1b2b3..., zeros after its last digit ----------
#[inline]
fn hex_nibble(c: u8) -> u8 {
    match c { b'0'..=b'9' => c - b'0', b'a'..=b'f' => c - b'a' + 10, _ => 0 }
}
/// Zero-alloc Key.cmp directly on hex nibbles: "1" and "10" are the same place.
#[inline]
fn key_cmp_hex(a: &str, b: &str) -> std::cmp::Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let n = ab.len().max(bb.len());
    for i in 0..n {
        let x = ab.get(i).copied().map_or(0, hex_nibble);
        let y = bb.get(i).copied().map_or(0, hex_nibble);
        if x != y { return x.cmp(&y); }
    }
    std::cmp::Ordering::Equal
}
#[inline]
fn order_key_hex<'a>(st: &'a State, id: &str, section: &str) -> &'a str {
    st.order_keys.get(id).map(|k| if section == "pinned" { k.0.as_str() } else { k.1.as_str() }).unwrap_or("")
}
/// Slot.before for the pinned and active shelves when `&Thread`s are already borrowed (zero `st.threads` HashMap lookups).
fn slot_cmp_threads(st: &State, section: &str, a: &str, ta: &Thread, b: &str, tb: &Thread) -> std::cmp::Ordering {
    if !st.order_keys.is_empty() {
        let (ka, kb) = (order_key_hex(st, a, section), order_key_hex(st, b, section));
        match (ka.is_empty(), kb.is_empty()) {
            (false, false) => return key_cmp_hex(ka, kb),
            (false, true) => return std::cmp::Ordering::Less,
            (true, false) => return std::cmp::Ordering::Greater,
            (true, true) => {}
        }
    }
    if section == "pinned" {
        ta.pinned_at.cmp(&tb.pinned_at).then_with(|| rank(tb).cmp(&rank(ta)))
    } else {
        rank(tb).cmp(&rank(ta))
    }
}
/// Slot.before for the pinned and active shelves: keyed threads first, by key; the rest newest first (pins: in the order they were pinned)
fn slot_cmp(st: &State, section: &str, a: &str, b: &str) -> std::cmp::Ordering {
    slot_cmp_threads(st, section, a, &st.threads[a], b, &st.threads[b])
}

/// Where a pinned thread stands on its project's Pinned shelf (0 first), in the sidebar's order (`slot_cmp`); 0 for one not pinned.
/// The phones sort their pinned rows by it (data/1 `pinOrder`), so they list the pins as the desktop does.
pub fn pin_place(st: &State, id: &str) -> u64 {
    let Some(t) = st.threads.get(id).filter(|t| t.pinned) else { return 0 };
    let mut v: Vec<&str> = st.threads.iter().filter(|(_, x)| x.pinned && !x.deleted && !x.archived && x.project == t.project).map(|(i, _)| i.as_str()).collect();
    v.sort_by(|a, b| slot_cmp(st, "pinned", a, b));
    v.iter().position(|x| *x == id).unwrap_or(0) as u64
}

// ---- the thread tree -------------------------------------------------------------------------------
fn parent_raw<'a>(st: &'a State, id: &str) -> &'a str {
    let p = st.pebble.thread_parent(id).unwrap_or("");
    if p.is_empty() || p == id { return "" }
    match (st.threads.get(id), st.threads.get(p)) {
        (Some(a), Some(b)) if !a.deleted && !b.deleted && a.project == b.project => p,
        _ => "",
    }
}
/// Tree.chain: the raw ancestry is at most 64 deep and never returns to the start
fn chain_ok<'a>(st: &'a State, start: &str, mut p: &'a str) -> bool {
    for _ in 0..64 { if p.is_empty() { return true } if p == start { return false } p = parent_raw(st, p); }
    p.is_empty()
}
fn parent<'a>(st: &'a State, id: &str) -> &'a str { let p = parent_raw(st, id); if chain_ok(st, id, p) { p } else { "" } }
/// The parent a thread is drawn under (`display_parent`), "" for a root: the sections list a subthread on show under it.
pub fn shown_parent<'a>(st: &'a State, id: &str) -> &'a str { if st.threads.contains_key(id) { display_parent(st, id) } else { "" } }
/// Tree.display_parent: archiving moves one conversation; live children of an archived parent become roots
fn display_parent<'a>(st: &'a State, id: &str) -> &'a str {
    let p = parent(st, id);
    if p.is_empty() { return "" }
    if st.threads[id].archived == st.threads[p].archived { p } else { "" }
}
fn display_raw<'a>(st: &'a State, id: &str) -> &'a str {
    let p = parent_raw(st, id);
    if p.is_empty() { return "" }
    if st.threads[id].archived == st.threads[p].archived { p } else { "" }
}
/// Tree.root
fn root<'a>(st: &'a State, id: &'a str) -> &'a str {
    let mut cur = id; let mut p = display_parent(st, id);
    for _ in 0..64 { if p.is_empty() { return cur } cur = p; p = display_raw(st, cur); }
    cur
}
fn ancestor(st: &State, from: &str, id: &str) -> bool {
    let mut cur = from;
    for _ in 0..64 { if cur.is_empty() { return false } let p = display_parent(st, cur); if p == id { return true } cur = p; }
    false
}
fn tree_open(st: &State, id: &str, selected: &str) -> bool {
    match st.settings.get(&format!("thread.tree.{id}")).map(|s| s.as_str()).unwrap_or("") { "" => ancestor(st, selected, id), v => v == "1" }
}
/// Tree.before: created, then id
fn tree_before(a: (&str, &Thread), b: (&str, &Thread)) -> std::cmp::Ordering { (a.1.created, a.0).cmp(&(b.1.created, b.0)) }

struct Row<'a> { id: &'a str, t: &'a Thread, depth: usize, expanded: bool, children: usize }

/// Tree.rows: the roots in the order given, each followed (when open) by its children, depth first.
/// Pre-collects `selected`'s ancestors and the sparse `thread.tree.*` overrides once instead of doing
/// per-row `format!` + 150k-entry `BTreeMap` lookups and repeated ancestor walks.
fn tree_rows<'a, S: std::hash::BuildHasher>(st: &'a State, roots: &[&'a str], selected: &str, kids_by: &HashMap<&'a str, Vec<&'a str>, S>) -> Vec<Row<'a>> {
    let mut selected_ancestors: Vec<&str> = Vec::new();
    if !selected.is_empty() {
        let mut cur = selected;
        for _ in 0..64 {
            if cur.is_empty() { break }
            let p = display_parent(st, cur);
            if p.is_empty() { break }
            selected_ancestors.push(p);
            cur = p;
        }
    }
    let tree_overrides: crate::state::FastMap<&str, bool> = st.settings_prefix("thread.tree.")
        .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("thread.tree.").map(|id| (id, v == "1"))).flatten())
        .collect();
    tree_rows_pre(st, roots, kids_by, &selected_ancestors, &tree_overrides)
}

fn tree_rows_pre<'a, S: std::hash::BuildHasher>(
    st: &'a State,
    roots: &[&'a str],
    kids_by: &HashMap<&'a str, Vec<&'a str>, S>,
    selected_ancestors: &[&'a str],
    tree_overrides: &crate::state::FastMap<&'a str, bool>,
) -> Vec<Row<'a>> {
    let has_overrides = !tree_overrides.is_empty();
    let has_anc = !selected_ancestors.is_empty();
    let mut out = Vec::with_capacity(roots.len());
    let mut stack: Vec<(&str, usize)> = roots.iter().rev().map(|r| (*r, 0)).collect();
    let mut fuel = 1 + st.threads.len();
    while let Some((id, depth)) = stack.pop() {
        if fuel == 0 { break } fuel -= 1;
        let kids: &[&str] = kids_by.get(id).map(|v| v.as_slice()).unwrap_or(&[]);
        let open = if has_overrides {
            match tree_overrides.get(id) {
                Some(&v) => v,
                None => has_anc && selected_ancestors.contains(&id),
            }
        } else {
            has_anc && selected_ancestors.contains(&id)
        };
        out.push(Row { id, t: &st.threads[id], depth, expanded: open, children: kids.len() });
        if open { for k in kids.iter().rev() { stack.push((k, depth + 1)); } }
    }
    out
}

// ---- one project ---------------------------------------------------------------------------------------------------------
fn swipe(label: &str, action: &str, value: String, tone: &str, options: Vec<Value>) -> Value {
    let mut m = serde_json::Map::with_capacity(5);
    m.insert("label".into(), Value::String(label.into()));
    m.insert("action".into(), Value::String(action.into()));
    m.insert("value".into(), Value::String(value));
    m.insert("tone".into(), Value::String(tone.into()));
    m.insert("options".into(), Value::Array(options));
    Value::Object(m)
}

fn swipe_from_tmpl(tmpl: &std::sync::OnceLock<serde_json::Map<String, Value>>, label: &str, action: &str, tone: &str, value: String, options: Vec<Value>) -> Value {
    let mut m = tmpl.get_or_init(|| {
        let mut m = serde_json::Map::with_capacity(5);
        m.insert("label".into(), Value::String(label.into()));
        m.insert("action".into(), Value::String(action.into()));
        m.insert("value".into(), Value::String(String::new()));
        m.insert("tone".into(), Value::String(tone.into()));
        m.insert("options".into(), Value::Array(Vec::new()));
        m
    }).clone();
    let mut it = m.values_mut();
    let _ = it.next(); // label
    let _ = it.next(); // action
    *it.next().unwrap() = Value::String(value);
    let _ = it.next(); // tone
    if !options.is_empty() {
        *it.next().unwrap() = Value::Array(options);
    }
    Value::Object(m)
}

#[inline]
fn snooze_opt_tmpl(tmpl: &std::sync::OnceLock<serde_json::Map<String, Value>>, label: &str, qid: &str, suf: &str) -> Value {
    let mut v = String::with_capacity(qid.len() + suf.len());
    v.push_str(qid);
    v.push_str(suf);
    let mut m = tmpl.get_or_init(|| {
        let mut m = serde_json::Map::with_capacity(2);
        m.insert("label".into(), Value::String(label.into()));
        m.insert("value".into(), Value::String(String::new()));
        m
    }).clone();
    let mut it = m.values_mut();
    let _ = it.next(); // label
    *it.next().unwrap() = Value::String(v);
    Value::Object(m)
}

fn thread_json(st: &State, o: &Opts, r: &Row, shelf: u8, until: u64) -> Value {
    thread_json_pre(st, o, r, shelf, until, None)
}

fn thread_json_pre(st: &State, o: &Opts, r: &Row, shelf: u8, until: u64, approvals: Option<&crate::state::FastSet<&str>>) -> Value {
    use std::sync::OnceLock;
    static SWIPE_SETTLE: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static SWIPE_UNSETTLE: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static SWIPE_WAKE: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static SWIPE_UNARCHIVE: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static SWIPE_DELETE: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static SWIPE_SNOOZE: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static SNOOZE_1H: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static SNOOZE_TOMORROW: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static SNOOZE_1W: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static THREAD_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static ZERO_NUM: OnceLock<Value> = OnceLock::new();

    let id = r.id; let t = r.t; let qid = q(o, id);
    let when = if shelf == 2 { ago(until, o.now) } else { ago(o.now, t.activity) };
    let lead = match shelf {
        0 => vec![swipe_from_tmpl(&SWIPE_SETTLE, "Settle", "row-settle", "settle", qid.clone(), Vec::new())],
        1 => vec![swipe_from_tmpl(&SWIPE_UNSETTLE, "Unsettle", "row-unsettle", "settle", qid.clone(), Vec::new())],
        2 => {
            let mut v = String::with_capacity(qid.len() + 4);
            v.push_str(&qid); v.push_str("|off");
            vec![swipe_from_tmpl(&SWIPE_WAKE, "Wake", "row-snooze", "settle", v, Vec::new())]
        }
        // an archived row (the Archived shelf) brings itself back
        3 if t.archived => vec![swipe_from_tmpl(&SWIPE_UNARCHIVE, "Unarchive", "row-unarchive", "settle", qid.clone(), Vec::new())],
        _ => Vec::new(),
    };
    let snooze = vec![
        snooze_opt_tmpl(&SNOOZE_1H, "1 hour", &qid, "|1h"),
        snooze_opt_tmpl(&SNOOZE_TOMORROW, "Tomorrow", &qid, "|tomorrow"),
        snooze_opt_tmpl(&SNOOZE_1W, "1 week", &qid, "|1w"),
    ];
    let trail = vec![
        swipe_from_tmpl(&SWIPE_DELETE, "Delete", "row-delete", "danger", qid.clone(), Vec::new()),
        swipe_from_tmpl(&SWIPE_SNOOZE, "Snooze", "row-snooze", "", String::new(), snooze),
    ];
    let title = if t.title == "New thread" { "New thread".to_string() } else { t.title.clone() };
    let sig = signal::of_thread_ref(st, id, t);
    let disp = signal::display_name_of_thread(st, sig, id, t);
    let want_s = match disp {
        "failed" => "failed",
        "blocked" => {
            if st.pebble.has_open_ask(id) {
                let is_app = match approvals {
                    Some(set) => set.contains(id),
                    None => st.ask_data.iter().any(|a| a.1 == id && a.2 == "approval"),
                };
                if is_app { "approval" } else { "question" }
            } else if t.pending > 0 {
                "approval"
            } else {
                ""
            }
        }
        _ => "",
    };
    let zero = ZERO_NUM.get_or_init(|| json!(0));
    let mut m = THREAD_TMPL.get_or_init(|| {
        let mut m = serde_json::Map::with_capacity(14);
        m.insert("depth".into(), json!(0));
        m.insert("expanded".into(), Value::Bool(false));
        m.insert("children".into(), json!(0));
        m.insert("id".into(), Value::String(String::new()));
        m.insert("title".into(), Value::String(String::new()));
        m.insert("state".into(), Value::String(String::new()));
        m.insert("ago".into(), Value::String(String::new()));
        m.insert("agents".into(), Value::String(String::new()));
        m.insert("pinned".into(), Value::Bool(false));
        m.insert("status".into(), Value::String(String::new()));
        m.insert("want".into(), Value::String(String::new()));
        m.insert("canChild".into(), Value::Bool(true));
        m.insert("lead".into(), Value::Array(Vec::new()));
        m.insert("trail".into(), Value::Array(Vec::new()));
        m
    }).clone();
    let mut it = m.values_mut();
    *it.next().unwrap() = if r.depth == 0 { zero.clone() } else { json!(r.depth) };
    *it.next().unwrap() = Value::Bool(r.expanded);
    *it.next().unwrap() = if r.children == 0 { zero.clone() } else { json!(r.children) };
    *it.next().unwrap() = Value::String(qid);
    *it.next().unwrap() = Value::String(title);
    *it.next().unwrap() = Value::String(state_word(t).into());
    *it.next().unwrap() = Value::String(when);
    *it.next().unwrap() = Value::String(agents_note(st, id));
    *it.next().unwrap() = Value::Bool(t.pinned);
    *it.next().unwrap() = Value::String(disp.into());
    *it.next().unwrap() = Value::String(want_s.into());
    *it.next().unwrap() = Value::Bool(!t.deleted);
    *it.next().unwrap() = Value::Array(lead);
    *it.next().unwrap() = Value::Array(trail);
    Value::Object(m)
}

/// Side.want (0.14): what a red row wants, said where its age goes: "approval" (a permission waits), "question" (an ask is open), "failed"
/// (its turn failed and nothing waits); "" for any other row. The same word ranks the palette's threads that wait on the person (Urg.rank).
pub fn want(st: &State, id: &str, status: &str) -> &'static str {
    match status {
        "failed" => "failed",
        "blocked" => {
            if st.ask_data.iter().any(|a| a.1 == id && a.2 == "approval") { "approval" }
            else if st.pebble.has_open_ask(id) { "question" }
            else if st.threads.get(id).map_or(false, |t| t.pending > 0) { "approval" } else { "" }
        }
        _ => "",
    }
}

/// Signal.display.note: a stall says why; else the subagent badge (Subs.count.ix: unfinished child tasks + subagent rows at work)
fn agents_note(st: &State, id: &str) -> String {
    if signal::stalled(st, id) {
        let why = st.settings.get(&format!("liveness.{id}")).and_then(|v| serde_json::from_str::<Value>(v).ok()).and_then(|v| v.get("reason").and_then(|r| r.as_str().map(|s| s.to_string()))).unwrap_or_default();
        return format!("Stalled: {why}");
    }
    let kids = st.pebble.active_task_count(id);
    let agents = if st.pebble.has_active_bg(id) {
        let bg = st.settings.get(&format!("bg.{id}")).map(|s| s.as_str()).unwrap_or("");
        bg.split('\n').filter(|l| !l.is_empty()).filter(|l| l.split('\t').nth(4).map_or(false, |k| k == "subagent") && !l.split('\t').nth(1).unwrap_or("").starts_with("\u{1}ended:")).count()
    } else {
        0
    };
    let n = kids + agents;
    match n { 0 => String::new(), 1 => "1 subthread".into(), n => format!("{n} subthreads") }
}

/// Delegated task child threads hidden under their parent (excluding bot threads and orphans).
fn task_kids_hidden<'a>(st: &'a State) -> HashSet<&'a str> {
    if st.tasks.is_empty() { return HashSet::new(); }
    st.tasks.values()
        .filter(|(parent, child, _, _)| !st.bot_threads_has(parent) && st.threads.contains_key(child.as_str()) && !display_parent(st, child).is_empty())
        .map(|(_, c, _, _)| c.as_str())
        .collect()
}
/// Kids.set: delegated child threads live under their parent, not in the sidebar's roots, except a bot's (a bot's delegated work is a
/// thread of its own); a child with no visible parent stays reachable
fn kids_hidden<'a>(st: &'a State) -> HashSet<&'a str> {
    if st.tasks.is_empty() && st.swarm_of.is_empty() { return HashSet::new(); }
    let mut k = task_kids_hidden(st);
    // a swarm's members (docs/SWARM.md): the swarm is one row of its project, its threads open from its page
    k.extend(st.swarm_of.keys().map(String::as_str));
    k
}
/// A swarm idle for 24 hours settles out of the sidebar and auto-ends when paused (`bots/life.rs` `IDLE`).
pub const SWARM_STALE: u64 = 24 * 3600;

/// Members of a swarm whose turn is running now (or waiting on restart carry).
pub fn swarm_working(st: &State, r: &crate::state::RoomNav) -> usize {
    r.threads.iter().filter(|t| st.threads.get(t.as_str()).map_or(false, |x| {
        x.turn == Turn::Running || (x.turn == Turn::Interrupted && st.settings.get(&format!("carry.wait.{t}")).map_or(false, |v| v == "1"))
    })).count()
}
/// Whether any member of the swarm owns running background/watched/delegated work.
pub fn swarm_monitoring(st: &State, r: &crate::state::RoomNav) -> bool {
    r.threads.iter().any(|t| crate::state::visible::owns_work(st, t))
}
/// When the person settled a swarm (`sidebar.swarm.settled.<room>`), 0 for never.
pub fn swarm_settled_at(st: &State, id: &str) -> u64 {
    st.settings.get(&format!("sidebar.swarm.settled.{id}")).and_then(|v| v.parse().ok()).unwrap_or(0)
}
/// Whether a swarm was settled by the person and has had no newer activity, active work, or open ask since.
pub fn swarm_settled(st: &State, id: &str, r: &crate::state::RoomNav) -> bool {
    let at = swarm_settled_at(st, id);
    at > 0 && at >= r.last && swarm_working(st, r) == 0 && !swarm_monitoring(st, r) && !r.threads.iter().any(|t| crate::state::visible::wants_person(st, t))
}

/// A live swarm as the sidebar's sections place it (lane J, present/sections.rs): one row under its project, opened by `nav`. `need`: what it wants of the
/// person, in one line with its actions (present/swarm_need.rs), when anything.
#[derive(Clone, Debug, PartialEq)]
pub struct SwarmRow { pub id: String, pub project: String, pub title: String, pub word: &'static str, pub activity: u64, pub nav: String, pub need: Option<crate::present::swarm_need::Need>, pub working: usize, pub monitoring: bool, pub asking: bool, pub settled: bool }
/// The live swarms (active or paused), newest first. `word` in the sections' words: `needs` when it waits on the person (a guard paused it and the pause is
/// theirs, a member asks or needs their sign-in), `failed` when a member's last turn failed for another reason, `running` when not paused and at least one
/// member is working or monitoring owned work, else `idle` (paused by person/starter, settled, or 0 working). A swarm's member threads are in `State::swarm_of`: they are no row of their own.
pub fn live_swarms(st: &State) -> Vec<SwarmRow> {
    let mut kbuf = String::with_capacity(64);
    let mut v: Vec<SwarmRow> = st.rooms_nav.iter().filter(|(_, r)| r.swarm_live()).map(|(id, r)| {
        let mut working = 0usize;
        let mut monitoring = false;
        let mut asking = false;
        let mut any_failed = false;
        for t in &r.threads {
            let th = st.threads.get(t.as_str());
            if let Some(x) = th {
                if x.turn == Turn::Running {
                    working += 1;
                } else if x.turn == Turn::Interrupted && (x.pebble_bits & crate::state::PB_CARRY_WAIT) != 0 {
                    working += 1;
                } else if x.turn == Turn::Failed {
                    any_failed = true;
                }
                if !monitoring && (x.pebble_bits & crate::state::PB_OWNS_WORK) != 0 {
                    monitoring = true;
                }
                if !asking && (x.pebble_bits & crate::state::PB_WANTS_PERSON) != 0 {
                    asking = true;
                }
            } else {
                if !monitoring && crate::state::visible::owns_work(st, t) { monitoring = true; }
                if !asking && crate::state::visible::wants_person(st, t) { asking = true; }
            }
        }
        kbuf.clear();
        kbuf.push_str("sidebar.swarm.settled.");
        kbuf.push_str(id);
        let settled_at = st.settings.get(kbuf.as_str()).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let settled = settled_at > 0 && settled_at >= r.last && working == 0 && !monitoring && !asking;
        // Fast path: healthy running/idle swarm (not paused, no failed or asking member) never produces a Need.
        // Avoids up to 128 BTreeMap `room.member.*` lookups + JSON parses per live swarm on every sidebar build.
        let need = if settled || (r.state != "paused" && !asking && !any_failed) {
            None
        } else {
            kbuf.clear();
            kbuf.push_str("room.need.");
            kbuf.push_str(id);
            let rec: Value = st.settings.get(kbuf.as_str()).and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
            let mut names: Vec<String> = Vec::with_capacity(r.threads.len());
            let mut ms_flags: Vec<(Option<&Thread>, bool, bool)> = Vec::with_capacity(r.threads.len());
            for t in &r.threads {
                let th = st.threads.get(t.as_str());
                let m_failed = th.is_some_and(|x| x.turn == Turn::Failed);
                let m_asking = match th {
                    Some(x) => (x.pebble_bits & crate::state::PB_WANTS_PERSON) != 0,
                    None => crate::state::visible::wants_person(st, t),
                };
                let name = if m_failed || m_asking {
                    kbuf.clear();
                    kbuf.push_str("room.member.");
                    kbuf.push_str(id);
                    kbuf.push_str(".thread:");
                    kbuf.push_str(t);
                    st.settings.get(kbuf.as_str())
                        .and_then(|s| serde_json::from_str::<Value>(s).ok())
                        .and_then(|m| m["name"].as_str().map(str::to_string))
                        .unwrap_or_else(|| "peer".into())
                } else {
                    String::new()
                };
                names.push(name);
                ms_flags.push((th, m_failed, m_asking));
            }
            let ms: Vec<crate::present::swarm_need::Member> = r.threads.iter().zip(names.iter()).zip(ms_flags.iter()).map(|((t, n), &(th, failed, m_asking))| {
                crate::present::swarm_need::Member { thread: t, name: n, provider: th.map_or("", |x| x.provider.as_str()), failed, asking: m_asking }
            }).collect();
            crate::present::swarm_need::of(&r.state, &r.reason, &rec, &ms)
        };
        let active = r.state != "paused" && (working > 0 || monitoring);
        let word = if settled { "idle" } else {
            match need.as_ref().map(|n| n.why) { Some("failed") => "failed", Some(_) => "needs", None if active => "running", None => "idle" }
        };
        SwarmRow { id: id.clone(), project: r.project.clone(), title: r.name.clone(), word, activity: r.last, nav: format!("@room:{id}"), need, working, monitoring, asking, settled } }).collect();
    v.sort_by(|a, b| b.activity.cmp(&a.activity).then(a.id.cmp(&b.id))); v
}
/// A project's swarms as sidebar rows, newest first: the live unsettled ones only (active or paused; one that is over or settled leaves).
/// `working`: members whose turn runs now. A row opens the swarm's room page (`@room:<id>`).
pub fn swarm_rows(st: &State, o: &Opts, pid: &str) -> Vec<Value> {
    let mut v: Vec<(&String, &crate::state::RoomNav)> = st.rooms_nav.iter().filter(|(id, r)| r.swarm_live() && r.project == pid && !swarm_settled(st, id, r)).collect();
    swarm_rows_from(st, o, &mut v)
}
fn swarm_rows_from(st: &State, o: &Opts, v: &mut [(&String, &crate::state::RoomNav)]) -> Vec<Value> {
    if v.is_empty() { return vec![] }
    v.sort_by(|a, b| b.1.created.cmp(&a.1.created).then(b.0.cmp(a.0)));
    v.iter().map(|(id, r)| { let working = swarm_working(st, r); let monitoring = swarm_monitoring(st, r);
        json!({"id":q(o, id),"name":r.name,"state":if r.state.is_empty() { "active" } else { r.state.as_str() },"members":r.threads.len(),"working":working,"monitoring":monitoring,"ago":ago(o.now, r.last),"nav":format!("@room:{id}"),
            "remote":r.threads.iter().filter(|t| t.contains('~')).count()}) }).collect()
}

struct Shelves<'a> { pinned: Vec<&'a str>, active: Vec<&'a str>, settled: Vec<&'a str>, hidden: Vec<&'a str>, snoozed: Vec<&'a str> }

fn shelves_of<'a>(st: &'a State, project: &str, now: u64, kids: &HashSet<&str>) -> Shelves<'a> {
    let ids: Vec<(&str, &Thread)> = st.pebble.project_threads(project).into_iter().flatten()
        .filter(|i| !kids.contains(i.as_str()) && !st.run_hidden(i))
        .filter_map(|i| st.threads.get(i).map(|t| (i.as_str(), t)))
        .collect();
    shelves_from(st, &ids, now)
}
/// Every project's listed conversations (a hidden child and a bot's run are not): one pass over the threads for all the projects of a plan,
/// carrying `&Thread` directly to eliminate repeated `st.threads[id]` lookups during shelf sorting and `latest` computation.
#[cfg(test)]
fn listed_by_project<'a>(st: &'a State, kids: &HashSet<&str>) -> HashMap<&'a str, Vec<(&'a str, &'a Thread)>> {
    let mut m: HashMap<&str, Vec<(&str, &Thread)>> = HashMap::with_capacity(st.projects.len());
    let has_kids = !kids.is_empty();
    for (i, t) in &st.threads {
        if (!has_kids || !kids.contains(i.as_str())) && !st.run_hidden(i) {
            m.entry(t.project.as_str()).or_default().push((i.as_str(), t));
        }
    }
    m
}
/// The shelves of one project's listed conversations (ties broken by id order, matching sorted input).
fn shelves_from<'a>(st: &'a State, ids: &[(&'a str, &'a Thread)], now: u64) -> Shelves<'a> {
    shelves_from_opt(st, ids, now, true, true, false)
}
fn shelves_from_opt<'a>(st: &'a State, ids: &[(&'a str, &'a Thread)], now: u64, sort_settled: bool, sort_hidden: bool, skip_deleted: bool) -> Shelves<'a> {
    let mut pinned: Vec<(&'a str, &'a Thread)> = vec![];
    let mut active: Vec<(&'a str, &'a Thread)> = vec![];
    let mut settled_pairs: Vec<(&'a str, &'a Thread)> = if sort_settled { Vec::with_capacity(ids.len()) } else { vec![] };
    let mut settled_raw: Vec<&'a str> = if sort_settled { vec![] } else { Vec::with_capacity(ids.len()) };
    let mut hidden: Vec<&'a str> = vec![];
    let mut snoozed: Vec<(&'a str, u64)> = vec![];
    let has_snooze = !st.snooze_until.is_empty();
    for &(id, t) in ids {
        if skip_deleted && t.deleted { continue }
        let until = if has_snooze { st.snooze_until.get(id).copied().unwrap_or(0) } else { 0 };
        match shelf_at(t, until, now) {
            Shelf::Pinned => pinned.push((id, t)),
            Shelf::Active => active.push((id, t)),
            Shelf::Settled => if sort_settled { settled_pairs.push((id, t)) } else { settled_raw.push(id) },
            Shelf::Hidden => hidden.push(id),
            Shelf::Snoozed => snoozed.push((id, until)),
        }
    }
    // Sidebar.order.at: newest first (rank), settled by settle time, snoozed soonest to wake; ties keep id order
    if pinned.len() > 1 { pinned.sort_unstable_by(|(ia, ta), (ib, tb)| slot_cmp_threads(st, "pinned", ia, ta, ib, tb).then_with(|| ia.cmp(ib))); }
    if active.len() > 1 { active.sort_unstable_by(|(ia, ta), (ib, tb)| slot_cmp_threads(st, "active", ia, ta, ib, tb).then_with(|| ia.cmp(ib))); }
    let settled = if sort_settled {
        if settled_pairs.len() > 1 { settled_pairs.sort_unstable_by(|(ia, ta), (ib, tb)| tb.settled_at.cmp(&ta.settled_at).then_with(|| ia.cmp(ib))); }
        settled_pairs.into_iter().map(|(id, _)| id).collect()
    } else {
        settled_raw
    };
    if snoozed.len() > 1 { snoozed.sort_unstable_by(|(ia, ua), (ib, ub)| ua.cmp(ub).then_with(|| ia.cmp(ib))); }
    if sort_hidden && hidden.len() > 1 { hidden.sort_unstable(); }
    Shelves {
        pinned: pinned.into_iter().map(|(id, _)| id).collect(),
        active: active.into_iter().map(|(id, _)| id).collect(),
        settled,
        hidden,
        snoozed: snoozed.into_iter().map(|(id, _)| id).collect(),
    }
}

/// Tree.shelves.k: the subtree sits on the earliest shelf of any of its conversations: each shelf lists the ROOTS of what it holds, once
fn tree_shelves<'a>(st: &'a State, s: &Shelves<'a>) -> Shelves<'a> {
    let any_kid = [&s.pinned, &s.active, &s.settled, &s.hidden, &s.snoozed].iter().any(|v| v.iter().any(|id| st.pebble.has_thread_parent(id)));
    let alive = |v: &Vec<&'a str>| -> Vec<&'a str> { v.iter().copied().filter(|id| !st.threads[*id].deleted).collect() };
    if !any_kid { return Shelves { pinned: alive(&s.pinned), active: alive(&s.active), settled: alive(&s.settled), hidden: alive(&s.hidden), snoozed: alive(&s.snoozed) } }
    let roots = |v: &Vec<&'a str>, seen: &mut HashSet<&'a str>| -> Vec<&'a str> {
        let mut out = vec![];
        for id in v { if st.threads[*id].deleted { continue } let r = root(st, id); let Some((k, _)) = st.threads.get_key_value(r) else { continue }; if seen.insert(k.as_str()) { out.push(k.as_str()); } }
        out
    };
    let mut seen: HashSet<&str> = HashSet::new();
    let pinned = roots(&s.pinned, &mut seen); let active = roots(&s.active, &mut seen); let snoozed = roots(&s.snoozed, &mut seen); let settled = roots(&s.settled, &mut seen);
    let mut seen_h: HashSet<&str> = HashSet::new(); let hidden = roots(&s.hidden, &mut seen_h);
    Shelves { pinned, active, settled, hidden, snoozed }
}
fn tree_shelves_owned<'a>(
    st: &'a State,
    s: Shelves<'a>,
    proj_has_kid: bool,
    child_display_parent: &crate::state::FastMap<&'a str, &'a str>,
) -> Shelves<'a> {
    if !proj_has_kid || child_display_parent.is_empty() { return s }
    let total_live = s.pinned.len() + s.active.len() + s.snoozed.len() + s.settled.len();
    let roots = |v: &[&'a str], seen: &mut crate::state::FastSet<&'a str>| -> Vec<&'a str> {
        let mut out = Vec::with_capacity(v.len());
        for &id in v {
            // Fast path: threads with no display parent are always their own root; skip
            // `display_parent` / `parent_raw` / `chain_ok` and `st.threads.get_key_value`.
            let k = if !child_display_parent.contains_key(id) {
                id
            } else {
                let r = root(st, id);
                if std::ptr::eq(r, id) || r == id {
                    id
                } else {
                    let Some((k, _)) = st.threads.get_key_value(r) else { continue };
                    k.as_str()
                }
            };
            if seen.insert(k) { out.push(k); }
        }
        out
    };
    let mut seen: crate::state::FastSet<&'a str> = crate::state::FastSet::with_capacity_and_hasher(total_live, Default::default());
    let pinned = roots(&s.pinned, &mut seen); let active = roots(&s.active, &mut seen); let snoozed = roots(&s.snoozed, &mut seen); let settled = roots(&s.settled, &mut seen);
    let mut seen_h: crate::state::FastSet<&'a str> = crate::state::FastSet::with_capacity_and_hasher(s.hidden.len(), Default::default()); let hidden = roots(&s.hidden, &mut seen_h);
    Shelves { pinned, active, settled, hidden, snoozed }
}

fn project_json<S: std::hash::BuildHasher>(st: &State, o: &Opts, pid: &str, sh: &Shelves, kids_by: &HashMap<&str, Vec<&str>, S>, quiet: bool) -> Value {
    let p = &st.projects[pid];
    let rows = |ids: &[&str], shelf_of: &dyn Fn(&str) -> u8| -> Vec<Value> {
        let roots: Vec<&str> = ids.to_vec();
        tree_rows(st, &roots, o.selected, kids_by).iter().map(|r| {
            let until = st.snooze_until.get(r.id).copied().unwrap_or(0);
            thread_json(st, o, r, shelf_of(r.id), until)
        }).collect()
    };
    let shelf_num = |id: &str| -> u8 { let t = &st.threads[id]; let until = st.snooze_until.get(id).copied().unwrap_or(0); match shelf_at(t, until, o.now) { Shelf::Settled => 1, Shelf::Snoozed => 2, Shelf::Hidden => 3, _ => 0 } };
    let mut live_ids: Vec<&str> = sh.pinned.clone(); live_ids.extend(sh.active.iter().copied());
    // Archive.of: archived (not deleted) newest first
    let mut arch: Vec<&str> = sh.hidden.iter().copied().filter(|id| st.threads[*id].archived && !st.threads[*id].deleted).collect();
    arch.sort_by(|a, b| rank(&st.threads[*b]).cmp(&rank(&st.threads[*a])));
    json!({"machine": "", "quiet": quiet, "id": q(o, pid), "title": p.title, "root": p.root, "icon": "folder", "open": o.open.contains(pid),
           "threads": rows(&live_ids, &shelf_num), "snoozedShelf": "Snoozed", "snoozed": rows(&sh.snoozed, &shelf_num), "shelf": format!("Settled {}", sh.settled.len()),
           "settled": rows(&sh.settled, &shelf_num), "value": format!("{}|arch:{}", o.hub, pid), "archOpen": o.open.contains(&format!("arch:{pid}")), "archived": rows(&arch, &shelf_num), "swarms": swarm_rows(st, o, pid)})
}

struct Planned<'a> { id: &'a str, created: u64, latest: u64, key: &'a str, sh: Shelves<'a>, settled_sorted: bool, settled_count: usize, proj_has_kid: bool }

/// A borrowed sidebar plan: existing ordering, shelves and tree metadata, with no row JSON yet.
/// The caller pages its project identities first, then pages each visible list before rendering rows.
pub struct Plan<'a> {
    st: &'a State, o: &'a Opts<'a>, kids_by: crate::state::FastMap<&'a str, Vec<&'a str>>,
    projects: Vec<Planned<'a>>, order: Vec<(usize,bool)>, by_id: crate::state::FastMap<&'a str, (usize, bool)>,
    swarms_by_proj: crate::state::FastMap<&'a str, Vec<(&'a String, &'a crate::state::RoomNav)>>,
    has_arch_open: bool,
    selected_ancestors: Vec<&'a str>,
    tree_overrides: crate::state::FastMap<&'a str, bool>,
    approvals: crate::state::FastSet<&'a str>,
    older_n: usize,
}

pub fn plan<'a>(st: &'a State, o: &'a Opts<'a>) -> Plan<'a> {
    plan_for_mode(st, o, true)
}

/// Like `plan`, but when `need_closed_settled` is false (e.g. projects mode with empty query),
/// closed projects without subthreads only count settled threads instead of allocating/filling a `Vec<&str>`.
pub fn plan_for_mode<'a>(st: &'a State, o: &'a Opts<'a>, need_closed_settled: bool) -> Plan<'a> {
    prof!("present.sidebar.plan");
    let mut kids_by: crate::state::FastMap<&str, Vec<&str>> = crate::state::FastMap::default();
    let mut projects_with_kids: crate::state::FastSet<&str> = crate::state::FastSet::default();
    let mut child_display_parent: crate::state::FastMap<&str, &str> = crate::state::FastMap::default();
    if st.pebble.thread_parents().next().is_some() {
        let mut all: Vec<(&str, &Thread)> = st.pebble.thread_parents()
            .filter_map(|(i, _)| st.threads.get_key_value(i).map(|(k, t)| (k.as_str(), t)))
            .collect();
        all.sort_unstable_by(|a, b| tree_before(*a, *b));
        child_display_parent.reserve(all.len());
        for (id, t) in all {
            projects_with_kids.insert(t.project.as_str());
            let p = display_parent(st, id);
            if !p.is_empty() {
                child_display_parent.insert(id, p);
                kids_by.entry(p).or_default().push(id);
            }
        }
    }
    let has_child_parents = !child_display_parent.is_empty();
    let has_swarms = !st.swarm_of.is_empty();
    let has_snooze = !st.snooze_until.is_empty();
    // a removed project keeps its row while its thread is the one open (the row goes when another is chosen)
    let open_project = st.threads.get(o.selected).map(|t| t.project.as_str()).unwrap_or("");
    let has_order_keys = !st.order_keys.is_empty();
    struct Bucket<'a> {
        id: &'a str,
        created: u64,
        latest: u64,
        proj_has_kid: bool,
        need_settled_sort: bool,
        collect_settled: bool,
        settled_count: usize,
        pinned: Vec<(&'a str, &'a Thread)>,
        active: Vec<(&'a str, &'a Thread)>,
        settled_pairs: Vec<(&'a str, &'a Thread)>,
        settled_raw: Vec<&'a str>,
        hidden: Vec<&'a str>,
        snoozed: Vec<(&'a str, u64)>,
    }
    let mut buckets: Vec<Bucket<'a>> = Vec::with_capacity(st.projects.len());
    let mut proj_idx: crate::state::FastMap<&'a str, usize> = crate::state::FastMap::with_capacity_and_hasher(st.projects.len(), Default::default());
    for (id, p) in &st.projects {
        if p.removed && id != open_project { continue }
        // Side.projs.keep: the Scratch project and Quick Chats sentinel are not listed among projects
        if (id.rsplit('~').next() == Some("scratch") && !id.contains('~')) || id.split_once('~').map_or(false, |(_, l)| l == "scratch") || is_chats(id) { continue }
        let proj_has_kid = projects_with_kids.contains(id.as_str());
        let is_open = o.open.contains(id.as_str());
        let need_settled_sort = proj_has_kid && (is_open || !o.query.is_empty());
        let collect_settled = need_closed_settled || proj_has_kid || is_open || !o.query.is_empty();
        let idx = buckets.len();
        proj_idx.insert(id.as_str(), idx);
        let cap_settled = if !collect_settled || need_settled_sort { 0 } else { st.pebble.project_threads(id.as_str()).map_or(0, |s| s.len()) };
        buckets.push(Bucket {
            id: id.as_str(),
            created: p.created,
            latest: p.created,
            proj_has_kid,
            need_settled_sort,
            collect_settled,
            settled_count: 0,
            pinned: Vec::new(),
            active: Vec::new(),
            settled_pairs: Vec::new(),
            settled_raw: Vec::with_capacity(cap_settled),
            hidden: Vec::new(),
            snoozed: Vec::new(),
        });
    }
    // Single pass over `st.threads`: bucket directly into shelves + compute `latest`, avoiding intermediate
    // per-project `Vec<(&str, &Thread)>` allocations and skipping `kids`/`runs`/`snooze_until` lookups via `Thread::pebble_bits`.
    for (id, t) in &st.threads {
        if t.project.is_empty() { continue }
        let bits = t.pebble_bits;
        if (bits & crate::state::PB_RUN) != 0
            || ((bits & crate::state::PB_SWARM_MEMBER) != 0 && has_swarms && st.swarm_of.contains_key(id.as_str()))
            || ((bits & crate::state::PB_TASK_CHILD) != 0
                && has_child_parents
                && child_display_parent.contains_key(id.as_str())
                && ((bits & crate::state::PB_NON_BOT_TASK_CHILD) != 0
                    || st.pebble.has_any_non_bot_task_parent(id.as_str(), st)))
            || crate::state::is_mail_run_id(id)
        {
            continue;
        }
        let Some(&idx) = proj_idx.get(t.project.as_str()) else { continue };
        let b = &mut buckets[idx];
        // Side.latest: a thread's last move for its project's place; settling by hand counts
        let touched = if t.override_ == Override::ForcedSettled { t.activity.max(t.settled_at) } else { t.activity };
        if touched > b.latest { b.latest = touched; }
        if t.deleted { continue }
        let until = if has_snooze && (bits & crate::state::PB_SNOOZE) != 0 { st.snooze_until.get(id.as_str()).copied().unwrap_or(0) } else { 0 };
        match shelf_at(t, until, o.now) {
            Shelf::Pinned => b.pinned.push((id.as_str(), t)),
            Shelf::Active => b.active.push((id.as_str(), t)),
            Shelf::Settled => {
                b.settled_count += 1;
                if b.need_settled_sort { b.settled_pairs.push((id.as_str(), t)) }
                else if b.collect_settled { b.settled_raw.push(id.as_str()) }
            }
            Shelf::Hidden => b.hidden.push(id.as_str()),
            Shelf::Snoozed => b.snoozed.push((id.as_str(), until)),
        }
    }
    let mut ps: Vec<Planned> = Vec::with_capacity(buckets.len());
    let mut kbuf = String::with_capacity(48);
    for mut b in buckets {
        if b.pinned.len() > 1 {
            if has_order_keys {
                b.pinned.sort_unstable_by(|(ia, ta), (ib, tb)| slot_cmp_threads(st, "pinned", ia, ta, ib, tb).then_with(|| ia.cmp(ib)));
            } else {
                b.pinned.sort_unstable_by(|(ia, ta), (ib, tb)| rank(tb).cmp(&rank(ta)).then_with(|| ia.cmp(ib)));
            }
        }
        if b.active.len() > 1 {
            if has_order_keys {
                b.active.sort_unstable_by(|(ia, ta), (ib, tb)| slot_cmp_threads(st, "active", ia, ta, ib, tb).then_with(|| ia.cmp(ib)));
            } else {
                b.active.sort_unstable_by(|(ia, ta), (ib, tb)| rank(tb).cmp(&rank(ta)).then_with(|| ia.cmp(ib)));
            }
        }
        let settled = if b.need_settled_sort {
            if b.settled_pairs.len() > 1 { b.settled_pairs.sort_unstable_by(|(ia, ta), (ib, tb)| tb.settled_at.cmp(&ta.settled_at).then_with(|| ia.cmp(ib))); }
            b.settled_pairs.into_iter().map(|(id, _)| id).collect()
        } else {
            b.settled_raw
        };
        if b.snoozed.len() > 1 { b.snoozed.sort_unstable_by(|(ia, ua), (ib, ub)| ua.cmp(ub).then_with(|| ia.cmp(ib))); }
        let raw = Shelves {
            pinned: b.pinned.into_iter().map(|(id, _)| id).collect(),
            active: b.active.into_iter().map(|(id, _)| id).collect(),
            settled,
            hidden: b.hidden,
            snoozed: b.snoozed.into_iter().map(|(id, _)| id).collect(),
        };
        let sh = tree_shelves_owned(st, raw, b.proj_has_kid, &child_display_parent);
        let settled_count = if b.proj_has_kid { sh.settled.len() } else { b.settled_count };
        let key = if has_order_keys { kbuf.clear(); kbuf.push_str("project:"); kbuf.push_str(b.id); order_key_hex(st, &kbuf, "active") } else { "" };
        ps.push(Planned { id: b.id, created: b.created, latest: b.latest, key, sh, settled_sorted: b.need_settled_sort, settled_count, proj_has_kid: b.proj_has_kid });
    }
    // PSlot.before: keyed projects first, by key; then SRow.before. (`latest` is the group rank: live, quiet or older)
    ps.sort_unstable_by(|a, b| {
        let by_row = b.created.cmp(&a.created).then(a.id.cmp(b.id)); // SRow.before: the project's creation time, newest first, then id
        match (a.key.is_empty(), b.key.is_empty()) {
            (false, false) => match key_cmp_hex(a.key, b.key) { std::cmp::Ordering::Equal => by_row, o => o },
            (false, true) => std::cmp::Ordering::Less, (true, false) => std::cmp::Ordering::Greater, (true, true) => by_row,
        }
    });
    let (mut live, mut quiet, mut older) = (vec![], vec![], vec![]);
    for (i, p) in ps.iter().enumerate() {
        let is_live = !(p.sh.pinned.is_empty() && p.sh.active.is_empty() && p.sh.snoozed.is_empty());
        if is_live { live.push(i) } else if p.latest.saturating_add(QUIET_DAYS) > o.now { quiet.push(i) } else { older.push(i) }
    }
    let mut order = Vec::with_capacity(ps.len());
    for i in live { order.push((i, false)); }
    for i in quiet { order.push((i, true)); }
    // the project holding the open thread stays in the list even among the older ones (Side.cur.held)
    let held=st.threads.get(o.selected).map(|t|t.project.as_str()).unwrap_or("");
    let mut older_n = 0;
    for i in older {
        let is_held = ps[i].id == held;
        if o.older_open || is_held { order.push((i, true)); }
        if o.older_open || !is_held { older_n += 1; }
    }
    let mut by_id = crate::state::FastMap::with_capacity_and_hasher(order.len(), Default::default());
    for &(i, quiet) in &order { by_id.insert(ps[i].id, (i, quiet)); }
    let mut swarms_by_proj: crate::state::FastMap<&str, Vec<(&String, &crate::state::RoomNav)>> = crate::state::FastMap::default();
    for (id, r) in &st.rooms_nav {
        if r.swarm_live() && !swarm_settled(st, id, r) {
            swarms_by_proj.entry(r.project.as_str()).or_default().push((id, r));
        }
    }
    let has_arch_open = !o.open.is_empty() && o.open.iter().any(|k| k.starts_with("arch:"));
    let mut selected_ancestors: Vec<&str> = Vec::new();
    let tree_overrides: crate::state::FastMap<&str, bool> = if !kids_by.is_empty() {
        if !o.selected.is_empty() {
            let mut cur = o.selected;
            for _ in 0..64 {
                if cur.is_empty() { break }
                let p = display_parent(st, cur);
                if p.is_empty() { break }
                selected_ancestors.push(p);
                cur = p;
            }
        }
        st.settings_prefix("thread.tree.")
            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("thread.tree.").map(|id| (id, v == "1"))).flatten())
            .collect()
    } else {
        crate::state::FastMap::default()
    };
    let approvals: crate::state::FastSet<&str> = if st.ask_data.is_empty() {
        crate::state::FastSet::default()
    } else {
        st.ask_data.iter().filter(|a| a.2 == "approval").map(|a| a.1.as_str()).collect()
    };
    Plan { st, o, kids_by, projects: ps, order, by_id, swarms_by_proj, has_arch_open, selected_ancestors, tree_overrides, approvals, older_n }
}

/// The Scratch chats (Conversation history), newest first, each with whether it wants attention (Legacy.live): the open one, one with an ask or a running turn,
/// or one still on the Pinned or Active shelf. The sidebar's group and the phones' `history.list` both read this, so they list the same chats.
pub fn scratch_chats<'a>(st: &'a State, now: u64, selected: &str) -> Vec<(&'a str, &'a Thread, bool)> {
    let mut all: Vec<(&str, &Thread)> = st.pebble.project_threads(SCRATCH).into_iter().flatten()
        .filter_map(|i| st.threads.get(i).map(|t| (i.as_str(), t)))
        .filter(|(i, t)| !t.deleted && !t.archived && display_parent(st, i).is_empty() && !st.run_hidden(i))
        .collect();
    all.sort_by(|a, b| b.1.activity.cmp(&a.1.activity).then(a.0.cmp(b.0)));
    let wants = |id: &str, t: &Thread| { let until = st.snooze_until.get(id).copied().unwrap_or(0); id == selected || t.pending > 0 || t.turn == Turn::Running || matches!(shelf_at(t, until, now), Shelf::Pinned | Shelf::Active) };
    all.into_iter().map(|(id, t)| (id, t, wants(id, t))).collect()
}

impl Plan<'_> {
    /// The sidebar's search on a thread: its title, or any below it in the tree (the row that shows it).
    fn tree_hit(&self, id: &str) -> bool {
        let (mut stack, mut fuel) = (vec![id], 1 + self.st.threads.len());
        while let Some(x) = stack.pop() {
            if fuel == 0 { break } fuel -= 1;
            if self.st.threads.get(x).map_or(false, |t| word_hit(&t.title, self.o.query)) { return true }
            if let Some(k) = self.kids_by.get(x) { stack.extend(k.iter().copied()); }
        }
        false
    }
    /// Whether the search finds a thread of this project on any shelf, folded ones too.
    pub fn has_hit(&self, id: &str) -> bool {
        self.find(id).map_or(false, |(p, _)| [&p.sh.pinned, &p.sh.active, &p.sh.snoozed, &p.sh.settled, &p.sh.hidden].iter().any(|v| v.iter().any(|t| self.tree_hit(t))))
    }
    /// Scratch chats (Legacy.live, Legacy.history): `(rows, history)`. A chat that wants attention always has its row; the rest show when the group is open or a search finds them.
    /// `history` is the rest as `{id, title}`, newest first: what the group counts and the palette jumps to. No row starts a thread: only what exists is listed.
    pub fn legacy(&self, open: bool) -> (Vec<Value>, Vec<Value>) {
        let (st, o) = (self.st, self.o);
        let (mut rows, mut history) = (vec![], vec![]);
        for (id, t, live) in scratch_chats(st, o.now, o.selected) {
            if !live { if history.len() < JUMP_MAX { history.push(json!({"id": q(o, id), "title": t.title})); } }
            if !word_hit(&t.title, o.query) || !(live || open) { continue }
            let r = Row { id, t, depth: 0, expanded: false, children: self.kids_by.get(id).map_or(0, |k| k.len()) };
            let mut j = thread_json(st, o, &r, 0, 0); j["project"] = json!(NO_PROJECT); rows.push(j);
        }
        (rows, history)
    }
    /// How many projects are in the Older group (no live thread, quiet for more than QUIET_DAYS): drawn only once it is opened
    pub fn older_count(&self) -> usize { self.older_n }
    pub fn ids(&self) -> Vec<&str> { self.order.iter().map(|(i,_)|self.projects[*i].id).collect() }
    /// Where a listed project stands among other machines' projects (`merge_ordered`): its group (0 live, 1 quiet, 2 older), then its
    /// last move, newest first; None when it is not listed. (Within one machine its own order stands: manual keys, then creation.)
    pub fn place(&self, id: &str) -> Option<(u8, std::cmp::Reverse<u64>)> {
        let (p, _) = self.find(id)?;
        let live = !(p.sh.pinned.is_empty() && p.sh.active.is_empty() && p.sh.snoozed.is_empty());
        Some((if live { 0 } else if p.latest.saturating_add(QUIET_DAYS) > self.o.now { 1 } else { 2 }, std::cmp::Reverse(p.latest)))
    }
    fn find(&self,id: &str) -> Option<(&Planned<'_>,bool)> {
        self.by_id.get(id).map(|&(i, quiet)| (&self.projects[i], quiet))
    }
    pub fn list_count(&self,ids: &[&str]) -> usize {
        let has_open = !self.o.open.is_empty();
        ids.iter().filter_map(|id|self.find(id)).map(|(p,_)| {
            usize::from(!p.sh.pinned.is_empty() || !p.sh.active.is_empty()) + usize::from(!p.sh.snoozed.is_empty())
                + usize::from(has_open && self.o.open.contains(p.id) && !p.sh.settled.is_empty())
                + usize::from(self.has_arch_open && !p.sh.hidden.is_empty() && self.o.open.contains(&format!("arch:{}",p.id)))
        }).sum()
    }
    /// Build only the rows selected by `choose` (indices into each list of visible tree identities).
    /// The chooser owns paging, not order/group/tree semantics. A hidden shelf offers an empty list.
    pub fn project(&self,id: &str,choose: &mut dyn FnMut(&str,&[&str])->(Vec<usize>,Value)) -> Option<Value> {
        use std::sync::OnceLock;
        static PROJECT_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        let (p,quiet)=self.find(id)?; let st=self.st; let o=self.o; let sh=&p.sh;
        let meta=&st.projects[id];
        // a search that only the project's threads answer shows those threads, wherever they stand; one its name answers shows the project as it is
        let narrow=!o.query.is_empty() && !fuzzy_hit(&meta.title,o.query);
        let mut live=Vec::with_capacity(sh.pinned.len()+sh.active.len());
        live.extend_from_slice(&sh.pinned); live.extend_from_slice(&sh.active);
        let settled_open = !o.open.is_empty() && o.open.contains(id);
        let arch_open = self.has_arch_open && o.open.contains(&format!("arch:{id}"));
        let (arch, arch_count): (Vec<&str>, usize) = if sh.hidden.is_empty() {
            (Vec::new(), 0)
        } else if arch_open || narrow {
            let mut a: Vec<(&str, u64)> = sh.hidden.iter().copied()
                .filter_map(|id| {
                    let t = &st.threads[id];
                    (t.archived && !t.deleted).then(|| (id, rank(t)))
                })
                .collect();
            a.sort_by(|x, y| y.1.cmp(&x.1));
            let n = a.len(); (a.into_iter().map(|(id, _)| id).collect(), n)
        } else if !p.proj_has_kid {
            (vec![], sh.hidden.len())
        } else {
            (vec![], sh.hidden.iter().filter(|id| st.threads[**id].archived && !st.threads[**id].deleted).count())
        };
        let settled_sorted_buf: Vec<&str>;
        let settled_roots: &[&str] = if (settled_open || narrow) && !p.settled_sorted {
            let mut pairs: Vec<(&str, u64)> = sh.settled.iter().copied().map(|tid| (tid, st.threads[tid].settled_at)).collect();
            pairs.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
            settled_sorted_buf = pairs.into_iter().map(|(tid, _)| tid).collect();
            &settled_sorted_buf
        } else {
            &sh.settled
        };
        let swarms = match self.swarms_by_proj.get(id) {
            Some(v) => { let mut list = v.clone(); swarm_rows_from(st, o, &mut list) }
            None => vec![],
        };
        let mut proj_map = PROJECT_TMPL.get_or_init(|| {
            let mut m = serde_json::Map::with_capacity(20);
            m.insert("machine".into(), Value::String(String::new()));
            m.insert("quiet".into(), Value::Bool(false));
            m.insert("id".into(), Value::String(String::new()));
            m.insert("title".into(), Value::String(String::new()));
            m.insert("root".into(), Value::String(String::new()));
            m.insert("icon".into(), Value::String("folder".into()));
            m.insert("open".into(), Value::Bool(false));
            m.insert("snoozedShelf".into(), Value::String("Snoozed".into()));
            m.insert("shelf".into(), Value::String(String::new()));
            m.insert("settledCount".into(), json!(0));
            m.insert("value".into(), Value::String(String::new()));
            m.insert("archOpen".into(), Value::Bool(false));
            m.insert("archivedCount".into(), json!(0));
            m.insert("swarms".into(), Value::Array(Vec::new()));
            m.insert("threads".into(), Value::Array(Vec::new()));
            m.insert("threadsPage".into(), Value::Null);
            m.insert("snoozed".into(), Value::Array(Vec::new()));
            m.insert("snoozedPage".into(), Value::Null);
            m.insert("settled".into(), Value::Array(Vec::new()));
            m.insert("settledPage".into(), Value::Null);
            m.insert("archived".into(), Value::Array(Vec::new()));
            m.insert("archivedPage".into(), Value::Null);
            m
        }).clone();
        {
            let mut it = proj_map.values_mut();
            let _ = it.next(); // machine ""
            *it.next().unwrap() = Value::Bool(quiet);
            *it.next().unwrap() = Value::String(q(o, id));
            *it.next().unwrap() = Value::String(meta.title.clone());
            *it.next().unwrap() = Value::String(meta.root.clone());
            let _ = it.next(); // icon "folder"
            *it.next().unwrap() = Value::Bool(settled_open);
            let _ = it.next(); // snoozedShelf "Snoozed"
            *it.next().unwrap() = Value::String(format!("Settled {}", p.settled_count));
            *it.next().unwrap() = json!(p.settled_count);
            *it.next().unwrap() = Value::String(format!("{}|arch:{id}", o.hub));
            *it.next().unwrap() = Value::Bool(arch_open);
            *it.next().unwrap() = json!(arch_count);
            if !swarms.is_empty() {
                *it.next().unwrap() = Value::Array(swarms);
            }
        }
        let mut project = Value::Object(proj_map);
        let flat_fast = !p.proj_has_kid && !narrow;
        let has_snooze = !st.snooze_until.is_empty();
        for (kind,page,roots,enabled) in [("threads","threadsPage",live.as_slice(),true),("snoozed","snoozedPage",sh.snoozed.as_slice(),true),
            ("settled","settledPage",settled_roots,settled_open),("archived","archivedPage",arch.as_slice(),arch_open)] {
            if !(enabled || narrow) || roots.is_empty() {
                let (_, pager) = choose(kind, &[]);
                project[page] = pager;
                continue;
            }
            if flat_fast {
                let (indices, pager) = choose(kind, roots);
                let values: Vec<Value> = indices.into_iter().filter_map(|i| roots.get(i).copied()).filter_map(|tid| {
                    let t = st.threads.get(tid)?;
                    let r = Row { id: tid, t, depth: 0, expanded: false, children: 0 };
                    let until = if has_snooze && (t.pebble_bits & crate::state::PB_SNOOZE) != 0 { st.snooze_until.get(tid).copied().unwrap_or(0) } else { 0 };
                    let shelf = match shelf_at(t, until, o.now) { Shelf::Settled => 1, Shelf::Snoozed => 2, Shelf::Hidden => 3, _ => 0 };
                    Some(thread_json_pre(st, o, &r, shelf, until, Some(&self.approvals)))
                }).collect();
                project[kind] = Value::Array(values);
                project[page] = pager;
                continue;
            }
            let mut rows = tree_rows_pre(st, roots, &self.kids_by, &self.selected_ancestors, &self.tree_overrides);
            if narrow { rows.retain(|r|r.id==o.selected || self.tree_hit(r.id)); }
            if narrow && !rows.is_empty() { match kind { "settled"=>project["open"]=json!(true), "archived"=>project["archOpen"]=json!(true), _=>{} } }
            // a search counts what it found on a folded shelf, not the whole shelf
            if narrow { let n=rows.iter().filter(|r|r.depth==0).count(); match kind { "settled"=>{ project["settledCount"]=json!(n); project["shelf"]=json!(format!("Settled {n}")); }, "archived"=>project["archivedCount"]=json!(n), _=>{} } }
            let ids: Vec<&str>=rows.iter().map(|r|r.id).collect();
            let (indices,pager)=choose(kind,&ids);
            let values: Vec<Value>=indices.into_iter().filter_map(|i|rows.get(i)).map(|r| {
                let until=if has_snooze && (r.t.pebble_bits & crate::state::PB_SNOOZE) != 0 { st.snooze_until.get(r.id).copied().unwrap_or(0) } else { 0 };
                let shelf=match shelf_at(r.t,until,o.now) { Shelf::Settled=>1,Shelf::Snoozed=>2,Shelf::Hidden=>3,_=>0 };
                thread_json_pre(st,o,r,shelf,until,Some(&self.approvals))
            }).collect();
            project[kind]=Value::Array(values); project[page]=pager;
        }
        Some(project)
    }
}

impl Plan<'_> {
    /// Urg.display: how much a thread waits on the person (higher first): an approval, a question, a failure, a finished or stopped turn, work, idle; pinned ahead within each; a stall above all.
    fn urgency(&self, id: &str, t: &Thread) -> u64 {
        let pin = u64::from(t.pinned);
        if signal::stalled(self.st, id) { return 12 + pin }
        let n = signal::of_thread(self.st, id).unwrap_or(0);
        let word = signal::shown_k(signal::dot_name(signal::name(n), t.turn, t.pending), t.turn, t.pending);
        // a waiting approval (a permission or an approval ask: Side.want's word) above a question
        let rank = match word { "blocked" => if want(self.st, id, "blocked") == "approval" { 8 } else { 7 }, "failed" => 6, "finished" => 5, "stopped" => 4, "active" | "waiting" => 2, _ => 0 };
        rank * 2 + pin
    }
    /// The Active view: every thread on a live shelf of any project, what needs the person first, newest first within each;
    /// then the threads settled within QUIET_DAYS, newest settled first (faded, for bringing back). `keep(title, project)` is the search.
    /// Rows are the roots of the thread trees, as in the project list; each names its project.
    pub fn active(&self, keep: &dyn Fn(&str, &str) -> bool) -> (Vec<Value>, Vec<Value>) {
        let (l, f) = self.active_keyed(keep); (l.into_iter().map(|x| x.1).collect(), f.into_iter().map(|x| x.1).collect())
    }
    /// `active` with each row's sort key, so the rows of several machines go in one order (`ActiveKey`, smaller first).
    pub fn active_keyed(&self, keep: &dyn Fn(&str, &str) -> bool) -> (Vec<(ActiveKey, Value)>, Vec<(ActiveKey, Value)>) {
        let (st, o) = (self.st, self.o);
        let mut live: Vec<(u64, u64, &str, &str)> = vec![]; let mut faded: Vec<(u64, &str, &str)> = vec![];
        for p in &self.projects {
            let ptitle = st.projects[p.id].title.as_str();
            for id in p.sh.pinned.iter().chain(p.sh.active.iter()) { let t = &st.threads[*id]; if keep(&t.title, ptitle) { live.push((self.urgency(id, t), t.activity, id, p.id)); } }
            for id in &p.sh.settled { let t = &st.threads[*id]; if t.settled_at.saturating_add(QUIET_DAYS) > o.now && keep(&t.title, ptitle) { faded.push((t.settled_at, id, p.id)); } }
        }
        live.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(b.2)));
        faded.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        let row = |id: &str, pid: &str, shelf: u8| {
            let t = &st.threads[id]; let kids = self.kids_by.get(id).map_or(0, |k| k.len());
            let r = Row { id, t, depth: 0, expanded: false, children: kids };
            let mut j = thread_json(st, o, &r, shelf, 0);
            j["project"] = json!(st.projects[pid].title); j["projectId"] = json!(q(o, pid)); j["faded"] = json!(shelf == 1);
            j
        };
        use std::cmp::Reverse;
        (live.iter().map(|(u, a, id, pid)| ((Reverse(*u), Reverse(*a)), row(id, pid, 0))).collect(), faded.iter().map(|(at, id, pid)| ((Reverse(0), Reverse(*at)), row(id, pid, 1))).collect())
    }
}

/// What a drag needs (`Ui.reorder`, `Ui.reorder_project`): for a thread, the shelf it stands on (`pinned` or `active`) and that shelf's threads in order;
/// for a project, "" and every project of the sidebar in order. None for a thread on no reorderable shelf.
pub fn order_of(st: &State, now: u64, kind: &str, id: &str) -> Option<(String, Vec<String>)> {
    if kind == "project" {
        let open: HashSet<String> = HashSet::new();
        let o = Opts { hub: "", now, selected: "", open: &open, older_open: true, query: "" };
        let p = plan(st, &o);
        return Some((String::new(), p.ids().into_iter().map(String::from).collect()));
    }
    let t = st.threads.get(id)?;
    let kids = kids_hidden(st);
    let sh = tree_shelves(st, &shelves_of(st, &t.project, now, &kids));
    for (name, list) in [("pinned", &sh.pinned), ("active", &sh.active)] {
        if list.iter().any(|x| *x == id) { return Some((name.to_string(), list.iter().map(|s| s.to_string()).collect())) }
    }
    None
}

/// The projects as the sidebar groups them: live, then quiet, then (when its shelf is open) the older ones.
/// The full projection remains the parity oracle for the bounded API.
pub fn projects(st: &State, o: &Opts) -> Vec<Value> {
    let plan=plan(st,o);
    plan.order.iter().map(|(i,quiet)| { let p=&plan.projects[*i]; project_json(st,o,p.id,&p.sh,&plan.kids_by,*quiet) }).collect()
}

// ---- one project across machines ----------------------------------------------------------------------------------------
/// Where a thread's row stands among the rows of another machine on the same shelf, higher first: `threads` pinned then newest
/// (rank), `settled` by settle time, `snoozed` soonest to wake, `archived` newest.
pub fn row_key(st: &State, kind: &str, id: &str) -> i128 {
    let Some(t) = st.threads.get(id) else { return 0 };
    match kind {
        "threads" => (i128::from(t.pinned) << 64) + i128::from(rank(t)),
        "settled" => i128::from(t.settled_at),
        "snoozed" => -i128::from(st.snooze_until.get(id).copied().unwrap_or(0)),
        _ => i128::from(rank(t)),
    }
}
/// An Active row's place: what needs the person most, then the newest (its last move; a settled row's settle time).
pub type ActiveKey = (std::cmp::Reverse<u64>, std::cmp::Reverse<u64>);
/// Several machines' lists as one: each list keeps its own order, and at each step the head with the smallest key goes first (the
/// first list's on a tie). So projects and Active rows of every machine stand by recency together, and a manual order stays.
pub fn merge_ordered<T, K: Ord>(lists: Vec<Vec<T>>, key: &dyn Fn(&T) -> K) -> Vec<T> {
    let mut qs: Vec<std::collections::VecDeque<T>> = lists.into_iter().map(Into::into).collect();
    let mut out = vec![];
    loop {
        let mut best: Option<usize> = None;
        for (i, q) in qs.iter().enumerate() { if let Some(h) = q.front() { if best.map_or(true, |b| key(h) < key(qs[b].front().unwrap())) { best = Some(i) } } }
        match best { Some(i) => out.push(qs[i].pop_front().unwrap()), None => return out }
    }
}
/// Every thread row of another machine's project carries that machine's marker (`crate::mirror::mark_of`) and name; this machine's rows carry none.
pub fn label_rows(project: &mut Value, mark: &Value) {
    prof!("present.sidebar.rows");
    if mark.is_null() { return }
    for k in ["threads", "snoozed", "settled", "archived"] { if let Some(a) = project[k].as_array_mut() { for r in a { r["machine"] = mark["name"].clone(); r["mark"] = mark.clone(); } } }
}
/// What a project of this machine that is also on linked machines (one repository, `crate::mirror::unify`) says after its name, from
/// those machines' markers: "also on desktop", "also on desktop, framework". Empty for none.
pub fn also_label(marks: &[Value]) -> String {
    let names: Vec<&str> = marks.iter().filter_map(|m| m["short"].as_str().filter(|s| !s.is_empty())).collect();
    if names.is_empty() { String::new() } else { format!("also on {}", names.join(", ")) }
}
/// Two machines' rows of one shelf as one list: each machine's own order is kept (manual keys too) and a thread tree moves as one
/// block (its root and the rows under it); at each step the block whose root `key` is higher goes first, `a`'s on a tie.
pub fn merge_rows(a: Vec<Value>, b: Vec<Value>, key: &dyn Fn(&str) -> i128) -> Vec<Value> {
    fn blocks(v: Vec<Value>) -> std::collections::VecDeque<Vec<Value>> {
        let mut out: std::collections::VecDeque<Vec<Value>> = Default::default();
        for r in v { if r["depth"].as_u64().unwrap_or(0) == 0 || out.is_empty() { out.push_back(vec![r]) } else { out.back_mut().unwrap().push(r) } }
        out
    }
    let (mut x, mut y) = (blocks(a), blocks(b)); let mut out = vec![];
    let k = |bl: &Vec<Value>| key(bl[0]["id"].as_str().unwrap_or(""));
    loop {
        let take_b = match (x.front(), y.front()) { (None, None) => break, (Some(_), None) => false, (None, Some(_)) => true, (Some(p), Some(q)) => k(q) > k(p) };
        out.extend(if take_b { y.pop_front() } else { x.pop_front() }.unwrap());
    }
    out
}
/// A linked machine's project (`far`, its rows labelled) shown in this hub's project of the same repository: its rows merged into each
/// shelf (`key(kind, row id)`), its counts added. This hub's pagers stay (the linked rows are their own first page).
pub fn join_project(local: &mut Value, mut far: Value, key: &dyn Fn(&str, &str) -> i128) {
    for (kind, page) in [("threads", "threadsPage"), ("snoozed", "snoozedPage"), ("settled", "settledPage"), ("archived", "archivedPage")] {
        let a = match local[kind].take() { Value::Array(v) => v, _ => vec![] };
        let b = match far[kind].take() { Value::Array(v) => v, _ => vec![] };
        local[kind] = Value::Array(merge_rows(a, b, &|id| key(kind, id)));
        if local[page].is_null() && !far[page].is_null() { local[page] = far[page].take(); }
    }
    for n in ["settledCount", "archivedCount"] { local[n] = json!(local[n].as_u64().unwrap_or(0) + far[n].as_u64().unwrap_or(0)); }
    local["shelf"] = json!(format!("Settled {}", local["settledCount"].as_u64().unwrap_or(0)));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fold(lines: &[&str]) -> State { let mut s = State::new(); for l in lines { s.apply_line(l); } s }
    const PC: &str = r#"{"$":"ProjectCreated","id":"p1","title":"proj","root":"/r","at":10}"#;
    fn tc(id: &str, at: u64) -> String { format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":{at}}}"#) }
    #[test] fn live_swarms_are_one_row_each_and_a_guard_pause_needs_the_person() {
        let room = |id: &str, state: &str, reason: &str| format!(r#"{{"$":"RoomSet","id":"{id}","name":"S {id}","members":"thread:a\nthread:b","kind":"swarm","project":"p1","state":"{state}","reason":"{reason}","at":20}}"#);
        let turn_a = r#"{"$":"TurnChanged","thread":"a","state":"running","at":15}"#;
        let s = fold(&[PC, &tc("a", 11), &tc("b", 12), turn_a, &room("r1", "", ""), &room("r2", "paused", "circular"), &room("r3", "paused", "person"), &room("r4", "done", "")]);
        let rows = live_swarms(&s); let w: Vec<(&str, &str)> = rows.iter().map(|r| (r.id.as_str(), r.word)).collect();
        assert_eq!(w.len(), 3, "a swarm that is over is no row: {w:?}");
        assert!(w.contains(&("r1", "running")) && w.contains(&("r2", "needs")) && w.contains(&("r3", "idle")), "{w:?}");
        assert_eq!(rows[0].nav, format!("@room:{}", rows[0].id));
        assert!(s.swarm_of.contains_key("a") && s.swarm_of.contains_key("b"), "the members are marked: no rows of their own");
        // active with 0 working and no monitoring work is idle; monitoring keeps it running; settled marks settled=true and word=idle
        let s_idle = fold(&[PC, &tc("a", 11), &tc("b", 12), &room("r1", "", "")]);
        assert_eq!(live_swarms(&s_idle)[0].word, "idle", "0 working active swarm is idle");
        let s_mon = fold(&[PC, &tc("a", 11), &tc("b", 12), r#"{"$":"SettingSet","key":"bg.a","value":"b1\twatching\t\t\tshell","at":15}"#, &room("r1", "", "")]);
        assert_eq!(live_swarms(&s_mon)[0].word, "running", "monitoring member keeps swarm running");
        let s_set = fold(&[PC, &tc("a", 11), &tc("b", 12), &room("r2", "paused", "circular"), r#"{"$":"SettingSet","key":"sidebar.swarm.settled.r2","value":"20","at":25}"#]);
        let row = &live_swarms(&s_set)[0];
        assert!(row.settled && row.word == "idle" && row.need.is_none());
    }
    fn opts<'a>(open: &'a HashSet<String>, now: u64) -> Opts<'a> { Opts { hub: "h", now, selected: "", open, older_open: false, query: "" } }

    // one pass over the threads lists every project's conversations as asking each project in turn does: same shelves, same order, hidden children left out
    #[test] fn the_one_pass_listing_gives_each_project_the_shelves_asked_one_by_one() {
        let pc = |p: &str| format!(r#"{{"$":"ProjectCreated","id":"{p}","title":"{p}","root":"/r/{p}","at":10}}"#);
        let th = |id: &str, p: &str, at: u64| tc(id, at).replace(r#""project":"p1""#, &format!(r#""project":"{p}""#));
        let mut lines: Vec<String> = vec![pc("p1"), pc("p2"), pc("p3")];
        for i in 0..60u64 { lines.push(th(&format!("t{i:02}"), ["p1", "p2", "p2"][i as usize % 3], 100 + (i * 7) % 13)); }
        for i in (0..60u64).step_by(5) { lines.push(format!(r#"{{"$":"ThreadPinned","id":"t{i:02}","pinned":true,"at":200}}"#)); }
        for i in (1..60u64).step_by(4) { lines.push(format!(r#"{{"$":"ThreadSettled","id":"t{i:02}","manual":true,"at":{}}}"#, 300 + i)); }
        // a delegated child of a person's thread is hidden from the lists
        lines.push(r#"{"$":"SettingSet","key":"thread.parent.t07","value":"t04","at":20}"#.into());
        lines.push(r#"{"$":"TaskDelegated","task":"k","parent":"t04","child":"t07","at":13}"#.into());
        let s = fold(&lines.iter().map(String::as_str).collect::<Vec<_>>());
        let kids = kids_hidden(&s); let listed = listed_by_project(&s, &kids);
        assert!(kids.contains("t07") && !listed.values().flatten().any(|(i, _)| *i == "t07"));
        assert_eq!(listed.values().map(Vec::len).sum::<usize>(), s.threads.keys().filter(|i| !kids.contains(i.as_str()) && !s.run_hidden(i)).count());
        for p in ["p1", "p2", "p3"] {
            let (a, b) = (shelves_of(&s, p, 1000, &kids), shelves_from(&s, listed.get(p).map_or(&[], Vec::as_slice), 1000));
            assert_eq!((&a.pinned, &a.active, &a.settled, &a.hidden, &a.snoozed), (&b.pinned, &b.active, &b.settled, &b.hidden, &b.snoozed), "project {p}");
        }
        let p2 = shelves_from(&s, &listed["p2"], 1000);
        assert!(!p2.pinned.is_empty() && !p2.active.is_empty() && !p2.settled.is_empty(), "the fixture fills three shelves: {} {} {}", p2.pinned.len(), p2.active.len(), p2.settled.len());
        assert!(listed.get("p3").is_none(), "a project with no conversation has no list");
    }

    // Side.want: a red row says what it wants; the rest say nothing
    #[test] fn a_red_row_says_what_it_wants() {
        let turn = |th: &str, state: &str| format!(r#"{{"$":"TurnChanged","thread":"{th}","state":"{state}","at":20}}"#);
        let ask = |id: &str, th: &str, kind: &str| format!(r#"{{"$":"AskOpened","id":"{id}","thread":"{th}","kind":"{kind}","tool":"Bash","detail":"x","options":"","at":21}}"#);
        let s = fold(&[PC, &tc("t1", 11), &tc("t2", 12), &tc("t3", 13), &tc("t4", 14), &turn("t1", "failed"), &ask("a1", "t2", "approval"), &ask("a2", "t3", "question"), &turn("t4", "running")]);
        let ix = signal::index(&s); let w = |id: &str| want(&s, id, signal::display_name(&s, ix[id], id));
        assert_eq!([w("t1"), w("t2"), w("t3"), w("t4")], ["failed", "approval", "question", ""]);
        assert_eq!(want(&s, "t1", "finished"), "", "only a red row wants something");
    }
    // law kids_bot_child_shown: a bot's delegated child is never hidden under the bot
    #[test] fn kids_bot_child_shown() {
        let d = r#"{"$":"TaskDelegated","task":"k1","parent":"t1","child":"t2","depth":1,"provider":"claude","model":"","at":12}"#;
        let set = r#"{"$":"SettingSet","key":"thread.parent.t2","value":"t1","at":13}"#;
        let s = fold(&[PC, &tc("t1", 11), &tc("t2", 12), set, d]); assert!(kids_hidden(&s).contains("t2"), "a person's thread hides its delegated child under it");
        let s = fold(&[r#"{"$":"BotSet","id":"b1","name":"Bub","thread":"t1","look":0,"persona":"","at":9}"#, PC, &tc("t1", 11), &tc("t2", 12), set, d]); assert!(!kids_hidden(&s).contains("t2"), "a bot's child is shown");
    }
    #[test] fn two_machines_rows_merge_by_shelf_order_keeping_each_ones_order_and_trees() {
        let r = |id: &str, d: u64| json!({"id": id, "depth": d});
        let keys: HashMap<&str, i128> = [("a1", 9), ("a2", 3), ("b1", 5), ("b2", 1), ("a0", 2)].into_iter().collect();
        let key = |id: &str| keys.get(id).copied().unwrap_or(0);
        let out = merge_rows(vec![r("a1", 0), r("a1k", 1), r("a0", 0), r("a2", 0)], vec![r("b1", 0), r("b1k", 1), r("b2", 0)], &key);
        let ids: Vec<&str> = out.iter().map(|v| v["id"].as_str().unwrap()).collect();
        // a0 stands before a2 here (a manual key), so it stays before it; b1's child moves with b1
        assert_eq!(ids, ["a1", "a1k", "b1", "b1k", "a0", "a2", "b2"]);
        let mut local = json!({"threads": [r("a1", 0)], "settled": [], "snoozed": [], "archived": [], "settledCount": 2, "archivedCount": 0, "threadsPage": null, "settledPage": null, "snoozedPage": null, "archivedPage": null, "shelf": "Settled 2"});
        let mut far = json!({"threads": [r("b1", 0)], "settled": [r("b2", 0)], "snoozed": [], "archived": [], "settledCount": 3, "archivedCount": 1, "threadsPage": {"total": 1}, "settledPage": null, "snoozedPage": null, "archivedPage": null});
        label_rows(&mut far, &json!({"name":"framework","short":"framework","away":false,"label":"on framework","runs":"runs on framework"})); label_rows(&mut local, &Value::Null);
        assert_eq!(also_label(&[json!({"name":"desktop.tail.ts.net","short":"desktop"}), json!({"name":"framework-1","short":"framework-1","away":true})]), "also on desktop, framework-1");
        assert_eq!(also_label(&[]), "", "a project only here says nothing");
        join_project(&mut local, far, &|_, id| key(id));
        assert_eq!(local["threads"].as_array().unwrap().iter().map(|v| (v["id"].as_str().unwrap(), v["mark"]["short"].as_str())).collect::<Vec<_>>(), [("a1", None), ("b1", Some("framework"))], "this machine's rows look as before");
        assert_eq!((local["settledCount"].as_u64(), local["archivedCount"].as_u64(), local["shelf"].as_str()), (Some(5), Some(1), Some("Settled 5")));
        assert_eq!(local["settled"][0]["machine"], "framework"); assert_eq!(local["threadsPage"]["total"], 1);
    }
    #[test] fn pins_list_in_the_order_they_were_pinned_and_a_dragged_one_keeps_its_place() {
        let mut l = vec![r#"{"$":"ProjectCreated","id":"p","title":"P","root":"/p","at":1}"#.to_string()];
        for (i, t) in ["a", "b", "c", "d"].iter().enumerate() { l.push(format!(r#"{{"$":"ThreadCreated","id":"{t}","project":"p","title":"{t}","at":{}}}"#, 10 + i)); }
        // pinned c, a, b (b the newest activity): listed c, a, b, as pinned
        for (t, at) in [("c", 20), ("a", 21), ("b", 22)] { l.push(format!(r#"{{"$":"ThreadPinned","id":"{t}","pinned":true,"at":{at}}}"#)); }
        let st = fold(&l.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(["a", "b", "c", "d"].map(|t| pin_place(&st, t)), [1, 2, 0, 0], "d is not pinned");
        // b dragged to the top: a keyed pin goes first, the others keep the order they were pinned in
        l.push(r#"{"$":"ThreadOrdered","id":"b","section":"pinned","key":"4","at":30}"#.into());
        let st = fold(&l.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(["a", "b", "c"].map(|t| pin_place(&st, t)), [2, 0, 1]);
    }
    #[test] fn ago_words() { assert_eq!(ago(100, 100), "now"); assert_eq!(ago(100, 40), "1m"); assert_eq!(ago(10000, 0), "2h"); assert_eq!(ago(200000, 0), "2d"); assert_eq!(ago(5, 9), "now"); }
    #[test] fn several_machines_lists_merge_by_key_keeping_each_ones_order() {
        // (a manual order on one machine stays: its 9 before its 1)
        let m = merge_ordered(vec![vec![(1, "a9"), (1, "a1"), (3, "a3")], vec![(0, "b0"), (2, "b2"), (3, "b3")], vec![]], &|x: &(u8, &str)| x.0);
        assert_eq!(m.iter().map(|x| x.1).collect::<Vec<_>>(), ["b0", "a9", "a1", "b2", "a3", "b3"]);
        assert!(merge_ordered::<u8, u8>(vec![vec![], vec![]], &|x| *x).is_empty());
    }
    #[test] fn new_threads_sort_newest_first_and_a_quiet_project_is_marked() {
        let s = fold(&[PC, &tc("a", 11), &tc("b", 12)]); let open = HashSet::new();
        let v = projects(&s, &opts(&open, 100));
        let ids: Vec<&str> = v[0]["threads"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["h|b", "h|a"]); assert_eq!(v[0]["quiet"], false); assert_eq!(v[0]["shelf"], "Settled 0");
        // a project with threads on live shelves stays live however old; settle both by hand and it is Older once Quiet.days have passed
        let s = fold(&[PC, &tc("a", 11), r#"{"$":"ThreadSettled","id":"a","manual":true,"at":20}"#]);
        let v = projects(&s, &opts(&open, 100)); assert_eq!(v[0]["quiet"], true, "nothing on a live shelf: quiet, shown faded");
        let v = projects(&s, &opts(&open, 10_000_000)); assert!(v.is_empty(), "past Quiet.days it is Older, and the folded shelf hides it");
    }
    #[test] fn manual_keys_put_keyed_threads_first_and_a_key_ignores_trailing_zeros() {
        assert_eq!(key_cmp_hex("1", "10"), std::cmp::Ordering::Equal); assert_eq!(key_cmp_hex("1", "2"), std::cmp::Ordering::Less);
        let s = fold(&[PC, &tc("a", 11), &tc("b", 12), &tc("c", 13), r#"{"$":"ThreadOrdered","id":"a","section":"active","key":"8","at":14}"#, r#"{"$":"ThreadOrdered","id":"b","section":"active","key":"4","at":15}"#]);
        let open = HashSet::new(); let v = projects(&s, &opts(&open, 100));
        let ids: Vec<&str> = v[0]["threads"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect(); assert_eq!(ids, ["h|b", "h|a", "h|c"]);
    }
    #[test] fn a_search_counts_only_what_it_found_on_the_folded_shelves() {
        let mut s = fold(&[PC, &tc("a", 11), &tc("b", 12), &tc("c", 13), r#"{"$":"ThreadSettled","id":"b","manual":true,"at":14}"#, r#"{"$":"ThreadArchived","id":"c","archived":true,"at":15}"#]);
        s.threads.get_mut("a").unwrap().title = "Footprint review".into();
        let open = HashSet::new(); let o = Opts { hub: "h", now: 100, selected: "", open: &open, older_open: false, query: "footprint" };
        let plan = plan(&s, &o); let p = plan.project("p1", &mut |_, ids| ((0..ids.len()).collect(), Value::Null)).unwrap();
        assert_eq!((p["threads"].as_array().unwrap().len(), p["settledCount"].as_u64(), p["archivedCount"].as_u64()), (1, Some(0), Some(0)));
        let o2 = Opts { query: "", ..o }; let plan = super::plan(&s, &o2); let p = plan.project("p1", &mut |_, ids| ((0..ids.len()).collect(), Value::Null)).unwrap();
        assert_eq!((p["settledCount"].as_u64(), p["archivedCount"].as_u64()), (Some(2), Some(0)), "no search: the whole shelves (an archive is a settle now)");
    }
    #[test] fn the_active_view_puts_an_approval_ask_above_a_newer_question() {
        let ask = |id: &str, th: &str, kind: &str, at: u64| format!(r#"{{"$":"AskOpened","id":"{id}","thread":"{th}","kind":"{kind}","tool":"Bash","detail":"x","options":"","at":{at}}}"#);
        let turn = |th: &str, state: &str| format!(r#"{{"$":"TurnChanged","thread":"{th}","state":"{state}","at":20}}"#);
        let s = fold(&[PC, &tc("ap", 11), &tc("qu", 12), &tc("fa", 13), &turn("ap", "running"), &turn("qu", "running"), &turn("fa", "failed"), &ask("a1", "ap", "approval", 21), &ask("a2", "qu", "input", 22)]);
        let open = HashSet::new(); let o = opts(&open, 100); let p = plan(&s, &o);
        let (live, _) = p.active(&|_, _| true);
        assert_eq!(live.iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), ["h|ap", "h|qu", "h|fa"]);
    }
    #[test] fn an_archived_thread_is_a_settled_one() {
        let s = fold(&[PC, &tc("a", 11), &tc("b", 12), r#"{"$":"ThreadArchived","id":"a","archived":true,"at":13}"#]);
        let mut open = HashSet::new(); open.insert("arch:p1".to_string()); open.insert("p1".to_string()); let v = projects(&s, &opts(&open, 100));
        assert!(v[0]["archived"].as_array().unwrap().is_empty());
        assert_eq!(v[0]["settled"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), ["h|a"]);
        let live = &v[0]["threads"][0]; assert_eq!((live["id"].as_str(), live["lead"][0]["action"].as_str()), (Some("h|b"), Some("row-settle")));
    }
    #[test] fn a_child_thread_hangs_under_its_parent_when_the_parent_is_open() {
        let s = fold(&[PC, &tc("a", 11), &tc("b", 12), r#"{"$":"SettingSet","key":"thread.parent.b","value":"a","at":13}"#, r#"{"$":"SettingSet","key":"thread.tree.a","value":"1","at":14}"#]);
        let open = HashSet::new(); let v = projects(&s, &opts(&open, 100));
        let rows = v[0]["threads"].as_array().unwrap(); assert_eq!(rows.len(), 2); assert_eq!((rows[0]["id"].as_str().unwrap(), rows[0]["children"].as_u64().unwrap()), ("h|a", 1)); assert_eq!((rows[1]["id"].as_str().unwrap(), rows[1]["depth"].as_u64().unwrap()), ("h|b", 1));
    }
}

#[cfg(test)]
mod bounded_tests {
    use super::*;
    #[test] fn bounded_sidebar_equals_full_slices_at_12k_thread_boundaries() {
        let mut st=State::new(); st.lean=true;
        let now=1_000_000;
        for i in 0..30 {
            let pid=format!("p{i:02}"); st.apply(&json!({"$":"ProjectCreated","id":pid,"title":pid,"root":"/synthetic","at":100+i}));
            if i%4==0 { st.apply(&json!({"$":"ProjectOrdered","id":pid,"key":if i%8==0{"4"}else{"8"},"at":600})); }
            for j in 0..400 {
                let id=format!("t{i:02}-{j:03}"); st.apply(&json!({"$":"ThreadCreated","id":id,"project":pid,"title":id,"at":200+j}));
                if i%3!=0 || j%7==0 { st.apply(&json!({"$":"ThreadSettled","id":id,"manual":true,"at":if i%3==1{now-100-j}else{1000+j}})); }
                if j%11==0 { st.apply(&json!({"$":"ThreadArchived","id":id,"archived":true,"at":600})); }
                if i%3==0 && j%9==0 { st.apply(&json!({"$":"ThreadPinned","id":id,"pinned":true,"at":600})); }
                if i%3==0 && j%13==0 { st.apply(&json!({"$":"ThreadSnoozed","id":id,"until":now+500-j,"at":600})); }
                if j%17==0 { st.apply(&json!({"$":"ThreadOrdered","id":id,"section":"active","key":"4","at":600})); }
                if j==2 { st.apply(&json!({"$":"SettingSet","key":format!("thread.parent.{id}"),"value":format!("t{i:02}-001"),"at":601})); }
                if j==1 { st.apply(&json!({"$":"SettingSet","key":format!("thread.tree.{id}"),"value":"1","at":601})); }
            }
        }
        assert_eq!(st.threads.len(),12_000);
        for older_open in [false,true] {
            let mut open=HashSet::new(); for i in 0..30 { open.insert(format!("p{i:02}")); open.insert(format!("arch:p{i:02}")); }
            let opts=Opts{hub:"h",now,selected:"",open:&open,older_open,query:""};
            let full=projects(&st,&opts); let plan=plan(&st,&opts); let ids=plan.ids();
            assert_eq!(ids.len(),if older_open{30}else{20});
            assert_eq!(ids,full.iter().map(|p|p["id"].as_str().unwrap().strip_prefix("h|").unwrap()).collect::<Vec<_>>());
            // Project offsets cross manual-sort and live/quiet/older boundaries; row offsets cross each shelf's ends.
            for start in [0,7,8,9,16,19,20,24,29] {
                for row_offset in [0,1,5,47,48,399,400] {
                    for id in ids.iter().skip(start).take(8) {
                        let actual=plan.project(id,&mut |_,rows|((row_offset..(row_offset+6).min(rows.len())).collect(),Value::Null)).unwrap();
                        let mut expected=full.iter().find(|p|p["id"]==format!("h|{id}")).unwrap().clone();
                        expected["settledCount"]=json!(expected["settled"].as_array().unwrap().iter().filter(|r|r["depth"]==0).count());
                        expected["archivedCount"]=json!(expected["archived"].as_array().unwrap().iter().filter(|r|r["depth"]==0).count());
                        for (field,page) in [("threads","threadsPage"),("snoozed","snoozedPage"),("settled","settledPage"),("archived","archivedPage")] {
                            expected[field]=json!(expected[field].as_array().unwrap().iter().skip(row_offset).take(6).cloned().collect::<Vec<_>>()); expected[page]=Value::Null;
                        }
                        assert_eq!(actual,expected,"older={older_open} project={id} project_offset={start} row_offset={row_offset}");
                    }
                }
            }
        }
    }

    #[test] fn sidebar_hardening_hex_key_parity_overflow_safe_and_plan_bench() {
        // 1. key_cmp_hex matches bitwise binary fraction semantics on all edge cases
        let cases = ["", "0", "00", "1", "10", "100", "0f", "1a", "8", "80", "a", "f", "ff", "4", "40", "41", "z"];
        let bits = |hex: &str| -> Vec<bool> {
            hex.bytes().flat_map(|c| {
                let v = match c { b'0'..=b'9' => c - b'0', b'a'..=b'f' => c - b'a' + 10, _ => 0 };
                [v & 8 != 0, v & 4 != 0, v & 2 != 0, v & 1 != 0]
            }).collect()
        };
        let cmp_bits = |a: &[bool], b: &[bool]| -> std::cmp::Ordering {
            let n = a.len().max(b.len());
            for i in 0..n {
                let (x, y) = (a.get(i).copied().unwrap_or(false), b.get(i).copied().unwrap_or(false));
                if x != y { return if x { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Less }; }
            }
            std::cmp::Ordering::Equal
        };
        for a in cases {
            for b in cases {
                assert_eq!(key_cmp_hex(a, b), cmp_bits(&bits(a), &bits(b)), "mismatch for {a:?} vs {b:?}");
            }
        }
        assert!(word_hit("Any Title", ""));
        assert!(fuzzy_hit("Any Project", ""));

        // 2. Overflow-safe QUIET_DAYS arithmetic with near-u64::MAX timestamps
        let mut st = State::new();
        st.lean = true;
        let big = u64::MAX - 10;
        st.apply(&json!({"$":"ProjectCreated","id":"pmax","title":"Max","root":"/max","at":big}));
        st.apply(&json!({"$":"ThreadCreated","id":"tmax","project":"pmax","title":"Tmax","at":big}));
        st.apply(&json!({"$":"ThreadSettled","id":"tmax","manual":true,"at":big}));
        let open = HashSet::new();
        let o = Opts { hub: "h", now: 1_000_000, selected: "", open: &open, older_open: true, query: "" };
        let p = plan(&st, &o);
        assert_eq!(p.place("pmax").map(|(g, _)| g), Some(1), "quiet project with near-MAX latest must not overflow");
        let (_, faded) = p.active(&|_, _| true);
        assert_eq!(faded.len(), 1, "settled thread with near-MAX settled_at must not overflow");

        // 3. Synthetic 50-project x 100-thread (5,000 threads) plan_for_mode bench with manual order keys
        let mut st2 = State::new();
        st2.lean = true;
        let now = 2_000_000u64;
        for i in 0..50u64 {
            let pid = format!("p{i:02}");
            st2.apply(&json!({"$":"ProjectCreated","id":pid,"title":pid,"root":"/p","at":100 + i}));
            if i % 2 == 0 {
                st2.apply(&json!({"$":"ProjectOrdered","id":pid,"key":format!("{:02x}", i + 1),"at":200}));
            }
            for j in 0..100u64 {
                let tid = format!("t{i:02}-{j:03}");
                st2.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":tid,"at":300 + j}));
                if j % 5 == 0 {
                    st2.apply(&json!({"$":"ThreadOrdered","id":tid,"section":"active","key":format!("{:02x}", j + 1),"at":400}));
                } else {
                    st2.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":now - 500 - j}));
                }
            }
        }
        let o2 = Opts { hub: "h", now, selected: "", open: &open, older_open: false, query: "" };
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            let pl = plan_for_mode(&st2, &o2, false);
            assert_eq!(pl.ids().len(), 50);
        }
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / 20.0;
        eprintln!("SIDEBAR_PLAN_BENCH: 5k_threads_50_projs_ordered avg={avg_ms:.2}ms");
    }

    #[test]
    fn tree_rows_fast_parity_and_bench() {
        let mut st = State::new();
        st.lean = true;
        let now = 2_000_000u64;
        st.apply(&json!({"$":"ProjectCreated","id":"p0","title":"Main","root":"/p0","at":100}));
        // Seed 150,000 realistic settings (matching live hub scale) + sparse thread.tree.* overrides
        for i in 0..150_000u32 {
            st.settings.insert(format!("tok.t.t{i:06}"), "1/100/0/0/100/0/100/1/1".into());
        }
        let mut roots_vec: Vec<String> = Vec::with_capacity(4000);
        let mut kids_owned: HashMap<String, Vec<String>> = HashMap::new();
        for i in 0..4000u32 {
            let tid = format!("tr-{i:04}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p0","title":format!("Thread {i}"),"at":now - 1000 + i as u64}));
            roots_vec.push(tid.clone());
            if i < 20 {
                let kid = format!("tk-{i:04}");
                st.apply(&json!({"$":"ThreadCreated","id":kid,"project":"p0","title":format!("Kid {i}"),"at":now - 500 + i as u64}));
                st.apply(&json!({"$":"ThreadParentSet","id":kid,"parent":tid,"at":now - 500 + i as u64}));
                kids_owned.entry(tid).or_default().push(kid);
            }
        }
        st.settings.insert("thread.tree.tr-0001".into(), "1".into());
        st.settings.insert("thread.tree.tr-0002".into(), "0".into());
        st.settings.insert("thread.tree.tr-0003".into(), "".into());
        let selected = "tk-0003"; // child of tr-0003 -> tr-0003 must auto-open via ancestor

        let roots: Vec<&str> = roots_vec.iter().map(String::as_str).collect();
        let kids_by: HashMap<&str, Vec<&str>> = kids_owned.iter()
            .map(|(k, v)| (k.as_str(), v.iter().map(String::as_str).collect()))
            .collect();

        // Legacy reference implementation (per-row tree_open with format! + BTreeMap lookup + ancestor walk)
        fn tree_rows_legacy<'a>(st: &'a State, roots: &[&'a str], selected: &str, kids_by: &HashMap<&'a str, Vec<&'a str>>) -> Vec<Row<'a>> {
            let mut out = vec![];
            let mut stack: Vec<(&str, usize)> = roots.iter().rev().map(|r| (*r, 0)).collect();
            let mut fuel = 1 + st.threads.len();
            while let Some((id, depth)) = stack.pop() {
                if fuel == 0 { break } fuel -= 1;
                let kids: &[&str] = kids_by.get(id).map(|v| v.as_slice()).unwrap_or(&[]);
                let open = tree_open(st, id, selected);
                out.push(Row { id, t: &st.threads[id], depth, expanded: open, children: kids.len() });
                if open { for k in kids.iter().rev() { stack.push((k, depth + 1)); } }
            }
            out
        }

        let legacy = tree_rows_legacy(&st, &roots, selected, &kids_by);
        let fast = tree_rows(&st, &roots, selected, &kids_by);
        fn sig<'a>(rows: &[Row<'a>]) -> Vec<(&'a str, usize, bool, usize)> {
            rows.iter().map(|r| (r.id, r.depth, r.expanded, r.children)).collect()
        }
        assert_eq!(sig(&fast), sig(&legacy), "optimized tree_rows must match legacy byte-for-byte");
        assert!(fast.iter().any(|r| r.id == "tk-0001" && r.depth == 1), "explicit thread.tree=1 must expand");
        assert!(!fast.iter().any(|r| r.id == "tk-0002"), "explicit thread.tree=0 must stay collapsed");
        assert!(fast.iter().any(|r| r.id == "tk-0003" && r.depth == 1), "selected child's ancestor must auto-expand");

        let iters = 50u32;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(tree_rows_legacy(&st, &roots, selected, &kids_by));
        }
        let legacy_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(tree_rows(&st, &roots, selected, &kids_by));
        }
        let fast_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "TREE_ROWS_BENCH (4k roots, 150k settings): legacy={legacy_ms:.3}ms/op -> fast={fast_ms:.3}ms/op ({:.1}x)",
            legacy_ms / fast_ms.max(0.0001)
        );
    }

    #[test]
    fn perf_11700_sidebar_plan_live_swarms_sections_parity_and_bench() {
        // Realistic live hub scale: 11,700 threads, 100 projects, 157,000 settings, 241 rooms (incl. 128-peer active swarm).
        let mut st = State::new();
        st.lean = true;
        let now = 2_000_000u64;
        for i in 0..100u64 {
            let pid = format!("p{i:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {i:03}"),"root":format!("/work/p{i:03}"),"at":100 + i}));
        }
        // 157,000 settings (tok.*, turn.*, etc.)
        for i in 0..157_000u32 {
            st.settings.insert(format!("tok.t.t{i:06}"), "1/100/0/0/100/0/100/1/1".into());
        }
        // 11,000 project threads (with subthreads on first 15 projects so proj_has_kid == true) + 500 mailroom runs
        for i in 0..11_000u64 {
            let pid = format!("p{:03}", i % 100);
            let tid = format!("t{i:05}");
            let at = now - 30_000 + (i % 25_000);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Task {i}"),"at":at}));
            if i % 10 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at + 5}));
            } else {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 5}));
            }
            if i < 15 {
                let kid = format!("tk{i:05}");
                st.apply(&json!({"$":"ThreadCreated","id":kid,"project":pid,"title":format!("Sub {i}"),"at":at + 10}));
                st.apply(&json!({"$":"ThreadParentSet","id":kid,"parent":tid,"at":at + 10}));
            }
        }
        for i in 0..500u64 {
            let rid = format!("mailcoord-b1-{i:04}");
            st.apply(&json!({"$":"ThreadCreated","id":rid,"project":"","title":"mail","at":now - 1000}));
            st.apply(&json!({"$":"RunSet","thread":rid,"bot":"b1","conv":"c1","mail":"m1","at":now - 1000}));
        }
        // 241 rooms: 4 live swarms (128-peer healthy running, 16-peer paused, 8-peer failed+asking, 4-peer settled), 20 ended swarms, 217 plain rooms.
        let mut sw1_members = Vec::new();
        for m in 0..128u64 {
            let tid = format!("sw1-m{m:03}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p000","title":format!("peer-{m} · work"),"at":now - 100}));
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now - 50}));
            st.settings.insert(format!("room.member.r-sw-1.thread:{tid}"), format!(r#"{{"name":"peer-{m}"}}"#));
            sw1_members.push(format!("thread:{tid}"));
        }
        st.apply(&json!({"$":"RoomSet","id":"r-sw-1","name":"Big Swarm","members":sw1_members.join("\n"),"kind":"swarm","project":"p000","state":"","at":now - 200}));

        let mut sw2_members = Vec::new();
        for m in 0..16u64 {
            let tid = format!("sw2-m{m:02}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p001","title":format!("w-{m} · work"),"at":now - 300}));
            st.settings.insert(format!("room.member.r-sw-2.thread:{tid}"), format!(r#"{{"name":"w-{m}"}}"#));
            sw2_members.push(format!("thread:{tid}"));
        }
        st.apply(&json!({"$":"RoomSet","id":"r-sw-2","name":"Paused Swarm","members":sw2_members.join("\n"),"kind":"swarm","project":"p001","state":"paused","reason":"idle","at":now - 300}));

        let mut sw3_members = Vec::new();
        for m in 0..8u64 {
            let tid = format!("sw3-m{m:02}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p002","title":format!("f-{m} · work"),"at":now - 400}));
            if m == 2 { st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"failed","at":now - 100})); }
            if m == 5 { st.apply(&json!({"$":"AskOpened","id":"ask-sw3","thread":tid,"kind":"question","tool":"ask","detail":"pick","options":"","at":now - 90})); }
            st.settings.insert(format!("room.member.r-sw-3.thread:{tid}"), format!(r#"{{"name":"f-{m}"}}"#));
            sw3_members.push(format!("thread:{tid}"));
        }
        st.apply(&json!({"$":"RoomSet","id":"r-sw-3","name":"Needs Swarm","members":sw3_members.join("\n"),"kind":"swarm","project":"p002","state":"","at":now - 400}));

        let sw4_tid = "sw4-m00";
        st.apply(&json!({"$":"ThreadCreated","id":sw4_tid,"project":"p003","title":"s-0","at":now - 500}));
        st.apply(&json!({"$":"RoomSet","id":"r-sw-4","name":"Settled Swarm","members":format!("thread:{sw4_tid}"),"kind":"swarm","project":"p003","state":"","at":now - 500}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.swarm.settled.r-sw-4","value":format!("{}", now - 100),"at":now - 100}));

        for e in 0..20u64 {
            let tid = format!("swe-{e:02}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":format!("p{:03}", (e + 4) % 100),"title":"done","at":now - 600}));
            st.apply(&json!({"$":"RoomSet","id":format!("r-swe-{e:02}"),"name":format!("Ended {e}"),"members":format!("thread:{tid}"),"kind":"swarm","project":format!("p{:03}", (e + 4) % 100),"state":"done","at":now - 600}));
        }
        for r in 0..217u64 {
            st.apply(&json!({"$":"RoomSet","id":format!("r-plain-{r:03}"),"name":format!("Room {r}"),"members":"b1","at":now - 700}));
        }

        // 1. Verify sidebar_rev does NOT bump on non-sidebar swarm settings or ended swarm member events.
        let sr0 = st.sidebar_rev;
        for k in ["room.auto.r-sw-1", "room.joined.r-sw-1.thread:sw1-m000", "room.xused.r-sw-1.link1", "room.xlinks.r-sw-1", "room.xout.r-sw-1"] {
            st.apply(&json!({"$":"SettingSet","key":k,"value":"1","at":now}));
            assert_eq!(st.sidebar_rev, sr0, "{k} must not bump sidebar_rev");
        }
        st.apply(&json!({"$":"TurnChanged","thread":"swe-00","state":"completed","at":now}));
        assert_eq!(st.sidebar_rev, sr0, "TurnChanged on ended swarm member must not bump sidebar_rev");
        st.apply(&json!({"$":"MessagePosted","thread":"swe-00","msg":"m-end-1","role":"assistant","text":"done","at":now}));
        assert_eq!(st.sidebar_rev, sr0, "MessagePosted on ended swarm member must not bump sidebar_rev");

        // 2. Verify live_swarms exact parity vs legacy reference (full room.member.* JSON parse per member).
        fn live_swarms_legacy(st: &State) -> Vec<SwarmRow> {
            let mut v: Vec<SwarmRow> = st.rooms_nav.iter().filter(|(_, r)| r.swarm_live()).map(|(id, r)| {
                let working = swarm_working(st, r);
                let monitoring = swarm_monitoring(st, r);
                let asking = r.threads.iter().any(|t| crate::state::visible::wants_person(st, t));
                let settled = { let at = swarm_settled_at(st, id); at > 0 && at >= r.last && working == 0 && !monitoring && !asking };
                let need = if settled { None } else {
                    let rec: Value = st.settings.get(&crate::present::swarm_need::key(id)).and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
                    let names: Vec<String> = r.threads.iter().map(|t| st.settings.get(&format!("room.member.{id}.thread:{t}")).and_then(|s| serde_json::from_str::<Value>(s).ok()).and_then(|m| m["name"].as_str().map(str::to_string)).unwrap_or_else(|| "peer".into())).collect();
                    let ms: Vec<crate::present::swarm_need::Member> = r.threads.iter().zip(&names).map(|(t, n)| { let th = st.threads.get(t.as_str());
                        crate::present::swarm_need::Member { thread: t, name: n, provider: th.map_or("", |x| x.provider.as_str()), failed: th.map_or(false, |x| x.turn == Turn::Failed), asking: crate::state::visible::wants_person(st, t) } }).collect();
                    crate::present::swarm_need::of(&r.state, &r.reason, &rec, &ms)
                };
                let active = r.state != "paused" && (working > 0 || monitoring);
                let word = if settled { "idle" } else {
                    match need.as_ref().map(|n| n.why) { Some("failed") => "failed", Some(_) => "needs", None if active => "running", None => "idle" }
                };
                SwarmRow { id: id.clone(), project: r.project.clone(), title: r.name.clone(), word, activity: r.last, nav: format!("@room:{id}"), need, working, monitoring, asking, settled }
            }).collect();
            v.sort_by(|a, b| b.activity.cmp(&a.activity).then(a.id.cmp(&b.id)));
            v
        }
        assert_eq!(live_swarms(&st), live_swarms_legacy(&st), "optimized live_swarms must match legacy exactly across all swarm states");

        // 3. Benchmark live_swarms, sidebar::plan_for_mode, and present::sections at 11.7k-thread / 157k-setting / 241-room scale.
        let iters = 30u32;
        let t0 = std::time::Instant::now();
        for _ in 0..iters { std::hint::black_box(live_swarms_legacy(&st)); }
        let sw_legacy_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters { std::hint::black_box(live_swarms(&st)); }
        let sw_fast_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let open = HashSet::new();
        let o = Opts { hub: "h", now, selected: "t00000", open: &open, older_open: false, query: "" };
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let pl = plan_for_mode(&st, &o, false);
            std::hint::black_box(pl.ids().len());
        }
        let plan_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "SCALE_11700_SIDEBAR_BENCH (11.7k threads, 100 projs, 157k settings, 241 rooms, 128-peer swarm): \
             live_swarms legacy={sw_legacy_ms:.3}ms -> fast={sw_fast_ms:.3}ms ({:.1}x) | \
             sidebar.plan={plan_ms:.3}ms",
            sw_legacy_ms / sw_fast_ms.max(0.0001)
        );
    }

}
