//! `backplane hub ...`: one command to look after a hub, the same on Windows, Linux and macOS.
#[macro_use] #[path = "../../logline.rs"] mod logline;
#[path = "../../build_version.rs"] mod build_version;
#[allow(dead_code)] mod appkeep; // shared with the desktop app (native/gpui), which uses all of it
mod cloud; mod http; mod keep; mod pair; mod plan; mod run; mod store; mod sys;
#[path = "../../host/src/scopeprobe.rs"] mod scopeprobe; // what systemd-run --user --scope takes here, shared with the hub
// The hub's updater, compiled in by path (as scopeprobe is), for `backplane builds keep`: the same trust rules, not a copy of them. run.rs reaches
// rel.rs as `super::rel`, so both sit at the top here.
#[allow(dead_code)] #[path = "../../host/src/update/rel.rs"] mod rel;
use appkeep::pid_alive as alive; // for the updater's part.rs
#[allow(dead_code)] #[path = "../../host/src/update/run.rs"] mod upd_run;
/// What the hub's updater asks of its `plat` (run.rs: file modes and links; its tests: temp folders).
#[allow(unused_imports)] mod plat {
    pub mod fs {
        #[cfg(unix)] pub use std::os::unix::fs::{symlink, PermissionsExt};
        #[allow(dead_code)]
        pub fn file_nlink(p: &std::path::Path) -> std::io::Result<u64> { crate::sys::file_nlink(p) }
    }
    #[cfg(test)] pub(crate) use crate::tmp;
}
#[cfg(test)] mod tmp;
#[cfg(all(test, unix))] mod scripts;
use serde_json::{json, Value};
use std::{fs::{self, File}, path::PathBuf, process::{Command, Stdio}, time::Duration};
use store::{Dir, now};

const USAGE: &str = "usage: backplane                            the desktop app of the build that runs
       backplane open [--home DIR]          open the desktop app (via the running guard when one runs)
       backplane --headless [--home DIR] [--port N] [--foreground]   the hub alone, for phones and other computers, in the background
       backplane pair [--machine | --join ADDRESS CODE | --requests | --approve ID | --deny ID]   pair a device or a machine (backplane pair --help)
       backplane cloud login | status | logout | connect | link | unlink   sign in to Backplane's cloud service, reach your remote hub, link this one (backplane cloud --help)
       backplane hub status                 what the hub is doing, what failed last
       backplane hub restart [--now]          restart it (--now: cut running turns; they carry on after)
       backplane hub safe [--now]             restart with agents, routines and bots paused
       backplane hub normal [--now]           restart out of safe mode
       backplane hub rollback [--now]         mark this build bad, go back to the last good one
       backplane hub use BUILD [--now]        run this build; takes its bad mark off
       backplane hub update BUILD [--when-idle]  run this build on probation; one failure goes back (--when-idle: wait for running turns)
       backplane hub stop                     stop the hub and its guard (only at the machine)
       backplane hub log                      where the logs are, and the last incidents
       backplane hub run --home DIR --port N [--host A] [--builds DIR] [--build ID | --bin DIR] [--log F] [--pidfile F] [--safe] [--default] [-- HUB ARGS]
       backplane builds keep --builds PREFIX --running TAG [--channel C]   stage the newest release for the desktop app where no guard runs (it starts this)
Which hub: --home DIR, else $BACKPLANE_HOME, else the one started with --default.
Another machine: --url http://HOST:PORT --token-file F (restart, safe, normal, rollback, status).
";

struct Cli { home: Option<PathBuf>, url: String, token_file: Option<PathBuf>, now: bool, when_idle: bool, json: bool, words: Vec<String> }

fn value(a: &[String], i: &mut usize) -> String { *i += 1; a.get(*i).cloned().unwrap_or_else(|| { eprint!("{USAGE}"); std::process::exit(2) }) }

