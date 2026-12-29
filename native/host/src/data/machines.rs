//! Your machines on a phone (docs/PHONE-DATA.md, "Your machines"): the linked machines' projects and threads in the same lists as this hub's own, from the
//! display-only mirrors (`Hub::mirrors().shown`, never the policy state). The decisions are here and pure (the apps hold none): which machine is picked,
//! which of a linked machine's projects is the same repository as one of this hub's (`present::screen::unified_of`, as the desktop sidebar), the rows with
//! their machine marks, the switcher's chips and where a new thread can start. One list over machines is ordered by recency, newest first.
use crate::present::screen::{machine_switch, new_on, Unified};
use crate::state::{State, Turn};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

pub type Far<'a> = [(String, &'a State)];

/// What the switcher has chosen: "" every machine, "@here" this one, or a shown machine's name (a name that is not shown any more is every machine again).
pub fn pick_of(want: &str, far: &Far) -> String {
    if want == "@here" || far.iter().any(|(n, _)| n == want) { want.to_string() } else { String::new() }
}
/// The machines a pick shows linked threads of.
pub fn shown_far<'a, 'b>(far: &'b Far<'a>, pick: &str) -> Vec<&'b (String, &'a State)> { far.iter().filter(|(n, _)| pick.is_empty() || n == pick).collect() }
/// Whether this machine's own rows show.
pub fn here_on(pick: &str) -> bool { pick.is_empty() || pick == "@here" }

/// The switcher chips (`{value,label,on,away,hint}`, the desktop's `machine_switch`): empty with no linked machine, so a phone draws none.
pub fn chips(far: &Far, un: &Unified, pick: &str) -> Value { if far.is_empty() { json!([]) } else { machine_switch(far, un, pick) } }


fn setting<'a>(st: &'a State, k: &str) -> &'a str { st.settings.get(k).map(String::as_str).unwrap_or("") }
use super::ms;

/// A linked machine's thread as the list rows have it. `project` is the id the phone files it under (this hub's project when the repository is one).
pub fn thread_json(id: &str, st: &State, project: &str, mark: &Value, preview: &str) -> Option<Value> {
    let t = st.threads.get(id).filter(|t| !t.deleted)?;
    let sig = crate::signal::of_thread_ref(st, id, t);
    thread_json_with_signal(id, st, t, project, mark, preview, Some(sig))
}


fn thread_json_with_signal(id: &str, st: &State, t: &crate::state::Thread, project: &str, mark: &Value, preview: &str, sig: Option<u8>) -> Option<Value> {
    let waiting = st.asks.values().filter(|(th, open)| *open && th == id).count() as u64;
    let state = if waiting > 0 { "asking" } else { match t.turn { Turn::Running => "working", Turn::Failed => "failed", _ => "idle" } };
    let (pinned, settled, settled_at) = super::shelf_flags(t);
    // the sidebar dot's word as that machine's own state gives it (signal.rs, as data/mod.rs `thread_json` does for this hub's): a turn done reads finished there too
    let signal = sig.map_or(String::new(), |n| crate::signal::display_name_of_thread(st, n, id, t).to_string());
    let status = if !signal.is_empty() { signal.as_str() } else if waiting > 0 { "waiting" } else if t.turn == Turn::Running { "active" } else if settled { "settled" } else { "" };
    let runtime = st.runtime.get(id).cloned().unwrap_or_default();
    let mut row = json!({"id":id,"project":project,"title":t.title,"state":state,"updatedAt":ms(t.activity.max(t.created)),"pinned":pinned,"settled":settled,"settledAt":settled_at,"archived":t.archived,
        "provider":t.provider,"model":t.model,"effort":"","runtime":runtime,"chip":super::ext::chip(&t.provider, &t.model, ""),"preview":preview,"waiting":waiting,"status":status,
        "parent":setting(st, &format!("thread.parent.{id}")),"history":false,"mark":mark});
    // (the switch in Settings is this hub's: the mirror has none)
    if let Some(p) = crate::present::suggest::shown(st, id).filter(|_| crate::present::suggest::on(&super::setting_of(crate::present::suggest::ON))) { row["suggest"] = json!(p) }
    Some(row)
}

