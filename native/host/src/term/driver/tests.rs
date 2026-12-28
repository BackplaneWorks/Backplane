//! The teach and task driver against a real Hub and the stand-in helper (see browser/tests.rs): requests, recorder events, saving, task runs and the pause.
use super::*;
use crate::{auth::Req, hub::Hub};
use super::super::browser::tests::hub_with_helper;
use std::time::{Duration, Instant};

fn caller() -> Caller { Caller { gen: "1".into(), client: 1 } }
async fn rpc(hub: &Arc<Hub>, m: &str, p: Value) -> Value { let h = hub.rpc_for(m).expect("handler"); h.call(hub, &caller(), &json!(7), m, &p).await.remove(0) }
async fn wait<F: FnMut() -> bool>(secs: u64, mut f: F) -> bool { let end = Instant::now() + Duration::from_secs(secs); while Instant::now() < end { if f() { return true } tokio::time::sleep(Duration::from_millis(25)).await } f() }
fn sent(log: &std::path::Path) -> Vec<Value> { std::fs::read_to_string(log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect() }
async fn setup(name: &str) -> (Arc<Hub>, Arc<Driver>, PathBuf, crate::plat::tmp::TempDir) {
    let (hub, d) = hub_with_helper(name).await; let log = d.join("standin.log"); (hub.clone(), get(&hub).unwrap(), log, d)
}

#[test] fn a_typed_address_may_hold_a_colon_after_its_host() {
    for (typed, url) in [
        ("example.com", "https://example.com"),
        ("en.wikipedia.org/wiki/Special:Search", "https://en.wikipedia.org/wiki/Special:Search"),
        ("example.com/a?t=12:30", "https://example.com/a?t=12:30"),
        ("example.com?next=http://x.org", "https://example.com?next=http://x.org"),
        ("example.com#a:b", "https://example.com#a:b"),
        ("example.com:8080/x", "http://example.com:8080/x"),
        ("example.com:8080?x=1", "http://example.com:8080?x=1"),
        ("localhost:3000/a:b", "http://localhost:3000/a:b"),
        ("localhost?a=b", "http://localhost?a=b"),
        ("app.localhost#section:1", "http://app.localhost#section:1"),
        ("127.0.0.1/a:b", "http://127.0.0.1/a:b"),
        ("127.example.com", "https://127.example.com"),
        ("0.0.0.0:3000/a:b", "http://0.0.0.0:3000/a:b"),
        ("[::1]:3000/x", "http://[::1]:3000/x"),
        ("[::1]/a:b", "http://[::1]/a:b"),
        ("[2001:db8::1]/a:b", "https://[2001:db8::1]/a:b"),
        ("[2001:db8::1]:8080/a:b", "http://[2001:db8::1]:8080/a:b"),
        ("https://example.com/a:b", "https://example.com/a:b"),
        ("http://user:pass@example.com:8080/a", "http://user:pass@example.com:8080/a"),
        ("http://[::1]:3000/a:b", "http://[::1]:3000/a:b"),
        ("  https://example.com/a:b\n", "https://example.com/a:b"),
        ("about:blank", "about:blank"),
        ("ABOUT:BLANK", "about:blank"),
        ("about:credits", "about:credits"),
    ] { assert_eq!(cef_url(typed), url, "{typed}"); }
    for s in [
        "",
        "   ",
        "two words",
        "example.com\t/a",
        "example.com\n/a",
        "http://example.com\nfoo",
        "http://example.com foo",
        "java\tscript:alert(1)",
        "javascript:alert(1)",
        "javascript:alert(1)//x",
        "javascript:1:alert(1)",
        "file:///etc/passwd",
        "data:text/html,x",
        "mailto:a@b.c",
        "ftp://example.com",
        "chrome://settings",
        "http://",
        "https://",
        "http:///etc/passwd",
        "https://\\evil.com",
        "http://user@",
        "http://:80",
        "http://example.com:99999/x",
        "http://example.com:abc/x",
        "http://example.com:0/x",
        "http://[::1]evil.com",
        "http://[not-an-ip]/x",
        "http://a@b@evil.com",
        "https://.localhost",
        "//evil.com",
        "\\\\evil.com",
        "/etc/passwd",
        "?a=b",
        "#a:b",
        "example.com\\foo",
        "localhost\\evil.com",
        "user:pass@example.com",
        "user@example.com",
        "localhost:pass@evil.com",
        "127.0.0.1@evil.com",
        "[::1]:pass@evil.com",
        ":8080/x",
        "example.com:x/1",
        "example.com:/1",
        "example.com:0/1",
        "example.com:65536/1",
        "example.com:80:90",
        "localhost:abc",
        "[::1]evil.com",
        "[::1]:abc",
        "[not-an-ip]:80",
        ".localhost",
    ] { assert_eq!(cef_url(s), "", "{s:?}"); }
}

