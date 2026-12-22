//! The phone data API over a real socket (JSON frames, and CBOR for the default), with fake project/thread handlers that commit what the real ones commit.
use super::*;
use crate::api::{Caller, Fut, RpcHandler};
use crate::hub::Cfg;
use crate::presenter::Canned;
use tokio::net::TcpListener;
use tokio_tungstenite::connect_async;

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
    std::fs::write(dir.join("token"), "tok").unwrap(); std::fs::write(dir.join("events.jsonl"), format!("{LOG}{more}")).unwrap();
    let cfg = Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mailpush_page_and_live_entry_identify_the_source_project() {
    let post = json!({"$":"MessagePosted","thread":"t2","msg":"tell:12","role":"assistant","text":"Done","at":1700000090,
        "push":{"items":[{"kind":"completed","ref":"thread:t3"},{"kind":"release","thread":"L~work"}]}});
    let (h, _) = up_with("push-owner", &format!("{post}\n")).await;
    let _policies = crate::statehost::start_unshared(h.hub.clone());
    for _ in 0..60 {
        if crate::statehost::with_state_of(&h.hub, |s| s.threads.contains_key("t3")).unwrap_or(false) { break }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    h.mirrors().set_names(Arc::new(|| vec![("L".into(), "other".into())]));
    h.mirrors().fold("L", &[
        json!({"$":"ProjectCreated","id":"L~p","title":"Remote","root":"/workspace/remote","at":1}),
        json!({"$":"ThreadCreated","id":"L~work","project":"L~p","title":"Release","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
    ]);
    let page = entries(&h, &json!({"thread":"t2"})).await.unwrap();
    let items = &page["entries"][0]["push"]["items"];
    assert_eq!(items[0]["project"]["title"], "beta", "{page}");
    assert_eq!(items[0]["project"]["icon"], "folder");
    assert_eq!(items[1]["project"]["title"], "Remote");
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Thread("t2".into())));
    let live = deltas(&h, 0, &[post.to_string()], &mut subs).await;
    assert_eq!(&live[0]["entry"]["push"]["items"], items);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_hello_capabilities_and_both_encodings() {
    assert_eq!(crate::hub::capabilities()["data"]["proto"], "data/1"); assert_eq!(crate::hub::capabilities()["data"]["features"], json!(["images", "actions", "search", "models", "mentions", "bots", "notify", "viewers", "files", "browser", "browserTabs", "diff", "review", "codereview", "fold", "picker", "voice", "order", "layers", "onboard", "push", "settled", "commands", "work", "star", "accounts", "machines", "history", "terms", "links", "devices", "queue", "buy", "status", "subview", "find", "notifysettings", "ring", "hubOffer", "swarm", "sections", "telemetryNotice", "mcpsettings", "skillsettings", "fabprofile", "plan", "mgmt", "replyImages", "cats", "projectcard", "termChat", "copy", "reviewmode", "rail", "gerbers", "follow", "browserstart", "restarting", "fileLinks", "layout", "clone", "reply", "deflate", "open", "shell", "home", "fork", "blobs", "keptChunks", "threadContext", "noProvider", "projecthome", "ringnotes", "chats", "solidcraftWeb", "delete", "rail.project", "skillrefs", "look", "presence", "fleet", "tasks", "approvalcards", "memconflicts", "secondmachine", "seqDelta", "machineTerminal", "orderCancel", "voiceAttachments", "streamer", "sandbox"]));
    let (_h, port) = up("hello").await;
    let mut ws = open(port, "&enc=json").await; let v = next(&mut ws).await;
    assert_eq!((v["t"].as_str(), v["proto"].as_str()), (Some("hello"), Some("data/1"))); assert_eq!(v["hub"], format!("127.0.0.1:{port}"), "the hub as asked (the Host header)"); assert!(v["name"].is_string(), "the machine's name: {v}"); assert_eq!(v["features"], json!(["images", "actions", "search", "models", "mentions", "bots", "notify", "viewers", "files", "browser", "browserTabs", "diff", "review", "codereview", "fold", "picker", "voice", "order", "layers", "onboard", "push", "settled", "commands", "work", "star", "accounts", "machines", "history", "terms", "links", "devices", "queue", "buy", "status", "subview", "find", "notifysettings", "ring", "hubOffer", "swarm", "sections", "telemetryNotice", "mcpsettings", "skillsettings", "fabprofile", "plan", "mgmt", "replyImages", "cats", "projectcard", "termChat", "copy", "reviewmode", "rail", "gerbers", "follow", "browserstart", "restarting", "fileLinks", "layout", "clone", "reply", "deflate", "open", "shell", "home", "fork", "blobs", "keptChunks", "threadContext", "noProvider", "projecthome", "ringnotes", "chats", "solidcraftWeb", "delete", "rail.project", "skillrefs", "look", "presence", "fleet", "tasks", "approvalcards", "memconflicts", "secondmachine", "seqDelta", "machineTerminal", "orderCancel", "voiceAttachments", "streamer", "sandbox"]), "a hub from before images does not list it"); assert!(v["now"].as_u64().unwrap() > 1_600_000_000_000);
    // the default is binary CBOR with plain string keys
    let mut c = open(port, "").await; let m = tokio::time::timeout(Duration::from_secs(5), c.next()).await.unwrap().unwrap().unwrap();
    let Message::Binary(b) = m else { panic!("binary") }; assert!(b.windows(5).any(|w| w == b"proto"), "plain keys, not the hub's dictionary");
    assert!(b.windows(6).any(|w| w == b"data/1"), "hello names the protocol"); // (the hub's own decoder reads at most 32-bit widths; `now` is a 64-bit millisecond count)
    // no credential, no socket
    assert!(connect_async(format!("ws://127.0.0.1:{port}/ws?data=1&enc=json")).await.is_err());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_lists_page_newest_first_and_count_what_waits() {
    let (_h, port) = up("lists").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let r = ask(&mut ws, 1, "projects.list", json!({})).await; let ps = r["result"]["projects"].as_array().unwrap();
    assert_eq!(ps.iter().map(|p| p["id"].as_str().unwrap()).collect::<Vec<_>>(), ["p2", "p1"].iter().map(|x| *x).collect::<Vec<_>>().iter().map(|x| *x).collect::<Vec<_>>(), "recent first: p2 holds the newest thread");
    let p1 = ps.iter().find(|p| p["id"] == "p1").unwrap(); assert_eq!((p1["threadCount"].as_u64(), p1["waiting"].as_u64(), p1["root"].as_str()), (Some(2), Some(1), Some("/tmp/alpha")));
    // (t3 was archived: an archive is a settle now, state/mod.rs, so it is listed like any settled thread, newest first)
    let r = ask(&mut ws, 2, "threads.list", json!({"limit":1})).await; let ts = &r["result"]["threads"]; assert_eq!(ts[0]["id"], "t3"); let next_c = r["result"]["next"].as_str().unwrap().to_string();
    let r = ask(&mut ws, 17, "threads.list", json!({"limit":1,"before":next_c})).await; assert_eq!(r["result"]["threads"][0]["id"], "t2"); let next_c = r["result"]["next"].as_str().unwrap().to_string();
    let r = ask(&mut ws, 3, "threads.list", json!({"limit":1,"before":next_c})).await; let t = &r["result"]["threads"][0]; assert_eq!(t["id"], "t1"); assert!(r["result"]["next"].is_null());
    assert_eq!((t["state"].as_str(), t["waiting"].as_u64(), t["preview"].as_str()), (Some("asking"), Some(1), Some("hi, how can I help with this long reply that goes on")), "an open ask makes the thread asking; the preview is the last thing said");
    let r = ask(&mut ws, 4, "threads.list", json!({"archived":true})).await; assert!(r["result"]["threads"].as_array().unwrap().is_empty(), "nothing is archived any more");
    let r = ask(&mut ws, 5, "threads.list", json!({"project":"p2"})).await; assert_eq!(r["result"]["threads"][0]["id"], "t3", "t3 is listed on its project, not lost");
    let r = ask(&mut ws, 6, "nope", json!({})).await; assert_eq!(r["ok"], false);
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
/// A phone's new thread is made as the desktop's +: its env follows the thread.env setting (a worktree in a git project), or the one it names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_phones_new_thread_gets_a_worktree_like_the_desktops() {
    let (hub, port) = up("wtenv").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let dir = crate::plat::tmp::dir("data-wtenv");
    let pid = ask(&mut ws, 1, "project.add", json!({"path":dir.to_string_lossy()})).await["result"]["project"]["id"].as_str().unwrap().to_string();
    let env = |r: &Value| r["result"]["thread"]["id"].as_str().unwrap().to_string();
    let a = env(&ask(&mut ws, 2, "thread.create", json!({"project":pid})).await); let b = env(&ask(&mut ws, 3, "thread.create", json!({"project":pid,"env":"local"})).await);
    let m = hub.model().await; assert_eq!((m.threads[&a].env.as_str(), m.threads[&b].env.as_str()), ("(setting)", "local"), "no env of its own: the setting decides");
    let r = ask(&mut ws, 4, "thread.create", json!({"project":pid,"env":"elsewhere"})).await; assert_eq!(r["ok"], false, "{r}");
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
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_phones_reply_keeps_the_desktops_in_reply_to_block() {
    let (hub, port) = up("reply").await; let mut ws = open(port, "&enc=json").await; let h = next(&mut ws).await;
    assert!(h["features"].as_array().unwrap().iter().any(|f| f == "reply"), "{h}");
    let dir = crate::plat::tmp::dir("data-reply");
    let pid = ask(&mut ws, 1, "project.add", json!({"path":dir.to_string_lossy()})).await["result"]["project"]["id"].as_str().unwrap().to_string();
    let th = ask(&mut ws, 2, "thread.create", json!({"project":pid,"text":"first words"})).await["result"]["thread"]["id"].as_str().unwrap().to_string();
    let quoted = "All done:\n- **merged**";
    let r = ask(&mut ws, 3, "message.send", json!({"thread":th,"text":"make it faster","clientId":"c-r1","replyTo":{"id":"msg_A:0:aa","text":quoted}})).await; assert_eq!(r["ok"], true, "{r}");
    let e = &r["result"]["entry"]; assert_eq!((e["text"].as_str(), e["replyTo"]["id"].as_str(), e["replyTo"]["quote"].as_str()), (Some("make it faster"), Some("msg_A:0:aa"), Some("All done:")), "{e}");
    // the agent reads exactly what the desktop's Reply sends (session/composer.rs reply_block)
    let kept = { let m = hub.model().await; m.tail(&hub.store, &th, 8).into_iter().find(|r| r.id == "c-r1").map(|r| r.text).unwrap() };
    assert_eq!(kept, format!("{}\n\nmake it faster", crate::session::composer::reply_block("msg_A:0:aa", quoted)));
    let es = ask(&mut ws, 4, "thread.entries", json!({"thread":th})).await; let got = es["result"]["entries"].as_array().unwrap().iter().find(|x| x["id"] == "c-r1").cloned().unwrap();
    assert_eq!((got["text"].as_str(), got["replyTo"]["id"].as_str()), (Some("make it faster"), Some("msg_A:0:aa")), "{got}");
    // a reply with nothing quoted, or no id, is a plain message
    let r = ask(&mut ws, 5, "message.send", json!({"thread":th,"text":"plain","clientId":"c-r2","replyTo":{"id":"m1","text":"  "}})).await; assert!(r["result"]["entry"]["replyTo"].is_null(), "{r}");
    let kept = { let m = hub.model().await; m.tail(&hub.store, &th, 8).into_iter().find(|r| r.id == "c-r2").map(|r| r.text).unwrap() }; assert_eq!(kept, "plain");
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn search_and_find_credit_only_the_words_of_each_message() {
    let (hub, port) = up("search-reply").await;
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let quote = "Orchard rider: FINCH-6 approved.";
    let body = "FINCH-6. One visit.";
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"d20","role":"assistant","text":quote,"at":1700000041})).await.unwrap();
    let before = ask(&mut ws, 1, "search", json!({"q":"second"})).await;
    assert_eq!(before["result"]["threads"][0]["preview"], quote);
    let reply = crate::bots::reply::wrap("d20", quote, body);
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"answer","role":"user","text":reply,"at":1700000042})).await.unwrap();
    let after = ask(&mut ws, 2, "search", json!({"q":"second"})).await;
    assert_eq!(after["result"]["threads"][0]["preview"], body);
    let upload = crate::bots::reply::wrap("answer", body, "Latest revision\n\n[attachment: /private/attachments/t2/k9f-quartz.pdf]\n[attachment: /private/scan.png]");
    let only = crate::bots::reply::wrap("upload", &upload, "[attachment: /b.txt]");
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"upload","role":"user","text":upload,"at":1700000043})).await.unwrap();
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"only","role":"user","text":only,"at":1700000044})).await.unwrap();
    let source = json!({"msg":"d20","role":"assistant","text":quote,"at":1700000041000u64});
    let answer = json!({"msg":"answer","role":"user","text":body,"at":1700000042000u64});
    let pdf = json!({"msg":"upload","role":"user","text":"Latest revision quartz.pdf","at":1700000043000u64});
    let revision = json!({"msg":"upload","role":"user","text":"Latest revision","at":1700000043000u64});
    let file = json!({"msg":"only","role":"user","text":"b.txt","at":1700000044000u64});
    for (q, newest) in [
        ("orchard", vec![&source]), ("chars", vec![]), ("in_reply_to", vec![]), ("orchard visit", vec![]),
        ("f", vec![]), ("fi", vec![&answer, &source]), ("visit", vec![&answer]),
        ("q", vec![]), ("QU", vec![&pdf]), ("revision quartz.pdf", vec![&pdf]), ("revision", vec![&revision]),
        ("b.txt", vec![&file]), ("quartz b.txt", vec![]), ("visit quartz", vec![]),
        ("private", vec![]), ("k9f", vec![]), ("scan.png", vec![]), ("attachment", vec![]),
    ] {
        let home = ask(&mut ws, 3, "search", json!({"q":q})).await;
        let find = ask(&mut ws, 4, "find", json!({"thread":"t2","q":q})).await;
        let hits = home["result"]["messages"].as_array().unwrap();
        let matches = find["result"]["matches"].as_array().unwrap();
        assert_eq!(hits.len(), newest.len(), "search {q}: {home}");
        assert_eq!(matches.len(), newest.len(), "find {q}: {find}");
        for ((h, m), want) in hits.iter().zip(matches.iter().rev()).zip(newest) {
            assert_eq!(h["thread"], "t2");
            for k in ["msg", "role", "text", "at"] {
                assert_eq!(h[k], want[k], "search {q}: {h}");
                assert_eq!(m[k], want[k], "find {q}: {m}");
            }
        }
    }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_split_image_keeps_its_own_threads_reply() {
    let (hub, _) = up("reply-images").await;
    for (id, first, last) in [("same-a", "t1", "t2"), ("same-b", "t2", "t1")] {
        let a = crate::bots::reply::wrap("a", "Sky", "Blue &demo/one\n[attachment: /a.txt]");
        let b = crate::bots::reply::wrap("b", "Grass", "Green\n[attachment: /b.txt]");
        let mut cached = user_entry(id, &a, 1);
        with_attached(&mut cached, &a);
        with_refs_with(&mut cached, Some(r#"{"demo":[{"value":"one","label":"One"}]}"#));
        cached["voice"] = json!({"via":"hold"}); cached["clientId"] = json!(id);
        remember(&hub, "t1", id, &cached);
        let image = |th: &str| json!({"$":"MessageAttached","thread":th,"msg":id,"attachments":[{"id":th}],"at":1700000042});
        let start = hub.store.len();
        hub.commit_many(&[
            json!({"$":"MessagePosted","thread":"t2","role":"user","msg":id,"text":b,"at":1700000040}),
            json!({"$":"MessagePosted","thread":"t1","role":"user","msg":id,"text":a,"at":1700000041}),
            image(first), image(last),
        ]).await.unwrap();
        let lines = hub.store.range(start, start + 4).unwrap();
        for (th, text, to, quote, file) in [("t1", "Blue &demo/one", "a", "Sky", "a.txt"), ("t2", "Green", "b", "Grass", "b.txt")] {
            let page = entries(&hub, &json!({"thread":th})).await.unwrap();
            let e = page["entries"].as_array().unwrap().iter().find(|e| e["id"] == id).unwrap();
            assert_eq!(e["text"], text); assert_eq!(e["replyTo"], json!({"id":to,"quote":quote}));
            assert_eq!(e["attached"][0]["name"], file); assert_eq!(e["attachments"], image(th)["attachments"]);
        }
        // A subscriber catching up can be far behind the current model.
        let later: Vec<_> = (0..48).map(|i| json!({"$":"ActivityLogged","thread":"t2","act":format!("{id}-{i}"),"tone":"tool","kind":"Read","summary":"file","at":1700000043})).collect();
        hub.commit_many(&later).await.unwrap();
        for cut in [0, 2] { // posts and images in one batch, then in separate batches
            let mut subs = Subs::default();
            subs.subs = vec![(1, Topic::Thread("t1".into())), (2, Topic::Thread("t2".into()))];
            let mut frames = deltas(&hub, start, &lines[..cut], &mut subs).await;
            frames.extend(deltas(&hub, start + cut, &lines[cut..], &mut subs).await);
            let pushed = |sub: u64| frames.iter().filter(|f| f["k"] == "entry" && f["sub"] == sub).map(|f| &f["entry"]).collect::<Vec<_>>();
            let green = pushed(2); assert_eq!(green.len(), 2);
            for e in &green {
                assert_eq!(e["text"], "Green"); assert_eq!(e["replyTo"], json!({"id":"b","quote":"Grass"}));
                assert_eq!(e["attached"], json!([{"name":"b.txt","path":"/b.txt"}]));
                for key in ["refs", "voice", "clientId"] { assert!(e.get(key).is_none(), "{key}: {e}") }
            }
            assert_eq!(green[1]["attachments"], image("t2")["attachments"]);
            let blue = pushed(1); assert_eq!(blue.len(), 2);
            assert_eq!(blue[1]["text"], "Blue &demo/one"); assert_eq!(blue[1]["attachments"], image("t1")["attachments"]);
            if cut == 2 { assert_eq!(blue[1]["refs"][0]["label"], "One"); assert_eq!(blue[1]["voice"]["via"], "hold"); }
        }
        // With no matching post, even a replay of a cached id must not invent a bubble.
        let mut subs = Subs::default(); subs.subs.push((3, Topic::Thread("t3".into())));
        let frames = deltas(&hub, hub.store.len(), &[image("t3").to_string()], &mut subs).await;
        assert!(frames.iter().all(|f| f["k"] != "entry"));
    }
}

#[test] fn a_phone_reply_splits_only_one_whole_leading_block() {
    let block = crate::bots::reply::wrap("m", "quote", "answer");
    for text in ["  ordinary words  ", "<in_reply_to msg=m chars=8>\nshort\n</in_reply_to>", &format!("Example:\n{block}")] {
        let e = user_entry("u", text, 1);
        assert_eq!(e["text"], text); assert!(e.get("replyTo").is_none());
    }
    let nested = crate::bots::reply::wrap("outer", "line", &block);
    let e = user_entry("u", &nested, 1);
    assert_eq!(e["text"], block); assert_eq!(e["replyTo"]["id"], "outer");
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
#[test]
fn desktop_image_ids_match_the_order_of_the_inline_references() {
    let home = std::path::Path::new("home");
    let text = "Compare [Image 2] to [Image 1]\n\n[attachment: home/attachments/t/aa-one.png]\n[attachment: home/attachments/t/bb-notes.pdf]\n[attachment: home/attachments/t/cc-two.jpg]";
    assert_eq!(super::desktop_images(home, "t", text), Some(json!([
        {"id":"t~aa-one.png","name":"one.png","mime":"image/png"},
        {"id":"t~cc-two.jpg","name":"two.jpg","mime":"image/jpeg"}
    ])));
    assert_eq!(super::shown_text(text), "Compare [Image 2] to [Image 1]");
    assert_eq!(super::desktop_images(home, "other", text), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_images_are_stored_told_to_the_agent_and_read_back() {
    use base64::Engine; let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let (hub, port) = up("images").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 1, 2, 3, 4];
    let r = ask(&mut ws, 1, "message.send", json!({"thread":"t2","text":"see this","clientId":"img-1","attachments":[{"name":"a b.png","mime":"image/png","data":b64(&png)},{"name":"c.jpg","mime":"image/jpeg","data":b64(b"jpegbytes")}]})).await;
    assert_eq!(r["ok"], true, "{r}"); let e = &r["result"]["entry"]; assert_eq!((e["clientId"].as_str(), e["text"].as_str()), (Some("img-1"), Some("see this")));
    let at = e["attachments"].as_array().unwrap(); assert_eq!(at.len(), 2); assert_eq!((at[0]["name"].as_str(), at[0]["mime"].as_str(), at[0]["bytes"].as_u64()), (Some("a b.png"), Some("image/png"), Some(png.len() as u64)));
    let id = at[0]["id"].as_str().unwrap().to_string(); assert!(id.starts_with("t2~") && !id.contains('/') && !id.contains(' '), "opaque and path-safe: {id}");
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
#[test] fn data_plain_cbor_has_string_keys_and_the_hubs_decoder_reads_it_back() {
    let v = json!({"t":"reply","id":7,"ok":true,"result":{"xs":[1,-2,300,70000,"é"],"n":null,"f":false}});
    let mut o = vec![]; cbor_plain(&v, &mut o); assert_eq!(crate::cbor::decode(&o).unwrap(), v);
    assert!(o.windows(6).any(|w| w == b"result"));
}

// a phone's push calls: a token reaches the log, and push.state's answer is its own fields, not the rpc's reply around them
struct PushState;
impl crate::api::RpcHandler for PushState {
    fn methods(&self) -> &'static [&'static str] { &["push.state"] }
    fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a crate::api::Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> { Box::pin(async move { vec![json!({"t":"reply","id":id,"ok":true,"result":{"keys":["k"],"badge":2,"quiet":"off","urgent":false}})] }) }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_phone_registers_its_token_and_reads_push_state_over_data() {
    let (h, port) = up("push").await; h.register_rpc(Arc::new(crate::net::devices::Devices)); h.register_rpc(Arc::new(PushState));
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let r = ask(&mut ws, 1, "device.register", json!({"token":"abc123","platform":"ios","kind":"alert","env":"sandbox","bundle":"dev.backplane.mobile"})).await; assert_eq!((r["ok"].as_bool(), &r["result"]), (Some(true), &json!({})), "{r}");
    assert!(h.store.range(0, usize::MAX).unwrap().iter().any(|l| l.contains("DeviceRegistered") && l.contains("abc123")));
    let r = ask(&mut ws, 2, "device.register", json!({"token":"a b"})).await; assert_eq!(r["ok"], false, "{r}");
    let r = ask(&mut ws, 3, "push.state", json!({})).await; assert_eq!(r["result"], json!({"keys":["k"],"badge":2,"quiet":"off","urgent":false}));
}

// the composer's own commands (feature commands): never a message, whatever the app
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn the_composers_commands_run_and_are_never_posted() {
    let (h, port) = up("cmds").await; let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await; assert_eq!(hello["commands"][0]["word"], "/btw"); assert_eq!(hello["commands"][0]["label"], "Ask");
    let n = h.store.len();
    for text in ["/btw why", "/give >x", "/secret sk-abc123", "/intent # Goal"] { let r = ask(&mut ws, 1, "message.send", json!({"thread":"t1","text":text})).await; assert_eq!(r["ok"], false, "{text}"); assert!(r["error"].to_string().contains("Update it"), "{r}"); }
    assert_eq!(h.store.len(), n, "an old app's command reaches neither the log nor the thread");
    assert_eq!(ask(&mut ws, 2, "composer.run", json!({"thread":"t1","text":"/btw"})).await["error"], crate::session::composer::BTW_EMPTY);
    assert_eq!(ask(&mut ws, 3, "composer.run", json!({"thread":"t1","text":"hello"})).await["ok"], false);
    assert_eq!(ask(&mut ws, 4, "composer.run", json!({"thread":"zz","text":"/btw x"})).await["ok"], false);
    assert_eq!(ask(&mut ws, 5, "composer.run", json!({"thread":"t1","text":"/secret gh"})).await["result"], json!({"kind":"secret","name":"gh"}));
    assert_eq!(ask(&mut ws, 6, "composer.run", json!({"thread":"t1","text":"/btw why"})).await["result"], json!({"kind":"btw","q":"why"}));
    let a = loop { let v = next(&mut ws).await; if v["k"] == "btw" { break v } };
    assert_eq!((a["t"].as_str(), a["thread"].as_str(), a["q"].as_str()), (Some("d"), Some("t1"), Some("why"))); assert!(a["a"].as_str().unwrap().contains("Settings, Agents"), "no model here: it says where the model is chosen");
    assert!(hello["commands"].as_array().unwrap().iter().any(|c| c["word"] == "/project"), "{hello}");
    assert_eq!(ask(&mut ws, 7, "composer.run", json!({"thread":"t1","text":"/project"})).await["result"], json!({"kind":"project"}), "alone: the app's Add project");
    assert_eq!(ask(&mut ws, 8, "composer.run", json!({"thread":"t1","text":"/project puck Build it"})).await["result"], json!({"kind":"made","thread":"made-8","note":""}));
    assert_eq!(ask(&mut ws, 9, "composer.run", json!({"thread":"t1","text":"/new-project full","exists":true})).await["result"], json!({"kind":"exists","path":"/h/full","error":"/h/full is there and is not empty."}));
    let r = ask(&mut ws, 10, "composer.run", json!({"thread":"t1","text":"/project full"})).await; assert_eq!((r["ok"].as_bool(), r["error"].as_str()), (Some(false), Some("/h/full is there and is not empty.")), "an app that offers no Add existing gets the words");
    assert_eq!(ask(&mut ws, 11, "composer.run", json!({"thread":"t1","text":"/project a?b"})).await["ok"], false);
    assert_eq!(h.store.len(), n);
}

// Conversation history (feature history): the old Scratch chats, found by search and opened as they were; nothing starts there
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn scratch_chats_are_history_found_by_search_and_never_a_place_to_start() {
    let chat = |id: &str, title: &str, at: u64| format!("{{\"$\":\"ThreadCreated\",\"id\":\"{id}\",\"project\":\"scratch\",\"title\":\"{title}\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":{at}}}\n");
    let more = format!("{{\"$\":\"ProjectCreated\",\"id\":\"scratch\",\"title\":\"Scratch\",\"root\":\"/tmp/scratch\",\"at\":1700000002}}\n{}{}{{\"$\":\"MessagePosted\",\"thread\":\"s1\",\"msg\":\"m9\",\"role\":\"user\",\"text\":\"which crossing\",\"at\":1700000041}}\n",
        chat("s1", "zebra crossing chat", 1700000040), chat("s2", "old notes", 1700000050));
    let (_h, port) = up_with("history", &more).await; let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await; assert!(hello["features"].as_array().unwrap().contains(&json!("history")));
    let ids = |v: &Value| v.as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let r = ask(&mut ws, 1, "projects.list", json!({})).await; assert!(!ids(&r["result"]["projects"]).contains(&"scratch".to_string()), "Scratch is no project to start a thread in: {r}");
    let r = ask(&mut ws, 2, "threads.list", json!({})).await; let t = ids(&r["result"]["threads"]); assert!(!t.contains(&"s1".into()) && !t.contains(&"s2".into()), "its chats are history, not a project's threads: {t:?}");
    assert!(r["result"]["threads"].as_array().unwrap().iter().all(|t| t["history"] == false));
    let r = ask(&mut ws, 3, "history.list", json!({})).await; let h = &r["result"];
    assert_eq!((ids(&h["threads"]), h["count"].as_u64(), ids(&h["live"]).len()), (vec!["s2".to_string(), "s1".into()], Some(2), 0), "newest first, every chat counted: {h}");
    assert!(h["threads"].as_array().unwrap().iter().all(|t| t["history"] == true && t["project"] == "scratch")); assert_eq!(h["threads"][1]["preview"], "which crossing");
    let r = ask(&mut ws, 4, "history.list", json!({"q":"ZEBRA cross"})).await; assert_eq!((ids(&r["result"]["threads"]), r["result"]["count"].as_u64()), (vec!["s1".to_string()], Some(2)), "every word of the search, any case; the count is the group's");
    assert!(ask(&mut ws, 5, "history.list", json!({"q":"nothing like it"})).await["result"]["threads"].as_array().unwrap().is_empty());
    let r = ask(&mut ws, 6, "history.list", json!({"limit":1})).await; assert_eq!(ids(&r["result"]["threads"]), ["s2"]); let c = r["result"]["next"].as_str().unwrap().to_string();
    let r = ask(&mut ws, 7, "history.list", json!({"limit":1,"before":c})).await; assert_eq!(ids(&r["result"]["threads"]), ["s1"]); assert!(r["result"]["next"].is_null());
    let r = ask(&mut ws, 8, "search", json!({"q":"zebra"})).await; assert_eq!(ids(&r["result"]["threads"]), ["s1"]); assert_eq!(r["result"]["threads"][0]["history"], true, "a found chat says it is history");
    let r = ask(&mut ws, 9, "search", json!({"q":"scratch"})).await; assert!(ids(&r["result"]["threads"]).is_empty() && ids(&r["result"]["projects"]).is_empty(), "Scratch's name is no project's: {r}");
    let r = ask(&mut ws, 10, "mentions.list", json!({"q":"scr","kind":"%"})).await; assert!(r["result"]["items"].as_array().unwrap().is_empty());
    // it opens as it was, read and write
    let r = ask(&mut ws, 11, "thread.entries", json!({"thread":"s1"})).await; assert_eq!(r["result"]["thread"]["history"], true); assert_eq!(r["result"]["entries"][0]["text"], "which crossing");
    let n = _h.store.len();
    let r = ask(&mut ws, 12, "thread.create", json!({"project":"scratch","text":"hi"})).await; assert_eq!(r["error"], super::SCRATCH_CLOSED);
    assert_eq!(_h.store.len(), n, "nothing was made");
}

// the phone additions (data/ext.rs)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_additions_search_models_mentions_directory_and_actions() {
    let (_h, port) = up("ext").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let r = ask(&mut ws, 1, "search", json!({"q":"SECOND"})).await; assert_eq!(r["result"]["threads"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect::<Vec<_>>(), vec!["t2"], "case-insensitive, by title");
    let r = ask(&mut ws, 2, "search", json!({"q":"alpha"})).await; assert_eq!(r["result"]["projects"][0]["id"], "p1"); assert_eq!(r["result"]["threads"].as_array().unwrap().len(), 2, "a project's name finds its threads");
    assert!(ask(&mut ws, 3, "search", json!({"q":""})).await["result"]["threads"].as_array().unwrap().is_empty());
    // what was said: a word of a message finds it, in any thread or in the one named; `messages: false` leaves them out
    let r = ask(&mut ws, 30, "search", json!({"q":"HOW CAN"})).await; let m = &r["result"]["messages"];
    assert_eq!((m[0]["thread"].as_str(), m[0]["msg"].as_str(), m[0]["role"].as_str(), m[0]["title"].as_str()), (Some("t1"), Some("m2"), Some("assistant"), Some("First")), "{r}");
    assert!(ask(&mut ws, 31, "search", json!({"q":"hello","thread":"t2"})).await["result"]["messages"].as_array().unwrap().is_empty(), "another thread's search");
    assert!(ask(&mut ws, 32, "search", json!({"q":"hello","messages":false})).await["result"]["messages"].as_array().unwrap().is_empty());
    // find in a thread: every message with every word, oldest first, `at` in ms; a line appended since is found at once (the index reads only it)
    let r = ask(&mut ws, 33, "find", json!({"thread":"t1","q":"HE"})).await; let m = &r["result"]["matches"];
    assert_eq!((m[0]["msg"].as_str(), m[1]["msg"].as_str(), r["result"]["total"].as_u64()), (Some("m1"), Some("m2"), Some(2)), "{r}"); assert_eq!(m[0]["at"], 1700000011000u64);
    _h.store.append(r#"{"$":"MessagePosted","thread":"t1","msg":"m9","role":"user","text":"and the pinecone?","at":1700000040}"#).unwrap();
    let r = ask(&mut ws, 34, "find", json!({"thread":"t1","q":"pinecone"})).await; assert_eq!(r["result"]["matches"][0]["msg"], "m9", "{r}");
    assert!(ask(&mut ws, 35, "find", json!({"thread":"t2","q":"pinecone"})).await["result"]["matches"].as_array().unwrap().is_empty(), "another thread's");
    assert!(ask(&mut ws, 36, "find", json!({"thread":"nope","q":"pinecone"})).await["error"].is_string(), "an unknown thread");
    let r = ask(&mut ws, 4, "models.list", json!({})).await; assert!(r["result"]["models"]["claude"].as_array().map_or(false, |a| !a.is_empty()), "claude's models are built in");
    let r = ask(&mut ws, 5, "mentions.list", json!({"q":"fir","kind":">"})).await; assert_eq!(r["result"]["items"][0]["label"], "First"); assert_eq!(r["result"]["items"][0]["sigil"], ">");
    let r = ask(&mut ws, 6, "mentions.list", json!({"q":"alp","kind":"%"})).await; assert_eq!(r["result"]["items"][0]["id"], "p1");
    assert_eq!((r["result"]["items"][0]["word"].as_str(), ask(&mut ws, 61, "mentions.list", json!({"q":"sec","kind":">"})).await["result"]["items"][0]["word"].as_str()), (Some("%alpha"), Some(">second")), "the word the desktop's popup puts in the draft, which /give reads");
    let r = ask(&mut ws, 7, "bots.list", json!({})).await; assert_eq!((r["result"]["bots"].as_array().unwrap().len(), r["result"]["rooms"].as_array().unwrap().len()), (0, 0), "no bots lane on this hub: empty, not an error");
    // feature cats: a name's cat in a colour, as the desktop draws it; no uberbot here to name
    let r = ask(&mut ws, 71, "cat.rig", json!({"name":"Bub","color":"#6fb3f2","mood":"idle"})).await;
    assert_eq!((r["result"]["look"].as_u64(), r["result"]["color"].as_str()), (Some(crate::bots::cat::look_of("Bub")), Some("#6fb3f2")));
    assert!(r["result"]["parts"].as_array().unwrap().iter().any(|p| p["name"] == "body" && p["fill"] == 0x6fb3f2)); assert_eq!(r["result"]["presets"].as_array().unwrap().len(), 10);
    assert_eq!(ask(&mut ws, 72, "bot.cat", json!({"color":"#000000"})).await["ok"], false, "no uberbot on this hub: nothing to colour");
    let r = ask(&mut ws, 8, "thread.act", json!({"thread":"t1","action":"pin"})).await; assert_eq!(r["ok"], true); assert_eq!(r["result"]["thread"]["id"], "t1");
    let r = ask(&mut ws, 9, "thread.act", json!({"thread":"t1","action":"explode"})).await; assert_eq!(r["ok"], false);
    let r = ask(&mut ws, 10, "thread.act", json!({"thread":"nope","action":"pin"})).await; assert_eq!(r["ok"], false);
    // a section row's snooze and wake by the row's own value (sections.rs `snooze`, `wake`), and a project page's visit: the phones' and the web's `sidebar.act`
    let r = ask(&mut ws, 101, "sidebar.act", json!({"action":"row-snooze","value":"t1|1h"})).await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!(ask(&mut ws, 102, "sidebar.act", json!({"action":"row-snooze","value":"hub|t1|off"})).await["ok"], true, "the window's value carries its hub first");
    assert_eq!(ask(&mut ws, 103, "sidebar.act", json!({"action":"row-snooze","value":"t1|forever"})).await["ok"], false, "a span the hub does not know");
    assert_eq!(ask(&mut ws, 104, "sidebar.act", json!({"action":"row-snooze","value":"nope|1h"})).await["ok"], false, "an unknown thread");
    assert_eq!(ask(&mut ws, 105, "sidebar.act", json!({"action":"row-snooze","value":"t1"})).await["ok"], false, "no span");
    assert_eq!(ask(&mut ws, 107, "sidebar.act", json!({"action":"explode","value":"t1"})).await["error"], "no such action");
    let r = ask(&mut ws, 11, "thread.act", json!({"thread":"t1","action":"rename","title":"  "})).await; assert_eq!(r["ok"], false, "a blank title is refused before any request");
    // the badge and Move to top level
    let r = ask(&mut ws, 12, "badge.list", json!({})).await; assert_eq!((r["result"]["colors"][0]["name"].as_str(), r["result"]["icons"][0].as_str()), (Some("blue"), Some("folder")));
    assert_eq!(ask(&mut ws, 13, "project.act", json!({"project":"p1","action":"color","value":"pink"})).await["ok"], true);
    assert_eq!(ask(&mut ws, 14, "project.act", json!({"project":"p1","action":"icon","value":"cpu"})).await["ok"], true);
    assert_eq!(ask(&mut ws, 15, "project.act", json!({"project":"p1","action":"color","value":"mauve"})).await["ok"], false, "only a tint of the list");
    assert_eq!(ask(&mut ws, 16, "project.act", json!({"project":"p1","action":"icon","value":"skull"})).await["ok"], false);
    assert_eq!(ask(&mut ws, 17, "thread.act", json!({"thread":"t2","action":"detach"})).await["ok"], true);
    let r = ask(&mut ws, 18, "search", json!({"q":"alpha"})).await; let p = &r["result"]["projects"][0];
    assert!(p["css"].as_str().unwrap().starts_with('#') && !p["color"].as_str().unwrap().is_empty() && p["icon"] == "folder", "a project carries its badge: {p}");
    assert_eq!(r["result"]["threads"][0]["parent"], "", "a thread says what it is under");
}
#[tokio::test] async fn fork_action_returns_the_new_thread() {
    let (fixture, port) = up("fork-action").await;
    crate::commands::start(fixture.hub.clone());
    let mut ws = open(port, "&enc=json").await;
    let fork = ask(&mut ws, 81, "thread.act", json!({"thread":"t1","action":"fork"})).await;
    let created = &fork["result"]["thread"];
    assert_eq!(created["title"], "Fork: First", "{fork}");
    assert_ne!(created["id"].as_str().unwrap(), "t1");
    // Back to the original: the fork's work goes to t1 with its next message; a thread that is not a fork is refused
    let back = ask(&mut ws, 82, "thread.act", json!({"thread":created["id"],"action":"back"})).await; assert_eq!(back["ok"], true, "{back}");
    assert_eq!(ask(&mut ws, 83, "thread.act", json!({"thread":"t1","action":"back"})).await["ok"], false, "t1 is not a fork");
}

#[test] fn notify_says_what_the_gate_sent() {
    let n = ext::notify_of(&json!({"$":"PushSent","kind":"needs_you","thread":"t1","ask":"a1","key":"push-1","title":"Bub","body":"Approve?","badge":2,"through":false,"sent":1,"at":9}));
    assert_eq!(n, json!({"kind":"needs_you","thread":"t1","ask":"a1","key":"push-1","title":"Bub","body":"Approve?","badge":2,"through":false,"sound":true,"link":"","url":"backplane://thread/t1?ask=a1"}));
    let sub_n = ext::notify_of(&json!({"$":"PushSent","kind":"needs_you","thread":"t1","ask":"a2","sub":"c9","key":"push-2","title":"Sub","body":"Needs approval","badge":1,"through":true,"sent":1,"at":10}));
    let sub_n = d(7, "notify", sub_n);
    assert_eq!(sub_n["sub"], 7);
    assert_eq!(sub_n["subKey"], "c9");
    assert_eq!(sub_n["url"], "backplane://thread/t1?ask=a2&sub=c9");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_activity_arrives_ready_to_fold_in_the_desktops_words() {
    let (hub, port) = up("fold").await;
    for l in [r#"{"$":"ActivityLogged","thread":"t2","act":"a2","tone":"tool","kind":"mcp__backplane__viewer_show","summary":"open the board","at":1700000021}"#,
              r#"{"$":"ActivityLogged","thread":"t2","act":"a3","tone":"tool","kind":"TodoWrite","summary":"TodoWrite","at":1700000022}"#,
              r#"{"$":"ActivityLogged","thread":"t2","act":"a4","tone":"step","kind":"step","summary":"{\"p\":\"\",\"w\":\"start\"}","at":1700000023}"#,
              r#"{"$":"ActivityLogged","thread":"t2","act":"a5","tone":"step","kind":"step","summary":"{\"p\":\"abc\",\"w\":\"end\",\"f\":[\"M\\tboard.kicad_pcb\"]}","at":1700000024}"#,
              r#"{"$":"ActivityLogged","thread":"t2","act":"a6","tone":"error","kind":"result","summary":"","at":1700000025}"#,
              r#"{"$":"MessagePosted","thread":"t2","msg":"m9","role":"assistant","text":"  ","at":1700000026}"#] {
        hub.commit(&serde_json::from_str::<Value>(l).unwrap()).await.unwrap();
    }
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let r = ask(&mut ws, 1, "thread.entries", json!({"thread":"t2"})).await; let es = r["result"]["entries"].as_array().unwrap().clone();
    assert_eq!(es.iter().map(|e| e["id"].as_str().unwrap()).collect::<Vec<_>>(), ["a2", "a3", "a5", "a6"], "the design before the edits and a blank reply are no entries");
    assert_eq!(es[0]["tool"]["name"], "viewer_show"); assert_eq!(es[0]["tool"]["summary"], "open the board");
    assert_eq!(es[1]["tool"]["name"], "To-do"); assert_eq!(es[1]["tool"]["summary"], "", "a summary that only repeats the name says nothing");
    assert_eq!(es[2]["kind"], "step"); assert_eq!(es[2]["label"], "Design change · board.kicad_pcb");
    assert_eq!(es[3]["kind"], "note"); assert_eq!(es[3]["tone"], "error"); assert_eq!(es[3]["text"], "The turn ended with an error; the agent gave no reason.");
    let r = ask(&mut ws, 2, "threads.list", json!({"project":"p1"})).await; let t1 = r["result"]["threads"].as_array().unwrap().iter().find(|t| t["id"] == "t1").unwrap().clone();
    assert_eq!(t1["preview"], "hi, how can I help with this long reply that goes on", "the last thing said, not the tool call after it");
    assert_eq!(t1["chip"], "claude / default / auto");
    let sub = ask(&mut ws, 3, "subscribe", json!({"topic":"thread","thread":"t2"})).await; assert!(sub["ok"] == true);
    hub.commit(&json!({"$":"ActivityLogged","thread":"t2","act":"a7","tone":"step","kind":"step","summary":"{\"p\":\"\",\"w\":\"start\"}","at":1700000030})).await.unwrap();
    hub.commit(&json!({"$":"ActivityLogged","thread":"t2","act":"a8","tone":"tool","kind":"Bash","summary":"ls","at":1700000031})).await.unwrap();
    let v = loop { let v = next(&mut ws).await; if v["k"] == "entry" { break v } };
    assert_eq!(v["entry"]["id"], "a8", "a design base is not pushed either"); assert_eq!(v["entry"]["tool"]["name"], "Bash"); assert_eq!(v["entry"]["at"], 1700000031000u64);
}
// lane 2: a subagent's own timeline, opened from its Agent call (`tool.sub`), read whole and pushed as it moves
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_a_subagents_view_is_read_from_its_call_and_pushed_as_it_moves() {
    let (hub, port) = up("subview").await;
    let mut ws = open(port, "&enc=json").await; let hello = next(&mut ws).await; assert!(hello["features"].as_array().unwrap().iter().any(|x| x == "subview"));
    for e in [json!({"$":"ActivityLogged","thread":"t1","act":"c9","tone":"tool","kind":"Agent","summary":"Survey","at":1700000040}),
        json!({"$":"ActivityLogged","thread":"@sub:t1","act":"c9/about","tone":"c9","kind":"about","summary":"{\"type\":\"Explore\",\"model\":\"\",\"prompt\":\"Find the boards.\",\"description\":\"Survey\"}","at":1700000040}),
        json!({"$":"ActivityLogged","thread":"@sub:t1","act":"c9/s1","tone":"c9","kind":"Bash","summary":"ls","at":1700000041}),
        json!({"$":"ActivityLogged","thread":"@sub:t1","act":"c9/s1/result","tone":"c9","kind":"result","summary":"{\"use\":\"s1\",\"text\":\"main.kicad_pcb\",\"error\":false}","at":1700000042})] { hub.commit(&e).await.unwrap(); }
    let r = ask(&mut ws, 1, "thread.entries", json!({"thread":"t1"})).await;
    let call = r["result"]["entries"].as_array().unwrap().iter().find(|e| e["id"] == "c9").unwrap().clone(); assert_eq!(call["tool"]["sub"], "c9", "the Agent call names its subagent");
    let r = ask(&mut ws, 2, "thread.sub", json!({"thread":"t1","key":"c9"})).await; let v = &r["result"]["view"];
    assert_eq!((v["title"].as_str(), v["ask"].as_str(), v["key"].as_str()), (Some("Survey"), Some("Find the boards."), Some("c9")));
    let kinds: Vec<&str> = v["entries"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect(); assert_eq!(kinds, ["user", "tool"]);
    assert_eq!((v["entries"][1]["tool"]["name"].as_str(), v["entries"][1]["tool"]["result"].as_str()), (Some("Bash"), Some("main.kicad_pcb")));
    assert!(ask(&mut ws, 3, "thread.sub", json!({"thread":"t1","key":"nope"})).await["result"]["view"].is_null());
    assert_eq!(ask(&mut ws, 4, "thread.sub", json!({"thread":"t1"})).await["ok"], false);
    let sub = ask(&mut ws, 5, "subscribe", json!({"topic":"sub","thread":"t1","key":"c9"})).await; assert_eq!(sub["ok"], true); let n = sub["result"]["sub"].as_u64().unwrap();
    assert_eq!(ask(&mut ws, 6, "subscribe", json!({"topic":"sub","thread":"nope","key":"c9"})).await["ok"], false);
    hub.commit(&json!({"$":"ActivityLogged","thread":"@sub:t2","act":"c9/x","tone":"c9","kind":"say","summary":"another thread's","at":1700000043})).await.unwrap();
    hub.commit(&json!({"$":"ActivityLogged","thread":"@sub:t1","act":"c9/m1:0","tone":"c9","kind":"say","summary":"One board.","at":1700000044})).await.unwrap();
    let v = loop { let v = next(&mut ws).await; if v["k"] == "sub" { break v } };
    assert_eq!((v["sub"].as_u64(), v["thread"].as_str(), v["key"].as_str()), (Some(n), Some("t1"), Some("c9")));
    let es = v["view"]["entries"].as_array().unwrap(); assert_eq!((es.len(), es[2]["kind"].as_str(), es[2]["text"].as_str()), (3, Some("assistant"), Some("One board.")));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_the_picker_offers_what_the_desktop_does_and_a_pick_is_its_request() {
    let (_hub, port) = up("picker").await;
    let mut ws = open(port, "&enc=json").await; let hello = next(&mut ws).await;
    for f in ["fold", "picker", "work"] { assert!(hello["features"].as_array().unwrap().iter().any(|x| x == f), "{f}"); }
    let r = ask(&mut ws, 1, "thread.picker", json!({"thread":"t1"})).await; let p = &r["result"]["picker"];
    assert_eq!(p["chip"], "claude / default / auto");
    let titles: Vec<&str> = p["sections"].as_array().unwrap().iter().map(|x| x["title"].as_str().unwrap()).collect(); assert_eq!(titles, ["Model", "Effort", "Provider", "Permissions"]);
    let model = &p["sections"][0]["choices"]; assert_eq!(model[0]["label"], "default"); assert_eq!(model[0]["on"], true); assert_eq!(model[2]["value"], "opus"); assert_eq!(model[2]["label"], "Opus 5.5 \u{b7} claude-opus-5-5");
    assert_eq!(p["sections"][2]["choices"][1]["value"], "codex", "a provider's value is its name, without the desktop's @");
    let r = ask(&mut ws, 2, "thread.picker", json!({"provider":"codex"})).await; let p = &r["result"]["picker"];
    assert_eq!(p["chip"], "codex / default / auto"); assert_eq!(p["sections"][0]["choices"].as_array().unwrap().len(), 1, "no listing: its default");
    assert_eq!(p["sections"][3]["choices"][0]["on"], true, "a new thread asks for approvals by default");
    let r = ask(&mut ws, 3, "thread.picker", json!({"provider":"opencode"})).await; assert_eq!(r["result"]["picker"]["sections"][1]["title"], "Provider", "no effort levels, no Effort section");
    for (i, (a, v)) in [("model", "opus"), ("effort", "high"), ("provider", "codex"), ("runtime", "auto")].iter().enumerate() {
        let r = ask(&mut ws, 10 + i as u64, "thread.pick", json!({"thread":"t1","action":a,"value":v})).await; assert_eq!(r["ok"], true, "{a}"); assert_eq!(r["result"]["thread"]["id"], "t1");
    }
    let r = ask(&mut ws, 20, "thread.pick", json!({"thread":"t1","action":"colour","value":"x"})).await; assert_eq!(r["ok"], false);
    let r = ask(&mut ws, 21, "thread.pick", json!({"thread":"nope","action":"model","value":"x"})).await; assert_eq!(r["ok"], false);
    let r = ask(&mut ws, 22, "thread.create", json!({"project":"p1","provider":"claude","model":"opus","effort":"high","runtime":"auto"})).await; assert_eq!(r["ok"], true);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reselect_from_native_picker_without_opening_settings_first() {
    use crate::settings::accounts as ac;
    let (hub, port) = up("reselect").await;
    crate::commands::start(hub.clone());
    let key = ac::binding_key("t1", "claude");
    let inv = json!({"profiles":[{"id":"work","provider":"claude","state":"connected","epoch":5,"label":"Work"}]});
    hub.commit_many(&[
        json!({"$":"SettingSet","key":"accounts.inventory","value":inv.to_string(),"at":1700000031}),
        json!({"$":"SettingSet","key":key,"value":ac::binding_show("work", 2),"at":1700000032})
    ]).await.unwrap();
    let mut ws = open(port, "&enc=json").await;
    let _hello = next(&mut ws).await;
    let pick = json!({"thread":"t1","action":"account","value":"work\u{1f}5"});
    assert_eq!(super::webpolicy::policy("thread.pick", &pick), super::webpolicy::Policy::Denied);
    let r = ask(&mut ws, 1, "thread.pick", pick).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(hub.setting(&key).await, Some(ac::binding_show("work", 5)));
}
#[test] fn the_picker_keeps_a_model_the_list_lacks_and_marks_what_is_in_force() {
    let models = json!({"claude":[{"value":"opus","label":"Opus","ok":true,"why":""}],"codex":[{"value":"gpt","label":"GPT","ok":false,"why":"its CLI is not installed on this machine"}]});
    let p = super::ext::picker_sections(&models, "claude", "old-model", "high", "auto");
    assert_eq!(p["chip"], "claude / old-model / high");
    let m = p["sections"][0]["choices"].as_array().unwrap(); assert_eq!(m.len(), 3); assert_eq!(m[2]["value"], "old-model"); assert_eq!(m[2]["on"], true); assert_eq!(m[0]["on"], false);
    assert!(p["sections"][1]["choices"].as_array().unwrap().iter().any(|c| c["value"] == "high" && c["on"] == true));
    assert!(p["sections"][3]["choices"].as_array().unwrap().iter().any(|c| c["value"] == "auto" && c["on"] == true));
    let p = super::ext::picker_sections(&models, "codex", "gpt", "", "");
    assert_eq!(p["sections"][0]["choices"][1]["ok"], false); assert_eq!(p["sections"][0]["choices"][1]["why"], "its CLI is not installed on this machine");
    assert!(p["sections"][3]["choices"].as_array().unwrap().iter().any(|c| c["value"] == "full-access" && c["on"] == true), "a thread with no mode set runs with full access");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_a_quote_shows_its_real_buy_now_link_and_a_plain_thread_has_no_order() {
    let (hub, port) = up("order").await;
    crate::settings::order::test_link("q_data", "http://127.0.0.1:3871/q/q_data?t=tok");
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"q:q_data","role":"assistant","text":"**Your quote: $27.20**\n\n[Buy now · $27.20](order:q_data)","at":1700000040})).await.unwrap();
    let mut ws = open(port, "&enc=json").await; let hello = next(&mut ws).await;
    assert!(hello["features"].as_array().unwrap().iter().any(|x| x == "order"));
    let r = ask(&mut ws, 1, "thread.entries", json!({"thread":"t2"})).await;
    let q = r["result"]["entries"].as_array().unwrap().iter().find(|e| e["id"] == "q:q_data").cloned().unwrap_or_else(|| panic!("{r}"));
    assert!(q["text"].as_str().unwrap().contains("](http://127.0.0.1:3871/q/q_data?t=tok)"), "the phone gets the link it can open: {q}");
    let r = ask(&mut ws, 2, "thread.order", json!({"thread":"t1"})).await; assert_eq!(r["result"]["order"], Value::Null, "{r}");
    let r = ask(&mut ws, 3, "thread.order", json!({})).await; assert!(r["error"].is_string() || r["result"].is_null(), "a thread is needed: {r}");
}
/// #1305: a phone reads a thread's review bar and presses its button through `thread.review`, as the desktop's bar does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_the_review_bar_reads_and_switches_review_mode() {
    let (hub, port) = up_with("review", "{\"$\":\"SettingSet\",\"key\":\"review.ro.t1\",\"value\":\"1\",\"at\":1700000050}\n").await; let _ = &hub;
    let mut ws = open(port, "&enc=json").await; let hello = next(&mut ws).await;
    assert!(hello["features"].as_array().unwrap().iter().any(|x| x == "reviewmode"));
    let r = ask(&mut ws, 1, "thread.review", json!({"thread":"t1"})).await;
    assert_eq!((r["result"]["review"]["on"].as_bool(), r["result"]["review"]["button"].as_str(), r["result"]["review"]["value"].as_bool()), (Some(true), Some("Allow edits"), Some(false)), "{r}");
    assert!(r["result"]["review"]["text"].as_str().unwrap().starts_with("Read-only: this request looked like a review"));
    let r = ask(&mut ws, 2, "thread.review", json!({"thread":"t1","on":false})).await;
    assert_eq!((r["result"]["review"]["on"].as_bool(), r["result"]["review"]["button"].as_str(), r["result"]["review"]["value"].as_bool()), (Some(false), Some("Read-only again"), Some(true)), "the press, then the bar as it is now: {r}");
    let r = ask(&mut ws, 3, "thread.review", json!({"thread":"t1","on":true})).await; assert_eq!(r["result"]["review"]["button"], "Allow edits", "{r}");
    let r = ask(&mut ws, 4, "thread.review", json!({"thread":"t2"})).await; assert_eq!(r["result"]["review"], Value::Null, "no review: no bar: {r}");
    let r = ask(&mut ws, 5, "thread.review", json!({})).await; assert!(r["error"].is_string() || r["result"].is_null(), "a thread is needed: {r}");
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
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_the_hubs_note_to_the_agent_is_marked_agent_only_on_a_page_and_live() {
    let (hub, port) = up("agentonly").await;
    crate::settings::order::test_link("q_live", "http://127.0.0.1:3871/q/q_live?t=tok");
    let note = "[Backplane] The quote is posted in this thread. {\"status\":\"ready\",\"total\":27.2}";
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"n1","role":"system","text":note,"at":1700000041})).await.unwrap();
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"n2","role":"system","text":"[Backplane] Watched work \"build\" ended: exit 0","at":1700000042})).await.unwrap();
    // a secret saved (/secret): the agent is told its name; the person posted nothing, so no client shows it as theirs
    let told = format!("{}{}", crate::settings::secret::handle("gh", true), crate::present::thread::SAVED_NOTE);
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"n4","role":"user","text":told,"at":1700000042})).await.unwrap();
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"n5","role":"user","text":"{\"secret\":\"gh\"} is what I typed","at":1700000042})).await.unwrap();
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let r = ask(&mut ws, 1, "thread.entries", json!({"thread":"t2"})).await; let es = r["result"]["entries"].as_array().unwrap().clone();
    let by = |id: &str| es.iter().find(|e| e["id"] == id).cloned().unwrap_or_else(|| panic!("{id}: {r}"));
    assert_eq!(by("n1")["agentOnly"], true, "the quote note is the agent's"); assert!(by("n2").get("agentOnly").is_none(), "other notes are the person's too"); assert_eq!(by("n4")["agentOnly"], true, "the saved secret's note is the agent's"); assert!(by("n5").get("agentOnly").is_none(), "the person's own words stay");
    // live: a quote and its note posted while the thread is open
    let sub = ask(&mut ws, 2, "subscribe", json!({"topic":"thread","thread":"t2"})).await["result"]["sub"].as_u64().unwrap();
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"q:q_live","role":"assistant","text":"**Your quote: $27.20**\n\n[Buy now · $27.20](order:q_live)","at":1700000043})).await.unwrap();
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"n3","role":"system","text":note,"at":1700000044})).await.unwrap();
    let (mut quote, mut live_note) = (Value::Null, Value::Null);
    for _ in 0..20 { let v = next(&mut ws).await; if v["k"] == "entry" && v["sub"] == sub { match v["entry"]["id"].as_str() { Some("q:q_live") => quote = v["entry"].clone(), Some("n3") => live_note = v["entry"].clone(), _ => {} } } if !quote.is_null() && !live_note.is_null() { break } }
    assert!(quote["text"].as_str().unwrap_or("").contains("](http://127.0.0.1:3871/q/q_live?t=tok)"), "a live quote has the link to open too: {quote}");
    assert_eq!(live_note["agentOnly"], true, "{live_note}");
}
// docs/PHONE-DATA.md, "Handoffs": the agent reads the handoff message, the phone gets its card; the summary the popup rows carry is the model's
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_a_handoff_is_a_card_on_a_page_and_live_and_its_message_is_the_agents() {
    let (hub, port) = up("handoff").await;
    let card = crate::commands::handoff::card("t1", "First", "check DRC", "Routing the rail.", &[json!({"kind":"thread","label":"First","url":"backplane://thread/t1","thread":"t1"}), json!({"kind":"board","label":"a.kicad_pcb","path":"a.kicad_pcb","url":"a.kicad_pcb","thread":"t1"})]);
    let text = crate::commands::handoff::agent_text(&card);
    hub.commit_many(&[json!({"$":"MessagePosted","thread":"t2","msg":"h1","role":"user","text":text,"at":1700000041}), crate::commands::handoff::card_event("t2", "k1", 1700000041, &card)]).await.unwrap();
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let r = ask(&mut ws, 1, "thread.entries", json!({"thread":"t2"})).await; let es = r["result"]["entries"].as_array().unwrap().clone();
    assert_eq!(es.iter().find(|e| e["id"] == "h1").unwrap()["agentOnly"], true, "the handoff message is the agent's");
    let c = es.iter().find(|e| e["kind"] == "handoff").unwrap_or_else(|| panic!("{r}"));
    assert_eq!((c["id"].as_str(), c["text"].as_str(), c["handoff"]["from"].as_str(), c["handoff"]["title"].as_str(), c["handoff"]["note"].as_str()), (Some("k1"), Some("Routing the rail."), Some("t1"), Some("First"), Some("check DRC")), "{c}");
    assert_eq!((c["handoff"]["refs"][0]["url"].as_str(), c["handoff"]["refs"][1]["kind"].as_str(), c["handoff"]["refs"][1]["thread"].as_str()), (Some("backplane://thread/t1"), Some("board"), Some("t1")));
    // live
    let sub = ask(&mut ws, 2, "subscribe", json!({"topic":"thread","thread":"t2"})).await["result"]["sub"].as_u64().unwrap();
    hub.commit(&crate::commands::handoff::card_event("t2", "k2", 1700000050, &card)).await.unwrap();
    let mut live = Value::Null; for _ in 0..20 { let v = next(&mut ws).await; if v["k"] == "entry" && v["sub"] == sub && v["entry"]["id"] == "k2" { live = v["entry"].clone(); break } }
    assert_eq!((live["kind"].as_str(), live["handoff"]["summary"].as_str()), (Some("handoff"), Some("Routing the rail.")), "{live}");
    // a link to the message the card names: its thread, and the message
    let r = ask(&mut ws, 3, "link.resolve", json!({"url":"backplane://thread/t1#m1"})).await; assert_eq!((r["result"]["kind"].as_str(), r["result"]["thread"].as_str(), r["result"]["msg"].as_str()), (Some("thread"), Some("t1"), Some("m1")), "{r}");
    let target = ask(&mut ws, 6, "link.resolve", json!({"url":"backplane://thread/t1?ask=q1&sub=c9#m1"})).await;
    assert_eq!(target["result"], r["result"]);
    // the popup rows say what the writing model made of a thread, else its project
    let r = ask(&mut ws, 4, "mentions.list", json!({"q":"fir","kind":">"})).await; assert_eq!(r["result"]["items"][0]["detail"], "alpha", "{r}");
    hub.commit(&json!({"$":"SettingSet","key":"summary.t1","value":"Routing the rail; DRC left.","at":1700000060})).await.unwrap();
    let r = ask(&mut ws, 5, "mentions.list", json!({"q":"fir","kind":">"})).await; assert_eq!(r["result"]["items"][0]["detail"], "Routing the rail; DRC left.", "{r}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_viewer_git_takes_commit_push_and_pr_only() {
    // the Diff header's two actions from a phone; Revert and anything else is refused before git is asked, and a browser may not ask at all
    let (_hub, port) = up("vgit").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    for a in ["revert", "", "init", "push"] { let r = ask(&mut ws, 1, "viewer.git", json!({"thread":"t2","action":a})).await; assert_eq!(r["ok"], false, "{a}: {r}"); }
    assert_eq!(ask(&mut ws, 2, "viewer.git", json!({"thread":"nope","action":"commit_push"})).await["ok"], false, "unknown thread");
    assert!(matches!(super::webpolicy::policy("viewer.git", &json!({"thread":"t2","action":"commit_push"})), super::webpolicy::Policy::Denied));
}
#[test] fn data_a_project_whose_folder_is_gone_says_so() {
    let d = crate::plat::tmp::dir("data-gone");
    assert!(!super::folder_gone(&d.to_string_lossy()), "a folder that is there");
    assert!(super::folder_gone(&d.join("moved-away").to_string_lossy()), "a folder that is not");
    assert!(!super::folder_gone(""), "no root: nothing to say");
}
#[test] fn data_a_threads_context_is_a_percent_when_its_window_is_known() {
    let row = |u: &str| { let mut r = json!({}); super::with_ctx(&mut r, u); r };
    assert_eq!(row("62000/200000")["ctxPct"], 31); assert_eq!(row("250000/200000")["ctxPct"], 100, "never past full");
    for u in ["", "62000/0", "0/200000", "x/y", "62000"] { assert!(row(u).get("ctxPct").is_none(), "{u}") }
}
#[test] fn data_a_messages_attached_files_are_listed() {
    // a file (not a picture) sent with a message: its line is not shown, so the entry lists it for the phone's chip, by its own name
    let t = "read this\n\n[attachment: /h/attachments/t1/k9f-data sheet.pdf]\n[attachment: /h/attachments/t1/k1-x.png]\n[attachment: /p/notes.csv]\n[attachment: /h/attachments/t1/v2-demo.mp4]";
    assert_eq!(super::attached_files(t), vec![json!({"name":"data sheet.pdf","path":"/h/attachments/t1/k9f-data sheet.pdf"}), json!({"name":"notes.csv","path":"/p/notes.csv"}), json!({"name":"demo.mp4","path":"/h/attachments/t1/v2-demo.mp4"})]);
    assert!(super::attached_files("hi\n\n[attachment: /a/x.jpg]").is_empty(), "pictures come as attachments");
    assert!(super::attached_files("no lines here").is_empty());
    let win = r"  [attachment: C:\private\attachments\t1\k9f-rev-b.pdf]  ";
    assert_eq!(super::attached_files(win)[0]["name"], "rev-b.pdf");
    assert_eq!(shown_text(win), "");
    assert_eq!(shown_text(t), "read this");
    assert!(super::mime_ok("video/mp4") && super::mime_ok("video/quicktime") && super::mime_ok("video/webm") && super::mime_ok("video/x-m4v"));
    assert_eq!((super::mime_of("clip.mp4"), super::mime_of("clip.MOV"), super::mime_of("clip.webm"), super::mime_of("clip.m4v")), ("video/mp4", "video/quicktime", "video/webm", "video/x-m4v"));
}
#[test] fn data_a_messages_attachment_lines_are_not_shown() {
    assert_eq!(shown_text("hi\n\n[attachment: /a/x.png]\n[attachment: /a/y.jpg]"), "hi");
    assert_eq!(shown_text("hi\n\n[Attached image: /a/x.png]"), "hi", "a message from before the change still hides its paths");
    assert_eq!(shown_text("[attachment: /a/x.png]"), "", "a picture alone has no words");
    assert_eq!(shown_text("see [attachment: x] inline"), "see [attachment: x] inline", "only whole lines are attachment lines");
}