/// Per-project aggregate stats on a single far machine, computed in one O(|threads| + |asks|) pass.
#[derive(Default, Clone, Copy)]
pub(super) struct FarProjStats {
    pub count: u64,
    pub settled: u64,
    pub updated: u64,
    pub has_thread: bool,
    pub waiting: u64,
}

fn far_project_stats_owned(st: &State) -> HashMap<String, FarProjStats> {
    let mut out: HashMap<String, FarProjStats> = HashMap::with_capacity(st.projects.len());
    for (tid, t) in &st.threads {
        if t.deleted || st.run_hidden(tid) { continue }
        let entry = out.entry(t.project.clone()).or_default();
        if !t.archived {
            entry.count += 1;
            if super::shelf_flags(t).1 { entry.settled += 1; }
        }
        let ts = t.activity.max(t.created);
        if !entry.has_thread || ts > entry.updated {
            entry.updated = ts;
            entry.has_thread = true;
        }
    }
    for (th, open) in st.asks.values() {
        if !*open || st.run_hidden(th) { continue }
        if let Some(t) = st.threads.get(th) {
            if !t.deleted {
                out.entry(t.project.clone()).or_default().waiting += 1;
            }
        }
    }
    out
}

/// Exact O(1 + |live_swarm_threads| + |open_asks|) cache key for `far_project_stats_owned(st)`.
/// Covers all non-swarm mutations via `non_swarm_sidebar_rev` + `proj_sidebar_global_rev`, plus
/// live swarm thread stats and open asks (which may not bump `non_swarm_sidebar_rev`), while
/// ignoring unrelated `RoomPosted`, non-swarm `RoomSet`/`RoomDeleted`, and non-sidebar `SettingSet`.
fn far_project_stats_key(st: &State) -> (u64, u64, u64, u64) {
    use std::hash::{Hash, Hasher};
    let mut swarm_acc: u64 = 0;
    for r in st.rooms_nav.values() {
        if !r.swarm() || !r.swarm_live() { continue }
        for tid in &r.threads {
            if let Some(t) = st.threads.get(tid) {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                tid.hash(&mut h);
                t.project.hash(&mut h);
                t.deleted.hash(&mut h);
                t.archived.hash(&mut h);
                t.activity.max(t.created).hash(&mut h);
                super::shelf_flags(t).1.hash(&mut h);
                swarm_acc = swarm_acc.wrapping_add(h.finish());
            }
        }
    }
    let mut ask_acc: u64 = 0;
    let mut ask_cnt: u64 = 0;
    for (aid, (th, open)) in &st.asks {
        if !*open { continue }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        aid.hash(&mut h);
        th.hash(&mut h);
        ask_acc = ask_acc.wrapping_add(h.finish());
        ask_cnt += 1;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    swarm_acc.hash(&mut h);
    ask_cnt.hash(&mut h);
    ask_acc.hash(&mut h);
    (st.state_id.0, st.non_swarm_sidebar_rev, st.proj_sidebar_global_rev, h.finish())
}

const FAR_PROJ_STATS_CACHE_CAP: usize = 64;
static FAR_PROJ_STATS_CACHE: LazyLock<Mutex<HashMap<(u64, u64, u64, u64), Arc<HashMap<String, FarProjStats>>>>> =
    LazyLock::new(Default::default);
#[cfg(test)]
static FAR_PROJ_STATS_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
static FAR_PROJ_STATS_MISSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
pub(super) fn far_stats_cache_counts() -> (u64, u64) {
    (
        FAR_PROJ_STATS_HITS.load(std::sync::atomic::Ordering::Relaxed),
        FAR_PROJ_STATS_MISSES.load(std::sync::atomic::Ordering::Relaxed),
    )
}
#[cfg(test)]
pub(super) fn far_stats_cache_clear() {
    FAR_PROJ_STATS_CACHE.lock().unwrap().clear();
    FAR_PROJ_STATS_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    FAR_PROJ_STATS_MISSES.store(0, std::sync::atomic::Ordering::Relaxed);
}

fn far_project_stats_cached(st: &State) -> Arc<HashMap<String, FarProjStats>> {
    let key = far_project_stats_key(st);
    {
        let cache = FAR_PROJ_STATS_CACHE.lock().unwrap();
        if let Some(hit) = cache.get(&key) {
            #[cfg(test)]
            FAR_PROJ_STATS_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Arc::clone(hit);
        }
    }
    #[cfg(test)]
    FAR_PROJ_STATS_MISSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stats = Arc::new(far_project_stats_owned(st));
    let mut cache = FAR_PROJ_STATS_CACHE.lock().unwrap();
    if cache.len() >= FAR_PROJ_STATS_CACHE_CAP && !cache.contains_key(&key) {
        cache.retain(|k, _| k.0 != key.0);
        if cache.len() >= FAR_PROJ_STATS_CACHE_CAP {
            cache.clear();
        }
    }
    cache.insert(key, Arc::clone(&stats));
    stats
}

pub(super) fn far_stats_by_machine<'a>(far: &'a Far<'a>, pick: &str) -> Vec<(&'a str, &'a State, Arc<HashMap<String, FarProjStats>>)> {
    shown_far(far, pick)
        .into_iter()
        .map(|(m, st)| (m.as_str(), *st, far_project_stats_cached(st)))
        .collect()
}