#[tokio::test] async fn person_navigate_input_normalizes_and_blocks_unsafe_schemes() {
    let (hub, _d, log, _tmp) = setup("nav-safe").await;
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"navigate","url":"file:///etc/passwd"})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"navigate","url":"javascript:alert(1)"})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"navigate","url":"en.wikipedia.org/wiki/Special:Search"})).await["ok"], true);
    assert!(wait(10, || sent(&log).iter().any(|r| r["op"] == "navigate")).await);
    let navs: Vec<String> = sent(&log).iter().filter(|r| r["op"] == "navigate").filter_map(|r| r["url"].as_str().map(str::to_string)).collect();
    assert_eq!(navs, vec!["https://en.wikipedia.org/wiki/Special:Search"]);
}

#[tokio::test] async fn the_persons_input_is_scaled_and_refused_while_the_bot_drives() {
    let (hub, d, log, _tmp) = setup("input").await;
    let r = rpc(&hub, "bots.browser", json!({"bot":"b1","op":"click","x":500,"y":500})).await; assert_eq!(r["ok"], false, "{r}");
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await["ok"], true);
    assert!(!d.br.agent_drives_ok("b1").await);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"click","x":500,"y":1000})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"mouse","type":"drag","x":0,"y":0})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"scroll","dy":120})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"explode"})).await["ok"], true, "an unknown op while the person drives is a no-op, as in ");
    assert!(wait(10, || { let r = sent(&log); ["click", "mouse", "scroll"].iter().all(|o| r.iter().any(|x| x["op"] == *o)) }).await, "the queued input reached the helper");
    let reqs = sent(&log); let click = reqs.iter().find(|r| r["op"] == "click").unwrap(); assert_eq!((click["x"].as_u64(), click["y"].as_u64(), click["page"].as_str()), (Some(640), Some(799), Some("b1")));
    assert_eq!(reqs.iter().find(|r| r["op"] == "mouse").unwrap()["type"], "move", "only move, down or up");
    assert_eq!(reqs.iter().find(|r| r["op"] == "scroll").unwrap()["dy"], 120);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"handback"})).await["ok"], true); assert!(d.br.agent_drives_ok("b1").await);
}

