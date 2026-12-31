//! What a thread owns ends with it: Delete and Archive stop its commands as Settle does, also when the hub ends in between; nothing else is touched.
use super::*;

const CHILD: &str = "t1700001001-1";
const OTHER: &str = "t1700009001-1";
/// Another project, with a thread of its own.
fn other(work: &Path) -> String {
    let root = serde_json::to_string(&work.join("other").to_string_lossy()).unwrap(); let _ = std::fs::create_dir_all(work.join("other"));
    format!("{{\"$\":\"ProjectCreated\",\"id\":\"p2\",\"title\":\"other\",\"root\":{root},\"at\":1700000000}}\n{{\"$\":\"ThreadCreated\",\"id\":\"{OTHER}\",\"project\":\"p2\",\"title\":\"Other\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700009001}}\n")
}
/// A command the person started in a terminal: no thread's.
struct Mine(std::process::Child);
impl Mine { fn new() -> Mine { Mine(std::process::Command::new("sleep").arg("120").spawn().unwrap()) } fn runs(&mut self) -> bool { self.0.try_wait().unwrap().is_none() } }
impl Drop for Mine { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
async fn ident(ag: &Arc<Agents>, th: &str, id: &str) -> String { let r = ag.rows_of(th).await; bg::field(r.iter().find(|l| bg::field(l, 0) == id).unwrap_or_else(|| panic!("{id}: {r:?}")), 7) }
/// A command of `th` that runs for long: its id and its process.
async fn runs(ag: &Arc<Agents>, th: &str, limit: u64) -> (String, String) {
    let (ok, r) = ag.tool_work_run(th, &json!({"command":"sleep 120","note":"long","timeoutSec":limit})).await; assert!(ok, "{r}"); let id = r["id"].as_str().unwrap().to_string();
    let end = Instant::now() + Duration::from_secs(20); loop { let i = ident(ag, th, &id).await; if work::ident_alive(&i) { return (id, i) } assert!(Instant::now() < end, "it runs: {i}"); tokio::time::sleep(Duration::from_millis(50)).await }
}
async fn gone(ident: &str, what: &str) { let end = Instant::now() + Duration::from_secs(20); while work::ident_alive(ident) { assert!(Instant::now() < end, "still runs: {what}"); tokio::time::sleep(Duration::from_millis(50)).await } }
async fn no_rows(ag: &Arc<Agents>, th: &str) { let end = Instant::now() + Duration::from_secs(20); loop { let r = ag.rows_of(th).await; if r.is_empty() { return } assert!(Instant::now() < end, "rows are left: {r:?}"); tokio::time::sleep(Duration::from_millis(50)).await } }
fn turns(ev: &[Value], th: &str) -> usize { ev.iter().filter(|e| turn_is(e, "running") && e["thread"] == th).count() }

#[tokio::test(flavor = "multi_thread")] async fn delete_and_archive_end_the_threads_commands_and_nothing_elses() {
    for how in ["thread.delete", "thread.archive"] {
        let sd = dir("oe-bin"); perf_standin(&sd, 60);
        let (hub, ag, _h, _w) = start("oe", |w| base_log(w, 2, &other(w)), |_| Cli::standin(&sd)).await;
        crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone()) as Arc<dyn crate::commands::seam::Seam>)); let mut mine = Mine::new();
        rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqlong"})).await;
        until(&hub, 0, 60, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant")).await;
        let (_, own) = runs(&ag, T1, 0).await; let (late_id, late) = runs(&ag, T1, 1).await; let (_, elses) = runs(&ag, OTHER, 0).await;
        until(&hub, 0, 20, |ev| ev.iter().any(|e| is(e, "WorkSet") && e["rows"].as_str().unwrap_or("").contains(&format!("{late_id}\t{}unknown", bg::ENDED)))).await; // past its limit, it still runs
        assert!(work::ident_alive(&late)); assert!(ag.tool_lock_acquire(T1, &json!({"name":"bench"})).await.0);
        // a thread it launched, with a turn of its own
        let (ok, l) = ag.tool_launch(T1, &json!({"prompt":"zqlong child"})).await; assert!(ok, "{l}"); let kid = l["threadId"].as_str().or(l["childThreadId"].as_str()).unwrap().to_string();
        let end = Instant::now() + Duration::from_secs(20); while !ag.world().await.running(&kid) { assert!(Instant::now() < end, "the launched thread runs"); tokio::time::sleep(Duration::from_millis(50)).await }
        let from = len(&hub).await; assert_eq!(rpc(&hub, how, json!({"thread":T1})).await["ok"], true, "{how}");
        gone(&own, how).await; gone(&late, how).await; no_rows(&ag, T1).await;
        assert!(!ag.world().await.running(T1), "{how}: its turn is over"); assert!(ag.lock_parties("bench").await.0.is_empty(), "{how}: its lock is free");
        tokio::time::sleep(Duration::from_secs(1)).await; let ev = log_from(&hub, from).await; assert_eq!(turns(&ev, T1), 0, "{how}: nothing starts it again: {ev:?}");
        assert!(work::ident_alive(&elses) && mine.runs(), "{how}: another thread's command and the person's own go on"); assert_eq!(ag.rows_of(OTHER).await.len(), 1);
        assert_eq!(ag.world().await.running(&kid), how == "thread.delete", "{how}: a thread it launched goes on after Delete and stops with Settle");
        if how == "thread.delete" { // the Stop comes first, with what the agent had written by then; once it is deleted, no message and no turn follows (the list of its commands empties, a snapshot under way may end)
            let gone = ev.iter().position(|e| is(e, "ThreadDeleted")).expect("deleted"); assert!(!ev[gone + 1..].iter().any(|e| e["thread"] == T1 && ["MessagePosted", "MessageFrom", "TurnQueued", "TurnChanged"].iter().any(|k| is(e, k))), "a deleted thread is told nothing: {ev:?}"); assert_eq!(rpc(&hub, how, json!({"thread":T1})).await["ok"], true, "again: nothing is left to do") }
        let _ = rpc(&hub, "thread.settle", json!({"thread":OTHER})).await; gone(&elses, "the clean-up").await; ag.shutdown();
    }
}

