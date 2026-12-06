//! A mission end to end, with stand-in agents: scoped through the MCP endpoint as an agent calls it, approved as the person does, then run by
//! the hub: fresh threads with their role's settings, each told only its part, their ends taken by the hub and never sent to the orchestrator,
//! a read-only validator per milestone, a fix round, the pauses that need a decision, a restart in the middle, and the tick that keeps a
//! mission from sitting silently (a test calls `mission_tick` itself: no test's hub ticks by itself).
use super::*;
use crate::agents::mission::{self, APPROVE_NO, APPROVE_TOOL, APPROVE_YES};
use crate::missions::{Milestone, Mission, Role, State, Task, TaskState};

/// The codex stand-in with a mission's needs. A validator's turn stays open until a file `release` is beside the script, so the test gives the
/// verdict as a validator does, mid-turn. A task whose prompt says ZQFAIL dies once, then works. One that says ZQWAIT waits for a file `go`.
fn mission_standin(d: &Path) {
    const CASE: &str = "case \"$last\" in *slow*) sleep 2;; *die*) exit 3;; *hang*) sleep 60;; esac";
    assert!(CODEX_STANDIN.contains(CASE), "the codex stand-in's case line changed: this file rewrites it");
    script(d, "codex", &CODEX_STANDIN.replace(CASE, concat!("case \"$last\" in ",
        "*'You are the validator'*) n=0; while [ ! -f \"$D/release\" ] && [ $n -lt 900 ]; do sleep 0.1; n=$((n+1)); done;; ",
        "*ZQWAIT*) n=0; while [ ! -f \"$D/go\" ] && [ $n -lt 900 ]; do sleep 0.1; n=$((n+1)); done;; ",
        "*ZQFAIL*) if [ ! -f \"$D/failed-once\" ]; then : > \"$D/failed-once\"; exit 3; fi;; esac")));
}
async fn mission_up(name: &str, log: impl FnOnce(&Path) -> String) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir) {
    let mut sd = dir(&format!("{name}-bin")); mission_standin(&sd);
    let (hub, ag, h, w) = start(name, log, |_| Cli::standin(&sd)).await; sd.keep(h); sd.keep(w);
    // opt T1 into Mission Mode (the per-thread /mission flag; normal threads default to off)
    hub.commit(&json!({"$":"SettingSet","key":crate::missions::mode_key(T1),"value":"1","at":now_s()})).await.unwrap();
    (hub, ag, sd)
}
/// A tool called as an agent calls it: over the MCP endpoint of its thread.
async fn call(ag: &Arc<Agents>, thread: &str, name: &str, args: Value) -> (bool, Value) {
    let (st, r) = rpc_mcp(ag, thread, "", "tools/call", json!({"name":name,"arguments":args})).await; assert_eq!(st, 200, "{name}: {r}");
    (r["result"]["isError"] == false, tool_text(&r))
}
fn err(v: &Value) -> &str { v["error"].as_str().unwrap_or("") }
/// The mission as the log last has it.
fn mission_in(ev: &[Value]) -> Option<Mission> {
    ev.iter().rev().find(|e| is(e, "SettingSet") && e["key"].as_str().is_some_and(mission::is_mission_key)).and_then(|e| serde_json::from_str(e["value"].as_str()?).ok())
}
async fn mission_when(hub: &Arc<Hub>, what: &str, f: impl Fn(&Mission) -> bool) -> Mission {
    let ev = until(hub, 0, 90, |ev| mission_in(ev).is_some_and(|m| f(&m))).await;
    let m = mission_in(&ev).unwrap_or_default(); assert!(f(&m), "{what}: {}\n{:?}", serde_json::to_string(&m).unwrap(), said(&ev)); m
}
fn setting(ev: &[Value], key: &str) -> String { ev.iter().rev().find(|e| is(e, "SettingSet") && e["key"] == key).map(|e| e["value"].as_str().unwrap_or("").to_string()).unwrap_or_default() }
/// What the mission said in its orchestrator's thread.
fn said(ev: &[Value]) -> Vec<String> { ev.iter().filter(|e| is(e, "ActivityLogged") && e["kind"] == "mission").map(|e| e["summary"].as_str().unwrap_or("").to_string()).collect() }
fn says(ev: &[Value], what: &str) -> bool { said(ev).iter().any(|t| t.contains(what)) }
/// The log once the mission has said `what`. A change of the mission is written first and said after: a test that reads the log the moment
/// the state changed may be between the two.
async fn said_when(hub: &Arc<Hub>, what: &str) -> Vec<Value> { let ev = until(hub, 0, 60, |ev| says(ev, what)).await; assert!(says(&ev, what), "never said {what:?}: {:?}", said(&ev)); ev }
fn count(ev: &[Value], t: &str) -> usize { ev.iter().filter(|e| is(e, t)).count() }
/// What the orchestrator's thread was sent by the hub (a task's result would be one).
fn told(ev: &[Value]) -> Vec<&Value> { ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["role"] == "system").collect() }
fn title_of(ev: &[Value], thread: &str) -> String { ev.iter().find(|e| is(e, "ThreadCreated") && e["id"] == thread).map(|e| e["title"].as_str().unwrap_or("").to_string()).unwrap_or_default() }
/// The first message a thread was given: all a mission's thread knows.
fn brief_of(ev: &[Value], thread: &str) -> String { ev.iter().find(|e| is(e, "MessagePosted") && e["thread"] == thread && e["role"] == "user").map(|e| e["text"].as_str().unwrap_or("").to_string()).unwrap_or_default() }
fn task_id_of(ev: &[Value], thread: &str) -> String { ev.iter().find(|e| is(e, "TaskDelegated") && e["child"] == thread).map(|e| e["task"].as_str().unwrap_or("").to_string()).unwrap_or_default() }
fn pos(ev: &[Value], what: &str, f: impl Fn(&Value) -> bool) -> usize { ev.iter().position(|e| f(e)).unwrap_or_else(|| panic!("not in the log: {what}")) }
fn thread_of(m: &Mission, task: &str) -> String { m.task(task).map(|t| t.thread.clone()).unwrap_or_default() }
fn done(m: &Mission, task: &str) -> bool { m.task(task).is_some_and(|t| t.state == TaskState::Done) }
async fn open_approval(hub: &Arc<Hub>) -> Vec<String> {
    let ev = log_from(hub, 0).await;
    ev.iter().filter(|e| is(e, "AskOpened") && e["tool"] == APPROVE_TOOL).map(|e| e["id"].as_str().unwrap().to_string()).filter(|id| !ev.iter().any(|e| is(e, "AskClosed") && e["id"] == id.as_str())).collect()
}

const CONTRACT: &str = "# Validation contract\n- VAL-SCH-001: every IC has a decoupling capacitor (read the schematic).\n- VAL-SCH-002: the regulator's output is 3V3 (read the schematic).\n- VAL-PCB-001: the board outline is 40 x 30 mm (measure it).";
fn roles() -> Value { json!({"schematic":{"provider":"codex","effort":"high"},"layout":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}) }
fn plan() -> Value { json!([
    {"id":"M1","title":"Schematic","gates":["validator"],"tasks":[
        {"id":"s1","role":"schematic","title":"Power","prompt":"Draw the power sheet.","files":["power.kicad_sch"],"asserts":["VAL-SCH-001"]},
        {"id":"s2","role":"schematic","title":"MCU","prompt":"Write the MCU pin table.","files":["mcu-pins.csv"]},
        {"id":"s3","role":"schematic","prompt":"Wire the regulator to the MCU.","files":["power.kicad_sch"],"asserts":["VAL-SCH-002"],"needs":["s1"]}]},
    {"id":"M2","title":"Layout","gates":["validator"],"tasks":[
        {"id":"l1","role":"layout","prompt":"Draw the outline.","files":["board.kicad_pcb"],"asserts":["VAL-PCB-001"],"needs":["s3"]}]}]) }
/// A one-milestone mission of `tasks`, scoped and waiting for the person; the approval's ask id.
async fn scoped(hub: &Arc<Hub>, ag: &Arc<Agents>, extra: Value, tasks: Value) -> String {
    let mut a = json!({"brief":"A small board.","roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}});
    for (k, v) in extra.as_object().unwrap() { a[k.as_str()] = v.clone() }
    let (ok, r) = call(ag, T1, "mission_create", a).await; assert!(ok, "{r}");
    let (ok, r) = call(ag, T1, "mission_contract", json!({"markdown":"- VAL-A-001: it works (try it)."})).await; assert!(ok, "{r}");
    let (ok, r) = call(ag, T1, "mission_plan", json!({"milestones":[{"id":"M1","gates":["validator"],"tasks":tasks}]})).await; assert!(ok, "{r}");
    let open = open_approval(hub).await; assert_eq!(open.len(), 1, "one approval is open"); open[0].clone()
}

#[tokio::test(flavor = "multi_thread")] async fn a_mission_runs_from_its_brief_to_its_last_validation() {
    let (hub, ag, sd) = mission_up("mi1", |w| codex_log(w)).await;
    // scoped by the orchestrating thread: the contract before the plan, then the person is asked
    let (ok, c) = call(&ag, T1, "mission_create", json!({"brief":"A small sensor board.","roles":roles(),"parallel":2,"budget_usd":50})).await; assert!(ok, "{c}");
    let id = c["missionId"].as_str().unwrap().to_string();
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":plan()})).await; assert!(!ok && err(&r).contains("lock the validation contract"), "no plan before the contract: {r}");
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":CONTRACT})).await; assert!(ok, "{r}"); assert_eq!(r["assertions"], json!(["VAL-SCH-001", "VAL-SCH-002", "VAL-PCB-001"]));
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":plan()})).await; assert!(ok, "{r}");
    let ev = log_from(&hub, 0).await;
    let ask = ev.iter().find(|e| is(e, "AskOpened") && e["tool"] == APPROVE_TOOL).expect("the person is asked").clone();
    assert!(ask["thread"] == T1 && ask["kind"] == "input" && ask["options"] == format!("{APPROVE_YES}\n{APPROVE_NO}"), "{ask}");
    assert!(ask["detail"].as_str().unwrap().starts_with("Start this mission? 2 milestones, 4 tasks, 3 assertions in the contract. Budget: $50.00."), "{ask}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(count(&log_from(&hub, 0).await, "TaskDelegated"), 0, "nothing runs before the person's yes");
    ag.answer(ask["id"].as_str().unwrap(), APPROVE_YES).await.unwrap();

    // milestone 1: s1 and s2 together (two at a time, two documents: a sheet and a table), s3 after s1 (it needs it and writes its sheet), then the validator
    let m = mission_when(&hub, "M1 reaches its validator", |m| !m.milestones[0].validator.is_empty()).await;
    let ev = log_from(&hub, 0).await; assert!(says(&ev, "Mission approved"), "{:?}", said(&ev));
    let (s1, s2, s3, val) = (thread_of(&m, "s1"), thread_of(&m, "s2"), thread_of(&m, "s3"), m.milestones[0].validator.clone());
    assert!(["s1", "s2", "s3"].iter().all(|t| done(&m, t)) && m.task("l1").unwrap().state == TaskState::Pending, "{m:?}");
    let s1_done = pos(&ev, "s1 done", |e| is(e, "TaskStateSet") && e["task"] == task_id_of(&ev, &s1).as_str() && e["state"] == "done");
    assert!(pos(&ev, "s2 started", |e| is(e, "TaskDelegated") && e["child"] == s2.as_str()) < s1_done, "s2 starts while s1 is at work");
    assert!(pos(&ev, "s3 started", |e| is(e, "TaskDelegated") && e["child"] == s3.as_str()) > s1_done, "s3 waits for s1");
    assert_eq!((title_of(&ev, &s1), title_of(&ev, &s3), title_of(&ev, &val)), ("s1: Power".to_string(), "s3: schematic".to_string(), "Validate M1".to_string()));
    // each thread has its role's settings and belongs to the mission; only the validator is read-only
    assert_eq!((setting(&ev, &format!("effort.{s1}")), setting(&ev, &format!("review.ro.{s1}")), setting(&ev, &format!("review.ro.{val}"))), ("high".to_string(), String::new(), "pin".to_string()));
    for t in [&s1, &s2, &s3, &val] { assert_eq!(setting(&ev, &mission::of_key(t)), id, "{t}") }
    // and from the commit that creates it, before its first message: an end that comes at once is still the mission's to take
    for t in [&s1, &s2, &s3, &val] {
        let bound = pos(&ev, "the thread is bound", |e| is(e, "SettingSet") && e["key"] == mission::of_key(t).as_str());
        assert!(bound > pos(&ev, "the thread", |e| is(e, "ThreadCreated") && e["id"] == t.as_str()) && bound < pos(&ev, "its first message", |e| is(e, "MessagePosted") && e["thread"] == t.as_str()), "{t}");
        assert_eq!(ev.iter().filter(|e| is(e, "SettingSet") && e["key"] == mission::of_key(t).as_str()).count(), 1, "{t} is bound once");
        // and pinned there to what its role names: a limit its first turn meets moves it to no other provider
        let pinned = pos(&ev, "the thread is pinned", |e| is(e, "SettingSet") && e["key"] == crate::missions::pin_key(t).as_str());
        assert!(pinned > pos(&ev, "the thread", |e| is(e, "ThreadCreated") && e["id"] == t.as_str()) && pinned < pos(&ev, "its first message", |e| is(e, "MessagePosted") && e["thread"] == t.as_str()) && ev[pinned]["value"] == "1", "{t}");
    }
    assert!(!ev.iter().any(|e| is(e, "SettingSet") && e["key"] == crate::missions::pin_key(T1).as_str()), "no role named orchestrator: the mission's own thread is not pinned");
    // each is told its own part only; a later task gets the handoff of the task it needs; the validator gets the milestone's assertions and handoffs
    let (b1, b3, bv) = (brief_of(&ev, &s1), brief_of(&ev, &s3), brief_of(&ev, &val));
    assert!(b1.starts_with(&format!("[Backplane mission {id}] You are doing one task")) && b1.contains("Mission: A small sensor board.") && b1.contains("Task s1 (role schematic): Power\n\nDraw the power sheet."), "{b1}");
    assert!(b1.contains("Files you may write: power.kicad_sch.") && b1.contains("VAL-SCH-001: every IC") && !b1.contains("VAL-SCH-002") && !b1.contains("Handoffs from"), "{b1}");
    assert!(b3.contains(&format!("--- s1 ---\nre: [Backplane mission {id}] You are doing one task")) && b3.contains("VAL-SCH-002: the regulator") && !b3.contains("--- s2 ---") && !b3.contains("VAL-PCB-001"), "{b3}");
    assert!(bv.contains("You are the validator of milestone M1 (Schematic)") && bv.contains("VAL-SCH-001") && bv.contains("VAL-SCH-002") && !bv.contains("VAL-PCB-001") && bv.contains("--- s3 ---\nre: "), "{bv}");
    // the hub took every task's end: finished and marked delivered, and the orchestrator's thread was sent nothing
    assert_eq!((count(&ev, "TaskDelegated"), count(&ev, "TaskDelivered")), (4, 3)); assert!(told(&ev).is_empty(), "{:?}", told(&ev));

    // only the milestone's validator judges it, with names the contract has, and once
    let (ok, r) = call(&ag, &s1, "mission_verdict", json!({"failed":[]})).await; assert!(!ok && err(&r).contains("only the validator"), "{r}");
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"notes":"fine"})).await; assert!(!ok && err(&r).contains("failed is required"), "{r}");
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":["VAL-NOPE-001"]})).await; assert!(!ok && err(&r).contains("neither a gate nor an assertion"), "{r}");
    let (ok, r) = call(&ag, &val, "mission_plan", json!({"milestones":plan()})).await; assert!(!ok && err(&r).contains("only the thread that created the mission"), "{r}");
    let (ok, st) = call(&ag, &val, "mission_status", json!({})).await; assert!(ok && st["id"] == id.as_str() && st["milestone"] == "M1" && st["state"] == "running", "{st}");
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":["VAL-SCH-002"],"notes":"The regulator's output is 5 V."})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":[]})).await; assert!(!ok, "a verdict is given once: {r}");
    // a failed validation is one note to the orchestrator, which starts its turn; the validator's own end after its verdict changes nothing
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty() && ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1)).await;
    let note = told(&ev)[0].clone(); assert_eq!(note["msg"], format!("t:{val}:mi-M1-r1"));
    assert!(note["text"].as_str().unwrap().contains("Milestone M1 failed its validation (fix round 1 of 3): VAL-SCH-002.\n\nThe regulator's output is 5 V.\n\nPlan the fixes with `mission_fix`"), "{note}");
    std::fs::write(sd.join("release"), "").unwrap();
    let ev = until(&hub, 0, 60, |ev| count(ev, "TaskDelivered") == 4).await; assert_eq!(count(&ev, "TaskDelivered"), 4, "the validator's task ends");
    std::fs::remove_file(sd.join("release")).unwrap();
    let m = mission_in(&ev).unwrap(); assert!(m.state == State::Running && m.milestones[0].fixing && m.milestones[0].failed == ["VAL-SCH-002"], "{m:?}");

    // the orchestrator plans the fix; the hub runs it and validates again, in a fresh validator that hears of the fix only
    let fix = |ms: &str, role: &str| json!({"milestone":ms,"tasks":[{"id":"f1","role":role,"title":"Fix the regulator","prompt":"Set the regulator to 3V3.","files":["power.kicad_sch"],"asserts":["VAL-SCH-002"],"needs":["s3"]}]});
    let (ok, r) = call(&ag, T1, "mission_fix", fix("M2", "schematic")).await; assert!(!ok && err(&r).contains("is not waiting for fix tasks"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_fix", fix("M1", "nobody")).await; assert!(!ok && err(&r).contains("unknown role"), "{r}");
    let (ok, r) = call(&ag, &s1, "mission_fix", fix("M1", "schematic")).await; assert!(!ok, "only the orchestrator plans fixes: {r}");
    let (ok, r) = call(&ag, T1, "mission_fix", fix("M1", "schematic")).await; assert!(ok, "{r}");
    let m = mission_when(&hub, "M1 is validated again", |m| done(m, "f1") && !m.milestones[0].validator.is_empty()).await;
    let ev = log_from(&hub, 0).await; let (f1, val2) = (thread_of(&m, "f1"), m.milestones[0].validator.clone());
    assert!(val2 != val && title_of(&ev, &val2) == "Validate M1 (round 2)" && title_of(&ev, &f1) == "f1: Fix the regulator" && setting(&ev, &format!("review.ro.{val2}")) == "pin");
    assert!(brief_of(&ev, &f1).contains("--- s3 ---") && brief_of(&ev, &val2).contains("--- f1 ---") && !brief_of(&ev, &val2).contains("
--- s1 ---
"), "{}", brief_of(&ev, &val2));
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":[]})).await; assert!(!ok, "the first validator has had its say: {r}");
    let (ok, r) = call(&ag, &val2, "mission_verdict", json!({"failed":[],"notes":"All hold."})).await; assert!(ok, "{r}");

    // milestone 2 starts by itself, and its passing verdict ends the mission
    let m = mission_when(&hub, "M2 reaches its validator", |m| m.at == 1 && !m.milestones[1].validator.is_empty()).await;
    let ev = log_from(&hub, 0).await; let (l1, val3) = (thread_of(&m, "l1"), m.milestones[1].validator.clone());
    assert!(says(&ev, "Milestone M1 passed its validation.") && m.milestones[0].passed && title_of(&ev, &val3) == "Validate M2", "{:?}", said(&ev));
    assert!(brief_of(&ev, &l1).contains("--- s3 ---") && brief_of(&ev, &val3).contains("against the design as it is now:
- VAL-PCB-001: the board outline") && brief_of(&ev, &val3).contains("
--- l1 ---
"), "{}", brief_of(&ev, &val3));
    let (ok, r) = call(&ag, &val3, "mission_verdict", json!({"failed":[]})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| says(ev, "Mission complete")).await; assert!(says(&ev, "Mission complete: every milestone passed its validation."), "{:?}", said(&ev));
    let m = mission_in(&ev).unwrap(); assert!(m.state == State::Done && m.milestones.iter().all(|x| x.passed), "{m:?}"); assert_eq!(setting(&ev, &format!("mission.done.{id}")), "1");
    // five tasks and three validators, all children of the orchestrator; all it was ever sent is the one fix note
    assert_eq!(count(&ev, "TaskDelegated"), 8); assert!(ev.iter().filter(|e| is(e, "TaskDelegated")).all(|e| e["parent"] == T1 && e["depth"] == 1));
    assert_eq!(told(&ev).len(), 1, "{:?}", told(&ev)); assert_eq!(count(&ev, "AskOpened"), 1);
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await; assert!(ok && st["state"] == "done" && st["next"] == "done", "{st}");
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"The next board.","roles":roles()})).await; assert!(ok, "a finished mission's thread may start another: {r}");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_mission_pauses_for_a_decision_and_goes_on_when_told() {
    let (hub, ag, sd) = mission_up("mi2", |w| codex_log(w)).await;
    let ask = scoped(&hub, &ag, json!({}), json!([{"id":"w1","role":"worker","prompt":"ZQFAIL do the work.","asserts":["VAL-A-001"]}, {"id":"w2","role":"worker","prompt":"Then this.","needs":["w1"]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    // a task whose agent dies: the mission pauses and says why, the next task does not start, the orchestrator's thread is sent nothing
    let m = mission_when(&hub, "the failed task pauses it", |m| m.state == State::Paused).await; assert_eq!(m.why, "task w1 failed");
    let ev = said_when(&hub, "Mission paused: task w1 failed.").await; let first = thread_of(&m, "w1");
    assert!(says(&ev, "Mission paused: task w1 failed.") && m.task("w1").unwrap().state == TaskState::Failed && m.task("w2").unwrap().state == TaskState::Pending, "{:?}", said(&ev));
    assert!(ev.iter().any(|e| is(e, "TaskStateSet") && e["task"] == task_id_of(&ev, &first).as_str() && e["state"] == "failed"));
    assert_eq!((count(&ev, "TaskDelegated"), count(&ev, "TaskDelivered"), told(&ev).len()), (1, 1, 0));
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await; assert!(ok && st["next"] == "paused: task w1 failed", "{st}");
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"retry","task":"w2"})).await; assert!(!ok && err(&r).contains("did not fail"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"explode"})).await; assert!(!ok && err(&r).contains("unknown action"), "{r}");
    let (ok, r) = call(&ag, &first, "mission_control", json!({"action":"resume"})).await; assert!(!ok, "a task's thread does not steer the mission: {r}");
    // retried, it runs again in a fresh thread and the mission goes on to the validator
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"retry","task":"w1"})).await; assert!(ok && r["state"] == "running", "{r}");
    let m = mission_when(&hub, "the retried task and the next reach the validator", |m| m.state == State::Running && !m.milestones[0].validator.is_empty()).await;
    assert!(done(&m, "w1") && done(&m, "w2") && thread_of(&m, "w1") != first, "{m:?}"); let val = m.milestones[0].validator.clone();
    // a validator that ends with no verdict passes nothing: the mission pauses, and resumed, a fresh validator judges
    std::fs::write(sd.join("release"), "").unwrap();
    let m = mission_when(&hub, "the silent validator pauses it", |m| m.state == State::Paused).await; assert_eq!(m.why, "the validator of milestone M1 ended without a verdict");
    std::fs::remove_file(sd.join("release")).unwrap();
    assert!(m.milestones[0].validator.is_empty() && !m.milestones[0].passed, "{m:?}");
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":[]})).await; assert!(!ok, "its thread ended: it has no say now: {r}");
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"resume"})).await; assert!(ok, "{r}");
    let m = mission_when(&hub, "a fresh validator", |m| m.state == State::Running && !m.milestones[0].validator.is_empty()).await; let val2 = m.milestones[0].validator.clone(); assert!(val2 != val);
    let (ok, r) = call(&ag, &val2, "mission_verdict", json!({"failed":[]})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| says(ev, "Mission complete")).await; assert!(says(&ev, "Mission complete"), "{:?}", said(&ev));
    assert!(told(&ev).is_empty(), "no pause sent the orchestrator a task's result: {:?}", told(&ev)); ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_plan_is_asked_again_until_the_person_says_yes() {
    let (hub, ag, sd) = mission_up("mi3", |w| codex_log(w)).await;
    // what a mission must have before it exists
    let v = json!({"provider":"codex","read_only":true});
    for (a, why) in [(json!({"roles":{"validator":v}}), "brief is required"), (json!({"brief":"b"}), "roles"), (json!({"brief":"b","roles":{"worker":{"provider":"codex"}}}), "role named validator"),
        (json!({"brief":"b","roles":{"validator":{"provider":"codex"}}}), "read_only: true"), (json!({"brief":"b","roles":{"validator":v,"worker":{"provider":"nope"}}}), "not an agent this hub runs"),
        (json!({"brief":"b","roles":{"validator":v},"budget_usd":"lots"}), "budget_usd")] {
        let (ok, r) = call(&ag, T1, "mission_create", a.clone()).await; assert!(!ok && err(&r).contains(why), "{a}: {r}");
    }
    let (ok, r) = call(&ag, T1, "mission_status", json!({})).await; assert!(!ok && err(&r).contains("no mission"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"A small board.","roles":{"worker":{"provider":"codex"},"validator":v}})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"Another.","roles":{"validator":v}})).await; assert!(!ok && err(&r).contains("already belongs to mission"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":"It should work."})).await; assert!(!ok && err(&r).contains("names no assertion"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":"- VAL-A-001: it works.\n- VAL-A-002: it is small."})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":"- VAL-B-001: more."})).await; assert!(!ok && err(&r).contains("already locked"), "{r}");
    // a plan that would leave something unchecked is refused, and says what to change
    let t = |id: &str, role: &str, prompt: &str, asserts: &[&str], needs: &[&str]| json!({"id":id,"role":role,"prompt":prompt,"asserts":asserts,"needs":needs});
    let good = json!([{"id":"M1","gates":["validator"],"tasks":[t("p1", "worker", "ZQWAIT first.", &["VAL-A-001"], &[]), t("p2", "worker", "Second.", &["VAL-A-002"], &["p1"])]}]);
    for (ms, why) in [(json!([{"id":"M1","gates":[],"tasks":[t("p1", "worker", "x", &["VAL-A-001", "VAL-A-002"], &[])]}]), "has no gate that judges it"),
        (json!([{"id":"M1","gates":["validator"],"tasks":[t("p1", "nobody", "x", &["VAL-A-001", "VAL-A-002"], &[])]}]), "unknown role"),
        (json!([{"id":"M1","gates":["validator"],"tasks":[t("p1", "worker", " ", &["VAL-A-001", "VAL-A-002"], &[])]}]), "has no prompt"),
        (json!([{"id":"M1","gates":["validator"],"tasks":[t("p1", "worker", "x", &["VAL-A-001"], &[])]}]), "VAL-A-002"),
        (json!([{"id":"M1","gates":["validator", "magic"],"tasks":[t("p1", "worker", "x", &["VAL-A-001", "VAL-A-002"], &[])]}]), "unknown gate"),
        (json!([{"id":"M1","gates":["validator"],"tasks":[t("p1", "worker", "x", &["VAL-A-001", "VAL-A-002"], &["p9"])]}]), "needs p9"),
        (json!("soon"), "milestones must be a list")] {
        let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":ms})).await; assert!(!ok && err(&r).contains(why), "{why}: {r}");
    }
    assert!(open_approval(&hub).await.is_empty(), "a refused plan asks nobody");
    // not yet: the plan is open again and nothing ran
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":good})).await; assert!(ok, "{r}");
    let a1 = open_approval(&hub).await; assert_eq!(a1.len(), 1); ag.answer(&a1[0], APPROVE_NO).await.unwrap();
    let m = mission_when(&hub, "not approved", |m| m.state == State::Scoping).await; assert_eq!(m.contract.len(), 2, "the contract stays locked");
    let ev = said_when(&hub, "plan is not approved").await; assert!(count(&ev, "TaskDelegated") == 0 && open_approval(&hub).await.is_empty(), "{:?}", said(&ev));
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"pause"})).await; assert!(!ok, "there is nothing to pause yet: {r}");
    // planned twice before an answer: the first ask is closed, one is open, and an answer to the old one starts nothing
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":good})).await; assert!(ok, "{r}"); let a2 = open_approval(&hub).await;
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":good})).await; assert!(ok, "{r}"); let a3 = open_approval(&hub).await;
    assert!(a2.len() == 1 && a3.len() == 1 && a2 != a3, "{a2:?} {a3:?}");
    let ev = log_from(&hub, 0).await; assert!(ev.iter().any(|e| is(e, "AskClosed") && e["id"] == a2[0].as_str() && e["answer"] == "replaced by a new plan"));
    let _ = ag.answer(&a2[0], APPROVE_YES).await; tokio::time::sleep(Duration::from_millis(300)).await;
    let ev = log_from(&hub, 0).await; assert!(mission_in(&ev).unwrap().state == State::Awaiting && count(&ev, "TaskDelegated") == 0, "a closed ask approves nothing");
    // yes: it runs. Paused by its orchestrator, the task at work still ends and is taken, and nothing new starts until it is resumed
    ag.answer(&a3[0], APPROVE_YES).await.unwrap();
    mission_when(&hub, "the first task is at work", |m| m.task("p1").is_some_and(|t| t.state == TaskState::Running)).await;
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"pause"})).await; assert!(ok && r["state"] == "paused" && r["why"] == "paused by its orchestrator", "{r}");
    std::fs::write(sd.join("go"), "").unwrap();
    mission_when(&hub, "the task at work ends while paused", |m| done(m, "p1")).await; tokio::time::sleep(Duration::from_millis(600)).await;
    let ev = log_from(&hub, 0).await; let m = mission_in(&ev).unwrap();
    assert!(m.state == State::Paused && m.task("p2").unwrap().state == TaskState::Pending && count(&ev, "TaskDelegated") == 1, "{m:?}");
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"resume"})).await; assert!(ok && r["state"] == "running", "{r}");
    let m = mission_when(&hub, "resumed, it reaches the validator", |m| done(m, "p2") && !m.milestones[0].validator.is_empty()).await; assert_eq!(m.state, State::Running);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_cancelled_task_and_spent_fix_rounds_pause_the_mission() {
    let (hub, ag, sd) = mission_up("mi4", |w| codex_log(w)).await;
    let ask = scoped(&hub, &ag, json!({"max_rounds":1}), json!([{"id":"w1","role":"worker","prompt":"ZQWAIT do the work.","asserts":["VAL-A-001"]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    // the orchestrator cancels a task of its mission: a failed task of the mission, not one left at work for ever
    let m = mission_when(&hub, "the task is at work", |m| m.task("w1").is_some_and(|t| t.state == TaskState::Running)).await;
    let k = task_id_of(&log_from(&hub, 0).await, &thread_of(&m, "w1")); assert!(!k.is_empty());
    let (ok, r) = ag.tool_task_cancel(T1, &json!({"taskId":k})).await; assert!(ok && r["state"] == "cancelled", "{r}");
    let m = mission_when(&hub, "the cancelled task pauses it", |m| m.state == State::Paused).await; assert_eq!(m.why, "task w1 failed");
    let ev = log_from(&hub, 0).await; assert!(ev.iter().any(|e| is(e, "TaskDelivered") && e["task"] == k.as_str()) && told(&ev).is_empty(), "{:?}", told(&ev));
    std::fs::write(sd.join("go"), "").unwrap();
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"retry","task":"w1"})).await; assert!(ok, "{r}");
    // one fix round allowed: the first failed validation asks for fixes, the second pauses for the person
    let m = mission_when(&hub, "the validator", |m| m.state == State::Running && !m.milestones[0].validator.is_empty()).await; let val = m.milestones[0].validator.clone();
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":["VAL-A-001"],"notes":"It does not work."})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; assert!(told(&ev)[0]["text"].as_str().unwrap().contains("(fix round 1 of 1): VAL-A-001."), "{:?}", told(&ev));
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[]})).await; assert!(!ok && err(&r).contains("at least one task"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[{"id":"f1","role":"worker","prompt":"Make it work.","asserts":["VAL-A-001"]}]})).await; assert!(ok, "{r}");
    let m = mission_when(&hub, "validated again", |m| done(m, "f1") && !m.milestones[0].validator.is_empty()).await; let val2 = m.milestones[0].validator.clone();
    let (ok, r) = call(&ag, &val2, "mission_verdict", json!({"failed":["VAL-A-001", "validator"],"notes":"Still broken."})).await; assert!(ok, "{r}");
    let m = mission_when(&hub, "out of rounds", |m| m.state == State::Paused).await; assert_eq!(m.why, "milestone M1 still fails after 1 fix rounds: VAL-A-001, validator");
    let ev = log_from(&hub, 0).await; assert!(says(&ev, "Mission paused: milestone M1 still fails after 1 fix rounds") && says(&ev, "Still broken."), "{:?}", said(&ev));
    assert_eq!(told(&ev).len(), 1, "no second fix note: the person decides now"); assert!(!m.milestones[0].passed);
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[{"id":"f2","role":"worker","prompt":"Again."}]})).await; assert!(!ok, "a paused mission takes no fix: {r}");
    ag.shutdown();
}

