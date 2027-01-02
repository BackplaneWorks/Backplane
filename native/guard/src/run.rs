//! `backplane hub run`: start the hub, watch it, and walk the ladder in plan.rs when it fails. One guard per home.
use crate::{http::{self, Handler, Req, Server}, plan::{self, Action, Candidate, End, Fail, Mode, Next, Tuning}, store::{now, Builds, Dir}, sys};
use serde_json::{json, Value};
use std::{fs::{self, File, OpenOptions}, path::{Path, PathBuf}, process::{Child, Command, Stdio}, sync::{Arc, Mutex}, time::{Duration, Instant}};

/// Exit codes the hub uses for what is not its build's fault (sysexits.h): EX_TEMPFAIL and EX_CONFIG.
pub const MACHINE: i32 = 75; pub const REFUSED: i32 = 78;
const BALLAST: usize = 32 << 20;
/// In `<home>/guard/`, while an update is on probation: the checkpoints of the build before it.
const KEPT: &str = "ckpt-before-update";

pub struct Opts { pub home: PathBuf, pub port: u16, pub host: String, pub builds: Option<PathBuf>, pub build: String, pub log: Option<PathBuf>, pub pidfile: Option<PathBuf>, pub mem: String, pub safe: bool, pub default_home: bool, pub hub_args: Vec<String> }
struct Times { probe: u64, misses: u32, stable: u64, stall: u64, boot: u64, floor: u64, warn: u64 }
fn env(n: &str, d: u64) -> u64 { std::env::var(n).ok().and_then(|v| v.parse().ok()).unwrap_or(d) }

