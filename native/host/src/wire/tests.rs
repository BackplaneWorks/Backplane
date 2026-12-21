use super::*;
use crate::presenter;
use tokio::net::TcpListener;
use tokio_tungstenite::connect_async;

// ---- pure rules ------------------------------------------------------------------------------------------------
// law: the origin is the decimal `at` of the first change
#[test] fn origin_is_the_time_of_the_first_change() {
    assert_eq!(origin_of(Some(r#"{"$":"ProjectCreated","id":"p","at":1700000000}"#)), "1700000000");
    assert_eq!(origin_of(Some(r#"{"$":"SettingSet","key":"k","value":"v"}"#)), "0");
    assert_eq!(origin_of(Some("not json")), "0"); assert_eq!(origin_of(None), "0");
}
// law (Hub.request_text.k): a frame that does not parse is "malformed request" to id 0; a value without id answers to 0
#[test] fn a_frame_that_does_not_parse_is_malformed_request() {
    let bad = decode(&Message::Binary(vec![0xff, 0xfe, 0x00].into())).unwrap().unwrap_err();
    assert_eq!(bad, json!({"t":"reply","id":0,"ok":false,"error":"malformed request"}));
    let bad_text = decode(&Message::Text("{".into())).unwrap().unwrap_err(); assert_eq!(bad_text["error"], "malformed request");
    assert_eq!(decode(&Message::Text(r#"{"m":"x.y"}"#.into())).unwrap().unwrap()["id"], 0);
    assert_eq!(decode(&Message::Text(r#"{"id":"s7","m":"x.y"}"#.into())).unwrap().unwrap()["id"], "s7");
    assert_eq!(decode(&Message::Text("[1,2]".into())).unwrap().unwrap(), json!({"id":0}));   // valid JSON, not an object: unknown method, id 0
    assert!(decode(&Message::Ping(vec![].into())).is_none());
}

// ---- over a socket -----------------------------------------------------------------------------------------------
type Items = Arc<std::sync::Mutex<Vec<Value>>>;
struct Probe { items: Items, frames: Arc<std::sync::Mutex<Vec<Value>>>, log_since: Arc<std::sync::Mutex<Option<u64>>>, origin: Arc<std::sync::Mutex<String>>, lives: Arc<std::sync::Mutex<usize>>, task: tokio::task::JoinHandle<()>,
    tx: futures_util::stream::SplitSink<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>, Message> }
impl Probe {
    async fn send(&mut self, v: Value) { self.tx.send(Message::Binary(cbor::encode(&v).into())).await.unwrap() }
    async fn send_raw(&mut self, b: Vec<u8>) { self.tx.send(Message::Binary(b.into())).await.unwrap() }
}
async fn join(port: u16, since: Option<(usize, String)>) -> Probe {
    let q = since.map(|(s, o)| format!("&since={s}&origin={o}")).unwrap_or_default();
    let (ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?token=tok{q}")).await.unwrap();
    let items: Items = Default::default(); let frames: Items = Default::default(); let log_since: Arc<std::sync::Mutex<Option<u64>>> = Default::default(); let origin: Arc<std::sync::Mutex<String>> = Default::default(); let lives: Arc<std::sync::Mutex<usize>> = Default::default();
    let (i2, f2, l2, o2, v2) = (items.clone(), frames.clone(), Arc::clone(&log_since), origin.clone(), lives.clone());
    let (tx, mut rx) = ws.split();
    let task = tokio::spawn(async move {
        while let Some(Ok(m)) = rx.next().await {
            let Message::Binary(b) = m else { continue };
            let v = cbor::decode(&b).unwrap();
            match v["t"].as_str().unwrap_or("") {
                // only log lines count towards `since`; a `live` frame is a snapshot of streaming text, one item per running thread
                "log" => { *l2.lock().unwrap() = v["since"].as_u64(); *o2.lock().unwrap() = v["origin"].as_str().unwrap_or("").into(); i2.lock().unwrap().extend(v["items"].as_array().unwrap().iter().cloned()) }
                "changes" => i2.lock().unwrap().extend(v["items"].as_array().unwrap().iter().cloned()),
                "live" => *v2.lock().unwrap() += v["items"].as_array().map_or(0, Vec::len),
                _ => {}
            }
            f2.lock().unwrap().push(v);
        }
    });
    Probe { items, frames, log_since, origin, lives, task, tx }
}
fn norm(v: &Value) -> String { let mut v = v.clone(); if let Some(k) = v["key"].as_str() { if k.starts_with("fallback.input.") || k.starts_with("launch.input.") { v["value"] = json!(""); } } v.to_string() }

async fn test_hub(name: &str, log: &str) -> (hub::TestHub, u16) {
    let dir = crate::plat::tmp::dir(name);
    std::fs::write(dir.join("token"), "tok").unwrap(); std::fs::write(dir.join("events.jsonl"), log).unwrap();
    let cfg = hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(presenter::Canned { reply: json!({}) })).await.unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    { let hub = hub.clone(); tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); let h = hub.clone(); tokio::spawn(async move { let _ = serve(h, s).await; }); } }); }
    (hub::TestHub { hub, _tmp: dir }, port)
}
const FIXTURE: &str = "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":\"/x\",\"at\":1700000000}\n";

#[tokio::test]
async fn hello_busy_tracks_concurrent_turns_for_the_idle_reaper() {
    async fn check(port: u16, expected: u8) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(b"GET /hello HTTP/1.1\r\nHost: localhost\r\n\r\n").await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        assert!(response.starts_with(b"HTTP/1.1 200 OK\r\nContent-Type: application/cbor\r\n"));
        let start = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let body = &response[start..];
        assert_eq!(cbor::decode(body).unwrap()["busy"].as_u64(), Some(expected.into()));
        // bp-ent-relay's busy_of looks for a literal key, even if our own decoder
        // could also read a dictionary index. Keep the wire contract under test.
        assert!(body.windows(6).any(|w| &w[..5] == b"\x64busy" && w[5] == expected));
    }
    let (hub, port) = test_hub("wire-hello-busy", FIXTURE).await;
    check(port, 0).await;
    for id in ["t1", "t2"] {
        hub.commit(&json!({"$":"ThreadCreated","id":id,"project":"p1","title":"Test","env":"local",
            "branch":"","worktree":"","provider":"claude","model":"","at":1700000001})).await.unwrap();
    }
    for (i, (thread, state, expected)) in [
        ("t1", "running", 1), ("t1", "running", 1), ("t2", "running", 2),
        ("t1", "completed", 1), ("t2", "interrupted", 0), ("t1", "running", 1), ("t1", "failed", 0),
    ].into_iter().enumerate() {
        hub.commit(&json!({"$":"TurnChanged","thread":thread,"state":state,"at":1700000002+i})).await.unwrap();
        check(port, expected).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn junk_and_unknown_requests_get_the_replies_gives() {
    let (_hub, port) = test_hub("wire-junk", FIXTURE).await;
    let mut c = join(port, None).await; tokio::time::sleep(Duration::from_millis(300)).await;
    c.send_raw(vec![0xff, 0xfe, 0x00]).await; tokio::time::sleep(Duration::from_millis(150)).await;
    c.send(json!({"id":2,"m":"no.such.method","p":{}})).await; tokio::time::sleep(Duration::from_millis(150)).await;
    c.send(json!({"id":3,"m":"view.open","p":{"version":1}})).await; tokio::time::sleep(Duration::from_millis(150)).await;
    c.send(json!({"m":"no.such.method"})).await; tokio::time::sleep(Duration::from_millis(150)).await;
    let replies: Vec<Value> = c.frames.lock().unwrap().iter().filter(|f| f["t"] == "reply").cloned().collect();
    assert_eq!(replies[0], json!({"t":"reply","id":0,"ok":false,"error":"malformed request"}));
    assert_eq!(replies[1], json!({"t":"reply","id":2,"ok":false,"error":"unknown method"}));
    assert_eq!(replies[2]["id"], 3); assert_eq!(replies[2]["error"]["code"], "STALE_CONNECTION");
    assert_eq!(replies[3], json!({"t":"reply","id":0,"ok":false,"error":"unknown method"}));
    assert_eq!(replies.len(), 4); c.task.abort();
}

// law (Hub.join): a request's committed changes reach the client before its reply
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_requests_changes_come_before_its_reply() {
    let (hub, port) = test_hub("wire-order", FIXTURE).await;
    crate::commands::start(hub.clone()); // project.add is the commands lane's handler
    let proj = crate::plat::tmp::dir("wire-order-proj"); // the handler refuses a folder that does not exist
    let mut c = join(port, None).await;
    // a request of no kind is answered after the join's whole backlog, so once its reply is in, the next request starts from a caught-up client (a loaded runner joins slowly)
    c.send(json!({"id":0,"m":"no.such.request"})).await; for _ in 0..3000 { if c.frames.lock().unwrap().iter().any(|f| f["t"] == "reply") { break } tokio::time::sleep(Duration::from_millis(10)).await }
    let before = c.frames.lock().unwrap().len();
    c.send(json!({"id":1,"m":"project.add","p":{"path":proj.to_string_lossy()}})).await; for _ in 0..2000 { if c.frames.lock().unwrap()[before..].iter().any(|f| f["t"] == "reply") { break } tokio::time::sleep(Duration::from_millis(10)).await } // until the reply is in, not for a clock
    let frames: Vec<Value> = c.frames.lock().unwrap()[before..].to_vec();
    let at = |t: &str| frames.iter().position(|f| f["t"] == t).unwrap_or(usize::MAX);
    // a refused request commits nothing, so there is no `changes` to come first: say the refusal, not a position of usize::MAX
    let reply = frames.iter().find(|f| f["t"] == "reply").unwrap_or_else(|| panic!("no reply to project.add: {frames:?}"));
    assert_eq!(reply["ok"], true, "project.add was refused: {reply}");
    assert!(at("changes") < at("reply"), "changes {} reply {}: {frames:?}", at("changes"), at("reply"));
    let first = frames[at("changes")]["items"].as_array().unwrap();
    assert_eq!(first[0]["$"], "ProjectCreated"); assert_eq!(first[1]["$"], "ThreadCreated");
    assert_eq!(frames[at("reply")]["ok"], true);
    // exactly once: no commit is sent twice (the request's flush and the broadcast share one cursor)
    let all: Vec<String> = c.items.lock().unwrap().iter().map(|v| v.to_string()).collect();
    assert_eq!(all.len(), all.iter().collect::<std::collections::HashSet<_>>().len()); c.task.abort();
}


#[test] fn change_gap_scales_with_picture_cost() {
    let ms = Duration::from_millis;
    assert_eq!(change_gap(Duration::ZERO), ms(50));
    assert_eq!(change_gap(ms(20)), ms(50));
    assert_eq!(change_gap(ms(180)), ms(180));
    assert_eq!(change_gap(ms(900)), ms(500));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_view_is_not_spammed_with_duplicate_view_changed_before_updating() {
    let (hub, port) = test_hub("wire-dedup", FIXTURE).await;
    let (frames, task) = view_on(port, "t1").await;
    let told = |f: &Items| f.lock().unwrap().iter().filter(|f| f["t"] == "view.changed").count();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let base = told(&frames);
    // Burst of commits without the client sending view.update yet: at most one view.changed notice is sent.
    for i in 0..8 {
        hub.commit(&json!({"$":"SettingSet","key":format!("k.{i}"),"value":"v","at":100 + i})).await.unwrap();
        tokio::time::sleep(Duration::from_millis(70)).await;
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    let got = told(&frames) - base;
    assert_eq!(got, 1, "expected 1 coalesced view.changed before client updates, got {got}");
    task.abort();
}

/// A view stream on `thread`: opened, its frames collected.
async fn view_on(port: u16, thread: &str) -> (Items, tokio::task::JoinHandle<()>) {
    let (ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor&token=tok")).await.unwrap();
    let (mut tx, mut rx) = ws.split();
    let g = loop { if let Some(Ok(Message::Binary(b))) = rx.next().await { break cbor::decode(&b).unwrap() } };
    assert_eq!(g["t"], "view", "the greeting: {g}");
    let open = json!({"id":(1u64 << 47) + 1,"m":"view.open","p":{"version":1,"generation":g["generation"],"epoch":g["epoch"],"hub":"h","requestRevision":1,"target":{"kind":"thread","id":thread}}});
    tx.send(Message::Binary(cbor::encode(&open).into())).await.unwrap();
    let frames: Items = Default::default(); let f2 = frames.clone();
    let task = tokio::spawn(async move { let _tx = tx; while let Some(Ok(m)) = rx.next().await { if let Message::Binary(b) = m { f2.lock().unwrap().push(cbor::decode(&b).unwrap()); } } });
    for _ in 0..3000 { if frames.lock().unwrap().iter().any(|f| f["t"] == "reply") { break } tokio::time::sleep(Duration::from_millis(10)).await }
    (frames, task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_view_is_notified_of_posted_messages_only_at_commit() {
    let thread = json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Test","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000001});
    let (hub, port) = test_hub("wire-live", &format!("{FIXTURE}{thread}\n")).await;
    let (frames, task) = view_on(port, "t1").await;
    let told = || frames.lock().unwrap().iter().filter(|f| f["t"] == "view.changed").count();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let base = told();
    hub.live_delta("t1", "The pour").await.unwrap();
    tokio::time::sleep(Duration::from_millis(550)).await;
    assert_eq!(told(), base);
    hub.live_end("t1").await.unwrap();
    hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m9","role":"assistant","text":"The pour is done.","at":1700000101})).await.unwrap();
    for _ in 0..500 { if told() > base { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert_eq!(told(), base + 1);
    task.abort();
}

// origin follows the log (read at each join), and a client holding another origin, "0" included, is sent the whole log.
// (Hub::start's bootstrap writes housekeeping events, so a started hub's log is never empty; the origin is still read per join.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn origin_is_read_at_each_join_and_a_zero_resumes_from_nothing() {
    let (hub, port) = test_hub("wire-origin", "").await;
    let first_at = |h: &Hub| h.store.get(0).ok().and_then(|l| serde_json::from_str::<Value>(&l).ok()).and_then(|v| v["at"].as_u64()).unwrap();
    let a = join(port, None).await; tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*a.origin.lock().unwrap(), first_at(&hub).to_string());
    hub.commit(&json!({"$":"ProjectCreated","id":"p9","title":"p","root":"/x","at":1700000042})).await.unwrap();
    let b = join(port, None).await; tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*b.origin.lock().unwrap(), first_at(&hub).to_string(), "a join reports the log's first change's at");
    assert_eq!(origin(&hub), first_at(&hub).to_string());
    let n = hub.store.len();
    let r = join(port, Some((n, "0".into()))).await; tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*r.log_since.lock().unwrap(), Some(0), "origin 0 is not this log's origin");
    assert_eq!(r.items.lock().unwrap().len(), n);
    let ok = join(port, Some((n, origin(&hub)))).await; tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*ok.log_since.lock().unwrap(), Some(n as u64)); assert_eq!(ok.items.lock().unwrap().len(), 0);
    a.task.abort(); b.task.abort(); r.task.abort(); ok.task.abort();
}

// side-by-side (docs/SIDE-BY-SIDE.md): /hello and the info carry `sideBySide` only on a copy with the flag. The switch is read once per process,
// so each case is a child process of this test binary with the environment as given.
#[test] fn side_by_side_probe_child() {
    let Ok(mode) = std::env::var("BP_SBS_WIRE_PROBE") else { return };
    let on = crate::copy::person_turn_allowed();
    assert_eq!(on, mode == "on");
    let (yes, one) = (json!(true), json!("1"));
    let want_bool = if mode == "on" { Some(&yes) } else { None };
    let want_text = if mode == "on" { Some(&one) } else { None };
    let h = hello_body("0.14.0", "c", on, 0);
    assert_eq!(h.get("sideBySide"), want_bool, "{h}");
    assert_eq!(h["backplane"], "0.14.0"); assert_eq!(h["busy"], 0);
    let mut info = serde_json::Map::new(); side_by_side_info(&mut info);
    assert_eq!(info.get("sideBySide"), want_text);
    let shown = shown_with_side_by_side(json!({"projects":[]}));
    assert_eq!(shown.get("sideBySide"), want_bool, "{shown}");
    println!("wire_sbs_ok {mode}");
}
fn sbs_wire_child(mode: &str, copy: Option<&str>, flag: Option<&str>) -> String {
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(["wire::tests::side_by_side_probe_child", "--exact", "--nocapture", "--test-threads=1"]).env("BP_SBS_WIRE_PROBE", mode);
    match copy { Some(v) => { c.env("BACKPLANE_COPY", v); } None => { c.env_remove("BACKPLANE_COPY"); } }
    match flag { Some(v) => { c.env("BACKPLANE_SIDE_BY_SIDE", v); } None => { c.env_remove("BACKPLANE_SIDE_BY_SIDE"); } }
    let o = c.output().unwrap(); assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).into_owned()
}
#[test] fn hello_and_info_say_side_by_side_only_on_a_copy_with_the_flag() {
    assert!(sbs_wire_child("on", Some("1"), Some("1")).contains("wire_sbs_ok on"));
    assert!(sbs_wire_child("off", Some("1"), None).contains("wire_sbs_ok off"), "a copy without the flag");
    assert!(sbs_wire_child("off", None, None).contains("wire_sbs_ok off"), "no flags");
    assert!(sbs_wire_child("off", None, Some("1")).contains("wire_sbs_ok off"), "the flag without the copy switch");
    assert!(sbs_wire_child("off", Some("1"), Some("0")).contains("wire_sbs_ok off"), "a wrong flag value");
}

#[test] fn shown_is_marked_only_when_on_and_only_an_object() {
    assert_eq!(shown_marked(json!({"a":1}), true), json!({"a":1,"sideBySide":true}));
    assert_eq!(shown_marked(json!({"a":1}), false), json!({"a":1}));
    assert_eq!(shown_marked(Value::Null, true), Value::Null);
}
#[test] fn the_landing_page_names_the_machine_and_the_ways_in_and_escapes() {
    let p = landing_page("desk<b>", "1.2.3");
    assert!(p.contains("This is Backplane on desk&lt;b&gt;") && p.contains("1.2.3"), "{p}");
    for w in ["Settings &rarr; Machines", "Settings &rarr; Hubs &rarr; Add a hub", "Settings &rarr; Devices"] { assert!(p.contains(w), "{w}") }
    assert!(!p.contains("token"), "no secret words on the page");
    assert!(landing_page("", "1").contains("this machine"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn landing_page_answers_burst_of_get_root_probes_fast() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (_hub, port) = test_hub("wire-landing", FIXTURE).await;
    let probes = futures_util::future::join_all((0..20).map(|i| async move {
        let path = if i % 2 == 0 { "/" } else { "/pair" };
        let resp = tokio::time::timeout(Duration::from_secs(2), async {
            let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
            let mut buf = Vec::new();
            s.read_to_end(&mut buf).await.unwrap();
            String::from_utf8_lossy(&buf).into_owned()
        }).await.expect("landing page answered within 2 s");
        (i, path, resp)
    })).await;
    for (i, path, resp) in probes {
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n") && resp.contains("This is Backplane on"), "probe {i} ({path}): {resp}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn solidcraft_web_bearer_bootstrap_cookie_works_through_tailscale_serve_proxy() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = crate::plat::tmp::dir("wire-sc-web");
    std::fs::write(dir.join("token"), "tok").unwrap();
    std::fs::write(dir.join("events.jsonl"), FIXTURE).unwrap();
    let cfg = hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(presenter::Canned { reply: json!({}) })).await.unwrap();
    let _tmp = hub::TestHub { hub: hub.clone(), _tmp: dir };
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    {
        let hub = hub.clone();
        tokio::spawn(async move {
            loop {
                let (s, _) = l.accept().await.unwrap();
                let h = hub.clone();
                let trusted = s.peer_addr().map_or(false, |p| p.ip().is_loopback());
                tokio::spawn(async move { let _ = serve_with(h, s, trusted).await; });
            }
        });
    }
    let sc_dir = crate::solidcraft::web::web_parent(&hub.cfg.home).join(crate::solidcraft::web::WEB_PIN.version);
    std::fs::create_dir_all(&sc_dir).unwrap();
    std::fs::write(sc_dir.join("index.html"), "<html></html>").unwrap();
    std::fs::write(sc_dir.join("solidcraft-web-abc123.js"), "export default async function(){}").unwrap();
    std::fs::write(sc_dir.join("solidcraft-web-abc123_bg.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();

    let send = |raw_req: String| async move {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(raw_req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        String::from_utf8_lossy(&buf).into_owned()
    };

    // Initial WebView load carries Authorization: Bearer tok (no Origin) and gets Set-Cookie: bp_token=tok
    let initial = send(format!(
        "GET /solidcraft-web/?thread=t1 HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer tok\r\n\
         X-Forwarded-Host: desk.tail.ts.net:8451\r\n\
         X-Forwarded-Proto: https\r\n\
         Tailscale-User-Login: person@example.com\r\n\
         Connection: close\r\n\r\n"
    ))
    .await;
    assert!(initial.starts_with("HTTP/1.1 200 OK\r\n"), "{initial}");
    assert!(
        initial.contains("Set-Cookie: bp_token=tok; Path=/; HttpOnly; SameSite=Strict; Secure\r\n"),
        "expected Set-Cookie bootstrap: {initial}"
    );

    // Module script subresource sends Cookie + Origin: https://desk.tail.ts.net:8451 (no Authorization header)
    let subresource = send(format!(
        "GET /solidcraft-web/bp-boot.js HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Cookie: bp_token=tok\r\n\
         Origin: https://desk.tail.ts.net:8451\r\n\
         Sec-Fetch-Site: same-origin\r\n\
         X-Forwarded-Host: desk.tail.ts.net:8451\r\n\
         X-Forwarded-Proto: https\r\n\
         Tailscale-User-Login: person@example.com\r\n\
         Connection: close\r\n\r\n"
    ))
    .await;
    assert!(subresource.starts_with("HTTP/1.1 200 OK\r\n"), "subresource failed: {subresource}");
    assert!(subresource.contains("solidcraft-web-abc123_bg.wasm"), "{subresource}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clients_own_turn_start_notifies_view_immediately_without_change_gap() {
    let fixture = concat!(
        r#"{"$":"ProjectCreated","id":"p1","title":"p","root":"/x","at":1700000000}"#, "\n",
        r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"t","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000001}"#, "\n",
    );
    let (_hub, port) = test_hub("wire-fast-send", fixture).await;
    let (ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor&token=tok")).await.unwrap();
    let (mut tx, mut rx) = ws.split();
    let g = loop { if let Some(Ok(Message::Binary(b))) = rx.next().await { break cbor::decode(&b).unwrap() } };
    let open = json!({"id":(1u64 << 47) + 1,"m":"view.open","p":{"version":1,"generation":g["generation"],"epoch":g["epoch"],"hub":"h","requestRevision":1,"target":{"kind":"thread","id":"t1"}}});
    tx.send(Message::Binary(cbor::encode(&open).into())).await.unwrap();
    // Wait for view.open reply
    loop {
        if let Some(Ok(Message::Binary(b))) = rx.next().await {
            let f = cbor::decode(&b).unwrap();
            if f["t"] == "reply" { break }
        }
    }
    // Send turn.start and measure gap between its reply and view.changed (must skip the 50-500ms change_gap)
    let send = json!({"id": 7, "m": "turn.start", "p": {"thread": "t1", "text": "hello fast", "msg": "m-wire-1"}});
    tx.send(Message::Binary(cbor::encode(&send).into())).await.unwrap();
    let (mut reply_at, mut changed_at) = (None, None);
    while reply_at.is_none() || changed_at.is_none() {
        let msg = tokio::time::timeout(Duration::from_millis(500), rx.next()).await.expect("timely reply and view.changed").unwrap().unwrap();
        if let Message::Binary(b) = msg {
            let f = cbor::decode(&b).unwrap();
            if f["t"] == "reply" && f["id"] == 7 { assert_eq!(f["ok"], true); reply_at = Some(std::time::Instant::now()); }
            if f["t"] == "view.changed" { changed_at = Some(std::time::Instant::now()); }
        }
    }
    let gap = changed_at.unwrap().saturating_duration_since(reply_at.unwrap());
    assert!(gap < Duration::from_millis(25), "expected immediate view.changed after client turn.start reply without 50ms change_gap, got {gap:?}");
}

#[tokio::test]
async fn view_uplink_is_opt_in_and_restarts_on_each_connection() {
    let (hub,port) = test_hub("view-uplink", FIXTURE).await;
    for want in [true, false, true] {
        let param = if want { format!("&up=1&upv=2&dict={}",cbor::view_keys::version()) } else { "&up=1&upv=2&dict=old".to_owned() };
        let (mut ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&token=tok{param}")).await.unwrap();
        let greeting = ws.next().await.unwrap().unwrap().into_data();
        assert_eq!(cbor::decode(&greeting).unwrap()["up"] == 1, want);
        let read = if want { cbor::decode_view } else { cbor::decode };
        let expected = json!({"t":"view.changed","viewRevision":7,"value":"viewRevision"});
        hub.push_all(&expected);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let bytes = ws.next().await.unwrap().unwrap().into_data();
                let value = read(&bytes).unwrap();
                if value["t"] == "view.changed" {
                    assert_eq!(value, expected);
                    let encoded = if want { cbor::encode_view(&expected) } else { cbor::encode(&expected) };
                    assert_eq!(bytes, encoded);
                    break;
                }
            }
        }).await.unwrap();
        let mut tx = uplink::Encoder::default();
        for id in 1..=3 {
            let raw = cbor::encode(&json!({"id":id,"m":"test.invalid","p":{"pad":"test".repeat(100)}}));
            let data = if want { tx.frame(&raw).unwrap() } else { raw };
            ws.send(Message::Binary(data)).await.unwrap();
            tokio::time::timeout(Duration::from_secs(5),async {
                loop {
                    let b = ws.next().await.unwrap().unwrap().into_data();
                    let v = read(&b).unwrap();
                    if v["t"] == "reply" { assert_eq!(v["id"],id); break }
                }
            }).await.unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_curl_negotiates_both_http_encodings_and_legacy_is_plain() {
    use crate::{
        api::{Fut, HttpHandler, HttpReply},
        auth::Req,
        net::{botnet, sign},
    };
    struct Reply;
    fn data(rows: bool) -> String {
        if rows {
            Value::Array((0..256).map(|i|json!({"id":format!("t{i:04}"),"root":format!("/work/p{i:04}"),"at":100000+i,"status":"settled"})).collect()).to_string()
        } else {
            json!({"text":"large response ".repeat(100)}).to_string()
        }
    }
    impl HttpHandler for Reply {
        fn routes(&self) -> &'static [&'static str] {
            &["/far/log"]
        }
        fn own_auth(&self) -> bool {
            true
        }
        fn call<'a>(&'a self, _: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> {
            Box::pin(async move {
                let body = std::str::from_utf8(&req.body).unwrap();
                let key = botnet::check_peer(
                    &"ab".repeat(32),
                    123456,
                    "p1",
                    req.header("x-backplane-timestamp"),
                    req.header("x-backplane-signature"),
                    body,
                );
                if key.is_empty() {
                    return HttpReply::text("403 Forbidden", "signature");
                }
                HttpReply::ok("application/json", data(body.contains("rows")).into_bytes())
            })
        }
    }
    let (hub, port) = test_hub("signed-http", "").await;
    hub.register_http(Arc::new(Reply));
    let url = format!("http://127.0.0.1:{port}");
    let secret = "ab".repeat(32);
    for (rows, codec) in [(true, "bp-rows1"), (false, "gzip")] {
        let body = if rows { "\"rows\"" } else { "\"plain\"" };
        let reply = botnet::signed(
            &hub.cfg.home,
            &url,
            "p1",
            &secret,
            123456,
            "/far/log",
            true,
            body,
        )
        .await;
        assert_eq!(reply.code, 200, "{}", reply.body);
        assert_eq!(reply.body, data(rows));
        for offered in [false, true] {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let sig = sign::header(&secret, 123456, body);
            let offer = if offered {
                "Accept-Encoding: bp-rows1, gzip\r\n"
            } else {
                ""
            };
            let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            socket.write_all(format!("POST /far/log HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Backplane-Peer: p1\r\nX-Backplane-Timestamp: 123456\r\nX-Backplane-Signature: {sig}\r\n{offer}Content-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            let mut bytes = Vec::new();
            socket.read_to_end(&mut bytes).await.unwrap();
            let split = bytes.windows(4).position(|x| x == b"\r\n\r\n").unwrap() + 4;
            let head = std::str::from_utf8(&bytes[..split]).unwrap();
            if offered {
                assert!(
                    head.contains(&format!("Content-Encoding: {codec}")),
                    "{head}"
                )
            } else {
                assert!(!head.contains("Content-Encoding:"));
                assert_eq!(&bytes[split..], data(rows).as_bytes())
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_patch_needs_a_client_offer_and_restarts_empty() {
    let (_hub, port) = test_hub("json-patch", FIXTURE).await;
    for opt in [false, true, false] {
        let (mut ws, _) = connect_async(format!(
            "ws://127.0.0.1:{port}/ws?data=1&enc=json&z=deflate&token=tok"
        ))
        .await
        .unwrap();
        let hello: Value =
            serde_json::from_slice(&ws.next().await.unwrap().unwrap().into_data()).unwrap();
        assert_eq!(hello["jsonPatch"], 1);
        let mut tx = json_patch::History::default();
        let mut rx = json_patch::History::default();
        let mut stream = flate2::Decompress::new(false);
        for id in 1..=5 {
            // The browser leaves oversized requests as text. Its next
            // compact request must still refer to the pre-bypass history.
            let p = if opt && id == 3 { json!({"pad":"x".repeat(256 << 10)}) } else { json!({}) };
            let req = json!({"id":id,"m":"projects.list","p":p}).to_string();
            let m = if opt && req.len() <= 256 << 10 {
                Message::Binary(tx.request(req.as_bytes()))
            } else {
                Message::Text(req)
            };
            ws.send(m).await.unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let Message::Binary(bytes) = ws.next().await.unwrap().unwrap() else {
                        continue;
                    };
                    let patched = bytes.first() == Some(&7);
                    assert!(opt || !patched);
                    let raw = if patched && matches!(bytes[1],1|2) {
                        rx.restore(&bytes[1..]).unwrap()
                    } else {
                        let b = if patched { &bytes[2..] } else { &bytes[..] };
                        let mut raw = Vec::with_capacity(1 << 20);
                        let begin = stream.total_in();
                        stream
                            .decompress_vec(b, &mut raw, flate2::FlushDecompress::Sync)
                            .unwrap();
                        assert_eq!(stream.total_in() - begin, b.len() as u64);
                        if patched && bytes[1]==3 {raw=rx.delta(&raw).unwrap()}
                        else if patched {
                            rx.remember(&raw)
                        }
                        raw
                    };
                    let v: Value = serde_json::from_slice(&raw).unwrap();
                    if v["t"] == "reply" {
                        assert_eq!(patched, opt);
                        assert_eq!(v["id"], id);
                        break;
                    }
                }
            })
            .await
            .unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_auth_consistency_across_hub_endpoints_for_root_and_paired_devices() {
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let top = crate::plat::tmp::canonical("wire-http-auth-audit");
    let (home, proj) = (top.join("home"), top.join("proj"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&proj).unwrap();

    let mut png = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a,
        0, 0, 0, 13, b'I', b'H', b'D', b'R',
        0, 0, 0, 4, 0, 0, 0, 4, 8, 6, 0, 0, 0,
    ];
    png.extend([0u8; 16]);
    let img_path = proj.join("render.png");
    std::fs::write(&img_path, &png).unwrap();
    let img_s = img_path.to_string_lossy().into_owned();
    let img_enc = img_s.replace('/', "%2F");

    let root_tok = "0123456789abcdef-root-audit";
    let dev_live = "0123456789abcdef0123456789abcdef";
    let dev_revoked = "fedcba9876543210fedcba9876543210";
    let hash = |s: &str| hex::encode(Sha256::digest(s.as_bytes()));
    std::fs::write(home.join("token"), format!("{root_tok}\n")).unwrap();
    std::fs::write(
        home.join("devices-v1.json"),
        json!({
            "version": 1,
            "owner": hash(root_tok),
            "devices": [
                {"id": "11111111111111111111111111111111", "name": "Desktop", "hash": hash(dev_live), "revoked": false, "lastSeen": 1},
                {"id": "22222222222222222222222222222222", "name": "Revoked", "hash": hash(dev_revoked), "revoked": true, "lastSeen": 1}
            ],
            "invitations": []
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        home.join("events.jsonl"),
        [
            json!({"$":"ProjectCreated","id":"p1","title":"p","root":proj.to_string_lossy(),"at":1}).to_string(),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}).to_string(),
            json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"assistant","text":format!("see {img_s}"),"at":3}).to_string(),
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();

    let cfg = hub::Cfg {
        home: home.to_path_buf(),
        version: "0.17.3".into(),
        commit: "c".into(),
        listen: "127.0.0.1:0".into(),
        os: "linux".into(),
        arch: "x64".into(),
    };
    let hub = Hub::start(cfg, Arc::new(presenter::Canned { reply: json!({}) })).await.unwrap();
    crate::files::start(hub.clone());
    hub.register_http(Arc::new(crate::settings::diagnostics_http::DiagnosticsJson));
    let (blob_sha, _) = crate::files::blob::register_file(&hub.cfg.home, img_path.clone(), "image/png").unwrap();
    let blob_url = format!("/blob/{blob_sha}");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    {
        let hub = hub.clone();
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = listener.accept().await else { break };
                let h = hub.clone();
                tokio::spawn(async move { let _ = serve(h, s).await; });
            }
        });
    }

    async fn send(port: u16, method: &str, path: &str, auth_hdr: Option<&str>, body: &[u8]) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let auth = auth_hdr.map(|h| format!("Authorization: {h}\r\n")).unwrap_or_default();
        let cl = if method == "POST" { format!("Content-Length: {}\r\n", body.len()) } else { String::new() };
        s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}{cl}Connection: close\r\n\r\n").as_bytes())
            .await
            .unwrap();
        if !body.is_empty() {
            s.write_all(body).await.unwrap();
        }
        let mut raw = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut raw)).await;
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(raw.len());
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let code = head.lines().next().unwrap_or("").split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok()).unwrap_or(0);
        (code, head)
    }

    // Every hub-authenticated HTTP route must accept both root and active paired device tokens via Authorization: Bearer,
    // and reject revoked, invalid, or missing tokens with 401 + WWW-Authenticate: Bearer.
    let routes: Vec<(&str, String, &[u8], u16)> = vec![
        ("GET", format!("/message-image?entry=m1&path={img_enc}"), &[], 200),
        ("GET", format!("/img?path={img_enc}"), &[], 200),
        ("GET", blob_url, &[], 200),
        ("GET", "/webimg?url=http%3A%2F%2F127.0.0.1%2Fa.png".to_string(), &[], 400),
        ("GET", format!("/file?path={img_enc}"), &[], 200),
        ("GET", "/files/get?thread=t1&path=render.png".to_string(), &[], 200),
        ("POST", "/attach?thread=t1&key=k1&name=pic.png".to_string(), &png, 200),
        ("GET", "/client/capabilities".to_string(), &[], 200),
        ("GET", "/debug/diagnostics.json".to_string(), &[], 200),
    ];

    for (method, path, body, ok_status) in &routes {
        let root_hdr = format!("Bearer {root_tok}");
        let dev_hdr = format!("Bearer {dev_live}");
        let dev_lower_hdr = format!("bearer {dev_live}");
        let rev_hdr = format!("Bearer {dev_revoked}");

        let (code, head) = send(port, method, path, Some(&root_hdr), body).await;
        assert_eq!(code, *ok_status, "{method} {path} with root token: {head}");

        let (code, head) = send(port, method, path, Some(&dev_hdr), body).await;
        assert_eq!(code, *ok_status, "{method} {path} with paired device token: {head}");

        let (code, head) = send(port, method, path, Some(&dev_lower_hdr), body).await;
        assert_eq!(code, *ok_status, "{method} {path} with lowercase bearer scheme: {head}");

        for (label, hdr) in [("revoked", Some(rev_hdr.as_str())), ("invalid", Some("Bearer nope")), ("missing", None)] {
            let (code, head) = send(port, method, path, hdr, body).await;
            assert_eq!(code, 401, "{method} {path} ({label}): {head}");
            assert!(head.contains("WWW-Authenticate: Bearer"), "{method} {path} ({label}) missing WWW-Authenticate: {head}");
        }
    }

    // /client/capabilities strictly refuses ?token= even for a valid paired device token.
    let (code, _) = send(port, "GET", &format!("/client/capabilities?token={dev_live}"), None, &[]).await;
    assert_eq!(code, 401);

    // WebSocket upgrade with paired device token in Authorization: Bearer (no ?token= in URL) succeeds,
    // while revoked or missing credentials are rejected with 401.
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::header::{AUTHORIZATION, HeaderValue}};
    let ws_url = format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor");
    let mut ws_req = ws_url.as_str().into_client_request().unwrap();
    ws_req.headers_mut().insert(AUTHORIZATION, HeaderValue::from_str(&format!("Bearer {dev_live}")).unwrap());
    let (mut ws, _) = connect_async(ws_req).await.expect("paired device WS upgrade via Authorization: Bearer");
    let first = tokio::time::timeout(Duration::from_secs(3), ws.next()).await.unwrap();
    assert!(matches!(first, Some(Ok(Message::Binary(_)))), "expected CBOR greeting frame");

    let mut rev_req = ws_url.as_str().into_client_request().unwrap();
    rev_req.headers_mut().insert(AUTHORIZATION, HeaderValue::from_str(&format!("Bearer {dev_revoked}")).unwrap());
    assert!(connect_async(rev_req).await.is_err(), "revoked device must be refused on /ws");
    assert!(connect_async(ws_url).await.is_err(), "missing token must be refused on /ws");
}
