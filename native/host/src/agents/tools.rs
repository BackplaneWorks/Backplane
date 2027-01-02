//! The MCP tools that act on threads, and answering an ask.
use super::{lines::{hub_id, s as sv}, mcp::{self, fail}, now_s, Agents};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

/// Wait.clamp: how many seconds a thread_wait lasts: at least one, at most ten minutes
pub fn wait_clamp(ms: u64) -> u64 { if ms < 1000 { 1 } else if ms > 600000 { 600 } else { ms / 1000 } }
const NOT_HERE: &str = "that thread is not in this project";

#[derive(Clone)]
pub(super) struct ListRow {
    pub id: String,
    pub project: String,
    pub title: String,
    pub provider: String,
    pub model: String,
    pub turn: String,
    pub activity: u64,
    pub pending: u64,
}
impl ListRow {
    pub(super) fn from_meta(id: &str, t: &crate::model::ThreadMeta) -> Self {
        Self {
            id: id.to_string(),
            project: t.project.clone(),
            title: t.title.clone(),
            provider: t.provider.clone(),
            model: t.model.clone(),
            turn: t.turn.clone(),
            activity: t.activity,
            pending: t.pending,
        }
    }
}

pub(super) struct ThreadsJsonSnap {
    parent_hits: Vec<(usize, String)>,
    asks_flags: crate::state::FastMap<String, u8>,
    bg_map: crate::state::FastMap<String, String>,
    watch_map: crate::state::FastMap<String, String>,
}

const ASK_FLAG_APPROVAL: u8 = 1;
const ASK_FLAG_INPUT: u8 = 2;

/// Lock-hold phase of `threads_json`: extracts sparse parent overrides and tiny `asks`/`bg`/`watch`
/// maps in a single pass over `rows`, avoiding per-row snapshot Vec allocations and 14k sparse map probes under `agents.world`.
pub(super) fn threads_json_lock_snap(w: &super::world::World, rows: &mut [ListRow]) -> ThreadsJsonSnap {
    let mut asks_flags: crate::state::FastMap<String, u8> = Default::default();
    for a in w.asks.values() {
        let bit = if a.kind == "approval" {
            ASK_FLAG_APPROVAL
        } else if matches!(a.kind.as_str(), "input" | "plan" | "browser") {
            ASK_FLAG_INPUT
        } else {
            0
        };
        if bit != 0 {
            if let Some(entry) = asks_flags.get_mut(a.thread.as_str()) {
                *entry |= bit;
            } else {
                asks_flags.insert(a.thread.clone(), bit);
            }
        }
    }
    let copy_sparse = |src: &std::collections::HashMap<String, String>, rows: &[ListRow]| -> crate::state::FastMap<String, String> {
        if src.is_empty() {
            return Default::default();
        }
        if rows.len() > src.len() {
            let mut m = crate::state::FastMap::with_capacity_and_hasher(src.len(), Default::default());
            for (k, v) in src {
                m.insert(k.clone(), v.clone());
            }
            m
        } else {
            let mut m: crate::state::FastMap<String, String> = Default::default();
            for r in rows {
                if let Some(v) = src.get(&r.id) {
                    m.insert(r.id.clone(), v.clone());
                }
            }
            m
        }
    };
    let bg_map = copy_sparse(&w.bg_nonempty, rows);
    let watch_map = copy_sparse(&w.watch_nonempty, rows);
    let has_parents = !w.parents.is_empty();
    let has_parent_ov = !w.parent_overrides.is_empty();
    let mut parent_hits: Vec<(usize, String)> = Vec::new();

    for (i, r) in rows.iter_mut().enumerate() {
        let Some(wt) = w.threads.get(&r.id) else { continue };
        if wt.model != r.model {
            r.model = wt.model.clone();
        }
        if !wt.deleted && (has_parents || has_parent_ov) {
            let p_ref = if has_parent_ov {
                w.parent_overrides.get(&r.id).or_else(|| w.parents.get(&r.id))
            } else {
                w.parents.get(&r.id)
            };
            if let Some(p_ref) = p_ref {
                if !p_ref.is_empty()
                    && p_ref != &r.id
                    && w.threads.get(p_ref).is_some_and(|x| !x.deleted && x.project == r.project)
                {
                    parent_hits.push((i, p_ref.clone()));
                }
            }
        }
    }
    ThreadsJsonSnap { parent_hits, asks_flags, bg_map, watch_map }
}

pub(super) fn finalize_threads_json(rows: Vec<ListRow>, mut snap: ThreadsJsonSnap) -> Vec<Value> {
    let mut out = Vec::with_capacity(rows.len());
    let mut pi = 0usize;
    let has_asks = !snap.asks_flags.is_empty();
    let has_bg = !snap.bg_map.is_empty();
    let has_watch = !snap.watch_map.is_empty();
    for (i, r) in rows.into_iter().enumerate() {
        let parent = if pi < snap.parent_hits.len() && snap.parent_hits[pi].0 == i {
            let s = std::mem::take(&mut snap.parent_hits[pi].1);
            pi += 1;
            s
        } else {
            String::new()
        };
        let bg_raw = if has_bg { snap.bg_map.get(r.id.as_str()).map(String::as_str) } else { None };
        let watch_raw = if has_watch { snap.watch_map.get(r.id.as_str()).map(String::as_str) } else { None };
        let (busy, titles) = match (bg_raw, watch_raw) {
            (None, None) => (0, Vec::new()),
            (bg, watch) => {
                let work_rows: Vec<String> = super::bg::lines(bg.unwrap_or(""))
                    .into_iter()
                    .chain(super::bg::lines(watch.unwrap_or("")))
                    .collect();
                let b = work_rows.len();
                let ti = work_rows.iter().map(|l| super::bg::work_title(l)).collect();
                (b, ti)
            }
        };
        let flags = if has_asks { snap.asks_flags.get(r.id.as_str()).copied().unwrap_or(0) } else { 0 };
        let has_approval = (flags & ASK_FLAG_APPROVAL) != 0;
        let has_input = (flags & ASK_FLAG_INPUT) != 0;
        let phase = if r.pending > 0 || has_approval { "approval" }
            else if has_input { "input" }
            else {
                match r.turn.as_str() {
                    "running" => "working",
                    "failed" => "failed",
                    _ if busy > 0 => "monitoring",
                    "completed" => "complete",
                    "interrupted" => "stopped",
                    _ => "idle",
                }
            };
        out.push(json!({"id":r.id,"project":r.project,"title":r.title,"provider":r.provider,"model":r.model,"turn":r.turn,"activity":r.activity,"parent":parent,"phase":phase,"waiting":busy,"work":titles}));
    }
    out
}

/// Allocation-free ASCII case-insensitive substring check (`needle_lower` is already lowercased),
/// falling back to Unicode `to_lowercase()` when either side contains non-ASCII bytes.
#[inline]
fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() { return true }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle_lower.as_bytes();
        if nb.len() > hb.len() { return false }
        let first = nb[0];
        let last = hb.len() - nb.len();
        let mut i = 0;
        while i <= last {
            if hb[i].to_ascii_lowercase() == first
                && hb[i + 1..i + nb.len()]
                    .iter()
                    .zip(&nb[1..])
                    .all(|(a, b)| a.to_ascii_lowercase() == *b)
            {
                return true;
            }
            i += 1;
        }
        false
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

/// Visibility rule set for `thread_page_query`.
enum PageVis {
    Filter(crate::agents::mailroom::VisibilityFilter),
    Ids(Vec<String>),
    NoMailroom,
}

struct ThreadPageQueryResult {
    total: usize,
    hidden: usize,
    rows: Vec<ListRow>,
}

/// Pure under-lock query for `thread_page_with_active`, using `Model` secondary indexes
/// (`threads_by_project`, `active_turns`, `pending_threads`, `non_deleted_non_mail_project_count`,
/// `non_deleted_mailcoord_project_threads`) to avoid O(|threads|) scans under `model.read()`.
/// Returns `Err(private_check)` when `mailcoord-*` candidates need off-lock mailroom resolution.
/// Count non-deleted visible project threads in O(1 + |deny_extra| + |deny_shared| + |allow_runs|)
/// using `Model`'s precomputed non-mail project thread counts.
fn count_visible_non_deleted_project_threads(
    m: &crate::model::Model,
    f: &crate::agents::mailroom::VisibilityFilter,
    caller: &str,
    proj_non_empty: Option<&str>,
) -> usize {
    let project_matches = |t: &crate::model::ThreadMeta| match proj_non_empty {
        Some(p) => t.project == p,
        None => !t.project.is_empty(),
    };
    let mut matched = match proj_non_empty {
        Some(p) => m.project_non_deleted_non_mail_count.get(p).copied().unwrap_or(0),
        None => m.non_deleted_non_mail_project_count,
    };
    for id in &f.deny_extra {
        if f.allow_runs.contains(id) { continue }
        if m.threads.get(id.as_str()).is_some_and(|t| !t.deleted && project_matches(t) && !crate::state::is_mail_run_id(id)) {
            matched = matched.saturating_sub(1);
        }
    }
    if let Some(ref shared) = f.deny_shared {
        for id in shared.iter() {
            if f.allow_runs.contains(id) || f.deny_extra.contains(id) { continue }
            if m.threads.get(id.as_str()).is_some_and(|t| !t.deleted && project_matches(t) && !crate::state::is_mail_run_id(id)) {
                matched = matched.saturating_sub(1);
            }
        }
    }
    if !caller.is_empty() {
        for id in &f.allow_runs {
            if m.threads.get(id.as_str()).is_some_and(|t| !t.deleted && project_matches(t) && crate::state::is_mail_run_id(id)) {
                matched += 1;
            }
        }
    }
    matched
}

fn collect_private_mailcoord_checks(
    m: &crate::model::Model,
    f: &crate::agents::mailroom::VisibilityFilter,
    caller: &str,
    proj_non_empty: Option<&str>,
) -> Vec<String> {
    let mut private_check = Vec::new();
    if !caller.is_empty() {
        for id in &m.non_deleted_mailcoord_project_threads {
            if let Some(p) = proj_non_empty {
                if !m.threads.get(id.as_str()).is_some_and(|t| t.project == p) {
                    continue;
                }
            }
            if f.needs_private_check(id) {
                private_check.push(id.clone());
            }
        }
    }
    private_check
}

/// Chunk size for bounded `model.read` scans during `thread_list` `query` / `turn` filtering.
const THREAD_PAGE_SCAN_CHUNK: usize = 512;

/// One bounded `<= THREAD_PAGE_SCAN_CHUNK`-entry step over `Model`'s descending-activity BTreeSet.
/// Returns `Ok(Some(next_cursor))` while more entries remain, `Ok(None)` when exhausted, or `Err(private_check)`.
#[allow(clippy::too_many_arguments)]
fn thread_page_scan_chunk(
    m: &crate::model::Model,
    vis: &PageVis,
    caller: &str,
    proj_non_empty: Option<&str>,
    turn: &str,
    query: &str,
    has_resting: bool,
    active_ids: &std::collections::HashSet<String>,
    offset: usize,
    limit: usize,
    cursor: Option<&(std::cmp::Reverse<u64>, String)>,
    matched: &mut usize,
    total: &mut usize,
    rows: &mut Vec<ListRow>,
) -> Result<Option<(std::cmp::Reverse<u64>, String)>, Vec<String>> {
    use std::ops::Bound;
    let is_first = cursor.is_none();
    if is_first {
        if let PageVis::Filter(f) = vis {
            let mut private_check = Vec::new();
            if !caller.is_empty() {
                for id in &m.non_deleted_mailcoord_project_threads {
                    let Some((k, t)) = m.threads.get_key_value(id.as_str()) else { continue };
                    if t.deleted { continue }
                    if let Some(p) = proj_non_empty {
                        if t.project != p { continue }
                    }
                    if !(turn.is_empty() || turn == t.turn) { continue }
                    if !(query.is_empty() || contains_ci(k, query) || contains_ci(&t.title, query)) { continue }
                    if f.needs_private_check(k) {
                        private_check.push(k.clone());
                    }
                }
            }
            if !private_check.is_empty() {
                return Err(private_check);
            }
        }
    }
    let mut processed = 0usize;
    let mut last_key: Option<(std::cmp::Reverse<u64>, String)> = None;
    let mut visit = |entry: &(std::cmp::Reverse<u64>, String)| -> Result<bool, Vec<String>> {
        processed += 1;
        let id = entry.1.as_str();
        if let Some((k, t)) = m.threads.get_key_value(id) {
            let pass_base = !t.deleted
                && proj_non_empty.map_or(!t.project.is_empty(), |p| t.project == p)
                && (!caller.is_empty() || !crate::state::is_mail_run_id(k))
                && (turn.is_empty() || turn == t.turn)
                && (query.is_empty() || contains_ci(k, query) || contains_ci(&t.title, query));
            if pass_base {
                let visible = match vis {
                    PageVis::Filter(f) => {
                        if f.needs_private_check(k) {
                            return Err(vec![k.clone()]);
                        }
                        f.is_visible(k)
                    }
                    PageVis::NoMailroom => !crate::state::is_mail_run_id(k),
                    PageVis::Ids(_) => false,
                };
                if visible {
                    *matched += 1;
                    if !has_resting || t.turn == "running" || t.pending > 0 || active_ids.contains(k.as_str()) {
                        if *total >= offset && rows.len() < limit {
                            rows.push(ListRow::from_meta(k, t));
                        }
                        *total += 1;
                    }
                }
            }
        }
        if processed >= THREAD_PAGE_SCAN_CHUNK {
            last_key = Some(entry.clone());
            return Ok(false);
        }
        Ok(true)
    };
    if let Some(p) = proj_non_empty {
        if let Some(bucket) = m.threads_by_project.get(p) {
            for entry in bucket.range_by_activity_after(cursor) {
                if !visit(entry)? {
                    break;
                }
            }
        }
    } else {
        let iter = match cursor {
            Some(c) => m.non_deleted_project_activity.range((Bound::Excluded(c.clone()), Bound::Unbounded)),
            None => m.non_deleted_project_activity.range(..),
        };
        for entry in iter {
            if !visit(entry)? {
                break;
            }
        }
    }
    Ok(last_key)
}

