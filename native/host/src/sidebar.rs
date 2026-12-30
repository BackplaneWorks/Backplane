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
use std::collections::HashSet;
#[cfg(test)]
use std::collections::HashMap;

/// Fuzzy.score > 0: every character of the query is in the title, in order, whatever the case (an empty query matches all). For project names: there are few and they are short.
pub fn fuzzy_hit(title: &str, q: &str) -> bool {
    if q.is_empty() { return true; }
    let mut t = title.chars().flat_map(char::to_lowercase);
    q.chars().flat_map(char::to_lowercase).all(|c| t.any(|x| x == c))
}
/// Palette.hit: every word of the query is somewhere in the text, whatever the case. For thread titles: they are many and long, and letters in order would match most of them.
#[inline]
fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() { return true; }
    if needle.len() > haystack.len() { return false; }
    let first = needle[0].to_ascii_lowercase();
    let rest = &needle[1..];
    let last_start = haystack.len() - needle.len();
    for i in 0..=last_start {
        if haystack[i].to_ascii_lowercase() == first
            && haystack[i + 1..i + needle.len()]
                .iter()
                .zip(rest)
                .all(|(a, b)| a.to_ascii_lowercase() == b.to_ascii_lowercase())
        {
            return true;
        }
    }
    false
}
#[inline]
fn contains_ascii_ci_lower(haystack: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() { return true; }
    if needle_lower.len() > haystack.len() { return false; }
    let first = needle_lower[0];
    let rest = &needle_lower[1..];
    let last_start = haystack.len() - needle_lower.len();
    for i in 0..=last_start {
        if haystack[i].to_ascii_lowercase() == first
            && haystack[i + 1..i + needle_lower.len()]
                .iter()
                .zip(rest)
                .all(|(a, &b)| a.to_ascii_lowercase() == b)
        {
            return true;
        }
    }
    false
}
/// Pre-parsed query matcher for repeated `word_hit` checks across thousands of thread titles.
/// Splits and lowercases `q` once instead of per thread, with an ASCII fast path that has
/// 100% parity with `word_hit(text, q)`.
pub struct QueryMatcher {
    ascii: bool,
    words: Vec<String>,
}
impl QueryMatcher {
    pub fn new(q: &str) -> Self {
        if q.is_empty() {
            return Self { ascii: true, words: Vec::new() };
        }
        if q.is_ascii() {
            let words = q.split_whitespace().map(|w| w.to_ascii_lowercase()).collect();
            Self { ascii: true, words }
        } else {
            let lower = q.to_lowercase();
            let words = lower.split_whitespace().map(str::to_string).collect();
            Self { ascii: false, words }
        }
    }
    #[inline]
    pub fn matches(&self, text: &str) -> bool {
        if self.words.is_empty() {
            return true;
        }
        if self.ascii && text.is_ascii() {
            let tb = text.as_bytes();
            return self.words.iter().all(|w| contains_ascii_ci_lower(tb, w.as_bytes()));
        }
        let t = text.to_lowercase();
        self.words.iter().all(|w| t.contains(w.as_str()))
    }
}
pub fn word_hit(text: &str, q: &str) -> bool {
    if q.is_empty() { return true; }
    if text.is_ascii() && q.is_ascii() {
        let tb = text.as_bytes();
        return q.split_whitespace().all(|w| contains_ascii_ci(tb, w.as_bytes()));
    }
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
#[inline]
fn chain_ok_from_parent<'a>(st: &'a State, start: &str, p: &'a str) -> bool {
    let Some(next) = st.pebble.thread_parent(p) else { return true };
    if next.is_empty() { return true }
    let mut cur = parent_raw(st, p);
    for _ in 0..63 {
        if cur.is_empty() { return true }
        if cur == start { return false }
        cur = parent_raw(st, cur);
    }
    cur.is_empty()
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

struct Row<'a> { id: &'a str, t: &'a Thread, depth: usize, expanded: bool, children: usize }


fn tree_rows_pre_owned<'a>(
    st: &'a State,
    roots: &[&'a str],
    kids_by: &'a crate::state::FastMap<String, Vec<(String, u64)>>,
    selected_ancestors: &[&'a str],
) -> Vec<Row<'a>> {
    let has_anc = !selected_ancestors.is_empty();
    let mut out = Vec::with_capacity(roots.len());
    let mut stack: Vec<(&str, usize)> = roots.iter().rev().map(|r| (*r, 0)).collect();
    let mut fuel = 1 + st.threads.len();
    while let Some((id, depth)) = stack.pop() {
        if fuel == 0 { break } fuel -= 1;
        let kids: &[(String, u64)] = kids_by.get(id).map(Vec::as_slice).unwrap_or(&[]);
        let open = match st.pebble.thread_tree_override(id) {
            Some(v) => v,
            None => has_anc && selected_ancestors.contains(&id),
        };
        out.push(Row { id, t: &st.threads[id], depth, expanded: open, children: kids.len() });
        if open && !kids.is_empty() {
            if kids.len() == 1 {
                stack.push((kids[0].0.as_str(), depth + 1));
            } else {
                let mut sorted: Vec<(&str, u64)> = kids.iter().map(|(cid, cr)| (cid.as_str(), *cr)).collect();
                sorted.sort_unstable_by(|a, b| (a.1, a.0).cmp(&(b.1, b.0)));
                for (k, _) in sorted.into_iter().rev() { stack.push((k, depth + 1)); }
            }
        }
    }
    out
}

#[cfg(test)]
fn tree_rows_pre<'a, S: std::hash::BuildHasher>(
    st: &'a State,
    roots: &[&'a str],
    kids_by: &HashMap<&'a str, Vec<(&'a str, u64)>, S>,
    selected_ancestors: &[&'a str],
) -> Vec<Row<'a>> {
    let has_anc = !selected_ancestors.is_empty();
    let mut out = Vec::with_capacity(roots.len());
    let mut stack: Vec<(&str, usize)> = roots.iter().rev().map(|r| (*r, 0)).collect();
    let mut fuel = 1 + st.threads.len();
    while let Some((id, depth)) = stack.pop() {
        if fuel == 0 { break } fuel -= 1;
        let kids: &[(&str, u64)] = kids_by.get(id).map(|v| v.as_slice()).unwrap_or(&[]);
        let open = match st.pebble.thread_tree_override(id) {
            Some(v) => v,
            None => has_anc && selected_ancestors.contains(&id),
        };
        out.push(Row { id, t: &st.threads[id], depth, expanded: open, children: kids.len() });
        if open && !kids.is_empty() {
            if kids.len() == 1 {
                stack.push((kids[0].0, depth + 1));
            } else {
                let mut sorted: Vec<(&str, u64)> = kids.to_vec();
                sorted.sort_unstable_by(|a, b| (a.1, a.0).cmp(&(b.1, b.0)));
                for (k, _) in sorted.into_iter().rev() { stack.push((k, depth + 1)); }
            }
        }
    }
    out
}

// ---- one project ---------------------------------------------------------------------------------------------------------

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
    let title = t.title.clone();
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
    *it.next().unwrap() = Value::String(agents_note_of_thread(st, id, t));
    *it.next().unwrap() = Value::Bool(t.pinned);
    *it.next().unwrap() = Value::String(disp.into());
    *it.next().unwrap() = Value::String(want_s.into());
    *it.next().unwrap() = Value::Bool(!t.deleted);
    *it.next().unwrap() = Value::Array(lead);
    *it.next().unwrap() = Value::Array(trail);
    Value::Object(m)
}


/// Signal.display.note: a stall says why; else the subagent badge (Subs.count.ix: unfinished child tasks + subagent rows at work)
#[inline]
fn agents_note_of_thread(st: &State, id: &str, t: &Thread) -> String {
    if !st.pebble.is_stalled(id) && (t.pebble_bits & crate::state::PB_OWNS_WORK) == 0 {
        return String::new();
    }
    agents_note(st, id)
}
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
        x.turn == Turn::Running || (x.turn == Turn::Interrupted && (x.pebble_bits & crate::state::PB_CARRY_WAIT) != 0)
    })).count()
}
/// Whether any member of the swarm owns running background/watched/delegated work.
pub fn swarm_monitoring(st: &State, r: &crate::state::RoomNav) -> bool {
    r.threads.iter().any(|t| match st.threads.get(t.as_str()) {
        Some(x) => (x.pebble_bits & crate::state::PB_OWNS_WORK) != 0,
        None => crate::state::visible::owns_work(st, t),
    })
}
/// When the person settled a swarm (`sidebar.swarm.settled.<room>`), 0 for never.
pub fn swarm_settled_at(st: &State, id: &str) -> u64 {
    st.pebble.sidebar_swarm_settled(id)
}
/// Whether a swarm was settled by the person and has had no newer activity, active work, or open ask since.
pub fn swarm_settled(st: &State, id: &str, r: &crate::state::RoomNav) -> bool {
    let at = swarm_settled_at(st, id);
    at > 0 && at >= r.last && swarm_working(st, r) == 0 && !swarm_monitoring(st, r) && !r.threads.iter().any(|t| match st.threads.get(t.as_str()) {
        Some(x) => x.pending > 0 || (x.pebble_bits & crate::state::PB_WANTS_PERSON) != 0,
        None => crate::state::visible::wants_person(st, t),
    })
}

