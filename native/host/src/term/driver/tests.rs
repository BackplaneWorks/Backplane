//! The teach and task driver against a real Hub and the stand-in helper (see browser/tests.rs): requests, recorder events, saving, task runs and the pause.
use super::*;
use crate::{auth::Req, hub::Hub};
use super::super::{browser::tests::hub_with_helper, tests::Tap};
use std::time::{Duration, Instant};

fn caller() -> Caller { Caller { gen: "1".into(), client: 1 } }
async fn rpc(hub: &Arc<Hub>, m: &str, p: Value) -> Value { let h = hub.rpc_for(m).expect("handler"); h.call(hub, &caller(), &json!(7), m, &p).await.remove(0) }
async fn wait<F: FnMut() -> bool>(secs: u64, mut f: F) -> bool { let end = Instant::now() + Duration::from_secs(secs); while Instant::now() < end { if f() { return true } tokio::time::sleep(Duration::from_millis(25)).await } f() }
fn sent(log: &std::path::Path) -> Vec<Value> { std::fs::read_to_string(log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect() }
async fn setup(name: &str) -> (Arc<Hub>, Arc<Driver>, PathBuf, crate::plat::tmp::TempDir) {
    let (hub, d) = hub_with_helper(name).await; let log = d.join("standin.log"); (hub.clone(), get(&hub).unwrap(), log, d)
}

#[tokio::test] async fn teaching_records_the_persons_steps_and_a_save_makes_a_task_the_bot_is_woken_with() {
    let (hub, d, log, _tmp) = setup("teach").await; let tap = Tap::new(&hub, 1);
    let woke: Arc<std::sync::Mutex<Vec<(String, String)>>> = Default::default(); let w2 = woke.clone(); d.set_wake(Arc::new(move |b, t| w2.lock().unwrap().push((b.into(), t))));
    assert_eq!(rpc(&hub, "bots.teach", json!({"bot":"b1","op":"start"})).await["ok"], true);
    assert!(!d.br.agent_drives_ok("b1").await, "the agent is refused while the person teaches");
    assert!(wait(5, || sent(&log).iter().any(|r| r["op"] == "record" && r["on"] == true && r["page"] == "b1")).await);
    // the helper's recorder steps join the draft; a secret keeps only its label
    d.br.line(r#"{"event":"record","page":"b1","step":{"do":"navigate","url":"https://x.test/o"}}"#).await;
    d.br.line(r#"{"event":"record","page":"b1","step":{"do":"type","value":"1042","target":{"name":"Order"}}}"#).await;
    d.br.line(r#"{"event":"record","page":"b1","step":{"do":"type","secret":true,"value":"hunter2","target":{"name":"Password"}}}"#).await;
    assert!(wait(5, || d.st.try_lock().map_or(false, |g| g.teach.get("b1").steps.len() == 3)).await);
    rpc(&hub, "bots.teach", json!({"bot":"b1","op":"note","text":"then wait"})).await;
    assert!(wait(5, || { let g = d.st.try_lock(); g.map_or(false, |g| g.teach.get("b1").steps.len() == 4) }).await);
    let draft = std::fs::read_to_string(d.dir("b1").join(".draft.jsonl")).unwrap(); assert!(!draft.contains("hunter2") && draft.lines().count() == 4);
    let infos: Vec<Value> = { tokio::time::sleep(Duration::from_millis(100)).await; tap.take().into_iter().filter(|v| v["t"] == "info").collect() };
    assert!(infos.iter().any(|v| v["info"]["drive.b1"] == "teach"), "one frame per key (Hub::set_info)"); assert!(infos.iter().any(|v| v["info"]["teach.b1"].as_str().map_or(false, |t| t.starts_with("rec ")))); assert!(!infos.iter().any(|v| v.to_string().contains("hunter2")));
    assert!(wait(5, || hub.info_frame()["info"]["teach.draft.b1"].as_str().map_or(false, |t| t.contains("1042") && t.contains("then wait"))).await, "a client that joins now gets the draft"); let joined = hub.info_frame()["info"].clone(); assert_eq!(joined["drive.b1"], "teach"); assert!(!joined.to_string().contains("hunter2"));
    rpc(&hub, "bots.teach", json!({"bot":"b1","op":"stop"})).await; assert_eq!(d.st.lock().await.teach.get("b1").mode, "review");
    assert_eq!(rpc(&hub, "bots.teach", json!({"bot":"b1","op":"save","name":" "})).await["error"], "name the task and record at least one step");
    let r = rpc(&hub, "bots.teach", json!({"bot":"b1","op":"save","name":"Order status","description":"look up","params":[{"step":2,"name":"order","label":"Order number"}]})).await; assert_eq!(r["ok"], true, "{r}");
    // logged as TaskSet, copied to a file, listed to the bot, the bot woken with what it was shown, the page the bot's again
    let ev: Value = (0..hub.store.len()).rev().filter_map(|i| serde_json::from_str::<Value>(&hub.store.get(i).unwrap()).ok()).find(|v| v["$"] == "TaskSet").unwrap();
    assert_eq!((ev["bot"].as_str(), ev["slug"].as_str()), (Some("b1"), Some("order-status"))); assert!(!ev["json"].as_str().unwrap().contains("hunter2"));
    assert!(d.dir("b1").join("order-status.json").exists());
    let (ok, list) = d.tool("b1", "task_list", &json!({})).await; assert!(ok && list[0]["slug"] == "order-status" && list[0]["params"] == json!(["order"]), "{list}");
    let w = woke.lock().unwrap().clone(); assert_eq!(w.len(), 1); assert!(w[0].1.starts_with("[taught: Order status]") && w[0].1.contains("<secret: Password>"));
    assert!(d.br.agent_drives_ok("b1").await); assert!(d.st.lock().await.teach.get("b1").idle());
    let after = hub.info_frame()["info"].clone(); assert!(after.get("drive.b1").is_none() && after.get("teach.b1").is_none() && after.get("teach.draft.b1").is_none(), "an idle bot's keys are removed: {after}");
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

/// A phone's toolbar (data/1 browser op toolbar) becomes a takeover and the command on the page's input queue: back, forward and reload reach the helper in order.
#[tokio::test] async fn a_phones_back_forward_and_reload_reach_the_helper_in_order() {
    let (hub, _d, log, _tmp) = setup("phone-toolbar").await;
    assert!(crate::data::ext::browser_requests("b1", &json!({"thread":"b1","op":"toolbar","command":"explode"})).is_err());
    for c in ["back", "forward", "reload"] {
        for q in crate::data::ext::browser_requests("b1", &json!({"thread":"b1","op":"toolbar","command":c})).unwrap() { assert_eq!(rpc(&hub, "bots.browser", q).await["ok"], true) }
    }
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"type","text":"hi"})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"press","key":"ArrowDown"})).await["ok"], true);
    assert!(wait(10, || sent(&log).iter().any(|x| x["op"] == "press")).await, "the queued input reached the helper");
    let ops: Vec<String> = sent(&log).iter().filter(|r| ["back", "forward", "reload", "type", "press"].contains(&r["op"].as_str().unwrap_or(""))).map(|r| r["op"].as_str().unwrap().to_string()).collect();
    assert_eq!(ops, ["back", "forward", "reload", "type", "press"]);
    let r = sent(&log); assert_eq!(r.iter().find(|x| x["op"] == "press").unwrap()["key"], "ArrowDown"); assert_eq!(r.iter().find(|x| x["op"] == "type").unwrap()["text"], "hi");
}

