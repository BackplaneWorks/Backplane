//! What always-on dictation pauses for, as a Linux machine shows it: who else uses the microphone, and whether the screen is locked. Looked at every 2 s for as long as always-on is
//! on, by the hub for its own microphone and by a window for its own, so the cheap questions come first and the dear ones only when those cannot say. Nothing here waits for a time:
//! the caller says what time it is and asks the programs (`Machine::look` does both).
#![cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
use crate::ask::{self, Ask};
use std::{path::Path, time::{Duration, Instant}};

/// A program asked has this long: one that hangs must not hide a lock.
const LIMIT: Duration = Duration::from_millis(800);
/// What cannot be seen is asked for again after this long, as is which sessions there are, and every process is looked at again.
const AGAIN: Duration = Duration::from_secs(30);
/// Screen lockers that logind hears nothing of (unless the person wired them up); each runs only while the screen is locked.
const LOCKERS: &[&str] = &["i3lock", "swaylock", "hyprlock", "waylock", "gtklock", "slock", "xsecurelock", "physlock", "vlock"];
type Run<'a> = &'a mut dyn FnMut(&str, &[&str]) -> Ask<String>;

/// Looks at this machine. It remembers what the last look learnt, so that the next one is cheap: one of these for as long as always-on is on.
#[derive(Default)]
pub struct Machine { mics: Mics, lock: Lock }
impl Machine {
    /// Who else uses the microphone (but not those the person lets), and whether the screen is locked. Blocking: call it where that is allowed.
    pub fn look(&mut self, ignore: &[String]) -> (Ask<Vec<String>>, Ask<bool>) {
        #[cfg(target_os = "linux")] {
            let run = |c: &str, a: &[&str]| { let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, c); c.args(a); ask::run(c, LIMIT) };
            let (now, uid, Machine { mics, lock }) = (Instant::now(), unsafe { libc::getuid() }, self); // SAFETY: getuid cannot fail
            std::thread::scope(|s| { let m = s.spawn(move || mics.look(now, ignore, &mut { run })); let l = lock.look(now, uid, Path::new("/proc"), &mut { run }); (m.join().unwrap_or(Ask::Failed), l) })
        }
        #[cfg(not(target_os = "linux"))] { let _ = (ignore, &self.mics, &self.lock, LIMIT, ask::run); (Ask::Not, Ask::Not) }
    }
}

/// What has never answered is left alone for `AGAIN`; what has is asked at each look.
#[derive(Default)]
struct Rest { seen: bool, until: Option<Instant> }
impl Rest {
    fn now(&self, now: Instant) -> bool { self.until.is_some_and(|t| now < t) }
    fn after<T>(&mut self, now: Instant, a: Ask<T>) -> Ask<T> {
        match a { Ask::Seen(_) => self.seen = true, Ask::Not => self.seen = false, _ => {} }
        self.until = matches!(a, Ask::Not | Ask::Failed).then(|| now + AGAIN).filter(|_| !self.seen); a
    }
}

