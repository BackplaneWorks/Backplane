//! `bots.*` requests: create, edit, delete, say, room, room_delete, post, remember,
//! forget, space, uber. decides one request at a time; here one async lock (the world's) is held from the decision to the commit
//! of its events, so two requests never decide on the same state. The slow part (delivering to an agent) runs after, outside it.
use super::{far::gs, reply, world::World};
use crate::{agents::{lines::hub_id, Agents}, api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard};

/// How a message reaches a bot's thread (B.Hub.deliver, with the origin Origin.step files) and how its agent is stopped (B.AgentStop).
pub trait Inbox: Send + Sync {
    fn deliver<'a>(&'a self, thread: &'a str, msg: &'a str, text: &'a str, origin: Option<(String, String, String)>) -> Fut<'a, Result<(), String>>;
    /// Person-initiated delivery to a non-bot thread (e.g. browser hand-back).
    fn deliver_person<'a>(&'a self, thread: &'a str, msg: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { self.deliver(thread, msg, text, None) }
    fn stop<'a>(&'a self, thread: &'a str) -> Fut<'a, ()>;
    fn retire<'a>(&'a self, thread: &'a str) -> Fut<'a, ()> { self.stop(thread) }
    /// The messages waiting behind the thread's turn (M.Queue.items)
    fn queued<'a>(&'a self, _thread: &'a str) -> Fut<'a, Vec<String>> { Box::pin(async { vec![] }) }
    /// An approval the person answers: the answer, once given (at once "session" when they allowed the tool for this session). The future is held until then.
    fn approve<'a>(&'a self, _thread: &'a str, _tool: &'a str, _detail: &'a str) -> Fut<'a, Result<String, String>> { Box::pin(async { Err("nobody can answer here".to_string()) }) }
    /// the same message with M.System's role (a mailroom escalation into a bot's thread)
    fn deliver_system<'a>(&'a self, thread: &'a str, msg: &'a str, text: &'a str, origin: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { self.deliver(thread, msg, text, origin) }
    /// a system message that starts a turn only on an idle thread: Ok(false), nothing posted, while one runs (the uberbot's restart wake)
    fn deliver_system_idle<'a>(&'a self, thread: &'a str, msg: &'a str, text: &'a str) -> Fut<'a, Result<bool, String>> { Box::pin(async move { self.deliver_system(thread, msg, text, None).await.map(|_| true) }) }
    /// Wake.ride: a note on a thread's ride
    fn ride<'a>(&'a self, thread: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>>;
    /// Ride.note alone: the note joins the ride (a running Claude turn hears it at once) and starts no turn
    fn note<'a>(&'a self, thread: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>>;
    /// Deferred wake: never interrupts a running non-Claude turn, waits in the ride for its next tool result or turn end (and wakes if idle)
    fn defer<'a>(&'a self, thread: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { self.note(thread, id, text) }
    /// a thread as a swarm sees it: None when there is no such thread
    fn info<'a>(&'a self, _thread: &'a str) -> Fut<'a, Option<super::swarm::ThreadInfo>> { Box::pin(async { None }) }
    /// Batch lookup of multiple local threads in one lock acquisition.
    fn info_many<'a>(&'a self, threads: &'a [String]) -> Fut<'a, std::collections::HashMap<String, super::swarm::ThreadInfo>> {
        Box::pin(async move {
            let mut out = std::collections::HashMap::with_capacity(threads.len());
            for th in threads {
                if let Some(info) = self.info(th).await {
                    out.insert(th.clone(), info);
                }
            }
            out
        })
    }
    /// Whether `by` may write to `thread` (thread_send's rule): the threads it may put in a swarm (bots/adopt.rs)
    fn reaches<'a>(&'a self, _by: &'a str, _thread: &'a str) -> Fut<'a, bool> { Box::pin(async { true }) }
    /// thread_launch as `by` ("" for the person): the new thread's id
    fn launch<'a>(&'a self, _by: &'a str, _args: Value) -> Fut<'a, Result<String, Value>> { Box::pin(async { Err(json!({"error":"no threads here"})) }) }
    /// a claim's locks: one per file (a KiCad document's own design lock, else `file-<hash>`), taken as `thread`: (lock, file, held, holder)
    fn claim<'a>(&'a self, _thread: &'a str, _files: Vec<String>, _note: String) -> Fut<'a, Vec<(String, String, bool, String)>> { Box::pin(async { vec![] }) }
    /// let a claim's locks go (held or waited for)
    fn unclaim<'a>(&'a self, _thread: &'a str, _locks: Vec<String>) -> Fut<'a, ()> { Box::pin(async {}) }
    /// `claim` for a member thread on a linked machine (`<link>~<id>`: bots/xswarm.rs), arbitrated here, the swarm's home: its locks are named from `root`,
    /// the swarm's project here (that thread has no folder on this machine).
    fn claim_far<'a>(&'a self, thread: &'a str, _root: &'a str, files: Vec<String>, note: String) -> Fut<'a, Vec<(String, String, bool, String)>> { self.claim(thread, files, note) }
    /// a lock's parties now: (holder, granted, the queue); None where locks cannot be read (a stand-in)
    fn lock_parties<'a>(&'a self, _name: &'a str) -> Fut<'a, Option<(String, bool, Vec<String>)>> { Box::pin(async { None }) }
    /// the machine at `link` reported: its threads' reservations here keep their lease
    fn far_renew<'a>(&'a self, _link: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
}
impl Inbox for Arc<Agents> {
    fn deliver<'a>(&'a self, thread: &'a str, msg: &'a str, text: &'a str, origin: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { Box::pin(async move { Agents::deliver(self, thread, msg, text, origin, vec![]).await }) }
    fn deliver_person<'a>(&'a self, thread: &'a str, msg: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async move { Agents::deliver_person(self, thread, msg, text, vec![]).await }) }
    // B.AgentStop: ends the agent's process in any state, no events
    fn stop<'a>(&'a self, thread: &'a str) -> Fut<'a, ()> { Box::pin(async move { let _ = Agents::stop(self, thread).await; }) }
    fn retire<'a>(&'a self, thread: &'a str) -> Fut<'a, ()> { Box::pin(async move { let _ = Agents::retire_process(self, thread).await; }) }
    fn queued<'a>(&'a self, thread: &'a str) -> Fut<'a, Vec<String>> { Box::pin(async move { self.world().await.queued.get(thread).cloned().unwrap_or_default() }) }
    fn approve<'a>(&'a self, thread: &'a str, tool: &'a str, detail: &'a str) -> Fut<'a, Result<String, String>> {
        Box::pin(async move {
            if !crate::google::tools::never_auto_approve(tool) && self.world().await.sessions.contains(&(thread.to_string(), tool.to_string())) { return Ok("session".to_string()) } // Perm.session_ok
            let now = now_s(); let ask = hub_id("q", now, self.seq_n());
            let ev = json!({"$":"AskOpened","id":ask,"thread":thread,"kind":"approval","tool":tool,"detail":detail,"options":"","at":now});
            self.wait_for_answer(ev, Value::Null, Value::Null).await
        })
    }
    fn deliver_system<'a>(&'a self, thread: &'a str, msg: &'a str, text: &'a str, origin: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { Box::pin(async move { Agents::deliver_as(self, "system", thread, msg, text, origin, vec![]).await }) }
    fn deliver_system_idle<'a>(&'a self, thread: &'a str, msg: &'a str, text: &'a str) -> Fut<'a, Result<bool, String>> { Box::pin(async move { Agents::deliver_system_when_idle(self, thread, msg, text).await }) }
    fn ride<'a>(&'a self, thread: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async move { Agents::wake_ride(self, thread, id, text).await }) }
    fn note<'a>(&'a self, thread: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async move { Agents::ride_note(self, thread, id, text).await }) }
    fn defer<'a>(&'a self, thread: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async move { Agents::ride_defer(self, thread, id, text).await }) }
    fn info<'a>(&'a self, thread: &'a str) -> Fut<'a, Option<super::swarm::ThreadInfo>> { Box::pin(async move {
        // Read wakes from state.read BEFORE taking agents.world so locks are never nested.
        let wakes = crate::statehost::with_state_of(&self.hub, |st| st.settings.get(&format!("wakes.by.{thread}")).map_or(0, |v| v.split('\n').filter(|l| !l.is_empty()).count())).unwrap_or(0);
        let w = self.world().await; let t = w.threads.get(thread)?;
        let asks = w.asks.values().any(|a| a.thread == thread);
        // what it still owns between turns: background work, watched work (work_run), and the wakes it set (wake_on, the state lane's index)
        let busy = (w.work(thread).0 + wakes) as u64;
        Some(super::swarm::ThreadInfo { busy, provider: t.provider.clone(), model: t.model.clone(), title: t.title.clone(), turn: t.turn.clone(), asking: asks, gone: t.archived || t.deleted, settled: t.settled, project: t.project.clone(), root: w.roots.get(&t.project).cloned().unwrap_or_default(), why: t.why.clone() })
    }) }
    fn info_many<'a>(&'a self, threads: &'a [String]) -> Fut<'a, std::collections::HashMap<String, super::swarm::ThreadInfo>> { Box::pin(async move {
        if threads.is_empty() { return std::collections::HashMap::new() }
        // Read wakes for all requested threads in ONE state.read before taking agents.world.
        let wakes_map: std::collections::HashMap<String, usize> = crate::statehost::with_state_of(&self.hub, |st| {
            threads.iter().filter_map(|th| {
                let n = st.settings.get(&format!("wakes.by.{th}")).map_or(0, |v| v.split('\n').filter(|l| !l.is_empty()).count());
                (n > 0).then(|| (th.clone(), n))
            }).collect()
        }).unwrap_or_default();
        let w = self.world().await;
        let asking_threads: std::collections::HashSet<&str> = w.asks.values().map(|a| a.thread.as_str()).collect();
        let mut out = std::collections::HashMap::with_capacity(threads.len());
        for th in threads {
            let Some(t) = w.threads.get(th.as_str()) else { continue };
            let asks = asking_threads.contains(th.as_str());
            let wakes = wakes_map.get(th.as_str()).copied().unwrap_or(0);
            let busy = (w.work(th).0 + wakes) as u64;
            out.insert(th.clone(), super::swarm::ThreadInfo {
                busy,
                provider: t.provider.clone(),
                model: t.model.clone(),
                title: t.title.clone(),
                turn: t.turn.clone(),
                asking: asks,
                gone: t.archived || t.deleted,
                settled: t.settled,
                project: t.project.clone(),
                root: w.roots.get(&t.project).cloned().unwrap_or_default(),
                why: t.why.clone(),
            });
        }
        out
    }) }
    fn reaches<'a>(&'a self, by: &'a str, thread: &'a str) -> Fut<'a, bool> { Box::pin(async move { self.same_project(by, thread).await }) }
    fn launch<'a>(&'a self, by: &'a str, args: Value) -> Fut<'a, Result<String, Value>> { Box::pin(async move {
        let (ok, r) = self.tool_launch(by, &args).await;
        if ok { Ok(r["threadId"].as_str().unwrap_or("").to_string()) } else { Err(r) }
    }) }
    fn claim<'a>(&'a self, thread: &'a str, files: Vec<String>, note: String) -> Fut<'a, Vec<(String, String, bool, String)>> { Box::pin(async move {
        let root = self.info(thread).await.map(|i| i.root).unwrap_or_default(); let mut out = vec![];
        for f in files {
            let name = super::swarm::lock_for(&root, &f);
            let (ok, r) = self.tool_lock_acquire(thread, &json!({"name":name,"note":note})).await;
            let held = ok && r["held"] == true; let holder = r["holder"]["thread"].as_str().or_else(|| r["holder"].as_str()).unwrap_or("").to_string();
            out.push((name, f, held, holder));
        }
        out
    }) }
    fn claim_far<'a>(&'a self, thread: &'a str, root: &'a str, files: Vec<String>, note: String) -> Fut<'a, Vec<(String, String, bool, String)>> { Box::pin(async move {
        let mut out = vec![];
        for f in files {
            let name = super::swarm::lock_for(root, &f);
            let r = self.far_lock_acquire(thread, &name, &note).await;
            out.push((name, f, r["held"] == true, r["holder"].as_str().unwrap_or("").to_string()));
        }
        out
    }) }
    fn lock_parties<'a>(&'a self, name: &'a str) -> Fut<'a, Option<(String, bool, Vec<String>)>> { Box::pin(async move { Some(Agents::lock_parties(self, name).await) }) }
    fn far_renew<'a>(&'a self, link: &'a str) -> Fut<'a, ()> { Box::pin(async move { self.far_lock_renew(link).await }) }
    fn unclaim<'a>(&'a self, thread: &'a str, locks: Vec<String>) -> Fut<'a, ()> { Box::pin(async move {
        if crate::net::far::is(thread) { for n in locks { self.far_lock_release(thread, &n).await; } return }
        for n in locks { let (_, r) = self.tool_lock_release(thread, &json!({"name":n})).await; if r["released"] != true { let _ = self.tool_lock_cancel(thread, &json!({"name":n})).await; } }
    }) }
}