/// A live swarm as the sidebar's sections place it (lane J, present/sections.rs): one row under its project, opened by `nav`. `need`: what it wants of the
/// person, in one line with its actions (present/swarm_need.rs), when anything.
#[derive(Clone, Debug, PartialEq)]
pub struct SwarmRow { pub id: String, pub project: String, pub title: String, pub word: &'static str, pub activity: u64, pub nav: String, pub need: Option<crate::present::swarm_need::Need>, pub working: usize, pub monitoring: bool, pub asking: bool, pub settled: bool }
/// The live swarms (active or paused), newest first. `word` in the sections' words: `needs` when it waits on the person (a guard paused it and the pause is
/// theirs, a member asks or needs their sign-in), `failed` when a member's last turn failed for another reason, `running` when not paused and at least one
/// member is working or monitoring owned work, else `idle` (paused by person/starter, settled, or 0 working). A swarm's member threads are in `State::swarm_of`: they are no row of their own.
pub fn live_swarms(st: &State) -> Vec<SwarmRow> {
    if !st.pebble.has_live_swarm() { return Vec::new(); }
    let mut kbuf = String::with_capacity(64);
    let mut v: Vec<SwarmRow> = st.pebble.live_swarm_ids().filter_map(|rid| st.rooms_nav.get_key_value(rid)).filter(|(_, r)| r.swarm_live()).map(|(id, r)| {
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
        let settled_at = st.pebble.sidebar_swarm_settled(id);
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
    if !st.pebble.has_live_swarm() { return vec![] }
    let mut v: Vec<(&String, &crate::state::RoomNav)> = st.pebble.live_swarm_ids()
        .filter_map(|id| st.rooms_nav.get_key_value(id))
        .filter(|(id, r)| r.swarm_live() && r.project == pid && !swarm_settled(st, id, r))
        .collect();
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
    _st: &'a State,
    s: Shelves<'a>,
    proj_has_kid: bool,
    child_display_parent: &crate::state::FastMap<String, String>,
    kids_by: &crate::state::FastMap<String, Vec<(String, u64)>>,
) -> Shelves<'a> {
    if !proj_has_kid || child_display_parent.is_empty() { return s }
    let tree_cap = (child_display_parent.len() + kids_by.len()).min(s.pinned.len() + s.active.len() + s.snoozed.len() + s.settled.len());
    let roots = |v: &[&'a str], seen: &mut crate::state::FastSet<&'a str>| -> Vec<&'a str> {
        let mut out = Vec::with_capacity(v.len());
        for &id in v {
            // Fast path: standalone threads (neither a display child nor a display parent) are always
            // their own unique root and can never collide in `seen`, avoiding 10k+ HashSet inserts.
            if !child_display_parent.contains_key(id) {
                if !kids_by.contains_key(id) || seen.insert(id) {
                    out.push(id);
                }
                continue;
            }
            let mut cur: &str = id;
            for _ in 0..64 {
                match child_display_parent.get(cur) {
                    Some(p) => cur = p.as_str(),
                    None => break,
                }
            }
            if let Some((k, _)) = _st.threads.get_key_value(cur) {
                if seen.insert(k.as_str()) { out.push(k.as_str()); }
            }
        }
        out
    };
    let mut seen: crate::state::FastSet<&'a str> = crate::state::FastSet::with_capacity_and_hasher(tree_cap, Default::default());
    let pinned = roots(&s.pinned, &mut seen); let active = roots(&s.active, &mut seen); let snoozed = roots(&s.snoozed, &mut seen); let settled = roots(&s.settled, &mut seen);
    let mut seen_h: crate::state::FastSet<&'a str> = crate::state::FastSet::with_capacity_and_hasher(s.hidden.len().min(child_display_parent.len() + kids_by.len()), Default::default());
    let hidden = roots(&s.hidden, &mut seen_h);
    Shelves { pinned, active, settled, hidden, snoozed }
}

#[cfg(test)]
fn project_json<S: std::hash::BuildHasher>(st: &State, o: &Opts, pid: &str, sh: &Shelves, kids_by: &HashMap<&str, Vec<(&str, u64)>, S>, quiet: bool) -> Value {
    let p = &st.projects[pid];
    let mut selected_ancestors: Vec<&str> = Vec::new();
    if !o.selected.is_empty() {
        let mut cur = o.selected;
        for _ in 0..64 {
            if cur.is_empty() { break }
            let par = display_parent(st, cur);
            if par.is_empty() { break }
            selected_ancestors.push(par);
            cur = par;
        }
    }
    let rows = |ids: &[&str], shelf_of: &dyn Fn(&str) -> u8| -> Vec<Value> {
        let roots: Vec<&str> = ids.to_vec();
        tree_rows_pre(st, &roots, kids_by, &selected_ancestors).iter().map(|r| {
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

struct DisplayTree {
    kids_by: crate::state::FastMap<String, Vec<(String, u64)>>,
    child_display_parent: crate::state::FastMap<String, String>,
    projects_with_kids: crate::state::FastSet<String>,
    kids_by_proj: crate::state::FastMap<String, Vec<String>>,
    /// Union of `child_display_parent` keys and `kids_by` keys, for single-lookup standalone-settled filtering.
    tree_members: crate::state::FastSet<String>,
}

static EMPTY_DISPLAY_TREE: std::sync::LazyLock<std::sync::Arc<DisplayTree>> = std::sync::LazyLock::new(|| {
    std::sync::Arc::new(DisplayTree {
        kids_by: Default::default(),
        child_display_parent: Default::default(),
        projects_with_kids: Default::default(),
        kids_by_proj: Default::default(),
        tree_members: Default::default(),
    })
});

static DISPLAY_TREE_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<((usize, u64, u64), std::sync::Arc<DisplayTree>)>>> =
    std::sync::LazyLock::new(Default::default);
const DISPLAY_TREE_CACHE_CAP: usize = 4;

fn display_tree_cached(st: &State) -> std::sync::Arc<DisplayTree> {
    let tp_hint = st.pebble.thread_parents().size_hint().0;
    if tp_hint == 0 {
        return std::sync::Arc::clone(&EMPTY_DISPLAY_TREE);
    }
    let key = (st as *const State as usize, st.state_id.0, st.tree_rev);
    if let Ok(mut cache) = DISPLAY_TREE_CACHE.lock() {
        if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
            let last = cache.len() - 1;
            if pos != last {
                let e = cache.remove(pos);
                cache.push(e);
            }
            return std::sync::Arc::clone(&cache.last().unwrap().1);
        }
    }
    let mut kids_by: crate::state::FastMap<String, Vec<(String, u64)>> =
        crate::state::FastMap::with_capacity_and_hasher(tp_hint / 2, Default::default());
    let mut projects_with_kids: crate::state::FastSet<String> = crate::state::FastSet::default();
    let mut child_display_parent: crate::state::FastMap<String, String> =
        crate::state::FastMap::with_capacity_and_hasher(tp_hint, Default::default());
    let mut kids_by_proj: crate::state::FastMap<String, Vec<String>> = crate::state::FastMap::default();
    for (i, raw_p) in st.pebble.thread_parents() {
        if raw_p.is_empty() || raw_p == i { continue }
        let Some((k, t)) = st.threads.get_key_value(i) else { continue };
        if t.deleted { continue }
        let Some((pk, pt)) = st.threads.get_key_value(raw_p) else { continue };
        if pt.deleted || pt.project != t.project || pt.archived != t.archived { continue }
        let id = k.as_str();
        let p = pk.as_str();
        if !chain_ok_from_parent(st, id, p) { continue }
        if !projects_with_kids.contains(t.project.as_str()) {
            projects_with_kids.insert(t.project.clone());
        }
        kids_by_proj.entry(t.project.clone()).or_default().push(id.to_string());
        child_display_parent.insert(id.to_string(), p.to_string());
        kids_by.entry(p.to_string()).or_default().push((id.to_string(), t.created));
    }
    let mut tree_members: crate::state::FastSet<String> =
        crate::state::FastSet::with_capacity_and_hasher(child_display_parent.len() + kids_by.len(), Default::default());
    for k in child_display_parent.keys() { tree_members.insert(k.clone()); }
    for k in kids_by.keys() { tree_members.insert(k.clone()); }
    let tree = std::sync::Arc::new(DisplayTree { kids_by, child_display_parent, projects_with_kids, kids_by_proj, tree_members });
    if let Ok(mut cache) = DISPLAY_TREE_CACHE.lock() {
        cache.retain(|(k, _)| k.0 != key.0 || k.1 != key.1);
        if cache.len() >= DISPLAY_TREE_CACHE_CAP {
            cache.remove(0);
        }
        cache.push((key, std::sync::Arc::clone(&tree)));
    }
    tree
}

struct OwnedShelves {
    pinned: Vec<String>,
    active: Vec<String>,
    settled: std::sync::Arc<Vec<String>>,
    hidden: Vec<String>,
    snoozed: Vec<String>,
}

struct PlannedOwned {
    id: String,
    latest: u64,
    latest_tid: String,
    sh: OwnedShelves,
    settled_sorted: bool,
    settled_count: usize,
    proj_has_kid: bool,
}

struct PlanData {
    tree: std::sync::Arc<DisplayTree>,
    projects: Vec<std::sync::Arc<PlannedOwned>>,
    order: Vec<(usize, bool)>,
    by_id: crate::state::FastMap<String, (usize, bool)>,
    older_n: usize,
}

#[derive(Clone, PartialEq, Eq)]
struct PlanProjScopeKey {
    st_ptr: usize,
    state_id: u64,
    proj_sidebar_global_rev: u64,
    active_only: bool,
}

struct CachedPlanProj {
    proj_rev: u64,
    proj_join_rev: u64,
    tree_rev: u64,
    need_settled_sort: bool,
    collect_settled: bool,
    valid_from: u64,
    valid_until: u64,
    created: u64,
    order_key: String,
    planned: std::sync::Arc<PlannedOwned>,
}

#[inline]
fn is_plan_excluded(
    st: &State,
    id: &str,
    bits: u32,
    has_swarms: bool,
    has_child_parents: bool,
    tree: &DisplayTree,
) -> bool {
    const MASK: u32 = crate::state::PB_RUN | crate::state::PB_SWARM_MEMBER | crate::state::PB_TASK_CHILD;
    if (bits & MASK) != 0 {
        if (bits & crate::state::PB_RUN) != 0 { return true }
        if (bits & crate::state::PB_SWARM_MEMBER) != 0 && has_swarms && st.swarm_of.contains_key(id) { return true }
        if (bits & crate::state::PB_TASK_CHILD) != 0
            && has_child_parents
            && tree.child_display_parent.contains_key(id)
            && ((bits & crate::state::PB_NON_BOT_TASK_CHILD) != 0
                || st.pebble.has_any_non_bot_task_parent(id, st))
        {
            return true;
        }
    }
    matches!(id.as_bytes().first(), Some(b'r' | b'm')) && crate::state::is_mail_run_id(id)
}

fn tree_descendant_in_shelf(
    st: &State,
    tree: &DisplayTree,
    root: &str,
    target: Shelf,
    now: u64,
) -> bool {
    let mut stack: Vec<&str> = Vec::with_capacity(8);
    if let Some(kids) = tree.kids_by.get(root) {
        for (kid, _) in kids {
            stack.push(kid.as_str());
        }
    }
    let mut steps = 0usize;
    while let Some(cur) = stack.pop() {
        steps += 1;
        if steps > 128 {
            return true;
        }
        if let Some(t) = st.threads.get(cur) {
            if !t.deleted && shelf_at(t, 0, now) == target {
                return true;
            }
        }
        if let Some(kids) = tree.kids_by.get(cur) {
            for (kid, _) in kids {
                stack.push(kid.as_str());
            }
        }
    }
    false
}

/// Incrementally patch an existing `CachedPlanProj` when only tracked single-thread mutations
/// occurred in a project (`State::proj_dirty_threads_since`), avoiding O(N) rescans of thousands
/// of settled threads in `plan_for_mode` / `plan_for_active_mode`.
#[allow(clippy::too_many_arguments)]
fn try_patch_plan_proj(
    st: &State,
    tree: &DisplayTree,
    entry: &CachedPlanProj,
    pid: &str,
    proj_rev: u64,
    active_only: bool,
    has_swarms: bool,
    has_child_parents: bool,
    now: u64,
) -> Option<CachedPlanProj> {
    if entry.proj_join_rev != st.proj_join_rev(pid)
        || entry.tree_rev != st.tree_rev
        || now < entry.valid_from
        || now >= entry.valid_until
    {
        return None;
    }
    let dirty = st.proj_dirty_threads_since(pid, entry.proj_rev)?;
    if dirty.is_empty() {
        return None;
    }
    let prev = &entry.planned;
    let mut latest = prev.latest;
    let mut latest_tid_opt: Option<String> = None;
    let mut shelves_opt: Option<(Vec<String>, Vec<String>, Vec<String>)> = None;
    let mut settled_count = prev.settled_count;
    let mut need_sort_pinned = false;
    let mut need_sort_active = false;
    let mut any_change = false;

    for &tid in &dirty {
        let t = st.threads.get(tid)?;
        if t.project != pid {
            return None;
        }
        if is_plan_excluded(st, tid, t.pebble_bits, has_swarms, has_child_parents, tree) {
            // Excluded threads (live/ended swarm members, hidden runs, task children) are omitted
            // from `PlannedOwned`. Verify `tid` was not previously included, then skip in O(1).
            let cur_latest_tid = latest_tid_opt.as_deref().unwrap_or(prev.latest_tid.as_str());
            let (pinned_ref, active_ref, hidden_ref) = match shelves_opt.as_ref() {
                Some((p, a, h)) => (p.as_slice(), a.as_slice(), h.as_slice()),
                None => (prev.sh.pinned.as_slice(), prev.sh.active.as_slice(), prev.sh.hidden.as_slice()),
            };
            if (!active_only && tid == cur_latest_tid)
                || pinned_ref.iter().any(|x| x == tid)
                || active_ref.iter().any(|x| x == tid)
                || hidden_ref.iter().any(|x| x == tid)
                || prev.sh.snoozed.iter().any(|x| x == tid)
                || (entry.collect_settled && prev.sh.settled.iter().any(|x| x == tid))
            {
                return None;
            }
            continue;
        }
        if t.deleted {
            return None;
        }
        if prev.proj_has_kid && tree.tree_members.contains(tid) {
            // Find the display root of `tid` in `tree` (invariant since `entry.tree_rev == st.tree_rev`).
            let mut root = tid;
            for _ in 0..64 {
                match tree.child_display_parent.get(root) {
                    Some(par) => root = par.as_str(),
                    None => break,
                }
            }
            let new_shelf = shelf_at(t, 0, now);
            let (pinned_ref, active_ref, hidden_ref) = match shelves_opt.as_ref() {
                Some((p, a, h)) => (p.as_slice(), a.as_slice(), h.as_slice()),
                None => (prev.sh.pinned.as_slice(), prev.sh.active.as_slice(), prev.sh.hidden.as_slice()),
            };
            let root_in_pinned = pinned_ref.iter().any(|x| x == root);
            let root_in_active = !root_in_pinned && active_ref.iter().any(|x| x == root);
            let root_in_hidden = hidden_ref.iter().any(|x| x == root);
            if root_in_hidden
                || !((new_shelf == Shelf::Pinned && root_in_pinned)
                    || (new_shelf == Shelf::Active && root_in_active))
            {
                return None;
            }
            let touched = if t.override_ == Override::ForcedSettled { t.activity.max(t.settled_at) } else { t.activity };
            if !active_only {
                if tid == prev.latest_tid.as_str() && touched < prev.latest {
                    return None;
                }
                if touched > latest {
                    latest = touched;
                    latest_tid_opt = Some(tid.to_string());
                    any_change = true;
                }
                let shelf_len = if new_shelf == Shelf::Pinned { pinned_ref.len() } else { active_ref.len() };
                if shelf_len > 1 {
                    if tid != root || tree_descendant_in_shelf(st, tree, root, new_shelf, now) {
                        return None;
                    }
                    if new_shelf == Shelf::Pinned {
                        need_sort_pinned = true;
                    } else {
                        need_sort_active = true;
                    }
                    any_change = true;
                }
            }
            continue;
        }
        any_change = true;
        let touched = if t.override_ == Override::ForcedSettled { t.activity.max(t.settled_at) } else { t.activity };
        if !active_only {
            if tid == prev.latest_tid.as_str() && touched < prev.latest {
                return None;
            }
            if touched > latest {
                latest = touched;
                latest_tid_opt = Some(tid.to_string());
            }
        }
        let (pinned, active, hidden) = shelves_opt.get_or_insert_with(|| {
            (prev.sh.pinned.clone(), prev.sh.active.clone(), prev.sh.hidden.clone())
        });
        let in_pinned = pinned.iter().any(|x| x == tid);
        let in_active = !in_pinned && active.iter().any(|x| x == tid);
        let in_hidden = !in_pinned && !in_active && hidden.iter().any(|x| x == tid);
        let was_non_settled = in_pinned || in_active || in_hidden;
        let new_shelf = shelf_at(t, 0, now);
        if new_shelf == Shelf::Snoozed {
            return None;
        }
        let now_settled = new_shelf == Shelf::Settled;
        if was_non_settled && now_settled {
            if active_only || entry.collect_settled || prev.proj_has_kid {
                return None;
            }
            settled_count += 1;
        } else if !was_non_settled && !now_settled {
            if active_only || entry.collect_settled || prev.proj_has_kid {
                return None;
            }
            settled_count = settled_count.checked_sub(1)?;
        } else if !was_non_settled && now_settled {
            if entry.need_settled_sort || (active_only && t.settled_at.saturating_add(QUIET_DAYS) > now) {
                return None;
            }
        }
        if in_pinned { pinned.retain(|x| x != tid); }
        if in_active { active.retain(|x| x != tid); }
        if in_hidden { hidden.retain(|x| x != tid); }
        match new_shelf {
            Shelf::Pinned => { pinned.push(tid.to_string()); need_sort_pinned = true; }
            Shelf::Active => { active.push(tid.to_string()); need_sort_active = true; }
            Shelf::Hidden => if !active_only { hidden.push(tid.to_string()); },
            Shelf::Settled | Shelf::Snoozed => {}
        }
    }
    if !any_change {
        return Some(CachedPlanProj {
            proj_rev,
            proj_join_rev: entry.proj_join_rev,
            tree_rev: entry.tree_rev,
            need_settled_sort: entry.need_settled_sort,
            collect_settled: entry.collect_settled,
            valid_from: entry.valid_from,
            valid_until: entry.valid_until,
            created: entry.created,
            order_key: entry.order_key.clone(),
            planned: std::sync::Arc::clone(&entry.planned),
        });
    }
    let (mut pinned, mut active, hidden) = shelves_opt.unwrap_or_else(|| {
        (prev.sh.pinned.clone(), prev.sh.active.clone(), prev.sh.hidden.clone())
    });
    let latest_tid = latest_tid_opt.unwrap_or_else(|| prev.latest_tid.clone());
    if !active_only && need_sort_pinned && pinned.len() > 1 {
        pinned.sort_unstable_by(|ia, ib| {
            let (ta, tb) = (&st.threads[ia.as_str()], &st.threads[ib.as_str()]);
            ta.pinned_at.cmp(&tb.pinned_at).then_with(|| rank(tb).cmp(&rank(ta))).then_with(|| ia.cmp(ib))
        });
    }
    if !active_only && need_sort_active && active.len() > 1 {
        active.sort_unstable_by(|ia, ib| {
            let (ta, tb) = (&st.threads[ia.as_str()], &st.threads[ib.as_str()]);
            rank(tb).cmp(&rank(ta)).then_with(|| ia.cmp(ib))
        });
    }
    let planned = std::sync::Arc::new(PlannedOwned {
        id: prev.id.clone(),
        latest,
        latest_tid,
        sh: OwnedShelves {
            pinned,
            active,
            settled: std::sync::Arc::clone(&prev.sh.settled),
            hidden,
            snoozed: prev.sh.snoozed.clone(),
        },
        settled_sorted: prev.settled_sorted,
        settled_count,
        proj_has_kid: prev.proj_has_kid,
    });
    Some(CachedPlanProj {
        proj_rev,
        proj_join_rev: entry.proj_join_rev,
        tree_rev: entry.tree_rev,
        need_settled_sort: entry.need_settled_sort,
        collect_settled: entry.collect_settled,
        valid_from: entry.valid_from,
        valid_until: entry.valid_until,
        created: entry.created,
        order_key: entry.order_key.clone(),
        planned,
    })
}

const PLAN_PROJ_CACHE_MAX: usize = 512;
const PLAN_PROJ_CACHE_SCOPES: usize = 8;

struct PlanProjCacheScope {
    key: PlanProjScopeKey,
    projs: crate::state::FastMap<String, CachedPlanProj>,
}

static PLAN_PROJ_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<PlanProjCacheScope>>> =
    std::sync::LazyLock::new(Default::default);

#[cfg(test)]
static PLAN_PROJ_CACHE_DISABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
pub(crate) fn set_plan_proj_cache_disabled(disabled: bool) {
    PLAN_PROJ_CACHE_DISABLED.store(disabled, std::sync::atomic::Ordering::Relaxed);
}

#[derive(Clone, PartialEq, Eq)]
struct PlanCacheKey {
    st_ptr: usize,
    state_id: u64,
    plan_rev: u64,
    active_only: bool,
    need_closed_settled: bool,
    query_nonempty: bool,
    older_open: bool,
    selected_project: String,
    open_projects: Vec<String>,
}

struct PlanCacheEntry {
    key: PlanCacheKey,
    valid_from: u64,
    valid_until: u64,
    data: std::sync::Arc<PlanData>,
}

static PLAN_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<PlanCacheEntry>>> =
    std::sync::LazyLock::new(Default::default);
const PLAN_CACHE_CAP: usize = 16;

#[cfg(test)]
pub(crate) fn clear_plan_caches() {
    if let Ok(mut c) = PLAN_CACHE.lock() { c.clear(); }
    if let Ok(mut c) = PLAN_PROJ_CACHE.lock() { c.clear(); }
    if let Ok(mut c) = DISPLAY_TREE_CACHE.lock() { c.clear(); }
}

#[cfg(test)]
pub(crate) fn plan_cache_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner())
}

/// A borrowed sidebar plan: existing ordering, shelves and tree metadata, with no row JSON yet.
/// The caller pages its project identities first, then pages each visible list before rendering rows.
pub struct Plan<'a> {
    st: &'a State,
    o: &'a Opts<'a>,
    data: std::sync::Arc<PlanData>,
    swarms_by_proj: crate::state::FastMap<&'a str, Vec<(&'a String, &'a crate::state::RoomNav)>>,
    has_arch_open: bool,
    selected_ancestors: Vec<&'a str>,
    approvals: crate::state::FastSet<&'a str>,
}

pub fn plan<'a>(st: &'a State, o: &'a Opts<'a>) -> Plan<'a> {
    plan_for_mode(st, o, true)
}

