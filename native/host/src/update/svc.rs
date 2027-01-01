//! The hub's updater: `update.check`, `update.status`, `app.update`, `update.now`, `update.cancel`, `update.later`, the hourly check, and what every client is told (info `update.status`, one JSON line; the clients draw it and decide nothing).
//!
//! Only a hub the guard runs from a builds folder updates itself (`BACKPLANE_BUILDS`); a package install or a hub run from a plain folder says `update: "package"` and does nothing here.
//! An update never cuts a turn: "install" is a wish that is carried out once no turn runs, whoever asked and from wherever.
use super::{fold, rel, run::{self, part}};
use crate::{api::{Caller, Fut, RpcHandler, Ticker}, hub::{now_ms, Hub}, proc::{self, Kind}};
use serde_json::{json, Value};
use std::{fs, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering::SeqCst}, Arc, Mutex}};

const EVERY: u64 = 3600;
const GRACE: u64 = 72 * 3600;

// EXPECT is written on staging, never on a repeat verification. Its age survives restarts.
fn within_grace(expect: &Path, now: u64) -> bool {
    let staged = fs::metadata(expect).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
    staged.is_none_or(|at| now.saturating_sub(at) < GRACE)
}

/// A test hub never reads BACKPLANE_BUILDS: an agent's shell inherits the person's (the dev hub sets it), and a test hub would then take their builds folder for its
/// own (update.check said "off", not "package", and the hourly check would look at the real builds). A test that wants one sets BACKPLANE_TEST_BUILDS.
pub fn builds() -> Option<PathBuf> { std::env::var_os(if cfg!(test) { "BACKPLANE_TEST_BUILDS" } else { "BACKPLANE_BUILDS" }).filter(|v| !v.is_empty()).map(PathBuf::from) }
/// `BACKPLANE_NO_UPDATE=1`, or a copy of a real log, which acts on nothing outside its home. A test build reads BACKPLANE_TEST_NO_UPDATE instead, for the same
/// reason as `builds`: agent shells inherit BACKPLANE_NO_UPDATE=1 from the dev hub.
pub(super) fn off() -> bool { crate::copy::on() || std::env::var(if cfg!(test) { "BACKPLANE_TEST_NO_UPDATE" } else { "BACKPLANE_NO_UPDATE" }).map_or(false, |v| v == "1") }
/// The feed. A flag or the environment may change it, never a setting: any paired client can write a setting, and this names what a hub runs next. The signature still has to match.
pub(crate) fn feed() -> String { std::env::var("BACKPLANE_UPDATE_FEED").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| run::FEED.to_string()) }

/// What every client shows. `state`: package, off, idle, checking, available (its download was cancelled), downloading, verifying (the sum, unpacking), waiting (for
/// work to finish or changes to be saved), ready (staged, installed when the person says so), installing, failed. `done` of `total` bytes, `speed` bytes a second: while downloading or verifying.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Status { pub state: String, pub current: String, pub available: String, pub channel: String, pub note: String, pub checked: u64, pub done: u64, pub total: u64, pub speed: u64,
    /** ready: the person has said Later already */ pub held: bool }

/// What a download brings a second, over its last five seconds.
#[derive(Default)]
struct Rate(std::collections::VecDeque<(std::time::Instant, u64)>);
impl Rate {
    fn add(&mut self, at: std::time::Instant, done: u64) -> u64 {
        if self.0.back().is_some_and(|b| done < b.1) { self.0.clear() } // begun again from zero
        self.0.push_back((at, done));
        while self.0.len() > 2 && at.duration_since(self.0[0].0).as_secs() > 5 { self.0.pop_front(); }
        let (t, d) = self.0[0]; let s = at.duration_since(t).as_secs_f64();
        if s < 0.5 { 0 } else { ((done - d) as f64 / s) as u64 }
    }
}

/// What the person said no to, kept over a restart (`update/hold`): the download of a build (Cancel), or its install (Later). It is about that build only: a newer one
/// goes its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum No { Download, Install }
fn hold_path(hub: &Hub) -> PathBuf { hub.cfg.home.join("update").join("hold") }
fn hold(hub: &Hub) -> Option<(No, String)> {
    let l = lines_of(&hold_path(hub)).into_iter().next()?; let (k, tag) = l.split_once(' ')?;
    Some((match k { "cancel" => No::Download, "later" => No::Install, _ => return None }, tag.to_string()))
}

/// Whether a turn is running anywhere. Queued work counts through its running turn; between turns an update may go.
pub fn busy<'a>(mut turns: impl Iterator<Item = &'a str>) -> bool { turns.any(|t| t == "running") }
/// The hourly check is due: never checked, or an hour on. A clock that went back does not stop it for good.
pub fn due(now: u64, last: u64) -> bool { last == 0 || now < last || now - last >= EVERY }

