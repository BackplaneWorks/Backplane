//! The order tools through the agent's own MCP path: what an agent asked to review for manufacturing calls, and what a buy thread's questions do.
use super::*;
use super::lost::rig;
use crate::plat::fs::PermissionsExt;

const SESSION_OK: &str = "{\"$\":\"SessionSet\",\"id\":\"t1700000001-2\",\"session\":\"fresh-old\",\"at\":1700000060}\n";
async fn call(ag: &Arc<Agents>, name: &str, a: Value) -> (bool, String) {
    let (_, r) = rpc_mcp(ag, T1, "", "tools/call", json!({"name":name,"arguments":a})).await;
    (r["result"]["isError"] == false, r["result"]["content"][0]["text"].as_str().unwrap_or("").to_string())
}
async fn names_of(ag: &Arc<Agents>, th: &str) -> Vec<String> { let (_, l) = rpc_mcp(ag, th, "", "tools/list", json!({})).await; l["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect() }
async fn names(ag: &Arc<Agents>) -> Vec<String> { names_of(ag, T1).await }
async fn set(hub: &Arc<Hub>, k: &str, v: &str) { hub.commit(&json!({"$":"SettingSet","key":k,"value":v,"at":1700000070})).await.unwrap(); }
async fn cwd(ag: &Arc<Agents>) -> std::path::PathBuf { std::path::PathBuf::from(ag.world().await.cwd(T1)) }

#[tokio::test(flavor = "multi_thread")] async fn a_review_is_recorded_and_goes_stale_when_the_design_changes() {
    let r = rig("or-review", "result", SESSION_OK).await; let dir = cwd(&r.ag).await;
    assert!(names(&r.ag).await.contains(&"order_review".to_string()), "the prompt tells every agent to call it: it must exist");
    std::fs::write(dir.join("a.kicad_pcb"), "(kicad_pcb)").unwrap();
    let (ok, t) = call(&r.ag, "order_review", json!({"action":"check"})).await; assert!(ok, "{t}"); assert_eq!(serde_json::from_str::<Value>(&t).unwrap()["state"], "none");
    let (ok, t) = call(&r.ag, "order_review", json!({"action":"record","verdict":"issues","summary":"one thing","issues":["Shade: walls 0.6 mm, need 0.8"]})).await; assert!(ok, "{t}");
    let said: Value = serde_json::from_str(&t).unwrap(); assert_eq!((said["recorded"].clone(), said["verdict"].clone()), (json!(true), json!("issues")));
    assert!(said["design_review"]["counts"].is_object(), "the record rests on Backplane's own design review: {said}");
    assert!(std::fs::read_to_string(dir.join(".backplane/review.md")).unwrap().contains("one thing"), "review.md is the run's findings with the reviewer's notes");
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(".backplane/review.json")).unwrap()).unwrap();
    assert_eq!(rec["verdict"], "issues"); assert_eq!(rec["issues"], json!(["Shade: walls 0.6 mm, need 0.8"])); assert_eq!(rec["fingerprint"], crate::settings::order::fingerprint(&dir));
    let (_, t) = call(&r.ag, "order_review", json!({"action":"check"})).await; let s: Value = serde_json::from_str(&t).unwrap(); assert_eq!((s["state"].clone(), s["verdict"].clone()), (json!("current"), json!("issues")));
    std::fs::write(dir.join("a.kicad_dru"), "(version 1)").unwrap(); // the board is as it was: the rules it is checked against are not
    let (_, t) = call(&r.ag, "order_review", json!({"action":"check"})).await; assert_eq!(serde_json::from_str::<Value>(&t).unwrap()["state"], "stale", "{t}");
    std::fs::remove_file(dir.join("a.kicad_dru")).unwrap();
    let (_, t) = call(&r.ag, "order_review", json!({"action":"check"})).await; assert_eq!(serde_json::from_str::<Value>(&t).unwrap()["state"], "current", "{t}");
    std::fs::write(dir.join("a.kicad_pcb"), "(kicad_pcb changed)").unwrap();
    let (_, t) = call(&r.ag, "order_review", json!({"action":"check"})).await; assert_eq!(serde_json::from_str::<Value>(&t).unwrap()["state"], "stale");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn only_a_buy_thread_may_ask_and_its_answer_is_the_persons_message() {
    let r = rig("or-ask", "result", SESSION_OK).await;
    let (ok, t) = call(&r.ag, "order_ask", json!({"question":"How many?"})).await; assert!(!ok); assert!(t.contains("unknown tool"), "{t}");
    set(&r.hub, &format!("buy.{T1}"), "t0").await; tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(names(&r.ag).await.contains(&"order_ask".to_string()));
    let from = len(&r.hub).await;
    let (ok, t) = call(&r.ag, "order_ask", json!({"question":"Ship where?","typed":true,"last":"Germany","options":["France"]})).await; assert!(ok, "{t}"); assert!(t.contains("End your turn now"), "it never waits on the person: {t}");
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await; let ask = ev.iter().find(|e| is(e, "AskOpened")).unwrap().clone();
    assert_eq!((ask["kind"].clone(), ask["tool"].clone(), ask["detail"].clone(), ask["options"].clone()), (json!("input"), json!("order_ask.typed"), json!("Ship where?"), json!("Germany · last time\nFrance")));
    let from = len(&r.hub).await; assert_eq!(rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":"Germany · last time"})).await["ok"], true);
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"] == "Germany"), "the mark is not sent: {ev:?}");
    assert!(ev.iter().any(|e| is(e, "AskClosed") && e["id"] == ask["id"]), "{ev:?}"); assert!(r.users().iter().any(|u| u.contains("Germany")), "the agent hears it: {:?}", r.users());
    r.ag.shutdown();
}
/// Dismissed (the card's ×): the card closes for good, no words are put in the person's mouth, and the waiting agent is woken once and told to go on, with no approval.
#[tokio::test(flavor = "multi_thread")] async fn a_dismissed_order_question_wakes_its_agent_and_orders_nothing() {
    let r = rig("or-dismiss", "result", SESSION_OK).await; set(&r.hub, &format!("buy.{T1}"), "t0").await; tokio::time::sleep(Duration::from_millis(100)).await;
    for (n, a) in [json!({"question":"Ship where?","typed":true}), json!({"question":"What to order?","pick":true,"options":["Main board","Case"]})].into_iter().enumerate() {
        let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_ask", a.clone()).await; assert!(ok, "{t}");
        let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await; let ask = ev.iter().find(|e| is(e, "AskOpened")).unwrap()["id"].clone();
        let from = len(&r.hub).await; assert_eq!(rpc(&r.hub, "ask.answer", json!({"id":ask,"answer":""})).await["ok"], true);
        let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; assert_eq!(rpc(&r.hub, "ask.answer", json!({"id":ask,"answer":""})).await["ok"], true);
        assert_eq!(ev.iter().filter(|e| is(e, "AskClosed") && e["id"] == ask && e["answer"] == "").count(), 1, "{ev:?}");
        assert!(ev.iter().any(|e| turn_is(e, "completed")), "its agent goes on: {ev:?}"); assert!(!ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user"), "{ev:?}");
        assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.ends_with("→ dismissed"))), "{ev:?}");
        let told: Vec<String> = r.users().into_iter().filter(|u| u.contains("The person dismissed this question")).collect();
        assert_eq!(told.len(), n + 1, "{told:?}"); assert!(told[n].contains("A dismissal is not approval") && told[n].contains(a["question"].as_str().unwrap()), "{told:?}");
        assert!(r.ag.world().await.asks.is_empty()); assert_eq!(r.hub.model().await.threads[T1].pending, 0);
    }
    // a thread no agent is woken in: the card can still be put away
    let from = len(&r.hub).await; call(&r.ag, "order_ask", json!({"question":"Again?"})).await;
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await; let ask = ev.iter().find(|e| is(e, "AskOpened")).unwrap()["id"].as_str().unwrap().to_string();
    r.hub.commit(&json!({"$":"ThreadArchived","id":T1,"at":now_s()})).await.unwrap(); tokio::time::sleep(Duration::from_millis(100)).await;
    r.ag.answer(&ask, "").await.unwrap(); assert!(r.ag.world().await.asks.is_empty());
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_gate_asks_for_itself_unless_the_review_passed() {
    let r = rig("or-gate", "result", SESSION_OK).await; set(&r.hub, &format!("buy.{T1}"), "t0").await; tokio::time::sleep(Duration::from_millis(100)).await;
    let dir = cwd(&r.ag).await; std::fs::write(dir.join("a.kicad_pcb"), "(kicad_pcb)").unwrap();
    let opened = |hub: Arc<Hub>, from: usize| async move { until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await };
    // none: the two buttons, and the agent is told to end its turn
    let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_review", json!({"action":"gate"})).await; assert!(ok); assert!(t.contains("no current manufacturing review"), "{t}");
    let ev = opened(r.hub.clone(), from).await; assert!(ev.iter().any(|e| is(e, "AskOpened") && e["options"] == "Review for manufacturing\nOrder without a review"), "{ev:?}");
    // current with issues: the hub posts them, an agent cannot skip it
    call(&r.ag, "order_review", json!({"action":"record","verdict":"issues","summary":"x","issues":["Walls too thin."]})).await;
    let from = len(&r.hub).await; let (_, t) = call(&r.ag, "order_review", json!({"action":"gate"})).await; assert!(t.contains("found issues"), "{t}");
    let ev = opened(r.hub.clone(), from).await; assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().unwrap().contains("- Walls too thin\n")), "{ev:?}");
    assert!(ev.iter().any(|e| is(e, "AskOpened") && e["options"] == "Fix them first\nOrder anyway"), "{ev:?}");
    // current and passed: go on, nothing asked
    call(&r.ag, "order_review", json!({"action":"record","verdict":"ok","summary":"fine"})).await;
    let from = len(&r.hub).await; let (_, t) = call(&r.ag, "order_review", json!({"action":"gate"})).await; assert!(t.contains("go on with the order"), "{t}");
    tokio::time::sleep(Duration::from_millis(200)).await; assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened")));
    // passed, but recorded by a hub that did not note the rules: asked again, and the person reads why
    std::fs::write(dir.join(".backplane/review.json"), json!({"fingerprint":crate::settings::order::design_print(&dir),"verdict":"ok","summary":"fine","issues":[],"at":1}).to_string()).unwrap();
    let from = len(&r.hub).await; let (_, t) = call(&r.ag, "order_review", json!({"action":"gate"})).await; assert!(t.contains("no current manufacturing review"), "{t}");
    let ev = opened(r.hub.clone(), from).await; assert!(ev.iter().any(|e| is(e, "AskOpened") && e["detail"].as_str().unwrap().contains("made by an earlier Backplane") && e["options"] == "Review for manufacturing\nOrder without a review"), "{ev:?}");
    r.ag.shutdown();
}

// ---- Buy it ----
#[tokio::test(flavor = "multi_thread")] async fn buy_it_starts_a_buy_thread_once_and_its_agent_gets_the_buy_block() {
    let r = rig("or-buy", "result", SESSION_OK).await; crate::commands::start(r.hub.clone()); let from = len(&r.hub).await;
    let a = rpc(&r.hub, "order.buy", json!({"thread":T1})).await; assert_eq!(a["ok"], true, "{a}"); let th = a["thread"].as_str().unwrap().to_string(); assert_ne!(th, T1);
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    let made = ev.iter().find(|e| is(e, "ThreadCreated")).unwrap(); assert!(made["title"].as_str().unwrap().starts_with("Buy: "), "{made}");
    let w = r.ag.world().await; assert_eq!(w.setting(&format!("buy.{th}")), T1, "marked with its source"); assert_eq!(w.cwd(&th), w.cwd(T1), "the same folder"); drop(w);
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == th.as_str() && e["role"] == "user" && e["text"] == "Buy it"), "the person's Buy it starts it: {ev:?}");
    let dir = r.ag.world().await.cwd(&th);
    assert!(r.ag.prompt_for(&th, &dir).await.contains("<backplane_buy>"), "its agent gets the buy instructions"); assert!(!r.ag.prompt_for(T1, &dir).await.contains("<backplane_buy>"), "its source's does not");
    assert!(names_of(&r.ag, &th).await.contains(&"order_ask".to_string()), "and the buy thread's tools"); assert!(!names(&r.ag).await.contains(&"order_ask".to_string()));
    // a double press and a stale press in the buy thread make nothing new
    let n = len(&r.hub).await;
    assert_eq!(rpc(&r.hub, "order.buy", json!({"thread":th})).await["thread"], th.as_str(), "a buy thread has no Buy of its own");
    assert_eq!(len(&r.hub).await, n);
    r.ag.shutdown();
}

