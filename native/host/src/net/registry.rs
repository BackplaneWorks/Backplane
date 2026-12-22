//! The project registry (docs/ALWAYS-ON.md section 5, D7): the uberbot's home keeps every machine's projects and threads, so a machine that is
//! off still shows them and the uberbot still knows where a project lives.
//!
//! Each hub, every minute (`tick`, from `mirror::watch_origins`, which also runs when a link comes up), works out its own rows (`rows_of`:
//! project key, name, origin, id, folder; each thread's id, title, status word, activity) and sends them to the home when they changed or ten
//! minutes went by (`registry.put` over the signed far link; the home is `home.at`'s link when another machine holds
//! it, else this hub keeps the registry itself). It reads the merged list back (`registry.get`) into `cached`, which `present::merged` folds in.
//!
//! On the home a machine's rows are one SettingSet `registry.m.<machine>` (JSON), listed in `registry.index`: events in the home's log, so the
//! registry moves with `home.move`. Nothing is rewritten: keys are computed from each machine's origin when it sends its rows.
use crate::hub::Hub;
use crate::present::merged::{RegMachine, RegProject, RegThread};
use crate::state::{State, Turn};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, Mutex, OnceLock, RwLock}};

fn slot() -> &'static RwLock<Arc<Vec<RegProject>>> { static S: OnceLock<RwLock<Arc<Vec<RegProject>>>> = OnceLock::new(); S.get_or_init(Default::default) }
static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Monotonic generation bumped whenever the cached registry changes.
pub fn generation() -> u64 { GEN.load(std::sync::atomic::Ordering::Relaxed) }
/// The merged registry as the home last sent it (empty before the first sync).
pub fn cached() -> Vec<RegProject> { (**slot().read().unwrap()).clone() }
/// Shared `Arc` to the cached registry (avoids cloning the `Vec<RegProject>` on every view update).
pub fn cached_arc() -> Arc<Vec<RegProject>> { slot().read().unwrap().clone() }
/// Replace the cached copy (after a sync with the home). Returns `true` only when the
/// merged registry actually changed, preserving the `Arc` identity (and downstream `JoinKey` /
/// `WorldKey` / `SidebarSnapCache` hits) on unchanged periodic syncs.
pub fn set_cached(v: Vec<RegProject>) -> bool {
    {
        let cur = slot().read().unwrap();
        if **cur == v {
            return false;
        }
    }
    let mut g = slot().write().unwrap();
    if **g == v {
        return false;
    }
    *g = Arc::new(v);
    GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}

/// At most this many threads a machine sends (the newest, and every one that needs the person): a row of the sidebar, not an archive.
const MAX_THREADS: usize = 300;
/// A machine's rows are sent again after this long even when nothing changed (s): the home's `seen` says the machine was up.
const AGAIN: u64 = super::quiet::Poll::Registry.interval();

/// A thread's status word from a precomputed `needs` flag (no lookups).
#[inline]
fn status_word(t: &crate::state::Thread, needs: bool) -> &'static str {
    if needs { return "needs" }
    match t.turn {
        Turn::Running => "running",
        Turn::Failed => "failed",
        Turn::Interrupted => "interrupted",
        _ => if crate::shelf::shelf_of(t) == crate::shelf::Shelf::Settled { "done" } else { "idle" },
    }
}

/// A thread's status word, taking `&Thread` directly (no `st.threads.get` lookup).
#[inline]
pub fn status_of(st: &State, id: &str, t: &crate::state::Thread) -> &'static str {
    status_word(t, t.pending > 0 || st.pebble.has_open_ask(id))
}

/// A thread's status word, as the sidebar sections classify it (lane J's `present::sections::status`; this is its stand-in until that lands:
/// the same words). An open ask or a waiting permission is "needs".
pub fn status(st: &State, id: &str) -> &'static str {
    let Some(t) = st.threads.get(id) else { return "idle" };
    status_of(st, id, t)
}

/// This machine's rows: `{machine, seen, projects:[{key,name,origin,id,folder}], threads:[{key,id,title,status,activity,pinned}]}`. Pure.
/// `origin` and `rel` read a project's root: its origin, its folder in the repository (the key is `present::merged::local_keys`').
pub fn rows_of(st: &State, machine: &str, now: u64, origin: &dyn Fn(&str) -> String, rel: &dyn Fn(&str) -> String) -> Value {
    let mut ps: Vec<(&String, &crate::state::Project)> = st.projects.iter()
        .filter(|(id, p)| !p.removed && id.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id))
        .collect();
    ps.sort_by(|a, b| a.0.cmp(b.0));

    let mut proj_inputs: Vec<(String, u64, String, String, String)> = Vec::with_capacity(ps.len());
    let mut link_key = String::with_capacity(48);
    for (id, p) in &ps {
        let o = origin(&p.root);
        let r = rel(&p.root);
        link_key.clear();
        link_key.push_str("project.link.");
        link_key.push_str(id);
        let link = st.settings.get(link_key.as_str()).cloned().unwrap_or_default();
        proj_inputs.push(((*id).clone(), p.created, o, r, link));
    }
    let all = crate::present::merged::keys_of(&proj_inputs, "", machine);

    let mut projects = Vec::with_capacity(ps.len());
    let mut keys: crate::state::FastMap<&str, String> = crate::state::FastMap::with_capacity_and_hasher(ps.len(), Default::default());
    for ((id, p), (_, _, o, _, _)) in ps.into_iter().zip(proj_inputs.into_iter()) {
        let key = all[id.as_str()].clone();
        projects.push(json!({"key":key,"name":p.title,"origin":o,"id":id,"folder":p.root}));
        keys.insert(id.as_str(), key);
    }

    let has_open_asks = st.pebble.has_any_open_ask();
    let has_runs = !st.runs.is_empty();
    let mut ts: Vec<(bool, u64, &str, &crate::state::Thread)> = Vec::with_capacity(MAX_THREADS.min(st.threads.len()));
    if st.pebble.indexed_threads() == 0 && !st.threads.is_empty() {
        for (id, t) in &st.threads {
            if t.deleted { continue }
            let id_str = id.as_str();
            let needs = t.pending > 0 || (has_open_asks && st.pebble.has_open_ask(id_str));
            if t.archived && !needs { continue }
            if st.run_hidden_fast(id_str, has_runs) { continue }
            if !keys.contains_key(t.project.as_str()) { continue }
            ts.push((needs, t.activity.max(t.created), id_str, t));
        }
    } else {
        let mut needs_seen: crate::state::FastSet<&str> = Default::default();
        for id_str in st.pebble.open_ask_threads().chain(st.pebble.pending_threads()) {
            if !needs_seen.insert(id_str) { continue }
            let Some((k, t)) = st.threads.get_key_value(id_str) else { continue };
            if t.deleted { continue }
            if st.run_hidden_fast(id_str, has_runs) { continue }
            if !keys.contains_key(t.project.as_str()) { continue }
            if !(t.pending > 0 || (has_open_asks && st.pebble.has_open_ask(id_str))) { continue }
            ts.push((true, t.activity.max(t.created), k.as_str(), t));
        }
        if ts.len() < MAX_THREADS {
            let rem = MAX_THREADS - ts.len();
            let mut non_needs = 0usize;
            let mut cutoff_activity: Option<u64> = None;
            for slot in st.pebble.by_activity_slots() {
                if slot.archived { continue }
                if let Some(cut) = cutoff_activity {
                    if slot.order_at < cut { break }
                }
                if !keys.contains_key(slot.project.as_str()) { continue }
                let id_str = slot.id.as_str();
                if !needs_seen.is_empty() && needs_seen.contains(id_str) { continue }
                let Some((k, t)) = st.threads.get_key_value(id_str) else { continue };
                if t.deleted || t.archived { continue }
                if st.run_hidden_fast(id_str, has_runs) { continue }
                let act = t.activity.max(t.created);
                if let Some(cut) = cutoff_activity {
                    if act < cut { break }
                }
                ts.push((false, act, k.as_str(), t));
                non_needs += 1;
                if non_needs == rem {
                    cutoff_activity = Some(act);
                }
            }
        }
    }
    let cmp = |a: &(bool, u64, &str, &crate::state::Thread), b: &(bool, u64, &str, &crate::state::Thread)| {
        b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| a.2.cmp(b.2))
    };
    if ts.len() > MAX_THREADS {
        ts.select_nth_unstable_by(MAX_THREADS, cmp);
        ts.truncate(MAX_THREADS);
    }
    ts.sort_unstable_by(cmp);

    let threads: Vec<Value> = ts.into_iter().map(|(needs, activity, id, t)| {
        let title: String = t.title.chars().take(80).collect();
        json!({"key":keys[t.project.as_str()],"id":id,"title":title,"status":status_word(t, needs),"activity":activity,"pinned":t.pinned})
    }).collect();
    json!({"machine":machine,"seen":now,"projects":projects,"threads":threads})
}