#[tokio::test] async fn a_task_runs_with_its_parameters_logs_its_steps_pauses_for_the_person_and_ends_pruned() {
    let (hub, d, _log, _tmp) = setup("run").await; let thread = "b1";
    let t = json!({"slug":"look-up","name":"Look up","steps":[{"n":1,"do":"navigate","url":"https://x.test"},{"n":2,"do":"type","value":"{{order}}","target":{"role":"textbox","name":"Order"}},{"n":3,"do":"click","target":{"role":"button","name":"Pay now"}}],"params":[{"name":"order"}]});
    let (ok, _) = d.tool(thread, "task_save", &t).await; assert!(ok);
    let (ok, e) = d.tool(thread, "task_run", &json!({"slug":"look-up"})).await; assert!(!ok); assert_eq!(e["error"], "missing parameter: order");
    let (ok, e) = d.tool(thread, "task_run", &json!({"slug":"nope"})).await; assert!(!ok && e["error"].as_str().unwrap().starts_with("no such task"));
    let (ok, r) = d.tool(thread, "task_run", &json!({"slug":"look-up","params":{"order":"1042"}})).await; assert!(ok, "{r}");
    let run = r["run"].as_str().unwrap().to_string(); assert!(teach::run_ok(&run)); assert_eq!(r["plan"]["steps"][1]["value"], "1042"); assert_eq!(r["plan"]["steps"][2]["risk"], "purchase"); assert_eq!(r["plan"]["steps"][1]["locators"][0], "role=textbox[name=\"Order\"]");
    assert!(d.run_dir(thread, &run).is_dir());
    let (ok, s) = d.tool(thread, "task_step", &json!({"run":run,"n":1,"ok":true,"note":"opened"})).await; assert!(ok && s["shot"] == "");
    assert_eq!(d.tool(thread, "task_step", &json!({"run":"../x-1","n":1})).await.1["error"], "no such run");
    // a pause opens an ask and waits for the person; a risky one is answered only by confirm; the answer reaches the bot
    let (d2, run2) = (d.clone(), run.clone()); let h = tokio::spawn(async move { d2.tool("b1", "task_pause", &json!({"run":run2,"n":3,"kind":"purchase","question":"Pay?","risky":true})).await });
    let mut ask = String::new(); assert!(wait(10, || { for i in (0..hub.store.len()).rev() { if let Ok(v) = serde_json::from_str::<Value>(&hub.store.get(i).unwrap()) { if v["$"] == "AskOpened" && v["tool"] == "task_pause" { ask = v["id"].as_str().unwrap().into(); assert_eq!(v["options"], "confirm\nskip\nstop"); assert_eq!(v["kind"], "browser"); assert!(v["detail"].as_str().unwrap().contains("/bots/b1/tasks/shot?run=")); return true } } } false }).await);
    assert!(matches!(d.st.lock().await.runs[&run].state, Run::Waiting { risky: true, .. }));
    assert!(d.answered(&ask, "confirm").await && !d.answered(&ask, "confirm").await);
    let (ok, text) = h.await.unwrap(); assert!(ok && text.as_str().unwrap().starts_with("The person confirmed")); assert!(matches!(d.st.lock().await.runs[&run].state, Run::Running(_)));
    let (ok, _) = d.tool(thread, "task_end", &json!({"run":run,"status":"ok","summary":"done"})).await; assert!(ok); assert!(matches!(d.st.lock().await.runs[&run].state, Run::Ended(_)));
    let end: Value = (0..hub.store.len()).rev().filter_map(|i| serde_json::from_str::<Value>(&hub.store.get(i).unwrap()).ok()).find(|v| v["act"].as_str().map_or(false, |a| a.ends_with(".end"))).unwrap();
    let sum: Value = serde_json::from_str(end["summary"].as_str().unwrap()).unwrap(); assert_eq!((sum["status"].as_str(), sum["summary"].as_str()), (Some("ok"), Some("done"))); assert!(sum["n"].as_u64().unwrap() >= 2);
    let log = std::fs::read_to_string(d.run_dir(thread, &run).join("log.jsonl")).unwrap(); assert!(log.contains("opened") && log.contains("\"end\":true"));
}

