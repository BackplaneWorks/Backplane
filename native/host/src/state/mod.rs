//! The read model's fold in Rust: projects, threads, entry order, settings and the sequence number,
//! equal to Backplane's `M.State.replay` for the events it covers.
//! Its twin is checked by the differential oracle (test/parity/oracle): both fold the same
//! events.jsonl and must print the same canonical digest (test/parity/oracle/DIGEST.md).
//!
//! Covered: every event decoder knows counts toward `seq` (State.tick); these change state:
//! ProjectCreated/Removed, ThreadCreated/Renamed/Settled/Unsettled/Woke/Archived/Pinned/Deleted, MessagePosted,
//! ActivityLogged, TurnChanged (+ the todos bookkeeping it does to settings), PendingChanged, SessionSet,
//! WorktreeSet/Skipped/Removed, ThreadMerged, SettingSet, ThreadParentSet, ThreadForked, ProviderSet, ModesSet, UsageSet (the usage.<thread> setting). Not folded here: bots,
//! mail, tasks, asks, devices, nav, queues, TurnUsage's token totals (tok.*), deploy, routines, todos lists.
use serde_json::Value;
#[cfg(not(test))] use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// Fast non-cryptographic FNV-1a hasher for ephemeral per-frame maps/sets keyed by trusted local IDs
/// (project IDs, thread IDs, setting suffixes) — avoids SipHash-1-3 overhead across 10k-thread scans.
#[derive(Default)]
pub struct Fnv1aHasher(u64);
impl Hasher for Fnv1aHasher {
    #[inline]
    fn finish(&self) -> u64 { self.0 }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = if self.0 == 0 { 0xcbf29ce484222325 } else { self.0 };
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        self.0 = h;
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        let mut h = if self.0 == 0 { 0xcbf29ce484222325 } else { self.0 };
        h ^= i as u64;
        self.0 = h.wrapping_mul(0x100000001b3);
    }
}
pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<Fnv1aHasher>>;
pub type FastSet<K> = HashSet<K, BuildHasherDefault<Fnv1aHasher>>;

/// where a bot's own threads live
pub mod botplace;
pub mod pebble;
// the digest-skipped families (UberOp, wakes, locks, TurnUsage, deploys, todos by tools/person/agent, Reminded): the state lane's
pub mod fam;
/// a string many records hold, kept once
pub mod share;
/// a thread's status word and the sidebar's visibility rule (D11)
pub mod visible;

static NEXT_STATE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Monotonic per-instance identity for `State` so process-global presentation caches never collide across
/// stack-address reuse without needing global `settings.len()` / `threads.len()` guards.
#[derive(Copy, PartialEq, Eq, Debug)]
pub struct StateId(pub u64);

