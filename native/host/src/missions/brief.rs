//! What a mission's threads and the person are told: a task's whole brief (a fresh thread knows nothing else), the validator's, the plan as
//! the person approves it, the note a failed validation sends the orchestrator, and a task's report as those after it read it. Pure text
//! from the mission and its contract.
use super::{assert_ids, issue_id, Milestone, Mission, Report, Task, VALIDATOR};

/// The most of one handoff a later task is given. A report is given whole: it was held to REPORT_MAX when it was taken, and one whose
/// text (longer than its JSON by its headings and by the task's id on each open line) would be cut here was refused then (the hub's
/// `mission_report`). A thread's last words (a task that sent no report) are cut here.
pub const HANDOFF: usize = super::REPORT_MAX + 400;
fn cut(t: &str, n: usize) -> String { let t = t.trim(); if t.chars().count() > n { format!("{}\u{2026}", t.chars().take(n).collect::<String>()) } else { t.to_string() } }
fn money(nano: u64) -> String { format!("${:.2}", nano as f64 / 1e9) }

/// The contract's lines that name any of `ids`, as written.
pub fn assertion_lines(contract: &str, ids: &[String]) -> String {
    contract.lines().filter(|l| { let found = assert_ids(l); ids.iter().any(|i| found.contains(i)) }).map(str::trim).collect::<Vec<_>>().join("\n")
}
/// The assertions a milestone's tasks are to make true, each once, in the contract's order.
pub fn milestone_asserts(m: &Mission, ms: &Milestone) -> Vec<String> {
    m.contract.iter().filter(|a| ms.tasks.iter().any(|t| t.asserts.contains(a))).cloned().collect()
}
fn handoff_text(handoffs: &[(String, String)]) -> String {
    handoffs.iter().filter(|(_, t)| !t.trim().is_empty()).map(|(id, t)| format!("--- {id} ---\n{}", cut(t, HANDOFF))).collect::<Vec<_>>().join("\n\n")
}
/// A task's report (`id`: the task's) as the tasks after it, the validator and the orchestrator read it: what it did, the checks it says
/// it ran, the values it names, the files it changed, and what it left open, each numbered `<id>#<n>` so that it can be answered by that
/// name. The checks are marked as the worker's word: nobody is to read "pass" here as Backplane's.
pub fn report_text(r: &Report, id: &str) -> String {
    let mut s = r.summary.trim().to_string();
    if !r.checks.is_empty() {
        s += "\n\nChecks the worker ran (its own word, not verified by Backplane):";
        for c in &r.checks {
            s += &format!("\n- {}: {}", c.name.trim(), c.result.trim());
            for x in [&c.how, &c.evidence] { let x = x.trim().trim_end_matches('.'); if !x.is_empty() { s += &format!(". {x}") } }
        }
    }
    if !r.values.is_empty() { s += &format!("\n\nValues: {}", r.values.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join("; ")) }
    if !r.files.is_empty() { s += &format!("\n\nFiles it changed: {}", r.files.join(", ")) }
    if !r.issues.is_empty() {
        s += "\n\nStill open:";
        for (n, x) in r.issues.iter().enumerate() { s += &format!("\n- {}: {}", issue_id(id, n + 1), x.trim()) }
    }
    s
}

/// A task's first message: the mission in a line, the one task, the files it may write, the assertions it answers for, and what the tasks
/// before it handed off (`handoffs`: task id and its report, or its last words when it sent none).
pub fn task_prompt(m: &Mission, contract: &str, t: &Task, handoffs: &[(String, String)]) -> String {
    let mut s = format!("[Backplane mission {}] You are doing one task of a larger mission, in a fresh thread. Do this task only, then stop.\n\nMission: {}\n\nTask {} (role {}){}\n\n{}",
        m.id, m.brief.trim(), t.id, t.role, if t.title.trim().is_empty() { String::new() } else { format!(": {}", t.title.trim()) }, t.prompt.trim());
    if !t.files.is_empty() { s += &format!("\n\nFiles you may write: {}. Write no other design file: other tasks hold them.", t.files.join(", ")) }
    let a = assertion_lines(contract, &t.asserts);
    if !a.is_empty() { s += &format!("\n\nYour work must make these assertions of the validation contract true. A read-only validator that did not do this work checks them after you:\n{a}") }
    let h = handoff_text(handoffs);
    if !h.is_empty() { s += &format!("\n\nHandoffs from the tasks this one builds on:\n\n{h}") }
    s += "\n\nBefore you end, call mission_report: a short summary, every check you ran with how you ran it and what it showed, any value a later task needs by name, and anything still open. The tasks after this one and the validator are given that report, not your last message. Your report is recorded as your word; Backplane and a validator check the work itself.";
    s += "\n\nWhen you are done, end with a short handoff as your last message: what you changed, the files you touched, the checks you ran and what they said, and any open risk. If you sent no report, it is all the next task sees of this one.";
    s
}