fn project_json_with_stats(id: &str, st: &State, stats: FarProjStats, mark: &Value, un: &Unified, machine: &str) -> Option<Value> {
    let p = st.projects.get(id).filter(|p| !p.removed)?;
    let updated = if stats.has_thread { stats.updated } else { p.created };
    let pick = setting(st, &format!("project.pick.{id}"));
    let color = crate::present::badge::color_eff(setting(st, &format!("project.color.{id}")), pick, id).to_string();
    Some(json!({"id":id,"title":p.title,"root":p.root,"origin":"","threadCount":stats.count,"settledCount":stats.settled,"updatedAt":ms(updated),"waiting":stats.waiting,
        "icon":crate::present::badge::icon_eff(setting(st, &format!("project.icon.{id}")), pick, &p.title),"css":crate::present::badge::css_of(&color),"color":color,
        "machine":machine,"mark":mark,"newOn":new_on_far(id, machine, mark, un)}))
}

/// One of a linked machine's projects as a row of its own (not one with a project here): counts of what this machine holds, its mark, and where a new thread starts.
pub fn project_json(id: &str, st: &State, mark: &Value, un: &Unified, machine: &str) -> Option<Value> {
    let p = st.projects.get(id).filter(|p| !p.removed)?;
    let mut stats = FarProjStats::default();
    for (tid, t) in &st.threads {
        if t.project != id || t.deleted || st.run_hidden(tid) { continue }
        if !t.archived {
            stats.count += 1;
            if super::shelf_flags(t).1 { stats.settled += 1; }
        }
        let ts = t.activity.max(t.created);
        if !stats.has_thread || ts > stats.updated {
            stats.updated = ts;
            stats.has_thread = true;
        }
    }
    for (th, open) in st.asks.values() {
        if *open && !st.run_hidden(th) && st.threads.get(th).map_or(false, |t| t.project == id && !t.deleted) {
            stats.waiting += 1;
        }
    }
    let _ = p;
    project_json_with_stats(id, st, stats, mark, un, machine)
}
/// A project that is only on a linked machine starts its new threads there.
fn new_on_far(id: &str, _machine: &str, mark: &Value, _un: &Unified) -> Value {
    let short = mark["short"].as_str().unwrap_or("");
    json!([{"value":id,"label":format!("New thread on {short}"),"away":mark["away"]}])
}

