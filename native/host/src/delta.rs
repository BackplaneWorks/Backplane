//! Keyed deltas of a view's body. The hub keeps the last sixteen
//! bodies it sent a connection (session/mod.rs SENT_KEEP, across view.opens); a client that holds one (by its token) is sent only the ops that turn it into the new body:
//!   ["s", path, value]   set the value at path ([] is the whole body)
//!   ["a", path, specs]   rebuild the array at path; a spec is [0, i] (the base array's i-th element) or [1, value]
//!   ["t", path]          set the request's own draft text at path
//! Objects with the same keys in the same order are diffed field by field, any other object is set whole. Arrays whose
//! elements keep their identities in place (a node's "key", else an entry's "id") are diffed element by element;
//! otherwise, when every new element has its own identity, the array is rebuilt from the old elements by identity and
//! each reused one is diffed in its new place; else from the common prefix and suffix, the middle new.
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)] pub enum Step { Key(String), At(usize) }
#[derive(Clone, Debug, PartialEq)] pub enum Spec { Old(usize), New(Value) }
#[derive(Clone, Debug, PartialEq)] pub enum Op { Set(Vec<Step>, Value), Rebuild(Vec<Step>, Vec<Spec>) }

const FUEL: usize = 4_000_000;

#[inline]
fn ident_ref(v: &Value) -> Option<(u8, &str)> {
    let o = v.as_object()?;
    if let Some(key) = o.get("key").and_then(Value::as_str) {
        if !key.is_empty() { return Some((0, key)) }
    }
    if let Some(id) = o.get("id").and_then(Value::as_str) {
        if !id.is_empty() { return Some((1, id)) }
    }
    None
}
#[inline]
fn ident_hash(id: (u8, &str)) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}
pub(crate) fn row_keys(rows: &[Value]) -> Option<Vec<u64>> {
    let mut keys = Vec::with_capacity(rows.len());
    for row in rows {
        keys.push(ident_hash(ident_ref(row)?));
    }
    keys.sort_unstable();
    (!keys.windows(2).any(|pair| pair[0] == pair[1])).then_some(keys)
}

/// Exact structural equality including object key order (required because `serde_json`
/// uses `preserve_order` whose `PartialEq` ignores key order while `delta` requires it).
pub(crate) fn value_eq_ordered(a: &Value, b: &Value) -> bool {
    if std::ptr::eq(a, b) { return true; }
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(u, v)| value_eq_ordered(u, v))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter().zip(y.iter()).all(|((ka, va), (kb, vb))| ka == kb && value_eq_ordered(va, vb))
        }
        _ => false,
    }
}

/// Bounded variant of `value_eq_ordered`: visits at most `*budget` JSON nodes and returns `false`
/// once exhausted so on-lock callers (e.g. `SidebarMap::from_reusing`) stay strictly O(1).
pub(crate) fn value_eq_ordered_bounded(a: &Value, b: &Value, budget: &mut usize) -> bool {
    if std::ptr::eq(a, b) { return true; }
    if *budget == 0 { return false; }
    *budget -= 1;
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(u, v)| value_eq_ordered_bounded(u, v, budget))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter().zip(y.iter()).all(|((ka, va), (kb, vb))| ka == kb && value_eq_ordered_bounded(va, vb, budget))
        }
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum StepRef<'a> { Key(&'a str), At(usize) }

fn materialize_path(at: &[StepRef<'_>]) -> Vec<Step> {
    at.iter().map(|s| match s {
        StepRef::Key(k) => Step::Key((*k).to_string()),
        StepRef::At(i) => Step::At(*i),
    }).collect()
}

fn extract_unique_idents_iter<'a>(len: usize, iter: impl Iterator<Item = &'a Value>) -> Option<Vec<(u8, &'a str)>> {
    let mut ids: Vec<(u8, &'a str)> = Vec::with_capacity(len);
    if len <= 8 {
        for v in iter {
            let id = ident_ref(v)?;
            if ids.contains(&id) { return None; }
            ids.push(id);
        }
    } else {
        let mut seen: crate::state::FastSet<(u8, &'a str)> = crate::state::FastSet::with_capacity_and_hasher(len, Default::default());
        for v in iter {
            let id = ident_ref(v)?;
            if !seen.insert(id) { return None; }
            ids.push(id);
        }
    }
    Some(ids)
}

fn extract_unique_idents(b: &[Value]) -> Option<Vec<(u8, &str)>> {
    extract_unique_idents_iter(b.len(), b.iter())
}

#[derive(Clone, Copy)]
struct VirtualArray<'a> {
    base: &'a [Value],
    tail: &'a [std::sync::Arc<Value>],
}

impl<'a> VirtualArray<'a> {
    #[inline]
    fn len(&self) -> usize {
        self.base.len() + self.tail.len()
    }
    #[inline]
    fn get(&self, idx: usize) -> &'a Value {
        if idx < self.base.len() {
            &self.base[idx]
        } else {
            self.tail[idx - self.base.len()].as_ref()
        }
    }
    #[inline]
    fn iter(&self) -> impl DoubleEndedIterator<Item = &'a Value> {
        self.base.iter().chain(self.tail.iter().map(|v| v.as_ref()))
    }
}

fn unkeyed_arc(a: &[std::sync::Arc<Value>], b: &[std::sync::Arc<Value>]) -> Vec<Spec> {
    let (lo, ln) = (a.len(), b.len());
    let p = a.iter().zip(b.iter()).take_while(|(x, y)| std::sync::Arc::ptr_eq(x, y) || x == y).count();
    let s = a.iter().rev().zip(b.iter().rev())
        .take_while(|(x, y)| std::sync::Arc::ptr_eq(x, y) || x == y)
        .count()
        .min(lo - p)
        .min(ln - p);
    let mut v: Vec<Spec> = (0..p).map(Spec::Old).collect();
    v.extend(b[p..ln - s].iter().map(|x| Spec::New((**x).clone())));
    v.extend((lo - s..lo).map(Spec::Old));
    v
}

/// Zero-clone array diff over `&[Arc<Value>]` slices with exact parity to `diff_plain`
/// on `Value::Array`s, skipping unchanged elements in O(1) via `Arc::ptr_eq`.
fn diff_arc_arrays<'a>(
    a: &'a [std::sync::Arc<Value>],
    b: &'a [std::sync::Arc<Value>],
    at: &mut Vec<StepRef<'a>>,
    ops: &mut Vec<Op>,
    fuel: &mut usize,
) -> bool {
    if *fuel == 0 { return false }
    *fuel -= 1;
    if a.is_empty() && b.is_empty() {
        return true;
    }
    if a.len() == b.len() {
        let ops_mark = ops.len();
        let fuel_mark = *fuel;
        let mut same_idents = true;
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            if std::sync::Arc::ptr_eq(x, y) {
                if *fuel == 0 { return false }
                *fuel -= 1;
                continue;
            }
            if ident_ref(x.as_ref()) != ident_ref(y.as_ref()) {
                same_idents = false;
                break;
            }
            at.push(StepRef::At(i));
            if !diff_plain(x.as_ref(), y.as_ref(), at, ops, fuel) { return false }
            at.pop();
        }
        if same_idents {
            return true;
        }
        ops.truncate(ops_mark);
        *fuel = fuel_mark;
    }
    if let Some(new_ids) = extract_unique_idents_iter(b.len(), b.iter().map(|v| v.as_ref())) {
        let mut old_pos: crate::state::FastMap<(u8, &str), usize> = crate::state::FastMap::with_capacity_and_hasher(a.len(), Default::default());
        for (i, v) in a.iter().enumerate() {
            if let Some(id) = ident_ref(v.as_ref()) { old_pos.entry(id).or_insert(i); }
        }
        let mut specs = Vec::with_capacity(b.len());
        let mut reused: Vec<(usize, usize)> = Vec::with_capacity(b.len());
        for (j, (x, id)) in b.iter().zip(new_ids).enumerate() {
            match old_pos.get(&id).copied() {
                Some(i) => { specs.push(Spec::Old(i)); reused.push((i, j)); }
                None => specs.push(Spec::New((**x).clone())),
            }
        }
        ops.push(Op::Rebuild(materialize_path(at), specs));
        for (i, j) in reused {
            if std::sync::Arc::ptr_eq(&a[i], &b[j]) {
                if *fuel == 0 { return false }
                *fuel -= 1;
                continue;
            }
            at.push(StepRef::At(j));
            if !diff_plain(a[i].as_ref(), b[j].as_ref(), at, ops, fuel) { return false }
            at.pop();
        }
    } else {
        ops.push(Op::Rebuild(materialize_path(at), unkeyed_arc(a, b)));
    }
    true
}

fn unkeyed_virtual(a: VirtualArray<'_>, b: VirtualArray<'_>) -> Vec<Spec> {
    let (lo, ln) = (a.len(), b.len());
    let p = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let s = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count().min(lo - p).min(ln - p);
    let mut v: Vec<Spec> = (0..p).map(Spec::Old).collect();
    v.extend(b.iter().skip(p).take(ln - s - p).cloned().map(Spec::New));
    v.extend((lo - s..lo).map(Spec::Old));
    v
}

/// Zero-clone array diff over `(base, tail)` virtual slices with exact parity to `diff_plain`
/// on materialized `Value::Array`s (including keyed identity diffing, prefix/suffix fallback,
/// and `fuel` accounting).
fn diff_virtual_arrays<'a>(
    a: VirtualArray<'a>,
    b: VirtualArray<'a>,
    at: &mut Vec<StepRef<'a>>,
    ops: &mut Vec<Op>,
    fuel: &mut usize,
) -> bool {
    if *fuel == 0 { return false }
    *fuel -= 1;
    if a.len() == b.len() {
        let ops_mark = ops.len();
        let fuel_mark = *fuel;
        let mut same_idents = true;
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            if ident_ref(x) != ident_ref(y) {
                same_idents = false;
                break;
            }
            at.push(StepRef::At(i));
            if !diff_plain(x, y, at, ops, fuel) { return false }
            at.pop();
        }
        if same_idents {
            return true;
        }
        ops.truncate(ops_mark);
        *fuel = fuel_mark;
    }
    if let Some(new_ids) = extract_unique_idents_iter(b.len(), b.iter()) {
        let mut old_pos: crate::state::FastMap<(u8, &str), usize> = crate::state::FastMap::with_capacity_and_hasher(a.len(), Default::default());
        for (i, v) in a.iter().enumerate() {
            if let Some(id) = ident_ref(v) { old_pos.entry(id).or_insert(i); }
        }
        let mut specs = Vec::with_capacity(b.len());
        let mut reused: Vec<(usize, usize)> = Vec::with_capacity(b.len());
        for (j, (x, id)) in b.iter().zip(new_ids).enumerate() {
            match old_pos.get(&id).copied() {
                Some(i) => { specs.push(Spec::Old(i)); reused.push((i, j)); }
                None => specs.push(Spec::New(x.clone())),
            }
        }
        ops.push(Op::Rebuild(materialize_path(at), specs));
        for (i, j) in reused {
            at.push(StepRef::At(j));
            if !diff_plain(a.get(i), b.get(j), at, ops, fuel) { return false }
            at.pop();
        }
    } else {
        ops.push(Op::Rebuild(materialize_path(at), unkeyed_virtual(a, b)));
    }
    true
}