#[tokio::test] async fn a_recording_ends_after_ten_minutes() {
    let (hub, d, _log, _tmp) = setup("expire").await; rpc(&hub, "bots.teach", json!({"bot":"b1","op":"start"})).await;
    let start = d.st.lock().await.teach.get("b1").start; d.tick(start + 599).await; assert_eq!(d.st.lock().await.teach.get("b1").mode, "rec"); d.tick(start + 600).await; assert_eq!(d.st.lock().await.teach.get("b1").mode, "review");
    rpc(&hub, "bots.teach", json!({"bot":"b1","op":"discard"})).await; assert!(d.st.lock().await.teach.get("b1").idle());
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

/// A folder opened to set its times: Windows opens a folder only with FILE_FLAG_BACKUP_SEMANTICS, and setting a time takes FILE_WRITE_ATTRIBUTES
fn dir_handle(p: &std::path::Path) -> std::fs::File {
    #[cfg(windows)] { use std::os::windows::fs::OpenOptionsExt; std::fs::OpenOptions::new().access_mode(0x0100).custom_flags(0x0200_0000).open(p).unwrap() }
    #[cfg(not(windows))] { std::fs::File::open(p).unwrap() }
}
#[tokio::test] async fn runs_beyond_the_newest_twenty_are_pruned() {
    let dir = crate::plat::tmp::dir("prune");
    // the order is set, not left to the clock: each folder's modification time is an explicit second apart (r00 oldest), so a loaded machine cannot tie or reorder them
    let base = std::time::SystemTime::now() - Duration::from_secs(3600);
    for i in 0..25 { let p = dir.join(format!("r{i:02}")); std::fs::create_dir_all(&p).unwrap(); dir_handle(&p).set_modified(base + Duration::from_secs(i)).unwrap() }
    prune(&dir, KEEP_RUNS); let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect(); left.sort();
    assert_eq!(left.len(), 20); assert_eq!(left[0], "r05"); assert_eq!(left[19], "r24");
}