/// The log of a hub that ended right after it logged the delete: the command still runs, the task it gave away was at work.
#[tokio::test(flavor = "multi_thread")] async fn a_hub_that_ended_in_the_middle_of_a_delete_finishes_it_at_the_next_start() {
    interrupted_retirement(false).await;
}
#[tokio::test(flavor = "multi_thread")] async fn a_cut_archive_cancels_its_command_and_task_but_an_automatic_settle_does_not() {
    interrupted_retirement(true).await;
}
async fn interrupted_retirement(archive: bool) {
    let mut sd = dir("oe2-bin"); perf_standin(&sd, 1); let home = dir("oe2-home"); let wk = dir("oe2-work"); let mut mine = Mine::new();
    let (own, _a) = work_over::left(&home, "w-own", "sleep 120", None); let (elses, _b) = work_over::left(&home, "w-else", "sleep 120", None);
    let r = |id: &str, ident: &str| [work::row(id, "watching", &format!("job {id}"), "run", "make", ident, 0)];
    let log = base_log(&wk, 2, &other(&wk)) + &rows_ev(T1, &r("w-own", &own)) + &rows_ev(OTHER, &r("w-else", &elses))
        + &[json!({"$":"TaskDelegated","task":"k1","parent":T1,"child":CHILD,"depth":1,"provider":"claude","model":"","at":1700000050}), json!({"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":1700000050}),
            json!({"$":"MessagePosted","thread":CHILD,"msg":"m1","role":"user","text":"zq the task","at":1700000051}), json!({"$":"TurnChanged","thread":CHILD,"state":"running","at":1700000051}), json!({"$":"SessionSet","id":CHILD,"session":"s-1","at":1700000051}),
            json!({"$":"ThreadSettled","id":OTHER,"manual":false,"at":1700000052}),
            if archive { json!({"$":"ThreadSettled","id":T1,"manual":true,"at":1700000060}) }
            else { json!({"$":"ThreadDeleted","id":T1,"at":1700000060}) }].iter().map(|e| format!("{e}\n")).collect::<String>();
    let from = log.lines().count(); std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap();
    gone(&own, "the retired thread's command").await; no_rows(&ag, T1).await; tokio::time::sleep(Duration::from_secs(2)).await;
    let ev = log_from(&hub, from).await; assert_eq!((turns(&ev, T1), turns(&ev, CHILD)), (0, 0), "nothing of it carries on: {ev:?}");
    assert!(ev.iter().any(|e| is(e, "TaskStateSet") && e["task"] == "k1" && e["state"] == "cancelled"));
    if !archive { assert!(!ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1)); }
    assert!(work::ident_alive(&elses) && mine.runs()); assert_eq!(ag.rows_of(OTHER).await.len(), 1);
    let _ = ag.tool_work_cancel(OTHER, &json!({"id":"w-else"})).await; gone(&elses, "the clean-up").await; ag.shutdown(); sd.keep(home); sd.keep(wk);
}

