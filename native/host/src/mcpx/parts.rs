//! The built-in parts search (pcbparts) as agents reach it: at the hub's own address (`/mcp/<thread>.<gen>/parts`, the thread's own key). What a
//! program asks at its start is answered from a saved copy of the service's list, so a slow or silent service holds no agent up; only a call of
//! one of its tools goes out, to one fixed address, through one shared client (remote.rs).
//!
//! The list ships with the app (pcbparts.json), is kept in `<home>/mcp/pcbparts.json` and asked again in the background. A process keeps the
//! list it was started with. `mcp.pcbparts.direct` = `on` gives agents the service's own address again, from each one's next start.
use super::remote::{Answer, Fail, Item, Remote};
use crate::agents::{mcp::{error, result}, Agents};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet, VecDeque}, path::PathBuf, sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Arc, Mutex, OnceLock}, time::{Duration, Instant}};
use tokio::{io::AsyncWriteExt, net::TcpStream, sync::{Notify, Semaphore}};

/// `on`: agents get the service's own address, as before this file was there. Read at every start of an agent.
pub const DIRECT_KEY: &str = "mcp.pcbparts.direct";
const SHIPPED: &str = include_str!("pcbparts.json");
const VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
/// The list is asked again when it is this old, at most this often while the service fails, and this often when a call says a tool is unknown.
const OLD_S: u64 = 6 * 3600;
const RETRY: Duration = Duration::from_secs(30 * 60);
const RETRY_UNKNOWN: Duration = Duration::from_secs(10 * 60);
/// Calls out at once, for all threads and for one: a service that hangs never takes the hub's connections.
const CALLS: usize = 64;
const CALLS_THREAD: usize = 16;
const PINS: usize = 1024;
const OFF: &str = "Parts search is turned off (Settings > Agents > MCP servers).";
const NO_NET: &str = "Parts search is not available: this thread's network is turned off (Settings > Agents > Sandbox).";

/// The list as the service gave it.
#[derive(Debug)]
pub struct List { at: u64, url: String, about: Value, tools: Vec<Value>, names: HashSet<String> }
impl List {
    /// A list good enough to give to an agent, else None: nothing empty, unnamed, double or without a schema ever takes a good one's place.
    fn of(at: u64, url: &str, about: Value, tools: Vec<Value>) -> Option<List> {
        if !about["capabilities"]["tools"].is_object() || about["serverInfo"]["name"].as_str().map_or(true, str::is_empty) || tools.is_empty() || tools.len() > 256 { return None }
        let mut names = HashSet::new();
        for t in &tools {
            let n = t["name"].as_str().filter(|n| !n.is_empty() && n.len() <= 64 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))?;
            if !t["inputSchema"].is_object() || !names.insert(n.to_string()) { return None }
        }
        Some(List { at, url: url.into(), about, tools, names })
    }
    fn parse(text: &str) -> Option<List> {
        let v: Value = serde_json::from_str(text).ok()?;
        List::of(v["at"].as_u64()?, v["url"].as_str()?, v["about"].clone(), v["tools"].as_array()?.clone())
    }
    fn text(&self) -> String { json!({"at": self.at, "url": self.url, "about": self.about, "tools": self.tools}).to_string() }
}

/// How the service last answered the hub: for its card, which tells of the service and not of the copy.
#[derive(Clone, Debug, Default)]
struct Seen { ok: u64, bad: u64, why: String, told: u64 }

#[derive(Default)]
struct Pins { by: HashMap<String, Arc<List>>, order: VecDeque<String> }

pub struct Parts {
    file: PathBuf, latest: Mutex<Arc<List>>, pins: Mutex<Pins>, remote: Mutex<Option<(String, Arc<Remote>)>>, seen: Mutex<Seen>,
    asking: AtomicBool, asked: Mutex<Option<Instant>>, calls: Arc<Semaphore>, by_thread: Mutex<HashMap<String, usize>>, waiting: Mutex<HashMap<(String, String), (u64, Arc<Notify>)>>, n: AtomicU64,
    #[cfg(test)] pub to: Mutex<String>,
}