#[tokio::test] async fn tasks_come_back_from_the_log_and_a_delete_removes_them() {
    let (hub, d, _log, _tmp) = setup("fold").await;
    hub.commit(&json!({"$":"TaskSet","bot":"b9","slug":"old","json":task::json(&task::parse(&json!({"slug":"old","name":"Old"})).unwrap()).to_string(),"at":1})).await.unwrap();
    let (ok, l) = d.tool("b9", "task_list", &json!({})).await; assert!(ok && l[0]["slug"] == "old");
    let (ok, g) = d.tool("b9", "task_get", &json!({"slug":"old"})).await; assert!(ok && g["name"] == "Old");
    d.tool("b9", "task_delete", &json!({"slug":"old"})).await; assert_eq!(d.tool("b9", "task_list", &json!({})).await.1, json!([]));
    assert_eq!(d.tool("b9", "task_get", &json!({"slug":"old"})).await.1["error"], "no such task: task_list shows yours");
    assert_eq!(d.tool("b2", "task_list", &json!({})).await.1, json!([]), "another bot's tasks are its own");
}

#[tokio::test] async fn a_press_on_the_shield_takes_the_page_over() {
    let (_hub, d, _log, _tmp) = setup("shield").await;
    d.event(&json!({"event":"shield-click","page":"b1"})).await; assert_eq!(d.st.lock().await.teach.get("b1").drive, "takeover");
    d.event(&json!({"event":"record","page":"b1","step":{"do":"click"}})).await; assert!(d.st.lock().await.teach.get("b1").steps.is_empty(), "not recording");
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

#[tokio::test] async fn an_unknown_owner_is_refused_and_the_words_are() {
    let (hub, d, _log, _tmp) = setup("owner").await;
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"nobody","op":"takeover"})).await["error"], "unknown browser owner");
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"","op":"takeover"})).await["error"], "unknown browser owner");
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"../x","op":"takeover"})).await["error"], "unknown browser owner");
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"click"})).await["error"], "take over the browser first");
    assert_eq!(rpc(&hub, "bots.teach", json!({"bot":"b1","op":"dance"})).await["error"], "unknown teach request");
    assert!(d.st.lock().await.teach.get("nobody").idle());
}
#[tokio::test] async fn the_persons_input_runs_in_order_on_one_queue_per_page() {
    let (hub, _d, log, _tmp) = setup("order").await; rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await;
    for t in ["down", "move", "up"] { assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"mouse","type":t,"x":10,"y":10})).await["ok"], true) }
    for k in ["a", "b", "c"] { rpc(&hub, "bots.browser", json!({"bot":"b1","op":"press","key":k})).await; }
    assert!(wait(10, || sent(&log).iter().filter(|r| r["op"] == "press").count() == 3).await);
    let ops: Vec<String> = sent(&log).iter().filter(|r| r["op"] == "mouse" || r["op"] == "press").map(|r| r["type"].as_str().or(r["key"].as_str()).unwrap().to_string()).collect();
    assert_eq!(ops, vec!["down", "move", "up", "a", "b", "c"]);
}
#[tokio::test] async fn a_toolbar_command_takes_the_page_over_and_its_reply_comes_later() {
    let (hub, d, log, _tmp) = setup("toolbar").await; let tap = Tap::new(&hub, 1);
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"toolbar","command":"explode"})).await["error"], "unsupported browser toolbar command");
    let h = hub.rpc_for("bots.browser").unwrap(); let frames = h.call(&hub, &caller(), &json!(42), "bots.browser", &json!({"bot":"b1","op":"toolbar","command":"navigate","url":"example.com/x"})).await; assert!(frames.is_empty(), "the reply is the helper's, later");
    assert_eq!(d.st.lock().await.teach.get("b1").drive, "takeover");
    let mut reply = None; assert!(wait(10, || { reply = tap.take().into_iter().find(|v| v["t"] == "reply" && v["id"] == 42); reply.is_some() }).await); assert_eq!(reply.unwrap()["ok"], true);
    assert_eq!(sent(&log).iter().find(|r| r["op"] == "navigate").unwrap()["url"], "https://example.com/x");
    assert_eq!((cef_url("localhost:3000"), cef_url("host.test:8080/p"), cef_url("a b"), cef_url("javascript:x"), cef_url(" about:blank "), cef_url("")), ("http://localhost:3000".to_string(), "http://host.test:8080/p".to_string(), String::new(), String::new(), "about:blank".to_string(), String::new()));
    assert_eq!(toolbar_args("tabs", &json!({"new":true}))["new"], "https://www.google.com/"); assert_eq!(toolbar_args("tabs", &json!({"selectId":"e1"})), json!({"selectId":"e1"})); assert_eq!(toolbar_args("tabs", &json!({"closeId":"e2"})), json!({"closeId":"e2"})); assert_eq!(toolbar_args("back", &json!({})), json!({}));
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