#[tokio::test] async fn a_runs_pictures_are_served_only_from_the_bots_own_tasks_folder() {
    let (hub, d, _log, _tmp) = setup("shot-run").await; let run = "look-up-5";
    let dir = d.run_dir("b1", run); std::fs::create_dir_all(&dir).unwrap(); std::fs::write(dir.join("pause-3.jpg"), b"JPEG3").unwrap(); std::fs::write(dir.join("1.jpg"), b"JPEG1").unwrap(); std::fs::write(d.dir("b1").join("secret.jpg"), b"NO").unwrap();
    let get = |t: &str| Req::new("GET", t, vec![]);
    let call = |t: String| { let hub = hub.clone(); async move { hub.http_for("/bots/b1/tasks/shot").unwrap().call(&hub, &get(&t)).await } };
    let r = call("/bots/b1/tasks/shot?run=look-up-5&n=3".into()).await; assert_eq!((r.status, r.ctype.as_str(), r.body.as_slice()), ("200 OK", "image/jpeg", &b"JPEG3"[..]));
    assert_eq!(call("/bots/b1/tasks/shot?run=look-up-5&f=1.jpg".into()).await.body, b"JPEG1");
    for bad in ["/bots/b1/tasks/shot?run=look-up-5&f=../../secret.jpg", "/bots/b1/tasks/shot?run=..-1&n=3", "/bots/b1/tasks/shot?run=look-up-5&f=nope.jpg", "/bots/b2/tasks/shot?run=look-up-5&n=3", "/bots/../tasks/shot?run=look-up-5&n=3", "/bots/b1/tasks/shot?run=look-up-5&f=%2e%2e%2fsecret.jpg", "/bots/b1/other"] {
        assert_eq!(call(bad.into()).await.status, "404 Not Found", "{bad}");
    }
}

#[tokio::test] async fn the_persons_input_runs_in_order_on_one_queue_per_page() {
    let (hub, _d, log, _tmp) = setup("order").await; rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await;
    for t in ["down", "move", "up"] { assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"mouse","type":t,"x":10,"y":10})).await["ok"], true) }
    for k in ["a", "b", "c"] { rpc(&hub, "bots.browser", json!({"bot":"b1","op":"press","key":k})).await; }
    assert!(wait(10, || sent(&log).iter().filter(|r| r["op"] == "press").count() == 3).await);
    let ops: Vec<String> = sent(&log).iter().filter(|r| r["op"] == "mouse" || r["op"] == "press").map(|r| r["type"].as_str().or(r["key"].as_str()).unwrap().to_string()).collect();
    assert_eq!(ops, vec!["down", "move", "up", "a", "b", "c"]);
}
#[tokio::test] async fn a_pause_stays_pending_until_answer_or_cancellation_and_frees_its_waiter() {
    let (hub, d, _log, _tmp) = setup("pend").await; let run = "r-1".to_string(); std::fs::create_dir_all(d.run_dir("b1", &run)).unwrap();
    let find = |kind: &str| { let mut out = vec![]; for i in 0..hub.store.len() { if let Ok(v) = serde_json::from_str::<Value>(&hub.store.get(i).unwrap()) { if v["$"] == kind { out.push(v) } } } out };
    let (d2, r2) = (d.clone(), run.clone()); let h = tokio::spawn(async move { d2.tool("b1", "task_pause", &json!({"run":r2,"n":1})).await });
    assert!(wait(10, || !find("AskOpened").is_empty()).await); assert_eq!(find("PendingChanged").last().unwrap()["count"], 1);
    assert_eq!(d.waiters.lock().unwrap().len(), 1);
    h.abort(); let _ = h.await; assert!(wait(5, || d.waiters.lock().unwrap().is_empty()).await, "an aborted tool call leaves no waiter behind");
    let (d2, r2) = (d.clone(), run.clone());
    let h = tokio::spawn(async move { d2.tool("b1", "task_pause", &json!({"run":r2,"n":2})).await });
    assert!(wait(5, || find("AskOpened").len() == 2).await);
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(86401)).await;
    tokio::task::yield_now().await;
    tokio::time::resume();
    assert!(!h.is_finished() && find("AskClosed").is_empty());
    d.cancel_pauses(Some("b1"));
    assert!(!h.await.unwrap().0 && d.waiters.lock().unwrap().is_empty());
    for i in 0..MAX_WAITERS { d.waiters.lock().unwrap().insert(format!("w{i}"), ("b1".into(), oneshot::channel().0)); }
    let (ok, e) = d.tool("b1", "task_pause", &json!({"run":run,"n":3})).await; assert!(!ok && e["error"].as_str().unwrap().contains("too many"), "per thread: {e}");
    let (d3, r3) = (d.clone(), run.clone());
    let other = tokio::spawn(async move { d3.tool("b2", "task_pause", &json!({"run":r3,"n":4})).await });
    assert!(wait(5, || find("AskOpened").len() == 3).await);
    d.cancel_pauses(Some("b1"));
    assert!(!other.is_finished());
    d.cancel_pauses(None);
    assert!(!other.await.unwrap().0);
}