/// Two sheets of one folder are one document (KiCad writes both through their root): the hub says with the plan's answer, and in the plan
/// the person approves, that their tasks will take turns, and it starts the second only when the first has ended, while a task of another
/// document runs beside the first.
#[tokio::test(flavor = "multi_thread")] async fn two_sheet_tasks_take_turns() {
    let (hub, ag, sd) = mission_up("mi20", |w| codex_log(w)).await;
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"A small board.","roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}},"parallel":2})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":"- VAL-A-001: it works (try it)."})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":[{"id":"M1","gates":["validator"],"tasks":[
        {"id":"a","role":"worker","title":"Power","prompt":"ZQWAIT draw the power sheet.","files":["power.kicad_sch"],"asserts":["VAL-A-001"]},
        {"id":"b","role":"worker","title":"MCU","prompt":"Draw the MCU sheet.","files":["mcu.kicad_sch"]},
        {"id":"c","role":"worker","title":"Parts","prompt":"ZQWAIT write the parts list.","files":["bom.csv"]}]}]})).await; assert!(ok, "{r}");
    // said to the orchestrator while the plan can still be changed, and to the person who approves it
    assert_eq!(r["oneAtATime"], json!([["a", "b"]]), "{r}");
    assert!(r["note"].as_str().unwrap().contains("These tasks write the same document and will run one after the other: a, b."), "{r}");
    let ev = log_from(&hub, 0).await; let ask = ev.iter().find(|e| is(e, "AskOpened") && e["tool"] == APPROVE_TOOL).expect("the person is asked").clone();
    assert!(ask["detail"].as_str().unwrap().ends_with("\n\nOne at a time (same document): a, b"), "{ask}");
    ag.answer(ask["id"].as_str().unwrap(), APPROVE_YES).await.unwrap();

    // two at a time: the first sheet's task and the parts list. The second sheet's task waits as it is, with no thread
    let running = |m: &Mission, t: &str| m.task(t).is_some_and(|x| x.state == TaskState::Running);
    let m = mission_when(&hub, "a and c are at work", |m| running(m, "a") && running(m, "c")).await;
    assert!(m.task("b").is_some_and(|t| t.state == TaskState::Pending && t.thread.is_empty()) && m.state == State::Running, "{m:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let ev = log_from(&hub, 0).await; assert_eq!(count(&ev, "TaskDelegated"), 2, "the second sheet's task is not started beside the first");
    assert!(mission_in(&ev).unwrap().task("b").is_some_and(|t| t.state == TaskState::Pending), "it still waits");

    // the first sheet's task ends: now the second runs, and the milestone goes on to its validator
    std::fs::write(sd.join("go"), "").unwrap();
    let m = mission_when(&hub, "M1 reaches its validator", |m| !m.milestones[0].validator.is_empty()).await;
    assert!(["a", "b", "c"].iter().all(|t| done(&m, t)), "{m:?}");
    let ev = log_from(&hub, 0).await; let (a, b, c) = (thread_of(&m, "a"), thread_of(&m, "b"), thread_of(&m, "c"));
    let a_done = pos(&ev, "a done", |e| is(e, "TaskStateSet") && e["task"] == task_id_of(&ev, &a).as_str() && e["state"] == "done");
    assert!(pos(&ev, "b started", |e| is(e, "TaskDelegated") && e["child"] == b.as_str()) > a_done, "the second sheet waits for the first");
    assert!(pos(&ev, "c started", |e| is(e, "TaskDelegated") && e["child"] == c.as_str()) < a_done, "another document's task runs beside it");
    assert!(brief_of(&ev, &b).contains("Files you may write: mcu.kicad_sch. Write no other design file: other tasks hold them. Backplane refuses a KiCad write outside them."), "{}", brief_of(&ev, &b));
    assert_eq!(count(&ev, "TaskDelegated"), 4, "three tasks and the validator"); assert!(told(&ev).is_empty(), "{:?}", told(&ev));
    ag.shutdown();
}

/// A one-task mission at its validator: the mission and the validator's thread.
async fn at_validator(hub: &Arc<Hub>, ag: &Arc<Agents>) -> (Mission, String) {
    let ask = scoped(hub, ag, json!({}), json!([{"id":"w1","role":"worker","prompt":"Do the work.","asserts":["VAL-A-001"]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let m = mission_when(hub, "the validator", |m| !m.milestones[0].validator.is_empty()).await; let val = m.milestones[0].validator.clone(); (m, val)
}

/// The orchestrator's thread settled while its mission worked (it only waits, so it looks idle). A settled thread files what the hub sends
/// it and starts no turn: the fix note brings it back first, then starts its turn, or the mission would wait for fixes nobody plans.
#[tokio::test(flavor = "multi_thread")] async fn a_fix_note_reaches_a_settled_orchestrator() {
    let (hub, ag, _sd) = mission_up("mi10", |w| codex_log(w)).await;
    let (_, val) = at_validator(&hub, &ag).await;
    ag.commit_events(vec![json!({"$":"ThreadSettled","id":T1,"manual":false,"at":now_s()})]).await;
    assert!(ag.world().await.threads.get(T1).is_some_and(|t| t.settled), "the orchestrator's thread is settled");
    let from = len(&hub).await;
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":["VAL-A-001"],"notes":"It does not work."})).await; assert!(ok, "{r}");
    let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1)).await;
    let back = pos(&ev, "the thread is brought back", |e| is(e, "ThreadUnsettled") && e["id"] == T1);
    let note = pos(&ev, "the note", |e| is(e, "MessagePosted") && e["thread"] == T1 && e["role"] == "system");
    let turn = pos(&ev, "its turn", |e| turn_is(e, "running") && e["thread"] == T1);
    assert!(back < note && note < turn, "brought back, then told, then at work: {back} {note} {turn}");
    assert_eq!(ev[note]["msg"], format!("t:{val}:mi-M1-r1")); assert!(ev[note]["text"].as_str().unwrap().contains("(fix round 1 of 3): VAL-A-001.\n\nIt does not work."), "{}", ev[note]);
    assert!(ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1), "the orchestrator's turn ran: {:?}", said(&ev));
    assert!(!ag.world().await.threads.get(T1).is_some_and(|t| t.settled), "it is not settled any more");
    let m = mission_when(&hub, "the note left the outbox", |m| m.outbox.is_empty() && m.told == ["M1-r1"]).await; assert!(m.state == State::Running && m.milestones[0].fixing, "{m:?}");
    assert_eq!(told(&log_from(&hub, 0).await).len(), 1, "one note"); ag.shutdown();
}

/// A note counts as delivered by its marker, and the marker is written in the commit that posts the note: at no moment is the note in the
/// thread and still owed (it would be sent twice), or marked and not in the thread (it would be lost).
#[tokio::test(flavor = "multi_thread")] async fn the_told_marker_is_in_the_posts_commit() {
    let (hub, ag, _sd) = mission_up("mi11", |w| codex_log(w)).await;
    let (m, val) = at_validator(&hub, &ag).await; let mark = mission::told_key(&m.id, "M1-r1");
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":["VAL-A-001"],"notes":"It does not work."})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| !setting(ev, &mark).is_empty() && ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1)).await;
    assert_eq!(setting(&ev, &mark), "1", "the note's marker: {:?}", said(&ev));
    // the marker lies inside the commit that starts the orchestrator's turn: after the message, before what that commit writes after it
    let post = pos(&ev, "the note", |e| is(e, "MessagePosted") && e["thread"] == T1 && e["role"] == "system");
    let at = pos(&ev, "its marker", |e| is(e, "SettingSet") && e["key"] == mark.as_str());
    let last = pos(&ev, "the turn's input", |e| is(e, "SettingSet") && e["key"] == format!("fallback.input.{T1}").as_str());
    assert!(post < at && at < last, "the marker is written with the message: {post} {at} {last}");
    assert_eq!((told(&ev).len(), ev.iter().filter(|e| is(e, "SettingSet") && e["key"] == mark.as_str()).count()), (1, 1), "one message, one marker");
    // delivered, the note is out of the outbox, and pumping the mission again sends nothing
    let m = mission_when(&hub, "the note left the outbox", |m| m.outbox.is_empty() && m.told == ["M1-r1"]).await; assert!(m.milestones[0].fixing, "{m:?}");
    ag.mission_pump(&m.id).await; tokio::time::sleep(Duration::from_millis(300)).await;
    let ev = log_from(&hub, 0).await; assert_eq!(told(&ev).len(), 1, "one note, however often the mission is pumped: {:?}", told(&ev)); ag.shutdown();
}

fn ev_line(v: Value) -> String { format!("{v}\n") }
fn kept(state: State, tasks: Vec<Task>) -> Mission {
    let mut m = Mission { id: "miA".into(), project: "p1".into(), brief: "A small board.".into(), thread: T1.into(), state, parallel: 1, contract: vec!["VAL-A-001".into()], ..Default::default() };
    m.roles.insert("worker".into(), Role { provider: "codex".into(), ..Default::default() }); m.roles.insert("validator".into(), Role { provider: "codex".into(), read_only: true, ..Default::default() });
    m.milestones = vec![Milestone { id: "M1".into(), gates: vec!["validator".into()], tasks, ..Default::default() }]; m
}
fn kept_log(w: &Path, n: usize, m: &Mission, extra: &str) -> String {
    base_log(w, n, "").replace("\"provider\":\"claude\"", "\"provider\":\"codex\"")
        + &ev_line(json!({"$":"SettingSet","key":"mission.miA","value":serde_json::to_string(m).unwrap(),"at":1700000050}))
        + &ev_line(json!({"$":"SettingSet","key":format!("mission.of.{T1}"),"value":"miA","at":1700000050}))
        + &ev_line(json!({"$":"SettingSet","key":"mission.contract.miA","value":"- VAL-A-001: it works.","at":1700000050})) + extra
}

/// The hub stopped after a task's turn ended and before it took the end: at the next start the mission takes it (the orchestrator is sent
/// nothing) and goes on with the task that waited.
#[tokio::test(flavor = "multi_thread")] async fn a_restart_between_a_tasks_end_and_the_next_task_loses_nothing() {
    let child = tid(1);
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Running, thread: child.clone(), ..Default::default() };
    let w2 = Task { id: "w2".into(), role: "worker".into(), prompt: "Second.".into(), needs: vec!["w1".into()], ..Default::default() };
    let m = kept(State::Running, vec![w1, w2]);
    let extra = ev_line(json!({"$":"SettingSet","key":format!("mission.of.{child}"),"value":"miA","at":1700000051}))
        + &ev_line(json!({"$":"TaskDelegated","task":"k1","parent":T1,"child":child,"depth":1,"provider":"codex","model":"","at":1700000052}))
        + &ev_line(json!({"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":1700000052}))
        + &ev_line(json!({"$":"MessagePosted","thread":child,"msg":"m1","role":"user","text":"First.","at":1700000053}))
        + &ev_line(json!({"$":"TurnChanged","thread":child,"state":"running","at":1700000053}))
        + &ev_line(json!({"$":"MessagePosted","thread":child,"msg":"m2","role":"assistant","text":"did the first","at":1700000054}))
        + &ev_line(json!({"$":"TurnChanged","thread":child,"state":"completed","at":1700000054}));
    let (hub, ag, _sd) = mission_up("mi5", |w| kept_log(w, 2, &m, &extra)).await;
    let m = mission_when(&hub, "the mission goes on to its validator", |m| done(m, "w1") && done(m, "w2") && !m.milestones[0].validator.is_empty()).await;
    let ev = log_from(&hub, 0).await;
    assert!(ev.iter().any(|e| is(e, "TaskStateSet") && e["task"] == "k1" && e["state"] == "done") && ev.iter().any(|e| is(e, "TaskDelivered") && e["task"] == "k1"), "the interrupted end is taken");
    assert!(told(&ev).is_empty(), "and not delivered to the orchestrator: {:?}", told(&ev));
    assert!(brief_of(&ev, &thread_of(&m, "w2")).contains("--- w1 ---\ndid the first"), "the next task gets its handoff: {}", brief_of(&ev, &thread_of(&m, "w2")));
    ag.shutdown();
}

/// A mission approved just before the hub stopped starts its tasks at the next start; one still waiting for the person keeps its ask open.
#[tokio::test(flavor = "multi_thread")] async fn a_restart_starts_an_approved_mission_and_keeps_an_unanswered_approval() {
    let w1 = || Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], ..Default::default() };
    let m = kept(State::Running, vec![w1()]);
    let (hub, ag, _sd) = mission_up("mi6", |w| kept_log(w, 1, &m, "")).await;
    mission_when(&hub, "the approved mission starts with no one asking", |m| done(m, "w1") && !m.milestones[0].validator.is_empty()).await; ag.shutdown();

    let m = kept(State::Awaiting, vec![w1()]);
    let ask = ev_line(json!({"$":"AskOpened","id":"q7","thread":T1,"kind":"input","tool":APPROVE_TOOL,"detail":"Start this mission?","options":format!("{APPROVE_YES}\n{APPROVE_NO}"),"at":1700000060}))
        + &ev_line(json!({"$":"PendingChanged","thread":T1,"count":1,"at":1700000060}));
    let (hub, ag, _sd2) = mission_up("mi7", |w| kept_log(w, 1, &m, &ask)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let ev = log_from(&hub, 0).await; assert!(!ev.iter().any(|e| is(e, "AskClosed")) && count(&ev, "TaskDelegated") == 0, "the ask stays open and nothing starts");
    ag.answer("q7", APPROVE_YES).await.unwrap();
    mission_when(&hub, "approved after the restart, it runs", |m| done(m, "w1") && !m.milestones[0].validator.is_empty()).await; ag.shutdown();
}

/// The hub stopped a moment after it counted a note's first try and before the message was in the log: at the next start the note is sent
/// again without waiting for its gap, as a new message, and leaves the outbox. The mission was paused meanwhile: it is still told what it
/// is owed, and it stays paused.
#[tokio::test(flavor = "multi_thread")] async fn a_restart_sends_a_note_that_was_still_owed() {
    let child = tid(1);
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Done, thread: child.clone(), ..Default::default() };
    let mut m = kept(State::Paused, vec![w1]); m.why = "paused by its orchestrator".into();
    m.milestones[0].round = 1; m.milestones[0].failed = vec!["VAL-A-001".into()]; m.milestones[0].fixing = true;
    assert!(m.note("M1-r1", "", &child, "Milestone M1 failed its validation: it does not work. Plan the fixes.")); m.tried("M1-r1", now_s());
    let (hub, ag, _sd) = mission_up("mi12", |w| kept_log(w, 2, &m, "")).await;
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty() && ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1)).await;
    let note = told(&ev).first().cloned().cloned().unwrap_or_else(|| panic!("the owed note was not sent: {:?}", said(&ev)));
    assert_eq!(note["msg"], format!("t:{child}:mi-M1-r1-2"), "the second try is a message of its own");
    assert_eq!(note["text"], "Milestone M1 failed its validation: it does not work. Plan the fixes.");
    assert!(ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1), "the orchestrator's turn ran");
    assert_eq!(setting(&ev, &mission::told_key("miA", "M1-r1")), "1");
    let m = mission_when(&hub, "the note left the outbox", |m| m.outbox.is_empty() && m.told == ["M1-r1"]).await; assert_eq!(m.state, State::Paused, "{m:?}");
    assert_eq!(told(&log_from(&hub, 0).await).len(), 1, "one note"); ag.shutdown();
}