/// The merged list from every machine's rows (the home's answer to `registry.get`): one `RegProject` per key, its machines and their threads.
/// A thread's id is `<machine>~<id>` (shown, never opened: a live machine's own come from its mirror). Pure.
pub fn merge(machines: &[Value]) -> Vec<RegProject> {
    let mut out: Vec<RegProject> = vec![]; let mut at: HashMap<String, usize> = HashMap::new();
    for m in machines {
        let name = m["machine"].as_str().unwrap_or(""); if name.is_empty() { continue }
        let seen = m["seen"].as_u64().unwrap_or(0);
        for p in m["projects"].as_array().into_iter().flatten() {
            let key = p["key"].as_str().unwrap_or("").to_string(); if key.is_empty() { continue }
            let i = *at.entry(key.clone()).or_insert_with(|| { out.push(RegProject { key: key.clone(), name: p["name"].as_str().unwrap_or("").into(), origin: p["origin"].as_str().unwrap_or("").into(), ..Default::default() }); out.len() - 1 });
            out[i].machines.push(RegMachine { machine: name.into(), id: p["id"].as_str().unwrap_or("").into(), folder: p["folder"].as_str().unwrap_or("").into(), seen });
        }
        for t in m["threads"].as_array().into_iter().flatten() {
            let tid = t["id"].as_str().unwrap_or("");
            if crate::state::is_mail_run_id(tid) { continue }
            let Some(&i) = at.get(t["key"].as_str().unwrap_or("")) else { continue };
            out[i].threads.push(RegThread { machine: name.into(), id: format!("{name}~{tid}"), title: t["title"].as_str().unwrap_or("").into(),
                status: t["status"].as_str().unwrap_or("idle").into(), activity: t["activity"].as_u64().unwrap_or(0), pinned: t["pinned"] == true });
        }
    }
    out
}

