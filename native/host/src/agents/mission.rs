//! Missions in the hub: the tools an orchestrating thread plans one with, the person's approval, and the hub's own scheduling of it.
//! The rules are `crate::missions` (pure); this file keeps a mission in the log and acts on what `Mission::next` says.
//!
//! - A mission is one setting, `mission.<id>` (its JSON); `mission.of.<thread>` names the mission a thread belongs to (its orchestrator, set
//!   by `mission_create`; a task's thread and a validator's, set in the commit that creates the thread); `mission.contract.<id>` is the
//!   contract's text; `mission.report.<id>.<task>` is what a task reported.
//! - `mission_create`, `mission_contract`, `mission_plan`: the calling thread scopes a mission. The plan is checked, then the person is asked
//!   (an ask in that thread). Nothing runs before their yes.
//! - Approved, the hub runs it (`mission_pump`): each task is a delegated task of the orchestrator's thread, started in a fresh thread with its
//!   role's provider, model, effort, speed and read-only pin, and told only its own part (missions/brief.rs). A task's end is taken by the hub
//!   (`mission_task_end`), not delivered to the orchestrator: its thread stays small however long the mission is.
//! - A task's thread sends its result up with `mission_report` before it ends: what it did, the checks it says it ran, values by name, what
//!   is still open. The tasks that need it and the validator are given that, not its thread's last words. It is the worker's word and
//!   passes nothing.
//! - A milestone whose tasks are done is checked by Backplane itself first (KiCad's ERC and DRC of the saved files, missions/gates.rs), then
//!   judged by a fresh read-only validator, which answers with `mission_verdict`. What fails goes to the orchestrator as one note; it plans
//!   fix tasks (`mission_fix`). Out of rounds, out of budget or a failed task: the mission pauses and says why.
//! - A task may name checks of its own work (`checks`, `crate::missions::CHECKS`). Backplane runs them itself on the saved files, with no
//!   agent: when the task's round ends, where what they found is part of the round's note and changes nothing else, and again when the
//!   milestone is validated, where one that fails sends it back for fixes before any validator runs. One that could not be read passes
//!   nothing (`mission_checks`): the validator is handed it by name, or the mission pauses.
//! - A milestone may be planned in rounds (`rounds: true` in the plan). When a round's tasks are done nothing is validated: the orchestrator
//!   is sent one note with what each task reported, and answers with `mission_round` (the next round, planned from those reports) or
//!   `mission_close` (refused while a reported issue of any round is neither answered by a later task nor dismissed with a reason). Closed,
//!   the milestone gets the same checks and validator as any other. One that begins with nothing planned is planned when the mission
//!   reaches it, from a note that says what the milestone before it delivered.
//! - What the hub owes a thread (that note) waits in the mission's own outbox, saved with the change that caused it. `mission_notes` sends
//!   it with a marker (`mission.told.<id>.<key>`) in the message's own commit, and sends it again, whenever the mission is next pumped, while
//!   the marker is missing; a note that reaches nobody in all its tries pauses the mission, which says so.
//! - Every change is made under one lock and written as one commit, and `mission_repair` pumps every running mission at start, so a restart
//!   between a task's end and the next task's start loses nothing.
//! - While the hub is up a tick (`mission_tick`, every TICK_S) pumps every mission that is running or still owes a note, so a note whose
//!   retry gap has passed is sent again with no task's end or tool call to wait for. The same tick finds what would otherwise sit for
//!   ever, and acts only on what it found IDLE_TICKS ticks in a row: a task whose thread stopped without ending pauses the mission, which
//!   names it; an orchestrator that did not answer the note that asked it to plan is reminded once, and, silent after that too, the
//!   mission pauses for the person.
//! - What a mission spends is every thread it ran: its tasks' (a retried task's earlier threads too), its validators', and its
//!   orchestrator's since `mission_create` read where that thread stood. Each time a mission is pumped (so at least every TICK_S while
//!   it runs) those threads are read from the log's own usage (`mission_spend`): the budget is held to that reading, and what the
//!   person's panel shows is kept beside the mission, `mission.spend.<id>` (by role and provider) and `mission.left.<id>` (what the
//!   accounts its roles run on have left). A turn at work is counted when it ends, so one long turn can pass the budget before the
//!   mission pauses; the thread's own budget is the hard stop. Once a mission is done its orchestrator's thread counts as it stood
//!   then: what that thread goes on to use is not the mission's.
//! - The person has controls of their own, on the mission's rows in the panel of its orchestrator's thread (present/panels.rs) and
//!   over the hub's own request `mission.control`, which no tool reaches (`mission_person`): pause it (their pause is theirs to
//!   resume: `mission_control` refuses the orchestrator's resume and retry while it holds), resume it, run a failed task again, give
//!   it more budget when its budget is spent, and stop it for good. A stopped mission is over as a done one is: nothing of it is
//!   started, planned or sent again, its threads at work are stopped and every thread it ran is settled with what it still owns
//!   (`mission_cut`: nothing of it starts a turn afterwards), every tool that would change it answers that the person stopped it,
//!   its spend stands as it was, and its thread may start a new mission.
//! - Roles are rigid. `mission_create` reads each role's model and effort as a thread's start reads them and keeps the exact values
//!   (`role_check`), refusing by its name a role that cannot run. Every thread the mission starts is pinned to what its role names in
//!   the commit that creates it (`mission.pin.<thread>`), and so is the orchestrator's own thread when a role `orchestrator` names
//!   it, until the mission is over: the limit driver (settings/driver.rs) never moves a pinned thread to another provider or model.
//!   It waits for the reset (the tick says so once), or its task fails and the person is told which role could not run.
//! - A task may watch another task of its round (`watches`; its role is read-only). It is started beside it and held: while the
//!   task it watches is at work the end of the watcher's turn is not taken as its task's end (`mission_task_end`), and it may not
//!   report. When that task ends the watcher is owed one note with what it said (the outbox again, to the watcher's own thread),
//!   which starts the turn it checks in; the end of that turn is its task's end.
use super::{hub_id, lines::s, now_s, Agents};
use crate::missions::{brief, check_name, check_of, gates, issue_id, kept_checks, names, Dismissal, Milestone, Mission, Next, Report, Role, Row, Said, State, Tally, Task, TaskState, Usage, BUDGET_ASK, IDLE_TICKS, NOTE_TRIES, ORCHESTRATOR, STOPPED, TICK_S, VALIDATOR};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashSet}, sync::Arc};

/// The ask the person approves a plan with.
pub const APPROVE_TOOL: &str = "mission_approve";
pub const APPROVE_YES: &str = "Approve and start";
pub const APPROVE_NO: &str = "Not yet";
pub const TOOLS: [&str; 10] = ["mission_create", "mission_contract", "mission_plan", "mission_status", "mission_round", "mission_close", "mission_fix", "mission_verdict", "mission_report", "mission_control"];

