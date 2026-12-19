//! A restart every client can see (docs/HUB-API.md, Restarts). The hub says it is going before it goes, and why, so a window or a phone shows
//! "Restarting Backplane…" rather than a dead connection; a hub that comes back from a crash says so to the clients that join just after.
//! - `{"t":"hub.restarting","reason","build","text","at"}` to every socket, from the signal that ends the hub (SIGTERM: the guard's restart,
//!   fresh-watch.sh's relaunch, a person's stop). `reason` comes from `<home>/restart.next`, which whoever restarts the hub on purpose writes
//!   first (`{"reason":"build","build":"<build id>"}`: fresh-watch.sh); without it `restart`. A client keeps `text` up while it has no hub, and
//!   drops it as soon as it is connected again.
//! - info `hub.back` (a JSON string `{reason,text,at}`, `""` for none) for the first `BACK_FOR` after a start that followed a crash (the guard's
//!   `BACKPLANE_PREV_END=crash`), shown once by a client that joins then.
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock, Weak};

/// What the one who restarts the hub on purpose leaves in the home for the hub to say.
pub const NEXT: &str = "restart.next";
/// How long after a start that followed a crash a joining client is told so.
pub const BACK_FOR: std::time::Duration = std::time::Duration::from_secs(120);
/// How long the ending hub gives its sockets to send the frame.
const FLUSH: std::time::Duration = std::time::Duration::from_millis(300);
/// Default grace window peers give a draining hub before marking it away/triggering failover.
pub const PEER_DRAIN_DEADLINE_MS: u64 = 30_000;

static HUB: OnceLock<Weak<crate::hub::Hub>> = OnceLock::new();
static AGENTS: OnceLock<std::sync::Mutex<Option<Weak<crate::agents::Agents>>>> = OnceLock::new();
static EXIT_LOCK: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

/// Registers the hub's agent manager so `on_exit()` stops new spawns and drops all actor handles on shutdown.
pub fn register_agents(ag: &Arc<crate::agents::Agents>) {
    *AGENTS.get_or_init(|| std::sync::Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(ag));
}

/// A build id (`20261120-000620-2c25023cc9`) as a person reads it: its commit.
pub fn short(build: &str) -> &str { let b = build.trim(); b.rsplit('-').next().unwrap_or(b) }
/// The words a client shows while the hub is away (English: clients translate it as hub text).
pub fn text(reason: &str, build: &str) -> String {
    match reason {
        "build" if !short(build).is_empty() => format!("Restarting Backplane… (new build {})", short(build)),
        "stop" => "Backplane stopped".into(),
        _ => "Restarting Backplane…".into(),
    }
}
/// The frame for a restart, from what `restart.next` holds (anything else, or nothing: a plain restart).
pub fn frame(next: &str, at_ms: u64) -> Value {
    let v: Value = serde_json::from_str(next.trim()).unwrap_or(Value::Null);
    let reason = match v["reason"].as_str() { Some(r @ ("build" | "restart" | "stop")) => r, _ => "restart" };
    let build: String = v["build"].as_str().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect();
    json!({"t":"hub.restarting","reason":reason,"build":build,"text":text(reason, &build),"at":at_ms})
}
/// The `hub.back` value for a start (`prev`: the guard's BACKPLANE_PREV_END), "" when there is nothing to say.
pub fn back(prev: &str, at_ms: u64) -> String {
    match prev { "crash" => json!({"reason":"crash","text":"Backplane is back after it stopped unexpectedly","at":at_ms}).to_string(), _ => String::new() }
}

/// At the start: the hub the signal will speak for, and the crash note for clients that join soon.
pub async fn start(hub: &Arc<crate::hub::Hub>) {
    let _ = HUB.set(Arc::downgrade(hub));
    let _ = std::fs::remove_file(hub.cfg.home.join(NEXT)); // said by the hub that went; a stale one must not name the next restart
    let b = back(&std::env::var("BACKPLANE_PREV_END").unwrap_or_default(), crate::hub::now_ms());
    if b.is_empty() { return }
    hub.set_info("hub.back", &b).await;
    let h = Arc::downgrade(hub);
    tokio::spawn(async move { tokio::time::sleep(BACK_FOR).await; if let Some(h) = h.upgrade() { h.set_info("hub.back", "").await; } });
}

/// From the signal that ends the hub, before anything else goes: every UI socket and every `/far/ws` peer is told, and given a moment to send it.
pub fn announce() {
    let Some(hub) = HUB.get().and_then(Weak::upgrade) else { return };
    let next = std::fs::read_to_string(hub.cfg.home.join(NEXT)).unwrap_or_default();
    let at_ms = crate::hub::now_ms();
    let f = frame(&next, at_ms);
    let reason = f["reason"].as_str().unwrap_or("restart").to_string();
    let build = f["build"].as_str().unwrap_or("").to_string();
    let text = f["text"].as_str().unwrap_or("").to_string();
    let clients = hub.clients().len();
    let home = hub.cfg.home.clone();
    // pushed from a thread of its own: a wake from this runtime worker would land in its own LIFO slot, which no other worker takes, and this worker
    // is about to sleep and exit (a probe hub sent nothing until it was)
    let peers = std::thread::spawn(move || {
        hub.push_all(&f);
        crate::net::peerws::announce_draining(&home, &reason, &build, at_ms, PEER_DRAIN_DEADLINE_MS)
    })
    .join()
    .unwrap_or(0);
    eprintln!("backplane-hub: telling {clients} client(s) and {peers} peer(s): {text}");
    std::thread::sleep(FLUSH);
}