/// Fast-path `Plan` for `mode == "active"` (Focus/Active view): skips deleted-thread `latest` scans,
/// `hidden`/`snoozed` shelves, per-project shelf sorts, project ordering, `swarms_by_proj`, and old
/// settled threads (`settled_at + QUIET_DAYS <= now`) when a project has no subthreads.
/// Produces 100% identical results for `active_keyed` / `active_keyed_opt` and `legacy`.
pub fn plan_for_active_mode<'a>(st: &'a State, o: &'a Opts<'a>) -> Plan<'a> {
    plan_inner(st, o, true, true)
}

/// Like `plan`, but when `need_closed_settled` is false (e.g. projects mode with empty query),
/// closed projects without subthreads only count settled threads instead of allocating/filling a `Vec<&str>`.
pub fn plan_for_mode<'a>(st: &'a State, o: &'a Opts<'a>, need_closed_settled: bool) -> Plan<'a> {
    plan_inner(st, o, need_closed_settled, false)
}

fn plan_inner<'a>(st: &'a State, o: &'a Opts<'a>, need_closed_settled: bool, active_only: bool) -> Plan<'a> {
    prof!("present.sidebar.plan");
    // a removed project keeps its row while its thread is the one open (the row goes when another is chosen)
    let open_project = st.threads.get(o.selected).map(|t| t.project.as_str()).unwrap_or("");
    let mut open_projects: Vec<String> = if active_only || o.open.is_empty() {
        Vec::new()
    } else {
        o.open.iter().filter(|k| !k.starts_with("arch:") && st.projects.contains_key(k.as_str())).cloned().collect()
    };
    if open_projects.len() > 1 {
        open_projects.sort_unstable();
    }
    let cache_key = PlanCacheKey {
        st_ptr: st as *const State as usize,
        state_id: st.state_id.0,
        plan_rev: st.plan_rev,
        active_only,
        need_closed_settled,
        query_nonempty: !o.query.is_empty(),
        older_open: o.older_open,
        selected_project: open_project.to_string(),
        open_projects,
    };
    let cached_data = PLAN_CACHE.lock().ok().and_then(|mut cache| {
        let pos = cache.iter().position(|e| {
            e.key == cache_key && o.now >= e.valid_from && o.now < e.valid_until
        })?;
        let last = cache.len() - 1;
        if pos != last {
            let e = cache.remove(pos);
            cache.push(e);
        }
        Some(std::sync::Arc::clone(&cache.last().unwrap().data))
    });
    let data = if let Some(d) = cached_data {
        d
    } else {
        let tree = display_tree_cached(st);
        let has_child_parents = !tree.child_display_parent.is_empty();
        let has_swarms = !st.swarm_of.is_empty();
        let has_snooze = !st.snooze_until.is_empty();
        let has_order_keys = !st.order_keys.is_empty();
        struct Bucket<'a> {
            id: &'a str,
            created: u64,
            latest: u64,
            latest_tid: &'a str,
            proj_has_kid: bool,
            need_settled_sort: bool,
            collect_settled: bool,
            pinned_has_key: bool,
            active_has_key: bool,
            settled_count: usize,
            standalone_settled: usize,
            pinned: Vec<(&'a str, &'a Thread)>,
            active: Vec<(&'a str, &'a Thread)>,
            settled_pairs: Vec<(u64, &'a str)>,
            settled_raw: Vec<&'a str>,
            hidden: Vec<&'a str>,
            snoozed: Vec<(&'a str, u64)>,
        }
        let fast_active_skip_old_settled = active_only && o.now >= QUIET_DAYS;
        #[cfg(test)]
        let use_proj_cache = !PLAN_PROJ_CACHE_DISABLED.load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let use_proj_cache = true;
        let proj_scope_key = use_proj_cache.then(|| PlanProjScopeKey {
            st_ptr: st as *const State as usize,
            state_id: st.state_id.0,
            proj_sidebar_global_rev: st.proj_sidebar_global_rev,
            active_only,
        });
        let mut buckets: Vec<Bucket<'a>> = Vec::with_capacity(if use_proj_cache { 8 } else { st.projects.len() });
        let mut proj_to_bucket: crate::state::FastMap<&'a str, usize> = if fast_active_skip_old_settled {
            crate::state::FastMap::with_capacity_and_hasher(if use_proj_cache { 8 } else { st.projects.len() }, Default::default())
        } else {
            Default::default()
        };
        let mut ps: Vec<(u64, String, std::sync::Arc<PlannedOwned>)> = Vec::with_capacity(st.projects.len());
        let mut to_cache: Vec<(String, CachedPlanProj)> = Vec::new();
        let mut valid_until = u64::MAX;
        let mut global_next_snooze = u64::MAX;
        if has_snooze {
            for &until in st.snooze_until.values() {
                if until > o.now {
                    global_next_snooze = global_next_snooze.min(until);
                }
            }
            valid_until = valid_until.min(global_next_snooze);
        }
        let has_active_snooze = global_next_snooze != u64::MAX;
        {
            let mut cache_guard = if let Some(ref skey) = proj_scope_key {
                PLAN_PROJ_CACHE.lock().ok().map(|mut g| {
                    if let Some(pos) = g.iter().position(|sc| sc.key == *skey) {
                        let last = g.len() - 1;
                        if pos != last {
                            let sc = g.remove(pos);
                            g.push(sc);
                        }
                    } else {
                        if let Some(stale) = g.iter().position(|sc| {
                            sc.key.st_ptr == skey.st_ptr
                                && sc.key.state_id == skey.state_id
                                && sc.key.active_only == skey.active_only
                        }) {
                            g.remove(stale);
                        }
                        while g.len() >= PLAN_PROJ_CACHE_SCOPES {
                            g.remove(0);
                        }
                        g.push(PlanProjCacheScope { key: skey.clone(), projs: crate::state::FastMap::default() });
                    }
                    g
                })
            } else {
                None
            };
            let scope_projs = cache_guard.as_deref_mut().and_then(|g| g.last()).map(|sc| &sc.projs);
            for (id, p) in &st.projects {
                if p.removed && id != open_project { continue }
                // Side.projs.keep: the Scratch project and Quick Chats sentinel are not listed among projects
                if (id.rsplit('~').next() == Some("scratch") && !id.contains('~')) || id.split_once('~').map_or(false, |(_, l)| l == "scratch") || is_chats(id) { continue }
                let proj_has_kid = tree.projects_with_kids.contains(id.as_str());
                let is_open = o.open.contains(id.as_str());
                let need_settled_sort = !active_only && proj_has_kid && (is_open || !o.query.is_empty());
                let collect_settled = need_closed_settled || is_open || !o.query.is_empty();
                if let Some(projs) = scope_projs {
                    let prev_rev = st.proj_sidebar_rev(id.as_str());
                    if let Some(entry) = projs.get(id.as_str()) {
                        if entry.proj_rev == prev_rev
                            && entry.need_settled_sort == need_settled_sort
                            && entry.collect_settled == collect_settled
                            && entry.planned.proj_has_kid == proj_has_kid
                            && o.now >= entry.valid_from
                            && o.now < entry.valid_until
                        {
                            valid_until = valid_until.min(entry.valid_until);
                            if !active_only {
                                let q_exp = entry.planned.latest.saturating_add(QUIET_DAYS);
                                if q_exp > o.now { valid_until = valid_until.min(q_exp); }
                            }
                            ps.push((entry.created, entry.order_key.clone(), std::sync::Arc::clone(&entry.planned)));
                            continue;
                        }
                        if !has_active_snooze
                            && !has_order_keys
                            && entry.proj_rev != prev_rev
                            && entry.need_settled_sort == need_settled_sort
                            && entry.collect_settled == collect_settled
                            && entry.planned.proj_has_kid == proj_has_kid
                        {
                            if let Some(patched) = try_patch_plan_proj(
                                st,
                                &tree,
                                entry,
                                id.as_str(),
                                prev_rev,
                                active_only,
                                has_swarms,
                                has_child_parents,
                                o.now,
                            ) {
                                valid_until = valid_until.min(patched.valid_until);
                                if !active_only {
                                    let q_exp = patched.planned.latest.saturating_add(QUIET_DAYS);
                                    if q_exp > o.now { valid_until = valid_until.min(q_exp); }
                                }
                                ps.push((patched.created, patched.order_key.clone(), std::sync::Arc::clone(&patched.planned)));
                                to_cache.push((id.clone(), patched));
                                continue;
                            }
                        }
                    }
                }
                let cap_settled = if !collect_settled || need_settled_sort || active_only { 0 } else { st.pebble.project_visible_count(id.as_str()) };
                let bi = buckets.len();
                if fast_active_skip_old_settled {
                    proj_to_bucket.insert(id.as_str(), bi);
                }
                buckets.push(Bucket {
                    id: id.as_str(),
                    created: p.created,
                    latest: p.created,
                    latest_tid: "",
                    proj_has_kid,
                    need_settled_sort,
                    collect_settled,
                    pinned_has_key: false,
                    active_has_key: false,
                    settled_count: 0,
                    standalone_settled: 0,
                    pinned: Vec::new(),
                    active: Vec::new(),
                    settled_pairs: Vec::new(),
                    settled_raw: Vec::with_capacity(cap_settled),
                    hidden: Vec::new(),
                    snoozed: Vec::new(),
                });
            }
        }
        for b in &mut buckets {
            if fast_active_skip_old_settled {
                for tid in st.pebble.project_non_settled_ids(b.id) {
                    let Some((id, t)) = st.threads.get_key_value(tid) else { continue };
                    let bits = t.pebble_bits;
                    if is_plan_excluded(st, id.as_str(), bits, has_swarms, has_child_parents, &tree) {
                        continue;
                    }
                    if t.deleted { continue }
                    let until = if has_snooze && (bits & crate::state::PB_SNOOZE) != 0 { st.snooze_until.get(id.as_str()).copied().unwrap_or(0) } else { 0 };
                    match shelf_at(t, until, o.now) {
                        Shelf::Pinned => b.pinned.push((id.as_str(), t)),
                        Shelf::Active => b.active.push((id.as_str(), t)),
                        Shelf::Settled => {
                            if b.proj_has_kid || t.settled_at.saturating_add(QUIET_DAYS) > o.now {
                                b.settled_raw.push(id.as_str());
                            }
                        }
                        Shelf::Hidden => {}
                        Shelf::Snoozed => if b.proj_has_kid { b.snoozed.push((id.as_str(), until)) },
                    }
                }
                // For projects with subthreads, also include any old settled display-child whose root
                // is recently settled (e.g. a snoozed/hidden root with `settled_at + QUIET_DAYS > now`),
                // without scanning thousands of standalone old settled threads.
                if b.proj_has_kid {
                    if let Some(kids) = tree.kids_by_proj.get(b.id) {
                        for kid_id in kids {
                            let Some((id, t)) = st.threads.get_key_value(kid_id.as_str()) else { continue };
                            if t.deleted || crate::shelf::shelf_of(t) != Shelf::Settled { continue }
                            if t.settled_at.saturating_add(QUIET_DAYS) > o.now { continue } // covered by recent_settled pass
                            let bits = t.pebble_bits;
                            if is_plan_excluded(st, id.as_str(), bits, has_swarms, has_child_parents, &tree) {
                                continue;
                            }
                            let until = if has_snooze && (bits & crate::state::PB_SNOOZE) != 0 { st.snooze_until.get(id.as_str()).copied().unwrap_or(0) } else { 0 };
                            if shelf_at(t, until, o.now) == Shelf::Settled {
                                let mut cur = id.as_str();
                                for _ in 0..64 {
                                    match tree.child_display_parent.get(cur) {
                                        Some(par) => cur = par.as_str(),
                                        None => break,
                                    }
                                }
                                if st.threads.get(cur).is_some_and(|rt| rt.settled_at.saturating_add(QUIET_DAYS) > o.now) {
                                    b.settled_raw.push(id.as_str());
                                }
                            }
                        }
                    }
                }
                continue;
            }
            for tid in st.pebble.project_visible_thread_ids(b.id) {
                let Some((id, t)) = st.threads.get_key_value(tid) else { continue };
                let bits = t.pebble_bits;
                if is_plan_excluded(st, id.as_str(), bits, has_swarms, has_child_parents, &tree) {
                    continue;
                }
                // Side.latest: a thread's last move for its project's place; settling by hand counts
                let touched = if t.override_ == Override::ForcedSettled { t.activity.max(t.settled_at) } else { t.activity };
                if touched > b.latest { b.latest = touched; b.latest_tid = id.as_str(); }
                if t.deleted { continue }
                let until = if has_snooze && (bits & crate::state::PB_SNOOZE) != 0 { st.snooze_until.get(id.as_str()).copied().unwrap_or(0) } else { 0 };
                match shelf_at(t, until, o.now) {
                    Shelf::Pinned => {
                        if has_order_keys && !b.pinned_has_key && !order_key_hex(st, id.as_str(), "pinned").is_empty() {
                            b.pinned_has_key = true;
                        }
                        b.pinned.push((id.as_str(), t));
                    }
                    Shelf::Active => {
                        if has_order_keys && !b.active_has_key && !order_key_hex(st, id.as_str(), "active").is_empty() {
                            b.active_has_key = true;
                        }
                        b.active.push((id.as_str(), t));
                    }
                    Shelf::Settled => {
                        b.settled_count += 1;
                        if b.need_settled_sort {
                            b.settled_pairs.push((t.settled_at, id.as_str()));
                        } else if active_only {
                            if b.proj_has_kid || t.settled_at.saturating_add(QUIET_DAYS) > o.now {
                                b.settled_raw.push(id.as_str());
                            }
                        } else if b.collect_settled {
                            b.settled_raw.push(id.as_str());
                        } else if b.proj_has_kid {
                            if tree.tree_members.contains(id.as_str()) {
                                b.settled_raw.push(id.as_str());
                            } else {
                                b.standalone_settled += 1;
                            }
                        }
                    }
                    Shelf::Hidden => if !active_only { b.hidden.push(id.as_str()) },
                    Shelf::Snoozed => if !active_only { b.snoozed.push((id.as_str(), until)) },
                }
            }
            if !active_only {
                if let Some(dels) = st.pebble.project_deleted_visible_ids(b.id) {
                    for tid in dels {
                        let Some((id, t)) = st.threads.get_key_value(tid) else { continue };
                        let bits = t.pebble_bits;
                        if is_plan_excluded(st, id.as_str(), bits, has_swarms, has_child_parents, &tree) {
                            continue;
                        }
                        let touched = if t.override_ == Override::ForcedSettled { t.activity.max(t.settled_at) } else { t.activity };
                        if touched > b.latest { b.latest = touched; b.latest_tid = id.as_str(); }
                    }
                }
            }
        }
        if fast_active_skip_old_settled && !proj_to_bucket.is_empty() {
            if has_snooze {
                for (tid, &until) in &st.snooze_until {
                    if until <= o.now { continue }
                    let Some((id, t)) = st.threads.get_key_value(tid.as_str()) else { continue };
                    let Some(&bi) = proj_to_bucket.get(t.project.as_str()) else { continue };
                    if !buckets[bi].proj_has_kid || t.deleted || crate::shelf::shelf_of(t) != Shelf::Settled { continue }
                    let bits = t.pebble_bits;
                    if is_plan_excluded(st, id.as_str(), bits, has_swarms, has_child_parents, &tree) {
                        continue;
                    }
                    if shelf_at(t, until, o.now) == Shelf::Snoozed {
                        buckets[bi].snoozed.push((id.as_str(), until));
                    }
                }
            }
            let cutoff = o.now.saturating_sub(QUIET_DAYS);
            for (tid, proj) in st.pebble.recent_settled_thread_projects_since(cutoff) {
                let Some(&bi) = proj_to_bucket.get(proj) else { continue };
                let Some((id, t)) = st.threads.get_key_value(tid) else { continue };
                if t.deleted || crate::shelf::shelf_of(t) != Shelf::Settled { continue }
                let bits = t.pebble_bits;
                if is_plan_excluded(st, id.as_str(), bits, has_swarms, has_child_parents, &tree) {
                    continue;
                }
                let until = if has_snooze && (bits & crate::state::PB_SNOOZE) != 0 { st.snooze_until.get(id.as_str()).copied().unwrap_or(0) } else { 0 };
                if shelf_at(t, until, o.now) == Shelf::Settled && t.settled_at.saturating_add(QUIET_DAYS) > o.now {
                    buckets[bi].settled_raw.push(id.as_str());
                }
            }
        }
        let mut kbuf = String::with_capacity(48);
        for mut b in buckets {
            if !active_only && b.pinned.len() > 1 {
                if b.pinned_has_key {
                    b.pinned.sort_unstable_by(|(ia, ta), (ib, tb)| slot_cmp_threads(st, "pinned", ia, ta, ib, tb).then_with(|| ia.cmp(ib)));
                } else {
                    b.pinned.sort_unstable_by(|(ia, ta), (ib, tb)| ta.pinned_at.cmp(&tb.pinned_at).then_with(|| rank(tb).cmp(&rank(ta))).then_with(|| ia.cmp(ib)));
                }
            }
            if !active_only && b.active.len() > 1 {
                if b.active_has_key {
                    b.active.sort_unstable_by(|(ia, ta), (ib, tb)| slot_cmp_threads(st, "active", ia, ta, ib, tb).then_with(|| ia.cmp(ib)));
                } else {
                    b.active.sort_unstable_by(|(ia, ta), (ib, tb)| rank(tb).cmp(&rank(ta)).then_with(|| ia.cmp(ib)));
                }
            }
            let settled = if b.need_settled_sort {
                if b.settled_pairs.len() > 1 { b.settled_pairs.sort_unstable_by(|(sa, ia), (sb, ib)| sb.cmp(sa).then_with(|| ia.cmp(ib))); }
                b.settled_pairs.into_iter().map(|(_, id)| id).collect()
            } else {
                b.settled_raw
            };
            let mut proj_valid_until = if has_snooze { global_next_snooze } else { u64::MAX };
            if active_only {
                if o.now < QUIET_DAYS {
                    proj_valid_until = proj_valid_until.min(QUIET_DAYS);
                }
                for &tid in &settled {
                    if let Some(t) = st.threads.get(tid) {
                        let s_exp = t.settled_at.saturating_add(QUIET_DAYS);
                        if s_exp > o.now { proj_valid_until = proj_valid_until.min(s_exp); }
                    }
                }
            } else {
                for &(_, until) in &b.snoozed {
                    if until > o.now {
                        proj_valid_until = proj_valid_until.min(until);
                    }
                }
                if b.snoozed.len() > 1 { b.snoozed.sort_unstable_by(|(ia, ua), (ib, ub)| ua.cmp(ub).then_with(|| ia.cmp(ib))); }
            }
            let raw = Shelves {
                pinned: b.pinned.into_iter().map(|(id, _)| id).collect(),
                active: b.active.into_iter().map(|(id, _)| id).collect(),
                settled,
                hidden: b.hidden,
                snoozed: b.snoozed.into_iter().map(|(id, _)| id).collect(),
            };
            let sh = tree_shelves_owned(st, raw, b.proj_has_kid, &tree.child_display_parent, &tree.kids_by);
            let settled_count = if b.proj_has_kid { b.standalone_settled + sh.settled.len() } else { b.settled_count };
            if !active_only {
                let q_exp = b.latest.saturating_add(QUIET_DAYS);
                if q_exp > o.now { valid_until = valid_until.min(q_exp); }
            } else {
                for &tid in &sh.settled {
                    if let Some(t) = st.threads.get(tid) {
                        let s_exp = t.settled_at.saturating_add(QUIET_DAYS);
                        if s_exp > o.now { proj_valid_until = proj_valid_until.min(s_exp); }
                    }
                }
                valid_until = valid_until.min(proj_valid_until);
            }
            let key = if !active_only && has_order_keys { kbuf.clear(); kbuf.push_str("project:"); kbuf.push_str(b.id); order_key_hex(st, &kbuf, "active").to_string() } else { String::new() };
            let owned_sh = OwnedShelves {
                pinned: sh.pinned.into_iter().map(str::to_string).collect(),
                active: sh.active.into_iter().map(str::to_string).collect(),
                settled: std::sync::Arc::new(sh.settled.into_iter().map(str::to_string).collect()),
                hidden: sh.hidden.into_iter().map(str::to_string).collect(),
                snoozed: sh.snoozed.into_iter().map(str::to_string).collect(),
            };
            let planned_arc = std::sync::Arc::new(PlannedOwned {
                id: b.id.to_string(),
                latest: b.latest,
                latest_tid: b.latest_tid.to_string(),
                sh: owned_sh,
                settled_sorted: b.need_settled_sort,
                settled_count,
                proj_has_kid: b.proj_has_kid,
            });
            if proj_scope_key.is_some() {
                to_cache.push((b.id.to_string(), CachedPlanProj {
                    proj_rev: st.proj_sidebar_rev(b.id),
                    proj_join_rev: st.proj_join_rev(b.id),
                    tree_rev: st.tree_rev,
                    need_settled_sort: b.need_settled_sort,
                    collect_settled: b.collect_settled,
                    valid_from: if active_only || has_active_snooze { o.now } else { 0 },
                    valid_until: proj_valid_until,
                    created: b.created,
                    order_key: key.clone(),
                    planned: std::sync::Arc::clone(&planned_arc),
                }));
            }
            ps.push((b.created, key, planned_arc));
        }
        if !to_cache.is_empty() {
            if let Some(ref skey) = proj_scope_key {
                if let Ok(mut g) = PLAN_PROJ_CACHE.lock() {
                    if let Some(sc) = g.iter_mut().rev().find(|sc| sc.key == *skey) {
                        if sc.projs.len() + to_cache.len() > PLAN_PROJ_CACHE_MAX {
                            sc.projs.clear();
                        }
                        for (k, v) in to_cache {
                            sc.projs.insert(k, v);
                        }
                    }
                }
            }
        }
        let (projects, order, by_id, older_n) = if active_only {
            (ps.into_iter().map(|(_, _, p)| p).collect(), Vec::new(), Default::default(), 0)
        } else {
            // PSlot.before: keyed projects first, by key; then SRow.before. (`latest` is the group rank: live, quiet or older)
            ps.sort_unstable_by(|a, b| {
                let by_row = b.0.cmp(&a.0).then(a.2.id.cmp(&b.2.id));
                match (a.1.is_empty(), b.1.is_empty()) {
                    (false, false) => match key_cmp_hex(a.1.as_str(), b.1.as_str()) { std::cmp::Ordering::Equal => by_row, o => o },
                    (false, true) => std::cmp::Ordering::Less,
                    (true, false) => std::cmp::Ordering::Greater,
                    (true, true) => by_row,
                }
            });
            let projects: Vec<std::sync::Arc<PlannedOwned>> = ps.into_iter().map(|(_, _, p)| p).collect();
            let (mut live, mut quiet, mut older) = (vec![], vec![], vec![]);
            for (i, p) in projects.iter().enumerate() {
                let is_live = !(p.sh.pinned.is_empty() && p.sh.active.is_empty() && p.sh.snoozed.is_empty());
                if is_live { live.push(i) } else if p.latest.saturating_add(QUIET_DAYS) > o.now { quiet.push(i) } else { older.push(i) }
            }
            let mut order = Vec::with_capacity(projects.len());
            for i in live { order.push((i, false)); }
            for i in quiet { order.push((i, true)); }
            let mut older_n = 0;
            for i in older {
                let is_held = projects[i].id.as_str() == open_project;
                if o.older_open || is_held { order.push((i, true)); }
                if o.older_open || !is_held { older_n += 1; }
            }
            let mut by_id = crate::state::FastMap::with_capacity_and_hasher(order.len(), Default::default());
            for &(i, quiet) in &order { by_id.insert(projects[i].id.clone(), (i, quiet)); }
            (projects, order, by_id, older_n)
        };
        let d = std::sync::Arc::new(PlanData { tree, projects, order, by_id, older_n });
        if let Ok(mut cache) = PLAN_CACHE.lock() {
            if cache.len() >= PLAN_CACHE_CAP {
                cache.remove(0);
            }
            cache.push(PlanCacheEntry {
                key: cache_key,
                valid_from: o.now,
                valid_until,
                data: std::sync::Arc::clone(&d),
            });
        }
        d
    };
    let approvals: crate::state::FastSet<&str> = if st.ask_data.is_empty() {
        crate::state::FastSet::default()
    } else {
        st.ask_data.iter().filter(|a| a.2 == "approval").map(|a| a.1.as_str()).collect()
    };
    if active_only {
        return Plan {
            st,
            o,
            data,
            swarms_by_proj: Default::default(),
            has_arch_open: false,
            selected_ancestors: Vec::new(),
            approvals,
        };
    }
    let mut swarms_by_proj: crate::state::FastMap<&str, Vec<(&String, &crate::state::RoomNav)>> = crate::state::FastMap::default();
    if st.pebble.has_live_swarm() {
        for rid in st.pebble.live_swarm_ids() {
            if let Some((id, r)) = st.rooms_nav.get_key_value(rid) {
                if r.swarm_live() && !swarm_settled(st, id, r) {
                    swarms_by_proj.entry(r.project.as_str()).or_default().push((id, r));
                }
            }
        }
    }
    let has_arch_open = !o.open.is_empty() && o.open.iter().any(|k| k.starts_with("arch:"));
    let mut selected_ancestors: Vec<&str> = Vec::new();
    if !data.tree.kids_by.is_empty() && !o.selected.is_empty() {
        let mut cur = o.selected;
        for _ in 0..64 {
            if cur.is_empty() { break }
            let p = display_parent(st, cur);
            if p.is_empty() { break }
            selected_ancestors.push(p);
            cur = p;
        }
    }
    Plan { st, o, data, swarms_by_proj, has_arch_open, selected_ancestors, approvals }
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
            if let Some(k) = self.data.tree.kids_by.get(x) { stack.extend(k.iter().map(|(cid, _)| cid.as_str())); }
        }
        false
    }
    /// Whether the search finds a thread of this project on any shelf, folded ones too.
    pub fn has_hit(&self, id: &str) -> bool {
        self.find(id).map_or(false, |(p, _)| [p.sh.pinned.as_slice(), p.sh.active.as_slice(), p.sh.snoozed.as_slice(), p.sh.settled.as_slice(), p.sh.hidden.as_slice()].iter().any(|v| v.iter().any(|t| self.tree_hit(t.as_str()))))
    }
    /// Scratch chats (Legacy.live, Legacy.history): `(rows, history)`. A chat that wants attention always has its row; the rest show when the group is open or a search finds them.
    /// `history` is the rest as `{id, title}`, newest first: what the group counts and the palette jumps to. No row starts a thread: only what exists is listed.
    pub fn legacy(&self, open: bool) -> (Vec<Value>, Vec<Value>) {
        let (st, o) = (self.st, self.o);
        let (mut rows, mut history) = (vec![], vec![]);
        for (id, t, live) in scratch_chats(st, o.now, o.selected) {
            if !live { if history.len() < JUMP_MAX { history.push(json!({"id": q(o, id), "title": t.title})); } }
            if !word_hit(&t.title, o.query) || !(live || open) { continue }
            let r = Row { id, t, depth: 0, expanded: false, children: self.data.tree.kids_by.get(id).map_or(0, |k| k.len()) };
            let mut j = thread_json(st, o, &r, 0, 0); j["project"] = json!(NO_PROJECT); rows.push(j);
        }
        (rows, history)
    }
    /// How many projects are in the Older group (no live thread, quiet for more than QUIET_DAYS): drawn only once it is opened
    pub fn older_count(&self) -> usize { self.data.older_n }
    pub fn ids(&self) -> Vec<&str> { self.data.order.iter().map(|(i,_)|self.data.projects[*i].id.as_str()).collect() }
    /// Where a listed project stands among other machines' projects (`merge_ordered`): its group (0 live, 1 quiet, 2 older), then its
    /// last move, newest first; None when it is not listed. (Within one machine its own order stands: manual keys, then creation.)
    pub fn place(&self, id: &str) -> Option<(u8, std::cmp::Reverse<u64>)> {
        let (p, _) = self.find(id)?;
        let live = !(p.sh.pinned.is_empty() && p.sh.active.is_empty() && p.sh.snoozed.is_empty());
        Some((if live { 0 } else if p.latest.saturating_add(QUIET_DAYS) > self.o.now { 1 } else { 2 }, std::cmp::Reverse(p.latest)))
    }
    /// Next timestamp when `id`'s quiet/older classification could change (or `u64::MAX` if already past `QUIET_DAYS`).
    pub fn quiet_expiry(&self, id: &str) -> u64 {
        let Some((p, _)) = self.find(id) else { return u64::MAX };
        let q_exp = p.latest.saturating_add(QUIET_DAYS);
        if q_exp > self.o.now { q_exp } else { u64::MAX }
    }
    fn find(&self,id: &str) -> Option<(&PlannedOwned,bool)> {
        self.data.by_id.get(id).map(|&(i, quiet)| (self.data.projects[i].as_ref(), quiet))
    }
    pub fn list_count(&self,ids: &[&str]) -> usize {
        let has_open = !self.o.open.is_empty();
        ids.iter().filter_map(|id|self.find(id)).map(|(p,_)| {
            usize::from(!p.sh.pinned.is_empty() || !p.sh.active.is_empty()) + usize::from(!p.sh.snoozed.is_empty())
                + usize::from(has_open && self.o.open.contains(p.id.as_str()) && !p.sh.settled.is_empty())
                + usize::from(self.has_arch_open && !p.sh.hidden.is_empty() && self.o.open.contains(&format!("arch:{}",p.id)))
        }).sum()
    }
    /// Build only the rows selected by `choose` (indices into each list of visible tree identities).
    /// The chooser owns paging, not order/group/tree semantics. A hidden shelf offers an empty list.
    #[cfg(test)]
    pub fn project(&self,id: &str,choose: &mut dyn FnMut(&str,&[&str])->(Vec<usize>,Value)) -> Option<Value> {
        self.project_with_vu(id, choose, None)
    }
    pub fn project_with_vu(&self,id: &str,choose: &mut dyn FnMut(&str,&[&str])->(Vec<usize>,Value), mut vu_out: Option<(&mut u64, &mut u64)>) -> Option<Value> {
        use std::sync::OnceLock;
        static PROJECT_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        let (p,quiet)=self.find(id)?; let st=self.st; let o=self.o; let sh=&p.sh;
        let meta=&st.projects[id];
        #[inline]
        fn ago_next(now: u64, at: u64) -> u64 {
            let s = now.saturating_sub(at);
            if s < 60 {
                at.saturating_add(60)
            } else if s < 3600 {
                at.saturating_add((s / 60 + 1) * 60)
            } else if s < 86400 {
                at.saturating_add((s / 3600 + 1) * 3600)
            } else {
                at.saturating_add((s / 86400 + 1) * 86400)
            }
        }
        let mut base_vu_acc = u64::MAX;
        let mut swarm_vu_acc = u64::MAX;
        let track_vu = vu_out.is_some();
        // a search that only the project's threads answer shows those threads, wherever they stand; one its name answers shows the project as it is
        let narrow=!o.query.is_empty() && !fuzzy_hit(&meta.title,o.query);
        let mut live: Vec<&str> = Vec::with_capacity(sh.pinned.len()+sh.active.len());
        live.extend(sh.pinned.iter().map(String::as_str));
        live.extend(sh.active.iter().map(String::as_str));
        let snoozed_refs: Vec<&str> = sh.snoozed.iter().map(String::as_str).collect();
        let settled_open = !o.open.is_empty() && o.open.contains(id);
        let arch_open = self.has_arch_open && o.open.contains(&format!("arch:{id}"));
        let (arch, arch_count): (Vec<&str>, usize) = if sh.hidden.is_empty() {
            (Vec::new(), 0)
        } else if arch_open || narrow {
            let mut a: Vec<(&str, u64)> = sh.hidden.iter().map(String::as_str)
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
            (vec![], sh.hidden.iter().filter(|id| st.threads[id.as_str()].archived && !st.threads[id.as_str()].deleted).count())
        };
        let settled_roots: Vec<&str> = if (settled_open || narrow) && !p.settled_sorted {
            let mut pairs: Vec<(&str, u64)> = sh.settled.iter().map(|tid| (tid.as_str(), st.threads[tid.as_str()].settled_at)).collect();
            pairs.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
            pairs.into_iter().map(|(tid, _)| tid).collect()
        } else if settled_open || narrow {
            sh.settled.iter().map(String::as_str).collect()
        } else {
            Vec::new()
        };
        let swarms = match self.swarms_by_proj.get(id) {
            Some(v) => {
                if track_vu {
                    for &(_, r) in v {
                        if r.last > 0 {
                            let nt = ago_next(o.now, r.last);
                            if nt > o.now && nt < swarm_vu_acc { swarm_vu_acc = nt; }
                        }
                    }
                }
                let mut list = v.clone();
                swarm_rows_from(st, o, &mut list)
            }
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
        let proj_has_expanded = p.proj_has_kid && (st.pebble.has_any_thread_tree_override()
            || self.selected_ancestors.first().is_some_and(|&anc| st.threads.get(anc).is_some_and(|t| t.project == id)));
        let flat_fast = !narrow && !proj_has_expanded;
        let has_snooze = !st.snooze_until.is_empty();
        for (kind,page,roots,enabled) in [("threads","threadsPage",live.as_slice(),true),("snoozed","snoozedPage",snoozed_refs.as_slice(),true),
            ("settled","settledPage",settled_roots.as_slice(),settled_open),("archived","archivedPage",arch.as_slice(),arch_open)] {
            if !(enabled || narrow) || roots.is_empty() {
                let (_, pager) = choose(kind, &[]);
                project[page] = pager;
                continue;
            }
            if flat_fast {
                let (indices, pager) = choose(kind, roots);
                let values: Vec<Value> = indices.into_iter().filter_map(|i| roots.get(i).copied()).filter_map(|tid| {
                    let t = st.threads.get(tid)?;
                    if track_vu && t.activity > 0 {
                        let nt = ago_next(o.now, t.activity);
                        if nt > o.now && nt < base_vu_acc { base_vu_acc = nt; }
                    }
                    let children = if p.proj_has_kid { self.data.tree.kids_by.get(tid).map_or(0, Vec::len) } else { 0 };
                    let r = Row { id: tid, t, depth: 0, expanded: false, children };
                    let until = if has_snooze && (t.pebble_bits & crate::state::PB_SNOOZE) != 0 { st.snooze_until.get(tid).copied().unwrap_or(0) } else { 0 };
                    let shelf = match shelf_at(t, until, o.now) { Shelf::Settled => 1, Shelf::Snoozed => 2, Shelf::Hidden => 3, _ => 0 };
                    Some(thread_json_pre(st, o, &r, shelf, until, Some(&self.approvals)))
                }).collect();
                project[kind] = Value::Array(values);
                project[page] = pager;
                continue;
            }
            let mut rows = tree_rows_pre_owned(st, roots, &self.data.tree.kids_by, &self.selected_ancestors);
            if narrow { rows.retain(|r|r.id==o.selected || self.tree_hit(r.id)); }
            if narrow && !rows.is_empty() { match kind { "settled"=>project["open"]=json!(true), "archived"=>project["archOpen"]=json!(true), _=>{} } }
            // a search counts what it found on a folded shelf, not the whole shelf
            if narrow { let n=rows.iter().filter(|r|r.depth==0).count(); match kind { "settled"=>{ project["settledCount"]=json!(n); project["shelf"]=json!(format!("Settled {n}")); }, "archived"=>project["archivedCount"]=json!(n), _=>{} } }
            let ids: Vec<&str>=rows.iter().map(|r|r.id).collect();
            let (indices,pager)=choose(kind,&ids);
            let values: Vec<Value>=indices.into_iter().filter_map(|i|rows.get(i)).map(|r| {
                if track_vu && r.t.activity > 0 {
                    let nt = ago_next(o.now, r.t.activity);
                    if nt > o.now && nt < base_vu_acc { base_vu_acc = nt; }
                }
                let until=if has_snooze && (r.t.pebble_bits & crate::state::PB_SNOOZE) != 0 { st.snooze_until.get(r.id).copied().unwrap_or(0) } else { 0 };
                let shelf=match shelf_at(r.t,until,o.now) { Shelf::Settled=>1,Shelf::Snoozed=>2,Shelf::Hidden=>3,_=>0 };
                thread_json_pre(st,o,r,shelf,until,Some(&self.approvals))
            }).collect();
            project[kind]=Value::Array(values); project[page]=pager;
        }
        if let Some((bvu, svu)) = vu_out.as_mut() {
            if base_vu_acc < **bvu { **bvu = base_vu_acc; }
            if swarm_vu_acc < **svu { **svu = swarm_vu_acc; }
        }
        Some(project)
    }
}

