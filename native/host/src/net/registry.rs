//! The project registry (docs/ALWAYS-ON.md section 5, D7): the uberbot's home keeps every machine's projects and threads, so a machine that is
//! off still shows them and the uberbot still knows where a project lives.
//!
//! Each hub, every minute (`tick`, from `mirror::watch_origins`, which also runs when a link comes up), works out its own rows (`rows_of`:
//! project key, name, origin, id, folder; each thread's id, title, status word, activity) and sends them to the home when they changed or ten
//! minutes went by (`registry.put` over the signed far link; the home is `home.at`'s link when another machine holds
//! it, else this hub keeps the registry itself). It reads the merged list back (`registry.get`) into `cached`, which `present::merged` folds in.
//!
//! On the home a machine's rows are one SettingSet `registry.m.<machine>` (JSON), listed in `registry.index`: events in the home's log, so the
//! registry moves with `home.move` (the home's own rows are written there less often than they change: `put_own`). Nothing is rewritten: keys are computed from each machine's origin when it sends its rows.
use crate::hub::Hub;
use crate::present::merged::{RegMachine, RegProject, RegThread};
use crate::state::{State, Turn};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, Mutex, OnceLock, RwLock}};

fn slot() -> &'static RwLock<(Arc<Vec<RegProject>>, u64)> {
    static S: OnceLock<RwLock<(Arc<Vec<RegProject>>, u64)>> = OnceLock::new();
    S.get_or_init(|| RwLock::new((Arc::new(Vec::new()), 0)))
}
static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn remote_fp_cache() -> &'static Mutex<HashMap<String, (u64, u64)>> {
    static C: OnceLock<Mutex<HashMap<String, (u64, u64)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Deterministic 64-bit fingerprint of all registry entries whose `machine != here`.
/// `present::merged` skips `c.machine == here`, so updates that only touch `here`'s own
/// `registry.m.<here>` leave this fingerprint unchanged and avoid busting `JoinKey`,
/// `WorldKey`, `SidebarSectionsKey`, and `FarPushFp`.
pub fn remote_fingerprint_of(reg: &[RegProject], here: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in reg {
        let has_remote_m = p.machines.iter().any(|c| c.machine != here);
        let has_remote_t = p.threads.iter().any(|t| t.machine != here);
        if !has_remote_m && !has_remote_t {
            continue;
        }
        0u8.hash(&mut h);
        p.key.hash(&mut h);
        p.name.hash(&mut h);
        p.origin.hash(&mut h);
        for c in &p.machines {
            if c.machine == here { continue; }
            1u8.hash(&mut h);
            c.machine.hash(&mut h);
            c.id.hash(&mut h);
            c.folder.hash(&mut h);
            c.seen.hash(&mut h);
        }
        for t in &p.threads {
            if t.machine == here { continue; }
            2u8.hash(&mut h);
            t.machine.hash(&mut h);
            t.id.hash(&mut h);
            t.title.hash(&mut h);
            t.status.hash(&mut h);
            t.activity.hash(&mut h);
            t.pinned.hash(&mut h);
        }
    }
    h.finish()
}

/// Cached O(1) remote-only registry fingerprint for `here` (ignores entries where `machine == here`).
pub fn remote_fingerprint(here: &str) -> u64 {
    let gen = GEN.load(std::sync::atomic::Ordering::Acquire);
    {
        let c = remote_fp_cache().lock().unwrap();
        if let Some(&(g, fp)) = c.get(here) {
            if g == gen {
                return fp;
            }
        }
    }
    let (reg, snap_gen) = {
        let g = slot().read().unwrap();
        (Arc::clone(&g.0), g.1)
    };
    let fp = remote_fingerprint_of(&reg, here);
    let mut c = remote_fp_cache().lock().unwrap();
    if c.len() >= 64 && !c.contains_key(here) {
        c.clear();
    }
    c.insert(here.to_string(), (snap_gen, fp));
    fp
}

