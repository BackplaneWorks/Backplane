//! What every client shows of the sandbox, decided here: Settings' rows (`rows`), a thread's badge and what stands behind it
//! (`thread_view`), and the words for a launch that was refused. The clients draw these and choose nothing: the same words, states and
//! fields reach the desktop (through the presenter), the web client and both phones (`sandbox.page`, `sandbox.thread`).
use super::{policy::{self, Policy, Profile}, probe, Caps, Mechanism, State, Status};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant};

/// The hub's info key the probe's answer is kept under (JSON text), for the presenter's pure pages.
pub const INFO: &str = "sandbox.caps";
/// Said wherever a choice is made: a running agent keeps the sandbox it was started in.
pub const APPLIES: &str = "Changes apply the next time a thread's agent starts. A running agent keeps the sandbox it started in.";

pub fn caps_json(c: &Caps) -> Value {
    json!({"os": c.os, "bwrap": c.bwrap.as_ref().map(|p| p.to_string_lossy().into_owned()), "bwrap_version": c.bwrap_version, "bwrap_works": c.bwrap_works, "bwrap_error": c.bwrap_error, "bwrap_net": c.bwrap_net,
        "landlock_abi": c.landlock_abi, "landlock_error": c.landlock_error, "seatbelt": c.seatbelt, "seatbelt_error": c.seatbelt_error, "win_token": c.win_token, "win_error": c.win_error,
        "helper": c.helper.as_ref().map(|p| p.to_string_lossy().into_owned()), "kernel": c.kernel})
}
pub fn caps_from(v: &Value) -> Option<Caps> {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string(); let b = |k: &str| v[k].as_bool().unwrap_or(false);
    v["os"].as_str()?;
    Some(Caps { os: s("os"), bwrap: v["bwrap"].as_str().map(PathBuf::from), bwrap_version: s("bwrap_version"), bwrap_works: b("bwrap_works"), bwrap_error: s("bwrap_error"), bwrap_net: b("bwrap_net"), landlock_abi: v["landlock_abi"].as_i64().unwrap_or(0) as i32, landlock_error: s("landlock_error"),
        seatbelt: b("seatbelt"), seatbelt_error: s("seatbelt_error"), win_token: b("win_token"), win_error: s("win_error"), helper: v["helper"].as_str().map(PathBuf::from), kernel: s("kernel") })
}

/// A profile in plain words: what an agent writes, reads and reaches.
pub fn words(p: Profile, net: bool) -> [(&'static str, &'static str); 3] {
    let network = if net { "On. Agents reach the internet." } else { "Off. No internet for agents, so cloud models stop answering; Backplane's own tools stay reachable." };
    match p {
        Profile::Off => [("Writes", "Anything you can."), ("Reads", "Anything you can."), ("Network", "On. Agents are not sandboxed.")],
        Profile::Workspace => [("Writes", "The project, the agent's own state, temporary files and the folders you add. Nothing else."), ("Reads", "Everything you can read. Logins and keys (~/.ssh, ~/.aws, ~/.gnupg…) are read-only even inside a project."), ("Network", network)],
        Profile::Strict => [("Writes", "The project, the agent's own state, temporary files and the folders you add. Nothing else."), ("Reads", "The system, toolchains, the project and the folders you add. Everything else is hidden: the rest of your home folder, logins and keys, other projects."), ("Network", network)],
    }
}
/// One line under a profile's name.
pub fn blurb(p: Profile) -> &'static str {
    match p {
        Profile::Off => "No sandbox. Agents can change any file you can.",
        Profile::Workspace => "Agents write only the project and their own state, and read everything.",
        Profile::Strict => "Workspace, and everything outside the project and toolchains is hidden. Agents do not start if this machine cannot enforce it.",
    }
}
fn mechanism_words(c: &Caps, m: Mechanism) -> String {
    match m {
        Mechanism::BwrapLandlock => format!("Bubblewrap {} (mount, PID, IPC namespaces) and Landlock ABI {} (kernel file rules).", c.bwrap_version, c.landlock_abi),
        Mechanism::Bwrap => format!("Bubblewrap {} (mount, PID, IPC namespaces). Landlock would add a second layer: {}.", c.bwrap_version, probe::short_error(&c.landlock_error)),
        Mechanism::Landlock => format!("Landlock ABI {} (kernel file rules). Bubblewrap would add namespaces: {}.", c.landlock_abi, probe::short_error(&c.bwrap_error)),
        Mechanism::Seatbelt => format!("Seatbelt (sandbox-exec) on macOS {}.", c.kernel),
        Mechanism::WindowsToken => "A restricted Low-integrity token in a Job Object.".into(),
        Mechanism::None => "Nothing.".into(),
    }
}
/// The tone a client colours a state with (never the only sign: the badge's word changes too).
pub fn tone(s: State) -> &'static str { match s { State::Enforced => "ok", State::Degraded => "warn", State::Blocked => "bad", State::Off => "" } }
/// The badge's glyph, one a state (a Lucide shield: checked, alert, crossed, struck through), so no state is told by colour alone.
pub fn icon(st: &Status) -> &'static str { match st.state { State::Enforced => "shield-check", State::Degraded if st.mechanism == Mechanism::None => "shield-off", State::Degraded => "shield-alert", State::Blocked => "shield-x", State::Off => "shield-off" } }
/// The badge's words in a thread's header: the profile and what enforces it ("Workspace · bwrap+landlock"), or "Sandbox off".
pub fn label(st: &Status) -> String { if st.state == State::Off { "Sandbox off".into() } else { format!("{} · {}", st.profile.title(), st.badge()) } }
/// The badge's hover line and the status row's first words.
pub fn headline(st: &Status) -> String {
    match st.state {
        State::Off => "Not sandboxed: the sandbox is off.".into(),
        State::Enforced => format!("Sandboxed: {}, enforced by {}.", st.profile.title(), st.mechanism.id()),
        State::Degraded if st.mechanism == Mechanism::None => format!("Not sandboxed: {} is chosen, but this machine has no working sandbox.", st.profile.title()),
        State::Degraded => format!("Partly sandboxed: {} by {}, with a gap.", st.profile.title(), st.mechanism.id()),
        State::Blocked => "Blocked: Strict cannot be enforced on this machine, so agents do not start.".into(),
    }
}
/// How a refusal to start begins. The turn ends on it: no other provider would be sandboxed either, so nothing falls back.
pub const BLOCKED_HEAD: &str = "The agent was not started: the Strict sandbox";
pub fn is_blocked_message(text: &str) -> bool { text.contains(BLOCKED_HEAD) }
/// What a thread says when its agent was not started.
pub fn blocked_message(st: &Status) -> String {
    format!("The agent was not started: the Strict sandbox cannot be enforced on this machine. {} Fix it and press Check again in Settings → Agents → Sandbox, or choose Workspace there.", st.gaps.join(" "))
}

