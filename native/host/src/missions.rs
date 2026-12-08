//! Missions: long work run as a plan the hub schedules, not as one long conversation. A mission has a contract (numbered assertions,
//! written and locked before any work), roles (which agent, model, effort and speed does what, and which roles are read-only), and
//! milestones of small tasks. Each task runs in a fresh thread; when a milestone's tasks are done its gates run and a read-only validator
//! judges the contract's assertions; what fails comes back as fix tasks, a bounded number of rounds, before the next milestone starts.
//! A milestone may be planned in rounds instead of all at once: when a round's tasks are done the orchestrator is given what each reported
//! and plans the next round from it, or closes the milestone, which is then checked and validated like any other.
//!
//! This file is the pure core: the mission as data, the checks a plan must pass, the transitions, and `next`, which says what the hub
//! does now. It starts no thread and reads no file; the hub's tools drive it (and keep it in the log) and are not in this file.
#![allow(dead_code)] // a few readers are for the client's view of a mission, which is not in this change
// the children are named by path: a program that takes this file in by `#[path]` (bin/screen-audit.rs) would look for them beside itself
#[path = "missions/brief.rs"] pub mod brief;
#[path = "missions/gates.rs"] pub mod gates;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The gates a milestone may name. `erc_zero`, `drc_zero` and `unrouted_zero` are Backplane's own checks (gates.rs: no agent runs);
/// `gerber_clean` is checked by the validator, and `validator` is the read-only agent's verdict.
pub const GATES: [&str; 5] = ["erc_zero", "drc_zero", "unrouted_zero", "gerber_clean", VALIDATOR];
/// The checks a task may name for its own work (`Task::checks`): Backplane runs them itself on the saved files, with no agent, when
/// the task's round ends and again when its milestone is validated (gates.rs has each one's argument and its reader).
/// `erc_sheet:<sheet>`: KiCad's ERC has no error on that one sheet. `outline_closed`: the board has one closed outline on Edge.Cuts.
/// `params_match:<script.py>`: the script assigns the numbers the tasks it needs reported. `parity_zero`: the board matches its schematic.
/// `net:<NET>=<REF.PIN>,...`: those pins are on that net in KiCad's netlist. `bom_complete:<field>[,...]`: every fitted part has each field.
/// `gerbers_match:<folder>`: the fab files in that folder match a fresh export of the saved board.
pub const CHECKS: [&str; 7] = ["erc_sheet", "outline_closed", "params_match", "parity_zero", "net", "bom_complete", "gerbers_match"];
/// The optional design stages a milestone may name (`Milestone::stage`), giving stage-specific guidance to worker briefs and round notes.
pub const STAGES: [&str; 4] = ["schematic", "layout", "enclosure", "manufacturing"];
/// The role that judges a milestone, and the gate that asks for it. It must be read-only.
pub const VALIDATOR: &str = "validator";
/// Fix rounds a milestone gets before the mission pauses for the person, when the mission names none.
pub const MAX_ROUNDS: u32 = 3;
/// Rounds a milestone that is planned in rounds gets before it must be closed, when the mission names none.
pub const MAX_WAVES: u32 = 12;
/// Times a note is sent before the mission pauses and says it could not reach the thread.
pub const NOTE_TRIES: u32 = 5;
/// Seconds between two tries of one note, at least: the next try goes with the first pump after them, and the hub's tick is one (TICK_S).
pub const NOTE_GAP_S: u64 = 120;
/// The most of a note's text that is kept (characters): it waits inside the mission's own record.
pub const NOTE_MAX: usize = 12000;
/// The keys of delivered notes a mission remembers (the newest).
pub const TOLD_KEEP: usize = 200;
/// Seconds between two ticks of the hub's watch over its missions (agents/mission.rs `mission_tick`): each tick pumps every mission, so
/// a note whose NOTE_GAP_S has passed is sent again while the hub stays up.
pub const TICK_S: u64 = 60;
/// Ticks in a row a thread must be found idle before the tick acts on it: a task's end, or the orchestrator's answer, may be on its way.
pub const IDLE_TICKS: u32 = 3;
/// The most a task's report holds, as JSON (characters): it is handed whole to the tasks after it and to the validator.
pub const REPORT_MAX: usize = 6000;
/// The most of a report's parts: its summary (characters), its checks, its named values, and what it leaves open (lines, and characters a line).
pub const REPORT_SUMMARY: usize = 2000;
pub const REPORT_CHECKS: usize = 12;
pub const REPORT_VALUES: usize = 24;
pub const REPORT_ISSUES: usize = 6;
pub const REPORT_ISSUE: usize = 240;
/// What a worker may say a check of its own showed.
pub const RESULTS: [&str; 3] = ["pass", "fail", "not_run"];

/// Who does a kind of task: the thread it runs in is started with exactly this (delegate_task's provider, model, effort, speed, account, read_only).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Role {
    pub provider: String,
    #[serde(default)] pub model: String,
    #[serde(default)] pub effort: String,
    #[serde(default)] pub speed: String,
    #[serde(default)] pub account: String,
    #[serde(default)] pub read_only: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState { #[default] Pending, Running, Done, Failed }

/// One small piece of work for one fresh thread.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub role: String,
    #[serde(default)] pub title: String,
    #[serde(default)] pub prompt: String,
    /// the files it writes: two tasks that write the same document never run together (`doc_key`), and its thread is refused a KiCad
    /// write outside them (`may_write`)
    #[serde(default)] pub files: Vec<String>,
    /// the contract's assertions it is to make true
    #[serde(default)] pub asserts: Vec<String>,
    /// tasks that must be done first (of this milestone or an earlier one)
    #[serde(default)] pub needs: Vec<String>,
    #[serde(default)] pub state: TaskState,
    /// the thread that runs or ran it
    #[serde(default)] pub thread: String,
    /// the fix round that added it (0: the plan's own)
    #[serde(default)] pub round: u32,
    #[serde(default)] pub spent_nano: u64,
    /// it sent a report up (`mission_report`): what it hands off is that, not its thread's last words
    #[serde(default)] pub reported: bool,
    /// what its report left open, in the report's order (`<id>#1` is the first)
    #[serde(default)] pub issues: Vec<String>,
    /// the round of its milestone that planned it, from 0 (`round` above is the fix round; a fix task has the round its milestone closed at)
    #[serde(default)] pub wave: u32,
    /// the open issues of earlier rounds it answers, by name (`s1#2`): done, it has answered them
    #[serde(default)] pub answers: Vec<String>,
    /// the threads of its earlier runs, which failed and were run again (`retry`): what they spent is still the mission's
    #[serde(default)] pub past: Vec<String>,
    /// the task of its milestone and round it watches ("": none). Such a task is a watcher: read-only, started beside that task, held
    /// while it works (`Mission::held`) and woken with what it said when it ends (`Mission::wakes`)
    #[serde(default)] pub watches: String,
    /// how often it was run again (`retry`), counted whether or not the run that failed had a thread: a watcher's wake is of one run
    /// of it and one of the task it watches (`Mission::wake_key`)
    #[serde(default)] pub runs: u32,
    /// the checks that prove its work, each `name` or `name:argument` (`CHECKS`, `check_of`): Backplane runs them itself on the saved
    /// files when its round ends, for the round's note, and again when its milestone is validated, where one that fails sends the
    /// milestone back for fixes (as `check_name` names it) before any validator runs. One that cannot be read passes nothing
    #[serde(default)] pub checks: Vec<String>,
}

/// One check a worker says it ran, in its report. Its own word: it passes and fails nothing (Backplane's checks and the validator do).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ran {
    #[serde(default)] pub name: String,
    /// how it was run (the tool, the command)
    #[serde(default)] pub how: String,
    /// one of RESULTS
    #[serde(default)] pub result: String,
    /// what it showed
    #[serde(default)] pub evidence: String,
}
/// What a task sends up before it ends (`mission_report`): the tasks after it and the validator are given this, not its thread's last
/// words. All of it is the worker's word. It is kept beside the mission (the hub's `mission.report.<mission>.<task>`), not in it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    #[serde(default)] pub summary: String,
    #[serde(default)] pub checks: Vec<Ran>,
    /// what a later task needs by name (a measured dimension, a chosen part number)
    #[serde(default)] pub values: BTreeMap<String, String>,
    /// what is still open, a line each
    #[serde(default)] pub issues: Vec<String>,
    /// the files it changed
    #[serde(default)] pub files: Vec<String>,
}
/// A word an agent gave, as text: a string trimmed, a number or anything else as JSON writes it, nothing for none.
fn word(v: Option<&Value>) -> String { match v { None | Some(Value::Null) => String::new(), Some(Value::String(t)) => t.trim().to_string(), Some(x) => x.to_string() } }
impl Report {
    /// A report as an agent gives it (the tool's arguments): texts trimmed, empty lines dropped, a value that is a number made its text, a
    /// result's case and spaces forgiven ("Not run"), one check given without its list taken as a list of one. What is missing stays empty:
    /// `check` says what a report must have.
    pub fn from_args(a: &Value) -> Report {
        let lines = |k: &str| -> Vec<String> { match a.get(k) { Some(Value::Array(v)) => v.iter().map(|x| word(Some(x))).filter(|t| !t.is_empty()).collect(), Some(Value::String(t)) if !t.trim().is_empty() => vec![t.trim().to_string()], _ => vec![] } };
        let ran = |c: &Value| Ran { name: if c.is_object() { word(c.get("name")) } else { word(Some(c)) }, how: word(c.get("how")),
            result: word(c.get("result")).to_lowercase().replace([' ', '-'], "_"), evidence: word(c.get("evidence")) };
        let checks = match a.get("checks") { Some(Value::Array(v)) => v.iter().map(ran).collect(), Some(c @ Value::Object(_)) => vec![ran(c)], _ => vec![] };
        let values = a.get("values").and_then(Value::as_object).map(|o| o.iter().map(|(k, v)| (k.trim().to_string(), word(Some(v)))).filter(|(k, v)| !k.is_empty() && !v.is_empty()).collect()).unwrap_or_default();
        Report { summary: word(a.get("summary")), checks, values, issues: lines("issues"), files: lines("files") }
    }
    /// What a report must satisfy before it is taken: the first thing wrong, said so that the agent can mend it and send it again. `writer`:
    /// its task's role may change files, so there is something it must have checked.
    pub fn check(&self, writer: bool) -> Result<(), String> {
        if self.summary.trim().is_empty() { return Err("a report needs `summary`: what you did, in a few sentences".into()) }
        if writer && self.checks.is_empty() { return Err("a report needs at least one check you ran: {name, how, result, evidence}".into()) }
        for c in &self.checks {
            if c.name.trim().is_empty() { return Err("a check has no name: each is {name, how, result, evidence}".into()) }
            if !RESULTS.contains(&c.result.as_str()) { return Err(format!("check {}: result must be pass, fail or not_run", c.name.chars().take(80).collect::<String>())) }
        }
        let n = self.summary.chars().count();
        if n > REPORT_SUMMARY { return Err(format!("the summary is too long ({n} characters, at most {REPORT_SUMMARY}): say what you did in a few sentences; what a check showed goes in its evidence")) }
        if self.checks.len() > REPORT_CHECKS { return Err(format!("a report holds at most {REPORT_CHECKS} checks ({} given): keep those the next task and the validator need", self.checks.len())) }
        if self.values.len() > REPORT_VALUES { return Err(format!("a report holds at most {REPORT_VALUES} values ({} given): keep those a later task needs by name", self.values.len())) }
        if self.issues.len() > REPORT_ISSUES { return Err(format!("a report holds at most {REPORT_ISSUES} open issues ({} given): put those that belong together in one", self.issues.len())) }
        if let Some((i, n)) = self.issues.iter().map(|x| x.chars().count()).enumerate().find(|(_, n)| *n > REPORT_ISSUE) { return Err(format!("issue {} is too long ({n} characters, at most {REPORT_ISSUE}): say it in one line", i + 1)) }
        let n = serde_json::to_string(self).map(|t| t.chars().count()).unwrap_or(0);
        if n > REPORT_MAX { return Err(format!("the report is too long ({n} characters, at most {REPORT_MAX}): shorten the evidence")) }
        Ok(())
    }
}
/// The name an open issue of a task's report goes by: its place in the report, from 1 (`s1#2`).
pub fn issue_id(task: &str, n: usize) -> String { format!("{task}#{n}") }
/// What a task said when it ended, as the hub read it: the task's id, its report when it sent one up, and its thread's last words.
pub type Said = (String, Option<Report>, String);

/// A reported issue the orchestrator set aside when it closed a milestone, and why. It passes nothing: the validator reads and judges it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dismissal {
    /// the issue's name (`s1#2`)
    #[serde(default)] pub issue: String,
    #[serde(default)] pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Milestone {
    pub id: String,
    #[serde(default)] pub title: String,
    /// optional design stage (`STAGES`: schematic, layout, enclosure, manufacturing) for stage-specific playbooks in briefs and notes
    #[serde(default)] pub stage: String,
    #[serde(default)] pub gates: Vec<String>,
    #[serde(default)] pub tasks: Vec<Task>,
    /// validations that failed so far
    #[serde(default)] pub round: u32,
    /// what the last validation failed (gate names and assertion ids); empty once it passed
    #[serde(default)] pub failed: Vec<String>,
    /// the last validation failed and its fix tasks are not planned yet
    #[serde(default)] pub fixing: bool,
    #[serde(default)] pub passed: bool,
    /// the thread judging it now ("" none): no second validation starts while one is out
    #[serde(default)] pub validator: String,
    /// planned in rounds (an agent's plan says `rounds: true`): the orchestrator plans its tasks a round at a time, each from what the round
    /// before reported, and closes it when its work is done. It may begin with no task at all
    #[serde(default, alias = "rounds")] pub open: bool,
    /// the contract's assertions it answers for as a whole: the tasks of its later rounds are not planned yet when the person approves
    #[serde(default)] pub covers: Vec<String>,
    /// the round at work, from 0 (`round` above counts failed validations)
    #[serde(default)] pub wave: u32,
    /// the orchestrator closed it: no more rounds; it is checked and validated, and stays closed through its fix rounds
    #[serde(default)] pub closing: bool,
    /// the reported issues the orchestrator set aside when it closed it, each with its reason
    #[serde(default)] pub dismissed: Vec<Dismissal>,
    /// every thread that was started to judge it, the one judging it now included: `validator` is cleared at a verdict, and what its
    /// thread spent is still the mission's
    #[serde(default)] pub validators: Vec<String>,
}
impl Milestone {
    /// Every issue its tasks' reports left open: the name it goes by (`s1#2`), the task that raised it, and its line.
    pub fn raised(&self) -> Vec<(String, &Task, &str)> {
        self.tasks.iter().flat_map(|t| t.issues.iter().enumerate().map(move |(n, x)| (issue_id(&t.id, n + 1), t, x.as_str()))).collect()
    }
    /// The raised issues nobody has answered for, of every round: not dismissed, and not named in `answers` by a task of a later round
    /// that is done. Name and line.
    pub fn unanswered(&self) -> Vec<(String, String)> {
        self.raised().into_iter().filter(|(id, by, _)| !self.dismissed.iter().any(|d| &d.issue == id) && !self.tasks.iter().any(|t| t.state == TaskState::Done && t.wave > by.wave && t.answers.contains(id)))
            .map(|(id, _, x)| (id, x.to_string())).collect()
    }
    /// The rounds it has had (none: nothing was planned for it yet).
    pub fn rounds_had(&self) -> u32 { if self.tasks.is_empty() { 0 } else { self.wave + 1 } }
    /// Every check its tasks name, of every round and fix round, each by the name it fails the milestone under (`check_name`).
    pub fn check_names(&self) -> Vec<String> { self.tasks.iter().flat_map(|t| t.checks.iter().map(move |c| check_name(c, &t.id))).collect() }
}

/// How a mission stands. `Stopped`: the person ended it for good (`Mission::stop`): nothing of it runs or is planned again, and its
/// thread may start a new mission. It and `Done` are the two ways a mission is over (`Mission::over`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State { #[default] Scoping, Awaiting, Running, Paused, Done, Stopped }

/// A message the hub owes one of the mission's threads. It waits in the mission's outbox until the log holds its marker, which is written
/// with the message itself: a busy thread, an error or a restart delays a note and never loses it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// what it is about, once per mission (`M1-r1`: milestone M1's first fix round)
    #[serde(default)] pub key: String,
    /// the thread it goes to ("": the orchestrator's)
    #[serde(default)] pub to: String,
    /// the thread it comes from (a validator's, the task's whose work Backplane's own check faulted, the last task's of a round; a
    /// reminder's is its note's where the mission still knows it, else the orchestrator's own)
    #[serde(default)] pub from: String,
    #[serde(default)] pub text: String,
    /// times it was sent since the mission last went on: it has NOTE_TRIES, then the mission pauses for the person
    #[serde(default)] pub tries: u32,
    /// times it was ever sent: each send is a message of its own
    #[serde(default)] pub sent: u32,
    /// when it was last sent (seconds)
    #[serde(default)] pub at: u64,
}
impl Note {
    /// The id of the message the send it is at goes as. The first send's is the id a mission's note always had; a later one says which it
    /// is, because a thread takes a message id once.
    pub fn msg(&self) -> String { if self.sent <= 1 { format!("t:{}:mi-{}", self.from, self.key) } else { format!("t:{}:mi-{}-{}", self.from, self.key, self.sent) } }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mission {
    pub id: String,
    #[serde(default)] pub project: String,
    #[serde(default)] pub brief: String,
    /// the thread that plans it (its orchestrator): tasks are its children, and what needs a decision is said there
    #[serde(default)] pub thread: String,
    #[serde(default)] pub state: State,
    /// why it is paused, as the person reads it
    #[serde(default)] pub why: String,
    /// the person paused it themselves, from the panel: only they resume it (`orchestrator_may`). A pause of the hub's own or of the
    /// orchestrator's is not one. Cleared when it goes on
    #[serde(default)] pub by_person: bool,
    #[serde(default)] pub roles: BTreeMap<String, Role>,
    /// the locked contract's assertion ids, in its order (empty: not locked yet)
    #[serde(default)] pub contract: Vec<String>,
    #[serde(default)] pub milestones: Vec<Milestone>,
    /// the milestone at work (index)
    #[serde(default)] pub at: usize,
    /// what the mission may spend, all its threads together: its tasks, its validators and its orchestrator since the mission was
    /// created (0: no cap of its own; the thread and plan guardrails still apply)
    #[serde(default)] pub budget_nano: u64,
    /// 0: MAX_ROUNDS
    #[serde(default)] pub max_rounds: u32,
    /// the rounds a milestone planned in rounds may have (0: MAX_WAVES)
    #[serde(default)] pub max_waves: u32,
    /// tasks at work at once (0: 1)
    #[serde(default)] pub parallel: usize,
    /// whether the plan asked to let tasks writing different schematic sheets run concurrently while KiCad is open in co-editing mode
    #[serde(default)] pub sheets_together: bool,
    /// whether the hub last observed a live co-editing KiCad on this project (`observed`)
    #[serde(default)] pub coedit: bool,
    /// what the hub still owes the mission's threads (a fix note to the orchestrator), each until its marker is in the log
    #[serde(default)] pub outbox: Vec<Note>,
    /// the keys of the notes that were delivered (the newest TOLD_KEEP), and `lost-<key>` for one the person was told could not be
    #[serde(default)] pub told: Vec<String>,
    /// times it went on after a pause: the orchestrator is reminded of a note it did not answer once per note and per such time (`again`)
    #[serde(default)] pub resumed: u32,
    /// the orchestrator's thread was read when the mission was created (`base_*`): only what it used since then is the mission's. A
    /// mission kept before there was such a reading has none, and its orchestrator is not counted: nobody knows where it began
    #[serde(default)] pub based: bool,
    /// what the orchestrator's thread had used when the mission was created: dollars (nano), tokens and finished turns
    #[serde(default)] pub base_nano: u64,
    #[serde(default)] pub base_tokens: u64,
    #[serde(default)] pub base_turns: u64,
    /// what all its threads had spent when the hub last read them (`saw`; it only grows): the budget is held against this, so work
    /// that has not ended, validators and the orchestrator count too (`spent_all`)
    #[serde(default)] pub seen_nano: u64,
    /// when the mission was created and last updated (unix seconds; 0 for missions saved before these fields existed)
    #[serde(default)] pub created_at: u64,
    #[serde(default)] pub updated_at: u64,
    /// nano-dollars spent on each UTC day ("YYYY-MM-DD"), updated incrementally as spend grows so multi-day missions split across days accurately
    #[serde(default)] pub by_day: BTreeMap<String, u64>,
}

/// The name the orchestrator's own thread is counted under in a mission's spend.
pub const ORCHESTRATOR: &str = "orchestrator";
/// Global opt-in setting (`Settings > Agents`): `"on"` exposes Mission Mode tools on all normal threads;
/// default (`"off"` / unset) keeps normal threads pure single-agent unless the person types `/mission` in that thread.
pub const MODE_SETTING: &str = "missions.enabled";
/// Per-thread opt-in setting set by `/mission` (`"1"` or a brief text when enabled; `""` when off).
pub fn mode_key(thread: &str) -> String { format!("mission.mode.{thread}") }
/// Which mission tools a thread may see in `tools/list` (and whether it may start a new mission).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolRole { Off, Orchestrator, Worker, Validator }
/// Whether mission tool `name` is exposed to a thread with `role`.
pub fn tool_allowed(role: ToolRole, name: &str) -> bool {
    match role {
        ToolRole::Off => false,
        ToolRole::Orchestrator => matches!(name, "mission_create" | "mission_contract" | "mission_plan" | "mission_status" | "mission_round" | "mission_close" | "mission_fix" | "mission_control"),
        ToolRole::Worker => matches!(name, "mission_report" | "mission_status"),
        ToolRole::Validator => matches!(name, "mission_verdict" | "mission_status"),
    }
}
/// The setting that pins a thread of a mission ("1") to the provider and model it was started on: the hub's limit driver
/// (settings/driver.rs) never moves a pinned thread to another provider or model. It waits for its provider's reset, or its turn fails.
/// Another account of the same provider is still the same provider and model. Every thread a mission starts is pinned in the commit
/// that creates it; its orchestrator's thread only when the mission names a role `orchestrator`, and until the mission is over.
pub fn pin_key(thread: &str) -> String { format!("mission.pin.{thread}") }
/// The model of a role that names none, as it is kept: the provider's own default, by the word every tool that takes a model reads so.
pub const DEFAULT_MODEL: &str = "default";
/// A role as a new mission keeps it (`name`, as the agent gave it in `r`): checked now, and exact, so that every thread of the role is
/// started with what the person approved and a role that cannot run is refused here, by its name, not at a task's start. `on`: the
/// provider, model and effort of the thread that creates the mission. `resolve`: the hub's own reading of a model and an effort for a
/// provider, the one a thread's start uses (settings/model_find.rs: the exact id and effort, or why not).
/// A role that names no model runs on its orchestrator's model when it is on the same provider (what a delegated thread does), else on
/// the provider's default; a default is kept as the word `default`, so the role does not follow a model its orchestrator's thread is
/// given later. The model and effort are then read as a thread's start reads them, and kept as read.
/// The role `orchestrator` starts no thread: it says what the mission's own thread must be running, and is refused when that thread
/// runs something else. It names a provider, a model and an effort only; without a model or an effort it takes the thread's, and
/// the thread's model as it stands even where the hub cannot read it. A task's role is refused there: its thread could not start.
pub fn exact_role(name: &str, r: &Role, on: &Role, resolve: &dyn Fn(&str, &str, &str) -> Result<(String, String), String>) -> Result<Role, String> {
    let or_default = |m: &str| if m.trim().is_empty() { DEFAULT_MODEL.to_string() } else { m.trim().to_string() };
    let same = |a: &str, b: &str| or_default(a).eq_ignore_ascii_case(&or_default(b));
    let given = r.model.trim();
    let model = if !given.is_empty() { given.to_string() } else if r.provider == on.provider { on.model.trim().to_string() } else { String::new() };
    let (model, effort) = if model.is_empty() && r.effort.trim().is_empty() { (model, String::new()) } else {
        // `theirs`: the model is its orchestrator's thread's, not one the role named
        let theirs = given.is_empty() && !model.is_empty();
        match resolve(&r.provider, &model, r.effort.trim()) {
            Ok(x) => x,
            // the orchestrator's role starts no thread: what its thread already runs is what it runs, however the hub reads that model
            Err(_) if theirs && name == ORCHESTRATOR => (model, r.effort.trim().to_ascii_lowercase()),
            // a task's thread is started on the model by name, and its start reads it as it was read here: refused now, saying whose model it is
            Err(e) if theirs => return Err(format!("role {name}: {e} (the role names no model, so it takes this thread's, {model})")),
            Err(e) => return Err(format!("role {name}: {e}")),
        }
    };
    let mut x = Role { model: or_default(&model), effort, ..r.clone() };
    if name != ORCHESTRATOR { return Ok(x) }
    if !r.account.trim().is_empty() || !r.speed.trim().is_empty() || r.read_only { return Err(format!("role {ORCHESTRATOR}: it is this thread, which is already running: give it a provider, a model and an effort only (no account, speed or read_only)")) }
    // the thread's own model, read the same way: two spellings of one model are one model
    let runs = if on.model.trim().is_empty() { String::new() } else { resolve(&on.provider, on.model.trim(), "").map(|f| f.0).unwrap_or_else(|_| on.model.trim().to_string()) };
    if r.provider != on.provider || !same(&x.model, &runs) {
        return Err(format!("role {ORCHESTRATOR}: this thread runs {}/{}; the mission wants {}/{}. Start the mission from a thread on that model or change the role.", on.provider, or_default(&runs), r.provider, x.model))
    }
    let has = on.effort.trim();
    if !r.effort.trim().is_empty() && !x.effort.eq_ignore_ascii_case(has) {
        return Err(format!("role {ORCHESTRATOR}: this thread runs {}/{} at {}; the mission wants effort {}. Set this thread's effort to that or change the role.", on.provider, or_default(&runs), if has.is_empty() { "its default effort".to_string() } else { format!("effort {has}") }, x.effort))
    }
    x.effort = has.to_string();
    Ok(x)
}
/// One cent, in nano-dollars: the mission's record of what was spent is written again when the reading has grown by this much (`saw`).
pub const CENT: u64 = 10_000_000;
/// One dollar, in nano-dollars.
pub const DOLLAR: u64 = 1_000_000_000;
/// Why a mission pauses when all its threads have spent its budget, as it is kept in `why`: the panel offers Raise budget for exactly
/// this pause, and a raised budget sets a mission that paused for it going again.
pub const BUDGET_WHY: &str = "the mission's budget is spent";
/// Why a mission pauses over a failed task, as it is kept in `why`: the person's Retry of that task sets the mission going again.
pub fn failed_why(task: &str) -> String { format!("task {task} failed") }
/// What a raise that names no budget is answered (`Mission::set_budget`; the hub says the same of a figure it cannot read).
pub const BUDGET_ASK: &str = "name the new budget in dollars, for example 75";
/// What every tool that would change a stopped mission answers, its validator's verdict included: said once and plainly, with the
/// one thing that may still be done.
pub const STOPPED: &str = "the person stopped this mission for good: nothing more of it runs, and it takes no plan, round, fix or verdict. Start a new mission (mission_create) only if they ask for one";
/// What one thread has used so far, as the hub counts it: dollars (nano), tokens and finished turns, the provider it runs on, and the
/// CLI harness that ran it (`harness`, falling back to `harness_of(provider)` when empty). A thread's figures are its own running totals
/// and only grow, so a thread that is read once is counted once. `busy`: a turn of the thread is at work now, and what that turn uses is
/// counted when it ends.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage { pub nano: u64, pub tokens: u64, pub turns: u64, pub provider: String, pub harness: String, pub busy: bool }
/// Canonical CLI harness id for a thread's provider when no explicit CLI name was passed.
pub fn harness_of(provider: &str) -> &str {
    match provider.trim() {
        "" => "unknown",
        "antigravity" => "agy",
        p => p,
    }
}
/// What a group of a mission's threads used: a role's, a provider's, a harness's, the validators', the orchestrator's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    pub nano: u64,
    pub tokens: u64,
    pub turns: u64,
    pub threads: u32,
    /// one of its threads has no dollars though it used tokens or its work has ended: its provider reported no cost (or nothing at
    /// all), so the dollars here are less than what was used, never "free"
    pub unpriced: bool,
}
impl Row {
    /// `ended`: the thread's work is over (a task that ended, an earlier run, a validator that is no longer the one at work). A thread
    /// still at work with nothing counted yet is not unpriced: its first turn has not ended. Nor is one whose work is over while a
    /// turn of it is still at work (`Usage::busy`: a validator gives its verdict in the middle of its turn, which is counted when it
    /// ends). (Turns alone say nothing: the hub counts a session it first sees as a turn with nothing in it.)
    fn add(&mut self, u: &Usage, ended: bool) {
        self.nano = self.nano.saturating_add(u.nano); self.tokens = self.tokens.saturating_add(u.tokens); self.turns = self.turns.saturating_add(u.turns);
        self.threads += 1; if u.nano == 0 && (u.tokens > 0 || (ended && !u.busy)) { self.unpriced = true }
    }
    /// Merge another spend row into this one (used to roll up spend across missions).
    pub fn merge(&mut self, o: &Row) {
        self.nano = self.nano.saturating_add(o.nano);
        self.tokens = self.tokens.saturating_add(o.tokens);
        self.turns = self.turns.saturating_add(o.turns);
        self.threads = self.threads.saturating_add(o.threads);
        self.unpriced = self.unpriced || o.unpriced;
    }
}
/// What a mission's threads used, each thread once: by role (a task's role; `validator` for the threads that judged a milestone;
/// `orchestrator` for its own thread since the mission was created), by provider, and by CLI harness (`by_harness`). `validators` and
/// `orchestrator` are those two rows again. Dollars are what the providers reported or Backplane priced at API rates. It is what
/// `mission_status` answers as `spent`, and what the hub keeps for the panel (`mission.spend.<id>`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Tally {
    pub total_nano: u64,
    pub by_role: BTreeMap<String, Row>,
    pub by_provider: BTreeMap<String, Row>,
    pub by_harness: BTreeMap<String, Row>,
    pub orchestrator: Row,
    pub validators: Row,
}
/// One mission's entry inside a cross-mission spend rollup (`Rollup::items`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MissionSpend {
    pub id: String,
    pub brief: String,
    pub thread: String,
    pub state: State,
    pub total_nano: u64,
    pub budget_nano: u64,
    pub today_nano: u64,
    pub week_nano: u64,
    pub unpriced: bool,
    pub updated_at: u64,
}
/// Cross-mission spend summary across all known missions: all-time, UTC today, and the last 7 UTC calendar days, broken down by role,
/// provider, CLI harness, UTC day, and per mission.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Rollup {
    pub missions: u32,
    pub active: u32,
    pub total_nano: u64,
    pub today_nano: u64,
    pub week_nano: u64,
    pub unpriced: bool,
    pub by_role: BTreeMap<String, Row>,
    pub by_provider: BTreeMap<String, Row>,
    pub by_harness: BTreeMap<String, Row>,
    pub by_day: BTreeMap<String, u64>,
    pub items: Vec<MissionSpend>,
}
/// UTC calendar day ("YYYY-MM-DD") for unix seconds `at` (Howard Hinnant's civil-from-days, matching `state::fam::day_of`).
pub fn utc_day(at: u64) -> String {
    let z = (at / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y}-{m:02}-{d:02}")
}
/// Best-known unix timestamp (seconds) for a mission: `updated_at`, then `created_at`, then the epoch encoded in `mi<secs>-<seq>` ids.
pub fn mission_at(m: &Mission) -> u64 {
    if m.updated_at > 0 { return m.updated_at }
    if m.created_at > 0 { return m.created_at }
    if let Some(rest) = m.id.strip_prefix("mi") {
        let digits = rest.split('-').next().unwrap_or("");
        if let Ok(ts) = digits.parse::<u64>() {
            if ts >= 1_000_000_000 { return ts }
        }
    }
    0
}
/// Roll up spend across missions as of unix seconds `now`. Legacy tallies without `by_harness` fall back to `harness_of(provider)`.
/// Missions without `by_day` attribute their total to `utc_day(mission_at(m))` when a timestamp is known.
pub fn rollup(entries: &[(&Mission, Option<&Tally>)], now: u64) -> Rollup {
    let today = if now > 0 { utc_day(now) } else { String::new() };
    let week: BTreeSet<String> = if now > 0 { (0..7).map(|d| utc_day(now.saturating_sub(d * 86_400))).collect() } else { BTreeSet::new() };
    let mut out = Rollup::default();
    for (m, tally) in entries {
        out.missions += 1;
        if !m.over() { out.active += 1; }
        let total = tally.map(|t| t.total_nano).unwrap_or(0).max(m.spent_all());
        out.total_nano = out.total_nano.saturating_add(total);
        let mut m_unpriced = false;
        if let Some(t) = tally {
            for (k, r) in &t.by_role { out.by_role.entry(k.clone()).or_default().merge(r); if r.unpriced { m_unpriced = true } }
            for (k, r) in &t.by_provider { out.by_provider.entry(k.clone()).or_default().merge(r); if r.unpriced { m_unpriced = true } }
            if !t.by_harness.is_empty() {
                for (k, r) in &t.by_harness { out.by_harness.entry(k.clone()).or_default().merge(r); if r.unpriced { m_unpriced = true } }
            } else {
                for (p, r) in &t.by_provider { out.by_harness.entry(harness_of(p).to_string()).or_default().merge(r); }
            }
        }
        if m_unpriced { out.unpriced = true; }
        let at = mission_at(m);
        let mut m_today = 0u64;
        let mut m_week = 0u64;
        let mut add_day = |day: &str, nano: u64| {
            if nano == 0 || day.is_empty() { return }
            let e = out.by_day.entry(day.to_string()).or_default();
            *e = e.saturating_add(nano);
            if !today.is_empty() && day == today { m_today = m_today.saturating_add(nano); }
            if week.contains(day) { m_week = m_week.saturating_add(nano); }
        };
        if !m.by_day.is_empty() {
            let mut sum = 0u64;
            for (d, &nano) in &m.by_day {
                sum = sum.saturating_add(nano);
                add_day(d, nano);
            }
            let extra = total.saturating_sub(sum);
            if extra > 0 {
                let fallback = if !m.over() && !today.is_empty() { today.clone() } else if at > 0 { utc_day(at) } else { String::new() };
                add_day(&fallback, extra);
            }
        } else if total > 0 && at > 0 {
            add_day(&utc_day(at), total);
        }
        out.today_nano = out.today_nano.saturating_add(m_today);
        out.week_nano = out.week_nano.saturating_add(m_week);
        out.items.push(MissionSpend {
            id: m.id.clone(),
            brief: m.brief.clone(),
            thread: m.thread.clone(),
            state: m.state,
            total_nano: total,
            budget_nano: m.budget_nano,
            today_nano: m_today,
            week_nano: m_week,
            unpriced: m_unpriced,
            updated_at: at,
        });
    }
    out.items.sort_by(|a, b| b.total_nano.cmp(&a.total_nano).then(b.updated_at.cmp(&a.updated_at)).then(a.id.cmp(&b.id)));
    out
}

