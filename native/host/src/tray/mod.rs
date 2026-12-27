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
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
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
    let late = crate::guard::late_list();
    let (degraded, degraded_reason) = if degraded || late.is_empty() { (degraded, state::format_degraded_reason(&degraded_items)) } else { (true, format!("Still starting: {}", late.join(", "))) };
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
            // on its own: a person may take their time over a Desktop's question, and the tray goes on meanwhile
            let hub = hub.clone();
            tokio::spawn(async move {
                perform_quit(&hub, crate::guard::supervised(), crate::guard::STOP_TIMEOUT, || {
                    crate::restarting::on_exit();
                    std::process::exit(0);
                })
                .await;
            });
        }
    }
}

/// How long a client has to say that it needs an answer from the person before Backplane quits. A phone and a browser never do.
const ANSWER: Duration = Duration::from_secs(1);
/// The same for a Desktop, which either says so or closes. It may be busy and not read this for a while, with work in it that the question
/// is about. After this it is taken to hang.
const DESKTOP: Duration = Duration::from_secs(60);

/// The tray's Quit while Desktops may still have a question for the person: unsaved work, and whether to leave at all.
#[derive(Default)]
pub struct Quitting {
    /// one quit at a time
    on: AtomicBool,
    /// the clients told, and what each said (`tray.quit {asking}`): wait for it, or the person stays
    told: Mutex<HashMap<u64, Option<bool>>>,
    /// the clients that said they are Desktops (`desk.look`)
    desktops: Mutex<HashSet<u64>>,
}