/// What a linked machine holds of one of this hub's projects.
pub struct Partner { pub machine: String, pub id: String, pub count: u64, pub settled: u64, pub updated: u64, pub waiting: u64 }
/// The partners of one specific target project `target_id` across linked machines.
pub fn partners_for(far: &Far, pick: &str, join: &HashMap<String, String>, target_id: &str) -> Vec<Partner> {
    let mut out = Vec::new();
    for (m, st) in shown_far(far, pick) {
        for (fid, lid) in join {
            if lid != target_id || !st.projects.get(fid).map_or(false, |p| !p.removed) { continue }
            let ts: Vec<_> = st.threads.iter().filter(|(tid, t)| t.project == *fid && !t.deleted && !st.run_hidden(tid)).map(|(_, t)| t).collect();
            let live: Vec<_> = ts.iter().filter(|t| !t.archived).collect();
            let waiting = st.asks.values().filter(|(th, open)| *open && !st.run_hidden(th) && st.threads.get(th).map_or(false, |t| t.project == *fid && !t.deleted)).count() as u64;
            out.push(Partner {
                machine: m.clone(),
                id: fid.clone(),
                count: live.len() as u64,
                settled: live.iter().filter(|t| super::shelf_flags(t).1).count() as u64,
                updated: ms(ts.iter().map(|t| t.activity.max(t.created)).max().unwrap_or(0)),
                waiting,
            });
        }
    }
    out
}
/// The partners of this hub's projects from pre-aggregated per-machine stats (O(|join|) instead of O(|join| * |threads|)).
pub(super) fn partners_with_stats<'a>(far_stats: &[(&'a str, &'a State, Arc<HashMap<String, FarProjStats>>)], join: &HashMap<String, String>) -> HashMap<String, Vec<Partner>> {
    let mut out: HashMap<String, Vec<Partner>> = HashMap::new();
    for (m, st, stats_map) in far_stats {
        for (fid, lid) in join {
            if !st.projects.get(fid).map_or(false, |p| !p.removed) { continue }
            let stats = stats_map.get(fid.as_str()).copied().unwrap_or_default();
            out.entry(lid.clone()).or_default().push(Partner {
                machine: (*m).to_string(),
                id: fid.clone(),
                count: stats.count,
                settled: stats.settled,
                updated: ms(if stats.has_thread { stats.updated } else { 0 }),
                waiting: stats.waiting,
            });
        }
    }
    out
}
/// The partners of this hub's projects: `join` maps a linked project to this hub's.
#[allow(dead_code)]
pub fn partners(far: &Far, pick: &str, join: &HashMap<String, String>) -> HashMap<String, Vec<Partner>> {
    let far_stats = far_stats_by_machine(far, pick);
    partners_with_stats(&far_stats, join)
}
/// This hub's project row with the linked machines' share of the same repository: their threads count in it, it is as recent as the livelier of them, it says
/// "also on desktop" and offers a new thread on each machine.
pub fn join_project(row: &mut Value, ps: &[Partner], un: &Unified) {
    if ps.is_empty() { return }
    let add = |row: &mut Value, k: &str, n: u64| { row[k] = json!(row[k].as_u64().unwrap_or(0) + n) };
    let (mut marks, mut seen) = (vec![], std::collections::HashSet::new());
    for p in ps {
        add(row, "threadCount", p.count); add(row, "settledCount", p.settled); add(row, "waiting", p.waiting);
        row["updatedAt"] = json!(row["updatedAt"].as_u64().unwrap_or(0).max(p.updated));
        if seen.insert(p.machine.clone()) { marks.push(un.marks.get(&p.machine).cloned().unwrap_or_else(|| crate::mirror::mark_of(&p.machine, false))) }
    }
    let own = row["id"].as_str().unwrap_or("").to_string();
    let machine = row["machine"].as_str().unwrap_or("").to_string();
    if machine.is_empty() {
        row["newOn"] = new_on(&own, ps.iter().map(|p| (p.machine.as_str(), p.id.as_str())), un);
        row["also"] = json!(crate::sidebar::also_label(&marks));
    } else {
        // a row drawn from a linked machine's copy (none here): every machine that has it, that one first, and no single "on <machine>"
        marks.insert(0, un.marks.get(&machine).cloned().unwrap_or_else(|| crate::mirror::mark_of(&machine, false)));
        row["newOn"] = crate::present::screen::new_on_far(std::iter::once((machine.as_str(), own.as_str())).chain(ps.iter().map(|p| (p.machine.as_str(), p.id.as_str()))), un);
        row["also"] = json!(crate::sidebar::also_label(&marks).replacen("also on", "on", 1));
        if let Some(o) = row.as_object_mut() { o.remove("mark"); }
    }
    row["marks"] = json!(marks);
}

