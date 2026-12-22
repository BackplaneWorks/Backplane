//! The hub core for native clients: connection identity, view requests, reply assembly,
//! segmentation, change notices. State is what the event log folds to; the picture comes from
//! the presenter. (window/overlay for phones arrive with M2's windowed history.)
use crate::{api::{AuthRoute, Caller, FarView, Transform, HttpHandler, Observer, Pairing, RpcHandler, Ticker}, auth::Auth, model::Model, presenter::Presenter, store::Store};
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc};
use tokio::sync::{broadcast, RwLock};


pub struct Cfg { pub home: PathBuf, pub version: String, pub commit: String, pub listen: String, pub os: String, pub arch: String }

/// What `Hub::rebuild_presenter` did: ran the rebuild (and whether the restart took), or left the request to the rebuild already running.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Rebuilt { Ran(bool), Merged }

/// Reads a view sent to a linked machine, waiting for its answer: (client, request id) -> (method, view, target).
static FAR_READS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(u64, String), (String, String, Value)>>> = std::sync::LazyLock::new(Default::default);

#[inline]
fn lock_or_recover<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
#[inline]
fn read_or_recover<T>(m: &std::sync::RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    m.read().unwrap_or_else(|e| e.into_inner())
}
#[inline]
fn write_or_recover<T>(m: &std::sync::RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    m.write().unwrap_or_else(|e| e.into_inner())
}

pub struct Hub {
    pub cfg: Cfg, pub auth: Auth, pub epoch: String, pub presenter: Arc<dyn Presenter>,
    pub(crate) ask_index: std::sync::Mutex<crate::data::AskIndex>,
    pub store: Store, pub model: RwLock<Model>, gen: AtomicU64, pub changed: broadcast::Sender<u64>, pub frames: broadcast::Sender<Value>, pub native_key: String,
    commits: tokio::sync::mpsc::UnboundedSender<Commit>,
    rpc: std::sync::RwLock<std::collections::HashMap<&'static str, Arc<dyn RpcHandler>>>, http: std::sync::RwLock<Vec<(&'static str, Arc<dyn HttpHandler>)>>,
    pub(crate) quiet: Arc<crate::net::quiet::Wake>,
    observers: std::sync::RwLock<Vec<Arc<dyn Observer>>>, transforms: std::sync::RwLock<Vec<Arc<dyn Transform>>>, far: std::sync::OnceLock<Arc<dyn FarView>>, far_router: std::sync::OnceLock<Arc<dyn crate::api::FarRouter>>, far_mcp: std::sync::OnceLock<Arc<dyn crate::api::FarMcp>>, mirror_feed: std::sync::OnceLock<Arc<dyn crate::api::MirrorFeed>>, mirror_gate: tokio::sync::Mutex<()>, mirrors: crate::mirror::Mirrors, rebuild_run: tokio::sync::Mutex<()>, rebuild_again: std::sync::atomic::AtomicBool, pairing: std::sync::OnceLock<Arc<dyn Pairing>>, auth_route: std::sync::OnceLock<Arc<dyn AuthRoute>>,
    live: std::sync::Mutex<std::collections::HashMap<String, String>>,
    /// The person's messages on their way into a thread (agents/mod.rs `deliver_k`): taken by the hub, not yet logged by the thread's agent, which
    /// logs a message only when it takes it (after an account check, behind a turn). Shown at the end of the thread meanwhile (present/thread.rs).
    incoming: std::sync::Mutex<std::collections::HashMap<String, Vec<(String, String, u64)>>>,
    pub window_bin: std::sync::OnceLock<PathBuf>,
    /// The hub's one account manager (settings/accounts_hub.rs `manager`): opened by whichever needs it first, the agents' recovery or settings::start, so neither waits on the other.
    pub voice_service: std::sync::OnceLock<Arc<crate::voice::session::Voice>>,
    pub accounts: std::sync::OnceLock<Arc<crate::settings::accounts_io::Accounts>>,
    /// Active foreground client views (`desk.look`), shared with `settings::alerts` and the mailroom.
    pub desks: Arc<crate::settings::alerts::Desks>,
    /// Per-hub home-move runtime state (transfer state, warnings, held messages, import dedup, preflight cache, ownership mutex).
    pub home_move: crate::net::homemove::MoveRuntime,
    me: std::sync::OnceLock<std::sync::Weak<Hub>>,
    outboxes: std::sync::Mutex<std::collections::HashMap<u64, Slot>>, outbox_max: std::sync::atomic::AtomicUsize, signal_seq: AtomicU64, id_alloc: AtomicU64, view_bump: AtomicU64, need_resync: std::sync::atomic::AtomicBool, tailnet: std::sync::atomic::AtomicBool, extra_info: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
    info_gen: AtomicU64, enrich_info_gen: AtomicU64, info_cache: std::sync::Mutex<Option<(u64, u64, Arc<Value>)>>, enrich_info_cache: std::sync::Mutex<Option<(u64, Arc<Value>)>>,
    /// Two-generation bounded `(key -> (seq, value))` cache for `setting` / `settings_batch`; validated against `Model`'s monotonic `seq` on every lookup.
    setting_cache: std::sync::Mutex<SettingCache>,
    /// Per-hub memoized state for `settings::driver::returns()` so steady-state 30s ticks with
    /// expired `account.limit.*` holds (`reset > 0`) do 0 `store.get_many` disk reads.
    pub(crate) returns_memo: std::sync::Mutex<Option<crate::settings::driver::ReturnsMemo>>,
}

/// Two-generation bounded cache of setting values keyed by setting name, validated by monotonic `seq`.
/// Avoids catastrophic full-cache clears when a batch (e.g. `told.*` + `room.seen.*`) crosses a single threshold.
#[derive(Default)]
struct SettingCache {
    new: std::collections::HashMap<String, (u32, String)>,
    old: std::collections::HashMap<String, (u32, String)>,
    bytes: usize,
}
impl SettingCache {
    // A settings batch can walk more than 4,096 small room.seen keys.
    // Preserve their hot neighbors and limit payload bytes independently.
    const MAX_ENTRIES: usize = 8192;
    const MAX_BYTES: usize = 512 << 10;
    const MAX_VAL_BYTES: usize = 64 * 1024;
    fn get(&mut self, key: &str, seq: u32) -> Option<String> {
        if let Some((cseq, cval)) = self.new.get(key) {
            return (*cseq == seq).then(|| cval.clone());
        }
        if let Some((cseq, cval)) = self.old.remove(key) {
            if cseq == seq {
                let val = cval.clone();
                self.put(key.to_string(), cseq, cval);
                return Some(val);
            }
        }
        None
    }
    fn put(&mut self, key: String, seq: u32, val: String) {
        if val.len() > Self::MAX_VAL_BYTES {
            return;
        }
        let key_len = key.len();
        let sz = key_len + val.len() + 64;
        if self.new.len() >= Self::MAX_ENTRIES || self.bytes + sz > Self::MAX_BYTES {
            self.old = std::mem::take(&mut self.new);
            self.bytes = 0;
        }
        if let Some((_, prev)) = self.new.insert(key, (seq, val)) {
            self.bytes = self.bytes.saturating_sub(key_len + prev.len() + 64);
        }
        self.bytes += sz;
    }
}

#[cfg(test)]
#[must_use = "dropping TestHub removes its temp home at once; bind it to a named variable"]
pub struct TestHub { pub hub: Arc<Hub>, pub _tmp: crate::plat::tmp::TempDir }
#[cfg(test)]
impl TestHub { pub fn new(hub: Arc<Hub>, tmp: crate::plat::tmp::TempDir) -> Self { Self { hub, _tmp: tmp } } }
#[cfg(test)]
impl std::ops::Deref for TestHub { type Target = Arc<Hub>; fn deref(&self) -> &Self::Target { &self.hub } }

/// One item of a connection's outbox: a value the hub encodes (CBOR with the dictionaries), or bytes that go out as
/// one binary frame exactly as given (plot frames carry byte strings and plain text the dictionaries would change).
pub enum Out { Value(Value), Raw(Vec<u8>), /// end the connection (its device was revoked)
    Close }

/// The most bytes a client's outbox may hold unread. A client that stops reading is dropped (it reconnects and resumes
/// from its cursor) rather than growing the hub without limit; droppable frames (terminal output, plots) are skipped once
/// the outbox is half full, so frames that must arrive keep their room.
pub const OUTBOX_MAX: usize = 8 << 20;
struct Slot { tx: tokio::sync::mpsc::UnboundedSender<(Out, usize)>, pending: Arc<std::sync::atomic::AtomicUsize> }
/// What a connection loop reads: the frames pushed to it. Reading one gives its bytes back to the budget.
pub struct Outbox { rx: tokio::sync::mpsc::UnboundedReceiver<(Out, usize)>, pending: Arc<std::sync::atomic::AtomicUsize> }
impl Outbox {
    pub async fn recv(&mut self) -> Option<Out> { let (o, n) = self.rx.recv().await?; self.pending.fetch_sub(n, Relaxed); Some(o) }
    /// Without waiting (tests, drains): Err(Empty) when nothing is queued, Err(Disconnected) when the client was dropped and the queue is empty.
    pub fn try_recv(&mut self) -> Result<Out, tokio::sync::mpsc::error::TryRecvError> { let (o, n) = self.rx.try_recv()?; self.pending.fetch_sub(n, Relaxed); Ok(o) }
}
/// SignalRevision.affects: only activity lines and assistant/system messages leave the signal inputs alone; every other event,
/// including one this hub does not know, counts.
/// Setting.wire_blank: what clients get blank on the wire.
pub fn wire_blank(key: &str) -> bool { key == crate::push::BOOK || key.starts_with("launch.input.") || key.starts_with("fallback.input.") || key.starts_with("ride.") }

pub fn signal_affects(e: &Value) -> bool {
    match e["$"].as_str() { Some("ActivityLogged") => false, Some("MessagePosted") => !matches!(e["role"].as_str(), Some("assistant") | Some("system")), _ => true }
}

/// A cheap size of a frame (its strings, numbers and structure), without encoding it.
pub fn frame_bytes(v: &Value) -> usize {
    match v { Value::Null | Value::Bool(_) => 4, Value::Number(_) => 8, Value::String(s) => s.len() + 2,
        Value::Array(a) => 2 + a.iter().map(|x| frame_bytes(x) + 1).sum::<usize>(), Value::Object(o) => 2 + o.iter().map(|(k, x)| k.len() + 3 + frame_bytes(x)).sum::<usize>() }
}

/// `raw`: lines brought in whole from another log (the 0.14 import, `import_lines`): written byte for byte, folded and announced, never seen by a transform; observers get them as `imported` (the feed only).
struct Commit { events: Vec<Value>, raw: Vec<String>, done: tokio::sync::oneshot::Sender<Result<u64>> }
/// The last imported batch's time in the writer: its append and fsync (high 32 bits, ms) and its fold into the model (low). For the import's own record of what a request waited behind.
pub static RAW_TIMES: AtomicU64 = AtomicU64::new(0);

/// One WebSocket connection's identity and its single open view.
/// Client numbers are unique in the process, not per hub: what is keyed by the number alone (the account grant, session::forget, a detach) must never reach
/// another hub's client. One hub runs in a real process; the tests run many at once, and each counting from 1 let one test's disconnect revoke another's
/// account grant. Tests start above the numbers they attach by hand (`hub.attach(2)`).
static NEXT_CLIENT: AtomicU64 = AtomicU64::new(if cfg!(test) { 1 << 20 } else { 1 });
/// One sent view body kept for keyed delta diffing (`session/mod.rs`).
/// When `snap` is `Some`, the 14 sidebar keys in `body["shown"]` (except `"bots"` when `snap_bots_in_body` is true)
/// are `Value::Null` placeholders whose actual immutable values live in `snap` without per-request deep clones.
pub struct SentBody {
    pub token: String,
    pub picture: Picture,
}

pub enum Picture {
    Current(Box<SentPicture>),
    // Small, fully accounted private shell. Shared fields are already packed.
    Shell(Box<SentPicture>, usize),
    Previous(Box<crate::session::Archive>),
}

pub struct SentPicture {
    pub body: Value,
    pub snap: Option<Arc<crate::present::screen::SnapFields>>,
    pub snap_bots_in_body: bool,
    pub inv_id: u64,
    pub picker_agents: Option<(u64, Arc<Value>)>,
    pub thread_entries: Option<crate::presenter::DeferredEntries>,
    pub viewer_mech: Option<crate::presenter::DeferredViewerMech>,
    pub project_page: Option<(u64, Arc<Value>)>,
    pub window: Option<Arc<Value>>,
}

pub struct Conn { pub local_view_socket: bool, pub sent: Vec<SentBody>, pub client: u64, pub gen: String, pub view_id: String, pub target: Value, pub cbor: bool, pub lastrev: u64 }

pub fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }
pub fn limits() -> Value { json!({"replyBytes":262144,"entries":32,"recent":24,"searchResults":25,"searchCandidates":128,"chunkBytes":65536}) }
pub fn capabilities() -> Value { json!({"version":1,"views":{"version":1,"websocketQuery":"view=1","renderers":["mobile"],"compatibility":"explicit-only"},"data":{"proto":"data/1","features":crate::data::FEATURES}}) }
pub fn error(id: &Value, code: &str) -> Value { json!({"t":"reply","id":id,"ok":false,"error":{"code":code,"retryable":false,"compatibilityRequired":false}}) }