pub fn key(id: &str) -> String { format!("mission.{id}") }
pub fn of_key(thread: &str) -> String { format!("mission.of.{thread}") }
pub fn contract_key(id: &str) -> String { format!("mission.contract.{id}") }
/// The marker of a delivered note ("1"), written in the commit that posts the note's message: the note of this key reached its thread.
pub fn told_key(id: &str, note: &str) -> String { format!("mission.told.{id}.{note}") }
/// What a task of the mission reported (a `Report`'s JSON): beside the mission, so the mission itself stays small. Only the hub reads it.
pub fn report_key(id: &str, task: &str) -> String { format!("mission.report.{id}.{task}") }
/// What the mission's threads spent, by role and provider, as the hub last read them (a `Tally`'s JSON): the person's panel reads it.
pub fn spend_key(id: &str) -> String { format!("mission.spend.{id}") }
/// What the accounts the mission's roles run on have left (`Mission::left`'s rows, JSON), as the hub last read them, for the same panel.
pub fn left_key(id: &str) -> String { format!("mission.left.{id}") }
/// Whether a setting is a mission itself (not one of its side keys).
pub fn is_mission_key(k: &str) -> bool { k.strip_prefix("mission.").is_some_and(|r| !r.is_empty() && !r.contains('.')) }
fn fail(m: &str) -> (bool, Value) { (false, json!({"error": m})) }
fn set(k: String, v: String, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
fn save(m: &Mission, at: u64) -> Value { set(key(&m.id), serde_json::to_string(m).unwrap_or_default(), at) }

/// One mission changes at a time: a tool's change, a task's end and the pump never interleave.
static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A plan as an agent gives it, made a plan that has not started: no task is running, done or spent, and no milestone has had a round, is
/// closed or has dismissed anything, whatever the JSON said; nor has any thread run for it (a thread an agent names would be counted
/// in the mission's spend). What the agent plans is kept: `rounds`, `covers`, a task's `answers`, the task it `watches` (the name
/// as a task's id is written, without the spaces around it), and its `checks` (each written the one way it is told by from then on).
pub fn fresh_plan(mut milestones: Vec<Milestone>) -> Vec<Milestone> {
    for m in milestones.iter_mut() {
        m.stage = m.stage.trim().to_string();
        m.round = 0; m.failed.clear(); m.fixing = false; m.passed = false; m.validator.clear(); m.validators.clear(); m.wave = 0; m.closing = false; m.dismissed.clear();
        for t in m.tasks.iter_mut() { t.state = TaskState::Pending; t.thread.clear(); t.past.clear(); t.runs = 0; t.round = 0; t.spent_nano = 0; t.reported = false; t.issues.clear(); t.wave = 0; t.watches = t.watches.trim().to_string(); t.checks = kept_checks(&t.checks); }
    }
    milestones
}
/// Every milestone is judged before the next starts: by the validator, or by gates that are all Backplane's own checks. One with no gate, or
/// with only a check the validator would have to run and no validator, would pass unchecked.
pub fn every_milestone_judged(m: &Mission) -> Result<(), String> {
    let judged = |x: &Milestone| x.gates.iter().any(|g| g == VALIDATOR) || (!x.gates.is_empty() && x.gates.iter().all(|g| gates::report_of(g).is_some()));
    match m.milestones.iter().find(|x| !judged(x)) {
        Some(x) => Err(format!("milestone {} has no gate that judges it: name `{VALIDATOR}`, or only checks Backplane runs itself (erc_zero, drc_zero, unrouted_zero)", x.id)),
        None => Ok(()),
    }
}
/// Backplane's own reading of the outline of a project's saved board (`root`: the project's folder), as `gates::outline_closed` reads it,
/// or why there is none. The board is the one KiCad's DRC of the project is run on. A plain function over a folder: it reads one file,
/// runs no process and takes no lock.
pub(super) fn outline_of(root: &str) -> Result<Value, String> {
    let f = crate::files::kicad::project::read(root);
    if f.pcb.is_empty() || !std::path::Path::new(&f.pcb).is_file() { return Err("the project has no saved board".into()) }
    if !f.pcb.ends_with(".kicad_pcb") { return Err("the project's board is not a KiCad board".into()) }
    let bytes = std::fs::read(crate::files::kicad::canonical::route(&f.pcb)).map_err(|e| format!("the saved board could not be read: {e}"))?;
    let v = crate::files::kicad::outline_report::analyze(&bytes, crate::files::kicad::outline_report::SNAP_UM).map_err(|e| format!("the saved board could not be read: {e}"))?;
    if gates::is_report("outline", &v) { Ok(v) } else { Err("the board's outline could not be read".into()) }
}
/// Precondition for `parity_zero`: KiCad's `--schematic-parity` silently writes an empty parity list when the board has no schematic of
/// its own name beside it, so this proves that exact sibling schematic exists and is the project's own schematic before any parity list
/// is believed. A plain function over a folder: two path checks, no process and no lock.
pub(super) fn parity_ground(root: &str) -> Result<Value, String> {
    let f = crate::files::kicad::project::read(root);
    if f.pcb.is_empty() || !std::path::Path::new(&f.pcb).is_file() { return Err("the project has no saved board".into()) }
    if !f.pcb.ends_with(".kicad_pcb") { return Err("the project's board is not a KiCad board".into()) }
    let pcb = crate::files::kicad::canonical::route(&f.pcb);
    let beside = format!("{}.kicad_sch", pcb.trim_end_matches(".kicad_pcb"));
    let name = std::path::Path::new(&beside).file_name().and_then(|n| n.to_str()).unwrap_or(&beside).to_string();
    if !std::path::Path::new(&beside).is_file() { return Err(format!("the board has no schematic of its own name beside it ({name}): KiCad compares a board only with that one")) }
    let sch = if f.sch.is_empty() { String::new() } else { crate::files::kicad::canonical::route(&f.sch) };
    if sch.is_empty() || crate::files::kicad::canonical::same_file(&sch) != crate::files::kicad::canonical::same_file(&beside) {
        let sch_name = if sch.is_empty() { "none" } else { std::path::Path::new(&sch).file_name().and_then(|n| n.to_str()).unwrap_or(&sch) };
        return Err(format!("the project's schematic ({sch_name}) is not the one beside the board ({name}): KiCad would compare the board with another schematic"))
    }
    Ok(json!({"schematic": name}))
}
/// Backplane's own reading of the saved schematic's BOM parts (`root`: the project's folder), as `gates::bom_complete` reads it.
/// Every sheet reached must parse as a finished KiCad file (or Altium CFB) and every referenced sub-sheet file must be readable so a
/// half-read hierarchy never passes as a short BOM. Plain function over a folder: file reads only, no process and no lock.
pub(super) fn bom_of(root: &str) -> Result<Value, String> {
    let f = crate::files::kicad::project::read(root);
    if f.sch.is_empty() || !std::path::Path::new(&f.sch).is_file() { return Err("the project has no saved schematic".into()) }
    let sch = crate::files::kicad::canonical::route(&f.sch);
    let sheets = crate::files::kicad::bompanel::read_sheets(&sch);
    if sheets.is_empty() { return Err("the project's schematic could not be read".into()) }
    for sh in &sheets {
        if !crate::files::altium::is_cfb(&sh.text) && crate::files::kicad::sexpr::forms(&sh.text).is_none() {
            let name = std::path::Path::new(&sh.path).file_name().and_then(|n| n.to_str()).unwrap_or(&sh.path);
            return Err(format!("{name} is not a finished KiCad file"))
        }
    }
    for sh in &sheets {
        for (_, kf) in crate::files::kicad::plotread::kids(&sh.path, &sh.text).sheets {
            if !sheets.iter().any(|s| s.path == kf || crate::files::kicad::canonical::same_file(&s.path) == crate::files::kicad::canonical::same_file(&kf)) {
                let name = std::path::Path::new(&kf).file_name().and_then(|n| n.to_str()).unwrap_or(&kf);
                return Err(format!("the sheet file {name} could not be read"))
            }
        }
    }
    let ps = crate::files::kicad::bom::parts(&crate::files::kicad::bompanel::project_name(&f.pro), &sheets);
    let rows: Vec<Value> = ps.into_iter().map(|p| {
        let mut fields = serde_json::Map::new();
        if !p.value.is_empty() { fields.insert("value".into(), json!(p.value)); }
        if !p.footprint.is_empty() { fields.insert("footprint".into(), json!(p.footprint)); }
        if !p.mpn.is_empty() { fields.insert("mpn".into(), json!(p.mpn)); }
        if !p.mfr.is_empty() { fields.insert("manufacturer".into(), json!(p.mfr)); }
        for fld in &p.fields {
            let k = fld.k.to_ascii_lowercase();
            if matches!(k.as_str(), "lcsc" | "mouser" | "digikey") && !fld.v.is_empty() { fields.entry(k).or_insert_with(|| json!(fld.v)); }
        }
        json!({"ref": p.reference, "dnp": p.dnp, "fields": Value::Object(fields)})
    }).collect();
    Ok(json!({"parts": rows}))
}
/// What Backplane's own checks found: the gates and tasks' checks that pass, those that fail (with their findings), and those it could
/// not check (with why). A task's check goes by `check_name`.
#[derive(Default, Debug)]
pub struct Checked { pub passed: Vec<String>, pub failed: Vec<(String, Vec<String>)>, pub unknown: Vec<(String, String)> }
/// A test's stand-in for what a check reads of a hub's project ("erc" | "drc" | "outline"): kicad-cli is not on a test machine. It is
/// handed on as it is, also an error and also a value no reader accepts.
#[cfg(test)] static REPORTS: std::sync::Mutex<Option<std::collections::HashMap<(std::path::PathBuf, String), Result<Value, String>>>> = std::sync::Mutex::new(None);
#[cfg(test)] pub fn report_set(hub: &crate::hub::Hub, kind: &str, r: Result<Value, String>) { REPORTS.lock().unwrap().get_or_insert_with(Default::default).insert((hub.cfg.home.clone(), kind.to_string()), r); }
#[cfg(test)] fn report_canned(hub: &crate::hub::Hub, kind: &str) -> Option<Result<Value, String>> { REPORTS.lock().unwrap().as_ref().and_then(|m| m.get(&(hub.cfg.home.clone(), kind.to_string())).cloned()) }
/// `budget_usd` as a number or a string ("15", 12.5, "$20"); none or 0 is no cap.
pub fn budget_arg(a: &Value) -> Result<u64, String> {
    let raw = match a.get("budget_usd") { None | Some(Value::Null) => String::new(), Some(Value::String(t)) => t.clone(), Some(v) => v.to_string() };
    super::budget::parse_usd(&raw).map(|n| n.unwrap_or(0)).map_err(str::to_string)
}
/// One role of a new mission (`name`, as the agent gave it in `r`), checked now and made exact (`Mission`'s `exact_role`), or why it
/// cannot run, said by the role's name: its provider is one this hub runs, its speed is one, and its model and effort are read against
/// the models this hub knows (`info`) exactly as the start of a delegated thread reads them (tasks.rs `delegate_bound`:
/// settings/model_find.rs `resolve`, then the model as the provider takes it), so a role accepted here is not refused at a task's
/// start. `on`: what the thread that creates the mission runs (provider, model, effort).
pub fn role_check(info: &Value, name: &str, r: &Role, on: &Role) -> Result<Role, String> {
    if r.provider != "claude" && super::providers::driver(&r.provider).is_none() { return Err(format!("role {name}: {:?} is not an agent this hub runs (model_list names them)", r.provider)) }
    let speed = super::speed::parse(&r.speed).map_err(|e| format!("role {name}: {e}"))?;
    let resolve = |p: &str, m: &str, e: &str| -> Result<(String, String), String> {
        let f = crate::settings::model_find::resolve(info, p, m, e)?;
        // a thread is started on the model as its provider takes it: one it would be started without is not what the role names
        if !f.model.is_empty() && crate::settings::models::sanitize_model(p, &f.model, Some(info)).is_empty() { return Err(format!("model \"{}\" is not one {p} runs. Call model_list for the exact ids.", f.model)) }
        Ok((f.model, f.effort))
    };
    let mut x = crate::missions::exact_role(name, r, on, &resolve)?;
    x.speed = speed.to_string();
    Ok(x)
}
/// The mission and what happens next, as its tools answer it. `spentNano`: what the mission knows it has spent (`Mission::spent_all`).
/// `mission_status` adds the reading of its threads to this (`status_spend`).
pub fn status_json(m: &Mission) -> Value {
    let next = match m.next() {
        Next::Dispatch(ids) => format!("starting {}", ids.join(", ")),
        Next::Validate(x) => format!("validating milestone {x}"),
        Next::Fix(x, failed) => format!("milestone {x} needs fix tasks (mission_fix) for: {}", names(&failed)),
        Next::Plan(x) => if m.milestones.get(m.at).is_some_and(|ms| ms.tasks.is_empty()) { format!("plan the first round of milestone {x} (mission_round)") } else if m.milestones.get(m.at).is_some_and(|ms| ms.rounds_had() >= m.waves()) { format!("close milestone {x} (mission_close): it has had all its rounds") } else { format!("plan the next round of milestone {x} (mission_round) or close it (mission_close)") },
        Next::Wait => match m.state {
            State::Scoping => "being scoped: mission_contract, then mission_plan".into(), State::Awaiting => "waiting for the person's approval".into(),
            // the agent reads this: "you" in `why` is the person, so it is said in its words
            State::Paused if m.by_person => "paused by the person: only they resume it (Resume in this thread's panel). End your turn".into(),
            State::Paused => format!("paused: {}", m.why),
            State::Stopped => "stopped by the person for good: nothing more of it runs. Start a new mission (mission_create) only if they ask for one".into(),
            _ => "tasks are at work".into() },
        Next::Ask(why) => format!("needs the person: {why}"),
        Next::Done => "done".into(),
    };
    let mut v = serde_json::to_value(m).unwrap_or_default();
    // `why` is kept in the words the person's panel reads ("paused by you", "stopped by you"): an agent would take "you" for itself
    if m.state == State::Stopped { v["why"] = json!("stopped by the person") } else if m.state == State::Paused && m.by_person { v["why"] = json!("paused by the person") }
    v["next"] = json!(next); v["spentNano"] = json!(m.spent_all()); v["milestone"] = json!(m.milestones.get(m.at).map(|x| x.id.clone()));
    v
}
/// What `mission_status` answers: `status_json`, and what the mission's threads have used as the hub reads them now (`t`) with what is
/// left (`left`: `Mission::left`). `spent`: by role and by provider (the validators' and the orchestrator's rows of the roles are
/// given once more by name: they are not to be added again), each with dollars, tokens, turns, threads and `unpriced` (turns its
/// provider gave no cost for: its dollars are less than what was used). `spentNano`: the total, never less than the mission already
/// knew. `budgetLeftNano`: what the budget has left, null for a mission without one. `left`: a row for each account its roles run on,
/// whose remainingPercent is null where there is no current figure (the provider reports none, or the hub's reading is old).
pub fn status_spend(m: &Mission, t: &Tally, left: Vec<Value>) -> Value {
    let mut v = status_json(m);
    let spent = t.total_nano.max(m.spent_all());
    v["spent"] = serde_json::to_value(t).unwrap_or_default(); v["spentNano"] = json!(spent);
    v["budgetLeftNano"] = if m.budget_nano > 0 { json!(m.budget_nano.saturating_sub(spent)) } else { Value::Null };
    v["left"] = json!(left);
    v
}

/// The CLI harness id that runs threads of `provider` (`claude`, `codex`, `opencode`, `pi`, `omp`, `agy`, `grok`, `muse`, `testcli`, ...).
fn harness_cli(provider: &str) -> String {
    match provider.trim() {
        "claude" => "claude".into(),
        "antigravity" => "agy".into(),
        p => super::providers::driver(p).map(|m| m.cli).filter(|c| *c != "sh").unwrap_or_else(|| crate::missions::harness_of(p)).to_string(),
    }
}

impl Agents {
    async fn mission_get(&self, id: &str) -> Option<Mission> { if id.is_empty() { return None } let w = self.world().await; serde_json::from_str(&w.setting(&key(id))).ok() }
    /// The mission a thread belongs to.
    async fn mission_of(&self, thread: &str) -> Option<Mission> { let id = self.world().await.setting(&of_key(thread)).to_string(); self.mission_get(&id).await }
    /// Which mission tools `thread` may see in `tools/list` and whether it may call `mission_create`.
    /// Normal threads default to `ToolRole::Off` unless opted in via `/mission` (`mission.mode.<thread>`) or Settings > Agents (`missions.enabled = "on"`).
    /// Child threads of an active mission automatically receive only their own role's tools (`Worker` or `Validator`).
    pub(super) async fn mission_tool_role(&self, thread: &str) -> crate::missions::ToolRole {
        use crate::missions::{mode_key, ToolRole, MODE_SETTING};
        if let Some(m) = self.mission_of(thread).await.filter(|m| !m.over()) {
            if m.thread == thread { return ToolRole::Orchestrator }
            let is_val = m.milestones.iter().any(|ms| ms.validator == thread || ms.validators.iter().any(|v| v == thread));
            return if is_val { ToolRole::Validator } else { ToolRole::Worker };
        }
        let w = self.world().await;
        if !w.setting(&mode_key(thread)).is_empty() || w.setting(MODE_SETTING) == "on" {
            ToolRole::Orchestrator
        } else {
            ToolRole::Off
        }
    }
    /// Per-thread `/mission` opt-in control (`thread.mission` RPC): turns Mission Mode on (with optional brief) or off for `thread`.
    /// Refused when turning off while a non-terminal mission is active on this thread.
    pub async fn mission_mode_set(&self, thread: &str, on: bool, text: &str) -> Result<(), String> {
        let _g = GATE.lock().await;
        if !self.world().await.threads.get(thread).is_some_and(|t| !t.deleted) { return Err("unknown thread".into()) }
        if !on {
            if let Some(m) = self.mission_of(thread).await.filter(|m| !m.over()) {
                return Err(format!("mission {} is still active on this thread: stop or abandon it first before turning Mission Mode off", m.id));
            }
        }
        let brief = text.trim();
        let val = if !on { String::new() } else if brief.is_empty() { "1".to_string() } else { brief.chars().take(1000).collect() };
        let summary = if !on {
            "Mission mode off — back to normal single-agent chat.".to_string()
        } else if brief.is_empty() {
            "Mission mode on — this thread can now plan and run a multi-agent mission. Type /mission off to return to normal chat.".to_string()
        } else {
            format!("Mission mode on: {}", brief.chars().take(300).collect::<String>())
        };
        let now = now_s();
        self.commit_events(vec![
            set(crate::missions::mode_key(thread), val, now),
            json!({"$":"ActivityLogged","thread":thread,"act":hub_id("mm", now, self.seq_n()),"tone":"info","kind":"mission","summary":summary,"at":now}),
        ]).await;
        Ok(())
    }
    /// Why this thread's mission keeps it from a write to a KiCad document (None: it does not, or the thread is in no mission): a
    /// validator changes nothing, and a task writes only what its plan gave it (`Mission::may_write`). `docs`: the documents the write may
    /// land on, absolute; more than one when the request names a project and not a document, and then one that the thread may write is
    /// enough. A plan names a file from the project's folder or by its whole path, so each document is asked about under every name a
    /// plan may have for it: from each of `roots` it lies in (in the path's own spelling, or else with every link resolved, as the
    /// locks read one file: an agent may give the path its shell sees), and whole. One name that passes is enough; the refusal said is
    /// the first name's, the short one. The mission is read as every tool reads it, with no lock of the mission's taken: this may be
    /// asked from anywhere.
    pub(super) async fn mission_scope(&self, thread: &str, docs: &[String], roots: &[String]) -> Option<String> {
        let m = self.mission_of(thread).await?;
        let same = crate::files::kicad::canonical::same_file;
        let mut why = None;
        for d in docs {
            let mut names: Vec<String> = roots.iter().filter(|r| !r.is_empty()).filter_map(|r| crate::missions::below(d, r).or_else(|| crate::missions::below(&same(d), &same(r)))).collect();
            names.push(d.clone());
            let mut first = None;
            for n in &names { match m.may_write(thread, n) { Ok(()) => return None, Err(e) => { first.get_or_insert(e); } } }
            why = why.or(first);
        }
        why
    }
    /// The mission this thread orchestrates, for a tool that changes it (contract, plan, round, close, fix, control), or why there
    /// is none to change: one the person stopped takes nothing more, and every such tool says so in the same words (`STOPPED`).
    async fn mission_mine(&self, thread: &str) -> Result<Mission, String> {
        match self.mission_of(thread).await {
            Some(m) if m.thread == thread && m.state == State::Stopped => Err(STOPPED.into()),
            Some(m) if m.thread == thread => Ok(m), Some(_) => Err("only the thread that created the mission plans it".into()), None => Err("this thread has no mission: mission_create starts one".into()) }
    }
    async fn mission_say(&self, thread: &str, tone: &str, summary: String) {
        let now = now_s();
        self.commit_events(vec![json!({"$":"ActivityLogged","thread":thread,"act":hub_id("mi", now, self.seq_n()),"tone":tone,"kind":"mission","summary":summary,"at":now})]).await
    }
    /// What the mission owes its threads is sent (its outbox: a note to the orchestrator starts its turn, as a task's result does). Called
    /// with the lock held. A note has arrived when its marker is in the log. The marker goes in `inbound`'s `extra`, which every path that
    /// posts the message commits with it (a thread that is idle, at work or settled; mail filed for a bot), so a note is never posted and
    /// still owed. Where nothing is posted (an error, a full queue, a budget or quota hold, a thread that is moving to another machine) the
    /// marker is missing and the note is sent again, as a new message, the next time the mission is pumped once NOTE_GAP_S has passed (the
    /// hub's tick pumps it every TICK_S, `mission_tick`; a task's end and a mission tool pump it too) or, without that wait, at the hub's
    /// next start (`mission_repair`). `tried`: the notes this run of the caller already sent. A note that is out of tries pauses the
    /// mission, at the next such pump, and the person is told which thread to open.
    async fn mission_notes(self: &Arc<Self>, m: &mut Mission, tried: &mut HashSet<String>) {
        let mut unsaved = false;
        for n in m.outbox.clone() {
            let (now, tk) = (now_s(), told_key(&m.id, &n.key));
            let arrived = !self.world().await.setting(&tk).is_empty();
            if arrived { m.delivered(&n.key); unsaved = true; continue }
            if tried.contains(&n.key) || !m.due(now).iter().any(|d| d.key == n.key) { continue }
            // the try is counted and saved before the send: a hub that stops in the middle sends the next try, never this one twice
            tried.insert(n.key.clone()); m.tried(&n.key, now);
            self.commit_events(vec![save(m, now)]).await; unsaved = false;
            let Some(n) = m.outbox.iter().find(|x| x.key == n.key).cloned() else { continue };
            let (to, id) = (m.note_to(&n), n.msg());
            // a settled thread files what the hub sends it and starts no turn (mailroom.rs): this note is work for it, so it is brought back first
            let settled = self.world().await.threads.get(&to).map_or(false, |t| t.settled);
            if settled { self.commit_events(vec![json!({"$":"ThreadUnsettled","id":to,"at":now})]).await }
            let sent = self.inbound("system", &to, &id, &n.text, (n.from.clone(), "task".into(), String::new()), vec![set(tk.clone(), "1".into(), now)]).await;
            let (mut arrived, ride) = { let w = self.world().await; let (told, ride) = (!w.setting(&tk).is_empty(), w.setting(&format!("ride.{to}")).to_string()); (told, ride) };
            // on a copy of the hub (only the person starts a turn there) the message is posted and waits in the thread's ride, and `extra` is
            // not written: the note is in the thread, so its marker is written now
            let rides = super::codex::ride_read(&ride).iter().any(|(i, _)| *i == id);
            if !arrived && rides { self.commit_events(vec![set(tk, "1".into(), now_s())]).await; arrived = true }
            if arrived { m.delivered(&n.key); unsaved = true }
            else { eprintln!("mission {}: note {} did not reach its thread (try {} of {NOTE_TRIES}){}", m.id, n.key, n.tries, match &sent { Err(e) => format!(": {e}"), Ok(()) => String::new() }) }
        }
        let mut say = None;
        if let Some(n) = m.lost(now_s()) {
            let to = m.note_to(&n); m.gave_up(&n.key);
            if m.state == State::Running { let _ = m.pause(&format!("could not reach thread {to} with note {}", n.key)); }
            unsaved = true; say = Some(brief::lost_note(&to, &n.key));
        }
        if unsaved { self.commit_events(vec![save(m, now_s())]).await }
        if let Some(t) = say { self.mission_say(&m.thread, "warn", t).await }
    }
    /// What each of `tasks` said when it ended: its report when it sent one up, and its delegated task's summary (its thread's last words).
    async fn mission_said(&self, m: &Mission, tasks: &[String]) -> Vec<Said> {
        let last: Vec<(String, bool, String)> = { let w = self.world().await;
            tasks.iter().filter_map(|id| { let t = m.task(id)?; if t.thread.is_empty() { return None } let k = w.tasks.values().find(|k| k.child == t.thread)?; Some((id.clone(), t.reported, k.summary.clone())) }).collect() };
        let mut out = Vec::with_capacity(last.len());
        for (id, reported, summary) in last {
            // only a report of the run that counts: a failed run's report stays in the log, and its task is not marked as having reported
            let report: Option<Report> = if reported { self.hub.setting(&report_key(&m.id, &id)).await.and_then(|v| serde_json::from_str(&v).ok()) } else { None };
            out.push((id, report, summary));
        }
        out
    }
    /// What each of `tasks` handed off: its report as those after it read it (missions/brief.rs `report_text`) when it sent one up, else its
    /// delegated task's summary (its thread's last words).
    async fn mission_handoffs(&self, m: &Mission, tasks: &[String]) -> Vec<(String, String)> {
        self.mission_said(m, tasks).await.into_iter().map(|(id, report, summary)| { let text = match &report { Some(r) => brief::report_text(r, &id), None => summary }; (id, text) }).collect()
    }
    /// A round of the milestone at work has ended, or the milestone begins with nothing planned (`Mission::next` says Plan): the note that
    /// hands the orchestrator what the tasks said and asks for the next round is put in the outbox, once. The caller saves the mission with
    /// the change that made it so (a task's end, a verdict), so the note is owed from that commit on, and `mission_notes` sends it. `last`:
    /// a task whose end is being recorded by that same commit, and its last words (the log does not have them yet). False: no such note is
    /// owed now (nothing is to be planned, or the note waits or was delivered), and nothing changed.
    /// The note also says what the mission has spent and what is left, as read now, so the orchestrator plans knowing both.
    /// A round whose tasks named checks is not noted here (false, and nothing changed): the checks are owed first (`Mission::round_checks`),
    /// and they read files and run KiCad, which nothing does under the lock. The pump runs them with the lock open and queues the note
    /// with what they found (`mission_note_checked`); every caller of this is followed by a pump.
    async fn mission_note_plan(self: &Arc<Self>, m: &mut Mission, last: Option<(&str, &str)>) -> bool {
        if !m.round_checks().is_empty() { return false }
        let Some(ids) = m.plan_tasks() else { return false };
        let mut said = self.mission_said(m, &ids).await;
        if let Some((id, words)) = last { if let Some(x) = said.iter_mut().find(|x| x.0 == id) { x.2 = words.to_string() } }
        let spend = brief::spend_line(m, &self.mission_tally(m, None).await, &self.mission_left(m).await);
        m.note_plan(&said, &spend)
    }
    /// The same note for a round whose tasks named checks, once Backplane has run them (`c`: `mission_checks` of the tasks
    /// `Mission::round_checks` named, run with the lock open): it carries what they found after the tasks' reports (missions/brief.rs
    /// `check_lines`). Called with the lock held again, on the mission as it was read then, and only if it still stands at that round's
    /// end. The tasks' last words are in the log by now. False: no such note is owed now, and nothing changed.
    async fn mission_note_checked(self: &Arc<Self>, m: &mut Mission, c: &Checked) -> bool {
        let Some(ids) = m.plan_tasks() else { return false };
        let said = self.mission_said(m, &ids).await;
        let spend = brief::spend_line(m, &self.mission_tally(m, None).await, &self.mission_left(m).await);
        m.note_plan_checked(&said, &spend, &brief::check_lines(&c.passed, &c.failed, &c.unknown))
    }
    /// The watchers whose task has ended (`Mission::wakes`) are each owed their wake: one note, to the watcher's own thread, with what
    /// that task said, put in the outbox once (`Mission::note_wake`). Called with the lock held; the caller saves the mission, and
    /// `mission_notes` sends the note, which starts the watcher's next turn. `last`: a task whose end is being recorded by the
    /// caller's own commit, and its last words (the log does not have them yet). Whatever the mission's state but stopped: a mission
    /// that pauses over a failed task still wakes that task's watcher. False: no wake was owed, and nothing changed.
    async fn mission_wake(self: &Arc<Self>, m: &mut Mission, last: Option<(&str, &str)>) -> bool {
        let owed = m.wakes();
        if owed.is_empty() { return false }
        let ids: Vec<String> = owed.iter().map(|(_, x, _)| x.clone()).collect();
        let mut said = self.mission_said(m, &ids).await;
        if let Some((id, words)) = last { if let Some(x) = said.iter_mut().find(|x| x.0 == id) { x.2 = words.to_string() } }
        let mut any = false;
        for (w, ..) in &owed { if m.note_wake(w, &said) { any = true } }
        any
    }
    /// What the mission's threads have used, as the log has it now (`Mission::tally`): each thread's own running totals and the provider
    /// it runs on, read in one look at the world. A turn at work is not in it until it ends (`Usage::busy` says that one is). `led`: what
    /// the orchestrator's thread had used for the mission when it ended (`mission_led`); given, that thread counts as it stood then,
    /// whatever it has used since.
    async fn mission_tally(&self, m: &Mission, led: Option<&Row>) -> Tally {
        let w = self.world().await;
        m.tally(&|th: &str| {
            let mut u = w.threads.get(th).map(|t| Usage { nano: t.spent_nano, tokens: t.tokens, turns: t.turns, provider: t.provider.clone(), harness: harness_cli(&t.provider), busy: t.turn == "running" }).unwrap_or_default();
            if let Some(r) = led.filter(|_| th == m.thread) { u.nano = m.base_nano.saturating_add(r.nano); u.tokens = m.base_tokens.saturating_add(r.tokens); u.turns = m.base_turns.saturating_add(r.turns) }
            u
        })
    }
    /// Cross-mission spend rollup across every mission stored in this hub: all-time, UTC today, and the last 7 UTC calendar days,
    /// grouped by role, provider, CLI harness, UTC day, and mission. Read-only (`mission.spend` RPC).
    pub async fn mission_spend_rollup(&self) -> crate::missions::Rollup {
        let missions: Vec<Mission> = {
            let w = self.world().await;
            w.st.entries_with_prefix("mission.").into_iter().filter(|(k, _)| is_mission_key(k)).filter_map(|(_, v)| serde_json::from_str::<Mission>(&v).ok()).collect()
        };
        let mut tallies: Vec<Tally> = Vec::with_capacity(missions.len());
        for m in &missions {
            let led = self.mission_led(m).await;
            tallies.push(self.mission_tally(m, led.as_ref()).await);
        }
        let pairs: Vec<(&Mission, Option<&Tally>)> = missions.iter().zip(tallies.iter()).map(|(m, t)| (m, Some(t))).collect();
        crate::missions::rollup(&pairs, now_s())
    }
    /// The orchestrator's row as it was kept when the mission ended (`spend_key`), for a mission that is done and was told so
    /// (`mission.done.<id>`: the pump that said it had read the spend just before), or that the person stopped (`mission_person`
    /// writes the spend and that marker in the commit that stops it). None while the mission is not over, and for one that ended
    /// before any spend was kept.
    async fn mission_led(&self, m: &Mission) -> Option<Row> {
        if !m.over() { return None }
        let w = self.world().await;
        if w.setting(&format!("mission.done.{}", m.id)).is_empty() { return None }
        serde_json::from_str::<Tally>(&w.setting(&spend_key(&m.id))).ok().map(|t| t.orchestrator)
    }
    /// What the accounts the mission's roles run on have left (`Mission::left`), from what `account_list` answers for the orchestrator's
    /// thread: nothing is asked of a provider here, it is what the hub already knows. Each percent is therefore the one for the model
    /// of the orchestrator's thread (`account_list` counts the windows that bind the asked thread's model), not for each role's model.
    async fn mission_left(self: &Arc<Self>, m: &Mission) -> Vec<Value> {
        if m.thread.is_empty() { return vec![] }
        let on = self.world().await.threads.get(&m.thread).map(|t| t.provider.clone()).unwrap_or_default();
        let (ok, v) = self.tool_accounts(&m.thread, &json!({})).await;
        if !ok { return vec![] }
        m.left(&on, v["accounts"].as_array().map(Vec::as_slice).unwrap_or(&[]))
    }
    /// The mission's threads are read, and what they spent is held against it. Called with the lock held, each time the pump comes round
    /// (a task's end, a mission tool, and every TICK_S the tick), before it decides anything: `Mission::saw` keeps the reading in the
    /// mission when it grew by a cent or reached the budget, and `next` then stops a mission whose budget is spent, whatever task is
    /// at work (a validation that is out gives its verdict first). What the person's panel shows is written beside the mission when it would read differently: the spend by role
    /// (`spend_key`), and, on the pump's first round only (`first`), what the accounts have left (`left_key`). A mission that is
    /// over is read too (a done one's validator ends its last turn after its verdict, a stopped one's threads end after the stop),
    /// with its orchestrator's thread as it stood when it ended (`mission_led`). Nothing is read before the person's yes. Returns the total.
    async fn mission_spend(self: &Arc<Self>, m: &mut Mission, first: bool) -> u64 {
        if matches!(m.state, State::Scoping | State::Awaiting) { return m.spent_all() }
        let led = self.mission_led(m).await;
        let t = self.mission_tally(m, led.as_ref()).await;
        let (now, mut ev) = (now_s(), vec![]);
        let grew = m.saw(t.total_nano);
        let day_grew = m.record_day(&crate::missions::utc_day(now), t.total_nano, now);
        if grew || day_grew { ev.push(save(m, now)) }
        let (had, had_left) = { let w = self.world().await; (w.setting(&spend_key(&m.id)).to_string(), w.setting(&left_key(&m.id)).to_string()) };
        let text = serde_json::to_string(&t).unwrap_or_default();
        // tokens and turns move with every turn: the snapshot is written again when its dollars would read differently, not for each of those
        let reads_same = serde_json::from_str::<Tally>(&had).is_ok_and(|old| brief::spend_text(&old) == brief::spend_text(&t) && brief::harness_text(&old) == brief::harness_text(&t));
        if text != had && (grew || day_grew || m.over() || !reads_same) { ev.push(set(spend_key(&m.id), text, now)) }
        if first {
            let left = serde_json::to_string(&self.mission_left(m).await).unwrap_or_default();
            if left != had_left { ev.push(set(left_key(&m.id), left, now)) }
        }
        if !ev.is_empty() { self.commit_events(ev).await }
        t.total_nano.max(m.spent_all())
    }

    /// The tool mission_create {brief, roles, budget_usd?, max_rounds?, rounds_per_milestone?, parallel?}: the calling thread becomes the
    /// mission's orchestrator.
    pub async fn tool_mission_create(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let _g = GATE.lock().await;
        if self.mission_tool_role(thread).await != crate::missions::ToolRole::Orchestrator {
            return fail("Mission mode is off for this thread. Ask the person to type /mission in this thread (or turn on Mission mode in Settings > Agents) if they want multi-agent orchestration.");
        }
        // one that is over, done or stopped by the person, is in nobody's way
        if let Some(m) = self.mission_of(thread).await { if !m.over() { return fail(&format!("this thread already belongs to mission {} ({}): one mission per thread", m.id, status_json(&m)["next"].as_str().unwrap_or(""))) } }
        let brief = s(a, "brief").trim().to_string();
        if brief.is_empty() { return fail("brief is required: what is to be built, for whom, and its limits") }
        let roles: BTreeMap<String, Role> = match serde_json::from_value(a.get("roles").cloned().unwrap_or(Value::Null)) { Ok(r) => r, Err(e) => return fail(&format!("roles must be an object of name -> {{provider, model?, effort?, speed?, account?, read_only?}}: {e}")) };
        if roles.is_empty() { return fail("roles is required: at least one working role and a read-only role named validator") }
        // what this thread runs now: a role that names no model on its provider takes its model, and a role `orchestrator` must be it
        let on = { let w = self.world().await; match w.threads.get(thread) { Some(t) => Role { provider: t.provider.clone(), model: t.model.clone(), effort: w.setting(&format!("effort.{thread}")).to_string(), ..Default::default() }, None => return fail("unknown thread") } };
        // each role is checked now and kept exactly as its threads will be started: one that cannot run is refused here, by its name
        let info = crate::settings::models::info_value();
        let mut exact = BTreeMap::new();
        for (name, r) in &roles { match role_check(&info, name, r, &on) { Ok(x) => { exact.insert(name.clone(), x); } Err(e) => return fail(&e) } }
        let roles: BTreeMap<String, Role> = exact;
        if !roles.get(VALIDATOR).is_some_and(|r| r.read_only) { return fail("give a role named validator with read_only: true: it judges each milestone and must not be able to change the design") }
        let budget_nano = match budget_arg(a) { Ok(n) => n, Err(e) => return fail(&format!("budget_usd: {e}")) };
        // where the orchestrator's thread stands now: only what it uses from here on is the mission's (`Mission::tally`)
        let (project, (base_turns, base_tokens, base_nano)) = { let w = self.world().await; match w.threads.get(thread) { Some(t) => (t.project.clone(), w.usage_of(thread)), None => return fail("unknown thread") } };
        let now = now_s(); let id = hub_id("mi", now, self.seq_n());
        let m = Mission { id: id.clone(), project, brief, thread: thread.to_string(), roles, budget_nano, based: true, base_nano, base_tokens, base_turns,
            created_at: now, updated_at: now,
            max_rounds: a.get("max_rounds").and_then(Value::as_u64).unwrap_or(0).min(10) as u32, max_waves: a.get("rounds_per_milestone").and_then(Value::as_u64).unwrap_or(0).min(24) as u32, parallel: a.get("parallel").and_then(Value::as_u64).unwrap_or(1).clamp(1, 4) as usize,
            sheets_together: a.get("sheets_together").and_then(Value::as_bool).unwrap_or(false), ..Default::default() };
        let mut ev = vec![save(&m, now), set(of_key(thread), id.clone(), now)];
        // a role `orchestrator` names this thread, and it is what the role says: from here to the mission's end the thread is pinned to it.
        // Without one the thread is not pinned, whatever was left on it (it was a pinned task of an earlier mission, or that mission's end
        // never reached the commit that takes its pin off)
        let pin = crate::missions::pin_key(thread);
        if m.roles.contains_key(ORCHESTRATOR) { ev.push(set(pin, "1".into(), now)) } else if !self.world().await.setting(&pin).is_empty() { ev.push(set(pin, String::new(), now)) }
        self.commit_events(ev).await;
        (true, json!({"missionId": id, "state": "scoping", "roles": m.roles, "next": "Write the validation contract first, from the brief alone: numbered, testable assertions (VAL-<GROUP>-<N>), each with how it is checked. Lock it with mission_contract. Only then plan milestones and tasks with mission_plan."}))
    }
    /// The tool mission_contract {markdown}: the contract is locked, before the plan and once.
    pub async fn tool_mission_contract(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let _g = GATE.lock().await;
        let mut m = match self.mission_mine(thread).await { Ok(m) => m, Err(e) => return fail(&e) };
        let text = s(a, "markdown").to_string();
        if let Err(e) = m.lock(&text) { return fail(&e) }
        let now = now_s();
        self.commit_events(vec![save(&m, now), set(contract_key(&m.id), text, now)]).await;
        (true, json!({"missionId": m.id, "assertions": m.contract, "next": "Plan with mission_plan: milestones of small tasks. Every assertion must be covered by a task or by the covers of a milestone, and every milestone ends at gates that judge it: the validator, or checks Backplane runs itself (erc_zero, drc_zero, unrouted_zero)."}))
    }
    /// The tool mission_plan {milestones}: checked, then the person is asked. Planning again before their answer replaces the plan and its ask.
    pub async fn tool_mission_plan(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let _g = GATE.lock().await;
        let mut m = match self.mission_mine(thread).await { Ok(m) => m, Err(e) => return fail(&e) };
        if m.state == State::Awaiting { let _ = m.revise(); }
        if m.state != State::Scoping { return fail("the plan is set while the mission is being scoped; a running mission takes the next round of a milestone planned in rounds (mission_round) and fix tasks (mission_fix)") }
        let milestones: Vec<Milestone> = match serde_json::from_value(a.get("milestones").cloned().unwrap_or(Value::Null)) { Ok(v) => v, Err(e) => return fail(&format!("milestones must be a list of {{id, title?, stage?, gates, rounds?, covers?, tasks: [{{id, role, title?, prompt, files?, asserts?, needs?, watches?, checks?}}]}}: {e}")) };
        m.milestones = fresh_plan(milestones); m.at = 0;
        if let Err(e) = every_milestone_judged(&m) { return fail(&e) }
        if let Some(t) = m.milestones.iter().flat_map(|x| &x.tasks).find(|t| t.prompt.trim().is_empty()) { return fail(&format!("task {} has no prompt: a fresh thread knows only what its prompt says", t.id)) }
        if let Err(e) = m.submit() { return fail(&e) }
        let now = now_s(); let ask = hub_id("q", now, self.seq_n());
        let open: Vec<String> = { let w = self.world().await; w.asks.iter().filter(|(_, k)| k.thread == thread && k.tool == APPROVE_TOOL).map(|(i, _)| i.clone()).collect() };
        for id in &open { let pend = self.pending_ev(thread, 0, id, now).await; self.commit_events(vec![json!({"$":"AskClosed","id":id,"answer":"replaced by a new plan","at":now}), pend]).await }
        let mut ev = vec![save(&m, now)];
        ev.push(json!({"$":"AskOpened","id":ask,"thread":thread,"kind":"input","tool":APPROVE_TOOL,"detail":brief::plan_summary(&m),"options":format!("{APPROVE_YES}\n{APPROVE_NO}"),"at":now}));
        ev.push(self.pending_ev(thread, 1, "", now).await);
        self.commit_events(ev).await;
        // a plan with a milestone planned in rounds is told of the notes it will answer; any other plan reads what it always read
        let rounds = if m.milestones.iter().any(|x| x.open) { "when a round of a milestone planned in rounds has ended or such a milestone begins with nothing planned (answer with mission_round or mission_close), " } else { "" };
        // tasks the plan lists side by side that write one document will not run so: said now, while the plan can still be changed
        let turns = m.turns();
        let note = format!("The person was asked to approve the plan. End your turn: nothing starts before their yes, and Backplane runs the tasks itself once they give it. You are told {rounds}when a milestone needs fix tasks or the mission ends.");
        let note = if turns.is_empty() { note } else { format!("{note} {}", brief::turns_note(&turns)) };
        (true, json!({"missionId": m.id, "state": "awaiting approval", "oneAtATime": turns, "note": note}))
    }
    /// The person answered the plan's ask.
    pub async fn mission_answer(self: &Arc<Self>, ask: &str, thread: &str, answer: &str) -> Result<(), String> {
        let id = {
            let _g = GATE.lock().await;
            let now = now_s(); let pend = self.pending_ev(thread, 0, ask, now).await;
            let mut ev = vec![json!({"$":"AskClosed","id":ask,"answer":answer,"at":now}), pend];
            let Some(mut m) = self.mission_of(thread).await.filter(|m| m.thread == thread && m.state == State::Awaiting) else { self.commit_events(ev).await; return Ok(()) };
            let yes = answer == APPROVE_YES;
            if yes { m.approve()? } else { m.revise()? }
            ev.push(save(&m, now)); self.commit_events(ev).await;
            if !yes { self.mission_say(thread, "info", "The mission's plan is not approved. Tell the agent what to change; it plans again and asks again.".into()).await; return Ok(()) }
            self.mission_say(thread, "info", "Mission approved: Backplane starts its tasks, each in a fresh thread under this one.".into()).await;
            m.id
        };
        let me = self.clone(); tokio::spawn(async move { me.mission_pump(&id).await });
        Ok(())
    }
    /// The tool mission_status {}: the mission of the calling thread (its orchestrator, or a task's or validator's thread), with what
    /// its threads have spent as read now and what is left (`status_spend`). In a mission that is done the orchestrator's thread
    /// counts as it stood when the mission ended: what it uses afterwards is not the mission's.
    pub async fn tool_mission_status(self: &Arc<Self>, thread: &str) -> (bool, Value) {
        let Some(m) = self.mission_of(thread).await else { return fail("this thread has no mission") };
        let led = self.mission_led(&m).await;
        let t = self.mission_tally(&m, led.as_ref()).await;
        let left = self.mission_left(&m).await;
        (true, status_spend(&m, &t, left))
    }
    /// The tool mission_round {milestone, tasks}: the next round of the milestone at work, which is planned in rounds, by the orchestrator,
    /// once the round before has ended (or the first round of a milestone that begins with nothing planned). The rules are
    /// `Mission::add_round`; the hub starts the tasks.
    pub async fn tool_mission_round(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let (m, ms, round, ids) = {
            let _g = GATE.lock().await;
            let mut m = match self.mission_mine(thread).await { Ok(m) => m, Err(e) => return fail(&e) };
            let tasks: Vec<Task> = match serde_json::from_value(a.get("tasks").cloned().unwrap_or(Value::Null)) { Ok(v) => v, Err(e) => return fail(&format!("tasks must be a list of {{id, role, title?, prompt, files?, asserts?, needs?, answers?, watches?, checks?}}: {e}")) };
            if let Some(t) = tasks.iter().find(|t| t.prompt.trim().is_empty()) { return fail(&format!("task {} has no prompt: a fresh thread knows only what its prompt says", t.id)) }
            let (ms, ids) = (s(a, "milestone").trim().to_string(), tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>());
            if let Err(e) = m.add_round(&ms, tasks) { return fail(&e) }
            let round = m.milestones.get(m.at).map_or(1, |x| x.wave + 1);
            self.commit_events(vec![save(&m, now_s())]).await; (m, ms, round, ids)
        };
        let (me, id) = (self.clone(), m.id.clone()); tokio::spawn(async move { me.mission_pump(&id).await });
        // of the round just planned only: the tasks of the rounds before it have ended
        let turns = m.turns_now();
        let note = "The round is queued; Backplane runs its tasks and sends you their reports in one note when the round has ended. End your turn.".to_string();
        let note = if turns.is_empty() { note } else { format!("{note} {}", brief::turns_note(&turns)) };
        (true, json!({"ok": true, "missionId": m.id, "milestone": ms, "round": round, "tasks": ids, "oneAtATime": turns, "note": note}))
    }
    /// The tool mission_close {milestone, dismiss?: [{issue, why}]}: the orchestrator closes the milestone at work, which is planned in
    /// rounds. It passes nothing: the milestone's own checks run and its validator judges it, as for every milestone. The rules are
    /// `Mission::close` (refused while a reported issue is neither answered nor dismissed with a reason).
    pub async fn tool_mission_close(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let (m, ms) = {
            let _g = GATE.lock().await;
            let mut m = match self.mission_mine(thread).await { Ok(m) => m, Err(e) => return fail(&e) };
            let dismiss: Vec<Dismissal> = match a.get("dismiss") { None | Some(Value::Null) => vec![], Some(v) => match serde_json::from_value(v.clone()) { Ok(d) => d, Err(e) => return fail(&format!("dismiss must be a list of {{issue, why}}: {e}")) } };
            let ms = s(a, "milestone").trim().to_string();
            if let Err(e) = m.close(&ms, dismiss) { return fail(&e) }
            self.commit_events(vec![save(&m, now_s())]).await; (m, ms)
        };
        let (me, id) = (self.clone(), m.id.clone()); tokio::spawn(async move { me.mission_pump(&id).await });
        (true, json!({"ok": true, "missionId": m.id, "milestone": ms, "next": "validation", "note": "The milestone is closed: Backplane checks it and its validator judges it now. End your turn; you are told if it needs fix tasks, and when a later milestone planned in rounds needs its next round."}))
    }
    /// The tool mission_fix {milestone, tasks}: the fix tasks of a failed validation, by the orchestrator.
    pub async fn tool_mission_fix(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let m = {
            let _g = GATE.lock().await;
            let mut m = match self.mission_mine(thread).await { Ok(m) => m, Err(e) => return fail(&e) };
            let tasks: Vec<Task> = match serde_json::from_value(a.get("tasks").cloned().unwrap_or(Value::Null)) { Ok(v) => v, Err(e) => return fail(&format!("tasks must be a list of {{id, role, title?, prompt, files?, asserts?, needs?, checks?}}: {e}")) };
            if let Some(t) = tasks.iter().find(|t| t.prompt.trim().is_empty()) { return fail(&format!("task {} has no prompt", t.id)) }
            if let Err(e) = m.add_fix(s(a, "milestone"), tasks) { return fail(&e) }
            self.commit_events(vec![save(&m, now_s())]).await; m
        };
        let (me, id) = (self.clone(), m.id.clone()); tokio::spawn(async move { me.mission_pump(&id).await });
        let turns = m.turns_now();
        let note = "The fix tasks are queued; Backplane runs them and validates the milestone again. End your turn.".to_string();
        let note = if turns.is_empty() { note } else { format!("{note} {}", brief::turns_note(&turns)) };
        (true, json!({"missionId": m.id, "state": "running", "oneAtATime": turns, "note": note}))
    }
    /// The tool mission_verdict {failed, notes}: the validator's answer for the milestone it was started to judge. Once.
    pub async fn tool_mission_verdict(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let m = {
            let _g = GATE.lock().await;
            let Some(mut m) = self.mission_of(thread).await else { return fail("this thread has no mission") };
            // the person stopped it while this validator judged: its verdict is not taken, and it is told why in the words every tool uses
            if m.state == State::Stopped { return fail(STOPPED) }
            let Some(cur) = m.milestones.get(m.at).filter(|x| !x.validator.is_empty() && x.validator == thread).map(|x| x.id.clone()) else { return fail("only the validator of the milestone at work gives its verdict, and only once") };
            let failed: Vec<String> = a.get("failed").and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(|t| t.trim().to_string())).filter(|t| !t.is_empty()).collect()).unwrap_or_default();
            if a.get("failed").and_then(Value::as_array).is_none() { return fail("failed is required: the list of check names and assertion ids that do not hold (empty when all hold)") }
            // a paused mission takes no verdict (`Mission::validated`): its validator is told what follows, as the person was when they paused it
            if m.state == State::Paused { return fail("the mission is paused and takes no verdict now: end your turn. The milestone is validated again when the mission goes on") }
            if let Err(e) = m.validated(&cur, failed) { return fail(&e) }
            // what failed is owed to the orchestrator as one note, from this validator: it is in the outbox in the commit that records the verdict
            m.note_fix(&cur, thread, s(a, "notes"));
            // it passed and the milestone after it begins with nothing planned: the note that asks for its first round is owed from this commit too
            self.mission_note_plan(&mut m, None).await;
            self.commit_events(vec![save(&m, now_s())]).await;
            self.mission_judged(&m, &cur, "Validator's notes", s(a, "notes")).await;
            self.mission_notes(&mut m, &mut HashSet::new()).await;
            m
        };
        let (me, id) = (self.clone(), m.id.clone()); tokio::spawn(async move { me.mission_pump(&id).await });
        (true, json!({"missionId": m.id, "recorded": true, "note": "Verdict recorded. End your turn."}))
    }
    /// The tool mission_report {summary, checks?, values?, issues?, files?}: a task's thread sends its result up while its task is at work. A
    /// second report replaces the first. It is kept beside the mission and is the worker's word: it is what the next task and the validator
    /// are handed, and it passes or fails nothing.
    pub async fn tool_mission_report(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        const NOT_ONE: &str = "mission_report is for a mission's task thread: this thread is not one";
        let _g = GATE.lock().await;
        let Some(mut m) = self.mission_of(thread).await else { return fail(NOT_ONE) };
        if m.thread == thread { return fail(NOT_ONE) }
        if m.milestones.iter().any(|x| !x.validator.is_empty() && x.validator == thread) { return fail("a validator answers with mission_verdict, not mission_report") }
        let Some(t) = m.task_of(thread).cloned() else { return fail(NOT_ONE) };
        // a watcher that is held has nothing to report yet: what it is to check is not there before the task it watches has ended, and
        // it is told that end, in this thread, by Backplane's own note
        if let Some(why) = m.held_why(&t.id) { return fail(&why) }
        let r = Report::from_args(a);
        // first whether the task can still report (`m` is this call's own copy: nothing is kept unless the report is taken below), so that a
        // task that has ended is told so at once and not asked to mend a report that cannot be taken
        if let Err(e) = m.reported(&t.id, r.issues.clone()) { return fail(&e) }
        // a task whose role may change files has something it must have checked; a read-only one may have only read
        let writer = !m.roles.get(&t.role).is_some_and(|x| x.read_only);
        if let Err(e) = r.check(writer) { return fail(&e) }
        // what is taken is handed on whole: a report whose text would be cut in the next brief (a long task id on each open line) is refused
        let n = brief::report_text(&r, &t.id).chars().count();
        if n > brief::HANDOFF { return fail(&format!("the report is too long ({n} characters as the next task reads it, at most {}): shorten it", brief::HANDOFF)) }
        let now = now_s();
        self.commit_events(vec![set(report_key(&m.id, &t.id), serde_json::to_string(&r).unwrap_or_default(), now), save(&m, now)]).await;
        let issues: Vec<String> = (1..=r.issues.len()).map(|n| issue_id(&t.id, n)).collect();
        (true, json!({"ok": true, "task": t.id, "issues": issues, "note": "Reported. End your turn unless something is left to do."}))
    }
    /// A validation of `cur` was recorded: say that it passed or why the mission paused. (One that failed with a fix round left says nothing
    /// here: its note to the orchestrator is in the outbox, `Mission::note_fix`.)
    async fn mission_judged(&self, m: &Mission, cur: &str, by: &str, notes: &str) {
        let passed = m.milestones.iter().any(|x| x.id == cur && x.passed);
        if passed { self.mission_say(&m.thread, "info", format!("Milestone {cur} passed its validation.")).await }
        else if m.state == State::Paused { self.mission_say(&m.thread, "warn", brief::judged_note(&m.why, by, notes)).await }
    }
    /// What a check reads of the mission's project as it is saved now (`kind`), or why there is none: KiCad's report of the schematic
    /// ("erc") or of the board ("drc"), or Backplane's own reading of the board's outline ("outline": a file read, no process is run).
    /// Only the project's own schematic and board are read, found as the project names them. Never called under the lock.
    async fn mission_report(&self, m: &Mission, kind: &str) -> Result<Value, String> {
        #[cfg(test)] { if let Some(r) = report_canned(&self.hub, kind) { return r } }
        let root = self.world().await.cwd(&m.thread);
        if root.is_empty() { return Err("the mission's thread has no project folder".into()) }
        match kind {
            "erc" | "drc" => {
                let what = if kind == "erc" { "schematic" } else { "board" };
                let f = tokio::task::spawn_blocking(move || crate::files::kicad::project::read(&root)).await.map_err(|_| "the project could not be read".to_string())?;
                let path = if kind == "erc" { f.sch } else { f.pcb };
                if path.is_empty() || !std::path::Path::new(&path).is_file() { return Err(format!("the project has no saved {what}")) }
                let v = crate::files::kicad::checkrun::report_of(&self.hub, &crate::files::kicad::canonical::route(&path)).await.ok_or_else(|| format!("kicad-cli gave no report of the {what} (is KiCad installed where the hub runs?)"))?;
                if gates::is_report(kind, &v) { Ok(v) } else { Err(format!("kicad-cli's report of the {what} could not be read")) }
            }
            "outline" => tokio::task::spawn_blocking(move || outline_of(&root)).await.map_err(|_| "the project could not be read".to_string())?,
            "parity" => tokio::task::spawn_blocking(move || parity_ground(&root)).await.map_err(|_| "the project could not be read".to_string())?,
            "netlist" => {
                let f = tokio::task::spawn_blocking(move || crate::files::kicad::project::read(&root)).await.map_err(|_| "the project could not be read".to_string())?;
                if f.sch.is_empty() || !std::path::Path::new(&f.sch).is_file() { return Err("the project has no saved schematic".into()) }
                let v = crate::files::kicad::checkrun::netlist_of(&self.hub, &crate::files::kicad::canonical::route(&f.sch)).await.ok_or_else(|| "kicad-cli gave no netlist of the schematic (is KiCad installed where the hub runs?)".to_string())?;
                if gates::is_report("netlist", &v) { Ok(v) } else { Err(gates::unread("net").to_string()) }
            }
            "bom" => tokio::task::spawn_blocking(move || bom_of(&root)).await.map_err(|_| "the project could not be read".to_string())?,
            _ => if let Some(folder) = kind.strip_prefix("gerbers:") {
                self.mission_gerbers(&root, folder).await
            } else {
                Err(format!("Backplane has nothing that reads {kind}"))
            },
        }
    }
    /// `gerbers_match`: read the kept fab files in `folder` inside `root`, run a fresh Gerber + Excellon drill export of the saved board
    /// into a temporary cache folder, confirm the board was not saved mid-check, and build the comparison report via `gerber::fresh::report`.
    async fn mission_gerbers(&self, root: &str, folder: &str) -> Result<Value, String> {
        let root_s = root.to_string();
        let folder_s = folder.to_string();
        let prep = tokio::task::spawn_blocking(move || -> Result<(String, Option<Vec<(String, String)>>, (u64, Option<std::time::SystemTime>)), String> {
            let f = crate::files::kicad::project::read(&root_s);
            if f.pcb.is_empty() || !std::path::Path::new(&f.pcb).is_file() { return Err("the project has no saved board".into()) }
            if !f.pcb.ends_with(".kicad_pcb") { return Err("the project's board is not a KiCad board".into()) }
            let pcb = crate::files::kicad::canonical::route(&f.pcb);
            let meta = std::fs::metadata(&pcb).map_err(|e| format!("the saved board could not be read: {e}"))?;
            let stamp = (meta.len(), meta.modified().ok());
            let (dir, rel) = crate::files::kicad::canonical::direct(&root_s, &folder_s);
            if !crate::files::fm::safe(&rel) { return Err(format!("{folder_s} leaves the project folder")) }
            let rr = crate::plat::fs::canonicalize(std::path::Path::new(&dir)).map_err(|_| "the project folder could not be read".to_string())?;
            let Some(kept_dir) = crate::files::fm::contained(std::path::Path::new(&dir), &rel) else {
                // tell a truly missing folder apart from a symlink that leaves the project root
                let mut cur = rr.clone();
                for part in rel.split('/').filter(|p| !p.is_empty()) {
                    cur.push(part);
                    match std::fs::symlink_metadata(&cur) {
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((pcb, None, stamp)),
                        Err(_) => return Err(format!("{folder_s} could not be read")),
                        Ok(m) if m.file_type().is_symlink() => {
                            let ok = crate::plat::fs::canonicalize(&cur).is_ok_and(|c| c == rr || c.starts_with(&rr));
                            if !ok { return Err(format!("{folder_s} leaves the project folder")) }
                        }
                        Ok(_) => {}
                    }
                }
                return Err(format!("{folder_s} leaves the project folder"))
            };
            if !kept_dir.is_dir() { return Err(format!("{folder_s} is not a folder")) }
            let mut entries: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(&kept_dir).map_err(|e| format!("{folder_s}: {e}"))?
                .flatten().filter_map(|e| { let n = e.file_name().to_str()?.to_string(); let ft = e.file_type().ok()?; ft.is_file().then_some((n, e.path())) }).collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            if entries.len() > 200 { return Err(format!("{folder_s} holds too many files to compare")) }
            let mut total: usize = 0;
            let mut kept = vec![];
            for (name, path) in entries {
                if !(crate::files::kicad::gerber::names::is_gerber(&name) || crate::files::kicad::gerber::names::is_drill(&name)) { continue }
                let bytes = std::fs::read(&path).map_err(|e| format!("{name}: {e}"))?;
                total = total.saturating_add(bytes.len());
                if total > 64 * 1024 * 1024 { return Err(format!("{folder_s} holds too many files to compare")) }
                kept.push((name, String::from_utf8_lossy(&bytes).into_owned()));
            }
            Ok((pcb, Some(kept), stamp))
        }).await.map_err(|_| "the project could not be read".to_string())??;
        let (pcb, kept_opt, before) = prep;
        let Some(kept) = kept_opt else {
            return Ok(json!({"folder": folder, "kept": [], "fresh": [], "holes": {"files": [], "kept": 0, "fresh": 0, "missing_n": 0, "missing": [], "extra_n": 0, "extra": []}}))
        };
        if kept.is_empty() {
            return Ok(json!({"folder": folder, "kept": [], "fresh": [], "holes": {"files": [], "kept": 0, "fresh": 0, "missing_n": 0, "missing": [], "extra_n": 0, "extra": []}}))
        }
        let prec5 = crate::files::kicad::gerber::fresh::precision5(&kept)
            .map_err(|_| format!("the files in {folder} do not share one coordinate format, so they cannot be compared: export them again"))?;
        let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let tmp = self.hub.cfg.home.join("cache").join("checks").join(format!("fab-{}-{uniq}", std::process::id()));
        let exp = crate::files::kicad::checkrun::fab_export(&self.hub, &pcb, &tmp, prec5).await;
        if let Err(e) = exp { let _ = std::fs::remove_dir_all(&tmp); return Err(e) }
        let folder_s = folder.to_string();
        tokio::task::spawn_blocking(move || -> Result<Value, String> {
            let read_fresh = (|| -> Result<Vec<(String, String)>, String> {
                let mut entries: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(&tmp).map_err(|e| format!("fresh export could not be read: {e}"))?
                    .flatten().filter_map(|e| { let n = e.file_name().to_str()?.to_string(); let ft = e.file_type().ok()?; ft.is_file().then_some((n, e.path())) }).collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                let mut out = vec![];
                for (name, path) in entries {
                    if !(crate::files::kicad::gerber::names::is_gerber(&name) || crate::files::kicad::gerber::names::is_drill(&name)) { continue }
                    let bytes = std::fs::read(&path).map_err(|e| format!("{name}: {e}"))?;
                    out.push((name, String::from_utf8_lossy(&bytes).into_owned()));
                }
                Ok(out)
            })();
            let _ = std::fs::remove_dir_all(&tmp);
            let fresh = read_fresh?;
            let after = std::fs::metadata(&pcb).map(|m| (m.len(), m.modified().ok())).map_err(|e| format!("the saved board could not be read: {e}"))?;
            if after != before { return Err("the board was saved while it was being checked".into()) }
            crate::files::kicad::gerber::fresh::report(&folder_s, &kept, &fresh)
        }).await.map_err(|_| "the fresh export could not be read".to_string())?
    }
    /// `params_match`: read what every needed task reported (`mission_said`) and the saved Python script (`canonical::direct` +
    /// `files::ops::read`, bounded to 256 KiB), then compare them through `gates::params`. Never called under GATE.
    async fn mission_params(&self, m: &Mission, t: &Task, file: &str) -> Result<Option<Vec<String>>, String> {
        let said = self.mission_said(m, &t.needs).await;
        let mut reported: Vec<(String, String, String)> = vec![];
        for n in &t.needs {
            let Some((_, Some(rep), _)) = said.iter().find(|(id, _, _)| id == n) else { return Err(format!("task {n} sent no report")) };
            for (k, v) in &rep.values { reported.push((n.clone(), k.clone(), v.clone())) }
        }
        let root = self.world().await.cwd(&m.thread);
        if root.is_empty() { return Err("the mission's thread has no project folder".into()) }
        let (dir, rel) = crate::files::kicad::canonical::direct(&root, file);
        let f2 = file.to_string();
        let bytes = tokio::task::spawn_blocking(move || crate::files::ops::read(std::path::Path::new(&dir), &rel).map_err(|e| format!("{f2}: {e}"))).await.map_err(|_| "the script could not be read".to_string())??;
        if bytes.len() > 262_144 { return Err(format!("{file} is too large to compare (over 256 KiB)")) }
        let text = String::from_utf8(bytes).map_err(|_| format!("{file} is not text"))?;
        Ok(gates::params(&reported, &text))
    }
    /// Backplane's own checks, read from the files as they are saved now: each of a milestone's gates that is its own (`own`: the gates'
    /// names; one ERC, one DRC at most) and every check of each of `tasks` (task ids), each under the name a milestone fails on it
    /// (`check_name`). What a check reads is had once in a call, whoever asks for it (one ERC serves `erc_zero` and every `erc_sheet`),
    /// and nothing is kept after the call. It takes its time (KiCad runs) and is never called under the lock.
    /// This is the one place that turns an answer into passed, failed or unknown. What could not be had, and what its reader could not
    /// read, is unknown, with why. Nothing but a reader's empty list of findings is ever passed.
    pub(super) async fn mission_checks(&self, m: &Mission, own: &[String], tasks: &[String]) -> Checked {
        let mut out = Checked::default(); let mut reports: BTreeMap<String, Result<Value, String>> = BTreeMap::new();
        for g in own {
            let Some(kind) = gates::report_of(g) else { continue };
            if !reports.contains_key(kind) { let r = self.mission_report(m, kind).await; reports.insert(kind.to_string(), r); }
            match &reports[kind] {
                Ok(v) => { let f = gates::failures(g, v); if f.is_empty() { out.passed.push(g.clone()) } else { out.failed.push((g.clone(), f)) } }
                Err(e) => out.unknown.push((g.clone(), e.clone())),
            }
        }
        for t in tasks.iter().filter_map(|id| m.task(id)) {
            for c in &t.checks {
                let label = check_name(c, &t.id);
                // a check the plan's rules would refuse cannot be in a plan; one that is here all the same is not read, and says why
                let (name, arg) = match check_of(c) { Ok(x) => x, Err(e) => { out.unknown.push((label, e)); continue } };
                if name == "params_match" {
                    match self.mission_params(m, t, &arg).await {
                        Err(e) => out.unknown.push((label, e)),
                        Ok(None) => out.unknown.push((label, gates::unread("params_match").to_string())),
                        Ok(Some(found)) if found.is_empty() => out.passed.push(label),
                        Ok(Some(found)) => out.failed.push((label, found)),
                    }
                    continue
                }
                if name == "gerbers_match" {
                    let kind = format!("gerbers:{arg}");
                    if !reports.contains_key(&kind) { let r = self.mission_report(m, &kind).await; reports.insert(kind.clone(), r); }
                    match &reports[&kind] {
                        Err(e) => out.unknown.push((label, e.clone())),
                        Ok(v) => match gates::gerbers_match(v) {
                            None => out.unknown.push((label, format!("the comparison of {arg} could not be read"))),
                            Some(found) if found.is_empty() => out.passed.push(label),
                            Some(found) => out.failed.push((label, found)),
                        },
                    }
                    continue
                }
                if name == "parity_zero" {
                    if !reports.contains_key("parity") { let r = self.mission_report(m, "parity").await; reports.insert("parity".into(), r); }
                    if let Err(e) = &reports["parity"] { out.unknown.push((label, e.clone())); continue }
                    if !reports.contains_key("erc") { let r = self.mission_report(m, "erc").await; reports.insert("erc".into(), r); }
                    match &reports["erc"] {
                        Err(e) => { out.unknown.push((label, format!("the schematic could not be read, so nothing compared the board with it: {e}"))); continue }
                        Ok(v) if !gates::is_report("erc", v) => { out.unknown.push((label, format!("the schematic could not be read, so nothing compared the board with it: {}", gates::unread("erc_sheet")))); continue }
                        Ok(_) => {}
                    }
                }
                let Some(kind) = gates::reads(&name) else { out.unknown.push((label, gates::unread(&name).to_string())); continue };
                if !reports.contains_key(kind) { let r = self.mission_report(m, kind).await; reports.insert(kind.to_string(), r); }
                match &reports[kind] {
                    Err(e) => out.unknown.push((label, e.clone())),
                    Ok(v) => match gates::read(&name, &arg, v) {
                        None => out.unknown.push((label, gates::unread(&name).to_string())),
                        Some(found) if found.is_empty() => out.passed.push(label),
                        Some(found) => out.failed.push((label, found)),
                    },
                }
            }
        }
        out
    }
    /// The milestone's tasks are done and its own checks were run. A failed check sends it back for fixes with no validator started (none is
    /// spent on a board KiCad already faults). Else its validator starts, told what passed, and handed by name each check of a task that
    /// could not be read. A milestone of Backplane's own checks only passes here, or, a check that could not be run, pauses: nothing
    /// passes unchecked. True: there may be more to do now. Either way the caller sends what this left in the outbox.
    async fn mission_judge(self: &Arc<Self>, m: &mut Mission, milestone: &str, c: Checked) -> bool {
        let Some(ms) = m.milestones.get(m.at).filter(|x| x.id == milestone).cloned() else { return false };
        if !c.failed.is_empty() {
            let notes = c.failed.iter().map(|(g, f)| gates::note(g, f)).collect::<Vec<_>>().join("\n\n");
            if m.validated(milestone, c.failed.iter().map(|(g, _)| g.clone()).collect()).is_err() { return false }
            // the note comes from the milestone's last task: the orchestrator is told as it is of a validator's verdict. It is in the outbox in
            // the commit that records the failed check; the caller sends it (`mission_notes`)
            let from = ms.tasks.iter().rev().find(|t| !t.thread.is_empty()).map(|t| t.thread.clone()).unwrap_or_default();
            m.note_fix(milestone, &from, &notes);
            self.commit_events(vec![save(m, now_s())]).await;
            self.mission_judged(m, milestone, "Backplane's own checks", &notes).await;
            return false
        }
        if ms.gates.iter().any(|g| g == VALIDATOR) {
            // a task's check that could not be read is the validator's to judge, by its name and with why. A gate that could not be read
            // needs no word: it is not among what passed, so the validator's brief already has it as the validator's own to run
            let unread: Vec<(String, String)> = c.unknown.iter().filter(|(n, _)| !ms.gates.contains(n)).cloned().collect();
            return self.mission_validate(m, milestone, &c.passed, &unread).await
        }
        if let Some((g, why)) = c.unknown.first() {
            let why = format!("{g} of milestone {milestone} could not be checked: {why}");
            if m.pause(&why).is_ok() { self.commit_events(vec![save(m, now_s())]).await }
            self.mission_say(&m.thread, "warn", brief::resume_note(&why, "checks it again")).await;
            return false
        }
        if m.validated(milestone, vec![]).is_err() { return false }
        // the milestone after it may begin with nothing planned: the note that asks for its first round is in this commit, and the caller sends it
        self.mission_note_plan(m, None).await;
        self.commit_events(vec![save(m, now_s())]).await;
        self.mission_say(&m.thread, "info", format!("Milestone {milestone} passed Backplane's own checks: {}.", names(&c.passed))).await;
        true
    }

    /// The tool mission_control {action: pause | resume | retry, task?}: the orchestrator pauses or resumes its mission, or has a failed task run again
    /// (which resumes a mission that paused). What it may do is `Mission::control`'s to say: a mission the person paused themselves
    /// is theirs to resume, and stopping one or raising its budget is theirs alone (`mission_person`).
    pub async fn tool_mission_control(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let m = {
            let _g = GATE.lock().await;
            let mut m = match self.mission_mine(thread).await { Ok(m) => m, Err(e) => return fail(&e) };
            if let Err(e) = m.control(s(a, "action"), s(a, "task")) { return fail(&e) }
            self.commit_events(vec![save(&m, now_s())]).await; m
        };
        let (me, id) = (self.clone(), m.id.clone()); tokio::spawn(async move { me.mission_pump(&id).await });
        (true, status_json(&m))
    }
    /// The person's own controls, from the panel of the mission's orchestrator thread (the RPC `mission.control {thread, action,
    /// value}`; no tool of an agent's reaches this): `pause`, `resume`, `retry` (`value`: the task), `budget` (`value`: the new
    /// budget in dollars) and `stop`, as `Mission::person` takes them. The mission is changed under the lock; what the person did
    /// is said in the thread as a plain line, which starts no turn (the orchestrator is not told of a stop or a pause). A stop
    /// also writes what the mission's threads had spent and marks the mission as ended (`mission.done.<id>`) in the same commit:
    /// from then on its orchestrator's thread counts as it stood at the stop (`mission_led`), whatever that thread does next.
    /// The threads to stop (on a stop every thread the mission ran, not only those at work: one whose task failed may still own
    /// work that would start a turn in it; on a retry the run that was given up) are stopped after the lock is released
    /// (`mission_cut`): a cancelled task's end comes back through `mission_task_end`, which takes the lock itself.
    pub async fn mission_person(self: &Arc<Self>, thread: &str, action: &str, value: &str) -> Result<(), String> {
        let (m, gone) = {
            let _g = GATE.lock().await;
            let mut m = match self.mission_of(thread).await { Some(m) if m.thread == thread => m, _ => return Err("this thread leads no mission".into()) };
            // the parser's own words are for a thread's budget ("leave empty for unlimited"), which a mission's raise is not
            let nano = if action == "budget" { match super::budget::parse_usd(value) { Ok(Some(n)) => n, Ok(None) => 0, Err(_) => return Err(format!("{BUDGET_ASK} (at most ${})", super::budget::MAX_USD)) } } else { 0 };
            let gone = m.person(action, value, nano)?;
            let now = now_s(); let mut ev = vec![];
            if m.state == State::Stopped {
                let t = self.mission_tally(&m, None).await;
                m.record_day(&crate::missions::utc_day(now), t.total_nano, now);
                ev.push(save(&m, now));
                ev.push(set(spend_key(&m.id), serde_json::to_string(&t).unwrap_or_default(), now)); ev.push(set(format!("mission.done.{}", m.id), "1".into(), now));
                // and its orchestrator's thread, pinned for a role `orchestrator`, is a plain thread again from this same commit
                if m.roles.contains_key(ORCHESTRATOR) { ev.push(set(crate::missions::pin_key(&m.thread), String::new(), now)) }
                if action == "abandon" {
                    let open: Vec<String> = { let w = self.world().await; w.asks.iter().filter(|(_, k)| k.thread == thread && k.tool == APPROVE_TOOL).map(|(i, _)| i.clone()).collect() };
                    for aid in &open { let pend = self.pending_ev(thread, 0, aid, now).await; ev.push(json!({"$":"AskClosed","id":aid,"answer":"abandoned by you","at":now})); ev.push(pend); }
                }
            } else {
                ev.push(save(&m, now));
            }
            self.commit_events(ev).await;
            self.mission_say(&m.thread, if matches!(action, "pause" | "stop" | "abandon") { "warn" } else { "info" }, brief::person_note(&m, action, value, gone.len())).await;
            (m, gone)
        };
        let cut: Vec<String> = if m.state == State::Stopped { m.threads().into_iter().map(|(_, th)| th).collect() } else { gone };
        self.mission_cut(&m, &cut, false).await;
        let (me, id) = (self.clone(), m.id.clone()); tokio::spawn(async move { me.mission_pump(&id).await });
        Ok(())
    }
    /// Threads of a mission are stopped for good (`threads`: every thread a mission the person stopped ran, or the run their Retry
    /// gave up). Called with the mission's lock open: a cancelled task's end comes back through `mission_task_end`, which takes it.
    /// Each thread is settled first, so that what it still owns files its report and starts no turn in it (agents/mailroom.rs
    /// `inbound_ref`); then the hub's task of it, while that has not ended, is cancelled as the orchestrator's own task_cancel
    /// would cancel it; then everything it owns stops with it (agents/settle.rs: watched work, wakes, locks, the tasks it delegated
    /// and the threads it launched). `unended`: only a thread whose task has not ended is touched (the start's repair, which leaves
    /// alone a thread the person may have opened again since the stop).
    async fn mission_cut(self: &Arc<Self>, m: &Mission, threads: &[String], unended: bool) {
        for th in threads {
            let (task, settled) = { let w = self.world().await;
                (w.tasks.iter().find(|(_, k)| k.child == *th && k.parent == m.thread && !k.terminal()).map(|(id, _)| id.clone()), w.threads.get(th.as_str()).map_or(true, |t| t.settled)) };
            if unended && task.is_none() { continue }
            if !settled { self.commit_events(vec![json!({"$":"ThreadSettled","id":th,"manual":false,"at":now_s()})]).await }
            if let Some(task) = task {
                let (ok, v) = self.tool_task_cancel(&m.thread, &json!({"taskId": task})).await;
                if !ok { eprintln!("mission {}: thread {th} could not be stopped: {}", m.id, s(&v, "error")) }
            }
            self.settle_work(th).await;
        }
    }

    /// Act on what the mission needs next, until it waits. Tasks at work when it paused still end; nothing new starts. What it owes its
    /// threads is sent first, whatever its state; then what its threads have spent is read (`mission_spend`), so that the budget is held
    /// to what was spent by now and not only to the tasks that have ended.
    pub async fn mission_pump(self: &Arc<Self>, id: &str) {
        let mut tried = HashSet::new();
        for round in 0..64 {
            let g = GATE.lock().await;
            let Some(mut m) = self.mission_get(id).await else { return };
            // when the mission asked to draw different schematic sheets concurrently under co-editing KiCad, observe live co-editing state
            if m.sheets_together {
                let root = self.world().await.cwd(&m.thread);
                let live = if root.is_empty() { false } else {
                    let f = crate::files::kicad::project::read(&root);
                    let p = if !f.sch.is_empty() { f.sch } else { f.pro };
                    !p.is_empty() && crate::files::kicad::ipc::coedit_live(&crate::files::kicad::canonical::route(&p))
                };
                if m.observed(live) { self.commit_events(vec![save(&m, now_s())]).await }
            }
            // a watcher whose task has ended is owed its wake. A task's end queues it in its own commit (`mission_task_end`); one that
            // ended any other way (it could not start) is caught here, before the outbox is sent
            if self.mission_wake(&mut m, None).await { self.commit_events(vec![save(&m, now_s())]).await }
            self.mission_notes(&mut m, &mut tried).await;
            let spent = self.mission_spend(&mut m, round == 0).await;
            match m.next() {
                Next::Dispatch(ids) => { for tid in ids { self.mission_start(&mut m, &tid).await } }
                Next::Validate(x) => {
                    let Some(ms) = m.milestones.get(m.at).cloned() else { return };
                    // the checks its tasks named run again now, whatever they found when their round ended: every task's, of every round
                    let tasks: Vec<String> = ms.tasks.iter().filter(|t| !t.checks.is_empty()).map(|t| t.id.clone()).collect();
                    if tasks.is_empty() && !ms.gates.iter().any(|g| gates::report_of(g).is_some()) { let more = self.mission_judge(&mut m, &x, Checked::default()).await; self.mission_notes(&mut m, &mut tried).await; if !more { return } continue }
                    // KiCad's check takes its time: it runs with the lock open, and what it found counts only if the mission still waits for it
                    drop(g);
                    let checked = self.mission_checks(&m, &ms.gates, &tasks).await;
                    let _g = GATE.lock().await;
                    let Some(mut m) = self.mission_get(id).await.filter(|now| now.next() == Next::Validate(x.clone())) else { continue };
                    // a failed check left its fix note in the outbox: it is sent here, the pump ends with the judgement
                    let more = self.mission_judge(&mut m, &x, checked).await; self.mission_notes(&mut m, &mut tried).await; if !more { return }
                }
                Next::Ask(why) => {
                    // what the person can do about it is in this thread's panel, and the line says which button (missions/brief.rs `paused_note`)
                    if m.pause(&why).is_ok() { self.commit_events(vec![save(&m, now_s())]).await; self.mission_say(&m.thread, "warn", brief::paused_note(&m, &why)).await }
                    return
                }
                Next::Done => {
                    let told = !self.world().await.setting(&format!("mission.done.{id}")).is_empty();
                    if !told { let now = now_s();
                        // the mission is over: its orchestrator's thread, pinned for a role `orchestrator`, is a plain thread again (the
                        // threads the mission started keep their pin: they are done)
                        let mut ev = vec![set(format!("mission.done.{id}"), "1".into(), now)];
                        if m.roles.contains_key(ORCHESTRATOR) { ev.push(set(crate::missions::pin_key(&m.thread), String::new(), now)) }
                        self.commit_events(ev).await;
                        // the verdict that ends a mission comes in the middle of its validator's turn, and a turn is counted when it ends: the
                        // figure is not said as the total while that turn, or the orchestrator's own, is still at work
                        let (led, judged) = { let w = self.world().await; (w.running(&m.thread), m.milestones.iter().rev().find_map(|x| x.validators.last()).is_some_and(|th| w.running(th))) };
                        let so_far = if judged { " so far, without the turn still at work (the mission's panel adds a validator's when it ends)" } else if led { " so far, without the turn of this thread that is still at work" } else { "" };
                        self.mission_say(&m.thread, "info", format!("Mission complete: every milestone passed its validation. Spent {}{so_far}.", crate::present::tokstats::money(spent))).await }
                    return
                }
                // a round has ended, or a milestone begins with nothing planned: the orchestrator plans. Its note was queued by the change that
                // made it so and was sent above. Where that change could not queue it (a mission resumed at a round's end) it is queued and
                // sent here. Either way the mission now waits for its orchestrator: the pump does not come round to this a second time.
                // A round whose tasks named checks was not noted by that change: its checks are owed first. They run here, with the lock open
                // as a milestone's do, and what they found counts only if the mission still stands at that round's end with the same checks
                // owed; then the note is queued with it, saved and sent. If something moved meanwhile (another pump queued the note, the
                // person paused the mission) the pump looks again: once the note is queued no check is owed, and it ends above
                Next::Plan(x) => {
                    let ids = m.round_checks();
                    if ids.is_empty() {
                        if self.mission_note_plan(&mut m, None).await { self.commit_events(vec![save(&m, now_s())]).await; self.mission_notes(&mut m, &mut tried).await }
                        return
                    }
                    drop(g);
                    let checked = self.mission_checks(&m, &[], &ids).await;
                    let _g = GATE.lock().await;
                    let Some(mut m) = self.mission_get(id).await.filter(|now| now.next() == Next::Plan(x.clone()) && now.round_checks() == ids) else { continue };
                    if self.mission_note_checked(&mut m, &checked).await { self.commit_events(vec![save(&m, now_s())]).await; self.mission_notes(&mut m, &mut tried).await }
                    return
                }
                Next::Fix(..) | Next::Wait => return,
            }
        }
    }
    /// Start one task in a fresh thread with its role's settings. One that cannot start is a failed task (the mission then asks).
    async fn mission_start(self: &Arc<Self>, m: &mut Mission, tid: &str) {
        let Some(t) = m.task(tid).cloned() else { return };
        // a watcher whose task could not start, in this same pass, has nothing to watch: it stays as it is, and the mission asks the
        // person about that task (`Mission::next`); it starts beside the run they have started again
        let watched = if t.watches.is_empty() { None } else { m.task(&t.watches).map(|x| (x.id.clone(), x.state)) };
        if matches!(watched, Some((_, TaskState::Failed))) { return }
        let role = m.roles.get(&t.role).cloned().unwrap_or_default();
        let contract = self.world().await.setting(&contract_key(&m.id)).to_string();
        // a watcher that starts after its task has ended (no room beside it, or one task at a time) is handed what that task said,
        // as its wake would have said it
        let mut from = t.needs.clone();
        if let Some((x, TaskState::Done)) = watched { if !from.contains(&x) { from.push(x) } }
        let handoffs = self.mission_handoffs(m, &from).await;
        let mut args = json!({"prompt": brief::task_prompt(m, &contract, &t, &handoffs), "title": format!("{}: {}", t.id, if t.title.trim().is_empty() { t.role.as_str() } else { t.title.trim() }),
            "provider": role.provider, "model": role.model, "effort": role.effort, "speed": role.speed, "read_only": role.read_only});
        if !role.account.is_empty() { args["account"] = json!(role.account) }
        // the thread is the mission's from the commit that creates it: its end is the hub's to take even if it comes at once. And it is
        // pinned from that commit to what its role names (`pin_key`): no limit its first turn meets moves it to another provider or model
        let (ok, v) = self.delegate_bound(&m.thread, &args, Some((m.id.as_str(), true))).await;
        let now = now_s();
        if ok {
            let child = s(&v, "childThreadId").to_string();
            let _ = m.started(tid, &child);
            self.commit_events(vec![save(m, now)]).await;
        } else {
            let _ = m.started(tid, ""); let _ = m.ended(tid, false, 0);
            self.commit_events(vec![save(m, now)]).await;
            self.mission_say(&m.thread, "error", format!("Mission task {tid} could not start: {}", s(&v, "error"))).await;
        }
    }
    /// Start the milestone's validator: a fresh, read-only thread, told which checks (`checked`) Backplane ran and found passing, and
    /// which checks of the milestone's tasks it could not read (`unread`: each by its name, with why), which are the validator's to
    /// judge. False: the mission paused instead.
    async fn mission_validate(self: &Arc<Self>, m: &mut Mission, milestone: &str, checked: &[String], unread: &[(String, String)]) -> bool {
        let Some(x) = m.milestones.get(m.at).filter(|x| x.id == milestone).cloned() else { return false };
        let role = m.roles.get(VALIDATOR).cloned().unwrap_or_default();
        let contract = self.world().await.setting(&contract_key(&m.id)).to_string();
        // the handoffs are of the last tasks: the last round of a milestone planned in rounds (its brief names the earlier ones), or the last fix round
        let ids: Vec<String> = x.tasks.iter().filter(|t| t.round == x.round && t.wave == x.wave).map(|t| t.id.clone()).collect();
        let handoffs = self.mission_handoffs(m, &ids).await;
        let mut args = json!({"prompt": brief::validator_prompt_unread(m, &contract, &x, &handoffs, checked, unread), "title": format!("Validate {}{}", x.id, if x.round > 0 { format!(" (round {})", x.round + 1) } else { String::new() }),
            "provider": role.provider, "model": role.model, "effort": role.effort, "speed": role.speed, "read_only": true});
        if !role.account.is_empty() { args["account"] = json!(role.account) }
        let (ok, v) = self.delegate_bound(&m.thread, &args, Some((m.id.as_str(), true))).await;
        let now = now_s();
        if ok {
            let child = s(&v, "childThreadId").to_string();
            if m.validating(milestone, &child).is_err() { return false }
            self.commit_events(vec![save(m, now)]).await;
            true
        } else {
            let why = format!("the validator of milestone {milestone} could not start: {}", s(&v, "error"));
            if m.pause(&why).is_ok() { self.commit_events(vec![save(m, now)]).await }
            self.mission_say(&m.thread, "error", brief::resume_note(&why, "tries again")).await;
            false
        }
    }
    /// A delegated task ended (tasks.rs `task_end`). True: its thread is a mission's task or validator, and the hub took the end: the task is
    /// finished and marked delivered in the same commit as the mission's change, and nothing is sent to the orchestrator for it. True
    /// too, with nothing written, for a watcher that is held: its turn ended, its task has not.
    pub async fn mission_task_end(self: &Arc<Self>, f: &super::tasks::Finish) -> bool {
        let id = self.world().await.setting(&of_key(&f.child)).to_string();
        if id.is_empty() { return false }
        {
            let _g = GATE.lock().await;
            let Some(mut m) = self.mission_get(&id).await else { return false };
            if m.thread == f.child { return false } // the orchestrator's own thread, when it is itself someone's task
            // a watcher that is held (`Mission::held`): the turn it ended is not its task's end. Nothing is written, so its hub task stays
            // at work and the end of its next turn, the one its wake starts, comes here again; so does this same end at the hub's next
            // start (`mission_repair_end`), which finds it held or not as the mission then stands. Only a turn that ended well is so
            // taken: a watcher that failed or was cancelled has ended
            if f.want == "done" && m.task_of(&f.child).is_some_and(|t| m.held(&t.id)) { return true }
            // and a watcher that is no longer held while a turn of its thread is at work: its wake has started the turn it checks in, and
            // this end is of the turn before it, read before the wake went out (a turn that ended as the task it watches did, or an end
            // the hub's start took from the log before it sent what it owed). The end of the turn at work is the one that counts
            let watcher = m.task_of(&f.child).is_some_and(|t| !t.watches.is_empty());
            if f.want == "done" && watcher && self.world().await.running(&f.child) { return true }
            let spent = self.world().await.usage_of(&f.child).2;
            let now = now_s();
            let mut ev = vec![json!({"$":"TaskStateSet","task":f.id,"state":f.want,"summary":f.summary,"at":now}), json!({"$":"TaskDelivered","task":f.id,"at":now})];
            // `first`: a thread that stopped while it was held at its provider, said by its role's name before anything else of this end
            let (mut first, mut say) = (None, None);
            if let Some(tid) = m.task_of(&f.child).map(|t| t.id.clone()) {
                if m.ended(&tid, f.want == "done", spent).is_ok() {
                    // the end that completes a round of a milestone planned in rounds: the orchestrator's note is owed from this same commit
                    self.mission_note_plan(&mut m, Some((tid.as_str(), f.summary.as_str()))).await;
                    // and so is the wake of a watcher of this task: with what it said, to the watcher's own thread
                    self.mission_wake(&mut m, Some((tid.as_str(), f.summary.as_str()))).await;
                    ev.push(save(&m, now));
                    // it failed while its thread was held at its provider's limit, and the thread is pinned, so it was not moved: the person
                    // is told which role could not run, before the line that pauses the mission over the failed task (the pump's)
                    if f.want == "failed" && !m.over() {
                        if let (Some((target, reason, signin)), Some(t)) = (self.mission_pinned_wait(&f.child).await, m.task(&tid)) { first = Some(brief::pinned_note(t, &target, &reason, signin)) }
                    }
                }
            } else if m.unjudged(&f.child) {
                // the validator's thread ended and gave no verdict: nothing is assumed passed
                let why = format!("the validator of milestone {} ended without a verdict", m.milestones.get(m.at).map(|x| x.id.as_str()).unwrap_or(""));
                // said only when this end paused it: a mission that was paused already (by its orchestrator, or for another reason) keeps its own why
                let paused = m.state == State::Running && m.pause(&why).is_ok();
                ev.push(save(&m, now)); if paused { say = Some(brief::resume_note(&why, "starts a fresh validator")) }
                // a validator's thread is pinned as a task's is: one that stopped at its provider's limit is named by its role too, so
                // the person does not resume into the same limit unknowing
                if f.want == "failed" && !m.over() {
                    if let Some((target, reason, signin)) = self.mission_pinned_wait(&f.child).await { first = Some(brief::pinned_validator_note(m.milestones.get(m.at).map(|x| x.id.as_str()).unwrap_or(""), &target, &reason, signin)) }
                }
            }
            self.commit_events(ev).await;
            for t in [first, say].into_iter().flatten() { self.mission_say(&m.thread, "warn", t).await }
        }
        let me = self.clone(); tokio::spawn(async move { me.mission_pump(&id).await });
        true
    }
    /// The provider wait a pinned thread of a mission stopped in, as its record has it (`provider.resume.<thread>`): what the thread
    /// was to go on with, the provider's reason, and whether it waited for the person to sign the account in again. None: the thread
    /// is not pinned, or it waited for nothing. The record is not among the settings the agents' world keeps: it is read from the hub.
    async fn mission_pinned_wait(&self, child: &str) -> Option<(String, String, bool)> {
        if self.world().await.setting(&crate::missions::pin_key(child)).is_empty() { return None }
        let rec: Value = serde_json::from_str(&self.hub.setting(&format!("provider.resume.{child}")).await.unwrap_or_default()).ok()?;
        rec.is_object().then(|| (rec["target"].as_str().unwrap_or("").to_string(), rec["reason"].as_str().unwrap_or("").to_string(), rec["signin"].is_string()))
    }
    /// At start, an end the hub did not take before it stopped (tasks.rs `task_repair_run`): a mission's task or validator is taken now, as a live end
    /// is, and is not delivered to the orchestrator.
    pub async fn mission_repair_end(self: &Arc<Self>, r: &super::tasks::Repair) -> bool {
        let (state, summary) = match &r.state_set {
            Some((st, sum)) => (st.clone(), sum.clone()),
            None => { let w = self.world().await; match w.tasks.get(&r.id) { Some(k) => (k.state.clone(), k.summary.clone()), None => return false } }
        };
        let want = match state.as_str() { "done" => "done", "cancelled" => "cancelled", _ => "failed" };
        self.mission_task_end(&super::tasks::Finish { id: r.id.clone(), parent: r.parent.clone(), child: r.child.clone(), want, summary, deliver: None }).await
    }
    /// At start: every mission that is running, or that still owes a thread a note, is pumped once, so what a restart interrupted between two
    /// steps goes on and a note that was not delivered is sent. So is one that is done and was never said to be (`mission.done.<id>`): the
    /// hub went down between the verdict that ended it and the pump's commit that marks it ended and takes the pin off its
    /// orchestrator's thread, and that commit is made now. One that waits for its gap goes now: the hub that made its last try is gone,
    /// so that try is not still on its way. (While the hub stays up it is the tick, `mission_tick`, that sends a note once its gap has
    /// passed.) Before that, a mission the person stopped: its stop is one commit and its threads are stopped after it, so a hub that
    /// went down between the two left them as they were. They are stopped now (`mission_cut`, only a thread whose task has not
    /// ended: nothing is repeated at a later start).
    pub async fn mission_repair(self: &Arc<Self>) {
        let stopped: Vec<Mission> = { let w = self.world().await; w.st.entries_with_prefix("mission.").into_iter().filter(|(k, _)| is_mission_key(k)).filter_map(|(_, v)| serde_json::from_str::<Mission>(&v).ok()).filter(|m| m.state == State::Stopped).collect() };
        for m in &stopped { let all: Vec<String> = m.threads().into_iter().map(|(_, th)| th).collect(); self.mission_cut(m, &all, true).await }
        let ids: Vec<String> = { let w = self.world().await; w.st.entries_with_prefix("mission.").into_iter().filter(|(k, _)| is_mission_key(k)).filter_map(|(_, v)| serde_json::from_str::<Mission>(&v).ok())
            .filter(|m| m.state == State::Running || !m.outbox.is_empty() || (m.state == State::Done && w.setting(&format!("mission.done.{}", m.id)).is_empty())).map(|m| m.id).collect() };
        for id in ids {
            {
                let _g = GATE.lock().await;
                if let Some(mut m) = self.mission_get(&id).await {
                    // a note that was posted is caught by its marker before it is sent (mission_notes); one out of tries keeps its gap, then pauses the mission
                    let mut any = false;
                    for n in m.outbox.iter_mut().filter(|n| n.tries > 0 && n.tries < NOTE_TRIES && n.at > 0) { n.at = 0; any = true }
                    if any { self.commit_events(vec![save(&m, now_s())]).await }
                }
            }
            self.mission_pump(&id).await
        }
    }

    /// The hub's watch over its missions: once every TICK_S while the hub is up (`ticks`), and whenever a test calls it. Every mission that
    /// is running, or that still owes a thread a note, is ticked in a task of its own: one mission's failure ends neither the tick for
    /// the others nor the loop. What the tick counted for a mission that is not running any more is forgotten (`Watch`: in memory only).
    pub async fn mission_tick(self: &Arc<Self>) {
        let all: Vec<(String, bool)> = { let w = self.world().await; w.st.entries_with_prefix("mission.").into_iter().filter(|(k, _)| is_mission_key(k)).filter_map(|(_, v)| serde_json::from_str::<Mission>(&v).ok()).filter(|m| m.state == State::Running || !m.outbox.is_empty()).map(|m| (m.id.clone(), m.state == State::Running)).collect() };
        let running: Vec<String> = all.iter().filter(|(_, r)| *r).map(|(id, _)| id.clone()).collect();
        self.mission_watch.lock().unwrap().keep(&running);
        for (id, _) in all {
            let (me, mid) = (self.clone(), id.clone());
            if tokio::spawn(async move { me.mission_tick_one(&mid).await }).await.is_err() { eprintln!("mission {id}: its tick failed; the other missions are ticked all the same") }
        }
    }
    /// One mission's tick. First the pump: what is due is sent (this is the pump a note's retry gap waits for) and what can go on goes on.
    /// Then, for a running mission, under the lock, what would otherwise sit for ever:
    /// - a task that is at work by the mission's record while its thread has no turn (`Mission::idle`). Its thread waits for its provider
    ///   (`provider.resume.<thread>`): said once, and nothing else, because it goes on by itself. Its thread has nothing left to do
    ///   (`World::ready`) for the IDLE_TICKS-th tick in a row: the mission pauses and names the task. A pause, never a failure: the end
    ///   of a task may still be on its way, and a thread between two turns with work queued is not ready.
    /// - an orchestrator that has not answered the note that asked it to plan (`Mission::waits_on_orchestrator`), its thread idle for the
    ///   IDLE_TICKS-th tick in a row: it is sent one reminder, a note like any other (`Mission::note_again`). Reminded and idle that long
    ///   again, the mission pauses for the person and says what was not planned.
    /// The counts are in memory (`Watch`) and start again when a thing is not found idle on a tick. The lock is taken after the pump,
    /// which takes it itself, and the world is read in one look with nothing awaited meanwhile; the providers' resume records, which the
    /// world does not keep, are read from the hub after that look.
    async fn mission_tick_one(self: &Arc<Self>, id: &str) {
        self.mission_pump(id).await;
        let _g = GATE.lock().await;
        let Some(mut m) = self.mission_get(id).await else { return };
        if m.state != State::Running { self.mission_watch.lock().unwrap().forget(id); return }
        let owed = m.waits_on_orchestrator();
        // each idle task: its id, its thread, the thread's provider wait (its record, "" none), and whether the thread has nothing left to do;
        // and whether the orchestrator's thread has neither a turn at work nor anything left to do (one that waits for its provider goes on
        // by itself, and one with a question open waits for the person's answer: neither is taken for silent)
        let (seen, quiet) = { let w = self.world().await;
            let seen: Vec<(String, String, bool)> = m.idle(&|t: &str| w.running(t)).into_iter().filter_map(|tid| { let th = m.task(&tid)?.thread.clone(); let ready = w.ready(&th); Some((tid, th, ready)) }).collect();
            (seen, !w.running(&m.thread) && w.ready(&m.thread) && !w.asks.values().any(|a| a.thread == m.thread)) };
        // a provider's resume record is not among the settings the agents' world keeps (world.rs KEYS): it is read from the hub, with the world closed
        let mut idle: Vec<(String, String, String, bool)> = Vec::with_capacity(seen.len());
        for (tid, th, ready) in seen { let wait = self.hub.setting(&format!("provider.resume.{th}")).await.unwrap_or_default(); idle.push((tid, th, wait, ready)) }
        let free = quiet && self.hub.setting(&format!("provider.resume.{}", m.thread)).await.unwrap_or_default().is_empty();
        let mut found: Vec<String> = vec![];
        for (_, th, wait, ready) in &idle { if !wait.is_empty() { found.push(format!("wait|{th}")) } else if *ready { found.push(format!("task|{th}")) } }
        if let Some(key) = owed.as_ref().filter(|_| free) { found.push(format!("note|{key}")) }
        let counts = self.mission_watch.lock().unwrap().tick(id, &found);
        let count = |what: String| found.iter().position(|f| *f == what).map_or(0, |i| counts[i]);
        for x in &idle {
            if count(format!("wait|{}", x.1)) != 1 { continue }
            let reason = serde_json::from_str::<Value>(&x.2).ok().and_then(|v| v["reason"].as_str().map(str::to_string)).unwrap_or_default();
            self.mission_say(&m.thread, "info", brief::provider_note(&x.0, &reason)).await
        }
        if let Some(x) = idle.iter().find(|x| count(format!("task|{}", x.1)) >= IDLE_TICKS) {
            if m.pause(&brief::idle_why(&x.0)).is_ok() {
                self.commit_events(vec![save(&m, now_s())]).await;
                self.mission_watch.lock().unwrap().forget(id);
                self.mission_say(&m.thread, "warn", brief::idle_note(&x.0)).await
            }
            return
        }
        let Some(key) = owed else { return };
        let what = format!("note|{key}");
        if count(what.clone()) < IDLE_TICKS { return }
        self.mission_watch.lock().unwrap().reset(id, &what);
        if !m.noted(&m.again(&key)) {
            // not reminded yet: the reminder is queued and saved as every note is, and sent now (the lock is held, as `mission_notes` wants)
            if m.note_again(&key) { self.commit_events(vec![save(&m, now_s())]).await; self.mission_notes(&mut m, &mut HashSet::new()).await }
        } else if let Some((why, line)) = brief::silent(&m) {
            // reminded, and idle as long again: the person decides
            if m.pause(&why).is_ok() {
                self.commit_events(vec![save(&m, now_s())]).await;
                self.mission_watch.lock().unwrap().forget(id);
                self.mission_say(&m.thread, "warn", line).await
            }
        }
    }
}

