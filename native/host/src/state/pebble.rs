//! Incremental in-hub index (`PebbleIndex`) owned by `State`.
//!
//! Maintained incrementally in O(1)/O(log N) on every `State::fold` event (and rebuilt in one pass
//! after checkpoint deserialization). Eliminates O(N) and O(N²) hot-path scans across:
//! - Sigil completions (`>`, `%`, `@`, `#`) and reference pill resolution (`refs_in`, `refs_plain`, `give_hits`)
//! - Global / sidebar / command-palette title & project search (`thread.search`, `data/1` `search`, `mentions.list`)
//! - `view.update` / `sections::build` / `sidebar` / `visible` (O(1) open-ask, task-parent/child, bot-thread,
//!   active-bg/watch, auth/order/carry/cut/looked/summary lookups over 7,500+ threads and 140,000+ settings).

use super::{BotNav, Project, RoomNav, State, Thread};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// Fast non-cryptographic hasher for internal fixed-size `[u8; 3]` trigram keys.
#[derive(Default)]
struct TriHasher(u64);
impl Hasher for TriHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        if bytes.len() == 3 {
            let v = (bytes[0] as u64) | ((bytes[1] as u64) << 8) | ((bytes[2] as u64) << 16);
            let h = (self.0 ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
            self.0 = h ^ (h >> 32);
            return;
        }
        let mut h = self.0;
        for &b in bytes {
            h = (h.rotate_left(5) ^ (b as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        self.0 = h ^ (h >> 32);
    }
}
type TriMap = HashMap<[u8; 3], Vec<u32>, BuildHasherDefault<TriHasher>>;

/// Fast non-cryptographic hasher for temporary word-index construction during `rebuild_from`.
#[derive(Default)]
struct WordHasher(u64);
impl Hasher for WordHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }
    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        let mut h = self.0;
        while bytes.len() >= 8 {
            let v = u64::from_ne_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            h = (h.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            let v = u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as u64;
            h = (h.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
            bytes = &bytes[4..];
        }
        for &b in bytes {
            h = (h.rotate_left(5) ^ (b as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        self.0 = h;
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<WordHasher>>;
type FastSet<K> = HashSet<K, BuildHasherDefault<WordHasher>>;

#[inline]
fn lower_fast(s: &str) -> String {
    if s.is_ascii() {
        s.to_ascii_lowercase()
    } else {
        s.to_lowercase()
    }
}

const ENDED: &str = "\u{1}ended:";

/// Slug of a display name: lower case ASCII alphanumerics separated by single '-', no edge dashes, max 40 chars.
/// Matches `session::mention::slug` identically.
pub fn slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(40));
    let mut dash = true;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
            if out.len() == 40 {
                break;
            }
        } else if !dash {
            out.push('-');
            dash = true;
            if out.len() == 40 {
                break;
            }
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Precomputed metadata for a live, non-deleted, non-run-hidden thread.
#[derive(Debug, Clone)]
pub struct ThreadSlot {
    pub id: String,
    pub title: String,
    pub title_lower: String,
    pub slug: String,
    pub project: String,
    pub activity: u64,
    pub created: u64,
    pub settled_at: u64,
    pub archived: bool,
    pub order_at: u64,
}

/// Precomputed metadata for a live, non-removed project.
#[derive(Debug, Clone)]
pub struct ProjectSlot {
    pub id: String,
    pub title: String,
    pub title_lower: String,
    pub root: String,
    pub root_lower: String,
    pub slug: String,
    pub created: u64,
}

/// Precomputed metadata for a bot.
#[derive(Debug, Clone)]
pub struct BotSlot {
    pub id: String,
    pub name: String,
    pub name_lower: String,
    pub slug: String,
    pub thread: String,
    pub about: String,
    pub created: u64,
    pub talked: u64,
}

/// Precomputed metadata for a non-ephemeral room.
#[derive(Debug, Clone)]
pub struct RoomSlot {
    pub id: String,
    pub name: String,
    pub name_lower: String,
    pub slug: String,
    pub members: usize,
}

/// Candidate result for `>` thread sigil ranking.
#[derive(Debug, Clone)]
pub struct ThreadSigilHit<'a> {
    pub slot: &'a ThreadSlot,
    pub score: u32,
    pub same_project: bool,
    pub duplicate_slug: bool,
}

/// Thread bit change reported by `PebbleIndex::on_setting` so `State` can sync `Thread::pebble_bits` with zero extra allocations.
pub enum BitSync<'a> {
    None,
    One(&'a str, u32, bool),
    Secret { old: Option<String>, new: Option<String> },
}

/// Pre-parsed `wake.<id>` entry cached incrementally in `PebbleIndex` so `autosettle::index`
/// never runs `serde_json::from_str` per tick.
#[derive(Clone, Debug)]
pub struct ParsedWakeEntry {
    pub kind: String,
    pub target: String,
    pub by: String,
    /// `u64::MAX` when `"created"` is absent or invalid.
    pub created: u64,
}

#[derive(Clone, Default, Debug)]
pub struct PebbleIndex {
    // --- O(1) secondary indexes for tasks, asks, bots, projects ---
    /// parent_thread -> (total_tasks, active_non_terminal_tasks)
    tasks_by_parent: HashMap<String, (usize, usize)>,
    /// parent_thread -> { child_thread -> total task count } (for O(subtree) task_tree)
    task_all_children: HashMap<String, HashMap<String, usize>>,
    /// parent_thread -> { child_thread -> active non-terminal task count } (for O(descendants) signal::of_thread)
    task_active_children: HashMap<String, HashMap<String, usize>>,
    /// child_thread -> { task_id -> parent_thread }
    task_parents_by_child: HashMap<String, HashMap<String, String>>,
    /// task_id -> (parent, child, terminal) for exact incremental delta on TaskDelegated/TaskStateSet
    task_meta: HashMap<String, (String, String, bool)>,
    /// task_id -> (parent, child) for tasks that are NOT `(terminal && delivered)` (for O(undelivered) `autosettle::index`)
    undelivered_tasks: FastMap<String, (String, String)>,
    /// parent_thread -> sorted set of active (non-terminal) task_ids (for O(active) `panels::task_rows`)
    active_task_ids_by_parent: HashMap<String, BTreeSet<String>>,

    // --- Active locks index (O(1) active-lock & per-thread lookup, avoids scanning 700+ idle locks.names) ---
    /// lock_name -> 0-based position in `locks.names` (preserves exact `locks.names` iteration order)
    lock_order: HashMap<String, usize>,
    /// lock names currently non-idle (holder, waiters, or outside present)
    active_locks: HashSet<String>,
    /// lock_name -> deduplicated thread/party IDs currently referencing this lock (for exact removal on update)
    lock_parties: HashMap<String, Vec<String>>,
    /// thread_id (or party.id) -> lock names where it appears as holder or waiter
    locks_by_thread: HashMap<String, HashSet<String>>,

    /// thread_id -> open ask count
    open_asks_by_thread: HashMap<String, usize>,
    /// ask_id -> thread_id (only currently open asks)
    open_ask_by_id: HashMap<String, String>,

    /// secret.ask.<name> -> thread_id
    secret_ask_by_key: HashMap<String, String>,
    /// thread_id -> active secret ask count
    secret_asks_by_thread: HashMap<String, usize>,

    /// thread_id -> bot_id (reverse of bot_threads + bots_nav)
    thread_to_bot: HashMap<String, String>,
    /// bot_id -> thread_id (to clean reverse index on update/delete)
    bot_to_thread: HashMap<String, String>,

    /// project_id -> live non-deleted thread ids
    threads_by_project: HashMap<String, HashSet<String>>,
    /// thread_id -> project_id for ALL non-deleted threads (including run_hidden), preventing leaks in threads_by_project
    thread_project: FastMap<String, String>,
    /// project_id -> deleted non-run-hidden thread ids (for O(visible) `sidebar::plan_for_mode` `latest` parity)
    deleted_project_threads: HashMap<String, HashSet<String>>,
    /// thread_id -> project_id for deleted non-run-hidden threads
    deleted_thread_project: FastMap<String, String>,
    /// project_id -> Some((best_live_thread_id, activity)) or None when invalidated by delete/archive/move of the best thread
    project_best_live: FastMap<String, Option<(String, u64)>>,

    // --- Fast per-thread hot-setting indexes (avoids format! + 140k BTreeMap lookup per thread) ---
    auth_wait: HashSet<String>,
    order_wait: HashSet<String>,
    order_state: HashMap<String, String>,
    provider_resume: HashSet<String>,
    carry_wait: HashSet<String>,
    sidebar_cut: HashSet<String>,
    pagehost: HashSet<String>,
    active_bg: HashSet<String>,
    nonempty_bg: HashSet<String>,
    active_watch: HashSet<String>,
    watching_watch: HashSet<String>,
    nonempty_watch: HashSet<String>,
    thread_parent: HashMap<String, String>,
    /// Thread IDs where effective `autosettle.output.<id>` (or `ext.sum.output`) is non-empty and differs from `autosettle.read.<id>`.
    autosettle_unread: HashSet<String>,
    /// Thread IDs that are statically eligible settle candidates (Active shelf, Completed, Override::None,
    /// pending == 0, and not statically unread-blocked), so `settles_with_due` skips scanning 14k+ threads.
    settle_cands: HashSet<String>,
    /// Thread IDs with non-empty `wakes.by.<th >` settings (BTreeSet preserves exact key order).
    wakes_by_nonempty: BTreeSet<String>,
    /// `wake.<id>` -> pre-parsed fields so `autosettle::index` does zero JSON parsing per tick.
    parsed_wakes: FastMap<String, ParsedWakeEntry>,
    /// `told.<id>` -> parsed `at` timestamp (for O(log N) update/removal in `told_by_age`).
    told_at: FastMap<String, u64>,
    /// `(Reverse(at), key)` matching `turnend::told_prune_with_due` sort order (`b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0))`).
    told_by_age: BTreeSet<(Reverse<u64>, String)>,
    /// Thread IDs with non-empty `launch.input.<th >` / `fallback.input.<th >` settings (BTreeSet preserves exact key order).
    launch_inputs: BTreeSet<String>,
    fallback_inputs: BTreeSet<String>,
    /// Thread IDs whose `liveness.<id>` JSON has `"stalled": true`.
    stalled_threads: HashSet<String>,
    thread_children: HashMap<String, HashSet<String>>,
    launch_parent: HashMap<String, String>,
    launch_children: HashMap<String, HashSet<String>>,
    pending_threads: HashSet<String>,
    /// All threads (including deleted) with `turn == Turn::Running || pending > 0`, for O(busy) autosettle indexing.
    busy_turn_threads: HashSet<String>,
    /// Non-deleted, non-settled threads with `turn == Turn::Failed || turn == Turn::Interrupted`,
    /// ordered by `(Reverse(activity.max(created)), id)` for O(active abnormal) tray summary.
    abnormal_order: FastMap<String, u64>,
    abnormal_by_activity: BTreeSet<(Reverse<u64>, String)>,
    /// Non-empty queues only (State retains drained keys). True for any non-handoff.
    queued: HashMap<String, bool>,
    looked_at: HashMap<String, u64>,
    read_at: HashMap<String, u64>,
    looked_since: u64,
    summaries: FastMap<String, String>,
    /// Sparse `sidebar.*` and `thread.tree.*` setting indexes (avoids repeated 265k-entry BTreeMap prefix scans).
    sidebar_wait: FastMap<String, String>,
    sidebar_pin: FastMap<String, u64>,
    sidebar_archived: FastMap<String, u64>,
    sidebar_visit: FastMap<String, u64>,
    sidebar_fold: FastMap<String, u64>,
    sidebar_group_of: FastMap<String, String>,
    sidebar_swarm_settled: FastMap<String, u64>,
    thread_tree: FastMap<String, bool>,

    // --- Dense thread sigil & title search index ---
    slots: Vec<Option<ThreadSlot>>,
    id_to_slot: FastMap<String, u32>,
    free_slots: Vec<u32>,
    /// slug -> slots sharing that slug (for O(1) refs_in / refs_plain / duplicate slug check)
    slug_to_slots: FastMap<String, Vec<u32>>,
    /// (Reverse(activity.max(created)), slot_id)
    by_activity: BTreeSet<(Reverse<u64>, u32)>,
    /// (Reverse(settled_at), slot_id) for non-zero settled_at (used for O(recent) `sidebar_valid_until`)
    by_settled_at: BTreeSet<(Reverse<u64>, u32)>,
    /// project_id -> live indexed slot ids
    project_slots: HashMap<String, Vec<u32>>,
    /// project_id -> live non-deleted non-run-hidden thread IDs (direct iteration without `slots[sid]` indirection)
    visible_project_threads: FastMap<String, FastSet<String>>,
    /// project_id -> subset of `visible_project_threads` whose `shelf_of(t) != Shelf::Settled` (Pinned, Active, Archived).
    /// Enables O(non_settled + recent_settled) `sidebar::plan_for_active_mode` without scanning 8,500+ old settled threads.
    non_settled_project_threads: FastMap<String, FastSet<String>>,
    /// 3-byte trigram -> sorted ascending slot ids
    trigrams: TriMap,
    /// lowercase alphanumeric word -> sorted ascending slot ids
    word_index: BTreeMap<String, Vec<u32>>,

    // --- Project, bot, room sigil & search indexes ---
    projects: HashMap<String, ProjectSlot>,
    project_slugs: HashMap<String, Vec<String>>,
    bots: HashMap<String, BotSlot>,
    bot_slugs: HashMap<String, Vec<String>>,
    rooms: HashMap<String, RoomSlot>,
    room_slugs: HashMap<String, Vec<String>>,
    /// Live (`swarm_live()`) and ended (`swarm() && !swarm_live()`) swarm room IDs for O(swarms) iteration.
    live_swarms: FastSet<String>,
    ended_swarms: FastSet<String>,
}

fn sorted_insert(v: &mut Vec<u32>, val: u32) {
    if let Err(pos) = v.binary_search(&val) {
        v.insert(pos, val);
    }
}

fn sorted_remove(v: &mut Vec<u32>, val: u32) {
    if let Ok(pos) = v.binary_search(&val) {
        v.remove(pos);
    }
}

fn extract_trigrams(text: &str, out: &mut Vec<[u8; 3]>) {
    let b = text.as_bytes();
    if b.len() < 3 {
        return;
    }
    for w in b.windows(3) {
        out.push([w[0], w[1], w[2]]);
    }
}

fn extract_words(text: &str, out: &mut Vec<String>) {
    for w in text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        out.push(w.to_string());
    }
}

fn has_active_work_line(v: &str) -> bool {
    v.split('\n')
        .filter(|l| !l.is_empty())
        .any(|l| !l.split('\t').nth(1).unwrap_or("").starts_with(ENDED))
}

fn has_watching_line(v: &str) -> bool {
    v.split('\n').filter(|l| !l.is_empty()).any(|l| {
        let d = l.split('\t').nth(1).unwrap_or("");
        !d.starts_with(ENDED) && (d.starts_with("watching") || d == "cancelling")
    })
}

fn has_nonempty_line(v: &str) -> bool {
    v.split('\n').any(|l| !l.is_empty())
}

/// Sigil score matching `session::mention::score` identically:
/// 100 = slug prefix, 60 = word start in slug or title, 40 = substring in slug or title, 15 = ordered subsequence in slug, 0 = no match.
pub fn sigil_score(slug: &str, title_lower: &str, q: &str) -> u32 {
    if q.is_empty() {
        return 1;
    }
    if slug.starts_with(q) {
        return 100;
    }
    if slug.split('-').any(|p| p.starts_with(q))
        || title_lower.split(|c: char| !c.is_alphanumeric()).any(|p| p.starts_with(q))
    {
        return 60;
    }
    if slug.contains(q) || title_lower.contains(q) {
        return 40;
    }
    let mut it = slug.chars();
    if q.chars().all(|c| it.any(|x| x == c)) {
        15
    } else {
        0
    }
}

/// Intersect sorted `u32` posting lists, shortest first.
fn intersect_sorted<'a>(mut lists: Vec<&'a [u32]>) -> Vec<u32> {
    if lists.is_empty() {
        return Vec::new();
    }
    lists.sort_by_key(|l| l.len());
    let mut cur = lists[0].to_vec();
    let mut next = Vec::with_capacity(cur.len());
    for other in &lists[1..] {
        if cur.is_empty() {
            break;
        }
        next.clear();
        let (mut i, mut j) = (0usize, 0usize);
        while i < cur.len() && j < other.len() {
            match cur[i].cmp(&other[j]) {
                std::cmp::Ordering::Equal => {
                    next.push(cur[i]);
                    i += 1;
                    j += 1;
                }
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
            }
        }
        std::mem::swap(&mut cur, &mut next);
    }
    cur
}

impl PebbleIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild the entire index from a `State` (used once after checkpoint deserialization).
    pub fn rebuild_from(st: &State) -> Self {
        prof!("pebble.rebuild");
        /// Every setting prefix handled by `on_setting`. Using `BTreeMap` range scans
        /// (`settings_prefix`) avoids iterating 100k+ unrelated settings (`tok.*`, `usage.*`,
        /// `turn.*`, `autosettle.*`, `liveness.*`, etc.).
        const SETTING_PREFIXES: &[&str] = &[
            "summary.",
            "auth.wait.",
            "order.wait.",
            "order.state.",
            "thread.parent.",
            "launch.",
            "fallback.input.",
            "wakes.by.",
            "wake.",
            "told.",
            "provider.resume.",
            "carry.wait.",
            "sidebar.cut.",
            "sidebar.pagehost.",
            "sidebar.looked.",
            "sidebar.read.",
            "sidebar.wait.",
            "sidebar.pin.",
            "sidebar.archived.",
            "sidebar.visit.",
            "sidebar.fold.",
            "sidebar.group.of.",
            "sidebar.swarm.settled.",
            "thread.tree.",
            "bg.",
            "watch.",
            "lock.",
            "secret.ask.",
        ];

        let n_threads = st.threads.len();
        let n_projects = st.projects.len();
        let mut idx = Self::new();
        idx.slots.reserve(n_threads);
        idx.id_to_slot.reserve(n_threads);
        idx.thread_project.reserve(n_threads);
        idx.threads_by_project.reserve(n_projects);
        idx.project_slots.reserve(n_projects);
        idx.visible_project_threads.reserve(n_projects);
        idx.non_settled_project_threads.reserve(n_projects);
        idx.slug_to_slots.reserve(n_threads);
        idx.trigrams.reserve(4096.min(n_threads.saturating_mul(4)));
        idx.projects.reserve(n_projects);
        idx.project_slugs.reserve(n_projects);
        idx.task_meta.reserve(st.tasks.len());

        // Projects (index is empty, so insert directly without remove_project)
        for (id, p) in &st.projects {
            if !p.removed {
                let s = slug(&p.title);
                if !s.is_empty() {
                    idx.project_slugs.entry(s.clone()).or_default().push(id.clone());
                }
                idx.projects.insert(
                    id.clone(),
                    ProjectSlot {
                        id: id.clone(),
                        title: p.title.clone(),
                        title_lower: lower_fast(&p.title),
                        root: p.root.clone(),
                        root_lower: lower_fast(&p.root),
                        slug: s,
                        created: p.created,
                    },
                );
            }
        }
        for (bid, th) in &st.bot_threads {
            idx.set_bot_thread(bid, th);
        }
        for (bid, b) in &st.bots_nav {
            idx.upsert_bot(bid, b);
        }
        for (rid, r) in &st.rooms_nav {
            if r.swarm_live() {
                idx.live_swarms.insert(rid.clone());
            } else if r.swarm() {
                idx.ended_swarms.insert(rid.clone());
            }
            if !r.ephemeral {
                let s = slug(&r.name);
                if !s.is_empty() {
                    idx.room_slugs.entry(s.clone()).or_default().push(rid.clone());
                }
                idx.rooms.insert(
                    rid.clone(),
                    RoomSlot {
                        id: rid.clone(),
                        name: r.name.clone(),
                        name_lower: lower_fast(&r.name),
                        slug: s,
                        members: r.members,
                    },
                );
            }
        }
        for (tid, (parent, child, terminal, _)) in &st.tasks {
            idx.on_task(tid, parent, child, *terminal, st.ext.delivered.contains(tid));
        }
        for (id, q) in &st.queue { idx.sync_queue(id, q); }
        for (aid, (th, open)) in &st.asks {
            if *open {
                idx.on_ask_opened(aid, th);
            }
        }
        if let Some(v) = st.settings.get("locks.names") {
            idx.on_setting("locks.names", v);
        }
        for &pre in SETTING_PREFIXES {
            for (k, v) in st.settings_prefix(pre) {
                idx.on_setting(k, v);
            }
        }
        for (k, v) in st.settings_prefix("liveness.") {
            if v.contains("true") {
                idx.on_setting(k, v);
            }
        }
        {
            // Two-pointer merge scan over `autosettle.output.` and `autosettle.read.` (both sorted by tid)
            // avoids 11k+ BTreeMap::get lookups and per-key formatting.
            let mut read_it = st.settings_prefix("autosettle.read.").peekable();
            for (k, v) in st.settings_prefix("autosettle.output.") {
                if v.is_empty() {
                    continue;
                }
                let Some(tid) = k.strip_prefix("autosettle.output.") else {
                    continue;
                };
                while let Some(&(rk, _)) = read_it.peek() {
                    let rtid = rk.strip_prefix("autosettle.read.").unwrap_or("");
                    if rtid < tid {
                        read_it.next();
                    } else {
                        break;
                    }
                }
                let read_val = match read_it.peek() {
                    Some(&(rk, rv)) if rk.strip_prefix("autosettle.read.") == Some(tid) => rv.as_str(),
                    _ => "",
                };
                if read_val != v.as_str() {
                    idx.autosettle_unread.insert(tid.to_string());
                }
            }
            if !st.ext.sum.is_empty() {
                let mut kbuf = String::with_capacity(48);
                for (tid, sum) in &st.ext.sum {
                    if sum.output.is_empty() {
                        continue;
                    }
                    kbuf.clear();
                    kbuf.push_str("autosettle.output.");
                    kbuf.push_str(tid);
                    if st.settings.get(kbuf.as_str()).is_some_and(|v| !v.is_empty()) {
                        continue;
                    }
                    kbuf.clear();
                    kbuf.push_str("autosettle.read.");
                    kbuf.push_str(tid);
                    if st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("") != sum.output.as_str() {
                        idx.autosettle_unread.insert(tid.clone());
                    }
                }
            }
        }

        // Threads: slot_id is strictly increasing (0, 1, 2, ...) on an empty index, so posting lists
        // stay sorted with plain `.push(slot_id)` (no binary_search), and `v.last() != Some(&slot_id)`
        // deduplicates trigrams and words per thread in O(1) with zero per-thread Vec allocations.
        #[inline]
        fn add_word(
            word_map: &mut HashMap<String, Vec<u32>, BuildHasherDefault<WordHasher>>,
            w: &str,
            slot_id: u32,
        ) {
            if let Some(v) = word_map.get_mut(w) {
                if v.last() != Some(&slot_id) {
                    v.push(slot_id);
                }
            } else {
                word_map.insert(w.to_string(), vec![slot_id]);
            }
        }

        let has_runs = !st.runs.is_empty();
        let mut word_map: HashMap<String, Vec<u32>, BuildHasherDefault<WordHasher>> =
            HashMap::with_capacity_and_hasher(n_threads.min(1024), Default::default());
        let mut activity_vec: Vec<(Reverse<u64>, u32)> = Vec::with_capacity(n_threads);
        let mut settled_vec: Vec<(Reverse<u64>, u32)> = Vec::with_capacity(n_threads);
        for (id, t) in &st.threads {
            if t.turn == super::Turn::Running || t.pending > 0 {
                idx.busy_turn_threads.insert(id.clone());
            }
            if super::fam::autosettle::is_settle_cand_with(st, &idx, id, t) {
                idx.settle_cands.insert(id.clone());
            }
            if t.deleted {
                if !t.project.is_empty() && !st.run_hidden_fast(id, has_runs) {
                    idx.deleted_thread_project.insert(id.clone(), t.project.clone());
                    idx.deleted_project_threads.entry(t.project.clone()).or_default().insert(id.clone());
                }
                continue;
            }
            if t.pending > 0 {
                idx.pending_threads.insert(id.clone());
            }
            if !super::visible::settled_of_thread(t) && matches!(t.turn, super::Turn::Failed | super::Turn::Interrupted) {
                let ord = t.activity.max(t.created);
                idx.abnormal_order.insert(id.clone(), ord);
                idx.abnormal_by_activity.insert((Reverse(ord), id.clone()));
            }
            idx.thread_project.insert(id.clone(), t.project.clone());
            if let Some(set) = idx.threads_by_project.get_mut(&t.project) {
                set.insert(id.clone());
            } else {
                let mut set = HashSet::new();
                set.insert(id.clone());
                idx.threads_by_project.insert(t.project.clone(), set);
            }
            if !t.archived {
                match idx.project_best_live.get_mut(&t.project) {
                    Some(Some((best_id, best_at))) => {
                        if (t.activity, id.as_str()) > (*best_at, best_id.as_str()) {
                            *best_id = id.clone();
                            *best_at = t.activity;
                        }
                    }
                    Some(slot @ None) => {
                        *slot = Some((id.clone(), t.activity));
                    }
                    None => {
                        idx.project_best_live.insert(t.project.clone(), Some((id.clone(), t.activity)));
                    }
                }
            }
            if st.run_hidden_fast(id, has_runs) {
                continue;
            }

            let slot_id = idx.slots.len() as u32;
            let order_at = t.activity.max(t.created);
            let title_lower = lower_fast(&t.title);
            let s = slug(&t.title);

            if !s.is_empty() {
                if let Some(v) = idx.slug_to_slots.get_mut(&s) {
                    v.push(slot_id);
                } else {
                    idx.slug_to_slots.insert(s.clone(), vec![slot_id]);
                }
            }
            activity_vec.push((Reverse(order_at), slot_id));
            if t.settled_at > 0 {
                settled_vec.push((Reverse(t.settled_at), slot_id));
            }
            if let Some(v) = idx.project_slots.get_mut(&t.project) {
                v.push(slot_id);
            } else {
                idx.project_slots.insert(t.project.clone(), vec![slot_id]);
            }
            if let Some(s) = idx.visible_project_threads.get_mut(&t.project) {
                s.insert(id.clone());
            } else {
                let mut s = FastSet::default();
                s.insert(id.clone());
                idx.visible_project_threads.insert(t.project.clone(), s);
            }
            if crate::shelf::shelf_of(t) != crate::shelf::Shelf::Settled {
                if let Some(s) = idx.non_settled_project_threads.get_mut(&t.project) {
                    s.insert(id.clone());
                } else {
                    let mut s = FastSet::default();
                    s.insert(id.clone());
                    idx.non_settled_project_threads.insert(t.project.clone(), s);
                }
            }

            let title_ascii = title_lower.is_ascii();
            for w in title_lower.as_bytes().windows(3) {
                let v = idx.trigrams.entry([w[0], w[1], w[2]]).or_default();
                if v.last() != Some(&slot_id) {
                    v.push(slot_id);
                }
            }
            if s.as_str() != title_lower.as_str() {
                for w in s.as_bytes().windows(3) {
                    // When `title_lower` is ASCII, any 3-byte window of `s` without '-' is an
                    // alphanumeric run already present verbatim in `title_lower`.
                    if title_ascii && w[0] != b'-' && w[1] != b'-' && w[2] != b'-' {
                        continue;
                    }
                    let v = idx.trigrams.entry([w[0], w[1], w[2]]).or_default();
                    if v.last() != Some(&slot_id) {
                        v.push(slot_id);
                    }
                }
            }

            if title_ascii {
                let bytes = title_lower.as_bytes();
                let mut i = 0;
                while i < bytes.len() {
                    while i < bytes.len() && !bytes[i].is_ascii_alphanumeric() {
                        i += 1;
                    }
                    let start = i;
                    while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                        i += 1;
                    }
                    if i > start {
                        add_word(&mut word_map, &title_lower[start..i], slot_id);
                    }
                }
                if s.len() == 40 {
                    if let Some(last) = s.rsplit('-').next() {
                        if !last.is_empty() {
                            add_word(&mut word_map, last, slot_id);
                        }
                    }
                }
            } else {
                for w in title_lower
                    .split(|c: char| !c.is_alphanumeric())
                    .chain(s.split(|c: char| !c.is_alphanumeric()))
                    .filter(|w| !w.is_empty())
                {
                    add_word(&mut word_map, w, slot_id);
                }
            }

            idx.slots.push(Some(ThreadSlot {
                id: id.clone(),
                title: t.title.clone(),
                title_lower,
                slug: s,
                project: t.project.clone(),
                activity: t.activity,
                created: t.created,
                settled_at: t.settled_at,
                archived: t.archived,
                order_at,
            }));
            idx.id_to_slot.insert(id.clone(), slot_id);
        }
        let mut words_vec: Vec<(String, Vec<u32>)> = word_map.into_iter().collect();
        words_vec.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        idx.word_index = words_vec.into_iter().collect();
        activity_vec.sort_unstable();
        idx.by_activity = activity_vec.into_iter().collect();
        settled_vec.sort_unstable();
        idx.by_settled_at = settled_vec.into_iter().collect();
        idx
    }

