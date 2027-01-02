//! The term lane: ptys and the terminals clients show (`term.open/input/resize/snap/restart`), terminals in the chat (`terminal_*` tools,
//! emb.rs), the VT emulator (vt.rs). One actor owns every shell and screen: what a program prints
//! goes to every client as `{"t":"term","thread":<key>,"pid":N,"b":[bytes]}` (or `"s"`, frame.rs), input comes in as `term.input`.
//! Bounded: at most MAX_SHELLS ptys in all (MAX_PER_THREAD chat terminals a thread), output reads in 64 KB chunks through a 64-chunk
//! queue (the program waits when we are slow), at most KEEP_FINISHED finished screens in memory (the rest are read back from <home>/terms),
//! output frames go out with `Hub::push_term` (a client whose outbox is over half full is skipped, never dropped; it gets one snapshot when it has
//! room again, `catch_up`), input past 256 queued writes is dropped, one input request at most MAX_INPUT bytes,
//! screens are the emulator's bounded grid and 2048-row scrollback.
pub mod browser;
pub mod driver;
pub mod emb;
pub mod frame;
pub mod shots;
#[cfg(unix)] pub mod pty;
#[cfg(windows)] #[path = "pty_windows.rs"] pub mod pty;
pub mod task;
pub mod tasks_fold;
pub mod teach;
pub mod stream;
pub mod tools;
#[allow(dead_code)] // shared with native/gpui via #[path]
pub mod vt;

use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, OnceLock}};
use tokio::sync::Mutex;
use frame::Frame;
use vt::Vt;

pub const MAX_SHELLS: usize = 64;
/// How long the terminal of a window on another machine is kept once the line to that machine is lost: 10 minutes, for a restart of the hub there,
/// another Wi-Fi or a short way without one, and not so long that forgotten programs fill the places. Counted in turns of the loop of `start`
/// (`TURN` each), so the time this computer sleeps does not count: after it, a terminal has what was left.
pub const KEPT: u32 = 10 * 60 * 2;
const TURN: std::time::Duration = std::time::Duration::from_millis(500);
pub const MAX_PER_THREAD: usize = 16;
pub const MAX_INPUT: usize = 262144;
/// Finished chat terminals whose screens stay in memory (each up to 2048 rows of scrollback); older ones are on disk.
pub const KEEP_FINISHED: usize = 32;
const MAX_SKIPPED: usize = 4096;
/// Bytes a microsecond: how fast output goes on, over all terminals, while a client that keeps up has no room (`Terms::pace`).
const PACE: u64 = 4;
/// Bytes a microsecond that one terminal shows at most (`Terms::rate`): a window parses output on the thread that draws it, so a flood must leave that thread
/// time. A client that reads numbers takes far longer over each byte.
const RATE: u64 = 8;
const RATE_NUMBERS: u64 = 3;
/// What a chunk of output counts against a client's outbox, whatever form it goes in: how far a slow client falls behind is a matter of output.
fn budget(n: usize) -> usize { n * 4 + 96 }
/// Et.all: a frame for every client.
pub const ALL: u64 = u64::MAX;

/// How long a terminal keeps one size before its older lines go out again (`Terms::whole`). Two windows that each take their own size back would get them
/// each time on a slow line: the time doubles with each going out, up to REST_MOST, until the size was left alone for CALM.
const REST: std::time::Duration = std::time::Duration::from_millis(150);
const REST_MOST: std::time::Duration = std::time::Duration::from_millis(2000);
const CALM: std::time::Duration = std::time::Duration::from_millis(3000);

struct Shell { pid: i32, pty: Arc<pty::Pty> }
/// A shell's folder answers, or the words that it does not (files/reach.rs): a start in one that does not would hold a hub worker.
async fn there(cwd: &str) -> Result<(), String> { if cwd.is_empty() { return Ok(()) } crate::files::reach::ask(cwd).await.map(|_| ()).map_err(|s| s.to_string()) }
/// One terminal's screen and its stream: `gen` names this run of it (a new process or a screen read back from disk is a new one), `off` is how many
/// bytes it printed in this run, `ring` the newest of them (at most RING), so a client that held up to an offset takes only what came after (stream.rs).
struct Screen { title: String, vt: Vt, seen: bool, state: String, pid: i32, gen: u64, off: u64, ring: std::collections::VecDeque<u8>, dirty: bool, cwd: String, at: u64,
    /// when it printed last
    said: u64,
    /// The clients have the screen without the lines above it: how often its size changed, when it did last, and how long it must rest before they go out.
    owes: bool, sized: u64, sized_at: Option<std::time::Instant>, rest: std::time::Duration }
impl Screen {
    fn new(title: &str, vt: Vt, seen: bool, state: &str, pid: i32, cwd: &str) -> Screen {
        Screen { title: title.into(), vt, seen, state: state.into(), pid, gen: stream::gen(), off: 0, ring: Default::default(), dirty: false, cwd: cwd.into(), at: now_s(), said: 0, owes: false, sized: 0, sized_at: None, rest: REST }
    }
    fn took(&mut self, bs: &[u8]) { self.said = now_s(); self.off += bs.len() as u64; stream::keep(&mut self.ring, bs); self.dirty = true; }
}
#[derive(Default)]
struct Inner { machine_owners: HashMap<String, u64>,
    rail: OnceLock<tokio::sync::watch::Sender<(String, String)>>,
    /// machine terminals whose window went with its line: the link, and the turns since. They run on, and their output goes to nobody.
    lost: HashMap<String, (String, u32)>,
    shells: HashMap<String, Shell>, screens: HashMap<String, Screen>, finished: std::collections::VecDeque<String>,
    /// (client, key) whose output frames were skipped: the client's copy of that screen is stale until a snapshot goes out. Bounded by clients x terminals.
    skipped: std::collections::HashSet<(u64, String)> }

pub struct Terms { hub: Arc<Hub>, inner: Mutex<Inner>, home: PathBuf, shell: String,
    /// held by the one terminal whose large chunk is on its way to its clients (`pace`)
    pacing: Mutex<()>,
    /// `pacing_on`, read once at the start
    paced: bool }
/// BACKPLANE_TERM_PACING=0: each read of a program's output goes to the clients at once, as before pacing came. Nothing is joined, held to a rate or waited
/// for; a client that has no room is skipped and gets a snapshot when it has. Anything else, or nothing: paced.
fn pacing_on(v: Option<&str>) -> bool { v != Some("0") }