/// The validator's first message. `handoffs`: what the milestone's tasks said they did (to be checked, not believed). `checked`: the gates
/// Backplane ran itself and found passing; the milestone's other checks are the validator's to run.
pub fn validator_prompt(m: &Mission, contract: &str, ms: &Milestone, handoffs: &[(String, String)], checked: &[String]) -> String {
    let checks: Vec<&str> = ms.gates.iter().map(String::as_str).filter(|g| *g != VALIDATOR && !checked.iter().any(|c| c == g)).collect();
    let mut s = format!("[Backplane mission {}] You are the validator of milestone {}{}. You did not do this work and you cannot change it: this thread is read-only. Judge it; do not fix it.\n\nMission: {}",
        m.id, ms.id, if ms.title.trim().is_empty() { String::new() } else { format!(" ({})", ms.title.trim()) }, m.brief.trim());
    if !checked.is_empty() { s += &format!("\n\nBackplane ran these checks itself on the saved files and they pass: {}. Do not run them again.", checked.join(", ")) }
    if !checks.is_empty() {
        s += &format!("\n\nFirst run these checks yourself with Backplane's tools, and report by its name each one that does not pass: {}. (erc_zero: the schematic's ERC has no error. drc_zero: the board's DRC has no error. unrouted_zero: no connection is left unrouted. gerber_clean: the fab outputs match the board as it is.)", checks.join(", "));
    }
    let a = assertion_lines(contract, &milestone_asserts(m, ms));
    if !a.is_empty() { s += &format!("\n\nThen check each of these assertions against the design as it is now:\n{a}") }
    let h = handoff_text(handoffs);
    if !h.is_empty() { s += &format!("\n\nWhat the tasks say they did (check it, do not take it on trust):\nReports are the workers' own words. Verify, do not trust them.\n\n{h}") }
    s += "\n\nFinish by calling `mission_verdict` once: `failed` lists every check name and assertion id that does not hold (an empty list when all hold), and `notes` says for each what is wrong and where. Fail what you could not verify.";
    s
}

/// The plan as the person is asked to approve it.
pub fn plan_summary(m: &Mission) -> String {
    let tasks: usize = m.milestones.iter().map(|x| x.tasks.len()).sum();
    let mut s = format!("Start this mission? {} milestone{}, {} task{}, {} assertion{} in the contract. Budget: {}. Up to {} fix round{} per milestone, then it pauses for you.",
        m.milestones.len(), if m.milestones.len() == 1 { "" } else { "s" }, tasks, if tasks == 1 { "" } else { "s" }, m.contract.len(), if m.contract.len() == 1 { "" } else { "s" },
        if m.budget_nano > 0 { money(m.budget_nano) } else { "no cap of its own".to_string() }, m.rounds(), if m.rounds() == 1 { "" } else { "s" });
    s += "\n\nRoles:";
    for (name, r) in &m.roles {
        let mut bits = vec![if r.model.is_empty() { r.provider.clone() } else { format!("{} / {}", r.provider, r.model) }];
        if !r.effort.is_empty() { bits.push(r.effort.clone()) } if !r.speed.is_empty() { bits.push(r.speed.clone()) } if r.read_only { bits.push("read-only".into()) }
        s += &format!("\n- {name}: {}", bits.join(" \u{b7} "));
    }
    for ms in &m.milestones {
        s += &format!("\n\n{}{}: {}", ms.id, if ms.title.trim().is_empty() { String::new() } else { format!(" {}", ms.title.trim()) },
            ms.tasks.iter().map(|t| format!("{} ({})", if t.title.trim().is_empty() { t.id.as_str() } else { t.title.trim() }, t.role)).collect::<Vec<_>>().join(", "));
        if !ms.gates.is_empty() { s += &format!("\nGates: {}", ms.gates.join(", ")) }
    }
    s
}