/// Monotonic generation bumped whenever the cached registry changes.
#[cfg(test)]
pub fn generation() -> u64 { GEN.load(std::sync::atomic::Ordering::Acquire) }
/// The merged registry as the home last sent it (empty before the first sync).
pub fn cached() -> Vec<RegProject> { (*slot().read().unwrap().0).clone() }
/// Shared `Arc` to the cached registry (avoids cloning the `Vec<RegProject>` on every view update).
pub fn cached_arc() -> Arc<Vec<RegProject>> { Arc::clone(&slot().read().unwrap().0) }
/// Replace the cached copy (after a sync with the home). Returns `true` only when the
/// merged registry actually changed, preserving the `Arc` identity (and downstream `JoinKey` /
/// `WorldKey` / `SidebarSnapCache` hits) on unchanged periodic syncs.
pub fn set_cached(v: Vec<RegProject>) -> bool {
    {
        let cur = slot().read().unwrap();
        if *cur.0 == v {
            return false;
        }
    }
    let mut g = slot().write().unwrap();
    if *g.0 == v {
        return false;
    }
    let next_gen = g.1.wrapping_add(1);
    *g = (Arc::new(v), next_gen);
    GEN.store(next_gen, std::sync::atomic::Ordering::Release);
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
    { let mut o = own().lock().unwrap(); if o.get(&hub.cfg.home).is_some_and(|o| o.rows["machine"] == machine) { o.remove(&hub.cfg.home); } }
    let mut ix = index(hub).await;
    if ix.iter().any(|m| m == machine) {
        ix.retain(|m| m != machine);
        let now = crate::hub::now_ms() / 1000;
        let _ = hub.commit_many(&[json!({"$":"SettingSet","key":key_of(machine),"value":"","at":now}), json!({"$":"SettingSet","key":"registry.index","value":json!(ix).to_string(),"at":now})]).await;
    }
    set_cached(merge(&with_received(all(hub).await)));
}
/// Every machine's rows the home holds: from its log, this machine's own as `put_own` last had them when those are newer.
pub async fn all(hub: &Hub) -> Vec<Value> {
    let own_snap: Option<(String, Arc<Value>, u64)> = own().lock().unwrap().get(&hub.cfg.home).map(|o| {
        (o.machine.clone(), Arc::clone(&o.rows), o.rows["seen"].as_u64().unwrap_or(0))
    });
    let raw_entries: Vec<(String, String)> = if let Some(pol) = crate::statehost::policy_of(hub) {
        pol.with_state(|st| {
            let ix: Vec<String> = st.settings.get("registry.index")
                .and_then(|v| serde_json::from_str(v).ok())
                .unwrap_or_default();
            let mut out = Vec::with_capacity(ix.len());
            for m in ix {
                if let Some((ref om, _, _)) = own_snap {
                    if *om == m {
                        // Still check whether the key exists in settings (skip cloning/parsing 70 KB when own is present).
                        if st.settings.contains_key(&key_of(&m)) {
                            out.push((m, String::new()));
                        }
                        continue;
                    }
                }
                if let Some(s) = st.settings.get(&key_of(&m)) {
                    out.push((m, s.clone()));
                }
            }
            out
        }).unwrap_or_default()
    } else {
        let mut out = Vec::new();
        for m in index(hub).await {
            if let Some(s) = hub.setting(&key_of(&m)).await {
                out.push((m, s));
            }
        }
        out
    };
    let mut v = Vec::with_capacity(raw_entries.len());
    for (m, raw) in raw_entries {
        if raw.is_empty() {
            if let Some((ref om, ref orows, _)) = own_snap {
                if *om == m {
                    v.push((**orows).clone());
                    continue;
                }
            }
            continue;
        }
        if let Ok(mut r) = serde_json::from_str::<Value>(&raw) {
            if let Some((ref om, ref orows, oseen)) = own_snap {
                if r["machine"] == om.as_str() && oseen > r["seen"].as_u64().unwrap_or(0) {
                    r = (**orows).clone();
                }
            }
            v.push(r);
        }
    }
    v
}
/// This hub's own rows, kept on the home: the last ones, and the ones the log has.
struct Own { machine: String, rows: Arc<Value>, logged_projects: Value, logged_seen: u64 }
fn own() -> &'static Mutex<HashMap<std::path::PathBuf, Own>> { static O: OnceLock<Mutex<HashMap<std::path::PathBuf, Own>>> = OnceLock::new(); O.get_or_init(Default::default) }
/// Keep this hub's own rows. A thread's status or activity changes every minute while anything runs, and the whole list went into the log each
/// time (70 KB and more). Here the hub works these rows out again within a minute of any start, and every reader asks `all`, so the log takes them
/// only when the projects changed or every ten minutes, and before a home move (`flush`).
async fn put_own(hub: &Hub, rows: &Value, digest: &str) -> Result<(), String> {
    let seen = rows["seen"].as_u64().unwrap_or(0);
    let machine = rows["machine"].as_str().unwrap_or("");
    if let Some(o) = own().lock().unwrap().get_mut(&hub.cfg.home) {
        if o.machine == machine && o.logged_projects == rows["projects"] && seen < o.logged_seen.saturating_add(AGAIN) {
            o.rows = Arc::new(rows.clone());
            return Ok(());
        }
    }
    put_with_digest(hub, rows, Some(digest)).await?;
    own().lock().unwrap().insert(hub.cfg.home.clone(), Own {
        machine: machine.to_string(),
        rows: Arc::new(rows.clone()),
        logged_projects: rows["projects"].clone(),
        logged_seen: seen,
    });
    Ok(())
}
/// Writes this hub's own rows to its log when it holds newer ones: a home move carries the log, not what is in memory.
pub async fn flush(hub: &Hub) {
    let Some((rows, logged)) = own().lock().unwrap().get(&hub.cfg.home).map(|o| (Arc::clone(&o.rows), o.logged_seen)) else { return };
    if rows["seen"].as_u64().unwrap_or(0) <= logged || put(hub, &rows).await.is_err() { return }
    if let Some(o) = own().lock().unwrap().get_mut(&hub.cfg.home) { o.logged_seen = o.logged_seen.max(rows["seen"].as_u64().unwrap_or(0)) }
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
/// Minimum interval (s) between local `registry.m.<here>` commits when only thread `activity` timestamps changed.
const ACTIVITY_THROTTLE: u64 = super::quiet::Poll::Projects.interval();
struct Sha256Writer(sha2::Sha256);
impl Sha256Writer {
    #[inline]
    fn new() -> Self {
        use sha2::Digest;
        Self(sha2::Sha256::new())
    }
    #[inline]
    fn finish_hex(self) -> String {
        use sha2::Digest;
        let d = self.0.finalize();
        let mut s = String::with_capacity(64);
        for b in d {
            use std::fmt::Write;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    }
}
impl std::io::Write for Sha256Writer {
    #[inline]
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        self.0.update(buf);
        Ok(buf.len())
    }
    #[inline]
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

/// Zero-allocation SHA-256 hex digest of compact JSON serialization of `v`, byte-identical to `super::quiet::digest(v)`.
fn stream_digest<T: serde::Serialize>(v: &T) -> String {
    let mut w = Sha256Writer::new();
    let _ = serde_json::to_writer(&mut w, v);
    w.finish_hex()
}

struct StructuralThreadSer<'a>(&'a serde_json::Map<String, Value>);
impl serde::Serialize for StructuralThreadSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = serializer.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            if k == "activity" {
                m.serialize_entry(k, &0u64)?;
            } else {
                m.serialize_entry(k, v)?;
            }
        }
        m.end()
    }
}