static TERMS: OnceLock<std::sync::Mutex<HashMap<PathBuf, Arc<Terms>>>> = OnceLock::new();
/// The terminals of the hub with this home (one hub per home).
pub fn get(hub: &Hub) -> Option<Arc<Terms>> { TERMS.get()?.lock().unwrap().get(&hub.cfg.home).cloned() }

/// The hub's info `rail.term` (present/rail.rs, every client's rail): a JSON object of thread to "run" (a chat terminal of it runs a
/// command) or "idle" (only its panel's shell is alive); a thread with no terminal is left out.
fn rail_text(g: &Inner) -> String {
    let mut m = std::collections::BTreeMap::new();
    for k in g.shells.keys() {
        if quiet(k) || machine_id(k).is_some() || k.starts_with("s:") { continue }
        let (thread, run) = (thread_of(k), emb::is_key(k));
        if thread.is_empty() { continue }
        let e = m.entry(thread.to_string()).or_insert("idle"); if run { *e = "run" }
    }
    if m.is_empty() { String::new() } else { json!(m).to_string() }
}
/// Publish both snapshots through one task. Two shells can exit together, and
/// independent tasks could leave the older count visible after the last exit.
/// The sender runs under the terminal lock. The presenter never holds it.
fn rail_say(hub: &Arc<Hub>, g: &Inner) {
    let tx = g.rail.get_or_init(|| {
        let (tx, mut rx) = tokio::sync::watch::channel((String::new(), String::new()));
        let hub = hub.clone();
        tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                let (text, open) = rx.borrow_and_update().clone();
                hub.set_info("rail.term", &text).await;
                hub.set_info("term.open", &open).await;
            }
        });
        tx
    });
    tx.send_replace((rail_text(g), open_text(g)));
}
/// The terminals that belong to a thread and run now: its panel's shell and its chat terminals.
fn of_threads(g: &Inner) -> impl Iterator<Item = (&str, &String)> { g.shells.keys().filter(|k| !quiet(k) && machine_id(k).is_none()).map(|k| (thread_of(k), k)).filter(|(t, _)| !t.is_empty()) }
/// The hub's info `term.open`: a JSON object of thread to how many it has, for what Delete says before it closes them.
fn open_text(g: &Inner) -> String {
    let mut m = std::collections::BTreeMap::new(); for (t, _) in of_threads(g) { *m.entry(t).or_insert(0u64) += 1 }
    if m.is_empty() { String::new() } else { json!(m).to_string() }
}
/// How many terminals `thread` has open, as the hub's info says.
pub fn open_in(hub_info: &Value, thread: &str) -> u64 { hub_info["term.open"].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()).and_then(|m| m[thread].as_u64()).unwrap_or(0) }

/// The one line main.rs calls, after `Hub::start`.
pub fn start(hub: Arc<Hub>) {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
    let home = hub.cfg.home.clone();
    let _ = std::fs::create_dir_all(home.join("terms"));
    let t = Arc::new(Terms { hub: hub.clone(), inner: Mutex::new(Inner::default()), home, shell, pacing: Mutex::new(()), paced: pacing_on(std::env::var("BACKPLANE_TERM_PACING").ok().as_deref()) });
    TERMS.get_or_init(Default::default).lock().unwrap().insert(hub.cfg.home.clone(), t.clone());
    // a skipped client gets its snapshot even when the terminal prints nothing more
    { let t = t.clone(); tokio::spawn(async move { let mut iv = tokio::time::interval(TURN); iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay); let mut n = 0u64;
    // This tick runs even without a terminal. Check for suspend here so the
    // scheduler needs no extra timer while the machine is idle.
    let mut last = (crate::hub::now_ms(), std::time::Instant::now());
    loop {
        iv.tick().await;
        t.hub.schedule_changed.check_clock(&mut last, (crate::hub::now_ms(), std::time::Instant::now()));
        t.catch_up().await; t.age().await; n += 1; if n % 4 == 0 { t.save_dirty().await }
    } }); }
    hub.register_rpc(Arc::new(TermRpc(t)));
    browser::start(&hub);
}

pub fn now_s() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn u(v: &Value, k: &str, d: u64) -> u64 { v.get(k).and_then(Value::as_u64).unwrap_or(d) }
fn frame(key: &str, pid: Option<i32>, b: &[u8], reset: Option<(usize, usize)>) -> Frame {
    let mut o = serde_json::Map::new();
    o.insert("t".into(), "term".into()); o.insert("thread".into(), key.into());
    if let Some(p) = pid { o.insert("pid".into(), p.into()); }
    let mut f = Frame::new(o, b);
    if let Some((c, r)) = reset { f.set("reset", json!([c, r])); }
    f
}
/// What the program has already printed after `chunk` goes with it, up to one read's size (pty::CHUNK), so a flood is a few large frames and not one for
/// each 4 KB the pty hands over. Nothing is waited for: a key's echo goes at once. The second value is a chunk that no longer fit: it is the next one.
fn join(mut chunk: Vec<u8>, out: &mut tokio::sync::mpsc::Receiver<Vec<u8>>) -> (Vec<u8>, Option<Vec<u8>>) {
    while let Ok(c) = out.try_recv() {
        if chunk.len() + c.len() > pty::CHUNK { return (chunk, Some(c)) }
        chunk.extend(c);
    }
    (chunk, None)
}
/// The time a chunk takes at `rate`. The smallest counts as one read of a pty (4 KB): each is a frame for a window to handle, and `yes` makes 19,000 a second.
fn cost(n: usize, rate: u64) -> std::time::Duration { std::time::Duration::from_micros(n.max(4096) as u64 / rate) }
/// A frame of the screen's stream: `g` its run, `o` the offset its bytes start at (a snapshot's `o` is the offset it shows the screen at).
fn sframe(key: &str, sc: &Screen, pid: Option<i32>, b: &[u8], reset: Option<(usize, usize)>, o: u64) -> Frame {
    let mut f = frame(key, pid, b, reset); f.set("g", json!(sc.gen)); f.set("o", json!(o)); f
}
/// A terminal's state changed (running, done N, exited N, stopped): every client hears it, as a frame with no bytes.
fn state_frame(key: &str, sc: &Screen) -> Frame { let mut f = frame(key, None, &[], None); f.set("state", json!(sc.state)); f.set("g", json!(sc.gen)); f.set("o", json!(sc.off)); f }

pub(crate) fn machine_id(key: &str) -> Option<u64> { key.strip_prefix("rterm:")?.parse().ok() }
pub(crate) fn signin_key_ok(key: &str) -> bool {
    key.strip_prefix("q:signin-").is_some_and(|p| crate::settings::accounts_there::provider(p).is_some())
}
pub(crate) fn machine_term_key(key: &str) -> bool { machine_id(key).is_some() || signin_key_ok(key) }

