use super::*;
use crate::presenter;
use tokio::net::TcpListener;
use tokio_tungstenite::connect_async;

// ---- pure rules ------------------------------------------------------------------------------------------------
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
struct Probe { items: Items, frames: Arc<std::sync::Mutex<Vec<Value>>>, log_since: Arc<std::sync::Mutex<Option<u64>>>, origin: Arc<std::sync::Mutex<String>>, task: tokio::task::JoinHandle<()>,
    tx: futures_util::stream::SplitSink<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>, Message> }
impl Probe {
    async fn send(&mut self, v: Value) { self.tx.send(Message::Binary(cbor::encode(&v).into())).await.unwrap() }
    async fn send_raw(&mut self, b: Vec<u8>) { self.tx.send(Message::Binary(b.into())).await.unwrap() }
}
async fn join(port: u16, since: Option<(usize, String)>) -> Probe {
    let q = since.map(|(s, o)| format!("&since={s}&origin={o}")).unwrap_or_default();
    let (ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?token=tok{q}")).await.unwrap();
    let items: Items = Default::default(); let frames: Items = Default::default(); let log_since: Arc<std::sync::Mutex<Option<u64>>> = Default::default(); let origin: Arc<std::sync::Mutex<String>> = Default::default();
    let (i2, f2, l2, o2) = (items.clone(), frames.clone(), Arc::clone(&log_since), origin.clone());
    let (tx, mut rx) = ws.split();
    let task = tokio::spawn(async move {
        while let Some(Ok(m)) = rx.next().await {
            let Message::Binary(b) = m else { continue };
            let v = cbor::decode(&b).unwrap();
            match v["t"].as_str().unwrap_or("") {
                // only log lines count towards `since`; a `live` frame is a snapshot of streaming text, one item per running thread
                "log" => { *l2.lock().unwrap() = v["since"].as_u64(); *o2.lock().unwrap() = v["origin"].as_str().unwrap_or("").into(); i2.lock().unwrap().extend(v["items"].as_array().unwrap().iter().cloned()) }
                "changes" => i2.lock().unwrap().extend(v["items"].as_array().unwrap().iter().cloned()),
                _ => {}
            }
            f2.lock().unwrap().push(v);
        }
    });
    Probe { items, frames, log_since, origin, task, tx }
}

pub(super) async fn test_hub(name: &str, log: &str) -> (hub::TestHub, u16) {
    let dir = crate::plat::tmp::dir(name);
    std::fs::write(dir.join("token"), "tok").unwrap(); std::fs::write(dir.join("events.jsonl"), log).unwrap();
    let cfg = hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(presenter::Canned { reply: json!({}) })).await.unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    { let hub = hub.clone(); tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); let h = hub.clone(); tokio::spawn(async move { let _ = serve(h, s).await; }); } }); }
    (hub::TestHub { hub, _tmp: dir }, port)
}
const FIXTURE: &str = "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":\"/x\",\"at\":1700000000}\n";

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
    png.extend([0u8; 16]); png.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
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