/// Guard returned by `Bots::world()`: holds the `world` write lock and the writer transaction lock (`tx`).
/// Field order matters: `guard` is dropped before `_tx` so readers are unblocked first.
struct WorldGuard<'a, G> {
    guard: G,
    _tx: MutexGuard<'a, ()>,
}
impl<G: std::ops::Deref<Target = World>> std::ops::Deref for WorldGuard<'_, G> {
    type Target = World;
    fn deref(&self) -> &World { &self.guard }
}
impl<G: std::ops::DerefMut<Target = World>> std::ops::DerefMut for WorldGuard<'_, G> {
    fn deref_mut(&mut self) -> &mut World { &mut self.guard }
}

pub struct Bots { pub hub: Arc<Hub>, tx: Mutex<()>, pub(super) waking_up: super::routines::WakingUp, pub(super) xs: super::xswarm::XState, world: RwLock<World>, world_seen: std::sync::atomic::AtomicUsize, preloading: std::sync::atomic::AtomicBool, preload_done: tokio::sync::Notify, ckpt_in_flight: std::sync::atomic::AtomicBool, inflight: std::sync::Mutex<std::collections::HashSet<(String, String)>>, #[cfg(test)] pub(crate) preload_calls: std::sync::atomic::AtomicUsize, pub(super) inbox: Arc<dyn Inbox>, pub(crate) router: std::sync::OnceLock<Arc<dyn super::mail::file::Router>>, last_id: std::sync::Mutex<(u64, u64)>, pub(crate) owner_link: std::sync::OnceLock<Arc<dyn super::mail::owner::OwnerLink>>, pub(crate) owner_busy: std::sync::atomic::AtomicBool, pub(crate) done_timer_at: std::sync::atomic::AtomicU64, star: std::sync::OnceLock<Arc<StarPrompt>>, threads: std::sync::RwLock<std::collections::HashMap<String, String>>, pub(crate) mail_lists: std::sync::RwLock<std::collections::HashMap<String, Vec<&'static str>>>, pub(super) far: super::far::FarState, pub(super) swarm: super::swarm::Give,
    /// the threads that run with infinite context (recall::on_threads), as last folded, and the memory tree's engine (Bots::start installs it)
    pub(crate) recall_on: std::sync::RwLock<std::collections::HashSet<String>>, pub(crate) recall: std::sync::OnceLock<Arc<super::recall::Recall>>,
    pub(crate) view_meta_cache: std::sync::Mutex<Option<super::api::ViewMetaCached>>,
    pub(super) room_news_cache: std::sync::Mutex<super::tools::NewsCache>,
    /// whose turn it is to wake a bot for a room post, and how many are being woken
    pub(super) waking: super::waking::Waking,
    /// the posts the last run of the hub did not wake every bot for: their turns are taken, `wake_missed` starts them
    pub(super) missed: std::sync::Mutex<Vec<super::missed::Missed>>,
    pub(super) context_cache: Arc<std::sync::Mutex<super::mail::tools::ContextCache>>,
    pub(super) told_cache: Arc<std::sync::Mutex<super::ledger::PrefixCache<super::ledger::Told>>>,
    pub(super) board_cache: Arc<std::sync::Mutex<super::ledger::PrefixCache<super::ledger::Item>>>,
    /// each project's goal as its `.backplane/intent.md` last gave it (the uberbot's project index)
    pub(crate) intents: Arc<super::projindex::Intents>,
    #[cfg(test)] pub(crate) quiet: super::mail::run::Quiet,
    #[cfg(test)] pub(crate) world_acquires: std::sync::atomic::AtomicUsize }
/// the state lane's star-nudge count for a human prompt (statehost::policies()?.star_prompt): the events to commit with the prompt and, on the fifth, the offer for its connection
pub type StarPrompt = dyn Fn(&str, u64) -> (Vec<Value>, Option<Value>) + Send + Sync;

pub(super) fn ok(id: &Value) -> Value { json!({"t":"reply","id":id,"ok":true}) }
pub(super) fn err(id: &Value, e: &str) -> Value { json!({"t":"reply","id":id,"ok":false,"error":e}) }
pub fn now_s() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
/// J.Json.get_str(p, k, d)
fn gsd<'a>(p: &'a Value, k: &str, d: &'a str) -> &'a str { p.get(k).and_then(Value::as_str).unwrap_or(d) }
/// Nat.read(J.Json.as_raw(get(p, k), "")): a number, or a string of digits
fn gnat(p: &Value, k: &str) -> Option<u64> { match p.get(k)? { Value::Number(n) => n.as_u64(), Value::String(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) => s.parse().ok(), _ => None } }

/// Bot.name.valid: 1 to 24 letters, digits, '-' or '_'
pub fn name_ok(n: &str) -> bool { let l = n.chars().count(); (1..=24).contains(&l) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') }
/// Bots.seed: a stable look for a cat from its name
/// Mem.kind.norm
pub fn mem_kind(k: &str) -> String { let l = k.to_lowercase(); if ["user", "pref", "fact", "howto", "note"].contains(&l.as_str()) { l } else { "fact".into() } }
/// Mem.key.norm: trimmed, anything but a letter, digit, '.' or '_' becomes '-', lower case, at most 64
pub fn mem_key(k: &str) -> String { k.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' { c.to_ascii_lowercase() } else { '-' }).take(64).collect() }
/// `bot.deleting.<bot>`: the threads of a bot the person deleted, until its agents are stopped and its folder is gone
const DELETING: &str = "bot.deleting.";
/// The threads a bot owns, which go with it: its chat and the threads of its mail runs (deduplicated, in that order)
pub fn owned_threads(w: &World, bot: &str) -> Vec<String> {
    let mut v: Vec<String> = w.bot(bot).map(|b| b.thread.clone()).into_iter().collect();
    let mut runs: Vec<&String> = w.mail.runs.values().filter(|r| r.bot == bot).map(|r| &r.thread).collect(); runs.sort();
    for t in runs { if !v.contains(t) { v.push(t.clone()) } }
    v.retain(|t| !t.is_empty()); v
}
/// Bots.space.msg: a space's button or field, heard as a person's message
pub fn space_msg(action: &str, value: &str) -> String { format!("[space] {action}{}", if value.is_empty() { String::new() } else { format!(": {value}") }) }
/// Bots.note: what a bot reads when another bot (or a person) speaks to it
pub fn note(from: &str, room: &str, name: &str, text: &str) -> String { format!("[message from {from}{}]\n{text}", if room.starts_with("dm:") { String::new() } else { format!(" in #{name}") }) }
/// Bn.safe: a bot id fit to be a folder name
pub fn safe_id(id: &str) -> bool { !id.is_empty() && id.len() <= 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') }

/// The model can hand off two batches without waiting. If the bot reader
/// stalls, close the pipe and let it finish from the log under its own watchdog.
pub(super) fn batch_pipe() -> (impl FnMut(usize, Vec<String>), impl Iterator<Item = (usize, Vec<String>)>) {
    let (tx, rx) = std::sync::mpsc::sync_channel::<(usize, Vec<String>)>(2);
    let (done, ready) = std::sync::mpsc::channel();
    let mut free = 2;
    let mut sender = Some(tx);
    let send = move |at, lines| {
        if let Some(tx) = &sender {
            if free > 0 { free -= 1; }
            else if ready.recv_timeout(std::time::Duration::from_millis(100)).is_err() {
                sender = None;
                return;
            }
            if tx.send((at, lines)).is_err() { sender = None; }
        }
    };
    (send, rx.into_iter().inspect(move |_| { let _ = done.send(()); }))
}

/// Start the bot fold alongside the read model. Reuse the model's decoded batches
/// when both checkpoints are cold. A warm model, a slow or failed bot reader, or
/// different checkpoint offsets must never hold up the model or leave a gap.
pub(crate) fn preload(store: &crate::store::Store) -> impl FnMut(usize, Vec<String>) {
    let (send, batches) = batch_pipe();
    let s = store.clone();
    let end = s.len();
    crate::ckpt::preload("bots", store, move || {
        let mut w = World::load(&s).unwrap_or_default();
        let from = w.seen();
        for (at, mut lines) in batches {
            if at > w.seen() || w.seen() >= end { break; }
            s.mask_quarantined(at, &mut lines);
            w.apply_preloaded(&s, at, &lines);
            w.steps.clear();
            if w.seen() >= end { break; }
        }

        // Only the suffix not supplied by the model. start_with syncs again for
        // bootstrap and agent recovery events appended after this high-water mark.
        if let Err(e) = s.replay(w.seen(), end, |at, lines| {
            w.apply_preloaded(&s, at, &lines);
            w.steps.clear();
        }) { eprintln!("bots: preloading the log: {e:#}"); }
        if w.seen().saturating_sub(from) > 20_000 { w.save(&s); }
        if w.settings.needs_compaction() { let _ = w.settings.compact_to(&crate::ckpt::dir(s.path()).join("bots_settings.bin")); }
        Some(w)
    });
    send
}

/// Fold a fresh `World` completely off-lock from `store` up to `target` (zero `bots.world` lock acquisition).
pub(crate) fn cold_fold_off_lock(store: &crate::store::Store, target: usize) -> Option<World> {
    let end = target.min(store.len());
    let mut w = World::default();
    if let Err(e) = store.replay(0, end, |at, lines| {
        w.apply_preloaded(store, at, &lines);
        w.steps.clear();
    }) {
        eprintln!("checkpoint: bots cold fold failed: {e:#}");
        return None;
    }
    w.clear_threads_dirty();
    Some(w)
}

/// Cold checkpoint fallback when `World::advance_checkpoint(store, target)` finds no valid
/// `ckpt/bots.json` on disk: folds `World` completely off-lock from `store` up to `target`
/// (zero `bots.world` lock acquisition) and saves the checkpoint.
pub(crate) fn cold_checkpoint_off_lock(store: &crate::store::Store, target: usize) -> bool {
    let end = target.min(store.len());
    if !crate::ckpt::due("bots", end) {
        return false;
    }
    let Some(w) = cold_fold_off_lock(store, end) else {
        return false;
    };
    if !crate::ckpt::due("bots", w.lines_seen()) {
        return false;
    }
    w.save(store);
    true
}

impl Bots {
    /// Folds the log once, off the runtime's workers, then registers the `bots.*` requests.
    pub async fn start(hub: Arc<Hub>, agents: Arc<Agents>) -> Arc<Bots> {
        let b = Bots::start_with(hub.clone(), Arc::new(agents.clone())).await; b.homes_left().await; b.start_ticker();
        super::ubsync::start(&hub);
        agents.add_tools(Arc::new(super::tools::BotToolSet(b.clone()))); // the bots' own MCP tools join Backplane's in a bot's thread
        agents.add_tools(Arc::new(super::focus_tools::FocusTools(Arc::downgrade(&b)))); // Executive Focus tools (Uberbot only, opt-in)
        agents.add_tools(Arc::new(crate::push::widgets::Tools(Arc::downgrade(&hub)))); // the person's phone widgets, in every thread
        agents.add_tools(Arc::new(super::mail::tools::MailTools(b.clone()))); // the mailroom's, listed by what the thread is
        agents.set_mailroom(Arc::new(super::mail::funnel::Room(Arc::downgrade(&b))));
        // the memory tree (bots/recall): every bot's thread runs with infinite context unless its Settings turn it off; the compactor writes the lines in the background
        let rc = super::recall::Recall::new(&b, Arc::new(super::recall::AgentsWriter(Arc::downgrade(&agents))));
        agents.set_recall(Arc::new(super::recall::Seam(rc.clone()))); agents.add_tools(Arc::new(super::recall::Tools(rc.clone()))); rc.start();
        let cut = agents.cut_at_start(); { let b = b.clone(); tokio::spawn(async move { b.left_deletes().await }); } b.run_recover(&cut).await; b.owner_legacy().await;
        b.file_owed().await; b.launch_owed().await; agents.first_words().await; // what the last run owed, now that the agents have their tools
        { let b = b.clone(); tokio::spawn(async move { b.marks_left().await }); }
        b.wake_missed();
        b
    }
    pub async fn start_with(hub: Arc<Hub>, inbox: Arc<dyn Inbox>) -> Arc<Bots> {
        let store = hub.store.clone();
        let w = tokio::task::spawn_blocking(move || {
            let mut w = crate::ckpt::take("bots", &store, || World::load(&store)).unwrap_or_default();
            let had_ckpt = w.seen() > 0;
            let from = w.seen();
            if let Err(e) = w.sync(&store) { eprintln!("bots: reading the log: {e:#}") }
            if (!had_ckpt && w.seen() >= 5_000) || w.seen().saturating_sub(from) > 20_000 { w.save(&store); }
            if w.settings.needs_compaction() { let _ = w.settings.compact_to(&crate::ckpt::dir(store.path()).join("bots_settings.bin")); }
            w
        }).await.unwrap_or_default();
        let mut w = w; w.steps.clear(); w.clear_threads_dirty(); // what the start folded was answered when it happened
        let init_seen = w.lines_seen();
        let b = Arc::new(Bots { hub: hub.clone(), tx: Mutex::new(()), waking_up: Default::default(), xs: Default::default(), world: RwLock::new(w), world_seen: std::sync::atomic::AtomicUsize::new(init_seen), preloading: Default::default(), preload_done: tokio::sync::Notify::new(), ckpt_in_flight: Default::default(), inflight: Default::default(), #[cfg(test)] preload_calls: Default::default(), inbox, router: Default::default(), last_id: Default::default(), owner_link: Default::default(), owner_busy: Default::default(), done_timer_at: Default::default(), star: Default::default(), threads: Default::default(), mail_lists: Default::default(), far: Default::default(), swarm: Default::default(), recall_on: Default::default(), recall: Default::default(), view_meta_cache: Default::default(), room_news_cache: Default::default(), waking: Default::default(), missed: Default::default(), context_cache: Default::default(), told_cache: Default::default(), board_cache: Default::default(), intents: Default::default(), #[cfg(test)] quiet: Default::default(), #[cfg(test)] world_acquires: Default::default() });
        super::projindex::register_hub(&hub, &b);
        { let mut g = b.world.write().await; g.ensure_recall_threads_seeded(); g.ensure_private_owners_seeded(); b.refresh_threads(&g, super::world::DIRTY_ALL); }
        { let me = b.clone(); crate::ckpt::register(move |store| {
            // Fast pre-check without acquiring `bots.world` when fewer than 5,000 lines have been folded since the last save.
            let target = me.world_seen.load(std::sync::atomic::Ordering::Acquire);
            if !crate::ckpt::due("bots", target) { return; }
            if me.ckpt_in_flight.compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_err() {
                return;
            }
            struct CkptGuard<'a>(&'a std::sync::atomic::AtomicBool);
            impl Drop for CkptGuard<'_> {
                fn drop(&mut self) { self.0.store(false, std::sync::atomic::Ordering::Release); }
            }
            let _guard = CkptGuard(&me.ckpt_in_flight);
            if World::advance_checkpoint(store, target) {
                return;
            }
            // Cold fallback: no valid `ckpt/bots.json` on disk yet; fold off-lock from `store`
            // up to `target` so `bots.world` is never acquired or cloned during checkpointing.
            cold_checkpoint_off_lock(store, target);
        }); }
        { let me = b.clone(); tokio::spawn(async move { loop { tokio::time::sleep(std::time::Duration::from_secs(20)).await; me.owner_outbox().await } }); } // OwnerJob: the outbox is walked again
        { let me = Arc::downgrade(&b); tokio::spawn(async move { loop { let Some(b) = me.upgrade() else { break }; b.agenda_refresh().await; drop(b); tokio::time::sleep(std::time::Duration::from_secs(20)).await } }); } // the Inbox's Reminders & tasks (present/home.rs)
        let _ = b.router.set(Arc::new(super::mail::run::MailRouter(Arc::downgrade(&b))));
        b.swarm_start();
        b.start_after();
        b.find_missed().await; // before the first request: what was posted earlier is heard earlier
        hub.register_rpc(Arc::new(Rpc(b.clone())));
        hub.register_rpc(Arc::new(super::focus_tools::FocusRpc(b.clone())));
        // the browser driver's wake (a task run asked for, a teach recording finished, or a client's `handback`):
        // bots hear it via `say`, and regular project threads receive a person-initiated turn.
        if let Some(d) = crate::term::driver::get(&hub) {
            let me = Arc::downgrade(&b);
            d.set_wake(Arc::new(move |bot, text| { if let Some(b) = me.upgrade() { let bot = bot.to_string(); tokio::spawn(async move {
                let id = { let w = b.world_read().await; if w.live(&bot) { Some(bot.clone()) } else { w.bots.values().find(|x| !x.deleted && x.thread == bot).map(|x| x.id.clone()) } };
                if let Some(id) = id {
                    let _ = b.say(&json!(0), &id, &text, "", "", None).await;
                } else if b.hub.model().await.threads.get(&bot).is_some_and(|t| !t.archived && !t.deleted) {
                    let mid = b.hub_id("m", now_s());
                    let _ = b.inbox.deliver_person(&bot, &mid, &text).await;
                }
            }); } }));
        }
        super::api::register(&hub, &b);
        hub.register_http(Arc::new(super::hooks::HookHttp { bots: b.clone(), seen: Default::default() }));
        hub.register_rpc(Arc::new(super::ring::RingRpc(b.clone()))); hub.register_http(Arc::new(super::ring::RingAudio)); b.ring_recover();
        super::mail::requests::register(&hub, &b);
        let me = b.clone(); b.job(async move { let n = me.mail_recover().await; if n > 0 { eprintln!("bots: {n} mail header(s) recovered from the journal") } });
        b
    }
    /// the threads that are live bots' (a tool list asks without waiting for the world lock). Refreshed only when the world catches up (`world()`): a path that starts a bot's agent
    /// without touching the world first would list no bot tools for that whole process (tools/list is read once at start), and a deleted bot's thread stays listed until the
    /// next catch-up (its calls are refused). Today a bot's first turn goes through `say`, which does; a new path (bot_create, a far-mirrored bot, uber promotion) must refresh.
    fn refresh_threads(&self, w: &World, mask: u8) {
        if mask == 0 { return }
        if mask & super::world::DIRTY_THREADS != 0 {
            let mut t: std::collections::HashMap<String, String> = w.bots.values().filter(|b| !b.deleted && !b.thread.is_empty()).map(|b| (b.thread.clone(), b.id.clone())).collect();
            t.extend(w.mail.live_runs().filter_map(|r| w.run_bot(&r.thread).map(|b| (r.thread.clone(), b.id.clone())))); // a run and a back office work as their bot (Bots.route: Run.bot)
            *self.threads.write().unwrap() = t;
        }
        if mask & super::world::DIRTY_MAIL_LISTS != 0 {
            *self.mail_lists.write().unwrap() = super::mail::tools::lists(w);
        }
        if mask & super::world::DIRTY_RECALL != 0 {
            *self.recall_on.write().unwrap() = super::recall::on_threads(w);
        }
        if mask & super::world::DIRTY_SWARM_MEMBERS != 0 {
            *self.swarm.members.write().unwrap() = w.member_rooms.iter().filter(|(_, rs)| rs.iter().any(|r| w.room(r).map_or(false, |x| x.live()))).map(|(t, _)| t.clone()).collect();
        }
    }
    pub fn is_bot_thread(&self, th: &str) -> bool { self.threads.read().unwrap().contains_key(th) }
    /// The bot a thread works for (its own thread, a live run's), as last folded: what a tool list is decided by (google/tools.rs; every call checks again).
    pub fn thread_bot(&self, th: &str) -> Option<String> { self.threads.read().unwrap().get(th).cloned() }
    /// Non-blocking world read-lock attempt for synchronous tool-listing checks.
    pub(super) fn world_try_lock(&self) -> Result<RwLockReadGuard<'_, World>, tokio::sync::TryLockError> { self.world.try_read() }
    /// Last log line folded into `bots.world` (lock-free).
    pub(crate) fn world_seen_now(&self) -> usize { self.world_seen.load(std::sync::atomic::Ordering::Acquire) }
    /// Serializes mutating bot transactions from decision through `commit_many` without blocking `world_read()` during IO/commits.
    /// Lock ordering invariant: always acquire `tx_lock()` before `world` (never the reverse).
    pub(crate) async fn tx_lock(&self) -> MutexGuard<'_, ()> { self.tx.lock().await }
    async fn preload_range(&self, cur: usize, end: usize) -> Option<Vec<String>> {
        if end <= cur {
            return None;
        }
        #[cfg(test)]
        self.preload_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let store = self.hub.store.clone();
        if end - cur > 64 {
            tokio::task::spawn_blocking(move || store.range(cur, end).ok())
                .await
                .ok()
                .flatten()
        } else {
            store.range(cur, end).ok()
        }
    }
    /// Catch up `bots.world` to `self.hub.store.len()` by reading every log chunk (up to 4096 lines)
    /// strictly OFF-LOCK (using `spawn_blocking` for >64 lines), acquiring `bots.world.write()` ONLY
    /// to fold already-loaded in-memory lines (zero `store.range` disk I/O under `bots.world`).
    async fn catch_up_off_lock(&self) {
        struct PreloadClaim<'a> {
            flag: &'a std::sync::atomic::AtomicBool,
            notify: &'a tokio::sync::Notify,
        }
        impl Drop for PreloadClaim<'_> {
            fn drop(&mut self) {
                self.flag.store(false, std::sync::atomic::Ordering::Release);
                self.notify.notify_waiters();
            }
        }
        loop {
            if self.hub.store.len() <= self.world_seen.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            if self
                .preloading
                .compare_exchange(
                    false,
                    true,
                    std::sync::atomic::Ordering::Acquire,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_ok()
            {
                let _claim = PreloadClaim { flag: &self.preloading, notify: &self.preload_done };
                const BOTS_WORLD_FOLD_CHUNK_LINES: usize = 256;
                const BOTS_PREPARSE_OFFLOAD_LINES: usize = 64;
                const BOTS_PREPARSE_OFFLOAD_BYTES: usize = 64 * 1024;
                loop {
                    let cur = self.world_seen.load(std::sync::atomic::Ordering::Acquire);
                    let total = self.hub.store.len();
                    if total <= cur {
                        break;
                    }
                    let end = (cur + 4096).min(total);
                    let Some(lines) = self.preload_range(cur, end).await else { break };
                    if lines.is_empty() { break; }
                    let known_bot_threads: std::collections::HashSet<String> =
                        self.threads.read().unwrap().keys().cloned().collect();
                    let known_swarm_members: std::collections::HashSet<String> =
                        self.swarm.members.read().unwrap().clone();
                    let parseable_bytes: usize = lines
                        .iter()
                        .filter(|l| World::may_parse_line(l, &known_bot_threads, &known_swarm_members))
                        .map(String::len)
                        .sum();
                    let items = if lines.len() > BOTS_PREPARSE_OFFLOAD_LINES || parseable_bytes > BOTS_PREPARSE_OFFLOAD_BYTES {
                        let Ok(parsed) = tokio::task::spawn_blocking(move || {
                            World::preparse_lines(lines, &known_bot_threads, &known_swarm_members)
                        })
                        .await else { break };
                        parsed
                    } else {
                        World::preparse_lines(lines, &known_bot_threads, &known_swarm_members)
                    };
                    let mut off = 0usize;
                    let mut caught_up = false;
                    while off < items.len() {
                        let next = (off + BOTS_WORLD_FOLD_CHUNK_LINES).min(items.len());
                        let chunk_from = cur + off;
                        let chunk = &items[off..next];
                        {
                            let mut g = prof_lock!("bots.world", self.world.write().await);
                            if g.lines_seen() >= chunk_from && g.lines_seen() < chunk_from + chunk.len() {
                                prof!("bots.world.sync");
                                g.apply_preparsed(&self.hub.store, chunk_from, chunk);
                                let mask = g.take_dirty_mask();
                                if mask != 0 {
                                    if mask & super::world::DIRTY_RECALL != 0 { g.ensure_recall_threads_seeded(); }
                                    self.refresh_threads(&g, mask);
                                }
                                self.world_seen.store(g.lines_seen(), std::sync::atomic::Ordering::Release);
                            } else {
                                self.world_seen.store(g.lines_seen(), std::sync::atomic::Ordering::Release);
                                if g.lines_seen() >= total {
                                    caught_up = true;
                                }
                            }
                        }
                        if caught_up {
                            break;
                        }
                        off = next;
                        if off < items.len() {
                            tokio::task::yield_now().await;
                        }
                    }
                    if caught_up {
                        break;
                    }
                }
                return;
            }
            let notified = self.preload_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.preloading.load(std::sync::atomic::Ordering::Acquire) {
                notified.await;
            }
        }
    }
    /// Read-only view of the world caught up with the log. Shared across concurrent readers and never blocked by writers' `commit_many` IO.
    /// Single-flight `preloading` guard deduplicates `store.range` across concurrent catch-up callers, reading chunks strictly OFF-LOCK.
    pub async fn world_read(&self) -> impl std::ops::Deref<Target = World> + Send + '_ {
        #[cfg(test)]
        self.world_acquires.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        loop {
            if self.hub.store.len() <= self.world_seen.load(std::sync::atomic::Ordering::Acquire) {
                let g = prof_lock!("bots.world", self.world.read().await);
                if self.hub.store.len() <= g.lines_seen() {
                    return g;
                }
            }
            Box::pin(self.catch_up_off_lock()).await;
        }
    }
    /// Drain pending `World::steps` for `after_steps()`.
    /// Uses a shared `world_read()` fast path when `steps` is empty (99% of commits), avoiding both
    /// `tx_lock()` and exclusive `world.write()` contention on every log commit.
    pub(super) async fn take_steps(&self) -> (Vec<super::world::StepEnd>, bool) {
        {
            let w = self.world_read().await;
            if w.steps.is_empty() {
                return (Vec::new(), false);
            }
        }
        let mut g = prof_lock!("bots.world", self.world.write().await);
        if g.steps.is_empty() {
            return (Vec::new(), false);
        }
        let steps = std::mem::take(&mut g.steps);
        let on = g.setting("mail.on", "off") == "on" || !g.uber_bot().is_empty();
        (steps, on)
    }
    /// The world caught up with the log; the guard holds both the writer transaction lock (`tx`) and exclusive access to `World`.
    /// Reads every new log chunk strictly OFF-LOCK via `catch_up_off_lock()` so `bots.world.write()` never performs disk I/O
    /// or blocks concurrent `world_read()` callers (e.g. `view.bot_page`).
    pub async fn world(&self) -> impl std::ops::DerefMut<Target = World> + Send + '_ {
        #[cfg(test)]
        self.world_acquires.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _tx = self.tx.lock().await;
        loop {
            if self.hub.store.len() <= self.world_seen.load(std::sync::atomic::Ordering::Acquire) {
                let g = prof_lock!("bots.world", self.world.write().await);
                if self.hub.store.len() <= g.lines_seen() {
                    return WorldGuard { guard: g, _tx };
                }
            }
            Box::pin(self.catch_up_off_lock()).await;
        }
    }
    /// B.Hub.id(prefix, now, seq): seq is the log's length; one request at a time makes it unique within a prefix
    pub(super) fn hub_id(&self, prefix: &str, now: u64) -> String { self.id(prefix, now) }
    pub(super) async fn commit_reply_pub(&self, id: &Value, events: Vec<Value>) -> Vec<Value> { self.commit_reply(id, events).await }
    pub(super) async fn inbox_deliver_raw(&self, th: &str, msg: &str, text: &str, o: Option<(String, String, String)>) -> Result<(), String> { self.inbox.deliver(th, msg, text, o).await }
    pub(super) async fn inbox_deliver_role(&self, system: bool, th: &str, msg: &str, text: &str, o: Option<(String, String, String)>) -> Result<(), String> { if system { self.inbox.deliver_system(th, msg, text, o).await } else { self.inbox.deliver(th, msg, text, o).await } }
    pub(super) async fn inbox_note(&self, th: &str, id: &str, text: &str) -> Result<(), String> { self.inbox.note(th, id, text).await }
    pub(super) async fn inbox_defer(&self, th: &str, id: &str, text: &str) -> Result<(), String> { self.inbox.defer(th, id, text).await }
    pub(super) async fn inbox_ride(&self, th: &str, id: &str, text: &str) -> Result<(), String> { self.inbox.ride(th, id, text).await }
    pub(super) async fn inbox_deliver(&self, k: &super::routines::Wake) -> Result<(), String> { self.inbox.deliver(&k.thread, &k.msg, &k.text, k.origin.clone()).await }
    /// B.Hub.id(prefix, now, seq) with seq the log's length. A Step is atomic, so two ids of one second never share a length; here a request decides
    /// before it commits, so a second id asked for in the same second while the log has not grown gets the next number (an id stays what it was otherwise).
    pub(crate) fn id(&self, prefix: &str, now: u64) -> String {
        let len = self.hub.store.len() as u64; let mut l = self.last_id.lock().unwrap();
        let seq = if l.0 == now && len <= l.1 { l.1 + 1 } else { len };
        *l = (now, seq); hub_id(prefix, now, seq)
    }

    async fn commit_reply(&self, id: &Value, events: Vec<Value>) -> Vec<Value> {
        match self.hub.commit_many(&events).await { Ok(_) => vec![ok(id)], Err(e) => vec![err(id, &format!("{e:#}"))] }
    }

    pub(super) async fn create(self: &Arc<Self>, id: &Value, p: &Value) -> Vec<Value> {
        let name = gs(p, "name").trim().to_string(); let now = now_s();
        if !name_ok(&name) { return vec![err(id, "a bot's name is 1 to 24 letters, digits, - or _")] }
        let _tx = self.tx_lock().await;
        let (bot, th, evs) = {
            let w = self.world_read().await;
            if w.named(&name).is_some() { return vec![err(id, &format!("a bot named {name} already exists"))] }
            let default_prov = crate::settings::models::default_now(&w.setting("agent.provider", "claude"), "");
            let provider = gsd(p, "provider", &default_prov).to_string();
            let default_model = if gs(p, "provider").is_empty() || provider == default_prov { w.setting("agent.model", "") } else { String::new() };
            let model = crate::settings::models::sanitize_model_now(&provider, gsd(p, "model", &default_model));
            let (bot, th) = (self.id("b", now), self.id("t", now));
            // the cat: a look given is the person's pick (kept whatever the name), else the name's; `color` the fur's ("#rrggbb", "" the coat's own)
            let (look, auto) = match gnat(p, "look") { Some(l) => (l % super::cat::LOOKS, false), None => (super::cat::look_of(&name), true) };
            let color = gs(p, "color"); let color = super::cat::parse_color(color).map(super::cat::color_hex).unwrap_or_default();
            let evs = vec![json!({"$":"ThreadCreated","id":th,"project":"","title":name,"env":"local","branch":"","worktree":"","provider":provider,"model":model,"at":now}),
                super::catrig::with(json!({"$":"BotSet","id":bot,"name":name,"thread":th,"look":look,"persona":gs(p, "persona"),"at":now}), look, auto, &color)];
            (bot, th, evs)
        };
        let evs = self.accounts_created(evs).await;
        let r = self.hub.commit_many(&evs).await;
        drop(_tx);
        if let Err(e) = r { return vec![err(id, &format!("{e:#}"))] }
        // the reply goes first; the bot's folder and the promotion follow (BotFx home, BotFx uber)
        let me = self.clone(); let (b2, t2) = (bot.clone(), th.clone());
        let uber = p.get("uber").and_then(Value::as_bool).unwrap_or(false);
        // the folder first, then the reply: a message sent at once to a new bot starts a turn that needs its folder (without it: "its folder  is gone")
        me.home(&b2, &t2).await;
        if uber { let m2 = me.clone(); m2.job(async move { let _ = me.promote_job(&b2).await; }); }
        vec![json!({"t":"reply","id":id,"ok":true,"bot":bot})]
    }

    /// BotJob.home: the bot's folder `~/.backplane/bots/<bot>` (relocate::root; git init'ed), then the thread works there.
    pub(super) async fn home(&self, bot: &str, thread: &str) {
        if !safe_id(bot) { eprintln!("bots: not a folder name: {bot}"); return }
        let home = self.hub.cfg.home.clone();
        if !home.exists() { return }
        let path = super::relocate::root(&home).join(bot);
        let p2 = path.clone();
        let ran = tokio::task::spawn_blocking(move || {
            if !home.exists() { return false }
            let _ = std::fs::create_dir_all(&p2);
            if let Err(e) = super::own::repo(&p2) { eprintln!("bots: {e}") }
            true
        }).await.unwrap_or(false);
        if ran { let _ = self.hub.commit(&json!({"$":"WorktreeSet","id":thread,"branch":"","worktree":path.to_string_lossy(),"at":now_s()})).await; }
    }

    /// At start: a bot whose folder has no repository (the hub ended while it was being made) gets it now; its files are kept as they are.
    /// And each repository leaves the folders of the bot's threads alone (own.rs `repo`, `untrack`), before anything in the bot's chat can be pressed.
    /// (One with no threads yet gets that line with its first: each is a file written to the disk, and the hub waits for this.)
    pub(super) async fn homes_left(&self) {
        let dirs = self.homes_here().await;
        let _ = tokio::task::spawn_blocking(move || for d in dirs {
            if !d.join(".git").exists() || d.join("threads").exists() {
                if let Err(e) = super::own::repo(&d) { eprintln!("bots: {e}") }
                if let Err(e) = super::own::untrack(&d) { eprintln!("bots: the threads' folders could not be taken out of the index of {}: {e}", d.display()) }
            }
        }).await;
    }
    /// At start, while the hub serves already (a file written for each bot, once): the move's marker leaves the bots' Changes (own.rs `leave_marker`).
    pub(super) async fn marks_left(&self) {
        let dirs = self.homes_here().await;
        let _ = tokio::task::spawn_blocking(move || for d in dirs { super::own::leave_marker(&d) }).await;
    }
    /// The folders of the bots that live on this machine, those that are there.
    async fn homes_here(&self) -> Vec<std::path::PathBuf> {
        if crate::copy::on() || !self.hub.setting("home.at").await.unwrap_or_default().is_empty() { return vec![] } // (the bots are on another machine)
        let root = super::relocate::root(&self.hub.cfg.home);
        let w = self.world_read().await; w.bots.iter().filter(|(id, b)| !b.deleted && safe_id(id)).map(|(id, _)| root.join(id)).filter(|d| d.is_dir()).collect()
    }

    async fn edit(&self, id: &Value, p: &Value) -> Vec<Value> {
        let bot = gs(p, "bot");
        let _tx = self.tx_lock().await;
        let evs = {
            let w = self.world_read().await;
            if !w.live(bot) { return vec![err(id, "no such bot")] }
            let b = w.bot(bot).cloned().unwrap();
            let now = now_s();
            // who does its long work (bots/own.rs): "coordinator" hands it to threads of its own, "worker" does it in its chat
            if let Some(m) = p.get("mode").and_then(Value::as_str) {
                if !matches!(m, "coordinator" | "worker") { return vec![err(id, "a bot is a coordinator or a worker")] }
                return self.commit_reply(id, vec![json!({"$":"SettingSet","key":super::own::mode_key(bot),"value":m,"at":now})]).await
            }
            // Settings' infinite-context switch: the bot's own setting, nothing else changes
            if let Some(r) = p.get("recall").and_then(Value::as_str) {
                let v = if r == "off" { "off" } else { "on" };
                vec![json!({"$":"SettingSet","key":format!("recall.bot.{bot}"),"value":v,"at":now})]
            } else {
                // a new name (Settings, setup's Meet your bots): free and well formed; the bot's chat is titled with it too
                let name = p.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty() && *n != b.name).map(str::to_string);
                if let Some(n) = &name {
                    if !name_ok(n) { return vec![err(id, "a bot's name is 1 to 24 letters, digits, - or _")] }
                    if w.named(n).map_or(false, |o| o.id != b.id) { return vec![err(id, &format!("a bot named {n} already exists"))] }
                }
                let new_name = name.clone().unwrap_or_else(|| b.name.clone());
                // the cat: `look` picks one (Different cat), `auto: true` gives it back to the name, `color` sets the fur ("" the coat's own); unsaid, each stays
                let (look, auto) = if p["auto"] == true { (super::cat::look_of(&new_name), true) } else if let Some(l) = gnat(p, "look") { (l % super::cat::LOOKS, false) }
                    else if b.auto { (super::cat::look_of(&new_name), true) } else { (b.look, false) };
                let color = match p.get("color").and_then(Value::as_str) { Some(c) => super::cat::parse_color(c).map(super::cat::color_hex).unwrap_or_default(), None => b.color.clone() };
                let ev = super::catrig::with(json!({"$":"BotSet","id":b.id,"name":new_name,"thread":"","look":look,"persona":gsd(p, "persona", &b.persona),"at":now}), look, auto, &color);
                let mut evs = vec![ev];
                if name.is_some() && !b.thread.is_empty() { evs.push(json!({"$":"ThreadRenamed","id":b.thread,"title":new_name,"at":now})) }
                w.also(now, evs)
            }
        };
        self.commit_reply(id, evs).await
    }

