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
    let mut sd = dir("oe2-bin"); perf_standin(&sd, 1); let home = dir("oe2-home"); let wk = dir("oe2-work"); let mut mine = Mine::new();
    let (own, _a) = work_over::left(&home, "w-own", "sleep 120", None); let (elses, _b) = work_over::left(&home, "w-else", "sleep 120", None);
    let r = |id: &str, ident: &str| [work::row(id, "watching", &format!("job {id}"), "run", "make", ident, 0)];
    let log = base_log(&wk, 2, &other(&wk)) + &rows_ev(T1, &r("w-own", &own)) + &rows_ev(OTHER, &r("w-else", &elses))
        + &[json!({"$":"TaskDelegated","task":"k1","parent":T1,"child":CHILD,"depth":1,"provider":"claude","model":"","at":1700000050}), json!({"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":1700000050}),
            json!({"$":"MessagePosted","thread":CHILD,"msg":"m1","role":"user","text":"zq the task","at":1700000051}), json!({"$":"TurnChanged","thread":CHILD,"state":"running","at":1700000051}), json!({"$":"SessionSet","id":CHILD,"session":"s-1","at":1700000051}),
            json!({"$":"ThreadDeleted","id":T1,"at":1700000060})].iter().map(|e| format!("{e}\n")).collect::<String>();
    let from = log.lines().count(); std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap();
    gone(&own, "the deleted thread's command").await; no_rows(&ag, T1).await; tokio::time::sleep(Duration::from_secs(2)).await;
    let ev = log_from(&hub, from).await; assert_eq!((turns(&ev, T1), turns(&ev, CHILD)), (0, 0), "nothing of it carries on: {ev:?}");
    assert!(ev.iter().any(|e| is(e, "TaskStateSet") && e["task"] == "k1" && e["state"] == "cancelled")); assert!(!ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1));
    assert!(work::ident_alive(&elses) && mine.runs()); assert_eq!(ag.rows_of(OTHER).await.len(), 1);
    let _ = ag.tool_work_cancel(OTHER, &json!({"id":"w-else"})).await; gone(&elses, "the clean-up").await; ag.shutdown(); sd.keep(home); sd.keep(wk);
}