    // ---- Incremental mutation hooks ----

    pub fn upsert_project(&mut self, id: &str, p: &Project) {
        self.remove_project(id);
        if p.removed {
            return;
        }
        let s = slug(&p.title);
        if !s.is_empty() {
            self.project_slugs.entry(s.clone()).or_default().push(id.to_string());
        }
        self.projects.insert(
            id.to_string(),
            ProjectSlot {
                id: id.to_string(),
                title: p.title.clone(),
                title_lower: p.title.to_lowercase(),
                root: p.root.clone(),
                root_lower: p.root.to_lowercase(),
                slug: s,
                created: p.created,
            },
        );
    }

    pub fn remove_project(&mut self, id: &str) {
        if let Some(old) = self.projects.remove(id) {
            if let Some(v) = self.project_slugs.get_mut(&old.slug) {
                v.retain(|x| x != id);
                if v.is_empty() {
                    self.project_slugs.remove(&old.slug);
                }
            }
        }
    }

    pub fn set_bot_thread(&mut self, bot_id: &str, thread: &str) {
        if let Some(old_th) = self.bot_to_thread.remove(bot_id) {
            if self.thread_to_bot.get(&old_th).map(String::as_str) == Some(bot_id) {
                self.thread_to_bot.remove(&old_th);
            }
        }
        if !thread.is_empty() {
            self.bot_to_thread.insert(bot_id.to_string(), thread.to_string());
            self.thread_to_bot.insert(thread.to_string(), bot_id.to_string());
        }
    }