    /// Delete bot: what its confirm says (`api::delete_ask`) and no more: the bot, its threads (its chat and its mail runs, each deleted as
    /// the sidebar's Delete does: `thread.delete`), its routines and its home folder (`<bots root>/<bot>`). The uberbot is refused.
    async fn delete(&self, id: &Value, p: &Value) -> Vec<Value> {
        let bot = gs(p, "bot");
        let _tx = self.tx_lock().await;
        // its own work goes with it (bots/own.rs): the threads whose place is the bot
        let place = super::own::place(bot);
        let mut work: Vec<String> = self.hub.model().await.threads.iter().filter(|(_, t)| !t.deleted && t.project == place).map(|(i, _)| i.clone()).collect(); work.sort();
        let (threads, evs) = {
            let w = self.world_read().await;
            if !w.live(bot) { return vec![err(id, "no such bot")] }
            if w.uber_is(bot) { return vec![err(id, "the uberbot cannot be deleted")] }
            let mut threads = owned_threads(&w, bot); threads.extend(work);
            let now = now_s();
            let mut evs = vec![json!({"$":"BotDeleted","id":bot,"at":now})];
            let mut rs: Vec<&String> = w.routines.values().filter(|r| r.bot == bot && !r.deleted).map(|r| &r.id).collect(); rs.sort();
            evs.extend(rs.into_iter().map(|r| json!({"$":"RoutineDeleted","id":r,"at":now})));
            // its threads go in the same commit, so a hub that ends now starts none of them again; the mark is there until the rest is done (`left_deletes`)
            evs.extend(threads.iter().map(|t| json!({"$":"ThreadDeleted","id":t,"at":now})));
            evs.push(json!({"$":"SettingSet","key":format!("{DELETING}{bot}"),"value":json!(threads).to_string(),"at":now}));
            (threads, evs)
        };
        let r = self.commit_reply(id, evs).await;
        drop(_tx);
        if r[0]["ok"] != true { return r }
        self.delete_rest(bot, &threads).await; r
    }
    /// Deletions a hub that ended in between left half done. Only the person's own: a bot that moved to another machine is deleted here too, and its files are not this one's to remove.
    pub(super) async fn left_deletes(&self) {
        if crate::copy::on() || crate::guard::safe() { return }
        let left: Vec<(String, Vec<String>)> = { let w = self.world_read().await; w.settings.entries_with_prefix(DELETING).into_iter().filter_map(|(k, v)| {
            let bot = k.strip_prefix(DELETING)?.to_string(); if v.is_empty() || w.live(&bot) { return None } Some((bot, serde_json::from_str(&v).unwrap_or_default())) }).collect() };
        for (bot, threads) in left { self.delete_rest(&bot, &threads).await }
    }
    async fn delete_rest(&self, bot: &str, threads: &[String]) {
        // B.AgentStop only after the commit; BotFx gone (the browser page) is the term lane's: PARITY
        for th in threads { self.inbox.stop(th).await }
        if let Some(h) = self.hub.rpc_for("thread.delete") {
            for th in threads { let _ = h.call(&self.hub, &Caller { gen: "bots".into(), client: 0 }, &json!(0), "thread.delete", &json!({"thread": th})).await; }
        }
        let gone = !safe_id(bot) || {
            let dir = super::relocate::root(&self.hub.cfg.home).join(bot);
            tokio::task::spawn_blocking(move || !dir.is_dir() || std::fs::remove_dir_all(&dir).map_err(|e| eprintln!("bots: delete: {}: {e}", dir.display())).is_ok()).await.unwrap_or(false)
        };
        if gone { let _ = self.hub.commit(&json!({"$":"SettingSet","key":format!("{DELETING}{bot}"),"value":"","at":now_s()})).await; }
    }