impl Hub {
    pub async fn start(cfg: Cfg, presenter: Arc<dyn Presenter>) -> Result<Arc<Hub>> {
        let store = Store::open(&cfg.home.join("events.jsonl"))?;
        crate::startup::mark("store indexed");
        { let s = store.clone(); crate::ckpt::preload("agents", &store, move || crate::agents::world::World::load(&s)); }
        let bots = (!crate::guard::skipped("bots") && !crate::guard::skipped("agents")).then(|| crate::bots::rpc::preload(&store));
        crate::statehost::preload(&store);
        let auth = Auth::load(&cfg.home);
        let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs().to_string();
        let (ctx, crx) = tokio::sync::mpsc::unbounded_channel::<Commit>();
        let (tx, _) = broadcast::channel(64);
        let (ftx, _) = broadcast::channel(1024);
        let model = match bots { Some(feed) => Model::open_with(&store, feed)?, None => Model::open(&store)? };
        crate::startup::mark("model built");
        // Pre-warm git-origin and KiCad hardware-folder caches off-thread as soon as `model.projects`
        // is loaded — well before `statehost` finishes booting and before the first `rpc.view.open` /
        // `rpc.view.update` enters `present.recent`, eliminating the cold ~155 ms first-view stall.
        let warm_roots: Vec<String> = model.projects.values()
            .filter(|p| !p.removed && !p.root.is_empty())
            .map(|p| p.root.clone())
            .collect();
        if !warm_roots.is_empty() {
            crate::mirror::warm_project_roots_async(warm_roots.clone());
            crate::present::sections::warm_hardware_cache_async(warm_roots);
        }
        let hub = Arc::new(Hub { cfg, auth, epoch, presenter, ask_index: Default::default(), store: store.clone(), commits: ctx, model: RwLock::new(model), gen: AtomicU64::new(1), changed: tx, frames: ftx, native_key: { let mut b = [0u8; 16]; let _ = crate::plat::fs::random(&mut b); hex::encode(b) },
            quiet: Default::default(), rpc: Default::default(), mirrors: Default::default(), http: Default::default(), observers: Default::default(), transforms: Default::default(), far: Default::default(), far_router: Default::default(), far_mcp: Default::default(), mirror_feed: Default::default(), mirror_gate: Default::default(), rebuild_run: Default::default(), rebuild_again: Default::default(), pairing: Default::default(), auth_route: Default::default(), outbox_max: std::sync::atomic::AtomicUsize::new(OUTBOX_MAX), signal_seq: AtomicU64::new(store.len() as u64), id_alloc: AtomicU64::new(0), view_bump: AtomicU64::new(0), need_resync: Default::default(), tailnet: Default::default(), extra_info: Default::default(), info_gen: AtomicU64::new(0), enrich_info_gen: AtomicU64::new(0), info_cache: Default::default(), enrich_info_cache: Default::default(), setting_cache: Default::default(), returns_memo: Default::default(), live: Default::default(), incoming: Default::default(), window_bin: Default::default(), accounts: Default::default(), voice_service: Default::default(), desks: crate::settings::alerts::Desks::new(), home_move: Default::default(), me: Default::default(), outboxes: Default::default() });
        let _ = hub.me.set(Arc::downgrade(&hub));
        // housekeeping that cannot be written (a full disk) must not stop a hub that can still serve what it has
        if let Err(e) = hub.bootstrap() { crate::guard::degraded("log writes", &format!("{e:#}")); }
        hub.signal_seq.store(hub.store.len() as u64, Relaxed); // start-up housekeeping counts: a restart is a new signal
        crate::startup::mark("bootstrapped");
        hub.fold_log().await?;
        crate::startup::mark("presenter folded");
        tokio::spawn(Hub::writer(hub.clone(), crx));
        // the presenter's process died (kill -9, a crash): restart it and fold the log into it again from the writer task
        if !hub.presenter.absent() {
            let weak = Arc::downgrade(&hub);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    let Some(hub) = weak.upgrade() else { break };
                    if hub.presenter.is_down() {
                        if let Some(why) = hub.presenter.why_down() { eprintln!("{why}; restarting it") }
                        match hub.rebuild_presenter().await { Rebuilt::Ran(true) => eprintln!("presenter restarted; folded the log and the mirrors again"), Rebuilt::Ran(false) => tokio::time::sleep(std::time::Duration::from_secs(2)).await, Rebuilt::Merged => {} }
                    }
                }
            });
        }
        Ok(hub)
    }

    /// hub's start-up housekeeping events, written once when the log lacks them (a hub that already ran
    /// here has them): the machine's id, the time zone and its rule, empty account and allowance state.
    /// Also heals any non-UTC `tz.rule.<name>` stuck on the bad `"UTC0"` fallback once a real rule resolves.
    fn bootstrap(&self) -> Result<()> {
        let have = |k: &str| self.model.try_read().map_or(true, |m| m.setting_seq(k).is_some());
        let at = now_ms() / 1000;
        let zone = crate::settings::zone::machine_zone();
        let mut evs: Vec<Value> = vec![];
        let mut set = |k: &str, v: String| evs.push(json!({"$":"SettingSet","key":k,"value":v,"at":at}));
        if !have("machine.id") { let mut b = [0u8; 24]; let _ = crate::plat::fs::random(&mut b); set("machine.id", format!("m{}", hex::encode(b))) }
        if !have("accounts.inventory") { set("accounts.inventory", "{\"version\":1,\"revision\":0,\"profiles\":[],\"error\":\"\"}".into()) }
        if !have("allowance.codex") { set("allowance.codex", format!("{{\"provider\":\"codex\",\"at\":0,\"attempted_at\":{at},\"state\":\"error\",\"auth\":\"unknown\",\"windows\":[],\"source\":\"codex-app-server\",\"phase\":\"complete\"}}")) }
        let wrote_machine_rule = if !have("tz.machine") {
            let rk = format!("tz.rule.{}", zone.0);
            set("tz.machine", zone.0.clone());
            set(&rk, zone.1.clone());
            set("tz.checked", at.to_string());
            Some(rk)
        } else { None };
        let stale_rules: Vec<(String, String)> = {
            let m = self.model.try_read().map_err(|_| anyhow::anyhow!("model busy at start"))?;
            let mut out: Vec<(String, String)> = m.settings_with_prefix("tz.rule.").filter_map(|(k, seq)| {
                if wrote_machine_rule.as_deref() == Some(k.as_str()) { return None }
                let name = k.strip_prefix("tz.rule.")?.to_string();
                if crate::settings::zone::utc(&name) { return None }
                let line = seq.checked_sub(1).and_then(|i| self.store.get(i as usize).ok())?;
                let val = serde_json::from_str::<Value>(&line).ok()?.get("value")?.as_str()?.to_string();
                (val == "UTC0").then_some((k, name))
            }).collect();
            for zkey in ["tz.machine", "person.tz", "person.tz.device"] {
                let Some(seq) = m.setting_seq(zkey) else { continue };
                let Some(name) = seq.checked_sub(1).and_then(|i| self.store.get(i as usize).ok())
                    .and_then(|l| serde_json::from_str::<Value>(&l).ok())
                    .and_then(|v| v["value"].as_str().map(str::to_string))
                    .filter(|n| !n.is_empty() && !crate::settings::zone::utc(n)) else { continue };
                let rk = format!("tz.rule.{name}");
                if wrote_machine_rule.as_deref() == Some(rk.as_str()) { continue }
                if m.setting_seq(&rk).is_none() && !out.iter().any(|(k, _)| k == &rk) { out.push((rk, name)); }
            }
            out
        };
        for (key, name) in stale_rules {
            let fresh = if name == zone.0 && !zone.1.is_empty() && zone.1 != "UTC0" {
                zone.1.clone()
            } else {
                crate::settings::zone::rule(&name)
            };
            if !fresh.is_empty() && fresh != "UTC0" { set(&key, fresh); }
        }
        // projects whose root folder is gone: " <id> <id> "
        let missing = { let m = self.model.try_read().map_err(|_| anyhow::anyhow!("model busy at start"))?;
            let mut ids: Vec<&String> = m.projects.iter().filter(|(_, p)| !p.removed && !p.root.is_empty() && !std::path::Path::new(&p.root).exists()).map(|(i, _)| i).collect(); ids.sort();
            if ids.is_empty() { String::new() } else { format!(" {} ", ids.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")) } };
        let current = match self.model.try_read() { Ok(m) => m.setting_seq("projects.missing").and_then(|s| s.checked_sub(1)).and_then(|i| self.store.get(i as usize).ok()).and_then(|l| serde_json::from_str::<Value>(&l).ok()).and_then(|v| v["value"].as_str().map(str::to_string)).unwrap_or_default(), Err(_) => missing.clone() };
        if missing != current { evs.push(json!({"$":"SettingSet","key":"projects.missing","value":missing,"at":at})); }
        if evs.is_empty() { return Ok(()) }
        let lines: Vec<String> = evs.iter().map(|e| e.to_string()).collect();
        let first = self.store.append_many(&lines.iter().map(String::as_str).collect::<Vec<_>>())?;
        let mut m = self.model.try_write().map_err(|_| anyhow::anyhow!("model busy at start"))?;
        for (i, l) in lines.iter().enumerate() { m.apply_line((first + i + 1) as u32, l); }
        m.settle(&self.store);
        Ok(())
    }

    /// Whether Tailscale is enabled on this hub (set by `net::start::start_full`; false by default, under `--no-tailscale`, or on `BACKPLANE_COPY=1`).
    pub fn tailnet(&self) -> bool { self.tailnet.load(Relaxed) }
    pub fn set_tailnet(&self, on: bool) { self.tailnet.store(on, Relaxed); }

    /// Keys of `extra_info` read by `enrich_shown` (`home`, `presence`, `machinespage`, `signin_there`).
    const ENRICH_INFO_KEYS: [&'static str; 9] = [
        "alwayson",
        "enterprise",
        "signin.summary",
        "signin.there",
        "home.move",
        "home.preflight",
        "home.reclaim",
        "home.reclaim.confirm",
        "fleet.update",
    ];

    /// Monotonic generation bumped only when `extra_info` keys read by `enrich_shown`
    /// (`home`, `presence`, `machinespage`, `signin_there`) change.
    #[inline]
    pub fn enrich_info_gen(&self) -> u64 { self.enrich_info_gen.load(Relaxed) }

    /// Lightweight `Arc<Value>` containing only `ENRICH_INFO_KEYS`, invalidated solely by `enrich_info_gen`.
    /// Avoids rebuilding the full 256-key `info()` + `models` snapshot when unrelated `set_info` keys churn.
    pub fn enrich_info_arc(&self) -> Arc<Value> {
        let egen = self.enrich_info_gen.load(Relaxed);
        if let Some((g, ref v)) = *lock_or_recover(&self.enrich_info_cache) {
            if g == egen { return v.clone() }
        }
        let mut o = serde_json::Map::with_capacity(Self::ENRICH_INFO_KEYS.len());
        {
            let m = lock_or_recover(&self.extra_info);
            for k in Self::ENRICH_INFO_KEYS {
                if let Some(v) = m.get(k) {
                    o.insert(k.to_string(), Value::String(v.clone()));
                }
            }
        }
        let built = Arc::new(Value::Object(o));
        *lock_or_recover(&self.enrich_info_cache) = Some((egen, built.clone()));
        built
    }

    /// The hub's info map as a joining client gets it (the Settings pages read it).
    pub fn info_now(&self) -> Value { (*self.info_arc()).clone() }
    /// Cached `Arc<Value>` of `info()` — invalidated whenever `models` or `extra_info` changes.
    pub fn info_arc(&self) -> Arc<Value> {
        let mgen = crate::settings::models::generation();
        let igen = self.info_gen.load(Relaxed);
        if let Some((mg, ig, ref v)) = *lock_or_recover(&self.info_cache) {
            if mg == mgen && ig == igen { return v.clone() }
        }
        let built = Arc::new(self.info());
        *lock_or_recover(&self.info_cache) = Some((mgen, igen, built.clone()));
        built
    }
    fn info(&self) -> Value {
        let c = &self.cfg;
        let Value::Object(mut o) = json!({"cad.install":"","accounts.live":"{\"version\":1,\"revision\":0,\"default_allowance\":null,\"error\":\"\",\"profiles\":[],\"attempts\":[]}",
            "telemetry.channel":"release","telemetry.id":"","telemetry.live":"","os":c.os,"arch":c.arch,"home":c.home.to_string_lossy(),
            "listen":c.listen,"models":crate::settings::models::info(),"models.all":crate::settings::models::all(),"machines":"","bots.remote":"[]","tailnet":"off","update":"package","tailscale":"off",
            "freecad":"","kicad.cli":"","kicad.fork":"","kicad.commit":"","kicad.status":"checking","kicad.source":"path","kicad.version":"",
            "kicad.api":"0","kicad.caps":"","kicad.why":"","kicad.min":"10.99.0-bp.4","kicad.can_install":"","kicad.ipc.servers":"",
            "browser.engine.live":"","browser.engine.err":""}) else { return Value::Null };
        crate::wire::side_by_side_info(&mut o);
        for (k, v) in lock_or_recover(&self.extra_info).iter() { o.insert(k.clone(), json!(v)); }
        Value::Object(o)
    }

    /// Hub info a module publishes (a terminal's state, a browser engine's...): joining clients get it through `info()`, every
    /// client now connected gets {"t":"info","info":{key:value}}; an empty value removes the key (the frame carries ""). The map is
    /// bounded (256 keys, key 128 bytes, value 64 KiB): a key past the bound is refused (false), one that exists can still change.
    pub async fn set_info(&self, key: &str, value: &str) -> bool {
        if key.is_empty() || key.len() > 128 || value.len() > 64 * 1024 { return false }
        {
            let mut m = lock_or_recover(&self.extra_info);
            if value.is_empty() { if m.remove(key).is_none() { return true } }
            else {
                if m.get(key).map(String::as_str) == Some(value) { return true }
                if !m.contains_key(key) && m.len() >= 256 { return false }
                m.insert(key.to_string(), value.to_string());
            }
            self.info_gen.fetch_add(1, Relaxed);
            if Self::ENRICH_INFO_KEYS.contains(&key) {
                self.enrich_info_gen.fetch_add(1, Relaxed);
            }
        }
        let frame = json!({"t":"info","info":{key:value}});
        self.push_all(&frame);
        if !self.presenter.absent() {
            let _ = self.presenter.fold(&json!({"t":"info","info":{key:value},"now":now_ms()})).await;
        }
        if key == "mcp" {
            self.view_bump.fetch_add(1, Relaxed);
            let _ = self.changed.send(self.store.len() as u64);
        }
        true
    }

    /// The signal revision: the log position of the last batch that held something besides
    /// activity lines and assistant/system messages. The native sidebar keeps a saved page only while it is unchanged.
    /// A fresh number for ids built from the log position (`p<at>-<n>`, `t<at>-<n+1>`, `g<at>-<n+3>`): the log length, or past a number
    /// already handed out, so concurrent requests never share one (the log length alone is read before the commit lands). Reserves `width`.
    pub fn alloc_n(&self, width: u64) -> u64 {
        loop {
            let cur = self.id_alloc.load(Relaxed); let base = cur.max(self.store.len() as u64);
            if self.id_alloc.compare_exchange(cur, base + width, Relaxed, Relaxed).is_ok() { return base }
        }
    }
    pub fn signal_seq(&self) -> u64 { self.signal_seq.load(Relaxed) }

    /// The whole log, as the frames a client's join receives, into the presenter.
    async fn fold_log(&self) -> Result<()> {
        if !self.presenter.wants_log() { return Ok(()) }
        let total = self.store.len().min(std::env::var("BACKPLANE_FOLD_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX)); // dev: fold only the first N events
        let chunk = |a: usize| async move { self.store.range(a, a + 200).map(|ls| ls.iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect::<Vec<Value>>()) };
        let first: Vec<Value> = chunk(0).await?;
        // version "": the JS hub's mobile pictures carry no hub version (compare.mjs, shown.version)
        self.presenter.fold(&json!({"t":"log","since":0,"origin":crate::wire::origin(self),"version":"","info":self.info(),"items":first,"now":now_ms()})).await?;
        let mut at = 200;
        while at < total { let c = chunk(at).await?; self.presenter.fold(&json!({"t":"changes","items":c,"now":now_ms()})).await?; at += 200; }
        self.presenter.fold(&json!({"t":"live","items":[],"now":now_ms()})).await?;
        self.presenter.fold(&json!({"t":"info","info":{"pair":"","pair.qr":""},"now":now_ms()})).await?;
        Ok(())
    }

    /// Commit one event: durable, then folded, then announced. Callers acknowledge after this returns.
    pub async fn commit(&self, event: &Value) -> Result<u64> { self.commit_many(std::slice::from_ref(event)).await }

    /// Events of one request. Requests queue to one writer task that group-commits everything waiting: one
    /// write and one fsync for the batch, the model and the presenter in log order, then every caller is told.
    /// Fold the whole log into the presenter again, in the writer task (so no commit interleaves with it): the next batch, even an empty one,
    /// is replaced by `fold_log`. Views answer PRESENTER_UNAVAILABLE meanwhile.
    pub async fn resync_presenter(&self) { let _g = self.mirror_gate.lock().await; self.resync_held().await }
    /// (the caller holds the mirror gate)
    async fn resync_held(&self) {
        if self.mirror_feed.get().is_some() { self.mirrors.clear(); } // (given again by the feed below)
        self.need_resync.store(true, Relaxed);
        let (done, rx) = tokio::sync::oneshot::channel();
        if self.commits.send(Commit { events: vec![], raw: vec![], done }).is_ok() { let _ = rx.await; }
        // the mirrors live only in the presenter (net lane): give them back
        if let Some(f) = self.mirror_feed.get().cloned() { f.replay(&self.arc()).await }
    }
    /// Installs what re-feeds the mirrors after the presenter lost them (net lane).
    pub fn set_mirror_feed(&self, f: Arc<dyn crate::api::MirrorFeed>) { let _ = self.mirror_feed.set(f); }
    /// One mirror fold, store-and-fold or snapshot-and-fold, at a time: the net lane holds this gate around "store a batch, fold it" and the
    /// replay holds it around "snapshot a mirror, fold it", so a fold can neither overtake nor repeat what a replay gives (and a presenter
    /// rebuild cannot start between a batch's storing and its folding).
    pub async fn mirror_gate(&self) -> tokio::sync::MutexGuard<'_, ()> { self.mirror_gate.lock().await }
    /// A mirror's history was replaced, or the presenter died: the presenter is restarted, the log folded again, and the registered
    /// `MirrorFeed` gives it every mirror. One rebuild at a time: a request that arrives while one runs makes a following pass (what it
    /// changed may be missing from the running one's snapshot) and returns `Merged` at once. `Ran(false)`: the presenter would not restart (said).
    pub async fn rebuild_presenter(&self) -> Rebuilt {
        self.rebuild_again.store(true, Relaxed);
        let mut ran = None;
        loop {
            let Ok(run) = self.rebuild_run.try_lock() else { return ran.map_or(Rebuilt::Merged, Rebuilt::Ran) };
            let mut ok = ran.unwrap_or(true);
            while self.rebuild_again.swap(false, Relaxed) {
                let _g = self.mirror_gate.lock().await;
                match self.presenter.restart().await {
                    Ok(()) => self.resync_held().await,
                    Err(e) => { eprintln!("presenter restart failed: {e:#}"); ok = false; break }
                }
            }
            ran = Some(ok);
            drop(run);
            // A request that came after the last `swap` but before `run` was released found the lock held, left the flag set and returned:
            // nobody would act on it. Look again once the lock is free (the staging: far_many_rebuild_requests_leave_none_unserved).
            if !self.rebuild_again.load(Relaxed) { return Rebuilt::Ran(ok) }
        }
    }
    /// `rebuild_presenter` as a bool: false only when the presenter would not restart (a merged request counts as served).
    pub async fn forget_mirror(&self) -> bool { !matches!(self.rebuild_presenter().await, Rebuilt::Ran(false)) }
    #[cfg(test)]
    pub fn rebuild_pending(&self) -> bool { self.rebuild_again.load(Relaxed) }
    /// Lightweight liveness ping through the `Hub::writer` task loop and `Store` read lock (no disk write or fsync).
    pub async fn ping_writer(&self) -> Result<u64> {
        let (done, rx) = tokio::sync::oneshot::channel();
        self.commits.send(Commit { events: vec![], raw: vec![], done }).map_err(|_| anyhow::anyhow!("hub is stopping"))?;
        rx.await?
    }
    pub async fn commit_many(&self, events: &[Value]) -> Result<u64> {
        prof!("commit.wait");
        let (done, rx) = tokio::sync::oneshot::channel();
        // settings lane: a stored secret never reaches the log, the model, the presenter or a client (Hub.step.go, Secret.changes)
        let mut events = events.to_vec(); crate::settings::mask::events(&mut events);
        self.commits.send(Commit { events, raw: vec![], done }).map_err(|_| anyhow::anyhow!("hub is stopping"))?;
        rx.await?
    }
    /// History brought in from another log (the 0.14 import): each line as it was, durable, then folded into the model and the presenter and
    /// announced to the log's followers, in the writer's order. No transform sees them and observers only as `Observer::imported`: they are past
    /// events, not news (no push, no alert, no policy reaction), but the feed indexes them, so the owner's other machines mirror them like any line. The caller refolds the policies around the import (`state::host::refold_*`).
    /// Every line must be one whole JSON event without a newline.
    pub async fn import_lines(&self, lines: Vec<String>) -> Result<u64> {
        if lines.iter().any(|l| l.contains('\n')) { anyhow::bail!("an imported line holds a newline") }
        let (done, rx) = tokio::sync::oneshot::channel();
        self.commits.send(Commit { events: vec![], raw: lines, done }).map_err(|_| anyhow::anyhow!("hub is stopping"))?;
        rx.await?
    }
    async fn write_raw(hub: &Arc<Hub>, c: Commit) {
        let (lines, done) = (c.raw, c.done);
        let store = hub.store.clone();
        let t0 = std::time::Instant::now();
        let wrote = tokio::task::spawn_blocking(move || {
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            let res = store.append_many(&refs);
            (lines, res)
        }).await;
        let t_sync = t0.elapsed().as_millis() as u64;
        match wrote {
            Ok((lines, Ok(first_idx))) => {
                { let mut m = prof_lock!("model.write", hub.model.write().await); for (i, l) in lines.iter().enumerate() { m.apply_line((first_idx + i + 1) as u32, l); } m.settle(&hub.store); }
                RAW_TIMES.store((t_sync << 32) | (t0.elapsed().as_millis() as u64).saturating_sub(t_sync).min(u32::MAX as u64), Relaxed);
                // (parsed only for a presenter that keeps the log: the hub's own takes none, and a client's write waits while this runs)
                if hub.need_resync.swap(false, Relaxed) { if let Err(e) = hub.fold_log().await { eprintln!("presenter resync failed: {e:#}"); hub.need_resync.store(true, Relaxed); } }
                else if hub.presenter.wants_log() { let all: Vec<Value> = lines.iter().filter_map(|l| serde_json::from_str::<Value>(&crate::store::clean(l)).ok()).collect(); for ch in all.chunks(200) { let _ = hub.presenter.fold(&json!({"t":"changes","items":ch,"now":now_ms()})).await; } }
                { let all: Vec<Value> = lines.iter().map(|l| serde_json::from_str::<Value>(&crate::store::clean(l)).unwrap_or(Value::Null)).collect();
                  let obs: Vec<Arc<dyn Observer>> = read_or_recover(&hub.observers).clone(); for o in obs { let first = (first_idx + 1) as u32; let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| o.imported(&hub, &all, first))); } }
                let n = hub.store.len() as u64; hub.signal_seq.store(n, Relaxed); let _ = hub.changed.send(n);
                let _ = done.send(Ok((first_idx + lines.len()) as u64));
            }
            Ok((_, Err(e))) => { let _ = done.send(Err(anyhow::anyhow!("{e:#}"))); }
            Err(e) => { let _ = done.send(Err(anyhow::anyhow!("{e}"))); }
        }
    }

    async fn writer(hub: Arc<Hub>, mut rx: tokio::sync::mpsc::UnboundedReceiver<Commit>) {
        let mut held: Option<Commit> = None;
        loop {
            let first = match held.take() { Some(c) => c, None => match rx.recv().await { Some(c) => c, None => break } };
            // an import's lines go alone, in their place in the queue
            if !first.raw.is_empty() { Hub::write_raw(&hub, first).await; continue }
            let mut batch = vec![first];
            while let Ok(c) = rx.try_recv() { if !c.raw.is_empty() { held = Some(c); break } batch.push(c); }
            // Pure liveness ping (`ping_writer`): zero events, no resync pending -> answer immediately without disk I/O or fsync.
            if batch.iter().all(|c| c.events.is_empty() && c.raw.is_empty()) && !hub.need_resync.load(Relaxed) {
                let n = hub.store.len() as u64;
                for c in batch { let _ = c.done.send(Ok(n)); }
                continue
            }
            prof!("commit.batch"); prof_only! { bp_prof::gauge("commit.queue", batch.len() as f64); bp_prof::count("commit.events", batch.iter().map(|c| c.events.len() as u64).sum()); }
            // the policies get the batch before it is written: their events join the same write and fsync (Shelve.auto.fix)
            let transforms: Vec<Arc<dyn Transform>> = read_or_recover(&hub.transforms).clone();
            let base = hub.store.len() as u64 + 1; // the 1-based line of the batch's first event (only this task appends)
            if !transforms.is_empty() {
                prof!("commit.transforms");
                if batch.len() == 1 {
                    let evs = &mut batch[0].events;
                    if !evs.is_empty() {
                        for t in &transforms {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.before_commit_batch(base, std::slice::from_mut(evs))));
                        }
                    }
                } else {
                    let mut commits: Vec<Vec<Value>> = batch.iter_mut().map(|c| std::mem::take(&mut c.events)).collect();
                    for t in &transforms {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.before_commit_batch(base, &mut commits)));
                    }
                    for (c, evs) in batch.iter_mut().zip(commits) {
                        c.events = evs;
                    }
                }
            }
            // `_end` is a policy-side end marker (agents lane): it never reaches the log or a client, whether a transform ran, panicked or none is registered
            // shift_remove keeps the field order of the log line
            for c in batch.iter_mut() { for e in c.events.iter_mut() { if let Some(o) = e.as_object_mut() { o.shift_remove("_end"); } } }
            let total_events: usize = batch.iter().map(|c| c.events.len()).sum();
            let mut lines: Vec<String> = Vec::with_capacity(total_events);
            for c in &batch {
                for e in &c.events {
                    lines.push(serde_json::to_string(e).unwrap_or_default());
                }
            }
            let store = hub.store.clone();
            let wrote = tokio::task::spawn_blocking(move || {
                prof!("io.append");
                let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
                let res = store.append_many(&refs);
                (lines, res)
            }).await;
            match wrote {
                Ok((lines, Ok(first_idx))) => {
                    { let mut m = prof_lock!("model.write", hub.model.write().await); prof!("commit.model_apply"); for (i, l) in lines.iter().enumerate() { m.apply_line((first_idx + i + 1) as u32, l); } m.settle(&hub.store); }
                    let mut all: Vec<Value> = Vec::with_capacity(total_events);
                    let mut waiters: Vec<(usize, tokio::sync::oneshot::Sender<Result<u64>>)> = Vec::with_capacity(batch.len());
                    for c in batch {
                        waiters.push((c.events.len(), c.done));
                        all.extend(c.events);
                    }
                    hub.quiet.committed(&all);
                    { prof!("commit.observers"); let obs: Vec<Arc<dyn Observer>> = read_or_recover(&hub.observers).clone(); for o in obs { let first = (first_idx + 1) as u32; let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| o.committed(&hub, &all, first))); } }
                    let affects_signal = all.iter().any(signal_affects);
                    // after a presenter restart the whole log (this batch included) is folded instead of the batch
                    if hub.need_resync.swap(false, Relaxed) { if let Err(e) = hub.fold_log().await { eprintln!("presenter resync failed: {e:#}"); hub.need_resync.store(true, Relaxed); } }
                    else if !hub.presenter.absent() {
                        prof!("commit.presenter_fold");
                        let mut frame = Map::with_capacity(3);
                        frame.insert("t".into(), Value::String("changes".into()));
                        frame.insert("items".into(), Value::Array(all));
                        frame.insert("now".into(), Value::from(now_ms()));
                        let _ = hub.presenter.fold(&Value::Object(frame)).await;
                    }
                    let n = hub.store.len() as u64; if affects_signal { hub.signal_seq.store(n, Relaxed); } let _ = hub.changed.send(n);
                    let mut upto = first_idx;
                    for (count, done) in waiters { upto += count; let _ = done.send(Ok(upto as u64)); }
                }
                Ok((_, Err(e))) => { for t in &transforms { let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.commit_failed(base))); } let m = format!("{e:#}"); for c in batch { let _ = c.done.send(Err(anyhow::anyhow!(m.clone()))); } }
                Err(e) => { for t in &transforms { let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.commit_failed(base))); } let m = format!("{e}"); for c in batch { let _ = c.done.send(Err(anyhow::anyhow!(m.clone()))); } }
            }
        }
    }

    // ---- the published interface (see api.rs, docs/HUB-API.md) ----
    /// Later registrations win over earlier ones for the same method.
    pub fn register_rpc(&self, h: Arc<dyn RpcHandler>) { let mut m = write_or_recover(&self.rpc); for method in h.methods() { m.insert(*method, h.clone()); } }
    /// Runs before every batch is written (api.rs `Transform`), after the secret mask, in registration order. Once this returns, no batch
    /// is written without passing it: read `store.len()` AFTER registering to know where your replay ends.
    pub fn register_transform(&self, t: Arc<dyn Transform>) { write_or_recover(&self.transforms).push(t) }
    /// Sees every committed batch (api.rs `Observer`).
    pub fn register_observer(&self, o: Arc<dyn Observer>) { write_or_recover(&self.observers).push(o) }
    /// Runs `t` every `every_s` seconds from now; what it returns is committed (api.rs `Ticker`). Call inside the runtime.
    pub fn register_ticker(&self, t: Arc<dyn Ticker>) {
        let hub = self.arc();
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(std::time::Duration::from_secs(t.every_s().max(1)));
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            iv.tick().await;
            loop {
                iv.tick().await;
                // a panicking tick must not end the job: it is skipped, the next one runs
                let evs = futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(t.tick(&hub, now_ms() / 1000))).await.unwrap_or_default();
                if !evs.is_empty() { let _ = hub.commit_many(&evs).await; }
            }
        });
    }
    /// Installs the mirrored threads' page source (net lane). Pages of a `<link>~<id>` thread come from it.
    pub fn set_far_router(&self, r: Arc<dyn crate::api::FarRouter>) { let _ = self.far_router.set(r); }
    pub fn set_far_mcp(&self, m: Arc<dyn crate::api::FarMcp>) { let _ = self.far_mcp.set(m); }
    pub fn far_mcp(&self) -> Option<Arc<dyn crate::api::FarMcp>> { self.far_mcp.get().cloned() }
    /// A tool call for the thread `from` on the machine `link` (net lane): its answer, or why it could not be asked.
    pub async fn far_call(&self, link: &str, from: &str, tool: &str, args: &Value) -> Result<(bool, Value), String> {
        let Some(r) = self.far_router.get().cloned() else { return Err("no machine is linked".into()) };
        r.mcp(&self.arc(), link, from, tool, args).await
    }
    /// The machines this hub may act on: (link id, name, address)
    /// A thing every other machine of the owner's should hear (see `FarRouter::announce`).
    pub async fn far_announce(self: &Arc<Self>, m: &str, p: &Value) { if let Some(r) = self.far_router.get().cloned() { r.announce(self, m, p).await } }
    /// A request about a thing on a linked machine, waited for (a phone's socket spawns it): the owner's reply frame, None when it is about nothing there.
    pub async fn far_ask(self: &Arc<Self>, client: u64, m: &str, p: &Value) -> Option<Value> { let r = self.far_router.get().cloned()?; r.ask(self, client, &Value::Null, m, p).await }
    /// One signed request to an owner's machine (`FarRouter::raw`): (status, body), 0 when it could not be made.
    pub async fn far_raw(self: &Arc<Self>, link: &str, m: &str, p: &Value) -> (u16, String) { match self.far_router.get().cloned() { Some(r) => r.raw(self, link, m, p).await, None => (0, String::new()) } }
    /// `far_raw` to a paired machine whatever it was last marked (FarRouter `raw_paired`: a home move's own calls)
    pub async fn far_raw_paired(self: &Arc<Self>, link: &str, m: &str, p: &Value) -> (u16, String) { match self.far_router.get().cloned() { Some(r) => r.raw_paired(self, link, m, p).await, None => (0, String::new()) } }
    pub fn far_machines(&self) -> Vec<(String, String, String)> { self.far_router.get().map(|r| r.machines()).unwrap_or_default() }
    /// Whether `client` is currently watching a remote viewer/terminal on `link`.
    pub fn far_watching(&self, client: u64, link: &str) -> bool { self.far_router.get().map_or(true, |r| r.is_watching(client, link)) }
    /// Notify the router that `/far/ws` connected/reconnected to `link`.
    pub fn far_peer_connected(self: &Arc<Self>, link: &str) { if let Some(r) = self.far_router.get() { r.on_peer_connected(self, link); } }
    /// Notify the router that `/far/ws` disconnected from `link`.
    pub fn far_peer_disconnected(self: &Arc<Self>, link: &str) { if let Some(r) = self.far_router.get() { r.on_peer_disconnected(self, link); } }
    /// The display-only states of the linked machines' mirrors (the sidebar); never the policy state.
    pub fn mirrors(&self) -> &crate::mirror::Mirrors { &self.mirrors }
    pub fn set_far(&self, f: Arc<dyn FarView>) { let _ = self.far.set(f); }
    pub fn far(&self) -> Option<Arc<dyn FarView>> { self.far.get().cloned() }
    /// Mirrored events (already renamed to `<link>~<id>` ids) to the presenter's state only: never the log, never `Model`, never a client's
    /// log stream. That state lives only in the presenter: a presenter restart loses the mirrors, so the caller re-feeds them. The presenter shows them in the sidebar and thread views as it shows local ones.
    pub async fn fold_mirror(&self, link: &str, events: &[Value]) { let _g = self.mirror_gate.lock().await; self.fold_mirror_held(link, events).await }
    /// (the caller holds `mirror_gate`)
    pub async fn fold_mirror_held(&self, link: &str, events: &[Value]) {
        self.mirrors.fold(link, events);
        if !self.presenter.absent() {
            let _ = self.presenter.fold(&json!({"t":"changes","items":events,"now":now_ms()})).await;
        }
    }
    pub fn register_http(&self, h: Arc<dyn HttpHandler>) { let mut v = write_or_recover(&self.http); for r in h.routes() { v.retain(|(n, _)| n != r); v.push((r, h.clone())) } }
    /// Every registered HTTP route prefix (the public door's test walks them all).
    pub fn http_routes(&self) -> Vec<&'static str> { read_or_recover(&self.http).iter().map(|(p, _)| *p).collect() }
    pub fn rpc_for(&self, method: &str) -> Option<Arc<dyn RpcHandler>> { read_or_recover(&self.rpc).get(method).cloned() }
    pub fn http_for(&self, route: &str) -> Option<Arc<dyn HttpHandler>> { read_or_recover(&self.http).iter().filter(|(p, _)| route == *p || route.strip_prefix(*p).is_some_and(|rest| rest.starts_with('/'))).max_by_key(|(p, _)| p.len()).map(|(_, h)| h.clone()) }
    pub fn arc(&self) -> Arc<Hub> { self.me.get().and_then(|w| w.upgrade()).expect("hub is alive") }
    /// Send an unsolicited frame (a plot, a notice) to one connection; false when it has gone.
    pub fn push(&self, client: u64, frame: Value) -> bool { let n = frame_bytes(&frame); self.enqueue(client, Out::Value(frame), n, false) }
    /// A frame that may be skipped: false (and nothing queued) when the client's outbox is more than half full or it has gone. `bytes` is its size.
    pub fn push_budgeted(&self, client: u64, frame: Value, bytes: usize) -> bool { self.enqueue(client, Out::Value(frame), bytes, true) }
    /// A droppable frame to every connection that has room (terminal output...): skipped, never dropping a client. Returns how many took it.
    pub fn push_all_budgeted(&self, frame: &Value, bytes: usize) -> usize {
        let cap = self.outbox_max.load(Relaxed) / 2;
        let m = lock_or_recover(&self.outboxes);
        let mut sent = 0usize;
        for s in m.values() {
            let held = s.pending.load(Relaxed);
            if held > 0 && held + bytes > cap { continue }
            s.pending.fetch_add(bytes, Relaxed);
            if s.tx.send((Out::Value(frame.clone()), bytes)).is_ok() { sent += 1; }
        }
        sent
    }
    /// The ids of the connections with an outbox now.
    pub fn clients(&self) -> Vec<u64> { lock_or_recover(&self.outboxes).keys().copied().collect() }
    /// Bytes queued for the client and not yet read by its connection (0 when it has gone).
    pub fn outbox_pending(&self, client: u64) -> usize { lock_or_recover(&self.outboxes).get(&client).map_or(0, |s| s.pending.load(Relaxed)) }
    /// Tests: the byte bound.
    pub fn set_outbox_max(&self, n: usize) { self.outbox_max.store(n, Relaxed) }
    fn enqueue(&self, client: u64, out: Out, bytes: usize, droppable: bool) -> bool {
        let max = self.outbox_max.load(Relaxed); let cap = if droppable { max / 2 } else { max };
        let mut m = lock_or_recover(&self.outboxes);
        let Some(s) = m.get(&client) else { return false };
        // one frame larger than the cap still goes to an empty outbox (a whole model on open): memory stays at the cap plus one frame
        let held = s.pending.load(Relaxed);
        if held > 0 && held + bytes > cap {
            // a frame that must arrive cannot: the client is too slow. Drop it; it reconnects and resumes from its cursor.
            if !droppable { m.remove(&client); }
            return false
        }
        s.pending.fetch_add(bytes, Relaxed);
        s.tx.send((out, bytes)).is_ok()
    }
    /// Bytes as one binary WebSocket frame, not re-encoded (plot frames). False when the connection has gone.
    pub fn push_raw(&self, client: u64, bytes: Vec<u8>) -> bool { let n = bytes.len(); self.enqueue(client, Out::Raw(bytes), n, false) }
    /// ... to every connection.
    pub fn push_all(&self, frame: &Value) {
        let cap = self.outbox_max.load(Relaxed);
        let mut m = lock_or_recover(&self.outboxes);
        if m.is_empty() { return }
        let n = frame_bytes(frame);
        m.retain(|_, s| {
            let held = s.pending.load(Relaxed);
            if held > 0 && held + n > cap { return false }
            s.pending.fetch_add(n, Relaxed);
            let _ = s.tx.send((Out::Value(frame.clone()), n));
            true
        });
    }
    pub fn attach(&self, client: u64) -> Outbox { let (tx, rx) = tokio::sync::mpsc::unbounded_channel(); let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0)); lock_or_recover(&self.outboxes).insert(client, Slot { tx, pending: pending.clone() }); Outbox { rx, pending } }
    /// True while the connection's outbox exists (it has not gone away).
    pub fn is_attached(&self, client: u64) -> bool { lock_or_recover(&self.outboxes).contains_key(&client) }
    /// Threads currently shown on any attached, focused client within `alerts::WINDOW_S`.
    pub fn viewed_threads(&self, now: u64) -> std::collections::HashSet<String> { crate::settings::alerts::viewed(&self.desks.live(self), now) }
    pub fn detach(&self, client: u64) { crate::present::screen::trim_when_idle(); crate::settings::accounts_hub::revoke_client(client); crate::settings::signin_remote::forget(client); lock_or_recover(&self.outboxes).remove(&client); lock_or_recover(&FAR_READS).retain(|(c, _), _| *c != client); self.desks.forget(client); if let Some(p) = self.pairing.get() { p.forget(client) } crate::session::forget(client); crate::files::kicad::watch::client_gone(client); if let (Some(r), Some(h)) = (self.far_router.get(), self.me.get().and_then(|w| w.upgrade())) { r.client_gone(&h, client); } }
    /// Installs the pairing registry and the /auth routes (net lane). Call it BEFORE the listener accepts: until then, devices-v1.json read once at start
    /// decides and no /auth route exists. Afterwards the registry decides every request.
    pub fn set_pairing(&self, p: Arc<dyn Pairing>, r: Arc<dyn AuthRoute>) { self.auth.set_pairing(p.clone()); let _ = self.pairing.set(p); let _ = self.auth_route.set(r); }
    pub fn auth_route(&self) -> Option<Arc<dyn AuthRoute>> { self.auth_route.get().cloned() }
    /// A connection id for an HTTP request (the /auth routes remember it).
    pub fn fresh_client(&self) -> u64 { NEXT_CLIENT.fetch_add(1, Relaxed) }
    /// A /ws connection presenting `token` may proceed: its credential resolves and its device is not revoked.
    /// `admit` off the async threads (the registry fsyncs now and then).
    pub async fn admit_blocking(&self, client: u64, token: String) -> bool {
        match self.pairing.get().cloned() { None => true, Some(p) => tokio::task::spawn_blocking(move || !token.is_empty() && p.resolve(&token, client, "/ws") == token && p.active(client)).await.unwrap_or(false) }
    }
    pub fn admit(&self, client: u64, token: &str) -> bool {
        match self.pairing.get() { None => true, // the snapshot path decided in `serve` (Auth::allowed)
            // pairing.js resolve answers the credential that holds for this connection (the hub token for an empty one): it holds only if it is the one presented
            Some(p) => !token.is_empty() && p.resolve(token, client, "/ws") == token && p.active(client) }
    }
    /// Ends the connections a revoke named.
    pub fn close_clients(&self, ids: &[u64]) { let o = lock_or_recover(&self.outboxes); for id in ids { if let Some(t) = o.get(id) { let _ = t.tx.send((Out::Close, 0)); } } }
    /// Read access to the model: threads, projects, entry indexes, pages.
    pub async fn model(&self) -> impl std::ops::Deref<Target = Model> + Send + Sync + '_ { prof_lock!("model.read", self.model.read().await) }
    /// Lock-free hydrated page: snapshots disk handle + in-memory delta under a brief `model.read` guard,
    /// then resolves `DiskModel` preads and hydrates rows from `store` without holding the lock.
    pub async fn page(&self, thread: &str, before: u64, limit: usize) -> Result<crate::model::Page> {
        let snap = { let m = self.model().await; m.thread_ents_snap(thread, before) };
        let picks = snap.resolve().page_picks(before, limit);
        Model::hydrate_page(&self.store, picks)
    }
    /// Lock-free hydrated tail: snapshots disk handle + in-memory delta under a brief `model.read` guard,
    /// then resolves `DiskModel` preads and hydrates rows from `store` without holding the lock.
    pub async fn tail(&self, thread: &str, n: usize) -> Vec<crate::model::Row> {
        let snap = { let m = self.model().await; m.tail_ents_snap(thread, n) };
        let ents = snap.resolve();
        Model::hydrate_tail(&self.store, &ents)
    }
    /// Lock-free idempotency check for recent messages: snapshots under a brief `model.read` guard,
    /// then resolves `DiskModel` preads and checks `store` without holding the lock.
    pub async fn has_recent_message(&self, thread: &str, msg: &str) -> bool {
        if msg.is_empty() { return false; }
        let check = { let m = self.model().await; m.recent_message_ents_snap(thread, msg) };
        match check {
            None => true,
            Some(snap) => {
                let ents = snap.resolve();
                Model::hydrate_has_recent_message(&self.store, &ents, msg)
            }
        }
    }
    /// A setting's current value (None when it has none or was removed); read from the log line the model points at.
    pub async fn setting(&self, key: &str) -> Option<String> {
        let lookup = prof_lock!("model.read", self.model.read().await).setting_seq_or_disk(key);
        let seq = match lookup {
            Ok(seq) => seq?,
            Err(disk) => disk.setting_seq(key)?,
        };
        if seq == 0 { return None; }
        if let Some(cval) = lock_or_recover(&self.setting_cache).get(key, seq) {
            return Some(cval);
        }
        let v: Value = serde_json::from_str(&self.store.get(seq as usize - 1).ok()?).ok()?;
        let val = v["value"].as_str().map(str::to_string)?;
        lock_or_recover(&self.setting_cache).put(key.to_string(), seq, val.clone());
        Some(val)
    }
    /// Fast in-memory setting lookup for keys kept by the lean policy state (`lean_keeps`),
    /// falling back to `self.setting(key)` when the policy state is not booted yet or does not keep `key`.
    pub async fn setting_lean(&self, key: &str) -> Option<String> {
        if crate::state::fam::policy::lean_keeps(key) {
            if let Some(val) = crate::statehost::policy_of(self)
                .and_then(|p| p.with_state(|st| st.settings.get(key).cloned()))
            {
                return val;
            }
        }
        self.setting(key).await
    }
    /// Read settings matching any of `prefixes` or `exact` keys in a single brief in-memory `model.read()` guard;
    /// all disk checkpoint `pread`s and batched log reads (`store.get_many`) happen after the lock is released.
    /// Entries whose `(key, seq)` is already cached in `setting_cache` skip disk reads completely.
    pub async fn settings_batch(&self, prefixes: &[&str], exact: &[&str]) -> std::collections::BTreeMap<String, String> {
        let mut out = std::collections::BTreeMap::new();
        let mut rem_prefixes: Vec<&str> = Vec::new();
        let mut rem_exact: Vec<&str> = Vec::new();
        if let Some(p) = crate::statehost::policy_of(self) {
            let mut lean_prefixes: Vec<&str> = Vec::new();
            let mut lean_exact: Vec<&str> = Vec::new();
            for &pre in prefixes {
                if crate::state::fam::policy::lean_keeps_prefix_full(pre) {
                    lean_prefixes.push(pre);
                } else {
                    rem_prefixes.push(pre);
                }
            }
            for &k in exact {
                if crate::state::fam::policy::lean_keeps_full(k) {
                    lean_exact.push(k);
                } else {
                    rem_exact.push(k);
                }
            }
            if !lean_prefixes.is_empty() || !lean_exact.is_empty() {
                let served = p.with_state(|st| {
                    for pre in &lean_prefixes {
                        for (k, v) in st.settings_prefix(pre) {
                            if !v.is_empty() {
                                out.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    for &k in &lean_exact {
                        if let Some(v) = st.settings.get(k).filter(|v| !v.is_empty()) {
                            out.insert(k.to_string(), v.clone());
                        }
                    }
                });
                if served.is_none() {
                    // Policy state not ready yet: fall back to Model + Store for all keys.
                    rem_prefixes = prefixes.to_vec();
                    rem_exact = exact.to_vec();
                    out.clear();
                }
            }
        } else {
            rem_prefixes = prefixes.to_vec();
            rem_exact = exact.to_vec();
        }
        if rem_prefixes.is_empty() && rem_exact.is_empty() {
            return out;
        }
        let snap = prof_lock!("model.read", self.model.read().await).settings_snapshot(&rem_prefixes, &rem_exact);
        let seqs = snap.resolve_seqs();
        if seqs.is_empty() {
            return out;
        }
        let mut keys: Vec<String> = Vec::new();
        let mut miss_seqs: Vec<u32> = Vec::new();
        let mut idxs: Vec<usize> = Vec::new();
        {
            let mut cache = lock_or_recover(&self.setting_cache);
            for (k, seq) in seqs {
                if seq == 0 { continue; }
                if let Some(cval) = cache.get(&k, seq) {
                    out.insert(k, cval);
                    continue;
                }
                keys.push(k);
                miss_seqs.push(seq);
                idxs.push(seq as usize - 1);
            }
        }
        if idxs.is_empty() {
            return out;
        }
        let mut fetched: Vec<(String, u32, String)> = Vec::with_capacity(keys.len());
        if let Ok(lines) = self.store.get_many(&idxs) {
            for ((k, seq), line) in keys.into_iter().zip(miss_seqs).zip(lines) {
                if let Some(val) = serde_json::from_str::<Value>(&line)
                    .ok()
                    .and_then(|v| v["value"].as_str().map(str::to_string))
                {
                    out.insert(k.clone(), val.clone());
                    fetched.push((k, seq, val));
                }
            }
        } else {
            for ((k, seq), idx) in keys.into_iter().zip(miss_seqs).zip(idxs) {
                if let Some(val) = self.store.get(idx).ok()
                    .and_then(|l| serde_json::from_str::<Value>(&l).ok())
                    .and_then(|v| v["value"].as_str().map(str::to_string))
                {
                    out.insert(k.clone(), val.clone());
                    fetched.push((k, seq, val));
                }
            }
        }
        if !fetched.is_empty() {
            let mut cache = lock_or_recover(&self.setting_cache);
            for (k, seq, val) in fetched {
                cache.put(k, seq, val);
            }
        }
        out
    }
    /// Read all settings whose key starts with `prefix`, off the `model.read()` lock.
    pub async fn settings_with_prefix(&self, prefix: &str) -> std::collections::BTreeMap<String, String> {
        self.settings_batch(&[prefix], &[]).await
    }
    /// Read setting values for a pre-selected slice of `(key, 1-based seq)` pairs, serving hits
    /// from `setting_cache` with 0 disk/archive reads and batching only misses via `store.get_many`.
    /// Returns values in the same order as `items` (omitting entries that fail to parse or have `seq == 0`).
    pub fn settings_by_key_seqs(&self, items: &[(String, u32)]) -> Vec<String> {
        if items.is_empty() {
            return Vec::new();
        }
        let mut results: Vec<Option<String>> = vec![None; items.len()];
        let mut miss_slots: Vec<(usize, String, u32, usize)> = Vec::new();
        {
            let mut cache = lock_or_recover(&self.setting_cache);
            for (slot, (k, seq)) in items.iter().enumerate() {
                if *seq == 0 {
                    continue;
                }
                if let Some(cval) = cache.get(k, *seq) {
                    results[slot] = Some(cval);
                } else {
                    miss_slots.push((slot, k.clone(), *seq, *seq as usize - 1));
                }
            }
        }
        if !miss_slots.is_empty() {
            let idxs: Vec<usize> = miss_slots.iter().map(|(_, _, _, idx)| *idx).collect();
            let mut fetched: Vec<(String, u32, String)> = Vec::with_capacity(miss_slots.len());
            if let Ok(lines) = self.store.get_many(&idxs) {
                for ((slot, k, seq, _), line) in miss_slots.into_iter().zip(lines) {
                    if let Some(val) = serde_json::from_str::<Value>(&line)
                        .ok()
                        .and_then(|v| v["value"].as_str().map(str::to_string))
                    {
                        results[slot] = Some(val.clone());
                        fetched.push((k, seq, val));
                    }
                }
            } else {
                for (slot, k, seq, idx) in miss_slots {
                    if let Some(val) = self.store.get(idx).ok()
                        .and_then(|l| serde_json::from_str::<Value>(&l).ok())
                        .and_then(|v| v["value"].as_str().map(str::to_string))
                    {
                        results[slot] = Some(val.clone());
                        fetched.push((k, seq, val));
                    }
                }
            }
            if !fetched.is_empty() {
                let mut cache = lock_or_recover(&self.setting_cache);
                for (k, seq, val) in fetched {
                    cache.put(k, seq, val);
                }
            }
        }
        results.into_iter().flatten().collect()
    }
    /// A receiver that hears the log's new length after every commit.
    pub fn subscribe(&self) -> broadcast::Receiver<u64> { self.changed.subscribe() }
    /// Keep the raw log and peer protocols compatible. UI subscribers see only committed messages.
    pub async fn live_delta(&self, thread: &str, text: &str) -> Result<()> {
        let masked = crate::settings::mask::mask_cow(text); let text: &str = &masked; // settings lane: Hub.tagged (a secret split across two chunks is a known limit, settings/mask.rs)
        lock_or_recover(&self.live).entry(thread.to_string()).or_default().push_str(text);
        if self.frames.receiver_count() > 0 {
            let _ = self.frames.send(json!({"t":"delta","thread":thread,"text":text}));
        }
        Ok(())
    }
    /// The stream for `thread` ended (its MessagePosted follows or has been committed).
    pub async fn live_end(&self, thread: &str) -> Result<()> {
        lock_or_recover(&self.live).remove(thread);
        if self.frames.receiver_count() > 0 {
            let _ = self.frames.send(json!({"t":"delta_end","thread":thread}));
        }
        Ok(())
    }
    /// A person's message on its way into `thread` (id, text as the agent gets it, seconds): shown until its own row is logged.
    pub fn incoming_add(&self, thread: &str, msg: &str, text: &str, at: u64) { lock_or_recover(&self.incoming).entry(thread.to_string()).or_default().push((msg.to_string(), text.to_string(), at)); self.bump_views(); }
    pub fn incoming_done(&self, thread: &str, msg: &str) {
        let mut m = lock_or_recover(&self.incoming);
        if let Some(v) = m.get_mut(thread) { v.retain(|(i, _, _)| i != msg); if v.is_empty() { m.remove(thread); } }
        drop(m); self.bump_views();
    }
    pub fn incoming(&self, thread: &str) -> Vec<(String, String, u64)> { lock_or_recover(&self.incoming).get(thread).cloned().unwrap_or_default() }
    #[cfg(test)]
    pub fn live_text(&self, thread: &str) -> String { lock_or_recover(&self.live).get(thread).cloned().unwrap_or_default() }
    pub fn live_snapshot(&self) -> Vec<(String, String)> { lock_or_recover(&self.live).iter().map(|(a, b)| (a.clone(), b.clone())).collect() }
    /// The `live` frame a joining client gets: every streaming thread's text so far.
    pub fn live_frame(&self) -> Value {
        let mut v = self.live_snapshot(); v.sort();
        json!({"t":"live","items":v.into_iter().map(|(t, x)| json!({"thread":t,"text":x,"trunc":false,"gen":0})).collect::<Vec<_>>()})
    }
    /// A stored log line as ANY client receives it, join or live: a device's registration and drop
    /// travel as `{"$","at"}` only (the push token, platform and bundle never leave the hub: laws device_token_never_sent,
    /// device_drop_never_sent), and a turn's input and riding mail (`launch.input.`, `fallback.input.`, `ride.`) travel blank
    /// (Setting.wire_blank). The log and the presenter keep the whole line.
    pub fn wire_item(line: &str) -> Option<Value> {
        let v: Value = serde_json::from_str(line).ok()?;
        let at = v["at"].as_u64().unwrap_or(0);
        match v["$"].as_str() {
            Some(t @ ("DeviceRegistered" | "DeviceDropped" | "DevicePrefs")) => Some(json!({"$": t, "at": at})),
            Some("SettingSet") if v["key"].as_str().map_or(false, wire_blank) => Some(json!({"$":"SettingSet","key":v["key"],"value":"","at":at})),
            _ => Some(v),
        }
    }
    pub fn info_frame(&self) -> Value { let mut i = serde_json::Map::new(); i.insert("pair".into(), json!("")); i.insert("pair.qr".into(), json!("")); for (k, v) in lock_or_recover(&self.extra_info).iter() { i.insert(k.clone(), json!(v)); } json!({"t":"info","info":Value::Object(i)}) }
    /// Live module info keys (`hub.offer`, `kicad.update` and `kicad.install` (set once at hub start: a client that joins later has
    /// only this, lane K's clean-box update run), `editor.kicad.*`, `kicad.checks.*`, `kicad.coedit.*`, `browser.tabs.*`) for a joining `view=1` client, without `pair`/`pair.qr` or startup environment noise.
    pub fn view_info_frame(&self) -> Option<Value> {
        let mut i = serde_json::Map::new();
        for (k, v) in lock_or_recover(&self.extra_info).iter() {
            if !v.is_empty() && (k == "hub.offer" || k == "hub.back" || k == crate::settings::provider_notice::INFO_KEY || k == crate::enterprise::policy::INFO_KEY || k == "enterprise.status" || k == "kicad.update" || k == "kicad.install" || k == "sexcrandr.launch" || k.starts_with("editor.kicad.") || k.starts_with("editor.solidcraft.") || k == "tscircuit.install" || k == "tscircuit.runtime" || k == "blender.runtime" || k == "solidcraft.runtime" || k == "solidcraft.install" || k == "solidcraft.web" || k == "solidcraft.web.install" || k.starts_with("kicad.reload.") || k.starts_with("kicad.sel.") || k.starts_with("kicad.coedit.") || k.starts_with("kicad.progress.") || k.starts_with("kicad.checks.") || k.starts_with("browser.tabs.") || k.starts_with("drive.")) {
                i.insert(k.clone(), json!(v));
            }
        }
        (!i.is_empty()).then(|| json!({"t":"info","info":Value::Object(i)}))
    }
    pub fn log_info(&self) -> Value { self.info() }

    /// The revision a view notice carries: the log's length, plus one for each change the log does not hold (a watched folder changed on disk).
    pub async fn revision(&self) -> u64 { self.store.len() as u64 + 1 + self.view_bump.load(Relaxed) }
    /// Something a view shows changed outside the log: every connection with a view is told (`view.changed`) and asks again.
    pub fn bump_views(&self) { self.view_bump.fetch_add(1, Relaxed); let _ = self.changed.send(self.store.len() as u64); }

    pub fn connect(&self, cbor: bool) -> (Conn, Value) {
        let gen = self.gen.fetch_add(1, Relaxed).to_string();
        let g = json!({"t":"view","version":1,"renderer":"mobile","generation":gen,"epoch":self.epoch,"limits":limits()});
        (Conn { local_view_socket: false, sent: vec![], client: NEXT_CLIENT.fetch_add(1, Relaxed), gen, view_id: String::new(), target: Value::Null, cbor, lastrev: 0 }, g)
    }

    pub fn notice(&self, c: &Conn, rev: u64) -> Value {
        json!({"t":"view.changed","version":1,"generation":c.gen,"epoch":self.epoch,"viewId":c.view_id,"target":c.target,"viewRevision":rev.to_string()})
    }

    /// One inbound request -> the frames to send back, in order.
    pub async fn request(&self, c: &mut Conn, msg: &Value) -> Vec<Value> {
        let method = msg.get("m").and_then(Value::as_str).unwrap_or("");
        // a view session that names the accounts wire version may manage accounts (settings/accounts_hub.rs `note_request`)
        crate::settings::accounts_hub::note_request(&c.gen, c.client, !c.view_id.is_empty() || method.starts_with("view."), msg);
        let out = prof_trace!({ let n = bp_prof::intern("rpc", method); bp_prof::note_site(n, file!(), line!(), module_path!()); n }, self.request_one(c, msg)).await;
        // a read sent to a linked machine is answered later (net/rpc.rs pushes it): kept, so it is recorded for the view when it comes (`far_replied`)
        if out.is_empty() && !c.view_id.is_empty() && matches!(method, "git.diff" | "git.status" | "git.act" | "git.revert" | "git.review" | "git.hunk" | "review.code" | "files.dir" | "boards.list" | "history.refs")
            && !crate::net::far::params_link(msg.get("p").unwrap_or(&Value::Null)).is_empty() {
            let key = (c.client, msg.get("id").map(Value::to_string).unwrap_or_default());
            let mut g = lock_or_recover(&FAR_READS); if g.len() > 256 { g.clear(); }
            g.insert(key, (method.to_string(), c.view_id.clone(), c.target.clone()));
        }
        // the Files tab and its kin are reads of the hub for a hub-drawn view: the policy applies the reply (Fm.reply, Pdf.got, Mech.after ...) on the view's next request
        // the intent written: the reply brings the composer back (pages::apply_reads), on the very next view request
        if method == "fab.intent" && !c.view_id.is_empty() { if let Some(r) = out.first().filter(|r| r["t"] == "reply") { crate::session::record_reply_bound(c.client, method, r, &c.view_id, &c.target); } }
        if matches!(method, "files.dir" | "pdf.page" | "mech.list" | "mech.render" | "boards.list" | "history.refs") && !c.view_id.is_empty() {
            if let Some(r) = out.first().filter(|r| r["t"] == "reply") { crate::session::record_reply(c.client, method, r); }
        }
        // Diff and Review are the same kind of read (U.Ui.recv takes git.diff's reply by its `diff` field and a review page's by its @rp.req id), but the policy
        // helper's list of read kinds predates them: it drops any other kind, so the reply is handed over under one it takes.
        // Without this the Diff panel never opened and Review sat on "Working…".
        // (git.act and git.revert too: a Diff on show is asked again after a commit or a revert; `method` names what the reply answers, for the Rust presenter)
        if matches!(method, "git.diff" | "git.status" | "git.act" | "git.revert" | "git.review" | "git.hunk" | "review.code" | "review.bom" | "review.checks" | "review.tick" | "review.release" | "review.released" | "bots.routine" | "bots.create" | "bots.room" | "swarm.create") && !c.view_id.is_empty() {
            if let Some(r) = out.first().filter(|r| r["t"] == "reply") { crate::session::record_reply_bound_m(c.client, "history.refs", method, r, &c.view_id, &c.target); }
        }
        // the Settings pages' status reads (secret box, API keys/voice): the policy applies the hub's own answer to the view's Ui (settings::read_of)
        if !c.view_id.is_empty() && !method.is_empty() { if let (Some(id), Some(f)) = (msg.get("id").and_then(Value::as_u64), out.first()) { if let Some((kind, ok, body)) = crate::settings::read_of(method, f) { crate::session::record_read(c.client, &c.view_id, kind, id, ok, body); } } }
        // the view actor folds the answer of a request its own commands sent (session/actor.rs: @rp.req, @telemetry.req)
        if !method.starts_with("view.") { if let Some(id) = msg.get("id").and_then(Value::as_u64) { if crate::session::is_job(method) { crate::session::replied_late(c.client, id) } else { crate::session::replied(c.client, id) } } }
        out
    }
    async fn request_one(&self, c: &mut Conn, msg: &Value) -> Vec<Value> { self.request_one_r(c, msg, true).await }
    /// A linked machine answered a read this client's view sent (`request` kept it): recorded as the view's read, as a reply here would be.
    pub fn far_replied(&self, client: u64, frame: &Value) {
        let Some((m, view, target)) = lock_or_recover(&FAR_READS).remove(&(client, frame.get("id").map(Value::to_string).unwrap_or_default())) else { return };
        if frame["t"] != "reply" { return }
        if matches!(m.as_str(), "files.dir" | "boards.list" | "history.refs") { crate::session::record_reply(client, &m, frame) } else { crate::session::record_reply_bound_m(client, "history.refs", &m, frame, &view, &target) }
        if let Some(id) = frame.get("id").and_then(Value::as_u64) { crate::session::replied_late(client, id) }
    }
    /// A request run on this hub whatever its params name: the owner's side of /far/rpc runs a linked machine's request here, and must never route it onward
    ///.
    pub async fn request_here(&self, c: &mut Conn, msg: &Value) -> Vec<Value> { self.request_one_r(c, msg, false).await }
    async fn request_one_r(&self, c: &mut Conn, msg: &Value, routed: bool) -> Vec<Value> {
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let m = msg.get("m").and_then(Value::as_str).unwrap_or("");
        // `ping` and `load.ping` are not methods of hub: it answers them "unknown method" (recorded, parity/recA)
        // a copy of a log: git that writes and acting on the machine are told, not run (copy.rs)
        if crate::copy::rpc_refused(m) { return vec![json!({"t":"reply","id":id,"ok":false,"error":crate::copy::GIT_TOLD})] }
        let p = msg.get("p").unwrap_or(&Value::Null);
        // Backplane Enterprise per-user policy enforcement (fail-closed when enrolled).
        // If enrolled with no disk-cached policy yet and initial boot sync is still in flight,
        // wait briefly for it to settle on governed RPCs (passive/lifecycle RPCs never wait).
        let mut ent_pol = crate::enterprise::policy::state_for(&self.cfg.home);
        if matches!(ent_pol, crate::enterprise::policy::PolicyState::Unverified { .. })
            && ent_pol.check_rpc(m, p).is_err()
        {
            ent_pol = crate::enterprise::policy::wait_for_initial_sync(
                &self.cfg.home,
                crate::enterprise::policy::INITIAL_SYNC_WAIT,
            )
            .await;
        }
        if let Err(denial) = ent_pol.check_rpc(m, p) {
            return vec![json!({"t":"reply","id":id,"ok":false,"error":denial.message,"errorCode":denial.code})];
        }
        // a request naming a thing on a linked machine goes there (net lane: Far.rpc.go)
        if routed { if let Some(r) = self.far_router.get().cloned() { if r.wants_for(c.client, m, p) {
            if matches!(ent_pol, crate::enterprise::policy::PolicyState::Unverified { .. }) {
                ent_pol = crate::enterprise::policy::wait_for_initial_sync(
                    &self.cfg.home,
                    crate::enterprise::policy::INITIAL_SYNC_WAIT,
                )
                .await;
            }
            if let Err(denial) = ent_pol.check_capability(crate::enterprise::policy::Capability::MachinesRemoteFar) {
                return vec![json!({"t":"reply","id":id,"ok":false,"error":denial.message,"errorCode":denial.code})];
            }
            return r.call(&self.arc(), c.client, &id, m, p).await
        } } }
        if m == "fab.look" {
            let reply = crate::settings::fab::reply(&self.arc(), &id, "fab.look", msg.get("p").unwrap_or(&Value::Null)).await; // settings/fab.rs: the project card
            // the hub's own read, applied to this view's held state by the policy on its next V (Fab.reply)
            // bound to the view that asked, so the one view update the window asks for after this answer carries it (Buy it in the header)
            if !c.view_id.is_empty() { crate::session::record_read_bound(c.client, &c.view_id, &c.target, "fab.look", id.as_u64().unwrap_or(0), reply["ok"].as_bool().unwrap_or(true), reply["result"].clone()); }
            return vec![reply];
        }
        // a person's own successful UI action on an authenticated connection: the day it happened may count as active (settings/telemetry_send.rs)
        let human = |out: &[Value]| if crate::settings::telemetry_send::human_method(m) && out.iter().any(|r| r["t"] == "reply" && r["ok"] == true) { crate::settings::telemetry_send::human() };
        if let Some(handler) = self.rpc_for(m) {
            let me = self.arc();
            let out = handler.call(&me, &Caller { gen: c.gen.clone(), client: c.client }, &id, m, msg.get("p").unwrap_or(&Value::Null)).await;
            human(&out); return out;
        }
        prof_only! { if let Some(r) = crate::devprof::rpc(m, msg.get("p").unwrap_or(&Value::Null), &self.cfg.home) { return vec![json!({"t":"reply","id":id,"ok":true,"result":r})] } }
        if m == "turn.start" { let out = self.turn_start(&id, msg.get("p").unwrap_or(&Value::Null)).await; human(&out); return out }
        if !m.starts_with("view.") {
            return vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})];
        }
        self.view_request(c, id, m, msg).await
    }

    /// fab.look: the card for a thread with no goal, intent or fab files.
    fn fab_look(&self, id: &Value, p: &Value) -> Value {
        json!({"t":"reply","id":id,"ok":true,"result":{"thread":p.get("thread").cloned().unwrap_or(json!("")),"intent":"","goal":"","parts":[],"boards":0,"label":"","estimate_problems":"","error":"","estimates":true,"board_files":[],"board_default":"","order":""}})
    }


    /// turn.start: the person's message is committed (durable) and queued, then acknowledged. The
    /// events are the JS hub's first two for it (MessagePosted, TurnQueued); the agent turn is M5.
    async fn turn_start(&self, id: &Value, p: &Value) -> Vec<Value> {
        let (thread, text) = (p.get("thread").and_then(Value::as_str).unwrap_or(""), p.get("text").and_then(Value::as_str).unwrap_or(""));
        if thread.is_empty() || !self.model().await.threads.contains_key(thread) { return vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown thread"})] }
        let at = now_ms() / 1000;
        let msg = p.get("msg").and_then(Value::as_str).filter(|m| !m.is_empty()).map(str::to_string).unwrap_or_else(|| format!("m{at}-{}", id.as_u64().unwrap_or(0)));
        // `agentText`: what the agent is told when it differs from what the person sees (the phone data API adds the paths of attached images); `attachments`: their metadata, kept on the message
        let agent_text = p.get("agentText").and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(text);
        let mut posted = json!({"$":"MessagePosted","thread":thread,"msg":msg,"role":"user","text":text,"at":at});
        if let Some(a) = p.get("attachments").filter(|a| a.as_array().map_or(false, |x| !x.is_empty())) { posted["attachments"] = a.clone(); }
        let events = [posted, json!({"$":"TurnQueued","thread":thread,"msg":msg,"text":agent_text,"at":at})];
        if self.commit_many(&events).await.is_err() { return vec![json!({"t":"reply","id":id,"ok":false,"error":"store write failed"})] }
        vec![json!({"t":"reply","id":id,"ok":true})]
    }


}