/// A mission of `milestones` with one assertion, scoped and waiting for the person; the approval's ask id.
async fn planned(hub: &Arc<Hub>, ag: &Arc<Agents>, milestones: Value) -> String {
    let (ok, r) = call(ag, T1, "mission_create", json!({"brief":"A small board.","roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}})).await; assert!(ok, "{r}");
    let (ok, r) = call(ag, T1, "mission_contract", json!({"markdown":"- VAL-A-001: it works (try it)."})).await; assert!(ok, "{r}");
    let (ok, r) = call(ag, T1, "mission_plan", json!({"milestones":milestones})).await; assert!(ok, "{r}");
    let open = open_approval(hub).await; assert_eq!(open.len(), 1, "one approval is open"); open[0].clone()
}
/// KiCad's ERC report with these errors and a warning (which fails nothing).
fn erc(errors: &[&str]) -> Value {
    let mut v: Vec<Value> = errors.iter().map(|d| json!({"type":"pin_not_connected","severity":"error","description":d,"items":[{"description":"Symbol U1 Pin 3"}]})).collect();
    v.push(json!({"type":"lib_symbol_issues","severity":"warning","description":"a warning"}));
    json!({"sheets":[{"path":"/","violations":v}]})
}
/// KiCad's ERC report of a hierarchy: each sheet by its path, with these errors and a warning (which fails nothing).
fn erc_sheets(sheets: &[(&str, &[&str])]) -> Value {
    json!({"sheets": sheets.iter().map(|(path, errors)| {
        let mut v: Vec<Value> = errors.iter().map(|d| json!({"type":"pin_not_connected","severity":"error","description":d,"items":[{"description":"Symbol U1 Pin 3"}]})).collect();
        v.push(json!({"type":"lib_symbol_issues","severity":"warning","description":"a warning"}));
        json!({"path":path,"violations":v})
    }).collect::<Vec<_>>()})
}
/// Backplane's own reading of a saved board whose Edge.Cuts holds `faces` separate closed shapes and nothing else, as kicad/outline_report.rs writes it.
fn outline(faces: usize) -> Value {
    json!({"edge_cuts_items":faces,"unread_edge_items":0,"snap_um_used":1.0,"face_count":faces,"micron_seams":[],"open_gaps":[],"self_intersections":[],"min_radius_mm":null,"arc_count":0,
        "faces":(0..faces).map(|i| json!({"area_mm2":1200.0,"perimeter_mm":140.0,"bbox":[100.0 + 50.0 * i as f64,100.0,140.0 + 50.0 * i as f64,130.0],"vertices":4,"holes":[]})).collect::<Vec<_>>()})
}
fn drc(unrouted: usize) -> Value { json!({"violations":[{"type":"silk_overlap","severity":"warning","description":"a warning"}],"schematic_parity":[],
    "unconnected_items":(0..unrouted).map(|_| json!({"type":"unconnected_items","severity":"error","description":"Missing connection between items","items":[{"description":"Pad 1 [GND] of J5"}]})).collect::<Vec<_>>()}) }

/// KiCad's own ERC faults the schematic: the milestone goes back for fixes with what KiCad found, and no validator is spent on it. Fixed, the
/// validator is told what Backplane already checked and what it could not (no board is saved here), so only that is left to it.
#[tokio::test(flavor = "multi_thread")] async fn backplanes_own_checks_fail_a_milestone_before_any_validator_runs() {
    let (hub, ag, _sd) = mission_up("mi8", |w| codex_log(w)).await;
    mission::report_set(&hub, "erc", Ok(erc(&["Pin not connected"])));
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["erc_zero","drc_zero","validator"],"tasks":[{"id":"w1","role":"worker","prompt":"Draw it.","asserts":["VAL-A-001"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; let m = mission_in(&ev).unwrap();
    let note = told(&ev).first().cloned().cloned().unwrap_or_else(|| panic!("no fix note: {:?} {m:?}", said(&ev)));
    assert!(note["text"].as_str().unwrap().contains("Milestone M1 failed its validation (fix round 1 of 3): erc_zero.\n\nerc_zero: 1 finding in KiCad's own check of the saved files.\n- Pin not connected [pin_not_connected]: Symbol U1 Pin 3\n\nPlan the fixes"), "{note}");
    assert_eq!(note["msg"], format!("t:{}:mi-M1-r1", thread_of(&m, "w1")));
    assert!(m.state == State::Running && m.milestones[0].fixing && m.milestones[0].failed == ["erc_zero"] && m.milestones[0].validator.is_empty(), "{m:?}");
    assert_eq!(count(&ev, "TaskDelegated"), 1, "no validator was started for a schematic KiCad already faults");
    mission::report_set(&hub, "erc", Ok(erc(&[])));
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[{"id":"f1","role":"worker","prompt":"Connect the pin.","asserts":["VAL-A-001"]}]})).await; assert!(ok, "{r}");
    let m = mission_when(&hub, "the fixed milestone reaches its validator", |m| done(m, "f1") && !m.milestones[0].validator.is_empty()).await; let val = m.milestones[0].validator.clone();
    let bv = brief_of(&log_from(&hub, 0).await, &val);
    assert!(bv.contains("Backplane ran these checks itself on the saved files and they pass: erc_zero. Do not run them again.") && bv.contains("report by its name each one that does not pass: drc_zero."), "{bv}");
    // the validator may still fail a check by its name
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":["drc_zero"],"notes":"Two tracks touch."})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| told(ev).len() == 2).await; assert!(told(&ev).len() == 2 && told(&ev)[1]["text"].as_str().unwrap().contains("(fix round 2 of 3): drc_zero.\n\nTwo tracks touch."), "{:?}", told(&ev));
    ag.shutdown();
}

/// A milestone whose gates are all Backplane's own checks passes on KiCad's word alone, with no validator; a check that cannot be run passes
/// nothing: the mission pauses and says which.
#[tokio::test(flavor = "multi_thread")] async fn a_milestone_of_backplanes_own_checks_needs_no_validator() {
    let (hub, ag, _sd) = mission_up("mi9", |w| codex_log(w)).await;
    mission::report_set(&hub, "erc", Ok(erc(&[])));
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["erc_zero"],"tasks":[{"id":"a1","role":"worker","prompt":"Draw it.","asserts":["VAL-A-001"]}]},
        {"id":"M2","gates":["drc_zero","unrouted_zero"],"tasks":[{"id":"b1","role":"worker","prompt":"Route it.","needs":["a1"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let m = mission_when(&hub, "the board cannot be checked: it pauses", |m| m.state == State::Paused).await;
    assert_eq!(m.why, "drc_zero of milestone M2 could not be checked: the project has no saved board"); assert!(m.milestones[0].passed && !m.milestones[1].passed && done(&m, "b1"), "{m:?}");
    let ev = said_when(&hub, "Mission paused: drc_zero of milestone M2 could not be checked").await; assert!(says(&ev, "Milestone M1 passed Backplane's own checks: erc_zero."), "{:?}", said(&ev));
    assert_eq!((count(&ev, "TaskDelegated"), told(&ev).len()), (2, 0), "two tasks, no validator");
    // the board is there now, with a connection left unrouted: a fix round, told what KiCad found
    mission::report_set(&hub, "drc", Ok(drc(1)));
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"resume"})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; assert!(!told(&ev).is_empty(), "{:?}", said(&ev));
    assert!(told(&ev)[0]["text"].as_str().unwrap().contains("(fix round 1 of 3): unrouted_zero.\n\nunrouted_zero: 1 finding in KiCad's own check of the saved files.\n- Missing connection between items [unconnected_items]: Pad 1 [GND] of J5"), "{:?}", told(&ev));
    mission::report_set(&hub, "drc", Ok(drc(0)));
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M2","tasks":[{"id":"f1","role":"worker","prompt":"Route the last net."}]})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| says(ev, "Mission complete")).await;
    assert!(says(&ev, "Mission complete") && says(&ev, "Milestone M2 passed Backplane's own checks: drc_zero, unrouted_zero."), "{:?}", said(&ev));
    assert_eq!((count(&ev, "TaskDelegated"), told(&ev).len()), (3, 1), "three tasks and never a validator"); ag.shutdown();
}

/// A task sends its result up while it is at work, as an agent does: the tool, called on its own thread in the middle of its turn. The task
/// after it is handed that report (the checks marked as the worker's word, the values by name, what is left open by its number) and not
/// the thread's last words, and so is the validator. A task that sent none hands off its last words, as before.
#[tokio::test(flavor = "multi_thread")] async fn a_report_is_the_handoff_the_next_task_gets() {
    let (hub, ag, sd) = mission_up("mi13", |w| codex_log(w)).await;
    let ask = scoped(&hub, &ag, json!({}), json!([{"id":"w1","role":"worker","prompt":"ZQWAIT measure the outline.","asserts":["VAL-A-001"]}, {"id":"w2","role":"worker","prompt":"Place the holes.","needs":["w1"]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let m = mission_when(&hub, "the first task is at work", |m| m.task("w1").is_some_and(|t| t.state == TaskState::Running)).await; let (id, w1) = (m.id.clone(), thread_of(&m, "w1"));
    // a report says what was done, and a task that may change files has checked something; a refused report records nothing
    let check = json!({"name":"outline","how":"kicad_edit measure","result":"pass","evidence":"40.00 x 30.00 mm"});
    let (ok, r) = call(&ag, &w1, "mission_report", json!({"checks":[check.clone()]})).await; assert!(!ok && err(&r).contains("a report needs `summary`"), "{r}");
    let (ok, r) = call(&ag, &w1, "mission_report", json!({"summary":"Measured the outline."})).await; assert!(!ok && err(&r).contains("a report needs at least one check you ran"), "{r}");
    let (ok, r) = call(&ag, &w1, "mission_report", json!({"summary":"Measured the outline.","checks":[{"name":"outline","result":"fine"}]})).await; assert!(!ok && err(&r) == "check outline: result must be pass, fail or not_run", "{r}");
    let ev = log_from(&hub, 0).await; assert!(setting(&ev, &mission::report_key(&id, "w1")).is_empty() && !mission_in(&ev).unwrap().task("w1").unwrap().reported, "nothing is recorded yet");
    // taken: it is kept beside the mission and the task is marked; a second report while the task is at work replaces the first
    let (ok, r) = call(&ag, &w1, "mission_report", json!({"summary":"Measured the outline: 39 x 30.","checks":[check.clone()],"issues":["The corners are not rounded.", "The mounting holes are not placed."]})).await;
    assert!(ok && r["task"] == "w1" && r["issues"] == json!(["w1#1", "w1#2"]), "{r}");
    let (ok, r) = call(&ag, &w1, "mission_report", json!({"summary":"Measured the outline.","checks":[check.clone()],"values":{"outline_w_mm":40,"outline_h_mm":"30.0"},"issues":["The mounting holes are not placed."],"files":["board.kicad_pcb"]})).await;
    assert!(ok && r["ok"] == true && r["task"] == "w1" && r["issues"] == json!(["w1#1"]) && r["note"].as_str().unwrap_or("").starts_with("Reported."), "{r}");
    let ev = log_from(&hub, 0).await; let m = mission_in(&ev).unwrap(); let t = m.task("w1").unwrap();
    assert!(t.reported && t.issues == ["The mounting holes are not placed."] && t.state == TaskState::Running && m.next() == crate::missions::Next::Wait, "a report marks the task and moves nothing: {m:?}");
    let kept: Value = serde_json::from_str(&setting(&ev, &mission::report_key(&id, "w1"))).expect("the report is kept as JSON");
    assert_eq!(kept, json!({"summary":"Measured the outline.","checks":[check.clone()],"values":{"outline_h_mm":"30.0","outline_w_mm":"40"},"issues":["The mounting holes are not placed."],"files":["board.kicad_pcb"]}), "the second report, a number kept as its text");
    // the task ends: the next one is handed the report under the task's heading, and still told to end with its own
    std::fs::write(sd.join("go"), "").unwrap();
    let m = mission_when(&hub, "the next task starts", |m| done(m, "w1") && !thread_of(m, "w2").is_empty()).await;
    let b2 = brief_of(&log_from(&hub, 0).await, &thread_of(&m, "w2"));
    assert!(b2.contains("Handoffs from the tasks this one builds on:\n\n--- w1 ---\nMeasured the outline.\n\nChecks the worker ran (its own word, not verified by Backplane):\n- outline: pass. kicad_edit measure. 40.00 x 30.00 mm\n\nValues: outline_h_mm = 30.0; outline_w_mm = 40\n\nFiles it changed: board.kicad_pcb\n\nStill open:\n- w1#1: The mounting holes are not placed.\n\nBefore you end, call mission_report"), "{b2}");
    assert!(!b2.contains("--- w1 ---\nre: ") && b2.ends_with("the next task sees of this one."), "the report, not the thread's last words: {b2}");
    // ended, its result stands; the validator is handed the report too, told whose word it is, and the last words of the task that sent none
    let (ok, r) = call(&ag, &w1, "mission_report", json!({"summary":"One more thing.","checks":[check]})).await; assert!(!ok && err(&r) == "task w1 has already ended", "{r}");
    let m = mission_when(&hub, "the validator", |m| !m.milestones[0].validator.is_empty()).await; let bv = brief_of(&log_from(&hub, 0).await, &m.milestones[0].validator);
    assert!(bv.contains("Reports are the workers' own words. Verify, do not trust them.\n\n--- w1 ---\nMeasured the outline.\n\nChecks the worker ran (its own word, not verified by Backplane):") && bv.contains("- w1#1: The mounting holes are not placed.\n\n--- w2 ---\nre: "), "{bv}");
    assert!(m.task("w1").unwrap().reported && !m.task("w2").unwrap().reported && m.task("w1").unwrap().issues.len() == 1, "{m:?}");
    ag.shutdown();
}

/// Only a task's thread reports, and only while its task is at work: not a thread of no mission, not the orchestrator, not a validator (it
/// gives a verdict), not a task that has ended. A read-only task's thread is offered the tool like any other and may report having run no
/// check: its role changes no file.
#[tokio::test(flavor = "multi_thread")] async fn mission_report_is_refused_outside_a_task() {
    let (hub, ag, sd) = mission_up("mi14", |w| codex_log(w)).await;
    const NOT_ONE: &str = "mission_report is for a mission's task thread: this thread is not one";
    let report = json!({"summary":"Read the board: the outline is closed."});
    let (ok, r) = call(&ag, T1, "mission_report", report.clone()).await; assert!(!ok && err(&r) == NOT_ONE, "a thread of no mission: {r}");
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"A small board.","roles":{"analyst":{"provider":"codex","read_only":true},"validator":{"provider":"codex","read_only":true}}})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":"- VAL-A-001: the outline is closed (read the board)."})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":[{"id":"M1","gates":["validator"],"tasks":[{"id":"a1","role":"analyst","prompt":"ZQWAIT read the board.","asserts":["VAL-A-001"]}]}]})).await; assert!(ok, "{r}");
    let open = open_approval(&hub).await; assert_eq!(open.len(), 1, "one approval is open"); ag.answer(&open[0], APPROVE_YES).await.unwrap();
    let m = mission_when(&hub, "the task is at work", |m| m.task("a1").is_some_and(|t| t.state == TaskState::Running)).await; let a1 = thread_of(&m, "a1");
    assert_eq!(setting(&log_from(&hub, 0).await, &format!("review.ro.{a1}")), "pin", "the analyst's thread is read-only");
    let (_, l) = rpc_mcp(&ag, &a1, "", "tools/list", json!({})).await;
    assert!(l["result"]["tools"].as_array().is_some_and(|v| v.iter().any(|t| t["name"] == "mission_report")), "a read-only task's thread is offered the tool");
    let (ok, r) = call(&ag, T1, "mission_report", report.clone()).await; assert!(!ok && err(&r) == NOT_ONE, "the orchestrator: {r}");
    let (ok, r) = call(&ag, &a1, "mission_report", json!({"checks":[{"name":"outline","result":"pass"}]})).await; assert!(!ok && err(&r).contains("a report needs `summary`"), "{r}");
    let (ok, r) = call(&ag, &a1, "mission_report", report.clone()).await; assert!(ok && r["task"] == "a1" && r["issues"] == json!([]), "a read-only task may have run no check: {r}");
    std::fs::write(sd.join("go"), "").unwrap();
    let m = mission_when(&hub, "the validator", |m| !m.milestones[0].validator.is_empty()).await; let val = m.milestones[0].validator.clone();
    let (ok, r) = call(&ag, &val, "mission_report", report.clone()).await; assert!(!ok && err(&r) == "a validator answers with mission_verdict, not mission_report", "{r}");
    let (ok, r) = call(&ag, &a1, "mission_report", report.clone()).await; assert!(!ok && err(&r) == "task a1 has already ended", "{r}");
    let ev = log_from(&hub, 0).await; let bv = brief_of(&ev, &val);
    assert!(bv.contains("Reports are the workers' own words. Verify, do not trust them.\n\n--- a1 ---\nRead the board: the outline is closed.\n\nFinish by calling `mission_verdict` once"), "{bv}");
    assert_eq!(ev.iter().filter(|e| is(e, "SettingSet") && e["key"] == mission::report_key(&m.id, "a1").as_str()).count(), 1, "one report was taken");
    assert!(told(&ev).is_empty(), "a report is not a message to the orchestrator: {:?}", told(&ev)); ag.shutdown();
}

