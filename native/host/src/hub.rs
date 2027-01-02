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

/// The mean of the log's write times (µs, 0: none yet) with one more: it joins by a quarter, and a long one counts as 100 ms at most, so the mean is itself again a few writes later.
pub(crate) fn write_mean(mean: u64, took: u64) -> u64 { let t = took.clamp(1, 100_000); if mean == 0 { t } else { ((3 * mean + t) / 4).max(1) } }

/// When a line of the log was written (`at`), without parsing it. A quote inside a text is escaped in the line, so no text is taken for it.
pub fn at_of(line: &str) -> Option<u64> {
    let r = &line[line.rfind("\"at\":")? + 5..];
    r[..r.bytes().take_while(u8::is_ascii_digit).count()].parse().ok()
}
/// The log as a start found it: how many lines, and when the last of them was written (seconds; 0 when none says)
#[derive(Clone, Copy, Debug, Default)] pub struct Found { pub lines: usize, pub at: u64 }
impl Found {
    fn of(store: &Store) -> Found {
        let (lines, now) = (store.len(), now_ms() / 1000);
        // the newest of the last lines: a record of another machine may carry an older time, or one ahead of this clock
        let at = store.range(lines.saturating_sub(64), lines).unwrap_or_default().iter()
            .filter_map(|l| at_of(l)).filter(|at| *at <= now).max().unwrap_or(0);
        Found { lines, at }
    }
}
pub struct Hub {
    /// the log as this start found it
    pub found: Found,
    pub(crate) reviews: std::sync::Mutex<crate::files::kicad::review_focus::Reviews>,
    pub cfg: Cfg, pub auth: Auth, pub epoch: String, pub presenter: Arc<dyn Presenter>,
    pub(crate) ask_index: std::sync::Mutex<crate::data::AskIndex>,
    pub(crate) previews_kept: std::sync::Mutex<crate::data::previewfile::Kept>,
    pub store: Store, pub model: RwLock<Model>, gen: AtomicU64, pub changed: broadcast::Sender<u64>, pub frames: broadcast::Sender<Value>, pub native_key: String,
    commits: tokio::sync::mpsc::UnboundedSender<Commit>,
    rpc: std::sync::RwLock<std::collections::HashMap<&'static str, Arc<dyn RpcHandler>>>, http: std::sync::RwLock<Vec<(&'static str, Arc<dyn HttpHandler>)>>,
    pub(crate) quiet: Arc<crate::net::quiet::Wake>,
    observers: std::sync::RwLock<Vec<Arc<dyn Observer>>>, transforms: std::sync::RwLock<Vec<Arc<dyn Transform>>>, far: std::sync::OnceLock<Arc<dyn FarView>>, far_router: std::sync::OnceLock<Arc<dyn crate::api::FarRouter>>, far_mcp: std::sync::OnceLock<Arc<dyn crate::api::FarMcp>>, mirror_feed: std::sync::OnceLock<Arc<dyn crate::api::MirrorFeed>>, mirror_gate: tokio::sync::Mutex<()>, mirrors: crate::mirror::Mirrors, rebuild_run: tokio::sync::Mutex<()>, rebuild_again: std::sync::atomic::AtomicBool, pairing: std::sync::OnceLock<Arc<dyn Pairing>>, auth_route: std::sync::OnceLock<Arc<dyn AuthRoute>>,
    live: std::sync::Mutex<std::collections::HashMap<String, String>>,
    /// The finished paragraphs of the replies being written, for the views and subscriptions that ask (paras.rs).
    pub(crate) paras: crate::paras::Paras,
    /// Whose turn each bot's conversation is in, as far as it was read (data/mod.rs `bot_turn_before`): only what came since is read again.
    pub(crate) turns: std::sync::Mutex<std::collections::HashMap<String, (usize, crate::present::thread::Turnk)>>,
    /// The person's messages on their way into a thread (agents/mod.rs `deliver_k`): taken by the hub, not yet logged by the thread's agent, which
    /// logs a message only when it takes it (after an account check, behind a turn). Shown at the end of the thread meanwhile (present/thread.rs).
    incoming: std::sync::Mutex<std::collections::HashMap<String, Vec<(String, String, u64)>>>,
    /// The threads whose agent compacts its conversation now: their "Working" row says so. Memory only, and never past the turn or the process.
    compacts: std::sync::Mutex<std::collections::HashSet<String>>,
    pub(crate) schedule_changed: Arc<crate::bots::routines::ScheduleChanged>,
    pub window_bin: std::sync::OnceLock<PathBuf>,
    /// The hub's one account manager (settings/accounts_hub.rs `manager`): opened by whichever needs it first, the agents' recovery or settings::start, so neither waits on the other.
    pub voice_service: std::sync::OnceLock<Arc<crate::voice::session::Voice>>,
    pub accounts: std::sync::OnceLock<Arc<crate::settings::accounts_io::Accounts>>,
    /// what each account had used over time (settings/usage_history.rs)
    pub usage_history: std::sync::OnceLock<Arc<crate::settings::usage_history::Book>>,
    /// This hub's agent manager (agents/mod.rs sets it once its world is loaded), for what reads the world with only the hub in hand.
    pub agents: std::sync::OnceLock<std::sync::Weak<crate::agents::Agents>>,
    /// Active foreground client views (`desk.look`), shared with `settings::alerts` and the mailroom.
    pub desks: Arc<crate::settings::alerts::Desks>,
    /// Per-hub home-move runtime state (transfer state, warnings, held messages, import dedup, preflight cache, ownership mutex).
    pub home_move: crate::net::homemove::MoveRuntime,
    /// Closed while the program starts: what linked machines ask of agents and bots waits for it (net/startgate.rs).
    pub start_gate: crate::net::startgate::Gate,
    me: std::sync::OnceLock<std::sync::Weak<Hub>>,
    outboxes: std::sync::Mutex<std::collections::HashMap<u64, Slot>>, outbox_max: std::sync::atomic::AtomicUsize, signal_seq: AtomicU64,
    /// What a window that shows a room hears while bots are woken (wire/gather.rs).
    pub news: crate::wire::gather::News,
    /// How long a write to the log takes lately, its disk sync included, in µs (a moving mean of the last few; 0 before the first): `write_us`.
    write_us: AtomicU64,
    /// Where the messages with a client id were posted (data/posted.rs).
    pub(crate) posted: crate::data::posted::Posted,
    /// Tests: every write fails, as on a full disk.
    #[cfg(test)] pub(crate) fail_writes: std::sync::atomic::AtomicBool,
    id_alloc: AtomicU64, view_bump: AtomicU64, need_resync: std::sync::atomic::AtomicBool, tailnet: std::sync::atomic::AtomicBool, extra_info: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
    info_gen: AtomicU64, enrich_info_gen: AtomicU64, info_cache: std::sync::Mutex<Option<(u64, u64, Arc<Value>)>>, enrich_info_cache: std::sync::Mutex<Option<(u64, Arc<Value>)>>,
    /// Two-generation bounded `(key -> (seq, value))` cache for `setting` / `settings_batch`; validated against `Model`'s monotonic `seq` on every lookup.
    setting_cache: std::sync::Mutex<SettingCache>,
    /// Per-hub memoized state for `settings::driver::returns()` so steady-state 30s ticks with
    /// expired `account.limit.*` holds (`reset > 0`) do 0 `store.get_many` disk reads.
    pub(crate) returns_memo: std::sync::Mutex<Option<crate::settings::driver::ReturnsMemo>>,
    /// Latest `"Claude stream"` `allowance.claude` JSON accepted for commit by this hub,
    /// used to deduplicate concurrent Claude actor streams across threads and fresh turns.
    pub(crate) claude_stream_allowance: std::sync::Mutex<Option<String>>,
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
#[derive(Clone)]
pub enum Out { Value(Value), Raw(Vec<u8>), /// end the connection (its device was revoked)
    Close }

