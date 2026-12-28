//! What a person needs at a glance, from one place: what runs, what waits on them and how risky saying yes is. The Live Activity, the widgets, Siri, the phone's
//! quick bar and the car all draw this (`glance.get`), so no two surfaces disagree.
//!
//! Streamer Mode is applied here, before anything leaves the hub: names and requests go out as `•••`, and nothing can be allowed from outside the app.
use super::*;
use tokio::sync::Notify;

pub(super) const HIDDEN: &str = "•••";
const RECENT: usize = 8;

/// What a tool's name means to a person. The surfaces translate these words; a name that says nothing is only "Working".
fn doing(kind: &str) -> String {
    match kind {
        "Bash" | "shell" | "BashOutput" => "Running a command",
        "Read" | "Grep" | "Glob" | "LS" | "NotebookRead" => "Reading files",
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "edit" => "Editing files",
        "Agent" | "Task" => "Running a helper",
        "WebFetch" | "WebSearch" => "Searching the web",
        k if k.contains(' ') => return plain(k, 32), // already words
        _ => "Working",
    }.into()
}
/// The tool each running thread is on, and a wake for whoever draws it.
#[derive(Default)]
pub(super) struct Live {
    pub wake: Notify,
    pub tools: Mutex<HashMap<String, String>>,
}
impl crate::api::Observer for Live {
    fn committed(&self, _: &Arc<Hub>, events: &[Value], _: u32) {
        for e in events {
            let th = e["thread"].as_str().unwrap_or_default();
            match e["$"].as_str() {
                Some("SettingSet") if e["key"] == "privacy.streamer" => (),
                Some("TurnChanged") => {
                    self.tools.lock().unwrap().remove(th);
                }
                Some("ActivityLogged") if e["tone"] == "tool" => {
                    let mut tools = self.tools.lock().unwrap();
                    if tools.len() > 1024 {
                        tools.clear()
                    }
                    tools.insert(th.into(), doing(e["kind"].as_str().unwrap_or("")));
                }
                Some("AskOpened" | "AskClosed" | "DeviceRegistered" | "DeviceDropped" | "DevicePrefs") => (),
                _ => continue,
            }
            self.wake.notify_one();
        }
    }
}