/// What the orchestrator is told when a milestone fails its validation and has a fix round left.
pub fn fix_note(m: &Mission, ms: &Milestone, notes: &str) -> String {
    format!("[Backplane mission {}] Milestone {} failed its validation (fix round {} of {}): {}.\n\n{}\n\nPlan the fixes with `mission_fix`: small tasks, each naming the files it writes and the assertions it fixes. Do not make the fixes yourself.",
        m.id, ms.id, ms.round, m.rounds(), ms.failed.join(", "), if notes.trim().is_empty() { "The validator gave no notes." } else { notes.trim() })
}
/// What the person reads when a note did not reach a thread of the mission (`to`) in all its tries, and the mission paused for it.
pub fn lost_note(to: &str, key: &str) -> String {
    format!("Mission paused: Backplane could not deliver a note to this mission's thread {to} after {} tries ({key}). Open that thread, then resume the mission.", super::NOTE_TRIES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::missions::{Ran, Role};
    const CONTRACT: &str = "# Contract\n- VAL-SCH-001: every IC has decoupling.\n  - VAL-DRC-001: DRC is clean.\n- VAL-FAB-001: gerbers match.";
    fn mission() -> Mission {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut m = Mission { id: "mi1".into(), brief: " A 4-layer sensor board. ".into(), budget_nano: 12_500_000_000, ..Default::default() };
        m.roles.insert("schematic".into(), Role { provider: "claude".into(), model: "opus".into(), effort: "high".into(), ..Default::default() });
        m.roles.insert(VALIDATOR.into(), Role { provider: "codex".into(), read_only: true, ..Default::default() });
        m.contract = assert_ids(CONTRACT);
        m.milestones = vec![Milestone { id: "M1".into(), title: "Schematic".into(), gates: v(&["erc_zero", VALIDATOR]), tasks: vec![
            Task { id: "s1".into(), role: "schematic".into(), title: "Power".into(), prompt: " Draw the 3V3 rail. ".into(), files: v(&["a.kicad_sch"]), asserts: v(&["VAL-DRC-001", "VAL-SCH-001"]), ..Default::default() },
            Task { id: "s2".into(), role: "schematic".into(), prompt: "MCU".into(), needs: v(&["s1"]), ..Default::default() }], ..Default::default() }];
        m
    }
    #[test] fn a_task_is_told_only_its_own_part() {
        let m = mission(); let t = &m.milestones[0].tasks[0]; let p = task_prompt(&m, CONTRACT, t, &[]);
        assert!(p.starts_with("[Backplane mission mi1] You are doing one task"), "{p}");
        assert!(p.contains("Mission: A 4-layer sensor board.\n\nTask s1 (role schematic): Power\n\nDraw the 3V3 rail."), "{p}");
        assert!(p.contains("Files you may write: a.kicad_sch.") && p.contains("- VAL-SCH-001: every IC has decoupling.\n- VAL-DRC-001: DRC is clean."), "its assertions, as the contract writes them, in its order: {p}");
        assert!(!p.contains("VAL-FAB-001") && !p.contains("Handoffs from") && p.ends_with("the next task sees of this one."), "{p}");
        let (report, last) = (p.find("Before you end, call mission_report: a short summary, every check you ran").expect("it is told to report"), p.find("When you are done, end with a short handoff").unwrap());
        assert!(report < last && p.contains("Your report is recorded as your word; Backplane and a validator check the work itself."), "the report is asked for before the last words: {p}");
        let long = "x".repeat(HANDOFF + 50);
        let p2 = task_prompt(&m, CONTRACT, &m.milestones[0].tasks[1], &[("s1".into(), long), ("s0".into(), "  ".into())]);
        assert!(p2.contains("Task s2 (role schematic)\n\nMCU") && p2.contains("--- s1 ---\n") && !p2.contains("--- s0 ---") && !p2.contains("Files you may write"), "{p2}");
        assert!(p2.contains(&format!("{}\u{2026}", "x".repeat(HANDOFF))) && !p2.contains(&"x".repeat(HANDOFF + 1)), "a handoff is cut to its limit");
    }
    #[test] fn the_validator_is_told_to_judge_and_not_to_fix() {
        let m = mission(); let p = validator_prompt(&m, CONTRACT, &m.milestones[0], &[("s1".into(), "drew it".into())], &[]);
        assert!(p.contains("validator of milestone M1 (Schematic)") && p.contains("read-only") && p.contains("report by its name each one that does not pass: erc_zero."), "{p}");
        assert!(p.contains("VAL-SCH-001") && p.contains("VAL-DRC-001") && !p.contains("VAL-FAB-001"), "only what this milestone answers for: {p}");
        assert!(p.contains("--- s1 ---\ndrew it") && p.contains("calling `mission_verdict` once") && p.contains("Fail what you could not verify."), "{p}");
        assert!(p.contains("do not take it on trust):\nReports are the workers' own words. Verify, do not trust them.\n\n--- s1 ---"), "{p}");
        assert_eq!(milestone_asserts(&m, &m.milestones[0]), ["VAL-SCH-001", "VAL-DRC-001"]);
        // what Backplane checked itself is not run again
        let q = validator_prompt(&m, CONTRACT, &m.milestones[0], &[], &["erc_zero".to_string()]);
        assert!(q.contains("Backplane ran these checks itself on the saved files and they pass: erc_zero. Do not run them again.") && !q.contains("First run these checks yourself"), "{q}");
        assert!(!p.contains("Backplane ran these checks itself"));
    }
    #[test] fn the_person_approves_a_plan_they_can_read() {
        let s = plan_summary(&mission());
        assert!(s.starts_with("Start this mission? 1 milestone, 2 tasks, 3 assertions in the contract. Budget: $12.50. Up to 3 fix rounds per milestone"), "{s}");
        assert!(s.contains("- schematic: claude / opus \u{b7} high") && s.contains("- validator: codex \u{b7} read-only"), "{s}");
        assert!(s.contains("M1 Schematic: Power (schematic), s2 (schematic)\nGates: erc_zero, validator"), "{s}");
        let mut free = mission(); free.budget_nano = 0; assert!(plan_summary(&free).contains("Budget: no cap of its own."));
    }
    #[test] fn a_failed_validation_asks_for_fix_tasks() {
        let mut m = mission(); m.milestones[0].round = 1; m.milestones[0].failed = vec!["erc_zero".into(), "VAL-SCH-001".into()];
        let n = fix_note(&m, &m.milestones[0], " U3 has no 100n. ");
        assert!(n.contains("Milestone M1 failed its validation (fix round 1 of 3): erc_zero, VAL-SCH-001.\n\nU3 has no 100n.\n\nPlan the fixes with `mission_fix`"), "{n}");
        assert!(fix_note(&m, &m.milestones[0], "").contains("The validator gave no notes."));
    }
    #[test] fn report_text_marks_checks_as_the_workers_word() {
        let mut r = Report { summary: " Drew the 3V3 rail. ".into(), ..Default::default() };
        assert_eq!(report_text(&r, "s1"), "Drew the 3V3 rail.", "a report of a summary alone is the summary");
        r.checks = vec![Ran { name: "erc".into(), how: "kicad_edit run_erc.".into(), result: "pass".into(), evidence: "0 errors, 2 warnings".into() }, Ran { name: "rail voltage".into(), result: "not_run".into(), ..Default::default() }];
        r.values.insert("vout".into(), "3.3 V".into()); r.values.insert("regulator".into(), "AP2112K-3.3".into());
        r.files = vec!["power.kicad_sch".into(), "sym/reg.kicad_sym".into()]; r.issues = vec!["C4 has no footprint yet".into(), " The inductor is a guess. ".into()];
        assert_eq!(report_text(&r, "s1"), "Drew the 3V3 rail.\n\nChecks the worker ran (its own word, not verified by Backplane):\n- erc: pass. kicad_edit run_erc. 0 errors, 2 warnings\n- rail voltage: not_run\n\n\
            Values: regulator = AP2112K-3.3; vout = 3.3 V\n\nFiles it changed: power.kicad_sch, sym/reg.kicad_sym\n\nStill open:\n- s1#1: C4 has no footprint yet\n- s1#2: The inductor is a guess.");
        // it is the handoff the next task and the validator are given, under the task's heading, and it is not cut: a report at its limit fits
        let m = mission(); let p = task_prompt(&m, CONTRACT, &m.milestones[0].tasks[1], &[("s1".into(), report_text(&r, "s1"))]);
        assert!(p.contains("--- s1 ---\nDrew the 3V3 rail.\n\nChecks the worker ran (its own word, not verified by Backplane):\n- erc: pass.") && p.contains("\n- s1#2: The inductor is a guess.\n\nBefore you end, call mission_report"), "{p}");
        let v = validator_prompt(&m, CONTRACT, &m.milestones[0], &[("s1".into(), report_text(&r, "s1"))], &[]);
        assert!(v.contains("Reports are the workers' own words. Verify, do not trust them.\n\n--- s1 ---\nDrew the 3V3 rail.") && v.contains("Values: regulator = AP2112K-3.3; vout = 3.3 V"), "{v}");
        let mut big = Report { summary: "x".repeat(crate::missions::REPORT_SUMMARY), issues: vec!["y".repeat(crate::missions::REPORT_ISSUE); crate::missions::REPORT_ISSUES], ..Default::default() };
        big.checks = vec![Ran { name: "c".into(), how: "h".into(), result: "pass".into(), evidence: "e".repeat(100) }; crate::missions::REPORT_CHECKS];
        for i in 0.. { big.values.insert(format!("k{i:02}"), "v".repeat(40)); if big.check(true).is_err() { big.values.remove(&format!("k{i:02}")); break } }
        assert!(big.check(true).is_ok() && big.values.len() > 5, "{}", big.values.len()); let t = report_text(&big, "a-long-task-id"); assert!(t.chars().count() <= HANDOFF, "{}", t.chars().count());
        assert!(task_prompt(&m, CONTRACT, &m.milestones[0].tasks[1], &[("s1".into(), t.clone())]).contains(&t), "the whole report is in the brief");
    }
    #[test] fn a_lost_note_says_which_thread_to_open() {
        assert_eq!(lost_note("t7", "M1-r1"), "Mission paused: Backplane could not deliver a note to this mission's thread t7 after 5 tries (M1-r1). Open that thread, then resume the mission.");
    }
}