/// What the hub does now.
#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    /// start these tasks, each in a fresh thread
    Dispatch(Vec<String>),
    /// the milestone's tasks are done: run its gates, then its validator
    Validate(String),
    /// the milestone's validation failed: the orchestrator plans fix tasks for these
    Fix(String, Vec<String>),
    /// a round of the milestone, which is planned in rounds, has ended, or the milestone begins with nothing planned: the orchestrator
    /// plans its next round or closes it. Nothing is validated before it is closed
    Plan(String),
    /// tasks are at work, or the mission is not running: nothing to start
    Wait,
    /// the person decides (the reason, as they read it)
    Ask(String),
    Done,
}

fn norm(f: &str) -> String { f.trim().replace('\\', "/").to_lowercase() }
/// The key of a writer that names no files: it holds every document, so it runs alone among writers.
const ANY: &str = "*";
/// The document a file is part of, as a key: two tasks that hold the same key never run together, and a task's thread writes only the
/// KiCad documents of its keys. Every schematic of a folder is one document (`<folder>/*.kicad_sch`: KiCad edits a sheet through its
/// root, under the root's lock; the schematics of a folder below it are held with it, `one_doc`); a board and its rules file are one
/// (`<path>.kicad_pcb`); every SolidCraft file is one (`*.sc`: a project has one session); any other file is itself. The case, the kind
/// of slash and a leading `./` aside.
pub fn doc_key(file: &str) -> String {
    let n = norm(file); let n = n.trim_start_matches("./");
    if n.ends_with(".kicad_sch") { return match n.rsplit_once('/') { Some((dir, _)) => format!("{dir}/*.kicad_sch"), None => "*.kicad_sch".into() } }
    if let Some(stem) = n.strip_suffix(".kicad_pcb").or_else(|| n.strip_suffix(".kicad_dru")) { return format!("{stem}.kicad_pcb") }
    if n.ends_with(".sc") { return "*.sc".into() }
    n.to_string()
}
/// Whether two tasks' documents (`Mission::keys`) keep them from running together: they share one (`one_doc`), or one of them holds
/// every document and the other holds any. A task that holds none (a read-only role) runs beside every other.
fn conflict(a: &BTreeSet<String>, b: &BTreeSet<String>) -> bool {
    !a.is_empty() && !b.is_empty() && (a.contains(ANY) || b.contains(ANY) || a.iter().any(|k| b.iter().any(|j| one_doc(k, j))))
}
/// Whether the path `p` is `f` or ends with it at a folder's edge (`/proj/sch/a` ends with `sch/a`, and not with `ch/a`).
fn tail(p: &str, f: &str) -> bool { p == f || p.ends_with(&format!("/{f}")) }
/// The folder of a schematic's key, with its slash ("" at the top; None: not a schematic's key).
fn sheets_of(key: &str) -> Option<&str> { key.strip_suffix("*.kicad_sch") }
/// Whether two keys are one document to the scheduler: the same key, or the schematics of two folders of which one is above the other
/// (a sheet is written through its root schematic, which may lie in a folder above it: the same lock, as `allows` reads it). The
/// schematics of two folders side by side are two documents.
fn one_doc(a: &str, b: &str) -> bool { a == b || matches!((sheets_of(a), sheets_of(b)), (Some(x), Some(y)) if x.starts_with(y) || y.starts_with(x)) }
/// Whether a task that names `files` may write `path`: it is one of them, or part of the document of one (`doc_key`). The path may be
/// longer than the plan's name for it (an absolute path, where the plan names files from the project's folder). A sheet is written
/// through its root, so a schematic in a folder above a listed sheet's is written through too, where the path is given from the
/// project's folder as the plan's files are (`below`). A board's task writes no schematic, and a sheet's no board.
pub fn allows(files: &[String], path: &str) -> bool {
    let p = doc_key(path);
    files.iter().map(|f| doc_key(f)).any(|k| tail(&p, &k) || matches!((sheets_of(&p), sheets_of(&k)), (Some(root), Some(sheet)) if sheet.starts_with(root)))
}
/// `path` as a plan names it, from the folder `root`, when it lies in that folder (the case and the kind of slash aside, as `doc_key`
/// reads them; the path's own spelling is kept). None: it does not, or no folder is given.
pub fn below(path: &str, root: &str) -> Option<String> {
    let (p, r) = (path.trim().replace('\\', "/"), root.trim().replace('\\', "/")); let r = r.trim_end_matches('/');
    if r.is_empty() { return None }
    let mut rest = p.chars();
    for c in r.chars() { if !rest.next().is_some_and(|x| x.to_lowercase().eq(c.to_lowercase())) { return None } }
    rest.as_str().strip_prefix('/').map(|x| x.trim_start_matches('/')).filter(|x| !x.is_empty()).map(str::to_string)
}
fn dup<'a>(ids: impl Iterator<Item = &'a str>) -> Option<String> { let mut seen = BTreeSet::new(); for i in ids { if !seen.insert(i) { return Some(i.to_string()) } } None }

/// The assertion ids a contract's text names (`VAL-SCH-001`: "VAL", a group, a number), each once, in its order.
pub fn assert_ids(contract: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for w in contract.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        let p: Vec<&str> = w.split('-').collect();
        let ok = p.len() == 3 && p[0] == "VAL" && !p[1].is_empty() && p[1].chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) && !p[2].is_empty() && p[2].chars().all(|c| c.is_ascii_digit());
        if ok && !out.iter().any(|x| x == w) { out.push(w.to_string()) }
    }
    out
}

/// A task's check as a plan writes it, `name` or `name:argument`, read: its name (one of `CHECKS`) and its argument, cut at the first
/// colon with the spaces around each dropped. The argument is otherwise the plan's own: a sheet's path keeps its case and its inner
/// spaces. Or why it is no check, said so that the orchestrator can mend the plan: no name, a name nobody knows, or an argument its
/// check does not take (gates.rs has each check's rule).
pub fn check_of(s: &str) -> Result<(String, String), String> {
    let s = s.trim();
    let (name, arg) = match s.split_once(':') { Some((n, a)) => (n.trim(), a.trim()), None => (s, "") };
    if name.is_empty() { return Err(format!("a check has no name (known: {})", CHECKS.join(", "))) }
    if !CHECKS.contains(&name) { return Err(format!("unknown check {name} (known: {})", CHECKS.join(", "))) }
    match name {
        "erc_sheet" => gates::sheet_arg(arg)?,
        "outline_closed" => gates::outline_arg(arg)?,
        "params_match" => gates::script_arg(arg)?,
        "parity_zero" => gates::parity_arg(arg)?,
        "net" => { gates::net_arg(arg)?; }
        "bom_complete" => { gates::bom_fields(arg)?; }
        "gerbers_match" => { let norm = gates::folder_arg(arg)?; return Ok((name.to_string(), norm)); }
        _ => {}
    }
    Ok((name.to_string(), arg.to_string()))
}
/// A task's checks as they are kept (a plan's, a round's, a fix round's): blank ones dropped, and each that reads (`check_of`) written
/// `name` or `name:argument` with nothing around its colon, so that a check has one name however the plan spaced it. One that does not
/// read is kept as it was given, without the spaces around it: `Mission::check_plan` refuses it in its own words.
pub fn kept_checks(list: &[String]) -> Vec<String> {
    list.iter().map(|c| match check_of(c) { Ok((name, arg)) if arg.is_empty() => name, Ok((name, arg)) => format!("{name}:{arg}"), Err(_) => c.trim().to_string() }).filter(|c| !c.is_empty()).collect()
}
/// The one name a task's check goes by wherever it is told or kept: in what Backplane's own checks found, in a milestone's `failed`,
/// in the notes and in the validator's brief (`erc_sheet:/Power Supply/ (s1)`: the check as the task names it, then the task).
pub fn check_name(check: &str, task: &str) -> String { format!("{check} ({task})") }
/// Names in one sentence (the gates, assertions and checks a milestone failed on, the checks that passed): with commas between
/// them, or with semicolons when a name holds a comma itself, so that the reader can tell where one ends.
pub fn names(list: &[String]) -> String { list.join(if list.iter().any(|n| n.contains(',')) { "; " } else { ", " }) }

impl Mission {
    pub fn rounds(&self) -> u32 { if self.max_rounds == 0 { MAX_ROUNDS } else { self.max_rounds } }
    /// The rounds a milestone that is planned in rounds may have.
    pub fn waves(&self) -> u32 { if self.max_waves == 0 { MAX_WAVES } else { self.max_waves } }
    /// What its tasks had spent when each ended (a task that ran again: its last run only). `spent_all` is what the budget is held to.
    pub fn spent_nano(&self) -> u64 { self.milestones.iter().flat_map(|m| &m.tasks).map(|t| t.spent_nano).sum() }
    /// What the mission has spent, as far as it knows: the hub's last reading of all its threads (`seen_nano`), and never less than
    /// what its ended tasks recorded. The budget is held against this.
    pub fn spent_all(&self) -> u64 { self.seen_nano.max(self.spent_nano()) }
    /// The hub read what all the mission's threads have spent (`Tally::total_nano`). The reading is kept when it has grown by a cent,
    /// or reaches the budget for the first time: it only grows, and a mission is not written again for less. True: it changed, and the
    /// mission is to be saved.
    pub fn saw(&mut self, total: u64) -> bool {
        let reached = self.budget_nano > 0 && total >= self.budget_nano && self.seen_nano < self.budget_nano;
        if total.saturating_sub(self.seen_nano) >= CENT || reached { self.seen_nano = total; true } else { false }
    }
    /// Record any new spend delta (`total` above the sum already recorded in `by_day`) on UTC day `day` and advance `updated_at`.
    /// Returns true if `by_day` changed so the caller can persist the mission.
    pub fn record_day(&mut self, day: &str, total: u64, now: u64) -> bool {
        if now > self.updated_at { self.updated_at = now; }
        let prev = self.by_day.values().copied().fold(0u64, u64::saturating_add);
        let delta = total.saturating_sub(prev);
        if delta == 0 || day.is_empty() { return false }
        let e = self.by_day.entry(day.to_string()).or_default();
        *e = e.saturating_add(delta);
        true
    }
    /// Every thread the mission ever ran, each once: the role it is counted under, the thread, whether it judged a milestone, and
    /// whether its work is over. A task's thread and the threads of its earlier runs under the task's role; every validator a
    /// milestone had, the one at work included, under `validator`. Not the orchestrator's own thread (`tally` counts it from its
    /// baseline).
    fn parts(&self) -> Vec<(String, String, bool, bool)> {
        let mut seen: BTreeSet<&str> = [self.thread.as_str()].into(); let mut out = vec![];
        for m in &self.milestones {
            for t in &m.tasks {
                let over = matches!(t.state, TaskState::Done | TaskState::Failed);
                for th in t.past.iter().chain([&t.thread]) { if !th.is_empty() && seen.insert(th.as_str()) { out.push((t.role.clone(), th.clone(), false, over || *th != t.thread)) } }
            }
            for th in m.validators.iter().chain([&m.validator]) { if !th.is_empty() && seen.insert(th.as_str()) { out.push((VALIDATOR.to_string(), th.clone(), true, *th != m.validator)) } }
        }
        out
    }
    /// Every thread the mission ever ran but its orchestrator's, each once: the role it is counted under (a task's role, or `validator`)
    /// and the thread.
    pub fn threads(&self) -> Vec<(String, String)> { self.parts().into_iter().map(|(role, th, ..)| (role, th)).collect() }
    /// What the mission's threads used, by role, by provider, and by CLI harness (`usage`: what a thread has used so far, its provider,
    /// and the CLI harness that ran it; a thread nobody knows has used nothing). Each thread is read once. The orchestrator's thread
    /// counts from what it had used when the mission was created, and not at all in a mission that has no such reading. The total is
    /// every role's dollars.
    pub fn tally(&self, usage: &dyn Fn(&str) -> Usage) -> Tally {
        let mut t = Tally::default();
        let by = |u: &Usage| if u.provider.is_empty() { "unknown".to_string() } else { u.provider.clone() };
        let har = |u: &Usage| { let h = u.harness.trim(); if !h.is_empty() { h.to_string() } else { harness_of(&u.provider).to_string() } };
        for (role, th, judge, over) in self.parts() {
            let u = usage(&th);
            if judge { t.validators.add(&u, over) }
            t.by_role.entry(role).or_default().add(&u, over);
            t.by_provider.entry(by(&u)).or_default().add(&u, over);
            t.by_harness.entry(har(&u)).or_default().add(&u, over);
        }
        if self.based && !self.thread.is_empty() {
            let mut u = usage(&self.thread);
            u.nano = u.nano.saturating_sub(self.base_nano); u.tokens = u.tokens.saturating_sub(self.base_tokens); u.turns = u.turns.saturating_sub(self.base_turns);
            t.orchestrator.add(&u, false);
            t.by_role.entry(ORCHESTRATOR.to_string()).or_default().add(&u, false);
            t.by_provider.entry(by(&u)).or_default().add(&u, false);
            t.by_harness.entry(har(&u)).or_default().add(&u, false);
        }
        t.total_nano = t.by_role.values().fold(0, |n, r| n.saturating_add(r.nano));
        t
    }
    /// What the accounts the mission runs on have left, from the rows the hub's `account_list` gives for the orchestrator's thread
    /// (`accounts`): those of a provider one of its roles names, or its orchestrator's thread runs on (`orchestrator`), that are the
    /// login new threads start on (`default`), the one the orchestrator's thread is on (`current`), or an account a role names (its
    /// id, label or email, the case aside; `default` is the provider's own login, the row without an id, whichever login new threads
    /// start on). Of each: provider, label, remainingPercent, held, heldUntil, windows, as the row has them. The percent is the one
    /// `account_list` gave, which it works out for the model of the thread it was asked for: the orchestrator's, not each role's.
    /// A remainingPercent that is not a number is null: the provider did not report it, and no figure is made up for it. A provider
    /// the mission runs on that has no such row is listed all the same, with no figure: it is never left out as if nothing were known.
    pub fn left(&self, orchestrator: &str, accounts: &[Value]) -> Vec<Value> {
        let text = |r: &Value, k: &str| r[k].as_str().unwrap_or("").to_string();
        let mut out: Vec<Value> = accounts.iter().filter(|r| {
            let p = text(r, "provider");
            if p.is_empty() || !(p == orchestrator || self.roles.values().any(|x| x.provider == p)) { return false }
            let named = |a: &str| { let a = a.trim(); !a.is_empty() && ((a.eq_ignore_ascii_case("default") && text(r, "id").is_empty()) || ["id", "label", "email"].iter().any(|k| { let v = text(r, k); !v.is_empty() && v.eq_ignore_ascii_case(a) })) };
            r["default"] == true || r["current"] == true || self.roles.values().any(|x| x.provider == p && named(&x.account))
        }).map(|r| serde_json::json!({"provider": text(r, "provider"), "label": text(r, "label"), "remainingPercent": if r["remainingPercent"].is_number() { r["remainingPercent"].clone() } else { Value::Null },
            "held": r["held"] == true, "heldUntil": r["heldUntil"].as_u64().unwrap_or(0), "windows": if r["windows"].is_array() { r["windows"].clone() } else { serde_json::json!([]) }})).collect();
        for p in self.roles.values().map(|x| x.provider.as_str()).chain([orchestrator]) {
            if !p.is_empty() && !out.iter().any(|r| r["provider"] == p) { out.push(serde_json::json!({"provider": p, "label": "", "remainingPercent": null, "held": false, "heldUntil": 0, "windows": []})) }
        }
        out
    }
    pub fn task(&self, id: &str) -> Option<&Task> { self.milestones.iter().flat_map(|m| &m.tasks).find(|t| t.id == id) }
    fn task_mut(&mut self, id: &str) -> Option<&mut Task> { self.milestones.iter_mut().flat_map(|m| &mut m.tasks).find(|t| t.id == id) }
    fn running(&self) -> Result<(), String> { if self.state == State::Running { Ok(()) } else { Err(format!("the mission is not running ({:?})", self.state).to_lowercase()) } }

    /// What a plan must satisfy before the person is asked to approve it, and again whenever tasks are added. The first thing wrong, said plainly.
    pub fn check_plan(&self) -> Result<(), String> {
        if self.contract.is_empty() { return Err("lock the validation contract before planning: no assertion is known yet".into()) }
        if self.milestones.is_empty() { return Err("the plan has no milestone".into()) }
        if let Some(d) = dup(self.milestones.iter().map(|m| m.id.as_str())) { return Err(format!("two milestones are named {d}")) }
        if let Some(d) = dup(self.milestones.iter().flat_map(|m| &m.tasks).map(|t| t.id.as_str())) { return Err(format!("two tasks are named {d}")) }
        for (name, r) in &self.roles { if r.provider.trim().is_empty() { return Err(format!("role {name} names no provider")) } }
        let mut earlier: BTreeSet<&str> = BTreeSet::new(); let mut covered: BTreeSet<&str> = BTreeSet::new();
        for (i, m) in self.milestones.iter().enumerate() {
            if m.id.trim().is_empty() { return Err("a milestone has no id".into()) }
            // only a milestone planned in rounds may begin empty: it is planned when the mission reaches it, from what was delivered before it.
            // Not the first (its round's note comes from a task's thread), and it says what it answers for, so the person sees what they approve
            if m.tasks.is_empty() {
                if !m.open { return Err(format!("milestone {} has no task", m.id)) }
                if i == 0 { return Err(format!("milestone {} has no task: the first milestone needs its first round of tasks", m.id)) }
                if m.covers.is_empty() { return Err(format!("milestone {} begins with no task: name the assertions it answers for (covers)", m.id)) }
            }
            if !m.stage.is_empty() && !STAGES.contains(&m.stage.as_str()) { return Err(format!("milestone {}: unknown stage {}: schematic, layout, enclosure or manufacturing", m.id, m.stage)) }
            for g in &m.gates { if !GATES.contains(&g.as_str()) { return Err(format!("milestone {} names an unknown gate {g} (known: {})", m.id, GATES.join(", "))) } }
            if m.gates.iter().any(|g| g == VALIDATOR) && !self.roles.get(VALIDATOR).is_some_and(|r| r.read_only) { return Err(format!("milestone {} asks for the validator: give a read-only role named {VALIDATOR}", m.id)) }
            // what a milestone answers for as a whole only the validator can judge: no task is named for it
            if !m.covers.is_empty() && !m.gates.iter().any(|g| g == VALIDATOR) { return Err(format!("milestone {} covers assertions but has no validator gate", m.id)) }
            // nor can a check of Backplane's own judge what rounds added up to, or an issue the orchestrator set aside when it closed: the validator reads those
            if m.open && !m.gates.iter().any(|g| g == VALIDATOR) { return Err(format!("milestone {} is planned in rounds but has no validator gate: its rounds and any issue you dismiss are the validator's to judge", m.id)) }
            for a in &m.covers { if !self.contract.contains(a) { return Err(format!("milestone {} covers {a}, which is not in the contract", m.id)) } covered.insert(a.as_str()); }
            let here: BTreeSet<&str> = m.tasks.iter().map(|t| t.id.as_str()).collect();
            let raised: BTreeSet<String> = m.raised().into_iter().map(|(id, ..)| id).collect();
            for t in &m.tasks {
                if t.id.trim().is_empty() { return Err(format!("a task of milestone {} has no id", m.id)) }
                // two role names are the mission's own: its spend is counted by role, and a task under either would be counted as the
                // orchestrator's thread or as a validator. Asked of a task that has not started: one an older mission ran keeps its record
                if t.state == TaskState::Pending && t.role == ORCHESTRATOR { return Err(format!("task {}: {ORCHESTRATOR} is the mission's own thread, not a task's role: give the task a role of its own", t.id)) }
                if t.state == TaskState::Pending && t.role == VALIDATOR { return Err(format!("task {}: {VALIDATOR} is read-only and judges each milestone, it is not a task's role: give the task a role of its own", t.id)) }
                let Some(r) = self.roles.get(&t.role) else { return Err(format!("task {} names an unknown role {:?}", t.id, t.role)) };
                if r.read_only && !t.files.is_empty() { return Err(format!("task {} writes files but its role {} is read-only", t.id, t.role)) }
                for a in &t.asserts { if !self.contract.contains(a) { return Err(format!("task {} names {a}, which the contract does not have", t.id)) } covered.insert(a.as_str()); }
                for n in &t.needs { if n == &t.id || !(here.contains(n.as_str()) || earlier.contains(n.as_str())) { return Err(format!("task {} needs {n}, which is not a task of its milestone or an earlier one", t.id)) } }
                if let Some(x) = t.answers.iter().find(|x| !raised.contains(*x)) { return Err(format!("task {} answers {x}, which no report raised (an issue is named <task>#<n>, as Backplane's note lists it, and is answered in its own milestone)", t.id)) }
                // the checks a task names are Backplane's own (`CHECKS`): each must read (`check_of`), and a task names none twice
                let mut named: Vec<(String, String)> = vec![];
                for c in &t.checks {
                    let x = check_of(c).map_err(|e| format!("task {}: {e}", t.id))?;
                    if x.0 == "params_match" && t.needs.is_empty() { return Err(format!("task {}: params_match compares the script with what the tasks it needs reported, and it needs none", t.id)) }
                    if named.contains(&x) { return Err(format!("task {}: names the check {} twice", t.id, c.trim())) }
                    named.push(x);
                }
                // a watcher is started beside the one task it watches: that task is of its milestone and its round, works itself (it is no
                // watcher), and neither waits for the other; and a watcher changes nothing, or it could not run beside a writer
                if !t.watches.is_empty() {
                    let x = t.watches.as_str();
                    if x == t.id { return Err(format!("task {} watches itself: name the task of its round it is to watch", t.id)) }
                    let Some(o) = m.tasks.iter().find(|o| o.id == x) else { return Err(format!("task {} watches {x}, which is not a task of milestone {}", t.id, m.id)) };
                    if !r.read_only { return Err(format!("task {} watches: its role must be read-only", t.id)) }
                    if !o.watches.is_empty() { return Err(format!("task {} watches {x}, which is itself a watcher", t.id)) }
                    if (o.wave, o.round) != (t.wave, t.round) {
                        let of = if o.round != t.round { if o.round == 0 { "the milestone's own plan, not of this fix round".to_string() } else { format!("fix round {}, not of this one", o.round) } } else { format!("round {}, not of round {}", o.wave + 1, t.wave + 1) };
                        return Err(format!("task {} watches {x}, which is a task of {of}: a watcher is started beside the task it watches, so plan both in one round", t.id))
                    }
                    if self.waits_for(t, x) { return Err(format!("task {} watches {x} and also needs it done first: a watcher starts beside the task it watches. Drop the need, or drop watches and let it check {x} afterwards", t.id)) }
                    if self.waits_for(o, &t.id) { return Err(format!("task {} watches {x}, which needs {} done first: a watcher ends after the task it watches", t.id, t.id)) }
                }
            }
            // within a milestone the needs must resolve in some order: a ring of tasks waiting on each other never starts
            let mut done: BTreeSet<&str> = earlier.clone(); let mut left: Vec<&Task> = m.tasks.iter().collect();
            while !left.is_empty() {
                let n = left.len(); left.retain(|t| if t.needs.iter().all(|x| done.contains(x.as_str())) { done.insert(t.id.as_str()); false } else { true });
                if left.len() == n { return Err(format!("tasks of milestone {} wait on each other: {}", m.id, left.iter().map(|t| t.id.as_str()).collect::<Vec<_>>().join(", "))) }
            }
            earlier = done;
        }
        if let Some(a) = self.contract.iter().find(|a| !covered.contains(a.as_str())) { return Err(format!("no task covers {a}")) }
        Ok(())
    }

    /// Record whether a live co-editing KiCad is open on the mission's project; returns true if the observed state changed.
    pub fn observed(&mut self, live: bool) -> bool { if self.coedit == live { false } else { self.coedit = live; true } }
    /// The documents a task holds while it is at work: the document of each file it names (`doc_key`); every document when it names
    /// none and its role may write; none when its role is read-only (an analyst runs beside any writer). When `sheets_together && coedit`,
    /// distinct `.kicad_sch` files keep their own normalized path instead of collapsing to the folder key so sheet workers run together.
    fn keys(&self, t: &Task) -> BTreeSet<String> {
        if self.roles.get(&t.role).is_some_and(|r| r.read_only) { return BTreeSet::new() }
        if t.files.is_empty() { return [ANY.to_string()].into() }
        let split_sch = self.sheets_together && self.coedit;
        t.files.iter().map(|f| {
            let n = norm(f); let n = n.trim_start_matches("./");
            if split_sch && n.ends_with(".kicad_sch") { n.to_string() } else { doc_key(f) }
        }).collect()
    }
    /// Whether task `t` waits for the task `id`: it needs it, or a task it needs does.
    fn waits_for(&self, t: &Task, id: &str) -> bool {
        let mut seen: BTreeSet<&str> = BTreeSet::new(); let mut todo: Vec<&str> = t.needs.iter().map(String::as_str).collect();
        while let Some(n) = todo.pop() {
            if n == id { return true }
            if seen.insert(n) { if let Some(x) = self.task(n) { todo.extend(x.needs.iter().map(String::as_str)) } }
        }
        false
    }
    /// The tasks the hub will run one after the other though the plan does not order them: groups of two or more tasks that would
    /// otherwise start together (one milestone, one round of it, one fix round), whose documents keep them apart (`keys`) and of
    /// which neither waits for the other. Ids in the plan's order; a task is in one group at most (a group may hold two tasks that could
    /// run together, each kept from a third). None for a mission that runs one task at a time: nothing of it would start together.
    pub fn turns(&self) -> Vec<Vec<String>> {
        let mut out = vec![];
        if self.parallel < 2 { return out }
        for m in &self.milestones {
            let ts = m.tasks.as_slice(); let ks: Vec<BTreeSet<String>> = ts.iter().map(|t| self.keys(t)).collect();
            // each task's group is named by the first task in it
            let mut group: Vec<usize> = (0..ts.len()).collect();
            for i in 0..ts.len() { for j in i + 1..ts.len() {
                let apart = ts[i].wave == ts[j].wave && ts[i].round == ts[j].round && conflict(&ks[i], &ks[j]) && !self.waits_for(&ts[i], &ts[j].id) && !self.waits_for(&ts[j], &ts[i].id);
                let (a, b) = (group[i].min(group[j]), group[i].max(group[j]));
                if apart && a != b { for g in group.iter_mut() { if *g == b { *g = a } } }
            } }
            for i in 0..ts.len() {
                let ids: Vec<String> = (0..ts.len()).filter(|j| group[*j] == i).map(|j| ts[j].id.clone()).collect();
                if ids.len() > 1 { out.push(ids) }
            }
        }
        out
    }
    /// The same, among the tasks planned last for the milestone at work only (its round at work, or its fix round): what the
    /// orchestrator is told when it has planned a round or fixes.
    pub fn turns_now(&self) -> Vec<Vec<String>> {
        let Some(m) = self.milestones.get(self.at) else { return vec![] };
        self.turns().into_iter().filter(|g| g.first().and_then(|id| m.tasks.iter().find(|t| &t.id == id)).is_some_and(|t| t.wave == m.wave && t.round == m.round)).collect()
    }

    /// What the hub does now. It never starts two tasks that write the same document (`doc_key`; a writer that names no files runs alone
    /// among writers, a read-only role's task beside any), never more than `parallel`, no task before what it needs, and no watcher
    /// before the task it watches (`Task::watches`; a watcher at work counts in `parallel` like any task, held or not). A mission with
    /// a budget starts and validates nothing more once all its threads have spent it (`spent_all`: the hub's last reading, which it
    /// takes whenever it looks at the mission, its tick included); what is at work then still ends. A validation that is out is
    /// waited for first: a paused mission takes no verdict (`validated`), so the judgement that was paid for would be lost, and with
    /// it a mission whose last milestone it passes. A mission the person stopped waits for ever: nothing of it starts again.
    pub fn next(&self) -> Next {
        match self.state { State::Done => return Next::Done, State::Running => {} _ => return Next::Wait }
        let Some(m) = self.milestones.get(self.at) else { return Next::Done };
        if self.budget_nano > 0 && self.spent_all() >= self.budget_nano && m.validator.is_empty() { return Next::Ask(BUDGET_WHY.into()) }
        if let Some(t) = m.tasks.iter().find(|t| t.state == TaskState::Failed) { return Next::Ask(failed_why(&t.id)) }
        let at_work: Vec<&Task> = m.tasks.iter().filter(|t| t.state == TaskState::Running).collect();
        let mut held: BTreeSet<String> = at_work.iter().flat_map(|t| self.keys(t)).collect();
        let room = self.parallel.max(1).saturating_sub(at_work.len()); let mut go = vec![];
        // the tasks that work first, then their watchers: a watcher starts in the pass that starts the task it watches, or later
        let pending = |watcher: bool| m.tasks.iter().filter(move |t| t.state == TaskState::Pending && t.watches.is_empty() != watcher);
        for t in pending(false).chain(pending(true)) {
            if go.len() >= room { break }
            if !t.needs.iter().all(|n| self.task(n).is_some_and(|x| x.state == TaskState::Done)) { continue }
            // a watcher never starts before the task it watches: beside it, or (no room then, or one task at a time) after it, as a plain check
            if !t.watches.is_empty() && self.task(&t.watches).is_some_and(|x| x.state == TaskState::Pending) && !go.contains(&t.watches) { continue }
            // a task whose document is taken stays as it is, waiting: it starts with the pump after the holder's end
            let ks = self.keys(t);
            if conflict(&ks, &held) { continue }
            held.extend(ks); go.push(t.id.clone());
        }
        if !go.is_empty() { return Next::Dispatch(go) }
        if !at_work.is_empty() { return Next::Wait }
        // all done (of a milestone that begins with nothing planned: all of none). One planned in rounds goes to its orchestrator until it is closed
        if m.tasks.iter().all(|t| t.state == TaskState::Done) {
            return if m.fixing { Next::Fix(m.id.clone(), m.failed.clone()) } else if !m.validator.is_empty() { Next::Wait } else if m.open && !m.closing { Next::Plan(m.id.clone()) } else { Next::Validate(m.id.clone()) }
        }
        Next::Ask(format!("milestone {} cannot go on: its tasks wait on work that is not done", m.id))
    }

    /// The contract is locked: its assertions are what every plan and every validation is held to. Once, before the plan.
    pub fn lock(&mut self, contract: &str) -> Result<(), String> {
        if self.state != State::Scoping { return Err("the contract is locked once, while the mission is being scoped".into()) }
        if !self.contract.is_empty() { return Err("the contract is already locked".into()) }
        let ids = assert_ids(contract);
        if ids.is_empty() { return Err("the contract names no assertion (number them VAL-<GROUP>-<N>, for example VAL-SCH-001)".into()) }
        self.contract = ids; Ok(())
    }
    /// The plan is ready for the person: checked, then it waits for their yes. No task starts before it.
    pub fn submit(&mut self) -> Result<(), String> {
        if self.state != State::Scoping { return Err("the plan is submitted once, while the mission is being scoped".into()) }
        self.check_plan()?; self.state = State::Awaiting; Ok(())
    }
    /// The person did not approve: the plan is open again (the contract stays locked).
    pub fn revise(&mut self) -> Result<(), String> { if self.state != State::Awaiting { return Err("there is no plan waiting for approval".into()) } self.state = State::Scoping; Ok(()) }
    pub fn approve(&mut self) -> Result<(), String> { if self.state != State::Awaiting { return Err("there is no plan waiting for approval".into()) } self.state = State::Running; Ok(()) }
    /// The hub or the orchestrator pauses it (`why`: as the person reads it). Not the person's own pause: the orchestrator may resume it.
    pub fn pause(&mut self, why: &str) -> Result<(), String> { self.pause_by(why, false) }
    /// It pauses: nothing new starts, and what is at work still ends. `person`: they paused it themselves, and then only they resume it.
    pub fn pause_by(&mut self, why: &str, person: bool) -> Result<(), String> { self.running()?; self.state = State::Paused; self.why = why.to_string(); self.by_person = person; Ok(()) }
    /// It goes on. A note that ran out of tries has them again (as new messages): the person saw what kept it from its thread. And an
    /// orchestrator that was reminded of a note it has not answered may be reminded of it once more (`again`: the reminder's key is new).
    /// Whoever resumes it, the person's pause is over.
    pub fn resume(&mut self) -> Result<(), String> {
        if self.state != State::Paused { return Err("the mission is not paused".into()) }
        self.state = State::Running; self.why.clear(); self.by_person = false; self.resumed = self.resumed.saturating_add(1);
        let again: Vec<String> = self.outbox.iter_mut().filter(|n| n.tries >= NOTE_TRIES).map(|n| { n.tries = 0; n.at = 0; format!("lost-{}", n.key) }).collect();
        self.told.retain(|k| !again.contains(k)); Ok(())
    }
    /// The mission is over: done, or stopped by the person. Its thread may start a new mission, its orchestrator's thread counts in
    /// its spend as it stood then, and its threads are held to no plan any more.
    pub fn over(&self) -> bool { matches!(self.state, State::Done | State::Stopped) }
    /// Whether the orchestrator may set a paused mission going again (resume it, or have a failed task run again): not one the
    /// person paused themselves.
    pub fn orchestrator_may(&self) -> Result<(), String> {
        if self.by_person { Err("the person paused this mission; only they resume it (Resume in this thread's panel). End your turn".into()) } else { Ok(()) }
    }
    /// The threads at work for it now: those of its tasks at work, and the one judging a milestone. What a stop has to stop.
    pub fn at_work(&self) -> Vec<String> {
        let mut out: Vec<String> = self.milestones.iter().flat_map(|m| &m.tasks).filter(|t| t.state == TaskState::Running && !t.thread.is_empty()).map(|t| t.thread.clone()).collect();
        for m in &self.milestones { if !m.validator.is_empty() && !out.contains(&m.validator) { out.push(m.validator.clone()) } }
        out
    }
    /// The person stops it for good, which only a paused mission takes: a row's button has no "are you sure", so pausing first is
    /// that question. Nothing of it starts again (`next` waits for ever), what it still owed its threads is dropped (a note sent
    /// after the stop would start a turn the person did not want to pay for), no validation is out (a verdict that comes later
    /// is refused) and no fix round is owed. Its tasks keep their records; an end that arrives later changes that task's record
    /// only (`ended`). The caller stops the threads that were at work (`at_work`, read before this).
    pub fn stop(&mut self) -> Result<(), String> {
        match self.state {
            State::Paused => {}
            State::Running => return Err("pause the mission first: only a paused mission is stopped for good".into()),
            State::Awaiting => return Err("the plan still waits for your answer: answer it there (not approving starts nothing)".into()),
            State::Scoping => return Err("nothing of this mission has started: there is nothing to stop".into()),
            State::Done => return Err("the mission is done: there is nothing to stop".into()),
            State::Stopped => return Err("the mission is already stopped".into()),
        }
        self.state = State::Stopped; self.why = "stopped by you".into(); self.by_person = false; self.outbox.clear();
        for m in self.milestones.iter_mut() { m.validator.clear(); m.fixing = false }
        Ok(())
    }
    /// The person abandons a mission that was never approved (Scoping or Awaiting): nothing of it has started, and ending it frees the
    /// orchestrator's thread (including any pin set at create) and lets the thread start a new mission.
    pub fn abandon(&mut self) -> Result<(), String> {
        match self.state {
            State::Scoping | State::Awaiting => {}
            State::Running | State::Paused => return Err("this mission has already started: pause it and stop it instead".into()),
            State::Done => return Err("the mission is done: there is nothing to abandon".into()),
            State::Stopped => return Err("the mission is already stopped".into()),
        }
        self.state = State::Stopped; self.why = "abandoned by you".into(); self.by_person = false; self.outbox.clear();
        Ok(())
    }
    /// The budget the panel's Raise budget sets: half as much again as the old one, or as what was spent when a turn at work or a
    /// validation that was out ran past it (the larger of the two), up to the next whole dollar. Always more than what is spent, so
    /// the button never asks for a budget `set_budget` refuses.
    pub fn raise_to(&self) -> u64 {
        let half_more = self.budget_nano.max(self.spent_all()).saturating_mul(3) / 2;
        half_more.saturating_add(DOLLAR - 1) / DOLLAR * DOLLAR
    }
    /// Whether it paused because its budget is spent (`next`'s reason, kept in `why`).
    pub fn budget_paused(&self) -> bool { self.state == State::Paused && self.why == BUDGET_WHY }
    /// The person gives it another budget (`nano`: all it may spend, as `budget_nano`), while it runs or is paused. It must be more
    /// than what is already spent, or the mission would pause again at once. It resumes nothing: the caller does, where the pause
    /// was for the budget.
    pub fn set_budget(&mut self, nano: u64) -> Result<(), String> {
        if !matches!(self.state, State::Running | State::Paused) { return Err(format!("a budget is raised while the mission runs or is paused ({:?})", self.state).to_lowercase()) }
        if nano == 0 { return Err(BUDGET_ASK.into()) }
        let spent = self.spent_all();
        if nano <= spent { return Err(format!("a budget below what is spent ({}) would stop it at once: give it more than that", brief::money(spent))) }
        self.budget_nano = nano; Ok(())
    }
    /// What the orchestrator does to its own mission (the tool `mission_control`): pause it, resume it, or have a failed task run
    /// again, which also resumes a paused mission. Resume and retry are refused while the person's own pause holds
    /// (`orchestrator_may`); stopping it and raising its budget are not the orchestrator's at all.
    pub fn control(&mut self, action: &str, task: &str) -> Result<(), String> {
        if self.state == State::Stopped { return Err(STOPPED.into()) }
        match action {
            "pause" => self.pause("paused by its orchestrator"),
            "resume" => { self.orchestrator_may()?; self.resume() }
            "retry" => { self.orchestrator_may()?; self.retry(task)?; if self.state == State::Paused { self.resume() } else { Ok(()) } }
            x => Err(format!("unknown action {x:?}: pause, resume or retry")),
        }
    }
    /// What the person does to a mission from the panel of its orchestrator's thread (`action`): `pause`; `resume`; `retry` a task
    /// (`value`: its id), which also resumes a mission that paused over that task; `budget` (`nano`: the new one), which also
    /// resumes a mission that paused because its budget was spent; `stop`, for good. For pause, resume and stop `value` is the id of
    /// the mission the row was drawn for: a row of an earlier mission of the thread acts on nothing. Retry also takes a task whose
    /// thread stopped without ending, when the mission paused over it (missions/brief.rs `idle_why`): it has not failed by the
    /// record, and the person gives that run up. Returns the threads the caller is to stop: on stop those at work (`at_work`), on
    /// such a retry the run that was given up. A refused act changes nothing.
    pub fn person(&mut self, action: &str, value: &str, nano: u64) -> Result<Vec<String>, String> {
        match self.state {
            State::Stopped => return Err("you stopped this mission for good: nothing of it runs again. Ask the agent in this thread for a new one".into()),
            State::Done => return Err("this mission is done".into()),
            _ => {}
        }
        if matches!(action, "pause" | "resume" | "stop" | "abandon") && !value.is_empty() && value != self.id { return Err("that button was for an earlier mission of this thread: nothing was changed".into()) }
        let mut m = self.clone(); let mut gone = vec![];
        match action {
            "pause" => m.pause_by("paused by you", true)?,
            "resume" => m.resume()?,
            "retry" => {
                let idle = m.state == State::Paused && m.why == brief::idle_why(value);
                if idle { if let Some(t) = m.task_mut(value).filter(|t| t.state == TaskState::Running) { t.state = TaskState::Failed; if !t.thread.is_empty() { gone.push(t.thread.clone()) } } }
                let for_it = idle || m.why == failed_why(value);
                m.retry(value)?;
                if m.state == State::Paused && for_it { m.resume()? }
            }
            "budget" => { let was = m.budget_paused(); m.set_budget(nano)?; if was { m.resume()? } }
            "stop" => { gone = m.at_work(); m.stop()? }
            "abandon" => m.abandon()?,
            x => return Err(format!("unknown action {x:?}: pause, resume, retry, budget, stop or abandon")),
        }
        *self = m; Ok(gone)
    }