fn event_at(hub: &Hub, line: usize) -> Value {
    hub.store.get(line).ok().and_then(|l| serde_json::from_str(&l).ok()).unwrap_or(Value::Null)
}
/// The newest thing a thread said, as one plain line (a finished card's summary).
pub(super) async fn summary(hub: &Hub, thread: &str) -> String {
    let seq = hub.model().await.threads.get(thread).and_then(|t| t.recent_assistant_seqs.last().copied());
    seq.and_then(|s| s.checked_sub(1)).map(|s| plain(event_at(hub, s as usize)["text"].as_str().unwrap_or(""), 140)).unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
struct Row { id: String, title: String, project: String, activity: u64, turn_seq: u32, running: bool, asks: u64 }

const RECENT_CAP: usize = RECENT * 8;

/// Raw snapshot extracted under `model.read()` with zero `plain()` calls and zero allocations
/// for the ~13,900 non-running, non-top-K threads.
struct GlanceRaw {
    rows: Vec<(String, String, String, u64, u32, bool, u64)>,
    recent: Vec<(String, String, String, u64, u32)>,
    projects: Vec<(String, String)>,
}

/// Under-lock extraction for `build_snapshot`:
/// - Collects `rows` (`running || asks > 0`) in O(|active_turns| + |open|) instead of scanning all 15k threads.
/// - When `need_recent` is false (`Snapshot::Island`), skips the full `m.threads` scan completely and only
///   collects project titles referenced by `rows`.
/// - When `need_recent` is true (`Snapshot::All`), rejects threads below `cutoff_activity` via an integer
///   compare before checking `deleted`/`archived`/`turn`/`open`, deferring `plain()` formatting off-lock.
fn collect_glance_raw(m: &crate::model::Model, open: &HashMap<&str, u64>, need_recent: bool) -> GlanceRaw {
    let mut rows = Vec::with_capacity(m.active_turns.len() + open.len());
    let mut seen_rows: crate::state::FastSet<&str> = crate::state::FastSet::with_capacity_and_hasher(m.active_turns.len() + open.len(), Default::default());
    for id in &m.active_turns {
        if let Some(t) = m.threads.get(id.as_str()) {
            if !t.deleted && !t.archived && t.turn == "running" {
                let asks = if open.is_empty() { 0 } else { open.get(id.as_str()).copied().unwrap_or(0) };
                seen_rows.insert(id.as_str());
                rows.push((id.clone(), t.title.clone(), t.project.clone(), t.activity, t.turn_seq, true, asks));
            }
        }
    }
    for (&id, &asks) in open {
        if asks == 0 || seen_rows.contains(id) { continue }
        if let Some(t) = m.threads.get(id) {
            if !t.deleted && !t.archived {
                seen_rows.insert(id);
                rows.push((id.to_string(), t.title.clone(), t.project.clone(), t.activity, t.turn_seq, t.turn == "running", asks));
            }
        }
    }
    let recent = if need_recent {
        let mut top_recent: Vec<(u64, &str, &crate::model::ThreadMeta)> = Vec::with_capacity(RECENT_CAP * 2);
        let mut cutoff_activity: u64 = 0;
        let cmp_recent = |a: &(u64, &str, &crate::model::ThreadMeta), b: &(u64, &str, &crate::model::ThreadMeta)| {
            b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1))
        };
        let has_seen = !seen_rows.is_empty();
        for (id, t) in &m.threads {
            let act = t.activity;
            if act == 0 || act < cutoff_activity { continue }
            if t.deleted || t.archived { continue }
            if has_seen && seen_rows.contains(id.as_str()) { continue }
            if t.turn == "running" { continue }
            top_recent.push((act, id.as_str(), t));
            if top_recent.len() >= RECENT_CAP * 2 {
                top_recent.select_nth_unstable_by(RECENT_CAP - 1, cmp_recent);
                cutoff_activity = top_recent[RECENT_CAP - 1].0;
                top_recent.truncate(RECENT_CAP);
            }
        }
        if top_recent.len() > RECENT_CAP {
            top_recent.select_nth_unstable_by(RECENT_CAP - 1, cmp_recent);
            top_recent.truncate(RECENT_CAP);
        }
        top_recent.sort_unstable_by(cmp_recent);
        top_recent
            .into_iter()
            .map(|(_, id, t)| (id.to_string(), t.title.clone(), t.project.clone(), t.activity, t.turn_seq))
            .collect()
    } else {
        Vec::new()
    };
    let projects = if need_recent {
        m.projects
            .iter()
            .filter(|(_, p)| !p.removed)
            .map(|(id, p)| (id.clone(), p.title.clone()))
            .collect()
    } else {
        let mut proj_ids: crate::state::FastSet<&str> = Default::default();
        let mut out = Vec::new();
        for (_, _, pid, _, _, _, _) in &rows {
            if !pid.is_empty() && proj_ids.insert(pid.as_str()) {
                if let Some(p) = m.projects.get(pid.as_str()).filter(|p| !p.removed) {
                    out.push((pid.clone(), p.title.clone()));
                }
            }
        }
        out
    };
    GlanceRaw { rows, recent, projects }
}

/// Off-lock `plain()` formatting of the bounded snapshot returned by `collect_glance_raw`.
#[cfg(test)]
fn finalize_glance_raw(raw: GlanceRaw) -> (Vec<Row>, Vec<Row>, HashMap<String, String>) {
    let rows = raw.rows
        .into_iter()
        .map(|(id, title, project, activity, turn_seq, running, asks)| Row {
            id,
            title: plain(&title, 72),
            project,
            activity,
            turn_seq,
            running,
            asks,
        })
        .collect();
    let recent = raw.recent
        .into_iter()
        .map(|(id, title, project, activity, turn_seq)| Row {
            id,
            title: plain(&title, 72),
            project,
            activity,
            turn_seq,
            running: false,
            asks: 0,
        })
        .collect();
    let projects = raw.projects
        .into_iter()
        .map(|(id, title)| (id, plain(&title, 48)))
        .collect();
    (rows, recent, projects)
}

