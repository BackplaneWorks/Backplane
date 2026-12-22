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
    ptr: usize,
    join_rev: u64,
    projects: usize,
}
impl JoinStateStamp {
    fn of(st: &State) -> Self {
        Self {
            ptr: st as *const State as usize,
            join_rev: st.join_rev,
            projects: st.projects.len(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct JoinKey {
    st: JoinStateStamp,
    far: Vec<(String, JoinStateStamp)>,
    mirrors_gen: u64,
    registry_ptr: usize,
    registry_len: usize,
    roots_gen: u64,
}
impl JoinKey {
    fn of(st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors, reg: &Arc<Vec<super::merged::RegProject>>) -> Self {
        Self {
            st: JoinStateStamp::of(st),
            far: far.iter().map(|(n, f)| (n.clone(), JoinStateStamp::of(f))).collect(),
            mirrors_gen: m.generation(),
            registry_ptr: Arc::as_ptr(reg) as usize,
            registry_len: reg.len(),
            roots_gen: crate::mirror::roots_cache_gen(),
        }
    }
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
    registry_ptr: usize,
    registry_len: usize,
    roots_gen: u64,
    hw_gen: u64,
}
impl WorldKey {
    fn of(st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors, reg: &Arc<Vec<super::merged::RegProject>>) -> Self {
        Self {
            st: StateStamp::of(st),
            far: far.iter().map(|(n, f)| (n.clone(), StateStamp::of(f))).collect(),
            mirrors_gen: m.generation(),
            registry_ptr: Arc::as_ptr(reg) as usize,
            registry_len: reg.len(),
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct JumpCacheKey {
    st_ptr: usize,
    st_jump_rev: u64,
    st_projects: usize,
    st_threads: usize,
    far: Vec<(String, usize, u64, usize, usize)>,
    mirrors_gen: u64,
    registry_ptr: usize,
    registry_len: usize,
    hub: String,
}
impl JumpCacheKey {
    fn of(st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors, reg: &Arc<Vec<super::merged::RegProject>>, hub: &str) -> Self {
        Self {
            st_ptr: st as *const State as usize,
            st_jump_rev: st.jump_rev,
            st_projects: st.projects.len(),
            st_threads: st.threads.len(),
            far: far.iter().map(|(n, f)| (n.clone(), *f as *const State as usize, f.jump_rev, f.projects.len(), f.threads.len())).collect(),
            mirrors_gen: m.generation(),
            registry_ptr: Arc::as_ptr(reg) as usize,
            registry_len: reg.len(),
            hub: hub.to_string(),
        }
    }
}
struct JumpCacheEntry {
    key: JumpCacheKey,
    valid_until: u64,
    packed: crate::retained::Packed,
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
    /// Maximum JSON nodes walked synchronously on `state.read` when attempting to reuse an
    /// unchanged small sidebar field (`bots`, `sideTabs`, `olderProjects`, `sidebarPages`, etc.).
    /// Large/frequently-mutated fields (`sections`, `projects`) are skipped outright so
    /// `present.unified.pack` stays strictly O(1) while holding `state.read`.
    const REUSE_NODE_BUDGET: usize = 512;

    fn from_reusing(fields: serde_json::Map<String, Value>, prev: Option<&SidebarMap>) -> Self {
        let Some(prev) = prev else { return Self::from(fields) };
        let mut reused: Vec<(String, crate::retained::Packed)> = Vec::with_capacity(fields.len());
        let mut fresh = serde_json::Map::new();
        for (k, v) in fields {
            if !matches!(k.as_str(), "sections" | "projects") {
                if let Some(p) = prev.field(&k) {
                    if p.is_hot() {
                        let mut budget = Self::REUSE_NODE_BUDGET;
                        if crate::delta::value_eq_ordered_bounded(&p.get_hot(), &v, &mut budget) {
                            reused.push((k, p.clone()));
                            continue;
                        }
                    }
                }
            }
            fresh.insert(k, v);
        }
        if !fresh.is_empty() {
            reused.extend(crate::retained::Packed::from_hot_batch(fresh));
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
    fn from_map(fields: serde_json::Map<String, Value>, prev: Option<&SidebarMap>) -> Self {
        let first_bot_name = fields.get("bots")
            .and_then(Value::as_array)
            .and_then(|bs| bs.first())
            .and_then(|b| b["name"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let id = NEXT_CORE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self { id, fields: SidebarMap::from_reusing(fields, prev), first_bot_name }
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
    fn from_map(
        id: u64,
        inv_id: u64,
        fields: serde_json::Map<String, Value>,
        core: Option<Arc<CoreFields>>,
        inv: Option<Arc<InvValues>>,
        prev: Option<&SidebarMap>,
    ) -> Self {
        let first_bot_name = fields.get("bots")
            .and_then(Value::as_array)
            .and_then(|bs| bs.first())
            .and_then(|b| b["name"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| core.as_ref().and_then(|c| c.first_bot_name.clone()));
        Self { id, inv_id, fields: SidebarMap::from_reusing(fields, prev), core, inv, first_bot_name, charge: Default::default() }
    }

    pub(crate) fn same_stream(&self, key: &str, other: &Self) -> bool {
        fn stream<'a>(s: &'a SnapFields, key: &str) -> Option<&'a crate::retained::Packed> {
            s.fields.field(key)
                .or_else(|| s.core.as_ref()?.fields.field(key))
                .or_else(|| if key == "jump" { Some(&s.inv.as_ref()?.jump) } else { None })
        }
        matches!((stream(self, key), stream(other, key)), (Some(a), Some(b)) if a.same_stream(b))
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
            + self.inv.as_ref().map_or(0, |inv| inv.jump.bytes()
                + crate::json_budget::weight(&inv.rooms) + crate::json_budget::weight(&inv.groups_to));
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
pub fn hydrate_project_page_in_place(shown: &mut serde_json::Map<String, Value>, project_page: &Value) {
    if let Some(slot) = shown.get_mut("projectPage") {
        *slot = project_page.clone();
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
            trim_when_idle();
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
    project_page: Option<(u64, Arc<Value>)>,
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
    id: u64,
    value: Arc<Value>,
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
}

struct ChatsCacheEntry {
    key: ChatsCacheKey,
    valid_until: u64,
    value: Value,
}

#[derive(Default)]
struct RecentCache {
    join: Option<(JoinKey, Arc<super::merged::Join>, Arc<super::merged::CachedMerged>, Arc<Vec<super::merged::RegProject>>)>,
    rooms: Option<(RoomsCacheKey, Arc<Value>)>,
    chats: Option<ChatsCacheEntry>,
    jump: Option<JumpCacheEntry>,
    invariant: Option<Arc<InvariantEntry>>,
    core: Vec<Arc<SidebarCore>>,
    sidebar: Vec<Arc<SidebarSnap>>,
    hydrated_ppage: Vec<HydratedProjectPageEntry>,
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

fn cap_rendered_ago(shown: &Value, project_page: Option<&Value>, st: &State, far: &[(String, &State)], hub: &str, now: u64, until: &mut u64) {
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
    if let Some(projs) = shown.get("projects").and_then(Value::as_array) {
        for p in projs {
            for k in ["threads", "snoozed", "settled", "archived"] {
                if let Some(arr) = p.get(k).and_then(Value::as_array) {
                    visit_thread_rows(arr, until);
                }
            }
        }
    }
    if let Some(secs) = shown.get("sections").and_then(Value::as_array) {
        for sec in secs {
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
        }
    }
    if let Some(arr) = shown.get("active").and_then(Value::as_array) {
        visit_thread_rows(arr, until);
    }
    if let Some(arr) = shown.get("activeSettled").and_then(|v| v.get("rows")).and_then(Value::as_array) {
        visit_thread_rows(arr, until);
    }
    if let Some(arr) = shown.get("legacy").and_then(Value::as_array) {
        visit_thread_rows(arr, until);
    }
    if let Some(secs) = project_page.or_else(|| shown.get("projectPage")).and_then(|v| v.get("sections")).and_then(Value::as_array) {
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
fn sidebar_valid_until(st: &State, far: &[(String, &State)], un: &Unified, shown: &Value, project_page: Option<&Value>, hub: &str, now: u64) -> u64 {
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
    cap_rendered_ago(shown, project_page, st, far, hub, now, &mut until);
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
    for r in un.rows.values() {
        if let Some(arr) = r["off"]["threads"].as_array() {
            for t in arr {
                if let Some(a) = t["activity"].as_u64() {
                    if a > 0 { cap(now, &mut until, ago_next_change(now, a)); }
                }
            }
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
    base_pp: &Value,
    st: &State,
    side_sel: &str,
    hub_info: &Value,
    cache: Option<&std::sync::Mutex<RecentCache>>,
) -> (u64, Arc<Value>) {
    prof!("present.unified.ppage");
    let pid = text(&base_pp["project"], "newThread");
    let usage_proj_rev = if pid.is_empty() { 0 } else { st.usage_proj_rev(pid) };
    let pr = if pid.is_empty() { None } else { st.projects.get(pid).filter(|pr| !pr.removed) };
    let (host, host_quiet, rail_flags, findings, diff_files, terminal) = if let Some(pr) = pr {
        let host = super::rail::host(
            st.pebble.project_threads(pid).into_iter().flatten()
                .filter_map(|id| st.threads.get(id).filter(|t| !t.archived && !t.deleted).map(|t| (id.as_str(), t.activity))),
            side_sel,
        );
        let root = crate::files::kicad::canonical::design_root(&pr.root);
        let src = super::viewer::rail_sources(&root);
        let findings = if src.board || src.schematic {
            crate::files::kicad::checkrun::open_findings_for_pro(&src.pro)
        } else {
            (0, false)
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
        let mut flags = 0u8;
        if src.board { flags |= 1 << 0; }
        if src.schematic { flags |= 1 << 1; }
        if src.mech { flags |= 1 << 2; }
        if src.gerbers { flags |= 1 << 3; }
        if src.altium { flags |= 1 << 4; }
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
                    return (e.id, Arc::clone(&e.value));
                }
            }
        }
    }
    let mut pp = base_pp.clone();
    if let Some(proj) = pp.get_mut("project").and_then(Value::as_object_mut) {
        proj.insert("usage".into(), super::keys::project_usage(st, pid));
    }
    if key.has_project {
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
        pp["hostQuiet"] = json!(key.host_quiet);
        pp["rail"] = rail;
        pp["host"] = json!(key.host);
    }
    let id = next_cache_id();
    let arc = Arc::new(pp);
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
                    id,
                    value: Arc::clone(&arc),
                });
            }
        }
    }
    (id, arc)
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
    pub fn bind(&self, hub: &Arc<Hub>) { super::settings::set_version(&hub.cfg.version); let _ = self.hub.set(Arc::downgrade(hub)); }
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

impl Recent {
    fn view_inner(&self, params: &Value, defer_snap: bool) -> Option<crate::presenter::Presented> {
        prof!("present.recent");
        let plain = |v: Value| crate::presenter::Presented { value: v, snap: None, snap_bots_in_body: false, picker_agents: None, thread_entries: None, viewer_mech: None, project_page: None };
        if params["target"]["kind"]=="bot" && params["nativeSidebar"]==json!(1) && !params["botPage"].is_object() && !text(&params["target"],"id").contains('~') { return Some(plain(json!({"stale":true}))) } // an unknown bot: STALE_VIEW
        if params["target"]["kind"]=="room" && params["nativeSidebar"]==json!(1) && !params["roomPage"].is_object() { return Some(plain(json!({"stale":true}))) } // an unknown room: STALE_VIEW
        if !mine(params) { return refused("target.or-native-sidebar") }
        let Some(_hub)=self.hub.get().and_then(Weak::upgrade) else { return refused("screen.hub-not-bound") };
        let Some(policies)=crate::statehost::policies() else { return refused("state.not-started") };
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
        } else if shows_thread(params) || shows_swarm_models(params) || !text(&params["session"]["drafts"], "@ppage").is_empty() || text(&params["target"], "kind") == "room" {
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
        if let Some((missing_roots, missing_hw, all_roots, missing_skill_cwd, missing_viewer_root)) = policies.with_state(|st| {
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
            let missing_skill_cwd = viewed_thread.and_then(|th| {
                let cwd = crate::session::composer::mention::thread_skill_facts(st, th).0;
                (!cwd.is_empty() && !crate::agents::skills::popup_index_cached(&cwd)).then_some(cwd)
            });
            let missing_viewer_root = viewed_thread
                .filter(|th| !th.contains('~'))
                .and_then(|th| {
                    let root = super::viewer::root_of(st, th);
                    (!root.is_empty() && !super::viewer::root_scan_cached(&root)).then_some(root)
                });
            (missing, missing_hw, all, missing_skill_cwd, missing_viewer_root)
        }) {
            if let Some(root) = missing_viewer_root {
                super::viewer::warm_root_scan_async_then(root, bump_on_warm.clone());
            }
            if let Some(cwd) = missing_skill_cwd {
                crate::agents::skills::warm_popup_index_then(cwd, bump_on_warm.clone());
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
        }
        let m=_hub.mirrors();
        let need_far_origins = matches!(text(params, "action"), "proj-go" | "link-file" | "swarm-need" | "link-open");
        let _nb_roots = crate::mirror::NonblockingRootsGuard::enter();
        let _nb_hw = super::sections::NonblockingHwGuard::enter();
        let _nb_skills = crate::agents::skills::NonblockingSkillsGuard::enter();
        let bump_arc: Arc<dyn Fn() + Send + Sync> = Arc::new(bump_on_warm);
        let _nb_root_scan = super::viewer::NonblockingRootScanGuard::enter_with(Arc::clone(&bump_arc));
        let _nb_rel = crate::md::links::NonblockingRelGuard::enter_with(Arc::clone(&bump_arc));
        let _nb_mimg = crate::files::mimg::NonblockingMimgGuard::enter_with(Arc::clone(&bump_arc));
        let _nb_link = crate::files::share::NonblockingLinkableGuard::enter_with(bump_arc);
        match policies.with_state(|st|m.shown(|far| {
            let reg = crate::net::registry::cached_arc();
            let join_key = JoinKey::of(st, far, m, &reg);
            let world_key = WorldKey::of(st, far, m, &reg);
            let cached_join = self.cache.lock().ok()
                .and_then(|c| c.join.as_ref().filter(|(k, _, cm, _)| {
                    *k == join_key && (!cm.has_multi_far_only || (cm.far_revs.len() == far.len() && cm.far_revs.iter().zip(far.iter()).all(|(&r, (_, f))| r == f.sidebar_rev)))
                }).map(|(_, j, cm, _)| (Arc::clone(j), Arc::clone(cm))));
            let (j_arc, cached_merged_arc, pre_merged_opt): (Arc<super::merged::Join>, Option<Arc<super::merged::CachedMerged>>, Option<Vec<super::merged::MergedProject>>) = match cached_join {
                Some((j, cm)) => (j, Some(cm), None),
                None => {
                    prof!("present.recent.join");
                    let (j, merged) = join_full_with_merged_reg(st, far, m, &reg);
                    let j_arc = Arc::new(j);
                    let cm_arc = Arc::new(super::merged::CachedMerged::from_merged(&merged, st, far));
                    // Re-read JoinKey after `join_full_with_merged_reg` so any cold `ORIGIN_CACHE`/`REPO_REL_CACHE`
                    // population that bumped `roots_gen` is reflected in the cached key (preventing an immediate second miss).
                    let fresh_join_key = JoinKey::of(st, far, m, &reg);
                    let _old_join = self.cache.lock().ok().and_then(|mut c| {
                        c.join.replace((fresh_join_key, Arc::clone(&j_arc), Arc::clone(&cm_arc), Arc::clone(&reg)))
                    });
                    if let Some(old) = _old_join { drop_off_thread(old); }
                    (j_arc, Some(cm_arc), Some(merged))
                }
            };
            if need_far_origins && !far.is_empty() {
                FAR_ORIGINS.with(|o|*o.borrow_mut()=far.iter().flat_map(|(_,f)|f.projects.keys()).map(|id|(id.clone(),m.origin(id))).collect());
            }
            SECTION_HUB.with(|h|*h.borrow_mut()=Arc::downgrade(&_hub));
            let here=m.here();
            let marks: HashMap<String,Value>=far.iter().map(|(n,_)|n).chain([&here]).map(|n|(n.clone(),m.mark(n))).collect();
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
            recent_unified_with_merged_env_presented(st,far,&Unified{ far:&j_arc.far, marks:&marks, here:&here, rows:&j_arc.rows },pre_merged_opt.as_deref(),params,env)
        })) {
            Some(Some(mut pr)) => {
                finish_post_state(&mut pr.value, params);
                Some(pr)
            }
            Some(None) => None,
            None => refused("state.booting"),
        }
    }
}

impl super::Screen for Recent {
    fn name(&self) -> &'static str { "recent/thread (native sidebar)" }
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
fn room_mine(st: &State, id: &str) -> bool { !id.is_empty() && !id.contains('~') && !id.starts_with("dm:") && st.rooms_nav.get(id).map_or(false,|r|!r.ephemeral && !r.swarm()) }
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
fn bots(st: &State, far: &[(String,&State)], un: &Unified, hub: &str, now: u64) -> Vec<Value> {
    let uber=crate::bots::api::uber_shown(&uber_in(st),&far.iter().map(|(_,f)|uber_in(f)).collect::<Vec<_>>());
    let mut rows=bot_rows(st,hub,now,&uber,&Value::Null);
    for (m,f) in far { rows.extend(bot_rows(f,hub,now,&uber,&un.mark(m))); }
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
fn bot_rows(st: &State, hub: &str, now: u64, uber: &str, mark: &Value) -> Vec<Value> {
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
            "nav":if b.thread.is_empty(){format!("@remote:{id}")}else{format!("{hub}|{}",b.thread)},"mark":mark,"menu":bot_menu(id,&b.name,!far && **id!=uber)})
    }).collect()
}
/// The sidebar's rooms (permanent ones only: a bots' exchange, `RoomNav.ephemeral`, is never listed): this hub's, then each shown linked machine's (with its `mark`); a room kept on both machines (a room shared across them) is listed once, as this hub's.
fn rooms(st: &State, far: &[(String,&State)], un: &Unified, hub: &str) -> Vec<Value> {
    let mut rows=room_rows(st,hub,&Value::Null,&|_|false);
    for (m,f) in far { rows.extend(room_rows(f,hub,&un.mark(m),&|id| st.rooms_nav.contains_key(&crate::net::far::local(id)))); }
    rows
}
fn room_rows(st: &State, hub: &str, mark: &Value, here: &dyn Fn(&str)->bool) -> Vec<Value> {
    let far=!mark.is_null();
    let mut rooms: Vec<_>=st.rooms_nav.iter().filter(|(id,r)|!r.ephemeral && !r.swarm() && !crate::net::far::local(id).starts_with("dm:") && id.contains('~')==far && !here(id)).collect(); rooms.sort_by_key(|(id,_)|*id);
    let mut name_counts: HashMap<String, usize> = HashMap::with_capacity(rooms.len());
    let lowers: Vec<String> = rooms.iter().map(|(_, r)| { let l = r.name.to_ascii_lowercase(); *name_counts.entry(l.clone()).or_insert(0) += 1; l }).collect();
    rooms.iter().zip(&lowers).map(|((id,r), low)| {
        let dup = name_counts.get(low).copied().unwrap_or(0) > 1;
        let name=if dup { format!("{} · {}",r.name,crate::net::far::local(id)) }else{r.name.clone()};
        json!({"id":format!("{hub}|{id}"),"name":name,"members":r.members,"sel":false,"nav":format!("@room:{id}"),"mark":mark,"menu":room_menu(id,!far)})
    }).collect()
}
/// A bot row's right-click menu (the clients draw it as it is): Delete bot for this machine's bots but the uberbot (`side-bot-delete`, asked
/// twice; `note`: what goes with it, the confirm's words, bots/api.rs `delete_ask`), none otherwise. The hub has no bot rename (a bot's name is its address in rooms and mentions).
fn bot_menu(id: &str, name: &str, mine: bool) -> Value {
    if !mine { return json!([]) }
    json!([{"id":"delete","label":"Delete bot","action":"side-bot-delete","value":id,"confirm":true,"note":crate::bots::api::delete_ask(name)["body"]}])
}
/// A room row's right-click menu: this machine's rooms can be renamed and deleted (`room-rename`, `room-delete`, asked twice); a linked machine's room is that machine's.
fn room_menu(id: &str, mine: bool) -> Value {
    if !mine { return json!([]) }
    json!([{"id":"rename","label":"Rename","action":"room-rename","value":id},{"id":"delete","label":"Delete room","action":"room-delete","value":id,"confirm":true}])
}

/// Pure root, shared by the oracle and the hub's bound Screen. Session/local are per view, never kept here.
/// A project's page rail and its host (`viewer.rail {project}` answers the same for the phones and the web, data/ext.rs): the entries of the
/// project's own folder, never the thread's that was on show before the page, and the project's thread that carries the page's panes (the one
/// selected while it is the project's, else its most recent; "" when it has none) with that thread's live signals.
#[cfg(test)]
fn page_rail(st: &State,pid: &str,root: &str,sel: &str,info: &Value) -> (Value,String) {
    let host=super::rail::host(
        st.pebble.project_threads(pid).into_iter().flatten()
            .filter_map(|id| st.threads.get(id).filter(|t| !t.archived && !t.deleted).map(|t| (id.as_str(), t.activity))),
        sel,
    );
    let root=crate::files::kicad::canonical::design_root(root);
    let src=super::viewer::rail_sources(&root);
    let mut rail=super::rail::rail(super::rail::RailInput { board:src.board, schematic:src.schematic, mech:src.mech, gerbers:src.gerbers, altium:src.altium,
        findings:if src.board || src.schematic { crate::files::kicad::checkrun::open_findings_for_pro(&src.pro) } else { (0,false) }, ..Default::default() });
    if !host.is_empty() { let (_,url)=super::identity_context::browser(info,&host);
        super::rail::live(&mut rail,super::rail::diff_files(info,&host),!url.is_empty() && url!="about:blank",&super::rail::terminal(info,&host)); }
    (rail,host)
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
pub fn recent(st: &State,p: &Value) -> Option<Value> { recent_far(st,&[],p) }
/// `recent` with the linked machines' display-only states (`crate::mirror`): `(machine, state)`, their projects after this hub's own, each labelled by machine.
/// Nothing of theirs is read for a decision: every action and the open thread are this hub's (`st`).
pub fn recent_far(st: &State,far: &[(String,&State)],p: &Value) -> Option<Value> { let marks=far.iter().map(|(n,_)|(n.clone(),crate::mirror::mark_of(n,false))).collect(); recent_unified(st,far,&Unified{ far:&HashMap::new(), marks:&marks, here:"", rows:&HashMap::new() },p) }
/// One repository on two machines is one project: `far` maps a linked machine's project (`<link>~<id>`) to this hub's project of the
/// same origin (`crate::mirror::unify`); `marks` is each shown machine's marker by name (`crate::mirror::mark_of`), on every row of its threads.
/// `here` is this machine's name, for the machine switcher ("" when it is not known yet).
/// `rows` is per row owner (`crate::present::merged::Join::rows`): its key, name, machine chips and the copies only the registry knows.
pub struct Unified<'a> { pub far: &'a HashMap<String,String>, pub marks: &'a HashMap<String,Value>, pub here: &'a str, pub rows: &'a HashMap<String,Value> }
impl Unified<'_> { fn mark(&self,machine: &str) -> Value { self.marks.get(machine).cloned().unwrap_or_else(||crate::mirror::mark_of(machine,false)) } }
/// The unified map for the sidebar: every live copy of a project (one key: its origin, a hand link, else machine/id; `present::merged`) that
/// does not draw the row -> the copy that does (this hub's, else the first shown machine's). Two linked machines' copies join each other too,
/// on a hub that has none (the home, boat-hub).
pub fn unified_of(st: &State,far: &[(String,&State)],origin: &dyn Fn(&str)->String) -> HashMap<String,String> {
    let list=super::merged::merged_projects(st,far,&|_|false,origin,"",&[]);
    super::merged::join_of(&list,&far.iter().map(|(n,_)|n.clone()).collect::<Vec<_>>()).far
}
/// The join over this hub's mirrors and the registry: what the sidebar and data/1 draw from.
pub fn join_full(st: &State,far: &[(String,&State)],m: &crate::mirror::Mirrors) -> super::merged::Join {
    join_full_with_merged(st, far, m).0
}
/// `join_full` also returning the `MergedProject` list so `Recent::view` can pass it straight to `sections` without recomputing `merged_projects_in` a second time.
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
    let _=here_has;
    // the machine picked is away: the line says so (Wait for it, or pick another); it never falls back to another machine by itself
    let away=first["away"]==true;
    project["runsOn"]=json!(if m.is_empty() { String::new() } else if away { format!("{m} is away") } else { format!("runs on {m}") });
    project["newOn"]=json!(on);
}
/// Link with… on the menu of this machine's project that has no remote (`key` is `<machine>/<id>`, or a hand link's): the other machines'
/// projects with no remote, by name and machine (`proj-link` `<id>|<their key>`); a linked one offers Unlink (`<id>|`).
pub fn link_with(owner: &str,rows: &HashMap<String,Value>) -> Value {
    let cands = link_with_candidates(rows);
    link_with_using(owner, rows, &cands)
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
fn link_file_of(st: &State,p: &Value,href: &str) -> LinkFile {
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
    let home=crate::plat::dirs::home_or_empty();
    // a design file named alone (`main.kicad_sch`) that is not at the thread's root: the one of that name below it
    let base=super::filelink::root_of(st,&shown);
    let bare=crate::data::link::split_line(href.trim()).0.to_string();
    let found=if !base.is_empty() && !bare.contains('/') && !std::path::Path::new(&format!("{base}/{bare}")).is_file() { super::filelink::find_named(&base,&bare) } else { None };
    let href=found.as_deref().unwrap_or(href);
    let (thread,out)=match plan(st,&shown,href,&home,&|x| std::path::Path::new(x).is_file()) {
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
    match link_file_of(st,p,href) {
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
    prof!("present.unified");
    let plain = |v: Value| crate::presenter::Presented { value: v, snap: None, snap_bots_in_body: false, picker_agents: None, thread_entries: None, viewer_mech: None, project_page: None };
    let hub_info = env.hub_info(p);
    if text(p,"action")=="proj-go" { match find_go(st,p) { Some(c)=>return recent_unified(st,far,un,&c).map(plain), None=>{ let mut c=p.clone(); c["action"]=json!("proj-find-q"); c["value"]=json!(""); return recent_unified(st,far,un,&c).map(plain) } } }
    // a file clicked in a message or a note (present/filelink.rs): its project's thread and the viewer tab that draws it, never the system's app;
    // a `backplane://file/<scope>/<path>` link is the same
    if text(p,"action")=="link-file" { let href=text(p,"value").to_string(); return link_file(st,far,un,p,&href).map(plain) }
    if text(p,"action")=="link-open" { if let Some(r)=crate::md::refs::parse(text(p,"value").trim()).filter(|r|r.kind=="file") {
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
    if text(p,"action")=="link-open" { if let Some(page)=settings_link(text(p,"value")) { let mut c=p.clone(); c["action"]=json!("settings-page"); c["value"]=json!(page); return recent_unified_with_merged_env_presented(st,far,un,pre_merged,&c,env) } }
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
    let dispatched=if action.is_empty() { None } else {
        let store_opt=SECTION_HUB.with(|h|h.borrow().upgrade().map(|hub|hub.store.clone()));
        crate::session::dispatch::dispatch_with_session(&crate::session::dispatch::StoreStateFacts(st,store_opt.as_ref()),p,&session)
    };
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
            let owned_rows;
            let rows=match pre_merged {
                Some(r)=>r,
                None=>{
                    owned_rows=match (env.mirrors, env.reg_keep) {
                        (Some(m), Some(reg)) => merged_list_with_reg(st, far, m, reg),
                        _ => merged_here(st, far, un),
                    };
                    &owned_rows
                }
            };
            let Some(a)=super::sections::act(st,rows,action,value,&session["drafts"],p["now"].as_u64().unwrap_or(0)/1000) else { return refused("action.sidebar-section") };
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
        "mem-forget"|"recall-toggle"|"routine-toggle"|"routine-run"|"routine-delete" if bot_page.is_object() => {
            let bot=text(&p["target"],"id"); let rid=session["rid"].as_u64().unwrap_or(0);
            let row=bot_page["routines"].as_array().and_then(|rs|rs.iter().find(|r|text(r,"id")==value));
            let (m,q)=match (action,row) {
                ("mem-forget",_)=>("bots.forget",json!({"bot":bot,"key":value})),
                // Settings' infinite context switch (bots/recall): "on" or "off"
                ("recall-toggle",_)=>("bots.edit",json!({"bot":bot,"recall":if value=="off" {"off"} else {"on"}})),
                ("routine-toggle",Some(r))=>("bots.routine",json!({"bot":bot,"routine":value,"name":text(r,"name"),"prompt":text(r,"prompt"),"on":r["on"]!=json!(true),"keep":true})),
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
    // Dv.sync: an open Diff follows its thread
    // (a thread of another machine: its turn is in that machine's mirror, so its Diff is asked again when that turn moves)
    if !thread.is_empty() { let hold: &State=far.iter().map(|(_,f)|*f).find(|f|thread.contains('~') && f.threads.contains_key(thread)).unwrap_or(st); crate::session::pages::dv_sync(&crate::session::dispatch::StateFacts(hold),hub,&mut session,&mut cmds); }
    // Fab.sync for every request on a thread, view.open included: the window opens a thread with view.open (no select action), and the card
    // (Buy it in the header) comes only from fab.look. fab_tail asks only when where the thread stands changed since the last ask (@fab.at).
    let is_chat = !thread.is_empty() && st.threads.get(thread).is_some_and(|t| t.project == sidebar::CHATS);
    if !thread.is_empty() && !is_chat { crate::session::dispatch::fab_tail(&crate::session::dispatch::StateFacts(st),hub,&mut session,&mut cmds); }
    // A thread is drawn only when the async session seam supplied a native window and indexed page.
    // Composer fields are drawn from the same adopted draft that the action dispatcher patches.
    // a thread of a linked machine is drawn from that machine's display state (its page and window come from the mirror)
    let tst: &State=far.iter().map(|(_,f)|*f).find(|f|thread.contains('~') && f.threads.contains_key(thread)).unwrap_or(st);
    if !thread.is_empty() && !is_chat { super::viewer::sync_gerbers(tst,hub,&mut session,&mut cmds); }
    if thread.contains('~') && std::ptr::eq(tst,st) { return refused("thread.far-unknown") }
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
        if !stayed && !cmds.iter().any(|c|c["text"].as_str().is_some_and(|x|x.contains("kicad.watch.set"))) {
            if let Some((c,rid))=super::viewer::selection_set(st,hub,&session) { cmds.push(c); session["rid"]=json!(rid); }
            // a single page (Board, Schematic, 3D...) is watched again too: the connection's one watch was the last thread's
            else if let Some(o)=super::viewer::selection_watch(tst,hub,&session) { crate::session::patch::merge(&mut session,&o.patch); cmds.extend(o.before); }
        }
        session["drafts"]["@view.on"]=json!(thread);
        // the page on show was watched from a folder the thread's design is no longer shown from (it became a hardware project: viewer::rewatch_moved)
        if stayed && text(&session,"sel")==thread && !cmds.iter().any(|c|c["text"].as_str().is_some_and(|x|x.contains("\"kicad.watch"))) {
            if let Some(o)=super::viewer::rewatch_moved(st,hub,&session) { crate::session::patch::merge(&mut session,&o.patch); cmds.extend(o.before); }
        }
    }
    let defer_snap = env.defer_snap && p["noOverlay"] == json!(true);
    let (shown_thread, out_picker_agents, out_thread_entries, out_viewer_mech)=if thread.is_empty() { (Value::Null, None, None, None) }else{
        if !p["window"].is_object() { return refused("window.missing") }
        let mut peer_models = None;
        let thread_models = models_text_for(thread, hub_info, env.mirrors, &mut peer_models);
        let projects = super::mailpush::Projects { local: st, far, joined: un.far };
        match super::thread::thread_with_projects(tst,hub,thread,p,&session,hub_info,thread_models,text(&session["drafts"],thread),defer_snap,defer_snap,&projects) {
            Ok((value, pa, te, vm))=>(value, pa, te, vm),
            // a swarm's page stands without its viewer's thread: the page is what the person opened
            Err(reason) if !room_view.is_empty() => { super::refusal::report(reason); (Value::Null, None, None, None) },
            Err(reason)=>return refused(reason),
        }
    };
    // a thread of another machine: its marker with the full name, for the header (this machine's threads have none)
    let mut shown_thread=shown_thread;
    if shown_thread.is_object() {
        if p["client"]["kind"] == "desktop" && !thread.contains('~') && !thread.is_empty() {
            shown_thread["dragRoot"] = json!(super::viewer::root_of(tst, thread));
        }
        if let Some(m)=header_mark(far,tst,un) { shown_thread["mark"]=m; }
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
    let deleting=if del.is_empty() { Value::Null }else{json!({"id":if del.contains('|'){del.to_string()}else{format!("{hub}|{del}")},"title":"Delete thread","body":st.threads.get(del.strip_prefix(&format!("{hub}|" )).unwrap_or(del)).map(|t|t.title.as_str()).unwrap_or(""),"yes":"Delete","no":"Cancel"})};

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

    let (mut shown, ns_local, out_snap, snap_bots_in_body, snap_id, inv_id, out_project_page) = if let Some(s) = cached_snap {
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
        sm.insert("mouse".into(), json!({"2d":setting(st,"mouse.2d"),"3d":setting(st,"mouse.3d"),"invert":setting(st,"mouse.invert"),"natural":setting(st,crate::mouse::NATURAL_SCROLL_KEY),"nav":setting(st,crate::mouse::NAV_KEY)}));
        sm.insert("browserStart".into(), Value::String(crate::settings::browser_start::url(setting(st, crate::settings::browser_start::KEY))));
        sm.insert("renaming".into(), renaming);
        sm.insert("deleting".into(), deleting);
        sm.insert("bot".into(), Value::Null);
        sm.insert("settings".into(), if super::settings::is_open(&session) { super::settings::view(st, &session, hub_info) } else { Value::Null });
        sm.insert("newRoom".into(), super::botforms::new_room(st, hub, &session).unwrap_or(Value::Null));
        sm.insert("newBot".into(), super::botforms::new_bot(&session).unwrap_or(Value::Null));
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
        let mut out_project_page: Option<(u64, Arc<Value>)> = None;
        if let Some((base_id, base_pp)) = &s.project_page {
            let (pp_id, pp_arc) = hydrate_project_page_cached(*base_id, base_pp.as_ref(), st, side_sel, hub_info, env.cache);
            if defer_snap {
                sm.insert("projectPage".into(), Value::Null);
                out_project_page = Some((pp_id, pp_arc));
            } else {
                sm.insert("projectPage".into(), (*pp_arc).clone());
            }
        }
        if sf.contains_key("activeSettled") { sm.insert("activeSettled".into(), get_f("activeSettled")); }
        if sf.contains_key("conversationHistory") { sm.insert("conversationHistory".into(), get_f("conversationHistory")); }
        if sf.contains_key("olderProjects") { sm.insert("olderProjects".into(), get_f("olderProjects")); }
        let snap_arc = if defer_snap { Some(Arc::clone(sf)) } else { None };
        let local_out = patch_local_view_id(&s.local, &s.view_id, cur_view_id);
        (Value::Object(sm), local_out, snap_arc, bots_in_body, sf.id, sf.inv_id, out_project_page)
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
        let plan_opt = (!skip_plan).then(|| sidebar::plan_for_mode(st, &opts, mode == "active"));
        let fopen: HashSet<String>;
        let fopts;
        let fplans: Vec<(&str,&State,sidebar::Plan)>=if skip_plan || far.is_empty() { vec![] } else {
            // a linked project shown as one with a project here opens and shuts with it
            let mut fo = open.clone();
            for (f,l) in un_far.iter() { if open.contains(l) { fo.insert(f.clone()); } if open.contains(&format!("arch:{l}")) { fo.insert(format!("arch:{f}")); } }
            fopen = fo;
            fopts = sidebar::Opts { open:&fopen,..opts };
            far.iter().filter(|(_,f)|!f.projects.is_empty()).map(|(m,f)|(m.as_str(),*f,sidebar::plan(f,&fopts))).collect()
        };
        let (projects, projects_page) = if skip_plan {
            (vec![], Value::Null)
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
        // Pre-scan sparse `project.{pick,icon,color}.*` prefixes once instead of 3*N 100k-entry BTreeMap lookups.
        let proj_picks: crate::state::FastMap<&str, &str> = st.settings_prefix("project.pick.")
            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("project.pick.").map(|id| (id, v.as_str()))).flatten())
            .collect();
        let proj_icons: crate::state::FastMap<&str, &str> = st.settings_prefix("project.icon.")
            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("project.icon.").map(|id| (id, v.as_str()))).flatten())
            .collect();
        let proj_colors: crate::state::FastMap<&str, &str> = st.settings_prefix("project.color.")
            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("project.color.").map(|id| (id, v.as_str()))).flatten())
            .collect();
        let mut kbuf = String::with_capacity(48);
        let mut projects: Vec<Value>=selected.into_iter().filter_map(|owner| {
            // the plan (and state) that holds this project: this hub's, else the linked machine's it came from
            let (pst,pplan,machine)=if st.projects.contains_key(owner) { (st,plan,"") } else { match fplans.iter().find(|(_,f,_)|f.projects.contains_key(owner)) { Some((m,f,fp)) => (*f,fp,*m), None => (st,plan,"") } };
            let mut project=pplan.project(owner,&mut |kind,ids| {
                let (mut indices,pager)=ns.slice_ids(ids,kind,owner,row_limit,side_sel);
                indices.sort_unstable(); // Mob.native.tree_rows filters in tree order.
                (indices,pager)
            })?;
            let (pick, icon_raw, color_raw) = if std::ptr::eq(pst, st) {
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
                    let Some(mut fproj)=fp.project(fid,&mut |kind,ids| { let (mut indices,pager)=ns.slice_ids(ids,kind,fid,row_limit,side_sel); indices.sort_unstable(); (indices,pager) }) else { continue };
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
            merged_fields(&mut project,un.rows.get(owner),hub,opts.now,un.here,&session["drafts"]);
            if machine.is_empty() { let l=link_with_using(owner,un.rows,&link_cands); if l.as_array().map_or(false,|a|!a.is_empty()) { project["linkWith"]=l; } }
            Some(project)
        }).collect();
        // a project every machine of which is off (known from the registry on the home): its row, dimmed, after the live ones
        if mode!="active" { for (k,r) in un.rows.iter().filter(|(k,_)|k.starts_with("@off:")) { if query.is_empty() || fuzzy_hit(text(r,"name"),&query) { projects.push(off_project(k,r,hub,opts.now)); } } }
        // the machine switcher filters the merged rows: the rows that machine has a copy of, with that machine's threads only
        if !mpick.is_empty() { projects=pick_filter(projects,&mpick); }
        (projects, projects_page)
        };

        // Tier 2 (InvariantCache): reuse `rooms`, `groupsTo`, and `jump` when WorldKey + hub match and `now_s < jump_valid_until`.
        // When `defer_snap && query.is_empty() && snap_eligible`, share `Arc<InvValues>` directly into `SnapFields` with zero JSON clones.
        let (inv_key, zero_clone_inv, jump_cache_key, mut reused_jump_packed, rooms_shown, rooms_arc, cached_groups_to, mut cached_jump, mut inv_id, mut shared_inv): (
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
        let zero_clone_inv = defer_snap && query.is_empty() && snap_key.is_some();
        let jump_cache_key = match (env.mirrors, env.reg_keep) {
            (Some(m), Some(reg)) => Some(JumpCacheKey::of(st, far, m, reg, hub)),
            _ => None,
        };
        let mut reused_jump_packed: Option<(crate::retained::Packed, u64)> = None;
        let (rooms_shown, rooms_arc, cached_groups_to, mut cached_jump, mut inv_id, mut shared_inv): (Value, Option<Arc<Value>>, Option<Value>, Option<Value>, u64, Option<Arc<InvValues>>) = match cached_inv_arc {
            Some(e) => {
                let jump_ok = now_s < e.jump_valid_until;
                if zero_clone_inv && jump_ok {
                    (Value::Null, Some(Arc::clone(&e.values.rooms)), Some(Value::Null), Some(Value::Null), e.id, Some(Arc::clone(&e.values)))
                } else {
                    (
                        if zero_clone_inv { Value::Null } else { (*e.values.rooms).clone() },
                        Some(Arc::clone(&e.values.rooms)),
                        Some((*e.values.groups_to).clone()),
                        if jump_ok { Some(e.values.jump.get().into_owned()) } else { None },
                        if jump_ok { e.id } else { 0 },
                        if jump_ok && query.is_empty() { Some(Arc::clone(&e.values)) } else { None },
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
                    .and_then(|cm| cm.lock().ok().and_then(|c| c.rooms.as_ref().filter(|(k, _)| *k == rkey).map(|(_, v)| Arc::clone(v))))
                    .unwrap_or_else(|| {
                        let v = Arc::new(Value::Array(rooms(st, far, un, hub)));
                        if let Some(cm) = env.cache {
                            if let Ok(mut c) = cm.lock() {
                                c.rooms = Some((rkey, Arc::clone(&v)));
                            }
                        }
                        v
                    });
                let rooms_val = if zero_clone_inv { Value::Null } else { (*rooms_arc).clone() };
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
        let mut project_page_base: Option<(u64, Arc<Value>)> = None;
        let mut out_project_page: Option<(u64, Arc<Value>)> = None;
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
            sm.insert("projects".into(), Value::Array(projects));
            sm.insert("sidebarPages".into(), pages);
            sm.insert("nativeSidebar".into(), json!(1));
            sm.insert("active".into(), get_c("active"));
            sm.insert("legacy".into(), get_c("legacy"));
            sm.insert("thread".into(), shown_thread);
            sm.insert("rooms".into(), rooms_shown);
            sm.insert("bots".into(), bots_val);
            sm.insert("theme".into(), Value::String(setting(st, "ui.theme").into()));
            sm.insert("notifySound".into(), Value::Bool(crate::push::sound_on(st.settings.get(crate::push::SOUND).map(String::as_str))));
            sm.insert("mouse".into(), json!({"2d":setting(st,"mouse.2d"),"3d":setting(st,"mouse.3d"),"invert":setting(st,"mouse.invert"),"natural":setting(st,crate::mouse::NATURAL_SCROLL_KEY),"nav":setting(st,crate::mouse::NAV_KEY)}));
            sm.insert("browserStart".into(), Value::String(crate::settings::browser_start::url(setting(st, crate::settings::browser_start::KEY))));
            sm.insert("renaming".into(), renaming);
            sm.insert("deleting".into(), deleting);
            sm.insert("bot".into(), Value::Null);
            sm.insert("settings".into(), if super::settings::is_open(&session) { super::settings::view(st, &session, hub_info) } else { Value::Null });
            sm.insert("newRoom".into(), super::botforms::new_room(st, hub, &session).unwrap_or(Value::Null));
            sm.insert("newBot".into(), super::botforms::new_bot(&session).unwrap_or(Value::Null));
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
            if let Some((base_id, base_pp)) = &core.project_page {
                project_page_base = Some((*base_id, Arc::clone(base_pp)));
                let (pp_id, pp_arc) = hydrate_project_page_cached(*base_id, base_pp.as_ref(), st, side_sel, hub_info, env.cache);
                if defer_snap {
                    sm.insert("projectPage".into(), Value::Null);
                    out_project_page = Some((pp_id, pp_arc));
                } else {
                    sm.insert("projectPage".into(), (*pp_arc).clone());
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
            sm.insert("projects".into(), Value::Array(projects));
            sm.insert("sidebarPages".into(), pages);
            sm.insert("nativeSidebar".into(), json!(1));
            sm.insert("active".into(), Value::Array(vec![]));
            sm.insert("legacy".into(), Value::Array(vec![]));
            sm.insert("thread".into(), shown_thread);
            sm.insert("rooms".into(), rooms_shown);
            sm.insert("bots".into(), Value::Array({ prof!("present.unified.bots"); bots(st, far, un, hub, opts.now) }));
            sm.insert("theme".into(), Value::String(setting(st, "ui.theme").into()));
            sm.insert("notifySound".into(), Value::Bool(crate::push::sound_on(st.settings.get(crate::push::SOUND).map(String::as_str))));
            sm.insert("mouse".into(), json!({"2d":setting(st,"mouse.2d"),"3d":setting(st,"mouse.3d"),"invert":setting(st,"mouse.invert"),"natural":setting(st,crate::mouse::NATURAL_SCROLL_KEY),"nav":setting(st,crate::mouse::NAV_KEY)}));
            sm.insert("browserStart".into(), Value::String(crate::settings::browser_start::url(setting(st, crate::settings::browser_start::KEY))));
            sm.insert("renaming".into(), renaming);
            sm.insert("deleting".into(), deleting);
            sm.insert("bot".into(), Value::Null);
            sm.insert("settings".into(), if super::settings::is_open(&session) { super::settings::view(st, &session, hub_info) } else { Value::Null });
            sm.insert("newRoom".into(), super::botforms::new_room(st, hub, &session).unwrap_or(Value::Null));
            sm.insert("newBot".into(), super::botforms::new_bot(&session).unwrap_or(Value::Null));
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
        { let owned_rows;
          let rows=match pre_merged {
              Some(r)=>r,
              None=>{
                  prof!("present.unified.hydrate");
                  owned_rows=match env.cached_merged {
                      Some(cm) => cm.hydrate(st, far),
                      None => match (env.mirrors, env.reg_keep) {
                          (Some(m), Some(reg)) => merged_list_with_reg(st, far, m, reg),
                          _ => merged_here(st, far, un),
                      },
                  };
                  &owned_rows
              }
          };
          let open=super::sections::opened(&session);
          let c=super::sections::Ctx{ hub,now:opts.now,query:&query,open:&open,selected:side_sel };
          let bub=shown["bots"].as_array().and_then(|b|b.iter().find(|r|r["uber"]==json!(true))).cloned().unwrap_or(Value::Null);
          let need_inv_store = cached_groups_to.is_none() || cached_jump.is_none() || reused_jump_packed.is_some();
          let rooms_for_cache = if need_inv_store && !zero_clone_inv {
              Some(shown["rooms"].clone())
          } else {
              None
          };
          if !query.is_empty() {
              let ql = query.to_lowercase();
              if let Some(arr) = shown["bots"].as_array_mut() {
                  arr.retain(|r| r["name"].as_str().unwrap_or("").to_lowercase().contains(&ql) || r["note"].as_str().unwrap_or("").to_lowercase().contains(&ql));
              }
              if let Some(arr) = shown["rooms"].as_array_mut() {
                  arr.retain(|r| r["name"].as_str().unwrap_or("").to_lowercase().contains(&ql));
              }
          }
          let chats_key = if query.is_empty() && env.cache.is_some() {
              let sel_chat = if st.threads.get(side_sel).is_some_and(|t| t.project == crate::sidebar::CHATS) {
                  side_sel.to_string()
              } else {
                  String::new()
              };
              Some(ChatsCacheKey { chats_rev: st.chats_rev, hub: hub.to_string(), selected_chat: sel_chat })
          } else {
              None
          };
          let cached_chats_val: Option<Value> = chats_key.as_ref().and_then(|ck| {
              env.cache.and_then(|cm| cm.lock().ok().and_then(|c| {
                  c.chats.as_ref().filter(|e| e.key == *ck && now_s < e.valid_until).map(|e| e.value.clone())
              }))
          });
          let (sections_val, jump_val, groups_to_val, built_chats) = super::sections::build_and_jump_cached_with_chats(st, rows, &bub, &c, cached_jump, cached_groups_to, cached_chats_val);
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
          shown["sections"]=if mpick.is_empty() { sections_val } else { super::sections::build_picked(st, rows, &bub, &c, &mpick) };
          // the sidebar's tabs (Focus, Projects, Crew) and their counts; Crew counts the bots that ask or failed
          let crew_asks=shown["bots"].as_array().map_or(0,|b|b.iter().filter(|r|matches!(r["mood"].as_str(),Some("wait"|"error"))).count() as u64);
          shown["sideTabs"]=super::sections::tabs_for(st,&shown["sections"],crew_asks);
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
                  let mut jump_opt = Some(jump_val);
                  let (jump_packed, valid_until) = match reused_jump_packed {
                      Some((p, vu)) => (p, vu),
                      None => {
                          let vu = super::sections::jump_valid_until(rows, opts.now);
                          let p = if zero_clone_inv {
                              crate::retained::Packed::from_hot(jump_opt.take().unwrap())
                          } else {
                              crate::retained::Packed::from_hot(jump_opt.as_ref().unwrap().clone())
                          };
                          if let Some(jk) = jump_cache_key {
                              if let Ok(mut guard) = cm.lock() {
                                  guard.jump = Some(JumpCacheEntry { key: jk, valid_until: vu, packed: p.clone() });
                              }
                          }
                          (p, vu)
                      }
                  };
                  let prev_groups_to: Option<Arc<Value>> = cm.lock().ok()
                      .and_then(|guard| guard.invariant.as_ref().map(|e| Arc::clone(&e.values.groups_to)));
                  let new_id = next_cache_id();
                  if zero_clone_inv {
                      // Zero-clone path: share `rooms` and unchanged `groupsTo` `Arc<Value>` and move `jump` directly into shared `Arc<InvValues>`.
                      let rooms_shared = rooms_arc.unwrap_or_else(|| {
                          let raw = shown.as_object_mut().and_then(|sm| sm.get_mut("rooms")).map(|slot| std::mem::replace(slot, Value::Null)).unwrap_or(Value::Null);
                          Arc::new(raw)
                      });
                      let groups_shared = match prev_groups_to {
                          Some(prev) if crate::delta::value_eq_ordered(prev.as_ref(), &groups_to_val) => prev,
                          _ => Arc::new(groups_to_val),
                      };
                      let inv_vals = Arc::new(InvValues { rooms: rooms_shared, groups_to: groups_shared, jump: jump_packed });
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
                      shown["jump"] = Value::Null;
                      shown["groupsTo"] = Value::Null;
                  } else {
                      let rooms_shared = rooms_arc.unwrap_or_else(|| Arc::new(rooms_for_cache.unwrap_or(Value::Null)));
                      let groups_shared = match prev_groups_to {
                          Some(prev) if crate::delta::value_eq_ordered(prev.as_ref(), &groups_to_val) => prev,
                          _ => Arc::new(groups_to_val.clone()),
                      };
                      let inv_vals = Arc::new(InvValues {
                          rooms: rooms_shared,
                          groups_to: groups_shared,
                          jump: jump_packed,
                      });
                      let entry = Arc::new(InvariantEntry {
                          id: new_id,
                          key: ik,
                          values: Arc::clone(&inv_vals),
                          jump_valid_until: valid_until,
                          _reg_keep: Arc::clone(reg),
                      });
                      let _old_inv = cm.lock().ok().and_then(|mut guard| guard.invariant.replace(entry));
                      drop_arc_off_thread(_old_inv);
                      if query.is_empty() { shared_inv = Some(inv_vals); }
                      inv_id = new_id;
                      shown["jump"] = jump_opt.take().unwrap();
                      shown["groupsTo"] = groups_to_val;
                  }
              } else {
                  shown["jump"] = jump_val;
                  shown["groupsTo"] = groups_to_val;
              }
          } else {
              shown["jump"] = jump_val;
              shown["groupsTo"] = groups_to_val;
          }
          let key=text(&session["drafts"],"@ppage");
          if !key.is_empty() {
            let base_pp = Arc::new(super::sections::page(st,rows,key,&c,open.contains("page-done")));
            let base_id = next_cache_id();
            let (pp_id, pp_arc) = hydrate_project_page_cached(base_id, base_pp.as_ref(), st, side_sel, hub_info, env.cache);
            project_page_base = Some((base_id, base_pp));
            if defer_snap {
                shown["projectPage"] = Value::Null;
                out_project_page = Some((pp_id, pp_arc));
            } else {
                shown["projectPage"] = (*pp_arc).clone();
            }
          } }
        // the Active view: what needs the person first, then the recently settled folded under "Settled N" (a search shows them)
        let plan = plan_opt.as_ref().unwrap();
        if mode=="active" {
            let keep=|title:&str,proj:&str| query.is_empty() || fuzzy_hit(title,&query) || fuzzy_hit(proj,&query);
            let (live,faded)=if here_on { plan.active_keyed(&keep) } else { (vec![],vec![]) };
            let (mut lives,mut fadeds)=(vec![live],vec![faded]);
            for (m,_,fp) in fplans.iter().filter(|(m,_,_)|mpick.is_empty() || *m==mpick) { let (mut l,mut f)=fp.active_keyed(&keep);
                // a linked machine's thread names its machine, and the project it is shown in here
                for r in l.iter_mut().chain(f.iter_mut()).map(|x|&mut x.1) { r["machine"]=json!(m); r["mark"]=un.mark(m); let fid=text(r,"projectId").strip_prefix(&format!("{hub}|")).unwrap_or("").to_string(); if let Some(lp)=un.far.get(&fid).and_then(|l|st.projects.get(l).or_else(||far.iter().find_map(|(_,f)|f.projects.get(l))).map(|p|(l,p))) { r["projectId"]=json!(format!("{hub}|{}",lp.0)); r["project"]=json!(lp.1.title); } }
                lives.push(l); fadeds.push(f); }
            // every machine's rows in one order: what needs the person first, then the newest
            let live: Vec<Value>=sidebar::merge_ordered(lives,&|x|x.0).into_iter().map(|x|x.1).collect();
            let faded: Vec<Value>=sidebar::merge_ordered(fadeds,&|x|x.0).into_iter().map(|x|x.1).collect();
            let open=flag(&session,"active-settled") || !query.is_empty();
            let faded_len = faded.len();
            shown["active"] = Value::Array(live);
            let mut as_map = serde_json::Map::with_capacity(3);
            as_map.insert("count".into(), json!(faded_len));
            as_map.insert("open".into(), Value::Bool(open));
            as_map.insert("rows".into(), Value::Array(if open { faded } else { vec![] }));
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
        let ns_local = ns.local();
        let mut snap_id = 0u64;
        let mut out_snap: Option<Arc<SnapFields>> = None;
        let mut bots_in_body = false;
        if let (Some(sk), Some(cm), Some(reg)) = (snap_key, env.cache, env.reg_keep) {
            let new_snap_id = next_cache_id();
            let valid_until = {
                prof!("present.unified.valid_until");
                let pp_val = project_page_base.as_ref().map(|(_, v)| v.as_ref());
                if let Some(mut vu) = core_valid_until {
                    // Core valid_until already checked all 8k threads + sections + bots + legacy; only cap against `projects`.
                    cap_rendered_ago(&shown, pp_val, st, far, hub, now_s, &mut vu);
                    vu
                } else {
                    sidebar_valid_until(st, far, un, &shown, pp_val, hub, now_s)
                }
            };
            let has_shared_inv = shared_inv.is_some();
            // Populate Tier 2.5 SidebarCore on a core miss so subsequent misses with different
            // `target_kind`/`target_id`/`generation`/`epoch`/`native_key` reuse `CoreFields` with zero clones.
            prof!("present.unified.pack");
            if shared_core.is_none() {
                if let Some(ck) = core_key {
                    let mut core_map = serde_json::Map::with_capacity(CORE_SHOWN_KEYS.len());
                    if defer_snap {
                        if let Some(sm) = shown.as_object_mut() {
                            for &k in CORE_SHOWN_KEYS {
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
                    let prev_core: Option<Arc<CoreFields>> = cm.lock().ok()
                        .and_then(|guard| guard.core.last().map(|c| Arc::clone(&c.fields)));
                    let cf = Arc::new(CoreFields::from_map(core_map, prev_core.as_deref().map(|c| &c.fields)));
                    let core_entry = Arc::new(SidebarCore {
                        valid_from: now_s,
                        valid_until,
                        key: ck,
                        fields: Arc::clone(&cf),
                        project_page: project_page_base.clone(),
                        _reg_keep: Arc::clone(reg),
                    });
                    let evicted_core = cm.lock().ok().and_then(|mut guard| {
                        if let Some(pos) = guard.core.iter().position(|c| c.key == core_entry.key) {
                            let old = guard.core.remove(pos);
                            guard.core.push(core_entry);
                            Some(old)
                        } else {
                            guard.core.push(core_entry);
                            if guard.core.len() > SIDEBAR_CORE_CAP {
                                Some(guard.core.remove(0))
                            } else {
                                None
                            }
                        }
                    });
                    drop_arc_off_thread(evicted_core);
                    shared_core = Some(cf);
                }
            } else if defer_snap && bot_page.is_object() {
                bots_in_body = true;
            }
            let has_shared_core = shared_core.is_some();
            let mut fields = serde_json::Map::with_capacity(if has_shared_core { 4 } else { SNAP_SHOWN_KEYS.len() });
            if defer_snap {
                if let Some(sm) = shown.as_object_mut() {
                    for &k in SNAP_SHOWN_KEYS {
                        if has_shared_inv && INV_SHOWN_KEYS.contains(&k) {
                            continue;
                        }
                        if has_shared_core && CORE_SHOWN_KEYS.contains(&k) {
                            continue;
                        }
                        if let Some(slot) = sm.get_mut(k) {
                            let val = std::mem::replace(slot, Value::Null);
                            fields.insert(k.to_string(), val);
                        }
                    }
                    if !has_shared_core && bot_page.is_object() {
                        if let (Some(slot), Some(bv)) = (sm.get_mut("bots"), fields.get("bots")) {
                            *slot = bv.clone();
                            bots_in_body = true;
                        }
                    }
                }
            } else if let Some(sm) = shown.as_object() {
                for &k in SNAP_SHOWN_KEYS {
                    if has_shared_inv && INV_SHOWN_KEYS.contains(&k) {
                        continue;
                    }
                    if has_shared_core && CORE_SHOWN_KEYS.contains(&k) {
                        continue;
                    }
                    if let Some(v) = sm.get(k) {
                        fields.insert(k.to_string(), v.clone());
                    }
                }
            }
            let prev_snap: Option<Arc<SnapFields>> = cm.lock().ok()
                .and_then(|guard| guard.sidebar.last().map(|s| Arc::clone(&s.fields)));
            let snap_fields = Arc::new(SnapFields::from_map(
                new_snap_id,
                inv_id,
                fields,
                shared_core,
                shared_inv,
                prev_snap.as_deref().map(|s| &s.fields),
            ));
            let snap = Arc::new(SidebarSnap {
                bytes: snap_fields.bytes() + crate::json_budget::weight(&ns_local)
                    + project_page_base.as_ref().map_or(0, |(_, page)| crate::json_budget::weight(page)),
                valid_from: now_s,
                valid_until,
                key: sk,
                view_id: cur_view_id.to_string(),
                fields: Arc::clone(&snap_fields),
                project_page: project_page_base,
                local: ns_local.clone(),
                _reg_keep: Arc::clone(reg),
            });
            let mut evicted = Vec::new();
            if let Ok(mut guard) = cm.lock() {
                if let Some(pos) = guard.sidebar.iter().position(|s| s.key == snap.key) {
                    evicted.push(guard.sidebar.remove(pos));
                }
                // Keep at least the newest few even on non-deferred views.
                // Shrink after a burst as soon as clients release their bases.
                if snap.bytes <= SIDEBAR_SNAP_BYTES {
                    let mut bytes = snap.bytes + guard.sidebar.iter().map(|s| s.bytes).sum::<usize>();
                    while guard.sidebar.len() >= 4 || bytes > SIDEBAR_SNAP_BYTES {
                        let unused = guard.sidebar.iter().position(|s| Arc::strong_count(&s.fields) == 1);
                        let full = guard.sidebar.len() >= SIDEBAR_SNAP_CAP || bytes > SIDEBAR_SNAP_BYTES;
                        let Some(i) = unused.or_else(|| full.then_some(0)) else { break };
                        bytes -= guard.sidebar[i].bytes;
                        evicted.push(guard.sidebar.remove(i));
                    }
                    guard.sidebar.push(snap);
                }
            }
            for old in evicted { drop_arc_off_thread(Some(old)); }
            if defer_snap {
                out_snap = Some(snap_fields);
            }
            snap_id = new_snap_id;
        }
        (shown, ns_local, out_snap, bots_in_body, snap_id, inv_id, out_project_page)
    };
    // the query in force, said back once the box has been used (the client takes it when it is not what it sent: Enter clears it)
    if session["drafts"].as_object().map_or(false,|d|d.contains_key("@f.pq")) { shown["search"]=json!({"query":query,"hint":"Search\u{2026}"}); }
    if !text(&session["drafts"], "@proj.open").is_empty() { let f=picker::folders(&session["drafts"],&crate::plat::dirs::home_or_empty(),&st.projects.iter().filter(|(_,p)|!p.removed).map(|(id,p)|(p.root.as_str(),id.as_str())).collect::<Vec<_>>()); if !f.is_null() { shown["folders"]=f; } } // (present only while the picker is open)
    if !thread.is_empty() { let (usage_val, tok_chip_val) = { prof!("present.unified.usage"); super::keys::usage_and_chip(tst, thread, now_s) }; shown["usage"] = usage_val; shown["tokChip"] = json!(tok_chip_val);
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
    Some(crate::presenter::Presented {
        value: Value::Object(out),
        snap: out_snap,
        snap_bots_in_body,
        picker_agents: out_picker_agents,
        thread_entries: out_thread_entries,
        viewer_mech: out_viewer_mech,
        project_page: out_project_page,
    })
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
    // These are explicit output differences, not additional parity normalisations. The JS replay gate
    // still compares the whole answer and must report them until the corresponding slices are ported.
    const OMITTED: &[&str]=&["bubHomes","online","version","error","note","sel","making","lang","empty","older","settled","view","rowMenu","removing","search","folders","tour","starNudge","find","island","islands","uber","hub","hubs","usageMachines","found","tabs"];
    const OVERLAY_OMITTED: &[&str]=&["machineUsage","tabs","online","version","seq","error","bubHome","lang","note","sel","making","empty","older","view","settled","rowMenu","search","removing","tour","starNudge","find","folders","island","islandAt","uber","plane"];
    fn retain_root(v: &mut Value, omitted: &[&str]) {
        let m=v.as_object_mut().unwrap();
        for k in omitted { assert!(m.remove(*k).is_some(),"named approved difference absent in oracle: {k}"); }
    }
    fn oracle(fixture: &str) {
        let recording:Value=serde_json::from_str(fixture).unwrap(); let frames=recording["frames"].as_array().unwrap();
        let mut st=State::new(); st.lean=true; let mut now=0;
        for frame in &frames[..7] {
            let j=&frame["json"];
            if matches!(text(j,"t"),"log"|"changes") {
                for event in j["items"].as_array().unwrap() { st.apply(event); now=now.max(event["at"].as_u64().unwrap_or(0)); }
            }
        }
        let expected=&frames[7]["json"]["result"];
        let mut p=frames[3]["json"]["p"].clone();
        p["viewId"]=expected["viewId"].clone(); p["revision"]=json!(st.seq); p["now"]=json!(now*1000); p["nativeKey"]=json!("00112233445566778899aabbccddeeff");
        let mut actual=recent(&st,&p).expect("recorded recent request is ported");
        // approved differences: a project carries its badge colour (`color`, `css`; present/badge.rs) and whether its chevron folded it (`closed`), which 0.14's recording does not have
        for path in ["/shown/projects","/overlay/j/projects"] { for pr in actual.pointer_mut(path).and_then(|v| v.as_array_mut()).into_iter().flatten() { if let Some(o)=pr.as_object_mut() { o.remove("color"); o.remove("css"); o.remove("closed"); o.remove("swarms"); /* a project's swarms (docs/SWARM.md), which 0.14 had none of */
            // and a red row's want word (sidebar::want), drawn where its age goes
            for k in ["threads","settled","snoozed","archived"] { for r in o.get_mut(k).and_then(|v| v.as_array_mut()).into_iter().flatten() { if let Some(r)=r.as_object_mut() { r.remove("want"); } } } } } }
        // approved additions: the sidebar's sections, Ctrl+K's list, the groups a project moves to, a project's page (present/sections.rs), the Browser's start page (settings/browser_start.rs), the Settings pages for Ctrl+K (present/settings.rs `palette_pages`), which 0.14 has none of
        for path in ["/shown","/overlay/j"] { if let Some(o)=actual.pointer_mut(path).and_then(|v|v.as_object_mut()) { for k in ["sections","sideTabs","jump","groupsTo","projectPage","mouse","browserStart","settingsPages","notifySound","focusEnabled"] { o.remove(k); } } }
        let mut shown=expected["shown"].clone(); retain_root(&mut shown,OMITTED);
        assert_eq!(actual["shown"],shown,"retained GPUI shown fields differ (no value normalisations)");
        let mut overlay=expected["overlay"].clone(); retain_root(&mut overlay["j"],OVERLAY_OMITTED);
        assert_eq!(actual["overlay"],overlay,"retained overlay fields differ");
        for k in ["remoteReady","session","cmds","window"] { assert_eq!(actual[k],expected[k],"{k}"); }
    }
    #[test] fn a_machine_known_from_the_registry_that_answers_is_not_dimmed_in_the_sections() {
        use crate::present::merged::{RegProject,RegMachine,RegThread};
        let st={ let mut s=State::new(); s.lean=true; s }; let marks=HashMap::new(); let un=Unified{ far:&HashMap::new(), marks:&marks, here:"laptop", rows:&HashMap::new() };
        let reg=vec![RegProject{ key:"github.com/o/r".into(), name:"Far".into(), origin:"github.com/o/r".into(), machines:vec![RegMachine{ machine:"desktop".into(), id:"p9".into(), folder:"/d/r".into(), seen:1 }],
            threads:vec![RegThread{ machine:"desktop".into(), id:"t9".into(), title:"runs".into(), status:"running".into(), activity:1, pinned:false }] }];
        let open=HashSet::new(); let c=super::super::sections::Ctx{ hub:"h",now:2,query:"",open:&open,selected:"" };
        let row=|rows: &[super::super::merged::MergedProject]| super::super::sections::build(&st,rows,&Value::Null,&c).as_array().unwrap().iter().find(|s|s["id"]=="active").unwrap()["rows"][0].clone();
        // no mirrors to ask (a test, the oracle): known from the registry alone, the machine is off and the row dimmed
        let p=row(&merged_with(&st,&[],&un,None,&reg)); assert_eq!((p["dots"][0]["dim"].clone(),p["off"].clone()),(json!(true),json!(true)));
        // linked and answering: its chip is on and the row is not dimmed (mirror::live_chips, the one rule)
        let m=crate::mirror::Mirrors::default(); m.set_names(Arc::new(||vec![("L1".to_string(),"desktop".to_string())]));
        let rows=merged_with(&st,&[],&un,Some(&m),&reg); assert_eq!(rows[0].machines[0]["state"],"on");
        let p=row(&rows); assert_eq!((p["dots"][0]["dim"].clone(),p["off"].clone()),(json!(false),json!(false)));
        // linked but away: still dimmed
        m.set_away("L1",true); let p=row(&merged_with(&st,&[],&un,Some(&m),&reg)); assert_eq!(p["dots"][0]["dim"],json!(true));
    }
    #[test] fn recorded_js_recent_gpui() { oracle(include_str!("fixtures/session-recent.json")); }
    #[test] fn recorded_js_recent_gpuid() { oracle(include_str!("fixtures/session-recent-d.json")); }
    /// A fresh home (no projects, no threads): the sidebar descriptor has null pages, and the phone's bridge then requires `projects`, `active` and `legacy` to be
    /// arrays (empty) in BOTH `shown` and `overlay.j` (src/mobile/thin-native-host-307265.js sidebarRange); a missing key is its 'invalid view presentation'.
    #[test] fn a_fresh_home_sends_projects_active_and_legacy_as_empty_lists_in_shown_and_overlay() {
        let recording:Value=serde_json::from_str(include_str!("fixtures/session-recent.json")).unwrap(); let frames=recording["frames"].as_array().unwrap();
        let mut st=State::new(); st.lean=true;
        let mut p=frames[3]["json"]["p"].clone(); p["viewId"]=frames[7]["json"]["result"]["viewId"].clone(); p["revision"]=json!(1); p["now"]=json!(1000); p["nativeKey"]=json!("00112233445566778899aabbccddeeff");
        let out=recent(&st,&p).expect("a fresh home is claimed");
        for (name,v) in [("shown",&out["shown"]),("overlay.j",&out["overlay"]["j"])] {
            for k in ["projects","active","legacy"] { assert_eq!(v[k],json!([]),"{name}.{k} is an empty list"); }
            assert_eq!(v["nativeSidebar"],1,"{name}.nativeSidebar");
        }
        assert_eq!(out["shown"]["sidebarPages"],out["overlay"]["j"]["sidebarPages"]);
    }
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
    /// The home (boat-hub) has no copy; desktop and framework each have one: ONE row, drawn from the first machine's copy, holding both machines'
    /// threads, its chips naming both, no "on <machine>" of one; a machine picked keeps that row with that machine's threads.
    #[test] fn two_linked_machines_copies_are_one_row_on_a_hub_with_none() {
        let mut st=State::new(); st.lean=true;
        let mk=|evs: Vec<Value>| { let mut f=State::new(); f.lean=true; for e in evs { event(&mut f,e); } f };
        let d=mk(vec![json!({"$":"ProjectCreated","id":"D~p1","title":"repo-desk","root":"/d","at":1}), json!({"$":"ThreadCreated","id":"D~t1","project":"D~p1","title":"on desk","at":5})]);
        let f=mk(vec![json!({"$":"ProjectCreated","id":"F~p1","title":"repo-fw","root":"/f","at":1}), json!({"$":"ThreadCreated","id":"F~t1","project":"F~p1","title":"on fw","at":7})]);
        let far=vec![("desktop".to_string(),&d),("framework".to_string(),&f)];
        let origin=|id: &str| if id.ends_with("~p1") { "github.com/o/r".to_string() } else { String::new() };
        let list=super::super::merged::merged_projects(&st,&far,&|_|false,&origin,"boat-hub",&[]);
        let j=super::super::merged::join_of(&list,&["desktop".to_string(),"framework".to_string()]);
        assert_eq!(j.far.get("F~p1").map(String::as_str),Some("D~p1"));
        let marks: HashMap<String,Value>=far.iter().map(|(n,_)|(n.clone(),crate::mirror::mark_of(n,false))).collect();
        let un=Unified{ far:&j.far, marks:&marks, here:"boat-hub", rows:&j.rows };
        let v=recent_unified(&st,&far,&un,&params()).unwrap(); let ps=v["shown"]["projects"].as_array().unwrap();
        assert_eq!(ps.len(),1,"{ps:?}");
        let p=&ps[0]; assert_eq!(p["key"],"github.com/o/r"); assert!(p.get("mark").is_none(),"no single machine's label");
        assert_eq!(p["also"],"on desktop, framework");
        assert_eq!(p["machineChips"].as_array().unwrap().iter().map(|c|c["short"].as_str().unwrap()).collect::<Vec<_>>(),["framework","desktop"],"by activity");
        assert_eq!(p["threads"].as_array().unwrap().iter().map(|r|(r["id"].as_str().unwrap(),r["mark"]["short"].as_str().unwrap())).collect::<Vec<_>>(),[("h|F~t1","framework"),("h|D~t1","desktop")]);
        // the picker: where it runs by default first (framework: the livelier, no copy here), then Clone it here and a Boat (off: no Boat account)
        assert_eq!(p["newOn"].as_array().unwrap().iter().map(|o|(o["value"].as_str().unwrap(),o["kind"].as_str().unwrap(),o["disabled"]==true)).collect::<Vec<_>>(),
            [("F~p1","machine",false),("D~p1","machine",false),("github.com/o/r","clone",false),("github.com/o/r","boat",true)]);
        assert_eq!(p["runsOn"],"runs on framework");
        let mut q=params(); q["session"]["drafts"]["@machine"]=json!("framework");
        let v=recent_unified(&st,&far,&un,&q).unwrap(); let ps=v["shown"]["projects"].as_array().unwrap();
        assert_eq!((ps.len(),ps[0]["threads"].as_array().unwrap().iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>()),(1,vec!["h|F~t1"]));
        // a machine that is off (registry only): its chip dimmed, its threads listed, not opened
        let reg=vec![super::super::merged::RegProject{ key:"github.com/o/r".into(), name:"repo".into(), origin:"github.com/o/r".into(),
            machines:vec![super::super::merged::RegMachine{ machine:"laptop".into(), id:"p4".into(), folder:"/l".into(), seen:3 }],
            threads:vec![super::super::merged::RegThread{ machine:"laptop".into(), id:"laptop~t4".into(), title:"off one".into(), status:"needs".into(), activity:9, pinned:false }] }];
        let list=super::super::merged::merged_projects(&st,&far,&|_|false,&origin,"boat-hub",&reg);
        let j=super::super::merged::join_of(&list,&["desktop".to_string(),"framework".to_string()]);
        let un=Unified{ far:&j.far, marks:&marks, here:"boat-hub", rows:&j.rows };
        let v=recent_unified(&st,&far,&un,&params()).unwrap(); let p=&v["shown"]["projects"][0];
        let off=p["threads"].as_array().unwrap().iter().find(|r|r["off"]==true).unwrap();
        assert_eq!((off["id"].as_str(),off["mark"]["note"].as_str(),off["status"].as_str()),(Some("h|laptop~t4"),Some("laptop is off"),Some("needs")));
        assert!(p["machineChips"].as_array().unwrap().iter().any(|c|c["short"]=="laptop" && c["dim"]==true));
    }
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
    #[test] fn a_picked_machine_that_left_the_rows_stays_picked_and_away() {
        let row=json!({"default":{"machine":"","id":"pA1"},"machineChips":[{"name":"desktop","short":"desktop","here":true,"dim":false},{"name":"boat-hub","short":"boat-hub","here":false,"dim":true,"state":"off"}],"origin":""});
        let mut p=json!({"id":"h|pA1","newOn":[{"value":"pA1","label":"New thread on desktop","away":false}]});
        picker_on(&mut p,&row,"desktop","L~pB1");
        assert_eq!((p["newOn"][0]["value"].as_str(),p["newOn"][0]["kind"].as_str(),p["newOn"][0]["on"]==true),(Some("L~pB1"),Some("wait"),true));
        assert_eq!(p["newOn"][0]["label"],"Wait for boat-hub"); assert_eq!(p["newOn"][1]["on"],Value::Null);
        assert_eq!(p["runsOn"],"boat-hub is away");
    }
    /// Link with… lists the other machines' projects with no remote; a linked one offers Unlink; a project with a remote offers none.
    #[test] fn link_with_offers_other_machines_projects_with_no_remote() {
        let c=|here: bool,short: &str| json!({"here":here,"short":short});
        let rows: HashMap<String,Value>=[
            ("p1".to_string(),json!({"key":"desk/p1","origin":"","name":"Notes","machineChips":[c(true,"desk")]})),
            ("L~p2".to_string(),json!({"key":"fw/p2","origin":"","name":"Jots","machineChips":[c(false,"fw")]})),
            ("L~p3".to_string(),json!({"key":"github.com/o/r","origin":"github.com/o/r","name":"R","machineChips":[c(false,"fw")]})),
            ("p4".to_string(),json!({"key":"github.com/o/x","origin":"github.com/o/x","name":"X","machineChips":[c(true,"desk")]})),
        ].into_iter().collect();
        assert_eq!(link_with("p1",&rows),json!([{"label":"Link with Jots on fw","value":"p1|fw/p2"}]));
        assert_eq!(link_with("p4",&rows),json!([]));
        let mut r2=rows.clone(); r2.insert("p1".into(),json!({"key":"fw/p2","origin":"","name":"Notes","machineChips":[c(true,"desk"),c(false,"fw")]})); r2.remove("L~p2");
        assert_eq!(link_with("p1",&r2)[0],json!({"label":"Unlink","value":"p1|"}));
    }
    /// One repository on two machines is one sidebar project: the linked machine's threads sit in this hub's project, each row names its
    /// machine; a linked project of another repository keeps its own row; the Active view names this hub's project for both.
    /// A KiCad file clicked in a message opens inside Backplane: the target moves to its project's thread with the Schematic tab on that file,
    /// and its watch is sent; in the thread on show it stays there; nothing goes to the system's app (`file.open`).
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
        let LinkFile::Open { thread, shown, session, cmds }=link_file_of(&st,&q,"boards/main/main.kicad_pcb") else { panic!("opens") };
        assert_eq!((thread.as_str(),shown.as_str(),session["drafts"]["@view:ta"].as_str()),("ta","ta",Some("board")));
        assert!(sends(&json!({"cmds":cmds})).iter().any(|c|c["m"]=="kicad.watch" && c["p"]["kind"]=="board"));
        // a file the viewer does not draw, in no project: the system's, as a click on a path always did
        assert!(matches!(link_file_of(&st,&q,"/etc/hostname"),LinkFile::Os(p) if p=="/etc/hostname"));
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
        assert!(matches!(link_file_of(&st,&q_rel,"boards/main/main.kicad_pcb"),LinkFile::Note("That link does not open here.")));
        let _=std::fs::remove_dir_all(&d);
    }
    #[test] fn one_repository_on_two_machines_is_one_project() {
        let d=crate::plat::tmp::dir("unify");
        std::fs::create_dir_all(d.join(".git")).unwrap(); std::fs::write(d.join(".git/config"),"[remote \"origin\"]\n\turl = git@github.com:o/r.git\n").unwrap();
        let mut st=State::new(); st.lean=true;
        event(&mut st,json!({"$":"ProjectCreated","id":"p1","title":"backplane-gpui","root":d.to_string_lossy(),"at":1}));
        event(&mut st,json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Mine","at":5}));
        let mut f=State::new(); f.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"L~p9","title":"Backplane","root":"/home/h/Documents/Backplane","at":1}), json!({"$":"ThreadCreated","id":"L~t9","project":"L~p9","title":"Theirs","at":7}),
                  json!({"$":"ThreadCreated","id":"L~t8","project":"L~p9","title":"Older","at":3}),
                  json!({"$":"ProjectCreated","id":"L~q1","title":"Other","root":"/o","at":2}), json!({"$":"ThreadCreated","id":"L~u1","project":"L~q1","title":"Else","at":4})] { event(&mut f,e); }
        let far=vec![("framework".to_string(),&f)];
        let origin=|id: &str| match id { "L~p9"=>"github.com/o/r".to_string(), "L~q1"=>"github.com/o/elsewhere".to_string(), _=>String::new() };
        let map=unified_of(&st,&far,&origin); assert_eq!(map.len(),1); assert_eq!(map["L~p9"],"p1");
        let marks: HashMap<String,Value>=[("framework".to_string(),crate::mirror::mark_of("framework",true))].into_iter().collect();
        let un=Unified{ far:&map, marks:&marks, here:"desk", rows:&HashMap::new() };
        let v=recent_unified(&st,&far,&un,&params()).unwrap(); let ps=v["shown"]["projects"].as_array().unwrap();
        let titles: Vec<(&str,&str)>=ps.iter().map(|p|(p["title"].as_str().unwrap(),p["machine"].as_str().unwrap())).collect();
        assert_eq!(titles,[("backplane-gpui",""),("Other","framework")],"{ps:?}");
        let rows: Vec<(&str,Option<&str>)>=ps[0]["threads"].as_array().unwrap().iter().map(|r|(r["id"].as_str().unwrap(),r["mark"]["short"].as_str())).collect();
        assert_eq!(rows,[("h|L~t9",Some("framework")),("h|t1",None),("h|L~t8",Some("framework"))],"newest first across both machines; this machine's row has no marker");
        assert!(ps[0]["threads"][1].get("mark").is_none() && ps[0]["threads"][1].get("machine").is_none(),"this machine's row is as it was");
        assert_eq!(ps[0]["threads"][0]["mark"],crate::mirror::mark_of("framework",true),"away when that machine did not answer");
        assert_eq!(ps[0]["machines"],json!(["framework"])); assert_eq!(ps[1]["threads"][0]["mark"]["name"],"framework");
        // the project header: the merged one says where else it is, the other machine's says where it is, this machine's own says nothing
        assert_eq!((ps[0]["also"].as_str(),ps[0]["marks"][0]["short"].as_str(),ps[0].get("mark")),(Some("also on framework"),Some("framework"),None));
        assert_eq!((ps[1]["mark"]["label"].as_str(),ps[1].get("also")),(Some("on framework"),None));
        // without the map (a machine that did not say its origins) the two stay apart, as before
        let v=recent_far(&st,&far,&params()).unwrap(); assert_eq!(v["shown"]["projects"].as_array().unwrap().len(),3);
        // the Active view: the linked thread names its machine and this hub's project
        let mut a=params(); a["session"]["drafts"]["@local.view"]=json!("active");
        let v=recent_unified(&st,&far,&un,&a).unwrap(); let act=v["shown"]["active"].as_array().unwrap();
        let t9=act.iter().find(|r|r["id"]=="h|L~t9").unwrap(); assert_eq!((t9["projectId"].as_str(),t9["project"].as_str(),t9["machine"].as_str()),(Some("h|p1"),Some("backplane-gpui"),Some("framework")));
        // the thread header of another machine's thread has its marker with the full name; this machine's has none
        assert_eq!(header_mark(&far,&f,&un),Some(crate::mirror::mark_of("framework",true))); assert_eq!(header_mark(&far,&st,&un),None);
        assert_eq!(t9["mark"]["short"],"framework"); assert!(act.iter().find(|r|r["id"]=="h|t1").unwrap().get("mark").is_none());
        assert_eq!(act.iter().find(|r|r["id"]=="h|L~u1").unwrap()["projectId"],"h|L~q1");
        // one order over machines: the Active rows of both stand by their last move, not this machine's first
        assert_eq!(act.iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>(),["h|L~t9","h|t1","h|L~u1","h|L~t8"]);
        // the switcher: every machine, this one by its name, the linked one (away here)
        let v=recent_unified(&st,&far,&un,&params()).unwrap();
        assert_eq!(v["shown"]["machines"].as_array().unwrap().iter().map(|c|(c["value"].as_str().unwrap(),c["label"].as_str().unwrap(),c["on"]==true,c["away"]==true)).collect::<Vec<_>>(),
            [("","All",true,false),("@here","desk",false,false),("framework","framework",false,true)]);
        assert!(recent_far(&st,&[],&params()).unwrap()["shown"].get("machines").is_none(),"no machine linked: no switcher");
        // New thread on the machine chosen, this one first; the away one says so
        assert_eq!(v["shown"]["projects"][0]["newOn"],json!([{"value":"p1","label":"New thread on desk","away":false},{"value":"L~p9","label":"New thread on framework (away)","away":true}]));
        // this machine only: its project, its own rows
        let pick=|m: &str| { let mut q=params(); q["session"]["drafts"]["@machine"]=json!(m); recent_unified(&st,&far,&un,&q).unwrap() };
        let here=pick("@here"); let hp=here["shown"]["projects"].as_array().unwrap();
        assert_eq!((hp.len(),hp[0]["threads"].as_array().unwrap().iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>()),(1,vec!["h|t1"]));
        assert_eq!(here["shown"]["machines"][1]["on"],true);
        // the linked machine only: the merged rows it has a copy of (the same row as under All, not split off), with its threads only
        let fw=pick("framework"); let fp=fw["shown"]["projects"].as_array().unwrap();
        let mut got=fp.iter().map(|p|(p["title"].as_str().unwrap(),p["machine"].as_str().unwrap())).collect::<Vec<_>>(); got.sort();
        assert_eq!(got,[("Other","framework"),("backplane-gpui","")],"the merged row stays one row");
        let bp=fp.iter().find(|p|p["title"]=="backplane-gpui").unwrap();
        assert_eq!(bp["threads"].as_array().unwrap().iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>(),["h|L~t9","h|L~t8"],"framework's threads only");
        assert_eq!(pick("gone")["shown"]["machines"][0]["on"],true,"a machine no longer linked: every machine again");
        let mut a=params(); a["session"]["drafts"]["@local.view"]=json!("active"); a["session"]["drafts"]["@machine"]=json!("@here");
        assert_eq!(recent_unified(&st,&far,&un,&a).unwrap()["shown"]["active"].as_array().unwrap().iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>(),["h|t1"]);
        // the switcher's press keeps the choice
        let mut q=params(); q["action"]=json!("side-machine"); q["value"]=json!("framework");
        assert_eq!(recent_unified(&st,&far,&un,&q).unwrap()["session"]["drafts"]["@machine"],"framework");
        // a thread's link opens it, by the machine's name too
        let open=|u: &str| { let mut q=params(); q["action"]=json!("link-open"); q["value"]=json!(u); recent_unified(&st,&far,&un,&q).unwrap() };
        assert_eq!(open("backplane://thread/framework~t9")["nextTarget"],json!({"kind":"thread","id":"L~t9"}));
        assert_eq!(open("bpgpui://thread/L~t8")["nextTarget"]["id"],"L~t8"); assert_eq!(open("backplane://thread/desk~t1")["nextTarget"]["id"],"t1");
        // a Settings link opens Settings on that page; a page Settings does not have is not one
        let cad=open("backplane://settings/cad"); assert_eq!(cad["session"]["open"]["settings"],true,"{cad}"); assert_eq!(cad["session"]["drafts"]["@settings.page"],"editors");
        assert_eq!(settings_link("backplane://settings/cad"),Some("editors")); assert_eq!(settings_link("backplane://settings/editors"),Some("editors")); assert_eq!(settings_link("backplane://settings/nope"),None); assert_eq!(settings_link("https://x/settings/cad"),None);
        let none=open("backplane://thread/lab~t1"); assert!(none.get("nextTarget").is_none()); assert!(none["cmds"].as_array().unwrap().iter().any(|c|c["tone"]=="note"&&c["text"]=="That thread is on a machine this hub does not mirror (yet)."),"{none}");
        let _=std::fs::remove_dir_all(&d);
    }
    /// The window opens a thread with view.open (no select action): the card's look (Buy it in the header) is asked for then, once, and again only when the turn moves.
    #[test] fn opening_a_thread_asks_for_its_card_once() {
        let mut st=State::new(); st.lean=true;
        event(&mut st,json!({"$":"ProjectCreated","id":"p1","title":"lamp","root":"/w/lamp","at":1}));
        event(&mut st,json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Lamp board","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
        let looks=|c: &[Value]| c.iter().filter(|c| c["text"].as_str().map_or(false,|t| t.contains("\"m\":\"fab.look\"") && t.contains("\"t1\""))).count();
        let mut session=json!({"sel":"t1","rid":0,"info":{},"drafts":{}}); let mut cmds=vec![];
        crate::session::dispatch::fab_tail(&crate::session::dispatch::StateFacts(&st),"h",&mut session,&mut cmds);
        assert_eq!(looks(&cmds),1,"the open asks for the card: {cmds:?} {session}");
        let mut again=vec![]; crate::session::dispatch::fab_tail(&crate::session::dispatch::StateFacts(&st),"h",&mut session,&mut again);
        assert_eq!(looks(&again),0,"the same place asks nothing more");
        // and the presenter runs it on a thread's view (view.open has no action): whatever it answers, its session has asked
        let mut p=params(); p["target"]=json!({"kind":"thread","id":"t1"}); p["window"]=json!({"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0});
        if let Some(v)=recent(&st,&p) { assert_eq!(looks(v["cmds"].as_array().unwrap()),1,"{}",v["cmds"]); } else { eprintln!("REFUSED (see the not ported line)"); }
    }
    /// #1197: the composer's picker on a linked machine's thread changes it there: model, effort, speed and agent each answer the view (never action.unported)
    /// with one request naming the thread as `<link>~<id>`, which the far router takes; this machine's own thread still gets its own request.
    #[test] fn the_model_picker_changes_a_linked_machines_thread() {
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"p1","title":"Here","root":"/h","at":1}),
                  json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Mine","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})] { event(&mut st,e); }
        let mut f=State::new(); f.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"L~p9","title":"There","root":"/w","at":1}),
                  json!({"$":"ThreadCreated","id":"L~t9","project":"L~p9","title":"Theirs","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3})] { event(&mut f,e); }
        let far=vec![("winbox".to_string(),&f)];
        let sends=|v: &Value| v["cmds"].as_array().into_iter().flatten().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).collect::<Vec<_>>();
        let pick=|th: &str,a: &str,val: &str| { let mut q=params(); q["target"]=json!({"kind":"thread","id":th}); q["session"]["sel"]=json!(th);
            q["window"]=json!({"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0});
            q["page"]=json!({"thread":th,"rows":[]}); q["action"]=json!(a); q["value"]=json!(val); recent_far(&st,&far,&q) };
        for (a,val,m) in [("model","opus","thread.modes"),("effort","high","thread.effort"),("effort","@codex","thread.provider"),("speed","fast","thread.speed"),("provider","codex\u{1f}gpt-6","thread.provider")] {
            let v=pick("L~t9",a,val).unwrap_or_else(||panic!("{a} {val}: no answer"));
            assert!(v.get("refused").is_none() && v["error"].is_null(),"{a} {val}: {v}");
            let reqs: Vec<Value>=sends(&v).into_iter().filter(|r|r["m"]==m).collect();
            assert_eq!(reqs.len(),1,"{a} {val}: {}",v["cmds"]);
            assert_eq!(reqs[0]["p"]["thread"],"L~t9","the far id is kept");
            assert!(crate::net::far::may(m) && crate::net::far::params_link(&reqs[0]["p"])=="L","{m}: the far router sends it to L");
            // this machine's thread: its own request, as before
            let v=pick("t1",a,val).unwrap_or_else(||panic!("local {a} {val}: no answer"));
            let reqs: Vec<Value>=sends(&v).into_iter().filter(|r|r["m"]==m).collect();
            assert_eq!((reqs.len(),reqs[0]["p"]["thread"].as_str()),(1,Some("t1")),"local {a} {val}: {}",v["cmds"]);
            assert_eq!(crate::net::far::params_link(&reqs[0]["p"]),"");
        }
    }
    #[test] fn recent_reads_the_existing_policy_copy_only_after_boot() {
        use crate::state::fam::policy::{Core,Policy};
        let policy=Policy::new(); assert!(policy.with_state(|st|st.seq).is_none());
        let mut core=Core::new(); core.st.apply(&json!({"$":"ProjectCreated","id":"p","title":"P","root":"/p","at":1}));
        policy.finish_boot(core,1,1); assert_eq!(policy.with_state(|st|st.projects.len()),Some(1));
        policy.before_commit(2,vec![json!({"$":"ProjectCreated","id":"p2","title":"P2","root":"/p2","at":2})]);
        assert_eq!(policy.with_state(|st|st.projects.len()),Some(2));
        assert!(policy.commit_failed(2)); assert!(policy.with_state(|st|st.projects.len()).is_none());
    }
    #[test] fn the_mouse_settings_reach_the_picture_in_the_lean_copy() {
        let mut st=State::new(); st.lean=true;
        for (k,v) in [("mouse.2d","legacy"),("mouse.3d","kicad;wheel=pan"),("mouse.invert","on"),("mouse.natural","off"),("mouse.nav","threads")] { event(&mut st,json!({"$":"SettingSet","key":k,"value":v,"at":4})); }
        let v=recent(&st,&params()).unwrap();
        assert_eq!(v["shown"]["mouse"],json!({"2d":"legacy","3d":"kicad;wheel=pan","invert":"on","natural":"off","nav":"threads"}));
    }
    #[test] fn recent_lean_navigation_fields_follow_edits_and_deletions() {
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"p","title":"P","root":"/p","at":1}),
            json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","at":1}),
            json!({"$":"BotSet","id":"b","name":"Cat","thread":"t","look":42,"at":2}),
            json!({"$":"RoomSet","id":"r","name":"Room","members":"b\nother\n","at":3}),
            json!({"$":"RoomSet","id":"dm:a:b","name":"Direct","members":"b\nother","at":3}),
            json!({"$":"SettingSet","key":"ui.theme","value":"light","at":4}),
            json!({"$":"SettingSet","key":"project.icon.p","value":"cpu","at":4}),
            json!({"$":"SettingSet","key":"project.color.p","value":"pink","at":4}),
            json!({"$":"SettingSet","key":"ride.t","value":"not kept","at":4})] { event(&mut st,e); }
        let v=recent(&st,&params()).unwrap(); let s=&v["shown"];
        assert_eq!(s["theme"],"light"); assert_eq!(s["projects"][0]["icon"],"cpu");
        assert_eq!((s["projects"][0]["color"].as_str(),s["projects"][0]["css"].as_str()),(Some("pink"),Some("#e06fb4")));
        assert!(s["projects"][0].get("look").is_none(),"the editor is shut");
        let mut open=params(); open["session"]["drafts"]["@look"]=json!("p");
        let e=&recent(&st,&open).unwrap()["shown"]["projects"][0]["look"];
        assert_eq!(e["colors"].as_array().unwrap().iter().find(|c|c["on"]==true).unwrap()["label"],"pink"); assert_eq!(e["icons"].as_array().unwrap().iter().find(|c|c["on"]==true).unwrap()["value"],"project.icon.p=cpu");
        assert_eq!(s["bots"][0]["id"],"h|b"); assert_eq!(s["bots"][0]["name"],"Cat"); assert_eq!(s["bots"][0]["look"],42); assert_eq!(s["bots"][0]["about"],"");
        assert_eq!(s["rooms"].as_array().unwrap().len(),1); assert_eq!(s["rooms"][0]["members"],2);
        assert!(!st.settings.contains_key("ride.t") && st.entries.is_empty());
        event(&mut st,json!({"$":"BotSet","id":"b","name":"Edited","thread":"","look":8,"persona":"# Edited\nHandles calendar and scheduling. Checks daily.","at":5}));
        assert_eq!(st.bots_nav["b"].thread,"t"); assert_eq!(st.bots_nav["b"].created,2);
        let v_about=recent(&st,&params()).unwrap();
        assert_eq!(v_about["shown"]["bots"][0]["about"],"Handles calendar and scheduling.");
        event(&mut st,json!({"$":"BotDeleted","id":"b","at":6})); event(&mut st,json!({"$":"RoomDeleted","id":"r","at":6}));
        let v=recent(&st,&params()).unwrap(); assert_eq!(v["shown"]["bots"],json!([])); assert_eq!(v["shown"]["rooms"],json!([]));
    }
    /// A bots' exchange (bots/life.rs) is in no sidebar list, here or a linked machine's; it still opens by its id, and Keep is sent only from a page that offers it
    #[test] fn an_ephemeral_room_is_not_listed_but_opens_by_id() {
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"BotSet","id":"b","name":"Cat","thread":"t","look":1,"at":2}),
            json!({"$":"RoomSet","id":"r1","name":"staff","members":"b\nother","at":3}),
            json!({"$":"RoomSet","id":"r2","name":"Google sign-in check","members":"b\nother","ephemeral":true,"at":3}),
            json!({"$":"RoomSet","id":"r3","name":"old check","members":"b\nother","ephemeral":true,"closed":true,"at":3})] { event(&mut st,e); }
        let v=recent(&st,&params()).unwrap();
        let ids: Vec<&str>=v["shown"]["rooms"].as_array().unwrap().iter().map(|r|r["id"].as_str().unwrap()).collect();
        assert_eq!(ids,["h|r1"]);
        let mut p=params(); p["action"]=json!("room"); p["value"]=json!("h|r2");
        assert_eq!(recent(&st,&p).unwrap()["nextTarget"],json!({"kind":"room","id":"r2"}),"reachable by its id");
        // the person keeps it: the room is listed from then on
        event(&mut st,json!({"$":"RoomSet","id":"r2","name":"Google sign-in check","members":"b\nother","ephemeral":false,"closed":false,"at":4}));
        let v=recent(&st,&params()).unwrap(); assert_eq!(v["shown"]["rooms"].as_array().unwrap().len(),2);
        // a later change with no life fields (a join) keeps the closed room hidden
        event(&mut st,json!({"$":"RoomSet","id":"r3","name":"old check","members":"b","at":5}));
        assert!(st.rooms_nav["r3"].ephemeral && st.rooms_nav["r3"].closed);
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
    /// A bot row's and a room row's right-click menu (bot_menu, room_menu): Delete bot, Rename and Delete room, each checked again when it comes back.
    #[test] fn bot_and_room_rows_carry_their_menu_and_its_actions_are_checked() {
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ThreadCreated","id":"t1","project":"","title":"T","at":1}), json!({"$":"BotSet","id":"b1","name":"Scout","thread":"t1","look":1,"at":2}),
                  json!({"$":"RoomSet","id":"r1","name":"Bring-up","members":"b1","at":3})] { event(&mut st,e); }
        let v=recent(&st,&params()).unwrap(); let s=&v["shown"];
        assert_eq!(s["bots"][0]["menu"][0]["action"],"side-bot-delete"); assert_eq!(s["bots"][0]["menu"][0]["confirm"],true);
        assert_eq!(s["bots"][0]["menu"][0]["note"],"This removes Scout's threads, its routines and its home folder.","its armed item says what goes with it");
        let acts: Vec<&str>=s["rooms"][0]["menu"].as_array().unwrap().iter().map(|i|i["action"].as_str().unwrap()).collect(); assert_eq!(acts,["room-rename","room-delete"]);
        let act=|a: &str,val: &str,target: Value| { let mut p=params(); p["action"]=json!(a); p["value"]=json!(val);
            if target["kind"]=="bot" { p["botPage"]=json!({"kind":"bot","id":"b1","name":"Scout","tab":"chat","tabs":[],"subtabs":[],"chat":"t1"}); }
            if target["kind"]=="room" { p["roomPage"]=json!({"kind":"room","id":"r1","name":"Bring-up","posts":[]}); }
            p["target"]=target; recent(&st,&p) };
        let sent=|v: &Value| v["cmds"].as_array().unwrap().iter().filter_map(|c|c["text"].as_str().map(str::to_string)).collect::<Vec<_>>();
        let d=act("side-bot-delete","b1",json!({"kind":"recent","id":""})).unwrap(); assert!(sent(&d).iter().any(|t|t.contains("\"bots.delete\"")&&t.contains("\"b1\"")),"{d}");
        assert!(d.get("nextTarget").is_none(),"another page stays");
        assert_eq!(act("side-bot-delete","b1",json!({"kind":"bot","id":"b1"})).unwrap()["nextTarget"],json!({"kind":"recent","id":""}),"the bot on show goes");
        assert!(act("side-bot-delete","b9",json!({})).is_none() && act("side-bot-delete","L~b1",json!({})).is_none());
        let d=act("room-delete","r1",json!({"kind":"room","id":"r1"})).unwrap(); assert!(sent(&d).iter().any(|t|t.contains("\"bots.room_delete\"")&&t.contains("\"r1\"")),"{d}");
        assert_eq!(d["nextTarget"],json!({"kind":"recent","id":""}));
        assert!(act("room-delete","nope",json!({})).is_none() && act("room-delete","dm:x",json!({})).is_none());
        let r=act("room-rename","r1",json!({"kind":"recent","id":""})).unwrap();
        assert_eq!((r["session"]["drafts"]["@ren.kind"].as_str(),r["session"]["drafts"]["@f.title"].as_str()),(Some("room"),Some("Bring-up")),"{r}");
        let mut p=params(); p["session"]["drafts"]=json!({"@ren":"r1","@ren.kind":"room","@f.title":"Bring-up"});
        assert_eq!(recent(&st,&p).unwrap()["shown"]["renaming"]["title"],"Rename room");
    }
    /// A bot's chat has no Pin, Settle, Archive or Fork in its header and no Snooze or Delete in its menu (keys.rs)
    #[test] fn a_bots_chat_has_no_thread_tools() {
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ThreadCreated","id":"t1","project":"","title":"T","at":1}), json!({"$":"BotSet","id":"b1","name":"Scout","thread":"t1","look":1,"at":2}),
                  json!({"$":"ThreadCreated","id":"t2","project":"","title":"U","at":1})] { event(&mut st,e); }
        let k=super::super::keys::keys(&st,"t1",10,"",None).unwrap(); assert_eq!(k["tools"],json!([]),"{k:?}");
        assert!(k["menu"].as_array().unwrap().iter().all(|i|i["action"]!="row-delete"&&i["action"]!="snooze"));
        let k=super::super::keys::keys(&st,"t2",10,"",None).unwrap(); assert_eq!(k["tools"].as_array().unwrap().len(),3,"a plain thread keeps them (Pin, Settle, Fork; Archive is Settle now)");
    }
    #[test] fn a_linked_machines_bots_rooms_and_uberbot_show_here() {
        let mut here=State::new(); here.lean=true;
        for e in [json!({"$":"ThreadCreated","id":"t1","project":"","title":"T","at":1}), json!({"$":"BotSet","id":"b1","name":"Scout","thread":"t1","look":1,"at":2}),
            json!({"$":"RoomSet","id":"r1","name":"Here","members":"b1","at":2}), json!({"$":"RoomSet","id":"r2","name":"Shared","members":"b1\nbub@boat","at":2})] { event(&mut here,e); }
        let mut boat=State::new(); boat.lean=true;
        for e in [json!({"$":"ThreadCreated","id":"L~tb","project":"","title":"Bub","at":1}), json!({"$":"BotSet","id":"L~bub","name":"Bub","thread":"L~tb","look":7,"at":1}),
            json!({"$":"BotSet","id":"L~cal","name":"Calendar","thread":"","look":3,"at":2}), json!({"$":"UberSet","bot":"L~bub","uid":"u","at":3}),
            json!({"$":"RoomSet","id":"L~r9","name":"Ring","members":"L~bub","at":3}), json!({"$":"RoomSet","id":"L~r2","name":"Shared","members":"L~bub\nscout@desk","at":3})] { event(&mut boat,e); }
        let far=vec![("boat-hub".to_string(),&boat)];
        let marks: HashMap<String,Value>=[("boat-hub".to_string(),crate::mirror::mark_of("boat-hub",false))].into();
        let un=Unified{ far:&HashMap::new(), marks:&marks, here:"", rows:&HashMap::new() };
        let v=recent_unified(&here,&far,&un,&params()).unwrap(); let s=&v["shown"];
        let ids: Vec<&str>=s["bots"].as_array().unwrap().iter().map(|b|b["id"].as_str().unwrap()).collect();
        assert_eq!(ids,["h|L~bub","h|b1","h|L~cal"],"the far uberbot leads, then this hub's bots, then the far ones");
        assert_eq!((s["bots"][0]["uber"].as_bool(),s["bots"][0]["nav"].as_str(),s["bots"][0]["mark"]["short"].as_str()),(Some(true),Some("h|L~tb"),Some("boat-hub")));
        assert!(s["bots"][1]["mark"].is_null() && s["bots"][1]["uber"]==false);
        let rooms: Vec<&str>=s["rooms"].as_array().unwrap().iter().map(|r|r["id"].as_str().unwrap()).collect();
        assert_eq!(rooms,["h|r1","h|r2","h|L~r9"],"a room kept on both machines is listed once, as this hub's");
        assert_eq!(s["rooms"][2]["mark"]["name"],"boat-hub");
        // an uberbot of this hub's own stays the one
        event(&mut here,json!({"$":"UberSet","bot":"b1","uid":"u1","at":4}));
        let v=recent_unified(&here,&far,&un,&params()).unwrap();
        assert_eq!(v["shown"]["bots"].as_array().unwrap().iter().filter(|b|b["uber"]==true).map(|b|b["id"].as_str().unwrap()).collect::<Vec<_>>(),["h|b1"]);
        // the far bot and the far room open as targets here
        let mut p=params(); p["action"]=json!("bot"); p["value"]=json!("h|L~bub");
        assert_eq!(recent_unified(&here,&far,&un,&p).unwrap()["nextTarget"],json!({"kind":"bot","id":"L~bub"}));
        let mut p=params(); p["action"]=json!("room"); p["value"]=json!("h|L~r9");
        assert_eq!(recent_unified(&here,&far,&un,&p).unwrap()["nextTarget"],json!({"kind":"room","id":"L~r9"}));
        let mut p=params(); p["action"]=json!("bot"); p["value"]=json!("h|L~nobody");
        assert!(recent_unified(&here,&far,&un,&p).is_none(),"an unknown far bot is refused");
    }
    /// A lean state from log lines (JSON text).
    fn state(lines: &[&str]) -> State { let mut st=State::new(); st.lean=true; for l in lines { event(&mut st,serde_json::from_str(l).unwrap()); } st }
    fn two_projects() -> State {
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"pa","title":"Alpha board","root":"/a","at":1}), json!({"$":"ProjectCreated","id":"pb","title":"Beta","root":"/b","at":2}),
            json!({"$":"ThreadCreated","id":"ta","project":"pa","title":"A1","at":3}), json!({"$":"ThreadCreated","id":"tb","project":"pb","title":"B1","at":4})] { event(&mut st,e); }
        st
    }
    fn names(v: &Value) -> Vec<String> { v["shown"]["projects"].as_array().unwrap().iter().map(|p|p["title"].as_str().unwrap().to_string()).collect() }
    #[test] fn the_search_keeps_the_projects_whose_name_fuzzy_matches_and_the_one_holding_the_open_thread() {
        let st=two_projects();
        let mut p=params(); p["session"]["drafts"]=json!({"@f.pq":"abd"});
        assert_eq!(names(&recent(&st,&p).unwrap()),["Alpha board"],"a, b, d in order in 'alpha board'");
        p["session"]["drafts"]=json!({"@f.pq":"zzz"}); assert!(names(&recent(&st,&p).unwrap()).is_empty());
        p["session"]["drafts"]=json!({"@f.pq":""}); assert_eq!(names(&recent(&st,&p).unwrap()).len(),2);
        assert!(fuzzy_hit("Alpha board","ALB") && !fuzzy_hit("Beta","ab"));
    }
    #[test] fn the_search_finds_threads_by_title_and_narrows_a_project_to_them() {
        let st=state(&[r#"{"$":"ProjectCreated","id":"pa","title":"Alpha","root":"/a","at":1}"#,r#"{"$":"ProjectCreated","id":"pb","title":"Beta","root":"/b","at":1}"#,
            r#"{"$":"ThreadCreated","id":"ta","project":"pa","title":"Route the rail","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#,
            r#"{"$":"ThreadCreated","id":"tb","project":"pa","title":"Other work","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3}"#,
            r#"{"$":"ThreadCreated","id":"tc","project":"pb","title":"Quiet one","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":4}"#]);
        let titles=|v:&Value| v["shown"]["projects"].as_array().unwrap().iter().flat_map(|p|p["threads"].as_array().unwrap().iter().map(|t|t["title"].as_str().unwrap().to_string()).collect::<Vec<_>>()).collect::<Vec<_>>();
        let mut p=params(); p["session"]["drafts"]=json!({"@f.pq":"route"});
        let v=recent(&st,&p).unwrap(); assert_eq!(names(&v),["Alpha"],"a thread's title finds its project with no thread open"); assert_eq!(titles(&v),["Route the rail"],"and only that thread shows");
        p["session"]["drafts"]=json!({"@f.pq":"alpha"}); assert_eq!(titles(&recent(&st,&p).unwrap()).len(),2,"a project found by its name shows as it is");
        p["session"]["drafts"]=json!({"@f.pq":"nothing like it"}); assert!(names(&recent(&st,&p).unwrap()).is_empty());
        let mut o=params(); o["session"]["drafts"]=json!({"@f.pq":"route"}); o["action"]=json!("proj-go"); assert_eq!(recent(&st,&o).unwrap()["nextTarget"]["id"],"ta","Enter opens the thread found");
    }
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
    #[test] fn a_projects_chevron_folds_it_and_a_rename_says_its_kind() {
        let st=two_projects();
        let mut p=params(); p["action"]=json!("flag"); p["value"]=json!("h|project-closed:pa");
        let v=recent(&st,&p).unwrap(); assert_eq!(v["session"]["open"]["project-closed:pa"],true);
        let closed=|v:&Value,t:&str| v["shown"]["projects"].as_array().unwrap().iter().find(|x|x["title"]==t).unwrap()["closed"].clone();
        assert_eq!(closed(&v,"Alpha board"),true); assert_eq!(closed(&v,"Beta"),false);
        let mut again=params(); again["session"]=v["session"].clone(); again["action"]=json!("flag"); again["value"]=json!("project-closed:pa");
        assert_eq!(recent(&st,&again).unwrap()["session"]["open"]["project-closed:pa"],false,"the same press unfolds it");
        let mut bad=params(); bad["action"]=json!("flag"); bad["value"]=json!("project-closed:nope"); assert!(recent(&st,&bad).is_none(),"no such project");
        let mut r=params(); r["session"]["drafts"]=json!({"@ren":"pb","@ren.kind":"project","@f.title":"Beta"});
        let v=recent(&st,&r).unwrap(); assert_eq!((v["shown"]["renaming"]["kind"].as_str(),v["shown"]["renaming"]["title"].as_str()),(Some("project"),Some("Rename project")));
        r["session"]["drafts"]=json!({"@ren":"ta","@ren.kind":"thread","@f.title":"A1"}); assert_eq!(recent(&st,&r).unwrap()["shown"]["renaming"]["kind"],"thread");
    }
    #[test] fn typing_in_the_search_sets_the_query_and_enter_opens_the_first_projects_top_thread() {
        let st=two_projects();
        let mut p=params(); p["action"]=json!("proj-find-q"); p["value"]=json!("bet");
        let v=recent(&st,&p).unwrap(); assert_eq!(v["session"]["drafts"]["@f.pq"],"bet"); assert_eq!(names(&v),["Beta"]); assert_eq!(v["shown"]["search"]["query"],"bet");
        let mut p=params(); p["session"]["drafts"]=json!({"@f.pq":"bet"}); p["action"]=json!("proj-go");
        let v=recent(&st,&p).unwrap(); assert_eq!(v["nextTarget"]["id"],"tb"); assert_eq!(v["session"]["drafts"]["@f.pq"],"");
        assert!(recent(&st,&params()).unwrap()["shown"].get("search").is_none(),"a session that never used the box says nothing of it");
    }
    #[test] fn old_quiet_projects_fold_under_an_older_row_that_opens_them() {
        let mut st=State::new(); st.lean=true;
        for e in [json!({"$":"ProjectCreated","id":"po","title":"Old one","root":"/o","at":1}), json!({"$":"ProjectCreated","id":"pn","title":"New one","root":"/n","at":8_600_000})] { event(&mut st,e); }
        let mut p=params(); p["now"]=json!(8_700_000_000u64);
        let v=recent(&st,&p).unwrap(); assert_eq!(names(&v),["New one"]); assert_eq!(v["shown"]["olderProjects"],json!({"count":1,"open":false}));
        let mut p2=p.clone(); p2["action"]=json!("side-older"); let v2=recent(&st,&p2).unwrap();
        assert_eq!(v2["session"]["open"]["old-projects"],true);
        let mut p3=p.clone(); p3["session"]["open"]=json!({"old-projects":true}); let v3=recent(&st,&p3).unwrap();
        assert_eq!(names(&v3).len(),2); assert_eq!(v3["shown"]["olderProjects"],json!({"count":1,"open":true}));
    }
    fn active_titles(v: &Value) -> Vec<String> { v["shown"]["active"].as_array().unwrap().iter().map(|r|r["title"].as_str().unwrap().to_string()).collect() }
    #[test] fn the_active_view_lists_live_threads_by_urgency_with_the_settled_folded_and_no_project_rows() {
        let mut st=two_projects();
        for e in [json!({"$":"ThreadCreated","id":"tc","project":"pa","title":"Failing one","at":5}), json!({"$":"TurnChanged","thread":"tc","state":"failed","at":7}),
            json!({"$":"ThreadCreated","id":"td","project":"pb","title":"Pinned old","at":2}), json!({"$":"ThreadCreated","id":"te","project":"pb","title":"Settled one","at":2})] { st.apply(&e); }
        event(&mut st,json!({"$":"SettingSet","key":"sidebar.view","value":"active","at":9}));
        let v=recent(&st,&params()).unwrap();
        assert!(v["shown"]["projects"].as_array().unwrap().is_empty(), "the Active view has no project rows");
        let titles=active_titles(&v); assert!(titles.contains(&"A1".to_string()) && titles.contains(&"B1".to_string()), "{titles:?}");
        assert_eq!(v["shown"]["active"][0]["project"].as_str().is_some(), true, "each row names its project");
        // a thread whose last turn failed (needs the person) leads the idle ones
        assert_eq!(titles[0],"Failing one","{titles:?}");
        // a search keeps the threads whose title or project matches
        let mut p=params(); p["session"]["drafts"]=json!({"@f.pq":"beta"}); assert!(active_titles(&recent(&st,&p).unwrap()).iter().all(|t|t.starts_with('B') || t=="Pinned old" || t=="Settled one"));
        // asked for in this session alone works too (the phones' local view)
        let mut p=params(); p["session"]["drafts"]=json!({"@local.view":"active"}); assert!(recent(&st,&p).is_some());
    }
    #[test] fn a_removed_projects_open_thread_keeps_its_row_until_another_is_chosen() {
        let mut st=two_projects(); event(&mut st,json!({"$":"ProjectRemoved","id":"pa","at":9}));
        assert_eq!(names(&recent(&st,&params()).unwrap()),["Beta"],"nothing open: the removed project is gone");
        let mut p=params(); p["target"]=json!({"kind":"thread","id":"ta"}); p["window"]=json!({"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0});
        if let Some(v)=recent(&st,&p) { assert!(names(&v).contains(&"Alpha board".to_string()),"its thread is open: the row stays"); }
    }
    #[test] fn the_projects_list_is_the_default_and_the_settled_fold_toggles() {
        let st=two_projects(); let v=recent(&st,&params()).unwrap(); assert_eq!(names(&v).len(),2); assert!(v["shown"]["activeSettled"].is_null());
        let mut p=params(); p["session"]["drafts"]=json!({"@local.view":"active"}); p["action"]=json!("side-settled");
        let v=recent(&st,&p).unwrap(); assert_eq!(v["session"]["open"]["active-settled"],true);
    }
    #[test] fn recent_projects_rows_and_page_actions_are_bounded_and_read_only() {
        let mut st=State::new(); st.lean=true;
        for i in 0..12 {
            event(&mut st,json!({"$":"ProjectCreated","id":format!("p{i}"),"title":"P","root":"/p","at":i+1}));
            for j in 0..80 { event(&mut st,json!({"$":"ThreadCreated","id":format!("t{i}-{j}"),"project":format!("p{i}"),"title":"T","at":j+1})); }
        }
        let seq=st.seq; let p=params(); let out=recent(&st,&p).unwrap(); let projects=out["shown"]["projects"].as_array().unwrap();
        assert_eq!(projects.len(),8); assert_eq!(projects.iter().map(|p|p["threads"].as_array().unwrap().len()).sum::<usize>(),48);
        for p in projects { assert_eq!(p["threadsPage"]["total"],80); assert_eq!(p["threadsPage"]["limit"],6); }
        let mut p=p.clone(); p["local"]=out["local"].clone(); p["action"]=json!("native-sidebar-page");
        p["value"]=out["shown"]["sidebarPages"][0]["projects"]["next"]["value"].clone();
        let out=recent(&st,&p).unwrap(); assert_eq!(out["shown"]["sidebarPages"][0]["projects"]["offset"],8);
        assert_eq!(out["shown"]["projects"].as_array().unwrap().len(),4); assert_eq!(out["cmds"],json!([])); assert_eq!(seq,st.seq);
        p["value"]=json!("forged"); assert_eq!(recent(&st,&p).unwrap()["refused"],true);
    }
}

#[cfg(test)]
mod dispatcher_tests {
    use super::*;
    #[test] fn recent_dispatches_selection_without_drawing_or_starting_the_target() {
        let mut st=State::new(); st.lean=true;
        st.apply(&json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","at":1}));
        let p=json!({"target":{"kind":"recent","id":""},"nativeSidebar":1,"hub":"h","action":"select","value":"t",
            "session":{"rid":1,"sel":"","drafts":{},"open":{},"panel":false}});
        let o=recent(&st,&p).unwrap();
        assert_eq!(o["remoteReady"],false); assert_eq!(o["nextTarget"],json!({"kind":"thread","id":"t"}));
        assert_eq!(o["session"]["sel"],"t"); assert!(o.get("shown").is_none()); assert!(o["local"].is_object());
        assert!(o["cmds"].as_array().unwrap().iter().all(|c|!text(c,"text").contains("turn.start")));
    }
}

#[cfg(test)]
mod thread_binding_tests {
    #[test] fn a_bot_chat_gets_the_models_info_like_a_thread() { for k in ["thread","bot"] { assert!(shows_thread(&json!({"target":{"kind":k,"id":"x"}})), "{k}"); } assert!(!shows_thread(&json!({"target":{"kind":"recent"}}))); }
    #[test] fn a_swarm_page_and_the_new_swarm_form_get_the_models_info() {
        assert!(shows_swarm_models(&json!({"target":{"kind":"room","id":"s1"},"roomPage":{"swarm":{}}}))); assert!(!shows_swarm_models(&json!({"target":{"kind":"room","id":"r1"},"roomPage":{}})), "a plain room lists no models");
        assert!(shows_swarm_models(&json!({"target":{"kind":"recent"},"action":"swarm-new"}))); assert!(shows_swarm_models(&json!({"target":{"kind":"recent"},"session":{"drafts":{"@snew":"p1"}}})));
        assert!(!shows_swarm_models(&json!({"target":{"kind":"recent"},"session":{"drafts":{"@snew":""}}})));
    }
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
    /// A rail page pressed with no thread on screen (the home, after setup) answers with a note on how to get one, not a refusal: a refused
    /// action draws the red "Not ready yet. Try again.", and trying again changes nothing.
    #[test] fn a_rail_page_with_no_thread_on_screen_says_how_to_get_one() {
        let (st,p0,_)=fixture(true);
        for kind in ["mech","board"] {
            let mut q=p0.clone(); q["target"]=json!({"kind":"recent","id":""}); q["session"]=json!({"rid":1,"open":{},"drafts":{},"panel":false,"info":{}});
            q["action"]=json!("view"); q["value"]=json!(kind);
            let out=recent(&st,&q).unwrap_or_else(|| panic!("{kind}: refused"));
            let say=out["cmds"].as_array().into_iter().flatten().find(|c| c["type"]=="say").unwrap_or_else(|| panic!("{kind}: no note: {}",out["cmds"]));
            assert_eq!((say["tone"].as_str(),say["key"].as_str()),(Some("note"),Some("empty.thread")),"{say}");
            assert!(say["text"].as_str().unwrap_or("").starts_with("Pick a thread"),"{say}");
        }
    }
    /// A stored layout of several tiles sends its watch set when its thread is SELECTED (the session last drew another thread, or none), once: not on the requests after.
    #[test] fn selecting_a_thread_with_a_stored_layout_sends_its_set_once() {
        use crate::present::layout;
        let (st,p0,_)=fixture(true);
        let tid=p0["target"]["id"].as_str().unwrap().to_string();
        let tile=|id: &str,kind| layout::Tile { id: id.into(), kind, source: String::new(), explicit: false, version: None, unresolved_version: false, overlay: None };
        let l=layout::add(&layout::Layout::single(tile("t1",layout::PageKind::Board)).unwrap(),Some("t1"),layout::Side::Right,tile("t2",layout::PageKind::Schematic),false,None).unwrap();
        let mut drafts=json!({}); drafts[format!("@view:{tid}")]=json!("board"); drafts[format!("@view.layout:{tid}")]=json!(serde_json::to_string(&l).unwrap());
        let req=|session: Value| { let mut q=p0.clone(); q["session"]=session; recent(&st,&q).unwrap() };
        let sets=|o: &Value| o["cmds"].as_array().into_iter().flatten().filter(|c|c["text"].as_str().is_some_and(|x|x.contains("kicad.watch.set"))).count();
        // a first request for the thread, or one after another thread was drawn: the set goes out
        let first=req(json!({"rid":1,"open":{},"drafts":drafts,"panel":false,"info":{}}));
        assert_eq!(sets(&first),1,"selection alone sends the set");
        let mut away=drafts.clone(); away["@view.on"]=json!("another-thread");
        assert_eq!(sets(&req(json!({"rid":1,"open":{},"drafts":away,"panel":false,"info":{}}))),1,"a return from another thread sends it again");
        // the requests that follow, on the same thread, do not
        let again=req(first["session"].clone());
        assert_eq!(sets(&again),0,"no repeat while the thread stays");
        // a thread with no stored layout sends none
        assert_eq!(sets(&req(json!({"rid":1,"open":{},"drafts":{},"panel":false,"info":{}}))),0);
    }
    /// `layout-version` reaches the viewer through the dispatcher (the boundary a client talks to): the tile shows the version and its identity names it; a version
    /// the hub cannot resolve is refused with a localized reason in the answer's commands.
    #[test] fn layout_version_is_an_action_a_client_can_send_and_it_answers_with_the_picture_or_a_localized_refusal() {
        use crate::present::layout;
        let (mut st,p0,_)=fixture(true);
        let tid=p0["target"]["id"].as_str().unwrap().to_string();
        let pid=st.threads[&tid].project.clone();
        let d=crate::plat::tmp::dir("screen-version"); let root=d.to_string_lossy().into_owned();
        for f in ["unit.kicad_pcb","unit.kicad_sch"] { std::fs::write(d.join(f),"(x)").unwrap(); }
        let git=|args: &[&str]| { let o=std::process::Command::new("git").args(["-c","user.name=t","-c","user.email=t@example.com"]).args(args).current_dir(&d).output().unwrap(); assert!(o.status.success(),"git {args:?}"); String::from_utf8_lossy(&o.stdout).trim().to_string() };
        git(&["init","-q"]); git(&["add","."]); git(&["commit","-q","-m","one"]); let c1=git(&["rev-parse","HEAD"]);
        assert!(st.apply(&json!({"$":"ProjectCreated","id":pid,"title":"X","root":root,"at":99})));
        assert_eq!(st.projects[&pid].root,root,"the fixture's project is on the temp folder now");
        let tile=|id: &str,kind,src: &str| layout::Tile { id: id.into(), kind, source: src.into(), explicit: true, version: None, unresolved_version: false, overlay: None };
        let l=layout::add(&layout::Layout::single(tile("t1",layout::PageKind::Board,"unit.kicad_pcb")).unwrap(),Some("t1"),layout::Side::Right,tile("t2",layout::PageKind::Schematic,"unit.kicad_sch"),false,None).unwrap();
        let mut drafts=json!({}); drafts[format!("@view:{tid}")]=json!("board"); drafts[format!("@view.layout:{tid}")]=json!(serde_json::to_string(&l).unwrap());
        let sid=layout::opaque_source_id(&format!("{root}/.git"),&root);
        let run=|value: Value,locale: &str| { let mut q=p0.clone(); q["session"]=json!({"rid":1,"open":{},"drafts":drafts,"panel":false,"info":{}}); q["action"]=json!("layout-version"); q["value"]=json!(value.to_string()); q["locale"]=json!(locale); recent(&st,&q).unwrap_or_else(|| panic!("layout-version is not an action of the dispatcher")) };
        let ver=|source_id: &str| json!({"tile":"t1","version":{"source_id":source_id,"id":c1,"label":"1 commit ago"}});
        let out=run(ver(&sid),"en");
        let stored: layout::Layout=serde_json::from_str(out["session"]["drafts"][format!("@view.layout:{tid}")].as_str().expect("the layout is stored")).unwrap();
        assert_eq!(stored.tile("t1").unwrap().version.as_ref().map(|v| v.label.as_str()),Some("1 commit ago"));
        let viewer=&out["shown"]["thread"]["viewer"];
        assert_eq!(viewer["tiled"],true,"{}",out["shown"]["thread"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(",")).unwrap_or_default());
        assert_eq!(viewer["tiles"]["t1"]["identity"]["scope"],"1 commit ago","the picture names the version");
        // a version the hub cannot resolve: refused, localized, nothing stored
        let bad=run(ver("vsrc-unknown00000000"),"ja");
        let say=bad["cmds"].as_array().into_iter().flatten().find(|c| c["type"]=="say").expect("a refusal is said");
        assert_eq!((say["code"].as_str(),say["text"].as_str()),(Some("unresolvedVersion"),Some("このバージョンはこのプロジェクトの履歴にありません")));
        assert_eq!(serde_json::from_str::<layout::Layout>(bad["session"]["drafts"][format!("@view.layout:{tid}")].as_str().unwrap()).unwrap().tile("t1").unwrap().version,None,"a refused request changes nothing");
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
            let bare=|mut t:Value|{ assert!(t["viewer"].get("tiled").is_none()); t["viewer"].as_object_mut().unwrap().remove("runtime"); assert_eq!(t["viewer"].as_object_mut().unwrap().remove("mode").unwrap()["want"], "viewer"); assert!(t["viewer"].as_object_mut().unwrap().remove("rail").unwrap().is_array()); assert!(t["viewer"].as_object_mut().unwrap().remove("has").unwrap().is_object()); assert!(t["viewer"].as_object_mut().unwrap().remove("layout").unwrap().is_object()); assert!(t["viewer"].as_object_mut().unwrap().remove("tiles").unwrap().is_object()); assert_eq!(t["viewer"].as_object_mut().unwrap().remove("showToken").unwrap(), true); for k in ["allowance","combo","pickerAgents","secretBox","commands","project","subView","planOnce","planMode","review","unanswered","budget","quota","mechView"] { t.as_object_mut().unwrap().remove(k); } t["picker"]=crate::present::keys::as_helper(&t["picker"]); t };
            assert_eq!(bare(out["shown"]["thread"].clone()),expected); assert_eq!(bare(out["overlay"]["j"]["thread"].clone()),expected);
            assert_eq!(out["session"]["sel"],p["target"]["id"]); assert_eq!(out["window"],p["window"]);
            assert_eq!(out["shown"]["nativeSidebar"],1);
            // approved difference from the recording: opening a thread asks for its card (fab.look), as the select action does, so Buy it can show in the window
            let th=p["target"]["id"].as_str().unwrap();
            assert_eq!(out["cmds"],json!([{"type":"send","hub":"h","text":format!("{{\"id\":1,\"m\":\"fab.look\",\"p\":{{\"thread\":\"{th}\"}}}}")}]));
        }
    }
    #[test] fn thread_root_keeps_drafts_and_refuses_missing_indexed_inputs_and_unported_config() {
        let (mut st,p,_)=fixture(true); let id=text(&p["target"],"id").to_string();
        for key in ["page","window"] { let mut q=p.clone(); q.as_object_mut().unwrap().remove(key); assert!(recent(&st,&q).is_none(),"{key}"); }
        let mut q=p.clone(); q["session"]["drafts"][&id]=json!("typing"); assert_eq!(recent(&st,&q).unwrap()["shown"]["thread"]["draft"],"typing");
        let mut q=p.clone(); q["action"]=json!("draft"); q["value"]=json!("typing"); assert_eq!(recent(&st,&q).unwrap()["shown"]["thread"]["draft"],"typing");
        st.apply(&json!({"$":"ThreadRenamed","id":id,"title":"  ","at":1}));
        assert!(recent(&st,&p).is_none(),"a thread with no title refuses (thread.title-empty)");
    }
}

#[cfg(test)]
mod selected_thread_tests {
    use super::*;
    #[test] fn a_selected_project_and_thread_outside_the_first_page_remain_in_source_order() {
        let mut st=State::new(); st.lean=true;
        for i in 0..12 {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{i}"),"title":"P","root":"/tmp/synthetic","at":i+1}));
            for j in 0..100 { st.apply(&json!({"$":"ThreadCreated","id":format!("t{i}-{j}"),"project":format!("p{i}"),"title":"T","provider":"claude","model":"","at":j+1})); }
        }
        let p=json!({"target":{"kind":"thread","id":"t0-0"},"nativeSidebar":1,"nativeKey":"00112233445566778899aabbccddeeff",
            "hub":"h","generation":"g","epoch":"e","viewId":"v","revision":st.seq,"now":1000000,"session":{"drafts":{},"open":{}},
            "window":{"remaining":0},"page":{"thread":"t0-0","rows":[]}});
        let out=recent(&st,&p).unwrap(); let projects=out["shown"]["projects"].as_array().unwrap();
        assert_eq!(out["shown"]["sidebarPages"][0]["projects"]["selectedOutside"],true);
        assert_eq!(projects.len(),9); assert_eq!(projects.last().unwrap()["id"],"h|p0");
        let chosen=projects.last().unwrap(); assert_eq!(chosen["threadsPage"]["selectedOutside"],true);
        assert_eq!(chosen["threads"].as_array().unwrap().last().unwrap()["id"],"h|t0-0");
        assert_eq!(out["shown"]["thread"]["id"],"h|t0-0");
    }
    #[test] fn zero_provider_notice_is_shown_only_when_probed_and_unusable() {
        let mut st=State::new(); st.lean=true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp/synthetic","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","provider":"claude","model":"","at":2}));
        let base=json!({"target":{"kind":"thread","id":"t1"},"nativeSidebar":1,"nativeKey":"00112233445566778899aabbccddeeff",
            "hub":"h","generation":"g","epoch":"e","viewId":"v","revision":st.seq,"now":1000000,"session":{"drafts":{},"open":{}},
            "window":{"remaining":0},"page":{"thread":"t1","rows":[]}});
        assert!(recent(&st,&base).unwrap()["shown"].get("noProvider").is_none(), "unprobed builtin omits noProvider");
        let mut cached_only=base.clone();
        cached_only["hubInfo"]=json!({"models":json!({"probed":true,"about":{"claude":{"cli":""},"codex":{"cli":""}}}).to_string(),"modelsProbedHere":false});
        assert!(recent(&st,&cached_only).unwrap()["shown"].get("noProvider").is_none(), "cached negative probe omits noProvider until current process scans");
        let mut none=base.clone();
        none["hubInfo"]=json!({"models":json!({"probed":true,"about":{"claude":{"cli":""},"codex":{"cli":""}}}).to_string(),"modelsProbedHere":true});
        let np=recent(&st,&none).unwrap()["shown"]["noProvider"].clone();
        assert_eq!(np["reason"],"none_installed");
        assert_eq!(np["url"],"backplane://settings/accounts");
        let mut have=base.clone();
        have["hubInfo"]=json!({"models":json!({"probed":true,"about":{"claude":{"cli":"/usr/bin/claude"},"codex":{"cli":""}}}).to_string()});
        assert!(recent(&st,&have).unwrap()["shown"].get("noProvider").is_none());
        st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":json!({"defaultLogin":{"claude":{"state":"signed-out"}}}).to_string(),"at":3}));
        have["revision"]=json!(st.seq);
        let so=recent(&st,&have).unwrap()["shown"]["noProvider"].clone();
        assert_eq!(so["reason"],"signed_out");
    }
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

    #[test] fn far_thread_picker_uses_owner_models_and_falls_back_when_unknown() {
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Local","root":"/home/user/local","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Local thread","provider":"claude","model":"","at":2}));

        // Linked machine B ("peerB"): has Codex installed, lacks Claude.
        let mut far_b = State::new();
        far_b.lean = true;
        far_b.apply(&json!({"$":"ProjectCreated","id":"peerB~pb","title":"ProjB","root":"/home/user/projb","at":1}));
        far_b.apply(&json!({"$":"ThreadCreated","id":"peerB~tb","project":"peerB~pb","title":"Remote B","provider":"codex","model":"gpt-6.1-sol","at":2}));

        // Linked machine C ("peerC"): older hub / initial sync not completed (no models synced).
        let mut far_c = State::new();
        far_c.lean = true;
        far_c.apply(&json!({"$":"ProjectCreated","id":"peerC~pc","title":"ProjC","root":"/home/user/projc","at":1}));
        far_c.apply(&json!({"$":"ThreadCreated","id":"peerC~tc","project":"peerC~pc","title":"Remote C","provider":"codex","model":"gpt-6.1-sol","at":2}));

        // Local machine A: Claude installed, Codex NOT installed.
        let local_models = json!({
            "probed": true,
            "claude": ["opus", "sonnet"],
            "codex": [],
            "about": {
                "claude": {"cli": "2.1.0", "labels": {"default": "Claude default", "opus": "Opus"}},
                "codex": {"cli": "", "labels": {}},
                "grok": {"cli": "", "labels": {}}
            }
        }).to_string();
        // Owner machine B: Codex installed, Claude NOT installed.
        let peer_b_models = json!({
            "probed": true,
            "claude": [],
            "codex": ["gpt-6.1-sol", "gpt-6-luna"],
            "about": {
                "claude": {"cli": "", "labels": {}},
                "codex": {"cli": "codex-cli 0.170.0", "labels": {"default": "Codex default", "gpt-6.1-sol": "GPT-6.1-Sol"}},
                "grok": {"cli": "", "labels": {}}
            }
        }).to_string();

        let mirrors = crate::mirror::Mirrors::default();
        mirrors.set_models("peerB", &peer_b_models);

        let hub_info = json!({"models": local_models});
        let far_map: HashMap<String, String> = HashMap::new();
        let marks: HashMap<String, Value> = [
            ("box-b".into(), json!({"name": "box-b", "short": "box-b", "away": false})),
            ("box-c".into(), json!({"name": "box-c", "short": "box-c", "away": false})),
        ].into();
        let un = Unified { far: &far_map, marks: &marks, here: "box-a", rows: &HashMap::new() };
        let far_list: Vec<(String, &State)> = vec![("box-b".into(), &far_b), ("box-c".into(), &far_c)];
        let env = ViewEnv { hub_info: Some(&hub_info), mirrors: Some(&mirrors), ..ViewEnv::default() };
        let req = |tid: &str| json!({
            "target": {"kind": "thread", "id": tid},
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "hub": "h", "generation": "g", "epoch": "e", "viewId": "v",
            "revision": st.seq, "now": 1000000,
            "session": {"drafts": {}, "open": {}},
            "window": {"remaining": 0},
            "page": {"thread": tid, "rows": []}
        });
        let prov = |out: &Value, name: &str| -> Value {
            out["shown"]["thread"]["picker"]["providers"]
                .as_array().unwrap()
                .iter().find(|r| r["label"] == name).unwrap().clone()
        };

        // 1. Far thread on peerB: local lacks Codex, owner has Codex (and lacks Claude).
        let out_b = recent_unified_with_merged_env(&st, &far_list, &un, None, &req("peerB~tb"), env).unwrap();
        assert_eq!(prov(&out_b, "codex")["ok"], true, "Codex is installed on owner peerB");
        assert_eq!(prov(&out_b, "codex")["note"], "Codex CLI");
        assert_eq!(prov(&out_b, "claude")["ok"], false, "Claude is NOT installed on owner peerB (even though local has it)");
        assert_eq!(prov(&out_b, "claude")["note"], "not installed");
        let agents_b = &out_b["shown"]["thread"]["pickerAgents"];
        assert_eq!(agents_b["codex"]["ok"], true);
        assert!(agents_b["codex"]["models"].as_array().unwrap().iter().any(|m| m["value"] == "gpt-6.1-sol"));
        assert_eq!(agents_b["claude"]["ok"], false);
        assert_eq!(agents_b["claude"]["models"], json!([]));

        // 2. Local thread on box-a: still uses local models (Claude ok, Codex not installed).
        let out_a = recent_unified_with_merged_env(&st, &far_list, &un, None, &req("t1"), env).unwrap();
        assert_eq!(prov(&out_a, "claude")["ok"], true);
        assert_eq!(prov(&out_a, "codex")["ok"], false);
        assert_eq!(prov(&out_a, "codex")["note"], "not installed");

        // 3. Reverse case: owner peerB has Claude installed and Codex NOT installed, while local box-a has Codex installed and Claude NOT installed.
        let local_only_codex = json!({
            "probed": true, "claude": [], "codex": ["gpt-6.1-sol"],
            "about": {"claude": {"cli": "", "labels": {}}, "codex": {"cli": "codex 1", "labels": {}}}
        }).to_string();
        let peer_b_only_claude = json!({
            "probed": true, "claude": ["opus"], "codex": [],
            "about": {"claude": {"cli": "2.1", "labels": {}}, "codex": {"cli": "", "labels": {}}}
        }).to_string();
        mirrors.set_models("peerB", &peer_b_only_claude);
        let hub_info_rev = json!({"models": local_only_codex});
        let env_rev = ViewEnv { hub_info: Some(&hub_info_rev), mirrors: Some(&mirrors), ..ViewEnv::default() };
        let out_b_rev = recent_unified_with_merged_env(&st, &far_list, &un, None, &req("peerB~tb"), env_rev).unwrap();
        assert_eq!(prov(&out_b_rev, "claude")["ok"], true, "Claude installed on peerB");
        assert_eq!(prov(&out_b_rev, "codex")["ok"], false, "Codex NOT installed on peerB despite local having it");
        assert_eq!(prov(&out_b_rev, "codex")["note"], "not installed");

        // 4. Unknown / older peer (peerC has no synced models): every agent stays selectable, never falsely "not installed".
        let out_c = recent_unified_with_merged_env(&st, &far_list, &un, None, &req("peerC~tc"), env).unwrap();
        for (name, subtitle) in super::super::keys::AGENTS {
            let row = prov(&out_c, name);
            assert_eq!(row["ok"], true, "unknown peer must leave {name} selectable");
            assert_eq!(row["note"], *subtitle, "unknown peer must not label {name} as not installed");
            assert_eq!(out_c["shown"]["thread"]["pickerAgents"][*name]["ok"], true);
            assert_eq!(out_c["shown"]["thread"]["pickerAgents"][*name]["why"], "");
        }

        // 5. Once peerC's models arrive, deferred picker_agents generation ID changes so delta updates the UI.
        let mut req_c_def = req("peerC~tc");
        req_c_def["noOverlay"] = json!(true);
        let env_def = ViewEnv { hub_info: Some(&hub_info), mirrors: Some(&mirrors), defer_snap: true, ..ViewEnv::default() };
        let before = recent_unified_with_merged_env_presented(&st, &far_list, &un, None, &req_c_def, env_def).unwrap();
        let before_id = before.picker_agents.as_ref().unwrap().0;
        mirrors.set_models("peerC", &peer_b_models);
        let after = recent_unified_with_merged_env_presented(&st, &far_list, &un, None, &req_c_def, env_def).unwrap();
        let after_id = after.picker_agents.as_ref().unwrap().0;
        assert_ne!(before_id, after_id, "synced peer models must produce a new picker_agents ID for delta diffing");
        assert_eq!(after.picker_agents.as_ref().unwrap().1["codex"]["ok"], true);
        assert_eq!(after.picker_agents.as_ref().unwrap().1["claude"]["ok"], false);
    }

    #[test] fn present_unified_scale_benchmark_and_correctness_at_7600_threads_87k_settings() {
        let mut st = State::new();
        st.lean = true;
        let now_s: u64 = 1_780_000_000;
        // 76 projects
        for p in 0..76usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 60 + p as u64}));
        }
        // 7,600 threads across 76 projects (100 per project), with realistic mix of completed, running, failed, asks, subthreads, tasks
        for i in 0..7_600usize {
            let p = i % 76;
            let age = if i < 200 { (i as u64) * 300 } else { 86400 * 5 + (i as u64) * 600 };
            let at = now_s.saturating_sub(age);
            let tid = format!("t{i}");
            st.apply(&json!({"$":"ThreadCreated","id":&tid,"project":format!("p{p}"),"title":format!("Thread {i} work item"),"provider":"claude","model":"claude-sonnet-4-6","at":at}));
            if i == 5 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"running","at":now_s - 10}));
            } else if i == 10 {
                st.apply(&json!({"$":"AskOpened","id":"ask-1","thread":&tid,"kind":"approval","tool":"Bash","detail":"run","options":"","at":now_s - 5}));
            } else if i % 2 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"completed","at":at + 5}));
            }
            if i < 40 && i > 0 && i % 4 == 0 {
                let par = format!("t{}", i - 1);
                st.apply(&json!({"$":"SettingSet","key":format!("thread.parent.{tid}"),"value":&par,"at":at}));
            }
        }
        // Link a few tasks and bg rows on the open thread t5 so signal::of_thread exercises the linked path
        st.apply(&json!({"$":"TaskDelegated","task":"tk1","parent":"t5","child":"t6","depth":1,"provider":"claude","model":"","at":now_s - 20}));
        st.apply(&json!({"$":"WorkSet","thread":"t5","kind":"bg","rows":"b1\tworking","at":now_s - 15}));
        // 11 bots & 115 rooms (including 5 live swarms and 10 ended swarms)
        for b in 0..11usize {
            let tid = format!("t{}", 7500 + b);
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":&tid,"look":"a","color":"blue","about":"helper","created":now_s - 1000,"at":now_s - 1000}));
        }
        st.apply(&json!({"$":"SettingSet","key":"uber.bot","value":"b0","at":now_s - 1000}));
        for r in 0..115usize {
            let rid = format!("r{r}");
            st.apply(&json!({"$":"RoomSet","id":&rid,"name":format!("Room {r}"),"members":3,"ephemeral":false,"at":now_s - 500}));
            if r < 15 {
                let state = if r < 5 { "active" } else { "done" };
                let p = format!("p{}", r % 10);
                let mem = format!("t{}", 100 + r);
                st.apply(&json!({"$":"SwarmSet","room":&rid,"project":&p,"state":state,"threads":[&mem],"at":now_s - 300}));
            }
        }
        // ~87,500 settings (tok.*, usage.*, autosettle.*, etc.)
        for k in 0..87_400usize {
            let tid = format!("t{}", k % 7600);
            let key = match k % 11 {
                0 => format!("tok.t.{tid}"),
                1 => format!("tok.tm.{tid}"),
                2 => format!("tok.td.{tid}"),
                3 => format!("tok.tr.{tid}"),
                4 => format!("usage.{tid}"),
                5 => format!("turn.last.{tid}"),
                6 => format!("autosettle.output.{tid}"),
                7 => format!("autosettle.read.{tid}"),
                8 => format!("effort.{tid}"),
                9 => format!("summary.{tid}"),
                _ => format!("misc.k.{k}"),
            };
            st.settings.insert(key, "100/200000".into());
        }
        st.pebble = crate::state::pebble::PebbleIndex::rebuild_from(&st);
        // Far mirror (1 linked machine with 500 threads across 10 projects)
        let mut far_st = State::new();
        far_st.lean = true;
        for p in 0..10usize {
            far_st.apply(&json!({"$":"ProjectCreated","id":format!("L1~p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 30 + p as u64}));
        }
        for i in 0..500usize {
            let p = i % 10;
            let at = now_s - 3600 - (i as u64) * 120;
            far_st.apply(&json!({"$":"ThreadCreated","id":format!("L1~t{i}"),"project":format!("L1~p{p}"),"title":format!("Far thread {i}"),"provider":"claude","model":"","at":at}));
        }
        let far_vec: Vec<(String, &State)> = vec![("desk".into(), &far_st)];
        let m = crate::mirror::Mirrors::default();
        m.set_here("laptop");
        let (j, merged) = join_full_with_merged(&st, &far_vec, &m);
        let marks: HashMap<String, Value> = [("desk".into(), m.mark("desk"))].into();
        let un = Unified { far: &j.far, marks: &marks, here: "laptop", rows: &j.rows };
        let req = json!({
            "target": {"kind": "thread", "id": "t5"},
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "hub": "h",
            "generation": "g",
            "epoch": "e",
            "viewId": "v",
            "revision": st.seq,
            "now": now_s * 1000,
            "session": {"drafts": {}, "open": {}},
            "window": {"remaining": 0},
            "page": {"thread": "t5", "rows": []}
        });
        // Correctness checks
        let out = recent_unified_with_merged(&st, &far_vec, &un, Some(&merged), &req).expect("recent_unified succeeds");
        let jump = out["shown"]["jump"].as_array().expect("jump array");
        assert_eq!(jump.len(), 600, "jump bounded at 600");
        assert_eq!(jump[0]["value"], "h|t10", "approval ask ranks first in jump");
        let sec = out["shown"]["sections"].as_array().expect("sections array");
        assert!(sec.iter().any(|s| s["id"] == "needs"), "needs section present");
        assert!(sec.iter().any(|s| s["id"] == "running"), "running section present");
        assert_eq!(crate::signal::of_thread(&st, "t5"), crate::signal::index(&st).get("t5").copied());
        assert_eq!(crate::present::keys::task_tree(&st, "t5"), vec!["t6".to_string()]);
        // Verify build_and_jump matches separate build + jump identically
        let open_check = HashSet::new();
        let c_check = crate::present::sections::Ctx { hub: "h", now: now_s, query: "", open: &open_check, selected: "t5" };
        let (bj_sec, bj_jump) = crate::present::sections::build_and_jump(&st, &merged, &Value::Null, &c_check);
        assert_eq!(bj_sec, crate::present::sections::build(&st, &merged, &Value::Null, &c_check), "build_and_jump sections matches build");
        assert_eq!(bj_jump, crate::present::sections::jump(&st, &merged, &c_check), "build_and_jump jump matches jump");
        // Verify delta::diff on the real 7600-thread view body with a small live edit
        let mut out_next = out.clone();
        out_next["shown"]["thread"]["title"] = json!("Updated live title");
        let ops = crate::delta::diff(&out, &out_next).expect("delta diff succeeds");
        assert!(!ops.is_empty(), "delta diff detects title change");
        // Warmup + timed 5 iterations
        let mut t_join = std::time::Duration::ZERO;
        let mut t_unified = std::time::Duration::ZERO;
        let mut t_plan = std::time::Duration::ZERO;
        let mut t_sec = std::time::Duration::ZERO;
        let mut t_jump = std::time::Duration::ZERO;
        let mut t_bj = std::time::Duration::ZERO;
        let mut t_keys = std::time::Duration::ZERO;
        let mut t_delta = std::time::Duration::ZERO;
        let open = HashSet::new();
        let opts = sidebar::Opts { hub: "h", now: now_s, selected: "t5", open: &open, older_open: false, query: "" };
        let c = crate::present::sections::Ctx { hub: "h", now: now_s, query: "", open: &open, selected: "t5" };
        let iters = 5u32;
        for _ in 0..iters {
            let t0 = std::time::Instant::now();
            let (jj, mm) = join_full_with_merged(&st, &far_vec, &m);
            t_join += t0.elapsed();
            let uu = Unified { far: &jj.far, marks: &marks, here: "laptop", rows: &jj.rows };
            let t1 = std::time::Instant::now();
            let _ = recent_unified_with_merged(&st, &far_vec, &uu, Some(&mm), &req).unwrap();
            t_unified += t1.elapsed();
            let t2 = std::time::Instant::now();
            let _ = sidebar::plan(&st, &opts);
            let _ = sidebar::plan(&far_st, &opts);
            t_plan += t2.elapsed();
            let t3 = std::time::Instant::now();
            let _ = crate::present::sections::build(&st, &mm, &Value::Null, &c);
            t_sec += t3.elapsed();
            let t4 = std::time::Instant::now();
            let _ = crate::present::sections::jump(&st, &mm, &c);
            t_jump += t4.elapsed();
            let t4b = std::time::Instant::now();
            let _ = crate::present::sections::build_and_jump(&st, &mm, &Value::Null, &c);
            t_bj += t4b.elapsed();
            let t5 = std::time::Instant::now();
            let _ = crate::present::keys::keys(&st, "t5", now_s, "", None);
            t_keys += t5.elapsed();
            let t6 = std::time::Instant::now();
            let _ = crate::delta::diff(&out, &out_next);
            t_delta += t6.elapsed();
        }
        eprintln!(
            "SCALE_BENCH (7600 local + 500 far threads, 76 projects, {} settings, 11 bots, 115 rooms): \
             join={:.2}ms unified={:.2}ms (total={:.2}ms) | sidebar.plan(2x)={:.2}ms sections.build={:.2}ms sections.jump={:.2}ms build_and_jump={:.2}ms keys={:.2}ms delta.diff={:.2}ms",
            st.settings.len(),
            t_join.as_secs_f64() * 1000.0 / iters as f64,
            t_unified.as_secs_f64() * 1000.0 / iters as f64,
            (t_join + t_unified).as_secs_f64() * 1000.0 / iters as f64,
            t_plan.as_secs_f64() * 1000.0 / iters as f64,
            t_sec.as_secs_f64() * 1000.0 / iters as f64,
            t_jump.as_secs_f64() * 1000.0 / iters as f64,
            t_bj.as_secs_f64() * 1000.0 / iters as f64,
            t_keys.as_secs_f64() * 1000.0 / iters as f64,
            t_delta.as_secs_f64() * 1000.0 / iters as f64,
        );
    }

    #[test] fn present_recent_and_unified_optimizations_parity_and_scale_at_7810_threads_92k_settings() {
        let mut st = State::new();
        st.lean = true;
        let now_s: u64 = 1_780_000_000;
        for p in 0..79usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 60 + p as u64}));
        }
        for i in 0..7_810usize {
            let p = i % 79;
            let age = if i < 200 { (i as u64) * 300 } else { 86400 * 5 + (i as u64) * 600 };
            let at = now_s.saturating_sub(age);
            let tid = format!("t{i}");
            st.apply(&json!({"$":"ThreadCreated","id":&tid,"project":format!("p{p}"),"title":format!("Thread {i} work item"),"provider":"claude","model":"claude-sonnet-4-6","at":at}));
            if i == 5 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"running","at":now_s - 10}));
            } else if i == 10 {
                st.apply(&json!({"$":"AskOpened","id":"ask-1","thread":&tid,"kind":"approval","tool":"Bash","detail":"run","options":"","at":now_s - 5}));
            } else if i % 2 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"completed","at":at + 5}));
                if i >= 200 {
                    st.apply(&json!({"$":"ThreadSettled","id":&tid,"manual":true,"at":at + 10}));
                }
            }
            if i < 40 && i > 0 && i % 4 == 0 {
                let par = format!("t{}", i - 1);
                st.apply(&json!({"$":"SettingSet","key":format!("thread.parent.{tid}"),"value":&par,"at":at}));
            }
        }
        for b in 0..12usize {
            let tid = format!("t{}", 7700 + b);
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":&tid,"look":"a","color":"blue","about":"helper","created":now_s - 1000,"at":now_s - 1000}));
        }
        st.apply(&json!({"$":"SettingSet","key":"uber.bot","value":"b0","at":now_s - 1000}));
        for r in 0..125usize {
            let rid = format!("r{r}");
            st.apply(&json!({"$":"RoomSet","id":&rid,"name":format!("Room {r}"),"members":3,"ephemeral":false,"at":now_s - 500}));
            if r < 15 {
                let state = if r < 5 { "active" } else { "done" };
                let p = format!("p{}", r % 10);
                let mem = format!("t{}", 100 + r);
                st.apply(&json!({"$":"SwarmSet","room":&rid,"project":&p,"state":state,"threads":[&mem],"at":now_s - 300}));
            }
        }
        for k in 0..91_959usize {
            let tid = format!("t{}", k % 7810);
            let key = match k / 7810 {
                0 => format!("tok.t.{tid}"), 1 => format!("tok.tm.{tid}"), 2 => format!("tok.td.{tid}"),
                3 => format!("tok.tr.{tid}"), 4 => format!("usage.{tid}"), 5 => format!("turn.last.{tid}"),
                6 => format!("autosettle.output.{tid}"), 7 => format!("autosettle.read.{tid}"),
                8 => format!("effort.{tid}"), 9 => format!("summary.{tid}"), 10 => format!("turn.speed.{tid}"),
                _ => format!("misc.k.{k}"),
            };
            st.settings.insert(key, "100/200000".into());
        }
        st.pebble = crate::state::pebble::PebbleIndex::rebuild_from(&st);
        let mut far_st = State::new();
        far_st.lean = true;
        for p in 0..10usize {
            far_st.apply(&json!({"$":"ProjectCreated","id":format!("L1~p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 30 + p as u64}));
        }
        for i in 0..500usize {
            let p = i % 10;
            let at = now_s - 3600 - (i as u64) * 120;
            far_st.apply(&json!({"$":"ThreadCreated","id":format!("L1~t{i}"),"project":format!("L1~p{p}"),"title":format!("Far thread {i}"),"provider":"claude","model":"","at":at}));
        }
        let far_vec: Vec<(String, &State)> = vec![("desk".into(), &far_st)];
        let m = crate::mirror::Mirrors::default();
        m.set_here("laptop");
        let (j, merged) = join_full_with_merged(&st, &far_vec, &m);
        let marks: HashMap<String, Value> = [("desk".into(), m.mark("desk"))].into();
        let un = Unified { far: &j.far, marks: &marks, here: "laptop", rows: &j.rows };
        let models_raw = crate::settings::models::info();
        let models_val = crate::settings::models::info_value();
        let hub_info = json!({"models": models_raw, "modelsProbedHere": true});
        // Realistic 32-row page payload (simulating a live thread view)
        let page_rows: Vec<Value> = (0..32usize).map(|idx| {
            let role = if idx % 2 == 0 { "user" } else { "assistant" };
            let body = format!("Message {idx} with realistic payload text: {}", "alpha beta gamma delta ".repeat(20));
            json!([idx.to_string(), idx.to_string(), format!("m{idx}"), "t5", "h", "msg", role, "", body, (now_s - 100 + idx as u64).to_string()])
        }).collect();
        let req_with_info = json!({
            "target": {"kind": "thread", "id": "t5"},
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "hub": "h",
            "generation": "g",
            "epoch": "e",
            "viewId": "v",
            "revision": st.seq,
            "now": now_s * 1000,
            "action": "draft",
            "value": "checking live draft performance",
            "hubInfo": hub_info,
            "session": {"drafts": {}, "open": {"p5": true}},
            "window": {"remaining": 12},
            "page": {"thread": "t5", "rows": page_rows}
        });
        let mut req_no_info = req_with_info.clone();
        req_no_info.as_object_mut().unwrap().remove("hubInfo");
        // Parity check: ViewEnv (zero params.clone(), zero models JSON parse) must match baseline identically
        let baseline = recent_unified_with_merged(&st, &far_vec, &un, Some(&merged), &req_with_info).expect("baseline succeeds");
        let env = ViewEnv {
            hub_info: Some(&hub_info),
            models_val: Some(models_val.as_ref()),
            models_probed_here: Some(true),
            import_v014: None,
            ..ViewEnv::default()
        };
        let optimized = recent_unified_with_merged_env(&st, &far_vec, &un, Some(&merged), &req_no_info, env).expect("optimized succeeds");
        assert_eq!(optimized, baseline, "ViewEnv path must match baseline byte-for-byte");
        // Verify open project p5's settled shelf is sorted newest-settled-first (lazy sort parity)
        let p5 = optimized["shown"]["projects"].as_array().unwrap().iter().find(|p| p["id"] == "h|p5").expect("p5 present");
        assert!(p5["settled"].as_array().unwrap().len() > 0, "p5 open settled shelf rendered");
        // Timed benchmark at 7,810 threads / 79 projects / 92k settings / 125 rooms with realistic 32-row page + action=draft
        let iters = 5u32;
        let mut t_join = std::time::Duration::ZERO;
        let mut t_unified = std::time::Duration::ZERO;
        let mut t_plan = std::time::Duration::ZERO;
        let open_set: HashSet<String> = ["p5".into()].into();
        let opts = sidebar::Opts { hub: "h", now: now_s, selected: "t5", open: &open_set, older_open: false, query: "" };
        for _ in 0..iters {
            let t0 = std::time::Instant::now();
            let (jj, mm) = join_full_with_merged(&st, &far_vec, &m);
            t_join += t0.elapsed();
            let uu = Unified { far: &jj.far, marks: &marks, here: "laptop", rows: &jj.rows };
            let t1 = std::time::Instant::now();
            let _ = recent_unified_with_merged_env(&st, &far_vec, &uu, Some(&mm), &req_no_info, env).unwrap();
            t_unified += t1.elapsed();
            let t3 = std::time::Instant::now();
            let _ = sidebar::plan(&st, &opts);
            let _ = sidebar::plan(&far_st, &opts);
            t_plan += t3.elapsed();
        }
        eprintln!(
            "SCALE_BENCH_7810 (7810 local + 500 far threads, 79 projects, {} settings, 12 bots, 125 rooms, 32-row page, action=draft): \
             join={:.2}ms unified={:.2}ms (total={:.2}ms) | sidebar.plan(2x)={:.2}ms",
            st.settings.len(),
            t_join.as_secs_f64() * 1000.0 / iters as f64,
            t_unified.as_secs_f64() * 1000.0 / iters as f64,
            (t_join + t_unified).as_secs_f64() * 1000.0 / iters as f64,
            t_plan.as_secs_f64() * 1000.0 / iters as f64,
        );
    }

    #[test] fn present_cache_parity_and_scale_at_7912_threads_93k_settings() {
        let mut st = State::new();
        st.lean = true;
        let now_s: u64 = 1_780_000_000;
        for p in 0..81usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 60 + p as u64}));
        }
        for i in 0..7_912usize {
            let p = i % 81;
            let age = if i < 200 { (i as u64) * 300 } else { 86400 * 5 + (i as u64) * 600 };
            let at = now_s.saturating_sub(age);
            let tid = format!("t{i}");
            st.apply(&json!({"$":"ThreadCreated","id":&tid,"project":format!("p{p}"),"title":format!("Thread {i} work item"),"provider":"claude","model":"claude-sonnet-4-6","at":at}));
            if i == 5 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"running","at":now_s - 10}));
            } else if i == 10 {
                st.apply(&json!({"$":"AskOpened","id":"ask-1","thread":&tid,"kind":"approval","tool":"Bash","detail":"run","options":"","at":now_s - 5}));
            } else if i % 2 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"completed","at":at + 5}));
                if i >= 200 {
                    st.apply(&json!({"$":"ThreadSettled","id":&tid,"manual":true,"at":at + 10}));
                }
            }
            if i < 40 && i > 0 && i % 4 == 0 {
                let par = format!("t{}", i - 1);
                st.apply(&json!({"$":"SettingSet","key":format!("thread.parent.{tid}"),"value":&par,"at":at}));
            }
        }
        // Attach 8 delegated subthreads to t5 so usage_and_chip exercises task_tree parity
        for c in 6..14usize {
            st.apply(&json!({"$":"SettingSet","key":format!("thread.parent.t{c}"),"value":"t5","at":now_s - 50}));
        }
        for b in 0..11usize {
            let tid = format!("t{}", 7800 + b);
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":&tid,"look":"a","color":"blue","about":"helper","created":now_s - 1000,"at":now_s - 1000}));
        }
        st.apply(&json!({"$":"SettingSet","key":"uber.bot","value":"b0","at":now_s - 1000}));
        for r in 0..129usize {
            let rid = format!("r{r}");
            st.apply(&json!({"$":"RoomSet","id":&rid,"name":format!("Room {r}"),"members":3,"ephemeral":false,"at":now_s - 500}));
            if r < 15 {
                let state = if r < 5 { "active" } else { "done" };
                let p = format!("p{}", r % 10);
                let mem = format!("t{}", 100 + r);
                st.apply(&json!({"$":"SwarmSet","room":&rid,"project":&p,"state":state,"threads":[&mem],"at":now_s - 300}));
            }
        }
        for k in 0..93_440usize {
            let tid = format!("t{}", k % 7912);
            let key = match k / 7912 {
                0 => format!("tok.t.{tid}"), 1 => format!("tok.tm.{tid}"), 2 => format!("tok.td.{tid}"),
                3 => format!("tok.tr.{tid}"), 4 => format!("usage.{tid}"), 5 => format!("turn.last.{tid}"),
                6 => format!("autosettle.output.{tid}"), 7 => format!("autosettle.read.{tid}"),
                8 => format!("effort.{tid}"), 9 => format!("summary.{tid}"), 10 => format!("turn.speed.{tid}"),
                _ => format!("misc.k.{k}"),
            };
            st.settings.insert(key, "100/200000".into());
        }
        st.rebuild_pebble_index();
        assert!(st.settings.len() >= 93_400, "settings scale: {}", st.settings.len());
        // Verify usage_and_chip matches separate usage + tok_chip identically
        assert_eq!(
            crate::present::keys::usage_and_chip(&st, "t5", now_s),
            (crate::present::keys::usage(&st, "t5", now_s), crate::present::keys::tok_chip(&st, "t5")),
            "usage_and_chip parity on thread with subthreads"
        );
        // Verify private_thread / run_hidden fast-path parity
        assert!(!st.run_hidden("t5"));
        assert!(st.run_hidden("run-123"));
        assert!(st.run_hidden("mailcoord-b0-1"));
        assert!(!st.private_thread("t5"));

        let mut far_st = State::new();
        far_st.lean = true;
        for p in 0..10usize {
            far_st.apply(&json!({"$":"ProjectCreated","id":format!("L1~p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 30 + p as u64}));
        }
        for i in 0..500usize {
            let p = i % 10;
            let at = now_s - 3600 - (i as u64) * 120;
            far_st.apply(&json!({"$":"ThreadCreated","id":format!("L1~t{i}"),"project":format!("L1~p{p}"),"title":format!("Far thread {i}"),"provider":"claude","model":"","at":at}));
        }
        let far_vec: Vec<(String, &State)> = vec![("desk".into(), &far_st)];
        let m = crate::mirror::Mirrors::default();
        m.set_here("laptop");
        let reg = crate::net::registry::cached_arc();
        let marks: HashMap<String, Value> = [("desk".into(), m.mark("desk"))].into();
        let models_raw = crate::settings::models::info();
        let models_val = crate::settings::models::info_value();
        let hub_info = json!({"models": models_raw, "modelsProbedHere": true});
        let page_rows: Vec<Value> = (0..32usize).map(|idx| {
            let role = if idx % 2 == 0 { "user" } else { "assistant" };
            let body = format!("Message {idx} with realistic payload text: {}", "alpha beta gamma delta ".repeat(20));
            json!([idx.to_string(), idx.to_string(), format!("m{idx}"), "t5", "h", "msg", role, "", body, (now_s - 100 + idx as u64).to_string()])
        }).collect();
        let mk_req = |seq: u64, ts_s: u64, draft: &str| json!({
            "target": {"kind": "thread", "id": "t5"},
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "hub": "h",
            "generation": "g",
            "epoch": "e",
            "viewId": "v",
            "revision": seq,
            "now": ts_s * 1000,
            "action": "draft",
            "value": draft,
            "session": {"drafts": {}, "open": {"p5": true}},
            "window": {"remaining": 12},
            "page": {"thread": "t5", "rows": page_rows}
        });
        let cache = std::sync::Mutex::new(RecentCache::default());
        let run_cached = |st_ref: &State, far_ref: &[(String, &State)], m_ref: &crate::mirror::Mirrors, req: &Value| -> Value {
            let jk = JoinKey::of(st_ref, far_ref, m_ref, &reg);
            let wk = WorldKey::of(st_ref, far_ref, m_ref, &reg);
            let cached_j = cache.lock().unwrap().join.as_ref().filter(|(k, _, _, _)| *k == jk).map(|(_, j, cm, _)| (Arc::clone(j), Arc::clone(cm)));
            let (j_arc, cm_arc, pre_m) = match cached_j {
                Some((j, cm)) => (j, Some(cm), None),
                None => {
                    let (j, mm) = join_full_with_merged_reg(st_ref, far_ref, m_ref, &reg);
                    let j_arc = Arc::new(j);
                    let cm_arc = Arc::new(super::super::merged::CachedMerged::from_merged(&mm, st_ref, far_ref));
                    cache.lock().unwrap().join = Some((jk, Arc::clone(&j_arc), Arc::clone(&cm_arc), Arc::clone(&reg)));
                    (j_arc, Some(cm_arc), Some(mm))
                }
            };
            let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };
            let env = ViewEnv {
                hub_info: Some(&hub_info),
                models_val: Some(models_val.as_ref()),
                models_probed_here: Some(true),
                import_v014: None,
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg),
                mirrors: Some(m_ref),
                cached_merged: cm_arc.as_deref(),
                ..ViewEnv::default()
            };
            recent_unified_with_merged_env(st_ref, far_ref, &un, pre_m.as_deref(), req, env).unwrap()
        };
        let run_uncached = |st_ref: &State, far_ref: &[(String, &State)], m_ref: &crate::mirror::Mirrors, req: &Value| -> Value {
            let (j, mm) = join_full_with_merged_reg(st_ref, far_ref, m_ref, &reg);
            let un = Unified { far: &j.far, marks: &marks, here: "laptop", rows: &j.rows };
            let env = ViewEnv {
                hub_info: Some(&hub_info),
                models_val: Some(models_val.as_ref()),
                models_probed_here: Some(true),
                import_v014: None,
                ..ViewEnv::default()
            };
            recent_unified_with_merged_env(st_ref, far_ref, &un, Some(&mm), req, env).unwrap()
        };

        // 1. Cold miss populates Tier 1 + 2 + 3 and matches uncached baseline byte-for-byte
        let req0 = mk_req(st.seq, now_s, "hello");
        let base0 = run_uncached(&st, &far_vec, &m, &req0);
        let cold0 = run_cached(&st, &far_vec, &m, &req0);
        assert_eq!(cold0, base0, "cold cached path must match uncached baseline byte-for-byte");

        // 2. Hot Tier 3 hit (same world + same now_s, different draft text) matches uncached baseline byte-for-byte
        let req_hot = mk_req(st.seq, now_s, "hello world typing");
        let base_hot = run_uncached(&st, &far_vec, &m, &req_hot);
        let hit_hot = run_cached(&st, &far_vec, &m, &req_hot);
        assert_eq!(hit_hot, base_hot, "Tier 3 hot sidebar cache hit must match uncached baseline byte-for-byte");

        // 3. Warm Tier 1 + 2 hit (same world, now_s + 5s) matches uncached baseline byte-for-byte
        let req_warm = mk_req(st.seq, now_s + 5, "hello world 5s later");
        let base_warm = run_uncached(&st, &far_vec, &m, &req_warm);
        let hit_warm = run_cached(&st, &far_vec, &m, &req_warm);
        assert_eq!(hit_warm, base_warm, "Tier 1+2 warm cache hit (now+5s) must match uncached baseline byte-for-byte");

        // 4. Mutation invalidates all tiers immediately (zero stale output)
        st.apply(&json!({"$":"ThreadRenamed","id":"t5","title":"Renamed Live Thread","at":now_s + 6}));
        let req_mut = mk_req(st.seq, now_s + 5, "after rename");
        let base_mut = run_uncached(&st, &far_vec, &m, &req_mut);
        let hit_mut = run_cached(&st, &far_vec, &m, &req_mut);
        assert_eq!(hit_mut, base_mut, "post-mutation view must invalidate cache and match uncached baseline");
        assert_eq!(hit_mut["shown"]["thread"]["title"], "Renamed Live Thread");

        // 5. Delta diff + apply roundtrip on full 7912-thread view body
        let ops = crate::delta::diff(&base0, &base_mut).expect("delta diff succeeds");
        assert_eq!(crate::delta::apply(&ops, &base0), base_mut, "fused delta::diff must roundtrip identically");

        // 6. Timed benchmark: Cold vs Warm (Tier 1+2, now+N) vs Hot (Tier 3, same now) + delta.diff
        let iters = 5u32;
        let mut t_cold = std::time::Duration::ZERO;
        let mut t_warm = std::time::Duration::ZERO;
        let mut t_hot = std::time::Duration::ZERO;
        let mut t_delta = std::time::Duration::ZERO;
        for i in 0..iters {
            // Cold: clear cache
            *cache.lock().unwrap() = RecentCache::default();
            let req = mk_req(st.seq, now_s + 10 + i as u64, "cold");
            let t0 = std::time::Instant::now();
            let _ = run_cached(&st, &far_vec, &m, &req);
            t_cold += t0.elapsed();

            // Warm (Tier 1+2 hit: now advances by 3s)
            let req_w = mk_req(st.seq, now_s + 13 + i as u64, "warm");
            let t1 = std::time::Instant::now();
            let _ = run_cached(&st, &far_vec, &m, &req_w);
            t_warm += t1.elapsed();

            // Hot (Tier 3 hit: same now as req_w, new draft)
            let req_h = mk_req(st.seq, now_s + 13 + i as u64, "hot typing");
            let t2 = std::time::Instant::now();
            let _ = run_cached(&st, &far_vec, &m, &req_h);
            t_hot += t2.elapsed();

            let t3 = std::time::Instant::now();
            let _ = crate::delta::diff(&base0, &base_mut);
            t_delta += t3.elapsed();
        }
        eprintln!(
            "SCALE_BENCH_7912 (7912 local + 500 far threads, 81 projects, {} settings, 11 bots, 129 rooms, 32-row page): \
             cold={:.2}ms warm_t12(now+3s)={:.2}ms hot_t3(same_sec)={:.2}ms | delta.diff={:.2}ms",
            st.settings.len(),
            t_cold.as_secs_f64() * 1000.0 / iters as f64,
            t_warm.as_secs_f64() * 1000.0 / iters as f64,
            t_hot.as_secs_f64() * 1000.0 / iters as f64,
            t_delta.as_secs_f64() * 1000.0 / iters as f64,
        );
    }

    #[test] fn present_hotspot_breakdown_8022() {
        let mut st = State::new();
        st.lean = true;
        let now_s: u64 = 1_780_000_000;
        for p in 0..81usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 60 + p as u64}));
        }
        // Include 8022 threads: 7522 across 81 projects + 500 Scratch chats
        for i in 0..8_022usize {
            let proj = if i >= 7_522 { crate::sidebar::SCRATCH.to_string() } else { format!("p{}", i % 81) };
            let age = if i < 250 { (i as u64) * 300 } else { 86400 * 5 + (i as u64) * 600 };
            let at = now_s.saturating_sub(age);
            let tid = format!("t{i}");
            st.apply(&json!({"$":"ThreadCreated","id":&tid,"project":&proj,"title":format!("Thread {i} realistic work item title"),"provider":"claude","model":"claude-sonnet-4-6","at":at}));
            if i == 5 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"running","at":now_s - 10}));
            } else if i == 10 {
                st.apply(&json!({"$":"AskOpened","id":"ask-1","thread":&tid,"kind":"approval","tool":"Bash","detail":"run","options":"","at":now_s - 5}));
            } else if i % 2 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"completed","at":at + 5}));
                if i >= 250 {
                    st.apply(&json!({"$":"ThreadSettled","id":&tid,"manual":true,"at":at + 10}));
                }
            }
        }
        for c in 6..26usize {
            st.apply(&json!({"$":"SettingSet","key":format!("thread.parent.t{c}"),"value":"t5","at":now_s - 50}));
        }
        for b in 0..11usize {
            let tid = format!("t{}", 7400 + b);
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":&tid,"look":"a","color":"blue","about":"helper","created":now_s - 1000,"at":now_s - 1000}));
        }
        st.apply(&json!({"$":"SettingSet","key":"uber.bot","value":"b0","at":now_s - 1000}));
        for r in 0..129usize {
            let rid = format!("r{r}");
            st.apply(&json!({"$":"RoomSet","id":&rid,"name":format!("Room {r}"),"members":3,"ephemeral":false,"at":now_s - 500}));
            if r < 15 {
                let state = if r < 5 { "active" } else { "done" };
                let p = format!("p{}", r % 10);
                let mem = format!("t{}", 100 + r);
                st.apply(&json!({"$":"SwarmSet","room":&rid,"project":&p,"state":state,"threads":[&mem],"at":now_s - 300}));
            }
        }
        for k in 0..95_426usize {
            let tid = format!("t{}", k % 8022);
            let key = match k / 8022 {
                0 => format!("tok.t.{tid}"), 1 => format!("tok.tm.{tid}"), 2 => format!("tok.td.{tid}"),
                3 => format!("tok.tr.{tid}"), 4 => format!("usage.{tid}"), 5 => format!("turn.last.{tid}"),
                6 => format!("autosettle.output.{tid}"), 7 => format!("autosettle.read.{tid}"),
                8 => format!("effort.{tid}"), 9 => format!("summary.{tid}"), 10 => format!("turn.speed.{tid}"),
                _ => format!("misc.k.{k}"),
            };
            st.settings.insert(key, "100/200000".into());
        }
        st.rebuild_pebble_index();

        let mut far_st = State::new();
        far_st.lean = true;
        for p in 0..15usize {
            far_st.apply(&json!({"$":"ProjectCreated","id":format!("L1~p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 30 + p as u64}));
        }
        for i in 0..800usize {
            let p = i % 15;
            let at = now_s - 3600 - (i as u64) * 120;
            far_st.apply(&json!({"$":"ThreadCreated","id":format!("L1~t{i}"),"project":format!("L1~p{p}"),"title":format!("Far thread {i}"),"provider":"claude","model":"","at":at}));
        }
        let far_vec: Vec<(String, &State)> = vec![("desk".into(), &far_st)];
        let m = crate::mirror::Mirrors::default();
        m.set_here("laptop");
        let reg = crate::net::registry::cached_arc();
        let marks: HashMap<String, Value> = [("desk".into(), m.mark("desk"))].into();
        let models_raw = crate::settings::models::info();
        let models_val = crate::settings::models::info_value();
        let hub_info = json!({"models": models_raw, "modelsProbedHere": true});
        let page_rows: Vec<Value> = (0..32usize).map(|idx| {
            let role = if idx % 2 == 0 { "user" } else { "assistant" };
            let body = format!("Message {idx} with realistic payload text: {}", "alpha beta gamma delta ".repeat(20));
            json!([idx.to_string(), idx.to_string(), format!("m{idx}"), "t5", "h", "msg", role, "", body, (now_s - 100 + idx as u64).to_string()])
        }).collect();
        let mut open_map = serde_json::Map::new();
        for p in 0..15usize { open_map.insert(format!("p{p}"), json!(true)); }
        let req = json!({
            "target": {"kind": "thread", "id": "t5"},
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "hub": "h",
            "generation": "g",
            "epoch": "e",
            "viewId": "v",
            "revision": st.seq,
            "now": now_s * 1000,
            "action": "",
            "value": "",
            "session": {"drafts": {"@view.mem:t5": "1", "@view.on": "t5"}, "open": Value::Object(open_map)},
            "window": {"remaining": 12},
            "page": {"thread": "t5", "rows": page_rows}
        });

        let cache = std::sync::Mutex::new(RecentCache::default());
        let jk = JoinKey::of(&st, &far_vec, &m, &reg);
        let wk = WorldKey::of(&st, &far_vec, &m, &reg);

        // 1. Cold: join_full_with_merged_reg
        let t0 = std::time::Instant::now();
        let (j, mm) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let d_join = t0.elapsed();
        let j_arc = Arc::new(j);
        let cm_arc = Arc::new(super::super::merged::CachedMerged::from_merged(&mm, &st, &far_vec));
        cache.lock().unwrap().join = Some((jk, Arc::clone(&j_arc), Arc::clone(&cm_arc), Arc::clone(&reg)));
        let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };
        let env = ViewEnv {
            hub_info: Some(&hub_info),
            models_val: Some(models_val.as_ref()),
            models_probed_here: Some(true),
            import_v014: None,
            cache: Some(&cache),
            world_key: Some(&wk),
            reg_keep: Some(&reg),
            mirrors: Some(&m),
            cached_merged: Some(cm_arc.as_ref()),
            ..ViewEnv::default()
        };

        // 2. Cold unified (populates Tier 2 + Tier 3)
        let t0 = std::time::Instant::now();
        let out_cold = recent_unified_with_merged_env(&st, &far_vec, &un, Some(&mm), &req, env).unwrap();
        let d_cold = t0.elapsed();

        // Inspect sizes of shown fields
        let shown = &out_cold["shown"];
        let sz = |k: &str| serde_json::to_string(&shown[k]).map(|s| s.len()).unwrap_or(0);
        eprintln!(
            "SHOWN_BYTES total={} | projects={} sections={} jump={} rooms={} bots={} convHist={} legacy={} thread={} settingsPages={}",
            serde_json::to_string(shown).unwrap().len(),
            sz("projects"), sz("sections"), sz("jump"), sz("rooms"), sz("bots"),
            sz("conversationHistory"), sz("legacy"), sz("thread"), sz("settingsPages"),
        );

        // 2b. Verify byte-for-byte parity across SidebarSnap valid_until window and boundary
        let run_uncached_at = |ts_s: u64| -> Value {
            let mut r = req.clone();
            r["now"] = json!(ts_s * 1000);
            let env_u = ViewEnv {
                hub_info: Some(&hub_info),
                models_val: Some(models_val.as_ref()),
                models_probed_here: Some(true),
                import_v014: None,
                ..ViewEnv::default()
            };
            recent_unified_with_merged_env(&st, &far_vec, &un, Some(&mm), &r, env_u).unwrap()
        };
        let valid_until_seen = cache.lock().unwrap().sidebar.last().unwrap().valid_until;
        assert!(valid_until_seen > now_s + 1, "SidebarSnap valid_until should span multiple seconds: now={now_s} valid_until={valid_until_seen}");
        for dt in [1u64, 10, valid_until_seen - now_s - 1, valid_until_seen - now_s, valid_until_seen - now_s + 5] {
            let mut r = req.clone();
            r["now"] = json!((now_s + dt) * 1000);
            let got = recent_unified_with_merged_env(&st, &far_vec, &un, None, &r, env).unwrap();
            let want = run_uncached_at(now_s + dt);
            assert_eq!(got, want, "SidebarSnap parity failed at now+{dt}s (valid_until=now+{}s)", valid_until_seen - now_s);
        }
        // Restore hot snap at now_s for the timed loop
        let _ = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req, env).unwrap();

        // 3. Measure individual phases over 20 iters
        let iters = 20u32;
        let mut d_hot = std::time::Duration::ZERO;
        let mut d_warm = std::time::Duration::ZERO;
        let mut d_timeline = std::time::Duration::ZERO;
        let mut d_snap_clone = std::time::Duration::ZERO;
        let mut d_usage = std::time::Duration::ZERO;
        let mut d_merged = std::time::Duration::ZERO;
        let mut d_delta_eq = std::time::Duration::ZERO;
        let mut d_delta_skip = std::time::Duration::ZERO;
        let mut d_count_limit = std::time::Duration::ZERO;
        let mut d_prov_notice = std::time::Duration::ZERO;
        let mut d_onboard = std::time::Duration::ZERO;
        let mut d_palette = std::time::Duration::ZERO;
        let mut d_drop_out = std::time::Duration::ZERO;
        const SNAP_KEYS: &[&str] = &[
            "projects", "sidebarPages", "rooms", "bots", "machines", "sections", "sideTabs",
            "jump", "groupsTo", "active", "activeSettled", "legacy", "conversationHistory", "olderProjects",
        ];

        let mut req_w = req.clone();
        for i in 0..iters {
            // Hot Tier 3 hit
            let t = std::time::Instant::now();
            let out_h = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req, env).unwrap();
            d_hot += t.elapsed();

            let t = std::time::Instant::now();
            let _ = crate::settings::provider_notice::from_screen_value(models_val.as_ref(), Some(true), setting(&st, "accounts.inventory"));
            d_prov_notice += t.elapsed();

            let t = std::time::Instant::now();
            let _ = super::super::onboard::view(&st, &req["session"], &hub_info, &super::super::onboard::Client::of(&req), "");
            let _ = super::super::onboard::resume(&st, &req["session"]);
            d_onboard += t.elapsed();

            let t = std::time::Instant::now();
            let _ = palette_pages_cached();
            d_palette += t.elapsed();

            // Timeline alone
            let t = std::time::Instant::now();
            let _ = super::super::thread::thread_object_checked_with_session_and_info(&st, "h", "t5", &req, &req["session"], &hub_info, "").unwrap();
            d_timeline += t.elapsed();

            // SidebarSnap clone alone
            let t = std::time::Instant::now();
            let cloned_snap = {
                let s = Arc::clone(cache.lock().unwrap().sidebar.last().unwrap());
                s.fields.fields.clone()
            };
            d_snap_clone += t.elapsed();
            let t = std::time::Instant::now();
            drop(cloned_snap);
            d_drop_out += t.elapsed();

            // usage_and_chip alone
            let t = std::time::Instant::now();
            let _ = super::super::keys::usage_and_chip(&st, "t5", now_s);
            d_usage += t.elapsed();

            // merged_list_with_reg alone
            let t = std::time::Instant::now();
            let _ = merged_list_with_reg(&st, &far_vec, &m, &reg);
            d_merged += t.elapsed();

            // delta::diff on identical body
            let t = std::time::Instant::now();
            let ops_full = crate::delta::diff(&out_cold, &out_h);
            d_delta_eq += t.elapsed();

            // delta::diff_skip_shown on identical body with snap_id match
            let t = std::time::Instant::now();
            let ops_skip = crate::delta::diff_skip_shown(&out_cold, &out_h, SNAP_KEYS);
            d_delta_skip += t.elapsed();
            assert_eq!(ops_full, ops_skip);

            // CountLimit serialization of out_h (as in full reply)
            let t = std::time::Instant::now();
            let mut n = 0usize;
            struct C<'a>(&'a mut usize);
            impl std::io::Write for C<'_> {
                fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { *self.0 += b.len(); Ok(b.len()) }
                fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
            }
            let _ = serde_json::to_writer(C(&mut n), &out_h);
            d_count_limit += t.elapsed();

            // Warm Tier 1+2 hit (now + 1s each iter, so SidebarSnap misses)
            req_w["now"] = json!((now_s + 1 + i as u64) * 1000);
            let t = std::time::Instant::now();
            let _ = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_w, env).unwrap();
            d_warm += t.elapsed();
            // Restore hot snap for next iter
            let _ = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req, env).unwrap();
        }
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "BREAKDOWN_8022: join={:.2}ms cold_unified={:.2}ms | warm_t12(now+1s)={:.2}ms hot_t3(same_sec)={:.2}ms | \
             timeline={:.2}ms snap_clone={:.2}ms snap_drop={:.2}ms usage={:.2}ms merged_list={:.2}ms | \
             prov={:.2}ms onboard={:.2}ms palette={:.2}ms | delta_eq={:.2}ms delta_skip={:.2}ms count_limit={:.2}ms",
            d_join.as_secs_f64() * 1000.0,
            d_cold.as_secs_f64() * 1000.0,
            ms(d_warm), ms(d_hot),
            ms(d_timeline), ms(d_snap_clone), ms(d_drop_out), ms(d_usage), ms(d_merged),
            ms(d_prov_notice), ms(d_onboard), ms(d_palette),
            ms(d_delta_eq), ms(d_delta_skip), ms(d_count_limit),
        );
    }

    #[test] fn view_update_realistic_bench() {
        let mut st = State::new();
        st.lean = true;
        let now_s: u64 = 1_780_000_000;
        let repo_root = std::env::current_dir().unwrap().to_string_lossy().to_string();
        for p in 0..82usize {
            let root = if p == 0 { repo_root.clone() } else { format!("/home/user/proj-{p}") };
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":root,"at":now_s - 86400 * 60 + p as u64}));
        }
        for i in 0..8_168usize {
            let proj = if i >= 7_668 { crate::sidebar::SCRATCH.to_string() } else { format!("p{}", i % 82) };
            let age = if i < 250 { (i as u64) * 300 } else { 86400 * 5 + (i as u64) * 600 };
            let at = now_s.saturating_sub(age);
            let tid = format!("t{i}");
            st.apply(&json!({"$":"ThreadCreated","id":&tid,"project":&proj,"title":format!("Thread {i} realistic work item title"),"provider":"claude","model":"claude-opus-4-6","at":at}));
            if i == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"running","at":now_s - 10}));
            } else if i % 2 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"completed","at":at + 5}));
                if i >= 250 {
                    st.apply(&json!({"$":"ThreadSettled","id":&tid,"manual":true,"at":at + 10}));
                }
            }
        }
        for b in 0..11usize {
            let tid = format!("t{}", 7500 + b);
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":&tid,"look":"a","color":"blue","about":"helper","created":now_s - 1000,"at":now_s - 1000}));
        }
        st.apply(&json!({"$":"SettingSet","key":"uber.bot","value":"b0","at":now_s - 1000}));
        // Realistic accounts.inventory with 5 profiles + catalogs
        let mut profiles = Vec::new();
        for pi in 0..5usize {
            let cat: Vec<Value> = (0..25usize).map(|mi| json!({
                "id": format!("claude-model-{pi}-{mi}"),
                "label": format!("Claude Model {pi}.{mi}"),
                "efforts": ["low", "medium", "high", "max"]
            })).collect();
            profiles.push(json!({
                "id": format!("prof-{pi}"),
                "provider": "claude",
                "label": format!("acct{pi}@example.com"),
                "state": "connected",
                "identity": {"email": format!("acct{pi}@example.com")},
                "catalog": cat,
                "allowance": {
                    "windows": [
                        {"scope": "five_hour", "used_percent": 22.0, "resets_at": (now_s + 3600) as f64},
                        {"scope": "seven_day", "used_percent": 41.0, "resets_at": (now_s + 86400 * 4) as f64}
                    ]
                }
            }));
        }
        st.settings.insert("accounts.inventory".into(), json!({"profiles": profiles}).to_string());
        st.settings.insert("account.thread.t0.claude".into(), json!({"id": "prof-0"}).to_string());
        st.rebuild_pebble_index();

        // Realistic probed models catalog (~320 models across 8 providers)
        let mut models_obj = serde_json::Map::new();
        models_obj.insert("probed".into(), json!(true));
        let mut about_obj = serde_json::Map::new();
        for &(prov, count) in &[("claude", 24usize), ("codex", 24), ("grok", 18), ("muse", 20), ("antigravity", 24), ("opencode", 80), ("pi", 65), ("omp", 65)] {
            let mut list = Vec::with_capacity(count);
            let mut labels = serde_json::Map::new();
            let mut efforts = serde_json::Map::new();
            labels.insert("default".into(), json!(format!("{prov} default")));
            efforts.insert("default".into(), json!(["low", "medium", "high"]));
            for mi in 0..count {
                let id = format!("{prov}-model-{mi:03}");
                list.push(json!(id));
                labels.insert(id.clone(), json!(format!("{prov} Model {mi} (fast context)")));
                efforts.insert(id, json!(["low", "medium", "high", "xhigh"]));
            }
            models_obj.insert(prov.into(), Value::Array(list));
            about_obj.insert(prov.into(), json!({"cli": format!("/usr/bin/{prov}"), "labels": labels, "efforts": efforts}));
        }
        models_obj.insert("about".into(), Value::Object(about_obj));
        let models_raw = Value::Object(models_obj).to_string();
        let hub_info = json!({"models": models_raw, "modelsProbedHere": true});

        // Realistic 32-row page with markdown, code blocks, #123 issue refs, file links, @ref sigils
        let page_rows: Vec<Value> = (0..32usize).map(|idx| {
            let role = if idx % 2 == 0 { "user" } else { "assistant" };
            let body = if role == "user" {
                format!("Check `Cargo.toml` and `src/main.rs` for issue #{idx} with @Bot0 and >t1: {}", "realistic prompt details ".repeat(10))
            } else {
                format!(
                    "### Findings for step {idx}\n\nUpdated `Cargo.toml`, `src/main.rs`, and `src/session/mod.rs` (see #{idx}).\n\n```rust\nfn step_{idx}() -> usize {{ {idx} * 42 }}\n```\n\n- Verified `src/present/screen.rs` and `src/present/thread.rs`\n- Also checked `nonexistent_file_{idx}.rs` and `board_{idx}.kicad_pcb`\n{}",
                    "Detailed explanation of the change and verification results. ".repeat(6)
                )
            };
            json!([idx.to_string(), idx.to_string(), format!("m{idx}"), "t0", "h", "msg", role, "", body, (now_s - 100 + idx as u64).to_string()])
        }).collect();

        let req = json!({
            "target": {"kind": "thread", "id": "t0"},
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "viewDelta": {"version": 1, "token": "1"},
            "hub": "h",
            "generation": "g",
            "epoch": "e",
            "viewId": "v",
            "revision": st.seq,
            "now": now_s * 1000,
            "action": "",
            "value": "",
            "session": {"drafts": {"@view.mem:t0": "1", "@view.on": "t0"}, "open": {}},
            "window": {"remaining": 12},
            "page": {"thread": "t0", "rows": page_rows}
        });

        let m = crate::mirror::Mirrors::default();
        m.set_here("laptop");
        let reg = crate::net::registry::cached_arc();
        let marks: HashMap<String, Value> = HashMap::new();
        let far_vec: Vec<(String, &State)> = vec![];
        let (j, mm) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let j_arc = Arc::new(j);
        let cm_arc = Arc::new(super::super::merged::CachedMerged::from_merged(&mm, &st, &far_vec));
        let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };
        let cache = std::sync::Mutex::new(RecentCache::default());
        let jk = JoinKey::of(&st, &far_vec, &m, &reg);
        let wk = WorldKey::of(&st, &far_vec, &m, &reg);
        cache.lock().unwrap().join = Some((jk, Arc::clone(&j_arc), Arc::clone(&cm_arc), Arc::clone(&reg)));
        let env = ViewEnv {
            hub_info: Some(&hub_info),
            models_probed_here: Some(true),
            cache: Some(&cache),
            world_key: Some(&wk),
            reg_keep: Some(&reg),
            mirrors: Some(&m),
            cached_merged: Some(cm_arc.as_ref()),
            emit_cache_tags: true,
            defer_snap: true,
            ..ViewEnv::default()
        };

        // Warm caches once
        let first = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();
        let body1 = json!({"shown": first.value["shown"], "session": first.value["session"], "window": {"remaining": 12}});

        let iters = 20usize;
        let (mut d_keys, mut d_timeline, mut d_unified, mut d_diff, mut d_drop) = (
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
        );
        for _ in 0..iters {
            let t = std::time::Instant::now();
            let _ = super::super::keys::keys(&st, "t0", now_s, "", hub_info["models"].as_str()).unwrap();
            d_keys += t.elapsed();

            let t = std::time::Instant::now();
            let _ = super::super::thread::thread_object_checked_with_session_and_info(&st, "h", "t0", &req, &req["session"], &hub_info, "").unwrap();
            d_timeline += t.elapsed();

            let t = std::time::Instant::now();
            let pr = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();
            d_unified += t.elapsed();

            let body2 = json!({"shown": pr.value["shown"], "session": pr.value["session"], "window": {"remaining": 12}});
            let t = std::time::Instant::now();
            let ctx = crate::delta::SnapDiffCtx {
                old_snap: first.snap.as_deref(),
                new_snap: pr.snap.as_deref(),
                old_bots_in_body: first.snap_bots_in_body,
                new_bots_in_body: pr.snap_bots_in_body,
                skip_inv: true,
                old_picker_agents: first.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_picker_agents: pr.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_thread_entries: first.thread_entries.as_ref(),
                new_thread_entries: pr.thread_entries.as_ref(),
                old_viewer_mech: first.viewer_mech.as_ref(),
                new_viewer_mech: pr.viewer_mech.as_ref(),
                old_project_page: first.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_project_page: pr.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_window: None, new_window: None,
            };
            let ops = crate::delta::diff_with_snaps(&body1, &body2, &ctx).unwrap();
            d_diff += t.elapsed();
            assert!(ops.is_empty());

            let t = std::time::Instant::now();
            drop(body2);
            d_drop += t.elapsed();
        }
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "REALISTIC_BENCH: keys={:.2}ms timeline={:.2}ms unified_hot={:.2}ms delta_diff={:.2}ms body_drop={:.2}ms | total_per_update={:.2}ms",
            ms(d_keys), ms(d_timeline), ms(d_unified), ms(d_diff), ms(d_drop),
            ms(d_unified) + ms(d_diff) + ms(d_drop),
        );
    }

    #[test]
    fn opening_settings_or_web_link_includes_hub_info_and_web_status_on_first_frame() {
        // Opening Settings from a closed state or jumping to devices/web/machines must load hub_info.
        assert_eq!(settings_view_flags(&json!({"session":{"open":{},"drafts":{}},"action":"flag","value":"settings"})), (true, false));
        assert_eq!(settings_view_flags(&json!({"session":{"open":{},"drafts":{}},"action":"settings-page","value":"devices"})), (true, true));
        assert_eq!(settings_view_flags(&json!({"session":{"open":{},"drafts":{}},"action":"settings-page","value":"web"})), (true, true));
        assert_eq!(settings_view_flags(&json!({"session":{"open":{},"drafts":{}},"action":"link-open","value":"backplane://settings/web"})), (true, true));
        assert_eq!(settings_view_flags(&json!({"session":{"open":{"settings":true},"drafts":{"@settings.page":"machines"}},"action":"","value":""})), (true, true));
        assert_eq!(settings_view_flags(&json!({"session":{"open":{},"drafts":{}},"action":"","value":""})), (false, false));

        // link-open backplane://settings/web must preserve ViewEnv::hub_info so web.status reaches Settings rows.
        let mut st = State::default();
        st.apply(&json!({"$":"SettingSet","key":"web.enabled","value":"1","at":1}));
        let ws = json!({
            "canEnable": true,
            "reason": "Private HTTPS forwarding could not be verified. Backplane will retry.",
            "command": "/usr/bin/tailscale 'serve' '--bg' '--https=8443' 'http://127.0.0.1:49231'"
        });
        let hub_info = json!({"web.status": ws.to_string()});
        let req = json!({
            "target": {"kind": "recent"},
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "hub": "h1",
            "generation": "g",
            "epoch": "e",
            "viewId": "v",
            "revision": st.seq,
            "now": 10_000,
            "action": "link-open",
            "value": "backplane://settings/web",
            "session": {"open": {}, "drafts": {}}
        });
        let empty_s = HashMap::new();
        let empty_v = HashMap::new();
        let un = Unified { far: &empty_s, marks: &empty_v, here: "", rows: &empty_v };
        let env = ViewEnv { hub_info: Some(&hub_info), ..ViewEnv::default() };
        let out = recent_unified_with_merged_env(&st, &[], &un, None, &req, env).unwrap();
        let rows = out["shown"]["settings"]["rows"].as_array().expect("settings rows");
        let browser_row = rows.iter().find(|r| r["label"] == "Browser access").expect("Browser access row");
        assert_eq!(browser_row["note"], ws["reason"]);
        let setup_row = rows.iter().find(|r| r["label"] == "Set up private HTTPS forwarding").expect("setup row");
        assert_eq!(setup_row["note"], ws["command"]);
    }

    #[test]
    fn perf_view_self_parity_and_scale_at_8115_threads_97k_settings() {
        let mut st = State::new();
        st.lean = true;
        let now_s: u64 = 1_780_000_000;
        for p in 0..81usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 60 + p as u64}));
        }
        // 8,115 threads: 7,595 across 81 projects + 500 Scratch chats + 20 Quick Chats
        for i in 0..8_115usize {
            let proj = if i >= 8_095 {
                crate::sidebar::CHATS.to_string()
            } else if i >= 7_595 {
                crate::sidebar::SCRATCH.to_string()
            } else {
                format!("p{}", i % 81)
            };
            let age = if i < 250 || i >= 8_095 { (i as u64 % 250) * 300 } else { 86400 * 5 + (i as u64) * 600 };
            let at = now_s.saturating_sub(age);
            let tid = format!("t{i}");
            st.apply(&json!({"$":"ThreadCreated","id":&tid,"project":&proj,"title":format!("Thread {i} realistic work item title"),"provider":"claude","model":"claude-sonnet-4-6","at":at}));
            if i == 5 || i == 15 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"running","at":now_s - 10}));
            } else if i == 10 || i == 20 {
                st.apply(&json!({"$":"AskOpened","id":format!("ask-{i}"),"thread":&tid,"kind":"approval","tool":"Bash","detail":"run","options":"","at":now_s - 5}));
            } else if i % 2 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":&tid,"state":"completed","at":at + 5}));
                if i >= 250 && i < 8_095 {
                    st.apply(&json!({"$":"ThreadSettled","id":&tid,"manual":true,"at":at + 10}));
                }
            }
        }
        for b in 0..11usize {
            let tid = format!("t{}", 7400 + b);
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":&tid,"look":"a","color":"blue","about":"helper","created":now_s - 1000,"at":now_s - 1000}));
        }
        st.apply(&json!({"$":"SettingSet","key":"uber.bot","value":"b0","at":now_s - 1000}));
        for r in 0..129usize {
            let rid = format!("r{r}");
            st.apply(&json!({"$":"RoomSet","id":&rid,"name":format!("Room {r}"),"members":3,"ephemeral":false,"at":now_s - 500}));
            if r < 15 {
                let state = if r < 5 { "active" } else { "done" };
                let p = format!("p{}", r % 10);
                let mem = format!("t{}", 100 + r);
                st.apply(&json!({"$":"SwarmSet","room":&rid,"project":&p,"state":state,"threads":[&mem],"at":now_s - 300}));
            }
        }
        for k in 0..97_192usize {
            let tid = format!("t{}", k % 8115);
            let key = match k / 8115 {
                0 => format!("tok.t.{tid}"), 1 => format!("tok.tm.{tid}"), 2 => format!("tok.td.{tid}"),
                3 => format!("tok.tr.{tid}"), 4 => format!("usage.{tid}"), 5 => format!("turn.last.{tid}"),
                6 => format!("autosettle.output.{tid}"), 7 => format!("autosettle.read.{tid}"),
                8 => format!("effort.{tid}"), 9 => format!("summary.{tid}"), 10 => format!("turn.speed.{tid}"),
                _ => format!("misc.k.{k}"),
            };
            st.settings.insert(key, "100/200000".into());
        }
        st.rebuild_pebble_index();
        assert!(st.threads.len() >= 8_115);
        assert!(st.settings.len() >= 97_192);

        // 1. Verify State::memory_conflicts prefix scan parity at 97k settings
        assert!(st.memory_conflicts("uber").is_empty());
        st.settings.insert("uber.r.uber.mem:pref".into(), r#"{"v":"local-val","at":10}"#.into());
        st.settings.insert("uber.rn.uber.mem:pref".into(), "local:1".into());
        st.settings.insert("uber.r.uber.memx:peer1:pref".into(), r#"{"v":"peer-val","at":11}"#.into());
        let conflicts = st.memory_conflicts("uber");
        assert_eq!(conflicts.len(), 1, "prefix scan must find memory conflict");
        assert_eq!(conflicts[0].key, "pref");
        assert_eq!(conflicts[0].versions.len(), 2);
        st.settings.remove("uber.r.uber.mem:pref");
        st.settings.remove("uber.rn.uber.mem:pref");
        st.settings.remove("uber.r.uber.memx:peer1:pref");

        // 2. Paired machine (far non-empty => `shown.machines` is present, testing IndexMap key-order parity!)
        let mut far_st = State::new();
        far_st.lean = true;
        for p in 0..15usize {
            far_st.apply(&json!({"$":"ProjectCreated","id":format!("L1~p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":now_s - 86400 * 30 + p as u64}));
        }
        for i in 0..800usize {
            let p = i % 15;
            let at = now_s - 3600 - (i as u64) * 120;
            far_st.apply(&json!({"$":"ThreadCreated","id":format!("L1~t{i}"),"project":format!("L1~p{p}"),"title":format!("Far thread {i}"),"provider":"claude","model":"","at":at}));
        }
        let far_vec: Vec<(String, &State)> = vec![("desk".into(), &far_st)];
        let m = crate::mirror::Mirrors::default();
        m.set_here("laptop");
        let reg = crate::net::registry::cached_arc();
        let marks: HashMap<String, Value> = [("desk".into(), m.mark("desk"))].into();
        let models_raw = crate::settings::models::info();
        let models_val = crate::settings::models::info_value();
        let hub_info = json!({"models": models_raw, "modelsProbedHere": true});
        let mk_rows = |offset: usize| -> Vec<Value> {
            (0..32usize).map(|idx| {
                let n = offset + idx;
                let role = if idx % 2 == 0 { "user" } else { "assistant" };
                let body = format!("Message {n} with realistic payload text: {}", "alpha beta gamma delta ".repeat(20));
                json!([n.to_string(), n.to_string(), format!("m{n}"), "t5", "h", "msg", role, "", body, (now_s - 1000 + n as u64).to_string()])
            }).collect()
        };
        let rows_newest = mk_rows(100);
        let rows_older = mk_rows(0);
        let mut open_map = serde_json::Map::new();
        for p in 0..15usize { open_map.insert(format!("p{p}"), json!(true)); }
        let mk_req = |rows: &Vec<Value>, draft: &str| json!({
            "target": {"kind": "thread", "id": "t5"},
            "nativeSidebar": 1,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "noOverlay": true,
            "viewDelta": {"version": 1, "token": "1"},
            "hub": "h",
            "generation": "g",
            "epoch": "e",
            "viewId": "v",
            "revision": st.seq,
            "now": now_s * 1000,
            "action": if draft.is_empty() { "" } else { "draft" },
            "value": draft,
            "session": {"drafts": {"@view.mem:t5": "1", "@view.on": "t5"}, "open": Value::Object(open_map.clone())},
            "window": {"remaining": 12},
            "page": {"thread": "t5", "rows": rows}
        });
        let req_newest = mk_req(&rows_newest, "");
        let req_older = mk_req(&rows_older, "");
        let req_draft = mk_req(&rows_newest, "typing live");

        let cache = std::sync::Mutex::new(RecentCache::default());
        let wk = WorldKey::of(&st, &far_vec, &m, &reg);
        let (j, mm) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let j_arc = Arc::new(j);
        let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };

        let run_full = |req: &Value, pre: Option<&[super::super::merged::MergedProject]>| -> Value {
            let env = ViewEnv {
                hub_info: Some(&hub_info),
                models_val: Some(models_val.as_ref()),
                models_probed_here: Some(true),
                import_v014: None,
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg),
                mirrors: Some(&m),
                cached_merged: None,
                emit_cache_tags: false,
                defer_snap: false,
                defer_post_state: false,
            };
            recent_unified_with_merged_env(&st, &far_vec, &un, pre, req, env).unwrap()
        };
        let run_deferred = |req: &Value, pre: Option<&[super::super::merged::MergedProject]>| -> crate::presenter::Presented {
            let env = ViewEnv {
                hub_info: Some(&hub_info),
                models_val: Some(models_val.as_ref()),
                models_probed_here: Some(true),
                import_v014: None,
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg),
                mirrors: Some(&m),
                cached_merged: None,
                emit_cache_tags: false,
                defer_snap: true,
                defer_post_state: false,
            };
            recent_unified_with_merged_env_presented(&st, &far_vec, &un, pre, req, env).unwrap()
        };
        let hydrate_presented = |p: &crate::presenter::Presented| -> Value {
            let mut v = p.value.clone();
            if let Some(sm) = v.get_mut("shown").and_then(Value::as_object_mut) {
                if let Some(sf) = p.snap.as_deref() {
                    hydrate_shown_in_place(sm, sf, p.snap_bots_in_body);
                }
                if let Some((_, pa)) = p.picker_agents.as_ref() {
                    hydrate_picker_agents_in_place(sm, pa.as_ref());
                }
                if let Some(te) = p.thread_entries.as_ref() {
                    hydrate_thread_entries_in_place(sm, te);
                }
            }
            v
        };

        // 3. Key-order parity between MISS and HIT when `far` is non-empty (`machines` present!)
        *cache.lock().unwrap() = RecentCache::default();
        let full_miss = run_full(&req_newest, Some(&mm));
        let full_hit = run_full(&req_newest, None);
        let keys_miss: Vec<&str> = full_miss["shown"].as_object().unwrap().keys().map(String::as_str).collect();
        let keys_hit: Vec<&str> = full_hit["shown"].as_object().unwrap().keys().map(String::as_str).collect();
        assert!(keys_miss.contains(&"machines"), "far non-empty must emit shown.machines");
        assert_eq!(keys_miss, keys_hit, "IndexMap key order of shown must match 1:1 between SidebarSnap MISS and HIT");

        // 4. Deferred SnapFields parity on MISS, HIT, view.page, and bot_page
        *cache.lock().unwrap() = RecentCache::default();
        let def_miss = run_deferred(&req_newest, Some(&mm));
        assert!(def_miss.snap.is_some());
        assert_eq!(hydrate_presented(&def_miss), full_miss, "deferred MISS hydrated must match full MISS identically");

        let def_hit = run_deferred(&req_draft, None);
        let full_draft = run_full(&req_draft, None);
        assert_eq!(def_hit.snap.as_ref().unwrap().id, def_miss.snap.as_ref().unwrap().id, "same snap_id on HIT");
        assert_eq!(hydrate_presented(&def_hit), full_draft, "deferred HIT hydrated must match full HIT identically");

        let ctx_same = crate::delta::SnapDiffCtx {
            old_snap: def_miss.snap.as_deref(),
            new_snap: def_hit.snap.as_deref(),
            old_bots_in_body: def_miss.snap_bots_in_body,
            new_bots_in_body: def_hit.snap_bots_in_body,
            skip_inv: true,
            old_picker_agents: def_miss.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
            new_picker_agents: def_hit.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
            old_thread_entries: def_miss.thread_entries.as_ref(),
            new_thread_entries: def_hit.thread_entries.as_ref(),
            old_viewer_mech: def_miss.viewer_mech.as_ref(),
            new_viewer_mech: def_hit.viewer_mech.as_ref(),
            old_project_page: def_miss.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
            new_project_page: def_hit.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
            old_window: None, new_window: None,
        };
        let ops_snap = crate::delta::diff_with_snaps(&def_miss.value, &def_hit.value, &ctx_same).unwrap();
        let ops_full = crate::delta::diff(&full_miss, &full_draft).unwrap();
        assert_eq!(ops_snap, ops_full, "diff_with_snaps must emit identical ops to full delta::diff on view.update");
        assert_eq!(crate::delta::ops_into_json(ops_snap.clone(), "typing live"), crate::delta::ops_json(&ops_snap, "typing live"));
        assert_eq!(crate::delta::apply(&ops_snap, &full_miss), full_draft);

        // view.page (32 completely different rows)
        let def_page = run_deferred(&req_older, None);
        let full_page = run_full(&req_older, None);
        let ctx_page = crate::delta::SnapDiffCtx {
            old_snap: def_miss.snap.as_deref(),
            new_snap: def_page.snap.as_deref(),
            old_bots_in_body: def_miss.snap_bots_in_body,
            new_bots_in_body: def_page.snap_bots_in_body,
            skip_inv: true,
            old_picker_agents: def_miss.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
            new_picker_agents: def_page.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
            old_thread_entries: def_miss.thread_entries.as_ref(),
            new_thread_entries: def_page.thread_entries.as_ref(),
            old_viewer_mech: def_miss.viewer_mech.as_ref(),
            new_viewer_mech: def_page.viewer_mech.as_ref(),
            old_project_page: def_miss.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
            new_project_page: def_page.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
            old_window: None, new_window: None,
        };
        let ops_page = crate::delta::diff_with_snaps(&def_miss.value, &def_page.value, &ctx_page).unwrap();
        let ops_page_full = crate::delta::diff(&full_miss, &full_page).unwrap();
        assert_eq!(ops_page, ops_page_full, "diff_with_snaps must emit identical ops to full delta::diff on view.page");
        assert_eq!(crate::delta::apply(&ops_page, &full_miss), full_page);

        // bot_page (Bub view: bots mutated in body, other 13 snap keys elided)
        let mut req_bot = req_newest.clone();
        req_bot["target"] = json!({"kind": "bot", "id": "b0"});
        req_bot["botPage"] = json!({"chat": "t5", "tab": "chat", "name": "Bot0"});
        let def_bot = run_deferred(&req_bot, None);
        assert!(def_bot.snap.is_some());
        assert!(def_bot.snap_bots_in_body, "bot_page must keep bots in body while eliding the other 13 snap keys");
        let full_bot = run_full(&req_bot, None);
        assert_eq!(hydrate_presented(&def_bot), full_bot, "deferred bot_page hydrated must match full bot_page identically");

        // 5. Scale benchmark (20 iters) comparing hydrated vs deferred hot hit, view.page delta, and memory_conflicts
        let iters = 20u32;
        // Ensure snap is warmed for req_newest
        let _ = run_deferred(&req_newest, None);
        let mut d_hot_hydrated = std::time::Duration::ZERO;
        let mut d_hot_deferred = std::time::Duration::ZERO;
        let mut d_page_full_delta = std::time::Duration::ZERO;
        let mut d_page_snap_delta = std::time::Duration::ZERO;
        let mut d_mem_conflicts = std::time::Duration::ZERO;
        let mut d_sections = std::time::Duration::ZERO;
        let open_set: HashSet<String> = HashSet::new();
        let sec_ctx = super::super::sections::Ctx { hub: "h", now: now_s, query: "", open: &open_set, selected: "t5" };
        for _ in 0..iters {
            let t = std::time::Instant::now();
            let _ = run_full(&req_older, None);
            d_hot_hydrated += t.elapsed();

            let t = std::time::Instant::now();
            let p_def = run_deferred(&req_older, None);
            d_hot_deferred += t.elapsed();

            let t = std::time::Instant::now();
            let ops_f = crate::delta::diff(&full_miss, &full_page).unwrap();
            let _ = crate::delta::ops_json(&ops_f, "");
            d_page_full_delta += t.elapsed();

            let t = std::time::Instant::now();
            let ctx = crate::delta::SnapDiffCtx {
                old_snap: def_miss.snap.as_deref(),
                new_snap: p_def.snap.as_deref(),
                old_bots_in_body: def_miss.snap_bots_in_body,
                new_bots_in_body: p_def.snap_bots_in_body,
                skip_inv: true,
                old_picker_agents: def_miss.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_picker_agents: p_def.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_thread_entries: def_miss.thread_entries.as_ref(),
                new_thread_entries: p_def.thread_entries.as_ref(),
                old_viewer_mech: def_miss.viewer_mech.as_ref(),
                new_viewer_mech: p_def.viewer_mech.as_ref(),
                old_project_page: def_miss.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_project_page: p_def.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_window: None, new_window: None,
            };
            let ops_s = crate::delta::diff_with_snaps(&def_miss.value, &p_def.value, &ctx).unwrap();
            let _ = crate::delta::ops_into_json(ops_s, "");
            d_page_snap_delta += t.elapsed();

            let t = std::time::Instant::now();
            let _ = st.memory_conflicts("uber");
            d_mem_conflicts += t.elapsed();

            let t = std::time::Instant::now();
            let _ = super::super::sections::build_and_jump_cached(&st, &mm, &Value::Null, &sec_ctx, None);
            d_sections += t.elapsed();
        }
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "PERF_VIEW_SELF_8115 (8115 local + 800 far threads, 81 projects, {} settings): \
             hot_unified hydrated={:.2}ms -> deferred={:.2}ms | \
             view.page delta+ops_json full={:.2}ms -> snap+move={:.2}ms | \
             memory_conflicts={:.4}ms | sections+jump={:.2}ms",
            st.settings.len(),
            ms(d_hot_hydrated), ms(d_hot_deferred),
            ms(d_page_full_delta), ms(d_page_snap_delta),
            ms(d_mem_conflicts), ms(d_sections),
        );
    }

    /// Parity + realistic-scale benchmark (8,230 threads / 84 projects / 99k settings) for fine-grained
    /// `State::join_rev` and `State::sidebar_rev` counters:
    /// 1. Non-sidebar high-frequency commits (`ActivityLogged`, `UsageSet`, `TurnUsage`, `TodosSet`,
    ///    `SettingSet("turn.live.*" | "told.*" | "ui.theme")`) hit BOTH `JoinKey` and `SidebarSnapKey`
    ///    while preserving 100% parity with uncached rendering (including live `usage`/`tokChip`/`theme`).
    /// 2. Assistant `MessagePosted` hits `JoinKey` (skipping `join_full_with_merged_reg`) while bumping
    ///    `sidebar_rev` so unread/reply state updates with 100% parity.
    /// 3. Structural/topology mutations (`ThreadRenamed`, `TurnChanged`, user `MessagePosted`,
    ///    `SettingSet("sidebar.pin.*")`, `SettingSet("project.icon.*")`) invalidate cleanly with 100% parity.
    #[test]
    fn fine_grained_rev_counters_preserve_parity_and_hit_caches_at_8k_scale() {
        let base_s = 1_800_000_000u64;
        let now_ms = base_s * 1000;
        let mut st = State::new();
        st.lean = true;
        for p in 0..84usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":base_s - 500_000 + p as u64}));
        }
        for i in 0..8230usize {
            let p = i % 84;
            let age = if i < 200 { (i as u64) * 30 } else { 20 * 86400 + (i as u64) * 60 };
            let at = base_s.saturating_sub(age);
            st.apply(&json!({"$":"ThreadCreated","id":format!("t{i}"),"project":format!("p{p}"),"title":format!("Thread {i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":at}));
        }
        for k in 0..99_000usize {
            st.settings.insert(format!("told.k{k}"), "1".into());
        }
        st.rebuild_pebble_index();

        let m = crate::mirror::Mirrors::default();
        m.set_here("laptop");
        let reg = crate::net::registry::cached_arc();
        let marks: HashMap<String, Value> = HashMap::new();
        let far_vec: Vec<(String, &State)> = vec![];
        let hub_info = json!({"models": "{}", "modelsProbedHere": true, "version": "0.16.4"});
        let models_val = crate::settings::models::info_value();
        let page_rows: Vec<Value> = (0..16usize).map(|i| {
            json!([format!("{}", i + 1), format!("{}", i + 1), format!("m{i}"), "t0", "t0", "msg", if i % 2 == 0 { "user" } else { "assistant" }, "", format!("msg {i}"), format!("{}", base_s - 60 + i as u64)])
        }).collect();
        let req = json!({
            "nativeSidebar": 1,
            "noOverlay": true,
            "viewDelta": {"version": 1},
            "hub": "local:main",
            "generation": "g1",
            "epoch": "e1",
            "viewId": "v1",
            "nativeKey": "00112233445566778899aabbccddeeff",
            "now": now_ms,
            "target": {"kind": "thread", "id": "t0"},
            "action": "",
            "value": "",
            "session": {"drafts": {"@view.mem:t0": "1", "@view.on": "t0"}, "open": {"p0": true}},
            "window": {"remaining": 0},
            "page": {"thread": "t0", "rows": page_rows}
        });

        let cache = std::sync::Mutex::new(RecentCache::default());
        let render_cached = |st_ref: &State| -> (Value, bool, bool) {
            // Pin `roots_gen` in this test so concurrent tests warming the process-global git-roots cache
            // cannot spuriously invalidate our local `RecentCache`.
            let mut jk = JoinKey::of(st_ref, &far_vec, &m, &reg);
            jk.roots_gen = 0;
            let mut wk = WorldKey::of(st_ref, &far_vec, &m, &reg);
            wk.roots_gen = 0; wk.hw_gen = 0;
            let join_hit;
            let cached_j = cache.lock().unwrap().join.as_ref().filter(|(k, _, _, _)| *k == jk).map(|(_, j, cm, _)| (Arc::clone(j), Arc::clone(cm)));
            let (j_arc, cm_arc, pre_m) = match cached_j {
                Some((j, cm)) => { join_hit = true; (j, Some(cm), None) }
                None => {
                    join_hit = false;
                    let (j, mm) = join_full_with_merged_reg(st_ref, &far_vec, &m, &reg);
                    let j_arc = Arc::new(j);
                    let cm_arc = Arc::new(super::super::merged::CachedMerged::from_merged(&mm, st_ref, &far_vec));
                    cache.lock().unwrap().join = Some((jk, Arc::clone(&j_arc), Arc::clone(&cm_arc), Arc::clone(&reg)));
                    (j_arc, Some(cm_arc), Some(mm))
                }
            };
            let prev_snap_id = cache.lock().unwrap().sidebar.last().map(|s| s.fields.id).unwrap_or(0);
            let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };
            let env = ViewEnv {
                hub_info: Some(&hub_info),
                models_val: Some(models_val.as_ref()),
                models_probed_here: Some(true),
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg),
                mirrors: Some(&m),
                cached_merged: cm_arc.as_deref(),
                defer_snap: false,
                ..ViewEnv::default()
            };
            let out = recent_unified_with_merged_env(st_ref, &far_vec, &un, pre_m.as_deref(), &req, env).unwrap();
            let next_snap_id = cache.lock().unwrap().sidebar.last().map(|s| s.fields.id).unwrap_or(0);
            (out, join_hit, prev_snap_id != 0 && prev_snap_id == next_snap_id)
        };
        let render_uncached = |st_ref: &State| -> Value {
            let (j, mm) = join_full_with_merged_reg(st_ref, &far_vec, &m, &reg);
            let un = Unified { far: &j.far, marks: &marks, here: "laptop", rows: &j.rows };
            let env = ViewEnv {
                hub_info: Some(&hub_info),
                models_val: Some(models_val.as_ref()),
                models_probed_here: Some(true),
                ..ViewEnv::default()
            };
            recent_unified_with_merged_env(st_ref, &far_vec, &un, Some(&mm), &req, env).unwrap()
        };

        // 1. Cold render (baseline miss)
        let t0 = std::time::Instant::now();
        let (out_cold, j_hit, s_hit) = render_cached(&st);
        let d_cold = t0.elapsed();
        assert!(!j_hit && !s_hit, "first render must populate both caches");
        assert_eq!(out_cold, render_uncached(&st), "cold render parity");

        // Ensure cache is anchored to the post-warm roots_gen before testing non-sidebar commits.
        let _ = render_cached(&st);

        // 2. High-frequency non-sidebar commits during an active turn:
        //    ActivityLogged, UsageSet, TurnUsage, TodosSet, turn.live.*, told.*, ui.theme
        let (jr0, sr0) = (st.join_rev, st.sidebar_rev);
        for step in 0..5u64 {
            st.apply(&json!({"$":"ActivityLogged","thread":"t0","act":format!("a{step}"),"tone":"info","kind":"tool","summary":"read_file","at":base_s}));
            st.apply(&json!({"$":"UsageSet","thread":"t0","used":12_000 + step * 1000,"window":200_000,"at":base_s}));
            st.apply(&json!({"$":"SettingSet","key":"turn.live.t0","value":format!("{step}/100/200/0/"),"at":base_s}));
            st.apply(&json!({"$":"SettingSet","key":format!("told.live.{step}"),"value":"1","at":base_s}));
        }
        st.apply(&json!({"$":"SettingSet","key":"ui.theme","value":"dark","at":base_s}));
        assert_eq!(st.join_rev, jr0, "non-topology events must not bump join_rev");
        assert_eq!(st.sidebar_rev, sr0, "non-sidebar events must not bump sidebar_rev");

        let t1 = std::time::Instant::now();
        let (out_hot, j_hit, s_hit) = render_cached(&st);
        let d_hot = t1.elapsed();
        assert!(j_hit, "JoinKey must HIT after ActivityLogged/UsageSet/turn.live.*/ui.theme");
        assert!(s_hit, "SidebarSnapKey must HIT after ActivityLogged/UsageSet/turn.live.*/ui.theme");
        assert_eq!(out_hot["shown"]["theme"], json!("dark"), "non-snap fields must still reflect live state");
        assert_eq!(out_hot, render_uncached(&st), "cached hot render must be 100% identical to uncached");

        // 3. Assistant MessagePosted: JoinKey still HITS, SidebarSnap rebuilds cleanly for unread/reply
        st.apply(&json!({"$":"MessagePosted","thread":"t0","msg":"m-asst-1","role":"assistant","text":"Done checking.","at":base_s}));
        assert_eq!(st.join_rev, jr0, "assistant MessagePosted must not bump join_rev");
        assert_ne!(st.sidebar_rev, sr0, "assistant MessagePosted must bump sidebar_rev");
        let (out_asst, j_hit, s_hit) = render_cached(&st);
        assert!(j_hit, "JoinKey must still HIT on assistant MessagePosted");
        assert!(!s_hit, "SidebarSnap must rebuild on assistant MessagePosted");
        assert_eq!(out_asst, render_uncached(&st), "assistant MessagePosted parity");

        // 4. Per-thread field updates (`ThreadRenamed`) hit JoinKey (hydrated live from State::threads) while rebuilding SidebarSnap;
        //    true topology mutations (`ThreadCreated`) invalidate both caches cleanly and match uncached.
        let jr1 = st.join_rev;
        st.apply(&json!({"$":"ThreadRenamed","id":"t0","title":"Renamed Thread 0","at":base_s}));
        assert_eq!(st.join_rev, jr1, "ThreadRenamed must not bump join_rev (hydrated live)");
        let (out_ren, j_hit, s_hit) = render_cached(&st);
        assert!(j_hit && !s_hit, "ThreadRenamed must hit JoinKey and rebuild SidebarSnap");
        assert_eq!(out_ren, render_uncached(&st), "ThreadRenamed parity");

        st.apply(&json!({"$":"ThreadCreated","id":"t-new-topo","project":"p0","title":"New Topo Thread","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":base_s}));
        assert_ne!(st.join_rev, jr1, "ThreadCreated must bump join_rev");
        let (out_topo, j_hit, s_hit) = render_cached(&st);
        assert!(!j_hit && !s_hit, "ThreadCreated must invalidate both caches");
        assert_eq!(out_topo, render_uncached(&st), "ThreadCreated parity");

        let sr2 = st.sidebar_rev;
        st.apply(&json!({"$":"SettingSet","key":"sidebar.pin.p0","value":"1","at":base_s}));
        assert_ne!(st.sidebar_rev, sr2, "sidebar.pin.* must bump sidebar_rev");
        let (out_pin, _, s_hit) = render_cached(&st);
        assert!(!s_hit, "sidebar.pin.* must invalidate SidebarSnap");
        assert_eq!(out_pin, render_uncached(&st), "sidebar.pin.* parity");

        eprintln!(
            "PERF_FINE_REV_8230 (8230 threads, 84 projects, {} settings): \
             cold_join+unified={:.2}ms -> hot_after_activity_commit={:.2}ms ({:.1}x speedup)",
            st.settings.len(),
            d_cold.as_secs_f64() * 1000.0,
            d_hot.as_secs_f64() * 1000.0,
            d_cold.as_secs_f64() / d_hot.as_secs_f64().max(1e-9),
        );
    }

    /// End-to-end parity & realistic-scale benchmark (8,282 threads, 84 projects, 99k settings,
    /// 11 bots, 131 rooms including ended swarms, far mirror, expired sweep, future wait) covering:
    /// 1. Gap 1+2: `CachedMerged::hydrate` vs `merged_list_with_reg` (exact parity + speedup) and
    ///    narrowed `join_rev` (unchanged-activity `TurnChanged` and `run_hidden`/scratch/chats events).
    /// 2. Sink 3: `sections` with ended swarms, concise `Recently finished` rows, and far `sidebar.hide.*`.
    /// 3. Gap 4: zero-clone `InvValues` sharing between `InvariantEntry` and `SnapFields` (exact JSON +
    ///    `preserve_order` IndexMap key-order parity on `defer_snap` MISS, HIT, and `delta::diff_with_snaps`).
    /// 4. `SidebarSnapCache` hit rate: `sidebar_valid_until` stays valid across `now + 1..15s` despite
    ///    8,282 threads, expired `sidebar.swept`, and future `sidebar.wait.*`; multi-slot LRU prevents
    ///    thrashing across alternating views.
    #[test]
    fn view_cache_four_sinks_parity_and_bench_at_8k_scale() {
        let base_s = 1_800_000_000u64;
        let mut st = State::new();
        st.lean = true;
        for p in 0..84usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":base_s - 500_000 + p as u64}));
        }
        // 8,282 local threads across 84 projects:
        // - 20 recent/active threads (ages 100s..2000s, none crossing a 60s boundary for 20s)
        // - 8,262 older/settled threads with staggered timestamps that would cause birthday-paradox `now + 1` churn
        for i in 0..8282usize {
            let p = i % 84;
            let at = if i < 20 {
                base_s - 120 - (i as u64) * 60
            } else {
                // Staggered across every second modulo 60 (would always produce valid_until == now + 1 if unrendered threads checked ago!)
                base_s - 7200 - (i as u64) * 17
            };
            st.apply(&json!({"$":"ThreadCreated","id":format!("t{i}"),"project":format!("p{p}"),"title":format!("Thread {i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":at}));
            if i < 20 {
                st.apply(&json!({"$":"TurnChanged","thread":format!("t{i}"),"state":"completed","at":at}));
                st.apply(&json!({"$":"MessagePosted","thread":format!("t{i}"),"msg":format!("ma{i}"),"role":"assistant","text":"Tests pass! Landed in #1437 commit `a1b2c3d4e5`. Should I deploy?","at":at}));
            } else {
                st.apply(&json!({"$":"ThreadSettled","id":format!("t{i}"),"manual":false,"at":at + 10}));
            }
        }
        // 11 bots + 131 rooms (including 80 old ended swarms + 2 recent done swarms)
        for b in 0..11usize {
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":format!("t{b}"),"look":b,"persona":"","at":base_s - 1000}));
        }
        for r in 0..131usize {
            let is_swarm = r < 82;
            let state_str = if is_swarm { "done" } else { "" };
            let last = if r < 2 { base_s - 3600 } else { base_s - 20 * 86400 - (r as u64) * 100 };
            let nav = crate::state::RoomNav {
                name: format!("Room {r}"),
                members: 2,
                ephemeral: false,
                closed: false,
                kind: if is_swarm { "swarm".into() } else { String::new() },
                project: format!("p{}", r % 84),
                state: state_str.into(),
                reason: String::new(),
                threads: if is_swarm { vec![format!("t{}", r % 20)] } else { vec![] },
                created: last - 100,
                last,
            };
            st.rooms_nav.insert(format!("r{r}"), nav);
        }
        // Expired `sidebar.swept` (>10m ago) and future `sidebar.wait.*` (due in 3d + 50s): must NOT force valid_until = now + 1
        st.apply(&json!({"$":"SettingSet","key":"sidebar.swept","value":format!("{}\u{1f}laptop/p1", base_s - 1200),"at":base_s - 1200}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.wait.laptop/p2","value":format!("fab|{}|{}", base_s - 43200, base_s + 3 * 86400 + 50),"at":base_s - 43200}));
        for k in 0..99_000usize {
            st.settings.insert(format!("told.k{k}"), "1".into());
        }
        st.rebuild_pebble_index();

        // Far mirror with 400 threads
        let mut far_st = State::new();
        far_st.lean = true;
        for p in 0..20usize {
            far_st.apply(&json!({"$":"ProjectCreated","id":format!("L1~fp{p}"),"title":format!("FarProj {p}"),"root":format!("/home/user/far-{p}"),"at":base_s - 400_000 + p as u64}));
        }
        for i in 0..400usize {
            let at = base_s - 9000 - (i as u64) * 31;
            far_st.apply(&json!({"$":"ThreadCreated","id":format!("L1~ft{i}"),"project":format!("L1~fp{}", i % 20),"title":format!("FarThread {i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":at}));
            far_st.apply(&json!({"$":"ThreadSettled","id":format!("L1~ft{i}"),"manual":false,"at":at + 5}));
        }
        far_st.rebuild_pebble_index();

        let m = crate::mirror::Mirrors::default();
        m.set_here("laptop");
        let reg = crate::net::registry::cached_arc();
        let far_vec: Vec<(String, &State)> = vec![("desktop".into(), &far_st)];
        let marks: HashMap<String, Value> = far_vec.iter().map(|(n, _)| (n.clone(), m.mark(n))).collect();
        let hub_info = json!({"models": "{}", "modelsProbedHere": true, "version": "0.16.4"});
        let models_val = crate::settings::models::info_value();
        let page_rows: Vec<Value> = (0..16usize).map(|i| {
            json!([format!("{}", i + 1), format!("{}", i + 1), format!("m{i}"), "t0", "t0", "msg", if i % 2 == 0 { "user" } else { "assistant" }, "", format!("msg {i}"), format!("{}", base_s - 60 + i as u64)])
        }).collect();
        let make_req = |view_id: &str, tid: &str, now_s: u64| json!({
            "nativeSidebar": 1,
            "noOverlay": true,
            "viewDelta": {"version": 1},
            "hub": "local:main",
            "generation": "g1",
            "epoch": "e1",
            "viewId": view_id,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "now": now_s * 1000,
            "target": {"kind": "thread", "id": tid},
            "action": "",
            "value": "",
            "session": {"drafts": {format!("@view.mem:{tid}"): "1", "@view.on": tid}, "open": {"p0": true}},
            "window": {"remaining": 0},
            "page": {"thread": tid, "rows": page_rows}
        });

        let hydrate_presented = |p: &crate::presenter::Presented| -> Value {
            let mut v = p.value.clone();
            if let Some(sm) = v.get_mut("shown").and_then(Value::as_object_mut) {
                if let Some(sf) = p.snap.as_deref() {
                    hydrate_shown_in_place(sm, sf, p.snap_bots_in_body);
                }
                if let Some((_, pa)) = p.picker_agents.as_ref() {
                    hydrate_picker_agents_in_place(sm, pa.as_ref());
                }
                if let Some(te) = p.thread_entries.as_ref() {
                    hydrate_thread_entries_in_place(sm, te);
                }
            }
            v
        };

        // 1. Parity: CachedMerged::hydrate vs merged_list_with_reg + zero-clone InvValues on defer_snap MISS & HIT
        let (j, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let j_arc = Arc::new(j);
        let cm_arc = Arc::new(super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec));
        let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };

        let cache = std::sync::Mutex::new(RecentCache::default());
        let mut wk = WorldKey::of(&st, &far_vec, &m, &reg);
        wk.roots_gen = 0; wk.hw_gen = 0;

        let req_v1 = make_req("v1", "t0", base_s);
        let req_v2 = make_req("v2", "t1", base_s);
        let req_v1_plus10 = make_req("v1", "t0", base_s + 10);

        let uncached_v1 = recent_unified_with_merged_env(&st, &far_vec, &un, Some(&mm_fresh), &req_v1, ViewEnv {
            hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true), ..ViewEnv::default()
        }).unwrap();
        let uncached_v2 = recent_unified_with_merged_env(&st, &far_vec, &un, Some(&mm_fresh), &req_v2, ViewEnv {
            hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true), ..ViewEnv::default()
        }).unwrap();

        let env_def = ViewEnv {
            hub_info: Some(&hub_info),
            models_val: Some(models_val.as_ref()),
            models_probed_here: Some(true),
            cache: Some(&cache),
            world_key: Some(&wk),
            reg_keep: Some(&reg),
            mirrors: Some(&m),
            cached_merged: Some(cm_arc.as_ref()),
            emit_cache_tags: false,
            defer_snap: true,
            ..ViewEnv::default()
        };

        // Cold MISS with CachedMerged::hydrate (pre_merged = None!) + zero-clone InvValues
        let p_v1_miss = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_v1, env_def).unwrap();
        assert!(p_v1_miss.snap.as_ref().unwrap().inv.is_some(), "zero-clone InvValues must be shared on MISS");
        let h_v1_miss = hydrate_presented(&p_v1_miss);
        assert_eq!(serde_json::to_string(&h_v1_miss).unwrap(), serde_json::to_string(&uncached_v1).unwrap(),
            "byte-for-byte JSON + preserve_order key-order parity on MISS with CachedMerged::hydrate + zero-clone InvValues");

        // Second view MISS (v2): hits InvariantEntry with ZERO clones of jump/rooms/groupsTo!
        let p_v2_miss = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_v2, env_def).unwrap();
        assert!(Arc::ptr_eq(
            p_v1_miss.snap.as_ref().unwrap().inv.as_ref().unwrap(),
            p_v2_miss.snap.as_ref().unwrap().inv.as_ref().unwrap(),
        ), "v2 MISS must share the exact same Arc<InvValues> with zero clones");
        let h_v2_miss = hydrate_presented(&p_v2_miss);
        assert_eq!(serde_json::to_string(&h_v2_miss).unwrap(), serde_json::to_string(&uncached_v2).unwrap(),
            "byte-for-byte JSON + preserve_order key-order parity on InvariantEntry HIT");

        // Multi-slot LRU: returning to v1 at base_s + 10s MUST HIT SidebarSnapCache (both valid_until > +10s AND v1 still in LRU!)
        let p_v1_hit = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_v1_plus10, env_def).unwrap();
        assert_eq!(p_v1_hit.snap.as_ref().unwrap().id, p_v1_miss.snap.as_ref().unwrap().id,
            "v1 at now+10s after alternating to v2 must HIT SidebarSnapCache (valid_until + multi-slot LRU)");
        let uncached_v1_plus10 = recent_unified_with_merged_env(&st, &far_vec, &un, Some(&mm_fresh), &req_v1_plus10, ViewEnv {
            hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true), ..ViewEnv::default()
        }).unwrap();
        assert_eq!(serde_json::to_string(&hydrate_presented(&p_v1_hit)).unwrap(), serde_json::to_string(&uncached_v1_plus10).unwrap(),
            "v1 at now+10s cached hit must match uncached byte-for-byte");

        // Narrowed join_rev: unchanged-activity TurnChanged and run_hidden thread must NOT bump join_rev
        let jr0 = st.join_rev;
        st.apply(&json!({"$":"TurnChanged","thread":"t0","state":"running","at":base_s - 120}));
        assert_eq!(st.join_rev, jr0, "TurnChanged with unchanged activity must not bump join_rev");
        st.apply(&json!({"$":"ThreadCreated","id":"run-mail-1","project":"scratch","title":"Mail run","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":base_s}));
        let jr1 = st.join_rev;
        st.apply(&json!({"$":"TurnChanged","thread":"run-mail-1","state":"running","at":base_s + 1}));
        st.apply(&json!({"$":"MessagePosted","thread":"run-mail-1","msg":"rm1","role":"user","text":"x","at":base_s + 2}));
        assert_eq!(st.join_rev, jr1, "TurnChanged/MessagePosted on scratch/run_hidden thread must not bump join_rev");

        // Scale benchmark (10 iters):
        // - Old Gap 2 (`merged_list_with_reg`) vs New Gap 2 (`CachedMerged::hydrate`)
        // - `SidebarSnapCache` MISS (with `CachedMerged` + `InvValues` HIT) vs `SidebarSnapCache` HIT (at now+10s / alternating view)
        let iters = 10u32;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = std::hint::black_box(merged_list_with_reg(&st, &far_vec, &m, &reg));
        }
        let d_merged_full = t0.elapsed();

        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = std::hint::black_box(cm_arc.hydrate(&st, &far_vec));
        }
        let d_merged_hydrate = t1.elapsed();

        let t2 = std::time::Instant::now();
        for i in 0..iters {
            let req = if i % 2 == 0 { &req_v1_plus10 } else { &req_v2 };
            let _ = std::hint::black_box(recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, req, env_def).unwrap());
        }
        let d_lru_hit = t2.elapsed();

        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "PERF_FOUR_SINKS_8282 (8282 local + 400 far threads, 84 projects, 131 rooms, {} settings): \
             merged_list_with_reg={:.2}ms -> CachedMerged::hydrate={:.2}ms ({:.1}x) | \
             alternating_view_now+10s_hit={:.2}ms",
            st.settings.len(),
            ms(d_merged_full), ms(d_merged_hydrate),
            d_merged_full.as_secs_f64() / d_merged_hydrate.as_secs_f64().max(1e-9),
            ms(d_lru_hit),
        );
    }

    /// Proves that steady-state per-thread activity (`TurnChanged`, `MessagePosted`, `ThreadRenamed`,
    /// `ThreadPinned`, `ThreadArchived`, `ThreadSettled`, `ThreadUnsettled`) does NOT invalidate `JoinKey`
    /// while `CachedMerged::hydrate` produces exact parity (including project/thread re-sorting and live fields)
    /// against a fresh `join_full_with_merged_reg` rebuild at 8,664-thread scale.
    #[test]
    fn join_key_survives_steady_state_thread_activity_and_hydrates_exact_parity_8k() {
        let base_s = 1_800_000_000u64;
        let mut st = State::new();
        st.lean = true;
        for p in 0..84usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":format!("/home/user/proj-{p}"),"at":base_s - 500_000 + p as u64}));
        }
        for i in 0..8664usize {
            let p = i % 84;
            let at = base_s - 7200 - (i as u64) * 13;
            st.apply(&json!({"$":"ThreadCreated","id":format!("t{i}"),"project":format!("p{p}"),"title":format!("Thread {i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":at}));
        }
        st.rebuild_pebble_index();

        let m = crate::mirror::Mirrors::default();
        m.set_here("laptop");
        let reg = crate::net::registry::cached_arc();
        let far_vec: Vec<(String, &State)> = vec![];

        let (_j0, merged0) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let cm = crate::present::merged::CachedMerged::from_merged(&merged0, &st, &far_vec);
        let jk0 = JoinKey::of(&st, &far_vec, &m, &reg);

        // Apply steady-state per-thread updates on an older thread in p42 so it bubbles to the top of p42 AND p42 bubbles to the top of projects.
        let target = "t420"; // 420 % 84 == 0 -> p0; use t462 -> 462 % 84 == 42 -> p42
        let target_p42 = "t462";
        st.apply(&json!({"$":"ThreadPinned","id":target,"pinned":true,"at":base_s + 62}));
        st.apply(&json!({"$":"ThreadArchived","id":"t100","archived":true,"at":base_s + 63}));
        st.apply(&json!({"$":"ThreadSettled","id":"t101","manual":true,"at":base_s + 64}));
        st.apply(&json!({"$":"ThreadUnsettled","id":"t101","at":base_s + 65}));
        st.apply(&json!({"$":"TurnChanged","thread":target_p42,"state":"running","at":base_s + 90}));
        st.apply(&json!({"$":"MessagePosted","thread":target_p42,"msg":"m-new","role":"user","text":"hello","at":base_s + 100}));
        st.apply(&json!({"$":"ThreadRenamed","id":target_p42,"title":"Renamed Hot Thread","at":base_s + 101}));

        // JoinKey MUST still match (zero join_rev invalidation on steady-state thread activity)!
        let jk1 = JoinKey::of(&st, &far_vec, &m, &reg);
        assert_eq!(jk0, jk1, "steady-state per-thread updates must not invalidate JoinKey");

        // Hydrated CachedMerged MUST match a fresh merged_list_with_reg on every project & thread.
        let hydrated = cm.hydrate(&st, &far_vec);
        let fresh = merged_list_with_reg(&st, &far_vec, &m, &reg);
        assert_eq!(hydrated.len(), fresh.len());
        assert_eq!(hydrated[0].here.as_deref(), Some("p42"), "p42 must bubble to index 0 after activity bump");
        assert_eq!(hydrated[0].threads[0].id.as_ref(), target_p42, "t462 must bubble to index 0 of p42");
        assert_eq!(hydrated[0].threads[0].title.as_ref(), "Renamed Hot Thread");
        for (hp, fp) in hydrated.iter().zip(fresh.iter()) {
            assert_eq!(hp.key, fp.key);
            assert_eq!(hp.last_activity, fp.last_activity);
            assert_eq!(hp.threads.len(), fp.threads.len());
            for (ht, ft) in hp.threads.iter().zip(fp.threads.iter()) {
                assert_eq!(ht.id, ft.id);
                assert_eq!(ht.title, ft.title);
                assert_eq!(ht.activity, ft.activity);
                assert_eq!(ht.pinned, ft.pinned);
                assert_eq!(ht.archived, ft.archived);
            }
        }

        // Benchmark: old JoinKey-miss path (join_full_with_merged_reg + CachedMerged::from_merged)
        // vs new JoinKey-hit path (CachedMerged::hydrate).
        let iters = 10u32;
        let t_old = std::time::Instant::now();
        for _ in 0..iters {
            let (j, mm) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
            let c = crate::present::merged::CachedMerged::from_merged(&mm, &st, &far_vec);
            std::hint::black_box((j, c));
        }
        let d_old = t_old.elapsed();

        let t_new = std::time::Instant::now();
        for _ in 0..iters {
            let h = cm.hydrate(&st, &far_vec);
            std::hint::black_box(h);
        }
        let d_new = t_new.elapsed();

        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "JOIN_STEADY_STATE_BENCH_8664 (8664 threads, 84 projects): \
             old_join_miss_rebuild={:.2}ms -> new_join_hit_hydrate={:.2}ms ({:.1}x)",
            ms(d_old), ms(d_new), d_old.as_secs_f64() / d_new.as_secs_f64().max(1e-9),
        );
    }

    /// Parity + before/after benchmark for:
    /// 1. Zero-clone `TimelineCache` (`Arc<Value>` + `entries_id`) + O(1) `view.delta` skip (idle and running)
    /// 2. Normalized `SidebarSnapKey` (HIT across `viewId` changes and `view.open -> view.update` default `local` transitions)
    /// 3. Tier 2.5 `SidebarCoreCache` (HIT across `generation`/`epoch`/`target`/`nativeKey` changes with zero-clone `Arc<CoreFields>`)
    #[test]
    fn perf_timeline_sidebar_core_parity_and_bench() {
        super::super::thread::clear_timeline_cache_for_test();
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        for p in 0..40usize {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p}"),"root":format!("/work/p{p}"),"at":base_s - 3600 - p as u64}));
            for j in 0..30usize {
                let tid = format!("t{}", p * 30 + j);
                let act = base_s - 300 - ((p * 30 + j) as u64 % 200);
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {p}-{j}"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":act}));
            }
        }
        let m = crate::mirror::Mirrors::default();
        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let (j_arc, cm_arc) = {
            let (j, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
            let cm = Arc::new(super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec));
            (Arc::new(j), cm)
        };
        let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };
        let hub_info = json!({"models": r#"{"claude":["claude-sonnet-4-5","claude-opus-4-6"],"codex":["gpt-5.4"]}"#, "modelsProbedHere": true});
        let models_val: Arc<Value> = Arc::new(serde_json::from_str(hub_info["models"].as_str().unwrap()).unwrap());

        // 64 rich markdown timeline rows (~40-60KB JSON AST)
        let page_rows: Vec<Value> = (0..64usize).map(|i| {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let text = format!(
                "### Step {i}\n\nChecking **performance** of `present.timeline` and `view.delta` on item {i}.\n\n\
                 - bullet one with `code_span_{i}`\n- bullet two with *emphasis* and details\n\n\
                 ```rust\nfn step_{i}(x: u64) -> u64 {{ x.wrapping_add({i}) }}\n```"
            );
            json!({"kind":"msg","thread":"t0","id":format!("m{i}"),"role":role,"text":text,"at":(base_s - 2000 + i as u64) * 1000})
        }).collect();

        let make_req = |view_id: &str, gen: &str, target_kind: &str, target_id: &str, local: Value| json!({
            "nativeSidebar": 1,
            "hub": "h",
            "generation": gen,
            "epoch": "e1",
            "viewId": view_id,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "target": {"kind": target_kind, "id": target_id},
            "noOverlay": true,
            "now": base_s * 1000,
            "local": local,
            "session": {"sel": "t0", "open": {}, "drafts": {}},
            "window": {"remaining": 0},
            "page": {"thread": "t0", "rows": page_rows}
        });

        let hydrate_presented = |p: &crate::presenter::Presented| -> Value {
            let mut v = p.value.clone();
            if let Some(sm) = v.get_mut("shown").and_then(Value::as_object_mut) {
                if let Some(sf) = p.snap.as_deref() {
                    hydrate_shown_in_place(sm, sf, p.snap_bots_in_body);
                }
                if let Some((_, pa)) = p.picker_agents.as_ref() {
                    hydrate_picker_agents_in_place(sm, pa.as_ref());
                }
                if let Some(te) = p.thread_entries.as_ref() {
                    hydrate_thread_entries_in_place(sm, te);
                }
            }
            v
        };

        let cache = std::sync::Mutex::new(RecentCache::default());
        let mut wk = WorldKey::of(&st, &far_vec, &m, &reg);
        wk.roots_gen = 0; wk.hw_gen = 0;
        let env_def = ViewEnv {
            hub_info: Some(&hub_info),
            models_val: Some(models_val.as_ref()),
            models_probed_here: Some(true),
            cache: Some(&cache),
            world_key: Some(&wk),
            reg_keep: Some(&reg),
            mirrors: Some(&m),
            cached_merged: Some(cm_arc.as_ref()),
            emit_cache_tags: false,
            defer_snap: true,
            ..ViewEnv::default()
        };
        let env_full = ViewEnv {
            hub_info: Some(&hub_info),
            models_val: Some(models_val.as_ref()),
            models_probed_here: Some(true),
            reg_keep: Some(&reg),
            mirrors: Some(&m),
            ..ViewEnv::default()
        };

        // 1. view.open (empty local) -> view.update (populated default offset-0 local) MUST HIT SidebarSnapCache
        let req_open = make_req("v1", "g1", "thread", "t0", json!({}));
        let p_open = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_open, env_def).unwrap();
        assert!(p_open.thread_entries.is_some(), "idle deferred view must emit zero-clone thread_entries");
        assert!(p_open.value["shown"]["thread"]["entries"].is_null(), "entries must be Null placeholder when deferred");
        let full_open = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_open, env_full).unwrap();
        assert_eq!(serde_json::to_string(&hydrate_presented(&p_open)).unwrap(), serde_json::to_string(&full_open).unwrap());

        let req_update = make_req("v1", "g1", "thread", "t0", p_open.value["local"].clone());
        let p_update = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_update, env_def).unwrap();
        assert_eq!(p_update.snap.as_ref().unwrap().id, p_open.snap.as_ref().unwrap().id,
            "view.open -> view.update with offset-0 local must HIT SidebarSnapCache");
        assert_eq!(p_update.thread_entries.as_ref().unwrap().base_id, p_open.thread_entries.as_ref().unwrap().base_id,
            "TimelineCache hit must preserve exact entries_id for O(1) view.delta skip");
        assert!(Arc::ptr_eq(&p_update.thread_entries.as_ref().unwrap().base, &p_open.thread_entries.as_ref().unwrap().base));
        let full_update = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_update, env_full).unwrap();
        assert_eq!(serde_json::to_string(&hydrate_presented(&p_update)).unwrap(), serde_json::to_string(&full_update).unwrap());

        // 2. Different viewId MUST HIT SidebarSnapCache AND patch local.native.sidebar.context.viewId identically!
        let req_v2 = make_req("v2-second-window", "g1", "thread", "t0", json!({}));
        let p_v2 = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_v2, env_def).unwrap();
        assert_eq!(p_v2.snap.as_ref().unwrap().id, p_open.snap.as_ref().unwrap().id,
            "different viewId must HIT SidebarSnapCache");
        let full_v2 = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_v2, env_full).unwrap();
        assert_eq!(serde_json::to_string(&hydrate_presented(&p_v2)).unwrap(), serde_json::to_string(&full_v2).unwrap(),
            "patched local.viewId on SidebarSnap HIT must match uncached byte-for-byte");

        // 3. Different generation MUST HIT Tier 2.5 SidebarCoreCache (sharing exact Arc<CoreFields> with zero clones!)
        let req_gen2 = make_req("v3", "g2", "thread", "t0", json!({}));
        let p_gen2 = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_gen2, env_def).unwrap();
        assert_ne!(p_gen2.snap.as_ref().unwrap().id, p_open.snap.as_ref().unwrap().id, "generation bump creates new SnapFields");
        assert!(Arc::ptr_eq(
            p_gen2.snap.as_ref().unwrap().core.as_ref().unwrap(),
            p_open.snap.as_ref().unwrap().core.as_ref().unwrap(),
        ), "generation bump must HIT Tier 2.5 SidebarCoreCache and share exact Arc<CoreFields>");
        let full_gen2 = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_gen2, env_full).unwrap();
        assert_eq!(serde_json::to_string(&hydrate_presented(&p_gen2)).unwrap(), serde_json::to_string(&full_gen2).unwrap(),
            "SidebarCoreCache HIT must match uncached byte-for-byte");

        // 4. Running thread always has just the working indicator after the cached history
        st.apply(&json!({"$":"TurnChanged","thread":"t0","state":"running","at":base_s - 5}));
        let mut wk_r = WorldKey::of(&st, &far_vec, &m, &reg);
        wk_r.roots_gen = 0; wk_r.hw_gen = 0;
        let env_r = ViewEnv { world_key: Some(&wk_r), ..env_def };
        let p_run1 = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_update, env_r).unwrap();
        let p_run2 = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_update, env_r).unwrap();
        assert!(p_run1.thread_entries.is_some() && p_run2.thread_entries.is_some());
        assert_eq!(p_run1.thread_entries.as_ref().unwrap().base_id, p_run2.thread_entries.as_ref().unwrap().base_id);
        let full_run = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_update, env_full).unwrap();
        assert_eq!(serde_json::to_string(&hydrate_presented(&p_run1)).unwrap(), serde_json::to_string(&full_run).unwrap());

        let mut req_stream = req_update.clone();
        req_stream["liveText"] = json!("Streaming **live** chunk...");
        let p_stream = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_stream, env_r).unwrap();
        let te_stream = p_stream.thread_entries.as_ref().expect("running views must use zero-clone DeferredEntries");
        assert_eq!(te_stream.base_id, p_run1.thread_entries.as_ref().unwrap().base_id);
        assert_eq!(te_stream.tail.len(), 1);
        assert_eq!(te_stream.tail[0]["id"], "@working:t0");
        assert!(Arc::ptr_eq(&te_stream.base, &p_run1.thread_entries.as_ref().unwrap().base));
        let full_stream = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_stream, env_full).unwrap();
        assert_eq!(serde_json::to_string(&hydrate_presented(&p_stream)).unwrap(), serde_json::to_string(&full_stream).unwrap());

        // 5. Focused before/after benchmark (30 iters)
        st.apply(&json!({"$":"TurnChanged","thread":"t0","state":"completed","at":base_s - 1}));
        let mut wk_b = WorldKey::of(&st, &far_vec, &m, &reg);
        wk_b.roots_gen = 0; wk_b.hw_gen = 0;
        let env_b = ViewEnv { world_key: Some(&wk_b), ..env_def };
        let base_def = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_open, env_b).unwrap();
        let base_full = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_open, env_full).unwrap();
        let mut req_u2 = make_req("v1", "g1", "thread", "t0", base_def.value["local"].clone());
        req_u2["session"]["drafts"]["t0"] = json!("typing");

        let iters = 30u32;
        let mut d_old_tl_delta = std::time::Duration::ZERO;
        let mut d_new_tl_delta = std::time::Duration::ZERO;
        let mut d_old_gen_miss = std::time::Duration::ZERO;
        let mut d_new_core_hit = std::time::Duration::ZERO;

        for i in 0..iters {
            // Before: cloned timeline entries + full delta::diff
            let t = std::time::Instant::now();
            let full_next = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_u2, env_full).unwrap();
            let ops_f = crate::delta::diff(&base_full, &full_next).unwrap();
            std::hint::black_box(ops_f);
            d_old_tl_delta += t.elapsed();

            // After: zero-clone TimelineCache + SidebarSnapCache HIT + O(1) delta::diff_with_snaps
            let t = std::time::Instant::now();
            let def_next = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_u2, env_b).unwrap();
            let ctx = crate::delta::SnapDiffCtx {
                old_snap: base_def.snap.as_deref(),
                new_snap: def_next.snap.as_deref(),
                old_bots_in_body: base_def.snap_bots_in_body,
                new_bots_in_body: def_next.snap_bots_in_body,
                skip_inv: true,
                old_picker_agents: base_def.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_picker_agents: def_next.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_thread_entries: base_def.thread_entries.as_ref(),
                new_thread_entries: def_next.thread_entries.as_ref(),
                old_viewer_mech: base_def.viewer_mech.as_ref(),
                new_viewer_mech: def_next.viewer_mech.as_ref(),
                old_project_page: base_def.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_project_page: def_next.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_window: None, new_window: None,
            };
            let ops_s = crate::delta::diff_with_snaps(&base_def.value, &def_next.value, &ctx).unwrap();
            std::hint::black_box(ops_s);
            d_new_tl_delta += t.elapsed();

            // Generation bump: Before (no SidebarCoreCache) vs After (SidebarCoreCache HIT)
            let req_g = make_req("v-g", &format!("gen-{i}"), "thread", "t0", json!({}));
            let t = std::time::Instant::now();
            let _ = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_g, ViewEnv {
                hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true),
                cached_merged: Some(cm_arc.as_ref()), ..ViewEnv::default()
            }).unwrap();
            d_old_gen_miss += t.elapsed();

            let t = std::time::Instant::now();
            let p_g = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_g, env_b).unwrap();
            std::hint::black_box(p_g);
            d_new_core_hit += t.elapsed();
        }
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "PERF_TIMELINE_SIDEBAR_BENCH (1200 threads, 64 rich entries): \
             update+delta full={:.2}ms -> deferred_o1={:.2}ms ({:.1}x) | \
             gen_bump uncached={:.2}ms -> core_hit={:.2}ms ({:.1}x)",
            ms(d_old_tl_delta), ms(d_new_tl_delta), d_old_tl_delta.as_secs_f64() / d_new_tl_delta.as_secs_f64().max(1e-9),
            ms(d_old_gen_miss), ms(d_new_core_hit), d_old_gen_miss.as_secs_f64() / d_new_core_hit.as_secs_f64().max(1e-9),
        );
    }

    #[test]
    fn defer_snap_zero_clone_invariant_order_valid_until_and_setting_affects_sidebar() {
        let mut st = State::new();
        st.lean = true;
        let base_s: u64 = 1_780_000_000;
        let base_ms: u64 = base_s * 1000;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Board","root":"/home/user/board","at":base_s - 7200}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Main thread","provider":"claude","model":"opus","at":base_s - 3600}));
        st.apply(&json!({"$":"ThreadCreated","id":"tb","project":"p1","title":"Bot chat","provider":"claude","model":"opus","at":base_s - 3600}));
        st.apply(&json!({"$":"BotSet","id":"b1","name":"Alex","thread":"tb","look":1,"color":"blue","about":"helper","at":base_s - 3600}));
        st.apply(&json!({"$":"RoomSet","id":"r1","name":"lab","members":["b1"],"at":base_s - 3600}));
        // Historical delivered order + active order far from any day/due boundary: must NOT force valid_until = now + 1
        st.apply(&json!({"$":"SettingSet","key":"order.state.t1","value":format!("delivered|{}", base_s - 10 * 86400 - 500),"at":base_s - 500}));
        st.apply(&json!({"$":"SettingSet","key":"order.wait.t1","value":"1","at":base_s - 500}));

        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let m = crate::mirror::Mirrors::default();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let (j, cm_arc) = {
            let (j, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
            let cm = Arc::new(super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec));
            (j, cm)
        };
        let un = Unified { far: &j.far, marks: &marks, here: "laptop", rows: &j.rows };
        let hub_info = json!({"models":"{}","modelsProbedHere":true});
        let models_val = Arc::new(json!({}));
        let cache = std::sync::Mutex::new(RecentCache::default());

        let make_req = |view_id: &str, gen_s: &str, bot_page: Value| {
            let mut r = json!({
                "target": {"kind": if bot_page.is_object() { "bot" } else { "thread" }, "id": if bot_page.is_object() { "b1" } else { "t1" }},
                "nativeSidebar": 1,
                "nativeKey": "00112233445566778899aabbccddeeff",
                "hub": "h",
                "generation": gen_s,
                "epoch": "e1",
                "viewId": view_id,
                "revision": st.seq,
                "now": base_ms,
                "noOverlay": true,
                "viewDelta": {"version": 1},
                "session": {"rid": 1, "open": {}, "drafts": {}},
                "local": {},
                "window": {"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0},
                "page": {"thread": if bot_page.is_object() { "tb" } else { "t1" }, "rows": []},
            });
            if bot_page.is_object() {
                r["botPage"] = bot_page;
            }
            r
        };
        let hydrate = |pr: &crate::presenter::Presented| -> Value {
            let mut v = pr.value.clone();
            if let Some(sm) = v.get_mut("shown").and_then(Value::as_object_mut) {
                if let Some(sf) = &pr.snap {
                    hydrate_shown_in_place(sm, sf, pr.snap_bots_in_body);
                }
                if let Some((_, pa)) = &pr.picker_agents {
                    hydrate_picker_agents_in_place(sm, pa);
                }
                if let Some(te) = &pr.thread_entries {
                    hydrate_thread_entries_in_place(sm, te);
                }
                if let Some(vm) = &pr.viewer_mech {
                    hydrate_viewer_mech_in_place(sm, vm);
                }
                if let Some((_, pp)) = &pr.project_page {
                    hydrate_project_page_in_place(sm, pp.as_ref());
                }
            }
            v
        };
        let assert_all_deferred_null = |pr: &crate::presenter::Presented, allow_bots: bool, ctx: &str| {
            assert!(pr.snap.is_some(), "{ctx}: snap must be populated");
            let sm = pr.value["shown"].as_object().unwrap();
            for &k in SNAP_SHOWN_KEYS {
                if allow_bots && k == "bots" {
                    assert!(sm.get("bots").is_some_and(Value::is_array), "{ctx}: bots must be inline for bot_page");
                    continue;
                }
                if let Some(val) = sm.get(k) {
                    assert!(val.is_null(), "{ctx}: shown[{k}] must be Value::Null under defer_snap, got {val}");
                }
            }
        };

        let mut wk = WorldKey::of(&st, &far_vec, &m, &reg);
        wk.roots_gen = 0; wk.hw_gen = 0;
        let env_def = ViewEnv {
            hub_info: Some(&hub_info),
            models_val: Some(models_val.as_ref()),
            models_probed_here: Some(true),
            cache: Some(&cache),
            world_key: Some(&wk),
            reg_keep: Some(&reg),
            cached_merged: Some(cm_arc.as_ref()),
            defer_snap: true,
            ..ViewEnv::default()
        };
        let env_full = ViewEnv { cache: None, world_key: None, defer_snap: false, ..env_def };

        // 1. SidebarSnapCache MISS + SidebarCoreCache population (zero-clone invariant + exact parity)
        let req1 = make_req("v1", "g1", Value::Null);
        let p_miss = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req1, env_def).unwrap();
        assert_all_deferred_null(&p_miss, false, "snap miss + core populate");
        let full1 = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req1, env_full).unwrap();
        assert_eq!(serde_json::to_string(&hydrate(&p_miss)).unwrap(), serde_json::to_string(&full1).unwrap(), "snap miss parity");

        // Verify valid_until was NOT capped to now + 1 despite order.state.* and order.wait.*
        {
            let guard = cache.lock().unwrap();
            let snap = guard.sidebar.last().unwrap();
            assert!(
                snap.valid_until > base_s + 1,
                "historical order.state.*/order.wait.* must not cap valid_until to now+1 (got {} vs now={})",
                snap.valid_until,
                base_s
            );
        }

        // 2. SidebarSnapCache MISS + SidebarCoreCache HIT (new generation)
        let req2 = make_req("v2", "g2", Value::Null);
        let p_core_hit = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req2, env_def).unwrap();
        assert_all_deferred_null(&p_core_hit, false, "snap miss + core hit");
        let full2 = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req2, env_full).unwrap();
        assert_eq!(serde_json::to_string(&hydrate(&p_core_hit)).unwrap(), serde_json::to_string(&full2).unwrap(), "core hit parity");

        // 3. SidebarSnapCache HIT
        let p_snap_hit = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req1, env_def).unwrap();
        assert_all_deferred_null(&p_snap_hit, false, "snap hit");
        assert_eq!(serde_json::to_string(&hydrate(&p_snap_hit)).unwrap(), serde_json::to_string(&full1).unwrap(), "snap hit parity");

        // 4. bot_page.is_object() keeps bots inline while deferring all other SNAP_SHOWN_KEYS
        let req_bot = make_req("v3", "g3", json!({"id": "b1", "chat": "tb", "tab": "chat"}));
        let p_bot = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_bot, env_def).unwrap();
        assert!(p_bot.snap_bots_in_body);
        assert_all_deferred_null(&p_bot, true, "bot_page defer_snap");
        let full_bot = recent_unified_with_merged_env(&st, &far_vec, &un, None, &req_bot, env_full).unwrap();
        assert_eq!(serde_json::to_string(&hydrate(&p_bot)).unwrap(), serde_json::to_string(&full_bot).unwrap(), "bot_page parity");

        // 5. setting_affects_sidebar correctness: all sidebar-read settings MUST return true
        for k in [
            "sidebar.pin.p1", "sidebar.visit.p1", "sidebar.wait.p1", "sidebar.swept",
            "sidebar.hide.t1", "sidebar.group.of.p1", "sidebar.folder.of.t1", "sidebar.cut.t1",
            "sidebar.pagehost.t1", "sidebar.looked.t1", "sidebar.read.t1", "sidebar.view",
            "project.link.p1", "project.pick.p1", "project.color.p1", "project.icon.p1",
            "home.at", "home.moving", "alwayson.boat", "uber.bot",
            "bg.t1", "watch.t1", "liveness.t1", "carry.wait.t1", "auth.wait.t1",
            "order.wait.t1", "order.state.t1", "secret.ask.k1", "provider.resume.t1",
            "launch.t1", "thread.parent.t1", "thread.tree.t1", "summary.t1",
            "mail.private.owner.t1", "room.member.r1.thread:t1", "swarm.need.r1",
            "autosettle.output.t1",
        ] {
            assert!(crate::state::setting_affects_sidebar(k), "sidebar-read setting {k} must NOT be skipped");
        }

        // 6. Newly added non-sidebar prefixes must NOT bump sidebar_rev or invalidate SidebarSnapCache
        let rev_before = st.sidebar_rev;
        for (i, k) in [
            "turn.last.t1", "turn.speed.t1", "turn.tier.t1", "turn.models.t1", "turn.dur.t1",
            "ckpt.t1", "allowance.claude", "bot.space.b1", "bot.recall.b1", "bot.routine.b1",
            "mail.done.m1", "mail.seen.m1", "viewer.mech", "kicad.main.t1", "fab.quote.p1",
            "diff.base.t1", "git.head.p1", "preview.url.t1", "terminal.cwd.t1",
            "quota.paused.t1", "budget.paused.t1", "device.d1", "peer.ver.p1", "presence.m1",
        ].iter().enumerate() {
            assert!(!crate::state::setting_affects_sidebar(k), "non-sidebar setting {k} should be skipped");
            st.apply(&json!({"$":"SettingSet","key":k,"value":format!("v{i}"),"at":base_s + 1}));
        }
        assert_eq!(st.sidebar_rev, rev_before, "non-sidebar settings must not bump sidebar_rev");
        let mut wk_after = WorldKey::of(&st, &far_vec, &m, &reg);
        wk_after.roots_gen = 0; wk_after.hw_gen = 0;
        assert_eq!(wk_after, wk, "WorldKey must remain unchanged across non-sidebar settings");
    }

    /// 9k-thread / 90-project / 110k-settings scale microbenchmark for `CachedMerged::hydrate`,
    /// `present.sections`, `present.sidebar.plan`, `present.timeline` (idle and posted reply delta),
    /// and `present.unified` (SidebarSnapCache miss).
    #[test]
    fn perf_9k_sections_sidebar_timeline_bench() {
        super::super::thread::clear_timeline_cache_for_test();
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        // 90 projects x 100 threads = 9,000 threads + ~108,000 settings
        for p in 0..90usize {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p}"),"root":format!("/work/p{p}"),"at":base_s - 86400 * 30 - p as u64}));
            for j in 0..100usize {
                let idx = p * 100 + j;
                let tid = format!("t{idx}");
                let act = if j < 3 {
                    base_s - 300 - (idx as u64 % 200)
                } else if j < 10 {
                    base_s - 86400 - (idx as u64 % 3600)
                } else {
                    base_s - 86400 * 20 - (idx as u64 % 86400)
                };
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {p}-{j}"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":act}));
                if j >= 5 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":act + 10}));
                } else if j == 0 && p < 3 {
                    st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":act + 5}));
                } else if j == 1 && p < 2 {
                    st.apply(&json!({"$":"AskOpened","id":format!("ask-{idx}"),"thread":tid,"kind":"question","tool":"ask_user","detail":"Choose","options":"[]","at":act + 5}));
                }
                for k in 0..12usize {
                    let key = match k {
                        0 => format!("tok.t.{tid}"),
                        1 => format!("usage.{tid}"),
                        2 => format!("turn.last.{tid}"),
                        3 => format!("autosettle.output.{tid}"),
                        4 => format!("autosettle.read.{tid}"),
                        5 => format!("effort.{tid}"),
                        6 => format!("summary.{tid}"),
                        7 => format!("turn.speed.{tid}"),
                        8 => format!("turn.dur.{tid}"),
                        9 => format!("ckpt.{tid}"),
                        10 => format!("told.{tid}"),
                        _ => format!("seen.{tid}"),
                    };
                    st.settings.insert(key, "1".into());
                }
            }
        }
        // Add a few live & ended swarms
        for s_i in 0..3usize {
            let rid = format!("sw-{s_i}");
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Swarm {s_i}"),"kind":"swarm","project":format!("p{s_i}"),"state":if s_i == 0 { "active" } else { "done" },"members":format!("thread:t{}\nthread:t{}", s_i * 100 + 2, s_i * 100 + 3),"at":base_s - 100}));
        }
        let m = crate::mirror::Mirrors::default();
        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let (j_arc, cm_arc) = {
            let (j, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
            let cm = Arc::new(super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec));
            (Arc::new(j), cm)
        };
        let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };
        let hub_info = json!({"models": r#"{"claude":["claude-sonnet-4-5","claude-opus-4-6"],"codex":["gpt-5.4"]}"#, "modelsProbedHere": true});
        let models_val: Arc<Value> = Arc::new(serde_json::from_str(hub_info["models"].as_str().unwrap()).unwrap());

        // 1. CachedMerged::hydrate
        let iters = 20usize;
        let t0 = std::time::Instant::now();
        let mut last_rows = Vec::new();
        for _ in 0..iters {
            last_rows = cm_arc.hydrate(&st, &far_vec);
        }
        let hydrate_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 2. present.sections (with cached_jump vs full)
        let open_set = std::collections::HashSet::new();
        let c = super::super::sections::Ctx { hub: "h", now: base_s, selected: "t0", open: &open_set, query: "" };
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = super::super::sections::build_and_jump_cached_with_groups(&st, &last_rows, &Value::Null, &c, Some(Value::Null), Some(Value::Null));
        }
        let sections_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = super::super::sections::build_and_jump_cached_with_groups(&st, &last_rows, &Value::Null, &c, None, None);
        }
        let sections_jump_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 3. present.sidebar.plan
        let sopts = crate::sidebar::Opts {
            hub: "h",
            selected: "t0",
            open: &open_set,
            query: "",
            now: base_s,
            older_open: false,
        };
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = crate::sidebar::plan(&st, &sopts);
        }
        let plan_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 4. present.timeline (200 rich entries: idle hit vs posted reply + delta)
        let page_rows: Vec<Value> = (0..200usize).map(|i| {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let text = format!(
                "### Step {i}\n\nChecking **performance** of `present.timeline` on item {i}.\n\n\
                 - bullet one with `code_span_{i}`\n- bullet two with *emphasis*\n\n\
                 ```rust\nfn step_{i}(x: u64) -> u64 {{ x.wrapping_add({i}) }}\n```"
            );
            json!({"kind":"msg","thread":"t0","id":format!("m{i}"),"role":role,"text":text,"at":(base_s - 2000 + i as u64) * 1000})
        }).collect();
        let req_idle = json!({
            "nativeSidebar": 1, "hub": "h", "generation": "g1", "epoch": "e1",
            "viewId": "v1", "nativeKey": "00112233445566778899aabbccddeeff",
            "target": {"kind": "thread", "id": "t0"}, "noOverlay": true,
            "now": base_s * 1000, "local": {},
            "session": {"sel": "t0", "open": {}, "drafts": {}},
            "window": {"remaining": 0}, "page": {"thread": "t0", "rows": page_rows}
        });
        let models_txt = hub_info["models"].as_str();
        // Warm TimelineCache
        let _ = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t0", &req_idle, &req_idle["session"], &hub_info, models_txt, "", true, true,
        ).unwrap();
        let tl_iters = 50usize;
        let t0 = std::time::Instant::now();
        for _ in 0..tl_iters {
            let _ = super::super::thread::thread_object_checked_with_models_defer(
                &st, "h", "t0", &req_idle, &req_idle["session"], &hub_info, models_txt, "", true, true,
            ).unwrap();
        }
        let tl_idle_ms = t0.elapsed().as_secs_f64() * 1000.0 / tl_iters as f64;

        // Measure a posted block appearing during a turn, including deferred vs inline delta parity.
        let req_s1 = req_idle.clone();
        let mut req_s2 = req_idle.clone();
        req_s2["page"]["rows"].as_array_mut().unwrap().insert(0,
            json!([201, 201, "posted", "t0", "", "msg", "assistant", "", "Complete **response** with `code` and #123", base_s]));
        let (s1_obj, s1_pa, s1_de, s1_vm) = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t0", &req_s1, &req_s1["session"], &hub_info, models_txt, "", true, true,
        ).unwrap();
        let (s2_obj, s2_pa, s2_de, s2_vm) = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t0", &req_s2, &req_s2["session"], &hub_info, models_txt, "", true, true,
        ).unwrap();
        let (s1_full_obj, _, _, _) = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t0", &req_s1, &req_s1["session"], &hub_info, models_txt, "", false, false,
        ).unwrap();
        let (s2_full_obj, _, _, _) = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t0", &req_s2, &req_s2["session"], &hub_info, models_txt, "", false, false,
        ).unwrap();
        let s1_def_wrap = json!({"shown":{"thread":s1_obj}});
        let s2_def_wrap = json!({"shown":{"thread":s2_obj}});
        let s1_full_wrap = json!({"shown":{"thread":s1_full_obj}});
        let s2_full_wrap = json!({"shown":{"thread":s2_full_obj}});
        let s_ctx = crate::delta::SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: s1_pa.as_ref().map(|(id, v)| (*id, v.as_ref())),
            new_picker_agents: s2_pa.as_ref().map(|(id, v)| (*id, v.as_ref())),
            old_thread_entries: s1_de.as_ref(),
            new_thread_entries: s2_de.as_ref(),
            old_viewer_mech: s1_vm.as_ref(),
            new_viewer_mech: s2_vm.as_ref(),
            old_project_page: None,
            new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_def = crate::delta::diff_with_snaps(&s1_def_wrap, &s2_def_wrap, &s_ctx).unwrap();
        let ops_full = crate::delta::diff(&s1_full_wrap, &s2_full_wrap).unwrap();
        assert_ne!(s1_full_wrap, s2_full_wrap, "posting a reply changes the picture");
        assert_eq!(ops_def, ops_full, "DeferredEntries reply delta must match full inline delta");
        assert_eq!(crate::delta::apply(&ops_def, &s1_full_wrap), s2_full_wrap);

        let t0 = std::time::Instant::now();
        for _ in 0..tl_iters {
            let (o2, pa2, de2, vm2) = super::super::thread::thread_object_checked_with_models_defer(
                &st, "h", "t0", &req_s2, &req_s2["session"], &hub_info, models_txt, "", true, true,
            ).unwrap();
            let w2 = json!({"shown":{"thread":o2}});
            let ctx = crate::delta::SnapDiffCtx {
                old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
                old_picker_agents: s1_pa.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_picker_agents: pa2.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_thread_entries: s1_de.as_ref(),
                new_thread_entries: de2.as_ref(),
                old_viewer_mech: s1_vm.as_ref(),
                new_viewer_mech: vm2.as_ref(),
                old_project_page: None,
                new_project_page: None,
                old_window: None, new_window: None,
            };
            let _ = crate::delta::diff_with_snaps(&s1_def_wrap, &w2, &ctx).unwrap();
        }
        let tl_stream_def_ms = t0.elapsed().as_secs_f64() * 1000.0 / tl_iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..tl_iters {
            let (o2, _, _, _) = super::super::thread::thread_object_checked_with_models_defer(
                &st, "h", "t0", &req_s2, &req_s2["session"], &hub_info, models_txt, "", false, false,
            ).unwrap();
            let w2 = json!({"shown":{"thread":o2}});
            let _ = crate::delta::diff(&s1_full_wrap, &w2).unwrap();
        }
        let tl_stream_full_ms = t0.elapsed().as_secs_f64() * 1000.0 / tl_iters as f64;

        // 5. present.unified on SidebarSnapCache miss (JoinKey hit + TimelineCache hit)
        let cache = std::sync::Mutex::new(RecentCache::default());
        // Warmup
        {
            let mut wk = WorldKey::of(&st, &far_vec, &m, &reg);
            wk.roots_gen = 0; wk.hw_gen = 0;
            let env = ViewEnv {
                hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true),
                cache: Some(&cache), world_key: Some(&wk), reg_keep: Some(&reg), mirrors: Some(&m),
                cached_merged: Some(cm_arc.as_ref()), emit_cache_tags: false, defer_snap: true, ..ViewEnv::default()
            };
            let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_idle, env).unwrap();
        }
        let t0 = std::time::Instant::now();
        for i in 0..10usize {
            let mut wk = WorldKey::of(&st, &far_vec, &m, &reg);
            wk.st.sidebar_rev = wk.st.sidebar_rev.wrapping_add(i as u64 + 1);
            wk.roots_gen = 0; wk.hw_gen = 0;
            let env = ViewEnv {
                hub_info: Some(&hub_info),
                models_val: Some(models_val.as_ref()),
                models_probed_here: Some(true),
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg),
                mirrors: Some(&m),
                cached_merged: Some(cm_arc.as_ref()),
                emit_cache_tags: false,
                defer_snap: true,
                ..ViewEnv::default()
            };
            let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_idle, env).unwrap();
        }
        let unified_miss_ms = t0.elapsed().as_secs_f64() * 1000.0 / 10.0;

        eprintln!(
            "PERF_9K_BENCH (9000 threads, 90 projects, {} settings, 200 rich entries): hydrate={:.3}ms | sections={:.3}ms | sections+jump={:.3}ms | sidebar.plan={:.3}ms | timeline.idle={:.3}ms | reply+delta: full={:.3}ms -> deferred={:.3}ms ({:.1}x) | unified.miss={:.3}ms",
            st.settings.len(), hydrate_ms, sections_ms, sections_jump_ms, plan_ms, tl_idle_ms, tl_stream_full_ms, tl_stream_def_ms, tl_stream_full_ms / tl_stream_def_ms.max(0.001), unified_miss_ms
        );
    }

    #[test]
    fn sidebar_rev_skips_noops_and_run_hidden_events_with_exact_parity() {
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/work/p1","at":base_s - 100}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Visible","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":base_s - 50}));
        // Hidden threads: mailroom run + RunSet thread + mailcoord private thread
        st.apply(&json!({"$":"ThreadCreated","id":"run-1","project":"p1","title":"Mail run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 40}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-run","project":"p1","title":"Bot run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 40}));
        st.apply(&json!({"$":"RunSet","thread":"t-run","bot":"b1","conv":"routine:daily","mail":"m1","at":base_s - 39}));
        st.apply(&json!({"$":"UberSet","bot":"uber1","uid":"u1","at":base_s - 38}));
        st.apply(&json!({"$":"ThreadCreated","id":"mailcoord-uber1-1","project":"p1","title":"Private","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 37}));
        st.apply(&json!({"$":"SettingSet","key":"mail.private.owner.mailcoord-uber1-1","value":"uber1","at":base_s - 36}));

        assert!(st.run_hidden("run-1"));
        assert!(st.run_hidden("t-run"));
        assert!(st.run_hidden("mailcoord-uber1-1"));
        assert!(!st.run_hidden("t1"));

        // 1. No-op SettingSet (same value or removing absent key) must NOT bump sidebar_rev / join_rev / ref_rev
        st.apply(&json!({"$":"SettingSet","key":"sidebar.pin.p1","value":"100","at":base_s}));
        let (sr, jr, rr) = (st.sidebar_rev, st.join_rev, st.ref_rev);
        st.apply(&json!({"$":"SettingSet","key":"sidebar.pin.p1","value":"100","at":base_s + 1}));
        assert_eq!((st.sidebar_rev, st.join_rev, st.ref_rev), (sr, jr, rr), "no-op SettingSet must not bump revs");
        st.apply(&json!({"$":"SettingSet","key":"summary.t1","value":"hello","at":base_s + 2}));
        let (sr2, jr2, rr2) = (st.sidebar_rev, st.join_rev, st.ref_rev);
        assert!(sr2 > sr && rr2 > rr);
        st.apply(&json!({"$":"SettingSet","key":"summary.t1","value":"hello","at":base_s + 3}));
        assert_eq!((st.sidebar_rev, st.join_rev, st.ref_rev), (sr2, jr2, rr2), "no-op summary SettingSet must not bump revs");

        // 2. MessagePosted & TurnChanged & PendingChanged on run_hidden threads must NOT bump sidebar_rev
        let sr = st.sidebar_rev;
        for hidden_id in ["run-1", "t-run", "mailcoord-uber1-1"] {
            st.apply(&json!({"$":"MessagePosted","thread":hidden_id,"msg":format!("m-{hidden_id}"),"role":"assistant","text":"internal","at":base_s + 10}));
            st.apply(&json!({"$":"TurnChanged","thread":hidden_id,"state":"running","at":base_s + 11}));
            st.apply(&json!({"$":"TurnChanged","thread":hidden_id,"state":"completed","at":base_s + 12}));
            st.apply(&json!({"$":"PendingChanged","thread":hidden_id,"count":1,"at":base_s + 13}));
        }
        assert_eq!(st.sidebar_rev, sr, "run_hidden thread events must not bump sidebar_rev");

        // 3. TurnChanged no-op (same state & activity <= current) on visible thread must NOT bump sidebar_rev
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"completed","at":base_s + 20}));
        let sr_tc = st.sidebar_rev;
        assert!(sr_tc > sr, "real TurnChanged on visible thread must bump sidebar_rev");
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"completed","at":base_s + 20}));
        assert_eq!(st.sidebar_rev, sr_tc, "no-op TurnChanged must not bump sidebar_rev");
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"completed","at":base_s + 25}));
        assert!(st.sidebar_rev > sr_tc, "TurnChanged advancing activity must bump sidebar_rev");

        // 4. PendingChanged no-op on visible thread must NOT bump sidebar_rev; change MUST
        let sr_p = st.sidebar_rev;
        st.apply(&json!({"$":"PendingChanged","thread":"t1","count":0,"at":base_s + 26}));
        assert_eq!(st.sidebar_rev, sr_p, "no-op PendingChanged must not bump sidebar_rev");
        st.apply(&json!({"$":"PendingChanged","thread":"t1","count":1,"at":base_s + 27}));
        assert!(st.sidebar_rev > sr_p, "real PendingChanged must bump sidebar_rev");

        // 5. Newly added NON_SIDEBAR_PREFIXES must not bump sidebar_rev
        let sr_ns = st.sidebar_rev;
        for (i, k) in [
            "ride.t1", "ridden.t1", "wait.t1", "effort.t1", "speed.t1", "autosettle.seed.t1", "title.person.t1",
            "ask.sel.t1", "plan.once.t1", "plan.ask.once.t1", "limit.claude.t1",
            "skills.agents.p1", "mcp.servers",
        ].iter().enumerate() {
            assert!(!crate::state::setting_affects_sidebar(k), "{k} should be skipped");
            st.apply(&json!({"$":"SettingSet","key":k,"value":format!("val-{i}"),"at":base_s + 30}));
        }
        assert_eq!(st.sidebar_rev, sr_ns, "new non-sidebar prefixes must not bump sidebar_rev");
    }

    #[test]
    fn sidebar_rev_skips_room_heard_autosettle_quiet_liveness_heartbeats_and_hidden_outputs_with_parity() {
        super::super::thread::clear_timeline_cache_for_test();
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/work/p1","at":base_s - 86400 * 30}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Visible","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":base_s - 100}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-old-settled","project":"p1","title":"Old Settled","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":base_s - 86400 * 25}));
        st.apply(&json!({"$":"ThreadSettled","id":"t-old-settled","manual":true,"at":base_s - 259_150}));
        st.apply(&json!({"$":"ThreadCreated","id":"run-1","project":"p1","title":"Mail run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 40}));
        st.apply(&json!({"$":"BotSet","id":"b1","name":"Bub","thread":"t-bot","at":base_s - 100}));
        st.apply(&json!({"$":"RoomSet","id":"r-plain","name":"General","kind":"","members":"person\nb1","at":base_s - 100}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-sw","project":"p1","title":"Swarm member","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":base_s - 100}));
        st.apply(&json!({"$":"RoomSet","id":"r-sw","name":"Swarm","kind":"swarm","project":"p1","state":"active","members":"thread:t-sw","at":base_s - 100}));

        // 1. room.heard.* and autosettle.quiet.* must NOT bump sidebar_rev
        let sr = st.sidebar_rev;
        st.apply(&json!({"$":"SettingSet","key":"room.heard.r-sw.t1","value":"m42","at":base_s}));
        st.apply(&json!({"$":"SettingSet","key":"autosettle.quiet.t1","value":base_s.to_string(),"at":base_s}));
        assert_eq!(st.sidebar_rev, sr, "room.heard.* and autosettle.quiet.* must not bump sidebar_rev");

        // 2. liveness.<visible>: non-stalled writes & reason churn on every tool call do NOT bump sidebar_rev;
        //    transitioning `stalled` (false->true or true->false) or changing `reason` WHILE stalled DO bump.
        st.apply(&json!({"$":"SettingSet","key":"liveness.t1","value":r#"{"last":100,"nudged":0,"stalled":false,"reported":false,"reason":"agent output"}"#,"at":base_s + 1}));
        st.apply(&json!({"$":"SettingSet","key":"liveness.t1","value":r#"{"last":120,"nudged":0,"stalled":false,"reported":false,"reason":"agent output"}"#,"at":base_s + 2}));
        st.apply(&json!({"$":"SettingSet","key":"liveness.t1","value":r#"{"last":140,"nudged":1,"stalled":false,"reported":false,"reason":"shell: cargo test"}"#,"at":base_s + 3}));
        st.apply(&json!({"$":"SettingSet","key":"liveness.t1","value":r#"{"last":160,"nudged":1,"stalled":false,"reported":false,"reason":"Read: src/main.rs"}"#,"at":base_s + 4}));
        assert_eq!(st.sidebar_rev, sr, "non-stalled liveness heartbeats and reason churn must not bump sidebar_rev");
        // Rendered sidebar JSON must be 100% identical before vs after non-stalled reason churn.
        let far_vec0: Vec<(String, &State)> = vec![];
        let far_map0: HashMap<String, String> = HashMap::new();
        let marks0: HashMap<String, Value> = HashMap::new();
        let rows0: HashMap<String, Value> = HashMap::new();
        let un0 = Unified { far: &far_map0, marks: &marks0, here: "laptop", rows: &rows0 };
        let req0 = json!({
            "nativeSidebar": 1, "hub": "h", "generation": "g1", "epoch": "e1",
            "viewId": "v1", "nativeKey": "00112233445566778899aabbccddeeff",
            "target": {"kind": "thread", "id": "t1"}, "noOverlay": true,
            "now": (base_s + 4) * 1000, "local": {},
            "session": {"sel": "t1", "open": {}, "drafts": {}},
            "window": {"remaining": 0}, "page": {"thread": "t1", "rows": []}
        });
        let snap_before = recent_unified_with_merged_env(&st, &far_vec0, &un0, None, &req0, ViewEnv::default()).unwrap();
        st.apply(&json!({"$":"SettingSet","key":"liveness.t1","value":r#"{"last":170,"nudged":1,"stalled":false,"reported":false,"reason":"edit_file: state/mod.rs"}"#,"at":base_s + 4}));
        assert_eq!(st.sidebar_rev, sr, "non-stalled reason change must not bump sidebar_rev");
        let snap_after = recent_unified_with_merged_env(&st, &far_vec0, &un0, None, &req0, ViewEnv::default()).unwrap();
        assert_eq!(snap_before, snap_after, "rendered sidebar JSON must be 100% identical when !stalled and reason changes");
        st.apply(&json!({"$":"SettingSet","key":"liveness.t1","value":r#"{"last":180,"nudged":1,"stalled":true,"reported":false,"reason":"running cargo test"}"#,"at":base_s + 5}));
        let sr_stalled = st.sidebar_rev;
        assert!(sr_stalled > sr, "liveness transitioning stalled false->true on visible thread must bump sidebar_rev");
        st.apply(&json!({"$":"SettingSet","key":"liveness.t1","value":r#"{"last":190,"nudged":1,"stalled":true,"reported":false,"reason":"still hung on cargo test"}"#,"at":base_s + 5}));
        let sr_stalled_reason = st.sidebar_rev;
        assert!(sr_stalled_reason > sr_stalled, "liveness reason change WHILE stalled must bump sidebar_rev");
        st.apply(&json!({"$":"SettingSet","key":"liveness.t1","value":r#"{"last":200,"nudged":1,"stalled":true,"reported":false,"reason":"still hung on cargo test"}"#,"at":base_s + 5}));
        assert_eq!(st.sidebar_rev, sr_stalled_reason, "liveness heartbeat WHILE stalled with unchanged reason must not bump sidebar_rev");
        let sr_stalled = sr_stalled_reason;

        // 3. liveness.<run_hidden>, autosettle.output.<run_hidden>, and autosettle.output.<swarm_member> must NOT bump sidebar_rev
        st.apply(&json!({"$":"SettingSet","key":"liveness.run-1","value":r#"{"last":100,"stalled":true,"reason":"stalled hidden"}"#,"at":base_s + 6}));
        st.apply(&json!({"$":"SettingSet","key":"autosettle.output.run-1","value":"m99","at":base_s + 6}));
        st.apply(&json!({"$":"SettingSet","key":"autosettle.output.t-sw","value":"m99","at":base_s + 6}));
        assert_eq!(st.sidebar_rev, sr_stalled, "liveness and autosettle.output on run_hidden/swarm thread must not bump sidebar_rev");

        // 4. autosettle.output.<visible> MUST bump sidebar_rev when unread flips false->true,
        //    and MUST NOT bump when already unread (m100 -> m101); autosettle.read matching output MUST bump when unread flips true->false.
        st.apply(&json!({"$":"SettingSet","key":"autosettle.output.t1","value":"m100","at":base_s + 7}));
        let sr_out = st.sidebar_rev;
        assert!(sr_out > sr_stalled, "autosettle.output flipping unread false->true on visible thread must bump sidebar_rev");
        st.apply(&json!({"$":"SettingSet","key":"autosettle.output.t1","value":"m101","at":base_s + 7}));
        assert_eq!(st.sidebar_rev, sr_out, "autosettle.output on already-unread thread must not bump sidebar_rev");
        st.apply(&json!({"$":"SettingSet","key":"autosettle.read.t1","value":"m100","at":base_s + 7}));
        assert_eq!(st.sidebar_rev, sr_out, "stale autosettle.read keeping unread=true must not bump sidebar_rev");
        st.apply(&json!({"$":"SettingSet","key":"autosettle.read.t1","value":"m101","at":base_s + 7}));
        let sr_out = st.sidebar_rev;
        assert!(sr_out > sr_stalled + 1, "autosettle.read flipping unread true->false must bump sidebar_rev");

        // 5. ModesSet and non-swarm non-bot RoomPosted must NOT bump sidebar_rev; swarm/bot RoomPosted MUST
        st.apply(&json!({"$":"ModesSet","id":"t1","model":"claude-opus-4-6","runtime":"auto","interaction":"plan","at":base_s + 8}));
        st.apply(&json!({"$":"RoomPosted","room":"r-plain","from":"person","text":"hi","at":base_s + 8}));
        assert_eq!(st.sidebar_rev, sr_out, "ModesSet and plain non-bot RoomPosted must not bump sidebar_rev");
        st.apply(&json!({"$":"RoomPosted","room":"r-sw","from":"person","text":"go","at":base_s + 9}));
        let sr_sw = st.sidebar_rev;
        assert!(sr_sw > sr_out, "RoomPosted on swarm room advancing last must bump sidebar_rev");
        st.apply(&json!({"$":"RoomPosted","room":"r-plain","from":"b1","text":"hi","at":base_s + 10}));
        assert!(st.sidebar_rev > sr_sw, "RoomPosted from bot advancing talked must bump sidebar_rev");

        // 6. sidebar_valid_until must catch recently settled_at on an otherwise ancient thread (via PebbleIndex::by_settled_at)
        let far_vec: Vec<(String, &State)> = vec![];
        let far_map: HashMap<String, String> = HashMap::new();
        let marks: HashMap<String, Value> = HashMap::new();
        let rows: HashMap<String, Value> = HashMap::new();
        let un = Unified { far: &far_map, marks: &marks, here: "laptop", rows: &rows };
        let vu = sidebar_valid_until(&st, &far_vec, &un, &json!({}), None, "h", base_s);
        // t-old-settled was settled at base_s - 259_150, so its 259_200 cutoff expires at base_s + 50 (< base_s + 60)
        assert_eq!(vu, base_s + 50, "sidebar_valid_until must cap at ancient thread's recent settled_at + 259_200");

        // 7. Running timeline stays unchanged across partial text updates
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":base_s + 11}));
        let hub_info = json!({"models": r#"{"claude":["claude-sonnet-4-5"]}"#, "modelsProbedHere": true});
        let req_base = json!({
            "nativeSidebar": 1, "hub": "h", "generation": "g1", "epoch": "e1",
            "viewId": "v1", "nativeKey": "00112233445566778899aabbccddeeff",
            "target": {"kind": "thread", "id": "t1"}, "noOverlay": true,
            "now": (base_s + 12) * 1000, "local": {},
            "session": {"sel": "t1", "open": {}, "drafts": {}},
            "window": {"remaining": 0}, "page": {"thread": "t1", "rows": []},
            "liveText": "## Heading\n\nStreaming **bold** and `code` with #42"
        });
        let (v1, _, _, _) = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t1", &req_base, &req_base["session"], &hub_info, hub_info["models"].as_str(), "", false, false,
        ).unwrap();
        let (v2, _, _, _) = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t1", &req_base, &req_base["session"], &hub_info, hub_info["models"].as_str(), "", false, false,
        ).unwrap();
        assert_eq!(v1["entries"], v2["entries"], "running timeline cache hit must match cold output");
        let mut req_changed = req_base.clone();
        req_changed["liveText"] = json!("## Heading\n\nStreaming **bold** and `code` with #42 and more!");
        let (v3, _, _, _) = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t1", &req_changed, &req_changed["session"], &hub_info, hub_info["models"].as_str(), "", false, false,
        ).unwrap();
        assert_eq!(v1["entries"], v3["entries"]);
        assert_eq!(v3["entries"][0]["id"], "@working:t1");
    }

    #[test]
    fn perf_9k_sidebar_hitrate_unified_and_timeline_bench() {
        super::super::thread::clear_timeline_cache_for_test();
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        // Live hub scale: 89 projects, 9,013 threads, ~112,210 settings, 11 bots, 146 rooms
        for p in 0..89usize {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p}"),"root":format!("/work/p{p}"),"at":base_s - 86400 * 30 - p as u64}));
            let n_th = if p < 24 { 102 } else { 101 };
            for j in 0..n_th {
                let idx = p * 102 + j;
                let tid = format!("t{idx}");
                let act = if j < 2 {
                    base_s - 300 - (idx as u64 % 200)
                } else if j < 6 {
                    base_s - 86400 - (idx as u64 % 3600)
                } else {
                    base_s - 86400 * 20 - (idx as u64 % 86400)
                };
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {p}-{j}"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":act}));
                if j >= 5 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":act + 10}));
                } else if j == 0 && p < 3 {
                    st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":act + 5}));
                }
                for k in 0..12usize {
                    let key = match k {
                        0 => format!("tok.t.{tid}"), 1 => format!("usage.{tid}"), 2 => format!("turn.last.{tid}"),
                        3 => format!("autosettle.output.{tid}"), 4 => format!("autosettle.read.{tid}"), 5 => format!("effort.{tid}"),
                        6 => format!("summary.{tid}"), 7 => format!("turn.speed.{tid}"), 8 => format!("turn.dur.{tid}"),
                        9 => format!("ckpt.{tid}"), 10 => format!("told.{tid}"), _ => format!("seen.{tid}"),
                    };
                    st.settings.insert(key, "1".into());
                }
            }
        }
        // Add hidden run threads, 11 bots, 146 rooms
        st.apply(&json!({"$":"ThreadCreated","id":"run-bg-1","project":"p0","title":"Mail run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 50}));
        for b in 0..11usize {
            let bt = format!("t-bot-{b}");
            st.apply(&json!({"$":"ThreadCreated","id":bt,"project":"p0","title":format!("Bot {b}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 200}));
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":bt,"at":base_s - 200}));
        }
        for r in 0..146usize {
            st.apply(&json!({"$":"RoomSet","id":format!("room-{r}"),"name":format!("Room {r}"),"kind":if r < 3 { "swarm" } else { "" },"project":"p0","state":if r == 0 { "active" } else { "done" },"members":"person","at":base_s - 200}));
        }

        // 1. SidebarSnapCache hit-rate simulation matching live event mix (1000 events):
        //    25% room.heard.*, 24% autosettle.quiet.*, 30% liveness.<tid> heartbeats, 15% autosettle.output.<hidden>,
        //    6% real visible sidebar mutations (TurnChanged / MessagePosted)
        let mut misses = 0usize;
        let mut prev_sr = st.sidebar_rev;
        st.apply(&json!({"$":"SettingSet","key":"liveness.t0","value":r#"{"last":100,"stalled":false,"reason":"agent output"}"#,"at":base_s}));
        prev_sr = st.sidebar_rev;
        for i in 0..1000usize {
            let at = base_s + i as u64 + 1;
            match i % 100 {
                0..=24 => { st.apply(&json!({"$":"SettingSet","key":format!("room.heard.room-0.t{}", i % 5),"value":format!("m{i}"),"at":at})); }
                25..=48 => { st.apply(&json!({"$":"SettingSet","key":format!("autosettle.quiet.t{}", i % 10),"value":at.to_string(),"at":at})); }
                49..=78 => { st.apply(&json!({"$":"SettingSet","key":"liveness.t0","value":format!(r#"{{"last":{at},"stalled":false,"reason":"agent output"}}"#),"at":at})); }
                79..=93 => { st.apply(&json!({"$":"SettingSet","key":"autosettle.output.run-bg-1","value":format!("m{i}"),"at":at})); }
                _ => { st.apply(&json!({"$":"TurnChanged","thread":"t0","state":"running","at":at})); }
            }
            if st.sidebar_rev != prev_sr {
                misses += 1;
                prev_sr = st.sidebar_rev;
            }
        }
        let hit_rate = (1000 - misses) as f64 / 10.0;
        assert!(hit_rate >= 93.0, "expected >= 93% sidebar_rev stability on realistic event mix, got {hit_rate:.1}% (misses={misses})");

        // 2. sidebar_valid_until benchmark (PebbleIndex vs full threads.values() scan)
        let m = crate::mirror::Mirrors::default();
        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let (j_arc, cm_arc) = {
            let (j, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
            let cm = Arc::new(super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec));
            (Arc::new(j), cm)
        };
        let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };
        let hub_info = json!({"models": r#"{"claude":["claude-sonnet-4-5","claude-opus-4-6"],"codex":["gpt-5.4"]}"#, "modelsProbedHere": true});
        let models_val: Arc<Value> = Arc::new(serde_json::from_str(hub_info["models"].as_str().unwrap()).unwrap());

        let vu_iters = 200usize;
        let t0 = std::time::Instant::now();
        let mut last_vu = 0u64;
        for _ in 0..vu_iters {
            last_vu = sidebar_valid_until(&st, &far_vec, &un, &json!({}), None, "h", base_s);
        }
        let vu_ms = t0.elapsed().as_secs_f64() * 1000.0 / vu_iters as f64;
        assert!(last_vu > base_s);

        // 3. present.unified HIT vs MISS benchmark at 9k scale
        let req = json!({
            "nativeSidebar": 1, "hub": "h", "generation": "g1", "epoch": "e1",
            "viewId": "v1", "nativeKey": "00112233445566778899aabbccddeeff",
            "target": {"kind": "thread", "id": "t0"}, "noOverlay": true,
            "now": base_s * 1000, "local": {},
            "session": {"sel": "t0", "open": {}, "drafts": {}},
            "window": {"remaining": 0}, "page": {"thread": "t0", "rows": []}
        });
        let cache = std::sync::Mutex::new(RecentCache::default());
        let mut wk = WorldKey::of(&st, &far_vec, &m, &reg);
        wk.roots_gen = 0; wk.hw_gen = 0;
        let env = ViewEnv {
            hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true),
            cache: Some(&cache), world_key: Some(&wk), reg_keep: Some(&reg), mirrors: Some(&m),
            cached_merged: Some(cm_arc.as_ref()), emit_cache_tags: false, defer_snap: true, ..ViewEnv::default()
        };
        let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();

        let hit_iters = 100usize;
        let t0 = std::time::Instant::now();
        for _ in 0..hit_iters {
            let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();
        }
        let unified_hit_ms = t0.elapsed().as_secs_f64() * 1000.0 / hit_iters as f64;

        let miss_iters = 15usize;
        let t0 = std::time::Instant::now();
        for i in 0..miss_iters {
            let mut wk_m = wk.clone();
            wk_m.st.sidebar_rev = wk_m.st.sidebar_rev.wrapping_add(i as u64 + 1);
            let env_m = ViewEnv { world_key: Some(&wk_m), ..env };
            let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env_m).unwrap();
        }
        let unified_miss_ms = t0.elapsed().as_secs_f64() * 1000.0 / miss_iters as f64;

        // 4. present.timeline posted message (4 KB rich markdown) uncached vs cached
        let mut long_live = String::new();
        for s_i in 0..24 {
            long_live.push_str(&format!(
                "### Section {s_i}\n\nAnalyzing **hot path** `fn step_{s_i}()` in #12{s_i}:\n\
                 - item alpha with `code_{s_i}` and *italic*\n\
                 - item beta with [link](https://example.com/{s_i})\n\n\
                 ```rust\nfn step_{s_i}(v: u64) -> u64 {{ v.wrapping_mul(31).wrapping_add({s_i}) }}\n```\n\n"
            ));
        }
        let mut req_stream = req.clone();
        req_stream["page"]["rows"] = json!([[1, 0, "m1", "t0", "", "msg", "assistant", "", long_live, base_s]]);
        let models_txt = hub_info["models"].as_str();
        // Warm TimelineCache
        let _ = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t0", &req_stream, &req_stream["session"], &hub_info, models_txt, "", true, true,
        ).unwrap();
        let st_iters = 50usize;
        let t0 = std::time::Instant::now();
        for _ in 0..st_iters {
            let _ = super::super::thread::thread_object_checked_with_models_defer(
                &st, "h", "t0", &req_stream, &req_stream["session"], &hub_info, models_txt, "", true, true,
            ).unwrap();
        }
        let stream_cached_ms = t0.elapsed().as_secs_f64() * 1000.0 / st_iters as f64;

        let t0 = std::time::Instant::now();
        for i in 0..st_iters {
            let mut r = req_stream.clone();
            r["page"]["rows"][0][8] = json!(format!("{long_live} message {i}"));
            let _ = super::super::thread::thread_object_checked_with_models_defer(
                &st, "h", "t0", &r, &r["session"], &hub_info, models_txt, "", true, true,
            ).unwrap();
        }
        let stream_uncached_ms = t0.elapsed().as_secs_f64() * 1000.0 / st_iters as f64;

        eprintln!(
            "PERF_9K_V2 ({} threads, {} projects, {} settings, {} bots, {} rooms): sidebar_hit_rate={:.1}% (misses={}/1000) | sidebar_valid_until={:.3}ms | unified.hit={:.3}ms | unified.miss={:.3}ms | message_4kb: uncached={:.3}ms -> cached={:.3}ms ({:.1}x)",
            st.threads.len(), st.projects.len(), st.settings.len(), st.bots_nav.len(), st.rooms_nav.len(),
            hit_rate, misses, vu_ms, unified_hit_ms, unified_miss_ms, stream_uncached_ms, stream_cached_ms,
            stream_uncached_ms / stream_cached_ms.max(0.001)
        );
    }

    #[test]
    fn perf_9k_timeline_and_unified_breakdown_bench() {
        super::super::thread::clear_timeline_cache_for_test();
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        for p in 0..89usize {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p}"),"root":format!("/work/p{p}"),"at":base_s - 86400 * 30 - p as u64}));
            let n_th = if p < 24 { 102 } else { 101 };
            for j in 0..n_th {
                let idx = p * 102 + j;
                let tid = format!("t{idx}");
                let act = if j < 2 { base_s - 300 - (idx as u64 % 200) } else if j < 6 { base_s - 86400 - (idx as u64 % 3600) } else { base_s - 86400 * 20 - (idx as u64 % 86400) };
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {p}-{j}"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":act}));
                if j >= 5 { st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":act + 10})); }
                for k in 0..12usize {
                    let key = match k {
                        0 => format!("tok.t.{tid}"), 1 => format!("usage.{tid}"), 2 => format!("turn.last.{tid}"),
                        3 => format!("autosettle.output.{tid}"), 4 => format!("autosettle.read.{tid}"), 5 => format!("effort.{tid}"),
                        6 => format!("summary.{tid}"), 7 => format!("turn.speed.{tid}"), 8 => format!("turn.dur.{tid}"),
                        9 => format!("ckpt.{tid}"), 10 => format!("told.{tid}"), _ => format!("seen.{tid}"),
                    };
                    st.settings.insert(key, "1".into());
                }
            }
        }
        for b in 0..11usize {
            let bt = format!("t-bot-{b}");
            st.apply(&json!({"$":"ThreadCreated","id":bt,"project":"p0","title":format!("Bot {b}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 200}));
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":bt,"at":base_s - 200}));
        }
        for r in 0..153usize {
            st.apply(&json!({"$":"RoomSet","id":format!("room-{r}"),"name":format!("Room {r}"),"kind":if r < 3 { "swarm" } else { "" },"project":"p0","state":if r == 0 { "active" } else { "done" },"members":"person","at":base_s - 200}));
        }
        st.settings.insert("onboard.done".into(), "1".into());
        // Realistic 750 locks in `locks.names` (748 idle file-* locks + 2 active locks on other threads)
        for i in 0..750usize {
            let name = format!("file-{i:08x}");
            let lock = if i == 10 {
                json!({"holder":{"id":"t1","kind":"thread","thread":"t1","note":"","since":base_s - 20,"lease":base_s + 600},"waiters":[],"ready":true})
            } else if i == 500 {
                json!({"holder":{"id":"t2","kind":"thread","thread":"t2","note":"","since":base_s - 10,"lease":base_s + 600},"waiters":[{"id":"t3","kind":"thread","thread":"t3","note":"","since":base_s - 5,"lease":base_s + 600}],"ready":true})
            } else {
                json!({"holder":null,"waiters":[],"ready":false})
            };
            st.apply(&json!({"$":"LockChanged","name":name,"lock":lock,"at":base_s - 100}));
        }

        // Realistic 32-row page (~120 KB total text, rich markdown with '/', '#123', '@Bot0', code blocks)
        let mut rows: Vec<Value> = Vec::with_capacity(32);
        for i in (0..32usize).rev() {
            let seq = 1000 + i;
            let at = base_s - (32 - i) as u64 * 15;
            if i % 4 == 0 {
                let text = format!("Please check @Bot0 and #42 on https://example.com/run/{i} with `src/present/thread.rs` for step {i}.");
                rows.push(json!([seq.to_string(), seq.to_string(), format!("m{seq}"), "t0", "", "msg", "user", "", text, at.to_string()]));
            } else if i % 4 == 1 {
                let text = format!("Ran cargo test --offline in native/host/src/present/thread.rs (iteration {i})");
                rows.push(json!([seq.to_string(), seq.to_string(), format!("a{seq}"), "t0", "", "act", "tool", "Bash", text, at.to_string()]));
            } else {
                let mut body = String::new();
                for s in 0..6 {
                    body.push_str(&format!(
                        "### Section {i}.{s}\n\nReviewed **hot path** `fn process_{s}()` in #10{s} and https://docs.example.com/v2/{i}/{s}:\n\
                         - checked cache invalidation and `fingerprint_rows` cost\n\
                         - verified `src/present/thread.rs` behavior\n\n\
                         ```rust\nfn work_{i}_{s}(x: u64) -> u64 {{ x.wrapping_mul(31).wrapping_add({s}) }}\n```\n\n"
                    ));
                }
                rows.push(json!([seq.to_string(), seq.to_string(), format!("r{seq}"), "t0", "", "msg", "assistant", "", body, at.to_string()]));
            }
        }
        let hub_info = json!({"models": r#"{"claude":["claude-sonnet-4-5","claude-opus-4-6","claude-haiku-4-5"],"codex":["gpt-5.4","gpt-5.4-mini"]}"#, "modelsProbedHere": true});
        let models_val: Arc<Value> = Arc::new(serde_json::from_str(hub_info["models"].as_str().unwrap()).unwrap());
        let models_txt = hub_info["models"].as_str();
        let req = json!({
            "nativeSidebar": 1, "hub": "h", "generation": "g1", "epoch": "e1",
            "viewId": "v1", "nativeKey": "00112233445566778899aabbccddeeff",
            "target": {"kind": "thread", "id": "t0"}, "noOverlay": true,
            "now": base_s * 1000, "local": {},
            "session": {"sel": "t0", "open": {"p0": true, "p1": true}, "drafts": {"@view.on": "t0"}},
            "window": {"remaining": 10},
            "page": {"thread": "t0", "before": 0, "below": 10, "above": 0, "rows": rows, "backendBefore": false}
        });

        // 1. present.timeline HIT (32 rows)
        let _ = super::super::thread::thread_object_checked_with_models_defer(
            &st, "h", "t0", &req, &req["session"], &hub_info, models_txt, "", true, true,
        ).unwrap();
        let iters = 100usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = super::super::thread::thread_object_checked_with_models_defer(
                &st, "h", "t0", &req, &req["session"], &hub_info, models_txt, "", true, true,
            ).unwrap();
        }
        let tl_hit_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 1b. present.timeline HIT with precomputed `_fp` + `CachedPageGuard` (the real hub path)
        let fp = super::super::thread::fingerprint_rows(req["page"]["rows"].as_array().unwrap(), false);
        let mut req_fp = req.clone();
        req_fp["page"] = json!({"thread": "t0", "before": 0, "backendBefore": false, "_fp": fp.to_json(), "_fpBb": false});
        let page_arc = Arc::new(req["page"].clone());
        let _page_guard = super::super::thread::CachedPageGuard::set(Some(page_arc));
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = super::super::thread::thread_object_checked_with_models_defer(
                &st, "h", "t0", &req_fp, &req_fp["session"], &hub_info, models_txt, "", true, true,
            ).unwrap();
        }
        let tl_hit_fp_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        drop(_page_guard);

        // 1c. Verify non-sidebar prefixes do not bump `sidebar_rev`, while `provider.resume.` DOES
        let sr_before = st.sidebar_rev;
        for (k, v) in [
            ("room.claim.room-0.post-1", r#"{"by":"a"}"#),
            ("fallback.chain", "claude,codex"),
            ("registry.m.mac", r#"{"rows":[]}"#),
            ("restart.retry.t0", "1"),
            ("owner.mail.pending.k1", "x"),
            ("enterprise.policy", r#"{"status":"active"}"#),
        ] {
            st.apply(&json!({"$":"SettingSet","key":k,"value":v,"at":base_s + 5}));
            assert_eq!(st.sidebar_rev, sr_before, "{k} must not bump sidebar_rev");
        }
        st.apply(&json!({"$":"SettingSet","key":"provider.resume.t0","value":r#"{"reset":9999999999}"#,"at":base_s + 6}));
        assert_ne!(st.sidebar_rev, sr_before, "provider.resume.* MUST bump sidebar_rev");
        st.apply(&json!({"$":"SettingSet","key":"provider.resume.t0","value":"","at":base_s + 7}));

        // 2. present.timeline MISS (31 unchanged rows + 1 new row appended)
        let miss_iters = 30usize;
        let t0 = std::time::Instant::now();
        for i in 0..miss_iters {
            let mut r = req.clone();
            let mut rws = r["page"]["rows"].as_array().unwrap().clone();
            rws.pop();
            let seq = 2000 + i;
            rws.insert(0, json!([seq.to_string(), seq.to_string(), format!("new{seq}"), "t0", "", "msg", "assistant", "", format!("New reply {i} with https://example.com/{i} and **bold** text."), (base_s + i as u64 + 1).to_string()]));
            r["page"]["rows"] = Value::Array(rws);
            let _ = super::super::thread::thread_object_checked_with_models_defer(
                &st, "h", "t0", &r, &r["session"], &hub_info, models_txt, "", true, true,
            ).unwrap();
        }
        let tl_miss_1new_ms = t0.elapsed().as_secs_f64() * 1000.0 / miss_iters as f64;

        // 3. present.unified HIT & MISS (with 32-row page)
        let m = crate::mirror::Mirrors::default();
        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let (j_arc, cm_arc) = {
            let (j, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
            let cm = Arc::new(super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec));
            (Arc::new(j), cm)
        };
        let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };
        let cache = std::sync::Mutex::new(RecentCache::default());
        let mut wk = WorldKey::of(&st, &far_vec, &m, &reg);
        wk.roots_gen = 0; wk.hw_gen = 0;
        let env = ViewEnv {
            hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true),
            cache: Some(&cache), world_key: Some(&wk), reg_keep: Some(&reg), mirrors: Some(&m),
            cached_merged: Some(cm_arc.as_ref()), emit_cache_tags: false, defer_snap: true, ..ViewEnv::default()
        };
        let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();
        }
        let unified_hit_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let u_miss_iters = 20usize;
        let t0 = std::time::Instant::now();
        for i in 0..u_miss_iters {
            let mut wk_m = wk.clone();
            wk_m.st.sidebar_rev = wk_m.st.sidebar_rev.wrapping_add(i as u64 + 1);
            let env_m = ViewEnv { world_key: Some(&wk_m), ..env };
            let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env_m).unwrap();
        }
        let unified_miss_ms = t0.elapsed().as_secs_f64() * 1000.0 / u_miss_iters as f64;

        eprintln!(
            "PERF_BREAKDOWN_9K_32ROWS: timeline.hit={tl_hit_ms:.3}ms | timeline.hit_fp={tl_hit_fp_ms:.3}ms | timeline.miss_1new={tl_miss_1new_ms:.3}ms | unified.hit={unified_hit_ms:.3}ms | unified.miss={unified_miss_ms:.3}ms"
        );
    }

    #[test]
    fn perf_9k_realistic_sections_unified_keys_bench() {
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        // 90 projects, 9,000 threads with realistic turn states (Completed, Running, Failed, Interrupted, Idle),
        // recent activity distribution, summaries, autosettle.output/read, pins, visits, folders, waits, swarms.
        for p in 0..90usize {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p}"),"root":format!("/work/p{p}"),"at":base_s - 86400 * 60 - p as u64}));
            if p < 20 {
                st.settings.insert(format!("sidebar.visit.{pid}"), (base_s - (p as u64) * 3600).to_string());
            }
            if p < 3 {
                st.settings.insert(format!("sidebar.pin.local:/work/p{p}"), (base_s - 1000 + p as u64).to_string());
            }
            if p == 10 || p == 11 {
                st.settings.insert(format!("sidebar.wait.local:/work/p{p}"), format!("fab|{}|{}", base_s - 86400, base_s + 86400 * 3));
            }
            for j in 0..100usize {
                let idx = p * 100 + j;
                let tid = format!("t{idx}");
                // Realistic age distribution: 12% within 2d, 18% within 14d, 70% older
                let act = if j < 12 {
                    base_s - 120 - ((idx as u64 * 97) % (40 * 3600))
                } else if j < 30 {
                    base_s - 48 * 3600 - ((idx as u64 * 131) % (10 * 86400))
                } else {
                    base_s - 20 * 86400 - ((idx as u64 * 173) % (40 * 86400))
                };
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {p}-{j}"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-opus-4-6","at":act}));
                let turn_state = if p < 10 && j == 0 {
                    "running"
                } else if p < 30 && j == 1 {
                    "failed"
                } else if p < 20 && j == 2 {
                    "interrupted"
                } else if j < 85 {
                    "completed"
                } else {
                    "idle"
                };
                if turn_state != "idle" {
                    st.apply(&json!({"$":"TurnChanged","thread":tid,"state":turn_state,"at":act + 5}));
                }
                if j == 3 && p < 4 {
                    st.apply(&json!({"$":"ThreadPinned","id":tid,"pinned":true,"at":act + 6}));
                }
                if j >= 8 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":act + 10}));
                }
                for k in 0..11usize {
                    let key = match k {
                        0 => format!("tok.t.{tid}"),
                        1 => format!("usage.{tid}"),
                        2 => format!("turn.last.{tid}"),
                        3 => format!("autosettle.output.{tid}"),
                        4 => format!("autosettle.read.{tid}"),
                        5 => format!("effort.{tid}"),
                        6 => format!("summary.{tid}"),
                        7 => format!("turn.speed.{tid}"),
                        8 => format!("turn.dur.{tid}"),
                        9 => format!("ckpt.{tid}"),
                        _ => format!("seen.{tid}"),
                    };
                    let val = match k {
                        3 => format!("m-{idx}"),
                        // Leave ~25 recent threads unread
                        4 => if j < 2 && p < 12 { format!("old-{idx}") } else { format!("m-{idx}") },
                        6 => format!("Completed task {p}-{j} cleanly with PR #14{p} and commit a1b2c3d4."),
                        _ => "1".into(),
                    };
                    st.settings.insert(key, val);
                }
            }
        }
        // Open asks on 5 threads
        for a in 0..5usize {
            let tid = format!("t{}", a * 100 + 4);
            st.apply(&json!({"$":"AskOpened","id":format!("ask-{a}"),"thread":tid,"kind":"question","tool":"","detail":"Which option should we pick?","options":"","at":base_s - 60}));
        }
        // 40 scratch chats + 10 quick chats
        for s in 0..40usize {
            let sid = format!("sc-{s}");
            let act = base_s - 3600 * (s as u64 + 1);
            st.apply(&json!({"$":"ThreadCreated","id":sid,"project":crate::sidebar::SCRATCH,"title":format!("Scratch {s}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":act}));
            st.apply(&json!({"$":"ThreadSettled","id":sid,"manual":true,"at":act + 5}));
        }
        for q in 0..10usize {
            let qid = format!("qc-{q}");
            let act = base_s - 600 * (q as u64 + 1);
            st.apply(&json!({"$":"ThreadCreated","id":qid,"project":crate::sidebar::CHATS,"title":format!("Quick chat {q}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":act}));
        }
        // 11 bots + 2 live swarms + 5 ended swarms + 140 rooms
        for b in 0..11usize {
            let bt = format!("t-bot-{b}");
            st.apply(&json!({"$":"ThreadCreated","id":bt,"project":"p0","title":format!("Bot {b}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 200}));
            st.apply(&json!({"$":"BotSet","id":format!("b{b}"),"name":format!("Bot{b}"),"thread":bt,"at":base_s - 200}));
        }
        for r in 0..147usize {
            let is_swarm = r < 7;
            let state = if r < 2 { "active" } else { "done" };
            st.apply(&json!({"$":"RoomSet","id":format!("room-{r}"),"name":format!("Room {r}"),"kind":if is_swarm { "swarm" } else { "" },"project":format!("p{}", r % 5),"state":state,"members":"person","at":base_s - 200}));
        }
        st.settings.insert("onboard.done".into(), "1".into());
        st.settings.insert("sidebar.looked.since".into(), (base_s - 3600).to_string());

        // Realistic large models JSON (120 models across 8 providers)
        let mut models_obj = serde_json::Map::new();
        let mut about_obj = serde_json::Map::new();
        for (prov, count) in [("claude", 18), ("codex", 18), ("grok", 12), ("muse", 12), ("antigravity", 18), ("opencode", 16), ("pi", 14), ("omp", 14)] {
            let mut list = Vec::with_capacity(count);
            let mut labels = serde_json::Map::new();
            let mut efforts = serde_json::Map::new();
            for i in 0..count {
                let mid = if prov == "claude" && i == 0 {
                    "claude-opus-4-6".to_string()
                } else {
                    format!("{prov}-model-{i}")
                };
                labels.insert(mid.clone(), json!(format!("{prov} Model {i}")));
                efforts.insert(mid.clone(), json!(["low", "medium", "high", "max"]));
                list.push(json!(mid));
            }
            models_obj.insert(prov.into(), Value::Array(list));
            about_obj.insert(prov.into(), json!({"cli": format!("/usr/bin/{prov}"), "labels": labels, "efforts": efforts}));
        }
        models_obj.insert("probed".into(), json!(true));
        models_obj.insert("about".into(), Value::Object(about_obj));
        let models_str = Value::Object(models_obj).to_string();

        // Realistic accounts.inventory (6 saved profiles with 15-model catalogs + allowance windows)
        let mut profiles = Vec::new();
        for i in 0..6usize {
            let prov = if i < 3 { "claude" } else { "codex" };
            let cat: Vec<Value> = (0..15).map(|m| {
                let mid = if prov == "claude" && m == 0 { "claude-opus-4-6".to_string() } else { format!("{prov}-cat-{m}") };
                json!({"id": mid, "label": format!("{prov} Cat {m}"), "efforts": ["low", "medium", "high", "max"]})
            }).collect();
            profiles.push(json!({
                "id": format!("prof-{i}"),
                "provider": prov,
                "label": format!("Account {i}"),
                "state": "connected",
                "epoch": 2,
                "identity": {"email": format!("person{i}@example.com")},
                "catalog": cat,
                "allowance": {
                    "windows": [
                        {"scope": "five_hour", "used_percent": 18.0, "resets_at": base_s + 3600, "duration_minutes": 300},
                        {"scope": "seven_day", "used_percent": 42.0, "resets_at": base_s + 86400 * 3, "duration_minutes": 10080}
                    ]
                }
            }));
        }
        st.settings.insert("accounts.inventory".into(), json!({"profiles": profiles}).to_string());
        st.settings.insert("account.thread.t0.claude".into(), json!({"id": "prof-1", "epoch": 2}).to_string());
        st.settings.insert("effort.t0".into(), "high".into());
        st.settings.insert("usage.t0".into(), "45000/200000".into());
        st.settings.insert("tok.t.t0".into(), "12/20000/100000/5000/15000/0/120000000/12/12".into());
        st.settings.insert("tok.tm.t0".into(), "claude|claude-opus-4-6\t12/20000/100000/5000/15000/0/120000000/12/12/0/0".into());
        // Realistic enterprise.policy JSON (active resolved policy with effort cap)
        {
            let mut pol = crate::enterprise::policy::resolve_policy(None, None, base_s * 1000);
            pol.effective.constraints.max_effort = Some(crate::enterprise::policy::EffortCap::High);
            st.settings.insert(
                crate::enterprise::policy::SETTING_KEY.into(),
                crate::enterprise::policy::PolicyState::Active(pol).to_setting(),
            );
        }
        st.rebuild_pebble_index();

        let hub_info = json!({"models": models_str, "modelsProbedHere": true});
        let models_val: Arc<Value> = Arc::new(serde_json::from_str(&models_str).unwrap());
        let m = crate::mirror::Mirrors::default();
        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let (j_arc, cm_arc) = {
            let (j, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
            let cm = Arc::new(super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec));
            (Arc::new(j), cm)
        };
        let un = Unified { far: &j_arc.far, marks: &marks, here: "laptop", rows: &j_arc.rows };
        let req = json!({
            "nativeSidebar": 1, "hub": "h", "generation": "g1", "epoch": "e1",
            "viewId": "v1", "nativeKey": "00112233445566778899aabbccddeeff",
            "target": {"kind": "thread", "id": "t0"}, "noOverlay": true,
            "now": base_s * 1000, "local": {},
            "session": {"sel": "t0", "open": {"p0": true, "p1": true}, "drafts": {"@view.on": "t0"}},
            "window": {"remaining": 10},
            "page": {"thread": "t0", "before": 0, "below": 10, "above": 0, "rows": [], "backendBefore": false}
        });

        // Warm caches
        let rows_warm = cm_arc.hydrate(&st, &far_vec);
        let open_set: HashSet<String> = HashSet::new();
        let ctx = super::super::sections::Ctx { hub: "h", now: base_s, query: "", open: &open_set, selected: "t0" };
        let bub = Value::Null;
        let _ = super::super::sections::build_and_jump_cached_with_groups(&st, &rows_warm, &bub, &ctx, Some(Value::Null), Some(Value::Null));
        let _ = super::super::keys::keys_with_defer(&st, "t0", base_s, "", Some(&models_str), None, true);

        // 1. present.sections (cached jump/groups, matching steady-state sidebar MISS)
        let sec_iters = 30usize;
        let t0 = std::time::Instant::now();
        for _ in 0..sec_iters {
            let _ = super::super::sections::build_and_jump_cached_with_groups(&st, &rows_warm, &bub, &ctx, Some(Value::Null), Some(Value::Null));
        }
        let sections_ms = t0.elapsed().as_secs_f64() * 1000.0 / sec_iters as f64;

        // 2. present.sections + jump (cold invariant)
        let t0 = std::time::Instant::now();
        for _ in 0..sec_iters {
            let _ = super::super::sections::build_and_jump_cached_with_groups(&st, &rows_warm, &bub, &ctx, None, None);
        }
        let sections_jump_ms = t0.elapsed().as_secs_f64() * 1000.0 / sec_iters as f64;

        // 3. present.keys (bound saved account with catalog + enterprise.policy + 120 models)
        let keys_iters = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..keys_iters {
            let _ = super::super::keys::keys_with_defer(&st, "t0", base_s, "", Some(&models_str), None, true).unwrap();
        }
        let keys_ms = t0.elapsed().as_secs_f64() * 1000.0 / keys_iters as f64;

        // 4. usage_and_chip
        let t0 = std::time::Instant::now();
        for _ in 0..keys_iters {
            let _ = super::super::keys::usage_and_chip(&st, "t0", base_s);
        }
        let usage_ms = t0.elapsed().as_secs_f64() * 1000.0 / keys_iters as f64;

        // 5. hydrate + sidebar.plan + plan.legacy + present.unified MISS
        let t0 = std::time::Instant::now();
        for _ in 0..sec_iters {
            let h = cm_arc.hydrate(&st, &far_vec);
            drop(h);
        }
        let hydrate_drop_ms = t0.elapsed().as_secs_f64() * 1000.0 / sec_iters as f64;

        let sopts = sidebar::Opts { hub: "h", now: base_s, selected: "t0", open: &open_set, older_open: false, query: "" };
        let t0 = std::time::Instant::now();
        for _ in 0..sec_iters {
            let pl = sidebar::plan(&st, &sopts);
            let _ = pl.legacy(false);
        }
        let plan_legacy_ms = t0.elapsed().as_secs_f64() * 1000.0 / sec_iters as f64;

        // 5b. projects loop (pplan.project across selected projects) + bots/rooms + sidebar_valid_until
        let pl_once = sidebar::plan(&st, &sopts);
        let p_ids = pl_once.ids();
        let t0 = std::time::Instant::now();
        for _ in 0..sec_iters {
            let mut projs = Vec::with_capacity(p_ids.len());
            for owner in p_ids.iter().take(60) {
                if let Some(pr) = pl_once.project(owner, &mut |_kind, ids| {
                    let n = ids.len().min(8);
                    ((0..n).collect(), Value::Null)
                }) {
                    projs.push(pr);
                }
            }
            drop(projs);
        }
        let projects_loop_ms = t0.elapsed().as_secs_f64() * 1000.0 / sec_iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..sec_iters {
            let _ = bots(&st, &far_vec, &un, "h", base_s);
            let _ = rooms(&st, &far_vec, &un, "h");
        }
        let bots_rooms_ms = t0.elapsed().as_secs_f64() * 1000.0 / sec_iters as f64;

        let cache = std::sync::Mutex::new(RecentCache::default());
        let mut wk = WorldKey::of(&st, &far_vec, &m, &reg);
        wk.roots_gen = 0; wk.hw_gen = 0;
        let env = ViewEnv {
            hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true),
            cache: Some(&cache), world_key: Some(&wk), reg_keep: Some(&reg), mirrors: Some(&m),
            cached_merged: Some(cm_arc.as_ref()), emit_cache_tags: false, defer_snap: true, ..ViewEnv::default()
        };
        let warm_pres = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();

        let t0 = std::time::Instant::now();
        for _ in 0..sec_iters {
            let _ = sidebar_valid_until(&st, &far_vec, &un, &warm_pres.value["shown"], None, "h", base_s);
        }
        let valid_until_ms = t0.elapsed().as_secs_f64() * 1000.0 / sec_iters as f64;

        let u_iters = 20usize;
        let t0 = std::time::Instant::now();
        for i in 0..u_iters {
            let mut wk_m = wk.clone();
            wk_m.st.sidebar_rev = wk_m.st.sidebar_rev.wrapping_add(i as u64 + 1);
            let env_m = ViewEnv { world_key: Some(&wk_m), ..env };
            let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env_m).unwrap();
        }
        let unified_miss_ms = t0.elapsed().as_secs_f64() * 1000.0 / u_iters as f64;

        let hit_iters = 200usize;
        let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();
        let t0 = std::time::Instant::now();
        for _ in 0..hit_iters {
            let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();
        }
        let unified_hit_ms = t0.elapsed().as_secs_f64() * 1000.0 / hit_iters as f64;
        let sec_bd = super::super::sections::perf_breakdown(&st, &rows_warm, &bub, &ctx, sec_iters);

        eprintln!(
            "PERF_REALISTIC_9K ({} threads, {} settings): sections={sections_ms:.3}ms ({sec_bd}) | sections+jump={sections_jump_ms:.3}ms | keys={keys_ms:.3}ms | usage_and_chip={usage_ms:.3}ms | hydrate+drop={hydrate_drop_ms:.3}ms | plan+legacy={plan_legacy_ms:.3}ms | projects_loop={projects_loop_ms:.3}ms | bots+rooms={bots_rooms_ms:.3}ms | valid_until={valid_until_ms:.3}ms | unified.miss={unified_miss_ms:.3}ms | unified.hit={unified_hit_ms:.3}ms",
            st.threads.len(), st.settings.len()
        );
    }

    #[test]
    fn perf_parity_sections_keys_sidebar_rev() {
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/work/alpha","at":base_s - 86400 * 10}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-run","project":"p1","title":"Running","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-opus-4-6","at":base_s - 300}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-run","state":"running","at":base_s - 290}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-done","project":"p1","title":"Completed","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-opus-4-6","at":base_s - 200}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-done","state":"completed","at":base_s - 190}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-fail","project":"p1","title":"Failed","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-opus-4-6","at":base_s - 150}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-fail","state":"failed","at":base_s - 140}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-bot","project":"p1","title":"Bot","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 100}));
        st.apply(&json!({"$":"BotSet","id":"b0","name":"Helper","thread":"t-bot","at":base_s - 100}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-child","project":"p1","title":"Child","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 90}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk1","parent":"t-run","child":"t-child","depth":1,"provider":"claude","model":"","at":base_s - 90}));
        st.apply(&json!({"$":"ThreadCreated","id":"run-99","project":"p1","title":"Run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 80}));
        st.apply(&json!({"$":"ThreadCreated","id":"mailcoord-b0-1","project":"p1","title":"Coord","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 80}));

        // 1. SidebarSnapCache / sidebar_rev non-sidebar prefix skips
        let sr = st.sidebar_rev;
        let jr = st.join_rev;
        for (k, v) in [
            ("summary.at.t-done", "1780000000"),
            ("turn.from.t-run", "@m1"),
            ("autosettle.audience.t-done", "person"),
            ("autosettle.output.t-run", "m-run-1"),
            ("autosettle.output.t-bot", "m-bot-1"),
            ("autosettle.output.t-child", "m-child-1"),
            ("autosettle.output.run-99", "m-r-1"),
            ("autosettle.output.mailcoord-b0-1", "m-c-1"),
            ("mail.private.owner.mailcoord-b0-1", "b0"),
        ] {
            st.apply(&json!({"$":"SettingSet","key":k,"value":v,"at":base_s + 1}));
            assert_eq!(st.sidebar_rev, sr, "{k} must not bump sidebar_rev");
        }
        assert_eq!(st.join_rev, jr, "mail.private.owner.mailcoord-* must not bump join_rev");

        // autosettle.output on a completed user thread MUST bump sidebar_rev, and duplicate write must NOT
        st.apply(&json!({"$":"SettingSet","key":"autosettle.output.t-done","value":"m-done-1","at":base_s + 2}));
        assert_eq!(st.sidebar_rev, sr + 1, "autosettle.output on completed user thread must bump sidebar_rev");
        assert!(st.pebble.is_autosettle_unread("t-done"));
        st.apply(&json!({"$":"SettingSet","key":"autosettle.output.t-done","value":"m-done-1","at":base_s + 3}));
        assert_eq!(st.sidebar_rev, sr + 1, "no-op autosettle.output must not bump sidebar_rev");
        st.apply(&json!({"$":"SettingSet","key":"autosettle.read.t-done","value":"m-done-1","at":base_s + 4}));
        assert!(!st.pebble.is_autosettle_unread("t-done"));

        // Verify RecallNoted and other non-sidebar events do not bump sidebar_rev or join_rev.
        let sr_before_ev = st.sidebar_rev;
        let jr_before_ev = st.join_rev;
        for ev in [
            json!({"$":"RecallNoted","thread":"t-run","note":"ctx","at":base_s + 2}),
            json!({"$":"RecallView","thread":"t-run","at":base_s + 2}),
            json!({"$":"MessageAttached","thread":"t-run","msg":"m1","at":base_s + 2}),
            json!({"$":"QueueEdited","thread":"t-run","msg":"q1","text":"hi","at":base_s + 2}),
            json!({"$":"QueueMoved","thread":"t-run","msg":"q1","to":0,"at":base_s + 2}),
        ] {
            st.apply(&ev);
        }
        assert_eq!(st.sidebar_rev, sr_before_ev, "RecallNoted and non-sidebar events must not bump sidebar_rev");
        assert_eq!(st.join_rev, jr_before_ev, "RecallNoted and non-sidebar events must not bump join_rev");

        // 2. PebbleIndex stalled parity (incremental vs rebuild)
        assert!(!crate::signal::stalled(&st, "t-run"));
        st.apply(&json!({"$":"SettingSet","key":"liveness.t-run","value":r#"{"stalled":true,"reason":"hung"}"#,"at":base_s + 5}));
        assert!(crate::signal::stalled(&st, "t-run"));
        let mut st_rebuilt = st.clone();
        st_rebuilt.rebuild_pebble_index();
        assert_eq!(crate::signal::stalled(&st, "t-run"), crate::signal::stalled(&st_rebuilt, "t-run"));
        st.apply(&json!({"$":"SettingSet","key":"liveness.t-run","value":r#"{"stalled":false,"reason":""}"#,"at":base_s + 6}));
        assert!(!crate::signal::stalled(&st, "t-run"));

        // 3. present.sections parity between `build` and `build_and_jump_cached_with_groups`
        let m = crate::mirror::Mirrors::default();
        let far_vec: Vec<(String, &State)> = vec![];
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let (_, rows) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let open_set: HashSet<String> = HashSet::new();
        let ctx = super::super::sections::Ctx { hub: "h", now: base_s + 10, query: "", open: &open_set, selected: "t-run" };
        let s1 = super::super::sections::build(&st, &rows, &Value::Null, &ctx);
        let (s2, _, _) = super::super::sections::build_and_jump_cached_with_groups(&st, &rows, &Value::Null, &ctx, Some(Value::Null), Some(Value::Null));
        assert_eq!(s1, s2, "sections::build and build_and_jump_cached_with_groups must match identically");

        // 4. present.keys cache invalidation & parity for bound account + catalog + enterprise policy
        let models_str = r#"{"probed":true,"claude":["claude-opus-4-6","claude-sonnet-4-5"],"about":{"claude":{"cli":"/usr/bin/claude","labels":{"claude-opus-4-6":"Opus 4.6"},"efforts":{"claude-opus-4-6":["low","medium","high","max"]}}}}"#;
        let inv1 = json!({"profiles":[{"id":"pA","provider":"claude","label":"Work","state":"connected","epoch":1,"identity":{"email":"alex@example.com"},"catalog":[{"id":"claude-opus-4-6","label":"Opus Cat","efforts":["low","high"]}],"allowance":{"windows":[{"scope":"five_hour","used_percent":20.0,"resets_at":base_s + 3600}]}}]});
        st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv1.to_string(),"at":base_s + 10}));
        st.apply(&json!({"$":"SettingSet","key":"account.thread.t-done.claude","value":r#"{"id":"pA","epoch":1}"#,"at":base_s + 10}));
        let k1 = super::super::keys::keys(&st, "t-done", base_s + 10, "", Some(models_str)).unwrap();
        assert_eq!(k1["allowance"], "80% left · shared");
        assert_eq!(k1["combo"]["account"], "Work");
        assert_eq!(k1["picker"]["models"][1]["note"], "Opus Cat");

        // Mutating enterprise.policy must invalidate cached policy immediately
        let mut pol_low = crate::enterprise::policy::resolve_policy(None, None, base_s * 1000);
        pol_low.effective.constraints.max_effort = Some(crate::enterprise::policy::EffortCap::Low);
        st.apply(&json!({"$":"SettingSet","key":crate::enterprise::policy::SETTING_KEY,"value":crate::enterprise::policy::PolicyState::Active(pol_low).to_setting(),"at":base_s + 11}));
        let k2 = super::super::keys::keys(&st, "t-done", base_s + 11, "", Some(models_str)).unwrap();
        let high_effort = k2["picker"]["efforts"].as_array().unwrap().iter().find(|e| e["value"] == "high").unwrap();
        assert_eq!(high_effort["ok"], false, "enterprise maxEffort=low must mark high effort ok=false: {high_effort}");

        // Mutating accounts.inventory must invalidate cached catalog overlay immediately
        let inv2 = json!({"profiles":[{"id":"pA","provider":"claude","label":"Work2","state":"connected","epoch":2,"identity":{"email":"alex@example.com"},"catalog":[{"id":"claude-opus-4-6","label":"Opus Cat V2","efforts":["low","medium"]}],"allowance":{"windows":[{"scope":"five_hour","used_percent":35.0,"resets_at":base_s + 3600}]}}]});
        st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv2.to_string(),"at":base_s + 12}));
        let k3 = super::super::keys::keys(&st, "t-done", base_s + 12, "", Some(models_str)).unwrap();
        assert_eq!(k3["allowance"], "65% left · shared");
        assert_eq!(k3["combo"]["account"], "Work2");
        assert_eq!(k3["picker"]["models"][1]["note"], "Opus Cat V2");
    }

    #[test]
    fn perf_mech_viewer_2k() {
        let d = crate::plat::tmp::dir("perf-mech-2k");
        let root = d.to_string_lossy().into_owned();
        std::fs::create_dir_all(d.join("mech/parts")).unwrap();
        std::fs::create_dir_all(d.join("mech/sub")).unwrap();
        std::fs::create_dir_all(d.join("mech/asm")).unwrap();

        // Build ~1,800 synthetic CAD files: 1,590 .step parts, 200 bare-JSON .sc sub-assemblies, 10 top-level .sc assemblies
        for i in 0..1590 {
            std::fs::write(d.join(format!("mech/parts/part_{i:04}.step")), "ISO-10303-21;\nEND-ISO-10303-21;\n").unwrap();
        }
        for i in 0..200 {
            let p0 = format!("../parts/part_{:04}.step", (i * 7) % 1590);
            let p1 = format!("../parts/part_{:04}.step", (i * 7 + 1) % 1590);
            let doc = json!({
                "format": 1,
                "links": {"0": {"path": p0, "file_sha256": ""}, "1": {"path": p1, "file_sha256": ""}},
                "occurrences": [{"id": 0}, {"id": 1}]
            });
            std::fs::write(d.join(format!("mech/sub/sub_{i:03}.sc")), doc.to_string()).unwrap();
        }
        for i in 0..10 {
            let mut links = serde_json::Map::new();
            for j in 0..20 {
                let sidx = i * 20 + j;
                links.insert(j.to_string(), json!({"path": format!("../sub/sub_{sidx:03}.sc"), "file_sha256": ""}));
            }
            let doc = json!({"format": 1, "links": links, "occurrences": (0..20).map(|k| json!({"id": k})).collect::<Vec<_>>()});
            std::fs::write(d.join(format!("mech/asm/top_{i:02}.sc")), doc.to_string()).unwrap();
        }

        // 1. has_any_cad vs cold catalog::scan
        crate::solidcraft::catalog::forget(&root);
        let t_any = std::time::Instant::now();
        assert!(crate::solidcraft::catalog::has_any_cad(&root));
        let any_us = t_any.elapsed().as_secs_f64() * 1e6;

        let t_cold = std::time::Instant::now();
        let (gen1, cat) = crate::solidcraft::catalog::scan_arc_swr(&root);
        let cold_ms = t_cold.elapsed().as_secs_f64() * 1e3;
        assert_eq!(cat.entries.len(), 1800);
        assert!(gen1 > 0);

        // 2. Catalog::get (O(1) HashMap) vs legacy O(N) linear scan across all 1,800 entries
        let rels: Vec<String> = cat.rels();
        let t_lin = std::time::Instant::now();
        let mut found_lin = 0usize;
        for r in &rels {
            if cat.entries.iter().find(|e| e.rel == *r).is_some() { found_lin += 1; }
        }
        let lin_ms = t_lin.elapsed().as_secs_f64() * 1e3;
        assert_eq!(found_lin, 1800);

        let t_idx = std::time::Instant::now();
        let mut found_idx = 0usize;
        for r in &rels {
            if cat.get(r).is_some() { found_idx += 1; }
        }
        let idx_ms = t_idx.elapsed().as_secs_f64() * 1e3;
        assert_eq!(found_idx, 1800);

        // 3. uncached mech_json vs viewer_json_with_defer (hit & SWR) + exact parity check
        let t_mjson = std::time::Instant::now();
        let _ = super::super::viewer::mech_json(&root, "t1", &rels, "");
        let mjson_ms = t_mjson.elapsed().as_secs_f64() * 1e3;

        let mut st = State::new();
        st.apply_line(&json!({"$":"ProjectCreated","id":"p1","title":"PnP","root":root,"at":1}).to_string());
        st.apply_line(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","env":"local","branch":"main","worktree":"","provider":"claude","model":"","at":2}).to_string());
        let sess = json!({"sel":"t1","rid":1,"drafts":{"@view:t1":"mech"},"panel":false,"info":{}});
        let tmpl = json!({});

        // Warm caches & verify exact parity between deferred+hydrated and inline viewer_json
        let full_v = super::super::viewer::viewer_json(&st, &tmpl, &sess).unwrap();
        let (def_v, def_vm) = super::super::viewer::viewer_json_with_defer(&st, &tmpl, &sess, true).unwrap();
        let def_vm = def_vm.expect("deferred viewer_mech must be populated for open=mech");
        assert!(def_v["mech"].is_null(), "deferred viewer.mech must be Value::Null placeholder");
        assert!(!def_vm.tile_ids.is_empty(), "focused Mech tile must also be deferred");
        let mut hydrated_shown = json!({"thread": {"viewer": def_v.clone()}});
        hydrate_viewer_mech_in_place(hydrated_shown.as_object_mut().unwrap(), &def_vm);
        assert_eq!(hydrated_shown["thread"]["viewer"], full_v, "hydrated deferred viewer_json must match inline viewer_json identically");

        // Warm hit timing (20 iterations)
        let iters = 20usize;
        let t_hit_full = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::super::viewer::viewer_json(&st, &tmpl, &sess).unwrap());
        }
        let hit_full_ms = t_hit_full.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let t_hit_def = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::super::viewer::viewer_json_with_defer(&st, &tmpl, &sess, true).unwrap());
        }
        let hit_def_ms = t_hit_def.elapsed().as_secs_f64() * 1e3 / iters as f64;

        // SWR timing: mutate mech/parts dir so stamp is stale, then call viewer_json_with_defer immediately
        std::fs::write(d.join("mech/parts/part_9999.step"), "ISO-10303-21;\n").unwrap();
        let t_swr = std::time::Instant::now();
        let (swr_v, swr_vm) = super::super::viewer::viewer_json_with_defer(&st, &tmpl, &sess, true).unwrap();
        let swr_ms = t_swr.elapsed().as_secs_f64() * 1e3;
        assert!(swr_vm.is_some());
        std::hint::black_box(swr_v);

        // 4. delta::diff_with_snaps O(1) skip vs full delta::diff on 1,800-entry viewer.mech + viewer.tiles.t1.mech
        let full_body_1 = json!({"shown": {"thread": {"title": "T1", "viewer": full_v.clone()}}});
        let full_body_2 = json!({"shown": {"thread": {"title": "T1*", "viewer": full_v.clone()}}});
        let def_body_1 = json!({"shown": {"thread": {"title": "T1", "viewer": def_v.clone()}}});
        let def_body_2 = json!({"shown": {"thread": {"title": "T1*", "viewer": def_v.clone()}}});
        let ctx = crate::delta::SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: Some(&def_vm), new_viewer_mech: Some(&def_vm),
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_def = crate::delta::diff_with_snaps(&def_body_1, &def_body_2, &ctx).unwrap();
        let ops_full = crate::delta::diff(&full_body_1, &full_body_2).unwrap();
        assert_eq!(ops_def, ops_full, "deferred viewer.mech delta ops must match full diff");
        assert_eq!(crate::delta::apply(&ops_def, &full_body_1), full_body_2);

        let t_delta_full = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(crate::delta::diff(&full_body_1, &full_body_2).unwrap());
        }
        let delta_full_ms = t_delta_full.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let t_delta_def = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(crate::delta::diff_with_snaps(&def_body_1, &def_body_2, &ctx).unwrap());
        }
        let delta_def_ms = t_delta_def.elapsed().as_secs_f64() * 1e3 / iters as f64;

        eprintln!(
            "PERF_MECH_VIEWER_2K (1,800 CAD files): \
             has_any_cad={any_us:.1}us vs cold_scan={cold_ms:.2}ms | \
             Catalog::get_1800 linear={lin_ms:.2}ms -> indexed={idx_ms:.3}ms ({:.1}x) | \
             mech_json_build={mjson_ms:.2}ms | \
             viewer_json hit_inline={hit_full_ms:.2}ms -> hit_deferred={hit_def_ms:.3}ms ({:.1}x) swr_stale={swr_ms:.3}ms | \
             view.delta full={delta_full_ms:.2}ms -> deferred_o1={delta_def_ms:.3}ms ({:.1}x)",
            lin_ms / idx_ms.max(0.0001),
            hit_full_ms / hit_def_ms.max(0.0001),
            delta_full_ms / delta_def_ms.max(0.0001),
        );
    }

    #[test]
    fn sidebar_snap_cache_hits_with_ppage_look_and_runon_drafts_byte_identical() {
        let now_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/work/alpha","at":now_s - 200}));
        st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Beta","root":"/work/beta","at":now_s - 150}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Main work","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":now_s - 100}));
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"completed","at":now_s - 90}));
        st.apply(&json!({"$":"ThreadCreated","id":"t2","project":"p2","title":"Other work","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":now_s - 80}));
        st.apply(&json!({"$":"TurnChanged","thread":"t2","state":"completed","at":now_s - 70}));

        let m = crate::mirror::Mirrors::default();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let (join, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let cm = super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec);
        let un = Unified { far: &join.far, marks: &marks, here: "laptop", rows: &join.rows };
        let ppage_key = join.rows.get("p1").and_then(|r| r["key"].as_str()).unwrap_or("p1").to_string();
        let wk = WorldKey::of(&st, &far_vec, &m, &reg);
        let cache = std::sync::Mutex::new(RecentCache::default());
        let hub_info = json!({});

        let make_req = |drafts: Value| json!({
            "nativeSidebar": 1, "hub": "H", "viewId": "v1", "generation": "1", "epoch": "1", "now": now_s * 1000,
            "client": {"kind": "desktop"}, "target": {"kind": "thread", "id": "t1"}, "noOverlay": true,
            "nativeKey": "00112233445566778899aabbccddeeff", "session": {"sel": "t1", "open": {}, "drafts": drafts}, "local": {},
            "window": {"remaining": 0}, "page": {"thread": "t1", "rows": []},
        });

        let cases = [
            ("runon", json!({"@runon.p1": "remote-a"})),
            ("look", json!({"@look": "p1"})),
            ("ppage", json!({"@ppage": ppage_key})),
            ("all_three", json!({"@ppage": ppage_key, "@look": "p2", "@runon.p1": "remote-a", "@runon.p2": "here"})),
        ];

        for (label, drafts) in cases {
            let req = make_req(drafts);
            let env_def = ViewEnv {
                hub_info: Some(&hub_info),
                cache: Some(&cache),
                world_key: Some(&wk),
                reg_keep: Some(&reg),
                mirrors: Some(&m),
                cached_merged: Some(&cm),
                defer_snap: true,
                ..ViewEnv::default()
            };
            let env_cached = ViewEnv { defer_snap: false, ..env_def };
            let env_uncached = ViewEnv {
                hub_info: Some(&hub_info),
                cached_merged: Some(&cm),
                defer_snap: false,
                ..ViewEnv::default()
            };
            let first = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env_def).unwrap();
            let first_id = first.snap.as_ref().map(|s| s.id).unwrap_or(0);
            assert_ne!(first_id, 0, "{label}: SidebarSnapCache must be eligible and populate snap.id");
            let second_def = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env_def).unwrap();
            let second_id = second_def.snap.as_ref().map(|s| s.id).unwrap_or(0);
            assert_eq!(second_id, first_id, "{label}: second call must HIT SidebarSnapCache");

            let second_full = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env_cached).unwrap();
            let uncached = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env_uncached).unwrap();
            assert_eq!(
                serde_json::to_string(&second_full.value).unwrap(),
                serde_json::to_string(&uncached.value).unwrap(),
                "{label}: SidebarSnapCache hit must be byte-for-byte identical to uncached"
            );
        }

        // Verify live `UsageSet` (which does NOT bump `sidebar_rev`) still refreshes `projectPage.project.usage` on cache HIT!
        let sr_before = st.sidebar_rev;
        st.apply(&json!({"$":"UsageSet","thread":"t1","used":12345,"window":200000,"at":now_s}));
        assert_eq!(st.sidebar_rev, sr_before, "UsageSet must not bump sidebar_rev");
        let req_pp = make_req(json!({"@ppage": ppage_key}));
        let env_cached = ViewEnv {
            hub_info: Some(&hub_info),
            cache: Some(&cache),
            world_key: Some(&wk),
            reg_keep: Some(&reg),
            mirrors: Some(&m),
            cached_merged: Some(&cm),
            defer_snap: false,
            ..ViewEnv::default()
        };
        let env_uncached = ViewEnv {
            hub_info: Some(&hub_info),
            cached_merged: Some(&cm),
            defer_snap: false,
            ..ViewEnv::default()
        };
        let hit_after_usage = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_pp, env_cached).unwrap();
        let uncached_after_usage = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_pp, env_uncached).unwrap();
        assert_eq!(
            serde_json::to_string(&hit_after_usage.value).unwrap(),
            serde_json::to_string(&uncached_after_usage.value).unwrap(),
            "projectPage on SidebarSnapCache hit must reflect live UsageSet changes"
        );
    }

    #[test]
    #[ignore]
    fn bench_present_unified_with_runon_look_ppage() {
        let now_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        for p in 0..40 {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p}"),"root":format!("/work/p{p}"),"at":now_s - 5000 + p as u64}));
            for t in 0..25 {
                let tid = format!("t{p}_{t}");
                let at = now_s - 1000 + (p * 25 + t) as u64;
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Task {t}"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":at}));
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
            }
        }
        let m = crate::mirror::Mirrors::default();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let (join, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let cm = super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec);
        let un = Unified { far: &join.far, marks: &marks, here: "laptop", rows: &join.rows };
        let ppage_key = join.rows.get("p0").and_then(|r| r["key"].as_str()).unwrap_or("p0").to_string();
        let wk = WorldKey::of(&st, &far_vec, &m, &reg);
        let hub_info = json!({});
        let req = json!({
            "nativeSidebar": 1, "hub": "H", "viewId": "v1", "generation": "1", "epoch": "1", "now": now_s * 1000,
            "client": {"kind": "desktop"}, "target": {"kind": "thread", "id": "t0_0"}, "noOverlay": true,
            "nativeKey": "00112233445566778899aabbccddeeff",
            "session": {"sel": "t0_0", "open": {}, "drafts": {"@runon.p0": "here", "@look": "p1", "@ppage": ppage_key}},
            "local": {}, "window": {"remaining": 0}, "page": {"thread": "t0_0", "rows": []},
        });

        // Uncached / miss
        let miss_iters = 20;
        let t_miss = std::time::Instant::now();
        for _ in 0..miss_iters {
            let env = ViewEnv { hub_info: Some(&hub_info), cached_merged: Some(&cm), defer_snap: true, ..ViewEnv::default() };
            std::hint::black_box(recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap());
        }
        let miss_ms = t_miss.elapsed().as_secs_f64() * 1e3 / miss_iters as f64;

        // Cached / SidebarSnapCache hit
        let cache = std::sync::Mutex::new(RecentCache::default());
        let env = ViewEnv {
            hub_info: Some(&hub_info), cache: Some(&cache), world_key: Some(&wk),
            reg_keep: Some(&reg), mirrors: Some(&m), cached_merged: Some(&cm), defer_snap: true, ..ViewEnv::default()
        };
        let first = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();
        let first_id = first.snap.as_ref().map(|s| s.id).unwrap_or(0);
        assert_ne!(first_id, 0);
        let hit_iters = 200;
        let t_hit = std::time::Instant::now();
        for _ in 0..hit_iters {
            let res = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req, env).unwrap();
            assert_eq!(res.snap.as_ref().map(|s| s.id).unwrap_or(0), first_id);
            std::hint::black_box(res);
        }
        let hit_ms = t_hit.elapsed().as_secs_f64() * 1e3 / hit_iters as f64;
        eprintln!("PERF_SIDEBAR_DRAFTS (1000 threads, @runon+@look+@ppage): miss={miss_ms:.3}ms -> hit={hit_ms:.3}ms ({:.1}x)", miss_ms / hit_ms.max(0.0001));
    }

    #[test]
    fn perf_9500_unified_tail_usage_ppage_and_sidebar_rev_bench() {
        super::super::thread::clear_timeline_cache_for_test();
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        // 90 projects x ~106 threads = 9,540 threads, ~122k settings
        for p in 0..90usize {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p}"),"root":format!("/work/p{p}"),"at":base_s - 86400 * 30 - p as u64}));
            for j in 0..106usize {
                let idx = p * 106 + j;
                let tid = format!("t{idx}");
                let act = if j < 2 { base_s - 300 - (idx as u64 % 200) } else if j < 6 { base_s - 86400 - (idx as u64 % 3600) } else { base_s - 86400 * 20 - (idx as u64 % 86400) };
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {p}-{j}"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":act}));
                if j >= 5 { st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":act + 10})); }
                for k in 0..12usize {
                    let key = match k {
                        0 => format!("tok.t.{tid}"), 1 => format!("tok.tm.{tid}"), 2 => format!("usage.{tid}"),
                        3 => format!("turn.last.{tid}"), 4 => format!("autosettle.output.{tid}"), 5 => format!("autosettle.read.{tid}"),
                        6 => format!("effort.{tid}"), 7 => format!("summary.{tid}"), 8 => format!("turn.speed.{tid}"),
                        9 => format!("turn.dur.{tid}"), 10 => format!("told.{tid}"), _ => format!("seen.{tid}"),
                    };
                    let val = match k {
                        0 => "12/120000/35000/500000/12000/0/45000000/12/12",
                        1 => "claude|claude-sonnet-4-5|12/120000/35000/500000/12000/0/45000000/12/12",
                        2 => "45000/200000",
                        3 => "10000/5000/20000/1000/0/1500000/1779999900/irwo/claude|claude-sonnet-4-5",
                        _ => "1",
                    };
                    st.settings.insert(key, val.into());
                }
            }
        }
        // Wire 200 delegated subthreads under lead thread `t0` to model a real swarm/lead thread.
        for k in 1..=200usize {
            let child = format!("t{k}");
            st.apply(&json!({"$":"TaskDelegated","task":format!("task-{k}"),"parent":"t0","child":child,"depth":1,"at":base_s - 500}));
        }
        st.settings.insert("onboard.done".into(), "1".into());
        st.settings.insert("tok.tr.t0".into(), format!("40000/1500000/45000/{}/claude-sonnet-4-5 35000/1200000/40000/{}/claude-sonnet-4-5", base_s - 60, base_s - 180));

        // 1. Parity & invalidation for usage_and_chip cache
        let (u1, c1) = super::super::keys::usage_and_chip(&st, "t0", base_s);
        let (u2, c2) = super::super::keys::usage_and_chip(&st, "t0", base_s);
        assert_eq!(u1, u2, "usage_and_chip cache hit must match");
        assert_eq!(c1, c2, "tok_chip cache hit must match");
        // Non-usage event must NOT bump usage_global_rev or usage_thread_rev
        let ug_before = st.usage_global_rev;
        let ut_before = st.usage_thread_rev("t0");
        st.apply(&json!({"$":"SettingSet","key":"liveness.t0","value":"{\"stalled\":false,\"reason\":\"\"}","at":base_s + 1}));
        st.apply(&json!({"$":"SettingSet","key":"mail.private.done.b0","value":"1","at":base_s + 1}));
        assert_eq!(st.usage_global_rev, ug_before, "non-usage settings must not bump usage_global_rev");
        assert_eq!(st.usage_thread_rev("t0"), ut_before, "non-usage settings must not bump usage_thread_rev");
        // Ago boundary must invalidate: `last_at = 1779999900`, `base_s = 1780000000` (s=100 -> 2 min ago); at +50s (s=150 -> 3 min ago)
        let (u_later, _) = super::super::keys::usage_and_chip(&st, "t0", base_s + 50);
        assert_ne!(u1, u_later, "usage_and_chip must recompute across ago boundary");
        // Usage mutation must bump usage_thread_rev (not usage_global_rev) and invalidate immediately
        st.apply(&json!({"$":"UsageSet","thread":"t0","used":90000,"window":200000,"at":base_s + 2}));
        assert_eq!(st.usage_global_rev, ug_before, "per-thread UsageSet must not bump usage_global_rev");
        assert_ne!(st.usage_thread_rev("t0"), ut_before, "UsageSet must bump usage_thread_rev");
        let (_, c_after) = super::super::keys::usage_and_chip(&st, "t0", base_s);
        assert_ne!(c1, c_after, "tok_chip must update immediately after UsageSet");

        // 2. Parity & invalidation for project_usage cache
        let pu1 = super::super::keys::project_usage(&st, "p0");
        let pu2 = super::super::keys::project_usage(&st, "p0");
        assert_eq!(pu1, pu2, "project_usage cache hit must match");

        // 3. Audit newly added NON_SIDEBAR_PREFIXES: none bump sidebar_rev, all sidebar-read settings still return true
        let sr_before = st.sidebar_rev;
        for (i, k) in [
            "limit.codex.five_hour", "limit.antigravity.daily", "limits.on", "task.budget.t0",
            "mail.private.done.b0", "mail.private.tell.batch.b0", "mail.private.said.l0",
            "mail.private.handed.l0", "mail.private.note.l0", "mail.private.told.b0.k",
            "mail.private.input.l0", "mail.push.t0", "stopped.m1", "failed.m1", "stop.m1",
            "fail.m1", "effort:m1", "launched.t0", "probe:b1", "layout:p0", "halt.t0",
            "review.ro.t0", "fork.t0", "thread.config.hold.t0", "watchdog.t0", "star.nudge.t0",
            "notify.sound", "buy.t0", "order.quote.t0", "order.pick.t0", "bot.tools.p1",
            "machine.steps.hide.p1", "eda.project.p0", "telemetry.share", "update.channel", "onboard.step",
        ].iter().enumerate() {
            assert!(!crate::state::setting_affects_sidebar(k), "{k} must be skipped by setting_affects_sidebar");
            st.apply(&json!({"$":"SettingSet","key":k,"value":format!("v{i}"),"at":base_s + 3}));
        }
        assert_eq!(st.sidebar_rev, sr_before, "newly audited non-sidebar settings must not bump sidebar_rev");
        for k in ["mail.private.owner.t0", "launch.t0", "bg.t0", "watch.t0", "order.wait.t0", "order.state.t0"] {
            assert!(crate::state::setting_affects_sidebar(k), "{k} MUST still affect sidebar");
        }

        // 4. Microbenchmarks at 9.5k-thread / 122k-setting scale (before = cold miss, after = cached hit)
        let iters = 50usize;
        let t0 = std::time::Instant::now();
        for i in 0..iters {
            st.usage_global_rev = st.usage_global_rev.wrapping_add(1);
            std::hint::black_box(super::super::keys::usage_and_chip(&st, "t0", base_s + (i as u64 % 2)));
        }
        let usage_miss_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;
        let _ = super::super::keys::usage_and_chip(&st, "t0", base_s);
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::super::keys::usage_and_chip(&st, "t0", base_s));
        }
        let usage_hit_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            st.usage_global_rev = st.usage_global_rev.wrapping_add(1);
            std::hint::black_box(super::super::keys::project_usage(&st, "p0"));
        }
        let pusage_miss_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;
        let _ = super::super::keys::project_usage(&st, "p0");
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::super::keys::project_usage(&st, "p0"));
        }
        let pusage_hit_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;

        // 5. present.unified HIT (200-kid lead thread + @ppage) and MISS
        let m = crate::mirror::Mirrors::default();
        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let (join, mm_fresh) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let cm = super::super::merged::CachedMerged::from_merged(&mm_fresh, &st, &far_vec);
        let un = Unified { far: &join.far, marks: &marks, here: "laptop", rows: &join.rows };
        let ppage_key = join.rows.get("p0").and_then(|r| r["key"].as_str()).unwrap_or("p0").to_string();
        let hub_info = json!({"models": r#"{"claude":["claude-sonnet-4-5"]}"#, "modelsProbedHere": true});
        let models_val: Arc<Value> = Arc::new(serde_json::from_str(hub_info["models"].as_str().unwrap()).unwrap());
        let cache = std::sync::Mutex::new(RecentCache::default());
        let mut wk = WorldKey::of(&st, &far_vec, &m, &reg);
        wk.roots_gen = 0; wk.hw_gen = 0;
        let env = ViewEnv {
            hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true),
            cache: Some(&cache), world_key: Some(&wk), reg_keep: Some(&reg), mirrors: Some(&m),
            cached_merged: Some(&cm), emit_cache_tags: false, defer_snap: true, ..ViewEnv::default()
        };
        let req_pp = json!({
            "nativeSidebar": 1, "hub": "h", "generation": "g1", "epoch": "e1",
            "viewId": "v1", "nativeKey": "00112233445566778899aabbccddeeff",
            "client": {"kind": "desktop"}, "target": {"kind": "thread", "id": "t0"}, "noOverlay": true,
            "now": base_s * 1000, "local": {},
            "session": {"sel": "t0", "open": {"p0": true}, "drafts": {"@view.on": "t0", "@ppage": ppage_key}},
            "window": {"remaining": 0}, "page": {"thread": "t0", "before": 0, "rows": []}
        });
        let _ = recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_pp, env).unwrap();
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_pp, env).unwrap());
        }
        let unified_hit_pp_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let miss_iters = 10usize;
        let t0 = std::time::Instant::now();
        for i in 0..miss_iters {
            let mut wk_m = wk.clone();
            wk_m.st.sidebar_rev = wk_m.st.sidebar_rev.wrapping_add(i as u64 + 1);
            let env_m = ViewEnv { world_key: Some(&wk_m), ..env };
            std::hint::black_box(recent_unified_with_merged_env_presented(&st, &far_vec, &un, None, &req_pp, env_m).unwrap());
        }
        let unified_miss_pp_ms = t0.elapsed().as_secs_f64() * 1e3 / miss_iters as f64;

        // 6. Realistic 500-kid usage_and_chip (with real tab-separated tok.tm.* mix lines) + JoinKey miss
        for k in 1..=500usize {
            let child = format!("t{k}");
            if k > 200 {
                st.apply(&json!({"$":"TaskDelegated","task":format!("task-{k}"),"parent":"t0","child":child,"depth":1,"at":base_s - 500}));
            }
            st.settings.insert(
                format!("tok.tm.{child}"),
                "claude|claude-sonnet-4-5\t12/120000/35000/500000/12000/0/45000000/12/12/0/0\ncodex|gpt-6\t4/40000/10000/0/8000/0/15000000/4/4/4/0".into(),
            );
        }
        st.usage_global_rev = st.usage_global_rev.wrapping_add(1);
        let t0 = std::time::Instant::now();
        for i in 0..iters {
            st.usage_global_rev = st.usage_global_rev.wrapping_add(1);
            std::hint::black_box(super::super::keys::usage_and_chip(&st, "t0", base_s + (i as u64 % 2)));
        }
        let usage_500_miss_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;
        let _ = super::super::keys::usage_and_chip(&st, "t0", base_s);
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::super::keys::usage_and_chip(&st, "t0", base_s));
        }
        let usage_500_hit_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let join_iters = 20usize;
        let t0 = std::time::Instant::now();
        for _ in 0..join_iters {
            let (jj, mm) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
            let cm_j = super::super::merged::CachedMerged::from_merged(&mm, &st, &far_vec);
            std::hint::black_box((jj, cm_j));
        }
        let join_miss_ms = t0.elapsed().as_secs_f64() * 1e3 / join_iters as f64;

        eprintln!(
            "PERF_9500_TAIL: usage_200kids(miss={usage_miss_ms:.3}ms -> hit={usage_hit_ms:.3}ms) | usage_500kids_realmix(miss={usage_500_miss_ms:.3}ms -> hit={usage_500_hit_ms:.3}ms) | project_usage_9.5k(miss={pusage_miss_ms:.3}ms -> hit={pusage_hit_ms:.3}ms) | join_miss_9.5k={join_miss_ms:.3}ms | unified_ppage(hit={unified_hit_pp_ms:.3}ms, miss={unified_miss_pp_ms:.3}ms)"
        );
    }

    #[test]
    fn hydrate_project_page_cache_invalidation_and_delta_parity() {
        let d = crate::plat::tmp::canonical("ppage-cache-inval");
        let root = d.to_string_lossy().to_string();
        std::fs::write(d.join("board.kicad_pro"), "{}").unwrap();
        std::fs::write(d.join("board.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(d.join("board.kicad_sch"), "(kicad_sch)").unwrap();
        super::super::viewer::forget_root_scan(&root);

        let now = 1_780_000_000u64;
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Main PCB","root":root,"at":now - 1000}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Route power","at":now - 200}));
        st.apply(&json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"Review BOM","at":now - 100}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.pagehost.t2","value":"1","at":now - 100}));
        let rows = super::super::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let key = rows[0].key.clone();
        let open = HashSet::new();
        let c = super::super::sections::Ctx { hub: "h", now, query: "", open: &open, selected: "t1" };
        let base_pp = super::super::sections::page(&st, &rows, &key, &c, false);
        let cache = std::sync::Mutex::new(RecentCache::default());
        let info0 = json!({});

        // 1. Hit returns same monotonic id and Arc pointer
        let (id1, v1) = hydrate_project_page_cached(100, &base_pp, &st, "t1", &info0, Some(&cache));
        let (id2, v2) = hydrate_project_page_cached(100, &base_pp, &st, "t1", &info0, Some(&cache));
        assert_eq!(id1, id2);
        assert!(Arc::ptr_eq(&v1, &v2), "cache hit must reuse Arc<Value> with zero clones");
        assert_eq!(v1["host"], "t1");
        assert_eq!(v1["hostQuiet"], false);

        // 2. UsageSet invalidates cache and refreshes projectPage.project.usage
        st.apply(&json!({"$":"SettingSet","key":"tok.tm.t1","value":"claude|claude-sonnet-4-5\t1/1000/500/0/0/0/1000/1/1/0/0","at":now - 50}));
        let (id_usage, v_usage) = hydrate_project_page_cached(100, &base_pp, &st, "t1", &info0, Some(&cache));
        assert_ne!(id_usage, id1, "usage change must invalidate hydrated ppage cache");
        assert_ne!(v_usage["project"]["usage"], v1["project"]["usage"]);

        // 3. host change (different side_sel) invalidates cache (t2 has pagehost=1 -> hostQuiet=true)
        let (id_host, v_host) = hydrate_project_page_cached(100, &base_pp, &st, "t2", &info0, Some(&cache));
        assert_ne!(id_host, id_usage, "host change must invalidate hydrated ppage cache");
        assert_eq!(v_host["host"], "t2");
        assert_eq!(v_host["hostQuiet"], true);

        // 4. hostQuiet change (host starts running) invalidates cache
        st.apply(&json!({"$":"TurnChanged","thread":"t2","state":"running","at":now - 10}));
        let (id_quiet, v_quiet) = hydrate_project_page_cached(100, &base_pp, &st, "t2", &info0, Some(&cache));
        assert_ne!(id_quiet, id_host, "hostQuiet change must invalidate hydrated ppage cache");
        assert_eq!(v_quiet["hostQuiet"], false);

        // 5. rail live signal change (hub_info rail.diff / rail.term) invalidates cache
        let info_diff = json!({"rail.diff": "{\"t2\":3}", "rail.term": "{\"t2\":\"run\"}"});
        let (id_rail, v_rail) = hydrate_project_page_cached(100, &base_pp, &st, "t2", &info_diff, Some(&cache));
        assert_ne!(id_rail, id_quiet, "rail live signal change must invalidate hydrated ppage cache");
        assert_ne!(v_rail["rail"], v_quiet["rail"]);

        // 6. base_id change invalidates cache
        let (id_base, _) = hydrate_project_page_cached(101, &base_pp, &st, "t2", &info_diff, Some(&cache));
        assert_ne!(id_base, id_rail, "base_id change must invalidate hydrated ppage cache");

        // 7. Delta parity between deferred and full projectPage
        let full_a = json!({"shown": {"sections": [], "projectPage": (*v_quiet).clone()}});
        let full_b = json!({"shown": {"sections": [], "projectPage": (*v_rail).clone()}});
        let def_a = json!({"shown": {"sections": [], "projectPage": null}});
        let def_b = json!({"shown": {"sections": [], "projectPage": null}});
        let ctx_change = crate::delta::SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: Some((id_quiet, v_quiet.as_ref())),
            new_project_page: Some((id_rail, v_rail.as_ref())),
            old_window: None, new_window: None,
        };
        let ops_def = crate::delta::diff_with_snaps(&def_a, &def_b, &ctx_change).unwrap();
        let ops_full = crate::delta::diff(&full_a, &full_b).unwrap();
        assert_eq!(ops_def, ops_full);

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn perf_ppage_kicad_scan_bench() {
        let d = crate::plat::tmp::canonical("perf-ppage-kicad-scan-bench");
        let root = d.to_string_lossy().to_string();
        // Realistic hardware project tree with nested dirs + KiCad project files
        let board_dir = d.join("boards").join("controller");
        std::fs::create_dir_all(&board_dir).unwrap();
        std::fs::write(board_dir.join("controller.kicad_pro"), "{}").unwrap();
        std::fs::write(board_dir.join("controller.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(board_dir.join("controller.kicad_sch"), "(kicad_sch)").unwrap();
        for dir_i in 0..12usize {
            let sub = d.join(format!("firmware/mod_{dir_i}/src"));
            std::fs::create_dir_all(&sub).unwrap();
            for f_i in 0..8usize {
                std::fs::write(sub.join(format!("file_{f_i}.rs")), "// stub\n").unwrap();
            }
        }
        super::super::viewer::forget_root_scan(&root);

        let now = 1_780_000_000u64;
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p0","title":"Controller PCB","root":root,"at":now - 50_000}));
        for pi in 1..80usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{pi}"),"title":format!("Project {pi}"),"root":format!("/tmp/p{pi}"),"at":now - 40_000 + pi as u64}));
        }
        for ti in 0..400usize {
            let tid = format!("t{ti:04}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p0","title":format!("Thread {ti}"),"at":now - 10_000 + ti as u64}));
            if ti < 360 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":now - 9_000 + ti as u64}));
                st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":now - 8_000 + ti as u64}));
            }
        }
        let rows = super::super::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let key = rows.iter().find(|r| r.here.as_deref() == Some("p0")).unwrap().key.clone();
        let open = HashSet::new();
        let c = super::super::sections::Ctx { hub: "h", now, query: "", open: &open, selected: "t0399" };
        let base_pp = super::super::sections::page(&st, &rows, &key, &c, false);
        let cache = std::sync::Mutex::new(RecentCache::default());
        let info = json!({});

        // Warm caches
        let _ = super::super::viewer::rail_sources(&root);
        let (pp_id, pp_arc) = hydrate_project_page_cached(1, &base_pp, &st, "t0399", &info, Some(&cache));

        let iters = 200usize;
        // 1. Uncached open_findings(&root) vs cached page_rail (open_findings_for_pro)
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(crate::files::kicad::checkrun::open_findings(&root));
        }
        let uncached_findings_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(page_rail(&st, "p0", &root, "t0399", &info));
        }
        let cached_page_rail_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        // 2. Uncached hydrate (deep clone + uncached open_findings) vs hydrate_project_page_cached hit
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let mut pp = base_pp.clone();
            if let Some(proj) = pp.get_mut("project").and_then(Value::as_object_mut) {
                proj.insert("usage".into(), super::super::keys::project_usage(&st, "p0"));
            }
            let _ = crate::files::kicad::checkrun::open_findings(&root);
            let (rail, host) = page_rail(&st, "p0", &root, "t0399", &info);
            pp["hostQuiet"] = json!(super::super::sections::page_host_quiet(&st, &host));
            pp["rail"] = rail;
            pp["host"] = json!(host);
            std::hint::black_box(pp);
        }
        let hydrate_before_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(hydrate_project_page_cached(1, &base_pp, &st, "t0399", &info, Some(&cache)));
        }
        let hydrate_after_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        // 3. sections::page (400 threads, 80 projects)
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::super::sections::page(&st, &rows, &key, &c, false));
        }
        let sections_page_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        // 4. view.delta with projectPage open: full delta::diff vs deferred O(1) skip (distinct allocations)
        let full_body_1 = json!({"shown": {"sections": [], "projectPage": (*pp_arc).clone()}});
        let full_body_2 = full_body_1.clone();
        let def_body_1 = json!({"shown": {"sections": [], "projectPage": null}});
        let def_body_2 = def_body_1.clone();
        let ctx_skip = crate::delta::SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: Some((pp_id, pp_arc.as_ref())),
            new_project_page: Some((pp_id, pp_arc.as_ref())),
            old_window: None, new_window: None,
        };
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(crate::delta::diff(&full_body_1, &full_body_2).unwrap());
        }
        let delta_before_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(crate::delta::diff_with_snaps(&def_body_1, &def_body_2, &ctx_skip).unwrap());
        }
        let delta_after_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        eprintln!(
            "PERF_PPAGE_KICAD_BENCH: open_findings_uncached={uncached_findings_us:.1}us | page_rail_cached={cached_page_rail_us:.1}us | hydrate_ppage(before={hydrate_before_us:.1}us -> after={hydrate_after_us:.1}us, {:.1}x) | sections_page_400th_80proj={sections_page_us:.1}us | delta_ppage(before={delta_before_us:.1}us -> after={delta_after_us:.1}us, {:.1}x)",
            hydrate_before_us / hydrate_after_us.max(0.1),
            delta_before_us / delta_after_us.max(0.1),
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    #[ignore]
    fn perf_10k_settings_delta_join_bench() {
        let mut st = State::new();
        st.lean = true;
        let base_s = crate::hub::now_ms() / 1000;
        let today = crate::state::fam::day_of(base_s);
        // 90 projects x ~113 threads = 10,170 threads + 186 rooms + 12 bots + ~134,000 settings
        for p in 0..90 {
            let pid = format!("p{p}");
            st.apply(&json!({"$": "ProjectCreated", "id": pid, "title": format!("Project {p}"), "root": format!("/home/user/proj/{p}"), "at": base_s - 500_000 + p as u64}));
            if p % 5 == 0 {
                st.settings.insert(format!("project.icon.{pid}"), "cpu".into());
                st.settings.insert(format!("project.color.{pid}"), "blue".into());
            }
            if p % 10 == 0 {
                st.settings.insert(format!("sidebar.pin.local:/home/user/proj/{p}"), (base_s - 1000 + p as u64).to_string());
            }
        }
        for b in 0..12 {
            st.apply(&json!({"$": "BotSet", "id": format!("b{b}"), "name": format!("Bot{b}"), "at": base_s - 1000}));
        }
        for r in 0..186 {
            st.apply(&json!({"$": "RoomSet", "id": format!("r{r}"), "name": format!("room-{r}"), "at": base_s - 2000 + r as u64}));
        }
        let mut t_idx = 0usize;
        for p in 0..90 {
            let pid = format!("p{p}");
            for j in 0..113 {
                let tid = format!("t{t_idx}");
                let act = base_s - ((t_idx as u64) * 37) % 400_000;
                st.apply(&json!({"$": "ThreadCreated", "id": tid, "project": pid, "title": format!("Task {t_idx} on project {p}"), "at": act}));
                st.apply(&json!({"$": "ProviderSet", "id": tid, "provider": if t_idx % 3 == 0 { "codex" } else { "claude" }, "model": if t_idx % 3 == 0 { "gpt-5.4" } else { "claude-opus-4-6" }, "at": act}));
                // Realistic ~13 settings per thread (~132k settings total)
                st.settings.insert(format!("tok.t.{tid}"), format!("{}/{}/{}/{}/{}/0/{}/{}/{}", 1 + (t_idx % 20), 10000 + t_idx * 10, 50000, 2000, 4000, (t_idx as u64 + 1) * 5_000_000, 1 + (t_idx % 20), 1 + (t_idx % 20)));
                if t_idx % 4 == 0 {
                    st.settings.insert(format!("tok.tm.{tid}"), format!("claude|claude-opus-4-6\t{}/{}/50000/2000/4000/0/{}/{}/{}/0/0", 1 + (t_idx % 10), 10000 + t_idx * 10, (t_idx as u64 + 1) * 3_000_000, 1 + (t_idx % 10), 1 + (t_idx % 10)));
                }
                if t_idx % 15 == 0 {
                    st.settings.insert(format!("tok.td.{tid}"), format!("{today}|2/5000/20000/1000/2000/0/10000000/2/2"));
                }
                if t_idx % 5 == 0 {
                    st.settings.insert(format!("effort.{tid}"), "high".into());
                }
                if t_idx % 7 == 0 {
                    st.settings.insert(format!("speed.{tid}"), "fast".into());
                }
                for extra in 0..10 {
                    st.settings.insert(format!("told.e{extra}.{tid}"), "1".into());
                }
                t_idx += 1;
            }
        }
        st.rebuild_pebble_index();

        let info = json!({"os": "linux", "arch": "x64", "client": {"kind": "desktop", "browser": "frames"}});
        let sess_root = json!({"open": {"settings": true}, "drafts": {}});
        let sess_acct = json!({"open": {"settings": true}, "drafts": {"@settings.page": "accounts"}});

        // 1. present.settings (root + accounts)
        let iters_s = 10;
        let t0 = std::time::Instant::now();
        for _ in 0..iters_s {
            std::hint::black_box(super::super::settings::view(&st, &sess_root, &info));
        }
        let settings_root_ms = t0.elapsed().as_secs_f64() * 1e3 / iters_s as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters_s {
            std::hint::black_box(super::super::settings::view(&st, &sess_acct, &info));
        }
        let settings_acct_ms = t0.elapsed().as_secs_f64() * 1e3 / iters_s as f64;

        // 2. present.recent.join (merged_projects_in + join_of + CachedMerged::from_merged)
        let m = crate::mirror::Mirrors::default();
        let reg = Arc::new(Vec::<super::super::merged::RegProject>::new());
        let iters_j = 10;
        let t0 = std::time::Instant::now();
        let mut merged_ms_sum = 0.0;
        let mut join_of_ms_sum = 0.0;
        let mut from_ms_sum = 0.0;
        for _ in 0..iters_j {
            let tm0 = std::time::Instant::now();
            let merged = super::super::merged::merged_projects_in(
                &st, &[], &|_| false, &|_| String::new(), &|_| String::new(), "local", &reg,
                &|r| format!("local:{r}"), &|_| String::new(),
            );
            merged_ms_sum += tm0.elapsed().as_secs_f64() * 1e3;
            let tj0 = std::time::Instant::now();
            let j = super::super::merged::join_of(&merged, &[]);
            join_of_ms_sum += tj0.elapsed().as_secs_f64() * 1e3;
            let tf0 = std::time::Instant::now();
            let cm = super::super::merged::CachedMerged::from_merged(&merged, &st, &[]);
            from_ms_sum += tf0.elapsed().as_secs_f64() * 1e3;
            std::hint::black_box((j, cm));
        }
        let join_total_ms = t0.elapsed().as_secs_f64() * 1e3 / iters_j as f64;

        // 3. view.delta on SidebarSnapCache MISS (1 thread changes activity -> same_snap_id == false)
        let cache = std::sync::Mutex::new(RecentCache::default());
        let merged0 = super::super::merged::merged_projects_in(
            &st, &[], &|_| false, &|_| String::new(), &|_| String::new(), "local", &reg,
            &|r| format!("local:{r}"), &|_| String::new(),
        );
        let j0 = super::super::merged::join_of(&merged0, &[]);
        let cm0 = Arc::new(super::super::merged::CachedMerged::from_merged(&merged0, &st, &[]));
        let un0 = Unified { far: &j0.far, marks: &HashMap::new(), here: "local", rows: &j0.rows };
        let params_closed = json!({
            "hub": "h1", "nativeSidebar": 1, "noOverlay": true,
            "generation": "g1", "epoch": "e1", "viewId": "v1",
            "nativeKey": "00112233445566778899aabbccddeeff",
            "target": {"kind": "thread", "id": "t0"},
            "session": {"sel": "t0", "open": {"p0": true, "p1": true}, "drafts": {"@view.on": "t0"}},
            "window": {"remaining": 10},
            "page": {"thread": "t0", "before": 0, "below": 10, "above": 0, "rows": [], "backendBefore": false},
            "local": {}, "info": info, "now": base_s * 1000,
            "viewDelta": {"version": 1, "token": "1"}
        });
        let params_settings = json!({
            "hub": "h1", "nativeSidebar": 1, "noOverlay": true,
            "generation": "g1", "epoch": "e1", "viewId": "v1",
            "nativeKey": "00112233445566778899aabbccddeeff",
            "target": {"kind": "thread", "id": "t0"},
            "session": {"sel": "t0", "open": {"p0": true, "p1": true, "settings": true}, "drafts": {"@view.on": "t0"}},
            "window": {"remaining": 10},
            "page": {"thread": "t0", "before": 0, "below": 10, "above": 0, "rows": [], "backendBefore": false},
            "local": {}, "info": info, "now": base_s * 1000,
            "viewDelta": {"version": 1, "token": "1"}
        });
        let wk0 = WorldKey::of(&st, &[], &m, &reg);
        let env0 = ViewEnv {
            cache: Some(&cache), world_key: Some(&wk0), reg_keep: Some(&reg),
            mirrors: Some(&m), cached_merged: Some(cm0.as_ref()),
            emit_cache_tags: true, defer_snap: true, ..Default::default()
        };
        let p1 = recent_unified_with_merged_env_presented(&st, &[], &un0, None, &params_closed, env0).unwrap();
        let p1_set = recent_unified_with_merged_env_presented(&st, &[], &un0, None, &params_settings, env0).unwrap();

        // Mutate 1 thread's activity -> bumps sidebar_rev -> SidebarSnapCache MISS!
        st.apply(&json!({"$": "TurnChanged", "id": "t5", "running": true, "at": base_s + 5}));
        let wk1 = WorldKey::of(&st, &[], &m, &reg);
        let env1 = ViewEnv {
            cache: Some(&cache), world_key: Some(&wk1), reg_keep: Some(&reg),
            mirrors: Some(&m), cached_merged: Some(cm0.as_ref()),
            emit_cache_tags: true, defer_snap: true, ..Default::default()
        };
        let p2 = recent_unified_with_merged_env_presented(&st, &[], &un0, None, &params_closed, env1).unwrap();
        let p2_set = recent_unified_with_merged_env_presented(&st, &[], &un0, None, &params_settings, env1).unwrap();

        let make_body = |v: &Value| {
            let mut body = serde_json::Map::with_capacity(4);
            for k in ["shown", "session", "window", "overlay"] {
                if let Some(val) = v.get(k) { body.insert(k.into(), val.clone()); }
            }
            Value::Object(body)
        };
        let b1 = make_body(&p1.value);
        let b2 = make_body(&p2.value);
        let b1_set = make_body(&p1_set.value);
        let b2_set = make_body(&p2_set.value);

        let inv_id_of = |p: &crate::presenter::Presented| p.snap.as_ref().map_or(0, |s| s.inv_id);
        let ctx_closed = crate::delta::SnapDiffCtx {
            old_snap: p1.snap.as_deref(), new_snap: p2.snap.as_deref(),
            old_bots_in_body: p1.snap_bots_in_body, new_bots_in_body: p2.snap_bots_in_body,
            skip_inv: inv_id_of(&p1) != 0 && inv_id_of(&p1) == inv_id_of(&p2),
            old_picker_agents: p1.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
            new_picker_agents: p2.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
            old_thread_entries: p1.thread_entries.as_ref(),
            new_thread_entries: p2.thread_entries.as_ref(),
            old_viewer_mech: p1.viewer_mech.as_ref(),
            new_viewer_mech: p2.viewer_mech.as_ref(),
            old_project_page: p1.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
            new_project_page: p2.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
            old_window: None, new_window: None,
        };
        let ctx_set = crate::delta::SnapDiffCtx {
            old_snap: p1_set.snap.as_deref(), new_snap: p2_set.snap.as_deref(),
            old_bots_in_body: p1_set.snap_bots_in_body, new_bots_in_body: p2_set.snap_bots_in_body,
            skip_inv: inv_id_of(&p1_set) != 0 && inv_id_of(&p1_set) == inv_id_of(&p2_set),
            old_picker_agents: p1_set.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
            new_picker_agents: p2_set.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
            old_thread_entries: p1_set.thread_entries.as_ref(),
            new_thread_entries: p2_set.thread_entries.as_ref(),
            old_viewer_mech: p1_set.viewer_mech.as_ref(),
            new_viewer_mech: p2_set.viewer_mech.as_ref(),
            old_project_page: p1_set.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
            new_project_page: p2_set.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
            old_window: None, new_window: None,
        };

        let iters_d = 20;
        let t0 = std::time::Instant::now();
        for _ in 0..iters_d {
            std::hint::black_box(crate::delta::diff_with_snaps(&b1, &b2, &ctx_closed).unwrap());
        }
        let delta_closed_ms = t0.elapsed().as_secs_f64() * 1e3 / iters_d as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters_d {
            std::hint::black_box(crate::delta::diff_with_snaps(&b1_set, &b2_set, &ctx_set).unwrap());
        }
        let delta_settings_ms = t0.elapsed().as_secs_f64() * 1e3 / iters_d as f64;

        // Per-shown-key breakdown on sidebar-miss frame (settings closed)
        let mut key_times: Vec<(String, f64, usize)> = Vec::new();
        let s1 = b1["shown"].as_object().unwrap();
        let s2 = b2["shown"].as_object().unwrap();
        for (k, v1) in s1 {
            let v2 = &s2[k];
            let r1 = p1.snap.as_deref().and_then(|sf| sf.get(k)).unwrap_or(crate::retained::PackedRef::Borrowed(v1));
            let r2 = p2.snap.as_deref().and_then(|sf| sf.get(k)).unwrap_or(crate::retained::PackedRef::Borrowed(v2));
            let tk = std::time::Instant::now();
            let mut ops_len = 0;
            for _ in 0..iters_d {
                let ops = crate::delta::diff(&r1, &r2).unwrap();
                ops_len = ops.len();
                std::hint::black_box(ops);
            }
            let ms = tk.elapsed().as_secs_f64() * 1e3 / iters_d as f64;
            if ms >= 0.01 {
                key_times.push((k.clone(), ms, ops_len));
            }
        }
        key_times.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        let bd: Vec<String> = key_times.iter().map(|(k, ms, ops)| format!("{k}={ms:.3}ms({ops}ops)")).collect();

        eprintln!(
            "PERF_10K_BASE ({} threads, {} projs, {} rooms, {} settings):\n  present.settings: root={settings_root_ms:.3}ms | accounts={settings_acct_ms:.3}ms\n  present.recent.join: total={join_total_ms:.3}ms (merged={:.3}ms, join_of={:.3}ms, from_merged={:.3}ms)\n  view.delta (sidebar-miss): closed={delta_closed_ms:.3}ms | settings_open={delta_settings_ms:.3}ms\n  view.delta per-key: {}",
            st.threads.len(), st.projects.len(), st.rooms_nav.len(), st.settings.len(),
            merged_ms_sum / iters_j as f64, join_of_ms_sum / iters_j as f64, from_ms_sum / iters_j as f64,
            bd.join(", "),
        );
    }

    #[tokio::test]
    async fn perf_10k_view_delta_jump_repro() {
        use crate::retained::release_hot_packed;
        let base_s: u64 = 1_750_000_000;
        let mut st = State::default();
        for p_i in 0..90usize {
            let pid = format!("p{p_i}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Hardware Project {p_i} Rev B"),"root":format!("/home/user/proj-{p_i}"),"at":base_s - 500_000 + p_i as u64}));
            if p_i < 15 {
                st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(base_s - p_i as u64 * 100).to_string(),"at":base_s - 100}));
            }
        }
        for t_i in 0..10_000usize {
            let tid = format!("t{t_i}");
            let pid = format!("p{}", t_i % 90);
            let at = base_s - (10_000 - t_i as u64) * 30;
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Board layout & DRC check #{t_i} for power rail"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":at}));
            if t_i >= 9970 {
                st.apply(&json!({"$":"TurnStarted","thread":tid,"at":at + 1}));
                if t_i >= 9990 {
                    st.apply(&json!({"$":"AskOpened","id":format!("ask-{t_i}"),"thread":tid,"kind":"approval","at":at + 2}));
                }
            } else if t_i % 50 == 0 {
                st.apply(&json!({"$":"ThreadPinned","id":tid,"pinned":true,"at":at + 1}));
            }
        }
        for c_i in 0..40usize {
            let tid = format!("chat-{c_i}");
            let at = base_s - (40 - c_i as u64) * 60;
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":crate::sidebar::CHATS,"title":format!("Quick chat {c_i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":at}));
        }
        for r_i in 0..160usize {
            let rid = format!("rm-{r_i}");
            if r_i < 60 {
                let state = if r_i < 20 { "active" } else { "done" };
                let pid = format!("p{}", r_i % 30);
                st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Swarm {r_i}"),"kind":"swarm","project":pid,"state":state,"members":format!("thread:t{}\nthread:t{}", 9000 + r_i * 2, 9000 + r_i * 2 + 1),"at":base_s - 500 + r_i as u64}));
            } else {
                st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Room {r_i}"),"kind":"room","project":"","state":"active","members":"","at":base_s - 500 + r_i as u64}));
            }
        }
        let m = crate::mirror::Mirrors::default();
        let far_vec: Vec<(String, &State)> = vec![];
        let marks: HashMap<String, Value> = HashMap::new();
        let reg: Arc<Vec<super::super::merged::RegProject>> = Arc::new(vec![]);
        let hub_info = json!({"models": r#"{"claude":["claude-sonnet-4-5","claude-opus-4-6"],"codex":["gpt-5.4"]}"#, "modelsProbedHere": true});
        let models_val: Arc<Value> = Arc::new(serde_json::from_str(hub_info["models"].as_str().unwrap()).unwrap());
        let cache = std::sync::Mutex::new(RecentCache::default());

        let present_once = |st: &State, now_s: u64| {
            let (j, mm_fresh) = join_full_with_merged_reg(st, &far_vec, &m, &reg);
            let cm = Arc::new(super::super::merged::CachedMerged::from_merged(&mm_fresh, st, &far_vec));
            let un = Unified { far: &j.far, marks: &marks, here: "laptop", rows: &j.rows };
            let req = json!({
                "nativeSidebar": 1, "hub": "h", "generation": "g1", "epoch": "e1",
                "viewId": "v1", "nativeKey": "00112233445566778899aabbccddeeff",
                "target": {"kind": "thread", "id": "t9999"}, "noOverlay": true,
                "now": now_s * 1000, "local": {},
                "session": {"sel": "t9999", "open": {}, "drafts": {}},
                "window": {"remaining": 0}, "page": {"thread": "t9999", "rows": []}
            });
            let mut wk = WorldKey::of(st, &far_vec, &m, &reg);
            wk.roots_gen = 0; wk.hw_gen = 0;
            let env = ViewEnv {
                hub_info: Some(&hub_info), models_val: Some(models_val.as_ref()), models_probed_here: Some(true),
                cache: Some(&cache), world_key: Some(&wk), reg_keep: Some(&reg), mirrors: Some(&m),
                cached_merged: Some(cm.as_ref()), emit_cache_tags: false, defer_snap: true, ..ViewEnv::default()
            };
            recent_unified_with_merged_env_presented(st, &far_vec, &un, None, &req, env).unwrap()
        };

        let p1 = present_once(&st, base_s);
        let snap1 = p1.snap.as_ref().unwrap().clone();
        for _ in 0..500 {
            if !snap1.has_pending() { break; }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        assert!(!snap1.has_pending(), "snap1 should settle");

        let mut total_w = 0usize;
        for &k in SNAP_SHOWN_KEYS {
            if let Some(v) = snap1.get(k) {
                let w = crate::json_budget::weight(&v);
                total_w += w;
                if w > 10_000 {
                    eprintln!("  FIELD {k:20}: weight={w:7} B");
                }
            }
        }
        eprintln!("  TOTAL snap1 weight={total_w} B, compressed={}", snap1.bytes());

        // Verify jump_rev does NOT bump on non-jump sidebar mutations (visit/fold/hide/bot/non-swarm room)
        // and that RecentCache.jump serves an O(1) hit sharing the exact same jump Packed Arc.
        let jr0 = st.jump_rev;
        let sr0 = st.sidebar_rev;
        st.apply(&json!({"$":"SettingSet","key":"sidebar.visit.p1","value":(base_s + 2).to_string(),"at":base_s + 2}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.fold.p2","value":(base_s + 2).to_string(),"at":base_s + 2}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.hide.t1","value":(base_s + 2).to_string(),"at":base_s + 2}));
        st.apply(&json!({"$":"RoomSet","id":"rm-999","name":"General","kind":"room","project":"","state":"active","members":"","at":base_s + 2}));
        assert_ne!(st.sidebar_rev, sr0, "sidebar_rev must bump on visit/fold/hide/room");
        assert_eq!(st.jump_rev, jr0, "jump_rev must NOT bump on visit/fold/hide/non-swarm room");
        let p_noj = present_once(&st, base_s + 2);
        let snap_noj = p_noj.snap.as_ref().unwrap().clone();
        assert!(snap1.same_stream_fast("jump", &snap_noj), "jump must be O(1) shared Arc on non-jump sidebar_rev bump");

        // Mutate 1 thread so BOTH sidebar_rev AND jump_rev bump (typical live turn update)
        st.apply(&json!({"$":"ThreadCreated","id":"t10000","project":"p0","title":"New active turn","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":base_s + 5}));
        assert_ne!(st.jump_rev, jr0, "jump_rev MUST bump on ThreadCreated");
        let p2 = present_once(&st, base_s + 5);
        let snap2 = p2.snap.as_ref().unwrap().clone();

        // Measure HOT steady-state view.delta IMMEDIATELY after p2 (settled snap1 promoted into HOT_PACKED vs fresh Pending snap2)
        let b1 = json!({"shown": p1.value["shown"], "session": {"sel": "t9999"}, "window": {}, "overlay": null});
        let b2 = json!({"shown": p2.value["shown"], "session": {"sel": "t9999"}, "window": {}, "overlay": null});
        let ctx = crate::delta::SnapDiffCtx {
            old_snap: Some(snap1.as_ref()), new_snap: Some(snap2.as_ref()),
            old_bots_in_body: p1.snap_bots_in_body, new_bots_in_body: p2.snap_bots_in_body,
            skip_inv: snap1.inv_id != 0 && snap1.inv_id == snap2.inv_id,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let td_hot = std::time::Instant::now();
        let ops_hot = crate::delta::diff_with_snaps(&b1, &b2, &ctx).unwrap();
        let diff_hot_ms = td_hot.elapsed().as_secs_f64() * 1e3;
        let ops_len = ops_hot.len();

        // Verify exact equivalence with full-hydration diff(&hydrated_old, &hydrated_new)
        let mut h1 = b1.clone();
        let mut h2 = b2.clone();
        hydrate_shown_in_place(h1["shown"].as_object_mut().unwrap(), snap1.as_ref(), p1.snap_bots_in_body);
        hydrate_shown_in_place(h2["shown"].as_object_mut().unwrap(), snap2.as_ref(), p2.snap_bots_in_body);
        let ops_full = crate::delta::diff(&h1, &h2).unwrap();
        assert_eq!(ops_hot, ops_full, "hot diff_with_snaps must match full-hydration diff exactly");
        assert_eq!(crate::delta::apply(&ops_hot, &h1), h2, "applying hot ops must reproduce hydrated new body");

        let tjson = std::time::Instant::now();
        let _j = crate::delta::ops_into_json(ops_hot, "");
        let ops_json_ms = tjson.elapsed().as_secs_f64() * 1e3;

        // Time present.jump directly (miss cost)
        let (_j1, rows1) = join_full_with_merged_reg(&st, &far_vec, &m, &reg);
        let open_set = std::collections::HashSet::new();
        let c = super::super::sections::Ctx { hub: "h", now: base_s, selected: "t9999", open: &open_set, query: "" };
        let j_iters = 20usize;
        let tj0 = std::time::Instant::now();
        for _ in 0..j_iters {
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_groups(&st, &rows1, &Value::Null, &c, None, Some(Value::Null)));
        }
        let sections_plus_jump_ms = tj0.elapsed().as_secs_f64() * 1e3 / j_iters as f64;
        let tj1 = std::time::Instant::now();
        for _ in 0..j_iters {
            std::hint::black_box(super::super::sections::build_and_jump_cached_with_groups(&st, &rows1, &Value::Null, &c, Some(Value::Null), Some(Value::Null)));
        }
        let sections_only_ms = tj1.elapsed().as_secs_f64() * 1e3 / j_iters as f64;

        // Also measure COLD (post-idle-trim) diff_with_snaps when HOT_PACKED was cleared
        release_hot_packed();
        let td_cold = std::time::Instant::now();
        let ops_cold = crate::delta::diff_with_snaps(&b1, &b2, &ctx).unwrap();
        let diff_cold_ms = td_cold.elapsed().as_secs_f64() * 1e3;
        assert_eq!(ops_cold, ops_full, "cold diff_with_snaps must match full-hydration diff exactly");

        eprintln!(
            "PERF_10K_AFTER: present.sections={sections_only_ms:.3}ms | present.jump={:.3}ms | diff_with_snaps(hot)={diff_hot_ms:.3}ms | diff_with_snaps(cold)={diff_cold_ms:.3}ms | ops_into_json={ops_json_ms:.3}ms | ops={ops_len}",
            sections_plus_jump_ms - sections_only_ms
        );
    }

    #[test]
    #[ignore]
    fn perf_timeline_delta_join_bench() {
        use crate::presenter::DeferredEntries;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        // --- 1. view.delta: DeferredEntries base_id change + running tail (32 rich entries) ---
        let md_body = |i: usize| format!(
            "### Step {i}\n\nChecked net `VCC_3V3` and **U{i}** clearance in `boards/main/main.kicad_pcb`.\n\n{}",
            (0..8).map(|k| format!("- Item {k}: verified trace width **0.25 mm** and via drill `0.3 mm` on layer `F.Cu` ({i}.{k})\n")).collect::<String>()
        );
        let mk_entry = |i: usize, extra: &str| {
            let text = format!("{}{extra}", md_body(i));
            let blocks = bp_md::nodes_json(&bp_md::render(&text));
            json!({"id": format!("m{i}"), "kind": "assistant", "text": text, "blocks": blocks, "images": [], "stamp": "12:00"})
        };
        let rows1: Vec<Value> = (0..32).map(|i| mk_entry(i, "")).collect();
        let mut rows2 = rows1.clone();
        rows2[31] = mk_entry(31, "\nStreaming chunk added.");
        let working = Arc::new(json!({"id": "@working:t0", "kind": "assistant", "text": "Working", "blocks": bp_md::nodes_json(&bp_md::render("Working")), "images": [], "stamp": ""}));
        let de1 = DeferredEntries { base_id: 100, base: Arc::new(crate::retained::Packed::timeline(rows1)), tail: vec![Arc::clone(&working)] };
        let de2 = DeferredEntries { base_id: 101, base: Arc::new(crate::retained::Packed::timeline(rows2)), tail: vec![Arc::clone(&working)] };
        // Warm HOT_PACKED once (simulating steady-state active thread)
        let _ = de1.base_hot();
        let _ = de2.base_hot();
        let old_def = json!({"shown": {"thread": {"title": "T", "entries": Value::Null}}});
        let new_def = json!({"shown": {"thread": {"title": "T", "entries": Value::Null}}});
        let ctx = crate::delta::SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: Some(&de1), new_thread_entries: Some(&de2),
            old_viewer_mech: None, new_viewer_mech: None, old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let iters = 200usize;
        // Before simulation: materialize_cow() + diff() on every tick
        let t0 = Instant::now();
        for _ in 0..iters {
            let om = de1.materialize_cow();
            let nm = de2.materialize_cow();
            let o = json!({"shown": {"thread": {"title": "T", "entries": om.into_owned()}}});
            let n = json!({"shown": {"thread": {"title": "T", "entries": nm.into_owned()}}});
            std::hint::black_box(crate::delta::diff(&o, &n).unwrap());
        }
        let delta_before_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;
        // After: zero-clone diff_with_snaps using base_hot() + VirtualArray
        let t1 = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(crate::delta::diff_with_snaps(&old_def, &new_def, &ctx).unwrap());
        }
        let delta_after_ms = t1.elapsed().as_secs_f64() * 1e3 / iters as f64;

        // --- 2a. present.timeline: ProcessedBlocksCache cold bytes JSON re-parse vs hot-decoded tier ---
        let mut st = State::new();
        let dir = crate::plat::tmp::dir("perf-tl-swr");
        for d in 0..40 {
            let sub = dir.join(format!("dir_{d:02}")).join("sub");
            std::fs::create_dir_all(&sub).unwrap();
            if d == 25 {
                std::fs::write(sub.join("main.kicad_pcb"), "(kicad_pcb)").unwrap();
            }
        }
        let root_str = dir.to_string_lossy().to_string();
        let roots_arr = [root_str.as_str()];
        st.apply(&json!({"$": "ProjectCreated", "id": "p0", "title": "P0", "root": root_str, "at": 1}));
        st.apply(&json!({"$": "ThreadCreated", "id": "t0", "project": "p0", "title": "T0", "env": "local", "provider": "claude", "model": "", "branch": "", "worktree": "", "at": 2}));
        let mut page_rows: Vec<Value> = (0..32).map(|i| {
            json!({"id": format!("m{i}"), "msg": true, "role": "assistant", "akind": "", "text": md_body(i), "at": 100 + i as u64})
        }).collect();
        let session = json!({"drafts": {}, "folds": {}});
        let hub_info = json!({"models": "{}"});
        let make_params = |rows: &[Value], suffix: &str| {
            let mut r = rows.to_vec();
            r[31]["text"] = json!(format!("{}{suffix}", md_body(31)));
            json!({"page": {"thread": "t0", "rows": r, "pageSize": 32}, "now": 200_000})
        };
        // Prime caches
        super::super::thread::clear_timeline_cache_for_test();
        let p0 = make_params(&page_rows, " v0");
        let _ = super::super::thread::thread_object_checked_with_session_and_info_defer(&st, "h", "t0", &p0, &session, &hub_info, "", false, true).unwrap();

        // Simulate before (cold bytes tier only: release_buffers() clears hot tier before each streaming miss)
        let tl_iters = 50usize;
        let t_tl_before = Instant::now();
        for i in 1..=tl_iters {
            crate::retained::release_buffers();
            let p = make_params(&page_rows, &format!(" cold-{i}"));
            std::hint::black_box(super::super::thread::thread_object_checked_with_session_and_info_defer(&st, "h", "t0", &p, &session, &hub_info, "", false, true).unwrap());
        }
        let tl_before_ms = t_tl_before.elapsed().as_secs_f64() * 1e3 / tl_iters as f64;

        // After (hot-decoded ProcessedBlocksCache tier stays warm across streaming misses)
        let t_tl_after = Instant::now();
        for i in 1..=tl_iters {
            let p = make_params(&page_rows, &format!(" hot-{i}"));
            std::hint::black_box(super::super::thread::thread_object_checked_with_session_and_info_defer(&st, "h", "t0", &p, &session, &hub_info, "", false, true).unwrap());
        }
        let tl_after_ms = t_tl_after.elapsed().as_secs_f64() * 1e3 / tl_iters as f64;
        let _ = &mut page_rows;

        // --- 2b. bp-md::links: blocking BFS walk vs SWR stale hit ---
        let swr_iters = 100usize;
        let t_bfs = Instant::now();
        for _ in 0..swr_iters {
            std::hint::black_box(bp_md::links::rel_exists_in_roots(&roots_arr, "main.kicad_pcb"));
        }
        let bfs_ms = t_bfs.elapsed().as_secs_f64() * 1e3 / swr_iters as f64;
        let tiny_ttl = Duration::from_millis(1);
        assert!(bp_md::links::rel_exists_in_roots_cached_with_ttl(&roots_arr, "main.kicad_pcb", tiny_ttl));
        std::thread::sleep(Duration::from_millis(5));
        let t_swr = Instant::now();
        for _ in 0..swr_iters {
            std::hint::black_box(bp_md::links::rel_exists_in_roots_cached_with_ttl(&roots_arr, "main.kicad_pcb", tiny_ttl));
        }
        let swr_ms = t_swr.elapsed().as_secs_f64() * 1e3 / swr_iters as f64;

        // --- 3. present.recent.join at 101 projects / 12,000 threads / 160,000 settings + cold git roots ---
        let mut st_big = State::new();
        let git_base = crate::plat::tmp::dir("perf-join-roots");
        let mut cold_roots = Vec::new();
        for p in 0..101 {
            let root = if p < 20 {
                let r = git_base.join(format!("repo_{p:02}"));
                let g = r.join(".git");
                std::fs::create_dir_all(&g).unwrap();
                std::fs::write(g.join("config"), format!("[remote \"origin\"]\n\turl = https://github.com/org/repo-{p}.git\n")).unwrap();
                let s = r.to_string_lossy().to_string();
                cold_roots.push(s.clone());
                s
            } else {
                String::new()
            };
            st_big.apply(&json!({"$": "ProjectCreated", "id": format!("p{p}"), "title": format!("Proj {p}"), "root": root, "at": 1000 + p as u64}));
        }
        for t in 0..12_000 {
            st_big.apply(&json!({"$": "ThreadCreated", "id": format!("t{t}"), "project": format!("p{}", t % 101), "title": format!("Thread {t}"), "env": "local", "provider": "claude", "model": "", "branch": "", "worktree": "", "at": 2000 + t as u64}));
        }
        for s in 0..160_000 {
            st_big.settings.insert(format!("k.{s:06}"), "1".into());
        }
        let m = crate::mirror::Mirrors::default();
        let t_join_cold = Instant::now();
        std::hint::black_box(join_full_with_merged_reg(&st_big, &[], &m, &[]));
        let join_cold_ms = t_join_cold.elapsed().as_secs_f64() * 1e3;

        // Warm off-lock and measure on-lock join_full_with_merged_reg
        let missing = crate::mirror::missing_project_roots(cold_roots.iter().map(String::as_str));
        assert!(missing.is_empty());
        let join_iters = 20usize;
        let t_join_warm = Instant::now();
        for _ in 0..join_iters {
            std::hint::black_box(join_full_with_merged_reg(&st_big, &[], &m, &[]));
        }
        let join_warm_ms = t_join_warm.elapsed().as_secs_f64() * 1e3 / join_iters as f64;

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&git_base);
        eprintln!(
            "PERF_TIMELINE_DELTA_JOIN:\n  view.delta(32e+tail): before={delta_before_ms:.3}ms after={delta_after_ms:.3}ms ({:.1}x)\n  present.timeline(32e miss): before={tl_before_ms:.3}ms after={tl_after_ms:.3}ms ({:.1}x)\n  bp-md.rel_exists(bare design): before(BFS)={bfs_ms:.3}ms after(SWR)={swr_ms:.4}ms ({:.0}x)\n  present.recent.join(101p/12kt/160ks): cold_on_lock={join_cold_ms:.3}ms warm_after_offlock={join_warm_ms:.3}ms ({:.2}x)",
            delta_before_ms / delta_after_ms.max(1e-6),
            tl_before_ms / tl_after_ms.max(1e-6),
            bfs_ms / swr_ms.max(1e-6),
            join_cold_ms / join_warm_ms.max(1e-6),
        );
    }

    #[test]
    fn join_rev_ignores_hidden_chats_scratch_and_mail_run_threads() {
        let mut st = State::new();
        st.lean = true;
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/tmp/p1","at":10})));
        let jr0 = st.join_rev;
        // Hidden/non-project threads skipped by merged_projects_core must NOT bump join_rev.
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"c1","project":"chats","title":"Chat","env":"local","provider":"claude","model":"","branch":"","worktree":"","at":11})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"s1","project":"scratch","title":"Scratch","env":"local","provider":"claude","model":"","branch":"","worktree":"","at":12})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"mailcoord-123","project":"p1","title":"Mail","env":"local","provider":"claude","model":"","branch":"","worktree":"","at":13})));
        assert!(st.apply(&json!({"$":"RunSet","thread":"mailcoord-123","run":"r1","at":14})));
        assert!(st.apply(&json!({"$":"ThreadDeleted","id":"c1","at":15})));
        assert_eq!(st.join_rev, jr0, "chats/scratch/mail-run thread lifecycle must not bump join_rev");
        // A real project thread MUST bump join_rev.
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Real","env":"local","provider":"claude","model":"","branch":"","worktree":"","at":16})));
        assert_ne!(st.join_rev, jr0, "real project ThreadCreated must bump join_rev");
    }

    /// Comprehensive before/after benchmark for the 3 live dev-profile hotspots:
    /// 1. `tokio_cmd(Kind::Agent)` (pre_exec fork) vs `tokio_cmd_probe(Kind::Agent)` (posix_spawn) with resident heap
    /// 2. `present.timeline` 32-row page: cold linkable vs pre-warmed + lazy CachedPageSource HIT + post-trim 1-row append
    /// 3. `present.recent.join` (`join_full_with_merged_reg` + `CachedMerged::from_merged`) at 12,133 threads / 101 projects / 163,468 settings
    #[ignore]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn perf_fork_timeline_window_bench() {
        use std::time::Instant;

        // 1. Fork (tokio_cmd with pre_exec) vs posix_spawn (tokio_cmd_probe) with 256 MB resident memory
        let mut resident: Vec<u8> = vec![0u8; 256 << 20];
        for i in (0..resident.len()).step_by(4096) {
            resident[i] = (i & 0xff) as u8;
        }
        std::hint::black_box(resident.as_slice());

        #[cfg(unix)]
        let (fork_ms, probe_ms) = {
            let iters = 20usize;
            // Warmup
            let _ = crate::proc::tokio_cmd(crate::proc::Kind::Agent, "/bin/true").status().await;
            let _ = crate::proc::spawn_off_worker(crate::proc::tokio_cmd_probe(crate::proc::Kind::Agent, "/bin/true")).await.unwrap().wait().await;

            let t0 = Instant::now();
            for _ in 0..iters {
                let mut child = crate::proc::tokio_cmd(crate::proc::Kind::Agent, "/bin/true").spawn().unwrap();
                let _ = child.wait().await;
            }
            let fork_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;

            let t1 = Instant::now();
            for _ in 0..iters {
                let mut child = crate::proc::spawn_off_worker(crate::proc::tokio_cmd_probe(crate::proc::Kind::Agent, "/bin/true")).await.unwrap();
                let _ = child.wait().await;
            }
            let probe_ms = t1.elapsed().as_secs_f64() * 1e3 / iters as f64;
            (fork_ms, probe_ms)
        };
        #[cfg(not(unix))]
        let (fork_ms, probe_ms): (f64, f64) = (0.0, 0.0);
        drop(resident);

        // 2. present.timeline: 32-row rich markdown page (cold linkable vs pre-warmed, lazy hit, post-trim miss)
        let dir = crate::plat::tmp::dir("perf-3h-tl");
        std::fs::write(dir.join("main.rs"), "fn main() {}\n").unwrap();
        let mut st_tl = State::new();
        st_tl.lean = true;
        let base_at: u64 = 1_780_000_000;
        st_tl.apply(&json!({"$":"ProjectCreated","id":"p1","title":"App","root":dir.to_string_lossy(),"at":base_at}));
        st_tl.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Main","provider":"claude","model":"opus","at":base_at}));
        let mut rows: Vec<Value> = Vec::with_capacity(32);
        for i in 0..32usize {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let text = if role == "assistant" {
                format!(
                    "## Step {i}\nChecked `{}/main.rs` and `{}/missing_{i}.rs`.\n\n```rust\nfn step_{i}() -> usize {{ {} }}\n```\n- Verified item {i}\n- Next check #42",
                    dir.display(),
                    dir.display(),
                    i * 7
                )
            } else {
                format!("Please inspect step {i} in {}/main.rs", dir.display())
            };
            rows.push(json!([
                (i + 1).to_string(),
                (i + 1).to_string(),
                format!("m-{i}"),
                "t1",
                "",
                "msg",
                role,
                "",
                text,
                (base_at + i as u64 + 1).to_string()
            ]));
        }
        let fp = super::super::thread::fingerprint_rows(&rows, false);
        let pj_arc = Arc::new(json!({
            "thread": "t1",
            "rows": rows,
            "pageSize": 32,
            "backendBefore": false,
        }));
        let stub_params = json!({
            "now": (base_at + 120) * 1000,
            "page": {
                "thread": "t1",
                "before": 0,
                "backendBefore": false,
                "_fp": fp.to_json(),
                "_fpBb": false,
                "pageSize": 32,
            },
            "window": {"remaining": 0},
            "session": {"info": {}, "drafts": {}},
            "hubInfo": {},
        });
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});

        // Pre-warm linkable off-lock
        crate::files::share::warm_linkable_page_rows(pj_arc["rows"].as_array().unwrap());
        super::super::thread::clear_timeline_cache_for_test();
        let _g = super::super::thread::CachedPageGuard::set(Some(Arc::clone(&pj_arc)));
        let t_tl_cold = Instant::now();
        let _ = super::super::thread::thread_object_checked_with_session_and_info_defer(
            &st_tl, "h", "t1", &stub_params, &session, &hub_info, "", false, true,
        ).unwrap();
        let tl_cold_ms = t_tl_cold.elapsed().as_secs_f64() * 1e3;
        drop(_g);

        // Measure TimelineCache HIT with lazy CachedPageSource (zero page_json load)
        let lazy_loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ll = Arc::clone(&lazy_loads);
        let pj_for_lazy = Arc::clone(&pj_arc);
        let _g_lazy = super::super::thread::CachedPageGuard::set_source(Some(
            super::super::thread::CachedPageSource::lazy("t1".into(), move || {
                ll.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Arc::clone(&pj_for_lazy)
            }),
        ));
        let hit_iters = 200usize;
        let t_tl_hit = Instant::now();
        for _ in 0..hit_iters {
            std::hint::black_box(
                super::super::thread::thread_object_checked_with_session_and_info_defer(
                    &st_tl, "h", "t1", &stub_params, &session, &hub_info, "", false, true,
                ).unwrap(),
            );
        }
        let tl_hit_ms = t_tl_hit.elapsed().as_secs_f64() * 1e3 / hit_iters as f64;
        assert_eq!(lazy_loads.load(std::sync::atomic::Ordering::SeqCst), 0, "lazy page_json must never load on HIT");
        drop(_g_lazy);

        // Measure post-trim 1-row append (TimelineCache miss after release_hot_processed_blocks)
        super::super::thread::release_hot_processed_blocks();
        let mut rows2 = pj_arc["rows"].as_array().unwrap().clone();
        rows2.remove(0);
        rows2.push(json!(["33", "33", "m-32", "t1", "", "msg", "assistant", "", "Final update for step 32.", (base_at + 40).to_string()]));
        let fp2 = super::super::thread::fingerprint_rows(&rows2, false);
        let pj2 = Arc::new(json!({"thread": "t1", "rows": rows2, "pageSize": 32, "backendBefore": false}));
        let stub2 = json!({
            "now": (base_at + 125) * 1000,
            "page": {"thread": "t1", "before": 0, "backendBefore": false, "_fp": fp2.to_json(), "_fpBb": false, "pageSize": 32},
            "window": {"remaining": 0},
            "session": {"info": {}, "drafts": {}},
            "hubInfo": {},
        });
        let _g2 = super::super::thread::CachedPageGuard::set(Some(pj2));
        let t_tl_post_trim = Instant::now();
        let _ = super::super::thread::thread_object_checked_with_session_and_info_defer(
            &st_tl, "h", "t1", &stub2, &session, &hub_info, "", false, true,
        ).unwrap();
        let tl_post_trim_ms = t_tl_post_trim.elapsed().as_secs_f64() * 1e3;
        drop(_g2);

        // 3. present.recent.join (join_full_with_merged_reg + CachedMerged::from_merged) at 12,133 threads / 101 projects / 163,468 settings
        let mut st_big = State::new();
        st_big.lean = true;
        for p in 0..101usize {
            st_big.apply(&json!({"$": "ProjectCreated", "id": format!("p{p}"), "title": format!("Proj {p}"), "root": "", "at": 1000 + p as u64}));
        }
        for t in 0..12_133usize {
            st_big.apply(&json!({"$": "ThreadCreated", "id": format!("t{t}"), "project": format!("p{}", t % 101), "title": format!("Thread {t}"), "env": "local", "provider": "claude", "model": "", "branch": "", "worktree": "", "at": 2000 + t as u64}));
        }
        for s in 0..163_468usize {
            st_big.settings.insert(format!("k.{s:06}"), "1".into());
        }
        let m = crate::mirror::Mirrors::default();
        let join_iters = 10usize;
        let t_join = Instant::now();
        for _ in 0..join_iters {
            let (j, mm) = join_full_with_merged_reg(&st_big, &[], &m, &[]);
            let cm = super::super::merged::CachedMerged::from_merged(&mm, &st_big, &[]);
            std::hint::black_box((j, cm));
        }
        let join_ms = t_join.elapsed().as_secs_f64() * 1e3 / join_iters as f64;

        let _ = std::fs::remove_dir_all(&dir);
        eprintln!(
            "PERF_3_HOTSPOTS:\n  1. spawn (256MB RSS): tokio_cmd(fork)={fork_ms:.3}ms vs tokio_cmd_probe(posix_spawn)={probe_ms:.3}ms ({:.1}x)\n  2. present.timeline (32r): cold={tl_cold_ms:.3}ms | lazy_hit={tl_hit_ms:.4}ms (0 page_json loads) | post_trim_append={tl_post_trim_ms:.3}ms\n  3. present.recent.join (101p/12133t/163468s + CachedMerged): {join_ms:.3}ms",
            fork_ms / probe_ms.max(1e-6),
        );
    }

    #[test]
    fn present_recent_cold_cache_warming_is_nonblocking_and_bumps_views() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        let dir = crate::plat::tmp::dir("recent-cold-nonblocking");
        let make_tree = |prefix: &str, count: usize| -> Vec<String> {
            let mut roots = Vec::with_capacity(count);
            for i in 0..count {
                let p = dir.join(format!("{prefix}_{i:02}"));
                let git = p.join(".git");
                std::fs::create_dir_all(&git).unwrap();
                std::fs::write(
                    git.join("config"),
                    format!("[remote \"origin\"]\n\turl = https://github.com/acme/{prefix}-{i:02}.git\n"),
                )
                .unwrap();
                for sub_i in 0..4usize {
                    let sub = p.join(format!("src/mod_{sub_i}"));
                    std::fs::create_dir_all(&sub).unwrap();
                    std::fs::write(sub.join("lib.rs"), "// code\n").unwrap();
                }
                if i % 4 == 0 {
                    let bd = p.join("boards/main");
                    std::fs::create_dir_all(&bd).unwrap();
                    std::fs::write(bd.join("main.kicad_pro"), "{}").unwrap();
                }
                roots.push(p.to_string_lossy().to_string());
            }
            roots
        };

        let sync_roots = make_tree("sync_proj", 40);
        let async_roots = make_tree("async_proj", 40);
        let plain_root = dir.join("plain_non_git");
        std::fs::create_dir_all(&plain_root).unwrap();
        let plain_s = plain_root.to_string_lossy().to_string();

        // Prepare rows mentioning files so linkable cache is exercised too.
        let sync_rows: Vec<Value> = (0..16)
            .map(|i| {
                let f = format!("{}/src/mod_0/lib.rs", sync_roots[i]);
                json!({"kind": "msg", "role": "assistant", "text": format!("Edited {f} and checked {f}")})
            })
            .collect();
        let async_rows: Vec<Value> = (0..16)
            .map(|i| {
                let f = format!("{}/src/mod_0/lib.rs", async_roots[i]);
                json!({"kind": "msg", "role": "assistant", "text": format!("Edited {f} and checked {f}")})
            })
            .collect();

        // 1. Measure OLD synchronous cold warm-up cost (what present.recent used to do on request thread).
        let t_sync = Instant::now();
        crate::files::share::warm_linkable_page_rows(&sync_rows);
        crate::mirror::warm_missing_roots(&sync_roots);
        super::super::sections::warm_hardware_cache(&sync_roots);
        let sync_ms = t_sync.elapsed().as_secs_f64() * 1e3;

        // 2. Measure NEW non-blocking cold warm-up path (what present.recent now does on request thread).
        let root_bumps = Arc::new(AtomicUsize::new(0));
        let hw_bumps = Arc::new(AtomicUsize::new(0));
        let roots_gen0 = crate::mirror::roots_cache_gen();
        let hw_gen0 = super::super::sections::hw_cache_gen();

        let rb = root_bumps.clone();
        let hb = hw_bumps.clone();
        let t_async = Instant::now();
        crate::files::share::warm_linkable_page_rows_async(&async_rows, || {});
        crate::mirror::warm_missing_roots_async_then(async_roots.clone(), move || {
            rb.fetch_add(1, Ordering::Relaxed);
        });
        super::super::sections::warm_missing_hardware_async_then(async_roots.clone(), move || {
            hb.fetch_add(1, Ordering::Relaxed);
        });
        {
            let _nb_r = crate::mirror::NonblockingRootsGuard::enter();
            let _nb_h = super::super::sections::NonblockingHwGuard::enter();
            let _nb_s = crate::agents::skills::NonblockingSkillsGuard::enter();
            let _nb_l = crate::files::share::NonblockingLinkableGuard::enter();
            let refs: Vec<&str> = async_roots.iter().map(String::as_str).collect();
            let _meta = crate::mirror::origins_and_rels_of_roots(&refs);
            for r in &async_rows {
                let _ = crate::files::share::linkable(r["text"].as_str().unwrap());
            }
        }
        let async_ms = t_async.elapsed().as_secs_f64() * 1e3;

        // Wait for background warmers to finish and verify callbacks + cache population.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if crate::mirror::missing_project_roots(async_roots.iter().map(String::as_str)).is_empty()
                && super::super::sections::missing_hardware_roots(async_roots.iter().map(String::as_str)).is_empty()
                && root_bumps.load(Ordering::Relaxed) > 0
                && hw_bumps.load(Ordering::Relaxed) > 0
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert!(
            crate::mirror::missing_project_roots(async_roots.iter().map(String::as_str)).is_empty(),
            "background root warmer must populate all missing roots"
        );
        assert!(
            super::super::sections::missing_hardware_roots(async_roots.iter().map(String::as_str)).is_empty(),
            "background hardware warmer must populate all missing roots"
        );
        assert!(crate::mirror::roots_cache_gen() > roots_gen0, "roots_cache_gen must advance");
        assert!(super::super::sections::hw_cache_gen() > hw_gen0, "hw_cache_gen must advance");
        assert!(root_bumps.load(Ordering::Relaxed) >= 1, "root warmer must bump views when origins discovered");
        assert!(hw_bumps.load(Ordering::Relaxed) >= 1, "hardware warmer must bump views when hardware projects discovered");
        assert_eq!(crate::mirror::origin_of_root(&async_roots[0]), "github.com/acme/async_proj-00");

        // 3. Plain non-git / non-hardware folder must NOT trigger spurious view bumps.
        let spurious = Arc::new(AtomicUsize::new(0));
        let s1 = spurious.clone();
        let s2 = spurious.clone();
        crate::mirror::warm_missing_roots_async_then(vec![plain_s.clone()], move || {
            s1.fetch_add(1, Ordering::Relaxed);
        });
        super::super::sections::warm_missing_hardware_async_then(vec![plain_s.clone()], move || {
            s2.fetch_add(1, Ordering::Relaxed);
        });
        let deadline2 = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline2 {
            if crate::mirror::missing_project_roots([plain_s.as_str()]).is_empty()
                && super::super::sections::missing_hardware_roots([plain_s.as_str()]).is_empty()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(spurious.load(Ordering::Relaxed), 0, "empty non-git/non-hardware root must not spuriously bump views");

        eprintln!(
            "BENCH present.recent_cold_warm (40 projects + 16 rows): sync_before={sync_ms:.2}ms vs nonblocking_after={async_ms:.2}ms ({:.1}x faster)",
            sync_ms / async_ms.max(1e-3),
        );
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
            let bots_v = Value::Array(bots(&st, &far_vec, &un, "h1", now_s));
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
            let inv1 = Arc::new(InvValues { rooms: Arc::new(json!([])), groups_to: Arc::new(json!([])), jump: crate::retained::Packed::from_hot(jump0.clone()) });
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
        release!(hydrated_ppage, sidebar, core, invariant, jump, rooms, chats);
        if let Some((key, join, merged, reg)) = c.join.take() {
            drop((key, join));
            meter.sample("without_join");
            drop(merged);
            meter.sample("without_merged");
            drop(reg);
            meter.sample("without_reg");
        }
    }
}

/// One idle timer per process. A burst only increments a counter. The actual
/// glibc walk runs on the blocking pool once updates have gone quiet.
pub(crate) fn trim_when_idle() {
    #[cfg(all(target_os = "linux", target_env = "gnu", not(test)))]
    {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CHANGES: AtomicUsize = AtomicUsize::new(0);
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return };
        if CHANGES.fetch_add(1, Ordering::AcqRel) != 0 { return; }
        handle.spawn(async {
            loop {
                let current = CHANGES.load(Ordering::Acquire);
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if CHANGES.compare_exchange(current, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    tokio::task::spawn_blocking(|| {
                        crate::session::release_hot_windows();
                        crate::retained::release_buffers();
                        let freed = unsafe { libc::malloc_trim(0) };
                        if std::env::var_os("BP_TRACE_TRIM").is_some() {
                            eprintln!("idle trim returned {freed}");
                        }
                    });
                    break;
                }
            }
        });
    }
}
