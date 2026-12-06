//! What a mission's threads and the person are told: a task's whole brief (a fresh thread knows nothing else), the validator's, the plan as
//! the person approves it, the note a failed validation sends the orchestrator, the note that hands it a round's reports and asks for the
//! next round, the reminder of a note it did not answer, what the hub's tick says when a mission would otherwise sit, a task's report
//! as those after it read it, and what the mission spent and has left, in words. Pure text from the mission and its contract.
use super::{assert_ids, doc_key, issue_id, names, Milestone, Mission, Next, Report, Rollup, Row, Said, Tally, Task, TaskState, NOTE_MAX, ORCHESTRATOR, VALIDATOR};
use serde_json::Value;

/// The most of one handoff a later task is given. A report is given whole: it was held to REPORT_MAX when it was taken, and one whose
/// text (longer than its JSON by its headings and by the task's id on each open line) would be cut here was refused then (the hub's
/// `mission_report`). A thread's last words (a task that sent no report) are cut here.
pub const HANDOFF: usize = super::REPORT_MAX + 400;
fn cut(t: &str, n: usize) -> String { let t = t.trim(); if t.chars().count() > n { format!("{}\u{2026}", t.chars().take(n).collect::<String>()) } else { t.to_string() } }
/// Dollars as the person reads them, to the cent.
pub fn money(nano: u64) -> String { format!("${:.2}", nano as f64 / 1e9) }

/// The contract's lines that name any of `ids`, as written.
pub fn assertion_lines(contract: &str, ids: &[String]) -> String {
    contract.lines().filter(|l| { let found = assert_ids(l); ids.iter().any(|i| found.contains(i)) }).map(str::trim).collect::<Vec<_>>().join("\n")
}
/// The assertions a milestone answers for: those its tasks are to make true and those it covers as a whole, each once, in the contract's order.
pub fn milestone_asserts(m: &Mission, ms: &Milestone) -> Vec<String> {
    m.contract.iter().filter(|a| ms.covers.contains(a) || ms.tasks.iter().any(|t| t.asserts.contains(a))).cloned().collect()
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
    if !t.files.is_empty() {
        s += &format!("\n\nFiles you may write: {}. Write no other design file: other tasks hold them.", t.files.join(", "));
        // a board or schematic is kept to its task by the hub itself (Mission::may_write): said, so that a refusal is no surprise
        let kind = |ext: &str| t.files.iter().any(|f| doc_key(f).ends_with(ext));
        if kind(".kicad_sch") || kind(".kicad_pcb") { s += " Backplane refuses a KiCad write outside them." }
        if kind(".kicad_sch") { s += " A sheet is written through its root schematic, which counts as one of them." }
    }
    let a = assertion_lines(contract, &t.asserts);
    if !a.is_empty() { s += &format!("\n\nYour work must make these assertions of the validation contract true. A read-only validator that did not do this work checks them after you:\n{a}") }
    let h = handoff_text(handoffs);
    if !h.is_empty() { s += &format!("\n\nHandoffs from the tasks this one builds on:\n\n{h}") }
    // a watcher is told what it watches and that it is held: its first turn observes or ends, and its check comes with its wake
    if let Some(x) = m.task(&t.watches).filter(|_| !t.watches.is_empty()) { s += &format!("\n\n{}", watcher_part(x)) }
    let stage = m.milestones.iter().find(|ms| ms.tasks.iter().any(|x| x.id == t.id)).map(|ms| ms.stage.as_str()).unwrap_or("");
    let writer = !m.roles.get(&t.role).is_some_and(|r| r.read_only);
    let pb = playbook(stage, writer);
    if !pb.is_empty() { s += &format!("\n\n{pb}") }
    if m.sheets_together && m.coedit && writer && t.files.iter().any(|f| doc_key(f).ends_with(".kicad_sch")) {
        s += "\n\nOther sheets are being edited at the same time. Touch only your sheet; do not annotate or run whole-schematic commands.";
    }
    s += "\n\nBefore you end, call mission_report: a short summary, every check you ran with how you ran it and what it showed, any value a later task needs by name, and anything still open. The tasks after this one and the validator are given that report, not your last message. Your report is recorded as your word; Backplane and a validator check the work itself.";
    s += "\n\nWhen you are done, end with a short handoff as your last message: what you changed, the files you touched, the checks you ran and what they said, and any open risk. If you sent no report, it is all the next task sees of this one.";
    s
}
/// What a watcher's brief says of the task it watches (`x`, as the mission has it when the watcher starts). At work: where it works,
/// that the watcher may look on or simply end its turn, and that Backplane holds its task and wakes it, so it neither polls nor
/// reports before that. Already ended (no room beside it, or a mission that runs one task at a time): the watcher is a plain check,
/// and what the task said is among its handoffs.
fn watcher_part(x: &Task) -> String {
    let name = if x.title.trim().is_empty() { format!("task {}", x.id) } else { format!("task {} ({})", x.id, cut(&one_line(&x.title), 80)) };
    if matches!(x.state, TaskState::Done | TaskState::Failed) {
        return format!("You are the watcher of {name}, which has already ended ({}): there is nothing to wait for. You change nothing. Do your check now, from the files as they are saved; what {} said, if anything, is among the handoffs above.", state_word(x.state), x.id)
    }
    let (at, look) = if x.thread.is_empty() { ("is about to start".to_string(), "") } else { (format!("is at work now in thread {}", x.thread), " If there is something to observe, call thread_wait on that thread (at most 240 s a call). Otherwise end your turn:") };
    format!("You are the watcher of {name}, which {at}. You change nothing.{}{} Backplane holds your task and wakes you the moment {} ends, with its report. Do not call wake_on. What follows about mission_report is for when you have been woken and have done your check, from the files as they are saved: before that it is refused.",
        look, if look.is_empty() { " End your turn:" } else { "" }, x.id)
}
/// What a watcher is told, in its own thread, when the task it watches (`x`) has ended: how it ended, what it said (`said`: its report,
/// or its last message when it sent none), and that the watcher's check is due now. It starts the turn the watcher checks in. A
/// long last message is cut and says so.
pub fn wake_note(m: &Mission, w: &Task, x: &Task, said: Option<&Said>) -> String {
    let ok = x.state == TaskState::Done;
    let head = format!("[Backplane mission {}] Task {}{} has ended ({}).", m.id, x.id, if x.title.trim().is_empty() { String::new() } else { format!(" ({})", cut(&one_line(&x.title), 80)) }, if ok { "done" } else { "failed" });
    let tail = if ok { format!("Now do your check, from the files as they are saved, and call mission_report with what you found. You are task {} and you change nothing.", w.id) }
        else { format!("It did not finish its work, and the mission asks the person whether it is run again. Now check what it left, from the files as they are saved, and call mission_report with what you found. You are task {} and you change nothing. If {} is run again before you have reported, Backplane holds your task again and wakes you when that run ends.", w.id, x.id) };
    let body = match said {
        Some((_, Some(r), _)) => format!("Its report:\n{}", report_text(r, &x.id)),
        Some((_, None, words)) if !words.trim().is_empty() => format!("It sent no report. Its last message: {}", words.trim()),
        _ => "It sent no report and left no last message.".to_string(),
    };
    format!("{head}\n\n{}\n\n{tail}", held(body, head.chars().count() + tail.chars().count()))
}

/// The validator's first message. `handoffs`: what the milestone's tasks said they did (to be checked, not believed). `checked`: the gates
/// Backplane ran itself and found passing, and the checks of the milestone's tasks it found passing; the milestone's other gates are
/// the validator's to run.
pub fn validator_prompt(m: &Mission, contract: &str, ms: &Milestone, handoffs: &[(String, String)], checked: &[String]) -> String { validator_prompt_unread(m, contract, ms, handoffs, checked, &[]) }
/// What the checks a task may name mean, for a validator that is handed one Backplane could not read.
const CHECKS_MEAN: &str = "(erc_sheet:<sheet>: KiCad's ERC has no error on that sheet. outline_closed: the board has one closed outline on Edge.Cuts. params_match:<script.py>: the script assigns the numbers the tasks it needs reported. parity_zero: the board matches the schematic of its own name. net:<NET>=<REF.PIN>,<REF.PIN>: those pins are on that net in the schematic. bom_complete:<field>[,<field>]: every fitted part has each named BOM field. gerbers_match:<folder>: the fab files in that folder match a fresh export of the saved board. A check's name is all of it, with the task in brackets.)";
/// Stage-specific worker guidance inserted into `task_prompt` before the report sentence. Pure text, no behaviour.
pub fn playbook(stage: &str, writer: bool) -> &'static str {
    match (stage, writer) {
        ("schematic", true) => "Use the kicad-schematic skill. Edit through the root schematic with sheet: \"Name\"; never write KiCad files as text. One writer works on the schematic at a time, so do only your sheet.",
        ("layout", true) => "One writer on the board. Take a checkpoint before a large change. An autoroute is one kicad_edit route call of at most 60 s; repeat calls rather than asking for longer.",
        _ => "",
    }
}
/// Stage-specific planning guidance for the orchestrator, appended to `plan_summary`, `round_note`, and `start_note` when a milestone names a stage.
pub fn stage_hint(stage: &str) -> &'static str {
    match stage {
        "schematic" => "Round 1: one scaffold task owns the root: sheet symbols, hierarchical labels, power names, a reference range per sheet. Then one task per sheet, each with erc_sheet for its sheet; they take turns. Beside each writer put read-only analysts: pin tables from datasheets, part choices, interface review.",
        "layout" => "Round 1: a placer writes; beside it read-only analysts for footprints against datasheets, stackup and net widths, and a second opinion on placement. Then answer their issues. Then a router with a watcher (watches) that compares against the checkpoint when it ends. Name outline_closed on the first board task; close on drc_zero and unrouted_zero.",
        "enclosure" => "A read-only measurer reports the board's numbers as values (outline, holes, connectors, tallest part) and a read-only designer the case's (wall, clearance, lid). One CAD writer types exactly those values into the script and names params_match.",
        "manufacturing" => "A read-only parts analyst reports reference to part number and stock as values while an outputs writer exports Gerbers, drill and positions into its own folder and names gerbers_match. Part numbers are then written to the schematic by one task (fields only), and the BOM export needs it (bom_complete).",
        _ => "",
    }
}
/// The most of the reason a check could not be read that the validator's brief carries (characters).
const UNREAD_WHY: usize = 300;
/// The same, for a milestone some of whose tasks' checks Backplane could not read (`unread`: each by its name, with why). Nothing is
/// assumed passed: each is handed to the validator by its name, to check itself and to fail by that name. (A gate Backplane could not
/// read needs no word here: every gate that is not in `checked` is the validator's already.)
pub fn validator_prompt_unread(m: &Mission, contract: &str, ms: &Milestone, handoffs: &[(String, String)], checked: &[String], unread: &[(String, String)]) -> String {
    let checks: Vec<&str> = ms.gates.iter().map(String::as_str).filter(|g| *g != VALIDATOR && !checked.iter().any(|c| c == g)).collect();
    let mut s = format!("[Backplane mission {}] You are the validator of milestone {}{}. You did not do this work and you cannot change it: this thread is read-only. Judge it; do not fix it.\n\nMission: {}",
        m.id, ms.id, if ms.title.trim().is_empty() { String::new() } else { format!(" ({})", ms.title.trim()) }, m.brief.trim());
    if !checked.is_empty() { s += &format!("\n\nBackplane ran these checks itself on the saved files and they pass: {}. Do not run them again.", names(checked)) }
    if !checks.is_empty() {
        s += &format!("\n\nFirst run these checks yourself with Backplane's tools, and report by its name each one that does not pass: {}. (erc_zero: the schematic's ERC has no error. drc_zero: the board's DRC has no error. unrouted_zero: no connection is left unrouted. gerber_clean: the fab outputs match the board as it is.)", checks.join(", "));
    }
    if !unread.is_empty() {
        s += "\n\nBackplane could not read these checks itself, so nothing is assumed passed. Check each one yourself and report by its name each one that does not pass or that you could not check:";
        for (name, why) in unread { s += &format!("\n- {name}: {}", cut(&one_line(why), UNREAD_WHY)) }
        s += &format!("\n{CHECKS_MEAN}");
    }
    let a = assertion_lines(contract, &milestone_asserts(m, ms));
    if !a.is_empty() { s += &format!("\n\nThen check each of these assertions against the design as it is now:\n{a}") }
    let h = handoff_text(handoffs);
    if !h.is_empty() { s += &format!("\n\nWhat the tasks say they did (check it, do not take it on trust):\nReports are the workers' own words. Verify, do not trust them.\n\n{h}") }
    let e = earlier_lines(ms);
    if ms.open && !e.is_empty() { s += &format!("\n\nThis milestone was planned in rounds. The tasks before those above, whose work is part of what you judge:\n{e}") }
    if !ms.dismissed.is_empty() {
        s += "\n\nThe orchestrator dismissed these reported issues. Judge each dismissal; a wrong one fails the assertion it touches:";
        let raised = ms.raised();
        for d in &ms.dismissed { s += &format!("\n- {}{}: {}", d.issue, raised.iter().find(|(id, ..)| *id == d.issue).map(|(_, _, x)| format!(" ({})", x.trim())).unwrap_or_default(), d.why.trim()) }
    }
    s += "\n\nFinish by calling `mission_verdict` once: `failed` lists every check name and assertion id that does not hold (an empty list when all hold), and `notes` says for each what is wrong and where. Fail what you could not verify.";
    s
}