    /// The text of a message filed in a bot's thread, read from the log
    fn quoted(&self, w: &World, thread: &str, msg: &str) -> Option<String> {
        let one = |id: &str| {
            let line = self.hub.store.get(w.msg_line(thread, id)? - 1).ok()?;
            serde_json::from_str::<Value>(&line).ok()?.get("text")?.as_str().map(str::to_string)
        };
        if !msg.contains(',') { return one(msg) }
        let parts: Vec<String> = msg.split(',').filter(|s| !s.is_empty()).filter_map(one).collect();
        (!parts.is_empty()).then(|| parts.join("\n\n---\n\n"))
    }

    /// Bots.say.msg / Bots.space: a person talks to a bot, the conversation starts over at hop 0. `msg` names a retry (stored once).
    /// Accounts.created: a thread of a provider with accounts starts on the default account (frozen at creation); the binding follows its ThreadCreated
    pub(super) async fn accounts_created(&self, evs: Vec<Value>) -> Vec<Value> {
        let mut out = Vec::with_capacity(evs.len() + 1);
        for e in evs {
            let bind = if e["$"] == "ThreadCreated" && matches!(e["provider"].as_str(), Some("claude") | Some("codex")) {
                let p = e["provider"].as_str().unwrap_or("");
                let v = self.hub.setting(&format!("account.default.{p}")).await.unwrap_or_else(|| "{\"id\":\"\",\"epoch\":0}".into());
                Some(json!({"$":"SettingSet","key":format!("account.thread.{}.{p}", e["id"].as_str().unwrap_or("")),"value":v,"at":e["at"]}))
            } else { None };
            out.push(e); out.extend(bind);
        }
        out
    }
    pub fn set_star(&self, f: Arc<StarPrompt>) { let _ = self.star.set(f); }
    /// Star.accepted: a prompt a person typed (a client request, not a retry, not blank) counts once; (events to commit with it, the offer frame to push after)
    pub(super) fn star_for(&self, client: Option<u64>, msg: &str, text: &str, now: u64) -> (Vec<Value>, Option<(u64, Value)>) {
        let (Some(c), Some(f)) = (client, self.star.get()) else { return (vec![], None) };
        if text.trim().is_empty() { return (vec![], None) }
        let (evs, offer) = f(msg, now); (evs, offer.map(|o| (c, o)))
    }
    async fn say(&self, id: &Value, bot: &str, text: &str, msg: &str, to: &str, star: Option<u64>) -> Vec<Value> {
        struct InflightGuard<'a> {
            set: &'a std::sync::Mutex<std::collections::HashSet<(String, String)>>,
            key: (String, String),
        }
        impl Drop for InflightGuard<'_> {
            fn drop(&mut self) {
                self.set.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.key);
            }
        }
        let mut _tx = self.tx_lock().await;
        let check = {
            let w = self.world_read().await;
            if !w.live(bot) { return vec![err(id, "no such bot")] }
            let th = w.bot(bot).map(|b| b.thread.clone()).unwrap_or_default();
            if !msg.is_empty() && (w.has_msg(&th, msg) || self.inflight.lock().unwrap_or_else(|e| e.into_inner()).contains(&(th.clone(), msg.to_string()))) { return vec![ok(id)] }
            th
        };
        if star.is_some() && !text.trim().is_empty() {
            drop(_tx);
            if let Some(why) = crate::settings::provider_notice::send_guard(&self.hub).await {
                return vec![crate::settings::provider_notice::rpc_error_reply(id, why)];
            }
            _tx = self.tx_lock().await;
        }
        let (th, text, mid, evs, offer, _inflight_guard) = {
            let w = self.world_read().await;
            if !w.live(bot) { return vec![err(id, "no such bot")] }
            let th = if check.is_empty() { w.bot(bot).map(|b| b.thread.clone()).unwrap_or_default() } else { check };
            let now = now_s(); let mid = if msg.is_empty() { self.id("m", now) } else { msg.to_string() };
            let key = (th.clone(), mid.clone());
            {
                let mut inf = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
                if !msg.is_empty() && (w.has_msg(&th, msg) || inf.contains(&key)) { return vec![ok(id)] }
                inf.insert(key.clone());
            }
            let guard = InflightGuard { set: &self.inflight, key };
            let q = if to.is_empty() { None } else { self.quoted(&w, &th, to) };
            let text = reply::resolve(to, q.as_deref(), text);
            let (extra, offer) = self.star_for(star, &mid, &text, now);
            let mut evs = vec![json!({"$":"BotWoke","bot":bot,"hop":0,"at":now})]; evs.extend(extra);
            (th, text, mid, evs, offer, guard)
        };
        let woke = self.hub.commit_many(&evs).await;
        if woke.is_ok() { if let Some((c, f)) = offer { self.hub.push(c, f); } }
        drop(_tx);
        let r = match woke { Ok(_) => self.inbox.deliver(&th, &mid, &text, None).await, Err(e) => Err(format!("{e:#}")) };
        drop(_inflight_guard);
        match r { Ok(()) => vec![ok(id)], Err(e) => vec![err(id, &e)] }
    }

    /// a room the person makes is permanent; an edit (`room` given) keeps the room's life
    async fn room(&self, id: &Value, p: &Value) -> Vec<Value> {
        let _tx = self.tx_lock().await;
        let (rid, members, now) = {
            let w = self.world_read().await; let now = now_s(); let rid = if gs(p, "room").is_empty() { self.id("r", now) } else { gs(p, "room").to_string() };
            // a rename (no `members`: a room row's Rename) keeps the room's members
            let members = match (p.get("members"), w.room(&rid)) { (None, Some(r)) => r.members.join("\n"), _ => gs(p, "members").to_string() };
            (rid, members, now)
        };
        self.commit_reply(id, vec![json!({"$":"RoomSet","id":rid,"name":gsd(p, "name", "room"),"members":members,"at":now})]).await
    }
    /// Life.keep: the person keeps a bots' exchange room (open or closed): permanent from now on, listed and shown
    pub(crate) async fn room_keep(&self, id: &Value, room: &str) -> Vec<Value> {
        let _tx = self.tx_lock().await;
        let (r, now) = {
            let w = self.world_read().await; let now = now_s();
            let Some(r) = w.room(room).filter(|r| !r.id.starts_with("dm:") && !r.id.contains('~')).cloned() else { return vec![err(id, "no such room here")] };
            if !r.ephemeral { return vec![ok(id)] }
            (r, now)
        };
        self.commit_reply(id, vec![json!({"$":"RoomSet","id":r.id,"name":r.name,"members":r.members.join("\n"),"ephemeral":false,"closed":false,"at":now})]).await
    }

    /// Bots.post.id: a person's post in a room (hop 0): logged, then every other member here hears it (never a held one, never when the
    /// mail funnel files the post or the member is the uberbot: Bots.wake.room). Members elsewhere ("name@peer") are the net lane's.
    async fn post(&self, id: &Value, p: &Value, star: Option<u64>) -> Vec<Value> { match self.post_k(p, star).await { Ok(()) => vec![ok(id)], Err(e) => vec![err(id, &e)] } }
    /// a person's post with no client behind it for the star (swarm.post)
    pub(crate) async fn post_person(&self, p: &Value) -> Result<(), String> { self.post_k(p, None).await }
    /// The person's post: heard by every member (urgent for the threads), with its tags and mentions; it starts a paused room again (the
    /// guards count afresh from it). In a swarm that is over it is kept and wakes nobody.
    async fn post_k(&self, p: &Value, star: Option<u64>) -> Result<(), String> {
        let (msg, text) = (gs(p, "msg"), gs(p, "text"));
        let room_id = gs(p, "room");
        let attachments = if p["attachments"].is_null() { vec![] } else {
            if self.world_read().await.room(room_id).is_none() { return Err("no such room".into()) }
            let (home, room, list) = (self.hub.cfg.home.clone(), room_id.to_string(), p["attachments"].clone());
            tokio::task::spawn_blocking(move || crate::files::room_images::prepare(&home, &room, &list)).await.map_err(|e| e.to_string())??
        };
        if text.trim().is_empty() && attachments.is_empty() { return Err("empty message".into()) }
        // a swarm whose home is another machine (bots/xswarm.rs): the person's post is asked of its home, and waits here while that machine is away
        let far_home = { let w = self.world_read().await; w.room(gs(p, "room")).filter(|r| r.swarm()).and_then(|r| super::xswarm::home_of(&w, &r.id).map(|l| (r.id.clone(), l))) };
        if let Some((room, link)) = far_home { let Some(me) = self.swarm_arc() else { return Err("not ready".into()) }; let mut args = json!({"text":text,"msg":msg,"tags":p["tags"],"machineTargets":p["machineTargets"]});
            if !attachments.is_empty() { args["attachments"] = Value::Array(attachments) }
            let (ok, r) = me.x_post_send("", &room, &link, &args).await; return if ok { Ok(()) } else { Err(gs(&r, "error").to_string()) } }
        let _tx = self.tx_lock().await;
        let (room, ev, pending, offer, syn, now) = {
            let w = self.world_read().await;
            let Some(room) = w.room(gs(p, "room")).cloned() else { return Err("no such room".into()) };
            if !msg.is_empty() && w.has_post(msg) { return Ok(()) }
            let now = now_s(); let mid = if msg.is_empty() { self.id("p", now) } else { msg.to_string() };
            let rr = super::post::RoomRef { id: room.id.clone(), name: room.name.clone(), members: room.members.clone() };
            let (mut extra, offer) = self.star_for(star, &mid, text, now);
            let mut heard = if room.ended() { super::post::Heard::held("over") } else { super::post::Heard::live() };
            if !attachments.is_empty() { heard.fields.insert("attachments".into(), Value::Array(attachments)); }
            let tags: Vec<String> = p.get("tags").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            let tags = super::gate::tags_of(&tags); if !tags.is_empty() { heard.fields.insert("tags".into(), json!(tags)); }
            let words = crate::agents::refs::mention_text(text, true);
            let ms = super::swarm::mentioned_members(&w, &room, &words); if !ms.is_empty() { heard.fields.insert("mentions".into(), json!(ms)); }
            if room.paused() && !room.ended() { extra.insert(0, room.set_ev(now, |x| { x.state = String::new(); x.reason = String::new() }));
                extra.extend(self.resume_facts(&w, &room, true, now)) } // a swarm: what Resume does too (held posts released, the pause's facts gone)
            let (ev, pending) = self.post_plan(&w, now, "", "you", "", &rr, text, 0, &mid, extra, heard);
            let syn = room.swarm() && !room.ended() && tags.iter().any(|t| t == "synthesis");
            (room, ev, pending, offer, syn, now)
        };
        if let Some(post) = ev.last().filter(|e| e["attachments"].is_array()) {
            let (home, post) = (self.hub.cfg.home.clone(), post.clone());
            tokio::task::spawn_blocking(move || crate::files::room_images::snapshot(&home, gs(&post,"room"), gs(&post,"id"), &post["attachments"])).await.map_err(|e| e.to_string())??;
        }
        self.hub.commit_many(&ev).await.map_err(|e| format!("{e:#}"))?;
        if let Some((c, f)) = offer { self.hub.push(c, f); }
        if syn {
            self.swarm_end_person_unlocked(&room, text, now).await;
        }
        drop(_tx);
        let mut pending = pending;
        pending.add_person_hint(&crate::agents::refs::delivery_hint(text, &p["machineTargets"]));
        self.post_finish(pending, 0).await;
        Ok(())
    }

    /// Bots.uber: the person makes a bot the uberbot ("" takes it back). A promotion first has the bot backed up; the log learns of it only when that worked.
    async fn uber(self: &Arc<Self>, id: &Value, bot: &str) -> Vec<Value> {
        let _tx = self.tx_lock().await;
        {
            let w = self.world_read().await;
            if bot.is_empty() { // demote: nothing to change when there is no uberbot
                if w.setting("uber.bot", "").is_empty() { return vec![ok(id)] }
                drop(w);
                return self.commit_reply(id, vec![json!({"$":"UberSet","bot":"","uid":"","at":now_s()})]).await;
            }
            if bot.contains('~') { return vec![err(id, "that machine did not take it: that is done on its own machine")] } // a bot elsewhere: the far layer answers (net lane)
            if !w.live(bot) { return vec![err(id, "only a bot on this machine can be the uberbot")] }
            if bot == w.setting("uber.bot", "") && !w.setting("uber.uid", "").is_empty() { return vec![ok(id)] }
        }
        drop(_tx);
        match self.promote_job(bot).await { Ok(uid) => vec![json!({"t":"reply","id":id,"ok":true,"uid":uid})], Err(e) => vec![err(id, &e)] }
    }
    /// BotJob.uber: back the bot up (`<home>/backups/uber-<now>-<bot>`: its folder and the log lines naming it or its thread), then log UberSet
    async fn promote_job(&self, bot: &str) -> Result<String, String> {
        if !safe_id(bot) { return Err("not a bot id".into()) }
        let thread = { let w = self.world_read().await; w.bot(bot).map(|b| b.thread.clone()).unwrap_or_default() };
        if !thread.is_empty() && !safe_id(&thread) { return Err("not a bot id".into()) }
        let now = now_s(); let home = self.hub.cfg.home.to_string_lossy().to_string(); let broot = super::relocate::root(&self.hub.cfg.home).to_string_lossy().into_owned();
        let (b, t) = (bot.to_string(), if thread.is_empty() { bot.to_string() } else { thread });
        let ran = tokio::task::spawn_blocking(move || crate::proc::std_cmd(crate::proc::Kind::Local, "sh").args(["-c", BACKUP_SH, "sh", &home, &now.to_string(), &b, &t, &broot]).current_dir("/").status().map(|s| s.success()).unwrap_or(false)).await.unwrap_or(false);
        if !ran { return Err("could not back the bot up; nothing changed".into()) }
        let mut seed = [0u8; 4]; let _ = crate::plat::fs::random(&mut seed);
        let uid = format!("u{now}-{}", hex::encode(seed));
        let _tx = self.tx_lock().await;
        self.hub.commit(&json!({"$":"UberSet","bot":bot,"uid":uid,"at":now})).await.map_err(|e| format!("{e:#}"))?;
        Ok(uid)
    }
}
const BACKUP_SH: &str = "set -e; d=\"$1/backups/uber-$2-$3\"; mkdir -p \"$d\"; if [ -d \"$5/$3\" ]; then cp -a \"$5/$3\" \"$d/home\"; fi; grep -F -e \"$3\" -e \"$4\" \"$1/events.jsonl\" > \"$d/events.jsonl\" || [ $? -eq 1 ]";