struct StructuralThreadsSer<'a>(&'a [Value]);
impl serde::Serialize for StructuralThreadsSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for item in self.0 {
            if let Some(obj) = item.as_object() {
                seq.serialize_element(&StructuralThreadSer(obj))?;
            } else {
                seq.serialize_element(item)?;
            }
        }
        seq.end()
    }
}

struct StructuralRowsSer<'a>(&'a serde_json::Map<String, Value>);
impl serde::Serialize for StructuralRowsSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = serializer.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            if k == "seen" {
                m.serialize_entry(k, &0u64)?;
            } else if k == "threads" {
                if let Some(arr) = v.as_array() {
                    m.serialize_entry(k, &StructuralThreadsSer(arr))?;
                } else {
                    m.serialize_entry(k, v)?;
                }
            } else {
                m.serialize_entry(k, v)?;
            }
        }
        m.end()
    }
}

/// Digest of `base_rows` ignoring thread `activity` timestamps (structural projects/threads/titles/statuses/pinned).
/// Streams directly into SHA-256 without cloning `base_rows` or allocating an intermediate JSON string.
fn structural_digest_of(base_rows: &Value) -> String {
    if let Some(obj) = base_rows.as_object() {
        let has_seen = obj.contains_key("seen");
        let threads_ok = obj.get("threads").and_then(Value::as_array).map_or(true, |arr| {
            arr.iter().all(|t| t.as_object().is_some_and(|m| m.contains_key("activity")))
        });
        if has_seen && threads_ok {
            return stream_digest(&StructuralRowsSer(obj));
        }
    }
    let mut r = base_rows.clone();
    r["seen"] = json!(0);
    if let Some(arr) = r["threads"].as_array_mut() {
        for t in arr {
            t["activity"] = json!(0);
        }
    }
    super::quiet::digest(&r)
}
/// What was last sent, where: (the home's link, "" this hub; the rows' digest, structural digest, when).
fn last() -> &'static Mutex<HashMap<String, (String, String, u64)>> { static L: OnceLock<Mutex<HashMap<String, (String, String, u64)>>> = OnceLock::new(); L.get_or_init(Default::default) }
fn due(dest: &str, digest: &str, now: u64) -> bool { last().lock().unwrap().get(dest).map_or(true, |(d, _, at)| d != digest || now < *at || now - *at >= AGAIN) }
fn due_local(digest: &str, structural_digest: &str, now: u64) -> bool {
    last().lock().unwrap().get("").map_or(true, |(d, sd, at)| {
        if now < *at || sd != structural_digest {
            true
        } else if d != digest {
            now - *at >= ACTIVITY_THROTTLE
        } else {
            now - *at >= AGAIN
        }
    })
}
fn sent(dest: &str, digest: &str, structural_digest: &str, now: u64) { last().lock().unwrap().insert(dest.to_string(), (digest.to_string(), structural_digest.to_string(), now)); }
struct RowsCache {
    machine: String,
    state_id: u64,
    registry_rev: u64,
    roots_gen: u64,
    /// `rows_of` computed with `seen: 0`.
    base_rows: Arc<Value>,
    /// `super::quiet::digest(&base_rows)`.
    digest: Arc<String>,
    /// `structural_digest_of(&base_rows)` (ignores thread `activity` timestamps).
    structural_digest: Arc<String>,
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
) -> Option<(Arc<Value>, Arc<String>, Arc<String>, (u64, u64), (u64, u64), Option<(u64, u64)>)> {
    let roots_gen = crate::mirror::roots_cache_gen();
    let cached = {
        let g = cache.lock().unwrap();
        g.as_ref()
            .filter(|c| c.machine == machine && c.roots_gen == roots_gen)
            .map(|c| ((c.state_id, c.registry_rev), Arc::clone(&c.base_rows), Arc::clone(&c.digest), Arc::clone(&c.structural_digest), c.local_synced_settings_rev))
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
        let (key, base_rows, digest, structural_digest, local_synced_settings_rev) = cached.unwrap();
        return Some((base_rows, digest, structural_digest, key, settings_key, local_synced_settings_rev));
    };

    let root_map = {
        prof!("net.registry.roots.wait");
        crate::mirror::origins_and_rels_of_roots_async(roots).await
    };
    prof!("net.registry.tick");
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
    let digest = Arc::new(stream_digest(&base_rows));
    let structural_digest = Arc::new(structural_digest_of(&base_rows));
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
                structural_digest: Arc::clone(&structural_digest),
                local_synced_settings_rev: prev_synced,
            });
        }
        prev_synced
    };
    Some((base_rows, digest, structural_digest, final_key, final_settings_key, prev_synced))
}