pub(crate) fn curl_for_feed(url: &str, feed_url: &str, out: &Path, max: u64) -> Result<(), String> {
    let https = run::curl_url_ok(url, feed_url)?;
    let mut c = proc::std_cmd(Kind::Net, "curl");
    c.args(run::curl_args(https, max, "backplane-hub")).arg("-o").arg(out).arg("--").arg(url);
    let o = c.output().map_err(|e| format!("curl: {e}"))?;
    if o.status.success() { Ok(()) } else { Err(format!("could not reach the release feed (curl {})", o.status.code().unwrap_or(-1))) }
}
pub(crate) fn curl(url: &str, out: &Path, max: u64) -> Result<(), String> { curl_for_feed(url, &feed(), out, max) }
/// An update's archive: goes on from the part of it that is there (`part::fetch`).
fn curl_part(url: &str, out: &Path, size: u64, stop: &(dyn Fn() -> bool + Sync)) -> Result<(), String> {
    let https = run::curl_url_ok(url, &feed())?;
    part::fetch(&|a| { let mut c = proc::std_cmd(Kind::Net, "curl"); c.args(a); c }, https, "backplane-hub", url, out, size, &|| out.parent().and_then(crate::files::kicad::install::free_bytes), stop)
}
/// Listed and checked (`run::members_ok`) before anything is written, then unpacked owning nothing but what this hub owns.
/// A zip (a Windows build, `run::stage` names it `archive.zip`) goes through Windows' own `tar.exe`, bsdtar, which reads zip and lists it the same way;
/// Git's GNU tar, often first on PATH there, reads no zip.
pub(super) fn tar(a: &Path, d: &Path) -> Result<(), String> {
    let zip = a.extension().is_some_and(|e| e == "zip");
    let prog = tar_program(); let z = if zip { "" } else { "z" };
    let list = |flag: &str| -> Result<String, String> {
        let o = proc::std_cmd(Kind::Local, &prog).arg(flag).arg(a).env("LC_ALL", "C").output().map_err(|e| format!("tar: {e}"))?;
        if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) } else { Err("the archive would not unpack".into()) }
    };
    run::members_ok(&list(&format!("-t{z}f"))?, &list(&format!("-tv{z}f"))?)?;
    let o = proc::std_cmd(Kind::Local, &prog).args(["--no-same-owner", "--no-same-permissions", &format!("-x{z}f")]).arg(a).arg("-C").arg(d).output().map_err(|e| format!("tar: {e}"))?;
    if o.status.success() { Ok(()) } else { Err("the archive would not unpack".into()) }
}
fn tar_program() -> std::ffi::OsString {
    if cfg!(windows) { if let Some(r) = std::env::var_os("SystemRoot") { return std::path::Path::new(&r).join("System32").join("tar.exe").into() } }
    "tar".into()
}
/// `BAD`, the guard's list: id, tab, why.
fn bad_lines(builds: &Path) -> Vec<(String, String)> {
    fs::read_to_string(builds.join("BAD")).unwrap_or_default().lines().filter_map(|l| { let (i, w) = l.split_once('\t').unwrap_or((l, "")); (!i.is_empty()).then(|| (i.to_string(), w.to_string())) }).collect()
}
fn lines_of(p: &Path) -> Vec<String> { fs::read_to_string(p).unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect() }
fn prune(home: &Path, b: &Path) {
    if !b.join("builds").is_dir() { return }
    let au = b.join("app-update");
    if fs::create_dir_all(&au).is_err() { return }
    let Ok(_state_lock) = fs::OpenOptions::new().create(true).truncate(false).write(true).open(au.join("state.lock"))
        .and_then(|f| f.lock().map(|()| f)) else { return };
    let Ok(rd) = fs::read_dir(b.join("builds")) else { return };
    let mut all = Vec::new();
    for e in rd {
        let Ok(e) = e else { return };
        all.push(e.file_name().to_string_lossy().into_owned());
    }
    let Ok(raw_cur) = fs::read_to_string(b.join("CURRENT")) else { return };
    let Some(cur) = run::valid_current(&raw_cur) else { return };
    if !b.join("builds").join(&cur).is_dir() { return }
    let mut pins = Vec::new();
    match fs::read_dir(b.join(".pins")) {
        Ok(rd) => {
            for e in rd {
                let Ok(e) = e else { return };
                match fs::read_to_string(e.path()) {
                    Ok(s) => pins.extend(s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty())),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return,
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return,
    }
    match fs::read_to_string(au.join("next")) {
        Ok(raw) => {
            let Some(n) = run::valid_current(&raw) else { return };
            pins.push(n);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return,
    }
    match fs::read_to_string(au.join("trial")) {
        Ok(raw) => {
            let Some((tag, from)) = run::valid_trial_tags(&raw) else { return };
            pins.push(tag);
            pins.push(from);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return,
    }
    let Ok(app_good) = run::try_tag_list(&au.join("good")) else { return };
    pins.extend(app_good[app_good.len().saturating_sub(3)..].iter().cloned());
    let Ok(guard_good) = run::try_tag_list(&home.join("guard/good")) else { return };
    for x in run::prunable(&all, &cur, &pins, &guard_good) { if rel::tag_ok(&x) { let _ = fs::remove_dir_all(b.join("builds").join(x)); } }
}

#[derive(Default)]
/// `forced`: the person pressed Update now, so running turns do not hold it (they continue after the restart, as any restart's do).
pub struct Updates { bundles: super::bundles::Schedule, st: Mutex<Status>, working: AtomicBool, wanted: AtomicBool, forced: AtomicBool,
    /// The person cancelled the download that runs.
    cancel: AtomicBool, last: Mutex<u64>,
    /// Honor this choice even while writing it, or if the write fails.
    local_hold: Mutex<Option<(No, String)>>,
    /// A download that stopped goes on at this time, not before (0: none).
    next: Mutex<u64>,
    /// The staged build that was given its fold (`fold.rs`): one for each, however it ended. `no_fold`: switched off.
    folded: Mutex<String>, no_fold: bool,
    /// One fold at a time: held by the one that runs. `since`: the first tick of this hub's clock.
    folding: tokio::sync::Mutex<()>, since: std::sync::OnceLock<std::time::Instant> }
impl Updates {
    fn hold(&self, hub: &Hub) -> Option<(No, String)> {
        let pending = self.local_hold.lock().unwrap().clone();
        pending.or_else(|| hold(hub))
    }
    fn set_hold(&self, hub: &Hub, to: Option<(No, &str)>) {
        let p = hold_path(hub);
        *self.local_hold.lock().unwrap() = to.map(|(k, tag)| (k, tag.to_owned()));
        let Some((k, tag)) = to else { let _ = fs::remove_file(p); return };
        let _ = fs::create_dir_all(hub.cfg.home.join("update"));
        if let Err(e) = fs::write(p, format!("{} {tag}\n", if k == No::Download { "cancel" } else { "later" })) {
            eprintln!("update: could not keep the choice for {tag} across a restart: {e}")
        }
    }
    fn pending_path(hub: &Hub) -> PathBuf { hub.cfg.home.join("update").join("pending") }
    async fn tell(&self, hub: &Arc<Hub>, f: impl FnOnce(&mut Status)) {
        let (line, moved) = { let mut s = self.st.lock().unwrap(); let was = serde_json::to_string(&*s).unwrap_or_default(); f(&mut s); if !matches!(s.state.as_str(), "downloading" | "verifying") { (s.done, s.total, s.speed) = (0, 0, 0) } if s.state != "ready" { s.held = false } let now = serde_json::to_string(&*s).unwrap_or_default(); let moved = now != was; (now, moved) };
        hub.set_info("update.status", &line).await;
        if moved { hub.bump_views() } // an info key is not in the log: an open Settings asks again only when told to
    }
    /// The channel set in Settings, else `BACKPLANE_UPDATE_CHANNEL` (a Boat made by a beta hub starts on beta: net/alwayson/make.rs), else stable.
    async fn channel(hub: &Hub) -> String {
        let set = hub.setting("update.channel").await.unwrap_or_default();
        let raw = if set.trim().is_empty() { std::env::var("BACKPLANE_UPDATE_CHANNEL").unwrap_or_default() } else { set };
        rel::channel(&raw).to_string()
    }
    /// Whether the hub updates itself without being asked (Settings).
    async fn silent(hub: &Hub) -> bool { super::fleet::silent_app_on(&hub.setting(super::fleet::SETTING_SILENT_APP).await.unwrap_or_default()) }
    /// Nobody wants the build of a pass begun on `channel` any more: another channel was chosen, or updates were switched off (`silent`: they were on then)
    /// and no person asked for this one.
    async fn unwanted(&self, hub: &Hub, channel: &str, silent: bool) -> bool { Self::channel(hub).await != channel || (silent && !self.wanted.load(SeqCst) && !Self::silent(hub).await) }
    /// Retry a partial download as before. Permission to interrupt a turn lasts only for the current attempt.
    fn failed(&self, now: u64, before: u64, held: u64) {
        self.forced.store(false, SeqCst);
        let gained = held >= before + part::GAIN;
        if gained { *self.next.lock().unwrap() = now + part::SOON } else if held > 0 && self.wanted.load(SeqCst) { *self.next.lock().unwrap() = now + EVERY } else { self.wanted.store(false, SeqCst) }
    }
    async fn turns_run(hub: &Arc<Hub>) -> bool { let g = hub.model().await; busy(g.threads.values().map(|t| t.turn.as_str())) }
    async fn dialogs_open(_hub: &Arc<Hub>) -> bool { crate::statehost::policies().and_then(|p| p.with_state(|st| st.asks.values().any(|(_, open)| *open))).unwrap_or(false) }

    /// At start: what this install is, and how an update asked for before the restart ended.
    pub async fn start(self: &Arc<Self>, hub: &Arc<Hub>) {
        self.bundles.check(hub, Self::now_s());
        let (current, channel) = (hub.cfg.version.clone(), Self::channel(hub).await);
        let Some(b) = builds() else { return self.tell(hub, |s| { s.state = "package".into(); s.current = current; s.channel = channel; }).await };
        hub.set_info("update", "managed").await;
        let mut state = if off() { "off" } else { "idle" }.to_string(); let (mut note, mut available) = (String::new(), String::new());
        let p = Self::pending_path(hub);
        if let Some(tag) = lines_of(&p).into_iter().next() {
            match run::outcome(&tag, &current, &bad_lines(&b)) {
                run::Outcome::Installed => { note = format!("Updated to {tag}."); let _ = fs::remove_file(&p); prune(&hub.cfg.home, &b); }
                run::Outcome::RolledBack(why) => { state = "failed".into(); note = if why.is_empty() { format!("{tag} failed its health check, so this build stayed.") } else { format!("{tag} failed its health check, so this build stayed: {why}") }; let _ = fs::remove_file(&p); }
                // not yet: the guard has not moved to it, and has not given up on it. Neither done nor failed: the pending line stays, and the next start asks again.
                run::Outcome::Waiting => { state = "installing".into(); available = tag.clone(); note = format!("{tag} has not started yet."); }
            }
        }
        // what the person put off before the restart is still there to take up
        if state == "idle" { match self.hold(hub) {
            Some((k, tag)) if rel::tag_ok(&tag) && rel::Ver::parse(&tag).newer(&rel::Ver::parse(&current)) => {
                state = if k == No::Install && b.join("builds").join(&tag).is_dir() { "ready" } else { "available" }.into(); available = tag;
            }
            Some(_) => self.set_hold(hub, None),
            None => {}
        } }
        self.tell(hub, |s| { s.state = state; s.current = current; s.channel = channel; s.note = note; s.available = available; s.held = s.state == "ready"; }).await;
        // (a copy of a log touches nothing outside its home)
        if off() && !crate::copy::on() { let _ = tokio::task::spawn_blocking(move || part::forget(&b)).await; }
    }

    /// One pass: look, and when `install` is wanted and no turn runs, fetch and hand over. A pass already going is left to finish.
    pub async fn pass(self: &Arc<Self>, hub: &Arc<Hub>, now: u64) {
        let Some(b) = builds() else { return };
        if off() || self.working.swap(true, SeqCst) { return }
        self.cancel.store(false, SeqCst);
        let channel = Self::channel(hub).await; let current = hub.cfg.version.clone(); *self.last.lock().unwrap() = now; *self.next.lock().unwrap() = 0;
        let (silent, before) = (Self::silent(hub).await, part::held(&b));
        self.tell(hub, |s| { s.state = "checking".into(); s.channel = channel.clone(); s.note.clear(); }).await;
        let scratch = hub.cfg.home.join("update"); let (c2, ch2, b2, s2) = (current.clone(), channel.clone(), b.clone(), scratch.clone());
        let found = tokio::task::spawn_blocking(move || -> Result<Option<run::Found>, String> {
            fs::create_dir_all(&s2).map_err(|e| e.to_string())?;
            let target = rel::target().ok_or("no build is made for this machine")?;
            let list = s2.join("releases.json"); curl(&feed(), &list, 8 << 20)?;
            let l = run::listing(&fs::read(&list).map_err(|e| e.to_string())?)?;
            let bad: Vec<String> = bad_lines(&b2).into_iter().map(|x| x.0).collect();
            let found = run::find(&run::Ask { current: &c2, channel: &ch2, target, keys: &rel::keys(), bad: &bad }, &l, &s2, &curl)?;
            if found.is_none() { part::forget(&b2) }
            Ok(found)
        }).await.unwrap_or_else(|e| Err(e.to_string()));
        let at = now;
        let found = match found {
            Err(e) => { self.failed(now, before, before); self.tell(hub, |s| { s.state = "failed".into(); s.note = e; s.checked = at; }).await; self.working.store(false, SeqCst); return } // the person presses again, or the next hour comes: no retry every minute
            Ok(None) => { self.forced.store(false, SeqCst); self.wanted.store(false, SeqCst); self.tell(hub, |s| { s.state = "idle".into(); s.available.clear(); s.checked = at; }).await; self.working.store(false, SeqCst); return }
            Ok(Some(f)) => f,
        };
        let tag = found.tag.clone();
        match self.hold(hub) {
            Some((_, t)) if t != tag => self.set_hold(hub, None),
            // cancelled, and nobody has asked for it since
            Some((No::Download, _)) if !self.wanted.load(SeqCst) => { self.tell(hub, |s| { s.state = "available".into(); s.available = tag; s.checked = at; }).await; self.working.store(false, SeqCst); return }
            _ => {}
        }
        // here already: only looked over. Whether all of it is here decides between the two states from then on
        let (total, mut whole, mut rate) = (found.asset.size, b.join("builds").join(&tag).is_dir(), Rate::default());
        let t = tag.clone(); let first = if whole { "verifying" } else { "downloading" };
        self.tell(hub, |s| { s.state = first.into(); s.available = t; s.checked = at; s.done = 0; s.total = total; s.speed = 0; }).await;
        let (f2, b3) = (found.clone(), b.clone());
        let stop = Arc::new(AtomicBool::new(false)); let s3 = stop.clone();
        let mut job = tokio::task::spawn_blocking(move || run::stage(&f2, &b3, &|u, o, n| curl_part(u, o, n, &|| s3.load(SeqCst)), &tar));
        let mut looks = 0u32;
        let staged = loop { tokio::select! {
            r = &mut job => break r.unwrap_or_else(|e| Err(e.to_string())),
            _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {
                looks += 1;
                if self.cancel.load(SeqCst) { stop.store(true, SeqCst) }
                if looks % 4 != 0 || stop.load(SeqCst) { continue }
                if self.unwanted(hub, &channel, silent).await { stop.store(true, SeqCst); continue }
                let done = part::held(&b).min(total);
                if done > 0 { whole = done >= total }
                let speed = rate.add(std::time::Instant::now(), done);
                self.tell(hub, |s| { (s.done, s.speed) = if whole { (total, 0) } else { (done, speed) }; s.state = if whole { "verifying" } else { "downloading" }.into(); }).await;
            }
        } };
        if self.cancel.swap(false, SeqCst) { return self.cancelled(hub, tag).await }
        if stop.load(SeqCst) || self.unwanted(hub, &channel, silent).await { return self.let_go(hub, &b).await }
        if let Err(e) = staged {
            self.failed(Self::now_s(), before, part::held(&b));
            self.tell(hub, |s| { s.state = "failed".into(); s.note = e; }).await;
            self.working.store(false, SeqCst); return
        }
        if self.rests(hub, &tag).await { return self.rest(hub, tag, now).await }
        self.fold(hub, &b, &tag, &channel, silent, fold::CAP).await;
        if self.unwanted(hub, &channel, silent).await { return self.let_go(hub, &b).await }
        self.hand_over(hub, tag, now).await
    }
    /// The person cancelled the download: nothing fetches this build again until they ask. What is here of it stays, so it goes on from there then.
    async fn cancelled(&self, hub: &Arc<Hub>, tag: String) {
        self.wanted.store(false, SeqCst); self.forced.store(false, SeqCst); *self.next.lock().unwrap() = 0;
        self.set_hold(hub, Some((No::Download, &tag)));
        self.tell(hub, |s| { s.state = "available".into(); s.available = tag; s.note.clear(); }).await;
        self.working.store(false, SeqCst);
    }
    /// Whether the staged build waits for the person's word: they said Later, or updates by themselves are off and they have only had it looked for.
    async fn rests(&self, hub: &Hub, tag: &str) -> bool {
        if self.forced.load(SeqCst) { return false }
        self.hold(hub).is_some_and(|(k, t)| k == No::Install && t == tag) || (!self.wanted.load(SeqCst) && !Self::silent(hub).await)
    }
    async fn rest(&self, hub: &Arc<Hub>, tag: String, at: u64) {
        self.wanted.store(false, SeqCst); let held = self.hold(hub).is_some_and(|h| h.1 == tag);
        self.tell(hub, |s| { s.state = "ready".into(); s.available = tag; s.note.clear(); s.checked = at; s.held = held; }).await;
        self.working.store(false, SeqCst);
    }
    /// The person asked for the update (whatever they said of this one before): it goes on, and installs once it may.
    pub(super) fn asked(&self, hub: &Hub) { self.set_hold(hub, None); self.wanted.store(true, SeqCst); }
    /// Later: a build that waits to install waits for the person from now on.
    async fn later(&self, hub: &Arc<Hub>) {
        let tag = { let s = self.st.lock().unwrap(); if !matches!(s.state.as_str(), "waiting" | "ready") { return } s.available.clone() };
        self.set_hold(hub, Some((No::Install, &tag))); self.wanted.store(false, SeqCst); self.forced.store(false, SeqCst);
        self.tell(hub, |s| { s.state = "ready".into(); s.note.clear(); s.held = true; }).await;
    }
    /// Nobody wants this pass's build any more.
    async fn let_go(&self, hub: &Arc<Hub>, b: &Path) {
        self.forced.store(false, SeqCst);
        // off: nothing is kept for it. Another channel: the next tick looks there
        if Self::silent(hub).await || self.wanted.load(SeqCst) { *self.next.lock().unwrap() = Self::now_s() } else { let b = b.to_path_buf(); let _ = tokio::task::spawn_blocking(move || part::forget(&b)).await; }
        self.tell(hub, |s| { s.state = "idle".into(); s.available.clear(); }).await;
        self.working.store(false, SeqCst);
    }
    /// The staged build folds the log for its start, once, while this hub serves. "Update now" does without, and ends one that runs; so does a build no longer wanted.
    /// Nothing here can fail an update: whatever happens, the pass goes on.
    async fn fold(&self, hub: &Arc<Hub>, b: &Path, tag: &str, channel: &str, silent: bool, cap: std::time::Duration) {
        if self.no_fold || self.forced.load(SeqCst) { return }
        let _one = self.folding.lock().await; // (`early` ends at once when the build is no longer "ready", and lets go)
        if std::mem::replace(&mut *self.folded.lock().unwrap(), tag.to_string()) == tag { return }
        // "waiting": the state in which the clients offer Update now
        self.tell(hub, |s| { s.state = "waiting".into(); s.available = tag.to_string(); s.note = format!("Downloaded {tag} — getting ready to install."); }).await;
        self.folds(hub, b, tag, cap, || self.unwanted(hub, channel, silent)).await;
    }
    /// A build that waits for the person's word folds as well, so that "Update now" finds it done: once for each, when this hub has been up for a while and no fold or check of ours runs or is
    /// still to come. The state stays "ready". It ends when the build is no longer that; what is saved stays, and whichever fold comes next goes on from there.
    async fn early(&self, hub: &Arc<Hub>, b: &Path, up: std::time::Duration, cap: std::time::Duration) {
        let ready = || { let s = self.st.lock().unwrap(); (s.state == "ready").then(|| s.available.clone()) };
        let Some(tag) = ready() else { return };
        if self.no_fold || up < fold::SETTLED || self.forced.load(SeqCst) || *self.folded.lock().unwrap() == tag || crate::prefold::busy(&hub.cfg.home) { return }
        let Ok(_one) = self.folding.try_lock() else { return };
        *self.folded.lock().unwrap() = tag.clone();
        if self.folds(hub, b, &tag, cap, || std::future::ready(ready().as_ref() != Some(&tag))).await { self.folded.lock().unwrap().clear() }
    }
    /// Starts the fold and waits for its end. True: it was ended before its own, by "Update now" or because `over` said so (asked once a second).
    async fn folds<F: std::future::Future<Output = bool>>(&self, hub: &Arc<Hub>, b: &Path, tag: &str, cap: std::time::Duration, over: impl Fn() -> F) -> bool {
        let stop = Arc::new(AtomicBool::new(false));
        let mut end = fold::start(&b.join("builds").join(tag).join(format!("backplane-hub{}", std::env::consts::EXE_SUFFIX)), &hub.cfg.home, cap, stop.clone());
        let mut looks = 0u32;
        let how = loop { tokio::select! {
            r = &mut end => break r.unwrap_or_else(|_| "did not start: no thread".into()),
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {
                looks += 1;
                if !self.forced.load(SeqCst) && (looks % 10 != 0 || !over().await) { continue }
                stop.store(true, SeqCst); // killed within 50 ms; one the kernel is slow to end is not waited for
                break tokio::time::timeout(std::time::Duration::from_secs(1), &mut end).await.ok().and_then(Result::ok).unwrap_or_else(|| "ended for the update".into())
            }
        } };
        eprintln!("update: {tag} folding the log before the switch: {how}");
        stop.load(SeqCst)
    }
    // Only the automatic handoff waits for these. Never hold a lock across editor IPC.
    async fn wait_for(&self, hub: &Arc<Hub>, tag: &str, now: u64) -> Option<&'static str> {
        if self.wanted.load(SeqCst) || self.forced.load(SeqCst) { return None }
        if builds().is_some_and(|b| !within_grace(&b.join("builds").join(tag).join("EXPECT"), now)) { return None }
        if hub.rpc_for("editor.kicad.attach").is_some() && crate::files::kicad::embed::any_unsaved() { return Some("KiCad changes are saved or discarded") }
        if hub.rpc_for("editor.solidcraft.attach").is_some() &&
            tokio::time::timeout(std::time::Duration::from_secs(4), crate::solidcraft::embed::may_lose_edits()).await.unwrap_or(true) {
            return Some("SolidCraft changes are saved or discarded")
        }
        if let Some(a) = crate::agents::handle().filter(|a| Arc::ptr_eq(&a.hub, hub)) {
            if !a.world().await.bg_waiting().is_empty() { return Some("the agent’s background work finishes") }
        }
        #[cfg(unix)]
        if let Some(t) = crate::term::get(hub) {
            if t.foreground_job().await { return Some("the foreground terminal program finishes") }
        }
        None
    }
    /// The build is staged: the guard is asked for it, once no turn runs.
    async fn hand_over(&self, hub: &Arc<Hub>, tag: String, now: u64) {
        let (at, current) = (now, hub.cfg.version.clone());
        if self.rests(hub, &tag).await { return self.rest(hub, tag, now).await } // said meanwhile
        // Check idle AFTER staging so downloads happen quietly in the background and a turn starting mid-download is never cut.
        let extra = self.wait_for(hub, &tag, now).await;
        if self.rests(hub, &tag).await { return self.rest(hub, tag, now).await }
        let wait = if Self::turns_run(hub).await { Some("running turns finish") }
            else if Self::dialogs_open(hub).await { Some("open dialog closes") }
            else { extra.filter(|_| !self.wanted.load(SeqCst)) };
        let forced = self.forced.swap(false, SeqCst);
        if let Some(why) = wait.filter(|_| !forced) {
            let t = tag.clone();
            let reason = format!("Downloaded {tag} — installs when {why}.");
            self.tell(hub, |s| { s.state = "waiting".into(); s.available = t; s.note = reason.clone(); s.checked = at; }).await;
            if let Some(f) = super::fleet::of(hub) {
                f.record_silent_event(hub, None, Some(at), reason.trim_end_matches('.').into()).await;
            }
            self.working.store(false, SeqCst); return
        }
        let r = fs::write(Self::pending_path(hub), format!("{tag}\n")).map_err(|e| e.to_string()).and_then(|_| run::request(&hub.cfg.home, &format!("update-{now}"), &tag, now));
        match r {
            Ok(()) => {
                self.tell(hub, |s| { s.state = "installing".into(); }).await;
                if let Some(f) = super::fleet::of(hub) {
                    f.record_silent_event(hub, Some(super::fleet::SilentLogEntry {
                        at, scope: "app".into(), machine: hub.mirrors().here(), target: "Backplane".into(),
                        old_version: current.clone(), new_version: tag.clone(), outcome: "updated".into(),
                        note: format!("Staged {tag}"),
                    }), Some(at), String::new()).await;
                }
            }
            Err(e) => { let _ = fs::remove_file(Self::pending_path(hub)); self.tell(hub, |s| { s.state = "failed".into(); s.note = e; }).await }
        }
        self.wanted.store(false, SeqCst); self.working.store(false, SeqCst);
    }
    fn now_s() -> u64 { now_ms() / 1000 }
}

/// Registers the requests and the hourly check, then works out how the last update ended.
pub fn install(hub: &Arc<Hub>) {
    let u = Arc::new(Updates { no_fold: fold::off(std::env::var_os("BACKPLANE_NO_PREFOLD")), ..Default::default() });
    hub.register_rpc(Arc::new(Rpc(u.clone()))); hub.register_ticker(Arc::new(Hourly(u.clone())));
    super::fleet::install(hub, u.clone());
    let h = hub.clone(); tokio::spawn(async move { u.start(&h).await; });
}

pub struct Rpc(pub Arc<Updates>);
impl RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] { &["update.check", "update.status", "app.update", "update.now", "update.cancel", "update.later"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let channel = Updates::channel(hub).await; // as stored now: a change in Settings counts at once
            let status = |u: &Updates| { let s = u.st.lock().unwrap().clone(); let l = crate::present::settings::update_look(&serde_json::to_string(&s).unwrap_or_default());
                json!({"version":s.available,"channel":channel,"current":s.current,"state":s.state,"note":s.note,"checked":s.checked,"line":l.line,"canCheck":l.check,
                    "done":s.done,"total":s.total,"speed":s.speed,"progress":l.progress,"tone":l.tone,"key":l.key,"args":l.args,"buttons":l.buttons}) };
            if method == "update.cancel" { if self.0.st.lock().unwrap().state == "downloading" { self.0.cancel.store(true, SeqCst); } }
            else if method == "update.later" { self.0.later(hub).await; }
            else if method != "update.status" && builds().is_some() && !off() {
                if method != "update.check" { self.0.asked(hub); } else {
                    if self.0.hold(hub).is_some_and(|h| h.0 == No::Download) { self.0.set_hold(hub, None); }
                    // `install`: what it finds is installed too, for a client that has no button for that (the phones). Later still holds
                    if p["install"] == true { self.0.wanted.store(true, SeqCst); }
                }
                if method == "update.now" { self.0.forced.store(true, SeqCst); }
                let (u, h, now) = (self.0.clone(), hub.clone(), Updates::now_s()); tokio::spawn(async move { u.pass(&h, now).await; });
            }
            if (method == "app.update" || method == "update.now") && builds().is_none() { hub.push_all(&json!({"t":"update","error":"this install updates through its package"})); }
            vec![json!({"t":"reply","id":id,"ok":true,"result":status(&self.0)})]
        })
    }
}

