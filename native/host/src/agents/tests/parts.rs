//! The parts server at the hub's own address (mcpx/parts.rs, remote.rs) against a stand-in service on this machine, which keeps every byte it is sent:
//! what is answered from the saved list, what goes out, what never does, and what a failing service costs. Counts, order and content; no times.
use super::*;
use crate::mcpx::parts::Parts;
use std::sync::{atomic::{AtomicUsize, Ordering::SeqCst}, Mutex};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}};

/// How the stand-in answers a request for a tool (and, for `List`, for its list).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum How { Json, Stream, Hang, Http(u16), Drop, Cut, Html, Big, Removed }
pub(super) struct Service { pub(super) port: u16, got: Mutex<Vec<(String, Value)>>, conns: AtomicUsize, closed: AtomicUsize, how: Mutex<How>, list: Mutex<Value>, sessions: Mutex<Option<usize>>, about: Mutex<Value> }
impl Service {
    pub(super) async fn start(how: How) -> Arc<Service> {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ship: Value = serde_json::from_str(include_str!("../../mcpx/pcbparts.json")).unwrap();
        let s = Arc::new(Service { port: l.local_addr().unwrap().port(), got: Mutex::default(), conns: AtomicUsize::new(0), closed: AtomicUsize::new(0), how: Mutex::new(how), list: Mutex::new(ship["tools"].clone()), sessions: Mutex::new(None), about: Mutex::new(ship["about"].clone()) });
        let me = s.clone();
        tokio::spawn(async move { while let Ok((c, _)) = l.accept().await { me.conns.fetch_add(1, SeqCst); let me = me.clone(); tokio::spawn(async move { let _ = me.clone().conn(c).await; me.closed.fetch_add(1, SeqCst); }); } });
        s
    }
    async fn conn(self: Arc<Self>, mut c: TcpStream) -> std::io::Result<()> {
        let mut buf = vec![]; let mut tmp = [0u8; 4096];
        loop {
            let (head, body) = loop {
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let h = String::from_utf8_lossy(&buf[..i + 4]).into_owned();
                    let n: usize = h.lines().find_map(|l| l.strip_prefix("Content-Length: ")).and_then(|v| v.parse().ok()).unwrap_or(0);
                    if buf.len() >= i + 4 + n { let b = buf[i + 4..i + 4 + n].to_vec(); buf.drain(..i + 4 + n); break (h, serde_json::from_slice::<Value>(&b).unwrap()) }
                }
                let n = c.read(&mut tmp).await?; if n == 0 { return Ok(()) } buf.extend_from_slice(&tmp[..n]);
            };
            let sid = head.lines().find_map(|l| l.strip_prefix("Mcp-Session-Id: ")).unwrap_or("").to_string();
            self.got.lock().unwrap().push((head, body.clone()));
            let id = body["id"].clone(); let how = self.how.lock().unwrap().clone();
            let session = *self.sessions.lock().unwrap();
            let method = body["method"].as_str().unwrap_or("").to_string();
            if let Some(n) = session { if method != "initialize" && sid != format!("sess-{n}") { c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 17\r\n\r\nSession not found").await?; continue } }
            let r = match method.as_str() {
                "initialize" => json!({"jsonrpc":"2.0","id":id,"result":self.about.lock().unwrap().clone()}),
                m if m.starts_with("notifications/") => { c.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n").await?; continue }
                "tools/list" => json!({"jsonrpc":"2.0","id":id,"result":{"tools":self.list.lock().unwrap().clone()}}),
                _ if how == How::Removed => json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"text":"Unknown tool: 'jlc_search'","type":"text"}],"isError":true}}),
                _ if how == How::Big => json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"0123456789abcdef".repeat(200_000)}],"isError":false}}),
                _ => json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":body["params"]["arguments"].to_string()}],"isError":false}}),
            }.to_string();
            let extra = if method == "initialize" { session.map(|n| format!("Mcp-Session-Id: sess-{n}\r\n")).unwrap_or_default() } else { String::new() };
            let plain = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n{r}", r.len());
            // how the list itself goes wrong is the same as how a call does; a session is always opened well
            if method == "initialize" { c.write_all(plain.as_bytes()).await?; continue }
            match how {
                How::Json | How::Removed => c.write_all(plain.as_bytes()).await?,
                How::Hang => { loop { if c.read(&mut tmp).await? == 0 { return Ok(()) } } }
                How::Http(n) => { let t = "{\"detail\":\"no\"}"; c.write_all(format!("HTTP/1.1 {n} X\r\nRetry-After: 7\r\nContent-Length: {}\r\n\r\n{t}", t.len()).as_bytes()).await? }
                How::Drop => return Ok(()),
                How::Cut => { c.write_all(&plain.as_bytes()[..plain.len() - 9]).await?; return Ok(()) }
                How::Html => c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 20\r\n\r\n<html>sorry</html>\r\n").await?,
                How::Stream | How::Big => {
                    // an event stream as the service sends it, cut into chunks at places that suit nobody
                    let mut t = String::new();
                    if let Some(k) = body["params"]["_meta"].get("progressToken") { t += &format!(": ping\r\n\r\nevent: message\r\ndata: {}\r\n\r\n", json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":k,"progress":1}})) }
                    t += &format!("event: message\r\ndata: {r}\r\n\r\n");
                    c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").await?;
                    for p in t.as_bytes().chunks(if how == How::Big { 7001 } else { 13 }) { let mut b = format!("{:x}\r\n", p.len()).into_bytes(); b.extend_from_slice(p); b.extend_from_slice(b"\r\n"); c.write_all(&b).await?; }
                    c.write_all(b"0\r\n\r\n").await?
                }
            }
        }
    }
    pub(super) fn count(&self, method: &str) -> usize { self.got.lock().unwrap().iter().filter(|(_, b)| b["method"] == method).count() }
    fn set(&self, h: How) { *self.how.lock().unwrap() = h }
}