#[cfg(test)]
mod tests {
    use super::*; use crate::presenter::Canned; use crate::session::*;
    fn cfg(home: &std::path::Path) -> Cfg { Cfg { home: home.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() } }
    fn home(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("hub-{name}")) }
    async fn start_hub(name: &str, presenter: Arc<dyn Presenter>) -> TestHub {
        let _tmp = home(name);
        let hub = Hub::start(cfg(&_tmp), presenter).await.unwrap();
        TestHub { hub, _tmp }
    }
    fn req(c: &Conn, hub: &Hub, m: &str, id: u64, extra: Value) -> Value {
        let mut p = json!({"version":1,"hub":"http://x","generation":c.gen,"epoch":hub.epoch,"requestRevision":1,"target":{"kind":"recent","id":""},"viewId":c.view_id,"session":{}});
        for (k, v) in extra.as_object().into_iter().flatten() { p[k] = v.clone() }
        json!({"id":id,"m":m,"p":p})
    }
    // what the presenter is told of the hub: the native sidebar's key, the new view's id, the request's revision (policy: Ns.prepare)
    #[tokio::test] async fn the_presenter_is_given_the_native_key_the_view_id_and_the_request_revision() {
        struct Spy(std::sync::Mutex<Vec<Value>>);
        impl Presenter for Spy {
            fn name(&self) -> &'static str { "spy" }
            fn wants_log(&self) -> bool { false }
            fn fold<'a>(&'a self, _f: &'a Value) -> crate::presenter::Fut<'a, ()> { Box::pin(async { Ok(()) }) }
            fn view<'a>(&'a self, p: &'a Value) -> crate::presenter::Fut<'a, Value> { self.0.lock().unwrap().push(p.clone()); Box::pin(async { Ok(json!({"remoteReady":true,"shown":{},"session":{},"cmds":[]})) }) }
            fn ping(&self) -> crate::presenter::Fut<'_, ()> { Box::pin(async { Ok(()) }) }
        }
        let spy = Arc::new(Spy(Default::default()));
        let h = start_hub("spy", spy.clone()).await;
        let (mut c, _g) = h.connect(true);
        let r0 = req(&c, &h, "view.open", (1 << 47) + 5, json!({"nativeSidebar":1})); let _ = h.request(&mut c, &r0).await;
        let r1 = req(&c, &h, "view.update", (1 << 47) + 6, json!({"nativeSidebar":1, "viewId": format!("{}:{}", c.gen, (1u64 << 47) + 5)})); let _ = h.request(&mut c, &r1).await;
        // activity lines and assistant/system text leave the revision alone (SignalRevision.affects); a user message, a setting or an unknown event move it
        let vid = format!("{}:{}", c.gen, (1u64 << 47) + 5);
        h.commit_many(&[json!({"$":"ActivityLogged","thread":"t1","act":"a1","tone":"tool","kind":"Bash","summary":"ls","at":5}),
            json!({"$":"MessagePosted","thread":"t1","msg":"m9","role":"assistant","text":"streamed","at":6}),
            json!({"$":"MessagePosted","thread":"t1","msg":"m10","role":"system","text":"note","at":6})]).await.unwrap();
        let r2 = req(&c, &h, "view.update", (1 << 47) + 7, json!({"nativeSidebar":1, "viewId": vid.clone()})); let _ = h.request(&mut c, &r2).await;
        h.commit_many(&[json!({"$":"MessagePosted","thread":"t1","msg":"m11","role":"user","text":"hi","at":7})]).await.unwrap();
        let r3 = req(&c, &h, "view.update", (1 << 47) + 8, json!({"nativeSidebar":1, "viewId": vid.clone()})); let _ = h.request(&mut c, &r3).await;
        h.commit_many(&[json!({"$":"SomethingNew","at":8})]).await.unwrap();
        let r4 = req(&c, &h, "view.update", (1 << 47) + 9, json!({"nativeSidebar":1, "viewId": vid})); let _ = h.request(&mut c, &r4).await;
        let all = spy.0.lock().unwrap().clone(); assert_eq!(all.len(), 5);
        assert_eq!(all[2]["revision"], all[0]["revision"], "activity and assistant/system text do not move the revision");
        assert!(all[3]["revision"].as_u64() > all[2]["revision"].as_u64(), "a user message moves it");
        assert!(all[4]["revision"].as_u64() > all[3]["revision"].as_u64(), "an unknown event moves it");
        let seen = all[..2].to_vec(); assert_eq!(seen.len(), 2);
        for p in &seen {
            let k = p["nativeKey"].as_str().unwrap_or(""); assert!(k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit()), "nativeKey: {k}");
            assert_eq!(p["nativeKey"], seen[0]["nativeKey"], "one key for the hub's run");
            assert!(p["revision"].as_u64().unwrap_or(0) > 0, "the hub revision"); assert_eq!(p["revision"], seen[0]["revision"], "the same while the log is unchanged: a page position survives later requests");
            assert_eq!(p["viewId"], format!("{}:{}", c.gen, (1u64 << 47) + 5), "the open view's id");
            assert_eq!(p["nativeSidebar"], 1, "the client's offer passes through");
        }
    }

    // Alerts: a desk not watching the thread is told about a need, and once the need is answered it is told to close that notification
    #[tokio::test] async fn an_answered_need_clears_the_desktop_notification_it_raised() {
        let h = start_hub("needclear", Arc::new(Canned { reply: json!({}) })).await;
        let desks = crate::settings::alerts::start(&h);
        let mut o = h.attach(3); desks.say(3, "t-other", false, now_ms() / 1000);
        async fn frame(o: &mut Outbox) -> Value { loop { match tokio::time::timeout(std::time::Duration::from_secs(5), o.recv()).await { Ok(Some(Out::Value(v))) if v["t"].as_str().map_or(false, |t| t.starts_with("notify")) => return v, Ok(Some(_)) => continue, _ => return Value::Null } } }
        h.commit(&json!({"$":"AskOpened","id":"q1","thread":"t1","kind":"approval","tool":"order_quote","detail":"Send 1 file?","options":"","at":1})).await.unwrap();
        h.commit(&json!({"$":"SettingSet","key":"alert.t1","value":"ask\task-t1\t\t1.1\tSend 1 file?","at":1})).await.unwrap();
        let shown = frame(&mut o).await; assert_eq!((shown["t"].as_str(), shown["key"].as_str()), (Some("notify"), Some("ask-t1")), "{shown}");
        h.commit(&json!({"$":"AskClosed","id":"q1","answer":"accept","at":2})).await.unwrap();
        let cleared = frame(&mut o).await; assert_eq!(cleared, json!({"t":"notify.clear","thread":"t1","key":"ask-t1"}), "the answered need's notification goes");
    }

    // Alerts: a secret an agent asks for is a desktop notification on the desk used last, closed when the request ends (the secret is set or dismissed)
    #[tokio::test] async fn a_secret_request_is_a_desktop_notification_until_it_is_set() {
        let h = start_hub("secretdesk", Arc::new(Canned { reply: json!({}) })).await;
        let desks = crate::settings::alerts::start(&h);
        let mut o = h.attach(3); desks.say(3, "t1", true, now_ms() / 1000);
        async fn frame(o: &mut Outbox) -> Value { loop { match tokio::time::timeout(std::time::Duration::from_secs(5), o.recv()).await { Ok(Some(Out::Value(v))) if v["t"].as_str().map_or(false, |t| t.starts_with("notify")) => return v, Ok(Some(_)) => continue, _ => return Value::Null } } }
        h.commit(&json!({"$":"SettingSet","key":"secret.ask.gh","value":crate::settings::secret::ask_body("push the branch", "t1", "t1", 1),"at":1})).await.unwrap();
        let shown = frame(&mut o).await; assert_eq!((shown["t"].as_str(), shown["key"].as_str(), shown["thread"].as_str(), shown["kind"].as_str()), (Some("notify"), Some("secret-gh"), Some("t1"), Some("ask")), "even on the thread it shows: {shown}");
        assert!(shown["body"].as_str().unwrap().contains("the secret gh: push the branch"), "{shown}");
        h.commit(&json!({"$":"SettingSet","key":"secret.ask.gh","value":"","at":2})).await.unwrap();
        assert_eq!(frame(&mut o).await, json!({"t":"notify.clear","thread":"t1","key":"secret-gh"}));
    }

    // Hub::set_info: stored for joiners, pushed to every client, empty removes, bounded
    #[tokio::test] async fn set_info_is_stored_pushed_removed_and_bounded() {
        let h = start_hub("setinfo", Arc::new(Canned { reply: json!({}) })).await;
        let mut o = h.attach(1);
        assert!(h.set_info("term.demo", "state-1").await);
        assert!(matches!(o.recv().await, Some(Out::Value(v)) if v["t"] == "info" && v["info"]["term.demo"] == "state-1"));
        assert_eq!(h.log_info()["term.demo"], "state-1", "joiners get it");
        assert_eq!(h.info_frame()["info"]["term.demo"], "state-1");
        assert!(h.view_info_frame().is_none(), "view_info_frame omits pair/pair.qr and non-view keys");
        assert!(h.set_info("editor.kicad.abc", "{\"state\":\"ready\"}").await);
        let vf = h.view_info_frame().expect("view_info_frame carries editor.kicad.*");
        assert_eq!(vf["info"]["editor.kicad.abc"], "{\"state\":\"ready\"}");
        assert!(vf["info"].get("pair").is_none() && vf["info"].get("pair.qr").is_none(), "never sends pair keys on view connect");
        assert!(h.set_info("editor.kicad.abc", "").await);
        let _ = o.recv().await; let _ = o.recv().await;
        // the Backplane KiCad update offer and an install's state: set before a client joins, so a joining view gets them
        assert!(h.set_info("kicad.update", "{\"offer\":true}").await && h.set_info("kicad.install", "{\"state\":\"running\"}").await);
        let vf = h.view_info_frame().expect("a joining view gets kicad.update and kicad.install");
        assert!(vf["info"]["kicad.update"] == "{\"offer\":true}" && vf["info"]["kicad.install"] == "{\"state\":\"running\"}");
        assert!(h.set_info("kicad.update", "").await && h.set_info("kicad.install", "").await);
        let _ = o.recv().await; let _ = o.recv().await; let _ = o.recv().await; let _ = o.recv().await;
        assert!(h.set_info("term.demo", "state-1").await); assert!(o.try_recv().is_err(), "no change, no frame");
        assert!(h.set_info("term.demo", "").await);
        assert!(matches!(o.recv().await, Some(Out::Value(v)) if v["info"]["term.demo"] == ""), "removal is told as an empty value");
        assert!(h.log_info().get("term.demo").is_none());
        for i in 0..256 { assert!(h.set_info(&format!("k{i}"), "v").await) }
        assert!(!h.set_info("one-too-many", "v").await, "the map is bounded");
        assert!(h.set_info("k0", "changed").await, "an existing key can still change");
        assert!(!h.set_info("big", &"x".repeat(70_000)).await && !h.set_info(&"k".repeat(200), "v").await);
    }

    const TOKEN: &str = "apns-token-SECRET-0123456789abcdef";
    #[test] fn device_prefs_never_send_the_token_and_the_push_book_travels_blank() {
        let w = Hub::wire_item(&format!("{{\"$\":\"DevicePrefs\",\"token\":\"{TOKEN}\",\"mute\":true,\"at\":42}}")).unwrap();
        assert_eq!(w, json!({"$":"DevicePrefs","at":42}));
        assert_eq!(Hub::wire_item(r#"{"$":"SettingSet","key":"push.book","value":"{\"open\":[]}","at":1}"#).unwrap()["value"], "");
    }
    // laws device_token_never_sent, device_drop_never_sent, input_wire_blank, ride_wire_blank
    #[test] fn device_token_never_sent() {
        let line = format!("{{\"$\":\"DeviceRegistered\",\"id\":\"d1\",\"token\":\"{TOKEN}\",\"platform\":\"ios\",\"bundle\":\"dev.backplane.mobile\",\"name\":\"Phone\",\"at\":42}}");
        let w = Hub::wire_item(&line).unwrap();
        assert_eq!(w, json!({"$":"DeviceRegistered","at":42}));
        assert!(!w.to_string().contains(TOKEN) && !w.to_string().contains("ios") && !w.to_string().contains("dev.backplane"));
    }
    #[test] fn device_drop_never_sent() {
        let w = Hub::wire_item(&format!("{{\"$\":\"DeviceDropped\",\"id\":\"d1\",\"token\":\"{TOKEN}\",\"at\":43}}")).unwrap();
        assert_eq!(w, json!({"$":"DeviceDropped","at":43}));
        assert!(!w.to_string().contains(TOKEN));
    }
    #[test] fn input_wire_blank() {
        for k in ["launch.input.t1", "fallback.input.t1"] {
            let w = Hub::wire_item(&format!("{{\"$\":\"SettingSet\",\"key\":\"{k}\",\"value\":\"a long prompt\",\"at\":5}}")).unwrap();
            assert_eq!(w, json!({"$":"SettingSet","key":k,"value":"","at":5}));
        }
    }
    #[test] fn ride_wire_blank() {
        let w = Hub::wire_item("{\"$\":\"SettingSet\",\"key\":\"ride.t1\",\"value\":\"mail text\",\"at\":6}").unwrap();
        assert_eq!(w["value"], "");
        // everything else is untouched, key order included
        let l = "{\"$\":\"SettingSet\",\"key\":\"theme\",\"value\":\"dark\",\"at\":7}";
        assert_eq!(Hub::wire_item(l).unwrap().to_string(), l);
        assert_eq!(Hub::wire_item("not json"), None);
    }

    // Transform: policy events join the same write, in order, with the right first_seq; a panic leaves the batch; a failed write is told
    #[tokio::test] async fn a_transform_adds_events_to_the_same_batch_and_is_told_of_a_failed_write() {
        struct T(std::sync::Mutex<Vec<u64>>, std::sync::atomic::AtomicBool);
        impl Transform for T {
            fn before_commit(&self, first_seq: u64, events: Vec<Value>) -> Vec<Value> {
                self.0.lock().unwrap().push(first_seq);
                if events.iter().any(|e| e["$"] == "Boom") { panic!("a bad policy") }
                let mut out = events.clone(); if events.iter().any(|e| e["$"] == "MessagePosted") { out.push(json!({"$":"SettingSet","key":"quiet.x","value":"1","at":1})); } out
            }
            fn commit_failed(&self, _s: u64) { self.1.store(true, Relaxed) }
        }
        let dir = home("transform"); let h = Hub::start(cfg(&dir), Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let t = Arc::new(T(Default::default(), Default::default())); h.register_transform(t.clone());
        let n0 = h.store.len() as u64;
        let upto = h.commit_many(&[json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"hi","at":2})]).await.unwrap();
        assert_eq!(upto, n0 + 2, "the message and the policy's event were written together");
        assert_eq!(h.store.get((n0 + 1) as usize).map(|l| l.contains("quiet.x")).unwrap_or(false), true, "in order, right after the message");
        assert_eq!(t.0.lock().unwrap().as_slice(), &[n0 + 1], "first_seq is the 1-based line of the batch's first event");
        let u2 = h.commit_many(&[json!({"$":"Boom"})]).await.unwrap();
        assert_eq!(u2, n0 + 3, "a panicking transform leaves the batch as it came");
        assert!(!t.1.load(Relaxed));
    }

    // the `_end` marker never reaches the log: not with a transform that panics on the batch, not with none registered
    #[tokio::test] async fn the_end_marker_never_reaches_the_log() {
        struct P; impl Transform for P { fn before_commit(&self, _f: u64, _e: Vec<Value>) -> Vec<Value> { panic!("a bad policy") } fn commit_failed(&self, _s: u64) {} }
        let ev = || json!({"$":"TurnChanged","thread":"t","state":"completed","_end":true});
        for with in [false, true] {
            let dir = home(if with { "endmark1" } else { "endmark0" }); let h = Hub::start(cfg(&dir), Arc::new(Canned { reply: json!({}) })).await.unwrap();
            if with { h.register_transform(Arc::new(P)); }
            let n0 = h.store.len();
            h.commit_many(&[ev()]).await.unwrap();
            let line = h.store.get(n0).expect("written");
            assert!(!line.contains("_end"), "transform={with}: {line}");
            assert!(line.contains("TurnChanged"), "{line}");
        }
    }

    // fab.look is a read the hub makes for a view: it is recorded for that view's next presenter call (session::record_read)
    #[tokio::test] async fn fab_look_is_recorded_as_a_read_of_its_view() {
        let h = start_hub("fabread", Arc::new(Canned { reply: json!({"remoteReady":true,"shown":{},"session":{},"cmds":[]}) })).await;
        let (mut c, _g) = h.connect(true);
        let r0 = req(&c, &h, "view.open", (1 << 47) + 5, json!({})); let _ = h.request(&mut c, &r0).await;
        let _ = crate::session::take_reads(c.client, &c.view_id, &c.target); // whatever the open itself recorded
        let out = h.request(&mut c, &json!({"id": 77, "m": "fab.look", "p": {"thread": "t1"}})).await;
        assert_eq!(out[0]["ok"], true);
        // bound to the view that asked: the very next view request carries it (the window asks for one update after the answer)
        let reads = crate::session::take_reads(c.client, &c.view_id, &c.target);
        assert_eq!(reads.len(), 1, "{reads:?}");
        assert_eq!(reads[0]["kind"], "fab.look"); assert_eq!(reads[0]["result"]["thread"], "t1");
        assert!(crate::session::take_reads(c.client, &c.view_id, &c.target).is_empty(), "carried once");
    }

    // soak finding: ids built from store.len() before the commit collided under concurrent project.add: id numbers are handed out past any given
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn concurrent_id_allocations_never_overlap() {
        let h = start_hub("pids", Arc::new(Canned { reply: json!({}) })).await;
        let mut tasks = vec![];
        for _ in 0..8 { let h = h.clone(); tasks.push(tokio::spawn(async move { let mut v = vec![]; for _ in 0..200 { v.push(h.alloc_n(4)); if v.len() % 50 == 0 { h.commit_many(&[json!({"$":"SettingSet","key":"k","value":"v","at":1})]).await.unwrap(); } } v })); }
        let mut all: Vec<u64> = vec![]; for t in tasks { all.extend(t.await.unwrap()); }
        all.sort(); let n = all.len();
        for w in all.windows(2) { assert!(w[1] >= w[0] + 4, "ranges overlap: {} then {}", w[0], w[1]); }
        assert_eq!(n, 1600);
    }

    #[tokio::test] async fn open_assembles_identity_in_js_order() {
        let h = start_hub("open", Arc::new(Canned { reply: json!({"remoteReady":true,"shown":{"a":1},"session":{"sel":""},"cmds":[]}) })).await;
        let (mut c, g) = h.connect(true); assert_eq!(g["renderer"], "mobile");
        let r0 = req(&c, &h, "view.open", (1 << 47) + 5, json!({})); let out = h.request(&mut c, &r0).await;
        let r = &out[0]["result"]; let keys: Vec<&String> = r.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["remoteReady","viewRevision","renderer","viewId","target","requestRevision","epoch","generation","hub","version","mailDraftContext","window","cmds","session","shown"]);
        assert_eq!(r["viewId"], format!("{}:{}", c.gen, (1u64 << 47) + 5));
    }
    /// A default (nightly, release) build has no dev-profile surface: its methods are unknown like any other.
    #[cfg(not(feature = "dev-profile"))]
    #[tokio::test] async fn dev_profile_methods_do_not_exist_without_the_feature() {
        let h = start_hub("noprof", Arc::new(Canned { reply: json!({}) })).await; let (mut c, _) = h.connect(true);
        for m in ["dev.profile.report", "dev.profile.flush"] { assert_eq!(h.request(&mut c, &json!({"id":3,"m":m,"p":{}})).await[0]["error"], "unknown method", "{m}"); }
    }
    /// With dev-profile, every request is a real `rpc.<method>` span and a view's presenter work nests under it; `dev.profile.report` ranks them.
    #[cfg(feature = "dev-profile")]
    #[tokio::test] async fn dev_profile_measures_real_requests_and_reports_them() {
        bp_prof::set_slow_ms("rpc", 0.0);
        let h = start_hub("prof", Arc::new(Canned { reply: json!({"remoteReady":true,"shown":{"a":1},"session":{"sel":""},"cmds":[]}) })).await;
        let (mut c, _) = h.connect(true);
        let r0 = req(&c, &h, "view.open", (1 << 47) + 5, json!({})); assert!(h.request(&mut c, &r0).await[0]["ok"] == true);
        for _ in 0..3 { let _ = h.request(&mut c, &json!({"id":3,"m":"x.y","p":{}})).await; }
        let r = h.request(&mut c, &json!({"id":4,"m":"dev.profile.report","p":{"top":200,"traces":64,"text":true}})).await; let r = &r[0]["result"];
        assert_eq!(r["schema_version"], 1);
        let hot = r["hotspots"].as_array().unwrap(); let find = |n: &str| hot.iter().find(|s| s["name"] == n).cloned();
        assert!(find("rpc.x.y").map_or(false, |s| s["n"].as_u64().unwrap() >= 3), "{hot:?}");
        assert!(find("rpc.view.open").is_some() && find("present.view").is_some(), "the presenter's span is recorded: {hot:?}");
        let t = r["slow_traces"].as_array().unwrap().iter().find(|t| t["name"] == "rpc.view.open").expect("view.open kept with rpc=0");
        let names = t["children"].to_string(); assert!(names.contains("present.view"), "present.view nests under the request across spawn_blocking: {t}");
        assert!(r["text"].as_str().unwrap().contains("TOP HOTSPOTS"));
        // the web client's values (web/src/dev-profile.ts) become web.jsonl snapshots beside the hub's, read back by the same report
        let w = h.request(&mut c, &json!({"id":5,"m":"dev.profile.web","p":{"spans":{"rpc.view.update":[3.5, 4.0, 9.0],"frame":[16.0, 33.0]},"counters":{"frame.jank16":1},"ua":"test"}})).await;
        assert_eq!(w[0]["result"]["written"], 2);
        let snaps = bp_prof::report::load_dir(&bp_prof::dir_of(&h.cfg.home)); let web = snaps.iter().find(|s| s["app"] == "web").expect("web.jsonl");
        assert_eq!(web["spans"].as_array().unwrap().len(), 2); assert_eq!(web["counters"]["frame.jank16"], 1);
    }
    #[tokio::test] async fn stale_and_invalid_requests_are_refused() {
        let h = start_hub("stale", Arc::new(Canned { reply: json!({"remoteReady":true,"shown":{},"session":{},"cmds":[]}) })).await;
        let (mut c, _) = h.connect(true);
        let mut bad = req(&c, &h, "view.open", (1 << 47) + 1, json!({})); bad["p"]["generation"] = json!("999");
        assert_eq!(h.request(&mut c, &bad).await[0]["error"]["code"], "STALE_CONNECTION");
        let low = req(&c, &h, "view.open", 5, json!({})); assert_eq!(h.request(&mut c, &low).await[0]["error"]["code"], "STALE_CONNECTION");
        let upd = req(&c, &h, "view.update", (1 << 47) + 2, json!({"viewId":"nope"})); assert_eq!(h.request(&mut c, &upd).await[0]["error"]["code"], "STALE_VIEW");
        assert_eq!(h.request(&mut c, &json!({"id":3,"m":"x.y","p":{}})).await[0]["error"], "unknown method");
    }
    #[tokio::test] async fn big_replies_are_segmented_when_asked() {
        let big = "x".repeat(300_000);
        let h = start_hub("seg", Arc::new(Canned { reply: json!({"remoteReady":true,"shown":{"s":1},"session":{"big":big},"cmds":[]}) })).await;
        let (mut c, _) = h.connect(true);
        let r0 = req(&c, &h, "view.open", (1 << 47) + 9, json!({"viewControl":1})); let out = h.request(&mut c, &r0).await;
        assert!(out.len() > 2); assert_eq!(out.last().unwrap()["result"]["controlId"], (1u64 << 47) + 9);
        let text: String = out[..out.len() - 1].iter().map(|f| f["text"].as_str().unwrap().to_string()).collect();
        let values: Value = serde_json::from_str(&text).unwrap(); assert!(values.get("shown").is_none()); assert_eq!(values["session"]["big"].as_str().unwrap().len(), 300_000);
        assert_eq!(out[out.len() - 2]["last"], true);
        for f in &out { assert!(serde_json::to_string(f).unwrap().len() <= REPLY_BYTES) }
    }
    #[tokio::test] async fn commit_is_durable_and_counts_revisions() {
        let dir = home("commit"); let h = Hub::start(cfg(&dir), Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let (r0, n0) = (h.revision().await, h.store.len()); // the start-up housekeeping events are already in
        assert!(n0 >= 5, "machine id, zone, accounts... are written once at start");
        h.commit(&json!({"$":"SettingSet","key":"k","value":"v","at":1})).await.unwrap();
        assert_eq!(h.revision().await, r0 + 1); assert_eq!(Store::open(&dir.join("events.jsonl")).unwrap().len(), n0 + 1);
        assert_eq!(h.setting("k").await.as_deref(), Some("v"));
        drop(h); let again = Hub::start(cfg(&dir), Arc::new(Canned { reply: json!({}) })).await.unwrap(); assert_eq!(again.store.len(), n0 + 1, "a restart writes no second set of housekeeping events");
    }

    #[tokio::test] async fn bootstrap_heals_stale_utc0_rules_once_and_preserves_utc_zones() {
        let dir = home("tz-heal");
        let seed = [
            json!({"$":"SettingSet","key":"machine.id","value":"mtest","at":1}),
            json!({"$":"SettingSet","key":"accounts.inventory","value":"{}","at":1}),
            json!({"$":"SettingSet","key":"allowance.codex","value":"{}","at":1}),
            json!({"$":"SettingSet","key":"tz.machine","value":"Europe/Prague","at":1}),
            json!({"$":"SettingSet","key":"tz.rule.Europe/Prague","value":"UTC0","at":1}),
            json!({"$":"SettingSet","key":"tz.rule.America/New_York","value":"UTC0","at":1}),
            json!({"$":"SettingSet","key":"tz.rule.Etc/UTC","value":"UTC0","at":1}),
            json!({"$":"SettingSet","key":"tz.rule.UTC","value":"UTC0","at":1}),
            json!({"$":"SettingSet","key":"tz.rule.Etc/Universal","value":"UTC0","at":1}),
            json!({"$":"SettingSet","key":"tz.rule.Mars/Olympus","value":"UTC0","at":1}),
            json!({"$":"SettingSet","key":"tz.checked","value":"1","at":1}),
        ];
        std::fs::write(dir.join("events.jsonl"), seed.iter().map(|e| format!("{e}\n")).collect::<String>()).unwrap();
        let h = Hub::start(cfg(&dir), Arc::new(Canned { reply: json!({}) })).await.unwrap();
        assert_eq!(h.setting("tz.rule.Europe/Prague").await.as_deref(), Some("CET-1CEST,M3.5.0,M10.5.0/3"));
        assert_eq!(h.setting("tz.rule.America/New_York").await.as_deref(), Some("EST5EDT,M3.2.0,M11.1.0"));
        assert_eq!(h.setting("tz.rule.Etc/UTC").await.as_deref(), Some("UTC0"));
        assert_eq!(h.setting("tz.rule.UTC").await.as_deref(), Some("UTC0"));
        assert_eq!(h.setting("tz.rule.Etc/Universal").await.as_deref(), Some("UTC0"));
        assert_eq!(h.setting("tz.rule.Mars/Olympus").await.as_deref(), Some("UTC0"));
        let n1 = h.store.len();
        assert_eq!(n1, seed.len() + 2, "only the two resolvable non-UTC stale rules are rewritten");
        drop(h);
        let again = Hub::start(cfg(&dir), Arc::new(Canned { reply: json!({}) })).await.unwrap();
        assert_eq!(again.store.len(), n1, "a subsequent restart writes nothing once healed");

        // Missing rules for existing non-UTC tz.machine / person.tz.device are backfilled once
        let dir2 = home("tz-backfill");
        let seed2 = [
            json!({"$":"SettingSet","key":"machine.id","value":"mtest2","at":1}),
            json!({"$":"SettingSet","key":"accounts.inventory","value":"{}","at":1}),
            json!({"$":"SettingSet","key":"allowance.codex","value":"{}","at":1}),
            json!({"$":"SettingSet","key":"tz.machine","value":"Europe/Prague","at":1}),
            json!({"$":"SettingSet","key":"person.tz.device","value":"Asia/Tokyo","at":1}),
            json!({"$":"SettingSet","key":"tz.checked","value":"1","at":1}),
        ];
        std::fs::write(dir2.join("events.jsonl"), seed2.iter().map(|e| format!("{e}\n")).collect::<String>()).unwrap();
        let h2 = Hub::start(cfg(&dir2), Arc::new(Canned { reply: json!({}) })).await.unwrap();
        assert_eq!(h2.setting("tz.rule.Europe/Prague").await.as_deref(), Some("CET-1CEST,M3.5.0,M10.5.0/3"));
        assert_eq!(h2.setting("tz.rule.Asia/Tokyo").await.as_deref(), Some("JST-9"));
        let n2 = h2.store.len();
        assert_eq!(n2, seed2.len() + 2);
        drop(h2);
        let again2 = Hub::start(cfg(&dir2), Arc::new(Canned { reply: json!({}) })).await.unwrap();
        assert_eq!(again2.store.len(), n2);
    }
}

