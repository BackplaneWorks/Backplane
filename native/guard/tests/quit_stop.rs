//! End-to-end guard supervision tests for intentional tray Quit vs unexpected hub crash (#2617).
#![cfg(unix)]

use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static SEQ: AtomicU64 = AtomicU64::new(0);
static HELPER_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn helper_on_term(_sig: libc::c_int) {
    HELPER_STOP.store(true, Ordering::SeqCst);
}

/// Self-exec fake `backplane-hub` process (no `python3` or external runtime dependency).
/// Runs only when `BP_FAKE_HUB_HELPER=1` is set by the `backplane-hub` shim script.
#[test]
fn fake_hub_helper() {
    if std::env::var_os("BP_FAKE_HUB_HELPER").is_none() {
        return;
    }
    let home = PathBuf::from(std::env::var("BP_FAKE_HUB_HOME").expect("BP_FAKE_HUB_HOME"));
    let port: u16 = std::env::var("BP_FAKE_HUB_PORT").expect("BP_FAKE_HUB_PORT").parse().unwrap();

    unsafe {
        libc::signal(libc::SIGTERM, helper_on_term as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGINT, helper_on_term as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }

    {
        let mut f = fs::OpenOptions::new().create(true).append(true).open(home.join("starts.log")).unwrap();
        let _ = writeln!(f, "{}", std::process::id());
    }

    let mut kicad = Command::new("sleep")
        .arg("60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn fake kicad");
    let _ = fs::write(home.join("kicad.pid"), format!("{}\n", kicad.id()));

    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind fake hub port");
    listener.set_nonblocking(true).unwrap();

    let cleanup_kicad = |k: &mut Child| {
        if k.try_wait().ok().flatten().is_none() {
            unsafe { libc::kill(k.id() as i32, libc::SIGTERM); }
            let end = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < end {
                if k.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = k.kill();
            let _ = k.wait();
        }
    };

    let trigger = home.join("trigger-self-quit");
    while !HELPER_STOP.load(Ordering::SeqCst) {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = r#"{"status":"ok","control":1,"degraded":[]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
        if trigger.exists() {
            let _ = fs::remove_file(&trigger);
            let gdir = home.join("guard");
            let _ = fs::create_dir_all(&gdir);
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
            let tmp = gdir.join(".request.race-quit");
            let body = json!({"id": "race-quit", "action": "stop", "build": "", "from": "local", "at": now}).to_string();
            let _ = fs::write(&tmp, body);
            let _ = fs::rename(&tmp, gdir.join("request"));
            cleanup_kicad(&mut kicad);
            drop(listener);
            std::process::exit(0);
        }
        std::thread::sleep(Duration::from_millis(15));
    }

    cleanup_kicad(&mut kicad);
    drop(listener);
    std::process::exit(143);
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("bp-guard-quit-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path { &self.0 }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ChildGuard(Option<Child>);
impl ChildGuard {
    fn new(c: Child) -> Self { Self(Some(c)) }
    fn as_mut(&mut self) -> Option<&mut Child> { self.0.as_mut() }
    fn wait_exit(&mut self, timeout: Duration) -> Option<std::process::ExitStatus> {
        let deadline = Instant::now() + timeout;
        let c = self.0.as_mut()?;
        while Instant::now() < deadline {
            if let Ok(Some(st)) = c.try_wait() {
                self.0 = None;
                return Some(st);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let pid = c.id();
            unsafe { libc::kill(pid as i32, libc::SIGTERM); }
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = c.try_wait() { return; }
                std::thread::sleep(Duration::from_millis(25));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn pid_alive(pid: u32) -> bool {
    pid > 1 && unsafe { libc::kill(pid as i32, 0) } == 0
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() { return true; }
        std::thread::sleep(Duration::from_millis(30));
    }
    false
}

fn read_status(home: &Path) -> Value {
    fs::read_to_string(home.join("guard").join("status.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

fn write_local_stop_request(home: &Path, id: &str) {
    let g = home.join("guard");
    fs::create_dir_all(&g).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let tmp = g.join(format!(".request.{id}"));
    let body = json!({"id": id, "action": "stop", "build": "", "from": "local", "at": now}).to_string();
    fs::write(&tmp, body).unwrap();
    fs::rename(&tmp, g.join("request")).unwrap();
}

/// Write a tiny POSIX `sh` shim for `backplane-hub` that execs `fake_hub_helper` in this test binary.
fn write_fake_hub(bin_dir: &Path, home: &Path, port: u16) {
    fs::create_dir_all(bin_dir).unwrap();
    let test_exe = std::env::current_exe().unwrap();
    let sq = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let script = format!(
        "#!/bin/sh\nexec env BP_FAKE_HUB_HELPER=1 BP_FAKE_HUB_HOME={} BP_FAKE_HUB_PORT={} {} fake_hub_helper --exact --nocapture\n",
        sq(&home.to_string_lossy()),
        port,
        sq(&test_exe.to_string_lossy()),
    );
    let exe = bin_dir.join("backplane-hub");
    fs::write(&exe, script).unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
}

fn spawn_guard(home: &Path, bin_dir: &Path, port: u16) -> ChildGuard {
    let guard_bin = env!("CARGO_BIN_EXE_backplane");
    let log_path = home.join("guard.log");
    let log = fs::OpenOptions::new().create(true).append(true).open(&log_path).unwrap();
    let c = Command::new(guard_bin)
        .args([
            "hub",
            "run",
            "--home",
            home.to_str().unwrap(),
            "--port",
            &port.to_string(),
            "--host",
            "127.0.0.1",
            "--bin",
            bin_dir.to_str().unwrap(),
            "--log",
            home.join("hub.log").to_str().unwrap(),
        ])
        .env("BACKPLANE_GUARD_PROBE", "1")
        .env("BACKPLANE_GUARD_STABLE", "60")
        .env("BACKPLANE_GUARD_PAUSE", "1")
        .env("BACKPLANE_JANITOR", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .expect("spawn backplane guard");
    ChildGuard::new(c)
}

fn logs(home: &Path) -> String {
    let g = fs::read_to_string(home.join("guard.log")).unwrap_or_default();
    let h = fs::read_to_string(home.join("hub.log")).unwrap_or_default();
    format!("guard.log:\n{g}\nhub.log:\n{h}")
}

#[test]
fn intentional_quit_stops_guard_hub_and_kicad_without_respawn() {
    let tmp = TempDir::new("clean-stop");
    let home = tmp.path().join("home");
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&home).unwrap();
    let port = free_port();
    write_fake_hub(&bin, &home, port);

    let mut guard = spawn_guard(&home, &bin, port);

    assert!(
        wait_until(Duration::from_secs(10), || {
            let st = read_status(&home);
            st["state"] == "running" && st["hubPid"].as_u64().unwrap_or(0) > 0 && home.join("kicad.pid").exists()
        }),
        "guard did not bring fake hub to running state: {} ({})",
        read_status(&home),
        logs(&home)
    );
    let hub_pid = read_status(&home)["hubPid"].as_u64().unwrap() as u32;
    let kicad_pid: u32 = fs::read_to_string(home.join("kicad.pid")).unwrap().trim().parse().unwrap();
    assert!(pid_alive(hub_pid), "hub must be alive before quit");
    assert!(pid_alive(kicad_pid), "managed KiCad child must be alive before quit");

    // Simulate tray Quit Backplane sending local `stop` request to the guard.
    write_local_stop_request(&home, "tray-quit-1");

    let status = guard.wait_exit(Duration::from_secs(10)).expect("guard must exit cleanly after local stop");
    assert!(status.success(), "guard should exit 0 on intentional stop, got {status:?}");

    assert!(wait_until(Duration::from_secs(3), || !pid_alive(hub_pid)), "hub must be stopped");
    assert!(wait_until(Duration::from_secs(3), || !pid_alive(kicad_pid)), "managed KiCad must be stopped");

    std::thread::sleep(Duration::from_millis(300));
    let starts: Vec<String> = fs::read_to_string(home.join("starts.log"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(starts.len(), 1, "guard must NOT respawn hub after intentional Quit: starts={starts:?}");
    let final_st = read_status(&home);
    assert_eq!(final_st["state"], "stopped");
    assert_eq!(final_st["lastRequest"]["id"], "tray-quit-1");
    assert_eq!(final_st["lastRequest"]["ok"], true);
}

#[test]
fn hub_exiting_immediately_after_writing_stop_request_still_stops_guard() {
    let tmp = TempDir::new("race-stop");
    let home = tmp.path().join("home");
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&home).unwrap();
    let port = free_port();
    write_fake_hub(&bin, &home, port);

    let mut guard = spawn_guard(&home, &bin, port);

    assert!(
        wait_until(Duration::from_secs(10), || {
            let st = read_status(&home);
            st["state"] == "running" && st["hubPid"].as_u64().unwrap_or(0) > 0 && home.join("kicad.pid").exists()
        }),
        "guard did not bring fake hub to running state: {} ({})",
        read_status(&home),
        logs(&home)
    );
    let kicad_pid: u32 = fs::read_to_string(home.join("kicad.pid")).unwrap().trim().parse().unwrap();

    // Ask fake hub to write `guard/request` (`action: stop, from: local`) and exit 0 IMMEDIATELY
    // without waiting for the guard's 200ms poll loop.
    fs::write(home.join("trigger-self-quit"), "1").unwrap();

    let status = guard.wait_exit(Duration::from_secs(10)).expect("guard must exit even when hub exits before next poll");
    assert!(status.success(), "guard should exit 0, got {status:?}");
    assert!(wait_until(Duration::from_secs(3), || !pid_alive(kicad_pid)), "managed KiCad must be stopped");

    let starts: Vec<String> = fs::read_to_string(home.join("starts.log"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(starts.len(), 1, "guard must NOT respawn hub when stop request raced child exit: starts={starts:?}");
    assert_eq!(read_status(&home)["state"], "stopped");
}

#[test]
fn unexpected_crash_without_stop_request_still_respawns_hub() {
    let tmp = TempDir::new("crash-respawn");
    let home = tmp.path().join("home");
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&home).unwrap();
    let port = free_port();
    write_fake_hub(&bin, &home, port);

    let mut guard = spawn_guard(&home, &bin, port);

    assert!(
        wait_until(Duration::from_secs(10), || {
            let st = read_status(&home);
            st["state"] == "running" && st["hubPid"].as_u64().unwrap_or(0) > 0
        }),
        "guard did not bring fake hub to running state: {} ({})",
        read_status(&home),
        logs(&home)
    );
    let first_pid = read_status(&home)["hubPid"].as_u64().unwrap() as u32;
    let first_kicad: u32 = fs::read_to_string(home.join("kicad.pid")).unwrap().trim().parse().unwrap();

    // Simulate an unexpected crash (SIGKILL, no stop request).
    unsafe { libc::kill(first_pid as i32, libc::SIGKILL); }
    // Clean up the orphaned sleep child from the SIGKILLed fake hub so tests leave zero stragglers.
    unsafe { libc::kill(first_kicad as i32, libc::SIGKILL); }

    assert!(
        wait_until(Duration::from_secs(10), || {
            let st = read_status(&home);
            st["state"] == "running" && st["hubPid"].as_u64().unwrap_or(0) as u32 != first_pid && st["hubPid"].as_u64().unwrap_or(0) > 0
        }),
        "guard must respawn hub after unexpected crash: {} ({})",
        read_status(&home),
        logs(&home)
    );
    let starts: Vec<String> = fs::read_to_string(home.join("starts.log"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert!(starts.len() >= 2, "expected respawned hub after crash, starts={starts:?}");

    // Cleanly stop the guard via local stop request.
    write_local_stop_request(&home, "cleanup-stop");
    let status = guard.wait_exit(Duration::from_secs(10)).expect("guard cleanup stop");
    assert!(status.success());
}

#[test]
fn stale_stop_request_left_before_guard_start_does_not_abort_new_guard() {
    let tmp = TempDir::new("stale-req");
    let home = tmp.path().join("home");
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&home).unwrap();
    let port = free_port();
    write_fake_hub(&bin, &home, port);

    // Pre-populate a stale local stop request before any guard is running.
    write_local_stop_request(&home, "stale-old-stop");

    let mut guard = spawn_guard(&home, &bin, port);

    assert!(
        wait_until(Duration::from_secs(10), || {
            let st = read_status(&home);
            st["state"] == "running" && st["hubPid"].as_u64().unwrap_or(0) > 0
        }),
        "new guard must ignore/remove stale stop request and start hub: {} ({})",
        read_status(&home),
        logs(&home)
    );
    assert!(guard.as_mut().unwrap().try_wait().unwrap().is_none(), "guard must stay running");

    write_local_stop_request(&home, "cleanup-stale-test");
    let status = guard.wait_exit(Duration::from_secs(10)).expect("guard cleanup stop");
    assert!(status.success());
}