#[tokio::test] async fn the_pages_newest_frame_is_served_as_screen_jpg_and_never_cached() {
    let (hub, d, _log, _tmp) = setup("screen").await; let _ = d; let get = |t: &str| Req::new("GET", t, vec![]);
    let call = |t: String| { let hub = hub.clone(); async move { hub.http_for("/bots/b1/screen.jpg").unwrap().call(&hub, &get(&t)).await } };
    assert_eq!(call("/bots/b1/screen.jpg".into()).await.status, "404 Not Found");
    std::fs::create_dir_all(hub.cfg.home.join("shots")).unwrap(); std::fs::write(hub.cfg.home.join("shots/b1.jpg"), b"FRAME").unwrap();
    let r = call("/bots/b1/screen.jpg".into()).await; assert_eq!((r.status, r.ctype.as_str(), r.body.as_slice()), ("200 OK", "image/jpeg", &b"FRAME"[..])); assert!(r.extra.contains("no-store"));
    for bad in ["/bots/../screen.jpg", "/bots/a%2fb/screen.jpg", "/bots//screen.jpg"] { assert_eq!(call(bad.into()).await.status, "404 Not Found", "{bad}") }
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
    let (ok_during, _) = super::super::browser::preview(&hub, "b1", "preview_status", &json!({})).await;
    assert!(!ok_during, "agent is paused while remote user solves CAPTCHA/logs in");
    assert_eq!(h.call(&hub, &remote_caller, &json!(5), "bots.browser", &json!({"bot":"b1","op":"mouse","type":"down","x":100,"y":200})).await[0]["ok"], true);
    assert_eq!(h.call(&hub, &remote_caller, &json!(6), "bots.browser", &json!({"bot":"b1","op":"mouse","type":"move","x":400,"y":200})).await[0]["ok"], true);
    assert_eq!(h.call(&hub, &remote_caller, &json!(7), "bots.browser", &json!({"bot":"b1","op":"mouse","type":"up","x":400,"y":200})).await[0]["ok"], true);
    assert_eq!(h.call(&hub, &remote_caller, &json!(8), "bots.browser", &json!({"bot":"b1","op":"click","x":500,"y":500,"button":"right"})).await[0]["ok"], true);
    assert!(wait(10, || sent(&log).iter().any(|r| r["op"] == "click" && r["button"] == "right")).await, "right-click button reaches helper");
    assert_eq!(h.call(&hub, &remote_caller, &json!(9), "bots.browser", &json!({"bot":"b1","op":"handback"})).await[0]["ok"], true);
    assert!(d.br.agent_drives_ok("b1").await);
    let (ok_after, _) = super::super::browser::preview(&hub, "b1", "preview_status", &json!({})).await;
    assert!(ok_after, "agent resumes on the exact same page after handback");
    crate::settings::signin_remote::forget(local_id);
}