async fn cached_rows(machine: &str) -> Option<(Arc<Value>, Arc<String>, Arc<String>, (u64, u64), (u64, u64), Option<(u64, u64)>)> {
    let policies = crate::statehost::policies()?;
    cached_rows_with(rows_cache(), policies.as_ref(), machine).await
}

async fn send_rows(
    hub: &Arc<Hub>,
    link: &str,
    machine: &str,
    base_rows: &Value,
    digest: &str,
    structural_digest: &str,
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
            sent(link, digest, structural_digest, now);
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
        sent(link, digest, structural_digest, now)
    }
}

/// Send this hub's rows to the home (when they changed, or ten minutes went by) and read the merged list back. Best effort: a home that does
/// not answer leaves the last list in place.
pub async fn tick(hub: &Arc<Hub>, machine: &str) {
    if machine.is_empty() { return }
    let now = crate::hub::now_ms() / 1000;
    let Some((base_rows, digest, structural_digest, state_key, settings_key, local_synced_settings_rev)) =
        cached_rows(machine).await else { return };
    let home = home_link(hub).await;
    // Lazily construct `{"rows": rows_with_seen}` at most once per tick and share it across local `put` and peer `send_rows`.
    let full_payload: OnceLock<Value> = OnceLock::new();
    match &home {
        None => {
            let mut wrote_local = false;
            if due_local(&digest, &structural_digest, now) {
                let payload = full_payload.get_or_init(|| {
                    let mut rows = (*base_rows).clone();
                    rows["seen"] = json!(now);
                    json!({"rows": rows})
                });
                if put_own(hub, &payload["rows"], &digest).await.is_ok() {
                    sent("", &digest, &structural_digest, now);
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
            send_rows(hub, link, machine, &base_rows, &digest, &structural_digest, now, &full_payload).await;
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
            send_rows(hub, link, machine, &base_rows, &digest, &structural_digest, now, &full_payload)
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
        const SSH: &str = "ssh -o BatchMode=yes";
        let idle = crate::files::git::idle_env(&home.to_string_lossy(), Some(SSH)).await; // it ends when nothing moves any more
        let mut done = false; let mut why = String::new();
        for url in [format!("git@{host}:{path}.git"), format!("https://{origin}.git")] {
            let o = crate::proc::tokio_cmd(crate::proc::Kind::Net, "git").args(["clone", "--", &url]).arg(&dir).env("GIT_TERMINAL_PROMPT", "0").env("GIT_SSH_COMMAND", SSH).envs(idle.iter().map(|(k, v)| (*k, v.as_str()))).output().await.map_err(|e| e.to_string())?;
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
    m.shown(|far| crate::statehost::policies()?.with_state(|st| crate::present::merged::merged_of(st, far, m, |list| {
        let p = list.iter().find(|p| p.key == word.trim()).or_else(|| list.iter().find(|p| names(p, word)))?;
        let (machine, id) = p.ids.iter().find(|(mach, _)| mach.is_empty()).or_else(|| p.ids.iter().find(|(_, id)| id.contains('~')))?;
        Some(if machine.is_empty() { (String::new(), id.clone()) } else { let (l, i) = id.split_once('~')?; (l.to_string(), i.to_string()) })
    })).flatten())
}
/// The key of one of this machine's projects (its normalized remote and folder): what the same project is called on every machine that has it.
pub fn key_of_local(_hub: &Hub, id: &str) -> Option<String> {
    crate::statehost::policies()?.with_state(|st| crate::present::merged::merged_projects(st, &[], &|_| false, &|_| String::new(), "", &[]).into_iter().find(|p| p.here.as_deref() == Some(id)).map(|p| p.key.into_owned())).flatten()
}
/// This machine's project a launch names by key or remote (the local half of `resolve`, for agents/launch.rs).
pub fn local_id(word: &str) -> Option<String> {
    crate::statehost::policies()?.with_state(|st| crate::present::merged::merged_projects(st, &[], &|_| false, &|_| String::new(), "", &[]).into_iter().find(|p| names(p, word)).and_then(|p| p.here.map(std::borrow::Cow::into_owned))).flatten()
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
pub(crate) use tests::run_cache_test_alone;

#[cfg(test)]
mod tests {
    use super::*;
    /// These tests count exact projects or cache hits. Other hubs can populate
    /// received() even before a serial test starts, or invalidate sidebar caches
    /// during the test. Give each measurement a fresh process.
    pub(crate) fn run_cache_test_alone(name: &str) -> bool {
        const CHILD: &str = "BP_CACHE_TEST_ALONE";
        if std::env::var(CHILD).as_deref() == Ok(name) { return false; }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--test-threads=1", "--nocapture"])
            .env(CHILD, name).output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success() && stdout.contains("1 passed;"), "{name}:\n{stdout}\n{stderr}");
        eprint!("{stderr}");
        true
    }

    fn st(evs: &[Value]) -> State { let mut s = State::new(); s.lean = true; for e in evs { s.apply(e); } s }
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

    #[test]
    fn apply_home_get_is_memoized() {
        if run_cache_test_alone("net::registry::tests::apply_home_get_is_memoized") { return; }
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

        // `received`, its generation and `cached` are the process's: another test's announce moves them, so a repeat counts only when none came between.
        let moves = || RECEIVED_GEN.load(std::sync::atomic::Ordering::Relaxed);
        let repeat_skips = |now: u64| loop {
            let before = moves();
            apply_home_get("link-home", "box-a", 200, &body, &base_rows, digest, now);
            let skipped = apply_home_get("link-home", "box-a", 200, &body, &base_rows, digest, now + 60);
            if moves() == before { return skipped }
        };

        // 1. Cold call parses & updates cached; second identical call skips via memo.
        assert!((0..50).any(|_| {
            *home_get_memo().lock().unwrap() = None;
            assert!(!apply_home_get("link-home", "box-a", 200, &body, &base_rows, digest, 1_700_000_600));
            cached().iter().filter(|p| p.key.starts_with("github.com/org/repo-")).count() == 100
        }));
        assert!(repeat_skips(1_700_000_600));

        // 2. Bumping RECEIVED_GEN or changing digest invalidates memo and re-parses.
        RECEIVED_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(!apply_home_get("link-home", "box-a", 200, &body, &base_rows, digest, 1_700_000_720));
        assert!(repeat_skips(1_700_000_720));
        assert!(!apply_home_get("link-home", "box-a", 200, &body, &base_rows, "digest-v2", 1_700_000_840));
    }

    #[tokio::test]
    async fn own_rows_reach_every_reader_each_minute_and_the_log_every_ten() {
        let d = crate::plat::tmp::dir("registry-own");
        let cfg = crate::hub::Cfg { home: d.to_path_buf(), version: "0.18.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let lines = || { let s = &hub.store; s.range(0, s.len()).unwrap().iter().filter(|l| l.contains("registry.m.desk")).count() };
        let rows = |now: u64, status: &str, projects: &[&str]| json!({"machine":"desk","seen":now,"projects":projects.iter().map(|p| json!({"key":p,"id":p})).collect::<Vec<_>>(),
            "threads":[{"key":"p1","id":"t1","title":"T","status":status,"activity":now,"pinned":false}]});
        let put = |r: Value| { let hub = hub.clone(); async move { let g = rows_digest(&r); put_own(&hub, &r, &g).await.unwrap() } };
        // nine minutes of a thread that works and stops: one line, and every reader (`registry.get`, the cached list) has each change
        for m in 0..10u64 {
            let r = rows(1000 + m * 60, if m % 2 == 0 { "running" } else { "needs" }, &["p1"]);
            put(r.clone()).await;
            assert_eq!(all(&hub).await, vec![r.clone()], "minute {m}");
            assert_eq!(serve(&hub, "L1", "registry.get", &json!({})).await["machines"], json!([r]), "minute {m}");
        }
        assert_eq!(lines(), 1);
        put(rows(1600, "running", &["p1"])).await; assert_eq!(lines(), 2, "ten minutes went by");
        put(rows(1660, "running", &["p1", "p2"])).await; assert_eq!(lines(), 3, "a project came: written at once");
        // a home move carries the log: it has the last rows, once
        let last = rows(1720, "failed", &["p1", "p2"]); put(last.clone()).await; assert_eq!(lines(), 3);
        flush(&hub).await; flush(&hub).await; assert_eq!(lines(), 4);
        assert_eq!(serde_json::from_str::<Value>(&hub.setting("registry.m.desk").await.unwrap()).unwrap(), last);
        // a restart has the log's rows until its first round, which writes what changed
        put(rows(1780, "idle", &["p1", "p2"])).await; own().lock().unwrap().remove(&hub.cfg.home); put_cache().lock().unwrap().remove(&(hub.cfg.home.clone(), "desk".into()));
        assert_eq!(all(&hub).await, vec![last]);
        put(rows(1840, "idle", &["p1", "p2"])).await; assert_eq!(lines(), 5);
        // newer rows of this name in the log (the home moved back) win over older ones in memory
        let back = rows(5000, "done", &["p1"]); hub.commit(&json!({"$":"SettingSet","key":"registry.m.desk","value":back.to_string(),"at":1})).await.unwrap();
        assert_eq!(all(&hub).await, vec![back]);
        // another machine's rows are written each time they change, as before: it may be off by the next minute
        for m in 0..3u64 { put_with_digest(&hub, &json!({"machine":"lap","seen":1000+m*60,"projects":[],"threads":[{"id":"t","activity":m}]}), None).await.unwrap(); }
        assert_eq!(hub.store.range(0, hub.store.len()).unwrap().iter().filter(|l| l.contains("registry.m.lap")).count(), 3);
    }

    #[test]
    fn remote_fingerprint_ignores_here_only_updates_and_preserves_cached() {
        let mk = |desk_seen: u64, desk_act: u64, lap_act: u64| {
            vec![RegProject {
                key: "github.com/o/bp".into(),
                name: "Backplane".into(),
                origin: "github.com/o/bp".into(),
                machines: vec![
                    RegMachine { machine: "desktop".into(), id: "p1".into(), folder: "/home/user/bp".into(), seen: desk_seen },
                    RegMachine { machine: "laptop".into(), id: "p9".into(), folder: "/Users/user/bp".into(), seen: 1000 },
                ],
                threads: vec![
                    RegThread { machine: "desktop".into(), id: "desktop~t1".into(), title: "Local".into(), status: "running".into(), activity: desk_act, pinned: false },
                    RegThread { machine: "laptop".into(), id: "laptop~t9".into(), title: "Remote".into(), status: "idle".into(), activity: lap_act, pinned: false },
                ],
            }]
        };
        let r1 = mk(1000, 1000, 900);
        let r2 = mk(1014, 1014, 900); // only `desktop` (`here`) changed
        let r3 = mk(1014, 1014, 950); // `laptop` (remote) changed

        let fp1 = remote_fingerprint_of(&r1, "desktop");
        let fp2 = remote_fingerprint_of(&r2, "desktop");
        let fp3 = remote_fingerprint_of(&r3, "desktop");
        assert_eq!(fp1, fp2, "here-only registry updates must not change remote_fingerprint");
        assert_ne!(fp1, fp3, "remote machine update must change remote_fingerprint");
        // From laptop's perspective, desktop IS remote, so r1 != r2.
        assert_ne!(remote_fingerprint_of(&r1, "laptop"), remote_fingerprint_of(&r2, "laptop"));

        // Verify global `set_cached` + `remote_fingerprint` + `cached()` integration.
        set_cached(r1.clone());
        let g1 = generation();
        let gfp1 = remote_fingerprint("desktop");
        assert!(set_cached(r2.clone()));
        assert_ne!(generation(), g1, "global generation still advances on local update");
        assert_eq!(remote_fingerprint("desktop"), gfp1, "cached remote_fingerprint stays identical on here-only update");
        // `cached()` still returns ALL machines including `desktop` with updated seen/activity.
        let all_now = cached();
        assert_eq!(all_now[0].machines.len(), 2);
        assert_eq!(all_now[0].machines[0].seen, 1014);
        assert!(set_cached(r3));
        assert_ne!(remote_fingerprint("desktop"), gfp1, "remote update changes cached remote_fingerprint");
    }

    #[test]
    fn r128_project_refresh_after_setback() {
        sent("clock-peer", "a", "s", 90_000);
        assert!(!due("clock-peer", "a", 90_001));
        assert!(due("clock-peer", "a", 3600));
    }

    #[test]
    fn due_local_throttles_activity_only_writes() {
        let mk_rows = |act: u64, status: &str| {
            json!({
                "machine": "desktop",
                "seen": 0,
                "projects": [{"key": "github.com/o/bp", "name": "bp", "origin": "github.com/o/bp", "id": "p1", "folder": "/p1"}],
                "threads": [{"key": "github.com/o/bp", "id": "t1", "title": "Work", "status": status, "activity": act, "pinned": false}]
            })
        };
        let r1 = mk_rows(1000, "running");
        let d1 = crate::net::quiet::digest(&r1);
        let sd1 = structural_digest_of(&r1);
        sent("", &d1, &sd1, 1000);
        assert!(due_local(&d1, &sd1, 820));

        // Only activity moved after 14s: throttled until ACTIVITY_THROTTLE (60s).
        let r2 = mk_rows(1014, "running");
        let d2 = crate::net::quiet::digest(&r2);
        let sd2 = structural_digest_of(&r2);
        assert_ne!(d1, d2);
        assert_eq!(sd1, sd2);
        assert!(!due_local(&d2, &sd2, 1014), "activity-only update at +14s should be throttled");
        assert!(due_local(&d2, &sd2, 1000 + ACTIVITY_THROTTLE), "activity-only update at +60s should be due");

        // Structural change (status changed from running -> needs) at +5s: immediately due!
        let r3 = mk_rows(1005, "needs");
        let d3 = crate::net::quiet::digest(&r3);
        let sd3 = structural_digest_of(&r3);
        assert_ne!(sd1, sd3);
        assert!(due_local(&d3, &sd3, 1005), "structural change must be immediately due");
    }

    #[test]
    fn structural_digest_streaming_matches_clone_reference() {
        let clone_ref = |base_rows: &Value| -> String {
            let mut r = base_rows.clone();
            r["seen"] = json!(0);
            if let Some(arr) = r["threads"].as_array_mut() {
                for t in arr {
                    t["activity"] = json!(0);
                }
            }
            crate::net::quiet::digest(&r)
        };
        let projects: Vec<Value> = (0..20).map(|i| json!({
            "key": format!("github.com/org/repo-{i}"),
            "name": format!("Repo {i}"),
            "origin": format!("github.com/org/repo-{i}"),
            "id": format!("p{i}"),
            "folder": format!("/home/user/repo-{i}"),
        })).collect();
        let threads: Vec<Value> = (0..300).map(|i| json!({
            "key": format!("github.com/org/repo-{}", i % 20),
            "id": format!("t{i:04}"),
            "title": format!("Thread title with \"quotes\" and unicode 🚀 #{i}"),
            "status": if i % 5 == 0 { "running" } else { "idle" },
            "activity": 1_780_000_000u64 + i as u64 * 17,
            "pinned": i % 11 == 0,
        })).collect();
        let rows = json!({"machine": "desktop", "seen": 1_780_009_999u64, "projects": projects, "threads": threads});

        assert_eq!(stream_digest(&rows), crate::net::quiet::digest(&rows), "stream_digest must match quiet::digest byte-for-byte");
        assert_eq!(structural_digest_of(&rows), clone_ref(&rows), "streaming structural_digest_of must match clone-and-mutate reference");

        // Edge case: missing `seen` or `activity` falls back cleanly and still matches reference.
        let edge = json!({"machine": "desktop", "projects": [], "threads": [{"id": "t1", "title": "x"}]});
        assert_eq!(structural_digest_of(&edge), clone_ref(&edge));
    }

    #[test]
    #[ignore]
    fn bench_registry_structural_digest() {
        let projects: Vec<Value> = (0..20).map(|i| json!({
            "key": format!("github.com/org/repo-{i}"),
            "name": format!("Repo {i}"),
            "origin": format!("github.com/org/repo-{i}"),
            "id": format!("p{i}"),
            "folder": format!("/home/user/repo-{i}"),
        })).collect();
        let threads: Vec<Value> = (0..300).map(|i| json!({
            "key": format!("github.com/org/repo-{}", i % 20),
            "id": format!("t{i:04}"),
            "title": format!("Thread title for benchmark #{i}"),
            "status": "idle",
            "activity": 1_780_000_000u64 + i as u64,
            "pinned": false,
        })).collect();
        let rows = json!({"machine": "desktop", "seen": 0, "projects": projects, "threads": threads});
        let iters = 500usize;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let mut r = rows.clone();
            r["seen"] = json!(0);
            if let Some(arr) = r["threads"].as_array_mut() {
                for t in arr { t["activity"] = json!(0); }
            }
            let d1 = crate::net::quiet::digest(&rows);
            let d2 = crate::net::quiet::digest(&r);
            std::hint::black_box((d1, d2));
        }
        let before_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let d1 = stream_digest(&rows);
            let d2 = structural_digest_of(&rows);
            std::hint::black_box((d1, d2));
        }
        let after_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!(
            "BENCH net.registry digest+structural_digest (300 threads): before={before_us:.1}us after={after_us:.1}us ({:.2}x)",
            before_us / after_us.max(0.001),
        );
    }
}