struct Guard { o: Opts, d: Dir, b: Option<Builds>, t: Tuning, tm: Times, build: String, mode: Mode, skip: Vec<String>, hist: Vec<Fail>, remote: Vec<u64>, why: String, hub_pid: u32, state: &'static str, stable: bool, last_req: Value, since: u64, probation: Option<String>, /** this build came in place of another by a roll back, `use` or a fall back: once it has proved itself CURRENT names it */ moved: bool, low: Vec<String>, space_at: Option<Instant>, swept: Vec<String>, sweep: Option<(Child, Instant)>, down: Vec<String>, down_before: Vec<String>, /** the hub before this start ended badly (a crash, a hang): it tells its clients so (BACKPLANE_PREV_END) */ crashed: bool, lock: File, rescue_state: plan::RescueState, _guard_lock: Option<File> }

/// What a request changed.
enum Move { Nothing, Restart, Exit }

pub fn say(line: &str) { eprintln!("guard: {line}"); }

fn wait_dead(pid: u32, wait: Duration) -> bool {
    let end = Instant::now() + wait;
    loop {
        if !sys::alive(pid) { return true }
        if Instant::now() >= end { return false }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn end_pid_if(pid: u32, term_wait: Duration, abort_wait: Duration, kill_wait: Duration, mut still_target: impl FnMut() -> bool) -> bool {
    if pid <= 1 || pid == std::process::id() { return false }
    if pid > i32::MAX as u32 { return false }
    sys::term(pid);
    if wait_dead(pid, term_wait) { return true }
    if !still_target() { return false }
    sys::abort(pid);
    if wait_dead(pid, abort_wait) { return true }
    if !still_target() { return false }
    sys::kill(pid);
    wait_dead(pid, kill_wait)
}

fn end_pid(pid: u32, term_wait: Duration, abort_wait: Duration, kill_wait: Duration) -> bool {
    end_pid_if(pid, term_wait, abort_wait, kill_wait, || true)
}

fn reap_ghost_guard_pid_with(pid: Option<u32>, home: &Path, term_wait: Duration, abort_wait: Duration, kill_wait: Duration) -> bool {
    let Some(pid) = pid else { return false };
    if !sys::is_guard_for_home(pid, home) { return false }
    say(&format!("stopping stale guard (pid {pid}) for {}", home.display()));
    if !end_pid_if(pid, term_wait, abort_wait, kill_wait, || sys::is_guard_for_home(pid, home)) {
        say(&format!("stale guard (pid {pid}) did not exit"));
    }
    true
}

fn reap_ghost_guard_pid(pid: Option<u32>, home: &Path) -> bool {
    // A guard on current code handles SIGTERM by calling stop_child(child, 10_000), so wait past 10 s before escalating.
    reap_ghost_guard_pid_with(pid, home, Duration::from_secs(12), Duration::from_secs(3), Duration::from_secs(2))
}

fn last_line_from(log: Option<&Path>, home: &Path, or: &str) -> String {
    let fallback = home.join("hub.log");
    let l = log.unwrap_or(&fallback);
    let t = fs::read(l).map(|b| String::from_utf8_lossy(&b[b.len().saturating_sub(4096)..]).into_owned()).unwrap_or_default();
    t.lines().rev().find(|x| !x.is_empty() && !x.starts_with("startup:") && !x.starts_with("guard:")).map_or(or.to_string(), |x| x.chars().take(200).collect())
}

fn clear_down_alert(rescue_state: &mut plan::RescueState, d: &Dir, build: &str) -> bool {
    if rescue_state.leave() || d.open_alert("Hub is down") {
        d.clear("Hub is back", &format!("running {}", Guard::short(build)), "Hub is down", build);
        return true;
    }
    false
}

impl Guard {
    fn dir_of(&self, id: &str) -> PathBuf { match &self.b { Some(b) => b.dir(id), None => PathBuf::from(id) } }
    fn exists(&self, id: &str) -> bool { sys::hub_exe(&self.dir_of(id)).exists() }
    fn bad(&self) -> Vec<String> { self.b.as_ref().map_or(vec![], Builds::bad) }
    fn addr(&self) -> String { format!("{}:{}", self.o.host, self.o.port) }
    fn short(id: &str) -> &str { id.rsplit(['-', '/']).next().unwrap_or(id) }

    /// The person hears it three ways: the log, the desktop, and the app once the hub is up (it reads incidents.jsonl).
    fn alert(&self, what: &str, why: &str, did: &str) {
        say(&format!("{what}: {why}; {did}")); self.d.incident(what, why, did, &self.build);
        sys::notify("Backplane hub", &format!("{what}: {did}"));
    }
    fn rollback_to(&self) -> Option<String> { let (bad, good) = (self.bad(), self.d.good()); plan::fallback(&good, &bad, &self.build, &|b| self.exists(b)).cloned() }
    /// A build installed by hand over this one (Windows' Setup, appkeep.rs) while no guard ran: tried as an update is, so one failure goes back. CURRENT
    /// moves only once it is proven. A guard stopped in the middle of that trial is started again with the noted build itself: still a trial.
    fn take_note(&mut self) {
        let Some(p) = self.b.as_ref().map(|b| b.0.clone()) else { return };
        let cur = crate::appkeep::current(&p);
        if self.mode != Mode::Normal { return }
        match crate::appkeep::noted(&p, &cur).filter(|n| self.exists(n)) {
            Some(n) if self.build != cur && self.build != n => {} // a build asked for by name
            Some(n) => { say(&format!("{n} was installed over {cur}: trying it")); self.keep_checkpoints(); self.probation = Some(cur); self.build = n; }
            None => { let n = crate::appkeep::next(&p); if !crate::appkeep::newer(&n, &cur) { self.forget_note(Some(&n)) } }
        }
    }
    fn forget_note(&self, only: Option<&str>) { if let Some(b) = &self.b { crate::appkeep::drop_noted(&b.0, only); } }
    fn has_control(&self, id: &str) -> bool { self.d.lines("control").iter().any(|b| b == id) }

    fn actions(&self) -> Value {
        let mut a = vec![json!({"id": "restart", "label": if self.mode == Mode::Safe { "Restart normally" } else { "Restart hub" }})];
        if self.mode == Mode::Normal { a.push(json!({"id": "safe", "label": "Restart in safe mode", "text": "Agents, routines and bots stay paused until the next restart."})) }
        if let Some(r) = self.rollback_to() { a.push(json!({"id": "rollback", "label": format!("Roll back to {}", Self::short(&r)), "text": format!("Marks {} bad.", Self::short(&self.build)), "remote": self.has_control(&r)})) }
        Value::Array(a)
    }
    fn text(&self) -> String {
        let b = Self::short(&self.build);
        match (self.state, self.mode) {
            ("rescue", _) => format!("Hub is down: {}", self.why),
            ("restarting", _) => format!("Restarting: {}", self.why),
            ("starting", _) => format!("Starting {b}"),
            (_, Mode::Safe) => format!("Safe mode on {b}: agents, routines and bots are paused. {}", self.why),
            _ => format!("Running {b}"),
        }
    }
    fn publish(&self) {
        let v = json!({"state": self.state, "mode": self.mode.name(), "build": self.build, "commit": fs::read_to_string(self.dir_of(&self.build).join("COMMIT")).unwrap_or_default().trim(),
            "since": self.since, "at": now(), "why": self.why, "text": self.text(), "port": self.o.port, "guardPid": std::process::id(), "hubPid": self.hub_pid, "stable": self.stable,
            "good": self.d.good(), "bad": self.bad(), "skip": self.skip, "low": self.low, "actions": self.actions(), "lastRequest": self.last_req});
        let _ = self.d.put("status.json", &v.to_string());
    }
    fn set(&mut self, state: &'static str) { if self.state != state { self.state = state; self.since = now(); } self.publish() }
    fn pin(&self) { if let Some(b) = &self.b { let mut ids = self.d.good(); ids.push(self.build.clone()); let from = ids.len().saturating_sub(3); b.pin(self.o.port, &ids[from..]); } }

    /// Checkpoints are only ever a faster way to the same state, and one written by a bad build is the likeliest thing to trip the next start: they go aside, never away.
    fn set_aside_checkpoints(&self) {
        self.drop_kept();
        if self.move_checkpoints_aside() { say("checkpoints set aside; this start folds the log") }
    }
    fn move_checkpoints_aside(&self) -> bool {
        let (c, q) = (self.o.home.join("ckpt"), self.o.home.join("quarantine"));
        if !c.exists() { return false }
        let _ = fs::create_dir_all(&q);
        let moved = fs::rename(&c, q.join(format!("ckpt-{}", now()))).is_ok();
        let mut old: Vec<PathBuf> = fs::read_dir(&q).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.file_name().map_or(false, |n| n.to_string_lossy().starts_with("ckpt-"))).collect()).unwrap_or_default();
        old.sort(); while old.len() > 2 { let _ = fs::remove_dir_all(old.remove(0)); }
        moved
    }
    fn drop_kept(&self) { let _ = fs::remove_dir_all(self.d.path(KEPT)); }
    /// An update from a build that runs well leaves the checkpoints in place: each carries the stamp of the fold that wrote it, so the new build reads only what it would have
    /// written itself. What it writes over them would cost the build before a fold of the whole log if the update fails, so that build's files are kept as hard links: no room, no
    /// time. A link keeps its bytes because every writer in ckpt/ writes a new file and renames it over (ckpt.rs). Where no link can be made the update goes on, and going back folds the log.
    fn keep_checkpoints(&self) {
        self.drop_kept();
        if self.state != "running" || !self.d.good().contains(&self.build) { return self.set_aside_checkpoints() }
        let (c, k) = (self.o.home.join("ckpt"), self.d.path(KEPT));
        if !c.exists() { return }
        let linked = fs::create_dir_all(&k).and_then(|_| {
            for f in fs::read_dir(&c)? { let f = f?.path(); if let (Some("json" | "bin"), Some(n)) = (f.extension().and_then(|x| x.to_str()), f.file_name()) { fs::hard_link(&f, k.join(n))?; } }
            Ok(())
        });
        if let Err(e) = linked { self.drop_kept(); say(&format!("no copy of the checkpoints: {e}; if this update fails, the build before folds the log")) }
    }
    /// Back from a failed update: what it wrote goes aside, and the build before gets its own checkpoints again.
    fn put_checkpoints_back(&self) {
        let k = self.d.path(KEPT);
        if !k.is_dir() { return self.set_aside_checkpoints() }
        self.move_checkpoints_aside();
        match fs::rename(&k, self.o.home.join("ckpt")) { Ok(()) => say("put back the checkpoints from before the update"), Err(e) => { say(&format!("cannot put the checkpoints back: {e}; this start folds the log")); self.drop_kept() } }
    }

    /// The home's disk and the temp folder, looked at every half minute. Running low on either is told once, and once more when there is room again.
    fn temp_dir() -> PathBuf { std::env::temp_dir() }
    fn watch_space(&mut self) {
        if self.space_at.map_or(false, |t| t.elapsed().as_secs() < 30) { return }
        let first = self.space_at.is_none(); self.space_at = Some(Instant::now());
        // the janitor's run: given ten minutes, then its result is what the person hears about
        let sweeping = match &mut self.sweep {
            Some((c, at)) => match c.try_wait() { Ok(None) if at.elapsed().as_secs() < 600 => true, Ok(None) => { let _ = c.kill(); let _ = c.wait(); self.sweep = None; false } _ => { self.sweep = None; false } },
            None => false,
        };
        let janitor = self.janitor();
        for (what, p) in [("home", self.o.home.clone()), ("temp", Self::temp_dir())] {
            let Some((free, total)) = sys::space(&p) else { continue };
            let (title, room, mut did) = if what == "temp" { ("Temp folder nearly full", "Temp folder has room again", "agents' temporary files will fail to write; the next hub start gets a temp folder on the home's disk. Free it, or `backplane hub restart`") }
                else { ("Disk nearly full", "Disk has room again", "the hub keeps its log whole and refuses writes it cannot finish; free space on this disk") };
            let hard = plan::low_space(free, total, self.tm.floor);
            // a dev machine (it has the janitor) hears about its home disk under the warning (75 GB), after the janitor has cleaned what it may
            let low = hard || (what == "home" && janitor.is_some() && plan::warn_space(free, self.tm.warn));
            if !hard { did = "lanes' build dirs, test runs and scratch are filling it; the janitor removed what it may (its log: ~/.backplane-gpui-dev/janitor.log). Free space before builds and the hub fail" }
            let told = self.low.iter().any(|x| x == what);
            // an alert this guard did not raise (an earlier run's) is looked up once, at its first look
            let open = told || (first && !low && self.d.open_alert(title));
            let left = format!("{}: {} free of {}", p.display(), plan::gb(free), plan::gb(total));
            match plan::space_step(low, told, open, sweeping, self.swept.iter().any(|x| x == what), janitor.is_some()) {
                plan::Space::Sweep => {
                    self.swept.push(what.into());
                    if self.sweep.is_none() { if let Some(j) = &janitor { self.start_janitor(j, &left) } }
                    if self.sweep.is_some() { self.space_at = Some(Instant::now() - Duration::from_secs(20)) } else { self.low.push(what.into()); self.alert(title, &left, did) }
                }
                plan::Space::Wait | plan::Space::Nothing => {}
                plan::Space::Alert => { self.low.push(what.into()); self.alert(title, &left, did) }
                plan::Space::Clear => {
                    self.low.retain(|x| x != what);
                    say(&format!("room again on {left}")); self.d.clear(room, &left, title, &self.build);
                    if told { sys::notify("Backplane hub", &format!("{room}: {left}")) }
                }
            }
            if !low { self.swept.retain(|x| x != what) }
        }
    }
    /// The disk janitor of a dev machine: `BACKPLANE_JANITOR` (empty or 0: none), else `janitor` beside the builds (main-build.sh points it at scripts/worktree-gc.sh).
    fn janitor(&self) -> Option<PathBuf> {
        match std::env::var("BACKPLANE_JANITOR") { Ok(v) if v.is_empty() || v == "0" => return None, Ok(v) => return Some(PathBuf::from(v)), _ => {} }
        let j = self.b.as_ref()?.0.join("janitor"); fs::metadata(&j).ok().filter(|m| m.is_file()).map(|_| j)
    }
    fn start_janitor(&mut self, j: &Path, left: &str) {
        let log = self.b.as_ref().map(|b| b.0.join("janitor.log")).unwrap_or_else(|| self.d.path("janitor.log"));
        let out = || OpenOptions::new().create(true).append(true).open(&log).map_or(Stdio::null(), Stdio::from);
        let mut c = Command::new(j);
        c.arg("--apply").env_remove("BACKPLANE_AGENT_OWNER").stdin(Stdio::null()).stdout(out()).stderr(out());
        sys::no_window(&mut c);
        match c.spawn() {
            Ok(c) => { say(&format!("low on {left}: the janitor runs first ({}; {})", j.display(), log.display())); self.sweep = Some((c, Instant::now())) }
            Err(e) => say(&format!("low on {left}: the janitor {} would not start: {e}", j.display())),
        }
    }
    /// A temp folder for the hub and every agent under it: the usual one, unless it is nearly full and the home's disk is not.
    fn hub_tmp(&self) -> Option<PathBuf> {
        let low = |p: &Path| sys::space(p).map_or(false, |(f, t)| plan::low_space(f, t, self.tm.floor));
        if !low(&Self::temp_dir()) || low(&self.o.home) { return None }
        let t = self.o.home.join("tmp"); fs::create_dir_all(&t).ok()?; Some(t)
    }

    /// Room to report a full disk in: a file made while there is space, given back when there is none.
    fn ballast(&self) {
        let p = self.d.path("ballast");
        match sys::free_bytes(&self.o.home) {
            Some(n) if n < 64 << 20 => { if fs::remove_file(&p).is_ok() { say("disk nearly full: gave back the reserve") } }
            Some(n) if n > 1 << 30 && !p.exists() => { let _ = fs::write(&p, vec![0u8; BALLAST]); }
            _ => {}
        }
    }
    fn open_log(&self) -> Stdio {
        let Some(l) = &self.o.log else { return Stdio::inherit() };
        if fs::metadata(l).map_or(false, |m| m.len() > 64 << 20) { let _ = fs::rename(l, l.with_extension("log.1")); }
        OpenOptions::new().create(true).append(true).open(l).map_or(Stdio::null(), Stdio::from)
    }

    fn owns_lock(&self) -> bool { sys::same_file(&self.lock, &self.d.path("lock")) }

    fn quit_replaced(&mut self, c: Option<&mut Child>) -> ! {
        say("guard lock was removed or replaced; stopping");
        if let Some(c) = c { sys::stop_child(c, 10_000); }
        std::process::exit(0)
    }

    /// A hub of this home still holding hub.lock while this guard holds the guard lock is an orphan: its guard was killed. The pid comes from the lock it holds.
    fn end_orphan(&self) {
        if !self.owns_lock() { return }
        let lock = self.o.home.join("hub.lock");
        let Ok(f) = File::open(&lock) else { return };
        if f.try_lock().is_ok() { let _ = f.unlock(); return }
        let Some(pid) = fs::read_to_string(&lock).ok().and_then(|s| s.split_whitespace().next().and_then(|p| p.parse::<u32>().ok())) else { return };
        say(&format!("a hub (pid {pid}) from before this guard still holds {}: ending it", self.o.home.display()));
        if !end_pid(pid, Duration::from_secs(10), Duration::from_secs(3), Duration::from_secs(2)) {
            say(&format!("orphan hub (pid {pid}) did not exit"));
        }
    }

    fn reap_competing_guard(&self) -> bool {
        if !self.owns_lock() { return false }
        let Some(pid) = self.d.json("status.json")["guardPid"].as_u64().and_then(|n| u32::try_from(n).ok()) else { return false };
        if pid == std::process::id() { return false }
        if reap_ghost_guard_pid(Some(pid), &self.o.home) {
            self.publish();
            return true;
        }
        false
    }

    fn port_free(&self) -> bool { std::net::TcpListener::bind(self.addr()).is_ok() }

    fn spawn(&mut self) -> Result<Child, End> {
        if !self.owns_lock() { self.quit_replaced(None) }
        self.reap_competing_guard();
        let dir = self.dir_of(&self.build); let exe = sys::hub_exe(&dir);
        if !exe.exists() { return Err(End::Failed(format!("no hub in {}", dir.display()))) }
        self.end_orphan(); self.ballast();
        if !self.port_free() { return Err(End::Machine(format!("port {} is held by another program", self.o.port))) }
        let _ = fs::remove_file(self.d.path("phase"));
        let mut c = Command::new(&exe);
        sys::no_window(&mut c);
        c.args(["--home", &self.o.home.to_string_lossy(), "--port", &self.o.port.to_string(), "--host", &self.o.host]).args(&self.o.hub_args)
            .env_remove("BACKPLANE_AGENT_OWNER").env("BACKPLANE_GUARD", "1").env("BACKPLANE_BUILD", &self.build).env("BACKPLANE_PREV_END", if self.crashed { "crash" } else { "" }).stdin(Stdio::null()).stdout(self.open_log()).stderr(self.open_log());
        // a turn the crash cut should not start again on a hub that is about to crash: the hub waits for this many seconds of life before it carries on
        c.env("BACKPLANE_CARRY_WAIT", if self.hist.iter().any(|f| f.kind != plan::FailKind::External && now().saturating_sub(f.at) < self.t.window) { self.tm.stable.to_string() } else { "0".into() });
        if self.mode == Mode::Safe { c.env("BACKPLANE_SAFE", "1").env("BACKPLANE_SAFE_SKIP", self.skip.join(",")); } else { c.env_remove("BACKPLANE_SAFE").env_remove("BACKPLANE_SAFE_SKIP"); }
        if let Some(b) = &self.b { c.env("BACKPLANE_BUILDS", &b.0); }
        if let Some(t) = self.hub_tmp() { say(&format!("the temp folder is nearly full: this hub and its agents use {}", t.display())); c.env("TMPDIR", &t).env("TMP", &t).env("TEMP", &t); }
        c.env_remove("BACKPLANE_COMMIT"); // the hub says the commit it was compiled from: one set here would make the update check below prove nothing
        say(&format!("starting {} ({} mode, pid to follow)", Self::short(&self.build), self.mode.name()));
        c.spawn().map_err(|e| End::Failed(format!("{} did not start: {e}", exe.display())))
    }

    fn classify(&self, s: std::process::ExitStatus) -> End {
        let tail = || { let p = fs::read_to_string(self.d.path("panic.txt")).unwrap_or_default(); let ph = self.d.text("phase"); let ph = ph.trim(); let line = p.lines().next().unwrap_or("").chars().take(200).collect::<String>(); (line, ph.to_string()) };
        if let Some(sig) = sys::signal_of(&s) { let (p, ph) = tail(); let at = if ph.is_empty() { String::new() } else { format!(" during {ph}") }; return End::Failed(if p.is_empty() { format!("killed by signal {sig}{at}{}", if sig == 9 { " (out of memory, or killed)" } else { "" }) } else { p }) }
        match s.code().unwrap_or(1) {
            0 => End::External("exit 0".into()),
            129 => End::External("exit 129 (SIGHUP)".into()),
            130 => End::External("exit 130 (SIGINT)".into()),
            143 => End::External("exit 143 (SIGTERM)".into()),
            2 => End::Refused(self.last_line("exit 2: the hub refused its arguments")),
            MACHINE => End::Machine(self.last_line("exit 75")),
            REFUSED => End::Refused(self.last_line("exit 78")),
            n => { let (p, ph) = tail(); End::Failed(if !p.is_empty() { p } else { let l = self.last_line(""); format!("exit {n}{}{}", if ph.is_empty() { String::new() } else { format!(" during {ph}") }, if l.is_empty() { String::new() } else { format!(": {l}") }) }) }
        }
    }
    /// The hub's last words: the last line of its log that is not start-up timing.
    fn last_line(&self, or: &str) -> String { last_line_from(self.o.log.as_deref(), &self.o.home, or) }

    fn answer(&mut self, id: &str, ok: bool, text: &str) { self.last_req = json!({"id": id, "ok": ok, "text": text, "at": now()}); self.publish(); say(text); }

    /// A request from the CLI (`from`: "local") or a client through the hub or rescue ("remote"). The answer is on status.json before anything is stopped, so the asker hears it.
    fn request(&mut self, r: Value) -> Move {
        let (id, from) = (r["id"].as_str().unwrap_or("").to_string(), r["from"].as_str().unwrap_or("remote").to_string());
        let Some(a) = Action::parse(r["action"].as_str().unwrap_or(""), r["build"].as_str().unwrap_or("")) else { self.answer(&id, false, "no such action"); return Move::Nothing };
        let target = match &a { Action::Rollback => self.rollback_to(), Action::Use(b) | Action::Update(b) => Some(b.clone()), _ => None };
        if from != "local" {
            let c = target.as_ref().map(|b| Candidate { build: b.clone(), control: self.has_control(b) });
            if let Some(why) = plan::refuse_remote(&a, &self.remote, now(), c.as_ref()) { self.answer(&id, false, &why); return Move::Nothing }
            self.remote.push(now()); self.remote.retain(|t| now().saturating_sub(*t) < 600);
        }
        if let Action::Use(b) | Action::Update(b) = &a { if !self.exists(b) { self.answer(&id, false, &format!("no build {b}")); return Move::Nothing } }
        if matches!(a, Action::Rollback) && target.is_none() { self.answer(&id, false, "no build to go back to"); return Move::Nothing }
        match a {
            Action::Stop => { self.answer(&id, true, "stopping"); return Move::Exit }
            Action::OpenApp => {
                let app = self.b.as_ref()
                    .map(|b| sys::app_exe(&b.dir(&b.current())))
                    .filter(|p| p.is_file())
                    .unwrap_or_else(|| sys::app_exe(&self.dir_of(&self.build)));
                if !app.is_file() {
                    self.answer(&id, false, &format!("no desktop app in {}", self.dir_of(&self.build).display()));
                    return Move::Nothing;
                }
                let mut c = Command::new(&app);
                c.env("BACKPLANE_HOME", &self.o.home);
                sys::detach(&mut c);
                c.env_remove("BACKPLANE_AGENT_OWNER").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                match c.spawn() {
                    Ok(_) => self.answer(&id, true, "opened"),
                    Err(e) => self.answer(&id, false, &format!("cannot open {}: {e}", app.display())),
                }
                return Move::Nothing;
            }
            Action::Restart => { self.mode = Mode::Normal; self.skip.clear(); self.answer(&id, true, "restarting") }
            Action::Safe => { self.mode = Mode::Safe; self.answer(&id, true, "restarting in safe mode") }
            Action::Rollback => {
                let to = target.unwrap_or_default(); self.forget_note(None);
                if let Some(b) = &self.b { b.mark_bad(&self.build, &format!("rolled back by {from}")); }
                self.alert("Rolled back", &format!("asked from {from}"), &format!("{} marked bad, now on {}", Self::short(&self.build), Self::short(&to)));
                self.set_aside_checkpoints(); self.build = to; self.moved = true; self.mode = Mode::Normal; self.answer(&id, true, "rolling back");
            }
            Action::Use(b) => { self.forget_note(None); if let Some(x) = &self.b { x.clear_bad(&b); } self.set_aside_checkpoints(); self.probation = None; self.build = b; self.moved = true; self.mode = Mode::Normal; self.answer(&id, true, "switching build") }
            Action::Update(b) => {
                if self.bad().contains(&b) { self.answer(&id, false, &format!("{b} is marked bad")); return Move::Nothing }
                self.probation = Some(self.build.clone()); self.down_before = self.down.clone(); self.keep_checkpoints(); self.build = b; self.mode = Mode::Normal; self.answer(&id, true, "updating");
            }
        }
        self.hist.clear(); self.why.clear(); self.rescue_state.leave();
        std::thread::sleep(Duration::from_millis(600)); // the hub's route is reading the answer
        Move::Restart
    }

    /// (answered, says it is well, what it said, it has the control route). A hub still folding history after it began to serve is well, and not yet proven: see `one_run`.
    fn probe(&self) -> (bool, bool, String, bool) {
        let t = Duration::from_secs(5); let a = self.addr();
        let token = fs::read_to_string(self.o.home.join("token")).unwrap_or_default(); // so the hub says which build it is
        match http::call(&a, "GET", "/healthz", token.trim(), "", t) {
            Some((200, b)) => { let v: Value = serde_json::from_str(&b).unwrap_or(Value::Null); (true, true, b, v["control"] == 1) }
            Some((503, b)) => { let v: Value = serde_json::from_str(&b).unwrap_or(Value::Null); (v["status"] == "starting", false, b, false) }
            Some((404, _)) => match http::call(&a, "GET", "/hello", "", "", t) { Some((200, b)) => (true, true, b, false), _ => (false, false, String::new(), false) }, // a build from before /healthz
            Some((c, b)) => (false, false, format!("{c} {b}"), false),
            None => (false, false, "no answer".into(), false),
        }
    }

    /// Start the hub and stay with it until it ends.
    fn one_run(&mut self) -> End {
        if !self.owns_lock() { self.quit_replaced(None) }
        self.stable = false; self.hub_pid = 0; self.set("starting");
        let mut child = match self.spawn() { Ok(c) => c, Err(e) => return e };
        self.hub_pid = child.id(); self.pin(); self.publish();
        let mut warned_current = false;
        let (t0, mut ready_at, mut misses, mut last_probe, mut last_said) = (Instant::now(), None::<u64>, 0u32, Instant::now(), String::new());
        let start_awake = sys::awake_s();
        // the start's progress on the suspend-excluding awake clock (`sys::awake_s`): both the phase file's age by the wall clock
        // and Windows QPC/`Instant` count a night's sleep as a stall ("start stalled for 904 s" at the first wake after sleep, #1607 / #1497)
        let (mut phase_seen, mut phase_at) = (None::<std::time::SystemTime>, start_awake);
        let mut clock = plan::SleepClock::new();
        loop {
            if clock.tick(std::time::SystemTime::now(), sys::awake_s()) { misses = 0; say("the machine slept; health checks start counting again"); }
            if sys::stop_asked() { self.quit(Some(&mut child)) }
            if !self.owns_lock() { self.quit_replaced(Some(&mut child)) }
            if let Some(r) = self.d.take_request() {
                match self.request(r) {
                    Move::Nothing => {}
                    Move::Restart => { sys::stop_child(&mut child, 10_000); self.hub_pid = 0; return End::Asked }
                    Move::Exit => self.quit(Some(&mut child)),
                }
            }
            match child.try_wait() {
                Ok(Some(s)) => { self.hub_pid = 0; return self.classify(s) }
                Ok(None) => {}
                Err(e) => say(&format!("cannot wait for the hub: {e}")),
            }
            if last_probe.elapsed().as_secs() >= self.tm.probe {
                last_probe = Instant::now(); self.reap_competing_guard(); self.watch_space();
                let (answered, well, said, control) = self.probe();
                if clock.tick(std::time::SystemTime::now(), sys::awake_s()) { misses = 0; say("the machine slept; health checks start counting again"); }
                if well {
                    let down: Vec<String> = serde_json::from_str::<Value>(&said).ok().and_then(|v| v["degraded"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())).unwrap_or_default();
                    // on probation, a part the build before had running and this one has not is the update failing: a start step panicked or ran out of time
                    let lost = if self.probation.is_some() { plan::lost_parts(&self.down_before, &down) } else { vec![] };
                    if !lost.is_empty() {
                        let why = format!("came up without {} (a start step failed; the build before had it)", lost.join(", "));
                        say(&format!("{}: {why}; ending it", Self::short(&self.build))); sys::stop_child(&mut child, 10_000); self.hub_pid = 0; return End::Failed(why)
                    }
                    self.down = down;
                }
                match ready_at {
                    None if well && self.probation.is_some() && self.wrong_build(&said).is_some() => {
                        let why = self.wrong_build(&said).unwrap_or_default(); say(&format!("{} is not the build it was staged as: {why}; ending it", Self::short(&self.build)));
                        sys::stop_child(&mut child, 10_000); self.hub_pid = 0; return End::Failed(why)
                    }
                    None if well => {
                        ready_at = Some(sys::awake_s());
                        say(&format!("{} answers, {} ms after its start", Self::short(&self.build), t0.elapsed().as_millis()));
                        if self.mode == Mode::Normal { self.why.clear(); }
                        self.set(if self.mode == Mode::Safe { "safe" } else { "running" });
                        clear_down_alert(&mut self.rescue_state, &self.d, &self.build);
                        if control && !self.has_control(&self.build) { let mut c = self.d.lines("control"); c.push(self.build.clone()); let from = c.len().saturating_sub(32); let _ = self.d.put("control", &(c[from..].join("\n") + "\n")); }
                    }
                    None => {
                        let now_awake = sys::awake_s();
                        let m = fs::metadata(self.d.path("phase")).ok().and_then(|m| m.modified().ok());
                        if m.is_some() && m != phase_seen { phase_seen = m; phase_at = now_awake; }
                        let quiet = now_awake.saturating_sub(phase_at);
                        if quiet >= self.tm.stall || now_awake.saturating_sub(start_awake) >= self.tm.boot { let ph = self.d.text("phase"); return self.kill_hung(&mut child, &format!("start stalled for {quiet} s at {}", if ph.trim().is_empty() { "its first step" } else { ph.trim() })) }
                    }
                    Some(at) => {
                        let now_awake = sys::awake_s();
                        if well || answered { misses = 0 } else if clock.waking(now_awake) { say(&format!("health check failed just after a wake, not counted: {}", said.chars().take(160).collect::<String>())) } else { misses += 1; last_said = said.clone(); say(&format!("health check {misses} of {} failed: {}", self.tm.misses, said.chars().take(160).collect::<String>())) }
                        if misses >= self.tm.misses { let why = format!("stopped answering: {}", last_said.chars().take(160).collect::<String>()); return self.kill_hung(&mut child, &why) }
                        // the clock that proves a build starts when its folds and any migration are over: a crash at the end of a long fold or import is the
                        // start failing, while a long import itself is not (plan::holds_proof)
                        let body = serde_json::from_str::<Value>(&said).unwrap_or(Value::Null);
                        let busy = plan::holds_proof(&body);
                        if busy { ready_at = Some(now_awake); }
                        let was_stable = self.stable;
                        if plan::proven(well, &body, self.stable, now_awake.saturating_sub(at), self.tm.stable) { self.stable = true; self.hist.retain(|f| f.kind != plan::FailKind::External); self.d.add_good(&self.build); self.pin(); say(&format!("{} started cleanly", Self::short(&self.build))); let tried = self.probation.take().is_some();
                            // CURRENT is the build whose app opens, and the window moves to it: after a way back it named the build left for good
                            if tried { self.drop_kept(); if let Some(b) = &self.b { b.refresh_guard(&self.build); } }
                            self.moved |= tried;
                        }
                        // A scanner may briefly hold CURRENT. Retry only on healthy probes of a proven build.
                        if self.stable && well && self.moved {
                            if let Some(b) = &self.b {
                                match b.publish(&self.build) {
                                    Ok(()) => { self.moved = false; self.forget_note(Some(&self.build)) }
                                    Err(e) if !warned_current => {
                                        say(&format!("could not update CURRENT to {}: {e}. Will retry.", self.build));
                                        warned_current = true;
                                    }
                                    Err(_) => {}
                                }
                            }
                        }
                        if !was_stable && self.stable { self.publish(); }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    /// On probation: `builds/<id>/EXPECT` ({"version","commit"}) against what the hub says on /healthz. No EXPECT, no check.
    fn wrong_build(&self, said: &str) -> Option<String> {
        let e: Value = serde_json::from_str(&fs::read_to_string(self.dir_of(&self.build).join("EXPECT")).ok()?).ok()?;
        plan::identity_mismatch(&e, &serde_json::from_str(said).unwrap_or(Value::Null))
    }
    fn kill_hung(&mut self, c: &mut Child, why: &str) -> End {
        say(&format!("hub (pid {}) is hung: {why}; ending it", c.id()));
        self.dump_hung_threads(c.id(), why);
        sys::abort(c.id()); for _ in 0..30 { if let Ok(Some(_)) = c.try_wait() { self.hub_pid = 0; return End::Failed(why.into()) } std::thread::sleep(Duration::from_millis(100)); }
        let _ = c.kill(); let _ = c.wait(); self.hub_pid = 0; End::Failed(why.into())
    }
    /// Best-effort thread/wchan/stack snapshot of a hung hub before aborting it, saved to `guard/hang-dump.txt`.
    fn dump_hung_threads(&self, pid: u32, why: &str) {
        #[cfg(target_os = "linux")]
        {
            let mut out = format!("pid={pid} why={why}\n");
            let mut count = 0usize;
            if let Ok(entries) = fs::read_dir(format!("/proc/{pid}/task")) {
                let mut tids: Vec<String> = entries.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
                tids.sort();
                for tid in tids {
                    let base = format!("/proc/{pid}/task/{tid}");
                    let comm = fs::read_to_string(format!("{base}/comm")).unwrap_or_default();
                    let wchan = fs::read_to_string(format!("{base}/wchan")).unwrap_or_default();
                    let state = fs::read_to_string(format!("{base}/status")).unwrap_or_default().lines().find(|l| l.starts_with("State:")).unwrap_or("").to_string();
                    out.push_str(&format!("tid={tid} comm={} wchan={} {state}\n", comm.trim(), wchan.trim()));
                    if let Ok(stack) = fs::read_to_string(format!("{base}/stack")) {
                        for line in stack.lines().take(16) { out.push_str("  "); out.push_str(line); out.push('\n'); }
                    }
                    count += 1;
                }
            }
            let _ = self.d.put("hang-dump.txt", &out);
            say(&format!("wrote thread dump ({count} threads) to {}", self.d.path("hang-dump.txt").display()));
        }
        #[cfg(not(target_os = "linux"))]
        { let _ = (pid, why); }
    }

    fn quit(&mut self, c: Option<&mut Child>) -> ! {
        say("stopping"); if let Some(c) = c { sys::stop_child(c, 10_000); }
        self.hub_pid = 0; self.set("stopped"); if let Some(b) = &self.b { b.unpin(self.o.port); }
        if let Some(p) = &self.o.pidfile { let _ = fs::remove_file(p); }
        std::process::exit(0)
    }

    /// Wait, listening for requests. `true`: a request changed the plan.
    fn wait(&mut self, secs: u64) -> bool {
        let t = Instant::now();
        while t.elapsed().as_secs() < secs {
            if sys::stop_asked() { self.quit(None) }
            if !self.owns_lock() { self.quit_replaced(None) }
            if let Some(r) = self.d.take_request() { match self.request(r) { Move::Restart => return true, Move::Exit => self.quit(None), Move::Nothing => {} } }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    }

    /// Nothing starts. The guard answers on the hub's own addresses, so a phone or another machine that knew the hub still reaches something that can restart it.
    fn rescue(&mut self, after: u64, why: &str) {
        self.why = why.to_string(); self.set("rescue");
        let mut addrs = vec![self.addr()]; addrs.extend(self.d.lines("listeners").into_iter().filter(|a| *a != self.addr()));
        let server = Server::start(&addrs, rescue_handler(self.o.home.clone(), self.d.clone()));
        for f in &server.failed { say(&format!("rescue cannot listen on {f}")) }
        say(&format!("rescue listening on {}; trying again in {after} s", server.bound.join(", ")));
        let _ = self.wait(after); drop(server);
    }

    fn fold_failure(&mut self, end: &End) {
        match end {
            End::Failed(_) => self.hist.push(Fail { at: now(), build: self.build.clone(), mode: self.mode, kind: plan::FailKind::Build }),
            End::Machine(_) => self.hist.push(Fail { at: now(), build: self.build.clone(), mode: self.mode, kind: plan::FailKind::Machine }),
            End::External(_) => self.hist.push(Fail { at: now(), build: self.build.clone(), mode: self.mode, kind: plan::FailKind::External }),
            _ => {}
        }
        let w = self.t.window; self.hist.retain(|f| now().saturating_sub(f.at) < w);
    }

    fn step_that_failed(&self) -> Option<String> { self.d.text("phase").trim().strip_prefix("step:").map(str::to_string) }

    fn go(mut self) -> ! {
        loop {
            let end = self.one_run();
            if sys::stop_asked() { self.quit(None) }
            if !self.owns_lock() { self.quit_replaced(None) }
            if let Some(r) = self.d.take_request() {
                match self.request(r) {
                    Move::Exit => self.quit(None),
                    Move::Restart => continue,
                    Move::Nothing => {}
                }
            }
            if matches!(end, End::External(_) | End::Machine(_)) { self.reap_competing_guard(); }
            self.crashed = matches!(end, End::Failed(_));
            self.fold_failure(&end);
            let (good, bad) = (self.d.good(), self.bad());
            let b = self.build.clone();
            let next = { let me = &self; plan::next_on(&me.t, &me.hist, &end, &b, me.mode, &good, &bad, &|x| me.exists(x), now(), me.probation.as_deref()) };
            let why = match &end { End::Failed(w) | End::Machine(w) | End::Refused(w) | End::External(w) => w.clone(), _ => String::new() };
            if !matches!(end, End::External(_)) && !why.is_empty() { self.why = why.clone(); }
            match next {
                Next::Again { after } => {
                    if matches!(end, End::External(_)) {
                        if after == 0 {
                            self.why.clear();
                            say(&format!("hub ended externally ({why}); starting again"));
                        } else {
                            self.why = why.clone();
                            say(&format!("hub ended externally ({why}); trying again in {after} s"));
                            self.set("restarting");
                            if self.wait(after) { continue }
                        }
                    } else if !why.is_empty() { say(&format!("hub ended: {why}; trying again in {after} s")); self.set("restarting"); if self.wait(after) { continue } }
                }
                Next::Fallback { from, to } => {
                    if let Some(x) = &self.b { x.mark_bad(&from, &why); }
                    self.alert(&format!("Build {} would not run", Self::short(&from)), &why, &format!("marked it bad, back on {}", Self::short(&to)));
                    if self.probation.as_ref() == Some(&to) { self.put_checkpoints_back() } else { self.set_aside_checkpoints() }
                    if self.probation.take().is_some() { self.forget_note(Some(&from)); }
                    self.build = to; self.moved = true;
                }
                Next::Safe { build, .. } => {
                    if let Some(s) = self.step_that_failed() { if !self.skip.contains(&s) { self.skip.push(s); } }
                    self.alert("Hub would not start", &why, &format!("safe mode on {}: agents, routines and bots paused{}", Self::short(&build), if self.skip.is_empty() { String::new() } else { format!(", skipping {}", self.skip.join(", ")) }));
                    self.set_aside_checkpoints(); self.build = build; self.mode = Mode::Safe;
                }
                Next::Rescue { after, why } => {
                    if self.rescue_state.enter() {
                        self.alert("Hub is down", &why, "answering on its port for a restart, and trying again by itself");
                    }
                    self.rescue(after, &why);
                }
            }
        }
    }
}

/// What rescue says. Same routes and same credentials as the hub: the hub token, a paired device, or a signature from one of the owner's machines.
pub fn rescue_handler(home: PathBuf, d: Dir) -> Handler {
    let seen: Arc<Mutex<Vec<(String, u64)>>> = Default::default();
    Arc::new(move |r: &Req| {
        let st = d.json("status.json");
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/healthz") => (503, json!({"status": "down", "rescue": 1, "control": 1, "why": st["why"]}).to_string()),
            ("GET", "/hub/status") if allowed(&home, &d, r, &seen) => (200, json!({"guard": st, "incidents": d.incidents(5), "rescue": 1}).to_string()),
            ("POST", "/hub/control") if allowed(&home, &d, r, &seen) => {
                let b: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
                let id = format!("r{}-{}", now(), std::process::id());
                match d.ask(b["action"].as_str().unwrap_or(""), b["build"].as_str().unwrap_or(""), "remote", &id) {
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return (409, json!({"ok": false, "text": e.to_string()}).to_string()),
                    Err(_) => return (503, json!({"ok": false, "text": "the guard cannot be reached"}).to_string()),
                    Ok(()) => {}
                }
                for _ in 0..30 {
                    let lr = d.json("status.json")["lastRequest"].clone();
                    if lr["id"] == id.as_str() { return (if lr["ok"] == true { 202 } else { 409 }, json!({"ok": lr["ok"], "text": lr["text"]}).to_string()) }
                    std::thread::sleep(Duration::from_millis(100));
                }
                (202, json!({"ok": true, "text": "asked"}).to_string())
            }
            ("GET", "/hub/status") | ("POST", "/hub/control") => (401, json!({"ok": false, "text": "this Backplane needs its pairing token"}).to_string()),
            _ => (503, json!({"status": "down", "rescue": 1, "text": st["text"]}).to_string()),
        }
    })
}

fn allowed(home: &Path, d: &Dir, r: &Req, seen: &Mutex<Vec<(String, u64)>>) -> bool {
    let c = r.credential();
    if !c.is_empty() {
        let root = fs::read_to_string(home.join("token")).unwrap_or_default();
        if !root.trim().is_empty() && http::same(root.trim(), &c) { return true }
        let v: Value = fs::read_to_string(home.join("devices-v1.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let h = http::sha(&c);
        if v["devices"].as_array().into_iter().flatten().any(|x| x["hash"].as_str().map_or(false, |k| http::same(k, &h)) && !truthy(&x["revoked"])) { return true }
    }
    let (peer, ts, sig) = (r.header("x-backplane-peer"), r.header("x-backplane-timestamp"), r.header("x-backplane-signature"));
    if peer.is_empty() || sig.is_empty() { return false }
    let Ok(t) = ts.parse::<u64>() else { return false };
    if now().abs_diff(t) > 300 { return false }
    // the owner's own machines, as the hub last saw them; the secret stays in the hub's own file for the link
    if !d.json("peers.json")["peers"].as_array().into_iter().flatten().any(|p| p == peer) || peer.contains(['/', '\\', '.']) { return false }
    let kept: Value = fs::read_to_string(home.join("secrets").join("peers").join(peer)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let Some(secret) = kept["secret"].as_str().filter(|s| !s.is_empty()) else { return false };
    let key = unhex(secret).unwrap_or_else(|| secret.as_bytes().to_vec());
    if !http::same(sig, &format!("sha256={}", http::hmac(&key, format!("{t}.{}", r.body).as_bytes()))) { return false }
    let mut s = seen.lock().unwrap_or_else(|e| e.into_inner()); s.retain(|(_, at)| now().saturating_sub(*at) < 600);
    if s.iter().any(|(k, _)| k == sig) { return false } // a signature works once
    s.push((sig.to_string(), now())); true
}
fn unhex(s: &str) -> Option<Vec<u8>> { if s.len() % 2 != 0 { return None } (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect() }
/// The hub's rule for `revoked` (auth.rs): anything but false, null, 0 and "".
fn truthy(v: &Value) -> bool { match v { Value::Null => false, Value::Bool(b) => *b, Value::Number(n) => n.as_f64().map_or(true, |f| f != 0.0), Value::String(s) => !s.is_empty(), _ => true } }

pub fn run(o: Opts) -> i32 {
    let d = Dir::of(&o.home); d.make();
    let lock = match OpenOptions::new().create(true).write(true).truncate(false).open(d.path("lock")) { Ok(f) => f, Err(e) => { say(&format!("cannot use {}: {e}", d.0.display())); return 1 } };
    if lock.try_lock().is_err() { say(&format!("a guard already runs for {}", o.home.display())); return 3 }
    {
        use std::io::Write;
        let _ = lock.set_len(0);
        let _ = (&lock).write_all(format!("{}\n", std::process::id()).as_bytes());
    }
    let prev_guard = d.json("status.json")["guardPid"].as_u64().and_then(|n| u32::try_from(n).ok());
    reap_ghost_guard_pid(prev_guard, &o.home);
    let _ = fs::remove_file(d.path("request"));
    let _ = fs::remove_dir_all(d.path(KEPT)); // an update its guard did not see the end of
    sys::watch_stop();
    if let Some(p) = &o.pidfile { let _ = fs::write(p, format!("{}\n", std::process::id())); }
    if o.default_home { if let Some(p) = crate::store::pointer() { if let Some(dir) = p.parent() { let _ = fs::create_dir_all(dir); } let _ = fs::write(p, o.home.to_string_lossy().as_bytes()); } }
    let _ = d.put("launch.json", &json!({"home": o.home, "port": o.port, "host": o.host, "builds": o.builds, "log": o.log, "pidfile": o.pidfile, "mem": o.mem, "default": o.default_home, "hubArgs": o.hub_args,
        "env": std::env::vars().filter(|(k, _)| k.starts_with("BACKPLANE_GUARD_") || (cfg!(windows) && k.eq_ignore_ascii_case("BACKPLANE_PREFIX")) || ["BACKPLANE_HTTPS_PORT", "BACKPLANE_NO_UPDATE", "BACKPLANE_AGENTS", "BACKPLANE_COPY", "BACKPLANE_SIDE_BY_SIDE"].contains(&k.as_str())).map(|(k, v)| (k, Value::String(v))).collect::<serde_json::Map<_, _>>()}).to_string());
    let b = o.builds.clone().map(Builds);
    let _guard_lock = match o.builds.as_ref() {
        Some(p) => {
            let r = crate::appkeep::try_with_state_lock(p, || -> std::io::Result<std::fs::File> {
                let f = OpenOptions::new().create(true).write(true).truncate(false).open(p.join(".guard.lock"))?;
                f.lock_shared()?;
                Ok(f)
            }).and_then(|inner| inner);
            match r {
                Ok(f) => Some(f),
                Err(e) => { say(&format!("cannot lock {}: {e}", p.display())); return 1 }
            }
        }
        None => None,
    };
    let mut build = o.build.clone();
    if build.is_empty() { build = b.as_ref().map_or(String::new(), Builds::current); }
    let bad = b.as_ref().map_or(vec![], Builds::bad);
    let t = Tuning { tries: env("BACKPLANE_GUARD_TRIES", 3) as usize, window: env("BACKPLANE_GUARD_WINDOW", 600), pause: env("BACKPLANE_GUARD_PAUSE", 1), machine_pause: env("BACKPLANE_GUARD_MACHINE_PAUSE", 5), rescue_retry: env("BACKPLANE_GUARD_RESCUE_RETRY", 120) };
    let tm = Times { probe: env("BACKPLANE_GUARD_PROBE", 5), misses: env("BACKPLANE_GUARD_MISSES", 6) as u32, stable: env("BACKPLANE_GUARD_STABLE", 60), stall: env("BACKPLANE_GUARD_STALL", 300), boot: env("BACKPLANE_GUARD_BOOT", 900), floor: env("BACKPLANE_GUARD_MIN_FREE", 1 << 30), warn: env("BACKPLANE_DISK_WARN_GB", 75).saturating_mul(1_000_000_000) };
    let mode = if o.safe { Mode::Safe } else { Mode::Normal };
    let rescue_state = plan::RescueState { active: d.open_alert("Hub is down") };
    let mut g = Guard { d, b, t, tm, build, mode, skip: vec![], hist: vec![], remote: vec![], why: String::new(), hub_pid: 0, state: "starting", stable: false, last_req: Value::Null, since: now(), probation: None, moved: false, low: vec![], space_at: None, swept: vec![], sweep: None, down: vec![], down_before: vec![], crashed: false, lock, rescue_state, _guard_lock, o };
    // a build already marked bad is not started: the newest one that is not
    if bad.contains(&g.build) { if let Some(to) = g.rollback_to() { say(&format!("{} is marked bad: starting {to}", g.build)); g.build = to; } }
    g.take_note();
    g.pin(); g.go()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn req(path: &str, method: &str, headers: Vec<(&str, String)>, body: &str) -> Req { Req { method: method.into(), path: path.into(), query: String::new(), headers: headers.into_iter().map(|(k, v)| (k.to_string(), v)).collect(), body: body.into() } }
    fn home(n: &str) -> (crate::tmp::TempDir, Dir) {
        let h = crate::tmp::dir(&format!("rescue-{n}"));
        fs::write(h.join("token"), "roottoken\n").unwrap();
        fs::write(h.join("devices-v1.json"), json!({"version":1,"devices":[{"id":"a","hash":http::sha("0123456789abcdef0123456789abcdef")},{"id":"b","hash":http::sha("ffffffffffffffffffffffffffffffff"),"revoked":true}]}).to_string()).unwrap();
        let d = Dir::of(&h); d.make(); (h, d)
    }
    fn bearer(t: &str) -> Vec<(&'static str, String)> { vec![("Authorization", format!("Bearer {t}"))] }
    #[test] fn rescue_takes_the_hub_token_and_a_live_device_and_nothing_else() {
        let (h, d) = home("auth"); let f = rescue_handler(h.to_path_buf(), d);
        assert_eq!(f(&req("/hub/status", "GET", bearer("roottoken"), "")).0, 200);
        assert_eq!(f(&req("/hub/status", "GET", bearer("0123456789abcdef0123456789abcdef"), "")).0, 200, "a paired phone");
        assert_eq!(f(&req("/hub/status", "GET", bearer("ffffffffffffffffffffffffffffffff"), "")).0, 401, "a revoked one");
        assert_eq!(f(&req("/hub/status", "GET", bearer("nope"), "")).0, 401); assert_eq!(f(&req("/hub/status", "GET", vec![], "")).0, 401);
        assert_eq!(f(&req("/hub/control", "POST", vec![], "{\"action\":\"restart\"}")).0, 401, "no credential, no restart");
        assert!(!Dir::of(&h).path("request").exists(), "and nothing was asked");
    }
    #[test] fn a_machine_signs_in_with_its_link_and_a_signature_works_once() {
        let (h, d) = home("peer"); d.put("peers.json", r#"{"peers":["p1"]}"#).unwrap();
        fs::create_dir_all(h.join("secrets/peers")).unwrap(); fs::write(h.join("secrets/peers/p1"), r#"{"secret":"abcd"}"#).unwrap();
        let ts = now(); let body = "{\"action\":\"nope\"}"; let sig = format!("sha256={}", http::hmac(&[0xab, 0xcd], format!("{ts}.{body}").as_bytes()));
        let hs = |s: String, t: u64| vec![("X-Backplane-Peer", "p1".to_string()), ("X-Backplane-Timestamp", t.to_string()), ("X-Backplane-Signature", s)];
        let seen = Mutex::new(vec![]);
        assert!(!allowed(&h, &d, &req("/hub/control", "POST", hs("sha256=00".into(), ts), body), &seen), "a wrong signature");
        assert!(!allowed(&h, &d, &req("/hub/control", "POST", hs(sig.clone(), ts - 1000), body), &seen), "a stale time");
        assert!(allowed(&h, &d, &req("/hub/control", "POST", hs(sig.clone(), ts), body), &seen));
        assert!(!allowed(&h, &d, &req("/hub/control", "POST", hs(sig, ts), body), &seen), "a replay");
        d.put("peers.json", r#"{"peers":[]}"#).unwrap(); let ts2 = now() + 1; let sig2 = format!("sha256={}", http::hmac(&[0xab, 0xcd], format!("{ts2}.{body}").as_bytes()));
        assert!(!allowed(&h, &d, &req("/hub/control", "POST", hs(sig2, ts2), body), &seen), "a link that is no longer the owner's");
    }
    #[test] fn lock_ownership_detects_removed_or_replaced_lock_file() {
        let (_h, d) = home("lock-own");
        let p = d.path("lock");
        let lock = OpenOptions::new().create(true).write(true).truncate(false).open(&p).unwrap();
        lock.try_lock().unwrap();
        assert!(sys::same_file(&lock, &p));
        let aside = d.path("lock.old");
        fs::rename(&p, &aside).unwrap();
        assert!(!sys::same_file(&lock, &p), "missing lock path is no longer owned");
        let replacement = OpenOptions::new().create(true).write(true).truncate(false).open(&p).unwrap();
        drop(replacement);
        assert!(!sys::same_file(&lock, &p), "recreated lock path is a different file");
    }
    #[cfg(unix)] #[test] fn end_pid_escalates_to_sigkill_when_term_and_abort_are_ignored() {
        for bad in [0, 1, std::process::id(), (i32::MAX as u32) + 1, u32::MAX] {
            assert!(!end_pid(bad, Duration::from_millis(10), Duration::from_millis(10), Duration::from_millis(10)), "must refuse pid {bad}");
        }
        let dir = crate::tmp::dir("end-pid");
        let marker = dir.join("ready");
        let mut child = Command::new("sh")
            .args(["-c", r#"trap '' TERM ABRT; printf ready > "$1"; exec sleep 30"#, "sh"])
            .arg(&marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !marker.exists() {
            assert!(Instant::now() < deadline, "child never armed signal traps");
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid = child.id();
        let reaper = std::thread::spawn(move || child.wait().unwrap());
        let dead = end_pid(pid, Duration::from_millis(150), Duration::from_millis(150), Duration::from_secs(2));
        let status = reaper.join().unwrap();
        assert!(dead, "end_pid must finish once SIGKILL reaps the child");
        assert_eq!(sys::signal_of(&status), Some(libc::SIGKILL));
    }

    #[cfg(unix)]
    #[test]
    fn reap_ghost_guard_pid_kills_blocked_signal_ghost_guard_and_spares_other_homes() {
        let dir = crate::tmp::dir("ghost-guard");
        let target_home = dir.join("target-home");
        let other_home = dir.join("other-home");
        fs::create_dir_all(&target_home).unwrap();
        fs::create_dir_all(&other_home).unwrap();

        let fake_guard = dir.join("backplane");
        crate::tmp::exe(&fake_guard, "#!/bin/sh\ntrap '' TERM ABRT\nprintf ready > \"$6\"\nread _dummy\n");

        let target_marker = dir.join("target.ready");
        let other_marker = dir.join("other.ready");
        let mut target = Command::new(&fake_guard)
            .args(["hub", "run", "--home"])
            .arg(&target_home)
            .args(["--marker"])
            .arg(&target_marker)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut other = Command::new(&fake_guard)
            .args(["hub", "run", "--home"])
            .arg(&other_home)
            .args(["--marker"])
            .arg(&other_marker)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while !target_marker.exists() || !other_marker.exists() {
            assert!(Instant::now() < deadline, "fake guards never armed traps");
            std::thread::sleep(Duration::from_millis(10));
        }

        // Guard for a different home must not be touched
        let _other_stdin = other.stdin.take().unwrap();
        assert!(!reap_ghost_guard_pid(Some(other.id()), &target_home));
        assert!(other.try_wait().unwrap().is_none(), "other home's guard must stay alive");

        // Ghost guard for target_home with SIGTERM/SIGABRT blocked is recognized and reaped via SIGKILL escalation
        let _target_stdin = target.stdin.take().unwrap();
        let target_pid = target.id();
        let reaper = std::thread::spawn(move || target.wait().unwrap());
        assert!(reap_ghost_guard_pid_with(Some(target_pid), &target_home, Duration::from_millis(150), Duration::from_millis(150), Duration::from_secs(2)));
        let status = reaper.join().unwrap();
        assert_eq!(sys::signal_of(&status), Some(libc::SIGKILL));
        drop(_target_stdin);

        drop(_other_stdin);
        let _ = other.kill();
        let _ = other.wait();
    }
}