    /// A task's thread was started. (A task that cannot start is recorded so with no thread, and then as failed.)
    pub fn started(&mut self, task: &str, thread: &str) -> Result<(), String> {
        self.running()?;
        let t = self.task_mut(task).ok_or_else(|| format!("no task {task}"))?;
        if t.state != TaskState::Pending { return Err(format!("task {task} is not waiting to start")) }
        t.state = TaskState::Running; t.thread = thread.to_string();
        // a watcher that starts when the task it watches has already ended is a plain check: its brief says how that task ended, and
        // it is owed no wake for it
        let woken = self.task(task).filter(|w| self.watched(w).is_some_and(|x| matches!(x.state, TaskState::Done | TaskState::Failed))).map(|w| self.wake_key(w));
        if let Some(key) = woken { self.remember(key) }
        Ok(())
    }
    /// A task's thread ended, and what it spent. Recorded whatever the mission's state: work that was at work when it paused still ends,
    /// and so does work the person's stop cancelled. It is that task's record only: in a stopped mission nothing follows from it.
    pub fn ended(&mut self, task: &str, ok: bool, spent_nano: u64) -> Result<(), String> {
        let wake = self.task(task).filter(|t| !t.watches.is_empty()).map(|w| self.wake_key(w));
        let t = self.task_mut(task).ok_or_else(|| format!("no task {task}"))?;
        if t.state != TaskState::Running { return Err(format!("task {task} is not at work")) }
        t.state = if ok { TaskState::Done } else { TaskState::Failed }; t.spent_nano = spent_nano;
        // a watcher that has ended (it failed, or was stopped, before its wake reached it) is owed no wake: the note would start a turn
        // in a thread whose task is over
        if let Some(key) = wake { self.outbox.retain(|n| n.key != key) }
        Ok(())
    }
    /// A task at work sent its report up: it is marked, and what the report leaves open is the task's open issues. A second report while it
    /// is at work replaces the first; once it has ended its result stands. Whatever the mission's state, as its end is. It changes nothing
    /// `next` reads: a report is the worker's word.
    pub fn reported(&mut self, task: &str, issues: Vec<String>) -> Result<(), String> {
        let t = self.task_mut(task).ok_or_else(|| format!("no task {task}"))?;
        match t.state { TaskState::Running => {} TaskState::Pending => return Err(format!("task {task} is not at work")), _ => return Err(format!("task {task} has already ended")) }
        t.reported = true; t.issues = issues; Ok(())
    }
    /// A failed task is to run again, in a fresh thread. What the failed run reported is not the new run's; its thread is remembered
    /// (`past`), because what it spent is. A watcher of it that is still at work watches the new run.
    pub fn retry(&mut self, task: &str) -> Result<(), String> {
        // the wakes its watchers are still owed for the run that failed (`wake_key`: a wake is of one run)
        let stale: Vec<String> = self.milestones.iter().flat_map(|m| &m.tasks).filter(|w| w.state == TaskState::Running && w.watches == task).map(|w| self.wake_key(w)).collect();
        let t = self.task_mut(task).ok_or_else(|| format!("no task {task}"))?;
        if t.state != TaskState::Failed { return Err(format!("task {task} did not fail")) }
        // the failed run's thread is kept: what it spent is still the mission's (`tally`)
        if !t.thread.is_empty() { let old = std::mem::take(&mut t.thread); if !t.past.contains(&old) { t.past.push(old) } }
        t.state = TaskState::Pending; t.reported = false; t.issues.clear(); t.runs = t.runs.saturating_add(1);
        // that run is given up: a watcher still at work is not woken for it (a wake that did not reach it yet is dropped). It is held
        // again and woken when the new run ends; a watcher that has ended is not started a second time
        self.outbox.retain(|n| !stale.contains(&n.key)); Ok(())
    }
    /// The milestone at work was validated: `failed` is every gate that did not pass, every assertion the validator failed, and every
    /// check of one of its tasks that did not pass, by the name it goes by (`Milestone::check_names`). Nothing failed:
    /// the next milestone, or the mission is done. Otherwise a fix round, or, the rounds used up, the person.
    pub fn validated(&mut self, milestone: &str, failed: Vec<String>) -> Result<(), String> {
        self.running()?; let rounds = self.rounds();
        let m = self.milestones.get_mut(self.at).filter(|m| m.id == milestone).ok_or_else(|| format!("{milestone} is not the milestone at work"))?;
        if m.fixing || !m.tasks.iter().all(|t| t.state == TaskState::Done) { return Err(format!("milestone {milestone} still has work to do")) }
        if m.open && !m.closing { return Err(format!("milestone {milestone} is planned in rounds and is not closed yet (mission_close)")) }
        let checks = m.check_names();
        if let Some(x) = failed.iter().find(|f| !GATES.contains(&f.as_str()) && !self.contract.contains(*f) && !checks.contains(*f)) { return Err(format!("{x} is neither a gate nor an assertion of the contract")) }
        m.validator.clear();
        if failed.is_empty() {
            m.passed = true; m.failed.clear(); self.at += 1;
            if self.at >= self.milestones.len() { self.state = State::Done }
            return Ok(())
        }
        m.round += 1; m.failed = failed; m.fixing = true;
        if m.round > rounds { self.state = State::Paused; self.why = format!("milestone {milestone} still fails after {rounds} fix rounds: {}", names(&m.failed)); }
        Ok(())
    }
    /// The milestone at work is being judged by `thread`: its tasks are done and no validation is out. The thread is also added to
    /// the milestone's `validators`, which keeps every thread that ever judged it.
    pub fn validating(&mut self, milestone: &str, thread: &str) -> Result<(), String> {
        self.running()?;
        let m = self.milestones.get_mut(self.at).filter(|m| m.id == milestone).ok_or_else(|| format!("{milestone} is not the milestone at work"))?;
        if m.fixing || !m.validator.is_empty() || !m.tasks.iter().all(|t| t.state == TaskState::Done) || (m.open && !m.closing) { return Err(format!("milestone {milestone} is not ready to be validated")) }
        m.validator = thread.to_string();
        // it is kept after its verdict too: what it spent is still the mission's (`tally`)
        if !thread.is_empty() && !m.validators.iter().any(|v| v == thread) { m.validators.push(thread.to_string()) }
        Ok(())
    }
    /// The validation that was out gave no verdict (its thread ended or could not start): the milestone can be validated again.
    pub fn unjudged(&mut self, thread: &str) -> bool {
        match self.milestones.get_mut(self.at).filter(|m| !m.validator.is_empty() && m.validator == thread) { Some(m) => { m.validator.clear(); true } None => false }
    }
    /// The task a thread runs or ran.
    pub fn task_of(&self, thread: &str) -> Option<&Task> { if thread.is_empty() { None } else { self.milestones.iter().flat_map(|m| &m.tasks).find(|t| t.thread == thread) } }
    /// Whether a thread of the mission may write the KiCad document `path`, or why not, said so that the agent knows what to do
    /// instead. `path`: as the plan names files, from the project's folder, where the caller can say it so (`below`). A validator
    /// writes nothing. A task's thread writes the documents of the files its plan gave it (`allows`); a task that names no files is
    /// held to none, and neither is a thread that runs no task of the mission (its orchestrator's), nor any thread once the mission
    /// is over (done, or stopped by the person: its threads are then plain threads, held to no plan and given nothing by one).
    pub fn may_write(&self, thread: &str, path: &str) -> Result<(), String> {
        if thread.is_empty() || self.over() { return Ok(()) }
        if self.milestones.iter().any(|m| m.validator == thread) { return Err("a validator changes nothing: judge the design as it is, and say what is wrong in your verdict (mission_verdict)".into()) }
        let Some(t) = self.task_of(thread) else { return Ok(()) };
        if t.files.is_empty() || allows(&t.files, path) { return Ok(()) }
        // whose it is: a task that has not ended before one that has
        let others: Vec<&Task> = self.milestones.iter().flat_map(|m| &m.tasks).filter(|x| x.id != t.id && allows(&x.files, path)).collect();
        let whose = match others.iter().find(|x| matches!(x.state, TaskState::Pending | TaskState::Running)).or(others.last()) {
            Some(x) => format!("{path} belongs to task {}: leave it as it is, and say what you need changed in it in your report (mission_report)", x.id),
            None => format!("{path} is in no task's files: leave it as it is, and say in your report (mission_report) what it needs, so that the orchestrator plans a task for it"),
        };
        Err(format!("mission task {} may write only: {}. {whose}", t.id, t.files.join(", ")))
    }
    /// The orchestrator's fix tasks for the failed validation of the milestone at work. The plan's rules hold for them too.
    pub fn add_fix(&mut self, milestone: &str, tasks: Vec<Task>) -> Result<(), String> {
        self.running()?;
        if tasks.is_empty() { return Err("a fix round needs at least one task".into()) }
        let mut next = self.clone();
        let m = next.milestones.get_mut(self.at).filter(|m| m.id == milestone && m.fixing).ok_or_else(|| format!("milestone {milestone} is not waiting for fix tasks"))?;
        let (round, wave) = (m.round, m.wave);
        m.tasks.extend(tasks.into_iter().map(|t| Task { state: TaskState::Pending, thread: String::new(), past: vec![], runs: 0, spent_nano: 0, reported: false, issues: vec![], round, wave, watches: t.watches.trim().to_string(), checks: kept_checks(&t.checks), ..t }));
        m.fixing = false;
        next.check_plan()?;
        // the fixes are planned: the note that asked for them has nothing left to say, delivered or not (it must not start a turn later),
        // and neither has a reminder of it
        next.answered(&fix_key(milestone, round));
        *self = next; Ok(())
    }

    /// The milestone at work, when it is planned in rounds and waits for its orchestrator (the round before has ended, or nothing is
    /// planned yet, and it is not closed), or why it does not: what `add_round` and `close` both need first.
    fn planning(&self, milestone: &str) -> Result<Milestone, String> {
        self.running()?;
        let cur = self.milestones.get(self.at).map(|x| x.id.as_str()).unwrap_or("none");
        let Some(x) = self.milestones.get(self.at).filter(|x| x.id == milestone) else { return Err(format!("milestone {milestone} is not the one at work ({cur})")) };
        if !x.open { return Err(format!("milestone {milestone} is not planned in rounds")) }
        if x.closing { return Err(format!("milestone {milestone} is closing: it is being validated (a closed milestone takes only fix tasks, mission_fix)")) }
        match self.next() {
            Next::Plan(_) => Ok(x.clone()),
            Next::Ask(why) => Err(format!("milestone {milestone} waits for the person: {why}")),
            _ => Err(format!("round {} of {milestone} is still at work: wait for Backplane's note", x.wave + 1)),
        }
    }
    /// The orchestrator's next round for the milestone at work, which is planned in rounds: only once the round before has ended (`next`
    /// says Plan), and no more rounds than the mission allows. The plan's rules hold for its tasks too. The first round of a milestone that
    /// began with nothing planned is its round 1. A refused round changes nothing.
    pub fn add_round(&mut self, milestone: &str, tasks: Vec<Task>) -> Result<(), String> {
        let x = self.planning(milestone)?;
        if tasks.is_empty() { return Err("a round needs at least one task".into()) }
        let (had, most) = (x.rounds_had(), self.waves());
        if had >= most { return Err(format!("milestone {milestone} has had {had} round{}, the most this mission allows: close it (mission_close) or pause for the person", if had == 1 { "" } else { "s" })) }
        let mut next = self.clone();
        let m = &mut next.milestones[self.at];
        let (round, wave) = (m.round, had);
        m.tasks.extend(tasks.into_iter().map(|t| Task { state: TaskState::Pending, thread: String::new(), past: vec![], runs: 0, spent_nano: 0, reported: false, issues: vec![], round, wave,
            answers: t.answers.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect(), watches: t.watches.trim().to_string(), checks: kept_checks(&t.checks), ..t }));
        m.wave = wave;
        next.check_plan()?;
        // the round is planned: the note that asked for it has nothing left to say, delivered or not (it must not start a turn later),
        // and neither has a reminder of it
        next.answered(&plan_key(&x));
        *self = next; Ok(())
    }
    /// The issues the reports of a milestone left open that nobody has answered for, by name (`s1#2`): see `Milestone::unanswered`.
    pub fn unanswered(&self, milestone: &str) -> Vec<String> {
        self.milestones.iter().find(|x| x.id == milestone).map(|x| x.unanswered().into_iter().map(|(id, _)| id).collect()).unwrap_or_default()
    }
    /// The orchestrator closes the milestone at work, which is planned in rounds: no more rounds, `next` says Validate, and it is checked
    /// and judged as every milestone is (closing passes nothing). Only between rounds, and only when every issue a report of any round
    /// left open is answered by a later round's done task or dismissed here with a reason, which the validator reads. A refused close
    /// changes nothing, its dismissals included.
    pub fn close(&mut self, milestone: &str, dismiss: Vec<Dismissal>) -> Result<(), String> {
        let x = self.planning(milestone)?;
        if x.tasks.is_empty() { return Err(format!("milestone {milestone} has no task yet: plan its first round (mission_round)")) }
        let mut next = self.clone(); let given = !dismiss.is_empty();
        let m = &mut next.milestones[self.at];
        for d in dismiss {
            let (issue, why) = (d.issue.trim().to_string(), d.why.trim().to_string());
            if why.is_empty() { return Err(format!("dismissing {issue} needs a reason (why): the validator reads it and judges it")) }
            if !m.raised().iter().any(|(id, ..)| *id == issue) { return Err(format!("{issue} is not an issue a report of milestone {milestone} raised (an issue is named <task>#<n>, as Backplane's note lists it)")) }
            m.dismissed.retain(|o| o.issue != issue); m.dismissed.push(Dismissal { issue, why });
        }
        let open: Vec<String> = m.unanswered().into_iter().map(|(id, _)| id).collect();
        if !open.is_empty() {
            return Err(format!("milestone {milestone} cannot close: unanswered issues {}. Plan a task that answers them (mission_round, answers) or dismiss each with a reason (mission_close, dismiss){}",
                open.join(", "), if given { ". Nothing was dismissed by this call: name every dismissal again when you close" } else { "" }))
        }
        m.closing = true;
        next.answered(&plan_key(&x));
        *self = next; Ok(())
    }

    /// Whether a note of this key waits in the outbox or was delivered: a note is queued once.
    pub fn noted(&self, key: &str) -> bool { self.outbox.iter().any(|n| n.key == key) || self.told.iter().any(|k| k == key) }
    /// Queue a note for a thread of the mission (`to` "": its orchestrator), from the thread `from`. Whatever the mission's state: what is owed
    /// is owed. But a mission the person stopped owes nothing more: a note starts a turn. False: one of this key already waits or was
    /// delivered, or the mission is stopped, and nothing changed.
    pub fn note(&mut self, key: &str, to: &str, from: &str, text: &str) -> bool {
        if self.state == State::Stopped || self.noted(key) { return false }
        self.outbox.push(Note { key: key.into(), to: to.into(), from: from.into(), text: text.chars().take(NOTE_MAX).collect(), ..Default::default() }); true
    }
    /// The thread a note goes to.
    pub fn note_to(&self, n: &Note) -> String { if n.to.is_empty() { self.thread.clone() } else { n.to.clone() } }
    /// The notes to send now: one never sent, or one whose last try is NOTE_GAP_S old and that has tries left. None of a stopped mission.
    pub fn due(&self, now: u64) -> Vec<Note> {
        if self.state == State::Stopped { return vec![] }
        self.outbox.iter().filter(|n| n.tries < NOTE_TRIES && (n.tries == 0 || now >= n.at.saturating_add(NOTE_GAP_S))).cloned().collect()
    }
    /// A note is being sent: counted before the send, so a send that is cut short is still a try.
    pub fn tried(&mut self, key: &str, now: u64) { if let Some(n) = self.outbox.iter_mut().find(|n| n.key == key) { n.tries += 1; n.sent += 1; n.at = now } }
    /// A note's marker is in the log: it leaves the outbox and its key is remembered, so it is not queued again.
    pub fn delivered(&mut self, key: &str) { self.outbox.retain(|n| n.key != key); self.remember(key.to_string()) }
    fn remember(&mut self, key: String) {
        if !self.told.contains(&key) { self.told.push(key) }
        let n = self.told.len(); if n > TOLD_KEEP { self.told.drain(..n - TOLD_KEEP); }
    }
    /// A note that used its tries and whose last one is NOTE_GAP_S old, and that the person was not yet told of: it did not reach its thread.
    pub fn lost(&self, now: u64) -> Option<Note> {
        self.outbox.iter().find(|n| n.tries >= NOTE_TRIES && now >= n.at.saturating_add(NOTE_GAP_S) && !self.told.contains(&format!("lost-{}", n.key))).cloned()
    }
    /// The person was told that a note is lost: said once (until the mission is resumed and it is sent again).
    pub fn gave_up(&mut self, key: &str) { self.remember(format!("lost-{key}")) }
    /// The milestone was validated and failed with a fix round left: the orchestrator is owed one note for the round, from the thread that
    /// judged it (`from`), with the judge's `notes`. False: it passed, the rounds are used up (the person decides), or the note exists.
    pub fn note_fix(&mut self, milestone: &str, from: &str, notes: &str) -> bool {
        let Some(x) = self.milestones.iter().find(|x| x.id == milestone).cloned() else { return false };
        if !x.fixing || self.state != State::Running { return false }
        // long notes are cut here and the note says so: the cut of the whole note never takes the instruction that ends it
        let (all, keep) = (notes.trim(), NOTE_MAX.saturating_sub(2000));
        let notes = if all.chars().count() > keep { format!("{}\n[Backplane cut the notes here: they were longer than a note holds.]", all.chars().take(keep).collect::<String>()) } else { all.to_string() };
        let text = brief::fix_note(self, &x, &notes);
        self.note(&fix_key(milestone, x.round), "", from, &text)
    }
    /// The tasks whose word the note that asks the orchestrator for a round carries: those of the round that has ended, or, for a milestone
    /// that begins with nothing planned, those of the milestone before it. None: no such note is owed now (`next` does not say Plan, or
    /// the note of this round waits in the outbox or was delivered).
    pub fn plan_tasks(&self) -> Option<Vec<String>> {
        let Next::Plan(_) = self.next() else { return None };
        let x = self.milestones.get(self.at)?;
        if self.noted(&plan_key(x)) { return None }
        let of = |ts: &mut dyn Iterator<Item = &Task>| ts.map(|t| t.id.clone()).collect::<Vec<_>>();
        Some(if x.tasks.is_empty() { self.at.checked_sub(1).and_then(|i| self.milestones.get(i)).map(|p| of(&mut p.tasks.iter())).unwrap_or_default() } else { of(&mut x.tasks.iter().filter(|t| t.wave == x.wave)) })
    }
    /// The tasks whose checks Backplane still owes the round that has ended (`Task::checks`), before the round's note: `next` says
    /// Plan, the milestone at work has tasks of its present round, the note of that round neither waits nor was delivered, and
    /// these of the round's tasks name checks. The hub runs them, which takes KiCad its time, and only then queues the note, with
    /// what they found (`note_plan_checked`). None while a task of the round, a watcher included, is still at work, held or not
    /// (`next` says Wait then); none of a mission that is paused, stopped or done (it owes the note no sooner either: a paused one
    /// owes both again when it goes on); and none of a milestone that begins with nothing planned: the tasks its note tells of
    /// are the milestone's before it, whose checks its own validation ran.
    pub fn round_checks(&self) -> Vec<String> {
        let Next::Plan(_) = self.next() else { return vec![] };
        let Some(x) = self.milestones.get(self.at) else { return vec![] };
        if self.noted(&plan_key(x)) { return vec![] }
        x.tasks.iter().filter(|t| t.wave == x.wave && !t.checks.is_empty()).map(|t| t.id.clone()).collect()
    }
    /// A round of the milestone at work has ended, or the milestone begins with nothing planned: the orchestrator is owed one note for it,
    /// with what the tasks of `plan_tasks` said (`said`), from the thread of the last of them. It is queued with the change that made
    /// `next` say Plan, so it is owed from that moment and sent once. `spend`: the line that says what the mission has spent and what
    /// is left, as the hub read it now (missions/brief.rs `spend_line`; "" says nothing of it). False: no such note is owed now, and
    /// nothing changed. Nor is it owed yet while Backplane's own checks of the round are (`round_checks`): the note carries what
    /// they found, and is queued when they have run (`note_plan_checked`).
    pub fn note_plan(&mut self, said: &[Said], spend: &str) -> bool { if self.round_checks().is_empty() { self.note_plan_checked(said, spend, "") } else { false } }
    /// The same note, queued now whether or not checks of the round are owed: the hub has run them. `checks`: what they found, as
    /// the note carries it after the tasks' reports (missions/brief.rs `check_lines`; "" none ran). The note of a milestone that
    /// begins with nothing planned carries none.
    pub fn note_plan_checked(&mut self, said: &[Said], spend: &str, checks: &str) -> bool {
        if self.plan_tasks().is_none() { return false }
        let Some(x) = self.milestones.get(self.at).cloned() else { return false };
        let last = |ts: &[Task], wave: Option<u32>| ts.iter().rev().find(|t| !t.thread.is_empty() && wave.map_or(true, |w| t.wave == w)).map(|t| t.thread.clone()).unwrap_or_default();
        let (from, text) = if x.tasks.is_empty() {
            let p = self.at.checked_sub(1).and_then(|i| self.milestones.get(i)).cloned().unwrap_or_default();
            (last(&p.tasks, None), brief::start_note(self, &x, &p, said, spend))
        } else { (last(&x.tasks, Some(x.wave)), brief::round_note_checked(self, &x, said, spend, checks)) };
        self.note(&plan_key(&x), "", &from, &text)
    }

    /// The tasks that are at work by the mission's record while their thread has no turn at work (`running`: whether a thread has one):
    /// their ids. Such a task has not ended and is not working. The hub's tick looks at each: its thread may wait for its provider, or
    /// it stopped without ending, and then nothing but the tick would ever say so.
    pub fn idle(&self, running: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.milestones.iter().flat_map(|m| &m.tasks).filter(|t| t.state == TaskState::Running && !t.thread.is_empty() && !running(&t.thread) && !self.held(&t.id)).map(|t| t.id.clone()).collect()
    }

    /// The task a watcher watches (`Task::watches`), where the plan has it.
    fn watched(&self, t: &Task) -> Option<&Task> { if t.watches.is_empty() { None } else { self.task(&t.watches) } }
    /// The key of the note that wakes the watcher `w` when the task it watches has ended: `wake-<watcher>` (also the tail of the
    /// note's message id), and a new one for each later run of either task (`wake-w1~1`: one of them was run again once). A wake is
    /// of one run of the watcher and one run of what it watches, so a marker left by an earlier run never stands for a later one.
    /// A run is counted by `Task::runs`, not by the threads of earlier runs: a run that could not start had none.
    pub fn wake_key(&self, w: &Task) -> String {
        let runs = w.runs + self.watched(w).map_or(0, |x| x.runs);
        if runs == 0 { format!("wake-{}", w.id) } else { format!("wake-{}~{runs}", w.id) }
    }
    /// Why a task is held, as its own thread reads it, or None when it is not: it is a watcher at work by the record, and the wake
    /// of this run (`wake_key`) has not reached its thread. That is so while the task it watches has not ended, and after that until
    /// the note that says so has arrived. While it is held the end of its turn is not its task's end (the hub records nothing for
    /// it), it sends no report up, and a thread of it that has no turn is not idle (`idle`): it is parked, which costs nothing. From
    /// the moment its wake has arrived it is a task like any other, and so is a watcher that started after its task had ended
    /// (`started`). A mission the person stopped holds nobody.
    pub fn held_why(&self, task: &str) -> Option<String> {
        if self.state == State::Stopped { return None }
        let w = self.task(task).filter(|t| t.state == TaskState::Running)?; let x = self.watched(w)?;
        if self.told.contains(&self.wake_key(w)) { return None }
        Some(match x.state {
            TaskState::Running => format!("task {}, which you watch, is still at work: end your turn. Backplane holds your task and wakes you with its report the moment it ends; check and report then", x.id),
            TaskState::Pending => format!("task {}, which you watch, is being run again: end your turn. Backplane holds your task and wakes you with its report the moment it ends; check and report then", x.id),
            _ => format!("task {}, which you watch, has ended and Backplane's note with its report is on its way to this thread: end your turn, and check and report when the note has arrived", x.id),
        })
    }
    /// Whether a task is a watcher that is held (`held_why`).
    pub fn held(&self, task: &str) -> bool { self.held_why(task).is_some() }
    /// The watchers that are owed their wake now: (watcher, the task it watches, whether that task is done) for each watcher at work
    /// whose task has ended, done or failed, and for whose run no wake waits in the outbox or was delivered (`wake_key`). The hub queues
    /// one note for each (`note_wake`), with the change that ended the task where it can, and whenever it next looks at the mission.
    /// None of a stopped mission.
    pub fn wakes(&self) -> Vec<(String, String, bool)> {
        if self.state == State::Stopped { return vec![] }
        self.milestones.iter().flat_map(|m| &m.tasks).filter(|w| w.state == TaskState::Running && !w.thread.is_empty()).filter_map(|w| {
            let x = self.watched(w)?;
            if !matches!(x.state, TaskState::Done | TaskState::Failed) || self.noted(&self.wake_key(w)) { return None }
            Some((w.id.clone(), x.id.clone(), x.state == TaskState::Done))
        }).collect()
    }
    /// The task `watcher` watches has ended: the watcher is owed one note, in its own thread, with what that task said (`said`: its
    /// report or its last words, as the hub read them; missions/brief.rs `wake_note`), from that task's thread. The note starts the
    /// turn the watcher checks in. Whatever the mission's state but stopped: a mission that paused over the task that failed still
    /// wakes its watcher. False: no wake is owed it now (`wakes`), and nothing changed.
    pub fn note_wake(&mut self, watcher: &str, said: &[Said]) -> bool {
        if !self.wakes().iter().any(|(w, ..)| w == watcher) { return false }
        let Some(w) = self.task(watcher).cloned() else { return false };
        let Some(x) = self.watched(&w).cloned() else { return false };
        let text = brief::wake_note(self, &w, &x, said.iter().find(|s| s.0 == x.id));
        let from = if x.thread.is_empty() { self.thread.clone() } else { x.thread.clone() };
        self.note(&self.wake_key(&w), &w.thread, &from, &text)
    }
    /// The key of the note the mission waits for its orchestrator to answer: it is running, `next` says Plan or Fix, and neither the note
    /// that asks for it (`plan_key` of the milestone at work, or `fix_key` of its fix round) nor a reminder of it waits in the outbox.
    /// None while one of them is still owed (a note that does not arrive has its own tries, then its own pause), and whenever the
    /// mission waits for something else. A mission resumed at a fix round was sent no note: it waits on its orchestrator all the same.
    /// None too while Backplane's own checks of the round that ended are still owed (`round_checks`): the round's note is not queued
    /// before they have run, so the orchestrator has nothing to answer yet and is not reminded of it.
    pub fn waits_on_orchestrator(&self) -> Option<String> {
        let x = self.milestones.get(self.at)?;
        if !self.round_checks().is_empty() { return None }
        let key = match self.next() { Next::Plan(_) => plan_key(x), Next::Fix(..) => fix_key(&x.id, x.round), _ => return None };
        if self.outbox.iter().any(|n| n.key == key || is_again(&n.key, &key)) { None } else { Some(key) }
    }
    /// The key of the reminder of the note `key`, as the mission stands: `again-<key>`, and a new one each time the mission went on after
    /// a pause (`again-<key>~1`). A reminder is a note of its own, with its own marker and message id, so one that was delivered before a
    /// pause is not taken for the one owed after it.
    pub fn again(&self, key: &str) -> String { if self.resumed == 0 { again_key(key) } else { format!("{}~{}", again_key(key), self.resumed) } }
    /// The orchestrator has not answered the note `key` (`waits_on_orchestrator`): it is owed one reminder (missions/brief.rs
    /// `again_note`), from the thread the note came from where the mission still knows it (the last task of the round that ended, or of
    /// the milestone before one that begins with nothing planned), else from its own thread. False: the mission does not wait on that
    /// note, or it was reminded of it since it last went on, and nothing changed.
    pub fn note_again(&mut self, key: &str) -> bool {
        if self.waits_on_orchestrator().as_deref() != Some(key) { return false }
        let Some(x) = self.milestones.get(self.at) else { return false };
        let last = |ts: &[Task], wave: Option<u32>| ts.iter().rev().find(|t| !t.thread.is_empty() && wave.map_or(true, |w| t.wave == w)).map(|t| t.thread.clone());
        let from = match self.next() {
            Next::Plan(_) if x.tasks.is_empty() => self.at.checked_sub(1).and_then(|i| self.milestones.get(i)).and_then(|p| last(&p.tasks, None)),
            Next::Plan(_) => last(&x.tasks, Some(x.wave)),
            _ => None,
        }.unwrap_or_else(|| self.thread.clone());
        let text = brief::again_note(self, key);
        self.note(&self.again(key), "", &from, &text)
    }
    /// The orchestrator answered the note `key` (it planned, or closed): the note has nothing left to say, delivered or not, and a
    /// reminder of it that still waits is not sent late. Only what was delivered is remembered.
    fn answered(&mut self, key: &str) { self.delivered(key); self.outbox.retain(|n| !is_again(&n.key, key)) }
}
/// The key of the note that reminds the orchestrator of the note `key`, which it did not answer (the first: see `Mission::again`).
pub fn again_key(key: &str) -> String { format!("again-{key}") }
/// Whether `k` is the key of a reminder of the note `key`, of any time the mission went on.
fn is_again(k: &str, key: &str) -> bool { k.strip_prefix(again_key(key).as_str()).is_some_and(|r| r.is_empty() || r.starts_with('~')) }