/// A launch's status for a client: the badge and everything behind it.
pub fn status_view(st: &Status, caps: &Caps) -> Value {
    let w = words(st.profile, st.net);
    json!({"badge": st.badge(), "label": label(st), "icon": icon(st), "state": st.state.id(), "tone": tone(st.state), "profile": st.profile.id(), "profile_title": st.profile.title(), "net": st.net, "mechanism": st.mechanism.id(),
        "headline": headline(st), "gaps": st.gaps,
        "lines": w.iter().map(|(l, t)| json!({"label": l, "text": t})).chain(std::iter::once(json!({"label": "Enforced by", "text": if st.state == State::Off { "Nothing.".to_string() } else { mechanism_words(caps, st.mechanism) }}))).collect::<Vec<_>>()})
}

fn btn(label: &str, action: &str, value: &str, on: bool) -> Value { json!({"label": label, "action": action, "value": value, "on": on}) }
fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value { json!({"label": label, "note": note, "buttons": buttons}) }
fn toned(mut r: Value, tone: &str) -> Value { if !tone.is_empty() { r["tone"] = json!(tone) } r }

/// What the page needs to know beside the settings.
pub struct Page<'a> { pub caps: Option<&'a Caps>, /* (id, title), in the order to list them */ pub projects: &'a [(String, String)], pub home: &'a Path, /* what is typed in a box, by its name */ pub draft: &'a dyn Fn(&str) -> String }

/// Settings → Agents → Sandbox. Buttons are `setting` presses (`key=value`, checked by `setting.set`) or `sandbox-*` actions (`act`).
pub fn rows(get: &dyn Fn(&str) -> String, pg: &Page) -> Vec<Value> {
    let hub = policy::resolve(get, "", pg.home);
    let mut r = vec![{ let mut i = row("Sandbox", &format!("Agent CLIs run inside an operating-system sandbox, so a mistaken or misled agent cannot change files outside its project. {APPLIES}"), vec![]); i["intro"] = json!(true); i }];
    // what is in force, first: a choice below is judged against it
    match pg.caps {
        None => r.push(row("This machine", "Checking what this machine can enforce…", vec![btn("Check again", "sandbox-recheck", "", false)])),
        Some(c) => {
            let st = super::status(&hub, c);
            let mut note = headline(&st); for g in &st.gaps { note.push(' '); note.push_str(g) }
            let mut s = toned(row("Now", &note, vec![btn("Check again", "sandbox-recheck", "", false)]), tone(st.state)); s["badge"] = json!(st.badge()); s["state"] = json!(st.state.id()); s["icon"] = json!(icon(&st)); s["value"] = json!(label(&st));
            r.push(s);
        }
    }
    r.push(row("Profile", blurb(hub.profile), [Profile::Off, Profile::Workspace, Profile::Strict].iter().map(|p| btn(p.title(), "setting", &format!("{}={}", policy::PROFILE, p.id()), *p == hub.profile)).collect()));
    for p in [Profile::Workspace, Profile::Strict] {
        let w = words(p, true);
        r.push(row(&format!("{} allows", p.title()), &format!("Writes: {} Reads: {}", w[0].1, w[1].1), vec![]));
    }
    if hub.profile != Profile::Off {
        r.push(row("Network", words(hub.profile, hub.net)[2].1, ["on", "off"].iter().map(|v| btn(if *v == "on" { "On" } else { "Off" }, "setting", &format!("{}={v}", policy::NET), (*v == "on") == hub.net)).collect()));
        for (key, field, title, add, empty) in [(policy::RW, "sbxrw", "Extra writable folders", "Add a writable folder", "None. Agents write only the project, their own state and temporary files."), (policy::RO, "sbxro", "Extra readable folders", "Add a readable folder", "None. Strict hides everything in your home folder but the project and toolchains.")] {
            if key == policy::RO && hub.profile != Profile::Strict { continue }
            let list = policy::lines(&get(key));
            r.push(row(title, if list.is_empty() { empty } else if key == policy::RW { "Agents may also write these, in every project." } else { "Strict agents may also read these." }, vec![]));
            for p in &list {
                let bad = policy::check_path(p, pg.home).err();
                let mut x = toned(row(p, bad.as_deref().unwrap_or(""), vec![btn("Remove", &format!("sandbox-rm-{}", if key == policy::RW { "rw" } else { "ro" }), p, false)]), if bad.is_some() { "bad" } else { "" });
                x["path"] = json!(true); r.push(x);
            }
            let typed = (pg.draft)(field);
            let mut a = json!({"label": add, "note": "A full path, or ~/ for your home folder. System folders and folders with logins or keys are refused.", "fields": [{"name": field, "hint": "~/datasets or /mnt/parts", "secret": false, "value": typed}], "buttons": [btn("Add", &format!("sandbox-add-{}", if key == policy::RW { "rw" } else { "ro" }), "", true)]});
            if let Some(e) = Some((pg.draft)(&format!("{field}.err"))).filter(|e| !e.is_empty()) { a["note"] = json!(e); a["tone"] = json!("bad") }
            r.push(a);
        }
    }
    if !pg.projects.is_empty() {
        r.push(row("Projects", "A project can have a profile of its own. Default follows the choice above.", vec![]));
        for (id, title) in pg.projects {
            let own = Profile::parse(&get(&policy::project_key(id, "profile")));
            let eff = policy::resolve(get, id, pg.home);
            let note = match (own, pg.caps) {
                (None, _) => format!("Default: {}.", hub.profile.title()),
                (Some(p), Some(c)) => { let st = super::status(&eff, c); format!("Own profile: {}. {}", p.title(), headline(&st)) }
                (Some(p), None) => format!("Own profile: {}.", p.title()),
            };
            let key = policy::project_key(id, "profile");
            let mut b = vec![btn("Default", "setting", &format!("{key}="), own.is_none())];
            b.extend([Profile::Off, Profile::Workspace, Profile::Strict].iter().map(|p| btn(p.title(), "setting", &format!("{key}={}", p.id()), own == Some(*p))));
            let mut x = row(title, &note, b); x["project"] = json!(id); if own.is_some() { x["changed"] = json!(true); x["reset"] = json!({"action": "setting", "value": format!("{key}=")}) }
            r.push(x);
        }
    }
    r.push(row("What this machine can enforce", "", vec![]));
    match pg.caps {
        None => r.push(row("Probe", "Not checked yet.", vec![])),
        Some(c) => for f in probe::findings(c) {
            let note = if f.fix.is_empty() { f.detail.clone() } else { format!("{} {}", f.detail, f.fix) };
            let mut x = toned(row(f.name, &note, vec![]), match f.state { "ok" => "ok", "partial" => "warn", _ => "warn" }); x["finding"] = json!(f.state); x["mark"] = json!(match f.state { "ok" => "done", "partial" => "partial", _ => "missing" }); // the settings pages' own word for a ticked box (setup's agents)
            r.push(x);
        },
    }
    r
}