/// The plan as the person is asked to approve it.
pub fn plan_summary(m: &Mission) -> String {
    let tasks: usize = m.milestones.iter().map(|x| x.tasks.len()).sum();
    let mut s = format!("Start this mission? {} milestone{}, {} task{}, {} assertion{} in the contract. Budget: {}. Up to {} fix round{} per milestone, then it pauses for you.",
        m.milestones.len(), if m.milestones.len() == 1 { "" } else { "s" }, tasks, if tasks == 1 { "" } else { "s" }, m.contract.len(), if m.contract.len() == 1 { "" } else { "s" },
        if m.budget_nano > 0 { money(m.budget_nano) } else { "no cap of its own".to_string() }, m.rounds(), if m.rounds() == 1 { "" } else { "s" });
    // the count above is of the tasks planned so far: the person is told where more will come, and how far that can go
    if m.milestones.iter().any(|x| x.open) { s += &format!(" The milestones planned in rounds get more tasks as the work goes: at most {} round{} each.", m.waves(), if m.waves() == 1 { "" } else { "s" }) }
    s += "\n\nRoles:";
    for (name, r) in &m.roles {
        let mut bits = vec![if r.model.is_empty() { r.provider.clone() } else { format!("{} / {}", r.provider, r.model) }];
        if !r.effort.is_empty() { bits.push(r.effort.clone()) } if !r.speed.is_empty() { bits.push(r.speed.clone()) } if r.read_only { bits.push("read-only".into()) }
        s += &format!("\n- {name}: {}", bits.join(" \u{b7} "));
    }
    // what a role names is what its threads run, to the end: said, so that a task that waits or fails at a provider's limit is no surprise
    s += "\nRoles are pinned: a thread that meets its provider's limit waits for the reset or fails; it is never moved to another provider or model.";
    if m.sheets_together { s += "\nSheets are drawn at the same time while KiCad is open on this project (co-editing); one at a time otherwise."; }
    // what the budget is held against is more than the tasks: said, so that a pause for it is no surprise
    if m.budget_nano > 0 { s += "\n\nThe budget counts every thread of the mission: its tasks, its validators and this thread since the mission was created. Backplane reads it at least once a minute, so a turn at work may pass it before the mission pauses." }
    for ms in &m.milestones {
        // a watcher is shown as one: it runs beside the task it names and checks it when that ends. That task is named as this line names it
        let shown = |t: &Task| if t.title.trim().is_empty() { t.id.clone() } else { t.title.trim().to_string() };
        let tasks = ms.tasks.iter().map(|t| format!("{} ({}{})", shown(t), t.role, if t.watches.is_empty() { String::new() } else { format!(", watches {}", ms.tasks.iter().find(|o| o.id == t.watches).map(shown).unwrap_or_else(|| t.watches.clone())) })).collect::<Vec<_>>().join(", ");
        // a milestone planned in rounds: the person approves its bound and what it answers for, not tasks that are not planned yet
        let what = if ms.open && ms.tasks.is_empty() { format!("planned in rounds when it is reached (at most {}); answers for {}", m.waves(), ms.covers.join(", ")) }
            else if ms.open { format!("planned in rounds (at most {}); first round: {tasks}", m.waves()) } else { tasks };
        s += &format!("\n\n{}{}{}: {what}", ms.id, if ms.title.trim().is_empty() { String::new() } else { format!(" {}", ms.title.trim()) }, if ms.stage.is_empty() { String::new() } else { format!(" [{}]", ms.stage) });
        if !ms.gates.is_empty() { s += &format!("\nGates: {}", ms.gates.join(", ")) }
        let hint = stage_hint(&ms.stage);
        if !hint.is_empty() { s += &format!("\nStage guidance: {hint}") }
    }
    let turns = m.turns();
    if !turns.is_empty() { s += &format!("\n\nOne at a time (same document): {}", turns_text(&turns)) }
    s
}
/// The tasks that will take turns (`Mission::turns`) in a line: a group's ids with commas, the groups with semicolons.
pub fn turns_text(groups: &[Vec<String>]) -> String { groups.iter().map(|g| g.join(", ")).collect::<Vec<_>>().join("; ") }
/// What the orchestrator is told, with the answer to a plan, a round or fixes, of the tasks among them that will take turns ("" when
/// none will): it asked for them side by side, and they will not run so. A group of three or more may hold two tasks that share no
/// document, each kept from a third (`Mission::turns`): said, so that the first sentence is not read as more than it is.
pub fn turns_note(groups: &[Vec<String>]) -> String {
    if groups.is_empty() { return String::new() }
    let some = if groups.iter().any(|g| g.len() > 2) { " In a group of three or more, two tasks that share no document may still run together." } else { "" };
    format!("These tasks write the same document and will run one after the other: {}. A task that names no files counts as writing every document. Analysts with a read-only role run beside them.{some}", turns_text(groups))
}

/// What the orchestrator is told when a milestone fails its validation and has a fix round left.
pub fn fix_note(m: &Mission, ms: &Milestone, notes: &str) -> String {
    format!("[Backplane mission {}] Milestone {} failed its validation (fix round {} of {}): {}.\n\n{}\n\nPlan the fixes with `mission_fix`: small tasks, each naming the files it writes and the assertions it fixes. Do not make the fixes yourself.",
        m.id, ms.id, ms.round, m.rounds(), names(&ms.failed), if notes.trim().is_empty() { "The validator gave no notes." } else { notes.trim() })
}
/// What the person reads when a note did not reach a thread of the mission (`to`) in all its tries, and the mission paused for it.
pub fn lost_note(to: &str, key: &str) -> String {
    format!("Mission paused: Backplane could not deliver a note to this mission's thread {to} after {} tries ({key}). Open that thread to see what keeps it, then press Resume in this thread's panel: the note is sent again. {PANEL_STOP}", super::NOTE_TRIES)
}

/// What the orchestrator is told when it has not answered the note `key` (`Mission::waits_on_orchestrator`; sent once, by the hub's
/// tick): the mission and the milestone, exactly which tool the mission waits for, where what it needs for the call is, and how to hand
/// the decision to the person. Empty: the mission does not wait for its orchestrator.
pub fn again_note(m: &Mission, key: &str) -> String {
    let Some(ms) = m.milestones.get(m.at) else { return String::new() };
    let name = format!("milestone {}{}", ms.id, if ms.title.trim().is_empty() { String::new() } else { format!(" ({})", ms.title.trim()) });
    let had = ms.rounds_had();
    let (what, call, has) = match m.next() {
        // a mission that still failed after its last fix round paused, and was resumed for one more: its count is past the limit
        Next::Fix(_, failed) => (format!("{name} failed its validation ({}) and its fixes are not planned: {}", if ms.round <= m.rounds() { format!("fix round {} of {}", ms.round, m.rounds()) } else { format!("fix round {}, past the {} this mission allows", ms.round, m.rounds()) }, names(&failed)),
            "Call `mission_fix` now: small tasks, each naming the files it writes and the assertions it fixes. Do not make the fixes yourself.", "what failed and why"),
        Next::Plan(_) if ms.tasks.is_empty() => (format!("{name} has begun and nothing is planned for it"),
            "Call mission_round now with its first round: small tasks, each naming its files and what it needs. Do not do the work yourself.", "what was delivered before it"),
        Next::Plan(_) if had >= m.waves() => (format!("round {had} of {name} has ended, the last this mission allows it, and the milestone is not closed"),
            "Call mission_close now so it is checked and validated: every open issue dismissed with a reason.", "the round's reports"),
        Next::Plan(_) => (format!("round {had} of {name} has ended and nothing was planned after it"),
            "Call mission_round now to plan the next round, or mission_close when the milestone's work is done, so it is checked and validated. Do not do the work yourself.", "the round's reports"),
        _ => return String::new(),
    };
    // the earlier note is named only when it reached this thread: a mission resumed at a fix round was sent none
    let earlier = if m.told.iter().any(|k| k == key) { format!(" Backplane's earlier note in this thread has {has}.") } else { String::new() };
    format!("[Backplane mission {}] Reminder: {what}. {call}{earlier} If you cannot go on, say why in your reply and the mission will pause for the person.", m.id)
}
/// A mission whose orchestrator answered neither a note nor its reminder pauses for the person: the reason kept in `why`, and the line
/// the person reads in the orchestrator's thread. The orchestrator may resume it (mission_control), so the line says to tell it; and
/// so may the person, from the panel, which has it reminded once more. None: the mission does not wait for its orchestrator.
pub fn silent(m: &Mission) -> Option<(String, String)> {
    let ms = m.milestones.get(m.at)?;
    let (left, not) = match m.next() {
        Next::Fix(..) => (format!("fix round {} of milestone {} is not planned", ms.round, ms.id), format!("planned fix tasks for milestone {}", ms.id)),
        Next::Plan(_) if ms.tasks.is_empty() => (format!("round 1 of milestone {} is not planned", ms.id), format!("planned the first round of milestone {}", ms.id)),
        Next::Plan(_) if ms.rounds_had() >= m.waves() => (format!("milestone {} is not closed after its last round", ms.id), format!("closed milestone {}", ms.id)),
        Next::Plan(_) => (format!("round {} of milestone {} is not planned", ms.rounds_had() + 1, ms.id), format!("planned the next round of milestone {}", ms.id)),
        _ => return None,
    };
    Some((format!("the orchestrator did not answer: {left}"), format!("Mission paused: its orchestrator has not {not}. Tell it to in this thread; the mission goes on when it has resumed it (mission_control) and done so. Or press Resume in this thread's panel: it is reminded once more. {PANEL_STOP}")))
}
/// Why a mission pauses over a task whose thread stopped without ending, as it is kept in `why`. The words "task <id> " name the task
/// to whatever offers it again.
pub fn idle_why(task: &str) -> String { format!("task {task} stopped without ending") }
/// What the person reads then, in the orchestrator's thread. The task is still at work by the mission's record: it ends when its thread
/// ends a turn (the orchestrator has no id to cancel it by: task_cancel wants the hub's task id, which a mission never hands it), and
/// the mission is then resumed, by the person in the panel or by the orchestrator. Or the person gives that run up: Retry on the
/// task's row starts it again in a fresh thread (`Mission::person`).
pub fn idle_note(task: &str) -> String {
    format!("Mission paused: {} (its thread is idle). Open its thread to see why. The mission goes on when that thread has ended a turn (send it a message) and the mission is then resumed: Resume in this thread's panel, or the agent in this thread (mission_control). Or press Retry on the task's row there: it is run again in a fresh thread. {PANEL_STOP}", idle_why(task))
}
/// How every line about a pause ends, for the person: the one way out that is not going on.
pub const PANEL_STOP: &str = "Stop there ends the mission for good.";
/// What the person reads in the orchestrator's thread when the mission pauses over what `Mission::next` asks them (`why`, kept in the
/// paused mission `m`): what they can do about it in this thread's panel. A spent budget is raised there, to the figure the button
/// names (`Mission::raise_to`); a failed task is run again there, on its own row; anything else is resumed there.
pub fn paused_note(m: &Mission, why: &str) -> String {
    let failed = m.milestones.iter().flat_map(|x| &x.tasks).any(|t| t.state == TaskState::Failed && super::failed_why(&t.id) == why);
    let can = if why == super::BUDGET_WHY { format!("Raise budget in this thread's panel sets it to {} and the mission goes on.", money(m.raise_to())) }
        else if failed { "Retry on the task's row in this thread's panel runs it again in a fresh thread, and so can the agent in this thread (mission_control).".to_string() }
        else { "Resume in this thread's panel sets it going again, and so can the agent in this thread (mission_control).".to_string() };
    format!("Mission paused: {why}. {can} {PANEL_STOP}")
}
/// What the person reads when the mission pauses over something a resume has tried again (`then`: what resuming does, as "checks the
/// milestone again").
pub fn resume_note(why: &str, then: &str) -> String {
    format!("Mission paused: {why}. Resume in this thread's panel {then}, and so can the agent in this thread (mission_control). {PANEL_STOP}")
}
/// What the person reads when a milestone still fails after its last fix round (`why`: the pause's reason; `by` and `notes`: who
/// judged it and what they said).
pub fn judged_note(why: &str, by: &str, notes: &str) -> String {
    format!("Mission paused: {why}. Resume in this thread's panel allows it one more fix round, and so can the agent in this thread (mission_control). {PANEL_STOP} {by}: {}", notes.trim())
}
/// What the person reads in the orchestrator's thread after they acted on the mission from the panel (`action`, `value`: as
/// `Mission::person` took them; `m`: the mission after it; `stopped`: how many threads are being stopped). Said as a plain line of
/// the hub's, which starts no turn: the orchestrator is not told. A pause while a milestone is being judged says what it costs: a
/// paused mission takes no verdict (`Mission::validated`), so one that arrives meanwhile is lost and the validation is run again.
pub fn person_note(m: &Mission, action: &str, value: &str, stopped: usize) -> String {
    let on = if m.state == super::State::Paused { format!(" The mission is still paused: {}.", m.why) } else { " The mission goes on.".to_string() };
    match action {
        "pause" => {
            let judging = m.milestones.get(m.at).is_some_and(|x| !x.validator.is_empty());
            format!("Mission paused by you: no new task starts, and what is at work still ends.{} Resume in this thread's panel sets it going again; only you resume it. Stop there ends it for good.", if judging { " A verdict that arrives while it is paused is not taken: the milestone is validated again after you resume." } else { "" })
        }
        "resume" => "Mission resumed by you.".to_string(),
        "retry" => format!("Task {} runs again in a fresh thread, as you asked.{on}", cut(&one_line(value), 60)),
        "budget" => format!("Budget raised to {}.{on}", money(m.budget_nano)),
        "abandon" => "Mission abandoned by you before it started. This thread may start a new mission when you ask for one.".to_string(),
        _ => format!("Mission stopped by you: nothing more of it runs.{} This thread may start a new mission when you ask for one.", match stopped { 0 => String::new(), 1 => " Its thread at work is being stopped.".to_string(), n => format!(" Its {n} threads at work are being stopped.") }),
    }
}
/// What the person reads, once, when a task's thread waits for its provider (`reason`: its resume record's): the task has not stopped,
/// and the mission is not stuck.
pub fn provider_note(task: &str, reason: &str) -> String {
    let r = one_line(reason); let r = r.trim_end_matches('.');
    if r.is_empty() { format!("Mission task {task} waits for its provider.") } else { format!("Mission task {task} waits for its provider: {}.", cut(r, 300)) }
}
/// What the person reads when a task ended, not done, while its thread was held at its provider's limit: which role could not run, by
/// its name, what the role is pinned to (`target`: the provider and model its thread runs, as the wait's record names them) and the
/// provider's own reason. A mission's thread is never moved to another provider or model (`pin_key`), so this is where it stops; the
/// line that pauses the mission over the failed task follows and says how it is run again. `signin`: the wait was for the person
/// to sign the account in again (the record says so), not for a limit: no reset will come, and the line says what will help.
pub fn pinned_note(t: &Task, target: &str, reason: &str, signin: bool) -> String {
    pinned(&format!("Mission task {}", t.id), &t.role, target, reason, signin, "Run it again when the provider has reset, or start a new mission with another role for this work.", "run the task again.")
}
/// The same for the validator of a milestone, whose thread is pinned as a task's is: its role is named too. The line that pauses
/// the mission over the validator that gave no verdict follows; a fresh validator starts when the mission is resumed.
pub fn pinned_validator_note(milestone: &str, target: &str, reason: &str, signin: bool) -> String {
    pinned(&format!("The validator of milestone {milestone}"), VALIDATOR, target, reason, signin, "Resume the mission when the provider has reset: a fresh validator starts.", "resume the mission: a fresh validator starts.")
}
/// `what` stopped while its pinned thread was held: at its provider's limit (then `reset`: what to do once the provider has reset),
/// or over a sign-in that expired (then `signed`: what to do once the person has signed the account in again).
fn pinned(what: &str, role: &str, target: &str, reason: &str, signin: bool, reset: &str, signed: &str) -> String {
    let (to, r) = (one_line(target), one_line(reason)); let (to, r) = (to.trim_end_matches('/'), r.trim_end_matches('.'));
    let to = if to.is_empty() { "its provider" } else { to };
    if signin { return format!("{what} stopped: the sign-in of its provider's account expired. Its role {role} is pinned to {to}; it was not moved to another provider. Sign that account in again, then {signed}") }
    format!("{what} stopped at its provider's limit. Its role {role} is pinned to {to}: {}; it was not moved to another provider. {reset}", if r.is_empty() { "no reason was given".to_string() } else { cut(r, 300) })
}