#[tokio::test] async fn far_screen_includes_drive_state_and_toolbar_new_tab_respects_start_page() {
    let (hub, d, log, _tmp) = setup("far-screen-drive").await;
    // Start page setting is respected by toolbar_args_with_home
    assert_eq!(toolbar_args_with_home("tabs", &json!({"new": true}), Some("https://docs.example.com/start")), json!({"new": "https://docs.example.com/start"}));
    assert_eq!(toolbar_args_with_home("tabs", &json!({"new": true}), None), json!({"new": "about:blank"}));

    // Set up a shot file and takeover state on hub, verify far_screen returns drive + tabs + jpeg
    std::fs::create_dir_all(hub.cfg.home.join("shots")).unwrap();
    std::fs::write(hub.cfg.home.join("shots/b1.jpg"), b"\xff\xd8FRAME").unwrap();
    d.br.line(&json!({"event":"tabs","page":"b1","url":"https://example.com/long-title-tab","tabs":[{"id":"1","title":"Tab One","url":"https://example.com/long-title-tab","active":true}]}).to_string()).await;
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"takeover"})).await["ok"], true);
    let fs = far_screen(&hub, "peer1", "b1").await;
    assert_eq!(fs["ok"], true, "{fs}");
    assert_eq!(fs["result"]["drive"], "takeover");
    assert!(fs["result"]["tabs"].as_str().unwrap().contains("long-title-tab"));

    // Viewport forwards clamped dpr (1.0..=2.0) to helper resize
    assert_eq!(rpc(&hub, "bots.browser", json!({"bot":"b1","op":"viewport","width":1600,"height":900,"dpr":3.0})).await["ok"], true);
    assert!(wait(5, || sent(&log).iter().any(|r| r["op"] == "resize" && r["width"] == 1600 && r["dpr"] == 2.0)).await, "resize with clamped dpr reaches helper");

    // Far copy/cut returns synchronously over /far/rpc
    let h = hub.rpc_for("bots.browser").unwrap();
    let r_copy = h.call(&hub, &Caller { gen: "far".into(), client: hub.fresh_client() }, &json!(33), "bots.browser", &json!({"bot":"b1","op":"copy"})).await;
    assert_eq!(r_copy[0]["ok"], true, "far copy reply: {r_copy:?}");

    // Far download payload + announcement rewrite
    let src = hub.cfg.home.join("dl-src.txt");
    std::fs::write(&src, b"remote-download-payload").unwrap();
    let tap = Tap::new(&hub, 1);
    d.br.line(&json!({"event":"download","page":"b1","name":"spec.txt","path":src.to_string_lossy(),"bytes":23}).to_string()).await;
    let mut dl_ev = Value::Null;
    assert!(wait(5, || {
        if let Some(ev) = tap.take().into_iter().find(|v| v["t"] == "browser.download") {
            dl_ev = ev;
            true
        } else { false }
    }).await, "local download event");
    let dl_id = dl_ev["id"].as_str().unwrap().to_string();
    let payload = far_download_get(&hub, &dl_id).await;
    assert_eq!(payload["ok"], true, "{payload}");
    assert_eq!(payload["result"]["name"], "spec.txt");
    assert_eq!(payload["result"]["bytes"], 23);

    let _ = far_download_event(&hub, "linkA", &json!({"bot":"b1","id":dl_id,"name":"spec.txt","bytes":23}));
    let mut far_ev = Value::Null;
    assert!(wait(5, || {
        if let Some(ev) = tap.take().into_iter().find(|v| v["t"] == "browser.download" && v["bot"] == "linkA~b1") {
            far_ev = ev;
            true
        } else { false }
    }).await, "rewritten far download event");
    assert_eq!(far_ev["bot"], "linkA~b1");
    assert_eq!(far_ev["id"], format!("linkA~{dl_id}"));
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