impl Default for StateId {
    fn default() -> Self {
        Self(NEXT_STATE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl Clone for StateId {
    fn clone(&self) -> Self {
        Self::default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Turn { Idle, Running, Completed, Interrupted, Failed }
impl Turn {
    pub fn word(self) -> &'static str { match self { Turn::Idle => "idle", Turn::Running => "running", Turn::Completed => "completed", Turn::Interrupted => "interrupted", Turn::Failed => "failed" } }
    fn parse(s: &str) -> Option<Turn> { Some(match s { "idle" => Turn::Idle, "running" => Turn::Running, "completed" => Turn::Completed, "interrupted" => Turn::Interrupted, "failed" => Turn::Failed, _ => return None }) }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum TaskSt { Queued, Running, Done, Failed, Cancelled }
impl TaskSt {
    pub fn terminal(self) -> bool { matches!(self, TaskSt::Done | TaskSt::Failed | TaskSt::Cancelled) }
    fn parse(s: &str) -> Option<TaskSt> { Some(match s { "queued" => TaskSt::Queued, "running" => TaskSt::Running, "done" => TaskSt::Done, "failed" => TaskSt::Failed, "cancelled" => TaskSt::Cancelled, _ => return None }) }
    /// TaskState.next: terminal states stay; a running task never goes back to queued
    fn next(cur: TaskSt, want: TaskSt) -> TaskSt { if cur.terminal() { cur } else if cur == TaskSt::Running && want == TaskSt::Queued { TaskSt::Running } else { want } }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Override { None, ForcedSettled, ForcedActive }

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Project { pub title: String, pub root: String, pub created: u64, pub removed: bool }
/// Navigation metadata only: no full bot persona, posts, room history or second world fold.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct BotNav { pub name: String, pub thread: String, pub look: u64, #[serde(default)] pub color: String, #[serde(default)] pub auto: bool, #[serde(default)] pub about: String, pub created: u64, pub talked: u64 }

/// One-line summary of a bot's persona for sidebar tooltips (first meaningful sentence, ≤80 chars).
pub fn bot_about(persona: &str) -> String {
    let lines: Vec<&str> = persona.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let raw = lines.iter().copied().find(|l| !l.starts_with('#')).or_else(|| lines.first().copied()).unwrap_or("");
    let cleaned = raw.trim_start_matches(|c| matches!(c, '#' | '-' | '*' | '>' | ' ' | '\t'));
    if cleaned.is_empty() { return String::new(); }
    let flat: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut sentence = flat.as_str();
    let bytes = flat.as_bytes();
    for (i, ch) in flat.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let next = i + ch.len_utf8();
            if next >= bytes.len() || bytes[next] == b' ' {
                sentence = &flat[..next];
                break;
            }
        }
    }
    const MAX: usize = 80;
    if sentence.chars().count() <= MAX { return sentence.to_string(); }
    let cut: String = sentence.chars().take(MAX - 1).collect();
    let trimmed = cut.rfind(' ').filter(|&i| i >= cut.len() / 2).map_or(cut.as_str(), |i| &cut[..i]).trim_end_matches(|c: char| matches!(c, ',' | ';' | ':' | '-'));
    format!("{trimmed}…")
}
/// A RoomSet's life: (ephemeral, closed). A field left out keeps what the room had (`was`), so a line from before the fields, and a change
/// that only renames or moves members (room_join, a ring, a linked machine's copy), never makes a room permanent or opens a closed one.
/// A room made again after RoomDeleted starts from (false, false).
pub fn room_life(e: &Value, was: (bool, bool)) -> (bool, bool) { (e["ephemeral"].as_bool().unwrap_or(was.0), e["closed"].as_bool().unwrap_or(was.1)) }
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct RoomNav { pub name: String, pub members: usize,
    /// a bots' exchange (bots/life.rs): in no sidebar, list, mention or count; opened by its id only
    #[serde(default)] pub ephemeral: bool, #[serde(default)] pub closed: bool,
    /// a swarm (docs/SWARM.md): its kind, project, state ("" active, paused, stopped, done), member threads, made and newest post
    #[serde(default)] pub kind: String, #[serde(default)] pub project: String, #[serde(default)] pub state: String, #[serde(default)] pub reason: String,
    #[serde(default)] pub threads: Vec<String>, #[serde(default)] pub created: u64, #[serde(default)] pub last: u64 }
impl RoomNav {
    pub fn swarm(&self) -> bool { self.kind == "swarm" }
    /// a swarm the sidebar lists (active or paused; one over leaves it, as a settled thread does)
    pub fn swarm_live(&self) -> bool { self.swarm() && self.state != "stopped" && self.state != "done" }
    /// a plain room the lists show, under `id`: no bots' exchange, swarm or direct line
    pub fn listed(&self, id: &str) -> bool { !self.ephemeral && !self.swarm() && !id.split_once('~').map_or(id, |(_, own)| own).starts_with("dm:") }
}
/// Per-thread bitfield synced with `PebbleIndex`, `queue` (`fallback:held:`), `swarm_of`, `runs`, and `snooze_until`
/// for zero-hash-lookup status & sidebar classification on the ~99.5% of idle/completed threads.
pub const PB_OPEN_ASK: u32 = 1 << 0;
pub const PB_AUTH_WAIT: u32 = 1 << 1;
pub const PB_SECRET_ASK: u32 = 1 << 2;
pub const PB_FALLBACK_HELD: u32 = 1 << 3;
pub const PB_PROVIDER_RESUME: u32 = 1 << 4;
pub const PB_CARRY_WAIT: u32 = 1 << 5;
pub const PB_SIDEBAR_CUT: u32 = 1 << 6;
pub const PB_ACTIVE_BG: u32 = 1 << 7;
pub const PB_ACTIVE_WATCH: u32 = 1 << 8;
pub const PB_ACTIVE_TASK: u32 = 1 << 9;
pub const PB_ORDER_WAIT: u32 = 1 << 10;
pub const PB_TASK_CHILD: u32 = 1 << 11;
pub const PB_SWARM_MEMBER: u32 = 1 << 12;
pub const PB_RUN: u32 = 1 << 13;
pub const PB_PAGEHOST: u32 = 1 << 14;
pub const PB_SNOOZE: u32 = 1 << 15;
pub const PB_NON_BOT_TASK_CHILD: u32 = 1 << 16;
pub const PB_LIVE_SWARM_MEMBER: u32 = 1 << 17;

pub const PB_WANTS_PERSON: u32 = PB_OPEN_ASK | PB_AUTH_WAIT | PB_SECRET_ASK;
pub const PB_LIMIT_HELD: u32 = PB_FALLBACK_HELD | PB_PROVIDER_RESUME;
pub const PB_OWNS_WORK: u32 = PB_ACTIVE_BG | PB_ACTIVE_WATCH | PB_ACTIVE_TASK | PB_ORDER_WAIT;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Thread {
    pub project: String, pub title: String, pub created: u64, pub activity: u64, pub turn: Turn, pub pending: u64,
    pub archived: bool, pub override_: Override, pub settled_at: u64, pub unsettled_at: u64, pub pinned: bool,
    /// when it was last pinned (the Pinned shelf lists unkeyed pins in the order they were pinned)
    #[serde(default)] pub pinned_at: u64,
    pub worktree_mode: bool, pub branch: String, pub worktree: String, pub provider: String, pub model: String, pub session: String, pub deleted: bool,
    /// Exact per-thread status/membership flags synced with `PebbleIndex`, `queue`, `swarm_of`, `runs`, and `snooze_until`.
    #[serde(skip)] pub pebble_bits: u32,
}
impl Thread {
    /// Thread.blank: what an event for an unknown thread finds (hidden: archived and deleted).
    pub(crate) fn blank() -> Thread {
        Thread { project: String::new(), title: String::new(), created: 0, activity: 0, turn: Turn::Idle, pending: 0, archived: true, override_: Override::None,
                 settled_at: 0, unsettled_at: 0, pinned: false, pinned_at: 0, worktree_mode: false, branch: String::new(), worktree: String::new(),
                 provider: String::new(), model: String::new(), session: String::new(), deleted: true, pebble_bits: 0 }
    }
}

/// A state's settings by key.
#[cfg(not(test))] pub type Settings = BTreeMap<String, String>;
#[cfg(test)] pub use noted::Settings;
/// The tests' settings: the same map, which can also note each key that is read. So the Settings pages are held against what the lean copy keeps
/// (present/settings.rs `every_setting_a_page_reads_is_in_the_copy_it_is_drawn_from`).
#[cfg(test)] pub mod noted {
    use std::collections::{btree_map, BTreeMap, BTreeSet};
    thread_local! { static READ: std::cell::RefCell<Option<BTreeSet<String>>> = const { std::cell::RefCell::new(None) } }
    /// A key that is read (a prefix ends in `*`): noted while `during` runs on this thread.
    pub fn note(k: &str) { READ.with(|r| if let Some(s) = r.borrow_mut().as_mut() { s.insert(k.to_string()); }) }
    pub fn during<T>(f: impl FnOnce() -> T) -> (T, BTreeSet<String>) {
        READ.with(|r| *r.borrow_mut() = Some(BTreeSet::new())); let v = f(); (v, READ.with(|r| r.borrow_mut().take()).unwrap_or_default())
    }
    #[derive(Clone, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)] #[serde(transparent)] pub struct Settings(BTreeMap<String, String>);
    impl Settings {
        pub fn get(&self, k: &str) -> Option<&String> { note(k); self.0.get(k) }
        pub fn contains_key(&self, k: &str) -> bool { note(k); self.0.contains_key(k) }
    }
    impl std::ops::Deref for Settings { type Target = BTreeMap<String, String>; fn deref(&self) -> &Self::Target { &self.0 } }
    impl std::ops::DerefMut for Settings { fn deref_mut(&mut self) -> &mut Self::Target { &mut self.0 } }
    impl<'a> IntoIterator for &'a Settings { type Item = (&'a String, &'a String); type IntoIter = btree_map::Iter<'a, String, String>; fn into_iter(self) -> Self::IntoIter { self.0.iter() } }
}

#[derive(Clone, Default, Debug, serde::Serialize, serde::Deserialize)]
pub struct State {
    pub projects: HashMap<String, Project>,
    pub threads: FastMap<String, Thread>,
    /// entry ids per thread, oldest first (State.mine is newest first)
    pub entries: HashMap<String, Vec<String>>,
    pub settings: Settings,
    pub seq: u64,
    /// AskOpened/AskClosed: ask id -> (thread, open)
    pub asks: HashMap<String, (String, bool)>,
    /// TaskDelegated/TaskStateSet: task id -> (parent thread, child thread, terminal)
    pub tasks: HashMap<String, (String, String, bool, TaskSt)>,
    /// TurnQueued and its edits: a thread's waiting messages (msg id, text), next first
    pub queue: HashMap<String, Vec<(String, String)>>,
    /// bot id -> its thread (BotSet/BotDeleted): a task delegated by a bot's thread seeds no thread.parent
    bot_threads: HashMap<String, String>,
    pub bots_nav: HashMap<String, BotNav>,
    pub rooms_nav: HashMap<String, RoomNav>,
    /// a swarm's member thread -> its room (the sidebar shows the swarm once, not its threads)
    #[serde(default)] pub swarm_of: HashMap<String, String>,
    /// PushSent/PushCleared: the badge the phones were last told (open asks and notifications not read yet). Unread offers Mark all as read while it is not 0
    #[serde(default)] pub push_badge: u64,
    /// ThreadSnoozed: the time a thread's snooze ends (Nav.until); 0 / absent: never snoozed
    pub snooze_until: HashMap<String, u64>,
    /// ModesSet: a thread's permission mode when it is not the default ("approval-required", "auto-accept-edits", "auto"); absent: full access
    pub runtime: HashMap<String, String>,
    /// ModesSet: a thread's interaction mode when it is not default ("plan"); absent: default
    #[serde(default)]
    pub interaction: HashMap<String, String>,
    /// AskOpened/AskClosed: the open asks' content, oldest first: (id, thread, kind, tool, detail, options). Bounded by the asks that are open.
    pub ask_data: Vec<(String, String, String, String, String, String)>,
    /// ThreadOrdered/ProjectOrdered: manual order keys (hex) per thread id, and per "project:<id>" for a project's place; (pinned key, active key)
    pub order_keys: HashMap<String, (String, String)>,
    /// RunSet: thread -> the bot it runs for (a mail run's thread)
    pub runs: HashMap<String, String>,
    /// entries whose own thread is the key (Switch.count: the ones filed under a sender for other threads do not count)
    own: HashMap<String, u64>,
    /// events the fold counts but does not (fully) model, by kind
    pub unmodelled: HashMap<String, u64>,
    /// what the hub-side policies read that the digest does not show (fam.rs): bounded by tasks, threads and thread pairs
    pub ext: fam::Ext,
    /// the hub-side policy copy keeps no entry ids (the digest does): set by state::host, entries stay empty
    pub lean: bool,
    /// Incremental hub index for O(1) secondary lookups (asks, tasks, bots, hot settings) and sub-ms sigil/title search.
    #[serde(skip)]
    pub pebble: pebble::PebbleIndex,
    /// Monotonic in-memory mutation counter bumped on every `apply` / `rebuild_pebble_index` for safe presentation caching.
    #[serde(skip)]
    pub rev: u64,
    /// Monotonic counter bumped only on events that can affect `view.enrich` (`home`, `presence`, `fleet`, `secondMachinePrompt`, `ViewBotsMeta`).
    #[serde(skip)]
    pub enrich_rev: u64,
    /// Tightly-scoped monotonic counter bumped only on events/settings read by `bots::api::view_meta`
    /// (`BotSet`, `BotDeleted`, `UberSet`, `UberOp`, `uber.bot`, `uber.uid`, `uber.r.*.memx:*`).
    #[serde(skip)]
    pub bots_meta_rev: u64,
    /// Fine-grained monotonic counter bumped only when project/merge topology or project/thread activity
    /// read by `merged_projects_in` / `join_full_with_merged_reg` changes.
    #[serde(skip)]
    pub join_rev: u64,
    /// Topology-only portion of `join_rev`: bumped only on `ProjectCreated`, `ProjectRemoved`,
    /// `uber.bot`, `project.{link,pick,color,icon}.*`, or unknown-project fallbacks.
    #[serde(skip)]
    pub join_topo_rev: u64,
    /// Per-project local thread-membership portion of `join_rev`: bumped on local `ThreadCreated`,
    /// `ThreadDeleted`, `ThreadProjectSet`, `ThreadMerged`, `RunSet`, and `mail.private.owner.*`.
    #[serde(skip)]
    pub proj_join_rev: FastMap<std::sync::Arc<str>, u64>,
    /// Fine-grained monotonic counter bumped only when state read by `SidebarSnap` or `InvariantEntry`
    /// (`sidebar::plan`, `sections::build_and_jump`, `rooms`, `bots`, `groupsTo`, `jump`) changes.
    #[serde(skip)]
    pub sidebar_rev: u64,
    /// Fine-grained monotonic counter bumped only when entities or settings read by `RefIndex` / `skill_scope`
    /// (`@bot`, `>thread`, `%project`, `#room`, `$skill`, `summary.*`) change.
    #[serde(skip)]
    pub ref_rev: u64,
    /// Fine-grained monotonic counter bumped only when `rooms_nav` changes (`RoomSet` / `RoomDeleted`) or a listed room's
    /// project may have (`room_project`: a member thread moved, came or went, or the projects did).
    #[serde(skip)]
    pub rooms_rev: u64,
    /// Fine-grained monotonic counter bumped when Quick Chats (`project == "chats"`) or the project list
    /// used by their "Move to project..." menus may have changed.
    #[serde(skip)]
    pub chats_rev: u64,
    /// Fine-grained monotonic counter bumped only when inputs to `present::sections::jump`
    /// (projects, threads, swarm rooms, asks, or `uber.bot`) may have changed.
    #[serde(skip)]
    pub jump_rev: u64,
    /// Fine-grained monotonic counter bumped only when inputs to `sidebar::plan`'s thread shelves,
    /// project ordering, `latest`, or display-parent tree change (immune to swarm-member turns,
    /// assistant messages, `RoomPosted`, `autosettle.*`, `liveness.*`, `summary.*`, `bg.*`, `watch.*`, etc.).
    #[serde(skip)]
    pub plan_rev: u64,
    /// Fine-grained monotonic counter bumped only when `thread.parent.*` or thread existence/project/archive
    /// state changes (so `sidebar::plan` skips rebuilding the 2,400+ entry display-parent tree on cold plan rebuilds).
    #[serde(skip)]
    pub tree_rev: u64,
    /// Monotonic counter bumped on sidebar-affecting events EXCEPT live-swarm-only churn
    /// (`RoomPosted`, live `RoomSet` metadata updates, and live-swarm-member turns/messages/asks/work).
    #[serde(skip)]
    pub non_swarm_sidebar_rev: u64,
    /// Per-project sidebar revision bumped on single-project non-swarm thread/setting mutations
    /// so `present::sections` can keep unchanged projects cached across single-project updates.
    #[serde(skip)]
    pub proj_sidebar_rev: FastMap<std::sync::Arc<str>, u64>,
    /// Bounded per-project single-thread mutation log keyed by project ID, mapping consecutive
    /// `proj_sidebar_rev` increments to the mutated thread ID so hot-project caches can patch O(1).
    #[serde(skip)]
    proj_dirty_threads: FastMap<std::sync::Arc<str>, ProjDirtyLog>,
    /// Global sidebar revision bumped on any cross-project mutation (project add/remove/rename,
    /// groups, folders, fold/pin/visit/wait/swept/attention, rooms, bots, runs, or unknown targets).
    #[serde(skip)]
    pub proj_sidebar_global_rev: u64,
    /// Monotonic counter bumped on events that can affect non-swarm fields of `present.unified.projects`
    /// (immune to live-swarm churn, assistant messages, and `sections`-only settings).
    #[serde(skip)]
    pub projects_non_swarm_rev: u64,
    /// Unique monotonic identity for this `State` instance (for process-global caches).
    #[serde(skip)]
    pub state_id: StateId,
    /// Monotonic counter bumped only on truly global usage settings/events (`tok.epoch`, `tok.recount`,
    /// `budget.*`, `limits.*`, `task.budget.*`, `uber.bot`, `mail.on`, `thread.parent.*`, structural
    /// bot/task lifecycle events, `rebuild_pebble_index`).
    #[serde(skip)]
    pub usage_global_rev: u64,
    /// Monotonic counter bumped only on `accounts.inventory` and `allowance.*` (read only for bot threads).
    #[serde(skip)]
    pub usage_acct_rev: u64,
    /// Per-thread monotonic usage counter (propagated up `pebble` parent chains on mutation).
    #[serde(skip)]
    pub usage_thread_revs: HashMap<String, u64>,
    /// Per-thread monotonic usage counter bumped on every thread-scoped usage mutation EXCEPT
    /// `turn.live.<id>` streaming updates, so `usage_and_chip` can take the O(1) in-place live
    /// patch path for both normal threads and bot threads without re-reading 14+ settings.
    #[serde(skip)]
    pub usage_nonlive_thread_revs: HashMap<String, u64>,
    /// Per-project monotonic usage counter (bumped when any thread in that project mutates `tok.*.tm.*` or changes project).
    #[serde(skip)]
    pub usage_proj_revs: HashMap<String, u64>,
    /// Monotonic counter bumped whenever `usage_global_rev` or any entry in `usage_proj_revs` changes
    /// (for lock-free `SidebarSectionsKey` invalidation when `page` is requested).
    #[serde(skip)]
    pub proj_usage_rev: u64,
    /// Monotonic counter bumped only when task-tree topology or `tok.epoch`/`tok.recount` changes
    /// (invalidates cached child-task token rollups in `present::keys`).
    #[serde(skip)]
    pub usage_kids_global_rev: u64,
    /// Per-parent monotonic counter bumped ONLY when a strict descendant mutates `tok.*t.*` / `tok.*tm.*`
    /// (independent of parent's own `turn.live.*`, `now`, or `usage_acct_rev`).
    #[serde(skip)]
    pub usage_kids_revs: HashMap<String, u64>,
    /// Fine-grained monotonic counter bumped when any setting or thread field read by
    /// `present::settings::usage` (`tok.*`, `effort.*`, `speed.*`, quota/budget guardrails,
    /// thread title/model/provider/deleted) changes.
    #[serde(skip)]
    pub settings_usage_rev: u64,
    /// Fine-grained monotonic counter bumped only when state read by `Core::tick`
    /// (`autosettle`, `told_prune`, `input_prune`) may have changed.
    #[serde(skip)]
    pub tick_rev: u64,
    /// Fine-grained monotonic counter bumped only when `told.*` settings change.
    #[serde(skip)]
    pub told_rev: u64,
    /// Fine-grained monotonic counter bumped only on events that can affect `net::registry::rows_of`.
    #[serde(skip)]
    pub registry_rev: u64,
    /// Fine-grained monotonic counter bumped only when `registry.index` or `registry.m.*` settings change.
    #[serde(skip)]
    pub registry_settings_rev: u64,
}

#[inline]
pub(crate) fn setting_affects_tick(k: &str) -> bool {
    k.starts_with("settle.")
        || k.starts_with("autosettle.")
        || k.starts_with("launch.")
        || k.starts_with("fallback.input.")
        || k.starts_with("thread.parent.")
        || k.starts_with("bg.")
        || k.starts_with("watch.")
        || k.starts_with("order.wait.")
        || k.starts_with("lock.")
        || k.starts_with("locks.")
        || k.starts_with("secret.ask.")
        || k.starts_with("wake.")
        || k.starts_with("wakes.")
        || k.starts_with("project.dormant.")
}

#[inline]
fn event_affects_tick(kind: &str) -> bool {
    !matches!(
        kind,
        "SettingSet"
            | "ProjectCreated"
            | "ProjectRemoved"
            | "ProjectOrdered"
            | "ThreadRenamed"
            | "ThreadOrdered"
            | "ThreadForked"
            | "WorktreeSet"
            | "WorktreeSkipped"
            | "WorktreeRemoved"
            | "SessionSet"
            | "ModesSet"
            | "ProviderSet"
            | "UsageSet"
            | "TurnUsage"
            | "RunSet"
            | "UberSet"
            | "RoomSet"
            | "RoomDeleted"
            | "RoomPosted"
            | "RoomRead"
            | "UberOp"
            | "Reminded"
            | "DeploySet"
            | "DeviceSet"
            | "DeviceRemoved"
            | "NavSet"
            | "RoutineSet"
            | "RoutineDeleted"
            | "TodosSet"
    )
}

#[inline]
fn setting_affects_settings_usage(k: &str) -> bool {
    k.starts_with("tok.")
        || k.starts_with("effort.")
        || k.starts_with("speed.")
        || matches!(
            k,
            "quota.stop.five_hour_pct" | "quota.stop.weekly_pct" | "task.budget.default_usd"
        )
}

fn is_bots_meta_setting(k: &str) -> bool {
    matches!(k, "uber.bot" | "uber.uid") || (k.starts_with("uber.r.") && k.contains(".memx:"))
}

fn is_enrich_setting(k: &str) -> bool {
    matches!(
        k,
        "home.at"
            | "home.moving"
            | "uber.uid"
            | "uber.bot"
            | "alwayson.boat"
            | "machine.stays_on"
            | "alwayson.other"
            | "bot.tools.gate.v1"
    ) || k.starts_with("machine.steps.hide.")
        || k.starts_with("bot.tools.")
        || (k.starts_with("uber.r.") && k.contains(".memx:"))
}

/// every event name decoder knows
const KNOWN: &[&str] = &["ProjectCreated", "ProjectRemoved", "ThreadCreated", "ThreadRenamed", "MessagePosted", "TurnChanged", "PendingChanged", "ActivityLogged",
    "ThreadSettled", "ThreadUnsettled", "ThreadArchived", "ThreadPinned", "ThreadDeleted", "WorktreeSet", "SessionSet", "ModesSet", "TaskDelegated", "TaskStateSet",
    "TaskDelivered", "SettingSet", "TurnQueued", "QueueTaken", "AskOpened", "AskClosed", "DeviceRegistered", "DeviceDropped", "ThreadSnoozed", "ThreadOrdered",
    "WorktreeSkipped", "ThreadMerged", "WorktreeRemoved", "ProjectOrdered", "QueueEdited", "QueueRemoved", "QueueMoved", "QueueTakenOne", "ThreadForked", "ProviderSet",
    "TodosSet", "UsageSet", "BotSet", "BotDeleted", "RoomSet", "RoomDeleted", "RoomPosted", "HookSet", "HookHit", "RoutineSet", "RoutineDeleted", "RoutineFired",
    "MemorySaved", "MemoryForgot", "SpaceSet", "PeerSet", "BotWoke", "SpacePageSet", "WorkSet", "UberSet", "UberOp", "ThreadLaunched", "WakeSet", "WakeDropped",
    "LockChanged", "RoutinePlan", "RoutineSlot", "RoutineDone", "Reminded", "TaskSet", "TaskDeleted", "MessageFrom", "ConvSet", "MailPosted", "MailMarked", "MailTagged",
    "RunSet", "CharterSet", "DecisionLogged", "TurnUsage", "DeployAsked", "DeployBuilt", "ThreadParentSet", "ThreadWoke", "TodosChanged", "DevicePrefs", "PushOrdered", "PushSent", "PushCleared", "ThreadProjectSet"];

/// Whether `todos.<th>` has an `in_progress` item with non-empty `form` or `text` (matching `present::home::step`),
/// kept local to `state` so standalone helper binaries and `fold_inputs` stay decoupled from `present`.
fn has_in_progress_todo(st: &State, th: &str) -> bool {
    let Some(raw) = st.settings.get(&format!("todos.{th}")).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(Value::Array(xs)) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    xs.iter().any(|x| {
        x["status"].as_str() == Some("in_progress")
            && [x["form"].as_str().unwrap_or(""), x["text"].as_str().unwrap_or("")]
                .iter()
                .any(|w| !w.trim().is_empty())
    })
}

/// Link.from: the sender in a link id "t:<from>:<n>" ("" for any other id): the second ':'-field when the first is "t" and a third follows
fn link_from(id: &str) -> &str {
    let Some(rest) = id.strip_prefix("t:") else { return "" };
    match rest.split_once(':') { Some((from, _)) => from, None => "" }
}

// as Change.decode: a missing or mistyped field reads "" / 0 (get_str / get_nat defaults), so an event still counts in seq
/// The bots' cats (bots/cat.rs, by path: the helper programs that fold state have no bots module).
#[allow(dead_code)]
#[path = "../bots/cat.rs"]
mod cat;
/// A BotSet line's look as bots/catrig.rs `of_event` reads it: the name's when `auto`, else the one stored.
fn cat_look(e: &Value) -> u64 { if cat::follows_name(e["auto"].as_bool(), e["look"].as_u64().unwrap_or(0), e["name"].as_str().unwrap_or("")) { cat::look_of(e["name"].as_str().unwrap_or("")) } else { e["look"].as_u64().unwrap_or(0) % cat::LOOKS } }
fn s<'a>(e: &'a Value, k: &str) -> Option<&'a str> { Some(e.get(k).and_then(|v| v.as_str()).unwrap_or("")) }
fn n(e: &Value, k: &str) -> Option<u64> { Some(fam::json::gnat(e, k, 0)) }

/// Setting.blank_gone: an empty value removes these keys
fn blank_gone(k: &str) -> bool {
    ["told.", "rule.", "board.", "thread.moving.", "launch.input.", "fallback.input.", "voice.e.", "voice.l.", "turn.live.", "suggest."].iter().any(|p| k.starts_with(p))
}

/// Whether a thread id (local or mirrored `<link>~<id>`) has the id shape of an internal mailroom run (`run<digit>...`, `run-...`) or private coordination lane (`mailcoord-...`).
pub fn is_mail_run_id(thread: &str) -> bool {
    let local = thread.rsplit_once('~').map_or(thread, |(_, r)| r);
    local.starts_with("mailcoord-")
        || local.strip_prefix("run").is_some_and(|rest| rest.starts_with('-') || rest.as_bytes().first().is_some_and(u8::is_ascii_digit))
}

/// Settings prefixes/keys read by `RefIndex` / `skill_scope` (`@bot`, `>thread`, `%project`, `#room`, `$skill`).
#[inline]
fn setting_affects_ref(k: &str) -> bool {
    k == "uber.bot"
        || k.starts_with("summary.")
        || k.starts_with("mail.private.owner.")
        || k.starts_with("kicad.main.")
        || k.starts_with("account.thread.")
}

/// Events that can mutate entities/fields read by `RefIndex` / `skill_scope`.
#[inline]
fn event_affects_ref(kind: &str) -> bool {
    matches!(
        kind,
        "ProjectCreated"
            | "ProjectRemoved"
            | "ThreadCreated"
            | "ThreadRenamed"
            | "ThreadProjectSet"
            | "ThreadDeleted"
            | "ThreadMerged"
            | "RunSet"
            | "BotSet"
            | "BotDeleted"
            | "RoomSet"
            | "RoomDeleted"
            | "WorktreeSet"
            | "WorktreeSkipped"
            | "WorktreeRemoved"
            | "ProviderSet"
            | "ModesSet"
    )
}

/// Settings prefixes/keys read by `merged_projects_in` / `join_full_with_merged_reg`.
#[inline]
fn setting_affects_join(k: &str) -> bool {
    k == "uber.bot"
        || k.starts_with("project.link.")
        || k.starts_with("project.pick.")
        || k.starts_with("project.color.")
        || k.starts_with("project.icon.")
        || k.starts_with("mail.private.owner.")
}

#[inline]
pub(crate) fn setting_affects_jump(k: &str) -> bool {
    if !setting_affects_sidebar(k) {
        return false;
    }
    !(k.starts_with("sidebar.visit.")
        || k.starts_with("sidebar.fold.")
        || k.starts_with("sidebar.pin.")
        || k.starts_with("sidebar.hide.")
        || k.starts_with("sidebar.group.")
        || k.starts_with("sidebar.group_name.")
        || k.starts_with("sidebar.snooze.")
        || k.starts_with("sidebar.order.")
        || k.starts_with("sidebar.section.")
        || k.starts_with("sidebar.folder.")
        || k.starts_with("sidebar.folder_of.")
        || k.starts_with("sidebar.pane.")
        || k.starts_with("sidebar.archived.")
        || k.starts_with("sidebar.quiet.")
        || k.starts_with("sidebar.wait.")
        || k.starts_with("sidebar.swept")
        || k == "sidebar.attention"
        || k == "sidebar.view"
        || k == "sidebar.tabs"
        || k.starts_with("autosettle.unread.")
        || k.starts_with("autosettle.output.")
        || k.starts_with("autosettle.read.")
        || k.starts_with("project.color.")
        || k.starts_with("project.icon.")
        || k.starts_with("project.pick.")
        || k.starts_with("project.wait.")
        || k.starts_with("project.group.")
        || k.starts_with("project.pin.")
        || k.starts_with("thread.parent.")
        || k.starts_with("thread.tree.")
        || k.starts_with("ui.")
        || k.starts_with("mouse.")
        || k.starts_with("focus.")
        || k.starts_with("home.")
        || k.starts_with("accounts.")
        || k.starts_with("room.")
        || (k.starts_with("order.") && !k.starts_with("order.wait."))
        || k.starts_with("summary.")
        || k.starts_with("bot.")
        || k.starts_with("mail."))
}

/// Conservative skip-list of high-frequency setting prefixes proven never to be read by
/// `SidebarSnap` or `InvariantEntry` (`sidebar::plan`, `sections`, `rooms`, `bots`, `merged`).
/// Any setting key NOT matching this list bumps `sidebar_rev`.
#[inline]
pub(crate) fn setting_affects_sidebar(k: &str) -> bool {
    const NON_SIDEBAR_PREFIXES: &[&str] = &[
        "turn.live.",
        "suggest.",
        "turn.last.",
        "turn.speed.",
        "turn.tier.",
        "prompt.pick.",
        "turn.models.",
        "turn.dur.",
        "usage.",
        "todos.",
        "told.",
        "board.",
        "session.",
        "seen.",
        "voice.",
        "ui.",
        "mouse.",
        "browser.",
        "accounts.",
        "account.",
        "alert.",
        "allowance.",
        "owner.",
        "triage.",
        "recall.",
        "focus.",
        "run.",
        "text.",
        "push.",
        "fallback.",
        "launch.input.",
        "registry.",
        "restart.",
        "enterprise.",
        "view.",
        "layout.",
        "wake.",
        "wakes.",
        "lock.",
        "locks.",
        "tok.",
        "rule.",
        "ckpt.",
        "bot.space.",
        "bot.recall.",
        "bot.routine.",
        "mail.done.",
        "mail.seen.",
        "viewer.",
        "kicad.",
        "fab.",
        "diff.",
        "git.",
        "preview.",
        "terminal.",
        "quota.",
        "budget.",
        "device.",
        "peer.ver.",
        "presence.",
        "ride.",
        "ridden.",
        "wait.",
        "effort.",
        "speed.",
        "autosettle.seed.",
        "title.person.",
        "ask.sel.",
        "plan.once.",
        "plan.ask.once.",
        "limit.",
        "limits.",
        "task.budget.",
        "skills.",
        "mcp.",
        "room.heard.",
        "room.claim.",
        "room.auto.",
        "room.joined.",
        "room.xused.",
        "room.xlinks.",
        "room.xout.",
        "autosettle.quiet.",
        "autosettle.audience.",
        "summary.at.",
        "turn.from.",
        "mail.private.done.",
        "mail.private.tell.",
        "mail.private.said.",
        "mail.private.handed.",
        "mail.private.note.",
        "mail.private.told.",
        "mail.private.input.",
        "mail.push.",
        "stopped.",
        "failed.",
        "stop.",
        "fail.",
        "effort:",
        "launched.",
        "probe:",
        "layout:",
        "halt.",
        "review.ro.",
        "fork.",
        "thread.config.hold.",
        "watchdog.",
        "star.nudge.",
        "notify.",
        "buy.",
        "order.quote.",
        "order.pick.",
        "bot.tools.",
        "machine.",
        "eda.project.",
        "telemetry.",
        "update.",
        "onboard.",
        "work.deadline.",
        "launch.n.",
        "autosettle.report.",
        "autosettle.delivery.",
        "work.last.",
        "ask.last.",
        "restore.ask.",
        "wt.again.",
        "far.launched.",
    ];
    !NON_SIDEBAR_PREFIXES.iter().any(|p| k.starts_with(p))
}

enum UsageSettingTarget<'a> {
    None,
    Global,
    GlobalKids,
    Acct,
    Thread(&'a str),
    ThreadLive(&'a str),
    ThreadTok(&'a str),
    ThreadTokAndProj(&'a str),
    Bot(&'a str),
}

#[inline]
fn classify_tok_subkey(sub: &str) -> UsageSettingTarget<'_> {
    if let Some(tid) = sub.strip_prefix("t.") {
        UsageSettingTarget::ThreadTok(tid)
    } else if let Some(tid) = sub.strip_prefix("tm.") {
        UsageSettingTarget::ThreadTokAndProj(tid)
    } else if let Some(tid) = sub.strip_prefix("tr.").or_else(|| sub.strip_prefix("td.")) {
        UsageSettingTarget::Thread(tid)
    } else if let Some(rest) = sub.strip_prefix("bl.").or_else(|| sub.strip_prefix("bm.")) {
        UsageSettingTarget::Bot(rest.split('|').next().unwrap_or(""))
    } else {
        UsageSettingTarget::None
    }
}

#[inline]
fn classify_usage_setting(k: &str) -> UsageSettingTarget<'_> {
    if matches!(k, "tok.epoch" | "tok.recount") {
        return UsageSettingTarget::GlobalKids;
    }
    if matches!(k, "uber.bot" | "mail.on")
        || k.starts_with("budget.")
        || k.starts_with("limits.")
        || k.starts_with("task.budget.")
        || k.starts_with("quota.stop.")
    {
        return UsageSettingTarget::Global;
    }
    if k == "accounts.inventory" || k.starts_with("allowance.") {
        return UsageSettingTarget::Acct;
    }
    if let Some(rest) = k.strip_prefix("account.thread.") {
        if let Some((tid, _)) = rest.rsplit_once('.') {
            return UsageSettingTarget::Thread(tid);
        }
    }
    if let Some(tid) = k.strip_prefix("usage.").or_else(|| k.strip_prefix("effort.")) {
        return UsageSettingTarget::Thread(tid);
    }
    if let Some(rest) = k.strip_prefix("turn.") {
        if let Some(tid) = rest.strip_prefix("live.") {
            return UsageSettingTarget::ThreadLive(tid);
        }
        if let Some(tid) = rest
            .strip_prefix("last.")
            .or_else(|| rest.strip_prefix("speed."))
            .or_else(|| rest.strip_prefix("tier."))
            .or_else(|| rest.strip_prefix("models."))
            .or_else(|| rest.strip_prefix("dur."))
        {
            return UsageSettingTarget::Thread(tid);
        }
        return UsageSettingTarget::None;
    }
    if let Some(rest) = k.strip_prefix("tok.") {
        let direct = classify_tok_subkey(rest);
        if !matches!(direct, UsageSettingTarget::None) {
            return direct;
        }
        // Epoch/recount-prefixed key: `tok.<ep><rc>.<subkey>`
        if let Some((_, after_ep)) = rest.split_once('.') {
            return classify_tok_subkey(after_ep);
        }
        return UsageSettingTarget::None;
    }
    UsageSettingTarget::None
}

#[derive(serde::Deserialize, Default)]
struct LivenessSidebarFields<'a> {
    #[serde(default)]
    stalled: bool,
    #[serde(default)]
    reason: std::borrow::Cow<'a, str>,
}

/// Extract `(stalled, reason)` from a `liveness.<tid>` JSON value without allocating a `serde_json::Value` map.
#[inline]
fn liveness_sidebar_fields(raw: &str) -> (bool, std::borrow::Cow<'_, str>) {
    if raw.is_empty() {
        return (false, std::borrow::Cow::Borrowed(""));
    }
    match serde_json::from_str::<LivenessSidebarFields<'_>>(raw) {
        Ok(f) => (f.stalled, f.reason),
        Err(_) => (false, std::borrow::Cow::Borrowed("")),
    }
}

/// Events that can mutate project/thread membership or topology read by `merged_projects_in` / `join_full_with_merged_reg`.
/// High-frequency per-thread field updates (`TurnChanged`, `MessagePosted`, `ThreadRenamed`, `ThreadPinned`,
/// `ThreadArchived`, `ThreadSettled`, `ThreadUnsettled`) do NOT invalidate `JoinKey` because `CachedMerged::hydrate`
/// reads live `title`, `activity`, `pinned`, and `archived` directly from `State::threads` and re-sorts only the
/// affected project if needed.
/// Whether `kind` + `e` can affect `merged_projects_in` / `join_full_with_merged_reg`.
/// Skips `scratch`, `chats`, and `is_mail_run_id` threads which `merged_projects_core` always excludes.
#[inline]
fn is_hidden_join_project(proj: &str) -> bool {
    proj == "scratch" || proj == "chats" || crate::state::botplace::owned(proj) || proj.ends_with("~chats") || proj.ends_with("~scratch")
}

#[inline]
fn event_affects_join_for(st: &State, kind: &str, e: &Value) -> bool {
    match kind {
        "ProjectCreated" | "ProjectRemoved" | "ThreadProjectSet" | "ThreadMerged" => true,
        "ThreadCreated" => {
            let proj = s(e, "project").unwrap_or("");
            let id = s(e, "id").unwrap_or("");
            !is_hidden_join_project(proj) && !is_mail_run_id(id)
        }
        "ThreadDeleted" => {
            let id = s(e, "id").or_else(|| s(e, "thread")).unwrap_or("");
            if is_mail_run_id(id) { return false }
            st.threads.get(id).map_or(true, |t| {
                !is_hidden_join_project(&t.project) && (t.pebble_bits & PB_RUN) == 0
            })
        }
        "RunSet" => {
            let id = s(e, "thread").or_else(|| s(e, "id")).unwrap_or("");
            if is_mail_run_id(id) { return false }
            st.threads.get(id).map_or(true, |t| !is_hidden_join_project(&t.project))
        }
        _ => false,
    }
}

/// Conservative skip-list of events proven never to mutate fields read by `SidebarSnap` or `InvariantEntry`
/// (other than via `State::set`, which bumps `sidebar_rev` on its own).
#[inline]
fn event_affects_sidebar(kind: &str) -> bool {
    !matches!(
        kind,
        "ActivityLogged"
            | "SettingSet"
            | "UsageSet"
            | "TurnUsage"
            | "TodosSet"
            | "TodosChanged"
            | "SessionSet"
            | "WorktreeSet"
            | "WorktreeSkipped"
            | "WorktreeRemoved"
            | "WorkSet"
            | "MemorySaved"
            | "MemoryForgot"
            | "MailPosted"
            | "TaskDelivered"
            | "Reminded"
            | "UberOp"
            | "WakeSet"
            | "WakeDropped"
            | "LockChanged"
            | "DeviceRegistered"
            | "DeviceDropped"
            | "DevicePrefs"
            | "PushOrdered"
            | "PushSent"
            | "PushCleared"
            | "HookSet"
            | "HookHit"
            | "RoutineSet"
            | "RoutineDeleted"
            | "RoutineFired"
            | "RoutinePlan"
            | "RoutineSlot"
            | "RoutineDone"
            | "SpaceSet"
            | "SpacePageSet"
            | "PeerSet"
            | "BotWoke"
            | "TaskSet"
            | "TaskDeleted"
            | "MessageFrom"
            | "ConvSet"
            | "MailMarked"
            | "MailTagged"
            | "CharterSet"
            | "DecisionLogged"
            | "DeployAsked"
            | "DeployBuilt"
            | "ModesSet"
            | "RecallNoted"
            | "RecallView"
            | "RecallNotedV2"
            | "RecallViewV2"
            | "MessageAttached"
            | "MessageDeleted"
            | "RoomPostDeleted"
            | "MailFile"
            | "QueueEdited"
            | "QueueMoved"
            | "ThreadForked"
            | "FocusBriefLogged"
            | "FocusCalendarBlockLogged"
            | "FocusCommitmentActed"
            | "FocusCommitmentSet"
            | "FocusDecisionActed"
            | "FocusDecisionSet"
            | "FocusOvernightLaunched"
            | "FocusPillarSaved"
            | "FocusPillarSet"
            | "ProjectStateSet"
    )
}

#[derive(Clone, Default, Debug)]
struct ProjDirtyLog {
    /// Highest `proj_sidebar_rev` at or before which mutations are not covered by `entries`.
    base_rev: u64,
    /// `(proj_sidebar_rev_after, thread_id)` entries in strictly increasing rev order (capped at 64).
    entries: Vec<(u64, std::sync::Arc<str>)>,
}

const PROJ_DIRTY_LOG_CAP: usize = 64;

impl State {
    pub fn new() -> State { State::default() }
    /// Uber.is: the uberbot of this machine
    fn uber_is(&self, bot: &str) -> bool { !bot.is_empty() && !bot.contains('~') && self.settings.get("uber.bot").map_or(false, |b| b == bot) }
    /// Private.is: a coordinator's back office is a thread of its own, never the person's chat
    pub fn private_thread(&self, thread: &str) -> bool {
        if !thread.starts_with("mailcoord-") { return false; }
        let owner = self.settings.get(&format!("mail.private.owner.{thread}")).map(|s| s.as_str()).unwrap_or("");
        !owner.is_empty() && self.uber_is(owner) && thread.starts_with(&format!("mailcoord-{owner}-"))
    }
    /// Run.is: an internal mailroom run or private coordination lane (never shown in user-facing project lists, sidebar, or search).
    /// Note: `is_mail_run_id` already covers all `mailcoord-*` ids (including `private_thread`).
    #[inline]
    pub fn run_hidden(&self, thread: &str) -> bool {
        self.run_hidden_fast(thread, !self.runs.is_empty())
    }
    /// Fast `run_hidden` with hoisted `!self.runs.is_empty()` for tight per-thread loops.
    #[inline]
    pub fn run_hidden_fast(&self, thread: &str, has_runs: bool) -> bool {
        is_mail_run_id(thread) || (has_runs && self.runs.contains_key(thread))
    }
    /// BotSet's thread: a task delegated by a bot's thread is not hidden under it (O(1) via PebbleIndex)
    pub fn bot_threads_has(&self, thread: &str) -> bool { self.pebble.is_bot_thread(thread) }
    pub fn bot_of_thread(&self, thread: &str) -> Option<String> { self.pebble.bot_of_thread(thread).map(str::to_string) }
    /// Rebuild the incremental hub index from the current state (called after checkpoint deserialization).
    pub fn rebuild_pebble_index(&mut self) {
        self.pebble = pebble::PebbleIndex::rebuild_from(self);
        self.rebuild_thread_pebble_bits();
        self.rev = self.rev.wrapping_add(1);
        self.bots_meta_rev = self.bots_meta_rev.wrapping_add(1);
        self.join_rev = self.join_rev.wrapping_add(1);
        self.join_topo_rev = self.join_topo_rev.wrapping_add(1);
        self.proj_dirty_threads.clear();
        self.sidebar_rev = self.sidebar_rev.wrapping_add(1);
        self.jump_rev = self.jump_rev.wrapping_add(1);
        self.plan_rev = self.plan_rev.wrapping_add(1);
        self.tree_rev = self.tree_rev.wrapping_add(1);
        self.non_swarm_sidebar_rev = self.non_swarm_sidebar_rev.wrapping_add(1);
        self.proj_sidebar_global_rev = self.proj_sidebar_global_rev.wrapping_add(1);
        self.projects_non_swarm_rev = self.projects_non_swarm_rev.wrapping_add(1);
        self.ref_rev = self.ref_rev.wrapping_add(1);
        self.usage_global_rev = self.usage_global_rev.wrapping_add(1);
        self.proj_usage_rev = self.proj_usage_rev.wrapping_add(1);
        self.usage_kids_global_rev = self.usage_kids_global_rev.wrapping_add(1);
        self.settings_usage_rev = self.settings_usage_rev.wrapping_add(1);
        self.tick_rev = self.tick_rev.wrapping_add(1);
        self.told_rev = self.told_rev.wrapping_add(1);
        self.registry_rev = self.registry_rev.wrapping_add(1);
        self.registry_settings_rev = self.registry_settings_rev.wrapping_add(1);
    }
    /// Populate only the minimal `PebbleIndex` fields read by `State::fold` that can affect
    /// serialized `State` fields (`bot_threads_has` -> `thread.parent.<child>` on `TaskDelegated`).
    /// Used by off-lock checkpoint advance (`state::host::refresh_state`) where `pebble` is
    /// `#[serde(skip)]` and dropped immediately after saving.
    pub fn rebuild_pebble_for_fold(&mut self) {
        self.pebble = pebble::PebbleIndex::new();
        for (bid, th) in &self.bot_threads {
            self.pebble.set_bot_thread(bid, th);
        }
        for (bid, b) in &self.bots_nav {
            self.pebble.set_bot_thread(bid, &b.thread);
        }
    }
    #[inline]
    fn set_thread_bit(&mut self, id: &str, bit: u32, on: bool) {
        if let Some(t) = self.threads.get_mut(id) {
            if on { t.pebble_bits |= bit; } else { t.pebble_bits &= !bit; }
        }
    }
    fn sync_non_bot_task_children(&mut self, parent: &str) {
        if parent.is_empty() { return; }
        let Some(kids_map) = self.pebble.task_all_children(parent) else { return; };
        let kids: Vec<String> = kids_map.keys().cloned().collect();
        for k in kids {
            let on = self.pebble.has_non_bot_task_parent(&k, self);
            self.set_thread_bit(&k, PB_NON_BOT_TASK_CHILD, on);
        }
    }
    #[inline]
    fn sync_fallback_held(&mut self, id: &str) {
        let held = !self.queue.is_empty()
            && self.queue.get(id).is_some_and(|q| q.iter().any(|(m, _)| m.starts_with("fallback:held:")));
        self.set_thread_bit(id, PB_FALLBACK_HELD, held);
    }
    /// Compute the exact `Thread::pebble_bits` for `id` from current secondary indexes (used to hydrate
    /// newly created / blank threads when settings/asks/tasks/swarms arrived before `ThreadCreated`).
    pub(crate) fn compute_pebble_bits(&self, id: &str) -> u32 {
        let mut bits = 0u32;
        if self.pebble.has_open_ask(id) { bits |= PB_OPEN_ASK; }
        if self.pebble.has_auth_wait(id) { bits |= PB_AUTH_WAIT; }
        if self.pebble.has_secret_ask(id) { bits |= PB_SECRET_ASK; }
        if !self.queue.is_empty() && self.queue.get(id).is_some_and(|q| q.iter().any(|(m, _)| m.starts_with("fallback:held:"))) { bits |= PB_FALLBACK_HELD; }
        if self.pebble.has_provider_resume(id) { bits |= PB_PROVIDER_RESUME; }
        if self.pebble.has_carry_wait(id) { bits |= PB_CARRY_WAIT; }
        if self.pebble.has_sidebar_cut(id) { bits |= PB_SIDEBAR_CUT; }
        if self.pebble.has_active_bg(id) { bits |= PB_ACTIVE_BG; }
        if self.pebble.has_active_watch(id) { bits |= PB_ACTIVE_WATCH; }
        if self.pebble.has_active_task(id) { bits |= PB_ACTIVE_TASK; }
        if self.pebble.has_order_wait(id) { bits |= PB_ORDER_WAIT; }
        if self.pebble.is_task_child(id) {
            bits |= PB_TASK_CHILD;
            if self.pebble.has_non_bot_task_parent(id, self) { bits |= PB_NON_BOT_TASK_CHILD; }
        }
        if !self.swarm_of.is_empty() {
            if let Some(room) = self.swarm_of.get(id) {
                bits |= PB_SWARM_MEMBER;
                if self.rooms_nav.get(room).is_some_and(|r| r.swarm_live()) { bits |= PB_LIVE_SWARM_MEMBER; }
            }
        }
        if !self.runs.is_empty() && self.runs.contains_key(id) { bits |= PB_RUN; }
        if self.pebble.has_pagehost(id) { bits |= PB_PAGEHOST; }
        if !self.snooze_until.is_empty() && self.snooze_until.get(id).copied().unwrap_or(0) > 0 { bits |= PB_SNOOZE; }
        bits
    }
    fn rebuild_thread_pebble_bits(&mut self) {
        for t in self.threads.values_mut() { t.pebble_bits = 0; }
        self.pebble.apply_thread_bits(&mut self.threads);
        for (id, q) in &self.queue {
            if q.iter().any(|(m, _)| m.starts_with("fallback:held:")) {
                if let Some(t) = self.threads.get_mut(id) { t.pebble_bits |= PB_FALLBACK_HELD; }
            }
        }
        for (id, room) in &self.swarm_of {
            let live = self.rooms_nav.get(room).is_some_and(|r| r.swarm_live());
            if let Some(t) = self.threads.get_mut(id) {
                t.pebble_bits |= PB_SWARM_MEMBER;
                if live { t.pebble_bits |= PB_LIVE_SWARM_MEMBER; }
            }
        }
        for id in self.runs.keys() {
            if let Some(t) = self.threads.get_mut(id) { t.pebble_bits |= PB_RUN; }
        }
        for (id, &until) in &self.snooze_until {
            if until > 0 {
                if let Some(t) = self.threads.get_mut(id) { t.pebble_bits |= PB_SNOOZE; }
            }
        }
    }
    #[inline]
    pub fn usage_thread_rev(&self, id: &str) -> u64 {
        self.usage_thread_revs.get(id).copied().unwrap_or(0)
    }
    #[inline]
    pub fn usage_nonlive_thread_rev(&self, id: &str) -> u64 {
        self.usage_nonlive_thread_revs.get(id).copied().unwrap_or(0)
    }
    #[inline]
    pub fn usage_kids_rev(&self, id: &str) -> u64 {
        self.usage_kids_revs.get(id).copied().unwrap_or(0)
    }
    #[inline]
    pub fn usage_proj_rev(&self, pid: &str) -> u64 {
        self.usage_proj_revs.get(pid).copied().unwrap_or(0)
    }
    #[inline]
    pub fn proj_join_rev(&self, pid: &str) -> u64 {
        self.proj_join_rev.get(pid).copied().unwrap_or(0)
    }
    #[inline]
    fn bump_proj_join(&mut self, pid: &str) {
        if pid.is_empty() {
            self.join_topo_rev = self.join_topo_rev.wrapping_add(1);
            return;
        }
        if let Some(v) = self.proj_join_rev.get_mut(pid) {
            *v = v.wrapping_add(1);
        } else {
            self.proj_join_rev.insert(std::sync::Arc::from(pid), 1);
        }
    }
    #[inline]
    fn bump_proj_join_for_thread(&mut self, tid: &str) {
        if let Some(t) = self.threads.get(tid) {
            if !t.project.is_empty() {
                if !is_hidden_join_project(&t.project) {
                    let pid = t.project.clone();
                    self.bump_proj_join(&pid);
                }
            } else if self.projects.contains_key("") {
                self.join_topo_rev = self.join_topo_rev.wrapping_add(1);
            }
        } else if !is_mail_run_id(tid) {
            self.join_topo_rev = self.join_topo_rev.wrapping_add(1);
        }
    }
    #[inline]
    pub fn proj_sidebar_rev(&self, pid: &str) -> u64 {
        self.proj_sidebar_rev.get(pid).copied().unwrap_or(0)
    }
    /// If every single `proj_sidebar_rev` increment for `pid` since `prev_rev` was a tracked
    /// single-thread mutation, returns the deduplicated slice of mutated thread IDs.
    /// Returns `None` if an opaque/non-thread mutation occurred or the ring window overflowed.
    pub(crate) fn proj_dirty_threads_since(&self, pid: &str, prev_rev: u64) -> Option<Vec<&str>> {
        let cur_rev = self.proj_sidebar_rev(pid);
        if cur_rev == prev_rev {
            return Some(Vec::new());
        }
        let log = self.proj_dirty_threads.get(pid)?;
        if prev_rev < log.base_rev {
            return None;
        }
        if log.entries.last().map(|(r, _)| *r) != Some(cur_rev) {
            return None;
        }
        let mut out: Vec<&str> = Vec::with_capacity(8);
        for (r, tid) in &log.entries {
            if *r > prev_rev {
                let s = tid.as_ref();
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
        Some(out)
    }
    #[inline]
    fn bump_proj_sidebar_key(&mut self, pid: &str) -> u64 {
        if let Some(v) = self.proj_sidebar_rev.get_mut(pid) {
            *v = v.wrapping_add(1);
            *v
        } else {
            self.proj_sidebar_rev.insert(std::sync::Arc::from(pid), 1);
            1
        }
    }
    #[inline]
    fn mark_proj_dirty_opaque(&mut self, pid: &str, new_rev: u64) {
        if let Some(log) = self.proj_dirty_threads.get_mut(pid) {
            log.base_rev = new_rev;
            log.entries.clear();
        } else {
            self.proj_dirty_threads.insert(
                std::sync::Arc::from(pid),
                ProjDirtyLog { base_rev: new_rev, entries: Vec::new() },
            );
        }
    }
    #[inline]
    fn record_proj_dirty_thread(&mut self, pid: &str, tid: &str, new_rev: u64) {
        let old_rev = new_rev.wrapping_sub(1);
        let log = if let Some(l) = self.proj_dirty_threads.get_mut(pid) {
            l
        } else {
            self.proj_dirty_threads
                .entry(std::sync::Arc::from(pid))
                .or_insert_with(|| ProjDirtyLog { base_rev: old_rev, entries: Vec::with_capacity(8) })
        };
        if log.entries.is_empty() && log.base_rev < old_rev {
            log.base_rev = old_rev;
        }
        if log.entries.len() >= PROJ_DIRTY_LOG_CAP {
            let cut = PROJ_DIRTY_LOG_CAP / 2;
            log.base_rev = log.entries[cut - 1].0;
            log.entries.drain(..cut);
        }
        log.entries.push((new_rev, std::sync::Arc::from(tid)));
    }
    #[inline]
    fn bump_proj_sidebar(&mut self, pid: &str) {
        if pid.is_empty() {
            self.proj_sidebar_global_rev = self.proj_sidebar_global_rev.wrapping_add(1);
            return;
        }
        let nr = self.bump_proj_sidebar_key(pid);
        self.mark_proj_dirty_opaque(pid, nr);
    }
    #[inline]
    fn bump_proj_sidebar_global(&mut self) {
        self.proj_sidebar_global_rev = self.proj_sidebar_global_rev.wrapping_add(1);
    }
    #[inline]
    fn bump_proj_sidebar_for_thread(&mut self, tid: &str) {
        self.bump_proj_sidebar_for_thread_inner(tid, false);
    }
    #[inline]
    fn bump_proj_sidebar_for_thread_opaque(&mut self, tid: &str) {
        self.bump_proj_sidebar_for_thread_inner(tid, true);
    }
    #[inline]
    fn bump_proj_sidebar_for_thread_inner(&mut self, tid: &str, opaque: bool) {
        if let Some(t) = self.threads.get(tid) {
            if !t.project.is_empty() {
                let pid = t.project.clone();
                let nr = self.bump_proj_sidebar_key(&pid);
                if opaque {
                    self.mark_proj_dirty_opaque(&pid, nr);
                } else {
                    self.record_proj_dirty_thread(&pid, tid, nr);
                }
            } else if (t.pebble_bits & PB_RUN) != 0 || is_mail_run_id(tid) {
                // Hidden run (mail/routine run) with no project: never shown in project sidebars.
            } else {
                // Non-project thread (bot conversation / scratch): bump the `""` key instead of
                // `proj_sidebar_global_rev` so all real projects' caches stay warm.
                let _ = self.bump_proj_sidebar_key("");
            }
        } else if is_mail_run_id(tid) {
            // Known hidden run id not in `threads`: never shown in project sidebars.
        } else {
            self.bump_proj_sidebar_global();
        }
    }
    fn bump_usage_proj(&mut self, pid: &str) {
        if pid.is_empty() { return; }
        self.proj_usage_rev = self.proj_usage_rev.wrapping_add(1);
        if let Some(v) = self.usage_proj_revs.get_mut(pid) {
            *v = v.wrapping_add(1);
        } else {
            self.usage_proj_revs.insert(pid.to_string(), 1);
        }
    }
    /// Bump ONLY `tid`'s own `usage_thread_revs` (for `turn.live.<id>` streaming updates).
    fn bump_usage_thread_live(&mut self, tid: &str) {
        if tid.is_empty() { return; }
        if let Some(v) = self.usage_thread_revs.get_mut(tid) {
            *v = v.wrapping_add(1);
        } else {
            self.usage_thread_revs.insert(tid.to_string(), 1);
        }
    }
    /// Bump ONLY `tid`'s own `usage_thread_revs` and `usage_nonlive_thread_revs` (O(1), no ancestor walk).
    /// Ancestors' `usage_and_chip` / `cached_kid_rollup` only read descendants' `tok.*t.*` / `tok.*tm.*`,
    /// never a descendant's `turn.live.*`, `TurnChanged`, `usage.*`, `turn.last.*`, etc.
    fn bump_usage_thread(&mut self, tid: &str) {
        if tid.is_empty() { return; }
        if let Some(v) = self.usage_thread_revs.get_mut(tid) {
            *v = v.wrapping_add(1);
        } else {
            self.usage_thread_revs.insert(tid.to_string(), 1);
        }
        if let Some(v) = self.usage_nonlive_thread_revs.get_mut(tid) {
            *v = v.wrapping_add(1);
        } else {
            self.usage_nonlive_thread_revs.insert(tid.to_string(), 1);
        }
    }
    /// Bump `usage_thread_revs` on `tid` and all ancestors, and bump `usage_kids_revs` on strict
    /// ancestors (plus `tid` itself when `include_self_kids` is true, e.g. task-tree topology change).
    fn bump_usage_ancestors(&mut self, tid: &str, include_self_kids: bool) {
        if tid.is_empty() { return; }
        self.bump_usage_thread(tid);
        if include_self_kids {
            if let Some(v) = self.usage_kids_revs.get_mut(tid) {
                *v = v.wrapping_add(1);
            } else {
                self.usage_kids_revs.insert(tid.to_string(), 1);
            }
        }
        let has_tp = self.pebble.task_parents_of(tid).is_some();
        let has_thp = self.pebble.thread_parent(tid).is_some();
        if !has_tp && !has_thp { return; }
        let mut visited: Vec<String> = Vec::with_capacity(8);
        visited.push(tid.to_string());
        let mut stack: Vec<String> = Vec::with_capacity(8);
        if let Some(tp) = self.pebble.task_parents_of(tid) {
            for p in tp.values() {
                if !p.is_empty() && !visited.iter().any(|v| v == p) {
                    visited.push(p.clone());
                    stack.push(p.clone());
                }
            }
        }
        if let Some(p) = self.pebble.thread_parent(tid) {
            if !p.is_empty() && !visited.iter().any(|v| v == p) {
                visited.push(p.to_string());
                stack.push(p.to_string());
            }
        }
        while let Some(cur) = stack.pop() {
            if let Some(v) = self.usage_thread_revs.get_mut(cur.as_str()) {
                *v = v.wrapping_add(1);
            } else {
                self.usage_thread_revs.insert(cur.clone(), 1);
            }
            if let Some(v) = self.usage_nonlive_thread_revs.get_mut(cur.as_str()) {
                *v = v.wrapping_add(1);
            } else {
                self.usage_nonlive_thread_revs.insert(cur.clone(), 1);
            }
            if let Some(v) = self.usage_kids_revs.get_mut(cur.as_str()) {
                *v = v.wrapping_add(1);
            } else {
                self.usage_kids_revs.insert(cur.clone(), 1);
            }
            if let Some(tp) = self.pebble.task_parents_of(&cur) {
                for p in tp.values() {
                    if !p.is_empty() && !visited.iter().any(|v| v == p) {
                        visited.push(p.clone());
                        stack.push(p.clone());
                    }
                }
            }
            if let Some(p) = self.pebble.thread_parent(&cur) {
                if !p.is_empty() && !visited.iter().any(|v| v == p) {
                    visited.push(p.to_string());
                    stack.push(p.to_string());
                }
            }
        }
    }
    #[inline]
    fn sync_pebble_thread(&mut self, id: &str) {
        let hidden = self.run_hidden(id);
        if let Some(t) = self.threads.get(id) {
            self.pebble.upsert_thread(id, t, hidden);
        }
    }
    #[inline]
    fn sync_autosettle_unread(&mut self, tid: &str) -> bool {
        let mut kbuf = String::with_capacity(20 + tid.len());
        kbuf.push_str("autosettle.output.");
        kbuf.push_str(tid);
        let out = match self.settings.get(kbuf.as_str()).map(String::as_str) {
            Some(o) if !o.is_empty() => o,
            _ => self.ext.sum.get(tid).map_or("", |s| s.output.as_str()),
        };
        let unread = if out.is_empty() {
            false
        } else {
            kbuf.clear();
            kbuf.push_str("autosettle.read.");
            kbuf.push_str(tid);
            self.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("") != out
        };
        self.pebble.set_autosettle_unread(tid, unread)
    }
    #[inline]
    fn sync_settle_cand(&mut self, tid: &str) {
        let cand = self
            .threads
            .get(tid)
            .is_some_and(|t| fam::autosettle::is_settle_cand(self, tid, t));
        self.pebble.set_settle_cand(tid, cand);
    }

    fn thread_mut(&mut self, id: &str) -> &mut Thread {
        if !self.threads.contains_key(id) {
            let mut t = Thread::blank();
            t.pebble_bits = self.compute_pebble_bits(id);
            self.threads.insert(id.to_string(), t);
        }
        self.threads.get_mut(id).unwrap()
    }
    /// The settings in full tree nodes. Read one key at a time and then trimmed, the nodes were half empty: a draw that reads settings touched twice the
    /// pages. The same keys and values, so nothing folded from or saved after it differs.
    pub(crate) fn pack_settings(&mut self) {
        let m: &mut std::collections::BTreeMap<String, String> = &mut self.settings;
        *m = std::mem::take(m).into_iter().collect();
    }
    /// Startup trims lean settings after replay or checkpoint restore. Keep
    /// the working sets and their thread bits consistent with those removals.
    pub(crate) fn trim_cold_run_settings(&mut self, cold_runs: &HashSet<String>) {
        if cold_runs.is_empty() { return }
        let mut unread_sync: Vec<String> = Vec::new();
        let mut settle_sync: Vec<String> = Vec::new();
        let mut secret_sync: Vec<String> = Vec::new();
        self.settings.retain(|k, _| {
            if k.starts_with("mail.private.owner.") { return true }
            let drop = k.split('.').any(|part| is_mail_run_id(part) && cold_runs.contains(part));
            if drop {
                if k.starts_with("bg.") || k.starts_with("watch.") || k.starts_with("order.wait.")
                    || k.starts_with("launch.") || k.starts_with("fallback.input.")
                    || k.starts_with("wakes.by.") || k.starts_with("thread.parent.")
                    || k.starts_with("secret.ask.")
                {
                    match self.pebble.on_setting(k, "") {
                        pebble::BitSync::One(id, bit, false) => {
                            if let Some(t) = self.threads.get_mut(id) { t.pebble_bits &= !bit; }
                        }
                        pebble::BitSync::Secret { old: Some(old_th), .. } => {
                            secret_sync.push(old_th);
                        }
                        _ => {}
                    }
                    if let Some(tid) = k.strip_prefix("thread.parent.")
                        .or_else(|| k.strip_prefix("launch.").filter(|r| !r.starts_with("input.") && !r.starts_with("n.")))
                    {
                        settle_sync.push(tid.to_string());
                    }
                } else if let Some(tid) = k.strip_prefix("autosettle.output.").or_else(|| k.strip_prefix("autosettle.read.")) {
                    unread_sync.push(tid.to_string());
                    settle_sync.push(tid.to_string());
                } else if let Some(tid) = k.strip_prefix("autosettle.seed.").or_else(|| k.strip_prefix("autosettle.audience.")) {
                    settle_sync.push(tid.to_string());
                }
            }
            !drop
        });
        for th in secret_sync {
            let on = self.pebble.has_secret_ask(&th);
            self.set_thread_bit(&th, PB_SECRET_ASK, on);
        }
        for tid in unread_sync {
            self.sync_autosettle_unread(&tid);
        }
        for tid in settle_sync {
            self.sync_settle_cand(&tid);
        }
        self.tick_rev = self.tick_rev.wrapping_add(1);
        self.told_rev = self.told_rev.wrapping_add(1);
        self.registry_rev = self.registry_rev.wrapping_add(1);
        self.registry_settings_rev = self.registry_settings_rev.wrapping_add(1);
    }
    fn set(&mut self, k: &str, v: &str) {
        if self.lean && !fam::policy::lean_keeps(k) { return }
        // A late selection update cannot recreate a closed or unknown card's state.
        if self.lean && k.strip_prefix("ask.sel.").is_some_and(|id| !self.asks.contains_key(id)) { return }
        let kept; let v = if self.lean { kept = fam::policy::lean_value(k, v); kept.as_str() } else { v };
        let liveness_tid = k.strip_prefix("liveness.");
        let mut liveness_sidebar_changed = false;
        let changed = if v.is_empty() && (blank_gone(k) || self.lean && (fam::policy::gate_presence(k) || k.starts_with("ask.sel."))) {
            if let Some(old) = self.settings.remove(k) {
                if let Some(tid) = liveness_tid {
                    if !self.run_hidden(tid) {
                        let (os, _or) = liveness_sidebar_fields(&old);
                        liveness_sidebar_changed = os;
                    }
                }
                true
            } else {
                false
            }
        } else {
            let mut old_liveness_fields: Option<(bool, String)> = None;
            let changed = match self.settings.get_mut(k) {
                Some(existing) if existing == v => false,
                Some(existing) => {
                    if liveness_tid.is_some() {
                        let (os, or) = liveness_sidebar_fields(existing);
                        old_liveness_fields = Some((os, or.into_owned()));
                    }
                    existing.clear();
                    existing.push_str(v);
                    true
                }
                None => {
                    self.settings.insert(k.to_string(), v.to_string());
                    true
                }
            };
            if changed {
                if let Some(tid) = liveness_tid {
                    if !self.run_hidden(tid) {
                        let (ns, nr) = liveness_sidebar_fields(v);
                        let (os, or) = match &old_liveness_fields {
                            Some((os, or)) => (*os, or.as_str()),
                            None => (false, ""),
                        };
                        // Sidebar/keys only read `liveness.<tid>.reason` when `stalled == true`;
                        // non-stalled reason churn on every tool call never affects SidebarSnapCache.
                        liveness_sidebar_changed = os != ns || (ns && or != nr.as_ref());
                    }
                }
            }
            changed
        };
        if !changed { return }
        if k.starts_with("told.") {
            self.told_rev = self.told_rev.wrapping_add(1);
        } else {
            let affects_tick = if let Some(tid) = k.strip_prefix("autosettle.quiet.") {
                self.pebble.has_settle_cand(tid)
            } else {
                setting_affects_tick(k)
            };
            if affects_tick {
                self.tick_rev = self.tick_rev.wrapping_add(1);
            }
        }
        let old_thread_parent = k.strip_prefix("thread.parent.").and_then(|cid| self.pebble.thread_parent(cid).map(str::to_string));
        // Snapshot pure-boolean PB_* flag state before `pebble.on_setting` so clearing an absent
        // key (e.g. `provider.resume.<tid> = ""` on TurnChanged(running)) or updating between two
        // non-empty values does not spuriously invalidate `sidebar_rev` / `jump_rev`.
        let pb_bool_change: Option<(&str, bool)> = if let Some(tid) = k.strip_prefix("provider.resume.") {
            Some((tid, self.pebble.has_provider_resume(tid) != !v.is_empty()))
        } else if let Some(tid) = k.strip_prefix("carry.wait.") {
            let affects = self.pebble.has_carry_wait(tid) != (v == "1")
                && self.threads.get(tid).is_some_and(|t| !t.deleted && t.turn == Turn::Interrupted);
            Some((tid, affects))
        } else if let Some(tid) = k.strip_prefix("sidebar.cut.") {
            let affects = self.pebble.has_sidebar_cut(tid) != !v.is_empty()
                && self.threads.get(tid).is_some_and(|t| !t.deleted && t.turn == Turn::Interrupted);
            Some((tid, affects))
        } else if let Some(tid) = k.strip_prefix("auth.wait.") {
            Some((tid, self.pebble.has_auth_wait(tid) != !v.is_empty()))
        } else if let Some(tid) = k.strip_prefix("sidebar.pagehost.") {
            Some((tid, self.pebble.has_pagehost(tid) != !v.is_empty()))
        } else {
            None
        };
        let work_tid = k.strip_prefix("bg.").or_else(|| k.strip_prefix("watch."));
        let is_watch_key = k.starts_with("watch.");
        let pre_watch_state = if is_watch_key {
            work_tid.map(|tid| (self.pebble.has_active_watch(tid), self.pebble.has_nonempty_watch(tid)))
        } else {
            None
        };
        let pre_work_swarm = work_tid.and_then(|tid| {
            let room = self.swarm_of.get(tid)?.clone();
            let live = self.rooms_nav.get(&room).is_some_and(|r| r.swarm_live());
            let mon = if live { self.swarm_monitoring_any(&room) } else { false };
            let jsig = if live { self.swarm_jump_state(&room) } else { None };
            let member_owns = self.threads.get(tid).is_some_and(|t| (t.pebble_bits & PB_OWNS_WORK) != 0);
            let member_running = self.threads.get(tid).is_some_and(|t| t.turn == Turn::Running);
            Some((room, live, mon, jsig, member_owns, member_running))
        });
        let secret_sync_threads: Option<(Option<String>, Option<String>)> = match self.pebble.on_setting(k, v) {
            pebble::BitSync::None => None,
            pebble::BitSync::One(tid, bit, on) => {
                self.set_thread_bit(tid, bit, on);
                None
            }
            pebble::BitSync::Secret { old, new } => {
                if let Some(ref old_th) = old {
                    let on = self.pebble.has_secret_ask(old_th);
                    self.set_thread_bit(old_th, PB_SECRET_ASK, on);
                }
                if let Some(ref new_th) = new {
                    let on = self.pebble.has_secret_ask(new_th);
                    self.set_thread_bit(new_th, PB_SECRET_ASK, on);
                }
                Some((old, new))
            }
        };
        let mail_private_th = k.strip_prefix("mail.private.owner.");
        let mut mail_private_already_hidden = false;
        let autosettle_tid = k.strip_prefix("autosettle.output.").or_else(|| k.strip_prefix("autosettle.read."));
        let mut autosettle_unread_changed = false;
        let summary_tid = k.strip_prefix("summary.").filter(|rest| !rest.starts_with("at."));
        let thread_parent_tid = k.strip_prefix("thread.parent.");
        if let Some(th) = mail_private_th {
            mail_private_already_hidden = is_mail_run_id(th) || (!self.runs.is_empty() && self.runs.contains_key(th));
            if !mail_private_already_hidden {
                self.sync_pebble_thread(th);
            }
        } else if let Some(tid) = autosettle_tid {
            autosettle_unread_changed = self.sync_autosettle_unread(tid);
            self.sync_settle_cand(tid);
        } else if let Some(tid) = k.strip_prefix("autosettle.seed.")
            .or_else(|| k.strip_prefix("autosettle.audience."))
            .or_else(|| thread_parent_tid)
            .or_else(|| k.strip_prefix("launch.").filter(|r| !r.starts_with("input.") && !r.starts_with("n.")))
        {
            self.sync_settle_cand(tid);
        }
        if setting_affects_join(k) && !mail_private_already_hidden {
            self.join_rev = self.join_rev.wrapping_add(1);
            if let Some(th) = mail_private_th {
                self.bump_proj_join_for_thread(th);
            } else {
                self.join_topo_rev = self.join_topo_rev.wrapping_add(1);
            }
        }
        let (bump_sidebar, work_jump_noop) = if liveness_tid.is_some() {
            (liveness_sidebar_changed, false)
        } else if let Some((tid, bit_changed)) = pb_bool_change {
            (bit_changed && !self.run_hidden(tid), false)
        } else if let Some(tid) = work_tid {
            if let Some((ref room, live, pre_mon, pre_jsig, pre_owns, member_running)) = pre_work_swarm {
                if !live {
                    (false, true)
                } else {
                    let post_mon = self.swarm_monitoring_any(room);
                    let mon_changed = pre_mon != post_mon;
                    let post_owns = self.threads.get(tid).is_some_and(|t| (t.pebble_bits & PB_OWNS_WORK) != 0);
                    let member_jump_unchanged = pre_owns == post_owns || member_running;
                    let jump_noop = member_jump_unchanged && (!mon_changed || Self::swarm_jump_unchanged(pre_jsig, self.swarm_jump_state(room), true));
                    (mon_changed, jump_noop)
                }
            } else if let Some(pre_w) = pre_watch_state {
                let post_w = (self.pebble.has_active_watch(tid), self.pebble.has_nonempty_watch(tid));
                let changed_w = pre_w != post_w && !self.run_hidden(tid);
                (changed_w, !changed_w)
            } else {
                (!self.run_hidden(tid), false)
            }
        } else if let Some(tid) = summary_tid {
            // Hidden runs (`run*`, `mailcoord-*`, `runs`), non-asking bot threads, and non-asking
            // non-swarm task children never display `summary.<tid>` in sidebar or jump (`ref_rev` still bumps).
            (!self.run_hidden(tid)
                && (self.swarm_of.contains_key(tid)
                    || !(self.pebble.is_bot_thread(tid) || self.pebble.is_task_child(tid))
                    || visible::wants_person(self, tid)), false)
        } else if let Some(child) = thread_parent_tid {
            (self.swarm_of.contains_key(child)
                || !(self.run_hidden(child) && (v.is_empty() || self.run_hidden(v))), false)
        } else if mail_private_th.is_some() {
            (!mail_private_already_hidden, false)
        } else if let Some(tid) = autosettle_tid {
            (autosettle_unread_changed
                && !self.pebble.is_bot_thread(tid)
                && !self.runs.contains_key(tid)
                && !self.run_hidden(tid)
                && !tid.starts_with("run")
                && !tid.starts_with("mailcoord-")
                && !self.swarm_of.contains_key(tid)
                && !self.pebble.is_task_child(tid)
                && self.threads.get(tid).map_or(true, |t| !t.deleted && !t.archived && t.turn != Turn::Running), false)
        } else {
            (setting_affects_sidebar(k), false)
        };
        if thread_parent_tid.is_some() {
            self.tree_rev = self.tree_rev.wrapping_add(1);
            self.plan_rev = self.plan_rev.wrapping_add(1);
        } else if mail_private_th.is_some() && !mail_private_already_hidden {
            self.plan_rev = self.plan_rev.wrapping_add(1);
        }
        if let Some(tid) = k.strip_prefix("todos.").filter(|r| !r.starts_with("base.") && !r.starts_with("visible.")) {
            if !self.swarm_of.contains_key(tid) {
                self.bump_proj_sidebar_for_thread(tid);
            }
        }
        if bump_sidebar {
            self.sidebar_rev = self.sidebar_rev.wrapping_add(1);
            let swarm_only_setting = k.starts_with("room.")
                || k.starts_with("sidebar.swarm.")
                || (work_tid.is_some() && pre_work_swarm.is_some())
                || summary_tid.is_some_and(|tid| self.swarm_of.contains_key(tid))
                || liveness_tid.is_some_and(|tid| self.swarm_of.contains_key(tid))
                || pb_bool_change.is_some_and(|(tid, _)| self.swarm_of.contains_key(tid));
            if !swarm_only_setting {
                self.non_swarm_sidebar_rev = self.non_swarm_sidebar_rev.wrapping_add(1);
                if let Some(id) = summary_tid {
                    if self.projects.contains_key(id) {
                        self.bump_proj_sidebar(id);
                    } else {
                        self.bump_proj_sidebar_for_thread(id);
                    }
                } else if let Some(tid) = k.strip_prefix("order.state.")
                    .or_else(|| k.strip_prefix("order.wait."))
                    .or_else(|| k.strip_prefix("sidebar.pagehost."))
                    .or_else(|| k.strip_prefix("sidebar.hide."))
                    .or_else(|| k.strip_prefix("thread.tree."))
                    .or_else(|| k.strip_prefix("thread.moving."))
                    .or_else(|| k.strip_prefix("sidebar.folder.of."))
                {
                    self.bump_proj_sidebar_for_thread_opaque(tid);
                } else if let Some(tid) = liveness_tid
                    .or_else(|| pb_bool_change.map(|(t, _)| t))
                    .or(work_tid)
                    .or(autosettle_tid)
                    .or(mail_private_th)
                    .or_else(|| k.strip_prefix("launch.").filter(|r| !r.starts_with("input.") && !r.starts_with("n.")))
                    .or_else(|| k.strip_prefix("todos."))
                    .or_else(|| k.strip_prefix("sidebar.looked.").filter(|r| *r != "since"))
                {
                    self.bump_proj_sidebar_for_thread(tid);
                } else if let Some((old_th, new_th)) = secret_sync_threads {
                    let mut bumped = false;
                    if let Some(ref th) = old_th {
                        self.bump_proj_sidebar_for_thread(th);
                        bumped = true;
                    }
                    if let Some(ref th) = new_th {
                        self.bump_proj_sidebar_for_thread(th);
                        bumped = true;
                    }
                    if !bumped {
                        self.bump_proj_sidebar_global();
                    }
                } else if let Some(child) = thread_parent_tid {
                    self.bump_proj_sidebar_for_thread(child);
                    if let Some(ref old_p) = old_thread_parent {
                        if !old_p.is_empty() && old_p != v {
                            self.bump_proj_sidebar_for_thread(old_p);
                        }
                    }
                    if !v.is_empty() {
                        self.bump_proj_sidebar_for_thread(v);
                    }
                } else if let Some(key) = k.strip_prefix("sidebar.fold.") {
                    // Merged keys (origin, machine/id, linked group) need not be local ids.
                    // The row cache checks the fold bit by merged key. No thread facts changed.
                    if self.projects.contains_key(key) { self.bump_proj_sidebar(key); }
                } else if let Some(pid) = k.strip_prefix("project.pick.")
                    .or_else(|| k.strip_prefix("project.icon."))
                    .or_else(|| k.strip_prefix("project.color."))
                    .or_else(|| k.strip_prefix("sidebar.visit."))
                    .or_else(|| k.strip_prefix("sidebar.pin."))
                    .or_else(|| k.strip_prefix("sidebar.wait."))
                    .or_else(|| k.strip_prefix("sidebar.archived."))
                    .or_else(|| k.strip_prefix("sidebar.group."))
                    .or_else(|| k.strip_prefix("sidebar.folder."))
                {
                    if self.projects.contains_key(pid) {
                        self.bump_proj_sidebar(pid);
                    } else {
                        self.bump_proj_sidebar_global();
                    }
                } else {
                    self.bump_proj_sidebar_global();
                }
            }
            let projects_ignored_setting = swarm_only_setting
                || k.starts_with("sidebar.visit.")
                || k.starts_with("sidebar.pin.")
                || k.starts_with("sidebar.fold.")
                || k.starts_with("sidebar.group.")
                || k.starts_with("sidebar.folder.")
                || k.starts_with("sidebar.wait.")
                || k.starts_with("sidebar.archived.")
                || k.starts_with("sidebar.hide.")
                || k.starts_with("sidebar.pagehost.")
                || k == "sidebar.swept"
                || k == "sidebar.attention"
                || k == "sidebar.view"
                || k == "sidebar.tabs"
                || k.starts_with("sidebar.pane.")
                || k.starts_with("summary.")
                || k.starts_with("todos.")
                || k.starts_with("autosettle.")
                || k.starts_with("home.")
                || k.starts_with("bot.")
                || k.starts_with("mail.");
            if !projects_ignored_setting {
                self.projects_non_swarm_rev = self.projects_non_swarm_rev.wrapping_add(1);
            }
            let jump_tid = liveness_tid.or_else(|| pb_bool_change.map(|(tid, _)| tid));
            let hidden_for_jump = jump_tid.is_some_and(|tid| {
                !self.swarm_of.contains_key(tid)
                    && (self.run_hidden(tid) || is_mail_run_id(tid) || self.pebble.is_bot_thread(tid))
            });
            if !work_jump_noop && !hidden_for_jump && setting_affects_jump(k) {
                self.jump_rev = self.jump_rev.wrapping_add(1);
            }
            // Bump `chats_rev` conservatively only when a sidebar-affecting setting can affect Quick Chats
            // (`project == "chats"` or their "Move to project..." list).
            let non_chat_setting_prefix = k.starts_with("sidebar.visit.")
                || k.starts_with("sidebar.pin.")
                || k.starts_with("sidebar.fold.")
                || k.starts_with("sidebar.group.")
                || k.starts_with("sidebar.folder.")
                || k.starts_with("sidebar.wait.")
                || k.starts_with("sidebar.archived.")
                || k.starts_with("sidebar.hide.")
                || k.starts_with("sidebar.pagehost.")
                || k.starts_with("sidebar.swarm.")
                || k == "sidebar.swept"
                || k.starts_with("project.")
                || k.starts_with("room.")
                || k.starts_with("bot.")
                || k.starts_with("home.")
                || k.starts_with("mail.")
                || k.starts_with("autosettle.")
                || k.starts_with("order.state.");
            let touches_non_chat_thread = k.rsplit_once('.').and_then(|(_, tid)| self.threads.get(tid))
                .is_some_and(|t| t.project != "chats");
            if !non_chat_setting_prefix && !touches_non_chat_thread {
                self.chats_rev = self.chats_rev.wrapping_add(1);
            }
        }
        if setting_affects_ref(k) {
            self.ref_rev = self.ref_rev.wrapping_add(1);
        }
        if setting_affects_settings_usage(k) {
            self.settings_usage_rev = self.settings_usage_rev.wrapping_add(1);
        }
        if k.starts_with("thread.parent.") {
            if let Some(old_p) = old_thread_parent.as_deref() {
                if !old_p.is_empty() && old_p != v {
                    self.bump_usage_ancestors(old_p, true);
                }
            }
            if !v.is_empty() {
                self.bump_usage_ancestors(v, true);
            }
        }
        match classify_usage_setting(k) {
            UsageSettingTarget::None => {}
            UsageSettingTarget::Global => {
                self.usage_global_rev = self.usage_global_rev.wrapping_add(1);
                self.proj_usage_rev = self.proj_usage_rev.wrapping_add(1);
            }
            UsageSettingTarget::GlobalKids => {
                self.usage_global_rev = self.usage_global_rev.wrapping_add(1);
                self.proj_usage_rev = self.proj_usage_rev.wrapping_add(1);
                self.usage_kids_global_rev = self.usage_kids_global_rev.wrapping_add(1);
            }
            UsageSettingTarget::Acct => {
                self.usage_acct_rev = self.usage_acct_rev.wrapping_add(1);
            }
            UsageSettingTarget::Thread(tid) => {
                self.bump_usage_thread(tid);
            }
            UsageSettingTarget::ThreadLive(tid) => {
                self.bump_usage_thread_live(tid);
            }
            UsageSettingTarget::ThreadTok(tid) => {
                self.bump_usage_ancestors(tid, false);
            }
            UsageSettingTarget::ThreadTokAndProj(tid) => {
                self.bump_usage_ancestors(tid, false);
                if let Some(pid) = self.threads.get(tid).map(|t| t.project.clone()) {
                    self.bump_usage_proj(&pid);
                }
            }
            UsageSettingTarget::Bot(bot) => {
                if let Some(bth) = self.pebble.bot_thread(bot).map(str::to_string).or_else(|| self.bot_threads.get(bot).cloned()) {
                    self.bump_usage_thread(&bth);
                }
            }
        }
    }
    /// A thread that left swarm `room`: a row of its own again, unless another swarm has it since.
    fn leave_swarm(&mut self, thread: &str, room: &str) {
        if self.swarm_of.get(thread).map(String::as_str) != Some(room) { return }
        self.swarm_of.remove(thread); self.set_thread_bit(thread, PB_SWARM_MEMBER | PB_LIVE_SWARM_MEMBER, false);
    }
    fn get(&self, k: &str, d: &str) -> String { self.settings.get(k).cloned().unwrap_or_else(|| d.to_string()) }
    /// Settings entries whose key starts with `prefix`, in sorted key order (O(log N + K), zero allocation).
    pub fn settings_prefix<'a, 'b>(&'a self, prefix: &'b str) -> impl Iterator<Item = (&'a String, &'a String)> + 'b
    where
        'a: 'b,
    {
        #[cfg(test)] noted::note(&format!("{prefix}*"));
        self.settings
            .range::<str, _>((std::ops::Bound::Included(prefix), std::ops::Bound::Unbounded))
            .take_while(move |(k, _)| k.starts_with(prefix))
    }

    /// Compact jump-output state for a live swarm room: `(working_or_monitoring, settled, has_need_factor)`
    /// where `has_need_factor = paused || asking || any_failed`.
    /// - When `!has_need_factor`: `need == None`, so `jump`'s `(rank, word, status, want)` depend ONLY on `(working_or_monitoring, settled)`.
    /// - When `has_need_factor` and the mutating member is neither `Failed` (before/after) nor asking:
    ///   `need` and `want` are unchanged, so `jump` depends ONLY on `settled` (and `has_need_factor`).
    fn swarm_jump_state(&self, room: &str) -> Option<(bool, bool, bool)> {
        let r = self.rooms_nav.get(room)?;
        if !r.swarm_live() {
            return None;
        }
        let mut working = false;
        let mut monitoring = false;
        let mut asking = false;
        let mut any_failed = false;
        for t in &r.threads {
            if let Some(x) = self.threads.get(t.as_str()) {
                if x.turn == Turn::Failed { any_failed = true; }
                if !asking && (x.pebble_bits & PB_WANTS_PERSON) != 0 { asking = true; }
                if x.turn == Turn::Running || (x.turn == Turn::Interrupted && (x.pebble_bits & PB_CARRY_WAIT) != 0) {
                    working = true;
                }
                if !monitoring && (x.pebble_bits & PB_OWNS_WORK) != 0 {
                    monitoring = true;
                }
            } else {
                if !asking && visible::wants_person(self, t) { asking = true; }
                if !monitoring && visible::owns_work(self, t) { monitoring = true; }
            }
        }
        let settled = if working || monitoring || asking {
            false
        } else {
            let at = self.pebble.sidebar_swarm_settled(room);
            at > 0 && at >= r.last
        };
        let has_need_factor = r.state == "paused" || asking || any_failed;
        Some((working || monitoring, settled, has_need_factor))
    }

    #[inline]
    fn swarm_jump_unchanged(pre: Option<(bool, bool, bool)>, post: Option<(bool, bool, bool)>, safe_member: bool) -> bool {
        let (Some((pre_wm, pre_set, pre_nf)), Some((post_wm, post_set, post_nf))) = (pre, post) else {
            return false;
        };
        if pre_nf != post_nf || pre_set != post_set {
            return false;
        }
        if !pre_nf {
            pre_wm == post_wm
        } else {
            safe_member
        }
    }

    fn swarm_monitoring_any(&self, room: &str) -> bool {
        let Some(r) = self.rooms_nav.get(room) else { return false };
        r.threads.iter().any(|t| match self.threads.get(t.as_str()) {
            Some(x) => (x.pebble_bits & PB_OWNS_WORK) != 0,
            None => visible::owns_work(self, t),
        })
    }

    /// Whether `tid` can appear in `sections::jump` as a `JumpKind::Thread` or `JumpKind::Chat` row.
    /// Returns `false` for hidden runs, bot threads, deleted threads, `SCRATCH`/empty/removed-project
    /// threads, archived non-asking threads, and swarm-member `CHATS` threads.
    #[inline]
    fn thread_in_jump(&self, tid: &str) -> bool {
        if tid.is_empty() || self.run_hidden(tid) || is_mail_run_id(tid) || self.pebble.is_bot_thread(tid) {
            return false;
        }
        let Some(t) = self.threads.get(tid) else { return false };
        if t.deleted {
            return false;
        }
        if t.project == "chats" || crate::state::botplace::owned(&t.project) {
            return !t.archived && (t.pebble_bits & PB_SWARM_MEMBER) == 0;
        }
        if t.project.is_empty()
            || t.project == "_scratch"
            || self.projects.get(&t.project).map_or(true, |p| p.removed)
        {
            return false;
        }
        !t.archived || (t.pebble_bits & PB_WANTS_PERSON) != 0
    }

    /// The one project a plain room belongs to, whose sidebar row lists it: the one it names, else the one all its member threads are in. None for
    /// a room of bots alone, one whose threads are of several projects or of one this hub does not know, and one of a project that is gone: those
    /// stay in the Crew list, so every room is in exactly one place.
    pub fn room_project<'a>(&'a self, r: &'a RoomNav) -> Option<&'a str> {
        let mut own = (!r.project.is_empty()).then_some(r.project.as_str());
        if own.is_none() {
            for t in &r.threads {
                let t = self.threads.get(t)?;
                if t.deleted { continue }
                if own.is_some_and(|p| p != t.project) { return None }
                own = Some(t.project.as_str());
            }
        }
        own.filter(|p| !is_hidden_join_project(p) && self.projects.get(*p).is_some_and(|x| !x.removed))
    }

    /// One event line. Returns false when decoder would refuse it (it then counts nowhere).
    pub fn apply_line(&mut self, line: &str) -> bool {
        match serde_json::from_str::<Value>(line) { Ok(v) => self.apply(&v), Err(_) => false }
    }

    pub fn apply(&mut self, e: &Value) -> bool {
        let Some(kind) = s(e, "$") else { return false };
        if !KNOWN.contains(&kind) { return false }
        // Pre-fold checks for jump_rev soundness on deletions / queue clears / swarm transitions.
        let was_swarm_room = kind == "RoomDeleted"
            && s(e, "id").is_some_and(|rid| self.rooms_nav.get(rid).is_some_and(|r| r.kind == "swarm"));
        let was_limit_held = matches!(kind, "QueueTaken" | "QueueRemoved" | "QueueTakenOne")
            && s(e, "thread").is_some_and(|tid| {
                self.threads.get(tid).is_some_and(|t| (t.pebble_bits & PB_LIMIT_HELD) != 0)
            });
        let pre_room_last = if kind == "RoomPosted" {
            s(e, "room").and_then(|rid| self.rooms_nav.get(rid).filter(|r| r.kind == "swarm").map(|r| r.last))
        } else {
            None
        };
        let pre_pending_nz = if kind == "PendingChanged" {
            s(e, "thread").map(|tid| self.threads.get(tid).is_some_and(|t| t.pending > 0))
        } else {
            None
        };
        let pre_swarm_member = if matches!(kind, "TurnChanged" | "PendingChanged") {
            s(e, "thread").and_then(|tid| {
                let room = self.swarm_of.get(tid)?.clone();
                let live = self.rooms_nav.get(&room).is_some_and(|r| r.swarm_live());
                let jsig = if live { self.swarm_jump_state(&room) } else { None };
                let (pre_failed, pre_asking) = self.threads.get(tid).map_or((false, false), |t| {
                    (t.turn == Turn::Failed, (t.pebble_bits & PB_WANTS_PERSON) != 0)
                });
                let pre_in_jump = self.thread_in_jump(tid);
                Some((room, live, jsig, pre_failed, pre_asking, pre_in_jump))
            })
        } else {
            None
        };
        let pre_non_swarm_in_jump = if kind == "TurnChanged" && pre_swarm_member.is_none() {
            s(e, "thread").map(|tid| self.thread_in_jump(tid))
        } else {
            None
        };
        let pre_turn_activity = if kind == "TurnChanged" {
            s(e, "thread").and_then(|tid| self.threads.get(tid).map(|t| t.activity))
        } else {
            None
        };
        let pre_room_swarm_threads = if matches!(kind, "RoomSet" | "RoomDeleted") {
            s(e, "id").and_then(|rid| self.rooms_nav.get(rid).filter(|r| r.swarm()).map(|r| r.threads.clone()))
        } else {
            None
        };
        let pre_room_swarm_project = if matches!(kind, "RoomSet" | "RoomDeleted") {
            s(e, "id").and_then(|rid| self.rooms_nav.get(rid).filter(|r| r.swarm()).map(|r| r.project.clone()))
        } else {
            None
        };
        let pre_room_swarm_live = if kind == "RoomSet" {
            s(e, "id").and_then(|rid| self.rooms_nav.get(rid).map(|r| (r.swarm(), r.swarm_live())))
        } else {
            None
        };
        let pre_ask_thread = if kind == "AskClosed" {
            s(e, "id").and_then(|aid| self.asks.get(aid).map(|(tid, _)| tid.clone()))
        } else {
            None
        };
        let pre_thread_project = if kind == "ThreadProjectSet" {
            s(e, "id").or_else(|| s(e, "thread")).and_then(|tid| self.threads.get(tid).map(|t| t.project.clone()))
        } else {
            None
        };
        let pre_task_threads = if kind == "TaskStateSet" {
            s(e, "task").and_then(|tk| self.tasks.get(tk).map(|(p, c, _, _)| (p.clone(), c.clone())))
        } else {
            None
        };
        // Change.decode is lenient: a missing or mistyped field takes its default and the event still counts; only an unknown `$` is dropped
        match self.fold(kind, e) {
            Some(sidebar_skip) => {
                self.seq += 1;
                self.rev = self.rev.wrapping_add(1);
                if event_affects_join_for(self, kind, e) {
                    self.join_rev = self.join_rev.wrapping_add(1);
                    match kind {
                        "ProjectCreated" | "ProjectRemoved" => {
                            self.join_topo_rev = self.join_topo_rev.wrapping_add(1);
                        }
                        "ThreadCreated" => {
                            let proj = s(e, "project").unwrap_or("");
                            if !proj.is_empty() && !is_hidden_join_project(proj) {
                                self.bump_proj_join(proj);
                            } else if proj.is_empty() {
                                self.join_topo_rev = self.join_topo_rev.wrapping_add(1);
                            }
                        }
                        "ThreadDeleted" | "ThreadMerged" => {
                            let id = s(e, "id").or_else(|| s(e, "thread")).unwrap_or("");
                            self.bump_proj_join_for_thread(id);
                        }
                        "RunSet" => {
                            let id = s(e, "thread").or_else(|| s(e, "id")).unwrap_or("");
                            self.bump_proj_join_for_thread(id);
                        }
                        "ThreadProjectSet" => {
                            let id = s(e, "id").or_else(|| s(e, "thread")).unwrap_or("");
                            if let Some(ref old_p) = pre_thread_project {
                                if !old_p.is_empty() && !is_hidden_join_project(old_p) {
                                    self.bump_proj_join(old_p);
                                }
                            }
                            self.bump_proj_join_for_thread(id);
                        }
                        _ => {
                            self.join_topo_rev = self.join_topo_rev.wrapping_add(1);
                        }
                    }
                }
                if matches!(kind, "RoomSet" | "RoomDeleted" | "ProjectCreated" | "ProjectRemoved")
                    || matches!(kind, "ThreadCreated" | "ThreadDeleted" | "ThreadProjectSet")
                        && s(e, "id").or_else(|| s(e, "thread")).is_some_and(|t| self.rooms_nav.values().any(|r| !r.swarm() && r.threads.iter().any(|x| x == t)))
                {
                    self.rooms_rev = self.rooms_rev.wrapping_add(1);
                }
                let touches_tree = match kind {
                    "ThreadParentSet" => true,
                    "ThreadCreated" | "ThreadDeleted" | "ThreadArchived" | "ThreadProjectSet" => {
                        let tid = e.get("id").and_then(Value::as_str)
                            .filter(|t| !t.is_empty())
                            .or_else(|| e.get("thread").and_then(Value::as_str))
                            .unwrap_or("");
                        tid.is_empty() || self.pebble.is_in_thread_tree(tid)
                    }
                    _ => false,
                };
                if touches_tree {
                    self.tree_rev = self.tree_rev.wrapping_add(1);
                }
                if !sidebar_skip && event_affects_sidebar(kind) {
                    self.sidebar_rev = self.sidebar_rev.wrapping_add(1);
                    let swarm_only_event = match kind {
                        "RoomPosted" => true,
                        "RoomSet" => {
                            let rid = e.get("id").and_then(Value::as_str).unwrap_or("");
                            let was_swarm = pre_room_swarm_live.is_some_and(|(s, _)| s);
                            let post_r = self.rooms_nav.get(rid);
                            let is_swarm = post_r.is_some_and(|r| r.swarm());
                            if !was_swarm && !is_swarm {
                                // Non-swarm RoomSet never affects project sidebars, plan, jump, or projects list.
                                true
                            } else {
                                post_r.is_some_and(|r| {
                                    r.swarm()
                                        && r.swarm_live()
                                        && pre_room_swarm_live == Some((true, true))
                                        && pre_room_swarm_threads.as_deref() == Some(r.threads.as_slice())
                                })
                            }
                        }
                        "RoomDeleted" => !was_swarm_room,
                        "TurnChanged" | "MessagePosted" | "PendingChanged"
                        | "AskOpened" | "AskClosed"
                        | "TurnQueued" | "QueueTaken" | "QueueRemoved" | "QueueTakenOne" => {
                            let tid = e.get("thread").and_then(Value::as_str)
                                .filter(|t| !t.is_empty())
                                .or_else(|| e.get("id").and_then(Value::as_str))
                                .unwrap_or("");
                            !tid.is_empty()
                                && self.swarm_of.contains_key(tid)
                                && self.threads.get(tid).is_some_and(|t| (t.pebble_bits & PB_LIVE_SWARM_MEMBER) != 0)
                                && self.pebble.task_all_children(tid).is_none()
                        }
                        _ => false,
                    };
                    if !swarm_only_event {
                        self.non_swarm_sidebar_rev = self.non_swarm_sidebar_rev.wrapping_add(1);
                        match kind {
                            "ThreadCreated" | "ThreadRenamed" | "ThreadArchived" | "ThreadDeleted"
                            | "ThreadSettled" | "ThreadUnsettled" | "ThreadPinned"
                            | "ThreadSnoozed" | "ThreadUnsnoozed" | "ThreadOrdered" | "ThreadParentSet"
                            | "ThreadWoke" | "ThreadLaunched" | "WorkSet" | "ThreadMerged" | "RunSet"
                            | "TurnChanged" | "MessagePosted" | "PendingChanged" | "AskOpened"
                            | "TurnQueued" | "QueueTaken" | "QueueRemoved" | "QueueTakenOne"
                            | "ProviderSet" | "ModesSet" => {
                                let tid = e.get("thread").and_then(Value::as_str)
                                    .filter(|t| !t.is_empty())
                                    .or_else(|| e.get("id").and_then(Value::as_str))
                                    .unwrap_or("");
                                if matches!(kind, "ThreadCreated" | "ThreadArchived" | "ThreadDeleted" | "ThreadOrdered" | "ThreadParentSet" | "ThreadMerged" | "RunSet" | "ThreadSnoozed" | "ThreadUnsnoozed") {
                                    self.bump_proj_sidebar_for_thread_opaque(tid);
                                } else {
                                    self.bump_proj_sidebar_for_thread(tid);
                                }
                            }
                            "RoomPosted" => {
                                // Non-swarm room posts only affect `rooms_nav` (never project thread facts/rows).
                            }
                            "AskClosed" => {
                                if let Some(ref tid) = pre_ask_thread {
                                    self.bump_proj_sidebar_for_thread(tid);
                                } else if let Some(tid) = e.get("thread").and_then(Value::as_str).filter(|t| !t.is_empty()) {
                                    self.bump_proj_sidebar_for_thread(tid);
                                } else {
                                    self.bump_proj_sidebar_global();
                                }
                            }
                            "ThreadProjectSet" => {
                                let tid = e.get("id").and_then(Value::as_str)
                                    .filter(|t| !t.is_empty())
                                    .or_else(|| e.get("thread").and_then(Value::as_str))
                                    .unwrap_or("");
                                if let Some(ref old_p) = pre_thread_project {
                                    if !old_p.is_empty() {
                                        self.bump_proj_sidebar(old_p);
                                    } else {
                                        self.bump_proj_sidebar_key("");
                                    }
                                } else {
                                    self.bump_proj_sidebar_global();
                                }
                                self.bump_proj_sidebar_for_thread_opaque(tid);
                            }
                            "TaskDelegated" => {
                                let parent = e.get("parent").and_then(Value::as_str).unwrap_or("");
                                let child = e.get("child").and_then(Value::as_str).unwrap_or("");
                                if parent.is_empty() && child.is_empty() {
                                    self.bump_proj_sidebar_global();
                                } else {
                                    if !parent.is_empty() { self.bump_proj_sidebar_for_thread(parent); }
                                    if !child.is_empty() { self.bump_proj_sidebar_for_thread_opaque(child); }
                                }
                            }
                            "TaskStateSet" => {
                                if let Some((ref parent, ref child)) = pre_task_threads {
                                    if parent.is_empty() && child.is_empty() {
                                        self.bump_proj_sidebar_global();
                                    } else {
                                        if !parent.is_empty() { self.bump_proj_sidebar_for_thread(parent); }
                                        if !child.is_empty() { self.bump_proj_sidebar_for_thread(child); }
                                    }
                                } else {
                                    self.bump_proj_sidebar_global();
                                }
                            }
                            "ProjectOrdered" => {
                                if let Some(pid) = e.get("id").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                                    self.bump_proj_sidebar(pid);
                                } else {
                                    self.bump_proj_sidebar_global();
                                }
                            }
                            "RoomSet" | "RoomDeleted" => {
                                let rid = e.get("id").and_then(Value::as_str).unwrap_or("");
                                let post_proj = self.rooms_nav.get(rid).filter(|r| r.swarm()).map(|r| r.project.clone());
                                let post_threads: Vec<String> = self.rooms_nav.get(rid)
                                    .filter(|r| r.swarm())
                                    .map(|r| r.threads.clone())
                                    .unwrap_or_default();
                                let mut bumped = false;
                                if let Some(ref p) = pre_room_swarm_project {
                                    if !p.is_empty() {
                                        self.bump_proj_sidebar(p);
                                        bumped = true;
                                    }
                                }
                                if let Some(ref p) = post_proj {
                                    if !p.is_empty() && pre_room_swarm_project.as_deref() != Some(p.as_str()) {
                                        self.bump_proj_sidebar(p);
                                        bumped = true;
                                    }
                                }
                                if let Some(ref ts) = pre_room_swarm_threads {
                                    for tid in ts {
                                        self.bump_proj_sidebar_for_thread_opaque(tid);
                                        bumped = true;
                                    }
                                }
                                for tid in &post_threads {
                                    self.bump_proj_sidebar_for_thread_opaque(tid);
                                    bumped = true;
                                }
                                if !bumped {
                                    self.bump_proj_sidebar_key("");
                                }
                            }
                            _ => {
                                self.bump_proj_sidebar_global();
                            }
                        }
                        let is_non_user_msg = kind == "MessagePosted"
                            && e.get("role").and_then(Value::as_str) != Some("user");
                        if !is_non_user_msg {
                            self.projects_non_swarm_rev = self.projects_non_swarm_rev.wrapping_add(1);
                        }
                    }
                    let touches_plan = match kind {
                        "RoomPosted"
                        | "AskOpened" | "AskClosed" | "PendingChanged"
                        | "TurnQueued" | "QueueTaken" | "QueueRemoved" | "QueueTakenOne"
                        | "ProviderSet" | "UberSet" | "ThreadRenamed" => false,
                        "RoomSet" => {
                            let rid = e.get("id").and_then(Value::as_str).unwrap_or("");
                            let post = self.rooms_nav.get(rid).filter(|r| r.swarm()).map(|r| r.threads.as_slice());
                            let pre = pre_room_swarm_threads.as_deref();
                            pre != post
                        }
                        "RoomDeleted" => pre_room_swarm_threads.as_ref().is_some_and(|v| !v.is_empty()),
                        "MessagePosted" => {
                            if e.get("role").and_then(Value::as_str) != Some("user") {
                                false
                            } else {
                                let tid = e.get("thread").and_then(Value::as_str)
                                    .filter(|t| !t.is_empty())
                                    .or_else(|| e.get("id").and_then(Value::as_str))
                                    .unwrap_or("");
                                !tid.is_empty()
                                    && !self.swarm_of.contains_key(tid)
                                    && !self.run_hidden(tid)
                                    && !is_mail_run_id(tid)
                                    && self.threads.get(tid).map_or(true, |t| !t.project.is_empty() && t.project != "scratch" && t.project != "chats")
                            }
                        }
                        "TurnChanged" => {
                            let tid = e.get("thread").and_then(Value::as_str).unwrap_or("");
                            let act_changed = self.threads.get(tid).map(|t| t.activity) != pre_turn_activity;
                            act_changed
                                && !tid.is_empty()
                                && !self.swarm_of.contains_key(tid)
                                && !self.run_hidden(tid)
                                && !is_mail_run_id(tid)
                                && self.threads.get(tid).map_or(true, |t| !t.project.is_empty() && t.project != "scratch" && t.project != "chats")
                        }
                        _ => true,
                    };
                    if touches_plan {
                        self.plan_rev = self.plan_rev.wrapping_add(1);
                    }
                    let touches_jump = match kind {
                        "BotSet" | "BotDeleted"
                        | "ProviderSet"
                        | "ThreadOrdered" | "ProjectOrdered"
                        | "ThreadSnoozed" | "ThreadUnsnoozed"
                        | "ThreadParentSet" => false,
                        "TurnQueued" => e.get("msg").and_then(Value::as_str).is_some_and(|m| m.starts_with("fallback:held:")),
                        "QueueTaken" | "QueueRemoved" | "QueueTakenOne" => was_limit_held,
                        "RoomSet" => {
                            let rid = e.get("id").and_then(Value::as_str).unwrap_or("");
                            e.get("kind").and_then(Value::as_str) == Some("swarm")
                                || self.rooms_nav.get(rid).is_some_and(|r| r.kind == "swarm")
                        }
                        "RoomPosted" => {
                            let rid = e.get("room").and_then(Value::as_str).unwrap_or("");
                            let post_last = self.rooms_nav.get(rid).filter(|r| r.kind == "swarm").map(|r| r.last);
                            post_last.is_some() && post_last != pre_room_last
                        }
                        "RoomDeleted" => was_swarm_room,
                        "MessagePosted" => {
                            // `sections::jump` never reads `ext.sum` (reply/summary) or `autosettle.unread`;
                            // only `role == "user"` updates `t.activity` / `t.unsettled_at`.
                            if e.get("role").and_then(Value::as_str) != Some("user") {
                                false
                            } else {
                                let tid = e.get("thread").and_then(Value::as_str)
                                    .filter(|t| !t.is_empty())
                                    .or_else(|| e.get("id").and_then(Value::as_str))
                                    .unwrap_or("");
                                tid.is_empty()
                                    || self.swarm_of.contains_key(tid)
                                    || !(self.run_hidden(tid) || is_mail_run_id(tid) || self.pebble.is_bot_thread(tid))
                            }
                        }
                        "PendingChanged" => {
                            let tid = e.get("thread").and_then(Value::as_str).unwrap_or("");
                            let post_nz = self.threads.get(tid).is_some_and(|t| t.pending > 0);
                            if pre_pending_nz == Some(post_nz) {
                                false
                            } else if let Some((ref room, live, pre_jsig, _, _, pre_in_jump)) = pre_swarm_member {
                                if pre_in_jump || self.thread_in_jump(tid) {
                                    true
                                } else if !live {
                                    false
                                } else {
                                    !Self::swarm_jump_unchanged(pre_jsig, self.swarm_jump_state(room), false)
                                }
                            } else {
                                tid.is_empty() || self.thread_in_jump(tid)
                            }
                        }
                        "TurnChanged" => {
                            let tid = e.get("thread").and_then(Value::as_str).unwrap_or("");
                            if let Some((ref room, live, pre_jsig, pre_failed, pre_asking, pre_in_jump)) = pre_swarm_member {
                                if pre_in_jump || self.thread_in_jump(tid) {
                                    true
                                } else if !live {
                                    false
                                } else {
                                    let (post_failed, post_asking) = self.threads.get(tid).map_or((false, false), |t| {
                                        (t.turn == Turn::Failed, (t.pebble_bits & PB_WANTS_PERSON) != 0)
                                    });
                                    let safe_member = !pre_failed && !post_failed && !pre_asking && !post_asking;
                                    !Self::swarm_jump_unchanged(pre_jsig, self.swarm_jump_state(room), safe_member)
                                }
                            } else if pre_non_swarm_in_jump == Some(false) && !self.thread_in_jump(tid) {
                                false
                            } else {
                                tid.is_empty()
                                    || !(self.run_hidden(tid) || is_mail_run_id(tid) || self.pebble.is_bot_thread(tid))
                            }
                        }
                        "AskOpened"
                        | "ThreadRenamed" | "ThreadSettled" | "ThreadUnsettled" | "ThreadWoke"
                        | "ThreadPinned" | "ThreadArchived" | "ThreadDeleted" => {
                            let tid = e.get("thread").and_then(Value::as_str)
                                .filter(|t| !t.is_empty())
                                .or_else(|| e.get("id").and_then(Value::as_str))
                                .unwrap_or("");
                            tid.is_empty()
                                || self.swarm_of.contains_key(tid)
                                || !(self.run_hidden(tid) || is_mail_run_id(tid) || self.pebble.is_bot_thread(tid))
                        }
                        _ => true,
                    };
                    if touches_jump {
                        self.jump_rev = self.jump_rev.wrapping_add(1);
                    }
                    let touches_chat = match kind {
                        "ProjectCreated" | "ProjectRemoved" | "ThreadProjectSet" => true,
                        "UberSet" | "BotSet" | "BotDeleted" | "RoomPosted" => false,
                        "RoomSet" => {
                            let rid = e.get("id").and_then(Value::as_str).unwrap_or("");
                            e.get("kind").and_then(Value::as_str) == Some("swarm")
                                || self.rooms_nav.get(rid).is_some_and(|r| r.kind == "swarm")
                        }
                        "RoomDeleted" => was_swarm_room,
                        "AskOpened" => {
                            let tid = e.get("thread").and_then(Value::as_str).unwrap_or("");
                            tid.is_empty() || self.threads.get(tid).map_or(true, |t| t.project == "chats")
                        }
                        "AskClosed" => true,
                        "TaskDelegated" => {
                            let p = s(e, "parent").unwrap_or("");
                            let c = s(e, "child").unwrap_or("");
                            self.threads.get(p).map_or(true, |t| t.project == "chats")
                                || self.threads.get(c).map_or(true, |t| t.project == "chats")
                        }
                        "TaskStateSet" => {
                            let task = s(e, "task").unwrap_or("");
                            self.tasks.get(task).map_or(true, |(p, c, _, _)| {
                                (!p.is_empty() && self.threads.get(p).map_or(true, |t| t.project == "chats"))
                                    || (!c.is_empty() && self.threads.get(c).map_or(true, |t| t.project == "chats"))
                            })
                        }
                        _ => {
                            let tid = s(e, "thread").or_else(|| s(e, "id")).unwrap_or("");
                            tid.is_empty() || self.threads.get(tid).map_or(true, |t| t.project == "chats")
                        }
                    };
                    if touches_chat {
                        self.chats_rev = self.chats_rev.wrapping_add(1);
                    }
                }
                if event_affects_ref(kind) {
                    self.ref_rev = self.ref_rev.wrapping_add(1);
                }
                if event_affects_tick(kind) {
                    self.tick_rev = self.tick_rev.wrapping_add(1);
                }
                if matches!(
                    kind,
                    "ProjectCreated"
                        | "ProjectRemoved"
                        | "ThreadCreated"
                        | "ThreadRenamed"
                        | "ThreadProjectSet"
                        | "ThreadArchived"
                        | "ThreadDeleted"
                        | "ThreadPinned"
                        | "ThreadSettled"
                        | "ThreadUnsettled"
                        | "ThreadWoke"
                        | "ThreadMerged"
                        | "RunSet"
                        | "AskOpened"
                        | "AskClosed"
                ) {
                    self.registry_rev = self.registry_rev.wrapping_add(1);
                }
                if matches!(
                    kind,
                    "TurnUsage" | "ThreadCreated" | "ThreadRenamed" | "ThreadDeleted" | "ProviderSet"
                ) {
                    self.settings_usage_rev = self.settings_usage_rev.wrapping_add(1);
                }
                match kind {
                    "TurnUsage" => {
                        if let Some(th) = s(e, "thread") {
                            self.bump_usage_ancestors(th, false);
                        }
                    }
                    "TurnChanged" | "TurnQueued" | "QueueTaken" | "QueueEdited"
                    | "QueueRemoved" | "QueueTakenOne" | "QueueMoved" => {
                        if let Some(th) = s(e, "thread") {
                            self.bump_usage_thread(th);
                        }
                    }
                    "SessionSet" | "ModesSet" | "ProviderSet" | "ThreadDeleted" => {
                        if let Some(id) = s(e, "id") {
                            self.bump_usage_thread(id);
                        }
                    }
                    "ThreadCreated" => {
                        if let Some(id) = s(e, "id") {
                            if let Some(p) = self.pebble.thread_parent(id).map(str::to_string) {
                                self.bump_usage_ancestors(&p, true);
                            }
                        }
                    }
                    "MemorySaved" | "MemoryForgot" => {
                        if let Some(bot) = s(e, "bot") {
                            if let Some(bth) = self.pebble.bot_thread(bot).map(str::to_string).or_else(|| self.bot_threads.get(bot).cloned()) {
                                self.bump_usage_thread(&bth);
                            }
                        }
                    }
                    "BotSet" | "BotDeleted" | "UberSet" => {
                        self.usage_global_rev = self.usage_global_rev.wrapping_add(1);
                        self.proj_usage_rev = self.proj_usage_rev.wrapping_add(1);
                    }
                    _ => {}
                }
                true
            }
            None => false,
        }
    }

    fn fold(&mut self, kind: &str, e: &Value) -> Option<bool> {
        let mut sidebar_skip = false;
        match kind {
            "ProjectCreated" => { let id = s(e, "id")?; let proj = Project { title: s(e, "title")?.into(), root: s(e, "root")?.into(), created: n(e, "at")?, removed: false }; self.pebble.upsert_project(id, &proj); self.projects.insert(id.into(), proj); }
            "ProjectRemoved" => { let id = s(e, "id")?; let p = self.projects.entry(id.into()).or_insert(Project { title: String::new(), root: String::new(), created: 0, removed: true }); p.removed = true; self.pebble.remove_project(id); }
            "ThreadCreated" => {
                let id = s(e, "id")?; let at = n(e, "at")?;
                let mode = s(e, "env")?;
                if self.run_hidden(id) && !self.pebble.is_bot_thread(id) && !self.swarm_of.contains_key(id) {
                    sidebar_skip = true;
                }
                let pebble_bits = self.compute_pebble_bits(id);
                self.threads.insert(id.into(), Thread { project: s(e, "project")?.into(), title: s(e, "title")?.into(), created: at, activity: at, turn: Turn::Idle, pending: 0,
                    archived: false, override_: Override::None, settled_at: 0, unsettled_at: 0, pinned: false, pinned_at: 0, worktree_mode: mode == "worktree",
                    branch: s(e, "branch")?.into(), worktree: s(e, "worktree")?.into(), provider: s(e, "provider")?.into(), model: s(e, "model")?.into(), session: String::new(), deleted: false, pebble_bits });
                self.pebble.sync_busy_turn(id, false);
                if self.pebble.task_all_children(id).is_some() { self.sync_non_bot_task_children(id); }
                self.sync_pebble_thread(id);
                self.sync_settle_cand(id);
            }
            "ThreadRenamed" => {
                let id = s(e, "id")?; let t = s(e, "title")?.to_string();
                if self.run_hidden(id) && !self.pebble.is_bot_thread(id) && !self.swarm_of.contains_key(id) {
                    sidebar_skip = true;
                }
                self.thread_mut(id).title = t; self.sync_pebble_thread(id);
            }
            "ThreadProjectSet" => {
                let id = s(e, "id")?; let p = s(e, "project")?.to_string();
                let old_p = self.threads.get(id).map(|t| t.project.clone()).unwrap_or_default();
                let t = self.thread_mut(id);
                t.project = p.clone(); t.worktree_mode = false; t.branch.clear(); t.worktree.clear();
                self.sync_pebble_thread(id);
                if old_p != p {
                    self.bump_usage_proj(&old_p);
                    self.bump_usage_proj(&p);
                }
            }
            "MessagePosted" => {
                let th = s(e, "thread")?; let id = s(e, "msg")?; let role = s(e, "role")?; let at = n(e, "at")?; let text = s(e, "text")?;
                if role != "assistant" { self.settings.remove(&format!("suggest.{th}")); } // a message is on its way: the prompt predicted before it is old
                let from = link_from(id);
                let from_ok = from.is_empty() || from == th || self.run_hidden(from);
                let th_deleted = self.threads.get(th).is_some_and(|t| t.deleted);
                let ended_swarm_member = self.threads.get(th).is_some_and(|t| (t.pebble_bits & PB_SWARM_MEMBER) != 0 && (t.pebble_bits & PB_LIVE_SWARM_MEMBER) == 0);
                let bot_assistant_noop = role != "user"
                    && self.pebble.is_bot_thread(th)
                    && !self.swarm_of.contains_key(th)
                    && !visible::wants_person(self, th);
                if role == "system" || ((self.run_hidden(th) || th_deleted || ended_swarm_member || bot_assistant_noop) && from_ok) {
                    sidebar_skip = true;
                }
                let check_assistant_skip = !sidebar_skip && role == "assistant" && from_ok;
                let (before_unread, is_live_swarm, is_running, before_skip_eligible, before_reply_preview) = if check_assistant_skip {
                    let th_info = self.threads.get(th).map(|t| (t.turn, t.activity, t.pebble_bits));
                    let live_sw = th_info.is_some_and(|(_, _, bits)| (bits & PB_LIVE_SWARM_MEMBER) != 0);
                    let running = th_info.is_some_and(|(turn, _, _)| turn == Turn::Running);
                    if (live_sw || running) && !visible::wants_person(self, th) {
                        let bu = self.pebble.is_autosettle_unread(th);
                        let eligible = if live_sw {
                            let (my_run, my_act) = th_info.map_or((false, 0), |(tr, act, _)| (tr == Turn::Running, act));
                            (my_run && has_in_progress_todo(self, th))
                                || (!my_run && self.pebble.summary(th).is_some_and(|s| !s.trim().is_empty()))
                                || self.swarm_of.get(th)
                                    .and_then(|room| self.rooms_nav.get(room))
                                    .is_some_and(|nav| {
                                        nav.threads.iter().any(|mid| {
                                            if mid == th { return false; }
                                            let Some(mt) = self.threads.get(mid) else { return false; };
                                            let m_run = mt.turn == Turn::Running;
                                            (m_run, mt.activity) > (my_run, my_act)
                                                && ((m_run && has_in_progress_todo(self, mid))
                                                    || self.pebble.summary(mid).is_some_and(|x| !x.trim().is_empty())
                                                    || self.ext.sum.get(mid).is_some_and(|x| !x.reply_line.trim().is_empty() || !x.last_reply.trim().is_empty()))
                                        })
                                    })
                        } else {
                            has_in_progress_todo(self, th)
                        };
                        // For a running non-swarm thread without an in-progress todo, `home::enrich_sections`
                        // only reads `detail(st, id, "running")` (not `refs`/`next`/`checks`), which depends
                        // solely on `(reply_line, first_line(last_reply))`. For a live swarm member without an
                        // in-progress todo (when running) or summary (when done), `swarm_detail` likewise depends
                        // solely on `(reply_line, first_line(last_reply))`.
                        let preview = if !eligible && (live_sw || running) {
                            Some(self.ext.sum.get(th).map(|x| {
                                if x.reply_line.trim().is_empty() {
                                    x.last_reply.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string()
                                } else {
                                    x.reply_line.clone()
                                }
                            }).unwrap_or_default())
                        } else {
                            None
                        };
                        (bu, live_sw, running, eligible, preview)
                    } else {
                        (false, false, false, false, None)
                    }
                } else {
                    (false, false, false, false, None)
                };
                if role == "user" {
                    let t = self.thread_mut(th);
                    let prev_act = t.activity;
                    let prev_unsettled = t.unsettled_at;
                    t.activity = at; t.unsettled_at = at;
                    if !self.run_hidden(th) && (prev_act != at || prev_unsettled != at) {
                        self.registry_rev = self.registry_rev.wrapping_add(1);
                    }
                    self.sync_pebble_thread(th);
                }
                self.post(th, id); fam::on_post(self, th, id, at, Some((role, text)));
                if role == "assistant" {
                    self.sync_autosettle_unread(th);
                    if check_assistant_skip
                        && (is_live_swarm || is_running)
                        && before_unread == self.pebble.is_autosettle_unread(th)
                    {
                        if before_skip_eligible {
                            sidebar_skip = true;
                        } else if let Some(ref prev_line) = before_reply_preview {
                            let after_line = self.ext.sum.get(th).map(|x| {
                                if x.reply_line.trim().is_empty() {
                                    x.last_reply.lines().find(|l| !l.trim().is_empty()).unwrap_or("")
                                } else {
                                    x.reply_line.as_str()
                                }
                            }).unwrap_or("");
                            if after_line == prev_line.as_str() {
                                sidebar_skip = true;
                            }
                        }
                    }
                }
                self.sync_settle_cand(th);
            }
            "TurnChanged" => {
                let th = s(e, "thread")?; let st = Turn::parse(s(e, "state")?).unwrap_or(Turn::Idle); let at = n(e, "at")?;
                let th_deleted = self.threads.get(th).is_some_and(|t| t.deleted);
                let ended_swarm_member = self.threads.get(th).is_some_and(|t| (t.pebble_bits & PB_SWARM_MEMBER) != 0 && (t.pebble_bits & PB_LIVE_SWARM_MEMBER) == 0);
                let hidden = self.run_hidden(th) || th_deleted || ended_swarm_member;
                let prev = self.threads.get(th).map(|t| (t.turn, t.activity));
                self.todos_turn(st, th, at);
                self.settings.remove(&format!("turn.live.{th}")); // a turn's running numbers are its own: one that began or ended has none yet
                self.settings.remove(&format!("suggest.{th}")); // and so is the next prompt its agent predicted (present/suggest.rs)
                if st == Turn::Running && at > 0 { self.ext.turn_start.insert(th.into(), at); }
                let plan_removed = st != Turn::Running && self.settings.remove(&format!("plan.executing.{th}")).is_some();
                let t = self.thread_mut(th); t.activity = t.activity.max(at); t.turn = st;
                let busy = crate::shelf::busy(t.turn, t.pending);
                let noop = !plan_removed && matches!(prev, Some((pt, pa)) if pt == st && at <= pa);
                if hidden || noop { sidebar_skip = true; }
                if !self.run_hidden(th) && !matches!(prev, Some((pt, pa)) if pt == st && at <= pa) {
                    self.registry_rev = self.registry_rev.wrapping_add(1);
                }
                self.pebble.sync_busy_turn(th, busy);
                self.sync_pebble_thread(th);
                self.sync_settle_cand(th);
            }
            "PendingChanged" => {
                let th = s(e, "thread")?; let c = n(e, "count")?;
                let prev = self.threads.get(th).map(|t| t.pending);
                if self.run_hidden(th) || prev == Some(c) { sidebar_skip = true; }
                else { self.registry_rev = self.registry_rev.wrapping_add(1); }
                let t = self.thread_mut(th);
                t.pending = c;
                let busy = crate::shelf::busy(t.turn, t.pending);
                self.pebble.on_pending(th, c);
                self.pebble.sync_busy_turn(th, busy);
                self.sync_settle_cand(th);
            }
            "ActivityLogged" => { let th = s(e, "thread")?; let id = s(e, "act")?; s(e, "tone")?; s(e, "kind")?; s(e, "summary")?; let at = n(e, "at")?; self.post(th, id); fam::on_post(self, th, id, at, None); }
            "ThreadSettled" => {
                let id = s(e, "id")?; let manual = fam::json::gbool(e, "manual", false); let at = n(e, "at")?;
                if self.run_hidden(id) && !self.pebble.is_bot_thread(id) && !self.swarm_of.contains_key(id) { sidebar_skip = true; }
                let t = self.thread_mut(id); if manual { t.override_ = Override::ForcedSettled } t.settled_at = at; t.pinned = false;
                if self.lean { if let Some(sum) = self.ext.sum.get_mut(id) { sum.last_user = Default::default(); sum.last_reply = Default::default(); sum.recent_msgs = Default::default(); } }
                self.sync_pebble_thread(id);
                self.sync_settle_cand(id);
            }
            "ThreadUnsettled" => {
                let id = s(e, "id")?; let at = n(e, "at")?;
                if self.run_hidden(id) && !self.pebble.is_bot_thread(id) && !self.swarm_of.contains_key(id) { sidebar_skip = true; }
                let t = self.thread_mut(id); t.activity = t.activity.max(at); t.override_ = Override::ForcedActive; t.unsettled_at = t.settled_at.max(at);
                self.sync_pebble_thread(id);
                self.sync_settle_cand(id);
            }
            "ThreadWoke" => {
                let id = s(e, "id")?; let at = n(e, "at")?;
                if self.run_hidden(id) && !self.pebble.is_bot_thread(id) && !self.swarm_of.contains_key(id) { sidebar_skip = true; }
                let t = self.thread_mut(id); t.override_ = Override::None;
                if !(t.unsettled_at >= t.settled_at) { t.unsettled_at = t.settled_at.max(at); }
                self.sync_pebble_thread(id);
                self.sync_settle_cand(id);
            }
            // Archive is Settle now (the person, 2026-11-15: "just have it settle, it's a thread"): an archive in the log, old or new, is read as a
            // manual settle, so an archived thread is in its project's Done list and no thread is out of sight; an unarchive changes nothing
            "ThreadArchived" => {
                let id = s(e, "id")?;
                if fam::json::gbool(e, "archived", false) {
                    if self.run_hidden(id) && !self.pebble.is_bot_thread(id) && !self.swarm_of.contains_key(id) { sidebar_skip = true; }
                    let at = fam::json::gnat(e, "at", 0); let t = self.thread_mut(id); t.override_ = Override::ForcedSettled; t.settled_at = t.settled_at.max(at); t.pinned = false;
                    if self.lean { if let Some(sum) = self.ext.sum.get_mut(id) { sum.last_user = Default::default(); sum.last_reply = Default::default(); sum.recent_msgs = Default::default(); } }
                    self.sync_pebble_thread(id);
                    self.sync_settle_cand(id);
                } else {
                    sidebar_skip = true;
                }
            }
            "ThreadPinned" => {
                let id = s(e, "id")?; let b = fam::json::gbool(e, "pinned", false); let at = fam::json::gnat(e, "at", 0);
                let noop = self.threads.get(id).is_some_and(|t| t.pinned == b);
                if noop || (self.run_hidden(id) && !self.pebble.is_bot_thread(id) && !self.swarm_of.contains_key(id)) { sidebar_skip = true; }
                let t = self.thread_mut(id); if b && !t.pinned { t.pinned_at = at; } t.pinned = b;
                self.sync_settle_cand(id);
            }
            "ThreadDeleted" => {
                let id = s(e, "id")?;
                let run_hidden = self.run_hidden(id);
                if run_hidden && !self.pebble.is_bot_thread(id) && !self.swarm_of.contains_key(id) { sidebar_skip = true; }
                let proj = {
                    let t = self.thread_mut(id);
                    t.deleted = true;
                    t.project.clone()
                };
                self.pebble.on_thread_deleted(id, &proj, run_hidden);
                self.sync_settle_cand(id);
                if self.lean { if let Some(sum) = self.ext.sum.get_mut(id) { sum.last_user = Default::default(); sum.last_reply = Default::default(); sum.recent_msgs = Default::default(); sum.reply_line = String::new(); } }
            }
            "WorktreeSet" => { let id = s(e, "id")?; let (b, w) = (s(e, "branch")?.to_string(), s(e, "worktree")?.to_string()); let t = self.thread_mut(id); t.worktree_mode = true; t.branch = b; t.worktree = w; }
            "WorktreeSkipped" => { let id = s(e, "id")?; let t = self.thread_mut(id); t.worktree_mode = false; t.branch.clear(); t.worktree.clear(); }
            "WorktreeRemoved" => { let id = s(e, "id")?; self.thread_mut(id).worktree.clear(); }
            "SessionSet" => { let id = s(e, "id")?; let se = s(e, "session")?.to_string();
                if self.threads.get(id).map_or(true, |t| t.session != se) { self.settings.remove(&format!("suggest.{id}")); self.ext.sess.entry(id.into()).or_default().began = e.get("at").and_then(Value::as_u64).unwrap_or(0) }
                self.thread_mut(id).session = se; }
            "ModesSet" => { let id = s(e, "id")?; let m = s(e, "model")?.to_string(); let rt = s(e, "runtime")?.to_string(); let im = s(e, "interaction")?.to_string(); self.thread_mut(id).model = m;
                // the permission mode (Thread.runtime): only a mode other than the default is kept, so the map is bounded by the threads that changed it
                if matches!(rt.as_str(), "approval-required" | "auto-accept-edits" | "auto") { self.runtime.insert(id.to_string(), rt); } else { self.runtime.remove(id); }
                if im == "plan" { self.interaction.insert(id.to_string(), im); } else { self.interaction.remove(id); } }
            "ThreadMerged" => {
                let id = s(e, "id")?; let url = s(e, "url")?.to_string(); let at = n(e, "at")?;
                let t = self.thread_mut(id); t.override_ = Override::ForcedSettled; t.settled_at = at; t.pinned = false;
                self.sync_pebble_thread(id);
                self.sync_settle_cand(id);
                self.set(&format!("merged.{id}"), &url);
            }
            "SettingSet" => {
                let (k, v) = (s(e, "key")?, s(e, "value")?);
                if is_enrich_setting(k) { self.enrich_rev = self.enrich_rev.wrapping_add(1); }
                if is_bots_meta_setting(k) { self.bots_meta_rev = self.bots_meta_rev.wrapping_add(1); }
                if k == "registry.index" || k.starts_with("registry.m.") {
                    self.registry_settings_rev = self.registry_settings_rev.wrapping_add(1);
                }
                if k.starts_with("project.link.") || k.starts_with("run.") {
                    if self.settings.get(k).map(String::as_str) != Some(v) {
                        self.registry_rev = self.registry_rev.wrapping_add(1);
                    }
                }
                // a predicted next prompt that comes once another message waits or runs is about the turn before it (present/suggest.rs)
                let late = !v.is_empty() && k.strip_prefix("suggest.").is_some_and(|th| self.queue.get(th).is_some_and(|q| !q.is_empty()) || self.threads.get(th).is_some_and(|t| t.turn == Turn::Running));
                self.set(k, if late { "" } else { v });
            }
            "ThreadParentSet" => { let (id, p) = (s(e, "id")?, s(e, "parent")?); self.set(&format!("thread.parent.{id}"), p); }
            "ThreadForked" => { let (id, src) = (s(e, "id")?, s(e, "source")?); self.set(&format!("fork.{id}"), src); }
            "ThreadSnoozed" => { let (id, until) = (s(e, "id")?, n(e, "until")?); self.snooze_until.insert(id.into(), until); self.set_thread_bit(id, PB_SNOOZE, until > 0); }
            "ThreadOrdered" => {
                let (id, section, key) = (s(e, "id")?, s(e, "section")?, s(e, "key")?); n(e, "at")?;
                let k = self.order_keys.entry(id.into()).or_default(); if section == "pinned" { k.0 = key.into(); } else { k.1 = key.into(); }
            }
            "ProjectOrdered" => { let (id, key) = (s(e, "id")?, s(e, "key")?); n(e, "at")?; self.order_keys.entry(format!("project:{id}")).or_default().1 = key.into(); }
            "RunSet" => {
                let (th, bot) = (s(e, "thread")?, s(e, "bot")?);
                let conv = s(e, "conv")?; s(e, "mail")?; n(e, "at")?;
                if is_mail_run_id(th) || self.runs.contains_key(th) {
                    sidebar_skip = true;
                }
                self.runs.insert(th.into(), bot.into());
                self.set_thread_bit(th, PB_RUN, true);
                if conv.starts_with("routine:") { self.ext.routine_runs.insert(th.into()); }
                else { self.ext.routine_runs.remove(th); }
                self.sync_pebble_thread(th);
            }
            "UberSet" => { let (bot, uid) = (s(e, "bot")?, s(e, "uid")?); self.set("uber.bot", bot); self.set("uber.uid", uid); self.enrich_rev = self.enrich_rev.wrapping_add(1); self.bots_meta_rev = self.bots_meta_rev.wrapping_add(1); }
            "BotSet" => { let (id, th) = (s(e, "id")?, s(e, "thread")?); // Bot.keep.k: an edit with an empty thread keeps the one the bot has
                self.enrich_rev = self.enrich_rev.wrapping_add(1);
                self.bots_meta_rev = self.bots_meta_rev.wrapping_add(1);
                let prev_th = self.bot_threads.get(id).cloned();
                if !th.is_empty() || !self.bot_threads.contains_key(id) { self.bot_threads.insert(id.into(), th.into()); self.pebble.set_bot_thread(id, th); }
                if let Some(ref pth) = prev_th { if pth != th { self.sync_non_bot_task_children(pth); } }
                if !th.is_empty() { self.sync_non_bot_task_children(th); }
                let old = self.bots_nav.get(id);
                let about = e.get("persona").and_then(Value::as_str).map(bot_about).unwrap_or_else(|| old.map_or(String::new(), |b| b.about.clone()));
                let bnav = BotNav { name: s(e,"name")?.into(), thread: self.bot_threads[id].clone(), look:cat_look(e), color:cat::parse_color(s(e,"color")?).map(cat::color_hex).unwrap_or_default(), auto:cat::follows_name(e["auto"].as_bool(), e["look"].as_u64().unwrap_or(0), e["name"].as_str().unwrap_or("")),
                    about, created:old.map_or(n(e,"at")?,|b|b.created), talked:old.map_or(0,|b|b.talked) };
                self.pebble.upsert_bot(id, &bnav);
                self.bots_nav.insert(id.into(), bnav); }
            "BotDeleted" => { let id = s(e, "id")?; let prev_th = self.bot_threads.remove(id); self.bots_nav.remove(id); self.pebble.remove_bot(id); if let Some(ref pth) = prev_th { self.sync_non_bot_task_children(pth); } self.enrich_rev = self.enrich_rev.wrapping_add(1); self.bots_meta_rev = self.bots_meta_rev.wrapping_add(1); }
            "RoomSet" => { let id = s(e,"id")?; let old = self.rooms_nav.get(id).cloned(); let was = old.as_ref().map_or((false,false),|r|(r.ephemeral,r.closed)); let (ephemeral,closed) = room_life(e,was);
                let keep = |k: &str, o: Option<&String>| e.get(k).and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| o.cloned().unwrap_or_default());
                let o = old.as_ref(); let ms: Vec<&str> = s(e,"members")?.split('\n').filter(|s|!s.is_empty()).collect();
                for t in o.map(|r| r.threads.clone()).unwrap_or_default() { self.leave_swarm(&t, id); }
                let kind = keep("kind", o.map(|r| &r.kind)); let threads: Vec<String> = ms.iter().filter_map(|m| m.strip_prefix("thread:")).map(str::to_string).collect();
                let state_s = keep("state", o.map(|r| &r.state));
                let swarm_live = kind == "swarm" && state_s != "stopped" && state_s != "done";
                // (a thread is in one swarm that lives: one that is over never takes it from there. An existing thread that joined one, bots/adopt.rs, is back in
                // its project's list when that swarm is over; one started for a swarm stays with it)
                if kind == "swarm" { for t in &threads {
                    if !swarm_live && (self.swarm_of.contains_key(t) || visible::adopted_at(&self.get(&format!("room.member.{id}.thread:{t}"), "")) > 0) { continue }
                    self.swarm_of.insert(t.clone(), id.to_string()); self.set_thread_bit(t, PB_SWARM_MEMBER, true); self.set_thread_bit(t, PB_LIVE_SWARM_MEMBER, swarm_live); } }
                let at = e["at"].as_u64().unwrap_or(0);
                let rnav = RoomNav { name:s(e,"name")?.into(), members:ms.len(), ephemeral, closed, kind, project: keep("project", o.map(|r| &r.project)), state: state_s, reason: keep("reason", o.map(|r| &r.reason)),
                    threads, created: o.map_or(at, |r| r.created), last: o.map_or(at, |r| r.last.max(at)) };
                self.pebble.upsert_room(id, &rnav);
                self.rooms_nav.insert(id.into(), rnav); }
            "RoomDeleted" => { let id = s(e,"id")?; if let Some(r) = self.rooms_nav.remove(id) { for t in r.threads { self.leave_swarm(&t, id); } } self.pebble.remove_room(id); }
            "RoomPosted" => {
                let room_id = s(e, "room")?;
                let at = e["at"].as_u64().unwrap_or(0);
                let mut swarm_moved = false;
                if let Some(r) = self.rooms_nav.get_mut(room_id) {
                    let prev = r.last;
                    r.last = r.last.max(at);
                    if r.swarm() && r.last != prev { swarm_moved = true; }
                }
                let from = s(e, "from")?;
                let mut bot_moved = false;
                let mut moved_bot_thread: Option<String> = None;
                if let Some(bot) = self.bots_nav.get_mut(from) {
                    let bat = n(e, "at")?;
                    if bot.talked != bat {
                        moved_bot_thread = Some(bot.thread.clone());
                    }
                    bot.talked = bat;
                    self.pebble.on_bot_talked(from, bat);
                }
                if let Some(bth) = moved_bot_thread {
                    // `bot.talked` only affects `bot_rows` ("talking" vs "working") while the bot's own
                    // thread is actively running or has queued turns (and is not `wants_person`).
                    let bot_busy = self.threads.get(&bth).is_some_and(|t| t.turn == Turn::Running)
                        || self.queue.get(&bth).is_some_and(|q| !q.is_empty());
                    if bot_busy && !visible::wants_person(self, &bth) {
                        bot_moved = true;
                    }
                }
                if !swarm_moved && !bot_moved { sidebar_skip = true; }
            }
            "TaskDelegated" => {
                let (task, parent, child) = (s(e, "task")?, s(e, "parent")?, s(e, "child")?); n(e, "depth")?;
                if !parent.is_empty() && !child.is_empty()
                    && self.run_hidden(parent) && self.run_hidden(child)
                    && !self.swarm_of.contains_key(parent) && !self.swarm_of.contains_key(child)
                {
                    sidebar_skip = true;
                }
                let before = fam::ext::task_before(self, task);
                self.tasks.insert(task.into(), (parent.into(), child.into(), false, TaskSt::Queued));
                let delivered = self.ext.delivered.contains(task);
                let old = self.pebble.on_task(task, parent, child, false, delivered);
                if let Some((old_p, old_c)) = old {
                    if !old_p.is_empty() && old_p != parent {
                        let on = self.pebble.has_active_task(&old_p);
                        self.set_thread_bit(&old_p, PB_ACTIVE_TASK, on);
                        self.bump_usage_ancestors(&old_p, true);
                    }
                    if !old_c.is_empty() && old_c != child { let on = self.pebble.is_task_child(&old_c); self.set_thread_bit(&old_c, PB_TASK_CHILD, on); let nb = on && self.pebble.has_non_bot_task_parent(&old_c, self); self.set_thread_bit(&old_c, PB_NON_BOT_TASK_CHILD, nb); self.sync_settle_cand(&old_c); }
                }
                if !parent.is_empty() {
                    let on = self.pebble.has_active_task(parent);
                    self.set_thread_bit(parent, PB_ACTIVE_TASK, on);
                    self.bump_usage_ancestors(parent, true);
                }
                if !child.is_empty() { let on = self.pebble.is_task_child(child); self.set_thread_bit(child, PB_TASK_CHILD, on); let nb = on && self.pebble.has_non_bot_task_parent(child, self); self.set_thread_bit(child, PB_NON_BOT_TASK_CHILD, nb); self.sync_settle_cand(child); }
                fam::ext::task_index(self, task, before);
                // State.delegated -> State.task_parent: seed thread.parent.<child> once, unless a bot's thread delegated
                let (parent, child) = (s(e, "parent")?, s(e, "child")?);
                if !self.bot_threads_has(parent) {
                    let k = format!("thread.parent.{child}");
                    if !self.settings.contains_key(&k) { self.set(&k, parent); }
                }
            }
            "TaskStateSet" => { let (task, want) = (s(e, "task")?, TaskSt::parse(s(e, "state")?).unwrap_or(TaskSt::Cancelled)); s(e, "summary")?;
                let before = fam::ext::task_before(self, task);
                let was_term = self.tasks.get(task).map(|t| t.2);
                let (p, c, term) = {
                    let t = self.tasks.entry(task.into()).or_insert((String::new(), String::new(), true, TaskSt::Cancelled));
                    t.3 = TaskSt::next(t.3, want);
                    t.2 = t.3.terminal();
                    (t.0.clone(), t.1.clone(), t.2)
                };
                if was_term == Some(term)
                    || ((p.is_empty() || self.run_hidden(&p))
                        && (c.is_empty() || self.run_hidden(&c))
                        && !self.swarm_of.contains_key(&p)
                        && !self.swarm_of.contains_key(&c))
                {
                    sidebar_skip = true;
                }
                let delivered = self.ext.delivered.contains(task);
                let old = self.pebble.on_task(task, &p, &c, term, delivered);
                if let Some((old_p, old_c)) = old {
                    if !old_p.is_empty() && old_p != p { let on = self.pebble.has_active_task(&old_p); self.set_thread_bit(&old_p, PB_ACTIVE_TASK, on); }
                    if !old_c.is_empty() && old_c != c { let on = self.pebble.is_task_child(&old_c); self.set_thread_bit(&old_c, PB_TASK_CHILD, on); let nb = on && self.pebble.has_non_bot_task_parent(&old_c, self); self.set_thread_bit(&old_c, PB_NON_BOT_TASK_CHILD, nb); self.sync_settle_cand(&old_c); }
                }
                if !p.is_empty() { let on = self.pebble.has_active_task(&p); self.set_thread_bit(&p, PB_ACTIVE_TASK, on); }
                if !c.is_empty() { let on = self.pebble.is_task_child(&c); self.set_thread_bit(&c, PB_TASK_CHILD, on); let nb = on && self.pebble.has_non_bot_task_parent(&c, self); self.set_thread_bit(&c, PB_NON_BOT_TASK_CHILD, nb); self.sync_settle_cand(&c); }
                fam::ext::task_index(self, task, before); }
            // (a test push says the badge as it is)
            "PushSent" | "PushCleared" => { let n = e.get("badge").and_then(Value::as_u64).unwrap_or(0);
                if n != self.push_badge {
                    self.push_badge = n;
                    self.sidebar_rev = self.sidebar_rev.wrapping_add(1); self.non_swarm_sidebar_rev = self.non_swarm_sidebar_rev.wrapping_add(1);
                } }
            "AskOpened" => { let (id, th) = (s(e, "id")?, s(e, "thread")?); self.asks.insert(id.into(), (th.into(), true));
                if let Some(old_th) = self.pebble.on_ask_opened(id, th) {
                    let on = self.pebble.has_open_ask(&old_th); self.set_thread_bit(&old_th, PB_OPEN_ASK, on);
                }
                if !th.is_empty() { let on = self.pebble.has_open_ask(th); self.set_thread_bit(th, PB_OPEN_ASK, on); }
                self.ask_data.retain(|a| a.0 != id); self.ask_data.push((id.into(), th.into(), s(e, "kind")?.into(), s(e, "tool")?.into(), s(e, "detail")?.into(), s(e, "options")?.into())); }
            "AskClosed" => { let id = s(e, "id")?; self.ask_data.retain(|a| a.0 != id);
                if let Some(th) = self.pebble.on_ask_closed(id) {
                    let on = self.pebble.has_open_ask(&th); self.set_thread_bit(&th, PB_OPEN_ASK, on);
                }
                if self.lean {
                    self.asks.remove(id);
                    // Cancellation can close a card without a final selection update.
                    self.settings.remove(&format!("ask.sel.{id}"));
                } else if let Some(a) = self.asks.get_mut(id) { a.1 = false; } else { self.asks.insert(id.into(), (String::new(), false)); } }
            "TurnQueued" => { let (th, msg, text) = (s(e, "thread")?, s(e, "msg")?, s(e, "text")?);
                self.settings.remove(&format!("suggest.{th}")); // (and it does not come back when the message is taken out again)
                let is_held = msg.starts_with("fallback:held:");
                if !self.pebble.is_bot_thread(th) && !is_held { sidebar_skip = true; }
                if msg.starts_with("handoff:") { let x = self.ext.sess.entry(th.into()).or_default(); x.handed = e.get("at").and_then(Value::as_u64).unwrap_or(0); x.why = fam::ext::handoff_why(msg).into(); }
                let q = self.queue.entry(th.into()).or_default();
                q.push((msg.into(), text.into()));
                self.pebble.sync_queue(th, q);
                if is_held { self.set_thread_bit(th, PB_FALLBACK_HELD, true); } }
            "QueueTaken" => { let th = s(e, "thread")?;
                if !self.pebble.is_bot_thread(th) && !self.queue.get(th).is_some_and(|q| q.iter().any(|(m, _)| m.starts_with("fallback:held:"))) { sidebar_skip = true; }
                self.queue.insert(th.into(), vec![]);
                self.pebble.sync_queue(th, &[]);
                self.set_thread_bit(th, PB_FALLBACK_HELD, false); }
            "QueueEdited" => { let (th, msg, text) = (s(e, "thread")?, s(e, "msg")?, s(e, "text")?); for q in self.queue.entry(th.into()).or_default() { if q.0 == msg { q.1 = text.into(); } } }
            "QueueRemoved" | "QueueTakenOne" => { let (th, msg) = (s(e, "thread")?, s(e, "msg")?);
                let is_held = msg.starts_with("fallback:held:");
                if !self.pebble.is_bot_thread(th) && !is_held { sidebar_skip = true; }
                let q = self.queue.entry(th.into()).or_default();
                q.retain(|item| item.0 != msg);
                self.pebble.sync_queue(th, q);
                if is_held { self.sync_fallback_held(th); } }
            "QueueMoved" => {
                let (th, msg, to) = (s(e, "thread")?, s(e, "msg")?, n(e, "to")? as usize);
                let q = self.queue.entry(th.into()).or_default();
                if let Some(item) = q.iter().find(|x| x.0 == msg).cloned() { q.retain(|x| x.0 != msg); let at = to.min(q.len()); q.insert(at, item); }
            }
            "WorkSet" => { let (th, kind, rows) = (s(e, "thread")?, s(e, "kind")?, s(e, "rows")?); self.set(&format!("{kind}.{th}"), rows); }
            "ThreadLaunched" => {
                // Launch.fold: launch.<id> = report flag + launcher; launched.<by> lists the ids, oldest first, once each
                let (id, by) = (s(e, "id")?, s(e, "by")?); let report = fam::json::gbool(e, "report", true);
                self.set(&format!("launch.{id}"), &format!("{}{by}", if report { "1" } else { "0" }));
                let lk = format!("launched.{by}"); let old = self.get(&lk, "");
                if !old.split('\n').any(|l| l == id) { let v = if old.is_empty() { id.to_string() } else { format!("{old}\n{id}") }; self.set(&lk, &v); }
            }
            "TodosSet" => { let (th, todos) = (s(e, "thread")?, s(e, "todos")?); self.todos_put(th, todos, todos, "1"); }
            "TodosChanged" => {
                let (th, who, data) = (s(e, "thread")?, s(e, "who")?, s(e, "data")?);
                if who == "snapshot" {
                    let p: Value = serde_json::from_str(data).unwrap_or(Value::Null);
                    let g = |k: &str, d: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or(d).to_string();
                    let (c, b, v) = (g("current", ""), g("base", ""), g("visible", "0"));
                    self.todos_put(th, &c, &b, &v);
                } else { return fam::fold(self, kind, e).map(|()| false); }
            }
            "UsageSet" => {
                // State.usage: a new reading over the old one; 0 keeps the old part
                let (th, used, window) = (s(e, "thread")?, n(e, "used")?, n(e, "window")?);
                let key = format!("usage.{th}");
                let old = self.get(&key, "");
                let mut parts = old.split('/').map(|x| x.parse::<u64>().unwrap_or(0));
                let (ou, ow) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
                let keep = |new: u64, old: u64| if new == 0 { old } else { new };
                self.set(&key, &format!("{}/{}", keep(used, ou), keep(window, ow)));
            }
            "ProviderSet" => { self.switch(s(e, "id")?, s(e, "provider")?, s(e, "model")?); }
            _ => {
                if kind == "UberOp" { self.enrich_rev = self.enrich_rev.wrapping_add(1); self.bots_meta_rev = self.bots_meta_rev.wrapping_add(1); }
                return fam::fold(self, kind, e).map(|()| false);
            }
        }
        Some(sidebar_skip)
    }

    /// State.post -> Idx.post: an entry is filed under its thread, and a message another thread sent ("t:<from>:<n>") under the sender too.
    fn post(&mut self, th: &str, id: &str) {
        if !self.lean { self.entries.entry(th.into()).or_default().push(id.into()); }
        *self.own.entry(th.into()).or_default() += 1;
        let from = link_from(id);
        if !from.is_empty() && from != th && !from.is_empty() { self.sent_link(from, id, th); }
    }
    fn sent_link(&mut self, from: &str, id: &str, _th: &str) { if !self.lean { self.entries.entry(from.into()).or_default().push(id.into()); } }

    fn todos_put(&mut self, th: &str, current: &str, base: &str, visible: &str) {
        self.set(&format!("todos.{th}"), current); self.set(&format!("todos.base.{th}"), base); self.set(&format!("todos.visible.{th}"), visible);
    }
    /// Todos.of: statuses of the thread's list (Todo.status.of: completed and in_progress stay, anything else is pending)
    fn todos_status(&self, th: &str) -> Vec<&'static str> {
        let text = self.get(&format!("todos.{th}"), "");
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Array(xs)) => xs.iter().map(|x| match x.get("status").and_then(|v| v.as_str()).unwrap_or("") { "completed" => "completed", "in_progress" => "in_progress", _ => "pending" }).collect(),
            _ => vec![],
        }
    }
    /// Todos.turn: a turn starting hides a list nobody has touched; a turn ending clears a completed or never-shown one.
    fn todos_turn(&mut self, st: Turn, th: &str, at: u64) {
        if st == Turn::Running {
            let was = self.threads.get(th).map_or(false, |t| t.turn == Turn::Running);
            if !was { self.set(&format!("todos.visible.{th}"), "0"); }
        } else {
            let list = self.todos_status(th);
            let complete = !list.is_empty() && list.iter().all(|x| *x == "completed");
            let visible = self.get(&format!("todos.visible.{th}"), "1") != "0";
            if complete || !visible {
                let empty = list.is_empty();
                self.todos_put(th, "", "", "0");
                if !empty {
                    let gk = format!("todos.gen.{th}"); let old = self.get(&gk, "");
                    let next = if old == at.to_string() { format!("{old}+") } else { at.to_string() };
                    self.set(&gk, &next);
                }
            }
        }
    }

    /// State.switch: the old provider's session and seen-count are kept as settings, the new provider's session is taken.
    /// The seen-count is Switch.count: the thread's own entries.
    fn switch(&mut self, th: &str, p: &str, m: &str) {
        self.settings.remove(&format!("suggest.{th}"));
        let (old, oldse) = { let t = self.thread_mut(th); (t.provider.clone(), t.session.clone()) };
        let count = self.own.get(th).copied().unwrap_or(0);
        self.set(&format!("session.{th}.{old}"), &oldse);
        self.set(&format!("seen.{th}.{old}"), &count.to_string());
        let se = self.get(&format!("session.{th}.{p}"), "");
        let t = self.thread_mut(th); t.provider = p.into(); t.model = m.into(); t.session = se;
    }

    /// The canonical state JSON (DIGEST.md): entries newest first, as State.mine lists them.
    #[cfg(test)]
    pub fn digest_json(&self) -> Value {
        use serde_json::json;
        let mut projects: Vec<Value> = self.projects.iter().map(|(id, p)| json!({"id": id, "title": p.title, "root": p.root, "removed": p.removed})).collect();
        projects.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        let mut threads: Vec<Value> = self.threads.iter().map(|(id, t)| {
            let ids: Vec<&String> = self.entries.get(id).map(|v| v.iter().rev().collect()).unwrap_or_default();
            json!({"id": id, "project": t.project, "title": t.title, "turn": t.turn.word(), "pending": t.pending, "archived": t.archived, "pinned": t.pinned,
                   "deleted": t.deleted, "provider": t.provider, "model": t.model, "session": t.session, "entries": ids})
        }).collect();
        threads.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        let mut settings: Vec<Value> = self.settings.iter().map(|(k, v)| json!({"key": k, "value": v})).collect();
        settings.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        json!({"projects": projects, "threads": threads, "settings": settings, "seq": self.seq})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fold(lines: &[&str]) -> State { let mut s = State::new(); for l in lines { s.apply_line(l); } s }
    const PC: &str = r#"{"$":"ProjectCreated","id":"p1","title":"proj","root":"/r","at":10}"#;
    const TC: &str = r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"New thread","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":11}"#;

    #[test] fn turn_changed_keeps_the_later_activity_and_hides_the_todos_on_start() {
        let s = fold(&[PC, TC, r#"{"$":"TurnChanged","thread":"t1","state":"running","at":5}"#]);
        assert_eq!((s.threads["t1"].activity, s.threads["t1"].turn), (11, Turn::Running));
        assert_eq!(s.settings["todos.visible.t1"], "0");
    }
    #[test] fn settling_clears_the_pin_and_forces_only_when_manual() {
        let s = fold(&[PC, TC, r#"{"$":"ThreadPinned","id":"t1","pinned":true,"at":1}"#, r#"{"$":"ThreadSettled","id":"t1","manual":false,"at":60}"#]);
        assert!(!s.threads["t1"].pinned); assert_eq!(s.threads["t1"].override_, Override::None);
        let s = fold(&[PC, TC, r#"{"$":"ThreadSettled","id":"t1","manual":true,"at":60}"#]); assert_eq!(s.threads["t1"].override_, Override::ForcedSettled);
    }
    #[test] fn launches_list_each_thread_once_and_delegation_seeds_the_parent_once() {
        let s = fold(&[r#"{"$":"ThreadLaunched","id":"a","by":"b","report":true,"at":1}"#, r#"{"$":"ThreadLaunched","id":"c","by":"b","report":false,"at":2}"#, r#"{"$":"ThreadLaunched","id":"a","by":"b","report":true,"at":3}"#]);
        assert_eq!(s.settings["launched.b"], "a\nc"); assert_eq!(s.settings["launch.c"], "0b");
    }
    #[test] fn event_affects_sidebar_and_queue_skip_soundness() {
        assert!(!event_affects_sidebar("RecallNoted"));
        assert!(!event_affects_sidebar("ThreadForked"));
        assert!(!event_affects_sidebar("ProjectStateSet"));
        let mut s = fold(&[
            PC,
            TC,
            r#"{"$":"ThreadCreated","id":"tb","project":"p1","title":"Bot","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}"#,
            r#"{"$":"BotSet","id":"b1","name":"Bub","thread":"tb","look":0,"persona":"","at":13}"#,
        ]);
        let sr0 = s.sidebar_rev;
        let jr0 = s.jump_rev;
        s.apply(&serde_json::json!({"$":"ThreadForked","id":"t1","source":"t0","at":14}));
        assert_eq!(s.sidebar_rev, sr0, "ThreadForked only writes non-sidebar fork.*");
        assert!(!s.apply(&serde_json::json!({"$":"ProjectStateSet","id":"p1","disposition":"priority","at":14})));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr0, jr0), "ProjectStateSet must not bump sidebar_rev or jump_rev");
        s.apply(&serde_json::json!({"$":"ThreadOrdered","id":"t0","section":"active","key":"a0","at":14}));
        s.apply(&serde_json::json!({"$":"ProjectOrdered","id":"p1","key":"b0","at":14}));
        assert_eq!(s.jump_rev, jr0, "ThreadOrdered and ProjectOrdered must not bump jump_rev");
        let sr0 = s.sidebar_rev;

        // Normal queue events on a non-bot thread must not bump sidebar_rev
        s.apply(&serde_json::json!({"$":"TurnQueued","thread":"t1","msg":"m1","text":"hi","at":15}));
        s.apply(&serde_json::json!({"$":"QueueRemoved","thread":"t1","msg":"m1","at":16}));
        s.apply(&serde_json::json!({"$":"TurnQueued","thread":"t1","msg":"m2","text":"hi","at":17}));
        s.apply(&serde_json::json!({"$":"QueueTaken","thread":"t1","at":18}));
        assert_eq!(s.sidebar_rev, sr0, "normal non-bot queue events must not bump sidebar_rev");

        // fallback:held: queue events DO affect visible.rs and MUST bump sidebar_rev
        s.apply(&serde_json::json!({"$":"TurnQueued","thread":"t1","msg":"fallback:held:1","text":"hi","at":19}));
        assert_ne!(s.sidebar_rev, sr0, "fallback:held: TurnQueued must bump sidebar_rev");
        let sr1 = s.sidebar_rev;
        s.apply(&serde_json::json!({"$":"QueueTaken","thread":"t1","at":20}));
        assert_ne!(s.sidebar_rev, sr1, "QueueTaken clearing fallback:held: must bump sidebar_rev");

        // Bot thread queue events DO affect bots() and MUST bump sidebar_rev
        let sr2 = s.sidebar_rev;
        s.apply(&serde_json::json!({"$":"TurnQueued","thread":"tb","msg":"m3","text":"hi","at":21}));
        assert_ne!(s.sidebar_rev, sr2, "bot thread TurnQueued must bump sidebar_rev");
    }

    #[test]
    fn sidebar_and_jump_rev_skip_parity_for_non_sidebar_and_hidden_events() {
        let mut s = fold(&[
            PC,
            TC,
            r#"{"$":"ThreadCreated","id":"tb","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}"#,
            r#"{"$":"BotSet","id":"b1","name":"Bub","thread":"tb","look":0,"persona":"","at":13}"#,
            r#"{"$":"ThreadCreated","id":"tkid","project":"p1","title":"Child","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":14}"#,
            r#"{"$":"TaskDelegated","task":"task1","parent":"t1","child":"tkid","depth":1,"at":15}"#,
        ]);

        // 1. work.deadline.* never affects sidebar, jump, or chats
        let (sr, jr, cr) = (s.sidebar_rev, s.jump_rev, s.chats_rev);
        let gr = s.proj_sidebar_global_rev;
        let pr = s.proj_sidebar_rev("p1");
        for (k, v) in [
            ("work.deadline.t1.w1", "1700000000"),
            ("launch.n.t1", "3"),
            ("autosettle.report.t1", "1700000001"),
            ("autosettle.delivery.t1\tperson", "1700000002"),
            ("work.last.t1", "w1"),
            ("ask.last.t1", "a1"),
            ("restore.ask.t1", "1"),
            ("wt.again.t1", "1"),
            ("far.launched.t1", "1"),
        ] {
            s.apply(&serde_json::json!({"$":"SettingSet","key":k,"value":v,"at":20}));
            assert_eq!(
                (s.sidebar_rev, s.jump_rev, s.chats_rev, s.proj_sidebar_global_rev, s.proj_sidebar_rev("p1")),
                (sr, jr, cr, gr, pr),
                "{k} must not bump sidebar/jump/chats/proj_sidebar revs"
            );
        }
        // Real `launch.<tid>` bumps ONLY that thread's project rev, never `proj_sidebar_global_rev`.
        s.apply(&serde_json::json!({"$":"SettingSet","key":"launch.t1","value":"1bot","at":20}));
        assert_eq!(s.proj_sidebar_global_rev, gr, "launch.<tid> must not bump proj_sidebar_global_rev");
        assert_ne!(s.proj_sidebar_rev("p1"), pr, "launch.<tid> must bump its project's proj_sidebar_rev");

        // 2. provider.resume.<tid>: clearing an absent key (TurnChanged running pattern) or refreshing non-empty -> non-empty
        //    must NOT bump sidebar_rev/jump_rev; real empty <-> non-empty transitions on visible threads MUST bump both.
        let (sr, jr) = (s.sidebar_rev, s.jump_rev);
        s.apply(&serde_json::json!({"$":"SettingSet","key":"provider.resume.t1","value":"","at":21}));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr, jr), "clearing absent provider.resume must not bump sidebar_rev or jump_rev");
        s.apply(&serde_json::json!({"$":"SettingSet","key":"provider.resume.run99","value":"{\"reset\":100}","at":22}));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr, jr), "provider.resume on hidden run must not bump sidebar_rev or jump_rev");
        s.apply(&serde_json::json!({"$":"SettingSet","key":"provider.resume.t1","value":"{\"reset\":100}","at":23}));
        assert_ne!(s.sidebar_rev, sr, "activating provider.resume on visible thread must bump sidebar_rev");
        assert_ne!(s.jump_rev, jr, "activating provider.resume on visible thread must bump jump_rev");
        assert_eq!(visible::status(&s, "t1"), "limit");
        let (sr2, jr2) = (s.sidebar_rev, s.jump_rev);
        s.apply(&serde_json::json!({"$":"SettingSet","key":"provider.resume.t1","value":"{\"reset\":200}","at":24}));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr2, jr2), "updating non-empty provider.resume value must not bump sidebar/jump rev");
        s.apply(&serde_json::json!({"$":"SettingSet","key":"provider.resume.t1","value":"","at":25}));
        assert_ne!(s.sidebar_rev, sr2, "clearing active provider.resume on visible thread must bump sidebar_rev");
        assert_ne!(s.jump_rev, jr2, "clearing active provider.resume on visible thread must bump jump_rev");
        assert_ne!(visible::status(&s, "t1"), "limit");

        // 3. summary.<tid>: hidden runs, non-asking bot threads, and non-asking task children skip sidebar_rev/jump_rev
        //    while keeping ref_rev bumped; visible threads bump sidebar_rev + ref_rev (not jump_rev).
        let (sr, jr, rr) = (s.sidebar_rev, s.jump_rev, s.ref_rev);
        s.apply(&serde_json::json!({"$":"SettingSet","key":"summary.run99","value":"mail triage","at":26}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"summary.mailcoord-b1-1","value":"coord","at":27}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"summary.tb","value":"bot summary","at":28}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"summary.tkid","value":"child summary","at":29}));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr, jr), "summary on hidden/bot/child threads must not bump sidebar/jump rev");
        assert_ne!(s.ref_rev, rr, "summary.* must continue bumping ref_rev");
        let (sr, jr, rr) = (s.sidebar_rev, s.jump_rev, s.ref_rev);
        s.apply(&serde_json::json!({"$":"SettingSet","key":"summary.t1","value":"visible summary","at":30}));
        assert_ne!(s.sidebar_rev, sr, "summary on visible thread must bump sidebar_rev");
        assert_eq!(s.jump_rev, jr, "summary.* never affects jump_rev");
        assert_ne!(s.ref_rev, rr, "summary.* must bump ref_rev");

        // 4. Hidden run lifecycle (ThreadCreated, RunSet, ThreadRenamed, MessagePosted, ThreadSettled, ThreadDeleted)
        let (sr, jr) = (s.sidebar_rev, s.jump_rev);
        s.apply(&serde_json::json!({"$":"ThreadCreated","id":"run42","project":"","title":"Run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":31}));
        s.apply(&serde_json::json!({"$":"RunSet","thread":"run42","bot":"b1","conv":"c1","mail":"m1","at":32}));
        s.apply(&serde_json::json!({"$":"ThreadRenamed","id":"run42","title":"Run 42","at":33}));
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"run42","msg":"rm1","role":"user","text":"go","at":34}));
        s.apply(&serde_json::json!({"$":"ThreadSettled","id":"run42","manual":true,"at":35}));
        s.apply(&serde_json::json!({"$":"ThreadDeleted","id":"run42","at":36}));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr, jr), "mail run lifecycle must not bump sidebar_rev or jump_rev");

        // 5. TaskStateSet: Queued -> Running does not change active_task_count or PB_ACTIVE_TASK,
        //    so sidebar_rev/jump_rev stay unchanged; Running -> Done MUST bump both.
        let (sr, jr) = (s.sidebar_rev, s.jump_rev);
        s.apply(&serde_json::json!({"$":"TaskStateSet","task":"task1","state":"running","summary":"","at":37}));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr, jr), "TaskStateSet Queued->Running must not bump sidebar/jump rev");

        // 6. sidebar.cut.<tid> and carry.wait.<tid>: hidden runs (mailcoord-*, run*) and non-interrupted threads
        //    skip sidebar_rev/jump_rev while keeping PB_* bits synced; interrupted threads MUST bump both.
        let status_before = visible::status(&s, "t1");
        let (sr, jr) = (s.sidebar_rev, s.jump_rev);
        s.apply(&serde_json::json!({"$":"SettingSet","key":"sidebar.cut.mailcoord-b1-1","value":"1","at":38}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"carry.wait.mailcoord-b1-1","value":"1","at":39}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"sidebar.cut.t1","value":"1","at":40}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"carry.wait.t1","value":"1","at":41}));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr, jr), "sidebar.cut/carry.wait on hidden or non-interrupted threads must not bump sidebar/jump rev");
        assert_eq!(visible::status(&s, "t1"), status_before, "non-interrupted thread status unchanged");
        // Now interrupt t1 -> clearing carry.wait / sidebar.cut on an interrupted thread MUST bump sidebar_rev & jump_rev.
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"t1","state":"interrupted","at":42}));
        assert_eq!(visible::status(&s, "t1"), "running", "PB_CARRY_WAIT bit was still synced while t1 was idle");
        let (sr_int, jr_int) = (s.sidebar_rev, s.jump_rev);
        s.apply(&serde_json::json!({"$":"SettingSet","key":"carry.wait.t1","value":"","at":43}));
        assert_ne!(s.sidebar_rev, sr_int, "clearing carry.wait on interrupted thread must bump sidebar_rev");
        assert_ne!(s.jump_rev, jr_int, "clearing carry.wait on interrupted thread must bump jump_rev");
        assert_eq!(visible::status(&s, "t1"), "cut");
        let (sr_cut, jr_cut) = (s.sidebar_rev, s.jump_rev);
        s.apply(&serde_json::json!({"$":"SettingSet","key":"sidebar.cut.t1","value":"","at":44}));
        assert_ne!(s.sidebar_rev, sr_cut, "clearing sidebar.cut on interrupted thread must bump sidebar_rev");
        assert_ne!(s.jump_rev, jr_cut, "clearing sidebar.cut on interrupted thread must bump jump_rev");
        assert_eq!(visible::status(&s, "t1"), "interrupted");
        s.apply(&serde_json::json!({"$":"TaskStateSet","task":"task1","state":"done","summary":"ok","at":38}));
        assert_ne!(s.sidebar_rev, sr, "TaskStateSet Running->Done must bump sidebar_rev");
        assert_ne!(s.jump_rev, jr, "TaskStateSet Running->Done must bump jump_rev");

        // 6. Bot thread assistant MessagePosted (when not asking) skips sidebar_rev, while user MessagePosted bumps it.
        let (sr, jr) = (s.sidebar_rev, s.jump_rev);
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"tb","msg":"ba1","role":"assistant","text":"reply","at":39}));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr, jr), "bot assistant MessagePosted must not bump sidebar/jump rev");
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"tb","msg":"bu1","role":"user","text":"hey","at":40}));
        assert_ne!(s.sidebar_rev, sr, "bot user MessagePosted updates activity and must bump sidebar_rev");

        // 7. BotSet and sidebar.visit.* do not bump chats_rev, while chat thread creation does.
        let cr = s.chats_rev;
        s.apply(&serde_json::json!({"$":"SettingSet","key":"sidebar.visit.p1","value":"50","at":50}));
        s.apply(&serde_json::json!({"$":"BotSet","id":"b2","name":"Helper","thread":"tb2","look":1,"persona":"","at":51}));
        assert_eq!(s.chats_rev, cr, "sidebar.visit.* and BotSet must not bump chats_rev");
        s.apply(&serde_json::json!({"$":"ThreadCreated","id":"chat1","project":"chats","title":"Quick","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":52}));
        assert_ne!(s.chats_rev, cr, "creating a Quick Chat must bump chats_rev");

        // 8. MessagePosted(role == "assistant") on running thread with active todo step skips sidebar_rev
        //    when autosettle_unread does not flip, but bumps when detail changes (no todo step).
        s.apply(&serde_json::json!({"$":"ThreadCreated","id":"trun","project":"p1","title":"Runner","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":60}));
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"trun","state":"running","at":61}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"todos.trun","value":"[{\"text\":\"Step 1\",\"form\":\"Running step 1\",\"status\":\"in_progress\"}]","at":62}));
        // First assistant message flips autosettle_unread from false -> true, so sidebar_rev MUST bump.
        let sr = s.sidebar_rev;
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"trun","msg":"rm1","role":"assistant","text":"first reply","at":63}));
        assert_ne!(s.sidebar_rev, sr, "first assistant reply flipping autosettle_unread must bump sidebar_rev");
        // Second assistant message while running with active todo step: unread stays true, todo step unchanged -> skip!
        let sr = s.sidebar_rev;
        assert!(has_in_progress_todo(&s, "trun"));
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"trun","msg":"rm2","role":"assistant","text":"second reply","at":64}));
        assert_eq!(s.sidebar_rev, sr, "running thread with active todo step must skip sidebar_rev when unread does not flip");
        // Clear todo step: now assistant reply changes detail -> MUST bump sidebar_rev!
        s.apply(&serde_json::json!({"$":"SettingSet","key":"todos.trun","value":"","at":65}));
        let sr = s.sidebar_rev;
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"trun","msg":"rm3","role":"assistant","text":"brand new detail line","at":66}));
        assert_ne!(s.sidebar_rev, sr, "running thread without todo whose detail changes must bump sidebar_rev");

        // 9. Live swarm member assistant MessagePosted: non-leading worker skips sidebar_rev while swarm_detail is unchanged.
        s.apply(&serde_json::json!({"$":"ThreadCreated","id":"sw1","project":"p1","title":"lead · task","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":70}));
        s.apply(&serde_json::json!({"$":"ThreadCreated","id":"sw2","project":"p1","title":"worker · task","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":69}));
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"sw1","state":"running","at":71}));
        s.apply(&serde_json::json!({"$":"TurnChanged","thread":"sw2","state":"running","at":70}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"todos.sw1","value":"[{\"text\":\"Lead\",\"form\":\"Leading\",\"status\":\"in_progress\"}]","at":72}));
        s.apply(&serde_json::json!({"$":"RoomSet","id":"swroom","name":"Swarm","kind":"swarm","project":"p1","state":"active","members":"thread:sw1\nthread:sw2","at":72}));
        // Seed sw2 unread once
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"sw2","msg":"sw2_m1","role":"assistant","text":"worker init","at":73}));
        let sr = s.sidebar_rev;
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"sw2","msg":"sw2_m2","role":"assistant","text":"worker update","at":74}));
        assert_eq!(s.sidebar_rev, sr, "non-leading live swarm member assistant post must skip sidebar_rev");

        // 10. PebbleIndex::project_best_live tracks exact max (activity, id) across updates, archive, and delete.
        assert_eq!(s.pebble.project_best_live("p1"), Some("sw1"));
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"t1","msg":"u99","role":"user","text":"bump","at":999}));
        assert_eq!(s.pebble.project_best_live("p1"), Some("t1"));
        s.apply(&serde_json::json!({"$":"ThreadDeleted","id":"t1","at":1000}));
        assert_eq!(s.pebble.project_best_live("p1"), None, "deleting the best thread invalidates cache for safe fallback");

        // 11. Assistant MessagePosted never bumps jump_rev; system MessagePosted skips both sidebar_rev and jump_rev;
        //     autosettle.output.*/autosettle.read.*/sidebar.wait.* never bump jump_rev.
        s.apply(&serde_json::json!({"$":"ThreadCreated","id":"tj","project":"p1","title":"JumpTest","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1010}));
        let (sr, jr) = (s.sidebar_rev, s.jump_rev);
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"tj","msg":"sys1","role":"system","text":"sys note","at":1011}));
        assert_eq!((s.sidebar_rev, s.jump_rev), (sr, jr), "system MessagePosted must not bump sidebar_rev or jump_rev");
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"tj","msg":"ast1","role":"assistant","text":"assistant reply","at":1012}));
        assert_ne!(s.sidebar_rev, sr, "assistant MessagePosted on visible thread bumps sidebar_rev");
        assert_eq!(s.jump_rev, jr, "assistant MessagePosted must not bump jump_rev");
        s.apply(&serde_json::json!({"$":"SettingSet","key":"autosettle.output.tj","value":"1012","at":1012}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"autosettle.read.tj","value":"1013","at":1013}));
        s.apply(&serde_json::json!({"$":"SettingSet","key":"sidebar.wait.p1","value":"fab|1010|2000","at":1013}));
        assert_eq!(s.jump_rev, jr, "autosettle.output/read and sidebar.wait must not bump jump_rev");
        s.apply(&serde_json::json!({"$":"MessagePosted","thread":"tj","msg":"usr1","role":"user","text":"hello","at":1014}));
        assert_ne!(s.jump_rev, jr, "user MessagePosted updates activity and must bump jump_rev");
    }

    /// docs/SWARM.md, "Existing threads": such a thread is a row of its project again once it is out of a live swarm; one started for a swarm stays with it.
    #[test]
    fn an_existing_thread_is_back_in_its_projects_list_when_its_swarm_is_over() {
        use serde_json::json;
        let mut s = State::new();
        s.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/r","at":1}));
        for t in ["t1", "t2", "t3"] { s.apply(&json!({"$":"ThreadCreated","id":t,"project":"p1","title":t,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})); }
        let room = |id: &str, ms: &str, state: &str, at: u64| json!({"$":"RoomSet","id":id,"name":id,"members":ms,"kind":"swarm","project":"p1","state":state,"at":at});
        let joins = |id: &str, t: &str, at: u64| json!({"$":"SettingSet","key":format!("room.member.{id}.thread:{t}"),"value":json!({"name":t,"adopted":at}).to_string(),"at":at});
        let of = |s: &State, t: &str| s.swarm_of.get(t).cloned().unwrap_or_default();
        s.apply(&room("r1", "thread:t1\nthread:t2", "", 10)); s.apply(&joins("r1", "t1", 10));
        assert_eq!((of(&s, "t1"), of(&s, "t2")), ("r1".into(), "r1".into())); assert_eq!((visible::joined_at(&s, "t1"), visible::joined_at(&s, "t2"), visible::joined_at(&s, "t3")), (10, 0, 0));
        s.apply(&room("r1", "thread:t1\nthread:t2", "paused", 11)); assert_eq!(of(&s, "t1"), "r1", "a paused swarm is live");
        let sr = s.sidebar_rev; s.apply(&room("r1", "thread:t1\nthread:t2", "done", 12));
        assert_eq!((of(&s, "t1"), of(&s, "t2")), (String::new(), "r1".into())); assert_ne!(s.sidebar_rev, sr); assert_eq!(visible::joined_at(&s, "t1"), 0);
        // in another swarm since: a later word on the old one takes nothing from it
        s.apply(&room("r2", "thread:t1\nthread:t3", "", 13)); s.apply(&joins("r2", "t1", 13)); s.apply(&joins("r2", "t3", 13));
        s.apply(&room("r1", "thread:t1\nthread:t2", "stopped", 14)); assert_eq!(of(&s, "t1"), "r2"); s.apply(&json!({"$":"RoomDeleted","id":"r1","at":15})); assert_eq!((of(&s, "t1"), of(&s, "t2")), ("r2".into(), String::new()));
        // removed from a live one
        s.apply(&room("r2", "thread:t1", "", 16)); assert_eq!((of(&s, "t1"), of(&s, "t3")), ("r2".into(), String::new()));
    }

    #[test]
    fn sidebar_rev_skips_idle_bot_room_post_and_noop_running_assistant() {
        use serde_json::json;
        let mut s = State::new();
        s.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/r","at":1}));
        s.apply(&json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tb1","at":1}));
        s.apply(&json!({"$":"ThreadCreated","id":"tb1","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}));
        s.apply(&json!({"$":"RoomSet","id":"r1","name":"General","members":"b1","at":1}));
        s.apply(&json!({"$":"RoomSet","id":"sw1","name":"Swarm","members":"thread:t1","kind":"swarm","project":"p1","state":"","at":1}));
        s.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Work","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
        s.apply(&json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"Deleted","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
        s.apply(&json!({"$":"ThreadDeleted","id":"t2","at":3}));

        // 1. RoomPosted by idle bot in non-swarm room does NOT bump sidebar_rev.
        let sr = s.sidebar_rev;
        s.apply(&json!({"$":"RoomPosted","room":"r1","id":"rp1","from":"b1","text":"hi","at":10}));
        assert_eq!(s.sidebar_rev, sr, "RoomPosted by idle bot in non-swarm room must not bump sidebar_rev");

        // 2. RoomPosted by RUNNING bot in non-swarm room DOES bump sidebar_rev ("working" -> "talking").
        s.apply(&json!({"$":"TurnChanged","thread":"tb1","state":"running","at":11}));
        let sr = s.sidebar_rev;
        s.apply(&json!({"$":"RoomPosted","room":"r1","id":"rp2","from":"b1","text":"working","at":12}));
        assert_ne!(s.sidebar_rev, sr, "RoomPosted by running bot must bump sidebar_rev");

        // 3. RoomPosted in swarm room DOES bump sidebar_rev.
        let sr = s.sidebar_rev;
        s.apply(&json!({"$":"RoomPosted","room":"sw1","id":"rp3","from":"person","text":"go","at":13}));
        assert_ne!(s.sidebar_rev, sr, "RoomPosted in swarm room must bump sidebar_rev");

        // 4. MessagePosted(assistant) on running thread with unchanged preview skips sidebar_rev,
        //    while a preview-changing reply bumps it.
        s.apply(&json!({"$":"ThreadCreated","id":"t3","project":"p1","title":"Run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":14}));
        s.apply(&json!({"$":"TurnChanged","thread":"t3","state":"running","at":15}));
        // Seed unread once
        s.apply(&json!({"$":"MessagePosted","thread":"t3","msg":"m0","role":"assistant","text":"","at":16}));
        let sr = s.sidebar_rev;
        s.apply(&json!({"$":"MessagePosted","thread":"t3","msg":"m1","role":"assistant","text":"","at":17}));
        assert_eq!(s.sidebar_rev, sr, "empty assistant MessagePosted on running thread must not bump sidebar_rev");
        s.apply(&json!({"$":"MessagePosted","thread":"t3","msg":"m2","role":"assistant","text":"First line","at":18}));
        assert_ne!(s.sidebar_rev, sr, "preview-changing assistant MessagePosted on running thread must bump sidebar_rev");
        let sr = s.sidebar_rev;
        s.apply(&json!({"$":"MessagePosted","thread":"t3","msg":"m3","role":"assistant","text":"First line\nsecond line","at":19}));
        assert_eq!(s.sidebar_rev, sr, "same-first-line assistant MessagePosted on running thread must not bump sidebar_rev");

        // 5. MessagePosted(assistant) and TurnChanged on deleted thread skip sidebar_rev.
        let sr = s.sidebar_rev;
        s.apply(&json!({"$":"MessagePosted","thread":"t2","msg":"md1","role":"assistant","text":"late","at":20}));
        s.apply(&json!({"$":"TurnChanged","thread":"t2","state":"completed","at":21}));
        assert_eq!(s.sidebar_rev, sr, "events on deleted thread must not bump sidebar_rev");
    }

    #[test]
    fn non_project_thread_events_keep_proj_sidebar_global_rev_warm() {
        use serde_json::json;
        let mut s = State::new();
        s.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/r1","at":1}));
        s.apply(&json!({"$":"ProjectCreated","id":"p2","title":"P2","root":"/r2","at":2}));
        s.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Work 1","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3}));
        s.apply(&json!({"$":"ThreadCreated","id":"t2","project":"p2","title":"Work 2","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":4}));
        // Non-project threads: bot thread, scratch thread, mail-run thread, PB_RUN thread
        s.apply(&json!({"$":"ThreadCreated","id":"tb","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":5}));
        s.apply(&json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tb","look":0,"persona":"","at":5}));
        s.apply(&json!({"$":"ThreadCreated","id":"ts","project":"","title":"Scratch note","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":6}));
        s.apply(&json!({"$":"ThreadCreated","id":"mailcoord-b1-1","project":"","title":"Mail run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":7}));
        s.apply(&json!({"$":"ThreadCreated","id":"run_1","project":"","title":"Routine run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":8}));
        assert!(s.apply(&json!({"$":"RunSet","thread":"run_1","bot":"b1","conv":"routine:r1","mail":"","at":8})));

        let g0 = s.proj_sidebar_global_rev;
        let p1_0 = s.proj_sidebar_rev("p1");
        let p2_0 = s.proj_sidebar_rev("p2");
        let empty_0 = s.proj_sidebar_rev("");

        // 1. Events on bot thread (`tb`, project == "") must NOT bump global rev or real projects,
        //    and MUST bump the `""` key.
        s.apply(&json!({"$":"TurnChanged","thread":"tb","state":"running","at":10}));
        s.apply(&json!({"$":"MessagePosted","thread":"tb","msg":"bm1","role":"user","text":"hey bub","at":11}));
        s.apply(&json!({"$":"PendingChanged","thread":"tb","count":1,"at":12}));
        s.apply(&json!({"$":"AskOpened","id":"ask_b","thread":"tb","prompt":"ok?","at":13}));
        s.apply(&json!({"$":"TurnQueued","thread":"tb","msg":"q1","text":"queued","at":14}));
        s.apply(&json!({"$":"QueueTaken","thread":"tb","at":15}));
        s.apply(&json!({"$":"SettingSet","key":"todos.tb","value":"[{\"text\":\"do\",\"status\":\"in_progress\"}]","at":16}));
        s.apply(&json!({"$":"SettingSet","key":"bg.tb","value":"b1\trunning","at":17}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "bot thread events must not bump proj_sidebar_global_rev");
        assert_eq!(s.proj_sidebar_rev("p1"), p1_0, "bot thread events must not bump p1");
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0, "bot thread events must not bump p2");
        assert!(s.proj_sidebar_rev("") > empty_0, "bot thread events must bump '' key");

        // 2. Events on scratch thread (`ts`, project == "") must NOT bump global rev or real projects.
        let empty_1 = s.proj_sidebar_rev("");
        s.apply(&json!({"$":"MessagePosted","thread":"ts","msg":"sm1","role":"user","text":"note","at":20}));
        s.apply(&json!({"$":"TurnChanged","thread":"ts","state":"running","at":21}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "scratch thread events must not bump proj_sidebar_global_rev");
        assert_eq!(s.proj_sidebar_rev("p1"), p1_0);
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);
        assert!(s.proj_sidebar_rev("") > empty_1, "scratch thread events must bump '' key");

        // 3. Events on hidden mail-run (`mailcoord-b1-1`) and PB_RUN (`run_1`) must NOT bump global rev OR `""`.
        let empty_2 = s.proj_sidebar_rev("");
        s.apply(&json!({"$":"MessagePosted","thread":"mailcoord-b1-1","msg":"mm1","role":"user","text":"mail","at":22}));
        s.apply(&json!({"$":"TurnChanged","thread":"mailcoord-b1-1","state":"running","at":23}));
        s.apply(&json!({"$":"MessagePosted","thread":"run_1","msg":"rm1","role":"user","text":"run","at":24}));
        s.apply(&json!({"$":"TurnChanged","thread":"run_1","state":"running","at":25}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "hidden run events must not bump proj_sidebar_global_rev");
        assert_eq!(s.proj_sidebar_rev(""), empty_2, "hidden run events must not bump '' key");
        assert_eq!(s.proj_sidebar_rev("p1"), p1_0);
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);

        // 4. ThreadProjectSet moving `ts` from `""` -> `"p1"` must NOT bump global rev,
        //    must bump `""` and `"p1"`, and must leave `"p2"` untouched.
        s.apply(&json!({"$":"ThreadProjectSet","id":"ts","project":"p1","at":30}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "ThreadProjectSet from '' to p1 must not bump global rev");
        assert!(s.proj_sidebar_rev("") > empty_2);
        assert!(s.proj_sidebar_rev("p1") > p1_0);
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);

        // 5. Per-project `sidebar.visit.<pid>` bumps only that project, not global rev.
        let p1_1 = s.proj_sidebar_rev("p1");
        s.apply(&json!({"$":"SettingSet","key":"sidebar.visit.p1","value":"100","at":35}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "sidebar.visit.p1 must not bump global rev");
        assert!(s.proj_sidebar_rev("p1") > p1_1);
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);

        // 6. Per-project `sidebar.fold.<pid>` bumps only that project; global settings (`sidebar.attention`, `sidebar.group.name.*`) still bump global rev.
        s.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":40}));
        assert!(s.proj_sidebar_global_rev > g0, "sidebar.attention must bump proj_sidebar_global_rev");
        let g1 = s.proj_sidebar_global_rev;
        let p1_2 = s.proj_sidebar_rev("p1");
        s.apply(&json!({"$":"SettingSet","key":"sidebar.fold.p1","value":"1","at":41}));
        assert_eq!(s.proj_sidebar_global_rev, g1, "per-project sidebar.fold.<pid> must not bump proj_sidebar_global_rev");
        assert!(s.proj_sidebar_rev("p1") > p1_2, "sidebar.fold.p1 must bump p1 rev");
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0, "sidebar.fold.p1 must not bump p2 rev");
        s.apply(&json!({"$":"SettingSet","key":"sidebar.group.name.g1","value":"Hardware","at":42}));
        assert!(s.proj_sidebar_global_rev > g1, "sidebar.group.name.* must bump proj_sidebar_global_rev");
    }

    #[test]
    fn alert_launch_room_posted_and_workset_preserve_proj_sidebar_global_rev() {
        use serde_json::json;
        let mut s = State::new();
        s.lean = true;
        s.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/p1","at":1}));
        s.apply(&json!({"$":"ProjectCreated","id":"p2","title":"P2","root":"/p2","at":1}));
        s.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":2}));
        s.apply(&json!({"$":"RoomSet","id":"r1","name":"general","at":2}));

        let sr0 = s.sidebar_rev;
        let g0 = s.proj_sidebar_global_rev;
        let p1_0 = s.proj_sidebar_rev("p1");
        let p2_0 = s.proj_sidebar_rev("p2");

        // 1. `alert.*` is push-notification state only: must NOT bump sidebar_rev or proj_sidebar_global_rev.
        s.apply(&json!({"$":"SettingSet","key":"alert.t1","value":"done\tturn-t1\tm1\t10.1\t","at":10}));
        assert_eq!(s.sidebar_rev, sr0, "alert.* must not bump sidebar_rev");
        assert_eq!(s.proj_sidebar_global_rev, g0, "alert.* must not bump proj_sidebar_global_rev");
        assert_eq!(s.proj_sidebar_rev("p1"), p1_0);
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);

        // 2. `launch.<tid>`, `WorkSet`, `ThreadWoke`, `ThreadLaunched` only bump that thread's project.
        s.apply(&json!({"$":"SettingSet","key":"launch.t1","value":"1bot","at":11}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "launch.<tid> must not bump proj_sidebar_global_rev");
        assert!(s.proj_sidebar_rev("p1") > p1_0);
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);
        let p1_1 = s.proj_sidebar_rev("p1");

        s.apply(&json!({"$":"WorkSet","thread":"t1","kind":"bg","rows":"j1\trunning","at":12}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "WorkSet must not bump proj_sidebar_global_rev");
        assert!(s.proj_sidebar_rev("p1") > p1_1);
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);
        let p1_2 = s.proj_sidebar_rev("p1");

        s.apply(&json!({"$":"ThreadWoke","id":"t1","at":13}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "ThreadWoke must not bump proj_sidebar_global_rev");
        assert!(s.proj_sidebar_rev("p1") > p1_2);
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);

        // 3. Non-swarm `RoomPosted` must NOT bump `proj_sidebar_global_rev`.
        s.apply(&json!({"$":"RoomPosted","room":"r1","msg":"rm1","from":"bot","text":"hello","at":14}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "non-swarm RoomPosted must not bump proj_sidebar_global_rev");
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);
    }

    #[test]
    fn packed_settings_are_the_same_settings() {
        let mut st = State::default();
        for i in 0..5_000u32 { st.settings.insert(format!("k.{}", i.wrapping_mul(2_654_435_761)), i.to_string()); }
        for i in 0..2_500u32 { st.settings.remove(&format!("k.{}", i.wrapping_mul(2_654_435_761))); }
        let before = serde_json::to_string(&st).unwrap();
        st.pack_settings();
        assert_eq!(serde_json::to_string(&st).unwrap(), before);
        st.settings.insert("k.new".into(), "1".into());
        assert_eq!((st.settings.len(), st.settings.get("k.new").map(String::as_str)), (2_501, Some("1")));
    }
    #[test]
    fn trim_cold_run_settings_handles_timestamp_mail_run_ids() {
        use serde_json::json;
        let mut s = State::new();
        s.lean = true;
        let run_id = "run1766700000-42";
        s.apply(&json!({"$":"ThreadCreated","id":run_id,"project":"","title":"Mail run","at":100}));
        s.apply(&json!({"$":"SettingSet","key":format!("mail.private.owner.{run_id}"),"value":"b1","at":101}));
        s.apply(&json!({"$":"SettingSet","key":format!("liveness.{run_id}"),"value":"100\t0\t0\tok","at":102}));
        s.apply(&json!({"$":"SettingSet","key":format!("autosettle.output.{run_id}"),"value":"m1","at":103}));

        let cold_runs: HashSet<String> = [run_id.to_string()].into_iter().collect();
        s.trim_cold_run_settings(&cold_runs);
        assert!(s.settings.contains_key(&format!("mail.private.owner.{run_id}")), "mail.private.owner.* must be kept");
        assert!(!s.settings.contains_key(&format!("liveness.{run_id}")), "liveness for run<ts>-<seq> must be trimmed");
        assert!(!s.settings.contains_key(&format!("autosettle.output.{run_id}")), "autosettle.output for run<ts>-<seq> must be trimmed");
    }

    #[test]
    fn p0_1_project_summary_and_scoped_sidebar_events_do_not_wipe_global_rev() {
        use serde_json::json;
        let mut s = State::new();
        s.lean = true;
        s.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Backplane","root":"/home/user/bp","at":1}));
        s.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Other","root":"/home/user/other","at":1}));
        s.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":2}));
        s.apply(&json!({"$":"ThreadCreated","id":"t2","project":"p2","title":"T2","at":2}));
        s.apply(&json!({"$":"ThreadCreated","id":"sw1","project":"p1","title":"Swarm worker","at":2}));

        // 1. `SettingSet summary.<project_id>` (53x/40min in live traces) must bump ONLY p1's rev,
        // NEVER proj_sidebar_global_rev, plan_rev, jump_rev, or projects_non_swarm_rev.
        let g0 = s.proj_sidebar_global_rev;
        let p1_0 = s.proj_sidebar_rev("p1");
        let p2_0 = s.proj_sidebar_rev("p2");
        let plan0 = s.plan_rev;
        let jump0 = s.jump_rev;
        let pns0 = s.projects_non_swarm_rev;
        s.apply(&json!({"$":"SettingSet","key":"summary.p1","value":"Working on perf","at":10}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "summary.<pid> must not bump proj_sidebar_global_rev");
        assert!(s.proj_sidebar_rev("p1") > p1_0, "summary.<pid> must bump p1 rev");
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0, "summary.<pid> must not bump p2 rev");
        assert_eq!(s.plan_rev, plan0, "summary.<pid> must not bump plan_rev");
        assert_eq!(s.jump_rev, jump0, "summary.<pid> must not bump jump_rev");
        assert_eq!(s.projects_non_swarm_rev, pns0, "summary.<pid> must not bump projects_non_swarm_rev");

        // 2. Per-thread settings: sidebar.looked.<tid>, sidebar.hide.<tid>, thread.tree.<tid>, sidebar.folder.of.<tid>
        for (i, (k, v)) in [
            ("sidebar.looked.t1", "11"),
            ("sidebar.hide.t1", "12"),
            ("thread.tree.t1", "1"),
            ("sidebar.folder.of.t1", "f1"),
        ].into_iter().enumerate() {
            let p1_b = s.proj_sidebar_rev("p1");
            s.apply(&json!({"$":"SettingSet","key":k,"value":v,"at":20 + i as u64}));
            assert_eq!(s.proj_sidebar_global_rev, g0, "{k} must not bump proj_sidebar_global_rev");
            assert!(s.proj_sidebar_rev("p1") > p1_b, "{k} must bump p1 rev");
            assert_eq!(s.proj_sidebar_rev("p2"), p2_0, "{k} must not bump p2 rev");
        }

        // 3. Per-project settings: sidebar.pin/fold/wait/archived/group/folder.<pid>
        for (i, (k, v)) in [
            ("sidebar.pin.p1", "30"),
            ("sidebar.fold.p1", "31"),
            ("sidebar.wait.p1", "fab|32|99"),
            ("sidebar.archived.p1", "33"),
            ("sidebar.group.p1", "g1"),
            ("sidebar.folder.p1", "f1"),
        ].into_iter().enumerate() {
            let p1_b = s.proj_sidebar_rev("p1");
            let j_b = s.jump_rev;
            let pns_b = s.projects_non_swarm_rev;
            s.apply(&json!({"$":"SettingSet","key":k,"value":v,"at":30 + i as u64}));
            assert_eq!(s.proj_sidebar_global_rev, g0, "{k} must not bump proj_sidebar_global_rev");
            assert!(s.proj_sidebar_rev("p1") > p1_b, "{k} must bump p1 rev");
            assert_eq!(s.proj_sidebar_rev("p2"), p2_0, "{k} must not bump p2 rev");
            assert_eq!(s.jump_rev, j_b, "{k} must not bump jump_rev");
            assert_eq!(s.projects_non_swarm_rev, pns_b, "{k} must not bump projects_non_swarm_rev");
        }

        // 4. Non-swarm RoomSet / RoomDeleted must NOT bump global rev, non_swarm_sidebar_rev,
        // projects_non_swarm_rev, plan_rev, or jump_rev.
        let ns0 = s.non_swarm_sidebar_rev;
        let pns1 = s.projects_non_swarm_rev;
        let pl1 = s.plan_rev;
        let j1 = s.jump_rev;
        s.apply(&json!({"$":"RoomSet","id":"r_plain","name":"General","members":"b1","at":40}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "non-swarm RoomSet must not bump global rev");
        assert_eq!(s.non_swarm_sidebar_rev, ns0, "non-swarm RoomSet must not bump non_swarm_sidebar_rev");
        assert_eq!(s.projects_non_swarm_rev, pns1, "non-swarm RoomSet must not bump projects_non_swarm_rev");
        assert_eq!(s.plan_rev, pl1, "non-swarm RoomSet must not bump plan_rev");
        assert_eq!(s.jump_rev, j1, "non-swarm RoomSet must not bump jump_rev");

        s.apply(&json!({"$":"RoomDeleted","id":"r_plain","at":41}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "non-swarm RoomDeleted must not bump global rev");
        assert_eq!(s.non_swarm_sidebar_rev, ns0, "non-swarm RoomDeleted must not bump non_swarm_sidebar_rev");
        assert_eq!(s.projects_non_swarm_rev, pns1, "non-swarm RoomDeleted must not bump projects_non_swarm_rev");
        assert_eq!(s.plan_rev, pl1, "non-swarm RoomDeleted must not bump plan_rev");
        assert_eq!(s.jump_rev, j1, "non-swarm RoomDeleted must not bump jump_rev");

        // 5. Single-project swarm RoomSet / RoomDeleted bump ONLY p1, NOT global rev or p2.
        let p1_sw = s.proj_sidebar_rev("p1");
        s.apply(&json!({"$":"RoomSet","id":"r_sw","name":"Swarm","kind":"swarm","project":"p1","state":"active","members":"thread:sw1","at":42}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "single-project swarm RoomSet must not bump global rev");
        assert!(s.proj_sidebar_rev("p1") > p1_sw, "swarm RoomSet must bump p1 rev");
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0, "swarm RoomSet must not bump p2 rev");
        let p1_sw2 = s.proj_sidebar_rev("p1");
        s.apply(&json!({"$":"RoomDeleted","id":"r_sw","at":43}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "single-project swarm RoomDeleted must not bump global rev");
        assert!(s.proj_sidebar_rev("p1") > p1_sw2, "swarm RoomDeleted must bump p1 rev");
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0, "swarm RoomDeleted must not bump p2 rev");

        // 6. Single-project ProjectOrdered bumps ONLY p1, NOT global rev or p2.
        let p1_ord = s.proj_sidebar_rev("p1");
        s.apply(&json!({"$":"ProjectOrdered","id":"p1","key":"a0","at":45}));
        assert_eq!(s.proj_sidebar_global_rev, g0, "ProjectOrdered must not bump global rev");
        assert!(s.proj_sidebar_rev("p1") > p1_ord);
        assert_eq!(s.proj_sidebar_rev("p2"), p2_0);

        // 7. Global keys (`sidebar.looked.since`, `sidebar.group.name.*`) still bump global rev.
        s.apply(&json!({"$":"SettingSet","key":"sidebar.looked.since","value":"50","at":50}));
        assert!(s.proj_sidebar_global_rev > g0, "sidebar.looked.since must bump global rev");
        let g1 = s.proj_sidebar_global_rev;
        s.apply(&json!({"$":"SettingSet","key":"sidebar.group.name.g1","value":"Hardware","at":51}));
        assert!(s.proj_sidebar_global_rev > g1, "sidebar.group.name.* must bump global rev");
    }

    #[test]
    fn bots_meta_rev_join_topo_and_tree_rev_scoping() {
        use serde_json::json;
        let mut s = State::new();
        s.lean = true;
        s.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/p1","at":1}));
        s.apply(&json!({"$":"ProjectCreated","id":"p2","title":"P2","root":"/p2","at":1}));
        s.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":2}));

        // 1. bots_meta_rev ignores unrelated enrich settings and routine ticks, bumps on bot/uber/conflict events.
        let bm0 = s.bots_meta_rev;
        let er0 = s.enrich_rev;
        for (k, v) in [
            ("home.at", "desk"),
            ("home.moving", "1"),
            ("bot.tools.b1", "allow"),
            ("machine.steps.hide.m1", "1"),
            ("alwayson.boat", "1"),
        ] {
            s.apply(&json!({"$":"SettingSet","key":k,"value":v,"at":10}));
        }
        assert!(s.enrich_rev > er0, "enrich_rev should bump on home/bot.tools settings");
        assert_eq!(s.bots_meta_rev, bm0, "bots_meta_rev must NOT bump on home/bot.tools/machine.steps settings");
        s.apply(&json!({"$":"RoutineFired","id":"r1","bot":"b1","at":11}));
        assert_eq!(s.bots_meta_rev, bm0, "RoutineFired must not bump bots_meta_rev");

        s.apply(&json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tb1","at":12}));
        assert!(s.bots_meta_rev > bm0, "BotSet must bump bots_meta_rev");
        let bm1 = s.bots_meta_rev;
        s.apply(&json!({"$":"UberSet","bot":"b1","uid":"u1","at":13}));
        assert!(s.bots_meta_rev > bm1, "UberSet must bump bots_meta_rev");
        let bm2 = s.bots_meta_rev;
        s.apply(&json!({"$":"SettingSet","key":"uber.r.u1.memx:k1","value":"conflict","at":14}));
        assert!(s.bots_meta_rev > bm2, "uber.r.*.memx:* must bump bots_meta_rev");
        let bm3 = s.bots_meta_rev;
        s.apply(&json!({"$":"BotDeleted","id":"b1","at":15}));
        assert!(s.bots_meta_rev > bm3, "BotDeleted must bump bots_meta_rev");

        // 2. join_topo_rev vs proj_join_rev split.
        let topo0 = s.join_topo_rev;
        let pj1_0 = s.proj_join_rev("p1");
        let pj2_0 = s.proj_join_rev("p2");
        s.apply(&json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"T2","at":20}));
        assert_eq!(s.join_topo_rev, topo0, "local ThreadCreated must not bump join_topo_rev");
        assert!(s.proj_join_rev("p1") > pj1_0, "ThreadCreated must bump p1 proj_join_rev");
        assert_eq!(s.proj_join_rev("p2"), pj2_0, "ThreadCreated on p1 must not bump p2 proj_join_rev");
        let pj1_1 = s.proj_join_rev("p1");
        s.apply(&json!({"$":"ThreadProjectSet","id":"t2","project":"p2","at":21}));
        assert_eq!(s.join_topo_rev, topo0, "ThreadProjectSet must not bump join_topo_rev");
        assert!(s.proj_join_rev("p1") > pj1_1 && s.proj_join_rev("p2") > pj2_0, "ThreadProjectSet must bump both projects");
        s.apply(&json!({"$":"SettingSet","key":"project.link.p1","value":"k1","at":22}));
        assert!(s.join_topo_rev > topo0, "project.link.* must bump join_topo_rev");

        // 3. tree_rev skips non-tree ThreadCreated/ThreadDeleted, bumps on parented threads.
        let tr0 = s.tree_rev;
        s.apply(&json!({"$":"ThreadCreated","id":"t_plain","project":"p1","title":"Plain","at":30}));
        s.apply(&json!({"$":"ThreadDeleted","id":"t_plain","at":31}));
        assert_eq!(s.tree_rev, tr0, "non-tree ThreadCreated/ThreadDeleted must not bump tree_rev");
        s.apply(&json!({"$":"ThreadParentSet","id":"t2","parent":"t1","at":32}));
        assert!(s.tree_rev > tr0, "ThreadParentSet must bump tree_rev");
        let tr1 = s.tree_rev;
        s.apply(&json!({"$":"ThreadDeleted","id":"t1","at":33}));
        assert!(s.tree_rev > tr1, "deleting a parent thread must bump tree_rev");
    }
}
