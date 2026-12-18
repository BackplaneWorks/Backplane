//! Cross-platform system tray / menu bar icon for background `backplane-hub`.
//!
//! Lives with the hub process (not the GPUI window), degrades silently when headless or when
//! `--no-tray` / `--headless` / `BACKPLANE_COPY=1` is set, and cleans up on shutdown.
pub mod icons;
pub mod state;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

use crate::hub::{now_ms, Hub};
use serde_json::json;
use state::{MenuAction, TraySnapshot, SETTING_ENABLED};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;

enum Backend {
    #[cfg(target_os = "linux")]
    Linux(linux::LinuxTray),
    #[cfg(target_os = "macos")]
    Mac(macos::MacTray),
    #[cfg(windows)]
    Windows(windows::WindowsTray),
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    None,
}

impl Backend {
    fn start(initial: TraySnapshot, action_tx: mpsc::UnboundedSender<MenuAction>) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            linux::LinuxTray::start(initial, action_tx).map(Self::Linux)
        }
        #[cfg(target_os = "macos")]
        {
            macos::MacTray::start(initial, action_tx).map(Self::Mac)
        }
        #[cfg(windows)]
        {
            windows::WindowsTray::start(initial, action_tx).map(Self::Windows)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            let _ = (initial, action_tx);
            None
        }
    }

    fn update(&self, snap: TraySnapshot) {
        match self {
            #[cfg(target_os = "linux")]
            Self::Linux(t) => t.update(snap),
            #[cfg(target_os = "macos")]
            Self::Mac(t) => t.update(snap),
            #[cfg(windows)]
            Self::Windows(t) => t.update(snap),
            #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
            Self::None => { let _ = snap; }
        }
    }

    fn shutdown(&self) {
        match self {
            #[cfg(target_os = "linux")]
            Self::Linux(t) => t.shutdown(),
            #[cfg(target_os = "macos")]
            Self::Mac(t) => t.shutdown(),
            #[cfg(windows)]
            Self::Windows(t) => t.shutdown(),
            #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
            Self::None => {}
        }
    }
}

static ACTIVE: OnceLock<Mutex<Option<Arc<Backend>>>> = OnceLock::new();

fn active_slot() -> &'static Mutex<Option<Arc<Backend>>> {
    ACTIVE.get_or_init(|| Mutex::new(None))
}

/// Whether raw CLI arguments + environment allow starting the tray icon.
pub fn cli_wants_tray(args: &[String]) -> bool {
    if crate::copy::on() {
        return false;
    }
    if matches!(std::env::var("BACKPLANE_NO_TRAY").ok().as_deref(), Some("1" | "true" | "yes")) {
        return false;
    }
    for a in args {
        if matches!(
            a.as_str(),
            "--no-tray"
                | "--headless"
                | "--help"
                | "-h"
                | "--version"
                | "--render"
                | "--dump-tray-icons"
                | "--agent-reaper"
                | "--mcp-stdio"
                | "--mcp-run"
                | "--mcp-headers"
        ) {
            return false;
        }
    }
    true
}

/// Idempotent tray teardown called from `restarting::on_exit()` on SIGTERM / SIGINT / Quit.
pub fn shutdown() {
    if let Some(b) = active_slot().lock().unwrap_or_else(|e| e.into_inner()).take() {
        b.shutdown();
    }
    #[cfg(target_os = "macos")]
    macos::remove_status_item();
}