#[allow(clippy::too_many_arguments)]
fn thread_page_query(
    m: &crate::model::Model,
    vis: &PageVis,
    caller: &str,
    project: Option<&str>,
    turn: &str,
    query: &str,
    want_settled: bool,
    has_resting: bool,
    active_ids: &std::collections::HashSet<String>,
    offset: usize,
    limit: usize,
) -> Result<ThreadPageQueryResult, Vec<String>> {
    let matches_filter = |id: &str, t: &crate::model::ThreadMeta| {
        !t.deleted
            && project.map_or(!t.project.is_empty(), |p| t.project == p)
            && (!caller.is_empty() || !crate::state::is_mail_run_id(id))
            && (turn.is_empty() || turn == t.turn)
            && (query.is_empty()
                || contains_ci(id, query)
                || contains_ci(&t.title, query))
    };
    let proj_non_empty = project.filter(|p| !p.is_empty());
    let scoped_ok = project.is_none() || proj_non_empty.is_some();
    let mut private_check: Vec<String> = Vec::new();
    let (matched, mut hits): (usize, Vec<(&String, &crate::model::ThreadMeta)>) = match vis {
        PageVis::Ids(ids) => {
            let mut v: Vec<(&String, &crate::model::ThreadMeta)> = ids
                .iter()
                .filter_map(|id| m.threads.get_key_value(id).filter(|(k, t)| matches_filter(k, t)))
                .collect();
            let matched = v.len();
            if has_resting {
                v.retain(|(id, t)| t.turn == "running" || t.pending > 0 || active_ids.contains(id.as_str()));
            }
            (matched, v)
        }
        PageVis::Filter(f) => {
            if scoped_ok && (turn == "running" || turn == "failed") {
                let mut v = Vec::new();
                for id in &m.active_turns {
                    let Some((k, t)) = m.threads.get_key_value(id.as_str()) else { continue };
                    if !matches_filter(k, t) { continue }
                    if f.needs_private_check(k) {
                        private_check.push(k.clone());
                    } else if f.is_visible(k) {
                        v.push((k, t));
                    }
                }
                if !private_check.is_empty() { return Err(private_check) }
                let matched = v.len();
                if has_resting {
                    v.retain(|(id, t)| t.turn == "running" || t.pending > 0 || active_ids.contains(id.as_str()));
                }
                (matched, v)
            } else if scoped_ok && !has_resting && query.is_empty() && turn.is_empty() {
                let pcheck = collect_private_mailcoord_checks(m, f, caller, proj_non_empty);
                if !pcheck.is_empty() { return Err(pcheck) }
                let total = count_visible_non_deleted_project_threads(m, f, caller, proj_non_empty);
                let mut rows = Vec::with_capacity(limit.min(total.saturating_sub(offset)));
                if limit > 0 && offset < total {
                    let mut skipped = 0usize;
                    let mut push_id = |id: &str| -> bool {
                        if caller.is_empty() && crate::state::is_mail_run_id(id) {
                            return false;
                        }
                        if !f.is_visible(id) {
                            return false;
                        }
                        if skipped < offset {
                            skipped += 1;
                            return false;
                        }
                        if let Some((k, t)) = m.threads.get_key_value(id) {
                            rows.push(ListRow::from_meta(k, t));
                            if rows.len() >= limit {
                                return true;
                            }
                        }
                        false
                    };
                    if let Some(p) = proj_non_empty {
                        if let Some(bucket) = m.threads_by_project.get(p) {
                            for (_, id) in bucket.iter_by_activity() {
                                if push_id(id.as_str()) { break }
                            }
                        }
                    } else {
                        for (_, id) in &m.non_deleted_project_activity {
                            if push_id(id.as_str()) { break }
                        }
                    }
                }
                return Ok(ThreadPageQueryResult { total, hidden: 0, rows });
            } else if scoped_ok && !want_settled && has_resting && query.is_empty() && turn.is_empty() {
                let pcheck = collect_private_mailcoord_checks(m, f, caller, proj_non_empty);
                if !pcheck.is_empty() { return Err(pcheck) }
                let matched = count_visible_non_deleted_project_threads(m, f, caller, proj_non_empty);
                let mut seen: crate::state::FastSet<&str> = Default::default();
                let mut v = Vec::new();
                for id_str in active_ids.iter().map(String::as_str)
                    .chain(m.active_turns.iter().map(String::as_str))
                    .chain(m.pending_threads.iter().map(String::as_str))
                {
                    if !seen.insert(id_str) { continue }
                    if let Some((k, t)) = m.threads.get_key_value(id_str) {
                        if matches_filter(k, t)
                            && f.is_visible(k)
                            && (t.turn == "running" || t.pending > 0 || active_ids.contains(k.as_str()))
                        {
                            v.push((k, t));
                        }
                    }
                }
                (matched, v)
            } else if let Some(p) = proj_non_empty {
                let mut v = Vec::new();
                if let Some(bucket) = m.threads_by_project.get(p) {
                    for id in bucket {
                        let Some((k, t)) = m.threads.get_key_value(id.as_str()) else { continue };
                        if !matches_filter(k, t) { continue }
                        if f.needs_private_check(k) {
                            private_check.push(k.clone());
                        } else if f.is_visible(k) {
                            v.push((k, t));
                        }
                    }
                }
                if !private_check.is_empty() { return Err(private_check) }
                let matched = v.len();
                if has_resting {
                    v.retain(|(id, t)| t.turn == "running" || t.pending > 0 || active_ids.contains(id.as_str()));
                }
                (matched, v)
            } else {
                let mut v = Vec::new();
                for (id, t) in &m.threads {
                    if !matches_filter(id, t) { continue }
                    if f.needs_private_check(id) {
                        private_check.push(id.clone());
                    } else if f.is_visible(id) {
                        v.push((id, t));
                    }
                }
                if !private_check.is_empty() { return Err(private_check) }
                let matched = v.len();
                if has_resting {
                    v.retain(|(id, t)| t.turn == "running" || t.pending > 0 || active_ids.contains(id.as_str()));
                }
                (matched, v)
            }
        }
        PageVis::NoMailroom => {
            if scoped_ok && (turn == "running" || turn == "failed") {
                let mut v: Vec<(&String, &crate::model::ThreadMeta)> = m.active_turns
                    .iter()
                    .filter_map(|id| m.threads.get_key_value(id.as_str()))
                    .filter(|(k, t)| !crate::state::is_mail_run_id(k) && matches_filter(k, t))
                    .collect();
                let matched = v.len();
                if has_resting {
                    v.retain(|(id, t)| t.turn == "running" || t.pending > 0 || active_ids.contains(id.as_str()));
                }
                (matched, v)
            } else if scoped_ok && !has_resting && query.is_empty() && turn.is_empty() {
                let total = match proj_non_empty {
                    Some(p) => m.project_non_deleted_non_mail_count.get(p).copied().unwrap_or(0),
                    None => m.non_deleted_non_mail_project_count,
                };
                let mut rows = Vec::with_capacity(limit.min(total.saturating_sub(offset)));
                if limit > 0 && offset < total {
                    let mut skipped = 0usize;
                    let mut push_id = |id: &str| -> bool {
                        if crate::state::is_mail_run_id(id) {
                            return false;
                        }
                        if skipped < offset {
                            skipped += 1;
                            return false;
                        }
                        if let Some((k, t)) = m.threads.get_key_value(id) {
                            rows.push(ListRow::from_meta(k, t));
                            if rows.len() >= limit {
                                return true;
                            }
                        }
                        false
                    };
                    if let Some(p) = proj_non_empty {
                        if let Some(bucket) = m.threads_by_project.get(p) {
                            for (_, id) in bucket.iter_by_activity() {
                                if push_id(id.as_str()) { break }
                            }
                        }
                    } else {
                        for (_, id) in &m.non_deleted_project_activity {
                            if push_id(id.as_str()) { break }
                        }
                    }
                }
                return Ok(ThreadPageQueryResult { total, hidden: 0, rows });
            } else if scoped_ok && !want_settled && has_resting && query.is_empty() && turn.is_empty() {
                let matched = match proj_non_empty {
                    Some(p) => m.project_non_deleted_non_mail_count.get(p).copied().unwrap_or(0),
                    None => m.non_deleted_non_mail_project_count,
                };
                let mut seen: crate::state::FastSet<&str> = Default::default();
                let mut v = Vec::new();
                for id_str in active_ids.iter().map(String::as_str)
                    .chain(m.active_turns.iter().map(String::as_str))
                    .chain(m.pending_threads.iter().map(String::as_str))
                {
                    if !seen.insert(id_str) { continue }
                    if let Some((k, t)) = m.threads.get_key_value(id_str) {
                        if !crate::state::is_mail_run_id(k)
                            && matches_filter(k, t)
                            && (t.turn == "running" || t.pending > 0 || active_ids.contains(k.as_str()))
                        {
                            v.push((k, t));
                        }
                    }
                }
                (matched, v)
            } else if let Some(p) = proj_non_empty {
                let mut v: Vec<(&String, &crate::model::ThreadMeta)> = m.threads_by_project
                    .get(p)
                    .into_iter()
                    .flatten()
                    .filter_map(|id| m.threads.get_key_value(id.as_str()))
                    .filter(|(k, t)| !crate::state::is_mail_run_id(k) && matches_filter(k, t))
                    .collect();
                let matched = v.len();
                if has_resting {
                    v.retain(|(id, t)| t.turn == "running" || t.pending > 0 || active_ids.contains(id.as_str()));
                }
                (matched, v)
            } else {
                let mut v: Vec<(&String, &crate::model::ThreadMeta)> = m.threads
                    .iter()
                    .filter(|(id, t)| !crate::state::is_mail_run_id(id) && matches_filter(id, t))
                    .collect();
                let matched = v.len();
                if has_resting {
                    v.retain(|(id, t)| t.turn == "running" || t.pending > 0 || active_ids.contains(id.as_str()));
                }
                (matched, v)
            }
        }
    };
    let total = hits.len();
    // Partition at both page boundaries. Only sort and clone the selected metadata.
    let cmp = |a: &(&String, &crate::model::ThreadMeta), b: &(&String, &crate::model::ThreadMeta)| {
        b.1.activity.cmp(&a.1.activity).then_with(|| a.0.cmp(b.0))
    };
    let start = offset.min(total);
    if start > 0 && start < total {
        hits.select_nth_unstable_by(start, cmp);
    }
    let window = &mut hits[start..];
    if window.len() > limit {
        window.select_nth_unstable_by(limit, cmp);
    }
    let end = window.len().min(limit);
    let window = &mut window[..end];
    window.sort_unstable_by(cmp);
    Ok(ThreadPageQueryResult {
        total,
        hidden: matched.saturating_sub(total),
        rows: window.iter().map(|(id, t)| ListRow::from_meta(id, t)).collect(),
    })
}