// ---- quotes, against a stand-in order server ----
#[derive(Default)] struct Fake { hits: Vec<String>, upload: String, polls: usize, ready_after: usize, order: Value, pilot: bool, refuse: bool, flaky: usize, fails: bool, notes_paid: bool, during: Option<Box<dyn FnOnce() + Send>>, mute: bool, broken: bool, short: bool, chosen: String, choice_code: u16, later: bool }
type Shared = Arc<StdMutex<Fake>>;
const WAIT: &str = "Wait for the part, all 5 assembled · $140.00 · about 23 days";
const FEWER: &str = "Assemble 3 of 5, 2 come bare · $112.40 · about 9 days";
const TOKEN: &str = "tok-0123456789abcdef-secret";
fn answer_of(f: &mut Fake, line: &str) -> (u16, Value) {
    if line.starts_with("GET /v1/catalog ") { let mut o = vec![json!({"key":"layers"})]; if f.later { o.extend(["via_fill", "impedance", "stackup"].map(|k| json!({"key":k}))) } return (200, json!({"kinds":{"pcb":{"options":o}}})) }
    if line.starts_with("POST /v1/quotes/q_fake1/notes ") { return if f.notes_paid { (409, json!({"detail":"this quote is already paid; email us to change its notes"})) } else { (200, json!({"ok":true})) } }
    if line.starts_with("POST /v1/quotes/q_fake1/choice ") {
        if f.choice_code != 0 { return (f.choice_code, json!({"error":"no"})) }
        f.short = false; f.chosen = f.upload.rsplit("\r\n").next().unwrap_or("").to_string(); return answer_of(f, "GET ")
    }
    if line.starts_with("POST /v1/quotes") { return if f.refuse { (400, json!({"error":"unknown file type"})) } else { (202, json!({"id":"q_fake1","token":TOKEN,"status":"received"})) } }
    f.polls += 1;
    if f.polls <= f.flaky { return (if f.polls == 1 { 503 } else { 429 }, json!({"error":"too many requests; try again in 1 min"})) }
    if f.fails { return (200, json!({"id":"q_fake1","status":"failed","pilot":false,"error":"the quote could not be worked out; try again later"})) }
    if f.polls <= f.ready_after { return (200, json!({"id":"q_fake1","status":"analysing"})) }
    let mut q = json!({"id":"q_fake1","status":"ready","pilot":f.pilot,"quote":{"total":112.4,"lead_days":9,"pay_label":"Buy now · $112.40","markdown":"| Total | $112.40 |","problems":[],"warnings":[],"shipping":{"ddp":false}}});
    if f.short { q["quote"]["total"] = Value::Null; q["quote"]["pay_label"] = json!(""); q["quote"]["markdown"] = json!("**A part is short of stock.**");
        q["quote"]["choices"] = json!([{"id":"source","label":WAIT,"total":140.0,"lead_days":23},{"id":"fewer","label":FEWER,"total":112.4,"lead_days":9}]) }
    if !f.order.is_null() { q["order"] = f.order.clone() } (200, q)
}
fn fake_server(ready_after: usize) -> (String, Shared) {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let f: Shared = Arc::new(StdMutex::new(Fake { ready_after, ..Default::default() })); let f2 = f.clone();
    std::thread::spawn(move || for s in l.incoming() { let Ok(mut s) = s else { return }; let mut b = vec![]; let mut t = [0u8; 8192];
        let (head, len) = loop { let Ok(n) = s.read(&mut t) else { break (0, 0) }; if n == 0 { break (0, 0) } b.extend_from_slice(&t[..n]);
            if let Some(i) = b.windows(4).position(|w| w == b"\r\n\r\n") { let h = String::from_utf8_lossy(&b[..i]).to_lowercase(); break (i + 4, h.lines().find_map(|l| l.strip_prefix("content-length: ")).and_then(|v| v.trim().parse().ok()).unwrap_or(0usize)) } };
        if let Some(change) = f2.lock().unwrap().during.take() { change() }
        while b.len() < head + len { let Ok(n) = s.read(&mut t) else { break }; if n == 0 { break } b.extend_from_slice(&t[..n]) }
        let text = String::from_utf8_lossy(&b).to_string(); let line = text.lines().next().unwrap_or("").to_string();
        let (code, body) = { let mut g = f2.lock().unwrap(); g.hits.push(line.clone()); if line.starts_with("POST") { g.upload = text.clone(); if g.mute { continue } if g.broken { let _ = s.write_all(b"HTTP/1.1 504 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"); continue } } answer_of(&mut g, &line) };
        let body = body.to_string(); let _ = s.write_all(format!("HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()); });
    (url, f)
}
async fn buy_rig(name: &str, ready_after: usize) -> (super::lost::Rig, Shared, std::path::PathBuf) {
    let r = rig(name, "result", SESSION_OK).await; let (url, f) = fake_server(ready_after);
    set(&r.hub, "order.server", &url).await; set(&r.hub, &format!("buy.{T1}"), "t0").await; tokio::time::sleep(Duration::from_millis(100)).await;
    let d = cwd(&r.ag).await; export(&d);
    (r, f, d)
}
fn sha(t: &str) -> String { use sha2::Digest; hex::encode(sha2::Sha256::digest(t)) }
fn export(d: &std::path::Path) { let o = d.join("mfg/1"); std::fs::create_dir_all(&o).unwrap(); std::fs::write(o.join("gerbers.zip"), "ZIPBYTES").unwrap();
    std::fs::write(o.join("manifest.json"), json!({"spec":1,"ship_to":"Germany","parts":[{"name":"Main","qty":5}],"files":{"gerbers.zip":sha("ZIPBYTES")}}).to_string()).unwrap() }
async fn ask_of(r: &super::lost::Rig, from: usize) -> Value { let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await; ev.into_iter().find(|e| is(e, "AskOpened")).unwrap() }
async fn whole_log(hub: &Arc<Hub>) -> String { hub.store.range(0, usize::MAX).unwrap().join("\n") }
fn posted(ev: &[Value], msg: &str) -> usize { ev.iter().filter(|e| is(e, "MessagePosted") && e["msg"] == msg).count() }

#[tokio::test(flavor = "multi_thread")] async fn nothing_leaves_before_the_persons_send_and_the_token_stays_in_the_record() {
    let (r, f, _d) = buy_rig("or-send", 1).await;
    let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(ok, "{t}"); assert!(t.contains("End your turn now"), "it never waits on the person: {t}");
    let ask = ask_of(&r, from).await; assert_eq!((ask["kind"].clone(), ask["tool"].clone()), (json!("approval"), json!("order_quote")));
    let d = ask["detail"].as_str().unwrap(); assert!(d.contains("Send 1 file from mfg/1") && d.contains("Ships to Germany") && d.ends_with("gerbers.zip"), "{d}");
    tokio::time::sleep(Duration::from_millis(300)).await; assert!(f.lock().unwrap().hits.is_empty(), "the card is the gate: {:?}", f.lock().unwrap().hits);
    let (_, t) = call(&r.ag, "order_status", json!({})).await; assert!(t.contains("not sent yet"), "{t}");
    let from = len(&r.hub).await; assert_eq!(rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":"accept"})).await["ok"], true);
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("order.wait.{T1}") && e["value"] != ""), "the thread waits on the quote: {ev:?}");
    let up = f.lock().unwrap().upload.clone(); assert!(up.contains("ZIPBYTES") && up.contains("filename=\"gerbers.zip\"") && up.contains("name=\"manifest\""), "{up}"); assert!(up.to_lowercase().contains("x-backplane-install:"));
    assert!(up.to_lowercase().contains(&format!("x-backplane-version: {}", crate::build_version::VERSION).to_lowercase()), "{up}");
    let q = ev.iter().find(|e| is(e, "MessagePosted") && e["msg"] == "q:q_fake1").expect("the quote is posted"); assert_eq!(q["role"], "assistant");
    let text = q["text"].as_str().unwrap(); assert!(text.contains("Excludes customs") && text.ends_with("[Buy now · $112.40](order:q_fake1)"), "{text}");
    let note = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "system").unwrap()["text"].as_str().unwrap().to_string(); assert!(note.starts_with("[Backplane] The quote is posted in this thread. ") && note.contains("112.4"), "{note}");
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("order.wait.{T1}") && e["value"] == ""), "and waits no more: {ev:?}");
    // the token: in the record and in what is drawn for a client, nowhere an agent or the log can reach
    let rec = r.hub.cfg.home.join("orders/q_fake1.json"); assert!(std::fs::read_to_string(&rec).unwrap().contains(TOKEN)); assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(&rec).unwrap().permissions().mode() & 0o777, 0o600), 0o600);
    assert!(!whole_log(&r.hub).await.contains(TOKEN), "no token in the log");
    let (_, read) = call(&r.ag, "thread_read", json!({"threadId":T1,"limit":200})).await; assert!(read.contains("order:q_fake1") && !read.contains(TOKEN), "no token in thread_read");
    let (_, st) = call(&r.ag, "order_status", json!({})).await; assert!(st.contains("112.4") && !st.contains(TOKEN), "{st}\nwait={:?} hits={:?}\n{:?}", r.ag.hub.setting(&format!("order.wait.{T1}")).await, f.lock().unwrap().hits, log_from(&r.hub, from).await.iter().filter(|e| e.to_string().contains("order.wait") || is(e, "MessagePosted")).collect::<Vec<_>>());
    assert!(crate::settings::order::pay_shown(text).contains(TOKEN), "the person's link is real");
    assert!(until(&r.hub, 0, 5, |_| f.lock().unwrap().hits.iter().filter(|h| h.starts_with("GET")).count() >= 4).await.len() > 0, "and it is followed");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_files_approval_outlives_a_restart_and_its_send_still_sends() {
    let (r, f, _d) = buy_rig("or-keepask", 0).await;
    let from = len(&r.hub).await; call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; let ask = ask_of(&r, from).await; let id = ask["id"].as_str().unwrap().to_string();
    assert!(r.hub.cfg.home.join(format!("orders/ask-{id}.json")).is_file(), "kept on disk beside the quotes");
    assert!(crate::settings::order::survives_restart("order_quote") && crate::settings::order::survives_restart("order_ask.typed") && !crate::settings::order::survives_restart("Bash"), "Rec.asks leaves it open");
    r.ag.order_asks.lock().unwrap().clear(); // what a restart leaves of it: the card (still open) and the file
    let from = len(&r.hub).await; rpc(&r.hub, "ask.answer", json!({"id":id,"answer":"accept"})).await;
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["msg"] == "q:q_fake1"), "the files went and the quote is posted: {ev:?}"); assert!(f.lock().unwrap().upload.contains("ZIPBYTES"));
    assert!(!r.hub.cfg.home.join(format!("orders/ask-{id}.json")).exists(), "and its record is gone");
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"] == "Sent for a quote: 1 file from mfg/1"), "one line says what was sent: {ev:?}");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_approval_covers_only_what_the_person_saw() {
    let (r, f, d) = buy_rig("or-swap", 0).await;
    let from = len(&r.hub).await; call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; let ask = ask_of(&r, from).await;
    // after the card, before the Send: another file joins the manifest
    std::fs::write(d.join("mfg/1/secret.step"), "x").unwrap(); std::fs::write(d.join("mfg/1/manifest.json"), json!({"ship_to":"Germany","files":{"gerbers.zip":sha("ZIPBYTES"),"secret.step":sha("x")}}).to_string()).unwrap();
    let from = len(&r.hub).await; rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":"accept"})).await;
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    assert!(ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("nothing was sent") && t.contains("not the ones the person was asked about: manifest.json has changed"))), "{ev:?}"); assert!(f.lock().unwrap().hits.is_empty(), "nothing went");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn what_must_not_go_is_refused_before_the_person_is_asked() {
    let (r, _f, d) = buy_rig("or-bad", 0).await; let from = len(&r.hub).await;
    for dir in ["", "/etc", "../..", "mfg/none"] { let (ok, t) = call(&r.ag, "order_quote", json!({"dir":dir})).await; assert!(!ok, "{dir}: {t}") }
    crate::plat::fs::symlink("/etc/hostname", d.join("mfg/1/x.zip")).unwrap(); let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(!ok && t.contains("no links"), "{t}");
    tokio::time::sleep(Duration::from_millis(150)).await; assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened")));
    r.ag.shutdown();
}
async fn quoted_rig(name: &str, pilot: bool) -> (super::lost::Rig, Shared) {
    let (r, f, _d) = buy_rig(name, 0).await; f.lock().unwrap().pilot = pilot;
    let from = len(&r.hub).await; call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; let ask = ask_of(&r, from).await;
    let from = len(&r.hub).await; rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":"accept"})).await;
    until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await; (r, f)
}
/// A quote that waits on the person's choice: the rig, the server, and the hub's question.
async fn short_rig(name: &str) -> (super::lost::Rig, Shared, Value) {
    let (r, f, _d) = buy_rig(name, 0).await; f.lock().unwrap().short = true;
    let from = len(&r.hub).await; call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; let ask = ask_of(&r, from).await;
    let from = len(&r.hub).await; rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":"accept"})).await;
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "AskOpened")) && ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    assert!(f.lock().unwrap().upload.to_lowercase().contains("x-backplane-accepts: stock-choice"), "the server is told that this hub can ask");
    let said = ev.iter().find(|e| is(e, "MessagePosted") && e["msg"] == "q:q_fake1:short").expect("what is short is posted")["text"].as_str().unwrap().to_string();
    assert!(said.contains("short of stock") && !said.contains("order:q_fake1"), "nothing to pay yet: {said}");
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system" && e["text"].as_str().unwrap().contains("Do not ask the same question yourself")), "{ev:?}");
    let ask = ev.into_iter().find(|e| is(e, "AskOpened")).unwrap(); (r, f, ask)
}
#[tokio::test(flavor = "multi_thread")] async fn a_short_part_is_the_persons_choice_before_they_pay() {
    let (r, f, ask) = short_rig("or-short").await;
    assert_eq!((ask["tool"].clone(), ask["options"].clone()), (json!("order_ask.stock"), json!(format!("{WAIT}\n{FEWER}\nChange the part first"))));
    let v: Value = serde_json::from_str(&r.ag.hub.setting(&format!("order.quote.{T1}")).await.unwrap()).unwrap(); assert_eq!((v["payable"].clone(), v["total"].clone()), (json!(false), json!("")));
    let gets = |f: &Shared| f.lock().unwrap().hits.iter().filter(|h| h.starts_with("GET")).count();
    let n = gets(&f); crate::settings::order::resume(r.ag.clone()); tokio::time::sleep(Duration::from_millis(400)).await; assert_eq!(gets(&f), n, "a restart leaves the question as it is");
    let from = len(&r.hub).await; assert_eq!(rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":FEWER})).await["ok"], true);
    let ev = until(&r.hub, from, 20, |ev| posted(ev, "q:q_fake1") == 1 && ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    assert_eq!(f.lock().unwrap().chosen, r#"{"choice":"fewer"}"#); assert_eq!(posts(&f), 1, "the files are not sent again");
    assert!(ev.iter().find(|e| e["msg"] == "q:q_fake1").unwrap()["text"].as_str().unwrap().ends_with("[Buy now · $112.40](order:q_fake1)"), "{ev:?}");
    assert!(ev.iter().any(|e| is_note(e) && e["summary"] == format!("Chosen: {FEWER}")), "{ev:?}"); assert!(!ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user"), "{ev:?}");
    f.lock().unwrap().order = json!({"status":"paid","tracking":""}); until(&r.hub, from, 20, |ev| posted(ev, "o:q_fake1:paid") == 1).await; // and it is followed
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_choice_that_did_not_arrive_is_asked_again_and_one_too_late_needs_a_new_quote() {
    let (r, f, ask) = short_rig("or-shortaway").await; f.lock().unwrap().choice_code = 503;
    let from = len(&r.hub).await; rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":WAIT})).await;
    let again = ask_of(&r, from).await; assert_eq!((again["tool"].clone(), again["options"].clone()), (ask["tool"].clone(), ask["options"].clone()));
    assert!(log_from(&r.hub, from).await.iter().any(|e| is_note(e) && e["summary"].as_str().unwrap().starts_with("Your choice was not sent")));
    f.lock().unwrap().choice_code = 409;
    let from = len(&r.hub).await; rpc(&r.hub, "ask.answer", json!({"id":again["id"],"answer":WAIT})).await;
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    assert!(ev.iter().any(|e| e["text"].as_str().is_some_and(|t| t.contains("Call order_quote again for a new quote"))) && posted(&ev, "q:q_fake1") == 0, "{ev:?}"); waits_no_more(&r, "or-shortaway").await;
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn changing_the_part_or_an_answer_of_their_own_goes_to_the_agent() {
    for (n, answer, said) in [("or-shortchg", "Change the part first", "find one that is in stock"), ("or-shortown", "just do 2", "just do 2")] {
        let (r, f, ask) = short_rig(n).await;
        let from = len(&r.hub).await; rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":answer})).await;
        until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"].as_str().unwrap().contains(said))).await;
        assert!(f.lock().unwrap().chosen.is_empty()); r.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn a_choice_answered_as_the_hub_stopped_goes_on_at_its_start() {
    let (r, f, _ask) = short_rig("or-shortcut").await; f.lock().unwrap().short = false; // the server had it; the hub never read so
    set(&r.hub, &format!("order.wait.{T1}"), "1").await;
    let from = len(&r.hub).await; crate::settings::order::resume(r.ag.clone());
    until(&r.hub, from, 20, |ev| posted(ev, "q:q_fake1") == 1).await; waits_no_more(&r, "or-shortcut").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_watcher_says_each_step_once_and_alerts_then_stops_at_delivered() {
    let (r, f) = quoted_rig("or-watch", false).await;
    let step = |st: &str, tracking: &str| f.lock().unwrap().order = json!({"status":st,"tracking":tracking}); let from = len(&r.hub).await;
    step("paid", ""); let ev = until(&r.hub, from, 20, |ev| posted(ev, "o:q_fake1:paid") == 1).await; assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("alert.{T1}") && e["value"].as_str().unwrap().starts_with("note\to:q_fake1:paid\t")), "a note alert: {ev:?}");
    step("shipped", "TRK1"); let ev = until(&r.hub, from, 20, |ev| posted(ev, "o:q_fake1:shipped") == 1).await; assert!(ev.iter().any(|e| e["text"] == "**Shipped.** Tracking: TRK1"), "{ev:?}");
    step("delivered", "TRK1"); until(&r.hub, from, 20, |ev| posted(ev, "o:q_fake1:delivered") == 1).await;
    let v: Value = serde_json::from_str(&r.ag.hub.setting(&format!("order.quote.{T1}")).await.unwrap()).unwrap(); assert_eq!(v["state"], "delivered"); assert_eq!(v["tracking"], "TRK1");
    tokio::time::sleep(Duration::from_millis(200)).await; let n = f.lock().unwrap().hits.len(); tokio::time::sleep(Duration::from_millis(300)).await; assert_eq!(f.lock().unwrap().hits.len(), n, "nothing more will happen: it stops asking");
    assert_eq!(posted(&log_from(&r.hub, from).await, "o:q_fake1:paid"), 1, "said once");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_restart_goes_on_getting_the_quote_and_posts_it() {
    let r = rig("or-resume", "result", SESSION_OK).await; let (url, f) = fake_server(1);
    set(&r.hub, &format!("buy.{T1}"), "t0").await; let o = r.hub.cfg.home.join("orders"); std::fs::create_dir_all(&o).unwrap();
    std::fs::write(o.join("q_fake1.json"), json!({"id":"q_fake1","token":TOKEN,"thread":T1,"server":url,"status":"quoting"}).to_string()).unwrap();
    let from = len(&r.hub).await; crate::settings::order::resume(r.ag.clone());
    let ev = until(&r.hub, from, 20, |ev| posted(ev, "q:q_fake1") == 1 && ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("order.wait.{T1}") && e["value"] != ""), "it waits on it again: {ev:?}"); assert!(f.lock().unwrap().hits.iter().all(|h| h.starts_with("GET")), "nothing is sent again");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_order_tools_are_refused_with_ordering_off_even_mid_order() {
    let (r, f, _d) = buy_rig("or-offq", 0).await; set(&r.hub, "order.enabled", "off").await; tokio::time::sleep(Duration::from_millis(100)).await;
    for (n, a) in [("order_quote", json!({"dir":"mfg/1"})), ("order_status", json!({})), ("order_ask", json!({"question":"?"}))] { let (ok, t) = call(&r.ag, n, a).await; assert!(!ok && t.contains("unknown tool"), "{n}: {t}") }
    assert!(f.lock().unwrap().hits.is_empty()); r.ag.shutdown();
}
/// BACKPLANE_COPY is read once a process, so the copy's half runs in a child (the shape of net/copy_outs.rs).
#[tokio::test(flavor = "multi_thread")] async fn copy_probe() {
    if std::env::var("BP_ORDER_COPY_PROBE").is_err() { return }
    assert!(crate::copy::on());
    let (r, f, d) = buy_rig("or-copy", 0).await;
    let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(!ok && t.contains("sends nothing"), "{t}");
    let (ok, t) = call(&r.ag, "order_review", json!({"action":"record","verdict":"ok"})).await; assert!(!ok, "{t}"); assert!(!d.join(".backplane/review.json").exists(), "nothing is written into the project");
    let (ok, _) = call(&r.ag, "order_review", json!({"action":"check"})).await; assert!(ok, "reading stays");
    let o = r.hub.cfg.home.join("orders"); std::fs::create_dir_all(&o).unwrap(); let url = r.ag.hub.setting("order.server").await.unwrap();
    std::fs::write(o.join("q_fake1.json"), json!({"id":"q_fake1","token":TOKEN,"thread":T1,"server":url,"status":"ready"}).to_string()).unwrap();
    crate::settings::order::resume(r.ag.clone()); let (_, st) = call(&r.ag, "order_status", json!({})).await; assert!(st.contains("sends nothing"), "{st}");
    assert!(crate::copy::rpc_refused("order.buy"));
    tokio::time::sleep(Duration::from_millis(400)).await; assert!(f.lock().unwrap().hits.is_empty(), "nothing reached the server: {:?}", f.lock().unwrap().hits); assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened")));
    r.ag.shutdown();
}
#[test] fn a_copy_sends_nothing_to_the_order_server() {
    let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, std::env::current_exe().unwrap());
    c.args(["agents::tests::order::copy_probe", "--exact", "--nocapture", "--test-threads=1"]).env("BP_ORDER_COPY_PROBE", "1").env("BACKPLANE_COPY", "1");
    let o = c.output().unwrap(); let out = String::from_utf8_lossy(&o.stdout); assert!(o.status.success() && out.contains("copy_probe ... ok"), "{out}{}", String::from_utf8_lossy(&o.stderr));
}

#[tokio::test(flavor = "multi_thread")] async fn the_judged_review_hands_the_evidence_and_keeps_the_answer_apart() {
    let r = rig("or-judged", "result", SESSION_OK).await; let dir = cwd(&r.ag).await;
    r.ag.add_tools(std::sync::Arc::new(crate::review::Tools(r.hub.clone()))); // main.rs registers them; the rig does not
    assert!(names(&r.ag).await.contains(&"design_review_judged".to_string()));
    std::fs::write(dir.join("a.kicad_pro"), "{}").unwrap();
    std::fs::write(dir.join("a.kicad_sch"), "(kicad_sch\n\t(lib_symbols\n\t\t(symbol \"lib:LDO\"\n\t\t\t(property \"Datasheet\" \"https://x/ldo.pdf\")\n\t\t\t(symbol \"LDO_1_1\"\n\t\t\t\t(pin power_in line\n\t\t\t\t\t(name \"VIN\")\n\t\t\t\t\t(number \"1\")\n\t\t\t\t)\n\t\t\t)\n\t\t)\n\t)\n\t(symbol\n\t\t(lib_id \"lib:LDO\")\n\t\t(at 10 10 0)\n\t\t(unit 1)\n\t\t(property \"Reference\" \"U1\")\n\t\t(property \"Value\" \"LDO\")\n\t\t(property \"Footprint\" \"x:SOT-23-5\")\n\t\t(property \"MPN\" \"AP2112K\")\n\t)\n)\n").unwrap();
    std::fs::write(dir.join("a.kicad_pcb"), "(kicad_pcb\n\t(footprint \"x:SOT-23-5\"\n\t\t(layer \"F.Cu\")\n\t\t(property \"Reference\" \"U1\"\n\t\t)\n\t\t(pad \"1\" smd rect (at -0.95 1.1) (size 0.6 1))\n\t\t(pad \"2\" smd rect (at 0 1.1) (size 0.6 1))\n\t)\n)\n").unwrap();
    let (ok, t) = call(&r.ag, "design_review", json!({"scope": "judged"})).await; assert!(ok, "{t}");
    let ev: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(ev["parts"][0]["reference"], "U1", "{ev}"); assert_eq!(ev["parts"][0]["datasheet"], "https://x/ldo.pdf"); assert!(ev["how"].as_str().unwrap().contains("never guess"));
    let (ok, t) = call(&r.ag, "design_review_judged", json!({"findings": [{"reference": "U1", "pin": "1", "severity": "must change", "title": "pin 1 is GND in the datasheet", "page": "p. 2, Figure 1", "confidence": 0.8}], "checked": ["U1"]})).await; assert!(ok, "{t}");
    let run: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(".backplane/design-review.json")).unwrap()).unwrap();
    assert_eq!(run["judged"]["findings"][0]["source"], "judged"); assert!(run["findings"].as_array().unwrap().iter().all(|f| f["source"] != "judged"), "never mixed into the deterministic findings");
    assert!(std::fs::read_to_string(dir.join(".backplane/review.md")).unwrap().contains("## Agent-judged (datasheets)"));
    assert!(crate::review::must_lines(&run, 8).iter().any(|l| l.contains("pin 1 is GND")), "a judged must-change reaches the order's issues");
    let (ok, _) = call(&r.ag, "design_review_judged", json!({"findings": [{"reference": "U1", "title": "x"}], "checked": []})).await; assert!(!ok, "no page, no finding");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn an_agents_plan_approve_only_asks_the_person() {
    let r = rig("or-plan", "result", SESSION_OK).await; let dir = cwd(&r.ag).await;
    r.ag.add_tools(std::sync::Arc::new(crate::plan::Tools(r.hub.clone())));
    std::fs::write(dir.join("a.kicad_pro"), "{}").unwrap(); std::fs::write(dir.join("a.kicad_pcb"), "(kicad_pcb)").unwrap();
    for n in crate::plan::NAMES { assert!(names(&r.ag).await.contains(&n.to_string()), "{n}") }
    let (ok, t) = call(&r.ag, "plan_approve", json!({"layer": "In1.Cu", "note": "the DDR corridors"})).await; assert!(ok, "{t}");
    let v: Value = serde_json::from_str(&t).unwrap(); assert_eq!((v["asked"].clone(), v["what"].clone()), (json!(true), json!("layer In1.Cu")));
    let pcb = dir.join("a.kicad_pcb").to_string_lossy().into_owned();
    let asks = crate::plan::events::open_asks(&pcb); assert_eq!(asks.len(), 1, "the request waits for the person"); assert_eq!(asks[0]["what"], "layer In1.Cu");
    // nothing the agent can call approves: no tool sends ApprovePlan (the person's plan.approve does, as the person)
    assert!(!crate::plan::defs().iter().any(|d| d["description"].as_str().unwrap_or("").contains("ApprovePlan")));
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn order_quote_refuses_unsupported_pcb_options_and_xlsx_before_asking_person() {
    let (r, _f, d) = buy_rig("or-fail-early", 0).await;
    let o = d.join("mfg/bad");
    std::fs::create_dir_all(o.join("gerbers")).unwrap();
    std::fs::write(o.join("gerbers/a.gtl"), "G04*").unwrap();
    std::fs::write(o.join("gerbers/Required_impedance_control.xlsx"), "PK").unwrap();
    std::fs::write(o.join("manifest.json"), json!({
        "spec": 1, "ship_to": "US", "ship_region": "CA",
        "parts": [{"name": "Main", "kind": "pcb", "qty": 5, "options": {"layers": 4, "via_fill": "epoxy_filled", "impedance": 50, "back_drill": true}}],
        "files": {"gerbers/a.gtl": "abc", "gerbers/Required_impedance_control.xlsx": "def"}
    }).to_string()).unwrap();
    let from = len(&r.hub).await;
    let (ok, t) = call(&r.ag, "order_quote", json!({"dir": "mfg/bad"})).await;
    assert!(!ok, "must fail early before asking person: {t}");
    assert!(t.contains("unknown option for pcb: back_drill") && !t.contains("unknown option for pcb: via_fill") && t.contains("Required_impedance_control.xlsx"), "{t}");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened")), "no approval card opened for invalid manifest");
    r.ag.shutdown();
}

// #2147: via fill, impedance and a stackup are asked for only while the order server's own list has them, and the person is never asked to send files for nothing
#[tokio::test(flavor = "multi_thread")] async fn an_option_the_order_server_lacks_is_refused_before_the_person_is_asked() {
    let (r, f, d) = buy_rig("or-later", 0).await; let o = d.join("mfg/1");
    let man = |opts: Value| std::fs::write(o.join("manifest.json"), json!({"spec":1,"ship_to":"Germany","parts":[{"name":"Main","kind":"pcb","qty":5,"options":opts}],"files":{"gerbers.zip":sha("ZIPBYTES")}}).to_string()).unwrap();
    man(json!({"layers":4,"via_fill":"epoxy_filled","stackup":"XX04161H-7628"}));
    let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await;
    assert!(!ok && t.contains("does not take via_fill, stackup yet") && t.contains("nothing was sent"), "{t}");
    tokio::time::sleep(Duration::from_millis(150)).await; assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened")), "nobody is asked");
    assert_eq!(f.lock().unwrap().hits, ["GET /v1/catalog HTTP/1.1"], "only the public list was read"); assert!(f.lock().unwrap().upload.is_empty());
    // a server that has them: the person is asked as ever
    f.lock().unwrap().later = true; let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(ok, "{t}"); ask_of(&r, from).await;
    // one that cannot be reached: refused, and a board without them is not held up by it
    set(&r.hub, "order.server", "http://127.0.0.1:9").await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(!ok && t.contains("could not be asked whether it takes via_fill"), "{t}");
    man(json!({"layers":4})); let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(ok, "{t}");
    r.ag.shutdown();
}

// ---- a review is of the files on disk now ----

/// A stand-in kicad-cli. Each run is a line in `$BP_REVIEW_DIR/runs`. DRC and ERC report one violation: the `VER_..` word of the file they
/// read, an error when it says bad, so a result says which version of the design it is of. The n-th Gerber export (a step after the DRC)
/// waits while `$BP_REVIEW_DIR/hold-n` is there; the DRC fails while `$BP_REVIEW_DIR/fail` is,
/// and does not end while `$BP_REVIEW_DIR/long` is; the ERC fails while `$BP_REVIEW_DIR/fail-erc` is.
#[cfg(unix)]
const REVIEW_CLI: &str = r#"#!/bin/sh
out=; prev=; last=; for a in "$@"; do [ "$prev" = -o ] && out=$a; prev=$a; last=$a; done
for a in "$@"; do case "$a" in *.kicad_pcb|*.kicad_sch) last=$a;; esac; done
echo "$1 $2" >> "$BP_REVIEW_DIR/runs"
v=$(sed -n 's/.*\(VER_[a-z0-9]*\).*/\1/p' "$last" 2>/dev/null | head -n 1)
sev=warning; case "$v" in *bad*) sev=error;; esac
one="[{\"type\":\"clearance\",\"severity\":\"$sev\",\"description\":\"$v\",\"items\":[]}]"
case "$1 $2" in
'pcb drc') [ "$v" = VER_two ] && : > "$BP_REVIEW_DIR/begun"; [ -e "$BP_REVIEW_DIR/fail" ] && { echo 'the board could not be loaded' >&2; exit 3; }; while [ -e "$BP_REVIEW_DIR/long" ]; do sleep 0.05; done; echo "{\"violations\":$one,\"unconnected_items\":[],\"schematic_parity\":[]}" > "$out";;
'sch erc') [ -e "$BP_REVIEW_DIR/fail-erc" ] && exit 3; echo "{\"sheets\":[{\"path\":\"/\",\"violations\":$one}]}" > "$out";;
'pcb export') n=$(grep -c 'pcb export' "$BP_REVIEW_DIR/runs"); while [ -e "$BP_REVIEW_DIR/hold-$n" ]; do sleep 0.05; done; echo 'G04*' > "$out/a-F_Cu.gtl";;
*) exit 1;;
esac
"#;
/// A parts service of the tests' own: it takes one part (its price steps known), writes each tool call to `parts`, and "parts" answers no
/// tool call before the DRC of the board as saved last has begun; "silent" takes every request and never answers.
#[cfg(unix)]
fn parts_service(case: &str, d: &std::path::Path) -> Option<String> {
    use std::io::{BufRead, Read, Write};
    let silent = match case { "parts" => false, "silent" => true, _ => return None };
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let url = format!("http://{}/mcp", l.local_addr().unwrap()); let d = d.to_path_buf();
    std::thread::spawn(move || for c in l.incoming().flatten() { let d = d.clone(); std::thread::spawn(move || {
        let mut c = std::io::BufReader::new(c); let mut n = 0;
        loop { let mut h = String::new(); if c.read_line(&mut h).unwrap_or(0) == 0 { return } if h.trim().is_empty() { break }
            if let Some((k, v)) = h.split_once(':') { if k.eq_ignore_ascii_case("content-length") { n = v.trim().parse().unwrap() } } }
        let mut b = vec![0; n]; if c.read_exact(&mut b).is_err() { return }
        let q: Value = serde_json::from_slice(&b).unwrap(); let tool = q["params"]["name"].as_str().unwrap_or("").to_string();
        { let mut f = std::fs::OpenOptions::new().create(true).append(true).open(d.join("parts")).unwrap(); writeln!(f, "{}", if tool.is_empty() { q["method"].as_str().unwrap() } else { &tool }).unwrap(); }
        if silent { std::thread::sleep(Duration::from_secs(60)); return }
        if tool == "jlc_get_part" { let end = Instant::now() + Duration::from_secs(60);
            while !d.join("begun").exists() && Instant::now() < end { std::thread::sleep(Duration::from_millis(20)) } }
        let part = json!({"lcsc":"C1","model":"LDO-1","stock":3,"library_type":"basic","prices":[{"qty":"1+","price":1.0},{"qty":"10+","price":0.5}]});
        let body = match q["id"].as_u64() { None => String::new(), Some(id) => json!({"jsonrpc":"2.0","id":id,"result":if tool == "jlc_get_part" { json!({"structuredContent":{"mpn":"LDO-1","total":1,"results":[part]}}) } else { json!({"structuredContent":{}}) }}).to_string() };
        let _ = c.get_mut().write_all(format!("HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", if body.is_empty() { 202 } else { 200 }, body.len()).as_bytes());
    }); });
    Some(url)
}
/// One case in a process of its own: the check loop and what it knows are the process's, and so is the environment.
#[cfg(unix)]
fn review_case(case: &str) {
    let d = dir(&format!("or-files-{case}")); let cli = d.join("review-cli"); // not "kicad-cli": the check loop puts a check off while it sees one that is not its own, of the tests beside this too
    crate::plat::tmp::exe(&cli, REVIEW_CLI);
    let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, std::env::current_exe().unwrap());
    c.args(["agents::tests::order::review_probe", "--exact", "--nocapture", "--test-threads=1"]).env("BP_REVIEW_PROBE", case).env("BP_REVIEW_DIR", &*d)
        .env("BACKPLANE_KICAD_CLI", &cli).env("BACKPLANE_STOCK_KICAD_CLI", d.join("none")).env("BACKPLANE_PCBPARTS_URL", parts_service(case, &d).unwrap_or("http://127.0.0.1:9/mcp".into())).env("BACKPLANE_PARTS_GAP_MS", "0")
        .env("BACKPLANE_CHECKS_FREE_MB", if case == "memory" { "100" } else { "64000" }).env("BACKPLANE_REVIEW_WAIT_SECS", if ["never", "long"].contains(&case) { "4" } else { "300" }).env("BACKPLANE_CHECKS_NO_SCOPE", "1");
    let o = c.output().unwrap(); let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success() && out.contains("review_probe ... ok"), "{out}{}", String::from_utf8_lossy(&o.stderr));
}
#[cfg(unix)] #[test] fn a_review_right_after_a_save_is_of_the_saved_files() { review_case("after") }
#[cfg(unix)] #[test] fn a_review_right_after_a_save_reads_the_saved_bom() { review_case("bom") }
#[cfg(unix)] #[test] fn a_save_during_a_review_runs_it_again() { review_case("during") }
#[cfg(unix)] #[test] fn an_order_review_right_after_a_save_finds_what_the_save_broke() { review_case("order") }
#[cfg(unix)] #[test] fn a_review_after_two_saves_in_a_row_is_of_the_last() { review_case("two") }
#[cfg(unix)] #[test] fn a_design_saved_in_every_pass_leaves_no_current_review() { review_case("always") }
#[cfg(unix)] #[test] fn an_unchanged_design_is_answered_from_the_kept_result() { review_case("same") }
#[cfg(unix)] #[test] fn a_record_is_held_against_the_rules_not_the_files_times() { review_case("times") }
#[cfg(unix)] #[test] fn an_older_hubs_wrongly_filed_review_is_not_current() { review_case("old") }
#[cfg(unix)] #[test] fn an_order_does_not_pass_on_a_drc_that_failed() { review_case("fails") }
#[cfg(unix)] #[test] fn an_order_does_not_pass_on_a_drc_that_never_started() { review_case("never") }
#[cfg(unix)] #[test] fn an_order_does_not_pass_on_a_drc_put_off_for_memory() { review_case("memory") }
#[cfg(unix)] #[test] fn an_order_takes_a_long_drc_once_it_has_ended() { review_case("long") }
#[cfg(unix)] #[test] fn a_review_does_not_wait_for_another_kicad_cli_and_a_background_check_does() { review_case("other") }
#[cfg(unix)] #[test] fn an_order_does_not_run_a_good_drc_again_for_a_failed_erc() { review_case("erc") }
#[cfg(unix)] #[test] fn a_review_does_not_take_a_drc_of_unsaved_edits() { review_case("unsaved") }
#[cfg(unix)] #[test] fn a_review_asks_for_the_parts_while_its_checks_run_and_two_ask_once() { review_case("parts") }
#[cfg(unix)] #[test] fn a_review_does_not_wait_long_for_a_silent_parts_service() { review_case("silent") }
#[cfg(unix)] #[test] fn a_project_without_a_board_is_ordered_without_a_drc() { review_case("noboard") }