// ---- Remove project ----
/// A hub on `log`, with the commands and the bots of the running hub.
async fn up(home: &Path, sd: &Path) -> (Arc<Hub>, Arc<Agents>, Arc<crate::bots::Bots>) {
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(sd)).await.unwrap();
    let bots = crate::bots::Bots::start_with(hub.clone(), Arc::new(ag.clone())).await; ag.set_mailroom(Arc::new(crate::bots::mail::funnel::Room(Arc::downgrade(&bots))));
    crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone()) as Arc<dyn crate::commands::seam::Seam>)); (hub, ag, bots)
}
fn swarm_ev() -> String { format!("{}\n", json!({"$":"RoomSet","id":"r1","name":"race","members":format!("thread:{CHILD}"),"ephemeral":false,"closed":false,"kind":"swarm","project":"p1","goal":"g","by":"","state":"","reason":"","at":1700000003})) }

#[tokio::test(flavor = "multi_thread")] async fn removing_a_project_stops_its_agents_their_work_and_its_swarms_and_nothing_goes_on_after_a_restart() {
    let mut sd = dir("oe3-bin"); perf_standin(&sd, 60); let home = dir("oe3-home"); let wk = dir("oe3-work"); let mut mine = Mine::new(); let file = wk.join("kept.txt"); std::fs::write(&file, "mine").unwrap();
    std::fs::write(home.join("events.jsonl"), base_log(&wk, 2, &other(&wk)) + &swarm_ev()).unwrap(); let (hub, ag, bots) = up(&home, &sd).await;
    for th in [T1, CHILD, OTHER] { assert_eq!(rpc(&hub, "turn.start", json!({"thread":th,"text":"zqlong"})).await["ok"], true) }
    until(&hub, 0, 60, |ev| [T1, CHILD, OTHER].iter().all(|th| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["thread"] == *th))).await;
    let (_, a) = runs(&ag, T1, 0).await; let (_, b) = runs(&ag, CHILD, 0).await; let (_, elses) = runs(&ag, OTHER, 0).await;
    let from = len(&hub).await; assert_eq!(rpc(&hub, "project.remove", json!({"project":"p1"})).await["ok"], true);
    gone(&a, "a thread's command").await; gone(&b, "a swarm worker's command").await; no_rows(&ag, T1).await; no_rows(&ag, CHILD).await; tokio::time::sleep(Duration::from_secs(1)).await;
    let ev = log_from(&hub, from).await; let at = |f: &dyn Fn(&Value) -> bool| ev.iter().position(f).unwrap_or_else(|| panic!("{ev:?}")); let removed = at(&|e| is(e, "ProjectRemoved") && e["id"] == "p1");
    for th in [T1, CHILD] { assert!(at(&|e| turn_is(e, "interrupted") && e["thread"] == th) < removed, "stopped first, then removed"); assert_eq!(turns(&ev, th), 0, "the reports start nothing: {ev:?}"); assert!(!ag.world().await.running(th)) }
    assert!(ev.iter().any(|e| is(e, "RoomSet") && e["id"] == "r1" && e["state"] == "stopped"), "its swarm is stopped");
    assert!(ag.world().await.running(OTHER) && work::ident_alive(&elses) && mine.runs(), "another project and the person's own command go on"); assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine"); assert!(ag.removing.lock().unwrap().is_empty());
    // a hub started on that log: the other project's cut turn goes on, nothing of the removed one does, whatever is sent to it
    let log: String = hub.store.range(0, usize::MAX).unwrap().iter().map(|l| format!("{l}\n")).collect(); let _ = ag.tool_work_cancel(OTHER, &json!({"id":bg::field(&ag.rows_of(OTHER).await[0], 0)})).await; gone(&elses, "the clean-up").await; ag.shutdown(); drop(bots);
    let home2 = dir("oe3-home2"); let from = log.lines().count(); std::fs::write(home2.join("events.jsonl"), log).unwrap(); let (hub, ag, bots) = up(&home2, &sd).await;
    let ev = until(&hub, from, 40, |ev| turns(ev, OTHER) > 0).await; assert!(turns(&ev, OTHER) > 0, "the control: the other project's turn goes on");
    ag.inbound("user", T1, "t:x:1", "a report", ("x".into(), "thread".into(), String::new()), vec![]).await.unwrap(); tokio::time::sleep(Duration::from_secs(2)).await;
    let ev = log_from(&hub, from).await; assert_eq!((turns(&ev, T1), turns(&ev, CHILD)), (0, 0), "{ev:?}"); assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["msg"] == "t:x:1"), "it is kept in the thread");
    // added again, the project works as before
    assert_eq!(rpc(&hub, "project.create", json!({"path": wk.to_str().unwrap()})).await["ok"], true); assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq again"})).await["ok"], true);
    assert!(turns(&until(&hub, from, 30, |ev| turns(ev, T1) > 0).await, T1) > 0); ag.shutdown(); drop(bots); sd.keep(home); sd.keep(home2); sd.keep(wk);
}

