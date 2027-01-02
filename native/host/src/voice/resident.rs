//! The one resident recognizer (docs/voice.md, "Kept loaded"): when any audio feature runs on the local model (dictation from every client, the Pebble ring and
//! webhook recordings), the hub starts `backplane-voice serve` on demand and keeps it warm for `IDLE_TTL_SECS` (3 min) so follow-up sessions decode through its
//! socket in ~15 ms instead of rebuilding a ~730 MB recognizer each time. When idle past `IDLE_TTL_SECS`, no feature uses the local model, or under real memory
//! pressure (never mid-session), the server exits cleanly and returns 100% of its pages (0 MB idle RSS) to the OS.
use super::{session, vdict};
use crate::{hub::Hub, proc::{self, Kind}};
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}, process::Stdio, sync::{atomic::{AtomicUsize, Ordering}, Arc, Mutex, Weak}, time::{Duration, Instant}};
use tokio::{io::{AsyncBufReadExt, BufReader}, sync::Notify};

/// How often the hub looks again (a setting, an install or a remove also wakes it at once).
const TICK: Duration = Duration::from_secs(5);
/// Default idle timeout before unloading the resident recognizer (0 MB idle RSS). Overridable via `BACKPLANE_VOICE_IDLE_SECS` (0 disables idle unload).
pub const IDLE_TTL_SECS: u64 = 180;
/// Below this much available memory the recognizer is let go (when no session is using it)...
pub const LOW_MB: u64 = 1024;
/// ...and it loads only with this much: building it peaks near 1 GB.
pub const ROOM_MB: u64 = 2560;
/// A server that died is started again after this, doubling to MAX_WAIT.
const FIRST_WAIT: Duration = Duration::from_secs(5);
const MAX_WAIT: Duration = Duration::from_secs(300);