// ---- the home's store -----------------------------------------------------------------------------------------------------------------
fn key_of(machine: &str) -> String { format!("registry.m.{machine}") }
async fn index(hub: &Hub) -> Vec<String> { hub.setting("registry.index").await.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default() }
struct PutCacheEntry {
    digest: String,
    seen: u64,
    in_index: bool,
}
fn put_cache() -> &'static Mutex<HashMap<(std::path::PathBuf, String), PutCacheEntry>> {
    static P: OnceLock<Mutex<HashMap<(std::path::PathBuf, String), PutCacheEntry>>> = OnceLock::new();
    P.get_or_init(Default::default)
}
fn rows_digest(rows: &Value) -> String {
    let mut r = rows.clone();
    r["seen"] = json!(0);
    super::quiet::digest(&r)
}
/// Keep a machine's rows (on the home). Unchanged rows (but `seen`) are not written again unless ten minutes went by.
pub async fn put(hub: &Hub, rows: &Value) -> Result<(), String> {
    put_with_digest(hub, rows, None).await
}
async fn put_with_digest(hub: &Hub, rows: &Value, precomputed_digest: Option<&str>) -> Result<(), String> {
    // one at a time: two machines' rows arriving together must not each write an index without the other
    static ONE: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new(); let _one = ONE.get_or_init(Default::default).lock().await;
    let machine = rows["machine"].as_str().unwrap_or("").trim().to_string();
    if machine.is_empty() || machine.len() > 200 || machine.contains(['\n', '"']) { return Err("machine".into()) }
    let rows_seen = rows["seen"].as_u64().unwrap_or(0);
    let cache_key = (hub.cfg.home.clone(), machine.clone());
    let digest: std::borrow::Cow<'_, str> = match precomputed_digest {
        Some(d) => std::borrow::Cow::Borrowed(d),
        None => std::borrow::Cow::Owned(rows_digest(rows)),
    };
    let cached = put_cache().lock().unwrap().get(&cache_key).map(|e| (e.digest.clone(), e.seen, e.in_index));
    let in_index = if let Some((old_digest, old_seen, old_in_index)) = cached {
        if old_digest == digest.as_ref() && rows_seen < old_seen.saturating_add(AGAIN) {
            return Ok(());
        }
        old_in_index
    } else {
        let old: Option<Value> = hub.setting(&key_of(&machine)).await.and_then(|v| serde_json::from_str(&v).ok());
        let old_seen = old.as_ref().and_then(|o| o["seen"].as_u64()).unwrap_or(0);
        let same_content = old.as_ref().map_or(false, |o| o["projects"] == rows["projects"] && o["threads"] == rows["threads"]);
        if same_content && rows_seen < old_seen.saturating_add(AGAIN) {
            let ix = index(hub).await;
            put_cache().lock().unwrap().insert(cache_key, PutCacheEntry {
                digest: digest.into_owned(),
                seen: old_seen,
                in_index: ix.contains(&machine),
            });
            return Ok(());
        }
        false
    };
    let now = crate::hub::now_ms() / 1000;
    let mut ev = vec![json!({"$":"SettingSet","key":key_of(&machine),"value":rows.to_string(),"at":now})];
    if !in_index {
        let mut ix = index(hub).await;
        if !ix.contains(&machine) {
            ix.push(machine.clone());
            ev.push(json!({"$":"SettingSet","key":"registry.index","value":json!(ix).to_string(),"at":now}));
        }
    }
    hub.commit_many(&ev).await.map(|_| ()).map_err(|e| e.to_string())?;
    put_cache().lock().unwrap().insert(cache_key, PutCacheEntry {
        digest: digest.into_owned(),
        seen: rows_seen,
        in_index: true,
    });
    Ok(())
}
/// A machine that is no longer linked: the rows it sent are forgotten here, and the home (this hub, when it keeps the registry) drops its entry,
/// so it is never drawn as a machine that is off. A name a live link still has is kept (two links, one name: the other is still linked).
pub async fn forget(hub: &Arc<Hub>, machine: &str) {
    let machine = machine.trim();
    let live = crate::net::start::peering().map_or(false, |p| p.table.with(|t| t.live().iter().any(|r| r.name == machine)));
    if machine.is_empty() || live { return }
    if received().lock().unwrap().remove(machine).is_some() {
        RECEIVED_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    put_cache().lock().unwrap().remove(&(hub.cfg.home.clone(), machine.to_string()));
    let mut ix = index(hub).await;
    if ix.iter().any(|m| m == machine) {
        ix.retain(|m| m != machine);
        let now = crate::hub::now_ms() / 1000;
        let _ = hub.commit_many(&[json!({"$":"SettingSet","key":key_of(machine),"value":"","at":now}), json!({"$":"SettingSet","key":"registry.index","value":json!(ix).to_string(),"at":now})]).await;
    }
    set_cached(merge(&with_received(all(hub).await)));
}
/// Every machine's rows the home holds.
pub async fn all(hub: &Hub) -> Vec<Value> {
    let mut v = vec![];
    for m in index(hub).await { if let Some(r) = hub.setting(&key_of(&m)).await.and_then(|s| serde_json::from_str::<Value>(&s).ok()) { v.push(r) } }
    v
}
/// Rows a linked machine sent this hub (every hub sends its rows to each linked machine too, not only to the home): its origins and keys
/// reach this hub even when this hub cannot call it (one-direction pairing, a machine behind a tunnel). Kept in memory, by machine.
fn received() -> &'static Mutex<HashMap<String, Value>> { static R: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new(); R.get_or_init(Default::default) }
static RECEIVED_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct HomeGetMemo {
    link: String,
    machine: String,
    code: u16,
    body_len: usize,
    body_hash: u64,
    received_gen: u64,
    base_digest: String,
    had_self: bool,
}

fn home_get_memo() -> &'static Mutex<Option<HomeGetMemo>> {
    static M: OnceLock<Mutex<Option<HomeGetMemo>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

#[inline]
fn hash_body(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.as_bytes().hash(&mut h);
    h.finish()
}

/// Apply a `registry.get` response from `link` to `cached`, skipping `serde_json::from_str`,
/// `with_received`, `merge`, and `set_cached` when `(link, machine, code, body, received_gen, base_digest)`
/// are unchanged from the previous tick. Returns `true` when skipped via memoization.
fn apply_home_get(
    link: &str,
    machine: &str,
    code: u16,
    text: &str,
    base_rows: &Value,
    base_digest: &str,
    now: u64,
) -> bool {
    let body_len = text.len();
    let body_hash = hash_body(text);
    let rgen = RECEIVED_GEN.load(std::sync::atomic::Ordering::Relaxed);
    {
        let g = home_get_memo().lock().unwrap();
        if let Some(m) = g.as_ref() {
            if m.link == link
                && m.machine == machine
                && m.code == code
                && m.body_len == body_len
                && m.body_hash == body_hash
                && m.received_gen == rgen
                && m.base_digest == base_digest
                && (m.had_self || !received().lock().unwrap().contains_key(machine))
            {
                return true;
            }
        }
    }
    let mut v: Vec<Value> = if code == 200 {
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(|v| v["ok"] == true)
            .and_then(|v| v["machines"].as_array().cloned())
            .unwrap_or_default()
    } else {
        vec![]
    };
    let had_self = v.iter().any(|r| r["machine"].as_str() == Some(machine));
    if !had_self {
        let mut rows = base_rows.clone();
        rows["seen"] = json!(now);
        v.push(rows);
    }
    set_cached(merge(&with_received(v)));
    *home_get_memo().lock().unwrap() = Some(HomeGetMemo {
        link: link.to_string(),
        machine: machine.to_string(),
        code,
        body_len,
        body_hash,
        received_gen: rgen,
        base_digest: base_digest.to_string(),
        had_self,
    });
    false
}
/// Every machine's rows this hub knows: `base` (the home's list, or its own store), then what linked machines sent (newer `seen` wins).
fn with_received(mut base: Vec<Value>) -> Vec<Value> {
    for (m, r) in received().lock().unwrap().iter() {
        match base.iter_mut().find(|b| b["machine"].as_str() == Some(m.as_str())) {
            Some(b) => { if r["seen"].as_u64().unwrap_or(0) > b["seen"].as_u64().unwrap_or(0) { *b = r.clone() } }
            None => base.push(r.clone()),
        }
    }
    base
}
/// The far requests (net/rpc.rs; the owner's own machines only): `registry.put {rows}` and `registry.get`. `link` is the sender.
pub async fn serve(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Value {
    match m {
        // its rows say its projects' origins (the sidebar keys its copies at once); the home keeps them in its log, any other hub in memory
        "registry.put" => {
            let renewed;
            let mut verified_digest: Option<&str> = None;
            let rows=if let Some(hash)=p["digest"].as_str(){
                let Some(name)=p["machine"].as_str() else{return json!({"ok":false})};
                let Some(mut old)=received().lock().unwrap().get(name).cloned() else{return json!({"ok":false})};
                old["seen"]=json!(0);
                if super::quiet::digest(&old)!=hash || !p["seen"].is_u64(){return json!({"ok":false})}
                old["seen"]=p["seen"].clone();
                renewed=old;
                verified_digest = Some(hash);
                &renewed
            }else{&p["rows"]};
            let machine = rows["machine"].as_str().unwrap_or("").to_string();
            if machine.is_empty() { return json!({"ok":false,"error":"machine"}) }
            let orig_changed = hub.mirrors().origins_from_rows(link, rows);
            received().lock().unwrap().insert(machine, rows.clone());
            RECEIVED_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // (kept in the log only where the uberbot lives: it moves with home.move; elsewhere it is a copy, refreshed as it comes)
            let r = if !crate::net::homemove::uber(hub).await.is_empty() { put_with_digest(hub, rows, verified_digest).await } else { Ok(()) };
            let reg_changed = set_cached(merge(&with_received(all(hub).await)));
            if reg_changed { hub.mirrors().bump(); }
            if orig_changed || reg_changed { hub.mirrors().publish(hub).await; }
            match r { Ok(()) => json!({"ok":true}), Err(e) => json!({"ok":false,"error":e}) }
        }
        "registry.get" => json!({"ok":true,"machines":all(hub).await}),
        _ => json!({"ok":false,"error":"unknown"}),
    }
}

// ---- each hub ---------------------------------------------------------------------------------------------------------------------------

/// Where the registry is: the home's link when another machine holds it, else None (this hub holds it, or none is known: it keeps its own).
async fn home_link(hub: &Arc<Hub>) -> Option<String> {
    // `home.at` names the machine that holds the home (net/homemove.rs); "" or unset: this one, or none known (it keeps its own)
    let at: Value = hub.setting("home.at").await.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or(Value::Null);
    at["link"].as_str().filter(|l| !l.is_empty()).map(str::to_string)
}
/// What was last sent, where: (the home's link, "" this hub; the rows' digest; when).
fn last() -> &'static Mutex<HashMap<String, (String, u64)>> { static L: OnceLock<Mutex<HashMap<String, (String, u64)>>> = OnceLock::new(); L.get_or_init(Default::default) }
fn due(dest: &str, digest: &str, now: u64) -> bool { last().lock().unwrap().get(dest).map_or(true, |(d, at)| d != digest || now >= at + AGAIN) }
fn sent(dest: &str, digest: &str, now: u64) { last().lock().unwrap().insert(dest.to_string(), (digest.to_string(), now)); }
struct RowsCache {
    machine: String,
    state_id: u64,
    registry_rev: u64,
    roots_gen: u64,
    /// `rows_of` computed with `seen: 0`.
    base_rows: Arc<Value>,
    /// `super::quiet::digest(&base_rows)`.
    digest: Arc<String>,
    /// Last `(state_id, registry_settings_rev)` for which local `home.is_none()` synced `cached` via `all(hub)`.
    local_synced_settings_rev: Option<(u64, u64)>,
}

fn rows_cache() -> &'static Mutex<Option<RowsCache>> {
    static C: OnceLock<Mutex<Option<RowsCache>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

trait StateReader {
    fn read_state<R>(&self, f: impl FnOnce(&State) -> R) -> Option<R>;
}
impl StateReader for crate::statehost::Policies {
    fn read_state<R>(&self, f: impl FnOnce(&State) -> R) -> Option<R> { self.with_state(f) }
}

/// Resolve `(base_rows_with_seen_0, digest, registry_key, settings_key, local_synced_settings_rev)` using `cache`.
/// On cache hit: a single ~50ns `state.read` checking `(state_id, registry_rev)`.
/// On cache miss: collects active project roots under a tiny `state.read`, resolves `(origin, rel)` outside
/// `state.read` (warm: 2 RwLock reads; cold: `spawn_blocking`), then runs `rows_of` with pure in-memory lookups.
async fn cached_rows_with(
    cache: &Mutex<Option<RowsCache>>,
    reader: &impl StateReader,
    machine: &str,
) -> Option<(Arc<Value>, Arc<String>, (u64, u64), (u64, u64), Option<(u64, u64)>)> {
    let roots_gen = crate::mirror::roots_cache_gen();
    let cached = {
        let g = cache.lock().unwrap();
        g.as_ref()
            .filter(|c| c.machine == machine && c.roots_gen == roots_gen)
            .map(|c| ((c.state_id, c.registry_rev), Arc::clone(&c.base_rows), Arc::clone(&c.digest), c.local_synced_settings_rev))
    };
    let cached_key = cached.as_ref().map(|x| x.0);
    let (settings_key, miss_roots) = reader.read_state(|st| {
        let key = (st.state_id.0, st.registry_rev);
        let skey = (st.state_id.0, st.registry_settings_rev);
        if cached_key == Some(key) {
            return (skey, None);
        }
        let roots: Vec<String> = st.projects.iter()
            .filter(|(id, p)| !p.removed && id.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id) && !p.root.is_empty())
            .map(|(_, p)| p.root.clone())
            .collect();
        (skey, Some(roots))
    })?;
    let Some(roots) = miss_roots else {
        let (key, base_rows, digest, local_synced_settings_rev) = cached.unwrap();
        return Some((base_rows, digest, key, settings_key, local_synced_settings_rev));
    };

    let root_map = crate::mirror::origins_and_rels_of_roots_async(roots).await;
    let roots_gen_after = crate::mirror::roots_cache_gen();
    let (base_rows, final_key, final_settings_key, any_missing) = reader.read_state(|st| {
        let missing = std::cell::Cell::new(false);
        let origin = |r: &str| {
            if r.is_empty() { return String::new(); }
            match root_map.get(r) {
                Some((o, _)) => o.clone(),
                None => { missing.set(true); String::new() }
            }
        };
        let rel = |r: &str| {
            if r.is_empty() { return String::new(); }
            match root_map.get(r) {
                Some((_, rel)) => rel.clone(),
                None => { missing.set(true); String::new() }
            }
        };
        let rows = rows_of(st, machine, 0, &origin, &rel);
        (rows, (st.state_id.0, st.registry_rev), (st.state_id.0, st.registry_settings_rev), missing.get())
    })?;
    let digest = Arc::new(super::quiet::digest(&base_rows));
    let base_rows = Arc::new(base_rows);
    let prev_synced = {
        let mut g = cache.lock().unwrap();
        let prev_synced = g.as_ref().and_then(|c| c.local_synced_settings_rev);
        if !any_missing {
            *g = Some(RowsCache {
                machine: machine.to_string(),
                state_id: final_key.0,
                registry_rev: final_key.1,
                roots_gen: roots_gen_after,
                base_rows: Arc::clone(&base_rows),
                digest: Arc::clone(&digest),
                local_synced_settings_rev: prev_synced,
            });
        }
        prev_synced
    };
    Some((base_rows, digest, final_key, final_settings_key, prev_synced))
}

async fn cached_rows(machine: &str) -> Option<(Arc<Value>, Arc<String>, (u64, u64), (u64, u64), Option<(u64, u64)>)> {
    let policies = crate::statehost::policies()?;
    cached_rows_with(rows_cache(), policies.as_ref(), machine).await
}

async fn send_rows(
    hub: &Arc<Hub>,
    link: &str,
    machine: &str,
    base_rows: &Value,
    digest: &str,
    now: u64,
    full_payload: &OnceLock<Value>,
) {
    use super::quiet::{Action, Plan, Poll};
    let plan = Plan::for_peer(&hub.cfg.home, link, Poll::Registry, digest.to_owned());
    if plan.action == Action::Skip || (!plan.negotiated && !due(link, digest, now)) {
        return;
    }
    let ok = |code, text: &str| {
        code == 200 && serde_json::from_str::<Value>(text).is_ok_and(|v| v["ok"] == true)
    };
    if plan.action == Action::Check {
        let p = json!({"machine":machine,"seen":now,"digest":digest});
        let (code, text) = {
            prof!("net.registry.rpc.wait");
            hub.far_raw(link, "registry.put", &p).await
        };
        if ok(code, &text) {
            plan.ack(Value::Null);
            sent(link, digest, now);
            return;
        }
    }
    let payload = full_payload.get_or_init(|| {
        let mut rows = base_rows.clone();
        rows["seen"] = json!(now);
        json!({"rows": rows})
    });
    let (code, text) = {
        prof!("net.registry.rpc.wait");
        hub.far_raw(link, "registry.put", payload).await
    };
    if ok(code, &text) {
        plan.ack(Value::Null);
        sent(link, digest, now)
    }
}

/// Send this hub's rows to the home (when they changed, or ten minutes went by) and read the merged list back. Best effort: a home that does
/// not answer leaves the last list in place.
pub async fn tick(hub: &Arc<Hub>, machine: &str) {
    if machine.is_empty() { return }
    let now = crate::hub::now_ms() / 1000;
    let Some((base_rows, digest, state_key, settings_key, local_synced_settings_rev)) = ({
        prof!("net.registry.tick");
        cached_rows(machine).await
    }) else { return };
    let home = home_link(hub).await;
    // Lazily construct `{"rows": rows_with_seen}` at most once per tick and share it across local `put` and peer `send_rows`.
    let full_payload: OnceLock<Value> = OnceLock::new();
    match &home {
        None => {
            let mut wrote_local = false;
            if due("", &digest, now) {
                let payload = full_payload.get_or_init(|| {
                    let mut rows = (*base_rows).clone();
                    rows["seen"] = json!(now);
                    json!({"rows": rows})
                });
                if put_with_digest(hub, &payload["rows"], Some(&digest)).await.is_ok() {
                    sent("", &digest, now);
                    wrote_local = true;
                }
            }
            if wrote_local || local_synced_settings_rev != Some(settings_key) {
                prof!("net.registry.tick");
                let base = all(hub).await;
                set_cached(merge(&with_received(base)));
                let synced_key = if wrote_local {
                    crate::statehost::policies()
                        .and_then(|p| p.with_state(|st| (st.state_id.0, st.registry_settings_rev)))
                        .unwrap_or(settings_key)
                } else {
                    settings_key
                };
                if let Some(c) = rows_cache().lock().unwrap().as_mut() {
                    if (c.state_id, c.registry_rev) == state_key {
                        c.local_synced_settings_rev = Some(synced_key);
                    }
                }
            }
        }
        Some(link) => {
            send_rows(hub, link, machine, &base_rows, &digest, now, &full_payload).await;
            let (code, text) = {
                prof!("net.registry.rpc.wait");
                hub.far_raw(link, "registry.get", &json!({})).await
            };
            {
                prof!("net.registry.tick");
                apply_home_get(link, machine, code, &text, &base_rows, &digest, now);
            }
        }
    }
    // every other machine of the owner's hears this hub's rows too: its sidebar keys this hub's copies by them even when it cannot call this one.
    // Only the owner's own verified machines (`far_machines`, and `far_raw` refuses any other link): project folders, thread titles and states never
    // go to a machine linked for sharing or to another person's hub; and a hub takes `registry.put` only from its owner's own machines (net/rpc.rs)
    let peers: Vec<String> = hub.far_machines().into_iter()
        .map(|(link, _, _)| link)
        .filter(|link| Some(link) != home.as_ref())
        .collect();
    if !peers.is_empty() {
        let futs = peers.iter().map(|link| {
            send_rows(hub, link, machine, &base_rows, &digest, now, &full_payload)
        });
        futures_util::future::join_all(futs).await;
    }
}

/// Whether a Boat account is connected, so the picker's "A Boat (fresh clone)" can run (lane F's always-on Boat fills this in; until then off).
pub fn boat_ready() -> bool { BOAT.get().map_or(false, |f| f()) }
/// Lane F's entry points: whether a Boat account is connected, and the launch of a thread on a fresh Boat with a clone of `origin`.
pub static BOAT: OnceLock<Box<dyn Fn() -> bool + Send + Sync>> = OnceLock::new();

/// Where a clone of `origin` (`host/owner/repo`) goes on this machine: `~/Documents/<repo>`, or `<repo>-2`... when that folder holds something else.
pub fn clone_dir(home: &std::path::Path, origin: &str, exists: &dyn Fn(&std::path::Path) -> Option<String>) -> std::path::PathBuf {
    let name = origin.rsplit('/').next().filter(|n| !n.is_empty() && !n.starts_with('.')).unwrap_or("project");
    let base = home.join("Documents");
    for i in 1.. { let d = if i == 1 { base.join(name) } else { base.join(format!("{name}-{i}")) };
        match exists(&d) { None => return d, Some(o) if o == origin => return d, _ => {} } }
    unreachable!()
}
/// `project.clone {origin}`: clone the project's remote here (ssh first, then https) and add it as a project ("Clone it here").
/// `path` is the folder the person confirmed (the picker's; empty: `clone_dir`'s). A folder that is there is taken only when it is that repository.
async fn clone_here(hub: &Arc<Hub>, origin: &str, path: &str) -> Result<Value, String> {
    if origin.is_empty() || origin.contains("..") || origin.starts_with('-') || !origin.contains('/') || origin.chars().any(|c| c.is_whitespace()) { return Err("origin".into()) }
    let home = std::path::PathBuf::from(crate::plat::dirs::home_or_empty());
    let dir = if path.trim().is_empty() { clone_dir(&home, origin, &|d| d.exists().then(|| crate::mirror::origin_of_root(&d.to_string_lossy()))) } else {
        let p = path.trim(); let p = if let Some(r) = p.strip_prefix("~/") { home.join(r) } else { std::path::PathBuf::from(p) };
        if !p.is_absolute() { return Err("the folder must be a full path".into()) }
        p };
    if dir.exists() && crate::mirror::origin_of_root(&dir.to_string_lossy()) != origin { return Err(format!("{} is there and holds something else", dir.display())) }
    if !dir.exists() {
        let (host, path) = origin.split_once('/').unwrap_or((origin, ""));
        let mut done = false; let mut why = String::new();
        for url in [format!("git@{host}:{path}.git"), format!("https://{origin}.git")] {
            let o = crate::proc::tokio_cmd(crate::proc::Kind::Net, "git").args(["clone", "--", &url]).arg(&dir).env("GIT_TERMINAL_PROMPT", "0").env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes").output().await.map_err(|e| e.to_string())?;
            if o.status.success() { done = true; break }
            why = String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("").to_string(); let _ = std::fs::remove_dir_all(&dir);
        }
        if !done { return Err(format!("could not clone {origin}: {why}")) }
    }
    let mut c = crate::hub::Conn { local_view_socket: false, sent: vec![], client: 0, gen: String::new(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    let r = hub.request_here(&mut c, &json!({"id":0,"m":"project.add","p":{"path":dir.to_string_lossy()}})).await.into_iter().find(|v| v["t"] == "reply").unwrap_or(Value::Null);
    if r["ok"] == true { Ok(json!({"path":dir.to_string_lossy()})) } else { Err(r["error"].as_str().unwrap_or("the project was not added").to_string()) }
}

/// Whether `word` names a merged row: its key, its remote in any form (`mirror::normalize_origin`), or its name (any case).
pub fn names(p: &crate::present::merged::MergedProject, word: &str) -> bool {
    let w = word.trim(); if w.is_empty() { return false }
    let o = crate::mirror::normalize_origin(w);
    p.key == w || (!o.is_empty() && (p.key == o || p.origin == o)) || p.name.eq_ignore_ascii_case(w)
}
/// Where a launch named by project (key, remote or name) goes, for Bub's thread_launch with no machine (D6): this machine's copy, else the most
/// recently active live machine's (an away one too: the launch is held for it). `(link, id there)`; link "" is this machine. None: no such project.
pub fn resolve(hub: &Hub, word: &str) -> Option<(String, String)> {
    let m = hub.mirrors();
    crate::statehost::policies()?.with_state(|st| crate::present::merged::merged_of(st, m, |list| {
        let p = list.iter().find(|p| p.key == word.trim()).or_else(|| list.iter().find(|p| names(p, word)))?;
        let (machine, id) = p.ids.iter().find(|(mach, _)| mach.is_empty()).or_else(|| p.ids.iter().find(|(_, id)| id.contains('~')))?;
        Some(if machine.is_empty() { (String::new(), id.clone()) } else { let (l, i) = id.split_once('~')?; (l.to_string(), i.to_string()) })
    })).flatten()
}
/// The key of one of this machine's projects (its normalized remote and folder): what the same project is called on every machine that has it.
pub fn key_of_local(_hub: &Hub, id: &str) -> Option<String> {
    crate::statehost::policies()?.with_state(|st| crate::present::merged::merged_projects(st, &[], &|_| false, &|_| String::new(), "", &[]).into_iter().find(|p| p.here.as_deref() == Some(id)).map(|p| p.key.clone())).flatten()
}
/// This machine's project a launch names by key or remote (the local half of `resolve`, for agents/launch.rs).
pub fn local_id(word: &str) -> Option<String> {
    crate::statehost::policies()?.with_state(|st| crate::present::merged::merged_projects(st, &[], &|_| false, &|_| String::new(), "", &[]).into_iter().find(|p| names(p, word)).and_then(|p| p.here)).flatten()
}

/// `registry.list` (this hub's clients, tests): the merged registry as this hub holds it now. `project.clone {origin}`: Clone it here.
pub struct RegistryRpc;
impl crate::api::RpcHandler for RegistryRpc {
    fn methods(&self) -> &'static [&'static str] { &["registry.list", "project.clone"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a crate::api::Caller, id: &'a Value, m: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move { match m {
            "project.clone" => match clone_here(hub, p["origin"].as_str().unwrap_or(""), p["path"].as_str().unwrap_or("")).await { Ok(v) => vec![json!({"t":"reply","id":id,"ok":true,"result":v})], Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})] },
            _ => vec![json!({"t":"reply","id":id,"ok":true,"result":{"projects":cached()}})],
        } })
    }
}
pub fn install(hub: &Arc<Hub>) { hub.register_rpc(Arc::new(RegistryRpc)); }