/// A press on the page that is not a plain `setting`: the settings to write, or what to say instead. `typed`: the box's text.
pub fn act(get: &dyn Fn(&str) -> String, home: &Path, action: &str, value: &str, typed: &str, project: &str) -> Result<Vec<(String, String)>, String> {
    let key_of = |kind: &str| if project.is_empty() { if kind == "rw" { policy::RW.to_string() } else { policy::RO.to_string() } } else { policy::project_key(project, kind) };
    match action {
        "sandbox-add-rw" | "sandbox-add-ro" | "sandbox-allow" => {
            let kind = if action == "sandbox-add-ro" { "ro" } else { "rw" }; let raw = if typed.trim().is_empty() { value } else { typed };
            let p = policy::check_path(raw, home)?; let shown = policy::short(&p, home); let key = key_of(kind);
            let mut list = policy::lines(&get(&key));
            if list.iter().any(|l| policy::check_path(l, home).ok().as_ref() == Some(&p)) { return Err(format!("{shown} is already on the list.")) }
            if list.len() >= policy::MAX_PATHS { return Err(format!("At most {} folders.", policy::MAX_PATHS)) }
            if !p.exists() { return Err(format!("{shown} does not exist on this machine. Make the folder first.")) }
            if !p.is_dir() { return Err(format!("{shown} is a file. Name its folder.")) }
            list.push(shown); Ok(vec![(key, list.join("\n"))])
        }
        "sandbox-rm-rw" | "sandbox-rm-ro" => { let key = key_of(&action[11..]); let list: Vec<String> = policy::lines(&get(&key)).into_iter().filter(|l| l != value).collect(); Ok(vec![(key, list.join("\n"))]) }
        _ => Err("Backplane does not know that sandbox action.".into()),
    }
}

/// A write or a connection the sandbox refused, as the agent's tools reported it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Denial { pub path: String, /* "write" or "network" */ pub what: &'static str, pub at: u64 }
/// What a thread's agent was started in (the sandbox it has now, whatever Settings say since), and what it has been refused.
#[derive(Clone, Debug)]
pub struct Active { pub status: Status, pub rw: Vec<PathBuf>, /* what each of `rw` is, in its order ("Project", "Agent state"…); a missing one is unnamed */ pub kinds: Vec<&'static str>, pub denials: Vec<Denial> }
static ACTIVE: Mutex<Option<HashMap<String, Active>>> = Mutex::new(None);
/// Monotonic revision bumped whenever `ACTIVE` is mutated (`started`, `ended`, or a new denial in `note_output`).
static ACTIVE_REV: AtomicU64 = AtomicU64::new(1);
#[inline]
fn bump_active_rev() { ACTIVE_REV.fetch_add(1, Ordering::Release); }
fn active<R>(f: impl FnOnce(&mut HashMap<String, Active>) -> R) -> R { let mut g = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()); f(g.get_or_insert_with(HashMap::new)) }
pub fn started(thread: &str, status: Status, rw: Vec<PathBuf>, kinds: Vec<&'static str>) {
    active(|m| { m.insert(thread.to_string(), Active { status, rw, kinds, denials: vec![] }); });
    bump_active_rev();
}
pub fn ended(thread: &str) {
    let removed = active(|m| m.remove(thread).is_some());
    if removed { bump_active_rev(); }
}
pub fn active_of(thread: &str) -> Option<Active> { active(|m| m.get(thread).cloned()) }