/// What the hub's tick (agents/mission.rs `mission_tick`) remembers from one tick to the next, in memory only: for each thing it found
/// idle in a mission (a task's thread, the orchestrator under a note it has not answered, a thread waiting for its provider), the ticks
/// in a row it was found so. Nothing of it is kept in the log: a hub that starts again counts again.
#[derive(Debug, Default)]
pub struct Watch { seen: BTreeMap<String, u32> }
impl Watch {
    fn name(mission: &str, what: &str) -> String { format!("{mission}|{what}") }
    /// One tick's findings for a mission (`found`: what is idle now, each by a name of the caller's, each once). Each one's count goes up
    /// by one and is given back, in `found`'s order; whatever of the mission was not found this tick starts again from nothing.
    pub fn tick(&mut self, mission: &str, found: &[String]) -> Vec<u32> {
        let pre = Self::name(mission, "");
        self.seen.retain(|k, _| !k.starts_with(&pre) || found.iter().any(|f| &k[pre.len()..] == f.as_str()));
        found.iter().map(|f| { let n = self.seen.entry(Self::name(mission, f)).or_insert(0); *n = n.saturating_add(1); *n }).collect()
    }
    /// What was found was acted on: it starts again from nothing.
    pub fn reset(&mut self, mission: &str, what: &str) { self.seen.remove(&Self::name(mission, what)); }
    /// The mission is not running any more: nothing of it is counted.
    pub fn forget(&mut self, mission: &str) { self.tick(mission, &[]); }
    /// Only these missions are watched (those that are running): what was counted for any other is forgotten.
    pub fn keep(&mut self, missions: &[String]) { self.seen.retain(|k, _| missions.iter().any(|m| k.starts_with(&Self::name(m, "")))) }
}
/// The key of the note that asks for a milestone's fix round: also the tail of its message id (`t:<from>:mi-M1-r1`).
pub fn fix_key(milestone: &str, round: u32) -> String { format!("{milestone}-r{round}") }
/// The key of the note that asks the orchestrator for a milestone's next round, as the milestone stands: `plan-M1-w0` when its first round
/// has ended, `plan-M2-start` when it begins with nothing planned. Also the tail of the note's message id.
pub fn plan_key(ms: &Milestone) -> String { if ms.tasks.is_empty() { format!("plan-{}-start", ms.id) } else { format!("plan-{}-w{}", ms.id, ms.wave) } }

#[cfg(test)]
mod tests {
    use super::*;
    fn role(ro: bool) -> Role { Role { provider: "claude".into(), model: "opus".into(), effort: "high".into(), read_only: ro, ..Default::default() } }
    fn task(id: &str, role: &str, files: &[&str], asserts: &[&str], needs: &[&str]) -> Task {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        Task { id: id.into(), role: role.into(), files: v(files), asserts: v(asserts), needs: v(needs), ..Default::default() }
    }
    const CONTRACT: &str = "# Contract\n- VAL-SCH-001: every IC has decoupling.\n- VAL-DRC-001: DRC is clean (see VAL-SCH-001).\n- not one: VAL-sch-2, VAL-X, EVAL-A-1x";
    /// two milestones: schematic (s1, then s2 on the same sheet, and a BOM task on its own file), then layout
    fn demo() -> Mission {
        let mut m = Mission { id: "m1".into(), parallel: 2, ..Default::default() };
        m.roles.insert("schematic".into(), role(false)); m.roles.insert("layout".into(), role(false)); m.roles.insert(VALIDATOR.into(), role(true));
        m.lock(CONTRACT).unwrap();
        m.milestones = vec![
            Milestone { id: "M1".into(), gates: vec!["erc_zero".into(), VALIDATOR.into()], tasks: vec![
                task("s1", "schematic", &["board.kicad_sch"], &["VAL-SCH-001"], &[]), task("s2", "schematic", &["Board.kicad_sch"], &[], &[]), task("bom", "schematic", &["bom.csv"], &[], &[])], ..Default::default() },
            Milestone { id: "M2".into(), gates: vec!["drc_zero".into()], tasks: vec![task("l1", "layout", &["board.kicad_pcb"], &["VAL-DRC-001"], &["s1"])], ..Default::default() }];
        m
    }
    fn run(m: &mut Mission, id: &str) { m.started(id, &format!("t-{id}")).unwrap(); m.ended(id, true, 1_000).unwrap() }