/// The owner's loop, round by round, on one hub. The first milestone is planned in rounds and starts with a round of two tasks; one sends
/// its report up with an issue left open. When the round has ended nothing is validated: the orchestrator is sent one note with what
/// each task said. It cannot close the milestone over the open issue, so it plans a second round with a task that answers it, is sent
/// that round's note, and closes: only then does the validator run, as for every milestone. The second milestone begins with nothing
/// planned: the orchestrator is told what the first delivered, plans its first round, closes it, and its verdict ends the mission. The
/// orchestrator's thread is sent exactly four notes, each once.
#[tokio::test(flavor = "multi_thread")] async fn a_milestone_runs_in_rounds() {
    let (hub, ag, sd) = mission_up("mi15", |w| codex_log(w)).await;
    let (ok, c) = call(&ag, T1, "mission_create", json!({"brief":"A small board.","roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}},"rounds_per_milestone":2})).await; assert!(ok, "{c}");
    let id = c["missionId"].as_str().unwrap().to_string();
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":"- VAL-A-001: the holes are placed (read the board).\n- VAL-B-001: the outline is closed (measure it)."})).await; assert!(ok, "{r}");
    // what a plan in rounds must have: the first milestone its first round, and one that begins empty what it answers for, with the validator
    let first = json!({"id":"M1","rounds":true,"gates":["validator"],"tasks":[
        {"id":"a1","role":"worker","title":"Outline","prompt":"ZQWAIT measure the outline.","asserts":["VAL-A-001"]}, {"id":"a2","role":"worker","prompt":"Check the stackup."}]});
    for (ms, why) in [(json!([{"id":"M1","rounds":true,"gates":["validator"],"covers":["VAL-A-001","VAL-B-001"],"tasks":[]}]), "the first milestone needs its first round of tasks"),
        (json!([first.clone(), {"id":"M2","rounds":true,"gates":["validator"]}]), "milestone M2 begins with no task: name the assertions it answers for (covers)"),
        (json!([first.clone(), {"id":"M2","gates":["validator"],"covers":["VAL-B-001"]}]), "milestone M2 has no task"),
        (json!([first.clone(), {"id":"M2","rounds":true,"gates":["validator"],"covers":["VAL-C-009"]}]), "milestone M2 covers VAL-C-009, which is not in the contract")] {
        let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":ms})).await; assert!(!ok && err(&r).contains(why), "{why}: {r}");
    }
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":[first, {"id":"M2","title":"Layout","rounds":true,"gates":["validator"],"covers":["VAL-B-001"]}]})).await; assert!(ok, "{r}");
    let ev = log_from(&hub, 0).await; let ask = ev.iter().find(|e| is(e, "AskOpened") && e["tool"] == APPROVE_TOOL).expect("the person is asked").clone();
    let detail = ask["detail"].as_str().unwrap();
    assert!(detail.contains("\n\nM1: planned in rounds (at most 2); first round: Outline (worker), a2 (worker)\nGates: validator") && detail.contains("\n\nM2 Layout: planned in rounds when it is reached (at most 2); answers for VAL-B-001\nGates: validator"), "the person approves the bound, not tasks nobody has planned: {detail}");
    ag.answer(ask["id"].as_str().unwrap(), APPROVE_YES).await.unwrap();

    // round 1: the first task sends its report up with an issue left open; no round is planned and nothing is closed while it is at work
    let m = mission_when(&hub, "the first task is at work", |m| m.task("a1").is_some_and(|t| t.state == TaskState::Running)).await; let a1 = thread_of(&m, "a1");
    let more = |tid: &str, answers: &[&str]| json!({"milestone":"M1","tasks":[{"id":tid,"role":"worker","prompt":"Place the mounting holes.","needs":["a1"],"answers":answers}]});
    let (ok, r) = call(&ag, T1, "mission_round", more("b1", &[])).await; assert!(!ok && err(&r) == "round 1 of M1 is still at work: wait for Backplane's note", "{r}");
    let (ok, r) = call(&ag, T1, "mission_close", json!({"milestone":"M1"})).await; assert!(!ok && err(&r) == "round 1 of M1 is still at work: wait for Backplane's note", "{r}");
    let check = json!({"name":"outline","how":"kicad_edit measure","result":"pass","evidence":"40.00 x 30.00 mm"});
    let (ok, r) = call(&ag, &a1, "mission_report", json!({"summary":"Measured the outline.","checks":[check],"issues":["The mounting holes are not placed."]})).await; assert!(ok && r["issues"] == json!(["a1#1"]), "{r}");
    std::fs::write(sd.join("go"), "").unwrap();
    // the round has ended: one note to the orchestrator, from the round's last task, with the report and the last words of the task that sent none
    let turns = |ev: &[Value]| ev.iter().filter(|e| turn_is(e, "completed") && e["thread"] == T1).count();
    let ev = until(&hub, 0, 90, |ev| told(ev).len() == 1 && turns(ev) >= 1).await; let m = mission_in(&ev).unwrap();
    let note = told(&ev).first().cloned().cloned().unwrap_or_else(|| panic!("no round note: {:?} {m:?}", said(&ev))); let a2 = thread_of(&m, "a2");
    assert_eq!(note["msg"], format!("t:{a2}:mi-plan-M1-w0")); let text = note["text"].as_str().unwrap();
    assert!(text.starts_with(&format!("[Backplane mission {id}] Round 1 of milestone M1 has ended: 2 tasks done.\n\n--- a1 ---\nMeasured the outline.\n\nChecks the worker ran (its own word, not verified by Backplane):\n- outline: pass. kicad_edit measure. 40.00 x 30.00 mm\n\nStill open:\n- a1#1: The mounting holes are not placed.\n\n--- a2 ---\nNo report. Its last message: re: [Backplane mission {id}] You are doing one task")), "{text}");
    assert!(text.ends_with("\n\nOpen issues not yet answered:\n- a1#1: The mounting holes are not placed.\nNow either plan the next round (mission_round: small tasks, each naming its files, what it needs and the issue it answers) or close the milestone (mission_close) so it is checked and validated. Do not do the work yourself. The next round would be round 2 of at most 2."), "{text}");
    assert!(done(&m, "a1") && done(&m, "a2") && m.milestones[0].validator.is_empty() && !m.milestones[0].closing && m.next() == crate::missions::Next::Plan("M1".into()), "the round is done and nothing is validated: {m:?}");
    assert_eq!((count(&ev, "TaskDelegated"), count(&ev, "TaskDelivered")), (2, 2), "two tasks, no validator");
    // the note was put in the mission's outbox by the commit that recorded the end of the round's last task
    let end = pos(&ev, "a2 done", |e| is(e, "TaskStateSet") && e["task"] == task_id_of(&ev, &a2).as_str() && e["state"] == "done");
    let owed: Mission = serde_json::from_str(ev[end..].iter().find(|e| is(e, "SettingSet") && e["key"] == mission::key(&id).as_str()).expect("the mission is saved with the end")["value"].as_str().unwrap()).unwrap();
    assert!(owed.outbox.len() == 1 && owed.outbox[0].key == "plan-M1-w0" && owed.outbox[0].tries == 0 && done(&owed, "a2"), "{owed:?}");
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await; assert!(ok && st["next"] == "plan the next round of milestone M1 (mission_round) or close it (mission_close)", "{st}");

    // the orchestrator cannot close over the open issue, cannot dismiss it without a reason, and nobody can validate what is not closed
    let (ok, r) = call(&ag, T1, "mission_close", json!({"milestone":"M1"})).await;
    assert!(!ok && err(&r) == "milestone M1 cannot close: unanswered issues a1#1. Plan a task that answers them (mission_round, answers) or dismiss each with a reason (mission_close, dismiss)", "{r}");
    let (ok, r) = call(&ag, T1, "mission_close", json!({"milestone":"M1","dismiss":[{"issue":"a1#1","why":" "}]})).await; assert!(!ok && err(&r).contains("dismissing a1#1 needs a reason"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_close", json!({"milestone":"M2"})).await; assert!(!ok && err(&r) == "milestone M2 is not the one at work (M1)", "{r}");
    let (ok, r) = call(&ag, &a1, "mission_close", json!({"milestone":"M1","dismiss":[{"issue":"a1#1","why":"It is fine."}]})).await; assert!(!ok && err(&r).contains("only the thread that created the mission"), "a task does not close its milestone: {r}");
    let (ok, r) = call(&ag, &a1, "mission_verdict", json!({"failed":[]})).await; assert!(!ok && err(&r).contains("only the validator"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_fix", more("f1", &[])).await; assert!(!ok && err(&r).contains("is not waiting for fix tasks"), "{r}");
    // round 2 is planned from the report: its task answers the issue by name
    let (ok, r) = call(&ag, &a1, "mission_round", more("b1", &["a1#1"])).await; assert!(!ok && err(&r).contains("only the thread that created the mission"), "only the orchestrator plans a round: {r}");
    let (ok, r) = call(&ag, T1, "mission_round", more("b1", &["a1#2"])).await; assert!(!ok && err(&r).starts_with("task b1 answers a1#2, which no report raised"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_round", json!({"milestone":"M1","tasks":[]})).await; assert!(!ok && err(&r) == "a round needs at least one task", "{r}");
    let ev = log_from(&hub, 0).await; assert!(mission_in(&ev).unwrap().milestones[0].tasks.len() == 2 && count(&ev, "TaskDelegated") == 2 && told(&ev).len() == 1, "a refused round and a refused close change nothing");
    let (ok, r) = call(&ag, T1, "mission_round", more("b1", &["a1#1"])).await; assert!(ok && r["ok"] == true && r["milestone"] == "M1" && r["round"] == 2 && r["tasks"] == json!(["b1"]), "{r}");
    let ev = until(&hub, 0, 90, |ev| told(ev).len() == 2 && turns(ev) >= 2).await; let m = mission_in(&ev).unwrap();
    assert_eq!(told(&ev).len(), 2, "the second round's note: {:?} {m:?}", said(&ev)); let (note, b1) = (told(&ev)[1].clone(), thread_of(&m, "b1"));
    assert_eq!(note["msg"], format!("t:{b1}:mi-plan-M1-w1")); let text = note["text"].as_str().unwrap();
    assert!(text.starts_with(&format!("[Backplane mission {id}] Round 2 of milestone M1 has ended: 1 task done.\n\n--- b1 ---\nNo report. Its last message: re: ")) && !text.contains("\n--- a1 ---\n") && text.contains("\n\nOpen issues not yet answered: none.\nNow either plan the next round"), "{text}");
    assert!(text.ends_with("This was round 2 of at most 2, the last this mission allows the milestone: close it (every open issue dismissed with a reason), or pause the mission for the person (mission_control)."), "{text}");
    let t = m.task("b1").unwrap(); assert!(t.wave == 1 && t.round == 0 && t.answers == ["a1#1"] && m.milestones[0].wave == 1 && m.unanswered("M1").is_empty(), "{m:?}");
    assert!(brief_of(&ev, &b1).contains("--- a1 ---\nMeasured the outline."), "a round's task is handed the report of the task it needs: {}", brief_of(&ev, &b1));
    let (ok, r) = call(&ag, T1, "mission_round", json!({"milestone":"M1","tasks":[{"id":"c9","role":"worker","prompt":"One more."}]})).await;
    assert!(!ok && err(&r) == "milestone M1 has had 2 rounds, the most this mission allows: close it (mission_close) or pause for the person", "{r}");
    assert_eq!(count(&ev, "TaskDelegated"), 3, "three tasks so far, and still no validator");

    // closed, the milestone is judged as every milestone is: its validator is handed the last round and told of the rounds before it
    let (ok, r) = call(&ag, T1, "mission_close", json!({"milestone":"M1"})).await; assert!(ok && r["ok"] == true && r["milestone"] == "M1" && r["next"] == "validation", "{r}");
    let m = mission_when(&hub, "M1 reaches its validator", |m| !m.milestones[0].validator.is_empty()).await; let val = m.milestones[0].validator.clone();
    assert!(m.milestones[0].closing && !m.milestones[0].passed && m.at == 0, "closing passes nothing: {m:?}");
    let ev = log_from(&hub, 0).await; let bv = brief_of(&ev, &val);
    assert!(title_of(&ev, &val) == "Validate M1" && setting(&ev, &format!("review.ro.{val}")) == "pin" && bv.contains("- VAL-A-001: the holes are placed") && !bv.contains("VAL-B-001"), "{bv}");
    assert!(bv.contains("\n\n--- b1 ---\nre: ") && !bv.contains("\n--- a1 ---\n") && bv.contains("\n\nThis milestone was planned in rounds. The tasks before those above, whose work is part of what you judge:\n- a1: Outline (round 1): done\n- a2 (round 1): done\n\nFinish by calling `mission_verdict` once"), "{bv}");
    let (ok, r) = call(&ag, T1, "mission_round", more("c1", &[])).await; assert!(!ok && err(&r).starts_with("milestone M1 is closing: it is being validated"), "{r}");
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":[],"notes":"All hold."})).await; assert!(ok, "{r}");

    // the second milestone begins with nothing planned: the orchestrator is told what the first delivered, and plans its first round
    let ev = until(&hub, 0, 90, |ev| told(ev).len() == 3 && turns(ev) >= 3).await; let m = mission_in(&ev).unwrap();
    assert_eq!(told(&ev).len(), 3, "the note that begins M2: {:?} {m:?}", said(&ev)); let note = told(&ev)[2].clone();
    assert_eq!(note["msg"], format!("t:{b1}:mi-plan-M2-start")); let text = note["text"].as_str().unwrap();
    assert!(text.starts_with(&format!("[Backplane mission {id}] Milestone M2 (Layout) begins: nothing is planned for it yet. It answers for VAL-B-001.\n\nWhat milestone M1 delivered:\n- a1: Outline (done): Measured the outline.\n- a2 (done): no report; its last message: re: ")) && text.contains("\n- b1 (done): no report; its last message: re: "), "{text}");
    assert!(text.ends_with("\n\nNow plan its first round (mission_round: small tasks, each naming its files and what it needs), from the design as it is now. Do not do the work yourself. The milestone may have at most 2 rounds; when its work is done, close it (mission_close) so it is checked and validated."), "{text}");
    assert!(says(&ev, "Milestone M1 passed its validation.") && m.milestones[0].passed && m.at == 1 && m.milestones[1].tasks.is_empty() && m.state == State::Running, "{m:?}");
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await; assert!(ok && st["next"] == "plan the first round of milestone M2 (mission_round)" && st["milestone"] == "M2", "{st}");
    let (ok, r) = call(&ag, T1, "mission_close", json!({"milestone":"M2"})).await; assert!(!ok && err(&r) == "milestone M2 has no task yet: plan its first round (mission_round)", "{r}");
    let (ok, r) = call(&ag, T1, "mission_round", json!({"milestone":"M2","tasks":[{"id":"c1","role":"worker","title":"Close the outline","prompt":"Close the outline.","needs":["b1"]}]})).await;
    assert!(ok && r["round"] == 1 && r["tasks"] == json!(["c1"]), "its first round is round 1: {r}");
    let ev = until(&hub, 0, 90, |ev| told(ev).len() == 4 && turns(ev) >= 4).await; let m = mission_in(&ev).unwrap();
    assert_eq!(told(&ev).len(), 4, "the note of M2's first round: {:?} {m:?}", said(&ev)); let (note, c1) = (told(&ev)[3].clone(), thread_of(&m, "c1"));
    assert_eq!(note["msg"], format!("t:{c1}:mi-plan-M2-w0"));
    assert!(note["text"].as_str().unwrap().starts_with(&format!("[Backplane mission {id}] Round 1 of milestone M2 (Layout) has ended: 1 task done.\n\n--- c1 ---\nNo report. Its last message: re: ")), "{note}");
    assert!(m.task("c1").is_some_and(|t| t.wave == 0) && m.milestones[1].wave == 0 && title_of(&ev, &c1) == "c1: Close the outline" && brief_of(&ev, &c1).contains("--- b1 ---\nre: "), "{m:?}");
    let (ok, r) = call(&ag, T1, "mission_close", json!({"milestone":"M2"})).await; assert!(ok, "{r}");
    let m = mission_when(&hub, "M2 reaches its validator", |m| m.at == 1 && !m.milestones[1].validator.is_empty()).await; let val2 = m.milestones[1].validator.clone();
    let bv = brief_of(&log_from(&hub, 0).await, &val2);
    assert!(bv.contains("against the design as it is now:\n- VAL-B-001: the outline is closed") && bv.contains("\n\n--- c1 ---\nre: ") && !bv.contains("planned in rounds"), "what the milestone covers is the validator's to check: {bv}");
    let (ok, r) = call(&ag, &val2, "mission_verdict", json!({"failed":[]})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| says(ev, "Mission complete")).await; assert!(says(&ev, "Mission complete: every milestone passed its validation."), "{:?}", said(&ev));
    tokio::time::sleep(Duration::from_millis(500)).await; ag.mission_pump(&id).await;
    // done: four tasks and two validators; the orchestrator was sent the four notes, each once, each marked as told, and nothing else
    let ev = log_from(&hub, 0).await; let m = mission_in(&ev).unwrap();
    assert!(m.state == State::Done && m.milestones.iter().all(|x| x.passed && x.closing) && m.outbox.is_empty(), "{m:?}");
    assert_eq!(m.told, ["plan-M1-w0", "plan-M1-w1", "plan-M2-start", "plan-M2-w0"]);
    assert_eq!(told(&ev).iter().map(|e| e["msg"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>(), [format!("t:{a2}:mi-plan-M1-w0"), format!("t:{b1}:mi-plan-M1-w1"), format!("t:{b1}:mi-plan-M2-start"), format!("t:{c1}:mi-plan-M2-w0")], "exactly these, each once");
    for k in ["plan-M1-w0", "plan-M1-w1", "plan-M2-start", "plan-M2-w0"] { assert_eq!(ev.iter().filter(|e| is(e, "SettingSet") && e["key"] == mission::told_key(&id, k).as_str()).count(), 1, "{k} is marked once") }
    assert_eq!((count(&ev, "TaskDelegated"), count(&ev, "AskOpened")), (6, 1)); assert_eq!(setting(&ev, &format!("mission.done.{id}")), "1");
    ag.shutdown();
}

/// The hub stays up, no task ends and no tool is called: only the tick pumps a mission then. A note whose first try was counted and whose
/// message never reached its thread is sent again by the tick once its gap has passed, as a message of its own, and not before.
#[tokio::test(flavor = "multi_thread")] async fn a_lost_note_is_sent_again_by_the_tick() {
    let child = tid(1);
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Done, thread: child.clone(), ..Default::default() };
    // at the start the mission is paused and owes nothing: the start's own pump (mission_repair) leaves it alone, and has passed it by now
    let mut m = kept(State::Paused, vec![w1]); m.why = "paused by its orchestrator".into();
    m.milestones[0].round = 1; m.milestones[0].failed = vec!["VAL-A-001".into()]; m.milestones[0].fixing = true;
    let (hub, ag, _sd) = mission_up("mi16", |w| kept_log(w, 2, &m, "")).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    // the hub is up: the mission goes on and owes its orchestrator the fix note, whose first try was made a moment ago and reached nobody
    let keep = |m: &Mission| json!({"$":"SettingSet","key":mission::key("miA"),"value":serde_json::to_string(m).unwrap(),"at":now_s()});
    m.resume().unwrap(); assert!(m.note("M1-r1", "", &child, "Milestone M1 failed its validation: it does not work. Plan the fixes.")); m.tried("M1-r1", now_s());
    ag.commit_events(vec![keep(&m)]).await;
    ag.mission_tick().await; tokio::time::sleep(Duration::from_millis(300)).await;
    let ev = log_from(&hub, 0).await; let now = mission_in(&ev).unwrap();
    assert!(told(&ev).is_empty() && now.state == State::Running && now.outbox.len() == 1 && now.outbox[0].tries == 1, "its gap has not passed: the tick sends nothing: {now:?}");
    // the gap has passed: the next tick sends the second try
    m.outbox[0].at = now_s() - crate::missions::NOTE_GAP_S - 1; ag.commit_events(vec![keep(&m)]).await;
    ag.mission_tick().await;
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty() && ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1)).await;
    let note = told(&ev).first().cloned().cloned().unwrap_or_else(|| panic!("the tick did not send the owed note: {:?}", said(&ev)));
    assert_eq!(note["msg"], format!("t:{child}:mi-M1-r1-2"), "the second try is a message of its own");
    assert_eq!(note["text"], "Milestone M1 failed its validation: it does not work. Plan the fixes.");
    assert!(ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1), "the orchestrator's turn ran");
    assert_eq!(setting(&ev, &mission::told_key("miA", "M1-r1")), "1");
    let m = mission_when(&hub, "the note left the outbox", |m| m.outbox.is_empty() && m.told == ["M1-r1"]).await; assert_eq!(m.state, State::Running, "{m:?}");
    // delivered, a tick sends nothing more
    ag.mission_tick().await; tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(told(&log_from(&hub, 0).await).len(), 1, "one note"); ag.shutdown();
}

/// A task that is at work by the mission's record while its thread has no turn and nothing left to do: its end was lost, and nothing
/// would ever end it. The tick surfaces it. Found so three ticks in a row, the mission pauses and names the task; two ticks pause
/// nothing (the end of a task may still be on its way), and the task is not failed.
#[tokio::test(flavor = "multi_thread")] async fn a_task_that_stopped_without_ending_pauses_the_mission_on_the_third_tick() {
    let child = tid(1);
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Running, thread: child.clone(), ..Default::default() };
    let m = kept(State::Running, vec![w1]);
    // the task's thread exists and was never given a turn
    let extra = ev_line(json!({"$":"SettingSet","key":format!("mission.of.{child}"),"value":"miA","at":1700000051}))
        + &ev_line(json!({"$":"TaskDelegated","task":"k1","parent":T1,"child":child,"depth":1,"provider":"codex","model":"","at":1700000052}))
        + &ev_line(json!({"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":1700000052}));
    let (hub, ag, _sd) = mission_up("mi17", |w| kept_log(w, 2, &m, &extra)).await;
    let paused = |ev: &[Value]| said(ev).iter().filter(|t| t.starts_with("Mission paused")).count();
    ag.mission_tick().await; ag.mission_tick().await;
    let ev = log_from(&hub, 0).await; let now = mission_in(&ev).unwrap();
    assert!(now.state == State::Running && paused(&ev) == 0, "two ticks pause nothing: {:?}", said(&ev));
    ag.mission_tick().await;
    let ev = log_from(&hub, 0).await; let now = mission_in(&ev).unwrap();
    assert_eq!((now.state, now.why.as_str()), (State::Paused, "task w1 stopped without ending"), "{:?}", said(&ev));
    assert!(says(&ev, "Mission paused: task w1 stopped without ending (its thread is idle). Open its thread to see why. The mission goes on when that thread has ended a turn (send it a message)"), "{:?}", said(&ev));
    assert!(now.task("w1").is_some_and(|t| t.state == TaskState::Running && t.thread == child) && told(&ev).is_empty() && count(&ev, "TaskDelegated") == 1, "a pause, not a failure: {now:?}");
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await; assert!(ok && st["next"] == "paused: task w1 stopped without ending", "{st}");
    // paused, the tick has nothing more to say
    for _ in 0..3 { ag.mission_tick().await }
    let ev = log_from(&hub, 0).await; assert_eq!((paused(&ev), mission_in(&ev).unwrap().state), (1, State::Paused), "{:?}", said(&ev)); ag.shutdown();
}

/// A task whose thread stopped at its provider's limit has not stopped without ending: the thread has its resume record and goes on by
/// itself when the limit resets. The tick says so once and pauses nothing, however many ticks the wait lasts.
#[tokio::test(flavor = "multi_thread")] async fn a_task_that_waits_for_its_provider_is_said_once_and_pauses_nothing() {
    let child = tid(1);
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Running, thread: child.clone(), ..Default::default() };
    let m = kept(State::Running, vec![w1]);
    // the task's thread has no turn at work and a resume record whose reset is an hour away
    let extra = ev_line(json!({"$":"SettingSet","key":format!("mission.of.{child}"),"value":"miA","at":1700000051}))
        + &ev_line(json!({"$":"TaskDelegated","task":"k1","parent":T1,"child":child,"depth":1,"provider":"codex","model":"","at":1700000052}))
        + &ev_line(json!({"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":1700000052}))
        + &ev_line(json!({"$":"SettingSet","key":format!("provider.resume.{child}"),"value":json!({"target":"codex/","reset":now_s() + 3600,"reason":"limit"}).to_string(),"at":1700000053}));
    let (hub, ag, _sd) = mission_up("mi19", |w| kept_log(w, 2, &m, &extra)).await;
    for _ in 0..4 { ag.mission_tick().await }
    let ev = log_from(&hub, 0).await; let now = mission_in(&ev).unwrap();
    assert!(now.state == State::Running && now.task("w1").is_some_and(|t| t.state == TaskState::Running), "it waits, it is not stuck: {now:?} {:?}", said(&ev));
    assert_eq!(said(&ev).iter().filter(|t| t.starts_with("Mission paused")).count(), 0, "{:?}", said(&ev));
    assert_eq!(said(&ev).iter().filter(|t| t.as_str() == "Mission task w1 waits for its provider: limit.").count(), 1, "said once: {:?}", said(&ev));
    assert!(told(&ev).is_empty() && count(&ev, "TaskDelegated") == 1, "nothing is sent and nothing starts: {:?}", said(&ev)); ag.shutdown();
}

/// A model sometimes ends its turn after the note that asks it to plan and calls no tool: the mission would sit for ever. The tick sees
/// the orchestrator's thread idle under a delivered note: on the third tick in a row it sends one reminder, which says which tool is owed;
/// idle for three more, the mission pauses for the person and says what was not planned. Resumed by its orchestrator, the round is
/// planned and the mission goes on; a later note that is not answered is reminded by a note of its own.
#[tokio::test(flavor = "multi_thread")] async fn an_orchestrator_that_does_not_plan_is_reminded_once_and_then_the_mission_pauses() {
    let (hub, ag, _sd) = mission_up("mi18", |w| codex_log(w)).await;
    let ask = planned(&hub, &ag, json!([{"id":"M1","rounds":true,"gates":["validator"],"tasks":[{"id":"a1","role":"worker","prompt":"Measure the outline.","asserts":["VAL-A-001"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let turns = |ev: &[Value]| ev.iter().filter(|e| turn_is(e, "completed") && e["thread"] == T1).count();
    let msgs = |ev: &[Value]| told(ev).iter().map(|e| e["msg"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
    let paused = |ev: &[Value]| said(ev).iter().filter(|t| t.starts_with("Mission paused")).count();
    // the first round ends: its note reaches the orchestrator, whose turn ends without a plan (the stand-in only answers)
    let ev = until(&hub, 0, 90, |ev| told(ev).len() == 1 && turns(ev) >= 1).await; assert_eq!((told(&ev).len(), turns(&ev)), (1, 1), "the round's note and the turn it started: {:?}", said(&ev));
    let m = mission_when(&hub, "the round's note left the outbox", |m| m.outbox.is_empty() && m.told == ["plan-M1-w0"]).await; let (id, a1) = (m.id.clone(), thread_of(&m, "a1"));
    assert!(m.state == State::Running && m.next() == crate::missions::Next::Plan("M1".into()), "{m:?}");
    let (first, again) = (format!("t:{a1}:mi-plan-M1-w0"), format!("t:{a1}:mi-again-plan-M1-w0"));
    // two ticks remind nobody; the third sends exactly one reminder, from the thread the round's note came from, and its turn runs
    ag.mission_tick().await; ag.mission_tick().await;
    let ev = log_from(&hub, 0).await; assert_eq!(msgs(&ev), [first.clone()], "two ticks remind nobody");
    ag.mission_tick().await;
    let ev = until(&hub, 0, 60, |ev| told(ev).len() == 2 && turns(ev) >= 2).await; assert_eq!(msgs(&ev), [first.clone(), again.clone()], "one reminder: {:?}", said(&ev));
    let note = told(&ev)[1].clone(); let text = note["text"].as_str().unwrap();
    assert!(text.starts_with(&format!("[Backplane mission {id}] Reminder: round 1 of milestone M1 has ended and nothing was planned after it. Call mission_round now to plan the next round, or mission_close when the milestone's work is done")), "{text}");
    assert!(text.ends_with("Backplane's earlier note in this thread has the round's reports. If you cannot go on, say why in your reply and the mission will pause for the person."), "{text}");
    assert_eq!(setting(&ev, &mission::told_key(&id, "again-plan-M1-w0")), "1", "a reminder is a note like any other, with its marker");
    let m = mission_when(&hub, "the reminder left the outbox", |m| m.outbox.is_empty() && m.told == ["plan-M1-w0", "again-plan-M1-w0"]).await; assert_eq!(m.state, State::Running, "reminded, it still runs: {m:?}");
    // idle for three more ticks: no second reminder; the mission pauses and says what was not planned
    ag.mission_tick().await; ag.mission_tick().await;
    let ev = log_from(&hub, 0).await; assert!(mission_in(&ev).unwrap().state == State::Running && told(&ev).len() == 2 && paused(&ev) == 0, "two more ticks change nothing: {:?}", said(&ev));
    ag.mission_tick().await;
    let ev = log_from(&hub, 0).await; let m = mission_in(&ev).unwrap();
    assert_eq!((m.state, m.why.as_str()), (State::Paused, "the orchestrator did not answer: round 2 of milestone M1 is not planned"), "{:?}", said(&ev));
    assert!(says(&ev, "Mission paused: its orchestrator has not planned the next round of milestone M1. Tell it to in this thread; the mission goes on when it has resumed it (mission_control) and done so."), "{:?}", said(&ev));
    assert_eq!((msgs(&ev), paused(&ev)), (vec![first.clone(), again.clone()], 1), "exactly one reminder, then one pause");
    // paused, the tick does nothing more and no round is taken; resumed by its orchestrator, the round is planned and starts
    for _ in 0..3 { ag.mission_tick().await }
    let round = json!({"milestone":"M1","tasks":[{"id":"b1","role":"worker","prompt":"Place the mounting holes.","needs":["a1"]}]});
    let (ok, r) = call(&ag, T1, "mission_round", round.clone()).await; assert!(!ok && err(&r) == "the mission is not running (paused)", "{r}");
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"resume"})).await; assert!(ok && r["state"] == "running", "{r}");
    let (ok, r) = call(&ag, T1, "mission_round", round).await; assert!(ok && r["round"] == 2 && r["tasks"] == json!(["b1"]), "{r}");
    let ev = until(&hub, 0, 90, |ev| told(ev).len() == 3 && turns(ev) >= 3).await; let m = mission_in(&ev).unwrap(); let b1 = thread_of(&m, "b1");
    let second = format!("t:{b1}:mi-plan-M1-w1");
    assert_eq!((msgs(&ev), paused(&ev)), (vec![first.clone(), again.clone(), second.clone()], 1), "the round ran and its note came: {:?} {m:?}", said(&ev));
    assert!(done(&m, "b1") && m.state == State::Running && count(&ev, "TaskDelegated") == 2, "{m:?}");
    mission_when(&hub, "the second round's note left the outbox", |m| m.outbox.is_empty() && m.told == ["plan-M1-w0", "again-plan-M1-w0", "plan-M1-w1"]).await;
    // that note is not answered either: its reminder is a note of its own, named for the time the mission went on
    for _ in 0..3 { ag.mission_tick().await }
    let ev = until(&hub, 0, 60, |ev| told(ev).len() == 4 && turns(ev) >= 4).await;
    assert_eq!(msgs(&ev), [first, again, second, format!("t:{b1}:mi-again-plan-M1-w1~1")], "exactly these, each once: {:?}", said(&ev));
    let m = mission_when(&hub, "the second reminder left the outbox", |m| m.outbox.is_empty() && m.told.last().is_some_and(|k| k == "again-plan-M1-w1~1")).await;
    assert!(m.state == State::Running && m.resumed == 1 && paused(&log_from(&hub, 0).await) == 1, "{m:?}"); ag.shutdown();
}

/// A turn's usage as a provider reports it with its own dollars, for a thread of a test's mission.
fn usage_ev(thread: &str, key: &str, cost: u64) -> Value { json!({"$":"TurnUsage","thread":thread,"provider":"codex","model":"m","key":key,"input":1000,"cread":0,"cwrite":0,"output":500,"reasoning":0,"cost":cost,"known":"co","basis":"b","at":now_s()}) }

/// What a mission spent is read from its own threads and answered by role and by provider: its task's thread, its validator's, and its
/// orchestrator's since the mission was created (what that thread had used before is not the mission's, nor what it uses once the
/// mission is done). What the accounts its roles run on have left comes with it, and both are kept beside the mission for the panel.
#[tokio::test(flavor = "multi_thread")] async fn status_lists_spend_by_role() {
    let (hub, ag, sd) = mission_up("mi21", |w| codex_log(w)).await;
    hub.commit(&usage_ev(T1, "before", 5_000_000_000)).await.unwrap();
    let (m, val) = at_validator(&hub, &ag).await; let w1 = thread_of(&m, "w1");
    assert!(m.based && m.base_nano >= 5_000_000_000 && m.base_tokens >= 1_500 && m.base_turns >= 1, "where the orchestrator's thread stood when it created the mission: {m:?}");
    assert!(m.milestones[0].validators == [val.clone()] && done(&m, "w1"), "the validator's thread is kept for the count: {m:?}");
    let ev = until(&hub, 0, 60, |ev| ev.iter().any(|e| is(e, "TurnUsage") && e["thread"] == w1.as_str())).await;
    assert!(ev.iter().any(|e| is(e, "TurnUsage") && e["thread"] == w1.as_str()), "the task's turn was counted");
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await; assert!(ok, "{st}");
    let sp = &st["spent"]; let w = &sp["byRole"]["worker"];
    for k in ["totalNano", "byRole", "byProvider", "byHarness", "orchestrator", "validators"] { assert!(!sp[k].is_null(), "{k}: {st}") }
    assert!(w["threads"] == 1 && n(&w["turns"]) >= 1 && n(&w["tokens"]) > 0 && w["nano"].is_u64(), "the task's one thread and what it used: {st}");
    assert_eq!(w["unpriced"].as_bool(), Some(n(&w["nano"]) == 0), "tokens with no dollars for them are marked, never shown as free: {st}");
    assert!(sp["validators"]["threads"] == 1 && sp["byRole"]["validator"] == sp["validators"], "the validator at work is counted: {st}");
    assert!(sp["orchestrator"]["threads"] == 1 && sp["byRole"]["orchestrator"] == sp["orchestrator"], "and the orchestrator's own thread: {st}");
    assert!(sp["byProvider"]["codex"]["threads"] == 3 && sp["byProvider"].as_object().is_some_and(|o| o.len() == 1), "every thread of it runs on codex: {st}");
    assert!(sp["byHarness"]["codex"]["threads"] == 3 && sp["byHarness"].as_object().is_some_and(|o| o.len() == 1), "and its CLI harness is codex: {st}");
    let total: u64 = sp["byRole"].as_object().unwrap().values().map(|r| n(&r["nano"])).sum();
    assert!(n(&sp["totalNano"]) == total && st["spentNano"] == sp["totalNano"] && total < 5_000_000_000, "the total is every role's; what the orchestrator had spent before the mission is not in it: {st}");
    assert!(st["budgetLeftNano"].is_null(), "no budget, so nothing is left of one: {st}");
    // what is left: a list, of the accounts its roles run on only, each with what its provider reports or null
    let left = st["left"].as_array().cloned().unwrap_or_else(|| panic!("left is a list: {st}"));
    let cx = left.iter().find(|r| r["provider"] == "codex").unwrap_or_else(|| panic!("the codex login is listed: {st}"));
    assert!(left.iter().all(|r| r["provider"] == "codex"), "no account of a provider the mission does not run on: {st}");
    assert!(cx["label"].is_string() && (cx["remainingPercent"].is_number() || cx["remainingPercent"].is_null()) && cx["held"].is_boolean() && cx["heldUntil"].is_u64() && cx["windows"].is_array(), "{cx}");
    // a task's or validator's thread reads the same
    let (ok, st) = call(&ag, &val, "mission_status", json!({})).await; assert!(ok && st["spent"]["byRole"]["worker"]["threads"] == 1 && st["left"].is_array(), "{st}");
    // both are kept beside the mission by the pump, for the person's panel
    let key = mission::spend_key(&m.id);
    let ev = until(&hub, 0, 60, |ev| serde_json::from_str::<Value>(&setting(ev, &key)).is_ok_and(|v| v["byRole"]["validator"]["threads"] == 1)).await;
    let kept: Value = serde_json::from_str(&setting(&ev, &key)).unwrap_or_default();
    assert!(kept["byRole"]["validator"]["threads"] == 1 && kept["byRole"]["worker"]["threads"] == 1 && kept["orchestrator"]["threads"] == 1, "the spend by role: {kept}");
    let kept: Value = serde_json::from_str(&setting(&ev, &mission::left_key(&m.id))).unwrap_or_default();
    assert!(kept.as_array().is_some_and(|l| l.iter().any(|r| r["provider"] == "codex")), "what is left: {kept}");
    // it passes and is done: it says what it spent, and what its orchestrator's thread uses afterwards is not the mission's
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":[]})).await; assert!(ok, "{r}");
    let ev = said_when(&hub, "Mission complete").await; assert!(said(&ev).iter().any(|t| t.starts_with("Mission complete: every milestone passed its validation. Spent ")), "{:?}", said(&ev));
    hub.commit(&usage_ev(T1, "after", 7_000_000_000)).await.unwrap();
    std::fs::write(sd.join("release"), "").unwrap();
    let ev = until(&hub, 0, 60, |ev| count(ev, "TaskDelivered") == 2).await; assert_eq!(count(&ev, "TaskDelivered"), 2, "the validator's task ends");
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await;
    assert!(ok && st["state"] == "done" && st["next"] == "done" && st["spentNano"].as_u64().is_some_and(|x| x < 5_000_000_000) && st["spent"]["orchestrator"]["threads"] == 1, "{st}");
    ag.shutdown();
}

/// The budget is held against what all the mission's threads have spent by now, read each time the mission is pumped (the tick does
/// it every minute): what a task at work has spent stops the mission though no task has recorded anything yet.
#[tokio::test(flavor = "multi_thread")] async fn the_budget_counts_what_no_task_recorded() {
    let (hub, ag, sd) = mission_up("mi22", |w| codex_log(w)).await;
    let ask = scoped(&hub, &ag, json!({"budget_usd": 2}), json!([{"id":"w1","role":"worker","prompt":"ZQWAIT do the work.","asserts":["VAL-A-001"]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let m = mission_when(&hub, "the task is at work", |m| m.task("w1").is_some_and(|t| t.state == TaskState::Running)).await; let w1 = thread_of(&m, "w1");
    assert!(m.state == State::Running && m.budget_nano == 2_000_000_000 && m.spent_all() < m.budget_nano, "{m:?}");
    // the task's provider says its turn cost $3 so far; the tick looks at the mission
    hub.commit(&usage_ev(&w1, "k1", 3_000_000_000)).await.unwrap();
    ag.mission_tick().await;
    let ev = said_when(&hub, "the mission's budget is spent").await; let m = mission_in(&ev).unwrap();
    assert!(m.state == State::Paused && m.why == "the mission's budget is spent" && m.seen_nano >= 3_000_000_000 && m.spent_nano() < 2_000_000_000, "paused on the reading, not on what its task recorded: {m:?}");
    let kept: Value = serde_json::from_str(&setting(&ev, &mission::spend_key(&m.id))).unwrap_or_default();
    assert!(kept["byRole"]["worker"]["nano"].as_u64().is_some_and(|x| x >= 3_000_000_000) && kept["byRole"]["worker"]["unpriced"] == false, "the panel's record has the task's spend: {kept}");
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await;
    assert!(ok && st["next"] == "paused: the mission's budget is spent" && st["budgetLeftNano"] == 0 && st["spentNano"].as_u64().is_some_and(|x| x >= 3_000_000_000), "{st}");
    std::fs::write(sd.join("go"), "").unwrap(); ag.shutdown();
}

/// The note that hands a round's reports to the orchestrator also says what the mission has spent so far against its budget and what
/// its accounts have left, after the reports and before the instruction that ends the note.
#[tokio::test(flavor = "multi_thread")] async fn a_rounds_note_says_what_was_spent_and_what_is_left() {
    let (hub, ag, _sd) = mission_up("mi23", |w| codex_log(w)).await;
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"A small board.","budget_usd":50,"roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":"- VAL-A-001: it works (try it)."})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":[{"id":"M1","rounds":true,"gates":["validator"],"tasks":[{"id":"a1","role":"worker","prompt":"Do the work.","asserts":["VAL-A-001"]}]}]})).await; assert!(ok, "{r}");
    let open = open_approval(&hub).await; assert_eq!(open.len(), 1, "one approval is open");
    let ev = log_from(&hub, 0).await; let ask = ev.iter().find(|e| is(e, "AskOpened") && e["tool"] == APPROVE_TOOL).expect("the person is asked");
    assert!(ask["detail"].as_str().unwrap().contains("\n\nThe budget counts every thread of the mission: its tasks, its validators and this thread since the mission was created."), "the person approves a budget knowing what it counts: {ask}");
    ag.answer(&open[0], APPROVE_YES).await.unwrap();
    let ev = until(&hub, 0, 90, |ev| told(ev).len() == 1).await;
    let note = told(&ev).first().cloned().cloned().unwrap_or_else(|| panic!("no round note: {:?}", said(&ev))); let text = note["text"].as_str().unwrap();
    assert!(text.contains("\n\nSpent so far: $") && text.contains(" of $50.00.") && text.contains(" Left: codex: "), "{text}");
    let (line, last) = (text.find("\n\nSpent so far: $").unwrap(), text.find("\n\nOpen issues not yet answered: none.\nNow either plan the next round (mission_round").unwrap_or_else(|| panic!("the instruction: {text}")));
    assert!(text.find("--- a1 ---").is_some_and(|at| at < line) && line < last && text.ends_with("The next round would be round 2 of at most 12."), "after the reports, before the instruction, which stays the note's last word: {text}");
    ag.shutdown();
}

/// What a button of the mission's rows sends for the person: the hub's own request (`mission.control`), which no tool of an agent reaches.
async fn person(hub: &Arc<Hub>, action: &str, value: &str) -> Value { rpc(hub, "mission.control", json!({"thread":T1,"action":action,"value":value})).await }
fn refused(r: &Value, why: &str) -> bool { r["ok"] == false && r["error"].as_str().unwrap_or("").contains(why) }

/// The person's own controls of a mission, from the panel of its orchestrator's thread. Their pause holds against the orchestrator,
/// which may neither resume it nor retry into it; their resume sets it going again; their stop, which only a paused mission takes,
/// ends it for good: the thread at work is stopped, nothing is planned or started after it, the orchestrator is sent nothing, every
/// tool of the mission answers in the same words that it was stopped, and the thread may then lead a new mission.
#[tokio::test(flavor = "multi_thread")] async fn the_person_pauses_resumes_and_stops() {
    let (hub, ag, sd) = mission_up("mi24", |w| codex_log(w)).await;
    let r = person(&hub, "pause", "").await; assert!(refused(&r, "this thread leads no mission"), "{r}");
    let ask = scoped(&hub, &ag, json!({"budget_usd": 50}), json!([{"id":"w1","role":"worker","prompt":"ZQWAIT do the work.","asserts":["VAL-A-001"]}, {"id":"w2","role":"worker","prompt":"Then this.","needs":["w1"]}])).await;
    // a plan that waits for approval is answered where it is asked: there is nothing to pause or to stop yet
    let r = person(&hub, "stop", "").await; assert!(refused(&r, "answer it there"), "{r}");
    let r = person(&hub, "pause", "").await; assert!(refused(&r, "the mission is not running (awaiting)"), "{r}");
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let m = mission_when(&hub, "the task is at work", |m| m.task("w1").is_some_and(|t| t.state == TaskState::Running)).await; let (id, w1) = (m.id.clone(), thread_of(&m, "w1"));
    let k = task_id_of(&log_from(&hub, 0).await, &w1); assert!(!k.is_empty());
    // a running mission is not stopped by one press, and a row drawn for another mission acts on nothing
    let r = person(&hub, "stop", &id).await; assert!(refused(&r, "pause the mission first"), "{r}");
    let r = person(&hub, "pause", "mi-of-another-day").await; assert!(refused(&r, "an earlier mission"), "{r}");
    // the person's pause: said in the thread as a line, the orchestrator is sent nothing, and the task at work stays at work
    assert_eq!(person(&hub, "pause", &id).await["ok"], true);
    let ev = said_when(&hub, "Mission paused by you").await; let m = mission_in(&ev).unwrap();
    assert!(m.state == State::Paused && m.by_person && m.why == "paused by you" && m.task("w1").unwrap().state == TaskState::Running && told(&ev).is_empty(), "{m:?}");
    // it is theirs to resume: the orchestrator's resume and its retry are refused and change nothing, and its status says whose pause it is
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"resume"})).await; assert!(!ok && err(&r).contains("only they resume it"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"retry","task":"w1"})).await; assert!(!ok && err(&r).contains("only they resume it"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"stop"})).await; assert!(!ok && err(&r).contains("unknown action"), "stopping is not the orchestrator's: {r}");
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await;
    assert!(ok && st["state"] == "paused" && st["by_person"] == true && st["next"].as_str().is_some_and(|t| t.starts_with("paused by the person: only they resume it")), "{st}");
    assert!(mission_in(&log_from(&hub, 0).await).is_some_and(|m| m.state == State::Paused && m.by_person), "still the person's pause");
    // the person resumes it; a pause of the orchestrator's own is not theirs alone, and they resume that too
    assert_eq!(person(&hub, "resume", &id).await["ok"], true);
    let ev = said_when(&hub, "Mission resumed by you.").await; assert!(mission_in(&ev).is_some_and(|m| m.state == State::Running && !m.by_person));
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"pause"})).await; assert!(ok && r["state"] == "paused" && r["by_person"] == false, "{r}");
    assert_eq!(person(&hub, "resume", &id).await["ok"], true);
    // a budget is raised while it runs, by an amount and not by a word
    let r = person(&hub, "budget", "lots").await; assert_eq!(r["ok"], false, "{r}");
    assert_eq!(person(&hub, "budget", "75").await["ok"], true);
    let m = mission_in(&log_from(&hub, 0).await).unwrap(); assert!(m.state == State::Running && m.budget_nano == 75_000_000_000, "{m:?}");
    // paused again, the person stops it for good: the thread at work is cancelled as the hub's task it is, and its end is that task's record only
    assert_eq!(person(&hub, "pause", &id).await["ok"], true);
    assert_eq!(person(&hub, "stop", &id).await["ok"], true);
    let m = mission_when(&hub, "the stopped thread's end is recorded", |m| m.state == State::Stopped && m.task("w1").is_some_and(|t| t.state == TaskState::Failed)).await;
    assert!(m.why == "stopped by you" && m.outbox.is_empty() && !m.by_person && m.task("w2").unwrap().state == TaskState::Pending, "{m:?}");
    let ev = until(&hub, 0, 3, |ev| says(ev, "task w1 failed")).await;
    assert!(!says(&ev, "task w1 failed") && says(&ev, "Mission stopped by you: nothing more of it runs. Its thread at work is being stopped."), "a failed task of a stopped mission asks the person nothing: {:?}", said(&ev));
    assert!(ev.iter().any(|e| is(e, "TaskStateSet") && e["task"] == k.as_str() && e["state"] == "cancelled"), "its thread was cancelled");
    assert!(ev.iter().any(|e| is(e, "ThreadSettled") && e["id"] == w1.as_str()), "and settled: what it still owned starts no turn in it");
    assert_eq!((count(&ev, "TaskDelegated"), told(&ev).len()), (1, 0), "nothing started after the stop, and the orchestrator was sent nothing");
    assert!(setting(&ev, &format!("mission.done.{id}")) == "1" && !setting(&ev, &mission::spend_key(&id)).is_empty(), "what it spent is kept as it stood when it was stopped");
    std::fs::write(sd.join("go"), "").unwrap();
    // every tool of the mission answers in the same plain words, a verdict from a thread of it too; its status says it is over
    for (tool, a) in [("mission_control", json!({"action":"resume"})), ("mission_control", json!({"action":"retry","task":"w1"})), ("mission_fix", json!({"milestone":"M1","tasks":[]})),
        ("mission_round", json!({"milestone":"M1","tasks":[]})), ("mission_close", json!({"milestone":"M1"})), ("mission_plan", json!({"milestones":[]})), ("mission_contract", json!({"markdown":"- VAL-B-001: it works."}))] {
        let (ok, r) = call(&ag, T1, tool, a).await; assert!(!ok && err(&r) == crate::missions::STOPPED, "{tool}: {r}");
    }
    let (ok, r) = call(&ag, &w1, "mission_verdict", json!({"failed":[]})).await; assert!(!ok && err(&r) == crate::missions::STOPPED, "{r}");
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await;
    assert!(ok && st["state"] == "stopped" && st["next"].as_str().is_some_and(|t| t.starts_with("stopped by the person for good")), "{st}");
    let r = person(&hub, "resume", &id).await; assert!(refused(&r, "you stopped this mission for good"), "{r}");
    assert!(mission_in(&log_from(&hub, 0).await).is_some_and(|m| m.state == State::Stopped), "nothing sets it going again");
    // and the thread may lead a new mission
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"Another board.","roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}})).await;
    assert!(ok && r["missionId"].as_str().is_some_and(|n| n != id), "{r}");
    ag.shutdown();
}