/// Everything after a scene request waited for the scene (28 s on a big board): chat, the heartbeat, every other answer. Now the scene is made
/// beside the connection: later requests are answered first, one board is prepared once for all who ask, and one window's boards in turn.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_studio_scene_holds_up_nothing_else_on_its_connection() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = crate::plat::tmp::dir("scene-beside-project"); let root = crate::plat::fs::canonicalize(&*tmp).unwrap();
    let log = json!({"$":"ProjectCreated","id":"p1","title":"p","root":root,"at":1}).to_string() + "\n"
        + &json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}).to_string() + "\n";
    let (hub, port) = test_hub("scene-beside", &log).await;
    crate::files::kicad::start(&hub);
    let s = hub.cfg.home.join("sexcrandr");
    for d in ["assets/shaders", "py", "sexcrandr-venv/bin"] { std::fs::create_dir_all(s.join(d)).unwrap() }
    for f in ["backplane-sexcrandr", "assets/shaders/pathtrace.wgsl", "py/cli.py"] { std::fs::write(s.join(f), "").unwrap() }
    // the stand-in for the preparation: notes that it began, and goes on when `go` is there
    let py = s.join("sexcrandr-venv/bin/python"); let (go, began) = (s.join("go"), s.join("began"));
    std::fs::write(&py, format!("#!/bin/sh\n[ \"$2\" = -c ] && exit 0\necho x >> '{}'\nwhile [ ! -e '{}' ]; do sleep 0.02; done\ncat \"$5.answer\"\n", began.display(), go.display())).unwrap();
    std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o755)).unwrap();
    for b in ["a", "b"] {
        let (board, dir) = (root.join(format!("{b}.kicad_pcb")), root.join(".kicad-mcp/sexcrandr").join(b));
        std::fs::create_dir_all(&dir).unwrap(); std::fs::write(&board, b).unwrap(); std::fs::write(dir.join("scene.json"), "{}").unwrap();
        let stamp = bp_plat::plat::file_stamp(&board).unwrap().map(|t| (t.0, t.1));
        std::fs::write(root.join(format!("{b}.kicad_pcb.answer")), json!({"schema":4,"scene_json":dir.join("scene.json"),"assets":[],"inputs":{(board.to_str().unwrap()):stamp}}).to_string()).unwrap();
    }
    let scene = |id: u64, b: &str, force: bool| json!({"id":id,"m":"sexcrandr.pane","p":{"action":"scene","thread":"t1","pcb":format!("{b}.kicad_pcb"),"force":force}});
    let begun = || std::fs::read_to_string(&began).unwrap_or_default().lines().count();
    let ids = |c: &Probe| c.frames.lock().unwrap().iter().filter(|f| f["t"] == "reply").map(|f| (f["id"].as_u64().unwrap(), f["result"]["phase"] == "scene")).collect::<Vec<_>>();
    async fn until(what: &str, f: impl Fn() -> bool) { for _ in 0..500 { if f() { return } tokio::time::sleep(Duration::from_millis(20)).await } panic!("{what}") }
    let view = || async { let mut c = join(port, None).await; c.task.abort(); // the window's own stream
        let (ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor&token=tok")).await.unwrap(); let (tx, mut rx) = ws.split(); let f = c.frames.clone(); f.lock().unwrap().clear();
        c.task = tokio::spawn(async move { while let Some(Ok(m)) = rx.next().await { if let Message::Binary(b) = m { f.lock().unwrap().push(cbor::decode(&b).unwrap()) } } }); c.tx = tx; c };

    let (mut one, mut two) = (view().await, view().await);
    one.send(scene(10, "a", false)).await; one.send(scene(11, "a", false)).await; two.send(scene(20, "a", false)).await;
    until("no preparation began", || begun() == 1).await;
    one.send(json!({"id":12,"m":"no.such.method","p":{}})).await;
    until("a later request waited for the scene", || ids(&one) == [(12, false)]).await;
    std::fs::write(&go, "").unwrap();
    until("the scenes were not answered", || ids(&one).len() == 3 && ids(&two).len() == 1).await;
    assert!(ids(&one)[1..].iter().all(|r| r.1) && ids(&one)[1..].iter().map(|r| r.0).sum::<u64>() == 21, "{:?}", ids(&one)); assert_eq!(ids(&two), [(20, true)]);
    assert_eq!(begun(), 1, "one board is prepared once, whoever asks");

    // a window that leaves: its scene is made all the same, for who asks next; the next board of one window waits for the one before
    std::fs::remove_file(&go).unwrap();
    two.send(scene(21, "a", true)).await; until("not made again by hand", || begun() == 2).await;
    two.tx.close().await.unwrap(); two.task.abort();
    one.send(scene(13, "a", false)).await; one.send(scene(14, "b", false)).await;
    one.send(json!({"id":15,"m":"no.such.method","p":{}})).await; until("held", || ids(&one).len() == 4).await;
    assert_eq!(begun(), 2, "one window's boards one at a time");
    std::fs::write(&go, "").unwrap(); until("both boards", || ids(&one).len() == 6).await;
    assert!(ids(&one)[4..].iter().all(|r| r.1)); assert_eq!(begun(), 3, "the scene of the window that left was used");
    one.task.abort();
}