/// a person's prompt through a client connection (never a retry): the connection the star offer would go to
fn human(who: &Caller, p: &Value) -> Option<u64> { if who.client > 0 && matches!(p.get("retry"), None | Some(Value::Null) | Some(Value::Bool(false))) { Some(who.client) } else { None } }

struct Rpc(Arc<Bots>);
impl RpcHandler for Rpc {
    /// A member thread of the room, or the thread of a bot in it.
    fn hears<'a>(&'a self, room: &'a str, thread: &'a str) -> Fut<'a, bool> {
        Box::pin(async move { let w = self.0.world_read().await; w.room(room).is_some_and(|r| r.members.iter().any(|m| m.strip_prefix(super::world::THREAD) == Some(thread) || w.bot(m).is_some_and(|b| b.thread == thread))) })
    }
    fn methods(&self) -> &'static [&'static str] { &["bots.create", "bots.edit", "bots.delete", "bots.say", "bots.room", "bots.room_keep", "bots.room_delete", "bots.post", "bots.remember", "bots.forget", "bots.space", "bots.uber", "bots.routine", "bots.routine_delete", "bots.routine_run", "bots.routine_again", "bots.hook", "bots.hook_token", "bots.hook_revoke", "bots.pin", "bots.uber_home", "bots.uber_join", "bots.projects", "bots.project_state", "rules.set", "rules.drop", "board.set", "board.drop"] }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let b = &self.0;
            match method {
                "bots.create" => b.create(id, p).await,
                "bots.edit" => b.edit(id, p).await,
                "bots.delete" => b.delete(id, p).await,
                "bots.say" => {
                    let star = human(who, p);
                    // as a message in a thread does: the bot's browser page is its own again
                    if star.is_some() { if let Some(d) = crate::term::driver::get(&b.hub) { d.person_spoke(gs(p, "bot")).await } }
                    b.say(id, gs(p, "bot"), gs(p, "text"), gs(p, "msg"), gs(p, "reply"), star).await
                }
                "bots.room" => b.room(id, p).await,
                "bots.room_keep" => b.room_keep(id, gs(p, "room")).await,
                "bots.room_delete" => { let _tx = b.tx_lock().await; b.commit_reply(id, vec![json!({"$":"RoomDeleted","id":gs(p, "room"),"at":now_s()})]).await }
                "bots.post" => {
                    let mut post = p.clone();
                    if matches!(who.gen.as_str(), "far" | "home") {
                        post["machineTargets"] = crate::session::composer::mention::received_targets(p);
                    } else if let Some(o) = post.as_object_mut() { o.remove("machineTargets"); }
                    b.post(id, &post, human(who, p)).await
                }
                "bots.forget" => { let _tx = b.tx_lock().await; let evs = { let w = b.world_read().await; let now = now_s(); w.also(now, vec![json!({"$":"MemoryForgot","bot":gs(p, "bot"),"key":gs(p, "key"),"at":now})]) }; b.commit_reply(id, evs).await }
                "bots.remember" => { let _tx = b.tx_lock().await; let evs = { let w = b.world_read().await; let now = now_s(); w.also(now, vec![json!({"$":"MemorySaved","bot":gs(p, "bot"),"key":mem_key(gs(p, "key")),"kind":mem_kind(gs(p, "kind")),"text":gs(p, "text"),"tags":gs(p, "tags"),"at":now})]) }; b.commit_reply(id, evs).await }
                "bots.space" => { let text = space_msg(gs(p, "action"), gs(p, "value")); b.say(id, gs(p, "bot"), &text, "", "", None).await }
                "bots.uber" => b.uber(id, gs(p, "bot")).await,
                // the projects with their state, and a change to one's disposition, next action, goal or state line, for the person's clients and tools
                "bots.projects" => match b.projects_json(true, gs(p, "disposition")).await { Ok(projects) => vec![json!({"t":"reply","id":id,"ok":true,"projects":projects})], Err(e) => vec![err(id, &e)] },
                "bots.project_state" => { let _tx = b.tx_lock().await; match b.project_state_set("person", p, now_s()).await { Ok(project) => vec![json!({"t":"reply","id":id,"ok":true,"project":project})], Err(e) => vec![err(id, &e)] } }
                "bots.routine" => b.routine(id, p).await,
                "bots.routine_delete" => { let _tx = b.tx_lock().await; let evs = { let w = b.world_read().await; let now = now_s(); w.also(now, vec![json!({"$":"RoutineDeleted","id":gs(p, "routine"),"at":now})]) }; b.commit_reply(id, evs).await }
                // Bots.hook_revoke: the log notes it (a revoked hook keeps its name and counts); the secret is the server's and has no Rust store yet (bots.hook makes none)
                "bots.hook" => b.hook_new(id, p).await,
                "bots.hook_token" => b.hook_token(id, p).await,
                "bots.hook_revoke" => { let _tx = b.tx_lock().await; let hid = gs(p, "hook"); if !b.world_read().await.hooks.contains_key(hid) { return vec![err(id, "no such webhook")] } let now = now_s(); let r = b.commit_reply(id, vec![json!({"$":"HookSet","id":hid,"bot":"","name":"","revoked":true,"at":now})]).await; super::hooks::forget(&b.hub.cfg.home, hid); r }
                "bots.routine_run" => b.routine_run(id, gs(p, "routine"), None).await,
                "bots.routine_again" if human(who,p).is_some() && p["last"].is_u64() => b.routine_run(id, gs(p,"routine"), p["last"].as_u64()).await,
                "bots.pin" => b.pin(id, p).await,
                "bots.uber_home" => b.uber_home(id).await,
                "bots.uber_join" => b.uber_join(id, gs(p, "uid")).await,
                "rules.set" | "rules.drop" | "board.set" | "board.drop" => {
                    let (ok, r) = b.person_call_unlocked(method, p, now_s()).await;
                    vec![if ok { json!({"t":"reply","id":id,"ok":true,"result":r}) } else { err(id, gs(&r, "error")) }]
                }
                _ => vec![err(id, "unknown bots request")],
            }
        })
    }
}