#[derive(Default)]
struct Mics { /** our own streams, each as `pw-cli` lists it: only what `pw-dump` said is ours */ ours: Vec<String>, /** PulseAudio answered, not PipeWire */ pulse: Option<Instant>, rest: Rest }
impl Mics {
    fn look(&mut self, now: Instant, ignore: &[String], run: Run) -> Ask<Vec<String>> {
        if self.rest.now(now) { return Ask::Not }
        let a = self.ask(now, ignore, run); self.rest.after(now, a)
    }
    fn ask(&mut self, now: Instant, ignore: &[String], run: Run) -> Ask<Vec<String>> {
        let pactl = |run: Run| run("pactl", &["-f", "json", "list", "source-outputs"]).then(|j| capturing(&j, ignore)).then(|s| Ask::Seen(s.others));
        if self.pulse.is_some_and(|t| now < t + AGAIN) { let a = pactl(run); if matches!(a, Ask::Seen(_) | Ask::Late) { return a } }
        self.pulse = None;
        // 2 ms: the streams there are. None, or only our own: nobody else records. Else `pw-dump` (13 ms) says whose they are, each time: what a stream records, and what it is called, may change
        let now_there = run("pw-cli", &["ls", "Node"]).seen().and_then(|t| streams(t));
        if now_there.as_ref().is_some_and(|s| s.iter().all(|b| self.ours.contains(b))) { self.ours.retain(|b| now_there.iter().flatten().any(|n| n == b)); return Ask::Seen(vec![]) }
        self.ours.clear();
        match run("pw-dump", &[]).then(|j| capturing(&j, ignore)) {
            Ask::Seen(s) => { self.ours = now_there.into_iter().flatten().filter(|b| field(b, "object.serial").is_some_and(|n| s.ours.iter().any(|o| o == n))).collect(); Ask::Seen(s.others) }
            Ask::Late => Ask::Late,
            no => no.then(|_| Ask::Failed).or(|| pactl(run).then(|a| { self.pulse = Some(now); Ask::Seen(a) })),
        }
    }
}
/// `key = "value"` in what `pw-cli` lists of one thing.
fn field<'a>(block: &'a str, key: &str) -> Option<&'a str> { block.lines().find_map(|l| l.trim().strip_prefix(key)?.trim_start().strip_prefix('=')?.trim().strip_prefix('"')?.strip_suffix('"')) }
/// The capture streams in `pw-cli ls Node`, each with all that is listed of it. None: it lists no node at all, and PipeWire always has some.
fn streams(text: &str) -> Option<Vec<String>> {
    let mut nodes: Vec<String> = vec![];
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) { if l.starts_with("id ") && l.contains(", type ") { nodes.push(String::new()) } if let Some(n) = nodes.last_mut() { n.push_str(l); n.push('\n') } }
    if nodes.is_empty() { return None }
    nodes.retain(|n| field(n, "media.class").is_some_and(|c| c.starts_with("Stream/Input/Audio"))); Some(nodes)
}
#[derive(Debug, Default, PartialEq)]
struct Streams { /** the apps that record */ others: Vec<String>, /** the serials of our own */ ours: Vec<String> }
/// Who captures a microphone now: a call, a meeting, a voice chat, a recording. From `pactl -f json list source-outputs` (`properties`) or `pw-dump` (`info.props`). Ours and the
/// person's `ignore` list are not counted; monitors of outputs are not microphones. (Discord keeps its stream while in a voice channel, and it cannot be told from a call by its
/// state: both run uncorked; 2026-11-11.)
fn capturing(json: &str, ignore: &[String]) -> Ask<Streams> {
    let Ok(serde_json::Value::Array(v)) = serde_json::from_str(json) else { return Ask::Failed };
    let mut out = Streams::default();
    for o in &v {
        // pw-dump lists everything PipeWire has (each with a `type`), also what has no `info.props`: only a capture stream counts there. pactl lists nothing but capture streams
        let (node, pipewire) = (&o["info"]["props"], o["type"].as_str().is_some_and(|t| t.starts_with("PipeWire:")));
        let p = if pipewire || node.is_object() { if !node["media.class"].as_str().is_some_and(|c| c.starts_with("Stream/Input/Audio")) { continue } node } else { &o["properties"] };
        let s = |k: &str| p[k].as_str().unwrap_or("");
        let (app, bin) = (s("application.name"), s("application.process.binary")); let has = |of: &str| app.to_lowercase().contains(of) || bin.to_lowercase().contains(of);
        if has("backplane") || ["pw-record", "parecord", "arecord"].iter().any(|x| bin.eq_ignore_ascii_case(x) || app.eq_ignore_ascii_case(x)) { let n = &p["object.serial"]; out.ours.push(n.as_str().map_or(n.to_string(), String::from)); continue }
        let monitor = s("target.object").ends_with(".monitor") || o["source"].as_str().is_some_and(|x| x.ends_with(".monitor"));
        if monitor || ignore.iter().map(|i| i.trim().to_lowercase()).any(|i| !i.is_empty() && has(&i)) { continue }
        let name = if !app.is_empty() { app } else if !bin.is_empty() { bin } else { "another app" };
        if !out.others.iter().any(|x| x == name) { out.others.push(name.into()) }
    }
    Ask::Seen(out)
}