/// The two pauses the person ends with a button of their own. A failed task is run again from its row, in a fresh thread, and the
/// mission goes on. A spent budget is raised, to more than was spent, and the mission goes on; no tool of the orchestrator's raises one.
#[tokio::test(flavor = "multi_thread")] async fn the_person_retries_a_failed_task_and_raises_a_spent_budget() {
    let (hub, ag, sd) = mission_up("mi25", |w| codex_log(w)).await;
    let ask = scoped(&hub, &ag, json!({"budget_usd": 2}), json!([{"id":"w1","role":"worker","prompt":"ZQFAIL do the work.","asserts":["VAL-A-001"]}, {"id":"w2","role":"worker","prompt":"ZQWAIT then this.","needs":["w1"]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    // the line that says it paused names the button
    let ev = said_when(&hub, "Mission paused: task w1 failed.").await; let m = mission_in(&ev).unwrap(); let first = thread_of(&m, "w1");
    assert!(says(&ev, "Mission paused: task w1 failed. Retry on the task's row in this thread's panel runs it again in a fresh thread"), "{:?}", said(&ev));
    let r = person(&hub, "retry", "w2").await; assert!(refused(&r, "did not fail"), "{r}");
    assert_eq!(person(&hub, "retry", "w1").await["ok"], true);
    let m = mission_when(&hub, "the task ran again and the next is at work", |m| done(m, "w1") && m.task("w2").is_some_and(|t| t.state == TaskState::Running)).await;
    assert!(m.state == State::Running && thread_of(&m, "w1") != first && m.task("w1").unwrap().past == [first.clone()], "{m:?}");
    let ev = log_from(&hub, 0).await; assert!(says(&ev, "Task w1 runs again in a fresh thread, as you asked. The mission goes on.") && told(&ev).is_empty(), "{:?}", said(&ev));
    // the task at work has cost $3 of a budget of $2: the mission pauses, and the line names the button and the budget it sets
    let w2 = thread_of(&m, "w2"); hub.commit(&usage_ev(&w2, "k1", 3_000_000_000)).await.unwrap(); ag.mission_tick().await;
    let ev = said_when(&hub, "Mission paused: the mission's budget is spent. Raise budget in this thread's panel sets it to $").await; let m = mission_in(&ev).unwrap();
    assert!(m.budget_paused() && m.spent_all() >= 3_000_000_000 && m.raise_to() > m.spent_all(), "{m:?}");
    // no tool of the orchestrator's raises it; the person's new budget must be more than what is spent; then the mission runs on
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"budget","task":"9"})).await; assert!(!ok && err(&r).contains("unknown action"), "{r}");
    let r = person(&hub, "budget", "2.50").await; assert!(refused(&r, "a budget below what is spent"), "{r}");
    let to = m.raise_to(); assert_eq!(person(&hub, "budget", &(to / 1_000_000_000).to_string()).await["ok"], true, "the figure the button carries");
    let m = mission_when(&hub, "the raise set it going", |m| m.state == State::Running).await; assert_eq!(m.budget_nano, to);
    let ev = log_from(&hub, 0).await; assert!(says(&ev, "Budget raised to $") && told(&ev).is_empty(), "{:?}", said(&ev));
    std::fs::write(sd.join("go"), "").unwrap();
    let m = mission_when(&hub, "it goes on to its validator", |m| done(m, "w2") && !m.milestones[0].validator.is_empty()).await; assert_eq!(m.state, State::Running);
    ag.shutdown();
}

/// A task whose thread stopped without ending pauses the mission (the tick finds it). By the record it has not failed, so the
/// orchestrator cannot have it run again; the person can, from its row: that run is given up and stopped, the task runs again in a
/// fresh thread, and the end of the run that was given up changes nothing.
#[tokio::test(flavor = "multi_thread")] async fn the_person_gives_up_a_run_that_stopped_without_ending() {
    let child = tid(1);
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Running, thread: child.clone(), ..Default::default() };
    let m = kept(State::Running, vec![w1]);
    let extra = ev_line(json!({"$":"SettingSet","key":format!("mission.of.{child}"),"value":"miA","at":1700000051}))
        + &ev_line(json!({"$":"TaskDelegated","task":"k1","parent":T1,"child":child,"depth":1,"provider":"codex","model":"","at":1700000052}))
        + &ev_line(json!({"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":1700000052}));
    let (hub, ag, _sd) = mission_up("mi26", |w| kept_log(w, 2, &m, &extra)).await;
    for _ in 0..3 { ag.mission_tick().await }
    let ev = said_when(&hub, "Or press Retry on the task's row there: it is run again in a fresh thread.").await;
    assert!(mission_in(&ev).is_some_and(|m| m.state == State::Paused && m.why == "task w1 stopped without ending"), "{:?}", said(&ev));
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"retry","task":"w1"})).await; assert!(!ok && err(&r).contains("did not fail"), "by the record it is still at work: {r}");
    assert_eq!(person(&hub, "retry", "w1").await["ok"], true);
    let m = mission_when(&hub, "the task ran again in a fresh thread", |m| done(m, "w1")).await;
    assert!(m.state == State::Running && thread_of(&m, "w1") != child && m.task("w1").unwrap().past == [child.clone()], "{m:?}");
    let ev = log_from(&hub, 0).await;
    assert!(ev.iter().any(|e| is(e, "TaskStateSet") && e["task"] == "k1" && e["state"] == "cancelled"), "the run that was given up is stopped");
    // (the second delegation is the fresh run; the validator's, which follows it, may be in the log by now)
    assert!(count(&ev, "TaskDelegated") >= 2 && told(&ev).is_empty() && !says(&ev, "task w1 failed"), "its end failed nothing: {:?}", said(&ev));
    ag.shutdown();
}