const REFUSALS: &[&str] = &["Read-only file system", "Permission denied", "Operation not permitted", "EROFS", "EACCES", "EPERM", "read-only file system", "permission denied", "operation not permitted", "Access is denied"];
/// The paths a tool's output says it was refused, outside `rw`: a line that names a refusal and an absolute path.
pub fn refused_paths(text: &str, rw: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for line in text.lines().filter(|l| l.len() < 2000 && REFUSALS.iter().any(|r| l.contains(r))) {
        for raw in line.split(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '`' | '‘' | '’' | '(' | ')' | '=' | ',')) {
            let t = raw.trim_end_matches([':', '.', ';']);
            let drive = { let b = t.as_bytes(); b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') };
            if !(t.starts_with('/') || drive) || t.len() < 2 || t.contains("..") { continue }
            let p = Path::new(t);
            if rw.iter().any(|w| p.starts_with(w)) || p.starts_with("/proc") || p.starts_with("/dev") || p.starts_with("/sys") { continue }
            if !out.iter().any(|o| o == t) { out.push(t.to_string()) }
        }
    }
    out
}
/// Note what a sandboxed thread's tool output says was refused. True when something new was noted (the views are then told).
pub fn note_output(thread: &str, text: &str, now: u64) -> bool {
    if !REFUSALS.iter().any(|r| text.contains(r)) { return false }
    // an agent's line is JSON: its tool output's own lines and quotes are escaped in it
    let unescaped; let text = if text.contains('\\') { unescaped = text.replace("\\n", "\n").replace("\\\"", "\"").replace("\\u0027", "'"); unescaped.as_str() } else { text };
    let new = active(|m| { let Some(a) = m.get_mut(thread) else { return false }; if !matches!(a.status.state, State::Enforced | State::Degraded) || a.status.mechanism == Mechanism::None { return false }
        let mut new = false;
        for p in refused_paths(text, &a.rw) { if !a.denials.iter().any(|d| d.path == p) { a.denials.push(Denial { path: p, what: "write", at: now }); new = true } }
        if a.denials.len() > 8 { let cut = a.denials.len() - 8; a.denials.drain(..cut); }
        new });
    if new { bump_active_rev(); }
    new
}

/// What a folder to allow would be for a refused path: the path itself when it is a folder, else the folder it is in.
pub fn folder_of(path: &str) -> String { let p = Path::new(path); if p.is_dir() { path.to_string() } else { p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string()) } }

/// A thread's badge and inspection sheet. `next`: what its next start gets; `running`: what its agent was started in, when one runs.
/// `next_rw`: the folders the next start may write by the settings (the ones a person added): a refusal inside one is settled, and is not shown again.
pub fn thread_view(next: &Status, next_rw: &[PathBuf], running: Option<&Active>, caps: &Caps, home: &Path, machine: &str, project: (&str, &str), from_project: bool) -> Value {
    let shown = running.map(|a| &a.status).unwrap_or(next);
    let mut v = status_view(shown, caps);
    v["machine"] = json!(machine); v["project"] = json!(project.0); v["project_title"] = json!(project.1);
    v["source"] = json!(if from_project { "project" } else { "hub" });
    v["source_text"] = json!(if from_project { format!("{} has a profile of its own.", if project.1.is_empty() { "This project" } else { project.1 }) } else { "This project follows the hub's profile.".to_string() });
    // each folder by what it is, then where: a long path of the agent's own state says nothing alone
    v["writable"] = json!(running.map(|a| a.rw.iter().enumerate().map(|(i, p)| match a.kinds.get(i) { Some(k) if !k.is_empty() => format!("{k}: {}", policy::short(p, home)), _ => policy::short(p, home) }).collect::<Vec<_>>()).unwrap_or_default());
    let pending = running.is_some_and(|a| &a.status != next);
    // a folder allowed since the agent started: it has it from its next start, and the sheet says so at once
    let granted: Vec<String> = running.map(|a| next_rw.iter().filter(|p| !a.rw.iter().any(|w| p.starts_with(w))).map(|p| policy::short(p, home)).collect()).unwrap_or_default();
    let mut note = if pending { format!("Settings changed since this agent started. Its next start gets: {}", headline(next)) } else { String::new() };
    if !granted.is_empty() { if !note.is_empty() { note.push(' ') } note.push_str(&format!("Allowed: {}. The agent can write there from its next start: send a message to retry.", granted.join(", "))) }
    v["pending"] = json!(note);
    v["applies"] = json!(APPLIES);
    let denials: Vec<Value> = running.map(|a| a.denials.iter().rev().filter(|d| !next_rw.iter().any(|w| Path::new(&d.path).starts_with(w))).map(|d| { let folder = folder_of(&d.path);
        let allow = policy::check_path(&folder, home).ok().filter(|p| p.is_dir());
        json!({"path": d.path, "what": d.what, "at": d.at, "text": format!("Blocked: the agent tried to {} {}.", if d.what == "network" { "reach" } else { "write" }, policy::short(Path::new(&d.path), home)),
            "allow": allow.as_ref().map(|p| json!({"label": if project.0.is_empty() { format!("Allow {}", policy::short(p, home)) } else { format!("Allow {} for this project", policy::short(p, home)) }, "action": "sandbox-allow", "value": p.to_string_lossy()})),
            "why_not": if allow.is_none() { policy::check_path(&folder, home).err().unwrap_or_default() } else { String::new() }}) }).collect()).unwrap_or_default();
    v["denials"] = json!(denials);
    let mut actions = vec![json!({"label": "Sandbox settings", "action": "settings-page", "value": "agents"})];
    if !project.0.is_empty() { for p in [Profile::Workspace, Profile::Strict, Profile::Off] { if p != next.profile { actions.push(json!({"label": format!("Use {} for this project", p.title()), "action": "setting", "value": format!("{}={}", policy::project_key(project.0, "profile"), p.id())})) } }
        if from_project { actions.push(json!({"label": "Follow the hub's profile", "action": "setting", "value": format!("{}=", policy::project_key(project.0, "profile"))})) } }
    v["actions"] = json!(actions);
    v
}
struct CapsCached {
    raw: String,
    gen: u64,
    caps: Arc<Caps>,
}
static CAPS_GEN: AtomicU64 = AtomicU64::new(1);
static CAPS_CACHE: Mutex<Option<CapsCached>> = Mutex::new(None);

