//! Running the router: a freshly
//! filed header is routed on the world as it is then, the changes are committed together, and the outs are performed. What a step of the log asks of the mailroom (a turn's end,
//! an ask) is noted as the world folds it and answered by `after_steps`. No message text or address is logged here.
use super::{file::Router, route::{Ctx, Facts, RouteOut, Step, Th}, store, Body};
use crate::bots::{rpc::{now_s, Bots}, world::{StepEnd, World}};
use serde_json::json;
use std::sync::{Arc, Mutex, OnceLock, Weak};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RecentMsgsKey {
    store_id: u64,
    quarantine_gen: usize,
    thread_id: String,
    picks_fp: u64,
}

struct CachedRecentMsgs {
    seqs: Box<[u32]>,
    texts: Arc<Vec<String>>,
}

/// Bounded 16-entry cache of the coordinator/owner thread's recent 32-message text list,
/// shared by `facts_from_extra` and `turn_context`.
type RecentMsgsCache = crate::retained::Cache<RecentMsgsKey, Arc<CachedRecentMsgs>, 16, { 1 << 20 }>;
static RECENT_MSGS_CACHE: OnceLock<Mutex<RecentMsgsCache>> = OnceLock::new();

fn picks_fingerprint(ents: &[crate::model::Ent]) -> u64 {
    let mut h = 0xcbf29ce484222325u64 ^ (ents.len() as u64);
    for e in ents {
        h ^= e.seq as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn recent_cache_get(store: &crate::store::Store, thread_id: &str, ents: &[crate::model::Ent]) -> (RecentMsgsKey, Option<Arc<Vec<String>>>) {
    let key = RecentMsgsKey {
        store_id: store.instance_id(),
        quarantine_gen: store.quarantine_count(),
        thread_id: thread_id.to_owned(),
        picks_fp: picks_fingerprint(ents),
    };
    let cache = RECENT_MSGS_CACHE.get_or_init(Default::default);
    let hit = cache.lock().unwrap_or_else(|e| e.into_inner()).get_if(key.clone(), |v| {
        v.seqs.len() == ents.len() && v.seqs.iter().zip(ents).all(|(&s, e)| s == e.seq)
    });
    (key, hit.map(|v| Arc::clone(&v.texts)))
}

fn recent_cache_put(key: RecentMsgsKey, ents: &[crate::model::Ent], texts: Arc<Vec<String>>) {
    let seqs: Box<[u32]> = ents.iter().map(|e| e.seq).collect();
    let cost = 128
        + key.thread_id.capacity()
        + seqs.len() * std::mem::size_of::<u32>()
        + texts.iter().map(|s| s.capacity() + std::mem::size_of::<String>()).sum::<usize>();
    let entry = Arc::new(CachedRecentMsgs { seqs, texts });
    RECENT_MSGS_CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).put(key, entry, cost);
}

/// Offload `snap.resolve().page_picks(0, 32)` + hydration for an owner/coordinator thread to
/// `spawn_blocking`, reusing `RECENT_MSGS_CACHE` when the thread's last 32 entries are unchanged.
pub(super) async fn hydrate_recent_messages_async(
    store: crate::store::Store,
    owner_thread: String,
    snap: crate::model::ThreadEntsSnap,
) -> Vec<String> {
    if owner_thread.is_empty() { return vec![] }
    tokio::task::spawn_blocking(move || {
        let picks = snap.resolve().page_picks(0, 32);
        let (key, hit) = recent_cache_get(&store, &owner_thread, &picks.picks);
        if let Some(texts) = hit {
            return (*texts).clone();
        }
        let ents = picks.picks.clone();
        match crate::model::Model::hydrate_page(&store, picks) {
            Ok(page) => {
                let texts: Vec<String> = page.rows.into_iter()
                    .filter(|r| r.kind == "msg" && r.thread == owner_thread)
                    .map(|r| r.text)
                    .collect();
                let arc = Arc::new(texts.clone());
                recent_cache_put(key, &ents, arc);
                texts
            }
            Err(_) => vec![],
        }
    }).await.unwrap_or_default()
}

/// Ephemeral.is: a mail run's thread or a back office
fn ephemeral(thread: &str) -> bool { thread.starts_with("run") || thread.starts_with("mailcoord-") }

/// Test only: what the mailroom has in flight (`Bots::job`, `Bots::idle`), so a test waits for its reactions and never for wall time
#[cfg(test)] #[derive(Default)] pub(crate) struct Quiet { pub(crate) busy: Arc<std::sync::atomic::AtomicUsize>, pub(crate) after: std::sync::atomic::AtomicUsize }
#[cfg(test)] struct Busy(Arc<std::sync::atomic::AtomicUsize>);
#[cfg(test)] impl Busy { fn new(n: &Arc<std::sync::atomic::AtomicUsize>) -> Busy { n.fetch_add(1, std::sync::atomic::Ordering::SeqCst); Busy(n.clone()) } }
#[cfg(test)] impl Drop for Busy { fn drop(&mut self) { self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); } }

/// The router the lane installs: every filed header is routed once, after its commit
pub struct MailRouter(pub Weak<Bots>);
impl Router for MailRouter {
    fn routed(&self, body: &Body) {
        if crate::copy::on() { return } // a hub on a copy of a log starts no run
        let (Some(b), Ok(_)) = (self.0.upgrade(), tokio::runtime::Handle::try_current()) else { return };
        let body = body.clone(); let me = b.clone(); me.job(async move { b.route_body(body).await });
    }
    /// Mail.failure: only the kind of failure is said, never which conversation
    fn failed(&self, body: &Body, why: store::StoreError) {
        if crate::copy::on() { return }
        let (Some(b), Ok(_)) = (self.0.upgrade(), tokio::runtime::Handle::try_current()) else { return };
        let body = body.clone(); let me = b.clone(); me.job(async move { let outs = b.decide(&[], |c| c.mail_failure(&body, &why.to_string())).await; b.perform(outs).await });
    }
}

/// Minimal snapshot extracted from `World` so `facts_from` can gather model/store/DiskMap data without holding `bots.world`.
pub(crate) struct FactsInput {
    bot_threads: Vec<String>,
    bot_threads_by_id: std::collections::HashMap<String, String>,
    live_run_threads: Vec<String>,
    live_runs: Vec<(String, String, String)>,
    bot_names: std::collections::HashMap<String, String>,
    open_ask_threads: std::collections::HashSet<String>,
    settings: crate::ckpt::DiskMap,
}
impl FactsInput {
    pub(crate) fn from_world(w: &World) -> Self {
        let mut bot_threads = Vec::new();
        let mut bot_threads_by_id = std::collections::HashMap::new();
        let mut bot_names = std::collections::HashMap::new();
        for b in w.bots.values().filter(|b| !b.deleted) {
            bot_names.insert(b.id.clone(), b.name.clone());
            bot_threads_by_id.insert(b.id.clone(), b.thread.clone());
            if !b.thread.is_empty() { bot_threads.push(b.thread.clone()); }
        }
        let mut live_run_threads = Vec::new();
        let mut live_runs = Vec::new();
        for r in w.mail.live_runs().filter(|r| !r.thread.is_empty()) {
            live_run_threads.push(r.thread.clone());
            live_runs.push((r.thread.clone(), r.bot.clone(), r.mail.clone()));
        }
        let open_ask_threads = w.asks.values().filter(|a| a.2).map(|a| a.0.clone()).collect();
        Self { bot_threads, bot_threads_by_id, live_run_threads, live_runs, bot_names, open_ask_threads, settings: w.settings.clone() }
    }
}

/// Off-lock resolution of `(uber_bot, uber_is_triage_owner)` from an `O(1)` cloned `DiskMap`
/// and live bot thread table (exact parity with `World::uber_bot` + `World::triage_owner`, zero DiskMap preads under `bots.world`).
pub(super) fn resolve_uber_off_lock(
    settings: &crate::ckpt::DiskMap,
    live_bot_threads: &std::collections::HashMap<String, String>,
) -> (String, bool) {
    let raw = settings.get("uber.bot").map(|v| v.into_owned()).unwrap_or_default();
    if raw.is_empty() || raw.contains('~') {
        return (String::new(), false);
    }
    match live_bot_threads.get(&raw) {
        Some(th) => (raw, !th.is_empty()),
        None => (String::new(), false),
    }
}

/// A completed turn can still be waiting for a reporting thread_launch child.
/// A peer's last turn can arrive after its room has already closed.
fn report_status(st: &crate::state::State, id: &str) -> String {
    if st.swarm_of.contains_key(id) { return "swarm".into() }
    let status = crate::state::visible::status(st, id);
    if status == "done" && !crate::state::fam::turnend::helpers_ready(st, id) { return "monitoring".into() }
    status.into()
}

/// The threads `id` answers to: those that delegated it as a task, its launcher, its parent in the tree. One known to be deleted hears nothing, so it is left out,
/// and so is a finished task's thread once the person took `id` out from under it (a bot's delegation never puts it there).
fn report_parents(st: &crate::state::State, id: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let above = st.pebble.thread_parent(id).unwrap_or("");
    let tasks = st.pebble.task_parents_of(id).into_iter().flatten()
        .filter(|(k, p)| p.as_str() == above || st.pebble.is_bot_thread(p) || st.tasks.get(*k).is_some_and(|t| !t.2))
        .map(|(_, p)| p.as_str());
    for p in tasks.chain([st.pebble.launch_parent(id), above]) {
        if p.is_empty() || p == id || st.threads.get(p).is_some_and(|t| t.deleted) || out.iter().any(|x| x == p) { continue }
        out.push(p.to_string());
    }
    out
}

impl Bots {
    #[cfg(test)]
    pub(crate) async fn facts_from_extra(&self, input: FactsInput, report: &[String], extra: &[String], now: u64) -> Facts {
        self.facts_from_extra_preload(input, report, extra, &[], now).await
    }
    pub(crate) async fn facts_from_extra_preload(&self, input: FactsInput, report: &[String], extra: &[String], preload_keys: &[String], now: u64) -> Facts {
        let (uber_bot, _) = resolve_uber_off_lock(&input.settings, &input.bot_threads_by_id);
        let th = input.bot_threads_by_id.get(&uber_bot).cloned().unwrap_or_default();
        let viewed = self.hub.viewed_threads(now);
        let mut keys: Vec<String> = vec!["notify.needs".into(), "notify.settled".into()];
        keys.extend(input.bot_threads.iter().map(|t| format!("alert.{t}")));
        if !th.is_empty() { keys.push(format!("effort.{th}")); for p in ["claude", "codex"] { keys.push(format!("account.thread.{th}.{p}")) } }
        for t in report {
            if viewed.contains(t) && !crate::net::far::is(t) {
                keys.push(format!("autosettle.output.{t}"));
                keys.push(format!("autosettle.read.{t}"));
            }
        }
        let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        let set: std::collections::HashMap<String, String> = self.hub.settings_batch(&[], &key_refs).await.into_iter().collect();
        // Preload routing settings from the CoW `input.settings` DiskMap completely OFF `bots.world`
        // so `Ctx::setting` hits `self.f.preloaded` in RAM (preserving exact absent -> default `d` semantics)
        // with zero disk `pread`s while holding `bots.world`.
        let mut preloaded: std::collections::HashMap<String, Option<String>> = std::collections::HashMap::new();
        let mut preload_from_disk = |k: &str| {
            if !set.contains_key(k) && !preloaded.contains_key(k) {
                preloaded.insert(k.to_string(), input.settings.get(k).map(|v| v.into_owned()));
            }
        };
        for k in ["mail.on", "text.provider", "text.model", "uber.bot", "notify.all", "notify.needs", "notify.settled", "update.probation"] {
            preload_from_disk(k);
        }
        if !th.is_empty() {
            preload_from_disk(&format!("effort.{th}"));
            for p in ["claude", "codex", "grok", "opencode", "muse", "antigravity", "pi", "omp"] {
                preload_from_disk(&format!("account.thread.{th}.{p}"));
            }
        }
        for bot in input.bot_names.keys() {
            preload_from_disk(&format!("run.provider.{bot}"));
            preload_from_disk(&format!("run.model.{bot}"));
            preload_from_disk(&format!("told.mail-runs-{bot}"));
        }
        if !uber_bot.is_empty() {
            let ub = &uber_bot;
            preload_from_disk(&super::done::batch_key(ub));
            preload_from_disk(&super::done::due_key(ub));
            preload_from_disk(&super::done::pending_key(ub));
            preload_from_disk(&super::gate::batch_key(ub));
            preload_from_disk(&super::gate::due_key(ub));
            preload_from_disk(&super::gate::last_key(ub));
            preload_from_disk(&super::gate::last_urgent_key(ub));
        }
        for (rt, bot, mail) in &input.live_runs {
            preload_from_disk(&format!("run.pending.{rt}"));
            preload_from_disk(&format!("run.bound.{rt}"));
            preload_from_disk(&format!("run.escalated.{rt}"));
            preload_from_disk(&format!("run.forwarded.{rt}"));
            preload_from_disk(&super::done::lane_key(rt));
            preload_from_disk(&super::done::handed_key(rt));
            preload_from_disk(&super::escalate::note_key(rt));
            preload_from_disk(&super::escalate::said_key(rt));
            if rt.starts_with("mailcoord-") {
                preload_from_disk(&format!("mail.private.owner.{rt}"));
                let inp_k = format!("mail.private.input.{rt}");
                if let Some(linp) = input.settings.get(&inp_k).filter(|v| !v.is_empty()) {
                    preload_from_disk(&Ctx::triage_key(bot, &linp));
                }
                preload_from_disk(&inp_k);
            }
            if !mail.is_empty() {
                preload_from_disk(&super::escalate::disposition_key(rt, mail));
                preload_from_disk(&Ctx::triage_key(bot, mail));
            }
        }
        for th_id in report.iter().chain(extra.iter()) {
            if th_id.starts_with("mailcoord-") {
                preload_from_disk(&format!("mail.private.owner.{th_id}"));
            }
        }
        for th_id in report {
            preload_from_disk(&format!("autosettle.read.{th_id}"));
            preload_from_disk(&format!("triage.end.last.{th_id}"));
        }
        for k in preload_keys {
            preload_from_disk(k);
        }
        drop(preload_from_disk);
        // Preload per-item keys referenced by existing done/pending/tell batches off-lock so
        // `done_enqueue`/`done_record`/`done_flush`/`tell_flush` never hit `DiskMap::get` under `bots.world`.
        if !uber_bot.is_empty() {
            let ub = uber_bot.clone();
            let mut item_keys: Vec<String> = Vec::new();
            let collect_batch_item_keys = |raw: &str, out: &mut Vec<String>| {
                if raw.len() <= 2 { return }
                let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(raw) else { return };
                for i in &arr {
                    let th = i["thread"].as_str().filter(|s| !s.is_empty())
                        .or_else(|| {
                            let s = super::gate::card_thread(i);
                            (!s.is_empty()).then_some(s)
                        })
                        .unwrap_or("");
                    if !th.is_empty() {
                        out.push(super::done::told_at_key(&ub, th));
                        out.push(super::done::fallback_at_key(&ub, th));
                        out.push(super::done::end_key(&ub, th));
                        out.push(super::escalate::private_told_key(&ub, &format!("thread:{th}")));
                    }
                    if let Some(inp) = i["input"].as_str().filter(|s| !s.is_empty()) {
                        out.push(super::done::item_key(inp));
                        out.push(super::escalate::private_told_key(&ub, &format!("done-fallback:{inp}")));
                    }
                    if let Some(lane) = i["lane"].as_str().filter(|s| !s.is_empty()) {
                        out.push(super::done::lane_key(lane));
                        out.push(super::done::handed_key(lane));
                        out.push(super::escalate::said_key(lane));
                        out.push(super::escalate::note_key(lane));
                        let inp_k = format!("mail.private.input.{lane}");
                        if let Some(linp) = input.settings.get(&inp_k).filter(|v| !v.is_empty()) {
                            out.push(Ctx::triage_key(&ub, &linp));
                        }
                        out.push(inp_k);
                    }
                    if let Some(r) = i["ref"].as_str().filter(|s| !s.is_empty()) {
                        out.push(super::escalate::private_told_key(&ub, r));
                    }
                    if let Some(k) = i["key"].as_str().filter(|s| !s.is_empty()) {
                        out.push(super::escalate::private_told_key(&ub, k));
                    }
                }
            };
            for bk in [super::done::batch_key(&ub), super::done::pending_key(&ub), super::gate::batch_key(&ub)] {
                if let Some(Some(raw)) = preloaded.get(&bk) {
                    collect_batch_item_keys(raw, &mut item_keys);
                }
            }
            for k in &item_keys {
                if !set.contains_key(k.as_str()) && !preloaded.contains_key(k.as_str()) {
                    preloaded.insert(k.clone(), input.settings.get(k).map(|v| v.into_owned()));
                }
            }
        }
        let mut queue_heads: Vec<String> = Vec::new();
        for k in preload_keys {
            if k.starts_with("triage.queue.") {
                if let Some(Some(raw)) = preloaded.get(k.as_str()) {
                    if raw.len() > 2 {
                        if let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(raw) {
                            if let Some(head) = arr.first().and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                                queue_heads.push(format!("owner.mail.id.{head}"));
                                if let Ok(parts) = serde_json::from_str::<Vec<String>>(&k[13..]) {
                                    if let Ok([bot, _conv]) = <[String; 2]>::try_from(parts) {
                                        queue_heads.push(Ctx::triage_key(&bot, head));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        for k in &queue_heads {
            if !set.contains_key(k) && !preloaded.contains_key(k) {
                preloaded.insert(k.clone(), input.settings.get(k).map(|v| v.into_owned()));
            }
        }
        let (threads, roots, th_snap, report_snaps, live_report, mut running_or_failed) = {
            let m = self.hub.model().await;
            let cap = input.bot_threads.len() + input.live_run_threads.len() + report.len() + extra.len() + 16;
            let mut threads = std::collections::HashMap::with_capacity(cap);
            let mut running_or_failed: Vec<(String, String, String)> = Vec::new();
            for id in input.bot_threads.iter()
                .chain(input.live_run_threads.iter())
                .chain(report.iter())
                .chain(extra.iter())
            {
                if !id.is_empty() && !threads.contains_key(id) {
                    if let Some(t) = m.threads.get(id) {
                        threads.insert(id.clone(), Th {
                            title: t.title.clone(), project: t.project.clone(), provider: t.provider.clone(),
                            model: t.model.clone(), worktree: t.worktree.clone(), turn: t.turn.clone(),
                            last_entry: t.last_entry.clone(), activity: t.activity,
                        });
                    }
                }
            }
            for k in &m.active_turns {
                if let Some(t) = m.threads.get(k) {
                    if !t.deleted && (t.turn == "running" || t.turn == "failed") {
                        running_or_failed.push((k.clone(), t.turn.clone(), t.title.clone()));
                        if !threads.contains_key(k) {
                            threads.insert(k.clone(), Th {
                                title: t.title.clone(), project: t.project.clone(), provider: t.provider.clone(),
                                model: t.model.clone(), worktree: t.worktree.clone(), turn: t.turn.clone(),
                                last_entry: t.last_entry.clone(), activity: t.activity,
                            });
                        }
                    }
                }
            }
            let roots = m.projects.iter().map(|(k, p)| (k.clone(), p.root.clone())).collect();
            let th_snap = (!th.is_empty()).then(|| m.page_ents_snap(&th, 0, 32));
            let mut report_snaps = Vec::with_capacity(report.len());
            let mut live_report = std::collections::HashSet::new();
            for t in report {
                report_snaps.push((t.clone(), m.page_ents_snap(t, 0, 32)));
                if m.threads.get(t).is_some_and(|x| !x.deleted) { live_report.insert(t.clone()); }
            }
            (threads, roots, th_snap, report_snaps, live_report, running_or_failed)
        };
        let thread_titles: std::collections::HashMap<String, String> = threads.iter().map(|(k, t)| (k.clone(), t.title.clone())).collect();
        let names = super::file::Names { bots: input.bot_names, threads: thread_titles };
        running_or_failed.sort_by(|a, b| b.0.cmp(&a.0));
        let board_by_bot = super::route::board_by_bot_from_settings(&input.settings);
        let ub_for_refs = uber_bot.clone();
        let triage_audit = (!uber_bot.is_empty()).then(|| {
            let audit = super::route::triage_audit_from_settings(&input.settings, &uber_bot);
            (uber_bot, audit)
        });
        // Offload all page_picks resolution + batched store hydration to `spawn_blocking`,
        // combining missing line indices across `th_snap` and all `report_snaps` into one
        // `store.get_many` call and reusing `RECENT_MSGS_CACHE` for the owner/coordinator thread.
        let (recent, hydrated_reports): (Vec<String>, Vec<(String, Vec<crate::model::Row>)>) = if th_snap.is_none() && report_snaps.is_empty() {
            (vec![], vec![])
        } else {
            let store = self.hub.store.clone();
            let th_for_bg = th.clone();
            tokio::task::spawn_blocking(move || {
                let mut all_ents: Vec<crate::model::Ent> = Vec::new();
                let mut th_pending: Option<(RecentMsgsKey, Vec<crate::model::Ent>, usize, usize)> = None;
                let mut cached_recent: Option<Vec<String>> = None;
                if let Some(snap) = th_snap {
                    let picks = snap.resolve().page_picks(0, 32);
                    let (key, hit) = recent_cache_get(&store, &th_for_bg, &picks.picks);
                    if let Some(texts) = hit {
                        cached_recent = Some((*texts).clone());
                    } else {
                        let off = all_ents.len();
                        let len = picks.picks.len();
                        all_ents.extend_from_slice(&picks.picks);
                        th_pending = Some((key, picks.picks, off, len));
                    }
                }
                let mut report_ranges: Vec<(String, Vec<crate::model::Ent>, usize, usize)> = Vec::with_capacity(report_snaps.len());
                for (t, snap) in report_snaps {
                    let picks = snap.resolve().page_picks(0, 32);
                    let off = all_ents.len();
                    let len = picks.picks.len();
                    all_ents.extend_from_slice(&picks.picks);
                    report_ranges.push((t, picks.picks, off, len));
                }
                if all_ents.is_empty() {
                    let reports = report_ranges.into_iter().map(|(t, _, _, _)| (t, vec![])).collect();
                    return (cached_recent.unwrap_or_default(), reports);
                }
                match crate::model::hydrate_rows(&store, &all_ents, true) {
                    Ok(all_rows) => {
                        let recent = if let Some(r) = cached_recent {
                            r
                        } else if let Some((key, ents, off, len)) = th_pending {
                            let texts: Vec<String> = all_rows[off..off + len].iter()
                                .filter(|r| r.kind == "msg" && r.thread == th_for_bg)
                                .map(|r| r.text.clone())
                                .collect();
                            recent_cache_put(key, &ents, Arc::new(texts.clone()));
                            texts
                        } else {
                            vec![]
                        };
                        let reports = report_ranges.into_iter()
                            .map(|(t, _, off, len)| (t, all_rows[off..off + len].to_vec()))
                            .collect();
                        (recent, reports)
                    }
                    Err(_) => {
                        // Fallback per-thread so partial store errors keep identical behavior.
                        let recent = if let Some(r) = cached_recent {
                            r
                        } else if let Some((key, ents, _, _)) = th_pending {
                            match crate::model::hydrate_rows(&store, &ents, true) {
                                Ok(rows) => {
                                    let texts: Vec<String> = rows.into_iter()
                                        .filter(|r| r.kind == "msg" && r.thread == th_for_bg)
                                        .map(|r| r.text)
                                        .collect();
                                    recent_cache_put(key, &ents, Arc::new(texts.clone()));
                                    texts
                                }
                                Err(_) => vec![],
                            }
                        } else {
                            vec![]
                        };
                        let reports = report_ranges.into_iter()
                            .map(|(t, ents, _, _)| (t, crate::model::hydrate_rows(&store, &ents, true).unwrap_or_default()))
                            .collect();
                        (recent, reports)
                    }
                }
            }).await.unwrap_or_default()
        };
        let mut last = std::collections::HashMap::new();
        let mut last_output = std::collections::HashMap::new();
        let mut status = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        let mut need_local_state: Vec<String> = vec![];
        for (t, rows) in hydrated_reports {
            // a thread's page also lists what others hold from it (`t:<thread>:…`: its parent's transcript of the result), so only its own rows are its reply
            let reply_row = rows.iter().find(|r| r.kind == "msg" && r.role == "assistant" && r.thread == t);
            let reply = reply_row.map(|r| r.text.clone()).unwrap_or_default();
            let reply_id = set.get(&format!("autosettle.output.{t}")).filter(|s| !s.is_empty()).cloned()
                .or_else(|| reply_row.map(|r| r.id.clone()).filter(|s| !s.is_empty()))
                .unwrap_or_default();
            if !reply_id.is_empty() { last_output.insert(t.clone(), reply_id); }
            let error = rows.iter().find(|r| r.kind != "msg" && r.role == "error").map(|r| r.text.clone()).unwrap_or_default();
            last.insert(t.clone(), (reply, error));
            if crate::net::far::is(&t) {
                if let Some((st, ps)) = self.hub.mirrors().with_thread(&t, |st| (report_status(st, &t), report_parents(st, &t))) {
                    status.insert(t.clone(), st);
                    parents.insert(t.clone(), ps);
                }
            } else if let Some((st, ps)) = crate::statehost::with_state_of(&self.hub, |st| (report_status(st, &t), report_parents(st, &t))) {
                status.insert(t.clone(), st);
                parents.insert(t.clone(), ps);
            } else if live_report.contains(&t) {
                need_local_state.push(t);
            }
        }
        if !need_local_state.is_empty() {
            let n = self.hub.store.len();
            if n <= 4096 {
                if let Ok(lines) = self.hub.store.range(0, n) {
                    let mut st = crate::state::State::new();
                    st.lean = true;
                    for l in lines { st.apply_line(&l); }
                    for t in need_local_state {
                        status.insert(t.clone(), report_status(&st, &t));
                        parents.insert(t.clone(), report_parents(&st, &t));
                    }
                }
            } else {
                let mut exact_keys: Vec<String> = Vec::with_capacity(need_local_state.len() * 5);
                for t in &need_local_state {
                    exact_keys.push(format!("auth.wait.{t}"));
                    exact_keys.push(format!("provider.resume.{t}"));
                    exact_keys.push(format!("bg.{t}"));
                    exact_keys.push(format!("watch.{t}"));
                    exact_keys.push(format!("order.wait.{t}"));
                }
                let exact_refs: Vec<&str> = exact_keys.iter().map(String::as_str).collect();
                let batch = self.hub.settings_batch(&[], &exact_refs).await;
                for t in need_local_state {
                    let has_val = |k: &str| batch.get(k).is_some_and(|s| !s.is_empty());
                    let bg_active = |k: &str| batch.get(k).is_some_and(|s| crate::agents::bg::lines(s).iter().any(|l| !crate::agents::bg::ended(l)));
                    let st = if input.open_ask_threads.contains(&t) || has_val(&format!("auth.wait.{t}")) {
                        "needs"
                    } else if has_val(&format!("provider.resume.{t}")) {
                        "limit"
                    } else if bg_active(&format!("bg.{t}"))
                        || bg_active(&format!("watch.{t}"))
                        || has_val(&format!("order.wait.{t}"))
                    {
                        "monitoring"
                    } else {
                        "done"
                    };
                    status.insert(t, st.into());
                }
            }
        }
        if !ub_for_refs.is_empty() {
            for (reply, _) in last.values() {
                let (rel, pr, commit) = super::done::extract_github_refs(reply);
                for rk in rel.into_iter().chain(pr).chain(commit) {
                    let k = super::escalate::private_told_key(&ub_for_refs, &rk);
                    if !set.contains_key(&k) && !preloaded.contains_key(&k) {
                        preloaded.insert(k.clone(), input.settings.get(&k).map(|v| v.into_owned()));
                    }
                }
            }
        }
        Facts { names, threads, roots, recent, set, preloaded, last, status, parents, viewed, last_output, running_or_failed: Some(running_or_failed), board_by_bot: Some(board_by_bot), triage_audit, triage_queues: None }
    }
    /// Decide on the world as it is, commit the step, let the world go
    pub(crate) async fn decide(self: &Arc<Self>, report: &[String], f: impl FnOnce(&mut Ctx) -> Step) -> Vec<RouteOut> { self.decide_with(report, |c| ((), f(c))).await.1 }
    /// the same, for a decision that also answers its caller (a tool)
    pub(crate) async fn decide_with<T>(self: &Arc<Self>, report: &[String], f: impl FnOnce(&mut Ctx) -> (T, Step)) -> (T, Vec<RouteOut>) { self.decide_acc(report, true, f).await }
    /// `accounts`: Accounts.created binds what the step creates; a step's own after-work (Run.after) comes past it in , and a back office it makes has only its explicit binding
    async fn decide_acc<T>(self: &Arc<Self>, report: &[String], accounts: bool, f: impl FnOnce(&mut Ctx) -> (T, Step)) -> (T, Vec<RouteOut>) {
        self.decide_acc_at_extra(report, &[], accounts, now_s(), f).await
    }
    async fn decide_acc_at_extra<T>(self: &Arc<Self>, report: &[String], extra: &[String], accounts: bool, now: u64, f: impl FnOnce(&mut Ctx) -> (T, Step)) -> (T, Vec<RouteOut>) {
        self.decide_acc_at_extra_with(report, extra, accounts, now, None, f).await
    }
    async fn decide_acc_at_extra_with<T>(self: &Arc<Self>, report: &[String], extra: &[String], accounts: bool, now: u64, triage_queues: Option<Vec<(String, String)>>, f: impl FnOnce(&mut Ctx) -> (T, Step)) -> (T, Vec<RouteOut>) {
        self.decide_acc_at_extra_preload(report, extra, &[], accounts, now, triage_queues, f).await
    }
    pub(super) async fn decide_acc_at_extra_preload<T>(self: &Arc<Self>, report: &[String], extra: &[String], preload_keys: &[String], accounts: bool, now: u64, triage_queues: Option<Vec<(String, String)>>, f: impl FnOnce(&mut Ctx) -> (T, Step)) -> (T, Vec<RouteOut>) {
        let (t, outs) = self.decide_recorded(report, extra, preload_keys, accounts, now, triage_queues, f).await;
        (t, outs.unwrap_or_default())
    }
    /// None distinguishes a failed commit from a successful action with no further deliveries.
    pub(super) async fn decide_recorded<T>(self: &Arc<Self>, report: &[String], extra: &[String], preload_keys: &[String], accounts: bool, now: u64, triage_queues: Option<Vec<(String, String)>>, f: impl FnOnce(&mut Ctx) -> (T, Step)) -> (T, Option<Vec<RouteOut>>) {
        let _tx = self.tx_lock().await;
        let input = { let w = self.world_read().await; FactsInput::from_world(&w) };
        let mut facts = self.facts_from_extra_preload(input, report, extra, preload_keys, now).await;
        facts.triage_queues = triage_queues;
        let (t, mut st, deferred_briefs) = {
            let w = self.world_read().await;
            let seq = self.hub.store.len() as u64;
            let mut ctx = Ctx::new_deferred(&w, &facts, now, seq);
            let (t, st) = f(&mut ctx);
            (t, st, ctx.take_deferred_briefs())
        };
        let cs = if accounts { self.accounts_created(st.cs).await } else { st.cs }; // Accounts.created: a run's thread starts on the default account
        if !cs.is_empty() && self.hub.commit_many(&cs).await.is_err() { eprintln!("mail: routing could not be committed"); return (t, None) }
        drop(_tx);
        // Render deferred `run_brief`s (BM25 over memories + preferences + formatting) completely OFF `bots.world` and `tx_lock`.
        if !deferred_briefs.is_empty() {
            let mut by_th: std::collections::HashMap<String, String> = deferred_briefs
                .into_iter()
                .map(|b| {
                    let head = b.render();
                    (b.thread, head)
                })
                .collect();
            for o in &mut st.outs {
                if let RouteOut::RunStart { thread, head, .. } = o {
                    if let Some(rendered) = by_th.remove(thread) {
                        *head = rendered;
                    }
                }
            }
        }
        (t, Some(st.outs))
    }
    /// The minute tick: an owner's queue with nothing live or held starts its next input (one the run cap kept waiting, Ctx::run_capped).
    /// Pre-checks `triage.queue.*` via a cheap `DiskMap` Arc clone outside `bots.world`, skipping `decide()` / `facts_from()` completely when idle.
    pub async fn queues_due(self: &Arc<Self>) {
        if crate::copy::on() { return }
        let (live_bot_threads, settings) = {
            let w = self.world_read().await;
            let bots: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            (bots, w.settings.clone())
        };
        let (ub, ub_is_triage_owner) = resolve_uber_off_lock(&settings, &live_bot_threads);
        if ub.is_empty() || !ub_is_triage_owner { return }
        let queue_entries = settings.entries_with_prefix("triage.queue.");
        let has_ready = queue_entries.iter().any(|(k, raw)| {
            if raw.len() <= 2 { return false }
            let Ok(parts) = serde_json::from_str::<Vec<String>>(&k[13..]) else { return false };
            let Ok([bot, conv]) = <[String; 2]>::try_from(parts) else { return false };
            if bot != ub { return false }
            let non_empty = serde_json::from_str::<serde_json::Value>(raw).ok().and_then(|v| v.as_array().map(|a| !a.is_empty())).unwrap_or(false);
            if !non_empty { return false }
            settings.get(&Ctx::hold_key(&bot, &conv)).map_or(true, |v| v.is_empty())
        });
        if !has_ready { return }
        let outs = self.decide_acc_at_extra_with(&[], &[], true, now_s(), Some(queue_entries), |c| {
            let mut st = Step::none();
            for (bot, conv) in c.queues() { st.outs.push(RouteOut::RunNext { bot, conv }) }
            ((), st)
        }).await.1;
        self.perform(outs).await
    }
    /// Mail.route for a header just filed
    pub async fn route_body(self: &Arc<Self>, body: Body) {
        let report: Vec<String> = super::done::triage_end_thread_of_hdr(&body.mail)
            .or_else(|| {
                (body.mail.kind == "launch").then(|| super::done::launch_report_thread_of(&body)).flatten()
            })
            .into_iter().collect();
        let extra: Vec<String> = body.mail.from.strip_prefix("thread:").map(str::to_string).into_iter().collect();
        let mut report = report;
        if let Some(t) = extra.first() { if !report.contains(t) && self.world_read().await.loops.contains_key(t) { report.push(t.clone()) } }
        let mut preload_keys: Vec<String> = Vec::with_capacity(24);
        preload_keys.push(format!("owner.mail.id.{}", body.mail.id));
        preload_keys.push(super::done::item_key(&body.mail.id));
        let (rel_ref, pr_ref, commit_ref) = super::done::extract_github_refs(&body.text);
        let body_refs: Vec<String> = rel_ref.into_iter().chain(pr_ref).chain(commit_ref).collect();
        let mut push_bot_keys = |bot: &str| {
            preload_keys.push(Ctx::hold_key(bot, &body.mail.conv));
            preload_keys.push(Ctx::queue_key(bot, &body.mail.conv));
            preload_keys.push(Ctx::triage_key(bot, &body.mail.id));
            preload_keys.push(Ctx::triage_key(bot, &format!("queue-missing:{}", body.mail.conv)));
            preload_keys.push(Ctx::triage_key(bot, &format!("delivery-failed:{}", body.mail.id)));
            preload_keys.push(format!("told.mail-runs-{bot}"));
            preload_keys.push(format!("told.mail-person-{bot}-{}", body.mail.conv));
            preload_keys.push(super::done::batch_key(bot));
            preload_keys.push(super::done::due_key(bot));
            preload_keys.push(super::done::pending_key(bot));
            preload_keys.push(super::gate::batch_key(bot));
            preload_keys.push(super::gate::due_key(bot));
            preload_keys.push(super::gate::last_key(bot));
            preload_keys.push(super::gate::last_urgent_key(bot));
            for th in &report {
                preload_keys.push(super::done::end_key(bot, th));
                preload_keys.push(super::done::told_at_key(bot, th));
                preload_keys.push(super::done::fallback_at_key(bot, th));
                preload_keys.push(super::escalate::private_told_key(bot, &format!("thread:{th}")));
            }
            for rk in &body_refs {
                preload_keys.push(super::escalate::private_told_key(bot, rk));
            }
        };
        if let Some(bot) = body.mail.to.strip_prefix("bot:") {
            push_bot_keys(bot);
        } else if body.mail.to.starts_with("room:") {
            for part in &body.conv.parts {
                if let Some(bot) = part.strip_prefix("bot:") {
                    push_bot_keys(bot);
                }
            }
        }
        let outs = self.decide_acc_at_extra_preload(&report, &extra, &preload_keys, true, now_s(), None, |c| ((), c.route(&body))).await.1; self.perform(outs).await;
        self.done_tick().await; // what needs the person goes now, with facts of its own for every card that goes with it
        self.arm_done_timer().await;
    }
    /// Run.queue.start for RunNext
    pub async fn run_next(self: &Arc<Self>, bot: String, conv: String) {
        let preload_keys = vec![
            Ctx::hold_key(&bot, &conv),
            Ctx::queue_key(&bot, &conv),
            Ctx::triage_key(&bot, &format!("queue-missing:{conv}")),
            format!("told.mail-person-{bot}-{conv}"),
        ];
        let outs = self.decide_acc_at_extra_preload(&[], &[], &preload_keys, true, now_s(), None, |c| ((), c.queue_start(&bot, &conv))).await.1;
        self.perform(outs).await
    }
    pub(crate) fn perform(self: &Arc<Self>, outs: Vec<RouteOut>) -> crate::api::Fut<'_, ()> { Box::pin(async move {
        for o in outs {
            match o {
                RouteOut::RunStart { thread, conv, head } => { let me = self.clone(); self.job(async move { me.run_start(thread, conv, head).await }); }
                RouteOut::RunNext { bot, conv } => { let me = self.clone(); self.job(async move { me.run_next(bot, conv).await }); }
                RouteOut::OwnerMail => self.owner_kick(),
                RouteOut::Deliver { thread, msg, text, origin, system } => { if let Err(e) = self.inbox_deliver_role(system, &thread, &msg, &text, Some(origin)).await { eprintln!("mail: delivery to a run failed: {e}") } }
                RouteOut::Note { thread, id, text } => { if let Err(e) = self.inbox_note(&thread, &id, &text).await { eprintln!("mail: a note could not ride: {e}") } }
                RouteOut::Ride { thread, id, text } => { if let Err(e) = self.inbox_ride(&thread, &id, &text).await { eprintln!("mail: a note could not ride: {e}") } }
                RouteOut::File { o, addr, text, msg, want, after, conv } => { let tx = self.tx_lock().await; if let Err(e) = self.file_in_tx(&tx, now_s(), &o, &addr, &text, &msg, &want, after, &conv).await { eprintln!("bots: could not file a mail: {e}") } }
            }
        }
    }) }
    /// What the log's new lines ask of the mailroom (Run.after, Run.fallback): a run's end, a managed thread's ask, another bot's report, a lane cut off
    pub async fn after_steps(self: &Arc<Self>) {
        let (steps, on) = self.take_steps().await;
        if crate::copy::on() || steps.is_empty() { return }
        let mut report: Vec<String> = steps.iter().filter_map(|s| match s { StepEnd::Turn { thread, .. } | StepEnd::Fallback { thread, .. } => Some(thread.clone()), _ => None }).collect();
        if on && steps.iter().any(|s| matches!(s, StepEnd::Turn { thread, .. } if thread.starts_with("mailcoord-"))) {
            let (live_bot_threads, settings) = {
                let w = self.world_read().await;
                let bots: std::collections::HashMap<String, String> = w.bots.values()
                    .filter(|b| !b.deleted)
                    .map(|b| (b.id.clone(), b.thread.clone()))
                    .collect();
                (bots, w.settings.clone())
            };
            let (ub, _) = resolve_uber_off_lock(&settings, &live_bot_threads);
            if !ub.is_empty() {
                if let Some(raw) = settings.get(&super::done::batch_key(&ub)) {
                    if let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(&raw) {
                        for i in arr {
                            if let Some(th) = i["thread"].as_str().filter(|t| !t.is_empty()) {
                                let s = th.to_string();
                                if !report.contains(&s) { report.push(s); }
                            }
                        }
                    }
                }
            }
        }
        let mut preload_keys: Vec<String> = Vec::with_capacity(steps.len() * 8);
        for s in &steps {
            match s {
                StepEnd::Turn { thread, run, .. } | StepEnd::Fallback { thread, run } => {
                    preload_keys.push(format!("triage.end.last.{thread}"));
                    preload_keys.push(super::done::lane_key(thread));
                    preload_keys.push(super::done::handed_key(thread));
                    preload_keys.push(super::escalate::note_key(thread));
                    preload_keys.push(super::escalate::said_key(thread));
                    if thread.starts_with("mailcoord-") { preload_keys.push(format!("mail.private.input.{thread}")) }
                    if let Some(r) = run {
                        preload_keys.push(format!("run.bound.{}", r.thread));
                        preload_keys.push(format!("run.escalated.{}", r.thread));
                        preload_keys.push(format!("run.forwarded.{}", r.thread));
                        preload_keys.push(super::escalate::disposition_key(&r.thread, &r.mail));
                        preload_keys.push(Ctx::triage_key(&r.bot, &r.mail));
                        preload_keys.push(Ctx::queue_key(&r.bot, &r.conv));
                        preload_keys.push(Ctx::hold_key(&r.bot, &r.conv));
                        preload_keys.push(format!("told.mail-person-{}-{}", r.bot, r.conv));
                    }
                }
                StepEnd::Ask { .. } | StepEnd::RoomReply { .. } => {}
            }
        }
        let over: Vec<String> = steps.iter().filter_map(|s| match s { StepEnd::Turn { thread, state, .. } if state != "running" => Some(thread.clone()), _ => None }).collect();
        let ended: Vec<String> = steps.iter().filter_map(|s| match s { StepEnd::Turn { thread, state, .. } if (state == "completed" || state == "failed") && ephemeral(thread) => Some(thread.clone()), _ => None }).collect();
        let answers: Vec<(String, String, usize)> = steps.iter().filter_map(|s| match s { StepEnd::RoomReply { thread, room, line } => Some((thread.clone(), room.clone(), *line)), _ => None }).collect();
        let (_, outs) = self.decide_acc_at_extra_preload(&report, &[], &preload_keys, false, now_s(), None, |c| {
            let mut st = Step::none();
            for s in steps { match s {
                StepEnd::Turn { thread, state, run } => {
                    // the line the turn leaves on its project (bots/projindex.rs): `last_state` only, decided here under the step's lock from what the step read
                    if let Some(ev) = crate::bots::projindex::noted(c.w, c.f, &thread, &state, c.now) { st.cs.push(ev) }
                    if on && (state == "completed" || state == "failed") {
                        if let Some(r) = &run { let e = c.run_ended(r, &state); st = st.cat(e) }
                        let b = c.triage_bot_end(&thread, &state); st = st.cat(b);
                        let t = c.triage_thread_end(&thread, &state); st = st.cat(t);
                    }
                    let l = c.private_lost(&thread, &state); st = st.cat(l);
                }
                StepEnd::Ask { id, thread, tool, detail } => { if on && tool != "settings_proposal" { let a = c.triage_ask(&id, &thread, &tool, &detail); st = st.cat(a) } }
                StepEnd::Fallback { thread, run } => { if let Some(r) = &run { let turn = c.th(&thread).turn; let e = c.run_ended(r, &turn); st = st.cat(e) } }
                StepEnd::RoomReply { .. } => {}
            } }
            ((), st)
        }).await;
        self.perform(outs).await;
        if !over.is_empty() { self.close_run_questions(Some(&over)).await }
        self.loops_tick().await;
        self.arm_done_timer().await;
        // Room.answer: the person asked in a room and the bot answered only in its own chat, where they do not look: its reply is posted in the room as the bot's own room_post
        let answers = if answers.is_empty() || self.hub.setting("room.answer").await.map_or(false, |v| v == "off") { vec![] } else { answers }; // the setting `room.answer` = off leaves replies where the bot wrote them
        for (thread, room, line) in answers {
            let text = self.hub.store.get(line - 1).ok().and_then(|l| serde_json::from_str::<serde_json::Value>(&l).ok()).and_then(|e| e["text"].as_str().map(str::to_string)).unwrap_or_default();
            if text.trim().is_empty() { continue }
            let (ok, r) = self.tool_call(&thread, "room_post", &json!({"room": room, "text": text})).await;
            if !ok { eprintln!("bots: a room answer could not be posted: {r}") }
        }
        // a mail run or back office that ended keeps no agent process: one is left per run otherwise, and an uberbot's routines start several an hour. A later delivery resumes it by its session.
        let idle_ended: Vec<String> = if ended.is_empty() {
            Vec::new()
        } else {
            let m = self.hub.model().await;
            ended.into_iter().filter(|th| m.threads.get(th).map_or(true, |t| t.turn != "running")).collect()
        };
        for th in idle_ended { self.inbox.retire(&th).await }
    }
    /// Follows the log for `after_steps`. The start's fold owes nothing: what it folded is dropped first.
    pub fn start_after(self: &Arc<Self>) {
        if crate::copy::on() { return }
        let (me, mut rx) = (Arc::downgrade(self), self.hub.subscribe());
        tokio::spawn(async move { loop {
            match rx.recv().await { Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {} Err(_) => return }
            while matches!(rx.try_recv(), Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_))) {}
            let Some(b) = me.upgrade() else { return };
            #[cfg(test)] let n = b.hub.store.len();
            b.after_steps().await;
            #[cfg(test)] b.quiet.after.fetch_max(n, std::sync::atomic::Ordering::SeqCst);
        } });
    }
    /// A mailroom job in the background (a routed header, a run's start, the queue's next, the outbox walk). The same `tokio::spawn` outside tests; in a test it is counted, so `idle` knows when it is done.
    pub(crate) fn job(self: &Arc<Self>, f: impl std::future::Future<Output = ()> + Send + 'static) {
        #[cfg(test)] { let g = Busy::new(&self.quiet.busy); tokio::spawn(async move { let _g = g; f.await }); }
        #[cfg(not(test))] { tokio::spawn(f); }
    }
    /// Test only: every reaction the mailroom owes is done. The follower has answered the log up to its current end (`after_steps`, with what it performed) and no counted job
    /// (`job`) is in flight, twice in a row 30 ms apart. Bounded at 180 s: a stuck reaction fails the test instead of hanging it.
    #[cfg(test)] pub(crate) async fn idle(&self) {
        use std::sync::atomic::Ordering::SeqCst;
        let quiet = || self.quiet.busy.load(SeqCst) == 0 && self.quiet.after.load(SeqCst) >= self.hub.store.len();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(180); let mut calm = 0;
        while std::time::Instant::now() < end {
            calm = if quiet() { calm + 1 } else { 0 }; if calm >= 2 { return }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
        panic!("the mailroom never settled: {} job(s) in flight, followed to line {} of {}", self.quiet.busy.load(SeqCst), self.quiet.after.load(SeqCst), self.hub.store.len())
    }
    /// The questions of triage runs that are over are closed, unanswered: nobody waits for them (the run's input went to the private lane as the run asked, or
    /// at its end) and the run is in no list the person sees. `only`: these threads; None: all, at a start. A private lane's question, a worker's, an approval and a
    /// question of a turn that still runs stay as they are.
    async fn close_run_questions(&self, only: Option<&[String]>) {
        if crate::copy::on() { return }
        let _tx = self.tx_lock().await; let now = now_s();
        let (mut over, mut left): (Vec<(String, String)>, std::collections::HashMap<String, usize>) = (vec![], Default::default());
        {
            let w = self.world_read().await;
            for (id, (th, kind, _)) in w.asks.iter().filter(|(_, a)| a.2 && only.map_or(true, |o| o.contains(&a.0))) {
                if th.starts_with("mailcoord-") || w.mail.run_of(th).is_none() { continue }
                if kind != "approval" && w.ask_text.get(id).is_some_and(|t| crate::agents::ask::is_question_tool(&t.0)) { over.push((id.clone(), th.clone())) } else { *left.entry(th.clone()).or_default() += 1 }
            }
        }
        if over.is_empty() { return }
        { let m = self.hub.model().await; over.retain(|(_, th)| m.threads.get(th).is_some_and(|t| t.turn != "running")) }
        over.sort(); let mut evs: Vec<serde_json::Value> = vec![];
        for (id, _) in &over {
            evs.push(json!({"$":"AskClosed","id":id,"answer":"","at":now}));
            let sel = crate::agents::ask::sel_key(id); if self.hub.setting(&sel).await.is_some_and(|v| !v.is_empty()) { evs.push(json!({"$":"SettingSet","key":sel,"value":"","at":now})) }
        }
        let mut ths: Vec<&String> = over.iter().map(|o| &o.1).collect(); ths.sort(); ths.dedup();
        for th in ths { evs.push(json!({"$":"PendingChanged","thread":th,"count":left.get(th).copied().unwrap_or(0),"at":now})) }
        if !evs.is_empty() { if let Err(e) = self.hub.commit_many(&evs).await { eprintln!("mail: the questions of finished runs could not be closed: {e:#}") } }
    }
    /// Run.recover, at a start: `cut` are the threads the restart interrupted. A run among them is told as cut off; a bound run whose end no step answered (a crash between the turn's end and
    /// its answer: answering again changes nothing once answered) is answered now; with the carry on a queue with nothing live goes on (Run.queue.recover).
    pub async fn run_recover(self: &Arc<Self>, cut: &[String]) {
        if crate::copy::on() || crate::guard::safe() { return }
        self.close_run_questions(None).await;
        // Snapshot only the O(1) `DiskMap` Arc and live bot table under `bots.world` (zero DiskMap preads,
        // zero cloning of historical dead runs under lock).
        let (settings, live_bot_threads) = {
            let w = self.world_read().await;
            let bots: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            (w.settings.clone(), bots)
        };
        let (ub, ub_is_triage_owner) = resolve_uber_off_lock(&settings, &live_bot_threads);
        let on = settings.get("mail.on").as_deref() == Some("on") || !ub.is_empty();
        if !on { return }
        let carry = self.hub.setting("restart.continue").await.map_or(true, |v| v != "off");
        // Find undisposed bound triage runs completely off-lock using the O(1) cloned `DiskMap`
        // so `bots.world` never scans or clones thousands of historical dead runs.
        let undisposed_bound: Vec<(String, String)> = if ub_is_triage_owner {
            settings.entries_with_prefix("run.bound.")
                .into_iter()
                .filter_map(|(k, mail)| {
                    if mail.is_empty() { return None }
                    let th = k.strip_prefix("run.bound.")?;
                    if settings.get(&super::escalate::disposition_key(th, &mail)).map_or(true, |v| v.is_empty())
                        && settings.get(&Ctx::triage_key(&ub, &mail)).map_or(true, |v| v.is_empty())
                    {
                        Some((th.to_string(), mail))
                    } else {
                        None
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let runs: Vec<_> = if cut.is_empty() && undisposed_bound.is_empty() {
            Vec::new()
        } else {
            let w = self.world_read().await;
            let mut out = Vec::with_capacity(cut.len() + undisposed_bound.len());
            let mut seen = std::collections::HashSet::with_capacity(cut.len() + undisposed_bound.len());
            for th in cut {
                if let Some(r) = w.mail.runs.get(th) {
                    if seen.insert(r.thread.clone()) {
                        out.push(r.clone());
                    }
                }
            }
            for (th, bound_mail) in &undisposed_bound {
                if seen.contains(th) { continue }
                if let Some(r) = w.mail.runs.get(th) {
                    if !r.live && r.bot == ub && r.mail == *bound_mail {
                        seen.insert(r.thread.clone());
                        out.push(r.clone());
                    }
                }
            }
            out
        };
        let mut preload_keys: Vec<String> = Vec::with_capacity(runs.len() * 11 + 8);
        let triage_queues = if carry {
            let entries = settings.entries_with_prefix("triage.queue.");
            for (k, raw) in &entries {
                if raw.len() <= 2 { continue }
                if let Ok(parts) = serde_json::from_str::<Vec<String>>(&k[13..]) {
                    if let Ok([bot, conv]) = <[String; 2]>::try_from(parts) {
                        preload_keys.push(Ctx::hold_key(&bot, &conv));
                    }
                }
            }
            Some(entries)
        } else {
            None
        };
        let has_queued = triage_queues.as_ref().is_some_and(|qs| {
            qs.iter().any(|(_, raw)| {
                raw.len() > 2 && serde_json::from_str::<serde_json::Value>(raw).ok().and_then(|v| v.as_array().map(|a| !a.is_empty())).unwrap_or(false)
            })
        });
        if runs.is_empty() && !has_queued { return }
        let report: Vec<String> = cut.to_vec();
        let mut extra: Vec<String> = Vec::with_capacity(runs.len());
        for r in &runs {
            extra.push(r.thread.clone());
            preload_keys.push(format!("run.bound.{}", r.thread));
            preload_keys.push(format!("run.escalated.{}", r.thread));
            preload_keys.push(format!("run.forwarded.{}", r.thread));
            preload_keys.push(super::escalate::disposition_key(&r.thread, &r.mail));
            preload_keys.push(Ctx::triage_key(&r.bot, &r.mail));
            preload_keys.push(Ctx::queue_key(&r.bot, &r.conv));
            preload_keys.push(Ctx::hold_key(&r.bot, &r.conv));
            preload_keys.push(super::done::lane_key(&r.thread));
            preload_keys.push(super::done::handed_key(&r.thread));
            preload_keys.push(super::escalate::note_key(&r.thread));
            preload_keys.push(super::escalate::said_key(&r.thread));
        }
        let outs = self.decide_acc_at_extra_preload(&report, &extra, &preload_keys, true, now_s(), triage_queues, |c| ((), {
            let mut st = Step::none();
            for r in &runs {
                let turn = c.th(&r.thread).turn;
                if cut.contains(&r.thread) { if !c.private_is(&r.thread) && c.runs_on(&r.bot) { let s = c.run_recover(&crate::bots::mail::mailbox::Run { live: true, ..r.clone() }, carry); st = st.cat(s) } let l = c.private_lost(&r.thread, "interrupted"); st = st.cat(l) }
                else if !r.live && c.triage_owner(&r.bot) && c.triage_bound(r) && (turn == "completed" || turn == "failed") && !c.disposition_current(r).is_empty() { let s = c.run_ended(&crate::bots::mail::mailbox::Run { live: true, ..r.clone() }, &turn); st = st.cat(s) }
            }
            if carry { for (bot, conv) in c.queues() { st.outs.push(RouteOut::RunNext { bot, conv }) } }
            st
        })).await.1;
        self.perform(outs).await
    }
    /// RunJob.read: the bound input's exact body, else the conversation's last 20 (newest first); then Run.start
    async fn run_start(self: &Arc<Self>, th: String, conv: String, head: String) {
        let settings = { self.world_read().await.settings.clone() };
        let bound = settings.get(&format!("run.bound.{th}")).map(|v| v.into_owned()).unwrap_or_default();
        let home = self.hub.cfg.home.clone(); let (c2, b2) = (conv.clone(), bound.clone());
        let read = tokio::task::spawn_blocking(move || {
            let p = store::path(&home, &c2); if !p.exists() { return Err(format!("missing {}", p.display())) }
            let bs = store::read(&p);
            if b2.is_empty() { Ok(bs.into_iter().rev().take(20).collect::<Vec<_>>()) } else { bs.into_iter().find(|b| b.mail.id == b2).map(|b| vec![b]).ok_or_else(|| "triggering mail body unavailable".to_string()) }
        }).await.unwrap_or_else(|_| Err("read failed".into()));
        let now = now_s();
        match read {
            Err(e) => { let id = crate::agents::lines::hub_id("run-read", now, self.hub.store.len() as u64);
                let _ = self.hub.commit_many(&[json!({"$":"ActivityLogged","thread":th,"act":id,"tone":"error","kind":"mail","summary":format!("triggering mail body unavailable: {e}"),"at":now}),
                    json!({"$":"TurnChanged","thread":th,"state":"failed","at":now}), json!({"$":"ThreadSettled","id":th,"manual":false,"at":now})]).await; }
            Ok(bs) => self.run_ready(th, head, bs).await,
        }
    }
    /// Run.start.on (Run.ready): the first turn of a live run still waiting for its brief
    async fn run_ready(self: &Arc<Self>, th: String, head: String, bs: Vec<Body>) {
        let (live, settings, now, seq) = {
            let w = self.world_read().await;
            (w.mail.run_of(&th).map_or(false, |r| r.live), w.settings.clone(), now_s(), self.hub.store.len() as u64)
        };
        let ready = live && settings.get(&format!("run.pending.{th}")).as_deref() == Some("on");
        if !ready { return }
        // Run.pending.text: what reached the run while it waited for its brief, newest first
        let pending: String = self.hub.page(&th, 0, 32).await.map(|p| p.rows.iter().filter(|r| r.kind == "msg" && r.thread == th).map(|r| format!("{}\n", super::route::take_chars(&r.text, 2000))).collect()).unwrap_or_default();
        let bodies: String = bs.iter().map(|b| format!("\n[mail {} from {}]\n{}", b.mail.id, b.mail.from, super::route::take_chars(&b.text, 4000))).collect();
        let text = format!("{head}{}\n<mail_history newest-first>\n{}\n</mail_history>", super::route::take_chars(&pending, 2000), super::route::take_chars(&bodies, 8000));
        if self.hub.commit(&json!({"$":"SettingSet","key":format!("run.pending.{th}"),"value":"","at":now})).await.is_err() { return }
        let msg = crate::agents::lines::hub_id("brief", now, seq);
        if let Err(e) = self.inbox_deliver_raw(&th, &msg, &text, None).await { eprintln!("mail: a run could not be started: {e}") }
    }
}

#[cfg(test)]
mod perf_tests {
    use super::*;
    use crate::{bots::rpc::Inbox, hub::{Cfg, Hub, TestHub}};
    use std::sync::Arc;

    struct NoopInbox;
    impl Inbox for NoopInbox {
        fn deliver<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: Option<(String, String, String)>) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn stop<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
    }

    #[test]
    fn next_deadline_from_matches_next_deadline() {
        let mut w = World::default();
        w.apply("BotSet", &json!({"id":"bub","name":"Bub","thread":"tb","at":1}));
        w.apply("SettingSet", &json!({"key":"uber.bot","value":"bub","at":1}));
        w.apply("SettingSet", &json!({"key":super::super::done::due_key("bub"),"value":"200","at":1}));
        w.apply("SettingSet", &json!({"key":super::super::gate::due_key("bub"),"value":"300","at":1}));
        w.apply("SettingSet", &json!({"key":super::super::done::pending_key("bub"),"value":json!([{"due_at":250}]).to_string(),"at":1}));
        assert_eq!(super::super::done::next_deadline(&w, "bub"), 200);
        assert_eq!(super::super::done::next_deadline_from("bub", &[], &w.settings), 200);

        // Live private done lane suppresses done::due_key so next_deadline picks pending (250)
        w.apply("SettingSet", &json!({"key":"mail.private.owner.mailcoord-bub-1","value":"bub","at":1}));
        w.apply("SettingSet", &json!({"key":super::super::done::lane_key("mailcoord-bub-1"),"value":"{\"key\":\"k\"}","at":1}));
        w.apply("RunSet", &json!({"thread":"mailcoord-bub-1","bot":"bub","conv":"c1","mail":"m1","at":1}));
        assert_eq!(super::super::done::next_deadline(&w, "bub"), 250);
        assert_eq!(
            super::super::done::next_deadline_from("bub", &["mailcoord-bub-1".into()], &w.settings),
            250
        );
        assert_eq!(super::super::done::next_deadline_from("", &[], &w.settings), 0);
    }

    #[tokio::test]
    async fn run_recover_filters_2000_historical_runs_and_preserves_exact_recovery() {
        let home = crate::plat::tmp::dir("run-recover-2000");
        let hub = Hub::start(
            Cfg { home: home.to_path_buf(), version: "0.15.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let hub = TestHub::new(hub, home);
        let now = 1_750_000_000u64;
        let mut evs = vec![
            json!({"$":"ThreadCreated","id":"tb","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now}),
            json!({"$":"BotSet","id":"bub","name":"Bub","thread":"tb","at":now}),
            json!({"$":"SettingSet","key":"uber.bot","value":"bub","at":now}),
            json!({"$":"SettingSet","key":"mail.on","value":"on","at":now}),
        ];
        // 1,999 historical dead bound runs that were already disposed
        for i in 0..1999u32 {
            let th = format!("run-hist-{i:04}");
            let mail = format!("m-hist-{i:04}");
            let conv = format!("conv-hist-{i:04}");
            evs.push(json!({"$":"RunSet","thread":th,"bot":"bub","conv":conv,"mail":mail,"at":now - 1000}));
            evs.push(json!({"$":"SettingSet","key":format!("run.bound.{th}"),"value":mail,"at":now - 1000}));
            evs.push(json!({"$":"SettingSet","key":super::super::escalate::disposition_key(&th, &mail),"value":"done","at":now - 900}));
            evs.push(json!({"$":"TurnChanged","thread":th,"state":"completed","at":now - 900}));
        }
        // 1 crashed bound run (completed turn, NOT disposed) that MUST be recovered
        evs.push(json!({"$":"ThreadCreated","id":"run-crashed","project":"","title":"Crashed","env":"local","branch":"","worktree":"","provider":"claude","model":"haiku","at":now - 50}));
        evs.push(json!({"$":"MailPosted","id":"m-crashed","conv":"conv-crashed","from":"person","to":"bot:bub","kind":"note","want":"act","head":"h","at":now - 50}));
        evs.push(json!({"$":"RunSet","thread":"run-crashed","bot":"bub","conv":"conv-crashed","mail":"m-crashed","at":now - 50}));
        evs.push(json!({"$":"SettingSet","key":"run.bound.run-crashed","value":"m-crashed","at":now - 50}));
        evs.push(json!({"$":"TurnChanged","thread":"run-crashed","state":"completed","at":now - 40}));
        // 1 queued conversation that MUST start when carry is on
        evs.push(json!({"$":"MailPosted","id":"m-queued","conv":"conv-queued","from":"person","to":"bot:bub","kind":"note","want":"act","head":"qh","at":now - 30}));
        evs.push(json!({"$":"SettingSet","key":Ctx::queue_key("bub", "conv-queued"),"value":json!(["m-queued"]).to_string(),"at":now - 30}));
        hub.commit_many(&evs).await.unwrap();

        let bots = Bots::start_with((*hub).clone(), Arc::new(NoopInbox)).await;
        let t0 = std::time::Instant::now();
        bots.run_recover(&[]).await;
        bots.idle().await;
        let elapsed = t0.elapsed();
        eprintln!("run_recover (2000 historical runs + 1 crashed + 1 queued): {elapsed:?}");

        let w = bots.world_read().await;
        assert_eq!(w.setting("run.forwarded.run-crashed", ""), "m-crashed", "crashed bound run must be recovered");
        assert!(
            w.mail.runs.values().any(|r| r.bot == "bub" && r.conv == "conv-queued" && r.mail == "m-queued"),
            "queued conversation must be started when carry=on"
        );
        assert_eq!(w.setting(&Ctx::queue_key("bub", "conv-queued"), ""), "[]", "queued item must be dequeued");
        assert!(w.setting("run.forwarded.run-hist-0000", "").is_empty(), "historical disposed runs must not be re-forwarded");
    }

    #[tokio::test]
    async fn route_body_preloads_all_done_and_tell_diskmap_keys() {
        let home = crate::plat::tmp::dir("route-preload");
        let hub = Hub::start(
            Cfg { home: home.to_path_buf(), version: "0.15.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let hub = TestHub::new(hub, home);
        let now = 1_750_000_000u64;
        hub.commit_many(&[
            json!({"$":"ThreadCreated","id":"tb","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now}),
            json!({"$":"BotSet","id":"bub","name":"Bub","thread":"tb","at":now}),
            json!({"$":"SettingSet","key":"uber.bot","value":"bub","at":now}),
            json!({"$":"SettingSet","key":"mail.on","value":"on","at":now}),
        ]).await.unwrap();
        let bots = Bots::start_with((*hub).clone(), Arc::new(NoopInbox)).await;
        let input = { let w = bots.world_read().await; FactsInput::from_world(&w) };
        let th = "t-worker-1";
        let mid = format!("triage-end:{th}:{now}-1");
        let preload = vec![
            format!("owner.mail.id.{mid}"),
            super::super::done::item_key(&mid),
            super::super::done::end_key("bub", th),
            super::super::done::told_at_key("bub", th),
            super::super::done::fallback_at_key("bub", th),
            super::super::escalate::private_told_key("bub", &format!("thread:{th}")),
        ];
        let facts = bots.facts_from_extra_preload(input, &[th.into()], &[], &preload, now).await;
        for k in [
            "uber.bot".to_string(),
            "update.probation".to_string(),
            super::super::done::batch_key("bub"),
            super::super::done::due_key("bub"),
            super::super::done::pending_key("bub"),
            super::super::gate::batch_key("bub"),
            super::super::gate::due_key("bub"),
            super::super::gate::last_key("bub"),
            super::super::gate::last_urgent_key("bub"),
            super::super::done::item_key(&mid),
            super::super::done::end_key("bub", th),
            super::super::done::told_at_key("bub", th),
            super::super::done::fallback_at_key("bub", th),
            super::super::escalate::private_told_key("bub", &format!("thread:{th}")),
        ] {
            assert!(facts.preloaded.contains_key(&k), "key {k} must be preloaded off-lock");
        }
    }

    #[test]
    fn ctx_ram_methods_match_world_methods_with_preloaded_settings() {
        let mut w = World::default();
        w.apply("BotSet", &json!({"id":"bub","name":"Bub","thread":"tb","at":1}));
        w.apply("BotSet", &json!({"id":"dev","name":"Dev","thread":"td","at":1}));
        w.apply("SettingSet", &json!({"key":"uber.bot","value":"bub","at":1}));
        w.apply("SettingSet", &json!({"key":"mail.on","value":"on","at":1}));
        w.apply("SettingSet", &json!({"key":"mail.private.owner.mailcoord-bub-1","value":"bub","at":1}));
        w.apply("RunSet", &json!({"thread":"run-1","bot":"bub","conv":"c1","mail":"m1","at":1}));
        w.apply("RunSet", &json!({"thread":"mailcoord-bub-1","bot":"bub","conv":"c2","mail":"m2","at":1}));
        let mut f = Facts::default();
        f.preloaded.insert("uber.bot".into(), Some("bub".into()));
        f.preloaded.insert("mail.on".into(), Some("on".into()));
        f.preloaded.insert("update.probation".into(), None);
        f.preloaded.insert("mail.private.owner.mailcoord-bub-1".into(), Some("bub".into()));
        let c = Ctx::new(&w, &f, 100, 1);

        assert_eq!(c.uber_bot(), w.uber_bot());
        assert_eq!(c.triage_thread(), w.triage_thread());
        for bot in ["bub", "dev", "gone", ""] {
            assert_eq!(c.uber_is(bot), w.uber_is(bot), "uber_is({bot})");
            assert_eq!(c.triage_owner(bot), w.triage_owner(bot), "triage_owner({bot})");
        }
        for th in ["tb", "td", "run-1", "mailcoord-bub-1", "mailcoord-other-1", "user-th"] {
            assert_eq!(c.private_owner(th), w.private_owner(th), "private_owner({th})");
            assert_eq!(c.private_is(th), w.private_is(th), "private_is({th})");
            assert_eq!(c.triage_is(th), w.triage_is(th), "triage_is({th})");
            assert_eq!(c.chat_is(th), w.chat_is(th), "chat_is({th})");
            assert_eq!(c.managed(th), w.managed(th), "managed({th})");
        }
        assert_eq!(c.holder_me(), w.holder_me());

        let live_bot_threads: std::collections::HashMap<String, String> = w.bots.values()
            .filter(|b| !b.deleted)
            .map(|b| (b.id.clone(), b.thread.clone()))
            .collect();
        let (ub, is_owner) = resolve_uber_off_lock(&w.settings, &live_bot_threads);
        assert_eq!(ub, w.uber_bot());
        assert_eq!(is_owner, w.triage_owner(&ub));
    }

    #[tokio::test]
    async fn route_body_done_tick_and_arm_timer_zero_diskmap_fallbacks() {
        let home = crate::plat::tmp::dir("route-zero-fallbacks");
        let hub = Hub::start(
            Cfg { home: home.to_path_buf(), version: "0.15.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let hub = TestHub::new(hub, home);
        let now = 1_750_000_000u64;
        let th_work = "t-worker-42";
        let batch_json = json!([{"thread": th_work, "input": "m-prev", "lane": "mailcoord-bub-prev", "at": now - 10}]).to_string();
        let pend_json = json!([{"thread": th_work, "input": "m-pend", "lane": "mailcoord-bub-pend", "due_at": now - 1}]).to_string();
        hub.commit_many(&[
            json!({"$":"ThreadCreated","id":"tb","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now}),
            json!({"$":"ThreadCreated","id":th_work,"project":"","title":"Worker","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now}),
            json!({"$":"BotSet","id":"bub","name":"Bub","thread":"tb","at":now}),
            json!({"$":"SettingSet","key":"uber.bot","value":"bub","at":now}),
            json!({"$":"SettingSet","key":"mail.on","value":"on","at":now}),
            json!({"$":"SettingSet","key":super::super::done::batch_key("bub"),"value":batch_json,"at":now}),
            json!({"$":"SettingSet","key":super::super::done::due_key("bub"),"value":(now - 1).to_string(),"at":now}),
            json!({"$":"SettingSet","key":super::super::done::pending_key("bub"),"value":pend_json,"at":now}),
        ]).await.unwrap();
        let bots = Bots::start_with((*hub).clone(), Arc::new(NoopInbox)).await;

        let mid = format!("triage-end:{th_work}:{now}-1");
        let body = Body {
            conv: super::super::Conv {
                id: format!("triage:end:{th_work}"),
                subject: "Worker done".into(),
                kind: "triage".into(),
                parts: vec![format!("thread:{th_work}"), "bot:bub".into()],
                project: String::new(),
                tags: vec![],
                made: now,
                last: now,
                n: 1,
            },
            mail: super::super::Hdr {
                id: mid.clone(),
                conv: format!("triage:end:{th_work}"),
                from: format!("thread:{th_work}"),
                to: "bot:bub".into(),
                kind: "note".into(),
                r#ref: String::new(),
                want: "fyi".into(),
                head: "done".into(),
                size: 16,
                at: now,
            },
            text: "Finished fixing PR #42".into(),
        };

        let fallbacks = super::super::route::CTX_FALLBACK_COUNT.scope(std::cell::Cell::new(0), async {
            bots.route_body(body).await;
            bots.done_tick_at(now).await;
            bots.arm_done_timer().await;
            super::super::route::CTX_FALLBACK_COUNT.with(|c| c.get())
        }).await;
        assert_eq!(
            fallbacks,
            0,
            "route_body + done_tick_at + arm_done_timer must have 0 Ctx::setting DiskMap fallbacks under bots.world"
        );
    }

    #[tokio::test]
    async fn route_body_and_run_next_zero_diskmap_fallbacks_all_paths() {
        let dir = crate::plat::tmp::dir("route-body-run-next-zero-fb");
        let hub = Hub::start(
            Cfg {
                home: dir.to_path_buf(),
                version: "0.17.4".into(),
                commit: "c".into(),
                listen: "127.0.0.1:0".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        )
        .await
        .unwrap();
        let hub = TestHub::new(hub, dir);
        let now = 1_750_000_000u64;
        hub.commit_many(&[
            json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/tmp/p1","at":1}),
            json!({"$":"ThreadCreated","id":"tb","project":"p1","title":"Bub","provider":"claude","model":"opus","at":2}),
            json!({"$":"ThreadCreated","id":"td","project":"p1","title":"Dev","provider":"claude","model":"sonnet","at":3}),
            json!({"$":"BotSet","id":"bub","name":"Bub","thread":"tb","at":4}),
            json!({"$":"BotSet","id":"dev","name":"Dev","thread":"td","at":5}),
            json!({"$":"SettingSet","key":"uber.bot","value":"bub","at":6}),
            json!({"$":"SettingSet","key":"mail.on","value":"on","at":7}),
            json!({"$":"SettingSet","key":"owner.mail.id.m-spawn","value":"owner:k1","at":8}),
            json!({"$":"SettingSet","key":"owner.mail.id.m-queued","value":"owner:k2","at":9}),
            json!({"$":"SettingSet","key":Ctx::queue_key("bub", "c-queue"),"value":"[\"m-queued\"]","at":10}),
            json!({"$":"MailConv","id":"c-queue","subject":"Queued","kind":"dm","parts":["bot:bub","person"],"project":"p1","at":10}),
            json!({"$":"MailFiled","id":"m-queued","conv":"c-queue","from":"person","to":"bot:bub","kind":"note","ref":"","want":"act","head":"queued","size":10,"at":10}),
        ])
        .await
        .unwrap();
        let bots = Bots::start_with((*hub).clone(), Arc::new(NoopInbox)).await;

        let spawn_body = super::super::Body {
            conv: super::super::Conv { id: "c-spawn".into(), subject: "Spawn".into(), kind: "dm".into(), parts: vec!["bot:bub".into(), "person".into()], project: "p1".into(), ..Default::default() },
            mail: super::super::Hdr { id: "m-spawn".into(), conv: "c-spawn".into(), from: "person".into(), to: "bot:bub".into(), kind: "note".into(), want: "act".into(), head: "hi".into(), size: 5, at: now, ..Default::default() },
            text: "Please handle this".into(),
        };
        let room_body = super::super::Body {
            conv: super::super::Conv { id: "room:r1".into(), subject: "Room".into(), kind: "room".into(), parts: vec!["bot:bub".into(), "bot:dev".into(), "person".into()], project: "p1".into(), ..Default::default() },
            mail: super::super::Hdr { id: "m-room".into(), conv: "room:r1".into(), from: "person".into(), to: "room:r1".into(), kind: "room".into(), want: "fyi".into(), head: "room".into(), size: 12, at: now + 1, ..Default::default() },
            text: "@Dev please check this".into(),
        };

        let fallbacks = super::super::route::CTX_FALLBACK_COUNT.scope(std::cell::Cell::new(0), async {
            // 1. route_body -> spawn_new + owner_claim
            bots.route_body(spawn_body).await;
            // 2. route_body -> room: with multiple bots (uber + non-uber)
            bots.route_body(room_body).await;
            // 3. run_next -> queue_start + owner_claim
            bots.run_next("bub".into(), "c-queue".into()).await;
            super::super::route::CTX_FALLBACK_COUNT.with(|c| c.get())
        }).await;
        assert_eq!(
            fallbacks,
            0,
            "route_body (spawn_new+owner_claim, room:) and run_next (queue_start+owner_claim) must have 0 DiskMap fallbacks under bots.world"
        );
    }

    #[test]
    fn bench_mail_routed_lock_hold_off_diskmap_117k_settings() {
        use std::time::Instant;
        let dir = crate::plat::tmp::dir("bench-mail-routed-lock");
        let mut w = World::default();
        w.apply("BotSet", &json!({"id":"bub","name":"Bub","thread":"tb","at":1}));
        w.apply("BotSet", &json!({"id":"dev","name":"Dev","thread":"td","at":1}));
        w.apply("SettingSet", &json!({"key":"uber.bot","value":"bub","at":1}));
        w.apply("SettingSet", &json!({"key":"mail.on","value":"on","at":1}));
        w.apply("RunSet", &json!({"thread":"mailcoord-bub-1","bot":"bub","conv":"c1","mail":"m1","at":100}));
        let mut dm = crate::ckpt::DiskMap::default();
        dm.insert("uber.bot".into(), "bub".into());
        dm.insert("mail.on".into(), "on".into());
        dm.insert("mail.private.owner.mailcoord-bub-1".into(), "bub".into());
        for i in 0..115_000u32 {
            dm.insert(format!("z.pad.{i:06}"), format!("v{i}"));
        }
        let dm_path = dir.join("settings.bin");
        dm.compact_to(&dm_path).unwrap();
        w.settings = dm;

        let iters = 200usize;
        // BEFORE: done_tick_at + arm_done_timer + funnel reading w.uber_bot() / w.private_is() / w.chat_is() / w.setting("mail.on") under bots.world
        let t0 = Instant::now();
        for _ in 0..iters {
            let ub1 = w.uber_bot();
            let ub2 = w.uber_bot();
            let lp: Vec<String> = w.mail.live_runs()
                .filter(|r| r.bot == ub2 && w.private_is(&r.thread))
                .map(|r| r.thread.clone())
                .collect();
            let is_chat = w.chat_is("td");
            let mail_on = w.setting("mail.on", "off") == "on";
            std::hint::black_box((ub1, lp, is_chat, mail_on));
        }
        let before_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        // AFTER: only pure in-memory snapshot + O(1) DiskMap Arc clone under bots.world
        let t1 = Instant::now();
        for _ in 0..iters {
            let bots: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            let live_mc: Vec<(String, String)> = w.mail.live_runs()
                .filter(|r| r.thread.starts_with("mailcoord-"))
                .map(|r| (r.bot.clone(), r.thread.clone()))
                .collect();
            let settings = w.settings.clone();
            std::hint::black_box((bots, live_mc, settings));
        }
        let after_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;

        eprintln!(
            "BENCH mail_routed bots.world hold (115k DiskMap settings): before={before_us:.1} us, after={after_us:.2} us ({:.1}x faster)",
            before_us / after_us.max(0.01)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn perf_bench_run_recover_lock_hold_2k_runs_117k_settings() {
        use std::time::Instant;
        let dir = crate::plat::tmp::dir("bench-run-recover");
        let mut w = World::default();
        w.apply("BotSet", &json!({"id":"bub","name":"Bub","thread":"tb","at":1}));
        w.apply("SettingSet", &json!({"key":"uber.bot","value":"bub","at":1}));
        w.apply("SettingSet", &json!({"key":"mail.on","value":"on","at":1}));
        let mut map = std::collections::BTreeMap::new();
        map.insert("uber.bot".to_string(), "bub".to_string());
        map.insert("mail.on".to_string(), "on".to_string());
        for i in 0..115_000u32 {
            map.insert(format!("z.pad.{i:06}"), format!("v{i}"));
        }
        for i in 0..2000u32 {
            let th = format!("run-hist-{i:04}");
            let mail = format!("m-hist-{i:04}");
            let conv = format!("conv-hist-{i:04}");
            w.apply("RunSet", &json!({"thread":th,"bot":"bub","conv":conv,"mail":mail,"at":100}));
            w.apply("TurnChanged", &json!({"thread":th,"state":"completed","at":101}));
            map.insert(format!("run.bound.{th}"), mail.clone());
            map.insert(super::super::escalate::disposition_key(&th, &mail), "{\"mode\":\"done\"}".into());
        }
        let mut dm = crate::ckpt::DiskMap::default();
        for (k, v) in map { dm.insert(k, v); }
        let dm_path = dir.join("settings.bin");
        dm.compact_to(&dm_path).unwrap();
        w.settings = dm;

        let iters = 20;
        let t0 = Instant::now();
        for _ in 0..iters {
            // BEFORE: under bots.world: w.uber_bot(), w.triage_owner(), clone all dead runs
            let ub = w.uber_bot();
            let ub_is_owner = !ub.is_empty() && w.triage_owner(&ub);
            let cands: Vec<_> = w.mail.runs.values()
                .filter(|r| !r.live && ub_is_owner && r.bot == ub)
                .cloned()
                .collect();
            std::hint::black_box((ub, cands));
        }
        let before_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t1 = Instant::now();
        for _ in 0..iters {
            // AFTER: under bots.world: clone DiskMap Arc + tiny live bot map only
            let bots: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            let settings = w.settings.clone();
            std::hint::black_box((bots, settings));
        }
        let after_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH run_recover bots.world hold (2,000 dead runs, 117k DiskMap settings):\n\
             - BEFORE (DiskMap + clone 2k dead runs under lock): {before_ms:.3} ms\n\
             - AFTER  (Arc clone + live bot map under lock):     {after_ms:.3} ms ({:.1}x faster)",
            before_ms / after_ms.max(0.0001),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