fn run_opts(a: &[String]) -> run::Opts {
    let mut o = run::Opts { home: PathBuf::new(), port: 0, host: "127.0.0.1".into(), builds: None, build: String::new(), log: None, pidfile: None, mem: String::new(), safe: false, default_home: false, hub_args: vec![] };
    let mut i = 0;
    while i < a.len() {
        match a[i].as_str() {
            "--home" => o.home = value(a, &mut i).into(), "--port" => o.port = value(a, &mut i).parse().unwrap_or(0), "--host" => o.host = value(a, &mut i),
            "--builds" => o.builds = Some(value(a, &mut i).into()), "--build" => o.build = value(a, &mut i), "--bin" => { o.build = value(a, &mut i); }
            "--log" => o.log = Some(value(a, &mut i).into()), "--pidfile" => o.pidfile = Some(value(a, &mut i).into()), "--mem" => o.mem = value(a, &mut i),
            "--safe" => o.safe = true, "--default" => o.default_home = true,
            "--" => { o.hub_args = a[i + 1..].to_vec(); break }
            "-h" | "--help" => { print!("{USAGE}"); std::process::exit(0) }
            _ => { eprint!("{USAGE}"); std::process::exit(2) }
        }
        i += 1;
    }
    if o.home.as_os_str().is_empty() || o.port == 0 { eprint!("{USAGE}"); std::process::exit(2) }
    o
}

fn home_of(c: &Cli) -> Option<PathBuf> {
    c.home.clone().or_else(|| std::env::var_os("BACKPLANE_HOME").map(PathBuf::from)).or_else(|| store::pointer().and_then(|p| fs::read_to_string(p).ok()).map(|s| PathBuf::from(s.trim())))
}
fn guard_up(d: &Dir) -> bool { File::open(d.path("lock")).map_or(false, |f| match f.try_lock() { Ok(()) => { let _ = f.unlock(); false } Err(_) => true }) }

/// Whether a saved `launch.json` env entry should be applied when restarting a stopped guard.
/// `BACKPLANE_PREFIX` acts as a fallback only when the caller did not supply a non-empty override.
fn should_apply_saved_env(key: &str, caller_has_nonempty: impl Fn(&str) -> bool) -> bool {
    if key.eq_ignore_ascii_case("BACKPLANE_PREFIX") {
        return !caller_has_nonempty(key);
    }
    true
}