    #[test] fn a_contracts_assertions_are_read_once_each_in_order() {
        assert_eq!(assert_ids(CONTRACT), ["VAL-SCH-001", "VAL-DRC-001"]); assert!(assert_ids("no ids here").is_empty());
    }
    #[test] fn the_contract_is_locked_once_and_before_the_plan() {
        let mut m = Mission::default(); assert!(m.submit().unwrap_err().contains("lock the validation contract"));
        assert!(m.lock("nothing numbered").is_err()); m.lock(CONTRACT).unwrap(); assert!(m.lock(CONTRACT).unwrap_err().contains("already locked"));
    }
    #[test] fn a_plan_is_checked_before_the_person_is_asked() {
        assert_eq!(demo().check_plan(), Ok(()));
        let bad = |f: &dyn Fn(&mut Mission)| { let mut m = demo(); f(&mut m); m.check_plan().unwrap_err() };
        assert!(bad(&|m| m.milestones[0].tasks[0].role = "nobody".into()).contains("unknown role"));
        assert!(bad(&|m| m.milestones[0].tasks[0].asserts = vec!["VAL-ZZ-9".into()]).contains("the contract does not have"));
        assert!(bad(&|m| m.milestones[1].tasks[0].asserts.clear()).contains("no task covers VAL-DRC-001"));
        assert!(bad(&|m| m.milestones[0].tasks[0].needs = vec!["l1".into()]).contains("needs l1"), "a later milestone's task is no dependency");
        assert!(bad(&|m| { m.milestones[0].tasks[0].needs = vec!["s2".into()]; m.milestones[0].tasks[1].needs = vec!["s1".into()] }).contains("wait on each other"));
        assert!(bad(&|m| m.milestones[1].tasks[0].id = "s1".into()).contains("two tasks are named s1"));
        assert!(bad(&|m| m.milestones[0].gates.push("vibes".into())).contains("unknown gate"));
        assert!(bad(&|m| m.roles.get_mut(VALIDATOR).unwrap().read_only = false).contains("read-only role named validator"));
        assert_eq!(bad(&|m| { m.roles.insert("analyst".into(), role(true)); m.milestones[0].tasks[0].role = "analyst".into() }), "task s1 writes files but its role analyst is read-only", "a read-only role writes no file");
    }
    #[test] fn orchestrator_is_not_a_task_role() {
        let bad = |f: &dyn Fn(&mut Mission)| { let mut m = demo(); f(&mut m); m.check_plan().unwrap_err() };
        // whether or not the mission names such a role: the name is the mission's own thread
        assert_eq!(bad(&|m| m.milestones[0].tasks[2].role = ORCHESTRATOR.into()), "task bom: orchestrator is the mission's own thread, not a task's role: give the task a role of its own");
        assert!(bad(&|m| { m.roles.insert(ORCHESTRATOR.into(), role(false)); m.milestones[0].tasks[2].role = ORCHESTRATOR.into() }).contains("orchestrator is the mission's own thread, not a task's role"));
        // nor is the validator's: a task under that name would be counted as a validator
        assert!(bad(&|m| { m.milestones[0].tasks[2].role = VALIDATOR.into(); m.milestones[0].tasks[2].files.clear() }).starts_with("task bom: validator is read-only and judges each milestone, it is not a task's role"));
        // a role orchestrator among the roles is no task's and breaks no plan; a task that ran under such a name before this was asked keeps its record
        let mut m = demo(); m.roles.insert(ORCHESTRATOR.into(), role(false)); assert_eq!(m.check_plan(), Ok(()));
        m.milestones[0].tasks[2].role = VALIDATOR.into(); m.milestones[0].tasks[2].files.clear(); m.milestones[0].tasks[2].state = TaskState::Done; assert_eq!(m.check_plan(), Ok(()));
        // and it is asked of a round's tasks too
        let mut r = rounds(); go(&mut r); run(&mut r, "a1"); run(&mut r, "a2");
        assert!(r.add_round("M1", vec![task("b1", ORCHESTRATOR, &[], &[], &[])]).unwrap_err().contains("not a task's role") && r.task("b1").is_none());
        assert_eq!(pin_key("t1"), "mission.pin.t1");
    }
    /// a stand-in for the hub's reading of a model and an effort: `sol` is the loose name of sol-6, which takes the efforts low and high;
    /// a provider's default model takes none; anything else but opus is no model
    fn reads(p: &str, m: &str, e: &str) -> Result<(String, String), String> {
        let model = match m.to_ascii_lowercase().as_str() { "" | "default" => String::new(), "sol" | "sol-6" => "sol-6".to_string(), "opus" => "opus".to_string(), x => return Err(format!("model \"{x}\" is not one {p} lists here")) };
        if !e.is_empty() && (model.is_empty() || !["low", "high"].contains(&e)) { return Err(format!("{} takes no effort {e}", if model.is_empty() { "the default model" } else { model.as_str() })) }
        Ok((model, e.to_string()))
    }
    fn runs(provider: &str, model: &str, effort: &str) -> Role { Role { provider: provider.into(), model: model.into(), effort: effort.into(), ..Default::default() } }
    #[test] fn a_role_is_kept_exactly_as_its_threads_will_start() {
        let on = runs("codex", "sol-6", "low");
        let kept = |name: &str, r: &Role| exact_role(name, r, &on, &reads).map(|x| (x.model, x.effort));
        let ok = |m: &str, e: &str| -> Result<(String, String), String> { Ok((m.to_string(), e.to_string())) };
        // a loose name is the one exact id, with its effort
        assert_eq!(kept("layout", &runs("codex", " Sol ", "high")), ok("sol-6", "high"));
        // no model, on the orchestrator's provider: its model, as a delegated thread takes it, and the effort is read against that model
        assert_eq!(kept("layout", &runs("codex", "", "")), ok("sol-6", "")); assert_eq!(kept("layout", &runs("codex", "", "high")), ok("sol-6", "high"));
        // no model, on another provider: that provider's default, kept by that word, so the role follows nothing its orchestrator's thread is given later
        assert_eq!(kept("review", &runs("claude", "", "")), ok("default", "")); assert_eq!(kept("review", &runs("claude", "Default", "")), ok("default", ""));
        let plain = runs("codex", "", ""); assert_eq!(exact_role("layout", &runs("codex", "", ""), &plain, &reads).map(|x| x.model), Ok("default".to_string()), "an orchestrator on its provider's default");
        // a role that cannot run is refused by its name, with the reason as the hub gives it
        assert_eq!(kept("layout", &runs("codex", "gpt-nope", "")).unwrap_err(), "role layout: model \"gpt-nope\" is not one codex lists here");
        assert_eq!(kept("review", &runs("claude", "", "high")).unwrap_err(), "role review: the default model takes no effort high");
        // so is one that would take a model of its orchestrator's thread that the hub cannot read (its start would be refused): the refusal says whose model it is
        let odd = runs("codex", "gpt-nope", "");
        assert_eq!(exact_role("layout", &runs("codex", "", ""), &odd, &reads).unwrap_err(), "role layout: model \"gpt-nope\" is not one codex lists here (the role names no model, so it takes this thread's, gpt-nope)");
        assert_eq!(exact_role("review", &runs("claude", "", ""), &odd, &reads).map(|x| x.model), Ok("default".to_string()), "a role on another provider takes nothing of it");
        // everything else of the role is kept as given
        let full = Role { speed: "fast".into(), account: "work".into(), read_only: true, ..runs("codex", "sol", "low") };
        assert_eq!(exact_role("check", &full, &on, &reads), Ok(Role { model: "sol-6".into(), ..full.clone() }));
        // kept once, it reads back as itself: what a thread's start reads is what was approved
        let again = exact_role("check", &full, &on, &reads).unwrap(); assert_eq!(exact_role("check", &again, &runs("claude", "opus", ""), &reads), Ok(again.clone()));
    }
    #[test] fn the_orchestrators_role_must_be_what_its_thread_runs() {
        let on = runs("codex", "Sol-6", "low");
        let kept = |r: &Role| exact_role(ORCHESTRATOR, r, &on, &reads).map(|x| (x.model, x.effort));
        let ok = |m: &str, e: &str| -> Result<(String, String), String> { Ok((m.to_string(), e.to_string())) };
        // it matches: kept with the thread's model and effort, whether it names them or not
        assert_eq!(kept(&runs("codex", "", "")), ok("sol-6", "low")); assert_eq!(kept(&runs("codex", "sol", "low")), ok("sol-6", "low"));
        // another model, another provider, another effort: refused, and the agent is told what to do
        assert_eq!(kept(&runs("codex", "opus", "")).unwrap_err(), "role orchestrator: this thread runs codex/sol-6; the mission wants codex/opus. Start the mission from a thread on that model or change the role.");
        assert_eq!(kept(&runs("claude", "opus", "")).unwrap_err(), "role orchestrator: this thread runs codex/sol-6; the mission wants claude/opus. Start the mission from a thread on that model or change the role.");
        assert!(kept(&runs("claude", "", "")).unwrap_err().contains("the mission wants claude/default."));
        assert_eq!(kept(&runs("codex", "", "high")).unwrap_err(), "role orchestrator: this thread runs codex/sol-6 at effort low; the mission wants effort high. Set this thread's effort to that or change the role.");
        assert!(exact_role(ORCHESTRATOR, &runs("codex", "sol", "high"), &runs("codex", "sol-6", ""), &reads).unwrap_err().contains("at its default effort; the mission wants effort high"));
        // a thread on its provider's default model: the role may say so or say nothing, and a model it names is not taken for the default
        let plain = runs("codex", "", "");
        for r in [runs("codex", "", ""), runs("codex", "default", "")] { assert_eq!(exact_role(ORCHESTRATOR, &r, &plain, &reads).map(|x| (x.model, x.effort)), ok("default", "")) }
        assert!(exact_role(ORCHESTRATOR, &runs("codex", "sol", ""), &plain, &reads).unwrap_err().contains("this thread runs codex/default; the mission wants codex/sol-6"));
        // a thread on a model the hub cannot read: the role that names no model is that thread as it runs (it starts none), with its effort
        let odd = runs("codex", "gpt-nope", "low");
        for r in [runs("codex", "", ""), runs("codex", "", "Low")] { assert_eq!(exact_role(ORCHESTRATOR, &r, &odd, &reads).map(|x| (x.model, x.effort)), ok("gpt-nope", "low")) }
        assert!(exact_role(ORCHESTRATOR, &runs("codex", "", "high"), &odd, &reads).unwrap_err().contains("this thread runs codex/gpt-nope at effort low; the mission wants effort high"));
        // it starts no thread: an account, a speed or read-only would say nothing of the thread that is already running
        for r in [Role { account: "work".into(), ..runs("codex", "", "") }, Role { speed: "fast".into(), ..runs("codex", "", "") }, Role { read_only: true, ..runs("codex", "", "") }] {
            assert!(exact_role(ORCHESTRATOR, &r, &on, &reads).unwrap_err().contains("a provider, a model and an effort only"), "{r:?}");
        }
    }
    #[test] fn a_role_named_orchestrator_adds_no_thread_and_no_account() {
        let mut m = Mission { thread: "t0".into(), based: true, ..demo() }; go(&mut m); run(&mut m, "s1");
        let rows = [("t0", 800, 90, 7, "claude"), ("t-s1", 1000, 10, 1, "claude")];
        let acc = serde_json::json!([{"id": "", "label": "default login", "provider": "claude", "remainingPercent": 62.5, "current": true, "default": true}, {"id": "a1", "label": "spare", "provider": "claude", "remainingPercent": 90.0}]);
        let before = (m.tally(&used(&rows)), m.left("claude", acc.as_array().unwrap()), m.threads());
        // the role says what the mission's own thread runs: its spend is still that thread's, since its baseline, and what is left lists its provider once
        m.roles.insert(ORCHESTRATOR.into(), runs("claude", "opus", "high"));
        assert_eq!((m.tally(&used(&rows)), m.left("claude", acc.as_array().unwrap()), m.threads()), before);
        assert_eq!((before.0.by_role[ORCHESTRATOR].clone(), before.1.len(), before.2.len()), (row(800, 90, 7, 1, false), 1, 1));
    }
    #[test] fn nothing_starts_before_the_person_approves() {
        let mut m = demo(); assert_eq!(m.next(), Next::Wait); assert!(m.started("s1", "t").is_err());
        m.submit().unwrap(); assert_eq!((m.state, m.next()), (State::Awaiting, Next::Wait)); assert!(m.submit().is_err());
        m.approve().unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["s1".into(), "bom".into()]), "s2 writes s1's sheet (the name's case aside), so it waits; the BOM does not");
    }
    #[test] fn one_writer_per_file_and_no_more_than_parallel() {
        let mut m = demo(); m.submit().unwrap(); m.approve().unwrap();
        m.started("s1", "t1").unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["bom".into()]));
        m.started("bom", "t2").unwrap(); assert_eq!(m.next(), Next::Wait);
        m.ended("bom", true, 5).unwrap(); assert_eq!(m.next(), Next::Wait, "s2 still waits for the sheet s1 holds");
        m.ended("s1", true, 7).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["s2".into()])); assert_eq!(m.spent_nano(), 12);
        let mut one = demo(); one.parallel = 0; one.submit().unwrap(); one.approve().unwrap(); assert_eq!(one.next(), Next::Dispatch(vec!["s1".into()]), "0 is one at a time");
    }
    #[test] fn a_milestone_is_validated_before_the_next_starts_and_failures_come_back_as_fix_rounds() {
        let mut m = demo(); m.submit().unwrap(); m.approve().unwrap();
        assert!(m.validated("M1", vec![]).unwrap_err().contains("still has work"));
        for id in ["s1", "bom", "s2"] { run(&mut m, id) }
        assert_eq!(m.next(), Next::Validate("M1".into())); assert!(m.validated("M2", vec![]).is_err());
        assert!(m.validated("M1", vec!["VAL-NO-1".into()]).unwrap_err().contains("neither a gate nor an assertion"));
        m.validated("M1", vec!["erc_zero".into(), "VAL-SCH-001".into()]).unwrap();
        assert_eq!(m.next(), Next::Fix("M1".into(), vec!["erc_zero".into(), "VAL-SCH-001".into()])); assert_eq!((m.at, m.milestones[0].round), (0, 1));
        assert!(m.add_fix("M1", vec![task("f1", "nobody", &[], &[], &[])]).is_err()); assert!(m.milestones[0].fixing, "a bad fix plan changes nothing");
        m.add_fix("M1", vec![task("f1", "schematic", &["board.kicad_sch"], &["VAL-SCH-001"], &[])]).unwrap();
        assert_eq!((m.next(), m.task("f1").unwrap().round), (Next::Dispatch(vec!["f1".into()]), 1));
        run(&mut m, "f1"); assert_eq!(m.next(), Next::Validate("M1".into()));
        m.validated("M1", vec![]).unwrap(); assert!(m.milestones[0].passed && m.milestones[0].failed.is_empty());
        assert_eq!(m.next(), Next::Dispatch(vec!["l1".into()]), "the next milestone starts only now"); run(&mut m, "l1");
        m.validated("M2", vec![]).unwrap(); assert_eq!((m.state, m.next()), (State::Done, Next::Done));
    }
    #[test] fn one_validation_is_out_at_a_time_and_a_lost_one_can_run_again() {
        let mut m = demo(); m.submit().unwrap(); m.approve().unwrap(); assert!(m.validating("M1", "v1").is_err(), "not before its tasks are done");
        for id in ["s1", "bom", "s2"] { run(&mut m, id) }
        m.validating("M1", "v1").unwrap(); assert_eq!(m.next(), Next::Wait); assert!(m.validating("M1", "v2").is_err());
        assert!(!m.unjudged("someone") && m.unjudged("v1")); assert_eq!(m.next(), Next::Validate("M1".into()));
        m.validating("M1", "v2").unwrap(); m.validated("M1", vec![]).unwrap(); assert!(m.milestones[0].validator.is_empty() && m.at == 1);
        assert_eq!(m.task_of("t-s1").map(|t| t.id.as_str()), Some("s1")); assert!(m.task_of("").is_none());
    }
    #[test] fn a_plan_not_approved_is_open_again_with_its_contract() {
        let mut m = demo(); assert!(m.revise().is_err()); m.submit().unwrap(); m.revise().unwrap();
        assert_eq!(m.state, State::Scoping); assert!(m.lock(CONTRACT).is_err(), "the contract stays locked"); m.submit().unwrap(); m.approve().unwrap();
    }
    #[test] fn fix_rounds_are_bounded_and_then_the_person_decides() {
        let mut m = demo(); m.max_rounds = 1; m.submit().unwrap(); m.approve().unwrap(); for id in ["s1", "bom", "s2"] { run(&mut m, id) }
        m.validated("M1", vec!["erc_zero".into()]).unwrap(); m.add_fix("M1", vec![task("f1", "schematic", &[], &[], &[])]).unwrap(); run(&mut m, "f1");
        m.validated("M1", vec!["erc_zero".into()]).unwrap();
        assert_eq!(m.state, State::Paused); assert!(m.why.contains("still fails after 1 fix rounds: erc_zero"), "{}", m.why); assert_eq!(m.next(), Next::Wait);
        m.resume().unwrap(); assert_eq!(m.next(), Next::Fix("M1".into(), vec!["erc_zero".into()]), "the person's go gives it another round");
    }
    #[test] fn a_failed_task_and_a_spent_budget_ask_the_person() {
        let mut m = demo(); m.budget_nano = 10; m.submit().unwrap(); m.approve().unwrap();
        m.started("s1", "t1").unwrap(); m.ended("s1", false, 4).unwrap(); assert_eq!(m.next(), Next::Ask("task s1 failed".into()));
        m.retry("s1").unwrap(); assert!(m.task("s1").unwrap().thread.is_empty()); assert!(matches!(m.next(), Next::Dispatch(_)));
        m.started("s1", "t3").unwrap(); m.ended("s1", true, 10).unwrap(); assert_eq!(m.next(), Next::Ask("the mission's budget is spent".into()));
        m.pause("you paused it").unwrap(); m.started("bom", "t").unwrap_err(); assert_eq!(m.next(), Next::Wait);
    }
    #[test] fn stop_needs_a_pause_and_ends_the_mission() {
        let mut m = demo(); assert!(m.stop().unwrap_err().contains("nothing of this mission has started"));
        m.submit().unwrap(); assert!(m.stop().unwrap_err().contains("answer it there"), "a plan that waits for approval is answered, not stopped"); m.approve().unwrap();
        m.started("s1", "t-s1").unwrap(); m.started("bom", "t-bom").unwrap(); assert!(m.note("k1", "", "t-s1", "a note"));
        assert_eq!(m.stop().unwrap_err(), "pause the mission first: only a paused mission is stopped for good"); assert_eq!(m.state, State::Running);
        m.pause_by("paused by you", true).unwrap(); assert_eq!(m.at_work(), ["t-s1", "t-bom"], "what the stop has to stop");
        m.stop().unwrap();
        assert_eq!((m.state, m.why.as_str(), m.outbox.len(), m.by_person), (State::Stopped, "stopped by you", 0, false)); assert!(m.over() && !m.budget_paused());
        assert_eq!(m.stop().unwrap_err(), "the mission is already stopped");
        let text = serde_json::to_string(&m).unwrap(); assert!(text.contains("\"state\":\"stopped\""), "{text}"); assert_eq!(serde_json::from_str::<Mission>(&text).unwrap(), m);
        // a validation that was out is stopped with it and not waited for; the thread that judged is still counted in the spend
        let mut m = demo(); go(&mut m); for id in ["s1", "bom", "s2"] { run(&mut m, id) } m.validating("M1", "v1").unwrap();
        m.pause("paused by its orchestrator").unwrap(); assert_eq!(m.at_work(), ["v1"]); m.stop().unwrap();
        assert!(m.milestones[0].validator.is_empty() && m.milestones[0].validators == ["v1"] && !m.unjudged("v1") && m.at_work().is_empty());
        // a mission that is done is over too, and is not stopped
        let mut d = one(1, vec![task("w", "schematic", &[], &["VAL-SCH-001", "VAL-DRC-001"], &[])]); run(&mut d, "w"); d.validating("M1", "v").unwrap(); d.validated("M1", vec![]).unwrap();
        assert!(d.state == State::Done && d.over() && d.stop().unwrap_err().contains("is done"));
    }
    #[test] fn a_stopped_mission_never_dispatches_and_a_new_one_may_start() {
        let mut m = rounds(); go(&mut m); assert!(matches!(m.next(), Next::Dispatch(_)) && !m.over());
        run(&mut m, "a1"); m.started("a2", "t-a2").unwrap(); assert!(m.may_write("t-a2", "a.kicad_sch").is_err(), "a task is held to its files while the mission lives");
        m.pause_by("paused by you", true).unwrap(); m.stop().unwrap();
        assert_eq!(m.next(), Next::Wait); assert!(m.over(), "the guard of a new mission in its thread reads this");
        // the task that was at work ends, and its round with it: nothing is planned, nothing is owed, nobody is waited for
        m.ended("a2", true, 5).unwrap(); assert_eq!(m.next(), Next::Wait);
        assert!(m.plan_tasks().is_none() && !m.note_plan(&[], "") && m.waits_on_orchestrator().is_none() && !m.note_again("plan-M1-w0"));
        assert!(!m.note("k", "", "t-a2", "text") && m.outbox.is_empty() && m.due(u64::MAX).is_empty(), "no note starts a turn the person stopped paying for");
        // nothing sets it going again: not the hub, not its orchestrator, not the person
        assert!(m.resume().is_err() && m.pause("again").is_err() && m.started("a1", "t9").is_err() && m.validating("M1", "v").is_err() && m.validated("M1", vec![]).is_err());
        for act in ["pause", "resume", "retry", "stop"] { assert_eq!(m.control(act, "a2").unwrap_err(), STOPPED) }
        for act in ["pause", "resume", "retry", "budget", "stop"] { assert!(m.person(act, "", DOLLAR).unwrap_err().starts_with("you stopped this mission for good"), "{act}") }
        assert_eq!(m.state, State::Stopped);
        // its threads are plain threads now: held to no plan
        assert!(m.may_write("t-a2", "a.kicad_sch").is_ok());
    }
    #[test] fn the_persons_pause_is_not_resumed_by_the_orchestrator() {
        let mut m = demo(); go(&mut m); m.started("s1", "t-s1").unwrap(); m.ended("s1", false, 1).unwrap();
        assert_eq!(m.person("pause", "m1", 0), Ok(vec![])); assert!(m.by_person && m.state == State::Paused && m.why == "paused by you");
        let no = "the person paused this mission; only they resume it (Resume in this thread's panel). End your turn";
        assert_eq!(m.orchestrator_may().unwrap_err(), no);
        // each way the orchestrator could set it going again is refused and changes nothing: resume, and the retry that resumes
        let was = m.clone();
        assert_eq!(m.control("resume", "").unwrap_err(), no); assert_eq!(m.control("retry", "s1").unwrap_err(), no); assert_eq!(m, was);
        assert_eq!(m.control("pause", "").unwrap_err(), "the mission is not running (paused)"); assert!(m.by_person, "a second pause does not take the person's away");
        // their own Retry runs the task again and leaves their pause standing; their Resume ends it
        assert_eq!(m.person("retry", "s1", 0), Ok(vec![])); assert!(m.state == State::Paused && m.by_person && m.task("s1").unwrap().state == TaskState::Pending);
        assert!(m.person("resume", "m0", 0).unwrap_err().contains("an earlier mission"), "a row drawn for another mission acts on nothing");
        m.person("resume", "m1", 0).unwrap(); assert!(m.state == State::Running && !m.by_person && m.why.is_empty() && m.orchestrator_may().is_ok());
        // a pause of the hub's or of the orchestrator's own is not the person's: the orchestrator resumes it, and so does the person
        m.pause("task s1 stopped without ending").unwrap(); assert!(!m.by_person); m.control("resume", "").unwrap();
        m.control("pause", "").unwrap(); assert_eq!((m.why.as_str(), m.by_person), ("paused by its orchestrator", false)); m.person("resume", "", 0).unwrap();
        // and once the person has resumed theirs, the orchestrator's retry works as before: it also resumes a mission that paused
        m.started("s1", "t2").unwrap(); m.ended("s1", false, 1).unwrap(); m.pause(&failed_why("s1")).unwrap();
        m.control("retry", "s1").unwrap(); assert_eq!(m.state, State::Running);
        assert_eq!(m.control("stop", "").unwrap_err(), "unknown action \"stop\": pause, resume or retry", "stopping is the person's");
        // a mission kept before this field existed is nobody's pause
        let old: Mission = serde_json::from_str(r#"{"id":"m2","state":"paused","why":"x"}"#).unwrap(); assert!(!old.by_person && old.orchestrator_may().is_ok());
    }
    #[test] fn a_raised_budget_must_exceed_what_is_spent() {
        let mut m = demo(); m.budget_nano = 50 * DOLLAR; assert!(m.set_budget(60 * DOLLAR).unwrap_err().contains("while the mission runs or is paused (scoping)"));
        go(&mut m); m.started("s1", "t-s1").unwrap(); m.ended("s1", true, 20 * DOLLAR).unwrap();
        assert_eq!(m.set_budget(0).unwrap_err(), "name the new budget in dollars, for example 75");
        assert_eq!(m.set_budget(20 * DOLLAR).unwrap_err(), "a budget below what is spent ($20.00) would stop it at once: give it more than that");
        assert_eq!(m.person("budget", "", 10 * DOLLAR).unwrap_err(), "a budget below what is spent ($20.00) would stop it at once: give it more than that"); assert_eq!(m.budget_nano, 50 * DOLLAR);
        // raised while it runs: it runs on; lowered, as long as it stays above what is spent
        assert_eq!(m.person("budget", "", 75 * DOLLAR), Ok(vec![])); assert_eq!((m.budget_nano, m.state), (75 * DOLLAR, State::Running));
        m.person("budget", "", 21 * DOLLAR).unwrap(); assert_eq!(m.budget_nano, 21 * DOLLAR);
        // spent: it pauses for the budget, and the raise sets it going again
        m.started("bom", "t-bom").unwrap(); m.ended("bom", true, 2 * DOLLAR).unwrap(); assert_eq!(m.next(), Next::Ask(BUDGET_WHY.into()));
        m.pause(BUDGET_WHY).unwrap(); assert!(m.budget_paused()); assert_eq!(m.raise_to(), 33 * DOLLAR, "half as much again as $22 spent, a whole dollar");
        assert!(m.person("budget", "", 22 * DOLLAR).is_err() && m.budget_paused(), "what is spent is not enough");
        m.person("budget", "", m.raise_to()).unwrap(); assert_eq!((m.state, m.budget_nano), (State::Running, 33 * DOLLAR)); assert!(matches!(m.next(), Next::Dispatch(_)));
        // paused for another reason, a raise changes the budget and resumes nothing: the pause was not about money
        m.pause_by("paused by you", true).unwrap(); m.person("budget", "", 40 * DOLLAR).unwrap(); assert_eq!((m.state, m.budget_nano, m.by_person), (State::Paused, 40 * DOLLAR, true));
        m.person("resume", "", 0).unwrap(); m.pause(&failed_why("s2")).unwrap(); m.person("budget", "", 41 * DOLLAR).unwrap(); assert_eq!(m.state, State::Paused);
    }
    #[test] fn the_raise_budget_button_names_a_budget_above_what_was_spent() {
        let mut m = demo(); m.budget_nano = 50 * DOLLAR; go(&mut m);
        assert_eq!(m.raise_to(), 75 * DOLLAR, "half as much again as the budget");
        m.budget_nano = 5 * DOLLAR; assert_eq!(m.raise_to(), 8 * DOLLAR, "$7.50 up to the next whole dollar");
        // a turn that was at work ran far past the budget: the button's figure is above what was spent, so the raise is taken and the mission goes on
        m.budget_nano = 50 * DOLLAR; m.started("s1", "t-s1").unwrap(); m.ended("s1", true, 90 * DOLLAR).unwrap(); m.pause(BUDGET_WHY).unwrap();
        assert_eq!(m.raise_to(), 135 * DOLLAR); assert!(m.set_budget(75 * DOLLAR).is_err(), "half as much again as the old budget would be refused");
        m.person("budget", "", m.raise_to()).unwrap(); assert_eq!(m.state, State::Running); assert!(m.next() != Next::Ask(BUDGET_WHY.into()));
        // what no task recorded counts too (the live total the budget stops on), and a cent over still asks for a dollar more
        let mut m = demo(); m.budget_nano = 2 * DOLLAR; go(&mut m); assert!(m.saw(2 * DOLLAR + CENT)); assert_eq!(m.raise_to(), 4 * DOLLAR);
        assert!(m.raise_to() > m.spent_all()); assert_eq!(Mission { budget_nano: u64::MAX, ..Default::default() }.raise_to() % DOLLAR, 0, "no figure overflows");
    }
    #[test] fn an_end_that_arrives_after_a_stop_changes_nothing_else() {
        let mut m = rounds(); go(&mut m); m.started("a1", "t-a1").unwrap(); m.started("a2", "t-a2").unwrap();
        m.pause_by("paused by you", true).unwrap(); assert_eq!(m.person("stop", "m1", 0), Ok(vec!["t-a1".to_string(), "t-a2".to_string()]), "the threads to stop, read before the stop");
        let stopped = m.clone();
        // the cancelled threads end one after the other: each end is that task's own record and nothing more
        m.ended("a1", false, 7).unwrap(); m.ended("a2", false, 9).unwrap();
        let mut want = stopped.clone();
        for (id, spent) in [("a1", 7), ("a2", 9)] { let t = want.task_mut(id).unwrap(); t.state = TaskState::Failed; t.spent_nano = spent }
        assert_eq!(m, want, "state, why, outbox, the milestone at work and its validation are as the stop left them");
        assert_eq!(m.next(), Next::Wait, "a failed task of a stopped mission asks nobody"); assert!(m.plan_tasks().is_none() && !m.note_plan(&[], "") && m.outbox.is_empty());
        // a report or a second end from such a thread is refused as after any end; a retry is not the orchestrator's nor the person's any more
        assert!(m.reported("a1", vec![]).is_err() && m.ended("a1", true, 1).is_err());
        assert_eq!(m.control("retry", "a1").unwrap_err(), STOPPED); assert!(m.person("retry", "a1", 0).is_err()); assert_eq!(m, want);
        // the verdict of a validator that was out when it stopped finds no validation out
        let mut v = demo(); go(&mut v); for id in ["s1", "bom", "s2"] { run(&mut v, id) } v.validating("M1", "v1").unwrap(); v.pause("x").unwrap(); v.stop().unwrap();
        let was = v.clone(); assert!(v.validated("M1", vec![]).is_err() && !v.unjudged("v1")); assert_eq!(v, was);
    }
    #[test] fn the_person_retries_a_failed_task_or_one_that_stopped_without_ending() {
        // a failed task the mission paused over: Retry runs it again and the mission goes on
        let mut m = demo(); go(&mut m); m.started("s1", "t-s1").unwrap(); m.started("bom", "t-bom").unwrap(); m.ended("s1", false, 1).unwrap(); m.pause(&failed_why("s1")).unwrap();
        assert!(m.person("retry", "bom", 0).unwrap_err().contains("did not fail"), "a task at work is not run twice"); assert_eq!(m.state, State::Paused);
        assert!(m.person("retry", "nope", 0).unwrap_err().contains("no task nope"));
        assert_eq!(m.person("retry", "s1", 0), Ok(vec![])); assert!(m.state == State::Running && m.task("s1").unwrap().past == ["t-s1"]);
        // a task whose thread stopped without ending, and the mission paused over it: the person gives that run up, its thread is to be stopped
        m.pause(&brief::idle_why("bom")).unwrap();
        assert_eq!(m.person("retry", "bom", 0), Ok(vec!["t-bom".to_string()]));
        let t = m.task("bom").unwrap(); assert!(m.state == State::Running && t.state == TaskState::Pending && t.thread.is_empty() && t.past == ["t-bom"], "what the run spent is still the mission's");
        assert!(m.task_of("t-bom").is_none(), "the end of the run that was given up finds no task and changes nothing");
        // paused over another task, a task at work is not given up
        m.started("bom", "t-bom2").unwrap(); m.pause(&brief::idle_why("s1")).unwrap(); assert!(m.person("retry", "bom", 0).is_err() && m.task("bom").unwrap().state == TaskState::Running);
        assert!(m.person("fly", "", 0).unwrap_err().starts_with("unknown action \"fly\""));
    }
    #[test] fn a_mission_is_kept_as_json_and_reads_back_the_same() {
        let mut m = demo(); m.submit().unwrap(); m.approve().unwrap(); m.started("s1", "t1").unwrap();
        let text = serde_json::to_string(&m).unwrap(); assert!(text.contains("\"state\":\"running\"") && text.contains("\"read_only\":true"), "{text}");
        assert_eq!(serde_json::from_str::<Mission>(&text).unwrap(), m);
        let small: Mission = serde_json::from_str(r#"{"id":"m2","roles":{"validator":{"provider":"claude"}}}"#).unwrap(); assert_eq!((small.state, small.rounds()), (State::Scoping, MAX_ROUNDS));
    }
    #[test] fn a_note_is_queued_once_and_leaves_when_delivered() {
        let mut m = demo(); m.thread = "t0".into();
        assert!(m.note("M1-r1", "", "v1", "fix it") && !m.note("M1-r1", "", "v2", "again"), "one note per key"); assert!(m.noted("M1-r1") && !m.noted("M1-r2"));
        assert_eq!(m.outbox.len(), 1); let n = m.outbox[0].clone();
        assert_eq!((n.from.as_str(), n.text.as_str(), n.tries, n.msg(), m.note_to(&n)), ("v1", "fix it", 0, "t:v1:mi-M1-r1".to_string(), "t0".to_string()), "to nobody named is to the orchestrator");
        m.delivered("M1-r1"); assert!(m.outbox.is_empty() && m.told == ["M1-r1"] && m.noted("M1-r1"));
        assert!(!m.note("M1-r1", "", "v1", "fix it"), "delivered, it is not queued again"); m.delivered("M1-r1"); assert_eq!(m.told.len(), 1);
        // a long text is cut, a named thread is kept, and only the newest keys are remembered
        assert!(m.note("long", "t9", "v1", &"x".repeat(NOTE_MAX + 5))); assert_eq!((m.outbox[0].text.chars().count(), m.note_to(&m.outbox[0])), (NOTE_MAX, "t9".to_string()));
        for i in 0..TOLD_KEEP + 3 { m.delivered(&format!("k{i}")) }
        assert_eq!(m.told.len(), TOLD_KEEP); assert!(!m.noted("M1-r1") && !m.noted("k2") && m.noted("k3") && m.noted(&format!("k{}", TOLD_KEEP + 2)));
    }
    #[test] fn a_note_is_due_again_only_after_the_gap_and_lost_after_five() {
        let mut m = demo(); m.submit().unwrap(); m.approve().unwrap(); m.note("k", "", "v1", "text");
        assert_eq!(m.due(100).len(), 1, "a new note goes at once"); m.tried("k", 100); assert_eq!(m.outbox[0].msg(), "t:v1:mi-k", "the first try keeps the id a note always had");
        assert!(m.due(100 + NOTE_GAP_S - 1).is_empty() && m.due(100 + NOTE_GAP_S).len() == 1, "the next try waits for the gap");
        m.tried("k", 300); assert_eq!(m.outbox[0].msg(), "t:v1:mi-k-2", "a resend has its own id");
        for i in 3..=NOTE_TRIES { assert!(m.lost(u64::MAX).is_none(), "it has tries left"); m.tried("k", 300 + i as u64) }
        let last = 300 + NOTE_TRIES as u64; assert_eq!((m.outbox[0].tries, m.outbox[0].at), (NOTE_TRIES, last)); assert!(m.due(u64::MAX).is_empty(), "five tries, no sixth");
        assert!(m.lost(last + NOTE_GAP_S - 1).is_none(), "the last try has its time too"); assert_eq!(m.lost(last + NOTE_GAP_S).map(|n| n.key), Some("k".to_string()));
        m.gave_up("k"); assert!(m.lost(u64::MAX).is_none() && m.told == ["lost-k"] && m.outbox.len() == 1 && !m.note("k", "", "v1", "text"), "said once, and it stays owed");
        // the person resumes the mission: the note has its tries again, and a second loss is said again
        m.pause("could not reach thread t0 with note k").unwrap(); m.resume().unwrap();
        assert_eq!((m.outbox[0].tries, m.outbox[0].sent, m.due(0).len()), (0, NOTE_TRIES, 1)); assert!(m.told.is_empty());
        m.tried("k", 0); assert_eq!(m.outbox[0].msg(), format!("t:v1:mi-k-{}", NOTE_TRIES + 1), "no message id is used twice");
        for i in 1..NOTE_TRIES { m.tried("k", i as u64) } assert!(m.lost(u64::MAX).is_some());
        // one that arrived after all is not lost
        m.delivered("k"); assert!(m.lost(u64::MAX).is_none() && m.due(u64::MAX).is_empty() && m.told == ["k"]);
    }
    #[test] fn an_old_mission_reads_back_with_an_empty_outbox() {
        let small: Mission = serde_json::from_str(r#"{"id":"m2","roles":{"validator":{"provider":"claude"}}}"#).unwrap(); assert!(small.outbox.is_empty() && small.told.is_empty());
        let n: Note = serde_json::from_str(r#"{"key":"M1-r1"}"#).unwrap(); assert_eq!((n.key.as_str(), n.to.as_str(), n.tries, n.at), ("M1-r1", "", 0, 0));
        let mut m = demo(); m.note("M1-r1", "", "v1", "fix it"); m.tried("M1-r1", 7); m.delivered("gone");
        let text = serde_json::to_string(&m).unwrap(); assert!(text.contains("\"outbox\":[{\"key\":\"M1-r1\",\"to\":\"\",\"from\":\"v1\",\"text\":\"fix it\",\"tries\":1,\"sent\":1,\"at\":7}]") && text.contains("\"told\":[\"gone\"]"), "{text}");
        assert_eq!(serde_json::from_str::<Mission>(&text).unwrap(), m);
    }
    #[test] fn a_failed_validation_owes_the_orchestrator_one_note_and_planned_fixes_answer_it() {
        let mut m = demo(); m.max_rounds = 1; m.submit().unwrap(); m.approve().unwrap(); for id in ["s1", "bom", "s2"] { run(&mut m, id) }
        assert!(!m.note_fix("M1", "v1", "too early"), "nothing failed yet");
        m.validated("M1", vec!["erc_zero".into()]).unwrap();
        assert!(m.note_fix("M1", "v1", " The pin floats. ") && !m.note_fix("M1", "v1", "again"), "one note for the round"); let n = m.outbox[0].clone();
        assert_eq!((n.key.as_str(), n.to.as_str(), n.msg()), ("M1-r1", "", "t:v1:mi-M1-r1".to_string())); assert_eq!(fix_key("M1", 1), "M1-r1");
        assert!(n.text.contains("Milestone M1 failed its validation (fix round 1 of 1): erc_zero.\n\nThe pin floats.\n\nPlan the fixes with `mission_fix`"), "{}", n.text);
        assert!(m.add_fix("M1", vec![task("f1", "nobody", &[], &[], &[])]).is_err() && m.outbox.len() == 1, "a bad fix plan answers nothing");
        m.add_fix("M1", vec![task("f1", "schematic", &[], &[], &[])]).unwrap();
        assert!(m.outbox.is_empty() && m.noted("M1-r1"), "the fixes are planned: the note that asked for them is not sent later");
        // out of rounds the person decides, and a milestone that passed owes nothing
        run(&mut m, "f1"); m.validated("M1", vec!["erc_zero".into()]).unwrap(); assert_eq!(m.state, State::Paused);
        assert!(!m.note_fix("M1", "v2", "still") && m.outbox.is_empty());
        m.resume().unwrap(); m.add_fix("M1", vec![task("f2", "schematic", &[], &[], &[])]).unwrap(); run(&mut m, "f2"); m.validated("M1", vec![]).unwrap();
        assert!(!m.note_fix("M1", "v3", "") && m.outbox.is_empty());
        // notes longer than a note holds are cut, the note says so, and the instruction that ends it is kept
        let mut long = demo(); long.submit().unwrap(); long.approve().unwrap(); for id in ["s1", "bom", "s2"] { run(&mut long, id) }
        long.validated("M1", vec!["erc_zero".into()]).unwrap(); assert!(long.note_fix("M1", "v1", &"y".repeat(NOTE_MAX * 2)));
        let t = &long.outbox[0].text; assert!(t.chars().count() <= NOTE_MAX && t.contains("Backplane cut the notes here") && t.ends_with("Do not make the fixes yourself."), "{}", t.chars().count());
    }
    fn ran(name: &str, result: &str) -> Ran { Ran { name: name.into(), how: "kicad_edit run_erc".into(), result: result.into(), evidence: "0 errors".into() } }
    #[test] fn a_report_needs_a_summary_and_a_writer_needs_a_check() {
        let good = Report { summary: "Drew the rail.".into(), checks: vec![ran("erc", "pass")], ..Default::default() };
        assert_eq!(good.check(true), Ok(()));
        assert_eq!(Report { summary: "  ".into(), ..good.clone() }.check(true).unwrap_err(), "a report needs `summary`: what you did, in a few sentences");
        let bare = Report { summary: "Read the board.".into(), ..Default::default() };
        assert_eq!(bare.check(true).unwrap_err(), "a report needs at least one check you ran: {name, how, result, evidence}"); assert_eq!(bare.check(false), Ok(()), "a read-only task may have run none");
        assert_eq!(Report { checks: vec![ran("erc", "ok")], ..good.clone() }.check(true).unwrap_err(), "check erc: result must be pass, fail or not_run");
        assert!(Report { checks: vec![ran(" ", "pass")], ..good.clone() }.check(false).unwrap_err().contains("a check has no name"));
        for r in RESULTS { assert_eq!(Report { checks: vec![ran("erc", r)], ..good.clone() }.check(true), Ok(()), "{r}") }
        // every limit says what it is and what to do about it
        let bad = |f: &dyn Fn(&mut Report)| { let mut r = good.clone(); f(&mut r); r.check(true).unwrap_err() };
        assert!(bad(&|r| r.summary = "x".repeat(REPORT_SUMMARY + 1)).contains("the summary is too long (2001 characters, at most 2000)"));
        assert!(bad(&|r| r.checks = vec![ran("erc", "pass"); REPORT_CHECKS + 1]).contains("at most 12 checks (13 given)"));
        assert!(bad(&|r| r.values = (0..=REPORT_VALUES).map(|i| (format!("k{i}"), "v".to_string())).collect()).contains("at most 24 values (25 given)"));
        assert!(bad(&|r| r.issues = vec!["open".into(); REPORT_ISSUES + 1]).contains("at most 6 open issues (7 given)"));
        assert!(bad(&|r| r.issues = vec!["short".into(), "y".repeat(REPORT_ISSUE + 1)]).contains("issue 2 is too long (241 characters, at most 240)"));
        let long = bad(&|r| r.checks[0].evidence = "e".repeat(REPORT_MAX));
        assert!(long.starts_with("the report is too long (") && long.ends_with(" characters, at most 6000): shorten the evidence"), "{long}");
        let full = Report { summary: "x".repeat(REPORT_SUMMARY), issues: vec!["y".repeat(REPORT_ISSUE); REPORT_ISSUES], ..good.clone() }; assert_eq!(full.check(true), Ok(()), "at a limit is within it");
    }
    #[test] fn a_report_is_read_from_what_the_agent_gave() {
        let r = Report::from_args(&serde_json::json!({"summary":" Measured the outline. ","checks":[{"name":" outline ","how":"measured it","result":"Not run","evidence":7}, "erc"],
            "values":{"width_mm":40,"height_mm":"30.0 ","ratio":1.5,"none":null," ":"x"},"issues":[" The holes are not placed. ", "", 3],"files":"board.kicad_pcb"}));
        assert_eq!(r.summary, "Measured the outline.");
        assert_eq!(r.checks, [Ran { name: "outline".into(), how: "measured it".into(), result: "not_run".into(), evidence: "7".into() }, Ran { name: "erc".into(), ..Default::default() }]);
        assert_eq!(r.values.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>(), ["height_mm=30.0", "ratio=1.5", "width_mm=40"], "a number is kept as its text, and nothing is kept for no name or no value");
        assert_eq!((r.issues.clone(), r.files.clone()), (vec!["The holes are not placed.".to_string(), "3".to_string()], vec!["board.kicad_pcb".to_string()]));
        assert_eq!(r.check(true).unwrap_err(), "check erc: result must be pass, fail or not_run", "a check given as a bare name says what it lacks");
        assert_eq!(Report::from_args(&serde_json::json!({"checks":{"name":"erc","result":"pass"}})).checks, [Ran { name: "erc".into(), result: "pass".into(), ..Default::default() }], "one check given without its list is still that check");
        // nothing given is an empty report, which `check` refuses; and a report is kept as JSON and reads back the same
        assert_eq!(Report::from_args(&serde_json::json!({"checks":"all of them","values":[1],"issues":{"a":1}})), Report::default()); assert_eq!(Report::from_args(&Value::Null), Report::default());
        assert!(Report::default().check(false).is_err());
        let text = serde_json::to_string(&r).unwrap(); assert_eq!(serde_json::from_str::<Report>(&text).unwrap(), r);
        assert_eq!(serde_json::from_str::<Report>(r#"{"summary":"s"}"#).unwrap(), Report { summary: "s".into(), ..Default::default() });
    }
    #[test] fn a_report_replaces_the_first_while_the_task_runs_and_is_refused_after() {
        let mut m = demo(); m.submit().unwrap(); m.approve().unwrap();
        assert_eq!(m.reported("s1", vec![]).unwrap_err(), "task s1 is not at work"); assert_eq!(m.reported("nope", vec![]).unwrap_err(), "no task nope");
        m.started("s1", "t1").unwrap(); let before = m.next();
        m.reported("s1", vec!["C4 has no footprint".into(), "R2 is a guess".into()]).unwrap();
        assert!(m.task("s1").unwrap().reported && m.task("s1").unwrap().issues.len() == 2); assert_eq!(issue_id("s1", 2), "s1#2");
        m.reported("s1", vec!["R2 is a guess".into()]).unwrap(); assert_eq!(m.task("s1").unwrap().issues, ["R2 is a guess"], "the second report replaces the first");
        assert_eq!(m.next(), before, "a report starts nothing and passes nothing");
        // paused, a task at work still reports, as it still ends; ended, its result stands
        m.pause("you paused it").unwrap(); m.reported("s1", vec![]).unwrap(); assert!(m.task("s1").unwrap().reported && m.task("s1").unwrap().issues.is_empty()); m.resume().unwrap();
        m.ended("s1", true, 5).unwrap(); assert_eq!(m.reported("s1", vec!["late".into()]).unwrap_err(), "task s1 has already ended"); assert!(m.task("s1").unwrap().reported && m.task("s1").unwrap().issues.is_empty());
        // a failed run's report is not the next run's
        m.started("bom", "t2").unwrap(); m.reported("bom", vec!["no stock".into()]).unwrap(); m.ended("bom", false, 1).unwrap();
        assert_eq!(m.reported("bom", vec![]).unwrap_err(), "task bom has already ended"); m.retry("bom").unwrap();
        assert!(!m.task("bom").unwrap().reported && m.task("bom").unwrap().issues.is_empty());
        // a fix task has reported nothing, whatever its JSON said; and a task kept before reports existed reads back
        let mut f = demo(); f.submit().unwrap(); f.approve().unwrap(); for id in ["s1", "bom", "s2"] { run(&mut f, id) } f.validated("M1", vec!["erc_zero".into()]).unwrap();
        f.add_fix("M1", vec![Task { reported: true, issues: vec!["x".into()], ..task("f1", "schematic", &[], &[], &[]) }]).unwrap();
        assert!(!f.task("f1").unwrap().reported && f.task("f1").unwrap().issues.is_empty());
        let old: Task = serde_json::from_str(r#"{"id":"a","role":"r"}"#).unwrap(); assert!(!old.reported && old.issues.is_empty());
    }
    /// a milestone planned in rounds with a first round of two tasks (a sheet and a table: two documents), then one that begins with
    /// nothing planned and answers for the DRC
    fn rounds() -> Mission {
        let mut m = Mission { id: "m1".into(), thread: "t0".into(), parallel: 2, ..Default::default() };
        m.roles.insert("schematic".into(), role(false)); m.roles.insert("layout".into(), role(false)); m.roles.insert(VALIDATOR.into(), role(true));
        m.lock(CONTRACT).unwrap();
        m.milestones = vec![
            Milestone { id: "M1".into(), open: true, gates: vec![VALIDATOR.into()], tasks: vec![task("a1", "schematic", &["a.kicad_sch"], &["VAL-SCH-001"], &[]), task("a2", "schematic", &["mcu-pins.csv"], &[], &[])], ..Default::default() },
            Milestone { id: "M2".into(), open: true, gates: vec!["drc_zero".into(), VALIDATOR.into()], covers: vec!["VAL-DRC-001".into()], ..Default::default() }];
        m
    }
    fn go(m: &mut Mission) { m.submit().unwrap(); m.approve().unwrap() }
    fn answering(id: &str, answers: &[&str]) -> Task { Task { answers: answers.iter().map(|a| a.to_string()).collect(), ..task(id, "schematic", &[], &[], &[]) } }
    fn dismiss(issue: &str, why: &str) -> Dismissal { Dismissal { issue: issue.into(), why: why.into() } }

    #[test] fn a_round_ends_in_plan_not_validation() {
        let mut m = rounds(); assert_eq!(m.check_plan(), Ok(())); go(&mut m);
        assert_eq!(m.next(), Next::Dispatch(vec!["a1".into(), "a2".into()]));
        run(&mut m, "a1"); m.started("a2", "t-a2").unwrap(); assert_eq!(m.next(), Next::Wait); m.ended("a2", true, 1).unwrap();
        assert_eq!(m.next(), Next::Plan("M1".into()), "the round's tasks are done: the orchestrator plans, nothing is validated");
        assert!(m.validating("M1", "v1").is_err() && m.milestones[0].validator.is_empty(), "no validator before it is closed");
        assert_eq!(m.validated("M1", vec![]).unwrap_err(), "milestone M1 is planned in rounds and is not closed yet (mission_close)"); assert!(!m.milestones[0].passed && m.at == 0);
        // the next round: its tasks carry the round, the plan's rules hold for them, and they may need a task of an earlier round
        m.add_round("M1", vec![task("b1", "schematic", &["a.kicad_sch"], &[], &["a1"])]).unwrap();
        let b1 = m.task("b1").unwrap(); assert_eq!((m.milestones[0].wave, b1.wave, b1.round, b1.state), (1, 1, 0, TaskState::Pending));
        assert_eq!(m.next(), Next::Dispatch(vec!["b1".into()])); run(&mut m, "b1"); assert_eq!(m.next(), Next::Plan("M1".into()));
        // closed, it is validated as any milestone is, and the next one begins
        m.close("M1", vec![]).unwrap(); assert!(m.milestones[0].closing && !m.milestones[0].passed); assert_eq!(m.next(), Next::Validate("M1".into()));
        m.validating("M1", "v1").unwrap(); assert_eq!(m.next(), Next::Wait); m.validated("M1", vec![]).unwrap();
        assert!(m.milestones[0].passed && m.at == 1); assert_eq!(m.next(), Next::Plan("M2".into()), "nothing is planned for the next milestone: its orchestrator plans it now");
        // an agent's plan says `rounds`; it is kept as `open`, and a milestone kept before rounds existed is not planned in rounds
        let x: Milestone = serde_json::from_str(r#"{"id":"M9","rounds":true,"covers":["VAL-SCH-001"]}"#).unwrap(); assert!(x.open && x.covers == ["VAL-SCH-001"] && x.wave == 0 && !x.closing);
        let text = serde_json::to_string(&m).unwrap(); assert!(text.contains("\"open\":true") && text.contains("\"wave\":1") && text.contains("\"closing\":true"), "{text}"); assert_eq!(serde_json::from_str::<Mission>(&text).unwrap(), m);
        let old: Milestone = serde_json::from_str(r#"{"id":"M1","tasks":[{"id":"a","role":"r"}]}"#).unwrap(); assert!(!old.open && old.covers.is_empty() && old.dismissed.is_empty() && old.tasks[0].wave == 0 && old.tasks[0].answers.is_empty());
    }
    #[test] fn a_round_is_refused_while_tasks_are_at_work_and_after_closing() {
        let extra = || vec![task("b1", "schematic", &[], &[], &[])];
        let mut m = rounds(); m.submit().unwrap(); assert_eq!(m.add_round("M1", extra()).unwrap_err(), "the mission is not running (awaiting)"); m.approve().unwrap();
        assert_eq!(m.add_round("M2", extra()).unwrap_err(), "milestone M2 is not the one at work (M1)"); assert_eq!(m.close("M2", vec![]).unwrap_err(), "milestone M2 is not the one at work (M1)");
        // not before the round's tasks have started, not while one is at work, and not over a failed one
        assert_eq!(m.add_round("M1", extra()).unwrap_err(), "round 1 of M1 is still at work: wait for Backplane's note");
        m.started("a1", "t-a1").unwrap(); m.started("a2", "t-a2").unwrap();
        assert_eq!(m.add_round("M1", extra()).unwrap_err(), "round 1 of M1 is still at work: wait for Backplane's note"); assert_eq!(m.close("M1", vec![]).unwrap_err(), "round 1 of M1 is still at work: wait for Backplane's note");
        m.ended("a1", true, 1).unwrap(); m.ended("a2", false, 1).unwrap();
        assert_eq!(m.add_round("M1", extra()).unwrap_err(), "milestone M1 waits for the person: task a2 failed"); assert_eq!(m.close("M1", vec![]).unwrap_err(), "milestone M1 waits for the person: task a2 failed");
        m.retry("a2").unwrap(); run(&mut m, "a2"); assert_eq!(m.next(), Next::Plan("M1".into()));
        // a round needs tasks, and the plan's rules hold for them: a refused round changes nothing
        assert_eq!(m.add_round("M1", vec![]).unwrap_err(), "a round needs at least one task");
        assert!(m.add_round("M1", vec![task("b1", "nobody", &[], &[], &[])]).unwrap_err().contains("unknown role"));
        assert_eq!(m.add_round("M1", vec![task("a1", "schematic", &[], &[], &[])]).unwrap_err(), "two tasks are named a1");
        assert!(m.add_round("M1", vec![task("b1", "schematic", &[], &[], &["l9"])]).unwrap_err().contains("needs l9"));
        assert!(m.milestones[0].tasks.len() == 2 && m.milestones[0].wave == 0 && m.next() == Next::Plan("M1".into()), "nothing changed");
        // paused, nothing is planned; closed, it takes no more rounds and is not closed twice
        m.pause("you paused it").unwrap(); assert_eq!(m.add_round("M1", extra()).unwrap_err(), "the mission is not running (paused)"); assert_eq!(m.close("M1", vec![]).unwrap_err(), "the mission is not running (paused)"); m.resume().unwrap();
        m.close("M1", vec![]).unwrap();
        let closed = "milestone M1 is closing: it is being validated (a closed milestone takes only fix tasks, mission_fix)";
        assert_eq!(m.add_round("M1", extra()).unwrap_err(), closed); assert_eq!(m.close("M1", vec![]).unwrap_err(), closed);
        // a milestone that is not planned in rounds takes none, and is never closed by its orchestrator
        let mut d = demo(); go(&mut d); assert_eq!(d.add_round("M1", extra()).unwrap_err(), "milestone M1 is not planned in rounds"); assert_eq!(d.close("M1", vec![]).unwrap_err(), "milestone M1 is not planned in rounds");
    }
    #[test] fn the_rounds_of_a_milestone_are_bounded() {
        assert_eq!((Mission::default().waves(), MAX_WAVES), (12, 12));
        let mut m = rounds(); m.max_waves = 2; assert_eq!(m.waves(), 2); go(&mut m); run(&mut m, "a1"); run(&mut m, "a2");
        m.add_round("M1", vec![task("b1", "schematic", &[], &[], &[])]).unwrap(); run(&mut m, "b1"); assert_eq!(m.milestones[0].rounds_had(), 2);
        assert_eq!(m.add_round("M1", vec![task("c1", "schematic", &[], &[], &[])]).unwrap_err(), "milestone M1 has had 2 rounds, the most this mission allows: close it (mission_close) or pause for the person");
        assert!(m.task("c1").is_none() && m.milestones[0].wave == 1); m.close("M1", vec![]).unwrap(); assert_eq!(m.next(), Next::Validate("M1".into()));
        let mut one = rounds(); one.max_waves = 1; go(&mut one); run(&mut one, "a1"); run(&mut one, "a2");
        assert!(one.add_round("M1", vec![task("b1", "schematic", &[], &[], &[])]).unwrap_err().starts_with("milestone M1 has had 1 round, the most this mission allows"));
    }
    #[test] fn closing_needs_every_issue_of_every_round_answered_or_dismissed() {
        let mut m = rounds(); go(&mut m);
        m.started("a1", "t-a1").unwrap(); m.reported("a1", vec!["C4 has no footprint".into(), "R2 is a guess".into()]).unwrap(); m.ended("a1", true, 1).unwrap(); run(&mut m, "a2");
        assert_eq!(m.unanswered("M1"), ["a1#1", "a1#2"]); assert!(m.unanswered("M2").is_empty() && m.unanswered("nope").is_empty());
        assert_eq!(m.close("M1", vec![]).unwrap_err(), "milestone M1 cannot close: unanswered issues a1#1, a1#2. Plan a task that answers them (mission_round, answers) or dismiss each with a reason (mission_close, dismiss)");
        // a later round that does not name them answers nothing: the issues of round 1 still count after round 2
        m.add_round("M1", vec![task("b1", "schematic", &[], &[], &[])]).unwrap(); run(&mut m, "b1");
        assert!(m.close("M1", vec![]).unwrap_err().contains("unanswered issues a1#1, a1#2."), "an issue is not forgotten with its round");
        // an answer names an issue a report of this milestone raised
        assert!(m.add_round("M1", vec![answering("c1", &["a1#3"])]).unwrap_err().starts_with("task c1 answers a1#3, which no report raised"));
        assert!(m.add_round("M1", vec![answering("c1", &["a2#1"])]).unwrap_err().starts_with("task c1 answers a2#1, which no report raised"));
        assert!(m.add_round("M1", vec![answering("c1", &["C4 has no footprint"])]).unwrap_err().starts_with("task c1 answers C4 has no footprint, which no report raised"));
        // planned, it is not answered yet; done, it is
        m.add_round("M1", vec![answering("c1", &[" a1#1 "])]).unwrap(); assert_eq!(m.task("c1").unwrap().answers, ["a1#1"]);
        assert_eq!(m.unanswered("M1"), ["a1#1", "a1#2"], "a task that is not done has answered nothing"); run(&mut m, "c1"); assert_eq!(m.unanswered("M1"), ["a1#2"]);
        // a task of the issue's own round answers nothing, whatever it names
        let mut same = m.clone(); same.milestones[0].tasks[1].answers = vec!["a1#2".into()]; assert_eq!(same.unanswered("M1"), ["a1#2"]);
        // a dismissal names a raised issue and says why; a refused close keeps none of its dismissals
        assert_eq!(m.close("M1", vec![dismiss("a1#2", "  ")]).unwrap_err(), "dismissing a1#2 needs a reason (why): the validator reads it and judges it");
        assert!(m.close("M1", vec![dismiss("a9#1", "It is fine.")]).unwrap_err().starts_with("a9#1 is not an issue a report of milestone M1 raised"));
        let mut two = m.clone(); two.milestones[0].tasks[3].issues = vec!["The net is unnamed".into()];
        let e = two.close("M1", vec![dismiss("a1#2", "The value is in the datasheet.")]).unwrap_err();
        assert!(e.contains("unanswered issues c1#1.") && e.ends_with("Nothing was dismissed by this call: name every dismissal again when you close"), "{e}"); assert!(two.milestones[0].dismissed.is_empty() && !two.milestones[0].closing);
        m.close("M1", vec![dismiss(" a1#2 ", " The value is in the datasheet. "), dismiss("a1#1", "Answered by c1 as well.")]).unwrap();
        assert_eq!(m.milestones[0].dismissed, [dismiss("a1#2", "The value is in the datasheet."), dismiss("a1#1", "Answered by c1 as well.")]);
        assert!(m.milestones[0].closing && m.unanswered("M1").is_empty()); assert_eq!(m.next(), Next::Validate("M1".into()));
    }
    #[test] fn covers_count_as_coverage_and_need_the_validator_gate() {
        assert_eq!(rounds().check_plan(), Ok(()), "VAL-DRC-001 is no task's: the milestone that begins empty answers for it");
        let bad = |f: &dyn Fn(&mut Mission)| { let mut m = rounds(); f(&mut m); m.check_plan().unwrap_err() };
        assert_eq!(bad(&|m| m.milestones[1].covers.clear()), "milestone M2 begins with no task: name the assertions it answers for (covers)");
        assert_eq!(bad(&|m| m.milestones[1].gates = vec!["drc_zero".into()]), "milestone M2 covers assertions but has no validator gate");
        assert_eq!(bad(&|m| m.milestones[0].gates = vec!["erc_zero".into()]), "milestone M1 is planned in rounds but has no validator gate: its rounds and any issue you dismiss are the validator's to judge", "a dismissal nobody reads would pass on the orchestrator's word");
        assert_eq!(bad(&|m| m.milestones[1].covers = vec!["VAL-ZZ-9".into()]), "milestone M2 covers VAL-ZZ-9, which is not in the contract");
        assert_eq!(bad(&|m| m.milestones[1].open = false), "milestone M2 has no task", "only a milestone planned in rounds may begin empty");
        assert_eq!(bad(&|m| m.milestones[0].tasks.clear()), "milestone M1 has no task: the first milestone needs its first round of tasks");
        assert_eq!(bad(&|m| { m.milestones[1].covers.clear(); m.milestones[1].tasks = vec![task("l1", "layout", &[], &[], &[])] }), "no task covers VAL-DRC-001");
        assert!(bad(&|m| m.milestones[0].tasks[1].answers = vec!["a1#1".into()]).starts_with("task a2 answers a1#1, which no report raised"), "nothing is reported before the plan runs");
        // a milestone that is planned whole may answer for an assertion too, with the validator
        let mut d = demo(); d.milestones[1].tasks[0].asserts.clear(); d.milestones[1].covers = vec!["VAL-DRC-001".into()];
        assert_eq!(d.check_plan().unwrap_err(), "milestone M2 covers assertions but has no validator gate"); d.milestones[1].gates.push(VALIDATOR.into()); assert_eq!(d.check_plan(), Ok(()));
    }
    #[test] fn a_milestone_may_begin_with_nothing_planned() {
        let mut m = rounds(); go(&mut m); run(&mut m, "a1"); run(&mut m, "a2"); m.close("M1", vec![]).unwrap(); m.validated("M1", vec![]).unwrap();
        assert_eq!((m.at, m.next(), m.milestones[1].rounds_had(), plan_key(&m.milestones[1])), (1, Next::Plan("M2".into()), 0, "plan-M2-start".to_string()));
        assert_eq!(m.close("M2", vec![]).unwrap_err(), "milestone M2 has no task yet: plan its first round (mission_round)"); assert!(!m.milestones[1].closing);
        assert!(m.validating("M2", "v").is_err() && m.validated("M2", vec![]).is_err(), "and nothing of it is validated");
        // its first round is round 1, planned from what was delivered before it
        m.add_round("M2", vec![task("l1", "layout", &["board.kicad_pcb"], &[], &["a1"])]).unwrap();
        assert_eq!((m.milestones[1].wave, m.task("l1").unwrap().wave, m.milestones[1].rounds_had(), plan_key(&m.milestones[1])), (0, 0, 1, "plan-M2-w0".to_string()));
        assert_eq!(m.next(), Next::Dispatch(vec!["l1".into()])); run(&mut m, "l1"); assert_eq!(m.next(), Next::Plan("M2".into()));
        m.add_round("M2", vec![task("l2", "layout", &[], &[], &[])]).unwrap(); assert_eq!((m.milestones[1].wave, m.task("l2").unwrap().wave), (1, 1)); run(&mut m, "l2");
        m.close("M2", vec![]).unwrap(); m.validated("M2", vec![]).unwrap(); assert_eq!((m.state, m.next()), (State::Done, Next::Done));
    }
    #[test] fn a_fix_round_of_a_closed_milestone_goes_back_to_validation() {
        let mut m = rounds(); go(&mut m); run(&mut m, "a1"); run(&mut m, "a2"); m.add_round("M1", vec![task("b1", "schematic", &[], &[], &[])]).unwrap(); run(&mut m, "b1");
        assert!(m.add_fix("M1", vec![task("f0", "schematic", &[], &[], &[])]).unwrap_err().contains("is not waiting for fix tasks"), "between rounds there is nothing to fix");
        m.close("M1", vec![]).unwrap(); m.validating("M1", "v1").unwrap(); m.validated("M1", vec!["VAL-SCH-001".into()]).unwrap();
        assert_eq!(m.next(), Next::Fix("M1".into(), vec!["VAL-SCH-001".into()])); assert!(m.milestones[0].closing, "it stays closed");
        assert!(m.add_round("M1", vec![task("c1", "schematic", &[], &[], &[])]).unwrap_err().starts_with("milestone M1 is closing"), "a closed milestone is fixed, not planned again");
        m.add_fix("M1", vec![task("f1", "schematic", &[], &["VAL-SCH-001"], &[])]).unwrap();
        let f1 = m.task("f1").unwrap(); assert_eq!((f1.round, f1.wave, m.milestones[0].wave), (1, 1, 1), "a fix task has the round its milestone closed at");
        assert_eq!(m.next(), Next::Dispatch(vec!["f1".into()])); run(&mut m, "f1");
        assert_eq!(m.next(), Next::Validate("M1".into()), "fixed, it is validated again: no round is planned");
        m.validated("M1", vec![]).unwrap(); assert!(m.milestones[0].passed && m.milestones[0].closing && m.at == 1);
    }
    #[test] fn an_old_plan_without_open_milestones_never_returns_plan() {
        let mut m = demo(); go(&mut m); let mut steps = vec![];
        loop {
            let n = m.next(); assert!(!matches!(n, Next::Plan(_)), "{n:?}"); assert!(m.plan_tasks().is_none() && !m.note_plan(&[], "") && m.outbox.is_empty());
            match n { Next::Dispatch(ids) => for id in ids { steps.push(id.clone()); run(&mut m, &id) }, Next::Validate(x) => { steps.push(x.clone()); m.validated(&x, vec![]).unwrap() } Next::Done => break, other => panic!("{other:?}") }
        }
        assert_eq!(steps, ["s1", "bom", "s2", "M1", "l1", "M2"], "exactly as before rounds existed"); assert_eq!(m.state, State::Done);
        assert!(m.milestones.iter().all(|x| !x.open && !x.closing && x.wave == 0 && x.tasks.iter().all(|t| t.wave == 0)));
    }
    #[test] fn the_end_of_a_round_owes_the_orchestrator_one_note() {
        let mut m = rounds(); go(&mut m); m.started("a1", "t-a1").unwrap(); assert!(m.plan_tasks().is_none() && !m.note_plan(&[], ""), "not while the round is at work");
        m.reported("a1", vec!["C4 has no footprint".into()]).unwrap(); m.ended("a1", true, 1).unwrap(); run(&mut m, "a2");
        assert_eq!(m.plan_tasks(), Some(vec!["a1".to_string(), "a2".to_string()]), "the note carries the word of the round's tasks");
        let said: Vec<Said> = vec![("a1".into(), Some(Report { summary: "Drew the rail.".into(), issues: vec!["C4 has no footprint".into()], ..Default::default() }), "re: the rail".into()), ("a2".into(), None, "drew the MCU".into())];
        assert!(m.note_plan(&said, "") && !m.note_plan(&said, "") && m.plan_tasks().is_none(), "one note for the round"); let n = m.outbox[0].clone();
        assert_eq!((n.key.as_str(), n.to.as_str(), n.msg()), ("plan-M1-w0", "", "t:t-a2:mi-plan-M1-w0".to_string()), "from the thread of the round's last task, to the orchestrator");
        assert!(n.text.starts_with("[Backplane mission m1] Round 1 of milestone M1 has ended: 2 tasks done.\n\n--- a1 ---\nDrew the rail.\n\nStill open:\n- a1#1: C4 has no footprint\n\n--- a2 ---\nNo report. Its last message: drew the MCU\n\nOpen issues not yet answered:\n- a1#1: C4 has no footprint\nNow either plan the next round (mission_round"), "{}", n.text);
        // the round is planned: its note has nothing left to say, delivered or not; the next round owes its own
        m.add_round("M1", vec![answering("b1", &["a1#1"])]).unwrap(); assert!(m.outbox.is_empty() && m.noted("plan-M1-w0") && m.plan_tasks().is_none());
        run(&mut m, "b1"); assert_eq!(m.plan_tasks(), Some(vec!["b1".to_string()]));
        // paused, nothing is owed; resumed, it is
        m.pause("you paused it").unwrap(); assert!(m.plan_tasks().is_none() && !m.note_plan(&[], "")); m.resume().unwrap();
        assert!(m.note_plan(&[("b1".into(), None, String::new())], "")); let n = m.outbox[0].clone(); assert_eq!(n.msg(), "t:t-b1:mi-plan-M1-w1");
        assert!(n.text.contains("Round 2 of milestone M1 has ended: 1 task done.\n\n--- b1 ---\nNo report, and no last message.\n\nOpen issues not yet answered: none.\nNow either") && n.text.ends_with("The next round would be round 3 of at most 12."), "{}", n.text);
        // closed, that note is answered too; validated, the milestone that begins empty owes its own, with what the one before it delivered
        m.close("M1", vec![]).unwrap(); assert!(m.outbox.is_empty() && m.noted("plan-M1-w1") && m.plan_tasks().is_none(), "a closed milestone asks for no round");
        m.validated("M1", vec![]).unwrap(); assert_eq!(m.plan_tasks(), Some(vec!["a1".to_string(), "a2".to_string(), "b1".to_string()]));
        assert!(m.note_plan(&said, "") && !m.note_plan(&said, "")); let n = m.outbox[0].clone();
        assert_eq!((n.key.as_str(), n.msg()), ("plan-M2-start", "t:t-b1:mi-plan-M2-start".to_string()), "from the last task of the milestone before it");
        assert!(n.text.starts_with("[Backplane mission m1] Milestone M2 begins: nothing is planned for it yet. It answers for VAL-DRC-001.\n\nWhat milestone M1 delivered:\n- a1 (done): Drew the rail.\n- a2 (done): no report; its last message: drew the MCU\n- b1 (done): no report\n\nNow plan its first round (mission_round"), "{}", n.text);
        m.add_round("M2", vec![task("l1", "layout", &[], &[], &[])]).unwrap(); assert!(m.outbox.is_empty() && m.noted("plan-M2-start"));
        run(&mut m, "l1"); assert!(m.note_plan(&[], "")); assert_eq!(m.outbox[0].key, "plan-M2-w0");
    }
    #[test] fn idle_lists_running_tasks_without_a_turn() {
        let mut m = demo(); go(&mut m); assert!(m.idle(&|_| false).is_empty(), "nothing is at work yet");
        m.started("s1", "t-s1").unwrap(); m.started("bom", "t-bom").unwrap();
        assert_eq!(m.idle(&|_| false), ["s1", "bom"]); assert_eq!(m.idle(&|t| t == "t-s1"), ["bom"], "a thread with a turn at work is not idle"); assert!(m.idle(&|_| true).is_empty());
        // paused, what was at work still is; a task that has ended, one that waits and one that never had a thread are not listed
        m.pause("you paused it").unwrap(); assert_eq!(m.idle(&|_| false), ["s1", "bom"]); m.resume().unwrap();
        m.ended("bom", true, 1).unwrap(); assert_eq!(m.idle(&|_| false), ["s1"]);
        m.ended("s1", false, 1).unwrap(); assert!(m.idle(&|_| false).is_empty());
        m.retry("s1").unwrap(); assert!(m.idle(&|_| false).is_empty()); m.started("s1", "").unwrap(); assert!(m.idle(&|_| false).is_empty(), "no thread, nothing to look at");
    }
    #[test] fn a_mission_waits_on_its_orchestrator_once_its_note_was_delivered() {
        let key = |k: &str| Some(k.to_string());
        let mut m = rounds(); assert_eq!(m.waits_on_orchestrator(), None, "not approved"); go(&mut m); assert_eq!(m.waits_on_orchestrator(), None, "its tasks are to start");
        run(&mut m, "a1"); m.started("a2", "t-a2").unwrap(); assert_eq!(m.waits_on_orchestrator(), None, "a task is at work"); m.ended("a2", true, 1).unwrap();
        // the round has ended: while its note is still owed the note's own tries are in charge; delivered, the mission waits on its orchestrator
        assert!(m.note_plan(&[], "")); assert_eq!((m.next(), m.waits_on_orchestrator()), (Next::Plan("M1".into()), None), "the note is still owed");
        m.delivered("plan-M1-w0"); assert_eq!(m.waits_on_orchestrator(), key("plan-M1-w0"));
        m.pause("you paused it").unwrap(); assert_eq!(m.waits_on_orchestrator(), None, "a paused mission waits for the person"); m.resume().unwrap(); assert_eq!(m.waits_on_orchestrator(), key("plan-M1-w0"));
        // planned, it waits on its tasks; the next round's end is a note of its own
        m.add_round("M1", vec![task("b1", "schematic", &[], &[], &[])]).unwrap(); assert_eq!(m.waits_on_orchestrator(), None); run(&mut m, "b1");
        assert!(m.note_plan(&[], "")); assert_eq!(m.waits_on_orchestrator(), None); m.delivered("plan-M1-w1"); assert_eq!(m.waits_on_orchestrator(), key("plan-M1-w1"));
        // closed, it waits on Backplane's checks and then on its validator, not on its orchestrator
        m.close("M1", vec![]).unwrap(); assert_eq!((m.next(), m.waits_on_orchestrator()), (Next::Validate("M1".into()), None));
        m.validating("M1", "v1").unwrap(); assert_eq!((m.next(), m.waits_on_orchestrator()), (Next::Wait, None));
        // a failed validation: the fix note, owed and then delivered; the fixes planned, nothing is owed
        m.validated("M1", vec!["VAL-SCH-001".into()]).unwrap(); assert!(m.note_fix("M1", "v1", "The cap is missing."));
        assert_eq!((m.next(), m.waits_on_orchestrator()), (Next::Fix("M1".into(), vec!["VAL-SCH-001".into()]), None), "the fix note is still owed");
        m.delivered("M1-r1"); assert_eq!(m.waits_on_orchestrator(), key("M1-r1"));
        m.add_fix("M1", vec![task("f1", "schematic", &[], &[], &[])]).unwrap(); assert_eq!(m.waits_on_orchestrator(), None); run(&mut m, "f1");
        // the milestone that begins with nothing planned
        m.validated("M1", vec![]).unwrap(); assert!(m.note_plan(&[], "")); assert_eq!(m.waits_on_orchestrator(), None); m.delivered("plan-M2-start"); assert_eq!(m.waits_on_orchestrator(), key("plan-M2-start"));
        // a plan without rounds never waits on its orchestrator between its tasks and its validator
        let mut d = demo(); go(&mut d); for id in ["s1", "bom", "s2"] { run(&mut d, id) }
        assert_eq!((d.next(), d.waits_on_orchestrator()), (Next::Validate("M1".into()), None)); d.validating("M1", "v1").unwrap(); assert_eq!((d.next(), d.waits_on_orchestrator()), (Next::Wait, None));
        // out of fix rounds it pauses, and the person's go sends no note: it waits on its orchestrator all the same
        d.max_rounds = 1; d.validated("M1", vec!["erc_zero".into()]).unwrap(); d.note_fix("M1", "v1", ""); d.delivered("M1-r1"); d.add_fix("M1", vec![task("f1", "schematic", &[], &[], &[])]).unwrap(); run(&mut d, "f1");
        d.validated("M1", vec!["erc_zero".into()]).unwrap(); assert_eq!((d.state, d.waits_on_orchestrator()), (State::Paused, None)); assert!(!d.note_fix("M1", "v2", ""));
        d.resume().unwrap(); assert!(!d.noted("M1-r2")); assert_eq!(d.waits_on_orchestrator(), key("M1-r2"));
    }
    #[test] fn an_unanswered_note_is_reminded_once_and_once_more_after_a_resume() {
        assert_eq!(again_key("plan-M1-w0"), "again-plan-M1-w0"); assert!(is_again("again-M1-r1", "M1-r1") && is_again("again-M1-r1~2", "M1-r1") && !is_again("again-M1-r10", "M1-r1") && !is_again("M1-r1", "M1-r1"));
        let mut m = rounds(); go(&mut m); run(&mut m, "a1"); run(&mut m, "a2"); assert!(m.note_plan(&[], ""));
        assert!(!m.note_again("plan-M1-w0"), "the note itself is still owed"); m.delivered("plan-M1-w0");
        assert!(!m.note_again("plan-M1-w1") && !m.note_again("M1-r1") && m.outbox.is_empty(), "only the note it waits on");
        assert!(m.note_again("plan-M1-w0") && !m.note_again("plan-M1-w0"), "one reminder"); let n = m.outbox[0].clone();
        assert_eq!((n.key.as_str(), n.to.as_str(), n.from.as_str(), n.msg()), ("again-plan-M1-w0", "", "t-a2", "t:t-a2:mi-again-plan-M1-w0".to_string()), "from the thread its note came from, to the orchestrator");
        assert_eq!(n.text, brief::again_note(&m, "plan-M1-w0")); assert!(n.text.starts_with("[Backplane mission m1] Reminder: round 1 of milestone M1 has ended and nothing was planned after it. Call mission_round now"), "{}", n.text);
        // while the reminder is owed its own tries are in charge; delivered, the mission waits again, and is not reminded twice
        assert_eq!(m.waits_on_orchestrator(), None); m.delivered("again-plan-M1-w0"); assert_eq!(m.waits_on_orchestrator(), Some("plan-M1-w0".to_string()));
        assert!(m.noted(&m.again("plan-M1-w0")) && !m.note_again("plan-M1-w0") && m.outbox.is_empty(), "exactly one reminder per owed note");
        // the mission paused over it and went on: it may be reminded once more, by a note of its own (a new key, so a new marker and message id)
        m.pause("the orchestrator did not answer: round 2 of milestone M1 is not planned").unwrap(); assert!(!m.note_again("plan-M1-w0"), "not while it is paused"); m.resume().unwrap();
        assert_eq!((m.resumed, m.again("plan-M1-w0")), (1, "again-plan-M1-w0~1".to_string())); assert!(!m.noted(&m.again("plan-M1-w0")));
        assert!(m.note_again("plan-M1-w0") && !m.note_again("plan-M1-w0")); assert_eq!(m.outbox[0].msg(), "t:t-a2:mi-again-plan-M1-w0~1");
        // a reminder of an earlier time that still waits counts too: paused and resumed again, no second one is queued beside it
        m.pause("you paused it").unwrap(); m.resume().unwrap(); assert_eq!(m.again("plan-M1-w0"), "again-plan-M1-w0~2"); assert!(m.waits_on_orchestrator().is_none() && !m.note_again("plan-M1-w0") && m.outbox.len() == 1);
        // answered: the reminder that still waits is not sent late, and only what was delivered is remembered
        m.add_round("M1", vec![task("b1", "schematic", &[], &[], &[])]).unwrap(); assert!(m.outbox.is_empty()); assert_eq!(m.told, ["plan-M1-w0", "again-plan-M1-w0"]);
        // closing answers too, and so do planned fixes; a fix round's reminder comes from the orchestrator's own thread (its validator's is not kept)
        run(&mut m, "b1"); assert!(m.note_plan(&[], "")); m.delivered("plan-M1-w1"); assert!(m.note_again("plan-M1-w1")); assert_eq!(m.outbox[0].from, "t-b1");
        m.close("M1", vec![]).unwrap(); assert!(m.outbox.is_empty() && !m.told.iter().any(|k| k.starts_with("again-plan-M1-w1")));
        m.validated("M1", vec!["VAL-SCH-001".into()]).unwrap(); assert!(m.note_fix("M1", "v1", "The cap is missing.")); m.delivered("M1-r1"); assert!(m.note_again("M1-r1")); let n = m.outbox[0].clone();
        assert_eq!((n.key.as_str(), n.from.as_str(), n.msg()), ("again-M1-r1~2", "t0", "t:t0:mi-again-M1-r1~2".to_string())); assert!(n.text.contains("Call `mission_fix` now"), "{}", n.text);
        m.add_fix("M1", vec![task("f1", "schematic", &[], &[], &[])]).unwrap(); assert!(m.outbox.is_empty() && m.noted("M1-r1") && !m.noted("again-M1-r1~2")); run(&mut m, "f1");
        // a milestone that begins with nothing planned: from the last task of the milestone before it
        m.validated("M1", vec![]).unwrap(); assert!(m.note_plan(&[], "")); m.delivered("plan-M2-start"); assert!(m.note_again("plan-M2-start")); assert_eq!(m.outbox[0].msg(), "t:t-f1:mi-again-plan-M2-start~2");
        // kept as JSON it reads back the same, and a mission kept before this has never gone on after a pause
        let text = serde_json::to_string(&m).unwrap(); assert!(text.contains("\"resumed\":2"), "{text}"); assert_eq!(serde_json::from_str::<Mission>(&text).unwrap(), m);
        let old: Mission = serde_json::from_str(r#"{"id":"m2"}"#).unwrap(); assert_eq!((old.resumed, old.again("k")), (0, "again-k".to_string()));
    }
    #[test] fn the_tick_counts_what_stays_idle_and_starts_again_when_it_does_not() {
        assert_eq!((TICK_S, IDLE_TICKS), (60, 3)); assert!(TICK_S * (IDLE_TICKS as u64) >= NOTE_GAP_S, "a note is tried again before its thread is taken for idle");
        let f = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>(); let mut w = Watch::default();
        assert_eq!(w.tick("mi1", &f(&["task|t1", "note|plan-M1-w0"])), [1, 1]); assert_eq!(w.tick("mi1", &f(&["note|plan-M1-w0", "task|t1"])), [2, 2], "in the order asked");
        assert_eq!(w.tick("mi1", &f(&["task|t1"])), [3]); assert_eq!(w.tick("mi1", &f(&["task|t1", "note|plan-M1-w0"])), [4, 1], "not found on one tick, it starts again");
        // another mission's counts are its own, also when its id begins as this one's does
        assert_eq!(w.tick("mi10", &f(&["task|t1"])), [1]); assert_eq!(w.tick("mi1", &f(&["task|t1"])), [5]); assert_eq!(w.tick("mi10", &f(&["task|t1"])), [2]);
        // acted on, a thing starts again; a mission that is not running is forgotten, alone or with every mission that is not kept
        w.reset("mi1", "task|t1"); assert_eq!(w.tick("mi1", &f(&["task|t1"])), [1]);
        w.forget("mi10"); assert_eq!(w.tick("mi10", &f(&["task|t1"])), [1]);
        w.keep(&f(&["mi10"])); assert_eq!(w.tick("mi1", &f(&["task|t1"])), [1]); assert_eq!(w.tick("mi10", &f(&["task|t1"])), [2]);
        w.keep(&[]); assert_eq!(w.tick("mi10", &f(&["task|t1"])), [1]);
    }
    /// one milestone of these tasks, approved, `parallel` at a time: two roles that write, a read-only analyst, and the validator
    fn one(parallel: usize, tasks: Vec<Task>) -> Mission {
        let mut m = Mission { id: "m1".into(), thread: "t0".into(), parallel, ..Default::default() };
        m.roles.insert("schematic".into(), role(false)); m.roles.insert("layout".into(), role(false)); m.roles.insert("analyst".into(), role(true)); m.roles.insert(VALIDATOR.into(), role(true));
        m.lock(CONTRACT).unwrap();
        m.milestones = vec![Milestone { id: "M1".into(), gates: vec![VALIDATOR.into()], covers: vec!["VAL-SCH-001".into(), "VAL-DRC-001".into()], tasks, ..Default::default() }];
        go(&mut m); m
    }
    fn writes(id: &str, role: &str, files: &[&str]) -> Task { task(id, role, files, &[], &[]) }
    #[test] fn sheets_of_one_folder_are_one_document() {
        assert_eq!([doc_key("Power.kicad_sch"), doc_key("./mcu.kicad_sch"), doc_key("sch\\A.kicad_sch"), doc_key(" sch/sub/b.kicad_sch ")], ["*.kicad_sch", "*.kicad_sch", "sch/*.kicad_sch", "sch/sub/*.kicad_sch"]);
        let mut m = one(4, vec![writes("p", "schematic", &["power.kicad_sch"]), writes("u", "schematic", &["mcu.kicad_sch"]), writes("a", "schematic", &["sch/a.kicad_sch"]), writes("b", "schematic", &["other/b.kicad_sch"])]);
        assert_eq!(m.next(), Next::Dispatch(vec!["p".into()]), "the two sheets of one folder never start together, nor a sheet of a folder below with them: it is written through the root above it");
        m.started("p", "t-p").unwrap(); assert_eq!(m.next(), Next::Wait, "the MCU sheet waits for the task that has the power sheet, whatever room there is");
        m.ended("p", true, 1).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["u".into()])); run(&mut m, "u");
        assert_eq!(m.next(), Next::Dispatch(vec!["a".into(), "b".into()]), "the sheets of two folders side by side are two documents");
        // a folder and one below it are one document, whichever is named first; a folder whose name only begins like another's is not
        let mut deep = one(4, vec![writes("a", "schematic", &["sch/a.kicad_sch"]), writes("c", "schematic", &["sch/sub/c.kicad_sch"]), writes("d", "schematic", &["sch2/d.kicad_sch"]), writes("l", "layout", &["sch/a.kicad_pcb"])]);
        assert_eq!(deep.next(), Next::Dispatch(vec!["a".into(), "d".into(), "l".into()])); assert_eq!(deep.turns(), [["a", "c"]]);
        for id in ["a", "d", "l"] { deep.started(id, &format!("t-{id}")).unwrap() } assert_eq!(deep.next(), Next::Wait);
        deep.ended("a", true, 1).unwrap(); assert_eq!(deep.next(), Next::Dispatch(vec!["c".into()]));
        // a task that names a sheet and a table holds both
        let mut two = one(2, vec![writes("x", "schematic", &["power.kicad_sch", "pins.csv"]), writes("y", "schematic", &["Pins.csv"]), writes("z", "schematic", &["mcu.kicad_sch"])]);
        assert_eq!(two.next(), Next::Dispatch(vec!["x".into()])); run(&mut two, "x"); assert_eq!(two.next(), Next::Dispatch(vec!["y".into(), "z".into()]));
    }
    #[test] fn a_board_and_its_rules_file_are_one_document() {
        assert_eq!([doc_key("Board.kicad_pcb"), doc_key("board.kicad_dru"), doc_key("hw\\board.kicad_dru"), doc_key("other.kicad_pcb")], ["board.kicad_pcb", "board.kicad_pcb", "hw/board.kicad_pcb", "other.kicad_pcb"]);
        assert_eq!([doc_key("lid.sc"), doc_key("mech/Base.SC"), doc_key("bom.csv"), doc_key("Docs\\Notes.md")], ["*.sc", "*.sc", "bom.csv", "docs/notes.md"], "every SolidCraft file is one session; any other file is itself");
        let mut m = one(4, vec![writes("l1", "layout", &["board.kicad_pcb"]), writes("l2", "layout", &["board.kicad_dru"]), writes("l3", "layout", &["other.kicad_pcb"]), writes("c1", "layout", &["lid.sc"]), writes("c2", "layout", &["mech/base.sc"]), writes("s", "schematic", &["board.kicad_sch"])]);
        assert_eq!(m.next(), Next::Dispatch(vec!["l1".into(), "l3".into(), "c1".into(), "s".into()]), "the rules file waits for its board's task and the second part for the first; another board and the schematic do not");
        for id in ["l1", "l3", "c1", "s"] { m.started(id, &format!("t-{id}")).unwrap() }
        m.ended("c1", true, 1).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["c2".into()])); m.started("c2", "t-c2").unwrap();
        assert_eq!(m.next(), Next::Wait); m.ended("l1", true, 1).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["l2".into()]), "the rules file's task starts when the board's has ended");
    }
    #[test] fn a_writer_without_files_runs_alone_among_writers_and_analysts_beside_it() {
        let mut m = one(4, vec![writes("w", "schematic", &[]), writes("s", "schematic", &["a.kicad_sch"]), writes("r1", "analyst", &[]), writes("r2", "analyst", &[]), writes("l", "layout", &["board.kicad_pcb"])]);
        assert_eq!(m.check_plan(), Ok(())); assert_eq!(m.next(), Next::Dispatch(vec!["w".into(), "r1".into(), "r2".into()]), "it names no files, so no other writer starts with it; the analysts do");
        for id in ["w", "r1", "r2"] { m.started(id, &format!("t-{id}")).unwrap() } assert_eq!(m.next(), Next::Wait);
        m.ended("w", true, 1).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["s".into(), "l".into()]), "the writers of two documents go together, beside the analysts still at work");
        // and it waits for every writer at work, while an analyst does not keep it
        let mut m = one(4, vec![writes("s", "schematic", &["a.kicad_sch"]), writes("w", "layout", &[]), writes("r", "analyst", &[])]);
        assert_eq!(m.next(), Next::Dispatch(vec!["s".into(), "r".into()])); m.started("s", "t-s").unwrap(); m.started("r", "t-r").unwrap(); assert_eq!(m.next(), Next::Wait);
        m.ended("s", true, 1).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["w".into()]));
        // two that name no files take turns, and `parallel` still caps what runs at once, analysts included
        let mut two = one(2, vec![writes("w1", "schematic", &[]), writes("w2", "schematic", &[]), writes("r1", "analyst", &[]), writes("r2", "analyst", &[])]);
        assert_eq!(two.next(), Next::Dispatch(vec!["w1".into(), "r1".into()])); two.started("w1", "t-w1").unwrap(); two.started("r1", "t-r1").unwrap(); assert_eq!(two.next(), Next::Wait);
        two.ended("r1", true, 1).unwrap(); assert_eq!(two.next(), Next::Dispatch(vec!["r2".into()]), "w2 waits for w1");
    }
    #[test] fn turns_lists_what_will_be_serialised() {
        let none: Vec<Vec<String>> = vec![];
        let mut m = demo(); assert_eq!(m.turns(), [["s1", "s2"]], "s1 and s2 write one sheet and the plan does not order them; the BOM and the board's task are held by nobody");
        // an order the plan gives is no turn-taking, directly or through another task
        m.milestones[0].tasks[1].needs = vec!["s1".into()]; assert_eq!(m.turns(), none);
        m.milestones[0].tasks[1].needs = vec!["bom".into()]; m.milestones[0].tasks[2].needs = vec!["s1".into()]; assert_eq!(m.turns(), none, "s2 needs the BOM, which needs s1");
        // a mission that runs one task at a time has nothing that would start together
        let mut slow = demo(); slow.parallel = 1; assert_eq!(slow.turns(), none); slow.parallel = 0; assert_eq!(slow.turns(), none);
        // two documents, two groups, in the plan's order; a task alone on its document and an analyst are in none
        let m = one(3, vec![writes("p1", "schematic", &["power.kicad_sch"]), writes("l1", "layout", &["board.kicad_pcb"]), writes("p2", "schematic", &["mcu.kicad_sch"]), writes("bom", "schematic", &["bom.csv"]), writes("r", "analyst", &[]), writes("l2", "layout", &["board.kicad_dru"])]);
        assert_eq!(m.turns(), [["p1", "p2"], ["l1", "l2"]]); assert_eq!(m.turns_now(), m.turns(), "the plan's own tasks are the round at work");
        // a writer that names no files is kept from every writer: one group with them, though the sheet's task and the board's could run together
        let m = one(3, vec![writes("s", "schematic", &["a.kicad_sch"]), writes("l", "layout", &["board.kicad_pcb"]), writes("w", "layout", &[]), writes("r", "analyst", &[])]);
        assert_eq!(m.turns(), [["s", "l", "w"]]);
        // tasks of two milestones never start together
        let mut d = demo(); d.milestones[1].tasks[0].files = vec!["board.kicad_sch".into()]; d.milestones[1].tasks[0].needs.clear(); assert_eq!(d.turns(), [["s1", "s2"]]);
    }
    #[test] fn tasks_of_different_rounds_never_take_turns() {
        let none: Vec<Vec<String>> = vec![];
        let mut m = rounds(); go(&mut m); assert_eq!((m.turns(), m.turns_now()), (none.clone(), none.clone()), "a sheet and a table");
        run(&mut m, "a1"); run(&mut m, "a2");
        // the next round: b1 writes the sheet a1 wrote a round ago, and b2 another sheet of its folder
        m.add_round("M1", vec![writes("b1", "schematic", &["a.kicad_sch"]), writes("b2", "schematic", &["b.kicad_sch"]), writes("b3", "schematic", &["notes.csv"])]).unwrap();
        assert_eq!(m.turns(), [["b1", "b2"]], "a1 has ended before b1 was planned: they never meet"); assert_eq!(m.turns_now(), [["b1", "b2"]]);
        assert_eq!(m.next(), Next::Dispatch(vec!["b1".into(), "b3".into()]));
        for id in ["b1", "b2", "b3"] { run(&mut m, id) }
        // nor do the tasks of a fix round take turns with those of the round they mend
        m.close("M1", vec![]).unwrap(); m.validating("M1", "v1").unwrap(); m.validated("M1", vec!["VAL-SCH-001".into()]).unwrap();
        m.add_fix("M1", vec![writes("f1", "schematic", &["a.kicad_sch"]), writes("f2", "schematic", &["b.kicad_sch"])]).unwrap();
        assert_eq!(m.turns(), [["b1", "b2"], ["f1", "f2"]]); assert_eq!(m.turns_now(), [["f1", "f2"]], "the orchestrator is told of the tasks it has just planned");
        m.milestones[0].tasks.iter_mut().find(|t| t.id == "f2").unwrap().needs = vec!["f1".into()]; assert_eq!(m.turns_now(), none);
        // a milestone that begins with nothing planned has nothing that takes turns
        let mut e = rounds(); go(&mut e); run(&mut e, "a1"); run(&mut e, "a2"); e.close("M1", vec![]).unwrap(); e.validated("M1", vec![]).unwrap();
        assert_eq!((e.at, e.turns(), e.turns_now()), (1, none.clone(), none));
    }
    #[test] fn a_task_held_back_for_its_document_waits_and_is_not_idle() {
        let mut m = demo(); go(&mut m); m.started("s1", "t-s1").unwrap(); m.started("bom", "t-bom").unwrap(); m.ended("bom", true, 1).unwrap();
        assert_eq!(m.next(), Next::Wait, "there is room for a second task, and s2 is held back: s1 has its sheet");
        let s2 = m.task("s2").unwrap(); assert!(s2.state == TaskState::Pending && s2.thread.is_empty(), "{s2:?}");
        assert_eq!(m.idle(&|_| false), ["s1"], "a task that waits for its document is not at work: the tick does not take it for one that stopped");
        assert!(m.idle(&|t| t == "t-s1").is_empty() && m.waits_on_orchestrator().is_none());
        m.ended("s1", true, 1).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["s2".into()]), "its turn comes with the end of the task that had the sheet");
    }
    #[test] fn a_sheet_task_may_write_its_sheet_through_the_root_and_not_the_board() {
        let mut m = one(3, vec![writes("s1", "schematic", &["sheets/power.kicad_sch"]), writes("l1", "layout", &["hw/Board.kicad_pcb"]), writes("b1", "schematic", &["bom.csv"])]);
        for id in ["s1", "l1", "b1"] { m.started(id, &format!("t-{id}")).unwrap() }
        // its own sheet, however the path is spelled; another sheet of its folder; and the root schematic above it, through which KiCad writes a sheet
        for p in ["sheets/power.kicad_sch", "Sheets\\Power.kicad_sch", "/proj/sheets/power.kicad_sch", "sheets/mcu.kicad_sch", "main.kicad_sch"] { assert_eq!(m.may_write("t-s1", p), Ok(()), "{p}") }
        assert_eq!(m.may_write("t-s1", "hw/board.kicad_pcb").unwrap_err(), "mission task s1 may write only: sheets/power.kicad_sch. hw/board.kicad_pcb belongs to task l1: leave it as it is, and say what you need changed in it in your report (mission_report)");
        assert_eq!(m.may_write("t-s1", "other/x.kicad_sch").unwrap_err(), "mission task s1 may write only: sheets/power.kicad_sch. other/x.kicad_sch is in no task's files: leave it as it is, and say in your report (mission_report) what it needs, so that the orchestrator plans a task for it");
        // the root above is known for what it is only from the project's folder: the hub names the document from there
        assert!(m.may_write("t-s1", "/proj/main.kicad_sch").is_err()); assert_eq!(below("/proj/main.kicad_sch", "/proj/").as_deref(), Some("main.kicad_sch"));
        assert_eq!([below("C:\\Proj\\hw\\Board.kicad_pcb", "c:/proj"), below("/proj/a.kicad_sch", "/pro"), below("/proj", "/proj"), below("/proj/a.kicad_sch", " ")], [Some("hw/Board.kicad_pcb".to_string()), None, None, None]);
        // the board's task writes its board and the board's rules, and no schematic, nor a board whose name only ends like its own
        for p in ["hw/board.kicad_pcb", "hw/board.kicad_dru", "C:\\Proj\\hw\\Board.kicad_pcb"] { assert_eq!(m.may_write("t-l1", p), Ok(()), "{p}") }
        assert!(m.may_write("t-l1", "main.kicad_sch").unwrap_err().ends_with("main.kicad_sch belongs to task s1: leave it as it is, and say what you need changed in it in your report (mission_report)"));
        assert!(m.may_write("t-l1", "hw/keyboard.kicad_pcb").unwrap_err().contains("hw/keyboard.kicad_pcb is in no task's files") && m.may_write("t-l1", "board.kicad_pcb").is_err());
        // a task of a table writes no KiCad document; and of two tasks that have the document, the one that has not ended is named
        assert!(m.may_write("t-b1", "hw/board.kicad_pcb").unwrap_err().starts_with("mission task b1 may write only: bom.csv. hw/board.kicad_pcb belongs to task l1:"));
        m.ended("l1", true, 1).unwrap(); m.milestones[0].tasks.push(Task { wave: 1, ..writes("l2", "layout", &["hw/board.kicad_pcb"]) });
        assert!(m.may_write("t-b1", "hw/board.kicad_pcb").unwrap_err().contains("belongs to task l2:"));
        assert!(allows(&["a.kicad_sch".to_string()], "sub/b.kicad_sch") && !allows(&["sub/b.kicad_sch".to_string()], "other/a.kicad_sch") && !allows(&[], "a.kicad_sch"));
    }
    #[test] fn a_task_without_files_is_not_scoped() {
        let mut m = one(3, vec![writes("w", "schematic", &[]), writes("r", "analyst", &[]), writes("s", "schematic", &["a.kicad_sch"])]);
        m.started("w", "t-w").unwrap(); m.started("r", "t-r").unwrap();
        for th in ["t-w", "t-r", "t0", "t-nobody", ""] { assert_eq!(m.may_write(th, "board.kicad_pcb"), Ok(()), "{th:?}: a task that names no files, an analyst (its read-only thread is refused elsewhere), the orchestrator, a thread that runs no task") }
        // a task's thread is held to its files while it is that task's: not before it runs it, and not after a retry gave the task a fresh one
        m.ended("w", true, 1).unwrap(); assert_eq!(m.may_write("t-s", "board.kicad_pcb"), Ok(()), "no task runs in that thread yet");
        m.started("s", "t-s").unwrap(); assert!(m.may_write("t-s", "board.kicad_pcb").is_err()); m.ended("s", false, 1).unwrap(); assert!(m.may_write("t-s", "board.kicad_pcb").is_err(), "ended, it is still that task's thread");
        m.retry("s").unwrap(); assert_eq!(m.may_write("t-s", "board.kicad_pcb"), Ok(()));
    }
    #[test] fn a_validator_writes_nothing() {
        let mut m = demo(); go(&mut m); for id in ["s1", "bom", "s2"] { run(&mut m, id) }
        m.validating("M1", "v1").unwrap();
        for p in ["board.kicad_sch", "board.kicad_pcb", "bom.csv"] { assert_eq!(m.may_write("v1", p).unwrap_err(), "a validator changes nothing: judge the design as it is, and say what is wrong in your verdict (mission_verdict)", "{p}") }
        assert_eq!(m.may_write("t-s1", "board.kicad_sch"), Ok(()), "a task's thread is not the validator");
        // its verdict given, it is the milestone's validator no more (its thread stays read-only: that is the thread's own pin)
        m.validated("M1", vec![]).unwrap(); assert_eq!(m.may_write("v1", "board.kicad_sch"), Ok(()));
        // and once the mission is done nobody is held to its plan
        assert!(m.may_write("t-s1", "board.kicad_pcb").unwrap_err().contains("board.kicad_pcb belongs to task l1"));
        run(&mut m, "l1"); m.validated("M2", vec![]).unwrap(); assert_eq!((m.state, m.may_write("t-s1", "board.kicad_pcb")), (State::Done, Ok(())));
    }
    /// what stand-in threads have used so far: thread, dollars (nano), tokens, finished turns, provider
    fn used<'a>(rows: &'a [(&'a str, u64, u64, u64, &'a str)]) -> impl Fn(&str) -> Usage + 'a {
        move |th: &str| rows.iter().find(|r| r.0 == th).map(|r| Usage { nano: r.1, tokens: r.2, turns: r.3, provider: r.4.into(), ..Default::default() }).unwrap_or_default()
    }
    fn row(nano: u64, tokens: u64, turns: u64, threads: u32, unpriced: bool) -> Row { Row { nano, tokens, turns, threads, unpriced } }
    #[test] fn a_retry_keeps_the_old_threads_spend() {
        let mut m = demo(); go(&mut m);
        m.started("s1", "t1").unwrap(); m.ended("s1", false, 400).unwrap(); m.retry("s1").unwrap();
        assert!(m.task("s1").unwrap().thread.is_empty() && m.task("s1").unwrap().past == ["t1"], "the failed run's thread is remembered");
        m.started("s1", "t2").unwrap(); m.ended("s1", false, 300).unwrap(); m.retry("s1").unwrap(); m.started("s1", "t3").unwrap();
        assert_eq!(m.idle(&|th: &str| th == "t1" || th == "t2"), ["s1"], "whether a task sits idle is asked of the thread it runs in now, not of an earlier run's");
        assert!(m.idle(&|th: &str| th == "t3").is_empty()); m.ended("s1", true, 200).unwrap();
        assert_eq!(m.spent_nano(), 200, "a task records its last run only");
        let rows = [("t1", 400, 40, 2, "claude"), ("t2", 300, 30, 1, "claude"), ("t3", 200, 20, 1, "claude")]; let t = m.tally(&used(&rows));
        assert_eq!((t.total_nano, t.by_role["schematic"].clone()), (900, row(900, 90, 4, 3, false)), "every run's thread counts, each once");
        assert_eq!(m.threads(), [("schematic", "t1"), ("schematic", "t2"), ("schematic", "t3")].map(|(r, t)| (r.to_string(), t.to_string())));
        assert!(m.task_of("t1").is_none() && m.task_of("t3").is_some(), "an old thread is no longer the task's own: only its spend is kept");
    }
    #[test] fn validators_are_counted_once_each() {
        let mut m = demo(); go(&mut m); for id in ["s1", "bom", "s2"] { run(&mut m, id) }
        m.validating("M1", "v1").unwrap(); m.validated("M1", vec!["erc_zero".into()]).unwrap();
        m.add_fix("M1", vec![task("f1", "schematic", &[], &[], &[])]).unwrap(); run(&mut m, "f1");
        // a validation that gave no verdict spent something too, and a thread asked twice is one thread
        m.validating("M1", "v2").unwrap(); assert!(m.unjudged("v2")); m.validating("M1", "v2").unwrap(); m.validated("M1", vec![]).unwrap();
        run(&mut m, "l1"); m.validating("M2", "v3").unwrap();
        assert_eq!((m.milestones[0].validators.join(" "), m.milestones[0].validator.as_str(), m.milestones[1].validators.join(" "), m.milestones[1].validator.as_str()), ("v1 v2".to_string(), "", "v3".to_string(), "v3"));
        let rows = [("v1", 100, 10, 1, "codex"), ("v2", 200, 20, 2, "codex"), ("v3", 50, 5, 1, "codex"), ("t-s1", 1000, 7, 1, "claude")]; let t = m.tally(&used(&rows));
        assert_eq!(t.validators, row(350, 35, 4, 3, false), "the two that judged M1 and the one at work on M2");
        assert_eq!((&t.by_role[VALIDATOR], &t.by_provider["codex"]), (&t.validators, &t.validators));
        assert_eq!((t.total_nano, t.orchestrator.clone(), t.by_role.contains_key(ORCHESTRATOR)), (1350, Row::default(), false));
        // a thread nobody knows is counted with nothing, under no provider's name; its work ended, so what it spent is not known: never free
        assert_eq!((t.by_role["schematic"].clone(), t.by_role["layout"].clone(), t.by_provider["unknown"].clone()), (row(1000, 7, 1, 4, true), row(0, 0, 0, 1, true), row(0, 0, 0, 4, true)));
        assert_eq!(m.threads().len(), 8);
        // a validator gives its verdict in the middle of its turn, which is counted when it ends: until then nothing is not "no price"
        let mut n = demo(); go(&mut n); for id in ["s1", "bom", "s2"] { run(&mut n, id) } n.validating("M1", "v1").unwrap(); n.validated("M1", vec![]).unwrap();
        let judged = |busy: bool| n.tally(&|th: &str| Usage { nano: if th == "v1" { 0 } else { 5 }, busy: busy && th == "v1", ..Default::default() }).validators;
        assert_eq!((judged(true), judged(false)), (row(0, 0, 0, 1, false), row(0, 0, 0, 1, true)));
    }
    #[test] fn the_orchestrator_counts_from_its_baseline() {
        let mut m = Mission { thread: "t0".into(), based: true, base_nano: 500, base_tokens: 50, base_turns: 5, ..demo() }; go(&mut m); run(&mut m, "s1");
        let rows = [("t0", 800, 90, 7, "claude"), ("t-s1", 1000, 10, 1, "codex")]; let t = m.tally(&used(&rows));
        assert_eq!(t.orchestrator, row(300, 40, 2, 1, false), "only what it used since the mission was created");
        assert_eq!((t.total_nano, &t.by_role[ORCHESTRATOR], &t.by_provider["claude"], t.by_provider["codex"].clone()), (1300, &t.orchestrator, &t.orchestrator, row(1000, 10, 1, 1, false)));
        // nothing used since: that is nothing, not a turn without a price
        let rows = [("t0", 500, 50, 5, "claude")]; assert_eq!(m.tally(&used(&rows)).orchestrator, row(0, 0, 0, 1, false));
        // a thread that reads below its baseline counts as nothing, never as less
        let rows = [("t0", 100, 10, 1, "claude")]; let t = m.tally(&used(&rows)); assert_eq!((t.orchestrator.clone(), t.total_nano), (row(0, 0, 0, 1, false), 0));
        // tokens since, and no dollars for them: unpriced
        let rows = [("t0", 500, 80, 6, "grok"), ("t-s1", 1000, 10, 1, "codex")]; assert_eq!(m.tally(&used(&rows)).orchestrator, row(0, 30, 1, 1, true));
        // its thread is never counted as a task's or a validator's too
        m.milestones[0].tasks[1].thread = "t0".into(); m.milestones[0].validators.push("t0".into()); assert!(m.threads().iter().all(|(_, th)| th != "t0"));
        // a mission with no reading of where its orchestrator began, or with no orchestrator, counts none
        m.based = false; let rows = [("t0", 800, 90, 7, "claude")]; let t = m.tally(&used(&rows)); assert!(t.orchestrator == Row::default() && !t.by_role.contains_key(ORCHESTRATOR) && t.total_nano == 0);
        let n = Mission { based: true, ..demo() }; assert!(!n.tally(&used(&rows)).by_role.contains_key(ORCHESTRATOR));
    }
    #[test] fn the_budget_stops_on_the_live_total() {
        let ask = Next::Ask("the mission's budget is spent".into());
        let mut m = demo(); m.budget_nano = 3 * CENT; go(&mut m); m.started("s1", "t-s1").unwrap(); assert!(m.next() != ask && m.spent_all() == 0);
        // less than a cent more is not worth writing the mission again; and the reading only grows
        assert!(!m.saw(CENT - 1) && m.seen_nano == 0); assert!(m.saw(CENT) && m.seen_nano == CENT); assert!(!m.saw(CENT + 5) && !m.saw(0) && m.seen_nano == CENT);
        assert!(m.saw(2 * CENT + 1) && m.next() != ask);
        // reaching the budget is kept at once, and stops the mission though no task has ended
        assert!(m.saw(3 * CENT) && m.spent_nano() == 0 && m.spent_all() == 3 * CENT); assert_eq!(m.next(), ask);
        assert!(!m.saw(3 * CENT + 1) && m.saw(4 * CENT), "past the budget it is kept by the cent again");
        // what its ended tasks recorded is never forgotten for a smaller reading
        let mut n = demo(); go(&mut n); run(&mut n, "s1"); n.seen_nano = 10; assert_eq!((n.spent_nano(), n.spent_all()), (1_000, 1_000));
        // no budget: nothing is reached, and nothing stops
        let mut f = demo(); go(&mut f); assert!(!f.saw(5) && f.saw(CENT) && f.saw(u64::MAX) && !f.saw(u64::MAX)); assert!(f.next() != ask);
        // a validation that is out is waited for: the budget stops the mission once its verdict is in, before anything new starts
        let mut v = demo(); v.budget_nano = CENT; go(&mut v); for id in ["s1", "bom", "s2"] { run(&mut v, id) } v.validating("M1", "v1").unwrap();
        assert!(v.saw(CENT)); assert_eq!(v.next(), Next::Wait); let mut last = v.clone();
        v.validated("M1", vec![]).unwrap(); assert_eq!(v.next(), ask, "it passed; the next milestone does not start");
        // and a mission whose last milestone that validation passes is done, not stopped one verdict short
        last.milestones.truncate(1); last.validated("M1", vec![]).unwrap(); assert_eq!((last.state, last.next()), (State::Done, Next::Done));
    }
    #[test] fn turns_without_dollars_are_unpriced() {
        let mut m = demo(); go(&mut m); run(&mut m, "s1"); run(&mut m, "bom"); m.started("s2", "t-s2").unwrap();
        // s1 used tokens and has no dollars; s2 is at work, and the hub counted a turn of it with nothing in it yet
        let rows = [("t-s1", 0, 900, 3, "grok"), ("t-bom", 250, 100, 1, "claude"), ("t-s2", 0, 0, 1, "claude")]; let t = m.tally(&used(&rows));
        assert_eq!(t.by_role["schematic"], row(250, 1000, 5, 3, true), "one thread without a price marks its role");
        assert!(t.by_provider["grok"].unpriced && !t.by_provider["claude"].unpriced, "a thread at work that has used nothing yet misses no price");
        // a task that ended and has nothing at all (its provider reports no usage) is not free either; at work with tokens and no dollars, the same
        let quiet = [("t-bom", 250, 100, 1, "claude")]; assert_eq!(m.tally(&used(&quiet)).by_provider["unknown"], row(0, 0, 0, 2, true));
        let busy = [("t-s1", 5, 900, 3, "grok"), ("t-bom", 250, 100, 1, "claude"), ("t-s2", 0, 40, 1, "pi")]; let b = m.tally(&used(&busy)); assert!(!b.by_provider["grok"].unpriced && b.by_provider["pi"].unpriced);
        let mut fresh = demo(); go(&mut fresh); fresh.started("s1", "t-s1").unwrap(); assert_eq!(fresh.tally(&used(&[])).by_role["schematic"], row(0, 0, 0, 1, false), "nothing has ended and nothing was used");
        // as the tools and the panel read it
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(v, serde_json::json!({"totalNano": 250, "byRole": {"schematic": {"nano": 250, "tokens": 1000, "turns": 5, "threads": 3, "unpriced": true}},
            "byProvider": {"claude": {"nano": 250, "tokens": 100, "turns": 2, "threads": 2, "unpriced": false}, "grok": {"nano": 0, "tokens": 900, "turns": 3, "threads": 1, "unpriced": true}},
            "byHarness": {"claude": {"nano": 250, "tokens": 100, "turns": 2, "threads": 2, "unpriced": false}, "grok": {"nano": 0, "tokens": 900, "turns": 3, "threads": 1, "unpriced": true}},
            "orchestrator": {"nano": 0, "tokens": 0, "turns": 0, "threads": 0, "unpriced": false}, "validators": {"nano": 0, "tokens": 0, "turns": 0, "threads": 0, "unpriced": false}}));
        assert_eq!(serde_json::from_value::<Tally>(v).unwrap(), t); assert_eq!(serde_json::from_str::<Tally>("{\"byRole\":{\"x\":{\"nano\":3}}}").unwrap().by_role["x"], row(3, 0, 0, 0, false));
    }
    #[test] fn a_mission_kept_before_spend_was_counted_still_loads() {
        let mut m = Mission { thread: "t0".into(), based: true, base_nano: 7, budget_nano: 2_500, ..demo() }; go(&mut m);
        m.started("s1", "t1").unwrap(); m.ended("s1", false, 400).unwrap(); m.retry("s1").unwrap(); run(&mut m, "s1"); run(&mut m, "bom");
        // as it was written before any of this was kept
        let mut v = serde_json::to_value(&m).unwrap();
        for k in ["based", "base_nano", "base_tokens", "base_turns", "seen_nano"] { assert!(v.as_object_mut().unwrap().remove(k).is_some(), "{k}") }
        for ms in v["milestones"].as_array_mut().unwrap() {
            assert!(ms.as_object_mut().unwrap().remove("validators").is_some());
            for t in ms["tasks"].as_array_mut().unwrap() { assert!(t.as_object_mut().unwrap().remove("past").is_some()) }
        }
        let mut old: Mission = serde_json::from_value(v).unwrap();
        assert_eq!((old.based, old.base_nano, old.seen_nano, old.spent_nano(), old.spent_all()), (false, 0, 0, 2_000, 2_000));
        assert!(old.task("s1").unwrap().past.is_empty() && old.milestones[0].validators.is_empty());
        // its tasks' threads are counted; its orchestrator is not (nobody knows where it began); what an earlier run spent is not known
        let rows = [("t0", 9_000, 90, 9, "claude"), ("t1", 400, 4, 1, "claude"), ("t-s1", 1_000, 10, 1, "claude"), ("t-bom", 1_000, 10, 1, "claude")]; let t = old.tally(&used(&rows));
        assert_eq!((t.total_nano, t.by_role["schematic"].threads, t.by_role.contains_key(ORCHESTRATOR)), (2_000, 2, false));
        // it goes on as it would have, and its budget is held to what is read from now on
        assert_eq!(old.next(), m.next()); assert!(old.next() != Next::Ask("the mission's budget is spent".into()));
        assert!(old.saw(2_500)); assert_eq!(old.next(), Next::Ask("the mission's budget is spent".into()));
    }
    #[test] fn what_is_left_is_of_the_accounts_the_mission_runs_on() {
        let mut m = demo(); m.roles.insert("review".into(), Role { provider: "codex".into(), account: " Work ".into(), ..role(true) });
        let acc = serde_json::json!([
            {"id": "", "label": "default login", "provider": "claude", "remainingPercent": 62.5, "held": false, "heldUntil": 0, "windows": [{"label": "5h", "usedPercent": 37.5}], "current": true, "default": true},
            {"id": "a1", "label": "spare", "provider": "claude", "remainingPercent": 90.0, "current": false, "default": false},
            {"id": "a2", "label": "work", "provider": "codex", "remainingPercent": null, "held": true, "heldUntil": 99, "current": false, "default": false},
            {"id": "", "label": "default login", "provider": "codex", "remainingPercent": "soon", "current": false, "default": true},
            {"id": "", "label": "default login", "provider": "grok", "remainingPercent": 10, "default": true},
            {"label": "nobody's", "remainingPercent": 1, "default": true}]);
        let left = m.left("claude", acc.as_array().unwrap());
        assert_eq!(left, vec![
            serde_json::json!({"provider": "claude", "label": "default login", "remainingPercent": 62.5, "held": false, "heldUntil": 0, "windows": [{"label": "5h", "usedPercent": 37.5}]}),
            serde_json::json!({"provider": "codex", "label": "work", "remainingPercent": null, "held": true, "heldUntil": 99, "windows": []}),
            serde_json::json!({"provider": "codex", "label": "default login", "remainingPercent": null, "held": false, "heldUntil": 0, "windows": []})],
            "the logins it starts threads on and the account a role names: not a spare nobody uses, not a provider it does not run on; what is not a number is not reported");
        // the provider its orchestrator's thread runs on counts though no role names it
        let left = m.left("grok", acc.as_array().unwrap()); assert_eq!((left.len(), left[3]["provider"].as_str(), left[3]["remainingPercent"].as_i64()), (4, Some("grok"), Some(10)));
        assert!(Mission::default().left("", acc.as_array().unwrap()).is_empty());
        // a provider it runs on that has no row is listed with no figure (it reads "not reported"), each once, never left out
        let none = |p: &str| serde_json::json!({"provider": p, "label": "", "remainingPercent": null, "held": false, "heldUntil": 0, "windows": []});
        assert_eq!(m.left("", &[]), [none("claude"), none("codex")]);
        m.roles.insert("scout".into(), Role { provider: "pi".into(), ..role(true) });
        let left = m.left("omp", acc.as_array().unwrap()); assert_eq!((left.len(), &left[3], &left[4]), (5, &none("pi"), &none("omp")));
        // a role on the account `default` runs on the provider's own login (the row without an id), though new threads start on another
        let acc = serde_json::json!([{"id": "", "label": "Default account", "provider": "codex", "remainingPercent": 40, "current": false, "default": false},
            {"id": "a2", "label": "work", "provider": "codex", "remainingPercent": 70, "current": false, "default": true}, {"id": "a3", "label": "spare", "provider": "codex", "remainingPercent": 5}]);
        let mut d = demo(); d.roles.insert("review".into(), Role { provider: "codex".into(), account: "Default".into(), ..role(true) });
        let on = |m: &Mission| m.left("", acc.as_array().unwrap()).iter().filter(|r| r["provider"] == "codex").map(|r| r["remainingPercent"].as_i64().unwrap_or(-1)).collect::<Vec<_>>();
        assert_eq!(on(&d), [40, 70]); d.roles.get_mut("review").unwrap().account.clear(); assert_eq!(on(&d), [70]);
    }

    /// a read-only task that watches the task `of`
    fn watcher(id: &str, of: &str) -> Task { Task { watches: of.into(), ..task(id, "analyst", &[], &[], &[]) } }
    /// a board's task `r` and its watcher `w`, `parallel` at a time
    fn routed(parallel: usize) -> Mission { one(parallel, vec![writes("r", "layout", &["board.kicad_pcb"]), watcher("w", "r")]) }
    fn both(m: &mut Mission) { m.started("r", "t-r").unwrap(); m.started("w", "t-w").unwrap() }
    fn woke(w: &str, x: &str, done: bool) -> (String, String, bool) { (w.to_string(), x.to_string(), done) }
    #[test] fn a_watcher_starts_with_its_target_and_not_before() {
        // listed after the task it watches, whatever the plan's order
        let mut m = one(3, vec![watcher("w", "r"), writes("r", "layout", &["board.kicad_pcb"]), writes("s", "schematic", &["a.kicad_sch"])]);
        assert_eq!(m.check_plan(), Ok(())); assert_eq!(m.next(), Next::Dispatch(vec!["r".into(), "s".into(), "w".into()]));
        for id in ["r", "s", "w"] { m.started(id, &format!("t-{id}")).unwrap() } assert_eq!(m.next(), Next::Wait);
        // a task that waits for its document keeps its watcher waiting with it
        let mut m = one(3, vec![writes("l0", "layout", &["board.kicad_pcb"]), watcher("w", "r"), writes("r", "layout", &["board.kicad_dru"])]);
        assert_eq!(m.next(), Next::Dispatch(vec!["l0".into()]), "r waits for the board's task, and nothing is watched yet");
        m.started("l0", "t-l0").unwrap(); assert_eq!(m.next(), Next::Wait);
        m.ended("l0", true, 1).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["r".into(), "w".into()]));
        // and so does a task that waits for what it needs
        let mut m = one(3, vec![writes("s", "schematic", &["a.kicad_sch"]), task("r", "layout", &["board.kicad_pcb"], &[], &["s"]), watcher("w", "r")]);
        assert_eq!(m.next(), Next::Dispatch(vec!["s".into()])); run(&mut m, "s"); assert_eq!(m.next(), Next::Dispatch(vec!["r".into(), "w".into()]));
        // no room beside it when it starts: the watcher starts when there is, beside the task still at work
        let mut m = one(2, vec![writes("r", "layout", &["board.kicad_pcb"]), watcher("w", "r"), writes("s", "schematic", &["a.kicad_sch"])]);
        assert_eq!(m.next(), Next::Dispatch(vec!["r".into(), "s".into()]), "the tasks that work come first");
        m.started("r", "t-r").unwrap(); m.started("s", "t-s").unwrap(); assert_eq!(m.next(), Next::Wait);
        m.ended("s", true, 1).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["w".into()])); m.started("w", "t-w").unwrap(); assert!(m.held("w"));
        // a task kept before there were watchers reads back as one that watches nothing
        assert!(serde_json::from_str::<Task>("{\"id\":\"a\",\"role\":\"b\"}").unwrap().watches.is_empty());
    }
    #[test] fn a_watcher_is_held_until_its_target_ends() {
        let mut m = routed(2); assert!(!m.held("w"), "it has not started");
        both(&mut m);
        assert!(m.held("w") && !m.held("r") && !m.held("nobody"));
        assert_eq!(m.held_why("w").unwrap(), "task r, which you watch, is still at work: end your turn. Backplane holds your task and wakes you with its report the moment it ends; check and report then");
        assert_eq!(m.idle(&|_| false), ["r"], "a parked watcher is not a task that stopped without ending");
        assert!(m.wakes().is_empty()); assert_eq!(m.next(), Next::Wait);
        // the task has ended: the watcher is held until the note that says so has reached its thread
        m.ended("r", true, 5).unwrap();
        assert!(m.held_why("w").unwrap().starts_with("task r, which you watch, has ended and Backplane's note with its report is on its way to this thread: end your turn"), "{:?}", m.held_why("w"));
        assert!(m.note_wake("w", &[]) && m.held("w") && m.idle(&|_| false).is_empty()); assert_eq!(m.next(), Next::Wait);
        m.delivered("wake-w");
        assert!(!m.held("w") && m.held_why("w").is_none()); assert_eq!(m.idle(&|_| false), ["w"], "woken, it is watched like any task");
        assert!(m.idle(&|t| t == "t-w").is_empty());
        m.ended("w", true, 2).unwrap(); assert_eq!(m.next(), Next::Validate("M1".into()));
        // a mission the person stopped holds nobody: an end that arrives then is that task's record
        let mut s = routed(2); both(&mut s); s.pause("x").unwrap(); assert!(s.held("w"), "a pause holds it still"); s.stop().unwrap();
        assert!(!s.held("w") && s.wakes().is_empty()); s.ended("r", true, 1).unwrap(); assert!(!s.note_wake("w", &[]) && s.outbox.is_empty());
    }
    #[test] fn wakes_lists_a_watcher_once() {
        let mut m = routed(2); both(&mut m);
        assert!(m.wakes().is_empty() && !m.note_wake("w", &[]), "the task it watches is at work");
        m.ended("r", true, 5).unwrap(); assert_eq!(m.wakes(), [woke("w", "r", true)]);
        let said: Vec<Said> = vec![("r".into(), None, "routed 41 of 41 nets".into())];
        assert!(m.note_wake("w", &said) && !m.note_wake("r", &said) && !m.note_wake("nobody", &said));
        let n = m.outbox[0].clone();
        assert_eq!((n.key.as_str(), n.to.as_str(), n.from.as_str(), n.msg().as_str()), ("wake-w", "t-w", "t-r", "t:t-r:mi-wake-w"), "to the watcher's own thread, from the thread of the task that ended");
        assert_eq!(m.note_to(&n), "t-w"); assert!(n.text.starts_with("[Backplane mission m1] Task r has ended (done).") && n.text.contains("Its last message: routed 41 of 41 nets"), "{}", n.text);
        assert!(m.wakes().is_empty() && !m.note_wake("w", &said) && m.outbox.len() == 1, "queued once");
        m.delivered("wake-w"); assert!(m.wakes().is_empty() && m.outbox.is_empty() && !m.note_wake("w", &said), "and never again once it arrived");
        assert!(m.waits_on_orchestrator().is_none(), "a wake is no note to the orchestrator: the mission does not wait on it for one");
        // a task that failed wakes its watcher too, though the mission asks the person about the task and pauses
        let mut f = routed(2); both(&mut f); f.ended("r", false, 0).unwrap();
        assert_eq!(f.wakes(), [woke("w", "r", false)]); assert_eq!(f.next(), Next::Ask(failed_why("r")));
        f.pause(&failed_why("r")).unwrap(); assert!(f.note_wake("w", &[]) && f.due(0).len() == 1 && f.outbox[0].text.contains("Task r has ended (failed)."), "what is owed is owed while it is paused");
        // a task that could not start has no thread: its watcher, at work, is woken from the orchestrator's
        let mut c = routed(2); c.started("w", "t-w").unwrap(); c.started("r", "").unwrap(); c.ended("r", false, 0).unwrap();
        assert!(c.note_wake("w", &[]) && c.outbox[0].from == "t0", "{:?}", c.outbox);
    }
    #[test] fn with_one_task_at_a_time_a_watcher_is_a_plain_check_after_its_target() {
        for parallel in [1, 0] {
            let mut m = one(parallel, vec![watcher("w", "r"), writes("r", "layout", &["board.kicad_pcb"])]);
            assert_eq!(m.next(), Next::Dispatch(vec!["r".into()])); m.started("r", "t-r").unwrap(); assert_eq!(m.next(), Next::Wait, "no room beside it");
            m.ended("r", true, 1).unwrap(); assert!(m.wakes().is_empty(), "nobody watches yet");
            assert_eq!(m.next(), Next::Dispatch(vec!["w".into()])); m.started("w", "t-w").unwrap();
            assert!(!m.held("w") && m.wakes().is_empty() && m.noted("wake-w") && m.outbox.is_empty() && !m.note_wake("w", &[]), "it started after the end: it is owed no wake and is not held");
            assert_eq!(m.idle(&|_| false), ["w"]); m.ended("w", true, 1).unwrap(); assert_eq!(m.next(), Next::Validate("M1".into()));
        }
    }
    #[test] fn a_watcher_runs_beside_the_writer_it_watches() {
        let none: Vec<Vec<String>> = vec![];
        // it holds no document: it starts beside the board's writer and takes turns with nobody, while a second writer of the board waits
        let mut m = one(3, vec![writes("r", "layout", &["board.kicad_pcb"]), watcher("w", "r"), writes("l2", "layout", &["board.kicad_dru"])]);
        assert_eq!(m.turns(), [["r", "l2"]]); assert_eq!(m.next(), Next::Dispatch(vec!["r".into(), "w".into()]));
        both(&mut m); assert_eq!(m.next(), Next::Wait, "the rules file's task waits for the board's, not for the watcher");
        m.ended("r", true, 1).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["l2".into()]), "and starts beside the watcher, which is still at work");
        // beside a writer that names no files, which runs alone among writers
        let any = one(2, vec![writes("r", "layout", &[]), watcher("w", "r")]);
        assert_eq!(any.turns(), none); assert_eq!(any.next(), Next::Dispatch(vec!["r".into(), "w".into()]));
        // a watcher at work counts in what runs at once like any task, held or not
        let mut full = one(2, vec![writes("r", "layout", &["board.kicad_pcb"]), watcher("w", "r"), writes("s", "schematic", &["a.kicad_sch"])]);
        full.started("r", "t-r").unwrap(); full.started("w", "t-w").unwrap(); assert_eq!(full.next(), Next::Wait, "s has its document free and no room");
    }
    #[test] fn watches_names_a_working_task_of_the_same_milestone_and_round() {
        let bad = |f: &dyn Fn(&mut Mission)| { let mut m = routed(2); f(&mut m); m.check_plan().unwrap_err() };
        assert_eq!(routed(2).check_plan(), Ok(()));
        assert_eq!(bad(&|m| m.milestones[0].tasks[1].watches = "zz".into()), "task w watches zz, which is not a task of milestone M1");
        assert_eq!(bad(&|m| m.milestones[0].tasks[1].watches = "w".into()), "task w watches itself: name the task of its round it is to watch");
        assert_eq!(bad(&|m| m.milestones[0].tasks[1].role = "schematic".into()), "task w watches: its role must be read-only");
        assert_eq!(bad(&|m| m.milestones[0].tasks.push(watcher("w2", "w"))), "task w2 watches w, which is itself a watcher");
        assert!(bad(&|m| m.milestones[0].tasks[1].needs = vec!["r".into()]).starts_with("task w watches r and also needs it done first: a watcher starts beside the task it watches."));
        assert_eq!(bad(&|m| m.milestones[0].tasks[0].needs = vec!["w".into()]), "task w watches r, which needs w done first: a watcher ends after the task it watches");
        // a task of another milestone is not one it can start beside
        let mut d = demo(); d.roles.insert("analyst".into(), role(true)); d.milestones[1].tasks.push(watcher("w", "s1"));
        assert_eq!(d.check_plan().unwrap_err(), "task w watches s1, which is not a task of milestone M2");
        d.milestones[1].tasks[1].watches = "l1".into(); assert_eq!(d.check_plan(), Ok(()));
        // nor is a task of an earlier round of its own milestone: mission_round's rule
        let mut m = rounds(); m.roles.insert("analyst".into(), role(true)); go(&mut m); run(&mut m, "a1"); run(&mut m, "a2"); let before = m.clone();
        assert_eq!(m.add_round("M1", vec![watcher("w", "a1")]).unwrap_err(), "task w watches a1, which is a task of round 1, not of round 2: a watcher is started beside the task it watches, so plan both in one round");
        assert_eq!(m, before, "a refused round changes nothing");
        m.add_round("M1", vec![Task { watches: " b1 ".into(), ..watcher("w", "") }, writes("b1", "schematic", &["a.kicad_sch"])]).unwrap();
        assert_eq!(m.task("w").unwrap().watches, "b1", "the name is kept as the task's id is written"); assert_eq!(m.next(), Next::Dispatch(vec!["b1".into(), "w".into()]));
        // and a fix task watches a fix task of its own fix round only
        run(&mut m, "b1"); run(&mut m, "w"); m.close("M1", vec![]).unwrap(); m.validating("M1", "v1").unwrap(); m.validated("M1", vec!["VAL-SCH-001".into()]).unwrap();
        assert_eq!(m.add_fix("M1", vec![watcher("fw", "b1")]).unwrap_err(), "task fw watches b1, which is a task of the milestone's own plan, not of this fix round: a watcher is started beside the task it watches, so plan both in one round");
        m.add_fix("M1", vec![writes("f1", "schematic", &["a.kicad_sch"]), watcher("fw", "f1")]).unwrap(); assert_eq!(m.next(), Next::Dispatch(vec!["f1".into(), "fw".into()]));
    }
    #[test] fn a_watcher_is_not_woken_for_a_run_that_was_given_up() {
        const AGAIN: &str = "task r, which you watch, is being run again: end your turn. Backplane holds your task and wakes you with its report the moment it ends; check and report then";
        // the run stopped without ending and the person gives it up: nobody is woken, and the watcher watches the new run
        let mut m = routed(2); both(&mut m); m.pause(&brief::idle_why("r")).unwrap();
        assert_eq!(m.person("retry", "r", 0).unwrap(), ["t-r"]);
        assert!(m.wakes().is_empty() && m.outbox.is_empty(), "{:?}", m.outbox); assert_eq!(m.held_why("w").unwrap(), AGAIN);
        assert_eq!(m.next(), Next::Dispatch(vec!["r".into()]), "beside its watcher, which is still at work"); m.started("r", "t-r2").unwrap(); assert!(m.idle(&|t| t == "t-r2").is_empty());
        m.ended("r", true, 1).unwrap(); assert_eq!(m.wakes(), [woke("w", "r", true)]); assert!(m.note_wake("w", &[]));
        assert_eq!((m.outbox[0].key.as_str(), m.outbox[0].from.as_str(), m.outbox[0].msg().as_str()), ("wake-w~1", "t-r2", "t:t-r2:mi-wake-w~1"), "the wake of the new run is a note of its own");
        // a run that failed woke its watcher; run again before that note arrived, the note is dropped and the watcher is held again
        let mut f = routed(2); both(&mut f); f.ended("r", false, 0).unwrap(); assert!(f.note_wake("w", &[])); f.pause(&failed_why("r")).unwrap();
        assert_eq!(f.person("retry", "r", 0).unwrap(), Vec::<String>::new());
        assert!(f.outbox.is_empty() && f.wakes().is_empty() && f.state == State::Running); assert_eq!(f.held_why("w").unwrap(), AGAIN);
        f.started("r", "t-r2").unwrap(); f.ended("r", true, 1).unwrap(); assert!(f.note_wake("w", &[]) && f.outbox[0].key == "wake-w~1");
        // woken for the failed run and still at its check when the task is run again: held again, and woken again when that run ends
        let mut g = routed(2); both(&mut g); g.ended("r", false, 0).unwrap(); assert!(g.note_wake("w", &[])); g.delivered("wake-w"); assert!(!g.held("w"));
        g.retry("r").unwrap(); assert_eq!(g.held_why("w").unwrap(), AGAIN); g.started("r", "t-r2").unwrap(); assert!(g.held("w") && g.wakes().is_empty());
        g.ended("r", true, 1).unwrap(); assert_eq!(g.wakes(), [woke("w", "r", true)]);
        // a watcher that has ended is not started a second time: the new run is watched by nobody
        let mut d = routed(2); both(&mut d); d.ended("r", false, 0).unwrap(); assert!(d.note_wake("w", &[])); d.delivered("wake-w"); d.ended("w", true, 1).unwrap();
        d.retry("r").unwrap(); assert_eq!(d.next(), Next::Dispatch(vec!["r".into()])); d.started("r", "t-r2").unwrap(); assert!(!d.held("w"));
        d.ended("r", true, 1).unwrap(); assert!(d.wakes().is_empty() && !d.note_wake("w", &[])); assert_eq!(d.next(), Next::Validate("M1".into()));
        // a watcher that failed before its wake reached it is owed none; run again after its task has ended, it is a plain check
        let mut x = routed(2); both(&mut x); x.ended("r", true, 1).unwrap(); assert!(x.note_wake("w", &[])); x.ended("w", false, 0).unwrap();
        assert!(x.outbox.is_empty() && x.wakes().is_empty(), "no turn is started in a thread whose task is over");
        x.retry("w").unwrap(); assert_eq!(x.next(), Next::Dispatch(vec!["w".into()])); x.started("w", "t-w2").unwrap();
        assert!(!x.held("w") && x.wakes().is_empty() && x.noted("wake-w~1") && x.outbox.is_empty());
        // every run is counted, one that could not start (it had no thread) too: woken for it, the watcher is held again for the next run
        let mut n = routed(2); both(&mut n); n.ended("r", false, 0).unwrap(); assert!(n.note_wake("w", &[])); n.delivered("wake-w");
        n.retry("r").unwrap(); n.started("r", "").unwrap(); n.ended("r", false, 0).unwrap(); assert!(n.note_wake("w", &[]) && n.outbox[0].key == "wake-w~1"); n.delivered("wake-w~1"); assert!(!n.held("w"));
        n.retry("r").unwrap(); assert!(n.task("r").unwrap().past == ["t-r"] && n.task("r").unwrap().runs == 2, "no thread is made up for the run that had none");
        assert_eq!(n.held_why("w").unwrap(), AGAIN); n.started("r", "t-r3").unwrap(); n.ended("r", true, 1).unwrap();
        assert_eq!(n.wakes(), [woke("w", "r", true)]); assert!(n.note_wake("w", &[]) && n.outbox[0].key == "wake-w~2");
    }
    #[test] fn a_parked_watcher_is_counted_once_and_misses_no_price() {
        let mut m = routed(2); both(&mut m);
        // parked: its first turn has ended and the hub counted it with nothing in it, as it does for a task still at work
        let t = m.tally(&used(&[("t-w", 0, 0, 1, "claude")]));
        assert_eq!(t.by_role["analyst"], row(0, 0, 1, 1, false), "held is not ended: nothing of it is taken for a turn without a price");
        assert_eq!(m.spent_nano(), 0, "and nothing is recorded for it while it is held");
        m.ended("r", true, 100).unwrap(); assert!(m.note_wake("w", &[])); m.delivered("wake-w"); m.ended("w", true, 30).unwrap();
        // the turn it was woken for is a turn of the same thread: one thread, read once
        let rows = [("t-r", 100, 10, 1, "claude"), ("t-w", 30, 3, 2, "claude")]; let t = m.tally(&used(&rows));
        assert_eq!((t.total_nano, t.by_role["analyst"].clone(), t.by_provider["claude"].clone()), (130, row(30, 3, 2, 1, false), row(130, 13, 3, 2, false)));
        assert_eq!(m.threads(), [("layout", "t-r"), ("analyst", "t-w")].map(|(r, t)| (r.to_string(), t.to_string()))); assert_eq!(m.spent_nano(), 130);
    }

    /// the mission planned in rounds (`rounds`), its first task naming two checks of its own
    fn checked() -> Mission { let mut m = rounds(); m.milestones[0].tasks[0].checks = vec!["erc_sheet:/Power Supply/".into(), "outline_closed".into()]; m }
    fn checking(id: &str, checks: &[&str]) -> Task { Task { checks: checks.iter().map(|c| c.to_string()).collect(), ..task(id, "schematic", &[], &[], &[]) } }
    #[test] fn a_check_is_validated_with_the_plan() {
        assert_eq!(CHECKS, ["erc_sheet", "outline_closed", "params_match", "parity_zero", "net", "bom_complete", "gerbers_match"]);
        let known = CHECKS.join(", ");
        let ok = |n: &str, a: &str| Ok((n.to_string(), a.to_string()));
        assert_eq!(check_of(" erc_sheet : /Power Supply/ "), ok("erc_sheet", "/Power Supply/"), "cut at the colon, the spaces around each half dropped");
        assert_eq!(check_of("outline_closed"), ok("outline_closed", "")); assert_eq!(check_of("outline_closed:"), ok("outline_closed", ""));
        assert_eq!(check_of("params_match:mech/case.py"), ok("params_match", "mech/case.py"));
        assert_eq!(check_of("parity_zero"), ok("parity_zero", ""));
        for none in ["", "  ", ":/a/", " : "] { assert_eq!(check_of(none).unwrap_err(), format!("a check has no name (known: {known})"), "{none:?}") }
        assert_eq!(check_of("vibes").unwrap_err(), format!("unknown check vibes (known: {known})"));
        assert_eq!(check_of("Erc_Sheet:/a/").unwrap_err(), format!("unknown check Erc_Sheet (known: {known})"), "a name is written as it is known");
        assert_eq!(check_of("erc_zero").unwrap_err(), format!("unknown check erc_zero (known: {known})"), "a gate is a milestone's, not a task's");
        assert_eq!(check_of("outline_closed:board.kicad_pcb").unwrap_err(), "outline_closed takes no argument: it reads the project's board (the one Backplane's own DRC reads)");
        assert_eq!(check_of("parity_zero:board.kicad_pcb").unwrap_err(), "parity_zero takes no argument: it compares the project's board with the schematic of the same name beside it");
        // in a plan: each of a task's checks must read, and the refusal names the task
        assert_eq!(checked().check_plan(), Ok(()));
        let bad = |c: &[&str]| { let mut m = checked(); m.milestones[0].tasks[0].checks = c.iter().map(|x| x.to_string()).collect(); m.check_plan().unwrap_err() };
        assert_eq!(bad(&["vibes"]), format!("task a1: unknown check vibes (known: {known})"));
        assert_eq!(bad(&["outline_closed", "erc_sheet"]), "task a1: erc_sheet needs the sheet's path as KiCad's ERC names it, by sheet names with a slash at each end: erc_sheet:/Power Supply/ (the root sheet is /)");
        assert_eq!(bad(&[""]), format!("task a1: a check has no name (known: {known})"));
        assert_eq!(bad(&["outline_closed", "erc_sheet:/a/", "outline_closed"]), "task a1: names the check outline_closed twice");
        assert_eq!(bad(&["erc_sheet:/a/", " erc_sheet : /a/ "]), "task a1: names the check erc_sheet : /a/ twice", "however it is spaced");
        let mut two = checked(); two.milestones[0].tasks[0].checks = vec!["erc_sheet:/a/".into(), "erc_sheet:/A/".into(), "erc_sheet:/".into()]; assert_eq!(two.check_plan(), Ok(()), "three sheets are three checks");
        let mut m = checked(); m.milestones[0].tasks[1].checks = vec!["erc_sheet:power".into()]; assert_eq!(m.submit().unwrap_err(), "task a2: erc_sheet needs the sheet's path as KiCad's ERC names it, by sheet names with a slash at each end: erc_sheet:/Power Supply/ (the root sheet is /)"); assert_eq!(m.state, State::Scoping);
        // a round's tasks and a fix round's carry checks too: kept without the spaces around them, blank ones dropped; a bad one refuses the round and changes nothing
        let mut m = checked(); go(&mut m); run(&mut m, "a1"); run(&mut m, "a2");
        assert_eq!(m.add_round("M1", vec![checking("b1", &["erc_sheet:power/"])]).unwrap_err(), "task b1: erc_sheet needs the sheet's path as KiCad's ERC names it, by sheet names with a slash at each end: erc_sheet:/Power Supply/ (the root sheet is /)"); assert!(m.task("b1").is_none() && m.milestones[0].wave == 0);
        m.add_round("M1", vec![checking("b1", &[" erc_sheet : /Power Supply/LDO/ ", " ", "outline_closed"])]).unwrap();
        assert_eq!(m.task("b1").unwrap().checks, ["erc_sheet:/Power Supply/LDO/", "outline_closed"]); run(&mut m, "b1"); m.close("M1", vec![]).unwrap();
        m.validated("M1", vec!["VAL-SCH-001".into()]).unwrap();
        assert_eq!(m.add_fix("M1", vec![checking("f1", &["vibes:1"])]).unwrap_err(), format!("task f1: unknown check vibes (known: {known})")); assert!(m.milestones[0].fixing && m.task("f1").is_none());
        m.add_fix("M1", vec![checking("f1", &[" outline_closed ", ""])]).unwrap(); assert_eq!(m.task("f1").unwrap().checks, ["outline_closed"]);
        assert_eq!(kept_checks(&[" erc_sheet : /a b/ ".to_string(), String::new(), "  ".to_string(), " vibes ".to_string(), "outline_closed:".to_string()]), ["erc_sheet:/a b/", "vibes", "outline_closed"], "one that does not read is kept for the plan's check to refuse");
        // a plan's JSON names them, and a task kept before checks existed has none
        let t: Task = serde_json::from_str(r#"{"id":"a","role":"r","checks":["outline_closed"]}"#).unwrap(); assert_eq!(t.checks, ["outline_closed"]);
        let old: Task = serde_json::from_str(r#"{"id":"a","role":"r"}"#).unwrap(); assert!(old.checks.is_empty());
        let text = serde_json::to_string(&m).unwrap(); assert!(text.contains(r#""checks":["erc_sheet:/Power Supply/","outline_closed"]"#), "{text}"); assert_eq!(serde_json::from_str::<Mission>(&text).unwrap(), m);
    }
    #[test] fn a_sheet_check_needs_its_path_between_slashes() {
        for bad in ["erc_sheet", "erc_sheet:", "erc_sheet:power", "erc_sheet:/power", "erc_sheet:power/", "erc_sheet: Power Supply "] { assert_eq!(check_of(bad).unwrap_err(), "erc_sheet needs the sheet's path as KiCad's ERC names it, by sheet names with a slash at each end: erc_sheet:/Power Supply/ (the root sheet is /)", "{bad}") }
        assert_eq!(check_of("erc_sheet:/a//b/").unwrap_err(), "erc_sheet:/a//b/ has an empty sheet name");
        // the path is the sheet's own: its capitals and inner spaces are kept, and a colon in a sheet's name is part of it
        assert_eq!(check_of("erc_sheet:/Power Supply/LDO/"), Ok(("erc_sheet".to_string(), "/Power Supply/LDO/".to_string())));
        assert_eq!(check_of("erc_sheet:/"), Ok(("erc_sheet".to_string(), "/".to_string())), "the root sheet");
        assert_eq!(check_of("erc_sheet:/USB: host/"), Ok(("erc_sheet".to_string(), "/USB: host/".to_string())), "cut at the first colon only");
    }
    #[test] fn a_failed_check_is_a_name_a_milestone_can_fail_on() {
        assert_eq!(check_name("outline_closed", "pl"), "outline_closed (pl)");
        let mut m = checked(); go(&mut m); run(&mut m, "a1"); run(&mut m, "a2"); m.close("M1", vec![]).unwrap();
        assert_eq!(m.milestones[0].check_names(), ["erc_sheet:/Power Supply/ (a1)", "outline_closed (a1)"]); assert!(m.milestones[1].check_names().is_empty());
        // only a check a task of this milestone names, by its whole name; a stranger is refused in the words it always was
        for x in ["erc_sheet:/Power Supply/ (a2)", "erc_sheet:/Power Supply/", "erc_sheet:/mcu/ (a1)", "outline_closed", "vibes (a1)"] {
            assert_eq!(m.validated("M1", vec![x.to_string()]).unwrap_err(), format!("{x} is neither a gate nor an assertion of the contract")); assert!(!m.milestones[0].fixing && m.milestones[0].round == 0);
        }
        let failed = vec!["erc_sheet:/Power Supply/ (a1)".to_string(), "VAL-SCH-001".to_string()];
        m.validated("M1", failed.clone()).unwrap(); assert_eq!(m.next(), Next::Fix("M1".into(), failed.clone())); assert_eq!(m.milestones[0].failed, failed);
        // the fix note names it and carries its findings; the note's key and the fix round's bookkeeping never read the name
        assert!(m.note_fix("M1", "t-a2", &gates::note(&failed[0], &["Label not connected [label_dangling]: Label 'PSU_DANGLE'".to_string()]))); let n = m.outbox[0].clone();
        assert_eq!((n.key.as_str(), n.msg()), ("M1-r1", "t:t-a2:mi-M1-r1".to_string()));
        assert!(n.text.contains("Milestone M1 failed its validation (fix round 1 of 3): erc_sheet:/Power Supply/ (a1), VAL-SCH-001.\n\nerc_sheet:/Power Supply/ (a1): 1 finding in KiCad's own check of the saved files.\n- Label not connected [label_dangling]: Label 'PSU_DANGLE'\n\nPlan the fixes with `mission_fix`"), "{}", n.text);
        m.delivered("M1-r1"); assert_eq!(m.waits_on_orchestrator(), Some("M1-r1".to_string()));
        m.add_fix("M1", vec![checking("f1", &["erc_sheet:/Power Supply/"])]).unwrap(); assert!(m.outbox.is_empty() && m.noted("M1-r1") && !m.milestones[0].fixing); run(&mut m, "f1");
        // a fix task's own check is a name of its milestone too, and a check that passed the first time may fail the second
        assert_eq!(m.next(), Next::Validate("M1".into())); assert_eq!(m.milestones[0].check_names(), ["erc_sheet:/Power Supply/ (a1)", "outline_closed (a1)", "erc_sheet:/Power Supply/ (f1)"]);
        m.validated("M1", vec!["erc_sheet:/Power Supply/ (f1)".to_string(), "outline_closed (a1)".to_string()]).unwrap(); assert_eq!((m.milestones[0].round, fix_key("M1", m.milestones[0].round)), (2, "M1-r2".to_string()));
        m.add_fix("M1", vec![checking("f2", &[])]).unwrap(); run(&mut m, "f2"); m.validated("M1", vec![]).unwrap(); assert!(m.milestones[0].passed && m.milestones[0].failed.is_empty() && m.at == 1);
    }
    #[test] fn names_with_a_comma_are_told_apart_by_semicolons() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(names(&v(&["erc_zero", "VAL-SCH-001", "outline_closed (pl)"])), "erc_zero, VAL-SCH-001, outline_closed (pl)"); assert_eq!(names(&[]), ""); assert_eq!(names(&v(&["erc_zero"])), "erc_zero");
        assert_eq!(names(&v(&["erc_sheet:/Power, 5V/ (a1)", "erc_zero"])), "erc_sheet:/Power, 5V/ (a1); erc_zero");
        // a sheet's name may hold a comma: every sentence that lists what a milestone failed on then reads with semicolons
        let mut m = checked(); m.max_rounds = 1; m.milestones[0].tasks[0].checks = vec!["erc_sheet:/Power, 5V/".into()]; go(&mut m); run(&mut m, "a1"); run(&mut m, "a2"); m.close("M1", vec![]).unwrap();
        let failed = v(&["erc_sheet:/Power, 5V/ (a1)", "VAL-SCH-001"]); m.validated("M1", failed.clone()).unwrap();
        assert!(m.note_fix("M1", "t-a2", "notes") && m.outbox[0].text.contains("(fix round 1 of 1): erc_sheet:/Power, 5V/ (a1); VAL-SCH-001.\n\nnotes"), "{}", m.outbox[0].text);
        m.delivered("M1-r1"); assert!(brief::again_note(&m, "M1-r1").contains("failed its validation (fix round 1 of 1) and its fixes are not planned: erc_sheet:/Power, 5V/ (a1); VAL-SCH-001. Call `mission_fix` now"), "{}", brief::again_note(&m, "M1-r1"));
        m.add_fix("M1", vec![checking("f1", &[])]).unwrap(); run(&mut m, "f1"); m.validated("M1", failed).unwrap();
        assert_eq!((m.state, m.why.as_str()), (State::Paused, "milestone M1 still fails after 1 fix rounds: erc_sheet:/Power, 5V/ (a1); VAL-SCH-001"));
    }
    #[test] fn a_round_that_ended_owes_its_checks_before_its_note() {
        let mut m = checked(); assert!(m.round_checks().is_empty(), "not approved"); go(&mut m); assert!(m.round_checks().is_empty(), "its tasks are to start");
        m.started("a1", "t-a1").unwrap(); m.started("a2", "t-a2").unwrap(); m.ended("a1", true, 1).unwrap();
        assert!(m.round_checks().is_empty() && m.next() == Next::Wait, "a task of the round is still at work: nothing is checked before the round has ended");
        m.ended("a2", true, 1).unwrap();
        assert_eq!((m.next(), m.round_checks()), (Next::Plan("M1".into()), vec!["a1".to_string()]), "the round has ended: the checks of its tasks that name some are owed");
        // the change that ended the round queues no note, and the mission does not wait on its orchestrator yet, so nobody is reminded of a note that was never sent
        assert!(m.plan_tasks().is_some() && !m.note_plan(&[], "") && m.outbox.is_empty() && m.told.is_empty(), "{m:?}");
        assert!(m.waits_on_orchestrator().is_none() && !m.note_again("plan-M1-w0") && m.outbox.is_empty());
        // a paused mission owes neither the checks nor the note, exactly as it owes no note today; when it goes on it owes both again. A stopped one owes nothing
        let mut p = m.clone(); p.pause("you paused it").unwrap(); assert!(p.round_checks().is_empty() && !p.note_plan(&[], "") && !p.note_plan_checked(&[], "", "x") && p.outbox.is_empty());
        p.resume().unwrap(); assert_eq!(p.round_checks(), ["a1"]); p.pause("you paused it").unwrap(); p.stop().unwrap(); assert!(p.round_checks().is_empty() && !p.note_plan_checked(&[], "", "x") && p.outbox.is_empty());
        // an orchestrator that plans the next round before the checks have run has answered the round: nothing is owed for it any more
        let mut early = m.clone(); early.add_round("M1", vec![task("b1", "schematic", &[], &[], &[])]).unwrap(); assert!(early.round_checks().is_empty() && early.noted("plan-M1-w0") && early.outbox.is_empty());
        // the hub ran them: the note is queued once, with what they found after the reports and before its last words
        let found = brief::check_lines(&["outline_closed (a1)".to_string()], &[("erc_sheet:/Power Supply/ (a1)".to_string(), vec!["Label not connected [label_dangling]: Label 'PSU_DANGLE'".to_string()])], &[]);
        assert!(m.note_plan_checked(&[], "", &found) && !m.note_plan_checked(&[], "", &found) && !m.note_plan(&[], "") && m.outbox.len() == 1, "one note for the round"); let n = m.outbox[0].clone();
        assert_eq!((n.key.as_str(), n.msg()), ("plan-M1-w0", "t:t-a2:mi-plan-M1-w0".to_string()));
        assert!(n.text.contains("--- a2 ---\nNo report, and no last message.\n\nBackplane's own checks of the saved files after this round:\n- erc_sheet:/Power Supply/ (a1): FAILED. 1 finding: Label not connected [label_dangling]: Label 'PSU_DANGLE'\n- outline_closed (a1): passed\n\
            These run again when the milestone is validated; one that fails then sends it back for fixes.\n\nOpen issues not yet answered: none.\nNow either plan the next round"), "{}", n.text);
        // queued, nothing more is owed; delivered, the mission waits on its orchestrator as after any round. A failed check changed nothing else: the milestone is open
        assert!(m.round_checks().is_empty() && m.waits_on_orchestrator().is_none(), "the note's own tries are in charge"); m.delivered("plan-M1-w0");
        assert!(m.round_checks().is_empty()); assert_eq!((m.next(), m.waits_on_orchestrator()), (Next::Plan("M1".into()), Some("plan-M1-w0".to_string()))); assert!(!m.milestones[0].fixing && m.milestones[0].failed.is_empty());
        // only the round that ended: a later round whose tasks name none owes its note at once, as it always did, though a1's checks are still the milestone's
        m.add_round("M1", vec![task("b1", "schematic", &[], &[], &[])]).unwrap(); run(&mut m, "b1");
        assert!(m.round_checks().is_empty() && m.milestones[0].check_names().len() == 2); assert!(m.note_plan(&[], "")); assert_eq!(m.outbox[0].key, "plan-M1-w1");
        // closed, it is validated (every task's checks run again there, the hub's part); the milestone that begins with nothing planned owes no check
        m.close("M1", vec![]).unwrap(); assert!(m.round_checks().is_empty() && m.next() == Next::Validate("M1".into())); m.validated("M1", vec![]).unwrap();
        assert_eq!((m.next(), m.round_checks()), (Next::Plan("M2".into()), vec![])); assert!(m.note_plan(&[], "")); assert_eq!(m.outbox[0].key, "plan-M2-start");
        // and a mission that is done owes none
        m.add_round("M2", vec![Task { checks: vec!["outline_closed".into()], ..task("l1", "layout", &[], &[], &[]) }]).unwrap(); run(&mut m, "l1"); assert_eq!(m.round_checks(), ["l1"]);
        m.close("M2", vec![]).unwrap(); m.validated("M2", vec![]).unwrap(); assert!(m.state == State::Done && m.round_checks().is_empty() && !m.note_plan_checked(&[], "", "x"));
    }
    #[test] fn no_check_is_owed_while_a_watcher_of_the_round_is_held_or_at_work() {
        // a round of a writer and its watcher, both naming checks: a watcher is a task like any other
        let mut m = Mission { id: "m1".into(), thread: "t0".into(), parallel: 2, ..Default::default() };
        m.roles.insert("layout".into(), role(false)); m.roles.insert("analyst".into(), role(true)); m.roles.insert(VALIDATOR.into(), role(true)); m.lock(CONTRACT).unwrap();
        m.milestones = vec![Milestone { id: "M1".into(), open: true, gates: vec![VALIDATOR.into()], covers: vec!["VAL-SCH-001".into(), "VAL-DRC-001".into()],
            tasks: vec![Task { checks: vec!["outline_closed".into()], ..writes("r", "layout", &["board.kicad_pcb"]) }, Task { checks: vec!["erc_sheet:/".into()], ..watcher("w", "r") }], ..Default::default() }];
        assert_eq!(m.check_plan(), Ok(())); go(&mut m); both(&mut m); assert!(m.held("w") && m.round_checks().is_empty());
        // the task it watches has ended: the watcher is still held, then woken and at work. The round has not ended, and nothing is checked
        m.ended("r", true, 1).unwrap(); assert!(m.held("w") && m.next() == Next::Wait && m.round_checks().is_empty(), "held until its wake arrives");
        assert!(m.note_wake("w", &[])); m.delivered("wake-w"); assert!(!m.held("w") && m.next() == Next::Wait && m.round_checks().is_empty() && !m.note_plan(&[], ""), "woken and at work");
        // the watcher has ended, and with it the round: both tasks' checks are owed, then the note
        m.ended("w", true, 1).unwrap(); assert_eq!((m.next(), m.round_checks()), (Next::Plan("M1".into()), vec!["r".to_string(), "w".to_string()]));
        assert!(!m.note_plan(&[], "") && m.note_plan_checked(&[], "", "") && m.round_checks().is_empty()); assert_eq!(m.outbox[0].msg(), "t:t-w:mi-plan-M1-w0");
        // a task of the round that failed: the person is asked, and no check is owed over a round that has not ended well
        let mut f = checked(); go(&mut f); run(&mut f, "a2"); f.started("a1", "t-a1").unwrap(); f.ended("a1", false, 1).unwrap();
        assert!(matches!(f.next(), Next::Ask(_)) && f.round_checks().is_empty()); f.retry("a1").unwrap(); assert!(f.round_checks().is_empty()); run(&mut f, "a1"); assert_eq!(f.round_checks(), ["a1"]);
    }
    #[test] fn a_script_check_needs_a_task_to_compare_with() {
        let mut m = checked(); m.milestones[0].tasks[0].checks = vec!["params_match:mech/case.py".into()];
        assert_eq!(m.check_plan().unwrap_err(), "task a1: params_match compares the script with what the tasks it needs reported, and it needs none");
        m.milestones[0].tasks[1].needs = vec!["a1".into()]; m.milestones[0].tasks[1].checks = vec!["params_match:mech/case.py".into()];
        m.milestones[0].tasks[0].checks.clear();
        assert_eq!(m.check_plan(), Ok(()));
    }
    #[test] fn an_unapproved_mission_can_be_abandoned() {
        let mut m = demo(); assert_eq!(m.state, State::Scoping);
        assert_eq!(m.person("abandon", "other", 0).unwrap_err(), "that button was for an earlier mission of this thread: nothing was changed");
        assert_eq!(m.person("abandon", &m.id.clone(), 0), Ok(vec![]));
        assert_eq!((m.state, m.why.as_str()), (State::Stopped, "abandoned by you")); assert!(m.over());
        assert_eq!(m.abandon().unwrap_err(), "the mission is already stopped");
        let mut a = demo(); a.submit().unwrap(); assert_eq!(a.state, State::Awaiting);
        a.abandon().unwrap(); assert_eq!((a.state, a.why.as_str()), (State::Stopped, "abandoned by you"));
        let mut r = demo(); r.submit().unwrap(); r.approve().unwrap();
        assert!(r.abandon().unwrap_err().contains("already started"));
        r.pause_by("paused by you", true).unwrap();
        assert!(r.abandon().unwrap_err().contains("already started"));
    }
    #[test] fn a_net_check_needs_a_net_and_pins() {
        assert_eq!(check_of("net:GND=U1.4,C3.2"), Ok(("net".to_string(), "GND=U1.4,C3.2".to_string())));
        for bad in ["net", "net:", "net:GND", "net:=U1.4", "net:GND="] {
            assert_eq!(check_of(bad).unwrap_err(), "net needs a net and the pins on it, e.g. net:GND=U1.4,C3.2", "{bad}");
        }
        for bad in ["net:GND=U1", "net:GND=U1.", "net:GND=.4", "net:GND=U1 4.1", "net:GND=U1.4,"] {
            assert!(check_of(bad).unwrap_err().contains("is not a pin (write REF.PIN with the pin's number, e.g. U1.4)"), "{bad}");
        }
    }
    #[test] fn a_bom_check_names_fields_backplane_reads() {
        assert_eq!(check_of("bom_complete:MPN,LCSC"), Ok(("bom_complete".to_string(), "MPN,LCSC".to_string())));
        assert_eq!(check_of("bom_complete").unwrap_err(), "bom_complete needs the fields every part of the BOM must have, e.g. bom_complete:MPN or bom_complete:MPN,LCSC");
        assert_eq!(check_of("bom_complete:MPN,").unwrap_err(), "bom_complete: a field name is missing in \"MPN,\"");
        assert_eq!(check_of("bom_complete:Voltage").unwrap_err(), "bom_complete does not read the field Voltage: it reads MPN, Manufacturer, LCSC, Mouser, DigiKey, Value and Footprint");
        assert_eq!(check_of("bom_complete:MPN,mpn").unwrap_err(), "bom_complete names mpn twice");
    }
    #[test] fn a_gerber_check_names_a_folder_inside_the_project() {
        assert_eq!(check_of("gerbers_match:mfg/gerbers"), Ok(("gerbers_match".to_string(), "mfg/gerbers".to_string())));
        assert_eq!(check_of("gerbers_match:./mfg/gerbers/"), Ok(("gerbers_match".to_string(), "mfg/gerbers".to_string())));
        assert_eq!(kept_checks(&["gerbers_match: ./mfg/gerbers/ ".to_string()]), ["gerbers_match:mfg/gerbers"]);
        assert_eq!(check_of("gerbers_match").unwrap_err(), "gerbers_match needs the folder of the exported files, e.g. gerbers_match:mfg/gerbers");
        for bad in ["gerbers_match:../out", "gerbers_match:/abs/out", "gerbers_match:a\\b", "gerbers_match:C:out", "gerbers_match:./"] {
            assert!(check_of(bad).unwrap_err().contains("must name a folder inside the project"), "{bad}");
        }
    }
    #[test] fn an_unknown_stage_is_refused() {
        for s in STAGES { let mut m = checked(); m.milestones[0].stage = s.into(); assert_eq!(m.check_plan(), Ok(()), "{s}"); }
        let mut m = checked(); m.milestones[0].stage = "firmware".into();
        assert_eq!(m.check_plan().unwrap_err(), "milestone M1: unknown stage firmware: schematic, layout, enclosure or manufacturing");
    }
    #[test] fn sheets_run_together_only_when_asked_and_observed() {
        let mut m = Mission { id: "m1".into(), thread: "t0".into(), parallel: 2, ..Default::default() };
        m.roles.insert("schematic".into(), role(false)); m.roles.insert(VALIDATOR.into(), role(true)); m.lock(CONTRACT).unwrap();
        m.milestones = vec![Milestone { id: "M1".into(), gates: vec![VALIDATOR.into()], tasks: vec![
            Task { asserts: vec!["VAL-SCH-001".into()], ..writes("s1", "schematic", &["power.kicad_sch"]) },
            Task { asserts: vec!["VAL-DRC-001".into()], ..writes("s2", "schematic", &["mcu.kicad_sch"]) }], ..Default::default() }];
        go(&mut m);
        // default: take turns
        assert_eq!(m.next(), Next::Dispatch(vec!["s1".into()]));
        assert_eq!(m.turns(), vec![vec!["s1".to_string(), "s2".to_string()]]);
        // observed without sheets_together: still take turns
        assert!(m.observed(true) && !m.observed(true));
        assert_eq!(m.next(), Next::Dispatch(vec!["s1".into()]));
        // sheets_together without observed: still take turns
        m.sheets_together = true; assert!(m.observed(false));
        assert_eq!(m.next(), Next::Dispatch(vec!["s1".into()]));
        // both asked and observed: different sheets dispatch together!
        assert!(m.observed(true));
        assert_eq!(m.next(), Next::Dispatch(vec!["s1".into(), "s2".into()]));
        assert!(m.turns().is_empty());
        // same sheet still takes turns
        m.milestones[0].tasks[1].files = vec!["power.kicad_sch".into()];
        assert_eq!(m.next(), Next::Dispatch(vec!["s1".into()]));
    }
    #[test] fn a_board_never_runs_together_even_under_coedit() {
        let mut m = Mission { id: "m1".into(), thread: "t0".into(), parallel: 2, sheets_together: true, coedit: true, ..Default::default() };
        m.roles.insert("layout".into(), role(false)); m.roles.insert(VALIDATOR.into(), role(true)); m.lock(CONTRACT).unwrap();
        m.milestones = vec![Milestone { id: "M1".into(), gates: vec![VALIDATOR.into()], tasks: vec![
            Task { asserts: vec!["VAL-SCH-001".into()], ..writes("l1", "layout", &["board.kicad_pcb"]) },
            Task { asserts: vec!["VAL-DRC-001".into()], ..writes("l2", "layout", &["board.kicad_pcb"]) }], ..Default::default() }];
        go(&mut m);
        assert_eq!(m.next(), Next::Dispatch(vec!["l1".into()]));
        assert_eq!(m.turns(), vec![vec!["l1".to_string(), "l2".to_string()]]);
    }
    #[test] fn tally_tracks_spend_by_harness_separately_from_provider() {
        let mut m = Mission { thread: "t0".into(), based: true, base_nano: 100_000_000, base_tokens: 10, base_turns: 1, ..demo() };
        go(&mut m); run(&mut m, "s1"); run(&mut m, "bom");
        let t = m.tally(&|th: &str| match th {
            "t0" => Usage { nano: 300_000_000, tokens: 30, turns: 3, provider: "claude".into(), harness: "claude".into(), busy: false },
            "t-s1" => Usage { nano: 500_000_000, tokens: 50, turns: 2, provider: "antigravity".into(), harness: String::new(), busy: false },
            "t-bom" => Usage { nano: 0, tokens: 40, turns: 1, provider: "testprov".into(), harness: "testcli".into(), busy: false },
            _ => Usage::default(),
        });
        assert_eq!(t.by_harness["claude"], row(200_000_000, 20, 2, 1, false));
        assert_eq!(t.by_harness["agy"], row(500_000_000, 50, 2, 1, false), "empty harness falls back to harness_of(provider)");
        assert_eq!(t.by_harness["testcli"], row(0, 40, 1, 1, true), "explicit CLI harness is kept separately from provider");
        assert_eq!(t.by_provider["testprov"], row(0, 40, 1, 1, true));
        assert_eq!(brief::harness_text(&t), "Antigravity $0.50 \u{b7} Claude Code $0.20 \u{b7} testcli $0.00+");
    }
    #[test] fn record_day_splits_spend_across_utc_days_without_double_counting() {
        let mut m = demo();
        assert_eq!(utc_day(0), "1970-01-01");
        assert_eq!(utc_day(1_793_900_000), "2026-11-05");
        assert_eq!(utc_day(951_782_400), "2000-02-29");
        assert!(m.record_day("2026-12-05", 2 * DOLLAR, 1_796_500_000));
        assert!(!m.record_day("2026-12-05", 2 * DOLLAR, 1_796_500_100), "no delta does not report a change");
        assert!(m.record_day("2026-12-05", 25 * DOLLAR / 10, 1_796_500_200));
        assert!(m.record_day("2026-12-06", 4 * DOLLAR, 1_796_586_400));
        assert!(!m.record_day("2026-12-06", 3 * DOLLAR, 1_796_586_500), "a lower total never shrinks recorded daily spend");
        assert_eq!(m.by_day.get("2026-12-05").copied(), Some(2_500_000_000));
        assert_eq!(m.by_day.get("2026-12-06").copied(), Some(1_500_000_000));
        assert_eq!(m.updated_at, 1_796_586_500);
    }
    #[test] fn rollup_aggregates_missions_across_today_week_and_all_time() {
        // now = 2026-12-06 12:00:00 UTC -> 1_796_558_400
        let now: u64 = 1_796_558_400;
        assert_eq!(utc_day(now), "2026-12-06");
        // m1: active multi-day mission (yesterday $2, today $1.50, live extra $0.50 not yet in by_day -> today $2, week $4)
        let mut m1 = Mission { id: "mi1".into(), brief: "Sensor board".into(), thread: "t1".into(), state: State::Running, budget_nano: 10 * DOLLAR, seen_nano: 4 * DOLLAR, created_at: now - 86_400, updated_at: now, ..Default::default() };
        m1.by_day.insert("2026-12-05".into(), 2 * DOLLAR);
        m1.by_day.insert("2026-12-06".into(), 1_500_000_000);
        let mut t1 = Tally { total_nano: 4 * DOLLAR, ..Default::default() };
        t1.by_role.insert("schematic".into(), row(3 * DOLLAR, 100, 2, 1, false));
        t1.by_role.insert(ORCHESTRATOR.into(), row(DOLLAR, 20, 1, 1, false));
        t1.by_provider.insert("claude".into(), row(4 * DOLLAR, 120, 3, 2, false));
        t1.by_harness.insert("claude".into(), row(4 * DOLLAR, 120, 3, 2, false));

        // m2: finished legacy mission (no by_harness, no by_day, timestamp encoded only in mi<ts>-1 id, 3 days ago -> in 7d window)
        let ts_3d = now - 3 * 86_400;
        let m2 = Mission { id: format!("mi{ts_3d}-1"), brief: "Power supply".into(), thread: "t2".into(), state: State::Done, seen_nano: 2 * DOLLAR, ..Default::default() };
        assert_eq!(mission_at(&m2), ts_3d);
        let mut t2 = Tally { total_nano: 2 * DOLLAR, ..Default::default() };
        t2.by_role.insert("layout".into(), row(2 * DOLLAR, 80, 2, 1, true));
        t2.by_provider.insert("antigravity".into(), row(2 * DOLLAR, 80, 2, 1, true));

        // m3: old mission 10 days ago (outside 7d window, still in all-time)
        let ts_10d = now - 10 * 86_400;
        let m3 = Mission { id: "mi3".into(), brief: "Old case".into(), thread: "t3".into(), state: State::Stopped, seen_nano: 5 * DOLLAR, created_at: ts_10d, updated_at: ts_10d, ..Default::default() };
        let mut t3 = Tally { total_nano: 5 * DOLLAR, ..Default::default() };
        t3.by_role.insert("cad".into(), row(5 * DOLLAR, 200, 4, 1, false));
        t3.by_provider.insert("codex".into(), row(5 * DOLLAR, 200, 4, 1, false));
        t3.by_harness.insert("codex".into(), row(5 * DOLLAR, 200, 4, 1, false));

        let r = rollup(&[(&m1, Some(&t1)), (&m2, Some(&t2)), (&m3, Some(&t3))], now);
        assert_eq!((r.missions, r.active, r.unpriced), (3, 1, true));
        assert_eq!((r.total_nano, r.today_nano, r.week_nano), (11 * DOLLAR, 2 * DOLLAR, 6 * DOLLAR));
        assert_eq!(r.by_harness["codex"].nano, 5 * DOLLAR);
        assert_eq!(r.by_harness["claude"].nano, 4 * DOLLAR);
        assert_eq!(r.by_harness["agy"].nano, 2 * DOLLAR, "legacy tally without by_harness maps provider through harness_of");
        assert!(r.by_harness["agy"].unpriced);
        assert_eq!(r.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["mi3", "mi1", &format!("mi{ts_3d}-1")]);
        assert_eq!(brief::rollup_summary(&r), "3 missions (1 active) \u{b7} All time: $11.00+ \u{b7} Today: $2.00 \u{b7} Last 7 days: $6.00");
        assert_eq!(brief::rollup_harness_text(&r), "Codex CLI $5.00 \u{b7} Claude Code $4.00 \u{b7} Antigravity $2.00+");
        assert_eq!(brief::rollup_role_text(&r), "cad $5.00 \u{b7} layout $2.00+ \u{b7} schematic $3.00 \u{b7} orchestrator $1.00");
    }
    #[test] fn mission_tools_are_scoped_by_role_and_off_by_default() {
        let all = ["mission_create", "mission_contract", "mission_plan", "mission_status", "mission_round", "mission_close", "mission_fix", "mission_verdict", "mission_report", "mission_control"];
        assert!(all.iter().all(|t| !tool_allowed(ToolRole::Off, t)), "normal threads see zero mission tools");
        let allowed = |role| all.iter().copied().filter(|t| tool_allowed(role, t)).collect::<Vec<_>>();
        assert_eq!(allowed(ToolRole::Orchestrator), vec!["mission_create", "mission_contract", "mission_plan", "mission_status", "mission_round", "mission_close", "mission_fix", "mission_control"]);
        assert_eq!(allowed(ToolRole::Worker), vec!["mission_status", "mission_report"]);
        assert_eq!(allowed(ToolRole::Validator), vec!["mission_status", "mission_verdict"]);
        assert_eq!(mode_key("t42"), "mission.mode.t42");
    }
}
