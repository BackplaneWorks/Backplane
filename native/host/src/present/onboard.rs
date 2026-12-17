//! The first-run setup on a computer: three steps (Welcome, Agents & tools, Start building). Phones have none:
//! they pair and open the uberbot (docs/ALWAYS-ON.md, D9). Pure: `view` turns the state, the
//! session and the hub's info into what a client draws, `act` turns a press into a session patch and hub requests. Nothing here runs a program;
//! `settings/onboard.rs` runs the checks and keeps them in the setting `onboard.checks`, so a result redraws every client and outlives a restart.
//!
//! What lasts is in settings, so a step skipped on one client is skipped on all: `onboard.step` (the step reached), `onboard.skipped` and
//! `onboard.seen` (comma lists of step ids), `onboard.done` ("1": finished or ended). A view keeps `@ob.step` (the step on screen), `@ob.closed`
//! ("1": Finish later, until the next launch) and `@ob.open` ("1": asked for from Settings) in its drafts.
//!
//! Every word a person reads is in this file, and the test `every_word_follows_unslop` checks them against the rules of the unslop skill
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
    if drive || root.starts_with("\\\\") { root.replace('/', "\\") } else { root.to_string() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark { Done, Skipped, Todo }
impl Mark { pub fn word(self) -> &'static str { match self { Mark::Done => "done", Mark::Skipped => "skipped", Mark::Todo => "todo" } } }

/// One step as drawn. `task`: it has something to finish, so Next reads Skip step until it is done. `accept`: Next takes what is preselected
/// (step 4's Stay on this computer), so it reads Next. `group` is drawn above the step in the rail when it changes; six steps need none.
pub struct Step { pub id: &'static str, pub rail_title: &'static str, pub group: &'static str, pub title: String, pub body: String, pub rows: Vec<Value>, pub choice_cards: Vec<Value>, pub enterprise_form: Value, pub choices: Vec<Value>, pub panel: String, pub done: bool, pub task: bool, pub accept: bool }

/// The steps' ids in order. Ids of earlier setups (welcome, cloud, agents, tools, uber, alwayson, project, done, etc.)
/// map cleanly to the matching step via `map_step_id` so interrupted setups resume seamlessly.
pub const STEPS: &[&str] = &["welcome", "setup", "start"];

/// Maps both current and legacy step ids to the active 3-step ids.
pub fn map_step_id(id: &str) -> &'static str {
    match id {
        "welcome" | "cloud" => "welcome",
        "setup" | "agents" | "tools" => "setup",
        "start" | "uber" | "alwayson" | "project" | "done" => "start",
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
pub fn choice(label: &str, action: &str, value: &str) -> Value { json!({"label": label, "action": action, "value": value}) }

/// Everything setup says or looks for that differs by system. A new system is one more entry in `PLATFORMS`: the steps read only this, and the tests walk the list.
pub struct Platform {
    /// The hub's `os`.
    pub id: &'static str, pub name: &'static str,
    /// The Installed step's words, and what to do when the terminal command is not on PATH.
    pub installed: &'static str, pub path_fix: &'static str,
    /// The command that opens Backplane from a terminal.
    pub launcher: &'static str,
    /// How to install each CAD tool: where it applies, the command.
    pub kicad: &'static [(&'static str, &'static str)], pub freecad: &'static [(&'static str, &'static str)],
    /// Where the checks look, after PATH: kicad-cli's names and folders, FreeCAD's console names.
    pub kicad_names: &'static [&'static str], pub kicad_places: &'static [&'static str], pub freecad_names: &'static [&'static str],
}
pub const PLATFORMS: &[Platform] = &[
    Platform { id: "linux", name: "Linux",
        installed: "The installer puts Backplane in ~/.local/share/backplane, links the backplane command into ~/.local/bin and adds Backplane to your applications menu. Closing the window leaves the hub running, so agents finish their work.",
        path_fix: "Add ~/.local/bin to your PATH to run backplane from a terminal.", launcher: "backplane",
        kicad: &[("Debian and Ubuntu", "sudo apt install kicad"), ("Fedora", "sudo dnf install kicad"), ("Arch", "sudo pacman -S kicad")],
        freecad: &[("Debian and Ubuntu", "sudo apt install freecad"), ("Fedora", "sudo dnf install freecad"), ("Arch", "sudo pacman -S freecad")],
        kicad_names: &["kicad-cli"], kicad_places: &["/usr/bin/kicad-cli", "/usr/local/bin/kicad-cli"], freecad_names: &["freecadcmd", "FreeCADCmd"] },
    Platform { id: "darwin", name: "macOS",
        installed: "The app is in Applications, or in the folder where you unpacked it. macOS builds are not notarized yet, so macOS asks you to approve the app once. If it refused to open, use Open Anyway in System Settings, Privacy and Security. Closing the window leaves the hub running, so agents finish their work.",
        path_fix: "Add ~/.local/bin to your PATH to run backplane from a terminal.", launcher: "backplane",
        kicad: &[("Homebrew", "brew install --cask kicad")], freecad: &[("Homebrew", "brew install --cask freecad")],
        kicad_names: &["kicad-cli"], kicad_places: &["/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli"], freecad_names: &["freecadcmd", "FreeCADCmd"] },
    Platform { id: "windows", name: "Windows",
        installed: "Backplane is installed in your user folder, under AppData, Local, Backplane. Its guard keeps it updated and brings the hub back if it stops. The Start menu opens it. Closing the window leaves the hub running, so agents finish their work. Windows may ask for permission once when a tool's own installer starts.",
        path_fix: "Backplane is not on your PATH. Open it from its folder or the Start menu.", launcher: "backplane.exe",
        kicad: &[("winget", "winget install --id KiCad.KiCad -e")], freecad: &[("winget", "winget install --id FreeCAD.FreeCAD -e")],
        kicad_names: &["kicad-cli.exe"], kicad_places: &["C:\\Program Files\\KiCad\\10.0\\bin\\kicad-cli.exe", "C:\\Program Files\\KiCad\\9.0\\bin\\kicad-cli.exe"], freecad_names: &["FreeCADCmd.exe", "freecadcmd.exe"] },
];
/// The entry for this hub's system; one with no entry yet reads the first.
pub fn platform(os: &str) -> &'static Platform { PLATFORMS.iter().find(|p| p.id == os).unwrap_or(&PLATFORMS[0]) }

/// An agent the setup looks for: how to install it per system (a system with no line follows the guide), where to read more, and how it signs in.
pub struct Agent { pub id: &'static str, pub name: &'static str, pub install: &'static [(&'static str, &'static str)], pub guide: &'static str, pub sign_in: &'static str }
pub const AGENTS: &[Agent] = &[
    Agent { id: "claude", name: "Claude Code", install: &[("linux", "curl -fsSL https://claude.ai/install.sh | bash"), ("darwin", "curl -fsSL https://claude.ai/install.sh | bash"), ("windows", "irm https://claude.ai/install.ps1 | iex")], guide: "https://code.claude.com/docs/en/setup", sign_in: "" },
    Agent { id: "codex", name: "Codex", install: &[], guide: "https://developers.openai.com/codex/cli", sign_in: "" },
    Agent { id: "agy", name: "Antigravity", install: &[("linux", "curl -fsSL https://antigravity.google/cli/install.sh | bash"), ("darwin", "curl -fsSL https://antigravity.google/cli/install.sh | bash"), ("windows", "irm https://antigravity.google/cli/install.ps1 | iex")], guide: "https://antigravity.google", sign_in: "agy, then sign in" },
    Agent { id: "grok", name: "Grok Build", install: &[("linux", "curl -fsSL https://x.ai/cli/install.sh | bash"), ("darwin", "curl -fsSL https://x.ai/cli/install.sh | bash"), ("windows", "irm https://x.ai/cli/install.ps1 | iex")], guide: "https://x.ai/cli", sign_in: "grok login" },
    Agent { id: "muse", name: "Muse Code", install: &[], guide: "https://dev.meta.ai/docs/muse-code/auth", sign_in: "muse login" },
    Agent { id: "opencode", name: "OpenCode", install: &[], guide: "https://opencode.ai", sign_in: "opencode auth login" },
    Agent { id: "pi", name: "Pi", install: &[], guide: "https://pi.dev", sign_in: "pi, then /login" },
    Agent { id: "omp", name: "Oh My Pi", install: &[], guide: "https://github.com/can1357/oh-my-pi", sign_in: "omp, then /login" },
];
fn install_cmd<'a>(a: &'a Agent, os: &str) -> &'a str { a.install.iter().find(|(p, _)| *p == os).map_or("", |(_, c)| *c) }

/// The agents setup lists first; the rest are under More agents.
pub const MAIN_AGENTS: usize = 4;

/// What the checks found, and the state's own answers (step 4's rows read it too: present/onboard_alwayson.rs).
pub struct Facts<'a> { pub st: &'a State, pub info: &'a Value, pub os: String, pub home: String, pub listen: String, pub exe: String, pub on_path: String, pub checks: Value, pub checked: bool, pub tailscale: String, pub peers: usize, pub devices: usize, pub version: String, pub machines: Value, pub installs: Value, pub arch: String, pub update: String }
impl<'a> Facts<'a> {
    pub fn of(st: &'a State, info: &'a Value) -> Facts<'a> {
        let checks: Value = st.settings.get("onboard.checks").and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
        let tailscale = { let t = s(&checks, "tailscale"); if t.is_empty() { s(info, "tailscale").to_string() } else { t.to_string() } };
        let peers = st.settings_prefix("peer.own.").count();
        Facts { st, info, os: { let o = s(info, "os"); if o.is_empty() { "linux".into() } else { o.to_string() } }, home: s(info, "home").into(), listen: s(info, "listen").into(), exe: s(&checks, "exe").into(), on_path: s(&checks, "onPath").into(),
            checked: checks.is_object(), tailscale, peers, devices: checks["devices"].as_u64().unwrap_or(0) as usize, version: super::settings::version().to_string(), machines: info["machines"].clone(), installs: serde_json::from_str(s(info, "onboard.installs")).unwrap_or(Value::Null), arch: s(info, "arch").into(), update: s(info, "update").into(), checks }
    }
    /// The rows for a tool that lives outside Backplane: its Install button (or page), how an install is going, and a retry. `tools_install::plan` decides.
    pub fn install_rows(&self, tool: &str, label: &str) -> Vec<Value> {
        use crate::settings::tools_install::{plan, Plan};
        let st = &self.installs[tool];
        let page = |p: &Option<Plan>| match p { Some(Plan::Link(u)) => Some(link("Download", u)), _ => None };
        let p = plan(tool, &self.os, &self.arch, self.checks["winget"] == true, self.checks["node"] == true);
        match (s(st, "state"), &p) {
            ("running", _) => { let mut r = row(&format!("Installing {label}"), if s(st, "note").is_empty() { "Starting." } else { s(st, "note") }, vec![]); if let Some(b) = st["progress"].as_f64() { r["progress"] = json!(b); } vec![r] }
            ("failed", _) => { let mut b = vec![btn("Try again", "ob-install", tool, true)]; b.extend(page(&p)); let mut r = row(&format!("{label} did not install"), &format!("{}.", s(st, "note").trim_end_matches('.')), b); r["tone"] = json!("warn"); vec![r] }
            (_, Some(Plan::Winget(_))) => vec![row(&format!("Install {label}"), "Installs with winget. Windows may ask for permission once.", vec![btn("Install", "ob-install", tool, true)])],
            (_, Some(Plan::Direct(p))) => vec![row(&format!("Install {label}"), &format!("Downloads {} {}'s Windows installer, checks it and installs it for this Windows user. No administrator password.", p.name, p.version), vec![btn("Install", "ob-install", tool, true)])],
            (_, Some(Plan::Sh(..))) | (_, Some(Plan::Ps(_))) | (_, Some(Plan::Run(..))) => vec![row(&format!("Install {label}"), &crate::settings::tools_install::install_notice(tool, &self.os), vec![btn("Install", "ob-install", tool, true)])],
            (_, Some(Plan::Link(u))) => vec![row(&format!("Get {label}"), "Opens its download page.", vec![link("Download", u)])],
            (_, None) => vec![],
        }
    }
    pub fn agent(&self, id: &str) -> &Value { &self.checks["agents"][id] }
    pub fn found(&self, id: &str) -> bool { !s(self.agent(id), "path").is_empty() }
    pub fn accounts(&self, id: &str) -> Vec<String> { self.checks["accounts"][id].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect() }
    pub fn signed(&self, id: &str) -> bool { s(self.agent(id), "signed") == "yes" || !self.accounts(id).is_empty() }
    pub fn runs(&self, tool: &str) -> bool { self.checks[tool]["runs"].as_bool().unwrap_or(false) }
    pub fn projects(&self) -> Vec<&crate::state::Project> { self.st.projects.values().filter(|p| !p.removed).collect() }
    pub fn threads_in(&self, project: &str) -> usize { self.st.threads.values().filter(|t| !t.deleted && t.project == project).count() }
    /// The threads a first message started (project.start names them `home-<msg>`): the project's own empty first thread is not one.
    pub fn started(&self) -> usize { self.st.threads.iter().filter(|(id, t)| id.starts_with("home-") && !t.deleted && self.st.projects.get(&t.project).map_or(false, |p| !p.removed)).count() }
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

fn welcome(f: &Facts, session: &Value, c: &Client) -> Step {
    let mut step = super::onboard_cloud::step(f, session);
    let mut folder = row("Data folder", &format!("{}. Threads, settings, and keys live here.", f.home), vec![]);
    if c.launcher { folder["buttons"] = json!([btn("Choose another", "ob-home", "", false)]); }
    let mut rows = vec![folder, usage_row(f)];
    if let Some(v) = import_info(f.info) {
        let from = s(&v, "from");
        rows.push(row("Backplane 0.14", &if from.is_empty() { "Your 0.14 data was copied into this hub.".to_string() } else { format!("0.14 data found at {from}. Read-only import available.") }, vec![]));
        rows.extend(import_rows(f.info));
    }
    step.rows = rows;
    step
}

/// The anonymous-usage switch, one row: On is preselected, and finishing setup with it on is the choice (docs/telemetry.md).
fn usage_row(f: &Facts) -> Value {
    let off = crate::settings::telemetry::off(set(f.st, "telemetry.share"), set(f.st, "telemetry.usage.asked"), set(f.st, "onboard.usage"));
    row("Share anonymous usage", USAGE_NOTE, vec![btn("On", "ob-usage", "on", !off), btn("Off", "ob-usage", "off", off)])
}
/// What the telemetry step says is sent, concisely.
pub const USAGE_NOTE: &str = "Anonymous usage counts only. Never conversations, code, or keys. Change in Settings → Privacy.";

// ---- the 0.14 import (import014/mod.rs does it; these are its words) ----

/// The import as the hub info `import.v014` tells it. None: no 0.14 home on this computer and nothing imported.
pub fn import_info(info: &Value) -> Option<Value> { info["import.v014"].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()).filter(|v| v["state"].is_string() && v["state"] != "none") }
fn num(v: &Value, k: &str) -> u64 { v[k].as_u64().unwrap_or(0) }
fn many(n: u64, one: &str, more: &str) -> String { format!("{} {}", thousands(n), if n == 1 { one } else { more }) }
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
fn thousands(n: u64) -> String { let s = n.to_string(); let mut o = String::new(); for (i, c) in s.chars().enumerate() { if i > 0 && (s.len() - i) % 3 == 0 { o.push(',') } o.push(c) } o }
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
            if v["phase"] == "writing" { lines.push(format!("{} of {} projects \u{b7} {} of {} threads \u{b7} {} of {} events", thousands(p[0].as_u64().unwrap_or(0)), thousands(p[1].as_u64().unwrap_or(0)), thousands(t[0].as_u64().unwrap_or(0)), thousands(t[1].as_u64().unwrap_or(0)), thousands(num(&v, "done")), thousands(num(&v, "total")))); }
            else if v["phase"] == "reading" && num(&v, "total") > 0 { lines.push(format!("{} of {} MB read", num(&v, "done") >> 20, num(&v, "total") >> 20)); }
            else if v["phase"] == "copying" { lines.push(format!("{} files copied", thousands(num(&v, "done")))); }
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
        (_, Some(Plan::Sh(..))) | (_, Some(Plan::Ps(_))) if matches!(tool, "claude" | "grok" | "opencode" | "codex") => ("Not installed.".to_string(), vec![btn("Install", "ob-install", tool, true)], false),
        (_, Some(Plan::Winget(_))) | (_, Some(Plan::Sh(..))) | (_, Some(Plan::Ps(_))) | (_, Some(Plan::Direct(_))) | (_, Some(Plan::Run(..))) => (String::new(), vec![btn("Install", "ob-install", tool, true)], false),
        (_, Some(Plan::Link(u))) => (String::new(), vec![link("Download", u)], false),
        (_, None) => (String::new(), fallback(), false),
    }
}

/// How an agent stands on this computer, from the checks. `Ready`: installed and its sign-in found. `SignIn`: installed, and it said it is
/// signed out. `Unsure`: installed, and nothing says whether it is signed in (it has no status command and no sign-in store, or its store
/// is empty while a key in the environment may sign it in). `Update`: installed, older than Backplane supports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AgentState { Checking, Missing, Update, Ready, SignIn, Unsure }
pub fn agent_state(f: &Facts, a: &Agent) -> AgentState {
    if !f.checked { return AgentState::Checking }
    if !f.found(a.id) { return AgentState::Missing }
    if f.agent(a.id)["support"]["state"] == "old" { return AgentState::Update }
    match a.id {
        "claude" | "codex" => if f.signed(a.id) { AgentState::Ready } else { AgentState::SignIn },
        _ => match s(f.agent(a.id), "signed") { "yes" => AgentState::Ready, "no" => AgentState::SignIn, _ => AgentState::Unsure },
    }
}

