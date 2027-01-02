//! Account failover end to end: a real hub on a temp home, the real agents actors, commands and MCP server, and stand-in CLIs (test/agents/fixtures/failover-standin.py) that fake a limit or a
//! failed login mid-turn and record who ran each turn, the session it was asked to resume and the prompt it got. Stand-ins only: no model runs.
use crate::{agents::{proc::Cli, Agents}, api::Caller, hub::{Cfg, Hub}, presenter::Canned, settings::{accounts as ac, accounts_hub, accounts_io::Accounts, driver, fallback as fb}};
use serde_json::{json, Value};
use std::{sync::Arc, time::{Duration, Instant}};

const STANDIN: &str = include_str!("../../../../test/agents/fixtures/failover-standin.py");
const T: &str = "t1700000001-2";
/// How long a wait on state may take before it is called stuck. A deadline costs nothing when the state arrives (every wait returns the moment it does) and only matters when it does
/// not, so it is long: a gate on a box with three builds running starts a stand-in CLI in seconds, not milliseconds.
const PATIENCE: u64 = 180;
struct Rig { hub: Arc<Hub>, ag: Arc<Agents>, mgr: Arc<Accounts>, dir: crate::plat::tmp::TempDir }

fn fresh(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("fo-{name}")) }
fn now() -> u64 { crate::hub::now_ms() / 1000 }
async fn rig(name: &str, provider: &str) -> Rig {
    let (mut dir, home, work, bin) = (fresh(&format!("{name}-rec")), fresh(&format!("{name}-home")), fresh(&format!("{name}-work")), fresh(&format!("{name}-bin")));
    for cli in ["claude", "codex"] { let p = bin.join(cli); crate::plat::tmp::exe(&p, STANDIN.replace("@DIR@", &crate::plat::fs::script_path(&dir))); }
    let log = format!("{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"f\",\"root\":{root},\"at\":1700000000}}\n{{\"$\":\"ThreadCreated\",\"id\":\"{T}\",\"project\":\"p1\",\"title\":\"Fixture\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"{provider}\",\"model\":\"\",\"at\":1700000001}}\n", root = serde_json::to_string(&work.to_string_lossy()).unwrap());
    std::fs::write(home.join("events.jsonl"), log).unwrap();
    std::fs::write(home.join("token"), "tok").unwrap(); // a phone's socket (data/1) presents it
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&bin)).await.unwrap();
    crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone())));
    let mgr = accounts_hub::start_cli(&hub, Some(ag.clone()), Cli::standin(&bin));
    // one provider's rules unless a test sets the order: the machine's own CLIs (a models probe) must not add a provider to these
    hub.commit(&json!({"$":"SettingSet","key":"fallback.chain","value":provider,"at":now()})).await.unwrap();
    dir.keep(home); dir.keep(work); dir.keep(bin);
    Rig { hub, ag, mgr, dir }
}
impl Rig {
    /// Two accounts of the provider with allowance left, Work the fuller, the thread on Work.
    async fn two(&self, provider: &str) -> ((String, u64), (String, u64)) {
        let al = |used: f64| json!({"provider":provider,"state":"ok","phase":"complete","at":now(),"windows":[{"scope":"five_hour","used_percent":used}]});
        let w = self.mgr.plant(provider, "Work", "w@x.com", al(50.0)).await; let p = self.mgr.plant(provider, "Personal", "p@x.com", al(10.0)).await;
        self.settled(&[&w.0, &p.0]).await;
        self.bind(T, provider, &w).await; (w, p)
    }
    /// Claude's Work (the thread's) and Personal, and a Codex account, in the order Claude then Codex.
    async fn across(&self) -> ((String, u64), (String, u64), (String, u64)) {
        let al = |p: &str, used: f64| json!({"provider":p,"state":"ok","phase":"complete","at":now(),"windows":[{"scope":"five_hour","used_percent":used}]});
        let w = self.mgr.plant("claude", "Work", "w@x.com", al("claude", 50.0)).await; let p = self.mgr.plant("claude", "Personal", "p@x.com", al("claude", 10.0)).await;
        let c = self.mgr.plant("codex", "Spare", "c@x.com", al("codex", 5.0)).await;
        self.settled(&[&w.0, &p.0, &c.0]).await; self.bind(T, "claude", &w).await;
        self.hub.commit(&json!({"$":"SettingSet","key":"fallback.chain","value":"claude,codex","at":now()})).await.unwrap();
        (w, p, c)
    }
    async fn provider(&self, th: &str) -> String { self.hub.model().await.threads.get(th).map(|t| t.provider.clone()).unwrap_or_default() }
    async fn settled(&self, ids: &[&String]) { let end = Instant::now() + Duration::from_secs(PATIENCE); loop { let inv = self.hub.setting("accounts.inventory").await.unwrap_or_default(); if ids.iter().all(|i| ac::ready(&ac::profile(&inv, i), ac::profile(&inv, i)["provider"].as_str().unwrap_or(""), 2)) { return } assert!(Instant::now() < end, "the inventory never told of them: {inv}"); tokio::time::sleep(Duration::from_millis(50)).await } }
    async fn bind(&self, th: &str, provider: &str, a: &(String, u64)) { self.hub.commit(&json!({"$":"SettingSet","key":ac::binding_key(th, provider),"value":ac::binding_show(&a.0, a.1),"at":now()})).await.unwrap(); }
    fn mode(&self, who: &str, m: &str) { std::fs::write(self.dir.join(format!("mode.{who}")), m).unwrap() }
    fn turns(&self) -> Vec<Value> { std::fs::read_to_string(self.dir.join("turns.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect() }
    async fn say(&self, th: &str, msg: &str, text: &str) { self.ag.deliver_person(th, msg, text, vec![]).await.unwrap() }
    fn log(&self) -> Vec<Value> { self.hub.store.range(0, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect() }
    fn lines(&self, th: &str) -> Vec<String> { self.log().iter().filter(|e| e["$"] == "ActivityLogged" && e["thread"] == th).filter_map(|e| e["summary"].as_str().map(str::to_string)).collect() }
    async fn turn_of(&self, th: &str) -> String { self.hub.model().await.threads.get(th).map(|t| t.turn.clone()).unwrap_or_default() }
    /// Until the thread's turn is at rest in `state` and `n` turns ran.
    async fn rest(&self, th: &str, state: &str, n: usize) { let end = Instant::now() + Duration::from_secs(PATIENCE); loop { if self.turns().len() >= n && self.turn_of(th).await == state { tokio::time::sleep(Duration::from_millis(150)).await; if self.turn_of(th).await == state { return } } assert!(Instant::now() < end, "turn {}, {} of {n} turns; {:?}\n{:#?}", self.turn_of(th).await, self.turns().len(), self.lines(th), self.turns()); tokio::time::sleep(Duration::from_millis(40)).await } }
    /// Until a line of the thread's activity satisfies `f`. The turn's state and its lines are committed by different actors (the failed turn's own end, the driver's decision, a tool call),
    /// so a turn at rest does not yet mean the line about it is in: every positive claim about a line waits for it, by condition, up to PATIENCE.
    /// And until the model has it: a line is in the log a moment before the hub's writer applies it, and what was committed with it (a setting) is read from the model.
    async fn said(&self, th: &str, f: impl Fn(&str) -> bool) {
        let end = Instant::now() + Duration::from_secs(PATIENCE);
        loop { let ls = self.lines(th); if ls.iter().any(|l| f(l)) { self.hub.ping_writer().await.unwrap(); return } assert!(Instant::now() < end, "no such line: {ls:#?}"); tokio::time::sleep(Duration::from_millis(40)).await }
    }
    /// Until the setting is empty (a record the hub ends when what it was about is over).
    async fn cleared(&self, key: &str) {
        let end = Instant::now() + Duration::from_secs(PATIENCE);
        loop { let v = self.hub.setting(key).await.unwrap_or_default(); if v.is_empty() { return } assert!(Instant::now() < end, "{key} is still {v}"); tokio::time::sleep(Duration::from_millis(40)).await }
    }
    async fn binding(&self, th: &str, provider: &str) -> String { let b: Value = serde_json::from_str(&self.hub.setting(&ac::binding_key(th, provider)).await.unwrap_or_default()).unwrap_or(Value::Null); b["id"].as_str().unwrap_or("").to_string() }
    /// An MCP tool, through the real server, as an agent of `th`.
    async fn tool(&self, th: &str, name: &str, args: Value) -> (bool, Value) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let m = self.ag.mcp.get().unwrap(); let url = m.url(th, ""); let path = format!("/{}", url.splitn(4, '/').nth(3).unwrap());
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string();
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
        s.write_all(format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        let mut out = String::new(); s.read_to_string(&mut out).await.unwrap();
        let r: Value = serde_json::from_str(out.split("\r\n\r\n").nth(1).unwrap_or("null")).unwrap_or(Value::Null);
        (r["result"]["isError"] != true, serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap_or("null")).unwrap_or(Value::Null))
    }
    /// The person's pick through `accounts.select`, as their client does it.
    async fn pick(&self, th: &str, a: &(String, u64)) -> Value {
        let who = Caller { gen: "g".into(), client: 77001 }; accounts_hub::grant_client("g", 77001);
        let provider = { self.hub.model().await.threads.get(th).unwrap().provider.clone() };
        let expected = self.hub.setting(&ac::binding_key(th, &provider)).await.unwrap_or_default();
        self.hub.rpc_for("accounts.select").unwrap().call(&self.hub, &who, &json!(1), "accounts.select", &json!({"thread":th,"profile":a.0,"epoch":a.1,"expected":expected})).await.remove(0)
    }
    async fn zone(&self) -> String { self.hub.setting("tz.machine").await.unwrap_or_default() }
    async fn tick(&self, at: u64) {
        let ag = self.ag.clone();
        driver::run_resumes(false, &self.hub, at, |th, msg, retry, ev| { let ag = ag.clone(); async move { driver::resume_on(&ag, &th, &msg, retry, ev, at).await } }).await;
        driver::sweep_holds(&self.hub, at).await; driver::early_resumes(&self.ag, at).await; driver::returns(&self.hub, Some(&self.ag), at).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_limit_mid_turn_moves_the_thread_to_the_next_account_and_the_turn_goes_on_with_its_context() {
    let r = rig("limit", "claude").await; let (w, p) = r.two("claude").await; let reset = now() + 3600;
    r.say(T, "m1", "FIRST-REQUEST remember the pad size").await; r.rest(T, "completed", 1).await;
    r.mode("w@x.com", &format!("limit:{reset}"));
    r.hub.commit(&json!({"$":"TurnQueued","thread":T,"msg":"q1","text":"QUEUED-BY-PERSON","at":now()})).await.unwrap();
    r.say(T, "m2", "SECOND-REQUEST route the board").await; r.rest(T, "completed", 3).await;
    let ts = r.turns();
    assert_eq!((ts[1]["who"].as_str().unwrap(), ts[2]["who"].as_str().unwrap()), ("w@x.com", "p@x.com"), "{ts:#?}");
    assert!(ts[1]["resume"].as_str().unwrap().starts_with("s-w@x.com") || ts[1]["resume"] == "", "the same process");
    assert_eq!(ts[2]["resume"], "", "a session lives in one account's store: the CLI cannot resume it under another login");
    let got = ts[2]["text"].as_str().unwrap();
    for must in ["FIRST-REQUEST remember the pad size", "answered by w@x.com", "SECOND-REQUEST route the board", "PARTIAL-w@x.com", "Continue the interrupted work"] { assert!(got.contains(must), "the rebuilt prompt lacks {must:?}:\n{got}") }
    assert_eq!(r.binding(T, "claude").await, p.0);
    let say = format!("Switched to Personal: Work ran out (resets {})", crate::agents::rules::when(&r.zone().await, reset, now()));
    r.said(T, |l| l == say).await;
    let log = r.log();
    assert!(!log.iter().any(|e| e["$"] == "TurnChanged" && e["state"] == "failed"), "a turn that goes on never reads as failed");
    assert!(!log.iter().any(|e| e["$"] == "ActivityLogged" && e["tone"] == "error"), "{:?}", r.lines(T));
    assert!(!log.iter().any(|e| e["$"] == "QueueTaken"), "what the person queued is not this request's");
    let hold: Value = serde_json::from_str(&r.hub.setting(&fb::hold_key("claude", &w.0, w.1)).await.unwrap()).unwrap(); assert_eq!(hold["reset"], reset);
    let who = Caller { gen: "g".into(), client: 77002 }; accounts_hub::grant_client("g", 77002);
    let snap = r.hub.rpc_for("accounts").unwrap().call(&r.hub, &who, &json!(1), "accounts", &json!({"op":"list","thread":T})).await.remove(0);
    assert_eq!(snap["result"]["holds"][&w.0]["until"], reset, "{snap}"); assert_eq!(snap["result"]["holds"][&w.0]["text"], accounts_hub::limited_text(&r.zone().await, reset, now())); assert!(snap["result"]["holds"][&p.0].is_null());
    let pref: Value = serde_json::from_str(&r.hub.setting(&fb::preference_key(T)).await.unwrap()).unwrap(); assert_eq!(pref["binding"], ac::binding_show(&w.0, w.1), "where it goes back to");
    // the old account's session is kept under its own key, and the account that took over is what the next message runs on, in its own session
    assert!(!r.hub.setting(&ac::session_key(T, "claude", &w.0, w.1)).await.unwrap_or_default().is_empty());
    r.say(T, "m3", "THIRD").await; r.rest(T, "completed", 4).await; let ts = r.turns();
    assert_eq!(ts[3]["who"], "p@x.com"); assert!(!ts[3]["text"].as_str().unwrap().contains("FIRST-REQUEST"), "it has the conversation now: nothing is handed over twice");
}
/// Nov 10, the Calendar bot: on the CLI's own login, Claude Code answered "You've hit your weekly limit · resets Nov 12, 3am" and then cancelled its own command, and the turn
/// stopped there as Interrupted, as if the person had pressed Stop. It ran out: the request goes on under the next account, says so once, and Settings marks the login limited.
/// Nov 11: a turn failed on "http2: server sent GOAWAY ... server_shutting_down" (Google draining a frontend). Injected twice mid-stream: the thread says "Reconnecting" once a try,
/// never shows the error, resumes its own session each time and the third try answers, on the same provider.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_dropped_connection_mid_turn_reconnects_in_the_same_session_and_the_turn_goes_on() {
    let r = rig("goaway", "claude").await;
    r.say(T, "m1", "FIRST remember the pad size").await; r.rest(T, "completed", 1).await; let sid = r.hub.model().await.threads.get(T).unwrap().session.clone();
    r.mode("default", "goaway:2"); r.say(T, "m2", "SECOND route the board").await; r.rest(T, "completed", 4).await;
    let t = r.turns(); assert_eq!(t.len(), 4, "{t:?}");
    for x in &t[2..4] { assert_eq!(x["resume"], json!(sid), "each try resumes the thread's own session"); assert!(x["text"].as_str().unwrap().contains("The connection to the provider dropped") && x["text"].as_str().unwrap().contains("SECOND route the board")) }
    r.said(T, |l| l.starts_with("Reconnecting to Claude… (try 1 of 4")).await; r.said(T, |l| l.starts_with("Reconnecting to Claude… (try 2 of 4")).await;
    assert!(!r.log().iter().any(|e| e["thread"] == T && ((e["$"] == "ActivityLogged" && e["tone"] == "error") || (e["$"] == "TurnChanged" && e["state"] == "failed"))), "no failure is shown");
    assert_eq!(r.provider(T).await, "claude"); assert_eq!(r.hub.setting(&fb::transient_key(T)).await.unwrap_or_default(), "", "the turn that came back starts the count again");
}
/// Many hubs in one process (the tests) share thread ids: a GOAWAY one hub's turn saw, before the line that ends it, is that hub's alone. Another hub's turn on the same
/// thread id that ends well meanwhile does not take it, so the first turn still reconnects instead of failing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_dropped_connection_seen_by_one_hub_is_not_taken_by_another_on_the_same_thread_id() {
    let (a, b) = (rig("seen-a", "claude").await, rig("seen-b", "claude").await);
    for r in [&a, &b] { r.hub.commit(&json!({"$":"TurnChanged","thread":T,"state":"running","at":now()})).await.unwrap(); }
    let goaway = json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"stream reading error: http2: server sent GOAWAY and closed the connection; LastStreamID=129, ErrCode=NO_ERROR, debug=\"server_shutting_down\"","session_id":"s"});
    let end = json!({"type":"command_lifecycle","state":"completed","session_id":"s"});
    let (mut sa, mut sb) = (None, None);
    assert!(driver::on_line(&a.hub, None, T, &goaway, None, &mut sa).await.act.is_none(), "seen, not yet acted on");
    driver::on_line(&b.hub, None, T, &end, Some("completed"), &mut sb).await; // the other hub's turn ends well
    let v = driver::on_line(&a.hub, None, T, &end, Some("failed"), &mut sa).await;
    assert!(matches!(v.act, Some(driver::Act::Retry { .. })), "the first hub's turn reconnects: {:?}", v.events);
}
/// The same ending with every account out: said once, with the reset, and nothing runs again before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_cancelled_limit_with_every_account_out_is_said_once_with_the_reset_and_never_loops() {
    let r = rig("cancelall", "claude").await; let (_w, _p) = r.two("claude").await; let (rd, rw, rp) = (now() + 9000, now() + 7200, now() + 3600);
    r.bind(T, "claude", &(String::new(), 0)).await;
    r.mode("default", &format!("cancel:{rd}")); r.mode("w@x.com", &format!("cancel:{rw}")); r.mode("p@x.com", &format!("cancel:{rp}"));
    r.say(T, "m1", "THE-REQUEST").await; r.rest(T, "interrupted", 3).await; r.said(T, |l| l.starts_with("Every claude account is out")).await;
    assert_eq!(r.turns().len(), 3, "each login once: {:#?}", r.turns());
    let waits: Vec<String> = r.lines(T).into_iter().filter(|l| l.starts_with("Every claude account is out")).collect();
    assert_eq!(waits, vec![format!("Every claude account is out (Default account, Work, Personal). Continuing at {}, when the first one resets.", crate::agents::rules::when(&r.zone().await, rp, now()))], "{:?}", r.lines(T));
    r.tick(rp - 5).await; tokio::time::sleep(Duration::from_millis(300)).await; assert_eq!(r.turns().len(), 3, "not before the reset");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn the_thread_goes_back_to_its_account_when_it_resets_and_resumes_its_own_session() {
    let r = rig("back", "claude").await; let (w, p) = r.two("claude").await; let reset = now() + 3600;
    r.say(T, "m1", "ONE").await; r.rest(T, "completed", 1).await; let sid = r.hub.model().await.threads.get(T).unwrap().session.clone(); assert!(!sid.is_empty());
    r.mode("w@x.com", &format!("limit:{reset}")); r.say(T, "m2", "TWO").await; r.rest(T, "completed", 3).await;
    r.tick(reset - 10).await; assert_eq!(r.binding(T, "claude").await, p.0, "not before its reset");
    std::fs::remove_file(r.dir.join("mode.w@x.com")).unwrap();
    // the hold's reset comes: as far as the record goes it is over
    r.tick(reset + 1).await; assert_eq!(r.binding(T, "claude").await, w.0);
    r.said(T, |l| l == "Back on Work: it has reset").await; assert_eq!(r.hub.setting(&fb::preference_key(T)).await.unwrap_or_default(), "");
    r.say(T, "m3", "THREE").await; r.rest(T, "completed", 4).await; let ts = r.turns();
    assert_eq!((ts[3]["who"].as_str().unwrap(), ts[3]["resume"].as_str().unwrap()), ("w@x.com", sid.as_str()), "its own session, in its own store: {:?}\n{:?}", r.lines(T), r.log().iter().filter(|e| e["$"] == "SettingSet" && e["key"].as_str().map_or(false, |k| k.starts_with("account."))).map(|e| format!("{}={}", e["key"], e["value"])).collect::<Vec<_>>());
    let got = ts[3]["text"].as_str().unwrap(); assert!(got.contains("answered by p@x.com") && got.contains("THREE"), "what happened meanwhile is handed over:\n{got}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn every_account_out_is_said_plainly_never_loops_and_goes_on_at_the_earliest_reset() {
    let r = rig("allout", "claude").await; let (w, p) = r.two("claude").await; let (rw, rp) = (now() + 7200, now() + 3600);
    r.mode("w@x.com", &format!("limit:{rw}")); r.mode("p@x.com", &format!("limit:{rp}"));
    r.say(T, "m1", "THE-REQUEST").await; r.rest(T, "interrupted", 2).await; r.said(T, |l| l.starts_with("Every claude account is out")).await;
    assert_eq!(r.turns().len(), 2, "each account once: {:#?}", r.turns());
    let say = format!("Every claude account is out (Work, Personal). Continuing at {}, when the first one resets.", crate::agents::rules::when(&r.zone().await, rp, now()));
    r.said(T, |l| l == say).await;
    let rec: Value = serde_json::from_str(&r.hub.setting(&format!("provider.resume.{T}")).await.unwrap()).unwrap(); assert_eq!(rec["reset"], rp);
    r.tick(rp - 5).await; assert_eq!(r.turns().len(), 2, "not before it");
    std::fs::remove_file(r.dir.join("mode.p@x.com")).unwrap();
    r.tick(rp + 1).await; r.rest(T, "completed", 3).await; let ts = r.turns();
    assert_eq!(ts[2]["who"], "p@x.com", "the account that reset first, wherever the thread stood"); assert_eq!(r.binding(T, "claude").await, p.0); let _ = w;
}
/// The reset comes after the person removed the project: nothing of it starts by itself, and the thread, which said when it goes on, says that it does not. Also for a project
/// that a hub before this one removed (`earlier`). Written to, the thread goes on as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thread_that_waits_for_a_reset_does_not_go_on_once_its_project_is_removed() {
    for earlier in [false, true] {
        let r = rig("allgone", "claude").await; let (w, _p) = r.two("claude").await; let (rw, rp) = (now() + 7200, now() + 3600); let key = format!("provider.resume.{T}");
        r.mode("w@x.com", &format!("limit:{rw}")); r.mode("p@x.com", &format!("limit:{rp}"));
        r.say(T, "m1", "THE-REQUEST").await; r.rest(T, "interrupted", 2).await; r.said(T, |l| l.contains("Continuing at")).await; assert!(!r.hub.setting(&key).await.unwrap_or_default().is_empty());
        let project = r.ag.world().await.threads[T].project.clone();
        if earlier { r.hub.commit(&json!({"$":"ProjectRemoved","id":project,"at":now()})).await.unwrap(); } else {
            let who = Caller { gen: "g".into(), client: 0 }; let out = r.hub.rpc_for("project.remove").unwrap().call(&r.hub, &who, &json!(1), "project.remove", &json!({"project":project})).await.remove(0); assert_eq!(out["ok"], true, "{out}");
            assert!(r.hub.setting(&key).await.unwrap_or_default().is_empty(), "it waits no more");
        }
        for m in ["p@x.com", "w@x.com"] { std::fs::remove_file(r.dir.join(format!("mode.{m}"))).unwrap() }
        r.tick(rw + 1).await; tokio::time::sleep(Duration::from_secs(2)).await; r.tick(rw + 31).await; assert_eq!(r.turns().len(), 2, "earlier {earlier}: it rests"); assert!(r.ag.world().await.threads[T].off);
        assert!(r.hub.setting(&key).await.unwrap_or_default().is_empty()); let ls = r.lines(T); assert_eq!(ls.iter().filter(|l| l.contains("does not continue by itself")).count(), 1, "{ls:#?}"); assert!(ls.last().unwrap().contains("does not continue by itself"), "{ls:#?}");
        // it went back to its own account without a word, and the next message runs there
        assert_eq!(r.binding(T, "claude").await, w.0); r.say(T, "m2", "GO-ON").await; r.rest(T, "completed", 3).await; assert_eq!(r.turns()[2]["who"], "w@x.com", "{:?}", r.lines(T));
    }
}
/// The same for one that another provider took over: it goes back up the order without a word, and the next message runs there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thread_of_a_removed_project_goes_back_to_its_provider_without_a_word() {
    let r = rig("restback", "claude").await; let _ = r.across().await; let (rw, rp) = (now() + 7200, now() + 3600);
    r.mode("w@x.com", &format!("limit:{rw}")); r.mode("p@x.com", &format!("limit:{rp}"));
    r.say(T, "m1", "THE-REQUEST").await; r.rest(T, "completed", 3).await; assert_eq!(r.provider(T).await, "codex"); r.said(T, |l| l.starts_with("Switched to Codex")).await;
    let project = r.ag.world().await.threads[T].project.clone(); r.hub.commit(&json!({"$":"ProjectRemoved","id":project,"at":now()})).await.unwrap(); let said = r.lines(T).len();
    std::fs::remove_file(r.dir.join("mode.p@x.com")).unwrap(); r.tick(rp + 1).await; assert_eq!((r.provider(T).await.as_str(), r.turns().len()), ("claude", 3)); assert_eq!(r.lines(T)[said..].to_vec(), Vec::<String>::new());
    r.say(T, "m2", "GO-ON").await; r.rest(T, "completed", 4).await; assert_eq!(r.turns()[3]["who"], "p@x.com");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_failed_login_mid_turn_moves_the_thread_and_a_later_check_clears_it() {
    let r = rig("auth", "claude").await; let (w, p) = r.two("claude").await; r.mode("w@x.com", "auth");
    r.say(T, "m1", "AUTH-REQUEST").await; r.rest(T, "completed", 2).await;
    assert_eq!(r.binding(T, "claude").await, p.0); r.said(T, |l| l == "Switched to Personal: Work could not sign in").await;
    let k = fb::hold_key("claude", &w.0, w.1); let at: u64 = serde_json::from_str::<Value>(&r.hub.setting(&k).await.unwrap()).unwrap()["at"].as_u64().unwrap();
    r.tick(now()).await; assert!(!r.hub.setting(&k).await.unwrap_or_default().is_empty(), "nothing newer has been learned");
    tokio::time::sleep(Duration::from_millis(1100)).await; let _ = r.mgr.request(&json!({"op":"status","profile":w.0})).await;
    let end = Instant::now() + Duration::from_secs(PATIENCE); loop { let inv = r.hub.setting("accounts.inventory").await.unwrap_or_default(); if ac::profile(&inv, &w.0)["checkedAt"].as_u64().unwrap_or(0) > at { break } assert!(Instant::now() < end); tokio::time::sleep(Duration::from_millis(50)).await }
    r.tick(now()).await; assert_eq!(r.hub.setting(&k).await.unwrap_or_default(), "", "its sign-in was checked after it failed");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_codex_thread_runs_under_its_account_and_fails_over_the_same_way() {
    let r = rig("codex", "codex").await; let (_, p) = r.two("codex").await; r.mode("w@x.com", &format!("limit:{}", now() + 900));
    r.say(T, "m1", "CODEX-REQUEST").await; r.rest(T, "completed", 2).await; let ts = r.turns();
    assert_eq!((ts[0]["who"].as_str().unwrap(), ts[1]["who"].as_str().unwrap()), ("w@x.com", "p@x.com"), "each under its own CODEX_HOME: {ts:#?}");
    assert_eq!(r.binding(T, "codex").await, p.0); let got = ts[1]["text"].as_str().unwrap(); assert!(got.contains("CODEX-REQUEST"), "{got}");
    r.said(T, |l| l.starts_with("Switched to Personal: Work ran out (resets ")).await; assert!(!r.log().iter().any(|e| e["$"] == "TurnChanged" && e["state"] == "failed"));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_delegated_child_that_fails_over_is_not_reported_as_ended() {
    let r = rig("task", "claude").await; let (_, _p) = r.two("claude").await; r.mode("p@x.com", "ok"); r.mode("w@x.com", &format!("limit:{}", now() + 900));
    let (ok, v) = r.tool(T, "delegate_task", json!({"prompt":"CHILD-WORK","account":"w@x.com"})).await; assert!(ok, "{v}"); assert_eq!(v["account"], "Work");
    let child = v["childThreadId"].as_str().unwrap().to_string(); r.rest(&child, "completed", 2).await;
    // the task's own end is committed by another actor than the child's turn: wait for it
    let end = Instant::now() + Duration::from_secs(PATIENCE); while r.log().iter().filter(|e| e["$"] == "TaskStateSet").filter_map(|e| e["state"].as_str().map(str::to_string)).last().as_deref() != Some("done") { assert!(Instant::now() < end, "the task never ended: {:?}", r.log().iter().filter(|e| e["$"] == "TaskStateSet").collect::<Vec<_>>()); tokio::time::sleep(Duration::from_millis(40)).await }
    let log = r.log(); let states: Vec<&str> = log.iter().filter(|e| e["$"] == "TaskStateSet").filter_map(|e| e["state"].as_str()).collect();
    assert!(!states.contains(&"interrupted") && !states.contains(&"failed"), "{states:?}"); assert_eq!(states.last(), Some(&"done"), "the task ends once, when the child has finished: {states:?}");
    let told = r.told_n(1).await; assert!(told.len() == 1 && told[0].contains("finished") && told[0].contains("answered by p@x.com"), "its parent hears the result, and nothing of the switch (#3928): {told:#?}");
}
impl Rig {
    /// The thread is a launcher in the middle of a Codex turn of its own, on a login no worker uses; its workers run on Claude's Work, then Personal (#3928).
    async fn lead(&self) -> ((String, u64), (String, u64)) {
        let two = self.two("claude").await;
        let al = json!({"provider":"codex","state":"ok","phase":"complete","at":now(),"windows":[{"scope":"five_hour","used_percent":5.0}]});
        let q = self.mgr.plant("codex", "Lead", "q@x.com", al).await; self.settled(&[&q.0]).await; self.bind(T, "codex", &q).await;
        self.hub.commit(&json!({"$":"SettingSet","key":"fallback.chain","value":"claude","at":now()})).await.unwrap();
        self.mode("q@x.com", "slow:300"); self.say(T, "m1", "LEAD-WORK").await;
        let end = Instant::now() + Duration::from_secs(PATIENCE); while self.turns().is_empty() { assert!(Instant::now() < end, "the launcher never began"); tokio::time::sleep(Duration::from_millis(40)).await }
        two
    }
    async fn worker(&self, prompt: &str, account: &str) -> String {
        let (ok, v) = self.tool(T, "thread_launch", json!({"prompt":prompt,"account":account})).await; assert!(ok, "{v}"); v["threadId"].as_str().unwrap().to_string()
    }
    /// What the launcher was sent, other than the person's own message.
    fn told(&self) -> Vec<String> { self.log().iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == T && e["role"] != "assistant" && e["msg"] != "m1").map(|e| e["text"].as_str().unwrap_or("").to_string()).collect() }
    async fn told_n(&self, n: usize) -> Vec<String> {
        let end = Instant::now() + Duration::from_secs(PATIENCE);
        while self.told().len() < n { assert!(Instant::now() < end, "told {:#?}, not {n} times", self.told()); tokio::time::sleep(Duration::from_millis(40)).await }
        tokio::time::sleep(Duration::from_millis(500)).await; self.told() // and no more than that (a report of a switch went out before the request started again, so ahead of the result)
    }
}
/// #3928: each switch of a worker's account was a message to its launcher, which cut into the launcher's own turn ("Steered"). The switch is a line of the worker's
/// timeline; the launcher hears the result.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_worker_that_changes_accounts_and_goes_on_does_not_interrupt_its_launcher() {
    let r = rig("quiet", "codex").await; r.lead().await; r.mode("w@x.com", &format!("limit:{}", now() + 900));
    let child = r.worker("WORKER-JOB", "w@x.com").await; r.rest(&child, "completed", 3).await;
    r.said(&child, |l| l.starts_with("Switched to Personal: Work ran out (resets ")).await;
    let told = r.told_n(1).await;
    assert!(told.len() == 1 && told[0].contains("completed") && told[0].contains("answered by p@x.com"), "the result, and nothing of the switch: {told:#?}");
    r.said(T, |l| l.starts_with("Steered")).await;
    assert_eq!(r.lines(T).iter().filter(|l| l.starts_with("Steered")).count(), 1, "the launcher's turn was cut into for the result alone: {:#?}", r.lines(T));
    r.ag.shutdown();
}
/// A switch is silent because the request goes on. When it does not, the launcher is told, once each time (#3928): a budget pause, a pause for the usage limit set for
/// unattended turns (also one the worker was in already), a start that is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_worker_that_cannot_start_again_after_a_switch_is_told_to_its_launcher() {
    let r = rig("stuck", "codex").await; let (w, _) = r.lead().await; let set = |k: &str, v: &str| json!({"$":"SettingSet","key":k,"value":v,"at":now()});
    let child = r.worker("WORKER-JOB", "w@x.com").await; r.rest(&child, "completed", 2).await; r.told_n(1).await;
    // the person writes to the worker, which has spent its budget, and the account runs out in that turn: it switches, and may not start by itself
    let budget = crate::agents::budget::thread_key(&child);
    r.hub.commit_many(&[json!({"$":"TurnUsage","thread":child,"provider":"claude","model":"opus","key":"u1","input":1000,"cread":0,"cwrite":0,"output":500,"reasoning":0,"cost":5_500_000_000u64,"known":"co","basis":"c:1","at":now()}), set(&budget, "5")]).await.unwrap();
    r.mode("w@x.com", &format!("limit:{}", now() + 900));
    r.say(&child, "m2", "MORE").await; r.said(&child, |l| l.starts_with("Switched to Personal: Work ran out (resets ")).await;
    let told = r.told_n(2).await; assert!(told.len() == 2 && told[1].contains("paused: its task budget is reached"), "{told:#?}");
    // (Personal is 10% used, the launcher's own login 5%)
    r.hub.commit_many(&[set(&budget, "off"), set(crate::agents::quota::FIVE_HOUR_KEY, "8")]).await.unwrap();
    let failure = json!({"provider":"claude","model":"opus","account":w.0,"reason":"You've hit your limit","reset":0}); let begun = r.ag.begun(&child);
    for n in [3, 4] {
        driver::start_again(&r.ag, &child, begun, "go on", &failure).await;
        let told = r.told_n(n).await; assert!(told.len() == n && told[n - 1].contains("The worker is paused"), "{told:#?}");
    }
    r.hub.commit_many(&[set(crate::agents::quota::FIVE_HOUR_KEY, ""), json!({"$":"ProviderSet","id":child,"provider":"nobody","model":"","at":now()})]).await.unwrap();
    driver::start_again(&r.ag, &child, begun, "go on", &failure).await;
    let told = r.told_n(5).await; assert!(told.len() == 5 && told[4].contains("The worker stopped.") && told[4].contains("Could not carry on: nobody threads are not run"), "{told:#?}");
    r.said(&child, |l| l.starts_with("Could not carry on: nobody threads are not run")).await;
    r.ag.shutdown();
}
/// A message begins a turn while the one before it is still being moved or reconnected: what is left of that (the end of its process, the switch, its start, the word that it
/// failed) neither stops the new turn nor asks the old request again, while the new one runs and once it is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_late_retry_does_not_touch_the_turn_a_message_began() {
    let r = rig("late", "claude").await; let (_, p) = r.two("claude").await; let begun = r.ag.begun(T);
    r.mode("w@x.com", "until:150"); r.say(T, "m1", "NEW-TURN").await; r.rest(T, "running", 1).await;
    let failure = json!({"provider":"claude","model":"","account":"","reason":"out","reset":0});
    let late = || async {
        for act in [driver::Act::Retry { text: "OLD-REQUEST".into(), delay_ms: 1, failure: failure.clone() }, driver::Act::Restart { text: "OLD-REQUEST".into(), failure: failure.clone() }] { driver::carry_on(r.ag.clone(), T.into(), begun, act).await }
        driver::start_again(&r.ag, T, begun, "OLD-REQUEST", &failure).await; driver::not_started(&r.ag, T, begun, &failure, "Could not switch accounts: late").await;
    };
    let spawned = || r.ag.stats.procs_spawned.load(std::sync::atomic::Ordering::Relaxed); let procs = spawned();
    late().await; assert!(!r.ag.stop_turn(T, begun).await, "nor does the switch stop its process"); assert_eq!(r.turn_of(T).await, "running");
    r.mode("w@x.com", "ok"); r.say(T, "m2", "AND-THIS").await; r.rest(T, "completed", 2).await;
    assert_eq!(spawned(), procs, "the process that answers is the one that was at work");
    for m in ["accounts.choose", "fallback.switch"] { // the thread is at rest again: what the switch asks for is refused all the same
        let x = r.hub.rpc_for(m).unwrap().call(&r.hub, &Caller { gen: "driver".into(), client: 0 }, &json!(1), m, &json!({"_turn":begun,"thread":T,"provider":"codex","model":"","profile":p.0,"epoch":p.1,"by":"failover"})).await.remove(0);
        assert!(x["ok"] != true && x["error"] == crate::agents::OVERTAKEN, "{m}: {x}");
    }
    late().await; assert_eq!(r.turn_of(T).await, "completed");
    let ts = r.turns(); assert!(ts.len() == 2 && !ts.iter().any(|t| t["text"].as_str().unwrap().contains("OLD-REQUEST")), "{ts:#?}");
    assert!(ts.iter().all(|t| t["who"] == "w@x.com") && !r.lines(T).iter().any(|l| l.contains("Could not") || l.starts_with("Switched")), "{:#?}", r.lines(T));
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_worker_with_no_account_left_is_told_to_its_launcher_once_and_so_is_its_result() {
    let r = rig("loud", "codex").await; r.lead().await; let (rw, rp) = (now() + 7200, now() + 3600);
    r.mode("w@x.com", &format!("limit:{rw}")); r.mode("p@x.com", &format!("limit:{rp}"));
    let child = r.worker("WORKER-JOB", "w@x.com").await; r.rest(&child, "interrupted", 3).await;
    let told = r.told_n(1).await;
    assert!(told.len() == 1 && told[0].contains(&child) && told[0].contains("waiting for a reset") && told[0].contains(&rp.to_string()), "the wait, and no switch before it: {told:#?}");
    std::fs::remove_file(r.dir.join("mode.p@x.com")).unwrap(); r.tick(rp + 1).await; r.said(&child, |l| l.contains("reset")).await;
    let told = r.told_n(2).await; assert!(told.len() == 2 && told[1].contains("completed") && told[1].contains("answered by p@x.com"), "{told:#?}");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_bot_cannot_move_a_thread_the_person_pinned_unless_the_person_asked() {
    let r = rig("pin", "claude").await; let (w, p) = r.two("claude").await; let t2 = "t1700000099-9";
    r.hub.commit(&json!({"$":"ThreadCreated","id":t2,"project":"p1","title":"Helper","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now()})).await.unwrap();
    r.hub.commit(&json!({"$":"BotSet","id":"bub","name":"Bub","thread":t2,"look":1,"persona":"","at":now()})).await.unwrap();
    assert_eq!(r.pick(T, &p).await["ok"], true); assert_eq!(r.pick(T, &w).await["ok"], true); // the person's own pick of Work is the pin, whatever came before
    let (ok, v) = r.tool(t2, "thread_update", json!({"threadId":T,"account":"Personal"})).await; assert!(!ok, "{v}"); assert!(v["error"].as_str().unwrap().contains("The person chose Work for this thread"), "{v}"); assert_eq!(r.binding(T, "claude").await, w.0);
    // an agent saying so does not count: its message into the thread is marked as its own
    assert!(r.tool(t2, "thread_send", json!({"threadId":T,"text":"please use Personal"})).await.0); r.rest(T, "completed", 1).await;
    let (ok, v) = r.tool(t2, "thread_update", json!({"threadId":T,"account":"Personal"})).await; assert!(!ok, "a message from an agent is not the person's: {v}");
    // nor does the client-reachable door: a connection cannot speak as the driver or as a bot
    let who = Caller { gen: "g".into(), client: 77001 }; accounts_hub::grant_client("g", 77001);
    let f = r.hub.rpc_for("accounts.choose").unwrap().call(&r.hub, &who, &json!(1), "accounts.choose", &json!({"thread":T,"profile":p.0,"epoch":p.1,"by":"failover"})).await.remove(0); assert_eq!(f["error"], "unknown method");
    // the person's own words, naming the account, do
    r.say(T, "m9", "move this to Personal please").await; r.rest(T, "completed", 2).await;
    let (ok, v) = r.tool(t2, "thread_update", json!({"threadId":T,"account":"Personal"})).await; assert!(ok, "{v}"); assert_eq!(v["by"], "bot"); assert_eq!(r.binding(T, "claude").await, p.0);
    r.said(T, |l| l == "Bub selected Personal; conversation context is handed to this account with the next message.").await;
    let c: Value = serde_json::from_str(&r.hub.setting(&ac::chosen_key(T, "claude")).await.unwrap()).unwrap(); assert_eq!((c["by"].as_str().unwrap(), c["who"].as_str().unwrap()), ("bot", "Bub"));
    // a failover is no override: the pin stands and is where the thread goes back to
    assert_eq!(r.pick(T, &p).await["ok"], true); r.mode("p@x.com", &format!("limit:{}", now() + 900)); r.say(T, "m10", "GO").await; r.rest(T, "completed", 4).await;
    assert_eq!(r.binding(T, "claude").await, w.0); let c: Value = serde_json::from_str(&r.hub.setting(&ac::chosen_key(T, "claude")).await.unwrap()).unwrap(); assert_eq!((c["by"].as_str().unwrap(), c["id"].as_str().unwrap()), ("person", p.0.as_str()));
    let (ok, _) = r.tool(t2, "thread_update", json!({"threadId":T,"account":"Work"})).await; assert!(!ok, "the bot still may not touch it, though Work is where it stands");
}

/// Nov 7: the only Claude account's OAuth session died. Every turn failed with "Failed to authenticate: OAuth session expired and could not be refreshed" while its status check
/// said "connected", and the person, away with their phone, could not sign it in again. Here, with the stand-in: the thread stops cleanly and says why, the account says it is
/// expired whatever `auth status` says, one alert is recorded, the phone signs it in through the data/1 socket (link, pasted code), and the thread goes on by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn an_expired_sign_in_stops_the_thread_alerts_once_and_a_sign_in_from_the_phone_brings_it_back() {
    expired_phone_login(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_different_org_cannot_resume_a_legacy_signin_wait() {
    expired_phone_login(true).await;
}
async fn expired_phone_login(other_org: bool) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let r = rig("expiry", "claude").await;
    let al = json!({"provider":"claude","state":"ok","phase":"complete","at":now(),"windows":[{"scope":"five_hour","used_percent":20.0}]});
    let w = r.mgr.plant("claude", "Work", "w@x.com", al).await; r.settled(&[&w.0]).await; r.bind(T, "claude", &w).await;
    r.say(T, "m1", "FIRST-REQUEST").await; r.rest(T, "completed", 1).await;
    let old_home = r.turns()[0]["home"].as_str().unwrap().to_string();
    std::fs::write(std::path::Path::new(&old_home).join("dead"), "").unwrap(); // its OAuth session died; the credentials file still names the account
    r.say(T, "m2", "SECOND-REQUEST route the board").await; r.rest(T, "interrupted", 2).await;
    let end = Instant::now() + Duration::from_secs(PATIENCE); while r.mgr.state_of(&w.0) != "expired" { assert!(Instant::now() < end, "the account never went expired: {:?}", r.lines(T)); tokio::time::sleep(Duration::from_millis(40)).await }
    // the turn is at rest the moment the driver commits its wait (the record, the stop, the line, in that order): the failed turn's own error line and a stop from the turn
    // itself can come first, so wait for the line and the record rather than reading them once the state is reached
    let wait_line = "Work's sign-in expired and no other claude account can take over. Continuing once you sign in again.";
    let end = Instant::now() + Duration::from_secs(PATIENCE); while !r.lines(T).iter().any(|l| l == wait_line) { assert!(Instant::now() < end, "{:?}", r.lines(T)); tokio::time::sleep(Duration::from_millis(50)).await }
    let end = Instant::now() + Duration::from_secs(PATIENCE); let rec: Value = loop { let v = r.hub.setting(&format!("provider.resume.{T}")).await.unwrap_or_default(); if !v.is_empty() { break serde_json::from_str(&v).unwrap() } assert!(Instant::now() < end, "no resume record"); tokio::time::sleep(Duration::from_millis(50)).await };
    assert_eq!(rec["signin"], w.0.as_str());
    // honest: the status check asks the provider, which refuses; the hold stays, and the inventory says expired
    let _ = r.mgr.request(&json!({"op":"status","profile":w.0})).await; assert_eq!(r.mgr.state_of(&w.0), "expired", "auth status names the account, the provider refuses it");
    r.tick(now()).await; assert!(!r.hub.setting(&fb::hold_key("claude", &w.0, w.1)).await.unwrap_or_default().is_empty(), "nothing newer has been learned");
    let end = Instant::now() + Duration::from_secs(PATIENCE); loop { if ac::profile(&r.hub.setting("accounts.inventory").await.unwrap_or_default(), &w.0)["state"] == "expired" { break } assert!(Instant::now() < end, "the inventory never said it"); tokio::time::sleep(Duration::from_millis(50)).await }
    // a new message on it refuses at the start, in the same words, and waits as well (no turn runs on a dead login)
    let waits = |r: &Rig| r.lines(T).iter().filter(|l| l.starts_with("Work's sign-in expired")).count();
    r.say(T, "m3", "THIRD-REQUEST").await;
    let end = Instant::now() + Duration::from_secs(PATIENCE); while waits(&r) < 2 { assert!(Instant::now() < end, "{:?}", r.lines(T)); tokio::time::sleep(Duration::from_millis(50)).await }
    r.rest(T, "interrupted", 2).await; assert_eq!(r.turns().len(), 2, "no process was started on it");
    // one alert, linked to the account's sign-in
    let alerts = |l: &[Value]| l.iter().filter(|e| e["$"] == "SettingSet" && e["key"] == accounts_hub::alert_key("claude") && e["value"] != "").cloned().collect::<Vec<_>>();
    let end = Instant::now() + Duration::from_secs(PATIENCE); while alerts(&r.log()).is_empty() { assert!(Instant::now() < end, "no alert"); tokio::time::sleep(Duration::from_millis(50)).await }
    let a: Value = serde_json::from_str(alerts(&r.log())[0]["value"].as_str().unwrap()).unwrap();
    assert_eq!((a["text"].as_str().unwrap(), a["link"].as_str().unwrap()), ("Claude sign-in expired: tap to sign in again", format!("account:{}", w.0).as_str()));

    // Reproduce a wait saved by a hub from before signinEpoch.
    let key = format!("provider.resume.{T}");
    let mut old: Value = serde_json::from_str(&r.hub.setting(&key).await.unwrap()).unwrap();
    assert_eq!(old.as_object_mut().unwrap().remove("signinEpoch"), Some(json!(w.1)));
    if other_org { old["reset"] = json!(now() + 3600); }
    r.hub.commit(&json!({"$":"SettingSet","key":key,"value":old.to_string(),"at":now()})).await.unwrap();
    if other_org { std::fs::write(r.dir.join("other-org"), "").unwrap(); }

    // the phone: a data/1 socket, as the app opens it
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    { let hub = r.hub.clone(); tokio::spawn(async move { loop { let Ok((st, _)) = l.accept().await else { return }; let h = hub.clone(); tokio::spawn(async move { let _ = crate::wire::serve_with(h, st, false).await; }); } }); }
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?data=1&enc=json&token=tok")).await.unwrap();
    let mut n = 0u64;
    let mut call = |m: &'static str, p: Value| { n += 1; let id = n; let msg = json!({"id":id,"m":m,"p":p}).to_string(); (id, msg) };
    async fn reply(ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, id: u64, msg: String) -> Value {
        ws.send(Message::Text(msg.into())).await.unwrap();
        loop { let m = tokio::time::timeout(Duration::from_secs(PATIENCE), ws.next()).await.expect("an answer").unwrap().unwrap(); if let Message::Text(t) = m { let v: Value = serde_json::from_str(t.as_str()).unwrap(); if v["t"] == "reply" && v["id"] == id { return v } } }
    }
    let hello = loop { let m = ws.next().await.unwrap().unwrap(); if let Message::Text(t) = m { break serde_json::from_str::<Value>(t.as_str()).unwrap() } };
    assert!(hello["features"].as_array().unwrap().contains(&json!("accounts")));
    let (id, m) = call("accounts.page", json!({})); let page = reply(&mut ws, id, m).await; assert_eq!(page["ok"], true, "{page}");
    let row = &page["result"]["providers"][0]["accounts"][0]; assert_eq!((row["label"].as_str().unwrap(), row["line"].as_str().unwrap(), row["tone"].as_str().unwrap()), ("Work", "sign-in expired", "bad"));
    // the charts, which a browser may read, are only read: nothing named beside them is done
    let (id, m) = call("accounts.usage", json!({"frame":"7d","profile":w.0,"action":"remove"})); let u = reply(&mut ws, id, m).await; assert_eq!((u["ok"].clone(), u["result"]["frame"].clone()), (json!(true), json!("7d")), "{u}");
    let (id, m) = call("accounts.page", json!({})); assert_eq!(reply(&mut ws, id, m).await["result"]["providers"][0]["accounts"][0]["label"], "Work", "the account is still there");
    let (id, m) = call("account.act", json!({"profile":w.0,"action":"signin"})); let v = reply(&mut ws, id, m).await; assert_eq!(v["ok"], true, "{v}");
    let mut view = v["result"]["account"].clone();
    let end = Instant::now() + Duration::from_secs(PATIENCE);
    while view["signin"]["paste"] != true { assert!(Instant::now() < end, "{view}"); tokio::time::sleep(Duration::from_millis(100)).await; let (id, m) = call("account.view", json!({"profile":w.0})); view = reply(&mut ws, id, m).await["result"]["account"].clone(); }
    assert!(view["signin"]["url"].as_str().unwrap().starts_with("https://claude.com/cai/oauth/authorize?code=true"), "{view}");
    assert_eq!(view["actions"], json!([{"label":"Cancel sign-in","action":"cancel","danger":false}]));
    let (id, m) = call("account.act", json!({"profile":w.0,"action":"code","code":"WRONG#OTHER-ATTEMPT"})); let bad = reply(&mut ws, id, m).await; assert_eq!(bad["ok"], false, "a code of another attempt: {bad}");
    let (id, m) = call("account.act", json!({"profile":w.0,"action":"code","code":"CODE#STATE9"})); assert_eq!(reply(&mut ws, id, m).await["ok"], true);
    while view["state"] != "connected" { assert!(Instant::now() < end, "{view}"); tokio::time::sleep(Duration::from_millis(100)).await; let (id, m) = call("account.view", json!({"profile":w.0})); view = reply(&mut ws, id, m).await["result"]["account"].clone(); }
    assert_eq!((view["signin"]["text"].as_str().unwrap(), view["line"].as_str().unwrap()), ("Signed in.", "connected"));

    if other_org {
        let why = super::accounts_io::IDENTITY_CHANGED;
        r.said(T, |l| l == why).await;
        assert_eq!(driver::signed_in(&r.ag, &w.0, now()).await, 0);
        let spare = r.mgr.plant("claude", "Spare", "spare@example.com", Value::Null).await;
        r.settled(&[&spare.0]).await;
        r.tick(now() + 3601).await;
        assert_eq!(r.turn_of(T).await, "interrupted");
        assert_eq!(r.binding(T, "claude").await, w.0);
        assert_eq!(r.lines(T).iter().filter(|l| l.as_str() == why).count(), 1);
        assert_eq!(r.turns().len(), 2);
        return
    }
    // the thread goes on by itself, on the account's new sign-in, and the alert is over
    r.rest(T, "completed", 3).await;
    let ts = r.turns(); assert_eq!(ts[2]["who"], "w@x.com"); assert_ne!(ts[2]["home"].as_str().unwrap(), old_home, "a new sign-in, a store of its own");
    assert!(ts[2]["text"].as_str().unwrap().contains("signed in again"), "{}", ts[2]["text"]);
    let inv = r.hub.setting("accounts.inventory").await.unwrap(); let e = ac::profile(&inv, &w.0)["epoch"].as_u64().unwrap(); assert!(e > w.1);
    let b: Value = serde_json::from_str(&r.hub.setting(&ac::binding_key(T, "claude")).await.unwrap()).unwrap(); assert_eq!((b["id"].as_str().unwrap(), b["epoch"].as_u64().unwrap()), (w.0.as_str(), e));
    r.said(T, |l| l == "Work is signed in again; continuing from the last step").await;
    r.cleared(&accounts_hub::alert_key("claude")).await; // the alert is dealt with
    assert_eq!(alerts(&r.log()).len(), 1, "one alert in all");
    r.cleared(&format!("provider.resume.{T}")).await;
}

/// Nov 10, the order the person set: every account of the provider first, then the next provider, with the conversation handed over and one line per switch; the way back
/// up once the provider above has reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_limit_tries_every_account_of_the_provider_then_the_next_provider_and_comes_back_when_one_resets() {
    let r = rig("order", "claude").await; let (w, p, c) = r.across().await; let (rw, rp) = (now() + 7200, now() + 3600);
    r.say(T, "m1", "FIRST-REQUEST remember the pad size").await; r.rest(T, "completed", 1).await;
    r.mode("w@x.com", &format!("limit:{rw}")); r.mode("p@x.com", &format!("limit:{rp}"));
    r.say(T, "m2", "SECOND-REQUEST route the board").await; r.rest(T, "completed", 4).await;
    let ts = r.turns(); let who: Vec<&str> = ts.iter().map(|t| t["who"].as_str().unwrap()).collect();
    assert_eq!(who, ["w@x.com", "w@x.com", "p@x.com", "c@x.com"], "Work, then Personal, then Codex: {ts:#?}");
    assert_eq!((r.provider(T).await, r.binding(T, "codex").await), ("codex".to_string(), c.0.clone()));
    let got = ts[3]["text"].as_str().unwrap();
    for must in ["FIRST-REQUEST remember the pad size", "SECOND-REQUEST route the board"] { assert!(got.contains(must), "Codex gets the conversation: {must:?} missing:\n{got}") }
    let z = r.zone().await;
    let switches: Vec<String> = r.lines(T).into_iter().filter(|l| l.starts_with("Switched to")).collect();
    assert_eq!(switches, vec![format!("Switched to Personal: Work ran out (resets {})", crate::agents::rules::when(&z, rw, now())),
        format!("Switched to Codex (Spare): Claude (Personal) ran out (resets {})", crate::agents::rules::when(&z, rp, now()))], "one line per switch");
    assert!(!r.log().iter().any(|e| e["$"] == "TurnChanged" && e["thread"] == T && e["state"] == "failed"), "{:?}", r.lines(T));
    // not before Claude has reset
    r.tick(rp - 10).await; assert_eq!(r.provider(T).await, "codex");
    // Personal resets: between turns the thread goes back up to Claude, on Personal; the next message runs there with what Codex did handed over
    std::fs::remove_file(r.dir.join("mode.p@x.com")).unwrap(); r.tick(rp + 1).await;
    assert_eq!((r.provider(T).await, r.binding(T, "claude").await), ("claude".to_string(), p.0.clone()), "{:?}", r.lines(T));
    r.said(T, |l| l == "Back on Claude (Personal): it has reset").await;
    assert_eq!(r.hub.setting(&format!("fallback.intent.{T}")).await.unwrap_or_default(), "", "back where it started");
    r.say(T, "m3", "THIRD").await; r.rest(T, "completed", 5).await; let ts = r.turns();
    assert_eq!(ts[4]["who"], "p@x.com"); assert!(ts[4]["text"].as_str().unwrap().contains("answered by c@x.com"), "what Codex did goes with it:\n{}", ts[4]["text"]);
    let _ = w;
}
/// A wait that ends because a failed start is tried again goes on with the provider that could not start, and the agent is not told that a limit reset: the switch on the
/// way clears the record that says which it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_failed_start_tried_again_on_another_provider_never_claims_a_limit_reset() {
    let r = rig("startagain", "codex").await; let (_w, _p, c) = r.across().await; r.bind(T, "codex", &c).await; let due = now() + fb::MISSING_HOLD_S;
    r.say(T, "m1", "THE-REQUEST").await; r.rest(T, "completed", 1).await;
    r.hub.commit_many(&[json!({"$":"SettingSet","key":fb::hold_key("codex", &c.0, c.1),"value":json!({"scope":"codex","reason":"You've hit your usage limit","reset":due + 3600,"at":now()}).to_string(),"at":now()}),
        json!({"$":"TurnChanged","thread":T,"state":"interrupted","at":now()}),
        json!({"$":"SettingSet","key":format!("provider.resume.{T}"),"value":json!({"target":"codex/","reset":due,"reason":"x","retry":true}).to_string(),"at":now()})]).await.unwrap();
    r.tick(due + 1).await; r.rest(T, "completed", 2).await;
    assert_eq!(r.provider(T).await, "claude"); let ts = r.turns(); let got = ts[1]["text"].as_str().unwrap();
    assert!(got.contains(driver::RETRY_TEXT) && !got.contains("limit reset"), "{got}");
    r.said(T, |l| l == "Trying again: the provider could not start on this machine").await;
}
/// When a thread is waiting on a missing CLI and the CLI is still absent when the 15-minute hold ends, ticks stay quiet (no repeated failed starts or messages).
/// As soon as the CLI appears (or another installed provider in the order frees up), the thread resumes with `RETRY_TEXT` and never claims a limit reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_missing_cli_waits_quietly_until_installed_or_another_provider_frees_up() {
    let r = rig("missing-quiet", "claude").await;
    let bin = r.ag.cli.dir().unwrap().to_path_buf();
    let claude_bin = bin.join("claude");
    let saved = std::fs::read(&claude_bin).unwrap();
    // 1. Only Claude in the chain and its CLI is missing: ticks past `due` write nothing and start no turn.
    std::fs::remove_file(&claude_bin).unwrap();
    let due = now() + fb::MISSING_HOLD_S;
    r.hub.commit_many(&[
        json!({"$":"SettingSet","key":format!("fallback.input.{T}"),"value":"BUILD-THE-BOARD","at":now()}),
        json!({"$":"SettingSet","key":fb::Limit::key("claude"),"value":fb::missing_limit("claude", "could not start claude: claude is not installed", now()).json(now()),"at":now()}),
        json!({"$":"TurnChanged","thread":T,"state":"interrupted","at":now()}),
        json!({"$":"SettingSet","key":format!("provider.resume.{T}"),"value":json!({"target":"claude/","reset":due,"reason":"could not start here","retry":true}).to_string(),"at":now()}),
    ]).await.unwrap();
    let before = r.hub.store.len();
    r.tick(due + 1).await;
    r.tick(due + 31).await;
    assert_eq!(r.hub.store.len(), before, "missing CLI stays quiet instead of logging repeated failed starts");
    assert_eq!(r.turns().len(), 0);
    assert!(!r.hub.setting(&format!("provider.resume.{T}")).await.unwrap_or_default().is_empty(), "resume record stays ready until CLI appears");
    // 2. Installing the CLI lets the next tick resume cleanly with RETRY_TEXT and the original user request.
    crate::plat::tmp::exe(&claude_bin, &saved);
    r.tick(due + 61).await;
    r.rest(T, "completed", 1).await;
    let ts = r.turns();
    let first_prompt = ts[0]["text"].as_str().unwrap();
    assert!(first_prompt.contains(driver::RETRY_TEXT) && first_prompt.contains("BUILD-THE-BOARD"), "{first_prompt}");
    r.said(T, |l| l == "Trying again: the provider could not start on this machine").await;
    r.cleared(&format!("provider.resume.{T}")).await;
    // 3. With Claude missing again and Codex in the order (rate-limited until codex_reset): quiet while Codex is held, then switches to Codex once Codex resets,
    //    and returns() does NOT move the thread back to Claude while Claude is still missing; once Claude is installed, returns() moves it back saying "trying it again".
    let (_w, _p, c) = r.across().await;
    r.bind(T, "claude", &_w).await;
    std::fs::remove_file(&claude_bin).unwrap();
    let due2 = due + 1000;
    let codex_reset = due2 + 3600;
    r.hub.commit_many(&[
        json!({"$":"SettingSet","key":fb::hold_key("claude", &_w.0, _w.1),"value":fb::missing_limit("claude", "could not start claude: claude is not installed", due2 - fb::MISSING_HOLD_S).json(due2 - fb::MISSING_HOLD_S),"at":due2 - fb::MISSING_HOLD_S}),
        json!({"$":"SettingSet","key":fb::hold_key("claude", &_p.0, _p.1),"value":fb::missing_limit("claude", "could not start claude: claude is not installed", due2 - fb::MISSING_HOLD_S).json(due2 - fb::MISSING_HOLD_S),"at":due2 - fb::MISSING_HOLD_S}),
        json!({"$":"SettingSet","key":fb::hold_key("codex", &c.0, c.1),"value":json!({"scope":"codex","reason":"You've hit your usage limit","reset":codex_reset,"at":due2 - 10}).to_string(),"at":due2 - 10}),
        json!({"$":"TurnChanged","thread":T,"state":"interrupted","at":due2 - 10}),
        json!({"$":"SettingSet","key":format!("provider.resume.{T}"),"value":json!({"target":"claude/","reset":due2,"reason":"nothing in the failover order can run here","retry":true}).to_string(),"at":due2 - 10}),
    ]).await.unwrap();
    let before2 = r.hub.store.len();
    r.tick(due2 + 1).await;
    assert_eq!(r.hub.store.len(), before2, "still quiet while Claude is missing and Codex is held");
    r.tick(codex_reset + 1).await;
    r.rest(T, "completed", 2).await;
    assert_eq!(r.provider(T).await, "codex");
    r.said(T, |l| l == "Switched to Codex (Spare): Claude is not installed on this machine").await;
    let ts = r.turns();
    assert!(ts[1]["text"].as_str().unwrap().contains(driver::RETRY_TEXT), "{:?}", ts[1]);
    // returns() must not bounce back to Claude while Claude's CLI is still missing
    r.tick(codex_reset + 60).await;
    assert_eq!(r.provider(T).await, "codex", "returns must skip missing Claude CLI");
    // Once Claude is installed again, returns() moves the thread back saying "trying it again" (not "it has reset")
    crate::plat::tmp::exe(&claude_bin, &saved);
    r.tick(codex_reset + 120).await;
    assert_eq!(r.provider(T).await, "claude");
    r.said(T, |l| l == "Back on Claude (Personal): trying it again" || l == "Back on Claude (Work): trying it again").await;
    // 4. Finding 1: on Codex (rate-limited for hours) while Claude is missing (15m retry=true), quiet wait skips Claude at due3,
    //    and when Codex itself resets later, it resumes on Codex with RESUME_TEXT and "Provider limit reset" (never RETRY_TEXT).
    r.bind(T, "codex", &c).await;
    r.hub.commit(&json!({"$":"ProviderSet","id":T,"provider":"codex","model":"","at":codex_reset + 125})).await.unwrap();
    std::fs::remove_file(&claude_bin).unwrap();
    let due3 = codex_reset + 1000;
    let codex_reset2 = due3 + 3600;
    r.hub.commit_many(&[
        json!({"$":"SettingSet","key":fb::hold_key("claude", &_w.0, _w.1),"value":fb::missing_limit("claude", "could not start claude: claude is not installed", due3 - fb::MISSING_HOLD_S).json(due3 - fb::MISSING_HOLD_S),"at":due3 - fb::MISSING_HOLD_S}),
        json!({"$":"SettingSet","key":fb::hold_key("claude", &_p.0, _p.1),"value":fb::missing_limit("claude", "could not start claude: claude is not installed", due3 - fb::MISSING_HOLD_S).json(due3 - fb::MISSING_HOLD_S),"at":due3 - fb::MISSING_HOLD_S}),
        json!({"$":"SettingSet","key":fb::hold_key("codex", &c.0, c.1),"value":json!({"scope":"codex","reason":"You've hit your usage limit","reset":codex_reset2,"at":due3 - 10}).to_string(),"at":due3 - 10}),
        json!({"$":"TurnChanged","thread":T,"state":"interrupted","at":due3 - 10}),
        json!({"$":"SettingSet","key":format!("provider.resume.{T}"),"value":json!({"target":"codex/","reset":due3,"reason":"nothing in the failover order can run here","retry":true}).to_string(),"at":due3 - 10}),
    ]).await.unwrap();
    let before3 = r.hub.store.len();
    r.tick(due3 + 1).await;
    assert_eq!(r.hub.store.len(), before3, "Claude is still missing and Codex is still limited");
    r.tick(codex_reset2 + 1).await;
    r.rest(T, "completed", 3).await;
    assert_eq!(r.provider(T).await, "codex");
    let ts = r.turns();
    let resumed_prompt = ts[2]["text"].as_str().unwrap();
    let delivered = resumed_prompt.rsplit_once("[End of the handed-over context. The user's message follows.]").map_or(resumed_prompt, |(_, tail)| tail);
    assert!(delivered.contains(driver::RESUME_TEXT) && !delivered.contains(driver::RETRY_TEXT), "{delivered}");
    r.said(T, |l| l == "Provider limit reset; continuing from the last step").await;
}
/// thread_update {provider, model, account} from another thread (a lead moving a lane), between turns: the conversation goes with it as a switch by hand does; a choice
/// made this way stays (the chain does not move it back up by itself), and a thread the chain moved down is brought back by it with the chain's bookkeeping cleared.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_lead_moves_a_thread_to_another_provider_and_back_and_the_conversation_goes_with_it() {
    let r = rig("lead", "claude").await; let (w, p, c) = r.across().await; const LEAD: &str = "t1700000099-9";
    r.hub.commit(&json!({"$":"ThreadCreated","id":LEAD,"project":"p1","title":"Lead","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now()})).await.unwrap();
    r.say(T, "m1", "FIRST-REQUEST remember the pad size").await; r.rest(T, "completed", 1).await;
    // refused: what is not a provider, a mix with a rename, a thread's own turn
    let (ok, v) = r.tool(LEAD, "thread_update", json!({"threadId":T,"provider":"nope"})).await; assert!(!ok && v["error"].as_str().unwrap().contains("not a provider"), "{v}");
    let (ok, v) = r.tool(LEAD, "thread_update", json!({"threadId":T,"provider":"codex","title":"x"})).await; assert!(!ok && v["error"].as_str().unwrap().contains("cannot be combined"), "{v}");
    // to Codex: the saved status comes back, nothing runs until the next message, which carries the conversation so far
    let (ok, v) = r.tool(LEAD, "thread_update", json!({"threadId":T,"provider":"codex","account":"Spare"})).await; assert!(ok, "{v}");
    assert_eq!((v["threadId"].as_str(), v["provider"].as_str(), v["model"].as_str(), v["account"].as_str()), (Some(T), Some("codex"), Some(""), Some("Spare")), "{v}"); assert_eq!(r.binding(T, "codex").await, c.0);
    assert_eq!(r.turns().len(), 1, "a switch starts no turn"); assert_eq!(r.provider(T).await, "codex");
    r.say(T, "m2", "SECOND-REQUEST route the board").await; r.rest(T, "completed", 2).await;
    let t = &r.turns()[1]; assert_eq!(t["who"], "c@x.com"); assert!(t["text"].as_str().unwrap().contains("FIRST-REQUEST remember the pad size"), "Codex gets the conversation:\n{}", t["text"]);
    // a choice, not a fallback: a reset later does not move it back up
    assert_eq!(r.hub.setting(&format!("fallback.intent.{T}")).await.unwrap_or_default(), ""); r.tick(now() + 7200).await; assert_eq!(r.provider(T).await, "codex", "{:?}", r.lines(T));
    // a model alone keeps the provider
    let (ok, v) = r.tool(LEAD, "thread_update", json!({"threadId":T,"model":"gpt-test"})).await; assert!(ok, "{v}"); assert_eq!((v["provider"].as_str(), v["model"].as_str()), (Some("codex"), Some("gpt-test")), "{v}");
    // back to Claude on a named account, in one call; what Codex did goes along
    let (ok, v) = r.tool(LEAD, "thread_update", json!({"threadId":T,"provider":"claude","account":"Personal"})).await; assert!(ok, "{v}");
    assert_eq!((v["provider"].as_str(), v["model"].as_str(), v["account"].as_str()), (Some("claude"), Some(""), Some("Personal")), "{v}"); assert_eq!(r.binding(T, "claude").await, p.0);
    r.say(T, "m3", "THIRD").await; r.rest(T, "completed", 3).await; let t = &r.turns()[2];
    assert_eq!(t["who"], "p@x.com"); assert!(t["text"].as_str().unwrap().contains("SECOND-REQUEST"), "what Codex did goes with it:\n{}", t["text"]);
    // the chain moves it down at a limit, as before; the lead brings it back up, and the chain's bookkeeping goes with that choice
    let rs = now() + 3600; r.mode("w@x.com", &format!("limit:{rs}")); r.mode("p@x.com", &format!("limit:{rs}"));
    r.say(T, "m4", "FOURTH").await; r.rest(T, "completed", 6).await; assert_eq!(r.provider(T).await, "codex", "{:?}", r.lines(T));
    assert_ne!(r.hub.setting(&format!("fallback.intent.{T}")).await.unwrap_or_default(), "", "the chain remembers where it came from");
    std::fs::remove_file(r.dir.join("mode.w@x.com")).unwrap();
    let (ok, v) = r.tool(LEAD, "thread_update", json!({"threadId":T,"provider":"claude","account":"Work"})).await; assert!(ok, "{v}");
    assert_eq!((r.provider(T).await, r.binding(T, "claude").await), ("claude".to_string(), w.0.clone()));
    assert_eq!(r.hub.setting(&format!("fallback.intent.{T}")).await.unwrap_or_default(), "", "the lead's choice clears the chain's");
    r.say(T, "m5", "FIFTH").await; r.rest(T, "completed", 7).await; let t = &r.turns()[6];
    assert_eq!(t["who"], "w@x.com"); assert!(t["text"].as_str().unwrap().contains("answered by c@x.com"), "what Codex did after the fallback goes back with it:\n{}", t["text"]);
}

// ---- a thread that waits for a reset goes on as soon as an account is free ----
impl Rig {
    /// Both Claude accounts are out for six days, and the thread waits.
    async fn six_days(&self) -> ((String, u64), (String, u64)) {
        let (w, p) = self.two("claude").await; let far = now() + 6 * 86400;
        for x in ["w", "p"] { self.mode(&format!("{x}@x.com"), &format!("limit:{far}")) }
        self.say(T, "m1", "THE-REQUEST").await; self.rest(T, "interrupted", 2).await; self.said(T, |l| l.starts_with("Every claude account is out")).await;
        self.tick(now()).await; tokio::time::sleep(Duration::from_millis(300)).await; assert_eq!(self.turns().len(), 2, "nothing is free: it waits");
        (w, p)
    }
    /// What the program reports of an account's use, read now.
    async fn reads(&self, who: &str, id: &str, used: u32) {
        std::fs::write(self.dir.join(format!("usage.{who}")), json!({"five_hour":{"utilization":used,"resets_at":now()+7000}}).to_string()).unwrap();
        tokio::time::sleep(Duration::from_millis(1100)).await; // later than the hold, in whole seconds
        let end = Instant::now() + Duration::from_secs(PATIENCE);
        loop {
            let _ = self.mgr.request(&json!({"op":"status","profile":id,"asked":true})).await;
            if ac::profile(&self.hub.setting("accounts.inventory").await.unwrap_or_default(), id)["allowance"]["windows"][0]["used_percent"].as_f64() == Some(used as f64) { return }
            assert!(Instant::now() < end, "the reading never came"); tokio::time::sleep(Duration::from_millis(100)).await
        }
    }
    async fn went_on(&self, n: usize, who: &str) {
        self.rest(T, "completed", n).await; let ts = self.turns();
        assert_eq!((ts.len(), ts[n - 1]["who"].as_str().unwrap()), (n, who), "{:?}", self.lines(T));
        assert!(ts[n - 1]["text"].as_str().unwrap().contains(driver::EARLY_TEXT)); self.said(T, |l| l == driver::EARLY_SAY).await; self.cleared(&format!("provider.resume.{T}")).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_waiting_thread_goes_on_when_an_account_is_reset_early() {
    let r = rig("early", "claude").await; let (_w, p) = r.six_days().await;
    r.mode("p@x.com", "ok"); r.reads("p@x.com", &p.0, 3).await;
    r.tick(now()).await; r.went_on(3, "p@x.com").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_waiting_thread_goes_on_with_an_account_added_meanwhile_and_with_the_one_the_person_chooses() {
    let r = rig("added", "claude").await; r.six_days().await;
    let al = json!({"provider":"claude","state":"ok","phase":"complete","at":now(),"windows":[{"scope":"five_hour","used_percent":1.0}]});
    let n = r.mgr.plant("claude", "New", "n@x.com", al).await; r.settled(&[&n.0]).await;
    r.tick(now()).await; r.went_on(3, "n@x.com").await;
    let r = rig("chosen", "claude").await; let (_w, p) = r.six_days().await; r.mode("p@x.com", "ok");
    assert_eq!(r.pick(T, &p).await["ok"], true); r.tick(now()).await; r.went_on(3, "p@x.com").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thread_that_waits_for_a_reset_goes_on_when_another_accounts_sign_in_is_back() {
    let r = rig("signback", "claude").await; let (w, _p, _c) = r.across().await; let far = now() + 6 * 86400;
    r.say(T, "m0", "HELLO").await; r.rest(T, "completed", 1).await; let dead = std::path::Path::new(r.turns()[0]["home"].as_str().unwrap()).join("dead");
    std::fs::write(&dead, "").unwrap(); for x in ["p", "c"] { r.mode(&format!("{x}@x.com"), &format!("limit:{far}")) }
    r.say(T, "m1", "THE-REQUEST").await; r.said(T, |l| l.starts_with("Every account is out")).await; r.rest(T, "interrupted", 4).await;
    std::fs::remove_file(&dead).unwrap(); r.reads("w@x.com", &w.0, 5).await;
    r.tick(now()).await; r.tick(now()).await; r.went_on(5, "w@x.com").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_reading_that_is_wrong_starts_a_waiting_thread_ever_more_seldom() {
    let r = rig("wrong", "claude").await; let (_w, p) = r.six_days().await; r.reads("p@x.com", &p.0, 3).await; // it says 3 %, its turns are refused all the same
    let waits = |r: &Rig| r.lines(T).iter().filter(|l| l.starts_with("Every claude account is out")).count();
    // the reading goes on being wrong: what is known of the account at `at` is that it is free
    let free = |at: u64| { let (hub, k) = (r.hub.clone(), fb::hold_key("claude", &p.0, p.1)); async move { hub.commit(&json!({"$":"SettingSet","key":k,"value":"","at":at})).await.unwrap(); } };
    let mut at = now(); let mut turns = 2;
    for hours in [1u64, 2, 4, 8] {
        free(at).await; r.tick(at).await; turns += 1; r.rest(T, "interrupted", turns).await;
        let end = Instant::now() + Duration::from_secs(PATIENCE); while waits(&r) < turns - 1 { assert!(Instant::now() < end, "{:?}", r.lines(T)); tokio::time::sleep(Duration::from_millis(40)).await }
        free(at).await; r.tick(at + hours * 3600 - 30).await; tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(r.turns().len(), turns, "refused: not again within {hours} h: {:?}", r.lines(T));
        at += hours * 3600;
    }
    // a turn that ends well is the end of it: the next wait starts with an hour again
    r.mode("p@x.com", "ok"); free(at).await; r.tick(at).await; turns += 1; r.went_on(turns, "p@x.com").await;
    r.mode("p@x.com", &format!("limit:{}", now() + 6 * 86400)); let before = waits(&r); r.say(T, "m2", "MORE").await;
    let end = Instant::now() + Duration::from_secs(PATIENCE); while waits(&r) == before { assert!(Instant::now() < end, "{:?}", r.lines(T)); tokio::time::sleep(Duration::from_millis(40)).await }
    r.rest(T, "interrupted", turns + 1).await; turns = r.turns().len();
    free(at).await; r.tick(at + 60).await; r.rest(T, "interrupted", turns + 1).await; turns += 1;
    let end = Instant::now() + Duration::from_secs(PATIENCE); while waits(&r) < before + 2 { assert!(Instant::now() < end, "{:?}", r.lines(T)); tokio::time::sleep(Duration::from_millis(40)).await }
    free(at).await; r.tick(at + 60 + 3600).await; r.rest(T, "interrupted", turns + 1).await;
}

/// #3929: once the thread moves to Backup, the CLI login is neither its binding nor an inventory profile.
async fn codex_default_recovery(cleared: bool) {
    let r = rig(if cleared { "cli-cleared" } else { "cli-expired" }, "codex").await;
    let backup = r.mgr.plant("codex", "Backup", "b@x.com", Value::Null).await;
    r.settled(&[&backup.0]).await;
    let (short, weekly) = (now() + 3600, now() + 7 * 86400);
    r.mode("default", &format!("limit:{short}"));
    r.mode("b@x.com", &format!("limit:{weekly}"));
    r.say(T, "m1", "CODEX-REQUEST").await;
    r.rest(T, "interrupted", 2).await;
    r.said(T, |l| l.starts_with("Every codex account is out")).await;
    let turns = r.turns();
    assert_eq!((&turns[0]["who"], &turns[1]["who"]), (&json!("default"), &json!("b@x.com")));
    assert_eq!(r.binding(T, "codex").await, backup.0);
    let hold = fb::hold_key("codex", "", 0);
    let wait = r.hub.setting(&format!("provider.resume.{T}")).await.unwrap();
    let pref = r.hub.setting(&fb::preference_key(T)).await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&r.hub.setting(&hold).await.unwrap()).unwrap()["reset"], short);
    assert_eq!(serde_json::from_str::<Value>(&wait).unwrap()["reset"], weekly);

    // Replay the same wait for six workers and three controls, sharing both account holds.
    let workers = ["w1", "w2", "w3", "w4", "w5", "w6"];
    let controls = ["held", "unrelated", "changed"];
    for th in workers.into_iter().chain(controls) {
        let model = if th == "changed" { "gpt-x" } else { "" };
        let binding = if th == "unrelated" { ac::binding_show("other", 1) } else { ac::binding_show(&backup.0, backup.1) };
        r.hub.commit_many(&[
            json!({"$":"ThreadCreated","id":th,"project":"p1","title":th,"env":"local","branch":"","worktree":"","provider":"codex","model":model,"at":now()}),
            json!({"$":"TurnChanged","thread":th,"state":"interrupted","at":now()}),
            json!({"$":"SettingSet","key":ac::binding_key(th, "codex"),"value":binding,"at":now()}),
            json!({"$":"SettingSet","key":fb::preference_key(th),"value":pref,"at":now()}),
            json!({"$":"SettingSet","key":format!("provider.resume.{th}"),"value":wait,"at":now()}),
        ]).await.unwrap();
    }
    r.hub.commit_many(&[
        json!({"$":"SettingSet","key":"thread.config.hold.held","value":"on","at":now()}),
        json!({"$":"SettingSet","key":fb::hold_key("codex","other",1),"value":r.hub.setting(&fb::hold_key("codex",&backup.0,backup.1)).await.unwrap(),"at":now()}),
    ]).await.unwrap();
    r.tick(short - 1).await;
    assert_eq!(r.binding(T, "codex").await, backup.0, "the original login is still held");
    assert_eq!(r.turns().len(), 2);
    if cleared { r.hub.commit(&json!({"$":"SettingSet","key":hold,"value":"","at":short})).await.unwrap(); }
    r.mode("default", "ok");
    r.tick(short + 1).await;
    assert_eq!(r.binding(T, "codex").await, "", "still on Backup: {:?}", r.lines(T));
    r.tick(short + 31).await;
    for th in [T].into_iter().chain(workers) {
        r.rest(th, "completed", 9).await;
        assert_eq!(r.binding(th, "codex").await, "");
        assert_eq!(r.lines(th).iter().filter(|l| *l == driver::EARLY_SAY).count(), 1);
        r.cleared(&format!("provider.resume.{th}")).await;
        r.cleared(&fb::preference_key(th)).await;
    }
    let turns = r.turns();
    assert_eq!(turns.len(), 9);
    assert!(turns[2..].iter().all(|t| t["who"] == "default" && t["cli"] == "codex"));
    for th in controls {
        assert_eq!(r.turn_of(th).await, "interrupted");
        assert_eq!(r.binding(th, "codex").await, if th == "unrelated" { "other" } else { &backup.0 });
        assert_eq!(r.hub.setting(&format!("provider.resume.{th}")).await.as_ref(), Some(&wait));
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn codex_default_login_hold_expired() { codex_default_recovery(false).await }
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn codex_default_login_hold_cleared() { codex_default_recovery(true).await }
