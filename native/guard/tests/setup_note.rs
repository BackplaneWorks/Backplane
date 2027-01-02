//! Windows' Setup over an older install, with a real guard and stand-in hubs: the new build is tried with a way back, and CURRENT names it only once it has proved itself.
#![cfg(unix)]

use serde_json::{json, Value};
use std::{fs, io::{Read, Write}, net::TcpListener, os::unix::fs::PermissionsExt, path::{Path, PathBuf}, process::{Child, Command, Stdio}, time::{Duration, Instant}};

const OLD: &str = "v0.17.6";
const NEW: &str = "v0.18.0-test.2";

/// The stand-in hub (this test binary, started by the shim `build` writes): `ok` answers, `die` ends at once; `busy` in the home is a running turn, `mute` no answer about turns.
#[test]
fn stand_in_hub() {
    let Ok(home) = std::env::var("BP_STAND_IN_HOME").map(PathBuf::from) else { return };
    if fs::read_to_string(PathBuf::from(std::env::var("BP_STAND_IN_DIR").unwrap()).join("mode")).unwrap() == "die" { std::process::exit(101) }
    let l = TcpListener::bind(("127.0.0.1", std::env::var("BP_STAND_IN_PORT").unwrap().parse::<u16>().unwrap())).unwrap();
    for s in l.incoming() {
        let Ok(mut s) = s else { continue }; let mut b = [0u8; 1024]; let n = s.read(&mut b).unwrap_or(0);
        let body = if String::from_utf8_lossy(&b[..n]).starts_with("GET /dev/turns") { json!({"running": u8::from(home.join("busy").exists()), "background": 0}) } else { json!({"status": "ok", "degraded": []}) }.to_string();
        let code = if home.join("mute").exists() && String::from_utf8_lossy(&b[..n]).starts_with("GET /dev/turns") { "503 Busy" } else { "200 OK" };
        let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    }
}

/// Held while a program file is written and while one is started: a child forked in between keeps the file open for writing, and it cannot run ("Text file busy").
static FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn start(mut c: Command) -> Child { let _l = FILES.lock().unwrap_or_else(|e| e.into_inner()); c.spawn().unwrap() }
fn ended(c: Command) -> bool { start(c).wait().unwrap().success() }

