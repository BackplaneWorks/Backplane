//! The phone data API over a real socket (JSON frames, and CBOR for the default), with fake project/thread handlers that commit what the real ones commit.
use super::*;
use crate::api::{Caller, Fut, RpcHandler};
use crate::hub::Cfg;
use crate::presenter::Canned;
use tokio::net::TcpListener;
use tokio_tungstenite::connect_async;

#[test]
fn fleet_update_remembers_nonempty_changes_even_when_malformed() {
    let valid = json!({"fleet.update": r#"{"n":1}"#});
    let mut sent = s(&valid, "fleet.update").to_owned();
    for info in [json!({}), json!({"fleet.update": 42}), json!({"fleet.update": ""}), valid.clone()] {
        assert_eq!(changed_fleet_update(&info, &mut sent), None);
        assert_eq!(sent, r#"{"n":1}"#);
    }
    let bad = json!({"fleet.update": "{"});
    assert_eq!(changed_fleet_update(&bad, &mut sent), None);
    assert_eq!(sent, "{");
    assert_eq!(changed_fleet_update(&bad, &mut sent), None);
    assert_eq!(changed_fleet_update(&valid, &mut sent), Some(json!({"n":1})));
    assert_eq!(changed_fleet_update(&valid, &mut sent), None);
    assert_eq!(changed_fleet_update(&json!({"fleet.update": "null"}), &mut sent), Some(Value::Null));
}

#[test] fn a_refusal_is_always_words() {
    let none = "That did not work, and no reason was given.";
    for (e, want) in [(json!("the thread is gone"), "the thread is gone"), (json!(" spaced \n"), "spaced"), (json!({"message": "from an object", "code": 3}), "from an object"),
        (Value::Null, none), (json!(""), none), (json!("  "), none), (json!({"code": 3}), none), (json!({"message": ""}), none), (json!(7), none)] {
        assert_eq!(err_from_rpc(&json!({"ok": false, "error": e})), json!(want), "{e}");
        assert_eq!(err_from_rpc(&json!({"ok": false, "error": e, "thread": "t1", "errorCode": "c"})), json!({"message": want, "thread": "t1", "errorCode": "c"}), "{e}");
    }
    assert_eq!(err_from_rpc(&json!({"ok": false})), json!(none));
}

/// Threads a test calls bots' conversations (`bot_chat` asks the process's one state, which is some other test's hub)
pub(super) static BOTS: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
pub(crate) fn test_bot(th: &str) { BOTS.lock().unwrap().insert(th.into()); }
/// What is streamed of the reply being written: (to a person, in all)
pub(crate) async fn bot_streams(hub: &Hub, th: &str) -> (usize, usize) { (super::live::shown_in(hub, th, true).await.len(), hub.paras.shown(th).len()) }
/// The bot's words a person sees in `th`, by each way they get there. "(mixed)": shown in one place and hidden in another of the same way.
pub(crate) async fn bot_said(hub: &Hub, th: &str) -> Vec<(String, Vec<String>)> {
    while (hub.model().await.lines as usize) < hub.store.len() { tokio::time::sleep(std::time::Duration::from_millis(5)).await } // (a line is stored before it is read in)
    let lines = hub.store.range(0, usize::MAX).unwrap(); let n = lines.len();
    let said: Vec<(String, String)> = lines.iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["$"] == "MessagePosted" && e["thread"] == th && e["role"] == "assistant").map(|e| (s(&e, "msg").to_string(), s(&e, "text").to_string())).collect();
    let told = |way: String, seen: Vec<(String, bool)>| {
        let of = |id: &str, shown: bool| seen.iter().any(|(i, v)| i == id && *v == shown);
        (way, said.iter().filter(|(id, _)| !(of(id, false) && !of(id, true))).map(|(id, t)| if !of(id, true) { format!("{t} (never sent)") } else if of(id, false) { format!("{t} (mixed)") } else { t.clone() }).collect())
    };
    let pick = |v: &Value| { assert!(v["agentOnly"] == true || v["kind"] == "assistant" || !v.to_string().contains("zq-report"), "a worker's words show: {v}"); said_of(v) }; fn said_of(v: &Value) -> Option<(String, bool)> { (v["kind"] == "assistant").then(|| (s(v, "id").to_string(), v["agentOnly"] != true)) }
    let mut subs = Subs::default(); subs.subs.push((1, Topic::Thread(th.into())));
    let mut out = vec![];
    for step in [1, 2, 3, n] {
        let mut seen = vec![];
        for at in (0..n).step_by(step) { seen.extend(deltas(hub, at, &lines[at..n.min(at + step)], &mut subs).await.iter().filter(|p| p["k"] == "entry").filter_map(|p| pick(&p["entry"]))) }
        out.push(told(format!("live, {step} lines at once"), seen));
    }
    for limit in [1, 2, 3, 32] {
        let (mut seen, mut before) = (vec![], String::new());
        loop {
            let r = entries(hub, &json!({"thread":th,"before":before,"limit":limit})).await.unwrap();
            seen.extend(r["entries"].as_array().unwrap().iter().filter_map(pick));
            match r["next"].as_str() { Some(x) => before = x.into(), None => break }
        }
        out.push(told(format!("history, {limit} to a page"), seen));
    }
    let mut seen = vec![]; for (id, _) in &said { seen.extend(launched_push(hub, th, id, "").await.and_then(|e| pick(&e))) }
    out.push(told("one entry again".into(), seen));
    // the desktop's page, cut before every line of the log
    let top = hub.model().await.next_ord as u64; let mut seen = vec![];
    for before in std::iter::once(0).chain(2..top) { if let Some((page, bb)) = hub.bot_page(th, before).await { seen.extend(crate::present::thread::page_shows(&page, th, bb)) } }
    out.push(told("desktop".into(), seen));
    out
}

struct Fake(Arc<Hub>);
impl RpcHandler for Fake {
    fn methods(&self) -> &'static [&'static str] { &["project.add", "project.new", "thread.create", "thread.move_project", "thread.modes", "thread.effort", "thread.provider", "ask.answer", "turn.interrupt", "thread.pin", "thread.rename", "thread.detach", "setting.set", "thread.review", "thread.snooze"] }
    fn call<'a>(&'a self, h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let _ = &self.0; let at = now_ms() / 1000;
            let n = h.store.len();
            match m {
                "project.add" => { let root = s(p, "path"); h.commit(&json!({"$":"ProjectCreated","id":format!("p{n}"),"title":root.rsplit('/').next().unwrap_or(""),"root":root,"at":at})).await.unwrap(); vec![json!({"t":"reply","id":id,"ok":true})] }
                "thread.create" => { let t = format!("t{n}"); h.commit(&json!({"$":"ThreadCreated","id":t,"project":s(p,"project"),"title":if s(p,"title").is_empty(){"New thread"}else{s(p,"title")},"env":if s(p,"env").is_empty(){"(setting)"}else{s(p,"env")},"branch":"","worktree":"","provider":p["provider"].as_str().unwrap_or("claude"),"model":s(p,"model"),"at":at})).await.unwrap(); vec![json!({"t":"reply","id":id,"ok":true,"thread":t})] }
                "thread.move_project" => { h.commit(&json!({"$":"ThreadProjectSet","id":s(p,"thread"),"project":s(p,"project"),"at":at})).await.unwrap(); vec![json!({"t":"reply","id":id,"ok":true})] }
                // /project's request: a folder named "full" holds something, any other is made with its first thread
                "project.new" => if s(p, "path") == "full" { vec![json!({"t":"reply","id":id,"ok":false,"error":"/h/full is there and is not empty.","result":{"error":"/h/full is there and is not empty.","exists":"/h/full"}})] }
                    else { assert_eq!(p["empty"], true); vec![json!({"t":"reply","id":id,"ok":true,"thread":format!("made-{}", s(p, "text").len())})] },
                // (the commands lane's: `for` 1h, tomorrow, 1w or off)
                "thread.snooze" => { assert!(matches!(s(p, "for"), "1h" | "tomorrow" | "1w" | "off"), "the span as the row gave it: {p}");
                    h.commit(&json!({"$":"ThreadSnoozed","id":s(p,"thread"),"until":if s(p, "for") == "off" { 0 } else { at + 3600 },"at":at})).await.unwrap(); vec![json!({"t":"reply","id":id,"ok":true})] }
                "thread.review" => { h.commit(&json!({"$":"SettingSet","key":format!("review.ro.{}", s(p, "thread")),"value":if p["on"] == true { "1" } else { "0" },"at":at})).await.unwrap(); vec![json!({"t":"reply","id":id,"ok":true})] }
                "ask.answer" => { h.commit(&json!({"$":"AskClosed","id":s(p,"id"),"answer":s(p,"answer"),"at":at})).await.unwrap(); vec![json!({"t":"reply","id":id,"ok":true})] }
                "thread.modes" | "thread.effort" | "thread.provider" | "turn.interrupt" | "thread.pin" | "thread.rename" | "thread.detach" | "setting.set" => vec![json!({"t":"reply","id":id,"ok":true})],
                _ => vec![json!({"t":"reply","id":id,"ok":false,"error":"no"})],
            }
        })
    }
}
const LOG: &str = r#"{"$":"ProjectCreated","id":"p1","title":"alpha","root":"/tmp/alpha","at":1700000000}
{"$":"ProjectCreated","id":"p2","title":"beta","root":"/tmp/beta","at":1700000001}
{"$":"ThreadCreated","id":"t1","project":"p1","title":"First","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000010}
{"$":"ThreadCreated","id":"t2","project":"p1","title":"Second","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000020}
{"$":"ThreadCreated","id":"t3","project":"p2","title":"Third","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000030}
{"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"hello there","at":1700000011}
{"$":"MessagePosted","thread":"t1","msg":"m2","role":"assistant","text":"hi, how can I help with this long reply that goes on","at":1700000012}
{"$":"ActivityLogged","thread":"t1","act":"a1","tone":"tool","kind":"Bash","summary":"ls -la","at":1700000013}
{"$":"AskOpened","id":"q1","thread":"t1","kind":"approval","tool":"Bash","detail":"rm -rf x","options":"","at":1700000014}
{"$":"ThreadArchived","id":"t3","archived":true,"at":1700000031}
"#;
async fn up(name: &str) -> (crate::hub::TestHub, u16) { up_with(name, "").await }
/// `up` with more of the log after LOG's lines.
async fn up_with(name: &str, more: &str) -> (crate::hub::TestHub, u16) {
    let dir = crate::plat::tmp::dir(&format!("data-{name}"));
    up_in(dir.to_path_buf(), dir, more).await
}
async fn up_in(home: std::path::PathBuf, dir: crate::plat::tmp::TempDir, more: &str) -> (crate::hub::TestHub, u16) {
    std::fs::write(home.join("token"), "tok").unwrap(); std::fs::write(home.join("events.jsonl"), format!("{LOG}{more}")).unwrap();
    let cfg = Cfg { home, version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    hub.register_rpc(Arc::new(Fake(hub.clone())));
    hub.register_rpc(Arc::new(crate::settings::set::ModelsFavoriteRpc));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    { let hub = hub.clone(); tokio::spawn(async move { loop { let (st, _) = l.accept().await.unwrap(); let h = hub.clone(); tokio::spawn(async move { let _ = wire::serve_with(h, st, false).await; }); } }); }
    (crate::hub::TestHub { hub, _tmp: dir }, port)
}
type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;
async fn open(port: u16, q: &str) -> Ws { connect_async(format!("ws://127.0.0.1:{port}/ws?data=1{q}&token=tok")).await.unwrap().0 }
async fn next(ws: &mut Ws) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("a frame in time").unwrap().unwrap();
        let v = match m { Message::Text(t) => serde_json::from_str(t.as_str()).unwrap(), Message::Binary(b) => crate::cbor::decode(&b).unwrap(), _ => continue };
        if v["t"] != "hb" { return v }
    }
}
async fn ask(ws: &mut Ws, id: u64, m: &str, p: Value) -> Value {
    ws.send(Message::Text(json!({"id":id,"m":m,"p":p}).to_string().into())).await.unwrap();
    loop { let v = next(ws).await; if v["t"] == "reply" && v["id"] == id { return v } }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_hello_capabilities_and_both_encodings() {
    assert_eq!(crate::hub::capabilities()["data"]["proto"], "data/1"); assert_eq!(crate::hub::capabilities()["data"]["features"], json!(["images", "actions", "search", "models", "mentions", "bots", "notify", "viewers", "files", "browser", "browserTabs", "diff", "review", "codereview", "fold", "picker", "voice", "order", "layers", "onboard", "push", "settled", "commands", "work", "star", "accounts", "accounts.usage", "machines", "history", "terms", "links", "devices", "queue", "buy", "status", "subview", "find", "notifysettings", "ring", "hubOffer", "swarm", "sections", "telemetryNotice", "mcpsettings", "skillsettings", "fabprofile", "plan", "mgmt", "replyImages", "cats", "projectcard", "termChat", "copy", "reviewmode", "rail", "gerbers", "follow", "browserstart", "restarting", "fileLinks", "layout", "clone", "reply", "deflate", "open", "shell", "home", "fork", "blobs", "keptChunks", "threadContext", "noProvider", "projecthome", "ringnotes", "chats", "solidcraftWeb", "delete", "rail.project", "skillrefs", "look", "presence", "fleet", "tasks", "approvalcards", "memconflicts", "secondmachine", "seqDelta", "machineTerminal", "orderCancel", "voiceAttachments", "streamer", "sandbox", "glance", "widgets", "paras", "attachPictures", "startOnce", "spawnAttachments", "deleteTerms", "boxSelect", "agentActivity", "textMarks", "modelSet", "enterprise"]));
    let (_h, port) = up("hello").await;
    let mut ws = open(port, "&enc=json").await; let v = next(&mut ws).await;
    assert_eq!((v["t"].as_str(), v["proto"].as_str()), (Some("hello"), Some("data/1"))); assert_eq!(v["hub"], format!("127.0.0.1:{port}"), "the hub as asked (the Host header)"); assert!(v["name"].is_string(), "the machine's name: {v}"); assert_eq!(v["features"], json!(["images", "actions", "search", "models", "mentions", "bots", "notify", "viewers", "files", "browser", "browserTabs", "diff", "review", "codereview", "fold", "picker", "voice", "order", "layers", "onboard", "push", "settled", "commands", "work", "star", "accounts", "accounts.usage", "machines", "history", "terms", "links", "devices", "queue", "buy", "status", "subview", "find", "notifysettings", "ring", "hubOffer", "swarm", "sections", "telemetryNotice", "mcpsettings", "skillsettings", "fabprofile", "plan", "mgmt", "replyImages", "cats", "projectcard", "termChat", "copy", "reviewmode", "rail", "gerbers", "follow", "browserstart", "restarting", "fileLinks", "layout", "clone", "reply", "deflate", "open", "shell", "home", "fork", "blobs", "keptChunks", "threadContext", "noProvider", "projecthome", "ringnotes", "chats", "solidcraftWeb", "delete", "rail.project", "skillrefs", "look", "presence", "fleet", "tasks", "approvalcards", "memconflicts", "secondmachine", "seqDelta", "machineTerminal", "orderCancel", "voiceAttachments", "streamer", "sandbox", "glance", "widgets", "paras", "attachPictures", "startOnce", "spawnAttachments", "deleteTerms", "boxSelect", "agentActivity", "textMarks", "modelSet", "enterprise"]), "a hub from before images does not list it"); assert!(v["now"].as_u64().unwrap() > 1_600_000_000_000);
    // the default is binary CBOR with plain string keys
    let mut c = open(port, "").await; let m = tokio::time::timeout(Duration::from_secs(5), c.next()).await.unwrap().unwrap().unwrap();
    let Message::Binary(b) = m else { panic!("binary") }; assert!(b.windows(5).any(|w| w == b"proto"), "plain keys, not the hub's dictionary");
    assert!(b.windows(6).any(|w| w == b"data/1"), "hello names the protocol"); // (the hub's own decoder reads at most 32-bit widths; `now` is a 64-bit millisecond count)
    // no credential, no socket
    assert!(connect_async(format!("ws://127.0.0.1:{port}/ws?data=1&enc=json")).await.is_err());
}
#[test]
fn entries_response_preserves_wire_bytes_and_reuses_buffers() {
    for (id, next, meta) in [("local", Value::Null, true), ("L1~far", json!("42"), false)] {
        let thread = json!({"id":id,"title":"sample"});
        let out = vec![json!({"kind":"user","text":"sample","attachments":[{"id":"a"}]}); 32];
        let buffers = |t: &Value, rows: &[Value], cursor: &Value| (
            t["id"].as_str().unwrap().as_ptr(),
            rows.as_ptr(),
            cursor.as_str().map(str::as_ptr),
        );
        let original = buffers(&thread, &out, &next);
        let mut old = json!({"thread":thread,"entries":out,"next":next});
        let mut new = entries_response(thread, out, next);
        for page in [&mut old, &mut new] {
            if meta {
                page["budget"] = json!({"paused":false});
                page["quota"] = json!({"remaining":1});
                page["tokChip"] = json!("1k");
            }
        }
        for json_mode in [true, false] {
            assert_eq!(pack(&old, json_mode), pack(&new, json_mode));
        }
        let stored = |page: &Value| buffers(&page["thread"], page["entries"].as_array().unwrap(), &page["next"]);
        let before = stored(&old);
        assert_ne!(before.0, original.0);
        assert_ne!(before.1, original.1);
        if original.2.is_some() { assert_ne!(before.2, original.2); }
        assert_eq!(stored(&new), original);
    }
}

/// Going to a message far back: one request reads the pages up to it, the same rows as page after page, and no more than its share at a time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_message_far_back_is_read_in_one_request() {
    let (hub, port) = up("entries-until").await;
    let lines: Vec<Value> = (0..2_000).map(|i| json!({"$":"MessagePosted","thread":"t1","msg":format!("far{i}"),"role":"assistant","text":format!("line {i}"),"at":1700000000 + i})).collect();
    hub.commit_many(&lines).await.unwrap();
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let ids = |r: &Value| r["result"]["entries"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let newest = ask(&mut ws, 1, "thread.entries", json!({"thread":"t1"})).await; let cursor = newest["result"]["next"].clone();
    let far = ask(&mut ws, 2, "thread.entries", json!({"thread":"t1","before":cursor,"until":"far1700"})).await; let got = ids(&far);
    let (mut paged, mut at, mut n) = (vec![], cursor.clone(), 2);
    while !paged.contains(&"far1700".to_string()) { n += 1; let r = ask(&mut ws, n, "thread.entries", json!({"thread":"t1","before":at})).await; paged.splice(0..0, ids(&r)); at = r["result"]["next"].clone(); }
    assert_eq!(got, paged); assert_eq!(far["result"]["next"], at, "and it goes on from the same place"); assert!(got.len() < 340, "no further than its page: {}", got.len());
    let r = ask(&mut ws, 90, "thread.entries", json!({"thread":"t1","before":cursor,"until":"far1"})).await; assert_eq!(ids(&r).len(), 32 * 32, "a share of a long way");
    let r = ask(&mut ws, 91, "thread.entries", json!({"thread":"t1","before":r["result"]["next"],"until":"far1"})).await; assert!(ids(&r).contains(&"far1".to_string()));
    let r = ask(&mut ws, 92, "thread.entries", json!({"thread":"t1","before":"40","until":"nowhere"})).await; assert!(r["result"]["next"].is_null(), "not there: to the beginning");
    assert_eq!(ids(&ask(&mut ws, 93, "thread.entries", json!({"thread":"t1","until":"far1"})).await), ids(&newest), "the newest page is one page");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_entries_newest_page_first_with_asks_but_no_partial_reply() {
    let (hub, port) = up("entries").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let r = ask(&mut ws, 1, "thread.entries", json!({"thread":"t1","limit":2})).await; let e = r["result"]["entries"].as_array().unwrap();
    let kinds: Vec<&str> = e.iter().map(|x| x["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["assistant", "tool", "ask"], "the newest page, oldest to newest, with the open ask last: {e:?}");
    assert_eq!(e[1]["tool"], json!({"name":"Bash","summary":"ls -la","state":"done"}));
    let a = &e[2]["ask"]; assert_eq!((a["id"].as_str(), a["state"].as_str()), (Some("q1"), Some("open"))); assert_eq!(a["options"][0]["id"], "accept"); assert!(a["question"].as_str().unwrap().contains("rm -rf x"));
    let cursor = r["result"]["next"].as_str().unwrap().to_string();
    let r = ask(&mut ws, 2, "thread.entries", json!({"thread":"t1","before":cursor})).await; let e = r["result"]["entries"].as_array().unwrap();
    assert_eq!((e.len(), e[0]["kind"].as_str(), e[0]["text"].as_str()), (1, Some("user"), Some("hello there"))); assert!(r["result"]["next"].is_null());
    // Reconnect while text is in flight. Neither the page nor the hashed open may include it.
    hub.live_delta("t1", "partial text").await.unwrap();
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    for (id, method) in [(3, "thread.entries"), (5, "thread.open")] {
        let r = ask(&mut ws, id, method, json!({"thread":"t1"})).await;
        let entries = r["result"]["entries"].as_array().unwrap();
        assert_eq!(entries.last().unwrap()["kind"], "ask");
        assert!(!r.to_string().contains("partial text"));
    }
    assert_eq!(ask(&mut ws, 4, "thread.entries", json!({"thread":"nope"})).await["ok"], false);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_writes_make_a_project_a_thread_and_a_message_once() {
    let (hub, port) = up("writes").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let d = ask(&mut ws, 1, "dirs.list", json!({"path":"/"})).await; if cfg!(unix) { assert_eq!(d["result"]["path"], "/"); } assert!(d["result"]["parent"].is_null()); // Windows: "/" is the drive's root assert!(!d["result"]["dirs"].as_array().unwrap().is_empty());
    let dir = crate::plat::tmp::dir("data-proj");
    let r = ask(&mut ws, 2, "project.add", json!({"path":dir.to_string_lossy()})).await; assert_eq!(r["ok"], true, "{r}");
    let pid = r["result"]["project"]["id"].as_str().unwrap().to_string();
    let r = ask(&mut ws, 3, "thread.create", json!({"project":pid,"title":"Mine","text":"first words","permission":"ask"})).await; assert_eq!(r["ok"], true, "{r}");
    let th = r["result"]["thread"]["id"].as_str().unwrap().to_string(); assert_eq!(r["result"]["thread"]["title"], "Mine");
    let e = ask(&mut ws, 4, "thread.entries", json!({"thread":th})).await; assert_eq!(e["result"]["entries"][0]["text"], "first words");
    { // a New thread that starts with a picture and no words: the picture goes with the first message, as a reply's does
        use base64::Engine; let png = base64::engine::general_purpose::STANDARD.encode([0x89u8, b'P', b'N', b'G', 13, 10, 26, 10, 1, 2]);
        let r = ask(&mut ws, 40, "thread.create", json!({"project":pid,"attachments":[{"name":"p.png","mime":"image/png","data":png}]})).await; assert_eq!(r["ok"], true, "{r}");
        let t2 = r["result"]["thread"]["id"].as_str().unwrap().to_string();
        let e = ask(&mut ws, 41, "thread.entries", json!({"thread":t2})).await; assert_eq!(e["result"]["entries"][0]["attachments"].as_array().map(Vec::len), Some(1), "{e}");
    }
    let a = ask(&mut ws, 5, "message.send", json!({"thread":th,"text":"again","clientId":"c-1"})).await; assert_eq!((a["result"]["entry"]["clientId"].as_str(), a["result"]["entry"]["kind"].as_str()), (Some("c-1"), Some("user")));
    let b = ask(&mut ws, 6, "message.send", json!({"thread":th,"text":"again","clientId":"c-1"})).await; assert_eq!(a["result"]["entry"], b["result"]["entry"], "the same clientId posts once");
    let n = ask(&mut ws, 7, "thread.entries", json!({"thread":th})).await["result"]["entries"].as_array().unwrap().iter().filter(|x| x["text"] == "again").count(); assert_eq!(n, 1);
    assert_eq!(ask(&mut ws, 8, "message.send", json!({"thread":th,"text":"  "})).await["ok"], false);
    assert_eq!(ask(&mut ws, 9, "ask.answer", json!({"ask":"q1","answer":"accept"})).await["ok"], true);
    let r = ask(&mut ws, 10, "thread.entries", json!({"thread":"t1"})).await; assert!(r["result"]["entries"].as_array().unwrap().iter().all(|x| x["kind"] != "ask"), "an answered ask is no longer open");
    let _ = hub;
}
/// A title is found by its words wherever they stand, once, and a phrase in quotes only as it stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_title_is_found_by_words_that_stand_apart() {
    let (hub, port) = up("title-words").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    hub.commit(&json!({"$":"ThreadCreated","id":"tw","project":"p1","title":"Charger board for the bench","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000050})).await.unwrap();
    for (q, n) in [("charger board", 1), ("charger bench", 1), ("bench charger", 1), ("\"charger board\"", 1), ("\"charger bench\"", 0), ("charger lattice", 0)] {
        let r = ask(&mut ws, 1, "search", json!({"q":q})).await;
        assert_eq!(r["result"]["threads"].as_array().unwrap().iter().filter(|t| t["id"] == "tw").count(), n, "{q}: {r}");
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_reply_is_the_same_on_send_push_and_reopen() {
    let (hub, port) = up("reply-live").await;
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let mut live = open(port, "&enc=json").await; next(&mut live).await;
    assert_eq!(ask(&mut live, 1, "subscribe", json!({"topic":"thread","thread":"t2"})).await["ok"], true);
    async fn pushed(ws: &mut Ws, id: &str) -> Value {
        loop { let v = next(ws).await; if v["k"] == "entry" && v["entry"]["id"] == id { return v["entry"].clone() } }
    }
    // Reply from Find on an older formatted approval, then swipe on a new acknowledgment.
    let rider = "**Orchard rider** approved.";
    let original = format!("\n  {rider}  \n74 € including the return.\n</in_reply_to>\nKeep private.");
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"d20","role":"assistant","text":original,"at":1700000041})).await.unwrap();
    let found = ask(&mut ws, 1, "find", json!({"thread":"t2","q":"orchard"})).await;
    let hit = s(&found["result"]["matches"][0], "msg");
    assert_eq!(hit, "d20");
    let page = ask(&mut ws, 2, "thread.entries", json!({"thread":"t2"})).await;
    let approval = page["result"]["entries"].as_array().unwrap().iter().find(|e| e["id"] == hit).unwrap();
    let receipt = "Thanks, I will keep the booking with the private paperwork.";
    for (to, quote, line, id, body) in [
        (hit, original.as_str(), rider, "reply-find", "FINCH-6. One visit confirmed at 74 credits."),
        ("receipt:0:5701c78b", receipt, receipt, "reply-swipe", "Does that cover the banner too?"),
    ] {
        let source = if to == hit { approval.clone() } else {
            hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":to,"role":"assistant","text":quote,"at":now_ms()/1000})).await.unwrap();
            pushed(&mut live, to).await
        };
        assert_eq!(source["text"], quote);
        let sent = ask(&mut ws, 2, "message.send", json!({"thread":"t2","clientId":id,"text":body,"replyTo":{"id":source["id"],"text":source["text"]}})).await;
        assert_eq!(sent["ok"], true, "{sent}");
        let push = pushed(&mut live, id).await;
        let page = ask(&mut ws, 3, "thread.entries", json!({"thread":"t2"})).await;
        let rows = page["result"]["entries"].as_array().unwrap();
        assert_eq!(rows.iter().find(|e| e["id"] == to).unwrap()["text"], quote);
        for e in [&sent["result"]["entry"], &push, rows.iter().find(|e| e["id"] == id).unwrap()] {
            assert_eq!(e["id"], id); assert_eq!(e["kind"], "user"); assert_eq!(e["text"], body);
            assert_eq!(e["replyTo"], json!({"id":to,"quote":line}));
        }
    }
    // The quote kept for the agent belongs only to the original in Find.
    let found = ask(&mut ws, 4, "find", json!({"thread":"t2","q":"orchard"})).await;
    let hits = &found["result"]["matches"];
    assert_eq!(found["result"]["total"], 1); assert_eq!(hits[0]["msg"], "d20");
    // A block already in the text, even with no body. A later image update replaces the same entry.
    let block = crate::session::composer::reply_block("d20", rider);
    let r = ask(&mut ws, 5, "message.send", json!({"thread":"t2","clientId":"reply-block","text":block})).await;
    assert_eq!(r["ok"], true, "{r}");
    let first = pushed(&mut live, "reply-block").await;
    assert_eq!(r["result"]["entry"]["clientId"], "reply-block");
    hub.commit(&json!({"$":"MessageAttached","thread":"t2","msg":"reply-block","attachments":[{"id":"image"}],"at":now_ms()/1000})).await.unwrap();
    let update = pushed(&mut live, "reply-block").await;
    assert_eq!(update["attachments"][0]["id"], "image");
    for e in [&r["result"]["entry"], &first, &update] {
        assert_eq!(e["text"], ""); assert_eq!(e["replyTo"], json!({"id":"d20","quote":rider}));
    }
    assert_eq!(ask(&mut ws, 6, "message.send", json!({"thread":"t2","text":"","replyTo":{"id":"d20","text":rider}})).await["ok"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_client_id_retries_only_in_its_thread() {
    let (hub, port) = up("reply-retry").await;
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let mut sent = vec![];
    for (th, body, to, quote) in [("t1", "Blue", "first", "Sky"), ("t2", "Green", "second", "Grass")] {
        let p = json!({"thread":th,"clientId":"same-reply","text":body,"replyTo":{"id":to,"text":quote}});
        let r = ask(&mut ws, 1, "message.send", p.clone()).await;
        let e = &r["result"]["entry"];
        assert_eq!(e["text"], body, "{r}"); assert_eq!(e["replyTo"], json!({"id":to,"quote":quote}));
        sent.push((p, e.clone()));
    }
    assert_eq!(ask(&mut ws, 2, "message.send", json!({"thread":"missing","clientId":"same-reply","text":"Blue"})).await["ok"], false);
    // Both results must still be there after the second send, even on a new socket.
    let mut again = open(port, "&enc=json").await; next(&mut again).await;
    for (p, e) in sent {
        assert_eq!(ask(&mut again, 2, "message.send", p.clone()).await["result"]["entry"], e);
        let page = entries(&hub, &p).await.unwrap();
        let rows: Vec<_> = page["entries"].as_array().unwrap().iter().filter(|x| x["id"] == "same-reply").collect();
        assert_eq!(rows.len(), 1); assert_eq!(rows[0]["text"], e["text"]); assert_eq!(rows[0]["replyTo"], e["replyTo"]);
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_subscriptions_push_completed_entries_turns_and_list_changes() {
    let (hub, port) = up("subs").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let lists = ask(&mut ws, 1, "subscribe", json!({"topic":"lists"})).await["result"]["sub"].as_u64().unwrap();
    let thr = ask(&mut ws, 2, "subscribe", json!({"topic":"thread","thread":"t1"})).await["result"]["sub"].as_u64().unwrap();
    assert_eq!(ask(&mut ws, 3, "subscribe", json!({"topic":"thread","thread":"zz"})).await["ok"], false);
    hub.commit(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":1700000100})).await.unwrap();
    let mut got = vec![]; for _ in 0..2 { got.push(next(&mut ws).await) }
    assert!(got.iter().any(|v| v["k"] == "turn" && v["sub"] == thr && v["state"] == "working"), "{got:?}");
    assert!(got.iter().any(|v| v["k"] == "thread" && v["sub"] == lists && v["thread"]["state"] == "asking"), "an open ask outranks a running turn: {got:?}");
    // A completed block can precede a tool, even while the next block is streaming.
    hub.live_delta("t1", "Hel").await.unwrap();
    hub.live_end("t1").await.unwrap();
    hub.live_delta("t1", "Unfinished").await.unwrap();
    hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m9","role":"assistant","text":"Hello","at":1700000101})).await.unwrap();
    hub.commit(&json!({"$":"ActivityLogged","thread":"t1","act":"a9","tone":"tool","kind":"Bash","summary":"pwd","at":1700000102})).await.unwrap();
    async fn posted(ws: &mut Ws) -> Value {
        loop {
            let v = next(ws).await;
            assert_ne!(v["k"], "text", "{v}");
            if v["k"] == "entry" {
                assert!(v["entry"]["live"].is_null() && v["entry"]["replaces"].is_null(), "{v}");
                return v["entry"].clone()
            }
        }
    }
    let first = posted(&mut ws).await;
    assert_eq!((&first["id"], &first["text"]), (&json!("m9"), &json!("Hello")));
    assert_eq!(posted(&mut ws).await["kind"], "tool");
    hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m11","role":"assistant","text":"All done","at":1700000103})).await.unwrap();
    hub.live_end("t1").await.unwrap();
    assert_eq!(posted(&mut ws).await["text"], "All done");
    let mut fresh = open(port, "&enc=json").await; next(&mut fresh).await;
    let page = ask(&mut fresh, 1, "thread.open", json!({"thread":"t1"})).await;
    let ids: Vec<_> = page["result"]["entries"].as_array().unwrap().iter()
        .filter(|e| e["kind"] != "ask").map(|e| s(e,"id")).collect();
    assert_eq!(ids, ["m1", "m2", "a1", "m9", "a9", "m11"]);
    // a new thread and a project reach the lists subscription
    hub.commit(&json!({"$":"ThreadCreated","id":"t9","project":"p2","title":"Brand new","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000200})).await.unwrap();
    let n = loop { let v = next(&mut ws).await; if v["k"] == "thread" && v["thread"]["id"] == "t9" { break v } }; assert_eq!(n["sub"], lists);
    hub.commit(&json!({"$":"ThreadDeleted","id":"t9","at":1700000201})).await.unwrap();
    let g = loop { let v = next(&mut ws).await; if v["k"] == "thread.removed" { break v } }; assert_eq!(g["id"], "t9");
    assert_eq!(ask(&mut ws, 4, "unsubscribe", json!({"sub":thr})).await["ok"], true);
    hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m10","role":"user","text":"quiet","at":1700000300})).await.unwrap();
    hub.commit(&json!({"$":"ThreadCreated","id":"t10","project":"p2","title":"x","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000301})).await.unwrap();
    let v = loop { let v = next(&mut ws).await; if v["k"] == "thread" || v["k"] == "entry" { break v } }; assert_eq!(v["k"], "thread", "no entry push after unsubscribing the thread: {v}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_an_answered_ask_reaches_the_thread_subscription_whole() {
    let (hub, port) = up("askclosed").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let thr = ask(&mut ws, 1, "subscribe", json!({"topic":"thread","thread":"t1"})).await["result"]["sub"].as_u64().unwrap();
    assert_eq!(ask(&mut ws, 2, "ask.answer", json!({"ask":"q1","answer":"decline"})).await["ok"], true);
    let v = loop { let v = next(&mut ws).await; if v["k"] == "entry" && v["entry"]["kind"] == "ask" { break v } };
    assert_eq!(v["sub"], thr); let a = &v["entry"]["ask"];
    assert_eq!((a["id"].as_str(), a["state"].as_str(), a["answered"].as_str()), (Some("q1"), Some("answered"), Some("decline")), "{v}");
    assert!(a["question"].as_str().unwrap().contains("rm -rf x"), "the question stays: {v}"); assert_eq!(a["options"][0]["id"], "accept");
    assert_eq!(v["entry"]["id"], "ask:q1", "the same entry id as when it opened"); let _ = hub;
}

/// A send whose answer was lost comes again under its id: at once on another line, after the first is done, and after a restart (which forgets `SENT`).
/// Every time the hub answers with the message it has, keeps one copy of the picture.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_send_with_a_picture_asked_again_is_one_message() {
    use base64::Engine;
    let (hub, port) = up("sent-once").await;
    let (mut a, mut b) = (open(port, "&enc=json").await, open(port, "&enc=json").await); next(&mut a).await; next(&mut b).await;
    let data = base64::engine::general_purpose::STANDARD.encode([0x89u8, b'P', b'N', b'G', 13, 10, 26, 10, 1, 2]);
    let p = json!({"thread":"t2","text":"look [Image 1]","clientId":"once-1","attachments":[{"name":"p.png","mime":"image/png","data":data}]});
    let (x, y) = tokio::join!(ask(&mut a, 1, "message.send", p.clone()), ask(&mut b, 1, "message.send", p.clone()));
    assert_eq!((&x["ok"], &x["result"]["entry"]), (&json!(true), &y["result"]["entry"]), "{x} {y}");
    let files = || std::fs::read_dir(hub.cfg.home.join("attachments/t2")).unwrap().count();
    assert_eq!(files(), 1, "the two at once");
    forget_sent(&hub);
    let z = ask(&mut a, 2, "message.send", p.clone()).await;
    assert_eq!(files(), 1, "after a restart");
    for k in ["id", "clientId", "kind", "text", "attachments"] { assert_eq!(z["result"]["entry"][k], x["result"]["entry"][k], "{k}: {z}") }
    let id = z["result"]["entry"]["attachments"][0]["id"].clone();
    assert_eq!(ask(&mut a, 3, "attachment.get", json!({"id":id})).await["ok"], true, "the picture it names is there");
    let posts = (0..hub.store.len()).filter(|i| { let l = hub.store.get(*i).unwrap(); l.contains("\"MessagePosted\"") && l.contains("once-1") }).count();
    assert_eq!(posts, 1);
    // the id names a message in its own thread only
    let other = ask(&mut a, 4, "message.send", json!({"thread":"t1","text":"look","clientId":"once-1"})).await;
    assert_eq!(other["result"]["entry"]["text"], "look", "{other}");
}
/// How often the log has the message `id` of `thread`.
fn posts(hub: &Hub, thread: &str, id: &str) -> usize { hub.store.all().iter().filter(|l| serde_json::from_str::<Value>(l).is_ok_and(|v| v["$"] == "MessagePosted" && v["thread"] == thread && v["msg"] == id)).count() }
/// The hub was restarted: only what is on disk is known.
fn restarted(hub: &Hub) { forget_sent(hub); posted::forget(hub) }
/// 200 newer rows that name the ids too, in two threads.
async fn newer(hub: &Arc<Hub>, n: usize) { for i in 0..200 { hub.commit(&json!({"$":"MessagePosted","thread":if i % 4 == 0 { "t1" } else { "t2" },"msg":format!("row{n}-{i}"),"role":"assistant","text":"far-1 far-2","at":1700000400 + i})).await.unwrap(); } }

/// What the log says a thread was made with: [[provider, model, env], the approval levels set ([runtime, interaction]), its effort and speed].
fn made_with(hub: &Hub, th: &str) -> Value {
    let (mut made, mut modes, mut set) = (Value::Null, vec![], vec![]);
    for l in hub.store.all() { let v: Value = serde_json::from_str(&l).unwrap(); match s(&v, "$") {
        "ThreadCreated" if v["id"] == th => made = json!([v["provider"], v["model"], v["env"]]),
        "ModesSet" if v["id"] == th => modes.push(json!([v["runtime"], v["interaction"]])),
        "SettingSet" if s(&v, "key") == format!("effort.{th}") || s(&v, "key") == format!("speed.{th}") => set.push(v["value"].clone()), _ => {} } }
    json!([made, modes, set])
}
/// What a phone does not name is what the desktop's new thread has: the same hub, the same settings, `thread.create` asked both ways and read back from the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_phones_new_thread_starts_as_the_desktops_does() {
    let (h, port) = up("phone-defaults").await; let hub = h.hub.clone(); crate::commands::start(hub.clone());
    // the person's own settings
    for (k, v) in [("agent.provider", "codex"), ("agent.model", "gpt-6")] { hub.commit(&json!({"$":"SettingSet","key":k,"value":v,"at":1})).await.unwrap(); }
    let of = |th: &str| made_with(&hub, th);
    let (mut desk, _) = h.connect(true); let (mut ws, mut n) = (open(port, "&enc=json").await, 0); next(&mut ws).await;
    for project in ["p1", "p2", "chats"] {
        let d = rpc(&hub, &mut desk, "thread.create", json!({"project":project,"title":"New thread"})).await.unwrap(); let want = of(s(&d, "thread"));
        assert_eq!((&want[1], &want[2]), (&json!([]), &json!([])), "the desktop sets no level of its own: full access, state/mod.rs `runtime`");
        // an app that names nothing, and every app before it: `permission` is no choice
        for p in [json!({}), json!({"permission":"ask"}), json!({"permission":"auto"}), json!({"permission":"ask","runtime":"","effort":"","speed":""})] {
            let mut q = p.clone(); q["project"] = json!(project); n += 1; q["clientId"] = json!(format!("D-{n}"));
            let r = ask(&mut ws, n, "thread.create", q).await; assert_eq!(r["ok"], true, "{r}");
            let th = s(&r["result"]["thread"], "id").to_string(); assert_eq!(of(&th), want, "{project} {p}");
        }
    }
    // what was picked by hand stands, whatever the old `permission` says, and a try again that names nothing raises nothing
    for (i, runtime) in ["approval-required", "auto-accept-edits", "auto", "full-access"].into_iter().enumerate() { for permission in ["ask", "auto"] {
        n += 1; let id = format!("E-{i}-{permission}");
        let r = ask(&mut ws, n, "thread.create", json!({"project":"p1","permission":permission,"runtime":runtime,"provider":"claude","model":"","effort":"high","clientId":id})).await; assert_eq!(r["ok"], true, "{r}");
        let th = s(&r["result"]["thread"], "id").to_string(); let want = json!([["claude", "", "worktree"], [[runtime, "default"]], ["high"]]); assert_eq!(of(&th), want);
        n += 1; ask(&mut ws, n, "thread.create", json!({"project":"p1","permission":permission,"clientId":id})).await; assert_eq!(of(&th), want, "asked again");
    } }
    // the picker's "default" model is a pick, not the model in Settings
    n += 1; let r = ask(&mut ws, n, "thread.create", json!({"project":"p1","model":""})).await; assert_eq!(r["result"]["thread"]["model"], "", "{r}");
    // a level the hub does not know is refused before there is a thread: it would have been full access
    let made = hub.store.len(); n += 1; let r = ask(&mut ws, n, "thread.create", json!({"project":"p1","runtime":"read-only"})).await; assert_eq!(r["ok"], false, "{r}"); assert_eq!(hub.store.len(), made);
    // the New thread screen's picker says the same before Start
    for (p, on) in [(json!({}), "full-access"), (json!({"provider":"codex"}), "full-access"), (json!({"runtime":"approval-required"}), "approval-required"), (json!({"runtime":"auto"}), "auto")] {
        n += 1; let r = ask(&mut ws, n, "thread.picker", p.clone()).await; let sec = r["result"]["picker"]["sections"].as_array().unwrap().iter().find(|x| x["action"] == "runtime").unwrap().clone();
        assert_eq!(sec["choices"].as_array().unwrap().iter().filter(|c| c["on"] == true).map(|c| s(c, "value")).collect::<Vec<_>>(), [on], "{p}");
    }
}

/// The phone's model picker: every agent's models come in one answer, looking at another agent's changes nothing, a star is no switch, and Set is one request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_phone_browses_every_agent_and_sets_a_model_in_one_request() {
    let (h, port) = up("phone-model-set").await; let hub = h.hub.clone(); crate::commands::start(hub.clone());
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let r = ask(&mut ws, 1, "thread.create", json!({"project":"p1","provider":"claude","model":"opus"})).await; let th = s(&r["result"]["thread"], "id").to_string();
    async fn said(hub: &Arc<Hub>, th: &str) -> (String, String) { let g = hub.model().await; let t = &g.threads[th]; (t.provider.to_string(), t.model.to_string()) }
    let n = hub.store.len();
    let r = ask(&mut ws, 2, "thread.picker", json!({"thread":th})).await; let agents = &r["result"]["picker"]["agents"];
    assert!(agents["claude"]["models"].as_array().is_some_and(|m| !m.is_empty()) && agents["codex"].is_object(), "{agents}");
    let r = ask(&mut ws, 3, "thread.picker", json!({"thread":th,"provider":"codex","model":"","effort":"high"})).await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!(hub.store.len(), n, "looking writes nothing");
    let r = ask(&mut ws, 4, "models.favorite", json!({"provider":"codex","model":"gpt-x","on":true})).await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!(said(&hub, &th).await, ("claude".into(), "opus".into()), "a star is no switch");
    let r = ask(&mut ws, 5, "thread.model", json!({"thread":th,"provider":"codex","model":"","effort":"high","speed":"fast","runtime":"auto"})).await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!(said(&hub, &th).await.0, "codex");
    assert_eq!((hub.setting(&format!("effort.{th}")).await, hub.setting(&format!("speed.{th}")).await), (Some("high".into()), Some("fast".into())));
    let level = hub.store.range(n, hub.store.len()).unwrap().iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["$"] == "ModesSet" && e["id"] == th.as_str()).last(); assert_eq!(level.unwrap()["runtime"], "auto");
    // the same agent: "" is the model's own effort, and what is not named stays
    let r = ask(&mut ws, 6, "thread.model", json!({"thread":th,"provider":"codex","model":"","effort":""})).await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!((hub.setting(&format!("effort.{th}")).await.unwrap_or_default(), hub.setting(&format!("speed.{th}")).await), (String::new(), Some("fast".into())));
    let r = ask(&mut ws, 7, "thread.model", json!({"thread":th,"provider":"codex","model":"","runtime":"read-only"})).await; assert_eq!(r["ok"], false, "{r}");
}

/// Someone whose organization gives them no shell here gains nothing from the default: approvals stay on, and the picker says so. Signed out, nothing is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_restricted_persons_new_thread_from_a_phone_still_asks() {
    use crate::enterprise::{policy, write_secrets};
    let (h, port) = up("phone-restricted").await; let hub = h.hub.clone(); crate::commands::start(hub.clone());
    let home = hub.cfg.home.clone(); write_secrets(&home, &serde_json::from_value(json!({"url":"https://example.com","token":"t"})).unwrap()).unwrap();
    let seat = |tier| { let me = policy::MePolicyHints { role: "engineer".into(), seat_tier: Some(tier), ..Default::default() }; policy::set_active(&home, policy::resolve_policy(Some(&me), None, 100)); };
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let on = |r: &Value| r["result"]["picker"]["sections"].as_array().unwrap().iter().find(|x| x["action"] == "runtime").unwrap()["choices"].as_array().unwrap().iter().find(|c| c["on"] == true).unwrap()["value"].clone();
    for (i, (tier, level, shown)) in [(policy::SeatTier::BotOnly, json!([["approval-required", "default"]]), "approval-required"), (policy::SeatTier::EnterpriseFull, json!([]), "full-access")].into_iter().enumerate() {
        seat(tier); let n = i as u64 * 10;
        for (k, p) in [json!({"project":"p1"}), json!({"project":"p1","permission":"ask"}), json!({"project":"p1","permission":"auto"})].into_iter().enumerate() {
            let r = ask(&mut ws, n + k as u64 + 1, "thread.create", p).await; assert_eq!(made_with(&hub, s(&r["result"]["thread"], "id"))[1], level, "{r}");
        }
        let r = ask(&mut ws, n + 5, "thread.picker", json!({})).await; assert_eq!(on(&r), shown);
    }
    policy::set_revoked(&home, "HTTP 401"); let n = hub.store.len();
    let r = ask(&mut ws, 99, "thread.create", json!({"project":"p1"})).await; assert_eq!(r["ok"], false, "{r}"); assert_eq!(hub.store.len(), n);
}

/// The second look at an Enterprise page after the sign-in ended says so, as the first did; what is no plain read stays a refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn an_ended_enterprise_sign_in_is_told_in_the_pages_own_shape() {
    use crate::enterprise::{policy, write_secrets};
    let (h, port) = up("phone-ended").await; let home = h.hub.cfg.home.clone();
    write_secrets(&home, &serde_json::from_value(json!({"url":"https://example.com","token":"t"})).unwrap()).unwrap();
    policy::set_revoked(&home, "HTTP 401");
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    for (i, op) in ["teams.overview", "orders.list", "libraries.get", "home.get"].into_iter().enumerate() {
        let r = ask(&mut ws, i as u64 + 1, "enterprise", json!({"op":op})).await; let a = &r["result"];
        assert_eq!((&r["ok"], a["state"].as_str(), &a["http"], a["op"].as_str(), a["data"].is_null()), (&json!(true), Some("signed_out"), &json!(401), Some(op), true), "{r}");
    }
    for (i, p) in [json!({"op":"orders.list","id":"1"}), json!({"op":"home.start"}), json!({"op":"orders.create"})].into_iter().enumerate() {
        let r = ask(&mut ws, 20 + i as u64, "enterprise", p).await; assert_eq!((&r["ok"], r["result"].is_null()), (&json!(false), true), "{r}");
    }
    let r = ask(&mut ws, 30, "thread.create", json!({"project":"p1"})).await; assert_eq!((&r["ok"], r["errorCode"].as_str()), (&json!(false), Some("enterprise_session_revoked")), "{r}");
}

/// The first part of a phone send records an open range. If that write is cut,
/// the completed post's exact position must still survive a restart.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry88_phone_post_survives_a_short_note() {
    use crate::store::short_write;
    if !short_write::child() { return }
    let (hub, port) = up("sent-full").await;
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    let file = hub.cfg.home.join("sent-ids");
    let cap = short_write::limit(8);
    posted::note(&hub, "t2", "far-1").await;
    drop(cap);
    let cut = std::fs::metadata(&file).unwrap().len();
    assert!(cut < 39);
    let p = json!({"thread":"t2","text":"keep once","clientId":"far-1"});
    assert_eq!(ask(&mut ws, 1, "message.send", p.clone()).await["ok"], true);
    assert_eq!(posts(&hub, "t2", "far-1"), 1);
    let bytes = std::fs::metadata(&file).unwrap().len();
    newer(&hub, 0).await;
    restarted(&hub);
    let found = posted::find(&hub, "t2", "far-1").await.is_some();
    let retry = ask(&mut ws, 2, "message.send", p).await;
    let count = posts(&hub, "t2", "far-1");
    eprintln!("R88phone note={cut} file={bytes} found={found} posts={count}");
    assert_eq!(retry["ok"], true);
    assert_eq!((found, count), (true, 1));
}

/// The answer was lost and the thread went on for long: a second try is the message the thread has (posted.rs), without reading the thread however far
/// back it is, also after a restart, and with one copy of its picture. The id is another message in another thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_second_try_after_many_rows_is_the_message_already_there() {
    use base64::Engine;
    let (hub, port) = up("sent-again").await; let mut a = open(port, "&enc=json").await; next(&mut a).await;
    let data = base64::engine::general_purpose::STANDARD.encode([0x89u8, b'P', b'N', b'G', 13, 10, 26, 10, 1, 2]);
    let photo = json!({"thread":"t2","text":"look","clientId":"far-1","attachments":[{"name":"p.png","mime":"image/png","data":data}]});
    let text = json!({"thread":"t2","text":"words","clientId":"far-2"});
    let first = [ask(&mut a, 1, "message.send", photo.clone()).await, ask(&mut a, 2, "message.send", text.clone()).await];
    for round in 0..3u64 {
        newer(&hub, round as usize).await; if round == 0 { forget_sent(&hub) } else { restarted(&hub) }
        let read = hub.store.range_lines(); assert!(posted::find(&hub, "t2", "far-1").await.is_some()); assert!(hub.store.range_lines() - read < 20, "one line, not the thread (the hub's own work may read a few beside it)");
        for (i, p) in [&photo, &text].into_iter().enumerate() {
            let z = ask(&mut a, 10 + round * 2 + i as u64, "message.send", p.clone()).await;
            for k in ["id", "clientId", "kind", "text", "attachments"] { assert_eq!(z["result"]["entry"][k], first[i]["result"]["entry"][k], "{k}: {z}") }
        }
    }
    assert_eq!((posts(&hub, "t2", "far-1"), posts(&hub, "t2", "far-2")), (1, 1));
    assert_eq!(std::fs::read_dir(hub.cfg.home.join("attachments/t2")).unwrap().count(), 1, "one copy of the picture");
    let other = ask(&mut a, 30, "message.send", json!({"thread":"t1","text":"other","clientId":"far-1"})).await;
    assert_eq!((other["result"]["entry"]["text"].as_str(), posts(&hub, "t1", "far-1")), (Some("other"), 1), "{other}");
}
/// Killed after the note: before the post the message is posted now, after it it is found; each stands once, also when asked a third time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_hub_killed_around_the_post_has_the_message_once() {
    let (hub, port) = up("sent-killed").await; let mut a = open(port, "&enc=json").await; next(&mut a).await;
    posted::note(&hub, "t2", "far-1").await; posted::note(&hub, "t2", "far-2").await;
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"far-2","role":"user","text":"words","at":1700000300})).await.unwrap();
    assert_eq!((posts(&hub, "t2", "far-1"), posts(&hub, "t2", "far-2")), (0, 1));
    for round in 0..2u64 {
        restarted(&hub); newer(&hub, round as usize).await;
        let read = hub.store.range_lines(); let there = posted::find(&hub, "t2", "far-1").await.is_some();
        assert!(there == (round > 0) && hub.store.range_lines() - read < 20, "read up to the restart, not the rows since");
        for (i, id) in ["far-1", "far-2"].into_iter().enumerate() {
            let z = ask(&mut a, 1 + round * 2 + i as u64, "message.send", json!({"thread":"t2","text":"words","clientId":id})).await;
            assert_eq!((z["result"]["entry"]["id"].as_str(), z["result"]["entry"]["text"].as_str()), (Some(id), Some("words")), "{z}");
            assert_eq!(posts(&hub, "t2", id), 1, "{id}, round {round}");
        }
    }
}
/// A message the person removed is not posted again by a late second try.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_removed_message_does_not_come_back_by_a_second_try() {
    let (hub, port) = up("sent-removed").await; let mut a = open(port, "&enc=json").await; next(&mut a).await;
    let p = json!({"thread":"t2","text":"words","clientId":"far-1"}); ask(&mut a, 1, "message.send", p.clone()).await;
    hub.commit(&json!({"$":"MessageDeleted","thread":"t2","msg":"far-1","role":"user","at":1700000300})).await.unwrap(); restarted(&hub);
    let z = ask(&mut a, 2, "message.send", p).await; assert_eq!(z["ok"], true, "{z}");
    assert_eq!(posts(&hub, "t2", "far-1"), 1); assert!(hub.tail("t2", 128).await.iter().all(|r| r.id != "far-1"));
}
/// Two second tries at the same moment, on two lines, for a message noted and never posted, and for one that is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn two_second_tries_at_once_are_one_message() {
    let (hub, port) = up("sent-both").await; let mut a = open(port, "&enc=json").await; next(&mut a).await; let mut b = open(port, "&enc=json").await; next(&mut b).await;
    posted::note(&hub, "t2", "far-1").await; ask(&mut a, 1, "message.send", json!({"thread":"t2","text":"words","clientId":"far-2"})).await; newer(&hub, 0).await;
    for (n, id) in [(2, "far-1"), (3, "far-2")] {
        restarted(&hub); let p = json!({"thread":"t2","text":"words","clientId":id});
        let (x, y) = tokio::join!(ask(&mut a, n, "message.send", p.clone()), ask(&mut b, n, "message.send", p));
        assert_eq!((x["result"]["entry"]["id"].as_str(), y["result"]["entry"]["id"].as_str(), posts(&hub, "t2", id)), (Some(id), Some(id), 1), "{x} {y}");
    }
}
/// Start pressed again after a lost answer, with the same clientId: the thread already made, with its first message once, and `text`: what that message says
/// (the hub's own `thread.create`, commands/plan.rs). One after the other, with other words, at the same moment, after a restart, after a try that failed, after
/// one that ended before the message, and after the thread was deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thread_started_twice_by_a_phone_is_one_thread() {
    use std::sync::atomic::Ordering::Relaxed;
    let (hub, port) = up("start-twice").await; crate::commands::start(hub.clone());
    let mut a = open(port, "&enc=json").await; next(&mut a).await; let mut b = open(port, "&enc=json").await; next(&mut b).await;
    let made = || hub.store.all().iter().filter(|l| l.contains("\"ThreadCreated\"")).count(); let old = made();
    let p = |id: &str, text: &str| json!({"project":"p1","env":"local","permission":"ask","text":text,"clientId":id});
    let th = |r: &Value| { assert_eq!(r["ok"], true, "{r}"); r["result"]["thread"]["id"].as_str().unwrap().to_string() };
    let r = ask(&mut a, 1, "thread.create", p("N-1", "first")).await; let x = th(&r); assert!(r["result"].get("text").is_none(), "made by this call: {r}");
    let r = ask(&mut a, 2, "thread.create", p("N-1", "first")).await; assert_eq!((th(&r), &r["result"]["text"]), (x.clone(), &json!("first")));
    let mut q = p("N-1", "other words"); q["project"] = json!("p2"); // the id alone decides
    let r = ask(&mut a, 3, "thread.create", q).await; assert_eq!((th(&r), &r["result"]["text"]), (x.clone(), &json!("first")));
    assert_eq!((made() - old, posts(&hub, &x, "N-1")), (1, 1));
    // what the person chose since stands, also after a restart
    hub.commit(&json!({"$":"ModesSet","id":x,"runtime":"full-access","interaction":"default","at":1700000300})).await.unwrap();
    restarted(&hub); crate::commands::start(hub.clone());
    let r = ask(&mut a, 4, "thread.create", p("N-1", "first")).await; assert_eq!((th(&r), &r["result"]["text"]), (x.clone(), &json!("first")));
    assert_eq!((made() - old, posts(&hub, &x, "N-1")), (1, 1), "after a restart");
    let modes = hub.store.all().iter().rev().find(|l| l.contains("\"ModesSet\"") && l.contains(&x)).cloned().unwrap(); assert!(modes.contains("full-access"), "{modes}");
    let (r, s) = tokio::join!(ask(&mut a, 5, "thread.create", p("N-2", "both")), ask(&mut b, 5, "thread.create", p("N-2", "both")));
    let y = th(&r); assert_eq!(th(&s), y); assert_ne!(x, y); assert_eq!((made() - old, posts(&hub, &y, "N-2")), (2, 1), "at the same moment");
    // no thread was made: the next try makes it
    hub.fail_writes.store(true, Relaxed); let r = ask(&mut a, 6, "thread.create", p("N-3", "full disk")).await; assert_eq!(r["ok"], false, "{r}");
    hub.fail_writes.store(false, Relaxed); assert_eq!(made() - old, 2);
    let r = ask(&mut a, 7, "thread.create", p("N-3", "full disk")).await; assert!(r["result"].get("text").is_none()); let z = th(&r); assert_eq!((made() - old, posts(&hub, &z, "N-3")), (3, 1), "after one that failed");
    // made without words (or the hub ended before its message): a try with none says so, one with words sends them
    let w = th(&ask(&mut a, 8, "thread.create", p("N-4", "")).await);
    let r = ask(&mut a, 9, "thread.create", p("N-4", "")).await; assert_eq!((th(&r), &r["result"]["text"], posts(&hub, &w, "N-4")), (w.clone(), &json!(""), 0));
    let r = ask(&mut a, 10, "thread.create", p("N-4", "late")).await; assert_eq!((th(&r), &r["result"]["text"]), (w.clone(), &json!("late"))); assert_eq!((made() - old, posts(&hub, &w, "N-4")), (4, 1));
    // deleted meanwhile: that one stays deleted, Start makes a new one, once
    hub.commit(&json!({"$":"ThreadDeleted","id":w,"at":1700000400})).await.unwrap();
    let v = th(&ask(&mut a, 11, "thread.create", p("N-4", "new")).await); assert_ne!(v, w);
    assert_eq!(th(&ask(&mut a, 12, "thread.create", p("N-4", "new")).await), v); assert_eq!((made() - old, posts(&hub, &v, "N-4"), posts(&hub, &w, "N-4")), (5, 1, 1));
}
/// Feature `attachPictures`: a picture that went up through /attach before its message is, to the agent and to every reader, the picture a message carries.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_picture_sent_up_before_its_message_is_the_same_to_the_agent() {
    use base64::Engine; use tokio::io::{AsyncReadExt, AsyncWriteExt}; use crate::agents::inputs;
    let (hub, port) = up("waits").await; crate::files::imgroutes::start(&hub); let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let up = |thread: &'static str, key: &'static str, q: String, body: Vec<u8>| async move {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("POST /attach?thread={thread}&key={key}&name=a%20b&{q}&token=tok HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await.unwrap();
        s.write_all(&body).await.unwrap(); let mut out = String::new(); s.read_to_string(&mut out).await.unwrap();
        let (head, j) = out.split_once("\r\n\r\n").unwrap(); (head[9..12].to_string(), serde_json::from_str::<Value>(j).unwrap())
    };
    let png: Vec<u8> = [0x89, b'P', b'N', b'G', 13, 10, 26, 10].into_iter().chain((0..4000u32).map(|i| (i % 251) as u8)).collect(); let (n, k) = (png.len(), "00112233445566aa");
    let named = |k: &str| json!({"key":k,"name":"a b","mime":"image/png","bytes":n});
    let send = |id: &str, a: Value| json!({"thread":"t2","text":"look [Image 1] here","clientId":id,"attachments":[a]});
    assert_eq!(up("t2", k, format!("mime=image%2Fpng&of={n}&at=0"), png[..1000].to_vec()).await, ("200".into(), json!({"have":1000,"thread":"t2"})));
    let r = ask(&mut ws, 1, "message.send", send("new", named(k))).await; assert_eq!((r["ok"].as_bool(), r["errorCode"].as_str()), (Some(false), Some("attachment.gone")), "half a picture is not sent: {r}");
    assert_eq!(up("t2", k, format!("mime=image%2Fpng&of={n}&at=1000"), png[1000..].to_vec()).await.1["have"], n);
    assert!(!hub.cfg.home.join("attachments/t2").exists(), "it waits beside the threads' folders");
    // refused (an unknown thread has no uploads either), then sent, then the same send again
    assert_eq!(up("nope", k, format!("mime=image%2Fpng&of={n}&at=0"), vec![1]).await.0, "404");
    assert_eq!(ask(&mut ws, 2, "message.send", json!({"thread":"t1","text":"x","attachments":[named(k)]})).await["errorCode"], "attachment.gone", "its own thread only");
    let new = ask(&mut ws, 3, "message.send", send("new", named(k))).await; assert_eq!(new["ok"], true, "{new}");
    forget_sent(&hub); assert_eq!(ask(&mut ws, 4, "message.send", send("new", named(k))).await["result"]["entry"]["id"], "new");
    let old = ask(&mut ws, 5, "message.send", send("old", json!({"name":"a b","mime":"image/png","data":base64::engine::general_purpose::STANDARD.encode(&png)}))).await; assert_eq!(old["ok"], true, "{old}");
    assert_eq!(std::fs::read_dir(hub.cfg.home.join("attachments/t2")).unwrap().count(), 2, "one file each"); assert_eq!(crate::files::waiting::sweep(&hub.cfg.home, Duration::ZERO), 0, "none left waiting");
    // the two differ in the picture's random key and in nothing else
    let ok = old["result"]["entry"]["attachments"][0]["id"].as_str().unwrap()[3..19].to_string();
    let same = |v: &Value| { let mut v = v.clone(); v.as_object_mut().unwrap().retain(|k, _| !matches!(k.as_str(), "id" | "msg" | "clientId" | "at")); v.to_string().replace(&ok, k) };
    assert_eq!(same(&new["result"]["entry"]), same(&old["result"]["entry"]));
    let log = |kind: &str, id: &str| -> Value { (0..hub.store.len()).map(|i| hub.store.get(i).unwrap()).filter(|l| l.contains(&format!("\"{kind}\"")) && l.contains(&format!("\"{id}\""))).map(|l| serde_json::from_str(&l).unwrap()).next().unwrap() };
    for kind in ["MessagePosted", "TurnQueued"] { let (a, b) = (log(kind, "new"), log(kind, "old")); assert_eq!(same(&a), same(&b), "{kind}") }
    let (a, b) = (log("TurnQueued", "new"), log("TurnQueued", "old")); let (a, b) = (a["text"].as_str().unwrap(), b["text"].as_str().unwrap());
    let (ca, cb) = (json!({"c":inputs::claude_content(a)}), json!({"c":inputs::claude_content(b)})); assert_eq!(same(&ca), same(&cb));
    let sent: Vec<_> = ca["c"].as_array().unwrap().iter().filter(|x| x["type"] == "image").collect(); assert_eq!(sent.len(), 1);
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(sent[0]["source"]["data"].as_str().unwrap()).unwrap(), png, "the picture itself, whole");
    let ((ta, pa), (tb, pb)) = (inputs::driver_input(a.into()), inputs::driver_input(b.into())); // the agents that take text and files
    assert_eq!((ta, pa.iter().map(|p| std::fs::read(p).unwrap()).collect::<Vec<_>>()), (tb.replace(&ok, k), pb.iter().map(|p| std::fs::read(p).unwrap()).collect::<Vec<_>>())); assert_eq!(pa.len(), 1);
}
/// `turn.start` that answers with an error: before anything is written ("no"), or with the message in the log ("late", or still on its way there: "queued").
struct Refuses(Arc<Hub>);
impl RpcHandler for Refuses {
    fn methods(&self) -> &'static [&'static str] { &["turn.start"] }
    fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let e = json!({"$":"MessagePosted","thread":p["thread"],"msg":p["msg"],"role":"user","text":p["text"],"at":now_ms() / 1000}); let hub = self.0.clone();
            match s(p, "text") { "no" => {} "queued" => tokio::select! { biased; _ = hub.commit_many(std::slice::from_ref(&e)) => {} _ = std::future::ready(()) => {} }, _ => { hub.commit(&e).await.unwrap(); } }
            vec![json!({"t":"reply","id":id,"ok":false,"error":"the thread's agent stopped"})]
        })
    }
}
/// A refused message gives its picture back to the draft; one that stands in the log keeps it, whatever the answer was, and so does an earlier message with the same picture.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_refused_message_gives_back_only_its_own_picture() {
    let (hub, port) = up("refused").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let put = |k: &'static str| { let home = hub.cfg.home.clone(); async move {
        let q = move |n: &str| match n { "thread" => "t2", "key" => k, "name" => "p.png", "mime" => "image/png", "of" => "4", "at" => "0", _ => "" }.to_string();
        assert_eq!(crate::files::waiting::receive(&home, q, 4, &mut &b"\x89PNG"[..]).await.1["have"], 4); } };
    let send = |id: &str, text: &str, k: &str| json!({"thread":"t2","text":text,"clientId":id,"attachments":[{"key":k,"name":"p.png","mime":"image/png","bytes":4}]});
    let at = |k: &str| { let f = format!("{k}-p.png"); (hub.cfg.home.join("attachments/t2").join(&f).exists(), hub.cfg.home.join("attachments/.waiting/t2").join(&f).exists()) };
    let [a, b, c, d] = ["000000000000000a", "000000000000000b", "000000000000000c", "000000000000000d"]; for k in [a, b, c, d] { put(k).await }
    assert_eq!(ask(&mut ws, 1, "message.send", send("sent", "sent", d)).await["ok"], true); assert_eq!(at(d), (true, false));
    hub.register_rpc(Arc::new(Refuses(hub.hub.clone())));
    for (n, (text, k, want)) in [("no", a, (false, true)), ("late", b, (true, false)), ("queued", c, (true, false)), ("no", d, (true, false))].into_iter().enumerate() {
        let r = ask(&mut ws, 10 + n as u64, "message.send", send(&format!("r{n}"), text, k)).await; assert_eq!(r["ok"], false, "{r}"); assert_eq!(at(k), want, "{text} {k}");
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_images_are_stored_told_to_the_agent_and_read_back() {
    use base64::Engine; let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let (hub, port) = up("images").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 1, 2, 3, 4];
    let r = ask(&mut ws, 1, "message.send", json!({"thread":"t2","text":"see this","clientId":"img-1","attachments":[{"name":"a b.png","mime":"image/png","data":b64(&png)},{"name":"c.jpg","mime":"image/jpeg","data":b64(b"jpegbytes")}]})).await;
    assert_eq!(r["ok"], true, "{r}"); let e = &r["result"]["entry"]; assert_eq!((e["clientId"].as_str(), e["text"].as_str()), (Some("img-1"), Some("see this")));
    let at = e["attachments"].as_array().unwrap(); assert_eq!(at.len(), 2); assert_eq!((at[0]["name"].as_str(), at[0]["mime"].as_str(), at[0]["bytes"].as_u64()), (Some("a b.png"), Some("image/png"), Some(png.len() as u64)));
    let id = at[0]["id"].as_str().unwrap().to_string(); assert!(id.starts_with("t2~") && !id.contains('/') && id.ends_with("-a b.png"), "path-safe, with the file's own name: {id}");
    // the file is in the thread's attachments folder, private, and the agent is told its path while the message keeps the person's words
    let dir = hub.cfg.home.join("attachments").join("t2"); let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect(); assert_eq!(files.len(), 2);
    { use crate::plat::fs::PermissionsExt; assert_eq!(crate::plat::fs::mode_bits(files[0].metadata().unwrap().permissions().mode() & 0o777, 0o600), 0o600); }
    let log = (0..hub.store.len()).map(|i| hub.store.get(i).unwrap()).collect::<Vec<_>>();
    let posted: Value = serde_json::from_str(log.iter().rev().find(|l| l.contains("\"MessagePosted\"") && l.contains("img-1")).unwrap()).unwrap();
    let queued: Value = serde_json::from_str(log.iter().rev().find(|l| l.contains("\"TurnQueued\"") && l.contains("img-1")).unwrap()).unwrap();
    assert_eq!(posted["text"], "see this"); assert!(posted["attachments"].is_array());
    let told = queued["text"].as_str().unwrap();
    assert!(told.starts_with("see this\n\n[attachment: ") && told.contains(&dir.to_string_lossy().to_string()), "{queued}");
    // the agent gets the pictures themselves: its input reads the lines the phone's message ends with as image blocks, bytes and all
    let imgs = crate::agents::inputs::read_images(told);
    assert_eq!(imgs.iter().map(|i| i.0.as_str()).collect::<Vec<_>>(), ["image/png", "image/jpeg"], "{told}");
    assert_eq!((imgs[0].1.as_str(), imgs[1].1.as_str()), (b64(&png).as_str(), b64(b"jpegbytes").as_str()));
    assert_eq!(crate::agents::inputs::att_paths(told).len(), 2, "both lines are at the message's end, where the agent's input looks");
    // a thread read shows them, and attachment.get returns the bytes
    let en = ask(&mut ws, 2, "thread.entries", json!({"thread":"t2"})).await; let last = en["result"]["entries"].as_array().unwrap().iter().find(|x| x["id"] == "img-1").unwrap().clone();
    assert_eq!(last["attachments"].as_array().unwrap().len(), 2);
    let g = ask(&mut ws, 3, "attachment.get", json!({"id":id})).await; assert_eq!(g["result"]["mime"], "image/png");
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(g["result"]["data"].as_str().unwrap()).unwrap(), png);
    // refused: a path out of the folder, an unknown id, too many, a wrong type, bad base64, an empty message
    for bad in ["../x", "t2~../../token", "t2~", "t2", "t2~nope.png", "/etc/passwd", "t2/x~y"] { assert_eq!(ask(&mut ws, 9, "attachment.get", json!({"id":bad})).await["ok"], false, "{bad}") }
    let img = json!({"name":"x.png","mime":"image/png","data":b64(&png)});
    assert_eq!(ask(&mut ws, 10, "message.send", json!({"thread":"t2","text":"x","attachments":[img,img,img,img,img,img,img,img,img]})).await["ok"], false, "nine images");
    assert_eq!(ask(&mut ws, 11, "message.send", json!({"thread":"t2","text":"x","attachments":[{"name":"x.pdf","mime":"application/pdf","data":b64(&png)}]})).await["ok"], false);
    assert_eq!(ask(&mut ws, 12, "message.send", json!({"thread":"t2","text":"x","attachments":[{"name":"x.png","mime":"image/png","data":"!!!"}]})).await["ok"], false);
    assert_eq!(ask(&mut ws, 13, "message.send", json!({"thread":"t2","text":"","attachments":[]})).await["ok"], false);
    assert_eq!(ask(&mut ws, 14, "message.send", json!({"thread":"zz","text":"x","attachments":[img]})).await["ok"], false, "no files for an unknown thread");
    assert!(!hub.cfg.home.join("attachments").join("zz").exists());
    // an image-only message is a message
    assert_eq!(ask(&mut ws, 15, "message.send", json!({"thread":"t2","text":"","attachments":[img]})).await["ok"], true);
    // and a subscriber sees the images on the pushed entry
    ask(&mut ws, 16, "subscribe", json!({"topic":"thread","thread":"t2"})).await;
    ask(&mut ws, 17, "message.send", json!({"thread":"t2","text":"pushed","clientId":"img-2","attachments":[img]})).await;
    let v = loop { let v = next(&mut ws).await; if v["k"] == "entry" && v["entry"]["id"] == "img-2" { break v } };
    assert_eq!(v["entry"]["attachments"].as_array().unwrap().len(), 1); assert_eq!(v["entry"]["clientId"], "img-2");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn dictated_message_send_keeps_image_and_file_attachments() {
    use base64::Engine;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let (hub, port) = up("voice-images").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 9, 8, 7, 6];
    let voice = json!({"via":"command","stt":"parakeet-v2","conf":0.91,"doubt":["PA0"],"edited":false});
    let r = ask(&mut ws, 1, "message.send", json!({
        "thread":"t2",
        "text":"check this\n\n[attachment: /tmp/notes.pdf]",
        "clientId":"vimg-1",
        "voice":voice,
        "attachments":[{"name":"shot.png","mime":"image/png","data":b64(&png)}]
    })).await;
    assert_eq!(r["ok"], true, "{r}");
    let e = &r["result"]["entry"];
    assert_eq!(e["text"], "check this");
    assert_eq!(e["voice"]["via"], "command");
    assert_eq!(e["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(e["attached"].as_array().unwrap()[0]["path"], "/tmp/notes.pdf");
    let log = (0..hub.store.len()).map(|i| hub.store.get(i).unwrap()).collect::<Vec<_>>();
    let queued: Value = serde_json::from_str(log.iter().rev().find(|l| l.contains("\"TurnQueued\"") && l.contains("vimg-1")).unwrap()).unwrap();
    let told = queued["text"].as_str().unwrap();
    // Simulate Agents::turn_start wrapping agentText with voice metadata
    let meta = crate::voice::mark::Meta::of(&voice).unwrap();
    let wrapped = crate::voice::mark::wrap(told, &meta);
    let imgs = crate::agents::inputs::read_images(&wrapped);
    assert_eq!(imgs.len(), 1, "image must still be extracted after voice wrapping: {wrapped}");
    assert_eq!((imgs[0].0.as_str(), imgs[0].1.as_str()), ("image/png", b64(&png).as_str()));
    let paths = crate::agents::inputs::att_paths(&wrapped);
    assert_eq!(paths.len(), 2, "both uploaded file and image paths must stay at end: {wrapped}");
    assert_eq!(paths[0], "/tmp/notes.pdf");
    let (plain, parsed_voice) = crate::voice::mark::split(&wrapped);
    assert_eq!(parsed_voice.unwrap().via, "command");
    assert!(plain.starts_with("check this\n\n[attachment: /tmp/notes.pdf]\n[attachment: "), "{plain}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_exposes_plan_asks_and_plan_mode_state() {
    let extra = "{\"$\":\"ModesSet\",\"id\":\"t1\",\"runtime\":\"full-access\",\"interaction\":\"plan\",\"model\":\"\",\"at\":1700000050}\n{\"$\":\"AskOpened\",\"id\":\"qp1\",\"thread\":\"t1\",\"kind\":\"plan\",\"tool\":\"ExitPlanMode\",\"detail\":\"# Plan\\n1. Route USB\",\"options\":\"\",\"at\":1700000051}\n";
    let (hub, port) = up_with("planask", extra).await;
    let _policies = crate::statehost::start_unshared(hub.hub.clone());
    for _ in 0..200 {
        let ready = crate::statehost::with_state_of(&hub.hub, |st| {
            st.interaction.get("t1").map(String::as_str) == Some("plan")
                && st.asks.get("qp1").is_some_and(|(th, open)| th == "t1" && *open)
        }).unwrap_or(false);
        if ready { break }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let r = ask(&mut ws, 1, "thread.entries", json!({"thread":"t1"})).await;
    let plan_entry = r["result"]["entries"].as_array().unwrap().iter().find(|e| e["id"] == "ask:qp1").unwrap();
    assert_eq!(plan_entry["ask"]["kind"], "plan");
    assert_eq!(plan_entry["ask"]["head"], "Proposed plan");
    assert_eq!(plan_entry["ask"]["revise"], true);
    assert_eq!(plan_entry["ask"]["options"], json!([{"id":"implement","label":"Implement"},{"id":"dismiss","label":"Dismiss"}]));
    let r = ask(&mut ws, 2, "threads.list", json!({})).await;
    let t1 = r["result"]["threads"].as_array().unwrap().iter().find(|t| t["id"] == "t1").unwrap();
    assert_eq!(t1["planMode"]["interaction"], "plan");
    assert_eq!(t1["planMode"]["phase"], "pending");
    assert_eq!(t1["planMode"]["pending"], true);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_viewer_git_takes_commit_push_and_pr_only() {
    // the Diff header's two actions from a phone; Revert and anything else is refused before git is asked, and a browser may not ask at all
    let (_hub, port) = up("vgit").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    for a in ["revert", "", "init", "push"] { let r = ask(&mut ws, 1, "viewer.git", json!({"thread":"t2","action":a})).await; assert_eq!(r["ok"], false, "{a}: {r}"); }
    assert_eq!(ask(&mut ws, 2, "viewer.git", json!({"thread":"nope","action":"commit_push"})).await["ok"], false, "unknown thread");
    assert!(matches!(super::webpolicy::policy("viewer.git", &json!({"thread":"t2","action":"commit_push"})), super::webpolicy::Policy::Denied));
}

/// An upload over the cap: the client sends its whole body before it reads (as most do), and still gets the 413 and why, not a reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn an_oversized_upload_gets_its_413_after_sending_everything() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (hub, port) = up("cap").await; crate::files::imgroutes::start(&hub);
    hub.commit(&json!({"$":"SettingSet","key":"files.max.mb","value":"1","at":1700000500})).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let n = 24usize << 20; // 24 MB over a 1 MB cap
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(format!("POST /attach?thread=t1&key=k9&name=big.bin&token=tok HTTP/1.1\r\nHost: x\r\nContent-Type: application/octet-stream\r\nContent-Length: {n}\r\n\r\n").as_bytes()).await.unwrap();
    let chunk = vec![7u8; 1 << 20]; let mut sent = 0usize;
    while sent < n { if s.write_all(&chunk).await.is_err() { break } sent += chunk.len(); }
    let mut out = Vec::new(); let read = s.read_to_end(&mut out).await;
    let text = String::from_utf8_lossy(&out);
    assert!(read.is_ok(), "the answer was read, not reset ({sent} of {n} bytes sent): {read:?}");
    assert!(text.starts_with("HTTP/1.1 413"), "{text}"); assert!(text.contains("upload.cap"), "it says why: {text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_the_viewer_lists_boards_for_a_picker_and_split_takes_one_of_the_folder() {
    let (_hub, port) = up("viewboards").await;
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    // the viewer's files carry the picker's boards: none for a folder with no second board
    let r = ask(&mut ws, 3, "viewer.files", json!({"thread":"t1"})).await;
    if r["ok"] == true { assert_eq!(r["result"]["boards"], json!([]), "{r}"); }
    if r["ok"] == true { assert_eq!(r["result"]["sexcrandr"], true); }
    let missing = ask(&mut ws, 7, "sexcrandr.pane", json!({"thread":"t1","action":"poll","job":"missing"})).await;
    assert_eq!(missing["error"], "Unknown capture", "{missing}");
    // Split takes a picked board only from the thread's own folder
    let r = ask(&mut ws, 4, "viewer.watch", json!({"thread":"t1","kind":"split","board":"/etc/x.kicad_pcb"})).await; assert_eq!(r["ok"], false, "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crew_recovers_turns_missed_offline_without_opening_chats() {
    let (hub, port) = up_with("crew-reconnect", r#"{"$":"ThreadCreated","id":"ta","project":"","title":"A","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000040}
{"$":"ThreadCreated","id":"tb","project":"","title":"B","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000041}
{"$":"BotSet","id":"a","name":"A","thread":"ta","persona":"Reviewer","at":1700000042}
{"$":"BotSet","id":"b","name":"B","thread":"tb","persona":"Reviewer","at":1700000043}
"#).await;
    let _bots = crate::bots::start_recording(hub.hub.clone()).await;
    let pol = crate::statehost::start_unshared(hub.hub.clone());
    for _ in 0..500 { if pol.booted() { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert!(pol.booted());
    async fn directory(ws: &mut Ws) {
        let directory = ask(ws, 2, "bots.list", json!({})).await;
        assert_eq!(directory["ok"], true, "{directory}");
    }
    async fn crew(ws: &mut Ws, sub: &Value) -> HashMap<String, Value> {
        let mut rows = HashMap::new();
        while rows.len() < 2 {
            let frame = next(ws).await;
            if frame["k"] != "thread" { continue }
            assert_eq!(&frame["sub"], sub);
            assert!(frame.get("seq").is_none());
            let row = &frame["thread"];
            assert!(rows.insert(s(row, "id").to_owned(), row.clone()).is_none());
        }
        rows
    }
    for id in ["ta", "tb"] {
        hub.commit(&json!({"$":"TurnChanged","thread":id,"state":"running","at":1700000044})).await.unwrap();
    }
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    let shell = ask(&mut ws, 1, "shell.sync", json!({"open":[]})).await;
    directory(&mut ws).await;
    let rows = crew(&mut ws, &shell["result"]["sub"]).await;
    assert_eq!(rows["ta"]["state"], "working");
    assert_eq!(rows["tb"]["state"], "working");
    drop(ws);

    hub.commit(&json!({"$":"MessagePosted","thread":"ta","msg":"ma1","role":"assistant","text":"Done checking.","at":1700000045})).await.unwrap();
    hub.commit(&json!({"$":"TurnChanged","thread":"ta","state":"completed","at":1700000045})).await.unwrap();
    for _ in 0..200 {
        if crate::statehost::with_state_of(&hub.hub, |st| st.pebble.is_autosettle_unread("ta")).unwrap_or(false) { break }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(crate::statehost::with_state_of(&hub.hub, |st| st.pebble.is_autosettle_unread("ta")).unwrap_or(false), "unread assistant reply before reconnect");
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    let shell = ask(&mut ws, 1, "shell.sync", json!({"open":[],"have":shell["result"]["h"]})).await;
    directory(&mut ws).await;
    let rows = crew(&mut ws, &shell["result"]["sub"]).await;
    assert_eq!(rows["ta"]["state"], "idle");
    assert_eq!(rows["tb"]["state"], "working");
    assert!(crate::statehost::with_state_of(&hub.hub, |st| st.pebble.is_autosettle_unread("ta")).unwrap_or(false), "crew refresh must not mark unread bot chat read");
    assert!(hub.hub.setting("autosettle.read.ta").await.is_none());
    drop(ws);

    hub.commit(&json!({"$":"TurnChanged","thread":"tb","state":"completed","at":1700000046})).await.unwrap();
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    let cold = ask(&mut ws, 1, "shell.sync", json!({"open":[]})).await;
    let held = &cold["result"];
    drop(ws);
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    directory(&mut ws).await; // the web client asks in the other order
    let warm = ask(&mut ws, 1, "shell.sync", json!({"open":[],"have":held["h"],"sinceSeq":held["seq"],"epoch":held["epoch"]})).await;
    assert_eq!(warm["result"]["unchanged"], true, "{warm}");
    let rows = crew(&mut ws, &warm["result"]["sub"]).await;
    assert_eq!(rows["ta"]["state"], "idle");
    assert_eq!(rows["tb"]["state"], "idle");
    drop(ws);

    // Multiple lists subscriptions + unsubscribe: only surviving lists sub receives crew rows.
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    let sub1 = ask(&mut ws, 3, "subscribe", json!({"topic":"lists"})).await;
    let sub2 = ask(&mut ws, 4, "subscribe", json!({"topic":"lists"})).await;
    assert_eq!(sub1["ok"], true, "{sub1}");
    assert_eq!(sub2["ok"], true, "{sub2}");
    let unsub = ask(&mut ws, 5, "unsubscribe", json!({"sub":sub1["result"]["sub"]})).await;
    assert_eq!(unsub["ok"], true, "{unsub}");
    directory(&mut ws).await;
    let rows = crew(&mut ws, &sub2["result"]["sub"]).await;
    assert_eq!(rows["ta"]["state"], "idle");
    assert_eq!(rows["tb"]["state"], "idle");
    drop(ws);

    // Deleted bot thread offline: reconnect delivers thread.removed so stale Working rows clear.
    hub.commit(&json!({"$":"ThreadDeleted","id":"tb","at":1700000047})).await.unwrap();
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    let shell = ask(&mut ws, 6, "shell.sync", json!({"open":[]})).await;
    directory(&mut ws).await;
    let mut got_ta = false;
    let mut removed_tb = false;
    while !(got_ta && removed_tb) {
        let frame = next(&mut ws).await;
        if frame["k"] == "thread" && frame["thread"]["id"] == "ta" {
            assert_eq!(frame["sub"], shell["result"]["sub"]);
            assert!(frame.get("seq").is_none());
            got_ta = true;
        } else if frame["k"] == "thread.removed" && frame["id"] == "tb" {
            assert_eq!(frame["sub"], shell["result"]["sub"]);
            assert!(frame.get("seq").is_none());
            removed_tb = true;
        }
    }
    assert!(crate::statehost::with_state_of(&hub.hub, |st| st.pebble.is_autosettle_unread("ta")).unwrap_or(false));
    assert!(hub.hub.setting("autosettle.read.ta").await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn far_pushes_bot_history_reads() {
    use crate::model::{Page, Row};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    const TH: &str = "peer~t9";
    #[derive(Default)]
    struct View { extra: AtomicUsize, history: AtomicUsize }
    impl crate::api::FarView for View {
        fn has(&self, t: &str) -> bool { t == TH }
        fn latest_context(&self, _: &str) -> Vec<Row> { vec![] }
        fn page(&self, t: &str, before: u64, _: usize) -> Option<Page> {
            assert_eq!(t, TH);
            let row = |ord: u64, role: &str| Row {
                seq: ord, ord, id: format!("m{ord}"), thread: TH.into(), src: String::new(),
                kind: if role == "warn" { "act" } else { "msg" }, role: role.into(),
                akind: String::new(), text: "same".into(), at: ord,
            };
            let rows = if before == 0 {
                let mut rows = vec![row(2, "warn")];
                for ord in 3..3 + self.extra.load(Relaxed) as u64 {
                    rows.push(row(ord, if ord == 3 { "warn" } else { "assistant" }));
                }
                rows
            } else {
                assert_eq!(before, 2);
                self.history.fetch_add(1, Relaxed);
                vec![row(1, "system")]
            };
            Some(Page { display: None, ids: rows.iter().map(|r| r.ord).collect(), below: 0, above: 0, rows })
        }
    }

    let (h, _port) = up("far-bot-history").await;
    let view = Arc::new(View::default());
    h.set_far(view.clone());
    h.mirrors().set_names(Arc::new(|| vec![("peer".into(), "Lab".into())]));
    h.mirrors().fold("peer", &[
        json!({"$":"ProjectCreated","id":"peer~p9","title":"Lab","root":"/work/lab","at":1}),
        json!({"$":"ThreadCreated","id":TH,"project":"peer~p9","title":"Bot","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"BotSet","id":"peer~b","name":"Bot","thread":TH,"persona":"Reviewer","at":3}),
    ]);
    assert!(far_bot(&h.hub, TH));
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Thread(TH.into())));
    far_seed(&h.hub, &mut subs, TH);
    let reads = || view.history.swap(0, Relaxed);
    for _ in 0..10 { assert!(far_pushes(&h.hub, &mut subs).await.is_empty()); }
    let unchanged = reads();
    h.mirrors().fold("peer", &[json!({"$":"TurnChanged","thread":TH,"state":"running","at":4})]);
    let (rows, deleted) = crew_rows(&h.hub, &[TH.into()]).await;
    assert_eq!(rows.len(), 1);
    assert!(deleted.is_empty());
    assert_eq!(rows[0]["id"], TH);
    assert_eq!(rows[0]["state"], "working");
    // Far-bot race: crew_pushes must seed far_seen before emitting working so a turn
    // finishing before the first far_beat is pushed as idle rather than silently baselined.
    let mut list_subs = Subs::default();
    list_subs.subs.push((9, Topic::Lists));
    let initial = crew_pushes(&h.hub, &mut list_subs, &[TH.into()]).await;
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0]["k"], "thread");
    assert_eq!(initial[0]["sub"], 9);
    assert_eq!(initial[0]["thread"]["id"], TH);
    assert_eq!(initial[0]["thread"]["state"], "working");
    assert!(list_subs.far_seen.is_some());
    assert_eq!(far_pushes(&h.hub, &mut subs).await, vec![d(1, "turn", json!({"thread":TH,"state":"working"}))]);
    let turn = reads();
    // the next prompt its agent predicted comes after the turn and goes with the next message: its row, once each
    h.mirrors().fold("peer", &[json!({"$":"TurnChanged","thread":TH,"state":"completed","at":5}), json!({"$":"SettingSet","key":format!("suggest.{TH}"),"value":"run the tests","at":6})]);
    let after_finish = far_pushes(&h.hub, &mut list_subs).await;
    assert!(after_finish.iter().any(|p| p["k"] == "thread" && p["sub"] == 9 && p["thread"]["id"] == TH && p["thread"]["state"] == "idle"),
        "first far_pushes after crew_pushes must emit idle transition: {after_finish:?}");
    let said = far_pushes(&h.hub, &mut subs).await;
    assert_eq!(said.iter().map(|p| s(p, "k")).collect::<Vec<_>>(), ["turn", "thread"]);
    assert_eq!(said[1]["thread"]["suggest"], "run the tests");
    assert!(far_pushes(&h.hub, &mut subs).await.is_empty());
    h.mirrors().fold("peer", &[json!({"$":"SettingSet","key":format!("suggest.{TH}"),"value":"","at":7})]);
    let gone = far_pushes(&h.hub, &mut subs).await;
    assert!(gone.len() == 1 && gone[0]["thread"]["id"] == TH && gone[0]["thread"].get("suggest").is_none());
    // closed, predicted meanwhile and opened again (the reply has it): that it goes is still said
    let say = |v: &str, at: u64| h.mirrors().fold("peer", &[json!({"$":"SettingSet","key":format!("suggest.{TH}"),"value":v,"at":at})]);
    say("commit it", 8); subs.far_suggest.insert(TH.into(), "commit it".into()); // (as open::thread_open keeps its reply's)
    assert!(far_pushes(&h.hub, &mut subs).await.is_empty());
    say("", 9);
    assert_eq!(far_pushes(&h.hub, &mut subs).await.len(), 1);
    reads();
    view.extra.store(1, Relaxed); // repeated warning
    assert!(far_pushes(&h.hub, &mut subs).await.is_empty());
    assert!(subs.far_rows[TH].0.contains("m3"));
    let noise = reads();
    view.extra.store(3, Relaxed);
    let pushes = far_pushes(&h.hub, &mut subs).await;
    assert_eq!(pushes.len(), 2);
    for (push, id) in pushes.iter().zip(["m4", "m5"]) {
        assert_eq!(push["k"], "entry");
        assert_eq!(push["entry"]["id"], id);
        assert_eq!(push["entry"]["agentOnly"], true);
    }
    let counts = [unchanged, turn, noise, reads()];
    println!("historical pages (10 unchanged, turn, noise, two replies): {counts:?}");
    assert_eq!(counts, [0, 0, 0, 1]);
    // Deleted far bot thread emits thread.removed on crew refresh (machines::holder excludes deleted threads).
    h.mirrors().fold("peer", &[json!({"$":"ThreadDeleted","id":TH,"at":10})]);
    let removed = crew_pushes(&h.hub, &mut list_subs, &[TH.into()]).await;
    assert_eq!(removed, vec![d(9, "thread.removed", json!({"id":TH}))]);
}

/// A phone's message to a thread on a linked machine goes through the far router (held there while that machine is away, cutting into its turn when it arrives),
/// never refused as "unknown thread"; pictures are refused with why; its queue rows' buttons go the same way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_a_message_to_a_thread_on_another_machine_goes_through_the_far_router() {
    struct View; impl crate::api::FarView for View { fn has(&self, t: &str) -> bool { t == "L1~ta" } fn page(&self, _t: &str, _b: u64, _l: usize) -> Option<crate::model::Page> { None } fn latest_context(&self, _t: &str) -> Vec<crate::model::Row> { vec![] } }
    struct Router(std::sync::Mutex<Vec<(String, Value)>>);
    impl crate::api::FarRouter for Router {
        fn wants(&self, _m: &str, p: &Value) -> bool { p["thread"].as_str().map_or(false, |t| t.contains('~')) }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, _c: u64, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
            Box::pin(async move { self.0.lock().unwrap().push((m.to_string(), p.clone())); if m == "turn.start" { vec![json!({"t":"reply","id":id,"ok":true,"result":{"held":true}})] } else { vec![] } })
        }
        // data/1 asks and waits for the answer (net/rpc.rs Router::ask: a message is held there and answered at once)
        fn ask<'a>(&'a self, _h: &'a Arc<Hub>, _c: u64, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Option<Value>> {
            Box::pin(async move { if !self.wants(m, p) { return None } self.0.lock().unwrap().push((m.to_string(), p.clone())); Some(json!({"t":"reply","id":id,"ok":true,"result":if m == "turn.start" { json!({"held":true}) } else { json!({}) }})) })
        }
    }
    let (hub, port) = up("farsend").await;
    hub.set_far(Arc::new(View)); let r = Arc::new(Router(Default::default())); hub.set_far_router(r.clone());
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let a = ask(&mut ws, 1, "message.send", json!({"thread":"L1~ta","text":"cut in there","clientId":"far-1"})).await;
    assert_eq!((a["ok"].as_bool(), a["result"]["entry"]["clientId"].as_str()), (Some(true), Some("far-1")), "{a}");
    let seen = r.0.lock().unwrap().clone(); assert_eq!(seen.len(), 1); assert_eq!((seen[0].0.as_str(), seen[0].1["thread"].as_str(), seen[0].1["text"].as_str(), seen[0].1["msg"].as_str()), ("turn.start", Some("L1~ta"), Some("cut in there"), Some("far-1")));
    let png = "iVBORw0K";
    assert_eq!(ask(&mut ws, 2, "message.send", json!({"thread":"L1~ta","text":"x","attachments":[{"name":"a.png","mime":"image/png","data":png}]})).await["ok"], false, "pictures are not sent there yet");
    assert_eq!(ask(&mut ws, 3, "message.send", json!({"thread":"L1~zz","text":"x"})).await["ok"], false, "a thread no mirror has is unknown");
    let q = ask(&mut ws, 4, "queue.act", json!({"thread":"L1~ta","action":"q-remove","value":"m9"})).await; assert_eq!(q["ok"], true, "{q}");
    assert_eq!(r.0.lock().unwrap().last().map(|x| x.0.clone()).as_deref(), Some("queue.remove"), "a far queue button goes to that machine");
    // the thread can be subscribed to, and hears when its held rows change (a message delivered once that machine is back: the row clears)
    let sub = ask(&mut ws, 5, "subscribe", json!({"topic":"thread","thread":"L1~ta"})).await; assert_eq!(sub["ok"], true, "{sub}");
    let _ = hub.frames.send(json!({"t":"queue","thread":"L1~ta"}));
    let push = loop { let v = next(&mut ws).await; if v["t"] == "d" && v["k"] == "queue" { break v } };
    assert_eq!((push["thread"].as_str(), push["sub"].as_u64()), (Some("L1~ta"), sub["result"]["sub"].as_u64()));
}

#[test] fn data_never_forwards_raw_agent_text_even_for_remote_threads() {
    let mut subs = Subs::default();
    for th in ["t1", "L1~ta"] {
        subs.subs.push((1, Topic::Thread(th.into())));
        assert!(live_pushes(&json!({"t":"delta","thread":th,"text":"half"}), &subs).is_empty());
        assert!(live_pushes(&json!({"t":"delta_end","thread":th}), &subs).is_empty());
        assert_eq!(live_pushes(&json!({"t":"queue","thread":th}), &subs).len(), 1);
    }
}

#[tokio::test]
async fn socket_with_browser_enforces_policy_activity_and_revoke_over_generic_stream() {
    let (hub, _port) = up_with("socket-with-browser", "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1700000040}\n").await;
    let (reg, _routes) = crate::net::start::open(&hub.hub.cfg.home, "127.0.0.1", 0).unwrap();
    let (req_json, poll_cookie) = reg.browser_request("person@example.com", "Test Browser").unwrap();
    assert!(reg.browser_decide(req_json["id"].as_str().unwrap(), true));
    let session_cookie = reg.browser_wait("person@example.com", &poll_cookie).await.unwrap().unwrap();
    let device_id = reg.browser_verify("person@example.com", &session_cookie, None, false).unwrap();

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let h2 = hub.hub.clone();
    let dev2 = device_id.clone();
    let srv = tokio::spawn(async move { socket_with(h2, server_io, true, Principal::Browser { device_id: dev2 }, "bp.ts.net".into()).await });
    let (mut ws, _) = tokio_tungstenite::client_async("ws://bp.ts.net/ws?data=1&enc=json", client_io).await.unwrap();
    let hello: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(hello["t"], "hello");
    ws.send(Message::Text(json!({"id":1,"m":"projects.list","p":{}}).to_string().into())).await.unwrap();
    let r1: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(r1["ok"], true);
    ws.send(Message::Text(json!({"id":2,"m":"devices.page.act","p":{"action":"device-invite"}}).to_string().into())).await.unwrap();
    let r2: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!((r2["id"].clone(), r2["ok"].clone(), r2["error"].clone()), (json!(2), json!(false), json!("not allowed for browser")));
    assert!(!hello["features"].as_array().unwrap().contains(&json!("machineSetupOwner")));
    for method in ["machines.setup.page", "machines.setup.act", "devices.page.act"] {
        ws.send(Message::Text(json!({"id":99,"m":method,"p":{"action":"device-machine-allow","value":device_id,"machineSetup":true}}).to_string().into())).await.unwrap();
        let denied: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
        assert_eq!(denied["ok"], false, "{denied}");
        assert!(denied["result"].is_null());
    }
    assert!(!reg.browser_machine_setup(&device_id));
    reg.set_browser_machine_setup(&device_id,true).unwrap();
    assert!(reg.browser_machine_setup(&device_id));
    assert!(!reg.browser_machine_setup("other-device"));
    reg.set_browser_machine_setup(&device_id,false).unwrap();
    assert!(!reg.browser_machine_setup(&device_id));
    reg.browser_request("another@example.com", "Pending device").unwrap();
    for params in [json!({}), json!({"view":"native","action":"device-invite","state":{"invite":"show"}})] {
        ws.send(Message::Text(json!({"id":3,"m":"devices.page","p":params}).to_string().into())).await.unwrap();
        let page: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
        assert_eq!(page["result"], json!({"rows":[{"title":"Test Browser","detail":"This browser"}]}));
    }
    let revoked = reg.revoke(&device_id);
    let clients: Vec<u64> = revoked["clients"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    assert!(!clients.is_empty(), "browser socket must be bound to registry device");
    hub.hub.close_clients(&clients);
    let next = tokio::time::timeout(Duration::from_secs(1), ws.next()).await.unwrap();
    assert!(matches!(next, None | Some(Ok(Message::Close(_))) | Some(Err(_))), "expected close on revoke, got {next:?}");
    let _ = tokio::time::timeout(Duration::from_secs(1), srv).await.unwrap();
}

#[tokio::test]
async fn socket_with_browser_refused_and_passive_rpcs_do_not_extend_idle_and_outbound_guards_expiry() {
    use std::sync::atomic::{AtomicU64, Ordering};
    const DAY: u64 = 86_400_000;
    let (hub, _port) = up_with("socket-with-clock", "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1700000040}\n").await;
    let clock = Arc::new(AtomicU64::new(DAY));
    let c2 = clock.clone();
    let reg = Arc::new(crate::net::pairing::Registry::with(
        &hub.hub.cfg.home,
        "tok",
        Box::new(move || c2.load(Ordering::SeqCst)),
        Box::new(crate::net::pairing::urandom),
    ).unwrap());
    let (req_json, poll_cookie) = reg.browser_request("person@example.com", "Clock Browser").unwrap();
    assert!(reg.browser_decide(req_json["id"].as_str().unwrap(), true));
    let session_cookie = reg.browser_wait("person@example.com", &poll_cookie).await.unwrap().unwrap();
    let device_id = reg.browser_verify("person@example.com", &session_cookie, None, false).unwrap();

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (h2, r2, dev2) = (hub.hub.clone(), reg.clone(), device_id.clone());
    let srv = tokio::spawn(async move { socket_with_reg(h2, server_io, true, Principal::Browser { device_id: dev2 }, "browser.example".into(), Some(r2), None, false).await });
    let (mut ws, _) = tokio_tungstenite::client_async("ws://browser.example/ws?data=1&enc=json", client_io).await.unwrap();
    let hello: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(hello["t"], "hello");
    assert_eq!(hello["hubOffer"], "");
    assert_eq!(hello["migrating"], Value::Null);

    // Subscribe to t1, then advance 20 days and send repeated refused + passive refresh requests
    ws.send(Message::Text(json!({"id":1,"m":"subscribe","p":{"topic":"thread","thread":"t1"}}).to_string().into())).await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap()["ok"], true);
    clock.fetch_add(20 * DAY, Ordering::SeqCst);
    for id in 2..=4 {
        ws.send(Message::Text(json!({"id":id,"m":"devices.page.act","p":{"action":"device-invite"}}).to_string().into())).await.unwrap();
        assert_eq!(serde_json::from_str::<Value>(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap()["ok"], false);
    }
    for (id, m, p) in [(5, "projects.list", json!({})), (6, "thread.entries", json!({"thread":"t1"}))] {
        ws.send(Message::Text(json!({"id":id,"m":m,"p":p}).to_string().into())).await.unwrap();
        assert_eq!(serde_json::from_str::<Value>(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap()["ok"], true);
    }

    // Advance 10 more days (total 30 days since creation): must now be expired (passive/refused did NOT extend idle)
    clock.fetch_add(10 * DAY, Ordering::SeqCst);
    // Trigger an outbound push (MessagePosted on subscribed t1): must close immediately without delivering the entry!
    hub.hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m-after-expiry","role":"assistant","text":"secret after expiry","at":1700000099})).await.unwrap();
    let next = tokio::time::timeout(Duration::from_secs(1), ws.next()).await.unwrap();
    assert!(matches!(next, None | Some(Ok(Message::Close(_))) | Some(Err(_))), "expired socket must close instead of delivering push, got {next:?}");
    let _ = tokio::time::timeout(Duration::from_secs(1), srv).await.unwrap();
}

/// `z=deflate` (docs/PHONE-DATA.md, Compression): the hello as it is and naming the codec, then every frame binary raw DEFLATE on one stream; no `z`, frames as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_client_that_asks_for_deflate_gets_compressed_frames_after_a_plain_hello() {
    use flate2::{Decompress, FlushDecompress};
    let (_h, port) = up("zdeflate").await;
    let mut ws = open(port, "&enc=json&z=deflate").await;
    let hello = match tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap() { Message::Text(t) => serde_json::from_str::<Value>(t.as_str()).unwrap(), m => panic!("the hello is plain text: {m:?}") };
    assert_eq!((hello["t"].as_str(), hello["z"].as_str()), (Some("hello"), Some("deflate")), "{hello}");
    assert!(hello["features"].as_array().unwrap().iter().any(|f| f == "deflate"));
    let mut z = Decompress::new(false);
    let mut inflate = |b: &[u8]| { let mut out = Vec::with_capacity(b.len() * 8 + 1024); let start = z.total_in();
        loop { let done = (z.total_in() - start) as usize; if out.capacity() - out.len() < 64 { out.reserve(out.capacity()) }
            z.decompress_vec(&b[done..], &mut out, FlushDecompress::Sync).unwrap(); if (z.total_in() - start) as usize == b.len() && out.len() < out.capacity() { break } }
        serde_json::from_slice::<Value>(&out).unwrap() };
    let (mut raw, mut plain) = (0, 0);
    for (id, m) in [(1u64, "projects.list"), (2, "threads.list"), (3, "projects.list")] {
        ws.send(Message::Text(json!({"id":id,"m":m,"p":{}}).to_string().into())).await.unwrap();
        loop {
            let f = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap();
            let Message::Binary(b) = f else { panic!("after the hello every frame is binary: {f:?}") };
            let v = inflate(&b); raw += b.len(); plain += v.to_string().len();
            if v["t"] == "reply" && v["id"] == id { assert_eq!(v["ok"], true, "{v}"); break }
        }
    }
    assert!(raw * 2 < plain, "compressed: {raw} B for {plain} B of JSON");
    // no z: as before
    let mut ws = open(port, "&enc=json").await; let hello = next(&mut ws).await; assert!(hello.get("z").is_none());
    let r = ask(&mut ws, 1, "projects.list", json!({})).await; assert_eq!(r["ok"], true);
}

/// `thread.open` (feature `open`): cold, everything with its hashes; held and unchanged, nothing but the subscription and the hashes; a new message or an ask answered,
/// only what changed (an entry changed in place, which a sequence cursor would miss).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn thread_open_sends_only_the_parts_a_client_does_not_hold() {
    let (h, port) = up("threadopen").await;
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let have_of = |r: &Value, held: &mut serde_json::Map<String, Value>| {
        for (k, v) in r["h"].as_object().unwrap() { held.insert(k.clone(), v.clone()); }
        for e in r["entries"].as_array().unwrap() { held.insert(e["id"].as_str().unwrap().into(), e["h"].clone()); }
    };
    let cold = ask(&mut ws, 1, "thread.open", json!({"thread":"t1"})).await; let c = &cold["result"];
    assert_eq!(cold["ok"], true, "{cold}"); assert!(c["sub"].as_u64().unwrap() > 0);
    for k in ["thread", "ids", "work", "queue", "buy", "rail"] { assert!(c.get(k).is_some(), "a cold open has {k}: {c}") }
    let ids: Vec<&str> = c["ids"].as_array().unwrap().iter().map(|i| i.as_str().unwrap()).collect();
    assert_eq!(ids.len(), c["entries"].as_array().unwrap().len(), "every entry of the page, each once");
    assert!(c["entries"].as_array().unwrap().iter().all(|e| e["h"].as_str().map_or(false, |x| x.len() == 16)), "each entry carries its hash");
    let plain = ask(&mut ws, 2, "thread.entries", json!({"thread":"t1"})).await;
    assert_eq!(ids, plain["result"]["entries"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap()).collect::<Vec<_>>(), "the same page thread.entries reads");
    let mut held = serde_json::Map::new(); have_of(c, &mut held);
    h.live_delta("t1", "still writing").await.unwrap();
    let warm = ask(&mut ws, 3, "thread.open", json!({"thread":"t1","have":held})).await; let w = &warm["result"];
    assert_eq!(w["entries"], json!([]), "{w}"); for k in ["thread", "ids", "work", "queue", "buy", "rail", "next"] { assert!(w.get(k).is_none(), "held and unchanged: no {k}: {w}") }
    assert!(warm.to_string().len() < 500, "a warm open is small: {} B", warm.to_string().len());
    // a new message: that entry, the ids, and the thread row (its preview moved); nothing else
    h.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m9","role":"assistant","text":"all done","at":1700000100})).await.unwrap();
    let r = ask(&mut ws, 4, "thread.open", json!({"thread":"t1","have":held})).await; let r = &r["result"];
    assert_eq!(r["entries"].as_array().unwrap().iter().map(|e| e["id"].clone()).collect::<Vec<_>>(), [json!("m9")], "{r}");
    assert!(r.get("ids").is_some() && r.get("thread").is_some() && r.get("rail").is_none());
    have_of(r, &mut held);
    // the ask answered: its own entry again, changed in place
    h.commit(&json!({"$":"AskClosed","id":"q1","answer":"yes","at":1700000101})).await.unwrap();
    let r = ask(&mut ws, 5, "thread.open", json!({"thread":"t1","have":held})).await; let r = &r["result"];
    let changed: Vec<&str> = r["entries"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!((changed.len(), r["thread"]["state"].as_str(), r["thread"]["waiting"].as_u64()), (0, Some("idle"), Some(0)), "the thread row again: no longer asking: {r}");
    assert!(r["ids"].as_array().unwrap().iter().all(|i| i != "ask:q1"), "the answered ask is no entry of the page any more: {r}");
    assert!(!ask(&mut ws, 6, "thread.open", json!({"thread":"nope"})).await["ok"].as_bool().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn cross_project_file_links_and_shares_resolve_and_serve_safely() {
    let base = crate::plat::tmp::canonical("cross-proj-links");
    let proj_a = base.join("alpha");
    let wt_a = proj_a.join(".backplane/worktrees/power-test");
    let proj_b = base.join("beta");
    let outside = base.join("outside");
    for d in [proj_a.join("docs"), wt_a.join("docs"), wt_a.join(".git"), proj_b.join("notes"), outside.clone()] {
        std::fs::create_dir_all(&d).unwrap();
    }
    let main_md = proj_a.join("docs/README.md");
    let wt_md = wt_a.join("docs/POWER_TEST.md");
    let proj_b_md = proj_b.join("notes/SPEC.md");
    std::fs::write(&main_md, b"# Alpha\n").unwrap();
    std::fs::write(&wt_md, b"# Power Test\nOK\n").unwrap();
    std::fs::write(&proj_b_md, b"# Beta Spec\n").unwrap();
    std::fs::write(wt_a.join(".env"), b"SECRET=1").unwrap();
    std::fs::write(wt_a.join(".git/HEAD"), b"ref: refs/heads/main\n").unwrap();
    std::fs::write(outside.join("secret.md"), b"# Outside\n").unwrap();
    crate::plat::fs::symlink(outside.join("secret.md"), proj_a.join("docs/escape.md")).unwrap();

    let more = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"pa\",\"title\":\"Alpha\",\"root\":{},\"at\":1700000100}}\n\
         {{\"$\":\"ProjectCreated\",\"id\":\"pb\",\"title\":\"Beta\",\"root\":{},\"at\":1700000101}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"ta_main\",\"project\":\"pa\",\"title\":\"Main\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000110}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"ta_wt\",\"project\":\"pa\",\"title\":\"Power\",\"env\":\"worktree\",\"branch\":\"power-test\",\"worktree\":{},\"provider\":\"claude\",\"model\":\"\",\"at\":1700000111}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"tb_main\",\"project\":\"pb\",\"title\":\"Beta1\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000112}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"bot_th\",\"project\":\"\",\"title\":\"Bot\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000113}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"qc_th\",\"project\":\"chats\",\"title\":\"Chat\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000114}}\n",
        json!(proj_a.to_string_lossy()),
        json!(proj_b.to_string_lossy()),
        json!(wt_a.to_string_lossy()),
    );
    let (hub, port) = up_with("cross-proj", &more).await;
    crate::files::start(hub.clone());
    crate::files::share::refresh(&hub).await;
    // Attachment file under hub home -> kind: "download"
    std::fs::create_dir_all(hub.cfg.home.join("attachments/bot_th")).unwrap();
    let att_file = hub.cfg.home.join("attachments/bot_th/capture.txt");
    std::fs::write(&att_file, b"capture").unwrap();

    // Live /s/<token>/POWER_TEST.md share created for wt_md
    let created = crate::files::share::create(&hub, "ta_wt", &json!({"path": wt_md.to_string_lossy()})).await.unwrap();
    let share_route = created["link"].as_str().unwrap().to_string();

    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;

    // (a) Bot thread opening .md inside project and inside project's .backplane/worktrees/...
    let r_main = ask(&mut ws, 1, "link.resolve", json!({"url": format!("file://{}", main_md.to_string_lossy()), "thread": "bot_th"})).await;
    assert_eq!(r_main["result"]["kind"], "file", "{r_main}");
    assert_eq!(r_main["result"]["thread"], "ta_main");
    assert_eq!(r_main["result"]["project"], "pa");
    assert_eq!(r_main["result"]["path"], "docs/README.md");

    let r_wt = ask(&mut ws, 2, "link.resolve", json!({"url": format!("file://{}", wt_md.to_string_lossy()), "thread": "bot_th"})).await;
    assert_eq!(r_wt["result"]["kind"], "file", "{r_wt}");
    assert_eq!(r_wt["result"]["thread"], "ta_wt", "{r_wt}");
    assert_eq!(r_wt["result"]["project"], "pa");
    assert_eq!(r_wt["result"]["path"], "docs/POWER_TEST.md");

    // Verify /files/get serves the resolved worktree file cleanly
    let mut dl_req = crate::auth::Req::new("GET", &format!("/files/get?thread={}&path={}", r_wt["result"]["thread"].as_str().unwrap(), crate::md::refs::pct(r_wt["result"]["path"].as_str().unwrap())), Default::default());
    dl_req.peer = None;
    let mut dl_buf = Vec::new();
    crate::files::share::serve_files_get(&hub, &mut dl_buf, crate::files::share::Who::Native, &dl_req).await.unwrap();
    let dl_txt = String::from_utf8_lossy(&dl_buf);
    assert!(dl_txt.starts_with("HTTP/1.1 200 OK") && dl_txt.ends_with("# Power Test\nOK\n"), "{dl_txt}");

    // Also when resolved via main thread (if worktree file is accessed via pa project-home/main relPath), files.read succeeds
    let who = crate::api::Caller { gen: "g".into(), client: 1 };
    let fread = hub.rpc_for("files.read").unwrap().call(&hub, &who, &json!(99), "files.read", &json!({"thread":"ta_main","path":".backplane/worktrees/power-test/docs/POWER_TEST.md"})).await;
    assert_eq!(fread[0]["ok"], true, "{fread:?}");
    assert_eq!(fread[0]["result"]["text"], "# Power Test\nOK\n");

    // (b) Project A thread and Quick Chat opening a file in Project B (file://, backplane://file, and relative with explicit project)
    let r_cross = ask(&mut ws, 3, "link.resolve", json!({"url": format!("file://{}", proj_b_md.to_string_lossy()), "thread": "ta_main"})).await;
    assert_eq!(r_cross["result"]["kind"], "file", "{r_cross}");
    assert_eq!(r_cross["result"]["thread"], "tb_main");
    assert_eq!(r_cross["result"]["project"], "pb");
    assert_eq!(r_cross["result"]["path"], "notes/SPEC.md");

    let r_qc = ask(&mut ws, 4, "link.resolve", json!({"url": "backplane://file/pb/notes/SPEC.md#L2", "thread": "qc_th"})).await;
    assert_eq!(r_qc["result"]["kind"], "file", "{r_qc}");
    assert_eq!(r_qc["result"]["thread"], "tb_main");
    assert_eq!(r_qc["result"]["path"], "notes/SPEC.md");
    assert_eq!(r_qc["result"]["line"], 2);

    let r_rel_proj = ask(&mut ws, 5, "link.resolve", json!({"url": "notes/SPEC.md", "thread": "bot_th", "project": "pb"})).await;
    assert_eq!(r_rel_proj["result"]["kind"], "file", "{r_rel_proj}");
    assert_eq!(r_rel_proj["result"]["thread"], "tb_main");
    assert_eq!(r_rel_proj["result"]["path"], "notes/SPEC.md");

    // (c) Security: outside project, traversal, symlink escape, .env and .git inside worktree all rejected
    for bad in [
        format!("file://{}", outside.join("secret.md").to_string_lossy()),
        format!("file://{}/docs/../../outside/secret.md", proj_a.to_string_lossy()),
        format!("file://{}/docs/%2e%2e/.env", wt_a.to_string_lossy()),
        format!("file://{}", proj_a.join("docs/escape.md").to_string_lossy()),
        format!("file://{}", wt_a.join(".env").to_string_lossy()),
        format!("file://{}", wt_a.join(".git/HEAD").to_string_lossy()),
        "backplane://file/pa/../../outside/secret.md".into(),
    ] {
        let r = ask(&mut ws, 6, "link.resolve", json!({"url": bad, "thread": "bot_th"})).await;
        assert_eq!(r["result"]["kind"], "none", "must reject {bad}: {r}");
    }

    // (d) /s/<token>/POWER_TEST.md live share and expired/unknown share
    let r_share = ask(&mut ws, 7, "link.resolve", json!({"url": format!("{share_route}?inline=1"), "thread": "bot_th"})).await;
    assert_eq!(r_share["result"]["kind"], "share", "{r_share}");
    assert_eq!(r_share["result"]["route"], share_route);
    assert_eq!(r_share["result"]["name"], "POWER_TEST.md");

    let bad_share = format!("/s/{}/POWER_TEST.md", "0".repeat(48));
    let r_bad_share = ask(&mut ws, 8, "link.resolve", json!({"url": bad_share, "thread": "bot_th"})).await;
    assert_eq!(r_bad_share["result"]["kind"], "none", "{r_bad_share}");
    assert_eq!(r_bad_share["result"]["note"], "This link has ended or never was.");

    // Non-project allowed root (attachments) still resolves as kind: "download"
    let r_att = ask(&mut ws, 9, "link.resolve", json!({"url": format!("file://{}", att_file.to_string_lossy()), "thread": "bot_th"})).await;
    assert_eq!(r_att["result"]["kind"], "download", "{r_att}");

    // (e) linkable_with_projects preserves display-agnostic path + owning project metadata
    let projects = crate::files::share::projects_of(&*hub.model().await);
    let roots = crate::files::share::roots_of(&*hub.model().await, &hub.cfg.home, "");
    let linked = crate::files::share::linkable_with_projects(
        &roots,
        &projects,
        &hub.cfg.home,
        &format!("See [POWER_TEST.md](file://{})", wt_md.to_string_lossy().replace(' ', "%20")),
    );
    assert_eq!(linked.len(), 1, "{linked:?}");
    assert_eq!(linked[0]["project"], "pa");
    assert_eq!(linked[0]["relPath"], ".backplane/worktrees/power-test/docs/POWER_TEST.md");
    // The message keeps its separators. The real file has native ones under the canonical temp root.
    let abs = proj_a.join(".backplane").join("worktrees").join("power-test").join("docs").join("POWER_TEST.md");
    assert_eq!(linked[0]["path"], wt_md.to_string_lossy().as_ref());
    assert_eq!(linked[0]["absPath"], abs.to_string_lossy().as_ref());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn non_full_path_file_links_resolve_via_subpath_basepath_worktree_and_project_home() {
    let base = crate::plat::tmp::canonical("rel-link-resolve");
    let proj = base.join("my-hardware");
    let wt = proj.join(".backplane/worktrees/rev2");
    let outside = base.join("outside");
    for d in [
        proj.join("boards/rev2"),
        proj.join("docs/review"),
        proj.join("native/host/src/data"),
        proj.join("mobile/android/app/src/main/java/dev/backplane/mobile"),
        proj.join("target/debug"),
        proj.join(".git"),
        wt.join("boards/rev2"),
        outside.clone(),
    ] {
        std::fs::create_dir_all(&d).unwrap();
    }
    std::fs::write(proj.join("boards/rev2/main.kicad_sch"), b"(kicad_sch main)").unwrap();
    std::fs::write(proj.join("boards/rev2/main.kicad_pcb"), b"(kicad_pcb main)").unwrap();
    std::fs::write(proj.join("docs/review/guide.md"), b"# Guide\n").unwrap();
    std::fs::write(proj.join("docs/review/wiring.md"), b"# Wiring\n").unwrap();
    std::fs::write(proj.join("docs/My Spec.md"), b"# My Spec\n").unwrap();
    std::fs::write(proj.join("native/host/src/data/link.rs"), b"// link\n").unwrap();
    std::fs::write(proj.join("mobile/android/app/src/main/java/dev/backplane/mobile/DataLinks.kt"), b"// kt\n").unwrap();
    // Build output / hidden files that must never shadow or bypass security
    std::fs::write(proj.join("target/debug/main.kicad_sch"), b"(kicad_sch target)").unwrap();
    std::fs::write(proj.join(".env"), b"SECRET=1").unwrap();
    std::fs::write(proj.join("docs/.env"), b"SECRET=2").unwrap();
    std::fs::write(proj.join(".git/config"), b"[core]").unwrap();
    std::fs::write(outside.join("secret.md"), b"# Secret").unwrap();
    crate::plat::fs::symlink(outside.join("secret.md"), proj.join("docs/escape.md")).unwrap();
    // Worktree override for main.kicad_sch, while main.kicad_pcb exists only in the main project root
    std::fs::write(wt.join("boards/rev2/main.kicad_sch"), b"(kicad_sch wt)").unwrap();

    let more = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"phw\",\"title\":\"Hardware\",\"root\":{},\"at\":1700000100}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"th_main\",\"project\":\"phw\",\"title\":\"Main\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000110}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"th_wt\",\"project\":\"phw\",\"title\":\"Rev2\",\"env\":\"worktree\",\"branch\":\"rev2\",\"worktree\":{},\"provider\":\"claude\",\"model\":\"\",\"at\":1700000111}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"bot_th\",\"project\":\"\",\"title\":\"Bot\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000112}}\n",
        json!(proj.to_string_lossy()),
        json!(wt.to_string_lossy()),
    );
    let (_h, port) = up_with("rel-link-resolve", &more).await;
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;

    // 1. Bare filename in subdirectory (KiCad schematic + deeply nested Kotlin file)
    let r1 = ask(&mut ws, 1, "link.resolve", json!({"url": "main.kicad_sch", "thread": "th_main"})).await;
    assert_eq!(r1["result"]["kind"], "file", "{r1}");
    assert_eq!(r1["result"]["thread"], "th_main", "{r1}");
    assert_eq!(r1["result"]["path"], "boards/rev2/main.kicad_sch", "{r1}");

    let r2 = ask(&mut ws, 2, "link.resolve", json!({"url": "DataLinks.kt:42", "thread": "th_main"})).await;
    assert_eq!(r2["result"]["kind"], "file", "{r2}");
    assert_eq!(r2["result"]["path"], "mobile/android/app/src/main/java/dev/backplane/mobile/DataLinks.kt", "{r2}");
    assert_eq!(r2["result"]["line"], 42, "{r2}");

    // 2. Partial relative subpath (missing leading directories)
    let r3 = ask(&mut ws, 3, "link.resolve", json!({"url": "src/data/link.rs#L15", "thread": "th_main"})).await;
    assert_eq!(r3["result"]["kind"], "file", "{r3}");
    assert_eq!(r3["result"]["path"], "native/host/src/data/link.rs", "{r3}");
    assert_eq!(r3["result"]["line"], 15, "{r3}");

    // 3. Relative path prefixed with the project folder's own name (`my-hardware/...`)
    let r4 = ask(&mut ws, 4, "link.resolve", json!({"url": "my-hardware/docs/review/guide.md#intro", "thread": "th_main"})).await;
    assert_eq!(r4["result"]["kind"], "file", "{r4}");
    assert_eq!(r4["result"]["path"], "docs/review/guide.md", "{r4}");

    // 4. Percent-encoded relative path with spaces and query/fragment
    let r5 = ask(&mut ws, 5, "link.resolve", json!({"url": "docs/My%20Spec.md?raw=1#overview", "thread": "th_main"})).await;
    assert_eq!(r5["result"]["kind"], "file", "{r5}");
    assert_eq!(r5["result"]["path"], "docs/My Spec.md", "{r5}");

    // 5. Document-relative resolution via basePath (sibling + safe `../` within project)
    let r6 = ask(&mut ws, 6, "link.resolve", json!({"url": "wiring.md", "thread": "th_main", "basePath": "docs/review/guide.md"})).await;
    assert_eq!(r6["result"]["kind"], "file", "{r6}");
    assert_eq!(r6["result"]["path"], "docs/review/wiring.md", "{r6}");

    let r7 = ask(&mut ws, 7, "link.resolve", json!({"url": "../../boards/rev2/main.kicad_pcb", "thread": "th_main", "basePath": "docs/review/guide.md"})).await;
    assert_eq!(r7["result"]["kind"], "file", "{r7}");
    assert_eq!(r7["result"]["path"], "boards/rev2/main.kicad_pcb", "{r7}");

    // 6. Worktree priority & fallback to main project root
    let r8 = ask(&mut ws, 8, "link.resolve", json!({"url": "main.kicad_sch", "thread": "th_wt"})).await;
    assert_eq!(r8["result"]["kind"], "file", "{r8}");
    assert_eq!(r8["result"]["thread"], "th_wt", "{r8}");
    assert_eq!(r8["result"]["path"], "boards/rev2/main.kicad_sch", "{r8}");

    let r9 = ask(&mut ws, 9, "link.resolve", json!({"url": "main.kicad_pcb", "thread": "th_wt"})).await;
    assert_eq!(r9["result"]["kind"], "file", "{r9}");
    assert_eq!(r9["result"]["thread"], "th_main", "{r9}");
    assert_eq!(r9["result"]["path"], "boards/rev2/main.kicad_pcb", "{r9}");

    // 7. project-home-<pid> thread (e.g. Project Page README / Goal & notes)
    let r10 = ask(&mut ws, 10, "link.resolve", json!({"url": "main.kicad_sch", "thread": "project-home-phw"})).await;
    assert_eq!(r10["result"]["kind"], "file", "{r10}");
    assert_eq!(r10["result"]["project"], "phw", "{r10}");
    assert_eq!(r10["result"]["path"], "boards/rev2/main.kicad_sch", "{r10}");

    // 8. sandbox:/ URL support
    let sandbox_url = format!("sandbox:{}", proj.join("docs/My%20Spec.md").to_string_lossy());
    let r11 = ask(&mut ws, 11, "link.resolve", json!({"url": sandbox_url, "thread": "bot_th"})).await;
    assert_eq!(r11["result"]["kind"], "file", "{r11}");
    assert_eq!(r11["result"]["path"], "docs/My Spec.md", "{r11}");

    // 9. Security invariants: traversal (including with basePath and %2e%2e), secrets, symlink escape, and bot relative paths rejected
    for (url, th, bp) in [
        ("../../../outside/secret.md", "th_main", "docs/review/guide.md"),
        ("%2e%2e/.env", "th_main", ""),
        (".env", "th_main", ""),
        ("docs/.env", "th_main", ""),
        ("config", "th_main", ""), // only inside .git/config -> must NOT be found
        ("escape.md", "th_main", ""), // symlink escaping project -> must NOT be found
        ("main.kicad_sch", "bot_th", ""), // bot thread with no project hint -> rejected
        ("sandbox:relative/main.kicad_sch", "th_main", ""),
    ] {
        let mut p = json!({"url": url, "thread": th});
        if !bp.is_empty() { p["basePath"] = json!(bp); }
        let r = ask(&mut ws, 12, "link.resolve", p).await;
        assert_eq!(r["result"]["kind"], "none", "must reject url={url} th={th} bp={bp}: {r}");
    }
}

// feature "delete": one message of a thread goes for good. The delete is a log line of its own; the model, the search index, the open thread and the lists all follow it,
// and a hub started again on the same log (from the checkpoint or from the whole log) still has it gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn message_delete_drops_the_entry_live_and_for_good() {
    use crate::session::msgdel;
    let (h, port) = up_with("delete", "{\"$\":\"MessagePosted\",\"thread\":\"t2\",\"msg\":\"k1\",\"role\":\"user\",\"text\":\"keep me\",\"at\":1700000040}\n").await;
    let hub = h.hub.clone(); hub.register_rpc(Arc::new(msgdel::MsgDelete));
    let mut ws = open(port, "&enc=json").await; let hello = next(&mut ws).await;
    assert!(hello["features"].as_array().unwrap().iter().any(|f| f == "delete"), "{hello}");
    let lists = ask(&mut ws, 1, "subscribe", json!({"topic":"lists"})).await["result"]["sub"].clone();
    let thr = ask(&mut ws, 2, "subscribe", json!({"topic":"thread","thread":"t1"})).await["result"]["sub"].clone();
    let ids = |r: &Value| -> Vec<String> { r["result"]["entries"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect() };
    let before = ids(&ask(&mut ws, 3, "thread.entries", json!({"thread":"t1"})).await); assert!(before.contains(&"m1".to_string()) && before.contains(&"m2".to_string()), "{before:?}");
    // the agent's reply (the thread's newest message): gone from the page, the open thread hears entry.removed, the lists get the row again with the preview that is left
    let r = ask(&mut ws, 4, "message.delete", json!({"thread":"t1","id":"m2"})).await; assert_eq!(r["ok"], true, "{r}");
    let mut got = vec![]; while !(got.iter().any(|v: &Value| v["k"] == "entry.removed") && got.iter().any(|v: &Value| v["k"] == "thread" && v["sub"] == lists)) { got.push(next(&mut ws).await) }
    let gone = got.iter().find(|v| v["k"] == "entry.removed").unwrap(); assert_eq!((gone["sub"].clone(), gone["thread"].as_str(), gone["id"].as_str()), (thr.clone(), Some("t1"), Some("m2")), "{gone}");
    let row = got.iter().find(|v| v["k"] == "thread" && v["sub"] == lists).unwrap(); assert_eq!(row["thread"]["preview"], "hello there", "the preview is the newest message left: {row}");
    let after = ids(&ask(&mut ws, 5, "thread.entries", json!({"thread":"t1"})).await); assert!(!after.contains(&"m2".to_string()) && after.contains(&"m1".to_string()) && after.contains(&"a1".to_string()), "{after:?}");
    // the person's own message too; then the thread has no message left and its row says so
    let r = ask(&mut ws, 6, "message.delete", json!({"thread":"t1","id":"m1"})).await; assert_eq!(r["ok"], true, "{r}");
    let row = loop { let v = next(&mut ws).await; if v["k"] == "thread" && v["sub"] == lists { break v } }; assert_eq!(row["thread"]["preview"], "", "{row}");
    let after = ids(&ask(&mut ws, 7, "thread.entries", json!({"thread":"t1"})).await); assert!(!after.contains(&"m1".to_string()) && after.contains(&"a1".to_string()), "the tool row and the ask stay: {after:?}");
    // refused, each with its sentence: gone already, a tool row, a thread that is not there, a thread of another machine
    for (p, why) in [(json!({"thread":"t1","id":"m1"}), msgdel::NO_MESSAGE), (json!({"thread":"t1","id":"a1"}), msgdel::NO_MESSAGE), (json!({"thread":"zz","id":"m1"}), "unknown thread"), (json!({"thread":"L~t1","id":"m1"}), msgdel::ELSEWHERE)] {
        let r = ask(&mut ws, 8, "message.delete", p.clone()).await; assert_eq!((r["ok"].as_bool(), r["error"].as_str()), (Some(false), Some(why)), "{p}: {r}");
    }
    // nothing else moved: the other thread's message, and the log still holds every line (a delete adds one, it rewrites none)
    assert_eq!(ids(&ask(&mut ws, 9, "thread.entries", json!({"thread":"t2"})).await), vec!["k1".to_string()]);
    let log = hub.store.all(); assert!(log.iter().any(|l| l.contains("\"msg\":\"m1\"") && l.contains("MessagePosted")), "the message's own line is kept");
    assert_eq!(log.iter().filter(|l| l.contains("\"$\":\"MessageDeleted\"")).count(), 2);
    // search finds it no more
    let mut ix = crate::session::index::Index::default(); ix.sync(&hub.store);
    let q = |ix: &crate::session::index::Index, w: &str| ix.query(&hub.store, &[w.to_string()], None, &|_| true, None, 10, true).0.len();
    assert_eq!((q(&ix, "hello"), q(&ix, "keep")), (0, 1));
    // a restart: the whole log folded again, and the checkpoint with the lines past it
    let page = |m: &crate::model::Model| -> Vec<String> { m.page(&hub.store, "t1", 0, 32).unwrap().rows.iter().map(|r| r.id.clone()).collect() };
    let fresh = crate::model::Model::build(&hub.store).unwrap(); assert_eq!(page(&fresh), vec!["a1".to_string()], "folded from the log");
    assert_eq!((fresh.threads["t1"].last_entry.as_str(), fresh.threads["t1"].last_user_msg.as_str()), ("a1", ""));
    assert!(hub.model().await.save(&hub.store).unwrap(), "a model with every delete settled is checkpointed");
    hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m3","role":"user","text":"next","at":1700000200})).await.unwrap();
    hub.commit(&json!({"$":"MessageDeleted","thread":"t1","msg":"m3","role":"user","at":1700000201})).await.unwrap();
    let again = crate::model::Model::open(&hub.store).unwrap(); assert_eq!(page(&again), vec!["a1".to_string()], "from the checkpoint, the delete past it folded on");
    assert_eq!(again.digest(), crate::model::Model::build(&hub.store).unwrap().digest(), "checkpoint and whole fold agree");
}

// a turn in flight: its prompt and what it has written so far are the agent's to read, so they stay until it ends; the reply being streamed is no message yet;
// older messages can go meanwhile. A message posted again under a deleted id is a new message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn message_delete_keeps_the_running_turn_whole() {
    use crate::session::msgdel;
    let (h, port) = up("delete-turn").await; let hub = h.hub.clone(); hub.register_rpc(Arc::new(msgdel::MsgDelete));
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    hub.commit_many(&[json!({"$":"MessagePosted","thread":"t1","msg":"m5","role":"user","text":"do it","at":1700000100}), json!({"$":"TurnChanged","thread":"t1","state":"running","at":1700000100}),
        json!({"$":"MessagePosted","thread":"t1","msg":"m6","role":"assistant","text":"on it","at":1700000101})]).await.unwrap();
    let del = |id: &str| json!({"thread":"t1","id":id});
    for id in ["m5", "m6"] { let r = ask(&mut ws, 1, "message.delete", del(id)).await; assert_eq!((r["ok"].as_bool(), r["error"].as_str()), (Some(false), Some(msgdel::IN_TURN)), "{id}: {r}") }
    let r = ask(&mut ws, 2, "message.delete", del("live:t1")).await; assert_eq!(r["error"], msgdel::STREAMING, "{r}");
    let r = ask(&mut ws, 3, "message.delete", del("m1")).await; assert_eq!(r["ok"], true, "a message from before the turn goes while it runs: {r}");
    hub.commit(&json!({"$":"TurnChanged","thread":"t1","state":"completed","at":1700000102})).await.unwrap();
    for id in ["m6", "m5"] { let r = ask(&mut ws, 4, "message.delete", del(id)).await; assert_eq!(r["ok"], true, "{id} once the turn is over: {r}") }
    // queued and not yet taken: the queue's own Remove is the way
    hub.commit_many(&[json!({"$":"MessagePosted","thread":"t1","msg":"m7","role":"user","text":"later","at":1700000103}), json!({"$":"PendingChanged","thread":"t1","count":1,"at":1700000103})]).await.unwrap();
    let r = ask(&mut ws, 5, "message.delete", del("m7")).await; assert_eq!(r["error"], msgdel::QUEUED, "{r}");
    let r = ask(&mut ws, 6, "message.delete", del("m2")).await; assert_eq!(r["ok"], true, "{r}");
    hub.commit(&json!({"$":"PendingChanged","thread":"t1","count":0,"at":1700000104})).await.unwrap();
    // the same id posted again after its delete is a message again, here and after a refold
    hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m5","role":"user","text":"do it again","at":1700000105})).await.unwrap();
    let page = |m: &crate::model::Model| -> Vec<String> { m.page(&hub.store, "t1", 0, 32).unwrap().rows.iter().filter(|r| r.kind == "msg").map(|r| r.text.clone()).collect() };
    assert_eq!(page(&*hub.model().await), vec!["do it again".to_string(), "later".to_string()]);
    assert_eq!(page(&crate::model::Model::build(&hub.store).unwrap()), vec!["do it again".to_string(), "later".to_string()]);
}

/// A paired browser's accounts pages (webpolicy.rs): every button the hub lists for it is one it may press, and the ones that end access, hand a
/// Google account to a bot or mint a travelling token are not listed at all.
#[test] fn a_browsers_accounts_pages_offer_only_the_steps_of_a_sign_in() {
    use super::webpolicy::{policy, Policy};
    let acct = json!({"account":{"id":"p1","provider":"claude","state":"connected","remove":"Remove Work? Threads on it stop.","signin":{"attempt":"a1","url":"https://claude.ai/oauth/authorize?x=1","paste":true,"busy":true},
        "actions":[{"label":"Sign in again","action":"signin"},{"label":"Check now","action":"check"},{"label":"Calendar: allowed","action":"bot:b1"},{"label":"Remove","action":"remove","danger":true}]}});
    let v = super::ext::for_browser(acct.clone());
    let acts: Vec<&str> = v["account"]["actions"].as_array().unwrap().iter().map(|a| a["action"].as_str().unwrap()).collect();
    assert_eq!(acts, ["signin", "check"]); assert_eq!(v["account"]["remove"], ""); assert_eq!(v["account"]["web"], true);
    assert_eq!(v["account"]["signin"], acct["account"]["signin"], "the sign-in's link and box are the same as a phone's");
    for a in acts { assert_eq!(policy("account.act", &json!({"profile":"p1","action":a})), Policy::Activity) }
    let busy = super::ext::for_browser(json!({"account":{"id":"p1","actions":[{"label":"Cancel sign-in","action":"cancel"}]}})); assert_eq!(busy["account"]["actions"][0]["action"], "cancel");
    let page = super::ext::for_browser(json!({"providers":[{"provider":"claude","add":"Add a Claude account"},{"provider":"claude-sync","add":"Add a Claude sync token"},{"provider":"codex","add":"Add a Codex account"},{"provider":"google","add":"Add Google account"}]}));
    let adds: Vec<&str> = page["providers"].as_array().unwrap().iter().map(|p| p["add"].as_str().unwrap()).collect();
    assert_eq!(adds, ["Add a Claude account", "", "Add a Codex account", "Add Google account"]); assert_eq!(page["web"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn seq_delta_fast_path_and_reconcile_edge_cases() {
    let (h, port) = up("seq-delta").await;
    let hub = h.hub.clone();
    let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await;
    assert!(hello["features"].as_array().unwrap().iter().any(|f| f == "seqDelta"), "hello advertises seqDelta: {hello}");
    let epoch = hello["epoch"].as_str().unwrap().to_string();
    let hello_seq = hello["seq"].as_u64().unwrap();
    assert!(hello_seq > 0, "hello carries non-zero store seq: {hello}");

    // 1. Cold shell.sync returns full payload + seq + epoch + @open hash
    let cold_shell = ask(&mut ws, 1, "shell.sync", json!({"open": []})).await;
    assert_eq!(cold_shell["ok"], true, "{cold_shell}");
    let cs = &cold_shell["result"];
    let shell_seq = cs["seq"].as_u64().unwrap();
    assert_eq!(cs["epoch"].as_str(), Some(epoch.as_str()));
    assert!(cs["unchanged"].is_null());
    let shell_h = cs["h"].clone();
    assert!(shell_h["@open"].is_string(), "shell.sync includes @open hash: {shell_h}");

    // 2. Warm shell.sync with matching epoch + sinceSeq + @open takes zero-work unchanged fast-path
    let fast_shell = ask(&mut ws, 2, "shell.sync", json!({"have": shell_h, "open": [], "sinceSeq": shell_seq, "epoch": epoch})).await;
    assert_eq!(fast_shell["ok"], true, "{fast_shell}");
    let fs = &fast_shell["result"];
    assert_eq!(fs["unchanged"], json!(true), "warm shell.sync takes fast-path: {fs}");
    assert!(fs.get("projects").is_none() && fs.get("threads").is_none() && fs.get("sections").is_none(), "fast-path omits unchanged payloads: {fs}");
    assert_eq!(fs["seq"].as_u64(), Some(shell_seq));

    // 3. Changing `open` invalidates shell.sync fast-path even when seq is unchanged
    let open_changed = ask(&mut ws, 3, "shell.sync", json!({"have": shell_h, "open": ["sec:quiet"], "sinceSeq": shell_seq, "epoch": epoch})).await;
    assert_eq!(open_changed["ok"], true, "{open_changed}");
    assert!(open_changed["result"]["unchanged"].is_null(), "changed open section bypasses fast-path: {open_changed}");

    // 4. Epoch mismatch invalidates shell.sync fast-path
    let bad_epoch = ask(&mut ws, 4, "shell.sync", json!({"have": shell_h, "open": [], "sinceSeq": shell_seq, "epoch": "wrong-epoch"})).await;
    assert_eq!(bad_epoch["ok"], true, "{bad_epoch}");
    assert!(bad_epoch["result"]["unchanged"].is_null(), "epoch mismatch bypasses fast-path: {bad_epoch}");

    // 5. Cold thread.open returns entries + hashes + seq + epoch
    let cold_open = ask(&mut ws, 5, "thread.open", json!({"thread": "t1"})).await;
    assert_eq!(cold_open["ok"], true, "{cold_open}");
    let co = &cold_open["result"];
    let open_seq = co["seq"].as_u64().unwrap();
    let mut held_t1 = co["h"].as_object().unwrap().clone();
    for e in co["entries"].as_array().unwrap() {
        held_t1.insert(e["id"].as_str().unwrap().into(), e["h"].clone());
    }

    // 6. Warm thread.open with matching epoch + sinceSeq takes fast-path
    let fast_open = ask(&mut ws, 6, "thread.open", json!({"thread": "t1", "have": held_t1, "sinceSeq": open_seq, "epoch": epoch})).await;
    assert_eq!(fast_open["ok"], true, "{fast_open}");
    let fo = &fast_open["result"];
    assert_eq!(fo["unchanged"], json!(true), "warm thread.open takes fast-path: {fo}");
    assert_eq!(fo["entries"], json!([]));

    // 7. An unrelated event on t2 still lets t1 take the unchanged fast-path!
    let _ = hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"m_t2","role":"user","text":"on t2","at":1700000100})).await.unwrap();
    let after_t2_seq = hub.store.len() as u64;
    assert!(after_t2_seq > open_seq);
    let fast_t1_after_t2 = ask(&mut ws, 7, "thread.open", json!({"thread": "t1", "have": held_t1, "sinceSeq": open_seq, "epoch": epoch})).await;
    assert_eq!(fast_t1_after_t2["ok"], true, "{fast_t1_after_t2}");
    assert_eq!(fast_t1_after_t2["result"]["unchanged"], json!(true), "unrelated event on t2 keeps t1 fast-path: {fast_t1_after_t2}");
    assert_eq!(fast_t1_after_t2["result"]["seq"].as_u64(), Some(after_t2_seq));

    // 8. An event on t1 bypasses fast-path and delivers ONLY the new entry delta
    let _ = hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m_new","role":"assistant","text":"fresh reply","at":1700000101})).await.unwrap();
    let delta_t1 = ask(&mut ws, 8, "thread.open", json!({"thread": "t1", "have": held_t1, "sinceSeq": after_t2_seq, "epoch": epoch})).await;
    assert_eq!(delta_t1["ok"], true, "{delta_t1}");
    let dt1 = &delta_t1["result"];
    assert!(dt1["unchanged"].is_null(), "t1 event bypasses fast-path: {dt1}");
    let new_ids: Vec<&str> = dt1["entries"].as_array().unwrap().iter().filter_map(|e| e["id"].as_str()).collect();
    assert_eq!(new_ids, vec!["m_new"], "only changed entry sent: {dt1}");

    // 9. AskClosed carries only ask id (not thread id) — MUST bypass fast-path and return the answered ask
    let _ = hub.commit(&json!({"$":"AskOpened","id":"ask-seq-1","thread":"t1","kind":"approval","tool":"Bash","detail":"Ship it?","options":"","at":1700000102})).await.unwrap();
    let ask_open_res = ask(&mut ws, 9, "thread.open", json!({"thread": "t1", "have": held_t1})).await;
    let ask_seq = ask_open_res["result"]["seq"].as_u64().unwrap();
    let mut held_with_ask = ask_open_res["result"]["h"].as_object().unwrap().clone();
    for e in ask_open_res["result"]["entries"].as_array().unwrap() {
        held_with_ask.insert(e["id"].as_str().unwrap().into(), e["h"].clone());
    }
    let _ = hub.commit(&json!({"$":"AskClosed","id":"ask-seq-1","answer":"y","at":1700000103})).await.unwrap();
    let after_ask_closed = ask(&mut ws, 10, "thread.open", json!({"thread": "t1", "have": held_with_ask, "sinceSeq": ask_seq, "epoch": epoch})).await;
    assert_eq!(after_ask_closed["ok"], true, "{after_ask_closed}");
    assert!(after_ask_closed["result"]["unchanged"].is_null(), "AskClosed must bypass fast-path even without thread id in JSON: {after_ask_closed}");
    assert!(after_ask_closed["result"]["ids"].as_array().unwrap().iter().all(|i| i != "ask:ask-seq-1"), "answered ask removed from ids: {after_ask_closed}");
    assert_eq!(after_ask_closed["result"]["thread"]["waiting"].as_u64(), Some(1), "waiting count decremented from 2 to 1 (q1 still open): {after_ask_closed}");

    // 10. Running turn on t1 NEVER takes unchanged fast-path (mid-stream safety)
    let _ = hub.commit(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":1700000104})).await.unwrap();
    let running_seq = hub.store.len() as u64;
    let running_open = ask(&mut ws, 11, "thread.open", json!({"thread": "t1", "have": held_with_ask, "sinceSeq": running_seq, "epoch": epoch})).await;
    assert_eq!(running_open["ok"], true, "{running_open}");
    assert!(running_open["result"]["unchanged"].is_null(), "running turn bypasses fast-path: {running_open}");
}

#[tokio::test]
async fn data_catch_up_crosses_batch_boundary_without_waking_other_clients() {
    let (hub, port) = up("delta-catchup").await;
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    assert_eq!(ask(&mut ws, 1, "subscribe", json!({"topic":"thread","thread":"t1"})).await["ok"], true);
    let mut changes = hub.changed.subscribe();
    let mut events = vec![json!({"$":"SettingSet","key":"test.catchup","value":"x","at":1700000012}); 2000];
    events.push(json!({"$":"MessagePosted","thread":"t1","msg":"last","role":"assistant","text":"last","at":1700000013}));
    hub.commit_many(&events).await.unwrap();
    let frame = next(&mut ws).await;
    assert_eq!(frame["entry"]["id"], "last", "{frame}");
    assert_eq!(frame["seq"], hub.store.len());
    assert!(changes.try_recv().is_ok());
    assert!(matches!(changes.try_recv(), Err(tokio::sync::broadcast::error::TryRecvError::Empty)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streamer_precedes_subscriptions_and_survives_reconnect() {
    let (hub, port) = up("streamer").await;
    let mut phone = open(port, "&enc=json").await;
    assert_eq!(next(&mut phone).await["streamer"], false);
    let invalid = ask(&mut phone, 1, "streamer.set", json!({"on":"true"})).await;
    assert_eq!(invalid["ok"], false);
    hub.commit(&json!({"$":"SettingSet","key":"privacy.streamer","value":"on","at":1700000012})).await.unwrap();
    let update = next(&mut phone).await;
    assert_eq!(update["t"], "streamer");
    assert_eq!(update["on"], true);
    let mut reconnect = open(port, "&enc=json").await;
    assert_eq!(next(&mut reconnect).await["streamer"], true);
}

#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn room_images_data_post_replay_and_snapshot() {
    let (hub,port)=up_with("room-images", "{\"$\":\"RoomSet\",\"id\":\"r1\",\"name\":\"test\",\"members\":\"\",\"at\":1}\n").await;
    let _bots=crate::bots::start_recording(hub.hub.clone()).await;
    let mut ws=open(port,"&enc=json").await; next(&mut ws).await;
    let img=json!({"mime":"image/png","name":"../a.png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="});
    for (method,caption) in [("room.post",""),("swarm.post","look")] {
        let r=ask(&mut ws,1,method,json!({"room":"r1","clientId":method,"text":caption,"attachments":[img]})).await;
        assert_eq!(r["ok"],true,"{r}");
        let r=ask(&mut ws,2,"room.posts",json!({"room":"r1"})).await;
        let post=r["result"]["posts"].as_array().unwrap().last().unwrap();
        assert_eq!(post["text"],caption);
        assert!(post["attachments"][0]["data"].is_null());
        let pic=ask(&mut ws,3,"message.image",json!({"entry":post["id"],"path":post["images"][0]})).await;
        assert_eq!(pic["result"]["data"],img["data"],"{pic}");
    }
    let mut world=crate::bots::world::World::default();
    world.sync(&hub.store).unwrap();
    assert_eq!(world.room_lines["r1"].len(),2);
    for &line in &world.room_lines["r1"] {
        let event: Value = serde_json::from_str(&hub.store.get(line - 1).unwrap()).unwrap();
        let id = event["attachments"][0]["id"].as_str().unwrap();
        let bytes = crate::files::room_images::read(&hub.cfg.home, "r1", id).unwrap();
        assert_eq!(crate::agents::inputs::b64(&bytes), img["data"]);
        assert!(crate::files::room_images::read(&hub.cfg.home, "another-room", id).is_err());
        assert!(event["attachments"][0]["data"].is_null());
    }
    for list in [json!([]),json!([{"id":"../x.png"}]),json!([{"data":"YmFk","mime":"image/png"}]),
        json!([{"data":img["data"],"mime":"image/jpeg"}]),json!(vec![img;9])] {
        assert_eq!(ask(&mut ws,4,"room.post",json!({"room":"r1","text":"","attachments":list})).await["ok"],false);
    }
    let missing=ask(&mut ws,5,"room.posts",json!({"room":"never-seen"})).await;
    assert_eq!(missing["ok"],false,"{missing}");
    assert_eq!(missing["error"],"unknown room","{missing}");
    assert!(missing.get("errorCode").is_none(),"missing/unavailable room must not report ROOM_DELETED: {missing}");
    assert_eq!(ask(&mut ws,6,"room.delete",json!({"room":"r1"})).await["ok"],true);
    let deleted=ask(&mut ws,7,"room.posts",json!({"room":"r1"})).await;
    assert_eq!(deleted["ok"],false,"{deleted}");
    assert_eq!(deleted["error"],"unknown room","{deleted}");
    assert_eq!(deleted["errorCode"],"ROOM_DELETED","deleted room must report ROOM_DELETED: {deleted}");
}

#[tokio::test(flavor = "multi_thread", worker_threads=2)]
async fn positional_completion_and_spawn_over_data_socket() {
    let (h,port)=up_with("spawn","{\"$\":\"ProjectCreated\",\"id\":\"p4\",\"title\":\"Open 3D Scanner\",\"root\":\"/work/test\",\"at\":1}\n").await;
    let mut ws=open(port,"&enc=json").await;
    let hello=next(&mut ws).await;
    let cmd=hello["commands"].as_array().unwrap().iter().find(|v|v["word"]=="/spawn").unwrap();
    assert_eq!(cmd["args"][2]["kind"],"greedyText");
    let before=h.store.len();
    for (t,hint) in [("/sp",""),("/spawn o3s","<project> <model> <request>"),("/spawn \"Open 3D Scanner\" op","<model> <request>"),("/spawn p4 opus ","<request>"),("/btw ","<question>"),("/give %al","<target> [note]")] {
        let r=ask(&mut ws,1,"composer.complete",json!({"thread":"t1","text":t})).await;
        assert_eq!(r["result"]["hint"],hint,"{r}");
        let insert=match t {"/sp"=>"/spawn ","/spawn o3s"=>"\"Open 3D Scanner\" ","/give %al"=>"%alpha ",_ if t.ends_with("op")=>"claude/opus ",_=>continue};
        assert_eq!(r["result"]["items"][0]["insert"],insert,"{r}");
    }
    for t in ["/spawn","/spawn no-such-project opus go","/spawn p4 nope go","/spawn p4 opus","/spawn \"open"] {
        for m in ["composer.run","message.send"] {assert_eq!(ask(&mut ws,2,m,json!({"thread":"t1","text":t})).await["ok"],false,"{t}")}
    }
    let t="/spawn \"Open opus Fix the mount";
    let edit=ask(&mut ws,2,"composer.complete",json!({"thread":"t1","text":t,"caret":12})).await;
    let edit=&edit["result"];
    assert_eq!(format!("{}{}{}", &t[..edit["start"].as_u64().unwrap() as usize],edit["items"][0]["insert"].as_str().unwrap(),&t[edit["end"].as_u64().unwrap() as usize..]),"/spawn \"Open 3D Scanner\" opus Fix the mount");
    assert_eq!(h.store.len(),before);
    let r=ask(&mut ws,3,"composer.run",json!({"thread":"t1","text":"/spawn \"Open 3D Scanner\" opus first  words\n/intent literal"})).await;
    assert_eq!(r["result"]["kind"],"made","{r}");
    let th=s(&r["result"],"thread");
    let e=ask(&mut ws,4,"thread.entries",json!({"thread":th})).await;
    assert_eq!(e["result"]["entries"][0]["text"],"first  words\n/intent literal");
    let g=h.model().await;
    let made=&g.threads[th];
    assert_eq!((&*made.project,&*made.provider,&*made.model),("p4","claude","opus"));
}

/// /spawn takes what is attached: pictures inside the request or gone up before it, and uploaded files, all in the new thread's own folder.
#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn spawn_takes_pictures_and_files_to_the_new_thread() {
    use base64::Engine;
    let (h,port)=up_with("spawn-att","{\"$\":\"ProjectCreated\",\"id\":\"p4\",\"title\":\"Scanner\",\"root\":\"/work/test\",\"at\":1}\n").await;
    let mut ws=open(port,"&enc=json").await; next(&mut ws).await;
    let home=h.cfg.home.clone(); let att=|t:&str|crate::files::attach::dir(&home,t);
    let png=[0x89,b'P',b'N',b'G',13,10,26,10,1,2,3]; let key="00112233445566aa";
    let inside=json!({"name":"p.png","mime":"image/png","data":base64::engine::general_purpose::STANDARD.encode(png)});
    let named=json!({"key":key,"name":"q.png","mime":"image/png","bytes":png.len()});
    let before=h.store.len();
    // refused before there is a thread: a picture that is not here, a kind that is none, no model
    for (text,a,code) in [("/spawn p4 opus look",json!([named]),"attachment.gone"),("/spawn p4 opus look",json!([{"name":"x","mime":"text/html","data":"eA=="}]),""),("/spawn p4",json!([inside]),"")] {
        let r=ask(&mut ws,1,"composer.run",json!({"thread":"t1","text":text,"attachments":a})).await;
        assert_eq!((r["ok"].as_bool(),s(&r,"errorCode")),(Some(false),code),"{r}");
    }
    assert_eq!(h.store.len(),before);
    let q=|k:&str|match k {"thread"=>"t1","key"=>key,"name"=>"q.png","mime"=>"image/png","of"=>"11","at"=>"0",_=>""}.to_string();
    assert_eq!(crate::files::waiting::receive(&home,q,11,&mut &png[..]).await.1["have"],11);
    std::fs::create_dir_all(att("t1")).unwrap();
    let (doc,pic,other)=(att("t1").join("k1-spec.pdf"),att("t1").join("k2-shot.png"),home.join("other.txt"));
    for f in [&doc,&pic,&other] {std::fs::write(f,png).unwrap()}
    let text=format!("/spawn p4 opus look at these\n\n[attachment: {}]\n[attachment: {}]",doc.display(),other.display());
    let r=ask(&mut ws,2,"composer.run",json!({"thread":"t1","text":text,"attachments":[inside,named]})).await;
    assert_eq!(r["result"]["kind"],"made","{r}"); assert!(r["result"].get("unsent").is_none(),"{r}");
    assert_eq!(r["result"]["took"],json!([doc.to_string_lossy(),other.to_string_lossy()]));
    let th=s(&r["result"],"thread").to_string();
    let e=ask(&mut ws,3,"thread.entries",json!({"thread":th})).await; let e=&e["result"]["entries"][0];
    assert_eq!(e["text"],"look at these","{e}");
    assert_eq!(e["attachments"].as_array().map(Vec::len),Some(2),"{e}");
    for a in e["attachments"].as_array().unwrap() {
        let id=s(a,"id"); let file=id.strip_prefix(&format!("{th}~")).expect(id);
        assert_eq!(std::fs::read(att(&th).join(file)).unwrap(),png);
    }
    assert_eq!(e["attached"][0],json!({"name":"spec.pdf","path":att(&th).join("k1-spec.pdf").to_string_lossy()}),"{e}");
    assert_eq!(e["attached"][1]["path"],json!(other.to_string_lossy()),"a file that is no upload stays where it is");
    assert_eq!(std::fs::read(att(&th).join("k1-spec.pdf")).unwrap(),png);
    assert_eq!(crate::files::waiting::sweep(&home,Duration::ZERO),0,"none left waiting");
    // pictures alone are a request
    let r=ask(&mut ws,4,"composer.run",json!({"thread":"t1","text":"/spawn p4 opus","attachments":[inside]})).await;
    let e=ask(&mut ws,5,"thread.entries",json!({"thread":r["result"]["thread"]})).await;
    assert_eq!(e["result"]["entries"][0]["attachments"].as_array().map(Vec::len),Some(1),"{r} {e}");
    // the desktop names its pictures by path: the new thread shows them as its own
    let text=format!("/spawn p4 opus\n\n[attachment: {}]",pic.display());
    let r=ask(&mut ws,6,"composer.run",json!({"thread":"t1","text":text})).await; let th=s(&r["result"],"thread");
    let e=ask(&mut ws,7,"thread.entries",json!({"thread":th})).await;
    assert_eq!(e["result"]["entries"][0]["attachments"][0]["id"],format!("{th}~k2-shot.png"),"{r} {e}");
}

/// A thread that is made, and then its mode, effort or speed cannot be set: the refusal names the thread, as that of its first message does, and no message was sent.
#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn a_new_thread_whose_settings_fail_is_named_in_the_refusal() {
    struct Peer(std::sync::Mutex<(&'static str, Vec<String>)>);
    impl crate::api::FarRouter for Peer {
        fn wants(&self,_:&str,p:&Value)->bool{[s(p,"thread"),s(p,"project")].iter().any(|v|v.starts_with("peer~"))}
        fn call<'a>(&'a self,_:&'a Arc<Hub>,_:u64,_:&'a Value,_:&'a str,_:&'a Value)->Fut<'a,Vec<Value>>{panic!("use ask")}
        fn ask<'a>(&'a self,_:&'a Arc<Hub>,_:u64,_:&'a Value,m:&'a str,p:&'a Value)->Fut<'a,Option<Value>>{
            Box::pin(async move{
                if !self.wants(m,p) {return None}
                let mut g=self.0.lock().unwrap(); g.1.push(m.into());
                Some(if g.0==m {json!({"ok":false,"error":"peer refused"})} else {json!({"ok":true,"thread":"peer~made"})})
            })
        }
    }
    let (h,port)=up("settings-fail").await; let peer=Arc::new(Peer(Default::default())); h.set_far_router(peer.clone());
    let mut ws=open(port,"&enc=json").await; next(&mut ws).await;
    for (i,m) in ["thread.modes","thread.effort","thread.speed","turn.start"].into_iter().enumerate() {
        *peer.0.lock().unwrap()=(m,vec![]);
        let r=ask(&mut ws,i as u64+1,"thread.create",json!({"project":"peer~p3","text":"first words","runtime":"auto","effort":"high","speed":"fast"})).await;
        assert_eq!((&r["ok"],&r["error"],&r["thread"]),(&json!(false),&json!("peer refused"),&json!("peer~made")),"{m}: {r}");
        assert_eq!(peer.0.lock().unwrap().1.iter().filter(|x|*x=="turn.start").count(),usize::from(m=="turn.start"),"{m}");
    }
}

#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn positional_remote_catalog_and_desktop_launch() {
    struct Remote(std::sync::Mutex<Vec<(String,Value)>>);
    impl crate::api::FarRouter for Remote {
        fn wants(&self,_:&str,p:&Value)->bool{[s(p,"thread"),s(p,"project")].iter().any(|v|v.starts_with("peer~"))}
        fn call<'a>(&'a self,_:&'a Arc<Hub>,_:u64,_:&'a Value,_:&'a str,_:&'a Value)->Fut<'a,Vec<Value>>{panic!("use ask for synchronous replies")}
        fn ask<'a>(&'a self,_:&'a Arc<Hub>,_:u64,_:&'a Value,m:&'a str,p:&'a Value)->Fut<'a,Option<Value>>{
            Box::pin(async move{
                assert!(self.wants(m,p));
                self.0.lock().unwrap().push((m.into(),p.clone()));
                if p["text"]=="break" {panic!("a request that breaks")}
                if p["text"]=="try again" {return Some(json!({"ok":false,"error":"peer refused"}))}
                Some(json!({"ok":true,"thread":"peer~made"}))
            })
        }
    }
    let (h,port)=up("remote-spawn").await;
    h.register_rpc(Arc::new(crate::session::ComposerPopup));
    let remote=Arc::new(Remote(Default::default()));
    h.set_far_router(remote.clone());
    h.mirrors().set_names(Arc::new(||vec![("peer".into(),"Lab".into())]));
    h.mirrors().fold("peer",&[json!({"$":"ProjectCreated","id":"peer~p3","title":"Sensor","root":"/work/sensor","at":1})]);
    h.mirrors().set_models("peer",&json!({"codex":["gpt-6.3-astra"],"about":{"codex":{"cli":"codex"}}}).to_string());
    let (mut c,_)=h.connect(false);
    let t="/spawn Lab~Sensor ";
    let r=positional::popup(&h.hub,"t1",t,t.len()).await.unwrap();
    assert_eq!(r["items"][0]["insert"],"codex/gpt-6.3-astra ");
    let mut out=h.attach(c.client);
    let r=h.request(&mut c,&json!({"m":"composer.spawn","id":7,"p":{"text":"/spawn Lab~Sensor astra check this"}})).await;
    assert!(r.is_empty(), "the desktop socket must not wait for a peer");
    let Some(crate::hub::Out::Value(r))=tokio::time::timeout(std::time::Duration::from_secs(5),out.recv()).await.unwrap() else {panic!()};
    assert_eq!(r["result"]["thread"],"peer~made","{r:?}");
    // one that breaks on the way is answered too, on the window's socket and on a phone's, and the socket goes on
    let r=h.request(&mut c,&json!({"m":"composer.spawn","id":8,"p":{"text":"/spawn Lab~Sensor astra break"}})).await; assert!(r.is_empty());
    let Some(crate::hub::Out::Value(r))=tokio::time::timeout(std::time::Duration::from_secs(5),out.recv()).await.expect("no answer") else {panic!()};
    assert_eq!((&r["id"],&r["ok"]),(&json!(8),&json!(false)),"{r:?}");
    let mut ws=open(port,"&enc=json").await;
    next(&mut ws).await;
    let r=ask(&mut ws,7,"composer.run",json!({"thread":"t1","text":"/spawn Lab~Sensor astra break"})).await;
    assert_eq!(r["ok"],false,"{r}"); assert!(s(&r,"error").starts_with("Something went wrong inside Backplane"),"{r}");
    remote.0.lock().unwrap().drain(2..);
    let params=json!({"thread":"t1","text":"/spawn Lab~Sensor astra try again"});
    assert!(waits_far(&json!({"m":"composer.run","p":params})));
    let r=ask(&mut ws,8,"composer.run",params).await;
    assert_eq!(r["result"]["thread"],"peer~made","{r:?}");
    assert_eq!(r["result"]["unsent"],"try again","{r:?}");
    let r=ask(&mut ws,9,"composer.run",json!({"thread":"t1","text":"/spawn Lab~Sensor astra look","attachments":[{"name":"p.png","mime":"image/png","data":"eA=="}]})).await;
    assert_eq!(r["error"],"Images go to threads on this machine only.","{r}");
    let calls=remote.0.lock().unwrap();
    assert_eq!(calls.len(),4,"nothing is made on the peer for a request it cannot take");
    assert_eq!((calls[2].0.as_str(),calls[3].0.as_str()),("thread.create","turn.start"),"a phone's /spawn sets no approval level, as the desktop's does not");
    assert_eq!(calls[0],("thread.create".into(),json!({"project":"peer~p3","provider":"codex","model":"gpt-6.3-astra","preflightSend":true})));
    assert_eq!((calls[1].0.as_str(),s(&calls[1].1,"thread"),s(&calls[1].1,"text")),("turn.start","peer~made","check this"));
}

/// A mirror replaced after a list was built from the old one and before that list is kept: the next request does not get the old list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_built_before_a_mirror_was_replaced_is_not_kept_for_the_new_one() {
    let _cache_guard = SIDEBAR_CACHE_TEST_LOCK.lock().await;
    let (h, _port) = up("sections-replaced").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let made = |t: &str| vec![json!({"$":"ProjectCreated","id":"peer~p","title":t,"root":"/w/p","at":1}), json!({"$":"ThreadCreated","id":"peer~t","project":"peer~p","title":t,"env":"","branch":"","worktree":"","provider":"claude","model":"","at":2})];
    h.mirrors().set_names(Arc::new(|| vec![("peer".into(), "Lab".into())]));
    h.mirrors().set_origins("peer", &[("peer~p".to_string(), String::new())]);
    h.mirrors().replace("peer", &made("Oldname"));
    let (hub, new, once) = (h.hub.clone(), made("Newname"), std::sync::Once::new());
    crate::mirror::AT.lock().unwrap().push((format!("sections {}", h.hub.cfg.home.display()), Arc::new(move || once.call_once(|| hub.mirrors().replace("peer", &new)))));
    let (p, now) = (json!({"jump": true}), 1_000_000);
    let first = sidebar_sections_at(&h.hub, &p, now).unwrap().to_string();
    assert!(first.contains("Oldname") && !first.contains("Newname"), "{first}");
    let second = sidebar_sections_at(&h.hub, &p, now).unwrap().to_string();
    assert!(second.contains("Newname") && !second.contains("Oldname"), "{second}");
}

async fn boot_unshared_policies(hub: &Arc<Hub>) -> Arc<crate::statehost::Policies> {
    let pol = crate::statehost::start_unshared(hub.clone());
    // booted, and past the one write a start makes afterwards (the auto-settle version): it moved a revision a test had just read
    let settled = || pol.booted() && pol.with_state(|st| st.settings.get("autosettle.version").is_some_and(|v| v == "1")).unwrap_or(false);
    for _ in 0..500 {
        if settled() { break }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(settled(), "unshared policies must boot");
    pol
}

static SIDEBAR_CACHE_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sidebar_sections_cache_hit_miss_and_invalidation_parity() {
    let _cache_guard = SIDEBAR_CACHE_TEST_LOCK.lock().await;
    let (h, _port) = up("sec-cache").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let now = 1_700_000_050u64; // 40s after t1 (at 1700000010), 20s after t3 (1700000030)

    let p_base = json!({});
    let hits0 = sidebar_sections_cache_hits();
    let r1 = sidebar_sections_at(&h.hub, &p_base, now).unwrap();
    assert_eq!(sidebar_sections_cache_hits(), hits0, "first call is a cache miss");

    // Identical call within valid_until must hit cache and return identical JSON.
    let r2 = sidebar_sections_at(&h.hub, &p_base, now).unwrap();
    assert_eq!(sidebar_sections_cache_hits(), hits0 + 1, "second call at same now must hit cache");
    assert_eq!(r1, r2);

    // Parameter variations: open, query, page, pageDone, jump, machine.
    let p_open = json!({"open": ["sec:quiet"]});
    let r_open = sidebar_sections_at(&h.hub, &p_open, now).unwrap();
    let r_open2 = sidebar_sections_at(&h.hub, &p_open, now).unwrap();
    assert_eq!(r_open, r_open2);

    let p_query = json!({"query": "First"});
    let r_q1 = sidebar_sections_at(&h.hub, &p_query, now).unwrap();
    let r_q2 = sidebar_sections_at(&h.hub, &p_query, now).unwrap();
    assert_eq!(r_q1, r_q2);
    assert_ne!(r_q1["sections"], r1["sections"]);

    let p_jump = json!({"jump": true});
    let r_j1 = sidebar_sections_at(&h.hub, &p_jump, now).unwrap();
    assert!(r_j1.get("jump").is_some());
    let hits_before_j2 = sidebar_sections_cache_hits();
    let r_j2 = sidebar_sections_at(&h.hub, &p_jump, now).unwrap();
    assert_eq!(sidebar_sections_cache_hits(), hits_before_j2 + 1);
    assert_eq!(r_j1, r_j2);

    // State mutation (sidebar_rev bump) invalidates cache.
    h.commit(&json!({"$":"ThreadRenamed","id":"t1","title":"Renamed First","at":now})).await.unwrap();
    let hits_before_mut = sidebar_sections_cache_hits();
    let r_mut = sidebar_sections_at(&h.hub, &p_base, now).unwrap();
    assert_eq!(sidebar_sections_cache_hits(), hits_before_mut, "ThreadRenamed must invalidate cache");
    assert!(r_mut.to_string().contains("Renamed First"), "updated title must appear: {r_mut}");

    // Mirror fold & away transition invalidate cache.
    h.mirrors().set_names(Arc::new(|| vec![("peer".into(), "Lab".into())]));
    h.mirrors().fold("peer", &[
        json!({"$":"ProjectCreated","id":"peer~p9","title":"RemoteLab","root":"/work/lab","at":now}),
        json!({"$":"ThreadCreated","id":"peer~t9","project":"peer~p9","title":"FarThread","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now}),
    ]);
    let r_far1 = sidebar_sections_at(&h.hub, &json!({"machine":"Lab"}), now).unwrap();
    assert!(r_far1["machines"].as_array().is_some_and(|a| !a.is_empty()));
    let hits_before_away = sidebar_sections_cache_hits();
    h.mirrors().set_away("peer", true);
    let r_far_away = sidebar_sections_at(&h.hub, &json!({"machine":"Lab"}), now).unwrap();
    assert_eq!(sidebar_sections_cache_hits(), hits_before_away, "mirror set_away must invalidate cache");
    assert_ne!(r_far1["machines"], r_far_away["machines"]);

    // Time-threshold expiry: advance `now` by 120s past max valid_until window (+60s) -> must miss and recompute.
    let hits_before_t = sidebar_sections_cache_hits();
    let r_later = sidebar_sections_at(&h.hub, &p_base, now + 120).unwrap();
    assert_eq!(sidebar_sections_cache_hits(), hits_before_t, "advancing past valid_until must miss cache");
    // Verify parity with a completely cleared cache at now + 120.
    sidebar_sections_cache_clear();
    let r_later_fresh = sidebar_sections_at(&h.hub, &p_base, now + 120).unwrap();
    assert_eq!(r_later, r_later_fresh, "cached and uncached sidebar.sections must match identically");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threads_list_single_pass_parity_and_zero_lock_batch() {
    let more = concat!(
        r#"{"$":"ThreadPinned","id":"t1","pinned":true,"at":1700000040}"#, "\n",
        r#"{"$":"ThreadSettled","id":"t2","at":1700000050}"#, "\n",
        r#"{"$":"ThreadCreated","id":"run-1","project":"p1","title":"HiddenMail","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000055}"#, "\n",
        r#"{"$":"SettingSet","key":"fork.t1","value":"t2","at":1700000060}"#, "\n",
        r#"{"$":"SettingSet","key":"usage.t1","value":"25000/100000","at":1700000061}"#, "\n",
    );
    let (h, port) = up_with("threads-parity", more).await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;

    // 1. Active (settled=false) for p1: only t1 (t2 is settled, mail-run-1 is hidden, t3 is archived in p2).
    let r_act = ask(&mut ws, 1, "threads.list", json!({"project":"p1","settled":false})).await;
    let ts = r_act["result"]["threads"].as_array().unwrap();
    assert_eq!(ts.len(), 1, "{r_act}");
    assert_eq!(ts[0]["id"], "t1");
    assert_eq!(ts[0]["pinned"], true);
    assert_eq!(ts[0]["forkOf"], "t2");
    assert_eq!(ts[0]["ctxPct"], 25);

    // 2. Settled (settled=true) for p1: only t2.
    let r_set = ask(&mut ws, 2, "threads.list", json!({"project":"p1","settled":true})).await;
    let ts = r_set["result"]["threads"].as_array().unwrap();
    assert_eq!(ts.len(), 1, "{r_set}");
    assert_eq!(ts[0]["id"], "t2");
    assert_eq!(ts[0]["settled"], true);

    // 3. All threads across all projects (project="", settled omitted): paginate with `before` cursor.
    let r_all = ask(&mut ws, 3, "threads.list", json!({"limit":1})).await;
    let first_page = r_all["result"]["threads"].as_array().unwrap();
    assert_eq!(first_page.len(), 1);
    let cursor = r_all["result"]["next"].as_str().expect("next cursor");
    let r_p2 = ask(&mut ws, 4, "threads.list", json!({"limit":10,"before":cursor})).await;
    let rest_page = r_p2["result"]["threads"].as_array().unwrap();
    assert_eq!(rest_page.len(), 2);
    assert!(r_p2["result"]["next"].is_null());
    let all_ids: Vec<&str> = first_page.iter().chain(rest_page.iter()).filter_map(|x| x["id"].as_str()).collect();
    assert_eq!(all_ids, vec!["t3", "t2", "t1"], "newest first, run-1 excluded");

    // 4. ThreadArchived is read as Settled (model.rs): t3 appears under settled=true for p2, archived=true is empty.
    let r_p2_set = ask(&mut ws, 5, "threads.list", json!({"project":"p2","settled":true})).await;
    let ts = r_p2_set["result"]["threads"].as_array().unwrap();
    assert_eq!(ts.len(), 1);
    assert_eq!(ts[0]["id"], "t3");
    let r_arch = ask(&mut ws, 6, "threads.list", json!({"archived":true})).await;
    assert_eq!(r_arch["result"]["threads"].as_array().unwrap().len(), 0);

    // 5. ThreadRowBatch parity vs thread_json_from_snap for t1 & t2.
    let ids = vec!["t1".to_string(), "t2".to_string()];
    let snaps = { let g = h.model().await; ThreadSnap::capture_many(h.store.path(), &g, ids.iter().map(String::as_str)) };
    let asks = open_ask_counts(&h.hub);
    let batch = ThreadRowBatch::build(&h.hub, &ids);
    for id in &ids {
        let batched = thread_json_batched_from_snap(&h.hub, id, &snaps[id], &asks, &batch);
        let single = thread_json_from_snap(&h.hub, id, &snaps[id], &asks);
        assert_eq!(batched, single, "batched row must match single row for {id}");
    }
}

#[tokio::test]
async fn the_prompt_switch_applies_to_both_ends_of_a_list() {
    let mut events = String::new();
    let mut ids = Vec::new();
    for i in 0..257 {
        let id = format!("row-{i}");
        for e in [
            json!({"$":"ThreadCreated","id":id,"title":"T","project":"p1","provider":"claude","at":1700000050}),
            json!({"$":"TurnChanged","thread":id,"state":"running","at":1700000051}),
            json!({"$":"TurnChanged","thread":id,"state":"completed","at":1700000052}),
            json!({"$":"SettingSet","key":format!("suggest.{id}"),"value":"hello","at":1700000053}),
        ] { events.push_str(&format!("{e}\n")); }
        ids.push(id);
    }
    let (h, _) = up_with("prompt-switch", &events).await;
    let pol = boot_unshared_policies(&h.hub).await;
    for id in [&ids[0], &ids[256]] {
        assert_eq!(pol.with_state(|st| crate::present::suggest::shown(st, id) == Some("hello")), Some(true));
    }
    let policy = crate::statehost::policy_of(&h.hub).unwrap();
    let chunks = ids.chunks(256).inspect(|chunk| {
        if chunk[0] == ids[256] {
            policy.fold_quiet(1, vec![json!({"$":"SettingSet","key":"agent.suggest","value":"off","at":1700000054})]);
        }
    });
    let batch = ThreadRowBatch::build_chunks(&h.hub, ids.len(), chunks);
    assert_eq!(batch.rows[&ids[256]].suggest, "");
    assert_eq!(batch.rows[&ids[0]].suggest, "");
}

// the next prompt a thread's agent predicted (present/suggest.rs) is on its row in a list, by itself and in a batch, and a change of it, or of its switch in Settings, sends the row
#[tokio::test]
async fn a_predicted_prompt_goes_with_its_threads_row() {
    let more = concat!(
        r#"{"$":"ThreadCreated","id":"t9","project":"p1","title":"Nine","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000055}"#, "\n",
        r#"{"$":"TurnChanged","thread":"t9","state":"running","at":1700000056}"#, "\n",
        r#"{"$":"TurnChanged","thread":"t9","state":"completed","at":1700000057}"#, "\n",
        r#"{"$":"SettingSet","key":"suggest.t9","value":"run the tests","at":1700000058}"#, "\n",
    );
    let (h, _) = up_with("suggest-row", more).await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let ids = vec!["t1".to_string(), "t9".to_string()];
    let snaps = { let g = h.model().await; ThreadSnap::capture_many(h.store.path(), &g, ids.iter().map(String::as_str)) };
    let asks = open_ask_counts(&h.hub);
    let batch = ThreadRowBatch::build(&h.hub, &ids);
    let row = thread_json_from_snap(&h.hub, "t9", &snaps["t9"], &asks);
    assert_eq!(row["suggest"], "run the tests");
    assert_eq!(thread_json_batched_from_snap(&h.hub, "t9", &snaps["t9"], &asks, &batch), row);
    assert!(thread_json_from_snap(&h.hub, "t1", &snaps["t1"], &asks).get("suggest").is_none(), "no key for a thread without one");
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Thread("t9".into())));
    for key in ["suggest.t9", crate::present::suggest::ON] {
        let line = [json!({"$":"SettingSet","key":key,"value":"x","at":1700000060}).to_string()];
        assert_eq!(deltas(&h.hub, 0, &line, &mut subs).await, vec![d(1, "thread", json!({"thread":row}))], "{key}");
    }
    let other = [json!({"$":"SettingSet","key":"suggest.t1","value":"x","at":1700000060}).to_string()];
    assert!(deltas(&h.hub, 0, &other, &mut subs).await.is_empty(), "a thread nobody has open is sent to nobody");
}

#[tokio::test]
async fn hidden_delta_preview_requires_a_recipient() {
    let more = r#"{"$":"ThreadCreated","id":"run-7","project":"p1","title":"Hidden","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000055}
{"$":"MessagePosted","thread":"run-7","msg":"m7","role":"user","text":"private preview","at":1700000056}
"#;
    let (h, _) = up_with("hidden-delta-preview", more).await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Lists));
    let hidden = [json!({"$":"ThreadRenamed","id":"run-7","title":"Hidden"}).to_string()];
    let key = (h.store.path().to_path_buf(), "run-7".to_string());
    assert!(!PREVIEWS.lock().unwrap().contains_key(&key));
    assert!(deltas(&h.hub, 0, &hidden, &mut subs).await.is_empty());
    assert!(subs.counts.is_empty());
    // A cold preview hydration always populates this store-specific cache entry.
    let hydrated = PREVIEWS.lock().unwrap().contains_key(&key);

    subs.subs.push((2, Topic::Thread("run-7".into())));
    let frames = deltas(&h.hub, 0, &hidden, &mut subs).await;
    let snap = ThreadSnap::capture(h.store.path(), &*h.model().await, "run-7").unwrap();
    let row = thread_json_from_snap(&h.hub, "run-7", &snap, &open_ask_counts(&h.hub));
    assert_eq!(row["preview"], "private preview");
    assert_eq!(frames, vec![d(2, "thread", json!({"thread":row}))]);
    assert!(subs.counts.is_empty());

    let visible = [json!({"$":"ThreadRenamed","id":"t1","title":"First"}).to_string()];
    let first = deltas(&h.hub, 0, &visible, &mut subs).await;
    assert_eq!(first.len(), 2);
    assert_eq!(first[0]["thread"]["id"], "t1");
    assert_eq!(first[1]["project"]["threadCount"], 2);
    assert_eq!(deltas(&h.hub, 0, &visible, &mut subs).await, first[..1]);
    assert!(!hydrated, "list-only hidden delta populated the preview cache");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn merged_row_matches_merged_rows_for_local_partnered_and_far() {
    let (h, _port) = up("merged-row-parity").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    h.mirrors().set_names(Arc::new(|| vec![("peer".into(), "Lab".into())]));
    h.mirrors().fold("peer", &[
        json!({"$":"ProjectCreated","id":"peer~pfar","title":"FarOnly","root":"/work/far","at":1700000100}),
        json!({"$":"ThreadCreated","id":"peer~tfar","project":"peer~pfar","title":"FarT","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000101}),
    ]);
    h.mirrors().set_origins("peer", &[("peer~pfar".into(), "".into())]);

    let projs = { let g = h.model().await; capture_projects(&g) };
    let asks = open_ask_counts(&h.hub);
    let all: HashMap<String, Value> = with_far(&h.hub, "", |far, un, _| {
        merged_rows(&h.hub, &projs, &asks, far, un).into_iter().map(|(_, id, v)| (id, v)).collect()
    });
    assert!(all.contains_key("p1") && all.contains_key("p2") && all.contains_key("peer~pfar"), "keys: {:?}", all.keys().collect::<Vec<_>>());
    for (id, expected) in &all {
        let got = merged_row(&h.hub, &projs, &asks, id);
        assert_eq!(got.as_ref(), Some(expected), "merged_row must match merged_rows for {id}");
    }
    assert!(merged_row(&h.hub, &projs, &asks, "nonexistent").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn far_pushes_parity_and_unchanged_skip() {
    // Other hubs can advance the process-wide roots generation between fingerprints.
    if crate::net::registry::run_cache_test_alone("data::tests::far_pushes_parity_and_unchanged_skip") { return; }
    // Start with an upgraded log. Otherwise boot_task commits autosettle.version
    // after booted() becomes true, changing sidebar_rev during the measurement.
    let (h, _port) = up_with("far-pushes-parity", concat!(
        r#"{"$":"SettingSet","key":"autosettle.version","value":"1","at":1700000032}"#, "\n"
    )).await;
    let _pol = boot_unshared_policies(&h.hub).await;
    h.mirrors().set_names(Arc::new(|| vec![("peer".into(), "Lab".into())]));
    h.mirrors().fold("peer", &[
        json!({"$":"ProjectCreated","id":"peer~p9","title":"RemoteLab","root":"/work/lab","at":1700000100}),
        json!({"$":"ThreadCreated","id":"peer~t9","project":"peer~p9","title":"FarThread","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000101}),
    ]);

    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Lists));

    // 1. Initial seed produces no diff pushes and records both fingerprints.
    let p0 = far_pushes(&h.hub, &mut subs).await;
    assert!(p0.is_empty(), "initial seed should emit nothing: {p0:?}");
    assert!(subs.far_threads_fp.is_some());
    assert!(subs.proj_fp.is_some());

    // 2. Unchanged tick skips work completely and emits nothing.
    let p1 = far_pushes(&h.hub, &mut subs).await;
    assert!(p1.is_empty());

    // 2b. High-frequency local non-sidebar commits (ActivityLogged, TurnUsage, ProjectStateSet, liveness.*)
    // must NOT bust either FarThreadsFp or MergedProjFp.
    let fp_threads_before = subs.far_threads_fp.clone();
    let fp_proj_before = subs.proj_fp.clone();
    h.commit(&json!({"$":"ActivityLogged","thread":"t2","act":"a99","tone":"info","kind":"tool","summary":"bash","at":1700000102})).await.unwrap();
    h.commit(&json!({"$":"ProjectStateSet","id":"p1","disposition":"priority","at":1700000103})).await.unwrap();
    h.commit(&json!({"$":"SettingSet","key":"liveness.t2","value":"{\"stalled\":false}","at":1700000104})).await.unwrap();
    let p1b = far_pushes(&h.hub, &mut subs).await;
    assert!(p1b.is_empty());
    assert_eq!(subs.far_threads_fp, fp_threads_before, "local churn must not bust FarThreadsFp");
    assert_eq!(subs.proj_fp, fp_proj_before, "local churn must not bust MergedProjFp");

    // 3. Mirror thread update emits exact thread push.
    h.mirrors().fold("peer", &[
        json!({"$":"ThreadRenamed","id":"peer~t9","title":"FarThreadV2","at":1700000105}),
    ]);
    let p2 = far_pushes(&h.hub, &mut subs).await;
    assert!(p2.iter().any(|f| f["k"] == "thread" && f["thread"]["id"] == "peer~t9" && f["thread"]["title"] == "FarThreadV2"), "expected far thread push: {p2:?}");

    // 4. Machine away transition emits thread/project updates.
    h.mirrors().set_away("peer", true);
    let p3 = far_pushes(&h.hub, &mut subs).await;
    assert!(p3.iter().any(|f| f["k"] == "thread" && f["thread"]["id"] == "peer~t9" && f["thread"]["mark"]["away"] == true), "expected away push: {p3:?}");

    // 5. Local AskOpened changes open_ask_counts -> emits updated project waiting count.
    h.commit(&json!({"$":"AskOpened","id":"q99","thread":"t2","kind":"approval","tool":"Bash","detail":"echo hi","options":"","at":1700000110})).await.unwrap();
    let p4 = far_pushes(&h.hub, &mut subs).await;
    assert!(p4.iter().any(|f| f["k"] == "project" && f["project"]["id"] == "p1" && f["project"]["waiting"] == 2), "expected ask-count project push: {p4:?}");
}

#[test]
fn select_top_k_threads_matches_full_sort_with_ties_and_more_flag() {
    let mut base: Vec<(u64, String)> = (0..13_030usize)
        .map(|i| ((i % 250) as u64 * 1000, format!("t-{:05}", (i * 7919) % 13_030)))
        .collect();
    for lim in [0usize, 1, 50, 200, 13_029, 13_030, 14_000] {
        let mut expected = base.clone();
        expected.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let expected_more = expected.len() > lim;
        expected.truncate(lim);

        let mut actual = base.clone();
        let actual_more = select_top_k_threads(&mut actual, lim);
        assert_eq!(actual_more, expected_more, "lim={lim}");
        assert_eq!(actual, expected, "lim={lim}");
    }
    base.clear();
    assert!(!select_top_k_threads(&mut base, 50));
    assert!(base.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sidebar_sections_parity_and_shared_join_cache() {
    if crate::net::registry::run_cache_test_alone("data::tests::sidebar_sections_parity_and_shared_join_cache") { return; }
    let _cache_guard = SIDEBAR_CACHE_TEST_LOCK.lock().await;
    let (h, _port) = up("sidebar-sections-parity").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    h.mirrors().set_here("desktop");
    h.mirrors().set_names(Arc::new(|| vec![("peer".into(), "Lab".into())]));
    h.mirrors().fold("peer", &[
        json!({"$":"ProjectCreated","id":"peer~p9","title":"RemoteLab","root":"/work/lab","at":1700000100}),
        json!({"$":"ThreadCreated","id":"peer~t9","project":"peer~p9","title":"FarThread","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000101}),
    ]);
    h.mirrors().set_origins("peer", &[("peer~p9".into(), "".into())]);
    let now = 1_700_000_200u64;

    // Helper: compute uncached reference output via `merged_of_with_far` (old path).
    let reference = |hub: &Arc<Hub>, p: &Value| -> Value {
        let pol = crate::statehost::policy_for(hub).unwrap();
        let mirrors = hub.mirrors();
        let mut open: std::collections::HashSet<String> = p["open"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
        let _ = &mut open;
        let (q, key, done) = (s(p, "query"), s(p, "page"), p["pageDone"] == true);
        let want_jump = p["jump"] == true;
        let here = mirrors.here();
        let (pick, chips) = mirrors.shown(|far| {
            let pick = machines::pick_of(s(p, "machine"), far);
            let marks = mirrors.marks(far.iter().map(|(n, _)| n.as_str()).chain([here.as_str()]));
            let none = HashMap::new();
            let rows = HashMap::new();
            let chips = machines::chips(far, &crate::present::screen::Unified { far: &none, marks: &marks, here: &here, rows: &rows }, &pick);
            (pick, chips)
        });
        mirrors.shown(|far| pol.with_state(|st| {
            crate::present::merged::merged_of_with_far(st, far, mirrors, |rows, _, _| {
                let c = crate::present::sections::Ctx { hub: "", now, query: q, open: &open, selected: "" };
                let (sections, jump, groups_to) = crate::present::sections::build_and_jump_cached_with_groups(
                    st, &rows, &Value::Null, &c, if want_jump { None } else { Some(Value::Null) }, None,
                );
                let sections = if pick.is_empty() { sections } else { crate::present::sections::build_picked(st, &rows, &Value::Null, &c, &pick) };
                let tabs = crate::present::sections::tabs_for(st, &sections, 0);
                let mut v = json!({"sections": sections, "groupsTo": groups_to, "tabs": tabs, "machines": chips});
                if want_jump { v["jump"] = jump; }
                if !key.is_empty() { v["page"] = crate::present::sections::page(st, &rows, key, &c, done); }
                v
            })
        })).unwrap()
    };

    let cases = vec![
        json!({}),
        json!({"jump": true}),
        json!({"machine": "@here"}),
        json!({"machine": "@here", "jump": true}),
        json!({"machine": "Lab"}),
        json!({"machine": "Lab", "jump": true}),
        json!({"page": "desktop/p1", "pageDone": false}),
        json!({"page": "desktop/p1", "pageDone": true, "jump": true}),
    ];
    for p in &cases {
        sidebar_sections_cache_clear();
        crate::present::screen::shared_join_cache_clear();
        let expected = reference(&h.hub, p);
        // 1st call populates SHARED_JOIN_CACHE; 2nd call (after clearing only SIDEBAR_SECTIONS_CACHE) exercises CachedMerged::hydrate.
        let got_cold = sidebar_sections_at(&h.hub, p, now).unwrap();
        assert_eq!(got_cold, expected, "cold parity mismatch for {p}");
        sidebar_sections_cache_clear();
        let hits_before = crate::present::screen::shared_join_cache_hits();
        let got_hydrated = sidebar_sections_at(&h.hub, p, now).unwrap();
        assert!(crate::present::screen::shared_join_cache_hits() > hits_before, "expected shared join hit for {p}");
        assert_eq!(got_hydrated, expected, "hydrated parity mismatch for {p}");
    }

    // Verify `with_far` / `join_full_cached` matches uncached `join_full`.
    let pol = crate::statehost::policy_for(&h.hub).unwrap();
    h.mirrors().shown(|far| {
        pol.with_state(|st| {
            let uncached = crate::present::screen::join_full(st, far, h.mirrors());
            let cached = crate::present::screen::join_full_cached(st, far, h.mirrors());
            assert_eq!(cached.far, uncached.far);
            assert_eq!(cached.rows, uncached.rows);
        }).unwrap();
    });

    // Verify `page` cache stays warm across ActivityLogged/ProjectStateSet/liveness.*, and busts on tok.tm.*.
    let p_page = json!({"page": "desktop/p1"});
    sidebar_sections_cache_clear();
    let _ = sidebar_sections_at(&h.hub, &p_page, now).unwrap();
    let hits0 = sidebar_sections_cache_hits();
    h.commit(&json!({"$":"ActivityLogged","thread":"t2","act":"a1","tone":"info","kind":"tool","summary":"ls","at":now + 1})).await.unwrap();
    h.commit(&json!({"$":"ProjectStateSet","id":"p1","disposition":"priority","at":now + 1})).await.unwrap();
    h.commit(&json!({"$":"SettingSet","key":"liveness.t2","value":"{\"stalled\":false}","at":now + 1})).await.unwrap();
    let _ = sidebar_sections_at(&h.hub, &p_page, now).unwrap();
    assert_eq!(sidebar_sections_cache_hits(), hits0 + 1, "page cache must survive non-usage local churn");
    h.commit(&json!({"$":"SettingSet","key":"tok.tm.t2","value":"claude:100,200,0,0","at":now + 2})).await.unwrap();
    let updated = sidebar_sections_at(&h.hub, &p_page, now).unwrap();
    assert_eq!(sidebar_sections_cache_hits(), hits0 + 1, "tok.tm.* must invalidate page cache");
    assert_eq!(updated, reference(&h.hub, &p_page), "updated page must match reference");

    // Verify `folder_gone` TTL cache + clear hook.
    let tmp = crate::plat::tmp::dir("folder-gone-cache");
    let sub = tmp.join("exists");
    std::fs::create_dir_all(&sub).unwrap();
    let sub_s = sub.to_string_lossy().to_string();
    folder_gone_cache_clear();
    assert!(!folder_gone(&sub_s));
    std::fs::remove_dir_all(&sub).unwrap();
    // Cached within TTL:
    assert!(!folder_gone(&sub_s));
    folder_gone_cache_clear();
    assert!(folder_gone(&sub_s));
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The web client draws the rail that comes with the thread: it lists the System page at once when the client says it has one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_opens_with_the_system_page_in_its_rail() {
    let t = crate::plat::tmp::dir("open-system"); let root = t.join("sys"); std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("sys.kicad_mbsch"), r#"(kicad_mbsch (title "Rover") (module "main" (pcb "main/main.kicad_pcb")))"#).unwrap();
    let root = root.to_string_lossy().into_owned();
    let more = [json!({"$":"ProjectCreated","id":"p9","title":"sys","root":root,"at":1700000040}), json!({"$":"ThreadCreated","id":"t9","project":"p9","title":"Sys","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000041})].map(|l| format!("{l}\n")).concat();
    let (_h, port) = up_with("open-system", &more).await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let row = |r: &Value| r["result"]["rail"]["rail"].as_array().unwrap().iter().any(|e| e["id"] == "system");
    let r = ask(&mut ws, 1, "thread.open", json!({"thread":"t9","system":true})).await;
    assert!(row(&r) && r["result"]["rail"]["has"]["system"] == true, "{r}");
    let r = ask(&mut ws, 2, "thread.open", json!({"thread":"t9"})).await;
    assert!(!row(&r), "a client without the page gets no row for it: {r}");
}

/// A project whose drive is gone: the list of projects comes with every project in it, and its thread opens with the viewer's pages offered. A line answers its
/// requests one after another, so each of these held everything the page or the phone asked for next.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_project_keeps_neither_the_list_nor_its_thread_waiting() {
    let t = crate::plat::tmp::dir("silent-list"); let root = t.join("gone").to_string_lossy().into_owned(); std::fs::create_dir(&root).unwrap();
    let more = [json!({"$":"ProjectCreated","id":"p9","title":"away","root":root,"at":1700000040}), json!({"$":"ThreadCreated","id":"t9","project":"p9","title":"Away","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000041})].map(|l| format!("{l}\n")).concat();
    let quiet = crate::files::reach::tests::silence(&root);
    // let go from a thread of its own after ten seconds, whatever happens: with every worker held the runtime's clock stands still too, and this would hang instead of fail
    let (back, wait) = std::sync::mpsc::channel::<()>(); let held = std::thread::spawn(move || { let _ = wait.recv_timeout(Duration::from_secs(10)); drop(quiet) });
    let (_h, port) = up_with("silent-list", &more).await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let within = crate::files::reach::tests::WAIT - Duration::from_millis(500); // (what a silenced folder is waited for at most, less a little)
    let t0 = std::time::Instant::now(); let r = tokio::time::timeout(within, ask(&mut ws, 1, "projects.list", json!({}))).await.expect("the list waits for the silent folder");
    let text = r["result"].to_string(); for id in ["\"p1\"", "\"p2\"", "\"p9\""] { assert!(text.contains(id), "{id}: {text}") }
    // the folder itself, asked by name: not called gone, only not known
    let at = root.clone(); assert!(!tokio::task::spawn_blocking(move || folder_gone(&at)).await.unwrap());
    let at = root.clone(); let (o, rel) = tokio::time::timeout(within, tokio::task::spawn_blocking(move || (crate::mirror::origin_of_root(&at), crate::mirror::repo_rel_of_root(&at)))).await.expect("where it comes from waits for the silent folder").unwrap(); assert_eq!((o.as_str(), rel.as_str()), ("", ""));
    let r = tokio::time::timeout(within, ask(&mut ws, 2, "viewer.rail", json!({"thread":"t9"}))).await.expect("the rail waits for the silent folder");
    assert_eq!(r["ok"], true, "{r}"); for k in ["board", "schematic", "mech"] { assert_eq!(r["result"]["has"][k], true, "{k}: {r}") }
    eprintln!("list, names and rail of a silent project: {:?}", t0.elapsed());
    // the drive is back: what is really there (nothing), and nothing false was kept
    assert!(t0.elapsed() < Duration::from_secs(10), "{:?}", t0.elapsed());
    drop(back); held.join().unwrap(); while crate::files::reach::ask(&root).await.is_err() { tokio::time::sleep(Duration::from_millis(5)).await }
    let r = ask(&mut ws, 3, "viewer.rail", json!({"thread":"t9"})).await; assert_eq!(r["result"]["has"]["board"], false, "{r}");
    folder_gone_cache_clear(); std::fs::remove_dir_all(&root).unwrap(); assert!(folder_gone(&root), "a folder that answers and is not there is gone");
}

/// A desktop's picture, a phone's sidebar, a commit and a linked machine's news at the same time. The picture took the mirrors and then the state, the sidebar the
/// state and then the mirrors: with the two writers waiting, all four waited for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_a_sidebar_a_commit_and_a_mirrors_news_never_wait_for_each_other() {
    if crate::net::registry::run_cache_test_alone("data::tests::a_picture_a_sidebar_a_commit_and_a_mirrors_news_never_wait_for_each_other") { return; }
    let _cache_guard = SIDEBAR_CACHE_TEST_LOCK.lock().await;
    let (h, _port) = up("lock-order").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    h.mirrors().set_here("desktop");
    h.mirrors().set_names(Arc::new(|| vec![("peer".into(), "Lab".into())]));
    h.mirrors().fold("peer", &[json!({"$":"ProjectCreated","id":"peer~p9","title":"RemoteLab","root":"/work/lab","at":1700000100})]);
    const ROUNDS: u64 = 150;
    let (tx, rx) = std::sync::mpsc::channel();
    let go = |name: &'static str, f: fn(&Arc<Hub>, u64)| { let (hub, tx) = (h.hub.clone(), tx.clone()); std::thread::spawn(move || { for i in 0..ROUNDS { f(&hub, i) } let _ = tx.send(name); }); };
    go("picture", |hub, _| { with_far(hub, "", |_, _, _| ()); hub.mirrors().shown(|_| { std::thread::sleep(Duration::from_millis(1)); crate::statehost::with_state_of(hub, |st| st.projects.len()) }); });
    go("sidebar", |hub, i| { sidebar_sections_at(hub, &json!({"jump":true}), 1_700_000_200 + i * 10_000_000).unwrap(); }); // (each past what the one before is good for)
    go("commit", |hub, i| { crate::statehost::policy_for(hub).unwrap().before_commit(1_000_000 + i, vec![json!({"$":"SettingSet","key":"lock.order","value":i.to_string(),"at":1700000200})]); std::thread::sleep(Duration::from_micros(300)); });
    go("news", |hub, i| { hub.mirrors().fold("peer", &[json!({"$":"ThreadCreated","id":format!("peer~t{i}"),"project":"peer~p9","title":"Far","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000101})]); std::thread::sleep(Duration::from_micros(300)); });
    drop(tx);
    let done = tokio::task::spawn_blocking(move || { let mut done = vec![]; while let Ok(n) = rx.recv_timeout(Duration::from_secs(60)) { done.push(n) } done.sort(); done }).await.unwrap();
    // this test is alone in its process: end that here, or the runtime waits at its end for tasks that wait for the same locks, and nothing is ever said
    if done.len() < 4 { eprintln!("HANG: only {done:?} came to an end; the others wait for each other, or panicked (see above)"); std::process::exit(101) }
    assert_eq!(done, ["commit", "news", "picture", "sidebar"], "those missing wait for each other, or ended with a panic");
}

/// Realistic-scale microbenchmark (~108 projects, ~13,000 threads, 2 linked far machines) proving
/// before/after speedups for `data.sidebar.sections`, `data.far_pushes`, `data.projects.list`, and `present.recent.join`.
/// Run with: `scripts/cargo-q test --offline --profile fast data::tests::bench_perf_data_sidebar_far_registry -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "perf microbenchmark: run with --profile fast or --release -- --ignored --nocapture"]
async fn bench_perf_data_sidebar_far_registry() {
    use std::time::Instant;
    let dir = crate::plat::tmp::dir("bench-sidebar-far-reg");
    std::fs::write(dir.join("token"), "tok").unwrap();

    let n_projs = 108usize;
    let n_threads = 13_000usize;
    let base_at = 1_700_000_000u64;
    let mut log = String::with_capacity(24 * 1024 * 1024);
    for p in 0..n_projs {
        use std::fmt::Write;
        let _ = writeln!(log, r#"{{"$":"ProjectCreated","id":"p{p}","title":"Project {p}","root":"/nonexistent/bench/p{p}","at":{}}}"#, base_at + p as u64);
    }
    for t in 0..n_threads {
        use std::fmt::Write;
        let p = t % n_projs;
        let at = base_at + 1000 + t as u64;
        let _ = writeln!(log, r#"{{"$":"ThreadCreated","id":"t{t}","project":"p{p}","title":"Thread {t}","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":{at}}}"#);
        if t % 3 == 0 {
            let _ = writeln!(log, r#"{{"$":"ThreadSettled","id":"t{t}","at":{}}}"#, at + 5);
        }
    }
    std::fs::write(dir.join("events.jsonl"), &log).unwrap();
    drop(log);

    let cfg = Cfg { home: dir.to_path_buf(), version: "0.17.3".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let _pol = boot_unshared_policies(&hub).await;
    hub.mirrors().set_here("desktop");
    hub.mirrors().set_names(Arc::new(|| vec![
        ("far1".into(), "laptop".into()),
        ("far2".into(), "cloud-box".into()),
    ]));
    for (link, off) in [("far1", 0usize), ("far2", 10usize)] {
        let mut evs = Vec::new();
        for p in 0..6usize {
            let pid = format!("{link}~fp{}", p + off);
            evs.push(json!({"$":"ProjectCreated","id":pid,"title":format!("FarProj {}", p + off),"root":format!("/far/{link}/p{p}"),"at":base_at + 500 + p as u64}));
            for t in 0..10usize {
                let tid = format!("{link}~ft{}_{t}", p + off);
                evs.push(json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("FarThread {t}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_at + 12_000 + (p * 10 + t) as u64}));
            }
        }
        hub.mirrors().fold(link, &evs);
        let origs: Vec<(String, String)> = (0..6usize).map(|p| (format!("{link}~fp{}", p + off), String::new())).collect();
        hub.mirrors().set_origins(link, &origs);
    }

    let now = base_at + 20_000;
    let pol = crate::statehost::policy_for(&hub).unwrap();
    let mirrors = hub.mirrors();

    // Seed registry with desktop + 2 remote machines.
    let mk_reg = |desk_seen: u64| {
        vec![crate::present::merged::RegProject {
            key: "github.com/org/shared".into(),
            name: "Shared".into(),
            origin: "github.com/org/shared".into(),
            machines: vec![
                crate::present::merged::RegMachine { machine: "desktop".into(), id: "p0".into(), folder: "/nonexistent/bench/p0".into(), seen: desk_seen },
                crate::present::merged::RegMachine { machine: "offbox".into(), id: "ox1".into(), folder: "/off/p0".into(), seen: base_at },
            ],
            threads: vec![
                crate::present::merged::RegThread { machine: "desktop".into(), id: "desktop~t0".into(), title: "Local".into(), status: "running".into(), activity: desk_seen, pinned: false },
                crate::present::merged::RegThread { machine: "offbox".into(), id: "offbox~ot1".into(), title: "Off".into(), status: "idle".into(), activity: base_at, pinned: false },
            ],
        }]
    };
    crate::net::registry::set_cached(mk_reg(now));

    // 1. data.sidebar.sections (miss): old uncached merged_of_with_far + json! clone vs new SharedJoin CachedMerged::hydrate
    let iters = 15usize;
    let p_sec = json!({});
    let t0 = Instant::now();
    for _ in 0..iters {
        let open = std::collections::HashSet::new();
        let _ = mirrors.shown(|far| pol.with_state(|st| {
            crate::present::merged::merged_of_with_far(st, far, mirrors, |rows, far, reg| {
                let c = crate::present::sections::Ctx { hub: "", now, query: "", open: &open, selected: "" };
                let (sections, _, groups_to) = crate::present::sections::build_and_jump_cached_with_groups(st, &rows, &Value::Null, &c, Some(Value::Null), None);
                let tabs = crate::present::sections::tabs_for(st, &sections, 0);
                let v = json!({"sections": sections, "groupsTo": groups_to, "tabs": tabs});
                let cloned = json!({"sections": &v["sections"]});
                let _vu = crate::present::screen::sections_valid_until(st, far, reg, &cloned["sections"], None, now);
                v
            })
        })).unwrap();
    }
    let sec_old_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // Warm shared join cache once, then measure sidebar_sections_at cache miss (using CachedMerged::hydrate)
    sidebar_sections_cache_clear();
    let _ = sidebar_sections_at(&hub, &p_sec, now).unwrap();
    let t0 = Instant::now();
    for _ in 0..iters {
        sidebar_sections_cache_clear();
        let _ = sidebar_sections_at(&hub, &p_sec, now).unwrap();
    }
    let sec_new_miss_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // Measure sidebar.sections hit across local here-only registry updates + ActivityLogged churn
    let hit_iters = 50usize;
    let t0 = Instant::now();
    for i in 0..hit_iters {
        crate::net::registry::set_cached(mk_reg(now + 100 + i as u64));
        let _ = sidebar_sections_at(&hub, &p_sec, now).unwrap();
    }
    let sec_hit_churn_ms = t0.elapsed().as_secs_f64() * 1000.0 / hit_iters as f64;

    // 2. data.projects.list: old uncached join_full + uncached Path::is_dir vs new join_full_cached + cached folder_gone
    let projs = { let g = hub.model().await; capture_projects(&g) };
    let asks = open_ask_counts(&hub);
    let t0 = Instant::now();
    for _ in 0..iters {
        folder_gone_cache_clear();
        let local_rows = build_local_project_rows(&hub, &projs, &asks);
        let here = mirrors.here();
        let _ = mirrors.shown(|far| {
            let join = pol.with_state(|st| crate::present::screen::join_full(st, far, mirrors)).unwrap();
            let marks = mirrors.marks(far.iter().map(|(n, _)| n.as_str()).chain([here.as_str()]));
            let un = crate::present::screen::Unified { far: &join.far, marks: &marks, here: &here, rows: &join.rows };
            merged_rows_from_local(&local_rows, far, &un)
        });
    }
    let proj_old_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // Warm folder_gone + shared join cache
    let _ = build_local_project_rows(&hub, &projs, &asks);
    let t0 = Instant::now();
    for _ in 0..iters {
        let local_rows = build_local_project_rows(&hub, &projs, &asks);
        let _ = with_far(&hub, "", |far, un, _| merged_rows_from_local(&local_rows, far, un));
    }
    let proj_new_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // 3. data.far_pushes under local commit churn (old store_len busting every tick vs new decoupled fp skip)
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Lists));
    let _ = far_pushes(&hub, &mut subs).await;
    let fp_iters = 50usize;
    let t0 = Instant::now();
    for i in 0..fp_iters {
        hub.commit(&json!({"$":"ActivityLogged","thread":"t0","act":format!("ba{i}"),"tone":"info","kind":"tool","summary":"ok","at":now + 10 + i as u64})).await.unwrap();
        crate::net::registry::set_cached(mk_reg(now + 200 + i as u64));
        let _ = far_pushes(&hub, &mut subs).await;
    }
    let fp_new_churn_ms = t0.elapsed().as_secs_f64() * 1000.0 / fp_iters as f64;

    // Old far_pushes miss cost (uncached join_full + build_local_project_rows + to_string diff)
    let t0 = Instant::now();
    for _ in 0..iters {
        folder_gone_cache_clear();
        let p = { let g = hub.model().await; capture_projects(&g) };
        let a = open_ask_counts(&hub);
        let lr = build_local_project_rows(&hub, &p, &a);
        let here = mirrors.here();
        let rows: HashMap<String, Value> = mirrors.shown(|far| {
            let join = pol.with_state(|st| crate::present::screen::join_full(st, far, mirrors)).unwrap();
            let marks = mirrors.marks(far.iter().map(|(n, _)| n.as_str()).chain([here.as_str()]));
            let un = crate::present::screen::Unified { far: &join.far, marks: &marks, here: &here, rows: &join.rows };
            merged_rows_from_local(&lr, far, &un).into_iter().map(|x| (x.1, x.2)).collect()
        });
        let digests: HashMap<String, String> = rows.iter().map(|(k, v)| (k.clone(), v.to_string())).collect();
        std::hint::black_box(digests);
    }
    let fp_old_churn_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // 4. present.recent.join under here-only registry churn: old uncached join vs shared_join_and_merged hit
    let t0 = Instant::now();
    for i in 0..iters {
        crate::net::registry::set_cached(mk_reg(now + 400 + i as u64));
        let _ = mirrors.shown(|far| pol.with_state(|st| crate::present::screen::join_full(st, far, mirrors)).unwrap());
    }
    let join_old_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t0 = Instant::now();
    for i in 0..hit_iters {
        crate::net::registry::set_cached(mk_reg(now + 500 + i as u64));
        let reg = crate::net::registry::cached_arc();
        let _ = mirrors.shown(|far| pol.with_state(|st| crate::present::screen::shared_join_and_merged(st, far, mirrors, &reg).0).unwrap());
    }
    let join_new_ms = t0.elapsed().as_secs_f64() * 1000.0 / hit_iters as f64;

    let _ = std::fs::remove_dir_all(&dir);

    println!("\n=== perf/data-sidebar-far-registry benchmark (108 projects, 13,000 threads, 2 far machines) ===");
    println!("data.sidebar.sections (miss)       : old = {:7.2} ms | new (hydrate) = {:6.2} ms ({:.1}x faster)", sec_old_ms, sec_new_miss_ms, sec_old_ms / sec_new_miss_ms.max(0.001));
    println!("data.sidebar.sections (reg churn)  : old = {:7.2} ms | new (hit)     = {:6.3} ms ({:.0}x faster)", sec_old_ms, sec_hit_churn_ms, sec_old_ms / sec_hit_churn_ms.max(0.001));
    println!("data.projects.list                 : old = {:7.2} ms | new           = {:6.2} ms ({:.1}x faster)", proj_old_ms, proj_new_ms, proj_old_ms / proj_new_ms.max(0.001));
    println!("data.far_pushes (local+reg churn)  : old = {:7.2} ms | new           = {:6.3} ms ({:.0}x faster)", fp_old_churn_ms, fp_new_churn_ms, fp_old_churn_ms / fp_new_churn_ms.max(0.001));
    println!("present.recent.join (here reg upd) : old = {:7.2} ms | new (hit)     = {:6.4} ms ({:.0}x faster)", join_old_ms, join_new_ms, join_old_ms / join_new_ms.max(0.0001));
}

#[test]
fn rpc_reply_preserves_wire_bytes_and_moves_payload() {
    let result = json!({"z":["x".repeat(65536), null], "a":false});
    let ptr = result["z"][0].as_str().unwrap().as_ptr();
    let old = json!({"t":"reply","id":"req","ok":true,"result":result});
    assert_ne!(old["result"]["z"][0].as_str().unwrap().as_ptr(), ptr);
    let moved = rpc_reply(json!("req"), Ok(result));
    assert_eq!(moved["result"]["z"][0].as_str().unwrap().as_ptr(), ptr);

    let error = json!({"message":"offline","errorCode":"away","machine":"peer"});
    for (actual, expected) in [
        (moved, old),
        (rpc_reply(Value::Null, Ok(Value::Null)), json!({"t":"reply","id":null,"ok":true,"result":null})),
        (rpc_reply(json!(7), Err(error.clone())), err_reply(json!(7), error)),
    ] {
        for json_mode in [true, false] {
            assert_eq!(pack(&actual, json_mode), pack(&expected, json_mode));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_reply_matches_on_immediate_and_deferred_paths() {
    let (_hub, port) = up("rpc-reply").await;
    // Whether a folder is `gone` is looked up in the background, for a short time, in a cache all tests share (one clears it): on a busy machine it can
    // turn up between the two calls. It has tests of its own (folder_gone); here the rows are compared without it.
    let no_gone = |mut v: Value| { for p in v["result"]["projects"].as_array_mut().expect("projects") { p.as_object_mut().unwrap().remove("gone"); } v };
    // projects.list ignores thread, but a far id routes the request through late_tx.
    let params = json!({"thread":"peer~t"});
    assert!(waits_far(&json!({"m":"projects.list","p":params})));
    let mut ws = open(port, "&enc=json").await;
    assert_eq!(next(&mut ws).await["t"], "hello");
    let mut expected = no_gone(ask(&mut ws, 1, "projects.list", json!({})).await);
    assert_eq!(expected["ok"], true);
    expected["id"] = json!(2);
    assert_eq!(no_gone(ask(&mut ws, 2, "projects.list", params.clone()).await), expected);
}

/// The first list after a start reads every thread's preview (`previews.rs`): together, not a page of rows per thread, and once for clients that ask at
/// the same time. Each is still the newest message with words of the thread's newest page, whoever wrote it, never a deleted one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_first_list_reads_all_previews_together_and_once() {
    const N: usize = 63;
    let (mut log, mut want) = (String::new(), HashMap::new());
    for i in 0..N {
        let th = format!("w{i}"); let mut n = 0;
        let mut add = |v: Value| { log += &format!("{v}\n"); };
        add(json!({"$":"ThreadCreated","id":th,"project":"p1","title":"W","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700001000}));
        let mut msg = |role: &str, text: &str| { n += 1; add(json!({"$":"MessagePosted","thread":th,"msg":format!("{th}-{n}"),"role":role,"text":text,"at":1700001000 + n})); };
        let old = format!("older words {i}"); let new = format!("newest words {i}");
        msg("user", "first"); msg("assistant", &old);
        let act = |k: usize| json!({"$":"ActivityLogged","thread":th,"act":format!("{th}-a{k}"),"tone":"tool","kind":"Bash","summary":"ls","at":1700002000});
        let shown = match i % 7 {
            0 => { msg("assistant", &new); new }
            1 => { for k in 0..3 { add(act(k)) } old }
            2 => { msg("system", &new); add(act(0)); new }
            3 => { msg("assistant", " \n"); old }
            4 => { msg("user", "\u{a0}"); msg("user", " "); old }
            5 => { msg("user", "taken back"); add(json!({"$":"MessageDeleted","thread":th,"msg":format!("{th}-3"),"at":1700003000})); old }
            _ => { for k in 0..25 { add(act(k)) } String::new() }
        };
        want.insert(th, shown);
    }
    let (h, port) = up_with("previews", &log).await;
    let mut wss = vec![]; for _ in 0..3 { let mut ws = open(port, "&enc=json").await; next(&mut ws).await; wss.push(ws) }
    h.hub.store.reset_get_many_calls();
    let all = futures_util::future::join_all(wss.iter_mut().map(|ws| ask(ws, 1, "shell.sync", json!({})))).await;
    let calls = h.hub.store.get_many_calls();
    for r in &all {
        let got: HashMap<String, String> = r["result"]["threads"].as_array().unwrap().iter().filter(|t| s(t, "id").starts_with('w')).map(|t| (s(t, "id").to_string(), s(t, "preview").to_string())).collect();
        assert_eq!(got, want);
    }
    assert!(calls <= 8, "{calls} log reads for the previews of {N} threads and three clients");
    // kept: a second list reads nothing, and a new message is shown at once
    h.hub.store.reset_get_many_calls();
    ask(&mut wss[0], 2, "threads.list", json!({"limit":200})).await;
    assert_eq!(h.hub.store.get_many_calls(), 0);
    h.hub.commit(&json!({"$":"MessagePosted","thread":"w0","msg":"w0-9","role":"assistant","text":"just now","at":1700009000})).await.unwrap();
    let r = ask(&mut wss[1], 3, "threads.list", json!({"limit":200})).await;
    assert_eq!(r["result"]["threads"].as_array().unwrap().iter().find(|t| t["id"] == "w0").unwrap()["preview"], "just now");
}

/// A new message in a table past 20,000 previews costs its own read, not every listed thread's again: the others are still held after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_new_message_in_a_long_list_keeps_the_other_previews() {
    let said = |th: &str, id: &str, text: &str| json!({"$":"MessagePosted","thread":th,"msg":id,"role":"assistant","text":text,"at":1700000099});
    let (h, port) = up_with("previews-many", &format!("{}\n{}\n", said("t2", "n2", "two"), said("t3", "n3", "three"))).await;
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    ask(&mut ws, 1, "threads.list", json!({})).await;
    let path = h.hub.store.path().to_path_buf();
    { let mut c = PREVIEWS.lock().unwrap(); for i in 0..20_001 { c.insert((path.clone(), format!("x{i}")), Default::default()); } }
    h.hub.commit(&said("t1", "n1", "just now")).await.unwrap();
    ask(&mut ws, 2, "threads.list", json!({})).await;
    let held = { let c = PREVIEWS.lock().unwrap(); ["t1", "t2", "t3"].iter().filter(|t| c.contains_key(&(path.clone(), t.to_string()))).count() };
    assert_eq!(held, 3, "previews held after one new message");
    let r = ask(&mut ws, 3, "shell.sync", json!({})).await;
    assert!(r["result"]["threads"].as_array().unwrap().iter().any(|t| t["preview"] == "just now"));
    let left = PREVIEWS.lock().unwrap().keys().filter(|(p, _)| *p == path).count();
    assert!((2..10).contains(&left), "a whole list drops what it does not hold: {left} left");
}
/// The table's bound: twice the list, and never less than 20,000.
#[test] fn a_list_past_the_bound_keeps_all_its_own_previews() {
    let path = std::path::PathBuf::from("/previews-bound");
    let count = || PREVIEWS.lock().unwrap().keys().filter(|(p, _)| *p == path).count();
    { let mut c = PREVIEWS.lock().unwrap(); for i in 0..25_300 { c.insert((path.clone(), format!("x{i}")), Default::default()); } }
    let mut listed: HashMap<String, ThreadSnap> = (0..25_300).map(|i| (format!("x{i}"), ThreadSnap { meta: Default::default(), tip: Default::default(), preview: None, preview_snap: None })).collect();
    previews::trim(&path, &listed); assert_eq!(count(), 25_300);
    listed.retain(|id, _| id == "x7");
    previews::trim(&path, &listed); assert_eq!(count(), 1);
}
/// `review.list` answers from the agents' world: every op of the thread wherever it is in the log, the same comments the whole log folds to,
/// a new op at once, and none of the log read for it (it read and searched the last 300,000 lines on each call).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_review_list_reads_its_threads_rows_and_not_the_log() {
    let op = |n: usize, th: &str, kind: &str, sum: Value| json!({"$":"ActivityLogged","thread":th,"act":format!("r{n}"),"tone":"review","kind":kind,"summary":sum.to_string(),"at":1700001000 + n}).to_string() + "\n";
    let mut more = String::new();
    for n in 0..1500 {
        let a = if n % 2 == 0 { json!({"file":"a.kicad_pcb","layer":"F.Cu","kind":"item","x":1.5,"y":n,"item":format!("R{n}")}) } else { json!({"file":"src/a.rs","kind":"code","side":"old","l0":n,"l1":n + 2,"hunk":"@@ -1 +1 @@","snip":"-a\n+b"}) };
        more += &op(n, "t2", "add", json!({"id":format!("c{n}"),"a":a,"text":format!("comment \"{n}\"\nµ"),"by":"person","parent":"","held":n % 5 == 0}));
        more += &op(n, "t2", "add", json!({"id":format!("c{n}-r"),"a":{},"text":"a reply","by":"claude","parent":format!("c{n}")}));
        match n % 7 { 1 => more += &op(n, "t2", "resolve", json!({"id":format!("c{n}"),"by":"person"})), 2 => more += &op(n, "t2", "drop", json!({"id":format!("c{n}")})), 3 => more += &op(n, "t2", "edit", json!({"id":format!("c{n}"),"text":"edited"})),
            4 => { more += &op(n, "t2", "resolve", json!({"id":format!("c{n}"),"by":"person"})); more += &op(n, "t2", "reopen", json!({"id":format!("c{n}"),"by":"person"})) } 5 => more += &op(n, "t2", "send", json!({"ids":[format!("c{n}")],"by":"person"})), _ => {} }
        more += &(json!({"$":"ActivityLogged","thread":"t1","act":format!("n{n}"),"tone":"tool","kind":"Bash","summary":"says \"tone\":\"review\" of t2","at":1700001000 + n}).to_string() + "\n");
    }
    let (hub, port) = up_with("review-list", &more).await;
    // the whole log folded, as the answer has it (the log is shorter than the old window)
    let whole = |th: &str| json!(crate::files::tail_comments(&hub, th).iter().map(|c| json!({"id":c.id,"text":c.text,"by":c.by,"at":c.at * 1000,"parent":c.parent,"resolved":c.resolved,"file":c.anchor.file,"layer":c.anchor.layer,"x":c.anchor.x,"y":c.anchor.y,"item":c.anchor.item,
        "kind":c.anchor.kind,"side":c.anchor.code.side,"l0":c.anchor.code.l0,"l1":c.anchor.code.l1,"held":c.held})).collect::<Vec<_>>());
    let same = |got: &Value, th: &str| assert_eq!(got["result"]["comments"].to_string(), serde_json::from_str::<Value>(&whole(th).to_string()).unwrap().to_string());
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let r = ask(&mut ws, 1, "review.list", json!({"thread":"t2"})).await; same(&r, "t2"); // no agents on this hub: still answered
    let bin = crate::plat::tmp::dir("data-review-list-bin");
    let ag = crate::agents::Agents::start_with(hub.hub.clone(), crate::agents::proc::Cli::standin(&bin)).await.unwrap();
    let r0 = hub.store.range_lines();
    for i in 0..5 { let r = ask(&mut ws, 10 + i, "review.list", json!({"thread":"t2"})).await; assert!(r["result"]["comments"].as_array().unwrap().len() > 2000, "{}", r["ok"]) }
    let read = hub.store.range_lines() - r0;
    assert!(read < hub.store.len(), "5 answers read {read} lines of a log of {}", hub.store.len());
    let r = ask(&mut ws, 20, "review.list", json!({"thread":"t2"})).await; same(&r, "t2");
    assert_eq!(ask(&mut ws, 21, "review.list", json!({"thread":"t1"})).await["result"], json!({"comments":[]}));
    // each op is in the next answer
    let (ok, a) = ag.tool_review_comment("t1", &json!({"op":"add","text":"new","file":"a.kicad_sch","x":2,"y":3})).await; assert!(ok); let id = a["id"].clone();
    let r = ask(&mut ws, 22, "review.list", json!({"thread":"t1"})).await; assert_eq!((&r["result"]["comments"][0]["id"], &r["result"]["comments"][0]["resolved"]), (&id, &json!(false)), "{r}"); same(&r, "t1");
    ag.tool_review_comment("t1", &json!({"op":"add","text":"answer","parent":id})).await; ag.tool_review_comment("t1", &json!({"op":"resolve","id":id})).await;
    let r = ask(&mut ws, 23, "review.list", json!({"thread":"t1"})).await; assert_eq!(r["result"]["comments"].as_array().unwrap().len(), 2); assert_eq!(r["result"]["comments"][0]["resolved"], true); same(&r, "t1");
    ag.tool_review_comment("t1", &json!({"op":"drop","id":id})).await;
    assert_eq!(ask(&mut ws, 24, "review.list", json!({"thread":"t1"})).await["result"], json!({"comments":[]}));
}

#[path = "live_tests.rs"]
mod live_tests;
#[path = "read_tests.rs"]
mod read_tests;

/// After a hub's start no linked machine has said its projects' origins yet: the list asks them all at once and waits 3 s for all of them
/// together, not for each silent one in turn; the ones that answer are merged in this answer, whatever stands before them.
#[tokio::test] async fn a_projects_list_asks_the_linked_machines_at_once() {
    use tokio::time::{sleep, Duration, Instant};
    struct Far { asks: std::sync::Mutex<Vec<(String, Instant)>> }
    impl crate::api::FarRouter for Far {
        fn wants(&self, _: &str, _: &Value) -> bool { false }
        fn call<'a>(&'a self, _: &'a Arc<Hub>, _: u64, _: &'a Value, _: &'a str, _: &'a Value) -> Fut<'a, Vec<Value>> { Box::pin(async { vec![] }) }
        fn mcp<'a>(&'a self, _: &'a Arc<Hub>, link: &'a str, _: &'a str, tool: &'a str, _: &'a Value) -> Fut<'a, Result<(bool, Value), String>> {
            assert_eq!(tool, "machine_list"); self.asks.lock().unwrap().push((link.into(), Instant::now()));
            Box::pin(async move {
                match link { "up1" => {} "up2" => sleep(Duration::from_secs(1)).await, "late" => sleep(Duration::from_secs(5)).await, _ => std::future::pending().await }
                Ok((true, json!({"projects":[{"id":"p","origin":"github.com/o/shared"}]})))
            })
        }
    }
    let (h, _) = up("links-at-once").await; let _pol = boot_unshared_policies(&h.hub).await; let far = Arc::new(Far { asks: Default::default() }); h.set_far_router(far.clone());
    let links = ["mute1", "mute2", "mute3", "up1", "up2", "late"]; // (the silent ones first)
    h.mirrors().set_names(Arc::new(move || links.map(|l| (l.to_string(), format!("m-{l}"))).to_vec()));
    for l in links { h.mirrors().fold(l, &[json!({"$":"ProjectCreated","id":format!("{l}~p"),"title":"Shared","root":"/w/shared","at":1})]); }
    let (mut c, _) = h.connect(false);
    tokio::time::pause();
    let took = |t: Instant| t.elapsed().as_millis();
    let t = Instant::now(); let r = call_core(&h.hub, &mut c, "projects.list", &json!({}), false).await.unwrap();
    assert!((3000..3100).contains(&took(t)), "one limit for all of them: {} ms", took(t));
    let asks = far.asks.lock().unwrap().clone(); assert_eq!(asks.len(), 6, "each once: {asks:?}"); assert!(asks.iter().all(|a| a.1 - t < Duration::from_millis(100)), "at once: {asks:?}");
    let row = |r: &Value| r["projects"].as_array().unwrap().iter().filter(|p| ["m-up1", "m-up2"].iter().all(|m| p["machines"].to_string().contains(m))).count();
    assert_eq!(row(&r), 1, "the two that answered are one row of this answer: {r}");
    // 1 s later: the same questions are still open, so nobody is asked or waited for a second time
    sleep(Duration::from_secs(1)).await; let t = Instant::now(); call_core(&h.hub, &mut c, "projects.list", &json!({}), false).await.unwrap();
    assert!(took(t) < 100, "a silent machine is waited for once: {} ms", took(t)); assert_eq!(far.asks.lock().unwrap().len(), 6);
    // an answer after the limit is still heard, and a machine that never answers is away after its own 15 s
    sleep(Duration::from_secs(2)).await; assert_eq!(h.mirrors().origin("late~p"), "github.com/o/shared");
    assert_eq!(crate::mirror::unknown_links(&h.hub), ["mute1", "mute2", "mute3"]);
    sleep(Duration::from_secs(10)).await; assert!(crate::mirror::unknown_links(&h.hub).is_empty());
    assert!(links[..3].iter().all(|l| h.mirrors().away_since(l).is_some()) && links[3..].iter().all(|l| h.mirrors().away_since(l).is_none()));
    let t = Instant::now(); call_core(&h.hub, &mut c, "projects.list", &json!({}), false).await.unwrap(); assert!(took(t) < 100); assert_eq!(far.asks.lock().unwrap().len(), 6);
}

async fn wait_for_policy_state(hub: &Arc<Hub>, pred: impl Fn(&crate::state::State) -> bool) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if crate::statehost::policy_for(hub).and_then(|p| p.with_state(|st| pred(st))) == Some(true) {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for policy state");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sidebar_sections_subcaches_groups_chats_and_pack_reply_parity() {
    let _cache_guard = SIDEBAR_CACHE_TEST_LOCK.lock().await;
    let (h, _) = up("sidebar-subcaches").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let now = crate::hub::now_ms() / 1000;
    let d1 = crate::plat::tmp::dir("sb-sub-p1");
    let d2 = crate::plat::tmp::dir("sb-sub-p2");
    h.commit_many(&[
        json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":d1.to_string_lossy(),"at":now - 600}),
        json!({"$":"ProjectCreated","id":"p2","title":"Beta","root":d2.to_string_lossy(),"at":now - 500}),
        json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Build","provider":"claude","at":now - 120}),
        json!({"$":"ThreadCreated","id":"c1","project":"chats","title":"Quick question","provider":"claude","at":now - 90}),
        json!({"$":"SettingSet","key":"sidebar.groups","value":"on","at":now - 80}),
    ]).await.unwrap();
    wait_for_policy_state(&h.hub, |st| {
        st.projects.contains_key("p2") && st.threads.contains_key("c1") && st.settings.get("sidebar.groups").map(String::as_str) == Some("on")
    }).await;

    let p_base = json!({});
    let p_open = json!({"open":["sec:quiet"]});

    // 1. Cold build populates outer + groups_to + chats caches.
    sidebar_sections_cache_clear();
    let entry = sidebar_sections_cached_at(&h.hub, &p_base, now).unwrap();
    let gid = entry.value["groupsTo"].as_array().and_then(|a| a.first()).and_then(|g| g["value"].as_str()).expect("non-empty groupsTo").to_string();

    // 2. Wire parity of `pack_reply_cached` vs `pack(&rpc_reply(...))` in both JSON and CBOR modes.
    for id in [json!(42), json!("req-7")] {
        for json_mode in [true, false] {
            let fast = pack_reply_cached(&id, &entry, json_mode);
            let ref_msg = pack(&rpc_reply(id.clone(), Ok(entry.value.clone())), json_mode);
            assert_eq!(fast, ref_msg, "pack_reply_cached mismatch for id={id} json_mode={json_mode}");
        }
    }

    // 3. Outer miss (different `open` param) reuses both `groups_to` and `chats` subcaches with 100% parity.
    // The look at the project folders goes on beside this, here and in other tests, and its end makes a new key: then once more from cold.
    let mut reused = Value::Null;
    let mut hit = (false, false);
    for _ in 0..20 {
        let before = (sidebar_groups_to_cache_hits(), sidebar_chats_cache_hits());
        reused = sidebar_sections_at(&h.hub, &p_open, now).unwrap();
        hit = (sidebar_groups_to_cache_hits() > before.0, sidebar_chats_cache_hits() > before.1);
        if hit == (true, true) { break }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        sidebar_sections_cache_clear();
        sidebar_sections_at(&h.hub, &p_base, now).unwrap();
    }
    assert_eq!(hit, (true, true), "expected a hit in the groups_to and the chats subcache on an outer miss");

    sidebar_sections_cache_clear();
    let cold_open = sidebar_sections_at(&h.hub, &p_open, now).unwrap();
    assert_eq!(reused, cold_open, "subcache-reused sidebar.sections must match cold build identically");

    // 4. Mutate group name -> invalidates groups_to subcache and matches cold build.
    let rename_key = format!("sidebar.group.name.{gid}");
    h.commit_many(&[
        json!({"$":"SettingSet","key":rename_key,"value":"Boards","at":now - 10}),
    ]).await.unwrap();
    wait_for_policy_state(&h.hub, |st| st.settings.get(&rename_key).map(String::as_str) == Some("Boards")).await;
    let after_group = sidebar_sections_at(&h.hub, &p_base, now).unwrap();
    assert!(after_group["groupsTo"].to_string().contains("Boards"), "groupsTo did not reflect rename: {}", after_group["groupsTo"]);
    sidebar_sections_cache_clear();
    assert_eq!(after_group, sidebar_sections_at(&h.hub, &p_base, now).unwrap());

    // 5. Add a new Quick Chat -> invalidates chats subcache and matches cold build.
    h.commit_many(&[
        json!({"$":"ThreadCreated","id":"c2","project":"chats","title":"Second quick chat","provider":"claude","at":now - 5}),
    ]).await.unwrap();
    wait_for_policy_state(&h.hub, |st| st.threads.contains_key("c2")).await;
    let after_chat = sidebar_sections_at(&h.hub, &p_base, now).unwrap();
    assert!(after_chat["sections"].to_string().contains("Second quick chat"));
    sidebar_sections_cache_clear();
    assert_eq!(after_chat, sidebar_sections_at(&h.hub, &p_base, now).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "release microbenchmark for sidebar.sections subcaches and zero-clone pack"]
async fn bench_sidebar_sections_subcaches_and_pack() {
    use std::time::Instant;
    let _cache_guard = SIDEBAR_CACHE_TEST_LOCK.lock().await;
    let (h, _) = up("bench-sidebar-sub").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let now = crate::hub::now_ms() / 1000;
    let mut evs = Vec::new();
    for g in 0..10 {
        evs.push(json!({"$":"SettingSet","key":format!("sidebar.group.name.g{g}"),"value":format!("Group {g}"),"at":now - 7200}));
    }
    for p in 0..60 {
        let pid = format!("p{p:02}");
        evs.push(json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p:02}"),"root":format!("/work/bp-bench-p{p:02}"),"at":now - 7000}));
        evs.push(json!({"$":"SettingSet","key":format!("sidebar.group.of.p{p:02}"),"value":format!("g{}", p % 10),"at":now - 6900}));
        for t in 0..30 {
            let tid = format!("t{p:02}_{t:02}");
            evs.push(json!({"$":"ThreadCreated","id":tid,"project":format!("p{p:02}"),"title":format!("Work item {p}-{t}"),"provider":"claude","at":now - 3600 + (t as u64 * 10)}));
        }
    }
    for c in 0..20 {
        evs.push(json!({"$":"ThreadCreated","id":format!("chat_{c:02}"),"project":"chats","title":format!("Quick chat {c:02}"),"provider":"claude","at":now - 1200 + (c as u64 * 10)}));
    }
    h.commit_many(&evs).await.unwrap();
    wait_for_policy_state(&h.hub, |st| st.threads.contains_key("chat_19") && st.projects.contains_key("p59")).await;

    let p_sec = json!({"open":["sec:quiet"]});
    let id = json!(1);
    let iters = 30usize;

    // Warm join cache once.
    sidebar_sections_cache_clear();
    let _ = sidebar_sections_cached_at(&h.hub, &p_sec, now).unwrap();

    // Miss with cold subcaches (old behavior: groups_to & chats rebuilt every miss + Value clone).
    let t0 = Instant::now();
    for _ in 0..iters {
        sidebar_sections_cache_clear();
        let v = sidebar_sections_at(&h.hub, &p_sec, now).unwrap();
        let _ = pack(&rpc_reply(id.clone(), Ok(v)), false);
    }
    let miss_cold_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // Miss with warm groups_to & chats subcaches + zero-clone pack.
    let _ = sidebar_sections_cached_at(&h.hub, &p_sec, now).unwrap();
    let t1 = Instant::now();
    for _ in 0..iters {
        sidebar_sections_outer_cache_clear();
        let e = sidebar_sections_cached_at(&h.hub, &p_sec, now).unwrap();
        let _ = pack_reply_cached(&id, &e, false);
    }
    let miss_warm_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // Hit: old Value::clone + re-encode CBOR vs new Arc + cached CBOR memcpy.
    let hit_iters = 200usize;
    let t2 = Instant::now();
    for _ in 0..hit_iters {
        let v = sidebar_sections_at(&h.hub, &p_sec, now).unwrap();
        let _ = pack(&rpc_reply(id.clone(), Ok(v)), false);
    }
    let hit_old_ms = t2.elapsed().as_secs_f64() * 1000.0 / hit_iters as f64;

    let t3 = Instant::now();
    for _ in 0..hit_iters {
        let e = sidebar_sections_cached_at(&h.hub, &p_sec, now).unwrap();
        let _ = pack_reply_cached(&id, &e, false);
    }
    let hit_new_ms = t3.elapsed().as_secs_f64() * 1000.0 / hit_iters as f64;

    println!(
        "BENCH_SIDEBAR_SECTIONS miss_cold_ms={miss_cold_ms:.2} miss_warm_subcache_ms={miss_warm_ms:.2} hit_old_ms={hit_old_ms:.3} hit_new_ms={hit_new_ms:.4} hit_speedup={:.1}x",
        hit_old_ms / hit_new_ms.max(0.0001)
    );
}

/// Holds the hub's writer before it writes, as a busy disk does, while `held` is set; the presses' own page of settings.
#[derive(Default)] struct SlowDisk { held: Mutex<bool>, go: std::sync::Condvar }
impl SlowDisk { fn hold(&self, on: bool) { *self.held.lock().unwrap() = on; self.go.notify_all(); } }
struct Slowly(Arc<SlowDisk>);
impl crate::api::Transform for Slowly {
    // (at most 20 s, then it lets go for good, not 20 s for each waiting line: a test that fails while the disk is held ends)
    // (`block_in_place`: the writer waits for a real disk off the runtime's threads. One that waits on such a thread can be the only one that listens to the sockets)
    fn before_commit(&self, _f: u64, e: Vec<Value>) -> Vec<Value> { tokio::task::block_in_place(|| { let (mut h, t) = self.0.go.wait_timeout_while(self.0.held.lock().unwrap(), Duration::from_secs(20), |h| *h).unwrap(); if t.timed_out() { *h = false } }); e }
    fn commit_failed(&self, _s: u64) {}
}
struct Page;
impl RpcHandler for Page {
    fn methods(&self) -> &'static [&'static str] { &["notify.page", "notify.page.act", "bots.voice"] }
    fn call<'a>(&'a self, h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if m == "notify.page" { return vec![json!({"t":"reply","id":id,"ok":true,"rows":[h.setting("notify.quiet").await]})] }
            if s(p, "value") == "panic" { panic!("a press that breaks") }
            if s(p, "action") != "notify-quiet" { return vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown action"})] }
            h.commit(&json!({"$":"SettingSet","key":"notify.quiet","value":s(p, "value"),"at":1})).await.unwrap();
            vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}
async fn slow_up(name: &str) -> (crate::hub::TestHub, u16, Arc<SlowDisk>) {
    let (hub, port) = up(name).await; let d = Arc::new(SlowDisk::default());
    hub.register_transform(Arc::new(Slowly(d.clone()))); hub.register_rpc(Arc::new(Page)); (hub, port, d)
}
async fn say(ws: &mut Ws, id: u64, m: &str, p: Value) { ws.send(Message::Text(json!({"id":id,"m":m,"p":p}).to_string().into())).await.unwrap() }
fn quiet(v: &str) -> Value { json!({"action":"notify-quiet","value":v,"fields":{}}) }
async fn replies(ws: &mut Ws, n: usize) -> Vec<Value> { let mut all = vec![]; while all.len() < n { let v = next(ws).await; if v["t"] == "reply" { all.push(v) } } all }
fn kept(hub: &Hub) -> Vec<String> { hub.store.all().iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["key"] == "notify.quiet").map(|e| s(&e, "value").to_string()).collect() }

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_sheet_cannot_replace_a_later_board_watch_or_its_resync() {
    struct Viewer;
    impl RpcHandler for Viewer {
        fn methods(&self) -> &'static [&'static str] { &["kicad.watch", "kicad.resync"] }
        fn call<'a>(&'a self, _: &'a Arc<Hub>, _: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
            Box::pin(async move {
                if s(p, "path").ends_with("slow.kicad_sch") { tokio::time::sleep(Duration::from_millis(150)).await; }
                let result = if m == "kicad.resync" { json!({"subscribed":p["key"] == "board"}) }
                    else { json!({"keys":[p["kind"]]}) };
                vec![json!({"t":"reply","id":id,"ok":true,"result":result})]
            })
        }
    }
    let root = crate::plat::tmp::dir("plot-watch-order");
    let project = json!({"$":"ProjectCreated","id":"plots","title":"plots","root":root.to_path_buf(),"at":1700000020});
    let thread = json!({"$":"ThreadCreated","id":"view","project":"plots","title":"View","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000021});
    let (hub, port) = up_with("plot-watch-order", &format!("{project}\n{thread}\n")).await;
    hub.register_rpc(Arc::new(Viewer));
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    for (i, kind, file) in [(1, "schematic", "slow.kicad_sch"), (2, "schematic", "io.kicad_sch"), (3, "", ""), (4, "board", "")] {
        say(&mut ws, i, "viewer.watch", json!({"thread":"view","kind":kind,"path":file})).await;
    }
    say(&mut ws, 5, "viewer.resync", json!({"key":"board"})).await;
    let got = replies(&mut ws, 5).await;
    assert!(got.iter().all(|r| r["ok"] == true), "{got:?}");
    assert_eq!(got.iter().map(|r| r["id"].as_u64().unwrap()).collect::<Vec<_>>(), [1,2,3,4,5]);
    assert_eq!(got[3]["result"]["keys"], json!(["board"]));
    assert_eq!(got[4]["result"]["subscribed"], true);
}

/// The swarm `r1` with the member thread t1, which is not woken yet; t2 is no member.
const SWARM: &str = "{\"$\":\"RoomSet\",\"id\":\"r1\",\"name\":\"lab\",\"members\":\"thread:t1\",\"kind\":\"swarm\",\"project\":\"p1\",\"goal\":\"g\",\"by\":\"\",\"state\":\"\",\"reason\":\"\",\"at\":1700000040}\n";
fn room_post(text: &str) -> Value { json!({"room":"r1","text":text,"clientId":format!("c-{text}"),"attachments":[]}) }
/// The posts, and the messages of a person, in the log's order.
fn said(hub: &Hub) -> Vec<String> { hub.store.all().iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["$"] == "RoomPosted" || e["$"] == "MessagePosted" && e["at"].as_u64() > Some(1700000100)).map(|e| s(&e, "text").to_string()).collect() }
async fn until(what: &str, f: impl Fn() -> bool) { for _ in 0..800 { if f() { return } tokio::time::sleep(Duration::from_millis(10)).await } panic!("{what}") }

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thread_opens_while_a_post_wakes_its_members_and_what_must_follow_the_post_does() {
    use std::sync::atomic::Ordering::SeqCst;
    let (hub, port) = up_with("post-beside", SWARM).await; let (_bots, door) = crate::bots::start_shut(hub.hub.clone()).await;
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    say(&mut ws, 1, "swarm.post", room_post("one")).await; say(&mut ws, 2, "room.post", room_post("two")).await;
    // the first answers that come are not the posts': a thread, the board with the post on it, a message to a thread that does not hear the room
    say(&mut ws, 3, "thread.entries", json!({"thread":"t1"})).await; say(&mut ws, 4, "message.send", json!({"thread":"t2","text":"elsewhere","clientId":"c-else"})).await;
    let r = replies(&mut ws, 2).await; assert_eq!(r.iter().map(|r| (r["id"].as_u64(), r["ok"].as_bool())).collect::<Vec<_>>(), [(Some(3), Some(true)), (Some(4), Some(true))], "{r:?}");
    until("the first post is on the board", || said(&hub).contains(&"one".to_string())).await;
    let board = ask(&mut ws, 5, "swarm.get", json!({"room":"r1"})).await; assert_eq!(board["result"]["posts"].as_array().map(Vec::len), Some(1), "{board}");
    assert!(door.heard.lock().unwrap().is_empty());
    // a message to a member, and the swarm's Stop, come after both posts
    say(&mut ws, 6, "message.send", json!({"thread":"t1","text":"to a member","clientId":"c-member"})).await; say(&mut ws, 7, "swarm.act", json!({"room":"r1","action":"stop"})).await;
    assert!(tokio::time::timeout(Duration::from_millis(400), replies(&mut ws, 1)).await.is_err(), "they wait");
    assert!(!said(&hub).contains(&"to a member".to_string()));
    door.shut.store(false, SeqCst);
    let r = replies(&mut ws, 4).await; assert!(r.iter().all(|r| r["ok"] == true), "{r:?}");
    let ids: Vec<_> = r.iter().filter_map(|r| r["id"].as_u64()).collect();
    let at = |id: u64| ids.iter().position(|i| *i == id).unwrap(); assert!(at(1) < at(2) && at(6) < at(7), "{ids:?}");
    let all: Vec<_> = said(&hub).into_iter().filter(|t| t != "elsewhere").collect(); assert_eq!(all[..3], ["one", "two", "to a member"], "{all:?}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn the_posts_of_a_page_that_left_are_all_made_once_and_in_order() {
    let (hub, port) = up_with("post-left", SWARM).await; let (_bots, door) = crate::bots::start_shut(hub.hub.clone()).await;
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    for (i, t) in ["a", "b", "c"].iter().enumerate() { say(&mut ws, i as u64 + 1, "swarm.post", room_post(t)).await }
    ask(&mut ws, 9, "thread.entries", json!({"thread":"t1"})).await; // all three are with the hub
    drop(ws);
    // the page is back before they are through, and sends the one again whose answer it did not get
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let again = ask(&mut ws, 1, "swarm.post", room_post("a")).await; assert_eq!(again["ok"], true, "{again}");
    door.shut.store(false, std::sync::atomic::Ordering::SeqCst);
    until("every post is heard", || door.heard.lock().unwrap().len() == 3).await;
    assert_eq!(ask(&mut ws, 2, "swarm.post", room_post("c")).await["ok"], true);
    assert_eq!(said(&hub), ["a", "b", "c"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thread_opens_while_a_press_waits_for_the_disk() {
    let (hub, port, disk) = slow_up("press-read").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    disk.hold(true);
    say(&mut ws, 1, "notify.page.act", quiet("on")).await; say(&mut ws, 2, "voice.page.act", quiet("off")).await;
    let r = ask(&mut ws, 3, "thread.entries", json!({"thread":"t1"})).await; assert_eq!(r["ok"], true, "{r}");
    assert!(kept(&hub).is_empty(), "nothing is written yet, and no press was answered");
    disk.hold(false);
    let r = replies(&mut ws, 2).await; assert_eq!(r.iter().map(|r| (r["id"].as_u64(), r["ok"].as_bool())).collect::<Vec<_>>(), [(Some(1), Some(true)), (Some(2), Some(true))]);
    assert_eq!(kept(&hub), ["on", "off"]);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn quick_presses_are_kept_in_their_order_also_past_a_full_queue() {
    let (hub, port, disk) = slow_up("press-order").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let n = PRESSES + 10; disk.hold(true);
    for i in 0..n { say(&mut ws, i as u64 + 1, "notify.page.act", quiet(&i.to_string())).await }
    // the queue is full and the loop waits for a place: a read asked now is answered after it, as before, and no press is lost
    say(&mut ws, 999, "ping.none", json!({})).await;
    assert!(tokio::time::timeout(Duration::from_millis(300), replies(&mut ws, 1)).await.is_err(), "the loop waits");
    disk.hold(false);
    let r = replies(&mut ws, n + 1).await;
    assert_eq!(r.iter().filter_map(|r| r["id"].as_u64()).filter(|i| *i != 999).collect::<Vec<_>>(), (1..=n as u64).collect::<Vec<_>>());
    assert_eq!(kept(&hub), (0..n).map(|i| i.to_string()).collect::<Vec<_>>());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn presses_of_a_phone_that_left_run_to_their_end() {
    let (hub, port, disk) = slow_up("press-left").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    disk.hold(true);
    for v in ["a", "b", "c"] { say(&mut ws, 1, "notify.page.act", quiet(v)).await }
    ask(&mut ws, 9, "thread.entries", json!({"thread":"t1"})).await; // all three are with the hub
    drop(ws); tokio::time::sleep(Duration::from_millis(200)).await; assert!(kept(&hub).is_empty());
    disk.hold(false);
    for _ in 0..500 { if kept(&hub).len() == 3 { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert_eq!(kept(&hub), ["a", "b", "c"]);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_refused_press_says_why_and_the_page_behind_it_shows_what_is_stored() {
    let (_hub, port, _disk) = slow_up("press-no").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    assert_eq!(ask(&mut ws, 1, "notify.page.act", quiet("on")).await["ok"], true);
    let r = ask(&mut ws, 2, "notify.page.act", json!({"action":"none","value":"off"})).await; assert_eq!((r["ok"].as_bool(), r["error"].as_str()), (Some(false), Some("unknown action")), "{r}");
    assert_eq!(ask(&mut ws, 3, "notify.page", json!({})).await["result"]["rows"], json!(["on"]));
    // one that breaks is answered as well, and the next one runs
    assert_eq!(ask(&mut ws, 4, "notify.page.act", quiet("panic")).await["ok"], false);
    assert_eq!(ask(&mut ws, 5, "notify.page.act", quiet("off")).await["ok"], true);
    assert_eq!(ask(&mut ws, 6, "notify.page", json!({})).await["result"]["rows"], json!(["off"]));
}

/// Answers `review.checks` when the test lets one go, and counts those that began, and the ticks between them.
struct Checks { go: tokio::sync::Semaphore, began: Mutex<Vec<String>> }
impl RpcHandler for Checks {
    fn methods(&self) -> &'static [&'static str] { &["review.checks", "review.bom", "review.tick"] }
    fn call<'a>(&'a self, _: &'a Arc<Hub>, _: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if m == "review.checks" { self.began.lock().unwrap().push(s(p, "commit").to_string()); self.go.acquire().await.unwrap().forget(); }
            if m == "review.tick" { self.began.lock().unwrap().push(format!("tick {}{}", s(p, "thread"), p["index"])); return vec![json!({"t":"reply","id":id,"ok":true,"result":{"ticked":{"tasks":[]}}})] }
            vec![json!({"t":"reply","id":id,"ok":true,"result":{"report":{"page":m,"line":p["commit"]}}})]
        })
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thread_opens_while_reviews_checks_run_and_the_checks_run_one_by_one() {
    let (hub, port) = up("checks-beside").await; let k = Arc::new(Checks { go: tokio::sync::Semaphore::new(0), began: Mutex::new(vec![]) }); hub.register_rpc(k.clone());
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let page = |c: &str| json!({"thread":"t1","page":"checks","commit":c});
    for (i, c) in [(1, "a"), (2, "b"), (3, "c")] { say(&mut ws, i, "review.page", page(c)).await }
    let quick = async { say(&mut ws, 4, "thread.entries", json!({"thread":"t1"})).await; say(&mut ws, 5, "review.page", json!({"thread":"t1","page":"bom"})).await; replies(&mut ws, 2).await };
    let r = tokio::time::timeout(Duration::from_secs(10), quick).await.expect("nothing waits for the checks");
    assert_eq!(r.iter().map(|r| (r["id"].as_u64(), r["ok"].as_bool())).collect::<Vec<_>>(), [(Some(4), Some(true)), (Some(5), Some(true))], "{r:?}");
    for _ in 0..500 { if !k.began.lock().unwrap().is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await }
    tokio::time::sleep(Duration::from_millis(100)).await; assert_eq!(*k.began.lock().unwrap(), ["a"], "the next one waits for it");
    k.go.add_permits(1); let r = replies(&mut ws, 1).await; assert_eq!((r[0]["id"].as_u64(), &r[0]["result"]["report"]["line"]), (Some(1), &json!("a")), "{r:?}");
    for _ in 0..500 { if k.began.lock().unwrap().len() == 2 { break } tokio::time::sleep(Duration::from_millis(10)).await }
    // the phone leaves: the one that runs ends, the one behind it never starts
    drop(ws); tokio::time::sleep(Duration::from_millis(300)).await; k.go.add_permits(5); tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*k.began.lock().unwrap(), ["a", "b"]);
}
/// Answers git's reads when the test lets one go, and notes what began.
struct Diffs { go: tokio::sync::Semaphore, began: Mutex<Vec<String>> }
impl RpcHandler for Diffs {
    fn methods(&self) -> &'static [&'static str] { &["git.diff", "git.review", "git.hunk"] }
    fn call<'a>(&'a self, _: &'a Arc<Hub>, _: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            self.began.lock().unwrap().push(format!("{m} {}", s(p, "thread")));
            if m != "git.hunk" { self.go.acquire().await.unwrap().forget(); }
            vec![json!({"t":"reply","id":id,"ok":true,"result":{"of":m}})]
        })
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thread_opens_while_git_reads_a_diff_and_a_hunk_is_staged_after_it() {
    let (hub, port) = up("diff-beside").await; let k = Arc::new(Diffs { go: tokio::sync::Semaphore::new(0), began: Mutex::new(vec![]) }); hub.register_rpc(k.clone());
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let began = |n: usize| { let k = k.clone(); async move { for _ in 0..500 { if k.began.lock().unwrap().len() >= n { break } tokio::time::sleep(Duration::from_millis(10)).await } tokio::time::sleep(Duration::from_millis(100)).await; k.began.lock().unwrap().clone() } };
    say(&mut ws, 1, "viewer.review", json!({"thread":"t1"})).await; say(&mut ws, 2, "viewer.diff", json!({"thread":"t1"})).await;
    let r = tokio::time::timeout(Duration::from_secs(10), ask(&mut ws, 3, "thread.entries", json!({"thread":"t1"}))).await.expect("nothing waits for git"); assert_eq!((r["id"].as_u64(), r["ok"].as_bool()), (Some(3), Some(true)), "{r}");
    assert_eq!(began(1).await, ["git.review t1"], "the next one waits for it");
    // a hunk of another thread (it may share the folder) goes behind both
    say(&mut ws, 4, "viewer.hunk", json!({"thread":"t2","action":"stage","file":"a","hunk":"h"})).await;
    k.go.add_permits(1); assert_eq!(began(2).await, ["git.review t1", "git.diff t1"]);
    k.go.add_permits(1); let r = replies(&mut ws, 3).await; assert!(r.iter().all(|r| r["ok"] == true), "{r:?}");
    assert_eq!(began(3).await, ["git.review t1", "git.diff t1", "git.hunk t2"]);
    // the phone leaves: the one that runs ends, the one behind it never starts
    say(&mut ws, 5, "viewer.review", json!({"thread":"t1"})).await; say(&mut ws, 6, "viewer.diff", json!({"thread":"t1"})).await; assert_eq!(began(4).await.len(), 4);
    drop(ws); tokio::time::sleep(Duration::from_millis(300)).await; k.go.add_permits(5); assert_eq!(began(5).await.len(), 4);
}
#[test] fn what_writes_a_project_waits_for_its_diffs_and_nothing_else_does() {
    let on = |m: &str, p: Value| behind_diffs(m, &p); let t = || json!({"thread":"t1"});
    for m in ["viewer.hunk", "viewer.git", "review.code", "review.tick", "files.act", "thread.restore", "viewer.optimize", "kicad.blood.edit", "mgmt.bom.edit", "plan.approve", "plan.update", "plan.seed", "plan.stop"] { assert!(on(m, t()), "{m}") }
    assert!(on("fab.profile", json!({"thread":"t1","action":"pick"})) && on("composer.run", json!({"thread":"t1","text":"/intent # Goal"})));
    for m in ["thread.entries", "message.send", "term.write", "files.load", "files.git", "viewer.diff", "viewer.review", "review.comment", "plan.get", "fab.profile"] { assert!(!on(m, t()), "{m}") }
    assert!(!on("fab.profile", json!({"thread":"t1","action":"get"})) && !on("composer.run", json!({"thread":"t1","text":"/intent"})) && !on("composer.run", json!({"thread":"t1","text":"/btw why"})));
    assert!(!on("files.act", json!({"thread":"link~t1"})), "its files are on the other machine");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_box_ticked_during_the_checks_goes_behind_them_and_holds_up_nothing() {
    let (hub, port) = up("checks-tick").await; let k = Arc::new(Checks { go: tokio::sync::Semaphore::new(0), began: Mutex::new(vec![]) }); hub.register_rpc(k.clone());
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let began = |n: usize| { let k = k.clone(); async move { for _ in 0..500 { if k.began.lock().unwrap().len() >= n { break } tokio::time::sleep(Duration::from_millis(10)).await } tokio::time::sleep(Duration::from_millis(100)).await; k.began.lock().unwrap().clone() } };
    let (page, tick) = (|c: &str| json!({"thread":"t1","page":"checks","commit":c}), |t: &str, i: u64| json!({"thread":t,"index":i}));
    say(&mut ws, 1, "review.page", page("a")).await; assert_eq!(began(1).await, ["a"]);
    say(&mut ws, 2, "review.tick", tick("t1", 0)).await; say(&mut ws, 3, "review.tick", tick("t1", 1)).await; say(&mut ws, 4, "review.page", page("b")).await;
    let r = tokio::time::timeout(Duration::from_secs(10), ask(&mut ws, 5, "thread.entries", json!({"thread":"t1"}))).await.expect("a tick that waits holds up nothing"); assert_eq!((r["id"].as_u64(), r["ok"].as_bool()), (Some(5), Some(true)));
    assert_eq!(began(1).await, ["a"], "the ticks wait for the checks of their thread");
    k.go.add_permits(1); let r = replies(&mut ws, 3).await;
    assert_eq!(r.iter().map(|r| (r["id"].as_u64(), r["ok"].as_bool())).collect::<Vec<_>>(), [(Some(1), Some(true)), (Some(2), Some(true)), (Some(3), Some(true))], "{r:?}");
    assert_eq!(began(4).await, ["a", "tick t10", "tick t11", "b"], "and the checks asked after them read them");
    // the phone ticks once more and leaves: the box is ticked all the same
    say(&mut ws, 6, "review.tick", tick("t1", 2)).await; ask(&mut ws, 7, "thread.entries", json!({"thread":"t1"})).await; drop(ws); tokio::time::sleep(Duration::from_millis(200)).await;
    k.go.add_permits(1); assert_eq!(began(5).await[4..], ["tick t12"]);
    // with no checks running a tick is answered in the loop, as before
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await; assert_eq!(ask(&mut ws, 8, "review.tick", tick("t1", 3)).await["ok"], true); assert_eq!(began(6).await[5..], ["tick t13"]);
}

/// Keeps what is set, and answers `thread.budget` and `thread.quota` with ok, remembering what they were asked.
struct Keeps(Mutex<Vec<(String, Value)>>);
impl RpcHandler for Keeps {
    fn methods(&self) -> &'static [&'static str] { &["setting.set", "thread.budget", "thread.quota", "queue.remove"] }
    fn call<'a>(&'a self, h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if m == "setting.set" { h.commit(&json!({"$":"SettingSet","key":s(p, "key"),"value":s(p, "value"),"at":1_700_000_040})).await.unwrap(); }
            else { self.0.lock().unwrap().push((m.to_string(), p.clone())); }
            vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_budget_or_quota_button_works_with_the_word_the_hub_put_on_it() {
    let (h, port) = up("pause-words").await;
    let keeps = Arc::new(Keeps(Mutex::new(vec![]))); h.hub.register_rpc(keeps.clone());
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    for (i, (m, sent, own)) in [
        ("thread.budget", "budget-raise", "raise"), ("thread.budget", "budget-unlimited", "unlimited"), ("thread.budget", "budget-default", "default"), ("thread.budget", "budget-stop", "stop"),
        ("thread.quota", "quota-continue", "continue"), ("thread.quota", "quota-default", "default"), ("thread.quota", "quota-stop", "stop"),
        // the request's own words go on working, and a word of the other request is not taken for one of its own
        ("thread.budget", "raise", "raise"), ("thread.quota", "continue", "continue"), ("thread.quota", "budget-stop", "budget-stop"),
    ].into_iter().enumerate() {
        let r = ask(&mut ws, 10 + i as u64, m, json!({"thread":"t1","action":sent,"value":"10"})).await;
        assert_eq!(r["ok"], true, "{sent}: {r}");
        let (got, p) = keeps.0.lock().unwrap().pop().unwrap();
        assert_eq!((got.as_str(), p["thread"].as_str(), p["action"].as_str()), (m, Some("t1"), Some(own)), "{sent}");
        if m == "thread.budget" { assert_eq!(p["value"], "10"); }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_goes_into_a_folder_and_out_again_by_its_menus_words() {
    let (h, port) = up("thread-file").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    h.hub.register_rpc(Arc::new(Keeps(Mutex::new(vec![]))));
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let r = ask(&mut ws, 10, "sidebar.sections", json!({"open":[]})).await;
    let key = r["result"]["sections"].as_array().unwrap().iter().flat_map(|x| x["rows"].as_array().into_iter().flatten()).find(|x| x["title"] == "alpha").unwrap()["key"].as_str().unwrap().to_string();
    let r = ask(&mut ws, 11, "sidebar.act", json!({"action":"folder-new","value":format!("{key}\u{1f}Power")})).await;
    assert_eq!(r["ok"], true, "{r}");
    let folder = crate::statehost::with_state_of(&h.hub, |st| crate::present::sections::folders_of(st, &key)[0].id.clone()).unwrap();
    let kept = || crate::statehost::with_state_of(&h.hub, |st| st.settings.get(&format!("{}t1", crate::present::sections::FOLDER_OF)).cloned().unwrap_or_default()).unwrap();

    let r = ask(&mut ws, 12, "thread.act", json!({"thread":"t1","action":"file","folder":folder})).await;
    assert_eq!((r["ok"].as_bool(), r["result"]["thread"]["id"].as_str()), (Some(true), Some("t1")), "{r}");
    assert_eq!(kept(), folder);
    // an app from before `folder` sends the row's own word: refused in words, and the thread stays where it is
    for (i, p) in [json!({"thread":"t1","action":"file"}), json!({"thread":"t1","action":"file","folder":"no-such"})].into_iter().enumerate() {
        let r = ask(&mut ws, 13 + i as u64, "thread.act", p).await;
        assert!(r["ok"] == false && !r.to_string().contains("action:"), "{r}");
        assert_eq!(kept(), folder);
    }
    let r = ask(&mut ws, 15, "thread.act", json!({"thread":"t1","action":"unfile"})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(kept(), "");
}

/// Answers `thread.restore` as the agents' handler does, and remembers what it was asked.
struct Restores(Mutex<Vec<Value>>);
impl RpcHandler for Restores {
    fn methods(&self) -> &'static [&'static str] { &["thread.restore"] }
    fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            self.0.lock().unwrap().push(p.clone());
            vec![if p["turn"] == 1 { json!({"t":"reply","id":id,"ok":true}) } else { json!({"t":"reply","id":id,"ok":false,"error":"no snapshot of this thread"}) }]
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phone_presses_restore_to_before_this_and_a_browser_may_not() {
    let (h, port) = up_with("thread-restore", "{\"$\":\"ActivityLogged\",\"thread\":\"t1\",\"act\":\"s1\",\"tone\":\"info\",\"kind\":\"git\",\"summary\":\"Snapshot before turn 1: abcdef1 (2 files)\",\"at\":1700000012}\n").await;
    let restores = Arc::new(Restores(Mutex::new(vec![]))); h.hub.register_rpc(restores.clone());
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    // (what the app sends: the entry's own `restore`, turn and commit)
    let r = ask(&mut ws, 10, "thread.restore", json!({"thread":"t1","turn":1,"commit":"abcdef1"})).await;
    assert_eq!((r["ok"].as_bool(), &r["result"]), (Some(true), &json!({})), "{r}");
    assert_eq!(restores.0.lock().unwrap().pop(), Some(json!({"thread":"t1","turn":1,"commit":"abcdef1"})));
    // the hub's refusal is the phone's answer
    let r = ask(&mut ws, 11, "thread.restore", json!({"thread":"t1","turn":7,"commit":"abcdef1"})).await;
    assert!(r["ok"] == false && r.to_string().contains("no snapshot"), "{r}");
    restores.0.lock().unwrap().clear();
    let r = ask(&mut ws, 12, "thread.restore", json!({"thread":"no-such","turn":1,"commit":"abcdef1"})).await;
    assert!(r["ok"] == false && r.to_string().contains("unknown thread"), "{r}");
    assert!(restores.0.lock().unwrap().is_empty(), "an unknown thread is refused before anything is asked");
    // it changes files: a paired browser stays refused
    assert_eq!(webpolicy::policy("thread.restore", &json!({"thread":"t1","turn":1,"commit":"abcdef1"})), webpolicy::Policy::Denied);
}

#[test]
fn far_thread_digest_matches_thread_json_exactly() {
    let mut st = crate::state::State::default();
    st.apply(&json!({"$":"ProjectCreated","id":"p~1","title":"P","root":"/p","at":100}));
    let cases = [
        ("m~t1", "plain title", "p~1", "completed", false, false, false, false, false),
        ("m~t2", "title | with \"quotes\" & \n newline", "p~1", "running", true, false, false, true, false),
        ("m~t3", "failed settled", "p~1", "failed", false, true, false, false, true),
        ("m~t4", "archived pinned", "p~1", "completed", false, false, true, true, true),
    ];
    let mut seen_digests = HashSet::new();
    for (id, title, proj, turn, asking, settled, archived, pinned, away) in cases {
        st.apply(&json!({"$":"ThreadCreated","id":id,"project":proj,"title":title,"provider":"claude","model":"","at":1000}));
        st.apply(&json!({"$":"TurnChanged","thread":id,"state":turn,"at":1010}));
        if asking {
            st.apply(&json!({"$":"AskOpened","id":format!("a_{id}"),"thread":id,"kind":"input","tool":"ask","detail":"?","options":"","at":1015}));
        }
        if settled {
            st.apply(&json!({"$":"ThreadSettled","id":id,"at":1020}));
        }
        if archived {
            st.apply(&json!({"$":"ThreadArchived","id":id,"archived":true,"at":1025}));
        }
        if pinned {
            st.apply(&json!({"$":"ThreadPinned","id":id,"pinned":true,"at":1030}));
        }
        let mark = crate::mirror::mark_of("peer", away);
        let shown_proj = "local_p1";
        let t = st.threads.get(id).unwrap();
        let suggest = crate::present::suggest::shown(&st, id).filter(|_| crate::present::suggest::on(&setting_of(crate::present::suggest::ON)));
        let got = far_thread_digest(t, asking, shown_proj, &mark["away"], suggest.as_deref());
        // Deterministic for identical inputs
        assert_eq!(got, far_thread_digest(t, asking, shown_proj, &mark["away"], suggest.as_deref()));
        assert!(seen_digests.insert(got), "distinct cases must produce distinct digests for {id}");
        // Single-field sensitivity checks: every field mutation changes the u128 digest
        assert_ne!(got, far_thread_digest(t, !asking, shown_proj, &mark["away"], suggest.as_deref()), "asking sensitivity");
        assert_ne!(got, far_thread_digest(t, asking, "other_proj", &mark["away"], suggest.as_deref()), "project sensitivity");
        assert_ne!(got, far_thread_digest(t, asking, shown_proj, &json!(!away), suggest.as_deref()), "away sensitivity");
        assert_ne!(got, far_thread_digest(t, asking, shown_proj, &mark["away"], Some("next step")), "suggest sensitivity");
        let mut t_title = t.clone();
        t_title.title.push('!');
        assert_ne!(got, far_thread_digest(&t_title, asking, shown_proj, &mark["away"], suggest.as_deref()), "title sensitivity");
        let mut t_act = t.clone();
        t_act.activity += 1;
        assert_ne!(got, far_thread_digest(&t_act, asking, shown_proj, &mark["away"], suggest.as_deref()), "updatedAt sensitivity");
        let mut t_arch = t.clone();
        t_arch.archived = !t_arch.archived;
        assert_ne!(got, far_thread_digest(&t_arch, asking, shown_proj, &mark["away"], suggest.as_deref()), "archived sensitivity");
    }
}

#[test]
fn project_base_stats_visible_threads_and_far_stats_parity() {
    // 1. Verify project_base_stats_in_state (via project_visible_thread_ids) matches full project_threads scan
    //    even with 76% PB_RUN hidden bot runs, archived, deleted, and settled threads.
    let mut st = crate::state::State::new();
    st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/p1","at":100}));
    for i in 0..40u64 {
        let tid = format!("t{i}");
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p1","title":"T","at":1000 + i}));
        if i % 3 == 0 { st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":1100 + i})); }
        if i % 5 == 0 { st.apply(&json!({"$":"ThreadArchived","id":tid,"archived":true,"at":1200 + i})); }
        if i % 11 == 0 { st.apply(&json!({"$":"ThreadDeleted","id":tid,"at":1300 + i})); }
    }
    for i in 0..120u64 {
        let rid = format!("run_bot_{i}");
        st.apply(&json!({"$":"ThreadCreated","id":rid,"project":"p1","title":"Run","at":2000 + i}));
        st.apply(&json!({"$":"RunSet","id":rid,"bot":"b1","thread":rid,"state":"done","at":2000 + i}));
    }
    st.rebuild_pebble_index();
    let got = project_base_stats_in_state(&st, "p1");
    let (mut exp_count, mut exp_settled, mut exp_updated) = (0usize, 0usize, 0u64);
    for tid in st.pebble.project_threads("p1").into_iter().flatten() {
        let Some(t) = st.threads.get(tid) else { continue };
        if t.deleted || st.run_hidden(tid) { continue }
        if !t.archived {
            exp_count += 1;
            if shelf_flags(t).1 { exp_settled += 1; }
        }
        exp_updated = exp_updated.max(t.activity.max(t.created));
    }
    assert_eq!((got.count, got.settled, got.updated), (exp_count, exp_settled, exp_updated));

    // 2. Verify far_project_stats / partners_with_stats / project_rows_with_stats match per-project scans
    let mut far_st = crate::state::State::new();
    far_st.apply(&json!({"$":"ProjectCreated","id":"m~fp1","title":"FP1","root":"/fp1","at":500}));
    far_st.apply(&json!({"$":"ProjectCreated","id":"m~fp2","title":"FP2","root":"/fp2","at":600}));
    far_st.apply(&json!({"$":"ProjectCreated","id":"m~fp3","title":"FP3","root":"/fp3","at":700}));
    far_st.apply(&json!({"$":"ThreadCreated","id":"m~ft1","project":"m~fp1","title":"A","at":1000}));
    far_st.apply(&json!({"$":"ThreadCreated","id":"m~ft2","project":"m~fp1","title":"B","at":1100}));
    far_st.apply(&json!({"$":"ThreadSettled","id":"m~ft2","manual":true,"at":1150}));
    far_st.apply(&json!({"$":"ThreadCreated","id":"m~ft3","project":"m~fp1","title":"Arch","at":1500}));
    far_st.apply(&json!({"$":"ThreadArchived","id":"m~ft3","archived":true,"at":1510}));
    far_st.apply(&json!({"$":"AskOpened","id":"m~a1","thread":"m~ft1","kind":"input","tool":"ask","detail":"?","options":"","at":1200}));
    far_st.apply(&json!({"$":"ThreadCreated","id":"m~ft4","project":"m~fp2","title":"C","at":2000}));
    far_st.rebuild_pebble_index();
    let far: Vec<(String, &crate::state::State)> = vec![("peer".to_string(), &far_st)];
    let mut join = HashMap::new();
    join.insert("m~fp1".to_string(), "p1".to_string());
    let far_stats = machines::far_stats_by_machine(&far, "");
    let ps = machines::partners_with_stats(&far_stats, &join);
    let p1_partners = ps.get("p1").expect("p1 partner");
    assert_eq!(p1_partners.len(), 1);
    assert_eq!(p1_partners[0].count, 3);
    assert_eq!(p1_partners[0].settled, 2);
    assert_eq!(p1_partners[0].updated, ms(1500));
    assert_eq!(p1_partners[0].waiting, 1);
    let marks = HashMap::from([("peer".to_string(), crate::mirror::mark_of("peer", false))]);
    let rows_map = HashMap::new();
    let un = crate::present::screen::Unified { far: &join, marks: &marks, here: "desktop", rows: &rows_map };
    let rows = machines::project_rows_with_stats(&far_stats, &join, &un);
    assert_eq!(rows.len(), 2);
    for (_, pid, v) in &rows {
        let single = machines::project_json(pid, &far_st, &marks["peer"], &un, "peer").unwrap();
        assert_eq!(v, &single, "project_rows_with_stats mismatch for {pid}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn far_pushes_per_machine_incremental_diff_detects_single_machine_change_and_removal() {
    let (h, _port) = up("far-inc-diff").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    h.mirrors().set_here("desktop");
    h.mirrors().set_names(Arc::new(|| vec![
        ("m1".into(), "M1".into()),
        ("m2".into(), "M2".into()),
        ("m3".into(), "M3".into()),
    ]));
    for (lk, idx) in [("m1", 1u64), ("m2", 2), ("m3", 3)] {
        h.mirrors().fold(lk, &[
            json!({"$":"ProjectCreated","id":format!("{lk}~p"),"title":format!("P{idx}"),"root":"/p","at":1000}),
            json!({"$":"ThreadCreated","id":format!("{lk}~t1"),"project":format!("{lk}~p"),"title":"One","provider":"claude","model":"","at":2000}),
            json!({"$":"ThreadCreated","id":format!("{lk}~t2"),"project":format!("{lk}~p"),"title":"Two","provider":"claude","model":"","at":2100}),
        ]);
    }
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Lists));
    // First tick seeds caches with no pushes
    assert!(far_pushes(&h.hub, &mut subs).await.is_empty());
    // Mutate only m2: rename m2~t1 and delete m2~t2
    h.mirrors().fold("m2", &[
        json!({"$":"ThreadRenamed","id":"m2~t1","title":"One Updated","at":3000}),
        json!({"$":"ThreadDeleted","id":"m2~t2","at":3100}),
    ]);
    let pushes = far_pushes(&h.hub, &mut subs).await;
    let thread_pushes: Vec<&str> = pushes.iter().filter(|v| v["k"] == "thread").filter_map(|v| v["thread"]["id"].as_str()).collect();
    let removed_pushes: Vec<&str> = pushes.iter().filter(|v| v["k"] == "thread.removed").filter_map(|v| v["id"].as_str()).collect();
    assert_eq!(thread_pushes, vec!["m2~t1"]);
    assert_eq!(removed_pushes, vec!["m2~t2"]);
    // Next tick with no changes pushes nothing
    assert!(far_pushes(&h.hub, &mut subs).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_proj_stats_cache_hits_and_room_posted_skips_far_pushes() {
    if crate::net::registry::run_cache_test_alone("data::tests::local_proj_stats_cache_hits_and_room_posted_skips_far_pushes") { return; }
    let (h, _port) = up("proj-stats-cache").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let mut evs = Vec::new();
    for p in 0..15 {
        evs.push(json!({"$":"ProjectCreated","id":format!("cp{p}"),"title":format!("Proj {p}"),"root":"","at":1700001000 + p}));
        for t in 0..4 {
            evs.push(json!({"$":"ThreadCreated","id":format!("ct{p}_{t}"),"project":format!("cp{p}"),"title":"t","provider":"claude","model":"","at":1700001100 + p * 10 + t}));
        }
    }
    h.hub.commit_many(&evs).await.unwrap();
    // Wait for Policy to fold the new projects/threads.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if crate::statehost::with_state_of(&h.hub, |st| st.projects.contains_key("cp14")).unwrap_or(false) { break }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    local_proj_stats_cache_clear();
    let projs = { let g = h.hub.model().await; capture_projects(&g) };
    let asks = open_ask_counts(&h.hub);
    let r1 = build_local_project_rows_with(&h.hub, &projs, &asks, true);
    let misses_cold = LOCAL_PROJ_STATS_MISSES.load(std::sync::atomic::Ordering::Relaxed);
    assert!(misses_cold >= 15);

    // Second call with no mutations: 100% cache hits.
    let hits_before = LOCAL_PROJ_STATS_HITS.load(std::sync::atomic::Ordering::Relaxed);
    let misses_before = LOCAL_PROJ_STATS_MISSES.load(std::sync::atomic::Ordering::Relaxed);
    let r2 = build_local_project_rows_with(&h.hub, &projs, &asks, true);
    assert_eq!(r1.len(), r2.len());
    assert!(LOCAL_PROJ_STATS_HITS.load(std::sync::atomic::Ordering::Relaxed) >= hits_before + 15);
    assert_eq!(LOCAL_PROJ_STATS_MISSES.load(std::sync::atomic::Ordering::Relaxed), misses_before);

    // Mutate only 1 project (`cp3`): only 1 miss, rest hit cache!
    h.hub.commit(&json!({"$":"ThreadSettled","id":"ct3_0","at":1700002000})).await.unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if crate::statehost::with_state_of(&h.hub, |st| st.threads.get("ct3_0").is_some_and(|t| shelf_flags(t).1)).unwrap_or(false) { break }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let hits_b = LOCAL_PROJ_STATS_HITS.load(std::sync::atomic::Ordering::Relaxed);
    let misses_b = LOCAL_PROJ_STATS_MISSES.load(std::sync::atomic::Ordering::Relaxed);
    let r3 = build_local_project_rows_with(&h.hub, &projs, &asks, true);
    let cp3_row = r3.iter().find(|(id, _)| id == "cp3").unwrap();
    assert_eq!(cp3_row.1["settledCount"], 1);
    assert_eq!(LOCAL_PROJ_STATS_MISSES.load(std::sync::atomic::Ordering::Relaxed), misses_b + 1, "only mutated project should miss cache");
    assert!(LOCAL_PROJ_STATS_HITS.load(std::sync::atomic::Ordering::Relaxed) >= hits_b + 14, "untouched projects must hit cache");

    // Verify `far_pushes` skips project rebuild on `RoomPosted` churn via `local_proj_sig`.
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Lists));
    let _ = far_pushes(&h.hub, &mut subs).await;
    assert!(subs.local_proj_sig.is_some());
    let hits_before_room = LOCAL_PROJ_STATS_HITS.load(std::sync::atomic::Ordering::Relaxed);
    let misses_before_room = LOCAL_PROJ_STATS_MISSES.load(std::sync::atomic::Ordering::Relaxed);
    h.hub.commit(&json!({"$":"RoomPosted","room":"r1","id":"rp1","from":"bot","text":"hello","at":1700003000})).await.unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let old_fp = subs.proj_fp.clone();
    while std::time::Instant::now() < deadline {
        if MergedProjFp::of(&h.hub, FarThreadsFp::of(&h.hub)) != old_fp.clone().unwrap() { break }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let pushes = far_pushes(&h.hub, &mut subs).await;
    assert!(pushes.is_empty(), "RoomPosted must not emit project pushes");
    assert_eq!(LOCAL_PROJ_STATS_HITS.load(std::sync::atomic::Ordering::Relaxed), hits_before_room, "RoomPosted must skip build_local_project_rows entirely");
    assert_eq!(LOCAL_PROJ_STATS_MISSES.load(std::sync::atomic::Ordering::Relaxed), misses_before_room);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn bench_perf_farpushes_and_local_proj_rows() {
    let (h, _port) = up("bench-fp-proj").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let mut evs = Vec::new();
    for p in 0..80 {
        evs.push(json!({"$":"ProjectCreated","id":format!("bp{p}"),"title":format!("BenchProj {p}"),"root":"","at":1700001000 + p}));
        for t in 0..120 {
            evs.push(json!({"$":"ThreadCreated","id":format!("bt{p}_{t}"),"project":format!("bp{p}"),"title":"t","provider":"claude","model":"","at":1700001100 + p * 200 + t}));
        }
    }
    for c in evs.chunks(1000) { h.hub.commit_many(c).await.unwrap(); }
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if crate::statehost::with_state_of(&h.hub, |st| st.projects.contains_key("bp79")).unwrap_or(false) { break }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Seed 300 far threads in a mirror.
    h.mirrors().set_here("desktop");
    h.mirrors().set_names(Arc::new(|| vec![("peer".into(), "Peer".into())]));
    let mut far_evs = vec![json!({"$":"ProjectCreated","id":"peer~fp0","title":"FarP","root":"/far","at":1700001000})];
    for i in 0..300 {
        far_evs.push(json!({"$":"ThreadCreated","id":format!("peer~ft{i}"),"project":"peer~fp0","title":format!("Far {i}"),"provider":"claude","model":"","at":1700002000 + i}));
    }
    h.mirrors().fold("peer", &far_evs);

    let projs = { let g = h.hub.model().await; capture_projects(&g) };
    let asks = open_ask_counts(&h.hub);

    // 1. build_local_project_rows: cold uncached vs warm cached (1 project mutated outside timer)
    let t0 = std::time::Instant::now();
    for _ in 0..20 {
        local_proj_stats_cache_clear();
        let _ = build_local_project_rows_with(&h.hub, &projs, &asks, true);
    }
    let cold_proj_ms = t0.elapsed().as_secs_f64() * 1000.0 / 20.0;

    let _ = build_local_project_rows_with(&h.hub, &projs, &asks, true);
    let mut warm_total = Duration::ZERO;
    for i in 0..10 {
        h.hub.commit(&json!({"$":"ThreadRenamed","id":"bt0_0","title":format!("r{i}"),"at":1700009000 + i})).await.unwrap();
        let t1 = std::time::Instant::now();
        let _ = build_local_project_rows_with(&h.hub, &projs, &asks, true);
        warm_total += t1.elapsed();
    }
    let warm_proj_ms = warm_total.as_secs_f64() * 1000.0 / 10.0;

    // 2. data.far_pushes (far threads phase): old `thread_rows_batch_from_snaps` over 300 far threads vs new digest-first `far_pushes` (projects already warm)
    let empty_snaps = HashMap::new();
    let empty_asks = HashMap::new();
    let far_ids: Vec<String> = (0..300).map(|i| format!("peer~ft{i}")).collect();
    let join = HashMap::new();
    let t2 = std::time::Instant::now();
    for _ in 0..20 {
        let _ = thread_rows_batch_from_snaps(&h.hub, &empty_snaps, &far_ids, &empty_asks, &join);
    }
    let old_far_ms = t2.elapsed().as_secs_f64() * 1000.0 / 20.0;

    let mut subs_far = Subs::default();
    subs_far.subs.push((1, Topic::Lists));
    let _ = far_pushes(&h.hub, &mut subs_far).await;
    let t3 = std::time::Instant::now();
    for _ in 0..20 {
        // Force far_threads_fp miss while keeping proj_fp warm to isolate the far-threads phase.
        subs_far.far_threads_fp = None;
        let _ = far_pushes(&h.hub, &mut subs_far).await;
    }
    let new_far_ms = t3.elapsed().as_secs_f64() * 1000.0 / 20.0;

    // 3. data.far_pushes under RoomPosted churn (local_proj_sig skip vs old full project rebuild)
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Lists));
    let _ = far_pushes(&h.hub, &mut subs).await;
    let mut room_total = Duration::ZERO;
    for i in 0..10 {
        h.hub.commit(&json!({"$":"RoomPosted","room":"r1","id":format!("rp{i}"),"from":"bot","text":"hi","at":1700010000 + i})).await.unwrap();
        let t4 = std::time::Instant::now();
        let _ = far_pushes(&h.hub, &mut subs).await;
        room_total += t4.elapsed();
    }
    let room_churn_ms = room_total.as_secs_f64() * 1000.0 / 10.0;

    println!("build_local_project_rows (80p x 120t): cold = {cold_proj_ms:.3} ms | warm (1p mutated) = {warm_proj_ms:.3} ms ({:.1}x faster)", cold_proj_ms / warm_proj_ms.max(0.0001));
    println!("data.far_pushes (300 far threads)    : old batch = {old_far_ms:.3} ms | new digest-first = {new_far_ms:.3} ms ({:.1}x faster)", old_far_ms / new_far_ms.max(0.0001));
    println!("data.far_pushes (RoomPosted churn)   : new local_proj_sig skip = {room_churn_ms:.4} ms");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "perf microbenchmark; run with --ignored --nocapture"]
async fn bench_data_projects_list_and_far_pushes_live_scale() {
    // 1. project_base_stats_in_state with 76% PB_RUN hidden runs (14,000 threads in Backplane project)
    let mut st = crate::state::State::new();
    st.apply(&json!({"$":"ProjectCreated","id":"bp","title":"Backplane","root":"/bp","at":100}));
    for i in 0..3_400u64 {
        let tid = format!("v{i}");
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"bp","title":"Vis","at":1000 + i}));
        if i > 20 { st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":1005 + i})); }
    }
    for i in 0..10_600u64 {
        let rid = format!("run_b_{i}");
        st.apply(&json!({"$":"ThreadCreated","id":rid,"project":"bp","title":"Run","at":5000 + i}));
        st.apply(&json!({"$":"RunSet","id":rid,"bot":"b1","thread":rid,"state":"done","at":5000 + i}));
    }
    st.rebuild_pebble_index();
    let iters = 50u32;
    let t0 = std::time::Instant::now();
    for _ in 0..iters {
        let mut count = 0usize;
        let mut settled = 0usize;
        let mut updated = 0u64;
        for tid in st.pebble.project_threads("bp").into_iter().flatten() {
            let Some(t) = st.threads.get(tid) else { continue };
            if t.deleted || st.run_hidden(tid) { continue }
            if !t.archived { count += 1; if shelf_flags(t).1 { settled += 1; } }
            updated = updated.max(t.activity.max(t.created));
        }
        std::hint::black_box((count, settled, updated));
    }
    let old_stats_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    let t1 = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(project_base_stats_in_state(&st, "bp"));
    }
    let new_stats_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // 2. merged_rows_from_local across 3 far machines x 25 projects x 300 threads
    let mut far_states = Vec::new();
    let mut join = HashMap::new();
    for mi in 0..3usize {
        let mut fst = crate::state::State::new();
        for pi in 0..25usize {
            let pid = format!("m{mi}~fp{pi}");
            fst.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("FP{pi}"),"root":format!("/fp{pi}"),"at":100}));
            if pi < 15 { join.insert(pid.clone(), format!("lp{pi}")); }
            for ti in 0..12usize {
                let tid = format!("m{mi}~t_{pi}_{ti}");
                fst.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":"T","at":1000 + (pi * 20 + ti) as u64}));
            }
        }
        fst.rebuild_pebble_index();
        far_states.push((format!("peer{mi}"), fst));
    }
    let far_refs: Vec<(String, &crate::state::State)> = far_states.iter().map(|(n, s)| (n.clone(), s)).collect();
    let marks: HashMap<String, Value> = (0..3).map(|i| (format!("peer{i}"), crate::mirror::mark_of(&format!("peer{i}"), false))).collect();
    let rows_map = HashMap::new();
    let un = crate::present::screen::Unified { far: &join, marks: &marks, here: "desktop", rows: &rows_map };
    // Simulate old quadratic partners + project_rows
    let t2 = std::time::Instant::now();
    for _ in 0..iters {
        let mut cnt = 0usize;
        for (_, fst) in &far_refs {
            for (fid, _) in &join {
                if !fst.projects.get(fid).map_or(false, |p| !p.removed) { continue }
                let n = fst.threads.iter().filter(|(tid, t)| t.project == *fid && !t.deleted && !fst.run_hidden(tid)).count();
                cnt += n;
            }
            for id in fst.projects.keys() {
                if join.contains_key(id) { continue }
                if let Some(v) = machines::project_json(id, fst, &marks["peer0"], &un, "peer0") {
                    cnt += v["threadCount"].as_u64().unwrap_or(0) as usize;
                }
            }
        }
        std::hint::black_box(cnt);
    }
    let old_far_merge_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    let t3 = std::time::Instant::now();
    for _ in 0..iters {
        let far_stats = machines::far_stats_by_machine(&far_refs, "");
        let ps = machines::partners_with_stats(&far_stats, &join);
        let pr = machines::project_rows_with_stats(&far_stats, &join, &un);
        std::hint::black_box((ps.len(), pr.len()));
    }
    let new_far_merge_ms = t3.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // 3. far_pushes across 3 far machines x 300 threads (1 machine mutated)
    let (h, _port) = up("bench-far-pushes-3m").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    h.mirrors().set_here("desktop");
    h.mirrors().set_names(Arc::new(|| vec![
        ("m0".into(), "M0".into()),
        ("m1".into(), "M1".into()),
        ("m2".into(), "M2".into()),
    ]));
    for mi in 0..3usize {
        let mut fevs = vec![json!({"$":"ProjectCreated","id":format!("m{mi}~fp0"),"title":"FP","root":"/fp","at":100})];
        for ti in 0..300usize {
            fevs.push(json!({"$":"ThreadCreated","id":format!("m{mi}~t{ti}"),"project":format!("m{mi}~fp0"),"title":format!("Thread {ti}"),"provider":"claude","model":"","at":1000 + ti as u64}));
        }
        h.mirrors().fold(&format!("m{mi}"), &fevs);
    }
    // Old string-format digest across all 3 machines (900 threads) vs new zero-alloc u128 digest across 1 dirty machine (300 threads)
    let t4 = std::time::Instant::now();
    for _ in 0..iters {
        let mut map = HashMap::with_capacity(900);
        for (_, fst) in &far_refs {
            for (id, t) in &fst.threads {
                let title_j = serde_json::to_string(&t.title).unwrap_or_default();
                let proj_j = serde_json::to_string(&t.project).unwrap_or_default();
                let s = format!("{}|\"idle\"|{title_j}|false|{}|false|{proj_j}|false|null", ms(t.activity.max(t.created)), t.archived);
                map.insert(id.clone(), s);
            }
        }
        std::hint::black_box(map);
    }
    let old_digest_ms = t4.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    let t4b = std::time::Instant::now();
    let away_false = json!(false);
    for _ in 0..iters {
        let mut map = HashMap::with_capacity(300);
        for (id, t) in &far_refs[1].1.threads {
            let d = far_thread_digest(t, false, &t.project, &away_false, None);
            map.insert(id.clone(), d);
        }
        std::hint::black_box(map);
    }
    let new_digest_ms = t4b.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Lists));
    let _ = far_pushes(&h.hub, &mut subs).await;
    let mut fp_total = Duration::ZERO;
    for i in 0..iters {
        h.mirrors().fold("m1", &[json!({"$":"ThreadRenamed","id":"m1~t0","title":format!("T {i}"),"at":5000 + i as u64})]);
        let t5 = std::time::Instant::now();
        let out = far_pushes(&h.hub, &mut subs).await;
        fp_total += t5.elapsed();
        std::hint::black_box(out);
    }
    let new_far_push_ms = fp_total.as_secs_f64() * 1000.0 / iters as f64;

    eprintln!(
        "BENCH_DATA_LIVE_SCALE:\n  \
         project_base_stats (14k threads, 76% runs): old={old_stats_ms:.3}ms | new={new_stats_ms:.3}ms ({:.1}x faster)\n  \
         far_merged_rows (3m x 25p x 300t)         : old={old_far_merge_ms:.3}ms | new={new_far_merge_ms:.3}ms ({:.1}x faster)\n  \
         far_thread_digest (3m->1m inc, zero-alloc): old_str_3m={old_digest_ms:.3}ms | new_u128_1m={new_digest_ms:.3}ms ({:.1}x faster) | full far_pushes={new_far_push_ms:.3}ms",
        old_stats_ms / new_stats_ms.max(0.0001),
        old_far_merge_ms / new_far_merge_ms.max(0.0001),
        old_digest_ms / new_digest_ms.max(0.0001),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accounts_fast_path_handles_signin_and_enforces_browser_policy() {
    let (h, port) = up_with("accounts-fast", "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1700000040}\n").await;
    let bin = crate::plat::tmp::dir("accounts-fast-bin");
    let mgr = crate::settings::accounts_hub::start_cli(&h.hub, None, crate::agents::proc::Cli::standin(&bin));
    let al = json!({"provider":"claude","state":"ok","phase":"complete","at":now_ms()/1000,"windows":[{"scope":"five_hour","used_percent":20.0}]});
    let w = mgr.plant("claude", "Work", "w@x.com", al.clone()).await;
    let w2 = mgr.plant("claude", "Personal", "p@x.com", al).await;

    // 1. Native data/1 socket over wire::serve_with: all four accounts methods (including signin)
    // stay well within the 2 MiB Windows tokio-rt-worker debug stack.
    let mut ws = open(port, "&enc=json").await;
    let _hello = next(&mut ws).await;
    let page = ask(&mut ws, 1, "accounts.page", json!({})).await;
    assert_eq!(page["ok"], true, "{page}");
    assert!(page["result"]["web"].is_null(), "native socket is not tagged web: {page}");
    let usage = ask(&mut ws, 2, "accounts.usage", json!({"frame":"7d","profile":w.0,"action":"remove"})).await;
    assert_eq!(usage["ok"], true, "{usage}");
    let view = ask(&mut ws, 3, "account.view", json!({"profile":w.0})).await;
    assert_eq!(view["ok"], true, "{view}");
    let signin = ask(&mut ws, 4, "account.act", json!({"profile":w.0,"action":"signin"})).await;
    assert_eq!(signin["ok"], true, "{signin}");
    drop(ws);

    // 2. Paired browser socket: webpolicy still refuses denied account actions and for_browser
    // still strips browser-disallowed controls on the fast path.
    let (reg, _routes) = crate::net::start::open(&h.hub.cfg.home, "127.0.0.1", 0).unwrap();
    let (req_json, poll_cookie) = reg.browser_request("person@example.com", "Test Browser").unwrap();
    assert!(reg.browser_decide(req_json["id"].as_str().unwrap(), true));
    let session_cookie = reg.browser_wait("person@example.com", &poll_cookie).await.unwrap().unwrap();
    let device_id = reg.browser_verify("person@example.com", &session_cookie, None, false).unwrap();

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (h2, r2, dev2) = (h.hub.clone(), reg.clone(), device_id.clone());
    let srv = tokio::spawn(async move { socket_with_reg(h2, server_io, true, Principal::Browser { device_id: dev2 }, "browser.example".into(), Some(r2), None, false).await });
    let (mut bws, _) = tokio_tungstenite::client_async("ws://browser.example/ws?data=1&enc=json", client_io).await.unwrap();
    let hello: Value = serde_json::from_str(&bws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(hello["t"], "hello");

    let bpage = {
        bws.send(Message::Text(json!({"id":10,"m":"accounts.page","p":{}}).to_string().into())).await.unwrap();
        loop {
            let m: Value = serde_json::from_str(&bws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
            if m["t"] == "reply" && m["id"] == 10 { break m }
        }
    };
    assert_eq!(bpage["ok"], true, "{bpage}");
    assert_eq!(bpage["result"]["web"], true, "for_browser must run on fast path: {bpage}");
    for pv in bpage["result"]["providers"].as_array().unwrap() {
        if pv["provider"] == "claude-sync" {
            assert_eq!(pv["add"], "", "browser must not receive claude-sync add control: {pv}");
        }
    }

    for (i, params) in [
        json!({"profile": w.0, "action": "remove"}),
        json!({"profile": w.0, "action": "default"}),
        json!({"provider": "claude-sync", "action": "add"}),
    ].into_iter().enumerate() {
        let id = 20 + i as u64;
        bws.send(Message::Text(json!({"id":id,"m":"account.act","p":params}).to_string().into())).await.unwrap();
        let rep = loop {
            let m: Value = serde_json::from_str(&bws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
            if m["t"] == "reply" && m["id"] == id { break m }
        };
        assert_eq!(rep["ok"], false, "browser action {params} must be denied: {rep}");
        assert_eq!(rep["error"], "not allowed for browser", "browser action {params}: {rep}");
    }

    let bsignin = {
        bws.send(Message::Text(json!({"id":30,"m":"account.act","p":{"profile":w2.0,"action":"signin"}}).to_string().into())).await.unwrap();
        loop {
            let m: Value = serde_json::from_str(&bws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
            if m["t"] == "reply" && m["id"] == 30 { break m }
        }
    };
    assert_eq!(bsignin["ok"], true, "browser signin must remain allowed: {bsignin}");
    assert_eq!(bsignin["result"]["account"]["web"], true, "for_browser must run on account.act: {bsignin}");
    assert_eq!(bsignin["result"]["account"]["remove"], "", "browser must not receive remove control: {bsignin}");
    drop(bws);
    let _ = srv.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_mcp_tool_call_surfaces_in_thread_entries() {
    let (h, port) = up("codex-mcp-entries").await;
    let mut live = open(port, "&enc=json").await;
    next(&mut live).await;
    assert_eq!(ask(&mut live, 1, "subscribe", json!({"topic":"thread","thread":"t2"})).await["ok"], true);

    let mut cx = crate::agents::lines::Cx::new("t2");
    let lines = [
        json!({"type":"item.started","item":{"id":"m1","type":"mcp_tool_call","server":"backplane","tool":"kicad_sim","arguments":{"path":"/p/lowpass.kicad_sch"},"status":"in_progress"}}),
        json!({"type":"item.completed","item":{"id":"m1","type":"mcp_tool_call","server":"backplane","tool":"kicad_sim","arguments":{"path":"/p/lowpass.kicad_sch"},"status":"completed"}}),
        json!({"type":"item.completed","item":{"id":"m2","type":"mcp_tool_call","server":"pcbparts","tool":"jlc_search","arguments":{"query":"150nF 0603"},"status":"completed"}}),
        json!({"type":"item.completed","item":{"id":"m3","type":"mcp_tool_call","server":"backplane","tool":"kicad_ipc_status","arguments":{},"status":"completed"}}),
        json!({"type":"item.completed","item":{"id":"m4","type":"mcp_tool_call","server":"backplane","tool":"kicad_edit","arguments":{"path":"/p/board.kicad_pcb"},"status":"failed","error":{"message":"approval required"}}}),
        json!({"type":"item.completed","item":{"id":"m5","type":"mcp_tool_call","server":"backplane","tool":"kicad_edit","arguments":{"path":"/p/board.kicad_pcb"},"status":"completed","error":null,"result":{"isError":true}}}),
    ];
    let mut evs = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        evs.extend(cx.codex_line(line, "codex", "gpt", 1700000100 + i as u64).events);
    }
    assert_eq!(evs.len(), 5, "item.started must not emit duplicate activity: {evs:?}");

    let mut pushed = Vec::new();
    for e in &evs {
        h.commit(e).await.unwrap();
        let entry = loop {
            let f = next(&mut live).await;
            if f["k"] == "entry" && f["thread"] == "t2" { break f["entry"].clone() }
        };
        pushed.push(entry);
    }

    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    let r = ask(&mut ws, 1, "thread.entries", json!({"thread":"t2","limit":10})).await;
    let entries = r["result"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 5, "{entries:?}");
    assert_eq!(entries, &pushed, "live pushed entries must match historical thread.entries");
    assert_eq!(entries[0]["kind"], "tool");
    assert_eq!(entries[0]["tool"], json!({"name":"kicad_sim","summary":"/p/lowpass.kicad_sch","state":"done"}));
    assert_eq!(entries[1]["kind"], "tool");
    assert_eq!(entries[1]["tool"], json!({"name":"parts_search","summary":"150nF 0603","state":"done"}));
    assert_eq!(entries[2]["kind"], "tool");
    assert_eq!(entries[2]["text"], "");
    assert_eq!(entries[2]["tool"], json!({"name":"kicad_ipc_status","summary":"","state":"done"}));
    assert_eq!(entries[3]["kind"], "note");
    assert_eq!(entries[3]["tone"], "error");
    assert_eq!(entries[3]["label"], "kicad_edit");
    assert_eq!(entries[3]["text"], "approval required");
    assert_eq!(entries[4]["kind"], "note");
    assert_eq!(entries[4]["tone"], "error");
    assert_eq!(entries[4]["label"], "kicad_edit");
    assert_eq!(entries[4]["text"], "MCP tool call failed");
}

#[test]
fn previews_fast_filter_exact_parity_and_microbenchmark() {
    use std::time::Instant;
    let dir = crate::plat::tmp::dir("previews-parity-bench");
    let path = dir.join("events.jsonl");

    let voice_meta = crate::model::voice_mark::Meta {
        via: "eot".into(),
        stt: "parakeet-v2".into(),
        conf: Some(0.88),
        doubt: vec!["PA0".into()],
        edited: false,
    };
    let spoken = crate::model::voice_mark::wrap("Route the reset to PA0", &voice_meta);
    let spoken_blank = crate::model::voice_mark::wrap("   ", &voice_meta);
    let reply_text = "> earlier question\nActual reply body here";
    let huge_tool = "x".repeat(8192);

    let cases: Vec<String> = vec![
        json!({"$":"MessagePosted","thread":"t_u","msg":"m1","role":"user","text":"hello world","at":1}).to_string(),
        json!({"$":"MessagePosted","thread":"t_a","msg":"m2","role":"assistant","text":"assistant reply\nline 2","at":2}).to_string(),
        json!({"$":"MessagePosted","thread":"t_v","msg":"m3","role":"user","text":spoken,"at":3}).to_string(),
        json!({"$":"MessagePosted","thread":"t_vb","msg":"m4","role":"user","text":spoken_blank,"at":4}).to_string(),
        json!({"$":"MessagePosted","thread":"t_r","msg":"m5","role":"user","text":reply_text,"at":5}).to_string(),
        json!({"$":"MessagePosted","thread":"t_ra","msg":"m6","role":"assistant","text":reply_text,"at":6}).to_string(),
        json!({"$":"MessagePosted","thread":"t_blank","msg":"m7","role":"assistant","text":"   \n\t  ","at":7}).to_string(),
        json!({"$":"ActivityLogged","thread":"t_act","act":"a1","tone":"tool","kind":"Bash","summary":huge_tool,"at":8}).to_string(),
        json!({"$":"Reminder","thread":"t_rem","id":"rem1","text":"check later","at":9}).to_string(),
        // Non-standard key order (does not start with `{"$":"`)
        r#"{"thread":"t_ord","role":"user","$":"MessagePosted","text":"reordered keys","msg":"m10","at":10}"#.to_string(),
        // Non-string field fallback (role = null)
        r#"{"$":"MessagePosted","thread":"t_null","msg":"m11","role":null,"text":"fallback value","at":11}"#.to_string(),
    ];

    // Write parity log + verify 100% match with hydrate_rows + message_preview
    let mut raw = String::new();
    for line in &cases {
        raw.push_str(line);
        raw.push('\n');
    }
    raw.push_str("{corrupt json line\n");
    std::fs::write(&path, &raw).unwrap();
    let store = crate::store::Store::open(&path).unwrap();
    for (idx, line) in cases.iter().enumerate() {
        let ent = crate::model::Ent { seq: (idx + 1) as u32, ord: (idx + 1) as u32 };
        let row = crate::model::hydrate_rows(&store, &[ent], true).unwrap().pop().unwrap();
        let oracle = if row.kind == "msg" && !row.text.trim().is_empty() {
            Some(message_preview(&row))
        } else {
            None
        };
        assert_eq!(previewtext::preview_from_raw(line), Ok(oracle), "parity mismatch on case {idx}: {line}");
    }
    assert_eq!(previewtext::preview_from_raw("{corrupt json line"), Err(()));

    // Verify per-entry corrupt isolation + non-pollution of store.row_cache + microbenchmark
    let bdir = crate::plat::tmp::dir("previews-bench-log");
    let bpath = bdir.join("events.jsonl");
    let mut blog = String::new();
    blog.push_str("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"P\",\"root\":\"/tmp\",\"at\":1}\n");
    let n_threads = 160usize;
    let acts_per_thread = 6usize;
    for t in 0..n_threads {
        blog.push_str(&format!(
            "{{\"$\":\"ThreadCreated\",\"id\":\"th{t}\",\"project\":\"p1\",\"title\":\"T{t}\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":10}}\n"
        ));
    }
    let mut at = 100u64;
    for t in 0..n_threads {
        at += 1;
        blog.push_str(&format!(
            "{{\"$\":\"MessagePosted\",\"thread\":\"th{t}\",\"msg\":\"m{t}\",\"role\":\"assistant\",\"text\":\"Preview text for thread {t}\",\"at\":{at}}}\n"
        ));
        for a in 0..acts_per_thread {
            at += 1;
            blog.push_str(&format!(
                "{{\"$\":\"ActivityLogged\",\"thread\":\"th{t}\",\"act\":\"a{t}_{a}\",\"tone\":\"tool\",\"kind\":\"Read\",\"summary\":\"{}\",\"at\":{at}}}\n",
                "z".repeat(4096)
            ));
        }
    }
    std::fs::write(&bpath, &blog).unwrap();
    let bstore = crate::store::Store::open(&bpath).unwrap();
    bstore.compact(&crate::store::archive::CompactConfig {
        trigger_bytes: 1,
        hot_target_bytes: 0,
        min_archive_bytes: 1,
        frame_bytes: 64 * 1024,
        ..Default::default()
    }).unwrap();
    let model = crate::model::Model::build(&bstore).unwrap();

    let mk_wants = || -> Vec<previews::Want> {
        (0..n_threads).map(|t| {
            let id = format!("th{t}");
            let meta = model.threads.get(&id).unwrap();
            previews::Want::new(&id, model.tip(&id), model.preview_snap(&id), meta)
        }).collect()
    };

    // New path: check get_many call count and row_cache non-pollution
    bstore.reset_get_many_calls();
    let t0 = Instant::now();
    let got_new = previews::read(&bstore, mk_wants());
    let new_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let new_calls = bstore.get_many_calls();
    assert_eq!(got_new.len(), n_threads);
    for (t, (id, p)) in got_new.iter().enumerate() {
        assert_eq!(id, &format!("th{t}"));
        assert_eq!(p, &format!("Preview text for thread {t}"));
    }
    assert!(new_calls <= 3, "expected <= 3 batched get_many calls for {n_threads} threads, got {new_calls}");
    // Confirm row_cache was NOT polluted by previews::read
    let sample_ents: Vec<crate::model::Ent> = (0..10).map(|t| {
        let id = format!("th{t}");
        model.preview_snap(&id).resolve().page_picks(0, 8).picks[0]
    }).collect();
    assert!(
        bstore.cached_rows_batch(&sample_ents, true).iter().all(Option::is_none),
        "previews::read must not insert rows into store.row_cache"
    );

    // Baseline comparison: old chunk(64) + hydrate_rows on fresh store (cold frame cache & row_cache)
    let bstore_old = crate::store::Store::open(&bpath).unwrap();
    bstore_old.reset_get_many_calls();
    let t0 = Instant::now();
    let mut need: Vec<crate::model::Ent> = (0..n_threads)
        .flat_map(|t| model.preview_snap(&format!("th{t}")).resolve().page_picks(0, 8).picks)
        .collect();
    need.sort_unstable_by_key(|e| e.seq);
    need.dedup_by_key(|e| e.seq);
    let mut old_words: HashMap<u32, String> = HashMap::new();
    for c in need.chunks(64) {
        for r in crate::model::hydrate_rows(&bstore_old, c, true).unwrap() {
            if r.kind == "msg" && !r.text.trim().is_empty() {
                old_words.insert(r.seq as u32, message_preview(&r));
            }
        }
    }
    let old_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let old_calls = bstore_old.get_many_calls();
    assert_eq!(old_words.len(), n_threads);
    eprintln!(
        "BENCH data.previews ({n_threads} threads x {} entries): old={old_ms:.2} ms ({old_calls} get_many) | new={new_ms:.2} ms ({new_calls} get_many, {:.2}x faster)",
        acts_per_thread + 1,
        old_ms / new_ms.max(0.001)
    );

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&bdir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn far_pushes_and_projects_list_cache_parity_and_bench() {
    use std::time::Instant;
    let (h, _) = up("far-proj-cache").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    let hub = &h.hub;
    let now = crate::hub::now_ms() / 1000;

    // Seed 40 local projects + 3 linked machines with 150 threads each
    // The log's own two projects have no folder. Whether one is `gone` is the process's to know, and a test beside this one may clear that: their rows would be pushed again.
    let mut local_evs = vec![json!({"$":"ProjectRemoved","id":"p1","at":now - 1000}), json!({"$":"ProjectRemoved","id":"p2","at":now - 1000})];
    let proj_dirs: Vec<_> = (0..40).map(|i| crate::plat::tmp::dir(&format!("fpc-p{i}"))).collect();
    for (i, d) in proj_dirs.iter().enumerate() {
        local_evs.push(json!({"$":"ProjectCreated","id":format!("lp{i}"),"title":format!("Local {i}"),"root":d.to_string_lossy(),"at":now - 1000 + i as u64}));
        local_evs.push(json!({"$":"ThreadCreated","id":format!("lt{i}"),"project":format!("lp{i}"),"title":format!("T {i}"),"provider":"claude","at":now - 500 + i as u64}));
    }
    hub.commit_many(&local_evs).await.unwrap();
    wait_for_policy_state(hub, |st| st.projects.contains_key("lp39")).await;

    let links = ["m1", "m2", "m3"];
    hub.mirrors().set_names(Arc::new(move || links.map(|l| (l.to_string(), format!("box-{l}"))).to_vec()));
    for (mi, l) in links.iter().enumerate() {
        let mut fevs = Vec::new();
        for p in 0..10 {
            fevs.push(json!({"$":"ProjectCreated","id":format!("{l}~fp{p}"),"title":format!("Far {mi}-{p}"),"root":format!("/far/{l}/p{p}"),"at":now - 900 + p as u64}));
        }
        for t in 0..150 {
            fevs.push(json!({"$":"ThreadCreated","id":format!("{l}~ft{t}"),"project":format!("{l}~fp{}", t % 10),"title":format!("FarT {t}"),"provider":"claude","at":now - 300 + t as u64}));
        }
        fevs.push(json!({"$":"TurnChanged","thread":format!("{l}~ft2"),"state":"completed","at":now - 100}));
        hub.mirrors().fold(l, &fevs);
    }

    // 1. local_project_rows_cached & far_stats_by_machine: hit on repeat, exact parity with uncached
    // Warm project roots once so background `warm_missing_roots_async_then` does not bump `roots_cache_gen` mid-assertion.
    let _ = local_project_rows_cached(hub, None).await;
    for _ in 0..50 {
        if crate::mirror::missing_project_roots(proj_dirs.iter().map(|d| d.to_str().unwrap())).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    local_proj_rows_cache_clear();
    machines::far_stats_cache_clear();
    // A hit is the same rows, not equal ones. The key's generations and the cache are the process's: a test beside this one can end a hit, so a miss is
    // tried again; a cache that never hits fails every try.
    let mut cached1 = local_project_rows_cached(hub, None).await;
    let mut cached2 = local_project_rows_cached(hub, None).await;
    for _ in 0..50 {
        if Arc::ptr_eq(&cached1, &cached2) { break }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        cached1 = local_project_rows_cached(hub, None).await;
        cached2 = local_project_rows_cached(hub, None).await;
    }
    assert!(Arc::ptr_eq(&cached1, &cached2), "second local_project_rows_cached must hit cache");
    let uncached = {
        let projs = { let g = hub.model().await; capture_projects(&g) };
        let asks = open_ask_counts(hub);
        build_local_project_rows_with(hub, &projs, &asks, true)
    };
    let to_map = |v: &[(String, Value)]| -> HashMap<String, Value> { v.iter().cloned().collect() };
    assert_eq!(to_map(&cached2), to_map(&uncached), "cached local project rows must match uncached");
    assert_eq!(to_map(&cached1), to_map(&cached2));

    // Invalidate on local project mutation (AskOpened)
    hub.commit(&json!({"$":"AskOpened","id":"ask1","thread":"lt0","kind":"perm","at":now + 1})).await.unwrap();
    wait_for_policy_state(hub, |st| st.asks.contains_key("ask1")).await;
    let cached3 = local_project_rows_cached(hub, None).await;
    assert_eq!(to_map(&cached3)["lp0"]["waiting"], json!(1), "AskOpened must invalidate local_project_rows_cached");

    // 2. far_pushes: unrelated RoomPosted & non-sidebar SettingSet on far machine produce 0 pushes and skip thread scan
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Lists));
    let _ = far_pushes(hub, &mut subs).await;

    // RoomPosted + SettingSet on m1 -> bumps st.rev (and sidebar_rev for RoomPosted), must NOT change far_machine_threads_rev
    let rev_before = hub.mirrors().shown(|far| {
        far.iter().find(|(n, _)| n == "box-m1").map(|(_, st)| far_machine_threads_rev(st, true)).unwrap()
    });
    hub.mirrors().fold("m1", &[
        json!({"$":"RoomPosted","room":"m1~r1","msg":"rm1","from":"bot","text":"chatter","at":now + 2}),
        json!({"$":"SettingSet","key":"usage.m1~ft0","value":"123","at":now + 3}),
    ]);
    let rev_after = hub.mirrors().shown(|far| {
        far.iter().find(|(n, _)| n == "box-m1").map(|(_, st)| far_machine_threads_rev(st, true)).unwrap()
    });
    assert_eq!(rev_before, rev_after, "RoomPosted and usage.* must not bust far_machine_threads_rev");
    let pushes_noop = far_pushes(hub, &mut subs).await;
    assert!(pushes_noop.is_empty(), "unrelated far RoomPosted/SettingSet must emit 0 pushes: {pushes_noop:?}");

    // Real far changes MUST still be detected:
    // (a) thread rename
    hub.mirrors().fold("m1", &[json!({"$":"ThreadRenamed","id":"m1~ft0","title":"Renamed FarT","at":now + 4})]);
    let p_rename = far_pushes(hub, &mut subs).await;
    assert!(p_rename.iter().any(|v| v["k"] == "thread" && v["thread"]["id"] == "m1~ft0" && v["thread"]["title"] == "Renamed FarT"), "{p_rename:?}");

    // (b) AskOpened on far thread
    hub.mirrors().fold("m1", &[json!({"$":"AskOpened","id":"m1~fa1","thread":"m1~ft1","prompt":"ok?","at":now + 5})]);
    let p_ask = far_pushes(hub, &mut subs).await;
    assert!(p_ask.iter().any(|v| v["k"] == "thread" && v["thread"]["id"] == "m1~ft1" && v["thread"]["state"] == "asking"), "{p_ask:?}");

    // (c) suggest.<tid> set on far thread (does NOT bump sidebar_rev, MUST still be detected via suggest_acc!)
    hub.mirrors().fold("m1", &[json!({"$":"SettingSet","key":"suggest.m1~ft2","value":"Run tests next","at":now + 6})]);
    let p_sug = far_pushes(hub, &mut subs).await;
    assert!(p_sug.iter().any(|v| v["k"] == "thread" && v["thread"]["id"] == "m1~ft2" && v["thread"]["suggest"] == "Run tests next"), "{p_sug:?}");

    // 3. Microbenchmark: projects.list (uncached local + far stats vs cached) and far_pushes under RoomPosted churn
    let iters = 30usize;
    let t0 = Instant::now();
    for _ in 0..iters {
        local_proj_rows_cache_clear();
        machines::far_stats_cache_clear();
        let projs = { let g = hub.model().await; capture_projects(&g) };
        let asks = open_ask_counts(hub);
        let lr = build_local_project_rows_with(hub, &projs, &asks, true);
        let _ = with_far(hub, "", |far, un, _| merged_rows_from_local(&lr, far, un));
    }
    let proj_cold_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let _ = local_project_rows_cached(hub, None).await;
    let t0 = Instant::now();
    for _ in 0..iters {
        let lr = local_project_rows_cached(hub, None).await;
        let _ = with_far(hub, "", |far, un, _| merged_rows_from_local(&lr, far, un));
    }
    let proj_warm_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t0 = Instant::now();
    for i in 0..iters {
        hub.mirrors().fold("m1", &[json!({"$":"RoomPosted","room":"m1~r1","msg":format!("rm_b{i}"),"from":"bot","text":"ping","at":now + 100 + i as u64})]);
        let _ = far_pushes(hub, &mut subs).await;
    }
    let fp_churn_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    eprintln!(
        "BENCH data.projects.list (40 local + 3x150 far): cold={proj_cold_ms:.2} ms | warm={proj_warm_ms:.2} ms ({:.2}x faster); far_pushes(RoomPosted churn)={fp_churn_ms:.3} ms",
        proj_cold_ms / proj_warm_ms.max(0.001)
    );
    let (fhits, _) = machines::far_stats_cache_counts();
    assert!(fhits >= iters as u64, "expected far_stats_cache hits >= {iters}, got {fhits}");
}

#[tokio::test]
async fn bot_report_images_keep_their_message_id_and_share_scope() {
    let dir = crate::plat::tmp::dir("data-bot-report");
    check_bot_report(dir.to_path_buf(), dir).await;
}

#[cfg(unix)]
#[tokio::test]
async fn bot_report_through_a_symlinked_home() {
    let dir = crate::plat::tmp::canonical("data-bot-report-link");
    let home = dir.join("alias");
    std::fs::create_dir(dir.join("hub")).unwrap();
    std::os::unix::fs::symlink("hub", &home).unwrap();
    check_bot_report(home, dir).await;
}

async fn check_bot_report(home: std::path::PathBuf, dir: crate::plat::tmp::TempDir) {
    use crate::files::share;
    use base64::Engine;
    let (hub, port) = up_in(home, dir, r#"{"$":"BotSet","id":"b1","name":"Reporter","thread":"t2","at":10}
"#).await;
    let _bots = crate::bots::start_recording(hub.hub.clone()).await;
    let dir = crate::bots::relocate::root(&hub.cfg.home).join("b1/reports");
    std::fs::create_dir_all(&dir).unwrap();
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    let paths: Vec<_> = (1..=3).map(|i| {
        let file = dir.join(format!("0{i}_growth.png"));
        std::fs::write(&file, base64::engine::general_purpose::STANDARD.decode(png).unwrap()).unwrap();
        file.to_string_lossy().into_owned()
    }).collect();
    let text = format!("Report\n{}", paths.join("\n"));
    let push = json!({"items":[{"text":text,"kind":"update"}]});
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    assert_eq!(ask(&mut ws, 0, "subscribe", json!({"topic":"thread","thread":"t2"})).await["ok"], true);
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"tell:1","role":"assistant","text":text,"push":push,"at":1700000042})).await.unwrap();
    loop {
        let update = next(&mut ws).await;
        if update["k"] == "entry" && update["entry"]["id"] == "tell:1" {
            assert!(update["entry"]["push"].is_null());
            assert_eq!(update["entry"]["images"], json!(paths));
            break;
        }
    }
    let reply = ask(&mut ws, 1, "thread.entries", json!({"thread":"t2"})).await;
    let row = reply["result"]["entries"].as_array().unwrap().iter().find(|x| x["id"] == "tell:1").unwrap();
    assert!(row["push"].is_null());
    assert_eq!(row["images"], json!(paths));
    for path in &paths {
        let pic = ask(&mut ws, 2, "message.image", json!({"entry":row["id"],"path":path,"metaOnly":true})).await;
        assert!(s(&pic["result"], "blob").starts_with("/blob/"), "{pic}");
        let pic = ask(&mut ws, 3, "message.image", json!({"entry":row["id"],"path":path})).await;
        assert_eq!(pic["result"]["data"], png);
    }
    let args = json!({"path":paths[0]});
    assert!(share::create(&hub.hub, "t1", &args).await.is_err());
    #[cfg(unix)] {
        // A link inside the workspace stays forbidden even if its target is shareable.
        let alias = dir.join("alias.png");
        std::os::unix::fs::symlink(&paths[0], &alias).unwrap();
        assert!(share::create(&hub.hub, "t2", &json!({"path":alias})).await.is_err());
    }
    let link = share::create(&hub.hub, "t2", &args).await.unwrap();
    assert_eq!(super::link::resolve(&hub.hub, &json!({"url":link["link"]})).await.unwrap()["kind"], "share");
    let req = crate::auth::Req::new("GET", s(&link, "link"), vec![]);
    let mut response = Vec::new();
    share::serve_share(&hub.hub, &mut response, share::Who::Share, "test", &req).await.unwrap();
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert!(response.ends_with(&std::fs::read(&paths[0]).unwrap()));
}

/// `sidebar.sections {have}`: a phone that names the reply it holds gets a byte patch of it; one that names none, another one, or nothing at all
/// (an older app) gets the whole reply, the same text as ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phone_that_names_the_sidebar_it_holds_gets_what_changed_in_it() {
    use crate::wire::bytepatch::{hex, id};
    let (h, port) = up("sections-patch").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    // (pinned: an idle thread is not in the sidebar, and of a project's pinned ones it shows only the first few; long ago, so that no age moves
    // on between two answers)
    for i in 0..30 {
        h.commit(&json!({"$":"ThreadCreated","id":format!("tp{i}"),"project":"p1","title":format!("Board number {i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000100 + i})).await.unwrap();
        h.commit(&json!({"$":"ThreadPinned","id":format!("tp{i}"),"pinned":true,"at":1700000200 + i})).await.unwrap();
    }
    async fn text(ws: &mut Ws, n: u64, have: Option<&str>) -> String {
        let mut p = json!({"open":["sec:all", "sec:recent"]}); if let Some(x) = have { p["have"] = json!(x) }
        ws.send(Message::Text(json!({"id":n,"m":"sidebar.sections","p":p}).to_string().into())).await.unwrap();
        let head = format!("{{\"t\":\"reply\",\"id\":{n},\"ok\":true,\"result\":");
        loop {
            let m = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap();
            if let Message::Text(t) = m { if let Some(r) = t.strip_prefix(head.as_str()) { return r.strip_suffix('}').unwrap().to_string() } }
        }
    }
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let first = text(&mut ws, 1, Some("")).await;
    assert!(first.starts_with("{\"") && first.contains("\"sections\""), "{first}");
    let shown = (0..30).find(|i| first.contains(&format!("\"Board number {i}\""))).unwrap_or_else(|| panic!("none of them is shown: {first}"));
    h.commit(&json!({"$":"ThreadRenamed","id":format!("tp{shown}"),"title":"Näher am Rand","at":1700000300})).await.unwrap();
    let (mut n, mut patch) = (2, String::new());
    while !patch.contains("Näher") { assert!(n < 200, "{patch}"); patch = text(&mut ws, n, Some(&hex(id(first.as_bytes())))).await; n += 1; if !patch.contains("Näher") { tokio::time::sleep(Duration::from_millis(20)).await; } }
    let whole = text(&mut ws, 900, None).await;
    let v: Value = serde_json::from_str(&patch).unwrap();
    assert_eq!((v["from"].as_str(), v["hash"].as_str()), (Some(hex(id(first.as_bytes())).as_str()), Some(hex(id(whole.as_bytes())).as_str())), "{patch}");
    let (mut out, mut at) = (String::new(), None);
    for x in v["patch"].as_array().unwrap() { match (x.as_str(), at) { (Some(s), _) => out += s, (_, None) => at = x.as_u64(), (_, Some(a)) => { out += &first[a as usize..(a + x.as_u64().unwrap()) as usize]; at = None } } }
    assert_eq!(out, whole);
    assert!(patch.len() * 5 < whole.len(), "{} of {}", patch.len(), whole.len());
    assert_eq!(text(&mut ws, 901, Some("0123456789abcdef")).await, whole, "a name this connection was never sent");
    let mut other = open(port, "&enc=json").await; next(&mut other).await;
    assert_eq!(text(&mut other, 902, Some(v["hash"].as_str().unwrap())).await, whole, "a new connection holds nothing");
}

#[tokio::test(flavor = "multi_thread")]
async fn launched_thread_links_push_live_and_persist_across_reload() {
    let (hub, port) = up("launched-links").await;
    let home = hub.cfg.home.clone();
    let mut ws = open(port, "&enc=json").await;
    let _hello = next(&mut ws).await;
    let sub = ask(&mut ws, 1, "subscribe", json!({"topic":"thread","thread":"t1"})).await;
    assert_eq!(sub["ok"], true, "{sub}");

    // Post an interim assistant message `say1` and then commit a launched-thread association on it.
    hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"say1","role":"assistant","text":"Starting a worker.","at":1700000025})).await.unwrap();
    let ev_say = loop {
        let v = next(&mut ws).await;
        if v["k"] == "entry" { break v }
    };
    assert_eq!(ev_say["entry"]["id"], "say1");
    assert!(ev_say["entry"].get("launched").is_none());

    let val = crate::present::launched::merge_record(
        "",
        crate::present::launched::Record {
            thread_id: "t2".into(),
            title: "Second".into(),
            project_id: "p1".into(),
            project_name: "alpha".into(),
            machine: String::new(),
            reply_to: "m1".into(),
            at: 1700000026,
        },
    );
    hub.commit(&json!({"$":"SettingSet","key":"launched.msg.t1/say1","value":val,"at":1700000026})).await.unwrap();

    // Live WS subscriber immediately receives updated `say1` entry carrying `launched`.
    let pushed = loop {
        let v = next(&mut ws).await;
        if v["k"] == "entry" { break v }
    };
    assert_eq!(pushed["k"], "entry", "{pushed}");
    assert_eq!(pushed["thread"], "t1");
    assert_eq!(pushed["entry"]["id"], "say1");
    assert_eq!(pushed["entry"]["launched"].as_array().unwrap().len(), 1);
    assert_eq!(pushed["entry"]["launched"][0]["threadId"], "t2");
    assert_eq!(pushed["entry"]["launched"][0]["label"], "%alpha · Second");
    assert_eq!(pushed["entry"]["launched"][0]["url"], "backplane://thread/t2");

    // Reopen a fresh Hub from the same disk dir -> `thread.entries` still returns `launched`.
    let cfg = Cfg { home, version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
    let hub2 = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let page = entries(&hub2, &json!({"thread": "t1"})).await.unwrap();
    let say_reloaded = page["entries"].as_array().unwrap().iter().find(|e| e["id"] == "say1").expect("say1 in reloaded entries");
    assert_eq!(say_reloaded["launched"].as_array().unwrap().len(), 1);
    assert_eq!(say_reloaded["launched"][0]["threadId"], "t2");
    assert_eq!(say_reloaded["launched"][0]["label"], "%alpha · Second");
    assert_eq!(say_reloaded["launched"][0]["url"], "backplane://thread/t2");

    hub2.commit(&json!({"$":"ThreadProjectSet","id":"t2","project":"p2","at":1700000027})).await.unwrap();
    let moved = entries(&hub2, &json!({"thread": "t1"})).await.unwrap();
    let launch = &moved["entries"].as_array().unwrap().iter().find(|e| e["id"] == "say1").unwrap()["launched"][0];
    assert_eq!(launch["label"], "%beta · Second");
    assert_eq!(launch["projectId"], "p2");
    assert_eq!(launch["url"], "backplane://thread/t2");
}

/// Answers a list of 60 rows, one of them with the number of times it was asked, seven a list; refuses at the fifth.
struct Lists(std::sync::atomic::AtomicU64);
impl RpcHandler for Lists {
    fn methods(&self) -> &'static [&'static str] { &["swarm.list", "focus.get"] }
    fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> {
        let n = 1 + self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 7;
        let rows: Vec<Value> = (0..60).map(|i| json!({"id":format!("sw{i}"),"name":format!("Näher am Rand {i}"),"count":if i == 30 { n } else { 0 }})).collect();
        Box::pin(async move { vec![if n == 5 { json!({"t":"reply","id":id,"ok":false,"error":"no"}) } else { json!({"t":"reply","id":id,"ok":true,"result":{"swarms":rows}}) }] })
    }
}
/// The other lists a client reads again and again take `have` too: a patch of the one it names, the whole for any other name, and for a client
/// that names none (an older app) the frame as ever. A refusal stays a refusal, and what was held before it still counts.
#[tokio::test]
async fn the_lists_read_again_and_again_come_as_what_changed_in_them() {
    use crate::wire::bytepatch::{hex, id};
    let (h, port) = up("lists-patch").await;
    h.register_rpc(Arc::new(Lists(Default::default())));
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    for m in ["swarm.list", "focus.get"] {
        assert_eq!(super::patched(m), Some(m));
        let name = |v: &Value| hex(id(v.to_string().as_bytes()));
        let count = |v: &Value| v["swarms"][30]["count"].as_u64().unwrap();
        let apply = |held: &Value, r: &Value| -> Value {
            let (held, mut out, mut at) = (held.to_string(), String::new(), None);
            for x in r["patch"].as_array().unwrap() { match (x.as_str(), at) { (Some(s), _) => out += s, (_, None) => at = x.as_u64(), (_, Some(a)) => { out += &held[a as usize..(a + x.as_u64().unwrap()) as usize]; at = None } } }
            assert_eq!(r["hash"], hex(id(out.as_bytes())));
            serde_json::from_str(&out).unwrap()
        };
        let first = ask(&mut ws, 1, m, json!({"have":""})).await["result"].clone();
        assert_eq!(count(&first), 1);
        let r = ask(&mut ws, 2, m, json!({"have":name(&first)})).await["result"].clone();
        assert!(r["patch"].is_array() && r.to_string().len() < 200, "{r}");
        let second = apply(&first, &r);
        assert_eq!(count(&second), 2);
        assert_eq!(count(&ask(&mut ws, 3, m, json!({})).await["result"]), 3, "an older app");
        assert_eq!(count(&ask(&mut ws, 4, m, json!({"have":"0123456789abcdef"})).await["result"]), 4, "a name this connection was never sent");
        assert_eq!(ask(&mut ws, 5, m, json!({"have":name(&second)})).await["ok"], false);
        let r = ask(&mut ws, 6, m, json!({"have":name(&second)})).await["result"].clone();
        assert_eq!(count(&apply(&second, &r)), 6);
        let mut other = open(port, "&enc=json").await; next(&mut other).await;
        assert_eq!(count(&ask(&mut other, 7, m, json!({"have":name(&second)})).await["result"]), 7, "a new connection holds nothing");
    }
    assert_eq!(super::patched("projects.list"), None);
}

/// A size that is on the way to a slow machine holds back only the later sizes of its own terminal, and of these only the newest is sent.
#[tokio::test] async fn far_sizes_of_a_terminal_go_one_after_the_other_and_the_newest_stands() {
    let (mut sizes, sent) = (Sizes::default(), Arc::new(Mutex::new(vec![]))); let (answer, late) = tokio::sync::oneshot::channel::<()>();
    let send = |n: u32| { let sent = sent.clone(); async move { sent.lock().unwrap().push(n); Ok(json!({"n": n})) } };
    let (first, s2) = (sizes.next("p1~t1"), sent.clone());
    let first = tokio::spawn(async move { first.set(async move { s2.lock().unwrap().push(1); let _ = late.await; Ok(json!({"n": 1})) }).await });
    while sent.lock().unwrap().is_empty() { tokio::task::yield_now().await }
    let (b, c, other) = (sizes.next("p1~t1"), sizes.next("p1~t1"), sizes.next("p2~t1"));
    assert_eq!(other.set(send(9)).await, Ok(json!({"n": 9})), "another machine's terminal goes on");
    let rest: Vec<_> = (4..PRESSES).map(|_| sizes.next("p1~t1")).collect(); let last = sizes.next("p1~t1");
    assert!(sizes.next("p1~t1").set(send(8)).await.is_err(), "too many wait");
    let both = tokio::spawn({ let (x, y, z) = (send(2), send(3), send(4)); async move { let _hold = rest; tokio::join!(c.set(y), b.set(x), last.set(z)) } });
    tokio::task::yield_now().await; assert_eq!(*sent.lock().unwrap(), [1, 9]);
    answer.send(()).unwrap(); assert_eq!(first.await.unwrap(), Ok(json!({"n": 1})));
    assert_eq!(both.await.unwrap(), (Ok(json!({})), Ok(json!({})), Ok(json!({"n": 4})))); assert_eq!(*sent.lock().unwrap(), [1, 9, 4]);
    drop(other); sizes.next("p3~t1"); assert_eq!(sizes.0.len(), 1, "a terminal without a waiting size is forgotten");
}

/// Issue #3948: why a drawing is not there came with text keys, which the phone apps do not take for a plot: they waited for it forever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sheet_that_is_not_there_is_told_as_a_plot_the_phones_read() {
    use crate::files::kicad::watch::{KicadRpc, Plots};
    let root = crate::plat::tmp::dir("viewer-gone");
    let project = json!({"$":"ProjectCreated","id":"plots","title":"plots","root":root.to_path_buf(),"at":1700000020});
    let thread = json!({"$":"ThreadCreated","id":"view","project":"plots","title":"View","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000021});
    let (hub, port) = up_with("viewer-gone", &format!("{project}\n{thread}\n")).await;
    hub.register_rpc(Arc::new(KicadRpc(Plots::new(&hub.cfg.home))));
    let mut ws = open(port, "&enc=json").await;
    say(&mut ws, 1, "viewer.watch", json!({"thread":"view","kind":"schematic","path":"gone.kicad_sch"})).await;
    let frame = tokio::time::timeout(Duration::from_secs(10), async { loop {
        if let Message::Binary(b) = ws.next().await.unwrap().unwrap() { return b }
    } }).await.expect("the hub says why there is no drawing");
    assert!(ext::wants_raw(&frame), "the head both apps' isPlot looks for: {:02x?}", &frame[..8]);
    let v = crate::cbor::decode(&frame).unwrap();
    assert!(s(&v, "key").starts_with("1|") && s(&v, "key").ends_with("gone.kicad_sch"), "{v}");
    assert_eq!(v["none"], "The file is no longer in the folder: gone.kicad_sch");
    assert_eq!(v["retryable"], 0, "a number: iOS's decoder (Plot.swift) stops at a boolean");
    let big = json!({"t":"plot","key":"2|r|","none":"too big","retryable":true,"big":true});
    assert_eq!(ext::plot_none(&big, false), b"\xa5\x01dplotckeyd2|r|dnonegtoo bigiretryable\x01cbig\x01");
    assert_eq!(crate::cbor::decode(&ext::plot_none(&big, true)).unwrap(), big, "a browser reads the flags as they are");
    // a linked machine gone offline is no picture: it keeps its text keys, which the apps pass over and the web client reads
    assert!(!ext::wants_raw(&ext::plot_none(&json!({"t":"plot","offline":true,"link":"l","machine":"m"}), false)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn viewer_selection_and_activity_follow_the_watched_drawing() {
    use crate::files::kicad::watch::{KicadRpc, Plots, notify_changed};
    // Plot frames carry raw bytes. Only announcements and replies are JSON.
    async fn next(ws: &mut Ws) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Message::Text(t) = ws.next().await.unwrap().unwrap() {
                    return serde_json::from_str(t.as_str()).unwrap()
                }
            }
        }).await.expect("viewer reply")
    }
    async fn ask(ws: &mut Ws, id: u64, method: &str, params: Value) -> Value {
        say(ws, id, method, params).await;
        loop {
            let v = next(ws).await;
            if v["t"] == "reply" && v["id"] == id { return v }
        }
    }
    let root = crate::plat::tmp::dir("viewer-box");
    let project = json!({"$":"ProjectCreated","id":"plots","title":"plots","root":root.to_path_buf(),"at":1700000020});
    let thread = json!({"$":"ThreadCreated","id":"view","project":"plots","title":"View","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000021});
    let file = root.join("board.kicad_pcb");
    let board = r#"(kicad_pcb (version 20240108) (generator "pcbnew") (layers (0 "F.Cu" signal) (44 "Edge.Cuts" user)) (net 0 "") (net 1 "GND") (segment (start 2 2) (end 9 9) (width 0.25) (layer "F.Cu") (net 1)))"#;
    std::fs::write(&file, board).unwrap();
    let (hub, port) = up_with("viewer-box", &format!("{project}\n{thread}\n")).await;
    hub.register_rpc(Arc::new(KicadRpc(Plots::new(&hub.cfg.home))));
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    let watch = ask(&mut ws, 1, "viewer.watch", json!({"thread":"view","kind":"board","path":"board.kicad_pcb"})).await;
    assert_eq!(watch["ok"],true,"{watch}");
    let key = &watch["result"]["keys"][0];
    let rect = json!({"key":key,"min_x":4.0,"min_y":4.0,"max_x":5.0,"max_y":5.0});
    let mut other = open(port, "&enc=json").await;
    next(&mut other).await;
    assert_eq!(ask(&mut other, 2, "viewer.box_select", rect.clone()).await["ok"], false);
    for (i,net) in [(3,"GND"),(4,"VDD")] {
        if i == 4 {
            let _presence = crate::agents::mcp::activity::begin(&hub,"view","kicad_edit",
                &json!({"ops":[{"move":"U3","to":[5,6]}]}),file.to_str().unwrap(),true).await.unwrap();
            loop {
                let v = next(&mut ws).await;
                if v["k"] == "viewer.agent_activity" {
                    assert_eq!(v["thread"],"view");
                    assert_eq!(v["activity"]["target_refs"],json!(["U3"]));
                    assert_eq!(v["activity"]["path"],"board.kicad_pcb");
                    break
                }
            }
            std::fs::write(&file, board.replace("GND","VDD")).unwrap();
            notify_changed(&hub,file.to_str().unwrap());
        }
        let mut reply = Value::Null;
        for _ in 0..100 {
            reply = ask(&mut ws, i, "viewer.box_select", rect.clone()).await;
            if reply["result"]["nets"] == json!([net]) { break }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(reply["result"]["nets"],json!([net]),"{reply}");
        assert_eq!(reply["result"]["tracks"].as_array().unwrap().len(),1);
    }
    let mut hidden = rect;
    hidden["layer_bits"] = json!(0);
    assert_eq!(ask(&mut ws, 5, "viewer.box_select", hidden).await["result"]["hits"],json!([]));
}

#[tokio::test]
async fn only_decode_the_launches_on_the_page() {
    use crate::present::launched::{key, DECODED};
    let mut counts = Vec::new();
    for total in [20, 2000] {
        let mut more = String::new();
        for i in 0..total {
            let raw = json!([{"threadId":format!("worker{i}"),"title":"Worker"}]).to_string();
            more.push_str(&json!({"$":"SettingSet","key":key("t1",&format!("m{i}")),"value":raw,"at":1700000021}).to_string());
            more.push('\n');
        }
        let (hub, _) = up_with("launch-page", &more).await;
        let mut page = [json!({"kind":"user","id":"m1","text":"one"}), json!({"kind":"assistant","id":"m3","text":"two"})];
        DECODED.with(|n| n.set(0));
        enrich_launched(&hub, "t1", &mut page).await;
        counts.push(DECODED.with(|n| n.get()));
        assert_eq!(page[0]["launched"][0]["threadId"], "worker1");
        assert_eq!(page[1]["launched"][0]["threadId"], "worker3");
    }
    assert_eq!(counts, [4, 4]); // two for the name lookup and two to draw the links
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_events_push_to_subscribers_and_q_edit_returns_store_text() {
    let (h, port) = up("queue-moves").await;
    let _pol = boot_unshared_policies(&h.hub).await;
    h.hub.register_rpc(Arc::new(Keeps(Mutex::new(vec![]))));
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    assert_eq!(ask(&mut ws, 1, "thread.open", json!({"thread":"t1"})).await["ok"], true);

    // Committing TurnQueued / QueueMoved / QueueRemoved pushes `{"t":"d","k":"queue","thread":"t1"}` to subscribed data/1 clients.
    h.hub.commit(&json!({"$":"TurnQueued","thread":"t1","msg":"q1","text":"fresh store text","at":100})).await.unwrap();
    let mut got_queue_push = false;
    for _ in 0..8 {
        let f = next(&mut ws).await;
        if f["t"] == "d" && f["k"] == "queue" && f["thread"] == "t1" { got_queue_push = true; break; }
    }
    assert!(got_queue_push, "subscribed data/1 client must receive queue push on TurnQueued");

    // q-edit returns the authoritative text from policy state, not stale caller text.
    let r = ask(&mut ws, 2, "queue.act", json!({"thread":"t1","action":"q-edit","value":"q1\u{1f}stale client text"})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["text"], "fresh store text", "q-edit must return store text, not stale caller rest: {r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r153_browser_can_repeat_the_same_move_after_reading_the_history_warning() {
    let (h, _) = up("move-repeat").await;
    crate::commands::start(h.hub.clone());
    let (mut c, _) = h.connect(true);
    let dir = crate::plat::tmp::dir("other-folder");
    let params = json!({"project":"p1","path":dir.path()});
    h.commit(&crate::files::history_guard::setting("git.history.p1", &"1".repeat(40))).await.unwrap();
    let why = call(&h, &mut c, "project.move", &params, true).await.unwrap_err();
    assert!(why.as_str().unwrap().contains("Choose this folder again within five minutes"), "{why}");
    assert_eq!(h.model().await.projects["p1"].root, "/tmp/alpha");
    call(&h, &mut c, "project.move", &params, true).await.unwrap();
    assert!(h.setting("git.history.p1").await.unwrap_or_default().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r153_missing_project_still_has_empty_phone_fields() {
    let (h, _) = up("gone-home").await;
    let (mut c, _) = h.connect(true);
    let p = json!({"project":"p1"});
    h.commit(&json!({"$":"ProjectCreated","id":"p1","title":"alpha","root":h.cfg.home.join("missing"),"at":1})).await.unwrap();
    assert!(call(&h, &mut c, "project.home", &p, true).await.is_err());
    let page = call(&h, &mut c, "project.home", &p, false).await.unwrap();
    assert_eq!(page["boards"], json!([]));
    assert_eq!(page["intent"], "");
}

/// A log from before the hub wrote whose a turn is, whose answers come around a message the bot sent to another thread: the same whether the turn was followed from its
/// start or read afterwards, and the history goes on below the line the sent message takes.
#[tokio::test] async fn an_older_bots_log_reads_the_same_cold_and_page_by_page() {
    let (hub, _) = up("bot-old-log").await; let (th, other) = ("t1700000300-old", "t1700000300-other"); test_bot(th);
    let post = |to: &str, id: &str, role: &str, text: &str| json!({"$":"MessagePosted","thread":to,"msg":id,"role":role,"text":text,"at":1700000301});
    for t in [th, other] { hub.commit(&json!({"$":"ThreadCreated","id":t,"project":"p1","title":"Bo","env":"local","branch":"","worktree":"","provider":"codex","model":"","at":1700000300})).await.unwrap(); }
    hub.commit(&post(th, "u1", "user", "how far is it?")).await.unwrap();
    hub.commit(&post(th, &format!("t:{other}:lr-1"), "user", "[Backplane] Launched thread \"worker\" completed:\n\nzq-report")).await.unwrap();
    assert!(!bot_turn_before(&hub, th, usize::MAX).await.backend, "it joined the person's turn");
    for i in 0..60 { hub.commit(&json!({"$":"ActivityLogged","thread":th,"act":format!("a{i}"),"tone":"tool","kind":"shell","summary":format!("step {i}"),"at":1700000302})).await.unwrap(); }
    let warm = bot_turn_before(&hub, th, usize::MAX).await; hub.turns.lock().unwrap().clear();
    assert_eq!(bot_turn_before(&hub, th, usize::MAX).await, warm); assert!(!warm.backend);
    hub.commit(&post(th, "a-1", "assistant", "part one")).await.unwrap();
    hub.commit(&post(other, &format!("t:{th}:1700000303-1"), "user", "[message from Bo] go on")).await.unwrap();
    hub.commit(&post(th, "a-2", "assistant", "part two")).await.unwrap();
    for (way, got) in bot_said(&hub, th).await { assert_eq!(got, ["part one", "part two"], "{way}") }
}
/// The same with the answer right behind the steer's row, so that a subscriber's batch can begin with that row; and a conversation that a report began.
#[tokio::test] async fn an_older_logs_shortest_turns_read_the_same_every_way() {
    let (hub, _) = up("bot-old-short").await;
    let post = |th: &str, id: &str, role: &str, text: &str| json!({"$":"MessagePosted","thread":th,"msg":id,"role":role,"text":text,"at":1700000501});
    for (th, asked) in [("t1700000500-asked", true), ("t1700000500-told", false)] {
        test_bot(th); hub.commit(&json!({"$":"ThreadCreated","id":th,"project":"p1","title":"Bo","env":"local","branch":"","worktree":"","provider":"codex","model":"","at":1700000500})).await.unwrap();
        if asked { hub.commit(&post(th, "u1", "user", "how far is it?")).await.unwrap(); hub.commit(&post(th, "a1", "assistant", "checking")).await.unwrap(); }
        hub.commit(&post(th, "t:t9:lr-1", "user", "[Backplane] Launched thread \"worker\" completed:\n\nzq-report")).await.unwrap();
        if asked { hub.commit(&json!({"$":"ActivityLogged","thread":th,"act":"s1","tone":"info","kind":"steer","summary":"Steered: [Backplane] Launched thread","at":1700000502})).await.unwrap(); }
        hub.commit(&post(th, "a2", "assistant", "answer")).await.unwrap();
        let want: &[&str] = if asked { &["checking", "answer"] } else { &[] };
        for (way, got) in bot_said(&hub, th).await { assert_eq!(got, want, "{th} {way}") }
    }
}
/// In such a log a steer's row behind a report says that it joined the turn that ran (codex and the like): the answer hidden until now shows, far below it too. A report
/// with none began a turn of its own.
#[tokio::test] async fn an_older_logs_steer_tells_a_report_that_joined() {
    let (hub, _) = up("bot-old-steer").await; let th = "t1700000400-old"; test_bot(th);
    hub.commit(&json!({"$":"ThreadCreated","id":th,"project":"p1","title":"Bo","env":"local","branch":"","worktree":"","provider":"codex","model":"","at":1700000400})).await.unwrap();
    let post = |id: String, role: &str, text: &str| json!({"$":"MessagePosted","thread":th,"msg":id,"role":role,"text":text,"at":1700000401});
    let act = |id: String, tone: &str, kind: &str, text: &str| json!({"$":"ActivityLogged","thread":th,"act":id,"tone":tone,"kind":kind,"summary":text,"at":1700000402});
    hub.commit(&post("u1".into(), "user", "how far is it?")).await.unwrap();
    for (n, steer) in [(1, true), (2, false), (3, true)] {
        hub.commit(&post(format!("a{n}-1"), "assistant", &format!("checking {n}"))).await.unwrap();
        hub.commit(&post(format!("t:t9:lr-{n}"), "user", "[Backplane] Launched thread \"worker\" completed:\n\ndone")).await.unwrap();
        if steer { hub.commit(&act(format!("s{n}"), "info", "steer", "Steered: [Backplane] Launched thread \"worker\" completed: zq-report")).await.unwrap(); }
        for i in 0..70 { hub.commit(&act(format!("x{n}-{i}"), "tool", "shell", &format!("step {i}"))).await.unwrap(); }
        hub.commit(&post(format!("a{n}-2"), "assistant", &format!("answer {n}"))).await.unwrap();
    }
    // 2 began the bot's own turn, and 3 joined that
    for (way, got) in bot_said(&hub, th).await { assert_eq!(got, ["checking 1", "answer 1", "checking 2"], "{way}") }
}

#[test]
fn only_direct_local_models_skip_packing() {
    for (direct, thread, packed) in [(true, "t1", false), (false, "t1", true), (true, "p0123456789abcdef0~t1", true)] {
        let mut watch = json!({"m":"viewer.watch","p":{"thread":thread,"pack":true}});
        select_mesh_transport(&mut watch, direct);
        assert_eq!(watch["p"]["pack"], packed);
    }
}