#[tokio::test]
async fn browser_tab_actions_reach_the_page_in_order() {
    let (hub, _d, log, _tmp) = setup("pane-tabs").await;
    for mut params in [json!({"new":true}), json!({"selectId":"b"}), json!({"closeId":"a"})] {
        params["op"] = json!("toolbar");
        params["command"] = json!("tabs");
        for request in crate::data::ext::browser_requests("b1", &params).unwrap() {
            assert_eq!(rpc(&hub, "bots.browser", request).await["ok"], true);
        }
    }
    assert!(wait(10, || sent(&log).iter().any(|v| v["closeId"] == "a")).await);
    let tabs: Vec<_> = sent(&log).into_iter().filter(|v| v["op"] == "tabs").collect();
    assert_eq!(tabs.len(), 3);
    assert!(tabs[0]["new"].is_string());
    assert_eq!(tabs[1]["selectId"], "b");
    assert_eq!(tabs[2]["closeId"], "a");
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

#[test]
fn task_fold_checkpoint_resumes_with_zero_rereads_and_rejects_mismatch() {
    let dir = crate::plat::tmp::dir("term-tasks-ckpt");
    let log_path = dir.join("events.jsonl");
    let mut lines = String::new();
    for i in 0..8_500usize {
        if i == 100 {
            lines.push_str(r#"{"$":"TaskSet","bot":"b1","slug":"t-keep","json":"{\"name\":\"Keep\"}","at":1}"#);
            lines.push('\n');
        } else if i == 200 {
            lines.push_str(r#"{"$":"TaskSet","bot":"b1","slug":"t-del","json":"{\"name\":\"Del\"}","at":2}"#);
            lines.push('\n');
        } else if i == 5_000 {
            lines.push_str(r#"{"$":"TaskDeleted","bot":"b1","slug":"t-del","at":3}"#);
            lines.push('\n');
        } else {
            lines.push_str(&format!("{{\"$\":\"Note\",\"n\":{i},\"at\":1}}\n"));
        }
    }
    std::fs::write(&log_path, &lines).unwrap();
    let store = crate::store::Store::open(&log_path).unwrap();
    assert_eq!(store.len(), 8_500);

    let mut fold = TaskFold::default();
    let chunks = fold.sync_to(&store, store.len()).unwrap();
    assert_eq!(chunks, 3, "8,500 lines in 4,000-line chunks = 3 chunks");
    assert_eq!(fold.seen, 8_500);
    assert_eq!(fold.tasks.len(), 1);
    assert_eq!(fold.tasks.get(&("b1".into(), "t-keep".into())).map(String::as_str), Some("{\"name\":\"Keep\"}"));

    fold.save_now(&store);
    let mut reloaded = TaskFold::load(&store).expect("valid checkpoint must load");
    assert_eq!(reloaded, fold);
    assert_eq!(reloaded.sync_to(&store, store.len()).unwrap(), 0, "checkpoint resume must perform 0 range reads");

    // Append 25 lines including a new TaskSet -> only 1 tail chunk read.
    for i in 0..24usize {
        store.append(&format!("{{\"$\":\"Note\",\"n\":{},\"at\":4}}", 9_000 + i)).unwrap();
    }
    store.append(r#"{"$":"TaskSet","bot":"b2","slug":"t-new","json":"{\"name\":\"New\"}","at":5}"#).unwrap();
    assert_eq!(reloaded.sync_to(&store, store.len()).unwrap(), 1);
    assert_eq!(reloaded.seen, 8_525);
    assert_eq!(reloaded.tasks.len(), 2);
    assert_eq!(reloaded.tasks.get(&("b2".into(), "t-new".into())).map(String::as_str), Some("{\"name\":\"New\"}"));

    // Stamp mismatch must fall back cleanly to None.
    let ckpt_path = TaskFold::path(&store);
    let mut raw: Value = serde_json::from_slice(&std::fs::read(&ckpt_path).unwrap()).unwrap();
    raw["stamp"] = json!(raw["stamp"].as_u64().unwrap() ^ 2);
    std::fs::write(&ckpt_path, serde_json::to_vec(&raw).unwrap()).unwrap();
    assert!(TaskFold::load(&store).is_none(), "stamp mismatch must invalidate checkpoint");

    // Fingerprint mismatch must fall back cleanly to None.
    reloaded.save_now(&store);
    let mut raw: Value = serde_json::from_slice(&std::fs::read(&ckpt_path).unwrap()).unwrap();
    raw["fp"] = json!(raw["fp"].as_u64().unwrap() ^ 1);
    std::fs::write(&ckpt_path, serde_json::to_vec(&raw).unwrap()).unwrap();
    assert!(TaskFold::load(&store).is_none(), "fingerprint mismatch must invalidate checkpoint");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_driver_sync_is_single_flight() {
    let (hub, d, _, _tmp) = setup("sync-sf").await;
    // Wait for initial startup sync to finish before populating the store.
    d.sync().await;

    let mut batch = Vec::with_capacity(12_002);
    for i in 0..12_000usize {
        batch.push(format!("{{\"$\":\"Note\",\"n\":{i},\"at\":10}}"));
    }
    batch.push(r#"{"$":"TaskSet","bot":"b1","slug":"alpha","json":"{\"name\":\"Alpha\"}","at":11}"#.into());
    batch.push(r#"{"$":"TaskSet","bot":"b1","slug":"beta","json":"{\"name\":\"Beta\"}","at":12}"#.into());
    let refs: Vec<&str> = batch.iter().map(String::as_str).collect();
    hub.store.append_many(&refs).unwrap();
    let total = hub.store.len();

    // Reset fold to cold state and fire 8 concurrent sync() calls.
    *d.fold.lock().unwrap() = TaskFold::default();
    d.sync_scans.store(0, std::sync::atomic::Ordering::SeqCst);
    d.sync_chunks.store(0, std::sync::atomic::Ordering::SeqCst);

    let mut handles = Vec::new();
    for _ in 0..8 {
        let drv = d.clone();
        handles.push(tokio::spawn(async move { drv.sync().await }));
    }
    for h in handles { h.await.unwrap(); }

    assert_eq!(d.sync_scans.load(std::sync::atomic::Ordering::SeqCst), 1, "8 concurrent sync() callers must execute exactly 1 scan");
    let expected_chunks = (total + 3999) / 4000;
    assert_eq!(d.sync_chunks.load(std::sync::atomic::Ordering::SeqCst), expected_chunks);
    {
        let g = d.fold.lock().unwrap();
        assert_eq!(g.seen, total);
        assert_eq!(g.tasks.len(), 2);
        assert!(g.tasks.contains_key(&("b1".into(), "alpha".into())));
        assert!(g.tasks.contains_key(&("b1".into(), "beta".into())));
    }

    // Save checkpoint, reload into fold, and verify sync() performs 0 scans and 0 chunk reads.
    let snap = d.fold.lock().unwrap().clone();
    snap.save_now(&hub.store);
    let reloaded = TaskFold::load(&hub.store).expect("checkpoint must load");
    *d.fold.lock().unwrap() = reloaded;
    d.sync_scans.store(0, std::sync::atomic::Ordering::SeqCst);
    d.sync_chunks.store(0, std::sync::atomic::Ordering::SeqCst);
    d.sync().await;
    assert_eq!(d.sync_scans.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(d.sync_chunks.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn bench_driver_sync_cold_vs_checkpoint_and_single_flight() {
    let (hub, d, _, _tmp) = setup("sync-bench").await;
    d.sync().await;

    // Build a 100,000-line store (25 x 4,000-line chunks).
    let n_lines = 100_000usize;
    let mut batch = Vec::with_capacity(4_000);
    for i in 0..n_lines {
        if i == 10_000 {
            batch.push(r#"{"$":"TaskSet","bot":"b1","slug":"t1","json":"{\"name\":\"T1\"}","at":1}"#.to_string());
        } else {
            batch.push(format!("{{\"$\":\"MessagePosted\",\"thread\":\"th-{}\",\"msg\":\"m-{i}\",\"role\":\"assistant\",\"text\":\"benchmark payload line {i}\",\"at\":{i}}}", i % 100));
        }
        if batch.len() == 4_000 {
            let refs: Vec<&str> = batch.iter().map(String::as_str).collect();
            hub.store.append_many(&refs).unwrap();
            batch.clear();
        }
    }
    let total = hub.store.len();

    // 1. Cold full scan (what every hub boot previously did).
    *d.fold.lock().unwrap() = TaskFold::default();
    d.sync_scans.store(0, std::sync::atomic::Ordering::SeqCst);
    d.sync_chunks.store(0, std::sync::atomic::Ordering::SeqCst);
    let t0 = Instant::now();
    d.sync().await;
    let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let cold_chunks = d.sync_chunks.load(std::sync::atomic::Ordering::SeqCst);

    // 2. 4 concurrent callers with single-flight (previously 4x duplicate scans).
    *d.fold.lock().unwrap() = TaskFold::default();
    d.sync_scans.store(0, std::sync::atomic::Ordering::SeqCst);
    d.sync_chunks.store(0, std::sync::atomic::Ordering::SeqCst);
    let t1 = Instant::now();
    let mut hs = Vec::new();
    for _ in 0..4 {
        let drv = d.clone();
        hs.push(tokio::spawn(async move { drv.sync().await }));
    }
    for h in hs { h.await.unwrap(); }
    let sf_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let sf_scans = d.sync_scans.load(std::sync::atomic::Ordering::SeqCst);
    let sf_chunks = d.sync_chunks.load(std::sync::atomic::Ordering::SeqCst);

    // 3. Checkpoint reload + sync (0 tail lines).
    let snap = d.fold.lock().unwrap().clone();
    snap.save_now(&hub.store);
    d.sync_scans.store(0, std::sync::atomic::Ordering::SeqCst);
    d.sync_chunks.store(0, std::sync::atomic::Ordering::SeqCst);
    let t2 = Instant::now();
    *d.fold.lock().unwrap() = TaskFold::load(&hub.store).unwrap();
    d.sync().await;
    let ckpt_ms = t2.elapsed().as_secs_f64() * 1000.0;
    let ckpt_chunks = d.sync_chunks.load(std::sync::atomic::Ordering::SeqCst);

    // 4. Checkpoint reload + 50-line tail + sync.
    for i in 0..50usize {
        hub.store.append(&format!("{{\"$\":\"Note\",\"n\":{i},\"at\":999999}}")).unwrap();
    }
    d.sync_scans.store(0, std::sync::atomic::Ordering::SeqCst);
    d.sync_chunks.store(0, std::sync::atomic::Ordering::SeqCst);
    let t3 = Instant::now();
    *d.fold.lock().unwrap() = TaskFold::load(&hub.store).unwrap();
    d.sync().await;
    let tail_ms = t3.elapsed().as_secs_f64() * 1000.0;
    let tail_chunks = d.sync_chunks.load(std::sync::atomic::Ordering::SeqCst);

    eprintln!(
        "TERM_SYNC_BENCH ({total} lines): cold={cold_ms:.2}ms ({cold_chunks} chunks) | 4x_concurrent_single_flight={sf_ms:.2}ms ({sf_scans} scan, {sf_chunks} chunks) | ckpt_resume={ckpt_ms:.3}ms ({ckpt_chunks} chunks, {:.0}x faster) | ckpt_plus_50_tail={tail_ms:.3}ms ({tail_chunks} chunk, {:.0}x faster)",
        cold_ms / ckpt_ms.max(0.001),
        cold_ms / tail_ms.max(0.001),
    );
}

#[tokio::test]
async fn phone_input_uses_css_pixels_and_drains_before_handback() {
    let (hub, d, log, _tmp) = setup("phone-input").await;
    let fit = json!({"bot":"b1","op":"viewport","mobile":true,"width":390,"height":740});
    assert_eq!(rpc(&hub, "bots.browser", fit.clone()).await["ok"], false);
    for p in [
        json!({"bot":"b1","op":"takeover"}), fit,
        json!({"bot":"b1","op":"click","x":500,"y":500,"secondTap":true}),
        json!({"bot":"b1","op":"scroll","x":250,"y":750,"shown":320,"dx":-5,"dy":50}),
        json!({"bot":"b1","op":"type","text":"last"}),
        json!({"bot":"b1","op":"handback"}),
    ] { assert_eq!(rpc(&hub, "bots.browser", p).await["ok"], true); }
    assert!(d.br.agent_drives_ok("b1").await);
    let calls = sent(&log);
    let find = |op: &str| calls.iter().find(|r| r["op"] == op).unwrap();
    assert_eq!(find("resize")["dpr"], 2);
    assert_eq!(find("click")["secondTap"], true);
    let scroll = find("scroll");
    // The fake helper always reports 1280x800, just like a fixed embedded page.
    assert_eq!((scroll["x"].as_u64(), scroll["y"].as_u64()), (Some(320), Some(600)));
    assert_eq!((scroll["dx"].as_f64(), scroll["dy"].as_f64()), (Some(-20.), Some(200.)));
    assert_eq!(find("type")["text"], "last");
}