/// Remote clients (macOS connected to a remote Linux hub) must never attach their own loopback CEF port to the hub,
/// but can open/navigate/drag/click/type/handback the hub's browser directly so both user and agent share one page.
#[tokio::test] async fn remote_client_cannot_attach_loopback_cef_but_can_drive_and_hand_back_hub_browser() {
    let (hub, d, log, _tmp) = setup("remote-attach").await;
    let h = hub.rpc_for("bots.browser").unwrap();
    let remote_id = hub.fresh_client();
    let local_id = hub.fresh_client();
    let _remote_ob = hub.attach(remote_id);
    let _local_ob = hub.attach(local_id);
    crate::settings::signin_remote::note_local(local_id);

    // 1. Remote direct client cannot attach a loopback CEF endpoint (its 127.0.0.1 is not the hub's machine)
    let r = h.call(&hub, &Caller { gen: "1".into(), client: remote_id }, &json!(1), "bots.browser", &json!({"bot":"b1","op":"attach","endpoint":"http://127.0.0.1:9222"})).await;
    assert_eq!(r[0]["ok"], false);
    assert!(r[0]["error"].as_str().unwrap().contains("only available on the hub's own machine"), "{r:?}");

    // 2. A `/far/rpc` peer call cannot attach either
    let r_far = h.call(&hub, &Caller { gen: "far".into(), client: hub.fresh_client() }, &json!(2), "bots.browser", &json!({"bot":"b1","op":"attach","endpoint":"http://127.0.0.1:9222"})).await;
    assert_eq!(r_far[0]["ok"], false);
    assert!(r_far[0]["error"].as_str().unwrap().contains("only available on the hub's own machine"), "{r_far:?}");

    // 3. Local loopback view client CAN attach its embedded CEF
    let r_local = h.call(&hub, &Caller { gen: "1".into(), client: local_id }, &json!(3), "bots.browser", &json!({"bot":"b1","op":"attach","endpoint":"http://127.0.0.1:9222"})).await;
    assert!(r_local.is_empty(), "local attach proceeds asynchronously to the helper: {r_local:?}");

    // 4. Remote client takes over, drags a slider CAPTCHA (down/move/up) and right-clicks, then hands back to the agent
    let remote_caller = Caller { gen: "1".into(), client: remote_id };
    assert_eq!(h.call(&hub, &remote_caller, &json!(4), "bots.browser", &json!({"bot":"b1","op":"takeover"})).await[0]["ok"], true);
    assert!(hub.view_info_frame().unwrap()["info"]["drive.b1"] == "takeover", "joining/returning clients see active takeover state");
    let h2 = hub.clone(); let waiting = tokio::spawn(async move { super::super::browser::preview(&h2, "b1", "preview_status", &json!({})).await });
    assert_eq!(h.call(&hub, &remote_caller, &json!(5), "bots.browser", &json!({"bot":"b1","op":"mouse","type":"down","x":100,"y":200})).await[0]["ok"], true);
    assert_eq!(h.call(&hub, &remote_caller, &json!(6), "bots.browser", &json!({"bot":"b1","op":"mouse","type":"move","x":400,"y":200})).await[0]["ok"], true);
    assert_eq!(h.call(&hub, &remote_caller, &json!(7), "bots.browser", &json!({"bot":"b1","op":"mouse","type":"up","x":400,"y":200})).await[0]["ok"], true);
    assert_eq!(h.call(&hub, &remote_caller, &json!(8), "bots.browser", &json!({"bot":"b1","op":"click","x":500,"y":500,"button":"right"})).await[0]["ok"], true);
    assert!(wait(10, || sent(&log).iter().any(|r| r["op"] == "click" && r["button"] == "right")).await, "right-click button reaches helper");
    assert!(!waiting.is_finished(), "the agent's call waits while the remote person solves the CAPTCHA or logs in");
    assert_eq!(h.call(&hub, &remote_caller, &json!(9), "bots.browser", &json!({"bot":"b1","op":"handback"})).await[0]["ok"], true);
    assert!(d.br.agent_drives_ok("b1").await);
    assert!(waiting.await.unwrap().0, "the agent's waiting call goes on, on the exact same page, after handback");
    crate::settings::signin_remote::forget(local_id);
}