/// Settings > Updates on a phone: the status itself, the words included, not the reply wrapped around it (the Pixel showed "Backplane" and nothing else).
#[tokio::test] async fn update_status_is_the_status_itself() {
    let (h, port) = up("update").await; crate::update::svc::install(&h); tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let r = ask(&mut ws, 1, "update.status", json!({})).await; let u = &r["result"];
    assert!(u["current"].as_str().map_or(false, |c| !c.is_empty()), "{r}"); assert!(u["line"].as_str().map_or(false, |l| !l.is_empty()) && u["canCheck"].is_boolean(), "{r}");
    assert!(u.get("t").is_none() && u.get("result").is_none(), "not a reply inside a reply: {r}");
}

#[test] fn data_settled_is_the_desktops_shelf_with_the_time_it_was_settled() {
    use crate::state::{Override, Thread};
    let mk = |o: Override, set: u64, unset: u64, pinned: bool, archived: bool| { let mut t = Thread::blank(); t.deleted = false; t.archived = archived; t.override_ = o; t.settled_at = set; t.unsettled_at = unset; t.pinned = pinned; t };
    // settled by the clock or the person: on the shelf, with its time in ms (event times are seconds or ms)
    assert_eq!(shelf_flags(&mk(Override::None, 1_700_000_000, 0, false, false)), (false, true, 1_700_000_000_000));
    assert_eq!(shelf_flags(&mk(Override::ForcedSettled, 1_700_000_000_000, 0, false, false)), (false, true, 1_700_000_000_000));
    // woken by a message or unsettled by hand: off the shelf, no time
    assert_eq!(shelf_flags(&mk(Override::None, 10, 20, false, false)), (false, false, 0));
    assert_eq!(shelf_flags(&mk(Override::ForcedActive, 30, 20, false, false)), (false, false, 0), "an unsettle by hand outlasts the old settle time");
    // pinned stays pinned (not settled) unless settled by hand; archived is on no shelf the phone lists
    assert_eq!(shelf_flags(&mk(Override::None, 30, 20, true, false)).1, false);
    assert_eq!(shelf_flags(&mk(Override::ForcedSettled, 30, 20, true, false)).1, true);
    assert_eq!(shelf_flags(&mk(Override::ForcedSettled, 30, 20, false, true)).1, false);
}