/// A home from before: its project was removed while an agent worked, and each start took that turn up again.
#[tokio::test(flavor = "multi_thread")] async fn a_turn_of_a_project_removed_earlier_is_not_taken_up_again_and_its_command_ends() {
    let mut sd = dir("oe4-bin"); perf_standin(&sd, 1); let home = dir("oe4-home"); let wk = dir("oe4-work"); let (own, _a) = work_over::left(&home, "w-own", "sleep 120", None);
    let cut = |th: &str| [json!({"$":"MessagePosted","thread":th,"msg":format!("m-{th}"),"role":"user","text":"zq build it","at":1700000100}), json!({"$":"TurnChanged","thread":th,"state":"running","at":1700000100}), json!({"$":"SessionSet","id":th,"session":"s-1","at":1700000100})].iter().map(|e| format!("{e}\n")).collect::<String>();
    let log = base_log(&wk, 1, &other(&wk)) + &cut(T1) + &cut(OTHER) + &rows_ev(T1, &[work::row("w-own", "watching", "job", "run", "make", &own, 0)]) + &format!("{}\n", json!({"$":"ProjectRemoved","id":"p1","at":1700000200}));
    let from = log.lines().count(); std::fs::write(home.join("events.jsonl"), log).unwrap(); let (hub, ag, bots) = up(&home, &sd).await;
    gone(&own, "the removed project's command").await; no_rows(&ag, T1).await; let ev = until(&hub, from, 40, |ev| turns(ev, OTHER) > 0).await; assert!(turns(&ev, OTHER) > 0, "the control: another project's goes on");
    tokio::time::sleep(Duration::from_secs(1)).await; let ev = log_from(&hub, from).await; assert_eq!(turns(&ev, T1), 0, "{ev:?}"); assert!(ev.iter().any(|e| turn_is(e, "interrupted") && e["thread"] == T1));
    ag.shutdown(); drop(bots); sd.keep(home); sd.keep(wk);
}

#[tokio::test(flavor = "multi_thread")] async fn a_removal_that_could_not_be_saved_is_refused_and_the_project_works_on() {
    let sd = dir("oe5-bin"); perf_standin(&sd, 1); let (hub, ag, _h, _w) = start("oe5", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone()) as Arc<dyn crate::commands::seam::Seam>));
    hub.fail_writes.store(true, Relaxed); assert_eq!(rpc(&hub, "project.remove", json!({"project":"p1"})).await["ok"], false); hub.fail_writes.store(false, Relaxed);
    assert!(ag.removing.lock().unwrap().is_empty()); let from = len(&hub).await;
    ag.inbound("user", T1, "t:x:1", "zq a report", ("x".into(), "thread".into(), String::new()), vec![]).await.unwrap(); assert!(turns(&until(&hub, from, 30, |ev| turns(ev, T1) > 0).await, T1) > 0); ag.shutdown();
}