pub fn idle_ttl_secs() -> u64 {
    std::env::var("BACKPLANE_VOICE_IDLE_SECS").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(IDLE_TTL_SECS)
}
fn idle_ttl() -> Option<Duration> {
    let s = idle_ttl_secs();
    (s > 0).then(|| Duration::from_secs(s))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Do { Nothing, Start, Stop }
/// What to do now. `want`: the model the audio features need, if the local engine is theirs; `running`: the model of the server there is (up or loading);
/// `avail_mb`: memory available (None: unknown, never pressure); `busy`: a session or recording is decoding; `demand`: a caller actively needs the server now;
/// `idle_expired`: the idle TTL has elapsed since last use. Second: whether the load is held back by memory.
pub fn decide(want: Option<&str>, running: Option<&str>, avail_mb: Option<u64>, busy: bool, demand: bool, idle_expired: bool) -> (Do, bool) {
    let low = avail_mb.is_some_and(|m| m < LOW_MB); let room = avail_mb.map_or(true, |m| m >= ROOM_MB);
    match (want, running) {
        (None, None) => (Do::Nothing, false),
        (None, Some(_)) => (Do::Stop, false),
        (Some(w), Some(r)) if w != r => (Do::Stop, false),
        (Some(_), Some(_)) => {
            if busy { (Do::Nothing, false) }
            else if low { (Do::Stop, true) }
            else if idle_expired && !demand { (Do::Stop, false) }
            else { (Do::Nothing, false) }
        }
        (Some(_), None) => {
            if !demand { (Do::Nothing, false) }
            else if room { (Do::Start, false) }
            else { (Do::Nothing, true) }
        }
    }
}

/// What the rule reads: Linux MemAvailable, macOS the same from its page counts, Windows the available physical memory. None: the call failed.
fn avail_mb() -> Option<u64> { bp_kicad_core::mem::avail_mb() }
/// The server's resident memory, in MB (0: it is gone).
fn rss_mb(pid: u32) -> u64 { bp_kicad_core::mem::proc_mb(pid).map_or(0, |m| m.0) }
/// Where a server answers: the socket `<home>/voice/engine.sock` (None when the path is too long for one); on Windows a named pipe, by a new name for
/// every server that nobody can guess and take first. Who may open it is the helper's to say (native/voice/src/wire.rs): this user alone.
#[cfg(unix)]
pub fn sock_path(home: &Path) -> Option<PathBuf> { let p = home.join("voice/engine.sock"); (p.as_os_str().len() < 100).then_some(p) }
#[cfg(windows)]
pub fn sock_path(_: &Path) -> Option<PathBuf> { let mut b = [0u8; 16]; crate::plat::fs::random(&mut b).ok()?; Some(format!(r"\\.\pipe\backplane-voice-{}", hex::encode(b)).into()) }

#[derive(Default)]
struct St { turn_tried: bool, model: Option<String>, sock: PathBuf, up: bool, gen: u64, stdin: Option<tokio::process::ChildStdin>, pid: u32, held: bool, fails: u32, retry: Option<Instant>, ms: u64, rss_mb: u64, said: String, last_used: Option<Instant> }
#[derive(Default)]
pub struct Resident { st: Mutex<St>, hub: Mutex<Weak<Hub>>, busy: AtomicUsize, kick: Notify }
/// A session or recording decoding through the server: while one is held, neither idle timeout nor memory pressure takes the server away.
pub struct Hold(Arc<Resident>);
impl Drop for Hold {
    fn drop(&mut self) {
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
        if let Ok(mut s) = self.0.st.lock() { s.last_used = Some(Instant::now()); }
    }
}

static ALL: Mutex<Option<HashMap<PathBuf, Arc<Resident>>>> = Mutex::new(None);
/// The hub's at HOME, if it started one.
pub fn of(home: &Path) -> Option<Arc<Resident>> { ALL.lock().unwrap().as_ref().and_then(|m| m.get(home).cloned()) }

impl Resident {
    /// The socket to hand a helper for MODEL, spawning the resident server on demand if it is currently idle-unloaded; and the hold that keeps it alive.
    pub fn server(self: &Arc<Self>, home: &Path, model: &str) -> Option<(String, Hold)> {
        if crate::copy::on() || session::exe(home).is_none() { return None }
        sock_path(home)?;
        let want = vdict::model_id(model);
        {
            let mut st = self.st.lock().unwrap();
            st.last_used = Some(Instant::now());
            if st.model.as_deref() == Some(want) {
                self.busy.fetch_add(1, Ordering::SeqCst);
                return Some((st.sock.to_string_lossy().into_owned(), Hold(self.clone())));
            }
        }
        let hub = self.hub.lock().unwrap().upgrade()?;
        self.busy.fetch_add(1, Ordering::SeqCst);
        if !self.ensure_spawned(&hub, want, true) {
            self.busy.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        let sock = self.st.lock().unwrap().sock.to_string_lossy().into_owned();
        Some((sock, Hold(self.clone())))
    }
    /// The speaker check was turned on: its model may be fetched now (the one try a run allows is given back).
    pub fn may_fetch(&self) { self.st.lock().unwrap().turn_tried = false; self.kick() }
    /// Look again now (a voice setting changed, a model was installed or removed).
    pub fn kick(&self) { self.kick.notify_one() }
    /// What Settings shows: `{"state": "off|loading|loaded|held", "model", "rss_mb", "ms"}`.
    fn state(&self) -> Value {
        let s = self.st.lock().unwrap();
        let state = if s.up { "loaded" } else if s.model.is_some() { "loading" } else if s.held { "held" } else { "off" };
        json!({"state": state, "model": s.model.clone().unwrap_or_default(), "rss_mb": s.rss_mb, "ms": s.ms})
    }
    async fn publish(&self, hub: &Hub) {
        let v = self.state(); let t = v.to_string();
        { let mut s = self.st.lock().unwrap(); if s.said == t { return } s.said = t.clone(); }
        hub.set_info("voice.resident", if v["state"] == "off" { "" } else { &t }).await;
    }
    fn stop(&self) { let mut s = self.st.lock().unwrap(); s.stdin = None; s.up = false; } // its stdin's end is its stop; the reader clears the rest when it is gone

    async fn wanted(hub: &Hub) -> Option<String> {
        if crate::copy::on() || session::exe(&hub.cfg.home).is_none() || sock_path(&hub.cfg.home).is_none() { return None }
        let pr = session::prefs(hub).await; let model = pr.get("voice.model").cloned().unwrap_or_default();
        let ready = session::ready(&hub.cfg.home, &model);
        // every audio feature (dictation, the ring, webhook recordings) goes by voice.engine; none can be switched off by itself
        (ready && session::engine_of(pr.get("voice.engine").map_or("auto", String::as_str), ready) == "local").then(|| vdict::model_id(&model).to_string())
    }
    async fn step(self: &Arc<Self>, hub: &Arc<Hub>) {
        let want = Self::wanted(hub).await;
        // the end-of-turn model (native/voice/src/turn.rs) came after many installs: fetched once, then the server starts again to load it
        // the speaker model (always-on's speaker check, and learning the voiceprint from dictation) likewise
        // (the speaker model only when the speaker check is turned on: it is off unless asked for)
        let speaker = super::always::Cfg::of(&session::prefs(hub).await).speaker;
        let missing: Vec<&str> = [("smart-turn-v3.2-cpu.onnx", "local-turn", true), ("nemo_en_titanet_small.onnx", "local-speaker", speaker)].iter().filter(|(f, _, w)| *w && !hub.cfg.home.join("voice/local").join(f).exists()).map(|x| x.1).collect();
        if want.is_some() && !missing.is_empty() && !std::mem::replace(&mut self.st.lock().unwrap().turn_tried, true) {
            if let Some(bin) = session::exe(&hub.cfg.home) {
                let (me, dir) = (self.clone(), hub.cfg.home.join("voice/local"));
                let cmds: Vec<String> = missing.iter().map(|s| s.to_string()).collect();
                tokio::spawn(async move {
                    let mut any = false;
                    for cmd in cmds {
                        let mut c = proc::tokio_cmd(Kind::Net, &bin); c.args([cmd.as_str(), "--local-dir", &dir.to_string_lossy()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
                        let ok = tokio::time::timeout(Duration::from_secs(300), c.status()).await.ok().and_then(|r| r.ok()).map_or(false, |s| s.success());
                        eprintln!("voice: {cmd} {}", if ok { "fetched its model; the resident recognizer loads it" } else { "could not fetch its model; dictation goes on without it" }); any |= ok;
                    }
                    if any && me.busy.load(Ordering::SeqCst) == 0 { me.stop() } me.kick();
                });
            }
        }
        let (running, pid, up, last_used, prev_rss) = { let s = self.st.lock().unwrap(); (s.model.clone(), s.pid, s.up, s.last_used, s.rss_mb) };
        let busy = self.busy.load(Ordering::SeqCst) > 0;
        let ttl = idle_ttl();
        let idle_expired = ttl.is_some_and(|d| last_used.map_or(true, |t| t.elapsed() >= d));
        let (d, held) = decide(want.as_deref(), running.as_deref(), avail_mb(), busy, busy, idle_expired);
        { let mut s = self.st.lock().unwrap(); s.held = held; if up { s.rss_mb = rss_mb(pid) } }
        match d {
            Do::Nothing => {}
            Do::Stop => {
                if held { eprintln!("voice: memory is short: the resident recognizer is let go until there is room") }
                else if idle_expired && want.is_some() { eprintln!("voice: resident recognizer idle for {} s; unloaded to free {} MB", ttl.map_or(0, |x| x.as_secs()), prev_rss) }
                self.stop()
            }
            Do::Start => { if let Some(m) = want { self.ensure_spawned(hub, &m, false); } }
        }
        self.publish(hub).await;
    }
    /// Atomically reserves `st.model = Some(model)` under `self.st` before spawning `serve`, preventing double-spawn races between concurrent `server()` / `step()` calls.
    /// Returns `true` when `model` is already reserved/loading/up or was just spawned cleanly.
    fn ensure_spawned(self: &Arc<Self>, hub: &Arc<Hub>, model: &str, replace_other: bool) -> bool {
        let (Some(bin), Some(sock)) = (session::exe(&hub.cfg.home), sock_path(&hub.cfg.home)) else { return false };
        let gen = {
            let mut s = self.st.lock().unwrap();
            if s.model.as_deref() == Some(model) {
                s.last_used = Some(Instant::now());
                return true;
            }
            if s.model.is_some() && !replace_other { return false }
            let room = avail_mb().map_or(true, |m| m >= ROOM_MB);
            let ok_retry = s.retry.map_or(true, |t| Instant::now() >= t);
            if !room || !ok_retry { return false }
            if s.model.is_some() {
                // Switching models: stop old server and unlink stale socket before spawning the new one.
                s.stdin = None;
                s.up = false;
                let _ = std::fs::remove_file(&sock);
            }
            s.gen += 1;
            s.model = Some(model.to_string());
            s.sock = sock.clone();
            s.up = false;
            s.stdin = None;
            s.pid = 0;
            s.last_used = Some(Instant::now());
            s.gen
        };
        let home = hub.cfg.home.clone(); crate::net::botnet::mkdir(&home.join("voice"));
        let mut c = proc::tokio_cmd(Kind::Local, &bin);
        let mut args = vec!["serve".to_string(), "--local-dir".into(), home.join("voice/local").to_string_lossy().into_owned(), "--model".into(), model.to_string(), "--socket".into(), sock.to_string_lossy().into_owned()];
        let idle = idle_ttl_secs();
        if idle > 0 { args.extend(["--idle-secs".into(), idle.saturating_add(15).to_string()]); }
        c.args(args).current_dir("/")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        let Ok(mut child) = c.spawn() else {
            let mut s = self.st.lock().unwrap();
            if s.gen == gen {
                s.model = None; s.up = false; s.stdin = None; s.pid = 0;
                s.fails += 1; s.retry = Some(Instant::now() + wait(s.fails));
            }
            return false;
        };
        let pid = child.id().unwrap_or(0);
        crate::plat::proc::adopt(pid, true); // Windows: it ends with the hub, however that ends
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        {
            let mut s = self.st.lock().unwrap();
            if s.gen == gen {
                s.stdin = stdin;
                s.pid = pid;
            } else {
                // Superseded while spawning: drop stdin so this child exits cleanly.
                drop(stdin);
                return false;
            }
        }
        let (me, hub) = (self.clone(), hub.clone());
        tokio::spawn(async move {
            let t0 = Instant::now();
            let mut idle_exited = false;
            if let Some(out) = stdout {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    let Ok(o) = serde_json::from_str::<Value>(&l) else { continue };
                    if o["event"] == "loaded" {
                        let mb = match o["rss_kb"].as_u64().unwrap_or(0) / 1024 { 0 => rss_mb(pid), n => n }; // the helper knows its own on Linux only
                        { let mut s = me.st.lock().unwrap(); if s.gen == gen { s.up = true; s.fails = 0; s.retry = None; s.ms = o["ms"].as_u64().unwrap_or(0); s.rss_mb = mb; } }
                        eprintln!("voice: the resident recognizer is loaded ({} ms, {mb} MB)", o["ms"]);
                        me.publish(&hub).await;
                    } else if o["event"] == "idle_exit" {
                        idle_exited = true;
                    }
                }
            }
            if tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_err() { let _ = child.start_kill(); let _ = child.wait().await; }
            #[cfg(windows)] crate::plat::proc::kill_group(pid, crate::plat::proc::KILL); // gone already: this gives its job back
            {
                let mut s = me.st.lock().unwrap();
                if s.gen == gen {
                    // not ours to stop (its stdin is still held) and not a clean idle exit: it died; wait before the next one, longer each time
                    if s.stdin.is_some() && !idle_exited { s.fails += 1; s.retry = Some(Instant::now() + wait(s.fails)); eprintln!("voice: the resident recognizer stopped after {} s", t0.elapsed().as_secs()) }
                    s.model = None; s.up = false; s.stdin = None; s.pid = 0; s.rss_mb = 0;
                }
            }
            me.kick();
        });
        true
    }
}
fn wait(fails: u32) -> Duration { FIRST_WAIT.saturating_mul(1 << fails.saturating_sub(1).min(8)).min(MAX_WAIT) }

/// Starts the hub's resident recognizer keeper (it loads nothing until dictation or a recording needs the local model, and unloads after `IDLE_TTL_SECS`).
pub fn start(hub: &Arc<Hub>) -> Arc<Resident> {
    let r = Arc::new(Resident::default());
    *r.hub.lock().unwrap() = Arc::downgrade(hub);
    ALL.lock().unwrap().get_or_insert_with(HashMap::new).insert(hub.cfg.home.clone(), r.clone());
    let (me, hub) = (r.clone(), Arc::downgrade(hub));
    tokio::spawn(async move {
        loop {
            let Some(h) = hub.upgrade() else { me.stop(); return };
            me.step(&h).await;
            drop(h);
            let tick = idle_ttl().map_or(TICK, |d| (d / 2).clamp(Duration::from_millis(100), TICK));
            let _ = tokio::time::timeout(tick, me.kick.notified()).await;
        }
    });
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn loaded_on_demand_unloads_when_idle_or_under_pressure_and_never_mid_session() {
        let m = Some("parakeet-v2");
        assert_eq!(decide(None, None, Some(9000), false, false, false), (Do::Nothing, false), "the cloud engine: nothing loads");
        assert_eq!(decide(m, None, Some(9000), false, false, false), (Do::Nothing, false), "idle at startup: stays at 0 MB until demand");
        assert_eq!(decide(m, None, Some(9000), true, true, false), (Do::Start, false), "demand wakes the recognizer");
        assert_eq!(decide(m, None, None, true, true, false), (Do::Start, false), "memory unknown: never pressure");
        assert_eq!(decide(m, m, Some(9000), false, false, false), (Do::Nothing, false), "stays warm within idle TTL");
        assert_eq!(decide(m, m, Some(9000), false, false, true), (Do::Stop, false), "unloads cleanly after idle TTL (0 MB)");
        assert_eq!(decide(m, m, Some(9000), true, true, true), (Do::Nothing, false), "never unloads mid-session even past idle TTL");
        assert_eq!(decide(None, m, Some(9000), true, true, false), (Do::Stop, false), "no feature uses it");
        assert_eq!(decide(Some("parakeet-v3"), m, Some(9000), false, false, false), (Do::Stop, false), "another model: this one goes, that one comes next");
        assert_eq!(decide(m, m, Some(LOW_MB - 1), false, false, false), (Do::Stop, true), "pressure");
        assert_eq!(decide(m, m, Some(LOW_MB - 1), true, true, false), (Do::Nothing, false), "but not under a session");
        assert_eq!(decide(m, None, Some(LOW_MB + 1), true, true, false), (Do::Nothing, true), "held back until there is room");
        assert_eq!(decide(m, None, Some(ROOM_MB), true, true, false), (Do::Start, false), "and loaded again once there is");
    }
    /// Fails where the hub cannot read the memory: unknown counts as room, so neither limit did anything on macOS and Windows.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test] fn the_machine_and_a_process_are_read_on_every_system() {
        assert!(avail_mb().unwrap() > 0);
        assert!(rss_mb(std::process::id()) > 0, "what Settings shows for a loaded recognizer");
        assert_eq!(rss_mb(0), 0, "no server");
    }
    /// A Mac's page counts (16 KB pages), through both limits.
    #[test] fn a_macs_page_counts_reach_the_limits() {
        let m = Some("parakeet-v2"); let mb = |free, speculative, purgeable, files| Some(bp_kicad_core::mem::mac_avail_mb(free, speculative, purgeable, files, 16384));
        let short = mb(20_000, 8_000, 1_000, 30_000); assert_eq!(short, Some(671));
        assert_eq!(decide(m, m, short, false, false, false), (Do::Stop, true), "let go");
        assert_eq!(decide(m, m, short, true, true, false), (Do::Nothing, false), "not under a session");
        assert_eq!(decide(m, None, short, true, true, false), (Do::Nothing, true), "not loaded");
        // an 8 GB Mac, 2 GB of it file cache, little free: that cache is memory to have
        let small = mb(36_000, 4_000, 2_000, 131_072); assert_eq!(small, Some(2579));
        assert_eq!(decide(m, m, small, false, false, false), (Do::Nothing, false), "kept");
        assert_eq!(decide(m, None, small, true, true, false), (Do::Start, false), "and loaded");
    }
}