impl Terms {
    pub async fn new_machine_shell(self: &Arc<Self>, client: u64, cols: u16, rows: u16) -> Result<String,String> {
        // (64 random bits: whoever has the key and the link may take a lost one over)
        let key = format!("rterm:{}", u64::from_be_bytes(crate::net::pairing::urandom(8).try_into().unwrap()));
        let mut g = self.inner.lock().await;
        if g.machine_owners.len() >= MAX_SHELLS + KEEP_FINISHED || Self::full(&mut g) { return Err("Too many terminals are open".into()) }
        g.machine_owners.insert(key.clone(), client);
        drop(g);
        let result = self.launch(&key, &self.shell, &["-l".to_string()], &crate::plat::dirs::home_or_empty(),
            cols.clamp(1, vt::MAX_COLS as u16), rows.clamp(1, vt::MAX_ROWS as u16), "Remote terminal", true).await;
        if let Err(e) = result { self.inner.lock().await.machine_owners.remove(&key); return Err(e) }
        if !self.hub.is_attached(client) {
            self.kill(&key).await;
            return Err("Remote terminal disconnected".into())
        }
        Ok(key)
    }

    /// Attach an owner-only remote viewer client to a running sign-in PTY (`q:signin-<provider>`).
    /// Unlike `rterm:*`, detaching never kills the sign-in process (only `machine-signin-stop` does).
    pub async fn attach_machine_signin(&self, client: u64, provider: &str, cols: u16, rows: u16) -> Result<String, String> {
        if crate::settings::accounts_there::provider(provider).is_none() {
            return Err("Unknown sign-in provider".into());
        }
        let key = crate::settings::accounts_there::key_of(provider);
        let (cols, rows) = (cols.clamp(20, vt::MAX_COLS as u16), rows.clamp(3, vt::MAX_ROWS as u16));
        {
            let mut g = self.inner.lock().await;
            if !g.screens.contains_key(&key) {
                return Err("That sign-in is not running".into());
            }
            if !self.hub.is_attached(client) {
                return Err("Remote terminal disconnected".into());
            }
            g.machine_owners.insert(key.clone(), client);
            if let Some(sh) = g.shells.get(&key) { sh.pty.resize(cols, rows); }
            if let Some(sc) = g.screens.get_mut(&key) {
                if (sc.vt.cols(), sc.vt.rows()) != (cols as usize, rows as usize) {
                    sc.vt.resize(cols as usize, rows as usize);
                }
            }
        }
        Ok(key)
    }

    pub async fn detach_machine_shell(&self, client: u64, key: &str) {
        let mut g = self.inner.lock().await;
        if g.machine_owners.get(key) == Some(&client) {
            g.machine_owners.remove(key);
        }
    }

    pub async fn owns_machine_shell(&self, client: u64, key: &str) -> bool {
        self.inner.lock().await.machine_owners.get(key) == Some(&client)
    }

    pub async fn close_machine_shells(&self, client: u64) {
        let keys: Vec<String> = self.inner.lock().await.machine_owners.iter()
            .filter(|(_, owner)| **owner == client).map(|(key, _)| key.clone()).collect();
        for key in keys {
            if signin_key_ok(&key) {
                self.detach_machine_shell(client, &key).await;
            } else {
                self.kill(&key).await;
            }
        }
    }