/// The most bytes a client's outbox may hold unread. A client that stops reading is dropped (it reconnects and resumes
/// from its cursor) rather than growing the hub without limit; droppable frames (terminal output, plots) are skipped once
/// the outbox is half full, so frames that must arrive keep their room.
/// One big frame at a time (over an eighth of it: a board's model, up to some 12 MB) has a place of its own beside these bytes, so what comes
/// after it still fits. A client's outbox holds at most OUTBOX_MAX and one such frame. Up to where a frame did not fit without it (the client was
/// ended there) every frame gets the answer it always got.
pub const OUTBOX_MAX: usize = 8 << 20;
struct Slot { tx: tokio::sync::mpsc::UnboundedSender<(Out, usize)>, pending: Arc<std::sync::atomic::AtomicUsize>, read: Arc<Reading>, term: crate::term::frame::Form }
impl Drop for Slot { fn drop(&mut self) { self.read.room.notify_waiters() } }
/// Whether an outbox's place for one big frame is taken, whether the client has been behind (a frame did not fit beside the others), and the word
/// to who waits for room in it (`room_for_view`).
#[derive(Default)] struct Reading { big: std::sync::atomic::AtomicBool, behind: std::sync::atomic::AtomicBool, room: tokio::sync::Notify }
/// The size a frame is queued with when it lies in the big one's place: none of the budget's bytes are its.
const BIG: usize = usize::MAX;
/// How long the hub's start waits for its projects' folders, all of them together.
const FOLDERS_AT_START: std::time::Duration = std::time::Duration::from_secs(2);
/// Where a frame of `n` bytes goes: Some(the size it is queued with), or None (no room). Called under the outboxes' lock: only the reader changes
/// them meanwhile, and it only makes room.
impl Slot {
    fn now(&self) -> (usize, bool) { (self.pending.load(Relaxed), self.read.big.load(Relaxed)) }
    fn budget(&self, n: usize) -> Option<usize> { self.pending.fetch_add(n, Relaxed); Some(n) }
    fn big(&self) -> Option<usize> { self.read.big.store(true, Relaxed); Some(BIG) }
    /// One that must arrive. None: the client is too slow, it is dropped.
    fn must(&self, n: usize, max: usize) -> Option<usize> {
        let (held, big) = self.now();
        if held + n <= max { return self.budget(n) }
        if big || (held > 0 && n <= max / 8) { return None }
        if held > 0 { self.read.behind.store(true, Relaxed) }
        self.big()
    }
    fn takes_droppable(&self, n: usize, max: usize) -> bool { let (held, big) = self.now(); !big && (held == 0 || held + n <= max / 2) }
    /// One that may be skipped: to an outbox half full at most, or an empty one.
    fn may(&self, n: usize, max: usize) -> Option<usize> { if !self.takes_droppable(n, max) { None } else if n > max { self.big() } else { self.budget(n) } }
    /// A view's. None: later. A client that has been behind keeps half the budget for the frames that must arrive.
    fn view(&self, n: usize, max: usize) -> Option<usize> {
        let (held, big) = self.now();
        if !self.read.behind.load(Relaxed) {
            if !big && held + n <= max { return self.budget(n) }
            if !big && held == 0 { return self.big() }
            self.read.behind.store(true, Relaxed);
        }
        if n <= max && (held == 0 || held + n <= max / 2) { self.budget(n) } else if n > max / 8 && !big { self.big() } else { None }
    }
}
/// What became of a view's frame (`push_view`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Pushed { Sent, /// not queued: no room until the client has read (`room_for_view`)
    Later, Gone }
/// What a connection loop reads: the frames pushed to it. Reading one gives its bytes back to the budget.
pub struct Outbox { rx: tokio::sync::mpsc::UnboundedReceiver<(Out, usize)>, pending: Arc<std::sync::atomic::AtomicUsize>, read: Arc<Reading> }
impl Outbox {
    fn took(&self, n: usize) { if n == BIG { self.read.big.store(false, Relaxed) } else { self.pending.fetch_sub(n, Relaxed); } self.read.room.notify_waiters() }
    pub async fn recv(&mut self) -> Option<Out> { let (o, n) = self.rx.recv().await?; self.took(n); Some(o) }
    /// Without waiting (tests, drains): Err(Empty) when nothing is queued, Err(Disconnected) when the client was dropped and the queue is empty.
    pub fn try_recv(&mut self) -> Result<Out, tokio::sync::mpsc::error::TryRecvError> { let (o, n) = self.rx.try_recv()?; self.took(n); Ok(o) }
}
/// SignalRevision.affects: only activity lines and assistant/system messages leave the signal inputs alone; every other event,
/// including one this hub does not know, counts.
/// Setting.wire_blank: what clients get blank on the wire.
pub fn wire_blank(key: &str) -> bool { key == crate::push::BOOK || key.starts_with("launch.input.") || key.starts_with("fallback.input.") || key.starts_with("ride.") || key.starts_with(crate::agents::first::PREFIX) }

pub fn signal_affects(e: &Value) -> bool {
    match e["$"].as_str() { Some("ActivityLogged") => false, Some("MessagePosted") => !matches!(e["role"].as_str(), Some("assistant") | Some("system")), _ => true }
}

/// A cheap size of a frame (its strings, numbers and structure), without encoding it.
pub fn frame_bytes(v: &Value) -> usize {
    match v { Value::Null | Value::Bool(_) => 4, Value::Number(_) => 8, Value::String(s) => s.len() + 2,
        Value::Array(a) => 2 + a.iter().map(|x| frame_bytes(x) + 1).sum::<usize>(), Value::Object(o) => 2 + o.iter().map(|(k, x)| k.len() + 3 + frame_bytes(x)).sum::<usize>() }
}

/// Single-pass computation of `(frame_bytes(v), crate::json_budget::weight(v))` so `session::demote`
/// never walks `old.body` twice.
pub fn frame_bytes_and_weight(v: &Value) -> (usize, usize) {
    fn walk(v: &Value) -> (usize, usize) {
        use std::mem::size_of;
        match v {
            Value::Null | Value::Bool(_) => (4, 0),
            Value::Number(_) => (8, 8),
            Value::String(s) => (s.len() + 2, s.capacity()),
            Value::Array(a) => {
                let mut fb = 2usize;
                let mut ch = size_of::<Value>() * a.capacity();
                for x in a {
                    let (xf, xc) = walk(x);
                    fb += xf + 1;
                    ch += xc;
                }
                (fb, ch)
            }
            Value::Object(o) => {
                let mut fb = 2usize;
                let mut ch = 0usize;
                let overhead = 2 * (size_of::<Value>() + size_of::<String>());
                for (k, x) in o {
                    let (xf, xc) = walk(x);
                    fb += k.len() + 3 + xf;
                    ch += overhead + k.capacity() + xc;
                }
                (fb, ch)
            }
        }
    }
    let (fb, ch) = walk(v);
    (fb, std::mem::size_of::<Value>() + ch)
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
    /// What the picture shows (`session::target_key`): the window offers the last picture of the place it goes to.
    pub target: u64,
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
    pub project_page: Option<Arc<crate::present::screen::DeferredProjectPage>>,
    pub usage: Option<(u64, Arc<Value>)>,
    pub window: Option<Arc<Value>>,
    pub thread_parts: Option<crate::present::thread::DeferredThreadParts>,
    pub enrich: Option<Arc<crate::session::EnrichPayload>>,
    pub room_posts: Option<crate::bots::DeferredRoomPosts>,
}

pub struct Conn { pub local_view_socket: bool, pub sent: Vec<SentBody>, pub client: u64, pub gen: String, pub view_id: String, pub target: Value, pub cbor: bool, pub lastrev: u64 }
impl Conn {
    /// Who asks, for a request that runs beside the connection.
    pub fn asker(&self) -> Conn { Conn { local_view_socket: self.local_view_socket, sent: vec![], client: self.client, gen: self.gen.clone(), view_id: self.view_id.clone(), target: self.target.clone(), cbor: self.cbor, lastrev: self.lastrev } }
}

pub fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }
pub fn limits() -> Value { json!({"replyBytes":262144,"entries":32,"recent":24,"searchResults":25,"searchCandidates":128,"chunkBytes":65536}) }
pub fn capabilities() -> Value { json!({"version":1,"views":{"version":1,"websocketQuery":"view=1","renderers":["mobile"],"compatibility":"explicit-only"},"data":{"proto":"data/1","features":crate::data::FEATURES}}) }
pub fn error(id: &Value, code: &str) -> Value { json!({"t":"reply","id":id,"ok":false,"error":{"code":code,"retryable":false,"compatibilityRequired":false}}) }