/// Roles are rigid: a role `orchestrator` must be what the creating thread runs and pins it until the mission is over; every thread the
/// mission starts is pinned between its creation and its first message; the person approves roles as they were read.
#[tokio::test(flavor = "multi_thread")] async fn every_mission_thread_is_pinned_in_its_first_commit() {
    let (hub, ag, _sd) = mission_up("mi27", |w| codex_log(w)).await;
    let pin = |t: &str| crate::missions::pin_key(t);
    let roles = |orchestrator: Value| json!({"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true},"orchestrator":orchestrator});
    // a role `orchestrator` that is not what this thread runs is refused by its name, and nothing is created or pinned
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"A small board.","roles":roles(json!({"provider":"claude"}))})).await;
    assert!(!ok && err(&r).starts_with("role orchestrator: this thread runs codex/default; the mission wants claude/default. Start the mission from a thread on that model or change the role."), "{r}");
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"A small board.","roles":roles(json!({"provider":"codex","read_only":true}))})).await; assert!(!ok && err(&r).contains("a provider, a model and an effort only"), "{r}");
    let ev = log_from(&hub, 0).await; assert!(mission_in(&ev).is_none() && !ev.iter().any(|e| is(e, "SettingSet") && e["key"] == pin(T1).as_str()), "nothing was created or pinned");
    // one that is: the thread is pinned with the mission, and the answer says how each role was read (no model named: the provider's default)
    let (ok, c) = call(&ag, T1, "mission_create", json!({"brief":"A small board.","roles":roles(json!({"provider":"codex"}))})).await; assert!(ok, "{c}");
    let id = c["missionId"].as_str().unwrap().to_string();
    assert_eq!(c["roles"]["orchestrator"], json!({"provider":"codex","model":"default","effort":"","speed":"","account":"","read_only":false}), "{c}");
    assert_eq!((c["roles"]["worker"]["model"].as_str(), c["roles"]["validator"]["read_only"].as_bool()), (Some("default"), Some(true)), "{c}");
    let ev = log_from(&hub, 0).await;
    assert!(setting(&ev, &pin(T1)) == "1" && pos(&ev, "the pin", |e| is(e, "SettingSet") && e["key"] == pin(T1).as_str()) > pos(&ev, "the mission", |e| is(e, "SettingSet") && e["key"] == mission::key(&id).as_str()));
    // its name is no task's role
    let plan = |role: &str| json!({"milestones":[{"id":"M1","gates":["validator"],"tasks":[{"id":"w1","role":role,"prompt":"Do the work.","asserts":["VAL-A-001"]}]}]});
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":"- VAL-A-001: it works (try it)."})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_plan", plan("orchestrator")).await; assert!(!ok && err(&r).contains("orchestrator is the mission's own thread, not a task's role"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_plan", plan("validator")).await; assert!(!ok && err(&r).contains("validator is read-only and judges each milestone, it is not a task's role"), "{r}");
    let (ok, r) = call(&ag, T1, "mission_plan", plan("worker")).await; assert!(ok, "{r}");
    // the person approves roles as they were read, and reads that they are pinned
    let ev = log_from(&hub, 0).await; let ask = ev.iter().find(|e| is(e, "AskOpened") && e["tool"] == APPROVE_TOOL).expect("the person is asked").clone();
    assert!(ask["detail"].as_str().unwrap().contains("\n- orchestrator: codex / default\n- validator: codex / default \u{b7} read-only\n- worker: codex / default\nRoles are pinned: a thread that meets its provider's limit waits for the reset or fails; it is never moved to another provider or model."), "{ask}");
    ag.answer(ask["id"].as_str().unwrap(), APPROVE_YES).await.unwrap();
    // every thread the mission starts, its validator's too, is pinned between its creation and its first message
    let m = mission_when(&hub, "M1 reaches its validator", |m| !m.milestones[0].validator.is_empty()).await;
    let ev = log_from(&hub, 0).await; let (w1, val) = (thread_of(&m, "w1"), m.milestones[0].validator.clone());
    for t in [&w1, &val] {
        let pinned = pos(&ev, "the thread is pinned", |e| is(e, "SettingSet") && e["key"] == pin(t).as_str());
        assert!(pinned > pos(&ev, "the thread", |e| is(e, "ThreadCreated") && e["id"] == t.as_str()) && pinned < pos(&ev, "its first message", |e| is(e, "MessagePosted") && e["thread"] == t.as_str()) && ev[pinned]["value"] == "1", "{t}");
        assert_eq!(ev.iter().filter(|e| is(e, "SettingSet") && e["key"] == pin(t).as_str()).count(), 1, "{t} is pinned once");
    }
    // the threads start as they did before roles were kept exact: on the provider's default model
    assert!(ev.iter().filter(|e| is(e, "ThreadCreated") && (e["id"] == w1.as_str() || e["id"] == val.as_str())).all(|e| e["provider"] == "codex" && e["model"] == ""), "a role's `default` is the provider's default model");
    // the mission ends: its orchestrator's thread is a plain thread again, with the commit that says the mission is done; the threads it started keep their pin
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":[]})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| says(ev, "Mission complete")).await; assert!(says(&ev, "Mission complete"), "{:?}", said(&ev));
    let over = pos(&ev, "the mission is done", |e| is(e, "SettingSet") && e["key"] == format!("mission.done.{id}").as_str());
    let cleared = ev.iter().rposition(|e| is(e, "SettingSet") && e["key"] == pin(T1).as_str()).unwrap();
    assert!(cleared > over && ev[cleared]["value"] == "" && setting(&ev, &pin(T1)).is_empty(), "{}", ev[cleared]);
    assert_eq!((setting(&ev, &pin(&w1)), setting(&ev, &pin(&val))), ("1".to_string(), "1".to_string()));
    // a new mission of the thread that names no such role pins nothing
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"The next board.","roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}})).await; assert!(ok, "{r}");
    assert!(setting(&log_from(&hub, 0).await, &pin(T1)).is_empty()); ag.shutdown();
}

/// A task whose thread met its provider's limit with no reset to wait for has ended: its thread is pinned, so it was moved nowhere.
/// The person reads which role could not run and what it is pinned to, then the pause over the failed task.
#[tokio::test(flavor = "multi_thread")] async fn a_pinned_task_that_ends_at_its_providers_limit_names_its_role() {
    let child = tid(1);
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Running, thread: child.clone(), ..Default::default() };
    let m = kept(State::Running, vec![w1]);
    // the hub stopped after the turn was interrupted at the limit (no reset known: nothing starts it again) and before it took the task's end
    let extra = ev_line(json!({"$":"SettingSet","key":format!("mission.of.{child}"),"value":"miA","at":1700000051}))
        + &ev_line(json!({"$":"SettingSet","key":crate::missions::pin_key(&child),"value":"1","at":1700000051}))
        + &ev_line(json!({"$":"TaskDelegated","task":"k1","parent":T1,"child":child,"depth":1,"provider":"codex","model":"","at":1700000052}))
        + &ev_line(json!({"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":1700000052}))
        + &ev_line(json!({"$":"MessagePosted","thread":child,"msg":"m1","role":"user","text":"First.","at":1700000053}))
        + &ev_line(json!({"$":"TurnChanged","thread":child,"state":"running","at":1700000053}))
        + &ev_line(json!({"$":"SettingSet","key":format!("provider.resume.{child}"),"value":json!({"target":"codex/","reset":0,"reason":"You've hit your usage limit."}).to_string(),"at":1700000054}))
        + &ev_line(json!({"$":"TurnChanged","thread":child,"state":"interrupted","at":1700000054}));
    let (hub, ag, _sd) = mission_up("mi30", |w| kept_log(w, 2, &m, &extra)).await;
    let ev = said_when(&hub, "Mission paused: task w1 failed.").await;
    let lines = said(&ev); let named = lines.iter().position(|t| t == "Mission task w1 stopped at its provider's limit. Its role worker is pinned to codex: You've hit your usage limit; it was not moved to another provider. Run it again when the provider has reset, or start a new mission with another role for this work.");
    assert!(named.is_some_and(|i| i < lines.iter().position(|t| t.starts_with("Mission paused: task w1 failed.")).unwrap()), "the role is named before the pause: {lines:?}");
    let now = mission_in(&ev).unwrap(); assert!(now.state == State::Paused && now.task("w1").is_some_and(|t| t.state == TaskState::Failed), "{now:?}");
    assert!(told(&ev).is_empty() && count(&ev, "TaskDelegated") == 1 && ev.iter().any(|e| is(e, "TaskStateSet") && e["task"] == "k1" && e["state"] == "failed"), "nothing is sent to the orchestrator, and nothing started elsewhere: {lines:?}");
    ag.shutdown();
}

/// What the hub posted in a thread of the mission that is not its orchestrator's (a watcher's wake is one).
fn posted(ev: &[Value], thread: &str) -> Vec<Value> { ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == thread && e["role"] == "system").cloned().collect() }
/// A watcher beside the task it watches: started after it in the same pass and told where that task works; its first turn ends at once
/// and is not its task's end (nothing is recorded, its report is refused, and the tick does not take it for a task that stopped). When
/// the task ends, Backplane's note with that task's report reaches the watcher's own thread and starts the turn it checks in; the end
/// of that turn is its task's end, and the milestone goes on. The orchestrator is sent nothing of it.
#[tokio::test(flavor = "multi_thread")] async fn a_watcher_is_parked_and_woken() {
    let (hub, ag, sd) = mission_up("mi28", |w| codex_log(w)).await;
    let roles = json!({"worker":{"provider":"codex"},"analyst":{"provider":"codex","read_only":true},"validator":{"provider":"codex","read_only":true}});
    let ask = scoped(&hub, &ag, json!({"roles": roles, "parallel": 2}), json!([
        {"id":"w1","role":"analyst","title":"Check the route","prompt":"Check what was routed.","watches":"r1"},
        {"id":"r1","role":"worker","title":"Route","prompt":"ZQWAIT route the board.","files":["board.kicad_pcb"],"asserts":["VAL-A-001"]}])).await;
    let ev = log_from(&hub, 0).await; let detail = ev.iter().find(|e| is(e, "AskOpened") && e["tool"] == APPROVE_TOOL).map(|e| e["detail"].as_str().unwrap_or("").to_string()).unwrap_or_default();
    assert!(detail.contains("M1: Check the route (analyst, watches Route), Route (worker)"), "the person sees which task is a watcher: {detail}");
    ag.answer(&ask, APPROVE_YES).await.unwrap();

    let running = |m: &Mission, t: &str| m.task(t).is_some_and(|x| x.state == TaskState::Running);
    let m = mission_when(&hub, "the task and its watcher are at work", |m| running(m, "r1") && running(m, "w1")).await;
    let (id, r1, w1) = (m.id.clone(), thread_of(&m, "r1"), thread_of(&m, "w1"));
    // the watcher's first turn has nothing to wait for (the stand-in answers at once): it ends, and its task does not
    let ev = until(&hub, 0, 60, |ev| ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == w1.as_str())).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == w1.as_str()), "the watcher's first turn ends: {:?}", said(&ev));
    let (k_r1, k_w1) = (task_id_of(&ev, &r1), task_id_of(&ev, &w1));
    assert!(pos(&ev, "r1 started", |e| is(e, "TaskDelegated") && e["child"] == r1.as_str()) < pos(&ev, "w1 started", |e| is(e, "TaskDelegated") && e["child"] == w1.as_str()), "the task it watches is started first, whatever the plan's order");
    let b = brief_of(&ev, &w1);
    assert!(b.contains(&format!("You are the watcher of task r1 (Route), which is at work now in thread {r1}. You change nothing. If there is something to observe, call thread_wait on that thread")) && b.contains("Backplane holds your task and wakes you the moment r1 ends, with its report. Do not call wake_on."), "{b}");
    assert!(!b.contains("ZQWAIT") && !b.contains("You are the validator"), "nothing in its brief is a word the stand-in acts on: {b}");
    for _ in 0..crate::missions::IDLE_TICKS + 1 { ag.mission_tick().await }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ev = log_from(&hub, 0).await; let now = mission_in(&ev).unwrap();
    assert!(!ev.iter().any(|e| (is(e, "TaskStateSet") && e["task"] == k_w1.as_str() && e["state"] == "done") || (is(e, "TaskDelivered") && e["task"] == k_w1.as_str())), "a held watcher's turn end is not its task's end");
    assert!(running(&now, "w1") && now.held("w1") && now.outbox.is_empty() && now.state == State::Running && posted(&ev, &w1).is_empty(), "{now:?}");
    assert!(!says(&ev, "stopped without ending") && !says(&ev, "Mission paused"), "a parked watcher is not a task that stopped: {:?}", said(&ev));
    let (ok, r) = call(&ag, &w1, "mission_report", json!({"summary":"Looks fine."})).await;
    assert!(!ok && err(&r) == "task r1, which you watch, is still at work: end your turn. Backplane holds your task and wakes you with its report the moment it ends; check and report then", "{r}");
    assert!(setting(&log_from(&hub, 0).await, &mission::report_key(&id, "w1")).is_empty(), "and nothing of it is kept");

    // the task reports and ends: its watcher is woken in its own thread, with that report, by a note of the outbox
    let check = json!({"name":"unrouted","how":"kicad_edit run_drc","result":"pass","evidence":"0 unrouted"});
    let (ok, r) = call(&ag, &r1, "mission_report", json!({"summary":"Routed 41 of 41 nets.","checks":[check]})).await; assert!(ok, "{r}");
    std::fs::write(sd.join("go"), "").unwrap();
    let m = mission_when(&hub, "the watcher was woken, has checked and ended, and the milestone goes on", |m| done(m, "r1") && done(m, "w1") && !m.milestones[0].validator.is_empty()).await;
    let ev = log_from(&hub, 0).await; let wakes = posted(&ev, &w1);
    assert_eq!(wakes.len(), 1, "one wake: {wakes:?}"); assert_eq!(wakes[0]["msg"], format!("t:{r1}:mi-wake-w1"), "from the thread of the task that ended");
    let text = wakes[0]["text"].as_str().unwrap();
    assert!(text.starts_with(&format!("[Backplane mission {id}] Task r1 (Route) has ended (done).\n\nIts report:\nRouted 41 of 41 nets.\n\nChecks the worker ran (its own word, not verified by Backplane):\n- unrouted: pass. kicad_edit run_drc. 0 unrouted\n\nNow do your check")), "{text}");
    assert!(text.ends_with("call mission_report with what you found. You are task w1 and you change nothing.") && !text.contains("ZQWAIT") && !text.contains("ZQFAIL") && !text.contains("You are the validator"), "{text}");
    assert_eq!(setting(&ev, &mission::told_key(&id, "wake-w1")), "1", "its marker is in the log");
    let at = |what: &str, task: &str| pos(&ev, what, |e| is(e, "TaskStateSet") && e["task"] == task && e["state"] == "done");
    let woke = pos(&ev, "the wake", |e| is(e, "MessagePosted") && e["thread"] == w1.as_str() && e["role"] == "system");
    assert!(at("r1 done", &k_r1) < woke && woke < at("w1 done", &k_w1), "woken by its task's end, and ended by the turn its wake started");
    assert_eq!(ev.iter().filter(|e| turn_is(e, "completed") && e["thread"] == w1.as_str()).count(), 2, "its first turn, and the one it checked in");
    assert!(m.outbox.is_empty() && m.told.iter().any(|k| k == "wake-w1") && told(&ev).is_empty(), "the orchestrator is sent nothing: {:?}", told(&ev));
    assert_eq!(count(&ev, "TaskDelegated"), 3, "the task, its watcher and the validator: nothing was started twice");
    ag.shutdown();
}

/// The hub stopped while a watcher was parked: its first turn had ended and the task it watches had not. At the next start that turn's
/// end is found in the log as an end the hub never took, and it is still not the watcher's end: the watcher stays held, may not report,
/// and when the task ends it is woken, checks and ends, as if the hub had never stopped.
#[tokio::test(flavor = "multi_thread")] async fn a_restart_keeps_a_parked_watcher_held() {
    let (c1, c2) = (tid(1), tid(2));
    let r1 = Task { id: "r1".into(), role: "worker".into(), title: "Route".into(), prompt: "Route the board.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Running, thread: c1.clone(), ..Default::default() };
    let w1 = Task { id: "w1".into(), role: "analyst".into(), prompt: "Check what was routed.".into(), state: TaskState::Running, thread: c2.clone(), watches: "r1".into(), ..Default::default() };
    let mut m = kept(State::Running, vec![r1, w1]); m.parallel = 2;
    m.roles.insert("analyst".into(), Role { provider: "codex".into(), read_only: true, ..Default::default() });
    // the task's thread is at work by the record and was never given a turn; the watcher's first turn has ended, and nothing was recorded for it
    let child = |th: &str, k: &str, at: u64| ev_line(json!({"$":"SettingSet","key":format!("mission.of.{th}"),"value":"miA","at":at}))
        + &ev_line(json!({"$":"TaskDelegated","task":k,"parent":T1,"child":th,"depth":1,"provider":"codex","model":"","at":at}))
        + &ev_line(json!({"$":"TaskStateSet","task":k,"state":"running","summary":"","at":at}));
    let extra = child(&c1, "k1", 1700000051) + &child(&c2, "k2", 1700000052)
        + &ev_line(json!({"$":"MessagePosted","thread":c2,"msg":"m1","role":"user","text":"Check what was routed.","at":1700000053}))
        + &ev_line(json!({"$":"TurnChanged","thread":c2,"state":"running","at":1700000053}))
        + &ev_line(json!({"$":"MessagePosted","thread":c2,"msg":"m2","role":"assistant","text":"I end my turn and wait for r1.","at":1700000054}))
        + &ev_line(json!({"$":"TurnChanged","thread":c2,"state":"completed","at":1700000054}));
    let (hub, ag, _sd) = mission_up("mi29", |w| kept_log(w, 3, &m, &extra)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let ev = log_from(&hub, 0).await; let now = mission_in(&ev).unwrap();
    assert!(!ev.iter().any(|e| (is(e, "TaskStateSet") && e["task"] == "k2" && e["state"] == "done") || is(e, "TaskDelivered")), "the end the start found in the log is not the watcher's end");
    assert!(now.held("w1") && now.task("w1").is_some_and(|t| t.state == TaskState::Running) && now.state == State::Running && now.outbox.is_empty() && posted(&ev, &c2).is_empty(), "{now:?}");
    let (ok, r) = call(&ag, &c2, "mission_report", json!({"summary":"Looks fine."})).await; assert!(!ok && err(&r).starts_with("task r1, which you watch, is still at work: end your turn."), "{r}");
    // the task ends (its thread is given its turn): the watcher is woken with its last words, checks and ends, and the milestone goes on
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":c1,"text":"Route the board."})).await["ok"], true);
    let m = mission_when(&hub, "the watcher was woken, has checked and ended", |m| done(m, "r1") && done(m, "w1") && !m.milestones[0].validator.is_empty()).await;
    let ev = log_from(&hub, 0).await; let wakes = posted(&ev, &c2);
    assert_eq!(wakes.len(), 1, "one wake: {wakes:?}"); assert_eq!(wakes[0]["msg"], format!("t:{c1}:mi-wake-w1"));
    assert!(wakes[0]["text"].as_str().unwrap().contains("Task r1 (Route) has ended (done).\n\nIt sent no report. Its last message: re: "), "{}", wakes[0]["text"]);
    let at = |what: &str, task: &str| pos(&ev, what, |e| is(e, "TaskStateSet") && e["task"] == task && e["state"] == "done");
    let woke = pos(&ev, "the wake", |e| is(e, "MessagePosted") && e["thread"] == c2.as_str() && e["role"] == "system");
    assert!(at("r1 done", "k1") < woke && woke < at("w1 done", "k2"), "woken by its task's end, and ended after its wake");
    assert!(m.outbox.is_empty() && told(&ev).is_empty() && m.state == State::Running, "the orchestrator is sent nothing: {:?}", told(&ev));
    ag.shutdown();
}

/// The hub stopped between the verdict that ended a mission and the commit that says so. At the next start that commit is made, once:
/// the mission is marked ended and its orchestrator's thread, pinned for a role `orchestrator`, is a plain thread again. And a
/// mission that names no such role leaves its thread unpinned from its first commit, whatever the thread was left with.
#[tokio::test(flavor = "multi_thread")] async fn a_restart_after_the_last_verdict_ends_the_mission_and_unpins_its_thread() {
    let child = tid(1);
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Done, thread: child.clone(), ..Default::default() };
    let mut m = kept(State::Done, vec![w1]); m.milestones[0].passed = true; m.at = 1;
    m.roles.insert("orchestrator".into(), Role { provider: "codex".into(), model: "default".into(), ..Default::default() });
    let pin = crate::missions::pin_key(T1);
    let extra = ev_line(json!({"$":"SettingSet","key":pin,"value":"1","at":1700000050}));
    let (hub, ag, _sd) = mission_up("mi31", |w| kept_log(w, 2, &m, &extra)).await;
    let ev = said_when(&hub, "Mission complete").await;
    let over = pos(&ev, "the mission is marked ended", |e| is(e, "SettingSet") && e["key"] == "mission.done.miA");
    let cleared = ev.iter().rposition(|e| is(e, "SettingSet") && e["key"] == pin.as_str()).unwrap();
    assert!(ev[over]["value"] == "1" && cleared > over && ev[cleared]["value"] == "" && mission_in(&ev).is_some_and(|m| m.state == State::Done), "{}", ev[cleared]);
    ag.mission_pump("miA").await; tokio::time::sleep(Duration::from_millis(300)).await;
    let ev = log_from(&hub, 0).await; assert_eq!(said(&ev).iter().filter(|t| t.starts_with("Mission complete")).count(), 1, "said once: {:?}", said(&ev));
    // a thread that was left pinned (it was a pinned task of an earlier mission): its own mission, with no role orchestrator, unpins it
    hub.commit(&json!({"$":"SettingSet","key":pin,"value":"1","at":now_s()})).await.unwrap();
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"The next board.","roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}})).await; assert!(ok, "{r}");
    let ev = log_from(&hub, 0).await; let made = pos(&ev, "the new mission", |e| is(e, "SettingSet") && e["key"] == mission::key(r["missionId"].as_str().unwrap()).as_str());
    assert!(setting(&ev, &pin).is_empty() && ev.iter().rposition(|e| is(e, "SettingSet") && e["key"] == pin.as_str()).unwrap() > made, "unpinned with the mission's first commit");
    ag.shutdown();
}

/// A validator's thread is pinned as a task's is. One that met its provider's limit with no reset to wait for has ended without a
/// verdict: the person reads which role could not run and what it is pinned to, then the pause that a resume answers with a fresh
/// validator.
#[tokio::test(flavor = "multi_thread")] async fn a_pinned_validator_that_ends_at_its_providers_limit_names_its_role() {
    let (c1, c2) = (tid(1), tid(2));
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "First.".into(), asserts: vec!["VAL-A-001".into()], state: TaskState::Done, thread: c1.clone(), ..Default::default() };
    let mut m = kept(State::Running, vec![w1]); m.milestones[0].validator = c2.clone(); m.milestones[0].validators = vec![c2.clone()];
    // the hub stopped after the validator's turn was interrupted at the limit (no reset known) and before it took that end
    let extra = ev_line(json!({"$":"SettingSet","key":format!("mission.of.{c2}"),"value":"miA","at":1700000051}))
        + &ev_line(json!({"$":"SettingSet","key":crate::missions::pin_key(&c2),"value":"1","at":1700000051}))
        + &ev_line(json!({"$":"TaskDelegated","task":"k2","parent":T1,"child":c2,"depth":1,"provider":"codex","model":"","at":1700000052}))
        + &ev_line(json!({"$":"TaskStateSet","task":"k2","state":"running","summary":"","at":1700000052}))
        + &ev_line(json!({"$":"MessagePosted","thread":c2,"msg":"m1","role":"user","text":"Judge the milestone.","at":1700000053}))
        + &ev_line(json!({"$":"TurnChanged","thread":c2,"state":"running","at":1700000053}))
        + &ev_line(json!({"$":"SettingSet","key":format!("provider.resume.{c2}"),"value":json!({"target":"codex/","reset":0,"reason":"You've hit your usage limit."}).to_string(),"at":1700000054}))
        + &ev_line(json!({"$":"TurnChanged","thread":c2,"state":"interrupted","at":1700000054}));
    let (hub, ag, _sd) = mission_up("mi32", |w| kept_log(w, 3, &m, &extra)).await;
    let ev = said_when(&hub, "Mission paused: the validator of milestone M1 ended without a verdict.").await;
    let lines = said(&ev); let named = lines.iter().position(|t| t == "The validator of milestone M1 stopped at its provider's limit. Its role validator is pinned to codex: You've hit your usage limit; it was not moved to another provider. Resume the mission when the provider has reset: a fresh validator starts.");
    assert!(named.is_some_and(|i| i < lines.iter().position(|t| t.starts_with("Mission paused: the validator of milestone M1 ended without a verdict.")).unwrap()), "the role is named before the pause: {lines:?}");
    let now = mission_in(&ev).unwrap(); assert!(now.state == State::Paused && now.milestones[0].validator.is_empty() && !now.milestones[0].passed, "{now:?}");
    assert!(told(&ev).is_empty() && count(&ev, "TaskDelegated") == 1, "nothing is sent to the orchestrator, and no validator started elsewhere: {lines:?}");
    ag.shutdown();
}