    /// The line to the machine of this window is lost: its terminals are kept for `KEPT`.
    pub async fn lose_machine_shells(&self, client: u64, link: &str) {
        let mut g = self.inner.lock().await;
        let keys: Vec<String> = g.machine_owners.iter().filter(|(_, owner)| **owner == client).map(|(key, _)| key.clone()).collect();
        for key in keys {
            g.machine_owners.remove(&key); g.skipped.remove(&(client, key.clone()));
            // (a sign-in runs on by itself)
            if !signin_key_ok(&key) { g.lost.insert(key, (link.to_string(), 0)); }
        }
    }
    /// A window that names a lost terminal takes it over, over the link it was lost on.
    pub async fn take_over(&self, client: u64, link: &str, key: &str) {
        let mut g = self.inner.lock().await;
        if g.lost.get(key).is_some_and(|(l, _)| l == link) { g.lost.remove(key); g.machine_owners.insert(key.to_string(), client); }
    }
    #[cfg(test)] pub async fn runs(&self, key: &str) -> bool { self.inner.lock().await.shells.contains_key(key) }
    /// One turn of the loop: lost terminals whose time is over end.
    pub async fn age(&self) {
        let over: Vec<String> = { let mut g = self.inner.lock().await;
            g.lost.iter_mut().for_each(|(_, (_, n))| *n += 1);
            g.lost.iter().filter(|(_, (_, n))| *n >= KEPT).map(|(k, _)| k.clone()).collect() };
        for key in over { self.kill_if(&key, true).await; }
    }
    /// Whether there is no place for one more program. The longest lost one makes room.
    fn full(g: &mut Inner) -> bool {
        if g.shells.len() < MAX_SHELLS { return false }
        let Some(key) = g.lost.iter().filter(|(k, _)| g.shells.contains_key(*k)).max_by_key(|(_, (_, n))| *n).map(|(k, _)| k.clone()) else { return true };
        g.lost.remove(&key); g.screens.remove(&key);
        if let Some(sh) = g.shells.remove(&key) { sh.pty.hangup(); tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_secs(3)).await; sh.pty.force() }); }
        false
    }

    fn send_to(&self, client: u64, mut f: Frame) { if client == ALL { self.hub.push_term_all(&mut f) } else { self.hub.push_term(client, &mut f, None); } }

    /// Where a thread's shell works: its worktree, else its project's folder (Hub.cwd). A chat with no folder (a bot's, the uberbot's, a room's)
    /// works in the person's home folder, not wherever the hub was started.
    pub async fn cwd(&self, thread: &str) -> String {
        // a room's terminal (`room:<id>`, the client's key on a room's page): its swarm's project, read before the model (one lock at a time)
        let room_project = match (thread.strip_prefix("room:"), crate::bots::api::of(&self.hub)) {
            (Some(room), Some(b)) => b.world_read().await.room(room).map(|r| r.project.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        let m = self.hub.model().await;
        let project = |id: &str| m.projects.get(id).map(|p| p.root.clone()).unwrap_or_default();
        let dir = match m.threads.get(thread) { Some(t) if !t.worktree.is_empty() => t.worktree.clone(), Some(t) => project(&t.project), None => project(&room_project) };
        if dir.is_empty() { crate::plat::dirs::home_or_empty() } else { dir }
    }

    /// Start `cmd args` on a pty and the tasks that move its bytes. Err is the text for the screen.
    /// The shell and its (new) screen go in together, before the first byte is read.
    async fn launch(self: &Arc<Self>, key: &str, cmd: &str, args: &[String], cwd: &str, cols: u16, rows: u16, title: &str, seen: bool) -> Result<i32, String> {
        let sp = pty::Pty::spawn(cmd, args, cwd, cols, rows).map_err(|e| e.to_string())?;
        let pid = sp.pty.pid; let (mut out, exit) = (sp.output, sp.exit);
        { let mut g = self.inner.lock().await;
          g.shells.insert(key.into(), Shell { pid, pty: Arc::new(sp.pty) });
          g.screens.insert(key.into(), Screen::new(title, Vt::new(cols as usize, rows as usize), seen, "running", pid, cwd));
          rail_say(&self.hub, &g); }
        let (me, k) = (self.clone(), key.to_string());
        tokio::spawn(async move {
            me.flow(&k, pid, &mut out).await;
            let code = exit.await.unwrap_or(255);
            me.fed(&k, pid, format!("\r\n[process exited {code}]\r\n").as_bytes()).await;
            me.gone(&k, pid, code).await;
        });
        Ok(pid)
    }

    /// A program's output, from its first read to its last: joined, held to the rate and paced (`rate`, `pace`), or as it comes when pacing is off.
    async fn flow(&self, key: &str, pid: i32, out: &mut tokio::sync::mpsc::Receiver<Vec<u8>>) {
        if !self.paced { while let Some(chunk) = out.recv().await { self.fed(key, pid, &chunk).await } return }
        let (mut next, mut due) = (None, tokio::time::Instant::now());
        while let Some(chunk) = match next.take() { Some(c) => Some(c), None => out.recv().await } {
            let rate = self.rate(key).await; let now = tokio::time::Instant::now();
            // only a flood is ever ahead of its rate: a key's echo goes at once, and what is printed meanwhile joins the chunk
            if rate.is_some() && due > now + std::time::Duration::from_millis(1) { tokio::time::sleep_until(due).await }
            let (chunk, rest) = join(chunk, out); next = rest;
            if let Some(rate) = rate { due = due.max(now) + cost(chunk.len(), rate) }
            let _turn = self.pace(key, chunk.len(), std::time::Duration::from_micros(chunk.len() as u64 / PACE)).await;
            self.fed(key, pid, &chunk).await
        }
    }

    /// Who is told of a terminal's state: its owner, or every client; nobody of a quiet one or another machine's that has no owner now.
    fn recipient(g: &Inner, key: &str) -> Option<u64> {
        g.machine_owners.get(key).copied().or((!quiet(key) && machine_id(key).is_none()).then_some(ALL))
    }
    /// Who gets a terminal's output: every client, or its one owner. A quiet terminal's bytes go only to its attached owner-only remote viewer.
    fn viewers(&self, g: &Inner, key: &str) -> Vec<u64> {
        match g.machine_owners.get(key) { Some(c) => vec![*c], None if quiet(key) || machine_id(key).is_some() => vec![], None => self.hub.clients() }
    }
    /// How fast a terminal may print now, in bytes a microsecond (None: nobody gets its output).
    async fn rate(&self, key: &str) -> Option<u64> {
        let (clients, lost) = { let g = self.inner.lock().await; (self.viewers(&g, key), g.lost.contains_key(key)) };
        if lost { return Some(RATE) } // (nobody reads it: no faster than for a window)
        clients.iter().filter_map(|c| self.hub.term_numbers(*c)).map(|numbers| if numbers { RATE_NUMBERS } else { RATE }).min()
    }
    /// Before `n` bytes of output: wait, `most` at the longest, while a client that has missed nothing has no room for them. Skipped, it would get the screen
    /// without the lines that ran past, and a flood is faster than the compression of a client's own socket. The time is what a client needs to keep up. The
    /// turn is held until the chunk is sent, so terminals that print together cannot fill the same room. A client that is skipped already is waited for no
    /// more, and a chunk that takes under 1 ms (a key's echo) waits for nobody.
    async fn pace(&self, key: &str, n: usize, most: std::time::Duration) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        if most.as_millis() == 0 { return None }
        let turn = self.pacing.lock().await;
        let clients: Vec<u64> = { let g = self.inner.lock().await; self.viewers(&g, key).into_iter().filter(|c| !g.skipped.contains(&(*c, key.to_string()))).collect() };
        let end = std::time::Instant::now() + most;
        while clients.iter().any(|c| self.hub.has_room(*c, budget(n)) == Some(false)) && std::time::Instant::now() < end { tokio::time::sleep(std::time::Duration::from_millis(1)).await }
        Some(turn)
    }
    /// TFed: a program printed. Output from a process a restart replaced is dropped before it can reach the replacement.
    async fn fed(&self, key: &str, pid: i32, bs: &[u8]) {
        let mut g = self.inner.lock().await;
        let live = g.shells.get(key).map_or(pid == 0, |s| s.pid == pid);
        if !live { return }
        let emb = emb::is_key(key);
        let (replies, mut f, moved) = match g.screens.get_mut(key) {
            Some(sc) if sc.pid == pid => {
                let (o, full) = (sc.off, sc.vt.alt()); sc.vt.feed(bs); sc.took(bs);
                if full && !sc.vt.alt() && sc.owes { self.whole(key, sc) }
                let r = sc.vt.replies().to_vec(); sc.vt.drain();
                let was = sc.state.clone();
                let r = if emb { sc.seen = emb::stays(sc.seen, &sc.state); sc.state = emb::after(&sc.state, bs); r } else { vec![] };
                (r, sframe(key, sc, Some(pid), bs, None, o), (sc.state != was).then(|| state_frame(key, sc)))
            }
            _ => (vec![], frame(key, Some(pid), bs, None), None),
        };
        if !replies.is_empty() { if let Some(sh) = g.shells.get(key) { sh.pty.write(replies); } }
        let clients = self.viewers(&g, key);
        // droppable: a client over half its outbox is skipped and marked, not dropped
        let bytes = budget(bs.len());
        for c in clients { if !self.hub.push_term(c, &mut f, Some(bytes)) && g.skipped.len() < MAX_SKIPPED { g.skipped.insert((c, key.to_string())); } }
        drop(g);
        if let Some(mut sf) = moved.filter(|_| !quiet(key)) { self.hub.push_term_all(&mut sf) }
        self.catch_up().await;
    }
    /// The last output on its way to these clients may be lost (a far window's socket was replaced): each terminal of theirs that printed lately goes
    /// out again as a snapshot, with its state.
    pub async fn missed(&self, clients: &[u64]) {
        let mut g = self.inner.lock().await;
        let keys: Vec<String> = g.screens.iter().filter(|(k, sc)| g.machine_owners.contains_key(*k) || sc.said + 90 >= now_s()).map(|(k, _)| k.clone()).collect();
        for key in keys {
            for c in self.viewers(&g, &key).into_iter().filter(|c| clients.contains(c)) {
                if g.skipped.len() < MAX_SKIPPED { g.skipped.insert((c, key.clone())); }
                if let Some(sc) = g.screens.get(&key) { self.send_to(c, state_frame(&key, sc)) }
            }
        }
        drop(g); self.catch_up().await;
    }
    /// Each skipped client gets one snapshot of the screen it missed as soon as its outbox takes one (a budgeted push: over half full it is
    /// refused and the mark stays); gone clients are forgotten.
    pub async fn catch_up(&self) {
        let mut g = self.inner.lock().await; if g.skipped.is_empty() { return }
        let live = self.hub.clients(); g.skipped.retain(|(c, _)| live.contains(c));
        let marks: Vec<(u64, String)> = g.skipped.iter().cloned().collect();
        for (c, key) in marks {
            let Some(sc) = g.screens.get(&key) else { g.skipped.remove(&(c, key)); continue };
            if self.hub.has_room(c, 0) != Some(true) { continue } // still full: no snapshot to throw away (a flood comes here for every chunk)
            let snap = emb::live(&sc.vt); let mut f = sframe(&key, sc, None, &snap, Some((sc.vt.cols(), sc.vt.rows())), sc.off);
            if self.hub.push_term(c, &mut f, Some(budget(snap.len()))) { g.skipped.remove(&(c, key)); }
        }
    }

    /// TGone: the program ended. A chat terminal keeps its last screen on disk.
    async fn gone(&self, key: &str, pid: i32, code: i32) {
        let mut g = self.inner.lock().await;
        if g.shells.get(key).map_or(false, |s| s.pid == pid) { g.shells.remove(key); rail_say(&self.hub, &g); }
        let mut sf = None;
        if let Some(sc) = g.screens.get_mut(key) { if sc.pid == pid {
            sc.seen = emb::stays(sc.seen, &sc.state);
            // a stopped one stays stopped: its end is the hang-up's
            if sc.state != "stopped" { sc.state = format!("exited {code}") }
            if emb::is_key(key) { self.save(key, sc); sc.dirty = false }
            sf = Some(state_frame(key, sc));
        } }
        Self::finish(&mut g, key);
        let recipient = Self::recipient(&g, key);
        drop(g); if let (Some(recipient), Some(f)) = (recipient, sf) { self.send_to(recipient, f) }
    }
    /// A finished terminal's screen stays in memory only among the newest KEEP_FINISHED (chat terminals are on disk; a shell's is not kept).
    fn finish(g: &mut Inner, key: &str) {
        g.finished.retain(|k| k != key); g.finished.push_back(key.into());
        while g.finished.len() > KEEP_FINISHED { if let Some(old) = g.finished.pop_front() { if !g.shells.contains_key(&old) { g.screens.remove(&old); g.machine_owners.remove(&old); g.lost.remove(&old); } } }
    }

    fn save(&self, key: &str, sc: &Screen) {
        if !emb::key_ok(key) { return }
        let mut b = format!("{}x{}\t{}\n", sc.vt.cols(), sc.vt.rows(), sc.state).into_bytes(); b.extend(emb::snap(&sc.vt));
        let name = crate::plat::fs::file_name(key); let (path, tmp) = (self.home.join("terms").join(&*name), self.home.join("terms").join(format!("{name}.tmp")));
        if std::fs::write(&tmp, b).is_ok() { let _ = crate::plat::fs::rename(&tmp, &path); }
    }
    /// Running chat terminals' screens go to disk now and then (every 2 s at most, only when they printed), so a hub that stops while one runs
    /// still has its last screen; read back, it is a stopped one.
    pub async fn save_dirty(&self) {
        let mut g = self.inner.lock().await;
        let keys: Vec<String> = g.screens.iter().filter(|(k, sc)| sc.dirty && emb::is_key(k)).map(|(k, _)| k.clone()).collect();
        for k in keys { if let Some(sc) = g.screens.get_mut(&k) { self.save(&k, sc); sc.dirty = false } }
    }
    /// Et.load: the screen from its file when the actor does not hold it (the hub started again since it ran).
    fn load(&self, g: &mut Inner, key: &str) {
        if g.screens.contains_key(key) || !emb::key_ok(key) { return }
        let Ok(b) = std::fs::read(self.home.join("terms").join(&*crate::plat::fs::file_name(key))) else { return };
        if b.len() > 4 << 20 { return }
        let nl = b.iter().position(|&x| x == 10).unwrap_or(b.len()); let head = String::from_utf8_lossy(&b[..nl]).into_owned(); let body = if nl < b.len() { &b[nl + 1..] } else { &[][..] };
        let mut it = head.split('\t'); let mut xy = it.next().unwrap_or("").split('x');
        let (c, r) = (emb::cols(emb::num(xy.next().unwrap_or(""))) as usize, emb::rows(emb::num(xy.next().unwrap_or(""))) as usize);
        let mut vt = Vt::new(c, r); vt.feed(body);
        // a terminal that ran when the hub stopped did not end by itself: it was stopped
        let state = stream::read_back(it.next().unwrap_or(""));
        let mut sc = Screen::new("", vt, true, &state, 0, ""); sc.took(body); sc.dirty = false;
        g.screens.insert(key.into(), sc);
        Self::finish(g, key); // a screen read back is a finished one: it counts against the cap too
    }

    // ---- the requests (TOpen, TIn, TSize) ----
    pub async fn open_shell(self: &Arc<Self>, thread: &str, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(1, vt::MAX_COLS as u16), rows.clamp(1, vt::MAX_ROWS as u16));
        // asked before the look below, not after it: whoever waited for the folder then finds the shell another opened
        if !self.inner.lock().await.shells.contains_key(thread) { if let Err(s) = there(&self.cwd(thread).await).await {
            self.send_to(ALL, frame(thread, Some(0), format!("[could not start a shell: {s}]\r\n").as_bytes(), None)); return } }
        { let mut g = self.inner.lock().await;
          if let Some(sh) = g.shells.get(thread) { sh.pty.resize(cols, rows); if let Some(sc) = g.screens.get_mut(thread) { sc.vt.resize(cols as usize, rows as usize) } return }
          if Self::full(&mut g) { drop(g); self.send_to(ALL, frame(thread, Some(0), b"[too many terminals are open]\r\n", None)); return } }
        let cwd = self.cwd(thread).await;
        match self.launch(thread, &self.shell, &["-l".to_string()], &cwd, cols, rows, "", true).await {
            Ok(_) => {}
            Err(e) => { let m = format!("{} in {}: {}. Check SHELL and that the thread folder exists.", self.shell, cwd, e); self.send_to(ALL, frame(thread, Some(0), format!("[could not start a shell: {m}]\r\n").as_bytes(), None)); }
        }
    }
    #[cfg(unix)]
    pub async fn foreground_job(&self) -> bool {
        self.inner.lock().await.shells.values().any(|sh| sh.pty.foreground_job())
    }
    pub async fn input(&self, key: &str, bs: Vec<u8>) -> bool { let g = self.inner.lock().await; g.shells.get(key).map_or(false, |sh| sh.pty.write(bs)) }
    pub async fn resize(&self, key: &str, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(1, vt::MAX_COLS as u16), rows.clamp(1, vt::MAX_ROWS as u16));
        let mut g = self.inner.lock().await;
        if let Some(sh) = g.shells.get(key) { sh.pty.resize(cols, rows) }
        // a new size is news for every client that shows it: the screen as it now is, at that size (the program redraws after)
        let mut f = None;
        if let Some(sc) = g.screens.get_mut(key) { if (sc.vt.cols(), sc.vt.rows()) != (cols as usize, rows as usize) {
            sc.vt.resize(cols as usize, rows as usize);
            if sc.sized_at.replace(std::time::Instant::now()).is_none_or(|t| t.elapsed() > CALM) { sc.rest = REST }
            sc.sized += 1; sc.owes = true; self.whole(key, sc);
            f = Some(sframe(key, sc, None, &emb::live(&sc.vt), Some((sc.vt.cols(), sc.vt.rows())), sc.off)) } }
        let recipient = Self::recipient(&g, key);
        // sent before the table is let go, as output is (`fed`): output that came in between would be wiped by this older screen
        if let (Some(recipient), Some(f)) = (recipient, f) { self.send_to(recipient, f) }
        drop(g);
    }
    /// The older lines, which a snapshot at a new size leaves out (a dragged edge makes many): once, as soon as the size rests. Under a full-screen program they
    /// wait for its end.
    fn whole(&self, key: &str, sc: &Screen) {
        let Some(me) = get(&self.hub) else { return }; let (key, at, rest) = (key.to_string(), (sc.gen, sc.sized), sc.rest);
        tokio::spawn(async move { tokio::time::sleep(rest).await;
            let mut g = me.inner.lock().await; let recipient = Self::recipient(&g, &key);
            let Some(sc) = g.screens.get_mut(&key).filter(|sc| (sc.gen, sc.sized) == at && sc.owes && !sc.vt.alt()) else { return };
            sc.owes = false; sc.rest = (sc.rest * 2).min(REST_MOST);
            let f = sframe(&key, sc, None, &emb::whole(&sc.vt), Some((sc.vt.cols(), sc.vt.rows())), sc.off);
            if let Some(c) = recipient { me.send_to(c, f) } // in its turn, as in `resize`
        });
    }
    /// A chat terminal's command on a pty of its own (TRun); `again` hangs up the one running first.
    pub async fn run(self: &Arc<Self>, key: &str, title: &str, cwd: &str, cmd: &str, cols: u32, rows: u32, again: bool) { self.run_with(crate::copy::on(), key, title, cwd, cmd, cols, rows, again).await }
    /// On a copied log (BACKPLANE_COPY=1) no chat terminal runs: the command in the log is the real one, in the real folder.
    /// The entry is still logged and the person's own panel shell (`open_shell`) still opens, as in .
    pub async fn run_with(self: &Arc<Self>, copy: bool, key: &str, title: &str, cwd: &str, cmd: &str, cols: u32, rows: u32, again: bool) {
        if copy { return }
        let (c, r) = (emb::cols(cols), emb::rows(rows)); let there = there(cwd).await;
        { let mut g = self.inner.lock().await; let running = g.shells.contains_key(key); let has = running || g.screens.contains_key(key);
            if has && !again { return }
            if let Some(sh) = g.shells.remove(key) { sh.pty.hangup(); rail_say(&self.hub, &g); }
            let mine = format!("{}:", key.rsplitn(2, ':').nth(1).unwrap_or(""));
            if !running && Self::full(&mut g) { drop(g); self.send_to(ALL, frame(key, Some(0), b"[too many terminals are open]\r\n", None)); return }
            if !running && g.shells.keys().filter(|k| k.starts_with(&mine)).count() >= MAX_PER_THREAD { drop(g); self.send_to(ALL, frame(key, Some(0), b"[too many terminals are open in this chat]\r\n", None)); return }
        }
        self.send_to(ALL, frame(key, None, &[], Some((c as usize, r as usize))));
        let args = vec!["-lc".to_string(), emb::script(cmd, &self.shell)];
        match match there { Ok(()) => self.launch(key, &self.shell, &args, cwd, c as u16, r as u16, title, false).await, Err(e) => Err(e) } {
            Ok(_) => {}
            Err(e) => { self.inner.lock().await.screens.insert(key.into(), Screen::new(title, Vt::new(c as usize, r as usize), false, "failed to start", 0, cwd));
                self.send_to(ALL, frame(key, Some(0), format!("[could not start a shell: {e}]\r\n").as_bytes(), None)); }
        }
    }
    /// TSnap: bytes that draw the screen on a blank terminal, to one client (ALL: every client).
    pub async fn snap(&self, client: u64, key: &str) {
        if quiet(key) { return }
        let mut g = self.inner.lock().await; self.load(&mut g, key);
        let f = match g.screens.get_mut(key) { Some(sc) => { sc.owes |= sc.vt.alt(); let mut f = sframe(key, sc, None, &emb::whole(&sc.vt), Some((sc.vt.cols(), sc.vt.rows())), sc.off); f.set("state", json!(sc.state)); f }
            None => frame(key, None, &[], Some((emb::cols(0) as usize, emb::rows(0) as usize))) };
        self.send_to(client, f); drop(g); // in its turn, as in `resize`
    }
    /// TRead: ("state", report) and the agent has now seen it; None: no such terminal.
    pub async fn read(&self, key: &str) -> Option<(String, String)> {
        let mut g = self.inner.lock().await; self.load(&mut g, key);
        let sc = g.screens.get_mut(key)?; sc.seen = true;
        Some((sc.state.clone(), emb::report(emb::id_of(key), &sc.title, &sc.state, &emb::text(&sc.vt))))
    }
    /// True when the actor holds this terminal's screen (or its file).
    pub async fn read_known(&self, key: &str) -> bool { let mut g = self.inner.lock().await; self.load(&mut g, key); g.screens.contains_key(key) }
    /// TNote: each of the thread's terminals the agent has not seen as they are now, marked seen.
    pub async fn note(&self, thread: &str) -> String {
        let pre = format!("x:{thread}:"); let mut g = self.inner.lock().await; let mut keys: Vec<&String> = g.screens.keys().filter(|k| k.starts_with(&pre)).collect(); keys.sort();
        let keys: Vec<String> = keys.into_iter().cloned().collect(); let mut rs = vec![];
        for k in keys { let sc = g.screens.get_mut(&k).unwrap(); if !sc.seen { rs.push(emb::report(emb::id_of(&k), &sc.title, &sc.state, &emb::text(&sc.vt))); sc.seen = true } }
        emb::note(&rs)
    }
    /// TKill: hang up the terminal's process group; running becomes stopped.
    pub async fn kill(&self, key: &str) { self.kill_if(key, false).await }
    /// A deleted thread's terminals end as Stop on each would: nobody could find them any more.
    pub async fn close_thread(&self, thread: &str) {
        let keys: Vec<String> = { let g = self.inner.lock().await; of_threads(&g).filter(|(t, _)| *t == thread).map(|(_, k)| k.clone()).collect() };
        for k in keys { self.kill(&k).await }
    }
    async fn kill_if(&self, key: &str, expired_only: bool) {
        let mut g = self.inner.lock().await;
        if expired_only {
            // A window can reclaim the shell after age took its snapshot.
            if !g.lost.get(key).is_some_and(|(_, ticks)| *ticks >= KEPT) { return }
            g.lost.remove(key);
        }
        if let Some(sh) = g.shells.get(key) { sh.pty.hangup(); let p = sh.pty.clone(); tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_secs(3)).await; p.force() }); }
        let mut sf = None;
        let live = g.shells.contains_key(key);
        if let Some(sc) = g.screens.get_mut(key) { if live || sc.state == "running" { if sc.state != "stopped" { sc.state = "stopped".into(); sf = Some(state_frame(key, sc)) } } }
        let recipient = Self::recipient(&g, key);
        drop(g); if let (Some(recipient), Some(f)) = (recipient, sf) { self.send_to(recipient, f) }
    }
    /// Stream.read: what a client that holds run `g` up to `from` needs to hold the screen as it is now: the bytes since, or a snapshot.
    /// None: no such terminal.
    pub async fn stream_read(&self, key: &str, g: u64, from: Option<u64>) -> Option<Value> {
        if quiet(key) { return None }
        self.stream_read_inner(key, g, from).await
    }
    /// Stream.read for an authenticated owner-only remote terminal (allows `q:signin-*` after `owns_machine_shell` passed).
    pub async fn stream_read_owned(&self, key: &str, g: u64, from: Option<u64>) -> Option<Value> {
        if quiet(key) && !signin_key_ok(key) { return None }
        self.stream_read_inner(key, g, from).await
    }
    async fn stream_read_inner(&self, key: &str, g: u64, from: Option<u64>) -> Option<Value> {
        let mut gd = self.inner.lock().await; self.load(&mut gd, key);
        let running = gd.shells.contains_key(key); let sc = gd.screens.get_mut(key)?;
        let mut o = json!({"key":key,"g":sc.gen,"o":sc.off,"state":sc.state,"cols":sc.vt.cols(),"rows":sc.vt.rows(),"title":view_title(sc),"running":running});
        match stream::since(sc.gen, sc.off, &sc.ring, g, from) {
            Some(b) => { o["from"] = json!(from.unwrap_or(0)); o["b"] = json!(b64(&b)); }
            None => { o["reset"] = json!([sc.vt.cols(), sc.vt.rows()]); o["b"] = json!(b64(&emb::whole(&sc.vt))); sc.owes |= sc.vt.alt(); }
        }
        Some(o)
    }
    /// Every terminal the hub holds now (running ones and the finished screens it keeps), newest first; `pre` keeps the keys that start with it.
    pub async fn list(&self, pre: &str) -> Vec<Value> {
        let g = self.inner.lock().await;
        let mut v: Vec<(u64, Value)> = g.screens.iter().filter(|(k, _)| k.starts_with(pre) && !quiet(k) && machine_id(k).is_none()).map(|(k, sc)| (sc.at, json!({"key":k,"kind":kind_of(k),"thread":thread_of(k),"title":view_title(sc),
            "state":sc.state,"running":g.shells.contains_key(k),"cols":sc.vt.cols(),"rows":sc.vt.rows(),"g":sc.gen,"o":sc.off,"cwd":sc.cwd,"at":sc.at * 1000}))).collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1["key"].as_str().cmp(&b.1["key"].as_str()))); v.into_iter().map(|x| x.1).collect()
    }
    /// A new shell of its own for a client (a phone's Terminals list): key `s:<project>:<n>` (`s::<n>` for the hub's home folder), in `cwd`.
    pub async fn new_shell(self: &Arc<Self>, project: &str, cwd: &str, cols: u16, rows: u16) -> Result<String, String> {
        let (cols, rows) = (cols.clamp(1, vt::MAX_COLS as u16), rows.clamp(1, vt::MAX_ROWS as u16));
        there(cwd).await?;
        if Self::full(&mut *self.inner.lock().await) { return Err("too many terminals are open".into()) }
        let key = format!("s:{project}:{}", stream::gen());
        let title = std::path::Path::new(cwd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "shell".into());
        self.launch(&key, &self.shell, &["-l".to_string()], cwd, cols, rows, &title, true).await.map_err(|e| format!("could not start {} in {}: {}", self.shell, cwd, e))?;
        Ok(key)
    }
    /// A program of its own on a pty under `key` (a sign-in another machine asked for, settings/accounts_there.rs): `prog args` with no shell after it,
    /// or the login shell when `prog` is empty. One already running under `key` is hung up first.
    pub async fn run_alone(self: &Arc<Self>, key: &str, title: &str, cwd: &str, prog: &str, args: &[String], cols: u16, rows: u16) -> Result<i32, String> {
        let (cols, rows) = (cols.clamp(20, vt::MAX_COLS as u16), rows.clamp(3, vt::MAX_ROWS as u16));
        { let mut g = self.inner.lock().await;
          if let Some(sh) = g.shells.remove(key) { sh.pty.hangup(); rail_say(&self.hub, &g); }
          if g.shells.len() >= MAX_SHELLS { return Err("too many terminals are open".into()) } }
        let (prog, args) = if prog.is_empty() { (self.shell.clone(), vec!["-l".to_string()]) } else { (prog.to_string(), args.to_vec()) };
        self.launch(key, &prog, &args, cwd, cols, rows, title, true).await
    }
    /// The screen of `key` as text, its state ("running", "exited 0", "stopped"), whether its program still runs, and its width. None: no such terminal.
    pub async fn screen(&self, key: &str) -> Option<(String, String, bool, usize)> {
        let g = self.inner.lock().await;
        let sc = g.screens.get(key)?;
        Some((emb::text(&sc.vt), sc.state.clone(), g.shells.contains_key(key), sc.vt.cols()))
    }
    /// Whether the program on `key` currently has bracketed paste (?2004) enabled.
    pub async fn bpaste(&self, key: &str) -> bool {
        let g = self.inner.lock().await;
        g.screens.get(key).map_or(false, |sc| sc.vt.bpaste())
    }
    /// The chat terminals of a thread that are running now.
    pub async fn running_of(&self, thread: &str) -> Vec<String> { let pre = format!("x:{thread}:"); self.inner.lock().await.shells.keys().filter(|k| k.starts_with(&pre)).cloned().collect() }
    #[cfg(test)]
    pub async fn shell_count(&self) -> usize { self.inner.lock().await.shells.len() }
}