    pub fn upsert_bot(&mut self, id: &str, b: &BotNav) {
        self.remove_bot(id);
        self.set_bot_thread(id, &b.thread);
        let s = slug(&b.name);
        if !s.is_empty() {
            self.bot_slugs.entry(s.clone()).or_default().push(id.to_string());
        }
        self.bots.insert(
            id.to_string(),
            BotSlot {
                id: id.to_string(),
                name: b.name.clone(),
                name_lower: b.name.to_lowercase(),
                slug: s,
                thread: b.thread.clone(),
                about: b.about.clone(),
                created: b.created,
                talked: b.talked,
            },
        );
    }

    pub fn on_bot_talked(&mut self, id: &str, at: u64) {
        if let Some(b) = self.bots.get_mut(id) {
            b.talked = at;
        }
    }

    pub fn remove_bot(&mut self, id: &str) {
        if let Some(old_th) = self.bot_to_thread.remove(id) {
            if self.thread_to_bot.get(&old_th).map(String::as_str) == Some(id) {
                self.thread_to_bot.remove(&old_th);
            }
        }
        if let Some(old) = self.bots.remove(id) {
            if let Some(v) = self.bot_slugs.get_mut(&old.slug) {
                v.retain(|x| x != id);
                if v.is_empty() {
                    self.bot_slugs.remove(&old.slug);
                }
            }
        }
    }

    pub fn upsert_room(&mut self, id: &str, r: &RoomNav) {
        self.remove_room(id);
        if r.swarm_live() {
            self.live_swarms.insert(id.to_string());
        } else if r.swarm() {
            self.ended_swarms.insert(id.to_string());
        }
        if r.ephemeral {
            return;
        }
        let s = slug(&r.name);
        if !s.is_empty() {
            self.room_slugs.entry(s.clone()).or_default().push(id.to_string());
        }
        self.rooms.insert(
            id.to_string(),
            RoomSlot {
                id: id.to_string(),
                name: r.name.clone(),
                name_lower: r.name.to_lowercase(),
                slug: s,
                members: r.members,
            },
        );
    }

    pub fn remove_room(&mut self, id: &str) {
        self.live_swarms.remove(id);
        self.ended_swarms.remove(id);
        if let Some(old) = self.rooms.remove(id) {
            if let Some(v) = self.room_slugs.get_mut(&old.slug) {
                v.retain(|x| x != id);
                if v.is_empty() {
                    self.room_slugs.remove(&old.slug);
                }
            }
        }
    }

    pub fn on_task(
        &mut self,
        task_id: &str,
        parent: &str,
        child: &str,
        terminal: bool,
        delivered: bool,
    ) -> Option<(String, String)> {
        let mut old_pair: Option<(String, String)> = None;
        if let Some((old_p, old_c, old_term)) = self.task_meta.remove(task_id) {
            if let Some((tot, act)) = self.tasks_by_parent.get_mut(&old_p) {
                *tot = tot.saturating_sub(1);
                if !old_term {
                    *act = act.saturating_sub(1);
                }
                if *tot == 0 {
                    self.tasks_by_parent.remove(&old_p);
                }
            }
            if !old_p.is_empty() && !old_c.is_empty() {
                if let Some(m) = self.task_all_children.get_mut(&old_p) {
                    if let Some(c) = m.get_mut(&old_c) {
                        *c = c.saturating_sub(1);
                        if *c == 0 {
                            m.remove(&old_c);
                        }
                    }
                    if m.is_empty() {
                        self.task_all_children.remove(&old_p);
                    }
                }
                if !old_term {
                    if let Some(m) = self.task_active_children.get_mut(&old_p) {
                        if let Some(c) = m.get_mut(&old_c) {
                            *c = c.saturating_sub(1);
                            if *c == 0 {
                                m.remove(&old_c);
                            }
                        }
                        if m.is_empty() {
                            self.task_active_children.remove(&old_p);
                        }
                    }
                }
            }
            if let Some(m) = self.task_parents_by_child.get_mut(&old_c) {
                m.remove(task_id);
                if m.is_empty() {
                    self.task_parents_by_child.remove(&old_c);
                }
            }
            if !old_term && !old_p.is_empty() {
                if let Some(ids) = self.active_task_ids_by_parent.get_mut(&old_p) {
                    ids.remove(task_id);
                    if ids.is_empty() {
                        self.active_task_ids_by_parent.remove(&old_p);
                    }
                }
            }
            old_pair = Some((old_p, old_c));
        }
        self.task_meta.insert(task_id.to_string(), (parent.to_string(), child.to_string(), terminal));
        if !(terminal && delivered) {
            self.undelivered_tasks.insert(task_id.to_string(), (parent.to_string(), child.to_string()));
        } else {
            self.undelivered_tasks.remove(task_id);
        }
        if !parent.is_empty() {
            let e = self.tasks_by_parent.entry(parent.to_string()).or_insert((0, 0));
            e.0 += 1;
            if !terminal {
                e.1 += 1;
                self.active_task_ids_by_parent
                    .entry(parent.to_string())
                    .or_default()
                    .insert(task_id.to_string());
            }
            if !child.is_empty() {
                *self.task_all_children.entry(parent.to_string()).or_default().entry(child.to_string()).or_default() += 1;
                if !terminal {
                    *self.task_active_children.entry(parent.to_string()).or_default().entry(child.to_string()).or_default() += 1;
                }
            }
        }
        if !child.is_empty() {
            self.task_parents_by_child
                .entry(child.to_string())
                .or_default()
                .insert(task_id.to_string(), parent.to_string());
        }
        old_pair
    }

    pub fn on_task_delivered(&mut self, task_id: &str) {
        if self.task_meta.get(task_id).is_some_and(|(_, _, terminal)| *terminal) {
            self.undelivered_tasks.remove(task_id);
        }
    }

    pub fn on_ask_opened(&mut self, ask_id: &str, thread: &str) -> Option<String> {
        let mut replaced: Option<String> = None;
        if let Some(old_th) = self.open_ask_by_id.insert(ask_id.to_string(), thread.to_string()) {
            if old_th == thread {
                return None;
            }
            if let Some(c) = self.open_asks_by_thread.get_mut(&old_th) {
                *c = c.saturating_sub(1);
                if *c == 0 {
                    self.open_asks_by_thread.remove(&old_th);
                }
            }
            replaced = Some(old_th);
        }
        if !thread.is_empty() {
            *self.open_asks_by_thread.entry(thread.to_string()).or_default() += 1;
        }
        replaced
    }

    pub fn on_ask_closed(&mut self, ask_id: &str) -> Option<String> {
        if let Some(th) = self.open_ask_by_id.remove(ask_id) {
            if let Some(c) = self.open_asks_by_thread.get_mut(&th) {
                *c = c.saturating_sub(1);
                if *c == 0 {
                    self.open_asks_by_thread.remove(&th);
                }
            }
            return Some(th);
        }
        None
    }