fn parse_caps_cached(raw: &str) -> Option<(u64, Arc<Caps>)> {
    {
        let g = CAPS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = g.as_ref() {
            if c.raw == raw {
                return Some((c.gen, Arc::clone(&c.caps)));
            }
        }
    }
    let v = serde_json::from_str::<Value>(raw).ok()?;
    let caps = Arc::new(caps_from(&v)?);
    let gen = CAPS_GEN.fetch_add(1, Ordering::Relaxed);
    let mut g = CAPS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(CapsCached { raw: raw.to_string(), gen, caps: Arc::clone(&caps) });
    Some((gen, caps))
}

#[derive(PartialEq, Eq)]
struct HeaderKey {
    caps_gen: u64,
    active_rev: u64,
    home: String,
    project_id: String,
    project_title: String,
    thread: String,
    hub_profile: String,
    hub_net: String,
    hub_rw: String,
    hub_ro: String,
    proj_profile: String,
    proj_net: String,
    proj_rw: String,
    proj_ro: String,
}
struct HeaderCached {
    key: HeaderKey,
    value: Value,
    has_denials: bool,
    built_at: Instant,
}
static HEADER_CACHE: Mutex<Vec<HeaderCached>> = Mutex::new(Vec::new());
const HEADER_CACHE_CAP: usize = 32;
/// Only entries with active denials perform `Path::is_dir()` disk checks; refresh those after 30s.
const HEADER_DENIAL_TTL: Duration = Duration::from_secs(30);

/// Uncached reference implementation of `header`, used by parity tests and cache misses.
fn header_uncached(get: &dyn Fn(&str) -> String, project: (&str, &str), thread: &str, hub_info: &Value) -> Option<Value> {
    let caps = hub_info[INFO].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()).and_then(|v| caps_from(&v))?;
    let home = PathBuf::from(crate::plat::dirs::home_or_empty());
    let (p, status) = next_status(get, project.0, &home, &caps);
    let running = active_of(thread);
    Some(thread_view(&status, &p.rw, running.as_ref(), &caps, &home, "", project, p.profile_from_project))
}

/// A thread's sandbox for its header, from the settings and the probe's answer in the hub's info bag (None before the probe has answered).
pub fn header(get: &dyn Fn(&str) -> String, project: (&str, &str), thread: &str, hub_info: &Value) -> Option<Value> {
    let caps_raw = hub_info[INFO].as_str()?;
    let (caps_gen, caps) = parse_caps_cached(caps_raw)?;
    let home_str = crate::plat::dirs::home_or_empty();
    let active_rev = ACTIVE_REV.load(Ordering::Acquire);
    let hub_profile = get(policy::PROFILE);
    let hub_net = get(policy::NET);
    let hub_rw = get(policy::RW);
    let hub_ro = get(policy::RO);
    let (proj_profile, proj_net, proj_rw, proj_ro) = if project.0.is_empty() {
        (String::new(), String::new(), String::new(), String::new())
    } else {
        let mut kbuf = String::with_capacity(policy::PROJECT_PREFIX.len() + project.0.len() + 8);
        let mut read_part = |part: &str| {
            kbuf.clear();
            kbuf.push_str(policy::PROJECT_PREFIX);
            kbuf.push_str(project.0);
            kbuf.push('.');
            kbuf.push_str(part);
            get(&kbuf)
        };
        (read_part("profile"), read_part("net"), read_part("rw"), read_part("ro"))
    };
    {
        let mut cache = HEADER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(idx) = cache.iter().position(|c| {
            c.key.caps_gen == caps_gen
                && c.key.active_rev == active_rev
                && c.key.thread == thread
                && c.key.project_id == project.0
                && c.key.project_title == project.1
                && c.key.home == home_str
                && c.key.hub_profile == hub_profile
                && c.key.hub_net == hub_net
                && c.key.hub_rw == hub_rw
                && c.key.hub_ro == hub_ro
                && c.key.proj_profile == proj_profile
                && c.key.proj_net == proj_net
                && c.key.proj_rw == proj_rw
                && c.key.proj_ro == proj_ro
                && (!c.has_denials || c.built_at.elapsed() < HEADER_DENIAL_TTL)
        }) {
            let last = cache.len() - 1;
            if idx != last {
                let entry = cache.remove(idx);
                cache.push(entry);
            }
            return Some(cache[last].value.clone());
        }
    }
    let home = PathBuf::from(&home_str);
    let cached_get = |k: &str| -> String {
        match k {
            policy::PROFILE => hub_profile.clone(),
            policy::NET => hub_net.clone(),
            policy::RW => hub_rw.clone(),
            policy::RO => hub_ro.clone(),
            _ => match policy::split_project_key(k) {
                Some((id, "profile")) if id == project.0 => proj_profile.clone(),
                Some((id, "net")) if id == project.0 => proj_net.clone(),
                Some((id, "rw")) if id == project.0 => proj_rw.clone(),
                Some((id, "ro")) if id == project.0 => proj_ro.clone(),
                _ => get(k),
            },
        }
    };
    let (p, status) = next_status(&cached_get, project.0, &home, &caps);
    let running = active_of(thread);
    let has_denials = running.as_ref().is_some_and(|a| !a.denials.is_empty());
    let value = thread_view(&status, &p.rw, running.as_ref(), &caps, &home, "", project, p.profile_from_project);
    let key = HeaderKey {
        caps_gen,
        active_rev,
        home: home_str,
        project_id: project.0.to_string(),
        project_title: project.1.to_string(),
        thread: thread.to_string(),
        hub_profile,
        hub_net,
        hub_rw,
        hub_ro,
        proj_profile,
        proj_net,
        proj_rw,
        proj_ro,
    };
    {
        let mut cache = HEADER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|c| c.key != key);
        if cache.len() >= HEADER_CACHE_CAP {
            cache.remove(0);
        }
        cache.push(HeaderCached { key, value: value.clone(), has_denials, built_at: Instant::now() });
    }
    Some(value)
}
/// The small object a thread's header carries: enough for the badge at rest (the sheet asks `sandbox.thread`).
pub fn badge_of(v: &Value) -> Value { json!({"badge": v["badge"], "label": v["label"], "icon": v["icon"], "state": v["state"], "tone": v["tone"], "headline": v["headline"], "denied": v["denials"].as_array().map_or(0, |d| d.len())}) }