pub struct Hourly(pub Arc<Updates>);
impl Ticker for Hourly {
    fn every_s(&self) -> u64 { 60 }
    fn tick<'a>(&'a self, hub: &'a Arc<Hub>, now_s: u64) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            self.0.bundles.check(hub, now_s);
            let up = self.0.since.get_or_init(std::time::Instant::now).elapsed();
            // a wish waits for the turns and open dialogs to end here, not by asking the feed each minute: GitHub allows 60 unsigned calls an hour
            let last = *self.0.last.lock().unwrap();
            let silent_on = Updates::silent(hub).await;
            let idle = !Updates::turns_run(hub).await && !Updates::dialogs_open(hub).await;
            // a download that stopped goes on at its time, not each minute (a clock that went back does not hold it)
            let next = *self.0.next.lock().unwrap(); if now_s < next && next - now_s <= EVERY { return vec![] }
            let wanted = self.0.wanted.load(SeqCst);
            // switched off, and the person has not asked for an hour: nothing is kept for it
            if !silent_on && !wanted && due(now_s, last) && !off() { if let Some(b) = builds() { let _ = tokio::task::spawn_blocking(move || part::forget(&b)).await; } }
            // Waiting for local work is not a manual request. Check it each minute without
            // polling the release feed, then verify the build again before the switch.
            let waiting = silent_on && idle && !wanted && self.0.st.lock().unwrap().state == "waiting";
            let go = (silent_on && (due(now_s, last) || next != 0)) || (wanted && idle);
            if waiting && !go && !self.0.working.load(SeqCst) {
                let (u, h) = (self.0.clone(), hub.clone());
                tokio::spawn(async move {
                    let tag = { let s = u.st.lock().unwrap(); if s.state != "waiting" { return } s.available.clone() };
                    if let Some(why) = u.wait_for(&h, &tag, now_s).await {
                        let note = format!("Downloaded {tag} — installs when {why}.");
                        if u.st.lock().unwrap().note != note {
                            u.tell(&h, |s| if s.state == "waiting" && s.available == tag { s.note = note }).await;
                        }
                    } else if u.st.lock().unwrap().state == "waiting" {
                        u.pass(&h, now_s).await;
                    }
                });
                return vec![]
            }
            if go { let (u, h) = (self.0.clone(), hub.clone()); tokio::spawn(async move { u.pass(&h, now_s).await; }); }
            else if !off() { if let Some(b) = builds() {
                let (u, h) = (self.0.clone(), hub.clone()); tokio::spawn(async move { u.early(&h, &b, up, fold::CAP).await; });
            } }
            vec![]
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn automatic_wait_ends_three_days_after_staging_even_after_restart() {
        let home = crate::plat::tmp::dir("upd-grace");
        let expect = home.join("EXPECT");
        fs::File::create(&expect).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
        assert!(within_grace(&expect, 1_000_000 + 72 * 3600 - 1));
        assert!(!within_grace(&expect, 1_000_000 + 72 * 3600));
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_handoff_waits_for_the_foreground_program() {
        use crate::{hub::Cfg, presenter::Canned};
        let home = crate::plat::tmp::dir("upd-terminal");
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        fs::create_dir_all(home.join("update")).unwrap();
        fs::create_dir_all(home.join("guard")).unwrap();
        hub.commit(&json!({"$":"ProjectCreated","id":"p","title":"P","root":home.to_string_lossy(),"at":1})).await.unwrap();
        hub.commit(&json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","at":2})).await.unwrap();
        crate::term::start(hub.clone());
        let terms = crate::term::get(&hub).unwrap();
        terms.open_shell("t", 80, 24).await;
        assert!(!terms.foreground_job().await);
        let ready = home.join("running");
        assert!(terms.input("t", format!("sh -c 'touch \"{}\"; exec sleep 30'\n", ready.display()).into_bytes()).await);
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !ready.exists() { tokio::time::sleep(std::time::Duration::from_millis(25)).await; }
        }).await.unwrap();
        let u = Updates::default();
        u.hand_over(&hub, "v2".into(), 100).await;
        let state = u.st.lock().unwrap().state.clone();
        assert_eq!(state, "waiting");
        let info = serde_json::to_string(&*u.st.lock().unwrap()).unwrap();
        assert!(crate::present::settings::update_look(&info).line.contains("terminal"));
        assert!(!home.join("guard/request").exists());
        u.asked(&hub);
        u.hand_over(&hub, "v2".into(), 101).await;
        terms.kill("t").await;
        assert!(home.join("guard/request").exists());
    }
    use super::*;
    #[tokio::test] async fn a_package_install_answers_and_changes_nothing() {
        use crate::{hub::Cfg, presenter::Canned};
        let home = crate::plat::tmp::dir("upd-pkg");
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let u = Arc::new(Updates::default()); u.start(&hub).await; let r = Rpc(u);
        let call = |m: &'static str| { let (hub, r) = (hub.clone(), &r); async move { r.call(&hub, &Caller { gen: "1".into(), client: 1 }, &json!(4), m, &json!({})).await.remove(0) } };
        let v = call("update.check").await; assert_eq!((v["result"]["version"].as_str(), v["result"]["channel"].as_str(), v["result"]["state"].as_str()), (Some(""), Some("stable"), Some("package")));
        assert_eq!((v["result"]["line"].as_str(), v["result"]["canCheck"].as_bool()), (Some("Updated by its package."), Some(false)), "the sentence every client shows");
        hub.commit(&json!({"$":"SettingSet","key":"update.channel","value":"nightly","at":1})).await.unwrap(); assert_eq!(call("update.check").await["result"]["channel"], "nightly");
        hub.commit(&json!({"$":"SettingSet","key":"update.channel","value":"beta","at":2})).await.unwrap(); assert_eq!(call("update.status").await["result"]["channel"], "beta");
        assert_eq!(call("update.now").await["ok"], true, "Update now answers like app.update");
        assert_eq!(call("app.update").await["ok"], true); assert!(!home.join("update").exists(), "a package install keeps no update files");
    }
    #[test] fn the_speed_is_that_of_the_last_seconds() {
        let (t, s) = (std::time::Instant::now(), std::time::Duration::from_secs); let mut r = Rate::default();
        assert_eq!(r.add(t, 5_000_000), 0, "what was here before is no speed");
        assert_eq!(r.add(t + s(1), 7_000_000), 2_000_000);
        for n in 2..=20 { r.add(t + s(n), 7_000_000); }
        assert_eq!(r.add(t + s(21), 7_000_000), 0, "it stands still");
        assert_eq!(r.add(t + s(22), 1_000_000), 0, "begun again"); assert_eq!(r.add(t + s(23), 4_000_000), 3_000_000);
    }
    /// Cancel and Later are about one build, hold over a restart, and end when the person asks for it.
    #[tokio::test] async fn what_the_person_put_off_waits_for_them() {
        use crate::{hub::Cfg, presenter::Canned};
        let home = crate::plat::tmp::dir("upd-hold");
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        fs::create_dir_all(home.join("update")).unwrap(); fs::create_dir_all(home.join("guard")).unwrap();
        let u = Arc::new(Updates::default()); let state = || u.st.lock().unwrap().state.clone();
        u.wanted.store(true, SeqCst); u.tell(&hub, |s| { s.state = "downloading".into(); s.done = 5; s.total = 9; }).await;
        // an open Settings page is drawn again at each step, and only then
        let r = hub.revision().await; u.tell(&hub, |s| s.done = 6).await; assert_eq!(hub.revision().await, r + 1); u.tell(&hub, |s| s.done = 6).await; assert_eq!(hub.revision().await, r + 1);
        u.cancelled(&hub, "v0.2.0".into()).await;
        assert_eq!((state().as_str(), hold(&hub), u.wanted.load(SeqCst)), ("available", Some((No::Download, "v0.2.0".into())), false)); assert_eq!(u.st.lock().unwrap().total, 0);
        u.later(&hub).await; assert_eq!(state(), "available", "nothing is staged to put off");
        u.asked(&hub); assert_eq!((hold(&hub), u.wanted.load(SeqCst)), (None, true));
        // Later, while it waits for turns: ready, not installed though no turn runs, until the person says so
        u.tell(&hub, |s| { s.state = "waiting".into(); s.available = "v0.2.0".into(); }).await;
        u.later(&hub).await; assert_eq!((state().as_str(), u.wanted.load(SeqCst)), ("ready", false));
        u.hand_over(&hub, "v0.2.0".into(), 1).await; assert_eq!(state(), "ready"); assert!(!Updates::pending_path(&hub).exists());
        assert!(!u.rests(&hub, "v0.3.0").await, "a newer one goes its own way");
        u.asked(&hub); u.hand_over(&hub, "v0.2.0".into(), 2).await; assert_eq!(state(), "installing"); assert!(Updates::pending_path(&hub).exists());
        // A directory in place of the file makes the write fail even for a privileged test.
        fs::create_dir(hold_path(&hub)).unwrap();
        let blocked = Updates::default();
        blocked.tell(&hub, |s| { s.state = "waiting".into(); s.available = "v0.3.0".into(); }).await;
        blocked.later(&hub).await;
        assert!(blocked.rests(&hub, "v0.3.0").await);
        assert!(!blocked.rests(&hub, "v0.4.0").await);
        blocked.asked(&hub);
        assert!(!blocked.rests(&hub, "v0.3.0").await);
        blocked.cancelled(&hub, "v0.3.0".into()).await;
        assert_eq!(blocked.hold(&hub), Some((No::Download, "v0.3.0".into())));
        blocked.asked(&hub);
        assert_eq!(blocked.hold(&hub), None);
        // automatic updates off, and only looked for: it waits for the word too
        hub.commit(&json!({"$":"SettingSet","key":super::super::fleet::SETTING_SILENT_APP,"value":"off","at":1})).await.unwrap();
        let u = Updates::default(); assert!(u.rests(&hub, "v0.2.0").await); u.wanted.store(true, SeqCst); assert!(!u.rests(&hub, "v0.2.0").await);
        // a cancel is heard only while something downloads
        let r = Rpc(Arc::new(Updates::default())); let who = Caller { gen: "1".into(), client: 1 };
        for (st, heard) in [("installing", false), ("verifying", false), ("downloading", true)] {
            r.0.st.lock().unwrap().state = st.into(); let v = r.call(&hub, &who, &json!(1), "update.cancel", &json!({})).await.remove(0);
            assert_eq!((v["ok"].as_bool(), r.0.cancel.load(SeqCst)), (Some(true), heard), "{st}");
        }
    }
    /// A download ends when its channel or automatic updates are no longer what they were, but not when the person asked for it; and what brought something goes on soon.
    #[tokio::test] async fn a_download_is_for_what_is_wanted_now_and_goes_on_soon() {
        use crate::{hub::Cfg, presenter::Canned};
        let home = crate::plat::tmp::dir("upd-want");
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let u = Updates::default(); let set = |k: &'static str, v: &'static str| { let hub = hub.clone(); async move { hub.commit(&json!({"$":"SettingSet","key":k,"value":v,"at":1})).await.unwrap(); } };
        assert!(!u.unwanted(&hub, "stable", true).await);
        set("update.channel", "beta").await; assert!(u.unwanted(&hub, "stable", true).await && !u.unwanted(&hub, "beta", true).await);
        set(super::super::fleet::SETTING_SILENT_APP, "off").await; assert!(u.unwanted(&hub, "beta", true).await, "switched off meanwhile");
        assert!(!u.unwanted(&hub, "beta", false).await, "off before: a check the person asked for");
        u.wanted.store(true, SeqCst); assert!(!u.unwanted(&hub, "beta", true).await, "Update now is wanted all the same");
        u.forced.store(true, SeqCst);
        u.let_go(&hub, &home).await;
        assert!(!u.forced.load(SeqCst), "the other channel cannot interrupt a running turn");
        let next = || *u.next.lock().unwrap();
        u.forced.store(true, SeqCst);
        u.failed(1000, 5, 5 + part::GAIN); assert_eq!((next(), u.wanted.load(SeqCst)), (1000 + part::SOON, true), "it brought something");
        assert!(!u.forced.load(SeqCst), "a retry is wanted but waits for idle");
        u.forced.store(true, SeqCst);
        u.failed(2000, 5, 6); assert_eq!((next(), u.wanted.load(SeqCst)), (2000 + EVERY, true), "it brought nothing: the hour, and it stays wanted");
        assert!(!u.forced.load(SeqCst), "an hourly retry cannot interrupt a running turn");
        *u.next.lock().unwrap() = 0; u.failed(3000, 0, 0); assert_eq!((next(), u.wanted.load(SeqCst)), (0, false), "nothing is here: as ever");
    }
    /// The fold before the switch, counted with stand-ins for the staged hub: each writes a line when it starts.
    #[cfg(unix)] #[tokio::test] async fn a_staged_build_folds_once_and_never_holds_or_fails_an_update() {
        use crate::{hub::Cfg, presenter::Canned}; use std::{os::unix::fs::PermissionsExt, time::{Duration, Instant}};
        let d = crate::plat::tmp::dir("upd fold"); let (home, b, ran) = (d.join("a home"), d.join("b"), d.join("ran")); fs::create_dir_all(home.join("update")).unwrap(); fs::create_dir_all(home.join("guard")).unwrap();
        let hub = Hub::start(Cfg { home: home.clone(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let build = |tag: &str, does: &str| { let p = b.join("builds").join(tag); fs::create_dir_all(&p).unwrap(); let p = p.join("backplane-hub");
            fs::write(&p, format!("#!/bin/sh\necho \"$$ $*\" >> '{}'\n{does}\n", ran.display())).unwrap(); fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap(); p };
        let starts = || lines_of(&ran);
        let gone = |line: &str| { let pid: u32 = line.split(' ').next().unwrap().parse().unwrap(); !crate::plat::proc::alive(pid) };
        let asked = |tag: &str| { let p = Updates::pending_path(&hub); let q = home.join("guard/request");
            let r = lines_of(&p) == [tag] && fs::read_to_string(&q).is_ok_and(|t| t.contains(&format!("\"build\":\"{tag}\""))); let _ = (fs::remove_file(p), fs::remove_file(q)); r };
        let cap = Duration::from_secs(30); let u = Updates::default();
        // once for a staged build, whatever passes come after it; another build has its own
        build("v1", "exit 0"); build("v2", "exit 0");
        for tag in ["v1", "v1", "v1", "v2", "v2"] { u.fold(&hub, &b, tag, "stable", true, cap).await; }
        let s = starts(); assert_eq!(s.len(), 2, "{s:?}");
        assert!(s[0].ends_with(&format!(" --prefold --home {} --seconds 30 --parent {}", home.display(), std::process::id())), "{s:?}");
        { let s = u.st.lock().unwrap().clone(); assert_eq!((s.state.as_str(), s.available.as_str()), ("waiting", "v2"), "the state that offers Update now"); }
        // every way it can end but well: the switch is asked for all the same, and nobody is told of a failure
        build("usage", "echo 'usage: backplane-hub' >&2; exit 2"); build("room", "echo 'prefold: stopped: the disk is nearly full' >&2; exit 75"); build("crash", "kill -SEGV $$"); build("killed", "kill -9 $$");
        fs::set_permissions(build("plain", "exit 0"), fs::Permissions::from_mode(0o644)).unwrap();
        for tag in ["usage", "room", "crash", "killed", "plain", "missing"] {
            u.fold(&hub, &b, tag, "stable", true, cap).await; u.fold(&hub, &b, tag, "stable", true, cap).await;
            assert_ne!(u.st.lock().unwrap().state, "failed"); u.hand_over(&hub, tag.into(), 1).await;
            assert!(asked(tag), "{tag}: the update goes on"); assert_eq!(u.st.lock().unwrap().state, "installing", "{tag}");
        }
        assert_eq!(starts().len(), 2 + 4, "each tried once");
        // out of time
        let t = Instant::now(); build("slow", "exec sleep 60"); u.fold(&hub, &b, "slow", "stable", true, Duration::from_secs(1)).await;
        assert!(t.elapsed() < Duration::from_secs(10) && gone(starts().last().unwrap()), "the cap ends it");
        // Update now: none is started, and one that runs ends at once
        let n = starts().len(); u.forced.store(true, SeqCst); build("now", "exec sleep 60"); u.fold(&hub, &b, "now", "stable", true, cap).await; assert_eq!(starts().len(), n, "Update now folds nothing");
        u.forced.store(false, SeqCst);
        let press = async { while starts().len() == n { tokio::time::sleep(Duration::from_millis(20)).await } u.forced.store(true, SeqCst); Instant::now() };
        let (_, t) = tokio::join!(u.fold(&hub, &b, "now", "stable", true, cap), press);
        assert!(t.elapsed() < Duration::from_secs(2) && gone(starts().last().unwrap()), "pressed while it ran: {:?}", t.elapsed());
        u.hand_over(&hub, "now".into(), 1).await; assert!(asked("now")); assert!(!u.forced.load(SeqCst), "the press counts for one update");
        // another channel is chosen meanwhile: it ends too
        let n = starts().len(); build("other", "exec sleep 60");
        let choose = async { while starts().len() == n { tokio::time::sleep(Duration::from_millis(20)).await } hub.commit(&json!({"$":"SettingSet","key":"update.channel","value":"beta","at":1})).await.unwrap(); };
        tokio::join!(u.fold(&hub, &b, "other", "stable", true, cap), choose); assert!(gone(starts().last().unwrap()) && u.unwanted(&hub, "stable", true).await);
        // switched off
        let (n, u) = (starts().len(), Updates { no_fold: true, ..Default::default() }); u.fold(&hub, &b, "v1", "beta", true, cap).await; assert_eq!(starts().len(), n);
        assert!(fold::off(Some("1".into())) && !fold::off(Some("".into())) && !fold::off(None));
    }
    /// A build that waits for the person's word is folded beforehand: once, not in a hub's first minutes, not beside another fold or before a check, and "Update now" ends it.
    #[cfg(unix)] #[tokio::test] async fn a_build_that_waits_for_the_person_folds_too() {
        use crate::{hub::Cfg, presenter::Canned}; use std::{os::unix::fs::PermissionsExt, time::{Duration, Instant}};
        let d = crate::plat::tmp::dir("upd-early"); let (home, b, ran) = (d.join("home"), d.join("b"), d.join("ran")); fs::create_dir_all(&home).unwrap();
        let hub = Hub::start(Cfg { home: home.clone(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let spare = home.join(crate::prefold::DIR); fs::create_dir_all(&spare).unwrap(); // (a start without checkpoints takes it away)
        let build = |tag: &str, does: &str| { let p = b.join("builds").join(tag); fs::create_dir_all(&p).unwrap(); let p = p.join("backplane-hub");
            fs::write(&p, format!("#!/bin/sh\necho \"$$ $*\" >> '{}'\n{does}\n", ran.display())).unwrap(); fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap(); };
        let starts = || lines_of(&ran); let gone = |line: &str| !crate::plat::proc::alive(line.split(' ').next().unwrap().parse().unwrap());
        let (cap, up) = (Duration::from_secs(30), fold::SETTLED); let u = Updates::default(); let state = || u.st.lock().unwrap().state.clone();
        let is = |state: &'static str, tag: &'static str| u.tell(&hub, move |s| { s.state = state.into(); s.available = tag.into(); });
        for tag in ["v1", "v2"] { build(tag, "exit 0") }
        for other in ["idle", "available", "downloading", "waiting", "installing"] { is(other, "v1").await; u.early(&hub, &b, up, cap).await; } assert!(starts().is_empty(), "only a build that is here and waits");
        is("ready", "v1").await; u.early(&hub, &b, up - Duration::from_secs(1), cap).await; assert!(starts().is_empty(), "the hub has just started");
        fs::write(spare.join("agents.json.taken"), "").unwrap(); u.early(&hub, &b, up, cap).await; assert!(starts().is_empty(), "a file this start took is checked first"); fs::remove_file(spare.join("agents.json.taken")).unwrap();
        { let f = fs::File::create(spare.join("lock")).unwrap(); assert!(crate::plat::hub::lock(&f)); u.early(&hub, &b, up, cap).await; assert!(starts().is_empty(), "another fold runs"); }
        for _ in 0..3 { u.early(&hub, &b, up, cap).await; } assert_eq!(starts().len(), 1, "once"); assert!(starts()[0].contains(" --prefold ")); assert_eq!(state(), "ready", "the person sees what they saw");
        // the automatic update of the same build finds it done; a newer one is folded for itself
        u.fold(&hub, &b, "v1", "stable", true, cap).await; assert_eq!(starts().len(), 1); is("ready", "v2").await; u.early(&hub, &b, up, cap).await; assert_eq!(starts().len(), 2);
        // Update now ends it at once
        build("v3", "exec sleep 60"); is("ready", "v3").await;
        let begun = |n: usize| async move { while starts().len() < n { tokio::time::sleep(Duration::from_millis(20)).await } };
        let press = async { begun(3).await; u.forced.store(true, SeqCst); Instant::now() };
        let (_, t) = tokio::join!(u.early(&hub, &b, up, cap), press); assert!(t.elapsed() < Duration::from_secs(2) && gone(starts().last().unwrap()));
        u.early(&hub, &b, up, cap).await; assert_eq!(starts().len(), 3, "and none is started then"); u.forced.store(false, SeqCst);
        // an automatic update that comes meanwhile waits for it to let go, and goes on with it
        is("ready", "v3").await; let auto = async { begun(4).await; build("v3", "exit 0"); is("verifying", "v3").await; u.fold(&hub, &b, "v3", "stable", true, cap).await; };
        tokio::join!(u.early(&hub, &b, up, cap), auto); assert_eq!(starts().len(), 5); assert!(gone(&starts()[3]));
    }
    /// A turn that began during the fold holds the switch, as one that began during the download does.
    #[tokio::test] async fn a_turn_begun_during_the_fold_still_decides() {
        use crate::{hub::Cfg, presenter::Canned};
        let home = crate::plat::tmp::dir("upd-fold-turn");
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        for e in [json!({"$":"ProjectCreated","id":"p","title":"P","cwd":"/tmp","at":1}), json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","at":2}), json!({"$":"TurnChanged","thread":"t","state":"running","at":3})] { hub.commit(&e).await.unwrap(); }
        assert!(Updates::turns_run(&hub).await);
        let u = Updates::default(); u.hand_over(&hub, "v1".into(), 4).await;
        assert!(!Updates::pending_path(&hub).exists() && !u.wanted.load(SeqCst), "waiting for a turn must not turn an automatic switch into a manual request"); assert_eq!(u.st.lock().unwrap().state, "waiting");
        hub.commit(&json!({"$":"TurnChanged","thread":"t","state":"completed","at":5})).await.unwrap(); fs::create_dir_all(home.join("update")).unwrap(); fs::create_dir_all(home.join("guard")).unwrap();
        u.hand_over(&hub, "v1".into(), 6).await; assert_eq!(lines_of(&Updates::pending_path(&hub)), ["v1"]);
    }
    #[test] fn a_test_build_ignores_the_callers_update_environment() {
        // nothing sets the TEST names, so whatever BACKPLANE_BUILDS and BACKPLANE_NO_UPDATE the caller's shell has, a test hub is a package install, updates on
        assert_eq!(std::env::var_os("BACKPLANE_TEST_BUILDS"), None); assert_eq!(builds(), None, "BACKPLANE_BUILDS={:?} is not read", std::env::var_os("BACKPLANE_BUILDS"));
        assert_eq!(off(), crate::copy::on(), "BACKPLANE_NO_UPDATE={:?} is not read", std::env::var_os("BACKPLANE_NO_UPDATE"));
    }
    #[test] fn a_running_turn_anywhere_holds_an_update() {
        assert!(busy(["idle", "running", "completed"].into_iter())); assert!(!busy(["idle", "completed", "interrupted", "failed", ""].into_iter())); assert!(!busy([].into_iter()));
    }
    /// The real `tar`, on archives made to escape: each is refused before a byte of it is written, and the good one unpacks.
    #[cfg(unix)] #[test] fn tar_lists_before_it_writes() {
        let d = crate::plat::tmp::dir("upd-tar");
        let (src, out) = (d.join("src"), d.join("out")); fs::create_dir_all(src.join("in")).unwrap(); fs::create_dir_all(&out).unwrap();
        fs::write(src.join("in/backplane-hub"), b"x").unwrap(); fs::write(src.join("evil"), b"x").unwrap(); fs::hard_link(src.join("in/backplane-hub"), src.join("in/twin")).unwrap();
        let mk = |name: &str, args: &[&str]| { let a = d.join(name); assert!(std::process::Command::new("tar").arg("-czf").arg(&a).args(args).current_dir(&src).status().unwrap().success()); a };
        let good = { let a = d.join("good.tgz"); assert!(std::process::Command::new("tar").args(["-czf"]).arg(&a).args(["backplane-hub"]).current_dir(src.join("in")).status().unwrap().success()); a };
        let up = mk("up.tgz", &["-P", "in/../evil"]);
        let abs = { let a = d.join("abs.tgz"); assert!(std::process::Command::new("tar").arg("-czPf").arg(&a).arg(src.join("evil")).status().unwrap().success()); a };
        let hard = mk("hard.tgz", &["in/backplane-hub", "in/twin"]);
        for (a, why) in [(&up, "outside"), (&abs, "outside"), (&hard, "hard link")] { let e = tar(a, &out).unwrap_err(); assert!(e.contains(why), "{a:?}: {e}"); assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "nothing written"); }
        tar(&good, &out).unwrap(); assert!(out.join("backplane-hub").is_file());
    }
    /// A zip of stored members, written by hand so a test can make the names a real tool would not.
    #[cfg(windows)] fn zip_of(members: &[(&str, &[u8])]) -> Vec<u8> {
        let crc = |b: &[u8]| { let mut c = !0u32; for &x in b { c ^= x as u32; for _ in 0..8 { c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 }; } } !c };
        let (mut out, mut cd) = (vec![], vec![]);
        for (name, body) in members {
            let (off, c, n, l) = (out.len() as u32, crc(body), name.len() as u16, body.len() as u32);
            for (buf, central) in [(&mut out, false), (&mut cd, true)] {
                buf.extend_from_slice(if central { &[0x50, 0x4b, 1, 2, 20, 0] } else { &[0x50, 0x4b, 3, 4] });
                buf.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]); for v in [c, l, l] { buf.extend_from_slice(&v.to_le_bytes()); }
                buf.extend_from_slice(&n.to_le_bytes()); buf.extend_from_slice(&[0, 0]);
                if central { buf.extend_from_slice(&[0; 10]); buf.extend_from_slice(&off.to_le_bytes()); }
                buf.extend_from_slice(name.as_bytes()); if !central { buf.extend_from_slice(body); }
            }
        }
        let (at, len, k) = (out.len() as u32, cd.len() as u32, members.len() as u16); out.extend(cd);
        out.extend_from_slice(&[0x50, 0x4b, 5, 6, 0, 0, 0, 0]); for v in [k, k] { out.extend_from_slice(&v.to_le_bytes()); }
        out.extend_from_slice(&len.to_le_bytes()); out.extend_from_slice(&at.to_le_bytes()); out.extend_from_slice(&[0, 0]); out
    }
    /// Windows' own tar.exe on a Windows build's zip: one that escapes is refused before a byte is written, a good one unpacks with its folders.
    #[cfg(windows)] #[test] fn a_zip_is_listed_before_it_is_written() {
        let d = crate::plat::tmp::dir("upd-zip");
        let out = d.join("out"); fs::create_dir_all(&out).unwrap();
        let mk = |n: &str, m: &[(&str, &[u8])]| { let a = d.join(n); fs::write(&a, zip_of(m)).unwrap(); a };
        let up = mk("up.zip", &[("backplane-hub.exe", b"MZ"), ("../evil", b"x")]);
        let abs = mk("abs.zip", &[("C:/evil", b"x")]);
        for (a, why) in [(&up, "outside"), (&abs, "outside")] { let e = tar(a, &out).unwrap_err(); assert!(e.contains(why), "{a:?}: {e}"); assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "nothing written"); }
        let good = mk("good.zip", &[("backplane-hub.exe", b"MZ"), ("assets/", b""), ("assets/a.txt", b"hi")]);
        tar(&good, &out).unwrap(); assert_eq!(fs::read(out.join("backplane-hub.exe")).unwrap(), b"MZ"); assert_eq!(fs::read(out.join("assets/a.txt")).unwrap(), b"hi");
    }
    #[test] fn prune_preserves_app_update_trial_next_and_good_builds() {
        let d = crate::plat::tmp::dir("upd-prune-app");
        let (home, builds) = (d.join("home"), d.join("b"));
        for t in ["v0.14.9", "v0.15.0", "v0.15.1", "v0.15.2", "v0.15.3", "v0.16.0", "v0.16.1"] {
            fs::create_dir_all(builds.join("builds").join(t)).unwrap();
        }
        fs::create_dir_all(home.join("guard")).unwrap();
        fs::write(builds.join("CURRENT"), "v0.16.0\n").unwrap();
        fs::create_dir_all(builds.join("app-update")).unwrap();
        fs::write(builds.join("app-update/next"), "v0.16.1\n").unwrap();
        fs::write(builds.join("app-update/trial"), r#"{"tag":"v0.15.3","from":"v0.15.2","at":1,"pid":99,"nonce":"n1"}"#).unwrap();
        fs::write(builds.join("app-update/good"), "v0.14.9\nv0.15.0\nv0.15.1\nv0.15.2\n").unwrap();
        prune(&home, &builds);
        assert!(!builds.join("builds/v0.14.9").exists(), "oldest stale app good beyond 3 is pruned");
        for keep in ["v0.15.0", "v0.15.1", "v0.15.2", "v0.15.3", "v0.16.0", "v0.16.1"] {
            assert!(builds.join("builds").join(keep).is_dir(), "{keep} must be kept from pruning");
        }

        // Malformed CURRENT (including trailing blank lines), malformed next, or partial/malformed trial fails closed and prunes nothing
        fs::create_dir_all(builds.join("builds/v0.14.8")).unwrap();
        fs::write(builds.join("CURRENT"), "v0.16.0\nextra\n").unwrap();
        prune(&home, &builds);
        assert!(builds.join("builds/v0.14.8").is_dir(), "malformed CURRENT must fail closed");
        fs::write(builds.join("CURRENT"), "v0.16.0\n\n").unwrap();
        prune(&home, &builds);
        assert!(builds.join("builds/v0.14.8").is_dir(), "trailing blank line in CURRENT must fail closed");
        fs::write(builds.join("CURRENT"), "v0.16.0\n").unwrap();
        fs::write(builds.join("app-update/next"), "v0.16.1\nv0.16.2\n").unwrap();
        prune(&home, &builds);
        assert!(builds.join("builds/v0.14.8").is_dir(), "malformed next must fail closed");
        fs::write(builds.join("app-update/next"), "v0.16.1\n").unwrap();
        fs::write(builds.join("app-update/trial"), r#"{"tag":"v0.15.3"}"#).unwrap();
        prune(&home, &builds);
        assert!(builds.join("builds/v0.14.8").is_dir(), "trial missing `from` must fail closed");
        fs::write(builds.join("app-update/trial"), r#"{"tag":"v0.15.3","from":"v0.15.2"}"#).unwrap();
        prune(&home, &builds);
        assert!(builds.join("builds/v0.14.8").is_dir(), "partial trial missing `at`/`pid`/`nonce` must fail closed");
        fs::write(builds.join("app-update/trial"), r#"{"tag":"v0.15.3","from":"v0.15.2","at":1,"pid":99,"nonce":"n1"}"#).unwrap();
        fs::write(builds.join("app-update/good"), "v0.15.0\r\r\n").unwrap();
        prune(&home, &builds);
        assert!(builds.join("builds/v0.14.8").is_dir(), "malformed app-update/good must fail closed");
        fs::write(builds.join("app-update/good"), "v0.14.9\nv0.15.0\nv0.15.1\nv0.15.2\n").unwrap();
        fs::write(home.join("guard/good"), "../bad\n").unwrap();
        prune(&home, &builds);
        assert!(builds.join("builds/v0.14.8").is_dir(), "malformed guard/good must fail closed");
    }
}