fn b64(b: &[u8]) -> String { use base64::Engine; base64::engine::general_purpose::STANDARD.encode(b) }
/// chat (`x:<thread>:<id>`), shell (a client's own, `s:<project>:<n>`) or panel (a thread's floating terminal, keyed by the thread).
/// A quiet terminal (`q:`): its screen is read by the hub only (`screen`), never pushed to a client, listed, snapped or streamed.
pub fn quiet(k: &str) -> bool { k.starts_with("q:") }
pub fn kind_of(k: &str) -> &'static str { if emb::is_key(k) { "chat" } else if k.starts_with("s:") { "shell" } else { "panel" } }
/// The thread a terminal belongs to ("" for a client's own shell).
pub fn thread_of(k: &str) -> &str { if emb::is_key(k) { k[2..].rsplitn(2, ':').nth(1).unwrap_or("") } else if k.starts_with("s:") { "" } else { k } }
fn view_title(sc: &Screen) -> String { if !sc.vt.title().is_empty() { sc.vt.title().to_string() } else { sc.title.clone() } }

// ---- reading the log for what the model does not index yet ----

/// The summary of chat terminal `id` of `thread` (its ActivityLogged) and its time, from the model's per-thread entries (newest first,
/// a page at a time: no scan of the whole log, and only this thread's rows are read).
pub async fn find_act(hub: &Arc<Hub>, thread: &str, id: &str) -> Option<(String, u64)> {
    let mut before = 0u64;
    loop {
        let page = hub.page(thread, before, 32).await.ok()?;
        for r in page.rows.iter().filter(|r| r.kind == "act" && r.id == id && r.role == emb::TONE) {
            let v: Value = serde_json::from_str(&hub.store.get(r.seq as usize - 1).ok()?).ok()?; // the row's text is cut; the log line is whole
            return Some((s(&v, "summary").to_string(), u(&v, "at", 0)));
        }
        if page.below == 0 || page.rows.is_empty() { return None }
        before = page.rows.iter().map(|r| r.ord).min()?;
    }
}