/// The most of the line about spend a note carries (characters), and the most accounts the words about what is left name.
const SPEND_LINE: usize = 600;
const LEFT_ROWS: usize = 8;
/// What each role's threads spent, in a line, as the person reads it in the mission's panel: the working roles by name, then the
/// validators, then the orchestrator's own thread. A `+` after a figure: turns of that role were not priced by their provider, so it
/// used more than the dollars say (never shown as free).
pub fn spend_text(t: &Tally) -> String {
    role_rows_text(&t.by_role)
}
fn role_rows_text(by_role: &std::collections::BTreeMap<String, Row>) -> String {
    let last = [VALIDATOR, ORCHESTRATOR];
    let row = |name: &str, r: &Row| format!("{name} {}{}", money(r.nano), if r.unpriced { "+" } else { "" });
    let mut parts: Vec<String> = by_role.iter().filter(|(k, _)| !last.contains(&k.as_str())).map(|(k, r)| row(k, r)).collect();
    for k in last { if let Some(r) = by_role.get(k) { parts.push(row(k, r)) } }
    if parts.is_empty() { "no thread has run yet".to_string() } else { parts.join(" \u{b7} ") }
}
/// Human-readable CLI harness label for a harness key (`by_harness`).
pub fn harness_label(key: &str) -> &str {
    match key.trim() {
        "claude" => "Claude Code",
        "codex" => "Codex CLI",
        "grok" => "Grok CLI",
        "muse" => "Muse Code",
        "agy" | "antigravity" => "Antigravity",
        "opencode" => "OpenCode",
        "pi" => "Pi",
        "omp" => "Oh My Pi",
        other => other,
    }
}
fn harness_rows_text(by_harness: &std::collections::BTreeMap<String, Row>) -> String {
    if by_harness.is_empty() { return "no thread has run yet".to_string() }
    let mut entries: Vec<(&str, &Row)> = by_harness.iter().map(|(k, r)| (harness_label(k), r)).collect();
    entries.sort_by(|a, b| b.1.nano.cmp(&a.1.nano).then(a.0.cmp(b.0)));
    entries.into_iter().map(|(lbl, r)| format!("{lbl} {}{}", money(r.nano), if r.unpriced { "+" } else { "" })).collect::<Vec<_>>().join(" \u{b7} ")
}
/// What each CLI harness spent in one mission, ordered by dollars descending.
pub fn harness_text(t: &Tally) -> String { harness_rows_text(&t.by_harness) }
/// What each CLI harness spent across all missions in a rollup, ordered by dollars descending.
pub fn rollup_harness_text(r: &Rollup) -> String { harness_rows_text(&r.by_harness) }
/// What each role spent across all missions in a rollup (working roles, then validator, then orchestrator).
pub fn rollup_role_text(r: &Rollup) -> String { role_rows_text(&r.by_role) }
/// One-line cross-mission spend summary: count, active count, all-time, today, and last 7 days.
pub fn rollup_summary(r: &Rollup) -> String {
    let plus = if r.unpriced { "+" } else { "" };
    let count = if r.active > 0 {
        format!("{} mission{} ({} active)", r.missions, if r.missions == 1 { "" } else { "s" }, r.active)
    } else {
        format!("{} mission{}", r.missions, if r.missions == 1 { "" } else { "s" })
    };
    format!("{count} \u{b7} All time: {}{plus} \u{b7} Today: {} \u{b7} Last 7 days: {}", money(r.total_nano), money(r.today_nano), money(r.week_nano))
}
/// What each account of `left` (`Mission::left`) has left, a part each: its provider (with the account's label where the mission runs
/// on two accounts of one provider), then the percent its provider reports as left, rounded down, or "not reported" where there is
/// no such number: a figure is never made up. `sep` stands between the name and the figure.
fn left_parts(left: &[Value], sep: &str) -> Vec<String> {
    let of = |r: &Value, k: &str| r[k].as_str().unwrap_or("").trim().to_string();
    let mut out: Vec<String> = left.iter().take(LEFT_ROWS).map(|r| {
        let p = of(r, "provider");
        let name = if left.iter().filter(|x| of(x, "provider") == p).count() > 1 && !of(r, "label").is_empty() { format!("{p} ({})", cut(&one_line(&of(r, "label")), 30)) } else { p };
        let what = match r["remainingPercent"].as_f64() { Some(x) => format!("{}%", x.clamp(0.0, 100.0).floor() as u64), None => "not reported".to_string() };
        format!("{name}{sep}{what}{}", if r["held"] == true { " (on hold)" } else { "" })
    }).collect();
    if left.len() > LEFT_ROWS { out.push(format!("and {} more", left.len() - LEFT_ROWS)) }
    out
}
/// What is left, in a line, as the person reads it in the mission's panel: of the budget (what the mission knows it spent taken off;
/// "no budget cap" for a mission without one), then of each account its roles run on (`left`: `Mission::left`).
pub fn left_text(m: &Mission, left: &[Value]) -> String {
    let budget = if m.budget_nano > 0 { format!("budget {}", money(m.budget_nano.saturating_sub(m.spent_all()))) } else { "no budget cap".to_string() };
    std::iter::once(budget).chain(left_parts(left, " ")).collect::<Vec<_>>().join(" \u{b7} ")
}
/// The line a round's note carries after its reports: what the mission's threads have spent so far (`t`: the hub's reading now)
/// against its budget, and what the accounts its roles run on have left (`left`: `Mission::left`), so that the orchestrator plans
/// the next round knowing both. Dollars are API-equivalent; a `+` says turns were not priced, and the line says what it means. An
/// account whose provider reports nothing reads "not reported".
pub fn spend_line(m: &Mission, t: &Tally, left: &[Value]) -> String {
    let plus = t.by_role.values().any(|r| r.unpriced);
    let mut s = format!("Spent so far: {}{} {}.", money(t.total_nano.max(m.spent_all())), if plus { "+" } else { "" }, if m.budget_nano > 0 { format!("of {}", money(m.budget_nano)) } else { "(no cap of its own)".to_string() });
    if plus { s += " The + says some turns were not priced by their provider." }
    let parts = left_parts(left, ": ");
    s += &if parts.is_empty() { " Left: not reported.".to_string() } else { format!(" Left: {}.", parts.join(", ")) };
    s
}
/// The line about spend as a note carries it (`spend`: `spend_line`, or "" for none): on one line, held to SPEND_LINE, a paragraph
/// of its own after the note's reports and before the part that ends it, so the instruction stays the note's last word.
fn spend_part(spend: &str) -> String { let s = cut(&one_line(spend), SPEND_LINE); if s.is_empty() { s } else { format!("{s}\n\n") } }