/// The tick's loop, for as long as the hub's agents live: `mission_tick` every TICK_S, the first one TICK_S after the start (`mission_repair`
/// has pumped every mission by then). Each tick is a task of its own, so one that fails does not end the loop. agents/mod.rs starts it,
/// outside safe mode and never in a test's hub: a test calls `mission_tick` itself.
pub fn ticks(ag: &Arc<Agents>) {
    let weak = Arc::downgrade(ag);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(TICK_S)).await;
            let Some(ag) = weak.upgrade() else { break };
            if tokio::spawn(async move { ag.mission_tick().await }).await.is_err() { eprintln!("missions: a tick failed; the next one comes in {TICK_S} s") }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_mission_key_is_told_from_its_side_keys() {
        assert!(is_mission_key("mission.mi1-2")); for k in ["mission.of.t1", "mission.contract.mi1", "mission.done.mi1", "mission.told.mi1.M1-r1", "mission.", "missions.x", "task.budget.t1"] { assert!(!is_mission_key(k), "{k}") }
        assert_eq!((key("a"), of_key("t"), contract_key("a")), ("mission.a".to_string(), "mission.of.t".to_string(), "mission.contract.a".to_string()));
        assert_eq!(told_key("mi1-2", "M1-r1"), "mission.told.mi1-2.M1-r1"); assert!(!is_mission_key(&told_key("mi1-2", "M1-r1")), "a note's marker is never read as a mission");
        assert_eq!(report_key("mi1-2", "s1"), "mission.report.mi1-2.s1"); assert!(!is_mission_key(&report_key("mi1-2", "s1")), "nor is a task's report");
        assert!(TOOLS.contains(&"mission_report") && TOOLS.iter().all(|t| super::super::mcp::IMPLEMENTED.contains(t)), "every mission tool is one the hub serves");
        assert!(TOOLS.contains(&"mission_round") && TOOLS.contains(&"mission_close"));
    }
    #[test] fn a_plan_an_agent_gives_has_not_started() {
        let ms: Vec<Milestone> = serde_json::from_value(json!([{"id":"M1","gates":["validator"],"passed":true,"round":2,"fixing":true,"validator":"t9","failed":["x"],
            "rounds":true,"covers":["VAL-A-001"],"wave":4,"closing":true,"dismissed":[{"issue":"a#1","why":"w"}],
            "tasks":[{"id":"a","role":"r","prompt":"p","state":"done","thread":"t1","spent_nano":5,"round":3,"reported":true,"issues":["x"],"wave":2,"answers":["a#1"]}]}])).unwrap();
        let f = fresh_plan(ms); let (m, t) = (&f[0], &f[0].tasks[0]);
        assert!(!m.passed && !m.fixing && m.round == 0 && m.failed.is_empty() && m.validator.is_empty());
        assert_eq!((t.state, t.thread.as_str(), t.spent_nano, t.round), (TaskState::Pending, "", 0, 0)); assert!(!t.reported && t.issues.is_empty(), "and has reported nothing");
        // a milestone the agent plans in rounds (`rounds`) keeps that and what it answers for; it has had no round, is not closed and has dismissed nothing
        assert!(m.open && m.covers == ["VAL-A-001"] && m.wave == 0 && !m.closing && m.dismissed.is_empty() && t.wave == 0 && t.answers == ["a#1"]);
        // and a task keeps the task it watches, by the name as an id is written
        let ms: Vec<Milestone> = serde_json::from_value(json!([{"id":"M1","gates":["validator"],"tasks":[{"id":"r","role":"layout","prompt":"p"},{"id":"w","role":"analyst","prompt":"p","watches":" r "}]}])).unwrap();
        let f = fresh_plan(ms); assert_eq!((f[0].tasks[0].watches.as_str(), f[0].tasks[1].watches.as_str()), ("", "r"));
    }
    #[test] fn a_tasks_checks_are_kept_under_the_one_name_each_is_told_by() {
        let ms: Vec<Milestone> = serde_json::from_value(json!([{"id":"M1","gates":["validator"],"tasks":[{"id":"a","role":"r","prompt":"p","state":"done","checks":[" erc_sheet : /A, B/ ", "outline_closed:", "  ", " vibes "]},{"id":"b","role":"r","prompt":"p"}]}])).unwrap();
        let mut f = fresh_plan(ms);
        assert_eq!(f[0].tasks[0].checks, ["erc_sheet:/A, B/", "outline_closed", "vibes"], "written one way, a blank one dropped, and one the plan's rules refuse left for them to refuse");
        assert!(f[0].tasks[1].checks.is_empty() && f[0].tasks[0].state == TaskState::Pending);
        // a milestone that failed on a check: status names it whole, and names that hold a comma are told apart by semicolons
        f[0].tasks[0].checks.pop(); f[0].tasks.pop(); f[0].tasks[0].state = TaskState::Done;
        let mut m = Mission { id: "mi1".into(), state: State::Running, milestones: f, ..Default::default() };
        m.validated("M1", vec![check_name("erc_sheet:/A, B/", "a"), check_name("outline_closed", "a")]).unwrap();
        assert_eq!(status_json(&m)["next"], "milestone M1 needs fix tasks (mission_fix) for: erc_sheet:/A, B/ (a); outline_closed (a)");
    }
    #[test] fn the_saved_boards_outline_is_read_from_the_project() {
        let d = crate::plat::tmp::dir("mission-outline"); let root = d.to_str().unwrap().to_string();
        let read = || outline_of(&root).map(|v| gates::outline_closed(&v));
        assert_eq!(read(), Err("the project has no saved board".to_string()), "an empty folder");
        // a board as KiCad saved it: one closed outline, and nothing on Edge.Cuts that the reading does not follow
        std::fs::write(d.join("b.kicad_pcb"), std::fs::read(format!("{}/../../test/files/fixtures/plot/microwave.kicad_pcb", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap();
        let v = outline_of(&root).unwrap(); assert!(gates::is_report("outline", &v) && v["face_count"] == 1 && v["unread_edge_items"] == 0, "{v}"); assert_eq!(read(), Ok(Some(vec![])));
        // a few lines of board text: a closed rectangle, an outline with a gap, one closed by a curve, a file that was cut short
        let save = |items: &str| std::fs::write(d.join("b.kicad_pcb"), format!("(kicad_pcb (version 20260206)
{items}
)")).unwrap();
        save(r#"(gr_rect (start 100 100) (end 140 130) (layer "Edge.Cuts"))"#); assert_eq!(read(), Ok(Some(vec![])));
        let three = r#"(gr_line (start 100 100) (end 140 100) (layer "Edge.Cuts")) (gr_line (start 140 100) (end 140 130) (layer "Edge.Cuts")) (gr_line (start 140 130) (end 100 130) (layer "Edge.Cuts"))"#;
        save(&format!(r#"{three} (gr_line (start 100 130) (end 100.05 100) (layer "Edge.Cuts"))"#));
        assert_eq!(read(), Ok(Some(vec!["no closed outline: what is drawn on Edge.Cuts encloses no area".to_string(), "open run on Edge.Cuts: its ends at (100, 100) and (100.05, 100) are 0.050 mm apart".to_string()])));
        save(&format!(r#"{three} (gr_curve (pts (xy 100 130) (xy 97 120) (xy 97 110) (xy 100 100)) (layer "Edge.Cuts"))"#));
        assert_eq!(read(), Ok(None), "the curve may close it: nothing is found, and nothing passes");
        std::fs::write(d.join("b.kicad_pcb"), r#"(kicad_pcb (version 20260206) (gr_rect (start 100 100)"#).unwrap();
        assert_eq!(read(), Err("the saved board could not be read: board file is incomplete or has unbalanced parentheses".to_string()));
        // a board that is not KiCad's is not read at all
        std::fs::write(d.join("b.PcbDoc"), "x").unwrap(); std::fs::write(d.join(".backplane.json"), r#"{"pcb":"b.PcbDoc"}"#).unwrap();
        assert_eq!(read(), Err("the project's board is not a KiCad board".to_string()));
    }
    #[test] fn a_board_is_compared_only_with_the_schematic_of_its_own_name() {
        let d = crate::plat::tmp::dir("mission-parity"); let root = d.to_str().unwrap().to_string();
        assert_eq!(parity_ground(&root), Err("the project has no saved board".to_string()));
        std::fs::write(d.join("board.kicad_pcb"), "(kicad_pcb)").unwrap();
        assert_eq!(parity_ground(&root), Err("the board has no schematic of its own name beside it (board.kicad_sch): KiCad compares a board only with that one".to_string()));
        std::fs::write(d.join("other.kicad_sch"), "(kicad_sch)").unwrap();
        assert_eq!(parity_ground(&root), Err("the board has no schematic of its own name beside it (board.kicad_sch): KiCad compares a board only with that one".to_string()));
        std::fs::write(d.join("board.kicad_sch"), "(kicad_sch)").unwrap();
        assert_eq!(parity_ground(&root), Ok(json!({"schematic": "board.kicad_sch"})));
        std::fs::write(d.join(".backplane.json"), r#"{"pcb":"board.kicad_pcb","schematic":"other.kicad_sch"}"#).unwrap();
        assert_eq!(parity_ground(&root), Err("the project's schematic (other.kicad_sch) is not the one beside the board (board.kicad_sch): KiCad would compare the board with another schematic".to_string()));
    }
    #[test] fn kicads_netlist_is_read_into_pins() {
        let xml = r#"<export version="E"><nets>
            <net code="1" name="/rect_out"><node ref="C1" pin="1"/><node ref="D1" pin="1"/><node ref="R2" pin="1"/></net>
            <net code="2" name="GND"><node ref="C1" pin="2"/><node ref="R2" pin="2"/><node ref="V1" pin="2"/></net>
            <net code="3" name="Net-(D1-A)"><node ref="D1" pin="2"/><node ref="R1" pin="2"/></net>
            <net code="4" name="/signal_in"><node ref="R1" pin="1"/><node ref="V1" pin="1"/></net>
        </nets></export>"#;
        let got = crate::files::kicad::checkrun::netlist_pins(xml);
        assert_eq!(got, json!({"C1":{"1":"/rect_out","2":"GND"},"D1":{"1":"/rect_out","2":"Net-(D1-A)"},"R1":{"1":"/signal_in","2":"Net-(D1-A)"},"R2":{"1":"/rect_out","2":"GND"},"V1":{"1":"/signal_in","2":"GND"}}));
    }
    #[test] fn the_saved_schematics_parts_are_read_with_their_fields() {
        let d = crate::plat::tmp::dir("mission-bom"); let root = d.to_str().unwrap().to_string();
        assert_eq!(bom_of(&root), Err("the project has no saved schematic".to_string()));
        let rect = std::fs::read(format!("{}/../../test/files/fixtures/plot/rectifier.kicad_sch", env!("CARGO_MANIFEST_DIR"))).unwrap();
        std::fs::write(d.join("rectifier.kicad_sch"), &rect).unwrap();
        let v = bom_of(&root).unwrap();
        assert!(gates::is_report("bom", &v) && v["parts"].as_array().unwrap().len() >= 4, "{v}");
        // truncated KiCad file must error, never pass as an empty/short BOM
        std::fs::write(d.join("rectifier.kicad_sch"), &rect[..rect.len() / 2]).unwrap();
        assert_eq!(bom_of(&root), Err("rectifier.kicad_sch is not a finished KiCad file".to_string()));
        // missing child sub-sheet must error
        let d2 = crate::plat::tmp::dir("mission-bom-miss");
        std::fs::write(d2.join("complex_hierarchy.kicad_sch"), std::fs::read(format!("{}/../../test/files/fixtures/broken-toplevel/complex_hierarchy.kicad_sch", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap();
        assert_eq!(bom_of(d2.to_str().unwrap()), Err("the sheet file ampli_ht.kicad_sch could not be read".to_string()));
        // inline minimal schematic with MPN, LCSC, DNP and exclude-from-BOM
        let d3 = crate::plat::tmp::dir("mission-bom-fields");
        let sch = r#"(kicad_sch (version 20250114) (generator "eeschema")
            (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (in_bom yes) (dnp no)
                (property "Reference" "R1") (property "Value" "10k") (property "Footprint" "R_0603") (property "MPN" "RC0603") (property "LCSC" "C98220"))
            (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (in_bom yes) (dnp no)
                (property "Reference" "R2") (property "Value" "4k7") (property "Footprint" "R_0603"))
            (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (in_bom yes) (dnp yes)
                (property "Reference" "R3") (property "Value" "0R") (property "Footprint" "R_0603"))
            (symbol (lib_id "Mechanical:MountingHole") (at 0 0 0) (unit 1) (in_bom no) (dnp no)
                (property "Reference" "H1") (property "Value" "MH")))"#;
        std::fs::write(d3.join("s.kicad_sch"), sch).unwrap();
        let v3 = bom_of(d3.to_str().unwrap()).unwrap();
        assert_eq!(gates::read("bom_complete", "MPN,LCSC", &v3), Some(vec!["R2: no value in fields MPN, LCSC".to_string()]));
        assert_eq!(gates::read("bom_complete", "Value,Footprint", &v3), Some(vec![]));
    }
    #[test] fn the_fab_files_are_compared_with_a_fresh_export() {
        let top1 = "%TF.GenerationSoftware,KiCad,Pcbnew,10.99*%\n%TF.CreationDate,2026-12-05T21:00:00Z*%\n%TF.FileFunction,Copper,L1,Top*%\n%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.000000*%\nD10*\nX10000000Y20000000D03*\nM02*\n";
        let top2 = "%TF.GenerationSoftware,KiCad,Pcbnew,10.99*%\n%TF.CreationDate,2026-12-06T12:00:00Z*%\n%TF.FileFunction,Copper,L1,Top*%\n%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.000000*%\nD10*\nX10000000Y20000000D03*\nM02*\n";
        let top_diff = "%TF.GenerationSoftware,KiCad,Pcbnew,10.99*%\n%TF.FileFunction,Copper,L1,Top*%\n%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.500000*%\nD10*\nX10000000Y20000000D03*\nM02*\n";
        let drl = "M48\nMETRIC\nT1C0.800\n%\nT1\nX10.000Y-20.000\nM30\n";
        let same = crate::files::kicad::gerber::fresh::report("mfg/gerbers", &[("top.gtl".into(), top1.into()), ("b.drl".into(), drl.into())], &[("top.gtl".into(), top2.into()), ("b.drl".into(), drl.into())]).unwrap();
        assert_eq!(gates::gerbers_match(&same), Some(vec![]));
        let diff = crate::files::kicad::gerber::fresh::report("mfg/gerbers", &[("top.gtl".into(), top_diff.into()), ("b.drl".into(), drl.into())], &[("top.gtl".into(), top2.into()), ("b.drl".into(), drl.into())]).unwrap();
        assert_eq!(gates::gerbers_match(&diff), Some(vec!["Copper,L1,Top (top.gtl): not what the saved board plots now".to_string()]));
    }
    #[test] fn every_milestone_is_judged_by_the_validator_or_by_backplanes_own_checks() {
        let ms = |id: &str, g: &[&str]| Milestone { id: id.into(), gates: g.iter().map(|x| x.to_string()).collect(), ..Default::default() };
        let mut m = Mission::default(); m.milestones = vec![ms("M1", &["erc_zero", VALIDATOR]), ms("M2", &["drc_zero", "unrouted_zero"]), ms("M3", &["drc_zero", "gerber_clean"])];
        assert!(every_milestone_judged(&m).unwrap_err().contains("milestone M3 has no gate that judges it"), "the validator checks the gerbers: without it nobody does");
        m.milestones[2].gates.push(VALIDATOR.into()); assert_eq!(every_milestone_judged(&m), Ok(()), "Backplane's own checks alone judge M2");
        m.milestones.push(ms("M4", &[])); assert!(every_milestone_judged(&m).unwrap_err().contains("milestone M4"));
    }
    #[test] fn a_budget_is_a_number_or_a_string_and_none_is_no_cap() {
        assert_eq!(budget_arg(&json!({})), Ok(0)); assert_eq!(budget_arg(&json!({"budget_usd": null})), Ok(0)); assert_eq!(budget_arg(&json!({"budget_usd": 15})), Ok(15_000_000_000));
        assert_eq!(budget_arg(&json!({"budget_usd": "$2.50"})), Ok(2_500_000_000)); assert_eq!(budget_arg(&json!({"budget_usd": 12.5})), Ok(12_500_000_000)); assert!(budget_arg(&json!({"budget_usd": "lots"})).is_err());
    }
    #[test] fn status_says_what_happens_next() {
        let mut m = Mission { id: "mi1".into(), ..Default::default() };
        assert_eq!(status_json(&m)["next"], "being scoped: mission_contract, then mission_plan");
        m.state = State::Awaiting; assert_eq!(status_json(&m)["next"], "waiting for the person's approval");
        m.state = State::Paused; m.why = "task a failed".into(); let v = status_json(&m); assert_eq!(v["next"], "paused: task a failed"); assert_eq!((v["state"].as_str(), v["spentNano"].as_u64()), (Some("paused"), Some(0)));
        // between the rounds of a milestone planned in rounds the orchestrator is told what it may call; closed, the milestone is validated
        let done = Task { id: "a".into(), role: "r".into(), state: TaskState::Done, ..Default::default() };
        m.state = State::Running; m.why.clear(); m.milestones = vec![Milestone { id: "M1".into(), open: true, tasks: vec![done], ..Default::default() }, Milestone { id: "M2".into(), open: true, ..Default::default() }];
        assert_eq!(status_json(&m)["next"], "plan the next round of milestone M1 (mission_round) or close it (mission_close)");
        m.max_waves = 1; assert_eq!(status_json(&m)["next"], "close milestone M1 (mission_close): it has had all its rounds", "a round that would be refused is not offered"); m.max_waves = 0;
        m.milestones[0].closing = true; assert_eq!(status_json(&m)["next"], "validating milestone M1");
        m.at = 1; assert_eq!(status_json(&m)["next"], "plan the first round of milestone M2 (mission_round)");
    }
    #[test] fn status_says_whose_pause_it_is_and_that_a_stopped_mission_is_over() {
        let mut m = Mission { id: "mi1".into(), thread: "t0".into(), state: State::Running, ..Default::default() };
        m.milestones = vec![Milestone { id: "M1".into(), open: true, tasks: vec![Task { id: "a".into(), role: "r".into(), state: TaskState::Done, ..Default::default() }], ..Default::default() }];
        // the person's own pause: the agent is told it is not its to resume, in its words and not in the panel's ("paused by you")
        m.person("pause", "mi1", 0).unwrap(); let v = status_json(&m); assert_eq!(m.why, "paused by you");
        assert_eq!((v["state"].as_str(), v["by_person"].as_bool(), v["why"].as_str()), (Some("paused"), Some(true), Some("paused by the person")));
        assert_eq!(v["next"], "paused by the person: only they resume it (Resume in this thread's panel). End your turn");
        assert!(m.control("resume", "").is_err(), "and mission_control answers the same");
        // stopped: the state is its own word, and what is next names the one thing left to do
        m.person("stop", "mi1", 0).unwrap(); let v = status_json(&m); assert_eq!(m.why, "stopped by you");
        assert_eq!((v["state"].as_str(), v["by_person"].as_bool(), v["why"].as_str()), (Some("stopped"), Some(false), Some("stopped by the person")));
        assert_eq!(v["next"], "stopped by the person for good: nothing more of it runs. Start a new mission (mission_create) only if they ask for one");
        assert!(STOPPED.starts_with("the person stopped this mission for good") && STOPPED.contains("mission_create"));
        // a pause of the hub's own still reads as before
        let mut h = Mission { id: "mi2".into(), state: State::Running, ..Default::default() }; h.pause("task a failed").unwrap(); assert_eq!(status_json(&h)["next"], "paused: task a failed");
    }
    #[test] fn what_a_mission_spent_and_has_left_is_kept_beside_it() {
        assert_eq!((spend_key("mi1-2"), left_key("mi1-2")), ("mission.spend.mi1-2".to_string(), "mission.left.mi1-2".to_string()));
        assert!(!is_mission_key(&spend_key("mi1-2")) && !is_mission_key(&left_key("mi1-2")), "neither is read as a mission");
    }
    #[test] fn a_plan_an_agent_gives_names_no_thread_that_ran() {
        let ms: Vec<Milestone> = serde_json::from_value(json!([{"id":"M1","gates":["validator"],"validators":["t7","t8"],"tasks":[{"id":"a","role":"r","prompt":"p","thread":"t1","past":["t2","t3"]}]}])).unwrap();
        assert!(ms[0].validators.len() == 2 && ms[0].tasks[0].past.len() == 2, "as the JSON said");
        let m = Mission { thread: "t0".into(), milestones: fresh_plan(ms), ..Default::default() };
        assert!(m.milestones[0].validators.is_empty() && m.milestones[0].tasks[0].past.is_empty() && m.threads().is_empty(), "a thread a plan names would be counted in the mission's spend");
    }
    #[test] fn status_lists_what_was_spent_and_what_is_left() {
        let mut m = Mission { id: "mi1".into(), thread: "t0".into(), state: State::Running, based: true, base_nano: 100, ..Default::default() };
        m.milestones = vec![Milestone { id: "M1".into(), validators: vec!["v1".into()], tasks: vec![Task { id: "a".into(), role: "r".into(), state: TaskState::Done, thread: "t1".into(), spent_nano: 300, ..Default::default() }], ..Default::default() }];
        let used = |nano: u64, tokens: u64, turns: u64, provider: &str| Usage { nano, tokens, turns, provider: provider.into(), ..Default::default() };
        let t = m.tally(&|th: &str| match th { "t0" => used(150, 9, 2, "claude"), "t1" => used(400, 40, 1, "codex"), "v1" => used(0, 7, 1, "codex"), _ => Usage::default() });
        let left = vec![json!({"provider":"codex","label":"Default account","remainingPercent":null,"held":false,"heldUntil":0,"windows":[]})];
        let v = status_spend(&m, &t, left.clone());
        assert_eq!((v["spentNano"].as_u64(), v["spent"]["totalNano"].as_u64(), v["budgetLeftNano"].is_null()), (Some(450), Some(450), true), "every thread, the orchestrator's since its baseline; no budget, nothing left of one");
        assert_eq!(v["spent"]["byRole"], json!({"orchestrator":{"nano":50,"tokens":9,"turns":2,"threads":1,"unpriced":false},"r":{"nano":400,"tokens":40,"turns":1,"threads":1,"unpriced":false},"validator":{"nano":0,"tokens":7,"turns":1,"threads":1,"unpriced":true}}));
        assert_eq!(v["spent"]["byProvider"], json!({"claude":{"nano":50,"tokens":9,"turns":2,"threads":1,"unpriced":false},"codex":{"nano":400,"tokens":47,"turns":2,"threads":2,"unpriced":true}}));
        assert_eq!(v["spent"]["byHarness"], json!({"claude":{"nano":50,"tokens":9,"turns":2,"threads":1,"unpriced":false},"codex":{"nano":400,"tokens":47,"turns":2,"threads":2,"unpriced":true}}));
        assert_eq!((&v["spent"]["orchestrator"], &v["spent"]["validators"]), (&v["spent"]["byRole"]["orchestrator"], &v["spent"]["byRole"]["validator"]));
        assert!(v["left"] == json!(left) && v["left"][0]["remainingPercent"].is_null(), "a provider that reports nothing is null, never a figure");
        // what status always said is still there
        assert_eq!((v["state"].as_str(), v["milestone"].as_str(), v["next"].is_string(), v["id"].as_str()), (Some("running"), Some("M1"), true, Some("mi1")));
        // with a budget: what it has left; and the mission never says less than it already knows it spent
        m.budget_nano = 1_000; assert_eq!(status_spend(&m, &t, vec![])["budgetLeftNano"], 550); assert_eq!(status_spend(&m, &t, vec![])["left"], json!([]));
        m.seen_nano = 2_000; let v = status_spend(&m, &t, vec![]); assert_eq!((v["spentNano"].as_u64(), v["budgetLeftNano"].as_u64()), (Some(2_000), Some(0)));
        assert_eq!(status_json(&m)["spentNano"], 2_000);
    }
    /// what a hub knows of its providers' models, for a role's check: two Codex models and the efforts each takes, two of Claude's aliases,
    /// and a provider whose models it does not know
    fn models() -> Value {
        json!({"claude": ["opus", "haiku"], "codex": ["gpt-6.2-sol", "gpt-6-luna"], "grok": [],
            "about": {"claude": {"efforts": {"default": ["low", "medium", "high"], "haiku": []}}, "codex": {"efforts": {"gpt-6.2-sol": ["low", "medium", "high"], "gpt-6-luna": ["low", "medium"]}}}})
    }
    fn runs(provider: &str, model: &str, effort: &str) -> Role { Role { provider: provider.into(), model: model.into(), effort: effort.into(), ..Default::default() } }
    #[test] fn a_role_is_resolved_and_stored() {
        let (info, on) = (models(), runs("codex", "gpt-6-luna", "medium"));
        // a loose name with its effort word is the one exact id and that effort; a speed is kept as the hub writes it, the rest as given
        let r = role_check(&info, "layout", &Role { speed: "Fast".into(), read_only: true, account: "work".into(), ..runs("codex", "sol 6.2 high", "") }, &on);
        assert_eq!(r, Ok(Role { provider: "codex".into(), model: "gpt-6.2-sol".into(), effort: "high".into(), speed: "fast".into(), account: "work".into(), read_only: true }));
        // no model on the orchestrator's provider: its model, and the effort is read against that; on another provider: its default, by that word
        assert_eq!(role_check(&info, "schematic", &runs("codex", "", "Low"), &on), Ok(runs("codex", "gpt-6-luna", "low")));
        assert_eq!(role_check(&info, "review", &runs("claude", "", "high"), &on), Ok(runs("claude", "default", "high")));
        assert_eq!(role_check(&info, "validator", &Role { read_only: true, ..runs("claude", "", "") }, &on), Ok(Role { read_only: true, ..runs("claude", "default", "") }));
        // what was kept reads back as itself, whatever the orchestrator's thread runs by then: a thread's start reads the same values
        for r in [runs("codex", "gpt-6.2-sol", "high"), runs("claude", "default", "high"), runs("codex", "gpt-6-luna", "low")] { assert_eq!(role_check(&info, "x", &r, &runs("claude", "opus", "")), Ok(r.clone())) }
        // the orchestrator's own role: kept when it is what the thread runs, with the thread's effort
        assert_eq!(role_check(&info, ORCHESTRATOR, &runs("codex", "luna 6", ""), &on), Ok(runs("codex", "gpt-6-luna", "medium")));
        // a hub that knows no model of a provider keeps a name shaped as one of its ids, as a thread's start does
        assert_eq!(role_check(&Value::Null, "layout", &runs("codex", "gpt-9-new", ""), &on), Ok(runs("codex", "gpt-9-new", "")));
    }
    #[test] fn a_bad_model_is_refused_by_role_name() {
        let (info, on) = (models(), runs("codex", "gpt-6-luna", "medium"));
        let bad = |name: &str, r: Role| role_check(&info, name, &r, &on).unwrap_err();
        // no such model: the hub's own words, with the closest exact ids, under the role's name
        let e = bad("layout", runs("codex", "sol 9", "")); assert!(e.starts_with("role layout: model \"sol 9\" is not one codex lists here") && e.contains("gpt-6.2-sol") && e.contains("model_list"), "{e}");
        // an effort the model it will run does not take (the orchestrator's model, for a role that names none), and one no model takes
        assert!(bad("schematic", runs("codex", "", "high")).starts_with("role schematic: gpt-6-luna takes the efforts low, medium"));
        assert!(bad("review", runs("claude", "haiku", "high")).starts_with("role review: haiku takes no effort level"));
        // a model of another provider, and one its provider would be started without
        let e = bad("review", runs("claude", "luna 6", "")); assert!(e.starts_with("role review: model \"luna 6\" is not a claude model; gpt-6-luna is codex's"), "{e}");
        assert_eq!(bad("scout", runs("grok", "gpt-6.2-sol", "")), "role scout: model \"gpt-6.2-sol\" is not one grok runs. Call model_list for the exact ids.");
        // a provider and a speed nobody has
        assert_eq!(bad("worker", runs("nope", "", "")), "role worker: \"nope\" is not an agent this hub runs (model_list names them)");
        assert!(bad("worker", Role { speed: "warp".into(), ..runs("codex", "", "") }).starts_with("role worker: unknown speed \"warp\""));
        // the orchestrator's own role, when this thread runs something else
        assert_eq!(bad(ORCHESTRATOR, runs("codex", "sol 6.2", "")), "role orchestrator: this thread runs codex/gpt-6-luna; the mission wants codex/gpt-6.2-sol. Start the mission from a thread on that model or change the role.");
        assert!(bad(ORCHESTRATOR, runs("claude", "opus", "")).contains("this thread runs codex/gpt-6-luna; the mission wants claude/opus."));
    }
}