#[tokio::test] async fn handback_from_takeover_wakes_owner_once_and_never_when_already_agent_driven() {
    let (hub, d, _log, _tmp) = setup("handback-wake").await;
    let woke: Arc<std::sync::Mutex<Vec<(String, String)>>> = Default::default();
    let w2 = woke.clone();
    d.set_wake(Arc::new(move |b, t| w2.lock().unwrap().push((b.into(), t))));

    // Pressing handback while already in agent mode does NOT spuriously trigger a turn.
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"handback"})).await["ok"], true);
    assert!(woke.lock().unwrap().is_empty(), "handback outside takeover must not wake");

    // Take over, record active tab info, then hand back -> triggers exactly one wake with page context.
    d.br.line(&json!({"event":"tabs","page":"b1","url":"https://example.com/login","tabs":[{"id":"1","title":"Sign in","url":"https://example.com/login","active":true}]}).to_string()).await;
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"handback"})).await["ok"], true);
    assert!(d.br.agent_drives_ok("b1").await);
    {
        let w = woke.lock().unwrap();
        assert_eq!(w.len(), 1, "expected exactly one wake on handback: {w:?}");
        assert_eq!(w[0].0, "b1");
        assert!(w[0].1.contains("handed the browser back"), "{}", w[0].1);
        assert!(w[0].1.contains("Sign in (https://example.com/login)"), "{}", w[0].1);
    }

    // Duplicate handback click after returning to agent mode does NOT spam another turn.
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"handback"})).await["ok"], true);
    assert_eq!(woke.lock().unwrap().len(), 1, "duplicate handback must not trigger a second turn");

    // Handback while in teach mode does NOT clear teach or trigger a spurious turn (teach ends only by save/stop/discard).
    assert_eq!(rpc(&hub, "bots.teach", json!({"bot":"b1","op":"start"})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"handback"})).await["ok"], true);
    assert_eq!(d.st.lock().await.teach.get("b1").drive, "teach");
    assert_eq!(woke.lock().unwrap().len(), 1, "handback during teach must not wake");
}

/// tokio's timers fire on whole milliseconds, rounded up: a wait is over this much after its time at the latest.
const TICK: Duration = Duration::from_millis(1);
/// The clock is stopped and moved by hand; the tasks it wakes get to run.
async fn pass(by: Duration) {
    tokio::time::advance(by).await;
    for _ in 0..50 { tokio::task::yield_now().await }
}
async fn drive(d: &Arc<Driver>, bot: &str) -> String { let g = d.st.lock().await; let t = g.teach.get(bot).drive; drop(g); assert_eq!(d.br.drive_of(bot).await, t); t }
fn woken(d: &Arc<Driver>) -> Arc<std::sync::Mutex<Vec<String>>> { let woke: Arc<std::sync::Mutex<Vec<String>>> = Default::default(); let w = woke.clone(); d.set_wake(Arc::new(move |_, t| w.lock().unwrap().push(t))); woke }