/// A hub's own heartbeat, by its home.
pub(super) static BEATS: std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, Duration>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
/// Stands in for requests that wait for something, as the first fetch of a project of another machine does: each sends its asker a frame, then
/// waits (not `test.quick`).
struct Waits { go: tokio::sync::Notify, ended: std::sync::atomic::AtomicBool }
impl crate::api::RpcHandler for Waits {
    fn methods(&self) -> &'static [&'static str] { &["editor.kicad.attach", "editor.solidcraft.attach", "test.waits", "view.waits", "test.quick"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a crate::api::Caller, id: &'a Value, m: &'a str, _: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            hub.push(who.client, json!({"t":"said","m":m}));
            if m != "test.quick" { self.go.notified().await; self.ended.store(true, std::sync::atomic::Ordering::SeqCst); }
            vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}
/// The window's connection was silent for as long as one request took: no word of how far a fetch is, no heartbeat (the window gives a hub up
/// after 35 s of silence). Now the heartbeat comes during every long request; what is queued only during those of `TELLS`, else after the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_request_does_not_silence_its_connection() {
    let (hub, port) = test_hub("long-request", FIXTURE).await;
    BEATS.lock().unwrap().insert(hub.cfg.home.clone(), Duration::from_millis(700));
    let w = Arc::new(Waits { go: Default::default(), ended: Default::default() }); hub.register_rpc(w.clone());
    let (mut ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor&token=tok")).await.unwrap();
    // the next frame of these: an answer, what a request sent its asker, a heartbeat
    async fn any(ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin)) -> String {
        loop {
            let m = tokio::time::timeout(Duration::from_secs(20), ws.next()).await.expect("silent").unwrap().unwrap();
            let Message::Binary(b) = m else { continue }; let v = cbor::decode(&b).unwrap();
            match v["t"].as_str() { Some("reply") => return format!("answer {}", v["id"]), Some("said") => return v["m"].as_str().unwrap().into(), Some("hb") => return "hb".into(), _ => {} }
        }
    }
    async fn next(ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin)) -> String { loop { let f = any(ws).await; if f != "hb" { return f } } }
    let ask = |id: u64, m: &str| Message::Binary(cbor::encode(&json!({"id":id,"m":m,"p":{}})).into());
    ws.send(ask(1, "test.quick")).await.unwrap();
    assert_eq!((next(&mut ws).await, next(&mut ws).await), ("answer 1".into(), "test.quick".into()), "a quick request is answered first");
    // not on the list: heartbeats past SLOW (two, so that none from before counts), and nothing else until the answer
    ws.send(ask(2, "test.waits")).await.unwrap(); tokio::time::sleep(SLOW + Duration::from_millis(300)).await;
    for _ in 0..3 { assert_eq!(any(&mut ws).await, "hb", "what an unlisted request sends waits for its answer") }
    w.go.notify_one(); assert_eq!((next(&mut ws).await, next(&mut ws).await), ("answer 2".into(), "test.waits".into()), "answered first, however long it took");
    for (id, m) in [(3, TELLS[0]), (4, TELLS[1])] {
        ws.send(ask(id, m)).await.unwrap(); assert_eq!(next(&mut ws).await, m, "said while the request still runs");
        w.go.notify_one(); assert_eq!(next(&mut ws).await, format!("answer {id}"));
    }
    // a client that leaves meanwhile: the request runs to its end (an editor's lock on the other machine is given back there)
    w.ended.store(false, std::sync::atomic::Ordering::SeqCst);
    ws.send(ask(5, TELLS[0])).await.unwrap(); assert_eq!(next(&mut ws).await, TELLS[0]); drop(ws);
    for i in 0..20 { hub.set_info("test.more", &i.to_string()).await; tokio::time::sleep(Duration::from_millis(20)).await }
    w.go.notify_one();
    for _ in 0..500 { if w.ended.load(std::sync::atomic::Ordering::SeqCst) { return } tokio::time::sleep(Duration::from_millis(20)).await }
    panic!("the request was dropped with its connection");
}

/// A window takes a long silence for a dead line: during a long request this hub is heard after a second and every three from then on, not each fifteen.
/// The window's own page (`view.*`, which hears no words of its own) is such a request like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_hub_is_heard_every_three_seconds() {
    let (hub, port) = test_hub("busy-hub", FIXTURE).await;
    let w = Arc::new(Waits { go: Default::default(), ended: Default::default() }); hub.register_rpc(w.clone());
    for m in ["test.waits", "view.waits"] {
        let (mut ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor&token=tok")).await.unwrap();
        let asked = std::time::Instant::now(); let mut beats = vec![];
        ws.send(Message::Binary(cbor::encode(&json!({"id":1,"m":m,"p":{}})).into())).await.unwrap();
        while beats.len() < 2 {
            let Message::Binary(b) = tokio::time::timeout(Duration::from_secs(9), ws.next()).await.expect("silent").unwrap().unwrap() else { continue };
            let v = cbor::decode(&b).unwrap(); if v["t"] == "view" { assert_eq!(v["busy"], 1) } if v["t"] == "hb" { beats.push(asked.elapsed()) }
        }
        assert!(beats[0] >= SLOW && beats[1] - beats[0] >= Duration::from_secs(2) && beats[1] < Duration::from_secs(9), "{m}: {beats:?}");
        w.go.notify_one();
    }
}