struct Rig { t: PathBuf, home: PathBuf, prefix: PathBuf, kids: Vec<Child> }
impl Drop for Rig {
    fn drop(&mut self) {
        let _ = start(self.cli(&["hub", "stop"])).wait();
        for k in &mut self.kids { let _ = k.kill(); let _ = k.wait(); }
        let _ = fs::remove_dir_all(&self.t);
    }
}
fn script(p: &Path, text: &str) { fs::write(p, text).unwrap(); fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap(); }
fn build(t: &Path, port: u16, id: &str, mode: &str) {
    let _l = FILES.lock().unwrap_or_else(|e| e.into_inner());
    let d = t.join("prefix/builds").join(id); fs::create_dir_all(&d).unwrap(); fs::write(d.join("mode"), mode).unwrap();
    let q = |p: &Path| format!("'{}'", p.display());
    script(&d.join("backplane-hub"), &format!("#!/bin/sh\nexec env BP_STAND_IN_HOME={} BP_STAND_IN_DIR={} BP_STAND_IN_PORT={port} {} stand_in_hub --exact --nocapture\n", q(&t.join("home")), q(&d), q(&std::env::current_exe().unwrap())));
    script(&d.join("backplane-gpui"), &format!("#!/bin/sh\necho {id} >> {}\n", q(&t.join("opened"))));
    fs::copy(env!("CARGO_BIN_EXE_backplane"), d.join("backplane")).unwrap();
}
/// 0.17.6 installed and proven, its guard running, with the person's data in the home; the new build laid out beside it as Setup does.
fn rig(tag: &str, mode: &str) -> Rig {
    let t = std::env::temp_dir().join(format!("bp-setup-note-{tag}-{}", std::process::id())); let (home, prefix) = (t.join("home"), t.join("prefix"));
    fs::create_dir_all(&home).unwrap(); fs::write(home.join("events.jsonl"), "the person's threads\n").unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    build(&t, port, OLD, "ok"); fs::write(prefix.join("CURRENT"), format!("{OLD}\n")).unwrap();
    { let _l = FILES.lock().unwrap_or_else(|e| e.into_inner()); fs::copy(env!("CARGO_BIN_EXE_backplane"), prefix.join("backplane")).unwrap(); }
    let mut r = Rig { t, home, prefix, kids: vec![] };
    let g = start(r.cli(&["hub", "run", "--port", &port.to_string(), "--host", "127.0.0.1", "--builds", r.prefix.to_str().unwrap()])); r.kids.push(g);
    r.proven(OLD);
    build(&r.t, port, NEW, mode);
    r
}
impl Rig {
    fn cli(&self, a: &[&str]) -> Command {
        let mut c = Command::new(self.prefix.join("backplane")); c.args(a);
        if a.len() > 1 { c.arg("--home").arg(&self.home); }
        c.env("HOME", &self.t).env("BACKPLANE_NO_SCOPE", "1").env("BACKPLANE_GUARD_PROBE", "1").env("BACKPLANE_GUARD_STABLE", "1").env("BACKPLANE_GUARD_PAUSE", "0").env("BACKPLANE_JANITOR", "0").env("PATH", "/usr/bin:/bin")
            .env_remove("BACKPLANE_HOME").env_remove("DBUS_SESSION_BUS_ADDRESS").env_remove("XDG_RUNTIME_DIR").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }
    fn note(&self, home: bool) {
        let d = self.prefix.join("app-update"); fs::create_dir_all(&d).unwrap();
        for f in ["next", "manual"] { fs::write(d.join(f), format!("{NEW}\n")).unwrap(); }
        if home { fs::write(d.join("start-home"), format!("{}\n", self.home.display())).unwrap(); }
    }
    fn noted(&self) -> bool { ["next", "manual", "start-home"].iter().any(|f| self.prefix.join("app-update").join(f).exists()) }
    fn current(&self) -> String { fs::read_to_string(self.prefix.join("CURRENT")).unwrap().trim().into() }
    fn status(&self) -> Value { fs::read_to_string(self.home.join("guard/status.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null) }
    fn until(&self, what: &str, f: impl Fn(&Value) -> bool) {
        let end = Instant::now() + Duration::from_secs(40);
        while !f(&self.status()) { assert!(Instant::now() < end, "never {what}: {}", self.status()); std::thread::sleep(Duration::from_millis(30)); }
    }
    fn proven(&self, b: &str) { self.until(&format!("proven on {b}"), |s| s["build"] == b && s["state"] == "running" && s["stable"] == true) }
    fn stop(&mut self) { assert!(ended(self.cli(&["hub", "stop"]))); for k in &mut self.kids { k.wait().unwrap(); } self.kids.clear(); }
    fn went_back(&self) { self.until("back on the old build", |s| s["bad"] == json!([NEW])); self.proven(OLD); self.until("CURRENT stays", |_| self.current() == OLD && !self.noted()); }
    fn moved(&self) { self.proven(NEW); self.until("CURRENT on the new build and the note settled", |_| self.current() == NEW && !self.noted()); }
    fn data_kept(&self) { assert_eq!(fs::read_to_string(self.home.join("events.jsonl")).unwrap(), "the person's threads\n"); }
}

#[test]
fn a_running_guard_is_asked_and_waits_for_a_running_turn() {
    let mut r = rig("ask", "ok"); r.note(false);
    fs::write(r.home.join("mute"), "").unwrap();
    let ask = start(r.cli(&["hub", "update", NEW, "--when-idle"])); r.kids.push(ask);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!((r.status()["build"].as_str(), r.current().as_str()), (Some(OLD), OLD), "a hub that does not say whether turns run is left alone");
    fs::write(r.home.join("busy"), "").unwrap(); fs::remove_file(r.home.join("mute")).unwrap();
    std::thread::sleep(Duration::from_secs(6));
    assert_eq!((r.status()["build"].as_str(), r.current().as_str()), (Some(OLD), OLD), "a running turn is not cut");
    fs::remove_file(r.home.join("busy")).unwrap();
    r.moved(); r.data_kept();
    let end = Instant::now() + Duration::from_secs(20); let ask = r.kids.last_mut().unwrap();
    while ask.try_wait().unwrap().is_none() { assert!(Instant::now() < end, "the asker never ended"); std::thread::sleep(Duration::from_millis(50)); }
}
#[test]
fn a_build_that_does_not_start_goes_back_under_a_running_guard() {
    let mut r = rig("ask-die", "die"); r.note(false);
    let ask = start(r.cli(&["hub", "update", NEW, "--when-idle"])); r.kids.push(ask);
    r.went_back(); r.data_kept();
}
#[test]
fn with_nothing_running_the_start_menu_starts_the_new_build_s_trial_before_the_old_app() {
    let mut r = rig("start", "ok"); r.stop(); r.note(true);
    assert!(ended(r.cli(&[])));
    assert_eq!(fs::read_to_string(r.t.join("opened")).unwrap().trim(), OLD, "the app opened is CURRENT's until the new build is proven");
    r.moved(); r.data_kept();
}
#[test]
fn with_nothing_running_a_build_that_does_not_start_goes_back() {
    let mut r = rig("start-die", "die"); r.stop(); r.note(true);
    assert!(ended(r.cli(&[])));
    r.went_back(); r.data_kept();
}
#[test]
fn without_a_note_or_with_another_install_s_home_no_guard_is_started() {
    let mut r = rig("none", "ok"); r.stop();
    assert!(ended(r.cli(&[]))); assert_eq!(r.status()["state"], "stopped", "an ordinary open leaves the hub to the app");
    r.note(true); let l = r.home.join("guard/launch.json"); let v: Value = serde_json::from_str(&fs::read_to_string(&l).unwrap()).unwrap();
    let other = r.t.join("other"); fs::create_dir_all(&other).unwrap();
    // another install's builds; a home copied from `other`; a home that is gone
    for (k, p) in [("builds", &other), ("home", &other), ("home", &r.t.join("gone"))] {
        let mut v = v.clone(); v[k] = json!(p); fs::write(&l, v.to_string()).unwrap();
        assert!(ended(r.cli(&[]))); std::thread::sleep(Duration::from_millis(500));
        assert_eq!(r.status()["state"], "stopped", "{k}"); assert!(!other.join("guard").exists() && !r.t.join("gone").exists(), "{k}"); assert_eq!(r.current(), OLD);
    }
    fs::write(&l, v.to_string()).unwrap();
}
#[test]
fn a_later_setup_s_note_outlives_the_build_being_proven() {
    let mut r = rig("later", "ok"); r.note(false);
    let ask = start(r.cli(&["hub", "update", NEW])); r.kids.push(ask);
    r.until("trying the new build", |s| s["build"] == NEW);
    let d = r.prefix.join("app-update"); for f in ["next", "manual"] { fs::write(d.join(f), "v0.18.0-test.3\n").unwrap(); }
    r.proven(NEW); r.until("CURRENT on the new build", |_| r.current() == NEW); std::thread::sleep(Duration::from_secs(2));
    for f in ["next", "manual"] { assert_eq!(fs::read_to_string(d.join(f)).unwrap().trim(), "v0.18.0-test.3"); }
}
#[test]
fn a_trial_cut_by_a_stop_is_still_a_trial_at_the_next_start() {
    for (tag, mode) in [("cut", "ok"), ("cut-die", "die")] {
        let mut r = rig(tag, mode); r.stop(); r.note(true);
        // what a guard stopped within the trial's minute leaves: its status names the new build, CURRENT the old one
        let mut s = r.status(); s["build"] = json!(NEW); fs::write(r.home.join("guard/status.json"), s.to_string()).unwrap();
        assert!(ended(r.cli(&[])));
        if mode == "ok" { r.moved() } else { r.went_back() }
        r.data_kept();
    }
}
#[test]
fn a_build_the_person_chose_is_not_moved_by_an_old_note() {
    let mut r = rig("chosen", "ok"); r.note(true);
    assert!(ended(r.cli(&["hub", "use", OLD]))); assert!(!r.noted());
    r.stop(); assert!(ended(r.cli(&["hub", "restart"]))); r.proven(OLD); assert_eq!(r.current(), OLD);
}
