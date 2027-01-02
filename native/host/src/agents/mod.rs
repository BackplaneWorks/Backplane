//! M5: agent process management. One actor per thread owns that thread's agent process (Claude: one
//! long-lived stream-json process), turns the lines it writes into the events the JS hub writes, and commits
//! them through `Hub::commit_many`. Ported from src/core/hub (Hub.post.go, Claude.line.k, Retire.turn.f,
//! Hub.agent_gone, Hub.recover, Carry.*) and the Claude paths in src/server/server.
mod availability;
pub(crate) mod discovery;
mod hungstart;
pub mod account_tools; pub mod budget; pub mod quota; pub mod halt; pub mod halt_view; pub mod halt_wait; pub mod review_mode; pub mod kicadsel; pub mod mcp_stdio; pub mod bundled; pub mod kistack; pub mod speed; pub mod mailroom; pub mod recall; pub mod devturns; pub mod bg; pub mod lockrec; pub mod locks; pub mod refs; pub mod person; pub mod work; pub mod textgen; pub mod iconpick; pub mod groupname; pub mod launch; pub mod first; pub mod far; pub mod review; pub mod tasks; pub mod codex; pub mod prices; pub mod providers; pub mod cmds; pub mod arrive; mod audience; mod carry; pub mod given; mod toolwait; pub mod design; pub mod snapguard; mod resend; pub mod hist; pub mod host; pub mod inputs; pub mod skills; pub mod lines; pub mod mcp; pub mod proc; pub mod sandbox; pub mod prompt; pub mod prompt_text; pub mod rules; pub mod settle; pub mod tools; pub mod unanswered; pub mod wake; pub mod world;
pub mod ask; pub mod context; pub mod harness_guide; pub mod pick; pub mod solidcad; pub mod blender; pub mod sexcrandr; pub mod tier;
#[cfg(test)] mod tests;
#[cfg(test)] mod laws;

use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use anyhow::Result;
use lines::{hub_id, Cx, Flow};
use proc::{Cli, Exit};
use serde_json::{json, Value};
use std::{collections::{HashMap, VecDeque}, sync::{atomic::{AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}}, Arc, Mutex as StdMutex}, time::{Duration, Instant}};
use tokio::sync::{mpsc, oneshot, RwLock};
use world::World;

pub const CMD_QUEUE: usize = 64;      // messages waiting for one thread's actor
pub const BATCH_BYTES: usize = 64 << 10; // "one read" of the agent's output (Delta.merge)
pub const LIVE_CAP: usize = 262144;   // Live.cap: a thread's streamed-but-unposted text
pub const BURST: usize = 4;           // Rec.burst: turns a restart carries on at once
pub const CARRY_GAP_S: u64 = 3;       // the rest follow one at a time, this far apart at most (carry.rs: sooner when there is room)
/// How long a start on a named account waits for its account to be ready (a status check the inventory is running on it) before it goes on another login.
/// The account manager itself is the hub's, there from the agents' first moment (settings/accounts_hub.rs `manager`): no start waits for it.
pub const ACCOUNTS_WAIT: std::time::Duration = std::time::Duration::from_secs(180);
/// A start that still could not get an account tries again by itself, this many times (the uberbot's threads: ACCOUNT_RETRIES_BUB), each wait longer (`account_backoff`).
pub const ACCOUNT_RETRIES: u32 = 6;
pub const ACCOUNT_RETRIES_BUB: u32 = 12;
/// The wait before retry `n` (0-based): 5 s doubling to at most 2 minutes. A test waits a tenth of a second doubling to at most 0.4 s.
pub fn account_backoff(n: u32) -> std::time::Duration {
    if cfg!(test) { return std::time::Duration::from_millis((100u64 << n.min(2)).min(400)) }
    std::time::Duration::from_secs((5u64 << n.min(5)).min(120))
}
/// Whether a start's error is about the accounts (not the folder, the CLI or the session): the start waits and tries again instead of failing the turn.
/// A Stop came while a start chose its login: nothing is started and nothing is said, the Stop ends the turn.
const STOPPED: &str = "stopped before the agent was started";
pub fn account_err(e: &str) -> bool {
    if e.contains(crate::settings::accounts_io::IDENTITY_CHANGED) { return false }
    ["Accounts are not available", "Reconnect and select this account", "status check did not finish", "Account identity changed", "Account storage failed", "select this account again"].iter().any(|k| e.contains(k))
}
#[cfg(test)] static FAIL_NEXT: StdMutex<Option<HashMap<(std::path::PathBuf, String), u32>>> = StdMutex::new(None);
/// Tests: the next `n` starts of `thread` on `hub` find no account at all, whatever the fallbacks (a start with no route to any login).
#[cfg(test)] pub fn account_fail_next(hub: &Hub, thread: &str, n: u32) { FAIL_NEXT.lock().unwrap().get_or_insert_with(HashMap::new).insert((hub.cfg.home.clone(), thread.to_string()), n); }
#[cfg(test)] fn account_failing(hub: &Hub, thread: &str) -> bool { let mut g = FAIL_NEXT.lock().unwrap(); match g.as_mut().and_then(|m| m.get_mut(&(hub.cfg.home.clone(), thread.to_string()))) { Some(n) if *n > 0 => { *n -= 1; true } _ => false } }
#[cfg(not(test))] fn account_failing(_: &Hub, _: &str) -> bool { false }
/// The id a restart's note on lost requests begins with, in a thread's ride.
const LOST: &str = "lost:";
pub const RECENT: usize = 256;        // message ids remembered per thread against a resend

#[derive(Default)]
pub struct Stats { pub hist_dropped: AtomicU64, pub jobs: AtomicU64, pub turns: AtomicU64, pub procs_spawned: AtomicU64, pub procs_exited: AtomicU64, pub spawn_failures: AtomicU64, pub lines: AtomicU64, pub deltas: AtomicU64,
    pub events: AtomicU64, pub commit_errors: AtomicU64, pub interrupts: AtomicU64, pub refused_full: AtomicU64, pub bad_lines: AtomicU64, pub max_batch_lines: AtomicU64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RideMode {
    /// Wake an idle thread, inject into a running Claude turn, and steer/restart a running non-Claude turn.
    Steer,
    /// Wake an idle thread and inject into a running Claude turn, but never interrupt/restart a running
    /// non-Claude turn (wait in `ride.<thread>` for the next Backplane tool result or `codex_next` at turn end).
    Defer,
    /// Quiet context note (`told:`, review toggle, KiCad coedit notice, swarm end): inject into a running
    /// Claude turn, never interrupt/restart a running non-Claude turn, never start an idle thread, and never
    /// trigger `codex_next` at turn end — wait in `ride.<thread>` for the next tool result or real turn.
    Note,
}

pub enum Cmd {
    /// `cmd`, sent while the thread's first worktree was being made: how that job ends counts for it (`own_folder`), also when it has ended by the time the actor gets to it.
    Way(Box<Cmd>, crate::commands::worktree::Job),
    User { notice: Option<String>, targets: Value, person: bool, msg: String, text: String, role: String, origin: Option<(String, String, String)>, extra: Vec<Value>, /** the Stops pressed when it was put in the queue (`HistEnds::presses`) */ presses: u64, reply: oneshot::Sender<Result<(), String>> },
    Interrupt { reply: oneshot::Sender<Result<(), String>> },
    /// The thread panel's Stop on one subagent or background shell: Claude's stop_task for that task, the rest of the turn untouched.
    StopTask { id: String, reply: oneshot::Sender<Result<(), String>> },
    /// The person tightened the permissions while a turn runs: told to the running process (`mode_tighten`). true: the thread will be told what came of it.
    Tighten { runtime: String, reply: oneshot::Sender<bool> },
    /// The person answered an ask a driver's process made (providers::AskInfo).
    Answer { ask: String, answer: String },
    /// AgentStop: end the thread's agent process in any state, no events.
    Stop { cancel_questions: bool, /** only while this is the latest turn (`Agents::begun`) */ only: Option<u64>, reply: oneshot::Sender<()> },
    /// Wt.start: queued text runs as one turn (the caller logged the queue events it owns).
    StartQueued { text: String, taken: bool, /** logged with the start or not at all */ with: Vec<Value>, /** as `Stop` */ only: Option<u64>, reply: oneshot::Sender<Result<(), String>> },
    /// Steer.go: a running non-Claude turn stops and starts again with the text; Claude takes it in place.
    /// Wake.ride: add a message to the thread's ride (see `Agents::wake_ride`, `Agents::ride_defer`, `Agents::ride_note`).
    /** `closes`: the card this answers and what closing it logs, in one commit with the note; a card that is closed already (a second tap, a Stop) wakes nobody */
    WakeRide { id: String, text: String, mode: RideMode, epoch: Option<u64>, closes: Option<(String, Vec<Value>)>, reply: oneshot::Sender<Result<(), String>> },
    TakeRide { gen: String, reply: oneshot::Sender<Option<String>> },
    /// A system message that starts a turn of its own only on an idle thread (`Agents::deliver_system_when_idle`): Ok(false), nothing posted, while a turn runs.
    SystemIdle { msg: String, text: String, reply: oneshot::Sender<Result<bool, String>> },
    Steer { text: String, /** as `StartQueued` */ with: Vec<Value>, reply: oneshot::Sender<Result<(), String>> },
    /// A thread that waits for room after a memory stop (halt_wait.rs): `go` resumes it, either way a wait that no longer stands is dropped.
    HaltWait { go: bool, reply: oneshot::Sender<()> },
    /// `Agents::commit_at_rest`
    AtRest { begun: u64, ev: Vec<Value>, reply: oneshot::Sender<bool> },
    /// A Claude start that could not get an account goes again (`Actor::account_retry`): the message that started the turn (msg, text, what the agent gets).
    Retry { msg: String, text: String, agent_text: String },
    /// A Codex resume that hit a transient thread-store active-writer conflict retries after a short backoff (#2382).
    WriterLockRetry { spawn_n: u64, text: String },
    /// #1304 `thread_reply`: the agent says something to the person now (an answer to their mid-turn message, a status), posted as its message while the turn goes on.
    Say { text: String, reply: oneshot::Sender<Result<String, String>> },
}
impl Cmd { fn on_way(self, job: Option<crate::commands::worktree::Job>) -> Cmd { match job { Some(j) => Cmd::Way(Box::new(self), j), None => self } } }

/// The thread's actor ended with a request in its hands: whether the agent got the words is not known.
pub const UNSURE: &str = "the thread's agent stopped";
/// No actor took the request, three times over: the agent was just ending each time, or the hub ends.
pub const NO_ACTOR: &str = "the thread's agent is busy";
/// The log took nothing of a message (a full disk): it is in no thread, no agent got it, and the same id sent again is a new one.
pub const NOT_STORED: &str = "Backplane could not save it, so it was not sent (the disk may be full)";
/// A Stop the log did not take: the agent is stopped all the same.
pub const STOP_NOT_STORED: &str = "Stopped, but Backplane could not save that (the disk may be full). Press Stop again once there is space, or it goes on after a restart";
/// A limit the person set holds the thread, and nothing was started. Only `start_one` says so; the other queued starts answer Ok to it (`unpaused`).
pub(crate) const BUDGET_PAUSE: &str = "This thread is paused: its task budget is reached";
pub(crate) const QUOTA_PAUSE: &str = "This thread is paused: it reached the usage limit set for unattended turns";
/// `start_again`: the quota pause the thread was in already, of which no row is logged again.
pub(crate) const QUOTA_STILL: &str = "This thread is still paused: it reached the usage limit set for unattended turns";
/// `start_again`: another turn has begun in the thread since.
pub(crate) const OVERTAKEN: &str = "another turn has begun in this thread";
/// The starts nobody is waiting for take a pause as done: Task.repair would try again at every tick.
fn unpaused(r: Result<(), String>) -> Result<(), String> { match r { Err(e) if e == BUDGET_PAUSE || e == QUOTA_PAUSE => Ok(()), r => r } }
/// The hub's one agent manager, for hub-side callers that were not handed it (commands, bots).
static HANDLE: std::sync::OnceLock<Arc<Agents>> = std::sync::OnceLock::new();
pub use textgen::summarizer;
/// A design-history job in flight (checkpoint, step): counted so a test, or a shutdown, can wait for what a turn's end left running.
pub(crate) struct JobGuard(Arc<Agents>);
impl JobGuard { fn new(a: &Arc<Agents>) -> JobGuard { a.stats.jobs.fetch_add(1, Relaxed); JobGuard(a.clone()) } }
impl Drop for JobGuard { fn drop(&mut self) { self.0.stats.jobs.fetch_sub(1, Relaxed); } }
pub fn handle() -> Option<Arc<Agents>> { HANDLE.get().cloned() }

pub struct Agents { /** how many turns have begun in a thread since this hub started (`begun`) */ turns_begun: StdMutex<HashMap<String, u64>>, /** projects being removed right now: the hub starts nothing in them by itself (settle.rs) */ removing: StdMutex<std::collections::HashSet<String>>, pub hist_ends: StdMutex<HashMap<String, Arc<HistEnds>>>, pub guards: locks::Guards, renewed: locks::Renewed, /** a lock was granted (locks.rs `until_held`) */ lock_woke: tokio::sync::Notify, stopped: std::sync::atomic::AtomicBool, carry_gone: std::sync::atomic::AtomicBool, carrying: std::sync::atomic::AtomicUsize, #[cfg(test)] pub(crate) carry_early: std::sync::atomic::AtomicBool, pub copy_point: StdMutex<(Vec<(String, String, bool)>, Vec<String>)>, pub works: StdMutex<HashMap<String, work::Ctl>>, pub work_lock: tokio::sync::Mutex<()>, pub(super) launch_link_mu: tokio::sync::Mutex<()>, pub tool_sets: StdMutex<Vec<Arc<dyn mcp::ToolSet>>>, pub stopped_by: StdMutex<HashMap<String, String>>, pub hub: Arc<Hub>, pub cli: Cli, pub host: host::HostInfo, world: RwLock<World>, world_seen: AtomicUsize, preloading: std::sync::atomic::AtomicBool, preload_done: tokio::sync::Notify, #[cfg(test)] pub(crate) preload_calls: AtomicUsize, actors: StdMutex<HashMap<String, mpsc::Sender<Cmd>>>, pub stats: Stats, n: AtomicU64,
    /// threads whose Claude process holds a message it has not read (`mail_waits`)
    mail: StdMutex<std::collections::HashSet<String>>,
    pub driver_asks: StdMutex<HashMap<String, String>>, pub mcp: std::sync::OnceLock<Arc<mcp::Mcp>>, gens: StdMutex<HashMap<String, String>>, pub parked: StdMutex<HashMap<String, mcp::Parked>>, pub order_asks: StdMutex<HashMap<String, Option<crate::settings::order::Asked>>>, pub mailroom: std::sync::OnceLock<Arc<dyn mailroom::Mailroom>>, /** the memory tree (bots/recall): a thread with infinite context starts each turn fresh with its view */ pub recall: std::sync::OnceLock<Arc<dyn recall::Recall>>, /** the account manager (set by the accounts mod): a thread bound to a named account is launched through it */ pub accounts: std::sync::OnceLock<Arc<crate::settings::accounts_io::Accounts>>, cut: StdMutex<Vec<String>>, /** the selected KiCad's env for the turn being started (kicadsel.rs), set with its prompt */ pub kicad_env: StdMutex<Vec<(String, String)>>,
    /** locks.rs: background lock ticks done; with lock_tick_manual set (tests that drive locks_tick themselves) the timer loop only counts */ pub lock_ticks: AtomicU64, pub lock_tick_manual: std::sync::atomic::AtomicBool,
    /** threads whose project was restored since their last turn: a prediction that comes now is about what was there before (present/suggest.rs) */ pub restored: StdMutex<std::collections::HashSet<String>>,
    /** snapguard.rs: each running turn's snapshot and review mode */ pub turn_guards: StdMutex<HashMap<String, snapguard::TurnGuard>>,
    /** calls to the person's own MCP servers a coordinator's chat made in its turn: thread -> (turn start, calls) (bots/own.rs LOOKUPS) */ lookups: StdMutex<HashMap<String, (u64, usize)>>,
    /** idle persistent-process reap timeouts in ms (0 disables): normal threads (default 15m) vs ephemeral mailcoord-/run* threads (default 60s) (#2258) */
    idle_normal_ms: AtomicU64, idle_ephemeral_ms: AtomicU64,
    /// how long another thread's message waits for a running tool call (toolwait.rs)
    tool_wait_ms: AtomicU64,
    /// One extra reference per actor with a failed write still to retry.
    pub(crate) draining: Arc<()>,
    /// the pause between reads of streamed text (lines::PACE_MS; tests make it long)
    pace_ms: AtomicU64,
    /// from which write time on finished rows wait out that pause (lines::SLOW_WRITE_US; tests set it)
    slow_us: AtomicU64,
    /// How long a program that speaks first may say nothing after its start (agents/hungstart.rs); 0: for ever.
    hung_start_ms: AtomicU64,
    /// the threads that go on by themselves once the shared memory has room (halt_wait.rs)
    pub(crate) halt_wait: Arc<halt_wait::Waits> }

/// Default idle timeouts for persistent agent processes (`claude`, warm `agy`) between turns (#2258).
pub const DEFAULT_IDLE_PROC_SECS: u64 = 900;
pub const DEFAULT_EPHEMERAL_IDLE_SECS: u64 = 60;

/// Resolves the idle-reap duration for `thread`: ephemeral mailroom/triage threads (`mailcoord-*`, `run*`)
/// use `ephemeral_ms`, normal threads use `normal_ms`; `0` disables reaping for that class.
pub(crate) fn idle_reap_timeout_ms(thread: &str, normal_ms: u64, ephemeral_ms: u64) -> Option<Duration> {
    let ms = if crate::state::is_mail_run_id(thread) { ephemeral_ms } else { normal_ms };
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// The idle timeout when the memory all agents share is filling up (`memscope::slice_load`, percent of its cap): a warm process kept for a next
/// turn that may never come is the cheapest memory to give back, since the thread resumes its session in a new one. On Dec 24, 29 idle `agy`
/// held 7 of the slice's 30 GB while it ran at its cap and systemd-oomd killed working agents. Only ever shortens; 0 (off) stays off.
pub(crate) fn idle_under(normal: Duration, load: Option<u64>) -> Duration {
    match load.unwrap_or(0) { 0..=49 => normal, 50..=64 => normal.min(Duration::from_secs(180)), _ => normal.min(Duration::from_secs(60)) }
}
/// How often an idle actor with a live process looks again whether that load changed its timeout.
const IDLE_LOOK: Duration = Duration::from_secs(15);

fn env_secs_ms(var: &str, default_secs: u64) -> u64 {
    std::env::var(var).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(default_secs).saturating_mul(1000)
}

pub fn now_s() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
pub fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }
fn ok(id: &Value) -> Value { json!({"t":"reply","id":id,"ok":true}) }
fn err(id: &Value, e: &str) -> Value { json!({"t":"reply","id":id,"ok":false,"error":e}) }
fn set(k: String, v: String, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
/// a thread a restart cut, waiting in line to carry on
fn wait_key(th: &str) -> String { format!("carry.wait.{th}") }

impl Agents {
    /// The end captures of a thread still running (the thread's actor waits on them before starting its next turn; a test holds one).
    pub(crate) fn ends_of(&self, th: &str) -> Arc<HistEnds> { self.hist_ends.lock().unwrap().entry(th.to_string()).or_default().clone() }
    /// The account manager: the hub's own, taken from it if this start has not yet (it has, before its recovery: `start_host`).
    pub fn accounts_mgr(&self) -> Arc<crate::settings::accounts_io::Accounts> { self.accounts.get_or_init(|| crate::settings::accounts_hub::manager(&self.hub, self.cli.clone())).clone() }
    /// The uberbot's own thread or one of its mailroom lanes: carried on first after a restart, and given the most tries to start.
    pub fn priority(w: &World, th: &str) -> bool {
        let bub = w.setting("uber.bot"); if bub.is_empty() { return false }
        w.bots.get(bub.as_ref()).map_or(false, |b| !b.2 && b.1 == th) || th.starts_with(&format!("mailcoord-{bub}-")) || th.starts_with(&format!("run-{bub}-"))
    }
    /// #1287: the home whose `secrets/run` holds this hub's agents' run files (their `--mcp-config` and `--settings`), and which `clear_run_files` empties at
    /// the start: the host's home, or the hub's own when the host has none. Never a folder another hub shares: with an empty home every hub of a
    /// process wrote into, and at its start emptied, `./secrets/run`, deleting a live agent's MCP config before it was read (its tool calls then reached nothing).
    pub fn run_home(&self) -> std::path::PathBuf { if self.host.home.as_os_str().is_empty() { self.hub.cfg.home.clone() } else { self.host.home.clone() } }
    pub async fn start(hub: Arc<Hub>) -> Result<Arc<Agents>> { let h = host::HostInfo::probe(&hub.cfg.home); Agents::start_host(hub, Cli::from_env(), h).await }
    /// With the hub's own home: an empty one would be the current folder, and a provider that writes files into its home left them in the source tree.
    pub async fn start_with(hub: Arc<Hub>, cli: Cli) -> Result<Arc<Agents>> { let home = hub.cfg.home.clone(); Agents::start_host(hub, cli, host::HostInfo { home, ..Default::default() }).await }
    pub async fn start_host(hub: Arc<Hub>, cli: Cli, host: host::HostInfo) -> Result<Arc<Agents>> {
        let no_dir = cli.dir().is_none();
        let mut init_world = crate::ckpt::take("agents", &hub.store, || World::load(&hub.store)).unwrap_or_default();
        init_world.home = hub.cfg.home.to_string_lossy().into_owned();
        if init_world.seen() < hub.store.len() {
            let store = hub.store.clone();
            let had_ckpt = init_world.seen() > 0;
            init_world = tokio::task::spawn_blocking(move || {
                if let Err(e) = init_world.sync(&store) { eprintln!("agents: reading the log: {e:#}") }
                if init_world.st.len() > 2_000 {
                    let _ = init_world.st.compact_to(&crate::ckpt::dir(store.path()).join("agents_st.bin"));
                }
                // Seed ckpt/agents.json off-lock when starting without a checkpoint on a large log
                // so the periodic checkpoint task never has to clone `World` under `agents.world.blocking_read()`.
                if !had_ckpt && init_world.seen() >= 5_000 {
                    init_world.save(&store);
                }
                init_world
            }).await.unwrap_or_default();
        }
        let init_seen = init_world.seen();
        let ag = Arc::new(Agents { turns_begun: Default::default(), removing: Default::default(), lock_ticks: AtomicU64::new(0), lock_tick_manual: Default::default(), kicad_env: Default::default(), hist_ends: Default::default(), guards: Default::default(), renewed: Default::default(), lock_woke: Default::default(), stopped: Default::default(), carry_gone: Default::default(), carrying: Default::default(), #[cfg(test)] carry_early: Default::default(), hub: hub.clone(), cli, host, world: RwLock::new(init_world), world_seen: AtomicUsize::new(init_seen), preloading: Default::default(), preload_done: tokio::sync::Notify::new(), #[cfg(test)] preload_calls: AtomicUsize::new(0), actors: StdMutex::new(HashMap::new()), stats: Stats::default(), n: AtomicU64::new(0),
            mailroom: Default::default(), recall: Default::default(), accounts: std::sync::OnceLock::new(), cut: StdMutex::new(vec![]), mail: Default::default(), restored: Default::default(), driver_asks: StdMutex::new(HashMap::new()), order_asks: StdMutex::new(HashMap::new()), stopped_by: StdMutex::new(HashMap::new()), tool_sets: StdMutex::new(vec![]), works: StdMutex::new(HashMap::new()), copy_point: StdMutex::new((vec![], vec![])), work_lock: tokio::sync::Mutex::new(()), launch_link_mu: tokio::sync::Mutex::new(()), mcp: std::sync::OnceLock::new(), gens: StdMutex::new(HashMap::new()), parked: StdMutex::new(HashMap::new()), turn_guards: StdMutex::new(HashMap::new()),
            idle_normal_ms: AtomicU64::new(env_secs_ms("BACKPLANE_IDLE_PROC_SECS", DEFAULT_IDLE_PROC_SECS)),
            idle_ephemeral_ms: AtomicU64::new(env_secs_ms("BACKPLANE_EPHEMERAL_IDLE_SECS", DEFAULT_EPHEMERAL_IDLE_SECS)),
            lookups: Default::default(),
            draining: Arc::new(()),
            tool_wait_ms: AtomicU64::new(toolwait::THREAD_MAX_MS),
            pace_ms: AtomicU64::new(lines::PACE_MS), slow_us: AtomicU64::new(lines::SLOW_WRITE_US), hung_start_ms: AtomicU64::new(hungstart::limit().as_millis() as u64), halt_wait: Default::default() });
        let _ = hub.agents.set(Arc::downgrade(&ag));
        crate::present::bot_tasks::install_rpcs(&hub);
        // reap BEFORE the owner mark is set: marked children of this process (another test's, in a shared test binary) must not be taken for a dead hub's
        if no_dir && !crate::copy::on() { tokio::task::spawn_blocking(|| { let _ = proc::search_dirs(); }); } // the login shell's PATH is read now, off the workers, not inside the person's first send
        crate::startup::mark("agents: world loaded");
        let _ = ag.accounts_mgr(); // the account manager before any turn is carried on (see ACCOUNTS_WAIT)
        {
            let a = ag.clone();
            crate::ckpt::register(move |store| {
                // Fast pre-check without acquiring `agents.world` when fewer than 5,000 lines have been folded since the last save.
                let target = a.world_seen.load(Acquire);
                if !crate::ckpt::due("agents", target) { return; }
                let home = a.hub.cfg.home.to_string_lossy();
                if World::advance_checkpoint(store, &home, target) {
                    return;
                }
                // Cold fallback: no valid `ckpt/agents.json` on disk yet; seed it once from memory.
                let snap = {
                    let g = prof_lock!("agents.world", a.world.blocking_read());
                    if crate::ckpt::due("agents", g.seen()) { Some(g.clone()) } else { None }
                };
                if let Some(w) = snap { w.save(store); }
            });
        }
        let home = hub.cfg.home.to_string_lossy().into_owned(); let h2 = home.clone();
        let left = tokio::task::spawn_blocking(move || proc::reap_orphans(&h2)).await.unwrap_or(0); proc::set_owner(&home);
        if left > 0 { eprintln!("agents: ended {left} process(es) a previous hub left behind") }
        { let h3 = ag.run_home(); let n = tokio::task::spawn_blocking(move || proc::clear_run_files(&h3)).await.unwrap_or(0); if n > 0 { eprintln!("agents: removed {n} run file(s) a previous hub left behind") } } // their processes are gone (above)
        let _ = tokio::task::spawn_blocking(crate::memscope::init).await; // agents and jobs in memory scopes of their own (memscope.rs), probed once
        { let cap = ag.world.read().await.setting("memory.agent.max").to_string(); if !cap.is_empty() { crate::memscope::set_agent_cap(&cap); eprintln!("memscope: this hub's agents are capped at {cap} (Raise limit, memory.agent.max)") } }
        crate::startup::mark("agents: orphans reaped");
        { // bots live in ~/.backplane/bots/<bot>: copy what older builds kept elsewhere (folder, session history, memory) before any turn resumes
            let moves: Vec<(String, String)> = { let w = ag.world.read().await; w.bots.iter().filter(|(_, x)| !x.2).map(|(id, x)| (id.clone(), w.threads.get(&x.1).map(|t| t.worktree.clone()).unwrap_or_default())).collect() };
            let h = hub.cfg.home.clone();
            for l in tokio::task::spawn_blocking(move || crate::bots::relocate::run(&h, &moves)).await.unwrap_or_default() { eprintln!("{l}") }
        }
        let _ = ag.mcp.set(mcp::Mcp::start(&ag).await?);
        crate::startup::mark("agents: mcp started");
        if crate::copy::person_turn_allowed() { let w = ag.world().await; let n = hub.store.len(); let last = if n > 0 { hub.store.range(n.saturating_sub(50), n).unwrap_or_default() } else { vec![] }; *ag.copy_point.lock().unwrap() = (w.threads.iter().map(|(id, x)| (id.clone(), w.cwd(id), x.turn == "running")).collect(), last); } // threads running at the copy point: the live hub may still be running them
        if crate::copy::person_only() { let cleared: Vec<Value> = { let w = ag.world().await; w.threads.keys().filter(|t| !w.setting(&format!("ride.{t}")).is_empty()).map(|t| set(format!("ride.{t}"), String::new(), now_s())).collect() }; if !cleared.is_empty() { let _ = hub.commit_many(&cleared).await; } } // mail copied from the real log is not this app's to deliver to a fresh agent (any copy: copy::person_only)
        { let ev = { let w = ag.world().await; tasks::parent_backfill(&w, now_s()) }; if !ev.is_empty() { eprintln!("agents: put {} delegated thread(s) under the thread that delegated them", ev.len()); let _ = hub.commit_many(&ev).await; } }
        let repair = { let w = ag.world().await; tasks::repair_plan(&w) }; // Task.repair judges the state the hub started from, before recovery
        crate::startup::mark("agents: before recover");
        let before_recover = now_s(); // the sidebar's look baseline: a turn this start's recovery cuts is after it, so it still shows (groupname.rs)
        ag.left_tasks().await;
        ag.recover().await;
        crate::startup::mark("agents: recovered");
        { let a = ag.clone(); tokio::spawn(async move { a.say_cut_restores().await }); }
        let _ = HANDLE.set(ag.clone()); hub.set_far_mcp(Arc::new(far::FarServe(Arc::downgrade(&ag)))); tasks::watch(&ag); if !crate::guard::safe() { let a = ag.clone(); tokio::spawn(async move { a.work_rearm().await; a.left_work().await; a.locks_start() }); } if !repair.is_empty() { let a = ag.clone(); tokio::spawn(async move { a.task_repair_run(repair).await }); }
        hub.register_rpc(Arc::new(Rpc(ag.clone())));
        if let Some(d) = crate::term::driver::get(&hub) {
            let me = Arc::downgrade(&ag);
            d.set_default_wake(Arc::new(move |thread, text| {
                if let Some(ag) = me.upgrade() {
                    let thread = thread.to_string();
                    tokio::spawn(async move {
                        if ag.hub.model().await.threads.get(&thread).is_some_and(|t| !t.archived && !t.deleted) {
                            let msg = hub_id("m", now_s(), ag.seq_n());
                            let _ = ag.deliver_person(&thread, &msg, &text, vec![]).await;
                        }
                    });
                }
            }));
        }
        iconpick::start(&ag, &hub); // project icons picked by Haiku, off to the side
        groupname::start(&ag, &hub, before_recover); // sidebar group names picked by Haiku the same way (present/sections.rs)
        hub.register_http(Arc::new(devturns::DevTurns(ag.clone())));
        hub.register_http(Arc::new(devturns::AccountRetry(ag.clone())));
        hub.register_http(Arc::new(locks::Http(ag.clone())));
        wake::Wakes::start(ag.clone()).await; // wake_on / wake_list / wake_cancel
        Ok(ag)
    }

    async fn preload_range(&self, cur: usize, end: usize) -> Option<Vec<String>> {
        if end <= cur {
            return None;
        }
        #[cfg(test)]
        self.preload_calls.fetch_add(1, Relaxed);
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
    /// The world, caught up with the log. Shared across concurrent readers.
    /// Single-flight `preloading` guard deduplicates `store.range` across concurrent catch-up callers,
    /// and reads/parses every log chunk strictly OFF-LOCK so `agents.world.write()` never performs
    /// disk I/O or JSON parsing.
    pub async fn world(&self) -> impl std::ops::Deref<Target = World> + Send + '_ {
        loop {
            if self.hub.store.len() <= self.world_seen.load(Acquire) {
                let g = prof_lock!("agents.world", self.world.read().await);
                if self.hub.store.len() <= g.seen() {
                    return g;
                }
            }
            Box::pin(self.catch_up_world_off_lock()).await;
        }
    }
    async fn catch_up_world_off_lock(&self) {
        struct PreloadClaim<'a> {
            flag: &'a std::sync::atomic::AtomicBool,
            notify: &'a tokio::sync::Notify,
        }
        impl Drop for PreloadClaim<'_> {
            fn drop(&mut self) {
                self.flag.store(false, Release);
                self.notify.notify_waiters();
            }
        }
        if self.preloading.compare_exchange(false, true, Acquire, Relaxed).is_ok() {
            let _claim = PreloadClaim { flag: &self.preloading, notify: &self.preload_done };
            // Read and JSON-parse every batch (up to 4096 lines) strictly OFF-LOCK (using
            // `spawn_blocking` when the batch has >64 lines or >64 KiB of parseable bytes),
            // then fold pre-parsed values in bounded write-lock chunks so bursts of large
            // `MessagePosted`/`ActivityLogged` lines never stall concurrent readers.
            const WORLD_FOLD_CHUNK_LINES: usize = 256;
            const WORLD_PREPARSE_OFFLOAD_LINES: usize = 64;
            const WORLD_PREPARSE_OFFLOAD_BYTES: usize = 64 * 1024;
            loop {
                let cur = self.world_seen.load(Acquire);
                let total = self.hub.store.len();
                if total <= cur {
                    break;
                }
                let end = (cur + 4096).min(total);
                let Some(lines) = self.preload_range(cur, end).await else { break };
                if lines.is_empty() { break; }
                let parseable_bytes: usize = lines
                    .iter()
                    .filter(|l| crate::session::event_type(l).and_then(World::world_event_name).is_some())
                    .map(String::len)
                    .sum();
                let items = if lines.len() > WORLD_PREPARSE_OFFLOAD_LINES || parseable_bytes > WORLD_PREPARSE_OFFLOAD_BYTES {
                    let Ok(parsed) = tokio::task::spawn_blocking(move || World::preparse_lines(lines)).await else { break };
                    parsed
                } else {
                    World::preparse_lines(lines)
                };
                let mut off = 0usize;
                let mut caught_up = false;
                while off < items.len() {
                    let next = (off + WORLD_FOLD_CHUNK_LINES).min(items.len());
                    let chunk_from = cur + off;
                    let chunk = &items[off..next];
                    {
                        let mut g = prof_lock!("agents.world", self.world.write().await);
                        if g.seen() >= chunk_from && g.seen() < chunk_from + chunk.len() {
                            prof!("agents.world.sync");
                            g.apply_preparsed(&self.hub.store, chunk_from, chunk);
                            self.world_seen.store(g.seen(), Release);
                        } else {
                            self.world_seen.store(g.seen(), Release);
                            if g.seen() >= total {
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
        if self.preloading.load(Acquire) {
            notified.await;
        }
    }
    /// The exact context Backplane prepares for this provider, shared by the launch paths and inspector.
    async fn prompt_context(&self, th: &str, cwd: &str, provider: &str, model: &str, isolated: bool) -> context::Prompt {
        self.prompt_context_with(th, cwd, provider, model, isolated, None, false).await
    }
    async fn prompt_context_with(&self, th: &str, cwd: &str, provider: &str, model: &str, isolated: bool, turn_text: Option<&str>, fresh: bool) -> context::Prompt {
        let (project, bot_id, tier_ov, tier_extra, buy) = {
            let w = self.world().await;
            (
                w.threads.get(th).map(|t| t.project.clone()).unwrap_or_default(),
                w.bot(th).to_string(),
                w.setting(tier::SETTING_TIER).to_string(),
                w.setting(tier::SETTING_FRONTIER_MODELS).to_string(),
                !w.setting(&format!("buy.{th}")).is_empty(),
            )
        };
        let tier = tier::ModelTier::classify(provider, &self.model_that_runs(th, cwd, provider, model, isolated).await, &tier_ov, &tier_extra);
        let mail = crate::state::is_mail_run_id(th);
        let bot_prompt = match self.mailroom() { Some(m) => m.prompt_tiered(th, tier).await, None => String::new() };
        let (machines, tasks) = if fresh { Default::default() } else { self.dynamic_context(th).await };
        let (base_part, include_hardware) = self.prompt_base_tiered(th, cwd, tier, !bot_prompt.is_empty() || crate::bots::own::owned(&project), turn_text, machines).await;
        let mut base = format!("{base_part}{bot_prompt}");
        // a bot's own thread is told whose it is, where it works and who reads its answer (bots/own.rs)
        if let Some((_, name)) = self.world().await.place_bot(th) { base.push_str(&crate::bots::own::worker_brief(if name.is_empty() { "a bot" } else { &name }, cwd)); }
        if discovery::compact(provider) { base.push_str(discovery::GUIDE); }
        if !tasks.is_empty() { base.push_str("\n"); base.push_str(&tasks); }
        let include_cad_skills = include_hardware || buy;
        let env = skills::env_from(&self.host.user_home, &self.host.home, self.host.kistack.as_deref());
        let (cwd, provider, model) = (cwd.to_string(), provider.to_string(), model.to_string());
        let use_versions = !self.cli.test_mode();
        tokio::task::spawn_blocking(move || {
            let claude = if provider == "claude" && use_versions {
                let models = crate::settings::models::info_value();
                let version = models["about"]["claude"]["cli"].as_str().unwrap_or("");
                let settings = if isolated { Value::Null } else {
                    let dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from)
                        .unwrap_or_else(|| std::path::Path::new(&env.home).join(".claude"));
                    std::fs::read_to_string(dir.join("settings.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
                };
                context::ClaudeFiles::configured(version, &settings)
            } else { context::ClaudeFiles::default() };
            let mut p = context::Prompt::build_scoped_tiered(base, &env, &cwd, &provider, &model, &project, &bot_id, isolated, claude, tier, include_cad_skills);
            if mail { p.index.clear() } // a mail run gets no list of skills, and nothing it reads loads one (`skill_words`)
            p
        }).await.unwrap_or_default()
    }
    pub async fn prompt_for(&self, th: &str, cwd: &str) -> String {
        let (provider, raw_model) = self.world().await.threads.get(th).map(|t| (t.provider.clone(), t.model.clone())).unwrap_or_default();
        let model = crate::settings::models::sanitize_model_now(&provider, &raw_model);
        self.prompt_context(th, cwd, &provider, &model, false).await.text()
    }
    async fn refresh_kicad_env(&self) -> Option<prompt::Kicad> {
        if !self.host.live_kicad { return None }
        let env = crate::files::kicad::ipc::runtime(&self.hub).await;
        let shims = kicadsel::shims_dir(&self.host.home);
        let sel = tokio::task::spawn_blocking(move || kicadsel::select(&env, &shims, kicadsel::version_of)).await.unwrap_or_default();
        *self.kicad_env.lock().unwrap() = sel.env;
        Some(sel.kicad)
    }
    /// Resolve the active KiCad runtime for prompts and `harness_guide`: refreshes live installations
    /// so `status=checking` from startup `HostInfo::probe` is never leaked once a runtime exists.
    pub(super) async fn resolved_kicad(&self) -> prompt::Kicad {
        self.refresh_kicad_env().await.unwrap_or_else(|| self.host.kicad.clone())
    }
    async fn prompt_base_tiered(&self, th: &str, cwd: &str, tier: tier::ModelTier, is_bot: bool, turn_text: Option<&str>, machines: String) -> (String, bool) {
        let (ipc, orders, lang, buy, code, plan, th_hw, th_title, kept, begun, pi) = { let w = self.world().await;
            let t = w.threads.get(th);
            let code = t.filter(|_| w.setting(&format!("kicad.main.{th}")) == "on").map(|t| (t.worktree.clone(), t.branch.clone()));
            let th_hw = t.is_some_and(|t| t.hardware_intent);
            let th_title = t.map(|t| t.title.clone()).unwrap_or_default();
            (w.setting("kicad.ipc") != "off", w.setting("order.enabled") != "off", w.setting("agent.lang").to_string(), !w.setting(&format!("buy.{th}")).is_empty(), code, crate::plan::is_on(&w.setting(crate::plan::SETTING)), th_hw, th_title, w.setting(&pick::key(th)).to_string(), t.is_some_and(|t| !t.session.is_empty()), t.is_some_and(|t| t.provider == "pi")) };
        // Codex receives the composed turn here. Old hardware mentions in
        // injected memory, projects or triage must not switch the system prompt.
        let turn_hw = turn_text.is_some_and(|text| if is_bot {
            prompt::has_hardware_intent(&skills::own_words(text))
        } else { prompt::has_hardware_intent(text) });
        let mail = crate::state::is_mail_run_id(th);
        let (root, home, mut host) = (cwd.to_string(), self.host.home.clone(), self.host.clone());
        // the KiCad the hub has selected, resolved for this turn: the prompt names it, and the turn runs with its env and shims (kicadsel.rs)
        if let Some(k) = self.refresh_kicad_env().await { host.kicad = k; }
        tokio::task::spawn_blocking(move || {
            // KiCad's files are the main checkout's, even when this thread's folder is a worktree:
            // the agent is handed main's real paths, where its code goes, and each document's lock
            let main = crate::files::kicad::canonical::main_of(&root);
            let cad = prompt::read_cad(&main); let f = cad.canonical; let keys_path = home.join("secrets/api.env");
            let has_mech = prompt::has_mech_files(&main);
            let has_cad = !cad.kicad.is_empty() || !cad.altium.is_empty() || !f.pro.is_empty() || !f.pcb.is_empty() || !f.sch.is_empty() || has_mech;
            let greenfield = !is_bot && prompt::is_greenfield_project(&main);
            // the project's intent file counts unless it is plainly a code project; what the thread began with stays (agents/pick.rs)
            let pick = pick::Pick::now(&kept, begun, || pick::Pick::of_folder(&main, is_bot));
            let hardware_intent = th_hw || turn_hw || prompt::has_hardware_intent(&th_title) || pick.hw || !pick.code && prompt::intent_md_has_hardware_intent(&main);
            let include_hardware = has_cad || greenfield || hardware_intent;
            let locks: Vec<(String, String)> = [&f.pcb, &f.sch].into_iter().filter(|d| !d.is_empty()).map(|d| (d.clone(), crate::files::kicad::canonical::doc_lock(d))).collect();
            let design = if f.pcb.is_empty() && f.sch.is_empty() { String::new() } else if tier.is_frontier() { prompt::design_words_frontier(&main, code.as_ref().filter(|c| !c.0.is_empty()).map(|c| (c.0.as_str(), c.1.as_str())), &locks) } else { prompt::design_words(&main, code.as_ref().filter(|c| !c.0.is_empty()).map(|c| (c.0.as_str(), c.1.as_str())), &locks) };
            let keys = prompt::api_keys(&keys_path.to_string_lossy(), &prompt::key_names(&std::fs::read_to_string(&keys_path).unwrap_or_default())) + &prompt::secrets(&crate::settings::vault::names());
            // Pi is given this hub's own copy as its skills (`pi::kistack_arg`) and lists them itself
            let kistack_listed = pi && host.kistack.as_deref().is_some_and(|d| d == kistack::dir(&home) && d.join("skills").is_dir());
            let kistack = host.kistack.as_deref().map(kistack::describe);
            let altium_installed = host.altium_available();
            let text = prompt::build(&prompt::PromptEnv { fc: crate::files::kicad::stepglb::told_freecad(&host.home, &host.fc), render: host.render.clone(), kicad: host.kicad.clone(), kicad_ipc: ipc, models: host.models_text(), may_delegate: true, orders_on: orders, routing_plan: plan,
                // Keep `<kistack_skills>` in the base prompt on standard tier, and on frontier CAD/greenfield/hardware-intent turns.
                root: main, pro: f.pro, pcb: f.pcb, sch: f.sch, all: cad.kicad.join("\n"), altium_projects: cad.altium, altium_installed, design, keys, machines, buy, lang, kistack, solidcraft: match crate::solidcraft::runtime::current() { None => "", Some(r) if r.cli.is_some() => "ok", Some(_) => "missing" }, tier, has_mech, is_bot, greenfield, hardware_intent, mail, kistack_listed });
            (text, include_hardware && !mail)
        }).await.unwrap_or_default()
    }
    /// PendingChanged: the number of open asks on a thread, written after an ask opens or closes (`extra` asks counted on top).
    pub async fn pending_ev(&self, thread: &str, extra: usize, skip: &str, at: u64) -> Value {
        let n = { let w = self.world().await; w.asks.iter().filter(|(id, a)| a.thread == thread && id.as_str() != skip).count() };
        json!({"$":"PendingChanged","thread":thread,"count":n + extra,"at":at})
    }
    fn seq(&self) -> u64 { self.n.fetch_add(1, Relaxed) + 1 }

    fn actor(self: &Arc<Self>, th: &str) -> mpsc::Sender<Cmd> {
        let mut m = self.actors.lock().unwrap();
        if self.stopped.load(Relaxed) { return mpsc::channel(1).0 }
        if let Some(t) = m.get(th) { if !t.is_closed() { return t.clone() } }
        let (tx, rx) = mpsc::channel(CMD_QUEUE); m.insert(th.into(), tx.clone());
        let (ag, th) = (self.clone(), th.to_string());
        tokio::spawn(async move { Actor::new(ag, th).run(rx).await });
        tx
    }
    /// Every actor ends and takes its process (and the process's group) with it.
    /// No further turn of the restart's line is carried on (the ones already started run on). The restart-storm test calls it before it restarts the hub, so no carry lands in the
    /// instant before the cut (one carried and cut before it did anything is left stopped by design, world.rs carry_twice_once).
    #[cfg(test)]
    pub fn carry_hold(&self) { self.carry_gone.store(true, std::sync::atomic::Ordering::SeqCst) }
    /// How many turns of the restart's line are being carried on right now (their message may not be in the log yet). After `carry_hold` it only falls: a carry that had not begun
    /// when the hold was set ends at once, so zero means every carry there will be is already in the log.
    #[cfg(test)]
    pub fn carrying(&self) -> usize { self.carrying.load(std::sync::atomic::Ordering::SeqCst) }
    pub fn shutdown(&self) { self.stopped.store(true, std::sync::atomic::Ordering::SeqCst); self.hub.start_gate.end(); self.carry_gone.store(true, Relaxed); self.halt_wait.end();
        for end in self.hist_ends.lock().unwrap().values() { end.stop_waiting(); }
        self.parked.lock().unwrap().clear();
        self.driver_asks.lock().unwrap().clear();
        if let Some(d) = crate::term::driver::get(&self.hub) { d.cancel_pauses(None); }
        if let Some(m) = crate::mcpx::svc::get().filter(|m| Arc::ptr_eq(&self.hub, &m.hub)) {
            m.cancel_auth_waits(None);
        }
        self.actors.lock().unwrap().clear();
    }
    #[cfg(test)]
    pub(crate) fn set_idle_timeouts_for_test(&self, normal: Duration, ephemeral: Duration) {
        self.idle_normal_ms.store(normal.as_millis() as u64, Relaxed);
        self.idle_ephemeral_ms.store(ephemeral.as_millis() as u64, Relaxed);
    }

    /// Hub.turn then Hub.post.go: take the person's message, start or feed the thread's agent. Acknowledged after the events are durable.
    pub async fn deliver(self: &Arc<Self>, thread: &str, msg: &str, text: &str, origin: Option<(String, String, String)>, extra: Vec<Value>) -> Result<(), String> { self.deliver_as("user", thread, msg, text, origin, extra).await }
    pub async fn deliver_k(self: &Arc<Self>, person: bool, role: &str, thread: &str, msg: &str, text: &str, origin: Option<(String, String, String)>, extra: Vec<Value>, targets: Value) -> Result<(), String> {
        self.deliver_checked(None, person, role, thread, msg, text, origin, extra, targets).await
    }
    #[allow(clippy::too_many_arguments)]
    async fn deliver_checked(self: &Arc<Self>, notice: Option<String>, person: bool, role: &str, thread: &str, msg: &str, text: &str, origin: Option<(String, String, String)>, extra: Vec<Value>, targets: Value) -> Result<(), String> {
        // a home move (net/homemove.rs): what reaches a thread it carries (another bot, a routine, a room, a webhook, mail, a launched thread's report) is held
        // while it moves and delivered once at the new home; after it, what reaches the old copy goes on there
        // (words logged with what they were made for, agents/first.rs: they stop being owed in the commit that posts them)
        let owed = !msg.is_empty() && !self.world().await.setting(&first::key(thread, msg)).is_empty();
        let mut extra = extra; if owed { extra.push(first::done(thread, msg, now_s())) }
        let r = match crate::net::homemove::hold_delivery(&self.hub, thread, &json!({"thread":thread,"msg":msg,"text":text,"role":role,"person":person,"origin":origin,"extra":extra,"machineTargets":targets})).await {
            Some(r) => r, None => self.deliver_shown(notice, person, role, thread, msg, text, origin, extra, targets).await };
        // kept elsewhere (a ride, a held move), or refused and the caller says so: owed no longer either way, unless the hub is ending
        if owed && (r.is_ok() || !self.is_stopped()) && !self.world().await.setting(&first::key(thread, msg)).is_empty() { self.commit_events(vec![first::done(thread, msg, now_s())]).await }
        r
    }
    pub(crate) fn is_stopped(&self) -> bool { self.stopped.load(std::sync::atomic::Ordering::SeqCst) }
    #[allow(clippy::too_many_arguments)]
    async fn deliver_shown(self: &Arc<Self>, notice: Option<String>, person: bool, role: &str, thread: &str, msg: &str, text: &str, origin: Option<(String, String, String)>, extra: Vec<Value>, targets: Value) -> Result<(), String> {
        // the person's own message (typed in a thread or to a bot) shows in the thread from now, not only once the agent takes it: an account check
        // or a turn ahead of it held Bub's for 104 s, and the person saw their reply nowhere (Nov 11)
        let shown = role == "user" && origin.is_none() && !msg.is_empty(); let job = crate::commands::worktree::making(&self.hub, thread);
        if shown { self.hub.incoming_add(thread, msg, &crate::voice::mark::split(text).0, now_s()); }
        let r = self.deliver_go(notice, person, role, thread, msg, text, origin, extra, targets, job).await;
        if shown { self.hub.incoming_done(thread, msg); }
        r
    }
    #[allow(clippy::too_many_arguments)]
    async fn deliver_go(self: &Arc<Self>, notice: Option<String>, person: bool, role: &str, thread: &str, msg: &str, text: &str, origin: Option<(String, String, String)>, extra: Vec<Value>, targets: Value, job: Option<crate::commands::worktree::Job>) -> Result<(), String> {
        self.healthy(thread).await;
        for _ in 0..3 {
            let tx = self.actor(thread); let (reply, rx) = oneshot::channel();
            let sent = {
                let ends = self.ends_of(thread); let _line = ends.line.lock().unwrap();
                tx.try_send(Cmd::User { notice: notice.clone(), targets: targets.clone(), person, msg: msg.into(), text: text.into(), role: role.into(), origin: origin.clone(), extra: extra.clone(), presses: ends.presses.load(Relaxed), reply }.on_way(job.clone()))
            };
            if sent.is_ok() { crate::wire::beside::in_line() } // what the window asks about this thread from now on comes after it
            match sent {
                Ok(()) => return rx.await.unwrap_or_else(|_| Err("the thread's agent stopped".into())),
                Err(mpsc::error::TrySendError::Full(_)) => { self.stats.refused_full.fetch_add(1, Relaxed); return Err("too many messages are waiting for this thread".into()) }
                Err(mpsc::error::TrySendError::Closed(_)) => { self.actors.lock().unwrap().remove(thread); }
            }
        }
        Err(NO_ACTOR.into())
    }
    /// The message `id` waits for a running tool call of `thread` (agents/toolwait.rs).
    pub async fn waits_for_tool(&self, thread: &str, id: &str) -> bool { self.mail_waits(thread) && codex::ride_read(&self.world().await.setting(&format!("ride.{thread}"))).iter().any(|x| x.0 == id) }
    /// A message for `thread` waits until its running step's tool calls are over (agents/arrive.rs): a tool that only waits ends early for it.
    pub fn mail_waits(&self, thread: &str) -> bool { self.mail.lock().unwrap().contains(thread) }
    /// Ride.mcp: a running turn's Backplane tool result carries the waiting mail (once); the ride is emptied in the same commit.
    #[cfg(test)]
    pub async fn ride_take(self: &Arc<Self>, thread: &str) -> Option<String> {
        self.ride_take_gen(thread, "").await
    }
    /// Generation-checked `ride_take`: a stale tool call from an older/killed process generation never swallows the new turn's waiting mail.
    pub async fn ride_take_gen(self: &Arc<Self>, thread: &str, gen: &str) -> Option<String> {
        if crate::copy::person_only() { return None } // a copy (side-by-side or not): mail waits for the person's next message, never into a running agent
        if !gen.is_empty() && self.gen_of(thread).as_deref() != Some(gen) { return None }
        // Fast path without spawning/waking an actor when nothing rides or thread is not running.
        {
            let w = self.world().await;
            if w.setting(&format!("ride.{thread}")).is_empty() || !w.running(thread) {
                return None;
            }
        }
        // Serialize the read and clear with arrivals, turn end, Stop, and other tool results on this thread.
        let (reply, rx) = oneshot::channel();
        self.actor(thread).try_send(Cmd::TakeRide { gen: gen.into(), reply }).ok()?;
        rx.await.ok().flatten()
    }
    /// AgentStop: end the thread's agent process in ANY state (an idle Claude process too); no events. For hub-side callers (archive, delete, a provider switch); not a client method.
    pub async fn deliver_as(self: &Arc<Self>, role: &str, thread: &str, msg: &str, text: &str, origin: Option<(String, String, String)>, extra: Vec<Value>) -> Result<(), String> { self.deliver_k(false, role, thread, msg, text, origin, extra, Value::Null).await }
    /// A system message for `thread` that must not cut into a turn: delivered (Ok(true)) only when the thread is idle, else Ok(false) and nothing is posted. The
    /// uberbot's restart wake goes this way (#1246): steered into the person's own turn, its "this turn is private, say nothing" left their question unanswered.
    pub async fn deliver_system_when_idle(self: &Arc<Self>, thread: &str, msg: &str, text: &str) -> Result<bool, String> {
        if let Some(r) = crate::net::homemove::hold_delivery(&self.hub, thread, &json!({"thread":thread,"msg":msg,"text":text,"role":"system","person":false,"origin":Value::Null,"extra":[]})).await { return r.map(|_| true) }
        self.healthy(thread).await;
        let tx = self.actor(thread); let (reply, rx) = oneshot::channel();
        tx.try_send(Cmd::SystemIdle { msg: msg.into(), text: text.into(), reply }).map_err(|_| "too many messages are waiting for this thread".to_string())?;
        rx.await.unwrap_or_else(|_| Err("the thread's agent stopped".into()))
    }
    /// A message a PERSON typed (the client's turn.start): the only delivery that may start or write to a real agent in side-by-side mode.
    pub async fn deliver_person(self: &Arc<Self>, thread: &str, msg: &str, text: &str, extra: Vec<Value>) -> Result<(), String> { self.deliver_k(true, "user", thread, msg, text, None, extra, Value::Null).await }
    /// Before a turn is handed to the thread's actor (a person's message, a launch, a routine, a bot's mail, a queued start): an idle thread bound to an account known to
    /// be out moves to the provider's best healthy account (settings/driver.rs `preflight`). Here, outside the actor: the account switch stops the thread's agent, which
    /// the actor could not do while it waited on the switch.
    async fn healthy(&self, thread: &str) { if !crate::copy::person_turn_allowed() { crate::settings::driver::preflight(&self.hub, thread).await } }
    pub async fn stop(self: &Arc<Self>, thread: &str) -> Result<(), String> {
        self.ends_of(thread).stop_waiting(); // a start waiting for the pre-turn snapshot or earlier turn's checkpoint gives up now
        self.stop_process(thread, true, None).await
    }
    /// Retiring an idle process or replacing a failed connection is independent
    /// of any human decision still pending on the thread.
    pub(crate) async fn retire_process(self: &Arc<Self>, thread: &str) -> Result<(), String> {
        self.stop_process(thread, false, None).await
    }
    /// The same, for the turn that was the thread's latest at `begun`: not once another has begun, whose process it would be.
    pub(crate) async fn retire_turn(self: &Arc<Self>, thread: &str, begun: u64) -> Result<(), String> { self.stop_process(thread, false, Some(begun)).await }
    /// `stop`, for a switch of account or provider that the driver makes for that turn. Whether it is still the latest.
    pub(crate) async fn stop_turn(self: &Arc<Self>, thread: &str, begun: u64) -> bool { let _ = self.stop_process(thread, true, Some(begun)).await; self.begun(thread) == begun }
    async fn stop_process(self: &Arc<Self>, thread: &str, cancel_questions: bool, only: Option<u64>) -> Result<(), String> {
        let tx = self.actor(thread); let (reply, rx) = oneshot::channel();
        tx.try_send(Cmd::Stop { cancel_questions, only, reply }).map_err(|_| "too many requests are waiting for this thread".to_string())?; rx.await.map_err(|_| "the thread's agent stopped".to_string())
    }
    /// Wt.start / Hub.resume: an idle thread's queued `text` runs as one turn (QueueTaken, TurnChanged running). An Err but `UNSURE` means the agent did not
    /// get it (each is said before anything is logged or handed over), here and in `resume_with` and `steer`. The CALLER decides that it may (Config.held, Queue.waiting)
    /// and logs the queue events it owns; this does not check them. Not a client method: it logs no message.
    pub async fn start_queued(self: &Arc<Self>, thread: &str, text: &str) -> Result<(), String> { unpaused(self.start_k(thread, text, true, vec![], None).await) }
    async fn start_k(self: &Arc<Self>, thread: &str, text: &str, taken: bool, with: Vec<Value>, only: Option<u64>) -> Result<(), String> {
        if only.is_some_and(|n| n != self.begun(thread)) { return Err(OVERTAKEN.into()) } // before `healthy`, which may change the account
        self.healthy(thread).await;
        let tx = self.actor(thread); let (reply, rx) = oneshot::channel();
        tx.try_send(Cmd::StartQueued { text: text.into(), taken, with, only, reply }.on_way(crate::commands::worktree::making(&self.hub, thread))).map_err(|_| "too many requests are waiting for this thread".to_string())?; rx.await.unwrap_or_else(|_| Err(UNSURE.into()))
    }
    /// Task.repair: the idle parent that holds a task's result as its newest message starts its turn with it (TurnChanged running only; the caller logs TaskDelivered).
    pub async fn resume_with(self: &Arc<Self>, thread: &str, text: &str) -> Result<(), String> {
        if { let w = self.world().await; w.threads.get(thread).is_some_and(|t| t.off) } { return Err("its project was removed from Backplane".into()) }
        unpaused(self.start_k(thread, text, false, vec![], None).await)
    }
    /// Which turn is the thread's latest: how many have begun in it since this hub started. Counted where every turn begins (`Actor::write_events`).
    pub(crate) fn begun(&self, thread: &str) -> u64 { self.turns_begun.lock().unwrap().get(thread).copied().unwrap_or(0) }
    /// What a turn stopped to go on with (settings/driver.rs) starts again, and only if it is still the thread's latest: else Err `OVERTAKEN`, and nothing is logged.
    pub(crate) async fn start_again(self: &Arc<Self>, thread: &str, begun: u64, text: &str) -> Result<(), String> { self.start_k(thread, text, false, vec![], Some(begun)).await }
    /// What is logged of a turn that was stopped to go on and then did not (settings/driver.rs): only while that turn is the thread's latest and at rest. Asked and written
    /// in the thread's own order, where every turn starts, so it never ends a turn that a message began meanwhile. Whether it was written.
    pub(crate) async fn commit_at_rest(self: &Arc<Self>, thread: &str, begun: u64, ev: Vec<Value>) -> bool {
        for _ in 0..3 { // an actor that was just ending takes nothing: the next one does
            let (reply, rx) = oneshot::channel();
            if self.actor(thread).send(Cmd::AtRest { begun, ev: ev.clone(), reply }).await.is_ok() { if let Ok(done) = rx.await { return done } }
        }
        false
    }
    /// Queue.steer.k's idle branch: log TurnChanged running (a normal turn start: design baseline, checkpoint) and run `text` as a turn of its own. No stop, no "Steered" act,
    /// no QueueTaken: the rest of its queue stays, and `with` (the caller's QueueTakenOne) is logged with the start, so the message is out of the queue when its turn has started and not before. For a running turn use `steer`. A budget or quota pause is an Err here: the
    /// message still waits.
    pub async fn start_one(self: &Arc<Self>, thread: &str, text: &str, with: Vec<Value>) -> Result<(), String> { self.start_k(thread, text, false, with, None).await }
    /// Steer.go: a running non-Claude turn stops and starts again with `text`; Claude takes it in place (and starts a process if none lives). Logs TurnChanged running either way.
    /// `with`: as `start_one`.
    pub async fn steer(self: &Arc<Self>, thread: &str, text: &str, with: Vec<Value>) -> Result<(), String> {
        let tx = self.actor(thread); let (reply, rx) = oneshot::channel();
        tx.try_send(Cmd::Steer { text: text.into(), with, reply }.on_way(crate::commands::worktree::making(&self.hub, thread))).map_err(|_| "too many requests are waiting for this thread".to_string())?; rx.await.unwrap_or_else(|_| Err(UNSURE.into()))
    }
    /// Register a set of MCP tools (the bots'): listed to the threads its `list` names, called through the same gate as Backplane's own.
    pub fn add_tools(&self, s: Arc<dyn mcp::Registered>) { self.tool_sets.lock().unwrap().push(s) }
    pub fn tool_sets(&self) -> Vec<Arc<dyn mcp::ToolSet>> { self.tool_sets.lock().unwrap().clone() }
    /// Wake.ride (Ride.note + Ride.start): add a note `{id, text}` to the thread's ride, once per id. A running Claude turn takes the ride on its input at once; another running turn steers at once;
    /// an idle thread starts a turn with the ride (ActivityLogged "ride:<id>" "Delivered with a new turn: N waiting message(s)", the ride cleared).
    /// The caller owns Config.held. Logs no message of its own: the note is the agent's input, not a person's.
    pub async fn wake_ride(self: &Arc<Self>, thread: &str, id: &str, text: &str) -> Result<(), String> { self.ride_k(thread, id, text, RideMode::Steer).await }
    /// Deferred wake: wakes an idle thread and injects into a running Claude turn, but never interrupts/restarts a running non-Claude turn
    /// (keeps it in `ride.<thread>` for the next Backplane tool result or `codex_next` at turn end). Used for peer posts in a swarm.
    pub async fn ride_defer(self: &Arc<Self>, thread: &str, id: &str, text: &str) -> Result<(), String> { self.ride_k(thread, id, text, RideMode::Defer).await }
    /// Ride.note alone: a running Claude turn takes it on its input at once; any other running turn keeps it in the ride for the next tool result or
    /// next real turn (never restarting the process or triggering `codex_next` at turn end); an idle thread is NOT started.
    pub async fn ride_note(self: &Arc<Self>, thread: &str, id: &str, text: &str) -> Result<(), String> { self.ride_k(thread, id, text, RideMode::Note).await }
    async fn ride_k(self: &Arc<Self>, thread: &str, id: &str, text: &str, mode: RideMode) -> Result<(), String> {
        let mode = if self.rests(thread).await { RideMode::Note } else { mode }; // a swarm's post, a command's end: kept for the turn the person starts
        let tx = self.actor(thread); let (reply, rx) = oneshot::channel();
        tx.try_send(Cmd::WakeRide { id: id.into(), text: text.into(), mode, epoch: None, closes: None, reply }.on_way(crate::commands::worktree::making(&self.hub, thread))).map_err(|_| "too many requests are waiting for this thread".to_string())?; rx.await.unwrap_or_else(|_| Err("the thread's agent stopped".into()))
    }
    /// Stop one task the agent left running (a subagent, a background shell): its process is told stop_task; how it ended comes back on its own lines.
    pub async fn stop_task(self: &Arc<Self>, thread: &str, id: &str) -> Result<(), String> {
        let tx = self.actor(thread); let (reply, rx) = oneshot::channel();
        tx.try_send(Cmd::StopTask { id: id.into(), reply }).map_err(|_| "too many requests are waiting for this thread".to_string())?;
        rx.await.unwrap_or_else(|_| Err("the thread's agent stopped".into()))
    }
    /// #1304 `thread_reply {text}`: the calling agent's words to the person, posted in its own thread now (through its actor, so the thread's "hasn't answered" notice goes with it).
    pub async fn tool_reply(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        // `text`, as listed; Codex called it with `message` (its own word for it) and the refusal was lost in its script: either is taken
        let text = ["text", "message"].iter().find_map(|k| a.get(*k).and_then(Value::as_str).filter(|t| !t.trim().is_empty())).unwrap_or("").trim().to_string();
        if text.is_empty() { return (false, json!({"error": "text is required: thread_reply {text}"})) }
        let tx = self.actor(thread); let (reply, rx) = oneshot::channel();
        if tx.try_send(Cmd::Say { text, reply }).is_err() { return (false, json!({"error": "the thread is busy; try again"})) }
        match rx.await { Ok(Ok(msg)) => (true, json!({"posted": msg, "note": "The person sees it now. Carry on with the work."})), Ok(Err(e)) => (false, json!({"error": e})), Err(_) => (false, json!({"error": "the thread's agent stopped"})) }
    }
    /// Optional per-task budget actions (`thread.budget`): raise, set, unlimited, default, or stop.
    pub async fn budget_act(self: &Arc<Self>, thread: &str, action: &str, value: &str) -> Result<(), String> {
        let now = now_s();
        let (spent, limit) = { let w = self.world().await; (w.spent_nano(thread), budget::effective_limit_nano(&w.setting(budget::DEFAULT_KEY), &w.setting(&budget::thread_key(thread)))) };
        let mut ev = vec![];
        match action {
            "raise" | "set" => {
                let raw = if value.trim().is_empty() && action == "raise" {
                    budget::next_raise_usd(spent, limit.unwrap_or(budget::NANO_PER_USD))
                } else {
                    budget::validate_input(value).map_err(|e| e.to_string())?
                };
                ev.push(set(budget::thread_key(thread), raw.clone(), now));
                ev.push(set(budget::paused_key(thread), String::new(), now));
                let summary = if raw.is_empty() {
                    "Task budget reset to default".to_string()
                } else if action == "raise" {
                    format!("Task budget raised to ${raw}")
                } else {
                    format!("Task budget set to ${raw}")
                };
                ev.push(json!({"$":"ActivityLogged","thread":thread,"act":hub_id("bdg", now, self.seq()),"tone":"info","kind":"budget","summary":summary,"at":now}));
            }
            "unlimited" => {
                ev.push(set(budget::thread_key(thread), "off".into(), now));
                ev.push(set(budget::paused_key(thread), String::new(), now));
                ev.push(json!({"$":"ActivityLogged","thread":thread,"act":hub_id("bdg", now, self.seq()),"tone":"info","kind":"budget","summary":"Task budget removed for this thread (unlimited)","at":now}));
            }
            "default" => {
                ev.push(set(budget::thread_key(thread), String::new(), now));
                ev.push(set(budget::paused_key(thread), String::new(), now));
                ev.push(json!({"$":"ActivityLogged","thread":thread,"act":hub_id("bdg", now, self.seq()),"tone":"info","kind":"budget","summary":"Task budget reset to default","at":now}));
            }
            "stop" => {
                let _ = self.interrupt(thread).await;
                ev.push(set(budget::paused_key(thread), String::new(), now));
                ev.push(json!({"$":"ActivityLogged","thread":thread,"act":hub_id("bdg", now, self.seq()),"tone":"info","kind":"budget","summary":"Stopped at task budget limit","at":now}));
            }
            _ => return Err("budget action: raise, set, unlimited, default, or stop".into()),
        }
        self.hub.commit_many(&ev).await.map(|_| ()).map_err(|e| e.to_string())
    }
    /// Optional unattended usage-window stop actions (`thread.quota`): continue (override) or stop.
    pub async fn quota_act(self: &Arc<Self>, thread: &str, action: &str) -> Result<(), String> {
        let now = now_s();
        let paused = { self.world().await.setting(&quota::paused_key(thread)).to_string() };
        let mut ev = vec![];
        match action {
            "continue" => {
                let ov = quota::continue_override_value(&paused, now);
                ev.push(set(quota::override_key(thread), ov, now));
                ev.push(set(quota::paused_key(thread), String::new(), now));
                ev.push(json!({"$":"ActivityLogged","thread":thread,"act":hub_id("qta", now, self.seq()),"tone":"info","kind":"quota","summary":"Unattended usage stop overridden for this thread; continuing.","at":now}));
            }
            "default" => {
                ev.push(set(quota::override_key(thread), String::new(), now));
                ev.push(set(quota::paused_key(thread), String::new(), now));
                ev.push(json!({"$":"ActivityLogged","thread":thread,"act":hub_id("qta", now, self.seq()),"tone":"info","kind":"quota","summary":"Unattended usage stop restored for this thread.","at":now}));
            }
            "stop" => {
                let _ = self.interrupt(thread).await;
                ev.push(set(quota::paused_key(thread), String::new(), now));
                ev.push(json!({"$":"ActivityLogged","thread":thread,"act":hub_id("qta", now, self.seq()),"tone":"info","kind":"quota","summary":"Stopped at unattended usage limit.","at":now}));
            }
            _ => return Err("quota action: continue, default, or stop".into()),
        }
        self.hub.commit_many(&ev).await.map(|_| ()).map_err(|e| e.to_string())
    }
    pub async fn interrupt(self: &Arc<Self>, thread: &str) -> Result<(), String> { Self::interrupted(self.interrupt_sent(thread)).await }
    /// `thread.modes` made the permissions tighter: the running turn is told, when its agent can be. false: nobody will say so in the thread, so the caller does.
    pub async fn tighten(self: &Arc<Self>, thread: &str, runtime: &str) -> bool {
        let (reply, rx) = oneshot::channel(); if self.actor(thread).try_send(Cmd::Tighten { runtime: runtime.into(), reply }).is_err() { return false }
        matches!(tokio::time::timeout(MODE_ACK, rx).await, Ok(Ok(true)))
    }
    /// The Stop is in the thread's queue when this returns: what is sent to the thread from now on comes after it.
    fn interrupt_sent(self: &Arc<Self>, thread: &str) -> Result<oneshot::Receiver<Result<(), String>>, String> {
        let ends = self.ends_of(thread); let tx = self.actor(thread); let (reply, rx) = oneshot::channel();
        let _line = ends.line.lock().unwrap();
        let place = tx.try_reserve().map_err(|_| "too many requests are waiting for this thread".to_string())?; // a Stop that is refused ends nothing
        ends.presses.fetch_add(1, Relaxed); // every message ahead of it in the queue is stopped, also one whose turn has not come yet
        ends.stop_waiting(); // a start waiting for the earlier turn's checkpoint gives up now: the Stop would otherwise queue behind it
        place.send(Cmd::Interrupt { reply });
        Ok(rx)
    }
    async fn interrupted(sent: Result<oneshot::Receiver<Result<(), String>>, String>) -> Result<(), String> { sent?.await.map_err(|_| "the thread's agent stopped".to_string())? }

    /// Hub.recover.k (Rec.turn) and Carry: a turn the restart cut short is marked stopped with a note; with restart.continue on
    /// (and not repeating itself) it goes on with a message: the oldest-running BURST at once, then the rest one by one, as soon as there is room (carry.rs) and at the latest every CARRY_GAP_S, so none stays stopped and a restart with many
    /// threads does not start every agent in the same instant. Those still waiting hold `carry.wait.<thread>`, so a second restart in the meantime keeps them in line.
    pub async fn recover(self: &Arc<Self>) {
        self.worktrees_again().await; // before any turn goes on: it waits for them
        let (cut, carry, cut_threads): (Vec<Value>, Vec<String>, Vec<String>) = {
            let w = self.world().await; let now = now_s(); let zone = w.setting("tz.machine").to_string(); let mut ev = vec![]; let mut carry: Vec<(u64, String)> = vec![]; let mut cut_threads: Vec<String> = vec![]; let mut told = std::collections::HashSet::new();
            // Rec.asks: an open ask is closed unanswered and its thread told which one went unanswered. An order's question stays open, and so does a card whose
            // answer wakes its thread (`wake`): nothing of it was in memory. Not a line is written for it, so no client shows it twice and nobody is alerted again
            let stays = |a: &world::Ask| crate::settings::order::survives_restart(&a.tool) || a.wake && w.threads.get(&a.thread).is_some_and(|t| !t.archived && !t.deleted);
            let mut asks: Vec<(&String, &world::Ask)> = w.asks.iter().filter(|(_, a)| !stays(a)).collect(); asks.sort_by(|a, b| a.0.cmp(b.0));
            for (id, a) in asks {
                ev.push(json!({"$":"AskClosed","id":id,"answer":"","at":now}));
                ev.push(json!({"$":"PendingChanged","thread":a.thread,"count":w.asks.values().filter(|x| x.thread == a.thread && stays(x)).count(),"at":now})); // Pend.*: what stays open
                if w.threads.contains_key(&a.thread) { told.insert(a.thread.clone());
                    ev.push(json!({"$":"ActivityLogged","thread":a.thread,"act":hub_id("r", now, self.seq()),"tone":"error","kind":"restart","summary":format!("{}{}", rules::restart_cut(&zone, now), rules::unanswered(&a.kind, &a.tool, &a.detail)),"at":now})) }
            }
            // An agent at rest that waits for one of them (its call was answered with "awaiting person") is told once, of all of them: the note is saved in
            // its ride with the closing (`LOST`), and `lost_wake` starts its turn. Not a card the hub asked by itself (Git, a restore, checks), nor a plan
            let mut lost: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
            for (_, a) in w.asks.iter().filter(|(_, a)| !stays(a) && (a.kind == "approval" || ask::is_question_tool(&a.tool) || a.tool.starts_with("mcp_oauth:"))) {
                if w.threads.get(&a.thread).is_some_and(|t| t.turn == "completed" && !t.archived && !t.deleted) && !w.delegate_waiting(&a.thread) {
                    lost.entry(&a.thread).or_default().push(format!("- {}: {}", a.tool.split(':').next().unwrap_or(""), a.detail.lines().next().unwrap_or("").chars().take(300).collect::<String>()))
                }
            }
            for (th, mut what) in lost {
                what.sort(); let k = format!("ride.{th}");
                let text = rules::requests_lost(&what);
                ev.push(set(k.clone(), codex::ride_add_room(&w.setting(&k), &format!("{LOST}{}", hub_id("r", now, self.seq())), &text), now));
                // kept until the turn that got it is over, as an answer is: one cut before its agent read it says it again (`carry_on`)
                let k = format!("ask.last.{th}"); if w.setting(&k).is_empty() { ev.push(set(k, text, now)) }
            }
            // A delegated child may already have ended the provider turn with a
            // receipt. Its lost in-memory approval must not strand the parent.
            for child in &told {
                if w.delegate_waiting(child) {
                    ev.push(json!({"$":"TurnChanged","thread":child,"state":"interrupted","at":now}));
                    cut_threads.push(child.clone());
                }
            }
            // the background work of a thread that does not go on: its rows go (else every restart from now on says it again), and its agent hears it with the next turn, whoever starts that
            let quiet = |th: &str, t: &world::T| -> Vec<Value> {
                let rows = bg::lines(&w.setting(&format!("bg.{th}"))); if !bg::lost_new(&rows) || crate::copy::on() || crate::guard::safe() { return vec![] }
                let mut out = vec![json!({"$":"WorkSet","thread":th,"kind":"bg","rows":"","at":now})]; let k = given::key(th);
                if !t.archived && !t.deleted { let v = given::plus(&w.setting(&k), hub_id("l", now, self.seq()), bg::lost_text(&rows, "restart")); out.push(set(k, v, now)) } out
            };
            let mut ths: Vec<(&String, &world::T)> = w.threads.iter().filter(|(_, t)| t.turn == "running").map(|(th, t)| (th, &**t)).collect(); ths.sort_by(|a, b| a.0.cmp(b.0));
            for (th, t) in ths {
                if !told.contains(th) { ev.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("r", now, self.seq()),"tone":"error","kind":"restart","summary":rules::restart_cut(&zone, now),"at":now})) }
                ev.push(json!({"$":"TurnChanged","thread":th,"state":"interrupted","at":now})); cut_threads.push(th.clone());
                if !t.last_user.is_empty() { ev.push(set(format!("stopped.{}", t.last_user), "1".into(), now)) }
                ev.push(set(format!("sidebar.cut.{th}"), now.to_string(), now)); // the sidebar says "Cut by a restart" until a turn starts (present/sections.rs)
                let will = Agents::may_go_on(&w, th, t) && !th.starts_with("run") && !th.starts_with("mailcoord-"); // Ephemeral.is: nothing carries a mail run on
                if will && !crate::copy::on() && !crate::guard::safe() { carry.push((t.running_at, th.clone())) } // a hub on a copy of a log resumes no turn, whatever restart.continue says
                if !will { let (q, live) = (quiet(th, t), world::bg_live(&w.setting(&format!("bg.{th}")))); if !q.is_empty() && !live.is_empty() { ev.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("r", now, self.seq()),"tone":"error","kind":"restart","summary":rules::restart_bg(&zone, now, &live),"at":now})) } ev.extend(q) }
            }
            // a thread at rest that waited on background work of its agent (a shell, a subagent): the restart stopped it, and the agent, which ended its turn to
            // hear when it ends, would wait forever (Nov 16: an hour-long measurement lost to a deploy, found only when the person asked). It goes on, told what was lost
            for th in w.bg_waiting() {
                let t = &w.threads[&th];
                if w.setting(&wait_key(&th)) == "1" { continue } // in line already: the loop below keeps it
                ev.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("r", now, self.seq()),"tone":"error","kind":"restart","summary":rules::restart_bg(&zone, now, &world::bg_live(&w.setting(&format!("bg.{th}")))),"at":now}));
                if !crate::copy::on() && !crate::guard::safe() && Agents::may_go_on(&w, &th, t) && !th.starts_with("run") && !th.starts_with("mailcoord-") { carry.push((t.running_at, th.clone())) }
                else { ev.extend(quiet(&th, t)) }
            }
            // those the last restart left waiting: stopped already, nothing to mark, still owed their turn
            for (th, t) in w.threads.iter().filter(|(th, t)| t.turn != "running" && w.setting(&wait_key(th)) == "1") {
                let bg = !world::bg_live(&w.setting(&format!("bg.{th}"))).is_empty();
                if bg { if !crate::guard::safe() && !crate::copy::on() && Agents::may_go_on(&w, th, t) { carry.push((t.running_at, th.clone())) } continue } // background work lost: still owed
                if t.turn != "interrupted" { ev.push(set(wait_key(th), String::new(), now)); continue } // the person's own turn came and went: nothing is owed
                if crate::guard::safe() { continue } // safe mode starts nothing, and keeps the place in line for the normal start that follows
                if !crate::copy::on() && Agents::may_go_on(&w, th, t) && !th.starts_with("run") && !th.starts_with("mailcoord-") { carry.push((t.running_at, th.clone())) }
                else { ev.push(set(wait_key(th), String::new(), now)); cut_threads.push(th.clone()) }
            }
            // the uberbot and its mailroom lanes first, so the person can always reach it; then the longest running
            let mut carry: Vec<(bool, u64, String)> = carry.into_iter().map(|(at, th)| (!Agents::priority(&w, &th), at, th)).collect(); carry.sort();
            let carry: Vec<String> = carry.into_iter().map(|c| c.2).collect();
            // every one in line holds its place until its turn starts, the first burst too: a second restart (or a shutdown) before a burst thread's start is reached would otherwise strand it
            // interrupted with no mark, owed a turn nothing would ever give (the restart storm: a thread cut once and never carried on). carry_on clears the mark as it starts
            for th in carry.iter() { if w.setting(&wait_key(th)) != "1" { ev.push(set(wait_key(th), "1".into(), now)) } }
            (ev, carry, cut_threads)
        };
        if !cut.is_empty() { if let Err(e) = self.hub.commit_many(&cut).await { eprintln!("agents: recovery: {e:#}") } }
        *self.cut.lock().unwrap() = cut_threads.clone();
        for th in &cut_threads { if !carry.contains(th) { self.task_end(th, "interrupted").await; self.launch_tell(th, &[json!({"$":"TurnChanged","thread":th,"state":"interrupted","at":now_s()})], "").await } } // Rec.turn.k: a cut turn that will not carry on ends its task (a carried one is still its business)
        // the guard's last start of this hub failed: live a while before any agent starts again, so a build that dies at once does not start them every time
        let hold = crate::guard::carry_wait();
        self.lost_wake(hold, &carry).await;
        self.halt_start(hold).await;
        if hold > 0 && !carry.is_empty() {
            eprintln!("agents: {} cut turn(s) carry on in {hold} s, if this start holds", carry.len());
            let (me, carry) = (Arc::downgrade(self), carry.clone());
            tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_secs(hold)).await; if let Some(ag) = me.upgrade() { ag.carry_all(carry).await } });
            return
        }
        // in the background: a carried turn's start may wait (its account's status check, a retry), and the hub's start must never wait on it. Nov 7 it did: each carry
        // waited a minute for an account manager that only came once this start returned
        let me = self.clone(); tokio::spawn(async move { me.carry_all(carry).await });
    }
    /// The turns of the agents that `recover` left a note for, also one an earlier start saved and did not get to. A thread that carries on takes its note along.
    async fn lost_wake(self: &Arc<Self>, hold: u64, carry: &[String]) {
        if crate::copy::on() || crate::guard::safe() { return }
        let notes: Vec<(String, String, String)> = { let w = self.world().await; let on = w.setting("restart.continue");
            w.threads.iter().filter(|(th, t)| t.turn != "running" && !carry.contains(th) && !t.off && world::carry_may(t, &on))
                .filter_map(|(th, _)| codex::ride_read(&w.setting(&format!("ride.{th}"))).into_iter().find(|(id, _)| id.starts_with(LOST)).map(|(id, text)| (th.clone(), id, text))).collect() };
        if notes.is_empty() { return }
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(hold)).await;
            for (th, id, text) in notes {
                let Some(ag) = me.upgrade() else { return }; if ag.carry_gone.load(Relaxed) { return }
                if let Err(e) = ag.ride_defer(&th, &id, &text).await { eprintln!("agents: telling {th} of its lost request: {e}") }
            }
        });
    }
    /// The hub ended while a new thread's worktree was being made: it is made now. Only a thread no agent ever answered, of the last day: an older one stays as it is.
    async fn worktrees_again(&self) {
        if crate::copy::on() || crate::guard::safe() { return }
        let now = now_s();
        let ths: Vec<(String, String, String, String)> = { let w = self.world().await; w.threads.iter().filter(|(th, t)| t.env == "worktree" && t.worktree.is_empty() && t.branch.is_empty() && !t.wt_skipped && t.session.is_empty() && !t.has_assistant
            && !t.archived && !t.deleted && !t.settled && now.saturating_sub(t.act) < 86400 && !th.starts_with("improvement-"))
            .map(|(th, t)| (th.clone(), t.project.clone(), w.roots.get(&t.project).cloned().unwrap_or_default(), t.fork_of.clone())).collect() };
        for (th, project, root, src) in ths {
            let mut prefer = self.hub.setting(&format!("worktree.base.{project}")).await.unwrap_or_default();
            if prefer.is_empty() { prefer = self.hub.setting("worktree.base").await.unwrap_or_default() }
            crate::commands::worktree::again(&self.hub, &th, &root, &prefer, &src);
        }
    }
    async fn carry_all(self: &Arc<Self>, carry: Vec<String>) {
        if !carry.is_empty() {
            // Wait briefly if Enterprise is signed in with no disk cache yet and the initial
            // boot /v1/policy sync is still settling, so recovering turns don't fail closed at +361ms.
            let _ = crate::enterprise::policy::wait_for_initial_sync(
                &self.hub.cfg.home,
                crate::enterprise::policy::INITIAL_SYNC_WAIT,
            )
            .await;
        }
        let rest = carry.iter().skip(BURST).cloned().collect::<Vec<_>>();
        for th in carry.iter().take(BURST) { if self.carry_gone.load(Relaxed) { return } self.carry_on(th).await } // a shutdown (or `carry_hold`) ends the line here too
        if rest.is_empty() { return }
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut left = rest.len();
            for th in rest {
                let from = Instant::now();
                let ag = loop {
                    tokio::time::sleep(carry::STEP).await;
                    let Some(ag) = me.upgrade() else { return }; if ag.carry_gone.load(Relaxed) { return }
                    if from.elapsed() >= Duration::from_secs(CARRY_GAP_S) || ag.carry_room(left) { break ag }
                };
                ag.carry_next(&th).await; left -= 1;
            }
        });
    }
    #[cfg(not(test))] fn carry_room(&self, left: usize) -> bool { carry::Room::now().fits(left, crate::files::kicad::embed::warm_cfg()) }
    /// A test says itself whether there is room; none unless it does.
    #[cfg(test)] fn carry_room(&self, _left: usize) -> bool { self.carry_early.load(Relaxed) }
    /// One thread's turn of the queue, judged as it is now, not as it was at the restart. The person may have written to it (their turn stands), or archived it or turned restart.continue off
    /// meanwhile (it ends as a cut turn that does not carry on does).
    async fn carry_next(self: &Arc<Self>, th: &str) {
        let (waits, may) = { let w = self.world().await; let t = w.threads.get(th); (t.map_or(false, |t| t.turn == "interrupted" || (t.turn != "running" && !world::bg_live(&w.setting(&format!("bg.{th}"))).is_empty())), t.map_or(false, |t| Agents::may_go_on(&w, th, t))) };
        if waits && may { return self.carry_on(th).await }
        let _ = self.hub.commit_many(&[set(wait_key(th), String::new(), now_s())]).await;
        if waits { self.task_end(th, "interrupted").await; self.launch_tell(th, &[json!({"$":"TurnChanged","thread":th,"state":"interrupted","at":now_s()})], "").await }
    }
    /// `world::carry_may`, and what the agent may not have read counts too: with it a turn goes on that had no session yet, or that was cut before its agent did anything
    /// since the last carry (at most `given::TRIES` times, so a hub that dies of it does not go on for ever).
    fn may_go_on(w: &world::World, th: &str, t: &world::T) -> bool {
        if t.off { return false } let on = w.setting("restart.continue"); if world::carry_may(t, &on) { return true } if !given::owed(&w.setting(&given::key(th))) { return false }
        let mut t = t.clone(); t.carry_text_last = false; if t.session.is_empty() { t.session = "-".into() } world::carry_may(&t, &on)
    }
    async fn carry_on(self: &Arc<Self>, th: &str) {
        // counted before the hold is looked at (both SeqCst): a hold set after this count sees it, one set before is seen here
        use std::sync::atomic::Ordering::SeqCst;
        struct Done<'a>(&'a std::sync::atomic::AtomicUsize); impl Drop for Done<'_> { fn drop(&mut self) { self.0.fetch_sub(1, SeqCst); } }
        self.carrying.fetch_add(1, SeqCst); let _done = Done(&self.carrying);
        if self.carry_gone.load(SeqCst) { return }
        let now = now_s(); let mut id = hub_id("c", now, self.seq());
        while self.hub.has_recent_message(th, &id).await { id = hub_id("c", now, self.seq()) } // a hub killed in this same second counted from 1 too: its id is not said again, and the turn would never go on
        let note = json!({"$":"ActivityLogged","thread":th,"act":hub_id("r", now, self.seq()),"tone":"info","kind":"restart","summary":"Continuing after the restart","at":now});
        let (waited, rest, rows) = { let w = self.world().await; (w.setting(&wait_key(th)) == "1", w.threads.get(th).is_some_and(|t| t.turn != "running" && t.turn != "interrupted"), bg::lines(&w.setting(&format!("bg.{th}")))) };
        let lost = if rest { world::bg_live(&bg::show(&rows)) } else { vec![] };
        let mut extra = if waited { vec![note, set(wait_key(th), String::new(), now)] } else { vec![note] };
        // the rows go with the message that names them: the process that would have ended them is gone, and nothing says it a second time
        if !rows.is_empty() { extra.push(json!({"$":"WorkSet","thread":th,"kind":"bg","rows":"","at":now})) }
        // a turn the restart cut goes on where it was; a thread at rest is told which background work it was waiting for is gone
        let mut text = if lost.is_empty() { format!("{} {}", world::CARRY_TEXT, rules::CARRY_CUT) } else { world::bg_lost_text(&lost) };
        let ended: Vec<String> = rows.iter().filter(|l| !rest || bg::ended(l)).cloned().collect(); // a cut turn's own background work, and what had ended and was not handed over yet
        if bg::lost_new(&ended) { text += &format!("\n\n{}", bg::lost_text(&ended, "restart")) }
        { // what the cut may have kept from the agent: an answer it was being given, and that its open question needs no second one
            let w = self.world().await; let last = mcp::answer_unread(&w, th); let owed = given::read(&w.setting(&given::key(th)));
            if !last.is_empty() && !owed.iter().any(|o| o.text.contains(&last)) { text += &format!("\n\n{}, in case you had not read it yet:\n{last}", if last.starts_with("[Backplane]") { "What Backplane told you last" } else { "The person's last answer" }) }
            for (id, a) in w.asks.iter().filter(|(_, a)| a.wake && a.thread == th) { text += &format!("\n\nYour question (request {id}) is still open for the person, and the answer will wake this thread. Do not ask it again: {}", a.detail) }
        }
        // cut before its agent ever got the message (it waited for its worktree, or for the snapshot): "continue" alone would say nothing to it
        let unread = { let w = self.world().await; let owed = w.handoffs.get(th).map_or(&[][..], Vec::as_slice);
            lost.is_empty() && given::read(&w.setting(&given::key(th))).is_empty() && w.threads.get(th).is_some_and(|t| t.session.is_empty() && !t.has_assistant && if t.fork_of.is_empty() { owed.is_empty() } else { !owed.iter().any(|x| x.0.starts_with("handoff:restart:")) }) }; // a fork is still owed its source's conversation, which does not have this message
        if unread { let said = crate::commands::unread_context(&self.hub, th).await; if !said.is_empty() { let _ = self.hub.commit(&json!({"$":"TurnQueued","thread":th,"msg":format!("handoff:restart:{now}"),"text":said,"at":now})).await; } }
        if let Err(e) = self.deliver(th, &id, &text, Some(("backplane".into(), "carry".into(), String::new())), extra).await { eprintln!("agents: carrying on {th}: {e}") }
    }
}

/// The note a turn whose start failed on the accounts is started again with (`account_retry_failed`).
pub const ACCOUNT_RETRY_TEXT: &str = "[Backplane] This turn could not start because no account could take it; an account is there now, so it starts again. Continue the interrupted work from its current state.";
impl Agents {
    /// Every thread whose newest turn failed at its start on an account error, with nothing newer from anyone since: it starts again (the outside watchdog's guard, and
    /// the same rule a person's resend follows). The threads started.
    pub async fn account_retry_failed(self: &Arc<Self>) -> Vec<String> {
        let ths: Vec<String> = { let w = self.world().await; w.failed_thread_ids().map(str::to_string).collect() };
        if ths.is_empty() { return vec![] }
        // the failure is the thread's newest entry: a spawn row on the accounts, then its failed turn (the recent log is enough: the watchdog asks within a minute)
        let mut last: HashMap<String, Value> = HashMap::new();
        { let n = self.hub.store.len(); for l in self.hub.store.range(n.saturating_sub(20000), n).unwrap_or_default() { if !(l.contains("\"ActivityLogged\"") || l.contains("\"MessagePosted\"")) { continue }
            if let Ok(e) = serde_json::from_str::<Value>(&l) { if let Some(t) = e["thread"].as_str().filter(|t| ths.iter().any(|x| x == t)) { last.insert(t.to_string(), e); } } } }
        let mut out = vec![];
        for th in ths {
            let Some(e) = last.get(&th) else { continue }; if self.rests(&th).await { continue }
            if !(e["$"] == "ActivityLogged" && e["kind"] == "spawn" && account_err(e["summary"].as_str().unwrap_or(""))) { continue }
            let id = format!("t:backplane:{}", hub_id("ar", now_s(), self.seq()));
            if self.deliver(&th, &id, ACCOUNT_RETRY_TEXT, Some(("backplane".into(), "account-retry".into(), String::new())), vec![]).await.is_ok() { out.push(th) }
        }
        out
    }
}

struct Rpc(Arc<Agents>);
impl RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] { &["turn.start", "turn.interrupt", "ask.answer", "thread.retitle", "thread.btw", "thread.halt", "thread.budget", "thread.quota", "thread.restore", "thread.review", "lock.release", "lock.cancel", "work.cancel", "task.stop", "text.write", "thread.hand", "thread.deliver", "thread.context", "thread.context.mcp"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            // the hub's own requests (`/give`, from commands/give.rs): a connection (client 1 and up) could say anything there, so it is never heard
            if matches!(method, "text.write" | "thread.hand" | "thread.deliver") && who.client != 0 { return vec![err(id, "unknown method")] }
            // thread.deliver {thread, msg, text, role, person, origin, extra}: a delivery a home move held (net/homemove.rs), made as it would have been
            if method == "thread.deliver" {
                let s_ = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                if !self.0.world().await.threads.contains_key(&s_("thread")) { return vec![err(id, "unknown thread")] }
                let origin: Option<(String, String, String)> = serde_json::from_value(p["origin"].clone()).ok().flatten();
                let extra: Vec<Value> = p.get("extra").and_then(Value::as_array).cloned().unwrap_or_default();
                return vec![match self.0.deliver_k(p["person"] == true, &s_("role"), &s_("thread"), &s_("msg"), &s_("text"), origin, extra, crate::session::composer::mention::received_targets(p)).await { Ok(()) => ok(id), Err(e) => err(id, &e) }]
            }
            // text.write {system, input}: the writing model's answer ("" when it cannot be run), under the Writing setting, off to the side
            if method == "text.write" {
                let a = self.0.one_shot(p.get("system").and_then(Value::as_str).unwrap_or(""), p.get("input").and_then(Value::as_str).unwrap_or("")).await.unwrap_or_default();
                return vec![json!({"t":"reply","id":id,"ok":true,"result":{"text":a}})]
            }
            // thread.hand {thread, msg, text, from, extra}: a handoff reaches the thread as a message from another thread: a running turn is steered at once, an idle thread starts one
            if method == "thread.hand" {
                let s_ = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                if !self.0.world().await.threads.contains_key(&s_("thread")) { return vec![err(id, "unknown thread")] }
                let extra: Vec<Value> = p.get("extra").and_then(Value::as_array).cloned().unwrap_or_default();
                return vec![match self.0.inbound("user", &s_("thread"), &s_("msg"), &s_("text"), (s_("from"), "thread".into(), String::new()), extra).await { Ok(()) => ok(id), Err(e) => err(id, &e) }]
            }
            if method == "ask.answer" {
                let ask = p["id"].as_str().unwrap_or("");
                let answer = p["answer"].as_str().unwrap_or("");
                let _guard = crate::data::answering(hub, ask).await;
                if let Some(why) = crate::settings::proposal::refused_from_browser(&self.0, who.client, ask, answer).await {
                    return vec![err(id, &why)]
                }
                // A retry of a closed question is still a success. A window keeping
                // a draft needs to know that this press did not supply the answer.
                if p["receipt"] == true && !self.0.world().await.asks.contains_key(ask) {
                    let mut reply = ok(id);
                    reply["result"] = json!({"alreadyClosed": true});
                    return vec![reply]
                }
                return match crate::files::others::PERSON.scope(who.client > 0, self.0.answer(ask, answer)).await { Ok(()) => vec![ok(id)], Err(e) => vec![err(id, &e)] }
            }
            let th = p.get("thread").and_then(Value::as_str).unwrap_or("");
            if th.is_empty() || !self.0.world().await.threads.contains_key(th) { eprintln!("agents: {method} refused: unknown thread {th:?}"); return vec![err(id, "unknown thread")] } // refused, and said so on the hub's log
            if matches!(method, "thread.context" | "thread.context.mcp") {
                if who.client == 0 { return vec![err(id, "A signed-in client is required")] }
                let (cwd, provider, model) = {
                    let world = self.0.world().await;
                    let t = &world.threads[th];
                    (world.cwd(th), t.provider.clone(), crate::settings::models::sanitize_model_now(&t.provider, &t.model))
                };
                let home = hub.cfg.home.clone();
                let standalone = provider == "antigravity" && !providers::agy::pinned(&home.to_string_lossy());
                let (scan_cwd, scan_provider) = (cwd.clone(), provider.clone());
                let action = (method == "thread.context.mcp").then(|| {
                    (p["path"].as_str().unwrap_or("").to_string(), p["sha256"].as_str().unwrap_or("").to_string(), p["action"].as_str().unwrap_or("").to_string())
                });
                let mcp = tokio::task::spawn_blocking(move || {
                    use crate::mcpx::project;
                    if let Some((path, hash, action)) = action {
                        project::act(&home, &scan_cwd, &path, &hash, &action)?;
                    }
                    let blocked = standalone || project::ambient_conflict(&scan_cwd, &scan_provider, standalone).is_some();
                    Ok::<_, String>(project::scan(&scan_cwd).iter().map(|c| c.view(&home, &scan_provider, blocked)).collect::<Vec<_>>())
                }).await;
                let mcp = match mcp {
                    Ok(Ok(mcp)) => mcp,
                    Ok(Err(e)) => return vec![err(id, &e)],
                    Err(_) => return vec![err(id, "Could not read project MCP configurations")],
                };
                let binding = hub.setting(&crate::settings::accounts::binding_key(th, &provider)).await.unwrap_or_default();
                let isolated = serde_json::from_str::<Value>(&binding).ok().is_some_and(|b| b["id"].as_str().is_some_and(|s| !s.is_empty()));
                let prompt = self.0.prompt_context(th, &cwd, &provider, &model, isolated).await;
                return vec![json!({"t":"reply","id":id,"ok":true,"result":{
                    "thread":th, "provider":provider, "model":model, "cwd":cwd, "instructions":prompt.instructions,
                    "skills":prompt.skills, "mcp":mcp, "prompt":prompt.text(), "sections":{
                        "base":prompt.base, "instructions":prompt.project, "skills":prompt.index
                    }
                }})]
            }
            if method == "thread.btw" {
                let q = p.get("q").and_then(Value::as_str).unwrap_or("").trim().to_string();
                if q.is_empty() { return vec![err(id, crate::session::composer::BTW_EMPTY)] }
                if who.client > 0 {
                    if let Some(why) = crate::settings::provider_notice::send_guard(hub).await {
                        return vec![crate::settings::provider_notice::rpc_error_reply(id, why)];
                    }
                }
                let (ag, th, id2) = (self.0.clone(), th.to_string(), id.clone());
                let answer = async move { let a = ag.side_answer(&th, &q).await; json!({"t":"reply","id":id2,"ok":true,"result":{"thread":th,"q":q,"btw":a}}) };
                // nothing is logged and no turn sees it. The model may take a minute: a connection answers everything else meanwhile, and its reply comes when it comes. A caller with no socket of its own (a linked machine's) waits.
                if !hub.is_attached(who.client) { return vec![answer.await] }
                let (hub, client, id) = (hub.clone(), who.client, id.clone());
                tokio::spawn(async move { for r in crate::wire::beside::answered(id, async { vec![answer.await] }).await { crate::session::record_answer(client, "thread.btw", &r); hub.push(client, r); } });
                return vec![]
            }
            if method == "thread.retitle" { // the thread menu's Regenerate title: the person asked, so it replaces even a title they typed
                let ag = self.0.clone(); let th = th.to_string(); let r = ag.retitle(&th, None, true).await;
                return vec![match r { Ok(t) => json!({"t":"reply","id":id,"ok":true,"result":{"title":t}}), Err(e) => err(id, &e) }]
            }
            if method == "thread.budget" { // optional per-task budget actions (agents/budget.rs): raise, set, unlimited, default, stop
                let g = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                return vec![match self.0.budget_act(th, &g("action"), &g("value")).await { Ok(()) => ok(id), Err(e) => err(id, &e) }]
            }
            if method == "thread.quota" { // optional unattended usage-window stop actions (agents/quota.rs): continue, default, stop
                let g = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                return vec![match self.0.quota_act(th, &g("action")).await { Ok(()) => ok(id), Err(e) => err(id, &e) }]
            }
            if method == "thread.halt" { // a halt card's action (halt.rs): resume, raise, compact, fresh, stop
                let g = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                return vec![match self.0.halt_act(th, &g("act"), &g("do")).await { Ok(()) => ok(id), Err(e) => err(id, &e) }]
            }
            if method == "thread.restore" { // a user message's Restore to before this (snapguard.rs): the person pressed it and confirmed
                let turn = p.get("turn").and_then(Value::as_u64).unwrap_or(0);
                return vec![match crate::files::others::PERSON.scope(who.client > 0, self.0.restore_pressed(th, turn, p.get("commit").and_then(Value::as_str).unwrap_or(""))).await { Ok(()) => ok(id), Err(e) => err(id, &e) }]
            }
            if method == "thread.review" { // the review bar's Allow edits / Read-only again (snapguard.rs, #1305): the person's press, logged
                return vec![match self.0.review_set(th, p.get("on").and_then(Value::as_bool).unwrap_or(false)).await { Ok(()) => ok(id), Err(e) => err(id, &e) }]
            }
            if method == "task.stop" { // the thread's panel: Stop on one subagent or background shell
                return vec![match self.0.stop_task(th, p.get("id").and_then(Value::as_str).unwrap_or("")).await { Ok(()) => json!({"t":"reply","id":id,"ok":true,"result":{}}), Err(e) => err(id, &e) }]
            }
            if matches!(method, "lock.release" | "lock.cancel" | "work.cancel") { // the thread's panel: what the agent's own tool would do, for the person
                let (ok_, b) = match method { "lock.release" => self.0.tool_lock_release(th, p).await, "lock.cancel" => self.0.tool_lock_cancel(th, p).await, _ => self.0.tool_work_cancel(th, p).await };
                return vec![if ok_ { json!({"t":"reply","id":id,"ok":true,"result":b}) } else { err(id, b["error"].as_str().unwrap_or("refused")) }]
            }
            let r = match method {
                // a home move (net/homemove.rs) holds a message to a thread it carries, and sends one to the old copy of a moved thread on to the new home
                "turn.start" => match crate::net::homemove::intercept(&self.0.hub, th, p, matches!(who.gen.as_str(), "far" | "home")).await { Some(r) => r, None => self.0.turn_start(who, th, p).await },
                _ => { let was = self.0.world().await.running(th); let sent = self.0.interrupt_sent(th);
                    // the hold on the thread's mail is written before the window's next request is let through: a message sent after this Stop finds it, never the other way round
                    if let Some(m) = self.0.mailroom() { m.stopping(th).await }
                    crate::wire::beside::in_line();
                    let r = Agents::interrupted(sent).await;
                    // the person's own Stop: they are looking at the stop they chose, so it is no "Needs you" (state/visible.rs `looked`); a Stop of
                    // a thread that is not running writes nothing (law interrupt_idle_nothing)
                    if r.is_ok() && was { self.0.commit_events(vec![rules::stop_seen(th, now_s())]).await } r }
            };
            match r {
                Ok(()) => vec![ok(id)],
                Err(e) if e == crate::settings::provider_notice::SEND_GUARD_ERROR => {
                    vec![crate::settings::provider_notice::rpc_error_reply(id, &e)]
                }
                Err(e) => vec![err(id, &e)],
            }
        })
    }
}
/// Claude's own tools that are taken away now: by the company's policy, or because the thread is a coordinator's chat (`Agents::denied`).
fn claude_denies(d: providers::Denied) -> Vec<String> {
    let tools: [(bool, &[&str]); 4] = [(d.shell, &["Bash"]), (d.write, &["Write", "Edit", "MultiEdit", "NotebookEdit"]), (d.search, &["WebSearch"]), (d.fetch, &["WebFetch"])];
    tools.into_iter().filter(|(no, _)| *no).flat_map(|(_, names)| names.iter().map(|n| n.to_string())).collect()
}
impl Agents {
    /// What `th`'s agent program starts without: what the company's policy takes away, and what a coordinator's chat leaves to its threads (bots/own.rs).
    async fn denied(&self, th: &str, pol: &crate::enterprise::policy::PolicyState) -> providers::Denied {
        let d = providers::Denied::by(pol);
        if self.world().await.coordinates(th) { d.and(crate::bots::own::NATIVE) } else { d }
    }
    /// `turn.start` for a thread of this hub: the person's message (counted by the star nudge, mentions told), or the hub's own.
    async fn turn_start(self: &Arc<Self>, who: &Caller, th: &str, p: &Value) -> Result<(), String> {
        {
                    let shown = p.get("text").and_then(Value::as_str).unwrap_or("");
                    // `agentText` (the phone data API: the text with the paths of the images attached) is what the agent is told and the message carries; `attachments` (their metadata) ride as a MessageAttached event in the same commit
                    let text = p.get("agentText").and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(shown);
                    // dictated (voice/mark.rs): the agent is told it was spoken, by whom it was heard and which words to doubt; every provider alike
                    let spoken = p.get("voice").and_then(crate::voice::mark::Meta::of).map(|m| crate::voice::mark::wrap(text, &m));
                    let text = spoken.as_deref().unwrap_or(text);
                    let msg = p.get("msg").and_then(Value::as_str).filter(|m| !m.is_empty()).map(str::to_string).unwrap_or_else(|| hub_id("m", now_s(), self.seq()));
                    let retry = p.get("retry").and_then(Value::as_bool).unwrap_or(false);
                    let attached: Vec<Value> = p.get("attachments").filter(|a| a.as_array().map_or(false, |x| !x.is_empty())).map(|a| vec![json!({"$":"MessageAttached","thread":th,"msg":msg,"attachments":a,"at":now_s()})]).unwrap_or_default();
                    // `/restore [turn]` from the person: the hub puts the project back to before that turn itself, no agent turn (snapguard.rs)
                    if who.client > 0 && !retry {
                        if let Some(n) = snapguard::restore_command(text) { return crate::files::others::PERSON.scope(who.client > 0, self.restore_command(th, n)).await }
                        if let Some(n) = snapguard::revert_command(text) { return crate::files::others::PERSON.scope(who.client > 0, self.restore_revert(th, n)).await }
                    }
                    if who.client > 0 && who.gen != "home" && !retry && (!text.trim().is_empty() || !attached.is_empty()) {
                        if let Some(why) = crate::settings::provider_notice::send_guard(&self.hub).await {
                            return Err(why.to_string());
                        }
                    }
                    // Backplane Enterprise LLM policy check before accepting a new turn.
                    if let Some((prov, model, effort)) = {
                        let w = self.world().await;
                        w.threads.get(th).map(|t| (t.provider.clone(), t.model.clone(), w.setting(&format!("effort.{th}")).to_string()))
                    } {
                        let ent_pol = crate::enterprise::policy::wait_for_initial_sync(
                            &self.hub.cfg.home,
                            crate::enterprise::policy::INITIAL_SYNC_WAIT,
                        )
                        .await;
                        if let Err(denial) = ent_pol.check_llm(&prov, &model, None, &effort) {
                            return Err(denial.message);
                        }
                    }
                    // passed on by another hub, whose phone may send it again long after: posted once, as `message.send` does for this hub's own (data/posted.rs)
                    // (a Retry pressed twice names one message too: the second waits for nobody and posts nothing)
                    let named = p["msg"].as_str().is_some_and(|m| !m.is_empty());
                    let _copy = match (retry && named).then(|| resend::OnWay::take(&self.hub, th, &msg)) { Some(None) => return Ok(()), c => c.flatten() };
                    let passed = (matches!(who.gen.as_str(), "far" | "home") || retry) && named;
                    if passed { if crate::data::posted::find(&self.hub, th, &msg).await.is_some() { return Ok(()) } crate::data::posted::note(&self.hub, th, &msg).await }
                    // the person's words take the thread's browser page back to its agent before the turn that reads them
                    if !retry && (who.client > 0 || matches!(who.gen.as_str(), "far" | "home")) { if let Some(d) = crate::term::driver::get(&self.hub) { d.person_spoke(th).await } }
                    let targets = if matches!(who.gen.as_str(), "far" | "home") { crate::session::composer::mention::received_targets(p) } else { Value::Null };
                    let r = if who.client > 0 && !retry && !text.trim().is_empty() {
                        // the star nudge counts this prompt in the same commit; the offer (the fifth) goes to this connection after it
                        let (mut extra, offer) = crate::statehost::policies().map(|p| p.star_prompt(&msg, now_s())).unwrap_or((vec![], None));
                        extra.extend(attached);
                        let notice = crate::files::history_guard::notice(&self.hub, th).await;
                        let r = self.deliver_checked(notice, true, "user", th, &msg, text, None, extra, targets.clone()).await; if r.is_ok() { if let Some(f) = offer { self.hub.push(who.client, f); } }
                        // Bots.mentions: fan out `@bot` and `#room` mentions asynchronously once the person's message is durable so `turn.start` (and the client's WebSocket) never blocks on waking bots, swarm members or filing mail.
                        let words = refs::mention_text(text, false);
                        if r.is_ok() && (words.contains('@') || words.contains('#')) {
                            if let Some(m) = self.mailroom() {
                                let (bots, rooms): (Vec<String>, Vec<String>) = {
                                    let w = self.world().await;
                                    let mut bots = vec![]; let mut rooms = vec![];
                                    for (h, _) in refs::found(&w, th, &words, true) {
                                        if h.kind == "bot" && !h.id.contains('@') { bots.push(h.id); }
                                        else if h.kind == "room" { rooms.push(h.id); }
                                    }
                                    (bots, rooms)
                                };
                                if !bots.is_empty() || !rooms.is_empty() {
                                    let (th, text) = (th.to_string(), text.to_string());
                                    tokio::spawn(async move {
                                        if !bots.is_empty() {
                                            let hint = refs::delivery_hint(&text, &targets);
                                            m.mentions(&th, bots, &format!("{text}{hint}")).await
                                        }
                                        if !rooms.is_empty() { m.room_mentions(&th, rooms, &text, targets).await }
                                    });
                                }
                            }
                        }
                        r
                    } else { self.deliver_k(false, "user", th, &msg, text, None, attached, targets).await };
                    if passed && r.is_ok() { crate::data::posted::done(&self.hub, th, &msg).await }
                    r
        }
    }
}


/// A thread whose creation asked for a worktree (a branch) or that is an improvement thread must not fall back to its project folder.
/// A thread's folder that vanished (a removed worktree) never stops a turn: it is made again as a fresh git worktree of the project (detached at HEAD),
/// else as a plain folder, so threads, bots and restarts always have somewhere to run.
/// A project's own folder (moved, deleted, a drive not mounted) is never made again: the turn says so and starts nothing.
async fn remake_folder(cwd: &str, root: &str) -> Result<(), String> {
    let p = std::path::Path::new(cwd);
    if cwd.is_empty() { return Err("the thread has no folder".into()) }
    // asked first: starting an agent in a folder that does not answer would hold this thread, and with it every start and every read of the environment
    for d in [root, cwd] { if std::path::Path::new(d).is_absolute() { crate::files::reach::ask(d).await?; } }
    if let Some(why) = folder_gone(cwd, root) { return Err(why) }
    if p.is_dir() { return Ok(()) }
    if !crate::copy::on() && !root.is_empty() && std::path::Path::new(root).join(".git").exists() {
        if let Some(parent) = p.parent() { let _ = std::fs::create_dir_all(parent); }
        let _ = crate::files::git::worktree_prune(root).await;
        let w = crate::files::git::checkout_workers(root, crate::files::git::run_ro(root, &["config", "--get", "checkout.workers"]).await.code == 0);
        let several: Vec<&str> = w.iter().flat_map(|w| ["-c", w.arg.as_str()]).collect(); let several = &several;
        let _ = crate::files::git::add_again(root, &["--detach", cwd, "HEAD"], |args| async move {
            let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, crate::settings::tools_install::git_program()); c.arg("-C").arg(root).args(several).args(["worktree", "add"]).args(args);
            match crate::proc::output(&mut c).await { Ok(o) => crate::files::git::Ran::of(o.status.code().unwrap_or(1), String::from_utf8_lossy(&o.stderr)), Err(e) => crate::files::git::Ran::of(127, e.to_string()) }
        }).await;
    }
    if !p.is_dir() { std::fs::create_dir_all(p).map_err(|e| format!("its folder {cwd} is gone and could not be made again: {e}"))? }
    Ok(())
}
pub(crate) const FOLDER_GONE: &str = "The project folder is gone: ";
/// Why a turn in `cwd` cannot start: the project's folder `root` is not there and `cwd` is in it. None on a copy (root "/") or a folder elsewhere.
pub(crate) fn folder_gone(cwd: &str, root: &str) -> Option<String> {
    #[cfg(test)] crate::files::reach::tests::held_in(root);
    let r = std::path::Path::new(root);
    if crate::copy::on() || root.is_empty() || !r.is_absolute() || !std::path::Path::new(cwd).starts_with(r) || r.is_dir() { return None }
    Some(format!("{FOLDER_GONE}{root}. Put it back or choose its new location on the computer."))
}
/// A turn's text with the skills its `said` words name made real (skills.rs); `who`: the provider, the model, the project and the bot.
fn skill_text(host: &host::HostInfo, cwd: &str, text: &str, said: &[skills::Said], who: [&str; 4], isolated: bool) -> String {
    let codex = who[0] == "codex"; if !text.contains('$') || said.is_empty() && !codex { return text.to_string() }
    let env = skills::env_from(&host.user_home, &host.home, host.kistack.as_deref()); let all = skills::index(&env, cwd);
    let names = if codex { skills::codex_names(&all, &env) } else { vec![] };
    skills::prepare_said(text, said, &skills::for_thread(&all, who[0], who[1], who[2], who[3]), &names, who[0], isolated)
}
/// How a start that failed reads: the folder that is gone says only that.
fn start_failed(cli: &str, e: &str) -> (String, &'static str) { if e.starts_with(FOLDER_GONE) { (e.to_string(), "git") } else { (format!("could not start {cli}: {e}"), "spawn") } }
/// A thread that waits for its worktree before it starts: made with a branch, or an improvement thread. One whose job found no repository (`skipped`) runs in the project folder.
fn wants_worktree(id: &str, branch: &str, env: &str, skipped: bool) -> bool { !skipped && (id.starts_with("improvement-") || (!branch.is_empty() && env != "local")) }
/// Whether a Codex top-level `error` event reports a missing/unresumable rollout (narrower than `session_gone` so recoverable
/// startup warnings such as an MCP HTTP 404 "Session not found" cannot discard a valid session before `thread.started`).
pub(crate) fn codex_error_session_gone(err: &str) -> bool {
    let l = err.to_ascii_lowercase();
    l.contains("no rollout found for thread")
        || l.contains("rollout not found")
        || (l.contains("thread/resume")
            && (l.contains("thread not found")
                || l.contains("no rollout found")
                || l.contains("list_turns is not supported")
                || (l.contains("code -32601") && l.contains("not supported"))))
}
/// Whether a provider's error says the session/conversation it was asked to resume no longer exists.
pub(crate) fn session_gone(err: &str) -> bool {
    if codex_error_session_gone(err) {
        return true;
    }
    let l = err.to_ascii_lowercase();
    if l.contains("no conversation found with session id")
        || l.contains("no recorded session found")
        || l.contains("session not found")
        || l.contains("conversation not found")
    {
        return true;
    }
    // e.g. Antigravity (`agy`): `conversation "1dc9129b-3d61-464e-9673-8010422a9e76" not found`
    for prefix in ["conversation \"", "conversation '", "session \"", "session '", "thread \"", "thread '"] {
        let quote = prefix.as_bytes()[prefix.len() - 1] as char;
        let mut rest = l.as_str();
        while let Some(i) = rest.find(prefix) {
            let after = &rest[i + prefix.len()..];
            if let Some(end) = after.find(quote) {
                let id = &after[..end];
                let tail = &after[end + 1..];
                if !id.is_empty() && !id.chars().any(char::is_whitespace) && tail.trim_start().starts_with("not found") {
                    return true;
                }
            }
            rest = after;
        }
    }
    false
}
/// Maximum bounded retries when `codex exec resume` hits a transient thread-store active-writer conflict (#2382).
pub(crate) const WRITER_LOCK_RETRIES: u32 = 3;
/// Bounded backoff before retrying a `codex exec resume` that hit an active-writer conflict (#2382).
pub(crate) fn writer_lock_backoff(attempt: u32) -> Duration {
    match attempt {
        0 => Duration::from_millis(150),
        1 => Duration::from_millis(300),
        _ => Duration::from_millis(600),
    }
}
/// Whether a Codex startup/resume error reports a transient thread-store writer lock conflict
/// (`thread-store conflict: thread <id> already has an active writer`, #2382).
pub(crate) fn codex_active_writer_conflict(err: &str) -> bool {
    err.to_ascii_lowercase().contains("already has an active writer")
}
/// The error message from a Codex-shaped `turn.failed` event (`error.message` or `message`).
fn codex_fail_msg(v: &Value) -> &str {
    v.get("error").and_then(|e| e.get("message")).and_then(Value::as_str)
        .or_else(|| v.get("message").and_then(Value::as_str))
        .unwrap_or("")
}
struct Live { input: mpsc::Sender<String>, pid: u32, key: String, /** Claude: how much its mode lets it do now (`plan::freedom`), None in plan mode and for the others */ freedom: Option<u8>, /** Claude: it can ask the person (it was not started with Full access) */ asks: bool, /** Claude: its running turn was made tighter than it was started, and it said yes */ tightened: bool, speed: &'static str, person: bool, _busy: Option<crate::settings::accounts_hub::Busy> }
struct StopWait { stopping: proc::Stopping, _busy: Option<crate::settings::accounts_hub::Busy> }
impl StopWait { async fn wait_mut(&mut self) { let _ = self.stopping.wait_mut().await; } }
async fn wait_stop_opt(s: &mut Option<StopWait>) { match s { Some(st) => st.wait_mut().await, None => std::future::pending().await } }

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum HistJob { Start(String, String), Step(String, String), End(String) }
const HIST_CAP: usize = 256; const HIST_STEPS_MAX: usize = 128;
const HIST_IDLE: Duration = Duration::from_secs(300); const HIST_JOB: Duration = Duration::from_secs(120);
/// The worker behind `hist`: jobs one at a time in arrival order; ends when idle for `idle` or when every sender is gone; gives a job up after `per_job`.
/// A capture takes the files as they are when it runs, so the steps that already wait behind one as it begins have nothing left to find: that one stands for them, and for
/// the first of their calls, as before. Each ran all the same, up to HIST_STEPS_MAX of them, and the next turn waits for the end behind them: 1.2 s apiece outside a git
/// repository on Windows, so a bot stood still for up to two minutes after a turn of many quick calls.
pub(crate) async fn hist_worker<F, Fut>(mut rx: mpsc::Receiver<(Option<JobGuard>, HistJob)>, idle: Duration, per_job: Duration, mut run: F) where F: FnMut(HistJob) -> Fut, Fut: std::future::Future<Output = ()> {
    let mut next = None;
    loop {
        let got = match next.take() { Some(x) => Ok(Some(x)), None => tokio::time::timeout(idle, rx.recv()).await };
        match got {
            Ok(Some((_g, j))) => {
                if let HistJob::Step(cwd, _) = &j { while let Ok(x) = rx.try_recv() { if !matches!(&x.1, HistJob::Step(c, _) if c == cwd) { next = Some(x); break } } }
                if tokio::time::timeout(per_job, run(j.clone())).await.is_err() { eprintln!("agents: a design-history capture ({j:?}) took more than {per_job:?}: no longer waited for (its git child, if started, is not killed), the later ones go on") }
            }
            _ => break,
        }
    }
}
/// The turn-end captures (step and checkpoint) not yet finished: the next turn's agent is not started while one is, so the files it writes are never inside the earlier turn's checkpoint.
#[derive(Default)]
pub(crate) struct HistEnds { n: std::sync::atomic::AtomicUsize, done: tokio::sync::Notify, /** counts the Stops sent to the thread: a start that waits gives up when it changes */ stops: std::sync::atomic::AtomicU64, stopped: tokio::sync::Notify,
    /// Counts the Stops pressed alone (`stops` also those of an account switch or an archive, which do not take back a message). Read and raised under `line`, with the
    /// message or the Stop put in the queue at the same time: a message with another number than now has a Stop behind it.
    presses: std::sync::atomic::AtomicU64, line: std::sync::Mutex<()>,
    /// Serializes opening a prompt and cancelling this thread's prompts. Never held while waiting on the person.
    prompts: Arc<tokio::sync::Mutex<()>>,
    /// A tool may still be applying an approved action after its card closed.
    pending_results: AtomicUsize,
}
impl HistEnds {
    /// The person pressed Stop: a start waiting for the capture is cancelled (nothing is spawned; the Stop itself ends the turn).
    pub(crate) fn stop_waiting(&self) { self.stops.fetch_add(1, Relaxed); self.stopped.notify_waiters() }
    pub(crate) fn stop_gen(&self) -> u64 { self.stops.load(Relaxed) }
    pub(crate) async fn stopped_since(&self, gen: u64) { loop { let w = self.stopped.notified(); tokio::pin!(w); w.as_mut().enable(); if self.stops.load(Relaxed) != gen { return } w.await } }
}
/// How long a thread's first turn waits for its worktree before it says so, and in all.
const WT_SAY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
const WT_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 15 } else { 600 });
/// How long a turn waits for the earlier one's checkpoint before saying so.
const CKPT_SAY: Duration = Duration::from_secs(2);
/// Waits (at most HIST_JOB) for the earlier turn's end captures: called before a turn's input reaches the agent. Past `say` (CKPT_SAY) it logs an activity, so a queued turn
/// waiting on a huge work tree does not look stuck.
/// Returns false when a Stop came since `stop_gen` (captured before releasing the caller): the start is cancelled.
async fn ends_settled(e: Arc<HistEnds>, ag: Arc<Agents>, th: String, say: Duration, stop_gen: u64) -> bool {
    let wait = |e: Arc<HistEnds>| async move { loop { let w = e.done.notified(); tokio::pin!(w); w.as_mut().enable(); if e.n.load(Relaxed) == 0 { return } w.await } };
    let ended = tokio::select! { r = tokio::time::timeout(say, wait(e.clone())) => r.is_ok().then_some(true), _ = e.stopped_since(stop_gen) => Some(false) };
    if let Some(go) = ended { return go }
    let now = now_s();
    ag.commit_events(vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("k", now, ag.seq()),"tone":"info","kind":"checkpoint","summary":"Saving the last turn's checkpoint\u{2026}","at":now})]).await;
    tokio::select! { _ = tokio::time::timeout(HIST_JOB.saturating_sub(say), wait(e.clone())) => true, _ = e.stopped_since(stop_gen) => false }
}
struct EndDone(Arc<HistEnds>);
impl Drop for EndDone { fn drop(&mut self) { self.0.n.fetch_sub(1, Relaxed); self.0.done.notify_waiters() } }
/// `Actor::before`.
struct Before { flags: [bool; 5], cx: Cx, names: [String; 6], limit_seen: Option<crate::settings::fallback::Limit>, given: given::Given, owed: Vec<(String, String)>, tries: u32 }
/// Finished output that the log refused. Never replay a command, a question,
/// a tool call or a setting from a failed batch. Bound both text and row count.
#[derive(Default)]
struct UnsavedOutput {
    rows: Vec<Value>,
    bytes: usize,
    warned: bool,
}
impl UnsavedOutput {
    fn keep(&mut self, events: impl Iterator<Item = Value>, th: &str, ag: &Agents) {
        for e in events {
            if e["thread"] != th { continue }
            if e["personTurn"].is_boolean() { self.rows.push(e); continue } // whose the words after it are (audience.rs)
            if e["$"] == "TurnChanged" && e["_end"] == true {
                // A new turn cannot be accepted until the previous end is saved.
                if !self.rows.iter().any(|r| r["$"] == "TurnChanged") { self.rows.push(e) }
                continue
            }
            if e["$"] == "MessagePosted" && e["role"] == "assistant" {
                let n = e["text"].as_str().map_or(0, str::len) + e["msg"].as_str().map_or(0, str::len);
                if self.rows.len() < 64 && self.bytes + n <= LIVE_CAP {
                    self.bytes += n;
                    self.rows.push(e);
                    continue
                }
            } else if e["$"] != "ActivityLogged" { continue }
            if self.warned { continue }
            self.warned = true;
            let now = now_s();
            self.rows.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("io", now, ag.seq()),
                "tone":"error","kind":"storage","summary":"Backplane could not save all of the agent’s output. Check the free space on disk.","at":now}));
        }
    }
}

struct Actor {
    /** `quota_pause_if_reached` logged a pause of its own (not one the thread was in already) */ paused_anew: bool,
    hist_ends: Arc<HistEnds>, /** the Stops there were when the command being handled began (`HistEnds::stop_gen`) */ stops_then: u64, /** a Stop ended the last start while it chose its login */ cut: bool, /** a Stop stands behind the message being handled */ late: bool, /** its effort and speed, as they were when it was taken in */ dials: Option<(String, String)>, /** the effort and speed of the last start: a second one for the same message is made with them, whatever was chosen since */ ran: Option<(String, String)>, /** the person's messages a Stop took back before an agent got them, and whether each was still in the queue: `interrupt` names them */ back: Vec<(String, bool)>,
    /** the hand-overs the turn being started takes along: put back when a Stop ends its start */ owed: Vec<(String, String)>,
    /// The reply of the command being handled, until it is sent: sent early (the events are durable) when the turn has to wait for the earlier turn's end capture, so the caller is not held for it
    early: Option<oneshot::Sender<Result<(), String>>>,
    /// The worktree job that ran when the command being handled was sent (`Cmd::Way`).
    wt_job: Option<crate::commands::worktree::Job>,
    hist_tx: Option<mpsc::Sender<(Option<JobGuard>, HistJob)>>, /** whether `jobs_start` queued a turn start capture for the current turn */ hist_started: bool, person: bool, /** the newest turn here is the person's own press (Copy.turns) */ pressed: bool,
    guess: crate::present::suggest::Guess, /** the newest turn is one the person's message began, not a wake or a queued start: a process started for it is asked for the next prompt (suggests) */ by_person: bool,
    ag: Arc<Agents>, th: String, cx: Cx, live_proc: Option<Live>,
    lines: Option<proc::Lines>, exit: Option<oneshot::Receiver<Exit>>,
    /// Stopped non-Claude process still exiting on SIGTERM (awaited before `codex_run` spawns a resume so `~/.codex/thread-writer-locks` is released, #2382).
    pending_stop: Option<StopWait>,
    live: String, live_gen: u64, ahead: String, last_user: String, recent: VecDeque<String>, pacing: Option<Instant>, rid: u64,
    cwd: String, cmds: cmds::Cmds, sent: VecDeque<(String, String, String)>, wait: String, /** what the agent may not have read yet (given.rs) */ given: given::Given, work_last: bool, prog: bg::Prog, heard: Instant,
    /// Codex-shaped threads: one process per turn; the thread's provider, model and runtime; a ride waiting when the turn ended
    codex: bool, prov: String, model: String, runtime: String, next_ride: bool, driver: Option<Box<dyn providers::Driver>>, asked: HashMap<String, Value>,
    /// Claude: the session id the process was started with (`--resume`, "" for a new one; cleared once it says init), the message that started it (msg, text, what the agent gets), and a count of starts
    auto: bool, arrive: arrive::Arrive, resumed: String, spawn_in: Option<(String, String, String)>, /** an input with a `$` in it and its words that may name a skill: the same input made again has them still (`skill_words`) */ typed: (String, Vec<skills::Said>), spawn_n: u64,
    /// The tries a start that could not get an account has had (`account_retry`); 0 once a process starts
    acct_tries: u32,
    /// tool calls of the running turn that have not ended, by the provider's own events, and the automatic messages that wait for them (toolwait.rs)
    tools: toolwait::Tools,
    /// Bounded retries spent on transient Codex `"already has an active writer"` resume conflicts (#2382); reset on turn start/end or session start.
    writer_lock_tries: u32,
    /// The start went on another login, or back on its own (`account_route`): its new or older session gets the recent conversation with the message
    handover: bool,
    /// A usage limit or failed login this turn's lines have shown, until the turn's end says what comes of it (settings/driver.rs `on_line`)
    limit_seen: Option<crate::settings::fallback::Limit>,
    /// Infinite context (agents/recall.rs): the process being started is a new turn's, in a fresh session that gets the view; `steering`: the Codex-shaped run being
    /// started is a steer of the running turn, which keeps its session
    recall_fresh: bool, steering: bool,
    /// The process that runs has said nothing yet (agents/hungstart.rs); `relaunch`: the run being started is the second try of one that hung
    start: Option<hungstart::Start>, relaunch: bool,
    /// When Stop sent a soft `control_request: interrupt` to a Claude process, escalate to a full process-tree kill
    /// (`proc::terminate` -> Job Object / process group) if Claude does not acknowledge within `INTERRUPT_GRACE_MS`
    /// (for example while blocked inside a long foreground Bash/tool call).
    interrupt_deadline: Option<(u32, Instant)>,
    /// modes sent into the running turn and not acknowledged yet: the request id, the mode's freedom, until when
    mode_asked: Vec<(String, u8, Instant)>,
    /// the message `claude_send` gets next was written into a turn that runs
    into: bool,
    /// what a Stop wrote and the log did not take (`stop_said`)
    stop_owed: Vec<Value>,
    output_owed: UnsavedOutput,
    drain: Option<Arc<()>>,
    /// Set when the live Claude process reported that Backplane's own MCP server (`backplane`) failed or
    /// disconnected (e.g. `failedMcpServers` / `deferred_tools_delta` / disconnected tool error). Because Claude
    /// Code does not rediscover a failed HTTP MCP server inside the same process (claude-code#101280), the turn is
    /// marked failed and the process is recycled once the turn settles so the next turn reconnects on `--resume`.
    mcp_disconnected: bool,
    /// Bounded recent `(tool_use_id, is_backplane_or_search)` ring for the live Claude process so non-MCP tool
    /// errors (e.g. a Bash test mentioning the disconnect phrase) never falsely trigger MCP disconnect handling.
    recent_tools: VecDeque<(String, bool)>,
    /// When this actor became completely idle (for idle process reaping and ephemeral actor retirement, #2258).
    idle_since: Option<Instant>,
    thinking: ThinkingRun,
    /// In-process Claude scheduled jobs (`CronCreate`) / wakeups (`ScheduleWakeup`) owned by `live_proc`.
    sched: lines::Sched,
    /// The tasks told to stop alone (the panel's Stop on one row: Claude's stop_task) and when each one's wait ends: one still at work then is
    /// marked `bg::STOP_IGNORED` and the thread says so; the next Stop on it ends the agent's process tree (`task_force`).
    task_stops: Vec<(String, Instant)>,
}

/// Effective turn spend in nano-dollars: uses recorded `cost` when non-zero, else falls back to
/// `prices::estimate` on the turn's token counts so budget enforcement matches Usage display (#2771).
fn turn_usage_cost(v: &Value) -> u64 {
    let raw = v.get("cost").and_then(Value::as_u64).unwrap_or(0);
    if raw > 0 { return raw }
    let model = v.get("model").and_then(Value::as_str).unwrap_or("");
    let inp = v.get("input").and_then(Value::as_u64).unwrap_or(0);
    let cr = v.get("cread").and_then(Value::as_u64).unwrap_or(0);
    let cw = v.get("cwrite").and_then(Value::as_u64).unwrap_or(0);
    let out = v.get("output").and_then(Value::as_u64).unwrap_or(0);
    prices::estimate(model, inp, cr, cw, out).unwrap_or(0)
}
/// Effective thread spend in nano-dollars matching `present/keys.rs` (`tokstats::effective_cost_nano`),
/// taking the max with `World::spent_nano` so recently logged turns are never undercounted.
async fn effective_spent_nano(ag: &Agents, th: &str) -> u64 {
    let (recorded, tok_ep, tok_rc) = {
        let w = ag.world().await;
        (w.spent_nano(th), w.setting("tok.epoch").to_string(), w.setting("tok.recount").to_string())
    };
    let tok = if tok_ep.is_empty() && tok_rc.is_empty() { "tok.".to_string() } else { format!("tok.{tok_ep}{tok_rc}.") };
    let tv = ag.hub.setting(&format!("{tok}t.{th}")).await.unwrap_or_default();
    let mix = ag.hub.setting(&format!("{tok}tm.{th}")).await.unwrap_or_default();
    let repriced = crate::present::tokstats::effective_cost_nano(&tv, &[mix.as_str()], Some(&prices::estimate));
    recorded.max(repriced)
}

/// Default grace period after a soft Claude `interrupt` before escalating to a full process-tree kill.
pub(crate) const INTERRUPT_GRACE_MS: u64 = 5_000;
fn interrupt_grace() -> Duration {
    let ms = std::env::var("BACKPLANE_INTERRUPT_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(INTERRUPT_GRACE_MS);
    Duration::from_millis(ms.max(50))
}
/// Whether a Claude stream-json line confirms the CLI acknowledged Stop (so the warm process can be kept). The answer to a withdrawal (rules::withdraw_line), sent ahead of the interrupt, does not.
/// The request id of a mode sent into a running turn.
const MODE_RID: &str = "mode-";
/// Ends the key of a process whose mode was tightened during its turn: no later turn finds that key, so each starts a process of its own.
const TIGHTER: &str = "|tightened";
/// How long Claude has to acknowledge it; it answers at once, also while a command runs.
const MODE_ACK: Duration = Duration::from_secs(3);
pub(crate) fn interrupt_acked(v: &Value) -> bool {
    matches!(v["type"].as_str(), Some("control_response" | "result")) && !v["response"]["request_id"].as_str().is_some_and(|r| r.starts_with("drop-") || r.starts_with(MODE_RID))
}

fn format_mcp_err(prefix: &str, raw: Option<&str>) -> String {
    let err = raw.map(rules::err_scrub).unwrap_or_default();
    let err = err.trim();
    if err.is_empty() { prefix.to_string() } else { format!("{prefix}: {}", err.chars().take(120).collect::<String>()) }
}

fn failed_mcp_entry(val: &Value) -> Option<String> {
    if let Some(arr) = val.as_array() {
        for item in arr {
            if let Some(name) = item.as_str() {
                if name.eq_ignore_ascii_case("backplane") { return Some("failedMcpServers".into()); }
            } else if let Some(name) = item.get("name").or_else(|| item.get("serverName")).or_else(|| item.get("server")).and_then(Value::as_str) {
                if name.eq_ignore_ascii_case("backplane") {
                    let raw = item.get("error").or_else(|| item.get("reason")).or_else(|| item.get("message")).and_then(Value::as_str);
                    return Some(format_mcp_err("failedMcpServers", raw));
                }
            }
        }
    } else if let Some(obj) = val.as_object() {
        for (name, detail) in obj {
            if name.eq_ignore_ascii_case("backplane") {
                let raw = detail.as_str().or_else(|| detail.get("error").or_else(|| detail.get("reason")).or_else(|| detail.get("message")).and_then(Value::as_str));
                return Some(format_mcp_err("failedMcpServers", raw));
            }
        }
    }
    None
}

fn tool_result_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    }
}

fn is_backplane_disconnect_text(txt: &str) -> bool {
    if txt.len() > 512 { return false; }
    let low = txt.to_ascii_lowercase();
    [
        "mcp server 'backplane' has disconnected",
        "mcp server \"backplane\" has disconnected",
        "mcp server 'backplane' is not connected",
        "mcp server \"backplane\" is not connected",
        "mcp server 'backplane' disconnected",
        "mcp server \"backplane\" disconnected",
    ].iter().any(|needle| low.contains(needle))
}

fn record_assistant_tools(recent: &mut VecDeque<(String, bool)>, v: &Value) {
    if v["type"] != "assistant" { return }
    let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) else { return };
    for b in blocks {
        if b["type"] != "tool_use" { continue }
        let Some(id) = b.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
        let name = b.get("name").and_then(Value::as_str).unwrap_or("");
        let is_mcp = name.starts_with("mcp__backplane__") || name.eq_ignore_ascii_case("ToolSearch");
        recent.push_back((id.to_string(), is_mcp));
        while recent.len() > 64 { recent.pop_front(); }
    }
}

/// Whether a Claude stream-json `system`/`init` line confirms Backplane's MCP server connected cleanly.
pub(crate) fn claude_mcp_connected(v: &Value) -> bool {
    v["type"] == "system"
        && v["subtype"] == "init"
        && v.get("mcp_servers").and_then(Value::as_array).is_some_and(|arr| {
            arr.iter().any(|s| {
                s.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case("backplane"))
                    && s.get("status").and_then(Value::as_str).is_some_and(|st| st.eq_ignore_ascii_case("connected"))
            })
        })
}

pub(crate) fn claude_mcp_disconnected_with(v: &Value, ignore_tool_id: impl Fn(&str) -> bool) -> Option<String> {
    if v["type"] == "system" && v["subtype"] == "init" {
        if let Some(arr) = v.get("mcp_servers").and_then(Value::as_array) {
            for s in arr {
                if s.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case("backplane")) {
                    let st = s.get("status").and_then(Value::as_str).unwrap_or("");
                    if !st.is_empty() && !st.eq_ignore_ascii_case("connected") && !st.eq_ignore_ascii_case("pending") {
                        let raw = s.get("error").or_else(|| s.get("reason")).or_else(|| s.get("message")).and_then(Value::as_str);
                        return Some(format_mcp_err(&format!("init status {st}"), raw));
                    }
                }
            }
        }
    }
    if !matches!(v["type"].as_str(), Some("assistant" | "user")) {
        for container in [Some(v), v.get("delta"), v.get("data")] {
            for key in ["failedMcpServers", "failed_mcp_servers"] {
                if let Some(val) = container.and_then(|c| c.get(key)) {
                    if let Some(why) = failed_mcp_entry(val) { return Some(why); }
                }
            }
        }
    }
    if v["type"] == "user" {
        if let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) {
            for b in blocks {
                if b["type"] == "tool_result" && b.get("is_error").and_then(Value::as_bool) == Some(true) {
                    let tid = b.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                    if ignore_tool_id(tid) { continue }
                    let txt = tool_result_text(b.get("content").unwrap_or(&Value::Null));
                    if is_backplane_disconnect_text(&txt) {
                        return Some("MCP server 'backplane' disconnected".into());
                    }
                }
            }
        }
    }
    None
}

/// Detects when Claude Code reports that Backplane's own `backplane` MCP server failed or disconnected (#2240).
#[cfg(test)]
pub(crate) fn claude_mcp_disconnected(v: &Value) -> Option<String> {
    claude_mcp_disconnected_with(v, |_| false)
}

// One read can contain both a posted message and the start of another.
fn failed_reply<'a>(live: &'a str, posted: usize, end: Option<&str>, retry: bool) -> Option<&'a str> {
    if !retry && end != Some("failed") { return None }
    let tail = &live[posted..];
    (tail.len() < LIVE_CAP && !tail.trim().is_empty()).then_some(tail)
}

/// The state a line's events end the turn in.
fn turn_end(ev: &[Value]) -> Option<String> { ev.iter().rev().find(|e| e["$"] == "TurnChanged" && matches!(e["state"].as_str(), Some("failed" | "interrupted" | "completed"))).and_then(|e| e["state"].as_str()).map(str::to_string) }
/// What a failed turn says of itself, left out when the driver takes the turn over: it writes the Interrupted and the line that says what happened.
/// An Interrupted the CLI wrote itself (it cancelled its own command after the limit) goes too: left in, it would tell the turn's task and launcher that it ended.
fn failure_row(e: &Value) -> bool { (e["$"] == "TurnChanged" && (e["state"] == "failed" || e["state"] == "interrupted") && e["failover"] != true) || (e["$"] == "ActivityLogged" && e["tone"] == "error") }

async fn next_batch(rx: &mut proc::Lines) -> Option<Vec<String>> {
    let first = rx.recv().await?; let mut bytes = first.len(); let mut v = vec![first];
    while bytes < BATCH_BYTES { match rx.try_recv() { Ok(l) => { bytes += l.len(); v.push(l) } Err(_) => break } }
    Some(v)
}

async fn recv_opt(r: &mut Option<proc::Lines>) -> Option<Vec<String>> { match r { Some(rx) => next_batch(rx).await, None => std::future::pending().await } }
async fn came_opt(d: &Option<Arc<proc::Due>>) { match d { Some(d) => d.came().await, None => std::future::pending().await } }
async fn exit_opt(r: &mut Option<oneshot::Receiver<Exit>>) -> Result<Exit, oneshot::error::RecvError> { match r { Some(rx) => rx.await, None => std::future::pending().await } }

/// Report prolonged thinking once per uninterrupted run. A thinking delta
/// proves the process is alive, so leave interruption to the person.
#[derive(Default)]
struct ThinkingRun { since: Option<Instant>, warned: bool }

impl ThinkingRun {
    fn observe(&mut self, line: &Value, now: Instant, limit: u64) -> bool {
        use crate::state::fam::watchdog::{line_is_output, line_is_thinking_only};
        if line_is_thinking_only(line) {
            let start = *self.since.get_or_insert(now);
            if limit > 0 && !self.warned && now.duration_since(start).as_secs() >= limit {
                self.warned = true;
                return true;
            }
        } else if line_is_output(line) || line["type"] == "result" || line["subtype"] == "task_progress"
            || line["event"]["content_block"]["type"] == "tool_use" {
            *self = Self::default();
        }
        false
    }
}

/// Whether a Claude started now is asked for a next prompt after each turn (present/suggest.rs): its request counts toward the person's plan, so
/// only a process the person's own message starts (`by_person`), and none for a delegated task, a swarm member or a mail run. A process keeps its flags
/// until it ends: a wake-up it runs meanwhile gets a prediction too, and one that a routine started gives none until it starts again.
async fn suggests(ag: &Agents, th: &str, by_person: bool, prog: &std::path::Path) -> bool {
    use crate::present::suggest;
    if !by_person || ag.cli.dir().is_some() || !suggest::on(&ag.hub.setting(suggest::ON).await.unwrap_or_default()) { return false }
    if ag.world().await.tasks.values().any(|k| k.child == th) { return false }
    if crate::statehost::policy_of(&ag.hub).and_then(|p| p.with_state(|st| st.run_hidden(th) || st.swarm_of.contains_key(th))).unwrap_or(true) { return false }
    let prog = prog.to_path_buf();
    suggest::claude_can(tokio::task::spawn_blocking(move || proc::cli_version(&prog)).await.ok().flatten().as_deref())
}

impl Actor {
    fn new(ag: Arc<Agents>, th: String) -> Actor { Actor { paused_anew: false, typed: Default::default(), mode_asked: vec![], into: false, stop_owed: vec![], output_owed: Default::default(), drain: None, tools: Default::default(), stops_then: 0, cut: false, late: false, dials: None, ran: None, back: vec![], owed: vec![], early: None, wt_job: None, hist_ends: ag.ends_of(&th), hist_tx: None, hist_started: false, person: false, pressed: false, guess: Default::default(), by_person: false, cx: Cx::new(&th), ag, th, live_proc: None, lines: None, exit: None, pending_stop: None, live: String::new(), live_gen: 0, ahead: String::new(), last_user: String::new(), recent: VecDeque::new(), pacing: None, rid: 0, cwd: String::new(), cmds: cmds::Cmds::new(), sent: VecDeque::new(), wait: String::new(), given: Default::default(), work_last: false, prog: bg::Prog::default(), heard: Instant::now(), codex: false, prov: String::new(), model: String::new(), runtime: String::new(), next_ride: false, driver: None, asked: HashMap::new(), auto: false, arrive: Default::default(), resumed: String::new(), spawn_in: None, spawn_n: 0, acct_tries: 0, writer_lock_tries: 0, handover: false, limit_seen: None, recall_fresh: false, start: None, relaunch: false, steering: false, interrupt_deadline: None, mcp_disconnected: false, recent_tools: VecDeque::new(), idle_since: None, thinking: ThinkingRun::default(), sched: lines::Sched::default(), task_stops: vec![] } }

    /// Whether this actor has zero active work (no running turn, no open/queued/wake commands, no running or
    /// unnotified background tasks, no in-process scheduled cron/wakeup, no pending driver/MCP asks, no Stop
    /// grace window, no pacing buffer, no buffered progress or streamed text, no queued ride, and no account retry).
    fn is_idle(&self) -> bool {
        !self.cx.running
            && self.cmds.unread().is_empty()
            && !self.cmds.open("")
            && !self.cmds.wake
            && bg::running(&self.cx.bg) == 0
            && !bg::lost_new(&self.cx.bg)
            && !self.sched.active()
            && self.asked.is_empty()
            && self.interrupt_deadline.is_none()
            && self.pacing.is_none()
            && self.prog.pend.is_empty()
            && self.live.is_empty()
            && self.stop_owed.is_empty() && self.output_owed.rows.is_empty()
            && !self.next_ride
            && self.acct_tries == 0
            && self.writer_lock_tries == 0
            && self.pending_stop.is_none()
            && self.ag.parked.lock().unwrap_or_else(|e| e.into_inner()).values().all(|p| p.thread != self.th)
    }

    /// Whether this actor should arm its idle-reap timer: any idle actor holding a persistent child process,
    /// or any idle ephemeral mailroom/triage actor (`mailcoord-*`, `run*`) ready to retire from `Agents.actors`.
    fn can_reap_idle(&self) -> bool {
        self.is_idle() && (self.live_proc.is_some() || crate::state::is_mail_run_id(&self.th))
    }

    fn idle_timeout(&self) -> Option<Duration> {
        idle_reap_timeout_ms(&self.th, self.ag.idle_normal_ms.load(Relaxed), self.ag.idle_ephemeral_ms.load(Relaxed))
            .map(|d| idle_under(d, crate::memscope::slice_load()))
    }

    /// Reaps an idle persistent agent process (`claude`, warm `agy`) after the idle timeout elapses.
    /// For ephemeral mailroom/triage threads (`mailcoord-*`, `run*`), also retires this actor from `Agents.actors`
    /// (and drops its unused `hist_ends` entry) when no other task holds a sender handle and no commands are queued.
    async fn reap_idle(&mut self, rx: &mpsc::Receiver<Cmd>) -> bool {
        if !self.can_reap_idle() || self.ag.world().await.asks.values().any(|a| a.wake && a.thread == self.th) { self.idle_since = None; return false } // an open question keeps its agent warm
        self.idle_since = None;
        if self.live_proc.is_some() {
            self.ag.stats.procs_exited.fetch_add(1, Relaxed);
            self.stop().await;
            self.lines = None;
            self.exit = None;
            self.driver = None;
            self.asked.clear();
            self.cmds = cmds::Cmds::new();
            self.wait.clear();
        }
        if crate::state::is_mail_run_id(&self.th) {
            let mut m = self.ag.actors.lock().unwrap();
            if m.get(&self.th).is_some_and(|tx| tx.strong_count() == 1) && rx.is_empty() {
                m.remove(&self.th);
                drop(m);
                if self.hist_ends.n.load(Relaxed) == 0 {
                    let mut hm = self.ag.hist_ends.lock().unwrap();
                    if hm.get(&self.th).is_some_and(|h| Arc::strong_count(h) == 2 && h.n.load(Relaxed) == 0) {
                        hm.remove(&self.th);
                    }
                }
                return true;
            }
        }
        false
    }

    async fn run(mut self, mut rx: mpsc::Receiver<Cmd>) {
        let mut tick = tokio::time::interval(Duration::from_secs(1)); tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            if self.drain.is_some() && self.ag.is_stopped() { break }
            self.stops_then = self.hist_ends.stop_gen();
            if self.can_reap_idle() {
                if self.idle_since.is_none() { self.idle_since = Some(Instant::now()); }
            } else {
                self.idle_since = None;
            }
            let pace = self.pacing; let due = self.lines.as_ref().map(|l| l.due());
            let read = pace.map_or(true, |t| Instant::now() >= t) || due.as_ref().is_some_and(|d| d.any(self.ag.hub.write_us() >= self.ag.slow_us.load(Relaxed))); // only partial text waits out the pause, and finished rows on a slow disk
            let esc = self.interrupt_deadline.map(|(_, t)| t);
            let idle = self.idle_since.and_then(|t| self.idle_timeout().map(|d| t + d));
            let look = idle.map(|t| if self.live_proc.is_some() { t.min(Instant::now() + IDLE_LOOK) } else { t });
            let sched_exp = if idle.is_none() && self.live_proc.is_some() { self.sched.next_expiry().filter(|&t| t > Instant::now()) } else { None };
            let tsk = self.task_stops.iter().map(|(_, t)| *t).min(); let held = if self.cx.running { self.tools.due() } else { None };
            let mode = self.mode_asked.iter().map(|m| m.2).min();
            tokio::select! {
                c = rx.recv() => match c { None => break, Some(Cmd::Way(c, job)) => { self.wt_job = Some(job); self.cmd(*c).await; self.wt_job = None }, Some(c) => self.cmd(c).await },
                b = recv_opt(&mut self.lines), if self.lines.is_some() && read => match b {
                    Some(b) => self.batch(b).await,
                    None => { self.lines = None }
                },
                e = exit_opt(&mut self.exit), if self.exit.is_some() => { self.exit = None; let e = e.unwrap_or(Exit { code: None, signal: None, stderr: String::new() }); self.gone(e).await }
                _ = wait_stop_opt(&mut self.pending_stop), if self.pending_stop.is_some() => { self.pending_stop = None }
                _ = tokio::time::sleep_until(pace.unwrap_or_else(Instant::now).into()), if pace.is_some() => { self.pacing = None }
                _ = came_opt(&due), if !read && due.is_some() => {} // round again: `read` is true now, unless the disk is slow
                _ = tokio::time::sleep_until(esc.unwrap_or_else(Instant::now).into()), if esc.is_some() => { self.interrupt_escalate(false).await }
                _ = tokio::time::sleep_until(look.unwrap_or_else(Instant::now).into()), if look.is_some() => { if idle.is_some_and(|t| Instant::now() >= t) && self.reap_idle(&rx).await { break } }
                _ = tokio::time::sleep_until(sched_exp.unwrap_or_else(Instant::now).into()), if sched_exp.is_some() => {}
                _ = tokio::time::sleep_until(tsk.unwrap_or_else(Instant::now).into()), if tsk.is_some() => { self.task_stops_due().await }
                _ = tokio::time::sleep_until(mode.unwrap_or_else(Instant::now).into()), if mode.is_some() => { self.mode_silent(Instant::now()).await }
                _ = tokio::time::sleep_until(held.unwrap_or_else(Instant::now).into()), if held.is_some() => { self.held_go().await }
                _ = tick.tick(), if self.cx.running || !self.prog.pend.is_empty() || !self.stop_owed.is_empty() || !self.output_owed.rows.is_empty() => { if self.drain.is_some() && self.ag.is_stopped() { break } if now_s() % 5 == 0 { self.stop_said().await; } self.beat().await }
            }
        }
        if self.ag.is_stopped() && self.drain.is_some() {
            let _ = tokio::time::timeout(Duration::from_secs(2), self.stop_said()).await;
            self.drain = None;
        }
        self.stop().await;
    }

    /// Begins terminating `live_proc` (SIGTERM immediately, dropping stdin/stdout). If a process was live,
    /// records it in `pending_stop` so the next `codex_run` waits for it to exit (and release any writer lock)
    /// without blocking callers like Stop/Interrupt. Does not overwrite an existing `pending_stop` if no new process is live.
    fn queue_stop(&mut self) {
        self.tools.clear();
        self.mail_none();
        self.interrupt_deadline = None;
        self.mode_asked.clear();
        self.task_stops.clear();
        self.mcp_disconnected = false;
        self.recent_tools.clear();
        self.sched.clear();
        self.lines = None; self.start = None;
        let exit = self.exit.take();
        if let Some(Live { input, pid, _busy, .. }) = self.live_proc.take() {
            drop(input);
            self.pending_stop = Some(StopWait { stopping: proc::begin_terminate(pid, exit, Duration::from_secs(2)), _busy });
        }
    }

    /// Waits cleanly (bounded by grace + SIGKILL) for any `pending_stop` process to exit and be reaped.
    async fn wait_pending_stop(&mut self) {
        if let Some(mut s) = self.pending_stop.take() {
            s.wait_mut().await;
        }
    }

    /// Non-blocking termination for Claude and idle/shutdown paths (SIGTERM now; SIGKILL fallback runs in the background).
    async fn stop(&mut self) {
        self.tools.clear();
        self.mail_none();
        self.interrupt_deadline = None;
        self.mode_asked.clear();
        self.task_stops.clear();
        self.mcp_disconnected = false;
        self.recent_tools.clear();
        self.sched.clear();
        self.lines = None; self.start = None;
        let exit = self.exit.take();
        if let Some(Live { input, pid, .. }) = self.live_proc.take() {
            drop(input);
            // Dropping `Stopping` arms the background SIGKILL fallback without blocking the actor.
            drop(proc::begin_terminate(pid, exit, Duration::from_secs(2)));
        }
    }

    async fn recycle_mcp_disconnected(&mut self, at: u64) {
        if self.live_proc.is_some() { self.ag.stats.procs_exited.fetch_add(1, Relaxed); }
        self.stop().await; self.lines = None; self.exit = None; self.cmds = cmds::Cmds::new(); self.wait.clear();
        let cleared = self.cx.bg_clear(at);
        self.commit(cleared).await;
    }

    /// The speed a turn was started at (`turn.tier.<thread>`: "" Normal, "fast", "ultrafast"), for the thread's usage; Claude's result then says what it ran at (lines.rs).
    async fn tier_set(&mut self, th: &str, mode: &str, now: u64) {
        let k = format!("turn.tier.{th}");
        if self.ag.world().await.setting(&k) != mode { self.commit(vec![set(k, mode.to_string(), now)]).await; }
    }

    /// The waiting ride, for the tool result that carries it into the running turn.
    async fn take_waiting_ride(&mut self, gen: &str) -> Option<String> {
        if !gen.is_empty() && self.ag.gen_of(&self.th).as_deref() != Some(gen) { return None }
        let (ride, running) = { let w = self.ag.world().await; (w.setting(&format!("ride.{}", self.th)).to_string(), w.running(&self.th)) };
        if ride.is_empty() || !running { return None }
        self.give_ride(&ride).await; self.given.sent("ride", false); self.commit(codex::ride_done(&self.th, &ride, "into the running turn", now_s())).await;
        self.tools.taken(); self.mail_mark();
        Some(codex::ride_block(&ride))
    }
    /// What goes into the input about to be made, noted before that input is written: called ahead of the commit that puts it in the thread, and saved in it (given.rs).
    async fn give(&mut self, id: &str, by: &str, text: &str, posted: bool) { self.give_led(id, by, text, posted, false).await }
    async fn give_led(&mut self, id: &str, by: &str, text: &str, posted: bool, lead: bool) { self.typed = Default::default(); self.given_load().await; self.given.add(given::One { id: id.into(), by: by.into(), text: text.into(), posted, lead, ..Default::default() }, text.starts_with(world::CARRY_TEXT)) }
    /// The words of `input` that may name a skill; none in a mail run, whose every word is mail or quotes some. An input made again (a lost session, a busy
    /// writer) holds the one before whole, which was sent already: its words count still.
    fn skill_words(&mut self, input: &str) -> Vec<skills::Said> {
        if !input.contains('$') || crate::state::is_mail_run_id(&self.th) { self.typed = Default::default(); return vec![] }
        let mut xs = self.given.typed();
        if !self.typed.1.is_empty() && input.contains(&self.typed.0) { for x in &self.typed.1 { if !xs.contains(x) { xs.push(x.clone()) } } }
        self.typed = (input.to_string(), xs.clone()); xs
    }
    async fn give_ride(&mut self, ride: &str) { for (id, text) in codex::ride_read(ride) { let posted = self.ag.hub.has_recent_message(&self.th, &id).await; self.give(&id, "Backplane", &text, posted).await } }
    async fn given_load(&mut self) {
        if self.given.loaded() { return }
        let (v, last, over) = { let w = self.ag.world().await; (w.setting(&given::key(&self.th)).to_string(), w.setting(&work::last_key(&self.th)).to_string(), w.threads.get(&self.th).is_some_and(|t| matches!(t.turn.as_str(), "idle" | "completed"))) };
        let mut xs = given::fill(&self.ag.hub, &self.th, given::read(&v), over).await;
        // the ends of watched work a hub before this list kept by themselves
        for (id, text) in codex::ride_read(&last) { if !over && !xs.iter().any(|o| o.id == id) { xs.push(given::One { id, by: "Backplane".into(), text, posted: true, ..Default::default() }) } }
        // one that is still in the queue was not taken from it: a power cut tore the commit that did both
        { let w = self.ag.world().await; if let Some(q) = w.queued.get(&self.th) { xs.retain(|o| !q.contains(&o.id)) } }
        self.given.load(&v, xs); if !last.is_empty() { self.work_last = true }
    }

    /// False: the log took none of it. Who is told "ok" for it must look; for the turn's own lines nobody waits.
    async fn commit(&mut self, ev: Vec<Value>) -> bool { self.write_events(ev, false).await }

    async fn write_events(&mut self, mut ev: Vec<Value>, agent_output: bool) -> bool {
        let retry = !agent_output && !self.output_owed.rows.is_empty();
        if ev.is_empty() && !retry { return true }
        let turn = ev.iter().rev().find(|e| e["$"] == "TurnChanged" && e["thread"] == self.th.as_str() && !(e["state"] == "interrupted" && e["failover"] == true)).and_then(|e| e["state"].as_str()).unwrap_or("").to_string();
        match turn.as_str() { "" => {} "running" => { self.given_load().await; self.given.begins() } st => self.given.over(st) }
        // The hub starts nothing in a thread that rests since its project was removed, so what starts a turn there is the person: with a message, or a button that logs none
        // (Resume, the queue, an answer). Said here, where every turn begins, and not button by button. A press that starts no turn (settle, archive, rename) leaves it at rest.
        if turn == "running" && { let w = self.ag.world().await; w.threads.get(&self.th).is_some_and(|t| t.off && !self.ag.removing.lock().unwrap().contains(&t.project)) } { ev.insert(0, set(format!("{}{}", world::USED, self.th), "1".into(), now_s())) }
        // a batch torn by a power cut: a message is listed before it stands in the thread, and let go only after its turn is over
        let (said, last) = (self.given.said(), self.work_last);
        if let Some(v) = self.given.save() { let at = if matches!(turn.as_str(), "" | "running") { 0 } else { ev.len() }; ev.insert(at, set(given::key(&self.th), v, now_s())) }
        if std::mem::take(&mut self.work_last) { ev.push(set(work::last_key(&self.th), String::new(), now_s())) }
        if self.codex { // what waited for a tool call has gone (toolwait.rs), also what a hub before this one had waiting
            let (ride, wait) = (format!("ride.{}", self.th), format!("wait.{}", self.th));
            if ev.iter().any(|e| e["key"] == ride.as_str() && e["value"] == "") && self.ag.hub.setting(&wait).await.is_some_and(|v| !v.is_empty()) { ev.push(set(wait, String::new(), now_s())) }
        }
        // Deduplicate `limit.claude.*` against shared `world.claude_limits` so concurrent actors
        // (e.g. swarm members) do not emit identical plan-window snapshots into the event log.
        if ev.iter().any(|e| e["$"] == "SettingSet" && e["key"].as_str().is_some_and(|k| k.starts_with("limit.claude."))) {
            let w = self.ag.world().await;
            ev.retain(|e| {
                if e["$"] == "SettingSet" {
                    if let (Some(k), Some(v)) = (e["key"].as_str(), e["value"].as_str()) {
                        if k.starts_with("limit.claude.") && w.claude_limits.get(k).map(String::as_str) == Some(v) {
                            return false;
                        }
                    }
                }
                true
            });
            if ev.is_empty() && !retry { return true }
        }
        // Deduplicate `"Claude stream"` `allowance.claude` commits at hub scope so concurrent
        // Claude actors and fresh turns do not storm identical window snapshots seconds apart.
        lines::filter_claude_stream_allowance(&self.ag.hub, &mut ev).await;
        if ev.is_empty() && !retry { return true }
        // (an end that waited for space counts here, in the write that takes it along)
        if ev.iter().chain(&self.output_owed.rows).any(|e| e["$"] == "TurnChanged" && matches!(e["state"].as_str(), Some("completed" | "interrupted"))) && !mcp::answer_unread(&*self.ag.world().await, &self.th).is_empty() {
            ev.push(set(format!("ask.last.{}", self.th), String::new(), now_s())); // the turn that read the answer is over
        }
        // halt.rs: a turn that ends on a full context says so in plain words, with its card
        if ev.iter().any(|e| e["$"] == "TurnChanged" && e["state"] == "failed") && ev.iter().any(|e| e["$"] == "ActivityLogged" && e["tone"] == "error") {
            let (prov, usage) = { let w = self.ag.world().await; let p = w.threads.get(&self.th).map(|t| t.provider.clone()).unwrap_or_default();
                let u = w.setting(&format!("usage.{}", self.th)).to_string(); let mut it = u.split('/').map(|x| x.parse::<u64>().unwrap_or(0)); (p, (it.next().unwrap_or(0), it.next().unwrap_or(0))) };
            halt::enrich(&mut ev, if prov.is_empty() { "claude" } else { &prov }, usage, now_s());
        }
        // Optional per-task budget (agents/budget.rs; off by default): if TurnUsage pushes spend to/past the cap, record pause state now.
        let batch_cost: u64 = ev.iter().filter(|e| e["$"] == "TurnUsage" && e["thread"].as_str() == Some(self.th.as_str())).map(turn_usage_cost).sum();
        if batch_cost > 0 {
            let (limit, paused) = { let w = self.ag.world().await; (budget::effective_limit_nano_when(budget::enabled(&w.setting(budget::ENABLED_KEY)), &w.setting(budget::DEFAULT_KEY), &w.setting(&budget::thread_key(&self.th))), w.setting(&budget::paused_key(&self.th)).to_string()) };
            if let Some(lim) = limit {
                let spent = effective_spent_nano(&self.ag, &self.th).await;
                let total = spent.saturating_add(batch_cost);
                if budget::reached(total, Some(lim)) && !budget::paused_at_limit(&paused, lim) {
                    let now = now_s();
                    ev.extend(budget::pause_events(&self.th, total, lim, now, hub_id("bdg", now, self.ag.seq())));
                }
            }
        }
        // Already handled by the actor. Put them before later writes without
        // ending the turn in the actor a second time.
        let prior = self.output_owed.rows.len();
        if prior > 0 { ev.splice(..0, self.output_owed.rows.drain(..)); }
        self.ag.stats.events.fetch_add(ev.len() as u64, Relaxed);
        if let Err(e) = self.ag.hub.commit_many(&ev).await {
            self.ag.stats.commit_errors.fetch_add(1, Relaxed);
            eprintln!("agents: {}: could not write {} events: {e:#}", self.th, ev.len());
            self.given.unsaid(said);
            self.work_last |= last;
            if prior > 0 { self.output_owed.rows.extend(ev.drain(..prior)); }
            if agent_output { self.output_owed.keep(ev.into_iter(), &self.th, &self.ag); }
            if !self.output_owed.rows.is_empty() { self.drain = Some(self.ag.draining.clone()); }
            return false
        }
        if turn == "running" { *self.ag.turns_begun.lock().unwrap().entry(self.th.clone()).or_default() += 1 }
        if prior > 0 { self.output_owed = UnsavedOutput::default(); }
        if self.stop_owed.is_empty() { self.drain = None }
        true
    }
    /// What a message changes here before it is stored.
    fn before(&self) -> Before {
        Before { flags: [self.person, self.pressed, self.by_person, self.auto, self.codex], cx: self.cx.clone(), names: [self.prov.clone(), self.model.clone(), self.last_user.clone(), self.cwd.clone(), self.live.clone(), self.ahead.clone()],
            limit_seen: self.limit_seen.clone(), given: self.given.clone(), owed: self.owed.clone(), tries: self.writer_lock_tries }
    }
    /// It was not stored: all as it was, also what streamed on the screen. The mail and the hand-overs it was to take along were to leave the log in the same commit, so they still wait.
    async fn not_stored(&mut self, b: Before) -> Result<(), String> {
        [self.person, self.pressed, self.by_person, self.auto, self.codex] = b.flags; self.cx = b.cx; self.limit_seen = b.limit_seen; self.given = b.given; self.owed = b.owed; self.writer_lock_tries = b.tries;
        let live = std::mem::take(&mut self.live); [self.prov, self.model, self.last_user, self.cwd, self.live, self.ahead] = b.names;
        if self.live != live { let _ = self.ag.hub.live_end(&self.th).await; let _ = self.ag.hub.live_delta(&self.th, &self.live).await; }
        Err(NOT_STORED.into())
    }
    /// Optional per-task budget check before starting an autonomous turn: returns true (and records pause state) when capped.
    async fn budget_pause_if_reached(&mut self, now: u64) -> bool {
        let (limit, paused) = { let w = self.ag.world().await; (budget::effective_limit_nano_when(budget::enabled(&w.setting(budget::ENABLED_KEY)), &w.setting(budget::DEFAULT_KEY), &w.setting(&budget::thread_key(&self.th))), w.setting(&budget::paused_key(&self.th)).to_string()) };
        let Some(lim) = limit else { return false };
        let spent = effective_spent_nano(&self.ag, &self.th).await;
        if !budget::reached(spent, Some(lim)) { return false }
        if !budget::paused_at_limit(&paused, lim) {
            self.commit(budget::pause_events(&self.th, spent, lim, now, hub_id("bdg", now, self.ag.seq()))).await;
        } else { self.pause_stands(budget::paused_key(&self.th), &paused, now).await }
        true
    }
    /// The pause the thread was in already stops a later turn too: no row again, and its record says that it is this turn's (after a restart, tasks.rs `repair_plan` tells by
    /// that whether the thread is paused or ended).
    async fn pause_stands(&mut self, key: String, paused: &str, now: u64) {
        let began = self.ag.world().await.threads.get(&self.th).map_or(0, |t| t.running_at);
        let Ok(mut rec) = serde_json::from_str::<Value>(paused) else { return };
        if rec["at"].as_u64().unwrap_or(0) < began { rec["at"] = json!(now); self.commit(vec![set(key, rec.to_string(), now)]).await; }
    }
    /// Optional unattended usage-window stop check before starting an autonomous turn: returns true (and records pause state) when reached.
    async fn quota_pause_if_reached(&mut self, now: u64) -> bool {
        let (breach, paused, zone) = {
            let w = self.ag.world().await;
            let Some(t) = w.threads.get(&self.th) else { return false };
            let get = |k: &str| w.setting(k).to_string();
            let b = quota::check_thread(&get, &self.th, &t.provider, &t.model, now);
            (b, w.setting(&quota::paused_key(&self.th)).to_string(), w.setting("tz.machine").to_string())
        };
        let Some(b) = breach else { return false };
        if !quota::paused_matches(&paused, &b) {
            let reset_text = if b.resets_at > now { rules::when(&zone, b.resets_at, now) } else { String::new() };
            self.paused_anew = self.commit(quota::pause_events(&self.th, &b, now, hub_id("qta", now, self.ag.seq()), &reset_text)).await;
        } else { self.pause_stands(quota::paused_key(&self.th), &paused, now).await }
        true
    }
    async fn live_end(&mut self) { self.live.clear(); let _ = self.ag.hub.live_end(&self.th).await; }
    /// The stream is over without an assistant line having closed it (a turn that ends, is stopped or fails mid-text): sends no delta_end then (only Claude.assistant does), so the
    /// frame is sent only when streamed text is still on screen and nothing else would clear it. A turn whose last assistant line already closed its stream sends none.
    async fn live_close(&mut self) { if !self.live.is_empty() { self.live_end().await } }
    /// The text streamed since the last finished block will never be a message: gone from the screen and from what a Stop posts. Posted blocks and tool rows stay.
    /// (`ahead` goes too: the reply comes whole again, also when a message had posted its start)
    async fn live_drop(&mut self) { self.ahead.clear(); if !self.live.is_empty() { self.live.clear(); let _ = self.ag.hub.live_drop(&self.th).await; } }

    async fn cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Way(..) => {} // taken apart in `run`
            Cmd::User { notice, person, msg, text, role, origin, extra, targets, presses, reply } => { self.early = Some(reply); self.late = presses != self.hist_ends.presses.load(Relaxed); let r = self.user(notice, person, msg, text, role, origin, extra, targets).await; self.late = false; self.dials = None; if let Some(re) = self.early.take() { let _ = re.send(r); } }
            Cmd::AtRest { begun, ev, reply } => {
                let still = begun == self.ag.begun(&self.th) && !self.cx.running && self.ag.world().await.threads.get(&self.th).is_some_and(|t| t.turn == "interrupted");
                let _ = reply.send(still && self.commit(ev).await);
            }
            Cmd::HaltWait { go, reply } => { self.halt_go(go).await; let _ = reply.send(()); }
            Cmd::Interrupt { reply } => { let r = self.interrupt().await; let _ = reply.send(r); }
            Cmd::Tighten { runtime, reply } => self.mode_tighten(&runtime, reply).await,
            Cmd::StopTask { id, reply } => {
                // only a task this thread lists as at work, and only through the process that runs it
                let listed = self.cx.bg.iter().any(|l| bg::field(l, 0) == bg::clean(&id) && !bg::ended(l));
                // a task that already ignored its own stop: this press ends the agent's process tree, the one thing that reaches its children
                if listed && self.live_proc.is_some() && bg::stop_ignored(&self.cx.bg, &id) { self.task_force().await; let _ = reply.send(Ok(())); return }
                let r = match (&self.live_proc, listed) {
                    (_, false) => Err("that task is not running".to_string()),
                    (None, _) => Err("the agent's process is gone; its tasks went with it".to_string()),
                    (Some(p), true) => { self.rid += 1; let line = json!({"type":"control_request","request_id":format!("st-{}-{}", now_s(), self.rid),"request":{"subtype":"stop_task","task_id":id}}).to_string();
                        p.input.try_send(line).map_err(|_| "the agent's process is busy; try again".to_string()) }
                };
                if r.is_ok() { let id = bg::clean(&id); if !self.task_stops.iter().any(|(x, _)| *x == id) { self.task_stops.push((id, Instant::now() + interrupt_grace())) } }
                let _ = reply.send(r);
            }
            Cmd::Stop { only: Some(n), reply, .. } if n != self.ag.begun(&self.th) => { let _ = reply.send(()); }
            Cmd::Stop { cancel_questions, reply, .. } => { self.back.clear(); if cancel_questions { self.ag.cancel_questions(&self.th).await; } self.cx.running = false; self.writer_lock_tries = 0; if self.live_proc.is_some() { self.ag.stats.procs_exited.fetch_add(1, Relaxed); } if self.codex { self.queue_stop() } else { self.unread_ride().await; self.stop().await } self.given.over("stopped"); self.lines = None; self.exit = None; self.next_ride = false; self.asked.clear(); self.live_proc = None; let _ = reply.send(()); }
            Cmd::StartQueued { only: Some(n), reply, .. } if n != self.ag.begun(&self.th) => { let _ = reply.send(Err(OVERTAKEN.into())); }
            Cmd::StartQueued { text, taken, with, only: Some(_), reply } => {
                self.paused_anew = false;
                self.early = Some(reply); let mut r = self.start_queued(text, taken, with).await;
                if r.as_ref().is_err_and(|e| e == QUOTA_PAUSE) && !self.paused_anew { r = Err(QUOTA_STILL.into()) }
                if let Some(re) = self.early.take() { let _ = re.send(r); }
            }
            Cmd::StartQueued { text, taken, with, reply, .. } => { self.early = Some(reply); let r = self.start_queued(text, taken, with).await; if let Some(re) = self.early.take() { let _ = re.send(r); } }
            Cmd::TakeRide { gen, reply } => {
                if !reply.is_closed() { let got = self.take_waiting_ride(&gen).await; let _ = reply.send(got); }
            }
            Cmd::WakeRide { id, text, mode, epoch, closes, reply } => {
                if epoch.is_some_and(|e| e != self.hist_ends.stop_gen()) {
                    let _ = reply.send(Ok(()));
                    return
                }
                let with = match closes {
                    // (words owed to a thread that joined a swarm, agents/first.rs: owed no longer in the commit that takes them)
                    None => { let w = self.ag.world().await; if w.setting(&first::key(&self.th, &id)).is_empty() { vec![] } else { vec![first::done(&self.th, &id, now_s())] } }
                    Some((ask, _)) if !self.ag.world().await.asks.contains_key(&ask) => { let _ = reply.send(Ok(())); return }
                    Some((ask, mut ev)) => { ev.push(self.ag.pending_ev(&self.th, 0, &ask, now_s()).await); ev }
                };
                if id.starts_with(LOST) && !codex::ride_read(&self.ag.world().await.setting(&format!("ride.{}", self.th))).iter().any(|(i, _)| *i == id) { let _ = reply.send(Ok(())); return } // a turn that began meanwhile took it
                self.early = Some(reply);
                let r = self.wake_ride(id, text, mode, with).await;
                if let Some(re) = self.early.take() { let _ = re.send(r); }
            }
            Cmd::Steer { text, with, reply } => { let r = match self.row_taken(&text, with).await { Ok(()) => self.steer(text).await, e => e }; let _ = reply.send(r); }
            Cmd::SystemIdle { msg, text, reply } => {
                // decided here, in the thread's own order: a message the person sent just before is already its turn, and this waits
                let running = self.cx.running || self.ag.world().await.running(&self.th);
                if running { let _ = reply.send(Ok(false)); return }
                let r = self.user(None, false, msg, text, "system".into(), None, vec![], Value::Null).await; // no early answer: the waker is a task of its own
                let _ = reply.send(r.map(|_| true));
            }
            Cmd::Retry { msg, text, agent_text } => {
                // only the start still waiting: its turn running with no process, and no newer message taken meanwhile (that one started its own)
                let (t, cwd) = { let w = self.ag.world().await; (w.threads.get(&self.th).cloned(), w.cwd(&self.th)) };
                match t { Some(t) if t.turn == "running" && self.live_proc.is_none() && self.last_user == msg && !t.archived && !t.deleted => self.claude_send(&t, &cwd, &msg, &text, &agent_text, now_s()).await, _ => self.acct_tries = 0 }
            }
            Cmd::WriterLockRetry { spawn_n, text } => {
                // only the resume still waiting: ignore stale timers superseded by a steer/stop/new turn
                if self.spawn_n != spawn_n { return }
                let (t, cwd) = { let w = self.ag.world().await; (w.threads.get(&self.th).cloned(), w.cwd(&self.th)) };
                match t {
                    Some(t) if self.cx.running && self.live_proc.is_none() && !t.archived && !t.deleted => {
                        let prev = std::mem::replace(&mut self.steering, true);
                        self.codex_rerun(&t, &cwd, &text).await;
                        self.steering = prev;
                    }
                    _ => self.writer_lock_tries = 0,
                }
            }
            Cmd::Say { text, reply } => {
                let (now, th) = (now_s(), self.th.clone()); let msg = hub_id("say", now, self.ag.seq());
                let stored = self.commit(vec![json!({"$":"MessagePosted","thread":th,"msg":msg,"role":"assistant","text":text,"at":now})]).await;
                let _ = reply.send(if stored { Ok(msg) } else { Err(format!("{NOT_STORED}. The person has not seen it: say it again later, or in your answer")) });
            }
            Cmd::Answer { ask, answer } => {
                if let Some(req) = self.asked.remove(&ask) {
                    if !self.codex && req["type"] == "control_request" {
                        let tool = req["request"]["tool_name"].as_str().unwrap_or("");
                        self.permission_reply(&req, mcp::perm_verdict(tool, &req["request"]["input"], &answer));
                    } else if let (Some(driver), Some(p)) = (self.driver.as_mut(), &self.live_proc) {
                        let lines = driver.answer(&req, &answer);
                        let input = p.input.clone();
                        tokio::spawn(async move {
                            for line in lines { if input.send(line).await.is_err() { break } }
                        });
                    }
                }
            }
        }
    }

    /// Hub.turn.go + Hub.post.go (the Claude path: the message goes straight to the process, running or not).
    async fn user(&mut self, notice: Option<String>, person: bool, msg: String, text: String, role: String, origin: Option<(String, String, String)>, extra: Vec<Value>, targets: Value) -> Result<(), String> {
        if self.recent.contains(&msg) { return Ok(()) } // Hub.dup: a message resent is stored once
        if !msg.is_empty() && self.ag.hub.has_recent_message(&self.th, &msg).await {
            self.recent.push_back(msg); if self.recent.len() > RECENT { self.recent.pop_front(); }
            return Ok(());
        }
        if !self.stop_said().await { return Err(NOT_STORED.into()) }
        let (t, cwd, cx, ride, root, has_retry, has_resume) = {
            let w = self.ag.world().await;
            let Some(t) = w.threads.get(&self.th).cloned() else { return Err("unknown thread".into()) };
            let root = w.roots.get(&t.project).cloned().unwrap_or_default();
            let has_retry = !w.setting(&format!("restart.retry.{}", self.th)).is_empty();
            let has_resume = !w.setting(&format!("provider.resume.{}", self.th)).is_empty();
            (t, w.cwd(&self.th), w.cx(&self.th), w.setting(&format!("ride.{}", self.th)).to_string(), root, has_retry, has_resume)
        };
        if !self.cx.running && t.turn != "running" {
            let confirm = notice.as_deref();
            if let Err(why) = crate::files::history_guard::check(&self.ag.hub, &self.th, confirm).await {
                crate::files::note(&self.ag.hub, &self.th, "error", &why).await;
                return Err(why)
            }
            if confirm.is_some() && t.worktree.is_empty() && t.env == "worktree" && !t.wt_skipped
                && crate::commands::worktree::making(&self.ag.hub, &self.th).is_none() {
                crate::commands::worktree::again(&self.ag.hub, &self.th, &root, &t.branch, "");
            }
        }
        // the words a thread was launched with: an agent's, though they stand there as the person's first message
        let lead = !person && origin.is_none() && serde_json::from_str::<first::Words>(&self.ag.world().await.setting(&first::key(&self.th, &msg))).is_ok_and(|w| w.opening && !w.person);
        // Only a thread that waits for its worktree needs to know of the folder here, and asks it first: looked at for every message on a hub worker, a drive that
        // is gone kept the message out of the thread until it was back, and eight such threads stopped the hub. (The start below says what is wrong with the folder.)
        // Such a thread is refused while the folder does not answer: were the drive back by the start below, it would run in the project folder.
        let waits = t.worktree.is_empty() && wants_worktree(&self.th, &t.branch, &t.env, t.wt_skipped) && {
            let (c, r) = (cwd.clone(), root.clone());
            match crate::files::reach::apart(&root, move || async move { folder_gone(&c, &r).is_some() }).await {
                Ok(gone) => !gone,
                Err(silent) => { let why = silent.to_string(); let (now, th) = (now_s(), self.th.clone()); self.commit(vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("rf", now, self.ag.seq()),"tone":"error","kind":"refused","summary":format!("not started: {why}"),"at":now})]).await; return Err(why) }
            }
        };
        let (t, mut cwd, cx, ride) = if waits { // made with a branch (or an improvement thread): never the project folder, which may be a guarded checkout
            let end = Instant::now() + Duration::from_secs(60); let mut got = None;
            loop { { let w = self.ag.world().await; if let Some(x) = w.threads.get(&self.th) { if !x.worktree.is_empty() || x.wt_skipped { got = Some((x.clone(), w.cwd(&self.th), w.cx(&self.th), w.setting(&format!("ride.{}", self.th)).to_string())); } } } if got.is_some() || Instant::now() > end { break } tokio::time::sleep(Duration::from_millis(200)).await }
            match got { Some(g) => g, None => { let why = "this thread's worktree is not ready (its creation made none): not started in the project folder".to_string(); let (now, th) = (now_s(), self.th.clone()); self.commit(vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("rf", now, self.ag.seq()),"tone":"error","kind":"refused","summary":format!("not started: {why}"),"at":now})]).await; return Err(why) } }
        } else { (t, cwd, cx, ride) };
        self.ag.design_ensure(&self.th).await; { let (ag, th) = (self.ag.clone(), self.th.clone()); tokio::spawn(async move { ag.design_offer(&th).await }); } // a hardware thread's code worktree; an older one's offer to bring its design back
        if t.provider != "claude" && providers::driver(&t.provider).is_none() { return Err(format!("{} threads are not run by the Rust hub yet", if t.provider.is_empty() { "this provider's" } else { &t.provider })) }
        let sbs = crate::copy::person_turn_allowed();
        if crate::copy::turn_gated(person) { return self.codex_ride(&msg, &text, &role, origin).await } // Copy.turns, default-deny: on a copy only the person's own turn.start starts or writes to an agent; anything else (a carry, a retry, a resume, failover, a routine, a bot, mail, a far-send) waits in the ride
        if !person && (self.budget_pause_if_reached(now_s()).await || self.quota_pause_if_reached(now_s()).await) {
            // The launcher may itself be paused. Keep a worker's report or result for its next turn.
            if origin.as_ref().is_some_and(|o| o.2 == "provider_unavailable" || matches!(o.1.as_str(), "task" | "launch")) {
                return self.codex_ride(&msg, &text, &role, origin).await
            }
            return Ok(())
        }
        let mut t = t;
        for e in &extra {
            if e["$"] == "ModesSet" && e["id"].as_str() == Some(self.th.as_str()) {
                if let Some(i) = e["interaction"].as_str() { t.interaction = i.to_string(); }
                if let Some(r) = e["runtime"].as_str() { if !r.is_empty() { t.runtime = r.to_string(); } }
                if let Some(m) = e["model"].as_str() { t.model = m.to_string(); }
            }
        }
        if sbs { // the person's turn here (SIDE-BY-SIDE.md checks 2-5; 1 is the caller, 6 the child's environment): refused with its reason, or forced permissions and a fresh session
            if let Err(why) = Self::person_checks(self.ag.clone(), cwd.clone()).await {
                let (now, th) = (now_s(), self.th.clone()); self.commit(vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("rf", now, self.ag.seq()),"tone":"error","kind":"refused","summary":format!("not started: {why}"),"at":now})]).await; return Err(why) }
            t.runtime = person::runtime_for(&t.runtime).to_string(); t.session.clear();
        }
        // Peer room broadcasts must not restart an active reply. The person's room posts still steer,
        // even though the room fan-out sets person=false for everyone. Claude accepts input in place.
        // Decide here, in the actor's order, before changing the running turn's flags.
        if t.provider != "claude" && (self.cx.running || t.turn == "running") && !person
            && origin.as_ref().is_some_and(|(from, kind, _)| kind == "room" && from != "person") {
            return self.codex_ride(&msg, &text, &role, origin).await
        }
        let was = self.before(); self.person = sbs; self.pressed = person; self.by_person = person;
        // nothing waits for a turn's end. Claude: the person's message cuts in at once (priority now); a bot's, another thread's (thread_send), a report's or mail is read
        // right after the running step's tool calls, in the same turn (priority next), so it refuses none of them (arrive.rs)
        self.auto = arrive::automatic(person, &role, origin.as_ref().map(|(from, kind, _)| (from.as_str(), kind.as_str())));
        // #1304: the person's own message into a running turn: the agent is told to answer it before its next tool call, and the thread says so if it has not after a while
        if person && role == "user" && origin.is_none() { devturns::person_sent(&self.th, now_s()); } // a new build waits for this turn (fresh-watch.sh, /dev/turns waited)
        let midturn = person && role == "user" && origin.is_none() && (self.cx.running || t.turn == "running");
        let codex = t.provider != "claude";
        let words = refs::mention_text(&text, origin.is_some());
        let refs = if role == "user" && origin.is_none() && words.contains('&') { crate::settings::mentions::resolve_value(&words, &crate::settings::models::all_value()) } else { vec![] }; // `&model` mentions: shown to the agent, never change the thread's model
        let model_lines: Vec<String> = refs.iter().map(|r| r.line()).collect();
        let machines = (role == "user" && origin.is_none() && words.contains('~'))
            .then(crate::session::composer::mention::machines_arc);
        let routes = machines.as_deref().map(Vec::as_slice).unwrap_or_default();
        let outgoing = person && role == "user" && origin.is_none();
        if self.auto && self.cx.running && self.tools.holds(&t.provider) { // it does not kill a tool call: it waits in the ride, where a room's post waits, until the call has ended
            let own = toolwait::own(&role, origin.as_ref().map(|(from, kind, _)| (from.as_str(), kind.as_str()))); let mut extra = extra;
            self.tools.hold(&msg, (!own).then(|| Duration::from_millis(self.ag.tool_wait_ms.load(Relaxed)))); extra.push(set(format!("wait.{}", self.th), self.tools.ids(), now_s())); // the thread says "not read yet" under it
            if self.ride_post(&msg, &text, &role, origin, true, extra).await.is_err() { self.tools.unhold(&msg); return self.not_stored(was).await } self.mail_mark(); return Ok(())
        }
        if codex && (self.cx.running || t.turn == "running") { // any other provider: posted, and the running turn starts again with it (Steer.go), what it had streamed kept
            let now = now_s(); let mut ev = self.cut_in(&msg, now).await;
            let mut posted = json!({"$":"MessagePosted","thread":self.th,"msg":msg,"role":role,"text":text,"at":now}); self.audience(&mut posted, true).await; ev.push(posted);
            if let Some((from, kind, r)) = &origin { ev.push(json!({"$":"MessageFrom","thread":self.th,"msg":msg,"from":from,"kind":kind,"ref":r,"at":now})) }
            ev.extend(extra); self.give_led(&msg, &given::by(&role, origin.as_ref()), &text, true, lead).await;
            if !self.commit(ev).await { return self.not_stored(was).await } // the running turn goes on as if nobody had written
            self.dials_now().await; self.recent.push_back(msg.clone()); if self.recent.len() > RECENT { self.recent.pop_front(); }
            if self.late { if !self.auto { self.back.push((text.clone(), true)) } self.stopped_start("", self.auto.then_some((msg, text))).await; return Ok(()) } // the Stop behind it ends the running turn: it does not start again first
            if !routes.is_empty() {
                let (body, paths) = inputs::split_attachments(&text);
                let block = {
                    let w = self.ag.world().await;
                    refs::routed_block(&w, &self.th, &words, &model_lines, outgoing, routes, &targets)
                };
                let mut agent = format!("{body}{block}");
                if midturn { agent = unanswered::wrap(&agent) }
                for path in paths { agent.push_str(&format!("\n[attachment: {path}]")); }
                return self.steer_as(text, agent).await
            }
            if midturn { let agent = unanswered::wrap(&text); return self.steer_as(text, agent).await } // the note asking for a thread_reply (unanswered.rs)
            let row = self.steer_row(&msg, &role, &text).await; return self.steer_as(row, text).await }
        self.codex = codex; self.prov = t.provider.clone(); self.model = crate::settings::models::sanitize_model_now(&t.provider, &t.model); self.writer_lock_tries = 0;
        let was_running = self.cx.running || t.turn == "running"; // Ride.post: a turn that starts on an idle thread takes the mail waiting for it
        self.cx = cx; self.last_user = msg.clone(); self.cwd = cwd.clone();
        if extra.iter().any(|e| e["$"] == "WorkSet" && e["kind"] == "bg" && e["rows"] == "") { let _ = self.cx.bg_clear(now_s()); } // `carry_on` clears them with this message
        let (now, th) = (now_s(), self.th.clone());
        let mut ev: Vec<Value> = vec![]; let by = given::by(&role, origin.as_ref());
        let takes_ride = !ride.is_empty() && (codex || sbs || !was_running);
        if takes_ride { self.give_ride(&ride).await; ev.extend(codex::ride_done(&th, &ride, "with a new turn", now)) } // Ride.post: an idle thread starts with the mail still waiting
        let first_title = if matches!(t.title.as_str(), "New thread" | "New chat") && person && role == "user" && origin.is_none() { Some(rules::title_of(&text)).filter(|x| !x.is_empty()) } else { None }; // Title.out: the first line now, a model's title after
        if matches!(t.title.as_str(), "New thread" | "New chat") { ev.push(json!({"$":"ThreadRenamed","id":th,"title":rules::title_of(&text),"at":now})) }
        // Steer.change: a message into a streaming reply posts what streamed, up to its last line break, ahead of it
        let head = rules::steer_head(&self.live);
        if !head.is_empty() {
            ev.push(json!({"$":"MessagePosted","thread":th,"msg":format!("{msg}:before"),"role":"assistant","text":head,"at":now}));
            let tail = rules::steer_tail(&self.live); self.ahead.push_str(&head); self.live_end().await;
            if !tail.is_empty() { self.live = tail.clone(); let _ = self.ag.hub.live_delta(&th, &tail).await; }
        }
        let mut posted = json!({"$":"MessagePosted","thread":th,"msg":msg,"role":role,"text":text,"at":now});
        // A silent restart check may have ended without an assistant row.
        // Recall sees MessagePosted but not TurnChanged in the thread index.
        if !was_running && !person { posted["turnStart"] = json!(true); }
        self.audience(&mut posted, was_running).await;
        if !refs.is_empty() { posted["refs"] = Value::Array(refs.iter().map(|r| r.json()).collect()); }
        ev.push(posted);
        if let Some((from, kind, r)) = &origin { ev.push(json!({"$":"MessageFrom","thread":th,"msg":msg,"from":from,"kind":kind,"ref":r,"at":now})) }
        ev.push(json!({"$":"TurnChanged","thread":th,"state":"running","at":now}));
        ev.push(set(format!("turn.from.{th}"), format!("@{msg}"), now));            // Turn.mark: the newest entry then
        if has_retry { ev.push(set(format!("restart.retry.{th}"), String::new(), now)); }  // Fallback.manual
        if has_resume { ev.push(set(format!("provider.resume.{th}"), String::new(), now)); }
        ev.extend(extra);
        if !text.starts_with("[Backplane]") {
            ev.push(set(format!("fallback.input.{th}"), text.clone(), now));         // Fallback.attempt
        }
        ev.extend(self.new_request(now).await);
        self.give_led(&msg, &by, &text, true, lead).await;
        // said once, as the rows go with it: a turn cut again before its agent read it says it again (the words around it are said anew each time)
        if text.starts_with(world::CARRY_TEXT) { if let Some(t) = bg::lost_in(&text) { self.give(&format!("{msg}:bg"), "Backplane", t, false).await } }
        let mut taken = vec![]; let handed = self.handed(&mut taken, now).await; // what a switch or a fork owes the agent goes with this message
        if !self.commit(ev).await { return self.not_stored(was).await } // no turn starts for it
        self.dials_now().await;
        if let Some(ph) = first_title { let (ag, th2) = (self.ag.clone(), th.clone()); tokio::spawn(async move { if let Err(e) = ag.retitle(&th2, Some(&ph), false).await { eprintln!("titles: {th2}: kept the first line: {e}") } }); }
        self.recent.push_back(msg.clone()); if self.recent.len() > RECENT { self.recent.pop_front(); }
        self.cx.running = true; self.ag.stats.turns.fetch_add(1, Relaxed);
        let stop_gen = self.stops_then; // also a Stop that came while the message was being stored
        // The message and TurnChanged are durable: acknowledge the caller immediately before pre-turn git snapshot and agent spawn.
        if let Some(re) = self.early.take() { let _ = re.send(Ok(())); }
        // #1163: the folder is a repository and snapshotted before the turn's own captures and before the agent gets anything (snapguard.rs)
        // what a Stop before the agent reads this must not lose: the mail that goes with it, and a message nobody typed
        let mail = if takes_ride { codex::ride_read(&ride) } else { vec![] }; let auto = self.auto;
        if self.late || !self.guard_turn_start(&mut t, &mut cwd, Some(&text), stop_gen).await || { self.jobs_start(&cwd, &msg); !self.settle_ends(stop_gen).await } {
            if !auto { self.back.push((text.clone(), self.late)) }
            self.stopped_start(if takes_ride { &ride } else { "" }, auto.then_some((msg, text))).await;
            return Ok(())
        } // a Stop while it waited for the checkpoint: no agent is started, the Stop ends the turn and keeps any drained ride
        if !taken.is_empty() { self.commit(taken).await; } // only now: a turn that ended in the wait still owes it to the next one
        // the person's message starts the turn: the <terminals> note follows it (and the chat's unpinned terminals stop)
        let rv_block = { let w = self.ag.world().await; let ops: Vec<_> = w.reviews.get(&th).map(|v| v.iter().filter_map(|(k, sm, at)| crate::files::kicad::review::of(crate::files::kicad::review::TONE, k, sm, *at)).collect()).unwrap_or_default(); crate::files::kicad::review::prompt(&crate::files::kicad::review::fold(&ops)) }; // Review.agent: the open comments follow every message
        // Keep the attachment trailer last even when mentions, review or terminals add notes.
        let (body, paths) = inputs::split_attachments(&text);
        // A person’s @bot or room copy already has the routing block. Adding
        // ordinary local project matches here would contradict its destination.
        let ref_block = if origin.is_some() && text.ends_with("\n</references>") && text.contains("\n\n<references>\n") {
            String::new()
        } else if !words.contains(['@', '>', '%', '#']) && (!words.contains('~') || routes.is_empty()) {
            if model_lines.is_empty() { String::new() } else { format!("\n\n<references>\n{}\n</references>", model_lines.join("\n")) }
        } else {
            let w = self.ag.world().await;
            refs::routed_block(&w, &th, &words, &model_lines, outgoing, routes, &targets)
        };
        let text_ref = format!("{body}{ref_block}");
        let text_ref = if midturn { unanswered::wrap(&text_ref) } else { text_ref };
        let text_rv = if rv_block.is_empty() { text_ref } else { format!("{text_ref}\n\n{rv_block}") };
        let text_rv = if self.ag.in_review(&th).await {
            let note = if self.ag.is_pinned_review(&th).await { snapguard::PINNED_REVIEW_NOTE } else { snapguard::REVIEW_NOTE };
            format!("{text_rv}\n\n{note}")
        } else { text_rv }; // #1305: a review's agent is told it is read-only, and how the person lifts it
        let agent_text = if role == "user" && origin.is_none() { let n = crate::term::tools::on_person_message(&self.ag.hub, &th).await; if n.is_empty() { text_rv.clone() } else { format!("{text_rv}\n\n{n}") } } else { text_rv.clone() };
        let mut agent_text = agent_text;
        for path in paths { agent_text.push_str(&format!("\n[attachment: {path}]")); }
        let agent_text = if takes_ride && !codex { format!("{}\n\n{}", codex::ride_input(&ride), agent_text) } else { agent_text }; // what waited for the person goes with their next message
        // Keep dynamic project, memory and triage blocks on the turn. Both provider
        // paths prepend the stable recall view to this complete message below.
        let agent_text = match self.ag.mailroom() { Some(m) => { let b = m.turn_block(&th, &agent_text).await; if b.is_empty() { agent_text } else { format!("{b}\n\n{agent_text}") } } None => agent_text }; // Bots.turn: a bot's memory
        let agent_text = if handed.is_empty() { agent_text } else { format!("{handed}\n\n{agent_text}") };
        let (rm, bot_for_rules) = { let w = self.ag.world().await; (w.rules.clone(), w.bot(&th).to_string()) };
        let agent_text = rules::rules_agent(&rules::rules_block(&rm, &bot_for_rules, &t.project), &agent_text); // Rules.agent: the standing rules come first
        if codex { let run = if ride.is_empty() { agent_text.clone() } else { format!("{}\n\n{}", codex::ride_input(&ride), agent_text) }; self.codex_run(&t, &cwd, &run).await } else { self.into = was_running; self.claude_send(&t, &cwd, &msg, &text, &agent_text, now).await }
        if std::mem::take(&mut self.cut) { if !auto { self.back.push((text.clone(), false)) } self.owed_back().await; self.stopped_start(if takes_ride { &ride } else { "" }, auto.then_some((msg, text))).await; return Ok(()) }
        if codex { return Ok(()) }
        if let Some((u, _, _)) = self.sent.back().filter(|(_, m, _)| *m == msg) { self.arrive.first.extend(mail.into_iter().map(|(id, text)| (u.clone(), id, text))) }
        Ok(())
    }

    /// A request that is a new one: this turn has seen no limit, and every account may be asked again (settings/driver.rs `tried_key`). Nothing written when nothing was tried.
    async fn new_request(&mut self, now: u64) -> Vec<Value> {
        self.limit_seen = None; let k = crate::settings::driver::tried_key(&self.th);
        if self.ag.hub.setting(&k).await.unwrap_or_default().is_empty() { vec![] } else { vec![set(k, String::new(), now)] }
    }
    /// The hand-overs waiting for this thread's next turn (`handoff:*`, written by a fork, a provider or an account switch): their text, oldest first, and in `ev` what takes them off the queue (committed once nothing can end the turn before its agent starts).
    async fn handed(&mut self, ev: &mut Vec<Value>, now: u64) -> String {
        let th = self.th.clone(); let xs = { let w = self.ag.world().await; w.handoffs.get(&th).cloned().unwrap_or_default() }; self.owed = xs.clone();
        for (m, _) in &xs { ev.push(json!({"$":"QueueRemoved","thread":th,"msg":m,"at":now})) }
        if self.ag.recall_on(&th) { return String::new() } // infinite context: the turn's view holds the conversation a hand-over would carry
        xs.into_iter().map(|x| x.1).collect::<Vec<_>>().join("\n\n")
    }
    /// What streamed of a reply the turn will not finish, as a message: it is part of the conversation the next account is handed.
    fn partial(&self, at: u64) -> Option<Value> { self.partial_from(at, 0, None, true) }
    fn partial_from(&self, at: u64, posted: usize, end: Option<&str>, dropped: bool) -> Option<Value> {
        let text = failed_reply(&self.live, posted, end, dropped)?;
        Some(json!({"$":"MessagePosted","thread":self.th,"msg":format!("live:{}:{}:stopped", self.th, self.live_gen),"role":"assistant","text":text,"at":at}))
    }

    /// Wt.start / Hub.resume: an idle thread's queued text runs as one turn (QueueTaken, TurnChanged running).
    async fn start_queued(&mut self, text: String, taken: bool, with: Vec<Value>) -> Result<(), String> {
        if crate::copy::turn_gated(false) { return Err(crate::copy::TURN_LINE.into()) } // Copy.turns: nobody pressed this start
        if self.budget_pause_if_reached(now_s()).await { return Err(BUDGET_PAUSE.into()) } // optional per-task budget / unattended quota stop (off by default)
        if self.quota_pause_if_reached(now_s()).await { return Err(QUOTA_PAUSE.into()) }
        let (mut t, mut cwd, cx) = { let w = self.ag.world().await; let Some(t) = w.threads.get(&self.th).cloned() else { return Err("unknown thread".into()) }; (t, w.cwd(&self.th), w.cx(&self.th)) };
        if self.cx.running || t.turn == "running" { return Err("the thread's turn is running".into()) }
        if t.provider != "claude" && providers::driver(&t.provider).is_none() { return Err(format!("{} threads are not run by the Rust hub yet", t.provider)) }
        // Resume supplies text, so guard_turn_start will not check it again.
        // Refuse before taking any words out of the queue.
        if let Err(why) = crate::files::history_guard::check(&self.ag.hub, &self.th, None).await {
            crate::files::note(&self.ag.hub, &self.th, "error", &why).await;
            return Err(why)
        }
        let (now, th, was) = (now_s(), self.th.clone(), self.before()); self.by_person = false;
        self.codex = t.provider != "claude"; self.prov = t.provider.clone(); self.model = crate::settings::models::sanitize_model_now(&t.provider, &t.model); self.cx = cx; self.cwd = cwd.clone(); self.writer_lock_tries = 0;
        // the words leave the queue and stand on the list of what the agent may not have read in one commit: a hub that ends here has them in one of the two
        let row = match with.iter().find(|e| e["$"] == "QueueTakenOne") { Some(e) => e["msg"].as_str().map(str::to_string), None if taken => self.ag.world().await.queued.get(&th).and_then(|q| q.iter().find(|m| !m.starts_with("handoff:")).cloned()), None => None };
        if let Some(id) = row { self.give(&id, given::PERSON, &text, false).await }
        let mut ev = with; if taken { ev.push(json!({"$":"QueueTaken","thread":th,"at":now})) } ev.push(json!({"$":"TurnChanged","thread":th,"state":"running","at":now}));
        self.limit_seen = None;
        let mut off = vec![]; let handed = if taken { String::new() } else { self.handed(&mut off, now).await }; // what was queued is `text` when it is all taken; otherwise the hand-overs go with this turn and the rest stays
        let text = if handed.is_empty() { text } else { format!("{handed}\n\n{text}") };
        if !self.commit(ev).await { return self.not_stored(was).await } // what waited still waits
        self.cx.running = true; self.ag.stats.turns.fetch_add(1, Relaxed); // #1163: the folder is a repository and snapshotted before the turn's own captures and before the agent gets anything (snapguard.rs)
        let stop_gen = self.hist_ends.stop_gen();
        if !self.guard_turn_start(&mut t, &mut cwd, Some(&text), stop_gen).await { return Ok(()) }
        self.jobs_start(&cwd, ""); if !self.settle_ends(stop_gen).await { return Ok(()) }
        if !off.is_empty() { self.commit(off).await; }
        if self.codex { self.codex_run(&t, &cwd, &text).await } else { let msg = hub_id("q", now, self.ag.seq()); self.claude_send(&t, &cwd, &msg, &text, &text, now).await }
        if std::mem::take(&mut self.cut) && !taken { self.owed_back().await }
        Ok(())
    }

    /// Steer.go: Claude takes the text on its input; any other provider's process stops and the turn starts again with it (and whatever waited in the ride).
    /// A turn about to be cut: what it had streamed so far, whole, as a message ahead of what cuts it (`<msg>:before`), and the live text ended. The turn that
    /// starts again does not say it again.
    async fn cut_in(&mut self, msg: &str, now: u64) -> Vec<Value> {
        let kept = self.live.trim_end().to_string();
        if kept.trim().is_empty() { return vec![] }
        self.live_end().await;
        vec![json!({"$":"MessagePosted","thread":self.th,"msg":format!("{msg}:before"),"role":"assistant","text":kept,"at":now})]
    }
    /// The tool calls that automatic messages waited for are over, or one has waited its time: one stop and start again, with all that waits, in its order.
    async fn held_go(&mut self) {
        self.tools.taken(); let (th, now) = (self.th.clone(), now_s());
        let ride = { let w = self.ag.world().await; w.setting(&format!("ride.{th}")).to_string() }; if !self.cx.running || !codex::ride_wakes(&ride) { return self.mail_mark() }
        let ev = self.cut_in(&hub_id("w", now, self.ag.seq()), now).await; self.commit(ev).await;
        if let Err(e) = self.steer(String::new()).await { eprintln!("agents: {th}: what waited for a tool call: {e}") }
    }
    /// A queued message for the running turn: out of the queue and on the list of what the agent may not have read, or still in the queue (then `steer` would refuse it, or the log).
    async fn row_taken(&mut self, text: &str, with: Vec<Value>) -> Result<(), String> {
        let Some(id) = with.iter().find(|e| e["$"] == "QueueTakenOne").and_then(|e| e["msg"].as_str()).map(str::to_string) else { return Ok(()) };
        if crate::copy::turn_gated(false) { return Err(crate::copy::TURN_LINE.into()) }
        let Some(prov) = self.ag.world().await.threads.get(&self.th).map(|t| t.provider.clone()) else { return Err("unknown thread".into()) };
        if prov != "claude" && providers::driver(&prov).is_none() { return Err(format!("{prov} threads are not run by the Rust hub yet")) }
        let was = self.before(); self.give(&id, given::PERSON, text, false).await;
        if self.commit(with).await { Ok(()) } else { self.not_stored(was).await }
    }
    async fn steer(&mut self, text: String) -> Result<(), String> { let agent = text.clone(); self.steer_as(text, agent).await }
    /// `text` is what the timeline's steer row names; `agent` what the agent gets (the person's mid-turn words with the note ahead of them).
    async fn steer_as(&mut self, text: String, agent: String) -> Result<(), String> {
        if crate::copy::turn_gated(false) { return Err(crate::copy::TURN_LINE.into()) } // Copy.turns: nobody pressed this start
        let (mut t, mut cwd, ride) = { let w = self.ag.world().await; let Some(t) = w.threads.get(&self.th).cloned() else { return Err("unknown thread".into()) }; (t, w.cwd(&self.th), w.setting(&format!("ride.{}", self.th)).to_string()) };
        let stop_gen = self.hist_ends.stop_gen(); if !self.own_folder(&mut t, &mut cwd, stop_gen).await { return Ok(()) } // a message behind one that a Stop took out of the wait for the worktree
        let (now, th) = (now_s(), self.th.clone());
        if t.provider == "claude" { // Steer.go: TurnChanged running always (Steer.note is empty for Claude), and the run starts even with no live process
            self.cwd = cwd.clone(); self.commit(vec![json!({"$":"TurnChanged","thread":th,"state":"running","at":now})]).await; self.cx.running = true;
            if let Some(re) = self.early.take() { let _ = re.send(Ok(())); }
            let msg = hub_id("s", now, self.ag.seq()); self.auto = false; self.claude_send(&t, &cwd, &msg, &text, &agent, now).await; return Ok(()) }
        if providers::driver(&t.provider).is_none() { return Err(format!("{} threads are not run by the Rust hub yet", t.provider)) }
        self.queue_stop(); self.given.again();
        self.next_ride = false; self.asked.clear(); self.writer_lock_tries = 0;
        let mut ev = vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("s", now, self.ag.seq()),"tone":"info","kind":"steer","summary":rules::steer_summary(&text),"at":now})];
        let run = if ride.is_empty() { agent.clone() } else { self.give_ride(&ride).await; ev.extend(codex::ride_done(&th, &ride, "with the steer", now)); if agent.trim().is_empty() { codex::ride_input(&ride) } else { format!("{}\n\n{}", codex::ride_input(&ride), agent) } };
        ev.push(json!({"$":"TurnChanged","thread":th,"state":"running","at":now}));
        self.live_close().await; self.commit(ev).await; self.cwd = cwd.clone(); self.cx.running = true; self.codex = true; self.prov = t.provider.clone(); self.model = crate::settings::models::sanitize_model_now(&t.provider, &t.model);
        // MessagePosted, steer activity, and TurnChanged are durable: answer the caller before waiting for the stopped process to exit and starting codex_run.
        if let Some(re) = self.early.take() { let _ = re.send(Ok(())); }
        self.steering = true; self.codex_run(&t, &cwd, &run).await; self.steering = false; Ok(())
    }

    /// Hub.deliver.ride: a message for a running Codex turn is posted now and waits as the thread's ride.
    async fn codex_ride(&mut self, msg: &str, text: &str, role: &str, origin: Option<(String, String, String)>) -> Result<(), String> { self.ride_post(msg, text, role, origin, false, vec![]).await }
    /// `room`: it waits as a room's post does (a Stop leaves it for the next turn, and starts none); `extra` goes in the same commit.
    async fn ride_post(&mut self, msg: &str, text: &str, role: &str, origin: Option<(String, String, String)>, room: bool, extra: Vec<Value>) -> Result<(), String> {
        let (now, th) = (now_s(), self.th.clone());
        let ride = { let w = self.ag.world().await; w.setting(&format!("ride.{th}")).to_string() };
        let mut posted = json!({"$":"MessagePosted","thread":th,"msg":msg,"role":role,"text":text,"at":now}); self.audience(&mut posted, true).await; // it waits: what is said until it is read is not for it
        let mut ev = vec![posted];
        if let Some((from, kind, r)) = &origin { ev.push(json!({"$":"MessageFrom","thread":th,"msg":msg,"from":from,"kind":kind,"ref":r,"at":now})) }
        let next = if room || origin.as_ref().is_some_and(|(from, kind, _)| kind == "room" && from != "person") { codex::ride_add_room(&ride, msg, text) } else { codex::ride_add(&ride, msg, text) };
        ev.extend(extra); ev.push(set(format!("ride.{th}"), next, now));
        if !self.commit(ev).await { return Err(NOT_STORED.into()) }
        self.recent.push_back(msg.to_string()); if self.recent.len() > RECENT { self.recent.pop_front(); }
        Ok(())
    }

    /// The message is stored, with what it brought along, and its sender not yet answered: what is chosen from now on is for the next one.
    async fn dials_now(&mut self) {
        let two = { let w = self.ag.world().await; (w.setting(&format!("effort.{}", self.th)).to_string(), w.setting(&format!("speed.{}", self.th)).to_string()) };
        self.dials = Some(two);
    }
    /// The effort or the speed a start runs with: a message's own (`dials`), else the thread's now.
    fn dial(&self, w: &world::World, k: &str) -> String {
        match (&self.dials, k) { (Some((e, _)), "effort") => e.clone(), (Some((_, s)), "speed") => s.clone(), _ => w.setting(&format!("{k}.{}", self.th)).to_string() }
    }

    /// The same message started again (a hung start, a busy writer, a lost session): at the effort and speed it was sent with.
    async fn codex_rerun(&mut self, t: &world::T, cwd: &str, text: &str) {
        let was = std::mem::replace(&mut self.dials, self.ran.clone()); self.codex_run(t, cwd, text).await; self.dials = was;
    }

    /// Codex.go: one process for this turn (`codex exec`, resumed on the session); persistent drivers (`agy` CLI) reuse a warm process across turns when their launch key is unchanged.
    async fn codex_run(&mut self, t: &world::T, cwd: &str, text: &str) {
        let t_start = Instant::now(); self.cut = false;
        let (now, th) = (now_s(), self.th.clone());
        if crate::copy::turn_gated(self.pressed) || self.ag.stopped.load(Relaxed) || !self.ag.hub.cfg.home.exists() { return } // Copy.turns: only a person's turn starts an agent on a copy
        self.next_ride = false;
        self.given_load().await; let text = &self.given.with(&th, text.to_string())[..]; // what a cut turn left unread goes ahead
        let said = self.skill_words(text);
        self.codex = t.provider != "claude"; self.prov = t.provider.clone();
        self.cx.running = true; self.ag.stats.turns.fetch_add(1, Relaxed);
        let (root, effort, think, session_w, project2, bot2, want_speed) = {
            let w = self.ag.world().await;
            (
                w.roots.get(&t.project).cloned().unwrap_or_default(),
                self.dial(&w, "effort"),
                self.cx.think,
                w.threads.get(&th).map(|x| x.session.clone()).unwrap_or_else(|| t.session.clone()),
                t.project.clone(),
                w.bot(&th).to_string(),
                self.dial(&w, "speed"),
            )
        };
        self.ran = Some((effort.clone(), want_speed.clone()));
        if let Err(e) = remake_folder(cwd, &root).await { let (why, kind) = start_failed("codex", &e); self.ag.stats.spawn_failures.fetch_add(1, Relaxed); self.fail(why, kind, &format!("spawn-{now}")).await; return }
        let model = crate::settings::models::sanitize_model_now(&t.provider, &t.model);
        self.model = model.clone();
        self.runtime = t.runtime.clone();
        let ent_pol = crate::enterprise::policy::wait_for_initial_sync(
            &self.ag.hub.cfg.home,
            crate::enterprise::policy::INITIAL_SYNC_WAIT,
        )
        .await;
        if let Err(denial) = ent_pol.check_llm(&t.provider, &model, None, &effort) {
            self.fail(denial.message, "policy", &format!("policy-{now}")).await;
            return;
        }
        // infinite context (agents/recall.rs): a new turn runs in a fresh session with the view ahead of its text; a steer keeps the running turn's session
        let fresh = !self.person && !self.steering && self.ag.recall_on(&th);

        let denied = self.ag.denied(&th, &ent_pol).await;
        // Persistent warm-process key (e.g. standalone `agy` CLI): reuse live process when model, effort, runtime, interaction, cwd, speed, account binding, MCP, and CLI are unchanged.
        let standalone_agy = t.provider == "antigravity" && !providers::agy::pinned(&self.ag.host.home.to_string_lossy());
        let reuse_key = if standalone_agy {
            let mcp_fp = crate::mcpx::svc::fingerprint(&th, &t.provider, cwd).await;
            let agy_stamp = providers::agy_cli::find_for(&self.ag.host.home).map(|p| proc::path_stamp(&p)).unwrap_or_default();
            let acct_binding = if !self.person && crate::settings::accounts::supported(&t.provider) {
                let raw = self.ag.hub.setting(&crate::settings::accounts::binding_key(&th, &t.provider)).await.unwrap_or_default();
                let b: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                let id = b["id"].as_str().unwrap_or("");
                if id.is_empty() { String::new() } else { format!("{id}:{}", b["epoch"].as_u64().unwrap_or(0)) }
            } else { String::new() };
            format!("{}|{}|{}|{}|{}|cwd:{cwd}|speed:{want_speed}|acct:{acct_binding}|mcp:{mcp_fp}|cli:{agy_stamp}{}", t.provider, model, effort, t.runtime, t.interaction,
                // a stricter policy (or one lifted) starts agy again at its next turn; no policy: the key is as it was
                if denied.any() { format!("|policy:{denied:?}") } else { String::new() })
        } else {
            String::new()
        };

        let can_reuse = !fresh
            && !self.steering
            && !reuse_key.is_empty()
            && self.live_proc.as_ref().is_some_and(|p| p.person == self.person && p.key == reuse_key)
            && self.driver.as_ref().is_some_and(|d| d.persistent());

        if can_reuse {
            let orig_text = text.to_string();
            let (body, imgs) = if text.contains('$') {
                let (host, cwd2, text2, prov2, model2, p2, b2, said) = (self.ag.host.clone(), cwd.to_string(), text.to_string(), t.provider.clone(), model.clone(), project2.clone(), bot2.clone(), said.clone());
                tokio::task::spawn_blocking(move || {
                    inputs::driver_input(skill_text(&host, &cwd2, &text2, &said, [&prov2, &model2, &p2, &b2], false))
                }).await.unwrap_or_default()
            } else {
                inputs::driver_input(text.to_string())
            };
            let a = providers::TurnIn { thread: th.clone(), cwd: cwd.into(), home: self.ag.host.home.to_string_lossy().into_owned(), model: model.clone(), session: session_w.clone(), runtime: t.runtime.clone(), effort: effort.clone(), think, text: body, images: imgs, ..Default::default() };
            let next_lines = self.driver.as_mut().map(|d| d.next_turn(&a)).unwrap_or_default();
            if !next_lines.is_empty() {
                let mut sent_ok = true;
                if let Some(p) = &self.live_proc {
                    for l in next_lines {
                        if p.input.try_send(l).is_err() { sent_ok = false; break }
                    }
                } else { sent_ok = false; }
                if sent_ok {
                    self.heard = Instant::now();
                    self.cmds = cmds::Cmds::new(); self.given.sent("", true);
                    self.wait.clear();
                    self.resumed = session_w;
                    self.spawn_in = Some((String::new(), orig_text.clone(), orig_text));
                    if turn_timing_on() { eprintln!("turn-timing: {th} {} warm_reuse={:.2}ms", t.provider, t_start.elapsed().as_secs_f64() * 1000.0); }
                    return
                }
            }
            // Live process exited or failed to take input: fall through to cold spawn.
        }

        let Some(made) = providers::driver(&t.provider) else { self.fail(format!("{} threads are not run by the Rust hub yet", t.provider), "spawn", &format!("spawn-{now}")).await; return };
        let mut prog = match if self.person { self.person_prog(made.cli) } else { self.ag.cli.resolve(made.cli) } { Ok(p) => p, Err(e) => { let hint = made.driver.install_hint().map(|h| format!(". {h}")).unwrap_or_default(); self.ag.stats.spawn_failures.fetch_add(1, Relaxed); self.fail(format!("could not start {}: {e}{hint}", made.cli), "spawn", &format!("spawn-{now}")).await; return } };
        self.queue_stop(); self.wait_pending_stop().await;
        self.lines = None; self.exit = None; self.driver = None; self.resumed.clear(); self.spawn_in = None;
        // as for Claude (`spawn`): a thread bound to a named account runs under that profile's own home, after its identity is rechecked; one that cannot start goes on another login (`account_route`)
        let (mut acct_env, mut acct_args, mut busy, mut session_over) = (vec![], vec![], None, None::<String>);
        if !self.person && crate::settings::accounts::supported(&t.provider) {
            let raw = self.ag.hub.setting(&crate::settings::accounts::binding_key(&th, &t.provider)).await.unwrap_or_default();
            let b: Value = serde_json::from_str(&raw).unwrap_or(Value::Null); let id = b["id"].as_str().unwrap_or("").to_string();
            if !id.is_empty() {
                match Box::pin(self.account_route(&b, &id, &t.provider)).await {
                    Ok((plan, s)) => { if let Some((plan, busy_on, _)) = plan { prog = plan.program; acct_env = plan.env; acct_args = plan.args; busy = Some(busy_on); } session_over = s; }
                    Err(e) if e == STOPPED => { self.cut = true; return }
                    Err(e) => { if self.login_refused(&e).await { return } self.ag.stats.spawn_failures.fetch_add(1, Relaxed); self.fail(format!("could not start {}: {e}", made.cli), "spawn", &format!("spawn-{now}")).await; return }
                }
            }
        }
        let gen = format!("{now}-{}", self.ag.seq()); self.ag.set_gen(&th, &gen);
        let session = if self.person { String::new() } else { session_over.unwrap_or(session_w) }; // a copied session is never resumed in side-by-side mode; another login's is not either (`account_route`)
        let session = if fresh { String::new() } else { session };
        let resumed_session = session.clone();
        let orig_text = text.to_string();
        let text = if fresh { self.ag.recall_turn(&th, text).await } else { text.to_string() };
        let url = self.ag.mcp.get().map(|m| m.url(&th, &gen)).unwrap_or_default();
        let t_ctx = Instant::now();
        self.ag.pick_at_start(&th, cwd, &session, (&t.provider, &model), "", self.person || !acct_env.is_empty()).await;
        // Resumed standalone `agy` CLI turns do not send `a.prompt` (`agy_cli::input` only prepends instructions when session is empty).
        let skip_prompt = standalone_agy && !session.is_empty();
        let coordinates = self.ag.world().await.coordinates(&th);
        let (prompt, mcp_launch) = tokio::join!(
            async {
                if skip_prompt {
                    self.ag.refresh_kicad_env().await;
                    String::new()
                } else {
                    self.ag.prompt_context_with(&th, cwd, &t.provider, &model, self.person || !acct_env.is_empty(), Some(&orig_text), fresh).await.text()
                }
            },
            crate::mcpx::svc::launch(&th, &t.provider, &url, cwd, coordinates),
        );
        let ctx_ms = t_ctx.elapsed().as_secs_f64() * 1000.0;
        let (body, imgs) = if text.contains('$') {
            let (host, cwd2, text2, prov2, model2) = (self.ag.host.clone(), cwd.to_string(), text.to_string(), t.provider.clone(), model.clone());
            tokio::task::spawn_blocking(move || inputs::driver_input(skill_text(&host, &cwd2, &text2, &said, [&prov2, &model2, &project2, &bot2], false))).await.unwrap_or_default()
        } else {
            inputs::driver_input(text)
        };
        if self.ag.stopped.load(Relaxed) || !self.ag.hub.cfg.home.exists() { return }
        let person_home = if self.person { self.person_child().ok().map(|pc| pc.home) } else { None };
        let acct_codex_home = acct_env.iter().find(|(k, _)| k == "CODEX_HOME").map(|(_, v)| v.as_str());
        let codex_home = codex::resolve_codex_home(acct_codex_home, self.ag.cli.test_mode(), self.person, person_home.as_deref(), &self.ag.host.user_home);
        let settings = { let w = self.ag.world().await; providers::SETTINGS.iter().map(|k| (k.to_string(), w.setting(k).to_string())).collect() };
        let a = providers::TurnIn { thread: th.clone(), cwd: cwd.into(), home: self.ag.host.home.to_string_lossy().into_owned(), model: model.clone(), session, runtime: t.runtime.clone(), effort, think, text: body, images: imgs, prompt, mcp_url: url.clone(), pcbparts_url: String::new(), gen: gen.clone(), settings, mcp: mcp_launch, speed: String::new(), speed_args: vec![], codex_home, no_store: self.relaunch, denied };
        let a = providers::TurnIn { pcbparts_url: a.mcp.parts.clone(), ..a };
        // the speed dial (agents/speed.rs): the mode the thread's model takes, passed the provider's way; recorded for the thread's usage (`turn.tier.<thread>`)
        let a = { let info = speed::info_now();
            let mode = speed::effective(&info, &t.provider, &model, &want_speed); let how = speed::how(&info, &t.provider, &model, mode);
            providers::TurnIn { model: how.model.unwrap_or(a.model.clone()), speed: mode.to_string(), speed_args: how.args, ..a } };
        self.tier_set(&th, &a.speed, now).await;
        let mut driver = made.driver;
        let t_prep = Instant::now();
        let (d, a, prepared) = match proc::file_work(move || { let r = driver.prepare(&a); (driver, a, r) }).await { Ok(x) => x, Err(_) => return };
        driver = d;
        if let Err(e) = prepared { let hint = driver.install_hint().map(|h| format!(". {h}")).unwrap_or_default(); self.ag.stats.spawn_failures.fetch_add(1, Relaxed); self.fail(format!("could not start {}: {e}{hint}", made.cli), "spawn", &format!("spawn-{now}")).await; return }
        let prep_ms = t_prep.elapsed().as_secs_f64() * 1000.0;
        let (mut args, mut env, start) = (driver.argv(&a), driver.env(&a), driver.start(&a));
        if !acct_args.is_empty() { acct_args.extend(args); args = acct_args } env.extend(acct_env); env.extend(self.ag.kicad_env.lock().unwrap().clone());
        // the KiCad actor its own scripts (KiStack's layout tools) name themselves by, so their edits are this thread's in the open editor
        env.push(("BACKPLANE_KICAD_ACTOR".into(), crate::files::kicad::coedit::client_name(&crate::files::kicad::coedit::Who::Agent(&th))));
        let keep = driver.take_files();
        // the OS sandbox this thread's project asks for (agents/sandbox): Strict on a machine that cannot keep it starts nothing and says what is missing
        let boxed = match sandbox::for_thread(&self.ag, &th, cwd, &prog, &env, person_home.as_deref()).await { Ok(b) => b, Err(e) => { self.ag.stats.spawn_failures.fetch_add(1, Relaxed); self.fail(e, "spawn", &format!("spawn-{now}")).await; return } };
        let spawned = if self.person { match self.person_child() { Ok(pc) => proc::spawn_boxed(boxed.as_ref(), Some(&pc), &prog, &args, std::path::Path::new(cwd), None, &env, keep), Err(e) => Err(std::io::Error::new(std::io::ErrorKind::Other, e)) } } else { proc::spawn_boxed(boxed.as_ref(), None, &prog, &args, std::path::Path::new(cwd), self.ag.cli.dir(), &env, keep) };
        match spawned {
            Ok(mut p) => { self.ag.memory_watch(&th, p.pid); self.ag.stats.procs_spawned.fetch_add(1, Relaxed); self.heard = Instant::now();
                // a fresh ledger, as a Claude spawn starts with: one a Claude process left (lifecycle mode) would let beat's Stuck end this provider's turns after 120 s of quiet thinking
                self.driver = None;
        self.cmds = cmds::Cmds::new(); self.wait.clear(); self.resumed = resumed_session; self.spawn_in = Some((String::new(), orig_text.clone(), orig_text)); self.spawn_n += 1;
                self.start = driver.speaks_first().then(|| hungstart::Start::new(Instant::now(), self.steering, self.relaunch));
                self.given.sent("", true); for l in start { let _ = p.input.try_send(l); }
                let live_key = if driver.persistent() { reuse_key } else { String::new() };
                if driver.closes_stdin() { p.input = mpsc::channel(1).0 } /* the writer ends once what was queued is written, and the process reads EOF */ self.driver = Some(driver); self.live_proc = Some(Live { input: p.input, pid: p.pid, key: live_key, freedom: None, asks: true, tightened: false, speed: "", person: self.person, _busy: busy }); self.lines = Some(p.lines); self.exit = Some(p.exit);
                if turn_timing_on() { eprintln!("turn-timing: {th} {} cold_spawn total={:.2}ms ctx+mcp={ctx_ms:.2}ms prepare={prep_ms:.2}ms skip_prompt={skip_prompt}", t.provider, t_start.elapsed().as_secs_f64() * 1000.0); } }
            Err(e) => {
                self.ag.stats.spawn_failures.fetch_add(1, Relaxed);
                let msg = format!("could not start {}: {e}", made.cli);
                let msg = if t.provider == "codex" { codex::enrich_error(msg, &t.runtime, cfg!(windows)) } else { msg };
                self.fail(msg, "spawn", &format!("spawn-{now}")).await;
            }
        }
    }

    fn permission_reply(&self, req: &Value, verdict: Value) {
        if let Some(p) = &self.live_proc {
            let line = json!({"type":"control_response","response":{"subtype":"success",
                "request_id":req["request_id"],"response":verdict}}).to_string();
            let input = p.input.clone();
            tokio::spawn(async move { let _ = input.send(line).await; });
        }
    }

    async fn permission_request(&mut self, req: Value) {
        let Some(server) = self.ag.mcp.get() else {
            return self.permission_reply(&req, mcp::perm_deny("Permission service unavailable"));
        };
        if !self.cx.running || self.asked.len() >= 16 {
            return self.permission_reply(&req, mcp::perm_deny("Cannot open a permission request"));
        }
        match server.claude_permission(&self.ag, &self.th, req["request"].clone()).await {
            mcp::Permission::Reply(v) => self.permission_reply(&req, v),
            mcp::Permission::Ask(ev) => {
                let ask = ev["id"].as_str().unwrap().to_owned();
                let pend = self.ag.pending_ev(&self.th, 1, "", now_s()).await;
                self.ag.driver_asks.lock().unwrap().insert(ask.clone(), self.th.clone());
                self.asked.insert(ask.clone(), req);
                // A reply waiting for space must precede the question, even if this is the first successful write.
                if !self.commit(vec![ev, pend]).await {
                    self.ag.driver_asks.lock().unwrap().remove(&ask);
                    if let Some(req) = self.asked.remove(&ask) {
                        self.permission_reply(&req, mcp::perm_deny("Could not publish the request"));
                    }
                }
            }
        }
    }

    /// A permission/question the process asked (providers::Driver docs): allowed-for-session answers at once, else an ask for the person.
    async fn driver_ask(&mut self, request: &Value, at: u64) -> Option<Vec<Value>> {
        let info = self.driver.as_ref()?.ask_info(request)?; let th = self.th.clone();
        let session_ok = info.kind == "approval" && !crate::google::tools::never_auto_approve(&info.tool) && self.ag.world().await.sessions.contains(&(th.clone(), info.tool.clone())); // Perm.session_ok
        if session_ok { let lines = self.driver.as_mut().map(|d| d.answer(request, "accept")).unwrap_or_default(); if let Some(p) = &self.live_proc { for l in lines { let _ = p.input.try_send(l); } } return None }
        if self.asked.len() >= 16 { let lines = self.driver.as_mut().map(|d| d.answer(request, "deny")).unwrap_or_default(); if let Some(p) = &self.live_proc { for l in lines { let _ = p.input.try_send(l); } } return None } // bounded: too many waiting
        let ask = hub_id("q", at, self.ag.seq());
        self.asked.insert(ask.clone(), request.clone()); self.ag.driver_asks.lock().unwrap().insert(ask.clone(), th.clone());
        let pend = self.ag.pending_ev(&th, 1, "", at).await;
        Some(vec![json!({"$":"AskOpened","id":ask,"thread":th,"kind":info.kind,"tool":info.tool,"detail":info.detail,"options":info.options,"at":at}), pend])
    }

    /// Ride.note + Ride.start for a note that is not a person's message (a wake, an escalation, a coordinator's report, or a quiet FYI):
    /// the note joins the thread's ride (once per id). A running Claude turn takes the ride on its input at once; for any other provider, only
    /// `RideMode::Steer` (and never a quiet `told:` / `RideMode::Note`) restarts a running turn, while `RideMode::Defer` and `RideMode::Note`
    /// wait in `ride.<thread>` so running processes and their background tasks stay untouched. On an idle thread, only non-quiet modes start a turn.
    /// `with` (the answered card's closing; a deferred note only) is written in the same commit as the note, wherever that goes: when the log does not take it,
    /// the card is open, the agent hears nothing, and who answered is told.
    async fn wake_ride(&mut self, id: String, text: String, mode: RideMode, with: Vec<Value>) -> Result<(), String> {
        let (mut t, mut cwd, cx, ride) = { let w = self.ag.world().await; let Some(t) = w.threads.get(&self.th).cloned() else { return Err("unknown thread".into()) }; (t, w.cwd(&self.th), w.cx(&self.th), w.setting(&format!("ride.{}", self.th)).to_string()) };
        if t.archived || t.deleted { return Err("the thread is gone".into()) }
        if t.provider != "claude" && providers::driver(&t.provider).is_none() { return Err(format!("{} threads are not run by the Rust hub yet", t.provider)) }
        let quiet = mode == RideMode::Note || id.starts_with("told:");
        let (now, th, answered, was) = (now_s(), self.th.clone(), !with.is_empty(), self.before());
        let v = if quiet { codex::ride_add_k(&ride, &id, &text, true) } else if mode == RideMode::Defer { codex::ride_add_room(&ride, &id, &text) } else { codex::ride_add_k(&ride, &id, &text, false) };
        let running = self.cx.running || t.turn == "running";
        let keep = |mut ev: Vec<Value>| {
            if v != ride {
                ev.push(set(format!("ride.{th}"), v.clone(), now));
            }
            ev
        };
        if crate::copy::person_only() {
            let ev = keep(with);
            if !self.commit(ev).await && answered { return self.not_stored(was).await }
            return Ok(())
        } // Copy.turns: on a copy the note waits in the ride for the person's next message
        if running && t.provider == "claude" && self.live_proc.is_some() { // Ride.note.k True: into the running turn at once, with whatever waited (a "running" turn with no process, after a restart, keeps the ride)
            let msg = hub_id("w", now, self.ag.seq()); let block = codex::ride_input(&v); self.give(&msg, "Backplane", &block, false).await;
            let mut ev = codex::ride_done_events(&th, &v, "into the running turn", now, !ride.is_empty()); ev.extend(with); ev.push(set(format!("ridden.{th}"), now.to_string(), now));
            if !self.commit(ev).await && answered { return self.not_stored(was).await }
            if let Some(re) = self.early.take() { let _ = re.send(Ok(())); }
            self.cwd = cwd.clone();
            self.auto = true; self.by_person = false; // after the running step, in this turn (arrive.rs)
            self.rides_as(&msg, &v);
            self.claude_send(&t, &cwd, &msg, &block, &block, now).await; return Ok(())
        }
        if running && t.provider != "claude" && mode == RideMode::Steer && !quiet { // an active wake into a non-Claude running turn: it starts again at once with the note (and whatever waited), what it had streamed kept
            let key = format!("ride:{id}"); if self.recent.contains(&key) { return Ok(()) } // once per id, as the ride had it
            self.recent.push_back(key); if self.recent.len() > RECENT { self.recent.pop_front(); }
            self.give_ride(&v).await; let mut ev = self.cut_in(&hub_id("w", now, self.ag.seq()), now).await; ev.extend(codex::ride_done_events(&th, &v, "with the steer", now, !ride.is_empty())); self.commit(ev).await;
            let input = codex::ride_input(&v); let row = self.steer_row(&id, "system", &input).await; return self.steer_as(row, input).await // (the ride is handed over here: what steer reads back may not have it yet)
        }
        if running || quiet || self.budget_pause_if_reached(now).await || self.quota_pause_if_reached(now).await {
            let ev = keep(with);
            if !self.commit(ev).await && answered { return self.not_stored(was).await }
            return Ok(())
        } // a running turn without steer, quiet note on idle thread, or budget/quota pause keeps the ride saved
        self.by_person = false;
        // Ride.start: an idle thread starts a turn with the waiting rides (single commit; clear `ride.<th/>` only if previously non-empty)
        self.cx = cx; self.cwd = cwd.clone(); self.codex = t.provider != "claude"; self.prov = t.provider.clone(); self.model = crate::settings::models::sanitize_model_now(&t.provider, &t.model); self.writer_lock_tries = 0;
        let msg = hub_id("w", now, self.ag.seq()); let input = codex::ride_input(&v); self.give(&msg, "Backplane", &input, false).await;
        let mut ev = codex::ride_done_events(&th, &v, "with a new turn", now, !ride.is_empty()); self.ride_audience(&v, &mut ev).await; ev.push(json!({"$":"TurnChanged","thread":th,"state":"running","at":now}));
        ev.extend(with); let mark = audience::mark_of(&ev);
        if !self.commit(ev).await { if answered { return self.not_stored(was).await } self.owe_mark(mark) }
        if answered { if let Some(re) = self.early.take() { let _ = re.send(Ok(())); } } // the person's tap does not wait for the agent's start
        self.cx.running = true; self.ag.stats.turns.fetch_add(1, Relaxed); // #1163: the folder is a repository and snapshotted before the turn's own captures and before the agent gets anything (snapguard.rs)
        let stop_gen = self.hist_ends.stop_gen();
        if !self.guard_turn_start(&mut t, &mut cwd, None, stop_gen).await || { self.jobs_start(&cwd, &codex::ride_last(&v)); !self.settle_ends(stop_gen).await } {
            self.restore_stopped_ride(&v).await;
            return Ok(())
        }
        if self.codex { self.codex_run(&t, &cwd, &input).await } else { self.auto = true; self.rides_as(&msg, &v); self.claude_send(&t, &cwd, &msg, &input, &input, now).await }
        if std::mem::take(&mut self.cut) { self.restore_stopped_ride(&v).await }
        Ok(())
    }

    /// A Stop ended the start of a turn: the mail that went with it, and a message nobody typed, wait for the next one.
    async fn stopped_start(&mut self, ride: &str, auto: Option<(String, String)>) {
        self.restore_stopped_ride(ride).await;
        if let Some((msg, text)) = auto { if self.ag.world().await.running(&self.th) { if let Some(ev) = Actor::ride_keep(&self.ag, &self.th, &[(String::new(), msg, text)], now_s()).await { self.commit(vec![ev]).await; } } }
    }
    /// So do the hand-overs, which are off the queue once nothing but the login is left to wait for.
    async fn owed_back(&mut self) {
        let now = now_s(); let th = self.th.clone();
        let ev: Vec<Value> = std::mem::take(&mut self.owed).into_iter().map(|(m, t)| json!({"$":"TurnQueued","thread":th,"msg":m,"text":t,"at":now})).collect();
        if !ev.is_empty() { self.commit(ev).await; }
    }

    /// Stop cancelled a turn during pre-turn setup (`guard_turn_start`/`settle_ends`) after `ride.<thread>` was drained
    /// and before the agent received any input: put the entries back with room posts made quiet.
    async fn restore_stopped_ride(&mut self, ride: &str) {
        if !ride.is_empty() {
            let k = format!("ride.{}", self.th);
            let (running, cur) = { let w = self.ag.world().await; (w.running(&self.th), w.setting(&k).to_string()) };
            if running {
                let held = codex::ride_stop_rooms(ride).unwrap_or_else(|| ride.to_string());
                if held != cur {
                    self.commit(vec![set(k, held, now_s())]).await;
                }
            }
        }
    }

    /// Ride.after: a turn that ended with wake-worthy mail waiting starts the next at once with it (Ride.run).
    /// Quiet notes (`ride_note`, `told:`) stay in `ride.<thread>` for the next real turn instead of waking an idle thread.
    async fn codex_next(&mut self) {
        if crate::copy::person_only() { return } // Copy.turns: the ride waits for the person's next message
        let th = self.th.clone();
        let (t, mut cwd, ride) = { let w = self.ag.world().await; (w.threads.get(&th).cloned(), w.cwd(&th), w.setting(&format!("ride.{th}")).to_string()) };
        let Some(mut t) = t else { return }; if !codex::ride_wakes(&ride) || t.archived || t.deleted || providers::driver(&t.provider).is_none() { return }
        if self.budget_pause_if_reached(now_s()).await || self.quota_pause_if_reached(now_s()).await { return } // optional per-task budget / unattended quota stop: pause autonomous continuation
        self.give_ride(&ride).await; let now = now_s(); let mut ev = codex::ride_done(&th, &ride, "with a new turn", now); self.ride_audience(&ride, &mut ev).await;
        ev.push(json!({"$":"TurnChanged","thread":th,"state":"running","at":now}));
        let mark = audience::mark_of(&ev); if !self.commit(ev).await { self.owe_mark(mark) } self.cwd = cwd.clone(); self.writer_lock_tries = 0; // #1163: the folder is a repository and snapshotted before the turn's own captures and before the agent gets anything (snapguard.rs)
        let stop_gen = self.hist_ends.stop_gen();
        if !self.guard_turn_start(&mut t, &mut cwd, None, stop_gen).await || { self.jobs_start(&cwd, &codex::ride_last(&ride)); !self.settle_ends(stop_gen).await } {
            self.restore_stopped_ride(&ride).await;
            return
        }
        self.codex_run(&t, &cwd, &codex::ride_input(&ride)).await;
        if std::mem::take(&mut self.cut) { self.restore_stopped_ride(&ride).await }
    }

    /// One read of a Codex-shaped process's lines (Hub.agent_line for the provider): only while the turn runs.
    async fn codex_batch(&mut self, ls: Vec<String>) {
        let st = &self.ag.stats; st.lines.fetch_add(ls.len() as u64, Relaxed); st.max_batch_lines.fetch_max(ls.len() as u64, Relaxed);
        let at = now_s(); self.heard = Instant::now(); self.start = None;
        let mut events: Vec<Value> = vec![]; let mut clear = false; let mut ended = false; let mut lost = false; let mut writer_lock = false; let mut act: Option<crate::settings::driver::Act> = None; let mut dropped = false;
        let mut batch_watchdog_why: Option<&'static str> = None;
        let mut posted = 0;
        for l in ls {
            if lost || writer_lock { break }
            if l.trim().is_empty() { continue }
            let raw = crate::store::clean(&l);
            let line = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| { self.ag.stats.bad_lines.fetch_add(1, Relaxed); Value::String(raw.to_string()) });
            if let Some(why) = crate::state::fam::watchdog::line_why(&line) {
                if batch_watchdog_why.is_none() || (batch_watchdog_why == Some("agent thinking") && why != "agent thinking") {
                    batch_watchdog_why = Some(why);
                }
            }
            let re = match self.driver.as_mut() { Some(d) => d.on_line(&line), None => continue };
            if let Some(p) = &self.live_proc { for s in re.send { let _ = p.input.try_send(s); } }
            if !self.cx.running { continue } // stopped_turn_quiet: what a stopped turn's process still says is old news
            for v in re.shapes {
            self.tools.see(&self.prov, &v);
            if v["type"] == "bp.ask" { if let Some(e) = self.driver_ask(&v["request"], at).await { events.extend(e) } continue }
            if v["type"] == "thread.started" || v["type"] == "item.delta" || v["type"] == "item.completed" { self.resumed.clear(); self.writer_lock_tries = 0; }
            // Codex's thread-writer-lock check runs in Session initialization before `thread.started` is emitted;
            // matching only while `resumed` is still non-empty prevents mid-turn tool output from falsely retrying (#2382).
            let is_writer_lock = match v["type"].as_str() {
                Some("turn.failed" | "error") => self.can_retry_writer_lock() && codex_active_writer_conflict(codex_fail_msg(&v)),
                _ => false,
            };
            if is_writer_lock { writer_lock = true; break } // transient writer-lock race on resume: retry with backoff (#2382)
            let is_lost = match v["type"].as_str() {
                Some("turn.failed") => self.can_retry_lost() && session_gone(codex_fail_msg(&v)),
                Some("error") => self.can_retry_lost() && codex_error_session_gone(codex_fail_msg(&v)),
                _ => false,
            };
            if is_lost { lost = true; break } // the CLI never had the session: not a failed turn yet (session_lost)
            // it is at work on its input, or says itself how that ended
            if matches!(v["type"].as_str(), Some("item.delta" | "item.completed" | "turn.completed" | "turn.failed" | "error")) { self.given.heard(None) }
            let mut fx = self.cx.codex_line(&v, &self.prov.clone(), &self.model.clone(), at);
            let end = turn_end(&fx.events);
            let verdict = crate::settings::driver::on_line(&self.ag.hub, self.ag.accounts.get(), &self.th, &v, end.as_deref(), &mut self.limit_seen).await;
            if let Some(info) = verdict.failure { self.tag_worker_failure(&mut fx.events, info).await }
            let (drop_end, vevents) = (verdict.drop_turn_end, verdict.events); if verdict.act.is_some() { act = verdict.act } dropped |= drop_end;
            if let Some(id) = codex::step_for(&v).or(fx.ended.take()) { self.jobs_step(&id) } // what a command changed is its row's, captured at its end
            if posted > 0 && !fx.deltas.is_empty() {
                self.live_close().await; posted = 0; clear = false;
            }
            for d in &fx.deltas {
                self.ag.stats.deltas.fetch_add(1, Relaxed);
                if self.live.is_empty() { self.live_gen = now_ms() }
                if self.live.len() + d.len() <= LIVE_CAP { self.live.push_str(d) }
                if !self.hushed() { let _ = self.ag.hub.live_delta(&self.th, d).await; }
            }
            if fx.events.iter().any(|e| e["$"] == "MessagePosted" && e["role"] == "assistant") {
                posted = self.live.len();
            }
            if !dropped {
                if let Some(e) = self.partial_from(at, posted, end.as_deref(), false) {
                    posted = self.live.len();
                    events.push(e);
                }
            }
            for mut e in fx.events {
                if drop_end && failure_row(&e) { continue }
                if self.prov == "codex" && e["$"] == "ActivityLogged" && e["tone"] == "error" && e["kind"] == "codex" {
                    if let Some(summary) = e["summary"].as_str() {
                        let enriched = codex::enrich_error(summary.to_string(), &self.runtime, cfg!(windows));
                        if enriched != summary { e["summary"] = json!(enriched); }
                    }
                }
                if e["$"] == "TurnChanged" && e["state"] != "running" { e["_end"] = json!(true) }
                if v["type"] != "item.started" && e["$"] == "ActivityLogged" && e["tone"] == "tool" { if let Some(a) = e["act"].as_str() { self.jobs_step(a) } }
                if e["$"] == "TurnChanged" && e["state"] != "running" {
                    self.cx.running = false; self.writer_lock_tries = 0; ended = true; clear = true; self.jobs_end().await;
                    if e["state"] == "failed" && !self.last_user.is_empty() { events.push(e); events.push(set(format!("failed.{}", self.last_user), "1".into(), at)); continue }
                }
                events.push(e);
            }
            events.extend(vevents);
            if fx.delta_end { clear = true }
            }
        }
        if let Some(why) = batch_watchdog_why {
            if let Some(p) = crate::statehost::policies() { events.extend(p.line_why(&self.th, at, why)); } // Watchdog.line: at most once per batch
        }
        if dropped { // The next account gets the conversation, including any unposted tail.
            clear = true; self.cx.running = false;
            if let Some(e) = self.partial_from(at, posted, None, true) { events.push(e) }
        }
        if clear { self.live_close().await }
        let failed_turn = events.iter().any(|e| e["$"] == "TurnChanged" && e["state"] == "failed");
        self.write_events(events, true).await;
        // If retry_writer_lock returns false (e.g. thread archived/hub stopped), `gone()` still terminates the turn.
        if writer_lock && self.retry_writer_lock().await { return }
        if lost && self.session_lost().await { return }
        if let Some(a) = act { crate::settings::driver::spawn_act(self.ag.clone(), self.th.clone(), a) }
        let kill_now = ended && (self.driver.as_ref().map_or(false, |d| d.ends_on_turn_end()) || (failed_turn && self.driver.as_ref().map_or(false, |d| d.persistent())));
        if kill_now { self.queue_stop(); self.lines = None; self.exit = None; self.asked.clear(); self.live_proc = None; self.driver = None; self.ag.stats.procs_exited.fetch_add(1, Relaxed); } // Grok.stop / failed persistent turn: SIGTERM after the turn's events
        if ended {
            self.tools.clear(); self.mail_mark();
            if self.live_proc.is_none() || self.driver.as_ref().map_or(false, |d| d.persistent()) { self.codex_next().await }
            else { self.next_ride = true }
        }
    }

    /// Claude: the process (started if it is not the right one) takes the message on its input.
    async fn claude_send(&mut self, t: &world::T, cwd: &str, msg: &str, text: &str, agent_text: &str, now: u64) {
        self.thinking = ThinkingRun::default(); self.cut = false; let into = std::mem::take(&mut self.into);
        if crate::copy::turn_gated(self.pressed) { return } // Copy.turns: nothing but a person's turn writes to an agent on a copy
        let th = self.th.clone(); let (cwd, msg, text, mut agent_text) = (cwd.to_string(), msg.to_string(), text.to_string(), agent_text.to_string());
        // the thread's MCP servers are part of the key: a list changed in Settings > MCP (or by an agent) starts Claude again at its next turn, on the same session
        // the speed dial too: a thread turned to Fast starts Claude again at its next turn with fast mode in its settings, on the same session
        let model = crate::settings::models::sanitize_model_now("claude", &t.model);
        let (want, tb, fb, inv) = {
            let w = self.ag.world().await;
            (
                self.dial(&w, "speed"),
                w.setting(&format!("account.thread.{th}.claude")).to_string(),
                w.setting(&crate::settings::accounts_hub::fallback_key(&th)).to_string(),
                w.setting("accounts.inventory").to_string(),
            )
        };
        let active_acct = if self.person {
            String::new()
        } else if let Some(v) = serde_json::from_str::<Value>(&fb).ok().filter(|v| v.is_object()) {
            v["id"].as_str().unwrap_or("").to_string()
        } else {
            serde_json::from_str::<Value>(&tb).ok().and_then(|v| v["id"].as_str().map(str::to_string)).unwrap_or_default()
        };
        let base_info = speed::info_now_arc();
        let eff_info = crate::present::keys::info_for_profile("claude", &active_acct, &inv, &base_info);
        let tier = speed::effective(&eff_info, "claude", &model, &want);
        // the company's policy as it is now, for every new turn: a routine's, a bot's and a queued message come here without `turn.start`, and a live process was started
        // under the policy of its day. A message into a running turn goes on its input as ever.
        let ent_pol = crate::enterprise::policy::wait_for_initial_sync(&self.ag.hub.cfg.home, crate::enterprise::policy::INITIAL_SYNC_WAIT).await;
        if ent_pol.is_enforced() && !self.cmds.open("") {
            let effort = { let w = self.ag.world().await; self.dial(&w, "effort") };
            if let Err(denial) = ent_pol.check_llm("claude", &model, None, &effort) { self.fail(denial.message, "policy", &format!("policy-{now}")).await; return }
        }
        let key_head = rules::agent_key(&model, &t.runtime, &t.interaction, self.cx.think);
        let key_tail = format!("|mcp:{}|skills:{}{}|cli:{}", crate::mcpx::svc::fingerprint(&th, "claude", &cwd).await, crate::skillx::svc::fingerprint(&th, "claude").await, format!("{}{}", if self.ag.in_review(&th).await { "|review" } else { "" }, sandbox::key_for(&self.ag, &th).await), // a review runs with deny rules for design files (snapguard.rs): a change of mode starts Claude again
            if self.person { self.person_prog("claude").map(|p| proc::path_stamp(&p)).unwrap_or_default() } else { self.ag.cli.cli_stamp("claude") }); // a CLI updated while the hub runs starts again at its next turn
        // tools the policy takes away (or gives back) start Claude again at its next turn, on the same session; no policy: the key is as it was
        let denied = claude_denies(self.ag.denied(&th, &ent_pol).await);
        let key_tail = if denied.is_empty() { key_tail } else { format!("{key_tail}|policy:{}", denied.join(",")) };
        // turned off: a process that was started asking for the next prompt starts again without it
        let key_tail = if crate::present::suggest::on(&self.ag.hub.setting(crate::present::suggest::ON).await.unwrap_or_default()) { key_tail } else { key_tail + "|nosuggest" };
        let key = format!("{key_head}|speed:{tier}{key_tail}");
        // a live process with a command still open (a turn in flight) is never replaced for a changed model/mode key: the message goes on its input (the CLI queues it) and the new key applies from the next process
        // infinite context (agents/recall.rs): a new turn (no command open: a message into a running turn goes on its input) starts a fresh session with the view
        // If an earlier Stop is still waiting on a wedged Claude process, kill that process tree immediately so the new message never queues into a blocked stdin.
        let wedged = self.interrupt_deadline.take().is_some();
        let mcp_dead = self.mcp_disconnected && !self.cx.running && !self.cmds.open("");
        // a turn made tighter stays with its process to its end, also one without a command open (an older CLI, a turn Claude started by itself): a new process would have the mode set by now
        let tight = into && self.live_proc.as_ref().is_some_and(|p| p.key.ends_with(TIGHTER));
        let fresh = !tight && !self.person && !self.cmds.open("") && self.ag.recall_on(&th); let mut began = false;
        if wedged || mcp_dead || fresh || self.live_proc.as_ref().map_or(true, |p| p.person != self.person || (p.key != key && !tight && !self.cmds.open(""))) {
            if wedged || mcp_dead { self.cmds = cmds::Cmds::new(); self.wait.clear(); }
            self.stop().await; self.lines = None; self.exit = None;
            self.recall_fresh = fresh;
            if let Err(e) = self.spawn(t, &cwd, &key_head, &key_tail, Some(&text)).await {
                self.recall_fresh = false;
                if e == STOPPED { self.cut = true; self.acct_tries = 0; return }
                if self.login_refused(&e).await { return }
                if account_err(&e) && self.account_retry(&msg, &text, &agent_text, &e).await { return }
                let (why, kind) = start_failed("claude", &e); self.ag.stats.spawn_failures.fetch_add(1, Relaxed); self.fail(why, kind, &format!("spawn-{now}")).await; return
            }
            self.acct_tries = 0;
            if fresh { self.handover = false; agent_text = self.ag.recall_turn(&th, &agent_text).await; }
            else if std::mem::take(&mut self.handover) { let ctx = crate::commands::lost_session_context(&self.ag.hub, &th, &text).await; if !ctx.is_empty() { agent_text = format!("{ctx}\n\n{agent_text}") } }
            began = true;
        }
        self.given_load().await; agent_text = self.given.with(&th, agent_text); // what a cut turn left unread goes ahead
        let said = self.skill_words(&agent_text);
        if began { self.spawn_in = Some((msg.to_string(), text.to_string(), agent_text.to_string())); }
        // Preserve the running process's actual launched tier (including when reusing a busy process while a turn is in flight).
        let running_tier = self.live_proc.as_ref().map_or(tier, |p| p.speed);
        self.tier_set(&th, running_tier, now).await; self.cx.tier_want = running_tier.to_string(); self.cx.tier = running_tier.to_string();
        let uuid = rules::hub_uuid(now, &format!("{th}/{msg}"));
        self.cmds = self.cmds.accept(&uuid); self.sent.push_back((uuid.clone(), msg.clone(), text.clone())); if self.sent.len() > RECENT { self.sent.pop_front(); }
        let auto = std::mem::take(&mut self.auto);
        let busy = self.cmds.open(&uuid) || self.cmds.wake; let pri = arrive::priority(auto, busy, self.arrive.takes_next, arrive::always_now());
        // the calls this line will have refused, or the question it closes, were declined by nobody: the agent is told
        if pri == "now" && !agent_text.starts_with('/') { if let Some(n) = arrive::note(self.arrive.open(), self.asked.len()) { agent_text = arrive::wrap(n, &agent_text) } }
        let bound = { let raw = self.ag.hub.setting(&crate::settings::accounts::binding_key(&th, "claude")).await.unwrap_or_default(); !serde_json::from_str::<Value>(&raw).ok().map_or(String::new(), |b| b["id"].as_str().unwrap_or("").to_string()).is_empty() };
        let isolated = self.person || bound; // an account profile or the person mode runs Claude without the person's own skills and plugins
        let line = { let (text2, cwd2, host, uuid2) = (agent_text.clone(), cwd.clone(), self.ag.host.clone(), uuid.clone()); // Media.claude: images read, `$skill` mentions made real
            let (project2, bot2) = { let w = self.ag.world().await; (t.project.clone(), w.bot(&th).to_string()) };
            tokio::task::spawn_blocking(move || { let body = skill_text(&host, &cwd2, &text2, &said, ["claude", &model, &project2, &bot2], isolated); inputs::claude_line_blocks(&body, &uuid2, pri) }).await.unwrap_or_default() };
        let sent = self.live_proc.as_ref().map(|p| p.input.try_send(line));
        if matches!(sent, Some(Ok(()))) {
            self.cmds = self.cmds.sent(&uuid); self.given.sent(&uuid, !busy);
            if auto { let x = (uuid.clone(), msg.clone(), text.clone()); if busy { self.arrive.held.push(x) } else { self.arrive.first.push(x) } }
            self.mail_mark();
        } else { self.fail("the agent is not taking input".into(), "input", &hub_id("in", now, 0)).await }
    }

    /// The folder a turn starts in, once the thread's first worktree is there. The message is stored and the thread shows running by now, so a client sees it at work, a Stop
    /// ends the wait and a restart finds the turn. False: nothing starts (a Stop, or it was said why); a thread made for a worktree is never started in the project folder
    /// because its worktree failed. No repository or no commit yet (WorktreeSkipped) is no failure: there the project folder is its place, and the job has said so.
    async fn own_folder(&mut self, t: &mut world::T, cwd: &mut String, stop_gen: u64) -> bool {
        if !t.worktree.is_empty() || t.env != "worktree" { return true }
        // the job that runs now, else the one that ran when this message was sent: it may have failed before this turn could look, and the agent must not start in the
        // project folder then. It counts for that message alone; one sent after the failure starts there, as the thread says
        let job = crate::commands::worktree::making(&self.ag.hub, &self.th).or(self.wt_job.take());
        if t.wt_skipped && !job.as_ref().is_some_and(|j| j.end.borrow().is_some()) { return true }
        let mut why = None;
        if let Some(job) = job {
            if let Some(re) = self.early.take() { let _ = re.send(Ok(())); }
            let mut run = job.end.clone(); let e = self.hist_ends.clone(); let end = Instant::now() + WT_LIMIT;
            let mut ended = tokio::select! { biased; _ = e.stopped_since(stop_gen) => return false, r = tokio::time::timeout(WT_SAY, async { while run.changed().await.is_ok() {} }) => r.is_ok() };
            if !ended {
                let now = now_s(); let what = job.copying();
                let line = if what.is_empty() { "Making this thread's worktree takes a while; the agent starts when it is ready\u{2026}".to_string() } else { format!("Copying this folder's uncommitted files into the thread's worktree ({what}); the agent starts when it is ready\u{2026}") };
                self.commit(vec![json!({"$":"ActivityLogged","thread":self.th,"act":hub_id("k", now, self.ag.seq()),"tone":"info","kind":"git","summary":line,"at":now})]).await;
                ended = tokio::select! { biased; _ = e.stopped_since(stop_gen) => return false, r = tokio::time::timeout_at(end.into(), async { while run.changed().await.is_ok() {} }) => r.is_ok() };
            }
            let words = |why: &str| format!("not started: this thread's worktree could not be made ({why}). Send the message again to work in the project folder, or start a new thread.");
            why = if ended { job.end.borrow().as_deref().map(words) } else { Some(format!("not started: this thread's worktree is still being made after {} min. Send the message again to wait for it, or start a new thread.", WT_LIMIT.as_secs() / 60)) };
            if why.is_none() && !self.ag.world().await.threads.get(&self.th).is_some_and(|x| !x.worktree.is_empty() || x.wt_skipped) { why = Some(words("the job ended without one")) }
        }
        // read again also when no job runs any more: it may have ended since the caller looked
        { let w = self.ag.world().await; let Some(x) = w.threads.get(&self.th) else { return false };
            t.worktree = x.worktree.clone(); t.branch = x.branch.clone(); t.wt_skipped = x.wt_skipped; *cwd = w.cwd(&self.th); }
        self.cwd = cwd.clone();
        let Some(why) = why else { return true };
        self.fail(why, "git", &hub_id("git", now_s(), self.ag.seq())).await;
        false
    }
    /// Pre-turn git snapshot before the agent gets anything: answers the caller first (the turn's events are already durable) so
    /// `turn.start` / `thread_send` never block on a slow snapshot, and cancels cleanly if `interrupt` / `stop` arrives while waiting.
    async fn guard_turn_start(&mut self, t: &mut world::T, cwd: &mut String, text: Option<&str>, stop_gen: u64) -> bool {
        if let Some(re) = self.early.take() { let _ = re.send(Ok(())); }
        // A queued turn may have waited through a drive change. It cannot confirm.
        if text.is_none() {
            if let Err(why) = crate::files::history_guard::check(&self.ag.hub, &self.th, None).await {
                self.fail(why, "git", &hub_id("git", now_s(), self.ag.seq())).await;
                return false
            }
        }
        if !self.own_folder(t, cwd, stop_gen).await { return false }
        match self.ag.turn_guard_start_interruptible(&self.th, cwd, text, &self.hist_ends, stop_gen).await {
            Ok(true) => true,
            Ok(false) => false,
            Err(why) => { self.fail(why, "git", &hub_id("git", now_s(), self.ag.seq())).await; false }
        }
    }

    /// Hub.post.go: a new turn's design baseline (checkpoint 0 and a step), taken in the background.
    /// Before a turn's input reaches the agent: wait for the earlier turn's end captures. Only this thread's start waits (the actor is this thread's own task): when it has to, the caller
    /// is answered first, the events being durable, so a client that sent the message is not held (and with it everything else it asks on its connection) for the capture.
    async fn settle_ends(&mut self, stop_gen: u64) -> bool {
        if self.hist_ends.n.load(Relaxed) > 0 { if let Some(re) = self.early.take() { let _ = re.send(Ok(())); } }
        ends_settled(self.hist_ends.clone(), self.ag.clone(), self.th.clone(), CKPT_SAY, stop_gen).await
    }
    fn jobs_start(&mut self, cwd: &str, entry: &str) { self.hist_started = self.hist(HistJob::Start(cwd.to_string(), entry.to_string())); }
    /// A tool call ended (Steps.claude): a step after it. A turn ended (Ended.out): a step and a checkpoint.
    fn jobs_step(&mut self, entry: &str) { let cwd = self.cwd.clone(); let _ = self.hist(HistJob::Step(cwd, entry.to_string())); }
    async fn jobs_end(&mut self) {
        // Only emit `HistJob::End` when `jobs_start` actually started history tracking for this turn:
        // a failure inside `guard_turn_start` (e.g. pre-turn snapshot timeout) never ran `jobs_start` or the agent,
        // so queueing an unmatched `HistJob::End` would capture an initial baseline with `w=""` and display a phantom "1 design change".
        if std::mem::take(&mut self.hist_started) { let cwd = self.cwd.clone(); let _ = self.hist(HistJob::End(cwd)); }
        let (ag, th) = (self.ag.clone(), self.th.clone());
        let guard = ag.turn_guards.lock().unwrap().remove(&th); // this turn's (#1163), taken now: the next turn's may be in place before the task below runs
        // Settle the history before this actor takes the next queued message.
        if let Some(start) = guard.as_ref().and_then(|g| g.history.as_ref()) {
            crate::files::history_guard::finished(&ag.hub, &th, start).await;
        }
        tokio::spawn(async move { if let Some(g) = guard { ag.turn_guard_end(&th, g).await } ag.design_turn_end(&th).await });
    }
    /// A thread's design-history captures run one after another, in the order they were asked for: two captures overlapping on one thread's index could see each other's
    /// changes (a step logged against the wrong entry, or an index lock clash), and a turn's end capture must not be overtaken by the next turn's start.
    /// Bounded: a burst of tool-end steps past HIST_STEPS_MAX waiting is dropped (counted), starts and ends always fit. The worker ends after HIST_IDLE with nothing to do
    /// (a deleted or retired thread's actor sends nothing more), and the wait for one capture that hangs ends after HIST_JOB so the later ones still run (the future is dropped; a git child it already started is not killed and may run beside the next one, rarely).
    fn hist(&mut self, j: HistJob) -> bool {
        if self.ag.stopped.load(Relaxed) || !self.ag.hub.cfg.home.exists() { return false }
        let is_step = matches!(j, HistJob::Step(..));
        for attempt in 0..2 {
            if self.hist_tx.is_none() {
                let (tx, rx) = mpsc::channel::<(Option<JobGuard>, HistJob)>(HIST_CAP); self.hist_tx = Some(tx);
                let (hub, th, home) = (self.ag.hub.clone(), self.th.clone(), self.ag.host.home.to_string_lossy().into_owned()); let ends = self.hist_ends.clone();
                tokio::spawn(hist_worker(rx, HIST_IDLE, HIST_JOB, move |j| { let (hub, th, home, ends) = (hub.clone(), th.clone(), home.clone(), ends.clone()); async move {
                    match j {
                        HistJob::Start(cwd, entry) => { hist::checkpoint0(hist::code_dir(&hub, &th, &cwd).await, th.clone()).await; hist::step(hub, th, cwd, entry, home, "start").await }
                        HistJob::Step(cwd, entry) => hist::step(hub, th, cwd, entry, home, "").await,
                        HistJob::End(cwd) => { let _done = EndDone(ends); hist::step(hub.clone(), th.clone(), cwd.clone(), String::new(), home, "").await; let code = hist::code_dir(&hub, &th, &cwd).await; hist::checkpoint(code.clone(), th.clone()).await; crate::files::rail_diff_count(&hub, &th, &code).await /* the rail's Diff badge, from the checkpoint just made */ }
                    } } }));
            }
            let tx = self.hist_tx.as_ref().unwrap();
            if is_step && tx.capacity() < HIST_CAP - HIST_STEPS_MAX { self.ag.stats.hist_dropped.fetch_add(1, Relaxed); return false } // a burst of tool ends: the newest state is captured by the next step or the end
            let is_end = matches!(j, HistJob::End(..)); if is_end { self.hist_ends.n.fetch_add(1, Relaxed); }
            let unsent = |a: &Actor| if is_end { a.hist_ends.n.fetch_sub(1, Relaxed); }; // the capture will not run: nothing to wait for
            match tx.try_send((Some(JobGuard::new(&self.ag)), j.clone())) {
                Ok(()) => return true,
                Err(mpsc::error::TrySendError::Closed(_)) if attempt == 0 => { unsent(self); self.hist_tx = None } // the worker ended while idle: start another
                Err(_) => { unsent(self); self.ag.stats.hist_dropped.fetch_add(1, Relaxed); return false }
            }
        }
        false
    }

    /// SIDE-BY-SIDE.md checks 2, 5 and the person's home: the folder, the live log's tail, and BACKPLANE_PERSON_HOME. Err: the reason, nothing starts.
    async fn person_checks(ag: Arc<Agents>, cwd: String) -> Result<(), String> {
        let home = person::person_home().ok_or("BACKPLANE_PERSON_HOME is not set: the person's agent has no home to run with")?; if !home.is_dir() { return Err(format!("BACKPLANE_PERSON_HOME {} is not a folder", home.display())) }
        let roots: Vec<String> = { let w = ag.world().await; w.roots.values().cloned().collect() };
        let live = person::live_log().ok_or("BACKPLANE_LIVE_LOG is not set: the same-folder check against the live Backplane cannot be made")?;
        let live_home = live.parent().map(|p| p.to_path_buf());
        let real = person::check_folder(&cwd, &roots, &ag.hub.cfg.home, live_home.as_deref())?;
        let (base, copy_last) = ag.copy_point.lock().unwrap().clone(); let tail = person::lines_since(&live, 16 << 20, &copy_last)?;
        let lines: Vec<&str> = tail.iter().map(String::as_str).collect();
        if let Some(why) = person::live_conflict(&person::LiveFold::fold(&base, &lines), &real) { return Err(why) }
        Ok(())
    }
    fn person_child(&self) -> Result<proc::PersonChild, String> {
        let home = person::person_home().ok_or("BACKPLANE_PERSON_HOME is not set")?; let path = std::env::join_paths(person::person_dirs(&home)).map_err(|e| e.to_string())?; Ok(proc::PersonChild { home, path })
    }
    fn person_prog(&self, cli: &str) -> Result<std::path::PathBuf, String> {
        let c = self.person_child()?; std::env::split_paths(&c.path).map(|d| d.join(cli)).find(|p| p.is_file()).ok_or_else(|| format!("{cli} is not installed for the person (looked in their PATH and the usual install directories under {})", c.home.display()))
    }

    /// One line on the thread about its account (kind `account-start`: not progress, so a restart's carry-on still never repeats itself, world.rs `carry_text_last`).
    async fn account_note(&mut self, tone: &str, text: String) {
        let (now, th) = (now_s(), self.th.clone());
        self.commit(vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("ac", now, self.ag.seq()),"tone":tone,"kind":"account-start","summary":text,"at":now})]).await;
    }
    /// The login a start bound to account `id` runs on. Its own account, waited for while a status check runs on it (the inventory after a restart; said once when that takes a
    /// while), up to ACCOUNTS_WAIT. A changed identity stops here. For other failures, an expired sign-in with another account to take over goes to the driver's failover (Err EXPIRED, `login_refused`:
    /// the thread moves with its context); otherwise another saved account of the provider, and last the CLI's own login (Ok None), said in one line. Err: no route to any login.
    /// Ok: the plan (None: the CLI's own login), and the session to resume when it is not the thread's current one (`Some("")`: a new one, the conversation handed over).
    /// A session belongs to the login it ran on: the thread's own is kept in the fallback record (`fallback_key`) and resumed when the thread is back on its account.
    /// Both launch paths box this routing future to keep it out of the actor's nested command and timer
    /// futures. This leaves room on the Windows worker stack for their debug poll frames.
    async fn account_route(&mut self, b: &Value, id: &str, provider: &str) -> Result<(Option<(crate::settings::accounts_io::LaunchPlan, crate::settings::accounts_hub::Busy, String)>, Option<String>), String> {
        use crate::settings::{accounts_hub as ah, accounts_io::EXPIRED};
        if account_failing(&self.ag.hub, &self.th) { return Err("Accounts are not available; select the default account".into()) }
        let (mgr, hub) = (self.ag.accounts_mgr(), self.ag.hub.clone());
        let bound = b["epoch"].as_u64().unwrap_or(0);
        // signed in again since the thread was bound, as the same login by the provider's own word: the thread stays on its account, under its new number. The sessions went with
        // the old login's store, so it goes on in a new one with the conversation handed over. Any other new login is refused below.
        let again = mgr.same_login_now(id, bound);
        if let Some(e) = again {
            use crate::settings::accounts as ac;
            let mut evs = vec![set(ac::binding_key(&self.th, provider), ac::binding_show(id, e), now_s())];
            let ck = ac::chosen_key(&self.th, provider);
            if let Ok(mut c) = serde_json::from_str::<Value>(&hub.setting(&ck).await.unwrap_or_default()) { if c["id"] == id && c["epoch"] == bound { c["epoch"] = json!(e); evs.push(set(ck, c.to_string(), now_s())) } }
            hub.commit_many(&evs).await.map_err(|e| format!("{e:#}"))?;
        }
        let epoch = again.unwrap_or(bound).to_string();
        let name = |m: &crate::settings::accounts_io::Accounts, id: &str| m.snapshot()["profiles"].as_array().and_then(|a| a.iter().find(|p| p["id"] == id).and_then(|p| p["label"].as_str().map(str::to_string))).filter(|l| !l.is_empty()).unwrap_or_else(|| "This thread's account".into());
        // a Stop ends the wait for an account at any point (a check that runs goes on by itself)
        let (ends, then) = (self.hist_ends.clone(), self.stops_then); let stop = ends.stopped_since(then); tokio::pin!(stop);
        let t0 = Instant::now(); let mut said = false;
        let own = loop {
            let fut = mgr.launch_plan(id, &epoch, provider); tokio::pin!(fut);
            let fut = async { tokio::select! { biased; _ = &mut stop => Err(STOPPED.to_string()), r = fut => r } }; tokio::pin!(fut);
            let r = if said { fut.await } else { tokio::select! { r = &mut fut => r, _ = tokio::time::sleep(Duration::from_secs(3)) => { said = true; let n = name(&mgr, id); self.account_note("info", format!("Waiting for accounts: checking {n} before the turn starts")).await; fut.await } } };
            match r { Err(e) if e.contains("status check did not finish") && t0.elapsed() < ACCOUNTS_WAIT => continue, r => break r }
        };
        let fb_key = ah::fallback_key(&self.th);
        let rec: Value = serde_json::from_str(&hub.setting(&fb_key).await.unwrap_or_default()).unwrap_or(Value::Null);
        let (on_fallback, current) = (rec.is_object(), rec["id"].as_str().unwrap_or("").to_string());
        let e = match own {
            Ok(plan) => {
                if again.is_some() {
                    if on_fallback { let _ = hub.commit_many(&[set(fb_key, String::new(), now_s())]).await; }
                    return Ok((Some((plan, ah::Busy::for_thread(mgr, id, &self.th), id.to_string())), Some(String::new())))
                }
                if !on_fallback { return Ok((Some((plan, ah::Busy::for_thread(mgr, id, &self.th), id.to_string())), None)) }
                let _ = hub.commit_many(&[set(fb_key, String::new(), now_s())]).await; // back on its own account, in its own session
                return Ok((Some((plan, ah::Busy::for_thread(mgr, id, &self.th), id.to_string())), Some(rec["session"].as_str().unwrap_or("").to_string())))
            }
            Err(e) if e == STOPPED => return Err(e),
            Err(e) => e,
        };
        // A changed sign-in requires a choice even when another login has capacity.
        if e == crate::settings::accounts_io::IDENTITY_CHANGED { return Err(e) }
        // a thread on a gateway account runs the gateway's models, which no other login has: it waits for its own account (the retry says why), never moves
        if mgr.kind_of(id).0 == crate::settings::accounts_io::GATEWAY { return Err(e) }
        let own_session = if again.is_some() { String::new() } else if on_fallback { rec["session"].as_str().unwrap_or("").to_string() } else { self.ag.world().await.threads.get(&self.th).map(|t| t.session.clone()).unwrap_or_default() };
        // the session to go on in: the one it already runs on the same fallback, else a new one
        let session_for = |target: &str| if on_fallback && current == target { None } else { Some(String::new()) };
        let others = ah::others(&hub, &mgr, provider, id).await;
        if e.contains(EXPIRED) && !others.is_empty() { return Err(e) }
        let n = name(&mgr, id);
        for (oid, oepoch, olabel) in others {
            let oepoch_s = oepoch.to_string();
            if let Ok(plan) = tokio::select! { biased; _ = &mut stop => return Err(STOPPED.into()), r = mgr.launch_plan(&oid, &oepoch_s, provider) => r } {
                let session = session_for(&oid);
                let _ = hub.commit_many(&[set(fb_key, json!({"id":oid,"epoch":oepoch,"from":id,"session":own_session}).to_string(), now_s())]).await;
                if session.is_some() { self.account_note("info", format!("Started on {}: {n} cannot start a turn now ({e})", if olabel.is_empty() { "another account" } else { &olabel })).await; }
                return Ok((Some((plan, ah::Busy::for_thread(mgr, &oid, &self.th), oid)), session))
            }
        }
        if !tokio::select! { biased; _ = &mut stop => return Err(STOPPED.into()), r = mgr.default_login(provider) => r } { return Err(e) }
        let session = session_for("");
        let _ = hub.commit_many(&[set(fb_key, json!({"id":"","from":id,"session":own_session}).to_string(), now_s())]).await;
        if session.is_some() { self.account_note("info", format!("Started on this computer's own {} login: {n} cannot start a turn now ({e})", ah::provider_title(provider))).await; }
        Ok((None, session))
    }
    /// A Claude start that could not get an account on any route: said in one line, and tried again by itself after a wait (`account_backoff`); the turn stays running, nobody has
    /// to send it again. The uberbot's threads get the most tries. False when the tries are spent: the turn fails, and the person gets the one sign-in alert.
    async fn account_retry(&mut self, msg: &str, text: &str, agent_text: &str, e: &str) -> bool {
        let (bub, title) = { let w = self.ag.world().await; (Agents::priority(&w, &self.th), w.threads.get(&self.th).map(|t| t.title.clone()).unwrap_or_default()) };
        let max = if bub { ACCOUNT_RETRIES_BUB } else { ACCOUNT_RETRIES };
        if self.acct_tries >= max {
            self.acct_tries = 0;
            let raw = self.ag.hub.setting(&crate::settings::accounts::binding_key(&self.th, "claude")).await.unwrap_or_default();
            let id = serde_json::from_str::<Value>(&raw).ok().and_then(|b| b["id"].as_str().map(str::to_string)).unwrap_or_default();
            let title = if title.is_empty() { "a turn".to_string() } else { format!("\u{201c}{title}\u{201d}") };
            crate::settings::accounts_hub::alert_start(&self.ag.hub, "claude", &id, &title, e).await;
            return false
        }
        let wait = account_backoff(self.acct_tries); self.acct_tries += 1;
        self.account_note("info", format!("Waiting for an account to start on: {e}. Trying again in {} s.", wait.as_secs().max(1))).await;
        let (tx, cmd) = (self.ag.actor(&self.th), Cmd::Retry { msg: msg.into(), text: text.into(), agent_text: agent_text.into() });
        tokio::spawn(async move { tokio::time::sleep(wait).await; let _ = tx.send(cmd).await; });
        true
    }

    async fn spawn(&mut self, t: &world::T, cwd: &str, key_head: &str, key_tail: &str, turn_text: Option<&str>) -> Result<(), String> {
        if self.ag.stopped.load(Relaxed) || !self.ag.hub.cfg.home.exists() { return Err("agents shut down".into()) }
        self.handover = false;
        let project_root = { self.ag.world().await.roots.get(&t.project).cloned().unwrap_or_default() };
        remake_folder(cwd, &project_root).await?;
        let mut prog = if self.person { self.person_prog("claude")? } else { self.ag.cli.resolve("claude")? };
        let (now, th) = (now_s(), self.th.clone());
        // a thread bound to a named account runs under that profile's own CLAUDE_CONFIG_DIR, after its identity is rechecked (no model turn); one that cannot start a turn now
        // goes on another of the provider's saved accounts, then on the CLI's own login, said in one line (`account_route`)
        let (mut acct_env, mut acct_args, mut busy, mut session, mut routed_id) = (vec![], vec![], None, t.session.clone(), String::new());
        if !self.person {
            let raw = self.ag.hub.setting(&crate::settings::accounts::binding_key(&th, "claude")).await.unwrap_or_default(); // the hub's own settings: the agents' world does not track this key
            let b: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            let id = b["id"].as_str().unwrap_or("").to_string();
            if !id.is_empty() {
                let (plan, s) = Box::pin(self.account_route(&b, &id, "claude")).await?;
                if let Some((plan, busy_on, acct_id)) = plan { prog = plan.program; acct_env = plan.env; acct_args = plan.args; busy = Some(busy_on); routed_id = acct_id; }
                if let Some(s) = s { session = s; self.handover = true; }
            }
        }
        let fresh = std::mem::take(&mut self.recall_fresh);
        if fresh { session = String::new(); self.handover = false; } // a new turn with infinite context: a fresh session, the view goes with its message
        let gen = format!("{now}-{}", self.ag.seq()); // Hub.gen: the process's generation, which its MCP URL names
        let model = crate::settings::models::sanitize_model_now("claude", &t.model);
        let url = self.ag.mcp.get().map(|m| m.url(&th, &gen)).unwrap_or_default();
        let isolated_ctx = self.person || !acct_env.is_empty();
        self.ag.pick_at_start(&th, cwd, &session, ("claude", &model), &routed_id, isolated_ctx).await;
        let coordinates = self.ag.world().await.coordinates(&th);
        let (prompt, mcp, suggest) = tokio::join!(
            async { self.ag.prompt_context_with(&th, cwd, &t.provider, &model, isolated_ctx, turn_text, fresh).await.text() },
            crate::mcpx::svc::launch(&th, "claude", &url, cwd, coordinates),
            suggests(&self.ag, &self.th, self.by_person && !self.person && acct_args.is_empty(), &prog),
        );
        if self.ag.stopped.load(Relaxed) || !self.ag.hub.cfg.home.exists() { return Err("agents shut down".into()) }
        let own: Vec<String> = self.ag.host.kistack.iter().chain(self.ag.host.bundled.iter()).map(|k| k.to_string_lossy().into_owned()).collect(); // KiStack's and Backplane's own skills
        let mut dirs = own.clone();
        let (bot, effort, think, want) = {
            let w = self.ag.world().await;
            (w.bot(&th).to_string(), self.dial(&w, "effort"), self.cx.think, self.dial(&w, "speed"))
        };
        let ent_pol = crate::enterprise::policy::state_for(&self.ag.hub.cfg.home);
        if let Err(denial) = ent_pol.check_llm("claude", &model, None, &effort) {
            return Err(denial.message);
        }
        if let Some(sx) = crate::skillx::svc::get() {
            if ent_pol.check_capability(crate::enterprise::policy::Capability::ToolsSkillsRun).is_ok() {
                for sk in sx.reg().for_thread("claude", &t.project, &bot) {
                    let d = crate::skillx::model::skill_dir(&self.ag.host.home, &sk.id);
                    if d.is_dir() { dirs.push(d.to_string_lossy().into_owned()); }
                }
            }
        }
        dirs.push(self.ag.host.home.join("attachments").to_string_lossy().into_owned());
        let plugins = skills::plugins_for(&th, own);
        let inv = self.ag.world().await.setting("accounts.inventory").to_string();
        let base_info = speed::info_now_arc();
        let eff_info = crate::present::keys::info_for_profile("claude", &routed_id, &inv, &base_info);
        let speed = speed::effective(&eff_info, "claude", &model, &want);
        let key = format!("{key_head}|speed:{speed}{key_tail}");
        let mut disallowed = mcp.disallowed.clone(); if self.ag.in_review(&th).await { disallowed.extend(snapguard::CLAUDE_DENY.iter().map(|x| x.to_string())) } // a review's design files are read-only to Claude's own tools too
        disallowed.extend(claude_denies(self.ag.denied(&th, &ent_pol).await));
        let mut args = rules::claude_args(&rules::ArgsIn { model: &model, session: &session, runtime: &t.runtime, interaction: &t.interaction, prompt: &prompt, dirs: &dirs, effort: &effort, think, plugins: &plugins, mcp_url: &url, mcp_json: &mcp.claude, disallowed: &disallowed, speed, suggest });
        let args_ask = args.iter().any(|a| a == "--permission-prompt-tool");
        // the MCP config holds the thread's key, and the system prompt can be ~30 KB: on every platform both go in
        // private run files (0700 dir, 0600 file, removed when the process exits) instead of argv (F-009, #2258)
        let name: String = th.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        let (rdir, gen2) = (proc::run_dir(&self.ag.run_home()), gen.clone());
        let (mut args, keep) = proc::file_work(move || -> Result<_, String> {
            let mut keep = vec![]; // the files Claude reads at its start, removed when it ends
            keep.extend(rules::mcp_to_file(&mut args, &rdir, &format!("{name}-{gen2}-{}.mcp.json", proc::unique())).map_err(|e| format!("could not write the MCP config for Claude: {e}"))?);
            keep.extend(rules::prompt_to_run_file(&mut args, &rdir, &format!("{name}-{gen2}-{}.prompt.md", proc::unique())).map_err(|e| format!("could not write the system prompt for Claude: {e}"))?);
            if cfg!(windows) {
                keep.extend(rules::json_to_file(&mut args, "--settings", &rdir, &format!("{name}-{gen2}-{}.settings.json", proc::unique())).map_err(|e| format!("could not write the settings for Claude: {e}"))?);
            }
            Ok((args, keep))
        }).await??;
        if !acct_args.is_empty() { acct_args.extend(args); args = acct_args }
        if self.person { args.extend(person::CLAUDE_STRICT.iter().map(|x| x.to_string())) } // only this hub's MCP config; the person's user-level hooks, MCP servers and rules do not load
        self.ag.set_gen(&th, &gen);
        let kicad_env = self.ag.kicad_env.lock().unwrap().clone();
        let host_mcp_timeout = std::env::var(rules::MCP_TOOL_TIMEOUT_VAR).ok();
        let env = rules::claude_env(self.person, &acct_env, &kicad_env, host_mcp_timeout.as_deref());
        let person_home = if self.person { Some(self.person_child()?.home) } else { None };
        let boxed = sandbox::for_thread(&self.ag, &th, cwd, &prog, &env, person_home.as_deref()).await?; // Strict on a machine that cannot keep it: no Claude, and why
        let p = if self.person { proc::spawn_boxed(boxed.as_ref(), Some(&self.person_child()?), &prog, &args, std::path::Path::new(cwd), None, &env, keep) } else { proc::spawn_boxed(boxed.as_ref(), None, &prog, &args, std::path::Path::new(cwd), self.ag.cli.dir(), &env, keep) }.map_err(|e| e.to_string())?;
        self.ag.memory_watch(&th, p.pid);
        self.driver = None;
        self.cmds = cmds::Cmds::new(); self.wait.clear(); let rode = std::mem::take(&mut self.arrive.rode); self.arrive = Default::default(); self.arrive.rode = rode; self.resumed = if self.person { String::new() } else { session.clone() }; self.spawn_n += 1;
        self.ag.stats.procs_spawned.fetch_add(1, Relaxed);
        self.live_proc = Some(Live { input: p.input, pid: p.pid, key, freedom: (t.interaction != "plan").then(|| crate::commands::plan::freedom(&t.runtime)), asks: args_ask, tightened: false, speed, person: self.person, _busy: busy }); self.lines = Some(p.lines); self.exit = Some(p.exit);
        Ok(())
    }

    /// The turn ends in an error row and a failed turn (Hub.spawned.fail, Hub.agent_gone).
    async fn fail(&mut self, text: String, kind: &str, act: &str) { self.fail_k(text, kind, act, false, None).await }
    // The provider metadata is for the launcher's callback. Keep the ordinary failure
    // event unchanged on a person's own turn, including the provider transcript.
    async fn tag_worker_failure(&mut self, events: &mut [Value], failure: Value) {
        let Some(end) = events.iter_mut().rev().find(|e| e["$"] == "TurnChanged" && e["state"] != "running") else { return };
        let w = self.ag.world().await;
        if w.launched.contains_key(&self.th) || w.tasks.values().any(|k| k.child == self.th && !k.terminal()) {
            end["providerFailure"] = failure;
        }
    }

    /// `ended`: the failure is an agent-gone end; a spawn failure is not marked.
    async fn fail_k(&mut self, text: String, kind: &str, act: &str, ended: bool, failure: Option<Value>) {
        let (now, th) = (now_s(), self.th.clone());
        // a start that failed because the provider is not installed here moves on through the fallback order, as a usage limit does (driver.rs `on_missing`)
        if kind == "spawn" && !self.person && !sandbox::view::is_blocked_message(&text) { // a sandbox refusal names a missing program too (bwrap), and is no missing provider
            let v = crate::settings::driver::on_missing(&self.ag.hub, &th, &text).await;
            if v.act.is_some() || v.drop_turn_end {
                let mut ev = vec![json!({"$":"ActivityLogged","thread":th,"act":act,"tone":"warn","kind":kind,"summary":text,"at":now})]; ev.extend(v.events);
                self.live_close().await; self.commit(ev).await; self.cx.running = false; self.jobs_end().await;
                if let Some(a) = v.act { crate::settings::driver::spawn_act(self.ag.clone(), th, a) }
                return
            }
        }
        let mut ev = vec![json!({"$":"ActivityLogged","thread":th,"act":act,"tone":"error","kind":kind,"summary":text,"at":now}), json!({"$":"TurnChanged","thread":th,"state":"failed","at":now})]; if ended { ev[1]["_end"] = json!(true) };
        if let Some(info) = failure { self.tag_worker_failure(&mut ev, info).await }
        if ended && self.codex && kind == "exit" { if let Some(p) = self.partial(now) { ev.insert(0, p) } }
        if ended && !self.last_user.is_empty() { ev.push(set(format!("failed.{}", self.last_user), "1".into(), now)) } // writes failed.<msg> for an agent-gone end, not for a spawn failure
        self.live_close().await; self.write_events(ev, ended).await; self.cx.running = false; self.writer_lock_tries = 0; self.jobs_end().await;
    }

    /// Hub.interrupt: only a running turn is stopped (or a second Stop / Stop with hung background shells escalates immediately).
    /// What streamed so far is posted as the reply; Claude keeps its process when it acknowledges Stop cleanly within `INTERRUPT_GRACE_MS`,
    /// otherwise Backplane terminates the whole process tree (Job Object / process group) so blocked tool calls never hang or leak children.
    /// Err: the agent is stopped, but the log did not take it (`STOP_NOT_STORED`).
    async fn interrupt(&mut self) -> Result<(), String> {
        self.ag.stats.interrupts.fetch_add(1, Relaxed);
        if !self.cx.running && (!self.stop_owed.is_empty() || turn_end(&self.output_owed.rows).is_some()) { // the agent is stopped already: only the log does not know
            if self.interrupt_deadline.is_some() { self.interrupt_escalate(true).await }
            return if self.stop_said().await { Ok(()) } else { Err(STOP_NOT_STORED.into()) }
        }
        self.ag.cancel_questions(&self.th).await;
        self.asked.clear(); let back = std::mem::take(&mut self.back);
        let (running, world_last_user, has_retry, has_resume, ride) = {
            let w = self.ag.world().await;
            (
                w.running(&self.th),
                if self.last_user.is_empty() { w.threads.get(&self.th).map(|t| t.last_user.clone()).unwrap_or_default() } else { String::new() },
                !w.setting(&format!("restart.retry.{}", self.th)).is_empty(),
                !w.setting(&format!("provider.resume.{}", self.th)).is_empty(),
                w.setting(&format!("ride.{}", self.th)).to_string(),
            )
        };
        if !running {
            let mut kept = self.halt_drop().await; // it waited to go on by itself: it does not
            if self.next_ride {
                if let Some(held) = codex::ride_stop_rooms(&ride) {
                    kept &= self.commit(vec![set(format!("ride.{}", self.th), held, now_s())]).await;
                }
            }
            if self.interrupt_deadline.is_some() || (self.live_proc.is_some() && bg::running(&self.cx.bg) > 0) {
                self.interrupt_escalate(true).await;
            }
            return if kept { Ok(()) } else { Err(STOP_NOT_STORED.into()) }
        }
        let (now, th) = (now_s(), self.th.clone()); let mut ev = vec![];
        if !self.live.trim().is_empty() && self.live.len() < LIVE_CAP {
            ev.push(json!({"$":"MessagePosted","thread":th,"msg":format!("live:{th}:{}:stopped", self.live_gen),"role":"assistant","text":self.live,"at":now}));
            self.ahead.push_str(&self.live.clone());
        }
        ev.push(json!({"$":"TurnChanged","thread":th,"state":"interrupted","at":now}));
        if let Some(held) = codex::ride_stop_rooms(&ride) {
            ev.push(set(format!("ride.{th}"), held, now));
        }
        let user = if self.last_user.is_empty() { world_last_user } else { self.last_user.clone() };
        if !user.is_empty() { ev.push(set(format!("stopped.{user}"), "1".into(), now)) }
        if has_retry { ev.push(set(format!("restart.retry.{th}"), String::new(), now)); }
        if has_resume { ev.push(set(format!("provider.resume.{th}"), String::new(), now)); }
        self.rid += 1;
        // Claude.unread: what the CLI holds queued is withdrawn first (it would start a turn with it by itself after the interrupt). The person is told which of theirs;
        // a message nobody typed cannot be sent again by anyone: it waits, quietly, for the thread's next turn (arrive.rs)
        let waiting = self.cmds.waiting(); let mut kept = vec![];
        if !self.arrive.old {
            if let Some(p) = &self.live_proc { for u in &waiting { let _ = p.input.try_send(rules::withdraw_line(u)); } }
            kept = std::mem::take(&mut self.arrive.first); kept.append(&mut self.arrive.held); kept.retain(|(u, _, _)| waiting.contains(u));
            if !kept.is_empty() { if let Some(rk) = Actor::ride_keep(&self.ag, &self.th, &kept, now).await { ev.push(rk); } }
        }
        if let Some(p) = &self.live_proc { let _ = p.input.try_send(rules::interrupt_line(&format!("int-{now}-{}", self.rid))); }
        self.cmds = self.cmds.stop(&[]); self.arrive.held.clear(); self.arrive.first.clear(); self.arrive.stopped(); self.mail_mark();
        // one that was still in the queue stands in the thread as if it had been sent on, and so does the one before it, whose start this Stop ended
        let queued = back.iter().map(|(t, _)| t).filter(|_| back.iter().any(|(_, late)| *late));
        let xs: Vec<&String> = queued.chain(self.sent.iter().filter(|(u, m, _)| waiting.contains(u) && !kept.iter().any(|(_, id, _)| id == m)).map(|(_, _, t)| t)).collect();
        self.arrive.withdrawn = kept.iter().map(|(u, id, _)| (u.clone(), id.clone())).collect();
        if !xs.is_empty() {
            let q = xs.iter().map(|x| format!("\u{201C}{}\u{201D}", x.trim().chars().take(80).collect::<String>().replace(['\t', '\n'], " "))).collect::<Vec<_>>().join(" · "); let n = xs.len();
            let say = if n == 1 { format!("Stop cancelled a message the agent had not read yet: {q}. Send it again if you still want it.") } else { format!("Stop cancelled {n} messages the agent had not read yet: {q}. Send them again if you still want them.") };
            ev.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("u", now, self.ag.seq()),"tone":"error","kind":"stop","summary":say,"at":now}));
        }
        self.live_close().await; let kept = self.commit(ev.clone()).await; self.cx.running = false; self.writer_lock_tries = 0; self.jobs_end().await;
        if !kept { self.stop_owed = ev; self.drain = Some(self.ag.draining.clone()) }
        if let (Some(d), Some(p)) = (self.driver.as_mut(), self.live_proc.as_ref()) { for s in d.on_stop() { let _ = p.input.try_send(s); } }
        if self.codex { self.queue_stop(); self.lines = None; self.exit = None; self.next_ride = false; self.codex_next().await } // AgentStop ends the process (awaited before next codex_run without delaying Interrupt reply); mail waiting starts the next turn (ride_interrupted_starts)
        else if let Some(p) = &self.live_proc { self.interrupt_deadline = Some((p.pid, Instant::now() + interrupt_grace())); }
        if kept { Ok(()) } else { Err(STOP_NOT_STORED.into()) }
    }
    /// Retry the previous output and Stop on the timer and before a new message.
    async fn stop_said(&mut self) -> bool {
        if self.stop_owed.is_empty() && self.output_owed.rows.is_empty() { return true }
        let ev = self.stop_owed.clone(); if !self.commit(ev).await { return false } self.stop_owed.clear(); self.drain = None; true
    }

    /// The wait of a task's own stop is over: one that ended (or left the list) is forgotten; one still at work is marked and the thread says so.
    /// Nothing is killed here: the hub knows the agent's process, not its task's, so ending it takes the whole tree and is the person's press.
    /// A tighter mode into the running turn of Claude: it holds from its next tool call (tested with the CLI 2.1.356). Only tightening goes in, so never a mode that lets this
    /// process do more than it may now; and the process is not used for a later turn, whatever is set by then.
    async fn mode_tighten(&mut self, runtime: &str, reply: oneshot::Sender<bool>) {
        let to = crate::commands::plan::freedom(runtime);
        let now = self.mode_asked.last().map(|m| m.1).or(self.live_proc.as_ref().and_then(|p| p.freedom));
        let (true, false, Some(p), Some(now)) = (self.cx.running, self.codex || self.driver.is_some() || self.person, self.live_proc.as_mut(), now) else { let _ = reply.send(false); return };
        // this turn may do no more than that already. One made tighter stays so to its end, and the thread shows the looser mode again: that is said (with an answer still to come, then)
        if to >= now { let _ = reply.send(true); if to > now && p.tightened && self.mode_asked.is_empty() { self.mode_say(crate::commands::plan::NEXT_TURN).await } return }
        if reply.is_closed() { return }
        self.rid += 1; let rid = format!("{MODE_RID}{}-{}", now_s(), self.rid);
        let line = json!({"type":"control_request","request_id":rid,"request":{"subtype":"set_permission_mode","mode":rules::permission(runtime, "default")}}).to_string();
        let sent = p.input.try_send(line).is_ok(); if sent { if !p.key.ends_with(TIGHTER) { p.key.push_str(TIGHTER) } self.mode_asked.push((rid, to, Instant::now() + MODE_ACK)) }
        let _ = reply.send(sent);
    }
    async fn mode_answered(&mut self, r: &Value) {
        let Some(i) = self.mode_asked.iter().position(|m| r["request_id"] == m.0.as_str()) else { return }; let (_, to, _) = self.mode_asked.remove(i); // (one that came too late has been said: "from the next turn", which is true too)
        let looser = self.ag.world().await.threads.get(&self.th).is_some_and(|t| crate::commands::plan::freedom(&t.runtime) > to); // loosened again before this answer came
        if r["subtype"] != "success" { if !looser { self.mode_say(crate::commands::plan::NEXT_TURN).await } return }
        let asks = self.live_proc.as_mut().map_or(true, |p| { p.freedom = Some(to); p.tightened = true; p.asks });
        self.mode_say(if looser { crate::commands::plan::NEXT_TURN } else if asks { crate::commands::plan::NOW } else { crate::commands::plan::NOW_REFUSED }).await
    }
    /// No acknowledgement by `t`.
    async fn mode_silent(&mut self, t: Instant) {
        let n = self.mode_asked.len(); self.mode_asked.retain(|m| m.2 > t);
        if self.mode_asked.len() < n { self.mode_say(crate::commands::plan::NEXT_TURN).await }
    }
    /// Said while the turn it is about still runs.
    async fn mode_say(&mut self, text: &str) {
        if !self.cx.running { return }
        let (now, n) = (now_s(), self.ag.seq()); let note = crate::commands::plan::mode_note(&self.th, now, n as usize, text); self.commit(vec![note]).await;
    }
    async fn task_stops_due(&mut self) {
        let t = Instant::now();
        let asked: Vec<String> = self.task_stops.iter().filter(|(_, at)| *at <= t).map(|(id, _)| id.clone()).collect();
        self.task_stops.retain(|(_, at)| *at > t);
        let now = now_s(); let mut ev = vec![];
        for id in bg::stops_due(&self.cx.bg, &asked) {
            let title = self.cx.bg.iter().find(|l| bg::field(l, 0) == id).map(|l| bg::work_title(l)).unwrap_or_else(|| id.clone());
            ev.extend(self.cx.bg_doing(&id, bg::STOP_IGNORED, now));
            ev.push(json!({"$":"ActivityLogged","thread":self.th,"act":hub_id("st", now, self.ag.seq()),"tone":"warn","kind":"stop","summary":format!("\u{201C}{}\u{201D} did not stop when asked and may still be running. Stop on it again ends the agent's process and every task it started.", title.chars().take(80).collect::<String>()),"at":now}));
        }
        if !ev.is_empty() { self.commit(ev).await; }
    }
    /// The second Stop on a task that ignored the first: the turn, if one runs, is stopped as Stop does, and the process tree goes at once.
    async fn task_force(&mut self) {
        if self.cx.running { let _ = self.interrupt().await; }
        if self.live_proc.is_some() { self.interrupt_escalate(true).await }
    }

    /// Escalate an unacknowledged Claude Stop (or a second Stop / Stop during hung background shells) to a full process-tree termination.
    async fn interrupt_escalate(&mut self, forced: bool) {
        let expected = self.interrupt_deadline.take().map(|(pid, _)| pid);
        if self.cx.running { return }
        let Some(cur_pid) = self.live_proc.as_ref().map(|p| p.pid) else { return };
        if let Some(pid) = expected { if cur_pid != pid { return } }
        self.ag.stats.procs_exited.fetch_add(1, Relaxed);
        self.stop().await;
        self.lines = None; self.exit = None; self.next_ride = false; self.asked.clear();
        self.cmds = cmds::Cmds::new(); self.wait.clear();
        let now = now_s();
        let mut ev = self.cx.bg_clear(now);
        let msg = if forced {
            "Stopped the agent process tree and its background tasks. Send a message to resume the session."
        } else {
            "The agent did not respond to Stop (blocked in a tool call), so Backplane terminated its process tree. Send a message to resume the session."
        };
        ev.push(json!({"$":"ActivityLogged","thread":self.th,"act":hub_id("st", now, self.ag.seq()),"tone":"info","kind":"stop","summary":msg,"at":now}));
        self.commit(ev).await;
    }

    /// One read's lines: deltas merged, each line judged by the command ledger and turned into events, the events committed together.
    async fn batch(&mut self, ls: Vec<String>) {
        // what the sandbox refused, as the agent's tools said it (agents/sandbox/view.rs): the thread's badge then offers to allow the folder
        if sandbox::view::active_of(&self.th).is_some() { let mut new = false; for l in &ls { new |= sandbox::view::note_output(&self.th, l, now_s()) } if new { self.ag.hub.bump_views() } }
        if self.codex { return self.codex_batch(ls).await }
        let st = &self.ag.stats; st.lines.fetch_add(ls.len() as u64, Relaxed); st.max_batch_lines.fetch_max(ls.len() as u64, Relaxed);
        let ls = lines::merge(ls); let pace = lines::streaming(&ls); let at = now_s();
        // (a predicted next prompt alone is no sign of a turn at work: `beat` still ends one that hangs)
        if !ls.iter().all(|l| l.contains("prompt_suggestion") && serde_json::from_str::<Value>(l).is_ok_and(|v| v["type"] == "prompt_suggestion")) { self.heard = Instant::now(); }
        let mut events: Vec<Value> = vec![]; let mut clear = false; let mut lost = false; let mut sends: Vec<String> = vec![]; let mut act: Option<crate::settings::driver::Act> = None; let mut dropped = false;
        let mut batch_watchdog_why: Option<&'static str> = None;
        let mut batch_task_prog: Vec<Value> = vec![];
        let think_limit = std::env::var("BACKPLANE_THINK_STALL_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(300);
        for l in ls {
            if l.trim().is_empty() { continue }
            let Ok(v) = serde_json::from_str::<Value>(&crate::store::clean(&l)) else { self.ag.stats.bad_lines.fetch_add(1, Relaxed); continue };
            // a question and its end are written as they are read: what the agent wrote before goes first
            if (v["type"] == "control_request" || v["type"] == "control_cancel_request") && !events.is_empty() { if clear { self.live_close().await } self.write_events(std::mem::take(&mut events), true).await; }
            if v["type"] == "control_request" && v["request"]["subtype"] == "can_use_tool" {
                self.permission_request(v).await;
                continue;
            }
            if v["type"] == "control_cancel_request" {
                let ask = self.asked.iter().find(|(_, r)| r["request_id"] == v["request_id"]).map(|(id, _)| id.clone());
                if let Some(id) = ask {
                    self.asked.remove(&id);
                    self.ag.driver_asks.lock().unwrap().remove(&id);
                    let pend = self.ag.pending_ev(&self.th, 0, &id, at).await;
                    self.commit(vec![json!({"$":"AskClosed","id":id,"answer":"","at":at}), pend]).await;
                }
                continue;
            }
            if v["type"] == "control_response" && v["response"]["request_id"].as_str().is_some_and(|r| r.starts_with(MODE_RID)) { self.mode_answered(&v["response"]).await; continue }
            if self.interrupt_deadline.is_some() && interrupt_acked(&v) { self.interrupt_deadline = None }
            if v["type"] == "system" && v["subtype"] == "init" { self.resumed.clear() } // the session it resumed (or made) exists
            if self.cx.running && self.thinking.observe(&v, Instant::now(), think_limit) {
                events.push(json!({"$":"ActivityLogged","thread":self.th,"act":hub_id("ts", at, self.ag.seq()),"tone":"warn","kind":"thinking-stall",
                    "summary":format!("The agent has been thinking for {think_limit} seconds without a new tool call or reply."),"at":at}));
            }
            record_assistant_tools(&mut self.recent_tools, &v);
            if claude_mcp_connected(&v) { self.mcp_disconnected = false }
            else if !self.mcp_disconnected {
                let recent_tools = &self.recent_tools;
                if let Some(why) = claude_mcp_disconnected_with(&v, |id| !id.is_empty() && recent_tools.iter().any(|(tid, is_mcp)| tid == id && !is_mcp)) {
                    self.mcp_disconnected = true;
                    events.push(json!({
                        "$": "ActivityLogged",
                        "thread": self.th,
                        "act": hub_id("mcp", at, self.ag.seq()),
                        "tone": "error",
                        "kind": "mcp",
                        "summary": format!("Backplane MCP tools disconnected from this Claude session ({why}). Retry will restart Claude on the same session to reconnect its tools."),
                        "at": at
                    }));
                }
            }
            if v["type"] == "result" && v["is_error"] == true && self.can_retry_lost() && session_gone(&lines::Cx::why(&v)) { lost = true; continue } // the CLI never had the session: not a failed turn yet (session_lost)
            if let Some(why) = crate::state::fam::watchdog::line_why(&v) {
                if batch_watchdog_why.is_none() || (batch_watchdog_why == Some("agent thinking") && why != "agent thinking") {
                    batch_watchdog_why = Some(why);
                }
            } else if batch_watchdog_why != Some("agent tool or stream output") && crate::state::fam::watchdog::is_progress(&v) {
                batch_task_prog.push(v.clone());
            }
            // Prog: a main-agent task_progress line is written at most once every few seconds (the newest of each task always lands)
            if v["type"] == "system" && v["subtype"] == "task_progress" && v["parent_tool_use_id"].as_str().unwrap_or("").is_empty() {
                let s = self.prog.line(at, v); self.prog = bg::Prog { at: s.at, pend: s.pend }; if !s.flush.is_empty() { events.extend(self.cx.progress(&s.flush, at)) } continue
            }
            // Claude Code's own guess at the next prompt, said after the turn's result (present/suggest.rs): no part of a turn, so the ledger never sees it
            if self.guess.line(&v, &self.cx.session) { continue }
            if v["type"] == "result" { self.ag.restored.lock().unwrap().remove(&self.th); }
            let late = !self.cx.running && self.interrupt_deadline.is_some() && self.cmds.stopped_start(&v); // the stopped turn's own start, read after the Stop
            let verdict = if late { 1 } else { self.cmds.verdict(self.cx.running, &v) }; let text = self.cmds.text(&v); if !late {
                // said before a word of that command streams, and after the last of the one before it
                if let Some(own) = self.own_command(&v, at).await { events.push(own); self.write_events(std::mem::take(&mut events), true).await; }
                self.cmds = self.cmds.see(&v)
            }
            self.sched.see(&v); self.arrive.see(&v, &self.cmds);
            if (v["type"] == "assistant" || v["type"] == "result") && v["parent_tool_use_id"].as_str().unwrap_or("").is_empty() && !self.cmds.ending() { self.given.heard(Some(&self.cmds)) }
            let read = self.arrive.read_after_all(&v); if !read.is_empty() { // read just before the Stop: not a second time
                let k = format!("ride.{}", self.th); let ride = { let w = self.ag.world().await; w.setting(&k).to_string() };
                events.push(set(k, read.iter().fold(ride, |r, id| codex::ride_drop(&r, id)), at));
            }
            let mut fx = match verdict {
                0 => self.cx.line(&v, at),
                1 => self.cx.line_flow(&v, at, Flow::Quiet),
                2 => self.cx.line_flow(&v, at, Flow::Stream),
                3..=5 => {
                    let text = if text.trim().is_empty() { lines::Cx::why(&v) } else { text };
                    if verdict >= 4 { sends.extend(self.cx.bg_stop_lines(&format!("b{at}-{}", self.ag.seq()))) }
                    lines::Fx { events: self.cx.end(verdict, &text, at), ..Default::default() }
                }
                _ => { // 6: Claude started a turn by itself (a background task ended, a wakeup): the thread runs again, with an Act saying why
                    let th = self.th.clone(); let seq = self.ag.seq();
                    let why = lines::wake_text(v["type"] == "command_lifecycle", &self.cx.bg, &v);
                    let newest = { let m = self.ag.hub.model().await; m.threads.get(&th).map(|x| x.last_entry.clone()).unwrap_or_default() };
                    let mut ev = self.cx.wake_start(&why, &newest, seq, at);
                    {
                        let w = self.ag.world().await;
                        let rk = format!("restart.retry.{th}");
                        let pk = format!("provider.resume.{th}");
                        let has_retry = !w.setting(&rk).is_empty();
                        let has_resume = !w.setting(&pk).is_empty();
                        if !has_retry || !has_resume {
                            ev.retain(|e| {
                                if e["$"] == "SettingSet" && e["value"].as_str() == Some("") {
                                    if let Some(k) = e["key"].as_str() {
                                        if (!has_retry && k == rk) || (!has_resume && k == pk) {
                                            return false;
                                        }
                                    }
                                }
                                true
                            });
                        }
                    }
                    let mut fx = self.cx.line_flow(&v, at, Flow::Stream); ev.append(&mut fx.events); fx.events = ev; fx
                }
            };
            if let Some(on) = fx.compacting { self.ag.hub.compacting(&self.th, on && self.cx.running && verdict != 1) } // 1: a stopped or foreign turn's line
            let end = turn_end(&fx.events);
            let verdict = crate::settings::driver::on_line(&self.ag.hub, self.ag.accounts.get(), &self.th, &v, end.as_deref(), &mut self.limit_seen).await; // a provider quota/limit line: hold, switch, start the same request again (Fallback.line)
            if let Some(info) = verdict.failure { self.tag_worker_failure(&mut fx.events, info).await }
            let (drop_end, vevents) = (verdict.drop_turn_end, verdict.events); if verdict.act.is_some() { act = verdict.act } dropped |= drop_end;
            if v["type"] == "user" && v["parent_tool_use_id"].as_str().unwrap_or("").is_empty() { // Steps.claude: a step after the first tool result of a line
                if let Some(id) = v["message"]["content"].as_array().and_then(|a| a.iter().find(|b| b["type"] == "tool_result")).and_then(|b| b["tool_use_id"].as_str()) { if !id.is_empty() { self.jobs_step(id) } } }
            if !drop_end && fx.events.iter().any(|e| e["$"] == "TurnChanged" && (e["state"] == "completed" || e["state"] == "failed" || e["state"] == "interrupted")) { self.jobs_end().await }
            if fx.cut { self.live_drop().await }
            for d in &fx.deltas {
                self.ag.stats.deltas.fetch_add(1, Relaxed);
                if self.live.is_empty() { self.live_gen = now_ms() }
                if self.live.len() + d.len() <= LIVE_CAP { self.live.push_str(d) }
                if !self.hushed() { let _ = self.ag.hub.live_delta(&self.th, d).await; }
            }
            for mut e in fx.events {
                if drop_end && failure_row(&e) { continue } // the driver commits Interrupted and the switch itself
                if self.mcp_disconnected && !drop_end && e["$"] == "TurnChanged" && e["state"] == "completed" { e["state"] = json!("failed") }
                if e["$"] == "TurnChanged" && e["state"] != "running" { e["_end"] = json!(true) } // Ended.out runs for a turn an agent line ends (state's policy writes the end records and removes the marker)
                if e["$"] == "MessagePosted" && e["role"] == "assistant" && !e["msg"].as_str().unwrap_or("").ends_with(":before") {
                    // Steer.whole: after a reply posted ahead, only what streamed after the cut is posted
                    let mut e = e; let text = e["text"].as_str().unwrap_or("").to_string();
                    if !self.ahead.is_empty() && text.starts_with(&self.ahead) { let rest = self.live.clone(); if rest.trim().is_empty() { self.ahead.clear(); continue } e["text"] = json!(rest) }
                    self.ahead.clear(); events.push(e); continue;
                }
                if e["$"] == "TurnChanged" && e["state"] == "failed" && !self.last_user.is_empty() { events.push(e); events.push(set(format!("failed.{}", self.last_user), "1".into(), at)); clear = true; continue }
                if e["$"] == "TurnChanged" && e["state"] != "running" { clear = true }
                events.push(e);
            }
            events.extend(vevents);
            if fx.delta_end { self.live_end().await } // Claude.assistant's Broadcast: the end comes in line order with the deltas of the lines around it
            if cmds::moves(&v) { // Wait.line: the messages the CLI has not read yet
                self.mail_mark();
                let ids: Vec<&str> = self.cmds.unread().iter().filter_map(|u| self.sent.iter().find(|(x, _, _)| x == u).map(|(_, m, _)| m.as_str())).collect::<Vec<_>>().into_iter().map(|s| s).collect();
                let w = ids.join(" "); if w != self.wait { events.push(set(format!("wait.{}", self.th), w.clone(), at)); self.wait = w }
            }
        }
        if let Some(p) = crate::statehost::policies() {
            if let Some(why) = batch_watchdog_why {
                if why == "agent tool or stream output" || batch_task_prog.is_empty() {
                    events.extend(p.line_why(&self.th, at, why));
                } else {
                    let mut emitted = false;
                    for tp in &batch_task_prog {
                        let evs = p.line(&self.th, at, tp);
                        if !evs.is_empty() { events.extend(evs); emitted = true; break; }
                    }
                    if !emitted { events.extend(p.line_why(&self.th, at, why)); }
                }
            } else if !batch_task_prog.is_empty() {
                for tp in &batch_task_prog {
                    let evs = p.line(&self.th, at, tp);
                    if !evs.is_empty() { events.extend(evs); break; }
                }
            }
        }
        if dropped { clear = true; self.cx.running = false; if let Some(e) = self.partial(at) { events.push(e) } }
        if clear { self.live_close().await; }
        // the guess goes after the turn's end, which newer Claudes say after the result (cmds.rs)
        let guess = if !self.cx.running && !self.cmds.open("") { self.guess.take() } else { None };
        self.write_events(events, true).await;
        if let Some(text) = guess {
            let asked = crate::present::suggest::on(&self.ag.hub.setting(crate::present::suggest::ON).await.unwrap_or_default());
            let same = self.ag.world().await.threads.get(&self.th).is_some_and(|t| t.session == self.cx.session); // (not once the thread was given another session: another account)
            // under one lock with a restore's own word (snapguard.rs): this is written before the restore clears it, or not at all
            let restored = self.ag.restored.lock().unwrap();
            if asked && same && !restored.contains(&self.th) { self.ag.hub.commit_later(vec![set(crate::present::suggest::key(&self.th), text, at)]) }
        }
        if lost && self.session_lost().await { return }
        if let Some(a) = act { crate::settings::driver::spawn_act(self.ag.clone(), self.th.clone(), a) } // after the commit, from a task of its own
        if let Some(p) = &self.live_proc { for s in sends { let _ = p.input.try_send(s); } }
        if self.mcp_disconnected && !self.cx.running && !self.cmds.open("") {
            self.recycle_mcp_disconnected(at).await;
        }
        self.pacing = pace.then(|| Instant::now() + Duration::from_millis(self.ag.pace_ms.load(Relaxed)));
    }

    /// The once-a-second beat: held progress lands once its gap is over; a running turn whose ledger shows nothing at work ends (Stuck).
    async fn beat(&mut self) {
        let at = now_s(); let mut ev = vec![];
        if !self.prog.pend.is_empty() { let s = self.prog.beat(at); self.prog = bg::Prog { at: s.at, pend: s.pend }; if !s.flush.is_empty() { ev.extend(self.cx.progress(&s.flush, at)) } }
        if self.cx.running { // rows its CLI holds back: no line of the process, so `heard` and what decides on it stay as they are
            let rows = self.driver.as_mut().map(|d| d.beat(self.heard.elapsed())).unwrap_or_default();
            for v in rows { for e in self.cx.codex_line(&v, &self.prov.clone(), &self.model.clone(), at).events { if let Some(a) = e["act"].as_str() { self.jobs_step(a) } ev.push(e) } }
        }
        let mut timer_end = None;
        let after = std::env::var("BACKPLANE_STUCK_S").ok().and_then(|s| s.parse().ok()).unwrap_or(120u64);
        let code = self.cmds.stuck(self.cx.running, 0, self.heard.elapsed().as_secs(), self.cx.bg.len(), after);
        if code != 0 && self.asked.is_empty() && !self.ag.world().await.asks.values().any(|a| a.thread == self.th) {
            let code = if self.mcp_disconnected && code == 3 { 4 } else { code };
            self.cmds = self.cmds.cleared();
            ev.push(json!({"$":"ActivityLogged","thread":self.th,"act":hub_id("x", at, self.ag.seq()),"tone":"info","kind":"stuck","summary":"Its agent finished its last command but its turn never ended: ended now","at":at}));
            // Keep this synthetic end unmarked. An agent result's _end would also
            // advance the summary clock and produce alerts on a successful write.
            let rows = self.cx.end(code, "", at);
            timer_end = rows.iter().find(|e| e["$"] == "TurnChanged").cloned();
            ev.extend(rows);
            if code == 4 && !self.last_user.is_empty() { ev.push(set(format!("failed.{}", self.last_user), "1".into(), at)) }
            self.live_close().await;
        }
        if !self.write_events(ev, true).await && timer_end.is_some() && turn_end(&self.output_owed.rows).is_none() {
            self.output_owed.rows.extend(timer_end);
            self.drain = Some(self.ag.draining.clone());
        }
        if self.mcp_disconnected && !self.cx.running && !self.cmds.open("") {
            self.recycle_mcp_disconnected(at).await;
        }
        self.start_look().await;
    }

    /// A program that has said nothing since it started and does no work (agents/hungstart.rs) is ended. The first time the same message starts it again, the same way; the second
    /// time the turn fails and says so.
    async fn start_look(&mut self) {
        let limit = Duration::from_millis(self.ag.hung_start_ms.load(Relaxed));
        let (Some(pid), Some(s)) = (self.live_proc.as_ref().map(|p| p.pid), self.start.as_mut()) else { return };
        if !self.cx.running || !s.hung(Instant::now(), limit, || hungstart::look(pid)) { return }
        let (n, second, steering) = (s.minutes(), s.second, s.steering); let Some((_, _, text)) = self.spawn_in.clone() else { return };
        let (t, cwd) = { let w = self.ag.world().await; (w.threads.get(&self.th).cloned(), w.cwd(&self.th)) };
        let Some(t) = t.filter(|t| !t.archived && !t.deleted) else { return }; if self.ag.stopped.load(Relaxed) { return }
        let store = if self.ag.cli.test_mode() || crate::copy::on() { None } else { hungstart::store_says().await };
        if let Some(rx) = self.lines.as_mut() { if let Ok(Some(b)) = tokio::time::timeout(Duration::ZERO, next_batch(rx)).await { return self.codex_batch(b).await } } // it spoke just now
        let cli = if self.prov == "codex" { "Codex" } else { &self.prov }; let now = now_s(); let act = hub_id("hs", now, self.ag.seq());
        let say = if second { hungstart::over_say(cli, n, store) } else { hungstart::again_say(cli, n, store) };
        self.ag.stats.procs_exited.fetch_add(1, Relaxed); self.queue_stop(); self.wait_pending_stop().await;
        self.driver = None; self.asked.clear(); self.cmds = cmds::Cmds::new(); self.wait.clear();
        if second { self.spawn_in = None; return self.fail_k(say, "hung-start", &act, true, None).await }
        self.commit(vec![json!({"$":"ActivityLogged","thread":self.th,"act":act,"tone":"info","kind":"hung-start","summary":say,"at":now})]).await;
        let was = (std::mem::replace(&mut self.steering, steering), std::mem::replace(&mut self.relaunch, true));
        self.codex_rerun(&t, &cwd, &text).await;
        (self.steering, self.relaunch) = was;
    }

    /// A turn that could not start because its account's sign-in is dead (accounts_io `EXPIRED`): read as the failed login it is, so it fails over, or waits for the sign-in,
    /// as a turn that met it mid-way does. False: not that, and the start fails as any other.
    async fn login_refused(&mut self, e: &str) -> bool {
        if !e.contains(crate::settings::accounts_io::EXPIRED) { return false }
        let v = crate::settings::driver::on_exit(&self.ag.hub, self.ag.accounts.get(), &self.th, e, &mut self.limit_seen).await;
        if !v.drop_turn_end {
            if !v.events.is_empty() { self.commit(v.events).await; }
            return false
        }
        self.cx.running = false; self.live_close().await; self.commit(v.events).await; self.jobs_end().await;
        if let Some(a) = v.act { crate::settings::driver::spawn_act(self.ag.clone(), self.th.clone(), a) }
        true
    }
    /// The process is gone: what it still wrote is handled first, then Hub.agent_gone: a running turn fails.
    async fn gone(&mut self, e: Exit) {
        let n0 = self.spawn_n;
        if let Some(mut rx) = self.lines.take() { while let Ok(Some(b)) = tokio::time::timeout(Duration::from_millis(200), next_batch(&mut rx)).await { self.batch(b).await } }
        if self.spawn_n != n0 { return } // what it wrote was its lost session: another process runs the message now (session_lost)
        self.ag.hub.compacting(&self.th, false); // also when the turn goes on with another process
        let gone_pid = self.live_proc.as_ref().map_or(0, |l| l.pid);
        self.interrupt_deadline = None;
        self.mode_asked.clear(); // a turn that goes on after this has a process of its own, started with the mode as it is set now
        self.mcp_disconnected = false;
        self.recent_tools.clear();
        self.sched.clear(); self.start = None;
        self.live_proc = None; self.ag.stats.procs_exited.fetch_add(1, Relaxed); let mut held = self.tools.holding(); self.tools.clear(); // no turn's end to come: what waited starts the next one below
        // The hub is stopping and ended this agent itself: nothing failed. The log keeps the turn as running and the background work as there, so the next start marks both cut and carries them on.
        if self.ag.stopped.load(Relaxed) { return }
        if self.cx.running && codex_active_writer_conflict(&e.stderr) && self.can_retry_writer_lock() && self.retry_writer_lock().await { return } // transient active-writer lock race on stderr (#2382)
        if self.cx.running && session_gone(&e.stderr) && self.can_retry_lost() && self.session_lost().await { return } // it said so on stderr only
        let mut exit_failure = None;
        if self.cx.running { // it ended on a limit or a failed login: what the turn's end would have done
            let v = crate::settings::driver::on_exit(&self.ag.hub, self.ag.accounts.get(), &self.th, &e.stderr, &mut self.limit_seen).await;
            if v.drop_turn_end {
                held = false; // the turn is tried again, and takes it along
                let mut ev = v.events; if let Some(p) = self.partial(now_s()) { ev.push(p) }
                self.cx.running = false; self.live_close().await; self.commit(ev).await;
                if let Some(a) = v.act { crate::settings::driver::spawn_act(self.ag.clone(), self.th.clone(), a) }
            } else if !v.events.is_empty() {
                exit_failure = v.failure;
                self.commit(v.events).await; // login hold; the ordinary exit below still ends the turn
            }
        }
        if self.cx.running && (e.signal == Some(9) || e.code == Some(137)) { // halt.rs: killed, most often for memory: what, how big, which limit, and a card to resume
            let room = self.ag.room(); // before the wait below: the pressure falls once something is killed
            let pid = gone_pid;
            let mut kill = None; if crate::memscope::on() && pid > 0 { for _ in 0..20 { kill = crate::memscope::kill_of(pid); if kill.is_some() { break } tokio::time::sleep(Duration::from_millis(100)).await } }
            let prov = { let w = self.ag.world().await; w.threads.get(&self.th).map(|t| t.provider.clone()).unwrap_or_default() }; let prov = if prov.is_empty() { "claude".to_string() } else { prov };
            let raise = kill.as_ref().filter(|k| k.why == crate::memscope::Why::Cap).and_then(|_| { let t = crate::memscope::total_ram().unwrap_or(0); let to = crate::memscope::raised(&crate::memscope::scope_max(), &crate::memscope::slice_max(), t)?; let b = crate::memscope::cap_bytes(&to, t)?; Some((to, b)) });
            let tail = rules::err_scrub(e.stderr.trim()); let detail = format!("{} (signal 9){}", if kill.is_some() { "killed by the kernel's out-of-memory killer" } else { "killed" }, if tail.is_empty() { String::new() } else { format!("\n\n{}", tail.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect::<String>()) });
            let now = now_s(); let act = hub_id("oom", now, self.ag.seq());
            let mut card = halt::memory_card(&prov, kill.as_ref(), raise, &detail); let mut say = halt::memory_say(&prov, kill.as_ref()); let mut wait = None;
            if kill.is_none() && e.signal == Some(9) && room.is_some_and(|(full, _)| full >= halt_wait::PRESSED) { // systemd-oomd: the shared memory was full, and the kernel has no kill to tell of
                card["why"] = json!("full");
                if !bg::lost_new(&self.cx.bg) { wait = halt_wait::begin(&*self.ag.world().await, &self.th, &act, now) } // lost background work starts the thread again below, as ever
                say = halt::full_say(&prov, wait.is_some());
            }
            let mut ev = vec![set(halt::key(&self.th, &act), card.to_string(), now)]; if let Some((v, _)) = &wait { ev.push(set(halt::wait_key(&self.th), v.clone(), now)) }
            self.commit(ev).await;
            self.fail_k(say, "halt", &act, true, None).await;
            if let Some((_, until)) = wait { self.ag.halt_wait.add(&self.th, until) } // only now: the turn is failed
        }
        if self.cx.running {
            let code = e.code.or(e.signal.map(|s| 128 + s)).unwrap_or(1);
            let why = match self.driver.as_ref().and_then(|d| d.exit_why(code)) {
                Some(w) => rules::exit_say(&w, code, &e.stderr),
                None => rules::exit_why_stderr(code, &e.stderr),
            };
            let why = rules::sign_in_lock_say(why); // #1109: a stale refresh lock says so
            let why = if self.prov == "codex" { codex::enrich_error(why, &self.runtime, cfg!(windows)) } else { why };
            self.fail_k(why, "exit", &hub_id("x", now_s(), self.ag.seq()), true, exit_failure).await;
        }
        self.driver = None;
        self.writer_lock_tries = 0;
        self.unread_ride().await;
        self.cmds = cmds::Cmds::new(); self.wait.clear(); self.mail_mark();
        let live = { let w = self.ag.world().await; w.threads.get(&self.th).map_or(false, |t| !t.archived && !t.deleted) };
        if live { self.lost("exit").await }
        if self.next_ride || held { self.next_ride = false; self.codex_next().await; return }
        let cleared = self.cx.bg_clear(now_s()); self.commit(cleared).await; // lostwork_exit_clears: the process is gone, and with it every row it filed
    }

    /// Whether a failed Codex resume can retry after a transient thread-store active-writer conflict (#2382).
    fn can_retry_writer_lock(&self) -> bool {
        self.codex
            && self.prov == "codex"
            && self.cx.running
            && !self.resumed.is_empty()
            && self.spawn_in.is_some()
            && self.writer_lock_tries < WRITER_LOCK_RETRIES
    }
    /// Schedules a bounded retry of the same Codex resume after a short backoff when the CLI reported
    /// `"already has an active writer"` (#2382). Keeps the turn running with no error row while retrying.
    async fn retry_writer_lock(&mut self) -> bool {
        let Some((_, _, agent_text)) = self.spawn_in.clone() else { return false };
        if !self.can_retry_writer_lock() { return false }
        let t_live = { let w = self.ag.world().await; w.threads.get(&self.th).is_some_and(|t| !t.archived && !t.deleted) };
        if !t_live || self.ag.stopped.load(Relaxed) || !self.ag.hub.cfg.home.exists() {
            self.writer_lock_tries = 0;
            return false;
        }
        if self.live_proc.is_some() { self.ag.stats.procs_exited.fetch_add(1, Relaxed); }
        self.queue_stop(); self.wait_pending_stop().await;
        self.driver = None; self.asked.clear(); self.cmds = cmds::Cmds::new(); self.wait.clear();
        self.resumed.clear(); self.spawn_in = None;
        let wait = writer_lock_backoff(self.writer_lock_tries);
        self.writer_lock_tries += 1;
        self.spawn_n += 1;
        let expected = self.spawn_n;
        let (tx, cmd) = (self.ag.actor(&self.th), Cmd::WriterLockRetry { spawn_n: expected, text: agent_text });
        tokio::spawn(async move { tokio::time::sleep(wait).await; let _ = tx.send(cmd).await; });
        true
    }

    /// A start that asked to resume a session may be refused because the CLI no longer has it; only then, and only for the message that started the process.
    fn can_retry_lost(&self) -> bool { self.cx.running && !self.resumed.is_empty() && self.spawn_in.is_some() }
    /// The CLI says the resumed session/conversation is gone: the thread's id is cleared and the same message runs in a fresh session with the recent conversation
    /// handed over, said once as an info row. One retry at most: the new process resumes nothing (`resumed` is empty), so a second refusal is an ordinary failed turn.
    async fn session_lost(&mut self) -> bool {
        let Some((msg, text, agent_text)) = self.spawn_in.clone() else { return false };
        if !self.can_retry_lost() { return false }
        let (t, cwd) = { let w = self.ag.world().await; match w.threads.get(&self.th) { Some(t) => (t.clone(), w.cwd(&self.th)), None => return false } };
        if t.archived || t.deleted { return false }
        let (now, th) = (now_s(), self.th.clone());
        if self.live_proc.is_some() { self.ag.stats.procs_exited.fetch_add(1, Relaxed); }
        self.stop().await; self.lines = None; self.exit = None; self.driver = None; self.asked.clear(); self.cmds = cmds::Cmds::new(); self.wait.clear(); self.resumed.clear(); self.spawn_in = None; self.writer_lock_tries = 0; self.cx.session.clear();
        self.live_close().await;
        let ctx = crate::commands::lost_session_context(&self.ag.hub, &th, &text).await;
        self.commit(vec![json!({"$":"SessionSet","id":th,"session":"","at":now}), set(crate::present::suggest::key(&th), String::new(), now),
            json!({"$":"ActivityLogged","thread":th,"act":hub_id("ls", now, self.ag.seq()),"tone":"info","kind":"session","summary":"The agent's earlier session is gone, so this message runs in a new session with the recent conversation handed over.","at":now})]).await;
        let mut t = t; t.session.clear();
        let agent_text = if ctx.is_empty() { agent_text } else { format!("{ctx}\n\n{agent_text}") };
        if self.codex { self.codex_rerun(&t, &cwd, &agent_text).await } else { self.claude_send(&t, &cwd, &msg, &text, &agent_text, now).await }
        true
    }

    /// Whether the process holds a message it has not read: a hub tool that only waits then answers at once (`mail_waits`).
    fn mail_mark(&self) {
        let on = !self.cmds.unread().is_empty() || self.tools.holding(); let mut m = self.ag.mail.lock().unwrap();
        if on { m.insert(self.th.clone()); } else { m.remove(&self.th); }
    }
    /// The process is dropped: nothing waits in it. The thread's next turn may be another provider's, which marks nothing until its process ends.
    fn mail_none(&self) { self.ag.mail.lock().unwrap().remove(&self.th); }
    /// The process ended with automatic messages it had not read: they go with the thread's next turn.
    async fn unread_ride(&mut self) {
        let mut held = std::mem::take(&mut self.arrive.held); held.retain(|(u, _, _)| self.cmds.state(u) <= 1); if held.is_empty() || self.codex || self.ag.world().await.threads.get(&self.th).is_none_or(|t| t.deleted) { return }
        if let Some(ev) = Actor::ride_keep(&self.ag, &self.th, &held, now_s()).await { self.commit(vec![ev]).await; }
    }
    /// The ride with these unread messages in it. Quiet: they start no turn by themselves, and hold back no report of how this one ended (tasks.rs `finish_plan`).
    /// Returns `None` when the resulting ride is identical to the current setting (avoiding redundant fsync commits).
    async fn ride_keep(ag: &Agents, th: &str, held: &[(String, String, String)], now: u64) -> Option<Value> {
        let k = format!("ride.{th}");
        let orig = { let w = ag.world().await; w.setting(&k).to_string() };
        let ride = codex::ride_stop_rooms(&orig).unwrap_or_else(|| orig.clone());
        let next = held.iter().fold(ride, |r, (_, id, text)| codex::ride_add_k(&r, id, text, true));
        (next != orig).then(|| set(k, next, now))
    }

    /// Bg.lost: the process that owned the thread's background work is gone; the agent is told once (a message), or with restart.continue off the timeline is.
    async fn lost(&mut self, why: &str) {
        let rows = self.cx.bg.clone(); if !bg::lost_new(&rows) { return }
        let (now, th) = (now_s(), self.th.clone()); let text = bg::lost_text(&rows, why);
        let carry = { let w = self.ag.world().await; w.setting("restart.continue") != "off" };
        if carry {
            let cleared = self.cx.bg_clear(now); self.commit(cleared).await;
            let id = format!("t:backplane:{}", hub_id("l", now, self.ag.seq()));
            let ag = self.ag.clone(); tokio::spawn(async move { let _ = ag.inbound("system", &th, &id, &text, ("backplane".into(), "system".into(), String::new()), vec![]).await; });
        } else {
            let unknown = bg::unknown(&rows); let mut ev = vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("l", now, self.ag.seq()),"tone":"info","kind":"lost","summary":text,"at":now})];
            ev.extend(self.cx.bg_replace(unknown, now)); self.commit(ev).await;
        }
    }
}

#[cfg(test)]
mod remake_tests {
    #[tokio::test] async fn a_thread_of_a_project_whose_folder_is_gone_starts_nothing() {
        let d = crate::plat::tmp::dir("remake-gone");
        let root = d.join("moved-away"); let r = root.to_str().unwrap();
        for cwd in [r.to_string(), format!("{r}/.backplane/worktrees/backplane-ab12cd34")] {
            let e = super::remake_folder(&cwd, r).await.unwrap_err();
            assert_eq!(e, format!("The project folder is gone: {r}. Put it back or choose its new location on the computer."));
            assert!(!root.exists(), "nothing made the folder again");
        }
        assert_eq!(super::start_failed("claude", &super::folder_gone(r, r).unwrap()).1, "git");
        // a folder elsewhere (a bot's, a chat's) is not the project's: made again as before
        let other = d.join("bots/b1"); super::remake_folder(other.to_str().unwrap(), r).await.unwrap(); assert!(other.is_dir() && !root.exists());
    }
    #[tokio::test] async fn a_folder_made_again_beside_a_half_made_worktree_is_a_worktree() {
        let d = crate::plat::tmp::dir("remake-half"); let r = d.to_str().unwrap();
        let g = |a: &[&str]| { let o = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(a).current_dir(r).output().unwrap(); assert!(o.status.success(), "{a:?}"); };
        g(&["init", "-q"]); std::fs::write(d.join("a.txt"), "x").unwrap(); g(&["add", "."]); g(&["commit", "-qm", "i"]);
        let e = d.join(".git/worktrees/other"); std::fs::create_dir_all(&e).unwrap(); for (f, t) in [("locked", "x"), ("gitdir", "/nowhere/.git\n"), ("commondir", "")] { std::fs::write(e.join(f), t).unwrap() }
        let done = tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_millis(150)).await; std::fs::remove_dir_all(e).unwrap() });
        let w = d.join(".backplane/worktrees/w"); super::remake_folder(w.to_str().unwrap(), r).await.unwrap(); done.await.unwrap();
        assert!(w.join(".git").is_file() && w.join("a.txt").is_file());
    }
    #[test] fn codex_active_writer_conflict_matches_and_backoff_is_bounded() {
        assert!(super::codex_active_writer_conflict(
            "ERROR codex_core::session::session: failed to initialize thread persistence: thread-store conflict: thread 0194b72e-1111-7000-8000-000000000001 already has an active writer"
        ));
        assert!(super::codex_active_writer_conflict("Thread S1 ALREADY HAS AN ACTIVE WRITER"));
        assert!(!super::codex_active_writer_conflict("no rollout found for thread S1"));
        assert!(!super::codex_active_writer_conflict(""));
        assert!(super::WRITER_LOCK_RETRIES > 0 && super::WRITER_LOCK_RETRIES <= 5);
        for i in 0..=5 {
            let d = super::writer_lock_backoff(i);
            assert!(!d.is_zero() && d <= std::time::Duration::from_secs(1), "attempt {i}: {d:?}");
        }
    }
    #[test] fn claude_mcp_disconnect_detection_covers_init_delta_and_tool_errors() {
        use serde_json::json;
        assert!(super::claude_mcp_connected(&json!({"type":"system","subtype":"init","mcp_servers":[{"name":"backplane","status":"connected"}]})));
        assert!(super::claude_mcp_disconnected(&json!({"type":"system","subtype":"init","mcp_servers":[{"name":"backplane","status":"connected"}]})).is_none());
        assert!(super::claude_mcp_disconnected(&json!({"type":"system","subtype":"init","mcp_servers":[{"name":"backplane","status":"pending"}]})).is_none());
        assert!(super::claude_mcp_disconnected(&json!({"type":"system","subtype":"init","mcp_servers":[{"name":"pcbparts","status":"failed"}]})).is_none());
        assert!(super::claude_mcp_disconnected(&json!({"type":"system","subtype":"init","mcp_servers":[{"name":"backplane","status":"failed","error":"ECONNRESET"}]})).is_some());
        assert!(super::claude_mcp_disconnected(&json!({"type":"system","subtype":"deferred_tools_delta","failedMcpServers":["backplane"]})).is_some());
        assert!(super::claude_mcp_disconnected(&json!({"type":"system","subtype":"deferred_tools_delta","delta":{"failedMcpServers":[{"name":"backplane","error":"ECONNRESET"}]}})).is_some());
        assert!(super::claude_mcp_disconnected(&json!({"type":"system","subtype":"deferred_tools_delta","failed_mcp_servers":{"backplane":"ECONNRESET"}})).is_some());
        assert!(super::claude_mcp_disconnected(&json!({"type":"system","subtype":"deferred_tools_delta","failedMcpServers":[{"serverName":"backplane","reason":"ECONNRESET"}]})).is_some());
        assert!(super::claude_mcp_disconnected(&json!({"type":"system","subtype":"deferred_tools_delta","failedMcpServers":["pcbparts"]})).is_none());
        assert!(super::claude_mcp_disconnected(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu1","is_error":true,"content":"Its MCP server 'backplane' has disconnected."}]}})).is_some());
        assert!(super::claude_mcp_disconnected_with(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu_bash","is_error":true,"content":"Its MCP server 'backplane' has disconnected."}]}}), |id| id == "tu_bash").is_none());
        assert!(super::claude_mcp_disconnected(&json!({"type":"user","message":{"content":[{"type":"tool_result","is_error":false,"content":"Its MCP server 'backplane' has disconnected."}]}})).is_none());
        let big = format!("{} Its MCP server 'backplane' has disconnected.", "x".repeat(600));
        assert!(super::claude_mcp_disconnected(&json!({"type":"user","message":{"content":[{"type":"tool_result","is_error":true,"content":big}]}})).is_none());
    }
    #[test] fn a_full_agent_slice_shortens_the_idle_timeout_and_never_lengthens_it() {
        use super::{idle_reap_timeout_ms, idle_under};
        let s = std::time::Duration::from_secs;
        for (load, want) in [(None, 900), (Some(0), 900), (Some(49), 900), (Some(50), 180), (Some(64), 180), (Some(65), 60), (Some(100), 60)] {
            assert_eq!(idle_under(s(900), load), s(want), "at {load:?}");
            assert_eq!(idle_under(s(30), load), s(30), "a shorter one is kept at {load:?}");
        }
        assert_eq!(idle_reap_timeout_ms("t1", 0, 0).map(|d| idle_under(d, Some(99))), None, "off stays off");
    }
    #[test] fn only_unposted_words_survive_failure_or_handoff() {
        use super::failed_reply;
        let failed = Some("failed");
        assert_eq!(failed_reply("Café", 0, failed, false), Some("Café"));
        assert_eq!(failed_reply("Café", 0, failed, true), Some("Café"));
        assert_eq!(failed_reply("Cafémore", "Café".len(), None, true), Some("more"));
        assert_eq!(failed_reply("Café", "Café".len(), None, true), None);
        assert_eq!(failed_reply("Café", "Café".len(), failed, false), None);
        assert_eq!(failed_reply("Cafémore", "Café".len(), failed, false), Some("more"));
        assert_eq!(failed_reply("done", 0, Some("completed"), false), None);
    }
    #[tokio::test] async fn actor_can_reap_idle_blocks_on_every_active_or_waiting_state() {
        use std::{sync::Arc, time::{Duration, Instant}};
        use serde_json::json;
        let home = crate::plat::tmp::dir("idle-guard");
        std::fs::write(home.join("events.jsonl"), "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":\"/tmp\",\"at\":1}\n").unwrap();
        let hub = crate::hub::Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let ag = super::Agents::start_with(hub, super::proc::Cli::standin(&home)).await.unwrap();
        let mut a = super::Actor::new(ag.clone(), "t1".into());
        assert!(!a.can_reap_idle(), "normal actor with no live_proc does not arm idle timer");
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        a.live_proc = Some(super::Live { input: tx, pid: 999_999, key: String::new(), freedom: None, asks: true, tightened: false, speed: "", person: false, _busy: None });
        assert!(a.can_reap_idle(), "idle normal actor with live_proc is reapable");
        // Running turn blocks reap
        a.cx.running = true; assert!(!a.can_reap_idle()); a.cx.running = false;
        // Open / wake command blocks reap
        a.cmds = super::cmds::Cmds::new().accept("u1"); assert!(!a.can_reap_idle()); a.cmds = super::cmds::Cmds::new();
        a.cmds.wake = true; assert!(!a.can_reap_idle()); a.cmds.wake = false;
        // Running background task or completed-but-unnotified task blocks reap
        a.cx.bg = super::bg::start(&[], "b1", "watch", "", "watch", "shell");
        assert!(!a.can_reap_idle(), "running bg task blocks reap");
        a.cx.bg = super::bg::end(&a.cx.bg, "b1", "completed");
        assert!(!a.can_reap_idle(), "ended-but-unnotified bg task blocks reap");
        a.cx.bg = super::bg::unknown(&a.cx.bg);
        assert!(a.can_reap_idle(), "unknown bg residue from old restart does not block reap");
        a.cx.bg.clear();
        // Parked MCP ask blocks reap
        let (ptx, _prx) = tokio::sync::oneshot::channel();
        ag.parked.lock().unwrap().insert("q1".into(), super::mcp::Parked { thread: "t1".into(), tx: ptx });
        assert!(!a.can_reap_idle(), "parked MCP ask blocks reap");
        ag.parked.lock().unwrap().clear();
        // In-process Claude ScheduleWakeup / CronCreate blocks reap
        a.sched.see(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"w1","name":"ScheduleWakeup","input":{"delaySeconds":1800}}]}}));
        a.sched.see(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"w1","content":"ok"}]}}));
        assert!(!a.can_reap_idle(), "in-process ScheduleWakeup blocks reap");
        a.sched.clear();
        // Driver ask, Stop grace deadline, pacing, pending progress, live stream, next_ride, acct_tries all block reap
        a.asked.insert("a1".into(), json!({})); assert!(!a.can_reap_idle()); a.asked.clear();
        a.interrupt_deadline = Some((1, Instant::now() + Duration::from_secs(5))); assert!(!a.can_reap_idle()); a.interrupt_deadline = None;
        a.pacing = Some(Instant::now() + Duration::from_millis(50)); assert!(!a.can_reap_idle()); a.pacing = None;
        a.prog.pend.push(json!({"task_id": "b1"})); assert!(!a.can_reap_idle()); a.prog.pend.clear();
        a.live.push_str("hi"); assert!(!a.can_reap_idle()); a.live.clear();
        a.next_ride = true; assert!(!a.can_reap_idle()); a.next_ride = false;
        a.acct_tries = 1; assert!(!a.can_reap_idle()); a.acct_tries = 0;
        a.writer_lock_tries = 1; assert!(!a.can_reap_idle()); a.writer_lock_tries = 0;
        assert!(a.can_reap_idle(), "all guards clear again");
        // Ephemeral actor arms idle timer even with live_proc == None so it can retire from Agents.actors
        let eph = super::Actor::new(ag.clone(), "mailcoord-b1-1".into());
        assert!(eph.can_reap_idle(), "ephemeral idle actor without live_proc still arms retirement");
        a.live_proc = None;
        ag.shutdown();
    }

    #[tokio::test]
    async fn jobs_end_skips_hist_end_when_turn_failed_before_jobs_start() {
        use std::sync::Arc;
        use serde_json::json;
        let home = crate::plat::tmp::dir("hist-end-gate");
        std::fs::write(home.join("events.jsonl"), "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":\"/tmp\",\"at\":1}\n").unwrap();
        let hub = crate::hub::Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let ag = super::Agents::start_with(hub, super::proc::Cli::standin(&home)).await.unwrap();
        let mut a = super::Actor::new(ag.clone(), "t1".into());
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        a.hist_tx = Some(tx);
        a.cwd = "/tmp".into();

        // Pre-turn failure (e.g. snapshot timeout in guard_turn_start): jobs_start never ran, so jobs_end must not emit HistJob::End.
        a.jobs_end().await;
        assert!(rx.try_recv().is_err(), "unmatched jobs_end must not queue HistJob::End");

        // Normal turn: jobs_start arms history tracking, and jobs_end emits HistJob::End once.
        a.jobs_start("/tmp", "u1");
        a.jobs_end().await;
        assert!(matches!(rx.try_recv(), Ok((_, super::HistJob::Start(..)))), "expected HistJob::Start");
        assert!(matches!(rx.try_recv(), Ok((_, super::HistJob::End(..)))), "expected HistJob::End");

        // A second jobs_end without another jobs_start must not emit another HistJob::End.
        a.jobs_end().await;
        assert!(rx.try_recv().is_err(), "second jobs_end without jobs_start must not queue HistJob::End");

        ag.shutdown();
    }
}
fn turn_timing_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("BP_TURN_TIMING").is_some_and(|v| !v.is_empty() && v != "0"))
}

#[cfg(test)] #[path = "tests/turn_start_bench.rs"] mod turn_start_bench;