/// Asks its folder first, as every handler about a project does.
struct Asks(String);
impl crate::api::RpcHandler for Asks {
    fn methods(&self) -> &'static [&'static str] { &["git.hunk", "thread.restore"] }
    fn call<'a>(&'a self, _: &'a Arc<Hub>, _: &'a crate::api::Caller, id: &'a Value, _: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move { vec![match crate::files::reach::ask(&self.0).await { Ok(_) => json!({"t":"reply","id":id,"ok":true}), Err(s) => s.reply(id, p["thread"].as_str().unwrap()) }] })
    }
}
/// A press in a project whose drive is gone: the window that pressed hears of it while it waits, also when the request holds the connection's loop
/// (a restore), and that it is over no later than the answer. One without a view hears only the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_waits_for_a_silent_folder_is_told_so_before_its_answer() {
    use crate::files::reach;
    let (hub, port) = test_hub("folder-waits", FIXTURE).await; let t = crate::plat::tmp::dir("folder-waits-p"); let d = t.to_string_lossy().into_owned(); hub.register_rpc(Arc::new(Asks(d.clone())));
    for (late, m) in [("&late=1", "git.hunk"), ("&late=1", "thread.restore"), ("", "git.hunk")] { for view in [true, false] {
        let (mut ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor{late}&token=tok")).await.unwrap();
        let mut frames = Vec::<Value>::new(); let quiet;
        macro_rules! until { ($f:expr) => { loop {
            let f = tokio::time::timeout(Duration::from_secs(20), ws.next()).await.expect("silent").unwrap().unwrap(); let Message::Binary(b) = f else { continue };
            let v = cbor::decode(&b).unwrap(); let done = $f(&v); frames.push(v); if done { break }
        } } }
        if view {
            until!(|v: &Value| v["t"] == "view"); let g = frames.last().unwrap().clone(); let first = (1u64 << 47) + 1; // (a view's requests are numbered above the others')
            let p = json!({"version":1,"hub":"http://x","generation":g["generation"],"epoch":g["epoch"],"requestRevision":1,"target":{"kind":"recent","id":""},"viewId":"v1","session":{}});
            ws.send(Message::Binary(cbor::encode(&json!({"id":first,"m":"view.open","p":p})).into())).await.unwrap(); until!(|v: &Value| v["id"] == first); assert_eq!(frames.last().unwrap()["ok"], true, "{frames:?}");
        }
        quiet = reach::tests::silence_for(&d, Duration::from_secs(4)); frames.clear();
        ws.send(Message::Binary(cbor::encode(&json!({"id":7,"m":m,"p":{"thread":"t1"}})).into())).await.unwrap(); until!(|v: &Value| v["t"] == "reply" && v["id"] == 7);
        assert_eq!(frames.last().unwrap()["code"], reach::CODE); let waits: Vec<&Value> = frames.iter().filter(|v| v["t"] == "folder.waits").collect();
        if view {
            assert_eq!(waits.first().map(|v| (v["id"].clone(), v["m"].clone(), v["thread"].clone(), v["on"].clone())), Some((json!(7), json!(m), json!("t1"), json!(true))), "{m}{late}: {frames:?}");
            if waits.len() < 2 { until!(|v: &Value| v["t"] == "folder.waits"); }
            assert_eq!(frames.iter().filter(|v| v["t"] == "folder.waits").map(|v| v["on"] == true).collect::<Vec<_>>(), [true, false]);
        } else { assert!(waits.is_empty(), "{frames:?}") }
        drop(quiet); while reach::ask(&d).await.is_err() { tokio::time::sleep(Duration::from_millis(5)).await }
    } }
}

#[test]
fn hello_active_turns_parity_and_bench_15k_threads() {
    let mut m = crate::model::Model::default();
    for i in 0..15_000u32 {
        let id = format!("th-{i:05}");
        let mut th = crate::model::ThreadMeta::default();
        th.turn = if i < 7 {
            "running".into()
        } else if i < 15 {
            "failed".into()
        } else {
            "completed".into()
        };
        if i == 6 {
            th.deleted = true;
        }
        if !th.deleted && (th.turn == "running" || th.turn == "failed") {
            m.active_turns.insert(id.clone());
        }
        m.threads.insert(id, th);
    }
    let oracle_live = m.threads.values().filter(|t| !t.deleted && t.turn == "running").count();
    let indexed = m.active_turns.iter().filter(|id| m.threads.get(*id).is_some_and(|t| t.turn == "running")).count();
    assert_eq!(indexed, oracle_live);
    assert_eq!(indexed, 6);

    let iters = 1000usize;
    let t0 = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(m.threads.values().filter(|t| t.turn == "running").count());
    }
    let full_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
    let t1 = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(m.active_turns.iter().filter(|id| m.threads.get(*id).is_some_and(|t| t.turn == "running")).count());
    }
    let fast_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
    eprintln!(
        "BENCH Target #3 wire::/hello busy count (15,000 threads, {iters} iters): full_scan={full_us:.1}us active_turns={fast_us:.2}us speedup={:.1}x",
        full_us / fast_us.max(0.001)
    );
}