struct FakeStar(std::sync::Mutex<Vec<Value>>);
impl RpcHandler for FakeStar {
    fn methods(&self) -> &'static [&'static str] { &["star.offer", "star.nudge"] }
    fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if m == "star.offer" { return vec![json!({"t":"reply","id":id,"ok":true,"result":{"offer":{"token":"m5","text":"Like Backplane? Give us a star on GitHub!","url":"https://github.com/BackplaneWorks/Backplane","label":"Star on GitHub"}}})] }
            self.0.lock().unwrap().push(p.clone()); vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}
#[tokio::test] async fn a_phone_reads_the_star_offer_decides_it_and_hears_it_hidden() {
    // feature "star": star.offer on (re)connect, star.nudge passes token and action through, and the hub's star frames (shown / hidden) reach the phone
    let (hub, port) = up("star").await; let seen = Arc::new(FakeStar(Default::default())); hub.register_rpc(seen.clone());
    let mut ws = open(port, "&enc=json").await; let hello = next(&mut ws).await;
    assert!(hello["features"].as_array().unwrap().contains(&json!("star")));
    let r = ask(&mut ws, 1, "star.offer", json!({})).await; assert_eq!(r["result"]["offer"]["token"], "m5", "{r}"); assert_eq!(r["result"]["offer"]["text"], "Like Backplane? Give us a star on GitHub!");
    let r = ask(&mut ws, 2, "star.nudge", json!({"token":"m5","action":"dismiss"})).await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!(*seen.0.lock().unwrap(), vec![json!({"token":"m5","action":"dismiss"})]);
    hub.push_all(&json!({"t":"star","offer":null}));
    loop { let v = next(&mut ws).await; if v["t"] == "star" { assert_eq!(v["offer"], Value::Null); break } }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_link_resolve_says_what_a_link_opens_or_why_not() {
    let root = crate::plat::tmp::dir("links");
    std::fs::create_dir_all(root.join("src")).unwrap(); std::fs::write(root.join("src/x.rs"), "one\ntwo\n").unwrap();
    std::fs::create_dir_all(root.join("boards")).unwrap(); std::fs::write(root.join("boards/a.kicad_sch"), "(kicad_sch)").unwrap();
    let sch = format!("file://{}/boards/a.kicad_sch", root.to_string_lossy());
    let more = format!("{{\"$\":\"ProjectCreated\",\"id\":\"p9\",\"title\":\"links\",\"root\":{},\"at\":1700000100}}\n{{\"$\":\"ThreadCreated\",\"id\":\"t9\",\"project\":\"p9\",\"title\":\"Nine\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000101}}\n", serde_json::Value::from(root.to_string_lossy()));   // JSON-quoted: a Windows path has backslashes
    let (_h, port) = up_with("links", &more).await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let mut n = 0u64;
    let mut r = |u: &str, t: &str| { n += 1; json!({"id":n,"m":"link.resolve","p":{"url":u,"thread":t}}) };
    let cases: Vec<(Value, Value)> = vec![
        (r("backplane://thread/t1", ""), json!({"kind":"thread","thread":"t1"})),
        (r("backplane://thread/t404", ""), json!({"kind":"none"})),
        (r("backplane://thread/L~t9", ""), json!({"kind":"none"})),
        (r("backplane://project/p1", ""), json!({"kind":"project","project":"p1"})),
        (r("backplane://project/p404", ""), json!({"kind":"none"})),
        (r("backplane://conv/room%3Anone", ""), json!({"kind":"none"})),
        (r("backplane://person", ""), json!({"kind":"none"})),
        (r("src/x.rs:2", "t9"), json!({"kind":"file","thread":"t9","path":"src/x.rs","line":2})),
        (r("src/y.rs:2", "t9"), json!({"kind":"none"})),
        (r("../etc/passwd", "t9"), json!({"kind":"none"})),
        (r("src/x.rs", ""), json!({"kind":"none"})),
        // a design file of another project (a file:// address, the thread given is another's): that project's thread, the path from its root
        (r(&sch, "t1"), json!({"kind":"file","thread":"t9","path":"boards/a.kicad_sch","line":0})),
        (r(&sch, ""), json!({"kind":"file","thread":"t9","path":"boards/a.kicad_sch"})),
    ];
    for (m, want) in cases {
        let id = m["id"].as_u64().unwrap(); ws.send(Message::Text(m.to_string().into())).await.unwrap();
        let v = loop { let v = next(&mut ws).await; if v["t"] == "reply" && v["id"] == id { break v } };
        let got = &v["result"]; assert_eq!(got["kind"], want["kind"], "{m}: {v}");
        for k in ["thread", "project", "path", "line"] { if want.get(k).is_some() { assert_eq!(got[k], want[k], "{m}"); } }
        if want["kind"] == "none" { assert!(!got["note"].as_str().unwrap_or("").is_empty(), "a refusal says why: {m}") }
    }
    let _ = std::fs::remove_dir_all(&root);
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
async fn data_viewer_uses_the_threads_latest_saved_board() {
    let repo = crate::plat::tmp::dir("viewer-active-board");
    let root = repo.join("PCB").join("Design");
    let alt = "boards/alternate/alternate.kicad_pcb";
    std::fs::create_dir_all(root.join("boards/alternate")).unwrap();
    for file in ["controller.kicad_pcb", "controller.kicad_pro", alt, "boards/alternate/alternate.kicad_pro"] {
        std::fs::write(root.join(file), "").unwrap();
    }
    let more = [
        json!({"$":"ProjectCreated","id":"p-view","title":"Design","root":root,"at":1700000100}),
        json!({"$":"ThreadProjectSet","id":"t1","project":"p-view","at":1700000101}),
        json!({"$":"ThreadProjectSet","id":"t2","project":"p-view","at":1700000102}),
    ].map(|event| format!("{event}\n")).concat();
    let (hub, port) = up_with("active-board", &more).await;
    let mut ws = open(port, "&enc=json").await;
    let _ = next(&mut ws).await;
    let query = |thread| json!({"thread":thread});
    let step = |id, before, when, files: &[&str]| json!({"$":"ActivityLogged","thread":"t1","act":format!("step:{id}"),
        "tone":"step","kind":"kicad","at":1700000110,"summary":json!({"c":id,"p":before,"t":repo.to_path_buf(),"f":files,"w":when}).to_string()});
    hub.commit(&step("base", "", "start", &["A\tPCB/Design/controller.kicad_pcb", "A\tPCB/Design/boards/alternate/alternate.kicad_pcb"])).await.unwrap();
    assert_eq!(ask(&mut ws, 1, "viewer.files", query("t1")).await["result"]["activeBoard"], "");
    hub.commit(&step("edit", "base", "", &["M\tPCB/Design/boards/alternate/alternate.kicad_pcb"])).await.unwrap();
    hub.commit(&step("next-turn", "edit", "start", &["M\tPCB/Design/controller.kicad_pcb"])).await.unwrap();
    let shown = ask(&mut ws, 2, "viewer.files", query("t1")).await;
    assert_eq!(shown["result"]["activeBoard"], alt, "{shown}");
    assert_eq!(shown["result"]["boards"][0]["value"], "controller.kicad_pcb", "the project default remains available");
    assert_eq!(ask(&mut ws, 3, "viewer.files", query("t2")).await["result"]["activeBoard"], "");
    // multi-board step is ambiguous, so previous single-board change stays active
    hub.commit(&step("both", "next-turn", "", &["M\tPCB/Design/controller.kicad_pcb", "M\tPCB/Design/boards/alternate/alternate.kicad_pcb"])).await.unwrap();
    assert_eq!(ask(&mut ws, 4, "viewer.files", query("t1")).await["result"]["activeBoard"], alt);
    // schematic-only step on controller resolves to controller
    hub.commit(&step("edit-default-sch", "both", "", &["M\tPCB/Design/controller.kicad_sch"])).await.unwrap();
    assert_eq!(ask(&mut ws, 5, "viewer.files", query("t1")).await["result"]["activeBoard"], "controller.kicad_pcb");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_the_queue_and_buy_it_answer_for_a_thread() {
    let (_hub, port) = up("queuebuy").await;
    let mut ws = open(port, "&enc=json").await; let hello = next(&mut ws).await;
    for f in ["queue", "buy", "status", "orderCancel"] { assert!(hello["features"].as_array().unwrap().iter().any(|x| x == f), "{f}") }
    let r = ask(&mut ws, 1, "thread.queue", json!({"thread":"t1"})).await; assert_eq!(r["result"]["rows"], json!([]), "nothing waits: {r}");
    let r = ask(&mut ws, 2, "thread.queue", json!({})).await; assert_eq!(r["ok"], false, "a thread is needed: {r}");
    let r = ask(&mut ws, 3, "queue.act", json!({"thread":"t1","action":"q-fly","value":"m1"})).await; assert!(r["error"].as_str().unwrap_or("").starts_with("action:"), "{r}");
    let r = ask(&mut ws, 4, "queue.act", json!({"thread":"t1","action":"q-up","value":"m1"})).await; assert_eq!(r["ok"], false, "q-up needs a place: {r}");
    let r = ask(&mut ws, 5, "thread.buy", json!({"thread":"t1"})).await; assert_eq!(r["result"]["buy"], Value::Null, "no KiCad project, nothing to buy: {r}");
    let r = ask(&mut ws, 6, "order.buy", json!({})).await; assert_eq!(r["ok"], false, "{r}");
    let r = ask(&mut ws, 601, "order.cancel", json!({})).await; assert_eq!(r["ok"], false, "order.cancel requires thread: {r}");
    let r = ask(&mut ws, 602, "order.cancel", json!({"thread":"t1"})).await; assert_eq!(r["ok"], false, "non-buy thread has no order to cancel: {r}");
    assert_eq!(super::webpolicy::policy("order.cancel", &json!({"thread":"t1"})), super::webpolicy::Policy::Denied);
    // a project's page asks by project: the same answer, here nothing to buy
    let r = ask(&mut ws, 8, "thread.buy", json!({"project":"p1"})).await; assert_eq!((r["ok"].as_bool(), &r["result"]["buy"]), (Some(true), &Value::Null), "{r}");
    // the phones' project page card: the goal and the boards by name (none here), never an error for a project with no design yet
    let r = ask(&mut ws, 9, "project.card", json!({"project":"p1"})).await; assert_eq!((r["ok"].as_bool(), &r["result"]["boards"]), (Some(true), &json!([])), "{r}");
    let r = ask(&mut ws, 10, "project.card", json!({})).await; assert_eq!(r["ok"], false, "{r}");
    assert_eq!(super::ext::project_card(&json!({"goal":"A gimbal node","board_files":["Nodes/A/A.kicad_pcb","B.kicad_pcb"]})), json!({"goal":"A gimbal node","boards":["A","B"]}));
    assert_eq!(super::ext::project_card(&json!({"goal":"A gimbal node","board_files":["B.kicad_pcb"],"lead_days":9,"estimate_warnings":"thin board"})), json!({"goal":"A gimbal node","boards":["B"],"lead_days":9,"estimate_warnings":"thin board"}));
    // the browser's project home: the project's own page, never an error for one with no design yet; a project is needed, and one that exists
    let r = ask(&mut ws, 11, "project.home", json!({"project":"p1"})).await;
    assert_eq!((r["ok"].as_bool(), &r["result"]["project"], &r["result"]["boards"], &r["result"]["parts"], &r["result"]["leadDays"]), (Some(true), &json!("p1"), &json!([]), &json!([]), &json!(0)), "{r}");
    assert!(r["result"]["root"].is_string() && r["result"]["intent"].is_string() && r["result"]["warnings"].is_array(), "{r}");
    let r = ask(&mut ws, 12, "project.home", json!({})).await; assert_eq!(r["ok"], false, "{r}");
    let r = ask(&mut ws, 13, "project.home", json!({"project":"no-such"})).await; assert_eq!(r["ok"], false, "{r}");
    let snap = json!({"root":"/home/user/lamp","intent":"# Goal\n\nfrom the snapshot\n","artifacts":[
        {"kind":"board","path":"/home/user/lamp/boards/led/led.kicad_pcb"},{"kind":"intent","path":"/home/user/lamp/.backplane/intent.md"},
        {"kind":"mech","path":"/home/user/lamp/mech/shade.step","size":10},{"kind":"mech","path":"/home/user/lamp/mech/lamp.step","size":90}]});
    let card = json!({"intent":"# Goal\n\nA lamp.\n","parts":[{"name":"LED board","kind":"pcb","path":"boards/led/led.fab.json","qty":5}],
        "board_files":["boards/led/led.kicad_pcb","boards/psu/psu.kicad_pcb"],"lead_days":9,"estimate_warnings":"thin board; fragile"});
    assert_eq!(super::ext::project_home("p1", &snap, &card), json!({"project":"p1","root":"/home/user/lamp","intent":"# Goal\n\nA lamp.\n",
        "parts":[{"name":"LED board","kind":"pcb","path":"boards/led/led.fab.json"}],"boards":["boards/led/led.kicad_pcb","boards/psu/psu.kicad_pcb"],
        "mech":[{"path":"mech/lamp.step","name":"lamp.step","size":90},{"path":"mech/shade.step","name":"shade.step","size":10}],"leadDays":9,"warnings":["thin board","fragile"]}));
    // the card had no intent of its own: the snapshot's is shown; no estimate: no lead time and no warnings
    let bare = super::ext::project_home("p1", &snap, &json!({}));
    assert_eq!((&bare["intent"], &bare["leadDays"], &bare["warnings"], &bare["parts"]), (&json!("# Goal\n\nfrom the snapshot\n"), &json!(0), &json!([]), &json!([])));
    let r = ask(&mut ws, 7, "threads.list", json!({"project":"p1"})).await;
    assert!(r["result"]["threads"].as_array().unwrap().iter().all(|t| t["status"].is_string()), "every thread says its dot's word: {r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_a_bot_is_deleted_only_on_its_own_hub() {
    let (_hub, port) = up("botdel").await;
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    // Delete bot: a linked machine's bot is deleted there, and a bot is named
    let r = ask(&mut ws, 1, "bot.delete", json!({"bot":"L~b1"})).await; assert_eq!(r["ok"], false, "{r}");
    let r = ask(&mut ws, 2, "bot.delete", json!({})).await; assert_eq!(r["ok"], false, "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_the_files_approval_of_a_buy_says_send_or_not_now_as_the_desktop() {
    let (_hub, port) = up_with("quoteask", "{\"$\":\"AskOpened\",\"id\":\"q2\",\"thread\":\"t2\",\"kind\":\"approval\",\"tool\":\"order_quote\",\"detail\":\"Send 11 files from mfg/x to Backplane's quote service\",\"options\":\"\",\"at\":1700000041}\n").await;
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let r = ask(&mut ws, 1, "thread.entries", json!({"thread":"t2"})).await;
    let a = r["result"]["entries"].as_array().unwrap().iter().find(|e| e["kind"] == "ask").cloned().unwrap_or_else(|| panic!("{r}"));
    assert_eq!(a["ask"]["options"], json!([{"id":"accept","label":"Send"},{"id":"decline","label":"Not now"}]), "{a}");
    assert!(a["ask"]["question"].as_str().unwrap().starts_with("Send these files for a quote?\n"), "{a}");
    let r = ask(&mut ws, 2, "thread.entries", json!({"thread":"t1"})).await;
    let a = r["result"]["entries"].as_array().unwrap().iter().find(|e| e["kind"] == "ask").cloned().unwrap();
    assert_eq!(a["ask"]["options"][0]["label"], "Allow", "any other approval keeps Allow: {a}");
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
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_improvements_lists_the_projects_and_remembers_the_choice() {
    let roots = crate::plat::tmp::dir("improve-roots"); let (a, b) = (roots.join("alpha"), roots.join("beta"));
    for d in [&a, &b] { std::fs::create_dir_all(d).unwrap(); } // only a project whose folder is there is offered
    let more = format!("{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"alpha\",\"root\":{},\"at\":1700000100}}\n{{\"$\":\"ProjectCreated\",\"id\":\"p2\",\"title\":\"beta\",\"root\":{},\"at\":1700000101}}\n", serde_json::Value::from(a.to_string_lossy()), serde_json::Value::from(b.to_string_lossy()));
    let (h, port) = up_with("improve", &more).await; h.register_rpc(Arc::new(crate::settings::improvements::ImprovementsRpc)); let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let r = ask(&mut ws, 1, "improvements.projects", json!({})).await; let ids: Vec<&str> = r["result"]["projects"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(r["result"]["project"], "", "nothing chosen yet: {r}"); assert!(ids.contains(&"p1") && ids.contains(&"p2"), "{ids:?}");
    let r = ask(&mut ws, 2, "improvements.project", json!({"project":"p2"})).await; assert_eq!(r["ok"], true, "{r}");
    let r = ask(&mut ws, 3, "improvements.projects", json!({})).await; assert_eq!((r["result"]["project"].as_str(), r["result"]["projects"][0]["id"].as_str()), (Some("p2"), Some("p2")), "the last choice, first");
    let r = ask(&mut ws, 4, "improvements.project", json!({"project":"nope"})).await; assert_eq!(r["ok"], false, "no such project");
}
/// Bot.private (Nov 10: Bub's chat on the phone showed a launched thread's whole report): what the hub hands a bot is not the person's chat
#[test] fn a_bots_conversation_hides_what_the_hub_hands_the_bot() {
    use crate::agents::{launch, tasks, work};
    let hide = |id: &str, role: &str, text: &str| crate::present::thread::bot_private(id, role, text);
    // reports and notes to the bot
    assert!(hide("t:t9:lr-r1", "user", &launch::note("t9", "Always-on hub", "completed", "Bub: **Prep** done")), "a launched thread's report");
    assert!(hide("t:t9:lr-r2", "user", &launch::note("t9", "Always-on hub", "failed", "")), "a failed one");
    assert!(hide("t:t9:td-k1", "system", &tasks::note("k1", "claude", "opus", "completed", "done it")), "a delegated task's result");
    assert!(hide("w1", "system", &work::text("build", "exit 0", "")), "watched work");
    assert!(hide("m1", "user", crate::settings::driver::SIGNIN_TEXT), "a provider handover");
    assert!(hide("m2", "user", crate::settings::driver::RESUME_TEXT), "a limit reset");
    assert!(hide("m3", "user", crate::agents::ACCOUNT_RETRY_TEXT), "an account retry");
    assert!(hide("x1", "user", "[mail c1 · email from Ann]\nCurrent actionable input: x1\nhello"), "mailroom input");
    assert!(hide("x2", "system", "[mailroom escalation from c1] look at this"), "an escalation");
    assert!(hide("told:m9", "user", "[Backplane] Your private mailroom just told the person this in your conversation (key k)."), "the mailroom's told note");
    assert!(hide("t:t3:abc", "user", "[message from t3] the board is routed"), "a message from another thread");
    assert!(hide("r1", "user", "[routine: daily] summarise"), "a routine's prompt");
    assert!(hide("h1", "user", "[webhook: ring] note"), "a webhook");
    assert!(hide("c1", "user", "Backplane restarted while you were working. Continue where you left off."), "the restart carry");
    assert!(hide("s1", "system", "anything the hub says"), "any system note");
    // what the person needs
    assert!(!hide("t:t9:lr-r3", "user", &launch::ask_note("t9", "Always-on hub", "question (AskUserQuestion): which box?")), "a launched thread that waits on the person");
    assert!(!hide("m10", "user", "move the hub to the Boat"), "the person's own words");
    assert!(!hide("m11", "user", "[message from person@phone] hi"), "the person from another device");
    assert!(!hide("m12", "user", "[message from ann@far] hi"), "a peer");
    assert!(!hide("m13", "user", "[message from ann in #ops] hi"), "a room");
    assert!(!hide("a1", "assistant", "[Backplane] anything"), "the bot's own reply");
    // only in a bot's conversation
    let report = launch::note("t9", "x", "completed", "done");
    assert!(crate::present::thread::hidden(true, "t:t9:lr-r1", "user", &report) && !crate::present::thread::hidden(false, "t:t9:lr-r1", "user", &report));
    assert!(crate::present::thread::hidden(false, "h", "user", &format!("{}\"First\" (t1).", crate::present::thread::HANDOFF_HEAD)), "agent_only stays everywhere");
}

/// Nov 11: the person's Reply to one of Bub's messages. A phone gets what they wrote as the text and what it answers as `replyTo`
/// (docs/PHONE-DATA.md, Entry), never the raw `<in_reply_to>` block.
#[test]
fn a_reply_reaches_a_phone_as_its_body_and_reply_to() {
    let text = crate::bots::reply::wrap("msg_A:0:aa", "All done:\n- **KiStack PR #14 is merged**", "make KiCad faster");
    let row = |text: &str| crate::model::Row { seq: 1, ord: 1, id: "c-1".into(), thread: "t1".into(), src: String::new(), kind: "msg", role: "user".into(), akind: String::new(), text: text.into(), at: 1 };
    let e = row_entry_hid(&row(&text), false, &HashSet::new()).unwrap();
    assert_eq!((e["kind"].as_str(), e["text"].as_str()), (Some("user"), Some("make KiCad faster")));
    assert_eq!(e["replyTo"], json!({"id": "msg_A:0:aa", "quote": "All done:"}));
    let plain = row_entry_hid(&row("just a message"), false, &HashSet::new()).unwrap();
    assert!(plain.get("replyTo").is_none() && plain["text"] == "just a message");
}
#[test] fn phones_get_the_management_panels_and_checks_info() {
    use super::phone_info;
    for k in ["hub.offer", "provider.notice", "mgmt.state.abc", "mgmt.bom.abc", "mgmt.life.abc", "mgmt.fab.abc", "kicad.checks.abc"] { assert!(phone_info(k), "{k}") }
    for k in ["editor.kicad.abc", "kicad.progress.abc", "browser.tabs.x", "terms"] { assert!(!phone_info(k), "{k}") }
    assert!(super::FEATURES.contains(&"mgmt"));
    assert!(super::FEATURES.contains(&"noProvider"));
    // a set_info frame as the hub pushes it: the phone's keys kept, the rest left out
    let f = super::phone_info_frame(&json!({"t":"info","info":{"mgmt.bom.d1":"{}","provider.notice":"{\"head\":\"x\"}","editor.kicad.d1":"x"}})).unwrap();
    assert_eq!(f, json!({"t":"info","info":{"mgmt.bom.d1":"{}","provider.notice":"{\"head\":\"x\"}"}}));
    assert!(super::phone_info_frame(&json!({"t":"info","info":{"terms":"[]"}})).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_reply_images_are_listed_and_read_back() {
    use base64::Engine;
    let (hub, port) = up("replyimg").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let src = crate::plat::tmp::canonical("replyimg-src");
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 4, 0, 0, 0, 4, 8, 6, 0, 0, 0]; png.extend([0u8; 16]);
    std::fs::write(src.join("hs_top.png"), &png).unwrap(); let p = src.join("hs_top.png").to_string_lossy().into_owned();
    let other = src.join("other.png"); std::fs::write(&other, &png).unwrap();
    // a path on its own line, as the agents write them
    hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"r1","role":"assistant","text":format!("The heatsink is on the board now.\n{p}\nThe model is a simplified one."),"at":1700000050})).await.unwrap();
    let en = ask(&mut ws, 1, "thread.entries", json!({"thread":"t2"})).await;
    let r = en["result"]["entries"].as_array().unwrap().iter().find(|x| x["id"] == "r1").unwrap().clone();
    assert_eq!(r["images"], json!([p]), "{r}");
    let g = ask(&mut ws, 2, "message.image", json!({"entry":"r1","path":p})).await;
    assert_eq!(g["result"]["mime"], "image/png", "{g}");
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(g["result"]["data"].as_str().unwrap()).unwrap(), png);
    // only what the message named, only in its spelling; a user's message grants nothing
    assert_eq!(ask(&mut ws, 3, "message.image", json!({"entry":"r1","path":other.to_string_lossy()})).await["ok"], false);
    assert_eq!(ask(&mut ws, 4, "message.image", json!({"entry":"nope","path":p})).await["ok"], false);
    assert_eq!(ask(&mut ws, 5, "message.image", json!({"entry":"r1","path":"/etc/passwd"})).await["ok"], false);
    // a reply with no image has no list
    let plain = en["result"]["entries"].as_array().unwrap().iter().find(|x| x["kind"] == "assistant" && x["id"] != "r1").cloned();
    if let Some(x) = plain { assert!(x.get("images").is_none(), "{x}") }
}
/// Copyable (md/copy.rs): a phone draws its own Markdown, so a reply and a notice carry what of them is to copy as `copy: [{text, cmd}]`, and nothing
/// when there is none (the JSON stays as it was).
#[test]
fn a_reply_and_a_notice_carry_their_code_to_copy() {
    let row = |role: &str, text: &str| crate::model::Row { seq: 1, ord: 1, id: "a-1".into(), thread: "t1".into(), src: String::new(), kind: "msg", role: role.into(), akind: String::new(), text: text.into(), at: 1 };
    let e = row_entry_hid(&row("assistant", "Run `sudo apt-get install -y x`:\n```bash\nmake\nmake install\n```\nthen see `foo()`."), false, &HashSet::new()).unwrap();
    assert_eq!(e["copy"], json!([{"text":"sudo apt-get install -y x","cmd":true},{"text":"make\nmake install","cmd":true}]));
    assert!(row_entry_hid(&row("assistant", "no code"), false, &HashSet::new()).unwrap().get("copy").is_none());
    assert!(row_entry_hid(&row("user", "`git status`"), false, &HashSet::new()).unwrap().get("copy").is_none(), "the person's own words get none");
    let n = act_entry("t1", "x1", "warn", "error", "the build failed: run `scripts/land.sh --dry` in `native/host`", 1).unwrap();
    assert_eq!(n["kind"], "note"); assert_eq!(n["copy"], json!([{"text":"scripts/land.sh --dry","cmd":true},{"text":"native/host","cmd":false}]));
    assert!(act_entry("t1", "x2", "warn", "error", "plain words", 1).unwrap().get("copy").is_none());
    assert!(super::FEATURES.contains(&"copy") && super::FEATURES.contains(&"termChat"));
}
// #1325: a thought reaches the phone as a note that folds (its whole text, `folds`); any other note does not
#[test] fn a_thought_note_folds_on_the_phone() {
    let n = act_entry("t1", "th1", "thinking", "thinking", "First the vias.\nThen the planes.", 1).unwrap();
    assert_eq!((n["kind"].as_str(), n["tone"].as_str(), n["text"].as_str(), n["folds"].as_bool()), (Some("note"), Some("thinking"), Some("First the vias.\nThen the planes."), Some(true)), "{n}");
    assert!(act_entry("t1", "x1", "info", "result", "done", 1).unwrap().get("folds").is_none());
}