/// The policy of a thread's next start and what the machine makes of it.
pub fn next_status(get: &dyn Fn(&str) -> String, project: &str, home: &Path, caps: &Caps) -> (Policy, Status) { let p = policy::resolve(get, project, home); let s = super::status(&p, caps); (p, s) }

#[cfg(test)]
mod tests {
    use super::*;
    fn full() -> Caps { Caps { os: "linux".into(), bwrap: Some("/usr/bin/bwrap".into()), bwrap_version: "0.11.1".into(), bwrap_works: true, bwrap_net: true, landlock_abi: 7, helper: Some("/x/backplane-hub".into()), kernel: "7.0.0".into(), ..Caps::default() } }
    fn labels(r: &[Value]) -> Vec<String> { r.iter().map(|x| x["label"].as_str().unwrap_or("").to_string()).collect() }
    fn none(_: &str) -> String { String::new() }
    #[test] fn the_probes_answer_survives_the_info_bag() { let c = full(); assert_eq!(caps_from(&caps_json(&c)).unwrap(), c); assert_eq!(caps_from(&json!({})), None); }
    #[test] fn the_page_says_what_is_in_force_then_the_choice_then_the_machine() {
        let h = PathBuf::from("/home/user"); let c = full(); let projects = vec![("p1".to_string(), "Amp".to_string()), ("p2".to_string(), "Rover".to_string())];
        let s = |k: &str| match k { "sandbox.profile" => "strict", "sandbox.rw" => "/data/sets\n~/.ssh", "sandbox.project.p2.profile" => "off", _ => "" }.to_string();
        let r = rows(&s, &Page { caps: Some(&c), projects: &projects, home: &h, draft: &none });
        let l = labels(&r);
        assert_eq!(&l[..5], ["Sandbox", "Now", "Profile", "Workspace allows", "Strict allows"]);
        assert_eq!((r[1]["badge"].as_str(), r[1]["tone"].as_str()), (Some("bwrap+landlock"), Some("ok"))); assert!(r[1]["note"].as_str().unwrap().starts_with("Sandboxed: Strict, enforced by bwrap+landlock."));
        assert_eq!(r[2]["buttons"].as_array().unwrap().iter().map(|b| (b["label"].as_str().unwrap(), b["on"].as_bool().unwrap())).collect::<Vec<_>>(), [("Off", false), ("Workspace", false), ("Strict", true)]);
        assert_eq!(r[2]["buttons"][1]["value"], "sandbox.profile=workspace");
        let at = |name: &str| l.iter().position(|x| x == name).unwrap_or_else(|| panic!("{name} in {l:?}"));
        assert!(at("Network") < at("Extra writable folders") && at("Extra writable folders") < at("/data/sets") && at("~/.ssh") < at("Add a writable folder") && at("Extra readable folders") < at("Projects"));
        assert_eq!(r[at("~/.ssh")]["tone"], "bad", "a stored folder that is refused today is said so, with Remove"); assert_eq!(r[at("~/.ssh")]["buttons"][0]["action"], "sandbox-rm-rw");
        assert_eq!(r[at("Amp")]["note"], "Default: Strict."); assert!(r[at("Rover")]["note"].as_str().unwrap().starts_with("Own profile: Off. Not sandboxed") && r[at("Rover")]["changed"] == true);
        assert_eq!(r[at("Rover")]["buttons"].as_array().unwrap().len(), 4); assert_eq!(r[at("Amp")]["buttons"][0]["on"], true);
        assert!(at("What this machine can enforce") < at("Bubblewrap") && r[at("Landlock")]["mark"] == "done");
        // off: no network or folder rows (they would change nothing), the machine's findings stay
        let off = labels(&rows(&none, &Page { caps: Some(&c), projects: &[], home: &h, draft: &none }));
        assert!(!off.contains(&"Network".to_string()) && !off.contains(&"Projects".to_string()) && off.contains(&"Bubblewrap".to_string()), "{off:?}");
        // a machine with nothing: the status row warns and names the fix, and never says sandboxed
        let bare = Caps { os: "linux".into(), bwrap_error: "bwrap is not installed".into(), landlock_error: "this kernel was built without Landlock".into(), ..Caps::default() };
        let w = |k: &str| if k == "sandbox.profile" { "workspace".to_string() } else { String::new() };
        let r = rows(&w, &Page { caps: Some(&bare), projects: &[], home: &h, draft: &none });
        assert_eq!((r[1]["badge"].as_str(), r[1]["tone"].as_str()), (Some("not sandboxed"), Some("warn"))); assert!(r.iter().any(|x| x["label"] == "Bubblewrap" && x["note"].as_str().unwrap().contains("apt install bubblewrap") && x["mark"] == "missing"));
        let r = rows(&s, &Page { caps: Some(&bare), projects: &[], home: &h, draft: &none });
        assert_eq!((r[1]["badge"].as_str(), r[1]["tone"].as_str()), (Some("blocked"), Some("bad")));
        let typed = |k: &str| match k { "sbxrw" => "/etc".to_string(), "sbxrw.err" => "/etc is part of the system.".to_string(), _ => String::new() };
        let r = rows(&w, &Page { caps: Some(&c), projects: &[], home: &h, draft: &typed });
        let add = r.iter().find(|x| x["label"] == "Add a writable folder").unwrap(); assert_eq!((add["fields"][0]["value"].as_str(), add["tone"].as_str(), add["note"].as_str()), (Some("/etc"), Some("bad"), Some("/etc is part of the system.")));
    }
    #[test] fn folders_are_added_checked_and_removed() {
        let d = crate::plat::tmp::dir("sbx-act"); let home = d.join("home"); std::fs::create_dir_all(home.join("sets")).unwrap(); std::fs::create_dir_all(home.join(".ssh")).unwrap(); std::fs::write(home.join("file"), "x").unwrap();
        let cur = |k: &str| if k == "sandbox.rw" { "~/sets".to_string() } else { String::new() };
        assert_eq!(act(&none, &home, "sandbox-add-rw", "", "~/sets", "").unwrap(), vec![("sandbox.rw".to_string(), "~/sets".to_string())]);
        assert!(act(&cur, &home, "sandbox-add-rw", "", &home.join("sets").to_string_lossy(), "").unwrap_err().contains("already"));
        assert!(act(&none, &home, "sandbox-add-rw", "", "~/.ssh", "").unwrap_err().contains("logins and keys"));
        assert!(act(&none, &home, "sandbox-add-rw", "", "~/nope", "").unwrap_err().contains("does not exist"));
        assert!(act(&none, &home, "sandbox-add-ro", "", "~/file", "").unwrap_err().contains("is a file"));
        assert_eq!(act(&cur, &home, "sandbox-rm-rw", "~/sets", "", "").unwrap(), vec![("sandbox.rw".to_string(), String::new())]);
        assert_eq!(act(&none, &home, "sandbox-allow", &home.join("sets").to_string_lossy(), "", "p1").unwrap(), vec![("sandbox.project.p1.rw".to_string(), "~/sets".to_string())]);
        assert!(act(&none, &home, "sandbox-format-disk", "", "", "").is_err());
    }
    #[test] fn a_refusal_in_tool_output_becomes_a_denial_with_a_way_to_allow_it() {
        let rw = vec![PathBuf::from("/w/proj")];
        assert_eq!(refused_paths("bash: /data/out/log.txt: Read-only file system\ncp: cannot create regular file '/w/proj/x': Permission denied\ntouch: cannot touch '/home/user/.ssh/k': Read-only file system\nall fine /data/ok", &rw), ["/data/out/log.txt", "/home/user/.ssh/k"]);
        assert!(refused_paths("error: Permission denied (publickey).", &rw).is_empty() && refused_paths("open /dev/tty: Permission denied", &rw).is_empty());
        let d = crate::plat::tmp::dir("sbx-deny"); let home = d.join("home"); std::fs::create_dir_all(home.join("out")).unwrap(); std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let c = full(); let st = super::super::status(&Policy { profile: Profile::Workspace, ..Policy::off() }, &c);
        let th = format!("t-deny-{}", std::process::id());
        assert!(!note_output(&th, "x: Read-only file system /a/b", 1), "a thread with no sandboxed agent notes nothing");
        started(&th, st.clone(), rw.clone(), vec!["Project"]);
        assert!(note_output(&th, &format!("sh: {}: Read-only file system\ntouch: '{}': Read-only file system", home.join("out/a.txt").display(), home.join(".ssh/k").display()), 7));
        assert!(!note_output(&th, &format!("sh: {}: Read-only file system", home.join("out/a.txt").display()), 8), "said once");
        let a = active_of(&th).unwrap();
        let v = thread_view(&st, &[], Some(&a), &c, &home, "bench", ("p1", "Amp"), false);
        assert_eq!((v["badge"].as_str(), v["state"].as_str(), v["denials"].as_array().unwrap().len()), (Some("bwrap+landlock"), Some("enforced"), 2));
        assert_eq!((v["label"].as_str(), v["icon"].as_str()), (Some("Workspace · bwrap+landlock"), Some("shield-check")));
        let (ssh, out) = (&v["denials"][0], &v["denials"][1]);
        assert_eq!(out["text"], "Blocked: the agent tried to write ~/out/a.txt."); assert_eq!(out["allow"]["label"], "Allow ~/out for this project"); assert_eq!(out["allow"]["action"], "sandbox-allow");
        assert!(ssh["allow"].is_null() && ssh["why_not"].as_str().unwrap().contains("logins and keys"), "{ssh}");
        assert_eq!(v["writable"], json!(["Project: /w/proj"])); assert_eq!(v["pending"], ""); assert_eq!(badge_of(&v)["denied"], 2);
        // the folder allowed: its refusal is settled at once (the count drops), and the sheet says when the agent gets it
        let v = thread_view(&st, &[home.join("out")], Some(&a), &c, &home, "bench", ("p1", "Amp"), false);
        assert_eq!(badge_of(&v)["denied"], 1); assert!(v["denials"][0]["path"].as_str().unwrap().contains(".ssh")); assert!(v["pending"].as_str().unwrap().starts_with("Allowed: ~/out. The agent can write there from its next start"), "{}", v["pending"]);
        // the settings changed under a running agent: the badge keeps what runs, and says what comes next
        let next = super::super::status(&Policy::off(), &c);
        let v = thread_view(&next, &[], Some(&a), &c, &home, "bench", ("p1", "Amp"), true);
        assert_eq!(v["badge"], "bwrap+landlock"); assert!(v["pending"].as_str().unwrap().contains("Not sandboxed"), "{}", v["pending"]);
        assert!(v["actions"].as_array().unwrap().iter().any(|a| a["label"] == "Follow the hub's profile"));
        ended(&th); assert!(active_of(&th).is_none());
        let v = thread_view(&next, &[], None, &c, &home, "bench", ("", ""), false); assert_eq!((v["badge"].as_str(), v["tone"].as_str(), v["label"].as_str(), v["icon"].as_str()), (Some("off"), Some(""), Some("Sandbox off"), Some("shield-off")));
    }
    #[test] fn a_blocked_start_names_the_missing_piece_and_the_next_step() {
        let bare = Caps { os: "linux".into(), bwrap_error: "bwrap is not installed".into(), landlock_error: "this kernel was built without Landlock".into(), ..Caps::default() };
        let m = blocked_message(&super::super::status(&Policy { profile: Profile::Strict, ..Policy::off() }, &bare));
        assert!(m.contains("bwrap is not installed") && m.contains("Check again") && m.contains("Workspace"), "{m}");
        // it reads like a missing provider ("… is not installed"), which would send the turn down the fallback order: the launcher tells them apart
        assert!(is_blocked_message(&m) && is_blocked_message(&format!("could not start claude: {m}")) && !is_blocked_message("could not start codex: codex is not installed"));
    }

    #[test] fn header_cache_parity_invalidation_and_bench() {
        let d = crate::plat::tmp::dir("sbx-hdr-bench");
        let deny_dir = d.join("blocked-out");
        std::fs::create_dir_all(&deny_dir).unwrap();
        let c = full();
        let info = json!({ INFO: caps_json(&c).to_string() });
        let th = format!("t-hdr-{}", std::process::id());
        let profile = std::cell::RefCell::new("workspace".to_string());
        let proj_profile = std::cell::RefCell::new(String::new());
        let rw_extra = std::cell::RefCell::new(String::new());
        let get = |k: &str| match k {
            policy::PROFILE => profile.borrow().clone(),
            policy::RW => rw_extra.borrow().clone(),
            "sandbox.project.p1.profile" => proj_profile.borrow().clone(),
            _ => String::new(),
        };

        // 1. Missing caps -> None
        assert_eq!(header(&get, ("p1", "Amp"), &th, &json!({})), None);

        // 2. Parity across hub/project settings, title changes, and active lifecycle
        let h1 = header(&get, ("p1", "Amp"), &th, &info).unwrap();
        let u1 = header_uncached(&get, ("p1", "Amp"), &th, &info).unwrap();
        assert_eq!(h1, u1, "cold header must match uncached");
        let h1_hit = header(&get, ("p1", "Amp"), &th, &info).unwrap();
        assert_eq!(h1_hit, u1, "cached header hit must match uncached");

        // Project title change invalidates
        let h_title = header(&get, ("p1", "Rover"), &th, &info).unwrap();
        assert_eq!(h_title, header_uncached(&get, ("p1", "Rover"), &th, &info).unwrap());
        assert_eq!(h_title["project_title"], "Rover");

        // Project profile override invalidates
        *proj_profile.borrow_mut() = "strict".into();
        let h_strict = header(&get, ("p1", "Amp"), &th, &info).unwrap();
        assert_eq!(h_strict, header_uncached(&get, ("p1", "Amp"), &th, &info).unwrap());
        assert_eq!(h_strict["profile"], "strict");
        *proj_profile.borrow_mut() = String::new();

        // Active agent start + refusal on disk + end all invalidate via ACTIVE_REV
        let st = super::super::status(&Policy { profile: Profile::Workspace, ..Policy::off() }, &c);
        started(&th, st, vec![d.join("proj")], vec!["Project"]);
        let h_started = header(&get, ("p1", "Amp"), &th, &info).unwrap();
        assert_eq!(h_started, header_uncached(&get, ("p1", "Amp"), &th, &info).unwrap());

        assert!(note_output(&th, &format!("sh: {}: Read-only file system", deny_dir.join("a.txt").display()), 42));
        let h_denied = header(&get, ("p1", "Amp"), &th, &info).unwrap();
        let u_denied = header_uncached(&get, ("p1", "Amp"), &th, &info).unwrap();
        assert_eq!(h_denied, u_denied, "active denial must invalidate and match uncached");
        assert_eq!(h_denied["denials"].as_array().unwrap().len(), 1);

        // Benchmark with active denial (disk stat in uncached vs cached)
        let iters = 1000u32;
        let t0 = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(header_uncached(&get, ("p1", "Amp"), &th, &info));
        }
        let uncached_deny_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t0 = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(header(&get, ("p1", "Amp"), &th, &info));
        }
        let cached_deny_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        ended(&th);
        let h_ended = header(&get, ("p1", "Amp"), &th, &info).unwrap();
        assert_eq!(h_ended, header_uncached(&get, ("p1", "Amp"), &th, &info).unwrap());
        assert_eq!(h_ended["denials"].as_array().unwrap().len(), 0);

        // Benchmark idle (no active denial)
        let t0 = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(header_uncached(&get, ("p1", "Amp"), &th, &info));
        }
        let uncached_idle_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t0 = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(header(&get, ("p1", "Amp"), &th, &info));
        }
        let cached_idle_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        eprintln!(
            "SANDBOX_HEADER_BENCH: idle uncached={uncached_idle_us:.2}us/op -> cached={cached_idle_us:.2}us/op ({:.1}x) | denial uncached={uncached_deny_us:.2}us/op -> cached={cached_deny_us:.2}us/op ({:.1}x)",
            uncached_idle_us / cached_idle_us.max(0.001),
            uncached_deny_us / cached_deny_us.max(0.001),
        );
    }
}
