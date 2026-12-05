//! Missions: long work run as a plan the hub schedules, not as one long conversation. A mission has a contract (numbered assertions,
//! written and locked before any work), roles (which agent, model, effort and speed does what, and which roles are read-only), and
//! milestones of small tasks. Each task runs in a fresh thread; when a milestone's tasks are done its gates run and a read-only validator
//! judges the contract's assertions; what fails comes back as fix tasks, a bounded number of rounds, before the next milestone starts.
//!
//! This file is the pure core: the mission as data, the checks a plan must pass, the transitions, and `next`, which says what the hub
//! does now. It starts no thread and reads no file; the hub's tools drive it (and keep it in the log) and are not in this file.
#![allow(dead_code)] // a few readers are for the client's view of a mission, which is not in this change
pub mod brief;
pub mod gates;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The gates a milestone may name. `erc_zero`, `drc_zero` and `unrouted_zero` are Backplane's own checks (gates.rs: no agent runs);
/// `gerber_clean` is checked by the validator, and `validator` is the read-only agent's verdict.
pub const GATES: [&str; 5] = ["erc_zero", "drc_zero", "unrouted_zero", "gerber_clean", VALIDATOR];
/// The role that judges a milestone, and the gate that asks for it. It must be read-only.
pub const VALIDATOR: &str = "validator";
/// Fix rounds a milestone gets before the mission pauses for the person, when the mission names none.
pub const MAX_ROUNDS: u32 = 3;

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
    /// the files it writes: two tasks that name the same file never run together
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
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Milestone {
    pub id: String,
    #[serde(default)] pub title: String,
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
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State { #[default] Scoping, Awaiting, Running, Paused, Done }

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
    #[serde(default)] pub roles: BTreeMap<String, Role>,
    /// the locked contract's assertion ids, in its order (empty: not locked yet)
    #[serde(default)] pub contract: Vec<String>,
    #[serde(default)] pub milestones: Vec<Milestone>,
    /// the milestone at work (index)
    #[serde(default)] pub at: usize,
    /// what the mission may spend (0: no cap of its own; the thread and plan guardrails still apply)
    #[serde(default)] pub budget_nano: u64,
    /// 0: MAX_ROUNDS
    #[serde(default)] pub max_rounds: u32,
    /// tasks at work at once (0: 1)
    #[serde(default)] pub parallel: usize,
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
    /// tasks are at work, or the mission is not running: nothing to start
    Wait,
    /// the person decides (the reason, as they read it)
    Ask(String),
    Done,
}

fn norm(f: &str) -> String { f.trim().replace('\\', "/").to_lowercase() }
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

impl Mission {
    pub fn rounds(&self) -> u32 { if self.max_rounds == 0 { MAX_ROUNDS } else { self.max_rounds } }
    pub fn spent_nano(&self) -> u64 { self.milestones.iter().flat_map(|m| &m.tasks).map(|t| t.spent_nano).sum() }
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
        for m in &self.milestones {
            if m.id.trim().is_empty() { return Err("a milestone has no id".into()) }
            if m.tasks.is_empty() { return Err(format!("milestone {} has no task", m.id)) }
            for g in &m.gates { if !GATES.contains(&g.as_str()) { return Err(format!("milestone {} names an unknown gate {g} (known: {})", m.id, GATES.join(", "))) } }
            if m.gates.iter().any(|g| g == VALIDATOR) && !self.roles.get(VALIDATOR).is_some_and(|r| r.read_only) { return Err(format!("milestone {} asks for the validator: give a read-only role named {VALIDATOR}", m.id)) }
            let here: BTreeSet<&str> = m.tasks.iter().map(|t| t.id.as_str()).collect();
            for t in &m.tasks {
                if t.id.trim().is_empty() { return Err(format!("a task of milestone {} has no id", m.id)) }
                let Some(r) = self.roles.get(&t.role) else { return Err(format!("task {} names an unknown role {:?}", t.id, t.role)) };
                if r.read_only && !t.files.is_empty() { return Err(format!("task {} writes files but its role {} is read-only", t.id, t.role)) }
                for a in &t.asserts { if !self.contract.contains(a) { return Err(format!("task {} names {a}, which the contract does not have", t.id)) } covered.insert(a.as_str()); }
                for n in &t.needs { if n == &t.id || !(here.contains(n.as_str()) || earlier.contains(n.as_str())) { return Err(format!("task {} needs {n}, which is not a task of its milestone or an earlier one", t.id)) } }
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

    /// What the hub does now. It never starts two tasks that write the same file, never more than `parallel`, and no task before what it needs.
    pub fn next(&self) -> Next {
        match self.state { State::Done => return Next::Done, State::Running => {} _ => return Next::Wait }
        let Some(m) = self.milestones.get(self.at) else { return Next::Done };
        if self.budget_nano > 0 && self.spent_nano() >= self.budget_nano { return Next::Ask("the mission's budget is spent".into()) }
        if let Some(t) = m.tasks.iter().find(|t| t.state == TaskState::Failed) { return Next::Ask(format!("task {} failed", t.id)) }
        let at_work: Vec<&Task> = m.tasks.iter().filter(|t| t.state == TaskState::Running).collect();
        let mut held: BTreeSet<String> = at_work.iter().flat_map(|t| t.files.iter().map(|f| norm(f))).collect();
        let room = self.parallel.max(1).saturating_sub(at_work.len()); let mut go = vec![];
        for t in m.tasks.iter().filter(|t| t.state == TaskState::Pending) {
            if go.len() >= room { break }
            if !t.needs.iter().all(|n| self.task(n).is_some_and(|x| x.state == TaskState::Done)) { continue }
            let fs: Vec<String> = t.files.iter().map(|f| norm(f)).collect();
            if fs.iter().any(|f| held.contains(f)) { continue }
            held.extend(fs); go.push(t.id.clone());
        }
        if !go.is_empty() { return Next::Dispatch(go) }
        if !at_work.is_empty() { return Next::Wait }
        if m.tasks.iter().all(|t| t.state == TaskState::Done) { return if m.fixing { Next::Fix(m.id.clone(), m.failed.clone()) } else if !m.validator.is_empty() { Next::Wait } else { Next::Validate(m.id.clone()) } }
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
    pub fn pause(&mut self, why: &str) -> Result<(), String> { self.running()?; self.state = State::Paused; self.why = why.to_string(); Ok(()) }
    pub fn resume(&mut self) -> Result<(), String> { if self.state != State::Paused { return Err("the mission is not paused".into()) } self.state = State::Running; self.why.clear(); Ok(()) }

    /// A task's thread was started.
    pub fn started(&mut self, task: &str, thread: &str) -> Result<(), String> {
        self.running()?;
        let t = self.task_mut(task).ok_or_else(|| format!("no task {task}"))?;
        if t.state != TaskState::Pending { return Err(format!("task {task} is not waiting to start")) }
        t.state = TaskState::Running; t.thread = thread.to_string(); Ok(())
    }
    /// A task's thread ended, and what it spent. Recorded whatever the mission's state: work that was at work when it paused still ends.
    pub fn ended(&mut self, task: &str, ok: bool, spent_nano: u64) -> Result<(), String> {
        let t = self.task_mut(task).ok_or_else(|| format!("no task {task}"))?;
        if t.state != TaskState::Running { return Err(format!("task {task} is not at work")) }
        t.state = if ok { TaskState::Done } else { TaskState::Failed }; t.spent_nano = spent_nano; Ok(())
    }
    /// A failed task is to run again, in a fresh thread.
    pub fn retry(&mut self, task: &str) -> Result<(), String> {
        let t = self.task_mut(task).ok_or_else(|| format!("no task {task}"))?;
        if t.state != TaskState::Failed { return Err(format!("task {task} did not fail")) }
        t.state = TaskState::Pending; t.thread.clear(); Ok(())
    }
    /// The milestone at work was validated: `failed` is every gate that did not pass and every assertion the validator failed. Nothing failed:
    /// the next milestone, or the mission is done. Otherwise a fix round, or, the rounds used up, the person.
    pub fn validated(&mut self, milestone: &str, failed: Vec<String>) -> Result<(), String> {
        self.running()?; let rounds = self.rounds();
        let m = self.milestones.get_mut(self.at).filter(|m| m.id == milestone).ok_or_else(|| format!("{milestone} is not the milestone at work"))?;
        if m.fixing || !m.tasks.iter().all(|t| t.state == TaskState::Done) { return Err(format!("milestone {milestone} still has work to do")) }
        if let Some(x) = failed.iter().find(|f| !GATES.contains(&f.as_str()) && !self.contract.contains(*f)) { return Err(format!("{x} is neither a gate nor an assertion of the contract")) }
        m.validator.clear();
        if failed.is_empty() {
            m.passed = true; m.failed.clear(); self.at += 1;
            if self.at >= self.milestones.len() { self.state = State::Done }
            return Ok(())
        }
        m.round += 1; m.failed = failed; m.fixing = true;
        if m.round > rounds { self.state = State::Paused; self.why = format!("milestone {milestone} still fails after {rounds} fix rounds: {}", m.failed.join(", ")); }
        Ok(())
    }
    /// The milestone at work is being judged by `thread`: its tasks are done and no validation is out.
    pub fn validating(&mut self, milestone: &str, thread: &str) -> Result<(), String> {
        self.running()?;
        let m = self.milestones.get_mut(self.at).filter(|m| m.id == milestone).ok_or_else(|| format!("{milestone} is not the milestone at work"))?;
        if m.fixing || !m.validator.is_empty() || !m.tasks.iter().all(|t| t.state == TaskState::Done) { return Err(format!("milestone {milestone} is not ready to be validated")) }
        m.validator = thread.to_string(); Ok(())
    }
    /// The validation that was out gave no verdict (its thread ended or could not start): the milestone can be validated again.
    pub fn unjudged(&mut self, thread: &str) -> bool {
        match self.milestones.get_mut(self.at).filter(|m| !m.validator.is_empty() && m.validator == thread) { Some(m) => { m.validator.clear(); true } None => false }
    }
    /// The task a thread runs or ran.
    pub fn task_of(&self, thread: &str) -> Option<&Task> { if thread.is_empty() { None } else { self.milestones.iter().flat_map(|m| &m.tasks).find(|t| t.thread == thread) } }
    /// The orchestrator's fix tasks for the failed validation of the milestone at work. The plan's rules hold for them too.
    pub fn add_fix(&mut self, milestone: &str, tasks: Vec<Task>) -> Result<(), String> {
        self.running()?;
        if tasks.is_empty() { return Err("a fix round needs at least one task".into()) }
        let mut next = self.clone();
        let m = next.milestones.get_mut(self.at).filter(|m| m.id == milestone && m.fixing).ok_or_else(|| format!("milestone {milestone} is not waiting for fix tasks"))?;
        let round = m.round;
        m.tasks.extend(tasks.into_iter().map(|t| Task { state: TaskState::Pending, thread: String::new(), spent_nano: 0, round, ..t }));
        m.fixing = false;
        next.check_plan()?; *self = next; Ok(())
    }
}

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
        assert!(bad(&|m| m.milestones[0].tasks[0].role = VALIDATOR.into()).contains("is read-only"), "a read-only role writes no file");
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
    #[test] fn a_mission_is_kept_as_json_and_reads_back_the_same() {
        let mut m = demo(); m.submit().unwrap(); m.approve().unwrap(); m.started("s1", "t1").unwrap();
        let text = serde_json::to_string(&m).unwrap(); assert!(text.contains("\"state\":\"running\"") && text.contains("\"read_only\":true"), "{text}");
        assert_eq!(serde_json::from_str::<Mission>(&text).unwrap(), m);
        let small: Mission = serde_json::from_str(r#"{"id":"m2","roles":{"validator":{"provider":"claude"}}}"#).unwrap(); assert_eq!((small.state, small.rounds()), (State::Scoping, MAX_ROUNDS));
    }
}