struct TermRpc(Arc<Terms>);
impl RpcHandler for TermRpc {
    fn methods(&self) -> &'static [&'static str] { &["term.open", "term.input", "term.resize", "term.snap", "term.restart", "term.stop"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let ok = || vec![json!({"t":"reply","id":id,"ok":true})];
            let t = &self.0; let thread = s(p, "thread");
            // a quiet terminal is the hub's own (a sign-in driven from another machine): no client opens, types into or stops it
            if quiet(thread) || quiet(s(p, "key")) || machine_id(thread).is_some() || machine_id(s(p, "key")).is_some() { return vec![json!({"t":"reply","id":id,"ok":false,"error":"no such terminal"})] }
            match method {
                "term.open" => { // the window's own loop runs this (wire/beside.rs): a folder that does not answer holds it a second, and the open ends by itself
                    let (t, th, c, r) = (t.clone(), thread.to_string(), u(p, "cols", 80).min(1000) as u16, u(p, "rows", 24).min(1000) as u16);
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), tokio::spawn(async move { t.open_shell(&th, c, r).await })).await; ok() }
                "term.input" => {
                    let bs: Vec<u8> = p.get("b").and_then(Value::as_array).map(|a| a.iter().take(MAX_INPUT).map(|x| x.as_u64().unwrap_or(0) as u8).collect()).unwrap_or_default();
                    if !bs.is_empty() && !t.input(thread, bs).await {
                        return vec![json!({"t":"reply","id":id,"ok":false,"error":"terminal is closed or its input queue is full"})]
                    }
                    ok()
                }
                "term.resize" => { t.resize(thread, u(p, "cols", 80).min(1000) as u16, u(p, "rows", 24).min(1000) as u16).await; ok() }
                "term.snap" => { let r = ok(); t.snap(who.client, s(p, "key")).await; r }
                // a card's Stop: hang the terminal up (a chat terminal's or a client's own shell)
                "term.stop" => { let k = s(p, "key"); if !t.read_known(k).await { return vec![json!({"t":"reply","id":id,"ok":false,"error":"no such terminal"})] } t.kill(k).await; ok() }
                "term.restart" => {
                    let term = s(p, "id");
                    let Some((sum, _)) = find_act(hub, thread, term).await else { return vec![json!({"t":"reply","id":id,"ok":false,"error":"no such terminal"})] };
                    let key = emb::key(thread, term); let now = now_s(); let sm = emb::parse_summary(&sum);
                    let _ = hub.commit(&json!({"$":"SettingSet","key":emb::at_key(&key),"value":now.to_string(),"at":now})).await;
                    let cwd = t.cwd(thread).await;
                    t.run(&key, &sm.title, &cwd, &sm.cmd, sm.cols, sm.rows, true).await; ok()
                }
                _ => vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})],
            }
        })
    }
}

#[cfg(test)]
mod tests;