/// The whole picture. `hide`: for a phone whose own Focus hides names, as Streamer Mode does for every phone.
pub(super) async fn snapshot(hub: &Hub, bots: &Bots, live: &Live, hide: bool) -> Value {
    build_snapshot(hub, bots, live, hide, Snapshot::All).await
}

pub(super) async fn island_snapshot(hub: &Hub, bots: &Bots, live: &Live, hide: bool) -> Value {
    build_snapshot(hub, bots, live, hide, Snapshot::Island).await
}

#[derive(Clone, Copy)]
enum Snapshot { All, Island }

type AskEntry = (String, String, usize);

fn ask_plan<'a>(mode: Snapshot, rows: &'a [Row], index: &'a [AskEntry])
    -> (u64, impl Iterator<Item = (&'a AskEntry, &'a Row)>) {
    // Counts came from this index, before limiting the display to 24 visible threads.
    let pending = rows.iter().map(|r| r.asks).sum();
    let details = match mode {
        Snapshot::All => index,
        Snapshot::Island => rows.first()
            .and_then(|first| index.iter().find(|(_, th, _)| th == &first.id))
            // Commit to the oldest match even if its event cannot be read.
            .map(std::slice::from_ref).unwrap_or_default(),
    };
    (pending, details.iter().filter_map(move |entry| {
        rows.iter().find(|r| r.id == entry.1).map(|row| (entry, row))
    }))
}