/// The most of one report a round's note carries (characters): three reports at their limit are more than a note holds.
pub const ROUND_REPORT: usize = 3500;
/// The most of a task's summary in the note that begins a milestone with nothing planned (characters).
pub const START_SUMMARY: usize = 300;
/// The most open issues a round's note lists, and the most of each one's line (characters).
const ROUND_ISSUES: usize = 30;
const ROUND_ISSUE: usize = 160;
fn one_line(t: &str) -> String { t.split_whitespace().collect::<Vec<_>>().join(" ") }
fn named(t: &Task) -> String { if t.title.trim().is_empty() { t.id.clone() } else { format!("{}: {}", t.id, cut(&one_line(&t.title), 80)) } }
fn state_word(s: TaskState) -> &'static str { match s { TaskState::Pending => "waiting", TaskState::Running => "at work", TaskState::Done => "done", TaskState::Failed => "failed" } }
/// A note's middle part held to the room a note has beside its first and last parts (`around`: their length): cut, and said so, so that
/// the cut of the whole note never takes the instruction that ends it.
fn held(body: String, around: usize) -> String {
    let keep = NOTE_MAX.saturating_sub(around + 120);
    if body.chars().count() > keep { format!("{}\n[Backplane cut the note here: it was longer than a note holds.]", body.chars().take(keep).collect::<String>()) } else { body }
}
/// The most checks a round's note lists, the most findings it shows of one that failed, the most of a check's name and of one finding
/// or reason (characters), and the most all its lines about checks hold together (characters): a note holds NOTE_MAX, and the tasks'
/// reports and the instruction that ends it need their room.
const CHECK_LINES: usize = 24;
const CHECK_FOUND: usize = 3;
const CHECK_NAME: usize = 300;
const CHECK_TEXT: usize = 200;
pub const CHECKS_ROOM: usize = 4000;
/// What Backplane's own checks of a round's tasks found, as the round's note carries it ("" when none ran): first those that failed,
/// each with how many findings and the first of them; then those that could not be read, each with why (nothing is assumed passed);
/// then those that passed. Each check by the name a milestone fails on it (`check_name`). When one failed or could not be read the
/// last line says what follows: nothing yet, the milestone is still open; they run again when it is validated. Plain lists, because
/// what the hub's checks found is the hub's own type.
pub fn check_lines(passed: &[String], failed: &[(String, Vec<String>)], unknown: &[(String, String)]) -> String {
    let mut lines: Vec<String> = vec![];
    for (name, found) in failed {
        let mut shown: Vec<String> = found.iter().take(CHECK_FOUND).map(|f| cut(&one_line(f), CHECK_TEXT)).collect();
        if found.len() > CHECK_FOUND { shown.push(format!("and {} more", found.len() - CHECK_FOUND)) }
        lines.push(format!("- {}: FAILED. {} finding{}: {}", cut(name, CHECK_NAME), found.len(), if found.len() == 1 { "" } else { "s" }, shown.join("; ")));
    }
    for (name, why) in unknown { lines.push(format!("- {}: could not be read ({}); nothing is assumed passed", cut(name, CHECK_NAME), cut(&one_line(why), CHECK_TEXT))) }
    for name in passed { lines.push(format!("- {}: passed", cut(name, CHECK_NAME))) }
    if lines.is_empty() { return String::new() }
    let (head, tail) = ("Backplane's own checks of the saved files after this round:", "These run again when the milestone is validated; one that fails then sends it back for fixes.");
    let (mut s, mut room, mut n) = (head.to_string(), CHECKS_ROOM.saturating_sub(head.chars().count() + tail.chars().count() + 40), 0);
    for l in &lines {
        let c = l.chars().count() + 1;
        if n >= CHECK_LINES || c > room { break }
        s.push('\n'); s += l; room -= c; n += 1;
    }
    if n < lines.len() { s += &format!("\n- and {} more check{}", lines.len() - n, if lines.len() - n == 1 { "" } else { "s" }) }
    if !failed.is_empty() || !unknown.is_empty() { s.push('\n'); s += tail }
    s
}
/// The lines about checks as a round's note carries them (`checks`: `check_lines`, or "" for none): a paragraph of its own after the
/// tasks' reports. They are held to CHECKS_ROOM here too, and say so, so that whatever is handed in never costs the note its last words.
fn checks_part(checks: &str) -> String {
    let c = checks.trim();
    if c.is_empty() { String::new() } else if c.chars().count() > CHECKS_ROOM { format!("{}\n[Backplane cut its checks here: they were longer than a note holds.]\n\n", c.chars().take(CHECKS_ROOM).collect::<String>()) } else { format!("{c}\n\n") }
}
/// What the orchestrator is told when a round of a milestone planned in rounds has ended: what each task of the round reported (`said`; a
/// long report is cut and says so, a task that sent none gives its last message), every issue of any round still unanswered, and what
/// it may do now: plan the next round or close the milestone. `spend`: the line about what was spent and what is left, which stands
/// after the reports ("" leaves it out). In a text for an agent a wave is a "round" and a fix round a "fix round".
pub fn round_note(m: &Mission, ms: &Milestone, said: &[Said], spend: &str) -> String { round_note_checked(m, ms, said, spend, "") }
/// The same, with what Backplane's own checks of the round's tasks found (`checks`: `check_lines`; "" none ran): it stands after the
/// reports and before the line about spend, and is never what a long report costs the note: the reports are cut first.
pub fn round_note_checked(m: &Mission, ms: &Milestone, said: &[Said], spend: &str, checks: &str) -> String {
    let tasks: Vec<&Task> = ms.tasks.iter().filter(|t| t.wave == ms.wave).collect();
    let (had, most) = (ms.rounds_had(), m.waves());
    let head = format!("[Backplane mission {}] Round {had} of milestone {}{} has ended: {} task{} done.", m.id, ms.id, if ms.title.trim().is_empty() { String::new() } else { format!(" ({})", ms.title.trim()) }, tasks.len(), if tasks.len() == 1 { "" } else { "s" });
    let open = ms.unanswered();
    let mut tail = if open.is_empty() { "Open issues not yet answered: none.".to_string() } else { "Open issues not yet answered:".to_string() };
    for (id, x) in open.iter().take(ROUND_ISSUES) { tail += &format!("\n- {id}: {}", cut(&one_line(x), ROUND_ISSUE)) }
    if open.len() > ROUND_ISSUES { tail += &format!("\n- and {} more (mission_status lists every task's issues)", open.len() - ROUND_ISSUES) }
    tail += "\nNow either plan the next round (mission_round: small tasks, each naming its files, what it needs and the issue it answers) or close the milestone (mission_close) so it is checked and validated. Do not do the work yourself.";
    tail += &if had < most { format!(" The next round would be round {} of at most {most}.", had + 1) }
        else { format!(" This was round {had} of at most {most}, the last this mission allows the milestone: close it (every open issue dismissed with a reason), or pause the mission for the person (mission_control).") };
    let hint = stage_hint(&ms.stage);
    let stage = if hint.is_empty() { String::new() } else { format!("Stage guidance ({}): {hint}\n\n", ms.stage) };
    let (spend, checks) = (spend_part(spend), checks_part(checks));
    let around = head.chars().count() + tail.chars().count() + spend.chars().count() + checks.chars().count() + stage.chars().count();
    // each report has its share of the room, less what stands around it (its heading, and the line that says it was cut)
    let over = 120 + tasks.iter().map(|t| t.id.chars().count()).max().unwrap_or(0);
    let per = (NOTE_MAX.saturating_sub(around + 120) / tasks.len().max(1)).saturating_sub(over).clamp(200, ROUND_REPORT);
    let part = |text: &str| { let text = text.trim(); if text.chars().count() > per { format!("{}\n[Backplane cut this report here: it was longer than a round's note holds.]", text.chars().take(per).collect::<String>()) } else { text.to_string() } };
    let body = tasks.iter().map(|t| {
        let text = match said.iter().find(|x| x.0 == t.id) {
            Some((_, Some(r), _)) => part(&report_text(r, &t.id)),
            Some((_, None, words)) if !words.trim().is_empty() => format!("No report. Its last message: {}", part(words)),
            _ => "No report, and no last message.".to_string(),
        };
        format!("--- {} ---\n{text}", t.id)
    }).collect::<Vec<_>>().join("\n\n");
    format!("{head}\n\n{}\n\n{checks}{spend}{stage}{tail}", held(body, around))
}
/// What the orchestrator is told when the mission reaches a milestone that begins with nothing planned: what the milestone before it
/// (`before`) delivered, a line a task (`said`: its report's summary, or its last message), what was spent and what is left (`spend`,
/// as in `round_note`), and that it now plans the first round, from the design as it is and not from a guess made before the work
/// was done.
pub fn start_note(m: &Mission, ms: &Milestone, before: &Milestone, said: &[Said], spend: &str) -> String {
    let mut head = format!("[Backplane mission {}] Milestone {}{} begins: nothing is planned for it yet.", m.id, ms.id, if ms.title.trim().is_empty() { String::new() } else { format!(" ({})", ms.title.trim()) });
    let covers = assertion_ids(m, ms);
    if !covers.is_empty() { head += &format!(" It answers for {}.", covers.join(", ")) }
    let tail = format!("Now plan its first round (mission_round: small tasks, each naming its files and what it needs), from the design as it is now. Do not do the work yourself. The milestone may have at most {} rounds; when its work is done, close it (mission_close) so it is checked and validated.", m.waves());
    let hint = stage_hint(&ms.stage);
    let stage = if hint.is_empty() { String::new() } else { format!("Stage guidance ({}): {hint}\n\n", ms.stage) };
    let spend = spend_part(spend);
    let around = head.chars().count() + tail.chars().count() + spend.chars().count() + stage.chars().count();
    let per = (NOTE_MAX.saturating_sub(around + 120) / before.tasks.len().max(1)).saturating_sub(140).min(START_SUMMARY);
    let lines = before.tasks.iter().map(|t| {
        let what = match said.iter().find(|x| x.0 == t.id) {
            Some((_, Some(r), _)) => cut(&one_line(&r.summary), per),
            Some((_, None, words)) if !words.trim().is_empty() => format!("no report; its last message: {}", cut(&one_line(words), per)),
            _ => "no report".to_string(),
        };
        format!("- {} ({}): {what}", named(t), state_word(t.state))
    }).collect::<Vec<_>>().join("\n");
    let body = if before.tasks.is_empty() { "No milestone before it delivered anything.".to_string() } else { format!("What milestone {} delivered:\n{lines}", before.id) };
    format!("{head}\n\n{}\n\n{spend}{stage}{tail}", held(body, around))
}
fn assertion_ids(m: &Mission, ms: &Milestone) -> Vec<String> { m.contract.iter().filter(|a| ms.covers.contains(a)).cloned().collect() }
/// The tasks of a milestone that the validator is given no handoff of (those of its earlier rounds, and of fix rounds before the last), a
/// line each: its id and title, the round that planned it, and how it ended. Empty: the handoffs are of every task.
pub fn earlier_lines(ms: &Milestone) -> String {
    ms.tasks.iter().filter(|t| !(t.round == ms.round && t.wave == ms.wave))
        .map(|t| format!("- {} ({}): {}", named(t), if t.round > 0 { format!("fix round {}", t.round) } else { format!("round {}", t.wave + 1) }, state_word(t.state))).collect::<Vec<_>>().join("\n")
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
    #[test] fn a_task_with_kicad_files_is_told_that_backplane_holds_it_to_them() {
        let mut m = mission(); let p = task_prompt(&m, CONTRACT, &m.milestones[0].tasks[0], &[]);
        assert!(p.contains("\n\nFiles you may write: a.kicad_sch. Write no other design file: other tasks hold them. Backplane refuses a KiCad write outside them. A sheet is written through its root schematic, which counts as one of them.\n\nYour work must make"), "{p}");
        m.milestones[0].tasks[0].files = vec!["Board.kicad_pcb".into(), "bom.csv".into()]; let p = task_prompt(&m, CONTRACT, &m.milestones[0].tasks[0], &[]);
        assert!(p.contains("Files you may write: Board.kicad_pcb, bom.csv. Write no other design file: other tasks hold them. Backplane refuses a KiCad write outside them.\n\n") && !p.contains("root schematic"), "{p}");
        m.milestones[0].tasks[0].files = vec!["hw/board.kicad_dru".into()]; assert!(task_prompt(&m, CONTRACT, &m.milestones[0].tasks[0], &[]).contains("other tasks hold them. Backplane refuses a KiCad write outside them.\n\n"), "a board's rules are its board's");
        // a task of other files is told what it always was: the hub guards KiCad's documents, not what a shell writes
        m.milestones[0].tasks[0].files = vec!["bom.csv".into(), "lid.sc".into()]; let p = task_prompt(&m, CONTRACT, &m.milestones[0].tasks[0], &[]);
        assert!(p.contains("Files you may write: bom.csv, lid.sc. Write no other design file: other tasks hold them.\n\n") && !p.contains("Backplane refuses"), "{p}");
    }
    #[test] fn the_person_and_the_orchestrator_read_which_tasks_take_turns() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!plan_summary(&mission()).contains("One at a time"), "s2 needs s1: the plan orders them");
        // two tasks on one sheet and two that name no files, two at a time: said to the person at the end of the plan
        let mut m = mission(); m.parallel = 2; m.milestones[0].tasks[1].needs.clear(); m.milestones[0].tasks[1].files = v(&["b.kicad_sch"]);
        assert_eq!(m.turns(), [["s1", "s2"]]); assert!(plan_summary(&m).ends_with("\nGates: erc_zero, validator\n\nOne at a time (same document): s1, s2"), "{}", plan_summary(&m));
        m.parallel = 1; assert!(!plan_summary(&m).contains("One at a time"), "one task at a time: nothing would have run together");
        assert_eq!(turns_note(&[]), ""); assert_eq!(turns_text(&[v(&["s1", "s2"]), v(&["l1", "l2", "l3"])]), "s1, s2; l1, l2, l3");
        assert_eq!(turns_note(&[v(&["s1", "s2"]), v(&["l1", "l2"])]), "These tasks write the same document and will run one after the other: s1, s2; l1, l2. A task that names no files counts as writing every document. Analysts with a read-only role run beside them.");
        // a sheet's task and a board's, each kept from a writer that names no files: one group, and the first two may still run together
        assert!(turns_note(&[v(&["s", "l", "w"])]).ends_with("one after the other: s, l, w. A task that names no files counts as writing every document. Analysts with a read-only role run beside them. In a group of three or more, two tasks that share no document may still run together."));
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
        assert_eq!(lost_note("t7", "M1-r1"), "Mission paused: Backplane could not deliver a note to this mission's thread t7 after 5 tries (M1-r1). Open that thread to see what keeps it, then press Resume in this thread's panel: the note is sent again. Stop there ends the mission for good.");
    }
    /// the mission with its milestone planned in rounds, and a second one that begins with nothing planned and answers for the fab outputs
    fn rounds() -> Mission {
        let mut m = mission(); m.milestones[0].open = true;
        m.milestones.push(Milestone { id: "M2".into(), title: "Layout".into(), open: true, gates: vec![VALIDATOR.to_string()], covers: vec!["VAL-FAB-001".into()], ..Default::default() }); m
    }
    #[test] fn a_rounds_note_hands_up_every_report_and_asks_for_the_next_round() {
        let mut m = rounds(); m.milestones[0].tasks[0].issues = vec!["C4 has no\nfootprint yet".into()];
        for t in m.milestones[0].tasks.iter_mut() { t.state = TaskState::Done }
        let r = Report { summary: "Drew the 3V3 rail.".into(), issues: vec!["C4 has no footprint yet".into()], ..Default::default() };
        let n = round_note(&m, &m.milestones[0], &[("s1".into(), Some(r.clone()), "re: the rail".into()), ("s2".into(), None, " wired the MCU ".into())], "");
        assert_eq!(n, "[Backplane mission mi1] Round 1 of milestone M1 (Schematic) has ended: 2 tasks done.\n\n--- s1 ---\nDrew the 3V3 rail.\n\nStill open:\n- s1#1: C4 has no footprint yet\n\n--- s2 ---\nNo report. Its last message: wired the MCU\n\n\
            Open issues not yet answered:\n- s1#1: C4 has no footprint yet\nNow either plan the next round (mission_round: small tasks, each naming its files, what it needs and the issue it answers) or close the milestone (mission_close) so it is checked and validated. \
            Do not do the work yourself. The next round would be round 2 of at most 12.");
        // a later round: only its own tasks are handed up, an issue of an earlier round that nobody answered is still listed, and the last round says so
        m.milestones[0].tasks.push(Task { id: "s3".into(), role: "schematic".into(), wave: 1, state: TaskState::Done, ..Default::default() }); m.milestones[0].wave = 1; m.max_waves = 2;
        let n = round_note(&m, &m.milestones[0], &[], "");
        assert!(n.starts_with("[Backplane mission mi1] Round 2 of milestone M1 (Schematic) has ended: 1 task done.\n\n--- s3 ---\nNo report, and no last message.\n\nOpen issues not yet answered:\n- s1#1: C4 has no footprint yet\nNow either") && !n.contains("--- s1 ---"), "{n}");
        assert!(n.ends_with("This was round 2 of at most 2, the last this mission allows the milestone: close it (every open issue dismissed with a reason), or pause the mission for the person (mission_control)."), "{n}");
        m.milestones[0].tasks[2].answers = vec!["s1#1".into()]; assert!(round_note(&m, &m.milestones[0], &[], "").contains("\n\nOpen issues not yet answered: none.\nNow either"), "answered by a later round's done task");
        // a report longer than a round's note has room for is cut and says so; many long reports and many open issues still leave the note its last lines
        let mut big = rounds(); let long = Report { summary: "x".repeat(crate::missions::REPORT_SUMMARY), checks: vec![Ran { name: "c".into(), how: "h".into(), result: "pass".into(), evidence: "e".repeat(300) }; 10], ..Default::default() };
        assert!(long.check(true).is_ok() && report_text(&long, "s1").chars().count() > ROUND_REPORT);
        let n = round_note(&big, &big.milestones[0], &[("s1".into(), Some(long.clone()), String::new()), ("s2".into(), Some(r.clone()), String::new())], "");
        assert!(n.contains(&format!("--- s1 ---\n{}\n[Backplane cut this report here: it was longer than a round's note holds.]\n\n--- s2 ---\nDrew the 3V3 rail.", report_text(&long, "s1").chars().take(ROUND_REPORT).collect::<String>())) && n.chars().count() <= NOTE_MAX, "{}", n.chars().count());
        big.milestones[0].tasks = (0..40).map(|i| Task { id: format!("w{i:02}"), role: "schematic".into(), state: TaskState::Done, issues: vec!["y".repeat(crate::missions::REPORT_ISSUE); 2], ..Default::default() }).collect();
        let said: Vec<Said> = (0..40).map(|i| (format!("w{i:02}"), Some(long.clone()), String::new())).collect();
        let n = round_note(&big, &big.milestones[0], &said, "");
        assert!(n.chars().count() <= NOTE_MAX && n.contains("\n[Backplane cut the note here: it was longer than a note holds.]\n\nOpen issues not yet answered:\n- w00#1: yyy") && n.contains("\n- and 50 more (mission_status lists every task's issues)\nNow either plan the next round") && n.ends_with("The next round would be round 2 of at most 12."), "{}", n.chars().count());
        // a dozen long reports: each is given its share of the note, and every task is in it
        big.milestones[0].tasks.truncate(12); for t in big.milestones[0].tasks.iter_mut() { t.issues.clear() }
        let n = round_note(&big, &big.milestones[0], &said, "");
        assert!(n.chars().count() <= NOTE_MAX && n.contains("--- w00 ---\nxxx") && n.contains("--- w11 ---\nxxx") && !n.contains("cut the note here") && n.contains("Open issues not yet answered: none.\nNow either"), "{}", n.chars().count());
    }
    #[test] fn a_round_note_lists_what_backplane_checked() {
        let s = |x: &str| x.to_string();
        assert_eq!(check_lines(&[], &[], &[]), "", "no check ran: the note carries no word of checks");
        assert_eq!(check_lines(&[s("outline_closed (s2)")], &[], &[]), "Backplane's own checks of the saved files after this round:\n- outline_closed (s2): passed", "all passed: nothing follows, so nothing is said to follow");
        let failed = vec![(s("erc_sheet:/Power Supply/ (s1)"), vec![s("Pin not connected [pin_not_connected]:\n  Symbol U1 Pin 3"), s("b"), s("c"), s("d"), s("e")])];
        let unknown = vec![(s("erc_sheet:/ (s1)"), s("the project has no\nsaved board"))];
        let lines = check_lines(&[s("outline_closed (s2)")], &failed, &unknown);
        assert_eq!(lines, "Backplane's own checks of the saved files after this round:\n\
            - erc_sheet:/Power Supply/ (s1): FAILED. 5 findings: Pin not connected [pin_not_connected]: Symbol U1 Pin 3; b; c; and 2 more\n\
            - erc_sheet:/ (s1): could not be read (the project has no saved board); nothing is assumed passed\n\
            - outline_closed (s2): passed\n\
            These run again when the milestone is validated; one that fails then sends it back for fixes.");
        assert!(check_lines(&[], &[(s("outline_closed (s2)"), vec![s("the outline is open at (1.000, 2.000) mm")])], &[]).contains("- outline_closed (s2): FAILED. 1 finding: the outline is open at (1.000, 2.000) mm\nThese run again"), "one finding is one finding");
        // in the round's note they stand after the reports and before the spend and the instruction that ends it
        let mut m = rounds(); for t in m.milestones[0].tasks.iter_mut() { t.state = TaskState::Done }
        let n = round_note_checked(&m, &m.milestones[0], &[], "Spent so far: $1.00.", &lines);
        assert!(n.contains("--- s2 ---\nNo report, and no last message.\n\nBackplane's own checks of the saved files after this round:\n- erc_sheet:/Power Supply/ (s1): FAILED.") && n.contains("sends it back for fixes.\n\nSpent so far: $1.00.\n\nOpen issues not yet answered: none.\nNow either"), "{n}");
        assert_eq!(round_note_checked(&m, &m.milestones[0], &[], "", ""), round_note(&m, &m.milestones[0], &[], ""), "without checks the note is the one it was");
        // many checks: the first are listed and the rest counted; findings and names of any length never take more than the checks' room
        let many: Vec<String> = (0..40).map(|i| format!("erc_sheet:/s{i}/ (t{i})")).collect();
        let l = check_lines(&many, &[], &[]);
        assert!(l.lines().count() == CHECK_LINES + 2 && l.contains("- erc_sheet:/s23/ (t23): passed\n- and 16 more checks") && !l.contains("/s24/"), "{l}");
        let wide: Vec<(String, Vec<String>)> = (0..40).map(|i| (format!("erc_sheet:/{}{i}/ (t{i})", "n".repeat(400)), vec!["f".repeat(900); 9])).collect();
        let l = check_lines(&many, &wide, &unknown);
        assert!(l.chars().count() <= CHECKS_ROOM && l.contains(" more checks\nThese run again when the milestone is validated") && l.contains(&format!("{}\u{2026}; {}\u{2026}; {}\u{2026}; and 6 more", "f".repeat(CHECK_TEXT), "f".repeat(CHECK_TEXT), "f".repeat(CHECK_TEXT))), "{}", l.chars().count());
        // long reports are what is cut, not the checks and not the note's last words
        let long = Report { summary: "x".repeat(crate::missions::REPORT_SUMMARY), checks: vec![Ran { name: "c".into(), how: "h".into(), result: "pass".into(), evidence: "e".repeat(300) }; 10], ..Default::default() };
        m.milestones[0].tasks = (0..40).map(|i| Task { id: format!("w{i:02}"), role: "schematic".into(), state: TaskState::Done, issues: vec!["y".repeat(crate::missions::REPORT_ISSUE); 2], ..Default::default() }).collect();
        let said: Vec<Said> = (0..40).map(|i| (format!("w{i:02}"), Some(long.clone()), String::new())).collect();
        let n = round_note_checked(&m, &m.milestones[0], &said, "Spent so far: $1.00.", &l);
        assert!(n.chars().count() <= NOTE_MAX && n.contains(&format!("\n[Backplane cut the note here: it was longer than a note holds.]\n\n{l}\n\nSpent so far: $1.00.\n\nOpen issues not yet answered:")) && n.ends_with("The next round would be round 2 of at most 12."), "{}", n.chars().count());
        // lines that were not made by check_lines are held to the same room
        let n = round_note_checked(&m, &m.milestones[0], &said, "", &"z".repeat(3 * CHECKS_ROOM));
        assert!(n.chars().count() <= NOTE_MAX && n.contains("z\n[Backplane cut its checks here: they were longer than a note holds.]\n\nOpen issues not yet answered:") && n.ends_with("The next round would be round 2 of at most 12."), "{}", n.chars().count());
    }
    #[test] fn a_validator_is_told_what_backplane_could_not_read() {
        let m = mission(); let s = |x: &str| x.to_string();
        let unread = vec![(s("erc_sheet:/Power Supply/ (s1)"), s("the project has\nno saved schematic")), (s("outline_closed (s2)"), "w".repeat(UNREAD_WHY + 50))];
        let p = validator_prompt_unread(&m, CONTRACT, &m.milestones[0], &[], &[s("erc_zero"), s("erc_sheet:/ (s1)")], &unread);
        assert!(p.contains("they pass: erc_zero, erc_sheet:/ (s1). Do not run them again.\n\nBackplane could not read these checks itself, so nothing is assumed passed. Check each one yourself and report by its name each one that does not pass or that you could not check:\n\
            - erc_sheet:/Power Supply/ (s1): the project has no saved schematic\n- outline_closed (s2): www"), "{p}");
        assert!(p.contains(&format!("{}\u{2026}\n{CHECKS_MEAN}\n\nThen check each of these assertions", "w".repeat(UNREAD_WHY))), "a long reason is cut, and what the checks mean is said once: {p}");
        assert!(!p.contains("they pass: erc_zero, erc_sheet:/ (s1), erc_sheet:/Power Supply/") && !p.contains("First run these checks yourself"), "what could not be read is never among what passed: {p}");
        assert_eq!(validator_prompt_unread(&m, CONTRACT, &m.milestones[0], &[], &[], &[]), validator_prompt(&m, CONTRACT, &m.milestones[0], &[], &[]), "with nothing unread the brief is the one it was");
        assert!(!validator_prompt(&m, CONTRACT, &m.milestones[0], &[], &[]).contains("could not read"));
        // names that hold a comma are told apart by semicolons, in the validator's brief and in the note that asks for fixes
        let q = validator_prompt_unread(&m, CONTRACT, &m.milestones[0], &[], &[s("erc_zero"), s("erc_sheet:/A, B/ (s1)")], &[]);
        assert!(q.contains("they pass: erc_zero; erc_sheet:/A, B/ (s1). Do not run them again."), "{q}");
    }
    #[test] fn a_milestone_that_begins_with_nothing_planned_is_told_what_came_before_it() {
        let mut m = rounds(); m.milestones[0].tasks[0].state = TaskState::Done; m.milestones[0].tasks[1].state = TaskState::Failed;
        let r = Report { summary: format!("Drew the rail.\n{}", "z".repeat(400)), ..Default::default() };
        let n = start_note(&m, &m.milestones[1], &m.milestones[0], &[("s1".into(), Some(r), String::new()), ("s2".into(), None, "it\nbroke".into())], "");
        assert!(n.starts_with("[Backplane mission mi1] Milestone M2 (Layout) begins: nothing is planned for it yet. It answers for VAL-FAB-001.\n\nWhat milestone M1 delivered:\n- s1: Power (done): Drew the rail. zzz"), "{n}");
        assert!(n.contains(&format!("{}\u{2026}\n- s2 (failed): no report; its last message: it broke\n\nNow plan its first round (mission_round: small tasks, each naming its files and what it needs), from the design as it is now.", "z".repeat(START_SUMMARY - 15))), "a summary is given in its first 300 characters, on one line: {n}");
        assert!(n.ends_with("The milestone may have at most 12 rounds; when its work is done, close it (mission_close) so it is checked and validated."), "{n}");
        // many tasks before it: each gets less, and the instruction that ends the note is kept
        let mut big = rounds(); big.milestones[0].tasks = (0..80).map(|i| Task { id: format!("w{i:02}"), role: "schematic".into(), title: "t".repeat(200), state: TaskState::Done, ..Default::default() }).collect();
        let said: Vec<Said> = (0..80).map(|i| (format!("w{i:02}"), None, "q".repeat(900))).collect();
        let n = start_note(&big, &big.milestones[1], &big.milestones[0], &said, "");
        assert!(n.chars().count() <= NOTE_MAX && n.contains("\n- w79: ttt") && n.ends_with("so it is checked and validated."), "{}", n.chars().count());
        assert!(start_note(&m, &m.milestones[1], &Milestone::default(), &[], "").contains("yet. It answers for VAL-FAB-001.\n\nNo milestone before it delivered anything.\n\nNow plan"));
    }
    #[test] fn the_validator_of_a_milestone_planned_in_rounds_is_told_of_its_earlier_rounds_and_of_what_was_dismissed() {
        let mut m = rounds(); let plain = validator_prompt(&mission(), CONTRACT, &mission().milestones[0], &[("s1".into(), "drew it".into())], &[]);
        assert!(!plain.contains("planned in rounds") && !plain.contains("dismissed") && earlier_lines(&mission().milestones[0]).is_empty(), "a milestone planned whole reads as before: {plain}");
        for t in m.milestones[0].tasks.iter_mut() { t.state = TaskState::Done } m.milestones[0].tasks[0].issues = vec!["C4 has no footprint yet".into(), "R2 is a guess".into()];
        m.milestones[0].tasks.push(Task { id: "s3".into(), role: "schematic".into(), title: "Footprints".into(), wave: 1, state: TaskState::Done, answers: vec!["s1#1".into()], ..Default::default() });
        m.milestones[0].wave = 1; m.milestones[0].closing = true; m.milestones[0].covers = vec!["VAL-FAB-001".into()];
        m.milestones[0].dismissed = vec![crate::missions::Dismissal { issue: "s1#2".into(), why: "The value is in the datasheet.".into() }];
        assert_eq!(earlier_lines(&m.milestones[0]), "- s1: Power (round 1): done\n- s2 (round 1): done");
        assert_eq!(milestone_asserts(&m, &m.milestones[0]), ["VAL-SCH-001", "VAL-DRC-001", "VAL-FAB-001"], "what its tasks assert and what it covers, each once, in the contract's order");
        let p = validator_prompt(&m, CONTRACT, &m.milestones[0], &[("s3".into(), "placed them".into())], &[]);
        assert!(p.contains("- VAL-FAB-001: gerbers match.") && p.contains("--- s3 ---\nplaced them\n\nThis milestone was planned in rounds. The tasks before those above, whose work is part of what you judge:\n- s1: Power (round 1): done\n- s2 (round 1): done\n\n\
            The orchestrator dismissed these reported issues. Judge each dismissal; a wrong one fails the assertion it touches:\n- s1#2 (R2 is a guess): The value is in the datasheet.\n\nFinish by calling `mission_verdict` once"), "{p}");
        // after a fix round the fix is what is handed over, and the rounds before it are the earlier ones
        m.milestones[0].round = 1; m.milestones[0].tasks.push(Task { id: "f1".into(), role: "schematic".into(), round: 1, wave: 1, state: TaskState::Done, ..Default::default() });
        assert_eq!(earlier_lines(&m.milestones[0]), "- s1: Power (round 1): done\n- s2 (round 1): done\n- s3: Footprints (round 2): done");
        m.milestones[0].round = 2; assert!(earlier_lines(&m.milestones[0]).ends_with("\n- f1 (fix round 1): done"));
    }
    #[test] fn the_person_reads_which_milestones_are_planned_in_rounds() {
        let mut m = rounds(); m.max_waves = 6; let s = plan_summary(&m);
        assert!(s.starts_with("Start this mission? 2 milestones, 2 tasks, 3 assertions in the contract."), "{s}");
        assert!(s.contains("then it pauses for you. The milestones planned in rounds get more tasks as the work goes: at most 6 rounds each.\n\nRoles:") && !plan_summary(&mission()).contains("planned in rounds"), "the tasks counted are those planned so far: {s}");
        assert!(s.contains("\n\nM1 Schematic: planned in rounds (at most 6); first round: Power (schematic), s2 (schematic)\nGates: erc_zero, validator"), "{s}");
        assert!(s.ends_with("\n\nM2 Layout: planned in rounds when it is reached (at most 6); answers for VAL-FAB-001\nGates: validator"), "{s}");
    }
    /// the mission in rounds, approved, its first round done
    fn waiting() -> Mission { let mut m = rounds(); m.state = crate::missions::State::Running; for t in m.milestones[0].tasks.iter_mut() { t.state = TaskState::Done } m }
    #[test] fn a_reminder_says_exactly_which_tool_the_mission_waits_for() {
        const END: &str = " If you cannot go on, say why in your reply and the mission will pause for the person.";
        // between two rounds: the next round or the close, and the earlier note has the reports
        let mut m = waiting(); m.told = vec!["plan-M1-w0".into()];
        assert_eq!(again_note(&m, "plan-M1-w0"), format!("[Backplane mission mi1] Reminder: round 1 of milestone M1 (Schematic) has ended and nothing was planned after it. \
            Call mission_round now to plan the next round, or mission_close when the milestone's work is done, so it is checked and validated. Do not do the work yourself. \
            Backplane's earlier note in this thread has the round's reports.{END}"));
        // after its last round: only the close
        m.max_waves = 1; let n = again_note(&m, "plan-M1-w0");
        assert!(n.starts_with("[Backplane mission mi1] Reminder: round 1 of milestone M1 (Schematic) has ended, the last this mission allows it, and the milestone is not closed. Call mission_close now so it is checked and validated: every open issue dismissed with a reason. Backplane's") && !n.contains("mission_round") && n.ends_with(END), "{n}");
        // a fix round: mission_fix, with what failed; a mission that was sent no note for it is not told of one
        m.max_waves = 0; m.milestones[0].closing = true; m.milestones[0].round = 2; m.milestones[0].fixing = true; m.milestones[0].failed = vec!["erc_zero".into(), "VAL-SCH-001".into()]; m.told.push("M1-r2".into());
        assert_eq!(again_note(&m, "M1-r2"), format!("[Backplane mission mi1] Reminder: milestone M1 (Schematic) failed its validation (fix round 2 of 3) and its fixes are not planned: erc_zero, VAL-SCH-001. \
            Call `mission_fix` now: small tasks, each naming the files it writes and the assertions it fixes. Do not make the fixes yourself. Backplane's earlier note in this thread has what failed and why.{END}"));
        m.told.clear(); let n = again_note(&m, "M1-r2"); assert!(n.contains("Do not make the fixes yourself. If you cannot go on") && !n.contains("earlier note"), "{n}");
        // resumed after its last fix round still failed: the count does not claim a round the mission's limit does not have
        m.max_rounds = 1; let n = again_note(&m, "M1-r2"); assert!(n.contains("failed its validation (fix round 2, past the 1 this mission allows) and its fixes are not planned: erc_zero, VAL-SCH-001. Call `mission_fix` now"), "{n}"); m.max_rounds = 0;
        // a milestone that begins with nothing planned: only its first round
        m.milestones[0].fixing = false; m.milestones[0].passed = true; m.at = 1; m.told = vec!["plan-M2-start".into()]; let n = again_note(&m, "plan-M2-start");
        assert!(n.starts_with("[Backplane mission mi1] Reminder: milestone M2 (Layout) has begun and nothing is planned for it. Call mission_round now with its first round: small tasks, each naming its files and what it needs. Do not do the work yourself. Backplane's earlier note in this thread has what was delivered before it.") && !n.contains("mission_close") && n.ends_with(END), "{n}");
        // a mission that does not wait for its orchestrator has nothing to be reminded of
        m.state = crate::missions::State::Paused; assert_eq!(again_note(&m, "plan-M2-start"), ""); assert_eq!(again_note(&mission(), "M1-r1"), "");
    }
    #[test] fn a_silent_orchestrator_pauses_the_mission_and_the_person_reads_what_it_did_not_do() {
        let line = |not: &str| format!("Mission paused: its orchestrator has not {not}. Tell it to in this thread; the mission goes on when it has resumed it (mission_control) and done so. Or press Resume in this thread's panel: it is reminded once more. Stop there ends the mission for good.");
        let mut m = waiting();
        assert_eq!(silent(&m), Some(("the orchestrator did not answer: round 2 of milestone M1 is not planned".to_string(), line("planned the next round of milestone M1"))));
        m.max_waves = 1; assert_eq!(silent(&m), Some(("the orchestrator did not answer: milestone M1 is not closed after its last round".to_string(), line("closed milestone M1"))));
        m.milestones[0].closing = true; m.milestones[0].round = 1; m.milestones[0].fixing = true; m.milestones[0].failed = vec!["erc_zero".into()];
        assert_eq!(silent(&m), Some(("the orchestrator did not answer: fix round 1 of milestone M1 is not planned".to_string(), line("planned fix tasks for milestone M1"))));
        m.milestones[0].fixing = false; m.at = 1;
        assert_eq!(silent(&m), Some(("the orchestrator did not answer: round 1 of milestone M2 is not planned".to_string(), line("planned the first round of milestone M2"))));
        // nothing here names a task: only a pause over a task does (its words "task <id> " are looked for)
        assert!(!silent(&m).unwrap().0.contains("task "));
        m.state = crate::missions::State::Paused; assert_eq!(silent(&m), None); assert_eq!(silent(&mission()), None, "a mission that is not running waits for nobody");
    }
    #[test] fn a_pause_tells_the_person_what_this_threads_panel_offers() {
        use crate::missions::{State, BUDGET_WHY};
        let mut m = mission(); m.state = State::Paused; m.why = BUDGET_WHY.into();
        let budget = paused_note(&m, BUDGET_WHY);
        assert_eq!(budget, "Mission paused: the mission's budget is spent. Raise budget in this thread's panel sets it to $19.00 and the mission goes on. Stop there ends the mission for good.", "half as much again as $12.50, a whole dollar: the figure the button carries");
        m.milestones[0].tasks[0].state = TaskState::Failed;
        let failed = paused_note(&m, "task s1 failed");
        assert_eq!(failed, "Mission paused: task s1 failed. Retry on the task's row in this thread's panel runs it again in a fresh thread, and so can the agent in this thread (mission_control). Stop there ends the mission for good.");
        let other = paused_note(&m, "milestone M1 cannot go on: its tasks wait on work that is not done");
        assert_eq!(other, "Mission paused: milestone M1 cannot go on: its tasks wait on work that is not done. Resume in this thread's panel sets it going again, and so can the agent in this thread (mission_control). Stop there ends the mission for good.");
        assert!(paused_note(&m, "task s2 failed").contains("Resume in this thread's panel"), "Retry is named only for a task that did fail");
        let check = resume_note("erc_zero of milestone M1 could not be checked", "checks it again");
        assert_eq!(check, "Mission paused: erc_zero of milestone M1 could not be checked. Resume in this thread's panel checks it again, and so can the agent in this thread (mission_control). Stop there ends the mission for good.");
        let judged = judged_note("milestone M1 still fails after 2 fix rounds: erc_zero", "The validator", " Still broken. ");
        assert_eq!(judged, "Mission paused: milestone M1 still fails after 2 fix rounds: erc_zero. Resume in this thread's panel allows it one more fix round, and so can the agent in this thread (mission_control). Stop there ends the mission for good. The validator: Still broken.");
        // every line a person reads on a pause names the panel and the way out, and none sends them to a new mission for more budget
        let (_, silent) = { let mut r = mission(); r.state = State::Running; r.milestones[0].open = true; r.milestones[0].tasks.iter_mut().for_each(|t| t.state = TaskState::Done); silent(&r).unwrap() };
        for t in [budget, failed, other, check, judged, silent, lost_note("t7", "M1-r1"), idle_note("s1"), person_note(&m, "pause", "mi1", 0)] {
            assert!(t.starts_with("Mission paused") && t.contains("this thread's panel") && t.contains("Stop there ends") && !t.contains("new mission"), "{t}");
        }
    }
    #[test] fn what_the_person_did_from_the_panel_is_said_in_a_line() {
        use crate::missions::State;
        let mut m = mission(); m.state = State::Running;
        assert_eq!(person_note(&m, "pause", "mi1", 0), "Mission paused by you: no new task starts, and what is at work still ends. Resume in this thread's panel sets it going again; only you resume it. Stop there ends it for good.");
        // paused while a milestone is being judged: the person reads that a verdict which arrives meanwhile is lost
        let mut judged = m.clone(); judged.milestones[0].validator = "v1".into();
        assert!(person_note(&judged, "pause", "mi1", 0).contains("still ends. A verdict that arrives while it is paused is not taken: the milestone is validated again after you resume. Resume in this thread's panel"));
        assert_eq!(person_note(&m, "resume", "mi1", 0), "Mission resumed by you.");
        assert_eq!(person_note(&m, "retry", "s1", 0), "Task s1 runs again in a fresh thread, as you asked. The mission goes on.");
        assert_eq!(person_note(&m, "budget", "19", 0), "Budget raised to $12.50. The mission goes on.");
        m.state = State::Paused; m.why = "paused by you".into();
        assert_eq!(person_note(&m, "budget", "19", 0), "Budget raised to $12.50. The mission is still paused: paused by you.");
        assert_eq!(person_note(&m, "retry", "s1", 0), "Task s1 runs again in a fresh thread, as you asked. The mission is still paused: paused by you.");
        m.state = State::Stopped;
        assert_eq!(person_note(&m, "stop", "mi1", 0), "Mission stopped by you: nothing more of it runs. This thread may start a new mission when you ask for one.");
        assert_eq!(person_note(&m, "stop", "mi1", 1), "Mission stopped by you: nothing more of it runs. Its thread at work is being stopped. This thread may start a new mission when you ask for one.");
        assert!(person_note(&m, "stop", "mi1", 3).contains("Its 3 threads at work are being stopped."));
    }
    #[test] fn a_task_that_stopped_without_ending_is_named_and_a_provider_wait_is_said_plainly() {
        assert_eq!(idle_why("s1"), "task s1 stopped without ending");
        assert_eq!(idle_note("s1"), "Mission paused: task s1 stopped without ending (its thread is idle). Open its thread to see why. The mission goes on when that thread has ended a turn (send it a message) and the mission is then resumed: Resume in this thread's panel, or the agent in this thread (mission_control). Or press Retry on the task's row there: it is run again in a fresh thread. Stop there ends the mission for good.");
        assert_eq!(provider_note("s1", " You have hit\nyour limit. "), "Mission task s1 waits for its provider: You have hit your limit.");
        assert_eq!(provider_note("s1", " "), "Mission task s1 waits for its provider."); assert!(provider_note("s1", &"x".repeat(900)).chars().count() < 360);
    }
    /// a stand-in reading: role, dollars (nano), and whether turns of it had no price
    fn tally(rows: &[(&str, u64, bool)]) -> Tally {
        let mut t = Tally::default();
        for (k, nano, unpriced) in rows { t.by_role.insert(k.to_string(), Row { nano: *nano, turns: 1, threads: 1, unpriced: *unpriced, ..Default::default() }); t.total_nano += nano }
        t
    }
    fn account(provider: &str, label: &str, left: Value) -> Value { serde_json::json!({"provider": provider, "label": label, "remainingPercent": left, "held": false, "heldUntil": 0, "windows": []}) }
    #[test] fn spend_is_read_by_role_and_a_turn_without_a_price_is_never_free() {
        let t = tally(&[(VALIDATOR, 100_000_000, false), (ORCHESTRATOR, 50_000_000, false), ("schematic", 800_000_000, false), ("layout", 0, true)]);
        assert_eq!(spend_text(&t), "layout $0.00+ \u{b7} schematic $0.80 \u{b7} validator $0.10 \u{b7} orchestrator $0.05", "the working roles, then who judged, then who led");
        assert_eq!(spend_text(&tally(&[(ORCHESTRATOR, 0, false)])), "orchestrator $0.00");
        assert_eq!(spend_text(&Tally::default()), "no thread has run yet");
    }
    #[test] fn what_is_left_reads_the_budget_and_each_account() {
        let mut m = mission(); m.seen_nano = 1_250_000_000;
        let left = [account("claude", "default login", serde_json::json!(62.9)), account("codex", "default login", Value::Null)];
        assert_eq!(left_text(&m, &left), "budget $11.25 \u{b7} claude 62% \u{b7} codex not reported", "a percent is rounded down; no number is never a figure");
        m.seen_nano = 99_000_000_000; assert_eq!(left_text(&m, &[]), "budget $0.00", "spent past it, nothing is left: not less than nothing");
        m.budget_nano = 0; assert_eq!(left_text(&m, &[]), "no budget cap");
        // two accounts of one provider are told apart by their labels; one on hold says so; what is not a number is not reported
        let mut held = account("claude", "spare", serde_json::json!("7")); held["held"] = serde_json::json!(true);
        let two = [account("claude", "default login", serde_json::json!(100)), held, account("codex", "", serde_json::json!(250.5)), account("grok", "x", serde_json::json!(-3))];
        assert_eq!(left_text(&m, &two), "no budget cap \u{b7} claude (default login) 100% \u{b7} claude (spare) not reported (on hold) \u{b7} codex 100% \u{b7} grok 0%");
        // many accounts: the first of them, and how many more
        let many: Vec<Value> = (0..11).map(|i| account(&format!("p{i:02}"), "", serde_json::json!(i))).collect();
        assert!(left_text(&m, &many).ends_with("p07 7% \u{b7} and 3 more"), "{}", left_text(&m, &many));
    }
    #[test] fn a_note_says_what_was_spent_and_what_is_left() {
        let mut m = mission(); let t = tally(&[("schematic", 1_150_000_000, false), (VALIDATOR, 100_000_000, false)]);
        let left = [account("claude", "default login", serde_json::json!(62)), account("codex", "default login", Value::Null)];
        assert_eq!(spend_line(&m, &t, &left), "Spent so far: $1.25 of $12.50. Left: claude: 62%, codex: not reported.");
        // the mission never says less than it already knows it spent
        m.seen_nano = 2_000_000_000; assert!(spend_line(&m, &t, &left).starts_with("Spent so far: $2.00 of $12.50."));
        m.seen_nano = 0; m.budget_nano = 0; assert_eq!(spend_line(&m, &t, &[]), "Spent so far: $1.25 (no cap of its own). Left: not reported.");
        // turns without a price: the dollars are marked as less than what was used, and the mark is explained
        let t = tally(&[("schematic", 0, true)]);
        assert_eq!(spend_line(&m, &t, &left[..1]), "Spent so far: $0.00+ (no cap of its own). The + says some turns were not priced by their provider. Left: claude: 62%.");
    }
    #[test] fn a_note_carries_the_spend_before_its_instruction() {
        let line = "Spent so far: $1.25 of $12.50. Left: claude: 62%, codex: not reported.";
        let mut m = rounds(); for t in m.milestones[0].tasks.iter_mut() { t.state = TaskState::Done }
        let (with, without) = (round_note(&m, &m.milestones[0], &[], line), round_note(&m, &m.milestones[0], &[], ""));
        assert!(with.contains(&format!("--- s2 ---\nNo report, and no last message.\n\n{line}\n\nOpen issues not yet answered: none.\nNow either plan the next round (mission_round")), "{with}");
        assert!(with.ends_with("Do not do the work yourself. The next round would be round 2 of at most 12."), "the instruction is still the note's last word: {with}");
        assert_eq!(with.replace(&format!("{line}\n\n"), ""), without, "nothing else of the note changes");
        let (with, without) = (start_note(&m, &m.milestones[1], &m.milestones[0], &[], line), start_note(&m, &m.milestones[1], &m.milestones[0], &[], " "));
        assert!(with.contains(&format!("\n- s2 (done): no report\n\n{line}\n\nNow plan its first round (mission_round")) && with.ends_with("so it is checked and validated."), "{with}");
        assert_eq!(with.replace(&format!("{line}\n\n"), ""), without);
        // a line that is too long or broken is one short line; a note that is cut keeps it, and its instruction
        let wild = format!("Spent so far:\n$9.00.\n{}", "w".repeat(5_000));
        let long = Report { summary: "x".repeat(crate::missions::REPORT_SUMMARY), checks: vec![Ran { name: "c".into(), how: "h".into(), result: "pass".into(), evidence: "e".repeat(300) }; 10], ..Default::default() };
        let mut big = rounds(); big.milestones[0].tasks = (0..40).map(|i| Task { id: format!("w{i:02}"), role: "schematic".into(), state: TaskState::Done, issues: vec!["y".repeat(crate::missions::REPORT_ISSUE); 2], ..Default::default() }).collect();
        let said: Vec<Said> = (0..40).map(|i| (format!("w{i:02}"), Some(long.clone()), String::new())).collect();
        let n = round_note(&big, &big.milestones[0], &said, &wild);
        assert!(n.chars().count() <= NOTE_MAX && n.ends_with("The next round would be round 2 of at most 12."), "{}", n.chars().count());
        assert!(n.contains(&format!("\n[Backplane cut the note here: it was longer than a note holds.]\n\nSpent so far: $9.00. {}\u{2026}\n\nOpen issues not yet answered:\n- w00#1: yyy", "w".repeat(SPEND_LINE - "Spent so far: $9.00. ".len()))), "{}", n.chars().count());
        let said: Vec<Said> = (0..40).map(|i| (format!("w{i:02}"), None, "q".repeat(900))).collect(); for t in big.milestones[0].tasks.iter_mut() { t.title = "t".repeat(200) }
        let n = start_note(&big, &big.milestones[1], &big.milestones[0], &said, &wild);
        assert!(n.chars().count() <= NOTE_MAX && n.contains("\n\nSpent so far: $9.00. www") && n.contains("\u{2026}\n\nNow plan its first round") && n.ends_with("so it is checked and validated."), "{}", n.chars().count());
    }
    #[test] fn a_reminder_carries_no_spend_and_a_plan_with_a_budget_says_what_it_counts() {
        let mut m = waiting(); m.told = vec!["plan-M1-w0".into()]; m.seen_nano = 3_000_000_000;
        assert!(!again_note(&m, "plan-M1-w0").contains("Spent so far"), "a reminder says only what the mission waits for");
        let s = plan_summary(&mission());
        assert!(s.contains("\n\nThe budget counts every thread of the mission: its tasks, its validators and this thread since the mission was created. Backplane reads it at least once a minute, so a turn at work may pass it before the mission pauses."), "{s}");
        let mut free = mission(); free.budget_nano = 0; assert!(!plan_summary(&free).contains("The budget counts"));
    }
    #[test] fn the_person_reads_that_roles_are_pinned_and_which_role_could_not_run() {
        const PINNED: &str = "Roles are pinned: a thread that meets its provider's limit waits for the reset or fails; it is never moved to another provider or model.";
        let mut m = mission(); let s = plan_summary(&m);
        assert!(s.contains(&format!("\n- validator: codex \u{b7} read-only\n{PINNED}\n\nThe budget counts")), "after the roles, before what the budget counts: {s}");
        // the roles are shown as they were resolved: a role with no model of its own names its provider's default, and one for the
        // orchestrator's own thread stands among them
        m.roles.insert("layout".into(), Role { provider: "codex".into(), model: "default".into(), ..Default::default() });
        m.roles.insert(ORCHESTRATOR.into(), Role { provider: "claude".into(), model: "opus".into(), effort: "high".into(), ..Default::default() });
        let s = plan_summary(&m);
        assert!(s.contains(&format!("\n\nRoles:\n- layout: codex / default\n- orchestrator: claude / opus \u{b7} high\n- schematic: claude / opus \u{b7} high\n- validator: codex \u{b7} read-only\n{PINNED}")), "{s}");
        // a task that ended at its provider's limit: the role is named, with what it is pinned to and the provider's own reason
        let t = &m.milestones[0].tasks[0];
        assert_eq!(pinned_note(t, "codex/sol-6", " usage limit\nreached. ", false), "Mission task s1 stopped at its provider's limit. Its role schematic is pinned to codex/sol-6: usage limit reached; it was not moved to another provider. Run it again when the provider has reset, or start a new mission with another role for this work.");
        assert_eq!(pinned_note(t, "codex/", "", false), "Mission task s1 stopped at its provider's limit. Its role schematic is pinned to codex: no reason was given; it was not moved to another provider. Run it again when the provider has reset, or start a new mission with another role for this work.");
        assert!(pinned_note(t, "", "x", false).contains("is pinned to its provider: x; it was not moved"), "a record that names no target");
        // the wait was for a sign-in, not for a limit: no reset is promised, and the person reads what will help
        assert_eq!(pinned_note(t, "claude/opus", "sign-in expired", true), "Mission task s1 stopped: the sign-in of its provider's account expired. Its role schematic is pinned to claude/opus; it was not moved to another provider. Sign that account in again, then run the task again.");
        // a validator is a role too: named when its thread stopped so, with what resuming the mission does
        assert_eq!(pinned_validator_note("M1", "codex/", "You've hit your usage limit.", false), "The validator of milestone M1 stopped at its provider's limit. Its role validator is pinned to codex: You've hit your usage limit; it was not moved to another provider. Resume the mission when the provider has reset: a fresh validator starts.");
        assert_eq!(pinned_validator_note("M1", "claude/opus", "sign-in expired", true), "The validator of milestone M1 stopped: the sign-in of its provider's account expired. Its role validator is pinned to claude/opus; it was not moved to another provider. Sign that account in again, then resume the mission: a fresh validator starts.");
    }
    /// The mission with a watcher: w1 (read-only) watches s1.
    fn watched() -> Mission {
        let mut m = mission();
        m.roles.insert("analyst".into(), Role { provider: "codex".into(), read_only: true, ..Default::default() });
        m.milestones[0].tasks.push(Task { id: "w1".into(), role: "analyst".into(), title: "Check the rail".into(), prompt: "Measure the 3V3 rail's width.".into(), watches: "s1".into(), ..Default::default() });
        m
    }
    /// The words the stand-in agents of the hub's tests act on: no text of Backplane's own to a watcher may hold one.
    fn plain(t: &str) -> bool { !["ZQWAIT", "ZQFAIL", "You are the validator"].iter().any(|w| t.contains(w)) }
    #[test] fn a_watcher_is_told_what_it_watches_and_that_it_is_held() {
        const REPORT: &str = "\n\nBefore you end, call mission_report: a short summary";
        let mut m = watched(); m.milestones[0].tasks[0].state = TaskState::Running; m.milestones[0].tasks[0].thread = "t-s1".into();
        let w = m.milestones[0].tasks[2].clone(); let p = task_prompt(&m, CONTRACT, &w, &[]);
        assert!(p.contains(&format!("Task w1 (role analyst): Check the rail\n\nMeasure the 3V3 rail's width.\n\nYou are the watcher of task s1 (Power), which is at work now in thread t-s1. You change nothing. If there is something to observe, call thread_wait on that thread (at most 240 s a call). Otherwise end your turn: Backplane holds your task and wakes you the moment s1 ends, with its report. Do not call wake_on. What follows about mission_report is for when you have been woken and have done your check, from the files as they are saved: before that it is refused.{REPORT}")), "{p}");
        assert!(p.ends_with("the next task sees of this one.") && plain(&p), "{p}");
        // the task it watches has not started (the hub starts it first, so this is said only of a plan nobody runs yet)
        m.milestones[0].tasks[0].state = TaskState::Pending; m.milestones[0].tasks[0].thread.clear(); let p = task_prompt(&m, CONTRACT, &w, &[]);
        assert!(p.contains("You are the watcher of task s1 (Power), which is about to start. You change nothing. End your turn: Backplane holds your task and wakes you the moment s1 ends, with its report. Do not call wake_on.") && !p.contains("thread_wait"), "{p}");
        // started after it has ended (no room beside it, or one task at a time): a plain check, with what that task said among its handoffs
        m.milestones[0].tasks[0].state = TaskState::Done; m.milestones[0].tasks[0].thread = "t-s1".into();
        let p = task_prompt(&m, CONTRACT, &w, &[("s1".into(), "drew it".into())]);
        assert!(p.contains(&format!("--- s1 ---\ndrew it\n\nYou are the watcher of task s1 (Power), which has already ended (done): there is nothing to wait for. You change nothing. Do your check now, from the files as they are saved; what s1 said, if anything, is among the handoffs above.{REPORT}")) && !p.contains("thread_wait") && !p.contains("wakes you") && plain(&p), "{p}");
        m.milestones[0].tasks[0].state = TaskState::Failed; m.milestones[0].tasks[0].title.clear();
        assert!(task_prompt(&m, CONTRACT, &w, &[]).contains("You are the watcher of task s1, which has already ended (failed): there is nothing to wait for."));
        // no other task is told any of it, and the person sees which task is a watcher
        assert!(!task_prompt(&m, CONTRACT, &m.milestones[0].tasks[1], &[]).contains("watcher"));
        let s = plan_summary(&watched());
        assert!(s.contains("M1 Schematic: Power (schematic), s2 (schematic), Check the rail (analyst, watches Power)\nGates: erc_zero, validator"), "{s}");
    }
    #[test] fn a_watcher_is_woken_with_what_its_task_said() {
        let mut m = watched(); m.milestones[0].tasks[0].state = TaskState::Done;
        let (x, w) = (m.milestones[0].tasks[0].clone(), m.milestones[0].tasks[2].clone());
        let r = Report { summary: " Drew the rail. ".into(), issues: vec!["C3 has no footprint".into()], ..Default::default() };
        let n = wake_note(&m, &w, &x, Some(&("s1".to_string(), Some(r), "its last words".to_string())));
        assert_eq!(n, "[Backplane mission mi1] Task s1 (Power) has ended (done).\n\nIts report:\nDrew the rail.\n\nStill open:\n- s1#1: C3 has no footprint\n\nNow do your check, from the files as they are saved, and call mission_report with what you found. You are task w1 and you change nothing.");
        assert!(plain(&n));
        // it sent no report: its last message; it said nothing at all: that
        let n = wake_note(&m, &w, &x, Some(&("s1".to_string(), None, " routed 41 of 41 nets ".to_string())));
        assert!(n.contains("has ended (done).\n\nIt sent no report. Its last message: routed 41 of 41 nets\n\nNow do your check"), "{n}");
        assert!(wake_note(&m, &w, &x, Some(&("s1".to_string(), None, " ".to_string()))).contains("\n\nIt sent no report and left no last message.\n\nNow do your check"));
        assert!(wake_note(&m, &w, &x, None).contains("\n\nIt sent no report and left no last message.\n\nNow do your check"));
        // it failed: the watcher is told so, checks what was left, and knows it may be held again
        m.milestones[0].tasks[0].state = TaskState::Failed; let mut x = m.milestones[0].tasks[0].clone(); x.title.clear();
        let n = wake_note(&m, &w, &x, Some(&("s1".to_string(), None, "the router died".to_string())));
        assert_eq!(n, "[Backplane mission mi1] Task s1 has ended (failed).\n\nIt sent no report. Its last message: the router died\n\nIt did not finish its work, and the mission asks the person whether it is run again. Now check what it left, from the files as they are saved, and call mission_report with what you found. You are task w1 and you change nothing. If s1 is run again before you have reported, Backplane holds your task again and wakes you when that run ends.");
        assert!(plain(&n));
        // a last message longer than a note holds is cut, and says so; the instruction is still the note's last word
        let n = wake_note(&m, &w, &x, Some(&("s1".to_string(), None, "q".repeat(NOTE_MAX * 2))));
        assert!(n.chars().count() <= NOTE_MAX && n.contains("\n[Backplane cut the note here: it was longer than a note holds.]\n\nIt did not finish its work") && n.ends_with("wakes you when that run ends."), "{}", n.chars().count());
    }
    #[test] fn a_playbook_is_inserted_before_the_report_sentence_and_the_last_sentence_stays_last() {
        let mut m = mission(); m.milestones[0].stage = "schematic".into();
        let p = task_prompt(&m, CONTRACT, &m.milestones[0].tasks[0], &[]);
        let pb = playbook("schematic", true);
        let i_pb = p.find(pb).expect("schematic writer playbook present");
        let i_rep = p.find("\n\nBefore you end, call mission_report:").unwrap();
        assert!(i_pb < i_rep && p.ends_with("If you sent no report, it is all the next task sees of this one."), "{p}");
        // read-only role gets no writer playbook
        m.roles.insert("analyst".into(), Role { provider: "codex".into(), read_only: true, ..Default::default() });
        m.milestones[0].tasks[0].role = "analyst".into();
        assert!(!task_prompt(&m, CONTRACT, &m.milestones[0].tasks[0], &[]).contains(pb));
        // layout playbook states the real kicad_edit route limit (60 s)
        let lp = playbook("layout", true);
        assert!(lp.contains("60 s") && lp.contains("checkpoint"), "{lp}");
        // plan_summary and round_note include stage guidance when a stage is set
        let ps = plan_summary(&m);
        assert!(ps.contains("M1 Schematic [schematic]") && ps.contains(stage_hint("schematic")), "{ps}");
        let mut r = rounds(); r.milestones[0].stage = "layout".into();
        let rn = round_note(&r, &r.milestones[0], &[], "");
        assert!(rn.contains("Stage guidance (layout):") && rn.contains("outline_closed") && rn.ends_with("The next round would be round 2 of at most 12."), "{rn}");
        // co-editing sheets_together note in plan_summary and task_prompt
        let mut c = mission(); c.sheets_together = true; c.coedit = true; c.milestones[0].tasks[0].files = vec!["power.kicad_sch".into()];
        assert!(plan_summary(&c).contains("Sheets are drawn at the same time while KiCad is open on this project (co-editing); one at a time otherwise."));
        let tp = task_prompt(&c, CONTRACT, &c.milestones[0].tasks[0], &[]);
        assert!(tp.contains("Other sheets are being edited at the same time. Touch only your sheet; do not annotate or run whole-schematic commands.") && tp.ends_with("If you sent no report, it is all the next task sees of this one."), "{tp}");
    }
}