/// The merged row's fields on a projects.list row (present/merged.rs, by the id that draws it): `key`, `machines` (a chip per machine with a copy:
/// here/on/away/off, `dim`, `note` "desktop is off") and `default` (`{machine, id}`: where a new thread runs unless the person picks another).
pub fn merged_fields(row: &mut Value, un: &Unified) {
    let id = row["id"].as_str().unwrap_or("").to_string();
    let Some(r) = un.rows.get(&id) else { return };
    row["key"] = r["key"].clone(); row["machines"] = r["machineChips"].clone(); row["default"] = r["default"].clone();
    if !id.starts_with("@off:") {
        crate::present::screen::picker(row, r, un.here);
        // the apps take `newOn` entries as projects to start a thread in: a machine (or Wait for one) stays there; Clone it here and a Boat go
        // to `picker` with their `action` (an app that knows them draws them; one that does not, never sends a remote URL as a project id)
        let all: Vec<Value> = row["newOn"].as_array().cloned().unwrap_or_default();
        let (on, more): (Vec<Value>, Vec<Value>) = all.into_iter().partition(|o| matches!(o["kind"].as_str(), Some("machine") | Some("wait") | None));
        row["newOn"] = json!(on); row["picker"] = json!(more);
    }
    let off = r["off"]["threads"].as_array().map_or(0, |a| a.len()) as u64;
    if off > 0 && !id.starts_with("@off:") { row["threadCount"] = json!(row["threadCount"].as_u64().unwrap_or(0) + off) }
}
/// One offline project row from the registry (`@off:<key>`), matching `off_rows`.
pub fn off_row(un: &Unified, id: &str) -> Option<Value> {
    if !id.starts_with("@off:") { return None }
    let r = un.rows.get(id)?;
    let at = ms(r["lastActivity"].as_u64().unwrap_or(0));
    Some(json!({"id":id,"title":r["name"],"root":r["folder"],"origin":r["origin"],"threadCount":r["off"]["threads"].as_array().map_or(0, |a| a.len()),"settledCount":0,"updatedAt":at,"waiting":0,
        "icon":r["icon"],"css":r["css"],"color":r["color"],"machine":"","mark":null,"newOn":[],"off":true,"also":crate::sidebar::also_label(r["machineChips"].as_array().map(|v| v.as_slice()).unwrap_or(&[])).replacen("also on", "on", 1)}))
}
/// The projects every machine of which is off: a row each, from the registry (`@off:<key>`): no new thread there (`newOn` empty).
pub fn off_rows(un: &Unified) -> Vec<(u64, String, Value)> {
    un.rows.iter().filter(|(k, _)| k.starts_with("@off:")).map(|(k, r)| {
        let at = ms(r["lastActivity"].as_u64().unwrap_or(0));
        (at, k.clone(), json!({"id":k,"title":r["name"],"root":r["folder"],"origin":r["origin"],"threadCount":r["off"]["threads"].as_array().map_or(0, |a| a.len()),"settledCount":0,"updatedAt":at,"waiting":0,
            "icon":r["icon"],"css":r["css"],"color":r["color"],"machine":"","mark":null,"newOn":[],"off":true,"also":crate::sidebar::also_label(r["machineChips"].as_array().map(|v| v.as_slice()).unwrap_or(&[])).replacen("also on", "on", 1)}))
    }).collect()
}
/// A machine picked: the merged rows that machine has a copy of ("@here": this one). "" keeps all.
pub fn pick_rows(items: Vec<(u64, String, Value)>, pick: &str) -> Vec<(u64, String, Value)> {
    if pick.is_empty() { return items }
    let here = pick == "@here";
    items.into_iter().filter(|(_, _, v)| match v["machines"].as_array() {
        Some(c) => c.iter().any(|c| if here { c["here"] == json!(true) } else { c["name"] == json!(pick) }),
        None => if here { v["machine"].as_str().unwrap_or("").is_empty() } else { v["machine"] == json!(pick) },
    }).collect()
}