/// Diff `shown.thread.entries` directly against `DeferredEntries::base_hot()` (`PackedRef` / `HOT_PACKED`)
/// and `&tail` without deep-cloning `base` or bypassing `HOT_PACKED`.
fn diff_deferred_entries(
    oe_opt: Option<&crate::presenter::DeferredEntries>,
    ne_opt: Option<&crate::presenter::DeferredEntries>,
    x: &Value,
    y: &Value,
    at: &[StepRef<'_>],
    key: &str,
    ops: &mut Vec<Op>,
    fuel: &mut usize,
) -> bool {
    let old_base_ref = oe_opt.map(|e| e.base_hot());
    let new_base_ref = ne_opt.map(|e| e.base_hot());
    let old_val: &Value = old_base_ref.as_deref().unwrap_or(x);
    let new_val: &Value = new_base_ref.as_deref().unwrap_or(y);
    let mut sub_at: Vec<StepRef<'_>> = Vec::with_capacity(at.len() + 2);
    sub_at.extend_from_slice(at);
    sub_at.push(StepRef::Key(key));
    match (old_val.as_array(), new_val.as_array()) {
        (Some(old_base), Some(new_base)) => {
            let old_tail: &[std::sync::Arc<Value>] = oe_opt.map_or(&[], |e| e.tail.as_slice());
            let new_tail: &[std::sync::Arc<Value>] = ne_opt.map_or(&[], |e| e.tail.as_slice());
            let a = VirtualArray { base: old_base.as_slice(), tail: old_tail };
            let b = VirtualArray { base: new_base.as_slice(), tail: new_tail };
            diff_virtual_arrays(a, b, &mut sub_at, ops, fuel)
        }
        _ => {
            if *fuel == 0 { return false }
            *fuel -= 1;
            let new_owned = match ne_opt {
                Some(ne) => ne.materialize(),
                None => y.clone(),
            };
            ops.push(Op::Set(materialize_path(&sub_at), new_owned));
            true
        }
    }
}

/// Context for resolving elided `shown.<key>`, `shown.thread.pickerAgents`,
/// `shown.thread.entries`, `shown.thread.viewer.mech`, and deferred `shown.thread` keys/commands
/// placeholders directly from shared `Arc` handles without deep-cloning them into every `body`.
#[derive(Default)]
pub struct SnapDiffCtx<'a> {
    pub old_snap: Option<&'a crate::present::screen::SnapFields>,
    pub new_snap: Option<&'a crate::present::screen::SnapFields>,
    pub old_bots_in_body: bool,
    pub new_bots_in_body: bool,
    pub skip_inv: bool,
    pub old_picker_agents: Option<(u64, &'a Value)>,
    pub new_picker_agents: Option<(u64, &'a Value)>,
    pub old_thread_entries: Option<&'a crate::presenter::DeferredEntries>,
    pub new_thread_entries: Option<&'a crate::presenter::DeferredEntries>,
    pub old_viewer_mech: Option<&'a crate::presenter::DeferredViewerMech>,
    pub new_viewer_mech: Option<&'a crate::presenter::DeferredViewerMech>,
    pub old_project_page: Option<&'a crate::present::screen::DeferredProjectPage>,
    pub new_project_page: Option<&'a crate::present::screen::DeferredProjectPage>,
    pub old_usage: Option<(u64, &'a Value)>,
    pub new_usage: Option<(u64, &'a Value)>,
    pub old_window: Option<&'a Value>,
    pub new_window: Option<&'a Value>,
    pub old_thread_parts: Option<&'a crate::present::thread::DeferredThreadParts>,
    pub new_thread_parts: Option<&'a crate::present::thread::DeferredThreadParts>,
    pub old_enrich: Option<&'a crate::session::EnrichPayload>,
    pub new_enrich: Option<&'a crate::session::EnrichPayload>,
    pub old_room_posts: Option<&'a crate::bots::DeferredRoomPosts>,
    pub new_room_posts: Option<&'a crate::bots::DeferredRoomPosts>,
}

impl<'a> SnapDiffCtx<'a> {
    #[inline]
    fn has_any_thread_defer(&self) -> bool {
        self.old_picker_agents.is_some()
            || self.new_picker_agents.is_some()
            || self.old_thread_entries.is_some()
            || self.new_thread_entries.is_some()
            || self.old_viewer_mech.is_some()
            || self.new_viewer_mech.is_some()
            || self.old_thread_parts.is_some_and(|p| !p.is_empty())
            || self.new_thread_parts.is_some_and(|p| !p.is_empty())
    }
    #[inline]
    fn has_new_thread_defer(&self) -> bool {
        self.new_picker_agents.is_some()
            || self.new_thread_entries.is_some()
            || self.new_viewer_mech.is_some()
            || self.new_thread_parts.is_some_and(|p| !p.is_empty())
    }
}

#[inline]
fn is_deferred_thread_key(k: &str) -> bool {
    matches!(
        k,
        "state"
            | "tools"
            | "menu"
            | "working"
            | "phase"
            | "permissions"
            | "picker"
            | "claude"
            | "planOnce"
            | "planMode"
            | "allowance"
            | "combo"
    )
}

#[inline]
fn resolve_thread_key_val<'a>(
    k: &str,
    body_val: &'a Value,
    parts: Option<&'a crate::present::thread::DeferredThreadParts>,
) -> &'a Value {
    if body_val.is_null() {
        if let Some(tk) = parts.and_then(|p| p.keys.as_ref()) {
            if k != "tools" || tk.defer_tools {
                if let Some(v) = tk.map.get(k) {
                    return v;
                }
            }
        }
    }
    body_val
}

#[inline]
fn is_enrich_shown_key(k: &str) -> bool {
    matches!(
        k,
        "home" | "presence" | "fleet" | "secondMachinePrompt" | "memoryConflicts" | "memoryConflictUid"
    )
}

#[inline]
fn resolve_enrich_val<'a>(
    k: &str,
    body_val: &'a Value,
    enrich: Option<&'a crate::session::EnrichPayload>,
) -> &'a Value {
    if let Some(e) = enrich {
        if let Some(v) = e.get(k) {
            return v;
        }
    }
    body_val
}

#[inline]
fn resolve_snap_val<'a>(
    key: &str,
    body_val: &'a Value,
    snap: Option<&'a crate::present::screen::SnapFields>,
    bots_in_body: bool,
) -> crate::retained::PackedRef<'a> {
    if let Some(s) = snap {
        if !(bots_in_body && key == "bots") {
            if let Some(v) = s.get(key) {
                return v;
            }
        }
        if key == "settingsPages" && body_val.is_null() {
            return crate::retained::PackedRef::Borrowed(crate::present::screen::palette_pages_ref());
        }
    }
    crate::retained::PackedRef::Borrowed(body_val)
}