struct Rig { ag: Arc<Agents>, hub: Arc<Hub>, up: Arc<Service>, home: crate::plat::tmp::TempDir, _w: crate::plat::tmp::TempDir, _sd: crate::plat::tmp::TempDir }
const G: &str = "1700000009-7";
async fn rig(name: &str, how: How, extra: &str) -> Rig {
    let sd = dir(&format!("{name}-bin")); perf_standin(&sd, 1);
    let (hub, ag, home, w) = start(name, |w| base_log(w, 2, extra), |_| Cli::standin(&sd)).await;
    let up = Service::start(how).await;
    *parts(&ag).to.lock().unwrap() = format!("http://127.0.0.1:{}/mcp", up.port);
    Rig { ag, hub, up, home, _w: w, _sd: sd }
}
pub(super) fn parts(ag: &Arc<Agents>) -> Arc<Parts> { ag.mcp.get().unwrap().parts.clone() }
fn path(ag: &Arc<Agents>, th: &str, gen: &str) -> String { path_of(&crate::mcpx::parts::local(&ag.mcp.get().unwrap().url(th, gen)).unwrap()) }
/// One POST; its messages, from JSON or from an event stream (chunks undone).
async fn ask_as(port: u16, path: String, body: Value) -> (u16, Vec<Value>) {
    let body = body.to_string(); let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let mut out = vec![]; tokio::time::timeout(Duration::from_secs(60), s.read_to_end(&mut out)).await.expect("an answer").unwrap();
    let i = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap(); let head = String::from_utf8_lossy(&out[..i]).into_owned(); let mut b = &out[i + 4..];
    let mut plain = vec![];
    if head.contains("chunked") { loop { let j = b.windows(2).position(|w| w == b"\r\n").unwrap(); let n = usize::from_str_radix(std::str::from_utf8(&b[..j]).unwrap(), 16).unwrap(); if n == 0 { assert_eq!(b, b"0\r\n\r\n", "the stream ends whole"); break } plain.extend_from_slice(&b[j + 2..j + 2 + n]); b = &b[j + 4 + n..]; } } else { plain = b.to_vec() }
    (head.split(' ').nth(1).unwrap().parse().unwrap(), crate::mcpx::health::messages(&String::from_utf8(plain).unwrap()))
}
async fn ask(r: &Rig, th: &str, gen: &str, id: Value, method: &str, params: Value) -> Vec<Value> {
    let (st, m) = ask_as(r.ag.mcp.get().unwrap().port, path(&r.ag, th, gen), json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).await; assert_eq!(st, 200); m
}
async fn tool(r: &Rig, th: &str, name: &str, args: Value) -> Value { ask(r, th, G, json!(3), "tools/call", json!({"name":name,"arguments":args})).await.pop().unwrap() }
fn text(m: &Value) -> &str { m["result"]["content"][0]["text"].as_str().unwrap_or("") }
async fn until(what: &str, f: impl Fn() -> bool) { for _ in 0..400 { if f() { return } tokio::time::sleep(Duration::from_millis(25)).await } panic!("never: {what}") }
const START: [&str; 8] = ["server/discover", "initialize", "tools/list", "prompts/list", "resources/list", "resources/templates/list", "ping", "logging/setLevel"];
fn shipped() -> Value { serde_json::from_str(include_str!("../../mcpx/pcbparts.json")).unwrap() }