#[tokio::test]
async fn viewer_rail_returns_hub_rail_for_local_and_far_threads() {
    use crate::present::rail::{rail, RailInput};
    let (hub, port) = up("viewer-rail").await;
    // Set up a rootless local thread and a shown mirror (L) plus an unshown mirror (H).
    hub.commit(&json!({"$":"ProjectCreated","id":"p_noroot","title":"empty","root":"","at":1700000040})).await.unwrap();
    hub.commit(&json!({"$":"ThreadCreated","id":"t_noroot","project":"p_noroot","title":"Rootless","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000041})).await.unwrap();
    hub.mirrors().set_names(Arc::new(|| vec![("L".to_string(), "desktop".to_string())]));
    hub.mirrors().fold("L", &[
        json!({"$":"ProjectCreated","id":"L~p1","title":"Board","root":"/far/board","at":1}),
        json!({"$":"ThreadCreated","id":"L~t1","project":"L~p1","title":"far one","at":10}),
        json!({"$":"ThreadCreated","id":"L~del","project":"L~p1","title":"far gone","at":11}),
        json!({"$":"ThreadDeleted","id":"L~del","at":12}),
        json!({"$":"ProjectCreated","id":"L~p2","title":"NoRoot","root":"","at":1}),
        json!({"$":"ThreadCreated","id":"L~noroot","project":"L~p2","title":"far rootless","at":13}),
    ]);
    hub.mirrors().fold("H", &[
        json!({"$":"ProjectCreated","id":"H~p1","title":"Hidden","root":"/hidden/board","at":1}),
        json!({"$":"ThreadCreated","id":"H~t1","project":"H~p1","title":"hidden one","at":10}),
    ]);

    let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await;
    assert!(hello["features"].as_array().unwrap().iter().any(|f| f == "rail"));
    assert!(hello["features"].as_array().unwrap().iter().any(|f| f == "rail.project"), "a client asks viewer.rail for a project only of a hub that says so");

    // Local thread: exact match against the shared rail builder for the thread's design root
    let root = crate::files::kicad::canonical::design_root("/tmp/alpha");
    let src = crate::present::viewer::rail_sources(&root);
    let r = ask(&mut ws, 1, "viewer.rail", json!({"thread":"t1","page":"files"})).await;
    assert_eq!(r["ok"], true);
    assert_eq!(r["result"]["mode"], "viewer");
    let expected_local = serde_json::to_value(rail(RailInput {
        board: src.board, schematic: src.schematic, mech: src.mech, gerbers: src.gerbers,
        simulation: false, altium: src.altium, page: "files", diff: false, no_project: false, ..Default::default()
    })).unwrap();
    assert_eq!(r["result"]["rail"], expected_local);
    assert_eq!(r["result"]["has"], json!({"board": src.board, "schematic": src.schematic, "mech": src.mech, "gerbers": src.gerbers}));
    assert!(!r["result"]["rail"].as_array().unwrap().iter().any(|x| x["id"] == "simulation"));
    // Even when page=="gerbers" with no Gerber set, `has.gerbers` stays false so phones reconcile away from a removed source
    let rg = ask(&mut ws, 4, "viewer.rail", json!({"thread":"t1","page":"gerbers"})).await;
    assert_eq!(rg["ok"], true);
    assert_eq!(rg["result"]["has"]["gerbers"], src.gerbers);

    // diff=true lights the diff entry regardless of page
    let rd = ask(&mut ws, 2, "viewer.rail", json!({"thread":"t1","page":"files","diff":true})).await;
    assert_eq!(rd["ok"], true);
    let expected_diff = serde_json::to_value(rail(RailInput {
        board: src.board, schematic: src.schematic, mech: src.mech, gerbers: src.gerbers,
        simulation: false, altium: src.altium, page: "files", diff: true, no_project: false, ..Default::default()
    })).unwrap();
    assert_eq!(rd["result"]["rail"], expected_diff);

    // Known linked thread on a shown mirror with a folder: exact match against optimistic far rail
    let rf = ask(&mut ws, 3, "viewer.rail", json!({"thread":"L~t1","page":"board"})).await;
    assert_eq!(rf["ok"], true);
    assert_eq!(rf["result"]["mode"], "viewer");
    let expected_far = serde_json::to_value(rail(RailInput {
        board: true, schematic: true, mech: true, gerbers: false,
        simulation: false, altium: false, page: "board", diff: false, no_project: false, ..Default::default()
    })).unwrap();
    assert_eq!(rf["result"]["rail"], expected_far);
    assert_eq!(rf["result"]["has"], json!({"board": true, "schematic": true, "mech": true, "gerbers": false}));

    // A room's page has no thread: the hub's list folds every entry but the terminal, for every client alike
    let rr = ask(&mut ws, 5, "viewer.rail", json!({"room":"r1"})).await;
    assert_eq!((rr["ok"].clone(), rr["result"]["mode"].clone()), (json!(true), json!("room")), "{rr}");
    let drawn: Vec<&str> = rr["result"]["rail"].as_array().unwrap().iter().filter(|r| r["fold"] != true).map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(drawn, ["terminal"]);
    assert!(rr["result"]["rail"].as_array().unwrap().iter().filter(|r| r["id"] != "terminal").all(|r| r["state"] == "disabled" && r["why"] == "Open a thread to use this"));

    // A project's page: the list of the project's thread that carries its panes (`host`), which every thread-keyed call takes as it is
    let rp = ask(&mut ws, 30, "viewer.rail", json!({"project":"p1","page":"files"})).await;
    assert_eq!((rp["ok"].clone(), rp["result"]["mode"].clone()), (json!(true), json!("project")), "{rp}");
    let host = rp["result"]["host"].as_str().unwrap().to_string();
    assert!(!host.is_empty(), "{rp}");
    let same = ask(&mut ws, 31, "viewer.rail", json!({"thread":host,"page":"files"})).await;
    assert_eq!((&rp["result"]["rail"], &rp["result"]["has"]), (&same["result"]["rail"], &same["result"]["has"]), "one source: the host's own list");
    assert!(rp["result"]["rail"].as_array().unwrap().iter().all(|r| r["why"] != "Open a thread to use this"), "never the room's fold");
    // `prefer` holds the host while it is one of the project's; a thread of another project is not taken
    assert_eq!(ask(&mut ws, 32, "viewer.rail", json!({"project":"p1","prefer":"t1"})).await["result"]["host"], "t1");
    assert_eq!(ask(&mut ws, 33, "viewer.rail", json!({"project":"p1","prefer":"t_noroot"})).await["result"]["host"], json!(host));
    // a project with no thread: its own folder's list, nothing folded for want of a thread, carried by the folder's standing name until `ensure` makes the one thread
    let dir = crate::plat::tmp::dir("data-viewer-rail-proj");
    hub.commit(&json!({"$":"ProjectCreated","id":"p_new","title":"fresh","root":dir.to_string_lossy(),"at":1700000050})).await.unwrap();
    let r0 = ask(&mut ws, 34, "viewer.rail", json!({"project":"p_new","page":"files"})).await;
    assert_eq!((r0["result"]["mode"].clone(), r0["result"]["host"].clone()), (json!("project"), json!("project-home-p_new")), "{r0}");
    let drawn: Vec<&str> = r0["result"]["rail"].as_array().unwrap().iter().filter(|r| r["fold"] != true && r["group"] != "layout").map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(drawn, ["files", "diff", "browser", "terminal"], "a folder with no design is a code project's rail");
    let made = ask(&mut ws, 35, "viewer.rail", json!({"project":"p_new","ensure":true})).await;
    let first = made["result"]["host"].as_str().unwrap().to_string();
    assert!(!first.is_empty(), "{made}");
    assert_eq!(ask(&mut ws, 36, "viewer.rail", json!({"project":"p_new","ensure":true})).await["result"]["host"], json!(first), "one thread, however often it is asked");
    assert_eq!(hub.model().await.threads.iter().filter(|(_, t)| t.project == "p_new").count(), 1);
    for (i, pr) in ["nope", "L~p1", crate::sidebar::CHATS].iter().enumerate() {
        assert_eq!(ask(&mut ws, 40 + i as u64, "viewer.rail", json!({"project":pr})).await["ok"], false, "{pr}");
    }

    // Refused cases: unknown/deleted/unshown/rootless linked threads, unknown local, rootless local
    for (i, th) in ["L~nope", "L~del", "L~noroot", "H~t1", "nope", "t_noroot"].iter().enumerate() {
        let bad = ask(&mut ws, 10 + i as u64, "viewer.rail", json!({"thread":th,"page":"board"})).await;
        assert_eq!(bad["ok"], false, "expected refusal for thread {th}, got {bad}");
    }
    drop(hub);
}

#[tokio::test]
async fn viewer_gerbers_files_and_watch() {
    struct WatchSpy(Arc<Mutex<Vec<Value>>>);
    impl RpcHandler for WatchSpy {
        fn methods(&self) -> &'static [&'static str] { &["kicad.watch", "boards.list"] }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
            if m == "boards.list" {
                return Box::pin(async move { vec![json!({"t":"reply","id":id,"ok":true,"result":{"board_default":"","board_list":[]}})] });
            }
            self.0.lock().unwrap().push(p.clone());
            let key = format!("0|{}|{}", s(p, "root"), s(p, "path"));
            Box::pin(async move { vec![json!({"t":"reply","id":id,"ok":true,"result":{"keys":[key]}})] })
        }
    }

    let base = crate::plat::tmp::dir("viewer-gerbers");
    let proj = base.join("proj");
    let outside = base.join("outside");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("ext-F_Cu.gbr"), "G04 ext*\nM02*\n").unwrap();
    let root = proj.to_string_lossy().into_owned();
    let more = format!(
        "{}\n{}\n",
        json!({"$":"ProjectCreated","id":"pg","title":"gerb","root":root,"at":1700000040}),
        json!({"$":"ThreadCreated","id":"tg","project":"pg","title":"Gerb","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000041}),
    );
    let (hub, port) = up_with("viewer-gerbers", &more).await;
    hub.mirrors().set_names(Arc::new(|| vec![("L".to_string(), "desktop".to_string())]));
    hub.mirrors().fold("L", &[
        json!({"$":"ProjectCreated","id":"L~p1","title":"Far","root":root,"at":1}),
        json!({"$":"ThreadCreated","id":"L~t1","project":"L~p1","title":"far one","at":10}),
    ]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    hub.register_rpc(Arc::new(WatchSpy(seen.clone())));

    let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await;
    assert!(hello["features"].as_array().unwrap().iter().any(|f| f == "gerbers"));

    // Without Gerbers: viewer.files reports hasGerbers=false, viewer.watch kind="gerbers" errors and enqueues no watch
    let f0 = ask(&mut ws, 1, "viewer.files", json!({"thread":"tg"})).await;
    assert_eq!(f0["ok"], true);
    assert_eq!(f0["result"]["hasGerbers"], false);
    let w0 = ask(&mut ws, 2, "viewer.watch", json!({"thread":"tg","kind":"gerbers"})).await;
    assert_eq!(w0["ok"], false);
    assert_eq!(w0["error"], "no Gerbers in this project");
    assert!(seen.lock().unwrap().is_empty(), "rejected watch must enqueue nothing");

    // Linked set directory outside root is ignored (hasGerbers=false, watch refused, no watch enqueued)
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, proj.join("gerbers")).unwrap();
        let fl = ask(&mut ws, 3, "viewer.files", json!({"thread":"tg"})).await;
        assert_eq!(fl["result"]["hasGerbers"], false);
        let wl = ask(&mut ws, 4, "viewer.watch", json!({"thread":"tg","kind":"gerbers"})).await;
        assert_eq!(wl["ok"], false);
        assert_eq!(wl["error"], "no Gerbers in this project");
        assert!(seen.lock().unwrap().is_empty());
        std::fs::remove_file(proj.join("gerbers")).unwrap();
    }

    // With in-root Gerbers under gerbers/ (and an outside-linked member skipped): hasGerbers=true, watch resolves default_set
    let gdir = proj.join("gerbers");
    std::fs::create_dir_all(&gdir).unwrap();
    std::fs::write(gdir.join("board-F_Cu.gbr"), "G04 test*\nM02*\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("ext-F_Cu.gbr"), gdir.join("leak-B_Cu.gbr")).unwrap();
    let f1 = ask(&mut ws, 5, "viewer.files", json!({"thread":"tg"})).await;
    assert_eq!(f1["ok"], true);
    assert_eq!(f1["result"]["hasGerbers"], true);

    let w1 = ask(&mut ws, 6, "viewer.watch", json!({"thread":"tg","kind":"gerbers"})).await;
    assert_eq!(w1["ok"], true, "{w1}");
    let expected_set = gdir.to_string_lossy().into_owned();
    let calls = seen.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["kind"], "board");
    assert_eq!(calls[0]["path"], expected_set);
    assert!(calls[0].get("force").is_none(), "normal watch omits force");

    // Retry with force:true forwards force=true to kicad.watch
    let w_force = ask(&mut ws, 11, "viewer.watch", json!({"thread":"tg","kind":"board","force":true})).await;
    assert_eq!(w_force["ok"], true, "{w_force}");
    assert_eq!(seen.lock().unwrap().last().unwrap()["force"], true);

    // Explicit path (even inside project or outside) is refused for kind="gerbers" and enqueues no watch
    let w_exp = ask(&mut ws, 7, "viewer.watch", json!({"thread":"tg","kind":"gerbers","path":"board.kicad_pcb"})).await;
    assert_eq!(w_exp["ok"], false);
    let w_bad = ask(&mut ws, 8, "viewer.watch", json!({"thread":"tg","kind":"gerbers","path":"/etc/passwd"})).await;
    assert_eq!(w_bad["ok"], false);

    // Far thread: viewer.files reports hasGerbers=false, viewer.watch refused before any local fs access
    let ff = ask(&mut ws, 9, "viewer.files", json!({"thread":"L~t1"})).await;
    assert_eq!(ff["ok"], true, "{ff}");
    assert_eq!(ff["result"]["hasGerbers"], false);
    let wf = ask(&mut ws, 10, "viewer.watch", json!({"thread":"L~t1","kind":"gerbers"})).await;
    assert_eq!(wf["ok"], false);
    assert_eq!(wf["error"], "Gerbers of a project on another machine are not shown yet");
    assert_eq!(seen.lock().unwrap().len(), 2, "rejected requests must enqueue no extra kicad.watch");
    drop(hub);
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
async fn viewer_follow_and_hello_theme_on_data1() {
    let more = format!(
        "{}\n{}\n{}\n",
        json!({"$":"SettingSet","key":"ui.theme","value":"light","at":1700000040}),
        json!({"$":"SettingSet","key":"ui.lang","value":"en","at":1700000041}),
        json!({"$":"TurnChanged","thread":"t1","state":"running","at":1700000042}),
    );
    let (hub, port) = up_with("viewer-follow-unans", &more).await;
    let (mut ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?data=1&enc=json&token=tok")).await.unwrap();
    let hello: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(hello["theme"], "light");
    assert_eq!(hello["locale"], "en");
    let feats: Vec<&str> = hello["features"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(feats.contains(&"follow"), "missing feature follow"); assert!(!feats.contains(&"unanswered"), "the hasn't-answered notice is gone");

    ws.send(Message::Text(json!({"id":1,"m":"thread.entries","p":{"thread":"t1"}}).to_string().into())).await.unwrap();
    let en: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(en["ok"], true);
    assert!(en["result"].get("unanswered").is_none(), "no hasn't-answered notice");

    ws.send(Message::Text(json!({"id":2,"m":"viewer.follow","p":{"thread":"t1","action":"on"}}).to_string().into())).await.unwrap();
    let f1: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!((f1["ok"].clone(), f1["result"]["on"].clone(), f1["result"]["paused"].clone()), (json!(true), json!(true), json!(false)));
    ws.send(Message::Text(json!({"id":3,"m":"viewer.follow","p":{"thread":"t1","action":"pause"}}).to_string().into())).await.unwrap();
    let f2: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(f2["result"]["paused"], json!(true));
    ws.send(Message::Text(json!({"id":4,"m":"viewer.follow","p":{"thread":"t1","action":"bogus"}}).to_string().into())).await.unwrap();
    let f3: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(f3["ok"], false);
    drop(hub);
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
    let srv = tokio::spawn(async move { socket_with_reg(h2, server_io, true, Principal::Browser { device_id: dev2 }, "bp.ts.net".into(), Some(r2), None).await });
    let (mut ws, _) = tokio_tungstenite::client_async("ws://bp.ts.net/ws?data=1&enc=json", client_io).await.unwrap();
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

#[tokio::test]
async fn socket_with_browser_closes_immediately_on_web_enabled_setting_set() {
    let (hub, _port) = up_with("socket-with-disable", "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1700000040}\n").await;
    let (reg, _routes) = crate::net::start::open(&hub.hub.cfg.home, "127.0.0.1", 0).unwrap();
    let (req_json, poll_cookie) = reg.browser_request("person@example.com", "Disable Browser").unwrap();
    assert!(reg.browser_decide(req_json["id"].as_str().unwrap(), true));
    let session_cookie = reg.browser_wait("person@example.com", &poll_cookie).await.unwrap().unwrap();
    let device_id = reg.browser_verify("person@example.com", &session_cookie, None, false).unwrap();

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let h2 = hub.hub.clone();
    let srv = tokio::spawn(async move { socket_with(h2, server_io, true, Principal::Browser { device_id }, "bp.ts.net".into()).await });
    let (mut ws, _) = tokio_tungstenite::client_async("ws://bp.ts.net/ws?data=1&enc=json", client_io).await.unwrap();
    let _hello: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();

    // Turning web.enabled off via SettingSet must close the browser socket immediately (< 1s, not waiting for 15s heartbeat)
    hub.hub.commit(&json!({"$":"SettingSet","key":"web.enabled","value":"0","at":1700000050})).await.unwrap();
    let next = tokio::time::timeout(Duration::from_secs(1), ws.next()).await.unwrap();
    assert!(matches!(next, None | Some(Ok(Message::Close(_))) | Some(Err(_))), "expected immediate close on web.enabled=0, got {next:?}");
    let _ = tokio::time::timeout(Duration::from_secs(1), srv).await.unwrap();
}

#[tokio::test]
async fn socket_with_browser_drops_in_flight_handle_reply_when_disabled_mid_call() {
    struct HeldRpc { started: Arc<tokio::sync::Notify>, release: Arc<tokio::sync::Notify> }
    impl RpcHandler for HeldRpc {
        fn methods(&self) -> &'static [&'static str] { &["thread.quota"] }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> {
            let (started, release, id) = (self.started.clone(), self.release.clone(), id.clone());
            Box::pin(async move {
                started.notify_one();
                release.notified().await;
                vec![json!({"t":"reply","id":id,"ok":true,"result":{"secret":"must-not-escape"}})]
            })
        }
    }

    let (hub, _port) = up_with("socket-with-held", "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1700000040}\n").await;
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    hub.hub.register_rpc(Arc::new(HeldRpc { started: started.clone(), release: release.clone() }));
    let (reg, _routes) = crate::net::start::open(&hub.hub.cfg.home, "127.0.0.1", 0).unwrap();
    let (req_json, poll_cookie) = reg.browser_request("person@example.com", "Held Browser").unwrap();
    assert!(reg.browser_decide(req_json["id"].as_str().unwrap(), true));
    let session_cookie = reg.browser_wait("person@example.com", &poll_cookie).await.unwrap().unwrap();
    let device_id = reg.browser_verify("person@example.com", &session_cookie, None, false).unwrap();

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let h2 = hub.hub.clone();
    let srv = tokio::spawn(async move { socket_with(h2, server_io, true, Principal::Browser { device_id }, "bp.ts.net".into()).await });
    let (mut ws, _) = tokio_tungstenite::client_async("ws://bp.ts.net/ws?data=1&enc=json", client_io).await.unwrap();
    let _hello: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();

    ws.send(Message::Text(json!({"id":1,"m":"thread.quota","p":{"thread":"t1","action":"x"}}).to_string().into())).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), started.notified()).await.unwrap();
    // Disable web access while handle() is mid-flight, then release the handler
    hub.hub.commit(&json!({"$":"SettingSet","key":"web.enabled","value":"0","at":1700000051})).await.unwrap();
    release.notify_one();
    let next = tokio::time::timeout(Duration::from_secs(1), ws.next()).await.unwrap();
    assert!(matches!(next, None | Some(Ok(Message::Close(_))) | Some(Err(_))), "in-flight reply must not be sent after disable, got {next:?}");
    let _ = tokio::time::timeout(Duration::from_secs(1), srv).await.unwrap();
}

#[tokio::test]
async fn viewer_rail_omits_split_for_browser_only() {
    let base = crate::plat::tmp::dir("rail-principal-split");
    let proj = base.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let root = proj.to_string_lossy().into_owned();
    let more = format!(
        "{}\n{}\n{}\n",
        json!({"$":"SettingSet","key":"web.enabled","value":"1","at":1700000040}),
        json!({"$":"ProjectCreated","id":"pr","title":"rail","root":root,"at":1700000041}),
        json!({"$":"ThreadCreated","id":"tr","project":"pr","title":"Rail","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000042}),
    );
    let (hub, port) = up_with("rail-principal-split", &more).await;
    // Native/phone principal keeps `split` in viewer.rail.
    let mut native_ws = open(port, "&enc=json").await;
    let rn = ask(&mut native_ws, 1, "viewer.rail", json!({"thread":"tr","page":"board"})).await;
    assert_eq!(rn["ok"], true, "{rn}");
    assert!(rn["result"]["rail"].as_array().unwrap().iter().any(|x| x["id"] == "split"), "native/phone rail must keep split: {rn}");

    // Browser principal omits `split` in viewer.rail.
    let (reg, _routes) = crate::net::start::open(&hub.hub.cfg.home, "127.0.0.1", 0).unwrap();
    let (req_json, poll_cookie) = reg.browser_request("person@example.com", "Rail Browser").unwrap();
    assert!(reg.browser_decide(req_json["id"].as_str().unwrap(), true));
    let session_cookie = reg.browser_wait("person@example.com", &poll_cookie).await.unwrap().unwrap();
    let device_id = reg.browser_verify("person@example.com", &session_cookie, None, false).unwrap();

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let h2 = hub.hub.clone();
    let srv = tokio::spawn(async move { socket_with(h2, server_io, true, Principal::Browser { device_id }, "bp.ts.net".into()).await });
    let (mut bws, _) = tokio_tungstenite::client_async("ws://bp.ts.net/ws?data=1&enc=json", client_io).await.unwrap();
    let _hello: Value = serde_json::from_str(&bws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    bws.send(Message::Text(json!({"id":2,"m":"viewer.rail","p":{"thread":"tr","page":"board"}}).to_string().into())).await.unwrap();
    let rb: Value = serde_json::from_str(&tokio::time::timeout(Duration::from_secs(2), bws.next()).await.unwrap().unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(rb["ok"], true, "{rb}");
    assert!(!rb["result"]["rail"].as_array().unwrap().iter().any(|x| x["id"] == "split"), "browser rail must omit split: {rb}");
    assert!(rb["result"]["rail"].as_array().unwrap().iter().any(|x| x["id"] == "board"), "browser rail keeps other entries: {rb}");
    drop(bws);
    let _ = tokio::time::timeout(Duration::from_secs(1), srv).await;
    drop(hub);
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn viewer_layout_over_a_socket_is_per_device_pushed_and_refuses_in_code_key_message() {
    let dir = crate::plat::tmp::dir("data-layout-socket");
    let root = dir.to_string_lossy().into_owned();
    std::fs::write(dir.join("unit.kicad_pcb"), "(kicad_pcb)").unwrap();
    std::fs::write(dir.join("unit.kicad_sch"), "(kicad_sch)").unwrap();
    std::fs::create_dir_all(dir.join("mfg/rev1")).unwrap();
    std::fs::write(dir.join("mfg/rev1/unit-F_Cu.gbr"), "%FSLAX46Y46*%M02*").unwrap();
    let more = format!("{}\n{}\n{}\n", json!({"$":"ProjectCreated","id":"pl","title":"L","root":root,"at":1700000050}), json!({"$":"ThreadCreated","id":"tl","project":"pl","title":"Layout","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000051}), json!({"$":"ThreadCreated","id":"tl2","project":"pl","title":"Second","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000052}));
    let (hub, port) = up_with("layout", &more).await;
    // the REAL watch handler: the subscription table it keeps per connection is what the assertions read
    let plots = crate::files::kicad::watch::Plots::new(&hub.hub.cfg.home);
    hub.register_rpc(Arc::new(crate::files::kicad::watch::KicadRpc(plots.clone())));
    let held = |plots: &Arc<crate::files::kicad::watch::Plots>| -> std::collections::BTreeMap<u64, Vec<String>> { (1..2_000_000u64).filter_map(|c| { let mut k = plots.watched_keys(c); k.sort(); (!k.is_empty()).then_some((c, k)) }).collect() };
    let _policies = crate::statehost::start_unshared(hub.hub.clone()); // this test's hub only: it must not claim the process-wide `policies()` for every other test
    for _ in 0..60 { if crate::statehost::booted(&hub.hub) && crate::statehost::with_state_of(&hub.hub, |st| st.threads.contains_key("tl")).unwrap_or(false) { break } tokio::time::sleep(Duration::from_millis(50)).await }
    let mut a = open(port, "&enc=json").await;
    let hello = next(&mut a).await;
    assert!(hello["features"].as_array().unwrap().iter().any(|f| f == "layout"));
    let mut b = open(port, "&enc=json").await; let _ = next(&mut b).await;
    // a phone-sized and a desktop-sized connection of one device read their own fit of the same layout
    let r = ask(&mut a, 1, "viewer.layout", json!({"thread":"tl","bounds":[390,844],"page":"board"})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!((r["result"]["mode"].as_str(), r["result"]["tiles"].as_array().unwrap().len()), (Some("stack"), 1));
    assert_eq!(ask(&mut b, 1, "viewer.layout", json!({"thread":"tl","bounds":[1400,900],"page":"board"})).await["result"]["mode"], "full");
    let r = ask(&mut a, 2, "viewer.layout.act", json!({"thread":"tl","op":"add","kind":"gerbers","page":"board","bounds":[390,844]})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!((r["result"]["tiles"].as_array().unwrap().len(), r["result"]["rev"].as_u64()), (2, Some(2)));
    assert!(r["result"].to_string().find(&root).is_none(), "no project folder in a reply: {r}");
    // the device's other connection is told, with no polling; it asks again and sees the same tree in its own fit
    let push = next(&mut b).await;
    assert_eq!(push, json!({"t":"layout","thread":"tl","rev":2}));
    let again = ask(&mut b, 2, "viewer.layout", json!({"thread":"tl","bounds":[1400,900]})).await;
    assert_eq!((again["result"]["rev"].as_u64(), again["result"]["mode"].as_str(), again["result"]["tiles"].as_array().unwrap().len()), (Some(2), Some("full"), 2));
    // a refusal is {code, key, message}; a bad bounds is refused before anything is fitted
    let e = ask(&mut a, 3, "viewer.layout.act", json!({"thread":"tl","op":"close","tile":"zz","bounds":[390,844]})).await;
    assert_eq!((e["ok"].clone(), e["error"]["code"].as_str(), e["error"]["key"].as_str()), (json!(false), Some("notFound"), Some("viewer.layout.refusal.notfound")));
    assert!(e["error"]["message"].as_str().is_some_and(|m| !m.is_empty()));
    assert_eq!(ask(&mut a, 4, "viewer.layout", json!({"thread":"tl","bounds":"wide"})).await["error"]["code"], "invalidInput");
    // a source outside the project is refused, a linked machine's thread is refused
    assert_eq!(ask(&mut a, 5, "viewer.layout.act", json!({"thread":"tl","op":"add","kind":"gerbers","source":"../x","bounds":[390,844]})).await["error"]["code"], "invalidSource");
    let far = ask(&mut a, 6, "viewer.layout", json!({"thread":"L~t1","bounds":[390,844],"page":"board"})).await;
    assert!(far["ok"] == true && far["result"]["tiles"].as_array().unwrap().len() <= 1 && far["result"]["rev"] == 1, "a linked thread shows one derived tile: {far}");
    assert_eq!(ask(&mut a, 6, "viewer.layout.act", json!({"thread":"L~t1","op":"add","kind":"mech","bounds":[390,844]})).await["error"]["code"], "linked");
    // an older phone that never asks is not affected: viewer.rail answers as it did
    assert_eq!(ask(&mut a, 7, "viewer.rail", json!({"thread":"tl","page":"board"})).await["ok"], true);
    // the layout's watch set, against the real handler: every visible plot tile at once, each tile's keys (an array per tile), no folder outside the keys
    let w = ask(&mut b, 3, "viewer.watch", json!({"thread":"tl","kind":"layout","bounds":[1400,900]})).await;
    assert_eq!(w["ok"], true, "{w}");
    assert_eq!(w["result"]["tiles"].as_object().unwrap().len(), 2, "{w}");
    assert!(w["result"]["tiles"].as_object().unwrap().values().all(|k| k.as_array().is_some_and(|a| !a.is_empty())));
    let mut other = w["result"].clone(); other.as_object_mut().unwrap().remove("tiles"); other.as_object_mut().unwrap().remove("keys");
    assert!(other.to_string().find(&root).is_none(), "no project folder in a watch reply outside its keys: {w}");
    let table = held(&plots);
    assert_eq!(table.len(), 1, "the handler holds b's set: {table:?}");
    let (cb, keys_b) = table.iter().next().map(|(c, k)| (*c, k.clone())).unwrap();
    let mut want: Vec<String> = w["result"]["keys"].as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_string()).collect(); want.sort();
    assert_eq!(keys_b, want);
    // a watch-only caller is told of the layout's changes too, and so is the sender
    let r = ask(&mut a, 20, "viewer.layout.act", json!({"thread":"tl","op":"add","kind":"files","page":"board","bounds":[390,844]})).await;
    assert_eq!(r["ok"], true, "{r}");
    // (the real handler streams plot frames to b meanwhile: skip them)
    let push = loop { let f = next(&mut b).await; if f["t"] == "layout" { break f } };
    assert_eq!(push["t"], "layout", "{push}");
    // a phone stack with Files focused: the visible set is EMPTY and the hub's handler is told (it stops what it was streaming for that connection)
    let tiles = r["result"]["tiles"].as_array().unwrap().clone();
    let files = tiles.iter().find(|t| t["kind"] == "files").unwrap()["id"].as_str().unwrap().to_string();
    let board = tiles.iter().find(|t| t["kind"] == "board").unwrap()["id"].as_str().unwrap().to_string();
    // the new tile (Files) is the focused one: the phone stack's visible set is empty already
    let w = ask(&mut a, 21, "viewer.watch", json!({"thread":"tl","kind":"layout","bounds":[390,844]})).await;
    assert_eq!((w["result"]["tiles"].clone(), w["result"]["keys"].clone()), (json!({}), json!([])), "{w}");
    assert_eq!(ask(&mut a, 31, "viewer.layout.act", json!({"thread":"tl","op":"focus","tile":board,"bounds":[390,844]})).await["result"]["watch"]["tiles"].as_object().unwrap().len(), 1);
    let ca = *held(&plots).keys().find(|c| **c != cb).expect("a's own set");
    let r = ask(&mut a, 22, "viewer.layout.act", json!({"thread":"tl","op":"focus","tile":files,"bounds":[390,844]})).await;
    assert_eq!(r["result"]["watch"]["tiles"], json!({}), "{r}");
    assert_eq!(r["result"]["watch"]["keys"], json!([]));
    assert!(plots.watched_keys(ca).is_empty(), "the empty set was sent: the hub no longer streams the Board to this connection");
    // focus the Board again: the set comes back with the reply; b's set is untouched throughout
    let r = ask(&mut a, 23, "viewer.layout.act", json!({"thread":"tl","op":"focus","tile":board,"bounds":[390,844]})).await;
    assert_eq!(r["result"]["watch"]["tiles"].as_object().unwrap().len(), 1, "{r}");
    assert_eq!(plots.watched_keys(ca).len(), 1);
    assert_eq!(held(&plots).get(&cb), Some(&keys_b));
    // a change on ANOTHER thread does not replace the watch this connection holds for `tl`
    let r = ask(&mut a, 24, "viewer.layout.act", json!({"thread":"tl2","op":"add","kind":"gerbers","page":"board","bounds":[390,844]})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["result"].get("watch").is_none(), "{r}");
    assert_eq!(plots.watched_keys(ca).len(), 1);
    // an invalid ordinary watch changes nothing: the connection still holds its set (the next valid one still lets it go)
    assert_eq!(ask(&mut a, 25, "viewer.watch", json!({"thread":"tl","kind":"board","path":"../x"})).await["ok"], false);
    let r = ask(&mut a, 26, "viewer.layout.act", json!({"thread":"tl","op":"focus","tile":files,"bounds":[390,844]})).await;
    assert!(r["result"].get("watch").is_some(), "{r}");
    // an ordinary watch lets the set go through `leave`, then replaces it as usual
    assert_eq!(ask(&mut a, 27, "viewer.watch", json!({"thread":"tl","kind":"board"})).await["ok"], true);
    assert_eq!(plots.watched_keys(ca).len(), 1);
    let r = ask(&mut a, 28, "viewer.layout.act", json!({"thread":"tl","op":"focus","tile":board,"bounds":[390,844]})).await;
    assert!(r["result"].get("watch").is_none(), "no set is held after the ordinary watch: {r}");
    // bounds are required, and the refusal is the catalog's
    let e = ask(&mut a, 29, "viewer.watch", json!({"thread":"tl","kind":"layout"})).await;
    assert_eq!((e["error"]["code"].as_str(), e["error"]["key"].as_str()), (Some("invalidInput"), Some("viewer.layout.refusal.invalidinput")));
    // zero bounds are clamped (to 100), not refused
    assert_eq!(ask(&mut a, 30, "viewer.layout", json!({"thread":"tl","bounds":[0,0]})).await["result"]["bounds"], json!([100.0, 100.0]));
    crate::files::watch_dir::forget_root(&root); // a Files tile drew the folder: leave nothing registered for another test's poll
}

#[path = "budget_tests.rs"] mod budget;

/// Pending cards survive unrelated traffic and a fresh index. Previews follow the newest message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn kept_asks_and_previews_answer_as_a_fresh_read() {
    let (h, _port) = up("keptasks").await;
    let pass = |hub: &Hub| -> HashMap<String, u64> {
        let lines = hub.store.all();
        let (mut opened, mut closed) = (vec![], HashSet::new());
        for l in lines { let e: Value = serde_json::from_str(&l).unwrap(); match s(&e, "$") { "AskOpened" => opened.push((s(&e, "id").to_string(), s(&e, "thread").to_string())), "AskClosed" => { closed.insert(s(&e, "id").to_string()); } _ => {} } }
        let mut m = HashMap::new(); for (id, th) in opened { if !closed.contains(&id) { *m.entry(th).or_insert(0) += 1 } } m
    };
    assert_eq!(open_ask_counts(&h), pass(&h)); assert_eq!(open_ask_counts(&h)["t1"], 1, "LOG's ask");
    let ask = |id: &str, th: &str| json!({"$":"AskOpened","id":id,"thread":th,"kind":"approval","tool":"Bash","detail":"x","options":"","at":1700000100});
    h.commit_many(&[ask("q2", "t2"), ask("q3", "t2"), json!({"$":"AskClosed","id":"q2","answer":"yes","at":1700000101})]).await.unwrap();
    assert_eq!(open_ask_counts(&h), pass(&h)); assert_eq!((open_ask_counts(&h)["t2"], ask_thread(&h, "q3"), ask_thread(&h, "q2")), (1, Some("t2".into()), None));
    assert_eq!(open_asks(&h, "t2").len(), 1, "the thread's own open asks, from their lines");
    // A busy unrelated thread must not evict a pending question.
    let filler: Vec<Value> = (0..ASK_SCAN).map(|i| json!({"$":"SettingSet","key":format!("k{}", i % 7),"value":format!("{i}"),"at":1700000200})).collect();
    for c in filler.chunks(500) { h.commit_many(c).await.unwrap(); assert_eq!(open_ask_counts(&h), pass(&h)); }
    assert_eq!(open_ask_total(&h), 2);
    *h.ask_index.lock().unwrap() = AskIndex::default();
    assert_eq!(open_asks_for(&h, "t2").await.len(), 1);
    assert_eq!(quick_approval(&h, "t2", "q3").as_deref(), Some("Bash: x"));
    h.commit_many(&[json!({"$":"AskClosed","id":"q3","answer":"accept","at":1700000300})]).await.unwrap();
    assert_eq!(ask_opened(&h, "q3").unwrap()["thread"], "t2");
    assert_eq!(open_ask_total(&h), 1);
    assert!(ask_thread(&h, "q3").is_none());
    h.commit_many(&[ask("q4", "t1")]).await.unwrap(); assert_eq!(open_ask_counts(&h), pass(&h)); assert_eq!(open_ask_counts(&h)["t1"], 2);
    // previews: kept while the thread has no new entry, read again once it has
    let g = h.model().await; assert_eq!(preview_of(&h, &g, "t1"), "hi, how can I help with this long reply that goes on"); assert_eq!(preview_of(&h, &g, "t2"), ""); drop(g);
    h.commit_many(&[json!({"$":"MessagePosted","thread":"t1","msg":"m9","role":"assistant","text":"a newer\nreply","at":1700000300})]).await.unwrap();
    let g = h.model().await; assert_eq!(preview_of(&h, &g, "t1"), "a newer reply");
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

/// `shell.sync` (feature `shell`): cold, every project with its threads; held and unchanged, only the hashes; a message, only its project again; a project removed, `removed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn shell_sync_sends_only_the_projects_that_changed() {
    let (h, port) = up("shellsync").await;
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let ids = |r: &Value, k: &str| -> Vec<String> { r[k].as_array().map(|a| a.iter().map(|x| x["id"].as_str().unwrap().to_string()).collect()).unwrap_or_default() };
    let cold = ask(&mut ws, 1, "shell.sync", json!({})).await; let c = cold["result"].clone(); assert_eq!(cold["ok"], true, "{cold}");
    let mut ps = ids(&c, "projects"); ps.sort(); assert_eq!(ps, ["p1", "p2"]);
    let mut ts = ids(&c, "threads"); ts.sort(); assert_eq!(ts, ["t1", "t2", "t3"], "every thread under its project");
    assert!(c["sub"].as_u64().unwrap() > 0 && c["h"]["p:p1"].is_string());
    let held = c["h"].clone();
    let warm = ask(&mut ws, 2, "shell.sync", json!({"have":held})).await; let w = &warm["result"];
    for k in ["projects", "threads", "removed", "sections"] { assert!(w.get(k).is_none(), "nothing changed: no {k}: {w}") }
    h.commit(&json!({"$":"MessagePosted","thread":"t3","msg":"m9","role":"assistant","text":"news","at":1700000100})).await.unwrap();
    let r = ask(&mut ws, 3, "shell.sync", json!({"have":held})).await; let r = &r["result"];
    assert_eq!(ids(r, "projects"), ["p2"], "only t3's project: {r}"); assert_eq!(ids(r, "threads"), ["t3"]);
    h.commit(&json!({"$":"ProjectRemoved","id":"p2","at":1700000101})).await.unwrap();
    let r = ask(&mut ws, 4, "shell.sync", json!({"have":held})).await; let r = &r["result"];
    assert_eq!(r["removed"], json!(["p2"]), "{r}"); assert!(r.get("projects").is_none(), "p1 is as held");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn threads_list_batched_matches_single_thread_json() {
    let (h, port) = up("batched-threads").await;
    h.commit(&json!({"$":"ThreadPinned","id":"t1","pinned":true,"at":1700000050})).await.unwrap();
    h.commit(&json!({"$":"ModesSet","id":"t1","runtime":"full-access","interaction":"plan","model":"claude-opus-5-5","at":1700000051})).await.unwrap();
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let listed = ask(&mut ws, 1, "threads.list", json!({})).await;
    assert_eq!(listed["ok"], true, "{listed}");
    let g = h.hub.model().await;
    let asks = open_ask_counts(&h.hub);
    for row in listed["result"]["threads"].as_array().unwrap() {
        let id = row["id"].as_str().unwrap();
        let single = thread_json(&h.hub, &g, id, &asks).unwrap();
        assert_eq!(row, &single, "batched threads.list row differs from thread_json for {id}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn shell_sync_forwards_open_section_folds() {
    let (_h, port) = up("shell-open").await;
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let r = ask(&mut ws, 1, "shell.sync", json!({"open":["sec:quiet","sec:all"]})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["result"]["h"]["@sections"].is_string(), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn shell_sync_clamps_settled_zero_to_one() {
    let extra = "{\"$\":\"ThreadSettled\",\"id\":\"t1\",\"manual\":true,\"at\":1700000100}\n{\"$\":\"ThreadSettled\",\"id\":\"t2\",\"manual\":true,\"at\":1700000200}\n";
    let (h, port) = up_with("shell-settled-zero", extra).await;
    let _policies = crate::statehost::start_unshared(h.hub.clone());
    for _ in 0..200 {
        let ready = crate::statehost::with_state_of(&h.hub, |st| {
            ["t1", "t2"].iter().all(|id| st.threads.get(*id).is_some_and(|t| shelf_flags(t).1))
        }).unwrap_or(false);
        if ready { break }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut ws = open(port, "&enc=json").await; let _ = next(&mut ws).await;
    let r = ask(&mut ws, 1, "shell.sync", json!({"settled": 0})).await;
    assert_eq!(r["ok"], true, "{r}");
    let p1_settled: Vec<_> = r["result"]["threads"].as_array().unwrap().iter()
        .filter(|t| t["project"] == "p1" && t["settled"] == true)
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(p1_settled, ["t2"], "settled: 0 must clamp to 1 newest settled thread: {r}");
}

/// The home (feature `home`): `hello.home` says where the uberbot lives as this hub sees it, and a lists subscription is told when that changes (`k:"home"`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn the_hello_says_where_the_home_is_and_a_move_of_it_is_pushed() {
    let (h, port) = up("homepush").await;
    let mut ws = open(port, "&enc=json").await; let hello = next(&mut ws).await;
    let home = &hello["home"];
    assert_eq!((home["kind"].as_str(), home["online"].as_bool(), home["queuedCount"].as_u64(), home["canMoveHere"].as_bool()), (Some("local"), Some(true), Some(0), Some(false)), "{hello}");
    let sub = ask(&mut ws, 1, "subscribe", json!({"topic":"lists"})).await["result"]["sub"].clone();
    h.commit(&json!({"$":"SettingSet","key":"home.at","value":json!({"link":"L9","name":"desktop","url":"https://desktop.example:8443","at":1}).to_string(),"at":1700000200})).await.unwrap();
    let got = loop { let v = next(&mut ws).await; if v["t"] == "d" && v["k"] == "home" { break v } };
    assert_eq!(got["sub"], sub);
    assert_eq!((got["home"]["kind"].as_str(), got["home"]["name"].as_str(), got["home"]["online"].as_bool(), got["home"]["canMoveHere"].as_bool()), (Some("peer"), Some("desktop"), Some(true), Some(true)), "{got}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn settings_accounts_link_resolves_for_phones_and_hello_carries_no_provider() {
    let (_h, port) = up("link-settings").await;
    let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await;
    assert!(hello.get("noProvider").is_some(), "hello carries noProvider field: {hello}");
    let r = ask(&mut ws, 1, "link.resolve", json!({"url":"backplane://settings/accounts","thread":""})).await;
    assert_eq!(r["result"], json!({"kind":"settings","page":"accounts"}));
}

fn probed_models(installed: &[&str]) -> Value {
    let mut about = serde_json::Map::new();
    for (agent, _) in crate::present::keys::AGENTS {
        let cli = if installed.contains(agent) { format!("/usr/bin/{agent}") } else { String::new() };
        about.insert((*agent).to_string(), json!({"cli": cli}));
    }
    json!({"probed": true, "about": about})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_hello_populates_no_provider_and_live_clears_over_socket() {
    let (h, port) = up("np-hello").await;
    let mut guard = crate::settings::provider_notice::override_for_test(&h.hub, false, probed_models(&[]));
    crate::settings::provider_notice::publish(&h.hub).await;
    let mut ws_cached = open(port, "&enc=json").await;
    let hello_cached = next(&mut ws_cached).await;
    assert!(hello_cached["noProvider"].is_null(), "cached negative probe must not populate hello.noProvider before live scan: {hello_cached}");
    drop(ws_cached);

    guard = crate::settings::provider_notice::override_for_test(&h.hub, true, probed_models(&[]));
    crate::settings::provider_notice::publish(&h.hub).await;
    let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await;
    assert_eq!(hello["noProvider"]["reason"], "none_installed", "{hello}");
    assert_eq!(hello["noProvider"]["url"], "backplane://settings/accounts");

    let _ok_guard = crate::settings::provider_notice::override_for_test(&h.hub, true, probed_models(&["claude"]));
    drop(guard);
    crate::settings::provider_notice::publish(&h.hub).await;
    let clear = loop {
        let v = next(&mut ws).await;
        if v["t"] == "info" && v["info"].get(crate::settings::provider_notice::INFO_KEY).is_some() {
            break v;
        }
    };
    assert_eq!(clear["info"][crate::settings::provider_notice::INFO_KEY], "");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_composer_btw_and_thread_create_refuse_without_side_effects_when_no_provider() {
    let (h, port) = up("np-guard").await;
    let _guard = crate::settings::provider_notice::override_for_test(&h.hub, true, probed_models(&[]));
    let mut ws = open(port, "&enc=json").await;
    let _hello = next(&mut ws).await;
    let n0 = h.hub.store.len();

    let btw = ask(&mut ws, 1, "composer.run", json!({"thread":"t1","text":"/btw why"})).await;
    assert_eq!(btw["ok"], false, "{btw}");
    assert_eq!(btw["errorCode"], crate::settings::provider_notice::SEND_GUARD_CODE);
    assert_eq!(btw["error"], crate::settings::provider_notice::SEND_GUARD_ERROR);

    let create_with_text = ask(&mut ws, 2, "thread.create", json!({"project":"p1","text":"hello world"})).await;
    assert_eq!(create_with_text["ok"], false, "{create_with_text}");
    assert_eq!(create_with_text["errorCode"], crate::settings::provider_notice::SEND_GUARD_CODE);
    assert_eq!(create_with_text["error"], crate::settings::provider_notice::SEND_GUARD_ERROR);
    assert_eq!(h.hub.store.len(), n0, "refused thread.create with initial prompt must leave zero ThreadCreated events");

    let empty_create = ask(&mut ws, 3, "thread.create", json!({"project":"p1"})).await;
    assert_eq!(empty_create["ok"], true, "opening an empty thread remains allowed so user sees proactive banner: {empty_create}");
}

#[test] fn data_user_message_carries_resolved_model_refs_only() {
    let models_json = r#"{"claude":[{"value":"opus","label":"Opus 5.5","ok":true,"why":""},{"value":"claude-fable-5-2[1m]","label":"Fable 5.2","ok":true,"why":""}],"antigravity":[{"value":"gemini-4-neon","label":"Gemini 4 Neon","ok":true,"why":""}]}"#;
    let mut en = json!({"id":"m1","kind":"user","text":"try &antigravity/gemini-4-neon, &claude/claude-fable-5-2[1m] and &provider/model","at":1});
    with_refs_with(&mut en, Some(models_json));
    assert_eq!(en["refs"], json!([
        {"word":"&antigravity/gemini-4-neon","kind":"model","id":"","label":"Gemini 4 Neon"},
        {"word":"&claude/claude-fable-5-2[1m]","kind":"model","id":"","label":"Fable 5.2"}
    ]));

    let mut none = json!({"id":"m2","kind":"user","text":"try &provider/model only","at":2});
    with_refs_with(&mut none, Some(models_json));
    assert!(none.get("refs").is_none(), "unresolved model ref must not attach refs: {none}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_models_favorite_toggles_pushes_deltas_and_enriches_picker() {
    let (_hub, port) = up("favorites").await;
    let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await;
    assert_eq!(hello["favoriteModels"], json!([]));

    let sub = ask(&mut ws, 1, "subscribe", json!({"topic":"lists"})).await;
    assert_eq!(sub["ok"], true);

    let r1 = ask(&mut ws, 2, "models.favorite", json!({"provider":"claude","model":"opus"})).await;
    assert_eq!(r1["ok"], true, "{r1}");
    assert_eq!(r1["result"], json!({"starred":true,"favorites":["claude/opus"]}));

    let push1 = loop {
        let v = next(&mut ws).await;
        if v["t"] == "d" && v["k"] == "favorites" { break v; }
    };
    assert_eq!(push1["favorites"], json!(["claude/opus"]));

    let pk = ask(&mut ws, 3, "thread.picker", json!({"thread":"t1"})).await;
    assert_eq!(pk["ok"], true, "{pk}");
    let picker = &pk["result"]["picker"];
    assert_eq!(picker["favoriteKeys"], json!(["claude/opus"]));
    assert_eq!(picker["favorites"][0]["key"], "claude/opus");
    assert_eq!(picker["favorites"][0]["provider"], "claude");
    assert_eq!(picker["favorites"][0]["model"], "opus");
    assert!(picker["agents"]["claude"]["models"].is_array());

    // A fresh connection sees persisted favoriteModels in hello
    let mut ws2 = open(port, "&enc=json").await;
    let hello2 = next(&mut ws2).await;
    assert_eq!(hello2["favoriteModels"], json!(["claude/opus"]));

    // Unstarring clears and pushes empty favorites
    let r2 = ask(&mut ws, 4, "models.favorite", json!({"provider":"claude","model":"opus","on":false})).await;
    assert_eq!(r2["result"], json!({"starred":false,"favorites":[]}));
    let push2 = loop {
        let v = next(&mut ws).await;
        if v["t"] == "d" && v["k"] == "favorites" { break v; }
    };
    assert_eq!(push2["favorites"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_link_resolve_handles_bot_thread_file_urls_and_download_fallback() {
    let base = crate::plat::tmp::canonical("link-bot-file");
    let proj_with_thread = base.join("proj-a");
    let proj_no_thread = base.join("proj-b");
    let proj_wt_only = base.join("proj-c");
    let wt_dir = proj_wt_only.join(".backplane/worktrees/w1");
    let outside = base.join("outside");
    for d in [proj_with_thread.join("docs"), proj_no_thread.join("docs"), wt_dir.clone(), outside.clone()] {
        std::fs::create_dir_all(&d).unwrap();
    }
    let pdf_a = proj_with_thread.join("docs/Parts List.pdf");
    let pdf_b = proj_no_thread.join("docs/No Thread.pdf");
    let pdf_c = proj_wt_only.join("docs/Main Only.pdf");
    std::fs::create_dir_all(proj_wt_only.join("docs")).unwrap();
    std::fs::write(&pdf_a, b"%PDF-1.4\na").unwrap();
    std::fs::write(&pdf_b, b"%PDF-1.4\nb").unwrap();
    std::fs::write(&pdf_c, b"%PDF-1.4\nc").unwrap();
    std::fs::write(proj_with_thread.join(".env"), b"SECRET=1").unwrap();
    std::fs::write(outside.join("secret.pdf"), b"%PDF-1.4\nout").unwrap();

    let more = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"pa\",\"title\":\"A\",\"root\":{},\"at\":1700000100}}\n\
         {{\"$\":\"ProjectCreated\",\"id\":\"pb\",\"title\":\"B\",\"root\":{},\"at\":1700000101}}\n\
         {{\"$\":\"ProjectCreated\",\"id\":\"pc\",\"title\":\"C\",\"root\":{},\"at\":1700000102}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"ta\",\"project\":\"pa\",\"title\":\"A1\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000110}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"tc_wt\",\"project\":\"pc\",\"title\":\"Cwt\",\"env\":\"worktree\",\"branch\":\"b\",\"worktree\":{},\"provider\":\"claude\",\"model\":\"\",\"at\":1700000111}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"bot_th\",\"project\":\"\",\"title\":\"Bot\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000112}}\n",
        json!(proj_with_thread.to_string_lossy()),
        json!(proj_no_thread.to_string_lossy()),
        json!(proj_wt_only.to_string_lossy()),
        json!(wt_dir.to_string_lossy()),
    );
    let (_h, port) = up_with("bot-file", &more).await;
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;

    let pct_path = |p: &std::path::Path| format!("file://{}", p.to_string_lossy().replace(' ', "%20"));

    // Bot thread linking to a file in a registered project with an active non-worktree thread -> kind: "file"
    let r1 = ask(&mut ws, 1, "link.resolve", json!({"url": pct_path(&pdf_a), "thread": "bot_th"})).await;
    assert_eq!(r1["result"]["kind"], "file", "{r1}");
    assert_eq!(r1["result"]["thread"], "ta", "{r1}");
    assert_eq!(r1["result"]["path"], "docs/Parts List.pdf", "{r1}");

    // Bot thread linking to a file in a registered project with NO threads -> kind: "file" via project-home-<id>
    let r2 = ask(&mut ws, 2, "link.resolve", json!({"url": pct_path(&pdf_b), "thread": "bot_th"})).await;
    assert_eq!(r2["result"]["kind"], "file", "{r2}");
    assert_eq!(r2["result"]["thread"], "project-home-pb", "{r2}");
    assert_eq!(r2["result"]["project"], "pb", "{r2}");
    assert_eq!(r2["result"]["path"], "docs/No Thread.pdf", "{r2}");

    // Project whose only thread is a worktree that doesn't contain the file -> kind: "file" via project-home-<id>
    let r3 = ask(&mut ws, 3, "link.resolve", json!({"url": pct_path(&pdf_c), "thread": "bot_th"})).await;
    assert_eq!(r3["result"]["kind"], "file", "{r3}");
    assert_eq!(r3["result"]["thread"], "project-home-pc", "{r3}");
    assert_eq!(r3["result"]["project"], "pc", "{r3}");
    assert_eq!(r3["result"]["path"], "docs/Main Only.pdf", "{r3}");

    // Security refusals: .env inside project and file outside all projects -> kind: "none"
    let r4 = ask(&mut ws, 4, "link.resolve", json!({"url": format!("file://{}/.env", proj_with_thread.to_string_lossy()), "thread": "bot_th"})).await;
    assert_eq!(r4["result"]["kind"], "none", "{r4}");
    let r5 = ask(&mut ws, 5, "link.resolve", json!({"url": format!("file://{}/secret.pdf", outside.to_string_lossy()), "thread": "bot_th"})).await;
    assert_eq!(r5["result"]["kind"], "none", "{r5}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn bot_thread_rejects_relative_paths_and_routes_absolute_to_longest_project() {
    let base = crate::plat::tmp::canonical("bot-rel-resolve");
    let bot_dir = base.join("bots/b1");
    let parent_proj = base.join("parent");
    let nested_proj = parent_proj.join("sub");
    for d in [bot_dir.join("mech"), parent_proj.join("docs"), nested_proj.join("mech")] {
        std::fs::create_dir_all(&d).unwrap();
    }
    std::fs::write(bot_dir.join("mech/case_top.stl"), b"solid").unwrap();
    let parent_guide = parent_proj.join("docs/GUIDE.md");
    let nested_stl = nested_proj.join("mech/case_top.stl");
    std::fs::write(&parent_guide, b"# Parent\n").unwrap();
    std::fs::write(&nested_stl, b"solid nested").unwrap();

    let more = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"pp\",\"title\":\"Parent\",\"root\":{},\"at\":1700000100}}\n\
         {{\"$\":\"ProjectCreated\",\"id\":\"pn\",\"title\":\"Nested\",\"root\":{},\"at\":1700000101}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"tp\",\"project\":\"pp\",\"title\":\"ParentTh\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000110}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"tn\",\"project\":\"pn\",\"title\":\"NestedTh\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000111}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"bot_th\",\"project\":\"\",\"title\":\"Bot\",\"env\":\"local\",\"branch\":\"\",\"worktree\":{},\"provider\":\"claude\",\"model\":\"\",\"at\":1700000112}}\n\
         {{\"$\":\"BotSet\",\"id\":\"b1\",\"name\":\"Bub\",\"thread\":\"bot_th\",\"look\":0,\"persona\":\"\",\"at\":1700000113}}\n",
        json!(parent_proj.to_string_lossy()),
        json!(nested_proj.to_string_lossy()),
        json!(bot_dir.to_string_lossy()),
    );
    let (_h, port) = up_with("bot-rel", &more).await;
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;

    // Relative path from bot thread with a real bot worktree containing that path must still return kind: "none"
    let r_rel = ask(&mut ws, 1, "link.resolve", json!({"url": "mech/case_top.stl", "thread": "bot_th"})).await;
    assert_eq!(r_rel["result"]["kind"], "none", "{r_rel}");

    // Absolute path resolves to the longest matching project root (nested over parent)
    let r_nested = ask(&mut ws, 2, "link.resolve", json!({"url": nested_stl.to_string_lossy(), "thread": "bot_th"})).await;
    assert_eq!(r_nested["result"]["kind"], "file", "{r_nested}");
    assert_eq!(r_nested["result"]["project"], "pn", "{r_nested}");
    assert_eq!(r_nested["result"]["thread"], "tn", "{r_nested}");
    assert_eq!(r_nested["result"]["path"], "mech/case_top.stl", "{r_nested}");

    let r_parent = ask(&mut ws, 3, "link.resolve", json!({"url": format!("file://{}", parent_guide.to_string_lossy()), "thread": "bot_th"})).await;
    assert_eq!(r_parent["result"]["kind"], "file", "{r_parent}");
    assert_eq!(r_parent["result"]["project"], "pp", "{r_parent}");
    assert_eq!(r_parent["result"]["thread"], "tp", "{r_parent}");
    assert_eq!(r_parent["result"]["path"], "docs/GUIDE.md", "{r_parent}");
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


#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn quick_chats_over_data_create_list_rail_and_move_to_project() {
    let (_h, port) = up("chats-data").await;
    let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await;
    assert!(hello["features"].as_array().unwrap().contains(&json!("chats")), "{hello}");

    // Scratch remains closed
    let sr = ask(&mut ws, 1, "thread.create", json!({"project":"scratch","text":"hi"})).await;
    assert_eq!(sr["error"], super::SCRATCH_CLOSED);

    // Quick chat creation over data/1
    let r = ask(&mut ws, 2, "thread.create", json!({"project":"chats"})).await;
    assert_eq!(r["ok"], true, "{r}");
    let cid = r["result"]["thread"]["id"].as_str().unwrap().to_string();
    assert_eq!((r["result"]["thread"]["project"].as_str(), r["result"]["thread"]["chat"].as_bool(), r["result"]["thread"]["history"].as_bool(), r["result"]["thread"]["title"].as_str()),
        (Some("chats"), Some(true), Some(false), Some("New chat")));

    // Excluded from projects.list and mentions.list(%), included in threads.list and chats.list
    let ps = ask(&mut ws, 3, "projects.list", json!({})).await;
    assert!(!ps["result"]["projects"].as_array().unwrap().iter().any(|p| p["id"] == "chats"));
    let mp = ask(&mut ws, 17, "mentions.list", json!({"kind":"%"})).await;
    assert!(!mp["result"]["items"].as_array().unwrap().iter().any(|x| x["id"] == "chats"));
    let mt = ask(&mut ws, 18, "mentions.list", json!({"kind":">","q":"New"})).await;
    assert!(mt["result"]["items"].as_array().unwrap().iter().any(|x| x["id"] == cid && x["detail"] == "Chats"));
    let ts = ask(&mut ws, 4, "threads.list", json!({})).await;
    assert!(ts["result"]["threads"].as_array().unwrap().iter().any(|t| t["id"] == cid));
    let cs = ask(&mut ws, 5, "chats.list", json!({})).await;
    assert_eq!(cs["result"]["count"], 1);
    assert_eq!(cs["result"]["threads"][0]["id"], cid);
    assert_eq!(ask(&mut ws, 6, "chats.list", json!({"q":"new"})).await["result"]["threads"].as_array().unwrap().len(), 1);
    assert_eq!(ask(&mut ws, 7, "chats.list", json!({"q":"nomatch"})).await["result"]["threads"].as_array().unwrap().len(), 0);
    assert_eq!(ask(&mut ws, 8, "chats.list", json!({"settled":true})).await["result"]["threads"].as_array().unwrap().len(), 0);

    // viewer.rail for a quick chat exposes only non-project tools
    let vr = ask(&mut ws, 10, "viewer.rail", json!({"thread": &cid, "page": "files"})).await;
    assert_eq!(vr["ok"], true, "{vr}");
    let rids: Vec<_> = vr["result"]["rail"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(rids, ["files", "browser", "terminal"]);

    // thread.move_project moves the chat into p1
    let mv = ask(&mut ws, 11, "thread.move_project", json!({"thread": &cid, "project": "p1"})).await;
    assert_eq!(mv["ok"], true, "{mv}");
    assert_eq!((mv["result"]["thread"]["project"].as_str(), mv["result"]["thread"]["chat"].as_bool()), (Some("p1"), Some(false)));
    assert_eq!(ask(&mut ws, 12, "chats.list", json!({})).await["result"]["count"], 0);

    // sidebar.act "row-move-project" works too
    let r2 = ask(&mut ws, 14, "thread.create", json!({"project":"chats","title":"Second"})).await;
    let cid2 = r2["result"]["thread"]["id"].as_str().unwrap().to_string();
    let act = ask(&mut ws, 15, "sidebar.act", json!({"action":"row-move-project","value":format!("{cid2}\u{1f}p1")})).await;
    assert_eq!(act["ok"], true, "{act}");
    assert_eq!(ask(&mut ws, 16, "chats.list", json!({})).await["result"]["count"], 0);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_client_desk_look_tracks_active_thread_and_clears_on_disconnect() {
    let (h, port) = up("desk-look").await;
    let hub = h.hub.clone();
    let _desks = crate::settings::alerts::start(&hub);
    let mut ws = open(port, "&enc=json").await;
    let hello = next(&mut ws).await;
    assert!(hello["features"].as_array().unwrap().iter().any(|f| f == "look"), "hello advertises look feature: {hello}");

    let r = ask(&mut ws, 1, "desk.look", json!({"thread":"t1","focused":true})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert!(hub.viewed_threads(crate::hub::now_ms() / 1000).contains("t1"));

    let r2 = ask(&mut ws, 2, "desk.look", json!({"thread":"t1","focused":false})).await;
    assert_eq!(r2["ok"], true, "{r2}");
    assert!(!hub.viewed_threads(crate::hub::now_ms() / 1000).contains("t1"));

    let r3 = ask(&mut ws, 3, "desk.look", json!({"thread":"t2","focused":true})).await;
    assert_eq!(r3["ok"], true, "{r3}");
    assert!(hub.viewed_threads(crate::hub::now_ms() / 1000).contains("t2"));

    let _ = ws.close(None).await;
    drop(ws);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline && hub.viewed_threads(crate::hub::now_ms() / 1000).contains("t2") {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(!hub.viewed_threads(crate::hub::now_ms() / 1000).contains("t2"), "disconnect clears active view");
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_far_thread_picker_uses_owner_models_and_falls_back_gracefully() {
    let (hub, port) = up("far-picker").await;
    hub.mirrors().set_names(Arc::new(|| vec![
        ("peerB".to_string(), "box-b".to_string()),
        ("peerC".to_string(), "box-c".to_string()),
    ]));
    hub.mirrors().fold("peerB", &[
        json!({"$":"ProjectCreated","id":"peerB~pb","title":"ProjB","root":"/home/user/projb","at":1700000001}),
        json!({"$":"ThreadCreated","id":"peerB~tb","project":"peerB~pb","title":"Remote B","provider":"codex","model":"gpt-6.1-sol","at":1700000002}),
    ]);
    hub.mirrors().fold("peerC", &[
        json!({"$":"ProjectCreated","id":"peerC~pc","title":"ProjC","root":"/home/user/projc","at":1700000001}),
        json!({"$":"ThreadCreated","id":"peerC~tc","project":"peerC~pc","title":"Remote C","provider":"codex","model":"gpt-6.1-sol","at":1700000002}),
    ]);
    let peer_b_models = json!({
        "probed": true,
        "claude": [],
        "codex": ["gpt-6.1-sol"],
        "about": {
            "claude": {"cli": "", "labels": {}},
            "codex": {"cli": "codex-cli 0.170.0", "labels": {"default": "Codex default", "gpt-6.1-sol": "GPT-6.1-Sol"}}
        }
    }).to_string();
    hub.mirrors().set_models("peerB", &peer_b_models);

    let mut ws = open(port, "&enc=json").await;
    let _hello = next(&mut ws).await;

    let prov_choice = |picker: &Value, name: &str| -> Value {
        picker["sections"].as_array().unwrap()
            .iter().find(|s| s["action"] == "provider").unwrap()["choices"]
            .as_array().unwrap()
            .iter().find(|c| c["value"] == name).unwrap().clone()
    };

    // 1. Far thread with synced owner models: Codex ok + model listed, Claude not installed.
    let rb = ask(&mut ws, 1, "thread.picker", json!({"thread": "peerB~tb"})).await;
    assert_eq!(rb["ok"], true, "{rb}");
    let pb = &rb["result"]["picker"];
    assert_eq!(prov_choice(pb, "codex")["ok"], true, "{pb}");
    assert_eq!(prov_choice(pb, "claude")["ok"], false, "{pb}");
    assert_eq!(prov_choice(pb, "claude")["why"], "not installed", "{pb}");
    assert_eq!(pb["agents"]["codex"]["ok"], true);
    assert_eq!(pb["agents"]["claude"]["ok"], false);
    let b_models = pb["sections"].as_array().unwrap().iter().find(|s| s["action"] == "model").unwrap()["choices"].as_array().unwrap();
    assert!(b_models.iter().any(|c| c["value"] == "gpt-6.1-sol" && c["ok"] == true), "{b_models:?}");

    // 2. Far thread whose owner has no synced models yet (older peer / pre-sync): all agents stay selectable.
    let rc = ask(&mut ws, 2, "thread.picker", json!({"thread": "peerC~tc"})).await;
    assert_eq!(rc["ok"], true, "{rc}");
    let pc = &rc["result"]["picker"];
    for (name, _) in crate::present::keys::AGENTS {
        let ch = prov_choice(pc, name);
        assert_eq!(ch["ok"], true, "unknown peer must leave {name} selectable: {pc}");
        assert_eq!(ch["why"], "", "unknown peer must not claim {name} is not installed: {pc}");
        assert_eq!(pc["agents"][*name]["ok"], true);
    }

    // 3. `&` mentions on a far thread use the owner's models (and never leak local models when unknown).
    let mb = ask(&mut ws, 3, "mentions.list", json!({"kind": "&", "thread": "peerB~tb"})).await;
    assert_eq!(mb["ok"], true, "{mb}");
    let mb_items = mb["result"]["items"].as_array().unwrap();
    assert!(mb_items.iter().any(|i| i["id"] == "codex/gpt-6.1-sol"), "owner codex model listed: {mb_items:?}");
    assert!(!mb_items.iter().any(|i| i["id"].as_str().is_some_and(|s| s.starts_with("claude/"))), "uninstalled owner claude omitted: {mb_items:?}");
    let mc = ask(&mut ws, 4, "mentions.list", json!({"kind": "&", "thread": "peerC~tc"})).await;
    assert_eq!(mc["ok"], true, "{mc}");
    assert!(mc["result"]["items"].as_array().unwrap().is_empty(), "unknown peer does not leak local models: {mc}");
}

#[test]
fn browser_pane_metadata_is_scoped_to_explicit_subscriptions() {
    let info = json!({"browser.tabs.t1":"one", "drive.t1":"", "browser.tabs.t12":"two",
        "drive.remote~t2":"takeover", "terms":"unused"});
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Thread("t12".into())));
    assert_eq!(subs.browser_info(&info), json!({}));
    subs.subs.push((2, Topic::Browser("t1".into())));
    subs.subs.push((3, Topic::Browser("remote~t2".into())));
    assert_eq!(subs.browser_info(&info), json!({"browser.tabs.t1":"one", "drive.t1":"", "drive.remote~t2":"takeover"}));
    subs.subs.retain(|(i, _)| *i != 2);
    assert_eq!(subs.browser_info(&info), json!({"drive.remote~t2":"takeover"}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_watch_seeds_the_address_and_pushes_control_changes() {
    let (hub, port) = up("browser-watch").await;
    hub.set_info("browser.tabs.t1", "initial").await;
    let mut ws = open(port, "&enc=json").await;
    next(&mut ws).await;
    let watch = |thread| json!({"topic":"browser", "thread":thread});
    assert_eq!(ask(&mut ws, 1, "subscribe", watch("missing")).await["ok"], false);
    let reply = ask(&mut ws, 2, "subscribe", watch("t1")).await;
    assert_eq!(reply["result"]["owner"], "t1");
    assert_eq!(reply["result"]["tabs"], "initial");
    assert_eq!(reply["result"]["drive"], "");
    hub.set_info("drive.t2", "teach").await;
    hub.set_info("drive.t1", "takeover").await;
    assert_eq!(next(&mut ws).await["info"], json!({"drive.t1":"takeover"}));
    hub.set_info("drive.t1", "").await;
    assert_eq!(next(&mut ws).await["info"], json!({"drive.t1":""}));
    let id = reply["result"]["sub"].clone();
    assert_eq!(ask(&mut ws, 3, "unsubscribe", json!({"sub":id})).await["ok"], true);
    hub.set_info("browser.tabs.t1", "later").await;
    hub.set_info("mgmt.state.t1", "ready").await;
    assert_eq!(next(&mut ws).await["info"], json!({"mgmt.state.t1":"ready"}));
}

#[tokio::test]
#[ignore = "manual data/1 fan-out benchmark"]
async fn unrelated_thread_deltas_bench() {
    let (hub, _) = up("delta-bench").await;
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Thread("t2".into())));
    let lines = vec![json!({"$":"MessagePosted","thread":"t1","msg":"m2","role":"assistant","text":"Example text ".repeat(80),"at":1700000012}).to_string(); 500];
    for _ in 0..5 {
        let start = std::time::Instant::now();
        for _ in 0..10 {
            assert!(deltas(&hub, 0, &lines, &mut subs).await.is_empty());
        }
        eprintln!("5000 unrelated messages {:?}", start.elapsed());
    }
}

#[tokio::test]
async fn allowance_polls_refresh_the_open_composer_without_a_new_message() {
    let (hub, _) = up("chip-reset").await;
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Thread("t1".into())));
    let change = |key| json!({"$":"SettingSet","key":key,"value":"{}","at":1700000012}).to_string();
    for key in ["allowance.codex", "allowance.seen.claude"] {
        assert!(deltas(&hub, 0, &[change(key)], &mut subs).await.is_empty());
    }
    let frames = deltas(&hub, 0, &[change("allowance.claude"), change("accounts.inventory")], &mut subs).await;
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["thread"]["id"], "t1");
}

#[tokio::test]
async fn data_list_keeps_thread_updates_and_each_subscriber_gets_one_post() {
    let (hub, _) = up("delta-targets").await;
    let mut subs = Subs::default();
    subs.subs.push((1, Topic::Lists));
    let msg = json!({"$":"MessagePosted","thread":"t1","msg":"m2","role":"assistant","text":"hello","at":1700000012}).to_string();
    let frames = deltas(&hub, 0, std::slice::from_ref(&msg), &mut subs).await;
    assert!(frames.iter().any(|f| f["k"] == "thread" && f["thread"]["id"] == "t1" && f["sub"] == 1));
    assert!(!frames.iter().any(|f| f["k"] == "entry"));
    subs.subs.push((2, Topic::Thread("t1".into())));
    subs.subs.push((3, Topic::Thread("t1".into())));
    let frames = deltas(&hub, 0, &[msg], &mut subs).await;
    let entries: Vec<_> = frames.iter().filter(|f| f["k"] == "entry").collect();
    assert_eq!(entries.len(), 2);
    for (i, f) in entries.iter().enumerate() {
        assert_eq!(f["sub"], i + 2);
        assert_eq!(f["entry"]["text"], "hello");
        assert!(f["entry"]["replaces"].is_null());
    }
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

#[tokio::test]
async fn data_bot_turn_uses_cursor_even_when_newer_messages_fill_tail() {
    let (hub, _) = up("delta-turn").await;
    let cursor = hub.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"internal","role":"system","text":"background","at":1700000013})).await.unwrap();
    let later: Vec<_> = (0..60).map(|i| json!({"$":"MessagePosted","thread":"t2","msg":format!("later{i}"),"role":"user","text":"hello","at":1700000014})).collect();
    hub.commit_many(&later).await.unwrap();
    assert!(bot_turn_before(&hub, "t2", cursor as usize).await.backend);
    assert!(!bot_turn_before(&hub, "t2", hub.store.len()).await.backend);
}

#[test]
fn streamer_updates_only_on_the_exact_setting() {
    let line = |event, key| json!({"$":event,"key":key,"value":"on"}).to_string();
    assert!(!streamer_changed(&[line("MessagePosted","privacy.streamer"), line("SettingSet","privacy.streamer.other")]));
    assert!(streamer_changed(&[line("SettingSet","privacy.streamer")]));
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

/// The Diff page from a phone or a browser, on the real handlers and a real repository: `viewer.review` reads it, `viewer.hunk` stages one hunk
/// (and refuses one that is not there any more), `review.code` keeps two comments and hands over one of them alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn data_the_diff_page_reads_stages_and_sends_one_comment_alone() { diff_page_journey("data-codereview").await }
/// The same requests where every worker has seven eighths of the stack a hub's worker has (tokio's 2 MiB). A request is served many futures
/// deep (the socket, its request, the method's dispatch, the handler, the diff), each with a debug build's wide frames (data/ext.rs `call`
/// alone is about 0.8 MiB there), and one that overflows aborts the whole hub. So what the Diff page needs is in functions of its own, boxed,
/// and its heavy work on tasks of its own (data/ext.rs `code_review`; files/mod.rs `review_reply`, `hunk_reply`, `code_page_apart`, `git.diff`;
/// files/rv.rs `review.code`), and the older requests beside it (`viewer.diff`, `review.list`) carry none of its frame: with its arms written
/// into the shared handlers, `viewer.diff` from a phone overflowed a real worker. Measured on a debug build: fits in 1792 KiB, not in 1664.
/// BP_DIFF_TEST_STACK_KB: another size, to measure it again.
#[test] fn data_the_diff_requests_fit_in_seven_eighths_of_a_workers_stack() {
    let kb = std::env::var("BP_DIFF_TEST_STACK_KB").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(1792);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_stack_size(kb << 10).enable_all().build().unwrap();
    // the hub's side (the socket and every handler) runs on the workers; the asking side on a thread of the same size
    std::thread::Builder::new().stack_size(kb << 10).spawn(move || rt.block_on(diff_page_journey("data-codereview-small"))).unwrap().join().unwrap();
}
async fn diff_page_journey(name: &str) {
    use crate::files::git;
    let d = crate::plat::tmp::dir_str(name);
    let put = |name: &str, text: &str| std::fs::write(std::path::Path::new(&*d).join(name), text).unwrap();
    let lines = |n: usize| (1..=n).map(|i| format!("let v{i} = {i};\n")).collect::<String>();
    git::run(&d, &["init", "-q", "-b", "main"]).await; put("f.rs", &lines(40)); put("long.json", &format!("{{\"k\": [{}]}}\n", "1, ".repeat(1500)));
    git::run(&d, &["add", "-A"]).await;
    assert_eq!(git::run(&d, &["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "start"]).await.code, 0);
    git::checkpoint_capture(&d, "t9", 0).await.unwrap();
    put("f.rs", &lines(40).replace("let v3 = 3;\n", "let v3 = 33; // raised\n").replace("let v36 = 36;\n", "let v36 = 36;\nlet extra = 1;\n"));
    put("long.json", &format!("{{\"k\": [{}]}}\n", "1, ".repeat(1499) + "2, "));
    let more = format!("{}\n{}\n", json!({"$":"ProjectCreated","id":"p9","title":"gamma","root":&*d,"at":1700000040}),
        json!({"$":"ThreadCreated","id":"t9","project":"p9","title":"Ninth","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000041}));
    let (hub, port) = up_with("codereview", &more).await; crate::files::register_diff_rpcs(&hub.hub); let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    // the older text of the diff (`viewer.diff`: a phone's Diff tab asks it as it opens, and again when it comes back), then the lists beside it
    for id in [90, 91] { let r = ask(&mut ws, id, "viewer.diff", json!({"thread":"t9"})).await; assert_eq!(r["ok"], true, "{r}");
        assert!(r["result"]["diff"].as_str().unwrap().contains("let v3 = 33; // raised"), "{r}"); }
    let r = ask(&mut ws, 92, "review.list", json!({"thread":"t9"})).await; assert_eq!(r["result"]["comments"], json!([]), "{r}");
    assert!(super::FEATURES.contains(&"codereview"), "the hello says the page is here: a phone asks for it only then");
    // the page: both files, two hunks in f.rs, each with its id and what may be done to it
    let r = ask(&mut ws, 1, "viewer.review", json!({"thread":"t9","scope":"unstaged"})).await; assert_eq!(r["ok"], true, "{r}");
    let page = &r["result"]["review"]; let files = page["files"].as_array().unwrap(); assert_eq!(files.len(), 2, "{page}");
    let f = files.iter().find(|f| f["name"] == "f.rs").unwrap();
    let heads: Vec<&Value> = f["lines"].as_array().unwrap().iter().filter(|l| l["k"] == 4).collect(); assert_eq!(heads.len(), 2, "{f}");
    let hunk = heads[0]["h"].as_str().unwrap().to_string(); assert!(!hunk.is_empty(), "{f}");
    assert!(heads[0]["a"].as_array().unwrap().iter().any(|a| a == "stage"), "{f}");
    // one hunk staged: the index has it, the file on disk and the other hunk are as they were
    let disk = std::fs::read_to_string(std::path::Path::new(&*d).join("f.rs")).unwrap();
    let r = ask(&mut ws, 2, "viewer.hunk", json!({"thread":"t9","scope":"unstaged","action":"stage","file":"f.rs","hunk":hunk})).await; assert_eq!(r["ok"], true, "{r}");
    let index = git::run_ro(&d, &["show", ":f.rs"]).await.out; assert!(index.contains("let v3 = 33; // raised") && !index.contains("let extra"), "{index}");
    assert_eq!(std::fs::read_to_string(std::path::Path::new(&*d).join("f.rs")).unwrap(), disk);
    assert_eq!(r["result"]["review"]["files"].as_array().unwrap().iter().find(|f| f["name"] == "f.rs").unwrap()["lines"].as_array().unwrap().iter().filter(|l| l["k"] == 4).count(), 1, "{r}");
    // the same hunk again is not there to stage: refused in words, nothing changed
    let r = ask(&mut ws, 3, "viewer.hunk", json!({"thread":"t9","scope":"unstaged","action":"stage","file":"f.rs","hunk":hunk})).await; assert_eq!(r["ok"], false, "{r}");
    assert_eq!(git::run_ro(&d, &["show", ":f.rs"]).await.out, index);
    let r = ask(&mut ws, 4, "viewer.hunk", json!({"thread":"t9","scope":"unstaged","action":"explode","file":"f.rs","hunk":hunk})).await; assert_eq!(r["ok"], false, "{r}");
    assert_eq!(ask(&mut ws, 5, "viewer.review", json!({"thread":"nope"})).await["ok"], false);
    // two comments kept for the review; one is sent alone and the other stays kept
    let add = |l: u64, text: &str| json!({"thread":"t9","op":"add","file":"f.rs","side":"new","l0":l,"l1":l + 1,"text":text,"scope":"unstaged"});
    let a = ask(&mut ws, 6, "review.code", add(36, "Why **extra**?")).await; assert_eq!(a["ok"], true, "{a}");
    let b = ask(&mut ws, 7, "review.code", add(37, "Name this.")).await; assert_eq!(b["ok"], true, "{b}");
    let (a, b) = (a["result"]["id"].as_str().unwrap().to_string(), b["result"]["id"].as_str().unwrap().to_string()); assert_ne!(a, b);
    let page = ask(&mut ws, 8, "viewer.review", json!({"thread":"t9","scope":"unstaged"})).await["result"]["review"].clone();
    assert_eq!(page["held"], 2, "{page}");
    let c = page["comments"].as_array().unwrap().iter().find(|c| c["id"] == a.as_str()).unwrap().clone();
    assert_eq!((c["state"].as_str(), c["file"].as_str(), c["l0"].as_u64(), c["l1"].as_u64()), (Some("held"), Some("f.rs"), Some(36), Some(37)), "{c}");
    assert!(c["snip"].as_str().unwrap().contains("+let extra = 1;"), "the lines are read by the hub: {c}");
    let sent = ask(&mut ws, 9, "review.code", json!({"thread":"t9","op":"send","ids":[a]})).await;
    let page = ask(&mut ws, 10, "viewer.review", json!({"thread":"t9","scope":"unstaged"})).await["result"]["review"].clone();
    let state = |id: &str| page["comments"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap()["state"].as_str().unwrap().to_string();
    assert_eq!((state(&a).as_str(), state(&b).as_str(), page["held"].as_u64()), ("open", "held", Some(1)), "{page}");
    if sent["ok"] == true {
        assert_eq!(sent["result"]["sent"], json!([a]), "{sent}");
        let n = hub.hub.store.len(); let log = hub.hub.store.range(0, n).unwrap().join("\n");
        let said = log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|e| e["$"] == "MessagePosted" && e["thread"] == "t9").expect("the review is the person's message");
        let text = said["text"].as_str().unwrap();
        assert!(text.starts_with(crate::files::kicad::review::PACKET_HEAD) && text.contains("f.rs:36-37") && text.contains("Why **extra**?") && !text.contains("Name this."), "{text}");
    } else { assert!(sent["error"].to_string().contains("kept"), "{sent}"); }
    // back on the page: the text again, and what the hub keeps of the comments
    let r = ask(&mut ws, 93, "viewer.diff", json!({"thread":"t9"})).await; assert_eq!(r["ok"], true, "{r}");
    let r = ask(&mut ws, 94, "review.list", json!({"thread":"t9"})).await; assert!(r["result"]["comments"].as_array().map_or(0, Vec::len) >= 1, "{r}");
    assert_eq!(ask(&mut ws, 11, "review.code", json!({"thread":"t9","op":"send","ids":[a]})).await["ok"], false, "a sent comment is not sent twice");
}

#[test]
fn browser_pause_shows_the_question_without_implicitly_confirming() {
    let e = json!({"kind":"browser","tool":"task_pause","id":"q1",
        "detail":crate::term::teach::pause_detail("t1","order-1","order",1,"check","Submit order?",true),
        "options":crate::term::teach::pause_options(true)});
    let ask = &ask_entry(&e, None)["ask"];
    assert_eq!(ask["question"], "Submit order?");
    assert_eq!(ask["options"][0]["id"], "confirm");
    assert_eq!(ask["state"], "open");
}

#[test]
fn schematic_watch_forwards_sheet_hierarchy() {
    let tree = json!({"t":"sheets", "slot":"", "gen":"2", "rows":"0\t0\tRoot\troot.kicad_sch"});
    assert!(ext::wants_value(&tree, true));
    assert!(!ext::wants_value(&tree, false));
    assert!(ext::wants_value(&json!({"t":"plot"}), false));
    assert!(!ext::wants_value(&json!({"t":"unrelated"}), true));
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
    let mut ws=open(port,"&enc=json").await;
    next(&mut ws).await;
    let params=json!({"thread":"t1","text":"/spawn Lab~Sensor astra try again"});
    assert!(waits_far(&json!({"m":"composer.run","p":params})));
    let r=ask(&mut ws,8,"composer.run",params).await;
    assert_eq!(r["result"]["thread"],"peer~made","{r:?}");
    assert_eq!(r["result"]["unsent"],"try again","{r:?}");
    let calls=remote.0.lock().unwrap();
    assert_eq!(calls.len(),5);
    assert_eq!(calls[3],("thread.modes".into(),json!({"thread":"peer~made","runtime":"approval-required"})));
    assert_eq!(calls[4].0,"turn.start");
    assert_eq!(calls[0],("thread.create".into(),json!({"project":"peer~p3","provider":"codex","model":"gpt-6.3-astra","preflightSend":true})));
    assert_eq!((calls[1].0.as_str(),s(&calls[1].1,"thread"),s(&calls[1].1,"text")),("turn.start","peer~made","check this"));
}