/// The linked threads to list: `(updatedAt, id)` for the machines `pick` shows, in a project (`project` here, or a linked one's own id; "" any), archived or not, settled
/// shelf or not (`want`: Some(true) only settled, Some(false) only the rest). A project of this hub also holds its partners' threads.
pub fn thread_keys(far: &Far, pick: &str, join: &HashMap<String, String>, project: &str, archived: bool, want: Option<bool>) -> Vec<(u64, String)> {
    let mut out = vec![];
    for (_, st) in shown_far(far, pick) {
        for (id, t) in &st.threads {
            if t.deleted || st.run_hidden(id) || t.archived != archived || t.project == crate::sidebar::SCRATCH || crate::sidebar::is_chats(&t.project) { continue }
            let shown = project_shown(&t.project, join);
            if !project.is_empty() && shown != project && t.project != project { continue }
            let (_, settled, at) = super::shelf_flags(t);
            if want.map_or(false, |w| w != settled) { continue }
            out.push((if want == Some(true) { at } else { ms(t.activity.max(t.created)) }, id.clone()));
        }
    }
    out
}
/// Same as `thread_keys`, bucketed by project (`project_shown` and `t.project`) in one pass for both active and settled shelves.
pub fn thread_keys_by_project(far: &Far, pick: &str, join: &HashMap<String, String>, archived: bool) -> HashMap<String, (Vec<(u64, String)>, Vec<(u64, String)>)> {
    let mut out: HashMap<String, (Vec<(u64, String)>, Vec<(u64, String)>)> = HashMap::new();
    for (_, st) in shown_far(far, pick) {
        for (id, t) in &st.threads {
            if t.deleted || st.run_hidden(id) || t.archived != archived || t.project == crate::sidebar::SCRATCH || crate::sidebar::is_chats(&t.project) { continue }
            let shown = project_shown(&t.project, join);
            let (_, settled, at) = super::shelf_flags(t);
            let key = (if settled { at } else { ms(t.activity.max(t.created)) }, id.clone());
            let push = |out: &mut HashMap<String, (Vec<(u64, String)>, Vec<(u64, String)>)>, proj: &str| {
                let entry = out.entry(proj.to_string()).or_default();
                if settled { entry.1.push(key.clone()); } else { entry.0.push(key.clone()); }
            };
            push(&mut out, &shown);
            if t.project != shown { push(&mut out, &t.project); }
        }
    }
    out
}
/// The project a linked thread is filed under: this hub's when it is the same repository, else its own.
pub fn project_shown(far_project: &str, join: &HashMap<String, String>) -> String { join.get(far_project).cloned().unwrap_or_else(|| far_project.to_string()) }

/// One linked project row by id (when not joined to a local project), matching `project_rows`.
pub fn project_row_for(far: &Far, pick: &str, join: &HashMap<String, String>, un: &Unified, id: &str) -> Option<Value> {
    if id == crate::sidebar::SCRATCH || crate::sidebar::is_chats(id) || join.contains_key(id) { return None }
    if !un.rows.is_empty() && !un.rows.contains_key(id) { return None }
    for (m, st) in shown_far(far, pick) {
        if st.projects.contains_key(id) {
            let mark = un.marks.get(m).cloned().unwrap_or_else(|| crate::mirror::mark_of(m, false));
            if let Some(v) = project_json(id, st, &mark, un, m) {
                return Some(v);
            }
        }
    }
    None
}
/// The linked project rows from pre-aggregated per-machine stats (O(|projects|) instead of O(|projects| * |threads|)).
pub(super) fn project_rows_with_stats<'a>(far_stats: &[(&'a str, &'a State, Arc<HashMap<String, FarProjStats>>)], join: &HashMap<String, String>, un: &Unified) -> Vec<(u64, String, Value)> {
    let mut out = vec![];
    for (m, st, stats_map) in far_stats {
        let mark = un.marks.get(*m).cloned().unwrap_or_else(|| crate::mirror::mark_of(m, false));
        for id in st.projects.keys() {
            if id == crate::sidebar::SCRATCH || crate::sidebar::is_chats(id) || join.contains_key(id) { continue }
            // (a copy in no merged row waits for its machine's origin, present/merged.rs: not listed until it is known)
            if !un.rows.is_empty() && !un.rows.contains_key(id) { continue }
            let stats = stats_map.get(id.as_str()).copied().unwrap_or_default();
            if let Some(v) = project_json_with_stats(id, st, stats, &mark, un, m) {
                out.push((v["updatedAt"].as_u64().unwrap_or(0), id.clone(), v));
            }
        }
    }
    out
}
/// The linked project rows to list (those with no project here to join), with the machines' share folded into this hub's rows by the caller.
#[allow(dead_code)]
pub fn project_rows(far: &Far, pick: &str, join: &HashMap<String, String>, un: &Unified) -> Vec<(u64, String, Value)> {
    let far_stats = far_stats_by_machine(far, pick);
    project_rows_with_stats(&far_stats, join, un)
}
/// The mark of the machine that holds a linked thread (its id is `<link>~<id>`): that machine's, None when no shown machine holds it.
pub fn holder<'a>(far: &'a Far, id: &str) -> Option<&'a (String, &'a State)> { far.iter().find(|(_, st)| st.threads.get(id).map_or(false, |t| !t.deleted)) }