impl Hub {
    pub async fn start(cfg: Cfg, presenter: Arc<dyn Presenter>) -> Result<Arc<Hub>> {
        #[cfg(test)]
        crate::proc::enable_test_mode();
        let store = Store::open_journaled(&cfg.home.join("events.jsonl"))?;
        let found = Found::of(&store); // before this start writes anything of its own
        crate::startup::mark("store indexed");
        crate::prefold::take(&store);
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
        let hub = Arc::new(Hub { found, cfg, auth, epoch, presenter, ask_index: Default::default(), previews_kept: Default::default(), store: store.clone(), commits: ctx, model: RwLock::new(model), gen: AtomicU64::new(1), changed: tx, frames: ftx, native_key: { let mut b = [0u8; 16]; let _ = crate::plat::fs::random(&mut b); hex::encode(b) },
            write_us: AtomicU64::new(0), posted: crate::data::posted::Posted::new(store.len()), #[cfg(test)] fail_writes: Default::default(),
            paras: Default::default(), turns: Default::default(), news: Default::default(),
            compacts: Default::default(), schedule_changed: Default::default(),
            start_gate: Default::default(), quiet: Default::default(), agents: Default::default(), rpc: Default::default(), mirrors: Default::default(), http: Default::default(), observers: Default::default(), transforms: Default::default(), far: Default::default(), far_router: Default::default(), far_mcp: Default::default(), mirror_feed: Default::default(), mirror_gate: Default::default(), rebuild_run: Default::default(), rebuild_again: Default::default(), pairing: Default::default(), auth_route: Default::default(), outbox_max: std::sync::atomic::AtomicUsize::new(OUTBOX_MAX), signal_seq: AtomicU64::new(store.len() as u64), id_alloc: AtomicU64::new(0), view_bump: AtomicU64::new(0), need_resync: Default::default(), tailnet: Default::default(), extra_info: Default::default(), info_gen: AtomicU64::new(0), enrich_info_gen: AtomicU64::new(0), info_cache: Default::default(), enrich_info_cache: Default::default(), setting_cache: Default::default(), returns_memo: Default::default(), claude_stream_allowance: Default::default(), live: Default::default(), incoming: Default::default(), window_bin: Default::default(), accounts: Default::default(), usage_history: Default::default(), voice_service: Default::default(), desks: crate::settings::alerts::Desks::new(), home_move: Default::default(), me: Default::default(), outboxes: Default::default(), reviews: Default::default() });
        let _ = hub.me.set(Arc::downgrade(&hub)); crate::data::posted::Posted::open(&hub);
        // housekeeping that cannot be written (a full disk) must not stop a hub that can still serve what it has
        if let Err(e) = hub.bootstrap() { crate::guard::degraded("log writes", &format!("{e:#}")); }
        hub.signal_seq.store(hub.store.len() as u64, Relaxed); // start-up housekeeping counts: a restart is a new signal
        crate::startup::mark("bootstrapped");
        hub.fold_log().await?;
        crate::startup::mark("presenter folded");
        tokio::spawn(Hub::writer(hub.clone(), crx));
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
        // projects whose root folder is gone: " <id> <id> ". All are asked at once and waited for together: the hub starts without a folder that does not answer
        // (its drive is gone), and what was last known of it stays
        let current = match self.model.try_read() { Ok(m) => Some(m.setting_seq("projects.missing").and_then(|s| s.checked_sub(1)).and_then(|i| self.store.get(i as usize).ok()).and_then(|l| serde_json::from_str::<Value>(&l).ok()).and_then(|v| v["value"].as_str().map(str::to_string)).unwrap_or_default()), Err(_) => None };
        let missing = { let m = self.model.try_read().map_err(|_| anyhow::anyhow!("model busy at start"))?;
            let ask = |root: &str, most| crate::files::reach::ask_here(root, most); let was = current.as_deref().unwrap_or("");
            let known: Vec<_> = m.projects.iter().filter(|(_, p)| !p.removed && !p.root.is_empty()).collect();
            for (_, p) in &known { let _ = ask(&p.root, std::time::Duration::ZERO); }
            let mut ids: Vec<&String> = known.into_iter().filter(|(i, p)| match ask(&p.root, FOLDERS_AT_START) { Ok(there) => !there, Err(_) => was.split(' ').any(|w| w == i.as_str()) }).map(|(i, _)| i).collect(); ids.sort();
            if ids.is_empty() { String::new() } else { format!(" {} ", ids.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")) } };
        let current = current.unwrap_or_else(|| missing.clone());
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
    const ENRICH_INFO_KEYS: [&'static str; 10] = [
        "alwayson",
        "enterprise",
        "signin.summary",
        "signin.there",
        "home.move",
        "home.preflight",
        "home.reclaim",
        "home.switch",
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
            "telemetry.channel":"release","telemetry.id":"","telemetry.live":"","version":c.version,"os":c.os,"arch":c.arch,"home":c.home.to_string_lossy(),
            "listen":c.listen,"models":crate::settings::models::info(),"models.all":crate::settings::models::all(),"machines":"","bots.remote":"[]","tailnet":"off","update":"package","tailscale":"off",
            "freecad":"","kicad.cli":"","kicad.fork":"","kicad.commit":"","kicad.status":"checking","kicad.source":"path","kicad.version":"",
            "kicad.api":"0","kicad.caps":"","kicad.why":"","kicad.min":"10.99.0-bp.4","kicad.can_install":"","kicad.ipc.servers":"",
            "browser.engine.live":"","browser.engine.err":""}) else { return Value::Null };
        crate::wire::side_by_side_info(&mut o);
        for (k, v) in lock_or_recover(&self.extra_info).iter() { o.insert(k.clone(), json!(v)); }
        Value::Object(o)
    }

    pub(crate) const INFO_VALUE_BYTES: usize = 64 * 1024;
    /// Hub info a module publishes (a terminal's state, a browser engine's...): joining clients get it through `info()`, every
    /// client now connected gets {"t":"info","info":{key:value}}; an empty value removes the key (the frame carries ""). The map is
    /// bounded (256 keys, key 128 bytes, value 64 KiB): a key past the bound is refused (false), one that exists can still change.
    pub async fn set_info(&self, key: &str, value: &str) -> bool {
        if key.is_empty() || key.len() > 128 || value.len() > Self::INFO_VALUE_BYTES { return false }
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
    /// Only the writer calls it.
    fn wrote(&self, took: std::time::Duration) { self.write_us.store(write_mean(self.write_us.load(Relaxed), took.as_micros() as u64), Relaxed) }
    pub fn write_us(&self) -> u64 { self.write_us.load(Relaxed) }
    pub fn signal_seq(&self) -> u64 { self.signal_seq.load(Relaxed) }

    /// The whole log, as the frames a client's join receives, into the presenter.
    async fn fold_log(&self) -> Result<()> {
        if !self.presenter.wants_log() { return Ok(()) }
        let total = self.store.len().min(std::env::var("BACKPLANE_FOLD_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX)); // dev: fold only the first N events
        let chunk = |a: usize| async move { self.store.range(a, a + 200).map(|ls| ls.iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect::<Vec<Value>>()) };
        let first: Vec<Value> = chunk(0).await?;
        // version "": the JS hub's mobile pictures carry no hub version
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
    #[cfg(test)]
    pub async fn resync_presenter(&self) { let _g = self.mirror_gate.lock().await; self.resync_held().await }
    /// (the caller holds the mirror gate)
    async fn resync_held(&self) {
        self.need_resync.store(true, Relaxed);
        let (done, rx) = tokio::sync::oneshot::channel();
        if self.commits.send(Commit { events: vec![], raw: vec![], done }).is_ok() { let _ = rx.await; }
        // the presenter lost the mirrors (net lane): give them back. The shown ones (`mirrors`) stay until each is replaced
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
    /// `commit_many` for one who does not wait: the events have their place in the writer's queue when this returns (it has no bound, so this never waits
    /// either). A write that fails is told to nobody but the transforms, and nothing is said when the hub is stopping.
    pub fn commit_later(&self, mut events: Vec<Value>) {
        crate::settings::mask::events(&mut events);
        let _ = self.commits.send(Commit { events, raw: vec![], done: tokio::sync::oneshot::channel().0 });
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
            let store = hub.store.clone(); let h = hub.clone();
            let wrote = tokio::task::spawn_blocking(move || {
                prof!("io.append");
                let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
                #[cfg(test)] if h.fail_writes.load(Relaxed) { return (lines, Err(anyhow::anyhow!("no space left (a test's)"))) }
                let t0 = std::time::Instant::now(); let res = store.append_many(&refs); h.wrote(t0.elapsed());
                (lines, res)
            }).await;
            match wrote {
                Ok((lines, Ok(first_idx))) => {
                    { let mut m = prof_lock!("model.write", hub.model.write().await); prof!("commit.model_apply"); for (i, l) in lines.iter().enumerate() { m.apply_line((first_idx + i + 1) as u32, l); } m.settle(&hub.store); let mut seq = first_idx as u64 + 1; for c in &batch { hub.paras.committed(seq, &c.events); seq += c.events.len() as u64; hub.compacts_committed(&c.events) } }
                    let mut all: Vec<Value> = Vec::with_capacity(total_events);
                    let mut waiters: Vec<(usize, tokio::sync::oneshot::Sender<Result<u64>>)> = Vec::with_capacity(batch.len());
                    for c in batch {
                        waiters.push((c.events.len(), c.done));
                        all.extend(c.events);
                    }
                    hub.quiet.committed(&all);
                    { prof!("commit.observers"); let obs: Vec<Arc<dyn Observer>> = read_or_recover(&hub.observers).clone(); for o in obs { let first = (first_idx + 1) as u32; let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| o.committed(&hub, &all, first))); } }
                    let affects_signal = all.iter().any(signal_affects); let posts = crate::wire::gather::posts(&all);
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
                    let n = hub.store.len() as u64; if affects_signal { hub.signal_seq.store(n, Relaxed); } if posts { hub.news.post(n) } let _ = hub.changed.send(n);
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
        self.present_mirror(events).await
    }
    /// Mirrored events to the presenter's helper alone, when there is one.
    pub async fn present_mirror(&self, events: &[Value]) {
        if !self.presenter.absent() {
            let _ = self.presenter.fold(&json!({"t":"changes","items":events,"now":now_ms()})).await;
        }
    }
    pub fn register_http(&self, h: Arc<dyn HttpHandler>) { let mut v = write_or_recover(&self.http); for r in h.routes() { v.retain(|(n, _)| n != r); v.push((r, h.clone())) } }
    /// Every registered HTTP route prefix (the public door's test walks them all).
    #[cfg(test)]
    pub fn http_routes(&self) -> Vec<&'static str> { read_or_recover(&self.http).iter().map(|(p, _)| *p).collect() }
    pub fn rpc_for(&self, method: &str) -> Option<Arc<dyn RpcHandler>> { read_or_recover(&self.rpc).get(method).cloned() }
    pub fn http_for(&self, route: &str) -> Option<Arc<dyn HttpHandler>> { read_or_recover(&self.http).iter().filter(|(p, _)| route == *p || route.strip_prefix(*p).is_some_and(|rest| rest.starts_with('/'))).max_by_key(|(p, _)| p.len()).map(|(_, h)| h.clone()) }
    pub fn arc(&self) -> Arc<Hub> { self.me.get().and_then(|w| w.upgrade()).expect("hub is alive") }
    /// Send an unsolicited frame (a plot, a notice) to one connection; false when it has gone.
    pub fn push(&self, client: u64, frame: Value) -> bool { let n = frame_bytes(&frame); self.enqueue(client, Out::Value(frame), n, false) }
    /// A frame that may be skipped: false (and nothing queued) when the client's outbox is more than half full or it has gone. `bytes` is its size.
    #[cfg(test)]
    pub fn push_budgeted(&self, client: u64, frame: Value, bytes: usize) -> bool { self.enqueue(client, Out::Value(frame), bytes, true) }
    /// Whether a droppable frame of `bytes` would be taken now (as `enqueue` decides it); None: the client has gone.
    pub fn has_room(&self, client: u64, bytes: usize) -> Option<bool> {
        let max = self.outbox_max.load(Relaxed);
        lock_or_recover(&self.outboxes).get(&client).map(|s| s.takes_droppable(bytes, max))
    }
    /// Whether the client reads terminal output as numbers (the form of a client that says nothing); None: it has gone.
    pub fn term_numbers(&self, client: u64) -> Option<bool> {
        use crate::term::frame::Form;
        lock_or_recover(&self.outboxes).get(&client).map(|s| matches!(s.term, Form::Numbers | Form::Packed { text: false, .. }))
    }
    /// A terminal's frame to one connection, in the form it takes. `budget`: droppable, as `push_budgeted`, and its size there.
    pub fn push_term(&self, client: u64, f: &mut crate::term::frame::Frame, budget: Option<usize>) -> bool {
        if budget.is_some_and(|n| self.has_room(client, n) != Some(true)) { return false } // not built for one that cannot take it
        let Some(form) = lock_or_recover(&self.outboxes).get(&client).map(|s| s.term) else { return false };
        self.enqueue(client, f.out(form), budget.unwrap_or_else(|| f.counts()), budget.is_some())
    }
    /// ... to every connection (one too slow to take it is dropped, as `push_all`).
    pub fn push_term_all(&self, f: &mut crate::term::frame::Frame) { for c in self.clients() { self.push_term(c, f, None); } }
    /// A droppable frame to every connection that has room (terminal output...): skipped, never dropping a client. Returns how many took it.
    #[cfg(test)]
    pub fn push_all_budgeted(&self, frame: &Value, bytes: usize) -> usize {
        let max = self.outbox_max.load(Relaxed);
        let m = lock_or_recover(&self.outboxes);
        let mut sent = 0usize;
        for s in m.values() {
            let Some(size) = s.may(bytes, max) else { continue };
            if s.tx.send((Out::Value(frame.clone()), size)).is_ok() { sent += 1; }
        }
        sent
    }
    /// The ids of the connections with an outbox now.
    pub fn clients(&self) -> Vec<u64> { lock_or_recover(&self.outboxes).keys().copied().collect() }
    /// Bytes queued for the client and not yet read by its connection (0 when it has gone).
    #[cfg(any(test, feature = "dev-profile"))]
    pub fn outbox_pending(&self, client: u64) -> usize { lock_or_recover(&self.outboxes).get(&client).map_or(0, |s| s.pending.load(Relaxed)) }
    /// Tests: the byte bound.
    #[cfg(test)]
    pub fn set_outbox_max(&self, n: usize) { self.outbox_max.store(n, Relaxed) }
    fn enqueue(&self, client: u64, out: Out, bytes: usize, droppable: bool) -> bool {
        let max = self.outbox_max.load(Relaxed);
        let mut m = lock_or_recover(&self.outboxes);
        let Some(s) = m.get(&client) else { return false };
        let place = if droppable { s.may(bytes, max) } else { s.must(bytes, max) };
        if let Some(size) = place { return s.tx.send((out, size)).is_ok() }
        // a frame that must arrive cannot: the client is too slow. Drop it; it reconnects and resumes from its cursor.
        if !droppable { m.remove(&client); }
        false
    }
    /// A view's frame (a board's picture, a 3D model, its parts): `Later` instead of dropping a client that has not read the last ones yet.
    pub fn push_view(&self, client: u64, bytes: Vec<u8>) -> Pushed {
        let (n, max) = (bytes.len(), self.outbox_max.load(Relaxed));
        let m = lock_or_recover(&self.outboxes);
        let Some(s) = m.get(&client) else { return Pushed::Gone };
        let Some(size) = s.view(n, max) else { return Pushed::Later };
        if s.tx.send((Out::Raw(bytes), size)).is_ok() { Pushed::Sent } else { Pushed::Gone }
    }
    /// Until the client has read its big frame and most of the rest, so that a view's next frame fits. False: it has gone.
    pub async fn room_for_view(&self, client: u64) -> bool {
        loop {
            let Some(read) = lock_or_recover(&self.outboxes).get(&client).map(|s| s.read.clone()) else { return false };
            let word = read.room.notified();
            tokio::pin!(word);
            word.as_mut().enable(); // heard from here on: a read between the look and the wait is not missed
            let room = lock_or_recover(&self.outboxes).get(&client).map(|s| !s.read.big.load(Relaxed) && s.pending.load(Relaxed) <= self.outbox_max.load(Relaxed) / 4);
            match room { None => return false, Some(true) => return true, Some(false) => word.await }
        }
    }
    /// Bytes as one binary WebSocket frame, not re-encoded (plot frames). False when the connection has gone.
    pub fn push_raw(&self, client: u64, bytes: Vec<u8>) -> bool { let n = bytes.len(); self.enqueue(client, Out::Raw(bytes), n, false) }
    /// ... to every connection.
    pub fn push_all(&self, frame: &Value) {
        let max = self.outbox_max.load(Relaxed);
        let mut m = lock_or_recover(&self.outboxes);
        if m.is_empty() { return }
        let n = frame_bytes(frame);
        m.retain(|_, s| match s.must(n, max) { Some(size) => { let _ = s.tx.send((Out::Value(frame.clone()), size)); true } None => false });
    }
    pub fn attach(&self, client: u64) -> Outbox { self.attach_as(client, Default::default()) }
    /// `attach`, for a connection that said how it takes terminal output.
    pub fn attach_as(&self, client: u64, term: crate::term::frame::Form) -> Outbox { let (tx, rx) = tokio::sync::mpsc::unbounded_channel(); let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0)); let read = Arc::<Reading>::default(); lock_or_recover(&self.outboxes).insert(client, Slot { tx, pending: pending.clone(), read: read.clone(), term }); Outbox { rx, pending, read } }
    /// True while the connection's outbox exists (it has not gone away).
    pub fn is_attached(&self, client: u64) -> bool { lock_or_recover(&self.outboxes).contains_key(&client) }
    /// Threads currently shown on any attached, focused client within `alerts::WINDOW_S`.
    pub fn viewed_threads(&self, now: u64) -> std::collections::HashSet<String> { crate::settings::alerts::viewed(&self.desks.live(self), now) }
    pub fn detach(&self, client: u64) { lock_or_recover(&self.reviews).detach(client); self.paras.watch(client, None); crate::settings::accounts_hub::revoke_client(client); crate::settings::signin_remote::forget(client); let no_clients_left = { let mut o = lock_or_recover(&self.outboxes); o.remove(&client); o.is_empty() }; lock_or_recover(&FAR_READS).retain(|(c, _), _| *c != client); self.desks.forget(client); if let Some(p) = self.pairing.get() { p.forget(client) } crate::session::forget(client); crate::files::kicad::watch::client_gone(client); if let (Some(r), Some(h)) = (self.far_router.get(), self.me.get().and_then(|w| w.upgrade())) { r.client_gone(&h, client); } crate::present::screen::trim_on_detach(no_clients_left); }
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
    #[cfg(test)]
    pub fn admit(&self, client: u64, token: &str) -> bool {
        match self.pairing.get() { None => true, // the snapshot path decided in `serve` (Auth::allowed)
            // pairing.js resolve answers the credential that holds for this connection (the hub token for an empty one): it holds only if it is the one presented
            Some(p) => !token.is_empty() && p.resolve(token, client, "/ws") == token && p.active(client) }
    }
    /// Ends the connections a revoke named.
    pub fn close_clients(&self, ids: &[u64]) { let o = lock_or_recover(&self.outboxes); for id in ids { if let Some(t) = o.get(id) { let _ = t.tx.send((Out::Close, 0)); } } }
    /// Read access to the model: threads, projects, entry indexes, pages.
    pub async fn model(&self) -> impl std::ops::Deref<Target = Model> + Send + Sync + '_ { prof_lock!("model.read", self.model.read().await) }
    #[cfg(test)]
    pub(crate) async fn model_mut_for_test(&self) -> tokio::sync::RwLockWriteGuard<'_, Model> { self.model.write().await }
    /// Lock-free hydrated page: snapshots disk handle + in-memory delta under a brief `model.read` guard,
    /// then resolves `DiskModel` preads and hydrates rows from `store` without holding the lock.
    pub async fn page(&self, thread: &str, before: u64, limit: usize) -> Result<crate::model::Page> {
        let snap = { let m = self.model().await; m.page_ents_snap(thread, before, limit) };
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
        // Offload larger prefix/batch scans (>16 misses) to `spawn_blocking` so archive reads
        // and JSON parsing never stall Tokio async workers.
        let fetched: Vec<(String, u32, String)> = if idxs.len() > 16 {
            let store = self.store.clone();
            tokio::task::spawn_blocking(move || Self::fetch_settings_lines(&store, keys, miss_seqs, idxs))
                .await
                .unwrap_or_default()
        } else {
            Self::fetch_settings_lines(&self.store, keys, miss_seqs, idxs)
        };
        if !fetched.is_empty() {
            let mut cache = lock_or_recover(&self.setting_cache);
            for (k, seq, val) in fetched {
                out.insert(k.clone(), val.clone());
                cache.put(k, seq, val);
            }
        }
        out
    }
    fn fetch_settings_lines(
        store: &Store,
        keys: Vec<String>,
        miss_seqs: Vec<u32>,
        idxs: Vec<usize>,
    ) -> Vec<(String, u32, String)> {
        let mut fetched: Vec<(String, u32, String)> = Vec::with_capacity(keys.len());
        if let Ok(lines) = store.get_many(&idxs) {
            for ((k, seq), line) in keys.into_iter().zip(miss_seqs).zip(lines) {
                if let Some(val) = serde_json::from_str::<Value>(&line)
                    .ok()
                    .and_then(|v| v["value"].as_str().map(str::to_string))
                {
                    fetched.push((k, seq, val));
                }
            }
        } else {
            for ((k, seq), idx) in keys.into_iter().zip(miss_seqs).zip(idxs) {
                if let Some(val) = store.get(idx).ok()
                    .and_then(|l| serde_json::from_str::<Value>(&l).ok())
                    .and_then(|v| v["value"].as_str().map(str::to_string))
                {
                    fetched.push((k, seq, val));
                }
            }
        }
        fetched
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
    /// Keep the raw log and peer protocols compatible. UI subscribers see only committed messages, and one that asks the finished paragraphs (paras.rs).
    pub async fn live_delta(&self, thread: &str, text: &str) -> Result<()> {
        self.paras.delta(thread, text); // unmasked: it masks the joined text
        let masked = crate::settings::mask::mask_cow(text); let text: &str = &masked; // settings lane: Hub.tagged (a secret split across two chunks is a known limit, settings/mask.rs)
        lock_or_recover(&self.live).entry(thread.to_string()).or_default().push_str(text);
        if self.frames.receiver_count() > 0 {
            let _ = self.frames.send(json!({"t":"delta","thread":thread,"text":text}));
        }
        Ok(())
    }
    /// The text streamed for `thread` since its last finished message was thrown away by the agent's program: no message follows.
    pub async fn live_drop(&self, thread: &str) -> Result<()> { self.paras.dropped(thread); self.live_end(thread).await }
    /// The stream for `thread` ended (its MessagePosted follows or has been committed).
    pub async fn live_end(&self, thread: &str) -> Result<()> {
        lock_or_recover(&self.live).remove(thread);
        self.paras.end(thread);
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
    /// `thread`'s agent began or ended a compaction.
    pub fn compacting(&self, thread: &str, on: bool) {
        let changed = { let mut g = lock_or_recover(&self.compacts); if on { g.insert(thread.to_string()) } else { g.remove(thread) } };
        if changed { self.bump_views() }
    }
    pub fn is_compacting(&self, thread: &str) -> bool { lock_or_recover(&self.compacts).contains(thread) }
    /// A turn that is over compacts nothing. Its own line wakes the views.
    fn compacts_committed(&self, events: &[Value]) {
        let mut g = lock_or_recover(&self.compacts); if g.is_empty() { return }
        for e in events { if e["$"] == "TurnChanged" && e["state"] != "running" { g.remove(e["thread"].as_str().unwrap_or("")); } }
    }
    pub fn live_snapshot(&self) -> Vec<(String, String)> { lock_or_recover(&self.live).iter().map(|(a, b)| (a.clone(), b.clone())).collect() }
    /// The `live` frame a joining client gets: every streaming thread's text so far.
    pub fn live_frame(&self) -> Value {
        let mut v = self.live_snapshot(); v.sort();
        json!({"t":"live","items":v.into_iter().map(|(t, x)| json!({"thread":t,"text":x,"trunc":false,"gen":0})).collect::<Vec<_>>()})
    }
    /// A stored log line as ANY client receives it, join or live: a device's registration and drop
    /// travel as `{"$","at"}` only (the push token, platform and bundle never leave the hub: laws device_token_never_sent,
    /// device_drop_never_sent), and a turn's input and riding mail (`launch.input.`, `fallback.input.`, `ride.`) travel blank
    /// (Setting.wire_blank). A room post travels without `wakes` (whom it woke here, for this hub's next start: bots/missed.rs).
    /// The log and the presenter keep the whole line.
    pub fn wire_item(line: &str) -> Option<Value> {
        let v: Value = serde_json::from_str(line).ok()?;
        let at = v["at"].as_u64().unwrap_or(0);
        match v["$"].as_str() {
            Some(t @ ("DeviceRegistered" | "DeviceDropped" | "DevicePrefs")) => Some(json!({"$": t, "at": at})),
            Some("SettingSet") if v["key"].as_str().map_or(false, wire_blank) => Some(json!({"$":"SettingSet","key":v["key"],"value":"","at":at})),
            Some("RoomPosted") => { let mut v = v; if let Some(o) = v.as_object_mut() { o.remove("wakes"); } Some(v) }
            _ => Some(v),
        }
    }
    pub fn info_frame(&self) -> Value { let mut i = serde_json::Map::new(); i.insert("pair".into(), json!("")); i.insert("pair.qr".into(), json!("")); for (k, v) in lock_or_recover(&self.extra_info).iter() { i.insert(k.clone(), json!(v)); } json!({"t":"info","info":Value::Object(i)}) }
    /// Live module info keys (`hub.offer`, `kicad.update` and `kicad.install` (set once at hub start: a client that joins later has
    /// only this, lane K's clean-box update run), `editor.kicad.*`, `kicad.checks.*`, `kicad.coedit.*`, `browser.tabs.*`) for a joining `view=1` client, without `pair`/`pair.qr` or startup environment noise.
    pub fn view_info_frame(&self) -> Option<Value> {
        let mut i = serde_json::Map::new();
        for (k, v) in lock_or_recover(&self.extra_info).iter() {
            if !v.is_empty() && (k == "hub.offer" || k == "hub.back" || k == crate::settings::provider_notice::INFO_KEY || k == crate::enterprise::policy::INFO_KEY || k == "enterprise.status" || k == "kicad.update" || k == "kicad.install" || k == crate::files::kicad::bloodroute::INFO || k == "sexcrandr.launch" || k.starts_with("editor.kicad.") || k.starts_with("editor.solidcraft.") || k == "tscircuit.install" || k == "tscircuit.runtime" || k == "blender.runtime" || k == "solidcraft.runtime" || k == "solidcraft.install" || k == "solidcraft.web" || k == "solidcraft.web.install" || k.starts_with("kicad.reload.") || k.starts_with("kicad.sel.") || k.starts_with("kicad.coedit.") || k.starts_with("kicad.progress.") || k.starts_with("kicad.checks.") || k.starts_with("browser.tabs.") || k.starts_with("drive.")) {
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
        let out = self.run(c, msg).await;
        self.asked(c, msg, &out, false);
        out
    }
    /// `request` but for what the answer means to the view (`asked`).
    pub async fn run(&self, c: &mut Conn, msg: &Value) -> Vec<Value> {
        let method = msg.get("m").and_then(Value::as_str).unwrap_or("");
        // a view session that names the accounts wire version may manage accounts (settings/accounts_hub.rs `note_request`)
        crate::settings::accounts_hub::note_request(&c.gen, c.client, !c.view_id.is_empty() || method.starts_with("view."), msg);
        prof_trace!({ let n = bp_prof::intern("rpc", method); bp_prof::note_site(n, file!(), line!(), module_path!()); n }, self.request_one(c, msg)).await
    }
    /// The answer `out` to `msg` as the view `c` showed when it asked is told of it. `late`: it comes behind the answers to what was asked after it.
    pub fn asked(&self, c: &Conn, msg: &Value, out: &[Value], late: bool) {
        let method = msg.get("m").and_then(Value::as_str).unwrap_or("");
        // the Files tab and its kin are reads of the hub for a hub-drawn view: the policy applies the reply (Fm.reply, Pdf.got, Mech.after ...) on the view's next request
        // the intent written: the reply brings the composer back (pages::apply_reads), on the very next view request
        if method == "fab.intent" && !c.view_id.is_empty() { if let Some(r) = out.first().filter(|r| r["t"] == "reply") { crate::session::record_reply_bound(c.client, method, r, &c.view_id, &c.target); } }
        if matches!(method, "files.dir" | "pdf.page" | "mech.list" | "mech.render" | "boards.list" | "history.refs") && !c.view_id.is_empty() {
            if let Some(r) = out.first().filter(|r| r["t"] == "reply") { if late { crate::session::record_reply_bound(c.client, method, r, &c.view_id, &c.target) } else { crate::session::record_reply(c.client, method, r) } }
        }
        // Diff and Review are the same kind of read (U.Ui.recv takes git.diff's reply by its `diff` field and a review page's by its @rp.req id), but the policy
        // helper's list of read kinds predates them: it drops any other kind, so the reply is handed over under one it takes.
        // Without this the Diff panel never opened and Review sat on "Working…".
        // (git.act and git.revert too: a Diff on show is asked again after a commit or a revert; `method` names what the reply answers, for the Rust presenter)
        if matches!(method, "git.diff" | "git.status" | "git.act" | "git.revert" | "git.review" | "git.hunk" | "review.code" | "review.bom" | "review.checks" | "review.tick" | "review.release" | "review.released" | "bots.routine" | "bots.create" | "bots.room" | "swarm.create") && !c.view_id.is_empty() {
            // a check's late report names its thread: the window may show another one by then, and a report dropped for that leaves the page "Reading the design…" for good
            let any = late && matches!(method, "review.checks" | "review.tick" | "review.release");
            if let Some(r) = out.first().filter(|r| r["t"] == "reply") { if any { crate::session::record_answer_m(c.client, "history.refs", method, r) } else { crate::session::record_reply_bound_m(c.client, "history.refs", method, r, &c.view_id, &c.target) } }
        }
        // the Settings pages' status reads (secret box, API keys/voice): the policy applies the hub's own answer to the view's Ui (settings::read_of)
        if !c.view_id.is_empty() && !method.is_empty() { if let (Some(id), Some(f)) = (msg.get("id").and_then(Value::as_u64), out.first()) { if let Some((kind, ok, body)) = crate::settings::read_of(method, f) { crate::session::record_read(c.client, &c.view_id, kind, id, ok, body); } } }
        // the view actor folds the answer of a request its own commands sent (session/actor.rs: @rp.req, @telemetry.req)
        if !method.starts_with("view.") { if let Some(id) = msg.get("id").and_then(Value::as_u64) { if late || crate::session::is_job(method) { crate::session::replied_late(c.client, id) } else { crate::session::replied(c.client, id) } } }
    }
    async fn request_one(&self, c: &mut Conn, msg: &Value) -> Vec<Value> { self.request_one_r(c, msg, true).await }
    /// A linked machine answered a read this client's view sent (`request_one_r` kept it): recorded as the view's read, as a reply here would be.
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
            // teams.*, orders.*, home.*: their refusal has a shape of its own (enterprise/client.rs)
            if let Some(op) = p["op"].as_str().filter(|op| m == "enterprise" && op.contains('.')) {
                return vec![json!({"t":"reply","id":id,"ok":true,"result":crate::enterprise::client::denied(&self.cfg.home, op, denial)})];
            }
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
            // a read is answered later (net/rpc.rs pushes it): who waits for it is kept before it goes, since an answer kept from the last time can be back before
            // `call` is (`far_replied`). Answered here and now (refused, away), it is an answer like any other (`asked`), and nobody waits any more.
            let read = !c.view_id.is_empty() && matches!(m, "git.diff" | "git.status" | "git.act" | "git.revert" | "git.review" | "git.hunk" | "review.code" | "files.dir" | "boards.list" | "history.refs")
                && !crate::net::far::params_link(p).is_empty();
            let key = (c.client, id.to_string());
            if read { let mut g = lock_or_recover(&FAR_READS); if g.len() > 256 { g.clear(); } g.insert(key.clone(), (m.to_string(), c.view_id.clone(), c.target.clone())); }
            let out = r.call(&self.arc(), c.client, &id, m, p).await;
            if read && !out.is_empty() { lock_or_recover(&FAR_READS).remove(&key); }
            return out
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
            let me = self.arc(); let who = Caller { gen: c.gen.clone(), client: c.client };
            let f = async {
                if let Some(s) = crate::files::kicad::silent(self, m, p).await { return vec![s.reply(&id, p["thread"].as_str().unwrap_or(""))] }
                let out = handler.call(&me, &who, &id, m, p).await;
                human(&out); out
            };
            if c.view_id.is_empty() { return f.await }
            // a window that waits is told when it is a project's folder that does not answer, and when that is over: it says so beside the press (`id`)
            let (hub, client, of) = (me.clone(), c.client, json!({"t":"folder.waits","id":id,"m":m,"thread":p["thread"],"project":p["project"]}));
            return crate::files::reach::telling(move |on| { let mut x = of.clone(); x["on"] = json!(on); if let Err(x) = crate::wire::word(x) { hub.push(client, x); } }, f).await;
        }
        prof_only! { if let Some(r) = crate::devprof::rpc(m, msg.get("p").unwrap_or(&Value::Null), &self.cfg.home) { return vec![json!({"t":"reply","id":id,"ok":true,"result":r})] } }
        // nothing here would ever run the message, nor answer the others: say so, and the person keeps what they typed
        if let Some(why) = crate::guard::agents_away().filter(|_| !m.starts_with("view.")) { return vec![json!({"t":"reply","id":id,"ok":false,"error":why})] }
        if m == "turn.start" { let out = self.turn_start(&id, msg.get("p").unwrap_or(&Value::Null)).await; human(&out); return out }
        if !m.starts_with("view.") {
            return vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})];
        }
        self.view_request(c, id, m, msg).await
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

    /// Another machine's answer that is back before the request's own call is (one kept from the last time): the view that asked still has it, once. And one
    /// refused here and now is one answer too, and nobody is left waiting.
    #[tokio::test] async fn a_far_answer_that_overtakes_its_request_reaches_the_view_once() {
        struct Quick;
        impl crate::api::FarRouter for Quick {
            fn wants(&self, _m: &str, p: &Value) -> bool { p["thread"].as_str().is_some_and(|t| t.contains('~')) }
            fn call<'a>(&'a self, hub: &'a Arc<Hub>, client: u64, id: &'a Value, _m: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> { Box::pin(async move {
                let frame = json!({"t":"reply","id":id,"ok":p["away"] != true,"result":{"diff":"","thread":p["thread"]}});
                if p["away"] == true { vec![frame] } else { hub.far_replied(client, &frame); vec![] } }) }
        }
        let t = start_hub("far-quick", Arc::new(Canned { reply: json!({}) })).await; t.hub.set_far_router(Arc::new(Quick));
        let (mut c, _) = t.hub.connect(false); c.view_id = "v1".into(); c.target = json!({"kind":"thread","id":"p1~t1"});
        for (id, m, away) in [(1u64, "git.diff", false), (2, "files.dir", false), (3, "git.diff", true), (4, "history.refs", true)] {
            let out = t.hub.request(&mut c, &json!({"id":id,"m":m,"p":{"thread":"p1~t1","away":away}})).await;
            assert_eq!(out.len(), usize::from(away), "{m}");
            let mut reads = crate::session::take_reads(c.client, "v1", &c.target); reads.extend(crate::session::take_reads(c.client, "v1", &c.target)); // (one of the two methods' is given with the request after)
            assert_eq!(reads.len(), 1, "{m}, refused at once {away}: {reads:?}"); assert_eq!(reads[0]["id"], id);
            assert!(!lock_or_recover(&FAR_READS).contains_key(&(c.client, id.to_string())), "{m}: nobody waits any more");
        }
    }

    const TOKEN: &str = "apns-token-SECRET-0123456789abcdef";
    #[test] fn device_prefs_never_send_the_token_and_the_push_book_travels_blank() {
        let w = Hub::wire_item(&format!("{{\"$\":\"DevicePrefs\",\"token\":\"{TOKEN}\",\"mute\":true,\"at\":42}}")).unwrap();
        assert_eq!(w, json!({"$":"DevicePrefs","at":42}));
        assert_eq!(Hub::wire_item(r#"{"$":"SettingSet","key":"push.book","value":"{\"open\":[]}","at":1}"#).unwrap()["value"], "");
    }
    #[test] fn whom_a_post_wakes_never_travels() {
        let w = Hub::wire_item(r#"{"$":"RoomPosted","id":"p1","room":"r1","from":"you","text":"hi","hop":0,"at":1,"wakes":[["b1","m1"]]}"#).unwrap();
        assert_eq!(w, json!({"$":"RoomPosted","id":"p1","room":"r1","from":"you","text":"hi","hop":0,"at":1}));
    }
    #[test] fn a_line_s_time_is_read_without_parsing_it() {
        for at in [json!(7), json!(1798168537)] {
            let l = json!({"$":"MessagePosted","text":"said \"at\":99 and {\"at\":98}","at":at,"wakes":[["b1","m1"]]}).to_string();
            assert_eq!(super::at_of(&l), at.as_u64(), "{l}");
        }
        assert_eq!(super::at_of("{\"$\":\"X\"}"), None);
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
        for k in ["launch.input.t1", "fallback.input.t1", "words.t1.m1", "words.mail.m1"] {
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

}

/// For the random tests of the outbox: numbers from a seed, and the outbox as it was before one big frame had a place of its own.
#[cfg(test)] pub mod queue_model {
    pub struct Rng(pub u64);
    impl Rng {
        pub fn next(&mut self) -> u64 { self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15); let mut z = self.0; z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9); z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb); z ^ (z >> 31) }
        pub fn below(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize }
        /// A size, mostly small, else at or one beside a limit of the budget `max`; at most `top`.
        pub fn size(&mut self, max: usize, top: usize) -> usize {
            let near = [max / 8, max / 4, max / 2, max, max + max / 2, 3 * max][self.below(6)] + self.below(3);
            (if self.below(10) < 5 { 40 + self.below(200) } else if self.below(5) == 0 { 40 + self.below(max) } else { near - 1 }).clamp(40, top.max(40))
        }
    }
    /// What the outbox was: a frame must fit beside the others unless there are none; one that must arrive and does not fit ends the client.
    #[derive(Default)] pub struct Old { pub held: usize, pub over: bool }
    impl Old {
        pub fn must(&mut self, n: usize, max: usize) -> bool { if self.over || (self.held > 0 && self.held + n > max) { self.over = true; return false } self.held += n; true }
        pub fn may(&mut self, n: usize, max: usize) -> bool { if self.over || (self.held > 0 && self.held + n > max / 2) { return false } self.held += n; true }
    }
    /// How a client reads: how many frames after step `k` of a sequence.
    #[derive(Clone, Copy, PartialEq, Debug)] pub enum Reads { Fast, Slow, Bursts, Never }
    impl Reads {
        pub fn any(r: &mut Rng) -> Reads { [Reads::Fast, Reads::Slow, Reads::Bursts, Reads::Never][r.below(4)] }
        pub fn at(self, k: usize) -> usize { match self { Reads::Fast => usize::MAX, Reads::Slow => (k % 4 == 3) as usize, Reads::Bursts if k % 12 == 11 => usize::MAX, _ => 0 } }
    }
}

#[cfg(test)]
mod write_tests {
    use super::*; use crate::presenter::Canned;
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

    /// 24,000 random sequences of frames that must arrive and ones that may be skipped, to one client and to all, read fast, slowly, in bursts or
    /// never. While the outbox of before would still have the client, every answer is the same; it never ends one that that would have kept; what
    /// was taken arrives whole and in order; what lies unread is the budget and one frame at most; and who reads again gets on. Every second
    /// sequence has small frames only: there every answer is the same to the end (it prints a sum of them, to compare with another build).
    #[tokio::test] async fn random_frames_get_the_answers_they_always_got() {
        use super::queue_model::*; use std::hash::{Hash, Hasher};
        let dir = crate::plat::tmp::dir("outbox-random");
        let hub = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        struct C { id: u64, o: Outbox, how: Reads, old: Old, lies: std::collections::VecDeque<(u64, usize)>, end: bool }
        let of = |x: Out| match x { Out::Raw(b) => (u64::from_le_bytes(b[..8].try_into().unwrap()), b.len()), Out::Value(v) => (v["i"].as_u64().unwrap(), frame_bytes(&v)), Out::Close => panic!("close") };
        let value = |i: u64, n: usize| { let e = frame_bytes(&json!({"i":i,"d":""})); json!({"i":i,"d":"x".repeat(n.saturating_sub(e))}) };
        let (mut id, mut kept, mut both, mut sum) = (1000u64, 0, 0, std::collections::hash_map::DefaultHasher::new());
        for seed in 0..24_000u64 {
            let (mut r, small) = (Rng(seed), seed % 2 == 1); let max = 800 + r.below(1600); hub.set_outbox_max(max);
            let top = if small { max / 8 } else { 3 * max };
            let mut cs: Vec<C> = (0..1 + r.below(3)).map(|_| { id += 1; C { id, o: hub.attach(id), how: Reads::any(&mut r), old: Old::default(), lies: Default::default(), end: false } }).collect();
            for k in 0..30 {
                let (i, n, kind, to) = (k as u64 + 1, r.size(max, top), r.below(10), r.below(cs.len()));
                let raw = || { let mut b = vec![0u8; n]; b[..8].copy_from_slice(&i.to_le_bytes()); b };
                let v = value(i, n);
                let (all, skip) = (kind >= 8, kind == 9 || (5..8).contains(&kind));
                let room: Vec<bool> = cs.iter().map(|c| hub.has_room(c.id, n) == Some(true)).collect();
                let one = match kind { 0..=2 => hub.push_raw(cs[to].id, raw()), 3 | 4 => hub.push(cs[to].id, v), 5..=7 => hub.push_budgeted(cs[to].id, v, n), 8 => { hub.push_all(&v); true } _ => { hub.push_all_budgeted(&v, n); true } };
                for (j, c) in cs.iter_mut().enumerate().filter(|(j, _)| all || *j == to) {
                    let had = !c.old.over; let was = if skip { c.old.may(n, max) } else { c.old.must(n, max) };
                    let took = if !all { one } else if skip { room[j] } else { hub.is_attached(c.id) && !c.end };
                    if skip { assert_eq!(took, room[j], "seed {seed}: has_room says what is done") }
                    if had && (!c.old.over || small) { assert_eq!(took, was, "seed {seed} step {k}: as before") }
                    if had && c.old.over { if took { kept += 1 } else { both += 1 } }
                    if took { c.lies.push_back((i, n)) }
                    c.end = !hub.is_attached(c.id); assert!(!c.end || c.old.over, "seed {seed} step {k}: ended, and was not before");
                    (seed % 2 == 1).then(|| (took, c.end).hash(&mut sum));
                    let (all, most) = c.lies.iter().fold((0, 0), |(a, m), x| (a + x.1, m.max(x.1))); assert!(all <= max + most, "seed {seed}: {all} bytes lie unread, the budget is {max}");
                }
                for c in &mut cs { for _ in 0..c.how.at(k) { let Ok(x) = c.o.try_recv() else { break }; let x = of(x); assert_eq!(Some(x), c.lies.pop_front(), "seed {seed}: whole and in order"); if !c.old.over { c.old.held -= x.1 } } }
            }
            for c in &mut cs { // read again: all that was taken is there, and a client that was not ended gets on
                while let Ok(x) = c.o.try_recv() { assert_eq!(Some(of(x)), c.lies.pop_front(), "seed {seed}") }
                assert!(c.lies.is_empty(), "seed {seed}: something taken did not arrive");
                assert_eq!(hub.push_raw(c.id, vec![1; max]), !c.end, "seed {seed}"); hub.detach(c.id);
            }
        }
        assert!(kept > 1000 && both > 1000, "both were tried: {kept} {both}");
        println!("QUEUE small frames: {:016x}; ended before, now kept {kept}, now ended too {both}", sum.finish())
    }

    // a view's frame waits for a slow reader instead of ending its connection; small frames go on meanwhile
    #[tokio::test] async fn a_views_frame_waits_until_the_last_ones_are_read() {
        let dir = crate::plat::tmp::dir("outbox-view");
        let hub = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        hub.set_outbox_max(10_000);
        let mut o = hub.attach(1);
        assert_eq!(hub.push_view(1, vec![0; 3000]), Pushed::Sent); assert_eq!(hub.push_view(1, vec![0; 50_000]), Pushed::Sent);
        for _ in 0..50 { assert_eq!(hub.push_view(1, vec![0; 60_000]), Pushed::Later); } // nothing is kept for them
        for _ in 0..4 { assert!(hub.push_raw(1, vec![0; 1000]), "small ones go on"); }
        assert_eq!(hub.push_view(1, vec![0; 1000]), Pushed::Later, "views leave half the budget to the frames that must arrive");
        assert!(hub.is_attached(1) && hub.outbox_pending(1) == 7000);
        let soon = std::time::Duration::from_millis(50);
        assert!(tokio::time::timeout(soon, hub.room_for_view(1)).await.is_err(), "nothing was read");
        o.recv().await; assert!(tokio::time::timeout(soon, hub.room_for_view(1)).await.is_err(), "the big one is still there");
        let h = hub.arc(); let room = tokio::spawn(async move { h.room_for_view(1).await });
        // small frames that keep coming do not put it off for ever: it needs the big one read and a gap of three quarters, both are the reader's
        for _ in 0..5 { o.recv().await; hub.push_raw(1, vec![0; 10]); }
        assert!(tokio::time::timeout(std::time::Duration::from_secs(5), room).await.unwrap().unwrap());
        assert_eq!(hub.push_view(1, vec![0; 60_000]), Pushed::Sent);
        let h = hub.arc(); let gone = tokio::spawn(async move { h.room_for_view(1).await }); tokio::time::sleep(soon).await; hub.detach(1);
        assert!(!tokio::time::timeout(std::time::Duration::from_secs(5), gone).await.unwrap().unwrap(), "who waits hears that the client went");
        assert_eq!(hub.push_view(1, vec![0; 1]), Pushed::Gone);
    }