#[tokio::test(flavor = "multi_thread")] async fn review_probe() {
    let Ok(case) = std::env::var("BP_REVIEW_PROBE") else { return };
    let tmp = std::path::PathBuf::from(std::env::var("BP_REVIEW_DIR").unwrap());
    let r = rig("or-files", "result", SESSION_OK).await; let d = cwd(&r.ag).await;
    set(&r.hub, &format!("buy.{T1}"), "t0").await; // the gate is a buy thread's
    r.ag.add_tools(std::sync::Arc::new(crate::review::Tools(r.hub.clone())));
    // a kicad-cli of somebody else's on this computer holds back the check loop's own runs: only "long" is to pass beside a real one
    if case != "long" { crate::files::kicad::checkrun::PRETEND_OTHER_CLI.store(2, std::sync::atomic::Ordering::SeqCst) }
    if case != "never" { crate::files::kicad::checkrun::start(&r.hub) }
    let save = |v: &str| std::fs::write(d.join("a.kicad_pcb"), format!("(kicad_pcb (title VER_{v}))")).unwrap();
    std::fs::write(d.join("a.kicad_pro"), "{}").unwrap(); std::fs::write(d.join("a.kicad_sch"), "(kicad_sch (title VER_sch))").unwrap(); if case != "noboard" { save("one") }
    // a Gerber set, so the review exports one to compare (its own missing layers are must-changes: only where the verdict is not looked at)
    if ["during", "always"].contains(&case.as_str()) { std::fs::create_dir_all(d.join("mfg/g")).unwrap(); std::fs::write(d.join("mfg/g/a-F_Cu.gtl"), "G04*").unwrap() }
    let runs = |k: &str| std::fs::read_to_string(tmp.join("runs")).unwrap_or_default().lines().filter(|l| k.is_empty() || *l == k).count();
    let hold = |n: usize| tmp.join(format!("hold-{n}"));
    let read = |f: &str| -> Value { serde_json::from_str(&std::fs::read_to_string(d.join(".backplane").join(f)).unwrap()).unwrap() };
    let fp = || crate::settings::order::fingerprint(&d);
    let drc = |v: &Value| v["findings"].as_array().unwrap().iter().filter(|f| f["source"] == "drc").map(|f| f["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let review = |scope: &'static str| { let ag = r.ag.clone(); async move { let (ok, t) = call(&ag, "design_review", json!({"scope": scope})).await; assert!(ok, "{t}"); } };
    let record = || { let ag = r.ag.clone(); async move { let (ok, t) = call(&ag, "order_review", json!({"action":"record","verdict":"ok","summary":"fine"})).await; assert!(ok, "{t}"); serde_json::from_str::<Value>(&t).unwrap() } };
    let check = || { let ag = r.ag.clone(); async move { let (ok, t) = call(&ag, "order_review", json!({"action":"check"})).await; assert!(ok, "{t}"); serde_json::from_str::<Value>(&t).unwrap() } };
    // the check loop has started this many of them by itself
    let started = |drc: usize, erc: usize| { let tmp = tmp.clone(); async move { let end = Instant::now() + Duration::from_secs(120);
        loop { let t = std::fs::read_to_string(tmp.join("runs")).unwrap_or_default(); let of = |k: &str| t.lines().filter(|l| *l == k).count();
            if of("pcb drc") >= drc && of("sch erc") >= erc { return } assert!(Instant::now() < end, "not started: {t}"); tokio::time::sleep(Duration::from_millis(50)).await } } };
    let exports = |n: usize| { let tmp = tmp.clone(); async move { let end = Instant::now() + Duration::from_secs(60);
        while std::fs::read_to_string(tmp.join("runs")).unwrap_or_default().lines().filter(|l| *l == "pcb export").count() < n { assert!(Instant::now() < end, "no export {n}"); tokio::time::sleep(Duration::from_millis(20)).await } } };
    let gate = || { let ag = r.ag.clone(); async move { call(&ag, "order_review", json!({"action":"gate"})).await.1 } };
    if !["never", "memory", "noboard"].contains(&case.as_str()) { review("full").await; assert_eq!(drc(&read("design-review.json")), ["VER_one"]) }
    match case.as_str() {
        "after" => {
            save("two"); review("full").await;
            let v = read("design-review.json"); assert_eq!(v["fingerprint"], fp()); assert_eq!(drc(&v), ["VER_two"], "the DRC filed under this design is of this design");
        }
        "bom" => {
            crate::files::kicad::bompanel::start(&r.hub);
            let bom = |v: &Value| v["findings"].as_array().unwrap().iter().filter(|f| f["rule"] == "bom_no_mpn").count();
            assert_eq!(bom(&read("design-review.json")), 0);
            std::fs::write(d.join("a.kicad_sch"), "(kicad_sch (title VER_sch)\n\t(symbol\n\t\t(lib_id \"lib:LDO\")\n\t\t(at 10 10 0)\n\t\t(unit 1)\n\t\t(in_bom yes)\n\t\t(on_board yes)\n\t\t(property \"Reference\" \"U1\")\n\t\t(property \"Value\" \"LDO\")\n\t)\n)\n").unwrap();
            review("full").await; assert_eq!(bom(&read("design-review.json")), 1, "the part the save added has no MPN");
        }
        "parts" | "silent" => {
            crate::files::kicad::bompanel::start(&r.hub); crate::files::kicad::parts::start(&r.hub);
            std::fs::write(d.join("a.kicad_sch"), "(kicad_sch (title VER_sch)\n\t(symbol\n\t\t(lib_id \"lib:LDO\")\n\t\t(at 10 10 0)\n\t\t(unit 1)\n\t\t(in_bom yes)\n\t\t(on_board yes)\n\t\t(property \"Reference\" \"U1\")\n\t\t(property \"Value\" \"LDO\")\n\t\t(property \"MPN\" \"LDO-1\")\n\t)\n)\n").unwrap(); save("two");
            let t = Instant::now(); tokio::join!(review("full"), review("order")); let took = t.elapsed();
            let v = read("design-review.json"); assert_eq!(drc(&v), ["VER_two"]);
            let pending = v["skipped"].as_array().unwrap().iter().any(|s| s == "BOM stock: lookup pending for U1");
            let asked = std::fs::read_to_string(tmp.join("parts")).unwrap(); let n = |k: &str| asked.lines().filter(|l| *l == k).count();
            if case == "silent" { assert!(pending, "{}", v["skipped"]); assert!(took < Duration::from_secs(20), "{took:?}"); assert_eq!(n("jlc_get_part"), 0);
                // an order goes on as with any passed review, told once of the parts
                const LINE: &str = "Parts not checked: the service did not answer, 1 of 1 lines. This matters only if the fab places the parts.";
                let v = { review("order").await; read("design-review.json") }; assert_eq!((&v["verdict"], &v["not_run"], &v["parts"]), (&json!("ok"), &json!([]), &json!({"open": 1, "of": 1, "why": "silent"})), "{v}");
                let (drcs, all) = (runs("pcb drc"), runs("")); let from = len(&r.hub).await;
                let out = record().await; assert_eq!(out["verdict"], "ok", "{out}"); assert_eq!((runs("pcb drc"), runs("")), (drcs, all), "only the parts were asked for again"); assert_eq!(check().await["state"], "current");
                assert!(std::fs::read_to_string(d.join(".backplane/review.md")).unwrap().contains(LINE));
                let told = || async { log_from(&r.hub, from).await.iter().filter(|e| is(e, "ActivityLogged") && e["summary"] == LINE).count() };
                assert_eq!(told().await, 0); for _ in 0..2 { assert!(gate().await.contains("current and passed")); assert_eq!(told().await, 1) }
                assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened")), "nothing is asked");
                // recorded again with nothing new: the thread was told
                record().await; gate().await; assert_eq!(told().await, 1);
            }
            // the service answered only once the DRC had begun: a review that waited for it first had none of its answer
            else { assert!(!pending, "{}", v["skipped"]); assert!(v["findings"].as_array().unwrap().iter().any(|f| f["rule"] == "bom_stock"), "3 in stock for default 5 boards: {}", v["findings"]); assert_eq!(n("jlc_get_part"), 1, "{asked}") }
        }
        "during" => {
            let n = runs("pcb export"); std::fs::write(hold(n + 1), "").unwrap();
            let t = tokio::spawn(review("full")); exports(n + 1).await; save("two"); std::fs::remove_file(hold(n + 1)).unwrap(); t.await.unwrap();
            let v = read("design-review.json"); assert_eq!(v["fingerprint"], fp()); assert_eq!(drc(&v), ["VER_two"], "the DRC filed under this design is of this design");
            assert_eq!(runs("pcb export"), n + 2, "run again once");
        }
        "order" => {
            assert_eq!(record().await["verdict"], "ok");
            save("bad"); let out = record().await;
            assert_eq!(out["verdict"], "issues", "{out}"); let rec = read("review.json"); assert_eq!(rec["issues"], json!(["VER_bad"])); assert_eq!(rec["fingerprint"], fp());
            let (_, t) = call(&r.ag, "order_review", json!({"action":"gate"})).await; assert!(t.contains("found issues"), "{t}");
        }
        "two" => {
            save("two"); save("three"); review("full").await;
            let v = read("design-review.json"); assert_eq!(v["fingerprint"], fp()); assert_eq!(drc(&v), ["VER_three"]);
        }
        "always" => {
            let n = runs("pcb export"); for i in [1, 2] { std::fs::write(hold(n + i), "").unwrap() }
            let t = tokio::spawn(record());
            for (i, v) in [(1, "two"), (2, "bad")] { exports(n + i).await; save(v); std::fs::remove_file(hold(n + i)).unwrap() }
            let out = t.await.unwrap(); assert_eq!(out["current"], false, "{out}"); assert_eq!(runs("pcb export"), n + 2, "twice, not for ever");
            let v = read("design-review.json"); assert_eq!(v["fingerprint"], ""); assert!(v["skipped"][0].as_str().unwrap().starts_with("The design was saved while the review ran"), "{}", v["skipped"]);
            assert_eq!(check().await["state"], "none"); let (_, t) = call(&r.ag, "order_review", json!({"action":"gate"})).await; assert!(t.contains("no current manufacturing review"), "{t}");
        }
        "times" => {
            // a fresh checkout, and a KiCad that wrote the project file for its window settings: other times, the same rules
            assert_eq!(record().await["verdict"], "ok");
            for f in ["a.kicad_pcb", "a.kicad_sch"] { let p = d.join(f); let b = std::fs::read(&p).unwrap(); std::fs::remove_file(&p).unwrap(); std::fs::write(&p, b).unwrap() }
            std::fs::write(d.join("a.kicad_pro"), r#"{"board":{"viewports":[{"name":"v"}]}}"#).unwrap();
            assert_eq!(check().await["state"], "current");
            std::fs::write(d.join("a.kicad_pro"), r#"{"board":{"design_settings":{"rules":{"min_clearance":0.1}}}}"#).unwrap();
            assert_eq!(check().await["state"], "stale");
        }
        "same" => {
            let (n, m) = (runs("pcb drc"), runs("sch erc"));
            review("full").await; review("order").await; assert_eq!((runs("pcb drc"), runs("sch erc")), (n, m), "a kept DRC and ERC are not run again");
            let all = runs(""); let at = read("design-review.json");
            assert_eq!(record().await["verdict"], "ok"); assert_eq!(record().await["verdict"], "ok");
            assert_eq!(runs(""), all, "the kept order review answers with no run at all"); assert_eq!(read("design-review.json"), at); assert_eq!(check().await["state"], "current");
        }
        "old" => {
            record().await;
            // what an older hub left: a record and a kept run under a fingerprint without the rules, whichever version its DRC was of
            let older = || { let mut rec = read("review.json"); rec["fingerprint"] = json!(crate::settings::order::design_print(&d)); rec.as_object_mut().unwrap().remove("rev"); std::fs::write(d.join(".backplane/review.json"), rec.to_string()).unwrap() };
            older(); let said = check().await; assert_eq!(said["state"], "stale", "it cannot tell whether the rules changed"); assert!(said["why"].as_str().unwrap().contains("earlier Backplane"), "{said}");
            save("bad"); let mut v = read("design-review.json"); v["fingerprint"] = json!(crate::settings::order::design_print(&d)); std::fs::write(d.join(".backplane/design-review.json"), v.to_string()).unwrap(); older();
            let said = check().await; assert_eq!((said["state"].clone(), said["verdict"].clone()), (json!("stale"), json!("ok")));
            assert_eq!(record().await["verdict"], "issues", "it is not taken for this design's review");
        }
        "fails" => {
            std::fs::write(tmp.join("fail"), "").unwrap(); save("two"); let from = len(&r.hub).await;
            let out = record().await; let why = "DRC did not run on the saved board: kicad-cli drc failed (exit 3): the board could not be loaded";
            assert_eq!(out["verdict"], "issues", "{out}"); assert_eq!(read("review.json")["issues"], json!([why]));
            assert!(gate().await.contains("found issues")); let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await;
            assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().unwrap().contains(why)), "the person is told: {ev:?}");
            assert!(ev.iter().any(|e| is(e, "AskOpened") && e["options"] == "Fix them first\nOrder anyway"), "{ev:?}");
            // recorded again with the cause still there: one more try, and the person is asked again
            let n = runs("pcb drc"); assert_eq!(record().await["verdict"], "issues"); assert_eq!(runs("pcb drc"), n + 1, "tried once more, once");
            // and with it gone: the same files pass, with nothing saved and no review asked for
            std::fs::remove_file(tmp.join("fail")).unwrap(); assert_eq!(record().await["verdict"], "ok"); assert_eq!(runs("pcb drc"), n + 2);
            assert_eq!(read("review.json")["issues"], json!([])); assert!(gate().await.contains("current and passed"));
            assert_eq!(record().await["verdict"], "ok"); assert_eq!(runs("pcb drc"), n + 2, "a run in which all ran is kept");
        }
        "never" | "memory" => {
            let t = Instant::now(); let out = record().await; assert_eq!(out["verdict"], "issues", "{out}"); let is = read("review.json")["issues"].clone();
            let why = if case == "never" { "it had not started after 4 seconds" } else { "it needs about 2.0 GB free and 0.0 GB is free" };
            if case == "memory" { // the wait is five minutes here, and the agent's own review does not say "ok" either
                assert!(t.elapsed() < Duration::from_secs(60), "{:?}", t.elapsed()); let (_, t) = call(&r.ag, "design_review", json!({})).await; let v: Value = serde_json::from_str(&t).unwrap();
                assert_eq!((&v["verdict"], &v["counts"]["error"], &v["not_run"]), (&json!("issues"), &json!(0), &is), "{v}");
            }
            assert!(is[0].as_str().unwrap().starts_with(&format!("DRC did not run on the saved board: {why}")), "{is}");
            assert!(is[1].as_str().unwrap().starts_with(&format!("ERC did not run on the saved schematic: {why}")), "{is}");
            assert!(gate().await.contains("found issues"));
            // recorded again with the cause still there: a round of waiting (4 s here), not one after the other ("fails" counts the tries)
            let t = Instant::now(); assert_eq!(record().await["verdict"], "issues"); assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
            if case == "never" { // and with it gone
                crate::files::kicad::checkrun::start(&r.hub); started(1, 1).await; assert_eq!(record().await["verdict"], "ok"); assert_eq!(drc(&read("design-review.json")), ["VER_one"]); assert!(gate().await.contains("current and passed"));
            }
        }
        "long" => {
            let n = runs("pcb drc"); std::fs::write(tmp.join("long"), "").unwrap(); save("two");
            // asked for, as a review asks: the check loop's own would wait for a kicad-cli of somebody else's
            let pro = json!({"project": d.join("a.kicad_pro"), "saved": true}); { use crate::files::kicad::checkrun as cr; cr::watch_now(&r.hub, pro["project"].as_str().unwrap()).await.unwrap(); cr::request(&r.hub, "kicad.checks.run", &pro).await.unwrap(); }
            started(n + 1, 0).await;
            assert_eq!(record().await["verdict"], "issues"); assert_eq!(read("review.json")["issues"], json!(["DRC did not run on the saved board: it had not ended after 4 seconds"]));
            // recorded again while that DRC still runs: its result is taken when it ends, no other is started
            let t = tokio::spawn(record()); tokio::time::sleep(Duration::from_millis(500)).await; std::fs::remove_file(tmp.join("long")).unwrap();
            assert_eq!(t.await.unwrap()["verdict"], "ok"); assert_eq!(drc(&read("design-review.json")), ["VER_two"]); assert_eq!(runs("pcb drc"), n + 1);
        }
        "other" => {
            use crate::files::kicad::checkrun as cr; let pro = d.join("a.kicad_pro").to_string_lossy().into_owned();
            cr::PRETEND_OTHER_CLI.store(1, std::sync::atomic::Ordering::SeqCst);
            // after a save the check loop's own run is put off, and stays so
            let n = runs("pcb drc"); save("two"); let end = Instant::now() + Duration::from_secs(60);
            loop { let s = cr::watch_now(&r.hub, &pro).await.unwrap(); if s["drc"]["state"] == "deferred" { assert_eq!(s["drc"]["reason"], "another kicad-cli is running"); break }
                assert!(Instant::now() < end && runs("pcb drc") == n, "a background check does not wait: {s}"); tokio::time::sleep(Duration::from_millis(100)).await }
            tokio::time::sleep(Duration::from_millis(crate::files::kicad::findings::DEFER_MS + 1000)).await; assert_eq!(runs("pcb drc"), n, "it still waits at the next look");
            // the review asks for one: it runs beside it
            review("full").await; assert_eq!(drc(&read("design-review.json")), ["VER_two"]); assert_eq!(runs("pcb drc"), n + 1);
            assert_eq!(record().await["verdict"], "ok"); assert!(gate().await.contains("current and passed"));
            // the other one gone, the background check runs again by itself
            cr::PRETEND_OTHER_CLI.store(2, std::sync::atomic::Ordering::SeqCst); save("three"); started(n + 2, 0).await;
        }
        "erc" => {
            std::fs::write(tmp.join("fail-erc"), "").unwrap(); std::fs::write(d.join("a.kicad_sch"), "(kicad_sch (title VER_sch2))").unwrap();
            assert_eq!(record().await["verdict"], "issues"); let is = read("review.json")["issues"].clone(); assert_eq!(is.as_array().unwrap().len(), 1, "{is}");
            assert!(is[0].as_str().unwrap().starts_with("ERC did not run on the saved schematic: "), "{is}"); let n = runs("pcb drc");
            std::fs::remove_file(tmp.join("fail-erc")).unwrap(); assert_eq!(record().await["verdict"], "ok"); assert_eq!(runs("pcb drc"), n, "the DRC was good");
        }
        "unsaved" => {
            crate::files::kicad::checkrun::pretend_unsaved_drc(&d.join("a.kicad_pro").to_string_lossy(), "VER_unsaved"); let n = runs("pcb drc");
            assert_eq!(record().await["verdict"], "ok"); assert_eq!(drc(&read("design-review.json")), ["VER_one"], "of the saved board"); assert_eq!(runs("pcb drc"), n + 1);
        }
        "noboard" => { let out = record().await; assert_eq!(out["verdict"], "ok", "{out}"); assert_eq!((runs("pcb drc"), runs("sch erc")), (0, 1)); assert_eq!(read("design-review.json")["not_run"], json!([])) }
        _ => panic!("{case}"),
    }
    r.ag.shutdown();
}

// ---- an assembled order names no do-not-populate part ----

/// The project `b` in the thread's folder, its order in mfg/1 naming `pos` in the placement file, and a kicad-cli that answers for `ps`.
#[cfg(unix)]
async fn assembled_order(r: &super::lost::Rig, d: &std::path::Path, ps: &[crate::settings::order_placed::tests::P<'_>], pos: &[&str], assemble: u64) {
    use crate::settings::order_placed::tests as t;
    t::project(d, "b", ps); let c = d.join(".cli"); std::fs::create_dir_all(&c).unwrap();
    for (n, a) in [("pos", &["pcb", "export", "pos"][..]), ("pos-x", &["pcb", "export", "pos", "--exclude-dnp"]), ("netlist", &["sch", "export", "netlist"])] { std::fs::write(c.join(n), t::answers(ps, a)).unwrap() }
    let q = c.display();
    crate::plat::tmp::exe(c.join("kicad-cli"), &format!("#!/bin/sh\n[ \"$2\" = export ] || {{ echo 10.0.9; exit 0; }}\nf=$3; case \" $* \" in *' --exclude-dnp '*) f=$3-x;; esac\nwhile [ $# -gt 0 ]; do [ \"$1\" = -o ] && o=$2; shift; done\ncat '{q}'/$f > \"$o\"\n"));
    set(&r.hub, "kicad.path", &c.join("kicad-cli").to_string_lossy()).await;
    let o = d.join("mfg/1"); std::fs::create_dir_all(o.join("b")).unwrap(); let _ = std::fs::remove_file(o.join("gerbers.zip"));
    std::fs::write(o.join("b/positions.csv"), format!("Designator,Mid X,Mid Y,Rotation,Layer\n{}", pos.iter().map(|p| format!("{p},1,2,0,top\n")).collect::<String>())).unwrap();
    std::fs::write(o.join("b/bom.csv"), "Designator,Quantity,Value,Footprint,MPN,Manufacturer\n\"R1,R3\",2,\"10k, 1%\",P,MPN-A,X\n").unwrap();
    let of = |f: &str| sha(&std::fs::read_to_string(o.join(f)).unwrap());
    std::fs::write(o.join("manifest.json"), json!({"spec":1,"ship_to":"DE","parts":[{"name":"b","kind":"pcb","qty":5,"assemble":assemble,"files":{"positions":"b/positions.csv","bom":"b/bom.csv"}}],"files":{"b/positions.csv":of("b/positions.csv"),"b/bom.csv":of("b/bom.csv")}}).to_string()).unwrap();
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn an_order_that_places_a_do_not_populate_part_stops_before_the_person_is_asked() {
    use crate::settings::order_placed::tests::MARKED;
    let (r, f, d) = buy_rig("or-dnp", 0).await; assembled_order(&r, &d, &MARKED, &["R1", "R2", "R3"], 2).await;
    let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await;
    assert!(!ok && t.contains("b/positions.csv names R2 (row 3), marked do-not-populate") && t.contains("Export this board's files again into a new mfg/ folder"), "{t}");
    tokio::time::sleep(Duration::from_millis(150)).await; assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened")), "nobody is asked to send it");
    // the same board bare, then exported again: both go on to the person
    assembled_order(&r, &d, &MARKED, &["R1", "R2", "R3"], 0).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(ok, "{t}");
    assembled_order(&r, &d, &MARKED, &["R1", "R3"], 2).await; let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(ok && t.contains("End your turn now"), "{t}");
    ask_of(&r, from).await; assert!(f.lock().unwrap().hits.is_empty(), "nothing left this machine");
    r.ag.shutdown();
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn a_kicad_cli_that_hangs_stops_the_quote_and_the_send_and_leaves_no_wait() {
    use crate::settings::order_placed::tests::MARKED;
    let hang = |d: &std::path::Path| { let f = d.join(".cli/kicad-cli"); let t = std::fs::read_to_string(&f).unwrap().replace("\nf=$3;", "\nexec sleep 600\nf=$3;"); assert!(t.contains("sleep 600")); crate::plat::tmp::exe(&f, &t) };
    let late = |t: &str| t.contains("kicad-cli took longer than 10 s") && t.contains("nothing was sent");
    let quote = async {
        let (r, f, d) = buy_rig("or-dnp-hq", 0).await; assembled_order(&r, &d, &MARKED, &["R1", "R3"], 2).await; hang(&d);
        let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(!ok && late(&t), "{t}");
        assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened"))); assert!(f.lock().unwrap().hits.is_empty(), "nothing left this machine"); r.ag.shutdown();
    };
    let send = async {
        let (r, f, d) = buy_rig("or-dnp-hs", 0).await; assembled_order(&r, &d, &MARKED, &["R1", "R3"], 2).await;
        let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(ok, "{t}"); let ask = ask_of(&r, from).await; hang(&d);
        let from = len(&r.hub).await; assert_eq!(rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":"accept"})).await["ok"], true);
        let ev = until(&r.hub, from, 60, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
        let said = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "system").unwrap()["text"].as_str().unwrap(); assert!(late(said), "{said}");
        waits_no_more(&r, "or-dnp-hs").await; assert!(f.lock().unwrap().hits.is_empty(), "nothing left this machine"); r.ag.shutdown();
    };
    tokio::join!(quote, send);
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn a_send_of_an_order_asked_before_the_check_is_held_against_the_design_too() {
    use crate::settings::order_placed::tests::{MARKED, PLAIN};
    let (r, f, d) = buy_rig("or-dnp-old", 0).await; assembled_order(&r, &d, &PLAIN, &["R1", "R2", "R3"], 2).await;
    let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(ok, "no part is marked: {t}"); let ask = ask_of(&r, from).await;
    let shown = std::fs::read(d.join("mfg/1/manifest.json")).unwrap(); assembled_order(&r, &d, &MARKED, &["R1", "R2", "R3"], 2).await; std::fs::write(d.join("mfg/1/manifest.json"), shown).unwrap(); // the very files the person was shown, and a design that marks R2
    let from = len(&r.hub).await; assert_eq!(rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":"accept"})).await["ok"], true);
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    let said = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "system").unwrap()["text"].as_str().unwrap(); assert!(said.contains("nothing was sent: b/positions.csv names R2"), "{said}");
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("order.wait.{T1}") && e["value"] == ""), "the thread waits no more: {ev:?}");
    assert!(f.lock().unwrap().hits.is_empty(), "nothing left this machine"); r.ag.shutdown();
}

/// The two-layer board `b` in the thread's folder and its order in mfg/1, whose Gerbers carry its name.
fn board_order(d: &std::path::Path, change: impl Fn(&mut Value)) {
    crate::settings::order_placed::tests::project(d, "b", &crate::settings::order_placed::tests::PLAIN); let o = d.join("mfg/1"); std::fs::create_dir_all(o.join("b/gerbers")).unwrap(); let _ = std::fs::remove_file(o.join("gerbers.zip"));
    std::fs::write(o.join("b/gerbers/b-F_Cu.gtl"), "M02*\n").unwrap();
    let mut p = json!({"name":"Main","kind":"pcb","qty":5,"assemble":0,"options":{"layers":2},"files":{"gerbers":"b/gerbers"}}); change(&mut p);
    std::fs::write(o.join("manifest.json"), json!({"spec":1,"ship_to":"DE","parts":[p],"files":{"b/gerbers/b-F_Cu.gtl":sha("M02*\n")}}).to_string()).unwrap();
}
#[tokio::test(flavor = "multi_thread")] async fn an_order_whose_numbers_cannot_be_right_asks_nobody() {
    let (r, f, d) = buy_rig("or-numbers", 0).await; let from = len(&r.hub).await;
    board_order(&d, |p| { p["assemble"] = json!(50); p["options"]["layers"] = json!(4) });
    let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await;
    assert!(!ok && t.contains("assemble is 50, but qty is 5") && t.contains("options.layers is 4, but the saved board has 2 copper layers") && t.contains("Nobody was asked and nothing was sent"), "{t}");
    tokio::time::sleep(Duration::from_millis(150)).await; assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened"))); assert!(f.lock().unwrap().hits.is_empty());
    r.ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn the_question_says_that_kicad_has_unsaved_edits() {
    use crate::files::kicad::embed;
    let (r, _f, d) = buy_rig("or-unsaved", 0).await; board_order(&d, |_| {}); let pro = d.join("b.kicad_pro").to_string_lossy().into_owned();
    let (_route, _rx) = embed::register_stand_in_route(&pro); embed::set_unsaved_docs_for_test(&pro, vec!["b.kicad_pcb".into()]);
    let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(ok, "{t}"); let ask = ask_of(&r, from).await;
    embed::set_unsaved_docs_for_test(&pro, vec![]); let q = ask["detail"].as_str().unwrap();
    assert!(q.contains("\n\nKiCad has changes that are not saved (b.kicad_pcb). They are not in this package.\n\nb/gerbers/b-F_Cu.gtl"), "{q}");
    let from = len(&r.hub).await; assert!(call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await.0); let ask = ask_of(&r, from).await; assert!(!ask["detail"].as_str().unwrap().contains("not saved"), "{ask}");
    r.ag.shutdown();
}

// ---- what the person approved is what leaves this computer ----

const DRILL: &str = "M48\nT1C0.3\nX1Y1\nM30\n";
const PARTS: &str = "Designator,Quantity,Value,MPN,LCSC\n\"R1,R2\",2,10k,MPN-A,C1\n";
/// An order of a board without a KiCad project, so nothing but the files themselves is looked at. `hashes`: the manifest gives them.
fn plain_order(d: &std::path::Path, hashes: bool) {
    let o = d.join("mfg/1"); std::fs::create_dir_all(o.join("b")).unwrap(); let _ = std::fs::remove_file(o.join("gerbers.zip"));
    std::fs::write(o.join("b/a.drl"), DRILL).unwrap(); std::fs::write(o.join("b/bom.csv"), PARTS).unwrap(); let h = |t: &str| if hashes { sha(t) } else { String::new() };
    std::fs::write(o.join("manifest.json"), json!({"spec":1,"ship_to":"DE","parts":[{"name":"b","kind":"pcb","qty":5,"assemble":2,"options":{"finish":"enig"},"files":{"bom":"b/bom.csv"}}],"files":{"b/a.drl":h(DRILL),"b/bom.csv":h(PARTS)}}).to_string()).unwrap();
}
/// The question for that order, and its record on disk.
async fn asked_for(r: &super::lost::Rig) -> (Value, std::path::PathBuf) {
    let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(ok, "{t}"); let ask = ask_of(r, from).await;
    let f = r.hub.cfg.home.join(format!("orders/ask-{}.json", ask["id"].as_str().unwrap())); (ask, f)
}
/// A line of the thread about its order (the hub says other things there too: the folder's first snapshot).
fn is_note(e: &Value) -> bool { is(e, "ActivityLogged") && e["kind"] == "order" && e["thread"] == T1 }
/// The person presses Send: what the agent is told, and the lines the person reads.
async fn send(r: &super::lost::Rig, ask: &Value) -> (String, Vec<String>) {
    let from = len(&r.hub).await; assert_eq!(rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":"accept"})).await["ok"], true);
    let ev = until(&r.hub, from, 120, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    let left = r.hub.cfg.home.join("cache/order-send"); assert_eq!(std::fs::read_dir(&left).map_or(0, |d| d.count()), 0, "no private copy stays");
    (ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "system").unwrap()["text"].as_str().unwrap().to_string(),
        ev.iter().filter(|e| is_note(e)).map(|e| e["summary"].as_str().unwrap_or("").to_string()).collect())
}
/// The thread waits on no quote. The log has a message before the hub's model has what was written with it, so a test that saw it there looks again for a while.
async fn waits_no_more(r: &super::lost::Rig, name: &str) {
    let (key, end) = (format!("order.wait.{T1}"), Instant::now() + Duration::from_secs(10));
    loop {
        let v = r.hub.setting(&key).await.unwrap_or_default(); if v.is_empty() { return }
        assert!(Instant::now() < end, "{name}: the thread still waits on its order ({v})"); tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
fn posts(f: &Shared) -> usize { f.lock().unwrap().hits.iter().filter(|h| h.starts_with("POST /v1/quotes ")).count() }
#[tokio::test(flavor = "multi_thread")] async fn a_file_that_changed_after_the_question_is_not_sent() {
    type Change = fn(&std::path::Path);
    let named = |says: &str| says.split("; ").map(|w| w.split(' ').next().unwrap()).collect::<Vec<_>>().join(", ");
    let cases: [(&str, bool, Change, &str); 8] = [
        ("bom", true, |o| std::fs::write(o.join("b/bom.csv"), PARTS.replace("10k", "22k")).unwrap(), "b/bom.csv has changed"),
        ("drill", true, |o| std::fs::write(o.join("b/a.drl"), DRILL.replace("0.3", "0.8")).unwrap(), "b/a.drl has changed"),
        ("gone", true, |o| std::fs::remove_file(o.join("b/a.drl")).unwrap(), "b/a.drl is gone"),
        ("link", true, |o| { std::fs::rename(o.join("b/a.drl"), o.join("../a.drl")).unwrap(); crate::plat::fs::symlink(o.join("../a.drl"), o.join("b/a.drl")).unwrap() }, "b/a.drl is a link now"),
        ("nohash", false, |o| std::fs::write(o.join("b/bom.csv"), PARTS.replace("10k", "22k")).unwrap(), "b/bom.csv has changed"),
        // the agent exported again into the same folder: the manifest fits the files, and nobody was asked about either
        ("both", true, |o| { let new = PARTS.replace("10k", "22k"); std::fs::write(o.join("b/bom.csv"), &new).unwrap(); let m = std::fs::read_to_string(o.join("manifest.json")).unwrap(); std::fs::write(o.join("manifest.json"), m.replace(&sha(PARTS), &sha(&new))).unwrap() }, "manifest.json has changed; b/bom.csv has changed"),
        ("added", true, |o| { std::fs::write(o.join("b/c.drl"), DRILL).unwrap(); let mut m: Value = serde_json::from_str(&std::fs::read_to_string(o.join("manifest.json")).unwrap()).unwrap(); m["files"]["b/c.drl"] = json!(sha(DRILL)); std::fs::write(o.join("manifest.json"), m.to_string()).unwrap() }, "manifest.json has changed"),
        ("restart", true, |o| std::fs::write(o.join("b/bom.csv"), PARTS.replace("10k", "22k")).unwrap(), "b/bom.csv has changed"),
    ];
    for (name, hashes, change, says) in cases {
        let (r, f, d) = buy_rig(&format!("or-bound-{name}"), 0).await; plain_order(&d, hashes); let (ask, _) = asked_for(&r).await; change(&d.join("mfg/1"));
        if name == "restart" { r.ag.order_asks.lock().unwrap().clear() }
        let (told, lines) = send(&r, &ask).await;
        assert!(told.contains("nothing was sent") && told.contains(says) && told.contains("Call order_quote again"), "{name}: {told}");
        assert_eq!(lines, [format!("Not sent: in mfg/1 these files are no longer as you approved them: {}.", named(says))], "{name}: one line for the person, and it does not say that it was sent");
        assert!(f.lock().unwrap().hits.is_empty(), "{name}: nothing left this computer"); waits_no_more(&r, name).await;
        r.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn a_file_beside_the_approved_ones_stays_here() {
    let (r, f, d) = buy_rig("or-bound-beside", 0).await; plain_order(&d, true); let (ask, _) = asked_for(&r).await; std::fs::write(d.join("mfg/1/b/secret.drl"), "SECRET").unwrap();
    let (_, lines) = send(&r, &ask).await; assert_eq!(lines, ["Sent for a quote: 2 files from mfg/1"]); let up = f.lock().unwrap().upload.clone(); assert!(up.contains("T1C0.3") && !up.contains("secret.drl") && !up.contains("SECRET"), "{up}");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_file_changed_during_the_upload_goes_as_it_was_approved() {
    let (r, f, d) = buy_rig("or-bound-during", 0).await; plain_order(&d, false);
    // far more than the connection holds: the server lets it wait, and the end is read after the change
    let big = |end: &str| format!("{}{end}", "G04 0123456789*\n".repeat(1 << 20)); let at = d.join("mfg/1/b/a.drl"); std::fs::write(&at, big("END-APPROVED")).unwrap();
    let (ask, _) = asked_for(&r).await; let new = big("END-CHANGED!"); f.lock().unwrap().during = Some(Box::new(move || { std::fs::write(&at, new).unwrap(); std::thread::sleep(Duration::from_millis(200)) }));
    let (told, _) = send(&r, &ask).await; assert!(told.contains("The quote is posted"), "{told}");
    let g = f.lock().unwrap(); assert!(g.during.is_none(), "the change was made while it went"); assert!(g.upload.contains("END-APPROVED") && !g.upload.contains("END-CHANGED!"), "the approved file went"); drop(g);
    assert!(std::fs::read_to_string(d.join("mfg/1/b/a.drl")).unwrap().ends_with("END-CHANGED!")); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_question_without_the_files_hashes_is_asked_again() {
    let (r, f, d) = buy_rig("or-bound-old", 0).await; plain_order(&d, true); let (ask, kept) = asked_for(&r).await;
    // the record an earlier Backplane left, found after the update
    let mut j: Value = serde_json::from_str(&std::fs::read_to_string(&kept).unwrap()).unwrap(); j.as_object_mut().unwrap().remove("sums"); std::fs::write(&kept, j.to_string()).unwrap(); r.ag.order_asks.lock().unwrap().clear();
    let (told, lines) = send(&r, &ask).await; assert!(told.contains("nothing was sent: the question was opened by an earlier Backplane") && told.contains("Call order_quote again"), "{told}"); assert_eq!(lines, ["Not sent: an earlier Backplane asked you, and it did not note what is in the files. A new question is needed."]);
    assert!(f.lock().unwrap().hits.is_empty()); let (ask, _) = asked_for(&r).await; let (told, _) = send(&r, &ask).await; assert!(told.contains("The quote is posted"), "asked again it goes: {told}"); assert_eq!(posts(&f), 1);
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_parts_list_is_checked_again_on_send() {
    // a question from before a check: its record is of a parts list this Backplane would not have asked about
    for (name, bom, says) in [("qty", PARTS.replace(",2,", ",3,"), "qty 3 != 2 designators"), ("rows", format!("{PARTS}R3,1,10k,MPN-A,C1\n"), "ungrouped BOM")] {
        let (r, f, d) = buy_rig(&format!("or-again-{name}"), 0).await; plain_order(&d, false); let (ask, kept) = asked_for(&r).await;
        std::fs::write(d.join("mfg/1/b/bom.csv"), &bom).unwrap(); let mut j: Value = serde_json::from_str(&std::fs::read_to_string(&kept).unwrap()).unwrap(); if j["sums"].is_object() { j["sums"]["b/bom.csv"] = json!(sha(&bom)); } std::fs::write(&kept, j.to_string()).unwrap(); r.ag.order_asks.lock().unwrap().clear();
        let (told, lines) = send(&r, &ask).await; assert!(told.contains("nothing was sent") && told.contains(says), "{name}: {told}"); assert!(lines.len() == 1 && lines[0].starts_with("Not sent: the last check of the files found a problem: ") && lines[0].contains(says), "{lines:?}"); assert!(f.lock().unwrap().hits.is_empty(), "{name}");
        r.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn eight_answers_at_once_send_once_and_none_is_an_error() {
    let (r, f, d) = buy_rig("or-twice", 0).await; plain_order(&d, true); let (ask, _) = asked_for(&r).await; let from = len(&r.hub).await; let gate = Arc::new(tokio::sync::Barrier::new(8));
    let all: Vec<_> = (0..8).map(|_| { let (hub, id, gate) = (r.hub.clone(), ask["id"].clone(), gate.clone()); tokio::spawn(async move { gate.wait().await; rpc(&hub, "ask.answer", json!({"id":id,"answer":"accept"})).await }) }).collect();
    for t in all { let a = t.await.unwrap(); assert!(a["ok"] == true && a["error"].is_null(), "each app hears that it is answered: {a}"); }
    until(&r.hub, from, 30, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await; tokio::time::sleep(Duration::from_millis(500)).await; let ev = log_from(&r.hub, from).await;
    assert_eq!(posts(&f), 1); assert_eq!(ev.iter().filter(|e| is(e, "AskClosed")).count(), 1, "{ev:?}"); assert_eq!(ev.iter().filter(|e| is_note(e)).map(|e| e["summary"].as_str().unwrap()).collect::<Vec<_>>(), ["Sent for a quote: 2 files from mfg/1"]);
    let told: Vec<String> = ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "system").map(|e| e["text"].to_string()).collect(); assert!(told.len() == 1 && told[0].contains("The quote is posted"), "{told:?}");
    // one that comes later still
    let from = len(&r.hub).await; assert_eq!(rpc(&r.hub, "ask.answer", json!({"id":ask["id"],"answer":"accept"})).await["ok"], true); tokio::time::sleep(Duration::from_millis(200)).await; assert_eq!((posts(&f), log_from(&r.hub, from).await.iter().filter(|e| is_note(e)).count()), (1, 0));
    r.ag.shutdown();
}
const UNKNOWN: &str = "It is not known whether the order server took the files: no clear answer came back. Nothing was ordered or charged. If it did, Backplane cannot look that quote up; ask for a new quote here when you want one.";
/// A full disk: a Send (or a Not now) that could not be kept sends nothing and leaves the card; pressed again once there is space it counts, once.
#[tokio::test(flavor = "multi_thread")] async fn a_send_that_could_not_be_kept_sends_nothing_and_can_be_pressed_again() {
    let (r, f, d) = buy_rig("or-full", 0).await; plain_order(&d, true); let (ask, kept) = asked_for(&r).await; let id = ask["id"].as_str().unwrap(); let from = len(&r.hub).await;
    for answer in ["accept", "decline"] {
        r.hub.fail_writes.store(true, Relaxed); assert_eq!(r.ag.answer(id, answer).await, Err(NOT_STORED.to_string())); tokio::time::sleep(Duration::from_millis(300)).await; r.hub.fail_writes.store(false, Relaxed);
        assert!(f.lock().unwrap().hits.is_empty(), "{answer}: nothing left this computer"); assert_eq!(len(&r.hub).await, from);
        assert!(r.ag.world().await.asks.contains_key(id) && kept.is_file() && !note_of(&r, &ask).exists(), "{answer}: the card and its record are there");
    }
    // the record is there for a hub that starts now, too
    r.ag.order_asks.lock().unwrap().clear();
    let (told, lines) = send(&r, &ask).await; assert!(told.contains("The quote is posted"), "{told}"); assert_eq!(lines, ["Sent for a quote: 2 files from mfg/1"]);
    let up = f.lock().unwrap().hits.iter().filter(|h| h.starts_with("POST")).count(); r.ag.answer(id, "accept").await.unwrap(); tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.lock().unwrap().hits.iter().filter(|h| h.starts_with("POST")).count(), up, "a second press sends nothing more"); assert!(!kept.exists()); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn an_upload_without_a_clear_answer_is_not_called_unsent() {
    for (name, broken) in [("cut", false), ("504", true)] {
        let (r, f, d) = buy_rig(&format!("or-unclear-{name}"), 0).await; plain_order(&d, true); let (ask, _) = asked_for(&r).await; { let mut g = f.lock().unwrap(); g.mute = !broken; g.broken = broken; }
        let (told, lines) = send(&r, &ask).await; assert_eq!(lines, [UNKNOWN], "{name}"); assert!(told.contains("it is not known whether the order server took them") && told.contains("call order_quote again only when they ask"), "{name}: {told}");
        tokio::time::sleep(Duration::from_millis(400)).await; assert_eq!(f.lock().unwrap().hits.len(), 1, "{name}: it went out once and is not sent again"); waits_no_more(&r, name).await; no_note(&r, &ask).await;
        r.ag.shutdown();
    }
    // nobody there at all, and a plain no: these are known
    let (r, f, d) = buy_rig("or-unclear-none", 0).await; plain_order(&d, true); let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let none = format!("http://{}", l.local_addr().unwrap()); drop(l); let was = r.ag.hub.setting("order.server").await.unwrap();
    set(&r.hub, "order.server", &none).await; let (ask, _) = asked_for(&r).await; let (_, lines) = send(&r, &ask).await; assert_eq!(lines, ["Not sent: the order server could not be reached."]);
    set(&r.hub, "order.server", &was).await; f.lock().unwrap().refuse = true; let (ask, _) = asked_for(&r).await; let (told, lines) = send(&r, &ask).await; assert_eq!(lines, ["Not sent for a quote: the order server did not take the files: unknown file type."]); assert!(told.contains("The files were not taken: unknown file type"), "{told}"); no_note(&r, &ask).await;
    r.ag.shutdown();
}
fn note_of(r: &super::lost::Rig, ask: &Value) -> std::path::PathBuf { r.hub.cfg.home.join(format!("orders/send-{}.json", ask["id"].as_str().unwrap())) }
/// The person was told, so the note goes. It goes after the message (a hub stopped between the two says it twice, not never), so a test that saw the message looks again for a while.
async fn no_note(r: &super::lost::Rig, ask: &Value) {
    let end = Instant::now() + Duration::from_secs(10);
    while note_of(r, ask).exists() { assert!(Instant::now() < end, "the person was told: the note is gone"); tokio::time::sleep(Duration::from_millis(20)).await }
}
/// What a hub's start says, in a thread, of a Send that the last run left.
async fn started(r: &super::lost::Rig) -> (String, Vec<String>) {
    r.ag.order_asks.lock().unwrap().clear(); let from = len(&r.hub).await; crate::settings::order::resume(r.ag.clone());
    let ev = until(&r.hub, from, 30, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system")).await;
    (ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "system").unwrap()["text"].as_str().unwrap().into(), ev.iter().filter(|e| is_note(e)).map(|e| e["summary"].as_str().unwrap().into()).collect())
}
#[tokio::test(flavor = "multi_thread")] async fn a_hub_stopped_after_the_send_was_pressed_says_so_at_its_next_start() {
    let (r, f, d) = buy_rig("or-stopped", 0).await; plain_order(&d, true);
    // pressed, and stopped before the card closed: the card is still there, and its Send sends
    let (ask, kept) = asked_for(&r).await; let id = ask["id"].as_str().unwrap().to_string(); drop(crate::settings::order::claim(&r.ag, &id, "accept")); assert!(!kept.exists() && note_of(&r, &ask).is_file());
    r.ag.order_asks.lock().unwrap().clear(); let from = len(&r.hub).await; crate::settings::order::resume(r.ag.clone()); let end = Instant::now() + Duration::from_secs(20); while !kept.exists() { assert!(Instant::now() < end, "the question has its record again"); tokio::time::sleep(Duration::from_millis(20)).await }
    assert!(!log_from(&r.hub, from).await.iter().any(|e| is_note(e) || is(e, "MessagePosted")), "nothing to say: the card is open");
    // pressed, the card closed, and stopped before anything went out
    drop(crate::settings::order::claim(&r.ag, &id, "accept")); r.hub.commit(&json!({"$":"AskClosed","id":id,"answer":"accept","at":1700000090})).await.unwrap(); tokio::time::sleep(Duration::from_millis(200)).await;
    let (told, lines) = started(&r).await; assert_eq!(lines, ["Not sent: Backplane was stopped after you pressed Send and before the files went out."]); assert!(told.contains("so nothing was sent. Call order_quote again"), "{told}"); no_note(&r, &ask).await; assert!(f.lock().unwrap().hits.is_empty());
    // stopped while the files went: nobody knows
    std::fs::write(note_of(&r, &ask), json!({"thread":T1,"uploading":true}).to_string()).unwrap(); let (told, lines) = started(&r).await; assert_eq!(lines, [UNKNOWN]); assert!(told.contains("Backplane did not send them again"), "{told}"); no_note(&r, &ask).await;
    // and it is said once
    r.ag.order_asks.lock().unwrap().clear(); let from = len(&r.hub).await; crate::settings::order::resume(r.ag.clone()); tokio::time::sleep(Duration::from_millis(400)).await; assert!(!log_from(&r.hub, from).await.iter().any(|e| is_note(e))); assert!(f.lock().unwrap().hits.is_empty(), "a start sends nothing");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_cut_off_upload_is_said_beside_an_older_quote_of_the_thread() {
    let (r, _f, _d) = buy_rig("or-older", 0).await; let server = r.ag.hub.setting("order.server").await.unwrap(); let ask = json!({"id":"q1700000001-7"}); let orders = r.hub.cfg.home.join("orders"); std::fs::create_dir_all(&orders).unwrap();
    // (the older quote's record: as an earlier Backplane kept it, then with another question's id)
    for (i, (n, of, said)) in [("none", None, 1), ("another", Some("q1700000001-6"), 1), ("this very Send", Some("q1700000001-7"), 0)].into_iter().enumerate() {
        let mut rec = json!({"id":format!("q_old{i}"),"token":TOKEN,"thread":T1,"server":server,"status":"quoting","boards":true}); if let Some(a) = of { rec["ask"] = json!(a) } std::fs::write(orders.join(format!("q_old{i}.json")), rec.to_string()).unwrap();
        std::fs::write(note_of(&r, &ask), json!({"thread":T1,"uploading":true}).to_string()).unwrap(); r.ag.order_asks.lock().unwrap().clear(); let from = len(&r.hub).await; crate::settings::order::resume(r.ag.clone());
        let end = Instant::now() + Duration::from_secs(20); while note_of(&r, &ask).exists() { assert!(Instant::now() < end, "{n}"); tokio::time::sleep(Duration::from_millis(20)).await } tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(log_from(&r.hub, from).await.iter().filter(|e| is_note(e) && e["summary"] == UNKNOWN).count(), said, "{n}");
    }
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_question_that_was_taken_stays_taken_when_another_thread_asks() {
    const T2: &str = "t1700009999-9"; let (r, f, d) = buy_rig("or-taken", 0).await; plain_order(&d, true); let (ask, _) = asked_for(&r).await; let id = ask["id"].as_str().unwrap();
    assert!(matches!(crate::settings::order::claim(&r.ag, id, "accept"), Some(Some(_)))); r.hub.commit(&json!({"$":"AskClosed","id":id,"answer":"accept","at":1700000090})).await.unwrap();
    r.hub.commit(&json!({"$":"ThreadCreated","id":T2,"project":"p1","title":"Buy","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000091})).await.unwrap(); set(&r.hub, &format!("buy.{T2}"), "t0").await; tokio::time::sleep(Duration::from_millis(200)).await;
    let from = len(&r.hub).await; let (ok, t) = crate::settings::order::call(&r.ag, T2, "order_quote", &json!({"dir":"mfg/1"})).await; assert!(ok, "{t}"); let other = ask_of(&r, from).await; assert_eq!(other["thread"], T2);
    // an answer that read the first question before its card closed comes only now
    assert!(crate::settings::order::claim(&r.ag, id, "accept").is_none(), "it was taken: nothing to say and nothing to send");
    // and a start's look at what was cut off does not take a Send of this run for an old one
    let from = len(&r.hub).await; crate::settings::order::resume(r.ag.clone()); tokio::time::sleep(Duration::from_millis(400)).await; assert!(note_of(&r, &ask).is_file() && !log_from(&r.hub, from).await.iter().any(is_note)); assert!(f.lock().unwrap().hits.is_empty());
    assert!(matches!(crate::settings::order::claim(&r.ag, other["id"].as_str().unwrap(), "decline"), Some(Some(_))), "the other thread's own question is there"); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_note_that_the_files_are_going_is_there_while_they_go() {
    let (r, f, d) = buy_rig("or-going", 0).await; plain_order(&d, true); let (ask, _) = asked_for(&r).await; let at = note_of(&r, &ask); let seen = Arc::new(StdMutex::new(String::new())); let s2 = seen.clone();
    f.lock().unwrap().during = Some(Box::new(move || *s2.lock().unwrap() = std::fs::read_to_string(at).unwrap_or_default())); send(&r, &ask).await;
    assert_eq!(serde_json::from_str::<Value>(&seen.lock().unwrap()).unwrap()["uploading"], true); no_note(&r, &ask).await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_card_after_the_quote_shows_what_the_question_showed() {
    let (r, f, d) = buy_rig("or-specs", 0).await; plain_order(&d, true); let (ask, _) = asked_for(&r).await; assert!(ask["detail"].as_str().unwrap().contains("b ×5 (2 assembled)"), "{ask}");
    // the project's manifest says something else by the time the server has the files
    let m = d.join("mfg/1/manifest.json"); f.lock().unwrap().during = Some(Box::new(move || { let t = std::fs::read_to_string(&m).unwrap(); std::fs::write(&m, t.replace("\"qty\":5", "\"qty\":50").replace("\"assemble\":2", "\"assemble\":0")).unwrap() }));
    send(&r, &ask).await; let s: Value = serde_json::from_str(&r.ag.hub.setting(&format!("order.specs.{T1}")).await.unwrap()).unwrap(); let row = |l: &str| s[0]["rows"].as_array().unwrap().iter().find(|x| x["label"] == l).unwrap()["value"].clone();
    assert_eq!((s[0]["name"].clone(), row("Quantity"), row("Assembled"), row("Surface finish")), (json!("b"), json!("5"), json!("2"), json!("ENIG")), "{s}"); assert!(f.lock().unwrap().upload.contains("\"qty\":5,") || f.lock().unwrap().upload.contains("\"qty\":5}")); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_wrong_hash_in_the_manifest_asks_nobody() {
    let (r, f, d) = buy_rig("or-wrong", 0).await; plain_order(&d, true); let m = d.join("mfg/1/manifest.json"); let t = std::fs::read_to_string(&m).unwrap(); std::fs::write(&m, t.replace(&sha(DRILL), &sha("another drill file"))).unwrap();
    let from = len(&r.hub).await; let (ok, t) = call(&r.ag, "order_quote", json!({"dir":"mfg/1"})).await; assert!(!ok && t.contains("the sha256 in manifest.json is not that of the file for: b/a.drl"), "{t}");
    tokio::time::sleep(Duration::from_millis(150)).await; assert!(!log_from(&r.hub, from).await.iter().any(|e| is(e, "AskOpened"))); assert!(f.lock().unwrap().hits.is_empty()); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_start_clears_the_copies_of_a_send_that_was_cut_off() {
    let (r, _f, _d) = buy_rig("or-left", 0).await; let old = r.hub.cfg.home.join("cache/order-send/1a2b-3c-0"); std::fs::create_dir_all(old.join("b")).unwrap(); std::fs::write(old.join("b/bom.csv"), "x").unwrap();
    crate::settings::order::resume(r.ag.clone()); assert!(!old.exists()); r.ag.shutdown();
}