#[cfg(test)]
mod write_tests {
    use super::*; use crate::presenter::Canned; use crate::session::*;
    #[tokio::test] async fn turn_start_commits_a_message_and_acks_after_it_is_durable() {
        let dir = crate::plat::tmp::dir("hub-ts");
        std::fs::write(dir.join("events.jsonl"), "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":\"/x\",\"at\":1}\n{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n").unwrap();
        let cfg = Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
        let h = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let n0 = h.store.len();
        let (mut c, _) = h.connect(true);
        let out = h.request(&mut c, &json!({"id":9,"m":"turn.start","p":{"thread":"t1","text":"hello","msg":"m1"}})).await;
        assert_eq!(out[0]["ok"], true);
        let disk = Store::open(&dir.join("events.jsonl")).unwrap(); assert_eq!(disk.len(), n0 + 2); assert!(disk.get(n0).unwrap().contains("\"MessagePosted\""));
        assert_eq!(h.model.read().await.entries(), 1);
        let bad = h.request(&mut c, &json!({"id":10,"m":"turn.start","p":{"thread":"nope","text":"x"}})).await; assert_eq!(bad[0]["ok"], false);
    }

    // a client that never reads never grows the hub: past the bound it is dropped (plain push), droppable frames are skipped sooner
    #[tokio::test] async fn a_client_that_never_reads_cannot_grow_the_outbox_past_its_bound() {
        let dir = crate::plat::tmp::dir("outbox");
        let hub = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        hub.set_outbox_max(100_000);
        let _never = hub.attach(1); let _reads = hub.attach(2);
        let frame = json!({"t":"term","data":"x".repeat(1000)}); let n = frame_bytes(&frame);
        // droppable frames stop at half the bound, and the client stays
        let mut budgeted = 0; while hub.push_budgeted(1, frame.clone(), n) { budgeted += 1; assert!(budgeted < 1000) }
        assert!(hub.outbox_pending(1) <= 50_000 && hub.outbox_pending(1) > 40_000, "pending {}", hub.outbox_pending(1));
        assert!(hub.is_attached(1), "skipping a droppable frame does not drop the client");
        // plain pushes go on to the bound, then the client is dropped and nothing more is queued
        let mut pushed = 0; while hub.push(1, frame.clone()) { pushed += 1; assert!(pushed < 1000) }
        assert!(!hub.is_attached(1), "past the bound the client is dropped");
        assert_eq!(hub.outbox_pending(1), 0);
        assert!(!hub.push(1, frame.clone()) && !hub.push_budgeted(1, frame.clone(), n), "nothing is queued for a dropped client");
        // push_all: a reading client keeps working while the stalled one goes
        let mut r = hub.attach(3); for _ in 0..200 { hub.push_all(&frame); if let Ok(Some(_)) = tokio::time::timeout(std::time::Duration::from_millis(1), r.recv()).await {} }
        assert!(hub.outbox_pending(3) <= 100_000, "bounded for push_all too: {}", hub.outbox_pending(3));
        // reading frees the budget
        let mut o = hub.attach(4); assert!(hub.push(4, frame.clone())); let before = hub.outbox_pending(4); assert!(before > 0);
        o.recv().await.unwrap(); assert_eq!(hub.outbox_pending(4), 0);
    }

    // one frame over the cap goes through an empty outbox (a whole model on open), and still bounds memory at cap + one frame
    #[tokio::test] async fn a_frame_larger_than_the_cap_goes_to_an_empty_outbox_and_only_then() {
        let dir = crate::plat::tmp::dir("outbox-big");
        let hub = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        hub.set_outbox_max(10_000);
        let mut o = hub.attach(1);
        assert!(hub.push_raw(1, vec![0u8; 50_000]), "a frame bigger than the cap reaches an empty outbox");
        assert!(hub.is_attached(1) && hub.outbox_pending(1) == 50_000);
        assert!(!hub.push_raw(1, vec![0u8; 10]) && !hub.is_attached(1), "with the big one still unread, any further frame drops the client: memory is cap + one frame");
        assert!(matches!(o.recv().await, Some(Out::Raw(b)) if b.len() == 50_000), "the frame that was queued is still delivered");
        // droppable frames: skipped for the slow one, taken by the healthy one
        let _slow = hub.attach(2); let mut ok = hub.attach(3);
        let f = json!({"t":"term"}); assert!(hub.push_budgeted(2, f.clone(), 4000));
        assert!(!hub.push_budgeted(2, f.clone(), 4000), "over half: skipped");
        assert_eq!(hub.push_all_budgeted(&f, 4000), 1, "client 3 takes it, client 2 is skipped, nobody is dropped");
        assert!(hub.is_attached(2) && hub.clients().len() == 2);
        ok.recv().await.unwrap();
    }

    #[tokio::test] async fn model_write_is_not_blocked_during_lock_free_store_hydration() {
        let dir = crate::plat::tmp::dir("hub-lockfree-hydrate");
        let mut seed = vec![
            r#"{"$":"ProjectCreated","id":"p1","title":"P","root":"/p1","at":1}"#.to_string(),
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#.to_string(),
        ];
        for i in 0..80u32 {
            seed.push(json!({"$":"MessagePosted","thread":"t1","msg":format!("m-{i}"),"role":if i % 2 == 0 { "user" } else { "assistant" },"text":format!("message {i}"),"at":10 + i}).to_string());
        }
        for i in 0..20u32 {
            seed.push(json!({"$":"ActivityLogged","thread":"@sub:t1","act":format!("sa-{i}"),"tone":"s1","kind":"tool","summary":format!("step {i}"),"at":100 + i}).to_string());
        }
        std::fs::write(dir.join("events.jsonl"), seed.join("\n") + "\n").unwrap();
        let hub = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();

        // 1. Parity checks for Hub::page, Hub::tail, Hub::has_recent_message
        let p_async = hub.page("t1", 0, 32).await.unwrap();
        let t_async = hub.tail("t1", 48).await;
        let has_async = hub.has_recent_message("t1", "m-70").await;
        let (p_direct, t_direct, has_direct) = {
            let m = hub.model().await;
            (m.page(&hub.store, "t1", 0, 32).unwrap(), m.tail(&hub.store, "t1", 48), m.has_recent_message(&hub.store, "t1", "m-70"))
        };
        assert_eq!(p_async.ids, p_direct.ids);
        assert_eq!(p_async.rows.len(), p_direct.rows.len());
        assert_eq!(t_async.len(), t_direct.len());
        assert_eq!(has_async, has_direct);
        assert!(has_async);

        // 2. Direct proof: model.write() succeeds IMMEDIATELY while store hydration runs
        let (picks, tail_ents) = {
            let m = hub.model().await;
            (m.page_picks("t1", 0, 32), m.tail_ents("t1", 48))
        };
        let w = hub.model.try_write().expect("model.write must be unblocked after picking indices");
        // Hydrate from hub.store while holding model.write — impossible if hydration required model.read!
        let hydrated_page = Model::hydrate_page(&hub.store, picks).unwrap();
        let hydrated_tail = Model::hydrate_tail(&hub.store, &tail_ents);
        assert_eq!(hydrated_page.rows.len(), p_direct.rows.len());
        assert_eq!(hydrated_tail.len(), t_direct.len());
        drop(w);

        // 3. Concurrent writers + readers stress check (no starvation / deadlock)
        let h_w = hub.clone();
        let writer = tokio::spawn(async move {
            for i in 0..25u32 {
                h_w.commit(&json!({"$":"MessagePosted","thread":"t1","msg":format!("live-{i}"),"role":"user","text":format!("concurrent {i}"),"at":200 + i})).await.unwrap();
            }
        });
        let h_r = hub.clone();
        let reader = tokio::spawn(async move {
            for _ in 0..25u32 {
                assert!(!h_r.page("t1", 0, 32).await.unwrap().rows.is_empty());
                assert!(!h_r.tail("t1", 48).await.is_empty());
                assert!(h_r.has_recent_message("t1", "m-78").await);
                assert!(!h_r.sub_log_for("t1").await.is_null());
                assert!(!h_r.sub_view_for("t1", "s1").await.is_null());
            }
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            writer.await.unwrap();
            reader.await.unwrap();
        }).await.expect("concurrent commits and lock-free reads must finish without starvation");
    }

    #[tokio::test]
    async fn setting_cache_two_gen_and_policy_fast_path_parity() {
        let dir = crate::plat::tmp::dir("hub-setting-cache");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let _pol = crate::statehost::start_unshared(hub.clone());

        let mut evs = vec![
            json!({"$":"SettingSet","key":"board.b1","value":"{\"title\":\"A\"}","at":1}),
            json!({"$":"SettingSet","key":"board.b2","value":"{\"title\":\"B\"}","at":2}),
            json!({"$":"SettingSet","key":"allowance.claude","value":"{\"pct\":50}","at":3}),
            json!({"$":"SettingSet","key":"accounts.inventory","value":"{\"profiles\":[]}","at":4}),
            json!({"$":"SettingSet","key":"fallback.outage.claude","value":"{\"until\":99}","at":5}),
            json!({"$":"SettingSet","key":"account.limit.claude","value":"{\"reset\":123}","at":5}),
            json!({"$":"SettingSet","key":"project.icon.p1","value":"cpu","at":5}),
            json!({"$":"SettingSet","key":"project.pick.p1","value":"cpu blue","at":5}),
            json!({"$":"SettingSet","key":"peer.own.p1","value":"me","at":5}),
            json!({"$":"SettingSet","key":"told.k1","value":"{\"text\":\"hi\"}","at":6}),
        ];
        // Add 4,200 non-lean keys (> old 4096 clear threshold) to verify two-gen cache retains hot entries.
        for i in 0..4200 {
            evs.push(json!({"$":"SettingSet","key":format!("room.seen.r{i:04}"),"value":format!("{}", 1000 + i),"at":10 + i as u64}));
        }
        hub.commit_many(&evs).await.unwrap();

        let b1 = hub.settings_batch(
            &["board.", "allowance.", "fallback.outage.", "account.limit.", "project.icon.", "project.pick.", "peer.own.", "told."],
            &["accounts.inventory"],
        ).await;
        assert_eq!(b1.get("board.b1").map(String::as_str), Some("{\"title\":\"A\"}"));
        assert_eq!(b1.get("board.b2").map(String::as_str), Some("{\"title\":\"B\"}"));
        assert_eq!(b1.get("allowance.claude").map(String::as_str), Some("{\"pct\":50}"));
        assert_eq!(b1.get("accounts.inventory").map(String::as_str), Some("{\"profiles\":[]}"));
        assert_eq!(b1.get("fallback.outage.claude").map(String::as_str), Some("{\"until\":99}"));
        assert_eq!(b1.get("account.limit.claude").map(String::as_str), Some("{\"reset\":123}"));
        assert_eq!(b1.get("project.icon.p1").map(String::as_str), Some("cpu"));
        assert_eq!(b1.get("project.pick.p1").map(String::as_str), Some("cpu blue"));
        assert_eq!(b1.get("peer.own.p1").map(String::as_str), Some("me"));
        assert_eq!(b1.get("told.k1").map(String::as_str), Some("{\"text\":\"hi\"}"));

        // Lean-full prefixes must be served directly from PolicyState without touching setting_cache / store.get_many.
        {
            let mut c = hub.setting_cache.lock().unwrap();
            for k in ["fallback.outage.claude", "account.limit.claude", "project.icon.p1", "project.pick.p1", "peer.own.p1"] {
                let seq = hub.model.read().await.setting_seq(k).unwrap();
                assert_eq!(c.get(k, seq), None, "{k} must be served from PolicyState without store.get_many");
            }
        }

        let rooms = hub.settings_with_prefix("room.seen.").await;
        assert_eq!(rooms.len(), 4200);
        // Two-generation cache must retain previously cached non-lean entries (old 4096 HashMap cleared everything!).
        {
            let mut c = hub.setting_cache.lock().unwrap();
            let seq = hub.model.read().await.setting_seq("told.k1").unwrap();
            assert_eq!(c.get("told.k1", seq).as_deref(), Some("{\"text\":\"hi\"}"));
        }

        // Update and clear a lean-full key: PolicyState fast-path must reflect both immediately.
        hub.commit_many(&[
            json!({"$":"SettingSet","key":"board.b1","value":"{\"title\":\"A2\"}","at":5000}),
            json!({"$":"SettingSet","key":"board.b2","value":"","at":5001}),
        ]).await.unwrap();
        let b2 = hub.settings_with_prefix("board.").await;
        assert_eq!(b2.len(), 1);
        assert_eq!(b2.get("board.b1").map(String::as_str), Some("{\"title\":\"A2\"}"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn disk_model_page_tail_recent_msg_never_blocks_model_write() {
        let dir = crate::plat::tmp::dir("hub-disk-model-lockfree");
        let cfg = || Cfg {
            home: dir.to_path_buf(),
            version: "0.17.1".into(),
            commit: "c".into(),
            listen: "127.0.0.1:0".into(),
            os: "linux".into(),
            arch: "x64".into(),
        };
        {
            let hub = Hub::start(cfg(), Arc::new(Canned { reply: json!({}) })).await.unwrap();
            let mut evs = vec![
                json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp/p","at":1}),
                json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
            ];
            for i in 0..500u64 {
                evs.push(json!({"$":"MessagePosted","thread":"t1","msg":format!("m{i}"),"role":if i % 2 == 0 { "user" } else { "assistant" },"text":format!("message body {i}"),"at":10 + i}));
            }
            hub.commit_many(&evs).await.unwrap();
            let snap = { hub.model.read().await.prepare_save(hub.store.len()).unwrap().unwrap() };
            assert!(snap.write(&hub.store).unwrap());
        }
        // Reload Hub so Model is backed by DiskModel (ckpt/model.bin).
        let hub = Hub::start(cfg(), Arc::new(Canned { reply: json!({}) })).await.unwrap();
        // Append a small in-memory delta on top of DiskModel.
        hub.commit_many(&[
            json!({"$":"MessagePosted","thread":"t1","msg":"m-delta","role":"user","text":"delta msg","at":600}),
        ]).await.unwrap();

        // 1. Exact parity between lock-free Hub::{page,tail,has_recent_message} and direct Model methods.
        let p_hub = hub.page("t1", 0, 32).await.unwrap();
        let p_dir = { let m = hub.model().await; m.page(&hub.store, "t1", 0, 32).unwrap() };
        assert_eq!(p_hub.ids, p_dir.ids);
        assert_eq!(p_hub.below, p_dir.below);
        assert_eq!(p_hub.above, p_dir.above);
        assert_eq!(p_hub.rows.len(), p_dir.rows.len());

        let t_hub = hub.tail("t1", 40).await;
        let t_dir = { let m = hub.model().await; m.tail(&hub.store, "t1", 40) };
        assert_eq!(t_hub.len(), t_dir.len());
        for (a, b) in t_hub.iter().zip(t_dir.iter()) {
            assert_eq!(a.seq, b.seq);
            assert_eq!(a.id, b.id);
        }

        assert!(hub.has_recent_message("t1", "m-delta").await);
        assert!(hub.has_recent_message("t1", "m490").await);
        assert!(!hub.has_recent_message("t1", "m-nonexistent").await);

        // 2. Measure concurrent model.write() wait latency while page/tail/has_recent_message resolve DiskModel preads.
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_r = stop.clone();
        let hub_r = hub.clone();
        let reader = tokio::spawn(async move {
            let mut ops = 0u64;
            while !stop_r.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = hub_r.page("t1", 0, 32).await.unwrap();
                let _ = hub_r.tail("t1", 40).await;
                let _ = hub_r.has_recent_message("t1", "m490").await;
                ops += 1;
            }
            ops
        });
        let mut max_write_wait = std::time::Duration::ZERO;
        let mut total_write_wait = std::time::Duration::ZERO;
        let writes = 60u32;
        for _ in 0..writes {
            let t0 = std::time::Instant::now();
            let _w = hub.model.write().await;
            let d = t0.elapsed();
            if d > max_write_wait { max_write_wait = d; }
            total_write_wait += d;
            drop(_w);
            tokio::task::yield_now().await;
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let ops = reader.await.unwrap();
        let max_ms = max_write_wait.as_secs_f64() * 1000.0;
        let avg_ms = total_write_wait.as_secs_f64() * 1000.0 / writes as f64;
        eprintln!(
            "MODEL_DISK_LOCKFREE_BENCH: reader_cycles={ops} model_write_avg={avg_ms:.3}ms model_write_max={max_ms:.3}ms"
        );
        assert!(max_ms < 25.0, "model.write() wait spiked to {max_ms:.2}ms during DiskModel page/tail/has_recent_message");
    }

    #[tokio::test]
    async fn hub_hardening_poison_recovery_far_reads_cleanup_and_setting_cache_bytes() {
        // 1. SettingCache overwrite accounting never leaks key length into self.bytes
        let mut sc = SettingCache::default();
        let k = "a".repeat(128);
        let v1 = "v".repeat(256);
        let v2 = "w".repeat(256);
        sc.put(k.clone(), 1, v1);
        let b1 = sc.bytes;
        for seq in 2..=50u32 {
            sc.put(k.clone(), seq, v2.clone());
        }
        assert_eq!(sc.bytes, b1, "repeated overwrites of same-size value must keep exact byte accounting");
        assert_eq!(sc.get(&k, 50).as_deref(), Some(v2.as_str()));

        // 2. Poisoned mutex recovery: poisoning extra_info/outboxes/live never panics callers
        let dir = crate::plat::tmp::dir("hub-poison-recover");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.17.1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::present::NotPorted),
        ).await.unwrap();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = hub.extra_info.lock().unwrap();
            panic!("simulate panic while holding extra_info");
        }));
        assert!(hub.extra_info.is_poisoned());
        assert!(hub.set_info("test.recovered", "ok").await);
        assert_eq!(hub.info_now()["test.recovered"], "ok");

        // 3. detach cleans up FAR_READS for that client without wiping other clients
        {
            let mut g = lock_or_recover(&FAR_READS);
            g.insert((99001, "1".into()), ("git.diff".into(), "v1".into(), json!({})));
            g.insert((99002, "1".into()), ("git.diff".into(), "v2".into(), json!({})));
        }
        hub.detach(99001);
        {
            let mut g = lock_or_recover(&FAR_READS);
            assert!(!g.contains_key(&(99001, "1".into())), "detached client's FAR_READS must be removed");
            assert!(g.remove(&(99002, "1".into())).is_some(), "other client's FAR_READS must stay intact");
        }

        // 4. Absent presenter skips fold() on commit, live_delta, live_end, set_info
        hub.live_delta("t1", "hello ").await.unwrap();
        hub.live_delta("t1", "world").await.unwrap();
        assert_eq!(hub.live_text("t1"), "hello world");
        hub.live_end("t1").await.unwrap();
        assert_eq!(hub.live_text("t1"), "");
    }

    #[tokio::test]
    async fn hub_hotpath_rpc_http_push_and_live_delta_bench() {
        struct DummyRpc(&'static [&'static str]);
        impl crate::api::RpcHandler for DummyRpc {
            fn methods(&self) -> &'static [&'static str] { self.0 }
            fn call<'a>(&'a self, _h: &'a Arc<Hub>, _c: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
                let id = id.clone();
                Box::pin(async move { vec![json!({"t":"reply","id":id,"ok":true})] })
            }
        }
        struct DummyHttp(&'static [&'static str]);
        impl crate::api::HttpHandler for DummyHttp {
            fn routes(&self) -> &'static [&'static str] { self.0 }
            fn call<'a>(&'a self, _h: &'a Arc<Hub>, _r: &'a crate::auth::Req) -> crate::api::Fut<'a, crate::api::HttpReply> {
                Box::pin(async { crate::api::HttpReply::text("200 OK", "ok") })
            }
        }
        let dir = crate::plat::tmp::dir("hub-hotpath-bench");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.17.1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::present::NotPorted),
        ).await.unwrap();
        hub.register_rpc(Arc::new(DummyRpc(&["a.1", "a.2", "a.3", "a.4", "a.5", "b.1", "b.2", "b.3", "target.rpc"])));
        hub.register_http(Arc::new(DummyHttp(&["/api", "/api/v1", "/files", "/far/rpc", "/auth/pair"])));

        // Verify exact + prefix matching semantics of zero-alloc http_for
        assert!(hub.http_for("/api/v1/items").is_some());
        assert!(hub.http_for("/api").is_some());
        assert!(hub.http_for("/api2/items").is_none());
        assert!(hub.rpc_for("target.rpc").is_some());
        assert!(hub.rpc_for("missing.rpc").is_none());

        let t0 = std::time::Instant::now();
        for _ in 0..10_000 {
            assert!(hub.rpc_for("target.rpc").is_some());
            assert!(hub.http_for("/api/v1/items").is_some());
        }
        let dispatch_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = std::time::Instant::now();
        for _ in 0..5_000 {
            hub.live_delta("t-stream", "tok ").await.unwrap();
        }
        hub.live_end("t-stream").await.unwrap();
        let stream_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let frame = json!({"t":"info","info":{"k":"v"}});
        let t2 = std::time::Instant::now();
        for _ in 0..10_000 {
            hub.push_all(&frame);
        }
        let push_empty_ms = t2.elapsed().as_secs_f64() * 1000.0;

        eprintln!(
            "HUB_HOTPATH_BENCH: 10k_rpc+http={dispatch_ms:.2}ms 5k_live_delta={stream_ms:.2}ms 10k_push_all_empty={push_empty_ms:.2}ms"
        );
    }
}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
impl Hub {
    pub(crate) fn census(&self, meter: &crate::memory_meter::Run) {
        *self.setting_cache.lock().unwrap() = Default::default();
        meter.sample("without_settings");
    }
}