    // one big frame (a whole model) has a place beside the budget: what comes after it fits, in order; memory is the cap and that one frame
    #[tokio::test] async fn one_big_frame_leaves_the_budget_to_what_comes_after_it() {
        let dir = crate::plat::tmp::dir("outbox-big");
        let hub = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        hub.set_outbox_max(10_000);
        let raw = |o: Option<Out>| match o { Some(Out::Raw(b)) => b.len(), _ => 0 };
        let mut o = hub.attach(1);
        // a picture still unread, then the model, then small ones: what closed the connection
        for n in [3000, 50_000, 10, 20] { assert!(hub.push_raw(1, vec![0u8; n]), "{n}"); }
        assert_eq!(hub.outbox_pending(1), 3030, "the big one takes nothing of the budget");
        for n in [3000, 50_000, 10, 20] { assert_eq!(raw(o.recv().await), n, "in the order they were sent"); }
        assert!(hub.push_raw(1, vec![0u8; 50_000]), "read: the place is free again");
        assert!(!hub.push_raw(1, vec![0u8; 50_000]) && !hub.is_attached(1), "two unread ones that must arrive are too much, as ever");
        assert_eq!(raw(o.recv().await), 50_000, "the frame that was queued is still delivered");
        // a client that reads nothing at all: a big frame does not save it
        let _silent = hub.attach(4); assert!(hub.push_raw(4, vec![0u8; 50_000]));
        let mut n = 0; while hub.push_raw(4, vec![0u8; 1000]) { n += 1; assert!(n <= 10) }
        assert!(n == 10 && !hub.is_attached(4), "dropped at the cap: {n}");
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
        let pol = crate::statehost::start_unshared(hub.clone());
        for _ in 0..1000 {
            if pol.booted() { break }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(pol.booted(), "unshared policy state must boot before testing PolicyState fast path");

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
            let seqs: Vec<(&str, u32)> = {
                let m = hub.model.read().await;
                ["fallback.outage.claude", "account.limit.claude", "project.icon.p1", "project.pick.p1", "peer.own.p1"]
                    .into_iter()
                    .map(|k| (k, m.setting_seq(k).unwrap()))
                    .collect()
            };
            let mut c = hub.setting_cache.lock().unwrap();
            for (k, seq) in seqs {
                assert_eq!(c.get(k, seq), None, "{k} must be served from PolicyState without store.get_many");
            }
        }

        let rooms = hub.settings_with_prefix("room.seen.").await;
        assert_eq!(rooms.len(), 4200);
        // Two-generation cache must retain previously cached non-lean entries (old 4096 HashMap cleared everything!).
        {
            let seq = hub.model.read().await.setting_seq("told.k1").unwrap();
            let mut c = hub.setting_cache.lock().unwrap();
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
}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
impl Hub {
    pub(crate) fn census(&self, meter: &crate::memory_meter::Run) {
        *self.setting_cache.lock().unwrap() = Default::default();
        meter.sample("without_settings");
    }
}