#[cfg(test)]
mod cold_ckpt_tests {
    use super::*;
    use crate::hub::{Cfg, Hub, TestHub};

    struct NoopInbox;
    impl Inbox for NoopInbox {
        fn deliver<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: Option<(String, String, String)>) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn stop<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
    }

    #[tokio::test]
    async fn cold_checkpoint_off_lock_matches_world_save_without_acquiring_bots_world() {
        let home = crate::plat::tmp::dir("bots-cold-ckpt");
        let hub = Hub::start(
            Cfg { home: home.to_path_buf(), version: "0.15.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let hub = TestHub::new(hub, home);
        let bots = Bots::start_with((*hub).clone(), Arc::new(NoopInbox)).await;
        let now = 1_750_000_000u64;
        let mut evs = vec![
            json!({"$":"BotSet","id":"bub","name":"Bub","thread":"tb","at":now}),
            json!({"$":"SettingSet","key":"uber.bot","value":"bub","at":now}),
        ];
        // Exceed the 5,000-line checkpoint threshold after start_with (so no ckpt/bots.json exists yet)
        for i in 0..5_050u32 {
            evs.push(json!({"$":"SettingSet","key":format!("run.bound.t{i:05}"),"value":format!("v-{i}"),"at":now + i as u64}));
        }
        hub.commit_many(&evs).await.unwrap();
        let ckpt_path = crate::ckpt::dir(hub.store.path()).join("bots.json");
        assert!(!ckpt_path.exists());

        // Hold `bots.world.write()` across the entire off-lock cold fold + checkpoint save:
        // if cold_fold_off_lock ever touched `bots.world`, this would deadlock!
        // Save via `ckpt::save_json` directly (bypassing process-wide `ckpt::LAST` which parallel
        // tests in the same binary can advance independently).
        let _exclusive_world_guard = bots.world.write().await;
        let store = hub.store.clone();
        let target = store.len();
        let ckpt_path_bg = ckpt_path.clone();
        let folded_seen = tokio::task::spawn_blocking(move || {
            let w = cold_fold_off_lock(&store, target)?;
            let seen = w.lines_seen();
            crate::ckpt::save_json(&ckpt_path_bg, &store, seen, crate::ckpt::stamps::BOTS, &w);
            Some(seen)
        })
        .await
        .unwrap();
        assert_eq!(folded_seen, Some(target), "cold_fold_off_lock must fold all lines without acquiring bots.world");
        assert!(ckpt_path.exists(), "ckpt/bots.json must exist on disk");
        drop(_exclusive_world_guard);

        let loaded = World::load(&hub.store).expect("saved cold checkpoint must load cleanly");
        let mut reference = World::default();
        reference.sync(&hub.store).unwrap();
        assert_eq!(loaded.lines_seen(), reference.lines_seen());
        assert_eq!(loaded.uber_bot(), reference.uber_bot());
        assert_eq!(loaded.setting("run.bound.t00000", ""), "v-0");
        assert_eq!(loaded.setting("run.bound.t05049", ""), "v-5049");
    }
}