impl Quitting {
    fn told(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Option<bool>>> {
        self.told.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn desktops(&self) -> std::sync::MutexGuard<'_, HashSet<u64>> {
        self.desktops.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn desktop(&self, client: u64) {
        self.desktops().insert(client);
    }
    pub fn forget(&self, client: u64) {
        self.desktops().remove(&client);
    }
    pub fn said(&self, client: u64, asking: bool) {
        if let Some(s) = self.told().get_mut(&client) {
            *s = Some(asking);
        }
    }
    /// Tells every client (`tray.quit`: a Desktop then closes). True once all that asked for time have gone; false when a person stays.
    async fn free(&self, hub: &Arc<Hub>) -> bool {
        *self.told() = hub.clients().into_iter().map(|c| (c, None)).collect();
        hub.push_all(&json!({"t":"tray.quit"}));
        let start = tokio::time::Instant::now();
        loop {
            {
                let mut told = self.told();
                told.retain(|c, _| hub.is_attached(*c));
                if told.values().any(|s| *s == Some(false)) {
                    return false;
                }
                let desktops = self.desktops();
                let late = |c: &u64| start.elapsed() >= if desktops.contains(c) { DESKTOP } else { ANSWER };
                if told.iter().all(|(c, s)| s.is_none() && late(c)) {
                    return true;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// Intentional full shutdown triggered from the OS tray / menu bar "Quit Backplane" action (#2617):
/// 1. Notify connected clients (`tray.quit`) so desktop windows flush drafts and close cleanly, and wait for one that asks its person about
///    unsaved work. If they stay, nothing below happens.
/// 2. Write `restart.next` (`{"reason":"stop"}`) so `restarting::announce()` reports a clean stop.
/// 3. If running in a `fresh.sh` dev home (`../.fresh`), mark `../.stopped` so the outside watchdog respects the quit.
/// 4. If supervised by the guard (`BACKPLANE_GUARD=1`), send a local `stop` request to the guard and wait briefly for
///    acknowledgment so the guard exits cleanly instead of respawning the hub.
/// 5. Run `finish` (on production: `restarting::on_exit()` — which removes the tray icon and stops managed Backplane
///    KiCad, SolidCraft, browser, and agent process groups — followed by process exit).
///
/// Whether the guard acknowledged; None when Backplane runs on: the person stayed, or a quit is already under way.
async fn perform_quit(
    hub: &Arc<Hub>,
    supervised: bool,
    stop_timeout: Duration,
    finish: impl FnOnce() + Send + 'static,
) -> Option<bool> {
    let quitting = &hub.desks.quitting;
    if quitting.on.swap(true, SeqCst) {
        return None;
    }
    if !quitting.free(hub).await {
        quitting.on.store(false, SeqCst);
        return None;
    }
    let _ = std::fs::write(
        hub.cfg.home.join(crate::restarting::NEXT),
        r#"{"reason":"stop"}"#,
    );
    if let Some(parent) = hub.cfg.home.parent() {
        if parent.join(".fresh").exists() {
            let _ = std::fs::write(parent.join(".stopped"), "");
        }
    }
    let guard_acked = if supervised {
        crate::guard::request_stop_at(&hub.cfg.home, stop_timeout).await
    } else {
        false
    };
    let _ = tokio::task::spawn_blocking(finish).await;
    Some(guard_acked)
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
    #[cfg(test)]
    {
        let _ = url;
        return;
    }
    #[cfg(not(test))]
    {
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

        assert_eq!(acked, Some(true), "supervised quit must acknowledge local stop request with guard");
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

        assert_eq!(acked, Some(false));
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

    /// A hub with one Desktop (7) and one phone (9), and a quit under way whose `finish` sets the flag.
    async fn quitting(name: &str) -> (Arc<Hub>, crate::plat::tmp::TempDir, crate::hub::Outbox, Arc<AtomicBool>, tokio::task::JoinHandle<Option<bool>>) {
        quitting_with(name, &[]).await
    }
    /// `looks`: the clients that said before what they are.
    async fn quitting_with(name: &str, looks: &[(u64, &str)]) -> (Arc<Hub>, crate::plat::tmp::TempDir, crate::hub::Outbox, Arc<AtomicBool>, tokio::task::JoinHandle<Option<bool>>) {
        let root = crate::plat::tmp::dir(name);
        let home = root.join("home");
        std::fs::create_dir_all(home.join("guard")).unwrap();
        std::fs::write(root.join(".fresh"), "").unwrap();
        let cfg = Cfg { home, version: "0.1.0-dev".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        crate::settings::alerts::start(&hub);
        let (mut desk, finished) = (hub.attach(7), Arc::new(AtomicBool::new(false)));
        std::mem::forget(hub.attach(9)); // it never answers
        for (client, kind) in looks {
            let who = crate::api::Caller { gen: String::new(), client: *client };
            hub.rpc_for("desk.look").unwrap().call(&hub, &who, &json!(1), "desk.look", &json!({"thread":"","focused":true,"kind":kind})).await;
        }
        let quit = tokio::spawn(quit(hub.clone(), finished.clone()));
        let told = tokio::time::timeout(Duration::from_secs(30), desk.recv()).await.unwrap();
        assert!(matches!(told, Some(crate::hub::Out::Value(v)) if v["t"] == "tray.quit"));
        (hub, root, desk, finished, quit)
    }
    async fn quit(hub: Arc<Hub>, finished: Arc<AtomicBool>) -> Option<bool> {
        perform_quit(&hub, true, Duration::from_millis(200), move || finished.store(true, SeqCst)).await
    }
    async fn say(hub: &Arc<Hub>, client: u64, asking: bool) {
        let who = crate::api::Caller { gen: String::new(), client };
        let r = hub.rpc_for("tray.quit").unwrap().call(hub, &who, &json!(1), "tray.quit", &json!({"asking":asking})).await;
        assert_eq!(r[0]["ok"], true, "{r:?}");
    }
    /// Nothing written, the guard not asked, the hub not ended.
    fn untouched(root: &Path, finished: &AtomicBool) -> bool {
        let home = root.join("home");
        !finished.load(SeqCst) && ![home.join(crate::restarting::NEXT), root.join(".stopped"), home.join("guard/request")].iter().any(|f| f.exists())
    }

    #[tokio::test]
    async fn quit_waits_for_a_desktop_that_asks_and_goes_on_when_it_leaves() {
        let (hub, root, _desk, finished, quit) = quitting("tray-quit-leaves").await;
        say(&hub, 7, true).await;
        tokio::time::sleep(ANSWER * 2).await;
        assert!(!quit.is_finished() && untouched(&root, &finished), "it waits for the answer, however long");
        hub.detach(7);
        assert!(quit.await.unwrap().is_some());
        assert!(finished.load(SeqCst) && root.join(".stopped").exists() && root.join("home").join(crate::restarting::NEXT).exists());
    }

    #[tokio::test]
    async fn quit_is_dropped_when_the_person_stays_and_can_be_asked_for_again() {
        let (hub, root, mut desk, finished, first) = quitting("tray-quit-stays").await;
        say(&hub, 7, true).await;
        assert_eq!(quit(hub.clone(), finished.clone()).await, None, "a second Quit while the question is up starts nothing");
        assert!(desk.try_recv().is_err(), "nor asks again");
        say(&hub, 7, false).await;
        assert_eq!(first.await.unwrap(), None);
        tokio::time::sleep(ANSWER * 2).await;
        assert!(untouched(&root, &finished) && hub.is_attached(7), "Backplane runs on as before");
        let again = tokio::spawn(quit(hub.clone(), finished.clone()));
        tokio::time::timeout(Duration::from_secs(30), desk.recv()).await.unwrap().unwrap();
        hub.detach(7);
        assert!(again.await.unwrap().is_some() && finished.load(SeqCst), "the next Quit quits");
    }

    /// Its window is busy: it is a Desktop, but has not read of the quit.
    #[tokio::test]
    async fn quit_waits_longer_for_a_desktop_that_has_not_answered_yet() {
        let (hub, root, _desk, finished, quit) = quitting_with("tray-quit-busy", &[(7, "desktop"), (9, "mobile")]).await;
        tokio::time::sleep(ANSWER * 3).await;
        assert!(!quit.is_finished() && untouched(&root, &finished), "the quit waits for it");
        say(&hub, 7, true).await;
        say(&hub, 7, false).await;
        assert_eq!(quit.await.unwrap(), None, "and the person can still stay");
        assert!(untouched(&root, &finished));
    }

    #[tokio::test]
    async fn quit_does_not_wait_for_clients_that_say_nothing() {
        let (hub, _root, _desk, finished, quit) = quitting("tray-quit-silent").await;
        assert!(tokio::time::timeout(Duration::from_secs(60), quit).await.unwrap().unwrap().is_some());
        assert!(finished.load(SeqCst) && hub.is_attached(7));
    }
}