/// The parts server's address in an agent's config: ours for the process whose Backplane address is `own`, None where there is none to make it from.
pub fn local(own: &str) -> Option<String> {
    let (u, q) = own.split_once('?').map_or((own, None), |(u, q)| (u, Some(q)));
    if !u.starts_with("http://127.0.0.1:") || !u.contains("/mcp/") { return None }
    Some(match q { Some(q) => format!("{u}/parts?{q}"), None => format!("{u}/parts") })
}
/// What an agent is given for the parts server: nothing when it is off, the service's own address when that is asked for or ours cannot be made.
pub fn address(on: bool, direct: bool, own: &str) -> String {
    if !on { return String::new() }
    local(own).filter(|_| !direct).unwrap_or_else(|| super::gen::PCBPARTS.into())
}
/// Keep the agent's own HTTP route available with proxy or Node CA settings.
/// The hub can use CONNECT for its own requests, but the proxy may refuse it.
const OWN_WAY: [&str; 5] = ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY", "NODE_EXTRA_CA_CERTS"];
pub fn own_way(env: &dyn Fn(&str) -> Option<String>) -> bool { OWN_WAY.iter().any(|k| env(k).is_some_and(|v| !v.trim().is_empty())) }

struct Held<'a> { p: &'a Parts, thread: String, key: (String, String), n: u64 }
impl Drop for Held<'_> {
    fn drop(&mut self) {
        let mut t = self.p.by_thread.lock().unwrap();
        if let Some(n) = t.get_mut(&self.thread) { *n -= 1; if *n == 0 { t.remove(&self.thread); } }
        let mut w = self.p.waiting.lock().unwrap(); if w.get(&self.key).is_some_and(|x| x.0 == self.n) { w.remove(&self.key); }
    }
}

/// A tool's result that says why there is none: every program shows it to its model.
fn said(id: &Value, why: &str) -> Value { result(id, json!({"content":[{"type":"text","text":why}],"isError":true})) }
fn unknown(m: &Value) -> bool {
    matches!(m["error"]["code"].as_i64(), Some(-32601 | -32602)) || (m["result"]["isError"] == true && m["result"]["content"][0]["text"].as_str().is_some_and(|t| t.to_ascii_lowercase().starts_with("unknown tool")))
}
async fn send(s: &mut TcpStream, status: &str, body: &str, close: bool) -> std::io::Result<()> {
    s.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-cache\r\n{}\r\n{body}", body.len(), conn(close)).as_bytes()).await
}
fn conn(close: bool) -> &'static str { if close { "Connection: close\r\n" } else { "Connection: keep-alive\r\nKeep-Alive: timeout=55\r\n" } }
async fn chunk(s: &mut TcpStream, b: &str) -> std::io::Result<()> { s.write_all(format!("{:x}\r\n{b}\r\n", b.len()).as_bytes()).await }
fn event(m: &Value) -> String { format!("event: message\ndata: {m}\n\n") }