impl Agents {
    pub fn seq_n(&self) -> u64 { self.seq() }
    pub fn gen_of(&self, thread: &str) -> Option<String> { self.gens.lock().unwrap().get(thread).cloned() }
    pub fn set_gen(&self, thread: &str, gen: &str) { self.gens.lock().unwrap().insert(thread.into(), gen.into()); }
    /// `commit_events` for what somebody waits to hear of.
    pub(super) async fn stored(&self, ev: Vec<Value>) -> Result<(), String> { self.hub.commit_many(&ev).await.map(|_| ()).map_err(|e| { self.stats.commit_errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed); eprintln!("agents: could not write {} events: {e:#}", ev.len()); super::NOT_STORED.to_string() }) }
    pub async fn commit_events(&self, ev: Vec<Value>) { if let Err(e) = self.hub.commit_many(&ev).await { self.stats.commit_errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed); eprintln!("agents: could not write {} events: {e:#}", ev.len()) } }

    pub(crate) async fn same_project(&self, a: &str, b: &str) -> bool { if crate::net::far::is(a) { return true } /* a thread of another of the owner's machines (net/rpc.rs vouched for the link) */ if let Some(m) = self.mailroom() { if let Some(v) = m.reach(a, b).await { return v } } let w = self.world().await; match (w.threads.get(a), w.threads.get(b)) { (Some(x), Some(y)) => !y.deleted && x.project == y.project, _ => false } }

    /// Mcp.thread_json.w (without `parent`: the JS binary the fixtures come from does not write it).
    /// Snapshots all in-memory fields in ONE `agents.world` lock acquisition (zero DiskMap I/O under lock).
    pub(super) async fn thread_json(&self, id: &str) -> Option<Value> {
        let m = self.hub.model().await; let t = m.threads.get(id)?.clone(); drop(m);
        let (has_approval, has_input, bg_raw, watch_raw, parent, model) = {
            let w = self.world().await;
            let mut app = false;
            let mut inp = false;
            for a in w.asks.values() {
                if a.thread == id {
                    if a.kind == "approval" { app = true; }
                    else if matches!(a.kind.as_str(), "input" | "plan" | "browser") { inp = true; }
                }
            }
            let bg_raw = w.bg_nonempty.get(id).cloned();
            let watch_raw = w.watch_nonempty.get(id).cloned();
            let wt = w.threads.get(id);
            let parent = if wt.is_some_and(|x| !x.deleted) {
                let p_ref = w.parent_overrides.get(id).or_else(|| w.parents.get(id));
                match p_ref {
                    Some(p) if !p.is_empty() && p != id && w.threads.get(p).is_some_and(|x| !x.deleted && x.project == t.project) => p.clone(),
                    _ => String::new(),
                }
            } else {
                String::new()
            };
            let model = wt.map_or(t.model.clone(), |x| x.model.clone());
            (app, inp, bg_raw, watch_raw, parent, model)
        };
        let work_rows: Vec<String> = bg_raw.as_deref().map(super::bg::lines).into_iter().flatten()
            .chain(watch_raw.as_deref().map(super::bg::lines).into_iter().flatten().filter(|l| super::bg::doing(l).strip_prefix(super::bg::ENDED).map_or(true, |x| x == "unknown")))
            .collect();
        let busy = work_rows.len();
        let titles: Vec<String> = work_rows.iter().map(|l| super::bg::work_title(l)).collect();
        let phase = if t.pending > 0 || has_approval { "approval" }
            else if has_input { "input" }
            else { match t.turn.as_str() { "running" => "working", "failed" => "failed", _ if busy > 0 => "monitoring", "completed" => "complete", "interrupted" => "stopped", _ => "idle" } };
        Some(json!({"id":id,"project":t.project,"title":t.title,"provider":t.provider,"model":model,"turn":t.turn,"activity":t.activity,"parent":parent,"phase":phase,"waiting":busy,"work":titles}))
    }

    /// Batched `thread_json` for `tool_list` and `list_for_far`: takes ONE `agents.world` lock,
    /// extracts only sparse overrides (`parent_hits`, tiny `bg_nonempty`/`watch_nonempty`/`asks` maps)
    /// without allocating a per-row snapshot Vec or probing sparse maps 14k times under lock,
    /// drops `agents.world` immediately, and materializes work lines + JSON completely off-lock.
    pub(super) async fn threads_json(&self, mut rows: Vec<ListRow>) -> Vec<Value> {
        if rows.is_empty() { return vec![] }
        let snap = {
            let w = self.world().await;
            threads_json_lock_snap(&w, &mut rows)
        };
        finalize_threads_json(rows, snap)
    }

    pub async fn tool_caps(&self, thread: &str) -> (bool, Value) {
        let me = self.thread_json(thread).await.map(|mut v| { v.as_object_mut().map(|o| { o.remove("parent"); o.remove("phase"); o.remove("waiting"); o.remove("work"); }); v }).unwrap_or(Value::Null);
        (true, json!({"providers":self.host.models,"maxDepth":3,"thread":me,"depth":0}))
    }
    pub async fn tool_list(&self, thread: &str, args: &Value) -> (bool, Value) {
        let bot = match self.mailroom() {
            Some(m) => m.reach(thread, thread).await == Some(true),
            None => false,
        };
        let want_settled = args["settled"] == true;
        // Combine thread existence + project lookup + active_ids_for_page into ONE `agents.world` read.
        let (project, preloaded_active) = {
            let w = self.world().await;
            let Some(t) = w.threads.get(thread) else { return fail(NOT_HERE) };
            let proj = (!bot).then(|| t.project.clone());
            let active = if want_settled {
                None
            } else {
                Some(w.active_ids_for_page(proj.as_deref()))
            };
            (proj, active)
        };
        self.thread_page_with_active(thread, project.as_deref(), args, preloaded_active).await
    }

    /// Local and paired-machine listings share ordering, filtering and response
    /// limits. Only the caller decides scope. A missing project means all projects.
    /// Settled and archived threads that own no work are left out unless `settled`
    /// is true: `hidden` counts those the filters would otherwise have matched.
    pub(super) async fn thread_page(&self, caller: &str, project: Option<&str>, args: &Value) -> (bool, Value) {
        self.thread_page_with_active(caller, project, args, None).await
    }

    async fn thread_page_with_active(
        &self,
        caller: &str,
        project: Option<&str>,
        args: &Value,
        preloaded_active: Option<(bool, std::sync::Arc<std::collections::HashSet<String>>)>,
    ) -> (bool, Value) {
        let page = mcp::page::Page::new(args);
        let query = sv(args, "query").trim().to_lowercase();
        let turn = sv(args, "turn").trim();
        let want_settled = args["settled"] == true;
        let matches_filter = |id: &str, t: &crate::model::ThreadMeta| {
            !t.deleted
                && project.map_or(!t.project.is_empty(), |p| t.project == p)
                && (!caller.is_empty() || !crate::state::is_mail_run_id(id))
                && (turn.is_empty() || turn == t.turn)
                && (query.is_empty()
                    || contains_ci(id, &query)
                    || contains_ci(&t.title, &query))
        };
        // Snapshot visibility rules before reading the model: never hold model.read across mailroom/world awaits.
        let room_opt = self.mailroom();
        let mut vis = if let Some(ref room) = room_opt {
            if let Some(f) = room.visibility_for(caller).await {
                PageVis::Filter(f)
            } else {
                // Fallback for test doubles that only override `hidden`/`filter_visible`:
                // apply scope + turn + query before cloning IDs.
                let ids = {
                    let m = self.hub.model().await;
                    if (project.is_none() || project.is_some_and(|p| !p.is_empty())) && (turn == "running" || turn == "failed") {
                        m.active_turns
                            .iter()
                            .filter(|id| m.threads.get(id.as_str()).is_some_and(|t| matches_filter(id, t)))
                            .cloned()
                            .collect()
                    } else if let Some(p) = project.filter(|p| !p.is_empty()) {
                        m.threads_by_project
                            .get(p)
                            .into_iter()
                            .flatten()
                            .filter(|id| m.threads.get(id.as_str()).is_some_and(|t| matches_filter(id, t)))
                            .cloned()
                            .collect()
                    } else {
                        m.threads
                            .iter()
                            .filter(|(id, t)| matches_filter(id, t))
                            .map(|(id, _)| id.clone())
                            .collect()
                    }
                };
                PageVis::Ids(room.filter_visible(caller, ids).await)
            }
        } else {
            PageVis::NoMailroom
        };
        // Read before the model: the two locks are never held together.
        // Invert the snapshot when `settled` is false: collect only the small active/non-resting
        // project set (~hundreds) via `World::active_ids_for_page` instead of scanning 14k+ threads.
        let (has_resting, active_ids): (bool, std::sync::Arc<std::collections::HashSet<String>>) = if want_settled {
            (false, Default::default())
        } else if let Some(pre) = preloaded_active {
            pre
        } else {
            let w = self.world().await;
            w.active_ids_for_page(project)
        };
        let proj_non_empty = project.filter(|p| !p.is_empty());
        let scoped_ok = project.is_none() || proj_non_empty.is_some();
        let use_chunked_scan = scoped_ok
            && !matches!(vis, PageVis::Ids(_))
            && (!query.is_empty() || (!turn.is_empty() && turn != "running" && turn != "failed"));
        let (total, hidden, rows) = loop {
            let res = if use_chunked_scan {
                let mut cursor: Option<(std::cmp::Reverse<u64>, String)> = None;
                let mut matched = 0usize;
                let mut total = 0usize;
                let mut rows = Vec::with_capacity(page.limit);
                let mut chunk_err: Option<Vec<String>> = None;
                loop {
                    let step = {
                        let m = self.hub.model().await;
                        thread_page_scan_chunk(
                            &m,
                            &vis,
                            caller,
                            proj_non_empty,
                            turn,
                            &query,
                            has_resting,
                            &active_ids,
                            page.offset,
                            page.limit,
                            cursor.as_ref(),
                            &mut matched,
                            &mut total,
                            &mut rows,
                        )
                    };
                    match step {
                        Ok(Some(next)) => cursor = Some(next),
                        Ok(None) => break,
                        Err(pcheck) => {
                            chunk_err = Some(pcheck);
                            break;
                        }
                    }
                }
                match chunk_err {
                    Some(pcheck) => Err(pcheck),
                    None => Ok(ThreadPageQueryResult {
                        total,
                        hidden: matched.saturating_sub(total),
                        rows,
                    }),
                }
            } else {
                let m = self.hub.model().await;
                thread_page_query(
                    &m,
                    &vis,
                    caller,
                    project,
                    turn,
                    &query,
                    want_settled,
                    has_resting,
                    &active_ids,
                    page.offset,
                    page.limit,
                )
            };
            match res {
                Ok(done) => break (done.total, done.hidden, done.rows),
                Err(private_check) => {
                    // Rare path: resolve only the handful of `mailcoord-*` private back-office candidates off `model.read`.
                    if let (Some(room), PageVis::Filter(f)) = (&room_opt, &mut vis) {
                        let kept: std::collections::HashSet<String> = room
                            .filter_visible(caller, private_check.clone())
                            .await
                            .into_iter()
                            .collect();
                        for id in private_check {
                            if kept.contains(&id) {
                                f.allow_runs.insert(id);
                            } else {
                                f.deny_extra.insert(id);
                            }
                        }
                    }
                }
            }
        };
        let rows = self.threads_json(rows).await;
        let mut body = page.answer("threads", total, rows, |row| json!({
            "id":row["id"], "turn":row["turn"], "phase":row["phase"], "waiting":row["waiting"],
            "title":sv(row, "title").chars().take(160).collect::<String>(), "truncated":true
        }));
        if hidden > 0 { body["hidden"] = json!(hidden) }
        (true, body)
    }
    pub async fn tool_read(&self, thread: &str, a: &Value) -> (bool, Value) {
        let target = sv(a, "threadId"); if !self.same_project(thread, target).await { return fail(NOT_HERE) }
        let limit = a.get("limit").and_then(|l| l.as_u64().or_else(|| l.as_str().and_then(|s| s.parse().ok()))).unwrap_or(40).min(1000) as usize;
        let max_bytes = a.get("maxBytes").and_then(|l| l.as_u64().or_else(|| l.as_str().and_then(|s| s.parse().ok()))).unwrap_or(160 * 1024).clamp(1024, 192 * 1024) as usize;
        let mut rows: Vec<crate::model::Row> = vec![]; let mut before = 0u64;
        while rows.len() < limit {
            let page = match self.hub.page(target, before, 32).await { Ok(p) => p, Err(_) => break };
            if page.rows.is_empty() { break }
            let oldest = page.rows.iter().map(|r| r.ord).min().unwrap_or(0); rows.extend(page.rows.into_iter().filter(|r| before == 0 || r.ord < before));
            if oldest <= 1 || page.below == 0 { break } before = oldest;
        }
        rows.sort_by_key(|r| r.seq); rows.dedup_by_key(|r| r.seq); let skip = rows.len().saturating_sub(limit);
        let status = self.thread_json(target).await.unwrap_or(Value::Null);
        let overhead = status.to_string().len() + target.len() + 64;
        let budget = max_bytes.saturating_sub(overhead);
        let mut kept: Vec<Value> = vec![];
        let mut used = 0usize;
        let mut truncated = false;
        let mut all_entries: Vec<Value> = rows.into_iter().skip(skip).map(|r| if r.kind == "msg" { json!({"kind":"message","role":r.role,"text":r.text,"at":r.at}) } else { json!({"kind":"activity","tone":r.role,"tool":r.akind,"summary":r.text,"at":r.at}) }).collect();
        while let Some(mut entry) = all_entries.pop() {
            let sz = entry.to_string().len() + 1;
            if kept.is_empty() && sz > budget {
                let field = if entry.get("text").and_then(Value::as_str).is_some() { "text" } else { "summary" };
                if let Some(s) = entry.get(field).and_then(Value::as_str).map(str::to_string) {
                    let mut lo = 0usize;
                    let mut hi = s.len();
                    let mut best = String::from("… [truncated]");
                    while lo <= hi {
                        let mid = lo + (hi - lo) / 2;
                        let mut cut = mid;
                        while cut > 0 && !s.is_char_boundary(cut) { cut -= 1; }
                        let cand = format!("{}… [truncated]", &s[..cut]);
                        entry[field] = json!(cand);
                        if entry.to_string().len() + 1 <= budget {
                            best = cand;
                            lo = mid + 1;
                        } else if mid == 0 {
                            break;
                        } else {
                            hi = mid - 1;
                        }
                    }
                    entry[field] = json!(best);
                }
                truncated = true;
                kept.push(entry);
                break;
            }
            if !kept.is_empty() && used + sz > budget {
                truncated = true;
                break;
            }
            used += sz;
            kept.push(entry);
        }
        kept.reverse();
        let mut out = json!({"threadId":target,"status":status,"entries":kept});
        if truncated { out["truncated"] = json!(true); }
        (true, out)
    }
    pub async fn tool_send(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let target = sv(a, "threadId"); let text = if sv(a, "text").trim().is_empty() { sv(a, "message") } else { sv(a, "text") };
        if text.trim().is_empty() { return fail("thread_send needs a non-empty `text` (the message); nothing was sent") }
        let to_uber = match self.mailroom() { Some(m) => m.chat_is(target).await, None => false }; // Lr.may: any thread may write to the uberbot's own
        if !to_uber && !self.same_project(thread, target).await { return fail(NOT_HERE) }
        // `_msg`: the id a linked machine gave a send it may post again (its answer lost): the same message, taken once (Hub.dup)
        let given = sv(a, "_msg"); let msg = if !given.is_empty() && given.len() <= 64 && given.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) { format!("t:{thread}:{given}") } else { format!("t:{thread}:{}", hub_id("m", now_s(), self.seq())) };
        match self.inbound("user", target, &msg, text, (format!("thread:{thread}"), "thread".into(), String::new()), vec![]).await { Ok(()) => { let mut out = json!({"threadId":target,"state":"sent"}); if self.waits_for_tool(target, &msg).await { out["note"] = json!(super::toolwait::NOTE) } (true, out) } Err(e) => fail(&e) }
    }
    pub async fn tool_update(&self, thread: &str, a: &Value) -> (bool, Value) {
        let target = if sv(a, "threadId").is_empty() { thread } else { sv(a, "threadId") };
        if crate::net::far::is(target) { return fail("name the thread (threadId)") }
        if !self.same_project(thread, target).await { return fail(NOT_HERE) }
        if a.get("provider").is_some() || a.get("model").is_some() || a.get("effort").is_some() { return self.tool_update_provider(thread, target, a).await }
        if a.get("account").is_some() { if a.get("title").is_some() || a.get("report").is_some() || a.get("parent").is_some() { return fail("account cannot be combined with title, report or parent") } return self.tool_update_account(thread, target, a).await }
        // pinned: the sidebar's Pin and Unpin (thread.pin / thread.unpin); alone, like account
        if let Some(pv) = a.get("pinned") {
            let on = match pv { Value::Bool(b) => *b, Value::String(v) if v == "true" => true, Value::String(v) if v == "false" => false, _ => return fail("pinned is true or false") };
            if a.get("title").is_some() || a.get("report").is_some() || a.get("parent").is_some() { return fail("pinned cannot be combined with title, report or parent") }
            let (was, keyed) = pin_state(target);
            if was != on { let now = now_s(); let mut ev = vec![json!({"$":"ThreadPinned","id":target,"pinned":on,"at":now})];
                if on && keyed { ev.push(json!({"$":"ThreadOrdered","id":target,"section":"pinned","key":"","at":now})) }
                self.commit_events(ev).await; }
            return (true, json!({"threadId":target,"pinned":on}))
        }
        // parent alone: Hub.thread_parent, as the sidebar's move (thread.reparent / thread.detach): empty detaches; the title is left alone
        if let Some(pv) = a.get("parent") {
            if a.get("title").is_some() || a.get("report").is_some() { return fail("parent cannot be combined with title or report") }
            let Some(parent) = pv.as_str().map(str::trim) else { return fail("parent is a thread id, or empty for top level") };
            if !parent.is_empty() {
                let w = self.world().await;
                let live = |id: &str| w.threads.get(id).filter(|t| !t.deleted);
                let (Some(t), Some(p)) = (live(target), live(parent)) else { return fail("parent must be a live conversation in the same project") };
                if parent == target || t.project != p.project { return fail("parent must be a live conversation in the same project") }
                let mut cur = parent.to_string(); // the new ancestry never comes back to the thread (at most 64 deep)
                for _ in 0..64 { if cur.is_empty() { break } if cur == target { return fail("that parent would make a cycle") } cur = w.tree_raw(&cur) }
                if !cur.is_empty() { return fail("that parent would make a cycle") }
            }
            let now = now_s(); let mut ev = vec![json!({"$":"ThreadParentSet","id":target,"parent":parent,"at":now})];
            if !parent.is_empty() { ev.push(json!({"$":"SettingSet","key":format!("thread.tree.{parent}"),"value":"1","at":now})) } // its parent opens, so the moved row shows
            self.commit_events(ev).await;
            return (true, json!({"threadId":target,"parent":parent}))
        }
        let title = sv(a, "title").trim().to_string();
        let flag = match a.get("report") { Some(Value::Bool(b)) => Some(*b), Some(Value::String(v)) if v == "true" => Some(true), Some(Value::String(v)) if v == "false" => Some(false), _ => None };
        if let (Some(on), true) = (flag, title.is_empty()) { // Mcp.report.k: a launched thread's reports turned off or on (its launcher stays)
            let by = self.world().await.launched.get(target).map(|x| x.0.clone()).unwrap_or_default();
            if by.is_empty() { return fail("nobody launched that thread, so it has no reports to change") }
            self.commit_events(vec![json!({"$":"ThreadLaunched","id":target,"by":by,"report":on,"at":now_s()})]).await;
            return (true, json!({"threadId":target,"report":on}))
        } if title.is_empty() { // regenerate: the title model writes a new one from the conversation; a title the person typed is kept unless `force` is true
            let force = matches!(a.get("force"), Some(Value::Bool(true)));
            return match self.retitle(target, None, force).await { Ok(t) => (true, json!({"threadId":target,"title":t})), Err(e) => fail(&e) } }
        self.commit_events(vec![json!({"$":"ThreadRenamed","id":target,"title":title,"at":now_s()})]).await;
        (true, json!({"threadId":target,"title":title}))
    }
    /// thread_update {provider?, model?, account?}: the person's own switch (`thread.provider`), between turns. The conversation is kept as a switch
    /// by hand or by the fallback chain keeps it: the new provider gets what it has not seen with the next message. A choice made this way is the
    /// thread's own from then on (the chain's bookkeeping is cleared, so it is not moved back up by itself). Answers the saved status.
    async fn tool_update_provider(&self, thread: &str, target: &str, a: &Value) -> (bool, Value) {
        if a.get("title").is_some() || a.get("report").is_some() || a.get("parent").is_some() || a.get("pinned").is_some() { return fail("provider and model cannot be combined with title, report, parent or pinned") }
        let (from, was_model, running) = { let w = self.world().await; match w.threads.get(target) { Some(t) => (t.provider.clone(), t.model.clone(), w.running(target)), None => return fail("No such thread.") } };
        let to = { let p = sv(a, "provider").trim().to_lowercase(); if p.is_empty() { from.clone() } else { p } };
        if to != "claude" && super::providers::driver(&to).is_none() { return fail(&format!("{to} is not a provider this hub runs (orchestrator_capabilities lists them)")) }
        let raw_model = match a.get("model") { Some(Value::String(m)) => m.trim().to_string(), Some(Value::Null) | None => if to == from { was_model.clone() } else { String::new() }, Some(_) => return fail("model is a string (empty for the provider's default)") };
        // a model named loosely ("sol6.2medium") is the one exact id it matches, its trailing word the effort (settings/model_find.rs)
        let given = matches!(a.get("model"), Some(Value::String(m)) if !m.trim().is_empty());
        let (raw_model, effort) = if !given && sv(a, "effort").trim().is_empty() { (raw_model, String::new()) } else {
            match crate::settings::model_find::resolve(&crate::settings::models::info_value(), &to, if given { &raw_model } else { "" }, sv(a, "effort")) {
                Ok(f) => (if given { f.model } else { raw_model }, f.effort), Err(e) => return fail(&e) } };
        let model = crate::settings::models::sanitize_model_now(&to, &raw_model);
        if running { return fail(if target == thread { "a thread's provider and model change between turns, and this is its turn: ask from another thread, or the person, once it ends" } else { "a provider changes between turns: that thread is running; thread_interrupt it first, or wait for its turn to end" }) }
        if to != from || model != was_model {
            let Some(h) = self.hub.rpc_for("thread.provider") else { return fail("switching providers is not available") };
            let r = h.call(&self.hub, &crate::api::Caller { gen: "agents".into(), client: 0 }, &json!(0), "thread.provider", &json!({"thread":target,"provider":to,"model":model})).await.into_iter().next().unwrap_or(Value::Null);
            if r["ok"] != true { return fail(r["error"].as_str().unwrap_or("the provider could not be changed")) }
        }
        if !effort.is_empty() {
            let Some(h) = self.hub.rpc_for("thread.effort") else { return fail("setting the effort is not available") };
            let _ = h.call(&self.hub, &crate::api::Caller { gen: "agents".into(), client: 0 }, &json!(0), "thread.effort", &json!({"thread":target,"effort":effort})).await;
        }
        let mut out = self.thread_json(target).await.unwrap_or(Value::Null); out["threadId"] = json!(target);
        if a.get("account").is_some() { // the account is the new provider's, chosen as thread_update {account} alone chooses one
            let (ok, v) = self.tool_update_account(thread, target, a).await;
            if !ok { let e = v["error"].as_str().unwrap_or("the account could not be selected"); return fail(&format!("now on {to}{}, but the account was not changed: {e}", if model.is_empty() { String::new() } else { format!(" ({model})") })) }
            out["account"] = v["account"].clone();
        }
        (true, out)
    }
    pub async fn tool_interrupt(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let target = sv(a, "threadId"); if !self.same_project(thread, target).await { return fail(NOT_HERE) }
        if !self.world().await.running(target) { return (true, json!({"threadId":target,"state":"not running"})) }
        self.stopped_by.lock().unwrap().insert(target.to_string(), thread.to_string()); // Launch.tell: a launcher that stops its own thread is not told
        let r = self.interrupt(target).await; if let Some(m) = self.mailroom() { m.stopping(target).await } /* Run.queue.hold */ match r { Ok(()) => (true, json!({"threadId":target,"state":"interrupted"})), Err(e) => { self.stopped_by.lock().unwrap().remove(target); fail(&e) } } // an interrupt that failed leaves no mark: the thread's next real end is reported
    }
    /// The Settle button for an agent: this thread (or another of the project) is settled, as `thread.settle` does.
    pub async fn tool_settle(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let target = if sv(a, "threadId").is_empty() { thread } else { sv(a, "threadId") };
        if crate::net::far::is(target) { return fail("name the thread (threadId)") }
        if !self.same_project(thread, target).await { return fail(NOT_HERE) }
        if pin_state(target).0 { return fail("the person pinned that thread, so it stays where it is; thread_update {pinned: false} first if they asked to settle it") }
        self.commit_events(vec![json!({"$":"ThreadSettled","id":target,"manual":true,"at":now_s()})]).await;
        // another thread is stopped as the person's Settle stops it (its turn, its agent process); the caller's own turn ends by itself
        if target != thread {
            if self.world().await.running(target) { self.stopped_by.lock().unwrap().insert(target.to_string(), thread.to_string()); let _ = self.interrupt(target).await; if let Some(m) = self.mailroom() { m.stopping(target).await } }
            let _ = self.stop(target).await;
        }
        self.settle_work(target).await;
        (true, json!({"threadId":target,"settled":true}))
    }
    pub async fn tool_wait(&self, thread: &str, a: &Value) -> (bool, Value) {
        let target = sv(a, "threadId"); if !self.same_project(thread, target).await { return fail(NOT_HERE) }
        let end = tokio::time::Instant::now() + if a.get("_now").and_then(Value::as_bool).unwrap_or(false) { Duration::ZERO } else { Duration::from_secs(wait_clamp(a.get("timeoutMs").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(30000))) };
        loop {
            let (running, (busy, titles)) = { let w = self.world().await; (w.running(target), w.work(target)) }; let done = !running && busy == 0; // Mcp.done.w: nothing out of hand either
            let mail = !done && self.mail_waits(thread); // a message for the caller waits behind this call: it ends now (agents/arrive.rs)
            if done || mail || tokio::time::Instant::now() >= end {
                let last = self.last_reply(target).await; let turn = self.hub.model().await.threads.get(target).map(|t| t.turn.clone()).unwrap_or_default();
                let mut out = json!({"threadId":target,"turn":turn,"done":done,"waiting":busy,"work":titles,"lastReply":last.chars().take(8000).collect::<String>()});
                if mail { out["note"] = json!(super::arrive::WAIT_ENDED) }
                return (true, out)
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    async fn last_reply(&self, target: &str) -> String {
        let page = self.hub.page(target, 0, 32).await.ok();
        page.and_then(|p| p.rows.into_iter().filter(|r| r.kind == "msg" && r.role == "assistant" && r.thread == target).max_by_key(|r| r.seq)).map(|r| r.text).unwrap_or_default()
    }

    /// Why a coordinator's chat does not run `tool` here, with the launch that does (bots/own.rs); None lets the call go on.
    pub async fn coordinator_refusal(&self, thread: &str, tool: &str) -> Option<Value> {
        let kind = crate::bots::own::heavy(tool)?;
        if !self.world().await.coordinates(thread) { return None }
        Some(crate::bots::own::refusal(tool, kind, &self.last_asked(thread).await))
    }
    /// A call to one of the person's own MCP servers from a coordinator's chat: a few look-ups a turn, then a thread does it.
    pub async fn coordinator_lookup(&self, thread: &str, tool: &str) -> Option<String> {
        let turn = { let w = self.world().await; if !w.coordinates(thread) { return None } w.threads.get(thread).map_or(0, |t| t.running_at) };
        let n = { let mut m = self.lookups.lock().unwrap(); let e = m.entry(thread.to_string()).or_insert((turn, 0)); if e.0 != turn { *e = (turn, 0) } e.1 += 1; e.1 };
        if n <= crate::bots::own::LOOKUPS { return None }
        let r = crate::bots::own::refusal(tool, "research past a quick look", &self.last_asked(thread).await);
        Some(format!("{} Call: {}", r["error"].as_str().unwrap_or(""), r["next"]))
    }
    /// The person's newest message in `thread`.
    async fn last_asked(&self, thread: &str) -> String {
        let page = self.hub.page(thread, 0, 64).await.ok();
        page.and_then(|p| p.rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user" && r.thread == thread).max_by_key(|r| r.seq)).map(|r| r.text).unwrap_or_default()
    }

    /// Rules.refusal for a tool call by this thread: the rules that apply, the person's newest message in the thread. "" lets it through.
    pub async fn rule_refusal(self: &Arc<Self>, thread: &str, tool: &str) -> String {
        if tool.is_empty() { return String::new() }
        let (project, bot, rm) = {
            let w = self.world().await;
            (
                w.threads.get(thread).map(|t| t.project.clone()).unwrap_or_default(),
                w.bot(thread).to_string(),
                w.rules.clone(),
            )
        };
        let rules = super::rules::rules_for(&rm, &bot, &project);
        if !rules.iter().any(|o| o.get("enforce").and_then(Value::as_bool).unwrap_or(false)) { return String::new() }
        let page = self.hub.page(thread, 0, 64).await.ok();
        let last = page.and_then(|p| p.rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user" && r.thread == thread).max_by_key(|r| r.seq)).map(|r| r.text).unwrap_or_default();
        super::rules::refusal(&rules, tool, &last)
    }

    /// Hub.answer: the person answers an ask. One the log does not take is no answer: the card stays open, nobody is given it, and the person is told. It closes once; a parked agent request gets its reply; a plan answered "implement" leaves plan mode and asks for the work.
    pub async fn answer(self: &Arc<Self>, ask: &str, answer: &str) -> Result<(), String> {
        let a = { let w = self.world().await; w.asks.get(ask).cloned() };
        let Some(a) = a else { return Ok(()) }; // ask_closes_once: an ask already closed (or never opened) changes nothing
        if a.kind == "approval" && !["accept", "session", "decline", "deny"].contains(&answer) && !(a.tool == crate::settings::proposal::TOOL && crate::settings::proposal::answer_ok(answer)) { return Err(format!("\"{answer}\" is not an answer to an approval: use accept, session or decline")) } // not silently a decline: the ask stays open
        if crate::files::rv::checks_answer(&self.hub.cfg.home.to_string_lossy(), ask, answer) { // Checks.answer.k: a project's own checks ask closes with no "answer" activity
            let pend = self.pending_ev(&a.thread, 0, ask, now_s()).await; self.stored(vec![json!({"$":"AskClosed","id":ask,"answer":answer,"at":now_s()}), pend]).await?;
            if let Some(p) = self.parked.lock().unwrap().remove(ask) { let _ = p.tx.send(answer.to_string()); }
            return Ok(())
        }
        let (now, th) = (now_s(), a.thread.clone());
        if a.tool == super::snapguard::GIT_TOOL { return self.git_answer(ask, &th, answer).await } // #1163: git missing, Install Git
        if a.tool == super::snapguard::RESTORE_TOOL { return self.restore_answer(ask, &th, answer).await } // #1163: restore to before a turn, or keep it
        if a.tool == crate::mcpx::tools::TOOL { return crate::mcpx::tools::answer(self, ask, &th, &a.options, answer).await } // Settings > MCP: an agent's server change, confirmed or not
        if let Some(sid) = a.tool.strip_prefix("mcp_oauth:") {
            if let Some(m) = crate::mcpx::svc::get() {
                if answer.eq_ignore_ascii_case("cancel") || answer.eq_ignore_ascii_case("decline") || answer.is_empty() {
                    m.dismiss_auth_ask(sid, ask).await;
                } else {
                    let _ = m.start_oauth(sid, crate::mcpx::oauth::CallbackMode::Loopback).await;
                }
            }
            return Ok(());
        }
        if a.tool == crate::skillx::tools::TOOL { return crate::skillx::tools::answer(self, ask, &th, &a.options, answer).await } // Settings > Skills: a scripted skill change, confirmed or not
        if a.tool == crate::settings::proposal::TOOL { return crate::settings::proposal::answer_ask(self, ask, &th, &a.options, answer, now).await }
        if a.tool == crate::settings::order::PICK_TOOL { // the list of what would be ordered: a tap flips an item and the card is drawn again; anything else answers it
            use crate::settings::order as od;
            let ans = answer.trim();
            let off_now = { let w = self.world().await; w.setting(&od::pick_key(ask)).to_string() };
            if let Some(i) = od::pick_toggle(ans) { return self.stored(vec![json!({"$":"SettingSet","key":od::pick_key(ask),"value":od::pick_flip(&off_now, i),"at":now_s()})]).await }
            if ans.is_empty() { // dismissed: nothing is ordered and nothing is said for the person; the agent is told
                let ev = vec![json!({"$":"AskClosed","id":ask,"answer":"","at":now}), json!({"$":"SettingSet","key":od::pick_key(ask),"value":"","at":now}), self.answer_ev(&th, &a, "", now)];
                return self.put_away(ask, &th, ev, &a.detail).await
            }
            let items: Vec<&str> = a.options.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect();
            let added = if ans == "go" { "" } else { ans };
            let text = od::pick_answer(&items, &od::pick_off(&off_now), added);
            let pend = self.pending_ev(&th, 0, ask, now).await;
            self.stored(vec![json!({"$":"AskClosed","id":ask,"answer":text,"at":now}), json!({"$":"SettingSet","key":od::pick_key(ask),"value":"","at":now}), pend]).await?;
            return self.deliver(&th, &hub_id("m", now, self.seq()), &text, None, vec![]).await
        }
        if a.tool.starts_with("order_ask") { // Hub.answer.order: it parks nothing: the answer is the person's message, which starts (or queues) the agent's turn however long they took
            if answer.trim().is_empty() { // dismissed: no words of the person's, the agent is told to go on
                let ev = vec![json!({"$":"AskClosed","id":ask,"answer":"","at":now}), self.answer_ev(&th, &a, "", now)];
                return self.put_away(ask, &th, ev, &a.detail).await
            }
            let pend = self.pending_ev(&th, 0, ask, now).await; self.stored(vec![json!({"$":"AskClosed","id":ask,"answer":answer,"at":now}), pend]).await?;
            if a.tool == crate::settings::order::STOCK_TOOL { return crate::settings::order::stock_answered(self, &th, &a.options, answer).await }
            return self.deliver(&th, &hub_id("m", now, self.seq()), crate::settings::order::answer_text(answer), None, vec![]).await
        }
        // Structured multi-select input asks (`ask_user`, `AskUserQuestion`, `ask_question`, `request_user_input`):
        // `toggle:<idx>` updates the selection without closing; `submit` / `submit:<extra>` resolves and closes.
        let mut resolved_answer = answer.to_string();
        let mut clear_sel_key = false;
        if a.kind == "input" {
            if let Some(spec) = super::ask::parse_stored(&a.options) {
                if spec.multi {
                    let skey = super::ask::sel_key(ask);
                    let sel_now = { let w = self.world().await; w.setting(&skey).to_string() };
                    if let Some(idx) = super::ask::sel_toggle(answer) {
                        if idx < spec.choices.len() {
                            self.stored(vec![json!({"$":"SettingSet","key":skey,"value":super::ask::sel_flip(&sel_now, idx),"at":now})]).await?;
                        }
                        return Ok(());
                    }
                    if answer == "submit" || answer.starts_with("submit:") {
                        let extra = answer.strip_prefix("submit:").unwrap_or("");
                        resolved_answer = super::ask::sel_submit_answer(&spec.choices, &super::ask::sel_indices(&sel_now), extra);
                        if resolved_answer.is_empty() {
                            return Ok(());
                        }
                        clear_sel_key = true;
                    } else if !sel_now.is_empty() {
                        clear_sel_key = true;
                    }
                }
            }
        }
        let answer = resolved_answer.as_str();
        // An answered question, not an approval, gives the thread's browser page back to its agent.
        if a.wake || matches!(a.kind.as_str(), "input" | "plan") { if let Some(d) = crate::term::driver::get(&self.hub) { d.person_spoke(&th).await } }
        // Reserve space before closing a provider request. If the actor has gone
        // away, leave the card intact instead of losing the verdict to try_send.
        let target = self.driver_asks.lock().unwrap().get(ask).cloned();
        let permit = if let Some(thread) = target {
            let p = self.actor(&thread).reserve_owned().await.map_err(|_| "The agent stopped".to_string())?;
            if !self.driver_asks.lock().unwrap().contains_key(ask) { return Ok(()) }
            Some(p)
        } else { None };
        let implement = a.kind == "plan" && answer == "implement";
        let revise = if a.kind == "plan" { answer.strip_prefix("revise:").map(str::trim).map(str::to_string) } else { None };
        if let Some(ref fb) = revise { if fb.is_empty() { return Err("Enter feedback to revise the plan.".to_string()) } }
        let (t, had_once, had_ask_once) = {
            let w = self.world().await;
            (w.threads.get(&th).cloned(), !w.setting(&format!("plan.once.{th}")).is_empty(), !w.setting(&format!("plan.ask.once.{ask}")).is_empty())
        };
        // Claude's own question gets the dismissal as its tool's result. Any other provider's dialog only knows "cancelled": its agent is told apart.
        let bare_cancel = permit.is_some() && a.kind == "input" && answer.trim().is_empty() && t.as_ref().is_some_and(|t| t.provider != "claude");
        let mut ev = vec![json!({"$":"AskClosed","id":ask,"answer":answer,"at":now})];
        if clear_sel_key {
            ev.push(json!({"$":"SettingSet","key":super::ask::sel_key(ask),"value":"","at":now}));
        }
        if a.kind == "plan" && had_ask_once {
            ev.push(json!({"$":"SettingSet","key":format!("plan.ask.once.{ask}"),"value":"","at":now}));
        }
        if implement {
            if let Some(t) = t {
                let rt = if t.runtime.is_empty() { "full-access".to_string() } else { t.runtime.clone() };
                let model = crate::settings::models::sanitize_model_now(&t.provider, &t.model);
                ev.push(json!({"$":"ModesSet","id":th,"runtime":rt,"interaction":"default","model":model,"at":now}));
            }
            if had_once { ev.push(json!({"$":"SettingSet","key":format!("plan.once.{th}"),"value":"","at":now})) }
            if !th.is_empty() { ev.push(json!({"$":"SettingSet","key":format!("plan.executing.{th}"),"value":"1","at":now})) }
        } else if let Some(ref fb) = revise {
            if let Some(t) = t {
                let rt = if t.runtime.is_empty() { "full-access".to_string() } else { t.runtime.clone() };
                let model = crate::settings::models::sanitize_model_now(&t.provider, &t.model);
                ev.push(json!({"$":"ModesSet","id":th,"runtime":rt,"interaction":"plan","model":model,"at":now}));
                if (had_ask_once || had_once) && !th.is_empty() {
                    let flag = if t.turn == "running" { "2" } else { "1" };
                    ev.push(json!({"$":"SettingSet","key":format!("plan.once.{th}"),"value":flag,"at":now}));
                }
            }
            if !th.is_empty() { ev.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("k", now, self.seq()),"tone":"info","kind":"answer","summary":format!("Requested plan revision: {}", fb.chars().take(160).collect::<String>()),"at":now})) }
        } else if a.kind == "plan" {
            if !th.is_empty() { ev.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("k", now, self.seq()),"tone":"info","kind":"answer","summary":"Proposed plan dismissed","at":now})) }
        } else if a.tool == "order_quote" && answer == "accept" { // settings/order.rs says it once the files went, or why they did not
        } else if !th.is_empty() && (a.kind == "input" || a.kind == "approval") {
            ev.push(self.answer_ev(&th, &a, answer, now))
        }
        if a.wake { // an agent's `ask_user`: the card closes and the thread wakes in one commit, or neither (Cmd::WakeRide). Dismissed too: it is told to go on
            let spec = match super::ask::parse_stored(&a.options) {
                Some(s) => s,
                None if answer.trim().is_empty() => Default::default(), // a card nobody can read can still be put away
                None => return Err("the question cannot be read".into()),
            };
            let text = format!("Result of {} (request {ask}): {}", a.tool, mcp::shaped(true, &super::ask::tool_result(&spec, answer)));
            ev.insert(0, json!({"$":"SettingSet","key":format!("ask.last.{th}"),"value":text,"at":now})); // first: a batch torn by a power cut leaves the card open, not the answer lost
            let (reply, rx) = tokio::sync::oneshot::channel();
            self.actor(&th).send(super::Cmd::WakeRide { id: format!("answer-{ask}"), text, mode: super::RideMode::Defer, epoch: None, closes: Some((ask.to_string(), ev)), reply }).await.map_err(|_| "The agent stopped".to_string())?;
            return rx.await.unwrap_or_else(|_| Err("The agent stopped".into()))
        }
        if bare_cancel {
            self.put_away(ask, &th, ev, &a.detail).await?;
            if let (Some(p), Some(_)) = (permit, self.driver_asks.lock().unwrap().remove(ask)) { p.send(super::Cmd::Answer { ask: ask.to_string(), answer: String::new() }); }
            return Ok(())
        }
        let pend = self.pending_ev(&th, 0, ask, now).await; ev.push(pend);
        if implement {
            self.deliver(&th, &hub_id("m", now, self.seq()), "Implement the proposed plan.", None, ev).await?;
        } else if let Some(fb) = revise {
            self.deliver(&th, &hub_id("m", now, self.seq()), &format!("Revise the proposed plan based on this feedback:\n\n{fb}"), None, ev).await?;
        } else if a.tool == "order_quote" {
            // the question whether to send an order's files is taken right before its card closes: a hub that stops in between still knows of it, and of
            // several answers at once the first counts. The others are told yes, answered: the card they pressed is closed, and nothing went wrong
            let Some(q) = crate::settings::order::claim(self, ask, answer) else { return Ok(()) };
            // from here on nothing is left half done, also when the app that pressed is gone before this ends. `answered` is the only thing that sends
            // the files: the person's own Send
            let (ag, ask, th, answer) = (self.clone(), ask.to_string(), th.clone(), answer.to_string());
            // An answer the log did not take sends nothing: the card is still open, and the question can be answered again
            tokio::spawn(async move { match ag.stored(ev).await {
                Ok(()) => { crate::settings::order::answered(&ag, &ask, &th, &answer, q); Ok(()) }
                Err(e) => { crate::settings::order::unclaim(&ag, &ask, q); Err(e) }
            } }).await.unwrap_or(Ok(()))?;
        } else {
            self.stored(ev).await?;
        }
        if a.kind == "browser" && a.tool == "task_pause" { if let Some(d) = crate::term::driver::get(&self.hub) { d.answered(ask, answer).await; } } // the paused task tool waits for this answer
        if let Some(p) = self.parked.lock().unwrap().remove(ask) { let _ = p.tx.send(answer.to_string()); }
        if let Some(permit) = permit {
            if self.driver_asks.lock().unwrap().remove(ask).is_some() {
                permit.send(super::Cmd::Answer { ask: ask.to_string(), answer: answer.to_string() });
            }
        }
        Ok(())
    }

    /// The thread's line for an answered ask.
    fn answer_ev(&self, th: &str, a: &super::world::Ask, answer: &str, now: u64) -> Value {
        json!({"$":"ActivityLogged","thread":th,"act":hub_id("k", now, self.seq()),"tone":"info","kind":"answer","summary":mcp::ans_line(&a.kind, &a.tool, &a.detail, answer),"at":now})
    }

    /// A dismissed question whose agent has no result to read it from: `ev` closes the card, in one commit with the note that tells the agent to go on
    /// alone (`ask::dismissed_note`; a turn that runs takes it when it can, an idle thread starts one). A thread no agent can be woken in (archived)
    /// still has its card put away.
    async fn put_away(self: &Arc<Self>, ask: &str, th: &str, ev: Vec<Value>, question: &str) -> Result<(), String> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        let cmd = super::Cmd::WakeRide { id: format!("answer-{ask}"), text: super::ask::dismissed_note(question), mode: super::RideMode::Defer, epoch: None, closes: Some((ask.to_string(), ev.clone())), reply };
        let told = match self.actor(th).send(cmd).await { Ok(()) => rx.await.unwrap_or_else(|_| Err(String::new())), Err(_) => Err(String::new()) };
        if told.as_ref().is_err_and(|e| e == super::NOT_STORED) { return told }
        if told.is_ok() || !self.world().await.asks.contains_key(ask) { return Ok(()) }
        let mut ev = ev; ev.push(self.pending_ev(th, 0, ask, now_s()).await);
        self.stored(ev).await
    }
}