/// Only what was there at the removal rests: a thread the person writes to afterwards is in use again, over a restart too, and a bot's own thread never rests.
#[tokio::test(flavor = "multi_thread")] async fn a_thread_the_person_writes_to_after_the_removal_and_a_bot_work_as_before() {
    let mut sd = dir("oe6-bin"); perf_standin(&sd, 1); let home = dir("oe6-home"); let wk = dir("oe6-work"); const BOT: &str = "t1700001002-2";
    let log = base_log(&wk, 3, "") + &format!("{}\n", json!({"$":"BotSet","id":"b1","name":"Bo","thread":BOT,"look":"","persona":"","at":1700000004})); std::fs::write(home.join("events.jsonl"), log).unwrap();
    let plain = |home: PathBuf, sd: PathBuf| async move {
        let hub = Hub::start(Cfg { home, version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap(); let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap();
        crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone()) as Arc<dyn crate::commands::seam::Seam>)); (hub, ag) };
    let (hub, ag) = plain(home.to_path_buf(), sd.to_path_buf()).await; assert_eq!(rpc(&hub, "project.remove", json!({"project":"p1"})).await["ok"], true);
    let off = |w: &world::World, th: &str| w.threads[th].off; { let w = ag.world().await; assert_eq!((off(&w, T1), off(&w, CHILD), off(&w, BOT)), (true, true, false)); }
    let send = |ag: Arc<Agents>, th: &'static str, kind: &'static str, n: u32| async move { ag.inbound("user", th, &format!("t:x:{n}"), "zq report", ("x".into(), kind.into(), String::new()), vec![]).await.unwrap() };
    let from = len(&hub).await; send(ag.clone(), BOT, "routine", 1).await; assert!(turns(&until(&hub, from, 30, |ev| turns(ev, BOT) > 0).await, BOT) > 0, "a bot's routine starts its turn");
    // the person writes: its turn runs, and a command that ends later wakes it
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq go on"})).await["ok"], true); until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1)).await; assert!(!off(&*ag.world().await, T1));
    let from = len(&hub).await; assert!(ag.tool_work_run(T1, &json!({"command":"sleep 1","note":"short"})).await.0);
    let ev = until(&hub, from, 30, |ev| turns(ev, T1) > 0 && ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1)).await; assert!(turns(&ev, T1) > 0, "the command's end wakes it: {ev:?}");
    // a command of a thread that nobody wrote to since would end at the next start; this one lives, and its end wakes the thread
    let (id, own) = runs(&ag, T1, 0).await; let row = ag.rows_of(T1).await; assert!(work::ident_alive(&own)); let log: String = hub.store.range(0, usize::MAX).unwrap().iter().map(|l| format!("{l}\n")).collect(); assert_eq!(row.len(), 1);
    let from = log.lines().count(); let home2 = dir("oe6-home2"); std::fs::write(home2.join("events.jsonl"), log).unwrap(); let (hub2, ag2) = plain(home2.to_path_buf(), sd.to_path_buf()).await;
    tokio::time::sleep(Duration::from_secs(3)).await; assert!(work::ident_alive(&own), "the command lives over the restart"); assert_eq!(ag2.rows_of(T1).await.len(), 1);
    assert!(ag2.tool_work_cancel(T1, &json!({"id":id})).await.0); gone(&own, "the clean-up").await; assert!(turns(&until(&hub2, from, 30, |ev| turns(ev, T1) > 0).await, T1) > 0, "its end is told to the agent");
    let from = len(&hub2).await; send(ag2.clone(), CHILD, "thread", 2).await; tokio::time::sleep(Duration::from_secs(1)).await; assert_eq!(turns(&log_from(&hub2, from).await, CHILD), 0, "the thread nobody wrote to rests");
    // removed again, it rests again
    assert_eq!(rpc(&hub2, "project.remove", json!({"project":"p1"})).await["ok"], true); assert!(off(&*ag2.world().await, T1));
    ag.shutdown(); ag2.shutdown(); sd.keep(home); sd.keep(home2); sd.keep(wk);
}