impl Parts {
    pub fn shipped() -> Arc<List> { static L: OnceLock<Arc<List>> = OnceLock::new(); L.get_or_init(|| Arc::new(List::parse(SHIPPED).expect("the shipped parts list"))).clone() }
    /// Reads the kept list (off the async threads). One that is damaged, of another address or older than the app's own is passed over.
    pub fn load(home: &std::path::Path) -> Parts {
        let file = home.join("mcp").join("pcbparts.json");
        let ship = Parts::shipped();
        let kept = std::fs::read_to_string(&file).ok().and_then(|t| List::parse(&t)).filter(|l| l.url == Parts::service() && (l.at > ship.at || l.url != ship.url));
        Parts { file, latest: Mutex::new(kept.map_or(ship, Arc::new)), pins: Mutex::default(), remote: Mutex::default(), seen: Mutex::default(), asking: AtomicBool::new(false), asked: Mutex::default(),
            calls: Arc::new(Semaphore::new(CALLS)), by_thread: Mutex::default(), waiting: Mutex::default(), n: AtomicU64::new(0), #[cfg(test)] to: Mutex::new(Parts::service()) }
    }
    /// The one address calls go to. A test never reaches the real one.
    fn service() -> String { if cfg!(test) { "http://127.0.0.1:9/mcp".into() } else { crate::files::kicad::parts::url() } }
    #[cfg(not(test))] fn url(&self) -> String { Parts::service() }
    #[cfg(test)] fn url(&self) -> String { self.to.lock().unwrap().clone() }
    fn remote(&self) -> Result<Arc<Remote>, Fail> {
        let url = self.url(); let mut r = self.remote.lock().unwrap();
        if let Some((u, c)) = r.as_ref() { if *u == url { return Ok(c.clone()) } }
        let c = Remote::new(&url).ok_or_else(|| Fail::Net("its address is not one".into()))?;
        *r = Some((url, c.clone())); Ok(c)
    }
    #[cfg(test)] pub fn now(&self) -> Value { json!(self.latest().tools) }
    #[cfg(test)] pub fn busy(&self) -> bool { self.asking.load(Relaxed) }
    fn latest(&self) -> Arc<List> { self.latest.lock().unwrap().clone() }

    /// The list of the process `seg`: the one it was first given while it runs, the latest at its start.
    fn pinned(&self, seg: &str, start: bool) -> Arc<List> {
        let now = self.latest(); let mut p = self.pins.lock().unwrap();
        if !start { return p.by.get(seg).cloned().unwrap_or(now) }
        if p.by.insert(seg.into(), now.clone()).is_none() { p.order.push_back(seg.into()); }
        while p.order.len() > PINS { if let Some(k) = p.order.pop_front() { p.by.remove(&k); } }
        now
    }

    /// For the card: (when it last answered, when it last failed, how).
    pub fn seen(&self) -> Value { let s = self.seen.lock().unwrap(); json!({"ok": s.ok, "bad": s.bad, "why": s.why}) }
    fn note(&self, r: Result<(), &Fail>) {
        let now = super::svc::now_s();
        let tell = { let mut s = self.seen.lock().unwrap(); let was = s.bad > s.ok;
            // an answer that is an HTTP error below 500 (too many calls) is an answer: the service is there
            match r { Ok(()) | Err(Fail::Http(..=499, ..)) => { s.ok = now; s.bad = 0; s.why.clear() } Err(e) => { s.bad = now.max(s.ok + 1); s.why = e.to_string().chars().take(120).collect() } }
            let tell = was != (s.bad > s.ok) || now.saturating_sub(s.told) > 600; if tell { s.told = now } tell };
        if tell { if let Some(m) = super::svc::get() { tokio::spawn(async move { m.publish().await }); } }
    }

    /// Asks the service for its list again, in the background, when it is time to. Nobody waits for it.
    fn freshen(self: &Arc<Self>, unknown: bool) {
        if crate::copy::on() { return }
        let l = self.latest(); let now = super::svc::now_s();
        if !unknown && l.url == self.url() && now.abs_diff(l.at) < OLD_S { return }
        { let mut a = self.asked.lock().unwrap(); if a.is_some_and(|t| t.elapsed() < if unknown { RETRY_UNKNOWN } else { RETRY }) { return } if self.asking.swap(true, Relaxed) { return } *a = Some(Instant::now()); }
        let me = self.clone();
        tokio::spawn(async move {
            let r = tokio::time::timeout(Duration::from_secs(60), me.ask()).await.unwrap_or_else(|_| Err(Fail::Net("no answer in 60 s".into())));
            me.note(r.as_ref().map(|_| ()));
            if let Ok(Some(l)) = r {
                let (file, text, l) = (me.file.clone(), l.text(), Arc::new(l));
                *me.latest.lock().unwrap() = l;
                let _ = tokio::task::spawn_blocking(move || { let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file)); let tmp = file.with_extension("json.new"); if std::fs::write(&tmp, text).is_ok() { let _ = crate::plat::fs::rename(&tmp, &file); } }).await;
            }
            me.asking.store(false, Relaxed);
        });
    }
    /// The service's list now; None when what came is not one to use.
    async fn ask(&self) -> Result<Option<List>, Fail> {
        let (url, r) = (self.url(), self.remote()?);
        let about = r.about().await?;
        let (mut tools, mut next) = (vec![], json!({}));
        for _ in 0..20 {
            let m = r.ask("tools/list", next).await?;
            let Some(t) = m["result"]["tools"].as_array() else { return Ok(None) };
            tools.extend(t.iter().cloned());
            match m["result"]["nextCursor"].as_str() { Some(c) => next = json!({"cursor": c}), None => return Ok(List::of(super::svc::now_s(), &url, about, tools)) }
        }
        Ok(None)
    }

    async fn on(ag: &Option<Arc<Agents>>) -> bool { match ag { Some(a) => super::svc::parts_on(&a.hub, &a.hub.cfg.home).await, None => false } }

    /// One message from the program of `seg` (its key has been checked), answered on its connection. Err: the connection is of no more use.
    pub async fn serve(self: &Arc<Self>, ag: Option<Arc<Agents>>, seg: &str, body: &str, s: &mut TcpStream, close: bool) -> std::io::Result<()> {
        let Ok(o) = serde_json::from_str::<Value>(body) else { return send(s, "200 OK", &error(&Value::Null, -32700, "parse error").to_string(), close).await };
        let id = o.get("id").cloned().unwrap_or(Value::Null);
        let method = o["method"].as_str().unwrap_or("");
        if o.get("id").is_none() || method.is_empty() {
            if method == "notifications/cancelled" { if let Some((_, n)) = self.waiting.lock().unwrap().get(&(seg.to_string(), o["params"]["requestId"].to_string())) { n.notify_one() } }
            return send(s, "202 Accepted", "", close).await
        }
        let (thread, gen) = seg.split_once('.').unwrap_or((seg, ""));
        let r = match method {
            "initialize" => {
                // the same process asking again (a connection made anew) keeps its list
                let again = ag.as_ref().is_some_and(|a| !gen.is_empty() && a.gen_of(thread).as_deref() == Some(gen)) && self.pins.lock().unwrap().by.contains_key(seg);
                let l = self.pinned(seg, !again);
                if Parts::on(&ag).await { if let Some(ag) = &ag { if !crate::agents::sandbox::net_off(ag, thread).await { self.freshen(false) } } }
                let mut a = l.about.clone();
                if let Some(v) = o["params"]["protocolVersion"].as_str().filter(|v| VERSIONS.contains(v)) { a["protocolVersion"] = json!(v) }
                result(&id, a)
            }
            "tools/list" => result(&id, json!({"tools": if Parts::on(&ag).await { self.pinned(seg, false).tools.clone() } else { vec![] }})),
            // the service has none of these; a copy could not open one either
            "prompts/list" => result(&id, json!({"prompts": []})),
            "resources/list" => result(&id, json!({"resources": []})),
            "resources/templates/list" => result(&id, json!({"resourceTemplates": []})),
            "ping" => result(&id, json!({})),
            "tools/call" => return self.call(ag, thread, seg, &id, &o["params"], s, close).await,
            m => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found","data":m}}),
        };
        send(s, "200 OK", &r.to_string(), close).await
    }

    async fn call(self: &Arc<Self>, ag: Option<Arc<Agents>>, thread: &str, seg: &str, id: &Value, p: &Value, s: &mut TcpStream, close: bool) -> std::io::Result<()> {
        let name = p["name"].as_str().unwrap_or("");
        let no = |why: &str| said(id, why).to_string();
        if ag.is_some() && !Parts::on(&ag).await { return send(s, "200 OK", &no(OFF), close).await }
        let Some(ag) = ag else { return send(s, "200 OK", &no("The hub is stopping: nothing was asked."), close).await };
        if crate::agents::sandbox::net_off(&ag, thread).await { return send(s, "200 OK", &no(NO_NET), close).await }
        if !self.pinned(seg, false).names.contains(name) && !self.latest().names.contains(name) {
            self.freshen(true);
            return send(s, "200 OK", &no(&format!("Unknown tool: '{}'", name.chars().take(64).collect::<String>())), close).await
        }
        let busy = "Too many parts calls are waiting for the service: try again when some have ended.";
        let Ok(_permit) = self.calls.clone().try_acquire_owned() else { return send(s, "200 OK", &no(busy), close).await };
        let note = Arc::new(Notify::new());
        let held = { let mut t = self.by_thread.lock().unwrap(); let n = t.entry(thread.into()).or_default(); *n += 1; let n = *n; drop(t);
            let h = Held { p: self, thread: thread.into(), key: (seg.into(), id.to_string()), n: self.n.fetch_add(1, Relaxed) };
            (h, n) };
        if held.1 > CALLS_THREAD { return send(s, "200 OK", &no(busy), close).await }
        // only a call that goes out can be cancelled: a refused one must not take the place of a running one with its id
        self.waiting.lock().unwrap().insert(held.0.key.clone(), (held.0.n, note.clone()));
        let r = match self.remote() { Ok(r) => r, Err(e) => return send(s, "200 OK", &no(&failed(&e)), close).await };

        // the tool and its arguments, and nothing else of what the program sends along (its own ids, the folder it works in)
        let up = r.id(); let token = p["_meta"].get("progressToken").cloned();
        let mut q = json!({"name": name});
        if let Some(a) = p.get("arguments") { q["arguments"] = a.clone() }
        if token.is_some() { q["_meta"] = json!({"progressToken": up}) }
        let msg = json!({"jsonrpc":"2.0","id":up,"method":"tools/call","params":q});

        let gone = || { let r = r.clone(); tokio::spawn(async move { r.cancelled(up).await }); };
        let stopped = error(id, -32800, "cancelled").to_string();
        let mut a: Answer = tokio::select! {
            a = r.open(&msg) => match a { Ok(a) => a, Err(e) => { self.note(Err(&e)); return send(s, "200 OK", &no(&failed(&e)), close).await } },
            _ = hung_up(s) => { gone(); return Err(std::io::ErrorKind::ConnectionAborted.into()) }
            _ = note.notified() => { gone(); return send(s, "200 OK", &stopped, close).await }
        };
        // an event stream is passed on as one, from its first byte: a program that waits only so long for an answer to begin sees what it saw before
        let stream = a.stream;
        if stream { s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nTransfer-Encoding: chunked\r\n{}\r\n", conn(close)).as_bytes()).await? }
        let last = loop {
            let next = tokio::select! { n = a.next() => n, _ = hung_up(s) => { gone(); return Err(std::io::ErrorKind::ConnectionAborted.into()) } _ = note.notified() => { gone(); break stopped } };
            match next {
                Ok(Some(Item::Msg(mut m))) => {
                    if m.get("method").is_none() && m["id"] == up {
                        self.note(Ok(())); if unknown(&m) { self.freshen(true) }
                        m["id"] = id.clone(); let r = r.clone(); tokio::spawn(async move { r.finish(a).await }); break m.to_string()
                    }
                    if m.get("id").is_some() || m["method"].is_null() || !stream { continue } // a question of the server's own: it was told we answer none
                    if m["params"]["progressToken"] == up { if let Some(t) = &token { m["params"]["progressToken"] = t.clone() } }
                    chunk(s, &event(&m)).await?
                }
                Ok(Some(Item::Alive)) => if stream { chunk(s, ": \n\n").await? },
                Ok(None) => { let e = Fail::Net("its answer ended before the result".into()); self.note(Err(&e)); break no(&failed(&e)) }
                Err(e) => { self.note(Err(&e)); break no(&failed(&e)) }
            }
        };
        if !stream { return send(s, "200 OK", &last, close).await }
        chunk(s, &format!("event: message\ndata: {last}\n\n")).await?;
        s.write_all(b"0\r\n\r\n").await
    }
}
fn failed(e: &Fail) -> String { match e { Fail::Net(e) => format!("The parts service could not be reached: {e}."), e => format!("The parts service did not take the call: {e}") } }
async fn hung_up(s: &mut TcpStream) { crate::agents::mcp::disconnected(s).await }