/// What runs on SIGTERM, SIGINT, SIGHUP (and Ctrl+C on Windows): stop new agent/browser spawns, notify clients, remove the tray icon,
/// then terminate every managed KiCad, SolidCraft, browser, and agent process group before exit so `backplane hub stop` leaves no orphans.
/// Serialized so a second signal arriving during cleanup waits for teardown to complete rather than exiting early.
pub fn on_exit() {
    let mut ran = EXIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if *ran { return }
    *ran = true;
    prof_only! { let _ = bp_prof::flush_now(); }
    if let Some(ag) = AGENTS.get().and_then(|m| m.lock().ok()?.as_ref().and_then(Weak::upgrade)) {
        ag.shutdown();
    }
    crate::term::browser::begin_shutdown();
    if let Some(m) = crate::mcpx::svc::get() { m.flush_now(); } // a tool call's coalesced state.json write still waiting (#2010)
    announce();
    crate::tray::shutdown();
    crate::files::kicad::embed::shutdown_all();
    crate::solidcraft::embed::shutdown_all();
    crate::agents::proc::shutdown_all();
}

/// Whether `/proc/<pid>/cmdline` bytes belong to `fresh-watch.sh`.
pub fn cmdline_is_watcher(cmdline: &[u8]) -> bool {
    const NEEDLE: &[u8] = b"fresh-watch";
    cmdline.windows(NEEDLE.len()).any(|w| w == NEEDLE)
}

/// Whether the auto-update watcher (scripts/fresh-watch.sh) runs for this home: None when the home is not a fresh one (`<dir>/.fresh` beside `<dir>/home`), else
/// whether the pid in `<dir>/watch.pid` is alive and (where /proc says) a fresh-watch.sh. Nov 20: a watcher gone for a day left the person's app on one build, unsaid.
pub fn watcher(home: &std::path::Path) -> Option<bool> {
    let d = home.parent()?; if !d.join(".fresh").exists() { return None }
    let pid: u32 = std::fs::read_to_string(d.join("watch.pid")).ok().and_then(|p| p.trim().parse().ok()).unwrap_or(0);
    if pid <= 1 || !crate::plat::proc::alive(pid) { return Some(false) }
    Some(std::fs::read(format!("/proc/{pid}/cmdline")).map_or(true, |c| cmdline_is_watcher(&c)))
}
/// The words for a missing watcher (guard::notice).
pub const NO_WATCHER: &str = "Auto-update watcher not running: new builds will not reach this app";

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn a_new_build_is_named_by_its_commit() {
        let f = frame(r#"{"reason":"build","build":"20261120-000620-2c25023cc9"}"#, 7);
        assert_eq!((f["t"].as_str(), f["reason"].as_str(), f["build"].as_str(), f["at"].as_u64()), (Some("hub.restarting"), Some("build"), Some("20261120-000620-2c25023cc9"), Some(7)));
        assert_eq!(f["text"], "Restarting Backplane… (new build 2c25023cc9)");
    }
    #[test] fn nothing_or_nonsense_is_a_plain_restart() {
        for n in ["", "{", r#"{"reason":"reboot"}"#, r#"{"reason":"build"}"#] { assert_eq!(frame(n, 1)["text"], "Restarting Backplane…", "{n:?}"); }
        assert_eq!(frame(r#"{"reason":"stop"}"#, 1)["text"], "Backplane stopped");
        assert_eq!(frame(r#"{"reason":"build","build":"x\"; rm"}"#, 1)["build"], "xrm", "only an id's characters");
    }
    #[test] fn a_fresh_home_says_whether_its_watcher_runs() {
        let t = crate::plat::tmp::dir("watcher"); let home = t.join("home"); std::fs::create_dir_all(&home).unwrap();
        assert_eq!(watcher(&home), None, "not a fresh home: nothing to say");
        std::fs::write(t.join(".fresh"), "").unwrap(); assert_eq!(watcher(&home), Some(false), "no pid file");
        std::fs::write(t.join("watch.pid"), "999999999\n").unwrap(); assert_eq!(watcher(&home), Some(false), "a pid that is gone");
        std::fs::write(t.join("watch.pid"), format!("{}\n", std::process::id())).unwrap();
        assert_eq!(watcher(&home), Some(!std::path::Path::new("/proc/self/cmdline").exists()), "alive, but not a fresh-watch.sh where /proc can tell");
    }
    #[test] fn cmdline_matches_fresh_watch_bytes() {
        assert!(cmdline_is_watcher(b"/bin/bash\0/home/user/Backplane/scripts/fresh-watch.sh\0"));
        assert!(cmdline_is_watcher(b"bash\0scripts/fresh-watch.sh\0--dir\0/home/user/.backplane-gpui-fresh\0"));
        assert!(cmdline_is_watcher(b"fresh-watch"));
        assert!(!cmdline_is_watcher(b""));
        assert!(!cmdline_is_watcher(b"fresh-watc"));
        assert!(!cmdline_is_watcher(b"/usr/bin/backplane-hub\0--home\0/home/user\0"));
    }
    #[test] fn only_a_crash_is_said_after_the_start() {
        let b: Value = serde_json::from_str(&back("crash", 5)).unwrap();
        assert_eq!((b["reason"].as_str(), b["at"].as_u64()), (Some("crash"), Some(5)));
        assert_eq!(back("", 5), ""); assert_eq!(back("restart", 5), "");
    }
}