#[tokio::test(flavor = "multi_thread")] async fn a_start_is_answered_from_the_saved_list_word_for_word_with_the_service_silent() {
    // the refresh a start sets off is hung on the silent service: nothing below waits for it
    let r = rig("pp-start", How::Hang, "").await; let ship = shipped();
    for m in START { let a = ask(&r, T1, G, json!("a-1"), m, json!({"protocolVersion":"2025-11-25"})).await; assert_eq!((a.len(), &a[0]["id"]), (1, &json!("a-1")), "{m}");
        match m {
            "initialize" => { let mut want = ship["about"].clone(); want["protocolVersion"] = json!("2025-11-25"); assert_eq!(a[0]["result"].to_string(), want.to_string(), "the service's own words, in its order") }
            "tools/list" => assert_eq!(a[0]["result"].to_string(), json!({"tools": ship["tools"]}).to_string(), "every tool, text and mark, in the service's order"),
            "server/discover" | "logging/setLevel" => assert_eq!(a[0]["error"]["code"], -32601, "as the service answers it"),
            _ => assert!(a[0]["result"].is_object()),
        } }
    assert_eq!(ship["tools"].as_array().unwrap().iter().filter(|t| t["annotations"]["readOnlyHint"] == true).count(), 17, "Codex asks before a tool that is not marked read-only");
    let port = r.ag.mcp.get().unwrap().port; let p = path(&r.ag, T1, G);
    assert_eq!(ask_as(port, p.clone(), json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await, (202, vec![]));
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap(); s.write_all(format!("GET {p} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap(); let mut o = String::new(); s.read_to_string(&mut o).await.unwrap(); assert!(o.starts_with("HTTP/1.1 405"), "{o}");
    assert_eq!(r.up.count("tools/call"), 0);
    // the key is the thread's own
    assert_eq!(ask_as(port, format!("/mcp/{T1}.{G}/parts"), json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await.0, 401);
    assert_eq!(ask_as(port, p.replace(T1, "t1700001001-1"), json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await.0, 401);
    r.ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_call_carries_the_tool_and_its_arguments_and_nothing_of_ours() {
    for how in [How::Json, How::Stream] {
        let r = rig("pp-call", how.clone(), "").await;
        let args = json!({"z_last":1,"a_first":[1.50,"µ"],"query":"10k 0402"});
        let a = ask(&r, T1, G, json!("call-é"), "tools/call", json!({"name":"jlc_search","arguments":args,"_meta":{"progressToken":"theirs","claudecode/toolUseId":"toolu_SECRET","x-codex-turn-metadata":{"cwd":"/home/person/project"}}})).await;
        let last = a.last().unwrap(); assert_eq!((last["id"].as_str(), text(last)), (Some("call-é"), &*args.to_string()), "the arguments as they were, the caller's own id back");
        if how == How::Stream { assert_eq!(a.len(), 2); assert_eq!(a[0]["params"]["progressToken"], "theirs", "progress comes back under the caller's own token") }
        let got = r.up.got.lock().unwrap().clone();
        let (h, b) = got.iter().find(|(_, b)| b["method"] == "tools/call").unwrap();
        assert_eq!(b["params"], json!({"name":"jlc_search","arguments":args,"_meta":{"progressToken":b["id"]}}));
        let mut names: Vec<&str> = h.lines().skip(1).filter_map(|l| l.split_once(':')).map(|(k, _)| k).collect(); names.sort();
        assert_eq!(names, ["Accept", "Content-Length", "Content-Type", "Host", "MCP-Protocol-Version", "User-Agent"]);
        let key = r.ag.mcp.get().unwrap().key(T1, G); let home = r.home.to_string_lossy().to_string();
        for (h, b) in &got { let all = format!("{h}{b}").to_lowercase(); for w in [T1, G, &key, &home, "backplane", "fixture", "secret", "person"] { assert!(!all.contains(&w.to_lowercase()), "{w} left the machine: {all}") } }
        r.ag.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")] async fn many_calls_with_the_same_id_share_one_session_and_each_gets_its_own_answer() {
    let r = Arc::new(rig("pp-many", How::Stream, "").await); *r.up.sessions.lock().unwrap() = Some(1);
    let js: Vec<_> = (0..12).map(|i| { let r = r.clone(); tokio::spawn(async move { let th = if i % 2 == 0 { T1 } else { "t1700001001-1" }; let m = tool(&r, th, "jlc_search", json!({"n":i})).await; assert_eq!((&m["id"], text(&m)), (&json!(3), &*json!({"n":i}).to_string())) }) }).collect();
    for j in js { j.await.unwrap() }
    assert_eq!((r.up.count("initialize"), r.up.count("tools/call")), (1, 12));
    let ids: std::collections::HashSet<String> = r.up.got.lock().unwrap().iter().filter(|(_, b)| b["method"] == "tools/call").map(|(_, b)| b["id"].to_string()).collect(); assert_eq!(ids.len(), 12, "no id twice in the shared session");
    let before = r.up.conns.load(SeqCst); for i in 0..5 { tokio::time::sleep(Duration::from_millis(60)).await; tool(&r, T1, "jlc_search", json!({"i":i})).await; }
    assert_eq!(r.up.conns.load(SeqCst), before, "calls one after another use a kept connection");
    r.ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn only_an_unknown_session_is_sent_again_and_only_once() {
    let r = rig("pp-sess", How::Json, "").await; *r.up.sessions.lock().unwrap() = Some(1);
    assert_eq!(text(&tool(&r, T1, "jlc_search", json!({"q":1})).await), r#"{"q":1}"#);
    *r.up.sessions.lock().unwrap() = Some(2); // the service restarted
    assert_eq!(text(&tool(&r, T1, "jlc_search", json!({"q":2})).await), r#"{"q":2}"#);
    assert_eq!((r.up.count("initialize"), r.up.count("tools/call")), (2, 3), "one refused, one sent again");
    *r.up.sessions.lock().unwrap() = None;
    for (how, says) in [(How::Http(500), "HTTP 500"), (How::Http(429), "try again in 7 s"), (How::Drop, "without an answer"), (How::Cut, "in the middle"), (How::Html, "not JSON")] {
        r.up.set(how.clone()); let n = r.up.count("tools/call"); let m = tool(&r, T1, "jlc_search", json!({})).await;
        assert!(m["result"]["isError"] == true && text(&m).contains(says), "{how:?}: {m}"); assert_eq!(r.up.count("tools/call"), n + 1, "{how:?}: sent once, never again");
    }
    // the card tells of the service: down now, and up again after an answer
    let seen = parts(&r.ag).seen(); assert!(seen["bad"].as_u64() > seen["ok"].as_u64(), "{seen}");
    r.up.set(How::Json); tool(&r, T1, "jlc_search", json!({})).await; let seen = parts(&r.ag).seen(); assert!(seen["ok"].as_u64().unwrap() > 0 && seen["bad"] == 0, "{seen}");
    // nobody there at all
    *parts(&r.ag).to.lock().unwrap() = "http://127.0.0.1:9/mcp".into();
    let m = tool(&r, T1, "jlc_search", json!({})).await; assert!(text(&m).starts_with("The parts service could not be reached"), "{m}");
    r.ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_large_answer_comes_whole() {
    let r = rig("pp-big", How::Big, "").await; let m = tool(&r, T1, "jlc_search", json!({})).await;
    assert_eq!(text(&m).len(), 3_200_000); assert!(text(&m).ends_with("0123456789abcdef")); r.ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_hanging_service_holds_only_its_callers_and_a_cancelled_call_lets_go() {
    let r = rig("pp-hang", How::Hang, "").await; *r.up.sessions.lock().unwrap() = Some(1);
    let port = r.ag.mcp.get().unwrap().port;
    let open = |id: usize| { let p = path(&r.ag, T1, G); async move { let b = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"jlc_search","arguments":{}}}).to_string(); let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap(); s.write_all(format!("POST {p} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{b}", b.len()).as_bytes()).await.unwrap(); s } };
    let mut held = vec![]; for i in 0..16 { held.push(open(i).await) }
    until("sixteen calls out", || r.up.count("tools/call") == 16).await;
    assert!(text(&tool(&r, T1, "jlc_search", json!({})).await).contains("Too many parts calls"), "a thread has a share, not all");
    // others go on: their start, our own server, a call of another thread (which reaches the service)
    assert_eq!(ask(&r, "t1700001001-1", G, json!(1), "tools/list", json!({})).await[0]["result"]["tools"].as_array().unwrap().len(), 17);
    assert_eq!(rpc_mcp(&r.ag, "t1700001001-1", "", "ping", json!({})).await.0, 200);
    let other = open(99).await; drop(other);
    // the program says it no longer wants number 3: that call ends, the service is told, and nothing else does
    assert_eq!(ask_as(port, path(&r.ag, T1, G), json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}})).await.0, 202);
    let mut s = held.remove(3); let mut b = [0u8; 2048]; let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut b)).await.expect("the cancelled call is answered").unwrap(); assert!(String::from_utf8_lossy(&b[..n]).contains("cancelled"));
    until("the service is told", || r.up.count("notifications/cancelled") >= 1).await;
    // the program is gone: every connection it held at the service is closed
    let was = r.up.closed.load(SeqCst); drop(held); until("fifteen let go", || r.up.closed.load(SeqCst) >= was + 15).await;
    r.up.set(How::Json); assert_eq!(text(&tool(&r, T1, "jlc_search", json!({"free":1})).await), r#"{"free":1}"#, "the thread's share is free again");
    r.ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn only_tools_of_the_list_go_out_and_a_removed_one_gives_the_services_words_and_a_new_list() {
    let r = rig("pp-tools", How::Removed, "").await;
    let mut l = r.up.list.lock().unwrap().as_array().unwrap().clone(); l.retain(|t| t["name"] != "jlc_search"); l.push(json!({"name":"new_tool","description":"d","inputSchema":{"type":"object"}})); *r.up.list.lock().unwrap() = json!(l);
    ask(&r, T1, G, json!(1), "initialize", json!({})).await; until("the start's own refresh", || r.up.count("tools/list") == 1).await;
    until("the new list", || r.home.join("mcp/pcbparts.json").exists()).await;
    // this process keeps its list; its call of the removed tool gives the service's own error
    let have = |a: &[Value], n: &str| a[0]["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == n);
    let a = ask(&r, T1, G, json!(1), "tools/list", json!({})).await; assert!(have(&a, "jlc_search") && !have(&a, "new_tool"), "a new list is for the next process");
    assert_eq!(text(&tool(&r, T1, "jlc_search", json!({})).await), "Unknown tool: 'jlc_search'"); assert_eq!(r.up.count("tools/call"), 1);
    ask(&r, "t1700001001-1", G, json!(1), "initialize", json!({})).await; let a = ask(&r, "t1700001001-1", G, json!(1), "tools/list", json!({})).await; assert!(!have(&a, "jlc_search") && have(&a, "new_tool"));
    // not a tool of either list: refused here. Nor is any other method passed on
    r.up.set(How::Json); let n = r.up.got.lock().unwrap().len();
    let m = tool(&r, T1, "../../admin", json!({})).await; assert!(m["result"]["isError"] == true && text(&m).starts_with("Unknown tool"));
    for x in ["resources/read", "prompts/get", "completion/complete"] { assert_eq!(ask(&r, T1, G, json!(1), x, json!({"uri":"http://example.com"})).await[0]["error"]["code"], -32601) }
    assert_eq!(r.up.got.lock().unwrap().len(), n, "nothing of these went out");
    assert_eq!(text(&tool(&r, T1, "new_tool", json!({"k":1})).await), r#"{"k":1}"#, "a tool the service has now may be called");
    r.ag.shutdown();
    // the next hub starts with the kept list; a damaged file gives the app's own
    let f = r.home.join("mcp/pcbparts.json"); let kept = std::fs::read_to_string(&f).unwrap(); assert!(kept.contains("new_tool"));
    std::fs::write(&f, &kept[..kept.len() / 2]).unwrap(); let p = Parts::load(&r.home); assert_eq!(p.now(), shipped()["tools"]);
}

#[tokio::test(flavor = "multi_thread")] async fn a_bad_list_never_takes_a_good_ones_place() {
    for (i, (how, list)) in [(How::Html, None), (How::Cut, None), (How::Http(503), None), (How::Json, Some(json!([]))), (How::Json, Some(json!([{"name":"x"}]))), (How::Json, Some(json!([{"name":"x","inputSchema":{}},{"name":"x","inputSchema":{}}]))), (How::Json, Some(json!("no")))].into_iter().enumerate() {
        let r = rig(&format!("pp-bad{i}"), how.clone(), "").await; if let Some(l) = &list { *r.up.list.lock().unwrap() = l.clone() }
        ask(&r, T1, G, json!(1), "initialize", json!({})).await; until("asked", || r.up.count("tools/list") == 1).await; until("done", || !parts(&r.ag).busy()).await;
        assert_eq!(parts(&r.ag).now(), shipped()["tools"], "{how:?} {list:?}"); assert!(!r.home.join("mcp/pcbparts.json").exists());
        // not asked again at every start while it fails
        for g in 0..5 { ask(&r, T1, &format!("{G}{g}"), json!(1), "initialize", json!({})).await; } tokio::time::sleep(Duration::from_millis(100)).await; assert_eq!(r.up.count("tools/list"), 1);
        r.ag.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")] async fn off_a_company_policy_and_no_network_refuse_at_the_list_and_at_every_call() {
    let r = rig("pp-off", How::Json, "").await;
    let set = |k: &'static str, v: &'static str| { let hub = r.hub.clone(); async move { hub.commit_many(&[json!({"$":"SettingSet","key":k,"value":v,"at":1700000100})]).await.unwrap(); } };
    let calls = || r.up.count("tools/call");
    let n_tools = |a: Vec<Value>| a[0]["result"]["tools"].as_array().unwrap().len();
    assert_eq!(text(&tool(&r, T1, "jlc_search", json!({"a":1})).await), r#"{"a":1}"#); assert_eq!(calls(), 1);
    set("mcp.pcbparts", "off").await;
    assert!(text(&tool(&r, T1, "jlc_search", json!({})).await).contains("turned off")); assert_eq!(n_tools(ask(&r, T1, G, json!(1), "tools/list", json!({})).await), 0);
    set("mcp.pcbparts", "on").await;
    set("sandbox.profile", "workspace").await; set("sandbox.net", "off").await;
    assert!(text(&tool(&r, T1, "jlc_search", json!({})).await).contains("network is turned off"));
    set("sandbox.project.p1.net", "on").await; assert_eq!(text(&tool(&r, T1, "jlc_search", json!({"a":2})).await), r#"{"a":2}"#, "the project's own choice counts"); assert_eq!(calls(), 2);
    let sent = r.up.got.lock().unwrap().len();
    // a company's policy that does not allow it (signed in, none received yet: closed)
    crate::enterprise::write_secrets(&r.home, &serde_json::from_value(json!({"url":"https://example.com","token":"t"})).unwrap()).unwrap();
    assert!(text(&tool(&r, T1, "jlc_search", json!({})).await).contains("turned off")); assert_eq!(n_tools(ask(&r, T1, G, json!(1), "tools/list", json!({})).await), 0);
    assert_eq!(r.up.got.lock().unwrap().len(), sent, "nothing went out"); r.ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn every_program_gets_the_local_address_with_the_key_where_its_own_key_goes() {
    use crate::mcpx::{gen, parts::{address, local, own_way}};
    let own = "http://127.0.0.1:4000/mcp/t1.9?k=KEY"; let at = "http://127.0.0.1:4000/mcp/t1.9/parts?k=KEY";
    assert_eq!(local(own).as_deref(), Some(at)); assert_eq!(local("http://127.0.0.1:4000/mcp/t1.9").as_deref(), Some("http://127.0.0.1:4000/mcp/t1.9/parts")); assert_eq!(local(""), None);
    assert_eq!((address(true, false, own), address(true, true, own), address(true, false, ""), address(false, false, own)), (at.into(), gen::PCBPARTS.to_string(), gen::PCBPARTS.to_string(), String::new()));
    for k in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "NODE_EXTRA_CA_CERTS"] { assert!(own_way(&|x| (x == k).then(|| "v".into())), "{k}") } assert!(!own_way(&|_| None) && !own_way(&|_| Some(" ".into())));
    let a = codex::ArgsIn { model: "m", session: "", fork: false, runtime: "auto", effort: "", think: false, images: &[], mcp_url: own, pcbparts: at, prompt: "P", extra: &[], denied: Default::default() };
    let t = codex::profile_toml(&a); assert!(t.contains("mcp_servers.pcbparts.url = \"http://127.0.0.1:4000/mcp/t1.9/parts\"\nmcp_servers.pcbparts.bearer_token_env_var = \"BACKPLANE_MCP_BEARER_TOKEN\"\n") && !t.contains("KEY"), "{t}");
    let t = codex::profile_toml(&codex::ArgsIn { pcbparts: gen::PCBPARTS, ..a }); assert!(t.contains("mcp_servers.pcbparts.url = \"https://pcbparts.dev/mcp\"\nmcp_servers.pcbparts.default_tools"), "the hub's key is never sent to the service: {t}");
}

/// The two extensions run by node itself, with a stand-in for the program: whichever server answers first, the tools come in one order.
/// (Backplane's own now answers no sooner than the saved list: without this, the order, and a model's prompt cache with it, changed from start to start.)
#[test] fn the_tools_come_in_one_order_whichever_server_answers_first() {
    let Some(node) = crate::agents::proc::find_in(crate::agents::proc::search_dirs(), "node", cfg!(windows)) else { eprintln!("no node on this machine: the extensions are not run here"); return };
    let d = dir("pp-order");
    std::fs::write(d.join("pi.mjs"), include_str!("../providers/pi_ext.js")).unwrap(); std::fs::write(d.join("omp.mjs"), include_str!("../providers/omp_ext.js")).unwrap();
    std::fs::write(d.join("t.mjs"), r#"
import pi from './pi.mjs'; import omp from './omp.mjs'; import assert from 'node:assert';
process.env.BACKPLANE_PI_MCP = process.env.BACKPLANE_OMP_MCP = 'http://a/own'; process.env.BACKPLANE_PI_PCBPARTS = process.env.BACKPLANE_OMP_PCBPARTS = 'http://a/parts';
const on = {}; pi({ registerMcpServer() {}, on: (e, f) => { on[e] = f; }, getActiveTools: () => [] });
const ask = tools => on.before_provider_request({ payload: { model: 'm', tools } }).tools;
const [r, b1, b2, p1, p2, l, x] = ['read', 'mcp__backplane__z', 'mcp__backplane__a', 'mcp__pcbparts__z', 'mcp__pcbparts__a', 'list_mcp_resources', 'mcp__mine__q'].map(name => ({ name }));
const mark = { type: 'ephemeral' }, want = ['read', 'mcp__backplane__z', 'mcp__backplane__a', 'mcp__pcbparts__z', 'mcp__pcbparts__a', 'list_mcp_resources'];
for (const t of [[r, b1, b2, p1, p2, l], [r, p1, p2, l, b1, b2]]) {
  assert.deepEqual(ask(t).map(t => t.name), want);
  assert.deepEqual(ask(t.map(({ name }) => ({ type: 'function', function: { name } }))).map(t => t.function.name), want);
  const m = ask(t.map((t, i, a) => i === a.length - 1 ? { ...t, cache_control: mark } : t)); assert.deepEqual(m.map(t => t.name), want); assert.deepEqual(m.map(t => !!t.cache_control), [false, false, false, false, false, true]);
}
assert.deepEqual(ask([x, p1, b1]).map(t => t.name), ['mcp__backplane__z', 'mcp__pcbparts__z', 'mcp__mine__q']);
assert.equal(on.before_provider_request({ payload: { model: 'm' } }), undefined);
for (const slow of ['own', 'parts']) {
  globalThis.fetch = async (url, o) => { if (url.endsWith(slow)) await new Promise(r => setTimeout(r, 30)); const q = JSON.parse(o.body); return { headers: new Map(), text: async () => JSON.stringify({ result: { tools: q.method === 'tools/list' ? [{ name: 'z' }, { name: 'a' }] : [] } }) }; };
  const got = []; await omp({ registerTool: t => got.push(t.name), on() {} });
  assert.deepEqual(got, ['mcp__backplane__z', 'mcp__backplane__a', 'mcp__pcbparts__z', 'mcp__pcbparts__a'], 'slow: ' + slow);
}
// a person's own server that never answers: Backplane's own and the parts are there all the same, and one after it waits
process.env.BACKPLANE_OMP_SERVERS = JSON.stringify([{ type: 'http', name: 'project-silent', url: 'http://a/silent', headers: [] }, { type: 'http', name: 'project-late', url: 'http://a/late', headers: [] }, { name: 'project-broken', command: 'a\0b', args: [], env: [] }]);
const asked = new Set(), got = [];
globalThis.fetch = async (url, o) => { asked.add(url); if (url.endsWith('silent')) await new Promise(() => {}); if (url.endsWith('own')) await new Promise(r => setTimeout(r, 30)); const q = JSON.parse(o.body); return { headers: new Map(), text: async () => JSON.stringify({ result: { tools: q.method === 'tools/list' ? [{ name: 'z' }] : [] } }) }; };
let ended = false; omp({ registerTool: t => got.push(t.name), on() {} }).then(() => { ended = true; });
for (let i = 0; i < 500 && got.length < 2; i++) await new Promise(r => setTimeout(r, 10));
await new Promise(r => setTimeout(r, 50));
assert.deepEqual([got, asked.size, ended], [['mcp__backplane__z', 'mcp__pcbparts__z'], 4, false]);
console.log('all good');
"#).unwrap();
    let o = std::process::Command::new(node).arg("t.mjs").current_dir(&*d).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("all good"), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

/// Whoever has a thread's key can call Backplane's tools as that thread. Each provider's `env` is read with a key in every address it is given:
/// a variable that holds it, and is not on the list, would reach the MCP servers a person adds.
#[test] fn every_variable_that_carries_the_threads_key_is_kept_from_a_persons_server() {
    use crate::mcpx::{gen, model::Server, run::server_cmd}; use providers::Driver;
    const KEY: &str = "0123456789abcdefCANARY"; let own = format!("http://127.0.0.1:4000/mcp/t1.9?k={KEY}"); let at = crate::mcpx::parts::local(&own).unwrap();
    let c = gen::Ctx { exe: "/bp/hub".into(), url: own.clone(), parts: at.clone(), coordinates: false };
    let s: Vec<Server> = ["mine", "project-mine"].iter().map(|id| serde_json::from_value(json!({"id":id,"transport":"stdio","command":"x"})).unwrap()).collect(); let refs: Vec<&Server> = s.iter().collect();
    let (codex_args, codex_env) = gen::codex(&refs, &c, &|_| None);
    let a = providers::TurnIn { thread: T1.into(), gen: "9".into(), mcp_url: own, pcbparts_url: at, mcp: crate::mcpx::svc::Launch { acp: gen::acp(&refs, &c, &|_| None), codex_args, codex_env, ..Default::default() }, ..Default::default() };
    let mut found = std::collections::BTreeSet::new();
    let mut read = |who: &str, env: Vec<(String, String)>| for (k, v) in env { if v.contains(KEY) { assert!(gen::KEY_VARS.contains(&k.as_str()), "{who} puts the thread's key in {k}: add it to KEY_VARS (mcpx/gen.rs)"); found.insert(k); } };
    for p in ["codex", "grok", "opencode", "muse", "antigravity", "pi", "omp", "deepseek"] { read(p, providers::driver(p).unwrap_or_else(|| panic!("{p}")).driver.env(&a)) }
    read("agy's own CLI", providers::agy::AgyDriver::with_cli("/x/agy").env(&a)); for x in &refs { read("the wrapper", gen::wrapper(x, &c).2) }
    assert_eq!(found, gen::KEY_VARS.iter().map(|k| k.to_string()).collect(), "the list names what is really set, and all of it");
    for id in ["mine", "project-mine"] {
        let cmd = server_cmd(id, &json!({"command":"x","args":[],"env":[["OWN","1"]]})); let env: std::collections::HashMap<_, _> = cmd.get_envs().collect();
        assert_eq!(env.get(std::ffi::OsStr::new("OWN")), Some(&Some(std::ffi::OsStr::new("1"))));
        // a command that starts from an empty environment has nothing to take out
        if id == "mine" { for k in gen::KEY_VARS { assert_eq!(env.get(std::ffi::OsStr::new(k)), Some(&None), "{k}") } } else { assert!(gen::KEY_VARS.iter().all(|k| !matches!(env.get(std::ffi::OsStr::new(k)), Some(Some(_))))) }
    }
}

/// Run by the test below in a process of its own (the copy switch is read once): on a copy the hub's client never connects, and agents get the service's own address as before.
#[tokio::test(flavor = "multi_thread")] async fn copy_probe() {
    if std::env::var("BP_PARTS_COPY_PROBE").is_err() { return }
    let up = Service::start(How::Json).await;
    let r = crate::mcpx::remote::Remote::new(&format!("http://127.0.0.1:{}/mcp", up.port)).unwrap().ask("tools/call", json!({"name":"jlc_search"})).await;
    let given = crate::mcpx::svc::launch(T1, "claude", "http://127.0.0.1:4000/mcp/t1.9?k=K", "", false).await.parts;
    if crate::copy::on() { assert!(r.as_ref().is_err_and(|e| e.to_string().contains("BACKPLANE_COPY")), "{r:?}"); assert_eq!(up.conns.load(SeqCst), 0); assert_eq!(given, crate::mcpx::gen::PCBPARTS) }
    else { assert!(r.is_ok(), "{r:?}"); assert_eq!(up.conns.load(SeqCst), 1); assert_eq!(given, "http://127.0.0.1:4000/mcp/t1.9/parts?k=K") }
}
#[test] fn a_hub_on_a_copy_asks_the_service_nothing() {
    for copy in [true, false] {
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, std::env::current_exe().unwrap());
        c.args(["agents::tests::parts::copy_probe", "--exact", "--nocapture", "--test-threads=1"]).env("BP_PARTS_COPY_PROBE", "1");
        for k in ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY", "NODE_EXTRA_CA_CERTS"] { c.env_remove(k); }
        if copy { c.env("BACKPLANE_COPY", "1"); } else { c.env_remove("BACKPLANE_COPY"); }
        let o = c.output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("copy_probe ... ok"), "copy={copy}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
}