/// Start the live tray backend bound to `hub`. Silent no-op when disabled or headless.
pub fn start(hub: Arc<Hub>) {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if !cli_wants_tray(&raw_args) {
        return;
    }

    tokio::spawn(async move {
        // Wait briefly for statehost's initial log fold to finish so the tray opens with real
        // working / needs-you counts instead of flashing Idle for 5 seconds on startup.
        for _ in 0..80 {
            if crate::statehost::booted(&hub) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let mut cache: Option<TrayCache> = None;
        let initial = build_snapshot(&hub, &mut cache).await;
        let (action_tx, mut action_rx) = mpsc::unbounded_channel();
        let Some(backend) = Backend::start(initial.clone(), action_tx) else {
            return;
        };
        let backend = Arc::new(backend);
        *active_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(backend.clone());

        let mut last = initial;
        let mut sub = hub.subscribe();
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;

        loop {
            tokio::select! {
                act = action_rx.recv() => {
                    let Some(act) = act else { break };
                    handle_action(&hub, act).await;
                    let next = build_snapshot(&hub, &mut cache).await;
                    if next != last {
                        backend.update(next.clone());
                        last = next;
                    }
                }
                res = sub.recv() => {
                    match res {
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            // Coalesce bursts of streaming events into one smooth tray refresh.
                            tokio::time::sleep(Duration::from_millis(150)).await;
                            while sub.try_recv().is_ok() {}
                            let next = build_snapshot(&hub, &mut cache).await;
                            if next != last {
                                backend.update(next.clone());
                                last = next;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = tick.tick() => {
                    let next = build_snapshot(&hub, &mut cache).await;
                    if next != last {
                        backend.update(next.clone());
                        last = next;
                    }
                }
            }
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TrayCacheKey {
    state_id: crate::state::StateId,
    sidebar_rev: u64,
}

#[derive(Clone, Debug)]
struct TrayCache {
    key: TrayCacheKey,
    summary: state::TrayStateSummary,
}

impl TrayCache {
    /// Refreshes `cache` only when `(st.state_id, st.sidebar_rev)` changed.
    /// Returns `true` on a cache hit (zero thread scan performed).
    fn refresh(cache: &mut Option<Self>, st: &crate::state::State) -> bool {
        let key = TrayCacheKey { state_id: st.state_id, sidebar_rev: st.sidebar_rev };
        if cache.as_ref().is_some_and(|c| c.key == key) {
            return true;
        }
        *cache = Some(Self { key, summary: state::state_summary(st) });
        false
    }
}

async fn build_snapshot(hub: &Arc<Hub>, cache: &mut Option<TrayCache>) -> TraySnapshot {
    let degraded_items = crate::guard::degraded_list();
    let degraded = !degraded_items.is_empty();
    let degraded_reason = state::format_degraded_reason(&degraded_items);
    let safe_mode = crate::guard::safe();
    let supervised = crate::guard::supervised();
    let info = hub.info_now();
    let tailnet_url = info
        .get("tailscale")
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .or_else(|| info.get("httpsUrl").and_then(|u| u.as_str()))
        .map(String::from);

    if crate::statehost::with_state_of(hub, |st| TrayCache::refresh(cache, st)).is_some() {
        if let Some(c) = cache.as_ref() {
            return c.summary.clone().into_snapshot(
                degraded,
                degraded_reason,
                safe_mode,
                &hub.cfg.listen,
                tailnet_url.as_deref(),
                supervised,
            );
        }
    }

    // Fallback before policy state finishes initial fold.
    let setting = hub.setting(SETTING_ENABLED).await;
    let enabled = state::enabled_from_setting(setting.as_deref());
    let status = if safe_mode || degraded { state::TrayStatus::Error } else { state::TrayStatus::Idle };
    TraySnapshot {
        status,
        working_count: 0,
        needs_you: Vec::new(),
        total_needs_you: 0,
        degraded,
        degraded_reason,
        safe_mode,
        url_label: tailnet_url.unwrap_or_default(),
        enabled,
        supervised,
    }
}

async fn handle_action(hub: &Arc<Hub>, action: MenuAction) {
    match action {
        MenuAction::OpenApp => open_gpui(hub, "open", None),
        MenuAction::OpenUrl(url) => open_in_browser(&url),
        MenuAction::OpenSettings => open_gpui(hub, "settings", None),
        MenuAction::OpenThread(id) => open_gpui(hub, "thread", Some(&id)),
        MenuAction::HideTray => {
            let at = now_ms() / 1000;
            let _ = hub
                .commit_many(&[json!({"$":"SettingSet","key":SETTING_ENABLED,"value":"off","at":at})])
                .await;
        }
        MenuAction::RestartHub => {
            if crate::guard::supervised() {
                let _ = crate::guard::control(&hub.cfg.home, "restart", "", "local").await;
            } else {
                let _ = std::fs::write(
                    hub.cfg.home.join(crate::restarting::NEXT),
                    r#"{"reason":"restart"}"#,
                );
                let _ = tokio::task::spawn_blocking(crate::restarting::on_exit).await;
                std::process::exit(0);
            }
        }
        MenuAction::Quit => {
            perform_quit(hub, crate::guard::supervised(), crate::guard::STOP_TIMEOUT, || {
                crate::restarting::on_exit();
                std::process::exit(0);
            })
            .await;
        }
    }
}

/// Intentional full shutdown triggered from the OS tray / menu bar "Quit Backplane" action (#2617):
/// 1. Write `restart.next` (`{"reason":"stop"}`) so `restarting::announce()` reports a clean stop.
/// 2. If running in a `fresh.sh` dev home (`../.fresh`), mark `../.stopped` so the outside watchdog respects the quit.
/// 3. Notify connected clients (`tray.quit`) so desktop windows flush drafts and close cleanly.
/// 4. If supervised by the guard (`BACKPLANE_GUARD=1`), send a local `stop` request to the guard and wait briefly for
///    acknowledgment so the guard exits cleanly instead of respawning the hub.
/// 5. Run `finish` (on production: `restarting::on_exit()` — which removes the tray icon and stops managed Backplane
///    KiCad, SolidCraft, browser, and agent process groups — followed by process exit).
async fn perform_quit(
    hub: &Arc<Hub>,
    supervised: bool,
    stop_timeout: Duration,
    finish: impl FnOnce() + Send + 'static,
) -> bool {
    let _ = std::fs::write(
        hub.cfg.home.join(crate::restarting::NEXT),
        r#"{"reason":"stop"}"#,
    );
    if let Some(parent) = hub.cfg.home.parent() {
        if parent.join(".fresh").exists() {
            let _ = std::fs::write(parent.join(".stopped"), "");
        }
    }
    hub.push_all(&json!({"t":"tray.quit"}));
    let guard_acked = if supervised {
        crate::guard::request_stop_at(&hub.cfg.home, stop_timeout).await
    } else {
        false
    };
    let _ = tokio::task::spawn_blocking(finish).await;
    guard_acked
}

#[derive(Debug, PartialEq, Eq)]
enum OpenRoute {
    WarmDesktop(Vec<u64>),
    ColdLaunch,
}

/// Decide whether to warm-focus local desktop clients (`hub.desks.live`) or cold-launch GPUI.
/// Connected phones or non-desktop WS clients are never treated as desktop windows.
fn choose_open_route(hub: &Arc<Hub>) -> OpenRoute {
    let desks: Vec<u64> = hub.desks.live(hub).into_iter().map(|(cid, _)| cid).collect();
    if desks.is_empty() {
        OpenRoute::ColdLaunch
    } else {
        OpenRoute::WarmDesktop(desks)
    }
}

/// Focus an already-connected local GPUI desktop window (warm handoff via WS `tray.action`),
/// cold-launch `backplane-gpui` beside the hub binary with `--open-thread` / `--open-settings`,
/// or fall back to opening the local web UI URL in the default browser if no GPUI binary exists.
fn open_gpui(hub: &Arc<Hub>, action: &str, thread: Option<&str>) {
    let mut frame = json!({"t": "tray.action", "action": action});
    if let Some(th) = thread {
        frame["thread"] = json!(th);
    }

    match choose_open_route(hub) {
        OpenRoute::WarmDesktop(cids) => {
            for cid in cids {
                hub.push(cid, frame.clone());
            }
            return;
        }
        OpenRoute::ColdLaunch => {}
    }

    if let Some(bin) = find_gpui_binary() {
        let mut cmd = crate::proc::std_cmd(crate::proc::Kind::Local, &bin);
        if !hub.cfg.listen.is_empty() {
            cmd.arg("--url").arg(format!("http://{}", hub.cfg.listen));
        }
        let token_file = hub.cfg.home.join("token");
        if token_file.exists() {
            cmd.arg("--token-file").arg(&token_file);
        }
        match action {
            "thread" => {
                if let Some(th) = thread {
                    cmd.arg("--open-thread").arg(th);
                }
            }
            "settings" => {
                cmd.arg("--open-settings");
            }
            _ => {}
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if cmd.spawn().is_ok() {
            return;
        }
    }

    // Fallback: open the hub's local web URL in the system default browser so Open never silently no-ops.
    if !hub.cfg.listen.is_empty() {
        let url = format!("http://{}", hub.cfg.listen);
        open_in_browser(&url);
    }
}

fn find_gpui_binary() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("BACKPLANE_GPUI_BIN") {
        let pb = PathBuf::from(p.trim());
        if !pb.as_os_str().is_empty() && pb.exists() {
            return Some(pb);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = if cfg!(windows) { "backplane-gpui.exe" } else { "backplane-gpui" };
    let sibling = dir.join(name);
    if sibling.exists() {
        return Some(sibling);
    }
    None
}

fn open_in_browser(url: &str) {
    if let Ok(custom) = std::env::var("BACKPLANE_BROWSER_OPEN_BIN") {
        let p = custom.trim();
        if !p.is_empty() {
            let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, p);
            c.arg(url)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let _ = c.spawn();
            return;
        }
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, "open");
        c.arg(url);
        c
    };
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, "xdg-open");
        c.arg(url);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, "cmd");
        c.args(["/C", "start", "", url]);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = url;
        return;
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let _ = cmd.spawn();
}

/// `backplane-hub --dump-tray-icons DIR`: writes the exact PNG bytes shipped by the tray backends.
pub fn dump_icons_cli(dir: &str) -> i32 {
    if dir.trim().is_empty() {
        eprintln!("usage: backplane-hub --dump-tray-icons DIR");
        return 2;
    }
    match icons::dump_all(Path::new(dir)) {
        Ok(n) => {
            println!("wrote {n} tray icons to {dir}");
            0
        }
        Err(e) => {
            eprintln!("backplane-hub --dump-tray-icons: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hub::Cfg, presenter::Canned};

    #[test]
    fn cli_wants_tray_respects_no_tray_and_headless_flags() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(cli_wants_tray(&s(&["--home", "/tmp/x", "--port", "3799"])));
        assert!(!cli_wants_tray(&s(&["--home", "/tmp/x", "--port", "3799", "--no-tray"])));
        assert!(!cli_wants_tray(&s(&["--home", "/tmp/x", "--port", "3799", "--headless"])));
        assert!(!cli_wants_tray(&s(&["--render", "foo.step"])));
        assert!(!cli_wants_tray(&s(&["--dump-tray-icons", "/tmp/out"])));
    }

    #[tokio::test]
    async fn phone_only_connected_cold_launches_and_desktop_receives_warm_frame() {
        let home = crate::plat::tmp::dir("tray-route");
        let hub = Hub::start(
            Cfg {
                home: home.to_path_buf(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "127.0.0.1:0".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(Canned { reply: json!({}) }),
        )
        .await
        .unwrap();

        // Phone connected (attached WS client, no desk.look) -> must cold-launch, NEVER warm-push to phone!
        let mut phone_outbox = hub.attach(42);
        assert_eq!(choose_open_route(&hub), OpenRoute::ColdLaunch);
        assert!(phone_outbox.try_recv().is_err());

        // Desktop GPUI connected (registered in hub.desks) -> warm-pushes ONLY to the desktop client!
        let mut desk_outbox = hub.attach(99);
        hub.desks.say(99, "t1", false, now_ms() / 1000);
        assert_eq!(choose_open_route(&hub), OpenRoute::WarmDesktop(vec![99]));
        open_gpui(&hub, "thread", Some("t-needs-1"));

        match desk_outbox.try_recv().expect("desktop should receive tray.action") {
            crate::hub::Out::Value(v) => {
                assert_eq!(v["t"], "tray.action");
                assert_eq!(v["action"], "thread");
                assert_eq!(v["thread"], "t-needs-1");
            }
            _ => panic!("expected Value frame"),
        }
        assert!(phone_outbox.try_recv().is_err(), "phone must NOT receive desktop tray.action");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn tray_cache_hits_on_idle_and_non_sidebar_commits_and_invalidates_on_relevant_changes() {
        let mut st = crate::state::State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/work/p1","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":2}));

        let mut cache: Option<TrayCache> = None;
        assert!(!TrayCache::refresh(&mut cache, &st), "cold cache must miss");
        assert!(TrayCache::refresh(&mut cache, &st), "idle 5s tick must hit cache");

        // Non-sidebar events must NOT invalidate tray cache
        st.apply(&json!({"$":"SettingSet","key":"turn.live.t1","value":"thinking","at":3}));
        st.apply(&json!({"$":"SettingSet","key":"ui.theme","value":"dark","at":4}));
        assert!(TrayCache::refresh(&mut cache, &st), "non-sidebar settings must still hit tray cache");

        // Working state change MUST invalidate
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":5}));
        assert!(!TrayCache::refresh(&mut cache, &st), "TurnChanged must invalidate tray cache");
        assert_eq!(cache.as_ref().unwrap().summary.working_count, 1);
        assert!(TrayCache::refresh(&mut cache, &st), "subsequent idle tick must hit again");

        // tray.enabled setting MUST invalidate
        st.apply(&json!({"$":"SettingSet","key":SETTING_ENABLED,"value":"off","at":6}));
        assert!(!TrayCache::refresh(&mut cache, &st), "tray.enabled change must invalidate tray cache");
        assert!(!cache.as_ref().unwrap().summary.enabled);

        // Fresh State instance with different state_id MUST invalidate
        let st2 = crate::state::State::new();
        assert!(!TrayCache::refresh(&mut cache, &st2), "different state_id must invalidate tray cache");
        assert_eq!(cache.as_ref().unwrap().summary.working_count, 0);
        assert!(cache.as_ref().unwrap().summary.enabled);

        // Micro-bench cache hit cost
        let hit_iters = 10_000usize;
        let t0 = std::time::Instant::now();
        for _ in 0..hit_iters {
            assert!(TrayCache::refresh(&mut cache, &st2));
        }
        let hit_ms = t0.elapsed().as_secs_f64() * 1000.0 / hit_iters as f64;
        eprintln!("BENCH_TRAY_CACHE_HIT: {hit_ms:.6}ms ({:.1}ns/call)", hit_ms * 1_000_000.0);
    }

    #[tokio::test]
    async fn perform_quit_supervised_stops_guard_notifies_clients_and_marks_fresh_stopped() {
        let root = crate::plat::tmp::dir("tray-quit-sup");
        let home = root.join("home");
        let guard_dir = home.join("guard");
        std::fs::create_dir_all(&guard_dir).unwrap();
        std::fs::write(root.join(".fresh"), "").unwrap();

        let hub = Hub::start(
            Cfg {
                home: home.clone(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "127.0.0.1:0".into(),
                os: "macos".into(),
                arch: "arm64".into(),
            },
            Arc::new(Canned { reply: json!({}) }),
        )
        .await
        .unwrap();

        let mut desk_outbox = hub.attach(7);
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(guard_dir.join("lock"))
            .unwrap();
        lock.try_lock().unwrap();

        let g_bg = guard_dir.clone();
        let responder = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while std::time::Instant::now() < deadline {
                if let Ok(raw) = std::fs::read_to_string(g_bg.join("request")) {
                    let _ = std::fs::remove_file(g_bg.join("request"));
                    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(v["action"], "stop");
                    assert_eq!(v["from"], "local");
                    let id = v["id"].as_str().unwrap();
                    std::fs::write(
                        g_bg.join("status.json"),
                        json!({"state": "stopped", "lastRequest": {"id": id, "ok": true, "text": "stopping", "at": 1}}).to_string(),
                    )
                    .unwrap();
                    return true;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            false
        });

        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished_cb = finished.clone();
        let acked = perform_quit(&hub, true, Duration::from_secs(2), move || {
            finished_cb.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .await;

        assert!(acked, "supervised quit must acknowledge local stop request with guard");
        assert!(responder.join().unwrap(), "guard must have received stop request");
        assert!(finished.load(std::sync::atomic::Ordering::SeqCst), "finish callback must run");
        assert_eq!(
            std::fs::read_to_string(home.join(crate::restarting::NEXT)).unwrap(),
            r#"{"reason":"stop"}"#
        );
        assert!(root.join(".stopped").exists(), "fresh dev home must record .stopped on intentional quit");
        match desk_outbox.try_recv().expect("desktop client should receive tray.quit") {
            crate::hub::Out::Value(v) => assert_eq!(v["t"], "tray.quit"),
            _ => panic!("expected Value frame"),
        }
        drop(lock);
    }

    #[tokio::test]
    async fn perform_quit_unsupervised_skips_guard_and_still_runs_finish() {
        let home = crate::plat::tmp::dir("tray-quit-unsup");
        let hub = Hub::start(
            Cfg {
                home: home.to_path_buf(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "127.0.0.1:0".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(Canned { reply: json!({}) }),
        )
        .await
        .unwrap();

        let mut desk_outbox = hub.attach(8);
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished_cb = finished.clone();
        let acked = perform_quit(&hub, false, Duration::from_millis(200), move || {
            finished_cb.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .await;

        assert!(!acked);
        assert!(finished.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!home.join("guard").join("request").exists());
        assert_eq!(
            std::fs::read_to_string(home.join(crate::restarting::NEXT)).unwrap(),
            r#"{"reason":"stop"}"#
        );
        match desk_outbox.try_recv().expect("desktop client should receive tray.quit") {
            crate::hub::Out::Value(v) => assert_eq!(v["t"], "tray.quit"),
            _ => panic!("expected Value frame"),
        }
    }
}