#[tokio::test] async fn the_page_goes_back_to_the_agent_once_the_person_left_it_alone_and_nobody_is_told() {
    let (hub, d, _log, _tmp) = setup("idle-back").await; let woke = woken(&d); let lines = hub.store.len();
    let second = Duration::from_secs(1); let nearly = HAND_BACK_AFTER - second;
    tokio::time::pause();
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await["ok"], true); assert_eq!(drive(&d, "b1").await, "takeover");
    assert_eq!(hub.view_info_frame().unwrap()["info"]["drive.b1"], "takeover");
    // each input starts the time again: `takeover` said again (the embedded page), a press on the shield, input seen in the page
    pass(nearly).await; assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await["ok"], true);
    pass(nearly).await; assert_eq!(drive(&d, "b1").await, "takeover"); d.event(&json!({"event":"shield-click","page":"b1"})).await;
    pass(nearly).await; assert_eq!(drive(&d, "b1").await, "takeover"); d.event(&json!({"event":"activity","page":"b1"})).await;
    pass(nearly).await; assert_eq!(drive(&d, "b1").await, "takeover");
    pass(second + TICK).await; assert_eq!(drive(&d, "b1").await, "");
    assert!(hub.view_info_frame().map_or(true, |f| f["info"].get("drive.b1").is_none()), "clients see that the agent has it");
    assert!(d.touched.lock().unwrap().is_empty(), "nothing goes on watching the page");
    assert!(woke.lock().unwrap().is_empty() && hub.store.len() == lines, "no message, no turn");
    // input in the page while the agent drives is the agent's own, and a press on the shield takes the page over by itself
    d.event(&json!({"event":"activity","page":"b1"})).await; assert_eq!(drive(&d, "b1").await, "");
    d.event(&json!({"event":"shield-click","page":"b1"})).await; assert_eq!(drive(&d, "b1").await, "takeover");
    pass(HAND_BACK_AFTER + TICK).await; assert_eq!(drive(&d, "b1").await, "");
}

#[tokio::test] async fn input_on_the_queue_starts_the_idle_time_again_and_a_waiting_call_goes_on_after_it() {
    let (hub, d, log, _tmp) = setup("idle-input").await; let woke = woken(&d); let second = Duration::from_secs(1);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await["ok"], true);
    tokio::time::pause(); pass(HAND_BACK_AFTER - second).await; tokio::time::resume();
    for (n, p) in [json!({"op":"click","x":500,"y":500}), json!({"op":"type","text":"a"}), json!({"op":"press","key":"Enter"}), json!({"op":"scroll","dy":9}), json!({"op":"navigate","url":"example.com"}), json!({"op":"toolbar","command":"reload"})].into_iter().enumerate() {
        let mut p = p; p["bot"] = json!("b1"); let op = p[if n == 5 { "command" } else { "op" }].clone(); let before = d.touched.lock().unwrap()["b1"];
        for r in hub.rpc_for("bots.browser").unwrap().call(&hub, &caller(), &json!(1), "bots.browser", &p).await { assert_eq!(r["ok"], true, "{r}") }
        assert!(d.touched.lock().unwrap()["b1"] > before, "{op} counts as input");
        assert!(wait(10, || sent(&log).iter().any(|r| r["op"] == op)).await, "{op}");
    }
    assert_eq!(drive(&d, "b1").await, "takeover");
    let h = hub.clone(); let call = tokio::spawn(async move { super::super::browser::preview(&h, "b1", "preview_status", &json!({})).await });
    // the hub takes it back behind the queue; a real clock from here, so that the helper can answer
    d.touched.lock().unwrap().insert("b1".into(), tokio::time::Instant::now() - HAND_BACK_AFTER); d.release("b1", Some(HAND_BACK_AFTER)).await;
    assert!(call.await.unwrap().0, "the agent's waiting call went on"); assert_eq!(drive(&d, "b1").await, ""); assert!(woke.lock().unwrap().is_empty());
    // a release that comes late, after new input, does nothing
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await["ok"], true);
    d.release("b1", Some(HAND_BACK_AFTER)).await; assert_eq!(drive(&d, "b1").await, "takeover");
}