/// (pinned, has a place a drag gave it on the Pinned shelf), from the policies' fold; (false, false) before it is up
fn pin_state(id: &str) -> (bool, bool) {
    crate::statehost::policies().and_then(|p| p.with_state(|st| (st.threads.get(id).map_or(false, |t| t.pinned), st.order_keys.get(id).map_or(false, |k| !k.0.is_empty())))).unwrap_or((false, false))
}

#[cfg(test)]
mod threads_json_tests {
    use super::*;
    use crate::agents::world::{Ask, World, T};

    fn mk_row(id: &str, project: &str, model: &str, turn: &str, pending: u64) -> ListRow {
        ListRow {
            id: id.into(),
            project: project.into(),
            title: format!("Title {id}"),
            provider: "claude".into(),
            model: model.into(),
            turn: turn.into(),
            activity: 100,
            pending,
        }
    }

    #[test]
    fn threads_json_lock_snap_and_finalize_parity() {
        let mut w = World::default();
        w.threads.insert("p".into(), T { project: "proj1".into(), model: "opus".into(), ..Default::default() }.into());
        w.threads.insert("c1".into(), T { project: "proj1".into(), model: "sonnet-override".into(), ..Default::default() }.into());
        w.threads.insert("c2".into(), T { project: "proj1".into(), model: "haiku".into(), ..Default::default() }.into());
        w.threads.insert("c3".into(), T { project: "proj1".into(), model: "opus".into(), ..Default::default() }.into());
        w.parents.insert("c1".into(), "p".into());
        w.parents.insert("c2".into(), "p".into());
        w.parent_overrides.insert("c2".into(), String::new()); // detached
        w.bg_nonempty.insert("c3".into(), "bg1\trunning\tbuild".into());
        w.asks.insert("a1".into(), Ask { thread: "c1".into(), kind: "input".into(), ..Default::default() });

        let mut rows = vec![
            mk_row("p", "proj1", "opus", "running", 0),
            mk_row("c1", "proj1", "opus", "completed", 0),
            mk_row("c2", "proj1", "haiku", "completed", 1),
            mk_row("c3", "proj1", "opus", "completed", 0),
        ];
        let snap = threads_json_lock_snap(&w, &mut rows);
        let out = finalize_threads_json(rows, snap);

        assert_eq!(out[0]["phase"], "working");
        assert_eq!(out[0]["parent"], "");
        assert_eq!(out[1]["model"], "sonnet-override");
        assert_eq!(out[1]["parent"], "p");
        assert_eq!(out[1]["phase"], "input");
        assert_eq!(out[2]["parent"], "");
        assert_eq!(out[2]["phase"], "approval");
        assert_eq!(out[3]["phase"], "monitoring");
        assert_eq!(out[3]["waiting"], 1);
    }