fn hydrate_tile_clone(
    m: &serde_json::Map<String, Value>,
    vm: &crate::presenter::DeferredViewerMech,
) -> Value {
    let mut out = serde_json::Map::with_capacity(m.len());
    for (k, v) in m {
        if k == "mech" {
            out.insert(k.clone(), vm.value.as_ref().clone());
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn hydrate_tiles_clone(
    m: &serde_json::Map<String, Value>,
    vm: &crate::presenter::DeferredViewerMech,
) -> Value {
    let mut out = serde_json::Map::with_capacity(m.len());
    for (k, v) in m {
        if vm.tile_ids.iter().any(|t| t == k) {
            if let Some(tm) = v.as_object() {
                out.insert(k.clone(), hydrate_tile_clone(tm, vm));
                continue;
            }
        }
        out.insert(k.clone(), v.clone());
    }
    Value::Object(out)
}

fn hydrate_viewer_clone(
    m: &serde_json::Map<String, Value>,
    vm: &crate::presenter::DeferredViewerMech,
) -> Value {
    let mut out = serde_json::Map::with_capacity(m.len());
    for (k, v) in m {
        if k == "mech" {
            out.insert(k.clone(), vm.value.as_ref().clone());
            continue;
        } else if k == "tiles" && !vm.tile_ids.is_empty() {
            if let Some(tm) = v.as_object() {
                out.insert(k.clone(), hydrate_tiles_clone(tm, vm));
                continue;
            }
        }
        out.insert(k.clone(), v.clone());
    }
    Value::Object(out)
}

fn hydrate_thread_clone(
    m: &serde_json::Map<String, Value>,
    picker_agents: Option<(u64, &Value)>,
    thread_entries: Option<&crate::presenter::DeferredEntries>,
    viewer_mech: Option<&crate::presenter::DeferredViewerMech>,
    thread_parts: Option<&crate::present::thread::DeferredThreadParts>,
) -> Value {
    let mut out = serde_json::Map::with_capacity(m.len());
    for (k, v) in m {
        if k == "pickerAgents" {
            if let Some((_, pa)) = picker_agents {
                out.insert(k.clone(), pa.clone());
                continue;
            }
        } else if k == "entries" {
            if let Some(te) = thread_entries {
                out.insert(k.clone(), te.materialize());
                continue;
            }
        } else if k == "viewer" {
            if let Some(vm) = viewer_mech {
                if let Some(vo) = v.as_object() {
                    out.insert(k.clone(), hydrate_viewer_clone(vo, vm));
                    continue;
                }
            }
        } else if k == "commands" && v.is_null() && thread_parts.is_some_and(|p| p.defer_commands) {
            out.insert(k.clone(), crate::session::composer::words());
            continue;
        } else if is_deferred_thread_key(k.as_str()) {
            let rv = resolve_thread_key_val(k.as_str(), v, thread_parts);
            out.insert(k.clone(), rv.clone());
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    Value::Object(out)
}

fn hydrate_shown_clone(
    m: &serde_json::Map<String, Value>,
    snap: Option<&crate::present::screen::SnapFields>,
    bots_in_body: bool,
    picker_agents: Option<(u64, &Value)>,
    thread_entries: Option<&crate::presenter::DeferredEntries>,
    viewer_mech: Option<&crate::presenter::DeferredViewerMech>,
    project_page: Option<&crate::present::screen::DeferredProjectPage>,
    usage: Option<(u64, &Value)>,
    thread_parts: Option<&crate::present::thread::DeferredThreadParts>,
    enrich: Option<&crate::session::EnrichPayload>,
    room_posts: Option<&crate::bots::DeferredRoomPosts>,
) -> Value {
    let mut out = serde_json::Map::with_capacity(m.len());
    let has_thread_defer = picker_agents.is_some()
        || thread_entries.is_some()
        || viewer_mech.is_some()
        || thread_parts.is_some_and(|p| !p.is_empty());
    for (k, v) in m {
        if k == "thread" && has_thread_defer {
            if let Some(tm) = v.as_object() {
                out.insert(k.clone(), hydrate_thread_clone(tm, picker_agents, thread_entries, viewer_mech, thread_parts));
                continue;
            }
        }
        if k == "bot" {
            if let Some(rp) = room_posts {
                if let Some(bm) = v.as_object() {
                    out.insert(k.clone(), rp.hydrate_bot_clone(bm));
                    continue;
                }
            }
        }
        if k == "projectPage" {
            if let Some(pp) = project_page {
                out.insert(k.clone(), pp.materialize());
                continue;
            }
        }
        if k == "usage" {
            if let Some((_, u)) = usage {
                out.insert(k.clone(), u.clone());
                continue;
            }
        }
        if let Some(ev) = enrich.and_then(|e| e.get(k.as_str())) {
            out.insert(k.clone(), ev.clone());
            continue;
        }
        let val = resolve_snap_val(k.as_str(), v, snap, bots_in_body);
        out.insert(k.clone(), val.into_owned());
    }
    Value::Object(out)
}

fn hydrate_new_at(at: &[StepRef<'_>], n: &Value, snap_ctx: Option<&SnapDiffCtx<'_>>) -> Value {
    let Some(sc) = snap_ctx else { return n.clone() };
    let Some(b) = n.as_object() else { return n.clone() };
    match at {
        [] if sc.new_window.is_some() || sc.new_snap.is_some() || sc.has_new_thread_defer() || sc.new_project_page.is_some() || sc.new_usage.is_some() || sc.new_enrich.is_some() || sc.new_room_posts.is_some() => {
            let mut out = serde_json::Map::with_capacity(b.len());
            for (k, v) in b {
                if k == "window" {
                    if let Some(w) = sc.new_window {
                        out.insert(k.clone(), w.clone());
                        continue;
                    }
                } else if k == "shown" {
                    if let Some(sm) = v.as_object() {
                        if sc.new_snap.is_some() || sc.has_new_thread_defer() || sc.new_project_page.is_some() || sc.new_usage.is_some() || sc.new_enrich.is_some() || sc.new_room_posts.is_some() {
                            out.insert(k.clone(), hydrate_shown_clone(sm, sc.new_snap, sc.new_bots_in_body, sc.new_picker_agents, sc.new_thread_entries, sc.new_viewer_mech, sc.new_project_page, sc.new_usage, sc.new_thread_parts, sc.new_enrich, sc.new_room_posts));
                            continue;
                        }
                    }
                }
                out.insert(k.clone(), v.clone());
            }
            Value::Object(out)
        }
        [StepRef::Key("window")] => {
            if let Some(w) = sc.new_window { w.clone() } else { n.clone() }
        }
        [StepRef::Key("shown")] if sc.new_snap.is_some() || sc.has_new_thread_defer() || sc.new_project_page.is_some() || sc.new_usage.is_some() || sc.new_enrich.is_some() || sc.new_room_posts.is_some() => {
            hydrate_shown_clone(b, sc.new_snap, sc.new_bots_in_body, sc.new_picker_agents, sc.new_thread_entries, sc.new_viewer_mech, sc.new_project_page, sc.new_usage, sc.new_thread_parts, sc.new_enrich, sc.new_room_posts)
        }
        [StepRef::Key("shown"), StepRef::Key("bot")] => {
            if let Some(rp) = sc.new_room_posts { rp.hydrate_bot_clone(b) } else { n.clone() }
        }
        [StepRef::Key("shown"), StepRef::Key("bot"), StepRef::Key("swarm")] => {
            if let Some(rp) = sc.new_room_posts.filter(|rp| rp.is_swarm) { rp.hydrate_swarm_clone(b) } else { n.clone() }
        }
        [StepRef::Key("shown"), StepRef::Key("thread")] if sc.has_new_thread_defer() => {
            hydrate_thread_clone(b, sc.new_picker_agents, sc.new_thread_entries, sc.new_viewer_mech, sc.new_thread_parts)
        }
        [StepRef::Key("shown"), StepRef::Key("thread"), StepRef::Key("viewer")] => {
            if let Some(vm) = sc.new_viewer_mech { hydrate_viewer_clone(b, vm) } else { n.clone() }
        }
        [StepRef::Key("shown"), StepRef::Key("thread"), StepRef::Key("viewer"), StepRef::Key("tiles")] => {
            if let Some(vm) = sc.new_viewer_mech.filter(|m| !m.tile_ids.is_empty()) { hydrate_tiles_clone(b, vm) } else { n.clone() }
        }
        [StepRef::Key("shown"), StepRef::Key("thread"), StepRef::Key("viewer"), StepRef::Key("tiles"), StepRef::Key(tid)] => {
            if let Some(vm) = sc.new_viewer_mech.filter(|m| m.tile_ids.iter().any(|t| t == tid)) { hydrate_tile_clone(b, vm) } else { n.clone() }
        }
        _ => n.clone(),
    }
}

/// Tight inner-loop diff for subtrees with no `SnapDiffCtx` or `skip_shown` (99.9% of JSON nodes).
fn diff_plain<'a>(
    o: &'a Value,
    n: &'a Value,
    at: &mut Vec<StepRef<'a>>,
    ops: &mut Vec<Op>,
    fuel: &mut usize,
) -> bool {
    if *fuel == 0 { return false }
    *fuel -= 1;
    if std::ptr::eq(o, n) {
        return true;
    }
    match (o, n) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => {
            if a != b { ops.push(Op::Set(materialize_path(at), n.clone())); }
            true
        }
        (Value::Number(a), Value::Number(b)) => {
            if a != b { ops.push(Op::Set(materialize_path(at), n.clone())); }
            true
        }
        (Value::String(a), Value::String(b)) => {
            if a != b { ops.push(Op::Set(materialize_path(at), n.clone())); }
            true
        }
        (Value::Object(a), Value::Object(b)) => {
            let len = a.len();
            if len == b.len() {
                let ops_mark = ops.len();
                let fuel_mark = *fuel;
                let mut matched = true;
                if *fuel >= len {
                    *fuel -= len;
                    for ((ka, x), (kb, y)) in a.iter().zip(b.iter()) {
                        if ka != kb {
                            matched = false;
                            break;
                        }
                        match (x, y) {
                            (Value::Null, Value::Null) => continue,
                            (Value::Bool(u), Value::Bool(v)) => {
                                if u != v {
                                    at.push(StepRef::Key(ka.as_str()));
                                    ops.push(Op::Set(materialize_path(at), y.clone()));
                                    at.pop();
                                }
                                continue;
                            }
                            (Value::Number(u), Value::Number(v)) => {
                                if u != v {
                                    at.push(StepRef::Key(ka.as_str()));
                                    ops.push(Op::Set(materialize_path(at), y.clone()));
                                    at.pop();
                                }
                                continue;
                            }
                            (Value::String(u), Value::String(v)) => {
                                if u != v {
                                    at.push(StepRef::Key(ka.as_str()));
                                    ops.push(Op::Set(materialize_path(at), y.clone()));
                                    at.pop();
                                }
                                continue;
                            }
                            (Value::Array(u), Value::Array(v)) if u.is_empty() && v.is_empty() => continue,
                            (Value::Object(u), Value::Object(v)) if u.is_empty() && v.is_empty() => continue,
                            _ => {}
                        }
                        *fuel += 1;
                        at.push(StepRef::Key(ka.as_str()));
                        if !diff_plain(x, y, at, ops, fuel) { return false }
                        at.pop();
                    }
                } else {
                    for ((ka, x), (kb, y)) in a.iter().zip(b.iter()) {
                        if ka != kb {
                            matched = false;
                            break;
                        }
                        if *fuel == 0 { return false }
                        *fuel -= 1;
                        match (x, y) {
                            (Value::Null, Value::Null) => continue,
                            (Value::Bool(u), Value::Bool(v)) => {
                                if u != v {
                                    at.push(StepRef::Key(ka.as_str()));
                                    ops.push(Op::Set(materialize_path(at), y.clone()));
                                    at.pop();
                                }
                                continue;
                            }
                            (Value::Number(u), Value::Number(v)) => {
                                if u != v {
                                    at.push(StepRef::Key(ka.as_str()));
                                    ops.push(Op::Set(materialize_path(at), y.clone()));
                                    at.pop();
                                }
                                continue;
                            }
                            (Value::String(u), Value::String(v)) => {
                                if u != v {
                                    at.push(StepRef::Key(ka.as_str()));
                                    ops.push(Op::Set(materialize_path(at), y.clone()));
                                    at.pop();
                                }
                                continue;
                            }
                            (Value::Array(u), Value::Array(v)) if u.is_empty() && v.is_empty() => continue,
                            (Value::Object(u), Value::Object(v)) if u.is_empty() && v.is_empty() => continue,
                            _ => {}
                        }
                        *fuel += 1;
                        at.push(StepRef::Key(ka.as_str()));
                        if !diff_plain(x, y, at, ops, fuel) { return false }
                        at.pop();
                    }
                }
                if !matched {
                    ops.truncate(ops_mark);
                    *fuel = fuel_mark;
                    ops.push(Op::Set(materialize_path(at), n.clone()));
                }
            } else {
                ops.push(Op::Set(materialize_path(at), n.clone()));
            }
            true
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.is_empty() && b.is_empty() {
                return true;
            }
            if a.len() == b.len() {
                let ops_mark = ops.len();
                let fuel_mark = *fuel;
                let mut same_idents = true;
                for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                    if std::ptr::eq(x, y) {
                        if *fuel == 0 { return false }
                        *fuel -= 1;
                        continue;
                    }
                    if *fuel == 0 { return false }
                    *fuel -= 1;
                    match (x, y) {
                        (Value::Null, Value::Null) => continue,
                        (Value::Bool(u), Value::Bool(v)) => {
                            if u != v {
                                at.push(StepRef::At(i));
                                ops.push(Op::Set(materialize_path(at), y.clone()));
                                at.pop();
                            }
                            continue;
                        }
                        (Value::Number(u), Value::Number(v)) => {
                            if u != v {
                                at.push(StepRef::At(i));
                                ops.push(Op::Set(materialize_path(at), y.clone()));
                                at.pop();
                            }
                            continue;
                        }
                        (Value::String(u), Value::String(v)) => {
                            if u != v {
                                at.push(StepRef::At(i));
                                ops.push(Op::Set(materialize_path(at), y.clone()));
                                at.pop();
                            }
                            continue;
                        }
                        (Value::Array(u), Value::Array(v)) if u.is_empty() && v.is_empty() => continue,
                        (Value::Object(u), Value::Object(v)) if u.is_empty() && v.is_empty() => continue,
                        _ => {}
                    }
                    if ident_ref(x) != ident_ref(y) {
                        same_idents = false;
                        break;
                    }
                    *fuel += 1;
                    at.push(StepRef::At(i));
                    if !diff_plain(x, y, at, ops, fuel) { return false }
                    at.pop();
                }
                if same_idents {
                    return true;
                }
                ops.truncate(ops_mark);
                *fuel = fuel_mark;
            }
            if let Some(new_ids) = extract_unique_idents(b) {
                let mut old_pos: crate::state::FastMap<(u8, &str), usize> = crate::state::FastMap::with_capacity_and_hasher(a.len(), Default::default());
                for (i, v) in a.iter().enumerate() {
                    if let Some(id) = ident_ref(v) { old_pos.entry(id).or_insert(i); }
                }
                let mut specs = Vec::with_capacity(b.len());
                let mut reused: Vec<(usize, usize)> = Vec::with_capacity(b.len());
                for (j, (x, id)) in b.iter().zip(new_ids).enumerate() {
                    match old_pos.get(&id).copied() {
                        Some(i) => { specs.push(Spec::Old(i)); reused.push((i, j)); }
                        None => specs.push(Spec::New(x.clone())),
                    }
                }
                ops.push(Op::Rebuild(materialize_path(at), specs));
                for (i, j) in reused {
                    let (ox, ny) = (&a[i], &b[j]);
                    at.push(StepRef::At(j));
                    if !diff_plain(ox, ny, at, ops, fuel) { return false }
                    at.pop();
                }
            } else {
                ops.push(Op::Rebuild(materialize_path(at), unkeyed(a, b)));
            }
            true
        }
        _ => {
            ops.push(Op::Set(materialize_path(at), n.clone()));
            true
        }
    }
}

fn diff_node<'a>(
    o: &'a Value,
    n: &'a Value,
    at: &mut Vec<StepRef<'a>>,
    ops: &mut Vec<Op>,
    fuel: &mut usize,
    skip_shown: &[&str],
    snap_ctx: Option<&SnapDiffCtx<'a>>,
) -> bool {
    if snap_ctx.is_none() && skip_shown.is_empty() {
        return diff_plain(o, n, at, ops, fuel);
    }
    if *fuel == 0 { return false }
    *fuel -= 1;
    match (o, n) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => {
            if a != b { ops.push(Op::Set(materialize_path(at), n.clone())); }
            true
        }
        (Value::Number(a), Value::Number(b)) => {
            if a != b { ops.push(Op::Set(materialize_path(at), n.clone())); }
            true
        }
        (Value::String(a), Value::String(b)) => {
            if a != b { ops.push(Op::Set(materialize_path(at), n.clone())); }
            true
        }
        (Value::Object(a), Value::Object(b)) => {
            let in_shown = matches!(at.as_slice(), [StepRef::Key("shown")]);
            let in_bot = matches!(at.as_slice(), [StepRef::Key("shown"), StepRef::Key("bot")]);
            let in_swarm = matches!(at.as_slice(), [StepRef::Key("shown"), StepRef::Key("bot"), StepRef::Key("swarm")]);
            let in_thread = matches!(at.as_slice(), [StepRef::Key("shown"), StepRef::Key("thread")]);
            let in_viewer = matches!(at.as_slice(), [StepRef::Key("shown"), StepRef::Key("thread"), StepRef::Key("viewer")]);
            let in_tiles = matches!(at.as_slice(), [StepRef::Key("shown"), StepRef::Key("thread"), StepRef::Key("viewer"), StepRef::Key("tiles")]);
            let in_tile = match at.as_slice() {
                [StepRef::Key("shown"), StepRef::Key("thread"), StepRef::Key("viewer"), StepRef::Key("tiles"), StepRef::Key(tid)] => Some(*tid),
                _ => None,
            };
            if a.len() == b.len() {
                let ops_mark = ops.len();
                let fuel_mark = *fuel;
                let mut matched = true;
                let child_skip: &[&str] = if at.is_empty() { skip_shown } else { &[] };
                let child_snap = if at.is_empty() { snap_ctx } else { None };
                let same_snap_id = in_shown && snap_ctx.is_some_and(|sc| {
                    matches!((sc.old_snap, sc.new_snap), (Some(os), Some(ns)) if os.id != 0 && os.id == ns.id)
                });
                let same_core = in_shown && !same_snap_id && snap_ctx.is_some_and(|sc| {
                    matches!(
                        (sc.old_snap.and_then(|s| s.core.as_deref()), sc.new_snap.and_then(|s| s.core.as_deref())),
                        (Some(oc), Some(nc)) if (oc.id != 0 && oc.id == nc.id) || std::ptr::eq(oc, nc)
                    )
                });
                let skip_inv = in_shown && snap_ctx.is_some_and(|sc| sc.skip_inv);
                for ((ka, x), (kb, y)) in a.iter().zip(b.iter()) {
                    if ka != kb {
                        matched = false;
                        break;
                    }
                    if at.is_empty() && ka == "window" {
                        if let Some(sc) = snap_ctx {
                            if sc.old_window.is_some() || sc.new_window.is_some() {
                                let rx = sc.old_window.unwrap_or(x);
                                let ry = sc.new_window.unwrap_or(y);
                                if std::ptr::eq(rx, ry) {
                                    continue;
                                }
                                at.push(StepRef::Key(ka.as_str()));
                                if !diff_plain(rx, ry, at, ops, fuel) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    }
                    if in_shown {
                        let kstr = ka.as_str();
                        if !skip_shown.is_empty() && skip_shown.contains(&kstr) {
                            continue;
                        }
                        if let Some(sc) = snap_ctx {
                            if same_snap_id
                                && crate::present::screen::SNAP_SHOWN_KEYS.contains(&kstr)
                                && !(kstr == "bots" && (sc.old_bots_in_body || sc.new_bots_in_body))
                            {
                                continue;
                            }
                            if skip_inv
                                && crate::present::screen::INV_SHOWN_KEYS.contains(&kstr)
                                && !sc.old_snap.is_some_and(|s| s.fields.contains_key(kstr))
                                && !sc.new_snap.is_some_and(|s| s.fields.contains_key(kstr))
                            {
                                continue;
                            }
                            if same_core
                                && crate::present::screen::CORE_SHOWN_KEYS.contains(&kstr)
                                && !(kstr == "bots" && (sc.old_bots_in_body || sc.new_bots_in_body))
                                && !sc.old_snap.is_some_and(|s| s.fields.contains_key(kstr))
                                && !sc.new_snap.is_some_and(|s| s.fields.contains_key(kstr))
                            {
                                continue;
                            }
                            if kstr == "projectPage" {
                                match (sc.old_project_page, sc.new_project_page) {
                                    (Some(opp), Some(npp)) => {
                                        if (opp.id != 0 && opp.id == npp.id) || std::ptr::eq(opp, npp) {
                                            continue;
                                        }
                                        let same_base = (opp.base_id != 0 && opp.base_id == npp.base_id)
                                            || std::sync::Arc::ptr_eq(&opp.base, &npp.base);
                                        if same_base && opp.host_fields.is_some() == npp.host_fields.is_some() {
                                            if *fuel == 0 { return false }
                                            *fuel -= 1;
                                            at.push(StepRef::Key(kstr));
                                            if opp.base.get("project").is_some_and(Value::is_object) {
                                                at.push(StepRef::Key("project"));
                                                at.push(StepRef::Key("usage"));
                                                if !diff_plain(&opp.usage, &npp.usage, at, ops, fuel) { return false }
                                                at.pop();
                                                at.pop();
                                            }
                                            if let (Some(oh), Some(nh)) = (&opp.host_fields, &npp.host_fields) {
                                                if !std::sync::Arc::ptr_eq(oh, nh) {
                                                    if oh.host_quiet != nh.host_quiet {
                                                        at.push(StepRef::Key("hostQuiet"));
                                                        ops.push(Op::Set(materialize_path(at), json!(nh.host_quiet)));
                                                        at.pop();
                                                    }
                                                    at.push(StepRef::Key("rail"));
                                                    if !diff_plain(&oh.rail, &nh.rail, at, ops, fuel) { return false }
                                                    at.pop();
                                                    if oh.host != nh.host {
                                                        at.push(StepRef::Key("host"));
                                                        ops.push(Op::Set(materialize_path(at), json!(nh.host)));
                                                        at.pop();
                                                    }
                                                }
                                            }
                                            at.pop();
                                            continue;
                                        }
                                        let ox = opp.materialize();
                                        let ny = npp.materialize();
                                        let mut sub_at: Vec<StepRef<'_>> = at.iter().copied().collect();
                                        sub_at.push(StepRef::Key(kstr));
                                        if !diff_plain(&ox, &ny, &mut sub_at, ops, fuel) { return false }
                                        continue;
                                    }
                                    (Some(opp), None) => {
                                        let ox = opp.materialize();
                                        let mut sub_at: Vec<StepRef<'_>> = at.iter().copied().collect();
                                        sub_at.push(StepRef::Key(kstr));
                                        if !diff_plain(&ox, y, &mut sub_at, ops, fuel) { return false }
                                        continue;
                                    }
                                    (None, Some(npp)) => {
                                        let ny = npp.materialize();
                                        let mut sub_at: Vec<StepRef<'_>> = at.iter().copied().collect();
                                        sub_at.push(StepRef::Key(kstr));
                                        if !diff_plain(x, &ny, &mut sub_at, ops, fuel) { return false }
                                        continue;
                                    }
                                    (None, None) => {
                                        if std::ptr::eq(x, y) {
                                            continue;
                                        }
                                        at.push(StepRef::Key(kstr));
                                        if !diff_node(x, y, at, ops, fuel, &[], None) { return false }
                                        at.pop();
                                        continue;
                                    }
                                }
                            }
                            if kstr == "usage" {
                                if matches!((sc.old_usage, sc.new_usage), (Some((oi, _)), Some((ni, _))) if oi != 0 && oi == ni) {
                                    continue;
                                }
                                let rx = sc.old_usage.map(|(_, v)| v).unwrap_or(x);
                                let ry = sc.new_usage.map(|(_, v)| v).unwrap_or(y);
                                if std::ptr::eq(rx, ry) {
                                    continue;
                                }
                                at.push(StepRef::Key(kstr));
                                if !diff_node(rx, ry, at, ops, fuel, &[], None) { return false }
                                at.pop();
                                continue;
                            }
                            if is_enrich_shown_key(kstr) && (sc.old_enrich.is_some() || sc.new_enrich.is_some()) {
                                if matches!((sc.old_enrich, sc.new_enrich), (Some(oe), Some(ne)) if std::ptr::eq(oe, ne)) {
                                    continue;
                                }
                                let rx = resolve_enrich_val(kstr, x, sc.old_enrich);
                                let ry = resolve_enrich_val(kstr, y, sc.new_enrich);
                                if std::ptr::eq(rx, ry) {
                                    continue;
                                }
                                at.push(StepRef::Key(kstr));
                                if !diff_plain(rx, ry, at, ops, fuel) { return false }
                                at.pop();
                                continue;
                            }
                            if kstr == "bot" && (sc.old_room_posts.is_some() || sc.new_room_posts.is_some()) {
                                at.push(StepRef::Key(kstr));
                                if !diff_node(x, y, at, ops, fuel, &[], Some(sc)) { return false }
                                at.pop();
                                continue;
                            }
                            if !(kstr == "bots" && (sc.old_bots_in_body || sc.new_bots_in_body))
                                && matches!((sc.old_snap, sc.new_snap), (Some(a), Some(b)) if a.same_stream_fast(kstr, b))
                            {
                                continue;
                            }
                            if kstr != "thread" && !(kstr == "bots" && (sc.old_bots_in_body || sc.new_bots_in_body)) {
                                if let (Some(oa), Some(na)) = (
                                    sc.old_snap.and_then(|s| s.try_get_hot_array(kstr)),
                                    sc.new_snap.and_then(|s| s.try_get_hot_array(kstr)),
                                ) {
                                    if std::sync::Arc::ptr_eq(&oa, &na) {
                                        continue;
                                    }
                                    let mut nested = at.clone();
                                    nested.push(StepRef::Key(kstr));
                                    if !diff_arc_arrays(&oa, &na, &mut nested, ops, fuel) { return false }
                                    continue;
                                }
                            }
                            let rx = resolve_snap_val(kstr, x, sc.old_snap, sc.old_bots_in_body);
                            let ry = resolve_snap_val(kstr, y, sc.new_snap, sc.new_bots_in_body);
                            if kstr != "thread" && std::ptr::eq(&*rx, &*ry) {
                                continue;
                            }
                            let next_snap = if kstr == "thread" && sc.has_any_thread_defer() {
                                Some(sc)
                            } else {
                                None
                            };
                            if let (crate::retained::PackedRef::Borrowed(x), crate::retained::PackedRef::Borrowed(y)) = (&rx, &ry) {
                                at.push(StepRef::Key(kstr));
                                if !diff_node(x, y, at, ops, fuel, &[], next_snap) { return false }
                                at.pop();
                            } else {
                                let mut nested = at.clone();
                                nested.push(StepRef::Key(kstr));
                                if !diff_node(&rx, &ry, &mut nested, ops, fuel, &[], next_snap) { return false }
                            }
                            continue;
                        }
                    } else if in_thread && ka == "commands" {
                        if let Some(sc) = snap_ctx {
                            let o_def = x.is_null() && sc.old_thread_parts.is_some_and(|p| p.defer_commands);
                            let n_def = y.is_null() && sc.new_thread_parts.is_some_and(|p| p.defer_commands);
                            if o_def && n_def {
                                continue;
                            }
                            if o_def || n_def {
                                let rx = if o_def { crate::session::composer::words_ref() } else { x };
                                let ry = if n_def { crate::session::composer::words_ref() } else { y };
                                if std::ptr::eq(rx, ry) { continue; }
                                at.push(StepRef::Key(ka.as_str()));
                                if !diff_plain(rx, ry, at, ops, fuel) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    } else if in_thread && is_deferred_thread_key(ka.as_str()) {
                        if let Some(sc) = snap_ctx {
                            if sc.old_thread_parts.is_some_and(|p| p.keys.is_some())
                                || sc.new_thread_parts.is_some_and(|p| p.keys.is_some())
                            {
                                let kstr = ka.as_str();
                                if x.is_null()
                                    && y.is_null()
                                    && matches!(
                                        (
                                            sc.old_thread_parts.and_then(|p| p.keys.as_ref()),
                                            sc.new_thread_parts.and_then(|p| p.keys.as_ref()),
                                        ),
                                        (Some(ok), Some(nk))
                                            if ok.id != 0
                                                && ok.id == nk.id
                                                && (kstr != "tools" || (ok.defer_tools && nk.defer_tools))
                                    )
                                {
                                    continue;
                                }
                                let rx = resolve_thread_key_val(kstr, x, sc.old_thread_parts);
                                let ry = resolve_thread_key_val(kstr, y, sc.new_thread_parts);
                                if std::ptr::eq(rx, ry) {
                                    continue;
                                }
                                at.push(StepRef::Key(kstr));
                                if !diff_plain(rx, ry, at, ops, fuel) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    } else if in_thread && ka == "pickerAgents" {
                        if let Some(sc) = snap_ctx {
                            if matches!((sc.old_picker_agents, sc.new_picker_agents), (Some((oi, _)), Some((ni, _))) if oi != 0 && oi == ni) {
                                continue;
                            }
                            let rx = sc.old_picker_agents.map(|(_, v)| v).unwrap_or(x);
                            let ry = sc.new_picker_agents.map(|(_, v)| v).unwrap_or(y);
                            at.push(StepRef::Key(ka.as_str()));
                            if !diff_node(rx, ry, at, ops, fuel, &[], None) { return false }
                            at.pop();
                            continue;
                        }
                    } else if in_thread && ka == "entries" {
                        if let Some(sc) = snap_ctx {
                            match (sc.old_thread_entries, sc.new_thread_entries) {
                                (Some(oe), Some(ne)) if oe.base_id != 0 && oe.base_id == ne.base_id => {
                                    if oe.tail.is_empty() && ne.tail.is_empty() {
                                        continue;
                                    }
                                    if oe.tail.len() == ne.tail.len()
                                        && oe.tail.iter().zip(&ne.tail).all(|(a, b)| ident_ref(a) == ident_ref(b))
                                    {
                                        let base_len = oe.base.array_len().unwrap_or(0);
                                        at.push(StepRef::Key(ka.as_str()));
                                        for (j, (ox, ny)) in oe.tail.iter().zip(&ne.tail).enumerate() {
                                            if std::sync::Arc::ptr_eq(ox, ny) { continue; }
                                            at.push(StepRef::At(base_len + j));
                                            if !diff_node(ox, ny, at, ops, fuel, &[], None) { return false }
                                            at.pop();
                                        }
                                        at.pop();
                                        continue;
                                    }
                                    if let Some(base_len) = oe.base.array_len() {
                                        let tail_ids: Option<Vec<(u8, &str)>> = {
                                            let mut ids = Vec::with_capacity(ne.tail.len());
                                            let mut ok = true;
                                            for v in &ne.tail {
                                                let Some(id) = ident_ref(v) else { ok = false; break; };
                                                if ids.contains(&id) || oe.base.contains_key_hash(ident_hash(id)) != Some(false) {
                                                    ok = false;
                                                    break;
                                                }
                                                ids.push(id);
                                            }
                                            ok.then_some(ids)
                                        };
                                        if let Some(new_tail_ids) = tail_ids {
                                            if *fuel == 0 { return false }
                                            *fuel -= 1;
                                            let mut specs = Vec::with_capacity(base_len + ne.tail.len());
                                            for i in 0..base_len { specs.push(Spec::Old(i)); }
                                            let mut reused_tail: Vec<(usize, usize)> = Vec::with_capacity(ne.tail.len());
                                            for (j, (ny, id)) in ne.tail.iter().zip(new_tail_ids).enumerate() {
                                                if let Some(k) = oe.tail.iter().position(|ov| ident_ref(ov) == Some(id)) {
                                                    specs.push(Spec::Old(base_len + k));
                                                    reused_tail.push((k, j));
                                                } else {
                                                    specs.push(Spec::New((**ny).clone()));
                                                }
                                            }
                                            at.push(StepRef::Key(ka.as_str()));
                                            ops.push(Op::Rebuild(materialize_path(at), specs));
                                            for (k, j) in reused_tail {
                                                if std::sync::Arc::ptr_eq(&oe.tail[k], &ne.tail[j]) { continue; }
                                                at.push(StepRef::At(base_len + j));
                                                if !diff_node(&oe.tail[k], &ne.tail[j], at, ops, fuel, &[], None) { return false }
                                                at.pop();
                                            }
                                            at.pop();
                                            continue;
                                        }
                                    }
                                    if !diff_deferred_entries(Some(oe), Some(ne), x, y, at, ka.as_str(), ops, fuel) { return false }
                                    continue;
                                }
                                (Some(oe), Some(ne)) if oe.base.disjoint(&ne.base) && {
                                    // Fast disjoint check even when either thread has streaming tail entries:
                                    // verify all tail entries have unique keys disjoint from the other side
                                    // without decoding `oe.base`.
                                    let mut ok = true;
                                    let mut new_tail_ids: Vec<(u8, &str)> = Vec::with_capacity(ne.tail.len());
                                    for v in &ne.tail {
                                        let Some(id) = ident_ref(v) else { ok = false; break; };
                                        let h = ident_hash(id);
                                        if new_tail_ids.contains(&id)
                                            || ne.base.contains_key_hash(h) != Some(false)
                                            || oe.base.contains_key_hash(h) != Some(false)
                                        {
                                            ok = false;
                                            break;
                                        }
                                        new_tail_ids.push(id);
                                    }
                                    if ok {
                                        for v in &oe.tail {
                                            if let Some(id) = ident_ref(v) {
                                                let h = ident_hash(id);
                                                if new_tail_ids.contains(&id)
                                                    || ne.base.contains_key_hash(h) != Some(false)
                                                {
                                                    ok = false;
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                    // Ensure non-empty mismatch when both are empty would be a no-op (not Rebuild).
                                    ok && (oe.base.array_len().unwrap_or(0) + oe.tail.len() > 0
                                        || ne.base.array_len().unwrap_or(0) + ne.tail.len() > 0)
                                } => {
                                    // The ordinary keyed diff emits only New specs.
                                    // Move the decoded rows straight into those specs without decoding `oe.base`.
                                    if *fuel == 0 { return false }
                                    *fuel -= 1;
                                    let Value::Array(rows) = ne.materialize() else { unreachable!() };
                                    at.push(StepRef::Key(ka.as_str()));
                                    ops.push(Op::Rebuild(materialize_path(at), rows.into_iter().map(Spec::New).collect()));
                                    at.pop();
                                    continue;
                                }
                                (oe_opt, ne_opt) if oe_opt.is_some() || ne_opt.is_some() => {
                                    if !diff_deferred_entries(oe_opt, ne_opt, x, y, at, ka.as_str(), ops, fuel) { return false }
                                    continue;
                                }
                                _ => {}
                            }
                        }
                    } else if in_bot && ka == "posts" {
                        if let Some(sc) = snap_ctx {
                            let old_rp = sc.old_room_posts.filter(|rp| !rp.is_swarm);
                            let new_rp = sc.new_room_posts.filter(|rp| !rp.is_swarm);
                            if old_rp.is_some() || new_rp.is_some() {
                                if matches!((old_rp, new_rp), (Some(o), Some(n)) if (o.id != 0 && o.id == n.id) || std::sync::Arc::ptr_eq(&o.posts, &n.posts)) {
                                    continue;
                                }
                                let rx = old_rp.map(|rp| rp.posts.as_ref()).unwrap_or(x);
                                let ry = new_rp.map(|rp| rp.posts.as_ref()).unwrap_or(y);
                                at.push(StepRef::Key(ka.as_str()));
                                if !diff_plain(rx, ry, at, ops, fuel) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    } else if in_bot && ka == "swarm" {
                        if let Some(sc) = snap_ctx {
                            if sc.old_room_posts.is_some_and(|rp| rp.is_swarm) || sc.new_room_posts.is_some_and(|rp| rp.is_swarm) {
                                at.push(StepRef::Key(ka.as_str()));
                                if !diff_node(x, y, at, ops, fuel, &[], Some(sc)) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    } else if in_swarm && ka == "posts" {
                        if let Some(sc) = snap_ctx {
                            let old_rp = sc.old_room_posts.filter(|rp| rp.is_swarm);
                            let new_rp = sc.new_room_posts.filter(|rp| rp.is_swarm);
                            if old_rp.is_some() || new_rp.is_some() {
                                if matches!((old_rp, new_rp), (Some(o), Some(n)) if (o.id != 0 && o.id == n.id) || std::sync::Arc::ptr_eq(&o.posts, &n.posts)) {
                                    continue;
                                }
                                let rx = old_rp.map(|rp| rp.posts.as_ref()).unwrap_or(x);
                                let ry = new_rp.map(|rp| rp.posts.as_ref()).unwrap_or(y);
                                at.push(StepRef::Key(ka.as_str()));
                                if !diff_plain(rx, ry, at, ops, fuel) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    } else if in_thread && ka == "viewer" {
                        if let Some(sc) = snap_ctx {
                            if sc.old_viewer_mech.is_some() || sc.new_viewer_mech.is_some() {
                                at.push(StepRef::Key(ka.as_str()));
                                if !diff_node(x, y, at, ops, fuel, &[], Some(sc)) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    } else if in_viewer && ka == "mech" {
                        if let Some(sc) = snap_ctx {
                            if matches!((sc.old_viewer_mech, sc.new_viewer_mech), (Some(om), Some(nm)) if om.id != 0 && om.id == nm.id) {
                                continue;
                            }
                            let rx = sc.old_viewer_mech.map(|m| m.value.as_ref()).unwrap_or(x);
                            let ry = sc.new_viewer_mech.map(|m| m.value.as_ref()).unwrap_or(y);
                            at.push(StepRef::Key(ka.as_str()));
                            if !diff_node(rx, ry, at, ops, fuel, &[], None) { return false }
                            at.pop();
                            continue;
                        }
                    } else if in_viewer && ka == "tiles" {
                        if let Some(sc) = snap_ctx {
                            if sc.old_viewer_mech.is_some_and(|m| !m.tile_ids.is_empty())
                                || sc.new_viewer_mech.is_some_and(|m| !m.tile_ids.is_empty())
                            {
                                at.push(StepRef::Key(ka.as_str()));
                                if !diff_node(x, y, at, ops, fuel, &[], Some(sc)) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    } else if in_tiles {
                        if let Some(sc) = snap_ctx {
                            let tid = ka.as_str();
                            if sc.old_viewer_mech.is_some_and(|m| m.tile_ids.iter().any(|t| t == tid))
                                || sc.new_viewer_mech.is_some_and(|m| m.tile_ids.iter().any(|t| t == tid))
                            {
                                at.push(StepRef::Key(tid));
                                if !diff_node(x, y, at, ops, fuel, &[], Some(sc)) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    } else if let Some(tid) = in_tile {
                        if ka == "mech" {
                            if let Some(sc) = snap_ctx {
                                let om = sc.old_viewer_mech.filter(|m| m.tile_ids.iter().any(|t| t == tid));
                                let nm = sc.new_viewer_mech.filter(|m| m.tile_ids.iter().any(|t| t == tid));
                                if matches!((om, nm), (Some(o), Some(n)) if o.id != 0 && o.id == n.id) {
                                    continue;
                                }
                                let rx = om.map(|m| m.value.as_ref()).unwrap_or(x);
                                let ry = nm.map(|m| m.value.as_ref()).unwrap_or(y);
                                at.push(StepRef::Key(ka.as_str()));
                                if !diff_node(rx, ry, at, ops, fuel, &[], None) { return false }
                                at.pop();
                                continue;
                            }
                        }
                    }
                    at.push(StepRef::Key(ka.as_str()));
                    if !diff_node(x, y, at, ops, fuel, child_skip, child_snap) { return false }
                    at.pop();
                }
                if !matched {
                    ops.truncate(ops_mark);
                    *fuel = fuel_mark;
                    let val = hydrate_new_at(at, n, snap_ctx);
                    ops.push(Op::Set(materialize_path(at), val));
                }
            } else {
                let val = hydrate_new_at(at, n, snap_ctx);
                ops.push(Op::Set(materialize_path(at), val));
            }
            true
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() == b.len() {
                let ops_mark = ops.len();
                let fuel_mark = *fuel;
                let mut same_idents = true;
                for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                    if ident_ref(x) != ident_ref(y) {
                        same_idents = false;
                        break;
                    }
                    at.push(StepRef::At(i));
                    if !diff_node(x, y, at, ops, fuel, &[], None) { return false }
                    at.pop();
                }
                if same_idents {
                    return true;
                }
                ops.truncate(ops_mark);
                *fuel = fuel_mark;
            }
            if let Some(new_ids) = extract_unique_idents(b) {
                let mut old_pos: crate::state::FastMap<(u8, &str), usize> = crate::state::FastMap::with_capacity_and_hasher(a.len(), Default::default());
                for (i, v) in a.iter().enumerate() {
                    if let Some(id) = ident_ref(v) { old_pos.entry(id).or_insert(i); }
                }
                let mut specs = Vec::with_capacity(b.len());
                let mut reused: Vec<(usize, usize)> = Vec::with_capacity(b.len());
                for (j, (x, id)) in b.iter().zip(new_ids).enumerate() {
                    match old_pos.get(&id).copied() {
                        Some(i) => { specs.push(Spec::Old(i)); reused.push((i, j)); }
                        None => specs.push(Spec::New(x.clone())),
                    }
                }
                ops.push(Op::Rebuild(materialize_path(at), specs));
                for (i, j) in reused {
                    let (ox, ny) = (&a[i], &b[j]);
                    at.push(StepRef::At(j));
                    if !diff_plain(ox, ny, at, ops, fuel) { return false }
                    at.pop();
                }
            } else {
                ops.push(Op::Rebuild(materialize_path(at), unkeyed(a, b)));
            }
            true
        }
        _ => {
            let val = hydrate_new_at(at, n, snap_ctx);
            ops.push(Op::Set(materialize_path(at), val));
            true
        }
    }
}

/// The ops from `old` to `new`. Some([]) exactly when they are equal; None: send `new` whole (out of fuel).
#[cfg(test)]
pub fn diff(old: &Value, new: &Value) -> Option<Vec<Op>> {
    diff_skip_shown(old, new, &[])
}

/// Like `diff`, but skips recursing into top-level `shown.<key>` subtrees listed in `skip_shown`
/// when the caller has proven (via immutable cache generation IDs) that those subtrees are identical.
#[cfg(test)]
pub fn diff_skip_shown(old: &Value, new: &Value, skip_shown: &[&str]) -> Option<Vec<Op>> {
    let mut ops: Vec<Op> = Vec::new();
    let mut at: Vec<StepRef<'_>> = Vec::with_capacity(16);
    let mut fuel = FUEL;
    if !diff_node(old, new, &mut at, &mut ops, &mut fuel, skip_shown, None) { return None }
    Some(ops)
}

/// Like `diff_skip_shown`, but resolves elided `shown.<key>` placeholders directly from `SnapDiffCtx`
/// without cloning the 14 sidebar subtrees into `old` or `new`.
pub fn diff_with_snaps<'a>(old: &'a Value, new: &'a Value, snap_ctx: &SnapDiffCtx<'a>) -> Option<Vec<Op>> {
    let mut ops: Vec<Op> = Vec::new();
    let mut at: Vec<StepRef<'_>> = Vec::with_capacity(16);
    let mut fuel = FUEL;
    if !diff_node(old, new, &mut at, &mut ops, &mut fuel, &[], Some(snap_ctx)) { return None }
    Some(ops)
}

fn unkeyed(a: &[Value], b: &[Value]) -> Vec<Spec> {
    let (lo, ln) = (a.len(), b.len());
    let p = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let s = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count().min(lo - p).min(ln - p);
    let mut v: Vec<Spec> = (0..p).map(Spec::Old).collect();
    v.extend(b[p..ln - s].iter().cloned().map(Spec::New));
    v.extend((lo - s..lo).map(Spec::Old));
    v
}

fn path_json(p: &[Step]) -> Value { Value::Array(p.iter().map(|s| match s { Step::Key(k) => json!(k), Step::At(i) => json!(i) }).collect()) }

fn path_into_json(p: Vec<Step>) -> Value {
    Value::Array(p.into_iter().map(|s| match s {
        Step::Key(k) => Value::String(k),
        Step::At(i) => json!(i),
    }).collect())
}

/// The ops as the wire carries them. A set of the very draft the request carried goes as ["t", path].
#[cfg(test)]
pub fn ops_json(ops: &[Op], draft: &str) -> Value {
    Value::Array(ops.iter().map(|op| match op {
        Op::Set(p, v) => if !draft.is_empty() && v.as_str() == Some(draft) { json!(["t", path_json(p)]) } else { json!(["s", path_json(p), v]) },
        Op::Rebuild(p, ss) => json!(["a", path_json(p), ss.iter().map(|s| match s { Spec::Old(i) => json!([0, i]), Spec::New(v) => json!([1, v]) }).collect::<Vec<_>>()]),
    }).collect())
}

/// Move-based variant of `ops_json` that avoids cloning/re-serializing every `Value` inside `Op::Set` and `Spec::New`.
pub fn ops_into_json(ops: Vec<Op>, draft: &str) -> Value {
    Value::Array(ops.into_iter().map(|op| match op {
        Op::Set(p, v) => {
            if !draft.is_empty() && v.as_str() == Some(draft) {
                Value::Array(vec![Value::String("t".into()), path_into_json(p)])
            } else {
                Value::Array(vec![Value::String("s".into()), path_into_json(p), v])
            }
        }
        Op::Rebuild(p, ss) => {
            let specs = Value::Array(ss.into_iter().map(|s| match s {
                Spec::Old(i) => Value::Array(vec![json!(0), json!(i)]),
                Spec::New(v) => Value::Array(vec![json!(1), v]),
            }).collect());
            Value::Array(vec![Value::String("a".into()), path_into_json(p), specs])
        }
    }).collect())
}

/// Drafts this long go by reference (shorter ones cost less than finding them).
pub fn draft_is_long(draft: &str) -> bool { draft.chars().count() >= 1024 }

fn undraft(v: &Value, draft: &str) -> Value {
    match v {
        Value::String(s) if s == draft => json!(""),
        Value::Array(x) => Value::Array(x.iter().map(|y| undraft(y, draft)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, y)| (k.clone(), undraft(y, draft))).collect()),
        _ => v.clone(),
    }
}
fn drafted(v: &Value, at: &mut Vec<Step>, draft: &str, out: &mut Vec<Vec<Step>>) {
    match v {
        Value::String(s) if s == draft => out.push(at.clone()),
        Value::Array(x) => for (i, y) in x.iter().enumerate() { at.push(Step::At(i)); drafted(y, at, draft, out); at.pop(); },
        Value::Object(o) => for (k, y) in o { at.push(Step::Key(k.clone())); drafted(y, at, draft, out); at.pop(); },
        _ => {}
    }
}
/// A whole body as ops from nothing, every copy of the long draft by reference (so it never carries the text back).
pub fn whole_ops(body: &Value, draft: &str) -> Value {
    let mut refs = Vec::new(); drafted(body, &mut vec![], draft, &mut refs);
    let mut ops = vec![json!(["s", [], undraft(body, draft)])];
    ops.extend(refs.iter().map(|p| json!(["t", path_json(p)])));
    Value::Array(ops)
}

/// The oracle: ops applied to a base (what src/web/view-delta.js and the native clients do).
#[cfg(test)]
pub fn apply(ops: &[Op], base: &Value) -> Value {
    fn at<'a>(v: &'a mut Value, p: &[Step]) -> &'a mut Value {
        match p.split_first() { None => v, Some((Step::Key(k), rest)) => at(v.as_object_mut().unwrap().get_mut(k).unwrap(), rest), Some((Step::At(i), rest)) => at(&mut v.as_array_mut().unwrap()[*i], rest) }
    }
    let mut v = base.clone();
    for op in ops {
        match op {
            Op::Set(p, x) => *at(&mut v, p) = x.clone(),
            Op::Rebuild(p, ss) => { let old = at(&mut v, p).as_array().cloned().unwrap_or_default();
                *at(&mut v, p) = Value::Array(ss.iter().map(|s| match s { Spec::Old(i) => old[*i].clone(), Spec::New(x) => x.clone() }).collect()); }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Rng(u64);
    impl Rng { fn n(&mut self, m: u64) -> u64 { self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (self.0 >> 33) % m } }
    fn tree(r: &mut Rng, depth: u32) -> Value {
        match if depth == 0 { r.n(3) } else { r.n(7) } {
            0 => json!(r.n(5)), 1 => json!(format!("s{}", r.n(4))), 2 => json!(r.n(2) == 0),
            3 | 4 => { let n = r.n(4); Value::Object((0..n).map(|i| (format!("k{}", if r.n(5) == 0 { 9 + i } else { i }), tree(r, depth - 1))).collect()) }
            5 => { let n = r.n(6); Value::Array((0..n).map(|_| { let mut o = serde_json::Map::new(); o.insert("id".into(), json!(format!("e{}", r.n(7)))); o.insert("v".into(), tree(r, depth - 1)); Value::Object(o) }).collect()) }
            _ => { let n = r.n(5); Value::Array((0..n).map(|_| tree(r, depth - 1)).collect()) }
        }
    }
    fn mutate(r: &mut Rng, v: &Value, depth: u32) -> Value {
        match v {
            Value::Object(o) if r.n(3) > 0 => Value::Object(o.iter().map(|(k, x)| (k.clone(), if r.n(3) == 0 { mutate(r, x, depth) } else { x.clone() })).collect()),
            Value::Array(a) if r.n(3) > 0 => { let mut a = a.clone(); match r.n(4) { 0 if !a.is_empty() => { a.remove(r.n(a.len() as u64) as usize); } 1 => a.insert(r.n(a.len() as u64 + 1) as usize, tree(r, 2)), 2 if a.len() > 1 => { let i = r.n(a.len() as u64) as usize; let x = a.remove(i); a.insert(r.n(a.len() as u64 + 1) as usize, x) } _ => { if let Some(x) = a.first().cloned() { a[0] = mutate(r, &x, depth) } } } Value::Array(a) }
            _ => if r.n(2) == 0 { tree(r, 2) } else { v.clone() },
        }
    }
    // laws view_delta_same / view_delta_empty_same / the oracle round trip
    #[test] fn view_delta_round_trip_on_random_bodies() {
        let mut r = Rng(7); let mut some = 0;
        for _ in 0..3000 {
            let old = tree(&mut r, 4); let new = if r.n(4) == 0 { tree(&mut r, 4) } else { mutate(&mut r, &old, 3) };
            match diff(&old, &new) { Some(ops) => { assert_eq!(apply(&ops, &old), new, "ops {ops:?}"); assert_eq!(ops.is_empty(), old == new); if !ops.is_empty() { some += 1 } } None => panic!("no fuel problem expected") }
        }
        assert!(some > 1000);
    }
    #[test] fn keyed_rows_move_and_only_the_changed_one_is_sent() {
        let old = json!({"projects":[{"id":"a","n":1},{"id":"b","n":2},{"id":"c","n":3}]});
        let new = json!({"projects":[{"id":"c","n":3},{"id":"a","n":9},{"id":"d","n":4}]});
        let ops = diff(&old, &new).unwrap();
        assert_eq!(ops[0], Op::Rebuild(vec![Step::Key("projects".into())], vec![Spec::Old(2), Spec::Old(0), Spec::New(json!({"id":"d","n":4}))]));
        assert_eq!(apply(&ops, &old), new);
        assert!(serde_json::to_string(&ops_json(&ops, "")).unwrap().len() < serde_json::to_string(&new).unwrap().len() + 40);
    }
    #[test] fn a_long_draft_is_never_carried_back() {
        let draft = "x".repeat(2000); let body = json!({"session":{"drafts":{"t1": draft.clone()}},"shown":{"composer": draft.clone()}});
        assert!(draft_is_long(&draft)); let w = whole_ops(&body, &draft);
        assert_eq!(w.as_array().unwrap().len(), 3); assert!(!serde_json::to_string(&w).unwrap().contains(&draft));
    }
    #[test] fn diff_skip_shown_matches_diff_and_handles_key_mismatch() {
        let old = json!({"shown":{"jump":[{"id":"j1","v":1}],"projects":[{"id":"p1"}],"thread":{"title":"old"}},"session":{"rid":1}});
        let new = json!({"shown":{"jump":[{"id":"j1","v":1}],"projects":[{"id":"p1"}],"thread":{"title":"new"}},"session":{"rid":2}});
        let ops_full = diff(&old, &new).unwrap();
        let ops_skip = diff_skip_shown(&old, &new, &["jump", "projects"]).unwrap();
        assert_eq!(ops_skip, ops_full);
        assert_eq!(apply(&ops_skip, &old), new);
        // Key set change in `shown` must still fall back to Op::Set of whole `shown`
        let new_extra = json!({"shown":{"jump":[{"id":"j1","v":1}],"projects":[{"id":"p1"}],"thread":{"title":"new"},"extra":true},"session":{"rid":2}});
        assert_eq!(diff_skip_shown(&old, &new_extra, &["jump", "projects"]), diff(&old, &new_extra));
        // Key rename in `shown` (same len, different key) must still fall back to Op::Set
        let new_renamed = json!({"shown":{"jump":[{"id":"j1","v":1}],"projects":[{"id":"p1"}],"other":{"title":"new"}},"session":{"rid":2}});
        assert_eq!(diff_skip_shown(&old, &new_renamed, &["jump", "projects"]), diff(&old, &new_renamed));
    }

    #[test] fn diff_with_snaps_defers_thread_entries_with_exact_parity() {
        let e1 = json!([
            {"id":"m1","kind":"user","text":"hi","blocks":[{"tag":"p","text":"hi"}]},
            {"id":"m2","kind":"assistant","text":"hello","blocks":[{"tag":"p","text":"hello"}]}
        ]);
        let e2 = json!([
            {"id":"m1","kind":"user","text":"hi","blocks":[{"tag":"p","text":"hi"}]},
            {"id":"m2","kind":"assistant","text":"hello","blocks":[{"tag":"p","text":"hello"}]},
            {"id":"@working:t1","kind":"assistant","text":"Working","blocks":[{"tag":"p","text":"Working"}]}
        ]);
        let old_full = json!({"shown":{"thread":{"title":"T","entries":e1.clone()}}});
        let new_full_same = json!({"shown":{"thread":{"title":"T2","entries":e1.clone()}}});
        let new_full_diff = json!({"shown":{"thread":{"title":"T2","entries":e2.clone()}}});
        let old_def = json!({"shown":{"thread":{"title":"T","entries":null}}});
        let new_def = json!({"shown":{"thread":{"title":"T2","entries":null}}});

        let e1_arc = std::sync::Arc::new(e1.clone());
        let e2_arc = std::sync::Arc::new(e2.clone());
        let de1 = crate::presenter::DeferredEntries::base_only(41, std::sync::Arc::clone(&e1_arc));
        let de2 = crate::presenter::DeferredEntries::base_only(42, std::sync::Arc::clone(&e2_arc));

        // Same entries_id: O(1) skip matches full diff
        let ctx_same = SnapDiffCtx {
            old_thread_entries: Some(&de1), new_thread_entries: Some(&de1),
            ..Default::default()
        };
        let ops_same = diff_with_snaps(&old_def, &new_def, &ctx_same).unwrap();
        assert_eq!(ops_same, diff(&old_full, &new_full_same).unwrap());
        assert_eq!(apply(&ops_same, &old_full), new_full_same);

        // Changed entries_id: resolves from Arc and diffs identically to full diff
        let ctx_diff = SnapDiffCtx {
            old_thread_entries: Some(&de1), new_thread_entries: Some(&de2),
            ..Default::default()
        };
        let ops_diff = diff_with_snaps(&old_def, &new_def, &ctx_diff).unwrap();
        assert_eq!(ops_diff, diff(&old_full, &new_full_diff).unwrap());
        assert_eq!(apply(&ops_diff, &old_full), new_full_diff);

        // Unrelated keyed histories can move the new rows into the same
        // exact ops that a full decode of both sides would have produced.
        let history = |base_id, id: &str| crate::presenter::DeferredEntries {
            base_id,
            base: std::sync::Arc::new(crate::retained::Packed::timeline(vec![
                json!({"id":id, "text":"row".repeat(1024)}),
            ])),
            tail: Vec::new(),
        };
        let first = history(61, "m61");
        let second = history(62, "m62");
        let original = json!({"shown":{"thread":{"title":"T","entries":first.materialize()}}});
        let target = json!({"shown":{"thread":{"title":"T2","entries":second.materialize()}}});
        let disjoint = SnapDiffCtx {
            old_thread_entries: Some(&first), new_thread_entries: Some(&second), ..ctx_diff
        };
        let ops = diff_with_snaps(&old_def, &new_def, &disjoint).unwrap();
        assert_eq!(ops, diff(&original, &target).unwrap());
        assert_eq!(apply(&ops, &original), target);

        // Same base_id with streaming tail update: O(1) base skip + tail-only diff matches full diff
        let stream1 = json!({"id":"@stream:t1","kind":"assistant","text":"chunk 1","blocks":[{"tag":"p","text":"chunk 1"}],"streaming":true});
        let stream2 = json!({"id":"@stream:t1","kind":"assistant","text":"chunk 1 + 2","blocks":[{"tag":"p","text":"chunk 1 + 2"}],"streaming":true});
        let working = std::sync::Arc::new(json!({"id":"@working:t1","kind":"assistant","text":"Working","blocks":[{"tag":"p","text":"Working"}]}));
        let de_s1 = crate::presenter::DeferredEntries::with_tail(41, std::sync::Arc::clone(&e1_arc), vec![std::sync::Arc::new(stream1), std::sync::Arc::clone(&working)]);
        let de_s2 = crate::presenter::DeferredEntries::with_tail(41, std::sync::Arc::clone(&e1_arc), vec![std::sync::Arc::new(stream2), working]);
        let s1_full = json!({"shown":{"thread":{"title":"T","entries":de_s1.materialize()}}});
        let s2_full = json!({"shown":{"thread":{"title":"T2","entries":de_s2.materialize()}}});
        let ctx_s = SnapDiffCtx {
            old_thread_entries: Some(&de_s1), new_thread_entries: Some(&de_s2),
            ..Default::default()
        };
        let ops_s = diff_with_snaps(&old_def, &new_def, &ctx_s).unwrap();
        assert_eq!(ops_s, diff(&s1_full, &s2_full).unwrap());
        assert_eq!(apply(&ops_s, &s1_full), s2_full);

        // Deferred -> inline: resolves old from Arc and diffs against inline new
        let new_inline = json!({"shown":{"thread":{"title":"T2","entries":e2.clone()}}});
        let ctx_stream = SnapDiffCtx {
            old_thread_entries: Some(&de1), new_thread_entries: None,
            ..Default::default()
        };
        let ops_stream = diff_with_snaps(&old_def, &new_inline, &ctx_stream).unwrap();
        assert_eq!(ops_stream, diff(&old_full, &new_full_diff).unwrap());
        assert_eq!(apply(&ops_stream, &old_full), new_full_diff);

        // Null -> Object (opening thread from recent): hydrates entries in Set op
        let recent = json!({"shown":{"thread":null}});
        let ctx_open = SnapDiffCtx {
            old_thread_entries: None, new_thread_entries: Some(&de2),
            ..Default::default()
        };
        let ops_open = diff_with_snaps(&recent, &new_def, &ctx_open).unwrap();
        assert_eq!(ops_open, diff(&recent, &new_full_diff).unwrap());
        assert_eq!(apply(&ops_open, &recent), new_full_diff);

        // Thread object key-set change: hydrates entries in whole-thread Set op
        let new_extra_def = json!({"shown":{"thread":{"title":"T2","entries":null,"extra":true}}});
        let new_extra_full = json!({"shown":{"thread":{"title":"T2","entries":e2.clone(),"extra":true}}});
        let ops_extra = diff_with_snaps(&old_def, &new_extra_def, &ctx_diff).unwrap();
        assert_eq!(ops_extra, diff(&old_full, &new_extra_full).unwrap());
        assert_eq!(apply(&ops_extra, &old_full), new_extra_full);
    }

    #[test]
    fn value_eq_ordered_respects_key_order_and_a_sidebar_miss_diffs_exactly() {
        // 1. Key-order sensitivity check (serde_json preserve_order ignores key order in PartialEq)
        let a: Value = serde_json::from_str(r#"{"a":1,"b":2}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"b":2,"a":1}"#).unwrap();
        assert_eq!(a, b);
        assert!(!value_eq_ordered(&a, &b), "value_eq_ordered must detect different object key order");
        assert!(value_eq_ordered(&a, &a.clone()));
        let mut b_ok = 16;
        assert!(value_eq_ordered_bounded(&a, &a.clone(), &mut b_ok));
        let mut b_ord = 16;
        assert!(!value_eq_ordered_bounded(&a, &b, &mut b_ord));
        let mut b_tight = 1;
        assert!(!value_eq_ordered_bounded(&a, &a.clone(), &mut b_tight), "exhausted budget must return false");
        // Empty array/object inline fast path must match apply() round-trip exactly
        let o_empty = json!({"a": [], "b": {}, "c": [1, [], {}], "d": "x"});
        let n_empty = json!({"a": [], "b": {}, "c": [1, [], {}], "d": "y"});
        let ops_e = diff(&o_empty, &n_empty).unwrap();
        let applied = apply(&ops_e, &o_empty);
        assert_eq!(applied, n_empty);
        assert_eq!(ops_e.len(), 1);

        // 2. Realistic 106-project + 1000-jump sidebar miss diff parity & timing
        use crate::present::screen::{InvValues, SnapFields};
        use crate::retained::Packed;
        use std::sync::Arc;

        let make_projects = |bump_idx: usize, rev: u64| -> Value {
            let mut projs = Vec::with_capacity(106);
            for i in 0..106 {
                let idx = if i == 0 { bump_idx } else if i <= bump_idx { i - 1 } else { i };
                let rows: Vec<Value> = (0..6)
                    .map(|r| json!({
                        "id": format!("t-{idx}-{r}"),
                        "title": format!("Thread {idx}-{r}"),
                        "ago": if idx == bump_idx && r == 0 { format!("{rev}s") } else { "2h".to_string() },
                        "busy": idx == bump_idx && r == 0,
                        "unread": false,
                    }))
                    .collect();
                projs.push(json!({
                    "id": format!("p-{idx:03}"),
                    "name": format!("Project {idx}"),
                    "icon": "code",
                    "color": "blue",
                    "closed": idx >= 8,
                    "active": rows,
                }));
            }
            Value::Array(projs)
        };
        let make_jump = |rev: u64| -> Value {
            Value::Array(
                (0..1000)
                    .map(|i| json!({
                        "id": format!("j-{i:04}"),
                        "title": format!("Jump item {i}"),
                        "project": format!("Project {}", i % 106),
                        "ago": if i == 0 { format!("{rev}s") } else { "3h".to_string() },
                    }))
                    .collect(),
            )
        };
        let groups_arc = Arc::new(Value::Array((0..40).map(|i| json!({"id": format!("g-{i}"), "name": format!("Group {i}")})).collect()));
        let rooms_arc = Arc::new(Value::Array((0..12).map(|i| json!({"id": format!("r-{i}"), "name": format!("Room {i}")})).collect()));
        let bots_val = Value::Array((0..5).map(|i| json!({"id": format!("b-{i}"), "name": format!("Bot {i}"), "mood": "ok"})).collect());
        let tabs_val = json!([{"id":"focus","n":3},{"id":"projects","n":106},{"id":"crew","n":5}]);

        let old_p = make_projects(0, 1);
        let new_p = make_projects(5, 2);
        let old_j = make_jump(1);
        let new_j = make_jump(2);

        let mut old_m = serde_json::Map::new();
        old_m.insert("projects".into(), old_p.clone());
        old_m.insert("bots".into(), bots_val.clone());
        old_m.insert("sideTabs".into(), tabs_val.clone());
        let mut new_m = serde_json::Map::new();
        new_m.insert("projects".into(), new_p.clone());
        new_m.insert("bots".into(), bots_val.clone());
        new_m.insert("sideTabs".into(), tabs_val.clone());

        let old_inv = Arc::new(InvValues::new(Arc::clone(&rooms_arc), Arc::clone(&groups_arc), Packed::from_hot(old_j.clone())));
        let new_inv = Arc::new(InvValues::new(Arc::clone(&rooms_arc), Arc::clone(&groups_arc), Packed::from_hot(new_j.clone())));
        let old_snap = SnapFields { charge: Default::default(), id: 1, inv_id: 1, fields: old_m.into(), core: None, inv: Some(old_inv), first_bot_name: None };
        let new_snap = SnapFields { charge: Default::default(), id: 2, inv_id: 2, fields: new_m.into(), core: None, inv: Some(new_inv), first_bot_name: None };

        let old_body = json!({"shown": {"projects": null, "bots": null, "sideTabs": null, "rooms": null, "groupsTo": null, "jump": null}});
        let new_body = old_body.clone();
        let old_full = json!({"shown": {"projects": old_p, "bots": bots_val, "sideTabs": tabs_val, "rooms": *rooms_arc, "groupsTo": *groups_arc, "jump": old_j}});
        let new_full = json!({"shown": {"projects": new_p, "bots": bots_val, "sideTabs": tabs_val, "rooms": *rooms_arc, "groupsTo": *groups_arc, "jump": new_j}});

        let ctx = SnapDiffCtx { old_snap: Some(&old_snap), new_snap: Some(&new_snap), ..Default::default() };
        let ops_snap = diff_with_snaps(&old_body, &new_body, &ctx).unwrap();
        let ops_full = diff(&old_full, &new_full).unwrap();
        assert_eq!(ops_snap, ops_full, "SnapFields diff must match full diff bit-for-bit");
        assert_eq!(apply(&ops_snap, &old_full), new_full, "applied ops must reconstruct new body exactly");
    }

    #[test]
    fn diff_plain_deep_nested_sections_edit_reorder_and_fuel_parity() {
        let base = json!({
            "shown": {
                "sections": [
                    {"id": "needs", "rows": [{"id": "t1", "ago": "1m", "menu": [{"id": "pin", "label": "Pin"}]}]},
                    {"id": "active", "rows": [
                        {"key": "p1", "threads": [{"id": "a1", "ago": "2m"}, {"id": "a2", "ago": "3m"}]},
                        {"key": "p2", "threads": [{"id": "b1", "ago": "4m"}, {"id": "b2", "ago": "5m"}]}
                    ]}
                ]
            }
        });
        // 1. Identical produces 0 ops
        assert_eq!(diff(&base, &base).unwrap(), vec![]);
        // 2. Single deep field edit emits exactly 1 Set op at exact path
        let mut edited = base.clone();
        edited["shown"]["sections"][1]["rows"][1]["threads"][1]["ago"] = json!("now");
        let ops = diff(&base, &edited).unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(apply(&ops, &base), edited);
        // 3. Keyed reorder of same-length array falls back to Rebuild + field diff cleanly
        let mut reordered = base.clone();
        let p0 = reordered["shown"]["sections"][1]["rows"][0].clone();
        let mut p1 = reordered["shown"]["sections"][1]["rows"][1].clone();
        p1["threads"][0]["ago"] = json!("just now");
        reordered["shown"]["sections"][1]["rows"] = json!([p1, p0]);
        let ops_r = diff(&base, &reordered).unwrap();
        assert!(matches!(ops_r.first(), Some(Op::Rebuild(_, _))));
        assert_eq!(apply(&ops_r, &base), reordered);
        // 4. Exhausted fuel returns None cleanly
        let mut at = Vec::new();
        let mut out_ops = Vec::new();
        let mut tiny_fuel = 3usize;
        assert!(!diff_plain(&base, &edited, &mut at, &mut out_ops, &mut tiny_fuel));
    }

    #[test]
    fn deferred_thread_parts_parity_and_bench() {
        use crate::present::thread::{DeferredThreadKeys, DeferredThreadParts};
        use std::sync::Arc;
        let models_json = json!({
            "probed": true,
            "claude": ["opus", "sonnet", "haiku", "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-4-5"],
            "codex": ["gpt-5.4", "gpt-5.4-mini"],
            "about": {
                "claude": {
                    "cli": "2.1.357",
                    "labels": {"default": "Default", "opus": "Opus 5.5", "sonnet": "Sonnet 5.5", "haiku": "Haiku 4.5"},
                    "efforts": {"default": ["low", "medium", "high", "max"]}
                },
                "codex": {"cli": "0.1.0", "labels": {"gpt-5.4": "GPT 5.4"}}
            }
        }).to_string();
        let mut st = crate::state::State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/home/user/p","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-opus-5-5","at":2}));
        let (kid1, kmap1, _) = crate::present::keys::keys_with_defer_arc(&st, "t1", 1000, "", Some(&models_json), None).unwrap();
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":3}));
        let (kid2, kmap2, _) = crate::present::keys::keys_with_defer_arc(&st, "t1", 1001, "", Some(&models_json), None).unwrap();

        let make_thread = |title: &str, kmap: &serde_json::Map<String, Value>, defer: bool| -> Value {
            let mut m = serde_json::Map::new();
            m.insert("title".into(), json!(title));
            m.insert("commands".into(), if defer { Value::Null } else { crate::session::composer::words() });
            for (k, v) in kmap {
                m.insert(k.clone(), if defer { Value::Null } else { v.clone() });
            }
            json!({"shown": {"thread": Value::Object(m)}})
        };

        let p1 = DeferredThreadParts { keys: Some(DeferredThreadKeys { id: kid1, map: Arc::clone(&kmap1), defer_tools: true }), defer_commands: true };
        let p2 = DeferredThreadParts { keys: Some(DeferredThreadKeys { id: kid2, map: Arc::clone(&kmap2), defer_tools: true }), defer_commands: true };

        let o_def = make_thread("T", &kmap1, true);
        let n_def_same = make_thread("T2", &kmap1, true);
        let n_def_diff = make_thread("T2", &kmap2, true);
        let o_full = make_thread("T", &kmap1, false);
        let n_full_same = make_thread("T2", &kmap1, false);
        let n_full_diff = make_thread("T2", &kmap2, false);

        // 1. Same keys_id + defer_commands: O(1) skip matches full diff
        let ctx_same = SnapDiffCtx { old_thread_parts: Some(&p1), new_thread_parts: Some(&p1), ..Default::default() };
        let ops_same = diff_with_snaps(&o_def, &n_def_same, &ctx_same).unwrap();
        assert_eq!(ops_same, diff(&o_full, &n_full_same).unwrap());
        assert_eq!(apply(&ops_same, &o_full), n_full_same);

        // 2. Changed keys_id: resolves from Arc and matches full diff
        let ctx_diff = SnapDiffCtx { old_thread_parts: Some(&p1), new_thread_parts: Some(&p2), ..Default::default() };
        let ops_diff = diff_with_snaps(&o_def, &n_def_diff, &ctx_diff).unwrap();
        assert_eq!(ops_diff, diff(&o_full, &n_full_diff).unwrap());
        assert_eq!(apply(&ops_diff, &o_full), n_full_diff);

        // 3. Null -> Object (opening thread): hydrates commands & keys in Set op
        let recent = json!({"shown": {"thread": null}});
        let ctx_open = SnapDiffCtx { new_thread_parts: Some(&p2), ..Default::default() };
        let ops_open = diff_with_snaps(&recent, &n_def_diff, &ctx_open).unwrap();
        assert_eq!(ops_open, diff(&recent, &n_full_diff).unwrap());
        assert_eq!(apply(&ops_open, &recent), n_full_diff);

        // 4. Benchmark full inline thread diff vs deferred thread parts diff
        let iters = 500usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(diff(&o_full, &n_full_same).unwrap());
        }
        let full_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(diff_with_snaps(&o_def, &n_def_same, &ctx_same).unwrap());
        }
        let defer_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!("BENCH view.delta shown.thread: inline={full_us:.1}us deferred={defer_us:.1}us speedup={:.1}x", full_us / defer_us.max(0.001));
    }

    #[test]
    fn deferred_usage_parity_and_bench() {
        let mut st = crate::state::State::new();
        let now: u64 = 1_785_000_000;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/home/user/p","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"u1","project":"p1","title":"T","provider":"claude","model":"claude-opus-5-5","at":10}));
        st.apply(&json!({"$":"TurnChanged","thread":"u1","state":"running","at":now - 20}));
        let ring: Vec<String> = (0..30u64).map(|k| {
            let at = now - 3000 + k * 97;
            format!("{}/15000000/{}/{}/claude-opus-5-5", 12_000 + k * 500, 40_000 + k * 2000, at)
        }).collect();
        st.apply(&json!({"$":"SettingSet","key":"usage.u1","value":"110000/200000","at":now - 30}));
        st.apply(&json!({"$":"SettingSet","key":"tok.t.u1","value":"30/50000/800000/40000/25000/0/2500000000/30/30","at":now - 30}));
        st.apply(&json!({"$":"SettingSet","key":"tok.tm.u1","value":"claude|claude-opus-5-5\t20/30000/500000/25000/15000/0/1800000000/20/20/0/0\nclaude|claude-sonnet-5-5\t10/20000/300000/15000/10000/0/700000000/10/10/0/0","at":now - 30}));
        st.apply(&json!({"$":"SettingSet","key":"tok.tr.u1","value":ring.join(" "),"at":now - 30}));
        st.apply(&json!({"$":"SettingSet","key":"turn.last.u1","value":format!("1500/40000/2000/800/0/90000000/{}/irwotc/claude|claude-opus-5-5", now - 125),"at":now - 40}));
        st.apply(&json!({"$":"SettingSet","key":"turn.live.u1","value":"400/12000/500/200/15000000","at":now - 10}));

        let (uid1, uarc1, _) = crate::present::keys::usage_and_chip_arc(&st, "u1", now);
        st.apply(&json!({"$":"SettingSet","key":"turn.live.u1","value":"900/25000/1200/400/30000000","at":now + 5}));
        let (uid2, uarc2, _) = crate::present::keys::usage_and_chip_arc(&st, "u1", now + 5);
        assert_ne!(uid1, uid2);

        let make_shown = |title: &str, u: Option<&Value>, defer: bool| -> Value {
            let mut sm = serde_json::Map::new();
            sm.insert("title".into(), json!(title));
            if let Some(uv) = u {
                sm.insert("usage".into(), if defer { Value::Null } else { uv.clone() });
                sm.insert("tokChip".into(), json!("12k"));
            }
            json!({"shown": Value::Object(sm)})
        };

        let o_def = make_shown("T", Some(uarc1.as_ref()), true);
        let n_def_same = make_shown("T", Some(uarc1.as_ref()), true);
        let n_def_diff = make_shown("T", Some(uarc2.as_ref()), true);
        let o_full = make_shown("T", Some(uarc1.as_ref()), false);
        let n_full_same = make_shown("T", Some(uarc1.as_ref()), false);
        let n_full_diff = make_shown("T", Some(uarc2.as_ref()), false);
        let room_view = make_shown("Room", None, true);

        // 1. Same usage_id: zero ops, O(1) skip
        let ctx_same = SnapDiffCtx { old_usage: Some((uid1, uarc1.as_ref())), new_usage: Some((uid1, uarc1.as_ref())), ..Default::default() };
        let ops_same = diff_with_snaps(&o_def, &n_def_same, &ctx_same).unwrap();
        assert!(ops_same.is_empty(), "unchanged deferred usage must emit zero ops");
        assert_eq!(ops_same, diff(&o_full, &n_full_same).unwrap());

        // 2. Updated usage_id (turn.live): exact parity with full diff
        let ctx_diff = SnapDiffCtx { old_usage: Some((uid1, uarc1.as_ref())), new_usage: Some((uid2, uarc2.as_ref())), ..Default::default() };
        let ops_diff = diff_with_snaps(&o_def, &n_def_diff, &ctx_diff).unwrap();
        assert!(!ops_diff.is_empty());
        assert_eq!(ops_diff, diff(&o_full, &n_full_diff).unwrap());
        assert_eq!(apply(&ops_diff, &o_full), n_full_diff);

        // 3. Room (no usage) -> Thread (deferred usage): hydrates usage & preserves key order
        let ctx_enter = SnapDiffCtx { new_usage: Some((uid2, uarc2.as_ref())), ..Default::default() };
        let ops_enter = diff_with_snaps(&room_view, &n_def_diff, &ctx_enter).unwrap();
        assert_eq!(ops_enter, diff(&room_view, &n_full_diff).unwrap());
        let applied_enter = apply(&ops_enter, &room_view);
        assert_eq!(applied_enter, n_full_diff);
        let keys_got: Vec<&String> = applied_enter["shown"].as_object().unwrap().keys().collect();
        let keys_exp: Vec<&String> = n_full_diff["shown"].as_object().unwrap().keys().collect();
        assert_eq!(keys_got, keys_exp, "key order must be preserved");

        // 4. Thread (deferred usage) -> Room (no usage)
        let ctx_leave = SnapDiffCtx { old_usage: Some((uid2, uarc2.as_ref())), ..Default::default() };
        let ops_leave = diff_with_snaps(&n_def_diff, &room_view, &ctx_leave).unwrap();
        assert_eq!(ops_leave, diff(&n_full_diff, &room_view).unwrap());
        assert_eq!(apply(&ops_leave, &n_full_diff), room_view);

        // 5. Benchmark inline vs deferred usage diff
        let iters = 1000usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(diff(&o_full, &n_full_same).unwrap());
        }
        let full_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(diff_with_snaps(&o_def, &n_def_same, &ctx_same).unwrap());
        }
        let defer_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!("BENCH view.delta shown.usage: inline={full_us:.2}us deferred={defer_us:.2}us speedup={:.1}x", full_us / defer_us.max(0.001));
    }

    #[test]
    fn deferred_enrich_parity_and_bench() {
        use std::sync::Arc;
        use crate::session::EnrichPayload;

        // Realistic enrich payload: home (with linked machines + steps), presence, fleet, optional prompt & conflicts.
        let make_home = |label: &str| -> Value {
            let linked: Vec<Value> = (0..6).map(|i| json!({
                "id": format!("peer-{i}"),
                "name": format!("machine-{i}.tailnet.ts.net"),
                "online": i % 2 == 0,
                "steps": [
                    {"id": "install", "done": true, "label": "Install runtime"},
                    {"id": "pair", "done": true, "label": "Pair device"},
                    {"id": "sync", "done": i % 2 == 0, "label": "Sync workspace"}
                ],
                "tools": ["kicad", "solidcraft", "git"]
            })).collect();
            json!({
                "here": "workstation",
                "label": label,
                "at": {"link": "peer-0", "name": "machine-0"},
                "linked": linked,
                "staysOn": true,
                "hidden": ["peer-4"],
                "tools": ["peer-0", "peer-1", "peer-2"]
            })
        };
        let make_presence = |away: bool| -> Value {
            json!({
                "away": away,
                "home": "machine-0",
                "here": "workstation",
                "uberName": "Alex",
                "machines": [
                    {"id": "peer-0", "name": "machine-0", "status": "here"},
                    {"id": "peer-1", "name": "machine-1", "status": "away"}
                ]
            })
        };
        let make_fleet = |status: &str| -> Value {
            json!({
                "label_key": status,
                "members": [
                    {"link": "peer-0", "name": "machine-0", "role": "home", "online": true},
                    {"link": "peer-1", "name": "machine-1", "role": "peer", "online": false}
                ]
            })
        };

        let e1 = Arc::new(EnrichPayload::new(
            make_home("v1"),
            make_presence(false),
            make_fleet("fleet.ok"),
            None,
            None,
        ));
        let e2 = Arc::new(EnrichPayload::new(
            make_home("v2"),
            make_presence(true),
            make_fleet("fleet.ok"),
            None,
            None,
        ));
        let e3 = Arc::new(EnrichPayload::new(
            make_home("v2"),
            make_presence(true),
            make_fleet("fleet.ok"),
            Some(json!({"bot": "Alex", "link": "peer-1", "prompt": "Allow tools?"})),
            Some((json!([{"id": "mc-1", "path": "notes.md", "summary": "Conflict"}]), "uber-1".into())),
        ));

        let make_body = |title: &str, en: &EnrichPayload, defer: bool| -> Value {
            let mut sm = serde_json::Map::new();
            sm.insert("title".into(), json!(title));
            if defer {
                en.place_placeholders(&mut sm);
            } else {
                en.hydrate_in_place(&mut sm);
            }
            json!({"shown": Value::Object(sm)})
        };

        let o_def_1 = make_body("T", &e1, true);
        let n_def_1 = make_body("T", &e1, true);
        let n_def_2 = make_body("T", &e2, true);
        let n_def_3 = make_body("T", &e3, true);
        let o_full_1 = make_body("T", &e1, false);
        let n_full_1 = make_body("T", &e1, false);
        let n_full_2 = make_body("T", &e2, false);
        let n_full_3 = make_body("T", &e3, false);

        // 1. Same Arc<EnrichPayload>: zero ops via ptr_eq fast path.
        let ctx_same = SnapDiffCtx { old_enrich: Some(&e1), new_enrich: Some(&e1), ..Default::default() };
        let ops_same = diff_with_snaps(&o_def_1, &n_def_1, &ctx_same).unwrap();
        assert!(ops_same.is_empty());
        assert_eq!(ops_same, diff(&o_full_1, &n_full_1).unwrap());

        // 2. Changed enrich values (same keys): exact parity with materialized diff.
        let ctx_diff = SnapDiffCtx { old_enrich: Some(&e1), new_enrich: Some(&e2), ..Default::default() };
        let ops_diff = diff_with_snaps(&o_def_1, &n_def_2, &ctx_diff).unwrap();
        assert!(!ops_diff.is_empty());
        assert_eq!(ops_diff, diff(&o_full_1, &n_full_2).unwrap());
        assert_eq!(apply(&ops_diff, &o_full_1), n_full_2);

        // 3. Added optional enrich keys (secondMachinePrompt + memoryConflicts + memoryConflictUid).
        let ctx_add = SnapDiffCtx { old_enrich: Some(&e2), new_enrich: Some(&e3), ..Default::default() };
        let ops_add = diff_with_snaps(&n_def_2, &n_def_3, &ctx_add).unwrap();
        assert_eq!(ops_add, diff(&n_full_2, &n_full_3).unwrap());
        let applied_add = apply(&ops_add, &n_full_2);
        assert_eq!(applied_add, n_full_3);
        assert_eq!(
            applied_add["shown"].as_object().unwrap().keys().collect::<Vec<_>>(),
            n_full_3["shown"].as_object().unwrap().keys().collect::<Vec<_>>(),
        );

        // 4. Removed optional enrich keys (e3 -> e2).
        let ctx_rem = SnapDiffCtx { old_enrich: Some(&e3), new_enrich: Some(&e2), ..Default::default() };
        let ops_rem = diff_with_snaps(&n_def_3, &n_def_2, &ctx_rem).unwrap();
        assert_eq!(ops_rem, diff(&n_full_3, &n_full_2).unwrap());
        assert_eq!(apply(&ops_rem, &n_full_3), n_full_2);

        // 5. Mixed: old materialized (None) -> new deferred (Some), and vice versa.
        let ctx_mat_to_def = SnapDiffCtx { old_enrich: None, new_enrich: Some(&e2), ..Default::default() };
        let ops_m2d = diff_with_snaps(&o_full_1, &n_def_2, &ctx_mat_to_def).unwrap();
        assert_eq!(ops_m2d, diff(&o_full_1, &n_full_2).unwrap());
        let ctx_def_to_mat = SnapDiffCtx { old_enrich: Some(&e1), new_enrich: None, ..Default::default() };
        let ops_d2m = diff_with_snaps(&o_def_1, &n_full_2, &ctx_def_to_mat).unwrap();
        assert_eq!(ops_d2m, diff(&o_full_1, &n_full_2).unwrap());

        // 6. Benchmark: before (deep clone enrich into shown + deep diff) vs after (Arc placeholders + ptr_eq skip).
        let iters = 1000usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let mut sm = serde_json::Map::new();
            sm.insert("title".into(), json!("T"));
            e3.hydrate_in_place(&mut sm);
            let n_body = json!({"shown": Value::Object(sm)});
            std::hint::black_box(diff(&n_full_3, &n_body).unwrap());
        }
        let before_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let ctx_same_3 = SnapDiffCtx { old_enrich: Some(&e3), new_enrich: Some(&e3), ..Default::default() };
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let mut sm = serde_json::Map::new();
            sm.insert("title".into(), json!("T"));
            e3.place_placeholders(&mut sm);
            let n_body = json!({"shown": Value::Object(sm)});
            std::hint::black_box(diff_with_snaps(&n_def_3, &n_body, &ctx_same_3).unwrap());
        }
        let after_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!("BENCH view.enrich+delta (clone+diff vs Arc ptr_eq): before={before_us:.2}us after={after_us:.2}us speedup={:.1}x", before_us / after_us.max(0.001));
    }

    #[test]
    fn disjoint_tail_entries_and_shifted_array_parity_and_bench() {
        use std::sync::Arc;
        let mk_entry = |prefix: &str, i: usize| -> Value {
            json!({
                "id": format!("{prefix}-{i:04}"),
                "kind": "message",
                "role": "assistant",
                "text": format!("Body for {prefix} entry {i} {}", "payload ".repeat(24)),
                "meta": {"a": i, "b": i * 2, "c": format!("tag-{i}")}
            })
        };
        // 1. Disjoint thread switch where BOTH old and new threads have streaming `tail` entries.
        let old_base_arr: Vec<Value> = (0..60).map(|i| mk_entry("thA", i)).collect();
        let new_base_arr: Vec<Value> = (0..60).map(|i| mk_entry("thB", i)).collect();
        let old_tail: Vec<Arc<Value>> = (60..64).map(|i| Arc::new(mk_entry("thA", i))).collect();
        let new_tail: Vec<Arc<Value>> = (60..64).map(|i| Arc::new(mk_entry("thB", i))).collect();

        let oe = crate::presenter::DeferredEntries {
            base_id: 101,
            base: Arc::new(crate::retained::Packed::timeline(old_base_arr.clone())),
            tail: old_tail.clone(),
        };
        let ne = crate::presenter::DeferredEntries {
            base_id: 202,
            base: Arc::new(crate::retained::Packed::timeline(new_base_arr.clone())),
            tail: new_tail.clone(),
        };
        let old_full = json!({"shown":{"thread":{"id":"thA","entries": oe.materialize()}}});
        let new_full = json!({"shown":{"thread":{"id":"thB","entries": ne.materialize()}}});
        let old_def = json!({"shown":{"thread":{"id":"thA","entries": Value::Null}}});
        let new_def = json!({"shown":{"thread":{"id":"thB","entries": Value::Null}}});

        let ctx = SnapDiffCtx { old_thread_entries: Some(&oe), new_thread_entries: Some(&ne), ..Default::default() };
        let ops_fast = diff_with_snaps(&old_def, &new_def, &ctx).unwrap();
        let ops_ref = diff(&old_full, &new_full).unwrap();
        assert_eq!(ops_fast, ops_ref);
        assert_eq!(apply(&ops_fast, &old_full), new_full);

        // Edge case: overlapping tail ID between old and new must fall back cleanly to keyed diff.
        let mut overlap_tail = new_tail.clone();
        overlap_tail.push(Arc::new(mk_entry("thA", 61)));
        let ne_overlap = crate::presenter::DeferredEntries {
            base_id: 203,
            base: Arc::new(crate::retained::Packed::timeline(new_base_arr.clone())),
            tail: overlap_tail,
        };
        let new_overlap_full = json!({"shown":{"thread":{"id":"thB","entries": ne_overlap.materialize()}}});
        let ctx_ov = SnapDiffCtx { old_thread_entries: Some(&oe), new_thread_entries: Some(&ne_overlap), ..Default::default() };
        let ops_ov = diff_with_snaps(&old_def, &new_def, &ctx_ov).unwrap();
        assert_eq!(ops_ov, diff(&old_full, &new_overlap_full).unwrap());
        assert_eq!(apply(&ops_ov, &old_full), new_overlap_full);

        // 2. Shifted same-length array (120 heavy elements shifted by 1): early ident_ref mismatch avoids wasted deep diff.
        let arr_a: Vec<Value> = (0..120).map(|i| mk_entry("row", i)).collect();
        let arr_b: Vec<Value> = (1..121).map(|i| mk_entry("row", i)).collect();
        let body_a = json!({"shown":{"rows": arr_a}});
        let body_b = json!({"shown":{"rows": arr_b}});
        let ops_shift = diff(&body_a, &body_b).unwrap();
        assert_eq!(apply(&ops_shift, &body_a), body_b);

        let iters = 200usize;
        // Benchmark realistic thread switch: `oe` is cold CBOR (previous thread), `ne` is in HOT_PACKED (new thread).
        let _warm_ne = ne.base_hot();
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(diff_with_snaps(&old_def, &new_def, &ctx).unwrap());
        }
        let fast_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        // Pre-fix fallback: `diff_deferred_entries` (decodes `oe.base` + `diff_virtual_arrays` + `FastMap`)
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let mut ops = Vec::new();
            let mut fuel = FUEL;
            let at = [StepRef::Key("shown"), StepRef::Key("thread")];
            assert!(diff_deferred_entries(Some(&oe), Some(&ne), &Value::Null, &Value::Null, &at, "entries", &mut ops, &mut fuel));
            std::hint::black_box(ops);
        }
        let slow_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!("BENCH view.delta disjoint-tail thread switch (64 entries, cold old -> hot new): before={slow_us:.1}us -> after={fast_us:.1}us ({:.1}x)", slow_us / fast_us.max(0.001));
    }
}
