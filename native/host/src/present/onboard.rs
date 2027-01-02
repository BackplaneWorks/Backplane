//! The first-run setup on a computer: three steps (Tools and agents, Your project, Meet your bots). Phones have none:
//! they pair and open the uberbot (docs/ALWAYS-ON.md, D9). Pure: `view` turns the state, the
//! session and the hub's info into what a client draws, `act` turns a press into a session patch and hub requests. Nothing here runs a program;
//! `settings/onboard.rs` runs the checks and keeps them in the setting `onboard.checks`, so a result redraws every client and outlives a restart.
//!
//! Step 1 is a gate: until one agent is set up, no press goes past it, whatever client sends it (`gate`, `walk`, `act`).
//!
//! What lasts is in settings, so a step skipped on one client is skipped on all: `onboard.step` (the step reached), `onboard.skipped` and
//! `onboard.seen` (comma lists of step ids), `onboard.done` ("1": finished or ended). A view keeps `@ob.step` (the step on screen), `@ob.closed`
//! ("1": Finish later, until the next launch), `@ob.open` ("1": asked for from Settings) and `@ob.leaving` (ended, its save under way) in its drafts.
//!
//! Every word a person reads is in this file, and follows the rules of the unslop skill
//! (docs/onboarding.md says where it comes from).
use super::settings::Out;
use crate::state::State;
use serde_json::{json, Value};

/// Who is asking. `phone`: an app, which has no setup (it only pairs). The hub's own `os` decides the install words.
#[derive(Clone, Debug, PartialEq)]
pub struct Client { pub phone: bool, pub os: String, pub launcher: bool }
impl Client {
    pub fn of(p: &Value) -> Client {
        let c = &p["client"];
        Client { phone: c["kind"].as_str() != Some("desktop"), os: c["os"].as_str().unwrap_or("").to_string(), launcher: c["launcher"].as_bool().unwrap_or(false) }
    }
}

/// The hardware tools' groups (Electronics, Mechanical CAD): what is found here, and how to get the rest.
#[path = "../onboarding_tools.rs"]
mod hardware;

/// The person's own folder on the hub's machine: where a first project goes.
pub fn home_dir() -> String { crate::plat::dirs::home_or_empty() }
/// The first project's suggested folder under the person's folder, in that folder's own separators (`C:\Users\ann\Backplane\first-board`).
fn first_board(user_home: &str) -> String {
    use crate::plat::dirs::{join, win_abs, Os};
    join(if win_abs(user_home) { Os::Windows } else { Os::Linux }, user_home, &["Backplane", "first-board"])
}

/// The same as the Folder field shows it: under the person's folder as `~/Backplane/first-board`, which fits the box (the full path showed only
/// its tail, "/Backplane/first-board", like a folder at the top of the disk). Windows keeps the full path (no `~` there).
fn first_board_shown(user_home: &str) -> String {
    if user_home.is_empty() || crate::plat::dirs::win_abs(user_home) { first_board(user_home) } else { "~/Backplane/first-board".into() }
}

/// A project's folder as the person reads it: a Windows folder in Windows separators (`E:\p\Backplane\first-board`; the hub keeps roots
/// with `/`, which showed as `E:/p/Backplane/first-board`: Windows QA F7, 0.17), any other as it is kept.
fn root_shown(root: &str) -> String {
    let b = root.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\');
    if drive || root.starts_with("\\\\") || root.starts_with("//") { root.replace('/', "\\") } else { root.to_string() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark { Done, Skipped, Todo }
impl Mark { pub fn word(self) -> &'static str { match self { Mark::Done => "done", Mark::Skipped => "skipped", Mark::Todo => "todo" } } }

/// One step as drawn: its words, the keys of its own (`own`: merged into the page), and whether it is done.
pub struct Step { pub id: &'static str, pub rail_title: &'static str, pub title: String, pub body: String, pub own: Value, pub done: bool }

/// The steps' ids in order. Ids of earlier setups map to the matching step via `map_step_id`, so interrupted setups resume.
#[cfg(test)]
pub const STEPS: &[&str] = &["setup", "project", "bots"];

/// Maps both current and legacy step ids to the active 3-step ids.
pub fn map_step_id(id: &str) -> &'static str {
    match id {
        "setup" | "welcome" | "cloud" | "agents" | "tools" => "setup",
        "project" | "start" => "project",
        "bots" | "uber" | "alwayson" | "done" => "bots",
        _ => "",
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn set<'a>(st: &'a State, k: &str) -> &'a str { st.settings.get(k).map(String::as_str).unwrap_or("") }
pub fn draft<'a>(session: &'a Value, k: &str) -> &'a str { s(&session["drafts"], k) }
fn list(v: &str) -> Vec<&str> { v.split(',').filter(|x| !x.is_empty()).collect() }
pub fn btn(label: &str, action: &str, value: &str, on: bool) -> Value { json!({"label": label, "action": action, "value": value, "on": on}) }
pub fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value {
    let mut r = json!({"label": label, "note": note, "buttons": buttons});
    // a note that is a value (a path, an id, a link, a commit: md/copy.rs) has a copy button in every client
    if crate::md::copy::inline_kind(note).is_some() { r["copy"] = json!(note) }
    r
}
pub fn copy(cmd: &str) -> Value { btn("Copy", "copy", cmd, false) }
pub fn link(label: &str, url: &str) -> Value { btn(label, "open-url", url, false) }

/// Everything setup says or looks for that differs by system. A new system is one more entry in `PLATFORMS`: the steps read only this, and the tests walk the list.
pub struct Platform {
    /// The hub's `os`.
    pub id: &'static str,
    /// The command that opens Backplane from a terminal.
    pub launcher: &'static str,
    /// Where the checks look, after PATH: kicad-cli's names and folders, FreeCAD's console names.
    pub kicad_names: &'static [&'static str], pub kicad_places: &'static [&'static str], pub freecad_names: &'static [&'static str],
}
pub const PLATFORMS: &[Platform] = &[
    Platform { id: "linux", launcher: "backplane",
        kicad_names: &["kicad-cli"], kicad_places: &["/usr/bin/kicad-cli", "/usr/local/bin/kicad-cli"], freecad_names: &["freecadcmd", "FreeCADCmd"] },
    Platform { id: "darwin", launcher: "backplane",
        kicad_names: &["kicad-cli"], kicad_places: &["/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli"], freecad_names: &["freecadcmd", "FreeCADCmd"] },
    Platform { id: "windows", launcher: "backplane.exe",
        kicad_names: &["kicad-cli.exe"], kicad_places: &["C:\\Program Files\\KiCad\\10.0\\bin\\kicad-cli.exe", "C:\\Program Files\\KiCad\\9.0\\bin\\kicad-cli.exe"], freecad_names: &["FreeCADCmd.exe", "freecadcmd.exe"] },
];
/// The entry for this hub's system; one with no entry yet reads the first.
pub fn platform(os: &str) -> &'static Platform { PLATFORMS.iter().find(|p| p.id == os).unwrap_or(&PLATFORMS[0]) }

/// An agent setup checks for, its guide and its sign-in command.
pub struct Agent { pub id: &'static str, pub name: &'static str, pub guide: &'static str, pub sign_in: &'static str }
pub const AGENTS: &[Agent] = &[
    Agent { id: "claude", name: "Claude Code", guide: "https://code.claude.com/docs/en/setup", sign_in: "" },
    Agent { id: "codex", name: "Codex", guide: "https://developers.openai.com/codex/cli", sign_in: "" },
    Agent { id: "agy", name: "Antigravity", guide: "https://antigravity.google", sign_in: "agy, then sign in" },
    Agent { id: "grok", name: "Grok Build", guide: "https://x.ai/cli", sign_in: "grok login" },
    Agent { id: "muse", name: "Muse Code", guide: "https://dev.meta.ai/docs/muse-code/auth", sign_in: "muse login" },
    Agent { id: "opencode", name: "OpenCode", guide: "https://opencode.ai", sign_in: "opencode auth login" },
    Agent { id: "pi", name: "Pi", guide: "https://pi.dev", sign_in: "pi, then /login" },
    Agent { id: "dsh", name: "DeepSeek Harness", guide: "https://deepseek-harness.github.io/deepseek-harness/en/guide/quickstart", sign_in: "dsh web, then Settings, Models" },
    Agent { id: "omp", name: "Oh My Pi", guide: "https://github.com/can1357/oh-my-pi", sign_in: "omp, then /login" },
];

/// What the checks found, and the state's own answers (step 4's rows read it too: present/onboard_alwayson.rs).
pub struct Facts<'a> { allowed_agents: Vec<&'static Agent>, pub st: &'a State, pub info: &'a Value, pub os: String, pub home: String, pub checks: Value, pub checked: bool, pub machines: Value, pub installs: Value, pub arch: String }
impl<'a> Facts<'a> {
    pub fn of(st: &'a State, info: &'a Value) -> Facts<'a> {
        let checks: Value = st.settings.get("onboard.checks").and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
        // An empty provider summary can mean either unrestricted or no overlap.
        // Resolve eligibility once for cards, the gate and the default login.
        let policy = crate::enterprise::policy::from_state_cached(st);
        let allowed_agents = AGENTS.iter().filter(|a| policy.check_llm(provider_of(a.id), "default", None, "").is_ok()).collect();
        Facts { allowed_agents, st, info, os: { let o = s(info, "os"); if o.is_empty() { "linux".into() } else { o.to_string() } }, home: s(info, "home").into(),
            checked: checks.is_object(), machines: info["machines"].clone(), installs: serde_json::from_str(s(info, "onboard.installs")).unwrap_or(Value::Null), arch: s(info, "arch").into(), checks }
    }
    pub fn agent(&self, id: &str) -> &Value { &self.checks["agents"][id] }
    pub fn found(&self, id: &str) -> bool { !s(self.agent(id), "path").is_empty() }
    pub fn accounts(&self, id: &str) -> Vec<String> { self.checks["accounts"][id].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect() }
    pub fn runs(&self, tool: &str) -> bool { self.checks[tool]["runs"].as_bool().unwrap_or(false) }
    pub fn projects(&self) -> Vec<&crate::state::Project> { self.st.projects.values().filter(|p| !p.removed).collect() }
}

fn looking(f: &Facts) -> &'static str { if f.checked { "" } else { "Checking this machine." } }
fn warn(mut r: Value) -> Value { r["tone"] = json!("warn"); r }

/// A press's requests to the hub, in order, each with the view's next request id.
pub struct Ask<'a> { pub hub: &'a str, pub rid: u64, pub cmds: Vec<Value> }
impl<'a> Ask<'a> {
    pub fn send(&mut self, m: &str, p: Value) { send(self.hub, &mut self.rid, &mut self.cmds, m, p) }
    pub fn put(&mut self, k: &str, v: &str) { put(self.hub, &mut self.rid, &mut self.cmds, k, v) }
}

// ---- the steps ----

/// What setup offers beside its gate, behind "More options": anonymous usage, the data folder, tools installed
/// somewhere unusual, the 0.14 import, and the organization sign-in.
fn setup_extras(f: &Facts, session: &Value, c: &Client, oc: &super::onboard_cloud::OrgConfigured) -> Vec<Value> {
    let mut rows = vec![];
    if oc.seat_tier != "bot_only" {
        if f.checked && draft(session, "@ob.kicadlocate") != "1" && s(f.info, "kicad.status") != "ok" && !kicad_installing(f.info) {
            rows.push(locate(f.st, session, "obkicad", "Locate KiCad", if f.os == "windows" { "kicad-cli.exe" } else { "kicad-cli" }, "kicad.path", "ob-kicad"));
        }
        if f.checked && !f.runs("freecad") && f.checks["freecad"]["checking"] != true {
            rows.push(locate(f.st, session, "obfreecad", "Locate FreeCAD", "freecadcmd", "freecad.path", "ob-freecad"));
        }
    }
    rows.push(if oc.signed_in { row("Backplane Enterprise", &[oc.email.as_str(), oc.org.as_str()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" \u{b7} "), vec![btn("Show", "ob-cloud-mode", "enterprise", false)]) }
        else { row("Backplane Enterprise", "Use your organization's policy and settings.", vec![btn("Sign in", "ob-cloud-mode", "enterprise", false)]) });
    rows.push(usage_row(f));
    let mut folder = row("Data folder", &format!("{}. Threads, settings, and keys live here.", f.home), vec![]);
    if c.launcher { folder["buttons"] = json!([btn("Choose another", "ob-home", "", false)]); }
    rows.push(folder);
    if let Some(v) = import_info(f.info) {
        let from = s(&v, "from");
        rows.push(row("Backplane 0.14", &if from.is_empty() { "Your 0.14 data was copied into this hub.".to_string() } else { format!("0.14 data found at {from}. Read-only import available.") }, vec![]));
        rows.extend(import_rows(f.info));
    }
    rows
}

/// The anonymous-usage switch, one row: On is preselected, and finishing setup with it on is the choice (docs/telemetry.md).
fn usage_row(f: &Facts) -> Value {
    let off = crate::settings::telemetry::off(set(f.st, "telemetry.share"), set(f.st, "telemetry.usage.asked"), set(f.st, "onboard.usage"));
    row("Share anonymous usage", USAGE_NOTE, vec![btn("On", "ob-usage", "on", !off), btn("Off", "ob-usage", "off", off)])
}
/// What the telemetry step says is sent, concisely.
pub const USAGE_NOTE: &str = "Anonymous usage counts only. Never conversations, code, or keys. Change in Settings → About → Privacy.";

// ---- the 0.14 import (import014/mod.rs does it; these are its words) ----