/// One agent's row: Install, Connect, or who it is connected as. Its `mark` is the tick every client draws before the name: "done" for an
/// agent that is ready, "todo" for one that still needs an install, an update or a sign-in.
fn agent_row(f: &Facts, a: &Agent) -> Value {
    let mut r = agent_row_words(f, a);
    r["mark"] = json!(if agent_state(f, a) == AgentState::Ready { "done" } else { "todo" });
    r
}
fn agent_row_words(f: &Facts, a: &Agent) -> Value {
    let c = f.agent(a.id);
    if !f.checked { return row(a.name, looking(f), vec![]) }
    if !f.found(a.id) {
        let (note, b, bad) = install_btns(f, a.id, a.guide);
        let r = row(a.name, if note.is_empty() { "Not installed." } else { &note }, b);
        return if bad { warn(r) } else { r }
    }
    let ver = s(c, "version");
    let sup = &c["support"]; // settings/agent_versions.rs: older than Backplane supports is an Update, never "not installed"
    if sup["state"] == "old" {
        let key = format!("update:{}", a.id); let st = &f.installs[key.as_str()];
        let (note, b, bad) = match s(st, "state") {
            "running" => (format!("Updating. {}", if s(st, "note").is_empty() { "Starting." } else { s(st, "note") }), vec![], false),
            "failed" => (format!("The update did not finish: {}.", s(st, "note").trim_end_matches('.')), vec![btn("Try again", "ob-install", &key, true)], true),
            _ => (format!("Version {}: update needed, Backplane needs {} or newer.", s(sup, "version"), s(sup, "min")), vec![btn("Update", "ob-install", &key, true)], true),
        };
        let r = row(a.name, &note, b); return if bad { warn(r) } else { r }
    }
    let at = if ver.is_empty() { "Installed.".to_string() } else if sup["state"] == "newer" { format!("Version {ver} (newer than tested {}).", s(sup, "tested")) } else { format!("Version {ver}.") };
    let names = f.accounts(a.id);
    match a.id {
        "claude" | "codex" if f.signed(a.id) => {
            let who = if !s(c, "who").is_empty() { s(c, "who").to_string() } else { names.join(", ") };
            // one account is all setup needs: another, named one is added in Settings › Accounts
            row(a.name, &if who.is_empty() { format!("{at} Connected.") } else { format!("{at} Connected as {who}.") }, vec![])
        }
        "claude" | "codex" => row(a.name, &format!("{at} Not connected."), vec![btn("Connect", "ob-connect", a.id, true)]),
        // a sign-in the CLI itself reported (Antigravity) or keeps in its store (Grok, Muse, OpenCode, Pi: settings/onboard.rs `store_file`)
        _ if s(c, "signed") == "yes" => row(a.name, &format!("{at} Connected."), vec![]),
        "agy" if s(c, "signed") == "no" => row(a.name, &format!("{at} Not signed in. Run {} in a terminal to sign in.", a.sign_in.split(',').next().unwrap_or(a.sign_in)), vec![copy(a.sign_in.split(',').next().unwrap_or(a.sign_in))]),
        // no sign-in found: it signs in with its own command, and a key in its environment would not show here
        // Antigravity's sign_in already says "then sign in" ("run agy, then sign in in a terminal"): the hint names only its command
        _ => { let cmd = a.sign_in.split(',').next().unwrap_or(a.sign_in);
            row(a.name, &format!("{at} If it is not signed in yet, run {} in a terminal.", if a.id == "agy" { cmd } else { a.sign_in }), vec![copy(cmd)]) }
    }
}

/// Whether at least one coding agent can run a task on this machine: Claude or Codex signed in, or another one installed that did not say
/// it is signed out (one Backplane cannot ask counts, as before: its first turn says so if it is not).
fn has_ready_agent(f: &Facts) -> bool {
    f.signed("claude") || f.signed("codex") || AGENTS[2..].iter().any(|a| f.found(a.id) && s(f.agent(a.id), "signed") != "no")
}

/// The agents found on this computer, in the order the step lists them: the ready ones first, then the ones to sign in or update, then
/// the ones whose sign-in nothing tells; within each as `AGENTS` has them.
pub fn found_agents(f: &Facts) -> Vec<&'static Agent> {
    let rank = |a: &Agent| match agent_state(f, a) { AgentState::Ready => Some(0), AgentState::SignIn | AgentState::Update => Some(1), AgentState::Unsure => Some(2), AgentState::Missing | AgentState::Checking => None };
    let mut v: Vec<(u8, &'static Agent)> = AGENTS.iter().filter_map(|a| rank(a).map(|r| (r, a))).collect();
    v.sort_by_key(|(r, _)| *r);
    v.into_iter().map(|(_, a)| a).collect()
}
/// The line over the agents found here: what the ticks mean, or that none is ready yet.
pub const FOUND_READY: &str = "Found on this computer. A tick marks an agent that is ready for tasks.";
pub const FOUND_TODO: &str = "Found on this computer. None is ready yet: finish one below.";

/// The Agents step's word on spending: a per-task budget is optional and off (unlimited) until set in Settings.
pub const SPEND_NOTE: &str = "Off by default. Set a per-task budget in Settings → Threads and git.";

/// Where Backplane KiCad's releases are: the fallback when the install cannot run here.
pub const KICAD_RELEASES: &str = "https://github.com/BackplaneWorks/Backplane_KiCad/releases";
pub const APK_RELEASES: &str = "https://github.com/BackplaneWorks/Backplane/releases/latest";
pub const IOS_GUIDE: &str = "https://github.com/BackplaneWorks/Backplane/blob/main/docs/install.md#phones";
pub const KICAD_STOCK: &str = "https://www.kicad.org/download/";

/// The KiCad row for a computer with this package (None: none is published for it). What happens is `install::decide`'s; the hub starts the
/// `Auto` install itself (`settings/onboard.rs`), this only says how it goes: progress from info `kicad.install`, status and version from the checks.
fn kicad_row(f: &Facts, pkg: Option<&crate::files::kicad::install::Package>) -> (Value, bool) {
    use crate::files::kicad::install::{decide, Action};
    let i = |k: &str| s(f.info, k);
    let (status, version) = (i("kicad.status"), i("kicad.version"));
    let prog: Value = serde_json::from_str(i("kicad.install")).unwrap_or_default();
    let (pstate, note) = (s(&prog, "state"), s(&prog, "note"));
    let action = decide(pkg, status, version, pstate);
    let done = f.runs("kicad") || matches!(status, "ok" | "stock" | "old");
    let v = |v: &str| if v.is_empty() { String::new() } else { format!(" {v}") };
    let found = if !i("kicad.cli").is_empty() { format!("{}{} at {}.", if status == "stock" { "Stock KiCad" } else { "KiCad" }, v(version), i("kicad.cli")) }
        else if f.runs("kicad") { format!("KiCad{} at {}.", v(s(&f.checks["kicad"], "version")), s(&f.checks["kicad"], "path")) }
        else if !s(&f.checks["kicad"], "path").is_empty() { format!("Found at {}, but it does not run: {}.", s(&f.checks["kicad"], "path"), s(&f.checks["kicad"], "why")) }
        else { String::new() };
    let rel = link("Releases", KICAD_RELEASES);
    // a row whose one button is the thing to press: the releases page is a quiet link under it, never a second button beside it
    let yourself = |mut r: Value| { r["sublink"] = json!({"label": "Download it yourself", "action": "open-url", "value": KICAD_RELEASES}); r };
    let r = match action {
        Action::Nothing => row("KiCad", &format!("KiCad{} · installed", v(version)), vec![]),
        Action::Wait if pstate == "running" => installing_row(&prog, v(s(&prog, "version")), note),
        Action::Wait => row("KiCad", looking(f), vec![rel]),
        // setup starts it once by itself (settings/onboard.rs, `onboard.kicad.auto`); when that once has passed and nothing runs (a hub stopped
        // mid-download, or a try that never started) the row offers the press, and says how far an earlier download got: never a
        // "Downloading" that nothing does (the Windows bare run sat on one for 12 minutes)
        Action::Auto if pkg.map_or(false, |p| set(f.st, "onboard.kicad.auto") == p.version) && !crate::files::kicad::install::running() => {
            let p = pkg.expect("checked");
            let kept = crate::files::kicad::install::partial_bytes(std::path::Path::new(&f.home), p);
            if kept > 0 { yourself(row("KiCad", &format!("The download of Backplane KiCad {} stopped at {} MB. It continues from there.", p.version, kept >> 20), vec![btn("Continue the download", "ob-kicad-install", "", true)])) }
            else { yourself(row("KiCad", &format!("Not found. Backplane KiCad {} is not downloaded yet.", p.version), vec![btn("Download Backplane KiCad", "ob-kicad-install", "", true)])) }
        }
        Action::Auto => row("KiCad", &format!("Not found. Downloading Backplane KiCad{} into Backplane's own folder.", v(pkg.map_or("", |p| p.version))), vec![rel]),
        // a stopped download: where it got to (its bar stays), one press to continue; the releases page is a quiet way to do it by hand. A
        // download that kept its file is paused, not failed: its note in the usual colour, its bar blue; only a try that kept nothing warns
        Action::Offer if pstate == "failed" => {
            let kept = pkg.map_or(0, |p| crate::files::kicad::install::partial_bytes(std::path::Path::new(&f.home), p));
            let r = row("KiCad", &format!("{}.", note.trim_end_matches('.')), vec![btn(if kept > 0 { "Continue the download" } else { "Try again" }, "ob-kicad-install", "", true)]);
            let mut r = yourself(if kept > 0 { r } else { warn(r) });
            let total = prog["total"].as_u64().unwrap_or(0);
            if kept > 0 && total > 0 { r["progress"] = json!(((kept.min(total) as f64 / total as f64) * 1000.).round() / 1000.); }
            r
        }
        // the update: the installed version (its path is in Settings, CAD), what the new one adds over it, from what it lacks, on the platform of the package offered
        Action::Offer if status == "ok" => {
            let have: Vec<&str> = i("kicad.caps").split(',').filter(|c| !c.is_empty()).collect();
            let why = { use crate::files::kicad::install as ki; let os = pkg.map_or(ki::this_os(), |p| if p.platform.starts_with("darwin") { "macos" } else if p.platform.starts_with("windows") { "windows" } else { "linux" }); ki::update_reason_os(&have, i("kicad.version"), os, pkg.is_some_and(ki::to13)) }.map_or(String::new(), |w| format!(" {w}"));
            let r = yourself(row("KiCad", &format!("Backplane KiCad{} is installed; Backplane KiCad{} is out.{why}", v(version), v(pkg.map_or("", |p| p.version))), vec![btn("Update KiCad", "ob-kicad-install", "", true)]));
            r
        }
        Action::Offer => yourself(row("KiCad", &format!("{} {} {}", found, offer_lead(status), offer_adds(status)).trim().replace("  ", " "), vec![btn("Install Backplane KiCad", "ob-kicad-install", "", true)])),
        Action::NoPackage => row("KiCad", &if found.is_empty() { format!("{} {}. Stock KiCad 9 or later works for viewing and export.", if f.checked { "Not found." } else { looking(f) }, crate::files::kicad::install::none_here()) } else { found.clone() }.trim().to_string(),
            vec![link("Download KiCad", KICAD_STOCK), rel]),
    };
    (r, done)
}
/// The row while KiCad installs: the download's bytes ("312 of 971 MB, about 40 s left") over a bar, then its checking and unpacking; a quiet
/// way to a KiCad the person already has (setup's Locate row comes back with it).
fn installing_row(prog: &Value, v: String, note: &str) -> Value {
    let (words, bar) = install_progress(prog, &v, note);
    let mut r = row("KiCad", &words, vec![]);
    if let Some(b) = bar { r["progress"] = json!(b); }
    // the way out, quiet under the bar: nothing in this row is to be pressed while it downloads
    r["sublink"] = json!({"label": "Use a KiCad I already have", "action": "ob-kicad-locate", "value": ""});
    r
}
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
fn offer_lead(status: &str) -> &'static str {
    match status { "stock" => "It works for viewing and export.", "old" => "It is too old for editing.", _ => "It does not run." }
}
/// What Backplane KiCad adds over the KiCad found: over a stock one also where it opens (stock KiCad starts in windows of its own).
fn offer_adds(status: &str) -> &'static str {
    match status { "stock" => "Backplane KiCad adds editing by agents and opens inside Backplane.", _ => "Backplane KiCad adds editing by agents." }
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
    if can { return row("SolidCraft", &format!("Not installed · {} MB", mb(offer["size"].as_u64().unwrap_or(0))), install("Install SolidCraft")) }
    row("SolidCraft", "Not found. No SolidCraft download is published for this computer.", vec![])
}
#[cfg(test)]
mod solidcraft_tests {
    use super::*;
    fn info(rt: Value, inst: Value) -> Value { json!({"solidcraft.runtime": if rt.is_null() { String::new() } else { rt.to_string() }, "solidcraft.install": if inst.is_null() { String::new() } else { inst.to_string() }}) }
    fn offer() -> Value { json!({"available": true, "window": true, "version": "0.67.0", "size": 214053526u64, "from": "github.com/tangency-labs/solidcraft", "folder": "/home/user/.backplane/solidcraft"}) }
    #[test]
    fn setup_says_what_this_computer_has_and_offers_the_install() {
        // not looked for yet
        let r = solidcraft_row(&info(Value::Null, Value::Null)); assert_eq!((r["label"].as_str(), r["note"].as_str()), (Some("SolidCraft"), Some("Looking for it."))); assert!(r["buttons"].as_array().unwrap().is_empty());
        // found: said, nothing to press
        let r = solidcraft_row(&info(json!({"installed": true, "gui": "/opt/sc/bin/solidcraft", "cli": "/opt/sc/bin/solidcraft-cli", "version": "0.67.0", "offer": offer()}), Value::Null));
        assert_eq!(r["note"], "SolidCraft 0.67.0 · installed"); assert!(r["buttons"].as_array().unwrap().is_empty());
        // none: one press, and what it downloads
        let r = solidcraft_row(&info(json!({"installed": false, "gui": "", "cli": "", "version": "", "offer": offer()}), Value::Null));
        assert_eq!(r["note"], "Not installed · 204 MB");
        assert_eq!((r["buttons"][0]["label"].as_str(), r["buttons"][0]["action"].as_str()), (Some("Install SolidCraft"), Some("ob-solidcraft-install")));
        // the command line alone (a system package): agents work; the window program is the offer
        let r = solidcraft_row(&info(json!({"installed": true, "gui": "", "cli": "/usr/bin/solidcraft-cli", "version": "", "offer": offer()}), Value::Null));
        assert!(r["note"].as_str().unwrap().starts_with("SolidCraft's command line at /usr/bin/solidcraft-cli. Agents model with it. Its window program")); assert_eq!(r["buttons"][0]["action"], "ob-solidcraft-install");
        // macOS: the download is the command line, so with it there is nothing more to install
        let mut mac = offer(); mac["window"] = json!(false);
        let r = solidcraft_row(&info(json!({"installed": true, "gui": "", "cli": "/x/solidcraft-cli", "version": "0.67.0", "offer": mac}), Value::Null)); assert!(r["buttons"].as_array().unwrap().is_empty());
        // no download for this computer
        let r = solidcraft_row(&info(json!({"installed": false, "gui": "", "cli": "", "offer": {"available": false}}), Value::Null));
        assert_eq!(r["note"], "Not found. No SolidCraft download is published for this computer."); assert!(r["buttons"].as_array().unwrap().is_empty());
        // installing: words and a bar; failed: why, and again
        let none = json!({"installed": false, "gui": "", "cli": "", "offer": offer()});
        let r = solidcraft_row(&info(none.clone(), json!({"state": "running", "note": "Downloading", "version": "0.67.0", "done": 107026763u64, "total": 214053526u64})));
        assert_eq!(r["note"], "Installing SolidCraft 0.67.0. Downloading: 102 of 204 MB."); assert!((r["progress"].as_f64().unwrap() - 0.5).abs() < 1e-6); assert!(r["buttons"].as_array().unwrap().is_empty());
        let r = solidcraft_row(&info(none.clone(), json!({"state": "running", "note": "Unpacking", "version": "0.67.0", "done": 9, "total": 9}))); assert_eq!(r["note"], "Installing SolidCraft 0.67.0. Unpacking.");
        let r = solidcraft_row(&info(none, json!({"state": "failed", "note": "The download stopped (no internet connection: the address did not resolve)", "version": "0.67.0"})));
        assert_eq!(r["note"], "It did not install: The download stopped (no internet connection: the address did not resolve)."); assert_eq!((r["tone"].as_str(), r["buttons"][0]["label"].as_str()), (Some("warn"), Some("Try again")));
    }
}
/// A Locate row: the full path of a tool found nowhere Backplane looks.
fn locate(st: &State, session: &Value, field: &str, label: &str, hint: &str, setting: &str, action: &str) -> Value {
    let path = if session["drafts"][format!("@f.{field}")].is_string() { draft(session, &format!("@f.{field}")).to_string() } else { set(st, setting).to_string() };
    let mut r = row(label, &format!("If it is installed somewhere else, give the full path to {hint}."), vec![btn("Use this path", action, "", false)]);
    r["fields"] = json!([{"name": field, "hint": format!("Path to {hint}"), "secret": false, "value": path}]);
    r
}
fn setup_step(f: &Facts, st: &State, session: &Value, oc: &super::onboard_cloud::OrgConfigured) -> Step {
    setup_with(f, st, session, oc, crate::files::kicad::install::package())
}
fn setup_with(f: &Facts, st: &State, session: &Value, oc: &super::onboard_cloud::OrgConfigured, pkg: Option<&crate::files::kicad::install::Package>) -> Step {
    let bot_only = oc.seat_tier == "bot_only";
    let has_agent = has_ready_agent(f);
    let panel = match draft(session, "@ob.panel") { p @ ("claude" | "codex") => p.to_string(), _ => String::new() };
    let mut rows = vec![];

    if oc.providers_managed {
        let org_lbl = if oc.org.is_empty() { "your organization" } else { oc.org.as_str() };
        rows.push(row("Coding agents", &format!("Managed by {org_lbl}."), vec![]));
    } else {
        // every agent found on this computer has a row of its own, as it is, with nothing asked: ticked when ready, else what it still
        // needs. The ones not installed are offered when none is found, and behind Install another once one is.
        let found = found_agents(f);
        let others = found.is_empty() || draft(session, "@ob.agents.all") == "1";
        if !found.is_empty() {
            let any_ready = found.iter().any(|a| agent_state(f, a) == AgentState::Ready);
            let missing = AGENTS.len() - found.len();
            rows.push(row("Coding agents", if any_ready { FOUND_READY } else { FOUND_TODO }, if missing == 0 { vec![] } else { vec![btn(if others { "Hide" } else { "Install another" }, "ob-agents-all", "", false)] }));
            rows.extend(found.iter().map(|a| agent_row(f, a)));
        }
        if others {
            let absent = |a: &&Agent| !found.iter().any(|x| x.id == a.id);
            rows.extend(AGENTS[..MAIN_AGENTS].iter().filter(absent).map(|a| agent_row(f, a)));
            let rest: Vec<&Agent> = AGENTS[MAIN_AGENTS..].iter().filter(absent).collect();
            if !rest.is_empty() {
                let more = draft(session, "@ob.more") == "1";
                let names: Vec<&str> = rest.iter().map(|a| a.name).collect();
                let said = match names.len() { 1 => format!("{}.", names[0]), n => format!("{} and {}.", names[..n - 1].join(", "), names[n - 1]) };
                rows.push(row("More agents", &said, vec![btn(if more { "Hide" } else { "Show" }, "ob-more", "", false)]));
                if more { rows.extend(rest.iter().map(|a| agent_row(f, a))); }
            }
        }
    }

    let (kd, gd) = if bot_only {
        (true, true)
    } else {
        let ((k, kd), (fc, fd)) = (kicad_row(f, pkg), freecad_row(f));
        rows.push(k);
        // while it installs, Locate only once asked for (the KiCad row's quiet "Use a KiCad I already have")
        if !kd && f.checked && (!kicad_installing(f.info) || draft(session, "@ob.kicadlocate") == "1") {
            rows.push(locate(st, session, "obkicad", "Locate KiCad", "kicad-cli", "kicad.path", "ob-kicad"));
        }
        let (g, gd) = git_tool_row(f);
        rows.push(g);
        rows.push(solidcraft_row(f.info));
        rows.push(fc);
        if !fd && f.checked && f.checks["freecad"]["checking"] != true {
            rows.push(locate(st, session, "obfreecad", "Locate FreeCAD", "freecadcmd", "freecad.path", "ob-freecad"));
        }
        (kd, gd)
    };

    let agents_ok = oc.providers_managed || has_agent;
    let tools_ok = bot_only || (kd && gd);
    let done = agents_ok && tools_ok;
    let body = if bot_only {
        "Install and connect one coding agent to get started.".to_string()
    } else if oc.providers_managed {
        "KiCad for boards and schematics; SolidCraft and FreeCAD for mechanical parts.".to_string()
    } else if done {
        "Your coding agent and design tools are ready.".to_string()
    } else {
        "Connect one coding agent and check your CAD tools.".to_string()
    };
    let title = if bot_only { "Agents" } else if oc.providers_managed { "Design tools" } else { "Agents and tools" };
    Step { id: "setup", rail_title: title, group: "", title: title.into(), body, rows, choice_cards: vec![], enterprise_form: Value::Null, choices: vec![], panel, done, task: true, accept: false }
}