/// Taken up again by a button and not by a new message, a thread of a removed project is in use as well: a restart leaves its command alone.
#[tokio::test(flavor = "multi_thread")] async fn a_thread_the_person_takes_up_again_with_a_button_after_the_removal_keeps_its_command_over_a_restart() {
    let mut sd = dir("oe7-bin"); perf_standin(&sd, 1); let home = dir("oe7-home"); let wk = dir("oe7-work"); const HALTED: &str = "t1700001002-2"; const ASKED: &str = "t1700001003-3";
    let seed = [json!({"$":"TurnQueued","thread":T1,"msg":"q1","text":"zq queued","at":1700000100}), json!({"$":"TurnQueued","thread":CHILD,"msg":"q2","text":"zq queued","at":1700000100}),
        json!({"$":"SettingSet","key":crate::agents::halt::key(HALTED, "oom1-1"),"value":r#"{"cause":"memory","provider":"claude","why":"full","detail":""}"#,"at":1700000101}), json!({"$":"TurnChanged","thread":HALTED,"state":"failed","at":1700000101}),
        json!({"$":"AskOpened","id":"a1","thread":ASKED,"kind":"input","tool":"ask_user","detail":"Which one?","options":"","wake":true,"at":1700000102}), json!({"$":"ProjectRemoved","id":"p1","at":1700000200})].iter().map(|e| format!("{e}\n")).collect::<String>();
    std::fs::write(home.join("events.jsonl"), base_log(&wk, 5, "") + &seed).unwrap(); let (hub, ag, bots) = up(&home, &sd).await; const REST: &str = "t1700001004-4";
    for th in [T1, CHILD, HALTED, ASKED, REST] { assert!(ag.world().await.threads[th].off, "{th} rests") }
    // a press that starts no turn does not take the thread up
    for (m, p) in [("thread.rename", json!({"thread":REST,"title":"Kept"})), ("thread.pin", json!({"thread":REST})), ("thread.settle", json!({"thread":REST})), ("thread.unsettle", json!({"thread":REST})), ("thread.archive", json!({"thread":REST})), ("thread.unarchive", json!({"thread":REST}))] {
        assert_eq!(rpc(&hub, m, p).await["ok"], true, "{m}"); assert!(ag.world().await.threads[REST].off, "{m} does not take it up");
    }
    let mut own = vec![];
    for (th, m, p) in [(T1, "queue.resume", json!({"thread":T1})), (CHILD, "queue.steer", json!({"thread":CHILD,"msg":"q2"})), (HALTED, "thread.halt", json!({"thread":HALTED,"act":"oom1-1","do":"resume"})), (ASKED, "ask.answer", json!({"id":"a1","answer":""}))] {
        let from = len(&hub).await; let r = rpc(&hub, m, p).await; assert_eq!(r["ok"], true, "{m}: {r}"); until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == th)).await; own.push((m, th, runs(&ag, th, 0).await));
    }
    let log: String = hub.store.range(0, usize::MAX).unwrap().iter().map(|l| format!("{l}\n")).collect(); let home2 = dir("oe7-home2"); std::fs::write(home2.join("events.jsonl"), log).unwrap(); let (_hub2, ag2, bots2) = up(&home2, &sd).await;
    tokio::time::sleep(Duration::from_secs(3)).await; let dead: Vec<&str> = own.iter().filter(|(_, _, (_, i))| !work::ident_alive(i)).map(|(m, _, _)| *m).collect(); let rests = ag2.world().await.threads[REST].off;
    for (_, th, (id, i)) in &own { let _ = ag2.tool_work_cancel(th, &json!({"id":id})).await; gone(i, "the clean-up").await }
    ag.shutdown(); ag2.shutdown(); drop((bots, bots2)); sd.keep(home); sd.keep(home2); sd.keep(wk);
    assert_eq!(dead, Vec::<&str>::new(), "ended by the restart"); assert!(rests, "the thread nobody took up rests");
}

/// What a swarm posts to a member that rests since its project was removed is kept for the turn the person starts.
#[tokio::test(flavor = "multi_thread")] async fn a_post_to_a_thread_of_a_removed_project_starts_no_turn_and_goes_with_the_persons_next() {
    let sd = dir("oe8-bin"); perf_standin(&sd, 1); let gone = format!("{}\n", json!({"$":"ProjectRemoved","id":"p1","at":1700000200}));
    let (hub, ag, _h, _w) = start("oe8", |w| base_log(w, 1, &gone), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    ag.ride_defer(T1, "post-1", "zq a swarm's post").await.unwrap(); tokio::time::sleep(Duration::from_secs(1)).await; assert_eq!(turns(&log_from(&hub, from).await, T1), 0, "it rests");
    assert!(ag.world().await.setting(&format!("ride.{T1}")).contains("a swarm's post"), "kept");
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq go on"})).await["ok"], true); until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1)).await;
    assert!(ag.world().await.setting(&format!("ride.{T1}")).is_empty(), "it went with the turn"); ag.shutdown();
}