    #[test]
    #[ignore]
    fn bench_threads_json_lock_hold_14k() {
        let mut w = World::default();
        let n = 13_962usize;
        let mut base_rows = Vec::with_capacity(n);
        for i in 0..n {
            let id = format!("t1700000000-{i}");
            let proj = format!("p{}", i % 109);
            w.threads.insert(id.clone(), T { project: proj.clone(), model: "claude-opus-4-6".into(), ..Default::default() }.into());
            if i % 10 == 0 && i >= 109 {
                w.parents.insert(id.clone(), format!("t1700000000-{}", i - 109));
            }
            base_rows.push(mk_row(&id, &proj, "claude-opus-4-6", "completed", 0));
        }
        w.parent_overrides.insert("t1700000000-218".into(), "t1700000000-109".into());
        for i in 0..8 {
            w.bg_nonempty.insert(format!("t1700000000-{i}"), "bg1\trunning\tcmd".into());
            w.watch_nonempty.insert(format!("t1700000000-{}", i + 100), "w1\trunning\twatch".into());
        }
        w.asks.insert("a1".into(), Ask { thread: "t1700000000-5".into(), kind: "approval".into(), ..Default::default() });

        let iters = 30;
        // Baseline: old lock-hold phase (measure lock-hold only, excluding setup clone)
        let mut old_dur = std::time::Duration::ZERO;
        let mut old_count = 0usize;
        for _ in 0..iters {
            let mut rows = base_rows.clone();
            let t0 = std::time::Instant::now();
            let mut snaps: Vec<(String, bool, bool, Option<String>, Option<String>)> = Vec::with_capacity(rows.len());
            let mut asks_flags: std::collections::HashMap<&str, (bool, bool)> = std::collections::HashMap::new();
            for a in w.asks.values() {
                let e = asks_flags.entry(a.thread.as_str()).or_insert((false, false));
                if a.kind == "approval" { e.0 = true; }
                else if matches!(a.kind.as_str(), "input" | "plan" | "browser") { e.1 = true; }
            }
            let has_bg = !w.bg_nonempty.is_empty();
            let has_watch = !w.watch_nonempty.is_empty();
            let has_parent_ov = !w.parent_overrides.is_empty();
            for r in &mut rows {
                let wt = w.threads.get(&r.id);
                if let Some(x) = wt { if x.model != r.model { r.model = x.model.clone(); } }
                let self_live = wt.is_some_and(|x| !x.deleted);
                let p_ref = if !has_parent_ov {
                    w.parents.get(&r.id).map(String::as_str).unwrap_or("")
                } else {
                    w.parent_overrides.get(&r.id).or_else(|| w.parents.get(&r.id)).map(String::as_str).unwrap_or("")
                };
                let parent = if !p_ref.is_empty() && p_ref != r.id && self_live
                    && w.threads.get(p_ref).is_some_and(|x| !x.deleted && x.project == r.project)
                { p_ref.to_string() } else { String::new() };
                let bg_raw = if has_bg { w.bg_nonempty.get(&r.id).cloned() } else { None };
                let watch_raw = if has_watch { w.watch_nonempty.get(&r.id).cloned() } else { None };
                let (has_approval, has_input) = if asks_flags.is_empty() { (false, false) } else { asks_flags.get(r.id.as_str()).copied().unwrap_or((false, false)) };
                snaps.push((parent, has_approval, has_input, bg_raw, watch_raw));
            }
            old_dur += t0.elapsed();
            old_count += snaps.len();
        }
        let old_ms = old_dur.as_secs_f64() * 1000.0 / iters as f64;

        // New lock-hold phase
        let mut new_dur = std::time::Duration::ZERO;
        let mut new_count = 0usize;
        for _ in 0..iters {
            let mut rows = base_rows.clone();
            let t1 = std::time::Instant::now();
            let snap = threads_json_lock_snap(&w, &mut rows);
            new_dur += t1.elapsed();
            new_count += snap.parent_hits.len();
        }
        let new_ms = new_dur.as_secs_f64() * 1000.0 / iters as f64;
        assert!(old_count > 0 && new_count > 0);
        eprintln!(
            "BENCH agents::threads_json lock-hold (13,962 threads): before={old_ms:.3} ms, after={new_ms:.3} ms ({:.2}x faster)",
            old_ms / new_ms.max(0.0001)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn world_chunked_catchup_and_tool_list_parity_bench() {
        let home = crate::plat::tmp::dir("agents-chunk-catchup");
        let hub = crate::hub::Hub::start(
            crate::hub::Cfg {
                home: home.to_path_buf(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        )
        .await
        .unwrap();
        let ag = Agents::start_with(hub.clone(), crate::agents::Cli::standin(&home)).await.unwrap();
        // Append 2,048 events so `world()` must catch up across multiple 256-line write-lock chunks
        let mut evs = vec![json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/work/p1","at":1})];
        for i in 0..1024usize {
            evs.push(json!({"$":"ThreadCreated","id":format!("t-{i:04}"),"project":"p1","title":format!("Thread {i}"),"at":10 + i as u64}));
            if i >= 10 {
                evs.push(json!({"$":"ThreadSettled","id":format!("t-{i:04}"),"at":20 + i as u64}));
            }
        }
        hub.commit_many(&evs).await.unwrap();

        // Benchmark monolithic 2048-line fold vs max single 256-line chunk fold
        let lines = hub.store.range(0, hub.store.len()).unwrap();
        let mut w_mono = crate::agents::world::World::default();
        let t_mono = std::time::Instant::now();
        w_mono.apply_preloaded(&hub.store, 0, &lines);
        let mono_ms = t_mono.elapsed().as_secs_f64() * 1000.0;

        let mut w_chunk = crate::agents::world::World::default();
        let mut max_chunk_ms = 0.0f64;
        for (idx, chunk) in lines.chunks(256).enumerate() {
            let t0 = std::time::Instant::now();
            w_chunk.apply_preloaded(&hub.store, idx * 256, chunk);
            max_chunk_ms = max_chunk_ms.max(t0.elapsed().as_secs_f64() * 1000.0);
        }
        assert_eq!(w_chunk.seen(), w_mono.seen());
        assert_eq!(w_chunk.threads.len(), w_mono.threads.len());
        eprintln!(
            "BENCH agents::world catch-up write-lock hold ({} lines): before(monolithic)={mono_ms:.3} ms, after(max 256-line chunk)={max_chunk_ms:.3} ms ({:.1}x lower max hold)",
            lines.len(),
            mono_ms / max_chunk_ms.max(0.001)
        );

        // Verify `ag.world().await` + `tool_list` parity (active-only and settled=true)
        let (ok, active_body) = ag.tool_list("t-0000", &json!({})).await;
        assert!(ok, "tool_list active failed: {active_body}");
        assert_eq!(active_body["total"].as_u64(), Some(10));
        assert_eq!(active_body["hidden"].as_u64(), Some(1014));

        let (ok2, all_body) = ag.tool_list("t-0000", &json!({"settled": true})).await;
        assert!(ok2, "tool_list settled failed: {all_body}");
        assert_eq!(all_body["total"].as_u64(), Some(1024));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn world_byte_bounded_chunk_catchup_large_events_parity_and_bench() {
        let home = crate::plat::tmp::dir("agents-byte-chunk-catchup");
        let hub = crate::hub::Hub::start(
            crate::hub::Cfg {
                home: home.to_path_buf(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        )
        .await
        .unwrap();
        let ag = Agents::start_with(hub.clone(), crate::agents::Cli::standin(&home)).await.unwrap();
        // 64 large 100 KB MessagePosted events (6.4 MB total) — fits in ONE old 256-line chunk!
        let big_text = "x".repeat(100 * 1024);
        let mut evs = vec![
            json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/work/p1","at":1}),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Big Thread","at":2}),
        ];
        for i in 0..64usize {
            evs.push(json!({"$":"MessagePosted","thread":"t1","msg":format!("m{i:03}"),"role":"assistant","text":big_text,"at":10 + i as u64}));
        }
        hub.commit_many(&evs).await.unwrap();

        let lines = hub.store.range(0, hub.store.len()).unwrap();
        // Old behavior: one 256-line chunk folds all 6.4 MB under a single write-lock hold
        let mut w_old = crate::agents::world::World::default();
        let t_old = std::time::Instant::now();
        w_old.apply_preloaded(&hub.store, 0, &lines);
        let old_ms = t_old.elapsed().as_secs_f64() * 1000.0;

        // New behavior: byte-bounded 64 KiB chunks (always at least 1 line)
        let mut w_new = crate::agents::world::World::default();
        let mut max_new_ms = 0.0f64;
        let mut off = 0usize;
        let mut chunks = 0usize;
        while off < lines.len() {
            let max_next = (off + 256).min(lines.len());
            let mut next = off;
            let mut bytes = 0usize;
            while next < max_next {
                let lb = lines[next].len();
                if next > off && bytes + lb > 64 * 1024 { break; }
                bytes += lb;
                next += 1;
            }
            let t0 = std::time::Instant::now();
            w_new.apply_preloaded(&hub.store, off, &lines[off..next]);
            max_new_ms = max_new_ms.max(t0.elapsed().as_secs_f64() * 1000.0);
            chunks += 1;
            off = next;
        }
        assert!(chunks >= 64, "6.4 MB burst must split into per-event chunks, got {chunks}");
        assert_eq!(w_new.seen(), w_old.seen());
        assert_eq!(w_new.threads.get("t1").map(|t| &t.newest), w_old.threads.get("t1").map(|t| &t.newest));

        // End-to-end `ag.world().await` catches up with exact parity
        let w_live = ag.world().await;
        assert_eq!(w_live.seen(), w_old.seen());
        assert_eq!(w_live.threads.get("t1").map(|t| t.newest.as_str()), Some("m063"));
        eprintln!(
            "BENCH agents.world write-lock hold (64 x 100KB MessagePosted = 6.4MB): before(256-line)={old_ms:.3}ms -> after(64KB max chunk)={max_new_ms:.3}ms ({:.1}x lower max hold)",
            old_ms / max_new_ms.max(0.001)
        );
    }

    /// Brute-force reference implementation of `thread_page_query` scanning all `m.threads`.
    #[allow(clippy::too_many_arguments)]
    fn ref_thread_page_query(
        m: &crate::model::Model,
        vis: &PageVis,
        caller: &str,
        project: Option<&str>,
        turn: &str,
        query: &str,
        has_resting: bool,
        active_ids: &std::collections::HashSet<String>,
        offset: usize,
        limit: usize,
    ) -> Result<ThreadPageQueryResult, Vec<String>> {
        let matches_filter = |id: &str, t: &crate::model::ThreadMeta| {
            !t.deleted
                && project.map_or(!t.project.is_empty(), |p| t.project == p)
                && (!caller.is_empty() || !crate::state::is_mail_run_id(id))
                && (turn.is_empty() || turn == t.turn)
                && (query.is_empty()
                    || contains_ci(id, query)
                    || contains_ci(&t.title, query))
        };
        let mut private_check = Vec::new();
        let mut hits: Vec<(&String, &crate::model::ThreadMeta)> = match vis {
            PageVis::Filter(f) => {
                let mut v = Vec::new();
                for (id, t) in &m.threads {
                    if !matches_filter(id, t) { continue }
                    if f.needs_private_check(id) {
                        private_check.push(id.clone());
                    } else if f.is_visible(id) {
                        v.push((id, t));
                    }
                }
                v
            }
            PageVis::Ids(ids) => ids
                .iter()
                .filter_map(|id| m.threads.get_key_value(id).filter(|(k, t)| matches_filter(k, t)))
                .collect(),
            PageVis::NoMailroom => m
                .threads
                .iter()
                .filter(|(id, t)| !crate::state::is_mail_run_id(id) && matches_filter(id, t))
                .collect(),
        };
        if !private_check.is_empty() {
            return Err(private_check);
        }
        let matched = hits.len();
        if has_resting {
            hits.retain(|(id, t)| t.turn == "running" || t.pending > 0 || active_ids.contains(id.as_str()));
        }
        let total = hits.len();
        let cmp = |a: &(&String, &crate::model::ThreadMeta), b: &(&String, &crate::model::ThreadMeta)| {
            b.1.activity.cmp(&a.1.activity).then_with(|| a.0.cmp(b.0))
        };
        hits.sort_unstable_by(cmp);
        let start = offset.min(total);
        let end = (start + limit).min(total);
        Ok(ThreadPageQueryResult {
            total,
            hidden: matched.saturating_sub(total),
            rows: hits[start..end].iter().map(|(id, t)| ListRow::from_meta(id, t)).collect(),
        })
    }

    #[test]
    fn thread_page_query_parity_across_all_modes_and_visibility() {
        let mut m = crate::model::Model::default();
        // Mix of normal threads across projects, empty-project, deleted, running, failed, pending,
        // mail runs (run-* / run0*), mailcoord-* (allowed, denied, unresolved private_check).
        let specs: Vec<(&str, &str, &str, &str, u64, u64, bool)> = vec![
            ("t-a1", "p1", "Alpha one", "running", 0, 500, false),
            ("t-a2", "p1", "Beta two", "completed", 2, 400, false),
            ("t-a3", "p1", "Alpha resting", "completed", 0, 300, false),
            ("t-a4", "p1", "Failed task", "failed", 0, 450, false),
            ("t-del", "p1", "Deleted Alpha", "running", 1, 999, true),
            ("t-b1", "p2", "Alpha p2", "completed", 0, 350, false),
            ("t-b2", "p2", "Denied shared", "completed", 0, 340, false),
            ("t-b3", "p2", "Denied extra", "running", 0, 330, false),
            ("t-b4", "p2", "Denied both", "completed", 0, 320, false),
            ("t-b5", "p2", "Allowed over deny", "completed", 0, 310, false),
            ("t-empty", "", "No project", "running", 1, 600, false),
            ("run-1", "p1", "Mail run allowed", "completed", 0, 410, false),
            ("run-2", "p1", "Mail run hidden", "running", 0, 420, false),
            ("run99", "p2", "Mail run2 allowed", "running", 0, 430, false),
            ("mailcoord-allow", "p1", "Coord allowed", "completed", 0, 440, false),
            ("mailcoord-deny", "p1", "Coord denied", "running", 0, 445, false),
            ("mailcoord-check", "p2", "Coord needs check", "completed", 0, 446, false),
            ("mailcoord-del", "p2", "Coord deleted", "completed", 0, 447, true),
            ("mailcoord-noproj", "", "Coord noproj", "completed", 0, 448, false),
        ];
        for (id, proj, title, turn, pending, act, deleted) in specs {
            m.threads.insert(id.into(), crate::model::ThreadMeta {
                project: proj.into(),
                title: title.into(),
                turn: turn.into(),
                pending,
                activity: act,
                deleted,
                ..Default::default()
            });
        }
        m.rebuild_secondary_indexes();
        m.assert_secondary_indexes_consistent();

        let mut active_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        active_ids.insert("t-b1".into());
        active_ids.insert("run-1".into());
        active_ids.insert("mailcoord-allow".into());
        active_ids.insert("t-del".into());

        let mut shared = std::collections::HashSet::new();
        shared.insert("t-b2".into());
        shared.insert("t-b4".into());
        shared.insert("t-b5".into());
        shared.insert("t-del".into());
        shared.insert("t-empty".into());
        shared.insert("nonexistent".into());
        let shared = Arc::new(shared);

        let make_filter = |resolve_check: bool| {
            let mut f = crate::agents::mailroom::VisibilityFilter {
                allow_runs: ["run-1", "run99", "mailcoord-allow", "t-b5", "t-del", "t-empty"]
                    .into_iter().map(String::from).collect(),
                deny_shared: Some(shared.clone()),
                deny_extra: ["t-b3", "t-b4", "mailcoord-deny", "run-2", "t-del"]
                    .into_iter().map(String::from).collect(),
            };
            if resolve_check {
                f.deny_extra.insert("mailcoord-check".into());
            }
            f
        };

        let all_ids: Vec<String> = m.threads.keys().cloned().collect();
        let vis_cases = vec![
            ("filter_unresolved", PageVis::Filter(make_filter(false))),
            ("filter_resolved", PageVis::Filter(make_filter(true))),
            ("no_mailroom", PageVis::NoMailroom),
            ("ids", PageVis::Ids(all_ids)),
        ];

        for (vname, vis) in &vis_cases {
            for caller in ["", "caller-1"] {
                for project in [None, Some("p1"), Some("p2"), Some("p_missing"), Some("")] {
                    for turn in ["", "running", "failed", "completed"] {
                        for query in ["", "alpha"] {
                            for (want_settled, has_resting) in [(false, true), (false, false), (true, false)] {
                                let got = thread_page_query(&m, vis, caller, project, turn, query, want_settled, has_resting, &active_ids, 0, 50);
                                let exp = ref_thread_page_query(&m, vis, caller, project, turn, query, has_resting, &active_ids, 0, 50);
                                match (got, exp) {
                                    (Err(mut gp), Err(mut ep)) => {
                                        gp.sort();
                                        ep.sort();
                                        assert_eq!(gp, ep, "private_check mismatch: vis={vname} caller={caller:?} project={project:?} turn={turn:?} query={query:?} settled={want_settled} resting={has_resting}");
                                    }
                                    (Ok(g), Ok(e)) => {
                                        let g_rows: Vec<_> = g.rows.iter().map(|r| (&r.id, &r.project, &r.turn, r.activity, r.pending)).collect();
                                        let e_rows: Vec<_> = e.rows.iter().map(|r| (&r.id, &r.project, &r.turn, r.activity, r.pending)).collect();
                                        assert_eq!(
                                            (g.total, g.hidden, g_rows),
                                            (e.total, e.hidden, e_rows),
                                            "result mismatch: vis={vname} caller={caller:?} project={project:?} turn={turn:?} query={query:?} settled={want_settled} resting={has_resting}"
                                        );
                                    }
                                    (g, e) => panic!(
                                        "Err/Ok mismatch: vis={vname} caller={caller:?} project={project:?} turn={turn:?} query={query:?} settled={want_settled} resting={has_resting}: got_err={} exp_err={}",
                                        g.is_err(), e.is_err()
                                    ),
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Run with: `scripts/cargo-q test --release --offline perf_bench_thread_page_query_16k -- --ignored --nocapture`
    #[test]
    #[ignore = "perf microbenchmark; run with --ignored --nocapture"]
    fn perf_bench_thread_page_query_16k() {
        let mut m = crate::model::Model::default();
        let n_threads = 16_265usize;
        let n_projects = 117usize;
        let big_proj = "p-000";
        for i in 0..n_threads {
            let id = format!("t-{i:05}");
            let turn = if i < 6 { "running" } else if i < 10 { "failed" } else { "completed" };
            let pending = if i == 12 || i == 13 { 1 } else { 0 };
            // Realistic skewed distribution: 10,000 threads in `p-000` (Backplane), 6,265 across 116 other projects.
            let proj = if i < 10_000 {
                big_proj.to_string()
            } else {
                format!("p-{:03}", 1 + (i - 10_000) % (n_projects - 1))
            };
            m.threads.insert(id, crate::model::ThreadMeta {
                project: proj,
                title: format!("Thread #{i} hardware design review"),
                turn: turn.into(),
                pending,
                activity: 1_700_000_000 - i as u64,
                ..Default::default()
            });
        }
        m.rebuild_secondary_indexes();
        let active_ids: std::collections::HashSet<String> = (0..24).map(|i| format!("t-{i:05}")).collect();
        let vis = PageVis::Filter(crate::agents::mailroom::VisibilityFilter::default());
        let iters = 50;

        let old_proj_scan = |project: &str, turn_filter: &str, has_resting: bool| -> usize {
            let mut v = Vec::new();
            if let Some(bucket) = m.threads_by_project.get(project) {
                for id in bucket {
                    if let Some((k, t)) = m.threads.get_key_value(id.as_str()) {
                        if !t.deleted && t.project == project && (turn_filter.is_empty() || t.turn == turn_filter) {
                            if let PageVis::Filter(ref f) = vis {
                                if f.is_visible(k) { v.push((k, t)); }
                            }
                        }
                    }
                }
            }
            if has_resting {
                v.retain(|(id, t)| t.turn == "running" || t.pending > 0 || active_ids.contains(id.as_str()));
            }
            v.len()
        };

        // Case 1: 10k-thread project active (`project = Some("p-000"), want_settled = false, has_resting = true`)
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(old_proj_scan(big_proj, "", true));
        }
        let c1_old = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(thread_page_query(&m, &vis, "caller", Some(big_proj), "", "", false, true, &active_ids, 0, 50).unwrap().total);
        }
        let c1_new = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // Case 2: 10k-thread project running (`project = Some("p-000"), turn = "running"`)
        let t2 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(old_proj_scan(big_proj, "running", false));
        }
        let c2_old = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let t3 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(thread_page_query(&m, &vis, "caller", Some(big_proj), "running", "", true, false, &active_ids, 0, 50).unwrap().total);
        }
        let c2_new = t3.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // Case 3: cross-project active (`project = None, want_settled = false, has_resting = true`)
        let t4 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(ref_thread_page_query(&m, &vis, "caller", None, "", "", true, &active_ids, 0, 50).unwrap().total);
        }
        let c3_old = t4.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let t5 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(thread_page_query(&m, &vis, "caller", None, "", "", false, true, &active_ids, 0, 50).unwrap().total);
        }
        let c3_new = t5.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // Case 4: cross-project settled=true (`project = None, want_settled = true, has_resting = false`)
        let t6 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(ref_thread_page_query(&m, &vis, "caller", None, "", "", false, &active_ids, 0, 50).unwrap().total);
        }
        let c4_old = t6.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let t7 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(thread_page_query(&m, &vis, "caller", None, "", "", true, false, &active_ids, 0, 50).unwrap().total);
        }
        let c4_new = t7.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // Case 5: 10k-thread project settled=true (`project = Some("p-000"), want_settled = true, has_resting = false`)
        let t8 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(ref_thread_page_query(&m, &vis, "caller", Some(big_proj), "", "", false, &active_ids, 0, 50).unwrap().total);
        }
        let c5_old = t8.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let t9 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(thread_page_query(&m, &vis, "caller", Some(big_proj), "", "", true, false, &active_ids, 0, 50).unwrap().total);
        }
        let c5_new = t9.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH thread_page_query (16,265 threads, 10k in p-000):\n\
             - Case 1 (project=Some(10k) active):   {c1_old:.3} ms -> {c1_new:.4} ms ({:.1}x faster)\n\
             - Case 2 (project=Some(10k) running):  {c2_old:.3} ms -> {c2_new:.4} ms ({:.1}x faster)\n\
             - Case 3 (project=None active):        {c3_old:.3} ms -> {c3_new:.4} ms ({:.1}x faster)\n\
             - Case 4 (project=None settled=true):  {c4_old:.3} ms -> {c4_new:.4} ms ({:.1}x faster)\n\
             - Case 5 (project=Some(10k) settled):  {c5_old:.3} ms -> {c5_new:.4} ms ({:.1}x faster)",
            c1_old / c1_new.max(0.0001),
            c2_old / c2_new.max(0.0001),
            c3_old / c3_new.max(0.0001),
            c4_old / c4_new.max(0.0001),
            c5_old / c5_new.max(0.0001),
        );
    }

    #[test]
    fn thread_page_scan_chunk_matches_reference_across_all_filters_and_offsets() {
        let mut m = crate::model::Model::default();
        for i in 0..1200u64 {
            let id = if i % 150 == 1 {
                format!("mailcoord-c{i:04}")
            } else if i % 150 == 2 {
                format!("run-r{i:04}")
            } else {
                format!("t-{i:04}")
            };
            let proj = match i % 3 {
                0 => "p1",
                1 => "p2",
                _ => "p3",
            };
            let turn = match i % 4 {
                0 => "running",
                1 => "completed",
                2 => "failed",
                _ => "idle",
            };
            m.threads.insert(id, crate::model::ThreadMeta {
                project: proj.into(),
                title: if i % 7 == 0 { format!("Alpha needle #{i}") } else { format!("Beta item #{i}") },
                turn: turn.into(),
                pending: if i % 50 == 0 { 1 } else { 0 },
                // Intentional equal-activity ties every 5 threads
                activity: 2_000_000 - (i / 5) * 10,
                deleted: i % 200 == 199,
                ..Default::default()
            });
        }
        m.rebuild_secondary_indexes();
        m.assert_secondary_indexes_consistent();

        let active_ids: std::collections::HashSet<String> = (0..100).map(|i| format!("t-{i:04}")).collect();
        let mut f = crate::agents::mailroom::VisibilityFilter::default();
        f.deny_extra.insert("t-0007".into());
        f.allow_runs.insert("mailcoord-c0001".into());
        f.allow_runs.insert("mailcoord-c0151".into());
        f.allow_runs.insert("mailcoord-c0301".into());
        f.allow_runs.insert("mailcoord-c0451".into());
        f.allow_runs.insert("mailcoord-c0601".into());
        f.allow_runs.insert("mailcoord-c0751".into());
        f.allow_runs.insert("mailcoord-c0901".into());
        f.allow_runs.insert("mailcoord-c1051".into());
        let vis_cases = [("filter", PageVis::Filter(f)), ("nomailroom", PageVis::NoMailroom)];
        for (vname, vis) in &vis_cases {
            for caller in ["", "caller"] {
                for project in [None, Some("p1"), Some("p2")] {
                    for turn in ["", "completed", "idle"] {
                        for query in ["", "alpha"] {
                            for has_resting in [false, true] {
                                for offset in [0usize, 10, 45] {
                                    let mut cursor = None;
                                    let mut matched = 0usize;
                                    let mut total = 0usize;
                                    let mut rows = Vec::new();
                                    let mut chunks = 0usize;
                                    loop {
                                        chunks += 1;
                                        match thread_page_scan_chunk(
                                            &m, vis, caller, project, turn, query,
                                            has_resting, &active_ids, offset, 25,
                                            cursor.as_ref(), &mut matched, &mut total, &mut rows,
                                        ).unwrap() {
                                            Some(next) => cursor = Some(next),
                                            None => break,
                                        }
                                    }
                                    assert!(chunks >= 1);
                                    let exp = ref_thread_page_query(&m, vis, caller, project, turn, query, has_resting, &active_ids, offset, 25).unwrap();
                                    let g_rows: Vec<_> = rows.iter().map(|r| (&r.id, &r.project, &r.turn, r.activity, r.pending)).collect();
                                    let e_rows: Vec<_> = exp.rows.iter().map(|r| (&r.id, &r.project, &r.turn, r.activity, r.pending)).collect();
                                    assert_eq!(
                                        (total, matched.saturating_sub(total), g_rows),
                                        (exp.total, exp.hidden, e_rows),
                                        "chunked scan mismatch: vis={vname} caller={caller:?} project={project:?} turn={turn:?} query={query:?} resting={has_resting} offset={offset}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