/// The import as the hub info `import.v014` tells it. None: no 0.14 home on this computer and nothing imported.
pub fn import_info(info: &Value) -> Option<Value> { info["import.v014"].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()).filter(|v| v["state"].is_string() && v["state"] != "none") }
fn num(v: &Value, k: &str) -> u64 { v[k].as_u64().unwrap_or(0) }
fn many(n: u64, one: &str, more: &str) -> String { format!("{} {}", super::tokstats::num(n), if n == 1 { one } else { more }) }
/// "12 projects, 1045 threads with 170677 messages, 6 bots with 1293 memories, ..." for what is not zero.
pub fn import_counted(c: &Value) -> String {
    let mut parts = vec![];
    if num(c, "projects") > 0 { parts.push(many(num(c, "projects"), "project", "projects")) }
    if num(c, "threads") > 0 { parts.push(format!("{} with {}", many(num(c, "threads"), "thread", "threads"), many(num(c, "messages"), "message", "messages"))) }
    else if num(c, "messages") > 0 { parts.push(format!("{} in threads already here", many(num(c, "messages"), "new message", "new messages"))) }
    if num(c, "bots") > 0 || num(c, "memories") > 0 { parts.push(format!("{} with {}", many(num(c, "bots"), "bot", "bots"), many(num(c, "memories"), "memory", "memories"))) }
    if num(c, "rooms") > 0 || num(c, "posts") > 0 { parts.push(format!("{} with {}", many(num(c, "rooms"), "room", "rooms"), many(num(c, "posts"), "post", "posts"))) }
    if num(c, "routines") > 0 { parts.push(many(num(c, "routines"), "routine", "routines")) }
    if num(c, "settings") > 0 { parts.push(many(num(c, "settings"), "setting", "settings")) }
    if num(c, "devices") > 0 { parts.push(many(num(c, "devices"), "paired device", "paired devices")) }
    // on its own (Import again on a home imported before 0.14's subagents came under their threads): said, so it is not "Nothing new"
    if num(c, "threads") == 0 && num(c, "parents") > 0 { parts.push(format!("{} under the threads that started them", many(num(c, "parents"), "subagent thread", "subagent threads"))) }
    match parts.len() { 0 => "Nothing new.".into(), 1 => format!("{}.", parts[0]), n => format!("{} and {}.", parts[..n - 1].join(", "), parts[n - 1]) }
}
/// The label and words for one note on what stays behind or needs doing.
pub fn import_note(n: &Value) -> (String, String) {
    let (k, c) = (s(n, "k"), num(n, "n"));
    let (l, t) = match k {
        "runs" => ("Mail runs", format!("{} in 0.14. They were the mailroom's own working threads, and its mail stays with them.", if c == 1 { "1 mail run stays".to_string() } else { format!("{c} mail runs stay") })),
        "routines-off" => ("Routines", format!("{} switched off, so none runs twice while 0.14 still runs. Turn each on in its bot's Routines tab.", if c == 1 { "1 routine arrives".to_string() } else { format!("{c} routines arrive") })),
        "machines" => ("Other machines", "Links to your other machines stay in 0.14. Link them again in Settings, Devices.".into()),
        "keys-stay" => ("Keys", "Keys, webhook secrets and sign-ins stay in 0.14 unless you import with keys.".into()),
        "google" => ("Google", "The Google connection is not part of this version and stays in 0.14.".into()),
        "clashes" => ("Name clashes", format!("{} in 0.14 because this hub already uses {} for something else.", if c == 1 { "1 item stays".to_string() } else { format!("{c} items stay") }, if c == 1 { "its name" } else { "their names" })),
        "fresh" => ("Starts fresh", "Turn state, queues, wakes, locks and usage meters start fresh here.".into()),
        "running" => ("0.14 is running", "0.14 is still running. Import again later to bring what it adds after now.".into()),
        "bot-folder" => ("Bot folder", format!("The folder of {} holds {} GB and stays at {}. Its threads and memory came across.", s(n, "name"), num(n, "gb"), s(n, "path"))),
        "copy-failed" => ("Not copied", format!("{} could not be copied: {}.", s(n, "path"), s(n, "why").trim_end_matches('.'))),
        "sign-in" => ("Sign in again", format!("Sign in again to {}. Their history came across.", n["names"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default())),
        "accounts-later" => ("Accounts", "The account profiles were copied but not added yet. Import again once the hub has finished starting.".into()),
        "vault-failed" => ("Keys", format!("The 0.14 keys did not come: {}. Add them again in Settings, API keys.", s(n, "why").trim_end_matches('.'))),
        _ => ("", String::new()),
    };
    (l.to_string(), t)
}
/// The rows for the import, in setup and in Settings, Import.
pub fn import_rows(info: &Value) -> Vec<Value> {
    let Some(v) = import_info(info) else { return vec![row("Nothing to import", "No Backplane 0.14 data was found on this computer. If it is in another folder, start the hub with BACKPLANE_IMPORT_FROM set to that folder.", vec![])] };
    let notes = |v: &Value| v["notes"].as_array().into_iter().flatten().map(import_note).filter(|(_, t)| !t.is_empty()).map(|(l, t)| row(&l, &t, vec![])).collect::<Vec<_>>();
    let mut rows = vec![];
    match s(&v, "state") {
        "found" => rows.push(row("What is there", "Not counted yet. Counting reads the 0.14 log and changes nothing.", vec![btn("Count", "ob-import", "scan", true)])),
        "scanning" => rows.push(row("Counting", "Reading the 0.14 log.", vec![])),
        "ready" => {
            let c = &v["counts"];
            if num(c, "lines") == 0 { rows.push(row("Nothing new", "Everything in the 0.14 log is here already.", vec![btn("Count again", "ob-import", "scan", false)])) }
            else {
                rows.push(row("What comes across", &import_counted(c), vec![]));
                rows.push(row("Import", "Copies them into this hub now. Keys and sign-ins stay in 0.14.", vec![btn("Import", "ob-import", "run", true)]));
                rows.push(row("Import with keys", "Also copies the vault, the voice key, webhook secrets and your Claude and Codex sign-ins. If 0.14 keeps running, one of them may ask you to sign in again.", vec![btn("Import with keys", "ob-import", "run-secrets", false)]));
            }
            rows.extend(notes(&v));
        }
        "running" => rows.push(row("Importing", &if num(&v, "of") == 0 { "Reading the 0.14 log.".to_string() } else { format!("{} of {} events written.", num(&v, "done"), num(&v, "of")) }, vec![])),
        "done" => {
            let c = &v["counts"];
            let what = if num(c, "lines") == 0 { "Nothing new came across: everything was here already.".to_string() } else { import_counted(c) };
            rows.push(row("Imported", &what, vec![]));
            rows.push(row("Import again", "Counts what 0.14 added since. Nothing already here comes twice.", vec![btn("Count again", "ob-import", "scan", false)]));
            rows.extend(notes(&v));
        }
        _ => { let mut r = row("The import stopped", s(&v, "why"), vec![btn("Try again", "ob-import", "scan", true)]); r["tone"] = json!("warn"); rows.push(r) }
    }
    rows
}
/// The window over everything while a 0.14 home comes across, and after it until the person has seen what came (`import014::ACK`); a failure until they
/// retry or put it off for this launch (`@import.later`). The desktop draws it as it is: a title, a body, the bar (`pct`), lines and buttons. It has no close
/// while the import runs: the hub serves meanwhile, and the window comes back on every client until the import ends.
pub fn import_overlay(st: &State, session: &Value, info: &Value) -> Option<Value> {
    let v = import_info(info)?;
    import_card(&v, set(st, super::super::import014::ACK) == v["at"].to_string(), draft(session, "@import.later") == "1")
}
/// The card for one import state (the info key's value, or a data/1 `migrating` frame): what the desktop's overlay and the phones' banner show. `seen`: the
/// person has seen this result; `later`: they put off a failure for now.
pub fn import_card(v: &Value, seen: bool, later: bool) -> Option<Value> {
    let v = v.clone();
    let btns = |b: Vec<Value>| Value::Array(b);
    match s(&v, "state") {
        "running" => {
            let (p, t) = (&v["projects"], &v["threads"]);
            let mut lines = vec![];
            if v["phase"] == "writing" { lines.push(format!("{} of {} projects \u{b7} {} of {} threads \u{b7} {} of {} events", super::tokstats::num(p[0].as_u64().unwrap_or(0)), super::tokstats::num(p[1].as_u64().unwrap_or(0)), super::tokstats::num(t[0].as_u64().unwrap_or(0)), super::tokstats::num(t[1].as_u64().unwrap_or(0)), super::tokstats::num(num(&v, "done")), super::tokstats::num(num(&v, "total")))); }
            else if v["phase"] == "reading" && num(&v, "total") > 0 { lines.push(format!("{} of {} MB read", num(&v, "done") >> 20, num(&v, "total") >> 20)); }
            else if v["phase"] == "copying" { lines.push(format!("{} files copied", super::tokstats::num(num(&v, "done")))); }
            if !s(&v, "current").is_empty() { lines.push(format!("Now: {}", s(&v, "current"))); }
            lines.push(match v["eta_s"].as_u64() { Some(e) if e >= 60 => format!("About {} min left in this step.", (e + 59) / 60), Some(e) => format!("About {e} s left in this step."), None => "Measuring how long this step takes.".into() });
            Some(json!({"state": "running", "title": "Bringing your 0.14 work across\u{2026}", "body": format!("{}. Backplane works meanwhile, and your 0.14 folder is only read.", s(&v, "what")), "pct": num(&v, "pct"), "lines": lines, "buttons": btns(vec![])}))
        }
        "done" => {
            if seen { return None }
            let c = &v["counts"];
            let what = if num(c, "lines") == 0 { "Nothing new came across: everything was here already.".to_string() } else { import_counted(c) };
            let mut lines: Vec<String> = v["notes"].as_array().into_iter().flatten().map(import_note).filter(|(_, t)| !t.is_empty()).map(|(_, t)| t).collect();
            if let Some(e) = v["elapsed_s"].as_u64() { lines.insert(0, format!("It took {} s.", e.max(1))); }
            let mut b = vec![btn("Continue", "ob-import", &format!("ack:{}", v["at"]), true)];
            if v["secrets"] != true { b.push(btn("Import with keys", "ob-import", "run-secrets", false)); }
            Some(json!({"state": "done", "title": "Your 0.14 work is here", "body": what, "pct": 100, "lines": lines, "buttons": btns(b)}))
        }
        "failed" => {
            if later { return None }
            let from = s(&v, "from");
            Some(json!({"state": "failed", "title": "The import stopped", "body": format!("{}. Your 0.14 data{} is untouched. Retry picks up where it stopped: nothing comes twice.", s(&v, "why").trim_end_matches('.'), if from.is_empty() { String::new() } else { format!(" in {from}") }),
                "pct": Value::Null, "lines": [], "buttons": btns(vec![btn("Retry", "ob-import", "retry", true), btn("Not now", "ob-import", "later", false)])}))
        }
        _ => None,
    }
}
/// How a tool outside Backplane gets onto this machine, for its row: a note when an install runs or failed, its buttons, and whether it warns.
/// `tools_install::plan` decides.
fn install_btns(f: &Facts, tool: &str, guide: &str) -> (String, Vec<Value>, bool) {
    use crate::settings::tools_install::{plan, Plan};
    let st = &f.installs[tool];
    let p = plan(tool, &f.os, &f.arch, f.checks["winget"] == true, f.checks["node"] == true);
    let page = |p: &Option<Plan>| match p { Some(Plan::Link(u)) => Some(link("Download", u)), _ => None };
    let fallback = || if guide.is_empty() { vec![] } else { vec![link("Install guide", guide)] };
    match (s(st, "state"), &p) {
        ("running", _) => (format!("Installing. {}", if s(st, "note").is_empty() { "Starting." } else { s(st, "note") }), vec![], false),
        ("failed", _) => { let mut b = vec![btn("Try again", "ob-install", tool, true)]; b.extend(page(&p)); (format!("It did not install: {}.", s(st, "note").trim_end_matches('.')), b, true) }
        // an agent's installer says plainly what the press downloads and runs (the vendor's own script, or a pinned release)
        (_, Some(Plan::Sh(..) | Plan::Ps(_) | Plan::PsScript(..))) if AGENTS.iter().any(|a| a.id == tool) => ("Not installed.".to_string(), vec![btn("Install", "ob-install", tool, true)], false),
        (_, Some(Plan::Winget(_) | Plan::Sh(..) | Plan::Ps(_) | Plan::PsScript(..) | Plan::Direct(_) | Plan::Run(..))) => (String::new(), vec![btn("Install", "ob-install", tool, true)], false),
        (_, Some(Plan::Link(u))) => (String::new(), vec![link("Download", u)], false),
        (_, None) => (String::new(), fallback(), false),
    }
}

/// How an agent stands on this computer, from the checks. `Ready`: installed and its sign-in found (or the person said it is signed in).
/// `SignIn`: installed, and it said it is signed out. `Unsure`: installed, and nothing says whether it is signed in (it has no status
/// command and no sign-in store, or its store is empty while a key in the environment may sign it in). `Update`: installed, older than
/// Backplane supports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AgentState { Checking, Missing, Update, Ready, SignIn, Unsure }
impl AgentState { fn word(self) -> &'static str { match self { AgentState::Checking => "checking", AgentState::Missing => "missing", AgentState::Update => "update", AgentState::Ready => "ready", AgentState::SignIn => "signin", AgentState::Unsure => "unsure" } } }
/// The agents the person said are signed in, where the agent itself cannot say (a comma list of ids).
pub const VOUCHED: &str = "onboard.vouched";
pub fn agent_state(f: &Facts, a: &Agent) -> AgentState {
    if !f.checked { return AgentState::Checking }
    if !f.found(a.id) { return AgentState::Missing }
    if f.agent(a.id)["support"]["state"] == "old" { return AgentState::Update }
    if accounts_of(f, a.id).iter().any(|x| x.ready) { return AgentState::Ready }
    match (a.id, s(f.agent(a.id), "signed")) {
        ("claude" | "codex", _) | (_, "no") => AgentState::SignIn,
        _ => AgentState::Unsure,
    }
}
/// The hub's provider id of an agent setup lists (`agent.provider`, the models and the accounts go by it).
fn provider_of(agent: &str) -> &str { match agent { "agy" => "antigravity", "dsh" => "deepseek", a => a } }

/// One login of an agent: the CLI's own (`id` empty), or an account added in Backplane. `twin`: the added account that is the same login.
#[derive(Clone, Debug, PartialEq)]
pub struct Login { pub agent: &'static str, pub id: String, pub epoch: u64, pub label: String, pub detail: String, pub ready: bool, twin: String }
/// The logins of an agent, its CLI's own first. Claude's and Codex's added accounts come live from `accounts.inventory`, so one that
/// just connected counts at once; the others have the one login their CLI keeps.
pub fn accounts_of(f: &Facts, id: &str) -> Vec<Login> {
    let Some(agent) = AGENTS.iter().find(|a| a.id == id).map(|a| a.id) else { return vec![] };
    let login = |id: &str, epoch: u64, label: String, detail: &str, ready: bool| Login { agent, id: id.into(), epoch, label, detail: detail.into(), ready, twin: String::new() };
    let signed = s(f.agent(id), "signed");
    let who = s(f.agent(id), "who");
    let name = |fallback: &str| if who.is_empty() { fallback.to_string() } else { who.to_string() };
    if !matches!(id, "claude" | "codex") {
        let vouched = signed != "no" && list(set(f.st, VOUCHED)).contains(&id);
        return if signed == "yes" { vec![login("", 0, name("Signed in"), "CLI login", true)] } else if vouched { vec![login("", 0, "Signed in".into(), "You confirmed this", true)] } else { vec![] }
    }
    let inv: Value = serde_json::from_str(set(f.st, "accounts.inventory")).unwrap_or(Value::Null);
    let own = &inv["defaultLogin"][id];
    let mut v = vec![];
    if signed == "yes" || (signed != "no" && own["state"] == "known") {
        v.push(login("", 0, if s(own, "email").is_empty() { name("CLI login") } else { s(own, "email").to_string() }, "CLI login", true));
        if v[0].label == v[0].detail { v[0].detail.clear(); }
    }
    let Some(profiles) = inv["profiles"].as_array() else {
        // the accounts are not published yet: the checks' names, with nothing to choose between
        if v.is_empty() { v.extend(f.accounts(id).into_iter().map(|l| login("", 0, l, "", true))); }
        return v
    };
    for p in profiles.iter().filter(|p| p["provider"] == id) {
        if p["sameAsDefault"] == true && !v.is_empty() && v[0].id.is_empty() { v[0].twin = s(p, "id").into(); continue }
        let (email, plan) = (s(&p["identity"], "email"), s(&p["identity"], "plan"));
        let state = s(p, "state");
        let detail = match state {
            "connected" => [email, plan].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · "),
            "connecting" => "Finishing sign-in".into(), "expired" => "Sign-in expired".into(), "unchecked" => "Checking".into(), _ => "Not signed in".into(),
        };
        v.push(login(s(p, "id"), p["epoch"].as_u64().unwrap_or(0), s(p, "label").to_string(), &detail, state == "connected"));
    }
    v
}
/// The logins that can be the default: the ready ones of the agents that are ready.
fn choices(f: &Facts) -> Vec<Login> {
    f.allowed_agents.iter().copied().filter(|a| agent_state(f, a) == AgentState::Ready).flat_map(|a| accounts_of(f, a.id)).filter(|l| l.ready).collect()
}
/// The login new threads use: the chosen agent (`agent.provider`) and its chosen account when they are ready, else the first that is.
/// Leaving step 1 records it (`make_default`), so the star shown is the one in force.
pub fn default_login(f: &Facts) -> Option<Login> {
    let all = choices(f);
    let chosen = set(f.st, "agent.provider");
    let agent = all.iter().find(|l| provider_of(l.agent) == chosen).or(all.first())?.agent;
    let bound: Value = serde_json::from_str(set(f.st, &format!("account.default.{}", provider_of(agent)))).unwrap_or(Value::Null);
    let of: Vec<&Login> = all.iter().filter(|l| l.agent == agent).collect();
    let id = s(&bound, "id");
    of.iter().find(|l| l.id == id || (!id.is_empty() && l.twin == id)).or(of.first()).map(|l| (*l).clone())
}
fn star_value(l: &Login) -> String { format!("{}|{}|{}", provider_of(l.agent), l.id, l.epoch) }
/// The login a star press names, when it can be the default now.
fn starred(f: &Facts, value: &str) -> Option<Login> { choices(f).into_iter().find(|l| star_value(l) == value) }
/// Makes a login the default for new threads: its agent, and for Claude and Codex its account.
fn make_default(l: &Login, ask: &mut Ask) {
    let provider = provider_of(l.agent);
    if matches!(l.agent, "claude" | "codex") { ask.send("accounts.default", json!({"provider": provider, "profile": l.id, "epoch": l.epoch, "agentDefault": true})) }
    else { ask.put("agent.provider", provider) }
}
/// Whether the settings already name this login.
fn is_recorded(f: &Facts, l: &Login) -> bool {
    if set(f.st, "agent.provider") != provider_of(l.agent) { return false }
    if !matches!(l.agent, "claude" | "codex") { return true }
    let b: Value = serde_json::from_str(set(f.st, &format!("account.default.{}", l.agent))).unwrap_or(Value::Null);
    let id = s(&b, "id"); (id == l.id && b["epoch"].as_u64().unwrap_or(0) == l.epoch) || (!id.is_empty() && id == l.twin)
}

/// One agent as a card: whether it is installed, runs and is set up, its models, its logins with their stars, and the press it needs.
fn agent_card(f: &Facts, a: &Agent, default: Option<&Login>) -> Value {
    let (st, c) = (agent_state(f, a), f.agent(a.id));
    let ver = s(c, "version");
    let update = format!("update:{}", a.id);
    let (tool, running) = match st { AgentState::Update => (update.as_str(), "Updating"), _ => (a.id, "Installing") };
    let inst = &f.installs[tool];
    let cmd = a.sign_in.split(',').next().unwrap_or(a.sign_in);
    let (mut status, mut buttons) = match st {
        AgentState::Checking => ("Checking".to_string(), vec![]),
        AgentState::Missing => { let (note, b, _) = install_btns(f, a.id, a.guide); (if note.is_empty() || note == "Not installed." { "Not installed".into() } else { note }, b) }
        AgentState::Update => (format!("Update needed: version {} is older than {}", s(&c["support"], "version"), s(&c["support"], "min")), vec![btn("Update", "ob-install", &update, true)]),
        AgentState::Ready => ("Ready".into(), vec![]),
        AgentState::SignIn if matches!(a.id, "claude" | "codex") => ("Needs sign-in".into(), vec![btn("Sign in", "ob-connect", a.id, true)]),
        AgentState::SignIn => (format!("Needs sign-in. Run {cmd} in a terminal."), vec![copy(cmd), btn("Check again", "ob-check", "", false)]),
        AgentState::Unsure => (format!("Sign-in not confirmed. Run {cmd} in a terminal if needed."), vec![btn("I'm signed in", "ob-vouch", a.id, true), copy(cmd)]),
    };
    if st == AgentState::Update {
        match s(inst, "state") {
            "running" => { status = format!("{running}. {}", if s(inst, "note").is_empty() { "Starting." } else { s(inst, "note") }); buttons = vec![]; }
            "failed" => { status = format!("The update did not finish: {}.", s(inst, "note").trim_end_matches('.')); buttons = vec![btn("Try again", "ob-install", &update, true)]; }
            _ => {}
        }
    }
    let accounts: Vec<Value> = accounts_of(f, a.id).iter().map(|l| {
        let on = default == Some(l);
        let can = l.ready && st == AgentState::Ready;
        json!({"id": l.id, "label": l.label, "detail": l.detail, "ready": l.ready, "default": on,
            "star": if can { btn(if on { "Default" } else { "Make this default" }, "ob-star", &star_value(l), on) } else { Value::Null }})
    }).collect();
    let installed = !matches!(st, AgentState::Missing | AgentState::Checking);
    json!({"id": a.id, "name": a.name, "logo": provider_of(a.id), "installed": installed,
        "working": installed && (c["runs"] == true || !ver.is_empty()) && st != AgentState::Update, "setup": st == AgentState::Ready,
        "state": st.word(), "status": status, "version": ver, "busy": inst["state"] == "running",
        "models": models_of(f, a.id), "accounts": accounts, "buttons": buttons})
}
/// The models the agent offers, as the picker names them; its own "default" entry is not a model.
fn models_of(f: &Facts, agent: &str) -> Vec<Value> {
    let live: Value = serde_json::from_str(s(f.info, "models.all")).unwrap_or(Value::Null);
    live[provider_of(agent)].as_array().into_iter().flatten().filter(|m| !matches!(s(m, "value"), "" | "default"))
        .map(|m| { let l = s(m, "label"); json!({"id": m["value"], "name": l.split(" \u{b7} ").next().filter(|x| !x.is_empty()).unwrap_or(s(m, "value"))}) }).collect()
}

/// Whether at least one agent is set up: installed, new enough and signed in. Nothing past step 1 opens before.
pub(super) fn has_ready_agent(f: &Facts) -> bool { f.allowed_agents.iter().any(|a| agent_state(f, a) == AgentState::Ready) }
/// Whether the steps after setup are open, and what to say while they are not.
fn gate(f: &Facts, oc: &super::onboard_cloud::OrgConfigured) -> (bool, String) {
    if !oc.policy_error.is_empty() { return (false, oc.policy_error.clone()) }
    if f.allowed_agents.is_empty() { return (false, "Your organization does not allow any of the agents available in Backplane.".into()) }
    if has_ready_agent(f) { return (true, String::new()) }
    (false, if !f.checked { "Looking for agents on this computer." } else if found_agents(f).is_empty() { "Set up at least one agent to continue." } else { "Sign in to at least one agent to continue." }.into())
}

/// The agents found on this computer, in the order the step lists them: the ready ones first, then the ones to sign in or update, then
/// the ones whose sign-in nothing tells; within each as `AGENTS` has them.
pub fn found_agents(f: &Facts) -> Vec<&'static Agent> {
    let rank = |a: &Agent| match agent_state(f, a) { AgentState::Ready => Some(0), AgentState::SignIn | AgentState::Update => Some(1), AgentState::Unsure => Some(2), AgentState::Missing | AgentState::Checking => None };
    let mut v: Vec<(u8, &'static Agent)> = f.allowed_agents.iter().copied().filter_map(|a| rank(a).map(|r| (r, a))).collect();
    v.sort_by_key(|(r, _)| *r);
    v.into_iter().map(|(_, a)| a).collect()
}

pub const APK_RELEASES: &str = "https://github.com/BackplaneWorks/Backplane/releases/latest";
pub const IOS_GUIDE: &str = "https://github.com/BackplaneWorks/Backplane/blob/main/docs/install.md#phones";
pub const KICAD_STOCK: &str = "https://www.kicad.org/download/";

/// How a running install of Backplane KiCad (`v`: " <version>") is going, from info `kicad.install`: the words, and the share done for a bar
/// while it downloads with its size known. Setup's KiCad row and Settings, CAD say the same.
pub fn install_progress(prog: &Value, v: &str, note: &str) -> (String, Option<f64>) {
    let (done, total) = (prog["done"].as_u64().unwrap_or(0), prog["total"].as_u64().unwrap_or(0));
    let b = crate::files::kicad::install::Bytes { done, total, rate: prog["rate"].as_u64().unwrap_or(0), eta: prog["eta"].as_u64().unwrap_or(0) };
    if prog["phase"] == "download" {
        return (format!("Downloading Backplane KiCad{v}: {}", if done == 0 && total == 0 { "starting".into() } else { b.words() }), (total > 0).then(|| (b.share() * 1000.).round() / 1000.))
    }
    let what = match note { "" => "Starting the download.".to_string(), n if n.starts_with("Checking") => "Checking the download.".into(), "Unpacking" => "Unpacking. This takes about a minute.".into(), n => format!("{}.", n.trim_end_matches('.')) };
    (format!("Installing Backplane KiCad{v}. {what}"), None)
}
/// Whether KiCad's install runs now (setup keeps its Skip and Locate quiet meanwhile).
fn kicad_installing(info: &Value) -> bool {
    serde_json::from_str::<Value>(s(info, "kicad.install")).map_or(false, |v| v["state"] == "running")
}
fn freecad_row(f: &Facts) -> (Value, bool) {
    let t = &f.checks["freecad"];
    if f.runs("freecad") { return (row("FreeCAD", &format!("FreeCAD {} · installed", s(t, "version")), vec![]), true) }
    // the quick checks are in and FreeCAD is still answering (it can take seconds): said as checking, not as missing
    if !f.checked || t["checking"] == true { return (row("FreeCAD", "Checking this machine.", vec![]), false) }
    let (note, b, bad) = install_btns(f, "freecad", "");
    let what = if !s(t, "path").is_empty() { format!("Found at {}, but it does not run: {}.", s(t, "path"), s(t, "why")) } else { "Not found. Agents use it to model enclosures and brackets.".to_string() };
    let mut r = row("FreeCAD", &if note.is_empty() { what } else { note }, b);
    if f.installs["freecad"]["state"] == "running" { if let Some(p) = f.installs["freecad"]["progress"].as_f64() { r["progress"] = json!(p); } }
    (if bad || !s(t, "path").is_empty() { warn(r) } else { r }, false)
}
/// SolidCraft, the CAD pane's program, beside the other design tools: found (what and where), installing (the words and a bar), or
/// one press to install the release Backplane is tested with (info `solidcraft.runtime` and `solidcraft.install`, solidcraft/runtime.rs).
/// It never holds setup up: boards need none of it, and the pane offers the same install when a model is first opened.
pub fn solidcraft_row(info: &Value) -> Value {
    let read = |k: &str| serde_json::from_str::<Value>(s(info, k)).unwrap_or(Value::Null);
    let (rt, inst) = (read("solidcraft.runtime"), read("solidcraft.install"));
    let offer = &rt["offer"];
    let v = |x: &str| if x.is_empty() { String::new() } else { format!(" {x}") };
    let mb = |b: u64| (b + (1 << 19)) >> 20;
    if inst["state"] == "running" {
        let (done, total) = (inst["done"].as_u64().unwrap_or(0), inst["total"].as_u64().unwrap_or(0));
        let step = match s(&inst, "note") { "" | "Downloading" if total > 0 => format!("Downloading: {} of {} MB.", mb(done.min(total)), mb(total)), "" => "Starting.".to_string(), n => format!("{n}.") };
        let mut r = row("SolidCraft", &format!("Installing SolidCraft{}. {step}", v(s(&inst, "version"))), vec![]);
        if total > 0 { r["progress"] = json!((done as f64 / total as f64).min(1.)); }
        return r
    }
    if rt.is_null() { return row("SolidCraft", "Looking for it.", vec![]) }
    let (gui, cli) = (s(&rt, "gui"), s(&rt, "cli"));
    if !gui.is_empty() { return row("SolidCraft", &format!("SolidCraft{} · installed", v(s(&rt, "version"))), vec![]) }
    let can = offer["available"] == true && (offer["window"] == true || cli.is_empty());
    let install = |label: &str| if can { vec![btn(label, "ob-solidcraft-install", "", true)] } else { vec![] };
    if inst["state"] == "failed" { return warn(row("SolidCraft", &format!("It did not install: {}.", s(&inst, "note").trim_end_matches('.')), install("Try again"))) }
    if !cli.is_empty() {
        // the command-line program alone: agents model and render; the pane needs the window program, where a download has one
        return row("SolidCraft", &format!("SolidCraft's command line{} at {cli}. Agents model with it.{}", v(s(&rt, "version")), if can { " Its window program, for the 3D pane, is not installed." } else { "" }), install("Install SolidCraft"))
    }
    let problem = s(&rt["flatpak"], "problem");
    if !problem.is_empty() { return warn(row("SolidCraft", &format!("{problem}."), install("Install SolidCraft"))) }
    if can { return row("SolidCraft", &format!("Not installed · {} MB", mb(offer["size"].as_u64().unwrap_or(0))), install("Install SolidCraft")) }
    row("SolidCraft", "Not found. No SolidCraft download is published for this computer.", vec![])
}
/// A Locate row: the full path of a tool found nowhere Backplane looks.
fn locate(st: &State, session: &Value, field: &str, label: &str, hint: &str, setting: &str, action: &str) -> Value {
    let path = if session["drafts"][format!("@f.{field}")].is_string() { draft(session, &format!("@f.{field}")).to_string() } else { set(st, setting).to_string() };
    let mut r = row(label, &format!("If it is installed somewhere else, give the full path to {hint}."), vec![btn("Use this path", action, "", false)]);
    r["fields"] = json!([{"name": field, "hint": format!("Path to {hint}"), "secret": false, "value": path}]);
    r
}
/// Inline KiCad path picker opened by "Use a KiCad I already have" (visible directly under Tools, never hidden inside More options).
/// Shows clear inline feedback if the chosen path could not run or if it is stock KiCad (explaining what works vs Backplane's patched runtime).
fn kicad_locate_row(f: &Facts, session: &Value) -> Value {
    if draft(session, "@ob.kicadlocate") != "1" { return Value::Null }
    let (example, cli_hint) = match f.os.as_str() {
        "windows" => (r"C:\Program Files\KiCad\10.0", "kicad-cli.exe"),
        "darwin" => ("/Applications/KiCad/KiCad.app", "kicad-cli"),
        _ => ("/usr/bin/kicad-cli", "kicad-cli"),
    };
    let saved = crate::files::kicad::ipc::clean_path_input(set(f.st, "kicad.path"));
    let path = if session["drafts"]["@f.obkicad"].is_string() { draft(session, "@f.obkicad").to_string() } else { saved.clone() };
    let (status, ver, cli) = (s(f.info, "kicad.status"), s(f.info, "kicad.version"), s(f.info, "kicad.cli"));
    let v = if ver.is_empty() { String::new() } else { format!(" {ver}") };
    let explicit_failed = !saved.is_empty() && f.checks["kicad"].is_object() && f.checks["kicad"]["runs"] == false
        && !s(&f.checks["kicad"], "path").is_empty();
    let fallback_used = !saved.is_empty() && !cli.is_empty() && !super::settings::path_matches_prefix(cli, &saved);
    let saved_missing = !saved.is_empty() && (explicit_failed || fallback_used || status == "broken" || (cli.is_empty() && status != "checking" && !f.runs("kicad")));
    let (note, is_warn, ready) = if saved_missing {
        let why = s(&f.checks["kicad"], "why");
        let fallback = if fallback_used { format!(" Using {cli} instead.") } else { String::new() };
        let msg = if !why.is_empty() {
            format!("Could not run KiCad at {saved}: {why}.{fallback} Enter your KiCad installation folder (for example {example}) or the path to {cli_hint}.")
        } else {
            format!("KiCad was not found at {saved}.{fallback} Enter your KiCad installation folder (for example {example}) or the path to {cli_hint}.")
        };
        (msg, true, false)
    } else if status == "stock" && !cli.is_empty() {
        (format!("Using stock KiCad{v} at {cli}. Viewing, checks, and export work. Live agent editing and the built-in editor are optional and need Backplane's patched KiCad (10.99.0-bp.*)."), false, true)
    } else if status == "old" && !cli.is_empty() {
        (format!("Backplane KiCad{v} at {cli} is older than 10.99.0-bp.4 and lacks current IPC editing support. Viewing and export work, or you can update Backplane KiCad."), true, false)
    } else if status == "ok" && !cli.is_empty() {
        (format!("Using Backplane KiCad{v} at {cli}. Live editing, checks, and export are ready."), false, true)
    } else {
        (format!("Enter your KiCad installation folder (for example {example}) or the path to {cli_hint}."), false, false)
    };
    let mut r = row(
        "Use a KiCad I already have",
        &note,
        vec![
            btn("Use this path", "ob-kicad", "", true),
            btn(if ready { "Done" } else { "Close" }, "ob-kicad-locate-close", "", false),
        ],
    );
    r["fields"] = json!([{"name": "obkicad", "hint": format!("KiCad folder or {cli_hint}"), "secret": false, "value": path}]);
    if is_warn { warn(r) } else { r }
}
/// Step 1: the hardware tools found here, and the agents with their models and logins. More accounts are added in Settings, Accounts.
fn setup_step(f: &Facts, session: &Value, c: &Client, oc: &super::onboard_cloud::OrgConfigured) -> Step {
    let bot_only = oc.seat_tier == "bot_only";
    let default = default_login(f);
    let found = found_agents(f);
    let agents: Vec<Value> = found.iter().copied()
        .chain(f.allowed_agents.iter().copied().filter(|a| !found.iter().any(|x| x.id == a.id)))
        .map(|a| agent_card(f, a, default.as_ref())).collect();
    let panel = match draft(session, "@ob.panel") {
        p @ ("claude" | "codex") if f.allowed_agents.iter().any(|a| a.id == p) => p,
        _ => "",
    };
    let form = super::onboard_cloud::form(f, session);
    let body = oc.summary.clone();
    // the open form is the page: its words are the page's
    let (title, body) = if form.is_object() { (s(&form, "title").to_string(), s(&form, "body").to_string()) } else { ("Backplane uses your agents to design hardware".to_string(), body) };
    let own = json!({
        "tools": if bot_only { json!([]) } else { hardware::groups(f, session) },
        "kicad_locate": if bot_only { Value::Null } else { kicad_locate_row(f, session) },
        "agents": agents,
        "enterprise_form": form, "panel": panel, "extras": setup_extras(f, session, c, oc),
    });
    Step { id: "setup", rail_title: "Tools and agents", title, body, own, done: gate(f, oc).0 }
}

/// Pair a phone: optional, one row (two once the code shows). The phone itself has no setup.
fn phone_rows(session: &Value) -> Vec<Value> {
    let inv: Value = serde_json::from_str(draft(session, "@invite")).unwrap_or(Value::Null);
    let apps = || vec![link("Android app", APK_RELEASES), link("iPhone app", IOS_GUIDE)];
    if let Some(l) = inv["link"].as_str() {
        let mut r = row("Pair a phone", "Scan this with the Backplane app, or type the short code and this address. It works once, for ten minutes. Treat it as a password.", [vec![copy(l), btn("Make another", "device-invite", "", false)], apps()].concat());
        // the app's own link (backplane://pair?url=...): a phone's camera opens the app, never the hub's page in a browser
        r["qr"] = json!(crate::net::qr::text(&crate::net::qr::link(l)).lines().map(str::to_string).collect::<Vec<_>>());
        r["qrnote"] = json!(format!("Short code {}, for ten minutes", s(&inv, "code")));
        let mut v = vec![r];
        if inv["localOnly"] == true { v.push(warn(row("Only this computer", super::settings::LOCAL_DEVICE, vec![]))); }
        v
    } else if let Some(e) = inv["error"].as_str() { vec![warn(row("Pair a phone", &format!("Backplane could not make a code: {e}."), vec![btn("Try again", "device-invite", "", false)]))] }
    else { vec![row("Pair a phone", "Optional. Scan a code from the phone app.", [vec![btn("Show the code", "device-invite", "", false)], apps()].concat())] }
}

/// What Git is for, said where it is missing.
pub const GIT_WHY: &str = "Backplane keeps every project in git and snapshots it before each agent turn, so any change an agent makes can be undone. Without git, agents do not start in a project.";
/// The Git row: its version, or Install (winget or Git for Windows' own installer on Windows, Homebrew or Apple's
/// Command Line Tools on macOS, the distribution's package on Linux) with the command to copy beside it. Done when a git new enough runs.
fn git_tool_row(f: &Facts) -> (Value, bool) {
    if !f.checked { return (row("Git", looking(f), vec![]), false) }
    let v = s(&f.checks, "gitVersion");
    if f.checks["git"] == true { return (row("Git", &if v.is_empty() { "Installed.".to_string() } else { format!("Git {v}.") }, vec![]), true) }
    let git_err = s(&f.checks, "gitError");
    if !git_err.is_empty() && f.checks["gitOld"] != true {
        let what = format!("Git is installed, but did not respond: {git_err}. Press Check again.");
        return (warn(row("Git", &what, vec![btn("Check again", "ob-check", "", false)])), false);
    }
    let (note, mut b, _) = install_btns(f, "git", "https://git-scm.com/downloads");
    let fix = s(&f.checks, "gitFix"); let fix = if fix.is_empty() { git_fix(&f.os, |_| false) } else { fix.to_string() };
    if f.os != "windows" { b.push(copy(&fix)) }
    let what = if f.checks["gitOld"] == true { format!("Git {v} is too old: Backplane needs {}.{} or newer. {GIT_WHY}", crate::settings::onboard::GIT_MIN.0, crate::settings::onboard::GIT_MIN.1) } else { format!("Not installed. {GIT_WHY}") };
    let mut r = warn(row("Git", &if note.is_empty() { what } else { note }, b));
    if f.installs["git"]["state"] == "running" { if let Some(p) = f.installs["git"]["progress"].as_f64() { r["progress"] = json!(p); } }
    (r, false)
}
/// Git missing (the checks say so): the first of the tools (onboarding_tools.rs), as no agent starts in a project without it.
fn git_row(f: &Facts) -> Option<Value> {
    if !f.checked || f.checks["git"] == true || f.checks["git"].is_null() { return None }
    Some(git_tool_row(f).0)
}
/// The one command that installs Git here, by system and the package manager it has (`has`: whether a program is on this computer).
pub fn git_fix(os: &str, has: impl Fn(&str) -> bool) -> String {
    match os {
        "macos" | "darwin" => if has("brew") { "brew install git".into() } else { "xcode-select --install".into() },
        "windows" => if has("winget") { "winget install --id Git.Git -e".into() } else { "the installer from https://git-scm.com/download/win".into() },
        _ => [("apt-get", "sudo apt install git"), ("dnf", "sudo dnf install git"), ("pacman", "sudo pacman -S git"), ("zypper", "sudo zypper install git"), ("apk", "sudo apk add git")]
            .iter().find(|(p, _)| has(p)).map_or("your system's package manager (the package is git)".into(), |(_, c)| c.to_string()),
    }
}
/// A first project to start from: a whole product, its electronics, simulation and mechanics in one prompt. A press puts `prompt` in the
/// box, where it can be edited; `name` becomes the project's while nobody typed one.
pub struct Example { pub id: &'static str, pub title: &'static str, pub name: &'static str, pub electronics: &'static str, pub simulation: &'static str, pub mechanics: &'static str, pub prompt: &'static str }
pub const EXAMPLES: &[Example] = &[
    Example { id: "air", title: "Air quality sensor", name: "air-quality-sensor",
        electronics: "ESP32-C6, CO2 sensor, USB-C charging", simulation: "SPICE on the supply, battery life", mechanics: "Vented snap-fit case",
        prompt: "Design a battery-powered indoor air quality sensor, from schematic to enclosure.

Electronics: an ESP32-C6 module, a Sensirion SCD41 for CO2, temperature and humidity, a Li-ion cell charged over USB-C, and a 3.3 V buck-boost supply. Draw the schematic and route a 4-layer board with the antenna keep-out clear.

Simulation: run SPICE on the supply for start-up, ripple and a Wi-Fi transmit load step. Estimate battery life from the duty cycle.

Mechanical: model a snap-fit case around the finished board, with vents at the sensor, a USB-C opening, a light pipe and a wall mount.

Finish with clean ERC and DRC, a fit check of the board and cell in the case, and a short report of the results." },
    Example { id: "motor", title: "Brushless motor driver", name: "motor-driver",
        electronics: "STM32G4, gate driver, six MOSFETs", simulation: "SPICE switching, MOSFET temperatures", mechanics: "Finned aluminum case",
        prompt: "Design a 24 V, 15 A driver for a three-phase brushless motor, from schematic to enclosure.

Electronics: an STM32G4 microcontroller, a three-phase gate driver, six 60 V MOSFETs, current sensing on each phase, CAN, and protection against reverse polarity and overcurrent. Draw the schematic and route a 4-layer board with short power loops.

Simulation: run SPICE on one half-bridge for switching loss, ringing and dead time. Use the losses in a thermal model to find the MOSFET temperatures at full load.

Mechanical: model a CNC-machined aluminum case that cools the MOSFETs through a thermal pad, with fins, openings for the connectors and M4 mounting holes.

Finish with clean ERC and DRC, a fit check of the board in the case, and a short report of the results." },
    Example { id: "tracker", title: "LoRa GPS tracker", name: "lora-tracker",
        electronics: "LoRa radio, GPS, solar charging", simulation: "EM on the antenna, matching network", mechanics: "Sealed outdoor case",
        prompt: "Design a solar-powered LoRa GPS tracker for outdoor use, from schematic to enclosure.

Electronics: a low-power microcontroller with an SX1262 radio for 868 and 915 MHz, a GPS receiver, an accelerometer to wake it, and a Li-ion cell charged from a small solar panel. Draw the schematic and route a 4-layer board with 50 ohm antenna feeds.

Simulation: run an EM simulation of the printed LoRa antenna on its board and inside the case, and tune the matching network to it. Work out the energy budget for one position every ten minutes.

Mechanical: model a two-part weatherproof case with a gasket groove, a window for the solar panel, bosses for the board and a strap mount.

Finish with clean ERC and DRC, a fit check of the board, cell and panel in the case, and a short report of the results." },
];

/// What the project step's boxes say: the name and the folder. The folder follows the name until the person types a folder; a folder typed
/// with no name typed gives the project its own name.
fn project_fields(session: &Value, user_home: &str) -> (String, String) {
    let typed = |k: &str| session["drafts"][k].as_str().map(str::to_string);
    let name = typed("@f.obname").or_else(|| own_name(draft(session, "@f.obproject"))).unwrap_or_else(|| "first-board".into());
    let folder = typed("@f.obproject").unwrap_or_else(|| {
        let base = first_board_shown(user_home); let slug = slug(&name);
        match base.strip_suffix("first-board") { Some(b) if !slug.is_empty() => format!("{b}{slug}"), _ => base }
    });
    (name, folder)
}
/// The last part of a folder's path ("" and a path with none, as `~` or a drive: none).
fn own_name(path: &str) -> Option<String> {
    path.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().filter(|n| !matches!(*n, "" | "~" | "." | "..") && !n.ends_with(':')).map(str::to_string)
}
/// A project's name as a folder name: what every system takes, spaces as dashes.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() { if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { out.push(c) } else if !out.ends_with('-') { out.push('-') } }
    out.trim_matches(|c| c == '-' || c == '.').to_string()
}
/// Whether the person asked for a new project here, on a home that has one already. Not when it is the one these boxes made (`@ob.made`):
/// Back and Continue again must not send its prompt a second time.
fn wants_new(f: &Facts, session: &Value, user_home: &str) -> bool {
    let asked = ["@f.obname", "@f.obproject", "@f.obprompt"].iter().any(|k| !draft(session, k).trim().is_empty());
    let (_, folder) = project_fields(session, user_home);
    let full = |p: &str| { let p = match p.strip_prefix('~') { Some(r) => format!("{user_home}{r}"), None => p.to_string() }; root_shown(p.trim_end_matches(['/', '\\'])) };
    let want = full(folder.trim());
    let same = |a: &str, b: &str| if crate::plat::dirs::win_abs(a) || crate::plat::dirs::win_abs(b) { a.eq_ignore_ascii_case(b) } else { a == b };
    asked && !(draft(session, "@ob.made") == made_mark(session, user_home) && f.projects().iter().any(|p| same(&full(&p.root), &want)))
}
/// What the boxes hold, as one text to compare.
fn made_mark(session: &Value, user_home: &str) -> String { let (n, d) = project_fields(session, user_home); format!("{n}\u{1f}{d}\u{1f}{}", draft(session, "@f.obprompt")) }

/// Step 2: what to build (optional), a name and a folder. Next makes the project, whose first thread starts with the prompt.
fn project_step(f: &Facts, session: &Value, user_home: &str) -> Step {
    let (name, folder) = project_fields(session, user_home);
    let ps = f.projects();
    let newest = ps.iter().max_by_key(|p| p.created);
    let prompt = draft(session, "@f.obprompt");
    let examples: Vec<Value> = EXAMPLES.iter().map(|x| json!({"id": x.id, "title": x.title, "on": x.prompt == prompt.trim(), "action": "ob-example", "value": x.id,
        "parts": [{"kind": "electronics", "text": x.electronics}, {"kind": "simulation", "text": x.simulation}, {"kind": "mechanics", "text": x.mechanics}]})).collect();
    let own = json!({"project": {
        "fields": [{"name": "obname", "label": "Name", "hint": "Project name", "value": name, "secret": false}, {"name": "obproject", "label": "Folder", "hint": "Where the files go", "value": folder, "secret": false}],
        "prompt": {"name": "obprompt", "label": "What do you want to build?", "hint": "Describe the electronics, the simulation and the mechanical parts.", "note": "Optional. Leave it blank for an empty project.", "value": prompt, "secret": false, "lines": 6},
        "examples": examples, "error": draft(session, "@ob.project.err"),
        "existing": newest.map_or(Value::Null, |p| json!({"title": p.title, "root": root_shown(&p.root)})),
    }});
    Step { id: "project", rail_title: "Create a project", title: "Create your first project".into(), body: "A project is a folder for your boards, parts and code. An existing folder works too.".into(), own, done: newest.is_some() }
}

/// What bots do, one card each.
pub fn bot_cards() -> Value {
    json!([
        {"id": "orders", "title": "Prepare orders", "body": "Collects quotes and gets boards and parts ready to buy. You approve every order."},
        {"id": "email", "title": "Watch your email", "body": "Reads the mail you forward to it and tells you what needs an answer."},
        {"id": "followup", "title": "Follow up on work", "body": "Checks on threads and tasks, and picks up what stalled."},
        {"id": "coordinate", "title": "Coordinate agents", "body": "Starts threads across your projects and remembers how you work."}
    ])
}
/// Step 3: what bots are, the first one's name and cat, and the way into the workspace, with or without a bot.
fn bots_step(f: &Facts, session: &Value, c: &Client, oc: &super::onboard_cloud::OrgConfigured) -> Step {
    let mut extras = vec![];
    if !oc.cloud_bot_home {
        let open = draft(session, "@ob.extra.uber") == "1";
        extras.push(row("Where your assistant lives", "It runs on this computer unless you choose an always-on machine.", vec![btn(if open { "Hide" } else { "Change" }, "ob-extra", "uber", false)]));
        if open { extras.extend(super::onboard_alwayson::rows(f, session, c)); }
    }
    extras.extend(phone_rows(session));
    let own = json!({
        "bots": bot_cards(),
        "name_field": {"name": "obubername", "label": "Name your first bot", "hint": super::onboard_uber::DEFAULT_NAME, "value": super::onboard_uber::typed(f, session), "error": draft(session, "@ob.uber.err"), "secret": false},
        "cat": super::onboard_uber::setup_cat(f, session),
        // one that is there can be opened; before that, the step's own button makes it
        "manage": if uber_of(f.st).is_some() { btn("Open my bot", "ob-uber-open", "", false) } else { Value::Null },
        "extras": extras,
    });
    Step { id: "bots", rail_title: "Meet your bots", title: "Bots handle the work around your design".into(), body: String::new(), own, done: uber_of(f.st).is_some() }
}

/// The uberbot of this home, if it has one.
fn uber_of(st: &State) -> Option<String> { let u = set(st, "uber.bot"); st.bots_nav.contains_key(u).then(|| u.to_string()) }

fn all(f: &Facts, session: &Value, c: &Client, user_home: &str) -> Vec<Step> {
    let oc = super::onboard_cloud::org_configured(f);
    let mut steps = vec![setup_step(f, session, c, &oc), project_step(f, session, user_home), bots_step(f, session, c, &oc)];
    // A Bot-Only seat still needs a working agent but has no project step.
    steps.retain(|s| !(s.id == "project" && oc.seat_tier == "bot_only") && !oc.skipped_steps.contains(&s.id));
    steps
}

fn mark(st: &State, x: &Step) -> Mark {
    if x.done { Mark::Done } else if list(set(st, "onboard.skipped")).contains(&x.id) { Mark::Skipped } else { Mark::Todo }
}

/// Whether setup is on screen for this view. Never on a phone (D9). It comes up by itself on a home with nothing in it, or one where it already began;
/// a home with projects that never saw it (one that came from before setup existed) is left alone and Settings offers it.
pub fn due(st: &State, session: &Value) -> bool {
    if draft(session, "@ob.closed") == "1" { return false }
    if draft(session, "@ob.open") == "1" { return true }
    if set(st, "onboard.done") == "1" || leaving(session) { return false }
    !set(st, "onboard.step").is_empty() || !st.projects.values().any(|p| !p.removed)
}

/// The press that ends setup closes it at once, while its saves are still under way (each waits for the disk). The draft is the id of the request that
/// saves `onboard.done`; the view's actor lets go of it when that one is answered (session/actor.rs): saved, setup is done; not saved, setup is back.
fn leaving(session: &Value) -> bool { !draft(session, "@ob.leaving").is_empty() }

/// The sidebar's Finish setup row, while setup waits: closed for now, begun, not finished.
pub fn resume(st: &State, session: &Value) -> Value {
    if due(st, session) || set(st, "onboard.done") == "1" || leaving(session) { return Value::Null }
    if draft(session, "@ob.closed") != "1" && set(st, "onboard.step").is_empty() { return Value::Null }
    json!({"label": "Finish setup", "action": "ob-open", "value": "resume"})
}

fn step_id<'a>(st: &'a State, session: &'a Value) -> &'a str { let d = draft(session, "@ob.step"); if d.is_empty() { set(st, "onboard.step") } else { d } }
/// The steps, their marks, and where the view is: the step it names (legacy ids mapped), or the first not done. Never past setup while its
/// gate is shut, and never past the project until there is one or it was skipped: a project that could not be made leaves the person on its step.
fn walk(f: &Facts, st: &State, session: &Value, c: &Client, user_home: &str) -> (Vec<Step>, Vec<(String, String, Mark)>, usize) {
    let steps = all(f, session, c, user_home);
    let marks: Vec<(String, String, Mark)> = steps.iter().map(|x| (x.id.to_string(), x.rail_title.to_string(), mark(st, x))).collect();
    let raw_id = step_id(st, session);
    let mapped = map_step_id(raw_id);
    let mut i = steps.iter().position(|x| !mapped.is_empty() && x.id == mapped)
        .unwrap_or_else(|| if raw_id.is_empty() { 0 } else { marks.iter().position(|m| m.2 != Mark::Done).unwrap_or(0) });
    if let Some(p) = steps.iter().position(|x| x.id == "project") { if i > p && marks[p].2 == Mark::Todo { i = p } }
    if steps[0].id == "setup" && !steps[0].done { i = 0 }
    (steps, marks, i)
}
/// Whether setup may be closed where it is: always once an agent is set up; before that only on a home that was already in use.
fn may_leave(f: &Facts, st: &State, open: bool) -> bool { open || set(st, "onboard.done") == "1" || !f.projects().is_empty() }

/// What a computer draws while setup is up, None when it is not (and always None on a phone).
pub fn view(st: &State, session: &Value, info: &Value, c: &Client, user_home: &str) -> Option<Value> {
    if c.phone || !due(st, session) { return None }
    Some(page(st, session, info, c, user_home))
}

/// Whether the page is the Enterprise form of someone signed in: read, then closed by Back, Continue or Esc.
fn signed_in_form(x: &Step) -> bool { x.own["enterprise_form"]["mode"] == "signed_in" }
/// The step on screen, with the rail and the step's own keys.
pub fn page(st: &State, session: &Value, info: &Value, c: &Client, user_home: &str) -> Value {
    let f = Facts::of(st, info);
    let oc = super::onboard_cloud::org_configured(&f);
    let (steps, marks, i) = walk(&f, st, session, c, user_home);
    let x = &steps[i];
    let (open, why) = gate(&f, &oc);
    // Continue on the signed-in form shows the step behind it, which has the gate
    let (open, why) = if signed_in_form(x) { (true, String::new()) } else { (open, why) };
    let next = match x.id {
        "project" if x.done && !wants_new(&f, session, user_home) => "Continue",
        "project" => "Create project",
        "bots" if !x.done => "Create bot",
        "bots" if f.projects().is_empty() => "Open Backplane",
        "bots" => "Open my project",
        _ => "Continue",
    };
    // a step is ticked once the person has passed it; a skipped one keeps its own mark
    let rail: Vec<Value> = steps.iter().zip(marks.iter()).enumerate().map(|(n, (x, m))| json!({"id": x.id, "title": x.rail_title, "state": if n >= i { "todo" } else if m.2 == Mark::Skipped { "skipped" } else { "done" }})).collect();
    let done_n = marks.iter().filter(|m| m.2 == Mark::Done).count();
    let (skip, skip_action) = match x.id {
        "project" if !x.done => ("Skip for now", "ob-skip-project"),
        "bots" if !x.done => ("Skip for now", "ob-skip-bot"),
        "setup" if !signed_in_form(x) && may_leave(&f, st, open) => ("Finish later", "ob-skip"),
        _ => ("", "ob-skip"),
    };
    let mut p = json!({
        "id": x.id, "step": i, "count": steps.len(), "counter": format!("{} of {}", i + 1, steps.len()),
        "title": x.title, "body": x.body, "refresh_action": if x.id == "setup" { "ob-check" } else { "" },
        "next": next, "back": "Back", "skip": skip, "skip_action": skip_action, "first": i == 0 && !signed_in_form(x),
        "gate": {"ok": x.id != "setup" || open, "text": if x.id == "setup" { why.as_str() } else { "" }},
        "open_url": super::onboard_cloud::open_url(info), "enterprise_form": Value::Null, "panel": "",
        "org_configured": oc.to_json(), "steps": rail, "extras": [],
        "state": mark(st, x).word(), "progress": format!("{done_n} of {} done", marks.len()),
    });
    if let (Some(p), Some(own)) = (p.as_object_mut(), x.own.as_object()) { p.extend(own.clone()); }
    // the rows' boxes and presses are read from `rows` by every client's form code
    p["rows"] = p["extras"].clone();
    p
}

/// The rows of Settings, Setup: where it stands, and the way back in. A phone only says where setup is.
pub fn settings_rows(st: &State, session: &Value, info: &Value, c: &Client, user_home: &str) -> Vec<Value> {
    if c.phone { return vec![row("Setup", "Setup runs on a computer, in Settings, Setup there. This phone is paired with it.", vec![])] }
    let p = page(st, session, info, c, user_home);
    let done = set(st, "onboard.done") == "1";
    let mut v = vec![if done { row("Setup is finished", &format!("{}. Run it again to check what changed.", s(&p, "progress")), vec![btn("Run setup again", "ob-open", "start", true)]) }
        else if !set(st, "onboard.step").is_empty() { row("Setup is not finished", &s(&p, "progress").to_string(), vec![btn("Resume setup", "ob-open", "resume", true), btn("Start again", "ob-open", "start", false)]) }
        else { row("Setup", "Three short steps: your tools and agents, your first project, and your bots.", vec![btn("Run setup", "ob-open", "start", true)]) }];
    for x in p["steps"].as_array().into_iter().flatten() {
        let word = match s(x, "state") { "done" => "Done", "skipped" => "Skipped", _ => "Not done" };
        v.push(row(s(x, "title"), word, vec![btn("Go", "ob-go", s(x, "id"), false)]));
    }
    v
}

fn send(hub: &str, rid: &mut u64, cmds: &mut Vec<Value>, m: &str, p: Value) { cmds.push(json!({"type": "send", "hub": hub, "text": json!({"id": *rid, "m": m, "p": p}).to_string()})); *rid += 1; }
fn put(hub: &str, rid: &mut u64, cmds: &mut Vec<Value>, k: &str, v: &str) { send(hub, rid, cmds, "setting.set", json!({"key": k, "value": v})); }
fn with(v: &str, id: &str) -> String { let mut l = list(v); if !l.contains(&id) { l.push(id); } l.join(",") }

/// Whether this press ended setup for good: its patch empties the step.
pub fn ended(action: &str, patch: &Value) -> bool {
    matches!(action, "ob-next" | "ob-end" | "ob-uber-open" | "ob-finish" | "ob-skip-bot")
        && patch["drafts"]["@ob.step"] == ""
        && patch["drafts"]["@ob.open"] == ""
}
/// Where the person lands when setup ends with nothing open: the newest thread of a project that is still there (never a bot's chat, an archived or a deleted one).
pub fn land(st: &State) -> Option<String> {
    st.threads.iter().filter(|(_, t)| !t.deleted && !t.archived && st.projects.get(&t.project).map_or(false, |p| !p.removed))
        .max_by_key(|(id, t)| (t.activity.max(t.created), (*id).clone())).map(|(id, _)| id.clone())
}
/// The bot Open workspace opens once setup has ended without a project: this home's uberbot, when it has one yet.
pub fn land_uber(st: &State) -> Option<String> { uber_of(st) }

/// Always-on presses that are not `ob-*` (present/onboard_alwayson.rs answers them): setup's while it is up, the Machines page's otherwise.
fn step4_press(action: &str) -> bool { action.starts_with("alwayson-") || action.starts_with("machine-signin") || action == "machine-home" || action == "machine-home-replace" }

/// Setup's end: the assistant is there (made when it was not, with the name and colour picked), and the home is marked set up.
fn finish_setup(f: &Facts, session: &Value, ask: &mut Ask) -> Value {
    if let Err(err_patch) = super::onboard_uber::ensure_on_finish(f, session, ask) { return err_patch }
    super::onboard_alwayson::next(f, session, ask);
    leave_setup(ask)
}
/// Asks for the marks of a home that is set up; the id of the request that saves `onboard.done` (`leaving`).
fn save_done(ask: &mut Ask) -> String {
    ask.send("telemetry.notice.act", json!({"action": "setup"}));
    let id = ask.rid.to_string();
    ask.put("onboard.done", "1");
    ask.put("onboard.step", "");
    id
}
/// The home is marked set up, and what was typed in setup is let go.
fn leave_setup(ask: &mut Ask) -> Value {
    let saving = save_done(ask);
    json!({"drafts": {"@ob.step": "", "@ob.open": "", "@ob.closed": "", "@ob.leaving": saving, "@ob.project.err": "", "@ob.panel": "", "@f.obprompt": "", "@f.obname": "", "@f.obproject": "", "@ob.made": "",
        "@f.obubername": Value::Null, "@f.obubercustom": "", "@ob.uber.color": Value::Null, "@ob.uber.look": "", "@ob.uber.err": ""}})
}
/// The project step's Next: asks for the project and moves on. `walk` holds the page until the project is there. Err: what is wrong with the boxes.
fn create_project(session: &Value, user_home: &str, ask: &mut Ask) -> Result<Value, &'static str> {
    let (name, folder) = project_fields(session, user_home);
    let (name, folder) = (name.trim(), folder.trim());
    if name.is_empty() { return Err("Give the project a name.") }
    let folder = if folder.is_empty() { first_board(user_home) } else { folder.to_string() };
    if !(folder.starts_with('/') || folder.starts_with('~') || folder.starts_with("\\\\") || folder.chars().nth(1) == Some(':')) { return Err("Give the full path, starting at the top of the disk.") }
    let mut p = json!({"path": folder, "orAdd": true, "title": name});
    // the prompt is the first message of the project's first thread; without one that thread is blank
    let prompt = draft(session, "@f.obprompt").trim();
    if !prompt.is_empty() { p["text"] = json!(prompt); }
    let want = ask.rid.to_string();
    ask.send("project.new", p);
    // the reply opens the project's first thread, so setup ends inside it
    Ok(json!({"@ob.made": made_mark(session, user_home), "@want.new": want, "@want.new.at": format!("{}|{}", s(&session["info"], "local.machine"), s(&session["info"], "local.generation"))}))
}

/// A press in setup. None for what is not setup's.
pub fn act(st: &State, hub: &str, session: &Value, info: &Value, c: &Client, user_home: &str, action: &str, value: &str) -> Option<Out> {
    if !action.starts_with("ob-") && action != "bfield" && !(step4_press(action) && due(st, session)) { return None }
    if action == "bfield" {
        let (name, text) = value.split_once('\u{1f}')?;
        if !(matches!(name, "obkicad" | "obfreecad" | "obname" | "obproject" | "obprompt" | "obubername" | "obubercustom" | "obcloudurl" | "obcloudorg" | "obcloudtoken") || name.starts_with("obaon")) { return None }
        let mut drafts = json!({format!("@f.{name}"): text});
        // a new name: what the last one was refused for is no longer said
        if name == "obubername" && !draft(session, "@ob.uber.err").is_empty() { drafts["@ob.uber.err"] = json!(""); }
        return Some(Out { patch: json!({"drafts": drafts}), cmds: vec![] })
    }
    let mut ask = Ask { hub, rid: session["rid"].as_u64().unwrap_or(1), cmds: vec![] };
    let f = Facts::of(st, info);
    let oc = super::onboard_cloud::org_configured(&f);
    let (steps, _, i) = walk(&f, st, session, c, user_home);
    let (open, _) = gate(&f, &oc);
    let leave = may_leave(&f, st, open);
    let go = |id: &str, ask: &mut Ask| -> Value {
        ask.put("onboard.step", id); ask.send("onboard.check", json!({}));
        json!({"drafts": {"@ob.step": id, "@ob.project.err": "", "@invite": Value::Null, "@ob.panel": ""}})
    };
    let end = |ask: &mut Ask| -> Value {
        let saving = save_done(ask);
        json!({"drafts": {"@ob.step": "", "@ob.open": "", "@ob.closed": "", "@ob.leaving": saving}})
    };
    let after = |id: &str| steps.iter().position(|x| x.id == id).and_then(|n| steps.get(n + 1)).map_or("bots", |x| x.id);
    let mut patch = if let Some(p) = super::onboard_alwayson::act(&f, session, c, action, value, &mut ask) { p } else if let Some(p) = super::onboard_cloud::act(&f, session, action, value, &mut ask) { p } else { match action {
        "ob-next" | "ob-skip" if signed_in_form(&steps[i]) => json!({"drafts": {"@ob.cloud.mode": ""}}),
        // the gate, for every client: nothing goes past setup while no agent is set up
        "ob-next" | "ob-finish" | "ob-skip-project" if !open => json!({}),
        "ob-next" => match steps[i].id {
            "setup" => {
                super::onboard_cloud::next(&f, &mut ask);
                // the star on screen becomes the default in force, also when nobody pressed one
                if let Some(l) = default_login(&f).filter(|l| !is_recorded(&f, l)) { make_default(&l, &mut ask); }
                go(after("setup"), &mut ask)
            }
            "project" if steps[i].done && !wants_new(&f, session, user_home) => go(after("project"), &mut ask),
            "project" => match create_project(session, user_home, &mut ask) {
                Err(why) => json!({"drafts": {"@ob.project.err": why}}),
                Ok(want) => {
                    let skipped: Vec<&str> = list(set(st, "onboard.skipped")).into_iter().filter(|x| *x != "project").collect();
                    if skipped.len() != list(set(st, "onboard.skipped")).len() { ask.put("onboard.skipped", &skipped.join(",")); }
                    let mut p = go(after("project"), &mut ask);
                    for (k, v) in want.as_object().into_iter().flatten() { p["drafts"][k] = v.clone(); }
                    p
                }
            },
            _ => finish_setup(&f, session, &mut ask),
        },
        "ob-finish" => finish_setup(&f, session, &mut ask),
        "ob-skip-project" => { ask.put("onboard.skipped", &with(set(st, "onboard.skipped"), "project")); go(after("project"), &mut ask) }
        "ob-back" => {
            if steps[i].id == "setup" && draft(session, "@ob.cloud.mode") == "enterprise" { json!({"drafts": {"@ob.cloud.mode": "", "@ob.cloud.token": ""}}) }
            else { go(steps[i.saturating_sub(1)].id, &mut ask) }
        }
        "ob-go" => {
            let target = if steps.iter().any(|x| x.id == value) { value } else { map_step_id(value) };
            if target.is_empty() || !steps.iter().any(|x| x.id == target) { return None }
            // the steps after setup open once an agent is set up
            if target != "setup" && !open { return Some(Out { patch: json!({}), cmds: vec![] }) }
            let mut p = go(target, &mut ask);
            p["drafts"]["@ob.open"] = json!("1");
            p["drafts"]["@ob.closed"] = json!("");
            p["open"] = json!({"settings": false});
            p
        }
        "ob-skip" if !leave => json!({}),
        // Finish later / Skip setup: closed here until the next launch, the step kept
        "ob-skip" => { ask.put("onboard.step", steps[i].id); json!({"drafts": {"@ob.closed": "1", "@ob.open": ""}}) }
        "ob-end" if !leave => json!({}),
        "ob-end" => { let mut p = end(&mut ask); p["drafts"]["@ob.closed"] = json!(""); p }
        // no bot: setup ends, and the app offers Create Uberbot until there is one
        "ob-skip-bot" if !open => json!({}),
        "ob-skip-bot" => { ask.put("onboard.skipped", &with(set(st, "onboard.skipped"), "bots")); leave_setup(&mut ask) }
        "ob-uber" => super::onboard_uber::press(&f, session, value)?,
        "ob-uber-open" if !open => json!({}),
        "ob-uber-open" => finish_setup(&f, session, &mut ask),
        // from Settings or the sidebar: "start" at the first step, anything else where it was left
        "ob-open" => {
            let first = if value == "start" { steps[0].id.to_string() } else { steps[i].id.to_string() };
            ask.put("onboard.step", &first);
            ask.send("onboard.check", json!({}));
            json!({"drafts": {"@ob.open": "1", "@ob.closed": "", "@ob.step": first}, "open": {"settings": false}})
        }
        // Settings, Setup, Developer: setup's progress forgotten, opened at the first step as on a new hub
        "ob-replay" => {
            let first = steps[0].id;
            for (k, v) in [("onboard.done", ""), ("onboard.skipped", ""), ("onboard.seen", ""), ("onboard.kicad.auto", ""), ("onboard.cloud", ""), ("onboard.step", first)] { ask.put(k, v); }
            ask.send("onboard.check", json!({}));
            json!({"drafts": {"@ob.open": "1", "@ob.closed": "", "@ob.step": first, "@ob.cloud.mode": "", "@ob.kicadlocate": ""}, "open": {"settings": false}})
        }
        "ob-install" => { if value.is_empty() { return None } ask.send("onboard.install", json!({"tool": value})); json!({}) }
        "ob-kicad-install" => {
            let mut p = json!({"consent": true}); if !value.is_empty() { p["version"] = json!(value); }
            ask.send("kicad.install", p); json!({})
        }
        "ob-kicad-cancel" => {
            ask.send("kicad.install.cancel", json!({}));
            json!({"drafts": {"@ob.blood": ""}})
        }
        "ob-kicad-locate" => {
            if kicad_installing(info) { ask.send("kicad.install.cancel", json!({})); }
            json!({"drafts": {"@ob.kicadlocate": "1"}})
        }
        "ob-kicad-locate-close" => json!({"drafts": {"@ob.kicadlocate": ""}}),
        "ob-blood-ask" => json!({"drafts": {"@ob.blood": "ask"}}),
        "ob-blood-cancel" => json!({"drafts": {"@ob.blood": ""}}),
        "ob-blood-install" => {
            if draft(session, "@ob.blood") != "ask" { return None }
            ask.send("kicad.install", json!({"consent": true, "version": value})); json!({"drafts": {"@ob.blood": ""}})
        }
        "ob-solidcraft-install" => { ask.send("editor.solidcraft.install", json!({"consent": true})); json!({}) }
        "ob-check" => { ask.send("onboard.check", json!({})); json!({}) }
        "ob-extra" if value == "uber" => json!({"drafts": {"@ob.extra.uber": if draft(session, "@ob.extra.uber") == "1" { "" } else { "1" }}}),
        "ob-star" => { let a = starred(&f, value)?; make_default(&a, &mut ask); json!({}) }
        // an agent that cannot say whether it is signed in: the person says so
        "ob-vouch" => {
            let a = AGENTS.iter().find(|a| a.id == value && agent_state(&f, a) == AgentState::Unsure)?;
            ask.put(VOUCHED, &with(set(st, VOUCHED), a.id)); json!({})
        }
        // an example fills the box; its name is taken while the name on screen is nobody's own
        "ob-example" => {
            let x = EXAMPLES.iter().find(|x| x.id == value)?;
            let name = draft(session, "@f.obname").trim();
            let mut p = json!({"drafts": {"@f.obprompt": x.prompt, "@ob.project.err": ""}});
            let foldered = name.is_empty() && own_name(draft(session, "@f.obproject")).is_some();
            if !foldered && (name.is_empty() || name == "first-board" || EXAMPLES.iter().any(|e| e.name == name)) { p["drafts"]["@f.obname"] = json!(x.name); }
            p
        }
        "ob-connect" => { if !matches!(value, "claude" | "codex") { return None } json!({"drafts": {"@ob.panel": value}}) }
        "ob-import" => {
            if let Some(at) = value.strip_prefix("ack:") { ask.put(super::super::import014::ACK, at); return Some(Out { patch: json!({}), cmds: ask.cmds }) }
            if value == "later" { return Some(Out { patch: json!({"drafts": {"@import.later": "1"}}), cmds: ask.cmds }) }
            let (op, secrets) = match value { "scan" => ("scan", false), "run" => ("run", false), "run-secrets" => ("run", true), "retry" => ("run", import_info(info).map_or(false, |v| v["secrets"] == true)), _ => return None };
            ask.send("import.v014", json!({"op": op, "secrets": secrets}));
            json!({"drafts": {"@import.later": ""}})
        }
        "ob-usage" => {
            if value != "on" && value != "off" { return None }
            ask.put("onboard.usage", value);
            if value == "off" { ask.put("telemetry.share", "off"); }
            // On after an Off is the person's own recorded choice, bound to the preferences on screen (setting.set cannot re-enable)
            else if crate::settings::telemetry::off(set(st, "telemetry.share"), set(st, "telemetry.usage.asked"), "") {
                let t = crate::settings::telemetry::of(st); let d = format!("ob-{}-{}", t.revision_n(), ask.rid);
                ask.send("telemetry.choice", json!({"value": "on", "expected": t.token(), "decision": d, "popup": false}));
            }
            json!({})
        }
        "ob-kicad" => {
            let raw = crate::files::kicad::ipc::clean_path_input(draft(session, "@f.obkicad"));
            if kicad_installing(info) { ask.send("kicad.install.cancel", json!({})); }
            ask.put("kicad.path", &raw);
            ask.send("onboard.check", json!({"kicad": raw}));
            json!({"drafts": {"@f.obkicad": raw, "@ob.kicadlocate": "1"}})
        }
        "ob-freecad" => { let raw = draft(session, "@f.obfreecad").trim().to_string(); ask.put("freecad.path", &raw); ask.send("onboard.check", json!({"freecad": raw})); json!({}) }
        _ => return None,
    } };
    if ask.rid != session["rid"].as_u64().unwrap_or(1) { patch["rid"] = json!(ask.rid); }
    Some(Out { patch, cmds: ask.cmds })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn st(kv: &[(&str, &str)]) -> State { let mut s = State::new(); for (k, v) in kv { s.settings.insert(k.to_string(), v.to_string()); } s }
    fn desk() -> Client { Client { phone: false, os: "linux".into(), launcher: true } }
    fn sess(d: Value) -> Value { json!({"rid": 1, "drafts": d, "open": {}}) }
    fn info(os: &str) -> Value { json!({"os": os, "home": "/h/.backplane/hub", "listen": "127.0.0.1:3800", "tailscale": "off"}) }
    /// A state whose checks found `checks`, with these settings.
    fn cst(checks: Value, kv: &[(&str, &str)]) -> State { let mut x = st(kv); x.settings.insert("onboard.checks".into(), checks.to_string()); x }
    fn blank() -> Value { json!({"exe": "/opt/bp/backplane-hub", "onPath": "", "agents": {}, "accounts": {}, "kicad": {}, "freecad": {}, "devices": 0, "tailscale": "off", "git": true}) }
    fn claude() -> Value { let mut c = blank(); c["agents"]["claude"] = json!({"path": "/x/claude", "version": "2.1", "signed": "yes", "who": "a@example.com"}); c }
    fn with_project(mut s: State) -> State { s.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Blinky","root":"/h/blinky","at":1})); s }
    fn at(st_: &State, id: &str, i: &Value, c: &Client) -> Value { page(st_, &sess(json!({"@ob.step": id})), i, c, "/h") }
    fn at_with(st_: &State, d: Value, i: &Value) -> Value { page(st_, &sess(d), i, &desk(), "/h") }
    fn press(st_: &State, d: Value, action: &str, value: &str) -> Option<Out> { act(st_, "h", &sess(d), &info("linux"), &desk(), "/h", action, value) }
    fn setting_of(o: &Out, key: &str) -> Option<String> { o.cmds.iter().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).find(|v| v["m"] == "setting.set" && v["p"]["key"] == key).map(|v| s(&v["p"], "value").to_string()) }
    fn sent(o: &Out, m: &str) -> Vec<Value> { o.cmds.iter().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).filter(|v| v["m"] == m).map(|v| v["p"].clone()).collect() }
    fn extra_of(p: &Value, label: &str) -> Value { p["extras"].as_array().unwrap().iter().find(|r| r["label"] == label).cloned().unwrap_or_else(|| panic!("no {label} row in {}", p["extras"])) }
    fn agent_of(p: &Value, id: &str) -> Value { p["agents"].as_array().unwrap().iter().find(|a| a["id"] == id).cloned().unwrap() }
    fn stars(p: &Value) -> Vec<String> { p["agents"].as_array().unwrap().iter().flat_map(|a| a["accounts"].as_array().unwrap()).filter(|x| x["star"]["on"] == true).map(|x| s(&x["star"], "value").to_string()).collect() }

    #[test] fn nothing_goes_past_setup_until_an_agent_is_set_up() {
        let i = info("linux");
        let mut out = blank(); out["agents"]["claude"] = json!({"path": "/x", "version": "2", "signed": "no"});
        let mut old = claude(); old["agents"]["claude"]["support"] = json!({"state": "old", "version": "1", "min": "2"});
        for (c, what) in [(blank(), "none installed"), (out, "signed out"), (old, "too old to run")] {
            let s0 = cst(c, &[]);
            for id in ["setup", "project", "bots", "start", "done"] { let p = at(&s0, id, &i, &desk()); assert_eq!((p["id"].clone(), p["gate"]["ok"].clone()), (json!("setup"), json!(false)), "{what}, {id}"); assert!(!s(&p["gate"], "text").is_empty()); }
            for (a, v) in [("ob-next", ""), ("ob-finish", ""), ("ob-skip-project", ""), ("ob-skip-bot", ""), ("ob-uber-open", ""), ("ob-go", "project"), ("ob-go", "bots"), ("ob-skip", ""), ("ob-end", "")] {
                let o = press(&s0, json!({}), a, v).unwrap(); assert!(o.cmds.is_empty() && o.patch == json!({}), "{what}: {a} {v} did {:?} {}", o.cmds, o.patch);
            }
        }
        let ok = cst(claude(), &[]);
        assert_eq!(at(&ok, "setup", &i, &desk())["gate"]["ok"], true);
        assert_eq!(setting_of(&press(&ok, json!({}), "ob-next", "").unwrap(), "onboard.step").as_deref(), Some("project"));
    }
    #[test]
    fn organization_policy_filters_setup_without_supplying_a_login() {
        use crate::enterprise::policy::{self, PolicyState};
        let restricted = |user_provider: &str| {
            let response = policy::parse_policy_response(&json!({
                "llmPolicy": {"providers": [{"provider":"anthropic","models":["*"],"zdr":true}]},
                "effectivePolicy": {
                    "role":"engineer", "seatTier":"enterprise_full", "capabilities":[],
                    "allowedCapabilities":["ai.llm.use","ai.models.external_providers"],
                    "constraints":{"allowedProviders":[user_provider]}
                }
            }).to_string()).unwrap();
            PolicyState::Active(policy::resolve_policy(None, Some(&response), 1)).to_setting()
        };
        let mut i = info("linux");
        i["enterprise.status"] = json!(json!({"connected":true,"org_name":"Acme","managed_providers":true}).to_string());
        let allowed = restricted("anthropic");
        let state = |checks| cst(checks, &[(policy::SETTING_KEY, &allowed), ("agent.provider", "codex")]);
        let missing = at(&state(blank()), "setup", &i, &desk());
        assert_eq!(missing["gate"]["ok"], false);
        assert_eq!(missing["agents"].as_array().unwrap().len(), 1);
        assert_eq!(agent_of(&missing, "claude")["buttons"][0]["action"], "ob-install");
        assert!(!missing["body"].as_str().unwrap().contains("Providers"));
        let mut denied = blank();
        denied["agents"]["codex"] = json!({"path":"/x/codex","version":"1","signed":"yes"});
        assert_eq!(at(&state(denied.clone()), "setup", &i, &desk())["gate"]["ok"], false);
        let mut both = claude();
        both["agents"]["codex"] = denied["agents"]["codex"].clone();
        let ready = state(both);
        let page = at(&ready, "setup", &i, &desk());
        assert_eq!(page["gate"]["ok"], true);
        assert_eq!(stars(&page), ["claude||0"]);
        let out = act(&ready, "h", &sess(json!({})), &i, &desk(), "/h", "ob-next", "").unwrap();
        assert_eq!(sent(&out, "accounts.default")[0]["provider"], "claude");

        let none = cst(claude(), &[(policy::SETTING_KEY, &restricted("openai"))]);
        let blocked = at(&none, "setup", &i, &desk());
        assert_eq!(blocked["agents"], json!([]));
        assert_eq!(blocked["gate"]["ok"], false);
        assert!(s(&blocked["gate"], "text").contains("does not allow"));

        // The same empty provider summary with no organization rules is open.
        let unrestricted = PolicyState::Active(policy::resolve_policy(None, None, 1)).to_setting();
        let open = at(&cst(claude(), &[(policy::SETTING_KEY, &unrestricted)]), "setup", &i, &desk());
        assert_eq!(open["agents"].as_array().unwrap().len(), AGENTS.len());
        assert_eq!(open["gate"]["ok"], true);
        let personal = at(&cst(denied, &[]), "setup", &info("linux"), &desk());
        assert_eq!(personal["gate"]["ok"], true);
        assert_eq!(personal["agents"].as_array().unwrap().len(), AGENTS.len());
    }

    #[test] fn unfinished_sign_in_explains_when_continue_will_use_local_setup() {
        let mut i = info("linux");
        i["enterprise"] = json!(json!({"login":{"url":"https://example.com/login"}}).to_string());
        for (checks, ready) in [(blank(), false), (claude(), true)] {
            let st = cst(checks, &[]);
            let page = at(&st, "setup", &i, &desk());
            assert_eq!(page["enterprise_form"]["mode"], "waiting");
            assert!(s(&page, "body").contains("not signed in to Enterprise"));
            assert_eq!(s(&page, "body").contains("continue without"), ready);
            assert_eq!(page["gate"]["ok"], ready);
            let out = act(&st, "h", &sess(json!({})), &i, &desk(), "/h", "ob-next", "").unwrap();
            assert_eq!(setting_of(&out, "onboard.step").as_deref(), ready.then_some("project"));
            assert_eq!(setting_of(&out, "onboard.cloud").as_deref(), ready.then_some("local"));
        }
    }

    #[test] fn signing_in_to_an_organization_never_hides_the_agents_for_good() {
        let mut i = info("linux"); i["enterprise.status"] = json!(json!({"connected": true, "email": "a@example.com", "org_name": "Acme"}).to_string());
        let s0 = cst(blank(), &[]);
        let form = at_with(&s0, json!({"@ob.cloud.mode": "enterprise"}), &i);
        assert_eq!((form["enterprise_form"]["mode"].clone(), form["title"].clone(), form["gate"]["ok"].clone()), (json!("signed_in"), json!("Backplane Enterprise"), json!(true)));
        assert_eq!((form["first"].clone(), form["skip"].clone()), (json!(false), json!("")), "Back shows, Finish later does not");
        for a in ["ob-next", "ob-back", "ob-skip"] {
            let o = act(&s0, "h", &sess(json!({"@ob.cloud.mode": "enterprise"})), &i, &desk(), "/h", a, "").unwrap();
            assert_eq!(o.patch["drafts"]["@ob.cloud.mode"], "", "{a}"); assert!(o.cmds.is_empty(), "{a} goes no further");
        }
        let p = at_with(&s0, json!({}), &i);
        assert_eq!((p["enterprise_form"].clone(), p["gate"]["ok"].clone()), (Value::Null, json!(false)), "the step, with its gate still shut");
        assert_eq!(p["agents"].as_array().unwrap().len(), AGENTS.len());
        assert_eq!(extra_of(&p, "Backplane Enterprise")["note"], "a@example.com \u{b7} Acme");
        assert!(act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "ob-next", "").unwrap().cmds.is_empty());
    }
    #[test] fn an_account_that_connects_opens_the_gate_without_a_new_check() {
        let mut c = blank(); c["agents"]["claude"] = json!({"path": "/x", "version": "2", "signed": "no"});
        let inv = |state: &str| json!({"version": 1, "profiles": [{"id": "w", "provider": "claude", "state": state, "epoch": 3, "label": "Work", "identity": {"email": "me@example.com"}}]}).to_string();
        for (state, open) in [("connecting", false), ("expired", false), ("connected", true)] {
            assert_eq!(at(&cst(c.clone(), &[("accounts.inventory", &inv(state))]), "setup", &info("linux"), &desk())["gate"]["ok"], open, "{state}");
        }
    }
    #[test] fn an_agent_that_cannot_tell_is_set_up_once_the_person_says_so() {
        let mut c = blank(); c["agents"]["omp"] = json!({"path": "/x/omp", "version": "1", "signed": "unknown"});
        let s0 = cst(c.clone(), &[]);
        assert_eq!(at(&s0, "setup", &info("linux"), &desk())["gate"]["ok"], false);
        assert_eq!(setting_of(&press(&s0, json!({}), "ob-vouch", "omp").unwrap(), VOUCHED).as_deref(), Some("omp"));
        assert!(press(&s0, json!({}), "ob-vouch", "claude").is_none(), "only one that cannot tell");
        assert_eq!(at(&cst(c, &[(VOUCHED, "omp")]), "setup", &info("linux"), &desk())["gate"]["ok"], true);
    }
    #[test] fn one_star_is_on_and_a_press_moves_it() {
        let i = info("linux");
        let mut c = claude(); c["agents"]["agy"] = json!({"path": "/x/agy", "version": "1.3", "signed": "yes"});
        let inv = json!({"version": 1, "defaultLogin": {"claude": {"state": "known", "email": "a@example.com"}}, "profiles": [
            {"id": "twin", "provider": "claude", "state": "connected", "epoch": 1, "label": "Same", "sameAsDefault": true},
            {"id": "w", "provider": "claude", "state": "connected", "epoch": 3, "label": "Work"},
            {"id": "x", "provider": "claude", "state": "expired", "epoch": 1, "label": "Old"}]}).to_string();
        let kv = |more: &[(&'static str, &'static str)]| { let mut v = vec![("accounts.inventory", inv.as_str())]; v.extend_from_slice(more); cst(c.clone(), &v) };
        let p = at(&kv(&[]), "setup", &i, &desk());
        assert_eq!(stars(&p), ["claude||0"], "nothing chosen: the first ready login");
        let a = agent_of(&p, "claude"); assert_eq!(a["accounts"].as_array().unwrap().len(), 3, "the CLI's login and its twin are one: {a}"); assert_eq!(a["accounts"][2]["star"], Value::Null, "an expired one cannot be the default");
        assert_eq!(stars(&at(&kv(&[("agent.provider", "claude"), ("account.default.claude", r#"{"id":"w","epoch":3}"#)]), "setup", &i, &desk())), ["claude|w|3"]);
        assert_eq!(stars(&at(&kv(&[("agent.provider", "claude"), ("account.default.claude", r#"{"id":"twin","epoch":1}"#)]), "setup", &i, &desk())), ["claude||0"]);
        assert_eq!(stars(&at(&kv(&[("agent.provider", "antigravity")]), "setup", &i, &desk())), ["antigravity||0"]);
        assert_eq!(sent(&press(&kv(&[]), json!({}), "ob-star", "claude|w|3").unwrap(), "accounts.default"), [json!({"provider": "claude", "profile": "w", "epoch": 3, "agentDefault": true})]);
        assert_eq!(setting_of(&press(&kv(&[]), json!({}), "ob-star", "antigravity||0").unwrap(), "agent.provider").as_deref(), Some("antigravity"));
        for bad in ["claude|x|1", "claude|w|2", "codex||0", ""] { assert!(press(&kv(&[]), json!({}), "ob-star", bad).is_none(), "{bad}"); }
        // Continue records the star shown, once
        assert_eq!(sent(&press(&kv(&[]), json!({}), "ob-next", "").unwrap(), "accounts.default").len(), 1);
        assert!(sent(&press(&kv(&[("agent.provider", "claude"), ("account.default.claude", r#"{"id":"w","epoch":3}"#)]), json!({}), "ob-next", "").unwrap(), "accounts.default").is_empty());
    }
    #[test] fn setup_shows_every_tool_and_agent() {
        let mut i = info("linux"); i["models.all"] = json!(json!({"claude": [{"value": "default", "label": "Default"}, {"value": "opus", "label": "Opus 5.6 \u{b7} claude-opus-5-6"}]}).to_string());
        let p = at(&cst(claude(), &[]), "setup", &i, &desk());
        let ids = |g: usize| p["tools"][g]["items"].as_array().unwrap().iter().map(|t| s(t, "id").to_string()).collect::<Vec<_>>();
        assert_eq!((ids(0), ids(1)), (vec!["kicad".into(), "tscircuit".into(), "kicad-blood".into()], vec!["solidcraft".to_string(), "freecad".into()]));
        assert_eq!(p["agents"].as_array().unwrap().len(), AGENTS.len());
        let a = agent_of(&p, "claude"); assert_eq!((a["installed"].clone(), a["working"].clone(), a["setup"].clone()), (json!(true), json!(true), json!(true)));
        assert_eq!(a["models"], json!([{"id": "opus", "name": "Opus 5.6"}]));
        assert_eq!(p["body"], "", "the title says it");
        assert!(p.get("add_account").is_none() && press(&cst(claude(), &[]), json!({}), "ob-add-account", "claude").is_none(), "more accounts are Settings' work");
        assert_eq!(press(&cst(claude(), &[]), json!({}), "ob-connect", "claude").unwrap().patch["drafts"]["@ob.panel"], "claude");
    }
    #[test] fn every_agent_installs_in_one_press_on_every_system() {
        for (os, arch) in [("linux", "x64"), ("linux", "arm64"), ("darwin", "arm64"), ("darwin", "x64"), ("windows", "x64"), ("windows", "arm64")] {
            let mut i = info(os); i["arch"] = json!(arch);
            let p = at(&cst(blank(), &[]), "setup", &i, &desk());
            for a in AGENTS { let x = agent_of(&p, a.id); assert_eq!((x["status"].clone(), x["buttons"].clone()), (json!("Not installed"), json!([btn("Install", "ob-install", a.id, true)])), "{os} {arch} {}", a.id); }
            i["onboard.installs"] = json!(json!({"pi": {"state": "running", "note": "Installing it"}, "omp": {"state": "failed", "note": "no space"}}).to_string());
            let p = at(&cst(blank(), &[]), "setup", &i, &desk());
            let (pi, omp) = (agent_of(&p, "pi"), agent_of(&p, "omp"));
            assert_eq!((pi["busy"].clone(), pi["status"].clone(), pi["buttons"].clone()), (json!(true), json!("Installing. Installing it"), json!([])));
            assert_eq!((omp["status"].clone(), omp["buttons"][0]["label"].clone()), (json!("It did not install: no space."), json!("Try again")));
        }
    }
    #[test] fn the_project_is_made_and_the_page_waits_for_it() {
        let i = info("linux"); let s0 = cst(claude(), &[("onboard.step", "project")]);
        let p = at(&s0, "project", &i, &desk()); assert_eq!((p["next"].clone(), p["project"]["fields"][1]["value"].clone()), (json!("Create project"), json!("~/Backplane/first-board")));
        let d = json!({"@ob.step": "project", "@f.obname": "Motor driver", "@f.obprompt": "  Two lines\nof work \n"});
        assert_eq!(at_with(&s0, d.clone(), &i)["project"]["fields"][1]["value"], "~/Backplane/Motor-driver", "the folder follows the name");
        let o = press(&s0, d, "ob-next", "").unwrap();
        assert_eq!(sent(&o, "project.new"), [json!({"path": "~/Backplane/Motor-driver", "orAdd": true, "title": "Motor driver", "text": "Two lines\nof work"})]);
        // the project is there: Back and Continue send nothing again, until a box changes
        let mut again = json!({"@ob.step": "project", "@f.obname": "Motor driver", "@f.obprompt": "  Two lines\nof work \n", "@ob.made": o.patch["drafts"]["@ob.made"]});
        let mut there = cst(claude(), &[]); there.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Motor driver","root":"/h/Backplane/Motor-driver","at":1}));
        assert!(sent(&press(&there, again.clone(), "ob-next", "").unwrap(), "project.new").is_empty());
        // Windows: lowercase drive or UNC path (forward- or backslash) matches the canonicalized project root
        let win_home = r"C:\Users\ann";
        let win_d = json!({"@ob.step": "project", "@f.obname": "Motor driver", "@f.obproject": r"c:\users\ann\Backplane\Motor-driver"});
        let win_o = act(&s0, "h", &sess(win_d.clone()), &info("windows"), &desk(), win_home, "ob-next", "").unwrap();
        let mut win_again = win_d; win_again["@ob.made"] = win_o.patch["drafts"]["@ob.made"].clone();
        let mut win_there = cst(claude(), &[]); win_there.apply(&json!({"$":"ProjectCreated","id":"p3","title":"Motor driver","root":"C:/Users/ann/Backplane/Motor-driver","at":1}));
        assert!(sent(&act(&win_there, "h", &sess(win_again), &info("windows"), &desk(), win_home, "ob-next", "").unwrap(), "project.new").is_empty());
        let unc_d = json!({"@ob.step": "project", "@f.obname": "Motor driver", "@f.obproject": r"\\SERVER\Share\Backplane\Motor-driver"});
        let unc_o = act(&s0, "h", &sess(unc_d.clone()), &info("windows"), &desk(), win_home, "ob-next", "").unwrap();
        let mut unc_again = unc_d; unc_again["@ob.made"] = unc_o.patch["drafts"]["@ob.made"].clone();
        let mut unc_there = cst(claude(), &[]); unc_there.apply(&json!({"$":"ProjectCreated","id":"p4","title":"Motor driver","root":"//server/share/Backplane/Motor-driver","at":1}));
        assert!(sent(&act(&unc_there, "h", &sess(unc_again), &info("windows"), &desk(), win_home, "ob-next", "").unwrap(), "project.new").is_empty());
        again["@f.obprompt"] = json!("Something else"); assert_eq!(sent(&press(&there, again, "ob-next", "").unwrap(), "project.new")[0]["text"], "Something else");
        // a blank prompt sends no message
        let o2 = press(&s0, json!({"@ob.step": "project", "@f.obprompt": " \n "}), "ob-next", "").unwrap();
        assert_eq!(sent(&o2, "project.new"), [json!({"path": "~/Backplane/first-board", "orAdd": true, "title": "first-board"})]);
        assert_eq!(o.patch["drafts"]["@want.new"], "1");
        assert_eq!(at(&s0, "bots", &i, &desk())["id"], "project", "not there yet, or refused: still on its step");
        assert_eq!(at(&with_project(cst(claude(), &[])), "bots", &i, &desk())["id"], "bots");
        for (d, _why) in [(json!({"@ob.step": "project", "@f.obname": " "}), "no name"), (json!({"@ob.step": "project", "@f.obproject": "boards/x"}), "not a full path")] {
            let o = press(&s0, d, "ob-next", "").unwrap(); assert!(o.cmds.is_empty()); assert!(!s(&o.patch["drafts"], "@ob.project.err").is_empty());
        }
        let o = press(&with_project(cst(claude(), &[])), json!({"@ob.step": "project"}), "ob-next", "").unwrap();
        assert!(sent(&o, "project.new").is_empty(), "a home with a project goes on without another"); assert_eq!(setting_of(&o, "onboard.step").as_deref(), Some("bots"));
        assert_eq!(at(&cst(claude(), &[("onboard.skipped", "project")]), "bots", &i, &desk())["id"], "bots", "skipped");
    }
    #[test] fn a_typed_folder_gives_the_project_its_own_name() {
        let i = info("linux"); let s0 = cst(claude(), &[("onboard.step", "project")]);
        let d = |folder: &str| json!({"@ob.step": "project", "@f.obproject": folder});
        for (folder, name) in [("~/work/lamp", "lamp"), ("/srv/boards/Motor driver/", "Motor driver"), (r"C:\Users\ann\lamp", "lamp"), ("~", "first-board"), ("", "first-board"), (r"D:\", "first-board")] {
            assert_eq!(at_with(&s0, d(folder), &i)["project"]["fields"][0]["value"], name, "{folder}");
        }
        let o = press(&s0, d("~/work/lamp"), "ob-next", "").unwrap();
        assert_eq!(sent(&o, "project.new"), [json!({"path": "~/work/lamp", "orAdd": true, "title": "lamp"})]);
        // a typed name stays, and an example leaves the folder's own name alone
        let mut named = d("~/work/lamp"); named["@f.obname"] = json!("Desk lamp");
        assert_eq!(sent(&press(&s0, named, "ob-next", "").unwrap(), "project.new")[0]["title"], "Desk lamp");
        assert!(press(&s0, d("~/work/lamp"), "ob-example", "air").unwrap().patch["drafts"].get("@f.obname").is_none());
    }
    #[test] fn an_example_fills_the_prompt_and_names_the_project_until_the_person_does() {
        let i = info("linux"); let s0 = cst(claude(), &[("onboard.step", "project")]);
        let p = at(&s0, "project", &i, &desk());
        assert_eq!((p["project"]["prompt"]["value"].clone(), p["project"]["examples"].as_array().unwrap().len()), (json!(""), 3));
        assert!(EXAMPLES.iter().all(|x| ["Electronics:", "Simulation:", "Mechanical:"].iter().all(|w| x.prompt.contains(w)) && x.prompt == x.prompt.trim() && slug(x.name) == x.name));
        let d = |o: Out| { let mut d = o.patch["drafts"].clone(); d["@ob.step"] = json!("project"); d };
        let first = d(press(&s0, json!({"@ob.step": "project"}), "ob-example", "air").unwrap());
        let p = at_with(&s0, first.clone(), &i);
        assert_eq!((p["project"]["prompt"]["value"].clone(), p["project"]["examples"][0]["on"].clone(), p["project"]["fields"][1]["value"].clone()), (json!(EXAMPLES[0].prompt), json!(true), json!("~/Backplane/air-quality-sensor")));
        let second = d(press(&s0, first, "ob-example", "motor").unwrap()); assert_eq!(second["@f.obname"], "motor-driver", "another example's name is not the person's");
        assert_eq!(sent(&press(&s0, second, "ob-next", "").unwrap(), "project.new")[0]["text"], EXAMPLES[1].prompt);
        let own = press(&s0, json!({"@ob.step": "project", "@f.obname": "Mine"}), "ob-example", "tracker").unwrap(); assert!(own.patch["drafts"].get("@f.obname").is_none());
        assert!(press(&s0, json!({}), "ob-example", "nope").is_none());
        assert_eq!(press(&with_project(cst(claude(), &[])), json!({"@ob.step": "bots", "@f.obprompt": "x"}), "ob-next", "").unwrap().patch["drafts"]["@f.obprompt"], "", "used once");
    }
    #[test] fn an_old_setup_stays_done_and_a_half_done_one_resumes_at_the_mapped_step() {
        let i = info("linux");
        assert!(!due(&st(&[("onboard.done", "1")]), &sess(json!({}))), "finished the old one: done");
        for (old, now) in [("welcome", "setup"), ("cloud", "setup"), ("tools", "setup"), ("agents", "setup"), ("start", "project"), ("project", "project"), ("uber", "bots"), ("done", "bots"), ("palette", "bots")] {
            let half = with_project(cst(claude(), &[("onboard.step", old)]));
            assert!(due(&half, &sess(json!({})))); assert_eq!(page(&half, &sess(json!({})), &i, &desk(), "/h")["id"], now, "{old}");
        }
        let half = cst(claude(), &[("onboard.step", "tools")]);
        let r = press(&half, json!({"@ob.closed": "1"}), "ob-open", "resume").unwrap(); assert_eq!(r.patch["drafts"]["@ob.step"], "setup");
    }
    /// Every URL a step can show, on each system.
    fn all_urls() -> Vec<String> {
        fn walk(v: &Value, out: &mut Vec<String>) { match v { Value::String(t) if t.starts_with("https://") && !t.contains(' ') => out.push(t.clone()), Value::Array(a) => a.iter().for_each(|x| walk(x, out)), Value::Object(o) => o.values().for_each(|x| walk(x, out)), _ => {} } }
        let mut out = vec![];
        for os in ["linux", "darwin", "windows"] { for winget in [false, true] {
            let mut ch = blank(); ch["winget"] = json!(winget);
            let (s0, mut i) = (cst(ch, &[]), info(os)); i["arch"] = json!("x64");
            for id in STEPS { walk(&at_with(&s0, json!({"@ob.step": id, "@ob.extra.uber": "1"}), &i), &mut out); }
            i["kicad.status"] = json!("stock"); walk(&at(&s0, "setup", &i, &desk()), &mut out);
        } }
        out.sort(); out.dedup(); out
    }
    /// Run by hand or in CI with network: `cargo test links_are_live -- --ignored`. Every URL a step shows answers.
    #[test] #[ignore] fn links_are_live() {
        let mut bad = vec![];
        for u in all_urls() {
            let o = std::process::Command::new("curl").args(["-s", "-o", "/dev/null", "-L", "--max-time", "30", "-A", "Mozilla/5.0 (X11; Linux x86_64) Chrome/120", "-w", "%{http_code}", &u]).output().unwrap();
            let code = String::from_utf8_lossy(&o.stdout).to_string(); if !code.starts_with('2') { bad.push(format!("{code} {u}")); }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }
    #[test] fn it_comes_up_on_a_blank_home_and_leaves_an_old_home_alone() {
        assert!(due(&st(&[]), &sess(json!({}))));
        let mut old = st(&[]); old.apply(&json!({"$":"ProjectCreated","id":"p1","title":"x","root":"/x","at":1}));
        assert!(!due(&old, &sess(json!({}))), "a home with projects that never saw setup is not interrupted");
        let mut begun = old; begun.settings.insert("onboard.step".into(), "tools".into());
        assert!(due(&begun, &sess(json!({}))), "one where it began resumes at launch");
        assert!(!due(&st(&[("onboard.done", "1")]), &sess(json!({}))));
        assert!(due(&st(&[("onboard.done", "1")]), &sess(json!({"@ob.open": "1"}))), "Settings reopens a finished setup");
        assert!(!due(&st(&[]), &sess(json!({"@ob.closed": "1"}))));
    }
    #[test] fn bots_ends_setup_and_settings_runs_it_again_from_the_start() {
        let (s0, i) = (with_project(cst(claude(), &[])), info("linux"));
        let p = at(&s0, "bots", &i, &desk()); assert_eq!((p["next"].clone(), p["bots"].as_array().unwrap().len()), (json!("Create bot"), 4));
        assert_eq!((s(&p, "body"), &p["manage"]), ("", &Value::Null), "no line under the title, and no bot to open yet");
        for a in ["ob-next", "ob-uber-open"] {
            let o = press(&s0, json!({"@ob.step": "bots", "@f.obubername": "Cody"}), a, "").unwrap(); assert_eq!(setting_of(&o, "onboard.done").as_deref(), Some("1")); assert!(ended(a, &o.patch));
            assert_eq!(sent(&o, "bots.create")[0]["name"], "Cody");
        }
        let n = press(&s0, json!({"@ob.step": "setup"}), "ob-next", "").unwrap(); assert!(!ended("ob-next", &n.patch), "a step on is not the end");
        let fin = cst(blank(), &[("onboard.done", "1")]);
        assert_eq!(settings_rows(&fin, &sess(json!({})), &i, &desk(), "/h")[0]["buttons"][0]["label"], "Run setup again");
        let r = press(&fin, json!({}), "ob-open", "start").unwrap();
        assert_eq!(r.patch["drafts"]["@ob.open"], "1"); assert_eq!(r.patch["drafts"]["@ob.step"], "setup"); assert_eq!(r.patch["open"]["settings"], false);
        assert_eq!(sent(&r, "onboard.check").len(), 1, "a rerun detects what is done again");
        assert_eq!(press(&fin, json!({"@ob.open": "1"}), "ob-skip", "").unwrap().patch["drafts"]["@ob.closed"], "1", "a home already set up can always close a rerun");
        assert_eq!(land(&cst(blank(), &[])), None, "no thread, nowhere to land");
    }
    /// Each press that ends setup closes it in its own answer; the row in the sidebar does not come up while the save is under way; without the mark (the
    /// save was refused, or the hub started again before it) setup is there again.
    #[test] fn a_press_that_ends_setup_closes_it_before_the_save_is_through() {
        let s0 = with_project(cst(claude(), &[("onboard.step", "bots")]));
        for (a, d) in [("ob-skip-bot", json!({"@ob.step": "bots"})), ("ob-next", json!({"@ob.step": "bots", "@f.obubername": "Cody"})), ("ob-end", json!({"@ob.step": "bots", "@ob.open": "1"}))] {
            assert!(due(&s0, &sess(d.clone())), "{a}");
            let o = press(&s0, d.clone(), a, "").unwrap(); assert!(ended(a, &o.patch), "{a}");
            let mut after = d; for (k, v) in o.patch["drafts"].as_object().unwrap() { after[k] = v.clone(); }
            assert!(!due(&s0, &sess(after.clone())) && resume(&s0, &sess(after.clone())).is_null(), "{a}: closed, and nothing in the sidebar");
            let saves = o.cmds.iter().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).find(|v| v["p"]["key"] == "onboard.done").unwrap();
            assert_eq!(after["@ob.leaving"], saves["id"].to_string(), "{a}: it names the request that saves");
            after.as_object_mut().unwrap().remove("@ob.leaving");
            assert!(due(&s0, &sess(after.clone())), "{a}: not saved, setup is back");
            let mut s1 = with_project(cst(claude(), &[("onboard.step", "bots")])); s1.settings.insert("onboard.done".into(), "1".into());
            assert!(!due(&s1, &sess(after.clone())) && resume(&s1, &sess(after)).is_null(), "{a}: saved");
        }
        let o = press(&s0, json!({"@ob.leaving": "9"}), "ob-open", "start").unwrap(); let mut d = o.patch["drafts"].clone(); d["@ob.leaving"] = json!("9");
        assert!(due(&s0, &sess(d)), "opened again from Settings meanwhile");
    }
    #[test] fn the_first_bots_cat_takes_a_colour_and_is_made_with_it() {
        let (s0, i) = (with_project(cst(claude(), &[])), info("linux")); let sep = '\u{1f}';
        let p = at(&s0, "bots", &i, &desk());
        assert_eq!((s(&p["cat"], "act"), s(&p["cat"], "color"), s(&p["cat"], "blank"), p["cat"]["look"].is_null()), ("ob-uber", "", "Assistant", true));
        assert_eq!(p["cat"]["presets"].as_array().unwrap().len(), crate::bots::cat::PRESETS.len(), "the bots' own colours");
        let mint = press(&s0, json!({"@ob.step": "bots"}), "ob-uber", &format!("color{sep}#6fd3a0")).unwrap();
        assert_eq!(mint.patch["drafts"]["@ob.uber.color"], "#6fd3a0"); assert!(mint.cmds.is_empty() && !ended("ob-uber", &mint.patch), "a colour is only a draft");
        let d = json!({"@ob.step": "bots", "@ob.uber.color": "#6fd3a0", "@ob.uber.look": "7"});
        assert_eq!((s(&at_with(&s0, d.clone(), &i)["cat"], "color"), &at_with(&s0, d.clone(), &i)["cat"]["look"]), ("#6fd3a0", &json!(7)), "the page shows it");
        let o = press(&s0, d, "ob-next", "").unwrap();
        assert_eq!(sent(&o, "bots.create"), [json!({"name": "Assistant", "uber": true, "color": "#6fd3a0", "look": 7})]);
        assert!(o.patch["drafts"]["@ob.uber.color"].is_null() && o.patch["drafts"].as_object().unwrap().contains_key("@ob.uber.color"), "and the draft is let go");
        let bad = press(&s0, json!({"@ob.step": "bots", "@f.obubercustom": "mauve"}), "ob-uber", "custom").unwrap(); assert_eq!(bad.patch["drafts"]["@ob.uber.err"], "Type a colour like #6fb3f2.");
        let own = press(&s0, json!({"@ob.step": "bots", "@ob.uber.color": "#6fd3a0"}), "ob-uber", &format!("color{sep}")).unwrap(); assert_eq!(own.patch["drafts"]["@ob.uber.color"], "");
        // one that is there: opened as it is, changed only by what was picked
        let mut have = s0; have.settings.insert("uber.bot".into(), "b1".into());
        have.bots_nav.insert("b1".into(), crate::state::BotNav { name: "Bub".into(), color: "#f2a65a".into(), look: 3, ..Default::default() });
        let p = at(&have, "bots", &i, &desk()); assert_eq!((s(&p, "next"), s(&p, "skip"), s(&p["manage"], "label"), s(&p["cat"], "color")), ("Open my project", "", "Open my bot", "#f2a65a"));
        let o = press(&have, json!({"@ob.step": "bots"}), "ob-next", "").unwrap(); assert!(sent(&o, "bots.create").is_empty() && sent(&o, "bots.edit").is_empty());
        let o = press(&have, json!({"@ob.step": "bots", "@ob.uber.color": "#6fd3a0"}), "ob-next", "").unwrap();
        assert_eq!(sent(&o, "bots.edit"), [json!({"bot": "b1", "name": "Bub", "color": "#6fd3a0", "look": 3})]);
    }
    #[test] fn setup_ends_without_a_bot_when_the_step_is_skipped() {
        let (s0, i) = (with_project(cst(claude(), &[])), info("linux"));
        let p = at(&s0, "bots", &i, &desk()); assert_eq!((s(&p, "skip"), s(&p, "skip_action")), ("Skip for now", "ob-skip-bot"));
        // what was typed does not matter, nor would a name that cannot be a bot's
        let o = press(&s0, json!({"@ob.step": "bots", "@f.obubername": "not a name!"}), "ob-skip-bot", "").unwrap();
        assert!(ended("ob-skip-bot", &o.patch)); assert_eq!(setting_of(&o, "onboard.done").as_deref(), Some("1")); assert_eq!(setting_of(&o, "onboard.skipped").as_deref(), Some("bots"));
        assert!(sent(&o, "bots.create").is_empty(), "and no bot is made");
        assert_eq!(press(&with_project(cst(blank(), &[])), json!({"@ob.step": "bots"}), "ob-skip-bot", "").unwrap().cmds.len(), 0, "not past the gate");
    }
    #[test] fn usage_off_writes_the_real_choice() {
        let (s0, i) = (cst(blank(), &[]), info("linux"));
        let o = act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "ob-usage", "off").unwrap(); assert_eq!(setting_of(&o, "telemetry.share").as_deref(), Some("off"));
        assert_eq!(extra_of(&at(&cst(blank(), &[("onboard.usage", "on")]), "setup", &i, &desk()), "Share anonymous usage")["buttons"][0]["on"], true);
    }

    #[test] fn use_existing_kicad_cancels_running_download_opens_inline_picker_and_gives_feedback() {
        let mut i = info("windows");
        i["kicad.install"] = json!(json!({"state": "running", "version": "10.99.0-bp.17.3", "phase": "download", "done": 50, "total": 100}).to_string());
        let s0 = cst(blank(), &[]);
        // Clicking "Use a KiCad I already have" while downloading immediately sends kicad.install.cancel and opens the inline picker.
        let o = act(&s0, "h", &sess(json!({})), &i, &desk(), r"C:\Users\ann", "ob-kicad-locate", "").unwrap();
        assert_eq!(sent(&o, "kicad.install.cancel").len(), 1);
        assert_eq!(o.patch["drafts"]["@ob.kicadlocate"], "1");
        // Explicit Cancel sends kicad.install.cancel without opening the picker.
        let oc = act(&s0, "h", &sess(json!({})), &i, &desk(), r"C:\Users\ann", "ob-kicad-cancel", "").unwrap();
        assert_eq!(sent(&oc, "kicad.install.cancel").len(), 1);
        // Submitting a quoted Windows path strips quotes, cancels any active download, sets kicad.path, and checks it.
        let o_set = act(&s0, "h", &sess(json!({"@f.obkicad": r#""C:\Program Files\KiCad\10.0""#})), &i, &desk(), r"C:\Users\ann", "ob-kicad", "").unwrap();
        assert_eq!(sent(&o_set, "kicad.install.cancel").len(), 1);
        assert_eq!(setting_of(&o_set, "kicad.path").as_deref(), Some(r"C:\Program Files\KiCad\10.0"));
        assert_eq!(sent(&o_set, "onboard.check"), [json!({"kicad": r"C:\Program Files\KiCad\10.0"})]);
        // Inline picker displays Windows hint when open, warning when path failed, and clear stock KiCad feedback when 10.0.9 is selected.
        let p_open = at_with(&s0, json!({"@ob.kicadlocate": "1"}), &info("windows"));
        assert!(s(&p_open["kicad_locate"], "note").contains(r"C:\Program Files\KiCad\10.0"));
        let mut bad_c = blank(); bad_c["kicad"] = json!({"path": r"C:\Bad\KiCad", "runs": false, "why": "not found"});
        let p_bad = at_with(&cst(bad_c, &[("kicad.path", r"C:\Bad\KiCad")]), json!({"@ob.kicadlocate": "1"}), &info("windows"));
        assert_eq!(p_bad["kicad_locate"]["tone"], "warn");
        assert!(s(&p_bad["kicad_locate"], "note").contains("Could not run KiCad"));
        let mut i_stock = info("windows");
        i_stock["kicad.status"] = json!("stock");
        i_stock["kicad.version"] = json!("10.0.9");
        i_stock["kicad.cli"] = json!(r"C:\Program Files\KiCad\10.0\bin\kicad-cli.exe");
        let p_stock = at_with(&cst(blank(), &[("kicad.path", r"C:\Program Files\KiCad\10.0")]), json!({"@ob.kicadlocate": "1"}), &i_stock);
        assert!(p_stock["kicad_locate"]["tone"].is_null());
        let note = s(&p_stock["kicad_locate"], "note");
        assert!(note.contains("stock KiCad 10.0.9") && note.contains("10.99.0-bp.*") && !note.to_lowercase().contains("too old"), "{note}");
        assert_eq!(p_stock["kicad_locate"]["buttons"][1]["label"], "Done");
        // Invalid custom path still warns even when runtime discovery falls back to another installed KiCad.
        let mut bad_with_fallback = blank();
        bad_with_fallback["kicad"] = json!({"path": r"C:\Missing\KiCad", "runs": false, "why": "not found"});
        let p_fb = at_with(&cst(bad_with_fallback, &[("kicad.path", r"C:\Missing\KiCad")]), json!({"@ob.kicadlocate": "1"}), &i_stock);
        assert_eq!(p_fb["kicad_locate"]["tone"], "warn");
        assert!(s(&p_fb["kicad_locate"], "note").contains("Could not run KiCad at C:\\Missing\\KiCad"));
        assert!(s(&p_fb["kicad_locate"], "note").contains(r"Using C:\Program Files\KiCad\10.0\bin\kicad-cli.exe instead."));
        assert_eq!(p_fb["kicad_locate"]["buttons"][1]["label"], "Close");
        // Closing clears the inline picker draft.
        let o_close = act(&s0, "h", &sess(json!({"@ob.kicadlocate": "1"})), &i_stock, &desk(), r"C:\Users\ann", "ob-kicad-locate-close", "").unwrap();
        assert_eq!(o_close.patch["drafts"]["@ob.kicadlocate"], "");
    }

}