/// `backplane hub restart` when no guard runs: start one again from what the last one left, away from this terminal.
fn start_guard(d: &Dir, safe: bool) -> Result<(), String> {
    let l = d.json("launch.json");
    if l.is_null() { return Err("this hub was not started under a guard: start it once with `backplane hub run`".into()) }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let s = |k: &str| l[k].as_str().unwrap_or("").to_string();
    let mut args: Vec<String> = vec!["hub".into(), "run".into(), "--home".into(), s("home"), "--port".into(), l["port"].to_string(), "--host".into(), s("host")];
    for (k, f) in [("builds", "--builds"), ("log", "--log"), ("pidfile", "--pidfile")] { if !s(k).is_empty() { args.push(f.into()); args.push(s(k)); } }
    let st = d.json("status.json"); if let Some(b) = st["build"].as_str() { if !b.is_empty() { args.push("--build".into()); args.push(b.into()); } }
    if safe { args.push("--safe".into()) } if l["default"] == true { args.push("--default".into()) }
    let extra: Vec<String> = l["hubArgs"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    if !extra.is_empty() { args.push("--".into()); args.extend(extra); }
    // a scope of its own (not the guard's), with no memory cap: `--mem` is accepted and ignored
    // only where a user systemd makes one (scopeprobe.rs: not in a container, WSL, or without a user manager; never with BACKPLANE_NO_SCOPE)
    let s = scopeprobe::probe(&|p| Command::new(p), &[], &[]);
    let mut c = if s.ok {
        let mut c = Command::new(scopeprobe::program()); c.args(["--user", "--scope", "-q"]); if s.no_expand { c.arg("--expand-environment=no"); } c.arg("--").arg(&me); c
    } else { Command::new(&me) };
    c.args(&args).env_remove("BACKPLANE_AGENT_OWNER").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    sys::detach(&mut c);
    for (k, v) in l["env"].as_object().into_iter().flatten() {
        if let Some(v) = v.as_str() {
            if should_apply_saved_env(k, |name| std::env::var_os(name).is_some_and(|cur| !cur.is_empty())) {
                c.env(k, v);
            }
        }
    }
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

fn local_token(home: &std::path::Path) -> String { fs::read_to_string(home.join("token")).unwrap_or_default().trim().to_string() }

/// The hub's running turns and its threads at rest still waiting on background work (a shell or a subagent of their agent, which a restart stops; 0 from a hub
/// that does not say).
fn turns(addr: &str, token: &str) -> Option<(u64, u64)> {
    let (c, b) = http::call(addr, "GET", "/dev/turns", token, "", Duration::from_secs(3))?;
    if c != 200 { return None }
    let v = serde_json::from_str::<Value>(&b).ok()?;
    Some((v["running"].as_u64()?, v["background"].as_u64().unwrap_or(0)))
}

/// Setup's request, for a build it noted: it waits for running turns instead of cutting them, a day at most, and ends once the note is settled.
fn update_when_idle(c: &Cli, build: &str) -> i32 {
    let Some(home) = home_of(c) else { eprintln!("which hub? --home DIR, or BACKPLANE_HOME"); return 2 };
    let d = Dir::of(&home);
    let prefix = PathBuf::from(d.json("launch.json")["builds"].as_str().unwrap_or(""));
    let t0 = now();
    while now().saturating_sub(t0) < 86_400 {
        let cur = appkeep::current(&prefix);
        if appkeep::noted(&prefix, &cur).as_deref() != Some(build) {
            // the guard that moved CURRENT may be an older one, which leaves the note: a build the person chooses later must not meet it
            if cur == build { appkeep::drop_noted(&prefix, Some(build)); }
            return 0
        }
        // the guard in between stops: the next one is asked, or takes the note itself
        // and a hub that does not say whether turns run is waited for, unless the guard says it is down (rescue)
        let st = d.json("status.json");
        let idle = || st["state"] == "rescue" || turns(&format!("127.0.0.1:{}", st["port"]), &local_token(&home)) == Some((0, 0));
        if guard_up(&d) && st["build"] != build && idle() { let r = local_action(c, "update", build); if r != 0 && r != 4 { return r } }
        std::thread::sleep(Duration::from_secs(5));
    }
    4
}

/// A build Setup noted while nothing ran: its guard starts now, before the old app opens. That app puts its own guard back in place of this one,
/// and the old guard does not know the note.
fn start_noted(prefix: &std::path::Path) {
    let Some(home) = appkeep::start_home(prefix) else { return };
    if appkeep::noted(prefix, &appkeep::current(prefix)).is_none() { return }
    let d = Dir::of(&home);
    // launch.json is what starts: it must be this home's own (a copied home still names the one it was copied from) and run from this install
    let l = d.json("launch.json");
    let same = |k: &str, p: &std::path::Path| l[k].as_str().and_then(|s| fs::canonicalize(s).ok()).is_some_and(|a| fs::canonicalize(p).is_ok_and(|b| a == b));
    if guard_up(&d) || !same("builds", prefix) || !same("home", &home) { return }
    if let Err(e) = start_guard(&d, false) { eprintln!("{e}"); return }
    for _ in 0..100 { if guard_up(&d) { return } std::thread::sleep(Duration::from_millis(100)); }
}

fn local_action(c: &Cli, action: &str, build: &str) -> i32 {
    let Some(home) = home_of(c) else { eprintln!("which hub? --home DIR, or BACKPLANE_HOME"); return 2 };
    let d = Dir::of(&home);
    if !guard_up(&d) {
        if action == "stop" { println!("no guard runs for {}", home.display()); return 0 }
        return match start_guard(&d, action == "safe") { Ok(()) => { println!("no guard was running: started one"); wait_up(&d, build, None) } Err(e) => { eprintln!("{e}"); 1 } };
    }
    let st = d.json("status.json");
    if !c.now && matches!(action, "restart" | "normal" | "safe" | "rollback" | "use" | "update") {
        if let Some((n, bg)) = turns(&format!("127.0.0.1:{}", st["port"]), &local_token(&home)) {
            if n > 0 { eprintln!("{n} running turn(s) would be cut (they carry on after the restart unless restart.continue is off). Again with --now to go ahead."); return 4 }
            if bg > 0 { eprintln!("{bg} thread(s) wait on background work (a shell or a subagent) that a restart would stop (their agents are told after it, unless restart.continue is off). Again with --now to go ahead."); return 4 }
        }
    }
    let previous = st["hubPid"].as_u64().filter(|&pid| pid != 0);
    let id = format!("c{}-{}", now(), std::process::id());
    if let Err(e) = d.ask(action, build, "local", &id) { eprintln!("cannot reach the guard: {e}"); return 1 }
    for _ in 0..100 {
        let lr = d.json("status.json")["lastRequest"].clone();
        if lr["id"] == id.as_str() { println!("{}", lr["text"].as_str().unwrap_or("")); if lr["ok"] != true { return 1 } return if action == "stop" { 0 } else { wait_up(&d, build, previous) } }
        std::thread::sleep(Duration::from_millis(100));
    }
    eprintln!("the guard did not answer: is it stuck? `backplane hub status`"); 1
}

// The request changes the build name before the previous hub stops.
fn still_stopping(s: &Value, previous: Option<u64>) -> bool {
    matches!(s["state"].as_str(), Some("running" | "safe")) && previous.is_some_and(|old| {
        let pid = s["hubPid"].as_u64().unwrap_or(0);
        pid == 0 || pid == old
    })
}

/// Say how it came out: the guard's own word, once it settles.
fn wait_up(d: &Dir, requested: &str, previous: Option<u64>) -> i32 {
    let (t0, mut last) = (now(), String::new());
    std::thread::sleep(Duration::from_millis(1500));
    while now() - t0 < 180 {
        let s = d.json("status.json"); let t = s["text"].as_str().unwrap_or("").to_string();
        if still_stopping(&s, previous) {
            std::thread::sleep(Duration::from_millis(300));
            continue
        }
        if t != last { println!("{t}"); last = t; }
        if matches!(s["state"].as_str(), Some("running" | "safe")) {
            if !requested.is_empty() && s["build"] != requested {
                eprintln!("The hub is running {}, but {requested} was requested.", s["build"].as_str().unwrap_or("an unknown build"));
                return 1
            }
            return 0
        }
        if s["state"] == "rescue" { return 1 }
        std::thread::sleep(Duration::from_millis(300));
    }
    eprintln!("still not up after three minutes: see `backplane hub log`"); 1
}

fn remote(c: &Cli, action: &str, build: &str) -> i32 {
    let addr = c.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    if c.url.starts_with("https://") { eprintln!("--url takes the machine's plain tailnet address (http://HOST:PORT)"); return 2 }
    let token = c.token_file.as_ref().and_then(|p| fs::read_to_string(p).ok()).unwrap_or_default().trim().to_string();
    if action == "status" {
        return match http::call(&addr, "GET", "/hub/status", &token, "", Duration::from_secs(8)) { Some((200, b)) => { print_status(&serde_json::from_str(&b).unwrap_or(Value::Null), c.json); 0 } Some((code, b)) => { eprintln!("{code} {b}"); 1 } None => { eprintln!("{addr} does not answer"); 1 } };
    }
    if action == "stop" { eprintln!("stopping the hub is only possible at its machine"); return 1 }
    match http::call(&addr, "POST", "/hub/control", &token, &json!({"action": action, "build": build, "force": c.now}).to_string(), Duration::from_secs(10)) {
        Some((202 | 200, b)) => { println!("{}", serde_json::from_str::<Value>(&b).ok().and_then(|v| v["text"].as_str().map(str::to_string)).unwrap_or(b)); 0 }
        Some((code, b)) => { eprintln!("{code} {b}"); 1 }
        None => { eprintln!("{addr} does not answer"); 1 }
    }
}

fn print_status(v: &Value, as_json: bool) {
    if as_json { println!("{v}"); return }
    let g = &v["guard"];
    println!("{}", g["text"].as_str().unwrap_or("no guard for this hub"));
    if let Some(p) = g["hubPid"].as_u64() { if p != 0 { println!("hub pid {p}, guard pid {}, port {}", g["guardPid"], g["port"]); } }
    if let Some(b) = g["bad"].as_array() { if !b.is_empty() { println!("bad builds: {}", b.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")); } }
    for i in v["incidents"].as_array().into_iter().flatten() { println!("{}: {}: {} ({})", i["at"], i["what"].as_str().unwrap_or(""), i["did"].as_str().unwrap_or(""), i["why"].as_str().unwrap_or("")); }
}

fn hub(a: &[String]) -> i32 {
    if a.first().map(String::as_str) == Some("run") { return run::run(run_opts(&a[1..])) }
    let mut c = Cli { home: None, url: String::new(), token_file: None, now: false, when_idle: false, json: false, words: vec![] };
    let mut i = 0;
    while i < a.len() {
        match a[i].as_str() {
            "--home" => c.home = Some(value(a, &mut i).into()), "--url" => c.url = value(a, &mut i), "--token-file" => c.token_file = Some(value(a, &mut i).into()),
            "--now" => c.now = true, "--when-idle" => c.when_idle = true, "--json" => c.json = true, "-h" | "--help" => { print!("{USAGE}"); return 0 }
            w if w.starts_with("--") => { eprint!("{USAGE}"); return 2 }
            w => c.words.push(w.to_string()),
        }
        i += 1;
    }
    let (word, build) = (c.words.first().cloned().unwrap_or_else(|| "status".into()), c.words.get(1).cloned().unwrap_or_default());
    let action = match word.as_str() { "normal" => "restart", w => w }.to_string();
    if !c.url.is_empty() { if matches!(action.as_str(), "status" | "restart" | "safe" | "rollback" | "use" | "update" | "stop") { return remote(&c, &action, &build) } eprint!("{USAGE}"); return 2 }
    match action.as_str() {
        "status" | "log" => {
            let Some(home) = home_of(&c) else { eprintln!("which hub? --home DIR, or BACKPLANE_HOME"); return 2 };
            let d = Dir::of(&home);
            let up = guard_up(&d);
            let mut g = d.json("status.json");
            if !up { if let Some(o) = g.as_object_mut() { o.insert("text".into(), json!("No guard is running: `backplane hub restart` starts the hub")); o.insert("hubPid".into(), json!(0)); } }
            print_status(&json!({"guard": g, "incidents": d.incidents(if action == "log" { 20 } else { 3 })}), c.json);
            if action == "log" { let l = d.json("launch.json"); println!("hub log: {}", l["log"].as_str().unwrap_or("(its terminal)")); println!("guard folder: {}", d.0.display()); }
            0
        }
        "restart" | "safe" | "rollback" | "stop" => local_action(&c, &action, ""),
        "update" if c.when_idle && !build.is_empty() => update_when_idle(&c, &build),
        "use" | "update" if !build.is_empty() => local_action(&c, &action, &build),
        _ => { eprint!("{USAGE}"); 2 }
    }
}

/// `backplane` with no arguments opens the desktop app of the build that runs (`<prefix>/builds/<CURRENT>/backplane-gpui`, deploy/install.sh.in's layout).
/// 0.14's `backplane` opened its app, and the link and menu entry an updated 0.14 install keeps still call this name.
fn default_hub_home() -> PathBuf {
    let user = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    match std::env::consts::OS {
        "macos" => user.join("Library/Application Support/Backplane/hub"),
        "windows" => user.join("AppData").join("Roaming").join("Backplane").join("hub"),
        _ => user.join(".backplane/hub"),
    }
}

/// `backplane open [--home DIR]`: if a guard is running for the hub home, ask it to launch the desktop app
/// (so the GUI opens in the guard's interactive desktop session, e.g. from SSH or an agent shell);
/// otherwise fall back to launching the desktop app directly.
fn open_cmd(a: &[String]) -> i32 {
    let mut home: Option<PathBuf> = None;
    let mut i = 0;
    while i < a.len() {
        match a[i].as_str() {
            "--home" => home = Some(value(a, &mut i).into()),
            "-h" | "--help" => { print!("{USAGE}"); return 0 }
            _ => { eprint!("{USAGE}"); return 2 }
        }
        i += 1;
    }
    let cli = Cli { home, url: String::new(), token_file: None, now: false, when_idle: false, json: false, words: vec![] };
    let home = home_of(&cli).unwrap_or_else(default_hub_home);
    let d = Dir::of(&home);
    if guard_up(&d) {
        let id = format!("c{}-{}", now(), std::process::id());
        if let Err(e) = d.ask("open-app", "", "local", &id) { eprintln!("cannot reach the guard: {e}"); return 1 }
        for _ in 0..50 {
            let lr = d.json("status.json")["lastRequest"].clone();
            if lr["id"] == id.as_str() {
                println!("{}", lr["text"].as_str().unwrap_or(""));
                return if lr["ok"] == true { 0 } else { 1 };
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!("the guard did not answer: is it stuck? `backplane hub status`");
        return 1;
    }
    open_app(Some(&home))
}

fn open_app(home: Option<&std::path::Path>) -> i32 {
    let me = match std::env::current_exe() { Ok(p) => p, Err(e) => { eprintln!("{e}"); return 1 } };
    let prefix = me.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let cur = fs::read_to_string(prefix.join("CURRENT")).unwrap_or_default().trim().to_string();
    start_noted(&prefix);
    let app = prefix.join("builds").join(&cur).join(if cfg!(windows) { "backplane-gpui.exe" } else { "backplane-gpui" });
    if cur.is_empty() || !app.is_file() { eprint!("{USAGE}"); return 2 }
    let mut command = Command::new(&app);
    if let Some(home) = home { command.env("BACKPLANE_HOME", home); }
    #[cfg(unix)] { use std::os::unix::process::CommandExt; let e = command.exec(); eprintln!("cannot open {}: {e}", app.display()); 1 }
    // Windows: start the app and end at once, so the console this program has (the Start-menu shortcut opens it minimised) closes with it
    #[cfg(not(unix))] { command.spawn().map_or_else(|e| { eprintln!("cannot open {}: {e}", app.display()); 1 }, |_| 0) }
}

/// `backplane --headless`: the hub alone, no window (a server, or a desktop whose phones should reach it with the app closed), as 0.14's
/// `backplane --headless` did. It runs under the guard like the one the desktop app starts, in the background unless `--foreground`, and the
/// command ends once it answers. A hub already running for that home is left as it is; one that ran before starts as it ran (`hub restart`).
fn headless(a: &[String]) -> i32 {
    let (mut home, mut port, mut fg) = (None::<PathBuf>, 0u16, false);
    let mut i = 0;
    while i < a.len() {
        match a[i].as_str() {
            "-h" | "--help" => { print!("{USAGE}"); return 0 }
            "--headless" => {}, "--foreground" => fg = true,
            "--home" => home = Some(value(a, &mut i).into()), "--port" => port = value(a, &mut i).parse().unwrap_or(0),
            _ => { eprint!("{USAGE}"); return 2 }
        }
        i += 1;
    }
    let user = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    let home = home.or_else(|| std::env::var_os("BACKPLANE_HOME").map(PathBuf::from)).or_else(|| store::pointer().and_then(|p| fs::read_to_string(p).ok()).map(|s| PathBuf::from(s.trim())))
        .unwrap_or_else(|| match std::env::consts::OS { "macos" => user.join("Library/Application Support/Backplane/hub"), "windows" => user.join("AppData").join("Roaming").join("Backplane").join("hub"), _ => user.join(".backplane/hub") });
    let d = Dir::of(&home);
    if guard_up(&d) { let st = d.json("status.json"); println!("The hub already runs for {} (port {}).", home.display(), st["port"]); return 0 }
    let started = if !d.json("launch.json").is_null() && port == 0 && !fg { start_guard(&d, false) } else {
        let me = match std::env::current_exe() { Ok(p) => p, Err(e) => { eprintln!("{e}"); return 1 } };
        let prefix = me.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        if !prefix.join("CURRENT").is_file() { eprintln!("no builds next to {}: run the hub with `backplane hub run`", me.display()); return 2 }
        let port = if port != 0 { port } else { match (3800..=3899).find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()) { Some(p) => p, None => { eprintln!("no free port between 3800 and 3899: give --port"); return 1 } } };
        if let Err(e) = fs::create_dir_all(&home) { eprintln!("cannot make {}: {e}", home.display()); return 1 }
        let args: Vec<String> = ["run", "--home", &home.to_string_lossy(), "--port", &port.to_string(), "--host", "127.0.0.1", "--builds", &prefix.to_string_lossy(), "--default", "--", "--foreground"].iter().map(|s| s.to_string()).collect();
        if fg { return hub(&args) }
        let log = match fs::OpenOptions::new().create(true).append(true).open(home.join("hub.log")) { Ok(f) => f, Err(e) => { eprintln!("cannot write {}: {e}", home.join("hub.log").display()); return 1 } };
        let mut c = Command::new(&me); c.arg("hub").args(&args).stdin(Stdio::null()).stdout(log.try_clone().map(Stdio::from).unwrap_or(Stdio::null())).stderr(Stdio::from(log));
        sys::detach(&mut c);
        c.spawn().map(|_| ()).map_err(|e| e.to_string())
    };
    if let Err(e) = started { eprintln!("{e}"); return 1 }
    // the guard writes its status once it has started the hub
    for _ in 0..100 { if guard_up(&d) { break } std::thread::sleep(Duration::from_millis(100)); }
    let code = wait_up(&d, "", None);
    if code == 0 { println!("Backplane's hub runs in the background for {} (port {}). Pair a phone: backplane pair. Stop it: backplane hub stop.", home.display(), d.json("status.json")["port"]); }
    code
}

fn main() {
    sys::clean_signals(); // before any thread or child (#1456)
    let a: Vec<String> = std::env::args().skip(1).collect();
    let code = match a.first().map(String::as_str) {
        Some("hub") => hub(&a[1..]),
        Some("open") => open_cmd(&a[1..]),
        Some("--headless") => headless(&a),
        Some("pair") => pair::run(&a[1..]),
        Some("cloud") => cloud::run(&a[1..]),
        Some("builds") => keep::keep(&a[1..]),
        Some("-h" | "--help") => { print!("{USAGE}"); 0 }
        Some("--version") => { println!("backplane {}", crate::build_version::VERSION); 0 }
        None => open_app(None),
        _ => { eprint!("{USAGE}"); 2 }
    };
    std::process::exit(code)
}

#[cfg(test)]
mod main_tests {
    use super::*;

    #[test]
    fn the_new_name_on_the_old_process_is_not_a_start() {
        for state in ["running", "safe"] {
            let status = json!({"state":state, "build":"v2", "hubPid":42});
            assert!(still_stopping(&status, Some(42)));
            assert!(!still_stopping(&status, Some(41)));
            assert!(!still_stopping(&status, None));
        }
    }

    #[test]
    fn a_different_running_build_does_not_confirm_an_update() {
        let home = crate::tmp::dir("wrong-version");
        let d = Dir::of(&home);
        std::fs::create_dir_all(&d.0).unwrap();
        d.put("status.json", r#"{"state":"running","build":"v1"}"#).unwrap();
        assert_eq!(wait_up(&d, "v2", None), 1);
        assert_eq!(wait_up(&d, "v1", None), 0);
    }

    #[test]
    fn saved_prefix_acts_only_as_fallback_on_guard_restart() {
        assert!(should_apply_saved_env("BACKPLANE_PREFIX", |_| false));
        assert!(!should_apply_saved_env("BACKPLANE_PREFIX", |k| k.eq_ignore_ascii_case("BACKPLANE_PREFIX")));
        assert!(!should_apply_saved_env("backplane_prefix", |k| k.eq_ignore_ascii_case("BACKPLANE_PREFIX")));
        assert!(should_apply_saved_env("BACKPLANE_NO_UPDATE", |_| true));
    }
}
