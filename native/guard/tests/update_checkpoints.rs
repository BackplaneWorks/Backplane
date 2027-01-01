//! What an update does to `<home>/ckpt/`, with a real guard and stand-in hubs: which checkpoints each start finds is what decides between a second and minutes on a big log.
#![cfg(unix)]

use serde_json::{json, Value};
use std::{fs, io::{Read, Write}, net::TcpListener, os::unix::fs::PermissionsExt, path::{Path, PathBuf}, process::{Child, Command, Stdio}, time::{Duration, Instant}};

/// The stand-in hub (this test binary, started by the shim `build` writes): notes what it finds in ckpt/, writes its own over it as a real hub does (beside, renamed), then does as its
/// build's `mode` file says: `ok`, `die` (ends at once), `lost` (comes up without bots).
#[test]
fn stand_in_hub() {
    let Ok(home) = std::env::var("BP_STAND_IN_HOME").map(PathBuf::from) else { return };
    let (build, dir) = (std::env::var("BACKPLANE_BUILD").unwrap(), PathBuf::from(std::env::var("BP_STAND_IN_DIR").unwrap()));
    let c = home.join("ckpt");
    let found = ["agents.json", "agents_st.bin"].map(|n| fs::read_to_string(c.join(n)).unwrap_or_else(|_| "none".into())).join("+");
    let mut f = fs::OpenOptions::new().create(true).append(true).open(home.join("found.log")).unwrap();
    writeln!(f, "{build} found {found}").unwrap();
    fs::create_dir_all(&c).unwrap();
    for n in ["agents.json", "agents_st.bin"] { let t = c.join(format!("{n}.tmp")); fs::write(&t, &build).unwrap(); fs::rename(&t, c.join(n)).unwrap(); }
    let mode = fs::read_to_string(dir.join("mode")).unwrap();
    if mode == "die" { std::process::exit(101) }
    let l = TcpListener::bind(("127.0.0.1", std::env::var("BP_STAND_IN_PORT").unwrap().parse::<u16>().unwrap())).unwrap();
    let body = if mode == "lost" { r#"{"status":"degraded","degraded":["bots"]}"# } else { r#"{"status":"ok","degraded":[]}"# };
    for s in l.incoming() { let Ok(mut s) = s else { continue }; let _ = s.read(&mut [0u8; 1024]); let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()); }
}