impl Plan<'_> {
    /// Urg.display: how much a thread waits on the person (higher first): an approval, a question, a failure, a finished or stopped turn, work, idle; pinned ahead within each; a stall above all.
    fn urgency(&self, id: &str, t: &Thread) -> u64 {
        let pin = u64::from(t.pinned);
        if self.st.pebble.is_stalled(id) { return 12 + pin }
        let n = signal::of_thread_ref(self.st, id, t);
        let word = signal::shown_k(signal::dot_name(signal::name(n), t.turn, t.pending), t.turn, t.pending);
        // a waiting approval (a permission or an approval ask: Side.want's word) above a question
        let rank = match word {
            "blocked" => {
                let is_app = if self.st.pebble.has_open_ask(id) {
                    self.approvals.contains(id)
                } else {
                    t.pending > 0
                };
                if is_app { 8 } else { 7 }
            }
            "failed" => 6,
            "finished" => 5,
            "stopped" => 4,
            "active" | "waiting" => 2,
            _ => 0,
        };
        rank * 2 + pin
    }
    /// `active` with each row's sort key, so the rows of several machines go in one order (`ActiveKey`, smaller first).
    #[cfg(test)]
    pub fn active_keyed(&self, keep: &dyn Fn(&str, &str) -> bool) -> (Vec<(ActiveKey, Value)>, Vec<(ActiveKey, Value)>) {
        let (l, f, _) = self.active_keyed_opt(keep, true);
        (l, f)
    }
    /// Like `active_keyed`, but when `want_faded` is false (e.g. `active-settled` fold is closed and query is empty),
    /// only counts recently-settled rows without sorting or building their JSON objects.
    pub fn active_keyed_opt(&self, keep: &dyn Fn(&str, &str) -> bool, want_faded: bool) -> (Vec<(ActiveKey, Value)>, Vec<(ActiveKey, Value)>, usize) {
        let (st, o) = (self.st, self.o);
        let mut live: Vec<(u64, u64, &str, &str)> = vec![];
        let mut faded: Vec<(u64, &str, &str)> = vec![];
        let mut faded_count = 0usize;
        for p in &self.data.projects {
            let ptitle = st.projects[p.id.as_str()].title.as_str();
            for id in p.sh.pinned.iter().chain(p.sh.active.iter()) {
                let t = &st.threads[id.as_str()];
                if keep(&t.title, ptitle) { live.push((self.urgency(id.as_str(), t), t.activity, id.as_str(), p.id.as_str())); }
            }
            for id in p.sh.settled.iter() {
                let t = &st.threads[id.as_str()];
                if t.settled_at.saturating_add(QUIET_DAYS) > o.now && keep(&t.title, ptitle) {
                    faded_count += 1;
                    if want_faded {
                        faded.push((t.settled_at, id.as_str(), p.id.as_str()));
                    }
                }
            }
        }
        live.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(b.2)));
        if want_faded {
            faded.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        }
        let row = |id: &str, pid: &str, shelf: u8| {
            let t = &st.threads[id]; let kids = self.data.tree.kids_by.get(id).map_or(0, |k| k.len());
            let r = Row { id, t, depth: 0, expanded: false, children: kids };
            let mut j = thread_json_pre(st, o, &r, shelf, 0, Some(&self.approvals));
            if let Some(m) = j.as_object_mut() {
                m.insert("project".into(), Value::String(st.projects[pid].title.clone()));
                m.insert("projectId".into(), Value::String(q(o, pid)));
                m.insert("faded".into(), Value::Bool(shelf == 1));
            }
            j
        };
        use std::cmp::Reverse;
        let live_out = live.iter().map(|(u, a, id, pid)| ((Reverse(*u), Reverse(*a)), row(id, pid, 0))).collect();
        let faded_out = if want_faded {
            faded.iter().map(|(at, id, pid)| ((Reverse(0), Reverse(*at)), row(id, pid, 1))).collect()
        } else {
            Vec::new()
        };
        (live_out, faded_out, faded_count)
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
#[cfg(test)]
pub fn projects(st: &State, o: &Opts) -> Vec<Value> {
    let plan=plan(st,o);
    let kids_ref: crate::state::FastMap<&str, Vec<(&str, u64)>> = plan.data.tree.kids_by.iter()
        .map(|(k, v)| (k.as_str(), v.iter().map(|(cid, cr)| (cid.as_str(), *cr)).collect()))
        .collect();
    plan.data.order.iter().map(|(i,quiet)| {
        let p=&plan.data.projects[*i];
        let sh = Shelves {
            pinned: p.sh.pinned.iter().map(String::as_str).collect(),
            active: p.sh.active.iter().map(String::as_str).collect(),
            settled: p.sh.settled.iter().map(String::as_str).collect(),
            hidden: p.sh.hidden.iter().map(String::as_str).collect(),
            snoozed: p.sh.snoozed.iter().map(String::as_str).collect(),
        };
        project_json(st,o,p.id.as_str(),&sh,&kids_ref,*quiet)
    }).collect()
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
    #[test] fn a_child_thread_hangs_under_its_parent_when_the_parent_is_open() {
        let s = fold(&[PC, &tc("a", 11), &tc("b", 12), r#"{"$":"SettingSet","key":"thread.parent.b","value":"a","at":13}"#, r#"{"$":"SettingSet","key":"thread.tree.a","value":"1","at":14}"#]);
        let open = HashSet::new(); let v = projects(&s, &opts(&open, 100));
        let rows = v[0]["threads"].as_array().unwrap(); assert_eq!(rows.len(), 2); assert_eq!((rows[0]["id"].as_str().unwrap(), rows[0]["children"].as_u64().unwrap()), ("h|a", 1)); assert_eq!((rows[1]["id"].as_str().unwrap(), rows[1]["depth"].as_u64().unwrap()), ("h|b", 1));
    }

    #[test] fn plan_for_mode_closed_with_trees_matches_full_plan() {
        let mut lines: Vec<String> = vec![PC.into()];
        // Active parent + settled child (root promoted to active, must NOT count in settled)
        lines.push(tc("p_act", 50));
        lines.push(tc("c_set", 40));
        lines.push(r#"{"$":"ThreadSettled","id":"c_set","manual":true,"at":45}"#.into());
        lines.push(r#"{"$":"SettingSet","key":"thread.parent.c_set","value":"p_act","at":46}"#.into());
        // Settled parent + 2 settled children (all collapse to 1 settled root)
        lines.push(tc("p_set", 30));
        lines.push(tc("c_set1", 31));
        lines.push(tc("c_set2", 32));
        lines.push(r#"{"$":"ThreadSettled","id":"p_set","manual":true,"at":35}"#.into());
        lines.push(r#"{"$":"ThreadSettled","id":"c_set1","manual":true,"at":36}"#.into());
        lines.push(r#"{"$":"ThreadSettled","id":"c_set2","manual":true,"at":37}"#.into());
        lines.push(r#"{"$":"SettingSet","key":"thread.parent.c_set1","value":"p_set","at":38}"#.into());
        lines.push(r#"{"$":"SettingSet","key":"thread.parent.c_set2","value":"p_set","at":39}"#.into());
        // 30 standalone settled threads
        for i in 0..30u64 {
            let tid = format!("s_{i:02}");
            lines.push(tc(&tid, 10 + i));
            lines.push(format!(r#"{{"$":"ThreadSettled","id":"{tid}","manual":true,"at":{}}}"#, 20 + i));
        }
        let s = fold(&lines.iter().map(String::as_str).collect::<Vec<_>>());
        let open = HashSet::new();
        let o = opts(&open, 100);
        let full = plan_for_mode(&s, &o, true);
        let fast = plan_for_mode(&s, &o, false);
        assert_eq!(full.ids(), fast.ids());
        let mut choose = |_k: &str, ids: &[&str]| ((0..ids.len()).collect::<Vec<_>>(), Value::Null);
        let j_full = full.project("p1", &mut choose).unwrap();
        let j_fast = fast.project("p1", &mut choose).unwrap();
        assert_eq!(j_fast, j_full, "plan_for_mode(false) must match plan_for_mode(true) identically");
        // 1 settled tree root (`p_set`) + 30 standalone settled threads = 31
        assert_eq!(j_fast["settledCount"].as_u64(), Some(31));
    }

    #[test]
    fn plan_for_mode_hidden_runs_and_deleted_latest_parity() {
        let now = 2_000_000_000u64;
        let old = now - QUIET_DAYS - 10_000;
        let recent = now - 3600;
        let mut st = State::new();
        // p_del: old project whose only recent touch is a DELETED visible thread -> must stay quiet (not older!)
        st.apply(&json!({"$":"ProjectCreated","id":"p_del","title":"Deleted Latest","root":"/r/d","at":old}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_old","project":"p_del","title":"Old","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":old}));
        st.apply(&json!({"$":"ThreadSettled","id":"t_old","manual":true,"at":old + 1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_del","project":"p_del","title":"Deleted Recent","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":recent}));
        st.apply(&json!({"$":"ThreadDeleted","id":"t_del","at":recent + 1}));
        // p_run: old project whose only recent touch is a hidden mailroom run -> must stay older!
        st.apply(&json!({"$":"ProjectCreated","id":"p_run","title":"Run Only","root":"/r/r","at":old}));
        st.apply(&json!({"$":"ThreadCreated","id":"run1-1","project":"p_run","title":"Hidden Run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":recent}));
        st.apply(&json!({"$":"RunSet","thread":"run1-1","bot":"b1","conv":"c1","mail":"m1","at":recent}));
        // Also test post-rebuild parity
        let open = HashSet::new();
        let o = opts(&open, now);
        let (inc_ids, inc_older) = {
            let p_inc = plan_for_mode(&st, &o, false);
            assert!(p_inc.ids().contains(&"p_del"), "deleted visible thread must keep p_del out of older");
            assert!(!p_inc.ids().contains(&"p_run"), "hidden run must not keep p_run out of older");
            assert_eq!(p_inc.older_count(), 1);
            (p_inc.ids().into_iter().map(str::to_string).collect::<Vec<_>>(), p_inc.older_count())
        };
        st.rebuild_pebble_index();
        let p_reb = plan_for_mode(&st, &o, false);
        assert_eq!(inc_ids, p_reb.ids().into_iter().map(str::to_string).collect::<Vec<_>>());
        assert_eq!(inc_older, p_reb.older_count());
    }

    #[test]
    fn plan_for_mode_tree_flat_fast_and_lazy_sort_parity() {
        let now = 2_000_000_000u64;
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/r/a","at":now - 5000}));
        st.apply(&json!({"$":"ThreadCreated","id":"root","project":"p1","title":"Root","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now - 100}));
        // Two live children created out of id order + one deleted child + one cycle pair
        st.apply(&json!({"$":"ThreadCreated","id":"c_late","project":"p1","title":"Late","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now - 50}));
        st.apply(&json!({"$":"ThreadCreated","id":"c_early","project":"p1","title":"Early","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now - 80}));
        st.apply(&json!({"$":"ThreadCreated","id":"c_del","project":"p1","title":"Deleted","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now - 60}));
        st.apply(&json!({"$":"ThreadDeleted","id":"c_del","at":now - 55}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.c_late","value":"root","at":now - 49}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.c_early","value":"root","at":now - 48}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.c_del","value":"root","at":now - 47}));
        // Cycle: cyc1 <-> cyc2 must both remain roots (chain_ok_from_parent == false)
        st.apply(&json!({"$":"ThreadCreated","id":"cyc1","project":"p1","title":"Cyc1","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now - 40}));
        st.apply(&json!({"$":"ThreadCreated","id":"cyc2","project":"p1","title":"Cyc2","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now - 39}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.cyc1","value":"cyc2","at":now - 38}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.cyc2","value":"cyc1","at":now - 37}));
        let open = HashSet::new();
        let o_unexp = Opts { hub: "h", now, selected: "root", open: &open, older_open: false, query: "" };
        let p_unexp = plan_for_mode(&st, &o_unexp, false);
        let mut choose = |_k: &str, ids: &[&str]| ((0..ids.len()).collect::<Vec<_>>(), Value::Null);
        let proj_unexp = p_unexp.project("p1", &mut choose).unwrap();
        let ths = proj_unexp["threads"].as_array().unwrap();
        let root_row = ths.iter().find(|r| r["id"] == "h|root").unwrap();
        assert_eq!(root_row["children"], 2, "deleted child excluded; 2 live children counted");
        assert!(ths.iter().any(|r| r["id"] == "h|cyc1") && ths.iter().any(|r| r["id"] == "h|cyc2"), "cycle members remain roots");
        // Now expand root via selected child `c_late`: children must be sorted by (created, id): c_early before c_late
        let o_exp = Opts { hub: "h", now, selected: "c_late", open: &open, older_open: false, query: "" };
        let p_exp = plan_for_mode(&st, &o_exp, false);
        let proj_exp = p_exp.project("p1", &mut choose).unwrap();
        let ids_exp: Vec<&str> = proj_exp["threads"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        let r_pos = ids_exp.iter().position(|&x| x == "h|root").unwrap();
        assert_eq!(&ids_exp[r_pos + 1..r_pos + 3], &["h|c_early", "h|c_late"], "expanded children sorted by (created, id)");
    }

    #[test]
    fn plan_for_active_mode_and_active_keyed_opt_parity() {
        let now = 2_000_000_000u64;
        let mut st = State::new();
        for pi in 0..5usize {
            let pid = format!("p{pi}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Proj {pi}"),"root":format!("/r/p{pi}"),"at":now - 500_000}));
            // Live active thread
            st.apply(&json!({"$":"ThreadCreated","id":format!("a{pi}"),"project":pid,"title":format!("Active {pi}"),"at":now - 100 - pi as u64}));
            // Pinned thread
            st.apply(&json!({"$":"ThreadCreated","id":format!("pin{pi}"),"project":pid,"title":format!("Pinned {pi}"),"at":now - 200 - pi as u64}));
            st.apply(&json!({"$":"ThreadPinned","id":format!("pin{pi}"),"pinned":true,"at":now - 150}));
            // Recently settled thread (within QUIET_DAYS)
            st.apply(&json!({"$":"ThreadCreated","id":format!("rs{pi}"),"project":pid,"title":format!("RecentSettled {pi}"),"at":now - 1000}));
            st.apply(&json!({"$":"ThreadSettled","id":format!("rs{pi}"),"manual":true,"at":now - 500 - pi as u64}));
            // Old settled thread (older than QUIET_DAYS)
            st.apply(&json!({"$":"ThreadCreated","id":format!("os{pi}"),"project":pid,"title":format!("OldSettled {pi}"),"at":now - 400_000}));
            st.apply(&json!({"$":"ThreadSettled","id":format!("os{pi}"),"manual":true,"at":now - 350_000}));
        }
        // Approval ask on a0, question ask on a1, subthread under a2
        st.apply(&json!({"$":"AskOpened","id":"ask1","thread":"a0","kind":"approval","tool":"Bash","detail":"ls","at":now - 10}));
        st.apply(&json!({"$":"AskOpened","id":"ask2","thread":"a1","kind":"question","tool":"","detail":"?","at":now - 10}));
        st.apply(&json!({"$":"ThreadCreated","id":"kid2","project":"p2","title":"Kid","at":now - 50}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.kid2","value":"a2","at":now - 49}));

        let open = HashSet::new();
        let o = Opts { hub: "h", now, selected: "a0", open: &open, older_open: false, query: "" };
        let keep = |_t: &str, _p: &str| true;
        let full = plan(&st, &o);
        let active = plan_for_active_mode(&st, &o);

        let (exp_live, exp_faded) = full.active_keyed(&keep);
        let (got_live_open, got_faded_open, got_count_open) = active.active_keyed_opt(&keep, true);
        let (got_live_closed, got_faded_closed, got_count_closed) = active.active_keyed_opt(&keep, false);

        assert_eq!(got_live_open, exp_live);
        assert_eq!(got_faded_open, exp_faded);
        assert_eq!(got_count_open, exp_faded.len());
        assert_eq!(got_live_closed, exp_live);
        assert!(got_faded_closed.is_empty());
        assert_eq!(got_count_closed, exp_faded.len());
        assert_eq!(active.legacy(false), full.legacy(false));
        assert_eq!(active.legacy(true), full.legacy(true));
    }

    /// Run with: `scripts/cargo-q test --release --offline --bin backplane-hub perf_bench_active_mode_plan_14k -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn perf_bench_active_mode_plan_14k() {
        let now = 1_780_000_000u64;
        let mut st = State::new();
        let n_projs = 109usize;
        for pi in 0..n_projs {
            let pid = format!("p{pi:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:03}"),"root":format!("/home/user/proj-{pi:03}"),"at":now - 86_400 * (pi as u64 + 1)}));
        }
        let mut tid_seq = 0usize;
        for ti in 0..9_085usize {
            tid_seq += 1;
            let pi = ti % n_projs;
            let pid = format!("p{pi:03}");
            let tid = format!("t{tid_seq:05}");
            let at = now.saturating_sub(60 * ((ti / n_projs) as u64 + 1) + (pi as u64) * 1800);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {tid_seq}"),"at":at}));
            if ti >= n_projs * 2 {
                // Mix of recently-settled (within QUIET_DAYS) and older settled threads
                let sat = if ti < n_projs * 10 { now - 3600 - (ti as u64) } else { now - 400_000 - (ti as u64) };
                st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":sat}));
            }
        }
        st.rebuild_pebble_index();
        let open = HashSet::new();
        let o = Opts { hub: "h1", now, selected: "t00001", open: &open, older_open: false, query: "" };
        let keep = |_t: &str, _p: &str| true;
        let iters = 20usize;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let p = plan_for_mode(&st, &o, true);
            std::hint::black_box(p.active_keyed(&keep));
        }
        let old_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let p = plan_for_active_mode(&st, &o);
            std::hint::black_box(p.active_keyed_opt(&keep, false));
        }
        let new_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH ACTIVE MODE PLAN + ACTIVE_KEYED (109p, 9.1k threads, settled closed):\n\
             - old (plan_for_mode(true) + active_keyed):           {old_ms:.3} ms\n\
             - new (plan_for_active_mode + active_keyed_opt(off)): {new_ms:.3} ms ({:.2}x faster)",
            old_ms / new_ms.max(0.0001),
        );
    }

    #[test]
    fn plan_rev_and_plan_cache_parity_across_swarm_churn_and_modes() {
        let _guard = plan_cache_test_lock();
        let now = 1_780_000_000u64;
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/tmp/alpha","at":now - 10_000}));
        st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Beta","root":"/tmp/beta","at":now - 500_000}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_pin","project":"p1","title":"Pinned","at":now - 5000}));
        st.apply(&json!({"$":"ThreadPinned","id":"t_pin","pinned":true,"at":now - 4900}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_act","project":"p1","title":"Active","at":now - 4000}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_kid","project":"p1","title":"Subthread","at":now - 3900}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.t_kid","value":"t_act","at":now - 3900}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_rec","project":"p1","title":"Recent settled","at":now - 3000}));
        st.apply(&json!({"$":"ThreadSettled","id":"t_rec","manual":true,"at":now - 2000}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_old","project":"p2","title":"Old settled","at":now - 400_000}));
        st.apply(&json!({"$":"ThreadSettled","id":"t_old","manual":true,"at":now - 350_000}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_snz","project":"p1","title":"Snoozed","at":now - 2500}));
        st.apply(&json!({"$":"ThreadSnoozed","id":"t_snz","until":now + 300,"at":now - 2400}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_sw","project":"p1","title":"Swarm member","at":now - 1000}));
        st.apply(&json!({"$":"RoomSet","id":"r_sw","name":"Swarm 1","kind":"swarm","project":"p1","state":"active","members":"thread:t_sw","at":now - 900}));
        st.rebuild_pebble_index();

        let check_parity = |st: &State, ts: u64| {
            let open_p1 = HashSet::from(["p1".to_string()]);
            let open_empty = HashSet::new();
            for (open, older_open, query) in [
                (&open_empty, false, ""),
                (&open_p1, false, ""),
                (&open_empty, true, ""),
                (&open_empty, false, "Subthread"),
            ] {
                let o = Opts { hub: "h1", now: ts, selected: "t_act", open, older_open, query };
                // Warm (possibly cached) vs cold (cache cleared)
                let p_warm = plan_for_mode(st, &o, false);
                let ids_warm = p_warm.ids().into_iter().map(str::to_string).collect::<Vec<_>>();
                let older_warm = p_warm.older_count();
                let projs_warm: Vec<Value> = ids_warm.iter().filter_map(|pid| {
                    p_warm.project(pid, &mut |_, ids| ((0..ids.len()).collect(), json!({"total": ids.len()})))
                }).collect();
                let a_warm = plan_for_active_mode(st, &o);
                let (al_warm, af_warm, ac_warm) = a_warm.active_keyed_opt(&|_, _| true, true);

                clear_plan_caches();
                let p_cold = plan_for_mode(st, &o, false);
                let ids_cold = p_cold.ids().into_iter().map(str::to_string).collect::<Vec<_>>();
                let older_cold = p_cold.older_count();
                let projs_cold: Vec<Value> = ids_cold.iter().filter_map(|pid| {
                    p_cold.project(pid, &mut |_, ids| ((0..ids.len()).collect(), json!({"total": ids.len()})))
                }).collect();
                let a_cold = plan_for_active_mode(st, &o);
                let (al_cold, af_cold, ac_cold) = a_cold.active_keyed_opt(&|_, _| true, true);

                assert_eq!(ids_warm, ids_cold);
                assert_eq!(older_warm, older_cold);
                assert_eq!(projs_warm, projs_cold);
                assert_eq!(al_warm, al_cold);
                assert_eq!(af_warm, af_cold);
                assert_eq!(ac_warm, ac_cold);
            }
        };

        // Prime caches
        check_parity(&st, now);

        // Events that MUST NOT bump plan_rev (swarm churn, assistant messages, RoomPosted, autosettle, liveness, summary, asks, rename)
        let pr0 = st.plan_rev;
        let tr0 = st.tree_rev;
        st.apply(&json!({"$":"TurnChanged","thread":"t_sw","state":"running","at":now - 50}));
        st.apply(&json!({"$":"MessagePosted","thread":"t_act","role":"assistant","text":"done","at":now - 40}));
        st.apply(&json!({"$":"RoomPosted","room":"r_sw","id":"rp1","from":"t_sw","text":"update","at":now - 30}));
        st.apply(&json!({"$":"SettingSet","key":"autosettle.output.t_act","value":"finished","at":now - 25}));
        st.apply(&json!({"$":"SettingSet","key":"liveness.t_act","value":"{\"stalled\":true,\"reason\":\"slow\"}","at":now - 20}));
        st.apply(&json!({"$":"SettingSet","key":"summary.t_act","value":"summary text","at":now - 15}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.visit.p1","value":now.to_string(),"at":now - 10}));
        st.apply(&json!({"$":"AskOpened","id":"a1","thread":"t_act","kind":"approval","at":now - 5}));
        st.apply(&json!({"$":"ThreadRenamed","id":"t_act","title":"Active Renamed","at":now - 4}));
        assert_eq!(st.plan_rev, pr0, "swarm/assistant/room/setting churn must not bump plan_rev");
        assert_eq!(st.tree_rev, tr0, "non-tree events must not bump tree_rev");
        // Warm cache (hit via unchanged plan_rev) must still match cold rebuild byte-for-byte!
        check_parity(&st, now);

        // Snooze expiry boundary: cache must automatically expire at `now + 300`
        check_parity(&st, now + 300);

        // Mutations that MUST bump plan_rev
        let pr1 = st.plan_rev;
        st.apply(&json!({"$":"ThreadSettled","id":"t_act","manual":true,"at":now + 301}));
        assert_ne!(st.plan_rev, pr1, "ThreadSettled must bump plan_rev");
        check_parity(&st, now + 301);
    }

    #[test]
    fn plan_proj_has_kid_fast_active_and_proj_cache_parity() {
        let _guard = plan_cache_test_lock();
        clear_plan_caches();
        set_plan_proj_cache_disabled(false);
        let mut st = State::new();
        let now = 10_000_000u64;
        st.apply(&json!({"$":"ProjectCreated","id":"p_kid","title":"HasKids","root":"/w/k","at":now - 5_000_000}));
        st.apply(&json!({"$":"ProjectCreated","id":"p_plain","title":"Plain","root":"/w/p","at":now - 5_000_000}));
        // 1. Old settled root with an active child (rolls up to Active!)
        st.apply(&json!({"$":"ThreadCreated","id":"r_old_act_kid","project":"p_kid","title":"OldRootActKid","at":now - 2_000_000}));
        st.apply(&json!({"$":"ThreadSettled","id":"r_old_act_kid","manual":true,"at":now - 1_900_000}));
        st.apply(&json!({"$":"ThreadCreated","id":"c_act","project":"p_kid","title":"ActiveKid","at":now - 500}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.c_act","value":"r_old_act_kid","at":now - 490}));
        // 2. Old settled root with a pinned child (rolls up to Pinned!)
        st.apply(&json!({"$":"ThreadCreated","id":"r_old_pin_kid","project":"p_kid","title":"OldRootPinKid","at":now - 2_000_000}));
        st.apply(&json!({"$":"ThreadSettled","id":"r_old_pin_kid","manual":true,"at":now - 1_900_000}));
        st.apply(&json!({"$":"ThreadCreated","id":"c_pin","project":"p_kid","title":"PinnedKid","at":now - 400}));
        st.apply(&json!({"$":"ThreadPinned","id":"c_pin","pinned":true,"at":now - 390}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.c_pin","value":"r_old_pin_kid","at":now - 380}));
        // 3. Recently settled root with an old settled child
        st.apply(&json!({"$":"ThreadCreated","id":"r_rec_set","project":"p_kid","title":"RecentSettledRoot","at":now - 10_000}));
        st.apply(&json!({"$":"ThreadSettled","id":"r_rec_set","manual":true,"at":now - 5_000}));
        st.apply(&json!({"$":"ThreadCreated","id":"c_old_set","project":"p_kid","title":"OldSettledKid","at":now - 2_000_000}));
        st.apply(&json!({"$":"ThreadSettled","id":"c_old_set","manual":true,"at":now - 1_800_000}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.c_old_set","value":"r_rec_set","at":now - 1_700_000}));
        // 4. Snoozed root with recent settled_at and an old settled child (edge case!)
        st.apply(&json!({"$":"ThreadCreated","id":"r_snz_rec","project":"p_kid","title":"SnoozedRoot","at":now - 10_000}));
        st.apply(&json!({"$":"ThreadSettled","id":"r_snz_rec","manual":true,"at":now - 4_000}));
        st.apply(&json!({"$":"ThreadSnoozed","id":"r_snz_rec","until":now + 600,"at":now - 3_000}));
        st.apply(&json!({"$":"ThreadCreated","id":"c_under_snz","project":"p_kid","title":"SettledUnderSnoozed","at":now - 2_000_000}));
        st.apply(&json!({"$":"ThreadSettled","id":"c_under_snz","manual":true,"at":now - 1_500_000}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.c_under_snz","value":"r_snz_rec","at":now - 1_400_000}));
        // 5. Many old standalone settled threads in both projects
        for i in 0..50u64 {
            let id = format!("old_k_{i}");
            st.apply(&json!({"$":"ThreadCreated","id":id,"project":"p_kid","title":"Old","at":now - 2_000_000 - i * 100}));
            st.apply(&json!({"$":"ThreadSettled","id":id,"manual":true,"at":now - 1_900_000 - i * 100}));
            let id2 = format!("old_p_{i}");
            st.apply(&json!({"$":"ThreadCreated","id":id2,"project":"p_plain","title":"Old","at":now - 2_000_000 - i * 100}));
            st.apply(&json!({"$":"ThreadSettled","id":id2,"manual":true,"at":now - 1_900_000 - i * 100}));
        }
        st.apply(&json!({"$":"ThreadCreated","id":"t_plain_act","project":"p_plain","title":"PlainAct","at":now - 1000}));
        st.rebuild_pebble_index();

        let verify = |st: &State, ts: u64, label: &str| {
            let open_empty = HashSet::new();
            let open_kid = HashSet::from(["p_kid".to_string()]);
            for (open, need_closed) in [(&open_empty, false), (&open_kid, false), (&open_empty, true)] {
                let o = Opts { hub: "h1", now: ts, selected: "c_act", open, older_open: true, query: "" };
                // Reference: PLAN_PROJ_CACHE disabled + full plan
                clear_plan_caches();
                set_plan_proj_cache_disabled(true);
                let p_ref = plan_for_mode(st, &o, need_closed);
                let ids_ref: Vec<String> = p_ref.ids().into_iter().map(str::to_string).collect();
                let projs_ref: Vec<Value> = ids_ref.iter().filter_map(|pid| {
                    p_ref.project(pid, &mut |_, ids| ((0..ids.len()).collect(), json!({"total": ids.len()})))
                }).collect();
                let (al_ref, af_ref, ac_ref) = p_ref.active_keyed_opt(&|_, _| true, true);

                // Active fast path (`plan_for_active_mode` with `proj_has_kid == true`) vs full `plan`
                if need_closed {
                    clear_plan_caches();
                    set_plan_proj_cache_disabled(false);
                    let a_fast = plan_for_active_mode(st, &o);
                    let (al_fast, af_fast, ac_fast) = a_fast.active_keyed_opt(&|_, _| true, true);
                    assert_eq!(al_fast, al_ref, "{label}: active live mismatch");
                    assert_eq!(af_fast, af_ref, "{label}: active faded mismatch");
                    assert_eq!(ac_fast, ac_ref, "{label}: active faded_count mismatch");
                }

                // PLAN_PROJ_CACHE warm hit on PLAN_CACHE miss
                let _ = plan_for_mode(st, &o, need_closed); // warms PLAN_PROJ_CACHE
                if let Ok(mut c) = PLAN_CACHE.lock() { c.clear(); } // force PLAN_CACHE miss, keep PLAN_PROJ_CACHE
                let p_cached = plan_for_mode(st, &o, need_closed);
                let ids_cached: Vec<String> = p_cached.ids().into_iter().map(str::to_string).collect();
                let projs_cached: Vec<Value> = ids_cached.iter().filter_map(|pid| {
                    p_cached.project(pid, &mut |_, ids| ((0..ids.len()).collect(), json!({"total": ids.len()})))
                }).collect();
                assert_eq!(ids_cached, ids_ref, "{label}: ids mismatch with PLAN_PROJ_CACHE");
                assert_eq!(projs_cached, projs_ref, "{label}: projs mismatch with PLAN_PROJ_CACHE");
            }
        };

        verify(&st, now, "initial");
        // Single-project plan_rev bump in p_plain while p_kid is cached
        st.apply(&json!({"$":"ThreadSettled","id":"t_plain_act","manual":true,"at":now + 10}));
        verify(&st, now + 10, "after_p_plain_settle");
        // Snooze expiry at now + 600
        verify(&st, now + 600, "after_snooze_expiry");
        clear_plan_caches();
    }

    #[test]
    #[ignore]
    fn perf_bench_sidebar_plan_14k_churn() {
        let _guard = plan_cache_test_lock();
        clear_plan_caches();
        let mut st = State::new();
        let now = 10_000_000u64;
        let n_projs = 111usize;
        for pi in 0..n_projs {
            let pid = format!("p{pi:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Proj {pi:03}"),"root":format!("/w/p{pi:03}"),"at":now - 5_000_000}));
            let n_th = if pi == 0 { 3000 } else if pi < 8 { 500 } else { 78 };
            for ti in 0..n_th {
                let tid = format!("t_{pi:03}_{ti:04}");
                let at = if pi == 0 && ti < 5 { now - 1000 - ti as u64 * 10 } else { now - 2_000_000 - ti as u64 * 60 };
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":"Work","at":at}));
                if !(pi == 0 && ti < 3) {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 5}));
                }
            }
            // Add subthreads to p000..p007 so `proj_has_kid == true` on the largest projects!
            if pi < 8 {
                let cid = format!("kid_{pi:03}");
                st.apply(&json!({"$":"ThreadCreated","id":cid,"project":pid,"title":"Sub","at":now - 500}));
                st.apply(&json!({"$":"SettingSet","key":format!("thread.parent.{cid}"),"value":format!("t_{pi:03}_0000"),"at":now - 490}));
            }
        }
        st.rebuild_pebble_index();
        let total_threads = st.threads.len();
        let open = HashSet::new();
        let o = Opts { hub: "h1", now, selected: "t_000_0000", open: &open, older_open: false, query: "" };
        let iters = 20u32;

        // 1. active_only with proj_has_kid == true (after our fix: fast path for all 111 projects!)
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            if let Ok(mut c) = PLAN_CACHE.lock() { c.clear(); }
            let p = plan_for_active_mode(&st, &o);
            std::hint::black_box(p.active_keyed_opt(&|_, _| true, false));
        }
        let active_fast_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 1b. active_only under single-project plan_rev churn: BEFORE (PLAN_PROJ_CACHE disabled) vs AFTER (enabled)
        set_plan_proj_cache_disabled(true);
        let t_ab = std::time::Instant::now();
        for _ in 0..iters {
            clear_plan_caches();
            let p = plan_for_active_mode(&st, &o);
            std::hint::black_box(p.active_keyed_opt(&|_, _| true, false));
        }
        let active_before_ms = t_ab.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        set_plan_proj_cache_disabled(false);
        clear_plan_caches();
        let _ = plan_for_active_mode(&st, &o); // warm PLAN_PROJ_CACHE for active_only
        let mut active_after_dur = std::time::Duration::ZERO;
        for i in 0..iters {
            let tid = format!("act_churn_{i}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p010","title":"New","at":now + i as u64}));
            let t_aa = std::time::Instant::now();
            let p = plan_for_active_mode(&st, &o);
            std::hint::black_box(p.active_keyed_opt(&|_, _| true, false));
            active_after_dur += t_aa.elapsed();
        }
        let active_after_ms = active_after_dur.as_secs_f64() * 1000.0 / iters as f64;

        // 2. full plan_for_mode on single-project plan_rev churn: BEFORE (PLAN_PROJ_CACHE disabled) vs AFTER (enabled)
        set_plan_proj_cache_disabled(true);
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            clear_plan_caches();
            let p = plan_for_mode(&st, &o, false);
            std::hint::black_box(p.ids());
        }
        let full_before_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        set_plan_proj_cache_disabled(false);
        clear_plan_caches();
        let _ = plan_for_mode(&st, &o, false); // warm PLAN_PROJ_CACHE
        let t2 = std::time::Instant::now();
        for i in 0..iters {
            let tid = format!("churn_{i}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p000","title":"New","at":now + i as u64}));
            let p = plan_for_mode(&st, &o, false);
            std::hint::black_box(p.ids());
        }
        let full_after_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH_SIDEBAR_PLAN_14K projects={n_projs} threads={total_threads}\n\
             active_only_cold={active_fast_ms:.3}ms\n\
             active_only_before_proj_cache={active_before_ms:.3}ms active_only_after_proj_cache={active_after_ms:.3}ms ({:.1}x faster)\n\
             full_plan_before_proj_cache={full_before_ms:.3}ms full_plan_after_proj_cache={full_after_ms:.3}ms ({:.1}x faster)",
            active_before_ms / active_after_ms.max(0.0001),
            full_before_ms / full_after_ms.max(0.0001),
        );
        clear_plan_caches();
    }

    #[test]
    fn active_only_plan_proj_cache_parity_snooze_quiet_subthreads_and_churn() {
        let _guard = plan_cache_test_lock();
        let now = 10_000_000u64;
        let mut st = State::new();
        for pi in 0..8usize {
            let pid = format!("p{pi}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("P{pi}"),"root":format!("/p{pi}"),"at":now - 100_000}));
            // Active thread
            st.apply(&json!({"$":"ThreadCreated","id":format!("a_{pi}"),"project":pid,"title":"Act","at":now - 100}));
            // Recently settled thread (expires at now - 500 + QUIET_DAYS)
            let rs = format!("rs_{pi}");
            st.apply(&json!({"$":"ThreadCreated","id":rs,"project":pid,"title":"RecentSet","at":now - 600}));
            st.apply(&json!({"$":"ThreadSettled","id":rs,"manual":true,"at":now - 500}));
            // Old settled thread (already past QUIET_DAYS)
            let os = format!("os_{pi}");
            st.apply(&json!({"$":"ThreadCreated","id":os,"project":pid,"title":"OldSet","at":now - QUIET_DAYS - 1000}));
            st.apply(&json!({"$":"ThreadSettled","id":os,"manual":true,"at":now - QUIET_DAYS - 500}));
        }
        // Snoozed settled thread in non-kid project p1 (wakes at now + 100; its settled_at + QUIET_DAYS > now + 100)
        st.apply(&json!({"$":"ThreadCreated","id":"sn_p1","project":"p1","title":"SnP1","at":now - 200}));
        st.apply(&json!({"$":"ThreadSettled","id":"sn_p1","manual":true,"at":now - 150}));
        st.apply(&json!({"$":"ThreadSnoozed","id":"sn_p1","until":now + 100,"at":now - 100}));
        // Project p2 with subthread: old settled parent `os_2` + recently settled child `kid_rs_2`
        st.apply(&json!({"$":"ThreadCreated","id":"kid_rs_2","project":"p2","title":"KidRS","at":now - 400}));
        st.apply(&json!({"$":"ThreadSettled","id":"kid_rs_2","manual":true,"at":now - 300}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.kid_rs_2","value":"os_2","at":now - 250}));
        // Project p3 with subthread: recently settled parent `rs_3` + old settled child `kid_os_3`
        st.apply(&json!({"$":"ThreadCreated","id":"kid_os_3","project":"p3","title":"KidOS","at":now - QUIET_DAYS - 2000}));
        st.apply(&json!({"$":"ThreadSettled","id":"kid_os_3","manual":true,"at":now - QUIET_DAYS - 1500}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.kid_os_3","value":"rs_3","at":now - 200}));
        st.rebuild_pebble_index();

        let open = HashSet::new();
        let assert_parity = |st: &State, t: u64, label: &str| {
            let o = Opts { hub: "h1", now: t, selected: "", open: &open, older_open: false, query: "" };
            set_plan_proj_cache_disabled(false);
            let cached = plan_for_active_mode(st, &o).active_keyed_opt(&|_, _| true, false);
            set_plan_proj_cache_disabled(true);
            clear_plan_caches();
            let uncached = plan_for_active_mode(st, &o).active_keyed_opt(&|_, _| true, false);
            set_plan_proj_cache_disabled(false);
            assert_eq!(cached, uncached, "active_only PLAN_PROJ_CACHE parity mismatch at {label} (now={t})");
        };

        clear_plan_caches();
        // Warm cache at `now`
        let o0 = Opts { hub: "h1", now, selected: "", open: &open, older_open: false, query: "" };
        let _ = plan_for_active_mode(&st, &o0);
        // 1. Single-project mutation in p0 (p1..p7 hit PLAN_PROJ_CACHE)
        st.apply(&json!({"$":"ThreadCreated","id":"new_p0","project":"p0","title":"NewP0","at":now + 10}));
        assert_parity(&st, now + 10, "after p0 mutation");
        // 2. Snooze expiry at now + 100 (sn_p1 wakes into Settled)
        let _ = plan_for_active_mode(&st, &Opts { hub: "h1", now: now + 50, selected: "", open: &open, older_open: false, query: "" });
        assert_parity(&st, now + 100, "at sn_p1 snooze expiry");
        assert_parity(&st, now + 101, "after sn_p1 snooze expiry");
        // 3. QUIET_DAYS expiry of rs_* (now - 500 + QUIET_DAYS) and kid_rs_2 (now - 300 + QUIET_DAYS)
        let t_rs_exp = now - 500 + QUIET_DAYS;
        let _ = plan_for_active_mode(&st, &Opts { hub: "h1", now: t_rs_exp - 10, selected: "", open: &open, older_open: false, query: "" });
        assert_parity(&st, t_rs_exp, "at rs_* QUIET_DAYS expiry");
        let t_kid_exp = now - 300 + QUIET_DAYS;
        let _ = plan_for_active_mode(&st, &Opts { hub: "h1", now: t_kid_exp - 10, selected: "", open: &open, older_open: false, query: "" });
        assert_parity(&st, t_kid_exp, "at kid_rs_2 QUIET_DAYS expiry");
        // 4. Time going backward (valid_from guard)
        assert_parity(&st, now - 100, "backward time");
        // 5. Subthread added to previously non-kid project p4
        let _ = plan_for_active_mode(&st, &Opts { hub: "h1", now: now + 20, selected: "", open: &open, older_open: false, query: "" });
        st.apply(&json!({"$":"ThreadCreated","id":"kid_p4","project":"p4","title":"KidP4","at":now + 25}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.kid_p4","value":"a_4","at":now + 26}));
        assert_parity(&st, now + 30, "after p4 gains subthread");
        clear_plan_caches();
    }

    #[test]
    fn plan_proj_cache_multi_scope_does_not_thrash_with_far_state() {
        let _guard = plan_cache_test_lock();
        let now = 10_000_000u64;
        let mut local = State::new();
        let mut far = State::new();
        for pi in 0..20usize {
            let pid = format!("p{pi:02}");
            local.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Local {pi}"),"root":format!("/l/{pi}"),"at":now - 10_000}));
            for ti in 0..20usize {
                let tid = format!("lt_{pi:02}_{ti:02}");
                local.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":"Work","at":now - 5_000 + ti as u64}));
            }
        }
        for pi in 0..5usize {
            let pid = format!("fp{pi:02}");
            far.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Far {pi}"),"root":format!("/f/{pi}"),"at":now - 10_000}));
            far.apply(&json!({"$":"ThreadCreated","id":format!("ft_{pi:02}"),"project":pid,"title":"Far work","at":now - 2_000}));
        }
        clear_plan_caches();
        let open = HashSet::new();
        let o = Opts { hub: "h1", now, selected: "", open: &open, older_open: false, query: "" };
        let _ = plan_for_mode(&local, &o, false);
        let _ = plan_for_mode(&far, &o, false);
        // Both local and far scopes must coexist in PLAN_PROJ_CACHE without evicting each other.
        {
            let g = PLAN_PROJ_CACHE.lock().unwrap();
            assert!(g.len() >= 2, "local and far PLAN_PROJ_CACHE scopes must coexist, got {}", g.len());
            let local_scope = g.iter().find(|sc| sc.key.state_id == local.state_id.0).expect("local scope preserved");
            assert_eq!(local_scope.projs.len(), 20, "all 20 local projects must remain cached");
        }
        // Single-project change on local keeps parity with uncached plan.
        local.apply(&json!({"$":"ThreadCreated","id":"lt_new","project":"p00","title":"New","at":now}));
        let p_cached = plan_for_mode(&local, &o, false);
        let ids_cached: Vec<String> = p_cached.ids().into_iter().map(str::to_string).collect();
        set_plan_proj_cache_disabled(true);
        if let Ok(mut c) = PLAN_CACHE.lock() { c.clear(); }
        let p_ref = plan_for_mode(&local, &o, false);
        let ids_ref: Vec<String> = p_ref.ids().into_iter().map(str::to_string).collect();
        set_plan_proj_cache_disabled(false);
        assert_eq!(ids_cached, ids_ref);
        clear_plan_caches();
    }

    #[test]
    fn plan_for_mode_incremental_patch_parity_and_bench() {
        use std::time::Instant;
        let _guard = plan_cache_test_lock();
        let now = 20_000_000u64;
        let mut st = State::new();
        st.lean = true;
        // 112 projects, 15,500 threads (p000 has 5,000 threads like Backplane)
        for pi in 0..112usize {
            let pid = format!("p{pi:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi}"),"root":format!("/home/user/p{pi}"),"at":now - 10_000_000 + pi as u64}));
        }
        for ti in 0..15_500usize {
            let pid = if ti < 5_000 { "p000".to_string() } else { format!("p{:03}", 1 + (ti % 111)) };
            let tid = format!("t_{ti:05}");
            let at = now - 5_000_000 + (ti as u64) * 10;
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {ti}"),"at":at}));
            if ti >= 12 {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 1}));
            }
        }
        // Add a subthread tree on p000 so `proj_has_kid == true` and `need_settled_sort == true` when p000 is open!
        st.apply(&json!({"$":"ThreadParentSet","id":"t_00001","parent":"t_00000","at":now - 100}));
        // Non-tree ThreadCreated must NOT bump `st.tree_rev`.
        let tree_rev_before = st.tree_rev;
        st.apply(&json!({"$":"ThreadCreated","id":"t_non_tree","project":"p001","title":"Plain","at":now - 50}));
        assert_eq!(st.tree_rev, tree_rev_before, "non-tree ThreadCreated must not bump tree_rev");

        let assert_mode_parity = |st: &State, open: &HashSet<String>, need_closed: bool, label: &str| {
            let o = Opts { hub: "h1", now, selected: "t_00002", open, older_open: false, query: "" };
            let p_cached = plan_for_mode(st, &o, need_closed);
            let ids_cached: Vec<String> = p_cached.ids().into_iter().map(str::to_string).collect();
            let p0_cached = p_cached.project("p000", &mut |_, xs| ((0..xs.len().min(20)).collect(), Value::Null));
            let p1_cached = p_cached.project("p001", &mut |_, xs| ((0..xs.len().min(20)).collect(), Value::Null));

            set_plan_proj_cache_disabled(true);
            if let Ok(mut c) = PLAN_CACHE.lock() { c.clear(); }
            let p_ref = plan_for_mode(st, &o, need_closed);
            let ids_ref: Vec<String> = p_ref.ids().into_iter().map(str::to_string).collect();
            let p0_ref = p_ref.project("p000", &mut |_, xs| ((0..xs.len().min(20)).collect(), Value::Null));
            let p1_ref = p_ref.project("p001", &mut |_, xs| ((0..xs.len().min(20)).collect(), Value::Null));
            set_plan_proj_cache_disabled(false);

            assert_eq!(ids_cached, ids_ref, "{label}: ids mismatch");
            assert_eq!(p0_cached, p0_ref, "{label}: p000 mismatch");
            assert_eq!(p1_cached, p1_ref, "{label}: p001 mismatch");
        };

        // Test both closed and open p000 across single-thread churn.
        for is_open in [false, true] {
            clear_plan_caches();
            let mut open = HashSet::new();
            if is_open { open.insert("p000".to_string()); }
            let o = Opts { hub: "h1", now, selected: "t_00002", open: &open, older_open: false, query: "" };
            let _ = plan_for_mode(&st, &o, false); // warm PLAN_PROJ_CACHE

            st.apply(&json!({"$":"TurnChanged","thread":"t_00003","state":"running","at":now - 10}));
            assert_mode_parity(&st, &open, false, if is_open { "open TurnChanged running" } else { "closed TurnChanged running" });

            st.apply(&json!({"$":"MessagePosted","thread":"t_00004","msg":"m1","role":"user","text":"hello","at":now - 5}));
            assert_mode_parity(&st, &open, false, if is_open { "open MessagePosted user" } else { "closed MessagePosted user" });

            st.apply(&json!({"$":"ThreadPinned","id":"t_00005","pinned":true,"at":now - 4}));
            assert_mode_parity(&st, &open, false, if is_open { "open ThreadPinned" } else { "closed ThreadPinned" });

            st.apply(&json!({"$":"ThreadSettled","id":"t_00006","manual":true,"at":now - 3}));
            assert_mode_parity(&st, &open, false, if is_open { "open ThreadSettled" } else { "closed ThreadSettled" });

            st.apply(&json!({"$":"ThreadUnsettled","id":"t_00006","at":now - 2}));
            assert_mode_parity(&st, &open, false, if is_open { "open ThreadUnsettled" } else { "closed ThreadUnsettled" });
        }

        // Microbenchmark: open 5,000-thread p000 with subthread under single-thread TurnChanged churn.
        let mut open = HashSet::new();
        open.insert("p000".to_string());
        clear_plan_caches();
        let iters = 30usize;
        // BEFORE: without PLAN_PROJ_CACHE (or without patch, forcing full p000 rescan each time)
        set_plan_proj_cache_disabled(true);
        let t0 = Instant::now();
        for i in 0..iters {
            let at = now + 100 + i as u64;
            st.apply(&json!({"$":"TurnChanged","thread":"t_00003","state": if i % 2 == 0 { "running" } else { "completed" }, "at": at}));
            let o = Opts { hub: "h1", now: at, selected: "t_00002", open: &open, older_open: false, query: "" };
            let _ = plan_for_mode(&st, &o, false);
        }
        let before_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // AFTER: PLAN_PROJ_CACHE + incremental try_patch_plan_proj
        set_plan_proj_cache_disabled(false);
        clear_plan_caches();
        let o0 = Opts { hub: "h1", now: now + 200, selected: "t_00002", open: &open, older_open: false, query: "" };
        let _ = plan_for_mode(&st, &o0, false); // warm
        let t1 = Instant::now();
        for i in 0..iters {
            let at = now + 201 + i as u64;
            st.apply(&json!({"$":"TurnChanged","thread":"t_00003","state": if i % 2 == 0 { "running" } else { "completed" }, "at": at}));
            let o = Opts { hub: "h1", now: at, selected: "t_00002", open: &open, older_open: false, query: "" };
            let _ = plan_for_mode(&st, &o, false);
        }
        let after_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "BENCH present.sidebar.plan (15,500 threads, 112 projs, 5k-thread open p000, TurnChanged): before={before_ms:.3}ms -> after={after_ms:.3}ms ({:.1}x)",
            before_ms / after_ms.max(0.0001)
        );
        clear_plan_caches();
    }

    #[test]
    fn plan_proj_patch_excluded_swarm_and_tree_member_parity_and_bench() {
        use std::time::Instant;
        let _guard = plan_cache_test_lock();
        let now = 25_000_000u64;
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p000","title":"Hot","root":"/home/user/hot","at":now - 10_000_000}));
        st.apply(&json!({"$":"ProjectCreated","id":"p001","title":"Other","root":"/home/user/other","at":now - 10_000_000}));
        for ti in 0..5_000usize {
            let tid = format!("t_{ti:05}");
            let at = now - 5_000_000 + (ti as u64) * 10;
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p000","title":format!("Thread {ti}"),"at":at}));
            if ti >= 6 {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 1}));
            }
        }
        // Display tree: t_00001 is child of t_00000 (both active, non-excluded tree members).
        st.apply(&json!({"$":"ThreadParentSet","id":"t_00001","parent":"t_00000","at":now - 500}));
        // Live swarm with 4 members in p000.
        for si in 0..4usize {
            let sid = format!("swm_{si}");
            st.apply(&json!({"$":"ThreadCreated","id":sid,"project":"p000","title":format!("Swarm {si}"),"at":now - 400 + si as u64}));
            st.apply(&json!({"$":"TurnChanged","thread":sid,"state":"running","at":now - 390 + si as u64}));
        }
        st.apply(&json!({
            "$":"RoomSet","id":"sw_1","name":"MegaSwarm","kind":"swarm","project":"p000","state":"running",
            "members":"thread:swm_0\nthread:swm_1\nthread:swm_2\nthread:swm_3","at":now - 380
        }));
        // Hidden run in p000.
        st.apply(&json!({"$":"ThreadCreated","id":"run_h1","project":"p000","title":"Run","at":now - 350}));
        st.apply(&json!({"$":"RunSet","thread":"run_h1","bot":"b1","conv":"c1","mail":"m1","at":now - 349}));
        // Non-bot task child in p000.
        st.apply(&json!({"$":"ThreadCreated","id":"tk_child","project":"p000","title":"Subtask","at":now - 340}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk1","parent":"t_00002","child":"tk_child","depth":1,"at":now - 339}));

        let assert_all_modes_parity = |st: &State, now_t: u64, open: &HashSet<String>, label: &str| {
            for active_only in [false, true] {
                let o = Opts { hub: "h1", now: now_t, selected: "t_00002", open, older_open: false, query: "" };
                let p_cached = if active_only { plan_for_active_mode(st, &o) } else { plan_for_mode(st, &o, false) };
                let ids_c: Vec<String> = p_cached.ids().into_iter().map(str::to_string).collect();
                let p0_c = p_cached.project("p000", &mut |_, xs| ((0..xs.len().min(20)).collect(), Value::Null));

                set_plan_proj_cache_disabled(true);
                if let Ok(mut c) = PLAN_CACHE.lock() { c.clear(); }
                let p_ref = if active_only { plan_for_active_mode(st, &o) } else { plan_for_mode(st, &o, false) };
                let ids_r: Vec<String> = p_ref.ids().into_iter().map(str::to_string).collect();
                let p0_r = p_ref.project("p000", &mut |_, xs| ((0..xs.len().min(20)).collect(), Value::Null));
                set_plan_proj_cache_disabled(false);

                assert_eq!(ids_c, ids_r, "{label} (active_only={active_only}): ids mismatch");
                assert_eq!(p0_c, p0_r, "{label} (active_only={active_only}): p000 mismatch");
            }
        };

        let mut open = HashSet::new();
        open.insert("p000".to_string());
        clear_plan_caches();
        // Warm both modes
        {
            let o = Opts { hub: "h1", now, selected: "t_00002", open: &open, older_open: false, query: "" };
            let _ = plan_for_mode(&st, &o, false);
            let _ = plan_for_active_mode(&st, &o);
        }
        let planned_ptr_before = {
            let g = PLAN_PROJ_CACHE.lock().unwrap();
            let sc = g.iter().find(|s| !s.key.active_only).unwrap();
            std::sync::Arc::as_ptr(&sc.projs["p000"].planned)
        };

        // 1. Live swarm member mutations (MessagePosted + TurnChanged + todos.*): must hit O(1) no-op patch and preserve Arc!
        st.apply(&json!({"$":"MessagePosted","thread":"swm_0","msg":"m_sw1","role":"assistant","text":"working","at":now + 1}));
        st.apply(&json!({"$":"TurnChanged","thread":"swm_1","state":"completed","at":now + 2}));
        st.apply(&json!({"$":"SettingSet","key":"todos.swm_2","value":"[]","at":now + 3}));
        assert_all_modes_parity(&st, now + 3, &open, "live swarm member churn");
        let planned_ptr_after = {
            let g = PLAN_PROJ_CACHE.lock().unwrap();
            let sc = g.iter().find(|s| !s.key.active_only).unwrap();
            std::sync::Arc::as_ptr(&sc.projs["p000"].planned)
        };
        assert_eq!(planned_ptr_before, planned_ptr_after, "pure excluded swarm churn must reuse PlannedOwned Arc with zero clones");

        // 2. Hidden run + task child mutations: O(1) no-op patch
        st.apply(&json!({"$":"TurnChanged","thread":"run_h1","state":"running","at":now + 4}));
        st.apply(&json!({"$":"MessagePosted","thread":"tk_child","msg":"m_tk1","role":"assistant","text":"sub","at":now + 5}));
        assert_all_modes_parity(&st, now + 5, &open, "hidden run + task child churn");

        // 3. Mixed live swarm member + normal thread dirty in same batch
        st.apply(&json!({"$":"TurnChanged","thread":"swm_2","state":"completed","at":now + 6}));
        st.apply(&json!({"$":"TurnChanged","thread":"t_00003","state":"running","at":now + 7}));
        assert_all_modes_parity(&st, now + 7, &open, "mixed swarm + normal thread");

        // 4. Non-excluded tree member (root t_00000 and child t_00001) staying Active
        st.apply(&json!({"$":"MessagePosted","thread":"t_00000","msg":"m_tr0","role":"user","text":"root ping","at":now + 8}));
        assert_all_modes_parity(&st, now + 8, &open, "tree root stays active");
        st.apply(&json!({"$":"MessagePosted","thread":"t_00001","msg":"m_tr1","role":"user","text":"child ping","at":now + 9}));
        assert_all_modes_parity(&st, now + 9, &open, "tree child stays active");

        // 5. Swarm ends: RoomSet marks proj opaque -> clean fallback with parity
        st.apply(&json!({"$":"RoomSet","id":"sw_1","name":"MegaSwarm","kind":"swarm","project":"p000","state":"done","members":"thread:swm_0\nthread:swm_1\nthread:swm_2\nthread:swm_3","at":now + 10}));
        assert_all_modes_parity(&st, now + 10, &open, "swarm ended");

        // Re-start live swarm for microbenchmark
        st.apply(&json!({"$":"RoomSet","id":"sw_1","name":"MegaSwarm","kind":"swarm","project":"p000","state":"running","members":"thread:swm_0\nthread:swm_1\nthread:swm_2\nthread:swm_3","at":now + 20}));
        let iters = 40usize;
        // BEFORE: uncached full rescan (what happened when try_patch_plan_proj bailed out on live swarm member)
        set_plan_proj_cache_disabled(true);
        let t0 = Instant::now();
        for i in 0..iters {
            let at = now + 100 + i as u64;
            st.apply(&json!({"$":"MessagePosted","thread":"swm_0","msg":format!("bm_{i}"),"role":"user","text":"hi","at":at}));
            let o = Opts { hub: "h1", now: at, selected: "t_00002", open: &open, older_open: false, query: "" };
            let _ = std::hint::black_box(plan_for_mode(&st, &o, false));
        }
        let before_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // AFTER: PLAN_PROJ_CACHE + O(1) excluded skip patch
        set_plan_proj_cache_disabled(false);
        clear_plan_caches();
        let o0 = Opts { hub: "h1", now: now + 200, selected: "t_00002", open: &open, older_open: false, query: "" };
        let _ = plan_for_mode(&st, &o0, false);
        let t1 = Instant::now();
        for i in 0..iters {
            let at = now + 201 + i as u64;
            st.apply(&json!({"$":"MessagePosted","thread":"swm_0","msg":format!("am_{i}"),"role":"user","text":"hi","at":at}));
            let o = Opts { hub: "h1", now: at, selected: "t_00002", open: &open, older_open: false, query: "" };
            let _ = std::hint::black_box(plan_for_mode(&st, &o, false));
        }
        let after_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "BENCH present.sidebar.plan live-swarm churn (5k-thread open p000): before={before_ms:.3}ms -> after={after_ms:.4}ms ({:.1}x)",
            before_ms / after_ms.max(0.0001)
        );
        clear_plan_caches();
    }

    #[test]
    fn query_matcher_parity_and_bench() {
        let queries = [
            "",
            "   ",
            "pcb",
            "PCB review",
            "  alpha   BETA  ",
            "café",
            "MÜNCHEN",
            "café PCB",
            "日本語 テスト",
            "🚀 launch",
            "nonexistent_xyz",
        ];
        let titles = [
            "",
            "PCB review for rev B",
            "Alpha and beta synthesis",
            "Café pcb design notes",
            "münchen hardware lab",
            "日本語のテストケース",
            "🚀 Launch checklist",
            "Routine maintenance task 42",
        ];
        for q in queries {
            let qm = QueryMatcher::new(q);
            for title in titles {
                assert_eq!(
                    qm.matches(title),
                    word_hit(title, q),
                    "QueryMatcher mismatch for q={q:?} title={title:?}"
                );
            }
        }

        // Microbenchmark: 16,000 thread titles
        let corpus: Vec<String> = (0..16_000usize)
            .map(|i| {
                if i % 400 == 0 {
                    format!("Investigate Power Rail PCB Thermal Issue #{i}")
                } else {
                    format!("Routine workspace thread update number {i} on bench")
                }
            })
            .collect();
        let q = "Power PCB thermal";
        let qm = QueryMatcher::new(q);
        let t0 = std::time::Instant::now();
        let mut h0 = 0usize;
        for title in &corpus {
            if word_hit(title, q) { h0 += 1; }
        }
        let before_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = std::time::Instant::now();
        let mut h1 = 0usize;
        for title in &corpus {
            if qm.matches(title) { h1 += 1; }
        }
        let after_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(h0, h1);
        assert_eq!(h1, 40);
        eprintln!(
            "BENCH sidebar::QueryMatcher (16k titles): word_hit={before_ms:.3}ms -> QueryMatcher={after_ms:.3}ms ({:.2}x)",
            before_ms / after_ms.max(0.001)
        );
    }
}

