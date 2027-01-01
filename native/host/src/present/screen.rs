//! The GPUI recent and plain-thread root. Borrows the state policies' lean fold; never replays or clones a log.
//! Approved differences for this slice: unread shown keys `bubHomes`, `online`, `version`, `error`,
//! `note`, `sel`, `making`, `lang`, `empty`, `older`, `settled`, `view`, `active`, `legacy`, `rowMenu`,
//! `removing`, `search`, `folders`, `tour`, `starNudge`, `find`, `island`, `islands`, `uber`, `hub`,
//! `hubs`, `usageMachines`, `found`, `tabs` are omitted. They belong to other clients/screens. Added beyond the JS answer (docs/ALWAYS-ON.md section 8):
//! `sections`, `jump`, `groupsTo`, `projectPage` (present/sections.rs).
//! Overlay is the same reduced root (without the aggregate's `machine` field on projects),
//! with its hub key/name. Unsupported targets/actions return None, so Routed supplies a retryable error.
use super::native_sidebar::{text, NativeSidebar};
use super::picker;
use crate::{hub::Hub, sidebar, state::State};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, sync::{Arc, OnceLock, Weak}};

/// Fine-grained stamp for `merged_projects_in` / `join_full_with_merged_reg`:
/// ignores high-frequency non-topology events (assistant messages, `ActivityLogged`, `UsageSet`, settings,
/// and hidden/scratch/chats/mail-run thread creations that `merged_projects_core` skips).
#[derive(Clone, Debug, PartialEq, Eq)]
struct JoinStateStamp {
    state_id: u64,
    ptr: usize,
    join_rev: u64,
    join_topo_rev: u64,
    projects: usize,
}
impl JoinStateStamp {
    fn of(st: &State) -> Self {
        Self {
            state_id: st.state_id.0,
            ptr: st as *const State as usize,
            join_rev: st.join_rev,
            join_topo_rev: st.join_topo_rev,
            projects: st.projects.len(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct JoinKey {
    st: JoinStateStamp,
    far: Vec<(String, JoinStateStamp)>,
    mirrors_ptr: usize,
    mirrors_gen: u64,
    here: String,
    registry_fp: u64,
    roots_gen: u64,
}
impl JoinKey {
    fn of(st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors, here: &str, registry_fp: u64) -> Self {
        Self {
            st: JoinStateStamp::of(st),
            far: far.iter().map(|(n, f)| (n.clone(), JoinStateStamp::of(f))).collect(),
            mirrors_ptr: m as *const crate::mirror::Mirrors as usize,
            mirrors_gen: m.generation(),
            here: here.to_string(),
            registry_fp,
            roots_gen: crate::mirror::roots_cache_gen(),
        }
    }
    /// True when project/mirror/remote topology is identical and only local per-project `join_rev` changed.
    fn same_local_topology(&self, other: &Self) -> bool {
        self.st.state_id == other.st.state_id
            && self.st.ptr == other.st.ptr
            && self.st.join_topo_rev == other.st.join_topo_rev
            && self.st.projects == other.st.projects
            && self.far == other.far
            && self.mirrors_ptr == other.mirrors_ptr
            && self.mirrors_gen == other.mirrors_gen
            && self.here == other.here
            && self.registry_fp == other.registry_fp
            && self.roots_gen == other.roots_gen
    }
}

struct SharedJoinEntry {
    key: JoinKey,
    join: Arc<super::merged::Join>,
    cm: Arc<super::merged::CachedMerged>,
    _reg_keep: Arc<Vec<super::merged::RegProject>>,
}

const SHARED_JOIN_CACHE_CAP: usize = 8;
static SHARED_JOIN_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<SharedJoinEntry>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg(test)]
static SHARED_JOIN_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
static SHARED_JOIN_INCR_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
pub(crate) fn shared_join_cache_hits() -> u64 { SHARED_JOIN_HITS.load(std::sync::atomic::Ordering::Relaxed) }
#[cfg(test)]
pub(crate) fn shared_join_incr_hits() -> u64 { SHARED_JOIN_INCR_HITS.load(std::sync::atomic::Ordering::Relaxed) }
#[cfg(test)]
pub(crate) fn shared_join_cache_clear() { SHARED_JOIN_CACHE.lock().unwrap().clear(); }

/// Shared thread-safe `Join` + `CachedMerged` lookup keyed by `JoinKey` (using the remote-only
/// registry fingerprint so `here`-only registry updates do not bust it). Shared across `Recent::view`,
/// `data::sidebar_sections_at`, and `data::with_far`.
pub(crate) fn shared_join_and_merged<'a>(
    st: &'a State,
    far: &[(String, &'a State)],
    m: &crate::mirror::Mirrors,
    reg: &Arc<Vec<super::merged::RegProject>>,
) -> (Arc<super::merged::Join>, Arc<super::merged::CachedMerged>, Option<Vec<super::merged::MergedProject<'a>>>) {
    let here = m.here();
    let reg_fp = crate::net::registry::remote_fingerprint(&here);
    let join_key = JoinKey::of(st, far, m, &here, reg_fp);
    enum LookupHit {
        Exact(Arc<super::merged::Join>, Arc<super::merged::CachedMerged>),
        Incremental(Arc<super::merged::Join>, Arc<super::merged::CachedMerged>),
    }
    let far_revs_ok = |e: &SharedJoinEntry| -> bool {
        !e.cm.has_multi_far_only
            || (e.cm.far_revs.len() == far.len()
                && e.cm.far_revs.iter().zip(far.iter()).all(|(&r, (_, f))| r == f.sidebar_rev))
    };
    let hit = SHARED_JOIN_CACHE.lock().ok().and_then(|mut guard| {
        if let Some(idx) = guard.iter().position(|e| e.key == join_key && far_revs_ok(e)) {
            let last = guard.len() - 1;
            if idx != last {
                let entry = guard.remove(idx);
                guard.push(entry);
            }
            let e = guard.last().unwrap();
            return Some(LookupHit::Exact(Arc::clone(&e.join), Arc::clone(&e.cm)));
        }
        // Incremental path: identical project/remote/mirror topology, only local thread membership changed.
        if let Some(idx) = guard.iter().rposition(|e| e.key.same_local_topology(&join_key) && far_revs_ok(e)) {
            let e = &guard[idx];
            return Some(LookupHit::Incremental(Arc::clone(&e.join), Arc::clone(&e.cm)));
        }
        None
    });
    match hit {
        Some(LookupHit::Exact(j, cm)) => {
            #[cfg(test)]
            SHARED_JOIN_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return (j, cm, None);
        }
        Some(LookupHit::Incremental(prev_j, prev_cm)) => {
            prof!("present.recent.join");
            let new_cm = Arc::new(prev_cm.update_dirty_local_projects(st, far, &here, reg));
            #[cfg(test)]
            SHARED_JOIN_INCR_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let evicted = SHARED_JOIN_CACHE.lock().ok().and_then(|mut guard| {
                let old = guard
                    .iter()
                    .rposition(|e| e.key == join_key || e.key.same_local_topology(&join_key))
                    .map(|pos| guard.remove(pos));
                guard.push(SharedJoinEntry {
                    key: join_key,
                    join: Arc::clone(&prev_j),
                    cm: Arc::clone(&new_cm),
                    _reg_keep: Arc::clone(reg),
                });
                if old.is_some() {
                    old
                } else if guard.len() > SHARED_JOIN_CACHE_CAP {
                    Some(guard.remove(0))
                } else {
                    None
                }
            });
            if let Some(old) = evicted {
                drop_off_thread(old);
            }
            return (prev_j, new_cm, None);
        }
        None => {}
    }
    prof!("present.recent.join");
    let (j, merged) = join_full_with_merged_reg(st, far, m, reg);
    let j_arc = Arc::new(j);
    let cm_arc = Arc::new(super::merged::CachedMerged::from_merged(&merged, st, far));
    // Re-read JoinKey after `join_full_with_merged_reg` so any cold `ORIGIN_CACHE`/`REPO_REL_CACHE`
    // population that bumped `roots_gen` is reflected in the cached key (preventing an immediate second miss).
    let fresh_join_key = JoinKey::of(st, far, m, &here, reg_fp);
    let evicted = SHARED_JOIN_CACHE.lock().ok().and_then(|mut guard| {
        if let Some(pos) = guard.iter().position(|e| e.key == fresh_join_key) {
            let old = guard.remove(pos);
            guard.push(SharedJoinEntry {
                key: fresh_join_key,
                join: Arc::clone(&j_arc),
                cm: Arc::clone(&cm_arc),
                _reg_keep: Arc::clone(reg),
            });
            return Some(old);
        }
        guard.push(SharedJoinEntry {
            key: fresh_join_key,
            join: Arc::clone(&j_arc),
            cm: Arc::clone(&cm_arc),
            _reg_keep: Arc::clone(reg),
        });
        if guard.len() > SHARED_JOIN_CACHE_CAP {
            Some(guard.remove(0))
        } else {
            None
        }
    });
    if let Some(old) = evicted {
        drop_off_thread(old);
    }
    (j_arc, cm_arc, Some(merged))
}

/// Fine-grained stamp for `InvariantEntry` and `SidebarSnap`:
/// ignores non-sidebar events (`ActivityLogged`, `UsageSet`, `TurnUsage`, `Todos*`, `turn.live.*`, `told.*`, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
struct StateStamp {
    ptr: usize,
    sidebar_rev: u64,
    projects: usize,
    threads: usize,
    rooms_nav: usize,
    bots_nav: usize,
}
impl StateStamp {
    fn of(st: &State) -> Self {
        Self {
            ptr: st as *const State as usize,
            sidebar_rev: st.sidebar_rev,
            projects: st.projects.len(),
            threads: st.threads.len(),
            rooms_nav: st.rooms_nav.len(),
            bots_nav: st.bots_nav.len(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorldKey {
    st: StateStamp,
    far: Vec<(String, StateStamp)>,
    mirrors_gen: u64,
    registry_fp: u64,
    roots_gen: u64,
    hw_gen: u64,
}
impl WorldKey {
    fn of(st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors, registry_fp: u64) -> Self {
        Self {
            st: StateStamp::of(st),
            far: far.iter().map(|(n, f)| (n.clone(), StateStamp::of(f))).collect(),
            mirrors_gen: m.generation(),
            registry_fp,
            roots_gen: crate::mirror::roots_cache_gen(),
            hw_gen: super::sections::hw_cache_gen(),
        }
    }
}

static NEXT_CACHE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
#[inline]
fn next_cache_id() -> u64 {
    NEXT_CACHE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Immutable tier-2 invariant values (`rooms`, `groupsTo`, `jump`) shared via `Arc` between
/// `InvariantEntry` and `SnapFields` without deep-cloning 600+ JSON objects on every hit or miss.
pub struct InvValues {
    pub rooms: Arc<Value>,
    pub groups_to: Arc<Value>,
    pub jump: crate::retained::Packed,
    /// Precomputed `json_budget::weight(&rooms) + json_budget::weight(&groups_to)` so
    /// `SnapFields::bytes()` never re-walks 250+ room JSON objects on every sidebar pack.
    pub static_bytes: usize,
}

impl InvValues {
    #[cfg(test)]
    pub(crate) fn new(rooms: Arc<Value>, groups_to: Arc<Value>, jump: crate::retained::Packed) -> Self {
        let static_bytes = crate::json_budget::weight(&rooms) + crate::json_budget::weight(&groups_to);
        Self { rooms, groups_to, jump, static_bytes }
    }
    pub(crate) fn new_with_bytes(rooms: Arc<Value>, groups_to: Arc<Value>, jump: crate::retained::Packed, static_bytes: usize) -> Self {
        Self { rooms, groups_to, jump, static_bytes }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct JumpCacheKey {
    st_ptr: usize,
    st_jump_rev: u64,
    st_projects: usize,
    st_threads: usize,
    far: Vec<(String, usize, u64, usize, usize)>,
    mirrors_gen: u64,
    registry_fp: u64,
    hub: String,
}
impl JumpCacheKey {
    fn of(st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors, hub: &str) -> Self {
        let here = m.here();
        Self {
            st_ptr: st as *const State as usize,
            st_jump_rev: st.jump_rev,
            st_projects: st.projects.len(),
            st_threads: st.threads.len(),
            far: far.iter().map(|(n, f)| (n.clone(), *f as *const State as usize, f.jump_rev, f.projects.len(), f.threads.len())).collect(),
            mirrors_gen: m.generation(),
            registry_fp: crate::net::registry::remote_fingerprint(&here),
            hub: hub.to_string(),
        }
    }
}
struct JumpCacheEntry {
    key: JumpCacheKey,
    valid_until: u64,
    packed: crate::retained::Packed,
    pending: Option<Arc<super::sections::JumpPending>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct InvariantKey {
    world: WorldKey,
    hub: String,
}
struct InvariantEntry {
    id: u64,
    key: InvariantKey,
    values: Arc<InvValues>,
    jump_valid_until: u64,
    _reg_keep: Arc<Vec<super::merged::RegProject>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SidebarSnapKey {
    world: WorldKey,
    hub: String,
    generation: String,
    epoch: String,
    target_kind: String,
    target_id: String,
    native_key: String,
    /// `None` when `local.native.sidebar.budget` is default/empty and `local.native.sidebar.pages`
    /// has no non-zero offsets (the 99.9% case, including `view.open` -> `view.update` transitions).
    /// `Some((ctx, pages, budget))` only when active pagination or custom budget is in force.
    local_override: Option<(String, String, String)>,
    mode: &'static str,
    query: String,
    mpick: String,
    side_sel: String,
    open_bools: Vec<(String, bool)>,
    ppage: String,
    look: String,
    runon: Vec<(String, String)>,
}

impl SidebarSnapKey {
    #[allow(clippy::too_many_arguments)]
    fn matches_parts(
        &self,
        world: &WorldKey,
        hub: &str,
        generation: &str,
        epoch: &str,
        target_kind: &str,
        target_id: &str,
        native_key: &str,
        local_override: Option<(&str, &str, &str)>,
        mode: &'static str,
        query: &str,
        mpick: &str,
        side_sel: &str,
        open_bools: &[(&str, bool)],
        ppage: &str,
        look: &str,
        runon: &[(&str, &str)],
    ) -> bool {
        if self.mode != mode
            || self.target_id != target_id
            || self.target_kind != target_kind
            || self.side_sel != side_sel
            || self.hub != hub
            || self.generation != generation
            || self.epoch != epoch
            || self.native_key != native_key
            || self.query != query
            || self.mpick != mpick
            || self.ppage != ppage
            || self.look != look
            || self.open_bools.len() != open_bools.len()
            || self.runon.len() != runon.len()
        {
            return false;
        }
        let ov_ok = match (&self.local_override, local_override) {
            (None, None) => true,
            (Some((a, b, c)), Some((x, y, z))) => a == x && b == y && c == z,
            _ => false,
        };
        if !ov_ok {
            return false;
        }
        if !self.open_bools.iter().zip(open_bools.iter()).all(|((k1, v1), (k2, v2))| v1 == v2 && k1 == k2) {
            return false;
        }
        if !self.runon.iter().zip(runon.iter()).all(|((k1, v1), (k2, v2))| k1 == k2 && v1 == v2) {
            return false;
        }
        self.world == *world
    }
}

/// Target-, view-, generation-, epoch-, and native-key-independent key for Tier 2.5 (`SidebarCore`).
/// Decouples expensive `sections::build_and_jump`, `CachedMerged::hydrate`, `bots`, `active`, `legacy`,
/// and `olderProjects` from per-view/per-target `NativeSidebar` cursor fields.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SidebarCoreKey {
    world: WorldKey,
    hub: String,
    mode: &'static str,
    query: String,
    mpick: String,
    side_sel: String,
    open_bools: Vec<(String, bool)>,
    ppage: String,
}

/// The 14 `shown` keys cached in `SidebarSnap` and shared via `Arc<SnapFields>` across `RecentCache` and `Conn.sent`.
pub const SNAP_SHOWN_KEYS: &[&str] = &[
    "projects", "sidebarPages", "rooms", "bots", "machines", "sections", "sideTabs",
    "jump", "groupsTo", "active", "activeSettled", "legacy", "conversationHistory", "olderProjects",
];
/// The 3 `shown` keys cached in `InvariantEntry` (tier 2).
pub const INV_SHOWN_KEYS: &[&str] = &["rooms", "groupsTo", "jump"];
/// The 9 target/view-independent `shown` keys cached in `SidebarCore` (tier 2.5).
pub const CORE_SHOWN_KEYS: &[&str] = &[
    "bots", "machines", "sections", "sideTabs",
    "active", "activeSettled", "legacy", "conversationHistory", "olderProjects",
];

static NEXT_CORE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Encoded fields stay independently addressable. A switch that only
/// changes projects never needs to restore an invariant jump list.
#[derive(Clone)]
pub struct SidebarMap(Vec<(String, crate::retained::Packed)>);

impl From<serde_json::Map<String, Value>> for SidebarMap {
    fn from(fields: serde_json::Map<String, Value>) -> Self {
        Self(crate::retained::Packed::from_hot_batch(fields))
    }
}
impl SidebarMap {
    /// Maximum JSON nodes walked when attempting to reuse an unchanged small sidebar field
    /// (`bots`, `sideTabs`, `olderProjects`, `sidebarPages`, etc.).
    /// Large/frequently-mutated fields (`sections`, `projects`) are skipped outright so
    /// `present.unified.pack` never wastes milliseconds walking thousands of JSON nodes on cache misses.
    const REUSE_NODE_BUDGET: usize = 512;

    fn from_reusing_with_prepacked_into(
        fields: serde_json::Map<String, Value>,
        prev: Option<&SidebarMap>,
        prepacked: Vec<(String, crate::retained::Packed)>,
        discarded: &mut Vec<Value>,
        work: &mut Vec<Arc<crate::retained::DeferredPack>>,
    ) -> Self {
        let mut map = Self::from_reusing_collecting_into(fields, prev, discarded, work);
        for (k, p) in prepacked {
            if let Some(slot) = map.0.iter_mut().find(|(ek, _)| *ek == k) {
                slot.1 = p;
            } else {
                map.0.push((k, p));
            }
        }
        map
    }
    #[cfg(test)]
    fn from_reusing(fields: serde_json::Map<String, Value>, prev: Option<&SidebarMap>) -> Self {
        let mut discarded = Vec::new();
        let out = Self::from_reusing_collecting(fields, prev, &mut discarded);
        if !discarded.is_empty() {
            drop_off_thread(discarded);
        }
        out
    }
    #[cfg(test)]
    fn from_reusing_collecting(fields: serde_json::Map<String, Value>, prev: Option<&SidebarMap>, discarded: &mut Vec<Value>) -> Self {
        let mut work = Vec::new();
        let out = Self::from_reusing_collecting_into(fields, prev, discarded, &mut work);
        crate::retained::Packed::spawn_deferred_batch(work);
        out
    }
    fn from_reusing_collecting_into(
        fields: serde_json::Map<String, Value>,
        prev: Option<&SidebarMap>,
        discarded: &mut Vec<Value>,
        work: &mut Vec<Arc<crate::retained::DeferredPack>>,
    ) -> Self {
        let Some(prev) = prev else { return Self(crate::retained::Packed::from_hot_batch_into(fields, work)) };
        let mut reused: Vec<(String, crate::retained::Packed)> = Vec::with_capacity(fields.len());
        let mut fresh = serde_json::Map::new();
        for (k, v) in fields {
            let skip_reuse = k == "sections" || (k == "projects" && !v.as_array().is_some_and(Vec::is_empty));
            if !skip_reuse {
                if let Some(p) = prev.field(&k) {
                    if let Some(hot) = p.try_get_hot() {
                        let mut budget = Self::REUSE_NODE_BUDGET;
                        if crate::delta::value_eq_ordered_bounded(&hot, &v, &mut budget) {
                            reused.push((k, p.clone()));
                            discarded.push(v);
                            continue;
                        }
                    }
                }
            }
            fresh.insert(k, v);
        }
        if !fresh.is_empty() {
            reused.extend(crate::retained::Packed::from_hot_batch_into(fresh, work));
        }
        Self(reused)
    }
    fn field(&self, key: &str) -> Option<&crate::retained::Packed> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn contains_key(&self, key: &str) -> bool { self.field(key).is_some() }
    fn get(&self, key: &str) -> Option<crate::retained::PackedRef<'_>> {
        self.field(key).map(crate::retained::Packed::get_hot)
    }
    fn has_pending(&self) -> bool {
        self.0.iter().any(|(_, v)| v.is_pending())
    }
    fn bytes(&self) -> usize {
        self.0.iter().map(|(k, v)| k.len() + v.bytes() + 112).sum()
    }
}

/// Immutable tier-2.5 core sidebar values shared via `Arc` between `SidebarCore` and `SnapFields`.
pub struct CoreFields {
    pub id: u64,
    pub fields: SidebarMap,
    pub first_bot_name: Option<String>,
}

impl CoreFields {
    #[cfg(test)]
    fn from_map(fields: serde_json::Map<String, Value>, prev: Option<&SidebarMap>) -> Self {
        let mut discarded = Vec::new();
        let out = Self::from_map_collecting(fields, prev, &mut discarded);
        if !discarded.is_empty() {
            drop_off_thread(discarded);
        }
        out
    }
    fn from_map_collecting(fields: serde_json::Map<String, Value>, prev: Option<&SidebarMap>, discarded: &mut Vec<Value>) -> Self {
        let mut work = Vec::new();
        let out = Self::from_map_collecting_into(fields, prev, discarded, &mut work);
        crate::retained::Packed::spawn_deferred_batch(work);
        out
    }
    fn from_map_collecting_into(
        fields: serde_json::Map<String, Value>,
        prev: Option<&SidebarMap>,
        discarded: &mut Vec<Value>,
        work: &mut Vec<Arc<crate::retained::DeferredPack>>,
    ) -> Self {
        Self::from_map_with_prepacked_into(fields, prev, Vec::new(), discarded, work)
    }
    fn from_map_with_prepacked_into(
        fields: serde_json::Map<String, Value>,
        prev: Option<&SidebarMap>,
        prepacked: Vec<(String, crate::retained::Packed)>,
        discarded: &mut Vec<Value>,
        work: &mut Vec<Arc<crate::retained::DeferredPack>>,
    ) -> Self {
        let first_bot_name = fields.get("bots")
            .and_then(Value::as_array)
            .and_then(|bs| bs.first())
            .and_then(|b| b["name"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let id = NEXT_CORE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self { id, fields: SidebarMap::from_reusing_with_prepacked_into(fields, prev, prepacked, discarded, work), first_bot_name }
    }
}

/// Immutable sidebar `shown` fields shared via `Arc` between `SidebarSnap`, `Presented`, and `Conn.sent`.
pub struct SnapFields {
    pub(crate) charge: std::sync::OnceLock<usize>,
    pub id: u64,
    pub inv_id: u64,
    pub fields: SidebarMap,
    pub core: Option<Arc<CoreFields>>,
    pub inv: Option<Arc<InvValues>>,
    pub first_bot_name: Option<String>,
}

impl SnapFields {
    #[cfg(test)]
    fn from_map(
        id: u64,
        inv_id: u64,
        fields: serde_json::Map<String, Value>,
        core: Option<Arc<CoreFields>>,
        inv: Option<Arc<InvValues>>,
        prev: Option<&SidebarMap>,
    ) -> Self {
        let mut discarded = Vec::new();
        let out = Self::from_map_with_prepacked(id, inv_id, fields, core, inv, prev, Vec::new(), &mut discarded);
        if !discarded.is_empty() {
            drop_off_thread(discarded);
        }
        out
    }
    fn from_map_with_prepacked(
        id: u64,
        inv_id: u64,
        fields: serde_json::Map<String, Value>,
        core: Option<Arc<CoreFields>>,
        inv: Option<Arc<InvValues>>,
        prev: Option<&SidebarMap>,
        prepacked: Vec<(String, crate::retained::Packed)>,
        discarded: &mut Vec<Value>,
    ) -> Self {
        let mut work = Vec::new();
        let out = Self::from_map_with_prepacked_into(id, inv_id, fields, core, inv, prev, prepacked, discarded, &mut work);
        crate::retained::Packed::spawn_deferred_batch(work);
        out
    }
    #[allow(clippy::too_many_arguments)]
    fn from_map_with_prepacked_into(
        id: u64,
        inv_id: u64,
        fields: serde_json::Map<String, Value>,
        core: Option<Arc<CoreFields>>,
        inv: Option<Arc<InvValues>>,
        prev: Option<&SidebarMap>,
        prepacked: Vec<(String, crate::retained::Packed)>,
        discarded: &mut Vec<Value>,
        work: &mut Vec<Arc<crate::retained::DeferredPack>>,
    ) -> Self {
        let first_bot_name = fields.get("bots")
            .and_then(Value::as_array)
            .and_then(|bs| bs.first())
            .and_then(|b| b["name"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| core.as_ref().and_then(|c| c.first_bot_name.clone()));
        Self { id, inv_id, fields: SidebarMap::from_reusing_with_prepacked_into(fields, prev, prepacked, discarded, work), core, inv, first_bot_name, charge: Default::default() }
    }


    pub(crate) fn same_stream_fast(&self, key: &str, other: &Self) -> bool {
        fn stream<'a>(s: &'a SnapFields, key: &str) -> Option<&'a crate::retained::Packed> {
            s.fields.field(key)
                .or_else(|| s.core.as_ref()?.fields.field(key))
                .or_else(|| if key == "jump" { Some(&s.inv.as_ref()?.jump) } else { None })
        }
        matches!((stream(self, key), stream(other, key)), (Some(a), Some(b)) if a.same_stream_fast(b))
    }

    #[inline]
    pub(crate) fn try_get_hot_array(&self, key: &str) -> Option<Arc<[Arc<Value>]>> {
        if let Some(p) = self.fields.field(key) {
            return p.try_get_hot_array();
        }
        if let Some(c) = &self.core {
            if let Some(p) = c.fields.field(key) {
                return p.try_get_hot_array();
            }
        }
        if key == "jump" {
            return self.inv.as_ref()?.jump.try_get_hot_array();
        }
        None
    }

    #[inline]
    pub fn get(&self, key: &str) -> Option<crate::retained::PackedRef<'_>> {
        if let Some(v) = self.fields.get(key) {
            return Some(v);
        }
        if let Some(c) = &self.core {
            if let Some(v) = c.fields.get(key) {
                return Some(v);
            }
        }
        if let Some(inv) = &self.inv {
            return match key {
                "rooms" => Some(crate::retained::PackedRef::Borrowed(inv.rooms.as_ref())),
                "groupsTo" => Some(crate::retained::PackedRef::Borrowed(inv.groups_to.as_ref())),
                "jump" => Some(inv.jump.get_hot()),
                _ => None,
            };
        }
        None
    }

    #[inline]
    pub fn contains_key(&self, key: &str) -> bool {
        self.fields.contains_key(key) || self.core.as_ref().is_some_and(|c| c.fields.contains_key(key))
            || (self.inv.is_some() && INV_SHOWN_KEYS.contains(&key))
    }
    pub(crate) fn has_pending(&self) -> bool {
        self.fields.has_pending()
            || self.core.as_ref().is_some_and(|c| c.fields.has_pending())
            || self.inv.as_ref().is_some_and(|inv| inv.jump.is_pending())
    }
    pub(crate) fn bytes(&self) -> usize {
        if let Some(&b) = self.charge.get() {
            return b;
        }
        let b = self.fields.bytes() + self.core.as_ref().map_or(0, |c| c.fields.bytes())
            + self.inv.as_ref().map_or(0, |inv| inv.jump.bytes() + inv.static_bytes);
        if !self.has_pending() {
            let _ = self.charge.set(b);
        }
        b
    }
}

pub fn hydrate_shown_in_place(shown: &mut serde_json::Map<String, Value>, snap: &SnapFields, bots_in_body: bool) {
    for &k in SNAP_SHOWN_KEYS {
        if bots_in_body && k == "bots" { continue; }
        if let Some(slot) = shown.get_mut(k) {
            if let Some(value) = snap.get(k) { *slot = value.into_owned(); }
        }
    }
    if let Some(slot) = shown.get_mut("settingsPages") {
        if slot.is_null() {
            *slot = palette_pages_ref().clone();
        }
    }
}

/// Replace the `Value::Null` placeholder in `shown["thread"]["pickerAgents"]` in-place (preserving exact key order).
pub fn hydrate_picker_agents_in_place(shown: &mut serde_json::Map<String, Value>, picker_agents: &Value) {
    if let Some(slot) = shown.get_mut("thread").and_then(Value::as_object_mut).and_then(|t| t.get_mut("pickerAgents")) {
        *slot = picker_agents.clone();
    }
}

/// Replace the `Value::Null` placeholder in `shown["thread"]["entries"]` in-place (preserving exact key order).
pub fn hydrate_thread_entries_in_place(shown: &mut serde_json::Map<String, Value>, entries: &crate::presenter::DeferredEntries) {
    if let Some(slot) = shown.get_mut("thread").and_then(Value::as_object_mut).and_then(|t| t.get_mut("entries")) {
        *slot = entries.materialize();
    }
}

/// Replace the `Value::Null` placeholders in `shown["thread"]["viewer"]["mech"]` (and any
/// `shown["thread"]["viewer"]["tiles"][tid]["mech"]` sharing it) in-place, preserving exact key order.
pub fn hydrate_viewer_mech_in_place(shown: &mut serde_json::Map<String, Value>, vm: &crate::presenter::DeferredViewerMech) {
    if let Some(viewer) = shown.get_mut("thread").and_then(Value::as_object_mut).and_then(|t| t.get_mut("viewer")).and_then(Value::as_object_mut) {
        if let Some(slot) = viewer.get_mut("mech") {
            *slot = vm.value.as_ref().clone();
        }
        if !vm.tile_ids.is_empty() {
            if let Some(tiles) = viewer.get_mut("tiles").and_then(Value::as_object_mut) {
                for tid in &vm.tile_ids {
                    if let Some(slot) = tiles.get_mut(tid.as_str()).and_then(Value::as_object_mut).and_then(|t| t.get_mut("mech")) {
                        *slot = vm.value.as_ref().clone();
                    }
                }
            }
        }
    }
}

/// Replace the `Value::Null` placeholder in `shown["projectPage"]` in-place, preserving exact key order.
/// Live host/rail fields overlaid on top of a cached project page base without cloning `sections`.
#[derive(Clone, Debug)]
pub struct ProjectPageHostFields {
    pub host_quiet: bool,
    pub rail: Value,
    pub host: String,
}

/// Deferred hydrated `shown.projectPage` payload: shares the immutable `base` (`Arc<Value>`
/// containing `key`, `project`, `sections`, `moveTo`) with zero cloning on `usage_proj_rev` /
/// `rail` / `host` updates, and allows `delta::diff_with_snaps` to diff only the 4 overlaid
/// fields in O(1) when `base_id` matches.
#[derive(Clone, Debug)]
pub struct DeferredProjectPage {
    pub id: u64,
    pub base_id: u64,
    pub base: Arc<Value>,
    pub usage: Value,
    pub host_fields: Option<Arc<ProjectPageHostFields>>,
}

impl DeferredProjectPage {
    /// Materialize the full hydrated `projectPage` JSON object with exact key order matching
    /// the uncached path (`base` fields, `project.usage` overwritten in place, plus `hostQuiet`,
    /// `rail`, `host` when `host_fields` is `Some`).
    pub fn materialize(&self) -> Value {
        let mut pp = (*self.base).clone();
        if let Some(proj) = pp.get_mut("project").and_then(Value::as_object_mut) {
            proj.insert("usage".into(), self.usage.clone());
        }
        if let Some(hf) = &self.host_fields {
            pp["hostQuiet"] = json!(hf.host_quiet);
            pp["rail"] = hf.rail.clone();
            pp["host"] = json!(hf.host);
        }
        pp
    }

    pub fn est_bytes(&self) -> usize {
        crate::retained::quick_est_bytes(&self.usage)
            + self.host_fields.as_ref().map_or(0, |hf| {
                64 + hf.host.len() + crate::retained::quick_est_bytes(&hf.rail)
            })
    }
}

pub fn hydrate_project_page_in_place(shown: &mut serde_json::Map<String, Value>, project_page: &DeferredProjectPage) {
    if let Some(slot) = shown.get_mut("projectPage") {
        *slot = project_page.materialize();
    }
}

/// Replace the `Value::Null` placeholder in `shown["usage"]` in-place, preserving exact key order.
pub fn hydrate_usage_in_place(shown: &mut serde_json::Map<String, Value>, usage: &Value) {
    if let Some(slot) = shown.get_mut("usage") {
        *slot = usage.clone();
    }
}

/// True when `local.native.sidebar.budget` is default/empty and `local.native.sidebar.pages` has no
/// active non-zero offset (so `NativeSidebar::prepare` always produces offset 0 with default limits
/// regardless of `local.native.sidebar.context`).
fn native_sidebar_is_default(local_pages: &str, local_budget: &str) -> bool {
    let b = local_budget.trim();
    if !b.is_empty() && b != "null" {
        return false;
    }
    let p = local_pages.trim();
    if p.is_empty() || p == "{}" {
        return true;
    }
    match serde_json::from_str::<Value>(p) {
        Ok(Value::Object(m)) => m.values().all(|v| v.get("offset").and_then(Value::as_u64).unwrap_or(0) == 0),
        _ => true,
    }
}

/// Patch `viewId` inside `local["local.native.sidebar.context"]` when reusing a `SidebarSnap` across
/// views with different `viewId` (preserving exact key order of the context JSON).
fn patch_local_view_id(local: &Value, cached_view_id: &str, cur_view_id: &str) -> Value {
    if cached_view_id == cur_view_id {
        return local.clone();
    }
    let mut out = local.clone();
    if let Some(ctx_str) = out.get("local.native.sidebar.context").and_then(Value::as_str) {
        if let Ok(mut ctx_val) = serde_json::from_str::<Value>(ctx_str) {
            if let Some(obj) = ctx_val.as_object_mut() {
                if let Some(slot) = obj.get_mut("viewId") {
                    *slot = Value::String(cur_view_id.to_string());
                    if let Ok(s) = serde_json::to_string(&ctx_val) {
                        out["local.native.sidebar.context"] = Value::String(s);
                    }
                }
            }
        }
    }
    out
}

/// Drop an owned value off the RPC hot path when a Tokio runtime is active.
pub(crate) fn drop_off_thread<T: Send + 'static>(v: T) {
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
        let pending = crate::memory_bench::Pending::new();
        h.spawn_blocking(move || {
            drop(v);
            trim_when_idle_passive();
            #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
            drop(pending);
        });
        return;
    }
    drop(v);
}

/// Drop the last strong reference to a large `Arc` off the RPC hot path when a Tokio runtime is active.
pub(crate) fn drop_arc_off_thread<T: Send + Sync + 'static>(v: Option<Arc<T>>) {
    let Some(v) = v else { return };
    if Arc::strong_count(&v) == 1 {
        drop_off_thread(v);
        return;
    }
    drop(v);
}

struct SidebarSnap {
    bytes: usize,
    project_page_bytes: usize,
    valid_from: u64,
    valid_until: u64,
    key: SidebarSnapKey,
    view_id: String,
    fields: Arc<SnapFields>,
    /// Base `sections::page(...)` output + monotonic base_id when `@ppage` is active; hydrated with live `usage` and `page_rail` on hit.
    project_page: Option<(u64, Arc<Value>)>,
    local: Value,
    _reg_keep: Arc<Vec<super::merged::RegProject>>,
}

struct SidebarCore {
    valid_from: u64,
    valid_until: u64,
    key: SidebarCoreKey,
    fields: Arc<CoreFields>,
    project_page: Option<(u64, Arc<Value>, u64)>,
    _reg_keep: Arc<Vec<super::merged::RegProject>>,
}

#[derive(Clone, PartialEq, Eq)]
struct HydratedProjectPageKey {
    base_id: u64,
    state_id: u64,
    usage_global_rev: u64,
    usage_proj_rev: u64,
    has_project: bool,
    host: String,
    host_quiet: bool,
    rail_flags: u8,
    findings: (usize, bool),
    diff_files: usize,
    terminal: String,
}

struct HydratedProjectPageEntry {
    key: HydratedProjectPageKey,
    value: Arc<DeferredProjectPage>,
}

const HYDRATED_PPAGE_CAP: usize = 8;

// Retain the lookup keys of snapshots still held by a connection. Prefer
// releasing an unreferenced snapshot over evicting an active client's key.
const SIDEBAR_SNAP_CAP: usize = 96;
const SIDEBAR_SNAP_BYTES: usize = 3 << 20;
const SIDEBAR_CORE_CAP: usize = 8;

#[derive(Clone, PartialEq, Eq)]
struct RoomsCacheKey {
    rooms_rev: u64,
    far_revs: Vec<(String, u64)>,
    hub: String,
}

#[derive(Clone, PartialEq, Eq)]
struct ChatsCacheKey {
    chats_rev: u64,
    hub: String,
    selected_chat: String,
    shut: bool,
}

struct ChatsCacheEntry {
    key: ChatsCacheKey,
    valid_until: u64,
    value: Arc<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProjectsCacheKey {
    st_ptr: usize,
    state_id: u64,
    plan_rev: u64,
    tree_rev: u64,
    projects_non_swarm_rev: u64,
    far: Vec<(String, usize, u64, u64, u64, u64, u64)>,
    mirrors_gen: u64,
    registry_fp: u64,
    hub: String,
    generation: String,
    epoch: String,
    target_kind: String,
    target_id: String,
    native_key: String,
    local_override: Option<(String, String, String)>,
    mode: &'static str,
    query: String,
    mpick: String,
    side_sel: String,
    open_bools: Vec<(String, bool)>,
    look: String,
    runon: Vec<(String, String)>,
    boat_ready: bool,
}

impl ProjectsCacheKey {
    fn matches_base_for_incremental(&self, other: &Self) -> bool {
        self.st_ptr == other.st_ptr
            && self.state_id == other.state_id
            && self.tree_rev == other.tree_rev
            && self.far == other.far
            && self.mirrors_gen == other.mirrors_gen
            && self.registry_fp == other.registry_fp
            && self.hub == other.hub
            && self.generation == other.generation
            && self.epoch == other.epoch
            && self.target_kind == other.target_kind
            && self.target_id == other.target_id
            && self.native_key == other.native_key
            && self.local_override == other.local_override
            && self.mode == other.mode
            && self.query == other.query
            && self.mpick == other.mpick
            && self.side_sel == other.side_sel
            && self.open_bools == other.open_bools
            && self.look == other.look
            && self.runon == other.runon
            && self.boat_ready == other.boat_ready
    }
}

#[derive(Clone)]
struct ProjectsIncrementalMeta {
    proj_sidebar_global_rev: u64,
    row_limit: usize,
    selected_owners: Vec<String>,
    owner_is_local: Vec<bool>,
    owner_proj_revs: Vec<u64>,
    owner_valid_untils: Vec<u64>,
    off_valid_until: u64,
    off_count: usize,
    next_pages: serde_json::Map<String, Value>,
}

struct ProjectsCacheEntry {
    key: ProjectsCacheKey,
    verified_sidebar_rev: u64,
    valid_from: u64,
    base_valid_until: u64,
    valid_until: u64,
    projects_packed: crate::retained::Packed,
    projects_page: Value,
    ns_local: Value,
    view_id: String,
    meta: Option<ProjectsIncrementalMeta>,
}

enum ProjectAssembleSlot {
    Reuse(usize),
    Built(Value),
}

enum ProjectsPendingData {
    Built(Value),
    Patch {
        base: crate::retained::Packed,
        /// Already-hot `Arc<Value>` captured when `base` was inspected, avoiding any cold
        /// decompression or `HOT_PACKED` lookup inside `finish_deferred_pack`.
        base_hot: Option<Arc<Value>>,
        /// Already-hot `Arc<[Arc<Value>]>` array captured when `base` is stored as shared per-project Arcs.
        base_hot_array: Option<Arc<[Arc<Value>]>>,
        patches: Vec<(usize, Value)>,
    },
    Assemble {
        base: crate::retained::Packed,
        base_hot: Option<Arc<Value>>,
        base_hot_array: Option<Arc<[Arc<Value>]>>,
        slots: Vec<ProjectAssembleSlot>,
    },
}

struct ProjectsCachePending {
    key: ProjectsCacheKey,
    verified_sidebar_rev: u64,
    valid_from: u64,
    base_valid_until: u64,
    valid_until: u64,
    data: ProjectsPendingData,
    projects_page: Value,
    meta: Option<ProjectsIncrementalMeta>,
}

const PROJECTS_CACHE_CAP: usize = 3;

#[derive(Default)]
struct RecentCache {
    rooms: Option<(RoomsCacheKey, Arc<Value>, usize)>,
    chats: Option<ChatsCacheEntry>,
    jump: Option<JumpCacheEntry>,
    projects: Vec<ProjectsCacheEntry>,
    invariant: Option<Arc<InvariantEntry>>,
    core: Vec<Arc<SidebarCore>>,
    sidebar: Vec<Arc<SidebarSnap>>,
    hydrated_ppage: Vec<HydratedProjectPageEntry>,
    /// Cached fallback for `st.pebble.project_best_live(pid) == None` (when the best thread was deleted/archived),
    /// keyed on `(st_ptr, state_id, proj_sidebar_global_rev, proj_rev, rooms_rev, pid)` -> `(best_id, best_activity)`.
    best_live_host: Option<(usize, u64, u64, u64, u64, String, String, u64)>,
    /// Last `(state_id, join_rev, projects_len)` whose `missing_project_roots` / `missing_hardware_roots`
    /// were scanned, avoiding 200+ RwLock HashMap lookups on every `view.update` when projects are unchanged.
    warmed_roots_key: Option<(u64, u64, usize)>,
}

/// Deferred `InvValues` assembly + `jump` packing + `groupsTo` reuse check + `RecentCache`
/// insertion, executed off `state.read` inside `finish_deferred_pack` to eliminate the
/// `present.jump -> present.unified.legacy` stall on `state.read`.
struct DeferredInvBuild {
    inv_id: u64,
    inv_key: InvariantKey,
    jump_cache_key: Option<JumpCacheKey>,
    reused_jump_packed: Option<(crate::retained::Packed, u64)>,
    jump_val: Option<Value>,
    jump_pending: Option<super::sections::JumpPending>,
    jump_valid_until: u64,
    rooms_shared: Arc<Value>,
    groups_to_val: Value,
    reg_keep: Arc<Vec<super::merged::RegProject>>,
}

/// Deferred sidebar packing payload executed AFTER `policies.with_state` (`state.read`) and
/// `mirrors.shown` locks are released, shortening `lock.hold.state.read` on `SidebarSnapCache` misses.
struct DeferredSidebarPack {
    new_snap_id: u64,
    inv_id: u64,
    valid_from: u64,
    valid_until: u64,
    view_id: String,
    snap_key: SidebarSnapKey,
    inv_build: Option<DeferredInvBuild>,
    core_build: Option<(SidebarCoreKey, serde_json::Map<String, Value>)>,
    sections_arcs: Option<Vec<Arc<Value>>>,
    shared_core: Option<Arc<CoreFields>>,
    shared_inv: Option<Arc<InvValues>>,
    fields: serde_json::Map<String, Value>,
    reused_projects_packed: Option<crate::retained::Packed>,
    projects_pending: Option<ProjectsCachePending>,
    project_page_base: Option<(u64, Arc<Value>)>,
    project_page_valid_until: Option<u64>,
    ns_local: Value,
    reg_keep: Arc<Vec<super::merged::RegProject>>,
    defer_snap: bool,
}

fn finish_deferred_pack(
    cm: &std::sync::Mutex<RecentCache>,
    plan: DeferredSidebarPack,
) -> Option<Arc<SnapFields>> {
    prof!("present.unified.pack");
    let DeferredSidebarPack {
        new_snap_id,
        inv_id,
        valid_from,
        valid_until,
        view_id,
        snap_key,
        inv_build,
        core_build,
        sections_arcs,
        mut shared_core,
        mut shared_inv,
        fields,
        reused_projects_packed,
        projects_pending,
        project_page_base,
        project_page_valid_until,
        ns_local,
        reg_keep,
        defer_snap,
    } = plan;
    let (prev_inv_vals, prev_jump, cached_rooms_bytes, prev_core, prev_snap_fields, prev_ppage): (
        Option<Arc<InvValues>>,
        Option<(Arc<super::sections::JumpPending>, crate::retained::Packed)>,
        Option<(Arc<Value>, usize)>,
        Option<Arc<CoreFields>>,
        Option<Arc<SnapFields>>,
        Option<(Arc<Value>, usize)>,
    ) = cm.lock().ok()
        .map(|guard| {
            let last_snap = guard.sidebar.last();
            (
                if inv_build.is_some() { guard.invariant.as_ref().map(|e| Arc::clone(&e.values)) } else { None },
                if inv_build.is_some() {
                    guard.jump.as_ref().and_then(|j| j.pending.as_ref().map(|p| (Arc::clone(p), j.packed.clone())))
                } else {
                    None
                },
                if inv_build.is_some() { guard.rooms.as_ref().map(|(_, v, w)| (Arc::clone(v), *w)) } else { None },
                if core_build.is_some() { guard.core.last().map(|c| Arc::clone(&c.fields)) } else { None },
                last_snap.map(|s| Arc::clone(&s.fields)),
                last_snap.and_then(|s| s.project_page.as_ref().map(|(_, p)| (Arc::clone(p), s.project_page_bytes))),
            )
        })
        .unwrap_or((None, None, None, None, None, None));

    let mut discarded_vals: Vec<Value> = Vec::new();
    let mut pending_work: Vec<Arc<crate::retained::DeferredPack>> = Vec::new();
    let mut inv_store: Option<(Option<(JumpCacheKey, u64, crate::retained::Packed, Option<Arc<super::sections::JumpPending>>)>, Arc<InvariantEntry>)> = None;
    if let Some(ib) = inv_build {
        let jump_reused = ib.reused_jump_packed.is_some();
        let (jump_packed, jump_vu, jump_pending_arc) = match ib.reused_jump_packed {
            Some((p, vu)) => (p, vu, None),
            None => match ib.jump_pending {
                Some(jp) => {
                    if let Some((prev_jp, prev_packed)) = prev_jump.as_ref() {
                        if prev_jp.as_ref() == &jp {
                            (prev_packed.clone(), ib.jump_valid_until, Some(Arc::clone(prev_jp)))
                        } else {
                            let prev_hot_arr = prev_packed.try_get_hot_array();
                            let prev_pair = prev_hot_arr.as_deref().map(|arr| (prev_jp.as_ref(), arr));
                            let items = jp.to_arc_values_incremental(prev_pair);
                            let packed = crate::retained::Packed::new_pending_array(items, &mut pending_work);
                            (packed, ib.jump_valid_until, Some(Arc::new(jp)))
                        }
                    } else {
                        let items = jp.to_arc_values_incremental(None);
                        let packed = crate::retained::Packed::new_pending_array(items, &mut pending_work);
                        (packed, ib.jump_valid_until, Some(Arc::new(jp)))
                    }
                }
                None => {
                    let jval = ib.jump_val.unwrap_or(Value::Null);
                    let packed = match jval {
                        Value::Array(arr) => crate::retained::Packed::new_pending_array(
                            arr.into_iter().map(Arc::new).collect(),
                            &mut pending_work,
                        ),
                        other => crate::retained::Packed::new_pending(other, &mut pending_work),
                    };
                    (packed, ib.jump_valid_until, None)
                }
            },
        };
        const GROUPS_EQ_NODE_BUDGET: usize = 1024;
        let groups_shared = match prev_inv_vals.as_ref().map(|e| Arc::clone(&e.groups_to)) {
            Some(prev) if {
                let mut budget = GROUPS_EQ_NODE_BUDGET;
                crate::delta::value_eq_ordered_bounded(prev.as_ref(), &ib.groups_to_val, &mut budget)
            } => {
                discarded_vals.push(ib.groups_to_val);
                prev
            }
            _ => Arc::new(ib.groups_to_val),
        };
        let static_bytes = prev_inv_vals.as_ref()
            .filter(|prev| Arc::ptr_eq(&prev.rooms, &ib.rooms_shared) && Arc::ptr_eq(&prev.groups_to, &groups_shared))
            .map(|prev| prev.static_bytes)
            .unwrap_or_else(|| {
                let rw = match cached_rooms_bytes.as_ref() {
                    Some((rv, w)) if Arc::ptr_eq(rv, &ib.rooms_shared) => *w,
                    _ => crate::retained::quick_est_bytes(&ib.rooms_shared),
                };
                rw + crate::retained::quick_est_bytes(&groups_shared)
            });
        let inv_vals = Arc::new(InvValues::new_with_bytes(
            ib.rooms_shared,
            groups_shared,
            jump_packed.clone(),
            static_bytes,
        ));
        let entry = Arc::new(InvariantEntry {
            id: ib.inv_id,
            key: ib.inv_key,
            values: Arc::clone(&inv_vals),
            jump_valid_until: jump_vu,
            _reg_keep: ib.reg_keep,
        });
        let jump_store = if !jump_reused {
            ib.jump_cache_key.map(|jk| (jk, jump_vu, jump_packed, jump_pending_arc))
        } else {
            None
        };
        inv_store = Some((jump_store, entry));
        shared_inv = Some(inv_vals);
    }
    let sections_packed = sections_arcs.map(|items| {
        crate::retained::Packed::new_pending_array(items, &mut pending_work)
    });
    let mut snap_prepacked_sections: Option<crate::retained::Packed> = None;
    let core_entry_store = match core_build {
        Some((ck, core_map)) => {
            let mut core_prepacked = Vec::new();
            if let Some(sp) = sections_packed {
                core_prepacked.push(("sections".to_string(), sp));
            }
            let cf = Arc::new(CoreFields::from_map_with_prepacked_into(
                core_map,
                prev_core.as_deref().map(|c| &c.fields),
                core_prepacked,
                &mut discarded_vals,
                &mut pending_work,
            ));
            let core_entry = Arc::new(SidebarCore {
                valid_from,
                valid_until,
                key: ck,
                fields: Arc::clone(&cf),
                project_page: project_page_base.as_ref().map(|(id, v)| (*id, Arc::clone(v), project_page_valid_until.unwrap_or(valid_until))),
                _reg_keep: Arc::clone(&reg_keep),
            });
            shared_core = Some(cf);
            Some(core_entry)
        }
        None => {
            if shared_core.is_none() {
                snap_prepacked_sections = sections_packed;
            }
            None
        }
    };
    let mut prepacked = Vec::new();
    if let Some(sp) = snap_prepacked_sections {
        prepacked.push(("sections".to_string(), sp));
    }
    let mut projects_store: Option<ProjectsCacheEntry> = None;
    if let Some(pp) = projects_pending {
        let packed = match pp.data {
            ProjectsPendingData::Built(Value::Array(arr)) => {
                crate::retained::Packed::new_pending_array(
                    arr.into_iter().map(Arc::new).collect(),
                    &mut pending_work,
                )
            }
            ProjectsPendingData::Built(v) => {
                crate::retained::Packed::new_pending(v, &mut pending_work)
            }
            ProjectsPendingData::Patch { base, base_hot, base_hot_array, patches } => {
                if let Some(arr) = base_hot_array.or_else(|| base.try_get_hot_array()) {
                    let mut out: Vec<Arc<Value>> = arr.to_vec();
                    for (idx, new_sw) in patches {
                        if let Some(slot) = out.get_mut(idx) {
                            let mut cloned = (**slot).clone();
                            if let Some(obj) = cloned.as_object_mut() {
                                obj.insert("swarms".into(), new_sw);
                            }
                            *slot = Arc::new(cloned);
                        }
                    }
                    crate::retained::Packed::new_pending_array(out, &mut pending_work)
                } else {
                    let hot_ref = match base_hot {
                        Some(arc) => crate::retained::PackedRef::Shared(arc),
                        None => base.get_hot(),
                    };
                    if let Some(arr) = hot_ref.as_array() {
                        let mut out: Vec<Arc<Value>> = arr.iter().map(|v| Arc::new(v.clone())).collect();
                        for (idx, new_sw) in patches {
                            if let Some(slot) = out.get_mut(idx) {
                                if let Some(obj) = Arc::make_mut(slot).as_object_mut() {
                                    obj.insert("swarms".into(), new_sw);
                                }
                            }
                        }
                        crate::retained::Packed::new_pending_array(out, &mut pending_work)
                    } else {
                        crate::retained::Packed::new_pending(hot_ref.into_owned(), &mut pending_work)
                    }
                }
            }
            ProjectsPendingData::Assemble { base, base_hot, base_hot_array, slots } => {
                if let Some(arr) = base_hot_array.or_else(|| base.try_get_hot_array()) {
                    let mut out = Vec::with_capacity(slots.len());
                    for slot in slots {
                        match slot {
                            ProjectAssembleSlot::Reuse(idx) => {
                                if let Some(v) = arr.get(idx) {
                                    out.push(Arc::clone(v));
                                }
                            }
                            ProjectAssembleSlot::Built(v) => out.push(Arc::new(v)),
                        }
                    }
                    crate::retained::Packed::new_pending_array(out, &mut pending_work)
                } else {
                    let hot_ref = match base_hot {
                        Some(arc) => crate::retained::PackedRef::Shared(arc),
                        None => base.get_hot(),
                    };
                    if let Some(arr) = hot_ref.as_array() {
                        let mut out = Vec::with_capacity(slots.len());
                        for slot in slots {
                            match slot {
                                ProjectAssembleSlot::Reuse(idx) => {
                                    if let Some(v) = arr.get(idx) {
                                        out.push(Arc::new(v.clone()));
                                    }
                                }
                                ProjectAssembleSlot::Built(v) => out.push(Arc::new(v)),
                            }
                        }
                        crate::retained::Packed::new_pending_array(out, &mut pending_work)
                    } else {
                        crate::retained::Packed::new_pending(hot_ref.into_owned(), &mut pending_work)
                    }
                }
            }
        };
        prepacked.push(("projects".to_string(), packed.clone()));
        projects_store = Some(ProjectsCacheEntry {
            key: pp.key,
            verified_sidebar_rev: pp.verified_sidebar_rev,
            valid_from: pp.valid_from,
            base_valid_until: pp.base_valid_until,
            valid_until: pp.valid_until,
            projects_packed: packed,
            projects_page: pp.projects_page,
            ns_local: ns_local.clone(),
            view_id: view_id.clone(),
            meta: pp.meta,
        });
    } else if let Some(pp) = reused_projects_packed {
        prepacked.push(("projects".to_string(), pp));
    }
    let snap_fields = Arc::new(SnapFields::from_map_with_prepacked_into(
        new_snap_id,
        inv_id,
        fields,
        shared_core,
        shared_inv,
        prev_snap_fields.as_deref().map(|s| &s.fields),
        prepacked,
        &mut discarded_vals,
        &mut pending_work,
    ));
    crate::retained::Packed::spawn_deferred_batch(pending_work);
    let project_page_bytes = project_page_base.as_ref().map_or(0, |(_, page)| {
        match prev_ppage.as_ref() {
            Some((prev_p, w)) if Arc::ptr_eq(prev_p, page) => *w,
            _ => crate::retained::quick_est_bytes(page),
        }
    });
    let snap = Arc::new(SidebarSnap {
        bytes: snap_fields.bytes() + crate::retained::quick_est_bytes(&ns_local) + project_page_bytes,
        project_page_bytes,
        valid_from,
        valid_until,
        key: snap_key,
        view_id,
        fields: Arc::clone(&snap_fields),
        project_page: project_page_base,
        local: ns_local,
        _reg_keep: reg_keep,
    });
    let mut old_inv = None;
    let mut old_jump = None;
    let mut old_proj = None;
    let mut evicted_core = None;
    let mut evicted = Vec::new();
    let mut oversize_snap = None;
    if let Ok(mut guard) = cm.lock() {
        if let Some((jump_store, entry)) = inv_store {
            if let Some((jk, jump_vu, jump_packed, jump_pending)) = jump_store {
                old_jump = guard.jump.replace(JumpCacheEntry { key: jk, valid_until: jump_vu, packed: jump_packed, pending: jump_pending });
            }
            old_inv = guard.invariant.replace(entry);
        }
        if let Some(pe) = projects_store {
            if let Some(pos) = guard.projects.iter().position(|e| e.key == pe.key) {
                old_proj = Some(guard.projects.remove(pos));
            } else if guard.projects.len() >= PROJECTS_CACHE_CAP {
                old_proj = Some(guard.projects.remove(0));
            }
            guard.projects.push(pe);
        }
        if let Some(core_entry) = core_entry_store {
            if let Some(pos) = guard.core.iter().position(|c| c.key == core_entry.key) {
                let old = guard.core.remove(pos);
                guard.core.push(core_entry);
                evicted_core = Some(old);
            } else {
                guard.core.push(core_entry);
                if guard.core.len() > SIDEBAR_CORE_CAP {
                    evicted_core = Some(guard.core.remove(0));
                }
            }
        }
        if let Some(pos) = guard.sidebar.iter().position(|s| s.key == snap.key) {
            evicted.push(guard.sidebar.remove(pos));
        }
        // Keep at least the newest few even on non-deferred views.
        // Shrink after a burst as soon as clients release their bases.
        if snap.bytes <= SIDEBAR_SNAP_BYTES {
            let mut bytes = snap.bytes + guard.sidebar.iter().map(|s| s.bytes).sum::<usize>();
            while guard.sidebar.len() >= 4 || bytes > SIDEBAR_SNAP_BYTES {
                let unused = guard.sidebar.iter().position(|s| {
                    let expected = 1 + usize::from(prev_snap_fields.as_ref().is_some_and(|p| Arc::ptr_eq(&s.fields, p)));
                    Arc::strong_count(&s.fields) <= expected
                });
                let full = guard.sidebar.len() >= SIDEBAR_SNAP_CAP || bytes > SIDEBAR_SNAP_BYTES;
                let Some(i) = unused.or_else(|| full.then_some(0)) else { break };
                bytes -= guard.sidebar[i].bytes;
                evicted.push(guard.sidebar.remove(i));
            }
            guard.sidebar.push(snap);
        } else {
            oversize_snap = Some(snap);
        }
    }
    // Drop all replaced/evicted/previous references off the hot path in a single task so
    // `finish_deferred_pack` never synchronously frees large JSON trees or `Arc`s on return.
    let has_drops = old_inv.is_some()
        || old_jump.is_some()
        || old_proj.is_some()
        || evicted_core.is_some()
        || !evicted.is_empty()
        || oversize_snap.is_some()
        || !discarded_vals.is_empty()
        || prev_inv_vals.is_some()
        || prev_jump.is_some()
        || cached_rooms_bytes.is_some()
        || prev_core.is_some()
        || prev_snap_fields.is_some()
        || prev_ppage.is_some();
    if has_drops {
        drop_off_thread((
            old_inv,
            old_jump,
            old_proj,
            evicted_core,
            evicted,
            oversize_snap,
            discarded_vals,
            prev_inv_vals,
            prev_jump,
            cached_rooms_bytes,
            prev_core,
            prev_snap_fields,
            prev_ppage,
        ));
    }
    defer_snap.then_some(snap_fields)
}

pub fn palette_pages_ref() -> &'static Value {
    static PAGES: OnceLock<Value> = OnceLock::new();
    PAGES.get_or_init(|| {
        #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
        let before = crate::memory_meter::live();
        let pages = super::settings::palette_pages();
        #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
        eprintln!("PALETTE initialized={}", crate::memory_meter::live().saturating_sub(before));
        pages
    })
}

fn palette_pages_cached() -> Value {
    palette_pages_ref().clone()
}

#[inline]
fn ago_next_change(now: u64, at: u64) -> u64 {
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

#[inline]
fn day_next_change(now: u64, at: u64) -> u64 {
    let s = now.saturating_sub(at);
    at.saturating_add((s / 86400 + 1) * 86400)
}

fn cap_wait(now: u64, until: &mut u64, w: &super::sections::Wait) {
    let cap = |until: &mut u64, t: u64| {
        if t > now && t < *until { *until = t; }
    };
    if w.until > 0 {
        cap(until, w.until);
        if w.until > now {
            let rem = w.until - now;
            if rem > 86400 {
                // `when(now)` changes at day boundaries (`in Nd` -> `in (N-1)d` -> `today`).
                let rem_mod = rem % 86400;
                cap(until, now.saturating_add(if rem_mod == 0 { 86400 } else { rem_mod }));
            }
        }
    }
    if w.since > 0 {
        cap(until, day_next_change(now, w.since));
    }
}

#[derive(Clone, Copy)]
enum SectionsRef<'a> {
    Val(&'a Value),
    Arcs(&'a [Arc<Value>]),
}

fn cap_rendered_ago(shown: Option<&Value>, sections: Option<SectionsRef<'_>>, project_page: Option<&Value>, st: &State, far: &[(String, &State)], hub: &str, now: u64, until: &mut u64) {
    let cap = |until: &mut u64, t: u64| {
        if t > now && t < *until { *until = t; }
    };
    let lookup_act = |qid: &str| -> Option<u64> {
        let id = if hub.is_empty() { qid } else { qid.strip_prefix(hub).and_then(|s| s.strip_prefix('|')).unwrap_or(qid) };
        if let Some(t) = st.threads.get(id) {
            return Some(t.activity);
        }
        if id.contains('~') {
            for (_, f) in far {
                if let Some(t) = f.threads.get(id) {
                    return Some(t.activity);
                }
            }
        }
        None
    };
    let min_until = now.saturating_add(1);
    let visit_thread_rows = |arr: &[Value], until: &mut u64| {
        if *until <= min_until { return; }
        for r in arr {
            if let Some(a) = r.get("activity").and_then(Value::as_u64) {
                if a > 0 { cap(until, ago_next_change(now, a)); }
            } else if let Some(qid) = r.get("id").and_then(Value::as_str) {
                if let Some(a) = lookup_act(qid) {
                    if a > 0 { cap(until, ago_next_change(now, a)); }
                }
            }
            if *until <= min_until { return; }
        }
    };
    if let Some(projs) = shown.and_then(|s| s.get("projects")).and_then(Value::as_array) {
        for p in projs {
            for k in ["threads", "snoozed", "settled", "archived"] {
                if let Some(arr) = p.get(k).and_then(Value::as_array) {
                    visit_thread_rows(arr, until);
                }
            }
        }
    }
    let visit_section = |sec: &Value, until: &mut u64| {
        let kind = sec.get("kind").and_then(Value::as_str).unwrap_or("");
        if let Some(rows) = sec.get("rows").and_then(Value::as_array) {
            if kind == "projects" || kind == "waiting" {
                for p in rows {
                    if let Some(la) = p.get("lastActivity").and_then(Value::as_u64) {
                        if la > 0 { cap(until, day_next_change(now, la)); }
                    }
                    if let Some(a) = p.get("activity").and_then(Value::as_u64) {
                        if a > 0 { cap(until, ago_next_change(now, a)); }
                    }
                    for k in ["threads", "done"] {
                        if let Some(arr) = p.get(k).and_then(Value::as_array) {
                            visit_thread_rows(arr, until);
                        }
                    }
                    if let Some(fs) = p.get("folders").and_then(Value::as_array) {
                        for fld in fs {
                            if let Some(arr) = fld.get("threads").and_then(Value::as_array) {
                                visit_thread_rows(arr, until);
                            }
                        }
                    }
                }
            } else {
                visit_thread_rows(rows, until);
            }
        }
    };
    match sections {
        Some(SectionsRef::Arcs(secs)) => {
            for sec in secs {
                visit_section(sec.as_ref(), until);
            }
        }
        Some(SectionsRef::Val(v)) => {
            if let Some(secs) = v.as_array() {
                for sec in secs {
                    visit_section(sec, until);
                }
            }
        }
        None => {
            if let Some(secs) = shown.and_then(|s| s.get("sections")).and_then(Value::as_array) {
                for sec in secs {
                    visit_section(sec, until);
                }
            }
        }
    }
    if let Some(arr) = shown.and_then(|s| s.get("active")).and_then(Value::as_array) {
        visit_thread_rows(arr, until);
    }
    if let Some(arr) = shown.and_then(|s| s.get("activeSettled")).and_then(|v| v.get("rows")).and_then(Value::as_array) {
        visit_thread_rows(arr, until);
    }
    if let Some(arr) = shown.and_then(|s| s.get("legacy")).and_then(Value::as_array) {
        visit_thread_rows(arr, until);
    }
    if let Some(secs) = project_page.or_else(|| shown.and_then(|s| s.get("projectPage"))).and_then(|v| v.get("sections")).and_then(Value::as_array) {
        for sec in secs {
            if let Some(rows) = sec.get("rows").and_then(Value::as_array) {
                visit_thread_rows(rows, until);
            }
        }
    }
}

/// Earliest `now_s` strictly greater than `now` at which any time-dependent label or threshold
/// inside `SidebarSnap` (`ago`, bot talking/resting, snooze, wait, swarm stale, recent/active/quiet cutoffs)
/// could change without a state mutation. Capped at `now + 60`.
fn sidebar_valid_until(st: &State, far: &[(String, &State)], un: &Unified, shown: &Value, sections: Option<SectionsRef<'_>>, project_page: Option<&Value>, hub: &str, now: u64) -> u64 {
    let mut until = sidebar_valid_until_core(st, far, Some(shown), sections.or_else(|| shown.get("sections").map(SectionsRef::Val)), project_page, hub, now);
    for r in un.rows.values() {
        if let Some(arr) = r["off"]["threads"].as_array() {
            for t in arr {
                if let Some(a) = t["activity"].as_u64() {
                    if a > 0 {
                        let next = ago_next_change(now, a);
                        if next > now && next < until { until = next; }
                    }
                }
            }
        }
    }
    until
}

/// Earliest `now_s` strictly greater than `now` at which any time-dependent label or threshold
/// inside a `data::sidebar.sections` response could change without a state mutation. Capped at `now + 60`.
pub(crate) fn sections_valid_until(
    st: &State,
    far: &[(String, &State)],
    reg: &[super::merged::RegProject],
    sections: &Value,
    project_page: Option<&Value>,
    now: u64,
) -> u64 {
    let mut until = sidebar_valid_until_core(st, far, None, Some(SectionsRef::Val(sections)), project_page, "", now);
    for p in reg {
        for t in &p.threads {
            if t.activity > 0 {
                let next = ago_next_change(now, t.activity);
                if next > now && next < until { until = next; }
            }
        }
    }
    until
}

fn sidebar_valid_until_core(st: &State, far: &[(String, &State)], shown: Option<&Value>, sections: Option<SectionsRef<'_>>, project_page: Option<&Value>, hub: &str, now: u64) -> u64 {
    if crate::net::homemove::moving_note(setting(st, "home.moving"), now).is_some() {
        return now.saturating_add(1);
    }
    let mut until = now.saturating_add(60);
    let min_until = now.saturating_add(1);
    #[inline]
    fn cap(now: u64, until: &mut u64, t: u64) {
        if t > now && t < *until {
            *until = t;
        }
    }
    // `sidebar.swept`: only time-sensitive until its undo window expires.
    let swept_raw = setting(st, super::sections::SWEPT);
    if !swept_raw.is_empty() {
        if let Some(at) = swept_raw.split('\u{1f}').next().and_then(|s| s.parse::<u64>().ok()) {
            cap(now, &mut until, at.saturating_add(super::sections::SWEEP_UNDO));
        }
    }
    // `sidebar.wait.*`: exact wait due / day boundaries instead of invalidating every second.
    for (_, v) in st.settings_prefix(super::sections::WAIT) {
        if let Some(w) = super::sections::wait_parse(v) {
            cap_wait(now, &mut until, &w);
        }
    }
    // `order.state.*` and `order.wait.*`: exact fab wait due / day boundaries instead of capping to `now + 1`.
    for s in std::iter::once(st).chain(far.iter().map(|(_, f)| *f)) {
        if !s.pebble.has_any_order_signal() { continue; }
        for (_, v) in s.pebble.order_states() {
            if let Some((state, at)) = v.split_once('|') {
                if let Ok(at) = at.parse::<u64>() {
                    if let Some(w) = super::sections::order_wait(state, at) {
                        cap_wait(now, &mut until, &w);
                    }
                }
            }
        }
        for tid in s.pebble.order_waits() {
            if let Some(t) = s.threads.get(tid) {
                if !t.archived && !t.deleted && t.activity > 0 {
                    cap_wait(now, &mut until, &super::sections::Wait {
                        on: "fab",
                        since: t.activity,
                        until: t.activity.saturating_add(super::sections::ORDER_MADE),
                    });
                }
            }
        }
    }
    // Rendered `ago` labels & project `age` labels only (avoids birthday-paradox `now + 1` churn from ~8k unrendered threads).
    cap_rendered_ago(shown, sections, project_page, st, far, hub, now, &mut until);
    if until <= min_until {
        return until;
    }
    const THRESHOLDS: [u64; 6] = [
        900,
        crate::sidebar::SWARM_STALE,
        super::home::RECENT,
        259_200,
        7 * 86400,
        14 * 86400,
    ];
    for s in std::iter::once(st).chain(far.iter().map(|(_, f)| *f)) {
        for b in s.bots_nav.values() {
            cap(now, &mut until, b.talked.saturating_add(61));
            if let Some(t) = s.threads.get(&b.thread) {
                cap(now, &mut until, t.activity.saturating_add(901));
            }
        }
        for &su in s.snooze_until.values() {
            if su > now {
                cap(now, &mut until, su);
                let rem = su - now;
                if rem >= 60 {
                    let step = if rem < 3600 { rem % 60 } else if rem < 86400 { rem % 3600 } else { rem % 86400 };
                    cap(now, &mut until, now.saturating_add(step + 1));
                }
            }
        }
        for r in s.rooms_nav.values() {
            if r.swarm() && r.last > 0 {
                if r.swarm_live() || now.saturating_sub(r.last) <= super::home::RECENT {
                    cap(now, &mut until, ago_next_change(now, r.last));
                    cap(now, &mut until, r.last.saturating_add(super::home::RECENT));
                }
                if r.swarm_live() {
                    cap(now, &mut until, r.last.saturating_add(crate::sidebar::SWARM_STALE));
                }
            }
        }
        for thresh in THRESHOLDS {
            if now >= thresh {
                let lo = (now - thresh).saturating_add(1);
                let hi = until.saturating_sub(thresh);
                if let Some(act) = s.pebble.earliest_activity_in_window(lo, hi) {
                    cap(now, &mut until, act.saturating_add(thresh));
                    if until <= min_until {
                        return until;
                    }
                }
            }
        }
        if now >= 259_200 {
            let lo = (now - 259_200).saturating_add(1);
            let hi = until.saturating_sub(259_200);
            if let Some(sat) = s.pebble.earliest_settled_in_window(lo, hi) {
                cap(now, &mut until, sat.saturating_add(259_200));
                if until <= min_until {
                    return until;
                }
            }
        }
    }
    for (_, v) in st.settings_prefix("sidebar.visit.") {
        if let Ok(va) = v.parse::<u64>() {
            cap(now, &mut until, va.saturating_add(259_200));
            cap(now, &mut until, va.saturating_add(14 * 86400));
        }
    }
    until
}

fn collect_runon_drafts(drafts: &Value) -> Vec<(&str, &str)> {
    let Some(o) = drafts.as_object() else { return Vec::new() };
    let mut out: Vec<(&str, &str)> = o.iter()
        .filter_map(|(k, v)| {
            k.strip_prefix("@runon.")?;
            let s = v.as_str().filter(|s| !s.is_empty())?;
            Some((k.as_str(), s))
        })
        .collect();
    if out.len() > 1 {
        out.sort_unstable();
    }
    out
}

fn hydrate_project_page_cached(
    base_id: u64,
    base_pp: &Arc<Value>,
    st: &State,
    side_sel: &str,
    hub_info: &Value,
    cache: Option<&std::sync::Mutex<RecentCache>>,
) -> Arc<DeferredProjectPage> {
    prof!("present.unified.ppage");
    let pid = text(&base_pp["project"], "newThread");
    let usage_proj_rev = if pid.is_empty() { 0 } else { st.usage_proj_rev(pid) };
    let pr = if pid.is_empty() { None } else { st.projects.get(pid).filter(|pr| !pr.removed) };
    let (host, host_quiet, rail_flags, findings, diff_files, terminal) = if let Some(pr) = pr {
        let host = if !side_sel.is_empty()
            && st.threads.get(side_sel).is_some_and(|t| t.project == pid && !t.archived && !t.deleted)
        {
            side_sel.to_string()
        } else if let Some(best) = st.pebble.project_best_live(pid) {
            best.to_string()
        } else {
            let st_ptr = st as *const State as usize;
            let state_id = st.state_id.0;
            let global_rev = st.proj_sidebar_global_rev;
            let proj_rev = st.proj_sidebar_rev(pid);
            let rooms_rev = st.rooms_rev;
            let cached = cache.and_then(|cm| cm.lock().ok().and_then(|g| {
                g.best_live_host.as_ref().and_then(|(p, sid, grev, prev, rrev, cpid, bid, bact)| {
                    (*p == st_ptr && *sid == state_id && *grev == global_rev && *prev == proj_rev && *rrev == rooms_rev && cpid == pid)
                        .then(|| (bid.clone(), *bact))
                })
            }));
            let (mut best_id, mut best_act) = match cached {
                Some(hit) => hit,
                None => {
                    let mut bid = String::new();
                    let mut bact = 0u64;
                    let mut has_any = false;
                    for id in st.pebble.project_threads(pid).into_iter().flatten() {
                        if let Some(t) = st.threads.get(id).filter(|t| !t.archived && !t.deleted) {
                            if !has_any || (t.activity, id.as_str()) > (bact, bid.as_str()) {
                                bid.clear();
                                bid.push_str(id);
                                bact = t.activity;
                                has_any = true;
                            }
                        }
                    }
                    if let Some(cm) = cache {
                        if let Ok(mut g) = cm.lock() {
                            g.best_live_host = Some((st_ptr, state_id, global_rev, proj_rev, rooms_rev, pid.to_string(), bid.clone(), bact));
                        }
                    }
                    (bid, bact)
                }
            };
            // Overlay any live swarm members of `pid` whose activity may advance without bumping `proj_sidebar_rev`.
            for rid in st.pebble.live_swarm_ids() {
                if let Some(nav) = st.rooms_nav.get(rid).filter(|r| r.project == pid) {
                    for tid in &nav.threads {
                        if let Some(t) = st.threads.get(tid).filter(|t| t.project == pid && !t.archived && !t.deleted) {
                            if best_id.is_empty() || (t.activity, tid.as_str()) > (best_act, best_id.as_str()) {
                                best_id.clear();
                                best_id.push_str(tid);
                                best_act = t.activity;
                            }
                        }
                    }
                }
            }
            best_id
        };
        let owned_root: Option<String> = if pr.root.contains("/.backplane/worktrees/")
            || (cfg!(windows) && pr.root.contains("\\.backplane\\worktrees\\"))
        {
            Some(crate::files::kicad::canonical::design_root(&pr.root))
        } else {
            None
        };
        let root: &str = owned_root.as_deref().unwrap_or(&pr.root);
        let (mut flags, pro_opt) = super::viewer::rail_sources_summary(root);
        let findings = match pro_opt.as_deref() {
            Some(pro) => crate::files::kicad::checkrun::open_findings_for_pro(pro),
            None => (0, false),
        };
        let (diff_files, browser_open, terminal) = if !host.is_empty() {
            let (_, url) = super::identity_context::browser(hub_info, &host);
            (
                super::rail::diff_files(hub_info, &host),
                !url.is_empty() && url != "about:blank",
                super::rail::terminal(hub_info, &host),
            )
        } else {
            (0, false, String::new())
        };
        if browser_open { flags |= 1 << 5; }
        let host_quiet = super::sections::page_host_quiet(st, &host);
        (host, host_quiet, flags, findings, diff_files, terminal)
    } else {
        (String::new(), false, 0u8, (0, false), 0, String::new())
    };
    let key = HydratedProjectPageKey {
        base_id,
        state_id: st.state_id.0,
        usage_global_rev: st.usage_global_rev,
        usage_proj_rev,
        has_project: pr.is_some(),
        host,
        host_quiet,
        rail_flags,
        findings,
        diff_files,
        terminal,
    };
    let mut reused_host_fields: Option<Arc<ProjectPageHostFields>> = None;
    if base_id != 0 {
        if let Some(cm) = cache {
            if let Ok(mut guard) = cm.lock() {
                if let Some(pos) = guard.hydrated_ppage.iter().position(|e| e.key == key) {
                    let last = guard.hydrated_ppage.len() - 1;
                    if pos != last {
                        let e = guard.hydrated_ppage.remove(pos);
                        guard.hydrated_ppage.push(e);
                    }
                    let e = guard.hydrated_ppage.last().unwrap();
                    return Arc::clone(&e.value);
                }
                if key.has_project {
                    reused_host_fields = guard.hydrated_ppage.iter().rev().find_map(|e| {
                        (e.key.has_project
                            && e.key.host == key.host
                            && e.key.host_quiet == key.host_quiet
                            && e.key.rail_flags == key.rail_flags
                            && e.key.findings == key.findings
                            && e.key.diff_files == key.diff_files
                            && e.key.terminal == key.terminal)
                            .then(|| e.value.host_fields.as_ref().map(Arc::clone))
                            .flatten()
                    });
                }
            }
        }
    }
    let usage = if base_pp.get("project").is_some_and(Value::is_object) {
        super::keys::project_usage(st, pid)
    } else {
        Value::Null
    };
    let host_fields = if key.has_project {
        Some(reused_host_fields.unwrap_or_else(|| {
            let mut rail = super::rail::rail(super::rail::RailInput {
                board: (key.rail_flags & (1 << 0)) != 0,
                schematic: (key.rail_flags & (1 << 1)) != 0,
                mech: (key.rail_flags & (1 << 2)) != 0,
                gerbers: (key.rail_flags & (1 << 3)) != 0,
                altium: (key.rail_flags & (1 << 4)) != 0,
                findings: key.findings,
                ..Default::default()
            });
            if !key.host.is_empty() {
                super::rail::live(&mut rail, key.diff_files, (key.rail_flags & (1 << 5)) != 0, &key.terminal);
            }
            Arc::new(ProjectPageHostFields {
                host_quiet: key.host_quiet,
                rail,
                host: key.host.clone(),
            })
        }))
    } else {
        None
    };
    let id = next_cache_id();
    let arc = Arc::new(DeferredProjectPage {
        id,
        base_id,
        base: Arc::clone(base_pp),
        usage,
        host_fields,
    });
    if base_id != 0 {
        if let Some(cm) = cache {
            if let Ok(mut guard) = cm.lock() {
                guard.hydrated_ppage.retain(|e| e.key != key);
                if guard.hydrated_ppage.len() >= HYDRATED_PPAGE_CAP {
                    let evicted = guard.hydrated_ppage.remove(0);
                    drop_arc_off_thread(Some(evicted.value));
                }
                guard.hydrated_ppage.push(HydratedProjectPageEntry {
                    key,
                    value: Arc::clone(&arc),
                });
            }
        }
    }
    arc
}

#[derive(Clone, Copy, Default)]
struct ViewEnv<'a> {
    hub_info: Option<&'a Value>,
    models_val: Option<&'a Value>,
    models_probed_here: Option<bool>,
    import_v014: Option<&'a Value>,
    cache: Option<&'a std::sync::Mutex<RecentCache>>,
    world_key: Option<&'a WorldKey>,
    reg_keep: Option<&'a Arc<Vec<super::merged::RegProject>>>,
    mirrors: Option<&'a crate::mirror::Mirrors>,
    cached_merged: Option<&'a super::merged::CachedMerged>,
    emit_cache_tags: bool,
    defer_snap: bool,
    defer_post_state: bool,
}
impl<'a> ViewEnv<'a> {
    #[inline]
    fn hub_info(self, p: &'a Value) -> &'a Value {
        self.hub_info.unwrap_or_else(|| p.get("hubInfo").unwrap_or(&Value::Null))
    }
    #[inline]
    fn import_v014(self, p: &'a Value) -> Option<&'a Value> {
        self.import_v014.or_else(|| p.get("importV014")).filter(|v| v.is_object())
    }
}

#[derive(Clone, Default)]
pub struct Recent {
    hub: Arc<OnceLock<Weak<Hub>>>,
    cache: Arc<std::sync::Mutex<RecentCache>>,
}
impl Recent {
    pub fn new() -> Self { Self::default() }
    pub fn bind(&self, hub: &Arc<Hub>) { let _ = self.hub.set(Arc::downgrade(hub)); }
}
fn settings_view_flags(params: &Value) -> (bool, bool) {
    let action = text(params, "action");
    let value = text(params, "value");
    let link_page = (action == "link-open").then(|| settings_link(value)).flatten();
    let machines_page = super::settings::page(&params["session"]) == "machines"
        || (action == "settings-page" && super::settings::canon(value) == "machines")
        || link_page == Some("machines");
    let settings_open = super::settings::is_open(&params["session"])
        || (action == "flag" && value == "settings")
        || action == "settings-page"
        || link_page.is_some();
    (settings_open, machines_page)
}

/// `f`, which may wait: a picture is drawn on one of the hub's few workers, and the others' tasks go on elsewhere meanwhile.
pub(crate) fn may_wait<T>(f: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current() { Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => tokio::task::block_in_place(f), _ => f() }
}
impl Recent {
    /// Only a picture without an action can be drawn again after reading missing answers outside the state lock (offdisk.rs).
    fn view_inner(&self, params: &Value, defer_snap: bool) -> Option<crate::presenter::Presented> {
        use super::offdisk;
        let hub = self.hub.get().cloned().unwrap_or_default();
        let tell: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { if let Some(h) = hub.upgrade() { h.bump_views(); } });
        let until = std::time::Instant::now() + offdisk::LATE;
        let mode = offdisk::for_action(text(params, "action"), || {
            let folders = self.pressed_folders(params);
            // how long the folder has been waited for, of those that do not answer
            let ask = || folders.iter().filter(|f| crate::files::reach::ask_here(f, until.saturating_duration_since(std::time::Instant::now())).is_err()).map(|f| crate::files::reach::since(f).unwrap_or_default()).max();
            may_wait(ask)
        });
        let drawing = offdisk::Drawing::start(mode, tell);
        // (what was read may name another thing to read: a layout's tiles, a sheet's top)
        for round in 0.. {
            let picture = self.draw(params, defer_snap);
            let missed = drawing.missed();
            if missed.is_empty() { return picture }
            if round == 4 || std::time::Instant::now() >= until { offdisk::later(missed); return picture }
            may_wait(|| offdisk::read(missed, until));
        }
        None
    }
    /// The folders an action may look at: the project's of the thread on show, and that of a file it names by its whole path or its project.
    fn pressed_folders(&self, params: &Value) -> Vec<String> {
        let sel = match text(&params["session"], "sel") { "" => text(&params["target"], "id"), s => s };
        let value = text(params, "value"); let value = value.strip_prefix("file://").unwrap_or(value);
        let (theirs, file) = (value.strip_prefix("backplane://file/").and_then(|v| v.split('/').next()), std::path::Path::new(value));
        let named = (file.is_absolute() && !value.contains(['\n', '\t'])).then(|| file.parent()).flatten().map(|d| d.to_string_lossy().into_owned());
        let of_state = |st: &State| {
            let own = if sel.is_empty() || sel.contains('~') { String::new() } else { super::viewer::root_of(st, sel) };
            [own, theirs.and_then(|p| st.projects.get(p)).map(|p| p.root.clone()).unwrap_or_default()]
        };
        let known = self.hub.get().and_then(Weak::upgrade).and_then(|h| crate::statehost::policy_for(&h)).and_then(|p| p.with_state(of_state));
        let mut all: Vec<String> = known.into_iter().flatten().chain(named).filter(|f| !f.is_empty()).collect();
        all.sort(); all.dedup(); all
    }
    fn draw(&self, params: &Value, defer_snap: bool) -> Option<crate::presenter::Presented> {
        prof!("present.recent");
        prof_phase!(let phase); prof_phase!(phase, "present.recent.setup");
        let plain = |v: Value| crate::presenter::Presented { value: v, snap: None, snap_bots_in_body: false, picker_agents: None, thread_entries: None, viewer_mech: None, project_page: None, usage: None };
        if params["target"]["kind"]=="bot" && params["nativeSidebar"]==json!(1) && !params["botPage"].is_object() && !text(&params["target"],"id").contains('~') { return Some(plain(json!({"stale":true}))) } // an unknown bot: STALE_VIEW
        if params["target"]["kind"]=="room" && params["nativeSidebar"]==json!(1) && !params["roomPage"].is_object() { return Some(plain(json!({"stale":true}))) } // an unknown room: STALE_VIEW
        if !mine(params) { return refused("target.or-native-sidebar") }
        let Some(_hub)=self.hub.get().and_then(Weak::upgrade) else { return refused("screen.hub-not-bound") };
        let Some(policies)=crate::statehost::policy_for(&_hub) else { return refused("state.not-started") };
        let ob_closed = text(&params["session"]["drafts"], "@ob.closed") == "1";
        let ob_open = !ob_closed && text(&params["session"]["drafts"], "@ob.open") == "1";
        let setup = text(params,"action").starts_with("ob-") || ob_open || (!ob_closed && policies.with_state(|st|super::onboard::due(st,&params["session"])).unwrap_or(false));
        // Settings → Machines & Devices: a press acts on the registry before the page reads it, so the list it draws is the one after the press (a new link listed,
        // a revoked device gone); opening the page reads it too (the page in the session is still the one before the press)
        let (settings_open, machines_page) = settings_view_flags(params);
        let acted; let params = if machines_page && text(params, "action").starts_with("device-") { match super::settings::device_act(text(params, "action"), text(params, "value")) { Some(patch) => { let mut c = params.clone(); crate::session::patch::merge(&mut c["session"], &patch); c["action"] = json!(""); c["value"] = json!(""); acted = c; &acted } None => params } } else { params };
        let probed_here = crate::settings::models::probed_here();
        let models_arc = crate::settings::models::info_value();
        let owned_info: Value;
        let shared_info: Arc<Value>;
        let hub_info_ref: Option<&Value> = if settings_open || setup {
            let mut info = _hub.info_now();
            info["client"] = params["client"].clone();
            info["modelsProbedHere"] = json!(probed_here);
            if machines_page {
                if let Some(r) = crate::net::start::routes() { info["devices"] = r.devices(); }
                info["shares"] = json!(crate::files::share::listed_now());
            }
            if setup || machines_page {
                if settings_open && machines_page { crate::net::enterprise_hub::refresh_soon(&_hub); }
                if let Some(p) = crate::net::start::peering() { info["machines"] = crate::net::machinespage::with_presence(&_hub, p.page_data()); }
            }
            owned_info = info;
            Some(&owned_info)
        } else if shows_thread(params) || shows_swarm_models(params) || !text(&params["session"]["drafts"], "@ppage").is_empty() || text(&params["target"], "kind") == "room"
            || matches!(text(params,"action"),"row-delete"|"delete") || !text(&params["session"]["drafts"], "@del").is_empty() { // Delete asks with the terminals open in the thread
            shared_info = _hub.info_arc();
            Some(shared_info.as_ref())
        } else {
            None
        };
        // a 0.14 import of this hub: its card goes over any page (present/onboard.rs import_overlay)
        let import_v014 = crate::import014::last_published(&_hub.cfg.home);
        let env = ViewEnv {
            hub_info: hub_info_ref,
            models_val: Some(models_arc.as_ref()),
            models_probed_here: Some(probed_here),
            import_v014: import_v014.as_ref(),
            ..ViewEnv::default()
        };
        // Trigger non-blocking single-flight background warmers for any cold-miss project roots,
        // hardware-folder flags, viewed-thread skill index, and already-loaded page `linkable`
        // entries — and run `present.recent` under non-blocking guards so neither `present.recent`
        // self-time nor `lock.hold.state.read` ever stalls on synchronous disk / `.git/config` /
        // KiCad / skill / file-link walks. When a background warmer discovers non-empty/changed
        // data, it bumps its cache generation and calls `hub.bump_views()` to redraw immediately.
        let bump_on_warm = {
            let h = Arc::downgrade(&_hub);
            move || { if let Some(h) = h.upgrade() { h.bump_views(); } }
        };
        let viewed_thread = match text(&params["target"], "kind") {
            "thread" => Some(text(&params["target"], "id")),
            "bot" => params["botPage"]["thread"].as_str(),
            _ => None,
        }
        .filter(|t| !t.is_empty());
        if let Some(rows) = params.get("page").and_then(|p| p.get("rows")).and_then(Value::as_array) {
            crate::files::share::warm_linkable_page_rows_async(rows, bump_on_warm.clone());
        } else if let Some(th) = viewed_thread {
            super::thread::warm_cached_page_linkable_if_loaded_async(th, bump_on_warm.clone());
        }
        let roots_due = crate::mirror::roots_cache_due();
        let hw_due = super::sections::hardware_cache_due();
        let m=_hub.mirrors();
        let need_far_origins = matches!(text(params, "action"), "proj-go" | "link-file" | "swarm-need" | "link-open");
        let _nb_roots = crate::mirror::NonblockingRootsGuard::enter();
        let _nb_hw = super::sections::NonblockingHwGuard::enter();
        let _nb_skills = crate::agents::skills::NonblockingSkillsGuard::enter();
        let bump_arc: Arc<dyn Fn() + Send + Sync> = Arc::new(bump_on_warm.clone());
        let _nb_root_scan = super::viewer::NonblockingRootScanGuard::enter_with(Arc::clone(&bump_arc));
        let _nb_rel = crate::md::links::NonblockingRelGuard::enter_with(Arc::clone(&bump_arc));
        let _nb_mimg = crate::files::mimg::NonblockingMimgGuard::enter_with(Arc::clone(&bump_arc));
        let _nb_link = crate::files::share::NonblockingLinkableGuard::enter_with(bump_arc);
        // Acquire `mirrors.shown` (`m.st.read()`) BEFORE `policies.with_state` (`state.read()`) so waiting
        // on a concurrent `Mirrors::fold` write lock never extends `lock.hold.state.read` (and never stalls
        // `commit.transforms` on `state.write`). Also prepare `reg`, `here`, `reg_fp`, `marks`, and
        // `FAR_ORIGINS` outside `state.read`.
        prof_phase!(phase, "present.recent.mirrors");
        let lock_res = m.shown(|far| {
            prof_phase!(phase, "present.recent.marks");
            let reg = crate::net::registry::cached_arc();
            let here = m.here();
            let reg_fp = crate::net::registry::remote_fingerprint(&here);
            if need_far_origins && !far.is_empty() {
                FAR_ORIGINS.with(|o| *o.borrow_mut() = far.iter().flat_map(|(_, f)| f.projects.keys()).map(|id| (id.clone(), m.origin(id))).collect());
            }
            SECTION_HUB.with(|h| *h.borrow_mut() = Arc::downgrade(&_hub));
            let marks: HashMap<String, Value> = far.iter().map(|(n, _)| n).chain([&here]).map(|n| (n.clone(), m.mark(n))).collect();
            policies.with_state(|st| {
                prof_phase!(phase, "present.recent.scan");
                let roots_key = (st.state_id.0, st.join_rev, st.projects.len());
                let need_missing_scan = roots_due || hw_due
                    || self.cache.lock().ok().map_or(true, |c| c.warmed_roots_key != Some(roots_key));
                let (missing_roots, missing_hw, all_roots) = if need_missing_scan {
                    let missing = crate::mirror::missing_project_roots(
                        st.projects.values().filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.as_str()),
                    );
                    let missing_hw = super::sections::missing_hardware_roots(
                        st.projects.values().filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.as_str()),
                    );
                    let all = if roots_due || hw_due {
                        st.projects.values().filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.clone()).collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    };
                    if missing.is_empty() && missing_hw.is_empty() {
                        if let Ok(mut c) = self.cache.lock() {
                            c.warmed_roots_key = Some(roots_key);
                        }
                    }
                    (missing, missing_hw, all)
                } else {
                    (Vec::new(), Vec::new(), Vec::new())
                };
                let missing_skill_cwd = viewed_thread.and_then(|th| crate::session::composer::mention::try_refs(|| {
                    let cwd = crate::session::composer::mention::thread_skill_facts(st, th).0;
                    (!cwd.is_empty() && !crate::agents::skills::popup_index_cached(&cwd)).then_some(cwd)
                }).flatten());
                let missing_viewer_root = viewed_thread
                    .filter(|th| !th.contains('~'))
                    .and_then(|th| {
                        let root = super::viewer::root_of(st, th);
                        (!root.is_empty() && !super::viewer::root_scan_cached(&root)).then_some(root)
                    });
                let warm_plan = (missing_roots, missing_hw, all_roots, missing_skill_cwd, missing_viewer_root);
                let world_key = WorldKey::of(st, far, m, reg_fp);
                prof_phase!(phase);
                let (j_arc, cached_merged_arc, pre_merged_opt) = shared_join_and_merged(st, far, m, &reg);
                let cached_merged_arc = Some(cached_merged_arc);
                let env = ViewEnv {
                    cache: Some(&self.cache),
                    world_key: Some(&world_key),
                    reg_keep: Some(&reg),
                    mirrors: Some(m),
                    cached_merged: cached_merged_arc.as_deref(),
                    emit_cache_tags: true,
                    defer_snap,
                    defer_post_state: true,
                    ..env
                };
                let res = recent_unified_with_merged_env_presented_inner(st, far, &Unified { far: &j_arc.far, marks: &marks, here: &here, rows: &j_arc.rows }, pre_merged_opt.as_deref(), params, env);
                prof_phase!(phase, "present.recent.release");
                drop(pre_merged_opt);
                (res, warm_plan, (j_arc, cached_merged_arc, reg))
            })
        });
        match lock_res {
            Some((presented_opt, (missing_roots, missing_hw, all_roots, missing_skill_cwd, missing_viewer_root), (j_arc, cached_merged_arc, reg))) => {
                prof_phase!(phase, "present.recent.warm");
                if let Some(root) = missing_viewer_root {
                    super::viewer::warm_root_scan_async_then(root, bump_on_warm.clone());
                }
                if let Some(cwd) = missing_skill_cwd {
                    let _ = crate::session::composer::mention::try_refs(|| crate::agents::skills::warm_popup_index_then(cwd, bump_on_warm.clone()));
                }
                if !missing_roots.is_empty() {
                    crate::mirror::warm_missing_roots_async_then(missing_roots, bump_on_warm.clone());
                }
                if !missing_hw.is_empty() {
                    super::sections::warm_missing_hardware_async_then(missing_hw, bump_on_warm.clone());
                }
                if !all_roots.is_empty() {
                    if roots_due && hw_due {
                        crate::mirror::warm_project_roots_async_then(all_roots.clone(), bump_on_warm.clone());
                        super::sections::warm_hardware_cache_async_then(all_roots, bump_on_warm.clone());
                    } else if roots_due {
                        crate::mirror::warm_project_roots_async_then(all_roots, bump_on_warm.clone());
                    } else {
                        super::sections::warm_hardware_cache_async_then(all_roots, bump_on_warm.clone());
                    }
                }
                prof_phase!(phase, "present.recent.drop");
                drop_arc_off_thread(Some(j_arc));
                drop_arc_off_thread(cached_merged_arc);
                drop_arc_off_thread(Some(reg));
                prof_phase!(phase);
                match presented_opt {
                    Some((mut pr, pack_plan)) => {
                        if let Some(plan) = pack_plan {
                            pr.snap = finish_deferred_pack(&self.cache, plan);
                        }
                        finish_post_state(&mut pr.value, params);
                        Some(pr)
                    }
                    None => None,
                }
            }
            None => refused("state.booting"),
        }
    }
}

impl super::Screen for Recent {
    fn view(&self, params: &Value) -> Option<Value> {
        self.view_inner(params, false).map(|p| p.value)
    }
    fn view_presented(&self, params: &Value) -> Option<crate::presenter::Presented> {
        let defer_snap = params["noOverlay"] == json!(true) && params["viewDelta"]["version"] == json!(1);
        self.view_inner(params, defer_snap)
    }
}
fn mine(p: &Value) -> bool {
    let id=text(&p["target"],"id");
    p["nativeSidebar"]==json!(1) && match text(&p["target"],"kind") { "recent"=>id.is_empty(), "thread"=>!id.is_empty(), "bot"=>p["botPage"].is_object(), "room"=>p["roomPage"].is_object(), _=>false }
}
fn setting<'a>(st: &'a State,k: &str) -> &'a str { st.settings.get(k).map(String::as_str).unwrap_or("") }
pub use crate::sidebar::fuzzy_hit;
fn flag(s: &Value,k: &str) -> bool { s["open"][k].as_bool().unwrap_or(false) }
fn refused<T>(reason: &'static str) -> Option<T> { super::refusal::report(reason); None }

/// Models info text for a local or far entity (`<link>~<id>`).
/// Local ids use this hub's `hub_info["models"]`; far ids use the owning machine's synced models info
/// from `mirrors`, or `None` when not yet synced or from an older peer (leaving agents selectable
/// rather than falsely marking them "not installed" from this machine's CLIs).
fn models_text_for<'a>(
    id: &str,
    hub_info: &'a Value,
    mirrors: Option<&crate::mirror::Mirrors>,
    owned: &'a mut Option<String>,
) -> Option<&'a str> {
    if crate::net::far::is(id) {
        let link = crate::net::far::link(id);
        *owned = mirrors.and_then(|m| m.models(&link));
        owned.as_deref()
    } else {
        hub_info["models"].as_str()
    }
}

/// A target that shows a thread (a thread, or a bot, whose chat is one) needs the hub's models info for its picker.
pub fn shows_thread(p: &Value) -> bool { matches!(text(&p["target"],"kind"),"thread"|"bot") }
/// A swarm's page (its add picker) and the New swarm form list the composer's models: they get the hub's models info too (present/swarmform.rs)
pub fn shows_swarm_models(p: &Value) -> bool { (text(&p["target"],"kind")=="room" && p["roomPage"]["swarm"].is_object()) || !text(&p["session"]["drafts"],"@snew").is_empty() || text(p,"action")=="swarm-new" }
/// The uberbot a state names, when it is one of its bots ("" for none)
/// A room the person may rename or delete from its row: this machine's, listed in the sidebar (no bots' exchange, swarm or direct line)
fn room_mine(st: &State, id: &str) -> bool { !id.is_empty() && !id.contains('~') && !id.starts_with("dm:") && st.rooms_nav.get(id).map_or(false,|r|r.listed(id)) }
fn uber_in(st: &State) -> String { let u=setting(st,"uber.bot"); if !u.is_empty() && st.bots_nav.contains_key(u) { u.to_string() } else { String::new() } }
/// The uberbot's row while its home machine does not answer, `(mood, note)`: asleep on a computer (most likely asleep or off), unreachable on a cloud machine: the presence line's word for each (net/presence.rs).
pub fn away_word(cloud: bool) -> (&'static str, &'static str) { if cloud { ("away", "unreachable") } else { ("sleep", "asleep") } }
/// Whether the machine holding the home (`home.at`) is the person's always-on Cloud VM (`alwayson.boat`), from the two settings.
pub fn home_is_cloud(home_at: &str, boat: &str) -> bool {
    let link = |t: &str| serde_json::from_str::<Value>(t).ok().and_then(|v| v["link"].as_str().map(str::to_string)).unwrap_or_default();
    let l = link(home_at); !l.is_empty() && l == link(boat)
}
/// The sidebar's bots: this hub's, then each shown linked machine's (`<link>~<id>`, with its machine's `mark`). The uberbot leads: this hub's own, or with
/// none a linked machine's (`bots::api::uber_shown`, the rule `bots.list` follows), drawn in Bub's place.
fn bots(st: &State, far: &[(String,&State)], un: &Unified, c: &super::sections::Ctx) -> Vec<Value> {
    let (hub,now)=(c.hub,c.now);
    let uber=crate::bots::api::uber_shown(&uber_in(st),&far.iter().map(|(_,f)|uber_in(f)).collect::<Vec<_>>());
    let mut rows=bot_rows(st,st,c,&uber,&Value::Null);
    for (m,f) in far { rows.extend(bot_rows(st,f,c,&uber,&un.mark(m))); }
    rows.sort_by_key(|r| !r["uber"].as_bool().unwrap_or(false)); // (stable: each machine's own order kept)
    // a home move (net/homemove.rs, the setting `home.moving`): the uberbot's own row says where it is going while it goes, and once that it did not
    // while it moves the row says working; a move that did not happen leaves the row as it was (the bot is well and where it was: the presence line
    // over the list carries the failure, net/presence.rs)
    if let Some(("work",_))=crate::net::homemove::moving_note(setting(st,"home.moving"),now) { if let Some(r)=rows.iter_mut().find(|r|r["uber"]==true && r["mark"].is_null()) { r["mood"]=json!("work"); r["note"]=json!("working"); r["cat"]=json!(format!("{}:work",r["look"])); } }
    // the uberbot on a machine that does not answer: asleep, the presence line's own word (away for a cloud machine, which the line says cannot be
    // reached), whatever its last turn there left in its row
    if let Some(r)=rows.iter_mut().find(|r|r["uber"]==true && r["mark"]["away"]==true) {
        let (mood,note)=away_word(home_is_cloud(setting(st,"home.at"),setting(st,crate::net::alwayson::SETTING)));
        r["mood"]=json!(mood); r["note"]=json!(note); r["cat"]=json!(format!("{}:{mood}",r["look"]));
    }
    rows
}
/// One state's bots as sidebar rows (its own only: a mirror's bots are `<link>~<id>`, never re-listed by this hub's state)
/// `work`: the bot's own threads, listed under it (botwork.rs; `here` keeps the folds).
fn bot_rows(here: &State, st: &State, c: &super::sections::Ctx, uber: &str, mark: &Value) -> Vec<Value> {
    let (hub,now)=(c.hub,c.now);
    let far=!mark.is_null();
    let mut bots: Vec<_>=st.bots_nav.iter().filter(|(id,_)|id.contains('~')==far).collect();
    bots.sort_by(|(ia,a),(ib,b)| (**ib==uber).cmp(&(**ia==uber)).then(a.created.cmp(&b.created)).then(ia.cmp(ib))); // the uberbot leads
    let mut name_counts: HashMap<String, usize> = HashMap::with_capacity(bots.len());
    let lowers: Vec<String> = bots.iter().map(|(_, b)| { let l = b.name.to_ascii_lowercase(); *name_counts.entry(l.clone()).or_insert(0) += 1; l }).collect();
    bots.iter().zip(&lowers).map(|((id,b), low)| {
        let name=if name_counts.get(low).copied().unwrap_or(0)>1 { format!("{} ({})",b.name,crate::net::far::local(id)) }else{b.name.clone()};
        let t=st.threads.get(&b.thread);
        let (mood,note)=if crate::state::visible::wants_person(st, &b.thread) { ("wait","needs you") }
            else if t.map_or(false,|t|t.turn==crate::state::Turn::Running) || st.queue.get(&b.thread).map_or(false,|q|!q.is_empty()) {
                if now<=b.talked.saturating_add(60) { ("talk","talking") }else{("work","working")}
            } else if t.map_or(false,|t|t.turn==crate::state::Turn::Failed) { ("error","failed") }
            else if now>t.map_or(0,|t|t.activity).saturating_add(900) { ("sleep","resting") }else{("idle","ready")};
        json!({"id":format!("{hub}|{id}"),"name":name,"title":name,"act":if b.thread.is_empty(){"remote"}else{"bot"},
            "look":b.look,"color":b.color,"mood":mood,"note":note,"about":b.about,"uber":!uber.is_empty()&&**id==uber,"sel":false,"remote":false,"peer":"","cat":format!("{}:{mood}",b.look),"key":id,"link":"",
            "nav":if b.thread.is_empty(){format!("@remote:{id}")}else{format!("{hub}|{}",b.thread)},"mark":mark,"menu":bot_menu(id,&b.name,!far && **id!=uber),"work":super::botwork::work(here,st,c,id,&name,mark)})
    }).collect()
}
/// The sidebar's rooms (permanent ones only: a bots' exchange, `RoomNav.ephemeral`, is never listed): this hub's, then each shown linked machine's (with its `mark`); a room kept on both machines (a room shared across them) is listed once, as this hub's.
fn rooms(st: &State, far: &[(String,&State)], un: &Unified, hub: &str) -> Vec<Value> {
    let mut rows=room_rows(st,hub,&Value::Null,&|_|false);
    for (m,f) in far { rows.extend(room_rows(f,hub,&un.mark(m),&|id| st.rooms_nav.contains_key(&crate::net::far::local(id)))); }
    rows
}
/// A room's name in a list; `dup`: another there has it, so its id tells them apart
pub(super) fn room_name(id: &str, r: &crate::state::RoomNav, dup: bool) -> String { if dup { format!("{} · {}",r.name,crate::net::far::local(id)) } else { r.name.clone() } }
/// `project`: the one project a room belongs to (`State::room_project`): its row lists it (present/sections.rs), so the clients' Crew list leaves it out; "" for the rest.
fn room_rows(st: &State, hub: &str, mark: &Value, here: &dyn Fn(&str)->bool) -> Vec<Value> {
    let far=!mark.is_null();
    let mut rooms: Vec<_>=st.rooms_nav.iter().filter(|(id,r)|r.listed(id) && id.contains('~')==far && !here(id)).collect(); rooms.sort_by_key(|(id,_)|*id);
    let mut name_counts: HashMap<String, usize> = HashMap::with_capacity(rooms.len());
    let lowers: Vec<String> = rooms.iter().map(|(_, r)| { let l = r.name.to_ascii_lowercase(); *name_counts.entry(l.clone()).or_insert(0) += 1; l }).collect();
    rooms.iter().zip(&lowers).map(|((id,r), low)| {
        let dup = name_counts.get(low).copied().unwrap_or(0) > 1;
        json!({"id":format!("{hub}|{id}"),"name":room_name(id,r,dup),"members":r.members,"project":st.room_project(r).unwrap_or(""),"sel":false,"nav":format!("@room:{id}"),"mark":mark,"menu":room_menu(id,!far)})
    }).collect()
}
/// A bot row's right-click menu (the clients draw it as it is): Delete bot for this machine's bots but the uberbot (`side-bot-delete`, asked
/// twice; `note`: what goes with it, the confirm's words, bots/api.rs `delete_ask`), none otherwise. The hub has no bot rename (a bot's name is its address in rooms and mentions).
fn bot_menu(id: &str, name: &str, mine: bool) -> Value {
    if !mine { return json!([]) }
    json!([{"id":"delete","label":"Delete bot","action":"side-bot-delete","value":id,"confirm":true,"note":crate::bots::api::delete_ask(name)["body"]}])
}
/// A room row's right-click menu: this machine's rooms can be renamed and deleted (`room-rename`, `room-delete`, asked twice); a linked machine's room is that machine's.
pub(super) fn room_menu(id: &str, mine: bool) -> Value {
    if !mine { return json!([]) }
    json!([{"id":"rename","label":"Rename","action":"room-rename","value":id},{"id":"delete","label":"Delete room","action":"room-delete","value":id,"confirm":true}])
}
/// Enter in the search (Find.go): the first project shown, its top thread. The query is dropped; a project with no thread goes nowhere (a new thread is the + beside it).
fn find_go(st: &State,p: &Value) -> Option<Value> {
    let q=text(&p["session"]["drafts"],"@f.pq").trim().to_string();
    let open: HashSet<String>=HashSet::new();
    let opts=sidebar::Opts { hub:text(p,"hub"),now:p["now"].as_u64().unwrap_or(0)/1000,selected:"",open:&open,older_open:true,query:&q };
    let plan=sidebar::plan(st,&opts);
    let named=|id:&str| q.is_empty() || st.projects.get(id).map_or(false,|pr|fuzzy_hit(&pr.title,&q));
    // the first project the search shows: its top thread, its top match when only its threads answered; failing those, a chat of the Conversation history
    let first=plan.ids().into_iter().find(|id| named(id) || plan.has_hit(id)).map(str::to_string);
    let top=first.and_then(|f| st.threads.iter().filter(|(_,t)|t.project==f && !t.archived && !t.deleted && (named(&f) || sidebar::word_hit(&t.title,&q))).max_by_key(|(id,t)|(t.pinned,t.activity,id.as_str().to_string())).map(|x|x.0.clone()))
        .or_else(|| plan.legacy(true).0.first().and_then(|r|r["id"].as_str()).map(|i|i.rsplit('|').next().unwrap_or("").to_string()))?;
    let mut c=p.clone(); c["action"]=json!("select"); c["value"]=json!(format!("{}|{top}",text(p,"hub")));
    c["session"]["drafts"]["@f.pq"]=json!("");
    Some(c)
}
#[cfg(test)]
pub fn recent(st: &State,p: &Value) -> Option<Value> { recent_far(st,&[],p) }
/// `recent` with the linked machines' display-only states (`crate::mirror`): `(machine, state)`, their projects after this hub's own, each labelled by machine.
/// Nothing of theirs is read for a decision: every action and the open thread are this hub's (`st`).
#[cfg(test)]
pub fn recent_far(st: &State,far: &[(String,&State)],p: &Value) -> Option<Value> { let marks=far.iter().map(|(n,_)|(n.clone(),crate::mirror::mark_of(n,false))).collect(); recent_unified(st,far,&Unified{ far:&HashMap::new(), marks:&marks, here:"", rows:&HashMap::new() },p) }
/// One repository on two machines is one project: `far` maps a linked machine's project (`<link>~<id>`) to this hub's project of the
/// same origin (`crate::mirror::unify`); `marks` is each shown machine's marker by name (`crate::mirror::mark_of`), on every row of its threads.
/// `here` is this machine's name, for the machine switcher ("" when it is not known yet).
/// `rows` is per row owner (`crate::present::merged::Join::rows`): its key, name, machine chips and the copies only the registry knows.
pub struct Unified<'a> { pub far: &'a HashMap<String,String>, pub marks: &'a HashMap<String,Value>, pub here: &'a str, pub rows: &'a HashMap<String,Value> }
impl Unified<'_> { fn mark(&self,machine: &str) -> Value { self.marks.get(machine).cloned().unwrap_or_else(||crate::mirror::mark_of(machine,false)) } }
/// The join over this hub's mirrors and the registry: what the sidebar and data/1 draw from.
#[cfg(test)]
pub fn join_full(st: &State,far: &[(String,&State)],m: &crate::mirror::Mirrors) -> super::merged::Join {
    join_full_with_merged(st, far, m).0
}
/// Cached O(1) `join_full` backed by the shared `Join` + `CachedMerged` cache.
pub fn join_full_cached(st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors) -> Arc<super::merged::Join> {
    let reg = crate::net::registry::cached_arc();
    shared_join_and_merged(st, far, m, &reg).0
}
/// `join_full` also returning the `MergedProject` list so `Recent::view` can pass it straight to `sections` without recomputing `merged_projects_in` a second time.
#[cfg(test)]
pub fn join_full_with_merged<'a>(st: &'a State,far: &[(String,&'a State)],m: &crate::mirror::Mirrors) -> (super::merged::Join, Vec<super::merged::MergedProject<'a>>) {
    let reg = crate::net::registry::cached_arc();
    join_full_with_merged_reg(st, far, m, &reg)
}
fn merged_list_with_reg<'a>(st: &'a State, far: &[(String, &'a State)], m: &crate::mirror::Mirrors, reg: &[super::merged::RegProject]) -> Vec<super::merged::MergedProject<'a>> {
    let here = m.here();
    let local_roots: Vec<&str> = st.projects.values().filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.as_str()).collect();
    let root_meta = crate::mirror::origins_and_rels_of_roots(&local_roots);
    let local_origin = |r: &str| root_meta.get(r).map(|(o, _)| o.clone()).unwrap_or_default();
    let local_rel = |r: &str| root_meta.get(r).map(|(_, rel)| rel.clone()).unwrap_or_default();
    // Precompute `away` flags once per linked machine (avoiding repeated mirror mutex locks + JSON mark allocations per project).
    let away_map: crate::state::FastMap<&str, bool> = far.iter().map(|(n, _)| (n.as_str(), m.mark(n)["away"] == true)).collect();
    let away = |n: &str| away_map.get(n).copied().unwrap_or_else(|| m.mark(n)["away"] == true);
    let mut list = super::merged::merged_projects_in(st, far, &away, &|id| m.origin(id), &|id| m.rel(id), &here, reg, &local_origin, &local_rel);
    crate::mirror::live_chips_all(m, &mut list); // (a linked machine whose history has not come yet is on, not off)
    m.label_chips(&mut list);
    list
}
fn join_full_with_merged_reg<'a>(st: &'a State, far: &[(String, &'a State)], m: &crate::mirror::Mirrors, reg: &[super::merged::RegProject]) -> (super::merged::Join, Vec<super::merged::MergedProject<'a>>) {
    let list = merged_list_with_reg(st, far, m, reg);
    let mut j=super::merged::join_of(&list,&far.iter().map(|(n,_)|n.clone()).collect::<Vec<_>>());
    // a project every machine of which is off: a row of its own, drawn from the registry (`@off:<key>`)
    for p in super::merged::all_off(&list) { let mut r=super::merged::row_json(p); r["off"]=json!({"copies":p.ids.iter().map(|(m,i)|json!({"machine":m,"id":i})).collect::<Vec<_>>(),"threads":p.threads.iter().map(|t|json!({"machine":t.machine,"id":t.id,"title":t.title,"status":t.status,"activity":t.activity,"pinned":t.pinned})).collect::<Vec<_>>()}); r["machineChips"]=r["machines"].take(); j.rows.insert(format!("@off:{}",p.key),r); }
    (j, list)
}
/// The machine switcher over the sidebar, when machines are linked: every machine, this one, then each linked one (an away one says so).
/// `value` is what `side-machine` takes; `on` the one in force.
pub fn machine_switch(far: &[(String,&State)],un: &Unified,pick: &str) -> Value {
    let here=if un.here.is_empty() { "This machine".to_string() } else { text(&un.mark(un.here),"short").to_string() };
    let mut v=vec![json!({"value":"","label":"All","on":pick.is_empty(),"away":false,"hint":"Every machine"}),
                   json!({"value":"@here","label":here,"on":pick=="@here","away":false,"hint":"This machine"})];
    // by label: links come in the order of their ids, which says nothing to a person
    let mut marks: Vec<(&String,Value)>=far.iter().map(|(n,_)|(n,un.mark(n))).collect(); marks.sort_by_cached_key(|(n,m)|(text(m,"short").to_lowercase(),(*n).clone()));
    for (n,m) in marks { let away=m["away"].as_bool().unwrap_or(false);
        v.push(json!({"value":n,"label":m["short"],"on":pick==n,"away":away,"hint":if away { format!("{n} · away") } else { n.clone() }})); }
    json!(v)
}
/// A project of this machine that is also on linked machines: where its New thread can start, this machine first (`value` is the
/// project id `new-thread` takes there). An away machine's is offered too, and says so: the request waits for that machine's answer.
pub fn new_on<'a>(local: &str,linked: impl Iterator<Item=(&'a str,&'a str)>,un: &Unified) -> Value {
    let here=if un.here.is_empty() { "this machine".to_string() } else { text(&un.mark(un.here),"short").to_string() };
    let mut v=vec![json!({"value":local,"label":format!("New thread on {here}"),"away":false})];
    let mut seen=HashSet::new();
    for (m,fid) in linked { if !seen.insert(m) { continue } let mk=un.mark(m); let away=mk["away"].as_bool().unwrap_or(false);
        v.push(json!({"value":fid,"label":format!("New thread on {}{}",text(&mk,"short"),if away {" (away)"} else {""}),"away":away})); }
    json!(v)
}
/// A row drawn from a linked machine's copy (none here) that other machines share: a new thread on each of them, the drawing one first.
pub fn new_on_far<'a>(copies: impl Iterator<Item=(&'a str,&'a str)>,un: &Unified) -> Value {
    let mut seen=HashSet::new(); let mut v=vec![];
    for (m,fid) in copies { if !seen.insert(m) { continue } let mk=un.mark(m); let away=mk["away"].as_bool().unwrap_or(false);
        v.push(json!({"value":fid,"label":format!("New thread on {}{}",text(&mk,"short"),if away {" (away)"} else {""}),"away":away})); }
    json!(v)
}
/// A machine only the registry knows (it is off): its chip as `merged` makes them.
fn off_mark(row: Option<&Value>,machine: &str) -> Value {
    row.and_then(|r|r["machineChips"].as_array()).and_then(|a|a.iter().find(|c|text(c,"name")==machine).cloned()).unwrap_or_else(||{ let mut m=crate::mirror::mark_of(machine,true); m["state"]=json!("off"); m["dim"]=json!(true); m })
}
/// A registry thread (its machine is off) as a sidebar row: dimmed, not opened (`off`), its machine's chip as its mark.
fn off_thread(t: &Value,row: Option<&Value>,hub: &str,now: u64) -> Value {
    let m=text(t,"machine"); let mk=off_mark(row,m);
    json!({"depth":0,"expanded":false,"children":0,"id":format!("{hub}|{}",text(t,"id")),"title":text(t,"title"),"state":"idle","ago":crate::sidebar::ago(now,t["activity"].as_u64().unwrap_or(0)),
        "agents":"","pinned":t["pinned"],"status":text(t,"status"),"want":"","canChild":false,"lead":[],"trail":[],"off":true,"machine":m,"mark":mk})
}
/// The machine picker of a merged row (D6), on its `newOn` (the + and the composer offer these; the first is where it runs by default):
/// this machine's copy first, else the most recently active machine's; an away machine's entry says "Wait for <machine>" (a held launch: the far
/// outbox delivers it when that machine answers); "Clone it here" when this machine has no copy and the project has a remote; "A Boat (fresh
/// clone)" when it has a remote, disabled until a Boat account is connected (`net::registry::boat_ready`). `runsOn` says where: "runs on desktop".
pub fn picker(project: &mut Value,row: &Value,here: &str) { picker_on(project,row,here,"") }
/// `picker` with the person's choice in this window (`@runon.<project>`, the `run-on` action): that entry first and `on`, and `runsOn` names it.
pub fn picker_on(project: &mut Value,row: &Value,here: &str,chosen: &str) {
    let default=if chosen.is_empty() { text(&row["default"],"id").to_string() } else { chosen.to_string() };
    let mut on: Vec<Value>=project["newOn"].as_array().cloned().unwrap_or_default();
    if on.is_empty() && !default.is_empty() { on.push(json!({"value":default,"label":"New thread","away":false})); }
    // the machine picked is no longer listed (it went off and its copy left the live rows): it stays the choice, as one to wait for; never
    // another machine in its place (the line says it is away, the person picks another or waits)
    if !chosen.is_empty() && !on.iter().any(|o| text(o,"value")==chosen) {
        let dim: Vec<&str>=row["machineChips"].as_array().into_iter().flatten().filter(|c|c["dim"]==true).filter_map(|c|c["short"].as_str()).collect();
        let name=if dim.len()==1 { dim[0].to_string() } else { "that machine".to_string() };
        on.push(json!({"value":chosen,"label":format!("New thread on {name} (away)"),"away":true}));
    }
    on.sort_by_key(|o| text(o,"value")!=default);
    for o in on.iter_mut() { if o["away"]==true { let l=text(o,"label").trim_start_matches("New thread on ").trim_end_matches(" (away)").to_string(); o["label"]=json!(format!("Wait for {l}")); o["kind"]=json!("wait"); } else { o["kind"]=json!("machine"); } }
    let here_has=row["machineChips"].as_array().map_or(false,|c|c.iter().any(|c|c["here"]==true));
    let origin=text(row,"origin");
    if !origin.is_empty() && !here_has { on.push(json!({"value":origin,"label":"Clone it here","away":false,"kind":"clone","action":"proj-clone"})); }
    if !origin.is_empty() { on.push(json!({"value":origin,"label":"A Cloud VM (fresh clone)","away":false,"kind":"boat","action":"proj-boat","disabled":!crate::net::registry::boat_ready()})); }
    let first=on.first().cloned().unwrap_or(Value::Null);
    if let Some(f)=on.first_mut() { if matches!(f["kind"].as_str(),Some("machine")|Some("wait")) { f["on"]=json!(true); } }
    // the machine the first entry is on: a linked copy's id is `<link>~<id>`; its chip says which machine that is
    let first_id=text(&first,"value");
    let chip_short=|is: &dyn Fn(&Value)->bool| row["machineChips"].as_array().and_then(|c|c.iter().find(|c|is(c))).map(|c|text(c,"short").to_string());
    let waiting=text(&first,"label").strip_prefix("Wait for ").map(str::to_string);
    let m=if let Some(w)=waiting.filter(|_|first_id.contains('~')) { w } else if !first_id.contains('~') { if here.is_empty() { "this machine".to_string() } else { chip_short(&|c|c["here"]==true).unwrap_or_else(||crate::machine_label::label(here)) } } else {
        let ids=row["ids"].as_array().cloned().unwrap_or_default();
        let mach=ids.iter().find(|i|text(i,"id")==first_id).map(|i|text(i,"machine").to_string()).unwrap_or_else(||text(&row["default"],"machine").to_string());
        chip_short(&|c|text(c,"name")==mach).unwrap_or_else(||crate::machine_label::label(&mach)) };
    // the machine picked is away: the line says so (Wait for it, or pick another); it never falls back to another machine by itself
    let away=first["away"]==true;
    project["runsOn"]=json!(if m.is_empty() { String::new() } else if away { format!("{m} is away") } else { format!("runs on {m}") });
    project["newOn"]=json!(on);
}
fn link_with_candidates(rows: &HashMap<String, Value>) -> Vec<(&str, &str, String)> {
    let mut cands: Vec<(&str, &str, String)> = rows.iter()
        .filter(|(o, r)| text(r, "origin").is_empty() && !o.starts_with("@off:") && !r["machineChips"].as_array().map_or(false, |c| c.iter().any(|c| c["here"] == true)))
        .map(|(o, r)| {
            let m = r["machineChips"][0]["short"].as_str().unwrap_or("");
            (o.as_str(), text(r, "key"), format!("Link with {} on {m}", text(r, "name")))
        })
        .collect();
    cands.sort_by(|a, b| a.2.cmp(&b.2));
    cands
}
fn link_with_using(owner: &str, rows: &HashMap<String, Value>, cands: &[(&str, &str, String)]) -> Value {
    let Some(me) = rows.get(owner) else { return json!([]) };
    if !text(me, "origin").is_empty() { return json!([]) }
    let mine = text(me, "key");
    let linked = me["machineChips"].as_array().map_or(0, |c| c.len()) > 1;
    let mut v: Vec<Value> = Vec::with_capacity(cands.len() + usize::from(linked));
    if linked { v.push(json!({"label":"Unlink","value":format!("{owner}|")})); }
    for (o, key, label) in cands {
        if *o != owner && *key != mine {
            v.push(json!({"label": label, "value": format!("{owner}|{key}")}));
        }
    }
    json!(v)
}
/// The merged row's own fields on a sidebar project: `key`, `machineChips` (every machine with a copy: here/on/away/off, dimmed when away or
/// off, a `note` "desktop is off"), and the threads of its machines that are off, from the registry, after the live ones.
fn merged_fields(project: &mut Value,row: Option<&Value>,hub: &str,now: u64,here: &str,drafts: &Value) {
    let Some(r)=row else { return };
    let own=text(project,"id").rsplit('|').next().unwrap_or("").to_string();
    project["key"]=r["key"].clone(); project["machineChips"]=r["machineChips"].clone(); picker_on(project,r,here,text(drafts,&format!("@runon.{own}")));
    let off: Vec<Value>=r["off"]["threads"].as_array().into_iter().flatten().map(|t|off_thread(t,row,hub,now)).collect();
    if !off.is_empty() { if let Some(a)=project["threads"].as_array_mut() { a.extend(off); } }
}
/// A project all of whose machines are off: its row from the registry (`@off:<key>`), threads dimmed, nothing to start there.
fn off_project(id: &str,r: &Value,hub: &str,now: u64) -> Value {
    let threads: Vec<Value>=r["off"]["threads"].as_array().into_iter().flatten().map(|t|off_thread(t,Some(r),hub,now)).collect();
    let marks: Vec<Value>=r["machineChips"].as_array().cloned().unwrap_or_default();
    json!({"machine":"","quiet":false,"id":format!("{hub}|{id}"),"title":text(r,"name"),"root":text(r,"folder"),"icon":r["icon"],"color":r["color"],"css":r["css"],"open":false,
        "snoozedShelf":"Snoozed","shelf":"Settled 0","settledCount":0,"value":"","archOpen":false,"archivedCount":0,"threads":threads,"snoozed":[],"settled":[],"archived":[],
        "key":r["key"],"machineChips":marks,"marks":marks,"also":crate::sidebar::also_label(&marks).replacen("also on","on",1),"off":true,"newOn":[]})
}
/// The switcher's pick over merged rows: "@here" keeps the rows this machine has a copy of and their rows of this machine (no mark); a machine's
/// name keeps the rows that machine has and its rows. A row with no merged fields (no join yet) is judged by its own machine.
pub fn pick_filter(projects: Vec<Value>,pick: &str) -> Vec<Value> {
    let here=pick=="@here";
    let mine=|r: &Value| if here { r.get("mark").map_or(true,|m|m.is_null()) } else { r["mark"]["name"]==json!(pick) };
    projects.into_iter().filter_map(|mut p| {
        let has=match p["machineChips"].as_array() { Some(c) => c.iter().any(|c| if here { c["here"]==json!(true) } else { c["name"]==json!(pick) }), None => if here { text(&p,"machine").is_empty() } else { text(&p,"machine")==pick || p["machines"].as_array().map_or(false,|a|a.iter().any(|m|m==&json!(pick))) } };
        if !has { return None }
        for k in ["threads","snoozed","settled","archived"] { if let Some(a)=p[k].as_array_mut() { a.retain(|r|mine(r)); } }
        let n=p["settled"].as_array().map_or(0,|a|a.iter().filter(|r|r["depth"].as_u64().unwrap_or(0)==0).count());
        if p["open"]==json!(true) { p["settledCount"]=json!(n); p["shelf"]=json!(format!("Settled {n}")); }
        Some(p)
    }).collect()
}
/// The merged project rows the sections are drawn from (present/merged.rs `merged_projects`, with the registry the home sent last). A linked
/// machine's project takes its origin from `FAR_ORIGINS` (set by the bound screen from the mirrors for the request), else from the project here
/// it is unified with (`un.far`).
/// The chips follow `mirror::live_chips` (a machine known only from the registry that is linked and answering is on), with the hub's mirrors
/// the bound screen set for the request (`SECTION_HUB`); none in a test or the oracle.
pub fn merged_here<'a>(st: &'a State,far: &[(String,&'a State)],un: &Unified) -> Vec<super::merged::MergedProject<'a>> {
    match SECTION_HUB.with(|h|h.borrow().upgrade()) { Some(hub) => merged_with(st,far,un,Some(hub.mirrors()),&crate::net::registry::cached()), None => merged_with(st,far,un,None,&crate::net::registry::cached()) }
}
/// `merged_here` with the mirrors the chips are judged by (None: as `merged_projects` made them).
pub fn merged_with<'a>(st: &'a State,far: &[(String,&'a State)],un: &Unified,m: Option<&crate::mirror::Mirrors>,reg: &[super::merged::RegProject]) -> Vec<super::merged::MergedProject<'a>> {
    let origin=|id: &str| FAR_ORIGINS.with(|o|o.borrow().get(id).cloned()).filter(|o|!o.is_empty())
        .or_else(||un.far.get(id).and_then(|l|st.projects.get(l)).map(|p|crate::mirror::origin_of_root(&p.root))).unwrap_or_default();
    // (a copy's folder in its repository: as its machine said, else that of the copy here it joins)
    let rel=|id: &str| m.map(|m|m.rel(id)).filter(|r|!r.is_empty())
        .or_else(||un.far.get(id).and_then(|l|st.projects.get(l)).map(|p|crate::mirror::repo_rel_of_root(&p.root))).unwrap_or_default();
    let mut list=super::merged::merged_projects_in(st,far,&|n|un.mark(n)["away"]==json!(true),&origin,&rel,un.here,reg,&|r|crate::mirror::origin_of_root(r),&|r|crate::mirror::repo_rel_of_root(r));
    if let Some(m)=m { crate::mirror::live_chips_all(m, &mut list); m.label_chips(&mut list); }
    list
}
thread_local! {
    /// the hub the bound screen presents for, on this thread (its mirrors judge the chips: `merged_here`)
    static SECTION_HUB: std::cell::RefCell<Weak<Hub>> = std::cell::RefCell::new(Weak::new());
    /// a linked machine's project id -> its origin (`Mirrors::origin`), for the request being presented on this thread
    static FAR_ORIGINS: std::cell::RefCell<HashMap<String,String>> = Default::default();
}
/// The marker in the header of a thread drawn from `tst`: that machine's (full name), or none when it is this hub's state.
fn header_mark(far: &[(String,&State)],tst: &State,un: &Unified) -> Option<Value> { far.iter().find(|(_,f)|std::ptr::eq(*f,tst)).map(|(m,_)|un.mark(m)) }
/// `link-file`: the plan (present/filelink.rs) carried out. Another thread: the target moves to it with its viewer open on the file (as `link-far`);
/// the thread on show: presented as it is with the viewer's patch and its watch; a file of no design in no project: the system opens it.
/// What `link-file` does to the session, before it is presented: the thread it opens (and the thread on show), the session with that
/// thread's viewer on the file, and the commands (its watch); or a note, or a path for the system (a file of no design in no project).
enum LinkFile { Open { thread: String, shown: String, session: Value, cmds: Vec<Value> }, Note(&'static str), Os(String) }
fn link_file_of(st: &State,far: &[(String,&State)],p: &Value,href: &str) -> LinkFile {
    use super::filelink::{plan, Plan};
    let hub=text(p,"hub").to_string();
    let mut session=p.get("session").filter(|s|s.is_object()).cloned().unwrap_or(json!({}));
    for k in ["open","drafts"] { if !session[k].is_object() { session[k]=json!({}); } }
    let shown=match p["target"]["kind"].as_str() {
        Some("thread") => text(&p["target"],"id").to_string(),
        Some("bot") => {
            let chat=text(&p["botPage"],"chat");
            if !chat.is_empty() { chat.to_string() } else { st.bots_nav.get(text(&p["target"],"id")).map(|b|b.thread.clone()).unwrap_or_default() }
        }
        Some("room") => super::swarmform::viewer_thread(&p["roomPage"]),
        _ => String::new(),
    };
    let shown=shown.rsplit_once('|').map_or(shown.as_str(),|(_,r)|r).to_string();
    let reference = crate::md::refs::parse(crate::data::link::split_line(href).0).filter(|r| r.kind=="file");
    let scope = reference.as_ref().and_then(|r| r.rest.first()).map_or("", String::as_str);
    let target = if scope.contains('~') { scope } else { &shown };
    if target.contains('~') {
        let Some((peer, thread)) = far.iter().find_map(|(_, peer)| {
            if peer.threads.get(target).is_some_and(|t| !t.deleted) { return Some((*peer, target.to_string())) }
            super::filelink::thread_for(peer, target, &shown).map(|thread| (*peer, thread))
        }) else { return LinkFile::Note("That file is not on this hub.") };
        let root = super::viewer::root_of(peer, &thread);
        let raw = if let Some(mut r) = reference {
            if !r.rest[0].contains('~') { r.rest[0] = crate::net::far::id(&crate::net::far::link(&thread), &r.rest[0]); }
            let Some(path) = super::filelink::file_ref(peer, &r.rest) else { return LinkFile::Note("That file is not on this hub.") };
            path
        } else { href.to_string() };
        let Some(rel) = super::filelink::peer_relative(&root, &raw) else { return LinkFile::Note("That file is not in this project.") };
        session["sel"] = json!(thread);
        let Some(o) = super::viewer::files_action(peer, &hub, &session, "fm-open", &rel) else { return LinkFile::Note("That file does not open here.") };
        crate::session::patch::merge(&mut session, &o.patch);
        session["drafts"]["@ppage"]=json!("");
        return LinkFile::Open { thread, shown, session, cmds:o.before }
    }
    let home=crate::plat::dirs::home_or_empty();
    // a design file named alone (`main.kicad_sch`) that is not at the thread's root: the one of that name below it
    let base=super::filelink::root_of(st,&shown);
    let bare=crate::data::link::split_line(href.trim()).0.to_string();
    let found=if !base.is_empty() && !bare.contains('/') && !super::offdisk::is_file(&format!("{base}/{bare}")) { let (b,n)=(base.clone(),bare.clone()); super::offdisk::kept("named",&format!("{base}\n{bare}"),super::offdisk::LATE,move||super::filelink::find_named(&b,&n)).flatten() } else { None };
    let href=found.as_deref().unwrap_or(href);
    let (thread,out)=match plan(st,&shown,href,&home,&|x| super::offdisk::is_file(x)) {
        Plan::Note(n) => return LinkFile::Note(n),
        Plan::Os(path) => return LinkFile::Os(path),
        Plan::Open { thread, open, action, value } => {
            for (k,v) in open { session["open"][k]=json!(v); }
            session["sel"]=json!(thread);
            let o=if action=="view" { super::viewer::view_action(st,&hub,&session,&value) } else { super::viewer::files_action(st,&hub,&session,action,&value) };
            (thread,o)
        }
        Plan::Scoped { thread, kind, path } => { session["sel"]=json!(thread); let o=super::filelink::scoped_view(st,&hub,&session,kind,&path); (thread,o) }
    };
    let Some(o)=out else { return LinkFile::Note("That file does not open here.") };
    crate::session::patch::merge(&mut session,&o.patch);
    session["drafts"]["@ppage"]=json!(""); // (a project page on show shuts: the thread and its viewer are what the link opens)
    LinkFile::Open { thread, shown, session, cmds: o.before }
}
/// `link-file` carried out. Another thread: the target moves to it with its viewer open on the file (as `link-far`); the thread on show:
/// presented as it is with the viewer's patch and its watch first; a file of no design in no project: the system opens it, as before.
fn link_file(st: &State,far: &[(String,&State)],un: &Unified,p: &Value,href: &str) -> Option<Value> {
    if !mine(p) { return refused("target.or-native-sidebar") }
    let hub=text(p,"hub").to_string();
    let mut c=p.clone(); c["action"]=json!(""); c["value"]=json!("");
    match link_file_of(st,far,p,href) {
        LinkFile::Note(n) => { c["action"]=json!("link-note"); c["value"]=json!(n); recent_unified(st,far,un,&c) }
        LinkFile::Os(path) => {
            let mut v=recent_unified(st,far,un,&c)?; let rid=v["session"]["rid"].as_u64().unwrap_or(0);
            if let Some(a)=v["cmds"].as_array_mut() { a.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"file.open","p":{"path":path,"how":"open"}}).to_string()})); }
            v["session"]["rid"]=json!(rid+1); Some(v)
        }
        LinkFile::Open { thread, shown, session, cmds } if p["target"]["kind"]!="thread" || thread!=shown =>
            Some(json!({"remoteReady":false,"nextTarget":{"kind":"thread","id":thread},"session":session,"cmds":cmds,"local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})),
        LinkFile::Open { session, cmds: first, .. } => {
            c["session"]=session;
            let mut v=recent_unified(st,far,un,&c)?;
            let mut cmds=first; cmds.extend(v["cmds"].as_array().cloned().unwrap_or_default()); v["cmds"]=json!(cmds);
            Some(v)
        }
    }
}
/// The Settings page a `backplane://settings/<page>` link names, when it is one of Settings' pages.
pub fn settings_link(href: &str) -> Option<&'static str> {
    let page=href.trim().strip_prefix("backplane://settings/")?.split(['#','?']).next()?.trim_end_matches('/');
    let page=super::settings::canon(page); // a page folded into another (web, ring, import) opens the one that holds it
    super::settings::PAGES.iter().map(|(id,_)|*id).find(|id|*id==page)
}
/// A swarm row's button (`swarm-need`): the request to present instead (its page, the member's thread, Settings › Agents, or nothing new) and the `swarm.act`
/// parameters to send with it. None: not a live swarm of this hub, or not one of its members.
pub fn swarm_need_act(st: &State,p: &Value) -> Option<(Value,Option<Value>)> {
    let hub=text(p,"hub"); let bare=|v: &str| v.strip_prefix(&format!("{hub}|")).unwrap_or(v).to_string();
    let mut it=text(p,"value").split('\u{1f}'); let (room,act,thread)=(bare(it.next()?),it.next()?.to_string(),bare(it.next().unwrap_or("")));
    let r=st.rooms_nav.get(&room).filter(|r| r.swarm_live())?;
    if !thread.is_empty() && !r.threads.contains(&thread) { return None }
    let mut c=p.clone();
    let go=|c: &mut Value,a: &str,v: String| { c["action"]=json!(a); c["value"]=json!(v); };
    let q=|a: &str| { let mut q=json!({"room":room,"action":a}); if !thread.is_empty() { q["thread"]=json!(thread) } Some(q) };
    match act.as_str() {
        "board" => { go(&mut c,"room",room.clone()); Some((c,None)) }
        "open" if !thread.is_empty() => { go(&mut c,"select",format!("{hub}|{thread}")); Some((c,None)) }
        "signin" if !thread.is_empty() => {
            let prov=st.threads.get(&thread).map(|t| t.provider.as_str()).unwrap_or("");
            if matches!(prov,"claude"|"codex") { go(&mut c,"settings-page","agents".into()) } else { go(&mut c,"select",format!("{hub}|{thread}")) }
            Some((c,q("signin"))) }
        "resume"|"raise"|"pause"|"stop" => { go(&mut c,"open-thread",String::new()); Some((c,q(&act))) }
        "retry"|"move" if !thread.is_empty() => { go(&mut c,"open-thread",String::new()); Some((c,q(&act))) }
        _ => None,
    }
}
/// What `view` and `view-show` do with a page change the viewer made: the session's patch, its commands after the request's reads, the fab's look
/// (`fab_tail`) and, when the viewer opened on a drawing from anything else, the project's boards asked for.
fn applied_view(st: &State,hub: &str,thread: &str,session: &mut Value,read_cmds: &[Value],o: super::viewer::ViewOut) -> Vec<Value> {
    crate::session::patch::merge(session,&o.patch);
    let mut cmds=[read_cmds.to_vec(),o.before].concat();
    crate::session::dispatch::fab_tail(&crate::session::dispatch::StateFacts(st),hub,session,&mut cmds);
    if o.boards_look {
        let rid=session["rid"].as_u64().unwrap_or(0);
        cmds.push(json!({"type":"send","hub":hub,"text":format!("{{\"id\":{rid},\"m\":\"boards.list\",\"p\":{{\"thread\":{}}}}}",serde_json::to_string(thread).unwrap_or_default())}));
        session["rid"]=json!(rid+1);
    }
    cmds
}
/// `recent_far` with projects shared across machines shown once (`Unified`).
pub fn recent_unified(st: &State,far: &[(String,&State)],un: &Unified,p: &Value) -> Option<Value> {
    recent_unified_with_merged(st, far, un, None, p)
}
fn recent_unified_with_merged<'a>(st: &'a State,far: &[(String,&'a State)],un: &Unified,pre_merged: Option<&[super::merged::MergedProject<'a>]>,p: &Value) -> Option<Value> {
    recent_unified_with_merged_env(st, far, un, pre_merged, p, ViewEnv::default())
}
fn recent_unified_with_merged_env<'a>(st: &'a State,far: &[(String,&'a State)],un: &Unified,pre_merged: Option<&[super::merged::MergedProject<'a>]>,p: &Value,env: ViewEnv<'_>) -> Option<Value> {
    recent_unified_with_merged_env_presented(st, far, un, pre_merged, p, ViewEnv { defer_snap: false, ..env }).map(|pr| pr.value)
}
fn recent_unified_with_merged_env_presented<'a>(st: &'a State,far: &[(String,&'a State)],un: &Unified,pre_merged: Option<&[super::merged::MergedProject<'a>]>,p: &Value,env: ViewEnv<'_>) -> Option<crate::presenter::Presented> {
    let (mut pr, pack_plan) = recent_unified_with_merged_env_presented_inner(st, far, un, pre_merged, p, env)?;
    if let (Some(cm), Some(plan)) = (env.cache, pack_plan) {
        pr.snap = finish_deferred_pack(cm, plan);
    }
    Some(pr)
}
/// gpui.press.elsewhere (i18n/en.msg)
const PRESS_ELSEWHERE: &str = "Nothing was changed: that button was for a thread that is no longer open here. Open it and press again.";
fn recent_unified_with_merged_env_presented_inner<'a>(st: &'a State,far: &[(String,&'a State)],un: &Unified,pre_merged: Option<&[super::merged::MergedProject<'a>]>,p: &Value,env: ViewEnv<'_>) -> Option<(crate::presenter::Presented, Option<DeferredSidebarPack>)> {
    prof!("present.unified");
    let plain = |v: Value| (crate::presenter::Presented { value: v, snap: None, snap_bots_in_body: false, picker_agents: None, thread_entries: None, viewer_mech: None, project_page: None, usage: None }, None);
    let hub_info = env.hub_info(p);
    if text(p,"action")=="proj-go" { match find_go(st,p) { Some(c)=>return recent_unified(st,far,un,&c).map(plain), None=>{ let mut c=p.clone(); c["action"]=json!("proj-find-q"); c["value"]=json!(""); return recent_unified(st,far,un,&c).map(plain) } } }
    // a file clicked in a message or a note (present/filelink.rs): its project's thread and the viewer tab that draws it, never the system's app;
    // a `backplane://file/<scope>/<path>` link is the same
    if text(p,"action")=="link-file" { let href=text(p,"value").to_string(); return link_file(st,far,un,p,&href).map(plain) }
    if text(p,"action")=="link-open" { if let Some(r)=crate::md::refs::parse(crate::data::link::split_line(text(p,"value").trim()).0).filter(|r|r.kind=="file") {
        if text(&p["target"],"id").contains('~') || r.rest.first().is_some_and(|s| s.contains('~')) {
            return link_file(st,far,un,p,text(p,"value")).map(plain)
        }
        let Some(path)=super::filelink::file_ref(st,&r.rest) else { let mut c=p.clone(); c["action"]=json!("link-note"); c["value"]=json!("That file is not on this hub."); return recent_unified(st,far,un,&c).map(plain) };
        return link_file(st,far,un,p,&path).map(plain) } }
    // `backplane://settings/<page>` (an agent's "Open Settings, CAD" when KiCad or FreeCAD is missing): Settings on that page, as its own button
    // a swarm's Needs you row's buttons (present/swarm_need.rs): "<room>\u{1f}<act>\u{1f}<thread>". Read board opens its page and Answer the member's thread;
    // the rest is the hub's `swarm.act` (resume, raise, retry, move, signin), and a sign-in also opens where it happens: a Claude or Codex account's sign-in
    // (Settings › Agents), another agent's terminal on the member's thread
    if text(p,"action")=="swarm-need" { if let Some(c)=swarm_need_act(st,p) { let mut cmd=c.1; let mut out=recent_unified(st,far,un,&c.0)?;
        if let Some(q)=cmd.take() { let rid=out["session"]["rid"].as_u64().unwrap_or(0); let hub=text(p,"hub").to_string();
            let send=json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"swarm.act","p":q}).to_string()});
            if let Some(a)=out["cmds"].as_array_mut() { a.insert(0,send) } else { out["cmds"]=json!([send]) } out["session"]["rid"]=json!(rid+1); }
        return Some(plain(out)) } else { return refused("action.swarm-need") } }
    if text(p,"action")=="link-open" { if let Some(page)=settings_link(text(p,"value")) { let mut c=p.clone(); c["action"]=json!("settings-page"); c["value"]=json!(page); return recent_unified_with_merged_env_presented_inner(st,far,un,pre_merged,&c,env) } }
    // a link clicked in a message: what it opens is decided here (present/linkopen.rs); a thread on a linked machine moves the target itself
    if text(p,"action")=="link-open" {
        let c=super::linkopen::request(st,far,un.here,p);
        if text(&c,"action")=="link-far" {
            if !mine(p) { return refused("target.or-native-sidebar") }
            let mut session=c["session"].clone(); let id=text(&c,"value").to_string();
            session["sel"]=json!(id);
            return Some(plain(json!({"remoteReady":false,"nextTarget":{"kind":"thread","id":id},"session":session,"cmds":[],"local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})));
        }
        return recent_unified(st,far,un,&c).map(plain);
    }
    if !mine(p) { return refused("target.or-native-sidebar") }
    let mut session=p.get("session").filter(|s|s.is_object()).cloned().unwrap_or(json!({}));
    // Ui.blank + Target.bind(recent). The actor reshapes this adopted session after presentation.
    {
        let so = session.as_object_mut()?;
        for k in ["sel", "error", "note"] {
            if !so.contains_key(k) { so.insert(k.to_string(), Value::String(String::new())); }
        }
        for k in ["adding", "panel", "wantNew"] {
            if !so.contains_key(k) { so.insert(k.to_string(), Value::Bool(false)); }
        }
        if !so.contains_key("rid") { so.insert("rid".to_string(), json!(0)); }
        for k in ["info", "open", "drafts", "outbox"] {
            if !so.contains_key(k) { so.insert(k.to_string(), Value::Object(serde_json::Map::new())); }
        }
    }
    let room_page=&p["roomPage"];
    let bot_page=&p["botPage"]; // a bot's target shows its chat thread, under its tabs (session seam: bots::bot_page)
    // a swarm's page: the thread its viewer is drawn for (its first member), when the seam gave its window; the room page covers its conversation
    let room_view=if room_page.is_object() { super::swarmform::viewer_thread(room_page) }else{String::new()};
    let room_view=if !room_view.is_empty() && p["window"].is_object() && (st.threads.contains_key(&room_view) || far.iter().any(|(_,f)|f.threads.contains_key(&room_view))) { room_view }else{String::new()};
    let thread=if p["target"]["kind"]=="thread" { text(&p["target"],"id") }else if bot_page.is_object() { text(bot_page,"chat") }else{room_view.as_str()};
    // the uberbot's (or a bot's) chat after its home moved: this hub keeps the old copy of the thread, the live one is the new home's, the same id there; it is drawn instead
    let moved=crate::net::homemove::moved_thread(setting(st,"home.at"),thread,st.threads.get(thread).map(|t|t.project.as_str()),&|id|far.iter().any(|(_,f)|f.threads.contains_key(id)));
    let thread=moved.as_deref().unwrap_or(thread);
    // a press names the thread its button was drawn for (`of`, the window's whose.rs, from the id this picture gives its thread): one that waited
    // while the view went to another thread, or whose thread is gone, does nothing and says so. A window that names none is served as before
    let of=text(p,"of"); let known=|id: &str| st.threads.get(id).is_some_and(|t|!t.deleted) || far.iter().any(|(_,f)|f.threads.contains_key(id));
    if !of.is_empty() && !text(p,"action").is_empty() && !(of==thread && known(thread)) {
        let mut c=p.clone(); if let Some(o)=c.as_object_mut() { o.remove("of"); } c["action"]=json!("link-note"); c["value"]=json!(PRESS_ELSEWHERE);
        return recent_unified_with_merged_env_presented_inner(st,far,un,pre_merged,&c,env);
    }
    session["sel"]=json!(thread);
    if !session["drafts"].is_object() { session["drafts"] = Value::Object(serde_json::Map::new()); }
    {
        let dm = session["drafts"].as_object_mut()?;
        for k in ["@boot","@bot","@bot.want","@btab","@del","@desk","@draft.bound","@mech.at","@presentation","@remote","@room","@solid.at","@telemetry.dismiss","@thread.want"] {
            if !dm.contains_key(k) { dm.insert(k.to_string(), Value::String(String::new())); }
        }
        if !dm.contains_key("@sync") { dm.insert("@sync".to_string(), Value::String("1".to_string())); }
    }
    let action=text(p,"action"); let value=text(p,"value"); let hub=text(p,"hub");
    // The hub's answers this request carries (Diff, Review) are applied before anything is answered; the commands they make go out first.
    let read_cmds=match p["reads"].as_array().filter(|r|!r.is_empty()) { Some(reads)=>crate::session::pages::apply_reads(&crate::session::dispatch::StateFacts(st),hub,&mut session,reads), None=>vec![] };
    let mut cmds=read_cmds.clone();
    // a bot or a room the person just made (its reply came with this request): its page opens, as its sidebar row would open it
    if action.is_empty() { if let Some(target)=go_made(st,&mut session) {
        if let Some(o)=session.as_object_mut() { o.remove("route"); }
        return Some(plain(json!({"remoteReady":false,"nextTarget":target,"session":session,"cmds":cmds,"local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})));
    } }
    // The shared pure dispatcher owns composer/commands/select; this root owns private sidebar paging.
    // Skip all action dispatchers (including `onboard::act`, `swarmform::act`, `botforms::act`, `settings::act`)
    // on idle `view.update` calls (`action.is_empty()`).
    if !action.is_empty() {
    let (store_opt,far_view)=SECTION_HUB.with(|h|h.borrow().upgrade().map_or((None,None),|hub|(Some(hub.store.clone()),hub.far())));
    let far_at=far_view.and_then(|v|far.iter().find(|(_,f)|f.threads.contains_key(thread)).map(|(_,f)|(&**f,v)));
    let dispatched=crate::session::dispatch::dispatch_with_session(&crate::session::dispatch::StoreStateFacts{st,store:store_opt.as_ref(),far:far_at},p,&session);
    if let Some(out)=dispatched {
        session=out.session; cmds=[read_cmds.clone(),out.cmds].concat();
        if action=="select" && session["drafts"].is_object() { session["drafts"]["@ppage"]=json!(""); } // a thread opened: the project page it came from shuts
        if let Some(target)=out.next_target {
            return Some(plain(json!({"remoteReady":false,"nextTarget":target,"session":session,"cmds":cmds,
                "local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})));
        }
    } else if let Some(o)=super::onboard::act(st,hub,&session,hub_info,&super::onboard::Client::of(p),&super::onboard::home_dir(),action,value) {
        let ended=super::onboard::ended(action,&o.patch);
        crate::session::patch::merge(&mut session,&o.patch); cmds=[read_cmds.clone(),o.cmds].concat();
        // Setup ended: if a new project/thread was just started (`@want.new` armed), let its reply select that thread;
        // if Skip project / Open uberbot was pressed, open the assistant; otherwise land in the newest project thread, falling back to the assistant.
        let want_new = !text(&session["drafts"], "@want.new").is_empty();
        if ended && matches!(action, "ob-uber-open" | "ob-skip-project") {
            if let Some(id)=super::onboard::land_uber(st) {
                if let Some(o)=session.as_object_mut() { o.remove("route"); }
                return Some(plain(json!({"remoteReady":false,"nextTarget":{"kind":"bot","id":id},"session":session,"cmds":cmds,
                    "local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})));
            }
        }
        if ended && !want_new && text(&session,"sel").is_empty() {
            if let Some(id)=super::onboard::land(st) {
                let mut a=p.clone(); a["session"]=session.clone(); a["action"]=json!("select"); a["value"]=json!(format!("{hub}|{id}"));
                if let Some(out)=crate::session::dispatch::dispatch(&crate::session::dispatch::StateFacts(st),&a) {
                    session=out.session; cmds.extend(out.cmds);
                    if let Some(target)=out.next_target {
                        return Some(plain(json!({"remoteReady":false,"nextTarget":target,"session":session,"cmds":cmds,
                            "local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})));
                    }
                }
            } else if let Some(id)=super::onboard::land_uber(st) {
                if let Some(o)=session.as_object_mut() { o.remove("route"); }
                return Some(plain(json!({"remoteReady":false,"nextTarget":{"kind":"bot","id":id},"session":session,"cmds":cmds,
                    "local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})));
            }
        }
    } else if let Some(o)=super::swarmform::act(st,hub,&session,action,value) {
        crate::session::patch::merge(&mut session,&o.patch); cmds=[read_cmds.clone(),o.cmds].concat();
    } else if let Some(o)=super::botforms::act(st,hub,&session,action,value) {
        crate::session::patch::merge(&mut session,&o.patch); cmds=[read_cmds.clone(),o.cmds].concat();
    } else if let Some(o)=super::settings::act(hub,&session,action,value) {
        let was_open=super::settings::is_open(&session);
        crate::session::patch::merge(&mut session,&o.patch); cmds=[read_cmds.clone(),o.cmds].concat();
        // Settings closed: the viewer its opening shut comes back (viewer::reopen)
        if was_open && !super::settings::is_open(&session) { if let Some(r)=super::viewer::reopen(st,hub,&session) { let th=text(&session,"sel").to_string(); cmds=applied_view(st,hub,&th,&mut session,&cmds,r); } }
    } else {
    // the viewers' actions read the open thread's state: a linked machine's mirror for its thread (its project folder is over there)
    let sel_id=text(&session,"sel").to_string();
    let sel_st: &State=far.iter().map(|(_,f)|*f).find(|f|sel_id.contains('~') && f.threads.contains_key(sel_id.as_str())).unwrap_or(st);
    match action {
        "" | "native-sidebar-page" => {},
        // a delegated task's Open (present/panels.rs `task_rows`): the window shows that thread itself (a client that sends it here anyway, an older one
        // or a control press, must never lose its view over it: an unknown action refuses the whole view)
        "open-thread" => {},
        // the sidebar's search box: the query is kept in the session (`@f.pq`); "proj-find" (the phones' toggle) changes nothing here
        "proj-find-q" => { session["drafts"]["@f.pq"]=json!(value); },
        "proj-find" => {},
        // what a clicked link could not open, said once (present/linkopen.rs)
        "link-note" => cmds.push(json!({"type":"say","tone":"note","text":value})),
        // the machine switcher over the sidebar: "" every machine, "@here" this one, else a linked machine by name (not `machine-*`: those are the Machines page's)
        "side-machine" => { session["drafts"]["@machine"]=json!(value); },
        // the sidebar's sections (present/sections.rs): a fold, a project's page, a project pin, a group's name, a project moved to a group, task folders
        "side-section" | "project-page" | "project-pin" | "project-fold" | "thread-hide" | "swarm-settle" | "group-rename" | "group-rename-start" | "group-move" | "group-new-start" | "project-archive" | "project-wait" | "projects-settle" | "projects-unsettle" | "recent-read-all" | "tabs-order" | "pane-fold" | "pane-size" | "folder-new" | "folder-new-start" | "folder-rename" | "folder-rename-start" | "folder-delete" | "folder-fold" | "thread-file" => {
            let now = p["now"].as_u64().unwrap_or(0) / 1000;
            let act = if let ("project-fold", Some(cm)) = (action, env.cached_merged) {
                super::sections::cached_project_fold(st, cm, value, now)
            } else {
                let owned_rows;
                let rows = match pre_merged {
                    Some(r) => r,
                    None => {
                        owned_rows = match (env.mirrors, env.reg_keep) {
                            (Some(m), Some(reg)) => merged_list_with_reg(st, far, m, reg),
                            _ => merged_here(st, far, un),
                        };
                        &owned_rows
                    }
                };
                super::sections::act(st, rows, action, value, &session["drafts"], now)
            };
            let Some(a) = act else { return refused("action.sidebar-section") };
            if let Some(k)=a.open_toggle { if !session["open"].is_object() { session["open"]=json!({}); } let was=flag(&session,&k); session["open"][k]=json!(!was); }
            for k in a.clear { session["drafts"][k]=json!(""); }
            for (k,v) in a.drafts { session["drafts"][k]=json!(v); }
            for (k,v) in a.sets { let rid=session["rid"].as_u64().unwrap_or(0); cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"setting.set","p":{"key":k,"value":v}}).to_string()})); session["rid"]=json!(rid+1); }
            // a project's page (its threads: running, needs you, recent, done); "" shuts it. A thread opened from it shuts it too (`select`).
            if let Some(key)=a.page { session["drafts"]["@ppage"]=json!(key); }
        },
        "flag" | "side-older" | "side-settled" => {
            let raw=value.strip_prefix(&format!("{hub}|" )).unwrap_or(value);
            let key=match action { "side-older"=>"old-projects", "side-settled"=>"active-settled", _=>raw };
            let known=key=="old-projects" || key=="active-settled" || key=="conversation-history" || { let k=key.strip_prefix("arch:").or_else(||key.strip_prefix("project-closed:")).unwrap_or(key); st.projects.contains_key(k) || far.iter().any(|(_,f)|f.projects.contains_key(k)) };
            if !known { return refused("action.sidebar-flag") }
            if !session["open"].is_object() { session["open"]=json!({}); }
            let was=flag(&session,key); session["open"][key]=json!(!was);
        },
        // the viewer panel opened on a drawing (or closed): the watch, the project card's look, the boards (present/viewer.rs); other pages are not ported
        "view" => {
            // a thread of another machine is drawn from that machine's mirror (its project folder is a folder over there); the watch it asks for goes there too
            let vsel=text(&session,"sel").to_string();
            let vst: &State=far.iter().map(|(_,f)|*f).find(|f|vsel.contains('~') && f.threads.contains_key(vsel.as_str())).unwrap_or(st);
            let locale=p["locale"].as_str().filter(|s|!s.is_empty()).unwrap_or_else(||st.settings.get("ui.lang").map_or("",String::as_str));
            match super::viewer::view_action_for(vst,hub,&session,p["designDesktop"].as_u64(),locale,value,p["now"].as_u64().unwrap_or(0)) {
                Some(super::viewer::LayoutOut::Ok(o)) => { cmds=applied_view(st,hub,thread,&mut session,&read_cmds,o); }
                Some(super::viewer::LayoutOut::Refused { code, key, text }) => {
                    cmds.push(json!({"type":"say","tone":"note","code":code,"key":key,"text":text}));
                }
                // a rail page (Board, Mech, ...) pressed with no thread on screen: nothing to draw yet, so say how to get one, as a note (not
                // the red "Not ready yet. Try again." a refused action reads as: trying again changes nothing)
                None if !vst.threads.contains_key(vsel.as_str()) => {
                    let text=super::layout::catalog_text("empty.thread",locale).unwrap_or("Pick a thread, or start one with + next to a project.");
                    cmds.push(json!({"type":"say","tone":"note","code":"noThread","key":"empty.thread","text":text}));
                }
                None => return refused("action.view-unported"),
            }
        },
        "bot" => {
            let id=value.strip_prefix(&format!("{hub}|" )).unwrap_or(value);
            if !st.bots_nav.contains_key(id) && !(id.contains('~') && far.iter().any(|(_,f)|f.bots_nav.contains_key(id))) { return refused("action.bot-unknown") }
            if let Some(o)=session.as_object_mut() { o.remove("route"); }
            return Some(plain(json!({"remoteReady":false,"nextTarget":{"kind":"bot","id":id},"session":session,"cmds":cmds,"local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})));
        },
        // a room's page: its row opens it, the post box (`bfield` rpost) is sent as a post by the person (`bots.post`)
        "room" => {
            let id=value.strip_prefix(&format!("{hub}|" )).unwrap_or(value);
            if !(st.rooms_nav.contains_key(id) || (id.contains('~') && far.iter().any(|(_,f)|f.rooms_nav.contains_key(id)))) || id.starts_with("dm:") { return refused("action.room-unknown") }
            if let Some(o)=session.as_object_mut() { o.remove("route"); }
            return Some(plain(json!({"remoteReady":false,"nextTarget":{"kind":"room","id":id},"session":session,"cmds":cmds,"local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})));
        },
        // a bot row's or room row's menu (bot_menu, room_menu): only what the hub offered there, for this machine's own
        "side-bot-delete" => {
            if value.is_empty() || value.contains('~') || !st.bots_nav.contains_key(value) || uber_in(st)==value { return refused("action.bot-delete-unoffered") }
            let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"bots.delete","p":{"bot":value}}).to_string()}));
            session["rid"]=json!(rid+1);
            // the bot on show goes: the window goes back to the start, as Delete bot on its page does
            if text(&p["target"],"kind")=="bot" && text(&p["target"],"id")==value {
                if let Some(o)=session.as_object_mut() { o.remove("route"); }
                return Some(plain(json!({"remoteReady":false,"nextTarget":{"kind":"recent","id":""},"session":session,"cmds":cmds,"local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})))
            }
        },
        "room-delete" => {
            if !room_mine(st,value) { return refused("action.room-delete-unoffered") }
            let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"bots.room_delete","p":{"room":value}}).to_string()}));
            session["rid"]=json!(rid+1);
            if text(&p["target"],"kind")=="room" && text(&p["target"],"id")==value {
                if let Some(o)=session.as_object_mut() { o.remove("route"); }
                return Some(plain(json!({"remoteReady":false,"nextTarget":{"kind":"recent","id":""},"session":session,"cmds":cmds,"local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})))
            }
        },
        // Rename (a room row's menu): the rename bar, on the room; rename-save sends bots.room with the new name (its members kept)
        "room-rename" => {
            if !room_mine(st,value) { return refused("action.room-rename-unoffered") }
            let d=&mut session["drafts"];
            for (k,v) in [("@del",""),("@rm",""),("@ren.inline",""),("@menu",""),("@look",""),("@ren",value),("@ren.kind","room")] { d[k]=json!(v); }
            d["@f.title"]=json!(st.rooms_nav.get(value).map(|r|r.name.as_str()).unwrap_or(""));
            cmds.push(json!({"type":"focus","id":"thread-title"}));
        },
        // Life.keep: Keep this room on a bots' exchange's page (`roomPage.keep`) makes it permanent (`bots.room_keep`)
        "room-keep" if room_page["keep"]==json!(true) => {
            let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"bots.room_keep","p":{"room":text(&p["target"],"id")}}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        // a swarm's controls on its room page (`roomPage.swarm.actions`, its add picker, a member's remove): pause, resume, stop,
        // `add|<provider>|<model>|<role>`, `remove|<thread>` (`swarm.act`, present/swarmform.rs); the hub refuses what does not apply
        "swarm-act" if room_page["swarm"].is_object() => {
            let Some(q)=super::swarmform::act_params(&room_page["swarm"],text(&p["target"],"id"),value,text(&session["drafts"],"@sadd.machine")) else { return refused("action.swarm-act") };
            let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"swarm.act","p":q}).to_string()}));
            session["rid"]=json!(rid+1);
            if value.starts_with("add|") { session["drafts"]["@sadd"]=json!(""); session["drafts"]["@sadd.machine"]=json!(""); }
        },
        "room-post" if room_page.is_object() => {
            let body=text(&session["drafts"],"@f.rpost").trim().to_string();
            let room=text(&p["target"],"id");
            let key=format!("@att:room:{room}");
            let ids=crate::session::composer::att_paths(text(&session["drafts"],&key));
            if !body.is_empty() || !ids.is_empty() {
                let rid=session["rid"].as_u64().unwrap_or(0);
                let mut post=json!({"room":room,"text":body});
                if !ids.is_empty() {
                    post["attachments"]=Value::Array(ids.iter().map(|id|json!({"id":id})).collect());
                    session["drafts"][&key]=json!("");
                }
                cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"bots.post","p":post}).to_string()}));
                session["rid"]=json!(rid+1); session["drafts"]["@f.rpost"]=json!("");
            }
        },
        // the to-do list's editing (Todos.edit.rpc): check, text, move, delete, add; the hub's `todos.edit` applies it and the list comes back from the log
        "todo-check"|"todo-text"|"todo-move"|"todo-del"|"todo-add" if !thread.is_empty() => {
            let rows=super::panels::todos(st,thread);
            let row=|id:&str| rows["rows"].as_array().and_then(|r|r.iter().find(|x|text(x,"id")==id)).cloned();
            let (id,arg)=value.split_once('\u{1f}').unwrap_or((value,""));
            let p=match action {
                "todo-add"=>{ let t=text(&session["drafts"],"@f.todonew").trim().to_string(); if t.is_empty() { json!(null) } else { session["drafts"]["@f.todonew"]=json!(""); json!({"thread":thread,"op":"add","id":"","text":t}) } },
                "todo-text"=>match row(id) { Some(_)=>{ let t=text(&session["drafts"],&format!("@f.todo.{id}")).trim().to_string(); if t.is_empty() { json!(null) } else { json!({"thread":thread,"op":"set","id":id,"text":t,"status":""}) } }, None=>json!(null) },
                "todo-check"=>match row(id) { Some(r)=>json!({"thread":thread,"op":"set","id":id,"text":text(&r,"text"),"status":if text(&r,"status")=="completed" {"pending"} else {"completed"}}), None=>json!(null) },
                "todo-move"=>match row(id) { Some(_)=>json!({"thread":thread,"op":"move","id":id,"to":arg.parse::<u64>().unwrap_or(0)}), None=>json!(null) },
                _=>match row(id) { Some(_)=>json!({"thread":thread,"op":"delete","id":id}), None=>json!(null) },
            };
            if !p.is_null() {
                let rid=session["rid"].as_u64().unwrap_or(0);
                cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"todos.edit","p":p}).to_string()}));
                session["rid"]=json!(rid+1);
            }
        },
        // Open in KiCad (the viewer bar's button): the hub starts KiCad on the thread's design (kicad/open.rs) and says how it went in the thread
        "kicad-open" if !thread.is_empty() => {
            let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"kicad.open","p":{"thread":thread,"key":value}}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        // Open in SexyRendr (native wgpu-native + Dear ImGui companion 3D studio window)
        "sexcrandr-open" if !thread.is_empty() => {
            let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"sexcrandr.open","p":{"thread":thread,"key":value}}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        "routine-edit"|"routine-save" if bot_page.is_object() => {
            let Some(o)=super::botforms::routine_act(bot_page,text(&p["target"],"id"),hub,&session,action,value) else { return refused("action.routine-unknown") };
            crate::session::patch::merge(&mut session,&o.patch); cmds=[read_cmds.clone(),o.cmds].concat();
        },
        "bot-tab" if bot_page.is_object() => { session["route"]=json!({"kind":"bot-tab","bot":text(&p["target"],"id"),"tab":text(bot_page,"tab")}); if let Some(o)=session.as_object_mut() { o.remove("memoryFrom"); } },
        "bot-memory" if bot_page.is_object() => { session["route"]=json!({"kind":"bot-tab","bot":text(&p["target"],"id"),"tab":"memory"}); session["memoryFrom"]=json!(bot_page["memoryFrom"].as_u64().unwrap_or(0).to_string()); },
        "space-act" if bot_page.is_object() => {
            let bot=text(&p["target"],"id"); let rid=session["rid"].as_u64().unwrap_or(0);
            let (a,v)=value.split_once('\u{1f}').unwrap_or((value,""));
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"bots.space","p":{"bot":bot,"action":a,"value":v}}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        "hook-revoke" if bot_page.is_object() => {
            let rid=session["rid"].as_u64().unwrap_or(0);
            if !bot_page["hooks"].as_array().map_or(false,|hs|hs.iter().any(|h|text(h,"id")==value)) { return refused("action.hook-unknown") }
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"bots.hook_revoke","p":{"hook":value}}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        // Delete bot (Settings' button, the page's `delete`: bots/api.rs offers it for this hub's bots but the uberbot; the client asked first):
        // `bots.delete`, and the window goes back to the start, as a deleted thread's does
        "bot-delete" if bot_page.is_object() => {
            if value.is_empty() || text(&bot_page["delete"],"value")!=value || text(&p["target"],"id")!=value { return refused("action.bot-delete-unoffered") }
            let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"bots.delete","p":{"bot":value}}).to_string()}));
            session["rid"]=json!(rid+1);
            if let Some(o)=session.as_object_mut() { o.remove("route"); }
            return Some(plain(json!({"remoteReady":false,"nextTarget":{"kind":"recent","id":""},"session":session,"cmds":cmds,"local":p.get("local").cloned().unwrap_or(json!({"local.native.sidebar.pages":"","local.native.sidebar.context":"","local.native.sidebar.key":"","local.native.sidebar.budget":""}))})));
        },
        // the bot's name and cat (Settings' cat control: bots/api.rs `catpick`; `cat` is the header's look:mood): `color\u{1f}#rrggbb` ("" the coat's own), `custom\u{1f}<typed>`,
        // `shuffle` (the next coat after the one shown), `auto` (the name's cat again), `go\u{1f}<name>` (Save name); each is one `bots.edit`
        "bot-cat" if bot_page.is_object() => {
            let bot=text(&p["target"],"id"); if bot.is_empty() || bot_page["catpick"].is_null() { return refused("action.bot-cat-unoffered") }
            let (k,v)=value.split_once('\u{1f}').unwrap_or((value,""));
            let look=bot_page["look"].as_u64().unwrap_or(0);
            let q=match k {
                "color" if v.is_empty() => json!({"bot":bot,"color":""}),
                "color"|"custom" => match crate::bots::cat::parse_color(v) { Some(c) => json!({"bot":bot,"color":crate::bots::cat::color_hex(c)}), None => return refused("action.bot-cat-color") },
                "shuffle" => json!({"bot":bot,"look":crate::bots::cat::shuffled(look)}),
                "auto" => json!({"bot":bot,"auto":true}),
                "go" if !v.trim().is_empty() => json!({"bot":bot,"name":v.trim()}),
                _ => return refused("action.bot-cat-unknown"),
            };
            let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"bots.edit","p":q}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        "hook-refresh" if bot_page.is_object() => {},
        "task-run"|"task-del" if bot_page.is_object() => {
            let bot=text(&p["target"],"id"); let rid=session["rid"].as_u64().unwrap_or(0);
            let (slug,params)=value.split_once('\u{1f}').unwrap_or((value,"{}"));
            if !bot_page["tasks"].as_array().map_or(false,|ts|ts.iter().any(|t|text(t,"slug")==slug)) { return refused("action.task-unknown") }
            let q=if action=="task-run" { json!({"bot":bot,"op":"run","slug":slug,"params":serde_json::from_str::<Value>(params).unwrap_or(json!({}))}) } else { json!({"bot":bot,"op":"delete","slug":slug}) };
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"bots.task","p":q}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        "mem-forget"|"recall-toggle"|"bot-mode"|"routine-toggle"|"routine-run"|"routine-again"|"routine-delete" if bot_page.is_object() => {
            let bot=text(&p["target"],"id"); let rid=session["rid"].as_u64().unwrap_or(0);
            let row=bot_page["routines"].as_array().and_then(|rs|rs.iter().find(|r|text(r,"id")==value));
            let (m,q)=match (action,row) {
                ("mem-forget",_)=>("bots.forget",json!({"bot":bot,"key":value})),
                // Settings' infinite context switch (bots/recall): "on" or "off"
                // Settings' Long work: "coordinator" (threads of its own) or "worker" (its chat), bots/own.rs
                ("bot-mode",_)=>("bots.edit",json!({"bot":bot,"mode":if value=="worker" {"worker"} else {"coordinator"}})),
                ("recall-toggle",_)=>("bots.edit",json!({"bot":bot,"recall":if value=="off" {"off"} else {"on"}})),
                ("routine-toggle",Some(r))=>("bots.routine",json!({"bot":bot,"routine":value,"name":text(r,"name"),"prompt":text(r,"prompt"),"on":r["on"]!=json!(true),"keep":true})),
                ("routine-again",_) if bot_page["routines"].as_array().is_some_and(|rs|rs.iter().any(|r|r["again"]==value))=>{
                    let Some((last,routine))=value.split_once(':') else { return refused("action.routine-unknown") };
                    ("bots.routine_again",json!({"routine":routine,"last":last.parse::<u64>().ok()}))
                },
                ("routine-run",_)=>("bots.routine_run",json!({"routine":value})),
                ("routine-delete",_)=>("bots.routine_delete",json!({"routine":value})),
                _=>return refused("action.routine-unknown"),
            };
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":m,"p":q}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        "push-ack" | "push-unack" if !value.is_empty() => {
            let mut rid=session["rid"].as_u64().unwrap_or(0);
            let v=if action=="push-ack" { "1" } else { "" };
            for part in value.split(',').filter(|s| !s.is_empty()) {
                let k=super::mailpush::ack_key(part);
                cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"setting.set","p":{"key":k,"value":v}}).to_string()}));
                rid+=1;
            }
            session["rid"]=json!(rid);
        },
        // Unread's Mark all as read (present/sections.rs): one method, one commit
        super::sections::MARK_ALL_READ => {
            let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"push.mark_all_read","p":{}}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        "push-ack-all" if !value.is_empty() => {
            let rid=session["rid"].as_u64().unwrap_or(0);
            let k=super::mailpush::ack_all_key(value);
            let now=(p["now"].as_u64().unwrap_or(0)/1000).to_string();
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"setting.set","p":{"key":k,"value":now}}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        "mail-done" if bot_page.is_object() && !value.is_empty() => {
            let bot=text(&p["target"],"id"); let rid=session["rid"].as_u64().unwrap_or(0);
            cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"mail.mark","p":{"bot":bot,"conv":value,"status":"done"}}).to_string()}));
            session["rid"]=json!(rid+1);
        },
        // Mech's part chips and Refresh (present/viewer.rs `mech_action`)
        "mech-part" | "mech-refresh" => {
            let Some(o)=super::viewer::mech_action(st,hub,&session,value,action=="mech-refresh") else { return refused("action.mech-unported") };
            crate::session::patch::merge(&mut session,&o.patch);
            cmds=o.before;
        },
        // the Files tab: a folder, up, back from a preview, a file opened (present/viewer.rs `files_action`)
        "fm" | "fm-cd" | "fm-up" | "fm-open" => {
            let Some(o)=super::viewer::files_action(sel_st,hub,&session,action,value) else { return refused("action.files-unported") };
            crate::session::patch::merge(&mut session,&o.patch);
            cmds=o.before;
        },
        // switch between KiCad and tscircuit on a project that has both
        "eda-pick" if matches!(value, "kicad" | "tscircuit" | "auto") => {
            let sel = session["sel"].as_str().unwrap_or("").to_string();
            if !sel.is_empty() && !sel.contains('~') {
                let root = super::viewer::root_of(sel_st, &sel);
                if !root.is_empty() {
                    let rid = session["rid"].as_u64().unwrap_or(0);
                    let key = format!("{}{root}", crate::files::kicad::project::PROJECT_SETTING_PREFIX);
                    cmds.push(json!({"type":"send","hub":hub,"text":json!({"id":rid,"m":"setting.set","p":{"key":key,"value":value}}).to_string()}));
                    session["rid"] = json!(rid + 1);
                    let mut d = json!({});
                    d[format!("@view.board:{sel}")] = json!("");
                    d[format!("@view.file:{sel}")] = json!("");
                    d[format!("@view.sheet:{sel}")] = json!("");
                    crate::session::patch::merge(&mut session, &json!({"drafts": d}));
                }
            }
        },
        // another board of a project with several (present/viewer.rs `board_action_for`)
        "view-board" => {
            let locale=p["locale"].as_str().filter(|s|!s.is_empty()).unwrap_or_else(||st.settings.get("ui.lang").map_or("",String::as_str));
            // a board the page cannot show (not in the project's list yet, another page on show) changes nothing and says so: it must never refuse the whole view
            match super::viewer::board_action_for(sel_st,hub,&session,p["designDesktop"].as_u64(),locale,value) {
                Some(super::viewer::LayoutOut::Ok(o)) => { crate::session::patch::merge(&mut session,&o.patch); cmds=o.before; }
                Some(super::viewer::LayoutOut::Refused { code, key, text }) => { cmds.push(json!({"type":"say","tone":"note","code":code,"key":key,"text":text})); }
                None => cmds.push(json!({"type":"say","tone":"note","text":"That board is not in this project's list yet."})),
            }
        },
        // a board of the project's multi-board system, from its page (present/viewer.rs `system_board_action`)
        "system-board" => {
            let locale=p["locale"].as_str().filter(|s|!s.is_empty()).unwrap_or_else(||st.settings.get("ui.lang").map_or("",String::as_str));
            match super::viewer::system_board_action(sel_st,hub,&session,p["designDesktop"].as_u64(),locale,value) {
                Ok(super::viewer::LayoutOut::Ok(o)) => { cmds = applied_view(st, hub, thread, &mut session, &read_cmds, o); }
                Ok(super::viewer::LayoutOut::Refused { code, key, text }) => { cmds.push(json!({"type":"say","tone":"note","code":code,"key":key,"text":text})); }
                Err(why) => cmds.push(json!({"type":"say","tone":"note","text":why})),
            }
        },
        // the Boards menu opened: the project's boards read again (present/viewer.rs `boards_look`)
        "view-boards" => {
            let Some(c)=super::viewer::boards_look(sel_st,hub,&session) else { return refused("action.board-unported") };
            session["rid"]=json!(session["rid"].as_u64().unwrap_or(0)+1); cmds=c;
        },
        // a piece tapped (or none): the board's probe, kept by the hub (present/viewer.rs `probe_action`)
        "view-probe" => {
            let Some(c)=super::viewer::probe_action(sel_st,hub,&session,value) else { return refused("action.probe-unported") };
            if !c.is_empty() { session["rid"]=json!(session["rid"].as_u64().unwrap_or(0)+1); } cmds=c;
        },
        // the Layers menu: hide/show a layer, the active layer, All/Dim/Only, Ctrl+H, Reset layers (present/viewer.rs `layer_action`)
        "view-layer" | "view-layer-pick" | "view-layer-mode" | "view-layer-cycle" | "view-layers-reset" => {
            let Some(patch)=super::viewer::layer_action(sel_st,&session,action,value) else { return refused("action.layer-unported") };
            crate::session::patch::merge(&mut session,&patch);
        },
        // Cadence Allegro-style Net-Color / PDN view mode toggle (present/viewer.rs `net_color_action`)
        "view-net-color" => {
            let Some(o)=super::viewer::net_color_action(sel_st,hub,&session) else { return refused("action.layer-unported") };
            crate::session::patch::merge(&mut session,&o.patch);
            cmds=o.before;
        },
        // Follow agent: the toggle, its pause (a person moved the view) and resume (kicad/follow.rs); the thread's own setting, so every client sees it
        "follow" => {
            let sel=session["sel"].as_str().unwrap_or("").to_string();
            if sel.is_empty() || sel.contains('~') || !crate::files::kicad::follow::act(&sel,value) { return refused("action.follow-unported") }
        },
        // a sheet of the schematic (present/viewer.rs `sheet_action_for`)
        "view-sheet" => {
            let locale=p["locale"].as_str().filter(|s|!s.is_empty()).unwrap_or_else(||st.settings.get("ui.lang").map_or("",String::as_str));
            match super::viewer::sheet_action_for(sel_st,hub,&session,p["designDesktop"].as_u64(),locale,value) {
                Some(super::viewer::LayoutOut::Ok(o)) => { crate::session::patch::merge(&mut session,&o.patch); cmds=o.before; }
                Some(super::viewer::LayoutOut::Refused { code, key, text }) => { cmds.push(json!({"type":"say","tone":"note","code":code,"key":key,"text":text})); }
                None => return refused("action.sheet-unported"),
            }
        },
        // agent's idempotent viewer_show (never closes an already-focused tile)
        "view-show" => {
            let locale=p["locale"].as_str().filter(|s|!s.is_empty()).unwrap_or_else(||st.settings.get("ui.lang").map_or("",String::as_str));
            // "<kind>\t<path>\t<token>": what the hub pushed, unchanged (a value with no token of the hub's applies nothing)
            let mut parts=value.splitn(3,'\t'); let (k,path,token)=(parts.next().unwrap_or(""),parts.next().unwrap_or(""),parts.next().unwrap_or(""));
            match super::viewer::view_show_token(sel_st, hub, &session, p["designDesktop"].as_u64(), locale, k, path, token) {
                // the same tail as `view` (one function): a show is a view that never closes
                Some(super::viewer::LayoutOut::Ok(o)) => { cmds = applied_view(st, hub, thread, &mut session, &read_cmds, o); }
                Some(super::viewer::LayoutOut::Refused { code, key, text }) => {
                    cmds.push(json!({"type":"say","tone":"note","code":code,"key":key,"text":text}));
                }
                None => return refused("action.view-unported"),
            }
        },
        // docking/tiling layout actions (present/viewer.rs `layout_action`)
        "layout-add" | "layout-close" | "layout-focus" | "layout-resize" | "layout-swap"
        | "layout-move" | "layout-overlay" | "layout-unsplit" | "layout-maximize" | "layout-restore" | "layout-restore-saved" | "layout-forget" | "layout-version" => {
            let locale=p["locale"].as_str().filter(|s|!s.is_empty()).unwrap_or_else(||st.settings.get("ui.lang").map_or("",String::as_str));
            match super::viewer::layout_action(sel_st, hub, &session, p["designDesktop"].as_u64(), locale, action, value) {
                Some(super::viewer::LayoutOut::Ok(o)) => {
                    crate::session::patch::merge(&mut session, &o.patch);
                    cmds = [read_cmds.clone(), o.before].concat();
                }
                Some(super::viewer::LayoutOut::Refused { code, key, text }) => {
                    let payload = serde_json::from_str::<Value>(value).unwrap_or_default();
                    let tile = ["tile", "target", "base", "a"].iter().find_map(|k| payload[*k].as_str());
                    cmds.push(json!({"type":"say","tone":"note","code":code,"key":key,"text":text,
                        "thread":session["sel"], "tile":tile}));
                }
                None => return refused("action.layout-unported"),
            }
        },
        // the composer's picker on a linked machine's thread: the shared dispatcher over that machine's mirror, which knows the thread; the request keeps
        // the `<link>~<id>` id and this hub's router sends it there (net/far.rs METHODS). This machine's own threads were answered by the dispatch above.
        "model" | "effort" | "speed" | "provider" if !std::ptr::eq(sel_st,st) => {
            let mut a=p.clone(); a["session"]=session.clone();
            let Some(out)=crate::session::dispatch::dispatch(&crate::session::dispatch::StateFacts(sel_st),&a) else { return refused("action.unported") };
            session=out.session; cmds.extend(out.cmds);
        },
        _ => return refused("action.unported"),
    } }
    }
    // Resolve the thread's owning state once (local `st`, or a linked machine's mirror for `<link>~<id>`).
    let tst: &State = if thread.contains('~') {
        far.iter().map(|(_, f)| *f).find(|f| f.threads.contains_key(thread)).unwrap_or(st)
    } else {
        st
    };
    if !thread.is_empty() {
        // Dv.sync: an open Diff follows its thread
        if session["info"].as_object().is_some_and(|m| !m.is_empty()) {
            crate::session::pages::dv_sync(&crate::session::dispatch::StateFacts(tst), hub, &mut session, &mut cmds);
        }
        // Fab.sync & Gerbers sync for non-chat threads
        let is_chat = st.threads.get(thread).is_some_and(|t| t.project == sidebar::CHATS || crate::bots::own::owned(&t.project));
        if !is_chat {
            crate::session::dispatch::fab_tail(&crate::session::dispatch::StateFacts(st), hub, &mut session, &mut cmds);
            super::viewer::sync_gerbers(tst, hub, &mut session, &mut cmds);
        }
        // (not known to be gone, only not here: a mirror fills in pieces, and a thread made there a moment ago comes with its next push)
        if thread.contains('~') && std::ptr::eq(tst, st) { return refused("thread.far-unknown") }
    }
    // The first thread a connection draws may come with the tiles its window had before a lost connection or a hub restart.
    if action.is_empty() && !thread.is_empty() && text(&session["drafts"],"@view.on").is_empty() {
        let locale=p["locale"].as_str().filter(|s|!s.is_empty()).unwrap_or_else(||st.settings.get("ui.lang").map_or("",String::as_str));
        if let Some(o)=super::viewer::reopened(st,hub,&session,p["designDesktop"].as_u64(),locale) { crate::session::patch::merge(&mut session,&o.patch); cmds.extend(o.before); }
    }
    // A remembered layout comes back by itself: only on a client that says it can draw tiles (`tiles` in its request), once per session and thread, onto a
    // thread of this machine with nothing open in this session; any other client, or a session with a page open, is never changed.
    if action.is_empty() && p["tiles"]==true && !thread.is_empty() && !thread.contains('~') && text(&session["drafts"],&format!("@view.mem:{thread}")).is_empty() {
        let locale=p["locale"].as_str().filter(|s|!s.is_empty()).unwrap_or_else(||st.settings.get("ui.lang").map_or("",String::as_str));
        let applied=super::viewer::apply_memory(st,hub,&session,p["designDesktop"].as_u64(),locale,false);
        session["drafts"][format!("@view.mem:{thread}")]=json!("1");
        if let Some(super::viewer::LayoutOut::Ok(o))=applied { crate::session::patch::merge(&mut session,&o.patch); cmds.extend(o.before); }
    }
    // The connection's watch set follows the thread shown: on a selection (the thread is not the one this session last drew: a first request, a return from
    // another thread whose page may have replaced the set) a stored layout of several tiles sends its set whole; the hub keeps what stays.
    if action.is_empty() && !thread.is_empty() {
        let stayed=text(&session["drafts"],"@view.on")==thread;
        if !stayed {
            if !cmds.iter().any(|c|c["text"].as_str().is_some_and(|x|x.contains("kicad.watch.set"))) {
                if let Some((c,rid))=super::viewer::selection_set(st,hub,&session) { cmds.push(c); session["rid"]=json!(rid); }
                // a single page (Board, Schematic, 3D...) is watched again too: the connection's one watch was the last thread's
                else if let Some(o)=super::viewer::selection_watch(tst,hub,&session) { crate::session::patch::merge(&mut session,&o.patch); cmds.extend(o.before); }
            }
            session["drafts"]["@view.on"]=json!(thread);
        } else if text(&session,"sel")==thread && !cmds.iter().any(|c|c["text"].as_str().is_some_and(|x|x.contains("\"kicad.watch"))) {
            // the page on show was watched from a folder the thread's design is no longer shown from (it became a hardware project: viewer::rewatch_moved)
            if let Some(o)=super::viewer::rewatch_moved(st,hub,&session) { crate::session::patch::merge(&mut session,&o.patch); cmds.extend(o.before); }
        }
    }
    let defer_snap = env.defer_snap && p["noOverlay"] == json!(true);
    let (shown_thread, out_picker_agents, out_thread_entries, out_viewer_mech)=if thread.is_empty() { (Value::Null, None, None, None) }else{
        prof!("present.unified.thread");
        if !p["window"].is_object() { return refused("window.missing") }
        let mut peer_models = None;
        let thread_models = models_text_for(thread, hub_info, env.mirrors, &mut peer_models);
        let projects = super::mailpush::Projects { local: st, far, joined: un.far };
        match super::thread::thread_with_projects(tst,hub,thread,p,&session,hub_info,thread_models,text(&session["drafts"],thread),defer_snap,defer_snap,&projects) {
            Ok((value, pa, te, vm))=>(value, pa, te, vm),
            // a swarm's page stands without its viewer's thread: the page is what the person opened
            Err(reason) if !room_view.is_empty() => { super::refusal::report(reason); (Value::Null, None, None, None) },
            Err("thread.missing"|"thread.deleted")=>return Some(plain(json!({"stale":true}))), // STALE_VIEW: it moves the person, so only for a deletion seen here, or a local id in the whole log's state (`with_state` gives none while that is folded)
            Err(reason)=>return refused(reason),
        }
    };
    // a thread of another machine: its marker with the full name, for the header (this machine's threads have none)
    let mut shown_thread=shown_thread;
    if shown_thread.is_object() {
        if p["client"]["kind"] == "desktop" && !thread.contains('~') && !thread.is_empty() {
            shown_thread["dragRoot"] = json!(super::viewer::root_of(tst, thread));
        }
        if !thread.contains('~') {
            let pid = text(&shown_thread["project"], "id");
            if !matches!(pid, "" | "scratch" | "chats") && !crate::copy::on()
                && st.projects.get(pid).is_some_and(|p| !p.removed && crate::data::folder_gone_cached(&p.root, true)) {
                shown_thread["project"]["gone"] = json!(true);
            }
        }
        if let Some(m)=header_mark(far,tst,un) { shown_thread["mark"]=m; }
        // the switch in Settings is this machine's: a linked one's mirror has none
        if !super::suggest::on(setting(st,super::suggest::ON)) { if let Some(o)=shown_thread.as_object_mut() { o.remove("suggest"); } }
        // a linked machine's thread in a project merged with another copy names that merged row's owner project id, matching `sections` and `projects`
        let fid=text(&shown_thread["project"],"id").to_string();
        if let Some(owner)=un.far.get(&fid) { shown_thread["project"]["id"]=json!(owner); }
    }
    let local_mode=text(&session["drafts"],"@local.view");
    let mode: &'static str=if local_mode=="projects" { "projects" } else if local_mode=="active" || setting(st,"sidebar.view")=="active" { "active" } else { "projects" };
    let query=text(&session["drafts"],"@f.pq").trim().to_string();
    // the machine switcher's choice (`@machine`): one no longer linked is every machine again
    let mpick=text(&session["drafts"],"@machine"); let mpick=if mpick=="@here" || far.iter().any(|(n,_)|n==mpick) { mpick.to_string() } else { String::new() };
    let here_on=mpick.is_empty() || mpick=="@here";
    let side_sel=if room_page.is_object() { "" }else{thread};
    let now_s = p["now"].as_u64().unwrap_or(0) / 1000;
    let ren=text(&session["drafts"],"@ren");
    let ren_kind=match text(&session["drafts"],"@ren.kind") { "project"=>"project", "group"=>"group", "group-new"=>"group-new", "folder"=>"folder", "folder-new"=>"folder-new", "room"=>"room", _=>"thread" };
    // New group… / New folder… ask the new name in the same bar
    let renaming=if ren.is_empty() || text(&session["drafts"],"@ren.inline")=="1" { Value::Null }else{json!({"id":format!("{hub}|{ren}"),"kind":ren_kind,"title":match ren_kind { "project"=>"Rename project", "group"=>"Rename group", "group-new"=>"New group", "folder"=>"Rename folder", "folder-new"=>"New folder", "room"=>"Rename room", _=>"Rename thread" },"text":text(&session["drafts"],"@f.title"),"yes":if matches!(ren_kind,"group-new"|"folder-new") { "Create" } else { "Rename" },"no":"Cancel"})};
    let del=text(&session["drafts"],"@del");
    let mut deleting=if del.is_empty() { Value::Null }else{json!({"id":if del.contains('|'){del.to_string()}else{format!("{hub}|{del}")},"title":"Delete thread","body":st.threads.get(del.strip_prefix(&format!("{hub}|" )).unwrap_or(del)).map(|t|t.title.as_str()).unwrap_or(""),"yes":"Delete","no":"Cancel"})};
    // the terminals open in it are closed with it, and the question says how many
    let n=if del.is_empty() { 0 }else{crate::term::open_in(hub_info,del.strip_prefix(&format!("{hub}|")).unwrap_or(del))}; if n>0 { deleting["terms"]=json!(n); }

    // Tier 3 (SidebarSnapCache): when world state, sidebar inputs (including `@ppage`, `@look`, `@runon.*`),
    // and `now_s` are identical and no `native-sidebar-page` action is active, reuse the entire
    // rendered sidebar + sections + jump + rooms + bots + legacy + local without re-running `merged_projects_in`,
    // `sidebar::plan`, or `sections::build_and_jump`.
    let ppage_draft = text(&session["drafts"], "@ppage");
    let look_draft = text(&session["drafts"], "@look");
    let snap_eligible = env.cache.is_some()
        && env.world_key.is_some()
        && env.reg_keep.is_some()
        && action != "native-sidebar-page";
    let cur_view_id = text(p, "viewId");
    let mut open_bools_ref: Vec<(&str, bool)> = Vec::new();
    let mut runon_ref: Vec<(&str, &str)> = Vec::new();
    let mut local_override_ref: Option<(&str, &str, &str)> = None;
    let cached_snap: Option<Arc<SidebarSnap>> = if snap_eligible {
        open_bools_ref = session["open"].as_object().into_iter().flatten()
            .filter_map(|(k, v)| v.as_bool().map(|b| (k.as_str(), b)))
            .collect();
        open_bools_ref.sort_unstable();
        runon_ref = collect_runon_drafts(&session["drafts"]);
        let local_ctx = text(&p["local"], "local.native.sidebar.context");
        let local_pages = text(&p["local"], "local.native.sidebar.pages");
        let local_budget = text(&p["local"], "local.native.sidebar.budget");
        local_override_ref = if native_sidebar_is_default(local_pages, local_budget) {
            None
        } else {
            Some((local_ctx, local_pages, local_budget))
        };
        let world_ref = env.world_key.unwrap();
        let gen_s = text(p, "generation");
        let ep_s = text(p, "epoch");
        let tk_s = text(&p["target"], "kind");
        let ti_s = text(&p["target"], "id");
        let nk_s = text(p, "nativeKey");
        env.cache.and_then(|cm| cm.lock().ok().and_then(|mut c| {
            let idx = c.sidebar.iter().position(|s| {
                now_s >= s.valid_from
                    && now_s < s.valid_until
                    && s.key.matches_parts(
                        world_ref, hub, gen_s, ep_s, tk_s, ti_s, nk_s,
                        local_override_ref, mode, &query, &mpick, side_sel, &open_bools_ref,
                        ppage_draft, look_draft, &runon_ref,
                    )
            })?;
            let last = c.sidebar.len() - 1;
            if idx != last {
                let s = c.sidebar.remove(idx);
                c.sidebar.push(s);
            }
            c.sidebar.last().map(Arc::clone)
        }))
    } else {
        None
    };
    let snap_key: Option<SidebarSnapKey> = if snap_eligible && cached_snap.is_none() {
        Some(SidebarSnapKey {
            world: env.world_key.unwrap().clone(),
            hub: hub.to_string(),
            generation: text(p, "generation").to_string(),
            epoch: text(p, "epoch").to_string(),
            target_kind: text(&p["target"], "kind").to_string(),
            target_id: text(&p["target"], "id").to_string(),
            native_key: text(p, "nativeKey").to_string(),
            local_override: local_override_ref.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string())),
            mode,
            query: query.clone(),
            mpick: mpick.clone(),
            side_sel: side_sel.to_string(),
            open_bools: open_bools_ref.iter().map(|(k, b)| ((*k).to_string(), *b)).collect(),
            ppage: ppage_draft.to_string(),
            look: look_draft.to_string(),
            runon: runon_ref.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
        })
    } else {
        None
    };

    let (mut shown, ns_local, out_snap, deferred_pack, snap_bots_in_body, snap_id, inv_id, out_project_page) = if let Some(s) = cached_snap {
        let sf = &s.fields;
        let get_f = |k: &str| -> Value {
            if defer_snap { Value::Null } else { sf.get(k).map(crate::retained::PackedRef::into_owned).unwrap_or(Value::Null) }
        };
        let bots_in_body = defer_snap && bot_page.is_object();
        let bots_val = if !defer_snap || bots_in_body {
            sf.get("bots").map(crate::retained::PackedRef::into_owned).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let mut sm = serde_json::Map::with_capacity(32);
        sm.insert("projects".into(), get_f("projects"));
        sm.insert("sidebarPages".into(), get_f("sidebarPages"));
        sm.insert("nativeSidebar".into(), json!(1));
        sm.insert("active".into(), get_f("active"));
        sm.insert("legacy".into(), get_f("legacy"));
        sm.insert("thread".into(), shown_thread);
        sm.insert("rooms".into(), get_f("rooms"));
        sm.insert("bots".into(), bots_val);
        sm.insert("theme".into(), Value::String(setting(st, "ui.theme").into()));
        sm.insert("notifySound".into(), Value::Bool(crate::push::sound_on(st.settings.get(crate::push::SOUND).map(String::as_str))));
        sm.insert("notifySoundVolume".into(), Value::from(crate::push::sound_volume(st.settings.get(crate::push::SOUND_VOLUME).map(String::as_str))));
        sm.insert("mouse".into(), json!({"2d":setting(st,"mouse.2d"),"3d":setting(st,"mouse.3d"),"invert":setting(st,"mouse.invert"),"panInvert":setting(st,crate::mouse::PAN_INVERT_KEY),"nav":setting(st,crate::mouse::NAV_KEY)}));
        sm.insert("browserStart".into(), Value::String(crate::settings::browser_start::url(setting(st, crate::settings::browser_start::KEY))));
        sm.insert("renaming".into(), renaming);
        sm.insert("deleting".into(), deleting);
        sm.insert("bot".into(), Value::Null);
        sm.insert("settings".into(), if super::settings::is_open(&session) { super::settings::view(st, &session, hub_info) } else { Value::Null });
        sm.insert("newRoom".into(), super::botforms::new_room(st, hub, &session).unwrap_or(Value::Null));
        sm.insert("newBot".into(), super::botforms::new_bot(st, &session).unwrap_or(Value::Null));
        sm.insert("projectHome".into(), Value::Null);
        sm.insert("settingsPages".into(), if defer_snap { Value::Null } else { palette_pages_cached() });
        sm.insert("focusEnabled".into(), Value::Bool(setting(st, crate::bots::focus::SETTING_ENABLED) == "on"));
        // Exact same key insertion order as the miss path (`noProvider`, `machines` BEFORE `sections`, `sideTabs`, `jump`, `groupsTo`)
        // so `preserve_order` IndexMap keys match 1:1 across miss<->hit transitions in `delta::diff`.
        let no_provider = match env.models_val {
            Some(mv) => crate::settings::provider_notice::from_screen_value(mv, env.models_probed_here, setting(st, "accounts.inventory")),
            None => crate::settings::provider_notice::from_screen(hub_info["models"].as_str(), hub_info["modelsProbedHere"].as_bool(), setting(st, "accounts.inventory")),
        };
        if !no_provider.is_null() { sm.insert("noProvider".into(), no_provider); }
        if sf.contains_key("machines") { sm.insert("machines".into(), get_f("machines")); }
        sm.insert("sections".into(), get_f("sections"));
        sm.insert("sideTabs".into(), get_f("sideTabs"));
        sm.insert("jump".into(), get_f("jump"));
        sm.insert("groupsTo".into(), get_f("groupsTo"));
        let mut out_project_page: Option<Arc<DeferredProjectPage>> = None;
        if let Some((base_id, base_pp)) = &s.project_page {
            let pp_arc = hydrate_project_page_cached(*base_id, base_pp, st, side_sel, hub_info, env.cache);
            if defer_snap {
                sm.insert("projectPage".into(), Value::Null);
                out_project_page = Some(pp_arc);
            } else {
                sm.insert("projectPage".into(), pp_arc.materialize());
            }
        }
        if sf.contains_key("activeSettled") { sm.insert("activeSettled".into(), get_f("activeSettled")); }
        if sf.contains_key("conversationHistory") { sm.insert("conversationHistory".into(), get_f("conversationHistory")); }
        if sf.contains_key("olderProjects") { sm.insert("olderProjects".into(), get_f("olderProjects")); }
        let snap_arc = if defer_snap { Some(Arc::clone(sf)) } else { None };
        let local_out = patch_local_view_id(&s.local, &s.view_id, cur_view_id);
        (Value::Object(sm), local_out, snap_arc, None, bots_in_body, sf.id, sf.inv_id, out_project_page)
    } else {
        // Tier 2.5 (SidebarCoreCache): view-, target-, generation-, epoch-, and native-key-independent core.
        let core_key: Option<SidebarCoreKey> = snap_key.as_ref().map(|sk| SidebarCoreKey {
            world: sk.world.clone(),
            hub: sk.hub.clone(),
            mode: sk.mode,
            query: sk.query.clone(),
            mpick: sk.mpick.clone(),
            side_sel: sk.side_sel.clone(),
            open_bools: sk.open_bools.clone(),
            ppage: sk.ppage.clone(),
        });
        let cached_core: Option<Arc<SidebarCore>> = core_key.as_ref().and_then(|ck| {
            env.cache.and_then(|cm| cm.lock().ok().and_then(|mut c| {
                let idx = c.core.iter().position(|sc| sc.key == *ck && now_s >= sc.valid_from && now_s < sc.valid_until)?;
                let last = c.core.len() - 1;
                if idx != last {
                    let sc = c.core.remove(idx);
                    c.core.push(sc);
                }
                c.core.last().map(Arc::clone)
            }))
        });
        // (a machine picked filters the merged rows: the join stays, so a project is the same row whichever machine is picked)
        let un_far: &HashMap<String,String>=un.far;
        let Some(mut ns)=NativeSidebar::prepare(p,mode,&query,&session["open"],st.projects.keys().cloned().chain(far.iter().flat_map(|(_,f)|f.projects.keys().cloned())).collect()) else { return refused("sidebar.key-or-capability") };
        if action=="native-sidebar-page" && !ns.accept(value) { return Some(plain(json!({"refused":true,"local":p.get("local").cloned().unwrap_or(json!({}))}))) }
        if action=="native-sidebar-page" { session["drafts"]["@menu"]=json!(""); session["drafts"]["@del"]=json!(""); }
        // Fast path: when `SidebarCore` hits AND `mode == "active"`, we need neither `sidebar::plan` nor `sections`.
        let skip_plan = cached_core.is_some() && mode == "active";
        let open: HashSet<String>=session["open"].as_object().into_iter().flatten().filter(|(_,v)|v.as_bool()==Some(true)).map(|(k,_)|k.clone()).collect();
        // a search unfolds the older projects too (Side.unfolded)
        let opts=sidebar::Opts { hub,now:now_s,selected:side_sel,open:&open,older_open:flag(&session,"old-projects") || !query.is_empty(),query:&query };
        let plan_opt = (!skip_plan).then(|| {
            if mode == "active" {
                sidebar::plan_for_active_mode(st, &opts)
            } else {
                sidebar::plan_for_mode(st, &opts, false)
            }
        });
        let fopen: HashSet<String>;
        let fopts;
        let fplans: Vec<(&str,&State,sidebar::Plan)>=if skip_plan || far.is_empty() { vec![] } else {
            // a linked project shown as one with a project here opens and shuts with it
            let mut fo = open.clone();
            for (f,l) in un_far.iter() { if open.contains(l) { fo.insert(f.clone()); } if open.contains(&format!("arch:{l}")) { fo.insert(format!("arch:{f}")); } }
            fopen = fo;
            fopts = sidebar::Opts { open:&fopen,..opts };
            far.iter().filter(|(_,f)|!f.projects.is_empty()).map(|(m,f)| {
                let fp = if mode == "active" { sidebar::plan_for_active_mode(f, &fopts) } else { sidebar::plan_for_mode(f, &fopts, false) };
                (m.as_str(), *f, fp)
            }).collect()
        };
        let mut reused_projects_packed: Option<crate::retained::Packed> = None;
        let mut projects_pending: Option<ProjectsCachePending> = None;
        let mut projects_valid_until: Option<u64> = None;
        let mut cached_ns_local: Option<Value> = None;
        let (projects_val, projects_page) = if skip_plan {
            (Value::Array(vec![]), Value::Null)
        } else if mode == "active" {
            let selected_project = st.threads.get(side_sel).map(|t| t.project.as_str()).unwrap_or("");
            let (_, projects_page) = ns.slice_ids(&[], "projects", "", ns.project_limit(), selected_project);
            (Value::Array(vec![]), projects_page)
        } else {
        let proj_cache_key: Option<ProjectsCacheKey> = match (&snap_key, env.cache, env.world_key) {
            (Some(sk), Some(_), Some(wk)) if action != "native-sidebar-page" => Some(ProjectsCacheKey {
                st_ptr: st as *const State as usize,
                state_id: st.state_id.0,
                plan_rev: st.plan_rev,
                tree_rev: st.tree_rev,
                projects_non_swarm_rev: st.projects_non_swarm_rev,
                far: far.iter().map(|(m, f)| (m.clone(), *f as *const State as usize, f.state_id.0, f.plan_rev, f.tree_rev, f.projects_non_swarm_rev, f.sidebar_rev)).collect(),
                mirrors_gen: wk.mirrors_gen,
                registry_fp: wk.registry_fp,
                hub: sk.hub.clone(),
                generation: sk.generation.clone(),
                epoch: sk.epoch.clone(),
                target_kind: sk.target_kind.clone(),
                target_id: sk.target_id.clone(),
                native_key: sk.native_key.clone(),
                local_override: sk.local_override.clone(),
                mode: sk.mode,
                query: sk.query.clone(),
                mpick: sk.mpick.clone(),
                side_sel: sk.side_sel.clone(),
                open_bools: sk.open_bools.clone(),
                look: sk.look.clone(),
                runon: sk.runon.clone(),
                boat_ready: crate::net::registry::boat_ready(),
            }),
            _ => None,
        };
        enum ProjCacheHit {
            Packed(crate::retained::Packed, Value, Value, u64),
            DeferredPatch(ProjectsCachePending, Value, Value),
        }
        let defer_projects_pack = defer_snap && snap_key.is_some();
        let proj_cache_hit: Option<ProjCacheHit> = proj_cache_key.as_ref().and_then(|pk| {
            let cm = env.cache?;
            // Snapshot entry handles under `cm.lock()` and release the lock before any
            // `try_get_hot()` / `swarm_rows()` work so concurrent `finish_deferred_pack` calls never contend on `cm`.
            let (entry_packed, entry_valid_from, entry_base_vu, entry_page, entry_ns_local, entry_view_id, entry_meta) = {
                let mut guard = cm.lock().ok()?;
                let pos = guard.projects.iter().position(|e| {
                    e.key == *pk && now_s >= e.valid_from && now_s < e.base_valid_until
                })?;
                let last = guard.projects.len() - 1;
                if pos != last {
                    let e = guard.projects.remove(pos);
                    guard.projects.push(e);
                }
                let entry = guard.projects.last().unwrap();
                if entry.verified_sidebar_rev == st.sidebar_rev && now_s < entry.valid_until {
                    let loc = patch_local_view_id(&entry.ns_local, &entry.view_id, cur_view_id);
                    return Some(ProjCacheHit::Packed(entry.projects_packed.clone(), entry.projects_page.clone(), loc, entry.valid_until));
                }
                if !mpick.is_empty() && mpick != "@here" {
                    return None;
                }
                (
                    entry.projects_packed.clone(),
                    entry.valid_from,
                    entry.base_valid_until,
                    entry.projects_page.clone(),
                    entry.ns_local.clone(),
                    entry.view_id.clone(),
                    entry.meta.clone(),
                )
            };
            // Swarm-only update on local hub (non-swarm local state and all far peers' `sidebar_rev` are
            // unchanged via `ProjectsCacheKey`): patch only local-owned projects that had or now have live
            // swarms, leaving far-only projects and `@off:` rows untouched.
            // Skip patching if `entry_packed` fell out of `HOT_PACKED` (never synchronously decompress here).
            let hot_array = entry_packed.try_get_hot_array();
            let hot_val = if hot_array.is_none() { Some(entry_packed.try_get_hot()?) } else { None };
            let arr_len = match (&hot_array, &hot_val) {
                (Some(a), _) => a.len(),
                (_, Some(h)) => h.as_array()?.len(),
                _ => return None,
            };
            let hub_prefix = if hub.is_empty() { String::new() } else { format!("{hub}|") };
            let mut live_sw_projs: crate::state::FastSet<&str> = Default::default();
            if st.pebble.has_live_swarm() {
                for rid in st.pebble.live_swarm_ids() {
                    if let Some(r) = st.rooms_nav.get(rid) {
                        if r.swarm_live() {
                            live_sw_projs.insert(r.project.as_str());
                        }
                    }
                }
            }
            let mut patches: Vec<(usize, Value)> = Vec::new();
            let mut swarm_vu = u64::MAX;
            for idx in 0..arr_len {
                let proj: &Value = match (&hot_array, &hot_val) {
                    (Some(a), _) => a[idx].as_ref(),
                    (_, Some(h)) => &h.as_array().unwrap()[idx],
                    _ => unreachable!(),
                };
                // Far-only projects carry a non-empty `machine` and their swarms come from the far peer
                // (whose `sidebar_rev` is pinned in `ProjectsCacheKey`). `@off:` rows are not in `st.projects`.
                if !proj.get("machine").and_then(Value::as_str).unwrap_or("").is_empty() {
                    continue;
                }
                let raw_id = proj.get("id").and_then(Value::as_str).unwrap_or("");
                let owner = raw_id.strip_prefix(hub_prefix.as_str()).unwrap_or(raw_id);
                if !st.projects.contains_key(owner) {
                    continue;
                }
                let had_swarms = proj.get("swarms").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
                let has_swarms = live_sw_projs.contains(owner);
                if !had_swarms && !has_swarms { continue; }
                let new_sw = Value::Array(sidebar::swarm_rows(st, &opts, owner));
                if let Some(sws) = new_sw.as_array() {
                    for sw in sws {
                        if let Some(srid) = sw.get("id").and_then(Value::as_str) {
                            let rid = srid.strip_prefix(hub_prefix.as_str()).unwrap_or(srid);
                            if let Some(r) = st.rooms_nav.get(rid) {
                                if r.last > 0 {
                                    let next_t = ago_next_change(now_s, r.last);
                                    if next_t > now_s && next_t < swarm_vu { swarm_vu = next_t; }
                                }
                            }
                        }
                    }
                }
                if proj.get("swarms") != Some(&new_sw) {
                    patches.push((idx, new_sw));
                }
            }
            let new_vu = entry_base_vu.min(swarm_vu);
            let loc = patch_local_view_id(&entry_ns_local, &entry_view_id, cur_view_id);
            if patches.is_empty() {
                if let Ok(mut guard) = cm.lock() {
                    if let Some(e) = guard.projects.iter_mut().rev().find(|e| e.key == *pk) {
                        e.verified_sidebar_rev = st.sidebar_rev;
                        e.valid_until = new_vu;
                    }
                }
                return Some(ProjCacheHit::Packed(entry_packed, entry_page, loc, new_vu));
            }
            if defer_projects_pack {
                let base_hot = match &hot_val {
                    Some(crate::retained::PackedRef::Shared(arc)) => Some(Arc::clone(arc)),
                    _ => None,
                };
                let mut updated_meta = entry_meta;
                if let Some(ref mut m) = updated_meta {
                    for (idx, _) in &patches {
                        if let Some(vu) = m.owner_valid_untils.get_mut(*idx) {
                            if new_vu < *vu { *vu = new_vu; }
                        }
                    }
                }
                let pending = ProjectsCachePending {
                    key: pk.clone(),
                    verified_sidebar_rev: st.sidebar_rev,
                    valid_from: entry_valid_from,
                    base_valid_until: entry_base_vu,
                    valid_until: new_vu,
                    data: ProjectsPendingData::Patch {
                        base: entry_packed,
                        base_hot,
                        base_hot_array: hot_array,
                        patches,
                    },
                    projects_page: entry_page.clone(),
                    meta: updated_meta,
                };
                return Some(ProjCacheHit::DeferredPatch(pending, entry_page, loc));
            }
            let mut cloned: Vec<Value> = match (&hot_array, &hot_val) {
                (Some(a), _) => a.iter().map(|v| (**v).clone()).collect(),
                (_, Some(h)) => h.as_array().unwrap().clone(),
                _ => unreachable!(),
            };
            for (idx, new_sw) in patches {
                if let Some(obj) = cloned[idx].as_object_mut() {
                    obj.insert("swarms".into(), new_sw);
                }
            }
            let new_packed = crate::retained::Packed::from_hot(Value::Array(cloned));
            if let Ok(mut guard) = cm.lock() {
                if let Some(e) = guard.projects.iter_mut().rev().find(|e| e.key == *pk) {
                    e.projects_packed = new_packed.clone();
                    e.verified_sidebar_rev = st.sidebar_rev;
                    e.valid_until = new_vu;
                }
            }
            Some(ProjCacheHit::Packed(new_packed, entry_page, loc, new_vu))
        });
        if let Some(hit) = proj_cache_hit {
            match hit {
                ProjCacheHit::Packed(packed, pp, loc, vu) => {
                    let pval = if defer_projects_pack {
                        Value::Null
                    } else {
                        packed.get_hot().into_owned()
                    };
                    reused_projects_packed = Some(packed);
                    projects_valid_until = Some(vu);
                    cached_ns_local = Some(loc);
                    (pval, pp)
                }
                ProjCacheHit::DeferredPatch(pending, pp, loc) => {
                    projects_valid_until = Some(pending.valid_until);
                    projects_pending = Some(pending);
                    cached_ns_local = Some(loc);
                    (Value::Null, pp)
                }
            }
        } else {
        prof!("present.unified.projects");
        let plan = plan_opt.as_ref().unwrap();
        // the project that draws a merged row (this hub's, else a linked machine's) -> the other copies shown in it: (machine, state, plan, far id)
        let owner_live=|l: &str| st.projects.contains_key(l) || far.iter().any(|(_,f)|f.projects.contains_key(l));
        let mut partners: HashMap<&str,Vec<(&str,&State,&sidebar::Plan,&str)>>=HashMap::new();
        for (m,f,fp) in &fplans { for id in fp.ids() { if let Some(l)=un_far.get(id) { if l!=id && owner_live(l) { partners.entry(l.as_str()).or_default().push((*m,*f,fp,id)); } } } }
        let selected_project=st.threads.get(side_sel).map(|t|t.project.as_str()).unwrap_or("");
        // Find.rows: the projects whose name fuzzy-matches, and those holding a thread the search finds; the one holding the open thread stays (Side.cur.held)
        let far_hit=|id: &str| partners.get(id).map_or(false,|v|v.iter().any(|(_,_,fp,f)|fp.has_hit(f)));
        let mut ids: Vec<&str>=plan.ids().into_iter().filter(|id| query.is_empty() || *id==selected_project || st.projects.get(*id).map_or(false,|p|fuzzy_hit(&p.title,&query)) || plan.has_hit(id) || far_hit(id)).collect();
        let joined: HashSet<&str>=partners.values().flatten().map(|(_,_,_,f)|*f).collect();
        // one list over machines: each machine's projects keep their order, and stand by recency among the others' (live first, then the newest);
        // a project shown as one with a linked machine's stands where the livelier of them would
        let lowest=|pl: &sidebar::Plan,id: &str| pl.place(id).unwrap_or((2,std::cmp::Reverse(0)));
        let mut lists=vec![ids.drain(..).map(|id|(partners.get(id).into_iter().flatten().map(|(_,_,fp,f)|lowest(fp,f)).fold(lowest(plan,id),std::cmp::min),id)).collect::<Vec<_>>()];
        // (a linked copy in no merged row is waiting for its machine's origin (present/merged.rs): not drawn until it is known; no rows: no join made)
        let keyed=|id: &str| un.rows.is_empty() || un.rows.contains_key(id) || un.far.contains_key(id);
        for (_,f,fp) in &fplans { lists.push(fp.ids().into_iter().filter(|id| !joined.contains(id) && keyed(id)).filter(|id| query.is_empty() || f.projects.get(*id).map_or(false,|p|fuzzy_hit(&p.title,&query)) || fp.has_hit(id) || far_hit(id)).map(|id|(partners.get(id).into_iter().flatten().map(|(_,_,pp,x)|lowest(pp,x)).fold(lowest(fp,id),std::cmp::min),id)).collect()); }
        let ids: Vec<&str>=sidebar::merge_ordered(lists,&|x|x.0).into_iter().map(|x|x.1).collect();
        let project_limit=ns.project_limit();
        // For now an explicitly opened thread in a folded Older project is unported. The recent list
        // already offers only visible projects; forcing an excluded project needs the filter exception port.
        // (a removed project's thread still draws, with no row for it)
        if mode!="active" && !selected_project.is_empty() && selected_project!=sidebar::SCRATCH && selected_project!=sidebar::CHATS && !ids.contains(&selected_project) && st.projects.get(selected_project).map_or(false,|p|!p.removed) { return refused("sidebar.selected-project-hidden") }
        let ids: Vec<&str>=if mode=="active" { vec![] } else { ids };
        let (mut indices,projects_page)=ns.slice_ids(&ids,"projects","",project_limit,selected_project);
        indices.sort_unstable(); // Mob.native.keep_projects keeps source order, including the selected exception.
        let selected: Vec<&str>=indices.into_iter().map(|i|ids[i]).collect();
        let joined_sel: Vec<&str>=selected.iter().filter_map(|id|partners.get(id)).flatten().map(|(_,_,_,f)|*f).collect();
        let row_limit=(ns.row_budget()/(plan.list_count(&selected)+fplans.iter().map(|(_,_,fp)|fp.list_count(&selected)+fp.list_count(&joined_sel)).sum::<usize>()).max(1)).max(1);
        // a thread row's place among another machine's rows of the same project: its shelf's order key (sidebar::merge_rows)
        let hub_prefix = format!("{hub}|");
        let row_key = |kind: &str, qid: &str| -> i128 {
            let id = qid.strip_prefix(hub_prefix.as_str()).unwrap_or(qid);
            let s = if id.contains('~') {
                far.iter().map(|(_, f)| *f).find(|f| f.threads.contains_key(id))
            } else {
                st.threads.contains_key(id).then_some(st)
            };
            s.map_or(0, |s| sidebar::row_key(s, kind, id))
        };
        let link_cands = if un.rows.is_empty() { vec![] } else { link_with_candidates(un.rows) };
        let track_proj_vu = defer_projects_pack && proj_cache_key.is_some();
        let snooze_vu: u64 = if st.snooze_until.is_empty() {
            u64::MAX
        } else {
            st.snooze_until.values().filter(|&&u| u > now_s).min().copied().unwrap_or(u64::MAX)
        };
        // Incremental reuse: when `ProjectsCacheKey` missed only due to `plan_rev` or
        // `projects_non_swarm_rev` (e.g. a single-project turn end), reuse every unchanged project
        // from the warm `ProjectsCacheEntry` and only rebuild dirty projects on `state.read`.
        enum IncrBaseHot {
            Array(Arc<[Arc<Value>]>),
            One(Arc<Value>),
        }
        impl IncrBaseHot {
            fn get_clone(&self, idx: usize) -> Option<Value> {
                match self {
                    Self::Array(arr) => arr.get(idx).map(|v| (**v).clone()),
                    Self::One(arc) => arc.as_array().and_then(|a| a.get(idx)).cloned(),
                }
            }
        }
        let incr_base: Option<(crate::retained::Packed, IncrBaseHot, ProjectsIncrementalMeta)> = if mpick.is_empty() {
            proj_cache_key.as_ref().and_then(|pk| {
                let cm = env.cache?;
                let (packed, meta) = {
                    let guard = cm.lock().ok()?;
                    let entry = guard.projects.iter().rev().find(|e| {
                        e.key.matches_base_for_incremental(pk)
                            && now_s >= e.valid_from
                            && e.meta.as_ref().is_some_and(|m| {
                                m.proj_sidebar_global_rev == st.proj_sidebar_global_rev
                                    && m.row_limit == row_limit
                            })
                    })?;
                    (entry.projects_packed.clone(), entry.meta.clone()?)
                };
                let expected_len = meta.selected_owners.len() + meta.off_count;
                if let Some(arr) = packed.try_get_hot_array() {
                    if arr.len() != expected_len {
                        return None;
                    }
                    return Some((packed, IncrBaseHot::Array(arr), meta));
                }
                let hot = packed.try_get_hot()?;
                let arc = match hot {
                    crate::retained::PackedRef::Shared(arc) => arc,
                    _ => return None,
                };
                let arr = arc.as_array()?;
                if arr.len() != expected_len {
                    return None;
                }
                Some((packed, IncrBaseHot::One(arc), meta))
            })
        } else {
            None
        };
        let old_pos: crate::state::FastMap<&str, usize> = match &incr_base {
            Some((_, _, meta)) => meta.selected_owners.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect(),
            None => Default::default(),
        };
        // Lazily pre-scan sparse `project.{pick,icon,color}.*` prefixes only if at least one local project is rebuilt.
        let mut proj_badges_opt: Option<(
            crate::state::FastMap<&str, &str>,
            crate::state::FastMap<&str, &str>,
            crate::state::FastMap<&str, &str>,
        )> = None;
        let mut proj_base_vu = snooze_vu;
        let mut proj_swarm_vu = u64::MAX;
        let mut kbuf = String::with_capacity(48);
        let record_meta = track_proj_vu && mpick.is_empty();
        let mut new_selected_owners: Vec<String> = if record_meta { Vec::with_capacity(selected.len()) } else { Vec::new() };
        let mut new_owner_is_local: Vec<bool> = if record_meta { Vec::with_capacity(selected.len()) } else { Vec::new() };
        let mut new_owner_proj_revs: Vec<u64> = if record_meta { Vec::with_capacity(selected.len()) } else { Vec::new() };
        let mut new_owner_valid_untils: Vec<u64> = if record_meta { Vec::with_capacity(selected.len()) } else { Vec::new() };
        let use_assemble = defer_projects_pack && incr_base.is_some();
        let mut assemble_slots: Vec<ProjectAssembleSlot> = if use_assemble { Vec::with_capacity(selected.len() + 8) } else { Vec::new() };
        let mut projects: Vec<Value> = if use_assemble { Vec::new() } else { Vec::with_capacity(selected.len()) };
        for owner in selected {
            let is_local_owner = st.projects.contains_key(owner);
            let cur_proj_rev = if is_local_owner { st.proj_sidebar_rev(owner) } else { 0 };
            if let Some((_, ref base_arc, ref meta)) = incr_base {
                if let Some(&old_idx) = old_pos.get(owner) {
                    let old_vu = meta.owner_valid_untils[old_idx];
                    if meta.owner_is_local[old_idx] == is_local_owner
                        && (!is_local_owner || meta.owner_proj_revs[old_idx] == cur_proj_rev)
                        && now_s < old_vu
                    {
                        if !meta.next_pages.is_empty() {
                            ns.restore_owner_pages(&meta.next_pages, owner);
                            if let Some(ps) = partners.get(owner) {
                                for (_, _, _, fid) in ps {
                                    ns.restore_owner_pages(&meta.next_pages, fid);
                                }
                            }
                        }
                        if old_vu < proj_base_vu { proj_base_vu = old_vu; }
                        if record_meta {
                            new_selected_owners.push(owner.to_string());
                            new_owner_is_local.push(is_local_owner);
                            new_owner_proj_revs.push(cur_proj_rev);
                            new_owner_valid_untils.push(old_vu);
                        }
                        if use_assemble {
                            assemble_slots.push(ProjectAssembleSlot::Reuse(old_idx));
                        } else if let Some(v) = base_arc.get_clone(old_idx) {
                            projects.push(v);
                        }
                        continue;
                    }
                }
            }
            // the plan (and state) that holds this project: this hub's, else the linked machine's it came from
            let (pst,pplan,machine)=if is_local_owner { (st,plan,"") } else { match fplans.iter().find(|(_,f,_)|f.projects.contains_key(owner)) { Some((m,f,fp)) => (*f,fp,*m), None => (st,plan,"") } };
            let mut own_base_vu = snooze_vu.min(pplan.quiet_expiry(owner));
            let mut own_sw_vu = u64::MAX;
            let Some(mut project)=pplan.project_with_vu(owner,&mut |kind,ids| {
                let (mut indices,pager)=ns.slice_ids(ids,kind,owner,row_limit,side_sel);
                indices.sort_unstable(); // Mob.native.tree_rows filters in tree order.
                (indices,pager)
            }, if track_proj_vu {
                Some((&mut own_base_vu, &mut own_sw_vu))
            } else { None }) else { continue };
            let (pick, icon_raw, color_raw) = if std::ptr::eq(pst, st) {
                let (proj_picks, proj_icons, proj_colors) = proj_badges_opt.get_or_insert_with(|| {
                    (
                        st.settings_prefix("project.pick.")
                            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("project.pick.").map(|id| (id, v.as_str()))).flatten())
                            .collect(),
                        st.settings_prefix("project.icon.")
                            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("project.icon.").map(|id| (id, v.as_str()))).flatten())
                            .collect(),
                        st.settings_prefix("project.color.")
                            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("project.color.").map(|id| (id, v.as_str()))).flatten())
                            .collect(),
                    )
                });
                (
                    proj_picks.get(owner).copied().unwrap_or(""),
                    proj_icons.get(owner).copied().unwrap_or(""),
                    proj_colors.get(owner).copied().unwrap_or(""),
                )
            } else {
                kbuf.clear(); kbuf.push_str("project.pick."); kbuf.push_str(owner);
                let pk = setting(pst, &kbuf);
                kbuf.clear(); kbuf.push_str("project.icon."); kbuf.push_str(owner);
                let ic = setting(pst, &kbuf);
                kbuf.clear(); kbuf.push_str("project.color."); kbuf.push_str(owner);
                let co = setting(pst, &kbuf);
                (pk, ic, co)
            };
            let icon=super::badge::icon_eff(icon_raw,pick,pst.projects.get(owner).map_or("",|p|p.title.as_str()));
            project["icon"]=json!(icon);
            let color=super::badge::color_eff(color_raw,pick,owner);
            project["color"]=json!(color); project["css"]=json!(super::badge::css_of(color));
            project["machine"]=json!(machine);
            // folded by its chevron (0.14's project-closed:<id>): the window draws its head alone
            kbuf.clear(); kbuf.push_str("project-closed:"); kbuf.push_str(owner);
            project["closed"]=json!(flag(&session,&kbuf));
            if machine.is_empty() && text(&session["drafts"],"@look")==owner { project["look"]=super::badge::editor(owner,color,icon); }
            // another machine's project: its marker after the name ("on desktop"); this machine's has none
            if !machine.is_empty() { let m=un.mark(machine); sidebar::label_rows(&mut project,&m); project["mark"]=m; }
            // the same repository on a linked machine: its threads in this project, each row naming its machine
            if let Some(ps)=partners.get(owner) {
                let (mut machines,mut marks): (Vec<Value>,Vec<Value>)=(vec![],vec![]);
                // a row drawn from a linked machine's copy (no copy here) names that machine among its machines, and no single "on <machine>"
                if !machine.is_empty() { machines.push(json!(machine)); marks.push(un.mark(machine)); project.as_object_mut().unwrap().remove("mark"); }
                for (m,_,fp,fid) in ps {
                    let mut partner_sw_vu = u64::MAX;
                    let Some(mut fproj)=fp.project_with_vu(fid,&mut |kind,ids| { let (mut indices,pager)=ns.slice_ids(ids,kind,fid,row_limit,side_sel); indices.sort_unstable(); (indices,pager) }, if track_proj_vu { Some((&mut own_base_vu, &mut partner_sw_vu)) } else { None }) else { continue };
                    let pq_exp = fp.quiet_expiry(fid);
                    if pq_exp < own_base_vu { own_base_vu = pq_exp; }
                    if partner_sw_vu < own_base_vu { own_base_vu = partner_sw_vu; }
                    sidebar::label_rows(&mut fproj,&un.mark(m));
                    sidebar::join_project(&mut project,fproj,&row_key);
                    if !machines.contains(&json!(m)) { machines.push(json!(m)); marks.push(un.mark(m)); }
                }
                project["machines"]=json!(machines);
                // a new thread of this repository on the machine chosen: this one's project, or a linked one's (the request goes there)
                project["newOn"]=if machine.is_empty() { new_on(owner,ps.iter().map(|(m,_,_,fid)|(*m,*fid)),un) } else { new_on_far(std::iter::once((machine,owner)).chain(ps.iter().map(|(m,_,_,fid)|(*m,*fid))),un) };
                // the machines it is also on, after its name ("also on desktop"); each of their rows keeps its own marker
                project["also"]=json!(if machine.is_empty() { sidebar::also_label(&marks) } else { sidebar::also_label(&marks).replacen("also on","on",1) }); project["marks"]=json!(marks);
            }
            let owner_row = un.rows.get(owner);
            if track_proj_vu {
                if let Some(off_ths) = owner_row.and_then(|r| r.pointer("/off/threads")).and_then(Value::as_array) {
                    for t in off_ths {
                        if let Some(at) = t.get("activity").and_then(Value::as_u64) {
                            if at > 0 {
                                let nt = ago_next_change(now_s, at);
                                if nt > now_s && nt < own_base_vu { own_base_vu = nt; }
                            }
                        }
                    }
                }
            }
            merged_fields(&mut project,owner_row,hub,opts.now,un.here,&session["drafts"]);
            if machine.is_empty() { let l=link_with_using(owner,un.rows,&link_cands); if l.as_array().map_or(false,|a|!a.is_empty()) { project["linkWith"]=l; } }
            if own_base_vu < proj_base_vu { proj_base_vu = own_base_vu; }
            if is_local_owner {
                if own_sw_vu < proj_swarm_vu { proj_swarm_vu = own_sw_vu; }
            } else if own_sw_vu < proj_base_vu {
                proj_base_vu = own_sw_vu;
            }
            let own_vu = own_base_vu.min(own_sw_vu);
            if record_meta {
                new_selected_owners.push(owner.to_string());
                new_owner_is_local.push(is_local_owner);
                new_owner_proj_revs.push(cur_proj_rev);
                new_owner_valid_untils.push(own_vu);
            }
            if use_assemble {
                assemble_slots.push(ProjectAssembleSlot::Built(project));
            } else {
                projects.push(project);
            }
        }
        // a project every machine of which is off (known from the registry on the home): its row, dimmed, after the live ones
        let mut off_vu = u64::MAX;
        let mut off_count = 0usize;
        if mode!="active" {
            let can_reuse_off = incr_base.as_ref().is_some_and(|(_, _, meta)| now_s < meta.off_valid_until);
            if can_reuse_off {
                let (_, base_arc, meta) = incr_base.as_ref().unwrap();
                off_vu = meta.off_valid_until;
                off_count = meta.off_count;
                if off_vu < proj_base_vu { proj_base_vu = off_vu; }
                let off_start = meta.selected_owners.len();
                for i in 0..off_count {
                    if use_assemble {
                        assemble_slots.push(ProjectAssembleSlot::Reuse(off_start + i));
                    } else if let Some(v) = base_arc.get_clone(off_start + i) {
                        projects.push(v);
                    }
                }
            } else {
                for (k,r) in un.rows.iter().filter(|(k,_)|k.starts_with("@off:")) {
                    if track_proj_vu {
                        if let Some(off_ths) = r.pointer("/off/threads").and_then(Value::as_array) {
                            for t in off_ths {
                                if let Some(at) = t.get("activity").and_then(Value::as_u64) {
                                    if at > 0 {
                                        let nt = ago_next_change(now_s, at);
                                        if nt > now_s && nt < off_vu { off_vu = nt; }
                                    }
                                }
                            }
                        }
                    }
                    if query.is_empty() || fuzzy_hit(text(r,"name"),&query) {
                        off_count += 1;
                        let row_v = off_project(k,r,hub,opts.now);
                        if use_assemble {
                            assemble_slots.push(ProjectAssembleSlot::Built(row_v));
                        } else {
                            projects.push(row_v);
                        }
                    }
                }
                if off_vu < proj_base_vu { proj_base_vu = off_vu; }
            }
        }
        // the machine switcher filters the merged rows: the rows that machine has a copy of, with that machine's threads only
        if !mpick.is_empty() { projects=pick_filter(projects,&mpick); }
        if defer_projects_pack {
            if let Some(pk) = proj_cache_key {
                let vu = proj_base_vu.min(proj_swarm_vu);
                projects_valid_until = Some(vu);
                let new_meta = record_meta.then(|| ProjectsIncrementalMeta {
                    proj_sidebar_global_rev: st.proj_sidebar_global_rev,
                    row_limit,
                    selected_owners: new_selected_owners,
                    owner_is_local: new_owner_is_local,
                    owner_proj_revs: new_owner_proj_revs,
                    owner_valid_untils: new_owner_valid_untils,
                    off_valid_until: off_vu,
                    off_count,
                    next_pages: ns.next_pages_snapshot(),
                });
                let data = if let Some((base_packed, base_hot_kind, _)) = incr_base.filter(|_| use_assemble) {
                    let (base_hot, base_hot_array) = match base_hot_kind {
                        IncrBaseHot::Array(arr) => (None, Some(arr)),
                        IncrBaseHot::One(arc) => (Some(arc), None),
                    };
                    ProjectsPendingData::Assemble {
                        base: base_packed,
                        base_hot,
                        base_hot_array,
                        slots: assemble_slots,
                    }
                } else {
                    ProjectsPendingData::Built(Value::Array(projects))
                };
                projects_pending = Some(ProjectsCachePending {
                    key: pk,
                    verified_sidebar_rev: st.sidebar_rev,
                    valid_from: now_s,
                    base_valid_until: proj_base_vu,
                    valid_until: vu,
                    data,
                    projects_page: projects_page.clone(),
                    meta: new_meta,
                });
                (Value::Null, projects_page)
            } else {
                (Value::Array(projects), projects_page)
            }
        } else {
            (Value::Array(projects), projects_page)
        }
        }
        };

        // Tier 2 (InvariantCache): reuse `rooms`, `groupsTo`, and `jump` when WorldKey + hub match and `now_s < jump_valid_until`.
        // When `defer_snap && snap_eligible`, share `Arc<InvValues>` directly into `SnapFields` with zero JSON clones for `groupsTo` and `jump`
        // (and for `rooms` when `query.is_empty()`; when `!query.is_empty()`, filter directly from `rooms_arc` so only matching rooms are cloned).
        let filter_rooms_by_query = |rooms_val: &Value, q: &str| -> Value {
            let ql = q.to_lowercase();
            Value::Array(
                rooms_val
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter(|r| r["name"].as_str().unwrap_or("").to_lowercase().contains(&ql))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default(),
            )
        };
        let (inv_key, zero_clone_inv, jump_cache_key, reused_jump_packed, rooms_shown, rooms_arc, cached_groups_to, cached_jump, mut inv_id, mut shared_inv): (
            Option<InvariantKey>, bool, Option<JumpCacheKey>, Option<(crate::retained::Packed, u64)>,
            Value, Option<Arc<Value>>, Option<Value>, Option<Value>, u64, Option<Arc<InvValues>>,
        ) = {
        prof!("present.unified.inv");
        let inv_key = env.world_key.map(|wk| InvariantKey { world: wk.clone(), hub: hub.to_string() });
        let cached_inv_arc: Option<Arc<InvariantEntry>> = inv_key.as_ref().and_then(|ik| {
            env.cache.and_then(|cm| cm.lock().ok().and_then(|c| {
                c.invariant.as_ref().filter(|e| e.key == *ik).map(Arc::clone)
            }))
        });
        let zero_clone_inv = defer_snap && snap_key.is_some();
        let jump_cache_key = match (env.mirrors, env.reg_keep) {
            (Some(m), Some(_)) => Some(JumpCacheKey::of(st, far, m, hub)),
            _ => None,
        };
        let mut reused_jump_packed: Option<(crate::retained::Packed, u64)> = None;
        let (rooms_shown, rooms_arc, cached_groups_to, mut cached_jump, inv_id, shared_inv): (Value, Option<Arc<Value>>, Option<Value>, Option<Value>, u64, Option<Arc<InvValues>>) = match cached_inv_arc {
            Some(e) => {
                let jump_ok = now_s < e.jump_valid_until;
                let rooms_val = if !query.is_empty() {
                    filter_rooms_by_query(&e.values.rooms, &query)
                } else if zero_clone_inv {
                    Value::Null
                } else {
                    (*e.values.rooms).clone()
                };
                if zero_clone_inv && jump_ok {
                    (rooms_val, Some(Arc::clone(&e.values.rooms)), Some(Value::Null), Some(Value::Null), e.id, Some(Arc::clone(&e.values)))
                } else {
                    (
                        rooms_val,
                        Some(Arc::clone(&e.values.rooms)),
                        Some((*e.values.groups_to).clone()),
                        if jump_ok { Some(e.values.jump.get().into_owned()) } else { None },
                        if jump_ok { e.id } else { 0 },
                        if jump_ok { Some(Arc::clone(&e.values)) } else { None },
                    )
                }
            }
            None => {
                let rkey = RoomsCacheKey {
                    rooms_rev: st.rooms_rev,
                    far_revs: far.iter().map(|(m, f)| (m.clone(), f.rooms_rev)).collect(),
                    hub: hub.to_string(),
                };
                let rooms_arc = env.cache
                    .and_then(|cm| cm.lock().ok().and_then(|c| c.rooms.as_ref().filter(|(k, _, _)| *k == rkey).map(|(_, v, _)| Arc::clone(v))))
                    .unwrap_or_else(|| {
                        let v = Arc::new(Value::Array(rooms(st, far, un, hub)));
                        let w = crate::json_budget::weight(&v);
                        if let Some(cm) = env.cache {
                            if let Ok(mut c) = cm.lock() {
                                c.rooms = Some((rkey, Arc::clone(&v), w));
                            }
                        }
                        v
                    });
                let rooms_val = if !query.is_empty() {
                    filter_rooms_by_query(&rooms_arc, &query)
                } else if zero_clone_inv {
                    Value::Null
                } else {
                    (*rooms_arc).clone()
                };
                (rooms_val, Some(rooms_arc), None, None, 0, None)
            }
        };
        if cached_jump.is_none() {
            if let (Some(jk), Some(cm)) = (&jump_cache_key, env.cache) {
                if let Some((packed, vu)) = cm.lock().ok().and_then(|c| {
                    c.jump.as_ref().filter(|e| e.key == *jk && now_s < e.valid_until).map(|e| (e.packed.clone(), e.valid_until))
                }) {
                    cached_jump = Some(if zero_clone_inv { Value::Null } else { packed.get().into_owned() });
                    reused_jump_packed = Some((packed, vu));
                }
            }
        }
        (inv_key, zero_clone_inv, jump_cache_key, reused_jump_packed, rooms_shown, rooms_arc, cached_groups_to, cached_jump, inv_id, shared_inv)
        };
        let pages = {
            let mut pm = serde_json::Map::with_capacity(5);
            pm.insert("version".into(), json!(1));
            pm.insert("hub".into(), Value::String(hub.into()));
            pm.insert("projects".into(), projects_page);
            pm.insert("active".into(), Value::Null);
            pm.insert("legacy".into(), Value::Null);
            Value::Array(vec![Value::Object(pm)])
        };
        let mut shared_core: Option<Arc<CoreFields>> = None;
        let mut core_valid_until: Option<u64> = None;
        let mut inv_build: Option<DeferredInvBuild> = None;
        let mut sections_arcs: Option<Vec<Arc<Value>>> = None;
        let mut project_page_base: Option<(u64, Arc<Value>)> = None;
        let mut project_page_valid_until: Option<u64> = None;
        let mut out_project_page: Option<Arc<DeferredProjectPage>> = None;
        let mut shown = if let (Some(core), Some(cached_jump_val), Some(cached_groups_val)) = (&cached_core, cached_jump.as_ref(), cached_groups_to.as_ref()) {
            // Tier 2.5 HIT: reuse `sections`, `sideTabs`, `bots`, `machines`, `active`, `activeSettled`,
            // `legacy`, `conversationHistory`, and `olderProjects` directly from `Arc<CoreFields>`!
            let cf = &core.fields.fields;
            let get_c = |k: &str| -> Value {
                if defer_snap { Value::Null } else { cf.get(k).map(crate::retained::PackedRef::into_owned).unwrap_or(Value::Null) }
            };
            let bots_val = if !defer_snap || bot_page.is_object() {
                cf.get("bots").map(crate::retained::PackedRef::into_owned).unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            let mut sm = serde_json::Map::with_capacity(32);
            sm.insert("projects".into(), projects_val);
            sm.insert("sidebarPages".into(), pages);
            sm.insert("nativeSidebar".into(), json!(1));
            sm.insert("active".into(), get_c("active"));
            sm.insert("legacy".into(), get_c("legacy"));
            sm.insert("thread".into(), shown_thread);
            sm.insert("rooms".into(), rooms_shown);
            sm.insert("bots".into(), bots_val);
            sm.insert("theme".into(), Value::String(setting(st, "ui.theme").into()));
            sm.insert("notifySound".into(), Value::Bool(crate::push::sound_on(st.settings.get(crate::push::SOUND).map(String::as_str))));
        sm.insert("notifySoundVolume".into(), Value::from(crate::push::sound_volume(st.settings.get(crate::push::SOUND_VOLUME).map(String::as_str))));
            sm.insert("mouse".into(), json!({"2d":setting(st,"mouse.2d"),"3d":setting(st,"mouse.3d"),"invert":setting(st,"mouse.invert"),"panInvert":setting(st,crate::mouse::PAN_INVERT_KEY),"nav":setting(st,crate::mouse::NAV_KEY)}));
            sm.insert("browserStart".into(), Value::String(crate::settings::browser_start::url(setting(st, crate::settings::browser_start::KEY))));
            sm.insert("renaming".into(), renaming);
            sm.insert("deleting".into(), deleting);
            sm.insert("bot".into(), Value::Null);
            sm.insert("settings".into(), if super::settings::is_open(&session) { super::settings::view(st, &session, hub_info) } else { Value::Null });
            sm.insert("newRoom".into(), super::botforms::new_room(st, hub, &session).unwrap_or(Value::Null));
            sm.insert("newBot".into(), super::botforms::new_bot(st, &session).unwrap_or(Value::Null));
            sm.insert("projectHome".into(), Value::Null);
            sm.insert("settingsPages".into(), if defer_snap && snap_key.is_some() { Value::Null } else { palette_pages_cached() });
            sm.insert("focusEnabled".into(), Value::Bool(setting(st, crate::bots::focus::SETTING_ENABLED) == "on"));
            let no_provider = match env.models_val {
                Some(mv) => crate::settings::provider_notice::from_screen_value(mv, env.models_probed_here, setting(st, "accounts.inventory")),
                None => crate::settings::provider_notice::from_screen(hub_info["models"].as_str(), hub_info["modelsProbedHere"].as_bool(), setting(st, "accounts.inventory")),
            };
            if !no_provider.is_null() { sm.insert("noProvider".into(), no_provider); }
            if cf.contains_key("machines") { sm.insert("machines".into(), get_c("machines")); }
            sm.insert("sections".into(), get_c("sections"));
            sm.insert("sideTabs".into(), get_c("sideTabs"));
            sm.insert("jump".into(), cached_jump_val.clone());
            sm.insert("groupsTo".into(), cached_groups_val.clone());
            if let Some((base_id, base_pp, pp_vu)) = &core.project_page {
                project_page_base = Some((*base_id, Arc::clone(base_pp)));
                project_page_valid_until = Some(*pp_vu);
                let pp_arc = hydrate_project_page_cached(*base_id, base_pp, st, side_sel, hub_info, env.cache);
                if defer_snap {
                    sm.insert("projectPage".into(), Value::Null);
                    out_project_page = Some(pp_arc);
                } else {
                    sm.insert("projectPage".into(), pp_arc.materialize());
                }
            }
            if cf.contains_key("activeSettled") { sm.insert("activeSettled".into(), get_c("activeSettled")); }
            if cf.contains_key("conversationHistory") { sm.insert("conversationHistory".into(), get_c("conversationHistory")); }
            if cf.contains_key("olderProjects") { sm.insert("olderProjects".into(), get_c("olderProjects")); }
            shared_core = Some(Arc::clone(&core.fields));
            core_valid_until = Some(core.valid_until);
            Value::Object(sm)
        } else {
        let mut shown = {
            let mut sm = serde_json::Map::with_capacity(32);
            sm.insert("projects".into(), projects_val);
            sm.insert("sidebarPages".into(), pages);
            sm.insert("nativeSidebar".into(), json!(1));
            sm.insert("active".into(), Value::Array(vec![]));
            sm.insert("legacy".into(), Value::Array(vec![]));
            sm.insert("thread".into(), shown_thread);
            sm.insert("rooms".into(), rooms_shown);
            sm.insert("bots".into(), Value::Array({ prof!("present.unified.bots"); { let open=super::sections::opened(&session); bots(st, far, un, &super::sections::Ctx{ hub,now:opts.now,query:&query,open:&open,selected:side_sel }) } }));
            sm.insert("theme".into(), Value::String(setting(st, "ui.theme").into()));
            sm.insert("notifySound".into(), Value::Bool(crate::push::sound_on(st.settings.get(crate::push::SOUND).map(String::as_str))));
        sm.insert("notifySoundVolume".into(), Value::from(crate::push::sound_volume(st.settings.get(crate::push::SOUND_VOLUME).map(String::as_str))));
            sm.insert("mouse".into(), json!({"2d":setting(st,"mouse.2d"),"3d":setting(st,"mouse.3d"),"invert":setting(st,"mouse.invert"),"panInvert":setting(st,crate::mouse::PAN_INVERT_KEY),"nav":setting(st,crate::mouse::NAV_KEY)}));
            sm.insert("browserStart".into(), Value::String(crate::settings::browser_start::url(setting(st, crate::settings::browser_start::KEY))));
            sm.insert("renaming".into(), renaming);
            sm.insert("deleting".into(), deleting);
            sm.insert("bot".into(), Value::Null);
            sm.insert("settings".into(), if super::settings::is_open(&session) { super::settings::view(st, &session, hub_info) } else { Value::Null });
            sm.insert("newRoom".into(), super::botforms::new_room(st, hub, &session).unwrap_or(Value::Null));
            sm.insert("newBot".into(), super::botforms::new_bot(st, &session).unwrap_or(Value::Null));
            sm.insert("projectHome".into(), Value::Null);
            sm.insert("settingsPages".into(), if defer_snap && snap_key.is_some() { Value::Null } else { palette_pages_cached() }); // Ctrl+K finds a Settings page by its name or another one while Settings is shut
            sm.insert("focusEnabled".into(), Value::Bool(setting(st, crate::bots::focus::SETTING_ENABLED) == "on"));
            let no_provider = match env.models_val {
                Some(mv) => crate::settings::provider_notice::from_screen_value(mv, env.models_probed_here, setting(st, "accounts.inventory")),
                None => crate::settings::provider_notice::from_screen(hub_info["models"].as_str(), hub_info["modelsProbedHere"].as_bool(), setting(st, "accounts.inventory")),
            };
            if !no_provider.is_null() { sm.insert("noProvider".into(), no_provider); }
            if !far.is_empty() { sm.insert("machines".into(), machine_switch(far, un, &mpick)); }
            Value::Object(sm)
        };
        // the sections (docs/ALWAYS-ON.md section 8): Bub, Needs you, Pinned, Active, groups, Quiet; the project page; Ctrl+K's list
        { let mut owned_rows: Vec<super::merged::MergedProject<'_>> = Vec::new();
          let mut lazy_deferred: Option<(&super::merged::CachedMerged, Vec<Option<usize>>)> = None;
          let use_lazy = pre_merged.is_none() && mpick.is_empty() && env.cached_merged.is_some();
          if pre_merged.is_none() {
              prof!("present.unified.hydrate");
              if use_lazy {
                  let cm = env.cached_merged.unwrap();
                  let (r, d) = cm.hydrate_lazy_all(st, far);
                  owned_rows = r;
                  lazy_deferred = Some((cm, d));
              } else {
                  owned_rows = match env.cached_merged {
                      Some(cm) => cm.hydrate(st, far),
                      None => match (env.mirrors, env.reg_keep) {
                          (Some(m), Some(reg)) => merged_list_with_reg(st, far, m, reg),
                          _ => merged_here(st, far, un),
                      },
                  };
              }
          }
          let open=super::sections::opened(&session);
          let c=super::sections::Ctx{ hub,now:opts.now,query:&query,open:&open,selected:side_sel };
          let bub=shown["bots"].as_array().and_then(|b|b.iter().find(|r|r["uber"]==json!(true))).cloned().unwrap_or(Value::Null);
          let need_inv_store = cached_groups_to.is_none() || cached_jump.is_none() || reused_jump_packed.is_some();
          if !query.is_empty() {
              let ql = query.to_lowercase();
              if let Some(arr) = shown["bots"].as_array_mut() {
                  arr.retain(|r| !r["work"].is_null() || r["name"].as_str().unwrap_or("").to_lowercase().contains(&ql) || r["note"].as_str().unwrap_or("").to_lowercase().contains(&ql));
              }
          }
          let chats_key = if query.is_empty() && env.cache.is_some() {
              let sel_chat = if st.threads.get(side_sel).is_some_and(|t| t.project == crate::sidebar::CHATS) {
                  side_sel.to_string()
              } else {
                  String::new()
              };
              Some(ChatsCacheKey { chats_rev: st.chats_rev, hub: hub.to_string(), selected_chat: sel_chat, shut: open.contains("sec:chats.shut") })
          } else {
              None
          };
          let cached_chats_val: Option<Arc<Value>> = chats_key.as_ref().and_then(|ck| {
              env.cache.and_then(|cm| cm.lock().ok().and_then(|c| {
                  c.chats.as_ref().filter(|e| e.key == *ck && now_s < e.valid_until).map(|e| Arc::clone(&e.value))
              }))
          });
          let ppage_key = text(&session["drafts"], "@ppage");
          let page_req = (!ppage_key.is_empty()).then_some((ppage_key, open.contains("page-done")));
          let defer_jump = need_inv_store && zero_clone_inv && inv_key.is_some() && env.cache.is_some() && env.reg_keep.is_some() && cached_jump.is_none() && reused_jump_packed.is_none();
          let (built_sections_arcs, jump_out, groups_to_val, built_chats, built_page) = if let Some((cm, ref def)) = lazy_deferred {
              super::sections::build_and_jump_cached_with_page_lazy_far_deferred_arcs(
                  st,
                  far,
                  &mut owned_rows,
                  super::sections::LazySource { cm, deferred: def },
                  &bub,
                  &c,
                  cached_jump,
                  cached_groups_to,
                  cached_chats_val,
                  page_req,
                  defer_jump,
              )
          } else {
              let rows: &[super::merged::MergedProject<'_>] = pre_merged.unwrap_or(&owned_rows);
              super::sections::build_and_jump_cached_with_page_deferred_far_arcs(st, far, rows, &bub, &c, cached_jump, cached_groups_to, cached_chats_val, page_req, defer_jump)
          };
          let (jump_val_opt, jump_pending_opt) = match jump_out {
              super::sections::JumpOut::Ready(v) => (Some(v), None),
              super::sections::JumpOut::Pending(p) => (None, Some(p)),
          };
          let rows: &[super::merged::MergedProject<'_>] = pre_merged.unwrap_or(&owned_rows);
          if let (Some(ck), Some(bc), Some(cm)) = (chats_key, built_chats, env.cache) {
              let mut valid_until = u64::MAX;
              for cid in st.pebble.project_threads(crate::sidebar::CHATS).into_iter().flatten() {
                  if let Some(t) = st.threads.get(cid) {
                      valid_until = valid_until.min(ago_next_change(now_s, t.activity));
                  }
                  if let Some(&u) = st.snooze_until.get(cid) {
                      if u > now_s { valid_until = valid_until.min(u); }
                  }
              }
              if let Ok(mut guard) = cm.lock() {
                  guard.chats = Some(ChatsCacheEntry { key: ck, valid_until, value: bc });
              }
          }
          // (built whole above for Ctrl+K's list, which finds every machine's threads whatever is picked)
          // the sidebar's tabs (Focus, Projects, Crew) and their counts; Crew counts the bots that ask or failed
          let crew_asks=shown["bots"].as_array().map_or(0,|b|b.iter().filter(|r|matches!(r["mood"].as_str(),Some("wait"|"error"))).count() as u64);
          if mpick.is_empty() && defer_snap && snap_key.is_some() && env.cache.is_some() && env.reg_keep.is_some() {
              shown["sections"] = Value::Null;
              shown["sideTabs"] = super::sections::tabs_for_arcs(st, &built_sections_arcs, crew_asks);
              sections_arcs = Some(built_sections_arcs);
          } else {
              shown["sections"] = if mpick.is_empty() {
                  Value::Array(built_sections_arcs.into_iter().map(Arc::unwrap_or_clone).collect())
              } else {
                  super::sections::build_picked(st, rows, &bub, &c, &mpick)
              };
              shown["sideTabs"] = super::sections::tabs_for(st, &shown["sections"], crew_asks);
          }
          if !query.is_empty() {
              let n_crew = shown["bots"].as_array().map_or(0, |a| a.len()) + shown["rooms"].as_array().map_or(0, |a| a.len());
              let crew_weight = (16 + n_crew * 4).clamp(18, 34);
              if let Some(tabs) = shown["sideTabs"].as_array_mut() {
                  for t in tabs {
                      if t["id"] == "crew" { t["size"] = json!(crew_weight); }
                  }
              }
          }
          if need_inv_store {
              if let (Some(ik), Some(cm), Some(reg)) = (inv_key, env.cache, env.reg_keep) {
                  if zero_clone_inv {
                      // Zero-clone deferred path: move `jump` packing, `groupsTo` equality, `json_budget::weight`,
                      // and `RecentCache` updates off `state.read` into `finish_deferred_pack`.
                      let valid_until = match &reused_jump_packed {
                          Some((_, vu)) => *vu,
                          None => super::sections::jump_valid_until(rows, opts.now),
                      };
                      let rooms_shared = rooms_arc.unwrap_or_else(|| {
                          let raw = shown.as_object_mut().and_then(|sm| sm.get_mut("rooms")).map(|slot| std::mem::replace(slot, Value::Null)).unwrap_or(Value::Null);
                          Arc::new(raw)
                      });
                      let new_id = next_cache_id();
                      let jump_reused = reused_jump_packed.is_some();
                      inv_build = Some(DeferredInvBuild {
                          inv_id: new_id,
                          inv_key: ik,
                          jump_cache_key,
                          reused_jump_packed,
                          jump_val: if jump_reused { None } else { jump_val_opt },
                          jump_pending: if jump_reused { None } else { jump_pending_opt },
                          jump_valid_until: valid_until,
                          rooms_shared,
                          groups_to_val,
                          reg_keep: Arc::clone(reg),
                      });
                      inv_id = new_id;
                      shown["jump"] = Value::Null;
                      shown["groupsTo"] = Value::Null;
                  } else {
                      let jump_val = jump_val_opt.unwrap_or_else(|| jump_pending_opt.map(|p| p.into_value()).unwrap_or(Value::Null));
                      let mut jump_opt = Some(jump_val);
                      let (jump_packed, valid_until) = match reused_jump_packed {
                          Some((p, vu)) => (p, vu),
                          None => {
                              let vu = super::sections::jump_valid_until(rows, opts.now);
                              let p = crate::retained::Packed::from_hot(jump_opt.as_ref().unwrap().clone());
                              if let Some(jk) = jump_cache_key {
                                  if let Ok(mut guard) = cm.lock() {
                                      guard.jump = Some(JumpCacheEntry { key: jk, valid_until: vu, packed: p.clone(), pending: None });
                                  }
                              }
                              (p, vu)
                          }
                      };
                      let (prev_inv_vals, cached_rooms_bytes): (Option<Arc<InvValues>>, Option<(Arc<Value>, usize)>) = cm.lock().ok()
                          .map(|guard| (
                              guard.invariant.as_ref().map(|e| Arc::clone(&e.values)),
                              guard.rooms.as_ref().map(|(_, v, w)| (Arc::clone(v), *w)),
                          ))
                          .unwrap_or((None, None));
                      let prev_groups_to = prev_inv_vals.as_ref().map(|e| Arc::clone(&e.groups_to));
                      let new_id = next_cache_id();
                      let rooms_shared = rooms_arc.unwrap_or_else(|| Arc::new(Value::Array(vec![])));
                      let groups_shared = match prev_groups_to {
                          Some(prev) if crate::delta::value_eq_ordered(prev.as_ref(), &groups_to_val) => prev,
                          _ => Arc::new(groups_to_val.clone()),
                      };
                      let static_bytes = prev_inv_vals.as_ref()
                          .filter(|prev| Arc::ptr_eq(&prev.rooms, &rooms_shared) && Arc::ptr_eq(&prev.groups_to, &groups_shared))
                          .map(|prev| prev.static_bytes)
                          .unwrap_or_else(|| {
                              let rw = match cached_rooms_bytes.as_ref() {
                                  Some((rv, w)) if Arc::ptr_eq(rv, &rooms_shared) => *w,
                                  _ => crate::json_budget::weight(&rooms_shared),
                              };
                              rw + crate::json_budget::weight(&groups_shared)
                          });
                      let inv_vals = Arc::new(InvValues::new_with_bytes(rooms_shared, groups_shared, jump_packed, static_bytes));
                      let entry = Arc::new(InvariantEntry {
                          id: new_id,
                          key: ik,
                          values: Arc::clone(&inv_vals),
                          jump_valid_until: valid_until,
                          _reg_keep: Arc::clone(reg),
                      });
                      let _old_inv = cm.lock().ok().and_then(|mut guard| guard.invariant.replace(entry));
                      drop_arc_off_thread(_old_inv);
                      shared_inv = Some(inv_vals);
                      inv_id = new_id;
                      shown["jump"] = jump_opt.take().unwrap();
                      shown["groupsTo"] = groups_to_val;
                  }
              } else {
                  shown["jump"] = jump_val_opt.unwrap_or_else(|| jump_pending_opt.map(|p| p.into_value()).unwrap_or(Value::Null));
                  shown["groupsTo"] = groups_to_val;
              }
          } else {
              shown["jump"] = jump_val_opt.unwrap_or_else(|| jump_pending_opt.map(|p| p.into_value()).unwrap_or(Value::Null));
              shown["groupsTo"] = groups_to_val;
          }
          if let Some(page_out) = built_page {
            let base_id = page_out.base_id;
            let base_pp = page_out.value;
            project_page_valid_until = Some(page_out.valid_until);
            let pp_arc = hydrate_project_page_cached(base_id, &base_pp, st, side_sel, hub_info, env.cache);
            project_page_base = Some((base_id, base_pp));
            if defer_snap {
                shown["projectPage"] = Value::Null;
                out_project_page = Some(pp_arc);
            } else {
                shown["projectPage"] = pp_arc.materialize();
            }
          } }
        // the Active view: what needs the person first, then the recently settled folded under "Settled N" (a search shows them)
        let plan = plan_opt.as_ref().unwrap();
        if mode=="active" {
            prof!("present.unified.active");
            let open=flag(&session,"active-settled") || !query.is_empty();
            let keep=|title:&str,proj:&str| query.is_empty() || fuzzy_hit(title,&query) || fuzzy_hit(proj,&query);
            let (live,faded,mut faded_len)=if here_on { plan.active_keyed_opt(&keep, open) } else { (vec![],vec![],0) };
            let (mut lives,mut fadeds)=(vec![live],vec![faded]);
            for (m,_,fp) in fplans.iter().filter(|(m,_,_)|mpick.is_empty() || *m==mpick) {
                let (mut l,mut f,fc)=fp.active_keyed_opt(&keep, open);
                faded_len += fc;
                // a linked machine's thread names its machine, and the project it is shown in here
                for r in l.iter_mut().chain(f.iter_mut()).map(|x|&mut x.1) { r["machine"]=json!(m); r["mark"]=un.mark(m); let fid=text(r,"projectId").strip_prefix(&format!("{hub}|")).unwrap_or("").to_string(); if let Some(lp)=un.far.get(&fid).and_then(|l|st.projects.get(l).or_else(||far.iter().find_map(|(_,f)|f.projects.get(l))).map(|p|(l,p))) { r["projectId"]=json!(format!("{hub}|{}",lp.0)); r["project"]=json!(lp.1.title); } }
                lives.push(l);
                if open { fadeds.push(f); }
            }
            // every machine's rows in one order: what needs the person first, then the newest
            let live: Vec<Value>=sidebar::merge_ordered(lives,&|x|x.0).into_iter().map(|x|x.1).collect();
            let faded_rows: Vec<Value>=if open { sidebar::merge_ordered(fadeds,&|x|x.0).into_iter().map(|x|x.1).collect() } else { vec![] };
            shown["active"] = Value::Array(live);
            let mut as_map = serde_json::Map::with_capacity(3);
            as_map.insert("count".into(), json!(faded_len));
            as_map.insert("open".into(), Value::Bool(open));
            as_map.insert("rows".into(), Value::Array(faded_rows));
            shown["activeSettled"] = Value::Object(as_map);
        }
        // Conversation history: the Scratch chats. 0.14 stopped new ones and kept these; a search opens the group by itself, and the palette jumps to any of them
        { prof!("present.unified.legacy"); let open=flag(&session,"conversation-history") || !query.is_empty(); let (rows,history)=plan.legacy(open);
          // the group's row stays while any chat is in it, the open one too (it has its row under the group, never under a project)
          let live = if rows.is_empty() { 0 } else if history.is_empty() { rows.len() } else {
              let hist_ids: HashSet<&str> = history.iter().filter_map(|h| h["id"].as_str()).collect();
              rows.iter().filter(|r| r["id"].as_str().map_or(true, |id| !hist_ids.contains(id))).count()
          };
          let hist_len = history.len();
          shown["legacy"] = Value::Array(rows);
          if hist_len > 0 || live > 0 {
              let mut ch_map = serde_json::Map::with_capacity(4);
              ch_map.insert("count".into(), json!(hist_len + live));
              ch_map.insert("open".into(), Value::Bool(open));
              ch_map.insert("toggle".into(), Value::Bool(query.is_empty()));
              ch_map.insert("jump".into(), Value::Array(history));
              shown["conversationHistory"] = Value::Object(ch_map);
          } }
        // the Older group: a row that opens or shuts it (a search opens it by itself)
        let older=plan.older_count()+fplans.iter().map(|(_,_,fp)|fp.older_count()).sum::<usize>();
        if mode!="active" && query.is_empty() && older>0 { shown["olderProjects"]=json!({"count":older,"open":flag(&session,"old-projects")}); }
        shown
        };
        let ns_local = cached_ns_local.unwrap_or_else(|| ns.local());
        let mut snap_id = 0u64;
        let mut out_snap: Option<Arc<SnapFields>> = None;
        let mut deferred_pack: Option<DeferredSidebarPack> = None;
        let mut bots_in_body = false;
        if let (Some(sk), Some(cm), Some(reg)) = (snap_key, env.cache, env.reg_keep) {
            let new_snap_id = next_cache_id();
            let valid_until = {
                prof!("present.unified.valid_until");
                // When `project_page_valid_until` was already computed in `page_with_inner` (or restored from `SidebarCore`),
                // skip re-walking `projectPage.sections[*].rows[*]` in `cap_rendered_ago`.
                let pp_val = if project_page_valid_until.is_some() {
                    None
                } else {
                    project_page_base.as_ref().map(|(_, v)| v.as_ref())
                };
                let sec_ref = sections_arcs.as_deref().map(SectionsRef::Arcs).or_else(|| shown.get("sections").map(SectionsRef::Val));
                let mut vu = if let Some(mut vu) = core_valid_until {
                    // Core valid_until already checked all 8k threads + sections + bots + legacy; only cap against `projects`.
                    cap_rendered_ago(Some(&shown), sec_ref, pp_val, st, far, hub, now_s, &mut vu);
                    vu
                } else {
                    sidebar_valid_until(st, far, un, &shown, sec_ref, pp_val, hub, now_s)
                };
                if let Some(pp_vu) = project_page_valid_until {
                    if pp_vu < vu { vu = pp_vu; }
                }
                if let Some(pvu) = projects_valid_until {
                    if pvu < vu { vu = pvu; }
                }
                vu
            };
            let has_shared_inv = shared_inv.is_some() || inv_build.is_some();
            // Extract core/snap maps out of `shown` (replacing with `Value::Null` when `defer_snap`),
            // then defer `CoreFields`/`SnapFields` packing + cache insertion off `state.read` when
            // `env.defer_post_state` is true.
            let mut core_build: Option<(SidebarCoreKey, serde_json::Map<String, Value>)> = None;
            if shared_core.is_none() {
                if let Some(ck) = core_key {
                    let mut core_map = serde_json::Map::with_capacity(CORE_SHOWN_KEYS.len());
                    if defer_snap {
                        if let Some(sm) = shown.as_object_mut() {
                            for &k in CORE_SHOWN_KEYS {
                                if k == "sections" && sections_arcs.is_some() {
                                    continue;
                                }
                                if let Some(slot) = sm.get_mut(k) {
                                    let val = std::mem::replace(slot, Value::Null);
                                    core_map.insert(k.to_string(), val);
                                }
                            }
                            if bot_page.is_object() {
                                if let (Some(slot), Some(bv)) = (sm.get_mut("bots"), core_map.get("bots")) {
                                    *slot = bv.clone();
                                    bots_in_body = true;
                                }
                            }
                        }
                    } else if let Some(sm) = shown.as_object() {
                        for &k in CORE_SHOWN_KEYS {
                            if let Some(v) = sm.get(k) {
                                core_map.insert(k.to_string(), v.clone());
                            }
                        }
                    }
                    core_build = Some((ck, core_map));
                }
            } else if defer_snap && bot_page.is_object() {
                bots_in_body = true;
            }
            let has_core_entries = shared_core.is_some() || core_build.is_some();
            let mut fields = serde_json::Map::with_capacity(if has_core_entries { 4 } else { SNAP_SHOWN_KEYS.len() });
            if defer_snap {
                if let Some(sm) = shown.as_object_mut() {
                    for &k in SNAP_SHOWN_KEYS {
                        if has_shared_inv && INV_SHOWN_KEYS.contains(&k) && !(k == "rooms" && !query.is_empty()) {
                            continue;
                        }
                        if has_core_entries && CORE_SHOWN_KEYS.contains(&k) {
                            continue;
                        }
                        if (reused_projects_packed.is_some() || projects_pending.is_some()) && k == "projects" {
                            continue;
                        }
                        if k == "sections" && sections_arcs.is_some() {
                            continue;
                        }
                        if let Some(slot) = sm.get_mut(k) {
                            let val = std::mem::replace(slot, Value::Null);
                            fields.insert(k.to_string(), val);
                        }
                    }
                    if !has_core_entries && bot_page.is_object() {
                        if let (Some(slot), Some(bv)) = (sm.get_mut("bots"), fields.get("bots")) {
                            *slot = bv.clone();
                            bots_in_body = true;
                        }
                    }
                }
            } else if let Some(sm) = shown.as_object() {
                for &k in SNAP_SHOWN_KEYS {
                    if has_shared_inv && INV_SHOWN_KEYS.contains(&k) && !(k == "rooms" && !query.is_empty()) {
                        continue;
                    }
                    if has_core_entries && CORE_SHOWN_KEYS.contains(&k) {
                        continue;
                    }
                    if (reused_projects_packed.is_some() || projects_pending.is_some()) && k == "projects" {
                        continue;
                    }
                    if let Some(v) = sm.get(k) {
                        fields.insert(k.to_string(), v.clone());
                    }
                }
            }
            let plan = DeferredSidebarPack {
                new_snap_id,
                inv_id,
                valid_from: now_s,
                valid_until,
                view_id: cur_view_id.to_string(),
                snap_key: sk,
                inv_build,
                core_build,
                sections_arcs,
                shared_core,
                shared_inv,
                fields,
                reused_projects_packed,
                projects_pending,
                project_page_base,
                project_page_valid_until,
                ns_local: ns_local.clone(),
                reg_keep: Arc::clone(reg),
                defer_snap,
            };
            if env.defer_post_state {
                deferred_pack = Some(plan);
            } else {
                out_snap = finish_deferred_pack(cm, plan);
            }
            snap_id = new_snap_id;
        }
        (shown, ns_local, out_snap, deferred_pack, bots_in_body, snap_id, inv_id, out_project_page)
    };
    // the query in force, said back once the box has been used (the client takes it when it is not what it sent: Enter clears it)
    if session["drafts"].as_object().map_or(false,|d|d.contains_key("@f.pq")) { shown["search"]=json!({"query":query,"hint":"Search\u{2026}"}); }
    if !text(&session["drafts"], "@proj.open").is_empty() { let f=picker::folders(&session["drafts"],&crate::plat::dirs::home_or_empty(),&st.projects.iter().filter(|(_,p)|!p.removed).map(|(id,p)|(p.root.as_str(),id.as_str())).collect::<Vec<_>>()); if !f.is_null() { shown["folders"]=f; } } // (present only while the picker is open)
    let mut out_usage: Option<(u64, Arc<Value>)> = None;
    if !thread.is_empty() {
        let (usage_id, usage_arc, tok_chip_val) = { prof!("present.unified.usage"); super::keys::usage_and_chip_arc(tst, thread, now_s) };
        if defer_snap {
            shown["usage"] = Value::Null;
            out_usage = Some((usage_id, usage_arc));
        } else {
            shown["usage"] = (*usage_arc).clone();
        }
        shown["tokChip"] = json!(tok_chip_val);
        // infinite context: the thread's memory progress (bots/recall/progress.rs, put in by the session), the chip's bar and words instead of the session's context
        if p["memory"].is_object() { shown["memory"]=p["memory"].clone(); } } // the Context panel (present/tokstats.rs `usage`) and its chip
    if bot_page.is_object() {
        let id=text(&p["target"],"id"); let key=format!("{hub}|{id}");
        let mut b=bot_page.clone();
        if text(&b,"tab")=="routines" { b["routine"]=super::botforms::routine_form(&session); }
        if let Some(rows)=shown["bots"].as_array_mut() { if let Some(row)=rows.iter_mut().find(|r|r["id"]==json!(key)) {
            row["sel"]=json!(true); b["mood"]=row["mood"].clone(); b["note"]=row["note"].clone(); b["cat"]=row["cat"].clone();
        } }
        let conflict_uid = st.settings.get("uber.uid").filter(|u| !u.is_empty()).map(String::as_str).unwrap_or(&id);
        let cards = super::fleet::mem_conflict::conflict_cards_of(st, conflict_uid, |mid| {
            if mid == "local" { return crate::plat::hub::hostname(); }
            mid.to_string()
        });
        if !cards.is_empty() {
            b["memoryConflicts"] = json!(cards);
            b["memoryConflictUid"] = json!(conflict_uid);
        }
        shown["bot"]=b;
    }
    if room_page.is_object() { shown["bot"]=room_page.clone();
        if room_page["kind"]=="room" {
            let room=text(&p["target"],"id");
            let ids=crate::session::composer::att_paths(text(&session["drafts"],&format!("@att:room:{room}")));
            shown["bot"]["attaching"]=Value::Array(ids.iter().map(|id|super::thread::chip(id)).collect());
            shown["bot"]["uploading"]=json!(text(&session["drafts"],&format!("@att.up:room:{room}")));
        }
        // a room's or a linked machine's bot page has no thread: the rail's entries that need one fold (present/rail.rs), for every client alike
        if matches!(room_page["kind"].as_str(), Some("room" | "remote")) { let term=super::rail::terminal(hub_info,&format!("room:{}",text(&room_page,"id")));
            if let Some(rail)=shown.pointer_mut("/thread/viewer/rail") { super::rail::room(rail,room_page["swarm"].is_object(),&term); } }
        // a swarm's page: its add-member picker (present/swarmform.rs), from the composer's model lists
        if room_page["swarm"].is_object() {
            let mut peer_models = None;
            let models_text = models_text_for(text(&p["target"], "id"), hub_info, env.mirrors, &mut peer_models);
            let agents = super::keys::picker_agents_of_arc(models_text).2;
            if let Some(a)=super::swarmform::add_block(&session,&room_page["swarm"],agents.as_ref()) { shown["bot"]["swarm"]["add"]=a; }
        } }
    // New swarm, opened from a project's menu
    if !text(&session["drafts"], "@snew").is_empty() {
        let mut peer_models = None;
        let models_text = models_text_for(text(&session["drafts"], "@snew"), hub_info, env.mirrors, &mut peer_models);
        let agents = super::keys::picker_agents_of_arc(models_text).2;
        // a member may be put on a linked machine: each, and whether it answers
        let linked: Vec<Value>=env.mirrors.map(|m| m.names().into_iter().map(|(l,n)| { let away=m.away_since(&l).is_some(); json!({"link":l,"name":if n.is_empty() { l.clone() } else { n },"state":if away { "offline" } else { "live" }}) }).collect()).unwrap_or_default();
        if let Some(f)=super::swarmform::new_swarm(st,&session,agents.as_ref(),&linked) { shown["newSwarm"]=f; }
    }
    if super::onboard::due(st, &session) {
        if let Some(t)=super::onboard::view(st,&session,hub_info,&super::onboard::Client::of(p),&super::onboard::home_dir()) { shown["tour"]=t; }
    }
    { let r=super::onboard::resume(st,&session); if !r.is_null() { shown["setup"]=r; } }
    // a 0.14 home coming across: over everything, setup included (import014)
    if let Some(v) = env.import_v014(p) {
        let mi = json!({"import.v014": v.to_string()});
        if let Some(m)=super::onboard::import_overlay(st,&session,&mi) { shown["migrate"]=m; }
    }
    let window = if thread.is_empty() {
        json!({"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0})
    } else if env.defer_post_state {
        Value::Null
    } else {
        p["window"].clone()
    };
    let mut out = serde_json::Map::with_capacity(9);
    out.insert("remoteReady".into(), Value::Bool(true));
    if p["noOverlay"] != json!(true) {
        if env.defer_post_state {
            out.insert("overlay".into(), Value::Null);
        } else {
            let mut overlay = shown.clone();
            for project in overlay["projects"].as_array_mut().unwrap() { project.as_object_mut().unwrap().remove("machine"); }
            let mut ov = serde_json::Map::with_capacity(3);
            ov.insert("j".into(), overlay);
            ov.insert("key".into(), Value::String(hub.into()));
            ov.insert("name".into(), Value::String(hub.split(':').next().unwrap_or("").into()));
            out.insert("overlay".into(), Value::Object(ov));
        }
    }
    out.insert("shown".into(), shown);
    out.insert("session".into(), session);
    out.insert("cmds".into(), Value::Array(cmds));
    out.insert("window".into(), window);
    out.insert("local".into(), ns_local);
    if env.emit_cache_tags {
        if snap_id != 0 && !bot_page.is_object() { out.insert("_snapId".into(), json!(snap_id)); }
        if inv_id != 0 && query.is_empty() { out.insert("_invId".into(), json!(inv_id)); }
    }
    Some((crate::presenter::Presented {
        value: Value::Object(out),
        snap: out_snap,
        snap_bots_in_body,
        picker_agents: out_picker_agents,
        thread_entries: out_thread_entries,
        viewer_mech: out_viewer_mech,
        project_page: out_project_page,
        usage: out_usage,
    }, deferred_pack))
}

/// Complete JSON cloning (`overlay` and `window`) that does not require `&State` after `state.read` has been released.
fn finish_post_state(val: &mut Value, params: &Value) {
    let Some(out) = val.as_object_mut() else { return };
    if out.get("remoteReady") != Some(&Value::Bool(true)) { return }
    if out.get("window").is_some_and(Value::is_null) {
        out.insert("window".into(), params["window"].clone());
    }
    if out.get("overlay").is_some_and(Value::is_null) {
        if let Some(shown) = out.get("shown") {
            let hub = text(params, "hub");
            let mut overlay = shown.clone();
            if let Some(projs) = overlay["projects"].as_array_mut() {
                for project in projs {
                    if let Some(o) = project.as_object_mut() { o.remove("machine"); }
                }
            }
            let mut ov = serde_json::Map::with_capacity(3);
            ov.insert("j".into(), overlay);
            ov.insert("key".into(), Value::String(hub.into()));
            ov.insert("name".into(), Value::String(hub.split(':').next().unwrap_or("").into()));
            out.insert("overlay".into(), Value::Object(ov));
        }
    }
}

/// The page of what the person just made with New bot or New room (`@go.bot` / `@go.room`: its name, set when the hub accepted it, session/pages.rs):
/// the bot of that name, or the newest room of that name. The mark is taken either way; None when there is none or nothing of that name is known yet.
pub(crate) fn go_made(st:&State,session:&mut Value)->Option<Value> {
    let take=|session:&mut Value,k:&str|->String { let v=session["drafts"][k].as_str().unwrap_or("").to_string(); if !v.is_empty() { session["drafts"][k]=json!(""); } v };
    let bot=take(session,"@go.bot"); let room=take(session,"@go.room"); let roomid=take(session,"@go.roomid");
    if !roomid.is_empty() && st.rooms_nav.contains_key(&roomid) { return Some(json!({"kind":"room","id":roomid})) }
    if !bot.is_empty() { if let Some((id,_))=st.bots_nav.iter().find(|(_,b)|b.name==bot) { return Some(json!({"kind":"bot","id":id})) } }
    if !room.is_empty() {
        let seq=|id:&str|->(u64,u64) { let mut it=id.trim_start_matches(|c:char|c.is_ascii_alphabetic()).splitn(2,'-'); (it.next().and_then(|n|n.parse().ok()).unwrap_or(0),it.next().and_then(|n|n.parse().ok()).unwrap_or(0)) };
        if let Some((id,_))=st.rooms_nav.iter().filter(|(id,r)|r.name==room&&!r.ephemeral&&!id.starts_with("dm:")).max_by_key(|(id,_)|seq(id)) { return Some(json!({"kind":"room","id":id})) }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn other_targets_and_unported_actions_are_unclaimed() {
        let s=State::new();
        for kind in ["thread","settings","bot","room","project"] {
            assert!(recent(&s,&json!({"target":{"kind":kind,"id":"t"},"nativeSidebar":1})).is_none());
        }
        assert!(recent(&s,&json!({"target":{"kind":"recent","id":""}})).is_none());
        assert!(recent(&s,&json!({"target":{"kind":"recent","id":""},"nativeSidebar":1,"action":"send"})).is_none());
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;
    fn params() -> Value { json!({"target":{"kind":"recent","id":""},"nativeSidebar":1,"nativeKey":"00112233445566778899aabbccddeeff",
        "hub":"h","generation":"g","epoch":"e","viewId":"v","revision":1,"now":1_000_000,"session":{"rid":1,"open":{},"drafts":{}}}) }
    fn event(st: &mut State,e: Value) { assert!(st.apply(&e)); }
    /// A picked machine that has gone off and left the live rows stays the choice, as one to wait for, and the line says it is away.
    #[test] fn the_switcher_lists_this_machine_then_the_others_by_label() {
        let st=State::new(); let names=["acmeworks-win01","alex-cloud-hub-2","bot-home","alex-cloud-hub"];
        let far: Vec<(String,&State)>=names.iter().map(|n|(n.to_string(),&st)).collect();
        let labels=crate::machine_label::labels(names.into_iter().chain(["desktop","acmeworks-desk-2nd"]));
        let marks: HashMap<String,Value>=labels.iter().map(|(n,l)|(n.clone(),json!({"name":n,"short":l,"away":n=="acmeworks-win01"}))).collect();
        let none=HashMap::new(); let rows=HashMap::new();
        let v=machine_switch(&far,&Unified{ far:&none, marks:&marks, here:"desktop", rows:&rows },"alex-cloud-hub");
        let of=|k: &str| v.as_array().unwrap().iter().map(|m|text(m,k).to_string()).collect::<Vec<_>>();
        assert_eq!(of("label"),["All","desktop","bot-home","cloud-hub","cloud-hub-2","win01"]);
        assert_eq!(of("value"),["","@here","bot-home","alex-cloud-hub","alex-cloud-hub-2","acmeworks-win01"],"a press sends the machine's name");
        assert_eq!(v[3]["on"],true); assert_eq!(v[5]["away"],true);
    }
    /// One repository on two machines is one sidebar project: the linked machine's threads sit in this hub's project, each row names its
    /// machine; a linked project of another repository keeps its own row; the Active view names this hub's project for both.
    /// A KiCad file clicked in a message opens inside Backplane: the target moves to its project's thread with the Schematic tab on that file,
    /// and its watch is sent; in the thread on show it stays there; nothing goes to the system's app (`file.open`).
    #[test] fn mirrored_file_links_never_open_a_local_file() {
        let mut peer = State::new();
        peer.lean = true;
        event(&mut peer, json!({"$":"ProjectCreated","id":"peer~p1","title":"Amp","root":"C:/Work/Amp","at":1}));
        event(&mut peer, json!({"$":"ThreadCreated","id":"peer~t1","project":"peer~p1","title":"A","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
        let local = State::new();
        let far = [("desktop".into(), &peer)];
        let mut q = params();
        q["target"] = json!({"kind":"thread","id":"peer~t1"});
        q["session"] = json!({"open":{},"drafts":{}});
        for href in [r"C:\Work\Amp\main.kicad_pcb", "file:///C:/Work/Amp/main.kicad_pcb", "backplane://file/peer~t1/main.kicad_pcb"] {
            let LinkFile::Open { thread, session, cmds, .. } = link_file_of(&local, &far, &q, href) else { panic!("{href}") };
            assert_eq!(thread, "peer~t1");
            assert_eq!(session["drafts"]["@view:peer~t1"], "board");
            assert!(cmds.iter().any(|c| serde_json::from_str::<Value>(text(c,"text")).is_ok_and(|v| v["m"]=="kicad.watch" && v["p"]["on"]=="peer")));
        }
        for href in ["/etc/hostname", "../escape.png", "file://server/a", "backplane://file/peer~t1/%2e%2e/x"] {
            assert!(matches!(link_file_of(&local,&far,&q,href), LinkFile::Note(_)), "{href}");
        }
    }
    #[test] fn a_kicad_file_link_opens_its_projects_thread_on_the_viewer_tab() {
        // the folder by its real path: the file a link names is opened by its real path (macOS: /private/var; Windows: RUNNER~1 is runneradmin)
        let d=crate::plat::tmp::canonical("filelink"); use crate::plat::tmp::sl;
        std::fs::create_dir_all(d.join("amp/boards/main")).unwrap(); std::fs::create_dir_all(d.join("other")).unwrap();
        std::fs::write(d.join("amp/boards/main/main.kicad_sch"),"(kicad_sch)").unwrap(); std::fs::write(d.join("amp/boards/main/main.kicad_pcb"),"(kicad_pcb)").unwrap();
        let (amp,other)=(d.join("amp").to_string_lossy().to_string(),d.join("other").to_string_lossy().to_string());
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"pa","title":"Amp","root":amp,"at":1}),json!({"$":"ProjectCreated","id":"po","title":"Other","root":other,"at":1}),
                  json!({"$":"ThreadCreated","id":"ta","project":"pa","title":"A","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":5}),
                  json!({"$":"ThreadCreated","id":"to","project":"po","title":"O","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":6})] { event(&mut st,e); }
        let map=HashMap::new(); let marks=HashMap::new(); let un=Unified{ far:&map, marks:&marks, here:"desk", rows:&HashMap::new() };
        let click=|on: &str,href: &str| { let mut q=params(); q["target"]=json!({"kind":"thread","id":on}); q["window"]=json!({"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}); q["action"]=json!("link-file"); q["value"]=json!(href); recent_unified(&st,&[],&un,&q).unwrap() };
        let sends=|v: &Value| v["cmds"].as_array().into_iter().flatten().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).collect::<Vec<_>>();
        // from another project's thread: the target moves to Amp's thread, the Schematic tab on that file
        let sch=format!("file://{amp}/boards/main/main.kicad_sch");
        let v=click("to",&sch);
        assert_eq!(v["nextTarget"],json!({"kind":"thread","id":"ta"}),"{v}");
        let dr=&v["session"]["drafts"];
        assert_eq!((dr["@view:ta"].as_str(),dr["@view.file:ta"].as_str().map(sl)),(Some("schematic"),Some(sl(format!("{amp}/boards/main/main.kicad_sch")))));
        assert_eq!(v["session"]["open"]["project-closed:pa"],false,"its project unfolded");
        let w=sends(&v); assert!(w.iter().any(|c|c["m"]=="kicad.watch" && c["p"]["kind"]=="schematic"),"{w:?}"); assert!(!w.iter().any(|c|c["m"]=="file.open"),"never the system's app");
        // in the thread on show (a path from its folder): no move, the Board tab on the board
        let mut q=params(); q["target"]=json!({"kind":"thread","id":"ta"});
        let LinkFile::Open { thread, shown, session, cmds }=link_file_of(&st,&[],&q,"boards/main/main.kicad_pcb") else { panic!("opens") };
        assert_eq!((thread.as_str(),shown.as_str(),session["drafts"]["@view:ta"].as_str()),("ta","ta",Some("board")));
        assert!(sends(&json!({"cmds":cmds})).iter().any(|c|c["m"]=="kicad.watch" && c["p"]["kind"]=="board"));
        // a file the viewer does not draw, in no project: the system's, as a click on a path always did
        assert!(matches!(link_file_of(&st,&[],&q,"/etc/hostname"),LinkFile::Os(p) if p=="/etc/hostname"));
        // a backplane://file link is the same as its path
        let mut q=params(); q["target"]=json!({"kind":"thread","id":"to"}); q["action"]=json!("link-open"); q["value"]=json!("backplane://file/pa/boards/main/main.kicad_pcb");
        let v=recent_unified(&st,&[],&un,&q).unwrap(); assert_eq!(v["nextTarget"]["id"],"ta"); assert_eq!(v["session"]["drafts"]["@view:ta"],"board");
        // from a bot screen (even when session["sel"] previously held "ta"): clicking an absolute project file switches target to the owning thread
        event(&mut st,json!({"$":"ThreadCreated","id":"tb","project":"","title":"Bub","env":"local","branch":"","worktree":"/home/user/.backplane/bots/b1","provider":"claude","model":"","at":7}));
        event(&mut st,json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tb","look":0,"persona":"","at":8}));
        let mut q=params();
        q["target"]=json!({"kind":"bot","id":"b1"});
        q["botPage"]=json!({"chat":"tb"});
        q["session"]=json!({"sel":"ta","open":{},"drafts":{}});
        q["action"]=json!("link-file");
        q["value"]=json!(format!("file://{amp}/boards/main/main.kicad_pcb"));
        let v=recent_unified(&st,&[],&un,&q).unwrap();
        assert_eq!(v["nextTarget"],json!({"kind":"thread","id":"ta"}),"{v}");
        assert_eq!(v["session"]["drafts"]["@view:ta"],"board");
        // relative path from a bot screen does not resolve against stale session["sel"]
        let mut q_rel=params();
        q_rel["target"]=json!({"kind":"bot","id":"b1"});
        q_rel["botPage"]=json!({"chat":"tb"});
        q_rel["session"]=json!({"sel":"ta","open":{},"drafts":{}});
        assert!(matches!(link_file_of(&st,&[],&q_rel,"boards/main/main.kicad_pcb"),LinkFile::Note("That link does not open here.")));
        let _=std::fs::remove_dir_all(&d);
    }
    /// A press names the thread its button was drawn for (`of`). Pressed on A and read once the view is on B, it changes nothing in either and
    /// says so; A's own is done, and a window that names none is served as before.
    #[test] fn a_press_for_another_thread_changes_nothing_and_says_so() {
        const SAID: &str="Nothing was changed: that button was for a thread that is no longer open here. Open it and press again."; // i18n-ok: test
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"p1","title":"Motor","root":"/m","at":1}),json!({"$":"ThreadCreated","id":"ta","project":"p1","title":"A","provider":"claude","at":2}),
            json!({"$":"ThreadCreated","id":"tb","project":"p1","title":"B","provider":"claude","at":2}),json!({"$":"ThreadCreated","id":"tc","project":"p1","title":"Bub","provider":"claude","at":2}),
            json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tc","look":0,"persona":"","at":8})] { event(&mut st,e); }
        let window=json!({"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","newer":"","remaining":0});
        // B stands on its Diff with its own Revert question open: "confirm" would put B's files back
        let press=|on: &str,of: &str,action: &str,value: &str| {
            let mut q=params(); q["target"]=json!({"kind":"thread","id":on}); q["window"]=window.clone(); q["page"]=json!({"thread":if on=="b1" {"tc"} else {on},"rows":[]}); q["action"]=json!(action); q["value"]=json!(value);
            q["session"]=json!({"rid":7,"sel":on,"panel":true,"open":{},"drafts":{"@revert":on,"@hunk":json!({"thread":on,"action":"discard","file":"f","hunk":"h"}).to_string()},"info":{format!("view.kind:{on}"):"diff"}});
            if on=="b1" { q["target"]=json!({"kind":"bot","id":"b1"}); q["botPage"]=json!({"kind":"bot","id":"b1","name":"Bub","tab":"chat","tabs":[],"subtabs":[],"chat":"tc"}); }
            if !of.is_empty() { q["of"]=json!(of); }
            recent(&st,&q).unwrap_or_else(||panic!("{action} on {on} for {of:?}: the view was refused"))
        };
        let changes=["git.act","git.revert","git.hunk","review.code","thread.budget","thread.quota","thread.modes","thread.effort"];
        let asked=|v: &Value| v["cmds"].as_array().into_iter().flatten().filter_map(|c|serde_json::from_str::<Value>(c["text"].as_str()?).ok())
            .filter(|r|r["m"].as_str().is_some_and(|m|changes.contains(&m))).map(|r|(text(&r,"m").to_string(),text(&r["p"],"thread").to_string())).collect::<Vec<_>>();
        let said=|v: &Value| v["cmds"].as_array().into_iter().flatten().filter(|c|c["type"]=="say").map(|c|text(c,"text").to_string()).collect::<Vec<_>>();
        let hunk=json!({"action":"stage","file":"f","hunk":"h"}).to_string(); let note=json!({"op":"send"}).to_string();
        for (action,value,method) in [("revert","confirm","git.revert"),("git","commit_push","git.act"),("hunk",hunk.as_str(),"git.hunk"),("hunk-yes","","git.hunk"),("dc",note.as_str(),"review.code"),
            ("budget-raise","5","thread.budget"),("quota-stop","","thread.quota"),("model","opus","thread.modes"),("effort","high","thread.effort")] {
            let v=press("tb","ta",action,value);
            assert_eq!(asked(&v),vec![],"{action} for A reached B"); assert_eq!(said(&v),[SAID],"{action}");
            assert_eq!(v["session"]["drafts"]["@revert"],"tb","{action}: B's own question stays"); assert_eq!(v["shown"]["thread"]["id"],"h|tb","{action}: B stays on show");
            for of in ["tb",""] { let v=press("tb",of,action,value); assert_eq!(asked(&v),[(method.to_string(),"tb".to_string())],"{action} for {of:?}"); assert!(said(&v).is_empty(),"{action}"); }
        }
        assert_eq!(said(&press("b1","tb","git","commit_push")),[SAID],"a bot's page is its chat thread");
        assert_eq!(said(&press("tb","gone","git","commit_push")),[SAID],"a thread nobody knows");
        // a press on what the person sees goes through: named by the id the picture itself gives its thread, as the window does (whose.rs)
        let mut away=State::new(); away.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"lap~p","title":"Far","root":"/f","at":1}),json!({"$":"ThreadCreated","id":"lap~tf","project":"lap~p","title":"F","provider":"claude","at":2}),
            json!({"$":"ThreadCreated","id":"lap~tm","project":"","title":"Moved","provider":"claude","at":2})] { event(&mut away,e); }
        event(&mut st,json!({"$":"ThreadCreated","id":"tm","project":"","title":"Moved","provider":"claude","at":2}));
        event(&mut st,json!({"$":"SettingSet","key":"home.at","value":json!({"link":"lap"}).to_string(),"at":3}));
        let far=[("lap".to_string(),&away)];
        for (what,target,sub,is) in [("a thread",json!({"kind":"thread","id":"ta"}),"","ta"),("a subagent's view over it",json!({"kind":"thread","id":"ta"}),"call1","ta"),
            ("a bot's page",json!({"kind":"bot","id":"b1"}),"","tc"),("another machine's",json!({"kind":"thread","id":"lap~tf"}),"","lap~tf"),("one whose home moved",json!({"kind":"thread","id":"lap~tm"}),"","lap~tm")] {
            let mut q=params(); q["target"]=target; q["window"]=window.clone(); q["page"]=json!({"thread":is,"rows":[]}); q["session"]["sub"]=json!(sub);
            if is=="tc" { q["botPage"]=json!({"kind":"bot","id":"b1","name":"Bub","tab":"chat","tabs":[],"subtabs":[],"chat":"tc"}); }
            let v=recent_far(&st,&far,&q).unwrap_or_else(||panic!("{what} is not drawn")); let seen=text(&v["shown"]["thread"],"id").rsplit('|').next().unwrap().to_string(); assert_eq!(seen,is,"{what}");
            q["action"]=json!("git"); q["value"]=json!("commit_push");
            q["of"]=json!(seen); let v=recent_far(&st,&far,&q).unwrap(); assert_eq!((asked(&v),said(&v).len()),(vec![("git.act".to_string(),is.to_string())],0),"{what}");
            // the hub sends a window that still asks for "tm" to "lap~tm" before anything is drawn (session/mod.rs follow_home): a press made on the picture
            // from before the move, read there, still names "tm"
            if is=="lap~tm" { q["of"]=json!("tm"); let v=recent_far(&st,&far,&q).unwrap(); assert_eq!((asked(&v),said(&v)),(vec![],vec![SAID.to_string()]),"{what}, named by its id from before"); }
        }
    }
    /// A swarm (docs/SWARM.md): its project's row lists it and leaves its members out; New swarm opens from the project and starts `swarm.create`;
    /// on its page the controls, the add picker and a member's remove are `swarm.act`.
    #[test] fn a_swarm_is_a_project_row_a_form_and_a_page_whose_controls_are_swarm_act() {
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"p1","title":"Motor","root":"/m","at":1}),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"opus","at":2}), json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"codex","at":2}), json!({"$":"ThreadCreated","id":"t3","project":"p1","title":"Mine","at":2}),
            json!({"$":"RoomSet","id":"s1","name":"debounce","members":"thread:t1\nthread:t2","kind":"swarm","project":"p1","state":"","at":3})] { event(&mut st,e); }
        let v=recent(&st,&params()).unwrap(); let pr=&v["shown"]["projects"][0];
        assert_eq!(pr["swarms"][0]["nav"],"@room:s1"); assert_eq!(pr["swarms"][0]["members"],2);
        let ids: Vec<&str>=pr["threads"].as_array().unwrap().iter().map(|r|r["id"].as_str().unwrap()).collect(); assert_eq!(ids,["h|t3"],"the members are the swarm's");
        // New swarm from the project's menu
        let mut p=params(); p["action"]=json!("swarm-new"); p["value"]=json!("p1");
        let v=recent(&st,&p).unwrap(); assert_eq!(v["shown"]["newSwarm"]["members"].as_array().unwrap().len(),2); assert_eq!(v["shown"]["newSwarm"]["title"],"Motor");
        let mut p=params(); p["session"]=v["session"].clone(); p["session"]["drafts"]["@f.stopic"]=json!("pair"); p["action"]=json!("swarm-start");
        let v=recent(&st,&p).unwrap(); let sent: Value=serde_json::from_str(v["cmds"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!((sent["m"].as_str(),sent["p"]["project"].as_str(),sent["p"]["topic"].as_str()),(Some("swarm.create"),Some("p1"),Some("pair"))); assert!(v["shown"]["newSwarm"].is_null());
        // its page
        let page=json!({"kind":"room","id":"s1","name":"debounce","posts":[],"swarm":{"room":{"id":"s1","state":"active"},"ended":false,"members":[{"member":"thread:t1","thread":"t1","state":"idle"},{"member":"thread:t2","thread":"t2","state":"working"}],"posts":[],"claims":[],"actions":[]}});
        let on_page=|action:&str,value:&str,drafts:Value| { let mut p=params(); p["target"]=json!({"kind":"room","id":"s1"}); p["roomPage"]=page.clone(); p["session"]["drafts"]=drafts; p["action"]=json!(action); p["value"]=json!(value); recent(&st,&p) };
        let v=on_page("","",json!({})).unwrap(); assert_eq!(v["shown"]["bot"]["swarm"]["add"]["open"],false,"the add picker, shut");
        let attached=on_page("attach-end", r#"{"thread":"room:s1","attached":"abc.png"}"#,json!({})).unwrap();
        assert_eq!(attached["shown"]["bot"]["attaching"][0]["image"],true);
        let draft=attached["session"]["drafts"].clone();
        assert_eq!(on_page("detach","abc.png",draft.clone()).unwrap()["shown"]["bot"]["attaching"],json!([]));
        let sent=on_page("room-post","",draft).unwrap();
        let request:Value=serde_json::from_str(sent["cmds"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(request["p"],json!({"room":"s1","text":"","attachments":[{"id":"abc.png"}]}));
        assert_eq!(sent["shown"]["bot"]["attaching"],json!([]));
        let v=on_page("swarm-add-open","",json!({})).unwrap(); assert_eq!(v["shown"]["bot"]["swarm"]["add"]["open"],true);
        let v=on_page("swarm-act","add|codex|gpt-6|critic",json!({"@sadd":"1"})).unwrap(); let sent: Value=serde_json::from_str(v["cmds"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(sent["m"],"swarm.act"); assert_eq!(sent["p"],json!({"room":"s1","action":"add","provider":"codex","model":"gpt-6","role":"critic"})); assert_eq!(v["session"]["drafts"]["@sadd"],"","Add shuts the picker");
        let v=on_page("swarm-act","remove|t2",json!({})).unwrap(); let sent: Value=serde_json::from_str(v["cmds"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(sent["p"],json!({"room":"s1","action":"remove","thread":"t2"}));
        let v=on_page("swarm-act","stop",json!({})).unwrap(); let sent: Value=serde_json::from_str(v["cmds"][0]["text"].as_str().unwrap()).unwrap(); assert_eq!(sent["p"]["action"],"stop");
        assert!(on_page("swarm-act","remove|t3",json!({})).is_none(),"not a member: refused");
        // its viewer: drawn for its first member (the seam gives that thread's window), so the rail opens Board on the project's design
        let win=json!({"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0});
        let with_window=|action:&str,value:&str| { let mut p=params(); p["target"]=json!({"kind":"room","id":"s1"}); p["roomPage"]=page.clone(); p["window"]=win.clone(); p["action"]=json!(action); p["value"]=json!(value); recent(&st,&p).unwrap() };
        let v=with_window("view","board");
        assert_eq!(v["session"]["sel"],"t1"); assert_eq!(v["session"]["drafts"]["@view:t1"],"board");
        let watch=v["cmds"].as_array().unwrap().iter().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).find(|c| c["m"]=="kicad.watch").expect("the board is watched");
        assert_eq!((watch["p"]["kind"].as_str(),watch["p"]["root"].as_str()),(Some("board"),Some("/m")));
        assert_eq!(v["shown"]["bot"]["kind"],"room","the page stays the swarm's");
        // with no window for it (a member the seam could not page) the page is still drawn, with no viewer
        let v=on_page("","",json!({})).unwrap(); assert_eq!(v["session"]["sel"],""); assert!(v["shown"]["thread"].is_null()); assert_eq!(v["shown"]["bot"]["kind"],"room");
    }
    /// A linked machine's bots and rooms are listed after this hub's, each with its machine's marker; with no uberbot here, the linked machine's
    /// leads in Bub's place, and opening it, a far room or a far bot is a target like a bot here (its chat is its thread there).
    #[test] fn delete_bot_on_its_page_deletes_the_bot_the_hub_offered_and_goes_back_to_the_start() {
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ThreadCreated","id":"t1","project":"","title":"T","at":1}), json!({"$":"BotSet","id":"b1","name":"Scout","thread":"t1","look":1,"at":2})] { event(&mut st,e); }
        let page=|del: Value| { let mut p=params(); p["target"]=json!({"kind":"bot","id":"b1"}); p["action"]=json!("bot-delete"); p["value"]=json!("b1");
            p["botPage"]=json!({"kind":"bot","id":"b1","name":"Scout","tab":"settings","tabs":[],"subtabs":[],"chat":"t1","delete":del}); p };
        let v=recent(&st,&page(json!({"label":"Delete bot","action":"bot-delete","value":"b1"}))).unwrap();
        assert_eq!(v["nextTarget"],json!({"kind":"recent","id":""}),"{v}");
        let sent: Vec<&str>=v["cmds"].as_array().unwrap().iter().filter_map(|c|c["text"].as_str()).collect();
        assert!(sent.iter().any(|t|t.contains("\"bots.delete\"") && t.contains("\"bot\":\"b1\"")),"{sent:?}");
        // the uberbot's page offers none (bots/api.rs): the action is refused, nothing is sent
        assert!(recent(&st,&page(Value::Null)).is_none());
        let mut other=page(json!({"label":"Delete bot","action":"bot-delete","value":"b1"})); other["value"]=json!("b2"); assert!(recent(&st,&other).is_none(),"only the bot on show");
    }
    /// A lean state from log lines (JSON text).
    fn state(lines: &[&str]) -> State { let mut st=State::new(); st.lean=true; for l in lines { event(&mut st,serde_json::from_str(l).unwrap()); } st }
    fn names(v: &Value) -> Vec<String> { v["shown"]["projects"].as_array().unwrap().iter().map(|p|p["title"].as_str().unwrap().to_string()).collect() }
    #[test] fn scratch_chats_are_conversation_history_found_by_search_and_never_a_place_to_start() {
        let chat=|id:&str,title:&str,at:u32| format!(r#"{{"$":"ThreadCreated","id":"{id}","project":"scratch","title":"{title}","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":{at}}}"#);
        let settled=r#"{"$":"ThreadSettled","id":"s1","manual":true,"at":9}"#;
        let (a,b)=(chat("s1","zebra scratch chat",2),chat("s2","live chat",3));
        let st=state(&[r#"{"$":"ProjectCreated","id":"scratch","title":"Scratch","root":"/s","at":1}"#,&a,&b,settled]);
        let v=recent(&st,&params()).unwrap();
        assert!(names(&v).is_empty(),"no Scratch project among the projects: nothing to start a thread in");
        let rows=|v:&Value| v["shown"]["legacy"].as_array().unwrap().iter().map(|t|t["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(rows(&v),["live chat"],"a chat still going keeps its row"); assert_eq!(v["shown"]["conversationHistory"]["count"],2,"both chats: the live one too"); assert_eq!(v["shown"]["conversationHistory"]["jump"][0]["title"],"zebra scratch chat");
        let mut p=params(); p["session"]["drafts"]=json!({"@f.pq":"zebra"}); assert_eq!(rows(&recent(&st,&p).unwrap()),["zebra scratch chat"],"a search opens the group by itself and filters it");
        let mut p=params(); p["session"]["open"]=json!({"conversation-history":true}); assert_eq!(rows(&recent(&st,&p).unwrap()).len(),2,"the toggle shows the rest");
        let mut p=params(); p["action"]=json!("flag"); p["value"]=json!("conversation-history"); assert_eq!(recent(&st,&p).unwrap()["session"]["open"]["conversation-history"],true);
        let mut o=params(); o["session"]["drafts"]=json!({"@f.pq":"zebra"}); o["action"]=json!("proj-go"); assert_eq!(recent(&st,&o).unwrap()["nextTarget"]["id"],"s1","Enter opens the chat found");
        let only=state(&[r#"{"$":"ProjectCreated","id":"scratch","title":"Scratch","root":"/s","at":1}"#,&a,settled]);
        let mut p=params(); p["target"]=json!({"kind":"thread","id":"s1"}); p["window"]=json!({"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderN":0});
        if let Some(v)=recent(&only,&p) { assert_eq!(v["shown"]["conversationHistory"]["count"],1,"the open chat keeps the group's row: {}",v["shown"]); assert_eq!(rows(&v),["zebra scratch chat"]); }
    }
}

#[cfg(test)]
mod thread_binding_tests {
    use super::*;
    fn fixture(lean: bool) -> (State,Value,Value) {
        let pair:Value=serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-pair.json"))).unwrap();
        let mut st=State::new(); st.lean=lean;
        for line in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).lines() { st.apply_line(line); }
        let mut p=pair["params"].clone(); p["nativeSidebar"]=json!(1); p["nativeKey"]=json!("00112233445566778899aabbccddeeff");
        p["generation"]=json!("g"); p["epoch"]=json!("e"); p["viewId"]=json!("v"); p["revision"]=json!(st.seq);
        // The fixture predates the host window seam. Its raw helper reply has earlier=0.
        // The seam itself is checked against the indexed JS-window fixtures by present::window.
        p["window"]=json!({"remaining":0});
        (st,p,pair["out"]["shown"]["thread"].clone())
    }
    /// The dispatcher's answer to `view`: the page's drafts, the watch it sends, the project's boards asked for when a drawing opens from nothing; and, over a
    /// stored layout of several tiles, a close takes the focused tile only.
    #[test] fn the_dispatcher_answers_view_with_the_page_the_watch_and_the_boards_asked_for() {
        use crate::present::layout;
        let (st,p0,_)=fixture(true);
        let tid=p0["target"]["id"].as_str().unwrap().to_string();
        let run=|session: Value, action: &str, value: &str| { let mut q=p0.clone(); q["session"]=session; q["action"]=json!(action); q["value"]=json!(value); recent(&st,&q).unwrap_or_else(|| panic!("{action} {value:?} unanswered")) };
        let idle=json!({"rid":1,"open":{},"drafts":{},"panel":false,"info":{}});
        let sends=|v: &Value| v["cmds"].as_array().into_iter().flatten().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).collect::<Vec<_>>();
        let out=run(idle.clone(),"view","board");
        assert_eq!(out["session"]["drafts"][format!("@view:{tid}")],"board");
        let ms: Vec<String>=sends(&out).iter().map(|m|m["m"].as_str().unwrap_or("").to_string()).collect();
        assert!(ms.contains(&"kicad.watch".to_string()),"the page's watch is sent: {ms:?}");
        assert!(ms.contains(&"boards.list".to_string()),"the project's boards are asked for when a drawing opens from nothing: {ms:?}");
        assert!(!ms.contains(&"kicad.watch.set".to_string()),"one page: main's one watch, no set");
        // over a stored layout of two tiles a close takes the focused tile only, and the answer is the layout's
        let tile=|id: &str,kind| layout::Tile { id: id.into(), kind, source: String::new(), explicit: false, version: None, unresolved_version: false, overlay: None };
        let l=layout::add(&layout::Layout::single(tile("t1",layout::PageKind::Board)).unwrap(),Some("t1"),layout::Side::Right,tile("t2",layout::PageKind::Schematic),false,None).unwrap();
        let mut two=idle.clone(); two["drafts"][format!("@view:{tid}")]=json!("board"); two["drafts"][format!("@view.layout:{tid}")]=json!(serde_json::to_string(&l).unwrap());
        let out=run(two,"view","");
        let kept=out["session"]["drafts"][format!("@view.layout:{tid}")].as_str().unwrap_or("");
        assert!(kept.is_empty() || serde_json::from_str::<layout::Layout>(kept).unwrap().tiles().len()==1,"a close takes one tile: {kept}");
        assert_eq!(out["session"]["drafts"][format!("@view:{tid}")],"board","the remaining tile is still on show");
    }
    /// A remembered layout returns by itself only to a client that says it can draw tiles, onto a session with nothing open, once.
    #[test] fn a_remembered_layout_returns_only_to_a_client_that_draws_tiles_with_nothing_open() {
        use crate::present::layout;
        let (mut st,p0,_)=fixture(true);
        let tid=p0["target"]["id"].as_str().unwrap().to_string();
        let root=st.projects[&st.threads[&tid].project].root.clone();
        let tile=|id: &str,kind,src: &str| layout::Tile { id: id.into(), kind, source: src.into(), explicit: false, version: None, unresolved_version: false, overlay: None };
        // pages with no project file to resolve (this fixture's folder is not on the disk)
        let l=layout::add(&layout::Layout::single(tile("t1",layout::PageKind::Files,"")).unwrap(),Some("t1"),layout::Side::Right,tile("t2",layout::PageKind::Browser,""),false,None).unwrap();
        assert!(st.apply(&json!({"$":"SettingSet","key":crate::present::viewer::memory_key(&root),"value":serde_json::to_string(&l).unwrap(),"at":9})));
        let req=|tiles: Option<bool>,drafts: Value| { let mut q=p0.clone(); q["session"]=json!({"rid":1,"open":{},"drafts":drafts,"panel":false,"info":{}}); if let Some(t)=tiles { q["tiles"]=json!(t); } recent(&st,&q).unwrap() };
        let layout_of=|o: &Value| o["session"]["drafts"][format!("@view.layout:{tid}")].as_str().unwrap_or("").to_string();
        let sets=|o: &Value| o["cmds"].as_array().into_iter().flatten().filter(|c|c["text"].as_str().is_some_and(|x|x.contains("kicad.watch.set"))).count();
        assert!(layout_of(&req(None,json!({}))).is_empty(),"a client that does not say it draws tiles is never changed");
        assert!(layout_of(&req(Some(false),json!({}))).is_empty());
        let out=req(Some(true),json!({}));
        assert_eq!(serde_json::from_str::<layout::Layout>(&layout_of(&out)).unwrap().tiles().len(),2,"it comes back");
        assert_eq!(sets(&out),1,"with its watches");
        assert!(layout_of(&req(Some(true),json!({format!("@view:{tid}"):"files"}))).is_empty(),"a session with a page open is not changed");
        // a window that comes back with its own tiles (a new connection) keeps them, whatever the project remembers from another window, and they are watched
        let mine=layout::add(&layout::Layout::single(tile("m1",layout::PageKind::Files,"")).unwrap(),Some("m1"),layout::Side::Bottom,tile("m2",layout::PageKind::Files,""),false,None).unwrap();
        let mine=serde_json::to_string(&mine).unwrap();
        let mut r=p0.clone(); r["session"]=json!({"drafts":{format!("@view:{tid}"):"files",format!("@view.layout:{tid}"):mine}}); r["tiles"]=json!(true);
        let taken=crate::session::ViewActor::default().input("v",&r);
        let own=req(Some(true),taken["drafts"].clone()); assert_eq!(layout_of(&own),mine); assert_eq!(sets(&own),1);
        // once per session and thread: the same session, asked again, is left as it is (the person may have closed the tiles)
        let mut again=p0.clone(); again["tiles"]=json!(true); again["session"]=out["session"].clone(); again["session"]["drafts"][format!("@view.layout:{tid}")]=json!(""); again["session"]["drafts"][format!("@view:{tid}")]=json!("");
        let o2=recent(&st,&again).unwrap();
        assert!(layout_of(&o2).is_empty(),"not applied a second time in this session");
    }
    #[test] fn thread_root_binds_the_complete_recorded_thread_and_window() {
        for lean in [false,true] {
            let (st,p,mut expected)=fixture(lean);
            // The recorded helper predates paging metadata. The last Bash
            // call is the only fold at a page edge in this thread.
            let edge=expected["entries"].as_array_mut().unwrap().last_mut().unwrap();
            assert_eq!(edge["text"], "1 tool call · Bash");
            edge["activity"]=json!({"thinking":false,"calls":1,"steps":0,"steers":0,"names":["Bash"],"running":null});
            let out=recent(&st,&p).expect("plain thread root is supported");
            // the Allowance chip's text (keys.rs `allowance`), the picker's other agents (`pickerAgents`) and the masked box and the composer's commands (`secretBox`, `commands`; `btw` is the helper's own key) are Backplane's own: the recorded helper reply has no such keys
            let bare=|mut t:Value|{
                // Both local views must carry the current hub's PID, even when
                // the underlying thread was restored from a recorded session.
                let viewer = t["viewer"].as_object_mut().unwrap();
                assert_eq!(viewer.remove("kicadHubPid"), Some(json!(std::process::id())));
                assert_eq!(viewer.remove("kicadEngine").unwrap(), "auto");
                assert!(t["viewer"].get("tiled").is_none()); t["viewer"].as_object_mut().unwrap().remove("runtime"); assert_eq!(t["viewer"].as_object_mut().unwrap().remove("mode").unwrap()["want"], "viewer"); assert!(t["viewer"].as_object_mut().unwrap().remove("rail").unwrap().is_array()); assert!(t["viewer"].as_object_mut().unwrap().remove("has").unwrap().is_object()); assert!(t["viewer"].as_object_mut().unwrap().remove("layout").unwrap().is_object()); assert!(t["viewer"].as_object_mut().unwrap().remove("tiles").unwrap().is_object()); assert_eq!(t["viewer"].as_object_mut().unwrap().remove("showToken").unwrap(), true); for k in ["allowance","combo","pickerAgents","secretBox","commands","project","subView","planOnce","planMode","review","unanswered","budget","quota","mechView"] { t.as_object_mut().unwrap().remove(k); } t["picker"]=crate::present::keys::as_helper(&t["picker"]); crate::present::reflabel::as_recorded(&mut t); t };
            assert_eq!(bare(out["shown"]["thread"].clone()),expected); assert_eq!(bare(out["overlay"]["j"]["thread"].clone()),expected);
            assert_eq!(out["session"]["sel"],p["target"]["id"]); assert_eq!(out["window"],p["window"]);
            assert_eq!(out["shown"]["nativeSidebar"],1);
            // approved difference from the recording: opening a thread asks for its card (fab.look), as the select action does, so Buy it can show in the window
            let th=p["target"]["id"].as_str().unwrap();
            assert_eq!(out["cmds"],json!([{"type":"send","hub":"h","text":format!("{{\"id\":1,\"m\":\"fab.look\",\"p\":{{\"thread\":\"{th}\"}}}}")}]));
        }
    }
}

#[cfg(test)]
mod selected_thread_tests {
    use super::*;
    #[test] fn far_thread_project_id_resolves_to_merged_owner_and_keeps_remote_only() {
        let mut st=State::new(); st.lean=true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Board","root":"/home/user/board","at":1}));
        let mut far_st=State::new(); far_st.lean=true;
        far_st.apply(&json!({"$":"ProjectCreated","id":"L~p2","title":"Board","root":"/home/user/board","at":1}));
        far_st.apply(&json!({"$":"ThreadCreated","id":"L~t2","project":"L~p2","title":"Remote merged","provider":"claude","model":"","at":2}));
        far_st.apply(&json!({"$":"ProjectCreated","id":"L~p8","title":"Remote Only","root":"/home/user/remote-only","at":1}));
        far_st.apply(&json!({"$":"ThreadCreated","id":"L~t8","project":"L~p8","title":"Remote solo","provider":"claude","model":"","at":3}));
        let far_map: HashMap<String,String>=[("L~p2".into(),"p1".into())].into();
        let marks: HashMap<String,Value>=[("desk".into(),json!({"name":"desk","short":"desk","away":false}))].into();
        let un=Unified{ far:&far_map, marks:&marks, here:"laptop", rows:&HashMap::new() };
        let req=|tid: &str| json!({"target":{"kind":"thread","id":tid},"nativeSidebar":1,"nativeKey":"00112233445566778899aabbccddeeff",
            "hub":"h","generation":"g","epoch":"e","viewId":"v","revision":st.seq,"now":1000000,"session":{"drafts":{},"open":{}},
            "window":{"remaining":0},"page":{"thread":tid,"rows":[]}});
        let merged=recent_unified(&st,&[("desk".into(),&far_st)],&un,&req("L~t2")).unwrap();
        assert_eq!(merged["shown"]["thread"]["project"]["id"],"p1");
        let solo=recent_unified(&st,&[("desk".into(),&far_st)],&un,&req("L~t8")).unwrap();
        assert_eq!(solo["shown"]["thread"]["project"]["id"],"L~p8");
    }
    /// Asked for again, a thread that is gone is gone still: the window is told so (STALE_VIEW) and goes back. "Not now" is only for one that may come.
    #[test] fn a_thread_that_is_gone_is_told_apart_from_one_that_is_not_here_yet() {
        let mut st=State::new(); st.lean=true; let mut far_st=State::new(); far_st.lean=true;
        for (s,l) in [(&mut st,""),(&mut far_st,"L~")] {
            s.apply(&json!({"$":"ProjectCreated","id":format!("{l}p1"),"title":"Board","root":"/home/user/board","at":1}));
            for t in ["t1","t2"] { s.apply(&json!({"$":"ThreadCreated","id":format!("{l}{t}"),"project":format!("{l}p1"),"title":"T","provider":"claude","model":"","at":2})); }
            s.apply(&json!({"$":"ThreadDeleted","id":format!("{l}t2"),"at":3}));
        }
        let (far_map,rows)=(HashMap::new(),HashMap::new()); let marks: HashMap<String,Value>=[("desk".into(),json!({"name":"desk","short":"desk","away":false}))].into();
        let un=Unified{ far:&far_map, marks:&marks, here:"laptop", rows:&rows };
        let open=|tid: &str| recent_unified(&st,&[("desk".into(),&far_st)],&un,&json!({"target":{"kind":"thread","id":tid},"nativeSidebar":1,"nativeKey":"00112233445566778899aabbccddeeff",
            "hub":"h","generation":"g","epoch":"e","viewId":"v","revision":st.seq,"now":1000000,"session":{"drafts":{},"open":{}},"window":{"remaining":0},"page":{"thread":tid,"rows":[]}}));
        for tid in ["t1","L~t1"] { assert!(open(tid).unwrap()["shown"]["thread"].is_object(),"{tid}"); }
        for tid in ["t2","L~t2","t9"] { assert_eq!(open(tid),Some(json!({"stale":true})),"{tid}"); }
        assert_eq!(open("L~t9"),None,"its mirror has others, and may be filling still"); assert_eq!(open("M~t1"),None,"nothing of that machine is here yet");
    }

    #[test]
    fn sidebar_map_from_reusing_skips_large_fields_and_reuses_small_unchanged() {
        let mut m1 = serde_json::Map::new();
        m1.insert("sideTabs".into(), json!([{"id":"focus","count":1},{"id":"projects","count":2}]));
        m1.insert("olderProjects".into(), json!({"count":5,"open":false}));
        m1.insert("sections".into(), Value::Array((0..64).map(|i| json!({"id":format!("s{i}"),"title":"x".repeat(64)})).collect()));
        m1.insert("projects".into(), Value::Array((0..64).map(|i| json!({"id":format!("p{i}"),"title":"y".repeat(64)})).collect()));
        let sm1 = SidebarMap::from(m1.clone());
        let sm2 = SidebarMap::from_reusing(m1.clone(), Some(&sm1));
        for k in ["sideTabs", "olderProjects", "sections", "projects"] {
            assert_eq!(
                serde_json::to_string(&*sm1.get(k).unwrap()).unwrap(),
                serde_json::to_string(&*sm2.get(k).unwrap()).unwrap(),
                "SidebarMap::from_reusing must preserve exact JSON for {k}"
            );
        }
    }

    #[test]
    #[ignore]
    fn bench_pack_limit_jump_12k() {
        use std::time::Instant;
        let now_s: u64 = 1_780_000_000;
        let mut st = State::new();
        // 106 projects, 12,622 threads (with ~400 subthreads, 300 CHATS, 11 bots, 252 rooms, 170k settings)
        let n_projs = 106usize;
        for pi in 0..n_projs {
            let pid = format!("p{pi:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:03}"),"root":format!("/home/user/proj-{pi:03}"),"at":now_s - 86_400 * (pi as u64 + 1)}));
            st.apply(&json!({"$":"SettingSet","key":format!("project.pick.{pid}"),"value":"cpu blue","at":now_s - 1000}));
        }
        // 12,322 project threads (~116 per project; top 12 projects live/active, rest settled/archived)
        let mut tid_seq = 0usize;
        for pi in 0..n_projs {
            let pid = format!("p{pi:03}");
            let count = if pi < 12 { 140 } else { 113 };
            let mut prev_tid = String::new();
            for ti in 0..count {
                tid_seq += 1;
                let tid = format!("t{tid_seq:05}");
                let age = if pi < 12 && ti < 6 { 60 + (ti as u64) * 30 } else { 3600 * (ti as u64 + 1) + (pi as u64) * 7200 };
                let at = now_s.saturating_sub(age);
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {tid_seq} in project {pi}"),"at":at}));
                if pi < 12 && ti < 2 {
                    st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":at}));
                } else if pi < 12 && ti < 5 {
                    st.apply(&json!({"$":"MessagePosted","thread":tid,"id":format!("m{tid_seq}"),"role":"assistant","text":"done","at":at}));
                } else {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
                }
                if pi < 20 && ti > 0 && ti % 25 == 0 && !prev_tid.is_empty() {
                    st.apply(&json!({"$":"SettingSet","key":format!("thread.parent.{tid}"),"value":prev_tid,"at":at}));
                }
                prev_tid = tid;
            }
        }
        // 300 Quick Chats
        for ci in 0..300usize {
            let cid = format!("c{ci:04}");
            let at = now_s.saturating_sub(600 * (ci as u64 + 1));
            st.apply(&json!({"$":"ThreadCreated","id":cid,"project":crate::sidebar::CHATS,"title":format!("Quick chat {ci}"),"at":at}));
            if ci >= 10 {
                st.apply(&json!({"$":"ThreadSettled","id":cid,"manual":true,"at":at}));
            }
        }
        // 252 rooms (20 live swarms, 232 ended)
        for ri in 0..252usize {
            let rid = format!("r{ri:03}");
            let pid = format!("p{:03}", ri % n_projs);
            let state = if ri < 20 { "active" } else { "done" };
            let at = now_s.saturating_sub(120 * (ri as u64 + 1));
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Swarm {ri}"),"kind":"swarm","project":pid,"state":state,"threads":[format!("t{:05}", ri + 1)],"at":at}));
        }
        // 11 bots
        for bi in 0..11usize {
            let bid = format!("b{bi:02}");
            st.apply(&json!({"$":"BotSet","id":bid,"name":format!("Bot {bi}"),"project":"p000","at":now_s - 100}));
        }
        // 170k settings (noise + realistic account.limit./project.pick.)
        for si in 0..170_000usize {
            st.settings.insert(format!("tok.t.noise{si:06}"), "1234".to_string());
        }
        st.rebuild_pebble_index();

        // Far machine with 30 shared/remote projects and 2,000 threads
        let mut far_st = State::new();
        for pi in 0..30usize {
            let pid = format!("far~p{pi:03}");
            far_st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:03}"),"root":format!("/home/user/proj-{pi:03}"),"at":now_s - 86_400 * (pi as u64 + 1)}));
            for ti in 0..65usize {
                let tid = format!("far~t{pi:02}_{ti:03}");
                let at = now_s.saturating_sub(300 * (ti as u64 + 1) + (pi as u64) * 5000);
                far_st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Far thread {pi}-{ti}"),"at":at}));
                if ti >= 3 {
                    far_st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
                }
            }
        }
        far_st.rebuild_pebble_index();
        let far_vec: Vec<(String, &State)> = vec![("laptop".to_string(), &far_st)];

        // 1. sidebar::plan_for_mode (projects mode: need_closed_settled=false)
        let open_set: HashSet<String> = HashSet::from(["p000".to_string(), "p001".to_string()]);
        let opts = sidebar::Opts { hub: "h1", now: now_s, selected: "t00001", open: &open_set, older_open: false, query: "" };
        let _ = sidebar::plan_for_mode(&st, &opts, false);
        let plan_iters = 20usize;
        let t0 = Instant::now();
        for _ in 0..plan_iters {
            std::hint::black_box(sidebar::plan_for_mode(&st, &opts, false));
        }
        let plan_ms = t0.elapsed().as_secs_f64() * 1000.0 / plan_iters as f64;

        // 2. Plan::project (all 106 projects, simulating present.unified.projects)
        let plan = sidebar::plan_for_mode(&st, &opts, false);
        let proj_ids = plan.ids();
        let proj_iters = 20usize;
        let t1 = Instant::now();
        for _ in 0..proj_iters {
            let mut built = Vec::with_capacity(proj_ids.len());
            for &pid in &proj_ids {
                if let Some(v) = plan.project(pid, &mut |_kind, ids| {
                    let take = ids.len().min(20);
                    ((0..take).collect(), json!({"offset":0,"total":ids.len()}))
                }) {
                    built.push(v);
                }
            }
            std::hint::black_box(built);
        }
        let projs_ms = t1.elapsed().as_secs_f64() * 1000.0 / proj_iters as f64;

        // 3. present.sections & present.jump (build_and_jump_cached_with_chats)
        let empty_far = HashMap::new();
        let empty_marks = HashMap::new();
        let empty_rows = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, here: "", rows: &empty_rows };
        let merged = merged_with(&st, &far_vec, &un, None, &[]);
        let sec_open: HashSet<String> = HashSet::new();
        let sc = super::super::sections::Ctx { hub: "h1", now: now_s, query: "", open: &sec_open, selected: "t00001" };
        let (sec0, jump0, _, _) = super::super::sections::build_and_jump_cached_with_chats(&st, &merged, &Value::Null, &sc, None, None, None);
        let sec_iters = 20usize;
        let t2 = Instant::now();
        for _ in 0..sec_iters {
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_chats(&st, &merged, &Value::Null, &sc, Some(Value::Null), Some(Value::Null), None));
        }
        let sections_only_ms = t2.elapsed().as_secs_f64() * 1000.0 / sec_iters as f64;

        let t3 = Instant::now();
        for _ in 0..sec_iters {
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_chats(&st, &merged, &Value::Null, &sc, None, Some(Value::Null), None));
        }
        let sections_plus_jump_ms = t3.elapsed().as_secs_f64() * 1000.0 / sec_iters as f64;
        let jump_delta_ms = (sections_plus_jump_ms - sections_only_ms).max(0.0);

        // 4. present.unified.pack (SidebarMap::from_reusing on CoreFields + SnapFields)
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (pack_ms, delta_hot_ms, delta_churn_ms) = rt.block_on(async {
            let mut projs_v1 = Vec::with_capacity(proj_ids.len());
            for &pid in &proj_ids {
                if let Some(v) = plan.project(pid, &mut |_kind, ids| {
                    let take = ids.len().min(20);
                    ((0..take).collect(), json!({"offset":0,"total":ids.len()}))
                }) {
                    projs_v1.push(v);
                }
            }
            let bots_v = Value::Array(bots(&st, &far_vec, &un, &sc));
            let side_tabs_v = super::super::sections::tabs_for(&st, &sec0, 0);
            let older_v = json!({"count": plan.older_count(), "open": false});
            let pages_v = json!([{"version":1,"hub":"h1","projects":{"offset":0,"total":106},"active":null,"legacy":null}]);

            let make_core_map = |sec: Value| {
                let mut m = serde_json::Map::with_capacity(9);
                m.insert("bots".into(), bots_v.clone());
                m.insert("sections".into(), sec);
                m.insert("sideTabs".into(), side_tabs_v.clone());
                m.insert("active".into(), Value::Array(vec![]));
                m.insert("legacy".into(), Value::Array(vec![]));
                m.insert("olderProjects".into(), older_v.clone());
                m
            };
            let make_snap_map = |projs: Value| {
                let mut m = serde_json::Map::with_capacity(2);
                m.insert("projects".into(), projs);
                m.insert("sidebarPages".into(), pages_v.clone());
                m
            };

            let mut sec1 = sec0.clone();
            if let Some(arr) = sec1.as_array_mut() {
                if let Some(last) = arr.last_mut() {
                    last["count"] = json!(999);
                }
            }
            let mut projs_v2 = projs_v1.clone();
            if let Some(last) = projs_v2.last_mut() {
                last["settledCount"] = json!(999);
            }

            let prev_core = CoreFields::from_map(make_core_map(sec0.clone()), None);
            let prev_snap = SnapFields::from_map(1, 1, make_snap_map(Value::Array(projs_v1.clone())), Some(Arc::new(prev_core)), None, None);
            // Warm up tokio blocking pool
            tokio::task::spawn_blocking(|| {}).await.unwrap();

            let pack_iters = 20usize;
            // Measure old full synchronous `value_eq_ordered` walk across all 11 fields on-lock vs new bounded `from_reusing`
            let mut old_pack_us = 0.0f64;
            for _ in 0..pack_iters {
                let cm = make_core_map(sec1.clone());
                let sm = make_snap_map(Value::Array(projs_v2.clone()));
                let tp0 = Instant::now();
                let mut same_count = 0usize;
                if let Some(prev_c) = prev_snap.core.as_deref() {
                    for (k, v) in &cm {
                        if let Some(p) = prev_c.fields.field(k) {
                            if p.is_hot() && crate::delta::value_eq_ordered(&p.get_hot(), v) {
                                same_count += 1;
                            }
                        }
                    }
                }
                for (k, v) in &sm {
                    if let Some(p) = prev_snap.fields.field(k) {
                        if p.is_hot() && crate::delta::value_eq_ordered(&p.get_hot(), v) {
                            same_count += 1;
                        }
                    }
                }
                std::hint::black_box(same_count);
                old_pack_us += tp0.elapsed().as_secs_f64() * 1e6;
                drop((cm, sm));
            }
            let old_pack_ms = old_pack_us / (pack_iters as f64 * 1000.0);

            let mut new_pack_us = 0.0f64;
            let mut kept_snaps = Vec::with_capacity(pack_iters);
            for i in 0..pack_iters {
                let cm = make_core_map(sec1.clone());
                let sm = make_snap_map(Value::Array(projs_v2.clone()));
                let tp1 = Instant::now();
                let cf = Arc::new(CoreFields::from_map(cm, prev_snap.core.as_deref().map(|c| &c.fields)));
                let sf = SnapFields::from_map(2 + i as u64, 1, sm, Some(cf), None, Some(&prev_snap.fields));
                new_pack_us += tp1.elapsed().as_secs_f64() * 1e6;
                kept_snaps.push(sf);
                // Pace background packer so we measure steady-state single-update pack latency, not a 100-thread pthread_create storm
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            let pack_ms = new_pack_us / (pack_iters as f64 * 1000.0);
            drop(kept_snaps);
            eprintln!("  present.unified.pack_compare: old_unbounded_walk={old_pack_ms:.3}ms -> new_bounded_from_reusing={pack_ms:.3}ms ({:.1}x)", old_pack_ms / pack_ms.max(0.001));

            // 5. view.delta on sidebar miss (hot vs after 30 HOT_PACKED churn entries)
            let cf1 = Arc::new(CoreFields::from_map(make_core_map(sec0.clone()), None));
            let inv1 = Arc::new(InvValues::new(Arc::new(json!([])), Arc::new(json!([])), crate::retained::Packed::from_hot(jump0.clone())));
            let sf1 = SnapFields::from_map(10, 10, make_snap_map(Value::Array(projs_v1.clone())), Some(cf1), Some(Arc::clone(&inv1)), None);
            let cf2 = Arc::new(CoreFields::from_map(make_core_map(sec1.clone()), sf1.core.as_deref().map(|c| &c.fields)));
            let sf2 = SnapFields::from_map(11, 10, make_snap_map(Value::Array(projs_v2.clone())), Some(cf2), Some(Arc::clone(&inv1)), Some(&sf1.fields));
            let body_stub = json!({"shown": {"projects": null, "sidebarPages": null, "rooms": null, "bots": null, "sections": null, "sideTabs": null, "jump": null, "groupsTo": null, "active": null, "legacy": null, "olderProjects": null}});
            let ctx = crate::delta::SnapDiffCtx {
                old_snap: Some(&sf1),
                new_snap: Some(&sf2),
                skip_inv: true,
                ..Default::default()
            };
            // Wait for sf1 background pack to settle so HOT_PACKED is populated
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            let delta_iters = 30usize;
            let td1 = Instant::now();
            for _ in 0..delta_iters {
                let ops = crate::delta::diff_with_snaps(&body_stub, &body_stub, &ctx).unwrap();
                std::hint::black_box(ops);
            }
            let delta_hot_ms = td1.elapsed().as_secs_f64() * 1000.0 / delta_iters as f64;

            // Simulate 30 other Packed entries settling (e.g., 2-3 snapshots / clients) to test HOT_PACKED eviction
            let mut churn = Vec::new();
            for ci in 0..30usize {
                let payload = Value::Array((0..40).map(|j| json!({"id": format!("c-{ci}-{j}"), "text": "x".repeat(64)})).collect());
                churn.push(crate::retained::Packed::from_hot(payload));
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let cf3 = Arc::new(CoreFields::from_map(make_core_map(sec1.clone()), sf1.core.as_deref().map(|c| &c.fields)));
            let sf3 = SnapFields::from_map(12, 10, make_snap_map(Value::Array(projs_v2.clone())), Some(cf3), Some(Arc::clone(&inv1)), Some(&sf1.fields));
            let ctx_churn = crate::delta::SnapDiffCtx {
                old_snap: Some(&sf1),
                new_snap: Some(&sf3),
                skip_inv: true,
                ..Default::default()
            };
            let td2 = Instant::now();
            let ops = crate::delta::diff_with_snaps(&body_stub, &body_stub, &ctx_churn).unwrap();
            let delta_churn_ms = td2.elapsed().as_secs_f64() * 1000.0;
            std::hint::black_box((ops, churn));

            (pack_ms, delta_hot_ms, delta_churn_ms)
        });

        eprintln!(
            "BENCH_12K_PACK_LIMIT_JUMP (106p, {}t, {}r, {}s):\n  \
             present.sidebar.plan={plan_ms:.3}ms\n  \
             present.unified.projects(106p)={projs_ms:.3}ms\n  \
             present.sections={sections_only_ms:.3}ms | present.jump={jump_delta_ms:.3}ms (combined={sections_plus_jump_ms:.3}ms, jump_len={})\n  \
             present.unified.pack={pack_ms:.3}ms\n  \
             view.delta: hot={delta_hot_ms:.3}ms | after_30_churn={delta_churn_ms:.3}ms",
            st.threads.len(),
            st.rooms_nav.len(),
            st.settings.len(),
            jump0.as_array().map_or(0, Vec::len),
        );
    }

    #[test]
    #[ignore]
    fn bench_13k8_delta_plan_sections_hydrate() {
        use std::time::Instant;
        let now_s: u64 = 1_780_000_000;
        let mut st = State::new();
        // Realistic live-profile scale: 109 projects, 13,885 threads (including 2,400 thread_parents,
        // 300 CHATS, 4,500 hidden runs), 272 rooms (20 live swarms, 252 ended), 11 bots, 192k settings.
        let n_projs = 109usize;
        for pi in 0..n_projs {
            let pid = format!("p{pi:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:03}"),"root":format!("/home/user/proj-{pi:03}"),"at":now_s - 86_400 * (pi as u64 + 1)}));
            st.apply(&json!({"$":"SettingSet","key":format!("project.pick.{pid}"),"value":"cpu blue","at":now_s - 1000}));
            if pi < 8 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(now_s - 100 * pi as u64).to_string(),"at":now_s - 100}));
            }
        }
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s - 500}));
        let mut tid_seq = 0usize;
        // 9,085 project threads across 109 projects (~83/proj), with 2,400 subthreads in thread_parents
        let mut parent_ids: Vec<String> = Vec::with_capacity(n_projs * 4);
        for ti in 0..9_085usize {
            tid_seq += 1;
            let pi = ti % n_projs;
            let pid = format!("p{pi:03}");
            let tid = format!("t{tid_seq:05}");
            let at = now_s.saturating_sub(60 * ((ti / n_projs) as u64 + 1) + (pi as u64) * 1800);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {tid_seq} work item"),"at":at}));
            if ti < n_projs * 4 {
                parent_ids.push(tid.clone());
            } else if ti < n_projs * 4 + 2_400 {
                let p_idx = pi + ((ti / n_projs) % 4) * n_projs;
                st.apply(&json!({"$":"SettingSet","key":format!("thread.parent.{tid}"),"value":parent_ids[p_idx],"at":at}));
                if ti % 3 == 0 {
                    st.apply(&json!({"$":"ThreadDeleted","id":tid,"at":at + 1}));
                }
            }
            if ti >= n_projs * 6 {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
            } else if ti < 25 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now_s - 10}));
            } else if ti < 45 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":now_s - 20}));
            }
        }
        // 300 CHATS
        for ci in 0..300usize {
            let tid = format!("chat{ci:04}");
            let at = now_s.saturating_sub(300 * (ci as u64 + 1));
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"chats","title":format!("Chat {ci}"),"at":at}));
            if ci >= 15 {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
            }
        }
        // 4,500 hidden mail/routine runs (total threads = 13,885)
        for ri in 0..4_500usize {
            let tid = format!("run-{ri:05}");
            let pid = format!("p{:03}", ri % n_projs);
            let at = now_s.saturating_sub(1000 + ri as u64);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Run {ri}"),"at":at}));
            st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
        }
        // 272 rooms (20 live swarms, 252 ended)
        for ri in 0..272usize {
            let rid = format!("r{ri:03}");
            let pid = format!("p{:03}", ri % n_projs);
            let state = if ri < 20 { "active" } else { "done" };
            let at = now_s.saturating_sub(120 * (ri as u64 + 1));
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Swarm {ri}"),"kind":"swarm","project":pid,"state":state,"threads":[format!("t{:05}", ri + 1)],"at":at}));
        }
        // 11 bots
        for bi in 0..11usize {
            let bid = format!("b{bi:02}");
            st.apply(&json!({"$":"BotSet","id":bid,"name":format!("Bot {bi}"),"project":"p000","at":now_s - 100}));
        }
        // 192k settings
        for si in 0..192_000usize {
            st.settings.insert(format!("tok.t.noise{si:06}"), "1234".to_string());
        }
        st.rebuild_pebble_index();

        let far_vec: Vec<(String, &State)> = vec![];
        let empty_far = HashMap::new();
        let empty_marks = HashMap::new();
        let empty_rows = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, here: "", rows: &empty_rows };

        // 1. present.sidebar.plan
        let open_set: HashSet<String> = (0..6).map(|i| format!("p{i:03}")).collect();
        let opts = sidebar::Opts { hub: "h1", now: now_s, selected: "t00001", open: &open_set, older_open: false, query: "" };
        let _ = sidebar::plan_for_mode(&st, &opts, false);
        let iters = 20usize;
        let t0 = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(sidebar::plan_for_mode(&st, &opts, false));
        }
        let plan_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 2. present.unified.projects
        let plan = sidebar::plan_for_mode(&st, &opts, false);
        let proj_ids = plan.ids();
        let t1 = Instant::now();
        for _ in 0..iters {
            let mut built = Vec::with_capacity(proj_ids.len());
            for &pid in &proj_ids {
                if let Some(v) = plan.project(pid, &mut |_kind, ids| {
                    let take = ids.len().min(30);
                    ((0..take).collect(), json!({"offset":0,"total":ids.len()}))
                }) {
                    built.push(v);
                }
            }
            std::hint::black_box(built);
        }
        let projs_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 3. present.unified.hydrate
        let merged_init = merged_with(&st, &far_vec, &un, None, &[]);
        let cached_merged = super::super::merged::CachedMerged::from_merged(&merged_init, &st, &far_vec);
        let _ = cached_merged.hydrate(&st, &far_vec);
        let t_hyd = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(cached_merged.hydrate(&st, &far_vec));
        }
        let hydrate_ms = t_hyd.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 4. present.sections
        let merged = cached_merged.hydrate(&st, &far_vec);
        let sec_open: HashSet<String> = HashSet::from(["sec:all".to_string()]);
        let sc = super::super::sections::Ctx { hub: "h1", now: now_s, query: "", open: &sec_open, selected: "t00001" };
        let (sec0, _, _, _) = super::super::sections::build_and_jump_cached_with_chats(&st, &merged, &Value::Null, &sc, Some(Value::Null), Some(Value::Null), None);
        let t_sec = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_chats(&st, &merged, &Value::Null, &sc, Some(Value::Null), Some(Value::Null), None));
        }
        let sections_ms = t_sec.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 5. view.delta on single-thread change deep inside shown.sections + shown.projects
        let mut projs_v1 = Vec::with_capacity(proj_ids.len());
        for &pid in &proj_ids {
            if let Some(v) = plan.project(pid, &mut |_kind, ids| {
                let take = ids.len().min(30);
                ((0..take).collect(), json!({"offset":0,"total":ids.len()}))
            }) {
                projs_v1.push(v);
            }
        }
        let mut sec1 = sec0.clone();
        // Mutate a single thread title deep inside the last project of the `all` section
        if let Some(arr) = sec1.as_array_mut() {
            if let Some(all_sec) = arr.iter_mut().find(|s| s["id"] == "all") {
                if let Some(rows) = all_sec["rows"].as_array_mut() {
                    if let Some(last_proj) = rows.last_mut() {
                        if let Some(ths) = last_proj["threads"].as_array_mut() {
                            if let Some(last_th) = ths.last_mut() {
                                last_th["ago"] = json!("just now");
                            }
                        }
                    }
                }
            }
        }
        let mut projs_v2 = projs_v1.clone();
        if let Some(last_proj) = projs_v2.last_mut() {
            if let Some(ths) = last_proj["threads"].as_array_mut() {
                if let Some(last_th) = ths.last_mut() {
                    last_th["ago"] = json!("just now");
                }
            }
        }
        let v_old = json!({"shown": {"sections": sec0, "projects": projs_v1}});
        let v_new = json!({"shown": {"sections": sec1, "projects": projs_v2}});
        let ops0 = crate::delta::diff(&v_old, &v_new).unwrap();
        assert!(!ops0.is_empty());
        let t_delta = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(crate::delta::diff(&v_old, &v_new).unwrap());
        }
        let delta_ms = t_delta.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 6. present.unified.pack (with realistic project_page_base)
        let ppage = Arc::new(super::super::sections::page(&st, &merged, &merged[0].key, &sc, true));
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let pack_ms = rt.block_on(async {
            let cm_mutex = std::sync::Mutex::new(RecentCache::default());
            let mut total_us = 0.0f64;
            for i in 0..iters {
                let mut core_map = serde_json::Map::new();
                core_map.insert("sections".into(), v_new["shown"]["sections"].clone());
                core_map.insert("sideTabs".into(), json!([]));
                let mut snap_map = serde_json::Map::new();
                snap_map.insert("projects".into(), v_new["shown"]["projects"].clone());
                let wk = WorldKey {
                    st: StateStamp {
                        ptr: &st as *const State as usize,
                        sidebar_rev: i as u64,
                        projects: st.projects.len(),
                        threads: st.threads.len(),
                        rooms_nav: st.rooms_nav.len(),
                        bots_nav: st.bots_nav.len(),
                    },
                    far: vec![],
                    mirrors_gen: 0,
                    registry_fp: 0,
                    roots_gen: 0,
                    hw_gen: 0,
                };
                let plan_pack = DeferredSidebarPack {
                    new_snap_id: 100 + i as u64,
                    inv_id: 1,
                    valid_from: now_s,
                    valid_until: now_s + 60,
                    view_id: "v1".into(),
                    snap_key: SidebarSnapKey {
                        world: wk.clone(),
                        hub: "h1".into(),
                        generation: "1".into(),
                        epoch: "1".into(),
                        target_kind: "thread".into(),
                        target_id: "t00001".into(),
                        native_key: String::new(),
                        local_override: None,
                        mode: "projects",
                        query: String::new(),
                        mpick: String::new(),
                        side_sel: "t00001".into(),
                        open_bools: vec![],
                        ppage: "p000".into(),
                        look: String::new(),
                        runon: vec![],
                    },
                    inv_build: None,
                    core_build: Some((SidebarCoreKey {
                        world: wk,
                        hub: "h1".into(),
                        mode: "projects",
                        query: String::new(),
                        mpick: String::new(),
                        side_sel: "t00001".into(),
                        open_bools: vec![],
                        ppage: "p000".into(),
                    }, core_map)),
                    sections_arcs: None,
                    shared_core: None,
                    shared_inv: None,
                    fields: snap_map,
                    reused_projects_packed: None,
                    projects_pending: None,
                    project_page_base: Some((1, Arc::clone(&ppage))),
                    project_page_valid_until: None,
                    ns_local: json!({}),
                    reg_keep: Arc::new(vec![]),
                    defer_snap: true,
                };
                let tp = Instant::now();
                let sf = finish_deferred_pack(&cm_mutex, plan_pack);
                total_us += tp.elapsed().as_secs_f64() * 1e6;
                std::hint::black_box(sf);
            }
            total_us / (iters as f64 * 1000.0)
        });

        eprintln!(
            "BENCH_13K8_DELTA_PLAN_SECTIONS_HYDRATE (109p, {}t, {}r, {}s):\n  \
             view.delta (deep 1-thread change) = {delta_ms:.3}ms (ops={})\n  \
             present.sidebar.plan              = {plan_ms:.3}ms\n  \
             present.unified.projects          = {projs_ms:.3}ms\n  \
             present.unified.hydrate           = {hydrate_ms:.3}ms\n  \
             present.sections                  = {sections_ms:.3}ms\n  \
             present.unified.pack              = {pack_ms:.3}ms",
            st.threads.len(),
            st.rooms_nav.len(),
            st.settings.len(),
            ops0.len(),
        );
    }

    #[test]
    #[ignore]
    fn bench_live_scale_sections_projects_hydrate_jump() {
        let _guard = super::super::sections::proj_row_cache_test_lock();
        use std::time::Instant;
        let now_s: u64 = 1_780_000_000;
        let mut st = State::new();
        // Live-scale distribution: 111 projects, 3,426 visible non-run project threads
        // (2,383 in p000, 1,043 across p001..p110; 3,325 Completed, 59 Interrupted, 18 Idle,
        // 13 Failed, 11 Running) + hidden runs/chats/deleted subthreads = 14,421 total threads,
        // 201,132 settings, 277 rooms (8 active + 5 paused live swarms, 214 ended/stopped swarms,
        // 50 regular rooms), sidebar.attention = off, sidebar.view = projects.
        let n_projs = 111usize;
        for pi in 0..n_projs {
            let pid = format!("p{pi:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:03}"),"root":format!("/home/user/proj-{pi:03}"),"at":now_s - 86_400 * (pi as u64 + 1)}));
            st.apply(&json!({"$":"SettingSet","key":format!("project.pick.{pid}"),"value":"cpu blue","at":now_s - 1000}));
            if pi < 12 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(now_s - 100 * pi as u64).to_string(),"at":now_s - 100}));
            }
            // Fold half of the bench projects (excluding p000 which holds selected)
            if pi >= 4 && pi < 10 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.fold.{pid}"),"value":(now_s - 50).to_string(),"at":now_s - 50}));
            }
        }
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s - 500}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.view","value":"projects","at":now_s - 500}));

        // 3,426 visible non-run project threads: 2,383 in p000, 1,043 across p001..p110
        let mut vis_ids: Vec<String> = Vec::with_capacity(3_426);
        for ti in 0..3_426usize {
            let pi = if ti < 2_383 { 0 } else { 1 + ((ti - 2_383) % (n_projs - 1)) };
            let pid = format!("p{pi:03}");
            let tid = format!("v{ti:05}");
            let at = now_s.saturating_sub(30 * (ti as u64 + 1) + (pi as u64) * 600);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Task {ti} in {pid}"),"at":at}));
            if ti < 11 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now_s - 10 - ti as u64}));
            } else if ti < 11 + 13 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"failed","at":now_s - 60 - ti as u64}));
            } else if ti < 11 + 13 + 18 {
                // Idle
            } else if ti < 11 + 13 + 18 + 59 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"interrupted","at":now_s - 300 - ti as u64}));
                if ti >= 50 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":now_s - 200}));
                }
            } else {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
                if ti >= 120 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
                }
            }
            vis_ids.push(tid);
        }
        // 300 CHATS
        for ci in 0..300usize {
            let tid = format!("chat{ci:04}");
            let at = now_s.saturating_sub(300 * (ci as u64 + 1));
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"chats","title":format!("Chat {ci}"),"at":at}));
            if ci >= 10 {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
            }
        }
        // 10,695 hidden runs + swarm members to reach 14,421 total threads
        let mut swarm_member_ids: Vec<String> = Vec::new();
        for si in 0..104usize {
            let tid = format!("swm{si:04}");
            let pid = format!("p{:03}", si % 8);
            let at = now_s.saturating_sub(20 + si as u64);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Swarm member {si}"),"at":at}));
            if si < 40 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now_s - 5}));
            } else {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
            }
            swarm_member_ids.push(tid);
        }
        for ri in 0..(14_421 - 3_426 - 300 - 104) {
            let tid = format!("run-{ri:05}");
            let pid = format!("p{:03}", ri % n_projs);
            let at = now_s.saturating_sub(1000 + ri as u64);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Run {ri}"),"at":at}));
            st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
        }
        // 277 rooms: 8 active live swarms + 5 paused live swarms + 214 ended/stopped swarms + 50 normal rooms
        for ri in 0..8usize {
            let rid = format!("sw_act_{ri:02}");
            let pid = format!("p{ri:03}");
            let members: String = swarm_member_ids[ri * 8..(ri + 1) * 8].iter().map(|t| format!("thread:{t}")).collect::<Vec<_>>().join("\n");
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Active Swarm {ri}"),"kind":"swarm","project":pid,"state":"active","members":members,"at":now_s - 30 - ri as u64}));
        }
        for ri in 0..5usize {
            let rid = format!("sw_pau_{ri:02}");
            let pid = format!("p{:03}", ri % 8);
            let members: String = swarm_member_ids[64 + ri * 8..64 + (ri + 1) * 8].iter().map(|t| format!("thread:{t}")).collect::<Vec<_>>().join("\n");
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Paused Swarm {ri}"),"kind":"swarm","project":pid,"state":"paused","members":members,"at":now_s - 120 - ri as u64}));
        }
        for ri in 0..214usize {
            let rid = format!("sw_end_{ri:03}");
            let pid = format!("p{:03}", ri % n_projs);
            let state = if ri % 2 == 0 { "done" } else { "stopped" };
            let at = now_s.saturating_sub(if ri < 20 { 600 * (ri as u64 + 1) } else { 86_400 * 5 + ri as u64 * 100 });
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Ended Swarm {ri}"),"kind":"swarm","project":pid,"state":state,"members":format!("thread:{}", vis_ids[ri % 50]),"at":at}));
        }
        for ri in 0..50usize {
            let rid = format!("rm_{ri:02}");
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Room {ri}"),"kind":"room","project":"p000","state":"active","threads":[],"at":now_s - 5000}));
        }
        // 11 bots
        for bi in 0..11usize {
            let bid = format!("b{bi:02}");
            st.apply(&json!({"$":"BotSet","id":bid,"name":format!("Bot {bi}"),"project":"p000","at":now_s - 100}));
        }
        // Pad settings to ~201,132
        while st.settings.len() < 201_132 {
            let idx = st.settings.len();
            st.settings.insert(format!("tok.t.noise{idx:06}"), "1234".to_string());
        }
        st.rebuild_pebble_index();

        let far_vec: Vec<(String, &State)> = vec![];
        let empty_far = HashMap::new();
        let empty_marks = HashMap::new();
        let empty_rows = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, here: "", rows: &empty_rows };

        let merged_init = merged_with(&st, &far_vec, &un, None, &[]);
        let cached_merged = super::super::merged::CachedMerged::from_merged(&merged_init, &st, &far_vec);
        let _ = cached_merged.hydrate(&st, &far_vec);

        let iters = 30usize;
        // 1. present.unified.hydrate
        let t_hyd = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(cached_merged.hydrate(&st, &far_vec));
        }
        let hydrate_ms = t_hyd.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 2. present.sections (jump cached vs jump uncached)
        let merged = cached_merged.hydrate(&st, &far_vec);
        let sec_open: HashSet<String> = HashSet::new();
        let sc = super::super::sections::Ctx { hub: "h1", now: now_s, query: "", open: &sec_open, selected: "v00000" };
        let _ = super::super::sections::build_and_jump_cached_with_chats(&st, &merged, &Value::Null, &sc, Some(Value::Null), Some(Value::Null), None);
        let t_sec_jcached = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_chats(&st, &merged, &Value::Null, &sc, Some(Value::Null), Some(Value::Null), None));
        }
        let sections_jcached_ms = t_sec_jcached.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t_sec_jmiss = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_chats(&st, &merged, &Value::Null, &sc, None, Some(Value::Null), None));
        }
        let sections_plus_jump_ms = t_sec_jmiss.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let jump_ms = (sections_plus_jump_ms - sections_jcached_ms).max(0.0);

        // 2b. Sub-phase breakdown of present.sections
        super::super::sections::profile_sections_phases(&st, &merged, &sc, iters);

        // 3. End-to-end present.unified + view.delta on live-swarm churn (SidebarSnapCache miss, plan_rev/tree_rev unchanged)
        let cache = std::sync::Mutex::new(RecentCache::default());
        let reg_keep = Arc::new(Vec::<super::super::merged::RegProject>::new());
        let mirrors = crate::mirror::Mirrors::default();
        mirrors.set_here("local");
        let req = json!({
            "action": "",
            "value": "",
            "hub": "h1",
            "now": now_s * 1000,
            "generation": "1",
            "epoch": "1",
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "target": {"kind": "thread", "id": "v00000"},
            "session": {"sel": "v00000", "open": {}, "drafts": {}, "rid": 1},
            "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
            "page": {"thread": "v00000", "rows": [], "before": 0, "hasMore": false},
            "hubInfo": {"models": "[]", "modelsProbedHere": true},
            "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
        });
        let make_wk = |s: &State| WorldKey {
            st: StateStamp {
                ptr: s as *const State as usize,
                sidebar_rev: s.sidebar_rev,
                projects: s.projects.len(),
                threads: s.threads.len(),
                rooms_nav: s.rooms_nav.len(),
                bots_nav: s.bots_nav.len(),
            },
            far: vec![],
            mirrors_gen: mirrors.generation(),
            registry_fp: 0,
            roots_gen: 0,
            hw_gen: 0,
        };
        let run_present = |s: &State, cm: &super::super::merged::CachedMerged| {
            let wk = make_wk(s);
            let env = ViewEnv {
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg_keep),
                mirrors: Some(&mirrors),
                cached_merged: Some(cm),
                defer_snap: true,
                defer_post_state: false,
                ..ViewEnv::default()
            };
            recent_unified_with_merged_env_presented(s, &far_vec, &un, None, &req, env).unwrap()
        };
        // Warm caches
        let mut prev_pr = run_present(&st, &cached_merged);
        let mut total_unified_ms = 0.0f64;
        let mut total_delta_ms = 0.0f64;
        let mut last_ops = 0usize;
        for i in 0..iters {
            // Simulate a live swarm member TurnChanged (bumps sidebar_rev, NOT plan_rev/tree_rev/join_rev)
            let state_str = if i % 2 == 0 { "completed" } else { "running" };
            st.apply(&json!({"$":"TurnChanged","thread":"swm0000","state":state_str,"at":now_s + 1 + i as u64}));
            let t0 = Instant::now();
            let pr = run_present(&st, &cached_merged);
            total_unified_ms += t0.elapsed().as_secs_f64() * 1000.0;

            let old_body = json!({"shown": prev_pr.value["shown"], "session": prev_pr.value["session"]});
            let new_body = json!({"shown": pr.value["shown"], "session": pr.value["session"]});
            let ctx = crate::delta::SnapDiffCtx {
                old_snap: prev_pr.snap.as_deref(),
                new_snap: pr.snap.as_deref(),
                old_bots_in_body: prev_pr.snap_bots_in_body,
                new_bots_in_body: pr.snap_bots_in_body,
                skip_inv: prev_pr.snap.as_ref().zip(pr.snap.as_ref()).is_some_and(|(a, b)| a.inv_id != 0 && a.inv_id == b.inv_id),
                old_usage: prev_pr.usage.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_usage: pr.usage.as_ref().map(|(id, v)| (*id, v.as_ref())),
                ..Default::default()
            };
            let t1 = Instant::now();
            let ops = crate::delta::diff_with_snaps(&old_body, &new_body, &ctx).unwrap();
            total_delta_ms += t1.elapsed().as_secs_f64() * 1000.0;
            last_ops = ops.len();
            prev_pr = pr;
        }
        let unified_ms = total_unified_ms / iters as f64;
        let delta_ms = total_delta_ms / iters as f64;

        // 4. Compare present.sections on:
        //    (i) 1-project non-swarm dirty (common ~87.5% case),
        //    (ii) live-swarm churn (0 non-swarm projects dirty),
        //    (iii) global miss (proj_sidebar_global_rev bump, all projects dirty),
        //    (iv) pre-2932 baseline (proj_row_cache disabled),
        //    both with default sidebar (`sec:all` closed) and `sec:all` open (all 111 projects).
        let mut sec_open_all: HashSet<String> = HashSet::new();
        sec_open_all.insert("sec:all".to_string());
        let mut bench_now = now_s + 200;
        let mut bench_sections_case = |st: &mut State, open_set: &HashSet<String>, mode: &str| -> f64 {
            let mut sum_ms = 0.0f64;
            // Warm twice (arm scope + populate cache under 2-hit admission)
            for _ in 0..2 {
                let m = cached_merged.hydrate(st, &far_vec);
                let c = super::super::sections::Ctx { hub: "h1", now: bench_now, query: "", open: open_set, selected: "v00000" };
                let _ = super::super::sections::build_and_jump_cached_with_chats(st, &m, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None);
            }
            for i in 0..iters {
                bench_now += 1;
                match mode {
                    "1proj" => {
                        let s = if i % 2 == 0 { "completed" } else { "running" };
                        st.apply(&json!({"$":"TurnChanged","thread":"v02384","state":s,"at":bench_now}));
                    }
                    "swarm" => {
                        let s = if i % 2 == 0 { "completed" } else { "running" };
                        st.apply(&json!({"$":"TurnChanged","thread":"swm0000","state":s,"at":bench_now}));
                    }
                    "global" => {
                        st.proj_sidebar_global_rev = st.proj_sidebar_global_rev.wrapping_add(1);
                    }
                    "pre2932" => {
                        let s = if i % 2 == 0 { "completed" } else { "running" };
                        st.apply(&json!({"$":"TurnChanged","thread":"v02384","state":s,"at":bench_now}));
                    }
                    _ => {}
                }
                let m = cached_merged.hydrate(st, &far_vec);
                let c = super::super::sections::Ctx { hub: "h1", now: bench_now, query: "", open: open_set, selected: "v00000" };
                let t0 = Instant::now();
                std::hint::black_box(super::super::sections::build_and_jump_cached_with_chats(st, &m, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None));
                sum_ms += t0.elapsed().as_secs_f64() * 1000.0;
            }
            sum_ms / iters as f64
        };
        super::super::sections::set_proj_row_cache_disabled(false);
        super::super::sections::clear_proj_row_cache();
        let sec_def_1proj = bench_sections_case(&mut st, &sec_open, "1proj");
        let sec_def_swarm = bench_sections_case(&mut st, &sec_open, "swarm");
        let sec_def_global = bench_sections_case(&mut st, &sec_open, "global");
        super::super::sections::set_proj_row_cache_disabled(true);
        let sec_def_pre = bench_sections_case(&mut st, &sec_open, "pre2932");

        super::super::sections::set_proj_row_cache_disabled(false);
        super::super::sections::clear_proj_row_cache();
        let sec_all_1proj = bench_sections_case(&mut st, &sec_open_all, "1proj");
        let sec_all_swarm = bench_sections_case(&mut st, &sec_open_all, "swarm");
        let sec_all_global = bench_sections_case(&mut st, &sec_open_all, "global");
        super::super::sections::set_proj_row_cache_disabled(true);
        let sec_all_pre = bench_sections_case(&mut st, &sec_open_all, "pre2932");
        super::super::sections::set_proj_row_cache_disabled(false);

        // 5. End-to-end present.unified on-lock (`defer_post_state=true`) vs off-lock pack
        //    on 1-project non-swarm dirty (projects cache miss) vs swarm churn (projects cache hit).
        let mut onlock_1proj_ms = 0.0f64;
        let mut pack_1proj_ms = 0.0f64;
        let mut onlock_swarm_ms = 0.0f64;
        let mut pack_swarm_ms = 0.0f64;
        let run_deferred = |s: &State, cm: &super::super::merged::CachedMerged| -> (f64, f64) {
            let wk = make_wk(s);
            let env = ViewEnv {
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg_keep),
                mirrors: Some(&mirrors),
                cached_merged: Some(cm),
                defer_snap: true,
                defer_post_state: true,
                ..ViewEnv::default()
            };
            let t0 = Instant::now();
            let (mut pr, deferred_pack) = recent_unified_with_merged_env_presented_inner(s, &far_vec, &un, None, &req, env).unwrap();
            let d_onlock = t0.elapsed().as_secs_f64() * 1000.0;
            let t1 = Instant::now();
            if let Some(dp) = deferred_pack {
                pr.snap = finish_deferred_pack(&cache, dp);
            }
            std::hint::black_box(&pr);
            let d_pack = t1.elapsed().as_secs_f64() * 1000.0;
            (d_onlock, d_pack)
        };
        let _ = run_deferred(&st, &cached_merged);
        for i in 0..iters {
            let s = if i % 2 == 0 { "completed" } else { "running" };
            st.apply(&json!({"$":"TurnChanged","thread":"v02384","state":s,"at":now_s + 500 + i as u64}));
            let (ol, pk) = run_deferred(&st, &cached_merged);
            onlock_1proj_ms += ol;
            pack_1proj_ms += pk;
        }
        for i in 0..iters {
            let s = if i % 2 == 0 { "completed" } else { "running" };
            st.apply(&json!({"$":"TurnChanged","thread":"swm0000","state":s,"at":now_s + 600 + i as u64}));
            let (ol, pk) = run_deferred(&st, &cached_merged);
            onlock_swarm_ms += ol;
            pack_swarm_ms += pk;
        }
        onlock_1proj_ms /= iters as f64;
        pack_1proj_ms /= iters as f64;
        onlock_swarm_ms /= iters as f64;
        pack_swarm_ms /= iters as f64;

        eprintln!(
            "BENCH_LIVE_SCALE (111p, {}t, {}r, {}s, p000=2383t, attention=off):\n  \
             present.unified.hydrate            = {hydrate_ms:.3}ms\n  \
             present.sections (jump cached)     = {sections_jcached_ms:.3}ms\n  \
             present.sections + present.jump    = {sections_plus_jump_ms:.3}ms (jump ~{jump_ms:.3}ms)\n  \
             e2e present.unified (swarm churn)  = {unified_ms:.3}ms\n  \
             e2e view.delta (swarm churn)       = {delta_ms:.3}ms (ops={last_ops})\n  \
             [sections default] 1proj={sec_def_1proj:.3}ms swarm={sec_def_swarm:.3}ms global={sec_def_global:.3}ms pre2932={sec_def_pre:.3}ms\n  \
             [sections sec:all] 1proj={sec_all_1proj:.3}ms swarm={sec_all_swarm:.3}ms global={sec_all_global:.3}ms pre2932={sec_all_pre:.3}ms\n  \
             [deferred e2e 1proj] on-lock={onlock_1proj_ms:.3}ms off-lock-pack={pack_1proj_ms:.3}ms\n  \
             [deferred e2e swarm] on-lock={onlock_swarm_ms:.3}ms off-lock-pack={pack_swarm_ms:.3}ms",
            st.threads.len(),
            st.rooms_nav.len(),
            st.settings.len(),
        );
    }

    #[test]
    #[ignore]
    fn bench_sidebar_sections_jump_projects_far_scale() {
        let _guard = super::super::sections::proj_row_cache_test_lock();
        use std::time::Instant;
        let now_s: u64 = 1_780_000_000;
        let mut st = State::new();
        // Live-scale 2026-12-27 audit distribution:
        // 111 projects, ~14,790 threads (2,500 visible in p000 mega-project, 1,100 across p001..p110,
        // 300 chats, 16 live swarm members, ~10,874 runs), 225 swarms (2 live in p000 + 223 ended),
        // 55 normal rooms, ~120k settings, plus a non-empty far mirror state.
        let n_projs = 111usize;
        for pi in 0..n_projs {
            let pid = format!("p{pi:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:03}"),"root":format!("/home/user/proj-{pi:03}"),"at":now_s - 86_400 * (pi as u64 + 1)}));
            st.apply(&json!({"$":"SettingSet","key":format!("project.pick.{pid}"),"value":"cpu blue","at":now_s - 1000}));
            if pi < 12 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(now_s - 100 * pi as u64).to_string(),"at":now_s - 100}));
            }
            if pi >= 4 && pi < 10 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.fold.{pid}"),"value":(now_s - 50).to_string(),"at":now_s - 50}));
            }
        }
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s - 500}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.view","value":"projects","at":now_s - 500}));

        let mut vis_ids: Vec<String> = Vec::with_capacity(3_600);
        for ti in 0..3_600usize {
            let pi = if ti < 2_500 { 0 } else { 1 + ((ti - 2_500) % (n_projs - 1)) };
            let pid = format!("p{pi:03}");
            let tid = format!("v{ti:05}");
            let at = now_s.saturating_sub(30 * (ti as u64 + 1) + (pi as u64) * 600);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Task {ti} in {pid}"),"at":at}));
            if ti < 8 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now_s - 10 - ti as u64}));
            } else if ti < 20 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"failed","at":now_s - 60 - ti as u64}));
            } else if ti < 40 {
                // Idle
            } else if ti < 100 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"interrupted","at":now_s - 300 - ti as u64}));
                if ti >= 60 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":now_s - 200}));
                }
            } else {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
                if ti >= 130 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
                }
            }
            vis_ids.push(tid);
        }
        for ci in 0..300usize {
            let tid = format!("chat{ci:04}");
            let at = now_s.saturating_sub(300 * (ci as u64 + 1));
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"chats","title":format!("Chat {ci}"),"at":at}));
            if ci >= 10 {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
            }
        }
        let mut swarm_member_ids: Vec<String> = Vec::new();
        for si in 0..16usize {
            let tid = format!("swm{si:04}");
            let at = now_s.saturating_sub(20 + si as u64);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p000","title":format!("Swarm member {si}"),"at":at}));
            if si < 6 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now_s - 5}));
            } else {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
            }
            swarm_member_ids.push(tid);
        }
        for ri in 0..(14_790 - 3_600 - 300 - 16) {
            let tid = format!("run-{ri:05}");
            let pid = format!("p{:03}", ri % n_projs);
            let at = now_s.saturating_sub(1000 + ri as u64);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Run {ri}"),"at":at}));
            st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
        }
        // 2 live swarms in p000
        for ri in 0..2usize {
            let rid = format!("sw_live_{ri:02}");
            let members: String = swarm_member_ids[ri * 8..(ri + 1) * 8].iter().map(|t| format!("thread:{t}")).collect::<Vec<_>>().join("\n");
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Live Swarm {ri}"),"kind":"swarm","project":"p000","state":"active","members":members,"at":now_s - 30 - ri as u64}));
        }
        // 223 ended swarms across projects
        for ri in 0..223usize {
            let rid = format!("sw_end_{ri:03}");
            let pid = format!("p{:03}", ri % n_projs);
            let state = if ri % 2 == 0 { "done" } else { "stopped" };
            let at = now_s.saturating_sub(if ri < 20 { 600 * (ri as u64 + 1) } else { 86_400 * 5 + ri as u64 * 100 });
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Ended Swarm {ri}"),"kind":"swarm","project":pid,"state":state,"members":format!("thread:{}", vis_ids[ri % 50]),"at":at}));
        }
        for ri in 0..55usize {
            let rid = format!("rm_{ri:02}");
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Room {ri}"),"kind":"room","project":"p000","state":"active","threads":[],"at":now_s - 5000}));
        }
        while st.settings.len() < 120_000 {
            let idx = st.settings.len();
            st.settings.insert(format!("tok.t.noise{idx:06}"), "1234".to_string());
        }
        st.rebuild_pebble_index();

        // Build a non-empty far peer mirror (5 projects, 40 threads, 1 live swarm + 5 ended swarms)
        let mut far_st = State::new();
        for fi in 0..5usize {
            let pid = format!("fp{fi:02}");
            far_st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Far Project {fi:02}"),"root":format!("/home/user/far-{fi:02}"),"at":now_s - 86_400 * (fi as u64 + 1)}));
            for ti in 0..8usize {
                let tid = format!("far~ft{fi:02}_{ti:02}");
                far_st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Far task {fi}-{ti}"),"at":now_s - 1000 - (fi * 10 + ti) as u64}));
                far_st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":now_s - 900 - (fi * 10 + ti) as u64}));
            }
        }
        far_st.apply(&json!({"$":"RoomSet","id":"far_sw_live","name":"Far Live Swarm","kind":"swarm","project":"fp00","state":"active","members":"thread:far~ft00_00","at":now_s - 45}));
        for ri in 0..5usize {
            far_st.apply(&json!({"$":"RoomSet","id":format!("far_sw_end_{ri}"),"name":format!("Far Ended {ri}"),"kind":"swarm","project":format!("fp{:02}", ri % 5),"state":"done","members":"thread:far~ft00_01","at":now_s - 86_400 * 3 - ri as u64 * 100}));
        }
        far_st.rebuild_pebble_index();

        let far_vec: Vec<(String, &State)> = vec![("peer1".to_string(), &far_st)];
        let empty_far = HashMap::new();
        let mut marks = HashMap::new();
        marks.insert("peer1".to_string(), crate::mirror::mark_of("peer1", false));
        let empty_rows = HashMap::new();
        let un = Unified { far: &empty_far, marks: &marks, here: "local", rows: &empty_rows };

        let merged_init = merged_with(&st, &far_vec, &un, None, &[]);
        let cached_merged = super::super::merged::CachedMerged::from_merged(&merged_init, &st, &far_vec);
        let iters = 25usize;

        // 1. present.unified (with non-empty far) on live-swarm churn in p000
        let cache = std::sync::Mutex::new(RecentCache::default());
        let reg_keep = Arc::new(Vec::<super::super::merged::RegProject>::new());
        let mirrors = crate::mirror::Mirrors::default();
        mirrors.set_here("local");
        let req = json!({
            "action": "",
            "value": "",
            "hub": "h1",
            "now": now_s * 1000,
            "generation": "1",
            "epoch": "1",
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "target": {"kind": "thread", "id": "v00000"},
            "session": {"sel": "v00000", "open": {}, "drafts": {}, "rid": 1},
            "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
            "page": {"thread": "v00000", "rows": [], "before": 0, "hasMore": false},
            "hubInfo": {"models": "[]", "modelsProbedHere": true},
            "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
        });
        let make_wk = |s: &State| WorldKey {
            st: StateStamp {
                ptr: s as *const State as usize,
                sidebar_rev: s.sidebar_rev,
                projects: s.projects.len(),
                threads: s.threads.len(),
                rooms_nav: s.rooms_nav.len(),
                bots_nav: s.bots_nav.len(),
            },
            far: vec![(
                "peer1".to_string(),
                StateStamp {
                    ptr: &far_st as *const State as usize,
                    sidebar_rev: far_st.sidebar_rev,
                    projects: far_st.projects.len(),
                    threads: far_st.threads.len(),
                    rooms_nav: far_st.rooms_nav.len(),
                    bots_nav: far_st.bots_nav.len(),
                },
            )],
            mirrors_gen: mirrors.generation(),
            registry_fp: 0,
            roots_gen: 0,
            hw_gen: 0,
        };
        let run_deferred = |s: &State, cm: &super::super::merged::CachedMerged| -> (f64, f64) {
            let wk = make_wk(s);
            let env = ViewEnv {
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg_keep),
                mirrors: Some(&mirrors),
                cached_merged: Some(cm),
                defer_snap: true,
                defer_post_state: true,
                ..ViewEnv::default()
            };
            let t0 = Instant::now();
            let (mut pr, dp) = recent_unified_with_merged_env_presented_inner(s, &far_vec, &un, None, &req, env).unwrap();
            let d0 = t0.elapsed().as_secs_f64() * 1000.0;
            let t1 = Instant::now();
            if let Some(dp) = dp {
                pr.snap = finish_deferred_pack(&cache, dp);
            }
            std::hint::black_box(&pr);
            let d1 = t1.elapsed().as_secs_f64() * 1000.0;
            (d0, d1)
        };
        // Warm twice
        let _ = run_deferred(&st, &cached_merged);
        let _ = run_deferred(&st, &cached_merged);
        let mut far_swarm_onlock_ms = 0.0f64;
        let mut far_swarm_pack_ms = 0.0f64;
        for i in 0..iters {
            let s = if i % 2 == 0 { "completed" } else { "running" };
            st.apply(&json!({"$":"TurnChanged","thread":"swm0000","state":s,"at":now_s + 10 + i as u64}));
            let (ol, pk) = run_deferred(&st, &cached_merged);
            far_swarm_onlock_ms += ol;
            far_swarm_pack_ms += pk;
        }
        far_swarm_onlock_ms /= iters as f64;
        far_swarm_pack_ms /= iters as f64;

        // 2. present.sections: swarm-only update on p000 + 1-project dirty update on 2,500-thread p000
        let sec_open: HashSet<String> = HashSet::new();
        super::super::sections::set_proj_row_cache_disabled(false);
        super::super::sections::clear_proj_row_cache();
        let mut bench_now = now_s + 100;
        for _ in 0..2 {
            let (mut m, def) = cached_merged.hydrate_lazy(&st, &far_vec);
            let ls = super::super::sections::LazySource { cm: &cached_merged, deferred: &def };
            let c = super::super::sections::Ctx { hub: "h1", now: bench_now, query: "", open: &sec_open, selected: "v00000" };
            let _ = super::super::sections::build_and_jump_cached_with_page_lazy_far(&st, &far_vec, &mut m, ls, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null), None);
        }
        let mut sec_swarm_p000_ms = 0.0f64;
        for i in 0..iters {
            bench_now += 1;
            let s = if i % 2 == 0 { "completed" } else { "running" };
            st.apply(&json!({"$":"TurnChanged","thread":"swm0000","state":s,"at":bench_now}));
            let (mut m, def) = cached_merged.hydrate_lazy(&st, &far_vec);
            let ls = super::super::sections::LazySource { cm: &cached_merged, deferred: &def };
            let c = super::super::sections::Ctx { hub: "h1", now: bench_now, query: "", open: &sec_open, selected: "v00000" };
            let t0 = Instant::now();
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_page_lazy_far(&st, &far_vec, &mut m, ls, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null), None));
            sec_swarm_p000_ms += t0.elapsed().as_secs_f64() * 1000.0;
        }
        sec_swarm_p000_ms /= iters as f64;

        let mut sec_dirty_p000_ms = 0.0f64;
        for i in 0..iters {
            bench_now += 1;
            let s = if i % 2 == 0 { "completed" } else { "running" };
            st.apply(&json!({"$":"TurnChanged","thread":"v00010","state":s,"at":bench_now}));
            let (mut m, def) = cached_merged.hydrate_lazy(&st, &far_vec);
            let ls = super::super::sections::LazySource { cm: &cached_merged, deferred: &def };
            let c = super::super::sections::Ctx { hub: "h1", now: bench_now, query: "", open: &sec_open, selected: "v00000" };
            let t0 = Instant::now();
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_page_lazy_far(&st, &far_vec, &mut m, ls, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null), None));
            sec_dirty_p000_ms += t0.elapsed().as_secs_f64() * 1000.0;
        }
        sec_dirty_p000_ms /= iters as f64;

        // 3. present.jump (warm rebuild at JUMP=600)
        let c_jump = super::super::sections::Ctx { hub: "h1", now: bench_now, query: "", open: &sec_open, selected: "v00000" };
        // Warm once
        {
            let (mut m_w, def_w) = cached_merged.hydrate_lazy(&st, &far_vec);
            let ls_w = super::super::sections::LazySource { cm: &cached_merged, deferred: &def_w };
            let _ = super::super::sections::build_and_jump_cached_with_page_lazy_far(&st, &far_vec, &mut m_w, ls_w, &Value::Null, &c_jump, Some(Value::Null), Some(Value::Null), Some(Value::Null), None);
        }
        let mut sec_no_jump_ms = 0.0f64;
        for _ in 0..iters {
            let (mut m_j, def_j) = cached_merged.hydrate_lazy(&st, &far_vec);
            let ls_j = super::super::sections::LazySource { cm: &cached_merged, deferred: &def_j };
            let t0 = Instant::now();
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_page_lazy_far(&st, &far_vec, &mut m_j, ls_j, &Value::Null, &c_jump, Some(Value::Null), Some(Value::Null), Some(Value::Null), None));
            sec_no_jump_ms += t0.elapsed().as_secs_f64() * 1000.0;
        }
        sec_no_jump_ms /= iters as f64;

        let mut sec_with_jump_ms = 0.0f64;
        for _ in 0..iters {
            let (mut m_j, def_j) = cached_merged.hydrate_lazy(&st, &far_vec);
            let ls_j = super::super::sections::LazySource { cm: &cached_merged, deferred: &def_j };
            let t0 = Instant::now();
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_page_lazy_far(&st, &far_vec, &mut m_j, ls_j, &Value::Null, &c_jump, None, Some(Value::Null), Some(Value::Null), None));
            sec_with_jump_ms += t0.elapsed().as_secs_f64() * 1000.0;
        }
        sec_with_jump_ms /= iters as f64;
        let jump_only_ms = (sec_with_jump_ms - sec_no_jump_ms).max(0.0);

        // 4. present.sidebar.plan (1-project dirty update on 2,500-thread p000 with subthread)
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.v00011","value":"v00010","at":bench_now}));
        let plan_open: HashSet<String> = HashSet::new();
        let opts_warm = crate::sidebar::Opts { hub: "h1", now: bench_now, selected: "v00000", open: &plan_open, older_open: false, query: "" };
        let _ = crate::sidebar::plan_for_mode(&st, &opts_warm, false);
        let mut plan_dirty_p000_ms = 0.0f64;
        for i in 0..iters {
            bench_now += 1;
            st.apply(&json!({"$":"ThreadPinned","id":"v00012","pinned":i % 2 == 0,"at":bench_now}));
            let opts = crate::sidebar::Opts { hub: "h1", now: bench_now, selected: "v00000", open: &plan_open, older_open: false, query: "" };
            let t0 = Instant::now();
            std::hint::black_box(crate::sidebar::plan_for_mode(&st, &opts, false));
            plan_dirty_p000_ms += t0.elapsed().as_secs_f64() * 1000.0;
        }
        plan_dirty_p000_ms /= iters as f64;

        eprintln!(
            "BENCH_SIDEBAR_FAR_SCALE (111p+5far, {}t, {}r, {}s, p000=2500t, 2live+223ended):\n  \
             [e2e far+swarm]  on-lock={far_swarm_onlock_ms:.3}ms  off-lock-pack={far_swarm_pack_ms:.3}ms\n  \
             [sections p000]  swarm-only={sec_swarm_p000_ms:.3}ms  1proj-dirty={sec_dirty_p000_ms:.3}ms\n  \
             [jump JUMP=600]  no-jump={sec_no_jump_ms:.3}ms  with-jump={sec_with_jump_ms:.3}ms  jump-delta={jump_only_ms:.3}ms\n  \
             [sidebar.plan]   1proj-dirty(p000=2500t)={plan_dirty_p000_ms:.3}ms",
            st.threads.len(),
            st.rooms_nav.len(),
            st.settings.len(),
        );
    }

    #[test]
    fn projects_cache_swarm_patch_matches_cold_with_far_mirror() {
        let _cache_guard = super::super::sections::proj_row_cache_test_lock();
        let now_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Local One","root":"/home/user/p1","at":now_s - 5000}));
        st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Local Two","root":"/home/user/p2","at":now_s - 4000}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":now_s - 200}));
        st.apply(&json!({"$":"ThreadCreated","id":"swm1","project":"p1","title":"Swarm worker","at":now_s - 100}));
        st.apply(&json!({"$":"TurnChanged","thread":"swm1","state":"running","at":now_s - 50}));
        st.apply(&json!({"$":"RoomSet","id":"sw1","name":"Local Swarm","kind":"swarm","project":"p1","state":"active","members":"thread:swm1","at":now_s - 40}));
        st.rebuild_pebble_index();

        let mut far_st = State::new();
        far_st.apply(&json!({"$":"ProjectCreated","id":"fp1","title":"Far One","root":"/home/user/fp1","at":now_s - 3000}));
        far_st.apply(&json!({"$":"ThreadCreated","id":"peer1~ft1","project":"fp1","title":"Far T1","at":now_s - 150}));
        far_st.apply(&json!({"$":"RoomSet","id":"far_sw1","name":"Far Swarm","kind":"swarm","project":"fp1","state":"active","members":"thread:peer1~ft1","at":now_s - 35}));
        far_st.rebuild_pebble_index();

        let far_vec: Vec<(String, &State)> = vec![("peer1".to_string(), &far_st)];
        let empty_far = HashMap::new();
        let mut marks = HashMap::new();
        marks.insert("peer1".to_string(), crate::mirror::mark_of("peer1", false));
        let empty_rows = HashMap::new();
        let un = Unified { far: &empty_far, marks: &marks, here: "local", rows: &empty_rows };

        let reg_keep = Arc::new(Vec::<super::super::merged::RegProject>::new());
        let mirrors = crate::mirror::Mirrors::default();
        mirrors.set_here("local");
        let make_req = |mpick: &str| json!({
            "action": "",
            "value": "",
            "hub": "h1",
            "now": now_s * 1000,
            "generation": "1",
            "epoch": "1",
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "target": {"kind": "thread", "id": "t1"},
            "session": {"sel": "t1", "open": {}, "drafts": if mpick.is_empty() { json!({}) } else { json!({"@machine": mpick}) }, "rid": 1},
            "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
            "page": {"thread": "t1", "rows": [], "before": 0, "hasMore": false},
            "hubInfo": {"models": "[]", "modelsProbedHere": true},
            "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
        });
        let make_wk = |s: &State| WorldKey {
            st: StateStamp { ptr: s as *const State as usize, sidebar_rev: s.sidebar_rev, projects: s.projects.len(), threads: s.threads.len(), rooms_nav: s.rooms_nav.len(), bots_nav: s.bots_nav.len() },
            far: vec![("peer1".to_string(), StateStamp { ptr: &far_st as *const State as usize, sidebar_rev: far_st.sidebar_rev, projects: far_st.projects.len(), threads: far_st.threads.len(), rooms_nav: far_st.rooms_nav.len(), bots_nav: far_st.bots_nav.len() })],
            mirrors_gen: mirrors.generation(), registry_fp: 0, roots_gen: 0, hw_gen: 0,
        };

        for mpick in ["", "@here"] {
            let cache = std::sync::Mutex::new(RecentCache::default());
            let req = make_req(mpick);
            let merged0 = merged_with(&st, &far_vec, &un, None, &[]);
            let cm0 = super::super::merged::CachedMerged::from_merged(&merged0, &st, &far_vec);
            // Warm cache
            let wk0 = make_wk(&st);
            let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, ViewEnv {
                cache: Some(&cache), world_key: Some(&wk0), reg_keep: Some(&reg_keep), mirrors: Some(&mirrors),
                cached_merged: Some(&cm0), defer_snap: true, ..ViewEnv::default()
            }).unwrap();

            // Swarm-only update on local hub: member stops running (bumps sidebar_rev, NOT plan_rev/projects_non_swarm_rev)
            st.apply(&json!({"$":"TurnChanged","thread":"swm1","state":"completed","at":now_s - 5}));
            let wk1 = make_wk(&st);
            let patched = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, ViewEnv {
                cache: Some(&cache), world_key: Some(&wk1), reg_keep: Some(&reg_keep), mirrors: Some(&mirrors),
                cached_merged: Some(&cm0), defer_snap: true, ..ViewEnv::default()
            }).unwrap();
            let cold_cache = std::sync::Mutex::new(RecentCache::default());
            let cold = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, ViewEnv {
                cache: Some(&cold_cache), world_key: Some(&wk1), reg_keep: Some(&reg_keep), mirrors: Some(&mirrors),
                cached_merged: Some(&cm0), defer_snap: false, ..ViewEnv::default()
            }).unwrap();
            let patched_projects = patched.snap.as_ref().unwrap().fields.get("projects").unwrap().into_owned();
            assert_eq!(patched_projects, cold.value["shown"]["projects"], "mpick={mpick:?}: swarm-patched projects must match cold rebuild");
            // Restore running state for next mpick iteration
            st.apply(&json!({"$":"TurnChanged","thread":"swm1","state":"running","at":now_s - 4}));
        }
    }

    #[test]
    fn sections_projects_hydrate_cache_exact_parity() {
        let _cache_guard = super::super::sections::proj_row_cache_test_lock();
        let now_s: u64 = 1_780_000_000;
        let mut st = State::new();
        for pi in 0..8usize {
            let pid = format!("p{pi:02}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Proj {pi}"),"root":format!("/home/user/proj-{pi}"),"at":now_s - 86_400 * (pi as u64 + 1)}));
            st.apply(&json!({"$":"SettingSet","key":format!("project.pick.{pid}"),"value":"cpu blue","at":now_s - 500}));
            if pi < 5 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(now_s - 100 * pi as u64).to_string(),"at":now_s - 100}));
            }
            if pi == 2 || pi == 3 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.fold.{pid}"),"value":(now_s - 50).to_string(),"at":now_s - 50}));
            }
        }
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s - 400}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.view","value":"projects","at":now_s - 400}));
        for ti in 0..80usize {
            let pi = if ti < 50 { 0 } else { 1 + (ti % 7) };
            let pid = format!("p{pi:02}");
            let tid = format!("t{ti:03}");
            let at = now_s - 30 * (ti as u64 + 1);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Work {ti}"),"at":at}));
            if ti == 0 {
                st.apply(&json!({"$":"ThreadPinned","id":tid,"pinned":true,"at":at}));
            } else if ti < 5 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now_s - 10}));
            } else if ti < 8 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"failed","at":now_s - 40}));
            } else {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
                if ti >= 15 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
                }
            }
        }
        // Live swarm + paused swarm + ended swarm
        for sm in 0..4usize {
            let tid = format!("swm{sm}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p00","title":format!("Swarm member {sm}"),"at":now_s - 20}));
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":if sm < 2 { "running" } else { "completed" },"at":now_s - 15}));
        }
        st.apply(&json!({"$":"RoomSet","id":"sw_live","name":"Live Swarm","kind":"swarm","project":"p00","state":"active","members":"thread:swm0\nthread:swm1","at":now_s - 30}));
        st.apply(&json!({"$":"RoomSet","id":"sw_pau","name":"Paused Swarm","kind":"swarm","project":"p01","state":"paused","members":"thread:swm2\nthread:swm3","at":now_s - 90}));
        st.apply(&json!({"$":"RoomSet","id":"sw_end","name":"Ended Swarm","kind":"swarm","project":"p02","state":"done","members":"thread:t020","at":now_s - 120}));
        st.rebuild_pebble_index();

        let far_vec: Vec<(String, &State)> = vec![];
        let empty_far = HashMap::new();
        let empty_marks = HashMap::new();
        let empty_rows = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, here: "", rows: &empty_rows };
        let mirrors = crate::mirror::Mirrors::default();
        mirrors.set_here("local");
        let cache = std::sync::Mutex::new(RecentCache::default());
        let reg_keep = Arc::new(Vec::<super::super::merged::RegProject>::new());

        let hydrate_presented = |pr: &crate::presenter::Presented| -> Value {
            let mut v = pr.value.clone();
            if let Some(sm) = v.get_mut("shown").and_then(Value::as_object_mut) {
                if let Some(sf) = pr.snap.as_deref() {
                    hydrate_shown_in_place(sm, sf, pr.snap_bots_in_body);
                }
            }
            v
        };

        let assert_parity = |st: &State, now_sec: u64, sel: &str, query: &str, open: Value, label: &str| {
            let merged_fresh = merged_with(st, &far_vec, &un, None, &[]);
            let cm = super::super::merged::CachedMerged::from_merged(&merged_fresh, st, &far_vec);
            let req = json!({
                "action": "",
                "value": "",
                "hub": "h1",
                "now": now_sec * 1000,
                "generation": "1",
                "epoch": "1",
                "nativeSidebar": 1,
                "nativeKey": "00112233445566778899aabbccddeeff",
                "noOverlay": true,
                "target": {"kind": "thread", "id": sel},
                "session": {"sel": sel, "open": open, "drafts": if query.is_empty() { json!({}) } else { json!({"@f.pq": query}) }, "rid": 1},
                "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
                "page": {"thread": sel, "rows": [], "before": 0, "hasMore": false},
                "hubInfo": {"models": "[]", "modelsProbedHere": true},
                "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
            });
            let wk = WorldKey {
                st: StateStamp {
                    ptr: st as *const State as usize,
                    sidebar_rev: st.sidebar_rev,
                    projects: st.projects.len(),
                    threads: st.threads.len(),
                    rooms_nav: st.rooms_nav.len(),
                    bots_nav: st.bots_nav.len(),
                },
                far: vec![],
                mirrors_gen: mirrors.generation(),
                registry_fp: 0,
                roots_gen: 0,
                hw_gen: super::super::sections::hw_cache_gen(),
            };
            // Cached path
            let env_cached = ViewEnv {
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg_keep),
                mirrors: Some(&mirrors),
                cached_merged: Some(&cm),
                defer_snap: true,
                defer_post_state: false,
                ..ViewEnv::default()
            };
            let pr_cached = recent_unified_with_merged_env_presented(st, &far_vec, &un, None, &req, env_cached).unwrap();
            let val_cached = hydrate_presented(&pr_cached);

            // Uncached reference path (clear section proj_row_cache + no RecentCache + fresh merged)
            super::super::sections::clear_proj_row_cache();
            let env_ref = ViewEnv {
                mirrors: Some(&mirrors),
                defer_snap: false,
                ..ViewEnv::default()
            };
            let pr_ref = recent_unified_with_merged_env_presented(st, &far_vec, &un, Some(&merged_fresh), &req, env_ref).unwrap();
            assert_eq!(val_cached["shown"]["projects"], pr_ref.value["shown"]["projects"], "{label}: projects mismatch");
            assert_eq!(val_cached["shown"]["sections"], pr_ref.value["shown"]["sections"], "{label}: sections mismatch");
            assert_eq!(val_cached["shown"]["jump"], pr_ref.value["shown"]["jump"], "{label}: jump mismatch");
            assert_eq!(val_cached["local"], pr_ref.value["local"], "{label}: local mismatch");
            (pr_cached, val_cached)
        };

        // 1. Initial warm (attention=off, folded + unfolded projects)
        let (pr0, v0) = assert_parity(&st, now_s, "t000", "", json!({}), "initial attention=off");

        // 2. Live swarm TurnChanged (sidebar_rev bumps, non_swarm_sidebar_rev & projects_non_swarm_rev do NOT)
        let nsr0 = st.non_swarm_sidebar_rev;
        let pnr0 = st.projects_non_swarm_rev;
        st.apply(&json!({"$":"TurnChanged","thread":"swm0","state":"completed","at":now_s + 2}));
        assert_eq!(st.non_swarm_sidebar_rev, nsr0);
        assert_eq!(st.projects_non_swarm_rev, pnr0);
        let (pr1, v1) = assert_parity(&st, now_s + 2, "t000", "", json!({}), "swarm TurnChanged");

        // Verify delta_with_snaps produces exact patch from v0 -> v1
        let old_body = json!({"shown": pr0.value["shown"], "session": pr0.value["session"]});
        let new_body = json!({"shown": pr1.value["shown"], "session": pr1.value["session"]});
        let ctx = crate::delta::SnapDiffCtx {
            old_snap: pr0.snap.as_deref(),
            new_snap: pr1.snap.as_deref(),
            old_bots_in_body: pr0.snap_bots_in_body,
            new_bots_in_body: pr1.snap_bots_in_body,
            skip_inv: pr0.snap.as_ref().zip(pr1.snap.as_ref()).is_some_and(|(a, b)| a.inv_id != 0 && a.inv_id == b.inv_id),
            ..Default::default()
        };
        let ops = crate::delta::diff_with_snaps(&old_body, &new_body, &ctx).unwrap();
        let base = json!({"shown": v0["shown"], "session": v0["session"]});
        let applied = crate::delta::apply(&ops, &base);
        assert_eq!(applied["shown"]["projects"], v1["shown"]["projects"], "delta projects parity");
        assert_eq!(applied["shown"]["sections"], v1["shown"]["sections"], "delta sections parity");

        // 3. Live swarm RoomPosted (advances nav.last)
        st.apply(&json!({"$":"RoomPosted","room":"sw_live","id":"rp1","from":"agent","text":"update","at":now_s + 5}));
        assert_eq!(st.non_swarm_sidebar_rev, nsr0);
        assert_eq!(st.projects_non_swarm_rev, pnr0);
        assert_parity(&st, now_s + 5, "t000", "", json!({}), "swarm RoomPosted");

        // 4. Advance clock past ago boundary (+90s)
        assert_parity(&st, now_s + 95, "t000", "", json!({}), "ago expiry +95s");

        // 5. Selected done thread + query non-empty + sec:all open + proj-done open
        assert_parity(&st, now_s + 95, "t025", "", json!({"sec:all": true}), "selected done thread + sec:all open");
        assert_parity(&st, now_s + 95, "t025", "Work 1", json!({}), "non-empty query");

        // 6. Toggle sidebar.attention = on
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"on","at":now_s + 100}));
        assert_parity(&st, now_s + 100, "t000", "", json!({}), "attention=on");

        // 7. Non-swarm thread rename + swarm ends (RoomSet state=done)
        st.apply(&json!({"$":"ThreadRenamed","id":"t001","title":"Renamed work","at":now_s + 105}));
        st.apply(&json!({"$":"RoomSet","id":"sw_live","name":"Live Swarm","kind":"swarm","project":"p00","state":"done","members":"thread:swm0\nthread:swm1","at":now_s + 106}));
        assert_parity(&st, now_s + 106, "t000", "", json!({}), "rename + swarm done");
    }

    #[test]
    fn per_project_row_cache_and_deferred_projects_pack_parity() {
        let _cache_guard = super::super::sections::proj_row_cache_test_lock();
        let now_s: u64 = 1_780_000_000;
        let mut st = State::new();
        for pi in 0..10usize {
            let pid = format!("p{pi:02}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Proj {pi}"),"root":format!("/home/user/proj-{pi}"),"at":now_s - 86_400 * (pi as u64 + 1)}));
            st.apply(&json!({"$":"SettingSet","key":format!("project.pick.{pid}"),"value":"cpu blue","at":now_s - 500}));
            if pi < 6 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(now_s - 100 * pi as u64).to_string(),"at":now_s - 100}));
            }
            if pi == 2 || pi == 3 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.fold.{pid}"),"value":(now_s - 50).to_string(),"at":now_s - 50}));
            }
        }
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s - 400}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.view","value":"projects","at":now_s - 400}));
        for ti in 0..40usize {
            let pi = ti % 10;
            let pid = format!("p{pi:02}");
            let tid = format!("t{ti:03}");
            let at = now_s - 30 * (ti as u64 + 1);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Work {ti}"),"at":at}));
            if ti < 10 || pi == 1 || pi == 5 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now_s - 10}));
            } else {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
            }
        }
        st.apply(&json!({"$":"ThreadCreated","id":"swm0","project":"p00","title":"Lead · worker","at":now_s - 20}));
        st.apply(&json!({"$":"TurnChanged","thread":"swm0","state":"running","at":now_s - 15}));
        st.apply(&json!({"$":"RoomSet","id":"sw_live","name":"Live Swarm","kind":"swarm","project":"p00","state":"active","members":"thread:swm0","at":now_s - 30}));
        st.rebuild_pebble_index();

        let far_vec: Vec<(String, &State)> = vec![];
        let empty_far = HashMap::new();
        let empty_marks = HashMap::new();
        let empty_rows = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, here: "", rows: &empty_rows };
        let mirrors = crate::mirror::Mirrors::default();
        mirrors.set_here("local");
        let cache = std::sync::Mutex::new(RecentCache::default());
        let reg_keep = Arc::new(Vec::<super::super::merged::RegProject>::new());

        let hydrate_presented = |pr: &crate::presenter::Presented| -> Value {
            let mut v = pr.value.clone();
            if let Some(sm) = v.get_mut("shown").and_then(Value::as_object_mut) {
                if let Some(sf) = pr.snap.as_deref() {
                    hydrate_shown_in_place(sm, sf, pr.snap_bots_in_body);
                }
            }
            v
        };

        let check_warm_parity = |st: &State, now_sec: u64, sel: &str, open: Value, defer_snap: bool, label: &str| {
            let merged_fresh = merged_with(st, &far_vec, &un, None, &[]);
            let cm = super::super::merged::CachedMerged::from_merged(&merged_fresh, st, &far_vec);
            let req = json!({
                "action": "",
                "value": "",
                "hub": "h1",
                "now": now_sec * 1000,
                "generation": "1",
                "epoch": "1",
                "nativeSidebar": 1,
                "nativeKey": "00112233445566778899aabbccddeeff",
                "noOverlay": true,
                "target": {"kind": "thread", "id": sel},
                "session": {"sel": sel, "open": open, "drafts": {}, "rid": 1},
                "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
                "page": {"thread": sel, "rows": [], "before": 0, "hasMore": false},
                "hubInfo": {"models": "[]", "modelsProbedHere": true},
                "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
            });
            let wk = WorldKey {
                st: StateStamp {
                    ptr: st as *const State as usize,
                    sidebar_rev: st.sidebar_rev,
                    projects: st.projects.len(),
                    threads: st.threads.len(),
                    rooms_nav: st.rooms_nav.len(),
                    bots_nav: st.bots_nav.len(),
                },
                far: vec![],
                mirrors_gen: mirrors.generation(),
                registry_fp: 0,
                roots_gen: 0,
                hw_gen: super::super::sections::hw_cache_gen(),
            };
            // Cached path with defer_post_state=true when defer_snap=true (exercises off-lock pack!)
            super::super::sections::set_proj_row_cache_disabled(false);
            let env_cached = ViewEnv {
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg_keep),
                mirrors: Some(&mirrors),
                cached_merged: Some(&cm),
                defer_snap,
                defer_post_state: defer_snap,
                ..ViewEnv::default()
            };
            let (mut pr_cached, deferred_pack) = recent_unified_with_merged_env_presented_inner(st, &far_vec, &un, None, &req, env_cached).unwrap();
            if let Some(dp) = deferred_pack {
                pr_cached.snap = finish_deferred_pack(&cache, dp);
            }
            let val_cached = hydrate_presented(&pr_cached);

            // Reference path WITHOUT clearing proj_row_cache (only disabling it for this call)
            super::super::sections::set_proj_row_cache_disabled(true);
            let env_ref = ViewEnv {
                mirrors: Some(&mirrors),
                defer_snap: false,
                ..ViewEnv::default()
            };
            let pr_ref = recent_unified_with_merged_env_presented(st, &far_vec, &un, Some(&merged_fresh), &req, env_ref).unwrap();
            super::super::sections::set_proj_row_cache_disabled(false);

            assert_eq!(val_cached["shown"]["projects"], pr_ref.value["shown"]["projects"], "{label}: projects mismatch");
            assert_eq!(val_cached["shown"]["sections"], pr_ref.value["shown"]["sections"], "{label}: sections mismatch");
            assert_eq!(val_cached["shown"]["jump"], pr_ref.value["shown"]["jump"], "{label}: jump mismatch");
            assert_eq!(val_cached["local"], pr_ref.value["local"], "{label}: local mismatch");
        };

        super::super::sections::clear_proj_row_cache();
        // 1. Initial warm with sec:all open (2-hit admission: 1st call arms scope, 2nd call populates per-project row cache)
        check_warm_parity(&st, now_s, "t000", json!({"sec:all": true}), true, "arm defer_snap=true");
        assert_eq!(cache.lock().unwrap().projects.len(), 1, "finish_deferred_pack must populate projects cache");
        check_warm_parity(&st, now_s, "t001", json!({"sec:all": true}), true, "populate defer_snap=true");

        // 2. Multi-client differing selected threads share proj_row_cache without wiping it
        let g0 = st.proj_sidebar_global_rev;
        check_warm_parity(&st, now_s, "t001", json!({"sec:all": true}), true, "client B selected=t001");
        check_warm_parity(&st, now_s, "t002", json!({"sec:all": true}), true, "client C selected=t002");
        check_warm_parity(&st, now_s, "t003", json!({"sec:all": true}), true, "client D selected=t003");
        assert_eq!(st.proj_sidebar_global_rev, g0);
        assert!(cache.lock().unwrap().projects.len() <= PROJECTS_CACHE_CAP, "projects cache must respect PROJECTS_CACHE_CAP=3");

        // 3. Single-project non-swarm thread change bumps ONLY p01's rev, NOT global or p02
        let p01_r0 = st.proj_sidebar_rev("p01");
        let p02_r0 = st.proj_sidebar_rev("p02");
        st.apply(&json!({"$":"ThreadRenamed","id":"t001","title":"Renamed p01 thread","at":now_s + 2}));
        assert_eq!(st.proj_sidebar_global_rev, g0, "single-project rename must not bump global rev");
        assert!(st.proj_sidebar_rev("p01") > p01_r0, "p01 rev must bump");
        assert_eq!(st.proj_sidebar_rev("p02"), p02_r0, "p02 rev must not bump");
        check_warm_parity(&st, now_s + 2, "t000", json!({"sec:all": true}), true, "1-proj rename warm parity");

        // 4. Single-project summary setting change + swarm member summary change (swarm_detail invalidation)
        st.apply(&json!({"$":"SettingSet","key":"summary.t001","value":"Wiring per-project cache","at":now_s + 3}));
        assert_eq!(st.proj_sidebar_global_rev, g0);
        check_warm_parity(&st, now_s + 3, "t000", json!({"sec:all": true}), true, "1-proj summary warm parity");
        st.apply(&json!({"$":"SettingSet","key":"summary.swm0","value":"Swarm step done","at":now_s + 4}));
        check_warm_parity(&st, now_s + 4, "t000", json!({"sec:all": true}), true, "swarm member summary warm parity");

        // 5. Cross-project move (ThreadProjectSet) bumps BOTH old and new project revs
        let p03_r0 = st.proj_sidebar_rev("p03");
        let p04_r0 = st.proj_sidebar_rev("p04");
        st.apply(&json!({"$":"ThreadProjectSet","id":"t003","project":"p04","at":now_s + 5}));
        assert!(st.proj_sidebar_rev("p03") > p03_r0);
        assert!(st.proj_sidebar_rev("p04") > p04_r0);
        check_warm_parity(&st, now_s + 5, "t000", json!({"sec:all": true}), true, "ThreadProjectSet warm parity");

        // 6. Fold/unfold + attention=on/off + non-deferred mode
        let p01_r_fold = st.proj_sidebar_rev("p01");
        st.apply(&json!({"$":"SettingSet","key":"sidebar.fold.p01","value":(now_s + 6).to_string(),"at":now_s + 6}));
        assert_eq!(st.proj_sidebar_global_rev, g0, "per-project fold setting must not bump global rev");
        assert!(st.proj_sidebar_rev("p01") > p01_r_fold, "fold setting must bump p01 proj rev");
        check_warm_parity(&st, now_s + 6, "t000", json!({"sec:all": true}), true, "fold p01 warm parity");
        check_warm_parity(&st, now_s + 6, "t000", json!({"sec:all": true}), false, "defer_snap=false parity");
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"on","at":now_s + 7}));
        check_warm_parity(&st, now_s + 7, "t000", json!({"sec:all": true}), true, "attention=on warm parity");
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s + 8}));
        check_warm_parity(&st, now_s + 8, "t000", json!({"sec:all": true}), true, "attention=off warm parity");
    }

    #[test]
    fn finish_deferred_pack_parity_and_hot_patch_benchmark() {
        let _hot_guard = crate::retained::hot_packed_test_lock();
        use std::time::Instant;
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let cm = std::sync::Mutex::new(RecentCache::default());
            let rooms_val = Arc::new(Value::Array((0..280).map(|i| json!({"id": format!("r{i}"), "name": format!("Room {i}"), "unread": i % 3})).collect()));
            let groups_val = Value::Array((0..111).map(|i| json!({"id": format!("g{i}"), "name": format!("Group {i}")})).collect());
            let jump_val = Value::Array((0..200).map(|i| json!({"kind": "thread", "label": format!("Thread {i}"), "value": format!("t{i}")})).collect());
            let projects_val = Value::Array((0..111).map(|i| json!({"id": format!("h1|p{i:03}"), "name": format!("Proj {i}"), "swarms": []})).collect());
            let ppage_val = Arc::new(json!({"id": "p000", "threads": (0..120).map(|i| json!({"id": format!("t{i}"), "title": format!("Work {i}")})).collect::<Vec<_>>()}));

            let base_packed = crate::retained::Packed::from_hot(projects_val.clone());
            let base_hot = match base_packed.try_get_hot() {
                Some(crate::retained::PackedRef::Shared(arc)) => Some(arc),
                _ => None,
            };
            assert!(base_hot.is_some(), "freshly packed projects must be hot via try_get_hot");

            let mk_plan = |iter: u64, with_patch: bool| -> DeferredSidebarPack {
                let mut core_map = serde_json::Map::new();
                core_map.insert("bots".into(), json!([{"id": "b1", "name": "Bub"}]));
                core_map.insert("sections".into(), json!([{"id": "active", "rows": []}]));
                core_map.insert("sideTabs".into(), json!([]));
                let mut fields = serde_json::Map::new();
                fields.insert("sidebarPages".into(), json!({"version": 1}));
                let wk = WorldKey {
                    st: StateStamp {
                        ptr: 1,
                        sidebar_rev: iter,
                        projects: 111,
                        threads: 15000,
                        rooms_nav: 280,
                        bots_nav: 2,
                    },
                    far: vec![],
                    mirrors_gen: 1,
                    registry_fp: 0,
                    roots_gen: 0,
                    hw_gen: 0,
                };
                let sk = SidebarSnapKey {
                    world: wk.clone(),
                    hub: "h1".into(),
                    generation: "1".into(),
                    epoch: "1".into(),
                    target_kind: "thread".into(),
                    target_id: "t0".into(),
                    native_key: "nk".into(),
                    local_override: None,
                    mode: "projects",
                    query: String::new(),
                    mpick: String::new(),
                    side_sel: "t0".into(),
                    open_bools: vec![],
                    ppage: "p000".into(),
                    look: String::new(),
                    runon: vec![],
                };
                let pk = ProjectsCacheKey {
                    st_ptr: 1,
                    state_id: 1,
                    plan_rev: 1,
                    tree_rev: 1,
                    projects_non_swarm_rev: 1,
                    far: vec![],
                    mirrors_gen: 1,
                    registry_fp: 0,
                    hub: "h1".into(),
                    generation: "1".into(),
                    epoch: "1".into(),
                    target_kind: "thread".into(),
                    target_id: "t0".into(),
                    native_key: "nk".into(),
                    local_override: None,
                    mode: "projects",
                    query: String::new(),
                    mpick: String::new(),
                    side_sel: "t0".into(),
                    open_bools: vec![],
                    look: String::new(),
                    runon: vec![],
                    boat_ready: false,
                };
                let projects_pending = if with_patch {
                    Some(ProjectsCachePending {
                        key: pk,
                        verified_sidebar_rev: iter,
                        valid_from: 100,
                        base_valid_until: 200,
                        valid_until: 200,
                        data: ProjectsPendingData::Patch {
                            base: base_packed.clone(),
                            base_hot: base_hot.clone(),
                            base_hot_array: None,
                            patches: vec![(0, json!([{"id": "sw1", "word": "running"}]))],
                        },
                        projects_page: json!({"version": 1}),
                        meta: None,
                    })
                } else {
                    Some(ProjectsCachePending {
                        key: pk,
                        verified_sidebar_rev: iter,
                        valid_from: 100,
                        base_valid_until: 200,
                        valid_until: 200,
                        data: ProjectsPendingData::Built(projects_val.clone()),
                        projects_page: json!({"version": 1}),
                        meta: None,
                    })
                };
                DeferredSidebarPack {
                    new_snap_id: iter + 1,
                    inv_id: iter + 1,
                    valid_from: 100,
                    valid_until: 200,
                    view_id: "v1".into(),
                    snap_key: sk,
                    inv_build: Some(DeferredInvBuild {
                        inv_id: iter + 1,
                        inv_key: InvariantKey {
                            world: wk.clone(),
                            hub: "h1".into(),
                        },
                        jump_cache_key: None,
                        reused_jump_packed: None,
                        jump_val: Some(jump_val.clone()),
                        jump_pending: None,
                        jump_valid_until: 200,
                        rooms_shared: Arc::clone(&rooms_val),
                        groups_to_val: groups_val.clone(),
                        reg_keep: Arc::new(vec![]),
                    }),
                    core_build: Some((SidebarCoreKey {
                        world: wk,
                        hub: "h1".into(),
                        mode: "projects",
                        query: String::new(),
                        mpick: String::new(),
                        side_sel: "t0".into(),
                        open_bools: vec![],
                        ppage: "p000".into(),
                    }, core_map)),
                    sections_arcs: None,
                    shared_core: None,
                    shared_inv: None,
                    fields,
                    reused_projects_packed: None,
                    projects_pending,
                    project_page_base: Some((1, Arc::clone(&ppage_val))),
                    project_page_valid_until: None,
                    ns_local: json!({"local.native.sidebar.context": "{\"viewId\":\"v1\"}"}),
                    reg_keep: Arc::new(vec![]),
                    defer_snap: true,
                }
            };

            // Parity check for hot patch
            let sf = finish_deferred_pack(&cm, mk_plan(1, true)).expect("snap fields");
            let projs = sf.get("projects").expect("projects field");
            assert_eq!(projs.as_array().unwrap().len(), 111);
            assert_eq!(projs[0]["swarms"], json!([{"id": "sw1", "word": "running"}]));
            assert_eq!(projs[1]["swarms"], json!([]));

            // Cold Packed::try_get_hot must return None without synchronous decode
            let deflated = crate::retained::Packed::from(projects_val.clone());
            crate::retained::release_hot_packed();
            assert!(deflated.try_get_hot().is_none(), "cold deflated Packed must return None from try_get_hot");

            // Microbenchmark across 40 iterations (plan built outside timer so we measure finish_deferred_pack only)
            let iters = 40u64;
            let mut built_us = 0.0f64;
            for i in 2..(2 + iters) {
                let plan = mk_plan(i, false);
                let t0 = Instant::now();
                let sf_i = finish_deferred_pack(&cm, plan);
                built_us += t0.elapsed().as_secs_f64() * 1e6;
                std::hint::black_box(sf_i);
            }
            let built_ms = built_us / (iters as f64 * 1000.0);
            let mut patch_us = 0.0f64;
            for i in (2 + iters)..(2 + 2 * iters) {
                let plan = mk_plan(i, true);
                let t1 = Instant::now();
                let sf_i = finish_deferred_pack(&cm, plan);
                patch_us += t1.elapsed().as_secs_f64() * 1e6;
                std::hint::black_box(sf_i);
            }
            let patch_ms = patch_us / (iters as f64 * 1000.0);
            eprintln!("[bench present.unified.pack 280r / 111p / 200j] built={built_ms:.3}ms | hot_patch={patch_ms:.3}ms");
        });
    }

    #[test]
    fn pack_incremental_jump_assemble_and_sections_snooze_groups_parity() {
        use std::time::Instant;
        let _guard = super::super::sections::proj_row_cache_test_lock();
        let _hot_guard = crate::retained::hot_packed_test_lock();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let now_s: u64 = 1_780_000_000;
            let mut st = State::new();
            let n_projs = 112usize;
            for pi in 0..n_projs {
                let pid = format!("p{pi:03}");
                st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:03}"),"root":format!("/home/user/group-{:02}/proj-{pi:03}", pi % 10),"at":now_s - 86_400 * (pi as u64 + 1)}));
                if pi < 12 {
                    st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(now_s - 100 * pi as u64).to_string(),"at":now_s - 100}));
                }
            }
            st.apply(&json!({"$":"SettingSet","key":"sidebar.groups","value":"on","at":now_s - 500}));
            for ti in 0..650usize {
                let pi = ti % n_projs;
                let pid = format!("p{pi:03}");
                let tid = format!("t{ti:04}");
                let at = now_s.saturating_sub(30 * (ti as u64 + 1));
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Task {ti} in {pid}"),"at":at}));
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
            }
            // Add 1 active snooze in p005: must NOT disable caching for the other 111 projects.
            st.apply(&json!({"$":"TurnChanged","thread":"t0005","state":"failed","at":now_s - 60}));
            st.apply(&json!({"$":"SettingSet","key":"sidebar.snooze.t0005","value":(now_s + 3600).to_string(),"at":now_s - 30}));
            st.rebuild_pebble_index();

            let empty_far = HashMap::new();
            let marks = HashMap::new();
            let empty_rows = HashMap::new();
            let un = Unified { far: &empty_far, marks: &marks, here: "local", rows: &empty_rows };
            let merged_init = merged_with(&st, &[], &un, None, &[]);
            let cached_merged = super::super::merged::CachedMerged::from_merged(&merged_init, &st, &[]);
            let sec_open: HashSet<String> = HashSet::new();
            let c = super::super::sections::Ctx { hub: "h1", now: now_s, query: "", open: &sec_open, selected: "t0000" };

            // 1. Parity of present.sections with active snooze + groups cache vs uncached
            super::super::sections::clear_proj_row_cache();
            super::super::sections::set_proj_row_cache_disabled(true);
            let (mut m_unc, def_unc) = cached_merged.hydrate_lazy(&st, &[]);
            let ls_unc = super::super::sections::LazySource { cm: &cached_merged, deferred: &def_unc };
            let (sec_unc, jump_unc, grp_unc, _, _) = super::super::sections::build_and_jump_cached_with_page_lazy_far_deferred(
                &st, &[], &mut m_unc, ls_unc, &Value::Null, &c, None, None, None, None, false,
            );
            let jump_unc_val = match jump_unc {
                super::super::sections::JumpOut::Ready(v) => v,
                super::super::sections::JumpOut::Pending(p) => p.into_value(),
            };
            super::super::sections::set_proj_row_cache_disabled(false);
            super::super::sections::clear_proj_row_cache();
            for _ in 0..2 {
                let (mut m_c, def_c) = cached_merged.hydrate_lazy(&st, &[]);
                let ls_c = super::super::sections::LazySource { cm: &cached_merged, deferred: &def_c };
                let (sec_c, jump_c, grp_c, _, _) = super::super::sections::build_and_jump_cached_with_page_lazy_far_deferred(
                    &st, &[], &mut m_c, ls_c, &Value::Null, &c, None, None, None, None, true,
                );
                assert_eq!(sec_c, sec_unc, "sections parity with per-project snooze + groups cache");
                assert_eq!(grp_c, grp_unc, "groupsTo parity with groups cache");
                let jump_c_val = match jump_c {
                    super::super::sections::JumpOut::Ready(v) => v,
                    super::super::sections::JumpOut::Pending(p) => p.into_value(),
                };
                assert_eq!(jump_c_val, jump_unc_val, "jump parity");
            }

            // 2. Parity + benchmark of finish_deferred_pack with 600-item JumpPending (unchanged + 1-item-changed)
            //    and 112-project ProjectsPendingData::Assemble (realistic 25-thread projects) + delta::diff parity.
            let cm = std::sync::Mutex::new(RecentCache::default());
            let rooms_val = Arc::new(Value::Array((0..297).map(|i| json!({"id": format!("r{i}"), "name": format!("Room {i}"), "unread": i % 3})).collect()));
            let groups_val = Value::Array((0..112).map(|i| json!({"id": format!("g{i}"), "name": format!("Group {i}")})).collect());
            let projects_val = Value::Array((0..112).map(|i| {
                let threads: Vec<Value> = (0..25).map(|j| json!({
                    "id": format!("h1|p{i:03}_t{j:02}"),
                    "title": format!("Thread {j} of project {i}"),
                    "word": "done",
                    "ago": "2h",
                    "activity": now_s - (i * 100 + j) as u64,
                })).collect();
                json!({"id": format!("h1|p{i:03}"), "name": format!("Proj {i}"), "threads": threads, "swarms": []})
            }).collect());

            let build_jp = |st_ref: &State, now: u64| -> super::super::sections::JumpPending {
                let (mut m, def) = cached_merged.hydrate_lazy(st_ref, &[]);
                let ls = super::super::sections::LazySource { cm: &cached_merged, deferred: &def };
                let ctx = super::super::sections::Ctx { hub: "h1", now, query: "", open: &sec_open, selected: "t0000" };
                let (_, jout, _, _, _) = super::super::sections::build_and_jump_cached_with_page_lazy_far_deferred(
                    st_ref, &[], &mut m, ls, &Value::Null, &ctx, None, Some(Value::Null), Some(Value::Null), None, true,
                );
                match jout {
                    super::super::sections::JumpOut::Pending(jp) => jp,
                    super::super::sections::JumpOut::Ready(_) => panic!("expected JumpPending"),
                }
            };

            let mk_wk = |rev: u64| WorldKey {
                st: StateStamp { ptr: 1, sidebar_rev: rev, projects: 112, threads: 15126, rooms_nav: 297, bots_nav: 2 },
                far: vec![],
                mirrors_gen: 1,
                registry_fp: 0,
                roots_gen: 0,
                hw_gen: 0,
            };
            let mk_jk = |rev: u64| JumpCacheKey {
                st_ptr: 1,
                st_jump_rev: rev,
                st_projects: 112,
                st_threads: 15126,
                far: vec![],
                mirrors_gen: 1,
                registry_fp: 0,
                hub: "h1".into(),
            };
            let mk_pk = |rev: u64| ProjectsCacheKey {
                st_ptr: 1, state_id: 1, plan_rev: rev, tree_rev: 1, projects_non_swarm_rev: rev,
                far: vec![], mirrors_gen: 1, registry_fp: 0, hub: "h1".into(),
                generation: "1".into(), epoch: "1".into(), target_kind: "thread".into(),
                target_id: "t0".into(), native_key: "nk".into(), local_override: None,
                mode: "projects", query: String::new(), mpick: String::new(),
                side_sel: "t0".into(), open_bools: vec![], look: String::new(),
                runon: vec![], boat_ready: false,
            };
            let mk_sk = |rev: u64| SidebarSnapKey {
                world: mk_wk(rev), hub: "h1".into(), generation: "1".into(), epoch: "1".into(),
                target_kind: "thread".into(), target_id: "t0".into(), native_key: "nk".into(),
                local_override: None, mode: "projects", query: String::new(), mpick: String::new(),
                side_sel: "t0".into(), open_bools: vec![], ppage: String::new(),
                look: String::new(), runon: vec![],
            };
            let mk_plan = |rev: u64, jp: super::super::sections::JumpPending, pdata: ProjectsPendingData| -> DeferredSidebarPack {
                let mut core_map = serde_json::Map::new();
                core_map.insert("bots".into(), json!([{"id": "b1", "name": "Bub"}]));
                core_map.insert("sections".into(), json!([{"id": "active", "rows": []}]));
                core_map.insert("sideTabs".into(), json!([]));
                let mut fields = serde_json::Map::new();
                fields.insert("sidebarPages".into(), json!({"version": 1}));
                let wk = mk_wk(rev);
                DeferredSidebarPack {
                    new_snap_id: rev + 1,
                    inv_id: rev + 1,
                    valid_from: now_s,
                    valid_until: now_s + 100,
                    view_id: "v1".into(),
                    snap_key: mk_sk(rev),
                    inv_build: Some(DeferredInvBuild {
                        inv_id: rev + 1,
                        inv_key: InvariantKey { world: wk.clone(), hub: "h1".into() },
                        jump_cache_key: Some(mk_jk(rev)),
                        reused_jump_packed: None,
                        jump_val: None,
                        jump_pending: Some(jp),
                        jump_valid_until: now_s + 100,
                        rooms_shared: Arc::clone(&rooms_val),
                        groups_to_val: groups_val.clone(),
                        reg_keep: Arc::new(vec![]),
                    }),
                    core_build: Some((SidebarCoreKey {
                        world: wk, hub: "h1".into(), mode: "projects",
                        query: String::new(), mpick: String::new(), side_sel: "t0".into(),
                        open_bools: vec![], ppage: String::new(),
                    }, core_map)),
                    sections_arcs: None,
                    shared_core: None,
                    shared_inv: None,
                    fields,
                    reused_projects_packed: None,
                    projects_pending: Some(ProjectsCachePending {
                        key: mk_pk(rev),
                        verified_sidebar_rev: rev,
                        valid_from: now_s,
                        base_valid_until: now_s + 100,
                        valid_until: now_s + 100,
                        data: pdata,
                        projects_page: json!({"version": 1}),
                        meta: None,
                    }),
                    project_page_base: None,
                    project_page_valid_until: None,
                    ns_local: json!({"local.native.sidebar.context": "{\"viewId\":\"v1\"}"}),
                    reg_keep: Arc::new(vec![]),
                    defer_snap: true,
                }
            };

            // Seed initial snapshot (cold)
            let jp0 = build_jp(&st, now_s);
            let jp0_expected = build_jp(&st, now_s).into_value();
            let sf0 = finish_deferred_pack(&cm, mk_plan(1, jp0, ProjectsPendingData::Built(projects_val.clone()))).unwrap();
            assert_eq!(sf0.get("jump").unwrap().into_owned(), jp0_expected);
            assert_eq!(sf0.get("projects").unwrap().into_owned(), projects_val);
            let base_proj_packed = cm.lock().unwrap().projects.last().unwrap().projects_packed.clone();
            let base_proj_arr = base_proj_packed.try_get_hot_array().expect("projects must be hot Arc array");

            // Mutate 1 thread so JumpPending changes by 1 item (and shifts to top)
            st.apply(&json!({"$":"TurnChanged","thread":"t0050","state":"running","at":now_s + 5}));
            let jp1_expected = build_jp(&st, now_s + 5).into_value();
            let mut updated_p0 = projects_val[0].clone();
            updated_p0["name"] = json!("Proj 0 updated");
            let mut slots = Vec::with_capacity(112);
            slots.push(ProjectAssembleSlot::Built(updated_p0.clone()));
            for idx in 1..112 {
                slots.push(ProjectAssembleSlot::Reuse(idx));
            }
            let sf1 = finish_deferred_pack(
                &cm,
                mk_plan(
                    2,
                    build_jp(&st, now_s + 5),
                    ProjectsPendingData::Assemble {
                        base: base_proj_packed.clone(),
                        base_hot: None,
                        base_hot_array: Some(Arc::clone(&base_proj_arr)),
                        slots,
                    },
                ),
            ).unwrap();
            assert_eq!(sf1.get("jump").unwrap().into_owned(), jp1_expected, "incremental jump parity");
            let mut expected_projs1 = projects_val.as_array().unwrap().clone();
            expected_projs1[0] = updated_p0.clone();
            assert_eq!(sf1.get("projects").unwrap().into_owned(), Value::Array(expected_projs1.clone()), "assemble projects parity");

            // Verify delta::diff parity between HotValue::Array (SnapFields) and full materialized Values
            let body_null = json!({"shown": {"projects": null, "jump": null, "rooms": null, "groupsTo": null, "bots": null, "sections": null, "sideTabs": null, "sidebarPages": null}});
            let full0 = json!({"shown": {"projects": projects_val, "jump": jp0_expected, "rooms": *rooms_val, "groupsTo": groups_val, "bots": [{"id": "b1", "name": "Bub"}], "sections": [{"id": "active", "rows": []}], "sideTabs": [], "sidebarPages": {"version": 1}}});
            let full1 = json!({"shown": {"projects": expected_projs1, "jump": jp1_expected, "rooms": *rooms_val, "groupsTo": groups_val, "bots": [{"id": "b1", "name": "Bub"}], "sections": [{"id": "active", "rows": []}], "sideTabs": [], "sidebarPages": {"version": 1}}});
            let ops_full = crate::delta::diff(&full0, &full1).unwrap();
            let ops_snap = crate::delta::diff_with_snaps(&body_null, &body_null, &crate::delta::SnapDiffCtx {
                old_snap: Some(&sf0),
                new_snap: Some(&sf1),
                ..Default::default()
            }).unwrap();
            assert_eq!(ops_snap, ops_full, "delta::diff_with_snap on HotValue::Array must match full diff exactly");

            // Benchmark unchanged jump + 1-proj Assemble, and 1-item-changed jump + 1-proj Assemble
            let iters = 40u64;
            let mut unchanged_us = 0.0f64;
            for i in 0..iters {
                let jp_same = build_jp(&st, now_s + 5);
                let mut sl = Vec::with_capacity(112);
                sl.push(ProjectAssembleSlot::Built(updated_p0.clone()));
                for idx in 1..112 { sl.push(ProjectAssembleSlot::Reuse(idx)); }
                let plan = mk_plan(10 + i, jp_same, ProjectsPendingData::Assemble {
                    base: base_proj_packed.clone(),
                    base_hot: None,
                    base_hot_array: Some(Arc::clone(&base_proj_arr)),
                    slots: sl,
                });
                let t0 = Instant::now();
                let sf = finish_deferred_pack(&cm, plan);
                unchanged_us += t0.elapsed().as_secs_f64() * 1e6;
                std::hint::black_box(sf);
            }
            let mut changed_us = 0.0f64;
            for i in 0..iters {
                let state_s = if i % 2 == 0 { "completed" } else { "running" };
                st.apply(&json!({"$":"TurnChanged","thread":"t0050","state":state_s,"at":now_s + 10 + i}));
                let jp_diff = build_jp(&st, now_s + 10 + i);
                let mut sl = Vec::with_capacity(112);
                sl.push(ProjectAssembleSlot::Built(updated_p0.clone()));
                for idx in 1..112 { sl.push(ProjectAssembleSlot::Reuse(idx)); }
                let plan = mk_plan(100 + i, jp_diff, ProjectsPendingData::Assemble {
                    base: base_proj_packed.clone(),
                    base_hot: None,
                    base_hot_array: Some(Arc::clone(&base_proj_arr)),
                    slots: sl,
                });
                let t0 = Instant::now();
                let sf = finish_deferred_pack(&cm, plan);
                changed_us += t0.elapsed().as_secs_f64() * 1e6;
                std::hint::black_box(sf);
            }
            eprintln!(
                "[bench pack 112p(25t) / 600j] unchanged_jump+assemble={:.3}ms | 1item_jump+assemble={:.3}ms",
                unchanged_us / (iters as f64 * 1000.0),
                changed_us / (iters as f64 * 1000.0),
            );
        });
    }

    #[test]
    fn two_stage_idle_preserves_hot_caches_on_active_pauses_and_releases_on_deep_idle_or_detach() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        let _hot_guard = crate::retained::hot_packed_test_lock();
        static STAGE1: AtomicUsize = AtomicUsize::new(0);
        static STAGE2: AtomicUsize = AtomicUsize::new(0);
        static CTRL: TwoStageIdle = TwoStageIdle::new();
        STAGE1.store(0, Ordering::Release);
        STAGE2.store(0, Ordering::Release);
        fn s1() {
            STAGE1.fetch_add(1, Ordering::AcqRel);
            crate::retained::release_scratch_buffers();
        }
        fn s2() {
            STAGE2.fetch_add(1, Ordering::AcqRel);
            crate::retained::release_buffers();
        }
        async fn advance_and_poll(dur: Duration) {
            tokio::time::advance(dur).await;
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
        }
        async fn settle(mut cond: impl FnMut() -> bool, what: &str) {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !cond() {
                assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
                tokio::task::yield_now().await;
                std::thread::yield_now();
            }
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap();
        rt.block_on(async {
            let s1_dur = Duration::from_millis(70);
            let s2_dur = Duration::from_millis(260);
            let detach_dur = Duration::from_millis(35);

            // Populate a deflated Packed entry and promote it synchronously into HOT_PACKED.
            let big = Value::Array((0..64).map(|i| json!({"id": format!("r{i}"), "text": "payload-".repeat(16)})).collect());
            let packed = crate::retained::Packed::from(big);
            assert!(!packed.is_hot(), "freshly deflated entry starts cold before promotion");
            let _ = packed.get_hot();
            assert!(packed.is_hot(), "packed entry must be warm in HOT_PACKED");

            // 1. Active viewing pauses (< stage1): neither stage1 nor stage2 fires; HOT_PACKED stays warm.
            for _ in 0..4 {
                CTRL.trigger(true, false, s1_dur, s2_dur, detach_dur, s1, s2);
                advance_and_poll(Duration::from_millis(25)).await;
            }
            assert_eq!(STAGE1.load(Ordering::Acquire), 0, "active viewing pauses must not trigger stage 1");
            assert_eq!(STAGE2.load(Ordering::Acquire), 0, "active viewing pauses must not trigger stage 2");
            assert!(packed.is_hot(), "HOT_PACKED must remain warm across active pauses");

            // 2. Pause past stage 1 (but < stage 2): stage 1 runs scratch release only, HOT_PACKED stays warm!
            let gen_step1 = CTRL.gen();
            advance_and_poll(Duration::from_millis(95)).await;
            settle(
                || CTRL.stage1_done_gen() == Some(gen_step1) && CTRL.is_parked_for(gen_step1, s2_dur),
                "stage 1 completion and stage 2 sleep park",
            ).await;
            assert_eq!(STAGE1.load(Ordering::Acquire), 1, "stage 1 must run once after stage1_delay");
            assert_eq!(STAGE2.load(Ordering::Acquire), 0, "stage 2 must not run at stage 1");
            assert!(packed.is_hot(), "stage 1 must keep HOT_PACKED warm");

            // 3. Activity after stage 1 cancels pending stage 2 (even past the original stage 2 deadline).
            CTRL.trigger(true, false, s1_dur, s2_dur, detach_dur, s1, s2);
            let gen_step3 = CTRL.gen();
            advance_and_poll(Duration::from_millis(150)).await;
            settle(
                || CTRL.stage1_done_gen() == Some(gen_step3) && CTRL.is_parked_for(gen_step3, s2_dur),
                "post-activity stage 1 and new stage 2 park",
            ).await;
            assert_eq!(STAGE2.load(Ordering::Acquire), 0, "activity after stage 1 must cancel pending stage 2");
            assert!(packed.is_hot(), "HOT_PACKED must remain warm when stage 2 is cancelled");

            // 4. Sustained idle past stage 2 releases HOT_PACKED.
            advance_and_poll(Duration::from_millis(120)).await;
            settle(|| !CTRL.is_running(), "stage 2 completion and controller idle").await;
            assert_eq!(STAGE2.load(Ordering::Acquire), 1, "stage 2 must run after stage2_delay");
            assert!(!packed.is_hot(), "stage 2 must release HOT_PACKED");

            // 5. Re-warm HOT_PACKED, enter normal long sleep, then detach with 0 clients -> wakes and drains via stage 2 promptly.
            let _ = packed.get_hot();
            assert!(packed.is_hot());
            CTRL.trigger(true, false, Duration::from_secs(30), Duration::from_secs(120), detach_dur, s1, s2);
            let gen_long = CTRL.gen();
            settle(
                || CTRL.is_parked_for(gen_long, Duration::from_secs(30)),
                "long sleep parked in select",
            ).await;
            advance_and_poll(Duration::from_millis(20)).await;
            assert_eq!(STAGE2.load(Ordering::Acquire), 1);
            assert!(packed.is_hot());

            CTRL.trigger(false, true, Duration::from_secs(30), Duration::from_secs(120), detach_dur, s1, s2);
            let gen_detach = CTRL.gen();
            settle(
                || CTRL.is_parked_for(gen_detach, detach_dur),
                "fast-drain detach sleep parked",
            ).await;
            advance_and_poll(Duration::from_millis(20)).await;
            assert_eq!(STAGE2.load(Ordering::Acquire), 1, "detach grace period must not fire before detach_delay");
            assert!(packed.is_hot(), "HOT_PACKED must remain warm during detach grace period");

            advance_and_poll(Duration::from_millis(20)).await;
            settle(|| !CTRL.is_running(), "detach stage 2 completion").await;
            assert_eq!(STAGE2.load(Ordering::Acquire), 2, "zero-client detach must wake long sleep and run stage 2");
            assert!(!packed.is_hot(), "zero-client detach must release HOT_PACKED");
        });
    }

    #[test]
    fn ppage_open_stable_ids_best_live_fallback_and_delta_skip() {
        let _guard = super::super::sections::proj_row_cache_test_lock();
        super::super::sections::set_proj_row_cache_disabled(false);
        super::super::sections::clear_proj_row_cache();
        let now_s: u64 = 1_750_000_000;
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/tmp/ppage-screen-alpha","at":now_s - 5000}));
        st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Beta","root":"/tmp/ppage-screen-beta","at":now_s - 5000}));
        for i in 0..40usize {
            let tid = format!("t1_{i:02}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("Work {i}"),"at":now_s - 2000 + i as u64 * 10}));
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":now_s - 2000 + i as u64 * 10}));
        }
        st.apply(&json!({"$":"ThreadCreated","id":"t2_00","project":"p2","title":"Other","at":now_s - 500}));
        st.rebuild_pebble_index();
        // Delete the newest thread of p1 so `st.pebble.project_best_live("p1")` becomes `None` (invalidated fallback path).
        st.apply(&json!({"$":"ThreadDeleted","id":"t1_39","at":now_s - 10}));
        assert!(st.pebble.project_best_live("p1").is_none(), "deleting newest thread must invalidate project_best_live");

        let far: Vec<(String, &State)> = vec![];
        let mirrors = crate::mirror::Mirrors::default();
        let cache = std::sync::Mutex::new(RecentCache::default());
        let empty_far: HashMap<String, String> = HashMap::new();
        let empty_marks: HashMap<String, Value> = HashMap::new();
        let empty_rows: HashMap<String, Value> = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, here: "", rows: &empty_rows };
        let make_reg = |s: &State| {
            let merged = super::super::merged::merged_projects_in(s, &far, &|_| false, &|_| String::new(), &|_| String::new(), "desk", &[], &|_| String::new(), &|_| String::new());
            let pkey = merged.iter().find(|p| p.here.as_deref() == Some("p1")).unwrap().key.to_string();
            let cm = super::super::merged::CachedMerged::from_merged(&merged, s, &far);
            let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
            (cm, reg, pkey)
        };
        let (cm0, reg0, pkey) = make_reg(&st);
        let req = json!({
            "value": "",
            "hub": "h1",
            "now": now_s * 1000,
            "generation": "1",
            "epoch": "1",
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "target": {"kind": "thread", "id": "t2_00"},
            "session": {"sel": "t2_00", "open": {}, "drafts": {"@ppage": pkey}, "rid": 1},
            "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
            "page": {"thread": "t2_00", "rows": [], "before": 0, "hasMore": false},
            "hubInfo": {"models": "[]", "modelsProbedHere": true},
            "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
        });
        let make_wk = |s: &State| WorldKey {
            st: StateStamp { ptr: s as *const State as usize, sidebar_rev: s.sidebar_rev, projects: s.projects.len(), threads: s.threads.len(), rooms_nav: s.rooms_nav.len(), bots_nav: s.bots_nav.len() },
            far: vec![],
            mirrors_gen: mirrors.generation(),
            registry_fp: 0,
            roots_gen: 0,
            hw_gen: 0,
        };
        let run_view = |s: &State, un: &Unified, cm: &super::super::merged::CachedMerged, reg: &Arc<Vec<super::super::merged::RegProject>>| {
            let wk = make_wk(s);
            let env = ViewEnv {
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(reg),
                mirrors: Some(&mirrors),
                cached_merged: Some(cm),
                defer_snap: true,
                defer_post_state: true,
                ..ViewEnv::default()
            };
            let (mut pr, dp) = recent_unified_with_merged_env_presented_inner(s, &far, un, None, &req, env).unwrap();
            if let Some(dp) = dp {
                pr.snap = finish_deferred_pack(&cache, dp);
            }
            pr
        };

        let pr1 = run_view(&st, &un, &cm0, &reg0);
        let pp_arc_1 = pr1.project_page.as_ref().expect("project_page present");
        assert_eq!(pp_arc_1.host_fields.as_ref().map(|h| h.host.as_str()), Some("t1_38"), "best_live_host fallback must select t1_38 after t1_39 deletion");
        assert!(cache.lock().unwrap().best_live_host.is_some(), "best_live_host fallback must populate RecentCache");

        // Mutate unrelated project p2 -> SidebarSnapCache misses, but PROJECT_PAGE_CACHE + hydrated_ppage MUST hit!
        st.apply(&json!({"$":"ThreadCreated","id":"t2_01","project":"p2","title":"Other 2","at":now_s + 1}));
        let (cm1, reg1, _) = make_reg(&st);
        let pr2 = run_view(&st, &un, &cm1, &reg1);
        let pp_arc_2 = pr2.project_page.as_ref().expect("project_page present");
        assert_eq!(pp_arc_2.id, pp_arc_1.id, "unrelated project update must preserve exact hydrated pp_id");
        assert!(Arc::ptr_eq(pp_arc_2, pp_arc_1), "unrelated project update must reuse exact hydrated Arc<DeferredProjectPage>");

        // Verify delta::diff skips projectPage in O(1) (no ops under "projectPage")
        let snap_ctx = crate::delta::SnapDiffCtx {
            old_snap: pr1.snap.as_deref(),
            new_snap: pr2.snap.as_deref(),
            old_bots_in_body: pr1.snap_bots_in_body,
            new_bots_in_body: pr2.snap_bots_in_body,
            old_project_page: pr1.project_page.as_deref(),
            new_project_page: pr2.project_page.as_deref(),
            ..Default::default()
        };
        let ops = crate::delta::diff_with_snaps(&pr1.value["shown"], &pr2.value["shown"], &snap_ctx).expect("delta ops");
        assert!(
            !ops.iter().any(|op| {
                let p = match op { crate::delta::Op::Set(p, _) | crate::delta::Op::Rebuild(p, _) => p };
                p.first().is_some_and(|s| matches!(s, crate::delta::Step::Key(k) if k == "projectPage"))
            }),
            "delta::diff must skip projectPage when pp_id is unchanged"
        );

        // 2. Usage bump on p1: `hydrate_project_page_cached` must reuse `base` AND `host_fields` Arcs
        //    (zero base_pp.clone(), zero rail rebuild), materialize byte-identically, and `delta::diff_with_snaps`
        //    must emit the exact same ops as diffing two materialized JSON objects!
        st.apply(&json!({"$":"SettingSet","key":"tok.tm.t1_38","value":"claude/opus:1000,200,0,0","at":now_s + 2}));
        let pr3 = run_view(&st, &un, &cm1, &reg1);
        let pp_arc_3 = pr3.project_page.as_ref().expect("project_page present");
        assert_ne!(pp_arc_3.id, pp_arc_2.id, "usage_proj_rev bump must allocate new hydrated id");
        assert!(Arc::ptr_eq(&pp_arc_3.base, &pp_arc_2.base), "usage bump must share base Arc without cloning sections");
        assert!(
            Arc::ptr_eq(pp_arc_3.host_fields.as_ref().unwrap(), pp_arc_2.host_fields.as_ref().unwrap()),
            "usage-only bump must reuse host_fields Arc without rebuilding rail"
        );
        let snap_ctx_usage = crate::delta::SnapDiffCtx {
            old_snap: pr2.snap.as_deref(),
            new_snap: pr3.snap.as_deref(),
            old_bots_in_body: pr2.snap_bots_in_body,
            new_bots_in_body: pr3.snap_bots_in_body,
            old_project_page: pr2.project_page.as_deref(),
            new_project_page: pr3.project_page.as_deref(),
            ..Default::default()
        };
        let ops_fast = crate::delta::diff_with_snaps(&pr2.value["shown"], &pr3.value["shown"], &snap_ctx_usage).expect("fast delta ops");
        let mut mat2 = pr2.value["shown"].clone();
        let mut mat3 = pr3.value["shown"].clone();
        hydrate_project_page_in_place(mat2.as_object_mut().unwrap(), pp_arc_2);
        hydrate_project_page_in_place(mat3.as_object_mut().unwrap(), pp_arc_3);
        let snap_ctx_mat = crate::delta::SnapDiffCtx {
            old_snap: pr2.snap.as_deref(),
            new_snap: pr3.snap.as_deref(),
            old_bots_in_body: pr2.snap_bots_in_body,
            new_bots_in_body: pr3.snap_bots_in_body,
            ..Default::default()
        };
        let ops_mat = crate::delta::diff_with_snaps(&mat2, &mat3, &snap_ctx_mat).expect("materialized delta ops");
        assert_eq!(ops_fast, ops_mat, "DeferredProjectPage fast delta must equal materialized delta op-for-op");

        // 3. Verify `project_usage` thread-ID cache matches brute-force scan across ThreadDeleted & ThreadProjectSet!
        let brute_usage = |state: &State, pid: &str| -> Value {
            let mut mixes: Vec<&str> = Vec::new();
            for (id, t) in &state.threads {
                if t.project != pid { continue; }
                let k = format!("tok.tm.{id}");
                if let Some(m) = state.settings.get(&k).map(String::as_str).filter(|m| !m.is_empty()) {
                    mixes.push(m);
                }
            }
            super::super::tokstats::project(&mixes, Some(&crate::agents::prices::estimate))
        };
        assert_eq!(super::super::keys::project_usage(&st, "p1"), brute_usage(&st, "p1"));
        st.apply(&json!({"$":"ThreadDeleted","id":"t1_38","at":now_s + 3}));
        assert_eq!(super::super::keys::project_usage(&st, "p1"), brute_usage(&st, "p1"), "deleted thread spend must stay included");
        st.apply(&json!({"$":"ThreadProjectSet","id":"t2_01","project":"p1","at":now_s + 4}));
        st.apply(&json!({"$":"SettingSet","key":"tok.tm.t2_01","value":"claude/opus:500,100,0,0","at":now_s + 5}));
        assert_eq!(super::super::keys::project_usage(&st, "p1"), brute_usage(&st, "p1"), "ThreadProjectSet must invalidate project thread-ID cache");
        super::super::sections::clear_proj_row_cache();
    }

    #[test]
    #[ignore]
    fn bench_ppage_hydration_on_usage_bumps() {
        let mut st = State::new();
        let now_s = 1_780_000_000u64;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Main","root":"/tmp/p1","at":10}));
        for i in 0..200u64 {
            st.apply(&json!({"$":"ThreadCreated","id":format!("t1_{i:03}"),"project":"p1","title":format!("Work item {i}"),"at":100 + i}));
        }
        // Add 15,000 threads in other projects to match real steady-state hub scale
        for p in 2..=31u64 {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Other {p}"),"root":format!("/tmp/p{p}"),"at":10}));
            for i in 0..500u64 {
                st.apply(&json!({"$":"ThreadCreated","id":format!("t{p}_{i:04}"),"project":format!("p{p}"),"title":format!("T {i}"),"at":100 + i}));
            }
        }
        let rows = super::super::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "local", &[]);
        let pkey = rows.iter().find(|r| r.here.as_deref() == Some("p1")).unwrap().key.to_string();
        let open = std::collections::HashSet::new();
        let c = super::super::sections::Ctx { hub: "h", now: now_s, open: &open, selected: "t1_199", query: "" };
        let base_pp = Arc::new(super::super::sections::page(&st, &rows, &pkey, &c, true));
        let base_id = next_cache_id();
        let cache = std::sync::Mutex::new(RecentCache::default());
        let hub_info = json!({});
        let iters = 200usize;

        // Before: deep-clone base_pp + full st.threads scan on every usage_proj_rev bump
        let t0 = std::time::Instant::now();
        for i in 0..iters {
            st.apply(&json!({"$":"SettingSet","key":"tok.tm.t1_199","value":format!("claude/opus:{},200,0,0", 1000 + i),"at":now_s + i as u64}));
            let mut pp = (*base_pp).clone();
            let mut mixes: Vec<&str> = Vec::new();
            for (id, t) in &st.threads {
                if t.project != "p1" { continue; }
                let k = format!("tok.tm.{id}");
                if let Some(m) = st.settings.get(&k).map(String::as_str).filter(|m| !m.is_empty()) { mixes.push(m); }
            }
            pp["project"]["usage"] = super::super::tokstats::project(&mixes, Some(&crate::agents::prices::estimate));
            std::hint::black_box(pp);
        }
        let before_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // After: DeferredProjectPage (zero base_pp.clone(), reused host_fields, cached project thread IDs)
        let _ = hydrate_project_page_cached(base_id, &base_pp, &st, "t1_199", &hub_info, Some(&cache));
        let t1 = std::time::Instant::now();
        for i in 0..iters {
            st.apply(&json!({"$":"SettingSet","key":"tok.tm.t1_199","value":format!("claude/opus:{},200,0,0", 5000 + i),"at":now_s + 1000 + i as u64}));
            let pp = hydrate_project_page_cached(base_id, &base_pp, &st, "t1_199", &hub_info, Some(&cache));
            std::hint::black_box(pp);
        }
        let after_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "BENCH present.unified.ppage (15k threads, 200-row page, usage_proj_rev bump): before={before_ms:.3}ms after={after_ms:.3}ms ({:.1}x)",
            before_ms / after_ms.max(0.0001),
        );
    }

    #[test]
    #[ignore]
    fn bench_ppage_open_hotspot() {
        use std::time::Instant;
        let _guard = super::super::sections::proj_row_cache_test_lock();
        let now_s: u64 = 1_750_000_000;
        let mut st = State::new();
        st.lean = true;
        // Realistic live scale: 111 projects, viewed project p000 has 5,000 threads (5 running, 3 needs, 50 recent, 4,942 done),
        // 110 others have ~90 threads (~14,900 total), plus ~15k `tok.tm.*` settings entries.
        for pi in 0..111usize {
            let pid = format!("p{pi:03}");
            let root = format!("/tmp/bench-ppage-{pid}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Proj {pi}"),"root":root,"at":now_s - 100_000}));
            let n_threads = if pi == 0 { 5_000 } else { 90 };
            for ti in 0..n_threads {
                let tid = format!("t{pi:03}_{ti:04}");
                let at = now_s - 86_400 - (ti as u64) * 30;
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Work item {pi} #{ti} on hardware controller"),"at":at}));
                st.apply(&json!({"$":"SettingSet","key":format!("tok.tm.{tid}"),"value":"claude-sonnet-4-6:1200:400:0:0"}));
                if pi == 0 {
                    if ti < 5 {
                        st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now_s - 25 - ti as u64}));
                    } else if ti < 8 {
                        st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"failed","at":now_s - 40 - ti as u64}));
                    } else if ti < 58 {
                        st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":now_s - 300 - ti as u64 * 15}));
                    } else {
                        st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
                    }
                } else if ti == 0 && pi < 4 {
                    st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now_s - 30}));
                } else if ti < 3 {
                    st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":now_s - 300 - ti as u64 * 10}));
                } else {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
                }
            }
        }
        // Add 20 ended swarms on p000
        for ei in 0..20usize {
            st.apply(&json!({"$":"RoomSet","id":format!("sw_end_{ei:02}"),"name":format!("Ended {ei}"),"kind":"swarm","project":"p000","state":"done","members":"thread:t000_0060","at":now_s - 10_000 - ei as u64 * 60}));
        }
        st.rebuild_pebble_index();
        // Invalidate project_best_live("p000") to match live hub state after deleting a recent thread.
        st.apply(&json!({"$":"ThreadDeleted","id":"t000_0000","at":now_s - 5}));

        let far: Vec<(String, &State)> = vec![];
        let mirrors = crate::mirror::Mirrors::default();
        let empty_far: HashMap<String, String> = HashMap::new();
        let empty_marks: HashMap<String, Value> = HashMap::new();
        let empty_rows: HashMap<String, Value> = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, here: "", rows: &empty_rows };
        let merged = super::super::merged::merged_projects_in(&st, &far, &|_| false, &|_| String::new(), &|_| String::new(), "desk", &[], &|_| String::new(), &|_| String::new());
        let pkey = merged.iter().find(|p| p.here.as_deref() == Some("p000")).unwrap().key.to_string();
        let cm = super::super::merged::CachedMerged::from_merged(&merged, &st, &far);
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let req = json!({
            "value": "",
            "hub": "h1",
            "now": now_s * 1000,
            "generation": "1",
            "epoch": "1",
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "target": {"kind": "thread", "id": "t001_0000"},
            "session": {"sel": "t001_0000", "open": {"page-done": true}, "drafts": {"@ppage": pkey}, "rid": 1},
            "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
            "page": {"thread": "t001_0000", "rows": [], "before": 0, "hasMore": false},
            "hubInfo": {"models": "[]", "modelsProbedHere": true},
            "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
        });
        let make_wk = |s: &State| WorldKey {
            st: StateStamp { ptr: s as *const State as usize, sidebar_rev: s.sidebar_rev, projects: s.projects.len(), threads: s.threads.len(), rooms_nav: s.rooms_nav.len(), bots_nav: s.bots_nav.len() },
            far: vec![],
            mirrors_gen: mirrors.generation(),
            registry_fp: 0,
            roots_gen: 0,
            hw_gen: 0,
        };
        let iters = 30usize;
        let run_bench = |cached: bool| -> (f64, f64, f64, f64, f64) {
            super::super::sections::set_proj_row_cache_disabled(!cached);
            super::super::sections::clear_proj_row_cache();
            let cache = std::sync::Mutex::new(RecentCache::default());
            let mut s = st.clone();
            // Warm twice
            let mut prev_pr: Option<crate::presenter::Presented> = None;
            for _ in 0..2 {
                let wk = make_wk(&s);
                let env = ViewEnv {
                    cache: Some(&cache),
                    world_key: Some(&wk),
                    reg_keep: Some(&reg),
                    mirrors: Some(&mirrors),
                    cached_merged: Some(&cm),
                    defer_snap: true,
                    defer_post_state: true,
                    ..ViewEnv::default()
                };
                let (mut pr, dp) = recent_unified_with_merged_env_presented_inner(&s, &far, &un, None, &req, env).unwrap();
                if let Some(dp) = dp { pr.snap = finish_deferred_pack(&cache, dp); }
                prev_pr = Some(pr);
            }
            let open = HashSet::new();
            let mut sec_ms = 0.0;
            let mut ppage_ms = 0.0;
            let mut delta_ms = 0.0;
            let mut full_onlock_ms = 0.0;
            let mut full_pack_ms = 0.0;
            for i in 0..iters {
                // Dirty an unrelated project (p001) on every iteration -> triggers SidebarSnapCache miss
                let state_s = if i % 2 == 0 { "completed" } else { "running" };
                s.apply(&json!({"$":"TurnChanged","thread":"t001_0000","state":state_s,"at":now_s + 1 + i as u64}));
                // 1. Measure present.sections + present.sections.page
                let c = super::super::sections::Ctx { hub: "h1", now: now_s, query: "", open: &open, selected: "t001_0000" };
                let t0 = Instant::now();
                let (mut rows, def) = cm.hydrate_lazy_all(&s, &far);
                let ls = super::super::sections::LazySource { cm: &cm, deferred: &def };
                let (_, _, _, _, page_out) = super::super::sections::build_and_jump_cached_with_page_lazy_far_shared(
                    &s, &far, &mut rows, ls, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null), Some((&pkey, true)),
                );
                sec_ms += t0.elapsed().as_secs_f64() * 1000.0;
                let page_out = page_out.unwrap();
                // 2. Measure present.unified.ppage
                let t1 = Instant::now();
                let bid = if cached { page_out.base_id } else { next_cache_id() };
                let _ = std::hint::black_box(hydrate_project_page_cached(bid, &page_out.value, &s, "t001_0000", &req["hubInfo"], Some(&cache)));
                ppage_ms += t1.elapsed().as_secs_f64() * 1000.0;
                // 3. Measure full rpc.view.update + pack + view.delta
                let wk = make_wk(&s);
                let env = ViewEnv {
                    cache: Some(&cache),
                    world_key: Some(&wk),
                    reg_keep: Some(&reg),
                    mirrors: Some(&mirrors),
                    cached_merged: Some(&cm),
                    defer_snap: true,
                    defer_post_state: true,
                    ..ViewEnv::default()
                };
                let t2 = Instant::now();
                let (mut pr, dp) = recent_unified_with_merged_env_presented_inner(&s, &far, &un, None, &req, env).unwrap();
                full_onlock_ms += t2.elapsed().as_secs_f64() * 1000.0;
                let t3 = Instant::now();
                if let Some(dp) = dp { pr.snap = finish_deferred_pack(&cache, dp); }
                full_pack_ms += t3.elapsed().as_secs_f64() * 1000.0;
                if let Some(ref prev) = prev_pr {
                    let snap_ctx = crate::delta::SnapDiffCtx {
                        old_snap: prev.snap.as_deref(),
                        new_snap: pr.snap.as_deref(),
                        old_bots_in_body: prev.snap_bots_in_body,
                        new_bots_in_body: pr.snap_bots_in_body,
                        old_project_page: prev.project_page.as_deref(),
                        new_project_page: pr.project_page.as_deref(),
                        ..Default::default()
                    };
                    let t4 = Instant::now();
                    let ops = crate::delta::diff_with_snaps(&prev.value["shown"], &pr.value["shown"], &snap_ctx);
                    delta_ms += t4.elapsed().as_secs_f64() * 1000.0;
                    std::hint::black_box(ops);
                }
                prev_pr = Some(pr);
            }
            let n = iters as f64;
            (sec_ms / n, ppage_ms / n, delta_ms / n, full_onlock_ms / n, full_pack_ms / n)
        };

        let (b_sec, b_pp, b_delta, b_onlock, b_pack) = run_bench(false);
        let (a_sec, a_pp, a_delta, a_onlock, a_pack) = run_bench(true);
        super::super::sections::set_proj_row_cache_disabled(false);
        super::super::sections::clear_proj_row_cache();
        eprintln!(
            "\n[bench_ppage_open_hotspot 111p / 14,900th / 5,000th viewed @ppage]\n  \
             present.sections(+page): {b_sec:.3}ms -> {a_sec:.3}ms ({:.1}x)\n  \
             present.unified.ppage:   {b_pp:.3}ms -> {a_pp:.3}ms ({:.1}x)\n  \
             view.delta:              {b_delta:.3}ms -> {a_delta:.3}ms ({:.1}x)\n  \
             rpc.view.update onlock:  {b_onlock:.3}ms -> {a_onlock:.3}ms ({:.1}x)\n  \
             rpc.view.update pack:    {b_pack:.3}ms -> {a_pack:.3}ms ({:.1}x)\n  \
             rpc.view.update total:   {:.3}ms -> {:.3}ms ({:.1}x)",
            b_sec / a_sec.max(0.0001),
            b_pp / a_pp.max(0.0001),
            b_delta / a_delta.max(0.0001),
            b_onlock / a_onlock.max(0.0001),
            b_pack / a_pack.max(0.0001),
            b_onlock + b_pack + b_delta,
            a_onlock + a_pack + a_delta,
            (b_onlock + b_pack + b_delta) / (a_onlock + a_pack + a_delta).max(0.0001),
        );
    }

    #[test]
    fn incremental_projects_and_deferred_jump_exact_parity() {
        let _lock = super::super::sections::proj_row_cache_test_lock();
        let _plan_lock = crate::sidebar::plan_cache_test_lock();
        super::super::sections::clear_proj_row_cache();
        crate::sidebar::clear_plan_caches();

        let now_s: u64 = 1_785_000_000;
        let mut st = State::new();
        for pi in 0..20usize {
            let pid = format!("p{pi:02}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Proj {pi:02}"),"root":format!("/home/user/p{pi:02}"),"at":now_s - 86_400 * (pi as u64 + 1)}));
            for ti in 0..10usize {
                let tid = format!("t_{pi:02}_{ti:02}");
                let at = now_s - 10_000 - (pi as u64 * 100) - ti as u64;
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {pi}:{ti}"),"at":at}));
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
                if ti >= 2 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
                }
            }
        }
        // Start a running turn on p00 so we can end it.
        st.apply(&json!({"$":"TurnChanged","thread":"t_00_00","state":"running","at":now_s - 50}));

        let cache = std::sync::Mutex::new(RecentCache::default());
        let reg_keep: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let mirrors = crate::mirror::Mirrors::default();
        let empty_far: HashMap<String, String> = HashMap::new();
        let empty_marks: HashMap<String, Value> = HashMap::new();
        let empty_rows: HashMap<String, Value> = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, rows: &empty_rows, here: "desk" };

        let make_req = |ts: u64| {
            json!({
                "action": "",
                "value": "",
                "hub": "h1",
                "now": ts * 1000,
                "generation": "1",
                "epoch": "1",
                "nativeSidebar": 1,
                "nativeKey": "00112233445566778899aabbccddeeff",
                "noOverlay": true,
                "target": {"kind": "thread", "id": "t_00_00"},
                "session": {"sel": "t_00_00", "open": {}, "drafts": {}, "rid": 1},
                "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
                "page": {"thread": "t_00_00", "rows": [], "before": 0, "hasMore": false},
                "hubInfo": {"models": "[]", "modelsProbedHere": true},
                "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
            })
        };

        let run_deferred = |st: &State, ts: u64| -> (Value, Value, Value, Value, Value) {
            let merged = super::super::merged::merged_projects(st, &[], &|_| false, &|_| String::new(), "desk", &[]);
            let cm = super::super::merged::CachedMerged::from_merged(&merged, st, &[]);
            let wk = WorldKey::of(st, &[], &mirrors, 0);
            let req = make_req(ts);
            let out = recent_unified_with_merged_env_presented(st, &[], &un, None, &req, ViewEnv {
                cache: Some(&cache),
                world_key: Some(&wk),
                cached_merged: Some(&cm),
                mirrors: Some(&mirrors),
                reg_keep: Some(&reg_keep),
                defer_snap: true,
                ..ViewEnv::default()
            }).unwrap();
            let snap = out.snap.as_ref().unwrap();
            let projects = snap.fields.get("projects").unwrap().into_owned();
            let inv = snap.inv.as_ref().unwrap();
            let jump = inv.jump.get_hot().into_owned();
            let groups_to = (*inv.groups_to).clone();
            let sections = snap.core.as_ref().unwrap().fields.get("sections").unwrap().into_owned();
            let local = out.value["local"].clone();
            (projects, jump, sections, groups_to, local)
        };

        let run_ref = |st: &State, ts: u64| -> (Value, Value, Value, Value, Value) {
            let cold_cache = std::sync::Mutex::new(RecentCache::default());
            let merged = super::super::merged::merged_projects(st, &[], &|_| false, &|_| String::new(), "desk", &[]);
            let cm = super::super::merged::CachedMerged::from_merged(&merged, st, &[]);
            let wk = WorldKey::of(st, &[], &mirrors, 0);
            let req = make_req(ts);
            let out = recent_unified_with_merged_env_presented(st, &[], &un, None, &req, ViewEnv {
                cache: Some(&cold_cache),
                world_key: Some(&wk),
                cached_merged: Some(&cm),
                mirrors: Some(&mirrors),
                reg_keep: Some(&reg_keep),
                defer_snap: false,
                ..ViewEnv::default()
            }).unwrap();
            let s = &out.value["shown"];
            (s["projects"].clone(), s["jump"].clone(), s["sections"].clone(), s["groupsTo"].clone(), out.value["local"].clone())
        };

        // 1. Cold warm
        let (p0, j0, s0, g0, l0) = run_deferred(&st, now_s);
        let (rp0, rj0, rs0, rg0, rl0) = run_ref(&st, now_s);
        assert_eq!(p0, rp0, "cold projects parity");
        assert_eq!(j0, rj0, "cold jump parity");
        assert_eq!(s0, rs0, "cold sections parity");
        assert_eq!(g0, rg0, "cold groupsTo parity");
        assert_eq!(l0, rl0, "cold local parity");

        // 2. Single-project turn end on p00 -> hits ProjectsPendingData::Assemble AND JumpOut::Pending!
        let glob0 = st.proj_sidebar_global_rev;
        st.apply(&json!({"$":"TurnChanged","thread":"t_00_00","state":"completed","at":now_s + 2}));
        assert_eq!(st.proj_sidebar_global_rev, glob0);
        let (p1, j1, s1, g1, l1) = run_deferred(&st, now_s + 2);
        let (rp1, rj1, rs1, rg1, rl1) = run_ref(&st, now_s + 2);
        assert_eq!(p1, rp1, "incremental single-project turn-end projects parity");
        assert_eq!(j1, rj1, "deferred JumpPending turn-end parity");
        assert_eq!(s1, rs1, "single-project turn-end sections parity");
        assert_eq!(g1, rg1, "single-project turn-end groupsTo parity");
        assert_eq!(l1, rl1, "single-project turn-end local parity");

        // 3. Another project (p05) gets a new thread (reorders projects + bumps p05 only)
        st.apply(&json!({"$":"ThreadCreated","id":"t_05_new","project":"p05","title":"Hot thread","at":now_s + 5}));
        assert_eq!(st.proj_sidebar_global_rev, glob0);
        let (p2, j2, s2, g2, l2) = run_deferred(&st, now_s + 5);
        let (rp2, rj2, rs2, rg2, rl2) = run_ref(&st, now_s + 5);
        assert_eq!(p2, rp2, "incremental reorder projects parity");
        assert_eq!(j2, rj2, "deferred JumpPending reorder parity");
        assert_eq!(s2, rs2, "reorder sections parity");
        assert_eq!(g2, rg2, "reorder groupsTo parity");
        assert_eq!(l2, rl2, "reorder local parity");

        // 4. `summary.<project_id>` does not wipe global rev and preserves parity
        st.apply(&json!({"$":"SettingSet","key":"summary.p00","value":"Project summary updated","at":now_s + 6}));
        assert_eq!(st.proj_sidebar_global_rev, glob0);
        let (p3, j3, s3, g3, l3) = run_deferred(&st, now_s + 6);
        let (rp3, rj3, rs3, rg3, rl3) = run_ref(&st, now_s + 6);
        assert_eq!(p3, rp3, "summary.<pid> projects parity");
        assert_eq!(j3, rj3, "summary.<pid> jump parity");
        assert_eq!(s3, rs3, "summary.<pid> sections parity");
        assert_eq!(g3, rg3, "summary.<pid> groupsTo parity");
        assert_eq!(l3, rl3, "summary.<pid> local parity");

        super::super::sections::clear_proj_row_cache();
        crate::sidebar::clear_plan_caches();
    }

    /// Comprehensive parity + Arc-reuse test for `CachedProjSection` + prepacked `sections_arcs`
    /// in `present.unified.pack` (`CoreFields` / `SnapFields` -> `HotValue::Array` -> `delta::diff_with_snaps`).
    /// Verifies exact JSON string (key-order) parity for `shown.sections`, `shown.sideTabs`,
    /// `sidebar_valid_until`, and `delta::diff_with_snaps` across:
    /// 1. Unchanged tick (section cache hits + `Arc::ptr_eq` across all cached sections)
    /// 2. Live-swarm update in one active project (unchanged sections keep `Arc::ptr_eq`, `active` updates)
    /// 3. Fold toggles (`sec:active.shut`, `sec:all`, `sec:quiet`, `sec:chats.shut`, `project-fold`)
    /// 4. Project pin / archive / group move / group rename
    /// 5. Search (`@f.pq`) and machine filter (`@machine`)
    #[test]
    fn sections_arc_cache_full_parity_and_delta() {
        let _lock = super::super::sections::proj_row_cache_test_lock();
        super::super::sections::clear_proj_row_cache();
        crate::sidebar::clear_plan_caches();

        let now_s = 1_750_000_000u64;
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s - 10_000}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.group.name.g_hw","value":"Hardware","at":now_s - 10_000}));

        // 16 projects:
        // - p00, p01: pinned
        // - p02..p09: active (recent bench)
        // - p10, p11: group g_hw (visited > ACTIVE ago, < QUIET ago)
        // - p12, p13: rest ("all" beyond BENCH or grouped)
        // - p14, p15: quiet (activity > 2w ago)
        for pi in 0..16usize {
            let pid = format!("p{pi:02}");
            let name = format!("Proj{pi:02}");
            assert!(st.apply(&json!({"$":"ProjectCreated","id":pid,"title":name,"root":format!("/home/user/ws/{pid}"),"at":now_s - 2_000_000})));
            let base_act = if pi >= 14 {
                now_s - 20 * 86400
            } else if pi >= 10 && pi <= 11 {
                now_s - 4 * 86400
            } else {
                now_s - 1000 - (pi as u64 * 120)
            };
            for ti in 0..4usize {
                let tid = format!("t_{pi:02}_{ti:02}");
                assert!(st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Task {pi}-{ti}"),"at":base_act - (ti as u64 * 60)})));
            }
        }
        // Pin p00, p01
        assert!(st.apply(&json!({"$":"SettingSet","key":"sidebar.pin.desk/p00","value":(now_s - 5000).to_string(),"at":now_s - 5000})));
        assert!(st.apply(&json!({"$":"SettingSet","key":"sidebar.pin.desk/p01","value":(now_s - 4000).to_string(),"at":now_s - 4000})));
        // Put p10, p11 in group g_hw
        assert!(st.apply(&json!({"$":"SettingSet","key":"sidebar.group.of.desk/p10","value":"g_hw","at":now_s - 4 * 86400})));
        assert!(st.apply(&json!({"$":"SettingSet","key":"sidebar.group.of.desk/p11","value":"g_hw","at":now_s - 4 * 86400})));
        // Add a Quick Chat
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"chat_01","project":crate::sidebar::CHATS,"title":"Quick note","at":now_s - 300})));
        // Add a live swarm on active project p02
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t_sw02_w1","project":"p02","title":"Worker 1","at":now_s - 400})));
        assert!(st.apply(&json!({"$":"RoomSet","id":"r_sw02","name":"Swarm P02","kind":"swarm","project":"p02","state":"active","members":"thread:t_sw02_w1","at":now_s - 400})));
        assert!(st.apply(&json!({"$":"TurnChanged","thread":"t_sw02_w1","state":"running","at":now_s - 200})));

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let cache = std::sync::Mutex::new(RecentCache::default());
        let reg_keep: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let mirrors = crate::mirror::Mirrors::default();
        let empty_far: HashMap<String, String> = HashMap::new();
        let empty_marks: HashMap<String, Value> = HashMap::new();
        let empty_rows: HashMap<String, Value> = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, rows: &empty_rows, here: "desk" };

        let make_req = |ts: u64, open_map: Value, drafts_map: Value| {
            json!({
                "action": "",
                "value": "",
                "hub": "h1",
                "now": ts * 1000,
                "generation": "1",
                "epoch": "1",
                "nativeSidebar": 1,
                "nativeKey": "00112233445566778899aabbccddeeff",
                "noOverlay": true,
                "target": {"kind": "thread", "id": "t_02_00"},
                "session": {"sel": "t_02_00", "open": open_map, "drafts": drafts_map, "rid": 1},
                "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
                "page": {"thread": "t_02_00", "rows": [], "before": 0, "hasMore": false},
                "hubInfo": {"models": "[]", "modelsProbedHere": true},
                "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
            })
        };

        let materialize_full = |out: &crate::presenter::Presented| -> Value {
            let mut full = out.value.clone();
            if let (Some(snap), Some(sm)) = (out.snap.as_ref(), full["shown"].as_object_mut()) {
                for &k in SNAP_SHOWN_KEYS {
                    if let Some(slot) = sm.get_mut(k) {
                        if slot.is_null() {
                            if let Some(v) = snap.get(k) {
                                *slot = v.into_owned();
                            }
                        }
                    }
                }
                if let Some(slot) = sm.get_mut("settingsPages") {
                    if slot.is_null() {
                        *slot = palette_pages_cached();
                    }
                }
            }
            full
        };

        let run_step = |label: &str, st: &State, ts: u64, open_map: Value, drafts_map: Value, prev: Option<(&crate::presenter::Presented, &Value)>| -> (crate::presenter::Presented, Value, u64) {
            let merged = super::super::merged::merged_projects(st, &[], &|_| false, &|_| String::new(), "desk", &[]);
            let cm = super::super::merged::CachedMerged::from_merged(&merged, st, &[]);
            let wk = WorldKey::of(st, &[], &mirrors, 0);
            let req = make_req(ts, open_map.clone(), drafts_map.clone());

            let out = rt.block_on(async {
                recent_unified_with_merged_env_presented(st, &[], &un, None, &req, ViewEnv {
                    cache: Some(&cache),
                    world_key: Some(&wk),
                    cached_merged: Some(&cm),
                    mirrors: Some(&mirrors),
                    reg_keep: Some(&reg_keep),
                    defer_snap: true,
                    ..ViewEnv::default()
                }).unwrap()
            });
            let cached_vu = cache.lock().unwrap().sidebar.last().map(|s| s.valid_until).unwrap_or(0);
            let full_cached = materialize_full(&out);

            // Reference: cold cache, defer_snap=false, ProjRowCache disabled
            super::super::sections::set_proj_row_cache_disabled(true);
            let cold_cache = std::sync::Mutex::new(RecentCache::default());
            let out_ref = recent_unified_with_merged_env_presented(st, &[], &un, None, &req, ViewEnv {
                cache: Some(&cold_cache),
                world_key: Some(&wk),
                cached_merged: Some(&cm),
                mirrors: Some(&mirrors),
                reg_keep: Some(&reg_keep),
                defer_snap: false,
                ..ViewEnv::default()
            }).unwrap();
            let ref_vu = cold_cache.lock().unwrap().sidebar.last().map(|s| s.valid_until).unwrap_or(0);
            super::super::sections::set_proj_row_cache_disabled(false);

            // Exact JSON string (including preserve_order key order!) for sections & sideTabs
            assert_eq!(
                serde_json::to_string(&full_cached["shown"]["sections"]).unwrap(),
                serde_json::to_string(&out_ref.value["shown"]["sections"]).unwrap(),
                "{label}: shown.sections JSON/key-order mismatch"
            );
            assert_eq!(
                serde_json::to_string(&full_cached["shown"]["sideTabs"]).unwrap(),
                serde_json::to_string(&out_ref.value["shown"]["sideTabs"]).unwrap(),
                "{label}: shown.sideTabs JSON/key-order mismatch"
            );
            assert_eq!(cached_vu, ref_vu, "{label}: sidebar_valid_until mismatch");

            if let Some((prev_out, prev_full)) = prev {
                let sctx = crate::delta::SnapDiffCtx {
                    old_snap: prev_out.snap.as_deref(),
                    new_snap: out.snap.as_deref(),
                    old_bots_in_body: prev_out.snap_bots_in_body,
                    new_bots_in_body: out.snap_bots_in_body,
                    ..Default::default()
                };
                let ops_snap = crate::delta::diff_with_snaps(&prev_out.value, &out.value, &sctx).unwrap();
                let ops_full = crate::delta::diff(prev_full, &full_cached).unwrap();
                assert_eq!(ops_snap, ops_full, "{label}: delta::diff_with_snaps vs full diff mismatch");
                let applied = crate::delta::apply(&ops_snap, prev_full);
                assert_eq!(
                    serde_json::to_string(&applied["shown"]["sections"]).unwrap(),
                    serde_json::to_string(&full_cached["shown"]["sections"]).unwrap(),
                    "{label}: delta::apply sections mismatch"
                );
            }
            (out, full_cached, cached_vu)
        };

        // Pass 1 (cold scope arm) + Pass 2 (populate ProjRowCache & CachedProjSection)
        let (out0, full0, _) = run_step("cold", &st, now_s, json!({}), json!({}), None);
        // Clear SidebarSnap/Core so pass 2 actually runs sections.rs
        cache.lock().unwrap().sidebar.clear();
        cache.lock().unwrap().core.clear();
        let (out1, full1, _) = run_step("warm_populate", &st, now_s, json!({}), json!({}), Some((&out0, &full0)));

        // 1. Unchanged tick (force SidebarCore miss via cache clear so sections.rs runs):
        //    verifies CachedProjSection hits + Arc::ptr_eq on pinned, active, group:g_hw, quiet, chats!
        cache.lock().unwrap().sidebar.clear();
        cache.lock().unwrap().core.clear();
        let sec_hits_before = super::super::sections::proj_section_cache_hits();
        let (out2, full2, _) = run_step("unchanged_tick", &st, now_s, json!({}), json!({}), Some((&out1, &full1)));
        let sec_hits_after = super::super::sections::proj_section_cache_hits();
        assert!(sec_hits_after > sec_hits_before, "unchanged tick must hit CachedProjSection");
        {
            let arr1 = out1.snap.as_ref().unwrap().try_get_hot_array("sections").expect("sections hot array 1");
            let arr2 = out2.snap.as_ref().unwrap().try_get_hot_array("sections").expect("sections hot array 2");
            for sid in ["pinned", "active", "group:g_hw", "quiet", "chats"] {
                let a = arr1.iter().find(|s| s["id"] == sid).unwrap_or_else(|| panic!("missing {sid} in arr1"));
                let b = arr2.iter().find(|s| s["id"] == sid).unwrap_or_else(|| panic!("missing {sid} in arr2"));
                assert!(Arc::ptr_eq(a, b), "unchanged tick must preserve Arc::ptr_eq for section {sid}");
            }
        }

        // 2. Live-swarm update in ONE active project (p02):
        //    active updates, while pinned / group:g_hw / quiet / chats keep Arc::ptr_eq!
        assert!(st.apply(&json!({"$":"RoomPosted","room":"r_sw02","id":"rp_sw1","from":"w1","text":"progress update","at":now_s + 2})));
        let (out3, full3, _) = run_step("live_swarm_update", &st, now_s + 2, json!({}), json!({}), Some((&out2, &full2)));
        {
            let arr2 = out2.snap.as_ref().unwrap().try_get_hot_array("sections").expect("sections hot array 2");
            let arr3 = out3.snap.as_ref().unwrap().try_get_hot_array("sections").expect("sections hot array 3");
            for sid in ["pinned", "group:g_hw", "quiet", "chats"] {
                let a = arr2.iter().find(|s| s["id"] == sid).unwrap();
                let b = arr3.iter().find(|s| s["id"] == sid).unwrap();
                assert!(Arc::ptr_eq(a, b), "single-project swarm update must preserve Arc::ptr_eq for unchanged section {sid}");
            }
        }

        // 3. Fold toggles (sec:active.shut, sec:quiet, sec:chats.shut, project-fold)
        let (out4, full4, _) = run_step("fold_active_shut", &st, now_s + 3, json!({"sec:active.shut": true}), json!({}), Some((&out3, &full3)));
        let (out5, full5, _) = run_step("fold_quiet_open", &st, now_s + 3, json!({"sec:quiet": true}), json!({}), Some((&out4, &full4)));
        let (out6, full6, _) = run_step("fold_chats_shut", &st, now_s + 3, json!({"sec:chats.shut": true}), json!({}), Some((&out5, &full5)));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.fold.desk/p03","value":(now_s + 4).to_string(),"at":now_s + 4}));
        let (out7, full7, _) = run_step("project_fold", &st, now_s + 4, json!({}), json!({}), Some((&out6, &full6)));

        // 4. Project pin, archive (made quiet), group move, group rename
        st.apply(&json!({"$":"SettingSet","key":"sidebar.pin.desk/p04","value":(now_s + 5).to_string(),"at":now_s + 5}));
        let (out8, full8, _) = run_step("project_pin", &st, now_s + 5, json!({}), json!({}), Some((&out7, &full7)));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.archived.desk/p05","value":(now_s + 6).to_string(),"at":now_s + 6}));
        let (out9, full9, _) = run_step("project_archive_quiet", &st, now_s + 6, json!({}), json!({}), Some((&out8, &full8)));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.group.of.desk/p06","value":"g_hw","at":now_s + 7}));
        let (out10, full10, _) = run_step("project_group_move", &st, now_s + 7, json!({}), json!({}), Some((&out9, &full9)));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.group.name.g_hw","value":"Hardware Renamed","at":now_s + 8}));
        let (out11, full11, _) = run_step("group_rename", &st, now_s + 8, json!({}), json!({}), Some((&out10, &full10)));

        // 5. Search query & machine filter
        let (out12, full12, _) = run_step("search_query", &st, now_s + 9, json!({}), json!({"@f.pq": "Proj0"}), Some((&out11, &full11)));
        let (_out13, _full13, _) = run_step("machine_filter", &st, now_s + 10, json!({}), json!({"@machine": "@here"}), Some((&out12, &full12)));

        super::super::sections::clear_proj_row_cache();
        crate::sidebar::clear_plan_caches();
    }

    /// Release microbenchmark comparing:
    ///   - `75793cacfd` (pre-3286: `sections` packed as `HotValue::One`, `view.delta` walks full `Value::Array`)
    ///   - `c980edfaed` (PR #3286: `SidebarMap` runs `value_eq_ordered_bounded(..., 2048)` per section in `pack`, `view.delta` uses `HotValue::Array`)
    ///   - `this_fix` (`CachedProjSection` + prepacked `sections_arcs` in `pack` with zero deep walk, `view.delta` uses `HotValue::Array`)
    /// Run with: `scripts/cargo-q test --release --offline --bin backplane-hub bench_sections_pack_delta_3286 -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_sections_pack_delta_3286() {
        use std::time::Instant;
        let _lock = super::super::sections::proj_row_cache_test_lock();
        super::super::sections::clear_proj_row_cache();
        crate::sidebar::clear_plan_caches();

        let now_s = 1_750_000_000u64;
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s - 10_000}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.group.name.g_hw","value":"Hardware","at":now_s - 10_000}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.group.name.g_fw","value":"Firmware","at":now_s - 10_000}));

        // 40 projects, 25 threads each = 1000 threads:
        // 4 pinned, 12 active, 8 in 2 open groups, 10 in all, 6 in quiet + quick chats + live swarms
        for pi in 0..40usize {
            let pid = format!("p{pi:02}");
            assert!(st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:02}"),"root":format!("/home/user/ws/{pid}"),"at":now_s - 2_000_000})));
            let base_act = if pi >= 34 {
                now_s - 20 * 86400
            } else if (16..24).contains(&pi) {
                now_s - 4 * 86400
            } else {
                now_s - 600 - (pi as u64 * 90)
            };
            for ti in 0..25usize {
                let tid = format!("t_{pi:02}_{ti:02}");
                assert!(st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Work item {pi}-{ti} on board layout"),"at":base_act - (ti as u64 * 30)})));
            }
        }
        for pi in 0..4usize {
            assert!(st.apply(&json!({"$":"SettingSet","key":format!("sidebar.pin.desk/p{pi:02}"),"value":(now_s - 5000 + pi as u64).to_string(),"at":now_s - 5000})));
        }
        for pi in 16..20usize {
            assert!(st.apply(&json!({"$":"SettingSet","key":format!("sidebar.group.of.desk/p{pi:02}"),"value":"g_hw","at":now_s - 4 * 86400})));
        }
        for pi in 20..24usize {
            assert!(st.apply(&json!({"$":"SettingSet","key":format!("sidebar.group.of.desk/p{pi:02}"),"value":"g_fw","at":now_s - 4 * 86400})));
        }
        for ci in 0..5usize {
            assert!(st.apply(&json!({"$":"ThreadCreated","id":format!("chat_{ci:02}"),"project":crate::sidebar::CHATS,"title":format!("Quick chat {ci}"),"at":now_s - 200 - ci as u64 * 10})));
        }
        // Live swarm on active project p05
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t_sw05_w1","project":"p05","title":"Worker 1","at":now_s - 300})));
        assert!(st.apply(&json!({"$":"RoomSet","id":"r_sw05","name":"Swarm P05","kind":"swarm","project":"p05","state":"active","members":"thread:t_sw05_w1","at":now_s - 300})));
        assert!(st.apply(&json!({"$":"TurnChanged","thread":"t_sw05_w1","state":"running","at":now_s - 150})));

        let open_set: HashSet<String> = ["sec:group:g_hw", "sec:group:g_fw"].into_iter().map(str::to_string).collect();
        let sc = super::super::sections::Ctx { hub: "h1", now: now_s, query: "", open: &open_set, selected: "t_05_00" };

        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let iters = 120usize;

        let stats = |mut samples: Vec<f64>| -> (f64, f64, f64) {
            samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let p50 = samples[samples.len() / 2];
            let p95 = samples[(samples.len() * 95) / 100];
            let mean = samples.iter().sum::<f64>() / samples.len() as f64;
            (p50, p95, mean)
        };

        // Warm up CachedMerged & ProjRowCache (2 passes)
        let merged_base = super::super::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let cm_base = super::super::merged::CachedMerged::from_merged(&merged_base, &st, &[]);
        let mut cached_chats_arc: Option<Arc<Value>> = None;
        for _ in 0..2 {
            let (mut rows, def) = cm_base.hydrate_lazy_all(&st, &[]);
            let (_s, _, _, bc, _) = super::super::sections::build_and_jump_cached_with_page_lazy_far_deferred_arcs(
                &st, &[], &mut rows,
                super::super::sections::LazySource { cm: &cm_base, deferred: &def },
                &Value::Null, &sc, Some(Value::Null), Some(Value::Null), cached_chats_arc.clone(), None, false,
            );
            if let Some(bc) = bc { cached_chats_arc = Some(bc); }
        }

        // Use a single mutable State that posts a swarm message each tick so ProjRowScopeKey (`st_ptr`, `state_id`) stays stable, just like the live hub!
        let body_stub = json!({"shown": {"sections": null, "sideTabs": null, "bots": null}});

        let (sec_new, pack_new, delta_new, sec_old_like, pack_7579, delta_7579, pack_c980, delta_c980) = rt.block_on(async {
            tokio::task::spawn_blocking(|| {}).await.unwrap();

            // --- 1. THIS FIX: CachedProjSection + prepacked sections_arcs (zero value_eq_ordered_bounded) ---
            let mut sec_new_s = Vec::with_capacity(iters);
            let mut pack_new_s = Vec::with_capacity(iters);
            let mut delta_new_s = Vec::with_capacity(iters);
            let mut prev_snap: Option<Arc<SnapFields>> = None;
            let mut prev_core_ref: Option<Arc<CoreFields>> = None;

            for i in 0..(iters + 5) {
                let tick_ts = now_s + 1 + i as u64;
                let sc_tick = super::super::sections::Ctx { hub: "h1", now: tick_ts, query: "", open: &open_set, selected: "t_05_00" };
                assert!(st.apply(&json!({"$":"RoomPosted","room":"r_sw05","id":format!("rp_{i}"),"from":"w1","text":format!("msg {i}"),"at":tick_ts})));
                // Also toggle a thread title in p05 so `active` genuinely changes its JSON every tick
                // (while pinned, group:g_hw, group:g_fw, all, quiet, chats stay unchanged).
                assert!(st.apply(&json!({"$":"ThreadRenamed","id":"t_05_01","title":format!("Work item 5-1 rev {i}"),"at":tick_ts})));
                let merged = super::super::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
                let cm = super::super::merged::CachedMerged::from_merged(&merged, &st, &[]);
                let (mut rows, def) = cm.hydrate_lazy_all(&st, &[]);
                let t0 = Instant::now();
                let (secs_arcs, _, _, _, _) = super::super::sections::build_and_jump_cached_with_page_lazy_far_deferred_arcs(
                    &st, &[], &mut rows,
                    super::super::sections::LazySource { cm: &cm, deferred: &def },
                    &Value::Null, &sc_tick, Some(Value::Null), Some(Value::Null), cached_chats_arc.clone(), None, false,
                );
                let dt_sec = t0.elapsed().as_secs_f64() * 1000.0;

                let mut core_map = serde_json::Map::new();
                core_map.insert("sideTabs".into(), json!([{"id":"focus","count":1},{"id":"projects","count":40}]));
                core_map.insert("bots".into(), json!([]));
                let t1 = Instant::now();
                let mut discarded = Vec::new();
                let mut work = Vec::new();
                let sp = crate::retained::Packed::new_pending_array(secs_arcs, &mut work);
                let cf = Arc::new(CoreFields::from_map_with_prepacked_into(
                    core_map,
                    prev_core_ref.as_deref().map(|c| &c.fields),
                    vec![("sections".into(), sp)],
                    &mut discarded,
                    &mut work,
                ));
                let sf = Arc::new(SnapFields::from_map_with_prepacked_into(
                    i as u64 + 1, 1, serde_json::Map::new(), Some(Arc::clone(&cf)), None, None, Vec::new(), &mut discarded, &mut work,
                ));
                crate::retained::Packed::spawn_deferred_batch(work);
                let dt_pack = t1.elapsed().as_secs_f64() * 1000.0;

                let mut dt_delta = 0.0;
                if let Some(ps) = prev_snap.as_deref() {
                    let sctx = crate::delta::SnapDiffCtx { old_snap: Some(ps), new_snap: Some(sf.as_ref()), ..Default::default() };
                    let t2 = Instant::now();
                    let ops = crate::delta::diff_with_snaps(&body_stub, &body_stub, &sctx).unwrap();
                    dt_delta = t2.elapsed().as_secs_f64() * 1000.0;
                    std::hint::black_box(ops);
                }
                if i >= 5 {
                    sec_new_s.push(dt_sec);
                    pack_new_s.push(dt_pack);
                    delta_new_s.push(dt_delta);
                }
                prev_core_ref = Some(cf);
                prev_snap = Some(sf);
            }

            // Prepare two materialized section arrays (v0 and v1 differing only in p05 live swarm) for 75793cacfd & c980edfaed comparisons
            assert!(st.apply(&json!({"$":"RoomPosted","room":"r_sw05","id":"rp_cmp0","from":"w1","text":"cmp 0","at":now_s + 2})));
            let m0 = super::super::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
            let cm0 = super::super::merged::CachedMerged::from_merged(&m0, &st, &[]);
            let (mut r0, d0) = cm0.hydrate_lazy_all(&st, &[]);
            let (sec_v0, _, _, _, _) = super::super::sections::build_and_jump_cached_with_page_lazy_far_deferred(
                &st, &[], &mut r0, super::super::sections::LazySource { cm: &cm0, deferred: &d0 },
                &Value::Null, &sc, Some(Value::Null), Some(Value::Null), None, None, false,
            );
            assert!(st.apply(&json!({"$":"RoomPosted","room":"r_sw05","id":"rp_cmp1","from":"w1","text":"cmp 1","at":now_s + 3})));
            let m1 = super::super::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
            let cm1 = super::super::merged::CachedMerged::from_merged(&m1, &st, &[]);
            let (mut r1, d1) = cm1.hydrate_lazy_all(&st, &[]);
            let (sec_v1, _, _, _, _) = super::super::sections::build_and_jump_cached_with_page_lazy_far_deferred(
                &st, &[], &mut r1, super::super::sections::LazySource { cm: &cm1, deferred: &d1 },
                &Value::Null, &sc, Some(Value::Null), Some(Value::Null), None, None, false,
            );

            // Also measure sections build WITHOUT section cache (materializing Value::Array via Value::clone like pre-fix)
            let mut sec_old_s = Vec::with_capacity(iters);
            for i in 0..(iters + 5) {
                let sec_in = if i % 2 == 0 { &sec_v0 } else { &sec_v1 };
                let t0 = Instant::now();
                let cloned = sec_in.clone();
                let dt = t0.elapsed().as_secs_f64() * 1000.0;
                std::hint::black_box(cloned);
                if i >= 5 { sec_old_s.push(dt); }
            }

            // --- 2. 75793cacfd BASELINE: sections skipped in from_reusing -> HotValue::One; delta diffs full Value::Array ---
            let mut pack_7579_s = Vec::with_capacity(iters);
            let mut delta_7579_s = Vec::with_capacity(iters);
            let mut prev_snap_7579: Option<Arc<SnapFields>> = None;
            let mut prev_core_7579: Option<Arc<CoreFields>> = None;
            for i in 0..(iters + 5) {
                let sec_val = if i % 2 == 0 { sec_v0.clone() } else { sec_v1.clone() };
                let mut core_map = serde_json::Map::new();
                core_map.insert("sections".into(), sec_val);
                core_map.insert("sideTabs".into(), json!([{"id":"focus","count":1},{"id":"projects","count":40}]));
                core_map.insert("bots".into(), json!([]));
                let t1 = Instant::now();
                let mut discarded = Vec::new();
                let mut work = Vec::new();
                let cf = Arc::new(CoreFields::from_map_collecting_into(
                    core_map,
                    prev_core_7579.as_deref().map(|c| &c.fields),
                    &mut discarded,
                    &mut work,
                ));
                let sf = Arc::new(SnapFields::from_map_with_prepacked_into(
                    i as u64 + 1, 1, serde_json::Map::new(), Some(Arc::clone(&cf)), None, None, Vec::new(), &mut discarded, &mut work,
                ));
                crate::retained::Packed::spawn_deferred_batch(work);
                let dt_pack = t1.elapsed().as_secs_f64() * 1000.0;

                let mut dt_delta = 0.0;
                if let Some(ps) = prev_snap_7579.as_deref() {
                    let sctx = crate::delta::SnapDiffCtx { old_snap: Some(ps), new_snap: Some(sf.as_ref()), ..Default::default() };
                    let t2 = Instant::now();
                    let ops = crate::delta::diff_with_snaps(&body_stub, &body_stub, &sctx).unwrap();
                    dt_delta = t2.elapsed().as_secs_f64() * 1000.0;
                    std::hint::black_box(ops);
                }
                if i >= 5 {
                    pack_7579_s.push(dt_pack);
                    delta_7579_s.push(dt_delta);
                }
                prev_core_7579 = Some(cf);
                prev_snap_7579 = Some(sf);
            }

            // --- 3. c980edfaed (PR #3286): value_eq_ordered_bounded(..., 2048) per section inside pack ---
            let mut pack_c980_s = Vec::with_capacity(iters);
            let mut delta_c980_s = Vec::with_capacity(iters);
            let mut prev_snap_c980: Option<Arc<SnapFields>> = None;
            let mut prev_core_c980: Option<Arc<CoreFields>> = None;
            for i in 0..(iters + 5) {
                let sec_val = if i % 2 == 0 { sec_v0.clone() } else { sec_v1.clone() };
                let mut core_map = serde_json::Map::new();
                core_map.insert("sideTabs".into(), json!([{"id":"focus","count":1},{"id":"projects","count":40}]));
                core_map.insert("bots".into(), json!([]));
                let t1 = Instant::now();
                let mut discarded = Vec::new();
                let mut work = Vec::new();
                let prev_arr = prev_core_c980.as_deref()
                    .and_then(|c| c.fields.field("sections"))
                    .and_then(crate::retained::Packed::try_get_hot_array);
                let Value::Array(arr) = sec_val else { unreachable!() };
                let mut items: Vec<Arc<Value>> = Vec::with_capacity(arr.len());
                for sec in arr {
                    let mut reused_sec = None;
                    if let Some(pa) = prev_arr.as_deref() {
                        if let Some(sid) = sec.get("id").and_then(Value::as_str) {
                            if let Some(old_sec) = pa.iter().find(|o| o.get("id").and_then(Value::as_str) == Some(sid)) {
                                let mut budget = 2048;
                                if crate::delta::value_eq_ordered_bounded(old_sec.as_ref(), &sec, &mut budget) {
                                    reused_sec = Some(Arc::clone(old_sec));
                                }
                            }
                        }
                    }
                    if let Some(old_arc) = reused_sec {
                        discarded.push(sec);
                        items.push(old_arc);
                    } else {
                        items.push(Arc::new(sec));
                    }
                }
                let sp = crate::retained::Packed::new_pending_array(items, &mut work);
                let cf = Arc::new(CoreFields::from_map_with_prepacked_into(
                    core_map,
                    prev_core_c980.as_deref().map(|c| &c.fields),
                    vec![("sections".into(), sp)],
                    &mut discarded,
                    &mut work,
                ));
                let sf = Arc::new(SnapFields::from_map_with_prepacked_into(
                    i as u64 + 1, 1, serde_json::Map::new(), Some(Arc::clone(&cf)), None, None, Vec::new(), &mut discarded, &mut work,
                ));
                crate::retained::Packed::spawn_deferred_batch(work);
                let dt_pack = t1.elapsed().as_secs_f64() * 1000.0;

                let mut dt_delta = 0.0;
                if let Some(ps) = prev_snap_c980.as_deref() {
                    let sctx = crate::delta::SnapDiffCtx { old_snap: Some(ps), new_snap: Some(sf.as_ref()), ..Default::default() };
                    let t2 = Instant::now();
                    let ops = crate::delta::diff_with_snaps(&body_stub, &body_stub, &sctx).unwrap();
                    dt_delta = t2.elapsed().as_secs_f64() * 1000.0;
                    std::hint::black_box(ops);
                }
                if i >= 5 {
                    pack_c980_s.push(dt_pack);
                    delta_c980_s.push(dt_delta);
                }
                prev_core_c980 = Some(cf);
                prev_snap_c980 = Some(sf);
            }

            (
                stats(sec_new_s),
                stats(pack_new_s),
                stats(delta_new_s),
                stats(sec_old_s),
                stats(pack_7579_s),
                stats(delta_7579_s),
                stats(pack_c980_s),
                stats(delta_c980_s),
            )
        });

        eprintln!("=== bench_sections_pack_delta_3286 (40 projects x 25 threads, single-project swarm tick, N={iters}) ===");
        eprintln!("present.sections (this_fix):         p50={:.3}ms  p95={:.3}ms  mean={:.3}ms  (sec_clone_saved_ref mean={:.3}ms)", sec_new.0, sec_new.1, sec_new.2, sec_old_like.2);
        eprintln!("present.unified.pack (75793cacfd):   p50={:.3}ms  p95={:.3}ms  mean={:.3}ms", pack_7579.0, pack_7579.1, pack_7579.2);
        eprintln!("present.unified.pack (c980edfaed):   p50={:.3}ms  p95={:.3}ms  mean={:.3}ms", pack_c980.0, pack_c980.1, pack_c980.2);
        eprintln!("present.unified.pack (this_fix):     p50={:.3}ms  p95={:.3}ms  mean={:.3}ms", pack_new.0, pack_new.1, pack_new.2);
        eprintln!("view.delta (75793cacfd):             p50={:.3}ms  p95={:.3}ms  mean={:.3}ms", delta_7579.0, delta_7579.1, delta_7579.2);
        eprintln!("view.delta (c980edfaed):             p50={:.3}ms  p95={:.3}ms  mean={:.3}ms", delta_c980.0, delta_c980.1, delta_c980.2);
        eprintln!("view.delta (this_fix):               p50={:.3}ms  p95={:.3}ms  mean={:.3}ms", delta_new.0, delta_new.1, delta_new.2);
        eprintln!("COMBINED pack+delta (75793cacfd):    mean={:.3}ms", pack_7579.2 + delta_7579.2);
        eprintln!("COMBINED pack+delta (c980edfaed):    mean={:.3}ms", pack_c980.2 + delta_c980.2);
        eprintln!("COMBINED pack+delta (this_fix):      mean={:.3}ms", pack_new.2 + delta_new.2);
        eprintln!("COMBINED sec+pack+delta (this_fix):  mean={:.3}ms", sec_new.2 + pack_new.2 + delta_new.2);

        super::super::sections::clear_proj_row_cache();
        crate::sidebar::clear_plan_caches();
    }

    #[test]
    fn shared_join_incremental_local_parity_and_bench() {
        use std::time::Instant;
        let _guard = crate::sidebar::plan_cache_test_lock();
        shared_join_cache_clear();

        let now = 2_000_000_000u64;
        let mut st = State::new();
        st.lean = true;
        let mut far1 = State::new();
        far1.lean = true;
        let mut far2 = State::new();
        far2.lean = true;

        // 112 local projects, 15,500 local threads (p000 has 5,000 threads like Backplane).
        for pi in 0..112usize {
            let pid = format!("p{pi:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi}"),"root":format!("/home/user/proj-{pi}"),"at":now - 10_000_000 + pi as u64}));
            if pi < 10 {
                let fid1 = format!("L1~fp{pi:03}");
                far1.apply(&json!({"$":"ProjectCreated","id":fid1,"title":format!("Project {pi}"),"root":format!("C:/proj-{pi}"),"at":now - 10_000_000 + pi as u64}));
                for rti in 0..20usize {
                    far1.apply(&json!({"$":"ThreadCreated","id":format!("L1~ft_{pi:02}_{rti:02}"),"project":fid1,"title":format!("Win {pi}-{rti}"),"at":now - 500_000 + (rti as u64) * 100}));
                }
            }
            if pi < 5 {
                let fid2 = format!("L2~mp{pi:03}");
                far2.apply(&json!({"$":"ProjectCreated","id":fid2,"title":format!("Project {pi}"),"root":format!("/Users/user/proj-{pi}"),"at":now - 10_000_000 + pi as u64}));
                for rti in 0..15usize {
                    far2.apply(&json!({"$":"ThreadCreated","id":format!("L2~mt_{pi:02}_{rti:02}"),"project":fid2,"title":format!("Mac {pi}-{rti}"),"at":now - 400_000 + (rti as u64) * 100}));
                }
            }
        }
        for ti in 0..15_500usize {
            let pid = if ti < 5_000 { "p000".to_string() } else { format!("p{:03}", 1 + (ti % 111)) };
            let tid = format!("t_{ti:05}");
            let at = now - 2_000_000 + (ti as u64) * 10;
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {ti}"),"at":at}));
        }
        // Offline registry project paired with p000 + standalone offline project.
        let m = crate::mirror::Mirrors::default();
        m.set_here("desk");
        let reg = Arc::new(vec![
            super::super::merged::RegProject {
                key: "desk/p000".into(),
                name: "Project 0".into(),
                origin: String::new(),
                machines: vec![super::super::merged::RegMachine { machine: "offline-box".into(), id: "op0".into(), folder: "/off/p0".into(), seen: now - 1000 }],
                threads: vec![super::super::merged::RegThread { machine: "offline-box".into(), id: "off~t0".into(), title: "Offline task".into(), status: "done".into(), activity: now - 900, pinned: false }],
            },
            super::super::merged::RegProject {
                key: "github.com/acme/solo-off".into(),
                name: "Solo Offline".into(),
                origin: "github.com/acme/solo-off".into(),
                machines: vec![super::super::merged::RegMachine { machine: "offline-box".into(), id: "op9".into(), folder: "/off/solo".into(), seen: now - 500 }],
                threads: vec![super::super::merged::RegThread { machine: "offline-box".into(), id: "off~t9".into(), title: "Solo off".into(), status: "idle".into(), activity: now - 500, pinned: false }],
            },
        ]);
        // Hand-link p001 to far1's L1~fp001 to test paired local+far incremental rebuild.
        st.apply(&json!({"$":"SettingSet","key":"project.link.p001","value":"paired-key-1","at":now - 100}));
        far1.apply(&json!({"$":"SettingSet","key":"project.link.fp001","value":"paired-key-1","at":now - 100}));

        let assert_join_parity = |st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors, reg: &Arc<Vec<super::super::merged::RegProject>>, label: &str| {
            let (j_inc, cm_inc, _) = shared_join_and_merged(st, far, m, reg);
            let (j_full, full_merged) = join_full_with_merged_reg(st, far, m, reg);
            let cm_full = super::super::merged::CachedMerged::from_merged(&full_merged, st, far);

            assert_eq!(j_inc.far, j_full.far, "{label}: Join::far mismatch");
            assert_eq!(j_inc.rows, j_full.rows, "{label}: Join::rows mismatch");

            let hy_inc = cm_inc.hydrate(st, far);
            let hy_full = cm_full.hydrate(st, far);
            assert_eq!(hy_inc.len(), hy_full.len(), "{label}: project count mismatch");
            for (a, b) in hy_inc.iter().zip(hy_full.iter()) {
                assert_eq!(
                    (a.key.as_ref(), a.name.as_ref(), a.here.as_deref(), a.last_activity, a.ids.as_ref(), a.machines.as_ref(), a.icon, a.color.as_ref(), a.css),
                    (b.key.as_ref(), b.name.as_ref(), b.here.as_deref(), b.last_activity, b.ids.as_ref(), b.machines.as_ref(), b.icon, b.color.as_ref(), b.css),
                    "{label}: project metadata mismatch for {}",
                    b.key
                );
                assert_eq!(a.threads.len(), b.threads.len(), "{label}: thread count mismatch for {}", b.key);
                for (ta, tb) in a.threads.iter().zip(b.threads.iter()) {
                    assert_eq!(
                        (ta.machine.as_ref(), ta.id.as_ref(), ta.title.as_ref(), ta.activity, ta.pinned, ta.archived, ta.status.as_ref(), ta.src.is_some()),
                        (tb.machine.as_ref(), tb.id.as_ref(), tb.title.as_ref(), tb.activity, tb.pinned, tb.archived, tb.status.as_ref(), tb.src.is_some()),
                        "{label}: thread mismatch in {}",
                        b.key
                    );
                }
            }
        };

        let far = vec![("win01".to_string(), &far1), ("mac01".to_string(), &far2)];
        // Prime SHARED_JOIN_CACHE
        assert_join_parity(&st, &far, &m, &reg, "initial cold");

        // 1. Local ThreadCreated in paired project p001 + independent TurnChanged in p002
        let incr0 = shared_join_incr_hits();
        st.apply(&json!({"$":"TurnChanged","thread":"t_06000","state":"running","at":now + 5}));
        st.apply(&json!({"$":"ThreadCreated","id":"t_new_paired","project":"p001","title":"New paired","at":now + 10}));
        assert_join_parity(&st, &far, &m, &reg, "ThreadCreated on paired p001 + TurnChanged on p002");
        assert!(shared_join_incr_hits() > incr0, "expected incremental join hit");

        // 2. Local ThreadDeleted on p001
        let incr1 = shared_join_incr_hits();
        st.apply(&json!({"$":"ThreadDeleted","id":"t_new_paired","at":now + 12}));
        assert_join_parity(&st, &far, &m, &reg, "ThreadDeleted on paired p001");
        assert!(shared_join_incr_hits() > incr1, "expected incremental join hit on ThreadDeleted");

        // 3. ThreadProjectSet moving thread between p001 and p003
        let incr2 = shared_join_incr_hits();
        st.apply(&json!({"$":"ThreadCreated","id":"t_move","project":"p001","title":"Move me","at":now + 15}));
        assert_join_parity(&st, &far, &m, &reg, "before ThreadProjectSet");
        st.apply(&json!({"$":"ThreadProjectSet","id":"t_move","project":"p003","at":now + 16}));
        assert_join_parity(&st, &far, &m, &reg, "after ThreadProjectSet p001->p003");
        assert!(shared_join_incr_hits() >= incr2 + 2);

        // 4. RunSet hides a thread from p003
        let incr3 = shared_join_incr_hits();
        st.apply(&json!({"$":"RunSet","thread":"t_move","bot":"b1","conv":"c1","mail":"m1","at":now + 18}));
        assert_join_parity(&st, &far, &m, &reg, "after RunSet");
        assert!(shared_join_incr_hits() > incr3);

        // 5. ThreadMerged
        let incr4 = shared_join_incr_hits();
        st.apply(&json!({"$":"ThreadMerged","id":"t_05001","url":"https://example.org/pr/1","at":now + 20}));
        assert_join_parity(&st, &far, &m, &reg, "after ThreadMerged");
        assert!(shared_join_incr_hits() > incr4);

        // 6. Topology change (ProjectCreated) must do full rebuild cleanly
        let incr5 = shared_join_incr_hits();
        st.apply(&json!({"$":"ProjectCreated","id":"p_extra","title":"Extra","root":"/home/user/extra","at":now + 25}));
        assert_join_parity(&st, &far, &m, &reg, "after ProjectCreated topology change");
        assert_eq!(shared_join_incr_hits(), incr5, "ProjectCreated must NOT take incremental path");

        // 7. Microbenchmark: BEFORE (full join_full_with_merged_reg + CachedMerged::from_merged) vs AFTER (incremental shared_join_and_merged)
        let iters = 20usize;
        let t_full = Instant::now();
        for i in 0..iters {
            st.apply(&json!({"$":"ThreadCreated","id":format!("t_bench_full_{i}"),"project":"p002","title":"Bench","at":now + 100 + i as u64}));
            let (_j, merged) = join_full_with_merged_reg(&st, &far, &m, &reg);
            let _cm = super::super::merged::CachedMerged::from_merged(&merged, &st, &far);
        }
        let full_ms = t_full.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // Prime cache then benchmark incremental local updates on p002 (small) and p000 (5k threads)
        let _ = shared_join_and_merged(&st, &far, &m, &reg);
        let t_inc_small = Instant::now();
        for i in 0..iters {
            st.apply(&json!({"$":"ThreadCreated","id":format!("t_bench_inc_{i}"),"project":"p002","title":"Bench","at":now + 200 + i as u64}));
            let _ = shared_join_and_merged(&st, &far, &m, &reg);
        }
        let inc_small_ms = t_inc_small.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t_inc_big = Instant::now();
        for i in 0..iters {
            st.apply(&json!({"$":"ThreadCreated","id":format!("t_bench_big_{i}"),"project":"p000","title":"Bench","at":now + 300 + i as u64}));
            let _ = shared_join_and_merged(&st, &far, &m, &reg);
        }
        let inc_big_ms = t_inc_big.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH present.recent.join (15,500 threads, 112 projs, 2 far peers): full={full_ms:.3}ms -> incr(small_proj)={inc_small_ms:.3}ms ({:.1}x), incr(5k_proj)={inc_big_ms:.3}ms ({:.1}x)",
            full_ms / inc_small_ms.max(0.0001),
            full_ms / inc_big_ms.max(0.0001),
        );
        shared_join_cache_clear();
    }

    #[test]
    fn query_inv_projects_deferred_parity_and_delta() {
        let _lock = super::super::sections::proj_row_cache_test_lock();
        super::super::sections::clear_proj_row_cache();
        crate::sidebar::clear_plan_caches();

        let now_s = 1_750_000_000u64;
        let mut st = State::new();
        st.lean = true;
        assert!(st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s - 10_000})));

        for pi in 0..12usize {
            let pid = format!("p{pi:02}");
            let title = if pi < 3 { format!("AlphaProj{pi:02}") } else if pi < 6 { format!("BetaProj{pi:02}") } else { format!("GammaProj{pi:02}") };
            assert!(st.apply(&json!({"$":"ProjectCreated","id":pid,"title":title,"root":format!("/home/user/ws/{pid}"),"at":now_s - 2_000_000})));
            for ti in 0..3usize {
                let tid = format!("t_{pi:02}_{ti:02}");
                assert!(st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Work {pi}-{ti}"),"at":now_s - 1000 - (pi as u64 * 60 + ti as u64 * 10)})));
            }
        }
        // Bots and rooms: some match "alpha", some match "beta", most match neither.
        assert!(st.apply(&json!({"$":"BotSet","id":"b_alpha","name":"AlphaBot","thread":"t_00_00","persona":"Alpha helper","color":"#ff0000","at":now_s - 5000})));
        assert!(st.apply(&json!({"$":"BotSet","id":"b_gamma","name":"GammaBot","thread":"t_06_00","persona":"Other","color":"#00ff00","at":now_s - 5000})));
        for ri in 0..20usize {
            let rid = format!("r_{ri:02}");
            let rname = if ri < 2 { format!("Alpha Room {ri}") } else if ri < 4 { format!("Beta Room {ri}") } else { format!("General Room {ri}") };
            assert!(st.apply(&json!({"$":"RoomSet","id":rid,"name":rname,"kind":"room","members":"bot:b_alpha","at":now_s - 4000})));
        }

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let cache = std::sync::Mutex::new(RecentCache::default());
        let reg_keep: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let mirrors = crate::mirror::Mirrors::default();
        let empty_far: HashMap<String, String> = HashMap::new();
        let empty_marks: HashMap<String, Value> = HashMap::new();
        let empty_rows: HashMap<String, Value> = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, rows: &empty_rows, here: "desk" };

        let make_req = |ts: u64, pq: &str| {
            json!({
                "action": "",
                "value": "",
                "hub": "h1",
                "now": ts * 1000,
                "generation": "1",
                "epoch": "1",
                "nativeSidebar": 1,
                "nativeKey": "00112233445566778899aabbccddeeff",
                "noOverlay": true,
                "target": {"kind": "thread", "id": "t_00_00"},
                "session": {"sel": "t_00_00", "open": {}, "drafts": {"@f.pq": pq}, "rid": 1},
                "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
                "page": {"thread": "t_00_00", "rows": [], "before": 0, "hasMore": false},
                "hubInfo": {"models": "[]", "modelsProbedHere": true},
                "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
            })
        };

        let materialize_full = |out: &crate::presenter::Presented| -> Value {
            let mut full = out.value.clone();
            if let (Some(snap), Some(sm)) = (out.snap.as_ref(), full["shown"].as_object_mut()) {
                for &k in SNAP_SHOWN_KEYS {
                    if let Some(slot) = sm.get_mut(k) {
                        if slot.is_null() {
                            if let Some(v) = snap.get(k) {
                                *slot = v.into_owned();
                            }
                        }
                    }
                }
                if let Some(slot) = sm.get_mut("settingsPages") {
                    if slot.is_null() {
                        *slot = palette_pages_cached();
                    }
                }
            }
            if let Some(te) = out.thread_entries.as_ref() {
                if let Some(th) = full["shown"]["thread"].as_object_mut() {
                    if th.get("entries").is_some_and(Value::is_null) {
                        th.insert("entries".into(), te.materialize());
                    }
                }
            }
            full
        };

        let run_step = |label: &str, st: &State, ts: u64, pq: &str, prev: Option<(&crate::presenter::Presented, &Value)>| -> (crate::presenter::Presented, Value) {
            let merged = super::super::merged::merged_projects(st, &[], &|_| false, &|_| String::new(), "desk", &[]);
            let cm = super::super::merged::CachedMerged::from_merged(&merged, st, &[]);
            let wk = WorldKey::of(st, &[], &mirrors, 0);
            let req = make_req(ts, pq);

            let out = rt.block_on(async {
                recent_unified_with_merged_env_presented(st, &[], &un, None, &req, ViewEnv {
                    cache: Some(&cache),
                    world_key: Some(&wk),
                    cached_merged: Some(&cm),
                    mirrors: Some(&mirrors),
                    reg_keep: Some(&reg_keep),
                    defer_snap: true,
                    ..ViewEnv::default()
                }).unwrap()
            });
            let cold = rt.block_on(async {
                recent_unified_with_merged_env_presented(st, &[], &un, None, &req, ViewEnv {
                    cache: None,
                    world_key: None,
                    cached_merged: Some(&cm),
                    mirrors: Some(&mirrors),
                    reg_keep: Some(&reg_keep),
                    defer_snap: false,
                    ..ViewEnv::default()
                }).unwrap()
            });
            let full = materialize_full(&out);
            for &k in SNAP_SHOWN_KEYS {
                assert_eq!(
                    serde_json::to_string(&full["shown"][k]).unwrap(),
                    serde_json::to_string(&cold.value["shown"][k]).unwrap(),
                    "defer_snap=true vs defer_snap=false mismatch on shown.{k} at {label} (pq={pq:?})"
                );
            }
            let snap = out.snap.as_ref().expect("snap must be present");
            assert!(snap.inv.is_some(), "shared_inv must stay populated at {label} (pq={pq:?})");
            assert_ne!(snap.inv_id, 0, "inv_id must be non-zero at {label} (pq={pq:?})");
            if !pq.is_empty() {
                assert!(snap.fields.contains_key("rooms"), "filtered rooms must live in snap.fields at {label}");
            } else {
                assert!(!snap.fields.contains_key("rooms"), "unfiltered rooms must stay in shared_inv at {label}");
            }
            if let Some((prev_out, prev_full)) = prev {
                let skip_inv = prev_out.snap.as_ref().is_some_and(|os| os.inv_id != 0 && os.inv_id == snap.inv_id);
                let sc = crate::delta::SnapDiffCtx {
                    old_snap: prev_out.snap.as_deref(),
                    new_snap: Some(snap.as_ref()),
                    old_thread_entries: prev_out.thread_entries.as_ref(),
                    new_thread_entries: out.thread_entries.as_ref(),
                    skip_inv,
                    ..Default::default()
                };
                let ops = crate::delta::diff_with_snaps(&prev_out.value, &out.value, &sc)
                    .expect("delta diff must succeed");
                let ops_full = crate::delta::diff(prev_full, &full).expect("full diff must succeed");
                assert_eq!(ops, ops_full, "delta::diff_with_snaps vs full diff mismatch at {label} (pq={pq:?}, skip_inv={skip_inv})");
                let patched = crate::delta::apply(&ops, prev_full);
                assert_eq!(patched, full, "delta apply mismatch at {label} (pq={pq:?}, skip_inv={skip_inv})");
            }
            (out, full)
        };

        // 1. Empty query -> warms InvariantCache
        let (o0, f0) = run_step("empty", &st, now_s, "", None);
        assert_eq!(f0["shown"]["rooms"].as_array().unwrap().len(), 20);
        let inv0 = Arc::clone(o0.snap.as_ref().unwrap().inv.as_ref().unwrap());

        // 2. Non-empty query "alpha": shared_inv reused by Arc::ptr_eq, rooms filtered to 2, sideTabs crew weight matches cold
        let (o1, f1) = run_step("query-alpha-1", &st, now_s, "alpha", Some((&o0, &f0)));
        assert_eq!(f1["shown"]["rooms"].as_array().unwrap().len(), 2);
        let inv1 = o1.snap.as_ref().unwrap().inv.as_ref().unwrap();
        assert!(Arc::ptr_eq(&inv0.rooms, &inv1.rooms), "unfiltered rooms Arc must be shared across query");
        assert!(Arc::ptr_eq(&inv0.groups_to, &inv1.groups_to), "groupsTo Arc must be shared across query");

        // 3. Unrelated project thread update while searching "alpha": incremental ProjectsCache + shared_inv + delta parity
        assert!(st.apply(&json!({"$":"ThreadRenamed","id":"t_07_00","title":"Gamma renamed","at":now_s + 1})));
        let (o2, f2) = run_step("query-alpha-after-unrelated-update", &st, now_s + 1, "alpha", Some((&o1, &f1)));
        assert_eq!(f2["shown"]["rooms"].as_array().unwrap().len(), 2);

        // 4. Switch query to "beta", then back to ""
        let (o3, f3) = run_step("query-beta", &st, now_s + 1, "beta", Some((&o2, &f2)));
        assert_eq!(f3["shown"]["rooms"].as_array().unwrap().len(), 2);
        let (_o4, f4) = run_step("query-cleared", &st, now_s + 1, "", Some((&o3, &f3)));
        assert_eq!(f4["shown"]["rooms"].as_array().unwrap().len(), 20);
    }

    #[test]
    #[ignore]
    fn bench_query_inv_projects_and_delta() {
        let _lock = super::super::sections::proj_row_cache_test_lock();
        super::super::sections::clear_proj_row_cache();
        crate::sidebar::clear_plan_caches();

        let now_s = 1_750_000_000u64;
        let mut st = State::new();
        st.lean = true;
        assert!(st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now_s - 10_000})));
        for pi in 0..80usize {
            let pid = format!("p{pi:03}");
            let title = format!("Project {pi:03}");
            assert!(st.apply(&json!({"$":"ProjectCreated","id":pid,"title":title,"root":format!("/home/user/ws/{pid}"),"at":now_s - 2_000_000})));
            for ti in 0..25usize {
                let tid = format!("t_{pi:03}_{ti:02}");
                assert!(st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {pi}-{ti}"),"at":now_s - 1000 - (pi as u64 * 60 + ti as u64 * 2)})));
            }
        }
        assert!(st.apply(&json!({"$":"BotSet","id":"b1","name":"Bub","thread":"t_000_00","persona":"Helper","color":"#ff0000","at":now_s - 5000})));
        for ri in 0..390usize {
            let rid = format!("r_{ri:03}");
            let rname = if ri < 3 { format!("Proj0 Room {ri}") } else { format!("Room {ri:03}") };
            assert!(st.apply(&json!({"$":"RoomSet","id":rid,"name":rname,"kind":"room","members":"bot:b1","at":now_s - 4000})));
        }

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let cache = std::sync::Mutex::new(RecentCache::default());
        let reg_keep: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let mirrors = crate::mirror::Mirrors::default();
        let empty_far: HashMap<String, String> = HashMap::new();
        let empty_marks: HashMap<String, Value> = HashMap::new();
        let empty_rows: HashMap<String, Value> = HashMap::new();
        let un = Unified { far: &empty_far, marks: &empty_marks, rows: &empty_rows, here: "desk" };

        let make_req = |ts: u64, pq: &str| {
            json!({
                "action": "",
                "value": "",
                "hub": "h1",
                "now": ts * 1000,
                "generation": "1",
                "epoch": "1",
                "nativeSidebar": 1,
                "nativeKey": "00112233445566778899aabbccddeeff",
                "noOverlay": true,
                "target": {"kind": "thread", "id": "t_000_00"},
                "session": {"sel": "t_000_00", "open": {}, "drafts": {"@f.pq": pq}, "rid": 1},
                "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
                "page": {"thread": "t_000_00", "rows": [], "before": 0, "hasMore": false},
                "hubInfo": {"models": "[]", "modelsProbedHere": true},
                "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
            })
        };

        let merged = super::super::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let cm = super::super::merged::CachedMerged::from_merged(&merged, &st, &[]);
        let wk = WorldKey::of(&st, &[], &mirrors, 0);
        let req_q = make_req(now_s, "proj0");

        // Warm caches
        let warm = rt.block_on(async {
            recent_unified_with_merged_env_presented(&st, &[], &un, None, &req_q, ViewEnv {
                cache: Some(&cache),
                world_key: Some(&wk),
                cached_merged: Some(&cm),
                mirrors: Some(&mirrors),
                reg_keep: Some(&reg_keep),
                defer_snap: true,
                ..ViewEnv::default()
            }).unwrap()
        });
        let warm_cold = rt.block_on(async {
            recent_unified_with_merged_env_presented(&st, &[], &un, None, &req_q, ViewEnv {
                cache: None,
                world_key: None,
                cached_merged: Some(&cm),
                mirrors: Some(&mirrors),
                reg_keep: Some(&reg_keep),
                defer_snap: false,
                ..ViewEnv::default()
            }).unwrap()
        });

        let iters = 30usize;
        // Apples-to-apples workload: active sidebar search (`@f.pq = "proj0"`) while `side_sel`
        // alternates between two threads (so SidebarSnap misses, InvariantCache hits, and view.delta runs).
        let make_sel_req = |sel: &str, pq: &str| {
            json!({
                "action": "",
                "value": "",
                "hub": "h1",
                "now": now_s * 1000,
                "generation": "1",
                "epoch": "1",
                "nativeSidebar": 1,
                "nativeKey": "00112233445566778899aabbccddeeff",
                "noOverlay": true,
                "target": {"kind": "thread", "id": sel},
                "session": {"sel": sel, "open": {}, "drafts": {"@f.pq": pq}, "rid": 1},
                "local": {"local.native.sidebar.key": "00112233445566778899aabbccddeeff", "local.native.sidebar.context": "{\"viewId\":\"v1\"}", "local.native.sidebar.pages": "{}"},
                "page": {"thread": sel, "rows": [], "before": 0, "hasMore": false},
                "hubInfo": {"models": "[]", "modelsProbedHere": true},
                "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}
            })
        };

        // BEFORE: old `!query.is_empty()` behavior (no zero_clone_inv / no shared_inv -> deep clone + deep diff of rooms, groupsTo, jump)
        let mut before_present_ns = 0u128;
        let mut before_delta_ns = 0u128;
        let mut prev_cold = warm_cold;
        for i in 0..iters {
            let sel = if i % 2 == 0 { "t_000_00" } else { "t_000_01" };
            let r = make_sel_req(sel, "proj0");
            let t0 = std::time::Instant::now();
            let cur = rt.block_on(async {
                recent_unified_with_merged_env_presented(&st, &[], &un, None, &r, ViewEnv {
                    cache: None,
                    world_key: None,
                    cached_merged: Some(&cm),
                    mirrors: Some(&mirrors),
                    reg_keep: Some(&reg_keep),
                    defer_snap: false,
                    ..ViewEnv::default()
                }).unwrap()
            });
            before_present_ns += t0.elapsed().as_nanos();
            let t1 = std::time::Instant::now();
            std::hint::black_box(crate::delta::diff(&prev_cold.value, &cur.value));
            before_delta_ns += t1.elapsed().as_nanos();
            prev_cold = cur;
        }

        // AFTER: defer_snap=true with zero_clone_inv + shared_inv + incremental ProjectsCache on !query.is_empty()
        // Clear `sidebar` entries each iter to force the miss path (InvariantCache + ProjectsCache + delta) while keeping InvariantCache/ProjectsCache warm.
        let mut after_present_ns = 0u128;
        let mut after_delta_ns = 0u128;
        let mut prev_warm = warm;
        for i in 0..iters {
            cache.lock().unwrap().sidebar.clear();
            let sel = if i % 2 == 0 { "t_000_00" } else { "t_000_01" };
            let r = make_sel_req(sel, "proj0");
            let t0 = std::time::Instant::now();
            let cur = rt.block_on(async {
                recent_unified_with_merged_env_presented(&st, &[], &un, None, &r, ViewEnv {
                    cache: Some(&cache),
                    world_key: Some(&wk),
                    cached_merged: Some(&cm),
                    mirrors: Some(&mirrors),
                    reg_keep: Some(&reg_keep),
                    defer_snap: true,
                    ..ViewEnv::default()
                }).unwrap()
            });
            after_present_ns += t0.elapsed().as_nanos();
            let skip_inv = prev_warm.snap.as_ref().zip(cur.snap.as_ref()).is_some_and(|(o, n)| o.inv_id != 0 && o.inv_id == n.inv_id);
            let sc = crate::delta::SnapDiffCtx {
                old_snap: prev_warm.snap.as_deref(),
                new_snap: cur.snap.as_deref(),
                old_thread_entries: prev_warm.thread_entries.as_ref(),
                new_thread_entries: cur.thread_entries.as_ref(),
                skip_inv,
                ..Default::default()
            };
            let t1 = std::time::Instant::now();
            std::hint::black_box(crate::delta::diff_with_snaps(&prev_warm.value, &cur.value, &sc));
            after_delta_ns += t1.elapsed().as_nanos();
            prev_warm = cur;
        }

        let bp = before_present_ns as f64 / 1e6 / iters as f64;
        let ap = after_present_ns as f64 / 1e6 / iters as f64;
        let bd = before_delta_ns as f64 / 1e6 / iters as f64;
        let ad = after_delta_ns as f64 / 1e6 / iters as f64;
        eprintln!(
            "BENCH Target1 (!query.is_empty(), 80p/2000t/390r): present before={bp:.3}ms after={ap:.3}ms ({:.1}x) | view.delta before={bd:.3}ms after={ad:.3}ms ({:.1}x)",
            bp / ap.max(0.0001),
            bd / ad.max(0.0001),
        );
    }

}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
impl Recent {
    pub(crate) fn census(&self, meter: &crate::memory_meter::Run) {
        let mut c = self.cache.lock().unwrap();
        macro_rules! release {
            ($($field:ident),+) => { $(
                c.$field = Default::default();
                meter.sample(concat!("without_", stringify!($field)));
            )+ };
        }
        release!(hydrated_ppage, best_live_host, sidebar, core, invariant, jump, rooms, chats);
        let shared = std::mem::take(&mut *SHARED_JOIN_CACHE.lock().unwrap());
        if !shared.is_empty() {
            let mut merged_arcs = Vec::with_capacity(shared.len());
            let mut reg_arcs = Vec::with_capacity(shared.len());
            for e in shared {
                drop((e.key, e.join));
                merged_arcs.push(e.cm);
                reg_arcs.push(e._reg_keep);
            }
            meter.sample("without_join");
            drop(merged_arcs);
            meter.sample("without_merged");
            drop(reg_arcs);
            meter.sample("without_reg");
        }
    }
}

/// Two-stage idle memory trim controller:
/// - Stage 1 (`stage1_delay`, 20s in prod): release transient deflate/parse scratch buffers
///   (`retained::release_scratch_buffers()`) + `malloc_trim(0)`, keeping bounded hot caches
///   (`HOT_PACKED`, `HOT_PROCESSED_BLOCKS`, `HOT_WINDOWS`) warm across normal 3-15s viewing pauses.
/// - Stage 2 (`stage2_delay`, 120s total idle in prod): release all hot tiers
///   (`session::release_hot_windows()` + `retained::release_buffers()`) + `malloc_trim(0)`.
/// - Client detach with zero remaining clients (`detach_delay`, 2s in prod): wake any long
///   sleep and run Stage 2 promptly if no new activity arrives.
#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
struct IdleState {
    gen: u64,
    last_at: Option<tokio::time::Instant>,
    running: bool,
    fast_drain: bool,
    #[cfg(test)]
    stage1_done_gen: Option<u64>,
    #[cfg(test)]
    parked_sleep: Option<(u64, std::time::Duration)>,
}

#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
struct TwoStageIdle {
    state: std::sync::Mutex<IdleState>,
    wake: tokio::sync::Notify,
}

#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
impl TwoStageIdle {
    const fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(IdleState {
                gen: 0,
                last_at: None,
                running: false,
                fast_drain: false,
                #[cfg(test)]
                stage1_done_gen: None,
                #[cfg(test)]
                parked_sleep: None,
            }),
            wake: tokio::sync::Notify::const_new(),
        }
    }

    #[cfg(test)]
    fn gen(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).gen
    }

    #[cfg(test)]
    fn is_running(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).running
    }

    #[cfg(test)]
    fn stage1_done_gen(&self) -> Option<u64> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).stage1_done_gen
    }

    #[cfg(test)]
    fn is_parked_for(&self, gen: u64, target_delay: std::time::Duration) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).parked_sleep == Some((gen, target_delay))
    }

    fn trigger(
        &'static self,
        clear_fast_drain: bool,
        set_fast_drain: bool,
        stage1_delay: std::time::Duration,
        stage2_delay: std::time::Duration,
        detach_delay: std::time::Duration,
        on_stage1: fn(),
        on_stage2: fn(),
    ) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return };
        let should_spawn = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if set_fast_drain {
                st.fast_drain = true;
            } else if clear_fast_drain {
                st.fast_drain = false;
            }
            st.gen = st.gen.wrapping_add(1);
            st.last_at = Some(tokio::time::Instant::now());
            if st.running {
                false
            } else {
                st.running = true;
                true
            }
        };
        if set_fast_drain {
            self.wake.notify_one();
        }
        if !should_spawn {
            return;
        }
        handle.spawn(async move {
            let mut stage1_done_gen: Option<u64> = None;
            loop {
                let (snap_gen, last_at, fast) = {
                    let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    (st.gen, st.last_at.unwrap_or_else(tokio::time::Instant::now), st.fast_drain)
                };
                let target_delay = if fast {
                    detach_delay
                } else if stage1_done_gen == Some(snap_gen) {
                    stage2_delay
                } else {
                    stage1_delay
                };
                let sleep_dur = (last_at + target_delay).saturating_duration_since(tokio::time::Instant::now());
                if !sleep_dur.is_zero() {
                    #[cfg(test)]
                    {
                        self.state.lock().unwrap_or_else(|e| e.into_inner()).parked_sleep =
                            Some((snap_gen, target_delay));
                    }
                    if fast {
                        tokio::time::sleep(sleep_dur).await;
                    } else {
                        tokio::select! {
                            _ = tokio::time::sleep(sleep_dur) => {}
                            _ = self.wake.notified() => {
                                stage1_done_gen = None;
                                #[cfg(test)]
                                {
                                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                                    st.stage1_done_gen = None;
                                    st.parked_sleep = None;
                                }
                                continue;
                            }
                        }
                    }
                    #[cfg(test)]
                    {
                        self.state.lock().unwrap_or_else(|e| e.into_inner()).parked_sleep = None;
                    }
                }
                let (changed, run_stage2) = {
                    let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    (st.gen != snap_gen, st.fast_drain || stage1_done_gen == Some(snap_gen))
                };
                if changed {
                    stage1_done_gen = None;
                    #[cfg(test)]
                    {
                        self.state.lock().unwrap_or_else(|e| e.into_inner()).stage1_done_gen = None;
                    }
                    continue;
                }
                if run_stage2 {
                    let _ = tokio::task::spawn_blocking(on_stage2).await;
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.gen != snap_gen {
                        stage1_done_gen = None;
                        #[cfg(test)]
                        {
                            st.stage1_done_gen = None;
                        }
                        continue;
                    }
                    st.fast_drain = false;
                    st.running = false;
                    #[cfg(test)]
                    {
                        st.stage1_done_gen = None;
                        st.parked_sleep = None;
                    }
                    break;
                } else {
                    let _ = tokio::task::spawn_blocking(on_stage1).await;
                    #[cfg(not(test))]
                    let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    #[cfg(test)]
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.gen == snap_gen {
                        stage1_done_gen = Some(snap_gen);
                        #[cfg(test)]
                        {
                            st.stage1_done_gen = Some(snap_gen);
                        }
                    } else {
                        stage1_done_gen = None;
                        #[cfg(test)]
                        {
                            st.stage1_done_gen = None;
                        }
                    }
                }
            }
        });
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu", not(test)))]
static IDLE_TRIM: TwoStageIdle = TwoStageIdle::new();

#[cfg(all(target_os = "linux", target_env = "gnu", not(test)))]
fn run_idle_stage1() {
    crate::retained::release_scratch_buffers();
    let freed = unsafe { libc::malloc_trim(0) };
    if std::env::var_os("BP_TRACE_TRIM").is_some() {
        eprintln!("idle trim stage1 returned {freed}");
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu", not(test)))]
fn run_idle_stage2() {
    crate::session::release_hot_windows();
    crate::retained::release_buffers();
    super::sections::release_hot_proj_row_cache();
    let freed = unsafe { libc::malloc_trim(0) };
    if std::env::var_os("BP_TRACE_TRIM").is_some() {
        eprintln!("idle trim stage2 returned {freed}");
    }
}

/// Active view / user-driven activity: reset two-stage idle timer (20s stage 1, 120s stage 2)
/// and cancel any pending zero-client fast drain.
pub(crate) fn trim_when_idle() {
    #[cfg(all(target_os = "linux", target_env = "gnu", not(test)))]
    {
        IDLE_TRIM.trigger(
            true,
            false,
            std::time::Duration::from_secs(20),
            std::time::Duration::from_secs(120),
            std::time::Duration::from_secs(2),
            run_idle_stage1,
            run_idle_stage2,
        );
    }
}

/// Background drop activity: bump the idle timer without cancelling a zero-client fast drain.
pub(crate) fn trim_when_idle_passive() {
    #[cfg(all(target_os = "linux", target_env = "gnu", not(test)))]
    {
        IDLE_TRIM.trigger(
            false,
            false,
            std::time::Duration::from_secs(20),
            std::time::Duration::from_secs(120),
            std::time::Duration::from_secs(2),
            run_idle_stage1,
            run_idle_stage2,
        );
    }
}

/// Client detach notification: when zero clients remain attached, trigger Stage-2 full hot-tier
/// release after a brief 2s reconnect grace period; otherwise run the normal two-stage timer.
pub(crate) fn trim_on_detach(no_clients_left: bool) {
    #[cfg(all(target_os = "linux", target_env = "gnu", not(test)))]
    {
        IDLE_TRIM.trigger(
            false,
            no_clients_left,
            std::time::Duration::from_secs(20),
            std::time::Duration::from_secs(120),
            std::time::Duration::from_secs(2),
            run_idle_stage1,
            run_idle_stage2,
        );
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu", not(test))))]
    let _ = no_clients_left;
}