#[cfg(test)]
mod tests {
    use super::*;
    fn st(evs: &[Value]) -> State { let mut s = State::new(); s.lean = true; for e in evs { s.apply(e); } s }
    #[test] fn a_machines_rows_carry_keys_status_and_the_newest_threads_and_merge_by_key() {
        let a = st(&[json!({"$":"ProjectCreated","id":"p1","title":"Backplane","root":"/a/bp","at":1}), json!({"$":"ProjectCreated","id":"p2","title":"Notes","root":"/a/n","at":1}),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"one","at":5}), json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"two","at":9}),
            json!({"$":"TurnChanged","thread":"t2","state":"running","at":10}), json!({"$":"AskOpened","id":"a1","thread":"t1","at":11})]);
        let origin = |r: &str| if r == "/a/bp" { "github.com/o/bp".to_string() } else { String::new() };
        let r = rows_of(&a, "desktop", 100, &origin, &|_| String::new());
        assert_eq!(r["projects"].as_array().unwrap().iter().map(|p| p["key"].as_str().unwrap()).collect::<Vec<_>>(), ["github.com/o/bp", "desktop/p2"]);
        assert_eq!(r["threads"].as_array().unwrap().iter().map(|t| (t["id"].as_str().unwrap(), t["status"].as_str().unwrap())).collect::<Vec<_>>(), [("t1", "needs"), ("t2", "running")], "what needs the person first");
        let b = json!({"machine":"framework","seen":90,"projects":[{"key":"github.com/o/bp","name":"bp","origin":"github.com/o/bp","id":"p7","folder":"/f/bp"}],"threads":[{"key":"github.com/o/bp","id":"t7","title":"seven","status":"idle","activity":50,"pinned":true}]});
        let m = merge(&[r, b]);
        assert_eq!(m.len(), 2); let bp = &m[0];
        assert_eq!((bp.key.as_str(), bp.name.as_str()), ("github.com/o/bp", "Backplane"));
        assert_eq!(bp.machines.iter().map(|x| (x.machine.as_str(), x.id.as_str(), x.seen)).collect::<Vec<_>>(), [("desktop", "p1", 100), ("framework", "p7", 90)]);
        assert_eq!(bp.threads.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["desktop~t1", "desktop~t2", "framework~t7"]); assert!(bp.threads[2].pinned);
    }
    #[test] fn a_clone_goes_to_documents_beside_another_folder_of_that_name() {
        let h = std::path::Path::new("/h");
        assert_eq!(clone_dir(h, "github.com/o/Backplane", &|_| None), std::path::PathBuf::from("/h/Documents/Backplane"));
        assert_eq!(clone_dir(h, "github.com/o/Backplane", &|d| (d.ends_with("Backplane")).then(|| "github.com/x/Backplane".to_string())), std::path::PathBuf::from("/h/Documents/Backplane-2"));
        assert_eq!(clone_dir(h, "github.com/o/Backplane", &|d| (d.ends_with("Backplane")).then(|| "github.com/o/Backplane".to_string())), std::path::PathBuf::from("/h/Documents/Backplane"), "the same repository: added as it is");
    }
    #[test] fn registry_rows_and_merge_exclude_mailroom_runs() {
        let a = st(&[
            json!({"$":"ProjectCreated","id":"p1","title":"Backplane","root":"/a/bp","at":1}),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"User work","at":5}),
            json!({"$":"ThreadCreated","id":"run1794092771-1","project":"p1","title":"Bub: Launch: User work","at":9}),
            json!({"$":"ThreadCreated","id":"mailcoord-b1-turn1","project":"p1","title":"Bub: private coordination","at":10}),
            json!({"$":"ThreadCreated","id":"tr","project":"p1","title":"Bub: other","at":11}),
            json!({"$":"RunSet","thread":"tr","bot":"b1","conv":"c1","mail":"m1","at":11}),
        ]);
        let r = rows_of(&a, "desktop", 100, &|_| "github.com/o/bp".to_string(), &|_| String::new());
        let ids: Vec<&str> = r["threads"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["t1"], "rows_of excludes run*, mailcoord-*, and RunSet threads");
        // An older remote machine's snapshot with a run* thread is also filtered during merge
        let old = json!({"machine":"oldbox","seen":90,"projects":[{"key":"github.com/o/bp","name":"bp","origin":"github.com/o/bp","id":"p7","folder":"/f/bp"}],
            "threads":[{"key":"github.com/o/bp","id":"t7","title":"seven","status":"idle","activity":50,"pinned":false},
                       {"key":"github.com/o/bp","id":"run1794092771-9","title":"Bub: Launch: seven","status":"idle","activity":60,"pinned":false}]});
        let m = merge(&[r, old]);
        let merged_ids: Vec<&str> = m[0].threads.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(merged_ids, ["desktop~t1", "oldbox~t7"]);
    }

    /// Reference (pre-optimization) implementation of `rows_of` for byte-for-byte parity testing & benchmarking.
    fn status_legacy(st: &State, id: &str) -> &'static str {
        let Some(t) = st.threads.get(id) else { return "idle" };
        if t.pending > 0 || st.pebble.has_open_ask(id) { return "needs" }
        match t.turn { Turn::Running => "running", Turn::Failed => "failed", Turn::Interrupted => "interrupted", _ => if crate::shelf::shelf_of(t) == crate::shelf::Shelf::Settled { "done" } else { "idle" } }
    }

    fn rows_of_legacy(st: &State, machine: &str, now: u64, origin: &dyn Fn(&str) -> String, rel: &dyn Fn(&str) -> String) -> Value {
        let mut projects = vec![]; let mut keys: HashMap<&str, String> = HashMap::new();
        let all = crate::present::merged::local_keys(st, machine, origin, rel);
        let mut ps: Vec<_> = st.projects.iter().filter(|(id, p)| !p.removed && id.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id)).collect();
        ps.sort_by(|a, b| a.0.cmp(b.0));
        for (id, p) in ps {
            let o = origin(&p.root);
            let key = all[id.as_str()].clone();
            projects.push(json!({"key":key,"name":p.title,"origin":o,"id":id,"folder":p.root}));
            keys.insert(id.as_str(), key);
        }
        let mut ts: Vec<(&String, &crate::state::Thread)> = st.threads.iter().filter(|(id, t)| !t.deleted && !st.run_hidden(id) && keys.contains_key(t.project.as_str())).collect();
        ts.sort_by(|a, b| (status_legacy(st, b.0) == "needs").cmp(&(status_legacy(st, a.0) == "needs")).then(b.1.activity.max(b.1.created).cmp(&a.1.activity.max(a.1.created))).then(a.0.cmp(b.0)));
        let threads: Vec<Value> = ts.into_iter().filter(|(id, t)| !t.archived || status_legacy(st, id) == "needs").take(MAX_THREADS).map(|(id, t)| {
            let title: String = t.title.chars().take(80).collect();
            json!({"key":keys[t.project.as_str()],"id":id,"title":title,"status":status_legacy(st, id),"activity":t.activity.max(t.created),"pinned":t.pinned})
        }).collect();
        json!({"machine":machine,"seen":now,"projects":projects,"threads":threads})
    }

    #[test]
    fn rows_of_matches_legacy_byte_for_byte_with_ties_archived_needs_and_cap() {
        let mut evs: Vec<Value> = vec![
            json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/r/alpha","at":1}),
            json!({"$":"ProjectCreated","id":"p2","title":"Beta","root":"/r/beta","at":2}),
            json!({"$":"ProjectCreated","id":"p3","title":"AlphaClone","root":"/r/alpha2","at":3}),
            json!({"$":"ProjectCreated","id":"p4","title":"Removed","root":"/r/rem","at":4}),
            json!({"$":"ProjectRemoved","id":"p4","at":5}),
            json!({"$":"ProjectCreated","id":crate::sidebar::SCRATCH,"title":"Scratch","root":"/r/s","at":6}),
            json!({"$":"SettingSet","key":"project.link.p2","value":"custom/link","at":7}),
        ];
        // 350 active threads with deliberate activity ties so `id` tie-breaking and MAX_THREADS=300 cap are exercised
        for i in 0..350u64 {
            let tid = format!("t-{i:04}");
            let proj = match i % 3 { 0 => "p1", 1 => "p2", _ => "p3" };
            let act = 1000 + (i / 5) * 10; // groups of 5 share identical activity
            evs.push(json!({"$":"ThreadCreated","id":tid,"project":proj,"title":format!("Thread {i} {}", "x".repeat(90)),"at":act}));
            if i % 7 == 0 { evs.push(json!({"$":"TurnChanged","thread":tid,"state":"running","at":act})); }
            else if i % 11 == 0 { evs.push(json!({"$":"TurnChanged","thread":tid,"state":"failed","at":act})); }
            else if i % 13 == 0 { evs.push(json!({"$":"TurnChanged","thread":tid,"state":"interrupted","at":act})); }
            else if i % 17 == 0 { evs.push(json!({"$":"ThreadSettled","thread":tid,"at":act})); }
            if i % 19 == 0 { evs.push(json!({"$":"ThreadPinned","thread":tid,"pinned":true,"at":act})); }
            if i % 23 == 0 { evs.push(json!({"$":"ThreadDeleted","thread":tid,"at":act})); }
        }
        // Archived threads: some plain archived (excluded), some with pending > 0 or open ask (included & needs-first!)
        for i in 0..40u64 {
            let tid = format!("arch-{i:03}");
            evs.push(json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("Archived {i}"),"at":500 + (i / 3)}));
            evs.push(json!({"$":"ThreadArchived","thread":tid,"archived":true,"at":510}));
            if i == 5 || i == 15 {
                evs.push(json!({"$":"PendingChanged","thread":tid,"count":1,"at":520}));
            }
            if i == 10 || i == 20 {
                evs.push(json!({"$":"AskOpened","id":format!("ask-{i}"),"thread":tid,"at":525}));
            }
            if i == 25 {
                // Opened then closed ask on archived thread -> must NOT be included
                evs.push(json!({"$":"AskOpened","id":"ask-closed","thread":tid,"at":526}));
                evs.push(json!({"$":"AskClosed","id":"ask-closed","at":527}));
            }
        }
        // Active threads with open asks & pending sharing identical activity to verify needs tie-breaking
        evs.push(json!({"$":"ThreadCreated","id":"need-b","project":"p1","title":"Need B","at":1200}));
        evs.push(json!({"$":"ThreadCreated","id":"need-a","project":"p1","title":"Need A","at":1200}));
        evs.push(json!({"$":"AskOpened","id":"ask-nb","thread":"need-b","at":1201}));
        evs.push(json!({"$":"PendingChanged","thread":"need-a","count":2,"at":1201}));
        // Hidden mailroom runs
        evs.push(json!({"$":"ThreadCreated","id":"run123-1","project":"p1","title":"Run","at":9999}));
        evs.push(json!({"$":"ThreadCreated","id":"tr-run","project":"p1","title":"RunSet","at":9999}));
        evs.push(json!({"$":"RunSet","thread":"tr-run","bot":"b1","conv":"c1","mail":"m1","at":9999}));

        let s = st(&evs);
        let origin = |r: &str| match r {
            "/r/alpha" | "/r/alpha2" => "github.com/o/alpha".to_string(),
            _ => String::new(),
        };
        let rel = |r: &str| if r == "/r/alpha2" { "sub".to_string() } else { String::new() };

        let got = rows_of(&s, "desktop", 4242, &origin, &rel);
        let want = rows_of_legacy(&s, "desktop", 4242, &origin, &rel);
        assert_eq!(got.to_string(), want.to_string(), "rows_of must match legacy byte-for-byte");

        let ths = got["threads"].as_array().unwrap();
        assert_eq!(ths.len(), MAX_THREADS);
        // First 6 threads must be all "needs" (need-a, need-b at 1200, then archived needs arch-020, arch-015, arch-010, arch-005)
        let top_needs: Vec<(&str, &str)> = ths.iter().take(6).map(|t| (t["id"].as_str().unwrap(), t["status"].as_str().unwrap())).collect();
        assert_eq!(top_needs, [
            ("need-a", "needs"),
            ("need-b", "needs"),
            ("arch-020", "needs"),
            ("arch-015", "needs"),
            ("arch-010", "needs"),
            ("arch-005", "needs"),
        ]);
        // Closed-ask archived thread must not appear
        assert!(!ths.iter().any(|t| t["id"] == "arch-025"));
    }

    #[test]
    fn registry_rev_tracks_every_event_affecting_rows_of() {
        let mut s = State::new();
        s.lean = true;
        let origin = |r: &str| if r == "/r/a" { "github.com/o/a".to_string() } else { String::new() };
        let rel = |_: &str| String::new();
        let snap = |st: &State| rows_of(st, "desktop", 0, &origin, &rel).to_string();

        // Every event that can change rows_of MUST bump registry_rev
        let mutating_events: Vec<Value> = vec![
            json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/r/a","at":1}),
            json!({"$":"ProjectCreated","id":"p2","title":"Beta","root":"/r/b","at":2}),
            json!({"$":"SettingSet","key":"project.link.p2","value":"custom/beta","at":3}),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"First","at":10}),
            json!({"$":"ThreadRenamed","id":"t1","title":"First Renamed","at":11}),
            json!({"$":"ThreadProjectSet","id":"t1","project":"p2","at":12}),
            json!({"$":"ThreadPinned","id":"t1","pinned":true,"at":13}),
            json!({"$":"TurnChanged","thread":"t1","state":"running","at":14}),
            json!({"$":"TurnChanged","thread":"t1","state":"failed","at":15}),
            json!({"$":"TurnChanged","thread":"t1","state":"interrupted","at":16}),
            json!({"$":"TurnChanged","thread":"t1","state":"idle","at":17}),
            json!({"$":"ThreadSettled","id":"t1","manual":true,"at":18}),
            json!({"$":"ThreadUnsettled","id":"t1","at":19}),
            json!({"$":"ThreadSettled","id":"t1","manual":false,"at":20}),
            json!({"$":"ThreadWoke","id":"t1","at":21}),
            json!({"$":"PendingChanged","thread":"t1","count":1,"at":22}),
            json!({"$":"PendingChanged","thread":"t1","count":0,"at":23}),
            json!({"$":"AskOpened","id":"a1","thread":"t1","kind":"input","at":24}),
            json!({"$":"AskClosed","id":"a1","at":25}),
            json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"hi","at":26}),
            json!({"$":"ThreadArchived","id":"t1","archived":true,"at":27}),
            json!({"$":"ThreadCreated","id":"t2","project":"p2","title":"Second","at":28}),
            json!({"$":"ThreadMerged","id":"t2","url":"https://example.com/pr/1","at":29}),
            json!({"$":"ThreadCreated","id":"t3","project":"p2","title":"RunThread","at":30}),
            json!({"$":"RunSet","thread":"t3","bot":"b1","conv":"c1","mail":"m1","at":31}),
            json!({"$":"ThreadDeleted","id":"t2","at":32}),
            json!({"$":"ProjectRemoved","id":"p1","at":33}),
        ];
        for ev in &mutating_events {
            let before_rows = snap(&s);
            let before_rev = s.registry_rev;
            assert!(s.apply(ev), "apply failed for {ev}");
            let after_rows = snap(&s);
            if after_rows != before_rows {
                assert!(s.registry_rev > before_rev, "rows_of changed without bumping registry_rev on {ev}");
            }
            // Also verify rows_of == rows_of_legacy at every single step
            assert_eq!(after_rows, rows_of_legacy(&s, "desktop", 0, &origin, &rel).to_string(), "parity mismatch after {ev}");
        }

        // High-frequency non-registry events MUST NOT bump registry_rev or registry_settings_rev
        let noise_events: Vec<Value> = vec![
            json!({"$":"ActivityLogged","thread":"t1","act":"act1","tone":"info","kind":"tool","summary":"read","at":100}),
            json!({"$":"MessagePosted","thread":"t1","msg":"m2","role":"assistant","text":"reply","at":101}),
            json!({"$":"SettingSet","key":"liveness.t1","value":"{\"stalled\":false}","at":102}),
            json!({"$":"SettingSet","key":"autosettle.read.t1","value":"m2","at":103}),
            json!({"$":"SettingSet","key":"summary.t1","value":"done","at":104}),
            json!({"$":"TurnUsage","thread":"t1","provider":"claude","model":"opus","key":"u1","input":10,"output":5,"cost":50,"at":105}),
            json!({"$":"UsageSet","thread":"t1","used":500,"window":200000,"at":106}),
            json!({"$":"SettingSet","key":"allowance.claude","value":"90","at":107}),
        ];
        let rev0 = s.registry_rev;
        let srev0 = s.registry_settings_rev;
        let rows0 = snap(&s);
        for ev in &noise_events {
            assert!(s.apply(ev));
            assert_eq!(s.registry_rev, rev0, "noise event bumped registry_rev: {ev}");
            assert_eq!(s.registry_settings_rev, srev0, "noise event bumped registry_settings_rev: {ev}");
            assert_eq!(snap(&s), rows0);
        }

        // registry.index / registry.m.* MUST bump registry_settings_rev (even in lean mode)
        assert!(s.apply(&json!({"$":"SettingSet","key":"registry.m.desktop","value":"{}","at":108})));
        assert_eq!(s.registry_settings_rev, srev0 + 1);
        assert!(s.apply(&json!({"$":"SettingSet","key":"registry.index","value":"[\"desktop\"]","at":109})));
        assert_eq!(s.registry_settings_rev, srev0 + 2);
        assert_eq!(s.registry_rev, rev0);
    }

    #[test]
    fn bench_rows_of_production_scale() {
        // Production-scale fixture matching the 2026-12-21 audit: 101 projects, 12,212 threads
        // (~85% archived, ~15% active, ~30 needs threads).
        let mut s = State::new();
        s.lean = true;
        for p in 0..101u64 {
            s.apply(&json!({"$":"ProjectCreated","id":format!("p{p:03}"),"title":format!("Project {p}"),"root":format!("/home/user/repo-{p:03}"),"at":100 + p}));
        }
        for i in 0..12_212u64 {
            let tid = format!("t-{i:05}");
            let proj = format!("p{:03}", i % 101);
            let at = 1_700_000_000 + i * 10;
            s.apply(&json!({"$":"ThreadCreated","id":tid,"project":proj,"title":format!("Thread title number {i} for project {proj}"),"at":at}));
            if i < 10_380 {
                s.apply(&json!({"$":"ThreadArchived","thread":tid,"archived":true,"at":at + 1}));
            }
            if i % 600 == 0 {
                s.apply(&json!({"$":"PendingChanged","thread":tid,"count":1,"at":at + 2}));
            } else if i % 1_000 == 500 {
                s.apply(&json!({"$":"AskOpened","id":format!("ask-{i}"),"thread":tid,"at":at + 2}));
            } else if i % 50 == 0 {
                s.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":at + 2}));
            }
        }
        let origins: HashMap<String, String> = (0..101u64).map(|p| (format!("/home/user/repo-{p:03}"), format!("github.com/org/repo-{p:03}"))).collect();
        let origin = |r: &str| origins.get(r).cloned().unwrap_or_default();
        let rel = |_: &str| String::new();

        // Exact byte-for-byte parity at production scale
        let legacy = rows_of_legacy(&s, "desktop", 1_700_999_999, &origin, &rel);
        let fast = rows_of(&s, "desktop", 1_700_999_999, &origin, &rel);
        assert_eq!(fast.to_string(), legacy.to_string(), "production-scale rows_of must match legacy byte-for-byte");

        let iters = 50;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(rows_of_legacy(&s, "desktop", 1_700_999_999, &origin, &rel));
        }
        let legacy_us = t0.elapsed().as_micros() as f64 / iters as f64;

        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(rows_of(&s, "desktop", 1_700_999_999, &origin, &rel));
        }
        let fast_us = t1.elapsed().as_micros() as f64 / iters as f64;

        eprintln!(
            "bench_rows_of_production_scale (12212 threads, 101 projects): legacy={:.3}ms ({:.0}us) -> fast={:.3}ms ({:.0}us) ({:.1}x faster)",
            legacy_us / 1000.0, legacy_us, fast_us / 1000.0, fast_us, legacy_us / fast_us.max(1.0)
        );
    }

    struct LocalReader(RwLock<State>);
    impl StateReader for LocalReader {
        fn read_state<R>(&self, f: impl FnOnce(&State) -> R) -> Option<R> { Some(f(&self.0.read().unwrap())) }
    }

    #[tokio::test]
    async fn cached_rows_memoizes_and_invalidates_on_state_or_machine_change() {
        let mut s = State::new();
        s.lean = true;
        for p in 0..100u64 {
            s.apply(&json!({"$":"ProjectCreated","id":format!("p{p:03}"),"title":format!("Project {p}"),"root":"","at":100 + p}));
        }
        for i in 0..11_710u64 {
            let tid = format!("t-{i:05}");
            let proj = format!("p{:03}", i % 100);
            let at = 1_700_000_000 + i * 10;
            s.apply(&json!({"$":"ThreadCreated","id":tid,"project":proj,"title":format!("Thread {i}"),"at":at}));
            if i < 9_950 {
                s.apply(&json!({"$":"ThreadArchived","thread":tid,"archived":true,"at":at + 1}));
            }
        }
        let reader = LocalReader(RwLock::new(s));
        let cache = Mutex::new(None);

        // Cold miss
        let (rows1, dig1, key1, _, _) = cached_rows_with(&cache, &reader, "desktop").await.unwrap();
        // Warm hit: exact same Arc instances
        let t0 = std::time::Instant::now();
        let hit_iters = 1000;
        let mut last_hit = None;
        for _ in 0..hit_iters {
            last_hit = cached_rows_with(&cache, &reader, "desktop").await;
        }
        let hit_ns = t0.elapsed().as_nanos() as f64 / hit_iters as f64;
        let (rows2, dig2, key2, _, _) = last_hit.unwrap();
        assert!(Arc::ptr_eq(&rows1, &rows2), "unchanged state must hit RowsCache");
        assert!(Arc::ptr_eq(&dig1, &dig2));
        assert_eq!(key1, key2);

        // Non-registry events (ActivityLogged, liveness.*, autosettle.*, TurnUsage, UsageSet, allowance.*)
        // must NOT invalidate RowsCache even though global st.rev bumps!
        {
            let mut st = reader.0.write().unwrap();
            let rev_before = st.rev;
            assert!(st.apply(&json!({"$":"ActivityLogged","thread":"t-11709","act":"a1","tone":"info","kind":"tool","summary":"ok","at":1_800_000_000})));
            assert!(st.apply(&json!({"$":"SettingSet","key":"liveness.t-11709","value":"{\"stalled\":false}","at":1_800_000_001})));
            assert!(st.apply(&json!({"$":"SettingSet","key":"autosettle.read.t-11709","value":"m1","at":1_800_000_002})));
            assert!(st.apply(&json!({"$":"SettingSet","key":"summary.t-11709","value":"hello","at":1_800_000_003})));
            assert!(st.apply(&json!({"$":"TurnUsage","thread":"t-11709","provider":"claude","model":"opus","key":"u1","input":10,"output":5,"cost":100,"at":1_800_000_004})));
            assert!(st.apply(&json!({"$":"UsageSet","thread":"t-11709","used":100,"window":200000,"at":1_800_000_005})));
            assert!(st.apply(&json!({"$":"SettingSet","key":"allowance.claude","value":"50","at":1_800_000_006})));
            assert!(st.rev > rev_before);
        }
        let (rows_still, dig_still, key_still, _, _) = cached_rows_with(&cache, &reader, "desktop").await.unwrap();
        assert!(Arc::ptr_eq(&rows1, &rows_still), "unrelated events must NOT invalidate RowsCache");
        assert!(Arc::ptr_eq(&dig1, &dig_still));
        assert_eq!(key1, key_still);

        // State mutation (MessagePosted updating thread activity) must invalidate RowsCache via st.registry_rev
        assert!(reader.0.write().unwrap().apply(&json!({"$":"MessagePosted","thread":"t-11709","msg":"m1","role":"user","text":"ping","at":1_900_000_000})));
        let (rows3, dig3, key3, _, _) = cached_rows_with(&cache, &reader, "desktop").await.unwrap();
        assert!(!Arc::ptr_eq(&rows1, &rows3), "state mutation must invalidate RowsCache");
        assert_ne!(dig1, dig3);
        assert_ne!(key1, key3);

        // Machine name change must invalidate RowsCache
        let (rows4, _, _, _, _) = cached_rows_with(&cache, &reader, "laptop").await.unwrap();
        assert_eq!(rows4["machine"], "laptop");

        eprintln!("bench_cached_rows_hit (11710 threads, 100 projects): {:.0}ns ({:.3}us) per tick hit", hit_ns, hit_ns / 1000.0);
    }

    #[tokio::test]
    async fn put_cache_preserves_again_semantics_and_invalidates_on_forget() {
        let dir = crate::plat::tmp::dir("reg-put-cache");
        let hub = Hub::start(
            crate::hub::Cfg { home: dir.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let rows_v1 = json!({"machine":"box-a","seen":1000,"projects":[{"key":"k1","name":"P1","origin":"","id":"p1","folder":"/p1"}],"threads":[]});
        let rows_v1_soon = json!({"machine":"box-a","seen":1000 + AGAIN - 1,"projects":[{"key":"k1","name":"P1","origin":"","id":"p1","folder":"/p1"}],"threads":[]});
        let rows_v1_again = json!({"machine":"box-a","seen":1000 + AGAIN,"projects":[{"key":"k1","name":"P1","origin":"","id":"p1","folder":"/p1"}],"threads":[]});
        let rows_v2 = json!({"machine":"box-a","seen":1000 + AGAIN + 1,"projects":[{"key":"k1","name":"P1-renamed","origin":"","id":"p1","folder":"/p1"}],"threads":[]});

        // 1. First put writes rows + registry.index
        put(&hub, &rows_v1).await.unwrap();
        let len_after_first = hub.store.len();
        assert_eq!(index(&hub).await, vec!["box-a".to_string()]);
        assert_eq!(hub.setting(&key_of("box-a")).await.unwrap(), rows_v1.to_string());

        // 2. Unchanged rows within AGAIN: cache hit -> no log write
        put(&hub, &rows_v1_soon).await.unwrap();
        assert_eq!(hub.store.len(), len_after_first, "unchanged rows within AGAIN must not write");

        // 3. Unchanged rows at >= old_seen + AGAIN: writes refreshed `seen`, skips redundant index write
        put(&hub, &rows_v1_again).await.unwrap();
        assert_eq!(hub.store.len(), len_after_first + 1, "AGAIN refresh must write exactly 1 SettingSet (not index)");
        assert_eq!(hub.setting(&key_of("box-a")).await.unwrap(), rows_v1_again.to_string());

        // 4. Content change within AGAIN: writes immediately
        let len_before_v2 = hub.store.len();
        put(&hub, &rows_v2).await.unwrap();
        assert_eq!(hub.store.len(), len_before_v2 + 1, "content change must write");
        assert_eq!(hub.setting(&key_of("box-a")).await.unwrap(), rows_v2.to_string());

        // 5. forget() clears both store index and put_cache so a subsequent put re-adds to index
        forget(&hub, "box-a").await;
        assert!(index(&hub).await.is_empty());
        let len_after_forget = hub.store.len();
        put(&hub, &rows_v2).await.unwrap();
        assert_eq!(hub.store.len(), len_after_forget + 2, "put after forget must write both rows and registry.index");
        assert_eq!(index(&hub).await, vec!["box-a".to_string()]);

        // 6. Microbenchmark: cached put_with_digest hit (no disk/setting read, no JSON parse)
        let dig_v2 = rows_digest(&rows_v2);
        let iters = 1_000usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            put_with_digest(&hub, &rows_v2, Some(&dig_v2)).await.unwrap();
        }
        let cached_ns = t0.elapsed().as_nanos() as f64 / iters as f64;
        eprintln!("bench_registry_put_cached_hit: {:.0}ns ({:.3}us) per call", cached_ns, cached_ns / 1000.0);
        drop(dir);
    }

    #[test]
    fn perf_apply_home_get_memoization() {
        *home_get_memo().lock().unwrap() = None;
        let machines: Vec<Value> = ["box-a", "box-b", "box-c"].iter().map(|m| {
            let projects: Vec<Value> = (0..100).map(|p| json!({
                "key": format!("github.com/org/repo-{p:03}"),
                "name": format!("Repo {p}"),
                "origin": format!("github.com/org/repo-{p:03}"),
                "id": format!("p-{p:03}"),
                "folder": format!("/home/user/repo-{p:03}"),
            })).collect();
            let threads: Vec<Value> = (0..300).map(|t| json!({
                "key": format!("github.com/org/repo-{:03}", t % 100),
                "id": format!("t-{m}-{t:03}"),
                "title": format!("Thread {t} on {m}"),
                "status": if t % 5 == 0 { "running" } else { "idle" },
                "activity": 1_700_000_000u64 + t as u64,
                "pinned": t < 3,
            })).collect();
            json!({"machine": m, "seen": 1_700_000_500u64, "projects": projects, "threads": threads})
        }).collect();
        let body = json!({"ok": true, "machines": machines}).to_string();
        let base_rows = machines[0].clone();
        let digest = "digest-v1";

        // 1. Cold call parses & updates cached; second identical call skips via memo.
        assert!(!apply_home_get("link-home", "box-a", 200, &body, &base_rows, digest, 1_700_000_600));
        assert!(apply_home_get("link-home", "box-a", 200, &body, &base_rows, digest, 1_700_000_660));
        let snap1 = cached();
        assert_eq!(snap1.len(), 100);

        // 2. Bumping RECEIVED_GEN or changing digest invalidates memo and re-parses.
        RECEIVED_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(!apply_home_get("link-home", "box-a", 200, &body, &base_rows, digest, 1_700_000_720));
        assert!(apply_home_get("link-home", "box-a", 200, &body, &base_rows, digest, 1_700_000_780));
        assert!(!apply_home_get("link-home", "box-a", 200, &body, &base_rows, "digest-v2", 1_700_000_840));

        // 3. Benchmark: uncached parse+merge vs memoized unchanged tick
        let iters = 50u32;
        let t_uncached = std::time::Instant::now();
        for _ in 0..iters {
            *home_get_memo().lock().unwrap() = None;
            assert!(!apply_home_get("link-home", "box-a", 200, &body, &base_rows, "digest-v2", 1_700_000_900));
        }
        let uncached_us = t_uncached.elapsed().as_micros() as f64 / f64::from(iters);

        let memo_iters = 500u32;
        let t_memo = std::time::Instant::now();
        for _ in 0..memo_iters {
            assert!(apply_home_get("link-home", "box-a", 200, &body, &base_rows, "digest-v2", 1_700_000_960));
        }
        let memo_us = t_memo.elapsed().as_micros() as f64 / f64::from(memo_iters);
        eprintln!(
            "PERF_REGISTRY_HOME_GET (3 machines, 300 projects, 900 threads, {} KB JSON): uncached_parse_merge={uncached_us:.1}us -> memo_skip={memo_us:.1}us ({:.1}x)",
            body.len() / 1024,
            uncached_us / memo_us.max(0.1)
        );
    }
}