struct Rig { t: PathBuf, home: PathBuf, port: u16, guard: Child }
impl Drop for Rig {
    fn drop(&mut self) {
        unsafe { libc::kill(self.guard.id() as i32, libc::SIGTERM); } // it ends its hub, then itself
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end && matches!(self.guard.try_wait(), Ok(None)) { std::thread::sleep(Duration::from_millis(20)); }
        let _ = self.guard.kill(); let _ = self.guard.wait(); let _ = fs::remove_dir_all(&self.t);
    }
}
fn build(t: &Path, port: u16, id: &str, mode: &str) {
    let d = t.join("builds/builds").join(id); fs::create_dir_all(&d).unwrap(); fs::write(d.join("mode"), mode).unwrap();
    let exe = d.join("backplane-hub"); let q = |p: &Path| format!("'{}'", p.display());
    fs::write(&exe, format!("#!/bin/sh\nexec env BP_STAND_IN_HOME={} BP_STAND_IN_DIR={} BP_STAND_IN_PORT={port} {} stand_in_hub --exact --nocapture\n", q(&t.join("home")), q(&d), q(&std::env::current_exe().unwrap()))).unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
}
/// A guard whose build `a` has started cleanly, and `b` beside it.
fn rig(tag: &str, b: &str) -> Rig {
    let t = std::env::temp_dir().join(format!("bp-guard-upd-{tag}-{}", std::process::id())); let home = t.join("home");
    fs::create_dir_all(&home).unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    build(&t, port, "a", "ok"); build(&t, port, "b", b);
    let log = fs::File::create(t.join("guard.log")).unwrap();
    let guard = Command::new(env!("CARGO_BIN_EXE_backplane")).args(["hub", "run", "--port", &port.to_string(), "--build", "a", "--home"]).arg(&home).arg("--builds").arg(t.join("builds")).arg("--log").arg(t.join("hub.log"))
        .env("BACKPLANE_GUARD_PROBE", "1").env("BACKPLANE_GUARD_STABLE", "1").env("BACKPLANE_GUARD_PAUSE", "0").env("BACKPLANE_JANITOR", "0").env("PATH", "/usr/bin:/bin").env_remove("DBUS_SESSION_BUS_ADDRESS").env_remove("XDG_RUNTIME_DIR")
        .stdin(Stdio::null()).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap();
    let r = Rig { t, home, port, guard }; r.proven("a"); r
}
impl Rig {
    fn status(&self) -> Value { fs::read_to_string(self.home.join("guard/status.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null) }
    fn until(&self, what: &str, f: impl Fn(&Value) -> bool) {
        let end = Instant::now() + Duration::from_secs(40);
        while !f(&self.status()) { assert!(Instant::now() < end, "never {what}: {}\n{}", self.status(), fs::read_to_string(self.t.join("guard.log")).unwrap_or_default()); std::thread::sleep(Duration::from_millis(30)); }
    }
    /// Proven, and by a hub of that build: the status names the build asked for a moment before the hub before it is ended.
    fn proven(&self, b: &str) { self.until(&format!("proven on {b}"), |s| self.found().last().map_or(false, |l| l.starts_with(&format!("{b} "))) && s["build"] == b && s["state"] == "running" && s["stable"] == true) }
    fn ask(&self, action: &str, build: &str) {
        let g = self.home.join("guard"); let t = g.join(".ask");
        fs::write(&t, json!({"id": "t", "action": action, "build": build, "from": "local"}).to_string()).unwrap(); fs::rename(&t, g.join("request")).unwrap();
    }
    fn found(&self) -> Vec<String> { fs::read_to_string(self.home.join("found.log")).unwrap_or_default().lines().map(str::to_string).collect() }
    fn kept(&self) -> bool { self.home.join("guard/ckpt-before-update").exists() }
    fn aside(&self) -> Vec<String> { let mut v: Vec<String> = fs::read_dir(self.home.join("quarantine")).into_iter().flatten().flatten().map(|e| fs::read_to_string(e.path().join("agents.json")).unwrap_or_default()).collect(); v.sort(); v }
}

#[test]
fn an_update_starts_on_the_checkpoints_of_the_build_before() {
    let r = rig("keeps", "ok");
    r.ask("update", "b"); r.proven("b");
    assert_eq!(r.found(), ["a found none+none", "b found a+a"]);
    assert!(r.aside().is_empty(), "nothing went aside"); assert!(!r.kept(), "a proven update needs no way back");
}
#[test]
fn an_update_that_fails_gives_the_build_before_its_own_checkpoints_back() {
    for mode in ["die", "lost"] {
        let r = rig(mode, mode);
        r.ask("update", "b"); r.until("back on a", |s| s["bad"] == json!(["b"])); r.proven("a");
        assert_eq!(r.found(), ["a found none+none", "b found a+a", "a found a+a"], "{mode}: not what the failed build wrote, and not nothing");
        assert_eq!(r.aside(), ["b"], "{mode}: what the failed build wrote is set aside"); assert!(!r.kept());
    }
}
#[test]
fn an_update_with_no_room_for_the_links_still_keeps_the_checkpoints() {
    let r = rig("noroom", "die");
    fs::write(r.home.join("guard/ckpt-before-update"), "in the way").unwrap(); // mkdir fails, as on a full disk
    r.ask("update", "b"); r.until("back on a", |s| s["bad"] == json!(["b"])); r.proven("a");
    assert_eq!(r.found(), ["a found none+none", "b found a+a", "a found none+none"], "the update still starts warm; going back folds the log");
}
#[test]
fn use_rollback_and_an_update_from_an_unproven_build_still_set_the_checkpoints_aside() {
    let r = rig("aside", "ok");
    r.ask("use", "b"); r.proven("b"); assert_eq!(r.found().last().unwrap(), "b found none+none");
    r.ask("rollback", ""); r.proven("a"); assert_eq!(r.found().last().unwrap(), "a found none+none");
    build(&r.t, r.port, "c", "ok"); fs::write(r.home.join("guard/good"), "").unwrap(); // `a` is no longer known to start here
    r.ask("update", "c"); r.proven("c"); assert_eq!(r.found().last().unwrap(), "c found none+none");
}
/// CURRENT names the build whose app opens, and a running window moves to it: after a way back it is the build gone back to, not the one left.
#[test]
fn after_a_way_back_the_app_is_the_build_the_hub_runs() {
    let r = rig("current", "ok"); let now = || fs::read_to_string(r.t.join("builds/CURRENT")).unwrap_or_default().trim().to_string();
    let named = |b: &str| { let end = Instant::now() + Duration::from_secs(5); while now() != b && Instant::now() < end { std::thread::sleep(Duration::from_millis(30)); } now() };
    r.ask("update", "b"); r.proven("b"); assert_eq!(named("b"), "b", "a proven update");
    r.ask("rollback", ""); r.proven("a"); assert_eq!(named("a"), "a", "rolled back by hand");
    r.ask("use", "b"); r.proven("b"); assert_eq!(named("b"), "b", "`hub use`");
}

#[test]
fn a_proven_update_retries_current_without_restarting() {
    let r = rig("retry-current", "ok");
    let current = r.t.join("builds/CURRENT");
    fs::create_dir(&current).unwrap();
    r.ask("update", "b");
    r.proven("b");
    let pid = r.status()["hubPid"].clone();
    let warnings = || fs::read_to_string(r.t.join("guard.log")).unwrap().matches("Will retry").count();
    assert_eq!(warnings(), 1);
    std::thread::sleep(Duration::from_millis(1500)); // leave it blocked through another probe
    fs::remove_dir(&current).unwrap();
    r.until("CURRENT names b", |_| fs::read_to_string(&current).is_ok_and(|s| s.trim() == "b"));
    assert_eq!(warnings(), 1);
    assert_eq!(r.status()["hubPid"], pid);
    assert_eq!(r.found(), ["a found none+none", "b found a+a"]);
}