#[tokio::test] async fn a_page_being_taught_is_never_handed_back_by_itself() {
    let (hub, d, _log, _tmp) = setup("idle-teach").await;
    // taught after a take over: the watch that take over began must not end the recording either
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.teach", json!({"bot":"b1","op":"start"})).await["ok"], true);
    tokio::time::pause();
    for _ in 0..5 { pass(HAND_BACK_AFTER).await; assert_eq!(drive(&d, "b1").await, "teach"); }
    d.event(&json!({"event":"shield-click","page":"b1"})).await; d.person_spoke("b1").await;
    pass(HAND_BACK_AFTER * 2).await; assert_eq!(drive(&d, "b1").await, "teach"); assert!(d.st.lock().await.teach.get("b1").recording());
    tokio::time::resume();
    assert_eq!(rpc(&hub, "bots.teach", json!({"bot":"b1","op":"discard"})).await["ok"], true); assert_eq!(drive(&d, "b1").await, "");
}

#[tokio::test] async fn a_word_from_the_person_hands_the_page_back_at_once_and_only_that_threads() {
    let (hub, d, _log, _tmp) = setup("spoke").await; let woke = woken(&d);
    for b in ["b1", "b2"] { assert_eq!(rpc(&hub, "bots.browser", json!({"bot":b,"op":"takeover"})).await["ok"], true) }
    d.person_spoke("b1").await;
    assert_eq!((drive(&d, "b1").await, drive(&d, "b2").await), (String::new(), "takeover".into()));
    assert!(woke.lock().unwrap().is_empty(), "their own message is the only one");
}

#[tokio::test]
async fn teaching_checkpoints_waits_and_downloads_survive_replay() {
    let (hub, d, _, _tmp) = setup("teach-plan").await;
    let teach = |op: &'static str, text: &'static str| {
        let h = hub.clone();
        async move { rpc(&h, "bots.teach", json!({"bot":"b1","op":op,"text":text,"step":1,"name":"Receipts"})).await }
    };
    assert_eq!(teach("start", "").await["ok"], true);
    assert_eq!(teach("checkpoint", "Sign in").await["ok"], true);
    d.event(&json!({"event":"record","page":"b1","step":{"do":"press","key":"Enter"}})).await;
    assert_eq!(teach("wait", "Ready").await["ok"], true);
    d.event(&json!({"event":"record","page":"b1","step":{"do":"download","value":"receipt.pdf"}})).await;
    assert_eq!(teach("stop", "").await["ok"], true);
    assert_eq!(teach("edit", "Confirm login").await["ok"], true);
    assert_eq!(teach("save", "").await["ok"], true);
    assert!(d.task_block("b1").await.contains("receipts"));
    assert!(d.task_block("b2").await.is_empty());
    let (ok, run) = d.tool("b1", "task_run", &json!({"slug":"receipts"})).await;
    assert!(ok, "{run}");
    let steps = &run["plan"]["steps"];
    assert_eq!(steps[0]["risk"], "confirm");
    assert_eq!(steps[0]["note"], "Confirm login");
    assert_eq!(steps[1]["value"], "Enter");
    assert_eq!(steps[2]["wait"]["text"], "Ready");
    assert_eq!(steps[3]["value"], "receipt.pdf");
    for tool in teach::replay_tools() { assert!(teach::TOOLS.contains(&tool["name"].as_str().unwrap())); }
}