#[derive(Default)]
struct Lock { /** this person's sessions */ ids: Vec<String>, listed: Option<Instant>, rest: Rest, /** the newest process at the last look */ newest: u32, /** those to look at once more */ again: Vec<u32>, all: Option<Instant> }
impl Lock {
    fn look(&mut self, now: Instant, uid: u32, proc: &Path, run: Run) -> Ask<bool> {
        let hint = if self.rest.now(now) { Ask::Not } else { let a = self.hint(now, uid, run); self.rest.after(now, a) };
        if self.locker(now, uid, proc) { Ask::Seen(true) } else { hint }
    }
    /// Whether logind has a graphical session of `uid` locked. The sessions are listed again when one has ended, and every 30 s for new ones.
    fn hint(&mut self, now: Instant, uid: u32, run: Run) -> Ask<bool> {
        let show = |ids: &[String], run: Run| { let mut a = vec!["show-session", "-p", "LockedHint", "-p", "Type", "-p", "User"]; a.extend(ids.iter().map(String::as_str)); run("loginctl", &a).then(|o| hinted(&o, uid)) };
        if self.listed.is_some_and(|t| now < t + AGAIN) && !self.ids.is_empty() { let a = show(&self.ids, run); if matches!(a, Ask::Seen(_) | Ask::Late) { return a } }
        self.listed = None;
        // the second column is whose session it is
        let ids: Ask<Vec<String>> = run("loginctl", &["list-sessions", "--no-legend"]).then(|l| Ask::Seen(l.lines().filter_map(|l| { let mut w = l.split_whitespace(); let id = w.next()?; (w.next()? == uid.to_string()).then(|| id.into()) }).collect()));
        ids.then(|ids| { if ids.is_empty() { return Ask::Not } self.ids = ids; self.listed = Some(now); show(&self.ids, run) })
    }
    /// Whether one of `LOCKERS` runs. Processes are numbered as they start, so only the numbers since the last look are looked at (listing them all costs 3 ms on a desktop, reading all
    /// their names twice that), and once more at the next one: a locker is started by a fork, and has its name only from its exec on. Every 30 s all of them are, and whenever the
    /// numbers do not say which are new.
    fn locker(&mut self, now: Instant, uid: u32, proc: &Path) -> bool {
        let newest = std::fs::read_to_string(proc.join("loadavg")).ok().and_then(|l| l.split_whitespace().last()?.parse::<u32>().ok()).unwrap_or(0); // the newest number is its last word
        let last = std::mem::replace(&mut self.newest, newest);
        let all = self.all.is_none_or(|t| now >= t + AGAIN) || newest < last || newest == 0 || newest - last > 5000;
        let look: Vec<u32> = if all { self.all = Some(now); std::fs::read_dir(proc).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect() } else { self.again.drain(..).chain(last + 1..=newest).collect() };
        self.again.clear(); let mut found = false;
        for pid in look {
            let Some(is) = names_locker(&proc.join(pid.to_string()), uid) else { continue };
            found |= is; if is || pid > last || newest < last { self.again.push(pid) } // a locker is looked at each time
        }
        found
    }
}
/// Whether the process whose folder this is is a locker, of this person or the system's; None: there is no such process.
fn names_locker(p: &Path, uid: u32) -> Option<bool> {
    use std::io::Read;
    let mut b = [0u8; 32]; let n = std::fs::File::open(p.join("comm")).ok()?.read(&mut b).ok()?;
    Some(std::str::from_utf8(&b[..n]).is_ok_and(|c| LOCKERS.contains(&c.trim())) && owned(p, uid))
}
#[cfg(unix)] fn owned(p: &Path, uid: u32) -> bool { use std::os::unix::fs::MetadataExt; std::fs::metadata(p).is_ok_and(|m| m.uid() == uid || m.uid() == 0) }
#[cfg(not(unix))] fn owned(_: &Path, _: u32) -> bool { false }
/// What `loginctl show-session` says of some sessions, a paragraph each. `Not`: no graphical one of `uid` among them.
fn hinted(out: &str, uid: u32) -> Ask<bool> {
    let of = |o: &str, k: &str| o.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").trim().to_string();
    let mine: Vec<bool> = out.split("\n\n").filter(|o| of(o, "User=") == uid.to_string() && matches!(of(o, "Type=").as_str(), "x11" | "wayland" | "mir")).filter_map(|o| match of(o, "LockedHint=").as_str() { "yes" => Some(true), "no" => Some(false), _ => None }).collect();
    if mine.is_empty() { Ask::Not } else { Ask::Seen(mine.contains(&true)) }
}

#[cfg(test)]
#[path = "pause_tests.rs"]
mod tests;