/// A task names a check of its own sheet. When the milestone is validated KiCad's ERC faults that sheet: the milestone goes back for
/// fixes with what KiCad found on that one sheet, under the check's own name, and no validator is spent on it. An error on another
/// sheet is not this check's. Fixed, the validator is told that the check passes, and may still fail it by its name. A fix task
/// carries checks too, and one that fails sends the milestone back as any other does.
#[tokio::test(flavor = "multi_thread")] async fn a_failed_sheet_check_comes_back_as_a_fix_round_and_spends_no_validator() {
    let (hub, ag, sd) = mission_up("mi33", |w| codex_log(w)).await;
    mission::report_set(&hub, "erc", Ok(erc_sheets(&[("/", &["Label not connected"]), ("/power/", &["Pin not connected"])])));
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["validator"],"tasks":[{"id":"s1","role":"worker","prompt":"Draw the supply.","asserts":["VAL-A-001"],"checks":[" erc_sheet : /power/ "]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; let m = mission_in(&ev).unwrap();
    let note = told(&ev).first().cloned().cloned().unwrap_or_else(|| panic!("no fix note: {:?} {m:?}", said(&ev))); let text = note["text"].as_str().unwrap();
    assert!(text.contains("Milestone M1 failed its validation (fix round 1 of 3): erc_sheet:/power/ (s1).\n\nerc_sheet:/power/ (s1): 1 finding in KiCad's own check of the saved files.\n- Pin not connected [pin_not_connected]: Symbol U1 Pin 3\n\nPlan the fixes"), "{note}");
    assert!(!text.contains("Label not connected"), "the root sheet's error is not this check's, and no gate of the milestone reads the whole schematic: {note}");
    assert_eq!(note["msg"], format!("t:{}:mi-M1-r1", thread_of(&m, "s1")));
    assert!(m.state == State::Running && m.milestones[0].fixing && m.milestones[0].failed == ["erc_sheet:/power/ (s1)"] && m.milestones[0].validator.is_empty(), "{m:?}");
    assert_eq!(m.task("s1").unwrap().checks, ["erc_sheet:/power/"], "the check is kept the one way it is told by");
    assert_eq!(count(&ev, "TaskDelegated"), 1, "no validator was started for a sheet KiCad already faults");
    let (ok, st) = call(&ag, T1, "mission_status", json!({})).await; assert!(ok && st["next"] == "milestone M1 needs fix tasks (mission_fix) for: erc_sheet:/power/ (s1)", "{st}");
    // a fix task's check is held to the rules of every check, and the refusal names the task
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[{"id":"f1","role":"worker","prompt":"Connect the pin.","checks":["erc_sheet:power"]}]})).await;
    assert!(!ok && err(&r) == "task f1: erc_sheet needs the sheet's path as KiCad's ERC names it, by sheet names with a slash at each end: erc_sheet:/Power Supply/ (the root sheet is /)", "{r}");
    // fixed: the check runs again, passes, and the validator is told so
    mission::report_set(&hub, "erc", Ok(erc_sheets(&[("/", &["Label not connected"]), ("/power/", &[])])));
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[{"id":"f1","role":"worker","prompt":"Connect the pin.","asserts":["VAL-A-001"]}]})).await; assert!(ok, "{r}");
    let m = mission_when(&hub, "the fixed milestone reaches its validator", |m| done(m, "f1") && !m.milestones[0].validator.is_empty()).await; let val = m.milestones[0].validator.clone();
    let bv = brief_of(&log_from(&hub, 0).await, &val);
    assert!(bv.contains("Backplane ran these checks itself on the saved files and they pass: erc_sheet:/power/ (s1). Do not run them again.") && !bv.contains("First run these checks yourself") && !bv.contains("Backplane could not read"), "{bv}");
    // the validator may still fail the check, by the whole name it was told; the check without its task is nobody's name
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":["erc_sheet:/power/"],"notes":"The regulator's output is open."})).await; assert!(!ok && err(&r) == "erc_sheet:/power/ is neither a gate nor an assertion of the contract", "{r}");
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":[" erc_sheet:/power/ (s1) "],"notes":"The regulator's output is open."})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| told(ev).len() == 2).await; assert!(told(&ev).len() == 2 && told(&ev)[1]["text"].as_str().unwrap().contains("(fix round 2 of 3): erc_sheet:/power/ (s1).\n\nThe regulator's output is open."), "{:?}", told(&ev));
    std::fs::write(sd.join("release"), "").unwrap();
    let ev = until(&hub, 0, 60, |ev| count(ev, "TaskDelivered") == 3).await; assert_eq!(count(&ev, "TaskDelivered"), 3, "the validator's task ends");
    std::fs::remove_file(sd.join("release")).unwrap();
    // the second fix task names the root sheet, which KiCad still faults: back for fixes on that check, and no second validator
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[{"id":"f2","role":"worker","prompt":"Close the output.","checks":["erc_sheet:/"]}]})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| told(ev).len() == 3).await; let m = mission_in(&ev).unwrap();
    assert!(told(&ev).len() == 3 && told(&ev)[2]["text"].as_str().unwrap().contains("(fix round 3 of 3): erc_sheet:/ (f2).\n\nerc_sheet:/ (f2): 1 finding in KiCad's own check of the saved files.\n- Label not connected [pin_not_connected]: Symbol U1 Pin 3\n\nPlan the fixes"), "{:?}", told(&ev));
    assert!(m.milestones[0].failed == ["erc_sheet:/ (f2)"] && m.milestones[0].validator.is_empty() && m.state == State::Running, "{m:?}");
    assert_eq!(count(&ev, "TaskDelegated"), 4, "three tasks and the one validator");
    ag.shutdown();
}