    pub fn on_setting<'a>(&mut self, k: &'a str, v: &str) -> BitSync<'a> {
        if let Some(id) = k.strip_prefix("summary.") {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                self.summaries.remove(id);
            } else {
                self.summaries.insert(id.to_string(), trimmed.to_string());
            }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("auth.wait.") {
            let on = !v.is_empty();
            if on { self.auth_wait.insert(id.to_string()); } else { self.auth_wait.remove(id); }
            return BitSync::One(id, super::PB_AUTH_WAIT, on);
        }
        if let Some(id) = k.strip_prefix("order.wait.") {
            let on = !v.is_empty();
            if on { self.order_wait.insert(id.to_string()); } else { self.order_wait.remove(id); }
            return BitSync::One(id, super::PB_ORDER_WAIT, on);
        }
        if let Some(id) = k.strip_prefix("order.state.") {
            if v.is_empty() { self.order_state.remove(id); } else { self.order_state.insert(id.to_string(), v.to_string()); }
            return BitSync::None;
        }
        if let Some(child) = k.strip_prefix("thread.parent.") {
            if let Some(old_parent) = self.thread_parent.remove(child) {
                if let Some(set) = self.thread_children.get_mut(&old_parent) {
                    set.remove(child);
                    if set.is_empty() {
                        self.thread_children.remove(&old_parent);
                    }
                }
            }
            if !v.is_empty() {
                self.thread_parent.insert(child.to_string(), v.to_string());
                self.thread_children.entry(v.to_string()).or_default().insert(child.to_string());
            }
            return BitSync::None;
        }
        if let Some(tid) = k.strip_prefix("liveness.") {
            let is_stalled = v.contains("true")
                && serde_json::from_str::<serde_json::Value>(v)
                    .ok()
                    .and_then(|j| j.get("stalled").and_then(|b| b.as_bool()))
                    .unwrap_or(false);
            if is_stalled {
                self.stalled_threads.insert(tid.to_string());
            } else {
                self.stalled_threads.remove(tid);
            }
            return BitSync::None;
        }
        if let Some(tid) = k.strip_prefix("launch.input.") {
            if v.is_empty() {
                self.launch_inputs.remove(tid);
            } else {
                self.launch_inputs.insert(tid.to_string());
            }
            return BitSync::None;
        }
        if let Some(tid) = k.strip_prefix("fallback.input.") {
            if v.is_empty() {
                self.fallback_inputs.remove(tid);
            } else {
                self.fallback_inputs.insert(tid.to_string());
            }
            return BitSync::None;
        }
        if let Some(th) = k.strip_prefix("wakes.by.") {
            if v.is_empty() {
                self.wakes_by_nonempty.remove(th);
            } else {
                self.wakes_by_nonempty.insert(th.to_string());
            }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("wake.") {
            if v.is_empty() {
                self.parsed_wakes.remove(id);
            } else {
                let o = super::fam::json::parse_or_null(v);
                self.parsed_wakes.insert(
                    id.to_string(),
                    ParsedWakeEntry {
                        kind: super::fam::json::gstr(&o, "kind", "").to_string(),
                        target: super::fam::json::gstr(&o, "target", "").to_string(),
                        by: super::fam::json::gstr(&o, "by", "").to_string(),
                        created: super::fam::json::gnat(&o, "created", u64::MAX),
                    },
                );
            }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("told.") {
            if let Some(old_at) = self.told_at.remove(k) {
                self.told_by_age.remove(&(Reverse(old_at), k.to_string()));
            }
            if !v.is_empty() {
                let at = super::fam::turnend::told_stamp(id)
                    .unwrap_or_else(|| super::fam::json::gnat(&super::fam::json::parse_or_null(v), "at", 0));
                self.told_at.insert(k.to_string(), at);
                self.told_by_age.insert((Reverse(at), k.to_string()));
            }
            return BitSync::None;
        }
        if let Some(child) = k.strip_prefix("launch.") {
            if let Some(old_by) = self.launch_parent.remove(child) {
                if let Some(set) = self.launch_children.get_mut(&old_by) {
                    set.remove(child);
                    if set.is_empty() {
                        self.launch_children.remove(&old_by);
                    }
                }
            }
            let by = {
                let mut chars = v.chars();
                chars.next();
                chars.as_str()
            };
            if !by.is_empty() {
                self.launch_parent.insert(child.to_string(), by.to_string());
                self.launch_children.entry(by.to_string()).or_default().insert(child.to_string());
            }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("provider.resume.") {
            let on = !v.is_empty();
            if on { self.provider_resume.insert(id.to_string()); } else { self.provider_resume.remove(id); }
            return BitSync::One(id, super::PB_PROVIDER_RESUME, on);
        }
        if let Some(id) = k.strip_prefix("carry.wait.") {
            let on = v == "1";
            if on { self.carry_wait.insert(id.to_string()); } else { self.carry_wait.remove(id); }
            return BitSync::One(id, super::PB_CARRY_WAIT, on);
        }
        if let Some(id) = k.strip_prefix("sidebar.cut.") {
            let on = !v.is_empty();
            if on { self.sidebar_cut.insert(id.to_string()); } else { self.sidebar_cut.remove(id); }
            return BitSync::One(id, super::PB_SIDEBAR_CUT, on);
        }
        if let Some(id) = k.strip_prefix("sidebar.pagehost.") {
            let on = !v.is_empty();
            if on { self.pagehost.insert(id.to_string()); } else { self.pagehost.remove(id); }
            return BitSync::One(id, super::PB_PAGEHOST, on);
        }
        if k == "sidebar.looked.since" {
            self.looked_since = v.parse().unwrap_or(0);
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("sidebar.looked.") {
            let n: u64 = v.parse().unwrap_or(0);
            if n == 0 { self.looked_at.remove(id); } else { self.looked_at.insert(id.to_string(), n); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("sidebar.read.") {
            let n: u64 = v.parse().unwrap_or(0);
            if n == 0 { self.read_at.remove(id); } else { self.read_at.insert(id.to_string(), n); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("sidebar.wait.") {
            if v.is_empty() { self.sidebar_wait.remove(id); } else { self.sidebar_wait.insert(id.to_string(), v.to_string()); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("sidebar.pin.") {
            let n: u64 = v.parse().unwrap_or(0);
            if n == 0 { self.sidebar_pin.remove(id); } else { self.sidebar_pin.insert(id.to_string(), n); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("sidebar.archived.") {
            let n: u64 = v.parse().unwrap_or(0);
            if n == 0 { self.sidebar_archived.remove(id); } else { self.sidebar_archived.insert(id.to_string(), n); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("sidebar.visit.") {
            let n: u64 = v.parse().unwrap_or(0);
            if n == 0 { self.sidebar_visit.remove(id); } else { self.sidebar_visit.insert(id.to_string(), n); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("sidebar.fold.") {
            let n: u64 = v.parse().unwrap_or(0);
            if n == 0 { self.sidebar_fold.remove(id); } else { self.sidebar_fold.insert(id.to_string(), n); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("sidebar.group.of.") {
            if v.is_empty() { self.sidebar_group_of.remove(id); } else { self.sidebar_group_of.insert(id.to_string(), v.to_string()); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("sidebar.swarm.settled.") {
            let n: u64 = v.parse().unwrap_or(0);
            if n == 0 { self.sidebar_swarm_settled.remove(id); } else { self.sidebar_swarm_settled.insert(id.to_string(), n); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("thread.tree.") {
            if v.is_empty() { self.thread_tree.remove(id); } else { self.thread_tree.insert(id.to_string(), v == "1"); }
            return BitSync::None;
        }
        if let Some(id) = k.strip_prefix("bg.") {
            let on = has_active_work_line(v);
            if on { self.active_bg.insert(id.to_string()); } else { self.active_bg.remove(id); }
            if has_nonempty_line(v) { self.nonempty_bg.insert(id.to_string()); } else { self.nonempty_bg.remove(id); }
            return BitSync::One(id, super::PB_ACTIVE_BG, on);
        }
        if let Some(id) = k.strip_prefix("watch.") {
            let on = has_active_work_line(v);
            if on { self.active_watch.insert(id.to_string()); } else { self.active_watch.remove(id); }
            if has_watching_line(v) { self.watching_watch.insert(id.to_string()); } else { self.watching_watch.remove(id); }
            if has_nonempty_line(v) { self.nonempty_watch.insert(id.to_string()); } else { self.nonempty_watch.remove(id); }
            return BitSync::One(id, super::PB_ACTIVE_WATCH, on);
        }
        if k == "locks.names" {
            self.lock_order.clear();
            for (i, name) in v.split('\n').filter(|l| !l.is_empty()).enumerate() {
                self.lock_order.entry(name.to_string()).or_insert(i);
            }
            return BitSync::None;
        }
        if let Some(name) = k.strip_prefix("lock.") {
            if !name.is_empty() && !name.contains('.') {
                self.on_lock_setting(name, v);
            }
            return BitSync::None;
        }
        if k.starts_with("secret.ask.") {
            let old = self.secret_ask_by_key.remove(k);
            if let Some(ref old_th) = old {
                if let Some(c) = self.secret_asks_by_thread.get_mut(old_th) {
                    *c = c.saturating_sub(1);
                    if *c == 0 {
                        self.secret_asks_by_thread.remove(old_th);
                    }
                }
            }
            let mut new = None;
            if !v.is_empty() {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(v) {
                    if let Some(th) = j["thread"].as_str().filter(|t| !t.is_empty()) {
                        self.secret_ask_by_key.insert(k.to_string(), th.to_string());
                        *self.secret_asks_by_thread.entry(th.to_string()).or_default() += 1;
                        new = Some(th.to_string());
                    }
                }
            }
            return BitSync::Secret { old, new };
        }
        BitSync::None
    }

    fn on_lock_setting(&mut self, name: &str, v: &str) {
        if let Some(old_parties) = self.lock_parties.remove(name) {
            for id in old_parties {
                if let Some(set) = self.locks_by_thread.get_mut(&id) {
                    set.remove(name);
                    if set.is_empty() {
                        self.locks_by_thread.remove(&id);
                    }
                }
            }
        }
        // Fast path for canonical idle locks (avoids JSON parsing 99.9% of idle locks)
        if v.is_empty()
            || v == r#"{"holder":null,"waiters":[],"ready":false}"#
            || v == r#"{"holder":null,"waiters":[],"ready":true}"#
        {
            self.active_locks.remove(name);
            return;
        }
        #[derive(serde::Deserialize, Default)]
        struct LockPartyRef {
            #[serde(default)]
            id: String,
            #[serde(default)]
            thread: String,
        }
        #[derive(serde::Deserialize, Default)]
        struct LockRecRef {
            #[serde(default)]
            holder: Option<LockPartyRef>,
            #[serde(default)]
            waiters: Vec<LockPartyRef>,
            #[serde(default)]
            outside: Option<serde_json::Value>,
        }
        let Ok(rec) = serde_json::from_str::<LockRecRef>(v) else {
            self.active_locks.remove(name);
            return;
        };
        let has_outside = rec.outside.as_ref().is_some_and(serde_json::Value::is_object);
        if rec.holder.is_none() && rec.waiters.is_empty() && !has_outside {
            self.active_locks.remove(name);
            return;
        }
        self.active_locks.insert(name.to_string());
        let mut parties: Vec<String> = Vec::new();
        let mut push_party = |p: &LockPartyRef| {
            if !p.id.is_empty() && !parties.iter().any(|x| x == &p.id) {
                parties.push(p.id.clone());
            }
            if !p.thread.is_empty() && !parties.iter().any(|x| x == &p.thread) {
                parties.push(p.thread.clone());
            }
        };
        if let Some(h) = &rec.holder {
            push_party(h);
        }
        for w in &rec.waiters {
            push_party(w);
        }
        if !parties.is_empty() {
            for id in &parties {
                self.locks_by_thread
                    .entry(id.clone())
                    .or_default()
                    .insert(name.to_string());
            }
            self.lock_parties.insert(name.to_string(), parties);
        }
    }

    /// Upsert a thread into the live index (or remove it if deleted or run_hidden).
    pub fn upsert_thread(&mut self, id: &str, t: &Thread, run_hidden: bool) {
        if t.deleted {
            self.on_thread_deleted(id, &t.project, run_hidden);
            return;
        }
        self.clear_deleted_project_thread(id);
        self.sync_abnormal_entry(id, t);
        // Maintain threads_by_project for all live non-deleted threads using `thread_project` so run_hidden threads never leak.
        if let Some(old_proj) = self.thread_project.get(id) {
            if old_proj != &t.project {
                let old_proj = old_proj.clone();
                if let Some(set) = self.threads_by_project.get_mut(&old_proj) {
                    set.remove(id);
                    if set.is_empty() {
                        self.threads_by_project.remove(&old_proj);
                    }
                }
                if let Some(slot) = self.project_best_live.get_mut(&old_proj) {
                    if slot.as_ref().is_some_and(|(b, _)| b == id) {
                        *slot = None;
                    }
                }
                self.thread_project.insert(id.to_string(), t.project.clone());
                self.threads_by_project.entry(t.project.clone()).or_default().insert(id.to_string());
            }
        } else {
            self.thread_project.insert(id.to_string(), t.project.clone());
            self.threads_by_project.entry(t.project.clone()).or_default().insert(id.to_string());
        }
        if t.deleted || t.archived {
            if let Some(slot) = self.project_best_live.get_mut(&t.project) {
                if slot.as_ref().is_some_and(|(b, _)| b == id) {
                    *slot = None;
                }
            }
        } else {
            match self.project_best_live.get_mut(&t.project) {
                Some(slot @ Some(_)) => {
                    let (best_id, best_at) = slot.as_mut().unwrap();
                    if (t.activity, id) > (*best_at, best_id.as_str()) {
                        *best_id = id.to_string();
                        *best_at = t.activity;
                    } else if best_id == id && t.activity < *best_at {
                        *slot = None;
                    }
                }
                Some(None) => {}
                None => {
                    self.project_best_live.insert(t.project.clone(), Some((id.to_string(), t.activity)));
                }
            }
        }

        if run_hidden {
            self.remove_thread_slot(id);
            return;
        }

        let order_at = t.activity.max(t.created);
        // Fast path: only activity/archived changed, title & project unchanged!
        if let Some(&slot_id) = self.id_to_slot.get(id) {
            let same_meta = self.slots[slot_id as usize]
                .as_ref()
                .map_or(false, |s| s.title == t.title && s.project == t.project);
            if same_meta {
                if let Some(slot) = self.slots[slot_id as usize].as_mut() {
                    if slot.order_at != order_at {
                        self.by_activity.remove(&(Reverse(slot.order_at), slot_id));
                        slot.order_at = order_at;
                        self.by_activity.insert((Reverse(order_at), slot_id));
                    }
                    if slot.settled_at != t.settled_at {
                        if slot.settled_at > 0 {
                            self.by_settled_at.remove(&(Reverse(slot.settled_at), slot_id));
                        }
                        slot.settled_at = t.settled_at;
                        if t.settled_at > 0 {
                            self.by_settled_at.insert((Reverse(t.settled_at), slot_id));
                        }
                    }
                    slot.activity = t.activity;
                    slot.created = t.created;
                    slot.archived = t.archived;
                }
                if crate::shelf::shelf_of(t) != crate::shelf::Shelf::Settled {
                    self.non_settled_project_threads.entry(t.project.clone()).or_default().insert(id.to_string());
                } else if let Some(s) = self.non_settled_project_threads.get_mut(&t.project) {
                    s.remove(id);
                    if s.is_empty() {
                        self.non_settled_project_threads.remove(&t.project);
                    }
                }
                return;
            }
            self.remove_thread_slot(id);
        }

        let slot_id = if let Some(free) = self.free_slots.pop() {
            free
        } else {
            let next = self.slots.len() as u32;
            self.slots.push(None);
            next
        };

        let title_lower = t.title.to_lowercase();
        let s = slug(&t.title);

        if !s.is_empty() {
            sorted_insert(self.slug_to_slots.entry(s.clone()).or_default(), slot_id);
        }
        self.by_activity.insert((Reverse(order_at), slot_id));
        if t.settled_at > 0 {
            self.by_settled_at.insert((Reverse(t.settled_at), slot_id));
        }
        sorted_insert(self.project_slots.entry(t.project.clone()).or_default(), slot_id);
        self.visible_project_threads.entry(t.project.clone()).or_default().insert(id.to_string());
        if crate::shelf::shelf_of(t) != crate::shelf::Shelf::Settled {
            self.non_settled_project_threads.entry(t.project.clone()).or_default().insert(id.to_string());
        }

        // Index trigrams and words from both title_lower and slug
        let mut tris = Vec::with_capacity(title_lower.len() + s.len());
        extract_trigrams(&title_lower, &mut tris);
        extract_trigrams(&s, &mut tris);
        tris.sort_unstable();
        tris.dedup();
        for tri in tris {
            sorted_insert(self.trigrams.entry(tri).or_default(), slot_id);
        }

        let mut words = Vec::new();
        extract_words(&title_lower, &mut words);
        extract_words(&s, &mut words);
        words.sort_unstable();
        words.dedup();
        for w in words {
            sorted_insert(self.word_index.entry(w).or_default(), slot_id);
        }

        self.slots[slot_id as usize] = Some(ThreadSlot {
            id: id.to_string(),
            title: t.title.clone(),
            title_lower,
            slug: s,
            project: t.project.clone(),
            activity: t.activity,
            created: t.created,
            settled_at: t.settled_at,
            archived: t.archived,
            order_at,
        });
        self.id_to_slot.insert(id.to_string(), slot_id);
    }

    pub fn on_pending(&mut self, thread: &str, count: u64) {
        if count > 0 {
            self.pending_threads.insert(thread.to_string());
        } else {
            self.pending_threads.remove(thread);
        }
    }

    pub fn sync_queue(&mut self, id: &str, q: &[(String, String)]) {
        if q.is_empty() { self.queued.remove(id); }
        else { self.queued.insert(id.into(), q.iter().any(|(msg, _)| !msg.starts_with("handoff:"))); }
    }

    pub fn queued_threads(&self) -> impl Iterator<Item = (&str, bool)> {
        self.queued.iter().map(|(id, &working)| (id.as_str(), working))
    }

    pub fn sync_busy_turn(&mut self, thread: &str, busy: bool) {
        if busy {
            if !self.busy_turn_threads.contains(thread) { self.busy_turn_threads.insert(thread.to_string()); }
        } else {
            self.busy_turn_threads.remove(thread);
        }
    }

    #[inline]
    fn sync_abnormal_entry(&mut self, id: &str, t: &Thread) {
        let keep = !t.deleted
            && !super::visible::settled_of_thread(t)
            && matches!(t.turn, super::Turn::Failed | super::Turn::Interrupted);
        if keep {
            let ord = t.activity.max(t.created);
            if let Some(&old) = self.abnormal_order.get(id) {
                if old == ord {
                    return;
                }
                self.abnormal_by_activity.remove(&(Reverse(old), id.to_string()));
            }
            self.abnormal_order.insert(id.to_string(), ord);
            self.abnormal_by_activity.insert((Reverse(ord), id.to_string()));
        } else if let Some(old) = self.abnormal_order.remove(id) {
            self.abnormal_by_activity.remove(&(Reverse(old), id.to_string()));
        }
    }

    fn clear_deleted_project_thread(&mut self, id: &str) {
        if let Some(old_proj) = self.deleted_thread_project.remove(id) {
            if let Some(set) = self.deleted_project_threads.get_mut(&old_proj) {
                set.remove(id);
                if set.is_empty() {
                    self.deleted_project_threads.remove(&old_proj);
                }
            }
        }
    }

    pub fn on_thread_deleted(&mut self, id: &str, project: &str, run_hidden: bool) {
        self.remove_thread(id);
        if !run_hidden && !project.is_empty() {
            self.deleted_thread_project.insert(id.to_string(), project.to_string());
            self.deleted_project_threads.entry(project.to_string()).or_default().insert(id.to_string());
        }
    }

    pub fn remove_thread(&mut self, id: &str) {
        self.clear_deleted_project_thread(id);
        self.pending_threads.remove(id);
        if let Some(old) = self.abnormal_order.remove(id) {
            self.abnormal_by_activity.remove(&(Reverse(old), id.to_string()));
        }
        if let Some(old_proj) = self.thread_project.remove(id) {
            if let Some(set) = self.threads_by_project.get_mut(&old_proj) {
                set.remove(id);
                if set.is_empty() {
                    self.threads_by_project.remove(&old_proj);
                }
            }
            if let Some(slot) = self.project_best_live.get_mut(&old_proj) {
                if slot.as_ref().is_some_and(|(b, _)| b == id) {
                    *slot = None;
                }
            }
        }
        self.remove_thread_slot(id);
    }

    /// O(1) lookup for the most-recent live (`!archived && !deleted`) thread in `pid` (matching `rail::host` tie-break `(activity, id)`).
    /// Returns `Some("")` when `pid` has no live threads, `Some(id)` when known exact, or `None` when invalidated and caller should fall back to scanning.
    #[inline]
    pub fn project_best_live(&self, pid: &str) -> Option<&str> {
        match self.project_best_live.get(pid) {
            None => Some(""),
            Some(Some((id, _))) => Some(id.as_str()),
            Some(None) => None,
        }
    }

    fn remove_thread_slot(&mut self, id: &str) {
        let Some(slot_id) = self.id_to_slot.remove(id) else {
            return;
        };
        let Some(old) = self.slots[slot_id as usize].take() else {
            return;
        };
        if !old.slug.is_empty() {
            if let Some(v) = self.slug_to_slots.get_mut(&old.slug) {
                sorted_remove(v, slot_id);
                if v.is_empty() {
                    self.slug_to_slots.remove(&old.slug);
                }
            }
        }
        self.by_activity.remove(&(Reverse(old.order_at), slot_id));
        if old.settled_at > 0 {
            self.by_settled_at.remove(&(Reverse(old.settled_at), slot_id));
        }
        if let Some(v) = self.project_slots.get_mut(&old.project) {
            sorted_remove(v, slot_id);
            if v.is_empty() {
                self.project_slots.remove(&old.project);
            }
        }
        if let Some(s) = self.visible_project_threads.get_mut(&old.project) {
            s.remove(id);
            if s.is_empty() {
                self.visible_project_threads.remove(&old.project);
            }
        }
        if let Some(s) = self.non_settled_project_threads.get_mut(&old.project) {
            s.remove(id);
            if s.is_empty() {
                self.non_settled_project_threads.remove(&old.project);
            }
        }

        let mut tris = Vec::with_capacity(old.title_lower.len() + old.slug.len());
        extract_trigrams(&old.title_lower, &mut tris);
        extract_trigrams(&old.slug, &mut tris);
        tris.sort_unstable();
        tris.dedup();
        for tri in tris {
            if let Some(v) = self.trigrams.get_mut(&tri) {
                sorted_remove(v, slot_id);
                if v.is_empty() {
                    self.trigrams.remove(&tri);
                }
            }
        }

        let mut words = Vec::new();
        extract_words(&old.title_lower, &mut words);
        extract_words(&old.slug, &mut words);
        words.sort_unstable();
        words.dedup();
        for w in words {
            if let Some(v) = self.word_index.get_mut(&w) {
                sorted_remove(v, slot_id);
                if v.is_empty() {
                    self.word_index.remove(&w);
                }
            }
        }

        self.free_slots.push(slot_id);
    }

    // ---- O(1) secondary lookup queries ----



    /// Smallest `settled_at` in `[lo_inclusive, hi_exclusive)` in O(log N) via `by_settled_at` range query.
    #[inline]
    pub fn earliest_settled_in_window(&self, lo_inclusive: u64, hi_exclusive: u64) -> Option<u64> {
        if hi_exclusive <= lo_inclusive || self.by_settled_at.is_empty() {
            return None;
        }
        let hi_inc = hi_exclusive - 1;
        // `by_settled_at` is ordered by `Reverse(sat)` ascending (so `sat` descending);
        // the last element in `[Reverse(hi_inc)..=Reverse(lo_inclusive)]` has the smallest `sat >= lo_inclusive`.
        self.by_settled_at
            .range((Reverse(hi_inc), 0u32)..=(Reverse(lo_inclusive), u32::MAX))
            .next_back()
            .map(|&(Reverse(sat), _)| sat)
    }

    /// Smallest `activity` in `[lo_inclusive, hi_exclusive)` in O(log N + K) via `by_activity` range query.
    #[inline]
    pub fn earliest_activity_in_window(&self, lo_inclusive: u64, hi_exclusive: u64) -> Option<u64> {
        if hi_exclusive <= lo_inclusive || self.by_activity.is_empty() {
            return None;
        }
        let hi_inc = hi_exclusive - 1;
        // `order_at = activity.max(created) >= activity`, so any thread with `activity` in `[lo_inclusive, hi_exclusive)`
        // has `order_at >= lo_inclusive`. In the normal case (`created <= activity`), `order_at == activity` so it lies
        // in `[Reverse(hi_inc)..=Reverse(lo_inclusive)]`.
        let mut best: Option<u64> = None;
        for &(_, slot_id) in self.by_activity.range((Reverse(hi_inc), 0u32)..=(Reverse(lo_inclusive), u32::MAX)) {
            if let Some(s) = self.slots[slot_id as usize].as_ref() {
                if s.activity >= lo_inclusive && s.activity < hi_exclusive {
                    best = Some(best.map_or(s.activity, |b| b.min(s.activity)));
                }
            }
        }
        best
    }

    #[inline]
    pub fn has_any_open_ask(&self) -> bool {
        !self.open_asks_by_thread.is_empty()
    }

    #[inline]
    pub fn has_open_ask(&self, thread: &str) -> bool {
        !self.open_asks_by_thread.is_empty() && self.open_asks_by_thread.contains_key(thread)
    }


    pub fn open_ask_threads(&self) -> impl Iterator<Item = &str> {
        self.open_asks_by_thread.keys().map(String::as_str)
    }

    #[inline]
    pub fn has_secret_ask(&self, thread: &str) -> bool {
        !self.secret_asks_by_thread.is_empty() && self.secret_asks_by_thread.contains_key(thread)
    }

    #[inline]
    pub fn has_any_secret_ask(&self) -> bool {
        !self.secret_asks_by_thread.is_empty()
    }

    pub fn secret_ask_threads(&self) -> impl Iterator<Item = &str> {
        self.secret_asks_by_thread.keys().map(String::as_str)
    }

    #[inline]
    pub fn has_any_task(&self, parent: &str) -> bool {
        self.tasks_by_parent.get(parent).map_or(false, |(tot, _)| *tot > 0)
    }

    #[inline]
    pub fn has_active_task(&self, parent: &str) -> bool {
        !self.active_task_ids_by_parent.is_empty() && self.active_task_ids_by_parent.contains_key(parent)
    }

    pub fn task_all_children(&self, parent: &str) -> Option<&HashMap<String, usize>> {
        self.task_all_children.get(parent)
    }

    pub fn task_active_children(&self, parent: &str) -> Option<&HashMap<String, usize>> {
        self.task_active_children.get(parent)
    }

    /// Sorted active (non-terminal) task IDs delegated by `parent` (O(1) lookup).
    pub fn active_task_ids(&self, parent: &str) -> Option<&BTreeSet<String>> {
        self.active_task_ids_by_parent.get(parent)
    }

    /// Active (non-idle) lock names in `locks.names` order (O(active_locks)).
    pub fn active_lock_names(&self) -> Vec<&str> {
        if self.active_locks.is_empty() || self.lock_order.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<(usize, &str)> = self
            .active_locks
            .iter()
            .filter_map(|n| self.lock_order.get(n).map(|&ord| (ord, n.as_str())))
            .collect();
        if out.len() > 1 {
            out.sort_unstable_by_key(|&(ord, _)| ord);
        }
        out.into_iter().map(|(_, n)| n).collect()
    }

    /// Lock names where `thread` appears as holder or waiter (matching either `party.id` or `party.thread`),
    /// in `locks.names` order (O(1) when the thread holds/waits on no locks).
    pub fn locks_for_thread(&self, thread: &str) -> Vec<&str> {
        let Some(set) = self.locks_by_thread.get(thread) else {
            return Vec::new();
        };
        if self.lock_order.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<(usize, &str)> = set
            .iter()
            .filter_map(|n| self.lock_order.get(n).map(|&ord| (ord, n.as_str())))
            .collect();
        if out.len() > 1 {
            out.sort_unstable_by_key(|&(ord, _)| ord);
        }
        out.into_iter().map(|(_, n)| n).collect()
    }

    #[inline]
    pub fn thread_parent(&self, child: &str) -> Option<&str> {
        self.thread_parent.get(child).map(String::as_str)
    }

    #[inline]
    pub fn has_thread_parent(&self, child: &str) -> bool {
        !self.thread_parent.is_empty() && self.thread_parent.contains_key(child)
    }

    pub fn thread_parents(&self) -> impl Iterator<Item = (&str, &str)> {
        self.thread_parent.iter().map(|(c, p)| (c.as_str(), p.as_str()))
    }

    pub fn thread_children(&self, parent: &str) -> Option<&HashSet<String>> {
        self.thread_children.get(parent)
    }

    #[inline]
    pub fn is_in_thread_tree(&self, id: &str) -> bool {
        (!self.thread_parent.is_empty() && self.thread_parent.contains_key(id))
            || (!self.thread_children.is_empty() && self.thread_children.contains_key(id))
    }

    pub fn launch_children(&self, parent: &str) -> Option<&HashSet<String>> {
        self.launch_children.get(parent)
    }

    #[inline]
    pub fn order_state(&self, thread: &str) -> Option<&str> {
        self.order_state.get(thread).map(String::as_str)
    }

    #[inline]
    pub fn has_any_order_signal(&self) -> bool {
        !self.order_state.is_empty() || !self.order_wait.is_empty()
    }

    pub fn order_states(&self) -> impl Iterator<Item = (&str, &str)> {
        self.order_state.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn order_waits(&self) -> impl Iterator<Item = &str> {
        self.order_wait.iter().map(String::as_str)
    }

    pub fn busy_turn_threads(&self) -> impl Iterator<Item = &str> {
        self.busy_turn_threads.iter().map(String::as_str)
    }

    /// Non-deleted, non-settled abnormal (`Failed` | `Interrupted`) threads with `activity.max(created) >= since`
    /// (or all of them when `since == 0`), in descending order.
    pub fn abnormal_non_settled_since(&self, since: u64) -> impl Iterator<Item = &str> {
        self.abnormal_by_activity
            .iter()
            .take_while(move |(Reverse(ord), _)| since == 0 || *ord >= since)
            .map(|(_, id)| id.as_str())
    }

    pub fn carry_wait_threads(&self) -> impl Iterator<Item = &str> {
        self.carry_wait.iter().map(String::as_str)
    }

    pub fn active_task_parents(&self) -> impl Iterator<Item = &str> {
        self.active_task_ids_by_parent.keys().map(String::as_str)
    }

    pub fn pending_threads(&self) -> impl Iterator<Item = &str> {
        self.pending_threads.iter().map(String::as_str)
    }

    /// Live, non-deleted, non-run-hidden thread slots ordered by `activity.max(created)` descending.
    pub fn by_activity_slots(&self) -> impl Iterator<Item = &ThreadSlot> {
        self.by_activity.iter().filter_map(|&(_, slot_id)| self.slots.get(slot_id as usize)?.as_ref())
    }

    pub fn nonempty_bg_threads(&self) -> impl Iterator<Item = &str> {
        self.nonempty_bg.iter().map(String::as_str)
    }

    pub fn nonempty_watch_threads(&self) -> impl Iterator<Item = &str> {
        self.nonempty_watch.iter().map(String::as_str)
    }

    #[inline]
    pub fn has_nonempty_bg(&self, thread: &str) -> bool {
        !self.nonempty_bg.is_empty() && self.nonempty_bg.contains(thread)
    }

    #[inline]
    pub fn has_watching_watch(&self, thread: &str) -> bool {
        !self.watching_watch.is_empty() && self.watching_watch.contains(thread)
    }

    #[inline]
    pub fn has_nonempty_watch(&self, thread: &str) -> bool {
        !self.nonempty_watch.is_empty() && self.nonempty_watch.contains(thread)
    }

    #[inline]
    pub fn active_task_count(&self, parent: &str) -> usize {
        if self.tasks_by_parent.is_empty() { 0 } else { self.tasks_by_parent.get(parent).map_or(0, |(_, act)| *act) }
    }

    #[inline]
    pub fn is_task_child(&self, child: &str) -> bool {
        !self.task_parents_by_child.is_empty() && self.task_parents_by_child.contains_key(child)
    }

    #[inline]
    pub fn task_parents_of(&self, child: &str) -> Option<&HashMap<String, String>> {
        if self.task_parents_by_child.is_empty() { None } else { self.task_parents_by_child.get(child) }
    }

    #[inline]
    pub fn task_parent_of_child(&self, child: &str) -> Option<&str> {
        if self.task_parents_by_child.is_empty() {
            return None;
        }
        self.task_parents_by_child
            .get(child)
            .and_then(|m| m.values().next())
            .map(String::as_str)
    }

    #[inline]
    pub fn undelivered_tasks(&self) -> impl Iterator<Item = (&str, &str)> {
        self.undelivered_tasks.values().map(|(p, c)| (p.as_str(), c.as_str()))
    }

    /// True if `child` has at least one task whose parent exists in `st.threads` and is not a bot thread.
    #[inline]
    pub fn has_non_bot_task_parent(&self, child: &str, st: &State) -> bool {
        if self.task_parents_by_child.is_empty() { return false }
        let Some(parents) = self.task_parents_by_child.get(child) else {
            return false;
        };
        parents.values().any(|p| st.threads.contains_key(p) && !self.is_bot_thread(p))
    }

    /// True if `child` is the child of at least one delegated task whose parent is not a bot thread
    /// (matching `sidebar::task_kids_hidden` without scanning `st.tasks`).
    #[inline]
    pub fn has_any_non_bot_task_parent(&self, child: &str, st: &State) -> bool {
        if self.task_parents_by_child.is_empty() { return false }
        let Some(parents) = self.task_parents_by_child.get(child) else {
            return false;
        };
        parents.values().any(|p| !st.bot_threads_has(p))
    }

    #[inline]
    pub fn is_bot_thread(&self, thread: &str) -> bool {
        !self.thread_to_bot.is_empty() && self.thread_to_bot.contains_key(thread)
    }

    #[inline]
    pub fn bot_of_thread(&self, thread: &str) -> Option<&str> {
        self.thread_to_bot.get(thread).map(String::as_str)
    }

    #[inline]
    pub fn bot_thread(&self, bot_id: &str) -> Option<&str> {
        if self.bot_to_thread.is_empty() { None } else { self.bot_to_thread.get(bot_id).map(String::as_str) }
    }

    #[inline]
    pub fn project_threads(&self, project: &str) -> Option<&HashSet<String>> {
        self.threads_by_project.get(project)
    }

    /// Live, non-deleted, non-run-hidden thread IDs in `project` (direct `FastSet` scan, zero `slots[sid]` indirection).
    #[inline]
    pub fn project_visible_thread_ids<'a>(&'a self, project: &str) -> impl Iterator<Item = &'a str> {
        self.visible_project_threads
            .get(project)
            .into_iter()
            .flat_map(|s| s.iter().map(String::as_str))
    }

    #[inline]
    pub fn project_visible_count(&self, project: &str) -> usize {
        self.visible_project_threads.get(project).map_or(0, HashSet::len)
    }

    #[inline]
    pub fn project_non_settled_ids<'a>(&'a self, project: &str) -> impl Iterator<Item = &'a str> {
        self.non_settled_project_threads
            .get(project)
            .into_iter()
            .flat_map(|s| s.iter().map(String::as_str))
    }

    /// Live non-deleted, non-run-hidden threads whose `settled_at > cutoff`, newest first,
    /// yielding `(thread_id, project_id)` in O(recent_settled) using `by_settled_at`.
    pub fn recent_settled_thread_projects_since<'a>(&'a self, cutoff: u64) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.by_settled_at
            .iter()
            .take_while(move |(Reverse(at), _)| *at > cutoff)
            .filter_map(|&(_, sid)| self.slots.get(sid as usize).and_then(Option::as_ref))
            .map(|slot| (slot.id.as_str(), slot.project.as_str()))
    }

    #[inline] pub fn sidebar_wait(&self, key: &str) -> Option<&str> { self.sidebar_wait.get(key).map(String::as_str) }
    #[inline] pub fn sidebar_pin(&self, key: &str) -> u64 { if self.sidebar_pin.is_empty() { 0 } else { self.sidebar_pin.get(key).copied().unwrap_or(0) } }
    #[inline] pub fn sidebar_archived(&self, key: &str) -> u64 { if self.sidebar_archived.is_empty() { 0 } else { self.sidebar_archived.get(key).copied().unwrap_or(0) } }
    #[inline] pub fn sidebar_visit(&self, key: &str) -> u64 { if self.sidebar_visit.is_empty() { 0 } else { self.sidebar_visit.get(key).copied().unwrap_or(0) } }
    #[inline] pub fn sidebar_fold(&self, key: &str) -> u64 { if self.sidebar_fold.is_empty() { 0 } else { self.sidebar_fold.get(key).copied().unwrap_or(0) } }
    #[inline] pub fn sidebar_group_of(&self, key: &str) -> Option<&str> { if self.sidebar_group_of.is_empty() { None } else { self.sidebar_group_of.get(key).map(String::as_str) } }
    #[inline] pub fn sidebar_group_of_is_empty(&self) -> bool { self.sidebar_group_of.is_empty() }
    #[inline] pub fn sidebar_swarm_settled(&self, room: &str) -> u64 { if self.sidebar_swarm_settled.is_empty() { 0 } else { self.sidebar_swarm_settled.get(room).copied().unwrap_or(0) } }
    #[inline] pub fn thread_tree_override(&self, id: &str) -> Option<bool> { if self.thread_tree.is_empty() { None } else { self.thread_tree.get(id).copied() } }
    #[inline] pub fn has_any_thread_tree_override(&self) -> bool { !self.thread_tree.is_empty() }
    #[inline] pub fn has_live_swarm(&self) -> bool { !self.live_swarms.is_empty() }
    #[inline] pub fn live_swarm_ids(&self) -> impl Iterator<Item = &str> { self.live_swarms.iter().map(String::as_str) }
    #[inline] pub fn ended_swarm_ids(&self) -> impl Iterator<Item = &str> { self.ended_swarms.iter().map(String::as_str) }

    #[inline]
    pub fn project_deleted_visible_ids(&self, project: &str) -> Option<&HashSet<String>> {
        self.deleted_project_threads.get(project)
    }

    #[inline]
    pub fn has_any_autosettle_unread(&self) -> bool { !self.autosettle_unread.is_empty() }
    #[inline]
    pub fn has_any_provider_resume(&self) -> bool { !self.provider_resume.is_empty() }
    #[inline]
    pub fn provider_resume_threads(&self) -> impl Iterator<Item = &String> { self.provider_resume.iter() }
    #[inline]
    pub fn has_any_pagehost(&self) -> bool { !self.pagehost.is_empty() }
    #[inline]
    pub fn has_auth_wait(&self, thread: &str) -> bool { !self.auth_wait.is_empty() && self.auth_wait.contains(thread) }
    #[inline]
    pub fn is_autosettle_unread(&self, thread: &str) -> bool { !self.autosettle_unread.is_empty() && self.autosettle_unread.contains(thread) }
    #[inline]
    pub fn is_stalled(&self, thread: &str) -> bool { !self.stalled_threads.is_empty() && self.stalled_threads.contains(thread) }
    #[inline]
    pub fn launch_parent(&self, child: &str) -> &str {
        if self.launch_parent.is_empty() {
            ""
        } else {
            self.launch_parent.get(child).map(String::as_str).unwrap_or("")
        }
    }
    #[inline]
    pub fn set_autosettle_unread(&mut self, thread: &str, unread: bool) -> bool {
        if unread {
            if !self.autosettle_unread.contains(thread) {
                self.autosettle_unread.insert(thread.to_string());
                true
            } else {
                false
            }
        } else {
            self.autosettle_unread.remove(thread)
        }
    }
    #[inline]
    pub fn has_any_settle_cand(&self) -> bool { !self.settle_cands.is_empty() }
    #[inline]
    pub fn has_settle_cand(&self, thread: &str) -> bool { !self.settle_cands.is_empty() && self.settle_cands.contains(thread) }
    #[inline]
    pub fn settle_cands(&self) -> impl Iterator<Item = &str> { self.settle_cands.iter().map(String::as_str) }
    #[inline]
    pub fn set_settle_cand(&mut self, thread: &str, cand: bool) {
        if cand {
            if !self.settle_cands.contains(thread) {
                self.settle_cands.insert(thread.to_string());
            }
        } else {
            self.settle_cands.remove(thread);
        }
    }
    #[inline]
    pub fn has_any_wakes_by(&self) -> bool { !self.wakes_by_nonempty.is_empty() }
    #[inline]
    pub fn wakes_by_nonempty(&self) -> impl Iterator<Item = &str> { self.wakes_by_nonempty.iter().map(String::as_str) }
    #[inline]
    pub fn parsed_wake(&self, id: &str) -> Option<&ParsedWakeEntry> {
        if self.parsed_wakes.is_empty() { None } else { self.parsed_wakes.get(id) }
    }
    #[inline]
    pub fn told_len(&self) -> usize { self.told_by_age.len() }
    #[inline]
    pub fn told_oldest_at(&self) -> Option<u64> {
        self.told_by_age.last().map(|(Reverse(at), _)| *at)
    }
    #[inline]
    pub fn told_oldest_first(&self) -> impl Iterator<Item = (u64, &str)> {
        self.told_by_age.iter().rev().map(|(Reverse(at), k)| (*at, k.as_str()))
    }
    #[inline]
    pub fn has_any_turn_inputs(&self) -> bool { !self.launch_inputs.is_empty() || !self.fallback_inputs.is_empty() }
    #[inline]
    pub fn launch_input_threads(&self) -> impl Iterator<Item = &str> { self.launch_inputs.iter().map(String::as_str) }
    #[inline]
    pub fn fallback_input_threads(&self) -> impl Iterator<Item = &str> { self.fallback_inputs.iter().map(String::as_str) }
    /// Populate the PebbleIndex-backed bits of `Thread::pebble_bits` across `threads` in O(sparse sets).
    pub fn apply_thread_bits(&self, threads: &mut super::FastMap<String, Thread>) {
        fn set_all(threads: &mut super::FastMap<String, Thread>, ids: &HashSet<String>, bit: u32) {
            for id in ids {
                if let Some(t) = threads.get_mut(id) { t.pebble_bits |= bit; }
            }
        }
        for id in self.open_asks_by_thread.keys() {
            if let Some(t) = threads.get_mut(id) { t.pebble_bits |= super::PB_OPEN_ASK; }
        }
        set_all(threads, &self.auth_wait, super::PB_AUTH_WAIT);
        for id in self.secret_asks_by_thread.keys() {
            if let Some(t) = threads.get_mut(id) { t.pebble_bits |= super::PB_SECRET_ASK; }
        }
        set_all(threads, &self.provider_resume, super::PB_PROVIDER_RESUME);
        set_all(threads, &self.carry_wait, super::PB_CARRY_WAIT);
        set_all(threads, &self.sidebar_cut, super::PB_SIDEBAR_CUT);
        set_all(threads, &self.active_bg, super::PB_ACTIVE_BG);
        set_all(threads, &self.active_watch, super::PB_ACTIVE_WATCH);
        for (id, &(_, act)) in &self.tasks_by_parent {
            if act > 0 {
                if let Some(t) = threads.get_mut(id) { t.pebble_bits |= super::PB_ACTIVE_TASK; }
            }
        }
        set_all(threads, &self.order_wait, super::PB_ORDER_WAIT);
        for (id, parents) in &self.task_parents_by_child {
            let has_non_bot = parents.values().any(|p| threads.contains_key(p) && !self.is_bot_thread(p));
            if let Some(t) = threads.get_mut(id) {
                t.pebble_bits |= super::PB_TASK_CHILD;
                if has_non_bot { t.pebble_bits |= super::PB_NON_BOT_TASK_CHILD; }
            }
        }
        set_all(threads, &self.pagehost, super::PB_PAGEHOST);
    }
    #[inline]
    pub fn has_order_wait(&self, thread: &str) -> bool { !self.order_wait.is_empty() && self.order_wait.contains(thread) }
    #[inline]
    pub fn has_provider_resume(&self, thread: &str) -> bool { !self.provider_resume.is_empty() && self.provider_resume.contains(thread) }
    #[inline]
    pub fn has_carry_wait(&self, thread: &str) -> bool { !self.carry_wait.is_empty() && self.carry_wait.contains(thread) }
    #[inline]
    pub fn has_sidebar_cut(&self, thread: &str) -> bool { !self.sidebar_cut.is_empty() && self.sidebar_cut.contains(thread) }
    #[inline]
    pub fn has_pagehost(&self, thread: &str) -> bool { !self.pagehost.is_empty() && self.pagehost.contains(thread) }
    #[inline]
    pub fn has_active_bg(&self, thread: &str) -> bool { !self.active_bg.is_empty() && self.active_bg.contains(thread) }
    #[inline]
    pub fn has_active_watch(&self, thread: &str) -> bool { !self.active_watch.is_empty() && self.active_watch.contains(thread) }
    #[inline]
    pub fn looked_at(&self, thread: &str) -> u64 { if self.looked_at.is_empty() { 0 } else { self.looked_at.get(thread).copied().unwrap_or(0) } }
    #[inline]
    pub fn looked_since(&self) -> u64 { self.looked_since }
    #[inline]
    pub fn summary(&self, id: &str) -> Option<&str> { self.summaries.get(id).map(String::as_str) }

    /// Threads that may currently want the person (open ask, secret ask, auth wait, pending approvals).
    /// Used by `sections::build` to avoid scanning all 7,500 threads for off-project asks.
    pub fn attention_candidates(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::with_capacity(
            self.open_asks_by_thread.len()
                + self.secret_asks_by_thread.len()
                + self.auth_wait.len()
                + self.pending_threads.len(),
        );
        out.extend(self.open_asks_by_thread.keys().map(String::as_str));
        out.extend(self.secret_asks_by_thread.keys().map(String::as_str));
        out.extend(self.auth_wait.iter().map(String::as_str));
        out.extend(self.pending_threads.iter().map(String::as_str));
        out.sort_unstable();
        out.dedup();
        out
    }

    // ---- O(1) reference resolution (refs_in / refs_plain / give_hits) ----

    #[cfg(test)]
    #[inline]
    pub fn slug_count(&self, s: &str) -> usize {
        self.slug_to_slots.get(s).map_or(0, Vec::len)
    }

    /// Resolve a `>thread` reference slug (either `slug` or `slug-<id_tail>` when duplicated).
    pub fn resolve_thread_ref(&self, rest: &str) -> Option<&ThreadSlot> {
        if let Some(slots) = self.slug_to_slots.get(rest) {
            if let Some(&sid) = slots.first() {
                if let Some(slot) = self.slots[sid as usize].as_ref() {
                    return Some(slot);
                }
            }
        }
        let (base, tail) = rest.rsplit_once('-')?;
        let slots = self.slug_to_slots.get(base)?;
        if slots.len() <= 1 {
            return None;
        }
        for &sid in slots {
            if let Some(slot) = self.slots[sid as usize].as_ref() {
                if slot.id.rsplit('-').next().unwrap_or("") == tail {
                    return Some(slot);
                }
            }
        }
        None
    }

    pub fn resolve_project_ref(&self, rest_lower: &str) -> Option<&ProjectSlot> {
        let id = self.project_slugs.get(rest_lower)?.first()?;
        self.projects.get(id)
    }

    pub fn resolve_bot_ref(&self, rest_lower: &str) -> Option<&BotSlot> {
        let id = self.bot_slugs.get(rest_lower)?.first()?;
        self.bots.get(id)
    }

    pub fn resolve_room_ref(&self, rest_lower: &str) -> Option<&RoomSlot> {
        let id = self.room_slugs.get(rest_lower)?.first()?;
        self.rooms.get(id)
    }

    // ---- Sub-millisecond Sigil Queries ----

    /// Top `limit` thread candidates for `>` sigil completion, matching `mention::rows_at` ranking identically:
    /// (score DESC, same_project DESC, activity DESC, word ASC).
    pub fn query_thread_sigil<'a>(
        &'a self,
        q: &str,
        here: &str,
        here_project: &str,
        include_archived: bool,
        limit: usize,
    ) -> Vec<ThreadSigilHit<'a>> {
        if limit == 0 {
            return Vec::new();
        }
        let mut hits: Vec<ThreadSigilHit<'a>> = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();

        let boost_project = !here_project.is_empty() && here_project != "scratch" && here_project != "chats";
        let consider = |sid: u32, hits: &mut Vec<ThreadSigilHit<'a>>, seen: &mut HashSet<u32>| {
            if !seen.insert(sid) {
                return;
            }
            let Some(slot) = self.slots[sid as usize].as_ref() else {
                return;
            };
            if slot.id == here || slot.slug.is_empty() || (!include_archived && slot.archived) {
                return;
            }
            let sc = sigil_score(&slot.slug, &slot.title_lower, q);
            if sc > 0 {
                let dup = self.slug_to_slots.get(&slot.slug).map_or(false, |v| v.len() > 1);
                hits.push(ThreadSigilHit {
                    slot,
                    score: sc,
                    same_project: boost_project && slot.project == here_project,
                    duplicate_slug: dup,
                });
            }
        };

        if q.is_empty() {
            // Fast path: empty query -> score is 1 for all; same_project threads first, then top by_activity.
            if boost_project {
                if let Some(ps) = self.project_slots.get(here_project) {
                    for &sid in ps {
                        consider(sid, &mut hits, &mut seen);
                    }
                }
            }
            let mut extra = 0usize;
            for &(_, sid) in &self.by_activity {
                let before = hits.len();
                consider(sid, &mut hits, &mut seen);
                if hits.len() > before {
                    extra += 1;
                    if extra >= limit + 4 {
                        break;
                    }
                }
            }
        } else {
            // 1. Trigram candidate retrieval for q.len() >= 3 (covers all score >= 40 matches in slug or title)
            if q.len() >= 3 {
                let mut qtris = Vec::new();
                extract_trigrams(q, &mut qtris);
                qtris.sort_unstable();
                qtris.dedup();
                let mut lists = Vec::with_capacity(qtris.len());
                let mut all_found = true;
                for tri in &qtris {
                    if let Some(v) = self.trigrams.get(tri) {
                        lists.push(v.as_slice());
                    } else {
                        all_found = false;
                        break;
                    }
                }
                if all_found && !lists.is_empty() {
                    for sid in intersect_sorted(lists) {
                        consider(sid, &mut hits, &mut seen);
                    }
                }
            } else {
                // 1–2 char query: scan all indexed slots so no score=40 / same_project hit is ever dropped behind score=15 subsequence hits.
                for &(_, sid) in &self.by_activity {
                    consider(sid, &mut hits, &mut seen);
                }
            }

            // 2. If fewer than `limit` hits with score >= 40, scan by_activity for score-15 subsequence matches
            if hits.len() < limit {
                for &(_, sid) in &self.by_activity {
                    consider(sid, &mut hits, &mut seen);
                }
            }
        }

        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then(b.same_project.cmp(&a.same_project))
                .then(b.slot.activity.cmp(&a.slot.activity))
                .then(a.slot.slug.cmp(&b.slot.slug))
                .then(a.slot.id.cmp(&b.slot.id))
        });
        hits.truncate(limit);
        hits
    }

    pub fn query_projects<'a>(&'a self, q_lower: &str, limit: usize) -> Vec<&'a ProjectSlot> {
        let mut out: Vec<&ProjectSlot> = self
            .projects
            .values()
            .filter(|p| {
                q_lower.is_empty()
                    || p.title_lower.contains(q_lower)
                    || p.root_lower.contains(q_lower)
                    || p.slug.contains(q_lower)
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out.truncate(limit);
        out
    }

    pub fn projects_iter(&self) -> impl Iterator<Item = &ProjectSlot> {
        self.projects.values()
    }

    pub fn bots_iter(&self) -> impl Iterator<Item = &BotSlot> {
        self.bots.values()
    }

    pub fn rooms_iter(&self) -> impl Iterator<Item = &RoomSlot> {
        self.rooms.values()
    }

    // ---- Sub-millisecond Title & Global Search ----

    /// Threads whose title contains every lowercase word in `words`, newest `order_at` first, max `limit`.
    /// Replaces O(N) full-table scan in `session::search::titled`.
    pub fn search_titles<'a>(&'a self, words: &[String], include_archived: bool, limit: usize) -> Vec<&'a ThreadSlot> {
        if words.is_empty() || limit == 0 {
            return Vec::new();
        }
        // Gather trigram posting lists for all words of len >= 3
        let mut lists: Vec<&[u32]> = Vec::new();
        let mut has_trigram_filter = false;
        for w in words {
            if w.len() >= 3 {
                has_trigram_filter = true;
                let mut tris = Vec::new();
                extract_trigrams(w, &mut tris);
                tris.sort_unstable();
                tris.dedup();
                for tri in tris {
                    match self.trigrams.get(&tri) {
                        Some(v) => lists.push(v.as_slice()),
                        None => return Vec::new(), // impossible to match!
                    }
                }
            }
        }

        let mut matched: Vec<&ThreadSlot> = Vec::new();
        if has_trigram_filter {
            for sid in intersect_sorted(lists) {
                let Some(slot) = self.slots[sid as usize].as_ref() else {
                    continue;
                };
                if !include_archived && slot.archived {
                    continue;
                }
                if words.iter().all(|w| slot.title_lower.contains(w.as_str())) {
                    matched.push(slot);
                }
            }
            matched.sort_by(|a, b| b.order_at.cmp(&a.order_at).then(a.id.cmp(&b.id)));
            matched.truncate(limit);
        } else {
            // Short words (len == 2): walk `by_activity` in newest-first order and stop as soon as `limit` hits are found!
            for &(_, sid) in &self.by_activity {
                let Some(slot) = self.slots[sid as usize].as_ref() else {
                    continue;
                };
                if !include_archived && slot.archived {
                    continue;
                }
                if words.iter().all(|w| slot.title_lower.contains(w.as_str())) {
                    matched.push(slot);
                    if matched.len() >= limit {
                        break;
                    }
                }
            }
        }
        matched
    }

    /// Global search for `data/1` `search`: threads whose title OR project title contains `q_lower`, newest first.
    pub fn search_threads_with_project<'a>(
        &'a self,
        q_lower: &str,
        include_archived: bool,
        limit: usize,
    ) -> Vec<&'a ThreadSlot> {
        if q_lower.is_empty() || limit == 0 {
            return Vec::new();
        }
        // Matching project IDs (excluding scratch/chats)
        let matching_projects: HashSet<&str> = self
            .projects
            .values()
            .filter(|p| p.id != "scratch" && p.id != "chats" && p.title_lower.contains(q_lower))
            .map(|p| p.id.as_str())
            .collect();

        let mut seen: HashSet<u32> = HashSet::new();
        let mut matched: Vec<&ThreadSlot> = Vec::new();

        // 1. Add all threads belonging to matching projects
        for pid in &matching_projects {
            if let Some(slots) = self.project_slots.get(*pid) {
                for &sid in slots {
                    if seen.insert(sid) {
                        if let Some(slot) = self.slots[sid as usize].as_ref() {
                            if include_archived || !slot.archived {
                                matched.push(slot);
                            }
                        }
                    }
                }
            }
        }

        // 2. Add threads whose title matches q_lower (trigram-accelerated for len >= 3)
        if q_lower.len() >= 3 {
            let mut tris = Vec::new();
            extract_trigrams(q_lower, &mut tris);
            tris.sort_unstable();
            tris.dedup();
            let mut lists = Vec::with_capacity(tris.len());
            let mut all_found = true;
            for tri in &tris {
                if let Some(v) = self.trigrams.get(tri) {
                    lists.push(v.as_slice());
                } else {
                    all_found = false;
                    break;
                }
            }
            if all_found && !lists.is_empty() {
                for sid in intersect_sorted(lists) {
                    if seen.insert(sid) {
                        if let Some(slot) = self.slots[sid as usize].as_ref() {
                            if (include_archived || !slot.archived) && slot.title_lower.contains(q_lower) {
                                matched.push(slot);
                            }
                        }
                    }
                }
            }
        } else {
            // Take up to `limit` more title hits before sorting. data/1 requests usize::MAX to rank all candidates.
            let need = limit.saturating_add(matched.len());
            for &(_, sid) in &self.by_activity {
                if !seen.insert(sid) {
                    continue;
                }
                if let Some(slot) = self.slots[sid as usize].as_ref() {
                    if (include_archived || !slot.archived) && slot.title_lower.contains(q_lower) {
                        matched.push(slot);
                        if matched.len() >= need {
                            break;
                        }
                    }
                }
            }
        }

        matched.sort_by(|a, b| b.order_at.cmp(&a.order_at).then(a.id.cmp(&b.id)));
        matched.truncate(limit);
        matched
    }

    pub fn indexed_threads(&self) -> usize {
        self.id_to_slot.len()
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn incremental_consistency_zero_stale_reads_on_rename_delete_archive_project_setting() {
        let mut st = State::new();
        st.apply(&json!({"$": "ProjectCreated", "id": "p1", "title": "Alpha Board", "root": "/home/user/alpha", "at": 100}));
        st.apply(&json!({"$": "ProjectCreated", "id": "p2", "title": "Beta Sensor", "root": "/home/user/beta", "at": 200}));
        st.apply(&json!({"$": "ThreadCreated", "id": "t-1", "project": "p1", "title": "Fix impedance mismatch", "provider": "claude", "model": "sonnet", "at": 300}));
        st.apply(&json!({"$": "ThreadCreated", "id": "t-2", "project": "p1", "title": "Fix impedance mismatch", "provider": "claude", "model": "sonnet", "at": 400}));
        st.apply(&json!({"$": "SettingSet", "key": "summary.t-1", "value": "Checked 50 ohm traces", "at": 410}));
        st.apply(&json!({"$": "AskOpened", "id": "a1", "thread": "t-1", "kind": "question", "tool": "ask", "detail": "?", "options": "", "at": 420}));
        st.apply(&json!({"$": "TaskDelegated", "task": "k1", "parent": "t-1", "child": "t-2", "depth": 1, "at": 430}));
        st.apply(&json!({"$": "BotSet", "id": "b1", "name": "Alex Bot", "thread": "t-bot", "persona": "Reviewer", "at": 440}));
        st.apply(&json!({"$": "RoomSet", "id": "r1", "name": "hw-review", "members": "b1", "ephemeral": false, "closed": false, "at": 450}));

        // Initial checks
        assert_eq!(st.pebble.slug_count("fix-impedance-mismatch"), 2);
        assert_eq!(st.pebble.resolve_thread_ref("fix-impedance-mismatch-2").map(|s| s.id.as_str()), Some("t-2"));
        assert_eq!(st.pebble.summary("t-1"), Some("Checked 50 ohm traces"));
        assert!(st.pebble.has_open_ask("t-1"));
        assert_eq!(st.pebble.active_task_count("t-1"), 1);
        assert!(st.pebble.is_task_child("t-2"));
        assert!(st.pebble.is_bot_thread("t-bot"));
        assert_eq!(st.pebble.resolve_project_ref("alpha-board").map(|p| p.id.as_str()), Some("p1"));
        assert_eq!(st.pebble.resolve_bot_ref("alex-bot").map(|b| b.id.as_str()), Some("b1"));
        assert_eq!(st.pebble.resolve_room_ref("hw-review").map(|r| r.id.as_str()), Some("r1"));

        // Rename t-1 -> old title/trigrams must disappear immediately!
        st.apply(&json!({"$": "ThreadRenamed", "id": "t-1", "title": "Calibrate thermal probe", "at": 500}));
        assert_eq!(st.pebble.slug_count("fix-impedance-mismatch"), 1);
        assert!(st.pebble.search_titles(&["impedance".into()], true, 10).iter().all(|s| s.id != "t-1"));
        assert_eq!(st.pebble.search_titles(&["thermal".into(), "probe".into()], true, 10).len(), 1);
        assert_eq!(st.pebble.resolve_thread_ref("calibrate-thermal-probe").map(|s| s.id.as_str()), Some("t-1"));

        // Delete t-2 -> must disappear from sigils, refs, and search immediately!
        st.apply(&json!({"$": "ThreadDeleted", "id": "t-2", "at": 600}));
        assert_eq!(st.pebble.slug_count("fix-impedance-mismatch"), 0);
        assert!(st.pebble.resolve_thread_ref("fix-impedance-mismatch").is_none());
        assert!(st.pebble.search_titles(&["impedance".into()], true, 10).is_empty());

        // Clear summary, close ask, finish task, remove project/bot/room -> zero stale entries
        st.apply(&json!({"$": "SettingSet", "key": "summary.t-1", "value": "", "at": 610}));
        assert_eq!(st.pebble.summary("t-1"), None);
        st.apply(&json!({"$": "AskClosed", "id": "a1", "answer": "ok", "at": 620}));
        assert!(!st.pebble.has_open_ask("t-1"));
        st.apply(&json!({"$": "TaskStateSet", "task": "k1", "state": "done", "summary": "ok", "at": 630}));
        assert_eq!(st.pebble.active_task_count("t-1"), 0);
        assert!(st.pebble.has_any_task("t-1"));
        st.apply(&json!({"$": "ProjectRemoved", "id": "p1", "at": 640}));
        assert!(st.pebble.resolve_project_ref("alpha-board").is_none());
        st.apply(&json!({"$": "BotDeleted", "id": "b1", "at": 650}));
        assert!(!st.pebble.is_bot_thread("t-bot"));
        assert!(st.pebble.resolve_bot_ref("alex-bot").is_none());
        st.apply(&json!({"$": "RoomDeleted", "id": "r1", "at": 660}));
        assert!(st.pebble.resolve_room_ref("hw-review").is_none());
    }

    #[test]
    fn checkpoint_serde_roundtrip_rebuilds_identical_pebble_index() {
        let mut st = State::new();
        st.apply(&json!({"$": "ProjectCreated", "id": "p1", "title": "Solar MPPT", "root": "/home/user/solar", "at": 10}));
        st.apply(&json!({"$": "ThreadCreated", "id": "t-10", "project": "p1", "title": "Verify buck converter efficiency", "provider": "claude", "model": "sonnet", "at": 20}));
        st.apply(&json!({"$": "SettingSet", "key": "summary.t-10", "value": "94% peak at 12V", "at": 25}));
        st.apply(&json!({"$": "AskOpened", "id": "ask-1", "thread": "t-10", "kind": "approval", "tool": "Bash", "detail": "ok?", "options": "", "at": 30}));
        st.apply(&json!({"$": "PendingChanged", "thread": "t-10", "count": 1, "at": 31}));

        let bytes = serde_json::to_vec(&st).unwrap();
        let mut restored: State = serde_json::from_slice(&bytes).unwrap();
        restored.rebuild_pebble_index();

        assert_eq!(restored.pebble.indexed_threads(), 1);
        assert_eq!(restored.pebble.summary("t-10"), Some("94% peak at 12V"));
        assert!(restored.pebble.has_open_ask("t-10"));
        assert_eq!(restored.pebble.resolve_thread_ref("verify-buck-converter-efficiency").map(|s| s.id.as_str()), Some("t-10"));
        assert_eq!(restored.pebble.resolve_project_ref("solar-mppt").map(|p| p.id.as_str()), Some("p1"));
        assert_eq!(restored.pebble.search_titles(&["buck".into(), "efficiency".into()], true, 5).len(), 1);
        assert_eq!(st.digest_json(), restored.digest_json());
    }

    #[test]
    fn randomized_differential_oracle_matches_brute_force_state() {
        let mut st = State::new();
        let mut rng: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || -> u64 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        let words_pool = ["lidar", "motor", "pcb", "thermal", "usb", "solar", "bus", "rf", "cad", "audio"];
        for p in 0..8 {
            st.apply(&json!({"$": "ProjectCreated", "id": format!("p{p}"), "title": format!("proj-{p}-{}", words_pool[p]), "root": format!("/home/user/p{p}"), "at": 10 + p as u64}));
        }
        st.apply(&json!({"$": "BotSet", "id": "b0", "name": "Bub", "thread": "t-bot-0", "persona": "Uber", "at": 1}));
        st.apply(&json!({"$": "UberSet", "bot": "b0", "uid": "u1", "at": 2}));

        // Drive 600 randomized events including RunSet, mail.private.owner.*, ThreadProjectSet, ThreadRenamed, ThreadDeleted, AskOpened/Closed, TaskDelegated/StateSet
        for step in 0..600u64 {
            let r = next();
            let tid = format!("t-{}", r % 60);
            let pid = format!("p{}", (r >> 8) % 8);
            let w1 = words_pool[((r >> 16) as usize) % words_pool.len()];
            let w2 = words_pool[((r >> 24) as usize) % words_pool.len()];
            let at = 1000 + step * 10;
            match r % 11 {
                0 | 1 | 2 => {
                    // Duplicate slugs occur naturally when w1 == w2 or repeated pairs
                    st.apply(&json!({"$": "ThreadCreated", "id": tid, "project": pid, "title": format!("{w1} {w2} check"), "provider": "claude", "model": "sonnet", "at": at}));
                }
                3 => {
                    st.apply(&json!({"$": "ThreadRenamed", "id": tid, "title": format!("{w2} {w1} renamed"), "at": at}));
                }
                4 => {
                    st.apply(&json!({"$": "ThreadProjectSet", "id": tid, "project": pid, "at": at}));
                }
                5 => {
                    st.apply(&json!({"$": "ThreadDeleted", "id": tid, "at": at}));
                }
                6 => {
                    st.apply(&json!({"$": "RunSet", "thread": tid, "bot": "b0", "conv": "mail:1", "mail": "m1", "at": at}));
                }
                7 => {
                    let priv_th = format!("mailcoord-b0-{}", r % 10);
                    st.apply(&json!({"$": "ThreadCreated", "id": priv_th, "project": pid, "title": "private coord", "provider": "claude", "model": "sonnet", "at": at}));
                    st.apply(&json!({"$": "SettingSet", "key": format!("mail.private.owner.{priv_th}"), "value": "b0", "at": at}));
                }
                8 => {
                    let aid = format!("a-{}", r % 20);
                    if (r >> 32) % 2 == 0 {
                        st.apply(&json!({"$": "AskOpened", "id": aid, "thread": tid, "kind": "question", "tool": "ask", "detail": "?", "options": "", "at": at}));
                    } else {
                        st.apply(&json!({"$": "AskClosed", "id": aid, "answer": "ok", "at": at}));
                    }
                }
                9 => {
                    let kid = format!("k-{}", r % 20);
                    let child = format!("t-{}", (r >> 12) % 60);
                    if (r >> 32) % 2 == 0 {
                        st.apply(&json!({"$": "TaskDelegated", "task": kid, "parent": tid, "child": child, "depth": 1, "at": at}));
                    } else {
                        st.apply(&json!({"$": "TaskStateSet", "task": kid, "state": "done", "summary": "ok", "at": at}));
                    }
                }
                _ => {
                    st.apply(&json!({"$": "MessagePosted", "thread": tid, "msg": format!("m-{step}"), "role": "user", "text": "ping", "at": at}));
                }
            }
        }

        // 1. Verify threads_by_project has ZERO stale or leaked entries (including run_hidden & deleted threads!)
        for p in 0..8 {
            let pid = format!("p{p}");
            let expected: HashSet<&str> = st.threads.iter().filter(|(_, t)| !t.deleted && t.project == pid).map(|(i, _)| i.as_str()).collect();
            let actual: HashSet<&str> = st.pebble.project_threads(&pid).into_iter().flatten().map(String::as_str).collect();
            assert_eq!(actual, expected, "threads_by_project mismatch for {pid}");
        }

        // 2. Verify open asks, active tasks, and task child index match brute-force scan for every thread
        for id in st.threads.keys() {
            let exp_open = st.asks.values().any(|(th, open)| *open && th == id);
            assert_eq!(st.pebble.has_open_ask(id), exp_open, "has_open_ask mismatch for {id}");
            let exp_act_tasks = st.tasks.values().filter(|(p, _, term, _)| p == id && !*term).count();
            assert_eq!(st.pebble.active_task_count(id), exp_act_tasks, "active_task_count mismatch for {id}");
            let exp_child = st.tasks.values().any(|(_, c, _, _)| c == id);
            assert_eq!(st.pebble.is_task_child(id), exp_child, "is_task_child mismatch for {id}");
        }

        // 3. Verify 1-char, 2-char, and 3+-char '>' sigil queries match brute-force State scan identically!
        for q in ["", "l", "th", "usb", "lidar", "pcb", "zz"] {
            let got: Vec<String> = st.pebble.query_thread_sigil(q, "t-0", "p0", true, 6).into_iter().map(|h| h.slot.id.clone()).collect();
            let mut brute: Vec<(u32, bool, u64, String, String)> = st.threads.iter()
                .filter(|(i, t)| !t.deleted && !st.run_hidden(i) && i.as_str() != "t-0")
                .filter_map(|(i, t)| {
                    let s = slug(&t.title);
                    if s.is_empty() { return None }
                    let sc = sigil_score(&s, &t.title.to_lowercase(), q);
                    (sc > 0).then(|| (sc, t.project == "p0", t.activity, s, i.clone()))
                }).collect();
            brute.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(b.2.cmp(&a.2)).then(a.3.cmp(&b.3)).then(a.4.cmp(&b.4)));
            let exp: Vec<String> = brute.into_iter().take(6).map(|x| x.4).collect();
            assert_eq!(got, exp, "query_thread_sigil('{q}') mismatch against brute-force oracle");
        }

        // 4. Verify search_titles matches brute-force scan identically
        for ws in [vec!["lidar".to_string()], vec!["usb".to_string(), "check".to_string()], vec!["rf".to_string()]] {
            let got: Vec<String> = st.pebble.search_titles(&ws, true, 12).into_iter().map(|s| s.id.clone()).collect();
            let mut brute: Vec<(u64, String)> = st.threads.iter()
                .filter(|(i, t)| !t.deleted && !st.run_hidden(i))
                .filter(|(_, t)| { let low = t.title.to_lowercase(); ws.iter().all(|w| low.contains(w.as_str())) })
                .map(|(i, t)| (t.activity.max(t.created), i.clone()))
                .collect();
            brute.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            let exp: Vec<String> = brute.into_iter().take(12).map(|x| x.1).collect();
            assert_eq!(got, exp, "search_titles({ws:?}) mismatch against brute-force oracle");
        }
    }

}