/// What the uberbot is, in one line: said where it is first named (Settings › Machines).
pub const UBERBOT: &str = "Your main assistant: it starts and coordinates threads across projects, and remembers your work.";

/// The warning for a code that names only this computer (the Machines page's code row, `code.address`).
pub const LOCAL_CODE: &str = "This code names only this computer (127.0.0.1): another computer cannot reach it. Start the hub with Tailscale on, or set BACKPLANE_URL to an address the other machine can reach, then make a new code.";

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
/// The Design tools step's Git row: its version, or Install (winget or Git for Windows' own installer on Windows, Homebrew or Apple's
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
/// Git missing (the checks say so) on the First project step: the same row as Design tools'.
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
/// Step 3 ("Start building"): project folder, optional first task, collapsible assistant/always-on/phone, and one-click launch.
fn start_step(f: &Facts, session: &Value, c: &Client, user_home: &str, oc: &super::onboard_cloud::OrgConfigured) -> Step {
    let bot_only = oc.seat_tier == "bot_only";
    let has_agent = oc.providers_managed || has_ready_agent(f);
    let mut rows = vec![];

    if bot_only {
        rows.push(row("What it does", super::onboard_uber::ROLE, vec![]));
        rows.push(super::onboard_uber::row_of(f, session));
        if !oc.cloud_bot_home {
            rows.extend(super::onboard_alwayson::rows(f, session, c));
        }
        let body = if !oc.summary.is_empty() { oc.summary.clone() } else { "Name your assistant and open your workspace.".into() };
        return Step {
            id: "start",
            rail_title: "Your assistant",
            group: "",
            title: "Your assistant".into(),
            body,
            rows,
            choice_cards: vec![],
            enterprise_form: Value::Null,
            choices: vec![],
            panel: String::new(),
            done: uber_of(f.st).is_some(),
            task: true,
            accept: true,
        };
    }

    let ps = f.projects();
    if let Some(p) = ps.iter().max_by_key(|p| p.created) {
        rows.push(row(&p.title, &root_shown(&p.root), vec![]));
    } else {
        let path = if session["drafts"]["@f.obproject"].is_string() { draft(session, "@f.obproject").to_string() } else { first_board_shown(user_home) };
        let e = draft(session, "@ob.project.err");
        let mut add = row("Project folder", if e.is_empty() { "Pick an existing folder or create a new one." } else { e }, vec![]);
        if !e.is_empty() { add["tone"] = json!("warn"); }
        add["fields"] = json!([{"name": "obproject", "hint": "Folder", "secret": false, "value": path}]);
        rows.push(add);
    }

    if has_agent {
        let mut r = row("First task", "Optional. Start a thread right away or leave empty to write later.", vec![]);
        r["fields"] = json!([{"name": "obfirst", "hint": "Describe a board, schematic, or part to build", "secret": false, "value": draft(session, "@f.obfirst")}]);
        rows.push(r);
    } else {
        rows.push(row("First task", "Connect a coding agent in Agents and tools to run your first turn.", vec![btn("Connect agent", "ob-go", "setup", false)]));
    }

    if let Some(r) = git_row(f) { rows.push(r); }

    // the assistant: what it is, then its name in a row of its own (empty on a new home: the person names it, and a blank one is
    // `onboard_uber::DEFAULT_NAME`). Customize opens its cat and where it lives, and the name box moves into the cat's control.
    let uber_open = draft(session, "@ob.extra.uber") == "1";
    let uber_err = draft(session, "@ob.uber.err");
    rows.push(row("Your assistant", super::onboard_uber::ROLE, vec![btn(if uber_open { "Hide" } else { "Customize" }, "ob-extra", "uber", false)]));
    if uber_open {
        rows.push(super::onboard_uber::row_of(f, session));
        if !oc.cloud_bot_home {
            rows.extend(super::onboard_alwayson::rows(f, session, c));
        }
    } else {
        let mut name = row("Name", if uber_of(f.st).is_some() { "" } else { super::onboard_uber::NAME_BLANK }, vec![]);
        name["fields"] = json!([{"name": "obubername", "hint": super::onboard_uber::NAME_HINT, "secret": false, "value": super::onboard_uber::typed(f, session)}]);
        // a name that cannot be a bot's: said here, at the box, and the launch waits
        if !uber_err.is_empty() { name["note"] = json!(uber_err); name["tone"] = json!("warn"); }
        rows.push(name);
    }

    rows.extend(phone_rows(session));

    let body = if oc.signed_in && !oc.summary.is_empty() {
        oc.summary.clone()
    } else {
        "Open a project folder and launch your workspace.".to_string()
    };
    Step {
        id: "start",
        rail_title: "Start building",
        group: "",
        title: "Start building".into(),
        body,
        rows,
        choice_cards: vec![],
        enterprise_form: Value::Null,
        choices: vec![],
        panel: String::new(),
        done: !ps.is_empty(),
        task: true,
        accept: true,
    }
}

/// The uberbot of this home, if it has one.
fn uber_of(st: &State) -> Option<String> { let u = set(st, "uber.bot"); st.bots_nav.contains_key(u).then(|| u.to_string()) }

fn all(f: &Facts, st: &State, session: &Value, c: &Client, user_home: &str) -> Vec<Step> {
    let oc = super::onboard_cloud::org_configured(f);
    let mut steps = vec![
        welcome(f, session, c),
        setup_step(f, st, session, &oc),
        start_step(f, session, c, user_home, &oc),
    ];
    if !oc.skipped_steps.is_empty() {
        steps.retain(|s| !oc.skipped_steps.contains(&s.id));
    }
    steps
}

fn mark(st: &State, x: &Step) -> Mark {
    if x.task || !x.done { if x.done { Mark::Done } else if list(set(st, "onboard.skipped")).contains(&x.id) { Mark::Skipped } else { Mark::Todo } }
    else if list(set(st, "onboard.seen")).contains(&x.id) { Mark::Done } else { Mark::Todo }
}

/// Whether setup is on screen for this view. Never on a phone (D9). It comes up by itself on a home with nothing in it, or one where it already began;
/// a home with projects that never saw it (one that came from before setup existed) is left alone and Settings offers it.
pub fn due(st: &State, session: &Value) -> bool {
    if draft(session, "@ob.closed") == "1" { return false }
    if draft(session, "@ob.open") == "1" { return true }
    if set(st, "onboard.done") == "1" { return false }
    !set(st, "onboard.step").is_empty() || !st.projects.values().any(|p| !p.removed)
}

/// The sidebar's Finish setup row, while setup waits: closed for now, begun, not finished.
pub fn resume(st: &State, session: &Value) -> Value {
    if due(st, session) || set(st, "onboard.done") == "1" { return Value::Null }
    if draft(session, "@ob.closed") != "1" && set(st, "onboard.step").is_empty() { return Value::Null }
    json!({"label": "Finish setup", "action": "ob-open", "value": "resume"})
}

fn step_id<'a>(st: &'a State, session: &'a Value) -> &'a str { let d = draft(session, "@ob.step"); if d.is_empty() { set(st, "onboard.step") } else { d } }
/// The steps, their marks, and where the view is: the step it names (mapping legacy ids cleanly), or the first not done.
fn walk(f: &Facts, st: &State, session: &Value, c: &Client, user_home: &str) -> (Vec<Step>, Vec<(String, String, Mark)>, usize) {
    let steps = all(f, st, session, c, user_home);
    let marks: Vec<(String, String, Mark)> = steps.iter().map(|x| (x.id.to_string(), x.rail_title.to_string(), mark(st, x))).collect();
    let raw_id = step_id(st, session);
    let mapped = map_step_id(raw_id);
    let i = steps.iter().position(|x| x.id == raw_id || (!mapped.is_empty() && x.id == mapped))
        .unwrap_or_else(|| if raw_id.is_empty() { 0 } else { marks.iter().position(|m| m.2 != Mark::Done).unwrap_or(0) });
    (steps, marks, i)
}

/// Starter prompts shown on Step 3 when a coding agent is ready.
pub const STARTERS: &[&str] = &[
    "Create a 2-layer USB-C blinky board",
    "Review this project and list next steps",
    "Model a snap-fit enclosure in SolidCraft",
];

/// Four crisp orientation cards shown on Step 3 so new users immediately understand the core workspace.
pub fn quick_guide() -> Value {
    json!([
        {"title": "Projects", "desc": "Each folder holds your boards, schematics, and code."},
        {"title": "Threads", "desc": "Each thread runs an agent in its own branch."},
        {"title": "Assistant", "desc": "Talk to it to start and coordinate threads across projects. It remembers your work."},
        {"title": "Viewers and keys", "desc": "Boards, schematics, and 3D open beside chat. Press ? for keys."}
    ])
}

/// What a computer draws while setup is up, None when it is not (and always None on a phone).
pub fn view(st: &State, session: &Value, info: &Value, c: &Client, user_home: &str) -> Option<Value> {
    if c.phone || !due(st, session) { return None }
    Some(page(st, session, info, c, user_home))
}

/// The step on screen, with the rail and the rows the desktop draws beside it.
pub fn page(st: &State, session: &Value, info: &Value, c: &Client, user_home: &str) -> Value {
    let f = Facts::of(st, info);
    let oc = super::onboard_cloud::org_configured(&f);
    let (steps, marks, i) = walk(&f, st, session, c, user_home);
    let x = &steps[i];
    let last = i + 1 == steps.len();
    let ef_mode = s(&x.enterprise_form, "mode");
    let bot_only = oc.seat_tier == "bot_only";
    let has_agent = oc.providers_managed || has_ready_agent(&f);
    let has_project = !f.projects().is_empty();
    let first_task = draft(session, "@f.obfirst").trim();

    // Choice cards, Sign-in (idle), Waiting, and Policy-blocked have their own focal actions: no competing footer Next.
    let hide_footer_next = !x.choice_cards.is_empty() || matches!(ef_mode, "idle" | "waiting" | "policy_blocked");
    let next = if hide_footer_next {
        ""
    } else if x.id == "welcome" && ef_mode == "signed_in" {
        "Continue"
    } else if x.id == "start" {
        if bot_only {
            "Open workspace"
        } else if !has_project && !first_task.is_empty() && has_agent {
            "Create and start"
        } else if !has_project {
            "Create project and open"
        } else if !first_task.is_empty() && has_agent {
            "Start and open"
        } else {
            "Open workspace"
        }
    } else if x.id == "setup" && !x.done && has_agent && kicad_installing(info) {
        "Continue"
    } else if x.task && !x.done && !x.accept {
        "Skip step"
    } else {
        "Next"
    };

    let mut rows = x.rows.clone();
    let (mut lead, mut kept) = (false, false);
    for b in rows.iter_mut().flat_map(|r| r["buttons"].as_array_mut().into_iter().flatten()) {
        let a = s(b, "action").to_string();
        if b["on"] == true && a.starts_with("ob-") && !matches!(a.as_str(), "ob-usage" | "ob-aon-pick") {
            if lead || (next != "Skip step" && a != "ob-thread") { b["on"] = json!(false) } else { kept = true }
            lead = true;
        }
    }
    let quiet_next = (x.id == "setup" && !has_agent && kicad_installing(info)) || (x.id == "setup" && kept);
    let skipped_list = list(set(st, "onboard.skipped"));
    // One rail rule across GPUI & Web: a step is ticked once the user has passed it (`idx < i`);
    // skipped steps keep their distinct "skipped" mark; current & future steps stay "todo".
    let rail: Vec<Value> = steps.iter().zip(marks.iter()).enumerate().map(|(idx, (step_item, m))| {
        let rail_state = if idx < i {
            if skipped_list.contains(&step_item.id) || m.2 == Mark::Skipped { "skipped" } else { "done" }
        } else {
            "todo"
        };
        json!({"id": step_item.id, "title": step_item.rail_title, "group": step_item.group, "state": rail_state})
    }).collect();
    let done_n = marks.iter().filter(|m| m.2 == Mark::Done).count();
    let counter = format!("{} of {}", i + 1, steps.len());
    let (skip_label, skip_action) = if x.id == "start" && !bot_only && !has_project {
        ("Skip project", "ob-skip-project")
    } else if last || i == 0 || next == "Skip step" {
        ("", "ob-skip")
    } else {
        ("Skip setup", "ob-skip")
    };
    let focal = x.id == "welcome";
    let starters = if x.id == "start" && !bot_only && has_agent { json!(STARTERS) } else { json!([]) };
    let guide = if x.id == "start" { quick_guide() } else { json!([]) };

    json!({
        "id": x.id, "step": i, "count": steps.len(), "counter": counter,
        "title": x.title, "body": x.body, "focal": focal,
        "refresh_action": if x.id == "setup" { "ob-check" } else { "" },
        "next": next, "back": "Back", "skip": skip_label, "skip_action": skip_action,
        "first": i == 0, "off": "",
        "end": "", "open_url": if x.id == "welcome" { super::onboard_cloud::open_url(info) } else { String::new() },
        "quiet_next": quiet_next, "group": x.group, "panel": x.panel,
        "rows": rows, "choice_cards": x.choice_cards, "enterprise_form": x.enterprise_form,
        "org_configured": oc.to_json(), "choices": x.choices, "steps": rail,
        "starters": starters, "guide": guide,
        "state": mark(st, x).word(), "progress": format!("{done_n} of {} done", marks.len()),
    })
}