async fn build_snapshot(hub: &Hub, bots: &Bots, live: &Live, hide: bool, mode: Snapshot) -> Value {
    let streamer = hide || hub.setting("privacy.streamer").await.as_deref() == Some("on");
    let index = crate::data::open_ask_index(hub);
    let mut open: HashMap<&str, u64> = HashMap::new();
    for (_, th, _) in &index { *open.entry(th.as_str()).or_default() += 1 }
    // Copy only the active/asking rows and bounded top-K recent rows under instrumented `model.read()`,
    // running `plain()` formatting off-lock after releasing the model guard and filtering hidden threads.
    let need_recent = matches!(mode, Snapshot::All);
    let raw = {
        let m = hub.model().await;
        collect_glance_raw(&m, &open, need_recent)
    };
    let mut rows: Vec<Row> = raw.rows
        .into_iter()
        .map(|(id, title, project, activity, turn_seq, running, asks)| Row { id, title, project, activity, turn_seq, running, asks })
        .collect();
    let mut recent: Vec<Row> = raw.recent
        .into_iter()
        .map(|(id, title, project, activity, turn_seq)| Row { id, title, project, activity, turn_seq, running: false, asks: 0 })
        .collect();
    let mut projects: HashMap<String, String> = raw.projects.into_iter().collect();
    // Avoid DiskMap preads (`w.private_is`, `w.uber_bot`) under `bots.world`:
    // `private_is(id)` only matches `id.starts_with("mailcoord-")`, which `keep` already excludes,
    // and `uber.bot` is resolved off-lock from the O(1) cloned `DiskMap`.
    let (mut names, bot_meta, settings, hidden): (HashMap<String, String>, HashMap<String, (String, String)>, crate::ckpt::DiskMap, HashSet<String>) = {
        let w = bots.world_read().await;
        let keep = |id: &str| !id.starts_with("mailcoord-") && w.mail.run_of(id).is_none();
        rows.retain(|r| keep(&r.id));
        let hidden = recent.iter().filter(|r| !keep(&r.id)).map(|r| r.id.clone()).collect();
        let mut names = HashMap::new();
        let mut bot_meta = HashMap::new();
        for b in w.bots.values().filter(|b| !b.deleted) {
            if !b.thread.is_empty() {
                names.insert(b.thread.clone(), plain(&b.name, 32));
            }
            bot_meta.insert(b.id.clone(), (b.thread.clone(), b.name.clone()));
        }
        (names, bot_meta, w.settings.clone(), hidden)
    };
    let uber = settings.get("uber.bot").map(|v| v.into_owned()).unwrap_or_default();
    let bub = if !uber.is_empty() && !uber.contains('~') {
        bot_meta.get(&uber).map(|(th, name)| json!({"bot":uber,"thread":th,"name":plain(name, 32)})).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    recent.retain(|r| !hidden.contains(&r.id));
    recent.truncate(RECENT);
    if streamer {
        for r in rows.iter_mut().chain(&mut recent) { r.title = HIDDEN.into() }
        for t in projects.values_mut().chain(names.values_mut()) { *t = HIDDEN.into() }
    } else {
        for r in rows.iter_mut().chain(&mut recent) { r.title = plain(&r.title, 72) }
        for t in projects.values_mut() { *t = plain(t, 48) }
    }
    rows.sort_unstable_by(|a, b| (a.asks == 0).cmp(&(b.asks == 0)).then_with(|| b.activity.cmp(&a.activity)).then_with(|| a.id.cmp(&b.id)));
    let tools = live.tools.lock().unwrap().clone();
    let empty = String::new();
    let draw = |r: &Row| {
        let started = if r.running { r.turn_seq.checked_sub(1).map(|s| event_at(hub, s as usize)["at"].as_u64().unwrap_or(0)).unwrap_or(0) } else { 0 };
        let doing = if r.asks > 0 { "" } else if !r.running { "" } else if streamer { "Working" } else { tools.get(&r.id).map(String::as_str).unwrap_or("Working") };
        json!({"thread":r.id,"title":r.title,"projectId":r.project,"project":projects.get(&r.project).unwrap_or(&empty),"bot":names.get(&r.id).unwrap_or(&empty),
            "state":if r.asks > 0 { "needs" } else if r.running { "running" } else { "idle" },"doing":doing,"startedAt":started,"at":r.activity,"asks":r.asks})
    };
    let mut asks = Vec::new();
    let (pending, details) = ask_plan(mode, &rows, &index);
    for ((id, th, line), row) in details {
        let e = event_at(hub, *line);
        let (kind, tool, detail) = (e["kind"].as_str().unwrap_or(""), e["tool"].as_str().unwrap_or(""), e["detail"].as_str().unwrap_or(""));
        let root = crate::data::thread_root(&*hub.model().await, th);
        let r = risk::risk(kind, tool, detail, &root);
        let quick = if streamer { None } else { crate::data::quick_approval(hub, &root, th, id) };
        asks.push(json!({"id":id,"thread":th,"title":row.title,"projectId":row.project,"project":projects.get(&row.project).unwrap_or(&empty),"bot":names.get(th).unwrap_or(&empty),
            "kind":kind,"tool":if streamer { "" } else { tool },"text":if streamer { HIDDEN.to_string() } else { plain(detail, 240) },
            "quick":quick,"risk":r.word(),"at":e["at"]}));
    }
    let threads: Vec<Value> = rows.iter().take(24).map(draw).collect();
    if matches!(mode, Snapshot::Island) {
        return json!({"streamer":streamer,"pending":pending,"threads":threads,"asks":asks});
    }
    let mut per: HashMap<&str, (u64, u64)> = HashMap::new();
    for r in &rows { let x = per.entry(r.project.as_str()).or_default(); if r.running { x.0 += 1 } x.1 += r.asks }
    let mut pulse: Vec<Value> = projects.iter().map(|(id, title)| { let (run, need) = per.get(id.as_str()).copied().unwrap_or_default(); json!({"id":id,"title":title,"running":run,"asks":need}) }).collect();
    pulse.sort_by_cached_key(|p| (std::cmp::Reverse(p["asks"].as_u64()), std::cmp::Reverse(p["running"].as_u64()), p["title"].as_str().unwrap_or("").to_lowercase()));
    pulse.truncate(24);
    let max_mb = crate::files::attach::mb(&hub.setting(crate::files::attach::KEY).await.unwrap_or_default());
    static NAME: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    let name = if streamer { String::new() } else { NAME.get_or_init(crate::net::botnet::name).await.clone() };
    json!({"at":now_s(),"name":name,"streamer":streamer,"maxMb":max_mb,"hub":hub_url(),"bub":bub,"running":rows.iter().filter(|r| r.running).count(),"pending":asks.len(),
        "threads":threads,"asks":asks,"recent":recent.iter().map(draw).collect::<Vec<_>>(),"projects":pulse})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn island_ask_hydration_matches_full_state() {
        // Already filtered and sorted. An older hidden ask and an offscreen ask precede the leader.
        let rows: Vec<_> = (0..25).map(|i| Row {
            id: format!("t{i}"), title: String::new(), project: String::new(), activity: 0,
            turn_seq: 0, running: true, asks: if i == 0 { 2 } else { 1 },
        }).collect();
        let mut index = vec![("hidden".into(), "private".into(), 0)];
        for i in (0..25).rev() { index.push((format!("a{i}"), format!("t{i}"), index.len())); }
        index.push(("later".into(), "t0".into(), index.len()));
        let threads: Vec<_> = rows.iter().take(24).enumerate().map(|(i, r)|
            json!({"thread":r.id,"asks":r.asks,"startedAt":100-i})).collect();
        for private in [false, true] {
            for failed in [false, true] {
                let render = |mode| {
                    let (pending, details) = ask_plan(mode, &rows, &index);
                    let mut reads = Vec::new();
                    let mut asks = Vec::new();
                    for ((id, th, line), _) in details {
                        reads.push(*line);
                        let text = if private { HIDDEN } else if failed && id == "a0" { "" } else { id.as_str() };
                        asks.push(json!({"id":id,"thread":th,"text":text}));
                    }
                    let g = json!({"pending":pending,"threads":threads,"asks":asks,"streamer":private});
                    (crate::push::island::state(&g), reads)
                };
                let (full, before) = render(Snapshot::All);
                let (island, after) = render(Snapshot::Island);
                assert_eq!(before, (1..=26).collect::<Vec<_>>());
                assert_eq!(after, [25]);
                assert_eq!(island, full);
                assert_eq!(island["pending"], 26);
                assert_eq!(island["startedAt"], 77);
                assert_eq!(island["approvalId"], "a0");
                assert_eq!(island["approvalText"], if private { HIDDEN } else if failed { "" } else { "a0" });
            }
        }
        let (pending, details) = ask_plan(Snapshot::Island, &[], &index);
        assert_eq!((pending, details.count()), (0, 0));
    }

    #[test]
    fn a_tools_name_is_said_in_words() {
        for (k, w) in [("Agent", "Running a helper"), ("Task", "Running a helper"), ("Bash", "Running a command"), ("Edit", "Editing files"), ("Running tests", "Running tests"), ("mcp__x__y", "Working"), ("tool", "Working"), ("", "Working")] {
            assert_eq!(doing(k), w, "{k}");
        }
    }

    fn legacy_collect_glance(m: &crate::model::Model, open: &HashMap<&str, u64>) -> (Vec<Row>, Vec<Row>, HashMap<String, String>) {
        let (mut rows, mut recent) = (Vec::new(), Vec::new());
        for (id, t) in m.threads.iter().filter(|(_, t)| !t.deleted && !t.archived) {
            let asks = open.get(id.as_str()).copied().unwrap_or(0);
            let row = || Row { id: id.clone(), title: plain(&t.title, 72), project: t.project.clone(), activity: t.activity, turn_seq: t.turn_seq, running: t.turn == "running", asks };
            if t.turn == "running" || asks > 0 { rows.push(row()) } else if t.activity > 0 { recent.push(row()) }
        }
        let projects: HashMap<String, String> = m.projects.iter().filter(|(_, p)| !p.removed).map(|(id, p)| (id.clone(), plain(&p.title, 48))).collect();
        recent.sort_unstable_by(|a, b| b.activity.cmp(&a.activity).then_with(|| a.id.cmp(&b.id)));
        recent.truncate(RECENT * 8);
        (rows, recent, projects)
    }

    #[test]
    fn collect_glance_raw_matches_legacy_including_boundary_ties() {
        let mut m = crate::model::Model::default();
        for p in 0..10 {
            m.projects.insert(format!("p{p}"), crate::model::ProjectMeta {
                title: format!("Project   {p}\nName"),
                root: format!("/w/p{p}"),
                removed: p == 9,
                ..Default::default()
            });
        }
        let mut open = HashMap::new();
        for i in 0..500u64 {
            let id = format!("t{i:04}");
            // Deliberately create many ties at boundary activity 1000 and higher/lower values.
            let act = match i {
                0..=5 => 0,
                6..=20 => 2000 + i,
                21..=120 => 1000,
                _ => 100 + (i % 500),
            };
            let turn = if i % 97 == 0 { "running" } else { "completed" };
            if turn == "running" {
                m.active_turns.insert(id.clone());
            }
            m.threads.insert(id, crate::model::ThreadMeta {
                title: format!("  Thread {i}  \n  details  "),
                project: format!("p{}", i % 9),
                activity: act,
                turn_seq: i as u32,
                turn: turn.into(),
                deleted: i == 10,
                archived: i == 11,
                ..Default::default()
            });
        }
        open.insert("t0050", 2);
        open.insert("t0051", 1);

        let (mut exp_rows, exp_recent, exp_projs) = legacy_collect_glance(&m, &open);
        let (mut got_rows, got_recent, got_projs) = finalize_glance_raw(collect_glance_raw(&m, &open, true));
        exp_rows.sort_by(|a, b| a.id.cmp(&b.id));
        got_rows.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(got_rows, exp_rows);
        assert_eq!(got_recent, exp_recent);
        assert_eq!(got_projs, exp_projs);

        // Island mode (`need_recent = false`) must return identical `rows` (and all projects referenced by `rows`)
        // with empty `recent` and zero scan of the remaining threads.
        let island_raw = collect_glance_raw(&m, &open, false);
        let (mut island_rows, island_recent, island_projs) = finalize_glance_raw(island_raw);
        island_rows.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(island_rows, exp_rows);
        assert!(island_recent.is_empty());
        for r in &island_rows {
            assert_eq!(island_projs.get(&r.project), exp_projs.get(&r.project));
        }
    }

    /// Run with: `scripts/cargo-q test --release --offline perf_bench_glance_collect_14k -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn perf_bench_glance_collect_14k() {
        let mut m = crate::model::Model::default();
        for p in 0..109 {
            m.projects.insert(format!("p{p:03}"), crate::model::ProjectMeta {
                title: format!("Project {p:03} Hardware & Firmware"),
                root: format!("/w/p{p:03}"),
                ..Default::default()
            });
        }
        for i in 0..15_231u64 {
            let id = format!("t{i:05}");
            if i < 6 {
                m.active_turns.insert(id.clone());
            }
            m.threads.insert(id, crate::model::ThreadMeta {
                title: format!("Investigate latency spike #{i} on backplane hub worker pool"),
                project: format!("p{:03}", i % 109),
                activity: 1_700_000_000 - i * 17,
                turn_seq: (i % 1000) as u32,
                turn: if i < 6 { "running" } else { "completed" }.into(),
                ..Default::default()
            });
        }
        let open = HashMap::new();
        let iters = 50;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(legacy_collect_glance(&m, &open));
        }
        let legacy_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let raw = collect_glance_raw(&m, &open, true);
            std::hint::black_box(raw);
        }
        let lock_all_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t_isl = std::time::Instant::now();
        for _ in 0..iters {
            let raw = collect_glance_raw(&m, &open, false);
            std::hint::black_box(raw);
        }
        let lock_island_ms = t_isl.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t2 = std::time::Instant::now();
        for _ in 0..iters {
            let raw = collect_glance_raw(&m, &open, true);
            std::hint::black_box(finalize_glance_raw(raw));
        }
        let total_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH GLANCE (15,231 threads, 109 projects):\n\
             - legacy (under model.read):        {legacy_ms:.3} ms\n\
             - new under-lock (All):             {lock_all_ms:.3} ms ({:.1}x faster lock hold)\n\
             - new under-lock (Island):          {lock_island_ms:.3} ms ({:.1}x faster lock hold)\n\
             - new total (All, with off-lock):   {total_ms:.3} ms ({:.1}x faster total)",
            legacy_ms / lock_all_ms.max(0.0001),
            legacy_ms / lock_island_ms.max(0.0001),
            legacy_ms / total_ms.max(0.0001),
        );
    }
}