/// A round of a milestone planned in rounds has ended, and one of its tasks named checks: Backplane runs them before the round's note
/// is queued, and the note carries what they found, after the tasks' reports: the one that failed with its finding, the one that could
/// not be read with why (it passes nothing), and the one that passed. The note is sent once. Nothing else changes: the milestone is
/// still open and no validator runs. Closed, the same checks run again, and the one that fails sends the milestone back for fixes.
#[tokio::test(flavor = "multi_thread")] async fn a_round_note_carries_the_hubs_findings() {
    let (hub, ag, _sd) = mission_up("mi34", |w| codex_log(w)).await;
    // KiCad faults the supply's sheet and not the root; no board is saved, so the outline cannot be read
    mission::report_set(&hub, "erc", Ok(erc_sheets(&[("/", &[]), ("/power/", &["Pin not connected"])])));
    let ask = planned(&hub, &ag, json!([{"id":"M1","rounds":true,"gates":["validator"],"tasks":[
        {"id":"s1","role":"worker","prompt":"Draw the supply.","asserts":["VAL-A-001"],"checks":["erc_sheet:/power/","erc_sheet:/","outline_closed"]}, {"id":"s2","role":"worker","prompt":"Draw the rest."}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let turns = |ev: &[Value]| ev.iter().filter(|e| turn_is(e, "completed") && e["thread"] == T1).count();
    let ev = until(&hub, 0, 90, |ev| told(ev).len() == 1 && turns(ev) >= 1).await; let m = mission_in(&ev).unwrap();
    let note = told(&ev).first().cloned().cloned().unwrap_or_else(|| panic!("no round note: {:?} {m:?}", said(&ev))); let text = note["text"].as_str().unwrap();
    assert_eq!(note["msg"], format!("t:{}:mi-plan-M1-w0", thread_of(&m, "s2")));
    const FOUND: &str = "\n\nBackplane's own checks of the saved files after this round:\n- erc_sheet:/power/ (s1): FAILED. 1 finding: Pin not connected [pin_not_connected]: Symbol U1 Pin 3\n- outline_closed (s1): could not be read (the project has no saved board); nothing is assumed passed\n- erc_sheet:/ (s1): passed\nThese run again when the milestone is validated; one that fails then sends it back for fixes.\n\n";
    assert!(text.contains(FOUND), "{text}");
    let (reports, found, last) = (text.find("--- s2 ---").expect("the reports"), text.find(FOUND).unwrap(), text.find("Open issues not yet answered: none.\nNow either plan the next round (mission_round").unwrap_or_else(|| panic!("the instruction: {text}")));
    assert!(reports < found && found < last && text.ends_with("The next round would be round 2 of at most 12."), "after the reports, before the instruction, which stays the note's last word: {text}");
    // a failing check at a round's end changes nothing but the note: the milestone is still open, nothing failed, no validator ran
    assert!(done(&m, "s1") && done(&m, "s2") && !m.milestones[0].fixing && m.milestones[0].failed.is_empty() && m.milestones[0].validator.is_empty() && !m.milestones[0].closing && m.next() == crate::missions::Next::Plan("M1".into()), "{m:?}");
    assert_eq!(count(&ev, "TaskDelegated"), 2, "two tasks, no validator");
    // the commit that recorded the end of the round's last task queued no note: the round's checks were owed first. The pump ran them
    // with the lock open and queued the note with what they found
    let saves: Vec<Mission> = ev.iter().filter(|e| is(e, "SettingSet") && e["key"].as_str().is_some_and(mission::is_mission_key)).filter_map(|e| serde_json::from_str(e["value"].as_str()?).ok()).collect();
    let ended = saves.iter().find(|x| done(x, "s1") && done(x, "s2")).expect("the round's end is saved");
    assert!(ended.outbox.is_empty() && ended.round_checks() == ["s1"] && ended.waits_on_orchestrator().is_none(), "{ended:?}");
    assert!(saves.iter().any(|x| x.outbox.iter().any(|n| n.key == "plan-M1-w0")) && m.round_checks().is_empty(), "queued once the checks had run, and then no check is owed: {m:?}");
    // pumped again and ticked: the round has its note, and it is not sent a second time
    ag.mission_pump(&m.id).await; ag.mission_tick().await; tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(told(&log_from(&hub, 0).await).len(), 1, "one note for the round");
    // closed: the checks run again. The sheet KiCad faults sends the milestone back for fixes, and no validator is spent on it
    let (ok, r) = call(&ag, T1, "mission_close", json!({"milestone":"M1"})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| told(ev).len() == 2).await; let m = mission_in(&ev).unwrap();
    assert!(told(&ev).len() == 2 && told(&ev)[1]["text"].as_str().unwrap().contains("Milestone M1 failed its validation (fix round 1 of 3): erc_sheet:/power/ (s1).\n\nerc_sheet:/power/ (s1): 1 finding in KiCad's own check of the saved files.\n- Pin not connected [pin_not_connected]: Symbol U1 Pin 3\n\nPlan the fixes"), "{:?}", told(&ev));
    assert!(m.milestones[0].fixing && m.milestones[0].failed == ["erc_sheet:/power/ (s1)"] && m.milestones[0].validator.is_empty(), "{m:?}");
    assert_eq!(count(&ev, "TaskDelegated"), 2, "still no validator");
    ag.shutdown();
}

/// Backplane could not read a task's checks (KiCad gave no report; the reading of the board is not one a reader takes). Nothing is
/// assumed passed: the validator is handed each by its name, with why, and fails one by that name.
#[tokio::test(flavor = "multi_thread")] async fn a_check_that_could_not_be_read_is_the_validators_to_judge() {
    let (hub, ag, _sd) = mission_up("mi35", |w| codex_log(w)).await;
    mission::report_set(&hub, "erc", Err("kicad-cli gave no report of the schematic (is KiCad installed where the hub runs?)".into()));
    mission::report_set(&hub, "outline", Ok(json!({"face_count":1})));
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["erc_zero","validator"],"tasks":[{"id":"s1","role":"worker","prompt":"Draw the supply.","asserts":["VAL-A-001"],"checks":["erc_sheet:/power/","outline_closed"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let m = mission_when(&hub, "the milestone reaches its validator", |m| done(m, "s1") && !m.milestones[0].validator.is_empty()).await; let val = m.milestones[0].validator.clone();
    let ev = log_from(&hub, 0).await; let bv = brief_of(&ev, &val);
    assert!(bv.contains("\n\nBackplane could not read these checks itself, so nothing is assumed passed. Check each one yourself and report by its name each one that does not pass or that you could not check:\n- erc_sheet:/power/ (s1): kicad-cli gave no report of the schematic (is KiCad installed where the hub runs?)\n- outline_closed (s1): the board's outline could not be read\n(erc_sheet:<sheet>: KiCad's ERC has no error on that sheet. outline_closed: the board has one closed outline on Edge.Cuts. params_match:<script.py>: the script assigns the numbers the tasks it needs reported. parity_zero: the board matches the schematic of its own name. net:<NET>=<REF.PIN>,<REF.PIN>: those pins are on that net in the schematic. bom_complete:<field>[,<field>]: every fitted part has each named BOM field. gerbers_match:<folder>: the fab files in that folder match a fresh export of the saved board. A check's name is all of it, with the task in brackets.)\n\nThen check each of these assertions"), "{bv}");
    assert!(!bv.contains("Backplane ran these checks itself") && bv.contains("report by its name each one that does not pass: erc_zero."), "nothing passed, so nothing is said to have; the gate that could not be read is the validator's as it always was: {bv}");
    assert!(told(&ev).is_empty() && m.state == State::Running && !m.milestones[0].fixing && !m.milestones[0].passed, "{m:?}");
    // the validator fails one of them by the name it was handed
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":["outline_closed"],"notes":"The outline is open."})).await; assert!(!ok && err(&r) == "outline_closed is neither a gate nor an assertion of the contract", "{r}");
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":["outline_closed (s1)"],"notes":"The outline is open at its top left corner."})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; let m = mission_in(&ev).unwrap();
    assert!(!told(&ev).is_empty() && told(&ev)[0]["text"].as_str().unwrap().contains("Milestone M1 failed its validation (fix round 1 of 3): outline_closed (s1).\n\nThe outline is open at its top left corner.\n\nPlan the fixes"), "{:?}", told(&ev));
    assert!(m.milestones[0].fixing && m.milestones[0].failed == ["outline_closed (s1)"], "{m:?}");
    ag.shutdown();
}

/// A milestone judged by Backplane's own checks alone has no validator to hand an unread check to: the mission pauses and says which
/// check, as it does for a gate, and nothing passes. Resumed with a board whose outline is two separate shapes, the check fails and
/// the milestone goes back for fixes with what Backplane read; with one closed outline it passes, and the milestone with it.
#[tokio::test(flavor = "multi_thread")] async fn a_check_that_could_not_be_read_holds_a_milestone_that_has_no_validator() {
    let (hub, ag, _sd) = mission_up("mi36", |w| codex_log(w)).await;
    mission::report_set(&hub, "erc", Ok(erc(&[])));
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["erc_zero"],"tasks":[{"id":"a1","role":"worker","prompt":"Draw it and outline the board.","asserts":["VAL-A-001"],"checks":["outline_closed"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let m = mission_when(&hub, "the outline cannot be read: it pauses", |m| m.state == State::Paused).await;
    assert_eq!(m.why, "outline_closed (a1) of milestone M1 could not be checked: the project has no saved board"); assert!(!m.milestones[0].passed && !m.milestones[0].fixing && done(&m, "a1"), "{m:?}");
    let ev = said_when(&hub, "Mission paused: outline_closed (a1) of milestone M1 could not be checked").await; assert!(!says(&ev, "passed Backplane's own checks"), "{:?}", said(&ev));
    assert_eq!((count(&ev, "TaskDelegated"), told(&ev).len()), (1, 0), "one task, no validator, no note");
    // the board is there now, with two separate outlines: a fix round, told what Backplane read
    mission::report_set(&hub, "outline", Ok(outline(2)));
    let (ok, r) = call(&ag, T1, "mission_control", json!({"action":"resume"})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; assert!(!told(&ev).is_empty(), "{:?}", said(&ev));
    assert!(told(&ev)[0]["text"].as_str().unwrap().contains("(fix round 1 of 3): outline_closed (a1).\n\noutline_closed (a1): 1 finding in Backplane's own reading of the saved board.\n- 2 separate closed outlines, where one board shape is expected\n\nPlan the fixes"), "{:?}", told(&ev));
    mission::report_set(&hub, "outline", Ok(outline(1)));
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[{"id":"f1","role":"worker","prompt":"Join the two outlines."}]})).await; assert!(ok, "{r}");
    let ev = until(&hub, 0, 60, |ev| says(ev, "Mission complete")).await;
    assert!(says(&ev, "Mission complete") && says(&ev, "Milestone M1 passed Backplane's own checks: erc_zero, outline_closed (a1)."), "{:?}", said(&ev));
    assert_eq!((count(&ev, "TaskDelegated"), told(&ev).len()), (2, 1), "two tasks and never a validator"); ag.shutdown();
}

/// Whether the hub of a test that needs KiCad's own answer found a kicad-cli. Where there is none the test is skipped, with a printed
/// line. Where the environment says that this machine must have one (BACKPLANE_TEST_KICAD_REQUIRED is exactly `1`) the test fails
/// instead, in a plain sentence that lists every place the hub looked: there a test of KiCad never passes by not running.
async fn kicad_cli_found(hub: &Arc<Hub>, test: &str) -> bool {
    if !crate::files::kicad::ipc::runtime(hub).await.cli.is_empty() { return true }
    if std::env::var("BACKPLANE_TEST_KICAD_REQUIRED").is_ok_and(|v| v == "1") {
        let looked = crate::files::kicad::ipc::candidates(&crate::files::kicad::ipc::places(&hub.cfg.home, hub.setting("kicad.path").await));
        panic!("{test} needs a kicad-cli, and BACKPLANE_TEST_KICAD_REQUIRED=1 says this machine has one, but the hub found none. It looked for: {}", looked.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "));
    }
    eprintln!("skipping {test}: the hub found no kicad-cli on this machine (BACKPLANE_TEST_KICAD_REQUIRED=1 makes that a failure)");
    false
}

/// KiCad's own ERC of a real hierarchy, read sheet by sheet. The schematic is KiCad's `complex_hierarchy` demo as KiCad saved it
/// (test/files/fixtures/broken-toplevel: a root sheet and one file drawn twice below it), with its project file and its symbol
/// library, in the mission thread's folder. kicad-cli runs once for the gate and for every check. The sheets go by the paths KiCad's
/// report gives them; none of them has an ERC error, so each of their checks passes, and a sheet that is not in the schematic fails
/// with the sheets there are. Nothing is unknown: every check was read.
#[tokio::test(flavor = "multi_thread")] async fn kicads_own_erc_is_read_sheet_by_sheet() {
    let (hub, ag, _sd) = mission_up("mi37", |w| codex_log(w)).await;
    if !kicad_cli_found(&hub, "kicads_own_erc_is_read_sheet_by_sheet").await { ag.shutdown(); return }
    let cwd = ag.world().await.cwd(T1); assert!(!cwd.is_empty(), "the mission's thread has a project folder");
    let files: [(&str, &[u8]); 5] = [
        ("complex_hierarchy.kicad_pro", include_bytes!("../../../../../test/files/fixtures/broken-toplevel/complex_hierarchy.kicad_pro")),
        ("complex_hierarchy.kicad_sch", include_bytes!("../../../../../test/files/fixtures/broken-toplevel/complex_hierarchy.kicad_sch")),
        ("ampli_ht.kicad_sch", include_bytes!("../../../../../test/files/fixtures/broken-toplevel/ampli_ht.kicad_sch")),
        ("complex_hierarchy.kicad_sym", include_bytes!("../../../../../test/files/fixtures/broken-toplevel/complex_hierarchy.kicad_sym")),
        ("sym-lib-table", include_bytes!("../../../../../test/files/fixtures/broken-toplevel/sym-lib-table"))];
    for (name, bytes) in files { std::fs::write(Path::new(&cwd).join(name), bytes).unwrap() }
    let checks = ["erc_sheet:/", "erc_sheet:/ampli_ht_vertical/", "erc_sheet:/ampli_ht_horizontal/", "erc_sheet:/nope/"];
    let s1 = Task { id: "s1".into(), role: "worker".into(), prompt: "Draw the amplifiers.".into(), checks: checks.iter().map(|c| c.to_string()).collect(), ..Default::default() };
    let m = Mission { id: "miK".into(), thread: T1.into(), state: State::Running, milestones: vec![Milestone { id: "M1".into(), gates: vec!["erc_zero".into(), "validator".into()], tasks: vec![s1], ..Default::default() }], ..Default::default() };
    let c = ag.mission_checks(&m, &m.milestones[0].gates, &["s1".to_string()]).await;
    assert!(c.unknown.is_empty(), "KiCad's report was had and every check was read: {c:?}");
    assert_eq!(c.failed, vec![("erc_sheet:/nope/ (s1)".to_string(), vec!["sheet /nope/ is not in the schematic (KiCad's ERC lists: /, /ampli_ht_vertical/, /ampli_ht_horizontal/)".to_string()])], "{c:?}");
    assert_eq!(c.passed, ["erc_zero", "erc_sheet:/ (s1)", "erc_sheet:/ampli_ht_vertical/ (s1)", "erc_sheet:/ampli_ht_horizontal/ (s1)"], "no sheet of it has an ERC error: {c:?}");
    ag.shutdown();
}

/// A task reports a measured dimension, and a later task carries `params_match:mech/case.py`: when the saved script disagrees with the
/// measurement the milestone goes back for fixes with what differed, and no validator is started. Once the script matches, the check
/// passes and the validator is told so.
#[tokio::test(flavor = "multi_thread")] async fn a_script_that_differs_from_what_was_measured_goes_back_for_fixes() {
    let (hub, ag, sd) = mission_up("mi38", |w| codex_log(w)).await;
    let cwd = ag.world().await.cwd(T1);
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["validator"],"tasks":[
        {"id":"m1","role":"worker","prompt":"ZQWAIT Measure the board outline."},
        {"id":"c1","role":"worker","prompt":"Write the case script.","needs":["m1"],"asserts":["VAL-A-001"],"checks":["params_match:mech/case.py"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let m = mission_when(&hub, "m1 is running", |m| m.task("m1").is_some_and(|t| t.state == TaskState::Running)).await;
    let m1_th = thread_of(&m, "m1");
    let (ok, r) = call(&ag, &m1_th, "mission_report", json!({"summary":"Measured the outline.","checks":[{"name":"outline","result":"pass","evidence":"30.0 mm"}],"values":{"outline_h_mm":"30.0"}})).await;
    assert!(ok, "{r}");
    std::fs::create_dir_all(Path::new(&cwd).join("mech")).unwrap();
    std::fs::write(Path::new(&cwd).join("mech/case.py"), "outline_h_mm = 31.0\n").unwrap();
    std::fs::write(sd.join("go"), "").unwrap();
    let ev = until(&hub, 0, 90, |ev| !told(ev).is_empty()).await; let m = mission_in(&ev).unwrap();
    let text = told(&ev)[0]["text"].as_str().unwrap();
    assert!(text.contains("(fix round 1 of 3): params_match:mech/case.py (c1).\n\nparams_match:mech/case.py (c1): 1 finding in Backplane's own reading of the saved script.\n- outline_h_mm: the script has 31.0, the measurer (m1) reported 30.0\n\nPlan the fixes"), "{text}");
    assert!(m.milestones[0].fixing && m.milestones[0].failed == ["params_match:mech/case.py (c1)"] && m.milestones[0].validator.is_empty(), "{m:?}");
    assert_eq!(count(&ev, "TaskDelegated"), 2, "m1 and c1 only: no validator started");
    // fix the script: validation passes params_match and tells the validator
    std::fs::write(Path::new(&cwd).join("mech/case.py"), "outline_h_mm = 30.0\n").unwrap();
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[{"id":"f1","role":"worker","prompt":"Fix the height constant."}]})).await; assert!(ok, "{r}");
    let m = mission_when(&hub, "validator starts after script fix", |m| done(m, "f1") && !m.milestones[0].validator.is_empty()).await;
    let bv = brief_of(&log_from(&hub, 0).await, &m.milestones[0].validator);
    assert!(bv.contains("they pass: params_match:mech/case.py (c1). Do not run them again."), "{bv}");
    ag.shutdown();
}

/// A board with a schematic-parity warning passes `drc_zero` (which reads errors only) while failing `parity_zero` (every non-excluded
/// parity finding counts), sending the milestone back for fixes without spending a validator.
#[tokio::test(flavor = "multi_thread")] async fn a_board_that_differs_from_its_schematic_goes_back_for_fixes_and_spends_no_validator() {
    let (hub, ag, _sd) = mission_up("mi39", |w| codex_log(w)).await;
    mission::report_set(&hub, "parity", Ok(json!({"schematic":"b.kicad_sch"})));
    mission::report_set(&hub, "erc", Ok(erc(&[])));
    mission::report_set(&hub, "drc", Ok(json!({"violations":[],"unconnected_items":[],"ignored_checks":[],
        "schematic_parity":[{"type":"missing_footprint","severity":"warning","description":"Missing footprint R1 (1.5K)","items":[]}]})));
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["drc_zero","validator"],"tasks":[{"id":"l1","role":"worker","prompt":"Update PCB.","asserts":["VAL-A-001"],"checks":["parity_zero"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; let m = mission_in(&ev).unwrap();
    let text = told(&ev)[0]["text"].as_str().unwrap();
    assert!(text.contains("(fix round 1 of 3): parity_zero (l1).\n\nparity_zero (l1): 1 finding in KiCad's own check of the saved files.\n- Missing footprint R1 (1.5K) [missing_footprint]\n\nPlan the fixes"), "{text}");
    assert!(!text.contains("drc_zero"), "drc_zero passed: {text}");
    assert!(m.milestones[0].fixing && m.milestones[0].failed == ["parity_zero (l1)"] && m.milestones[0].validator.is_empty(), "{m:?}");
    assert_eq!(count(&ev, "TaskDelegated"), 1, "no validator started");
    ag.shutdown();
}

/// When the board has no schematic of its own name beside it, an empty `schematic_parity` list in the DRC report is not believed:
/// `parity_zero` is handed to the validator as unread and is never listed among passed checks.
#[tokio::test(flavor = "multi_thread")] async fn parity_is_not_believed_when_no_schematic_is_beside_the_board() {
    let (hub, ag, _sd) = mission_up("mi40", |w| codex_log(w)).await;
    mission::report_set(&hub, "parity", Err("the board has no schematic of its own name beside it (b.kicad_sch): KiCad compares a board only with that one".into()));
    mission::report_set(&hub, "drc", Ok(drc(0)));
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["drc_zero","validator"],"tasks":[{"id":"l1","role":"worker","prompt":"Lay out board.","asserts":["VAL-A-001"],"checks":["parity_zero"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let m = mission_when(&hub, "validator starts with unread parity", |m| done(m, "l1") && !m.milestones[0].validator.is_empty()).await;
    let bv = brief_of(&log_from(&hub, 0).await, &m.milestones[0].validator);
    assert!(bv.contains("they pass: drc_zero. Do not run them again."), "drc_zero passed, parity_zero did not: {bv}");
    assert!(bv.contains("- parity_zero (l1): the board has no schematic of its own name beside it (b.kicad_sch): KiCad compares a board only with that one"), "{bv}");
    ag.shutdown();
}

/// An unapproved mission that pinned its orchestrator thread can be abandoned by the person: it ends as Stopped, clears the
/// orchestrator's pin, closes any open approval ask, and frees the thread to create a new mission.
#[tokio::test(flavor = "multi_thread")] async fn an_unapproved_mission_with_a_pinned_orchestrator_can_be_abandoned() {
    let (hub, ag, _sd) = mission_up("mi41", |w| codex_log(w)).await;
    let (ok, c) = call(&ag, T1, "mission_create", json!({"brief":"Unapproved board.","roles":{"orchestrator":{"provider":"codex"},"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}})).await;
    assert!(ok, "{c}");
    let id = c["missionId"].as_str().unwrap().to_string();
    let pin = crate::missions::pin_key(T1);
    assert_eq!(setting(&log_from(&hub, 0).await, &pin), "1", "orchestrator thread pinned at create");
    let (ok, r) = call(&ag, T1, "mission_contract", json!({"markdown":"- VAL-A-001: check."})).await; assert!(ok, "{r}");
    let (ok, r) = call(&ag, T1, "mission_plan", json!({"milestones":[{"id":"M1","gates":["validator"],"tasks":[{"id":"w1","role":"worker","prompt":"Work.","asserts":["VAL-A-001"]}]}]})).await; assert!(ok, "{r}");
    assert_eq!(open_approval(&hub).await.len(), 1, "approval ask is open");
    assert_eq!(person(&hub, "abandon", &id).await["ok"], true);
    let ev = log_from(&hub, 0).await; let m = mission_in(&ev).unwrap();
    assert_eq!((m.state, m.why.as_str()), (State::Stopped, "abandoned by you"));
    assert_eq!(setting(&ev, &pin), "", "abandoning clears the orchestrator's pin");
    assert!(open_approval(&hub).await.is_empty(), "open approval ask is closed");
    assert!(says(&ev, "Mission abandoned by you before it started"), "{:?}", said(&ev));
    // the thread can now start a fresh mission
    let (ok, c2) = call(&ag, T1, "mission_create", json!({"brief":"Fresh board.","roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}})).await;
    assert!(ok, "new mission allowed after abandon: {c2}");
    ag.shutdown();
}

/// Real-KiCad parity check on the tracked `ecc83-pp` board + schematic pair: KiCad emits `footprint_symbol_mismatch` warnings that
/// fail `parity_zero`. Deleting the sibling schematic turns the check into unread with the ground-check reason rather than a pass.
#[tokio::test(flavor = "multi_thread")] async fn kicads_own_parity_is_read_from_the_saved_pair() {
    let (hub, ag, _sd) = mission_up("mi42", |w| codex_log(w)).await;
    if !kicad_cli_found(&hub, "kicads_own_parity_is_read_from_the_saved_pair").await { ag.shutdown(); return }
    let cwd = ag.world().await.cwd(T1); assert!(!cwd.is_empty());
    let pcb_path = Path::new(&cwd).join("ecc83-pp.kicad_pcb");
    let sch_path = Path::new(&cwd).join("ecc83-pp.kicad_sch");
    std::fs::write(&pcb_path, include_bytes!("../../../../../test/files/fixtures/plot/ecc83-pp.kicad_pcb")).unwrap();
    std::fs::write(&sch_path, include_bytes!("../../../../../test/files/fixtures/plot/ecc83-pp.kicad_sch")).unwrap();
    let t1 = Task { id: "t1".into(), role: "worker".into(), prompt: "Layout.".into(), checks: vec!["parity_zero".into()], ..Default::default() };
    let m = Mission { id: "miP".into(), thread: T1.into(), state: State::Running, milestones: vec![Milestone { id: "M1".into(), gates: vec!["validator".into()], tasks: vec![t1], ..Default::default() }], ..Default::default() };
    let c = ag.mission_checks(&m, &[], &["t1".to_string()]).await;
    assert!(c.unknown.is_empty() && c.passed.is_empty() && c.failed.len() == 1 && c.failed[0].0 == "parity_zero (t1)", "{c:?}");
    assert!(!c.failed[0].1.is_empty() && c.failed[0].1.iter().all(|l| l.contains("[footprint_symbol_mismatch]")), "{c:?}");
    // remove the sibling schematic: parity_zero must become unknown, never passed
    std::fs::remove_file(&sch_path).unwrap();
    let c2 = ag.mission_checks(&m, &[], &["t1".to_string()]).await;
    assert!(c2.passed.is_empty() && c2.failed.is_empty() && c2.unknown.len() == 1 && c2.unknown[0].0 == "parity_zero (t1)", "{c2:?}");
    assert!(c2.unknown[0].1.contains("no schematic of its own name beside it"), "{c2:?}");
    ag.shutdown();
}

/// A pin on the wrong net fails `net:<NET>=<PINS>` and sends the milestone back for fixes without starting a validator.
/// Because the check name itself holds a comma, failing alongside another check joins the failed list with semicolons.
#[tokio::test(flavor = "multi_thread")] async fn a_pin_on_the_wrong_net_goes_back_for_fixes_and_spends_no_validator() {
    let (hub, ag, _sd) = mission_up("mi43", |w| codex_log(w)).await;
    mission::report_set(&hub, "erc", Ok(erc(&["Pin not connected"])));
    mission::report_set(&hub, "netlist", Ok(json!({"C1":{"1":"/rect_out","2":"GND"},"R2":{"1":"/rect_out","2":"unconnected-(R2-Pad2)"}})));
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["erc_zero","validator"],"tasks":[{"id":"w1","role":"worker","prompt":"Wire GND.","asserts":["VAL-A-001"],"checks":["net:GND=C1.2,R2.2"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; let m = mission_in(&ev).unwrap();
    let text = told(&ev)[0]["text"].as_str().unwrap();
    assert!(text.contains("(fix round 1 of 3): erc_zero; net:GND=C1.2,R2.2 (w1)."), "semicolon-separated when a name holds a comma: {text}");
    assert!(text.contains("net:GND=C1.2,R2.2 (w1): 1 finding in KiCad's own netlist of the saved schematic.\n- R2.2 is not connected to anything (unconnected-(R2-Pad2)), not on GND"), "{text}");
    assert!(m.milestones[0].fixing && m.milestones[0].validator.is_empty(), "{m:?}");
    assert_eq!(count(&ev, "TaskDelegated"), 1, "no validator started");
    ag.shutdown();
}

/// A fitted part missing its MPN fails `bom_complete:MPN` and sends the milestone back for fixes without spending a validator.
#[tokio::test(flavor = "multi_thread")] async fn a_part_without_its_part_number_goes_back_for_fixes_and_spends_no_validator() {
    let (hub, ag, _sd) = mission_up("mi44", |w| codex_log(w)).await;
    mission::report_set(&hub, "bom", Ok(json!({"parts":[
        {"ref":"R1","dnp":false,"fields":{"mpn":"RC0603FR-0710KL","value":"10k"}},
        {"ref":"R3","dnp":false,"fields":{"value":"4k7"}}]})));
    let ask = planned(&hub, &ag, json!([{"id":"M1","gates":["validator"],"tasks":[{"id":"b1","role":"worker","prompt":"Fill BOM fields.","asserts":["VAL-A-001"],"checks":["bom_complete:MPN"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; let m = mission_in(&ev).unwrap();
    let text = told(&ev)[0]["text"].as_str().unwrap();
    assert!(text.contains("(fix round 1 of 3): bom_complete:MPN (b1).\n\nbom_complete:MPN (b1): 1 finding in Backplane's own reading of the saved schematic.\n- R3: no value in field MPN\n\nPlan the fixes"), "{text}");
    assert!(m.milestones[0].fixing && m.milestones[0].failed == ["bom_complete:MPN (b1)"] && m.milestones[0].validator.is_empty(), "{m:?}");
    assert_eq!(count(&ev, "TaskDelegated"), 1, "no validator started");
    ag.shutdown();
}

/// Real-KiCad netlist check on the tracked `rectifier.kicad_sch`: proves `net:GND=C1.2,R2.2,V1.2` and `net:rect_out=C1.1,D1.1,R2.1`
/// pass from KiCad's own XML export while a nonexistent net fails cleanly.
#[tokio::test(flavor = "multi_thread")] async fn kicads_own_netlist_proves_a_net() {
    let (hub, ag, _sd) = mission_up("mi45", |w| codex_log(w)).await;
    if !kicad_cli_found(&hub, "kicads_own_netlist_proves_a_net").await { ag.shutdown(); return }
    let cwd = ag.world().await.cwd(T1); assert!(!cwd.is_empty());
    std::fs::write(Path::new(&cwd).join("rectifier.kicad_sch"), include_bytes!("../../../../../test/files/fixtures/plot/rectifier.kicad_sch")).unwrap();
    let checks = ["net:GND=C1.2,R2.2,V1.2", "net:rect_out=C1.1,D1.1,R2.1", "net:VBUS=C1.1"];
    let w1 = Task { id: "w1".into(), role: "worker".into(), prompt: "Wire.".into(), checks: checks.iter().map(|c| c.to_string()).collect(), ..Default::default() };
    let m = Mission { id: "miN".into(), thread: T1.into(), state: State::Running, milestones: vec![Milestone { id: "M1".into(), gates: vec!["validator".into()], tasks: vec![w1], ..Default::default() }], ..Default::default() };
    let c = ag.mission_checks(&m, &[], &["w1".to_string()]).await;
    assert!(c.unknown.is_empty(), "netlist export succeeded: {c:?}");
    assert_eq!(c.passed, ["net:GND=C1.2,R2.2,V1.2 (w1)", "net:rect_out=C1.1,D1.1,R2.1 (w1)"], "{c:?}");
    assert_eq!(c.failed.len(), 1, "{c:?}");
    assert_eq!(c.failed[0].0, "net:VBUS=C1.1 (w1)");
    assert!(c.failed[0].1.first().is_some_and(|l| l == "the schematic has no net named VBUS"), "{c:?}");
    ag.shutdown();
}

/// Stale Gerbers fail `gerbers_match:mfg/gerbers` and send the milestone back for fixes without starting a validator.
/// If the board changes mid-check (`Err`), the check is handed to the validator as unread rather than passing.
#[tokio::test(flavor = "multi_thread")] async fn fab_files_that_are_not_the_saved_board_go_back_for_fixes_and_spends_no_validator() {
    let (hub, ag, _sd) = mission_up("mi46", |w| codex_log(w)).await;
    let row = |name: &str, func: &str, draw: &str| json!({"name":name,"function":func,"format":"%FSLAX46Y46*%","writer":"KiCad,Pcbnew,10.99","drawing":draw,"lines":10});
    mission::report_set(&hub, "gerbers:mfg/gerbers", Ok(json!({
        "folder":"mfg/gerbers",
        "kept":[row("top.gtl","Copper,L1,Top","aaaa"), row("bot.gbl","Copper,L2,Bot","1111")],
        "fresh":[row("top.gtl","Copper,L1,Top","aaaa"), row("bot.gbl","Copper,L2,Bot","2222")],
        "holes":{"files":["b.drl"],"kept":5,"fresh":5,"missing_n":0,"missing":[],"extra_n":0,"extra":[]}
    })));
    let ask = planned(&hub, &ag, json!([{"id":"M1","stage":"manufacturing","gates":["validator"],"tasks":[{"id":"g1","role":"worker","prompt":"Export fab files.","asserts":["VAL-A-001"],"checks":["gerbers_match:./mfg/gerbers/"]}]}])).await;
    ag.answer(&ask, APPROVE_YES).await.unwrap();
    let ev = until(&hub, 0, 60, |ev| !told(ev).is_empty()).await; let m = mission_in(&ev).unwrap();
    let text = told(&ev)[0]["text"].as_str().unwrap();
    assert!(text.contains("(fix round 1 of 3): gerbers_match:mfg/gerbers (g1).\n\ngerbers_match:mfg/gerbers (g1): 1 finding in a fresh export of the saved board.\n- Copper,L2,Bot (bot.gbl): not what the saved board plots now\n\nPlan the fixes"), "{text}");
    assert!(m.milestones[0].fixing && m.milestones[0].validator.is_empty(), "{m:?}");
    assert_eq!(count(&ev, "TaskDelegated"), 1, "no validator started");
    // board saved mid-check: unread, handed to validator
    mission::report_set(&hub, "gerbers:mfg/gerbers", Err("the board was saved while it was being checked".into()));
    let (ok, r) = call(&ag, T1, "mission_fix", json!({"milestone":"M1","tasks":[{"id":"f1","role":"worker","prompt":"Re-export."}]})).await; assert!(ok, "{r}");
    let m = mission_when(&hub, "validator starts with unread gerbers", |m| done(m, "f1") && !m.milestones[0].validator.is_empty()).await;
    let bv = brief_of(&log_from(&hub, 0).await, &m.milestones[0].validator);
    assert!(bv.contains("- gerbers_match:mfg/gerbers (g1): the board was saved while it was being checked"), "{bv}");
    ag.shutdown();
}

/// Real-KiCad Gerber + drill export check on tracked `ecc83-pp.kicad_pcb`: a fresh export matches itself cleanly, and deleting the
/// bottom copper layer causes `gerbers_match:mfg/gerbers` to report the exact missing layer.
#[tokio::test(flavor = "multi_thread")] async fn a_fresh_export_of_the_saved_board_matches_itself() {
    let (hub, ag, _sd) = mission_up("mi47", |w| codex_log(w)).await;
    if !kicad_cli_found(&hub, "a_fresh_export_of_the_saved_board_matches_itself").await { ag.shutdown(); return }
    let cwd = ag.world().await.cwd(T1); assert!(!cwd.is_empty());
    let pcb_path = Path::new(&cwd).join("ecc83-pp.kicad_pcb");
    std::fs::write(&pcb_path, include_bytes!("../../../../../test/files/fixtures/plot/ecc83-pp.kicad_pcb")).unwrap();
    let out_dir = Path::new(&cwd).join("mfg/gerbers");
    crate::files::kicad::checkrun::fab_export(&hub, pcb_path.to_str().unwrap(), &out_dir, false).await.unwrap();
    let g1 = Task { id: "g1".into(), role: "worker".into(), prompt: "Export.".into(), checks: vec!["gerbers_match:mfg/gerbers".into()], ..Default::default() };
    let m = Mission { id: "miG".into(), thread: T1.into(), state: State::Running, milestones: vec![Milestone { id: "M1".into(), gates: vec!["validator".into()], tasks: vec![g1], ..Default::default() }], ..Default::default() };
    let c = ag.mission_checks(&m, &[], &["g1".to_string()]).await;
    assert!(c.unknown.is_empty() && c.failed.is_empty() && c.passed == ["gerbers_match:mfg/gerbers (g1)"], "{c:?}");
    let bot = std::fs::read_dir(&out_dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "gbl")).expect("bottom copper file exported");
    std::fs::remove_file(&bot).unwrap();
    let c2 = ag.mission_checks(&m, &[], &["g1".to_string()]).await;
    assert!(c2.unknown.is_empty() && c2.passed.is_empty() && c2.failed.len() == 1, "{c2:?}");
    assert!(c2.failed[0].1.iter().any(|l| l == "Copper,L2,Bot: no file in mfg/gerbers is this layer"), "{c2:?}");
    ag.shutdown();
}

/// Cross-mission spend rollup (`mission.spend` RPC) aggregates spend across completed and active missions, breaking down by CLI
/// harness, role, provider, today, and last 7 days, with no thread argument required.
#[tokio::test(flavor = "multi_thread")] async fn mission_spend_rollup_counts_harnesses_and_multiple_missions() {
    let (hub, ag, sd) = mission_up("mi48", |w| codex_log(w)).await;
    // Mission 1: runs and completes with $2.00 worker spend
    let (m1, val1) = at_validator(&hub, &ag).await;
    let w1 = thread_of(&m1, "w1");
    hub.commit(&usage_ev(&w1, "m1-w1", 2_000_000_000)).await.unwrap();
    let (ok, r) = call(&ag, &val1, "mission_verdict", json!({"failed":[]})).await; assert!(ok, "{r}");
    let _ = said_when(&hub, "Mission complete").await;
    std::fs::write(sd.join("release"), "").unwrap();
    let _ = until(&hub, 0, 60, |ev| count(ev, "TaskDelivered") == 2).await;
    let _ = std::fs::remove_file(sd.join("release"));
    // Mission 2: starts on the same orchestrator thread and is active with $3.00 worker spend
    let ask2 = scoped(&hub, &ag, json!({"budget_usd": 20}), json!([{"id":"w2","role":"worker","prompt":"ZQWAIT second mission.","asserts":["VAL-A-001"]}])).await;
    ag.answer(&ask2, APPROVE_YES).await.unwrap();
    let m2 = mission_when(&hub, "second mission task running", |m| m.id != m1.id && m.task("w2").is_some_and(|t| t.state == TaskState::Running)).await;
    let w2 = thread_of(&m2, "w2");
    hub.commit(&usage_ev(&w2, "m2-w2", 3_000_000_000)).await.unwrap();
    ag.mission_tick().await;
    let r = rpc(&hub, "mission.spend", json!({})).await;
    assert_eq!(r["ok"], true, "mission.spend needs no thread argument: {r}");
    let res = &r["result"];
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    assert_eq!((res["missions"].as_u64(), res["active"].as_u64()), (Some(2), Some(1)), "{res}");
    assert!(n(&res["totalNano"]) >= 5_000_000_000 && n(&res["todayNano"]) >= 5_000_000_000 && n(&res["weekNano"]) >= 5_000_000_000, "{res}");
    assert!(n(&res["byHarness"]["codex"]["nano"]) >= 5_000_000_000, "byHarness aggregates CLI spend across missions: {res}");
    assert!(n(&res["byRole"]["worker"]["threads"]) >= 2, "{res}");
    let items = res["items"].as_array().expect("items list");
    assert_eq!(items.len(), 2, "{res}");
    assert_eq!(items[0]["id"].as_str(), Some(m2.id.as_str()), "highest-spend mission sorts first: {res}");
    assert_eq!(items[1]["id"].as_str(), Some(m1.id.as_str()), "{res}");
    std::fs::write(sd.join("go"), "").unwrap(); ag.shutdown();
}

/// Mission Mode is off by default on normal threads so single-agent workflows stay clean:
/// - Default thread: zero `mission_*` tools in `tools/list`, and `mission_create` is refused with an opt-in hint.
/// - Per-thread `/mission` (`thread.mission`): enables orchestrator tools on that thread (excluding `mission_report` / `mission_verdict`).
/// - Active child threads: worker sees only `mission_report` + `mission_status`; validator sees only `mission_verdict` + `mission_status`.
/// - Turning `/mission off` is refused while a mission is active, succeeds once done, and hides `mission_*` tools again.
/// - Global `missions.enabled = "on"` exposes orchestrator tools on normal threads without `/mission`.
#[tokio::test(flavor = "multi_thread")] async fn mission_mode_is_opt_in_by_default_and_scoped_by_role() {
    let mut sd = dir("mi49-bin"); mission_standin(&sd);
    let (hub, ag, h, w) = start("mi49", |w| codex_log(w), |_| Cli::standin(&sd)).await; sd.keep(h); sd.keep(w);
    let listed = |th: &str| {
        let ag = ag.clone(); let th = th.to_string();
        async move {
            let (_, l) = rpc_mcp(&ag, &th, "", "tools/list", json!({})).await;
            let mut names: Vec<String> = l["result"]["tools"].as_array().unwrap().iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .filter(|n| n.starts_with("mission_"))
                .collect();
            names.sort(); names
        }
    };
    // 1. Default normal thread: zero mission_* tools and mission_create refused
    assert!(listed(T1).await.is_empty(), "normal threads hide all mission_* tools by default");
    let (ok, r) = call(&ag, T1, "mission_create", json!({"brief":"Board","roles":{"worker":{"provider":"codex"},"validator":{"provider":"codex","read_only":true}}})).await;
    assert!(!ok && err(&r).contains("/mission") && err(&r).contains("Settings > Agents"), "refused cleanly with opt-in hint: {r}");

    // 2. Opt in via thread.mission RPC (/mission)
    let r = rpc(&hub, "thread.mission", json!({"thread": T1, "on": true, "text": ""})).await;
    assert_eq!(r["ok"], true, "{r}");
    let orch = listed(T1).await;
    assert!(orch.contains(&"mission_create".to_string()) && orch.contains(&"mission_plan".to_string()) && !orch.contains(&"mission_report".to_string()) && !orch.contains(&"mission_verdict".to_string()), "orchestrator tools only: {orch:?}");

    // 3. Run a mission to validator: verify worker & validator tool scoping, and refusal of /mission off while active
    let (m, val) = at_validator(&hub, &ag).await;
    let w1 = thread_of(&m, "w1");
    assert_eq!(listed(&w1).await, vec!["mission_report", "mission_status"]);
    assert_eq!(listed(&val).await, vec!["mission_status", "mission_verdict"]);
    let off_busy = rpc(&hub, "thread.mission", json!({"thread": T1, "on": false})).await;
    assert_eq!(off_busy["ok"], false, "cannot turn Mission Mode off while mission is active: {off_busy}");

    // 4. Finish mission, then turn /mission off -> mission_* tools disappear again
    let (ok, r) = call(&ag, &val, "mission_verdict", json!({"failed":[]})).await; assert!(ok, "{r}");
    let _ = said_when(&hub, "Mission complete").await;
    std::fs::write(sd.join("release"), "").unwrap();
    let _ = until(&hub, 0, 60, |ev| count(ev, "TaskDelivered") == 2).await;
    let off_ok = rpc(&hub, "thread.mission", json!({"thread": T1, "on": false})).await;
    assert_eq!(off_ok["ok"], true, "{off_ok}");
    assert!(listed(T1).await.is_empty(), "mission_* tools hidden again after /mission off");

    // 5. Global Settings > Agents toggle (missions.enabled = "on") exposes orchestrator tools without /mission
    hub.commit(&json!({"$":"SettingSet","key":crate::missions::MODE_SETTING,"value":"on","at":now_s()})).await.unwrap();
    let global_on = listed(T1).await;
    assert!(global_on.contains(&"mission_create".to_string()) && !global_on.contains(&"mission_report".to_string()), "{global_on:?}");
    ag.shutdown();
}