/// (the machine's link, the thread's folder over there: its worktree, else its project's root) of a thread of a linked machine, from its mirror.
pub fn far_root(hub: &crate::hub::Hub, id: &str) -> Option<(String, String)> {
    if !is_far(id) { return None }
    hub.mirrors().shown(|far| { let (_, st) = holder(far, id)?; let t = st.threads.get(id)?;
        let root = if !t.worktree.is_empty() { t.worktree.clone() } else { st.projects.get(&t.project)?.root.clone() };
        if root.is_empty() { None } else { Some((crate::net::far::link(id), root)) } })
}
/// A viewer request's params for a thread of a linked machine: `on` names the machine so the request goes there (net/rpc.rs, `far::params_link`).
pub fn on_link(mut q: Value, thread: &str) -> Value { if is_far(thread) { q["on"] = json!(crate::net::far::link(thread)) } q }
/// The listing text of an owner's `files.dir` reply: this hub's own words (`fmEntries`), or the far Files page's (`listing`).
pub fn listing_of(res: &Value) -> &str { res["fmEntries"].as_str().filter(|t| !t.is_empty()).or_else(|| res["listing"].as_str()).unwrap_or("") }
/// The board and schematic of a project from the pcb a linked machine's `boards.list` names (`board_default`, from the project's root).
pub fn board_files(root: &str, board_default: &str) -> Value {
    let pcb = if board_default.is_empty() { String::new() } else { format!("{root}/{board_default}") };
    let stem = pcb.strip_suffix(".kicad_pcb").unwrap_or("");
    json!({"root":root,"pro":if stem.is_empty() { String::new() } else { format!("{stem}.kicad_pro") },"pcb":pcb,"sch":if stem.is_empty() { String::new() } else { format!("{stem}.kicad_sch") }})
}
/// The boards a phone's viewer offers (`viewer.files` → `boards`): the hub's own list (`boards.list`, kicad/boards.rs `pick`: paths from the root, the default
/// first), two or more, as the desktop's Boards menu lists them. A row's `pcb` and `sch` are the files its pages watch (the schematic is the one beside the
/// board); the project's own board (`default`) has none, so its pages follow the project. `project` is what the panels beside that board are of (BOM,
/// Checks, Lifecycle, Fab: the path `mgmt.watch` takes): the board's own file, so its folder's project, or the root for the project's own board; the desktop
/// asks for the file its viewer shows the same way (screens/mgmt.rs `project_for`). Empty for one board or none: no picker.
pub fn board_rows(root: &str, list: &[String], default: &str) -> Value {
    if list.len() < 2 || root.is_empty() { return json!([]) }
    Value::Array(list.iter().filter(|p| p.ends_with(".kicad_pcb") && !p.starts_with('/') && !p.split('/').any(|x| x == "..")).map(|p| {
        let own = !default.is_empty() && p == default; let stem = p.strip_suffix(".kicad_pcb").unwrap_or(p);
        json!({"label":stem,"value":p,"default":own,"pcb":if own { String::new() } else { format!("{root}/{p}") },"sch":if own { String::new() } else { format!("{root}/{stem}.kicad_sch") },"project":if own { root.to_string() } else { format!("{root}/{p}") }})
    }).collect())
}

/// Where a request about a thread or project of a linked machine goes: its `<link>~<id>` names it.
pub fn is_far(id: &str) -> bool { crate::net::far::is(id) }

