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
fn same_keys(a: &serde_json::Map<String, Value>, b: &serde_json::Map<String, Value>) -> bool { a.len() == b.len() && a.keys().zip(b.keys()).all(|(x, y)| x == y) }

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
/// `shown.thread.entries`, and `shown.thread.viewer.mech` placeholders directly from
/// shared `Arc` handles without deep-cloning them into every `body`.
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
    pub old_project_page: Option<(u64, &'a Value)>,
    pub new_project_page: Option<(u64, &'a Value)>,
    pub old_window: Option<&'a Value>,
    pub new_window: Option<&'a Value>,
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
    }
    #[inline]
    fn has_new_thread_defer(&self) -> bool {
        self.new_picker_agents.is_some()
            || self.new_thread_entries.is_some()
            || self.new_viewer_mech.is_some()
    }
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
    project_page: Option<(u64, &Value)>,
) -> Value {
    let mut out = serde_json::Map::with_capacity(m.len());
    for (k, v) in m {
        if k == "thread" && (picker_agents.is_some() || thread_entries.is_some() || viewer_mech.is_some()) {
            if let Some(tm) = v.as_object() {
                out.insert(k.clone(), hydrate_thread_clone(tm, picker_agents, thread_entries, viewer_mech));
                continue;
            }
        }
        if k == "projectPage" {
            if let Some((_, pp)) = project_page {
                out.insert(k.clone(), pp.clone());
                continue;
            }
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
        [] if sc.new_window.is_some() || sc.new_snap.is_some() || sc.has_new_thread_defer() || sc.new_project_page.is_some() => {
            let mut out = serde_json::Map::with_capacity(b.len());
            for (k, v) in b {
                if k == "window" {
                    if let Some(w) = sc.new_window {
                        out.insert(k.clone(), w.clone());
                        continue;
                    }
                } else if k == "shown" {
                    if let Some(sm) = v.as_object() {
                        if sc.new_snap.is_some() || sc.has_new_thread_defer() || sc.new_project_page.is_some() {
                            out.insert(k.clone(), hydrate_shown_clone(sm, sc.new_snap, sc.new_bots_in_body, sc.new_picker_agents, sc.new_thread_entries, sc.new_viewer_mech, sc.new_project_page));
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
        [StepRef::Key("shown")] if sc.new_snap.is_some() || sc.has_new_thread_defer() || sc.new_project_page.is_some() => {
            hydrate_shown_clone(b, sc.new_snap, sc.new_bots_in_body, sc.new_picker_agents, sc.new_thread_entries, sc.new_viewer_mech, sc.new_project_page)
        }
        [StepRef::Key("shown"), StepRef::Key("thread")] if sc.has_new_thread_defer() => {
            hydrate_thread_clone(b, sc.new_picker_agents, sc.new_thread_entries, sc.new_viewer_mech)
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
            if a.len() == b.len() {
                let ops_mark = ops.len();
                let fuel_mark = *fuel;
                let mut matched = true;
                for ((ka, x), (kb, y)) in a.iter().zip(b.iter()) {
                    if ka != kb {
                        matched = false;
                        break;
                    }
                    if *fuel == 0 { return false }
                    *fuel -= 1;
                    if std::ptr::eq(x, y) {
                        continue;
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
                    if ident_ref(x) != ident_ref(y) {
                        same_idents = false;
                        break;
                    }
                    if *fuel == 0 { return false }
                    *fuel -= 1;
                    if std::ptr::eq(x, y) {
                        continue;
                    }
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
                    at.push(StepRef::At(j));
                    if !diff_plain(&a[i], &b[j], at, ops, fuel) { return false }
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
                            if skip_inv && crate::present::screen::INV_SHOWN_KEYS.contains(&kstr) {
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
                                if matches!((sc.old_project_page, sc.new_project_page), (Some((oi, _)), Some((ni, _))) if oi != 0 && oi == ni) {
                                    continue;
                                }
                                let rx = sc.old_project_page.map(|(_, v)| v).unwrap_or(x);
                                let ry = sc.new_project_page.map(|(_, v)| v).unwrap_or(y);
                                if std::ptr::eq(rx, ry) {
                                    continue;
                                }
                                at.push(StepRef::Key(kstr));
                                if !diff_node(rx, ry, at, ops, fuel, &[], None) { return false }
                                at.pop();
                                continue;
                            }
                            if !(kstr == "bots" && (sc.old_bots_in_body || sc.new_bots_in_body))
                                && matches!((sc.old_snap, sc.new_snap), (Some(a), Some(b)) if a.same_stream_fast(kstr, b))
                            {
                                continue;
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
                                (Some(oe), Some(ne)) if oe.tail.is_empty() && ne.tail.is_empty()
                                    && oe.base.disjoint(&ne.base) => {
                                    // The ordinary keyed diff emits only New specs.
                                    // Move the decoded rows straight into those specs.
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
                let mut old_pos: std::collections::HashMap<(u8, &str), usize> = std::collections::HashMap::with_capacity(a.len());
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
                    if !diff_plain(&a[i], &b[j], at, ops, fuel) { return false }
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
pub fn diff(old: &Value, new: &Value) -> Option<Vec<Op>> {
    diff_skip_shown(old, new, &[])
}

/// Like `diff`, but skips recursing into top-level `shown.<key>` subtrees listed in `skip_shown`
/// when the caller has proven (via immutable cache generation IDs) that those subtrees are identical.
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
    #[test] fn view_delta_same_is_empty() { let v = json!({"a":[{"id":"x","n":1}]}); assert_eq!(diff(&v, &v), Some(vec![])); }
    #[test] fn keyed_rows_move_and_only_the_changed_one_is_sent() {
        let old = json!({"projects":[{"id":"a","n":1},{"id":"b","n":2},{"id":"c","n":3}]});
        let new = json!({"projects":[{"id":"c","n":3},{"id":"a","n":9},{"id":"d","n":4}]});
        let ops = diff(&old, &new).unwrap();
        assert_eq!(ops[0], Op::Rebuild(vec![Step::Key("projects".into())], vec![Spec::Old(2), Spec::Old(0), Spec::New(json!({"id":"d","n":4}))]));
        assert_eq!(apply(&ops, &old), new);
        assert!(serde_json::to_string(&ops_json(&ops, "")).unwrap().len() < serde_json::to_string(&new).unwrap().len() + 40);
    }
    #[test] fn unkeyed_arrays_keep_prefix_and_suffix() {
        // same length and no identities: the identity lists are equal, so walk diffs pairwise
        assert_eq!(diff(&json!([1, 2, 3]), &json!([1, 9, 3])).unwrap(), vec![Op::Set(vec![Step::At(1)], json!(9))]);
        // a different length: common prefix and suffix kept, the middle new
        let old = json!([1, 2, 3, 4, 5]); let new = json!([1, 2, 9, 9, 9, 5]);
        assert_eq!(diff(&old, &new).unwrap(), vec![Op::Rebuild(vec![], vec![Spec::Old(0), Spec::Old(1), Spec::New(json!(9)), Spec::New(json!(9)), Spec::New(json!(9)), Spec::Old(4)])]);
    }
    #[test] fn objects_with_other_keys_are_set_whole_and_the_draft_goes_by_reference() {
        let old = json!({"s":{"a":1}}); let new = json!({"s":{"b":2}});
        assert_eq!(diff(&old, &new).unwrap(), vec![Op::Set(vec![Step::Key("s".into())], json!({"b":2}))]);
        let ops = diff(&json!({"d":""}), &json!({"d":"typed text"})).unwrap();
        assert_eq!(ops_json(&ops, "typed text"), json!([["t", ["d"]]])); assert_eq!(ops_json(&ops, ""), json!([["s", ["d"], "typed text"]]));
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
    #[test] fn diff_with_snaps_defers_picker_agents_with_exact_parity() {
        let pa1 = json!({"claude":{"models":["m1","m2"],"ok":true}});
        let pa2 = json!({"claude":{"models":["m1","m2","m3"],"ok":true}});
        let old_full = json!({"shown":{"thread":{"title":"T","pickerAgents":pa1.clone()}}});
        let new_full_same = json!({"shown":{"thread":{"title":"T2","pickerAgents":pa1.clone()}}});
        let new_full_diff = json!({"shown":{"thread":{"title":"T2","pickerAgents":pa2.clone()}}});
        let old_def = json!({"shown":{"thread":{"title":"T","pickerAgents":null}}});
        let new_def = json!({"shown":{"thread":{"title":"T2","pickerAgents":null}}});

        // Same picker_agents ID: O(1) skip matches full diff
        let ctx_same = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: Some((7, &pa1)), new_picker_agents: Some((7, &pa1)),
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_same = diff_with_snaps(&old_def, &new_def, &ctx_same).unwrap();
        assert_eq!(ops_same, diff(&old_full, &new_full_same).unwrap());
        assert_eq!(apply(&ops_same, &old_full), new_full_same);

        // Changed picker_agents ID: resolves and diffs identically to full diff
        let ctx_diff = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: Some((7, &pa1)), new_picker_agents: Some((8, &pa2)),
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_diff = diff_with_snaps(&old_def, &new_def, &ctx_diff).unwrap();
        assert_eq!(ops_diff, diff(&old_full, &new_full_diff).unwrap());
        assert_eq!(apply(&ops_diff, &old_full), new_full_diff);

        // Null -> Object (switching from recent to thread): hydrates pickerAgents in Set op
        let recent = json!({"shown":{"thread":null}});
        let ctx_open = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: Some((8, &pa2)),
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_open = diff_with_snaps(&recent, &new_def, &ctx_open).unwrap();
        assert_eq!(ops_open, diff(&recent, &new_full_diff).unwrap());
        assert_eq!(apply(&ops_open, &recent), new_full_diff);

        // Thread object key-set change: hydrates pickerAgents in whole-thread Set op
        let new_extra_def = json!({"shown":{"thread":{"title":"T2","pickerAgents":null,"extra":true}}});
        let new_extra_full = json!({"shown":{"thread":{"title":"T2","pickerAgents":pa2.clone(),"extra":true}}});
        let ops_extra = diff_with_snaps(&old_def, &new_extra_def, &ctx_diff).unwrap();
        assert_eq!(ops_extra, diff(&old_full, &new_extra_full).unwrap());
        assert_eq!(apply(&ops_extra, &old_full), new_extra_full);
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
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: Some(&de1), new_thread_entries: Some(&de1),
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_same = diff_with_snaps(&old_def, &new_def, &ctx_same).unwrap();
        assert_eq!(ops_same, diff(&old_full, &new_full_same).unwrap());
        assert_eq!(apply(&ops_same, &old_full), new_full_same);

        // Changed entries_id: resolves from Arc and diffs identically to full diff
        let ctx_diff = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: Some(&de1), new_thread_entries: Some(&de2),
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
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
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: Some(&de_s1), new_thread_entries: Some(&de_s2),
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_s = diff_with_snaps(&old_def, &new_def, &ctx_s).unwrap();
        assert_eq!(ops_s, diff(&s1_full, &s2_full).unwrap());
        assert_eq!(apply(&ops_s, &s1_full), s2_full);

        // Deferred -> inline: resolves old from Arc and diffs against inline new
        let new_inline = json!({"shown":{"thread":{"title":"T2","entries":e2.clone()}}});
        let ctx_stream = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: Some(&de1), new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_stream = diff_with_snaps(&old_def, &new_inline, &ctx_stream).unwrap();
        assert_eq!(ops_stream, diff(&old_full, &new_full_diff).unwrap());
        assert_eq!(apply(&ops_stream, &old_full), new_full_diff);

        // Null -> Object (opening thread from recent): hydrates entries in Set op
        let recent = json!({"shown":{"thread":null}});
        let ctx_open = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: Some(&de2),
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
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

    #[test] fn diff_with_snaps_defers_viewer_mech_with_exact_parity() {
        let m1 = json!({
            "rel": "mech/robot.sc",
            "name": "robot",
            "parts": [
                {"value": "mech/robot.sc", "label": "robot", "on": true},
                {"value": "mech/arm.sc", "label": "arm", "on": false}
            ],
            "groups": [{"label": "Assemblies", "count": 1}]
        });
        let m2 = json!({
            "rel": "mech/arm.sc",
            "name": "arm",
            "parts": [
                {"value": "mech/robot.sc", "label": "robot", "on": false},
                {"value": "mech/arm.sc", "label": "arm", "on": true}
            ],
            "groups": [{"label": "Assemblies", "count": 1}]
        });
        let vm1 = crate::presenter::DeferredViewerMech {
            id: 101,
            value: std::sync::Arc::new(m1.clone()),
            tile_ids: vec!["t1".into()],
        };
        let vm2 = crate::presenter::DeferredViewerMech {
            id: 102,
            value: std::sync::Arc::new(m2.clone()),
            tile_ids: vec!["t1".into()],
        };

        let make_body = |title: &str, open: &str, mech_v: Value, tile_mech_v: Value| {
            json!({
                "shown": {
                    "thread": {
                        "title": title,
                        "viewer": {
                            "open": open,
                            "mech": mech_v,
                            "tiles": {
                                "t1": {"id": "t1", "kind": "mech", "mech": tile_mech_v},
                                "t2": {"id": "t2", "kind": "mech", "mech": {"rel": "mech/other.sc", "name": "other"}}
                            }
                        }
                    }
                }
            })
        };

        let old_full = make_body("T", "mech", m1.clone(), m1.clone());
        let new_full_same = make_body("T2", "mech", m1.clone(), m1.clone());
        let new_full_diff = make_body("T2", "mech", m2.clone(), m2.clone());
        let old_def = make_body("T", "mech", Value::Null, Value::Null);
        let new_def = make_body("T2", "mech", Value::Null, Value::Null);

        // 1. Same viewer_mech ID: O(1) skip for both viewer.mech and viewer.tiles.t1.mech
        let ctx_same = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: Some(&vm1), new_viewer_mech: Some(&vm1),
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_same = diff_with_snaps(&old_def, &new_def, &ctx_same).unwrap();
        assert_eq!(ops_same, diff(&old_full, &new_full_same).unwrap());
        assert_eq!(apply(&ops_same, &old_full), new_full_same);

        // 2. Changed viewer_mech ID: resolves from Arc and diffs identically to full diff
        let ctx_diff = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: Some(&vm1), new_viewer_mech: Some(&vm2),
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_diff = diff_with_snaps(&old_def, &new_def, &ctx_diff).unwrap();
        assert_eq!(ops_diff, diff(&old_full, &new_full_diff).unwrap());
        assert_eq!(apply(&ops_diff, &old_full), new_full_diff);

        // 3. Deferred -> inline (e.g. switching away from Mech): resolves old from Arc
        let board_full = json!({"shown":{"thread":{"title":"T2","viewer":{"open":"board","tiles":{"t1":{"id":"t1","kind":"board"}}}}}});
        let ctx_leave = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: Some(&vm1), new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_leave = diff_with_snaps(&old_def, &board_full, &ctx_leave).unwrap();
        assert_eq!(ops_leave, diff(&old_full, &board_full).unwrap());
        assert_eq!(apply(&ops_leave, &old_full), board_full);

        // 4. Inline -> deferred (e.g. opening Mech from Board): hydrates viewer.mech & tiles.t1.mech
        let ctx_enter = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: Some(&vm2),
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_enter = diff_with_snaps(&board_full, &new_def, &ctx_enter).unwrap();
        assert_eq!(ops_enter, diff(&board_full, &new_full_diff).unwrap());
        assert_eq!(apply(&ops_enter, &board_full), new_full_diff);

        // 5. Null -> Object (opening thread from recent): hydrates whole thread including viewer.mech & tiles.t1.mech
        let recent = json!({"shown":{"thread":null}});
        let ops_open = diff_with_snaps(&recent, &new_def, &ctx_enter).unwrap();
        assert_eq!(ops_open, diff(&recent, &new_full_diff).unwrap());
        assert_eq!(apply(&ops_open, &recent), new_full_diff);
    }

    #[test]
    fn diff_with_snaps_core_fields_o1_skip_parity_and_bench() {
        use crate::present::screen::{CoreFields, SnapFields, CORE_SHOWN_KEYS};
        use std::sync::Arc;

        // Build a realistic large CoreFields payload (~80 projects + 200 thread rows across sections/active/legacy).
        let big_rows: Vec<Value> = (0..120).map(|i| json!({
            "id": format!("h|t{i}"), "title": format!("Thread item {i}"), "word": "done",
            "say": "Done", "status": "finished", "state": "idle", "ago": "2h", "activity": 1700000000 + i,
            "project": format!("Project {}", i % 20), "projectKey": format!("local:/work/p{}", i % 20),
            "detail": "Completed cleanly with tests green", "menu": [{"id":"pin","label":"Pin","action":"row-pin","value":format!("h|t{i}")}]
        })).collect();
        let mut core_map = serde_json::Map::new();
        core_map.insert("bots".into(), json!([{"id":"b0","name":"Bub","status":"idle"}]));
        core_map.insert("machines".into(), json!([{"name":"laptop","here":true}]));
        core_map.insert("sections".into(), json!([{"id":"recent","kind":"threads","title":"Recent","count":big_rows.len(),"rows":big_rows}]));
        core_map.insert("sideTabs".into(), json!([{"id":"crew"},{"id":"focus"},{"id":"projects"}]));
        core_map.insert("active".into(), json!(big_rows));
        core_map.insert("activeSettled".into(), json!([]));
        core_map.insert("legacy".into(), json!({"projects": big_rows}));
        core_map.insert("conversationHistory".into(), json!([]));
        core_map.insert("olderProjects".into(), json!({"count": 50}));
        let core = Arc::new(CoreFields { id: 42, fields: core_map.clone().into(), first_bot_name: Some("Bub".into()) });

        let mut old_fields = serde_json::Map::new();
        old_fields.insert("projects".into(), json!([{"id":"p0","open":false}]));
        let mut new_fields = serde_json::Map::new();
        new_fields.insert("projects".into(), json!([{"id":"p0","open":true}]));

        // Distinct SnapFields.id (SidebarSnapCache MISS) sharing the exact same Arc<CoreFields> (Tier 2.5 HIT).
        let old_snap = SnapFields { charge: Default::default(), id: 101, inv_id: 7, fields: old_fields.clone().into(), core: Some(Arc::clone(&core)), inv: None, first_bot_name: Some("Bub".into()) };
        let new_snap = SnapFields { charge: Default::default(), id: 102, inv_id: 7, fields: new_fields.clone().into(), core: Some(Arc::clone(&core)), inv: None, first_bot_name: Some("Bub".into()) };

        let make_shown = |projects: Value, thread_title: &str, inline_core: Option<&serde_json::Map<String, Value>>, bots_override: Option<Value>| -> Value {
            let mut sm = serde_json::Map::new();
            for &k in CORE_SHOWN_KEYS {
                let v = if k == "bots" {
                    bots_override.clone().unwrap_or_else(|| inline_core.and_then(|c| c.get(k).cloned()).unwrap_or(Value::Null))
                } else {
                    inline_core.and_then(|c| c.get(k).cloned()).unwrap_or(Value::Null)
                };
                sm.insert(k.into(), v);
            }
            sm.insert("projects".into(), projects);
            sm.insert("thread".into(), json!({"id": "t0", "title": thread_title}));
            json!({"shown": Value::Object(sm)})
        };

        let old_full = make_shown(old_fields["projects"].clone(), "Old title", Some(&core_map), None);
        let new_full = make_shown(new_fields["projects"].clone(), "New title", Some(&core_map), None);
        let old_def = make_shown(Value::Null, "Old title", None, None);
        let new_def = make_shown(Value::Null, "New title", None, None);

        // 1. Parity: same CoreFields (different SnapFields.id) -> exact same ops as full diff
        let ctx_core = SnapDiffCtx {
            old_snap: Some(&old_snap), new_snap: Some(&new_snap),
            old_bots_in_body: false, new_bots_in_body: false, skip_inv: true,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops_fast = diff_with_snaps(&old_def, &new_def, &ctx_core).unwrap();
        let ops_full = diff(&old_full, &new_full).unwrap();
        assert_eq!(ops_fast, ops_full, "CoreFields O(1) skip must match full diff byte-for-byte");
        assert_eq!(apply(&ops_fast, &old_full), new_full);

        // 2. Edge case: new_bots_in_body = true must NOT skip "bots" even when same_core is true
        let custom_bots = json!([{"id":"b0","name":"Bub","status":"running"}]);
        let new_full_bots = make_shown(new_fields["projects"].clone(), "New title", Some(&core_map), Some(custom_bots.clone()));
        let new_def_bots = make_shown(Value::Null, "New title", None, Some(custom_bots));
        let ctx_bots = SnapDiffCtx { new_bots_in_body: true, ..ctx_core };
        let ops_bots = diff_with_snaps(&old_def, &new_def_bots, &ctx_bots).unwrap();
        assert_eq!(ops_bots, diff(&old_full, &new_full_bots).unwrap());
        assert_eq!(apply(&ops_bots, &old_full), new_full_bots);

        // 3. Edge case: new_snap.fields overriding a CORE_SHOWN_KEYS key ("sections") must NOT skip it
        let mut new_fields_ov = new_fields.clone();
        new_fields_ov.insert("sections".into(), json!([{"id":"recent","kind":"threads","title":"Recent","count":0,"rows":[]}]));
        let new_snap_ov = SnapFields { charge: Default::default(), id: 103, inv_id: 7, fields: new_fields_ov.clone().into(), core: Some(Arc::clone(&core)), inv: None, first_bot_name: Some("Bub".into()) };
        let mut new_full_ov = new_full.clone();
        new_full_ov["shown"]["sections"] = new_fields_ov["sections"].clone();
        let ctx_ov = SnapDiffCtx { new_snap: Some(&new_snap_ov), ..ctx_core };
        let ops_ov = diff_with_snaps(&old_def, &new_def, &ctx_ov).unwrap();
        assert_eq!(ops_ov, diff(&old_full, &new_full_ov).unwrap());
        assert_eq!(apply(&ops_ov, &old_full), new_full_ov);

        // 4. Benchmark: full diff vs CoreFields O(1) skip
        let iters = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = diff(&old_full, &new_full).unwrap();
        }
        let full_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = diff_with_snaps(&old_def, &new_def, &ctx_core).unwrap();
        }
        let fast_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "PERF_DELTA_CORE_SKIP (120 rows x 3 core keys): full_diff={full_ms:.4}ms | core_o1_skip={fast_ms:.4}ms ({:.1}x)",
            full_ms / fast_ms.max(0.0001)
        );
    }

    #[test]
    fn diff_with_snaps_defers_project_page_with_exact_parity() {
        let pp1 = json!({
            "key": "p1",
            "project": {"id": "h|p1", "title": "Board A", "usage": {"cost": 1.25}},
            "sections": [
                {"id": "running", "title": "Running", "rows": []},
                {"id": "done", "title": "Done (2)", "count": 2, "rows": [{"id": "h|t1"}, {"id": "h|t2"}]}
            ],
            "moveTo": [{"value": "g1", "label": "Hardware"}],
            "hostQuiet": true,
            "rail": [{"id": "board", "state": "off"}],
            "host": "t1"
        });
        let mut pp2 = pp1.clone();
        pp2["project"]["usage"]["cost"] = json!(2.50);
        pp2["hostQuiet"] = json!(false);

        let full1 = json!({"shown": {"sections": [], "projectPage": pp1, "theme": "dark"}});
        let full2 = json!({"shown": {"sections": [], "projectPage": pp2, "theme": "dark"}});
        let full_closed = json!({"shown": {"sections": [], "theme": "dark"}});

        let def1 = json!({"shown": {"sections": [], "projectPage": null, "theme": "dark"}});
        let def2 = json!({"shown": {"sections": [], "projectPage": null, "theme": "dark"}});
        let def_closed = json!({"shown": {"sections": [], "theme": "dark"}});

        let base_ctx = SnapDiffCtx {
            old_snap: None, new_snap: None, old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };

        // 1. Same ppage_id -> O(1) skip, 0 ops
        let ctx_same = SnapDiffCtx { old_project_page: Some((41, &pp1)), new_project_page: Some((41, &pp1)), ..base_ctx };
        let ops_same = diff_with_snaps(&def1, &def1, &ctx_same).unwrap();
        assert_eq!(ops_same, diff(&full1, &full1).unwrap());
        assert!(ops_same.is_empty());

        // 2. Different ppage_id -> exact field-level diff parity
        let ctx_diff = SnapDiffCtx { old_project_page: Some((41, &pp1)), new_project_page: Some((42, &pp2)), ..base_ctx };
        let ops_diff = diff_with_snaps(&def1, &def2, &ctx_diff).unwrap();
        assert_eq!(ops_diff, diff(&full1, &full2).unwrap());
        assert_eq!(apply(&ops_diff, &full1), full2);

        // 3. Opening projectPage (key set changes -> hydrate_new_at)
        let ctx_open = SnapDiffCtx { old_project_page: None, new_project_page: Some((42, &pp2)), ..base_ctx };
        let ops_open = diff_with_snaps(&def_closed, &def2, &ctx_open).unwrap();
        assert_eq!(ops_open, diff(&full_closed, &full2).unwrap());
        assert_eq!(apply(&ops_open, &full_closed), full2);

        // 4. Closing projectPage (Some -> None)
        let ctx_close = SnapDiffCtx { old_project_page: Some((41, &pp1)), new_project_page: None, ..base_ctx };
        let ops_close = diff_with_snaps(&def1, &def_closed, &ctx_close).unwrap();
        assert_eq!(ops_close, diff(&full1, &full_closed).unwrap());
        assert_eq!(apply(&ops_close, &full1), full_closed);
    }

    #[test]
    fn diff_with_snaps_skips_shared_rooms_arc_and_elided_settings_pages_with_exact_parity() {
        use std::sync::Arc;
        use crate::present::screen::{InvValues, SnapFields};

        let rooms_arc = Arc::new(json!([
            {"id": "h|r1", "name": "general", "members": ["a"], "sel": false},
            {"id": "h|r2", "name": "design", "members": ["b"], "sel": false}
        ]));
        let inv1 = Arc::new(InvValues {
            rooms: Arc::clone(&rooms_arc),
            groups_to: Arc::new(json!([])),
            jump: json!([{"id": "p1", "label": "Proj 1"}]).into(),
        });
        let inv2 = Arc::new(InvValues {
            rooms: Arc::clone(&rooms_arc), // same Arc<Value> across sidebar_rev miss!
            groups_to: Arc::new(json!([])),
            jump: json!([{"id": "p1", "label": "Proj 1"}, {"id": "p2", "label": "Proj 2"}]).into(),
        });
        let snap1 = SnapFields { charge: Default::default(), id: 1, inv_id: 10, fields: serde_json::Map::new().into(), core: None, inv: Some(inv1), first_bot_name: None };
        let snap2 = SnapFields { charge: Default::default(), id: 2, inv_id: 11, fields: serde_json::Map::new().into(), core: None, inv: Some(inv2), first_bot_name: None };

        let pages = crate::present::screen::palette_pages_ref().clone();
        let full1 = json!({"shown": {"rooms": (*rooms_arc).clone(), "groupsTo": [], "jump": [{"id": "p1", "label": "Proj 1"}], "settingsPages": pages}});
        let full2 = json!({"shown": {"rooms": (*rooms_arc).clone(), "groupsTo": [], "jump": [{"id": "p1", "label": "Proj 1"}, {"id": "p2", "label": "Proj 2"}], "settingsPages": pages}});

        let def1 = json!({"shown": {"rooms": null, "groupsTo": null, "jump": null, "settingsPages": null}});
        let def2 = json!({"shown": {"rooms": null, "groupsTo": null, "jump": null, "settingsPages": null}});

        let ctx = SnapDiffCtx {
            old_snap: Some(&snap1), new_snap: Some(&snap2),
            old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: None, new_thread_entries: None,
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let ops = diff_with_snaps(&def1, &def2, &ctx).unwrap();
        assert_eq!(ops, diff(&full1, &full2).unwrap());
        assert_eq!(apply(&ops, &full1), full2);
        // Transition from elided settingsPages (snap1) to inline settingsPages (no snap)
        let ctx_to_inline = SnapDiffCtx { old_snap: Some(&snap1), new_snap: None, ..ctx };
        let ops2 = diff_with_snaps(&def1, &full2, &ctx_to_inline).unwrap();
        assert_eq!(ops2, diff(&full1, &full2).unwrap());
        assert_eq!(apply(&ops2, &full1), full2);
    }

    #[test]
    fn only_disjoint_keyed_timelines_skip_old_expansion() {
        let pack = |ids: &[&str]| crate::retained::Packed::timeline(ids.iter()
            .map(|id| serde_json::json!({"id": id, "text": "x".repeat(1500)})).collect());
        let a = pack(&["a", "b"]);
        assert!(a.disjoint(&pack(&["c", "d"])));
        assert!(!a.disjoint(&pack(&["b", "c"])));
        assert!(!a.disjoint(&pack(&["c", "c"])));
        assert!(!a.disjoint(&pack(&[""])));
    }

    #[test]
    fn deferred_entries_zero_clone_matches_materialized_diff() {
        use crate::presenter::DeferredEntries;
        use std::sync::Arc;

        let make_row = |id: &str, text: &str| json!({"id": id, "kind": "assistant", "text": text, "blocks": [{"tag": "p", "kids": [{"text": text}]}]});
        let make_de = |base_id: u64, rows: Vec<Value>, tail: Vec<Value>| DeferredEntries {
            base_id,
            base: Arc::new(crate::retained::Packed::timeline(rows)),
            tail: tail.into_iter().map(Arc::new).collect(),
        };
        let check_parity = |label: &str, old_de: Option<&DeferredEntries>, new_de: Option<&DeferredEntries>, old_inline: Value, new_inline: Value| {
            let old_full = json!({"shown": {"thread": {"title": "T", "entries": old_de.map_or_else(|| old_inline.clone(), |e| e.materialize())}}});
            let new_full = json!({"shown": {"thread": {"title": "T", "entries": new_de.map_or_else(|| new_inline.clone(), |e| e.materialize())}}});
            let old_def = json!({"shown": {"thread": {"title": "T", "entries": if old_de.is_some() { Value::Null } else { old_inline }}}});
            let new_def = json!({"shown": {"thread": {"title": "T", "entries": if new_de.is_some() { Value::Null } else { new_inline }}}});
            let ctx = SnapDiffCtx {
                old_snap: None, new_snap: None,
                old_bots_in_body: false, new_bots_in_body: false, skip_inv: false,
                old_picker_agents: None, new_picker_agents: None,
                old_thread_entries: old_de, new_thread_entries: new_de,
                old_viewer_mech: None, new_viewer_mech: None,
                old_project_page: None, new_project_page: None,
                old_window: None, new_window: None,
            };
            let ops_def = diff_with_snaps(&old_def, &new_def, &ctx).unwrap();
            let ops_full = diff(&old_full, &new_full).unwrap();
            assert_eq!(ops_def, ops_full, "{label}: zero-clone ops must match materialized diff");
            assert_eq!(apply(&ops_def, &old_full), new_full, "{label}: applying ops must produce new_full");
        };

        let base1: Vec<Value> = (0..12).map(|i| make_row(&format!("m{i}"), &format!("body {i} {}", "x".repeat(120)))).collect();
        let mut base2 = base1.clone();
        base2[11] = make_row("m11", &"updated body 11 ".repeat(10));
        let mut base3 = base1.clone();
        base3.push(make_row("m12", &"appended message ".repeat(10)));
        let mut base_reordered = base1.clone();
        base_reordered.swap(2, 9);
        base_reordered.remove(5);
        base_reordered.push(make_row("m99", "new tail"));

        let working = make_row("@working:t1", "Working");
        let stream1 = make_row("@live:1", "streaming chunk 1");
        let stream2 = make_row("@live:1", "streaming chunk 2");

        // 1. Different base_id, same length + in-place edit, with running tail
        let de1 = make_de(1, base1.clone(), vec![working.clone()]);
        let de2 = make_de(2, base2.clone(), vec![working.clone()]);
        check_parity("diff-base-same-len-tail", Some(&de1), Some(&de2), Value::Null, Value::Null);

        // 2. Different base_id, appended message + running tail
        let de3 = make_de(3, base3.clone(), vec![working.clone()]);
        check_parity("diff-base-append-tail", Some(&de1), Some(&de3), Value::Null, Value::Null);

        // 3. Different base_id, reordered + removed + inserted + running tail
        let de_reord = make_de(4, base_reordered, vec![stream2.clone(), working.clone()]);
        check_parity("diff-base-reordered-tail", Some(&de1), Some(&de_reord), Value::Null, Value::Null);

        // 4. Same base_id, tail streaming edit + duplicate-id tail forcing virtual fallback
        let de_s1 = make_de(1, base1.clone(), vec![stream1.clone(), working.clone()]);
        let de_s2 = make_de(1, base1.clone(), vec![stream2.clone(), working.clone()]);
        check_parity("same-base-stream-tail", Some(&de_s1), Some(&de_s2), Value::Null, Value::Null);
        let de_dup = make_de(1, base1.clone(), vec![make_row("m0", "dup"), working.clone()]);
        check_parity("same-base-dup-tail-fallback", Some(&de_s1), Some(&de_dup), Value::Null, Value::Null);

        // 5. Unkeyed entries (prefix/suffix fallback)
        let unkeyed1: Vec<Value> = (0..6).map(|i| json!({"text": format!("plain {i} {}", "z".repeat(200))})).collect();
        let mut unkeyed2 = unkeyed1.clone();
        unkeyed2[3] = json!({"text": "changed middle"});
        let de_u1 = make_de(10, unkeyed1, vec![json!({"text": "tail"})]);
        let de_u2 = make_de(11, unkeyed2, vec![json!({"text": "tail"})]);
        check_parity("unkeyed-prefix-suffix", Some(&de_u1), Some(&de_u2), Value::Null, Value::Null);

        // 6. One side deferred, other side inline (array or non-array)
        check_parity("deferred-to-inline-array", Some(&de1), None, Value::Null, Value::Array(base3.clone()));
        check_parity("inline-array-to-deferred", None, Some(&de3), Value::Array(base1.clone()), Value::Null);
        check_parity("inline-null-to-deferred", None, Some(&de3), Value::Null, Value::Null);

        // 7. HOT_PACKED borrow check: base_hot() returns Shared after first decode
        assert!(matches!(de1.base_hot(), crate::retained::PackedRef::Shared(_)));
        assert!(matches!(de1.base_hot(), crate::retained::PackedRef::Shared(_)));

        // 8. Fuel exhaustion parity between diff_virtual_arrays and diff_plain
        let a_mat = de1.materialize();
        let b_mat = de_reord.materialize();
        for start_fuel in [0usize, 1, 2, 5, 15, 40] {
            let mut ops_p = Vec::new();
            let mut at_p = Vec::new();
            let mut fuel_p = start_fuel;
            let ok_p = diff_plain(&a_mat, &b_mat, &mut at_p, &mut ops_p, &mut fuel_p);

            let mut ops_v = Vec::new();
            let mut at_v = Vec::new();
            let mut fuel_v = start_fuel;
            let ob = de1.base_hot();
            let nb = de_reord.base_hot();
            let ok_v = diff_virtual_arrays(
                VirtualArray { base: ob.as_array().unwrap(), tail: &de1.tail },
                VirtualArray { base: nb.as_array().unwrap(), tail: &de_reord.tail },
                &mut at_v,
                &mut ops_v,
                &mut fuel_v,
            );
            assert_eq!(ok_v, ok_p, "fuel={start_fuel}: completion must match");
            assert_eq!(fuel_v, fuel_p, "fuel={start_fuel}: remaining fuel must match");
            if ok_p {
                assert_eq!(ops_v, ops_p, "fuel={start_fuel}: ops must match");
            }
        }
    }

    #[test]
    fn value_eq_ordered_respects_key_order_and_sidebar_miss_diff_bench() {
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

        let old_inv = Arc::new(InvValues { rooms: Arc::clone(&rooms_arc), groups_to: Arc::clone(&groups_arc), jump: Packed::from_hot(old_j.clone()) });
        let new_inv = Arc::new(InvValues { rooms: Arc::clone(&rooms_arc), groups_to: Arc::clone(&groups_arc), jump: Packed::from_hot(new_j.clone()) });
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

        let iters = 20;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = std::hint::black_box(diff_with_snaps(&old_body, &new_body, &ctx).unwrap());
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!("VIEW_DELTA_BENCH (106 projects + 1000 jump, sidebar miss): {ms:.3}ms/diff");
    }
}