/// The rows of Settings, Setup: where it stands, and the way back in. A phone only says where setup is.
pub fn settings_rows(st: &State, session: &Value, info: &Value, c: &Client, user_home: &str) -> Vec<Value> {
    if c.phone { return vec![row("Setup", "Setup runs on a computer, in Settings, Setup there. This phone is paired with it.", vec![])] }
    let p = page(st, session, info, c, user_home);
    let done = set(st, "onboard.done") == "1";
    let mut v = vec![if done { row("Setup is finished", &format!("{}. Run it again to check what changed.", s(&p, "progress")), vec![btn("Run setup again", "ob-open", "start", true)]) }
        else if !set(st, "onboard.step").is_empty() { row("Setup is not finished", &s(&p, "progress").to_string(), vec![btn("Resume setup", "ob-open", "resume", true), btn("Start again", "ob-open", "start", false)]) }
        else { row("Setup", "Three short steps: sign in or stay local, agents and design tools, and your first project.", vec![btn("Run setup", "ob-open", "start", true)]) }];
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
    matches!(action, "ob-next" | "ob-end" | "ob-uber-open" | "ob-finish" | "ob-skip-project")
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

fn finish_setup(
    f: &Facts,
    st: &State,
    session: &Value,
    user_home: &str,
    oc: &super::onboard_cloud::OrgConfigured,
    create_project: bool,
    ask: &mut Ask,
) -> Value {
    // Ensure assistant exists (or apply custom name/cat edits); if invalid custom name, stay on step with error.
    if let Err(err_patch) = super::onboard_uber::ensure_on_finish(f, session, ask) {
        return err_patch;
    }
    super::onboard_alwayson::next(f, session, ask);

    let bot_only = oc.seat_tier == "bot_only";
    let has_agent = oc.providers_managed || has_ready_agent(f);
    let first_text = draft(session, "@f.obfirst").trim().to_string();
    let mut want_new = String::new();
    let at = format!("{}|{}", s(&session["info"], "local.machine"), s(&session["info"], "local.generation"));

    if create_project && !bot_only {
        let ps = f.projects();
        if let Some(p) = ps.iter().max_by_key(|p| p.created) {
            if !first_text.is_empty() && has_agent {
                if let Some(pid) = st.projects.iter().find(|(_, x)| x.root == p.root).map(|(i, _)| i.as_str()) {
                    want_new = ask.rid.to_string();
                    ask.send("project.start", json!({"project": pid, "msg": format!("ob{}-{}", st.seq, ask.rid), "text": first_text}));
                }
            }
        } else {
            let raw = draft(session, "@f.obproject").trim().to_string();
            let path = if raw.is_empty() { first_board(user_home) } else { raw };
            if !(path.starts_with('/') || path.starts_with('~') || path.chars().nth(1) == Some(':')) {
                return json!({"drafts": {"@ob.project.err": "Give the full path, starting at the top of the disk."}});
            }
            want_new = ask.rid.to_string();
            let mut p = json!({"path": path, "orAdd": true});
            if !first_text.is_empty() && has_agent {
                p["text"] = json!(first_text);
            }
            ask.send("project.new", p);
        }
    }

    ask.send("telemetry.notice.act", json!({"action": "setup"}));
    ask.put("onboard.done", "1");
    ask.put("onboard.step", "");
    let mut drafts = json!({
        "@ob.step": "", "@ob.open": "", "@ob.closed": "",
        "@ob.project.err": "", "@f.obfirst": "", "@ob.panel": "",
    });
    if !want_new.is_empty() {
        drafts["@want.new"] = json!(want_new);
        drafts["@want.new.at"] = json!(at);
    }
    json!({"drafts": drafts})
}

/// A press in setup. None for what is not setup's.
pub fn act(st: &State, hub: &str, session: &Value, info: &Value, c: &Client, user_home: &str, action: &str, value: &str) -> Option<Out> {
    if !action.starts_with("ob-") && action != "bfield" && !(step4_press(action) && due(st, session)) { return None }
    if action == "bfield" {
        let (name, text) = value.split_once('\u{1f}')?;
        if !(matches!(name, "obkicad" | "obfreecad" | "obproject" | "obfirst" | "obubername" | "obubercustom" | "obcloudurl" | "obcloudorg" | "obcloudtoken") || name.starts_with("obaon")) { return None }
        let mut drafts = json!({format!("@f.{name}"): text});
        // a new name: what the last one was refused for is no longer said
        if name == "obubername" && !draft(session, "@ob.uber.err").is_empty() { drafts["@ob.uber.err"] = json!(""); }
        return Some(Out { patch: json!({"drafts": drafts}), cmds: vec![] })
    }
    let mut ask = Ask { hub, rid: session["rid"].as_u64().unwrap_or(1), cmds: vec![] };
    let f = Facts::of(st, info);
    let oc = super::onboard_cloud::org_configured(&f);
    let (steps, _, i) = walk(&f, st, session, c, user_home);
    let go = |id: &str, ask: &mut Ask| -> Value {
        ask.put("onboard.step", id); ask.send("onboard.check", json!({}));
        json!({"drafts": {"@ob.step": id, "@ob.project.err": "", "@invite": Value::Null, "@ob.panel": ""}})
    };
    let end = |ask: &mut Ask| -> Value {
        ask.send("telemetry.notice.act", json!({"action": "setup"}));
        ask.put("onboard.done", "1");
        ask.put("onboard.step", "");
        json!({"drafts": {"@ob.step": "", "@ob.open": "", "@ob.closed": ""}})
    };
    let mut patch = if let Some(p) = super::onboard_alwayson::act(&f, session, c, action, value, &mut ask) { p } else if let Some(p) = super::onboard_cloud::act(&f, session, action, value, &mut ask) { p } else { match action {
        // Stay local: recorded, and on to the next step
        "ob-cloud-local" => {
            if steps[i].id != "welcome" { return None }
            ask.put(super::onboard_cloud::CHOICE, "local");
            let next_id = steps.get(i + 1).map(|s| s.id).unwrap_or("start");
            go(next_id, &mut ask)
        }
        "ob-next" => {
            let x = &steps[i];
            if x.id == "start" || i + 1 == steps.len() {
                finish_setup(&f, st, session, user_home, &oc, true, &mut ask)
            } else {
                if x.id == "welcome" {
                    if matches!(s(&x.enterprise_form, "mode"), "policy_blocked" | "waiting") {
                        return Some(Out { patch: json!({}), cmds: vec![] });
                    }
                    super::onboard_cloud::next(&f, &mut ask);
                } else if x.task && !x.done {
                    ask.put("onboard.skipped", &with(set(st, "onboard.skipped"), x.id));
                } else if !x.task {
                    ask.put("onboard.seen", &with(set(st, "onboard.seen"), x.id));
                }
                go(steps[i + 1].id, &mut ask)
            }
        }
        "ob-finish" => finish_setup(&f, st, session, user_home, &oc, true, &mut ask),
        "ob-skip-project" => finish_setup(&f, st, session, user_home, &oc, false, &mut ask),
        "ob-back" => {
            if steps[i].id == "welcome" && draft(session, "@ob.cloud.mode") == "enterprise" {
                json!({"drafts": {"@ob.cloud.mode": "", "@ob.cloud.token": ""}})
            } else {
                go(steps[i.saturating_sub(1)].id, &mut ask)
            }
        }
        "ob-uber" => super::onboard_uber::act(&f, session, value, &mut ask)?,
        "ob-go" => {
            let target = if steps.iter().any(|x| x.id == value) { value } else { map_step_id(value) };
            if target.is_empty() || !steps.iter().any(|x| x.id == target) { return None }
            if !steps[i].task && steps[i].id != target && due(st, session) {
                ask.put("onboard.seen", &with(set(st, "onboard.seen"), steps[i].id));
            }
            let mut p = go(target, &mut ask);
            p["drafts"]["@ob.open"] = json!("1");
            p["drafts"]["@ob.closed"] = json!("");
            p["open"] = json!({"settings": false});
            p
        }
        // Finish later / Skip setup: closed here until the next launch, the step kept
        "ob-skip" => { ask.put("onboard.step", steps[i].id); json!({"drafts": {"@ob.closed": "1", "@ob.open": ""}}) }
        "ob-end" => { let mut p = end(&mut ask); p["drafts"]["@ob.closed"] = json!(""); p }
        "ob-uber-open" => finish_setup(&f, st, session, user_home, &oc, false, &mut ask),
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
            json!({"drafts": {"@ob.open": "1", "@ob.closed": "", "@ob.step": first, "@ob.cloud.mode": ""}, "open": {"settings": false}})
        }
        "ob-install" => { if value.is_empty() { return None } ask.send("onboard.install", json!({"tool": value})); json!({}) }
        "ob-kicad-install" => { ask.send("kicad.install", json!({"consent": true})); json!({}) }
        "ob-solidcraft-install" => { ask.send("editor.solidcraft.install", json!({"consent": true})); json!({}) }
        "ob-kicad-locate" => json!({"drafts": {"@ob.kicadlocate": "1"}}),
        "ob-check" => { ask.send("onboard.check", json!({})); json!({}) }
        "ob-more" => json!({"drafts": {"@ob.more": if draft(session, "@ob.more") == "1" { "" } else { "1" }}}),
        "ob-agents-all" => json!({"drafts": {"@ob.agents.all": if draft(session, "@ob.agents.all") == "1" { "" } else { "1" }, "@ob.panel": ""}}),
        "ob-extra" if value == "uber" => json!({"drafts": {"@ob.extra.uber": if draft(session, "@ob.extra.uber") == "1" { "" } else { "1" }}}),
        "ob-starter" => json!({"drafts": {"@f.obfirst": value}}),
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
        "ob-kicad" => { let raw = draft(session, "@f.obkicad").trim().to_string(); ask.put("kicad.path", &raw); ask.send("onboard.check", json!({"kicad": raw})); json!({}) }
        "ob-freecad" => { let raw = draft(session, "@f.obfreecad").trim().to_string(); ask.put("freecad.path", &raw); ask.send("onboard.check", json!({"freecad": raw})); json!({}) }
        "ob-project" => {
            let raw = draft(session, "@f.obproject").trim().to_string();
            let path = if raw.is_empty() { first_board(user_home) } else { raw };
            if !(path.starts_with('/') || path.starts_with('~') || path.chars().nth(1) == Some(':')) { return Some(Out { patch: json!({"drafts": {"@ob.project.err": "Give the full path, starting at the top of the disk."}}), cmds: ask.cmds }) }
            ask.send("project.new", json!({"path": path, "orAdd": true, "starter": false}));
            json!({"drafts": {"@ob.project.err": "", "@f.obproject": Value::Null}})
        }
        "ob-thread" => {
            let text = draft(session, "@f.obfirst").trim().to_string();
            if !st.projects.contains_key(value) { return None }
            if !text.is_empty() { ask.send("project.start", json!({"project": value, "msg": format!("ob{}-{}", st.seq, ask.rid), "text": text})); }
            else if f.threads_in(value) == 0 { ask.send("thread.create", json!({"project": value})); }
            json!({"drafts": {"@f.obfirst": ""}})
        }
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
    fn phone_c() -> Client { Client { phone: true, os: String::new(), launcher: false } }
    fn sess(d: Value) -> Value { json!({"rid": 1, "drafts": d, "open": {}}) }
    fn info(os: &str) -> Value { json!({"os": os, "home": "/h/.backplane/hub", "listen": "127.0.0.1:3800", "tailscale": "off"}) }
    /// A state whose checks found `checks`, with these settings.
    fn cst(checks: Value, kv: &[(&str, &str)]) -> State { let mut x = st(kv); x.settings.insert("onboard.checks".into(), checks.to_string()); x }
    fn blank() -> Value { json!({"exe": "/opt/bp/backplane-hub", "onPath": "", "agents": {}, "accounts": {}, "kicad": {}, "freecad": {}, "devices": 0, "tailscale": "off"}) }
    fn s_(v: &Value, k: &str) -> String { s(v, k).to_string() }
    fn ids(v: &Value) -> Vec<String> { v["steps"].as_array().unwrap().iter().map(|x| s(x, "id").to_string()).collect() }
    fn at(st_: &State, id: &str, i: &Value, c: &Client) -> Value { page(st_, &sess(json!({"@ob.step": id})), i, c, "/h") }
    fn at_with(st_: &State, d: Value, i: &Value) -> Value { page(st_, &sess(d), i, &desk(), "/h") }
    fn setting_of(o: &Out, key: &str) -> Option<String> { o.cmds.iter().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).find(|v| v["m"] == "setting.set" && v["p"]["key"] == key).map(|v| s(&v["p"], "value").to_string()) }
    fn sent(o: &Out, m: &str) -> Vec<Value> { o.cmds.iter().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).filter(|v| v["m"] == m).map(|v| v["p"].clone()).collect() }
    fn row_of(p: &Value, label: &str) -> Value { p["rows"].as_array().unwrap().iter().find(|r| r["label"] == label).cloned().unwrap_or_else(|| panic!("no {label} row in {}", p["rows"])) }
    fn actions(p: &Value) -> Vec<String> { p["rows"].as_array().unwrap().iter().flat_map(|r| r["buttons"].as_array().into_iter().flatten()).map(|b| s_(b, "action")).collect() }

    #[test] fn three_steps_and_nothing_of_the_old_tour() {
        let d = at(&cst(blank(), &[]), "welcome", &info("linux"), &desk());
        assert_eq!(ids(&d), STEPS);
        assert_eq!(d["count"], 3); assert_eq!(d["counter"], "1 of 3");
        let s = at(&cst(blank(), &[]), "setup", &info("linux"), &desk());
        assert_eq!(s["counter"], "2 of 3");
        let e = at(&cst(blank(), &[]), "start", &info("linux"), &desk());
        assert_eq!(e["counter"], "3 of 3");
        assert_eq!(e["next"], "Create project and open");
        assert_eq!(e["skip"], "Skip project");
        assert_eq!(e["skip_action"], "ob-skip-project");
        assert_eq!(e["guide"].as_array().unwrap().len(), 4);
        let mut every = String::new();
        for id in STEPS { every.push_str(&at(&cst(blank(), &[]), id, &info("linux"), &desk()).to_string()); }
        for gone in ["Ctrl+K", "Palette", "Routines", "Rooms", "Restarts and updates", "tour"] { assert!(!every.contains(gone), "{gone:?} left in setup"); }
    }
    #[test] fn a_phone_has_no_setup() {
        assert!(view(&st(&[]), &sess(json!({})), &info("linux"), &phone_c(), "/h").is_none(), "a blank home: a computer shows setup, a phone none");
        assert!(view(&st(&[]), &sess(json!({})), &info("linux"), &desk(), "/h").is_some());
        assert!(view(&st(&[]), &sess(json!({"@ob.open": "1"})), &info("linux"), &phone_c(), "/h").is_none(), "not even asked for");
        let r = settings_rows(&st(&[]), &sess(json!({})), &info("linux"), &phone_c(), "/h"); assert_eq!(r.len(), 1); assert!(r[0]["buttons"].as_array().unwrap().is_empty());
    }
    #[test] fn welcome_holds_choice_cards_folder_usage_switch_and_import_only_with_0_14_home() {
        let s0 = cst(blank(), &[]);
        let p = at(&s0, "welcome", &info("linux"), &desk());
        assert_eq!(p["choice_cards"].as_array().unwrap().len(), 2);
        assert!(row_of(&p, "Data folder")["note"].as_str().unwrap().starts_with("/h/.backplane/hub")); assert_eq!(row_of(&p, "Data folder")["buttons"][0]["action"], "ob-home");
        assert_eq!(actions(&p).iter().filter(|a| *a == "ob-usage").count(), 2);
        assert_eq!(p["state"], "todo"); assert_eq!(p["next"], "", "choice cards own the primary CTA");
        assert!(!p.to_string().contains("ob-import"), "no 0.14 home: no import");
        let mut i = info("linux"); i["import.v014"] = json!(json!({"state":"found","from":"/h/.backplane-bend"}).to_string());
        let p = at(&s0, "welcome", &i, &desk()); assert!(actions(&p).contains(&"ob-import".to_string())); assert!(row_of(&p, "Backplane 0.14")["note"].as_str().unwrap().contains("/h/.backplane-bend"));
        let nl = page(&s0, &sess(json!({"@ob.step": "welcome"})), &info("linux"), &Client { phone: false, os: "linux".into(), launcher: false }, "/h");
        assert!(row_of(&nl, "Data folder")["buttons"].as_array().unwrap().is_empty(), "no launcher: no Choose another");
    }
    #[test] fn an_old_agent_is_update_needed_with_an_update_button_never_not_installed() {
        let mut c = blank(); c["agents"]["codex"] = json!({"path": "/x/codex", "version": "0.100.0", "signed": "yes", "support": crate::settings::agent_versions::verdict("codex", "0.100.0")});
        let p = at_with(&cst(c.clone(), &[]), json!({"@ob.step": "setup", "@ob.agents.all": "1"}), &info("linux"));
        let r = row_of(&p, "Codex"); assert_eq!(r["note"], "Version 0.100.0: update needed, Backplane needs 0.169.0 or newer."); assert_eq!(r["tone"], "warn");
        assert_eq!((r["buttons"][0]["action"].as_str(), r["buttons"][0]["value"].as_str()), (Some("ob-install"), Some("update:codex")));
        c["agents"]["codex"]["version"] = json!("0.200.0"); c["agents"]["codex"]["support"] = crate::settings::agent_versions::verdict("codex", "0.200.0");
        assert_eq!(row_of(&at_with(&cst(c, &[]), json!({"@ob.step": "setup", "@ob.agents.all": "1"}), &info("linux")), "Codex")["note"], "Version 0.200.0 (newer than tested 0.169.0). Connected.");
    }
    #[test] fn setup_combines_agents_and_tools_with_auto_collapse_when_agent_connected() {
        let (s0, i) = (cst(blank(), &[]), info("linux"));
        let p = at(&s0, "setup", &i, &desk());
        let labels: Vec<String> = p["rows"].as_array().unwrap().iter().map(|r| s_(r, "label")).collect();
        assert_eq!(&labels[..5], ["Claude Code", "Codex", "Antigravity", "Grok Build", "More agents"]);
        assert!(labels.contains(&"KiCad".to_string()) && labels.contains(&"Git".to_string()));
        assert!(!labels.contains(&"Muse Code".to_string()), "folded");
        assert_eq!(row_of(&p, "Claude Code")["buttons"][0]["action"], "ob-install"); assert_eq!(p["next"], "Skip step");
        let o = act(&s0, "h", &sess(json!({"@ob.step": "setup"})), &i, &desk(), "/h", "ob-more", "").unwrap(); assert_eq!(o.patch["drafts"]["@ob.more"], "1");
        let open = at_with(&s0, json!({"@ob.step": "setup", "@ob.more": "1"}), &i);
        for n in ["Muse Code", "OpenCode", "Pi", "Oh My Pi"] { row_of(&open, n); }
        assert_eq!(row_of(&open, "More agents")["buttons"][0]["label"], "Hide");
        // one accent: the first agent's own button, with Skip step and every other Install quiet
        let accents = |p: &Value| p["rows"].as_array().unwrap().iter().flat_map(|r| r["buttons"].as_array().into_iter().flatten()).filter(|b| b["on"] == true).count();
        assert_eq!((accents(&p), p["quiet_next"].as_bool()), (1, Some(true)), "{}", p["rows"]);
        assert_eq!(accents(&open), 1);
        // nothing found: no claim that anything was, and every row an empty box
        assert!(!labels.contains(&"Coding agents".to_string()), "no Found on this computer over an empty list");
        assert!(p["rows"].as_array().unwrap().iter().filter(|r| r["mark"].is_string()).all(|r| r["mark"] == "todo"));
        assert_eq!(row_of(&p, "KiCad")["mark"], Value::Null, "the tick is the agents' alone");
        // once an agent + KiCad + Git are ready: the agent found is listed as it is, ticked, the ones not installed are behind Install another, and Next is the accent
        let mut c = blank();
        c["agents"] = json!({"claude": {"path": "/x/claude", "version": "2.1.0", "signed": "yes", "who": "person@example.com"}});
        c["kicad"] = json!({"path": "/usr/bin/kicad-cli", "version": "10.0.7", "runs": true});
        c["git"] = json!(true);
        let d = at(&cst(c.clone(), &[]), "setup", &i, &desk());
        assert_eq!((d["next"].as_str(), d["quiet_next"].as_bool(), accents(&d)), (Some("Next"), Some(false), 0), "{}", d["rows"]);
        let dl: Vec<String> = d["rows"].as_array().unwrap().iter().map(|r| s_(r, "label")).collect();
        assert_eq!(&dl[..2], ["Coding agents", "Claude Code"], "found with nothing asked: {dl:?}");
        assert!(!dl.contains(&"Codex".to_string()) && !dl.contains(&"More agents".to_string()), "the ones not installed wait behind Install another: {dl:?}");
        assert_eq!(row_of(&d, "Coding agents")["note"], FOUND_READY);
        assert_eq!((row_of(&d, "Claude Code")["note"].as_str(), row_of(&d, "Claude Code")["mark"].as_str()), (Some("Version 2.1.0. Connected as person@example.com."), Some("done")));
        assert_eq!((row_of(&d, "Coding agents")["buttons"][0]["action"].as_str(), row_of(&d, "Coding agents")["buttons"][0]["label"].as_str()), (Some("ob-agents-all"), Some("Install another")));
        // Install another: the agent found stays where it is, the rest follow, each once
        let all = at_with(&cst(c.clone(), &[]), json!({"@ob.step": "setup", "@ob.agents.all": "1", "@ob.more": "1"}), &i);
        let al: Vec<String> = all["rows"].as_array().unwrap().iter().map(|r| s_(r, "label")).filter(|l| AGENTS.iter().any(|a| a.name == l) || l == "Coding agents" || l == "More agents").collect();
        assert_eq!(al, ["Coding agents", "Claude Code", "Codex", "Antigravity", "Grok Build", "More agents", "Muse Code", "OpenCode", "Pi", "Oh My Pi"]);
        assert_eq!(row_of(&all, "Coding agents")["buttons"][0]["label"], "Hide");
        assert_eq!((row_of(&all, "Grok Build")["mark"].as_str(), row_of(&all, "Grok Build")["buttons"][0]["action"].as_str()), (Some("todo"), Some("ob-install")));
        assert_eq!(row_of(&all, "Codex")["mark"], "todo");
        assert_eq!(p["refresh_action"], "ob-check");
        assert_eq!(p["skip"], "", "no Skip setup beside Skip step");
        assert_eq!(d["skip"], "Skip setup", "Skip setup shown once Next is available");
    }
    /// What is already on the computer is picked up with nothing typed: every agent found has its own row whatever its place in the list,
    /// ready ones first and ticked, then the ones to sign in or update, then the ones nothing tells about; only the ones not installed fold away.
    #[test] fn agents_found_on_this_computer_are_listed_as_they_are_ready_first() {
        let i = info("linux");
        let mut c = blank();
        c["agents"] = json!({
            "claude": {"path": "/x/claude", "version": "2.1.0", "signed": "no"},
            "codex": {"path": "/x/codex", "version": "0.9", "signed": "yes"},
            "agy": {"path": "/x/agy", "version": "1.5.27", "signed": "no"},
            "grok": {"path": ""},
            "muse": {"path": "/x/muse", "version": "1.5.0", "signed": "unknown"},
            "opencode": {"path": "/x/opencode", "version": "1.2.0", "signed": "yes"},
            "pi": {"path": "/x/pi", "version": "1.9.1", "signed": "yes"},
            "omp": {"path": "/x/omp", "version": "19.4.11", "signed": "unknown", "support": {"state": "old", "version": "19.4.11", "min": "20.0.0"}},
        });
        let s0 = cst(c.clone(), &[]);
        let f = Facts::of(&s0, &i);
        let state = |id: &str| agent_state(&f, AGENTS.iter().find(|a| a.id == id).unwrap());
        assert_eq!([state("claude"), state("codex"), state("agy"), state("grok"), state("muse"), state("opencode"), state("pi"), state("omp")],
            [AgentState::SignIn, AgentState::Ready, AgentState::SignIn, AgentState::Missing, AgentState::Unsure, AgentState::Ready, AgentState::Ready, AgentState::Update]);
        assert_eq!(found_agents(&f).iter().map(|a| a.id).collect::<Vec<_>>(), ["codex", "opencode", "pi", "claude", "agy", "omp", "muse"]);
        let p = at(&s0, "setup", &i, &desk());
        let labels: Vec<String> = p["rows"].as_array().unwrap().iter().map(|r| s_(r, "label")).collect();
        assert_eq!(&labels[..8], ["Coding agents", "Codex", "OpenCode", "Pi", "Claude Code", "Antigravity", "Oh My Pi", "Muse Code"], "{labels:?}");
        assert!(!labels.contains(&"Grok Build".to_string()) && !labels.contains(&"More agents".to_string()), "not installed: behind Install another");
        let marks: Vec<&str> = p["rows"].as_array().unwrap()[1..8].iter().map(|r| r["mark"].as_str().unwrap()).collect();
        assert_eq!(marks, ["done", "done", "done", "todo", "todo", "todo", "todo"]);
        // a sign-in found in the agent's own store reads as the ones that were asked do
        assert_eq!(row_of(&p, "OpenCode")["note"], "Version 1.2.0. Connected."); assert_eq!(row_of(&p, "OpenCode")["buttons"], json!([]));
        assert_eq!(row_of(&p, "Pi")["note"], "Version 1.9.1. Connected.");
        // installed and not signed in: said, with the press or the command that signs it in
        assert_eq!((row_of(&p, "Claude Code")["note"].as_str(), row_of(&p, "Claude Code")["buttons"][0]["action"].as_str()), (Some("Version 2.1.0. Not connected."), Some("ob-connect")));
        assert!(row_of(&p, "Antigravity")["note"].as_str().unwrap().contains("Not signed in"));
        assert!(row_of(&p, "Muse Code")["note"].as_str().unwrap().ends_with("If it is not signed in yet, run muse login in a terminal."));
        assert_eq!(row_of(&p, "Oh My Pi")["buttons"][0]["label"], "Update");
        // Install another shows the one that is missing, once; with all eight found there is nothing to offer
        assert_eq!(row_of(&p, "Coding agents")["buttons"][0]["label"], "Install another");
        let all = at_with(&s0, json!({"@ob.step": "setup", "@ob.agents.all": "1"}), &i);
        assert_eq!(row_of(&all, "Grok Build")["buttons"][0]["action"], "ob-install");
        assert_eq!(all["rows"].as_array().unwrap().iter().filter(|r| r["label"] == "Claude Code").count(), 1);
        assert!(!all["rows"].as_array().unwrap().iter().any(|r| r["label"] == "More agents"), "nothing left to fold");
        let mut every = c.clone(); every["agents"]["grok"] = json!({"path": "/x/grok", "version": "1.0", "signed": "yes"});
        assert_eq!(row_of(&at(&cst(every, &[]), "setup", &i, &desk()), "Coding agents")["buttons"], json!([]));
        // found, and none ready: said, and no tick anywhere
        let mut none = blank(); none["agents"]["claude"] = json!({"path": "/x/claude", "version": "2.1.0", "signed": "no"});
        let n = at(&cst(none, &[]), "setup", &i, &desk());
        assert_eq!(row_of(&n, "Coding agents")["note"], FOUND_TODO);
        assert_eq!(row_of(&n, "Claude Code")["mark"], "todo");
        assert_eq!(n["rows"].as_array().unwrap().iter().filter(|r| r["label"] == "Claude Code").count(), 1, "listed once, not again among the ones to install");
        assert_eq!((row_of(&n, "Claude Code")["buttons"][0]["action"].as_str(), row_of(&n, "Claude Code")["buttons"][0]["on"].as_bool()), (Some("ob-connect"), Some(true)), "the one press that makes it ready is the accent");
        assert!(!n["rows"].as_array().unwrap().iter().any(|r| r["label"] == "Codex") && row_of(&n, "Coding agents")["buttons"][0]["label"] == "Install another", "the one found comes first: the rest are one press away");
        assert_eq!(n["next"], "Skip step");
        // before the checks answer: looking, every box empty
        let mut blankest = st(&[]); blankest.settings.remove("onboard.checks");
        let w = at(&blankest, "setup", &i, &desk());
        assert_eq!((row_of(&w, "Claude Code")["note"].as_str(), row_of(&w, "Claude Code")["mark"].as_str()), (Some("Checking this machine."), Some("todo")));
    }
    #[test] fn ob_go_maps_legacy_and_current_step_ids() {
        let (i, s0) = (info("linux"), cst(blank(), &[]));
        let g = act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "ob-go", "project").unwrap();
        assert_eq!(g.patch["drafts"]["@ob.step"], "start");
        let g2 = act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "ob-go", "tools").unwrap();
        assert_eq!(g2.patch["drafts"]["@ob.step"], "setup");
        assert!(act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "ob-go", "unknown-step").is_none());
    }
    #[test] fn an_agent_reads_install_connect_or_connected_as() {
        let i = info("linux");
        let mut c = blank(); c["agents"]["claude"] = json!({"path": "/x/claude", "version": "2.1", "signed": "no"}); c["agents"]["codex"] = json!({"path": "/x/codex", "version": "0.9", "signed": "yes"}); c["accounts"]["codex"] = json!(["Work"]);
        c["agents"]["grok"] = json!({"path": "/x/grok", "version": "1.0", "signed": "unknown"});
        c["kicad"] = json!({"path": "/usr/bin/kicad-cli", "version": "10.0.7", "runs": true});
        c["git"] = json!(true);
        let s0 = cst(c.clone(), &[]);
        let p = at_with(&s0, json!({"@ob.step": "setup", "@ob.agents.all": "1"}), &i);
        let cl = row_of(&p, "Claude Code"); assert_eq!(cl["buttons"][0]["action"], "ob-connect"); assert!(cl["note"].as_str().unwrap().contains("Not connected"));
        assert!(row_of(&p, "Codex")["note"].as_str().unwrap().contains("Connected as Work"));
        assert_eq!(row_of(&p, "Codex")["buttons"], json!([]), "no Add another: a second, named account is Settings › Accounts' alone");
        assert!(row_of(&p, "Grok Build")["note"].as_str().unwrap().contains("grok login")); assert_eq!(row_of(&p, "Grok Build")["buttons"][0]["value"], "grok login");
        assert_eq!(p["state"], "done", "one agent signed in plus KiCad and Git");
        c["agents"]["claude"]["signed"] = json!("yes"); c["agents"]["claude"]["who"] = json!("a@b.c");
        assert!(row_of(&at_with(&cst(c.clone(), &[]), json!({"@ob.step": "setup", "@ob.agents.all": "1"}), &i), "Claude Code")["note"].as_str().unwrap().contains("Connected as a@b.c"));
        // Antigravity: signed == "yes" shows Connected (no sign-in nag), "no" shows Not signed in with copy button, "unknown" keeps the fallback hint
        c["agents"]["agy"] = json!({"path": "/x/agy", "version": "1.5.27", "signed": "yes"});
        let agy_yes = row_of(&at_with(&cst(c.clone(), &[]), json!({"@ob.step": "setup", "@ob.agents.all": "1"}), &i), "Antigravity");
        assert_eq!(agy_yes["note"], "Version 1.5.27. Connected.");
        assert_eq!(agy_yes["buttons"], json!([]));
        c["agents"]["agy"]["signed"] = json!("no");
        let agy_no = row_of(&at_with(&cst(c.clone(), &[]), json!({"@ob.step": "setup", "@ob.agents.all": "1"}), &i), "Antigravity");
        assert!(agy_no["note"].as_str().unwrap().contains("Not signed in"), "{}", agy_no["note"]);
        assert_eq!(agy_no["buttons"][0]["value"], "agy");
        // a signed-out Antigravity alone does not finish the step (Claude, Codex and the rest not ready)
        let mut alone = c.clone(); alone["agents"]["claude"]["signed"] = json!("no"); alone["agents"]["claude"]["who"] = json!("");
        for id in ["codex", "grok", "muse", "opencode", "pi", "omp"] { alone["agents"][id] = json!({}); } alone["accounts"] = json!({});
        assert_ne!(at(&cst(alone.clone(), &[]), "setup", &i, &desk())["state"], "done", "a signed-out Antigravity is not a ready agent");
        alone["agents"]["agy"]["signed"] = json!("unknown");
        assert_eq!(at(&cst(alone, &[]), "setup", &i, &desk())["state"], "done", "an Antigravity whose sign-in is unknown counts, as the other CLIs do");
        c["agents"]["agy"]["signed"] = json!("unknown");
        let agy_unk = row_of(&at_with(&cst(c, &[]), json!({"@ob.step": "setup", "@ob.agents.all": "1"}), &i), "Antigravity");
        assert!(agy_unk["note"].as_str().unwrap().ends_with("If it is not signed in yet, run agy in a terminal."), "{}", agy_unk["note"]);
        assert_eq!(agy_unk["buttons"][0]["value"], "agy");
        // Connect opens that provider's accounts panel under the list, and a step change closes it
        let o = act(&s0, "h", &sess(json!({"@ob.step": "setup"})), &i, &desk(), "/h", "ob-connect", "claude").unwrap(); assert_eq!(o.patch["drafts"]["@ob.panel"], "claude");
        assert_eq!(at_with(&s0, json!({"@ob.step": "setup", "@ob.panel": "claude"}), &i)["panel"], "claude");
        assert!(act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "ob-connect", "grok").is_none());
        let n = act(&s0, "h", &sess(json!({"@ob.step": "setup", "@ob.panel": "claude"})), &i, &desk(), "/h", "ob-next", "").unwrap(); assert_eq!(n.patch["drafts"]["@ob.panel"], "");
    }
    /// Git missing: a row on Agents and tools (and Start building) with what it costs, an Install button and the command to copy; nothing on Start
    /// building when Git is there or not checked yet; too old says the minimum.
    #[test] fn a_missing_git_is_said_with_its_cost_an_install_button_and_the_command() {
        assert_eq!(git_fix("linux", |p| p == "apt-get"), "sudo apt install git"); assert_eq!(git_fix("linux", |p| p == "dnf"), "sudo dnf install git");
        assert_eq!(git_fix("darwin", |_| false), "xcode-select --install"); assert_eq!(git_fix("darwin", |p| p == "brew"), "brew install git"); assert_eq!(git_fix("windows", |p| p == "winget"), "winget install --id Git.Git -e");
        assert!(git_fix("linux", |_| false).contains("package is git"));
        let rows = |git: Value| { let mut ch = blank(); ch["git"] = git; ch["gitFix"] = json!("sudo apt install git"); let s0 = cst(ch, &[]); let i = info("linux"); let f = Facts::of(&s0, &i); start_step(&f, &sess(json!({})), &desk(), "/h", &super::super::onboard_cloud::org_configured(&f)).rows };
        let r = rows(json!(false)); let g = r.iter().find(|x| x["label"] == "Git").expect("a Git row");
        let n = g["note"].as_str().unwrap(); assert!(n.starts_with("Not installed.") && n.contains("can be undone") && n.contains("agents do not start"), "{n}");
        assert_eq!(g["buttons"][0]["label"], "Install"); assert_eq!(g["buttons"][0]["value"], "git"); assert_eq!(g["buttons"][1]["value"], "sudo apt install git");
        assert!(!rows(json!(true)).iter().any(|x| x["label"] == "Git") && !rows(Value::Null).iter().any(|x| x["label"] == "Git"));
        // Setup step: found says the version; too old says what is needed
        let i = info("linux");
        let mut c = blank(); c["git"] = json!(true); c["gitVersion"] = json!("2.43.0");
        assert_eq!(row_of(&at(&cst(c.clone(), &[]), "setup", &i, &desk()), "Git")["note"], "Git 2.43.0.");
        c["git"] = json!(false); c["gitOld"] = json!(true); c["gitVersion"] = json!("2.20.1");
        assert!(row_of(&at(&cst(c, &[]), "setup", &i, &desk()), "Git")["note"].as_str().unwrap().starts_with("Git 2.20.1 is too old: Backplane needs 2.31 or newer."));
        // Windows: an Install button with winget and without it (Git for Windows' pinned installer), no command line to copy
        for wg in [true, false] { let mut c = blank(); c["git"] = json!(false); c["winget"] = json!(wg); let mut i = info("windows"); i["arch"] = json!("x64");
            let b = &row_of(&at(&cst(c, &[]), "setup", &i, &desk()), "Git")["buttons"]; assert_eq!(b.as_array().unwrap().len(), 1, "{b}"); assert_eq!(b[0]["label"], "Install"); }
        // Transient git probe error: does NOT claim "Not installed" or offer "Install"
        let mut c = blank(); c["git"] = json!(false); c["gitError"] = json!("git timed out after 15 s (retried once)");
        let r = row_of(&at(&cst(c, &[]), "setup", &i, &desk()), "Git");
        let n = r["note"].as_str().unwrap();
        assert!(n.contains("did not respond") && n.contains("timed out") && !n.contains("Not installed"), "{n}");
        assert_eq!(r["buttons"].as_array().unwrap().len(), 1, "{}", r["buttons"]);
        assert_eq!(r["buttons"][0]["label"], "Check again");
    }
    /// The update row says the installed version (no path) and what the new pin adds over it, from the installed runtime's capabilities.
    #[test] fn the_update_row_says_what_this_step_brings() {
        use crate::files::kicad::install::{pick, LINUX};
        let row_for = |caps: &str| { let mut i = info("linux"); i["kicad.status"] = json!("ok"); i["kicad.cli"] = json!("/h/kicad/10.99.0-bp.4/bin/kicad-cli"); i["kicad.version"] = json!("10.99.0-bp.4"); i["kicad.caps"] = json!(caps);
            let s0 = cst(blank(), &[]); let f = Facts::of(&s0, &i); setup_with(&f, &s0, &sess(json!({})), &super::super::onboard_cloud::org_configured(&f), pick("linux", "x86_64")).rows.into_iter().find(|r| r["label"] == "KiCad").unwrap() };
        let k = row_for("embed,coedit"); let n = k["note"].as_str().unwrap();
        assert_eq!(n, format!("Backplane KiCad 10.99.0-bp.4 is installed; Backplane KiCad {} is out. It fixes a DRC fault that could miss a short inside a filled zone, adds Backplane's whole library, fits the editor to a narrow pane, and no longer stops at an OpenGL notice on a computer without a GPU.", LINUX.version));
        assert!(!n.contains("/h/kicad"), "no path in the sentence"); assert_eq!(k["buttons"][0]["label"], "Update KiCad");
        assert!(row_for("api-server")["note"].as_str().unwrap().starts_with(&format!("Backplane KiCad 10.99.0-bp.4 is installed; Backplane KiCad {} is out. It fixes a DRC fault that could miss a short inside a filled zone", LINUX.version)));
        assert!(row_for("drc-zone-guard")["note"].as_str().unwrap().ends_with("is out. It adds Backplane's whole library, fits the editor to a narrow pane, and no longer stops at an OpenGL notice on a computer without a GPU."), "the safety fix is not said to a runtime that has it");
    }
    /// While KiCad downloads: its bytes over a bar, Locate and Skip quiet until asked for; when the one automatic start has passed and nothing
    /// runs, a press (continuing a kept download), never a "Downloading" that nothing does.
    #[test] fn the_kicad_download_shows_its_bytes_and_never_claims_one_that_does_not_run() {
        use crate::files::kicad::install::{pick, LINUX};
        let mb = 1u64 << 20;
        let run = json!({"state": "running", "version": LINUX.version, "note": "Downloading x", "phase": "download", "done": 312 * mb, "total": 971 * mb, "rate": 8 * mb, "eta": 82}).to_string();
        let mut i = info("linux"); i["kicad.status"] = json!("missing"); i["kicad.install"] = json!(run);
        let s0 = cst(blank(), &[]);
        let rows_for = |i: &Value, sess_: Value| { let f = Facts::of(&s0, i); setup_with(&f, &s0, &sess(sess_), &super::super::onboard_cloud::org_configured(&f), pick("linux", "x86_64")).rows };
        let rows = rows_for(&i, json!({}));
        let k = rows.iter().find(|r| r["label"] == "KiCad").unwrap();
        assert_eq!(k["note"], format!("Downloading Backplane KiCad {}: 312 of 971 MB, about 1 min left", LINUX.version));
        assert_eq!(k["progress"], json!(0.321));
        assert!(k["buttons"].as_array().unwrap().is_empty(), "nothing to press while it downloads"); assert_eq!((k["sublink"]["label"].as_str(), k["sublink"]["action"].as_str()), (Some("Use a KiCad I already have"), Some("ob-kicad-locate")));
        assert!(!rows.iter().any(|r| r["label"] == "Locate KiCad"), "no Locate while it downloads");
        assert!(rows_for(&i, json!({"@ob.kicadlocate": "1"})).iter().any(|r| r["label"] == "Locate KiCad"), "the quiet link brings it back");
        let pg = at(&s0, "setup", &i, &desk()); assert_eq!((pg["next"].as_str(), pg["quiet_next"].as_bool()), (Some("Skip step"), Some(true)));
        // with an agent already ready while KiCad downloads, Continue lets them proceed immediately
        let mut ca = blank(); ca["agents"]["claude"] = json!({"path": "/x/claude", "version": "2.1.0", "signed": "yes"});
        let pg_ready = at(&cst(ca, &[]), "setup", &i, &desk()); assert_eq!(pg_ready["next"], "Continue");
        // its checking and unpacking say so; the bar goes
        i["kicad.install"] = json!(json!({"state": "running", "version": LINUX.version, "note": "Checking the checksum"}).to_string());
        let k = rows_for(&i, json!({})).into_iter().find(|r| r["label"] == "KiCad").unwrap();
        assert_eq!(k["note"], format!("Installing Backplane KiCad {}. Checking the download.", LINUX.version)); assert!(k["progress"].is_null());
        // the automatic start has passed, nothing runs, nothing was kept: a press, not "Downloading"
        let mut i2 = info("linux"); i2["kicad.status"] = json!("missing");
        let s1 = cst(blank(), &[("onboard.kicad.auto", LINUX.version)]);
        let f1 = Facts::of(&s1, &i2);
        let x = setup_with(&f1, &s1, &sess(json!({})), &super::super::onboard_cloud::org_configured(&f1), pick("linux", "x86_64"));
        let k = x.rows.iter().find(|r| r["label"] == "KiCad").unwrap();
        assert!(!k["note"].as_str().unwrap().contains("Downloading"), "{k}"); assert_eq!(k["buttons"][0]["action"], "ob-kicad-install");
        // a kept download: continued
        let home = crate::plat::tmp::dir("ob-partial"); let part = crate::files::kicad::install::partial(&crate::files::kicad::install::parent(AsRef::<std::path::Path>::as_ref(&home)), &LINUX);
        std::fs::create_dir_all(part.parent().unwrap()).unwrap(); std::fs::write(&part, vec![0u8; 3 << 20]).unwrap();
        i2["home"] = json!(AsRef::<std::path::Path>::as_ref(&home).to_string_lossy());
        let f1 = Facts::of(&s1, &i2);
        let x = setup_with(&f1, &s1, &sess(json!({})), &super::super::onboard_cloud::org_configured(&f1), pick("linux", "x86_64"));
        let k = x.rows.iter().find(|r| r["label"] == "KiCad").unwrap();
        assert!(k["note"].as_str().unwrap().contains("stopped at 3 MB"), "{k}"); assert_eq!(k["buttons"][0]["label"], "Continue the download");
        // stopped (this hub saw it): its own words, the bar where it got to, one press, the releases page as a quiet link
        i2["kicad.install"] = json!(json!({"state": "failed", "version": LINUX.version, "note": "The download stopped at 3 of 12 MB (the connection ended before the file was whole)", "phase": "download", "done": 3 << 20, "total": 12u64 << 20}).to_string());
        let f1 = Facts::of(&s1, &i2);
        let x = setup_with(&f1, &s1, &sess(json!({})), &super::super::onboard_cloud::org_configured(&f1), pick("linux", "x86_64"));
        let k = x.rows.iter().find(|r| r["label"] == "KiCad").unwrap();
        assert_eq!(k["note"], "The download stopped at 3 of 12 MB (the connection ended before the file was whole).");
        assert_eq!(k["progress"], json!(0.25)); assert_eq!(k["buttons"].as_array().unwrap().len(), 1); assert_eq!(k["buttons"][0]["label"], "Continue the download");
        assert_eq!((k["sublink"]["label"].as_str(), k["sublink"]["action"].as_str()), (Some("Download it yourself"), Some("open-url")));
        assert!(k["tone"].is_null(), "a kept download reads as paused, not as an error: {k}");
    }
    /// What the KiCad row does for each computer and each KiCad found: the same decision `install::decide` is tested on, as the person sees it.
    #[test] fn the_kicad_row_installs_offers_or_explains_by_what_was_found() {
        use crate::files::kicad::install::{pick, LINUX};
        let step = |os: &str, arch: &str, status: &str, ins: Option<&str>| {
            let mut i = info(os); i["kicad.status"] = json!(status);
            if status != "missing" { i["kicad.cli"] = json!("/k/bin/kicad-cli"); i["kicad.version"] = json!(if status == "ok" { crate::files::kicad::install::LINUX.version } else { "10.0.6" }); }
            if let Some(s) = ins { i["kicad.install"] = json!(s); }
            let s0 = cst(blank(), &[]);
            let f = Facts::of(&s0, &i);
            let x = setup_with(&f, &s0, &sess(json!({})), &super::super::onboard_cloud::org_configured(&f), pick(os, arch));
            (Value::Array(x.rows.clone()), x.rows.iter().find(|r| r["label"] == "KiCad").cloned().unwrap())
        };
        let acts = |rows: &Value| -> Vec<String> { rows.as_array().unwrap().iter().flat_map(|r| r["buttons"].as_array().into_iter().flatten()).map(|b| s_(b, "action")).collect() };
        let (rows, k) = step("linux", "x86_64", "missing", None); assert!(k["note"].as_str().unwrap().contains(&format!("Downloading Backplane KiCad {}", crate::files::kicad::install::LINUX.version)), "{k}");
        assert!(!acts(&rows).contains(&"ob-kicad-install".to_string()), "no button to press: it starts by itself");
        let (_, r) = step("windows", "x86_64", "missing", Some(r#"{"state":"running","version":"10.99.0-bp.6","note":"Unpacking"}"#)); assert!(r["note"].as_str().unwrap().contains("Installing Backplane KiCad 10.99.0-bp.6. Unpacking"));
        let (rows, ok) = step("linux", "x86_64", "ok", Some(json!({"state": "done", "version": crate::files::kicad::install::LINUX.version, "note": "x"}).to_string().as_str())); assert!(ok["note"].as_str().unwrap().contains(crate::files::kicad::install::LINUX.version));
        assert!(!rows.to_string().contains("Locate KiCad"), "found: nothing to locate");
        let (rows, bad) = step("linux", "x86_64", "missing", Some(r#"{"state":"failed","note":"KiCad install failed: KiCad archive checksum mismatch"}"#)); assert!(acts(&rows).contains(&"ob-kicad-install".to_string()) && bad["note"].as_str().unwrap().contains("checksum mismatch") && bad["tone"] == "warn");
        let (rows, stock) = step("macos", "aarch64", "stock", None); let n = stock["note"].as_str().unwrap(); assert!(n.contains("Stock KiCad 10.0.6") && n.contains("works for viewing and export") && n.contains("adds editing"), "{n}"); assert!(acts(&rows).contains(&"ob-kicad-install".to_string()));
        assert_eq!((stock["buttons"].as_array().unwrap().len(), stock["buttons"][0]["label"].as_str(), stock["sublink"]["label"].as_str()), (1, Some("Install Backplane KiCad"), Some("Download it yourself")), "one button, the releases page a quiet link: {stock}");
        assert_eq!(bad["tone"], "warn", "a try that kept nothing is a failure: {bad}");
        let (rows, none) = step("linux", "aarch64", "missing", None); assert!(none["note"].as_str().unwrap().contains("No Backplane KiCad is published for this computer"));
        assert!(rows.to_string().contains("kicad.org") && rows.to_string().contains("\"obkicad\""), "stock download and the path field");
        assert!(LINUX.version.contains("bp."));
    }
    #[test] fn setup_is_done_when_agent_kicad_and_git_are_found() {
        let i = info("linux");
        let mut base = blank(); base["agents"]["claude"] = json!({"path": "/x/claude", "version": "2.1.0", "signed": "yes"});
        // FreeCAD still answering: Checking, with no Locate and no not-found row
        let mut w = base.clone(); w["freecad"] = json!({"path": "", "runs": false, "checking": true});
        let p = at(&cst(w, &[]), "setup", &i, &desk()); assert_eq!(row_of(&p, "FreeCAD")["note"], "Checking this machine."); assert!(!p["rows"].to_string().contains("Locate FreeCAD"));
        // no FreeCAD is still done once agent + KiCad + Git run
        let mut k = base.clone(); k["kicad"] = json!({"path": "/usr/bin/kicad-cli", "version": "10.0.7", "runs": true}); k["git"] = json!(true);
        assert_eq!(at(&cst(k, &[]), "setup", &i, &desk())["state"], "done", "no FreeCAD is still done");
        let mut c = base.clone(); c["kicad"] = json!({"path": "/usr/bin/kicad-cli", "version": "10.0.7", "runs": true});
        let p = at(&cst(c.clone(), &[]), "setup", &i, &desk()); assert_eq!(p["state"], "todo"); assert!(p["rows"].to_string().contains("Locate FreeCAD")); assert!(!p["rows"].to_string().contains("Locate KiCad"));
        c["freecad"] = json!({"path": "/x/freecadcmd", "version": "1.0.2", "runs": true});
        assert_eq!(at(&cst(c.clone(), &[]), "setup", &i, &desk())["state"], "todo", "git not found yet");
        c["git"] = json!(true);
        let p = at(&cst(c.clone(), &[]), "setup", &i, &desk()); assert_eq!(p["state"], "done"); assert_eq!(p["next"], "Next");
        // done, with SolidCraft still to install: Next is the one accent, Install SolidCraft is quiet
        let mut si = i.clone(); si["solidcraft.runtime"] = json!(json!({"offer": {"available": true, "window": true, "version": "0.50.0", "size": 228331854u64, "from": "github.com/tangency-labs/solidcraft", "folder": "/h/.backplane/solidcraft"}}).to_string());
        let q = at(&cst(c.clone(), &[]), "setup", &si, &desk()); assert_eq!(row_of(&q, "SolidCraft")["buttons"][0]["action"], "ob-solidcraft-install", "{}", q["rows"]);
        assert!(q["rows"].as_array().unwrap().iter().flat_map(|r| r["buttons"].as_array().into_iter().flatten()).all(|b| b["on"] != true), "{}", q["rows"]); assert_eq!(q["quiet_next"], false);
        assert!(row_of(&p, "FreeCAD")["note"].as_str().unwrap().contains("1.0.2"));
        let mut b = blank(); b["freecad"] = json!({"path": "/x/freecadcmd", "runs": false, "why": "exit code 1"});
        let f = row_of(&at(&cst(b, &[]), "setup", &i, &desk()), "FreeCAD"); assert!(f["note"].as_str().unwrap().contains("exit code 1")); assert_eq!(f["tone"], "warn");
        // Windows: an Install button with winget and without it (then the hub runs FreeCAD's pinned installer); never only the download page
        let w = |winget: bool| { let mut ch = blank(); ch["winget"] = json!(winget); let mut i = info("windows"); i["arch"] = json!("x64"); at(&cst(ch, &[]), "setup", &i, &desk())["rows"].to_string() };
        for g in [true, false] { assert!(w(g).contains("\"ob-install\",\"value\":\"freecad\""), "winget {g}"); assert!(!w(g).contains("freecad.org"), "winget {g}"); }
        // its download shows a bar on the step
        let mut ch = blank(); ch["winget"] = json!(false); let mut i = info("windows"); i["arch"] = json!("x64");
        i["onboard.installs"] = json!(json!({"freecad": {"state": "running", "note": "Downloading FreeCAD 1.1.4: 100 of 495 MB", "progress": 0.2}}).to_string());
        let f = row_of(&at(&cst(ch, &[]), "setup", &i, &desk()), "FreeCAD"); assert_eq!(f["progress"], json!(0.2)); assert!(f["note"].as_str().unwrap().contains("100 of 495 MB"), "{f}");
    }
    #[test] fn windows_without_git_downloads_kicad_itself() {
        let rows = |os: &str, git: bool| { let mut ch = blank(); ch["git"] = json!(git); ch["winget"] = json!(true); let mut i = info(os); i["arch"] = json!("x64"); i["kicad.status"] = json!("missing"); at(&cst(ch, &[]), "setup", &i, &desk()) };
        let p = rows("windows", false);
        assert!(row_of(&p, "KiCad")["note"].as_str().unwrap().starts_with("Not found. Downloading Backplane KiCad"), "{p}");
        for (os, git) in [("windows", false), ("windows", true), ("linux", false)] { assert!(!rows(os, git)["rows"].to_string().contains("Git for Windows"), "{os} {git}") }
    }
    #[test] fn welcome_offers_equal_weight_choice_and_local_advances_to_setup() {
        let (s0, i) = (cst(blank(), &[]), info("linux"));
        let p = at(&s0, "welcome", &i, &desk());
        assert_eq!((p["title"].as_str(), p["counter"].as_str(), p["next"].as_str()), (Some("Welcome to Backplane"), Some("1 of 3"), Some("")), "Choice has no competing footer Next");
        assert_ne!(p["state"], "done"); assert_eq!(p["open_url"], "");
        assert_eq!(p["choice_cards"].as_array().unwrap().len(), 2, "equal-weight Enterprise and Local cards");
        for a in ["ob-next", "ob-cloud-local"] {
            let o = act(&s0, "h", &sess(json!({"@ob.step": "welcome"})), &i, &desk(), "/h", a, "").unwrap();
            assert_eq!(setting_of(&o, "onboard.cloud").as_deref(), Some("local"), "{a}"); assert_eq!(o.patch["drafts"]["@ob.step"], "setup", "{a}");
            assert!(sent(&o, "enterprise.act").is_empty(), "staying local asks the cloud nothing");
        }
        assert!(act(&s0, "h", &sess(json!({"@ob.step": "setup"})), &i, &desk(), "/h", "ob-cloud-local", "").is_none(), "only from welcome");
        // the server address is kept as typed, and goes with the sign-in
        let f = act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "bfield", "obcloudurl\u{1f}https://cloud.example.com").unwrap(); assert_eq!(f.patch["drafts"]["@f.obcloudurl"], "https://cloud.example.com");
        let o = act(&s0, "h", &sess(json!({"@ob.step": "welcome", "@f.obcloudurl": "https://cloud.example.com"})), &i, &desk(), "/h", "ob-cloud-signin", "github").unwrap();
        assert_eq!(sent(&o, "enterprise.act")[0], json!({"action": "enterprise-login", "value": "github", "fields": {"ent_url": "https://cloud.example.com", "ent_org": ""}}));
        // a sign-in in flight: its page is what the desktop opens; signed in: done
        let mut j = i.clone(); j["enterprise"] = json!(json!({"signedIn": false, "login": {"url": "https://cloud.example.com/start"}}).to_string());
        assert_eq!(at(&s0, "welcome", &j, &desk())["open_url"], "https://cloud.example.com/start"); assert_eq!(at(&s0, "setup", &j, &desk())["open_url"], "");
        let mut k = i.clone(); k["enterprise.status"] = json!(json!({"connected": true, "email": "alex@example.com"}).to_string());
        assert_eq!(at(&s0, "welcome", &k, &desk())["state"], "done");
    }

    #[test] fn enterprise_auto_skips_org_managed_steps_and_reverses_on_signout() {
        let s0 = cst(blank(), &[]);
        // Full Enterprise seat with org-managed providers -> hides local agents inside setup, keeps design tools
        let mut ent = info("linux");
        ent["enterprise.status"] = json!(json!({"connected": true, "email": "alex@example.com", "org_name": "Acme", "seat_tier": "enterprise_full"}).to_string());
        ent["enterprise.policy"] = json!(json!({"enforced": true, "status": "active", "seatTier": "enterprise_full", "constraints": {"allowedProviders": ["anthropic"]}}).to_string());
        let p = at(&s0, "welcome", &ent, &desk());
        assert_eq!(ids(&p), vec!["welcome", "setup", "start"]);
        assert_eq!(p["org_configured"]["summary"], "Providers and policy set by Acme.");
        let setup_ent = at(&s0, "setup", &ent, &desk());
        assert_eq!(setup_ent["title"], "Design tools");
        assert_eq!(row_of(&setup_ent, "Coding agents")["note"], "Managed by Acme.");
        // Next from welcome jumps directly to setup
        let o = act(&s0, "h", &sess(json!({"@ob.step": "welcome"})), &ent, &desk(), "/h", "ob-next", "").unwrap();
        assert_eq!(o.patch["drafts"]["@ob.step"], "setup");
        // Start screen carries single org summary line
        let start_ent = at(&s0, "start", &ent, &desk());
        assert_eq!(start_ent["body"], "Providers and policy set by Acme.");
        assert_eq!(start_ent["org_configured"]["summary"], "Providers and policy set by Acme.");
        // Bot-Only seat + managed providers -> skips setup completely (2 steps total!)
        let mut bot = info("linux");
        bot["enterprise.status"] = json!(json!({"connected": true, "email": "sam@example.com", "org_name": "Acme", "seat_tier": "bot_only", "cloud_bot_home": true}).to_string());
        bot["enterprise.policy"] = json!(json!({"enforced": true, "status": "active", "seatTier": "bot_only", "constraints": {"allowedProviders": ["anthropic"]}}).to_string());
        assert_eq!(ids(&at(&s0, "welcome", &bot, &desk())), vec!["welcome", "start"]);
        assert_eq!(at(&s0, "start", &bot, &desk())["title"], "Your assistant");
        // Signing out restores all steps deterministically
        let local_p = at(&s0, "welcome", &info("linux"), &desk());
        assert_eq!(ids(&local_p), STEPS);
        assert!(local_p["org_configured"].is_null());
        // Fail-closed revoked policy never skips steps and marks welcome NOT done
        let mut rev = info("linux");
        rev["enterprise.status"] = json!(json!({"connected": true, "email": "alex@example.com", "org_name": "Acme"}).to_string());
        rev["enterprise.policy"] = json!(json!({"status": "revoked", "error": "Revoked"}).to_string());
        let rev_p = at(&s0, "welcome", &rev, &desk());
        assert_eq!(ids(&rev_p), STEPS);
        assert_ne!(rev_p["state"], "done", "revoked policy must not be marked done");
    }
    #[test] fn start_step_combines_project_first_task_assistant_alwayson_and_atomic_launch() {
        let mut c = blank(); c["agents"]["claude"] = json!({"path": "/x/claude", "version": "2.1.0", "signed": "yes"});
        let (s0, i) = (cst(c, &[]), info("linux"));
        let p = at(&s0, "start", &i, &desk());
        assert_eq!(row_of(&p, "Project folder")["fields"][0]["value"], "~/Backplane/first-board", "short enough for the box");
        assert_eq!(first_board_shown(r"C:\Users\ann"), r"C:\Users\ann\Backplane\first-board", "no ~ on Windows");
        assert_eq!(first_board(r"C:\Users\ann"), r"C:\Users\ann\Backplane\first-board", "Windows separators throughout");
        assert_eq!(root_shown("E:/bpqa/home/Backplane/first-board"), r"E:\bpqa\home\Backplane\first-board", "a made project's folder, as Windows writes it");
        assert_eq!(root_shown(r"\\srv\share/x"), r"\\srv\share\x");
        assert_eq!(root_shown("/home/x/Backplane/first-board"), "/home/x/Backplane/first-board");
        assert_eq!(row_of(&p, "Pair a phone")["buttons"][0]["action"], "device-invite");
        assert_eq!(p["starters"].as_array().unwrap().len(), 3);
        assert_eq!(p["guide"].as_array().unwrap().len(), 4);
        assert_eq!(p["next"], "Create project and open");
        // Clicking a starter fills obfirst and flips CTA to Create and start
        let st_pick = act(&s0, "h", &sess(json!({"@ob.step": "start"})), &i, &desk(), "/home/x", "ob-starter", "Create a 2-layer USB-C blinky board").unwrap();
        assert_eq!(st_pick.patch["drafts"]["@f.obfirst"], "Create a 2-layer USB-C blinky board");
        let p2 = at_with(&s0, json!({"@ob.step": "start", "@f.obfirst": "Create a 2-layer USB-C blinky board"}), &i);
        assert_eq!(p2["next"], "Create and start");
        // the assistant: what it is for, and a name box of its own that starts empty (no name is chosen for the person)
        let a = row_of(&p, "Your assistant");
        assert_eq!(a["note"], super::super::onboard_uber::ROLE);
        for said in ["main way to use Backplane", "create and coordinate threads across your projects", "persistent memory", "projects, preferences, and context"] { assert!(a["note"].as_str().unwrap().contains(said), "{said:?}"); }
        assert_eq!(a["buttons"][0]["label"], "Customize");
        assert!(a["fields"].is_null(), "the explanation has the row to itself");
        let n = row_of(&p, "Name");
        assert_eq!((n["fields"][0]["name"].as_str(), n["fields"][0]["value"].as_str(), n["fields"][0]["hint"].as_str()), (Some("obubername"), Some(""), Some("Name your assistant")));
        assert_eq!(n["note"], "Left blank, it is named Assistant.");
        let labels: Vec<&str> = p["rows"].as_array().unwrap().iter().filter_map(|r| r["label"].as_str()).collect();
        assert_eq!(labels.iter().position(|l| *l == "Name"), labels.iter().position(|l| *l == "Your assistant").map(|x| x + 1), "the name box sits right under what the assistant is");
        assert!(!p.to_string().contains("Bub"), "no name of ours anywhere in the step");
        assert!(p["guide"][2]["desc"].as_str().unwrap().contains("coordinate threads across projects"));
        // One atomic finish creates the assistant (left unnamed: Assistant), sets alwayson=here, creates project with first task, arms @want.new, and marks onboard.done=1
        let fin = act(&s0, "h", &sess(json!({"@ob.step": "start", "@f.obfirst": "make a blinky"})), &i, &desk(), "/home/x", "ob-finish", "").unwrap();
        assert!(ended("ob-finish", &fin.patch));
        assert_eq!(setting_of(&fin, "onboard.done").as_deref(), Some("1"));
        assert_eq!(setting_of(&fin, super::super::onboard_alwayson::CHOICE).as_deref(), Some("here"));
        assert_eq!(sent(&fin, "bots.create")[0]["name"], "Assistant");
        assert_eq!(sent(&fin, "project.new")[0]["path"], "/home/x/Backplane/first-board");
        assert_eq!(sent(&fin, "project.new")[0]["orAdd"], true);
        assert_eq!(sent(&fin, "project.new")[0]["text"], "make a blinky");
        assert!(!s(&fin.patch["drafts"], "@want.new").is_empty());
        // Invalid folder stays on step with inline error
        let bad = act(&s0, "h", &sess(json!({"@ob.step": "start", "@f.obproject": "here"})), &i, &desk(), "/home/x", "ob-finish", "").unwrap();
        assert!(!ended("ob-finish", &bad.patch));
        assert!(s(&bad.patch["drafts"], "@ob.project.err").contains("full path"));
        // Skip project still ensures the assistant and finishes setup cleanly
        let sk = act(&s0, "h", &sess(json!({"@ob.step": "start"})), &i, &desk(), "/home/x", "ob-skip-project", "").unwrap();
        assert!(ended("ob-skip-project", &sk.patch));
        assert!(sent(&sk, "project.new").is_empty());
        assert_eq!(sent(&sk, "bots.create")[0]["name"], "Assistant");
        // a name typed in the box is the name it gets, on Finish and on Skip project alike; spaces around it and a box of only spaces are a blank
        for (typed, made) in [("Mochi", "Mochi"), ("  Mochi ", "Mochi"), ("   ", "Assistant"), ("", "Assistant")] {
            for press in ["ob-finish", "ob-skip-project", "ob-next"] {
                let o = act(&s0, "h", &sess(json!({"@ob.step": "start", "@f.obubername": typed})), &i, &desk(), "/home/x", press, "").unwrap();
                assert_eq!(sent(&o, "bots.create"), vec![json!({"name": made, "uber": true, "color": ""})], "{typed:?} on {press}");
            }
        }
        // a name that cannot be a bot's: nothing is made, the step stays, and the box says why (the row is not opened into the cat's control)
        let bad_name = act(&s0, "h", &sess(json!({"@ob.step": "start", "@f.obubername": "two words"})), &i, &desk(), "/home/x", "ob-finish", "").unwrap();
        assert!(sent(&bad_name, "bots.create").is_empty() && sent(&bad_name, "project.new").is_empty() && !ended("ob-finish", &bad_name.patch));
        assert_eq!(bad_name.patch["drafts"], json!({"@ob.uber.err": "Use 1 to 24 letters, digits, - or _."}));
        let said = row_of(&at_with(&s0, json!({"@ob.step": "start", "@f.obubername": "two words", "@ob.uber.err": "Use 1 to 24 letters, digits, - or _."}), &i), "Name");
        assert_eq!((said["note"].as_str(), said["tone"].as_str(), said["fields"][0]["value"].as_str()), (Some("Use 1 to 24 letters, digits, - or _."), Some("warn"), Some("two words")));
        // typing a new name takes the refusal away
        let retyped = act(&s0, "h", &sess(json!({"@ob.step": "start", "@ob.uber.err": "x"})), &i, &desk(), "/home/x", "bfield", "obubername\u{1f}Mochi").unwrap();
        assert_eq!(retyped.patch["drafts"], json!({"@f.obubername": "Mochi", "@ob.uber.err": ""}));
        // a home where a bot already has the default name: the next one free, never a refusal the person did not cause
        let mut taken = s0.clone(); taken.apply(&json!({"$": "BotSet", "id": "b9", "name": "assistant", "thread": "t9", "look": 1, "persona": "", "at": 3}));
        let o = act(&taken, "h", &sess(json!({"@ob.step": "start"})), &i, &desk(), "/home/x", "ob-finish", "").unwrap();
        assert_eq!(sent(&o, "bots.create")[0]["name"], "Assistant2");
        // Customize expands cat picker + Always-on choices inline
        let ex = act(&s0, "h", &sess(json!({"@ob.step": "start"})), &i, &desk(), "/home/x", "ob-extra", "uber").unwrap();
        assert_eq!(ex.patch["drafts"]["@ob.extra.uber"], "1");
        let open_ex = at_with(&s0, json!({"@ob.step": "start", "@ob.extra.uber": "1"}), &i);
        assert!(open_ex["rows"].as_array().unwrap().iter().any(|r| r["kind"] == "cat"));
        assert!(open_ex["rows"].as_array().unwrap().iter().any(|r| r["label"] == "Stay on this computer"));
        // one name box at a time: opened, the name is typed in the cat's control (the same draft), and the row above keeps the explanation
        let folded = row_of(&open_ex, "Your assistant");
        assert!(folded["fields"].is_null() && folded["buttons"][0]["label"] == "Hide" && folded["note"] == super::super::onboard_uber::ROLE, "{folded}");
        assert_eq!(open_ex["rows"].as_array().unwrap().iter().flat_map(|r| r["fields"].as_array().into_iter().flatten()).filter(|f| f["name"] == "obubername").count(), 1);
        // Existing project + first message starts a turn via project.start
        let mut s1 = s0.clone(); s1.apply(&json!({"$":"ProjectCreated","id":"p1","title":"first-board","root":"/h/Backplane/first-board","at":1}));
        let p_ex = at(&s1, "start", &i, &desk()); assert_eq!(p_ex["state"], "done"); assert_eq!(p_ex["next"], "Open workspace");
        let t = act(&s1, "h", &sess(json!({"@ob.step": "start", "@f.obfirst": "make a blinky"})), &i, &desk(), "/h", "ob-finish", "").unwrap();
        let m = &sent(&t, "project.start")[0]; assert_eq!((m["project"].as_str(), m["text"].as_str()), (Some("p1"), Some("make a blinky")));
        // Pair a phone QR code renders cleanly
        let link = sess(json!({"@ob.step": "start", "@invite": json!({"link": "http://127.0.0.1:3800/pair#invite=x", "code": "ABCD2345", "localOnly": true}).to_string()}));
        let q = page(&s0, &link, &i, &desk(), "/h"); assert!(row_of(&q, "Pair a phone")["qr"].is_array()); assert_eq!(row_of(&q, "Only this computer")["tone"], "warn");
    }
    #[test] fn an_old_setup_stays_done_and_a_half_done_one_resumes_at_the_mapped_step() {
        let i = info("linux");
        assert!(!due(&st(&[("onboard.done", "1")]), &sess(json!({}))), "finished the old one: done");
        let mut c = blank(); c["agents"]["claude"] = json!({"path": "/x", "version": "2", "signed": "yes"});
        // Legacy "tools" resumes on "setup"
        let half = cst(c.clone(), &[("onboard.step", "tools"), ("onboard.cloud", "local")]);
        assert!(due(&half, &sess(json!({}))));
        assert_eq!(page(&half, &sess(json!({})), &i, &desk(), "/h")["id"], "setup");
        // Legacy "project" resumes on "start"
        let half2 = cst(c.clone(), &[("onboard.step", "project"), ("onboard.cloud", "local")]);
        assert_eq!(page(&half2, &sess(json!({})), &i, &desk(), "/h")["id"], "start");
        // Unknown old id falls back to first step not done
        let fresh_ids = cst(c, &[("onboard.step", "palette")]);
        assert_eq!(page(&fresh_ids, &sess(json!({})), &i, &desk(), "/h")["id"], "welcome");
        let o = act(&half, "h", &sess(json!({})), &i, &desk(), "/h", "ob-next", "").unwrap(); assert_eq!(setting_of(&o, "onboard.step").as_deref(), Some("start"));
        let r = act(&half, "h", &sess(json!({"@ob.closed": "1"})), &i, &desk(), "/h", "ob-open", "resume").unwrap(); assert_eq!(r.patch["drafts"]["@ob.step"], "setup");
    }
    #[test] fn the_import_card_runs_without_a_close_and_ends_with_the_summary_until_seen() {
        let run = json!({"state":"running","phase":"writing","what":"Writing projects and threads","done":4000,"total":9000,"pct":60,"eta_s":75,"projects":[3,12],"threads":[40,300],"current":"Nordic \u{b7} Pick a regulator"});
        let c = import_card(&run, false, false).unwrap(); assert_eq!(c["buttons"], json!([]), "no way out while it runs"); assert_eq!(c["pct"], 60);
        let lines = c["lines"].to_string(); assert!(lines.contains("3 of 12 projects") && lines.contains("40 of 300 threads") && lines.contains("Now: Nordic") && lines.contains("About 2 min left"), "{lines}");
        let done = json!({"state":"done","at":77,"counts":{"projects":2,"threads":3,"messages":9,"lines":20},"notes":[],"elapsed_s":12,"secrets":false});
        let d = import_card(&done, false, false).unwrap(); assert_eq!(d["body"], "2 projects and 3 threads with 9 messages."); assert_eq!(d["buttons"][0]["value"], "ack:77");
        assert!(import_card(&done, true, false).is_none(), "seen: gone");
        let failed = json!({"state":"failed","from":"/h/.backplane-bend","why":"The 0.14 log could not be read: denied"});
        let f = import_card(&failed, false, false).unwrap(); assert!(f["body"].as_str().unwrap().contains("Your 0.14 data in /h/.backplane-bend is untouched")); assert_eq!(f["buttons"][0]["value"], "retry");
        assert!(import_card(&failed, false, true).is_none(), "put off for now");
        let st = cst(blank(), &[]); let i = json!({"import.v014": done.to_string()});
        let o = act(&st, "h", &sess(json!({})), &i, &desk(), "/h", "ob-import", "ack:77").unwrap();
        let sent: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap(); assert_eq!((sent["p"]["key"].as_str(), sent["p"]["value"].as_str()), (Some("import.v014.ack"), Some("77")));
        // the phones' card presses work, from a phone too
        assert!(act(&st, "h", &sess(json!({})), &i, &phone_c(), "/h", "ob-import", "later").is_some());
    }
    #[test] fn each_import_press_asks_the_hub() {
        let st = cst(blank(), &[]);
        let mut i = info("linux"); i["import.v014"] = json!(json!({"state":"found","from":"/h/.backplane-bend"}).to_string());
        for (v, op, secrets) in [("scan", "scan", false), ("run", "run", false), ("run-secrets", "run", true)] {
            let o = act(&st, "h", &sess(json!({})), &i, &desk(), "/h", "ob-import", v).unwrap();
            let sent: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!((sent["m"].as_str(), sent["p"]["op"].as_str(), sent["p"]["secrets"].as_bool()), (Some("import.v014"), Some(op), Some(secrets)));
        }
        assert!(act(&st, "h", &sess(json!({})), &i, &desk(), "/h", "ob-import", "rm").is_none());
        let done = json!({"import.v014": json!({"state":"done","counts":{"projects":2,"threads":3,"messages":9,"lines":20},"notes":[{"k":"runs","n":4}]}).to_string()});
        let r = import_rows(&done); assert_eq!(r[0]["note"], "2 projects and 3 threads with 9 messages."); assert_eq!(r[1]["label"], "Import again"); assert!(r[2]["note"].as_str().unwrap().starts_with("4 mail runs stay in 0.14"));
        assert!(import_note(&json!({"k":"runs","n":1})).1.starts_with("1 mail run stays")); assert!(import_note(&json!({"k":"routines-off","n":1})).1.starts_with("1 routine arrives"));
        assert_eq!(import_counted(&json!({"lines": 86, "parents": 86})), "86 subagent threads under the threads that started them.");
        assert_eq!(import_counted(&json!({"projects": 1, "threads": 3, "messages": 9, "parents": 1})), "1 project and 3 threads with 9 messages.");
    }
    /// Every URL a step can show, on each system.
    fn all_urls() -> Vec<String> {
        fn walk(v: &Value, out: &mut Vec<String>) { match v { Value::String(t) if t.starts_with("https://") && !t.contains(' ') => out.push(t.clone()), Value::Array(a) => a.iter().for_each(|x| walk(x, out)), Value::Object(o) => o.values().for_each(|x| walk(x, out)), _ => {} } }
        let mut out = vec![];
        for os in ["linux", "darwin", "windows"] { for winget in [false, true] {
            let mut ch = blank(); ch["winget"] = json!(winget);
            let (s0, mut i) = (cst(ch, &[]), info(os)); i["arch"] = json!("x64");
            for id in STEPS { walk(&at_with(&s0, json!({"@ob.step": id, "@ob.more": "1", "@ob.extra.uber": "1"}), &i), &mut out); }
            i["kicad.status"] = json!("stock"); walk(&at(&s0, "setup", &i, &desk()), &mut out);
        } }
        out.sort(); out.dedup(); out
    }
    #[test] fn every_agent_and_tool_has_a_button_or_a_page_on_each_system() {
        for os in ["linux", "darwin", "windows"] {
            let (s0, mut i) = (cst(blank(), &[]), info(os)); i["arch"] = json!("x64");
            let p = at_with(&s0, json!({"@ob.step": "setup", "@ob.more": "1", "@ob.agents.all": "1"}), &i);
            for r in p["rows"].as_array().unwrap().iter().filter(|r| !matches!(r["label"].as_str(), Some("More agents" | "Check again" | "Spend budget" | "SolidCraft" | "Locate KiCad" | "Locate FreeCAD"))) { assert!(!r["buttons"].as_array().unwrap().is_empty(), "{os}: {r}"); }
            for l in ["KiCad", "FreeCAD"] { assert!(!row_of(&p, l)["buttons"].as_array().unwrap().is_empty(), "{os}: {l}"); }
        }
        let ob = |os: &str, tool: &str| { let mut i = info(os); i["arch"] = json!("x64"); at(&cst(blank(), &[]), "setup", &i, &desk())["rows"].to_string().contains(&format!("\"ob-install\",\"value\":\"{tool}\"")) };
        for os in ["linux", "darwin", "windows"] { assert!(ob(os, "claude") && ob(os, "codex") && ob(os, "grok"), "{os}"); }
        assert!(all_urls().iter().all(|u| u.starts_with("https://")));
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
    #[test] fn no_internal_words() {
        let mut every = String::new();
        for os in ["linux", "darwin"] { let (s0, i) = (cst(blank(), &[]), info(os)); for id in STEPS { every.push_str(&at(&s0, id, &i, &desk()).to_string()); } }
        for bad in ["Bend", "hub home", "hub's home", "guard", "mirror", "PeerTable", "far thread", "Bots page", "Skip all of setup"] { assert!(!every.contains(bad), "{bad:?} in the steps"); }
        assert_eq!(at(&cst(blank(), &[]), "welcome", &info("linux"), &desk())["choices"].as_array().unwrap().len(), 0, "End setup is the footer's, not a second button");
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
    #[test] fn next_on_an_unfinished_task_says_skip_step_and_records_it() {
        let (s0, i) = (cst(blank(), &[]), info("linux"));
        let p = at(&s0, "setup", &i, &desk()); assert_eq!(p["next"], "Skip step"); assert_eq!(p["state"], "todo");
        let o = act(&s0, "h", &sess(json!({"@ob.step": "setup"})), &i, &desk(), "/h", "ob-next", "").unwrap();
        assert_eq!(setting_of(&o, "onboard.skipped").as_deref(), Some("setup")); assert_eq!(setting_of(&o, "onboard.step").as_deref(), Some("start")); assert_eq!(o.patch["drafts"]["@ob.step"], "start");
        assert_eq!(at(&cst(blank(), &[("onboard.skipped", "setup")]), "setup", &i, &desk())["state"], "skipped");
    }
    #[test] fn finish_later_keeps_the_step_and_end_setup_is_final() {
        let (s0, i) = (cst(blank(), &[]), info("linux"));
        let o = act(&s0, "h", &sess(json!({"@ob.step": "setup"})), &i, &desk(), "/h", "ob-skip", "").unwrap();
        assert_eq!(setting_of(&o, "onboard.step").as_deref(), Some("setup")); assert_eq!(o.patch["drafts"]["@ob.closed"], "1"); assert_eq!(setting_of(&o, "onboard.done"), None);
        let begun = cst(blank(), &[("onboard.step", "setup")]);
        assert_eq!(at(&begun, "", &i, &desk())["id"], "setup", "the next launch opens where it stopped");
        assert_eq!(resume(&begun, &sess(json!({"@ob.closed": "1"})))["action"], "ob-open");
        let e = act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "ob-end", "").unwrap(); assert_eq!(setting_of(&e, "onboard.done").as_deref(), Some("1")); assert!(ended("ob-end", &e.patch));
        let k = act(&s0, "h", &sess(json!({"@ob.step": "setup"})), &i, &desk(), "/h", "ob-skip", "").unwrap(); assert!(!ended("ob-skip", &k.patch), "Finish later keeps the step");
    }
    #[test] fn start_ends_setup_and_settings_runs_it_again_from_the_start() {
        let (s0, i) = (cst(blank(), &[]), info("linux"));
        let o = act(&s0, "h", &sess(json!({"@ob.step": "start"})), &i, &desk(), "/h", "ob-next", "").unwrap(); assert_eq!(setting_of(&o, "onboard.done").as_deref(), Some("1")); assert!(ended("ob-next", &o.patch));
        let n = act(&s0, "h", &sess(json!({"@ob.step": "setup"})), &i, &desk(), "/h", "ob-next", "").unwrap(); assert!(!ended("ob-next", &n.patch), "a step on is not the end");
        let fin = cst(blank(), &[("onboard.done", "1")]);
        assert_eq!(settings_rows(&fin, &sess(json!({})), &i, &desk(), "/h")[0]["buttons"][0]["label"], "Run setup again");
        let r = act(&fin, "h", &sess(json!({})), &i, &desk(), "/h", "ob-open", "start").unwrap();
        assert_eq!(r.patch["drafts"]["@ob.open"], "1"); assert_eq!(r.patch["drafts"]["@ob.step"], "welcome"); assert_eq!(r.patch["open"]["settings"], false);
        assert_eq!(sent(&r, "onboard.check").len(), 1, "a rerun detects what is done again");
        assert_eq!(land(&cst(blank(), &[])), None, "no thread, nowhere to land");
    }
    #[test] fn replay_forgets_the_progress_and_opens_the_first_step() {
        let i = info("linux");
        let fin = cst(blank(), &[("onboard.done", "1"), ("onboard.skipped", "tools"), ("onboard.seen", "welcome"), ("onboard.step", "")]);
        let r = act(&fin, "h", &sess(json!({"@ob.closed": "1"})), &i, &desk(), "/h", "ob-replay", "").unwrap();
        for k in ["onboard.done", "onboard.skipped", "onboard.seen"] { assert_eq!(setting_of(&r, k).as_deref(), Some(""), "{k}"); }
        assert_eq!(setting_of(&r, "onboard.step").as_deref(), Some("welcome"));
        assert_eq!((r.patch["drafts"]["@ob.open"].as_str(), r.patch["drafts"]["@ob.closed"].as_str(), r.patch["drafts"]["@ob.step"].as_str()), (Some("1"), Some(""), Some("welcome")));
    }
    #[test] fn a_typed_path_is_used_and_checked() {
        let (s0, i) = (cst(blank(), &[]), info("linux"));
        let o = act(&s0, "h", &sess(json!({"@f.obfreecad": " /opt/fc/freecadcmd "})), &i, &desk(), "/h", "ob-freecad", "").unwrap();
        assert_eq!(setting_of(&o, "freecad.path").as_deref(), Some("/opt/fc/freecadcmd")); assert_eq!(sent(&o, "onboard.check")[0]["freecad"], "/opt/fc/freecadcmd");
        let f = act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "bfield", "obaonkey\u{1f}x").unwrap(); assert_eq!(f.patch["drafts"]["@f.obaonkey"], "x", "step 4's fields are kept");
    }
    #[test] fn usage_off_writes_the_real_choice() {
        let (s0, i) = (cst(blank(), &[]), info("linux"));
        let o = act(&s0, "h", &sess(json!({})), &i, &desk(), "/h", "ob-usage", "off").unwrap(); assert_eq!(setting_of(&o, "telemetry.share").as_deref(), Some("off"));
        assert_eq!(row_of(&at(&cst(blank(), &[("onboard.usage", "on")]), "welcome", &i, &desk()), "Share anonymous usage")["buttons"][0]["on"], true);
    }

    /// Every word setup can show, on each system, against the rules of the unslop skill.
    fn all_text() -> Vec<String> {
        fn walk(v: &Value, out: &mut Vec<String>) { match v { Value::String(t) => out.push(t.clone()), Value::Array(a) => a.iter().for_each(|x| walk(x, out)), Value::Object(o) => for (k, x) in o { if !matches!(k.as_str(), "action" | "value" | "id" | "state" | "group" | "panel" | "qr" | "name") { walk(x, out) } }, _ => {} } }
        let mut out = vec![];
        let mut full = blank(); full["agents"]["claude"] = json!({"path": "/x", "version": "1", "signed": "no"}); full["agents"]["agy"] = json!({"path": "/x/agy", "version": "1.5.27", "signed": "no"}); full["agents"]["grok"] = json!({"path": "/x", "version": "1"}); full["kicad"] = json!({"path": "/x", "runs": false, "why": "exit code 1"}); full["freecad"] = json!({"path": "/x", "version": "1", "runs": true});
        let mut agy_ok = full.clone(); agy_ok["agents"]["agy"]["signed"] = json!("yes");
        for os in PLATFORMS.iter().map(|p| p.id) { for checks in [blank(), full.clone(), agy_ok.clone()] { for aon in ["here", "boat", "machine"] {
            let i = info(os); let s0 = cst(checks.clone(), &[]);
            for id in STEPS { walk(&at_with(&s0, json!({"@ob.step": id, "@ob.more": "1", "@ob.agents.all": "1", "@ob.extra.uber": "1", "@ob.aon": aon}), &i), &mut out); }
            for r in settings_rows(&s0, &sess(json!({})), &i, &desk(), "/h") { walk(&r, &mut out); }
        } } }
        walk(&Value::Array(settings_rows(&st(&[]), &sess(json!({})), &info("linux"), &phone_c(), "/h")), &mut out);
        for st in import_samples() { walk(&Value::Array(import_rows(&st)), &mut out); walk(&at(&cst(blank(), &[]), "welcome", &st, &desk()), &mut out); }
        walk(&Value::Array(import_rows(&json!({}))), &mut out);
        for v in [json!({"state":"running","phase":"writing","what":"Writing projects and threads","done":4000,"total":9000,"pct":60,"eta_s":75,"projects":[3,12],"threads":[40,300],"current":"Nordic","from":"/f"}), json!({"state":"running","phase":"reading","what":"Reading the 0.14 log","done":1<<20,"total":9<<20,"pct":3,"eta_s":null}), json!({"state":"running","phase":"copying","what":"Copying","done":25,"total":0,"eta_s":5})] { walk(&import_card(&v, false, false).unwrap(), &mut out); }
        for st in import_samples() { let v: Value = serde_json::from_str(st["import.v014"].as_str().unwrap()).unwrap(); if let Some(c) = import_card(&v, false, false) { walk(&c, &mut out); } }
        out.sort(); out.dedup(); out
    }
    /// Every state the import shows, with every note it can carry.
    fn import_samples() -> Vec<Value> {
        let notes = json!([{"k":"runs","n":12644},{"k":"routines-off","n":3},{"k":"machines"},{"k":"keys-stay"},{"k":"google"},{"k":"clashes","n":1},{"k":"fresh"},{"k":"running"},
            {"k":"bot-folder","name":"Bub","gb":46,"path":"/home/a/.backplane-bend/bots/b1"},{"k":"copy-failed","path":"/x","why":"no space left"},{"k":"sign-in","names":["Work"]},{"k":"accounts-later"},{"k":"vault-failed","why":"its key file is missing"}]);
        let c = json!({"projects":12,"threads":1045,"messages":170677,"bots":6,"memories":1293,"rooms":3,"posts":170,"routines":40,"settings":20,"devices":2,"lines":400000});
        [json!({"state":"found","from":"/home/a/.backplane-bend"}), json!({"state":"scanning","from":"/f"}), json!({"state":"ready","from":"/f","counts":c,"notes":notes}), json!({"state":"ready","from":"/f","counts":{"lines":0},"notes":[]}),
         json!({"state":"running","from":"/f","done":4000,"of":9000}), json!({"state":"running","from":"/f","done":0,"of":0}), json!({"state":"done","from":"/f","counts":c,"notes":notes}), json!({"state":"done","counts":{"lines":0}}),
         json!({"state":"failed","from":"/f","why":"The 0.14 log could not be read: denied."})].into_iter().map(|v| json!({"import.v014": v.to_string()})).collect()
    }
    #[test] fn every_word_follows_unslop() {
        const BANNED: &[&str] = &["additionally", "crucial", "delve", "enduring", "enhance", "fostering", "garner", "interplay", "intricate", "landscape", "pivotal", "showcase", "tapestry", "testament", "underscore", "vibrant", "serves as", "stands as", "boasts", "not just", "not only",
            "in order to", "due to the fact", "it is important to note", "utilize", "leverage", "facilitate", "numerous", "in the event that", "seamless", "robust", "powerful", "simply", "easily", "effortless", "great question", "i hope", "let me know", "of course", "certainly", "substrate", "north star", "flywheel", "paradigm", "unlock", "supercharge"];
        for t in all_text() {
            let l = t.to_lowercase();
            for b in BANNED { assert!(!l.contains(b), "{b:?} in {t:?}"); }
            assert!(!t.contains(['\u{2014}', '\u{2013}', '\u{201c}', '\u{201d}', '\u{2018}', '\u{2019}']), "a dash or curly quote in {t:?}");
            assert!(!t.contains(" - ") && !t.contains("->"), "a hyphen used as a dash, or an arrow, in {t:?}");
            if !t.contains("://") && !t.contains("--") { assert!(!(t.contains(" (") && t.contains(')')), "parentheses in {t:?}"); }
            assert!(!t.contains('!'), "an exclamation in {t:?}");
        }
    }
    fn with_uber(mut x: State, name: &str, extra: Value) -> State {
        let mut e = json!({"$": "BotSet", "id": "b1", "name": name, "thread": "t1", "look": 5, "persona": "", "at": 1});
        if let (Some(o), Some(m)) = (e.as_object_mut(), extra.as_object()) { o.extend(m.clone()) }
        x.apply(&e); x.apply(&json!({"$": "UberSet", "bot": "b1", "uid": "u", "at": 2})); x
    }
    fn press(x: &State, d: Value, action: &str, value: &str) -> Out { act(x, "h", &sess(d), &info("linux"), &desk(), "/h", action, value).unwrap() }
    #[test] fn assistant_customization_names_and_colors_the_cat_inline_and_on_finish() {
        let s0 = cst(blank(), &[]);
        let p = at_with(&s0, json!({"@ob.step": "start", "@ob.extra.uber": "1"}), &info("linux"));
        let r = p["rows"].as_array().unwrap().iter().find(|r| r["kind"] == "cat").expect("cat row");
        assert_eq!((r["kind"].as_str(), r["fields"][0]["name"].as_str(), r["fields"][0]["value"].as_str(), r["fields"][0]["hint"].as_str()), (Some("cat"), Some("obubername"), Some(""), Some("Name your assistant")), "empty: the person names it");
        assert_eq!(r["blank"], "Assistant", "the cat drawn for an empty box is the one the default name gets");
        // Say hello with the box left blank makes the neutral default
        assert_eq!(sent(&press(&s0, json!({"@ob.step": "start", "@ob.extra.uber": "1"}), "ob-uber", "go"), "bots.create"), vec![json!({"name": "Assistant", "uber": true, "color": ""})]);
        assert!(r["look"].is_null() && r["color"] == "" && r["spawn"] == "" && r["go"]["label"] == "Say hello", "the name's cat, its own colour, nothing arrived yet: {r}");
        assert_eq!(r["presets"].as_array().unwrap().len(), crate::bots::cat::PRESETS.len());
        // typing reaches the drafts; a colour, Different cat, back to the name's
        let typed = json!({"@ob.step": "start", "@ob.extra.uber": "1", "@f.obubername": "Mochi"});
        assert_eq!(press(&s0, json!({}), "bfield", "obubername\u{1f}Mochi").patch["drafts"]["@f.obubername"], "Mochi");
        assert_eq!(press(&s0, typed.clone(), "ob-uber", "color\u{1f}#6FB3F2").patch["drafts"]["@ob.uber.color"], "#6fb3f2");
        assert_eq!(press(&s0, typed.clone(), "ob-uber", "color\u{1f}").patch["drafts"]["@ob.uber.color"], "none");
        let sh = press(&s0, typed.clone(), "ob-uber", "shuffle").patch; let picked = crate::bots::cat::shuffled(crate::bots::cat::look_of("Mochi"));
        assert_eq!(sh["drafts"]["@ob.uber.look"], picked.to_string(), "Different cat: the next coat after the name's");
        let mut d = typed.clone(); d["@ob.uber.look"] = json!(picked.to_string()); d["@ob.uber.color"] = json!("#6fb3f2");
        let p = page(&s0, &sess(d.clone()), &info("linux"), &desk(), "/h");
        let cat_r = p["rows"].as_array().unwrap().iter().find(|r| r["kind"] == "cat").unwrap();
        assert_eq!((cat_r["look"].as_u64(), cat_r["picked"].as_bool()), (Some(picked), Some(true)));
        assert_eq!(press(&s0, d.clone(), "ob-uber", "auto").patch["drafts"]["@ob.uber.look"], "auto");
        // Say hello (`ob-uber` `go`) creates the bot with chosen name, look and colour
        let o = press(&s0, d.clone(), "ob-uber", "go");
        assert_eq!(sent(&o, "bots.create"), vec![json!({"name": "Mochi", "uber": true, "color": "#6fb3f2", "look": picked})]);
        assert_eq!(o.patch["drafts"]["@ob.uber.made"], "1");
        // Or finishing setup directly creates Mochi with chosen look and colour in one click (no extra click required!)
        let fin = press(&s0, d.clone(), "ob-finish", "");
        assert_eq!(sent(&fin, "bots.create"), vec![json!({"name": "Mochi", "uber": true, "color": "#6fb3f2", "look": picked})]);
        assert!(ended("ob-finish", &fin.patch));
        // Invalid custom name blocks finish and keeps user on step with clear error
        let mut bad = typed.clone(); bad["@f.obubername"] = json!("two words");
        let o = press(&s0, bad, "ob-finish", ""); assert!(sent(&o, "bots.create").is_empty()); assert_eq!(o.patch["drafts"]["@ob.uber.err"], "Use 1 to 24 letters, digits, - or _.");
        let mut badc = typed.clone(); badc["@f.obubercustom"] = json!("blue");
        assert_eq!(press(&s0, badc, "ob-uber", "custom").patch["drafts"]["@ob.uber.err"], "Type a colour like #6fb3f2.");
    }
    #[test] fn your_uberbot_when_there_is_one_shows_it_and_save_renames_and_recolours_it() {
        let s1 = with_uber(cst(blank(), &[]), "Pip", json!({"auto": true, "color": "#a98bf0"}));
        let p = at_with(&s1, json!({"@ob.step": "start", "@ob.extra.uber": "1"}), &info("linux"));
        let r = p["rows"].as_array().unwrap().iter().find(|r| r["kind"] == "cat").unwrap();
        assert_eq!((r["fields"][0]["value"].as_str(), r["color"].as_str(), r["go"]["label"].as_str(), r["spawn"].as_str()), (Some("Pip"), Some("#a98bf0"), Some("Save"), Some("")));
        assert!(r["look"].is_null(), "it follows its name");
        assert!(r["blank"].is_null());
        // the name box on the step shows the name it has, and says nothing of a default: a bot made before keeps its name
        let folded = row_of(&at_with(&s1, json!({"@ob.step": "start"}), &info("linux")), "Name");
        assert_eq!((folded["fields"][0]["value"].as_str(), folded["note"].as_str()), (Some("Pip"), Some("")));
        for d in [json!({"@ob.step": "start"}), json!({"@ob.step": "start", "@f.obubername": ""}), json!({"@ob.step": "start", "@f.obubername": "  "}), json!({"@ob.step": "start", "@f.obubername": "Pip"})] {
            let fin = press(&s1, d.clone(), "ob-finish", "");
            assert!(sent(&fin, "bots.create").is_empty() && sent(&fin, "bots.edit").is_empty() && ended("ob-finish", &fin.patch), "finishing renames nothing: {d}");
        }
        assert_eq!(sent(&press(&s1, json!({"@ob.step": "start", "@f.obubername": "Pippa"}), "ob-finish", ""), "bots.edit"), vec![json!({"bot": "b1", "name": "Pippa", "color": "#a98bf0", "auto": true})], "a rename is the person's own");
        let o = press(&s1, json!({"@ob.step": "start", "@ob.extra.uber": "1", "@f.obubername": "Pippa", "@ob.uber.color": "none"}), "ob-uber", "go");
        assert_eq!(sent(&o, "bots.edit"), vec![json!({"bot": "b1", "name": "Pippa", "color": "", "auto": true})]);
        assert_eq!(o.patch["drafts"], json!({"@ob.uber.err": "", "@ob.uber.made": "1"}));
        // its own name in another case is its own; another bot's is not
        let mut s2 = with_uber(cst(blank(), &[]), "Pip", json!({"auto": true, "color": "#a98bf0"})); s2.apply(&json!({"$": "BotSet", "id": "b2", "name": "Scout", "thread": "t2", "look": 1, "persona": "", "at": 3}));
        assert!(sent(&press(&s2, json!({"@ob.step": "start", "@f.obubername": "PIP"}), "ob-uber", "go"), "bots.edit").len() == 1);
        assert_eq!(press(&s2, json!({"@ob.step": "start", "@f.obubername": "scout"}), "ob-uber", "go").patch["drafts"]["@ob.uber.err"], "A bot named scout already exists.");
    }
    #[test] fn sentences_stay_short() {
        for t in all_text() { for sent in t.split(". ") { assert!(sent.split_whitespace().count() <= 40, "{sent:?}"); } }
    }
    #[test] fn every_platform_says_how_to_install_each_tool_and_the_agents_with_a_command() {
        for pf in PLATFORMS {
            assert!(!pf.name.is_empty() && !pf.installed.is_empty() && !pf.path_fix.is_empty() && !pf.kicad.is_empty() && !pf.freecad.is_empty() && !pf.kicad_names.is_empty() && !pf.freecad_names.is_empty(), "{}", pf.id);
            for a in ["claude", "codex", "grok"] { assert!(crate::settings::tools_install::plan(a, pf.id, "x64", false, false).is_some(), "{a} on {}", pf.id); }
        }
        assert_eq!(platform("beos").id, PLATFORMS[0].id, "a system with no entry yet reads the first");
    }
}
