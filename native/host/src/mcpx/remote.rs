//! A small client for one remote MCP server over streamable HTTP, for calls the hub makes itself: connections kept and reused, one session shared
//! by all callers, answers as plain JSON or as an event stream. It says nothing about who is asking: a generic client name and no id of ours.
//!
//! A request is never repeated on a guess. The one exception is the server's own word that it does not know the session: the call has not run then,
//! so a new session is opened and the call is sent once more. A caller that goes away drops its future, and with it its connection.
use serde_json::{json, Value};
use std::{sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc, Mutex}, time::{Duration, Instant, SystemTime}};
use tokio::{io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt}, net::TcpStream};

pub const PROTO: &str = "2025-06-18";
const CLIENT: &str = "mcp-client";
const DIAL: Duration = Duration::from_secs(10);
/// The most a session's opening may take: a silent server costs a caller this, not its own whole limit.
const OPEN: Duration = Duration::from_secs(15);
/// No byte at all for this long: the connection is taken for dead (the caller's own limit is normally far shorter, and ends the call by hanging up).
const SILENT: Duration = Duration::from_secs(600);
const MAX_ANSWER: usize = 32 << 20;
const MAX_HEAD: usize = 64 << 10;
/// A kept connection is used again within this time (by the wall clock too: a laptop that slept has dead ones).
const KEEP: Duration = Duration::from_secs(50);
const KEEP_N: usize = 8;

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
type Conn = Box<dyn Io>;

#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// It was not reached, or the connection broke: in words.
    Net(String),
    /// It answered with an HTTP error: the status, the seconds it asks to wait, the start of its body.
    Http(u16, Option<u64>, String),
}
impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Net(e) => f.write_str(e),
            Fail::Http(c, wait, body) => {
                write!(f, "it answered HTTP {c}")?;
                if let Some(s) = wait { write!(f, ", try again in {s} s")? }
                if !body.is_empty() { write!(f, ": {body}")? }
                Ok(())
            }
        }
    }
}
fn net(e: impl std::fmt::Display) -> Fail { Fail::Net(e.to_string()) }

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self { net(e) }
}

struct Addr { tls: bool, host: String, port: u16, authority: String, path: String }
fn parse(url: &str) -> Option<Addr> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") { (true, r) } else { (false, url.strip_prefix("http://")?) };
    let (auth, path) = match rest.find('/') { Some(i) => (&rest[..i], &rest[i..]), None => (rest, "/") };
    if auth.is_empty() || auth.contains('@') || url.contains(|c: char| c.is_ascii_control() || c == ' ') { return None }
    let bare = |h: &str| h.trim_start_matches('[').trim_end_matches(']').to_string();
    let (host, port) = match auth.rsplit_once(':') { Some((h, p)) if !p.ends_with(']') => (bare(h), p.parse().ok()?), _ => (bare(auth), if tls { 443 } else { 80 }) };
    Some(Addr { tls, host, port, authority: auth.into(), path: path.into() })
}

#[derive(Default)]
struct Session { ready: bool, id: String, tries: u64, failed: Option<Fail> }

pub struct Remote { at: Addr, idle: Mutex<Vec<(Conn, Instant, SystemTime)>>, session: tokio::sync::Mutex<Session>, tries: AtomicU64, next: AtomicU64 }

/// What an answer's body gives, piece by piece.
#[derive(Debug, PartialEq)]
pub enum Item { Msg(Value), /** an event stream's comment: the server is still at work */ Alive }

enum Frame { Length(usize), Chunked, Close, Done }

/// An answer whose body is still coming.
pub struct Answer { conn: Conn, raw: Vec<u8>, frame: Frame, body: Vec<u8>, pub stream: bool, got: usize, reuse: bool, ended: bool, /** the body up to here holds no whole event */ seen: usize }

struct Head { code: u16, stream: bool, session: String, retry: Option<u64>, frame: Frame, reuse: bool }

impl Remote {
    pub fn new(url: &str) -> Option<Arc<Remote>> {
        Some(Arc::new(Remote { at: parse(url)?, idle: Mutex::default(), session: Default::default(), tries: AtomicU64::new(0), next: AtomicU64::new(1) }))
    }
    /// An id for a request, never used twice on this client (callers' own ids would clash in a shared session).
    pub fn id(&self) -> u64 { self.next.fetch_add(1, Relaxed) }

    async fn dial(&self) -> Result<Conn, Fail> {
        if crate::copy::on() { return Err(net("a hub on a copied log (BACKPLANE_COPY=1) asks no one outside")) } // the one place a connection is made (docs/COPY-GUARD.md)
        let direct = async {
            let mut to: Vec<_> = tokio::net::lookup_host((self.at.host.as_str(), self.at.port)).await.map_err(net)?.collect();
            // the two address families in turn, a quarter second apart: a broken IPv6 route costs that, not the whole limit
            if let Some(first) = to.first().copied() {
                let (a, b): (Vec<_>, Vec<_>) = to.iter().copied().partition(|x| x.is_ipv4() == first.is_ipv4());
                to = (0..a.len().max(b.len())).flat_map(|i| [a.get(i).copied(), b.get(i).copied()]).flatten().take(6).collect();
            }
            let mut set = tokio::task::JoinSet::new();
            for (i, a) in to.into_iter().enumerate() { set.spawn(async move { tokio::time::sleep(Duration::from_millis(250) * i as u32).await; TcpStream::connect(a).await }); }
            let mut last = net("the name has no address");
            let tcp = loop { match set.join_next().await { Some(Ok(Ok(s))) => break s, Some(Ok(Err(e))) => last = net(e), Some(Err(_)) => {} None => return Err(last) } };
            Ok::<_, Fail>(tcp)
        };
        // Only establish the connection here. Send the POST once, on the winner.
        let handshake = |tcp| async move {
            if !self.at.tls { return Ok(Box::new(tcp) as Conn) }
            let cfg = tokio::task::spawn_blocking(crate::net::peerws::default_tls_config).await.map_err(net)?;
            let name = rustls::pki_types::ServerName::try_from(self.at.host.clone()).map_err(net)?;
            Ok(Box::new(tokio_rustls::TlsConnector::from(cfg).connect(name, tcp).await.map_err(net)?) as Conn)
        };
        let proxy = crate::net::proxy::configured(&self.at.host, self.at.tls);
        crate::net::proxy::dial(&self.at.host, self.at.port, proxy, DIAL, direct, handshake).await
    }

    /// A kept connection the server has not closed meanwhile, else a new one.
    async fn conn(&self) -> Result<Conn, Fail> {
        loop {
            let Some((mut c, at, wall)) = self.idle.lock().unwrap().pop() else { return self.dial().await };
            if at.elapsed() > KEEP || wall.elapsed().map_or(true, |d| d > KEEP) { continue }
            // nothing may come on an idle connection: an end, an error or a stray byte means it is of no more use
            if tokio::time::timeout(Duration::ZERO, c.read(&mut [0u8; 1])).await.is_err() { return Ok(c) }
        }
    }
    fn keep(&self, c: Conn) { let mut v = self.idle.lock().unwrap(); if v.len() < KEEP_N { v.push((c, Instant::now(), SystemTime::now())) } }

    /// One POST, sent once. The head has come when this returns.
    async fn post(&self, session: &str, body: &[u8]) -> Result<(Head, Answer), Fail> {
        let mut c = self.conn().await?;
        let mut h = format!("POST {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {CLIENT}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: {PROTO}\r\nContent-Length: {}\r\n", self.at.path, self.at.authority, body.len());
        if !session.is_empty() { h.push_str(&format!("Mcp-Session-Id: {session}\r\n")) }
        h.push_str("\r\n");
        let mut out = h.into_bytes(); out.extend_from_slice(body);
        let sent = async { c.write_all(&out).await?; c.flush().await };
        tokio::time::timeout(SILENT, sent).await.map_err(|_| net("it takes no data"))?.map_err(net)?;
        let mut raw = vec![];
        let mut head = loop {
            if let Some((h, n)) = head(&raw)? { raw.drain(..n); if h.code >= 200 { break h } else { continue } }
            if raw.len() > MAX_HEAD { return Err(net("its answer has no end of headers")) }
            if read(&mut c, &mut raw).await? == 0 { return Err(net("it closed the connection without an answer")) }
        };
        let frame = std::mem::replace(&mut head.frame, Frame::Done);
        let a = Answer { conn: c, raw, frame, body: vec![], stream: head.stream, got: 0, reuse: head.reuse, ended: false, seen: 0 };
        Ok((head, a))
    }

    /// The session's id ("" for a server that keeps none), opened when there is none yet. Callers that waited for an attempt that failed share its answer.
    async fn session(&self) -> Result<String, Fail> {
        let seen = self.tries.load(Relaxed);
        let mut s = self.session.lock().await;
        if s.ready { return Ok(s.id.clone()) }
        if s.tries > seen { if let Some(e) = &s.failed { return Err(e.clone()) } }
        let r = tokio::time::timeout(OPEN, self.initialize()).await.unwrap_or_else(|_| Err(net(format!("no answer in {} s", OPEN.as_secs()))));
        s.tries = self.tries.fetch_add(1, Relaxed) + 1;
        match r {
            Ok((id, _)) => { s.ready = true; s.id = id.clone(); s.failed = None; Ok(id) }
            Err(e) => { s.failed = Some(e.clone()); Err(e) }
        }
    }
    async fn initialize(&self) -> Result<(String, Value), Fail> {
        let id = self.id();
        let (h, a) = self.post("", json!({"jsonrpc":"2.0","id":id,"method":"initialize","params":{"protocolVersion":PROTO,"capabilities":{},"clientInfo":{"name":CLIENT,"version":"1"}}}).to_string().as_bytes()).await?;
        let m = self.whole(&h, a, id).await?;
        if !m["result"].is_object() { return Err(net(format!("it refused the session: {}", m["error"]["message"].as_str().unwrap_or("no result")))) }
        let (h2, a2) = self.post(&h.session, br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await?;
        if h2.code < 300 { self.finish(a2).await; }
        Ok((h.session, m["result"].clone()))
    }
    /// The server's own words about itself, asked now. The session opened for it becomes the shared one; no call waits for this.
    pub async fn about(&self) -> Result<Value, Fail> {
        let (id, about) = tokio::time::timeout(OPEN, self.initialize()).await.unwrap_or_else(|_| Err(net(format!("no answer in {} s", OPEN.as_secs()))))?;
        let mut s = self.session.lock().await; s.ready = true; s.id = id; s.failed = None; Ok(about)
    }

    /// Sends one request in the shared session; its answer comes piece by piece.
    pub async fn open(&self, msg: &Value) -> Result<Answer, Fail> {
        let body = msg.to_string();
        let mut again = false;
        loop {
            let sid = self.session().await?;
            let (h, mut a) = self.post(&sid, body.as_bytes()).await?;
            if (200..300).contains(&h.code) { return Ok(a) }
            let text = tokio::time::timeout(Duration::from_secs(10), a.text(4096)).await.unwrap_or_default();
            let lost = !sid.is_empty() && (h.code == 404 || (h.code == 400 && text.to_ascii_lowercase().contains("session")));
            if lost {
                let mut s = self.session.lock().await;
                if s.ready && s.id == sid { *s = Session { tries: s.tries, ..Default::default() } }
                drop(s);
                if !again { again = true; continue }
            }
            let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
            return Err(Fail::Http(h.code, h.retry, line))
        }
    }
    /// One request and its whole answer (the JSON-RPC message with its id).
    pub async fn ask(&self, method: &str, params: Value) -> Result<Value, Fail> {
        let id = self.id();
        let a = self.open(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).await?;
        self.until(a, id).await
    }
    async fn whole(&self, h: &Head, mut a: Answer, id: u64) -> Result<Value, Fail> {
        if !(200..300).contains(&h.code) { return Err(Fail::Http(h.code, h.retry, a.text(300).await)) }
        self.until(a, id).await
    }
    async fn until(&self, mut a: Answer, id: u64) -> Result<Value, Fail> {
        loop { match a.next().await? {
            Some(Item::Msg(m)) if m["id"] == id && m.get("method").is_none() => { self.finish(a).await; return Ok(m) }
            Some(_) => {}
            None => return Err(net("its answer ended before the result")),
        } }
    }
    /// The answer is in hand: what is left of its body is read (it is a few bytes) and the connection kept. One that does not end soon is dropped.
    pub async fn finish(&self, mut a: Answer) {
        let end = async { while a.fill().await? {} Ok::<(), Fail>(()) };
        if matches!(tokio::time::timeout(Duration::from_millis(500), end).await, Ok(Ok(()))) && a.reuse && a.raw.is_empty() { self.keep(a.conn) }
    }
    /// Tells the server that a request's answer is no longer wanted. Only a server that keeps sessions can know which one is meant.
    pub async fn cancelled(&self, id: u64) {
        let sid = { let Ok(s) = self.session.try_lock() else { return }; if !s.ready || s.id.is_empty() { return } s.id.clone() };
        let body = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}).to_string();
        let _ = tokio::time::timeout(Duration::from_secs(5), async { if let Ok((_, a)) = self.post(&sid, body.as_bytes()).await { self.finish(a).await } }).await;
    }
}

async fn read(c: &mut Conn, to: &mut Vec<u8>) -> Result<usize, Fail> {
    let mut b = [0u8; 16 << 10];
    let n = tokio::time::timeout(SILENT, c.read(&mut b)).await.map_err(|_| net(format!("nothing came for {} s", SILENT.as_secs())))?.map_err(net)?;
    to.extend_from_slice(&b[..n]); Ok(n)
}

/// A whole response head in `raw` and its length, None while more is to come.
fn head(raw: &[u8]) -> Result<Option<(Head, usize)>, Fail> {
    let mut hs = [httparse::EMPTY_HEADER; 96]; let mut r = httparse::Response::new(&mut hs);
    let n = match r.parse(raw) { Ok(httparse::Status::Complete(n)) => n, Ok(_) => return Ok(None), Err(e) => return Err(net(format!("its answer is not HTTP ({e})"))) };
    let get = |k: &str| r.headers.iter().find(|h| h.name.eq_ignore_ascii_case(k)).and_then(|h| std::str::from_utf8(h.value).ok()).map(str::trim).unwrap_or("");
    let code = r.code.unwrap_or(0);
    let frame = if code < 200 || code == 204 || code == 304 { Frame::Done }
        else if get("transfer-encoding").to_ascii_lowercase().contains("chunked") { Frame::Chunked }
        else { match get("content-length") { "" => Frame::Close, v => match v.parse() { Ok(0) => Frame::Done, Ok(n) => Frame::Length(n), Err(_) => return Err(net("its answer has a bad length")) } } };
    // a session id goes back into a header: only what the protocol allows in one
    let session = Some(get("mcp-session-id")).filter(|s| s.len() <= 512 && s.bytes().all(|b| (0x21..=0x7e).contains(&b))).unwrap_or("").to_string();
    let reuse = r.version == Some(1) && !get("connection").eq_ignore_ascii_case("close") && !matches!(frame, Frame::Close);
    Ok(Some((Head { code, stream: get("content-type").to_ascii_lowercase().starts_with("text/event-stream"), session, retry: get("retry-after").parse().ok(), frame, reuse }, n)))
}

impl Answer {
    /// Moves what has come from the wire into the body; false at the body's end. Safe to drop at any wait: nothing read is lost.
    async fn fill(&mut self) -> Result<bool, Fail> {
        loop {
            let before = self.body.len();
            match self.frame {
                Frame::Done => return Ok(false),
                Frame::Close => { self.body.append(&mut self.raw) }
                Frame::Length(n) => { let k = n.min(self.raw.len()); self.body.extend(self.raw.drain(..k)); self.frame = if n == k { Frame::Done } else { Frame::Length(n - k) } }
                Frame::Chunked => if let Some(i) = self.raw.windows(2).position(|w| w == b"\r\n") {
                    let line = std::str::from_utf8(&self.raw[..i]).ok().map(|l| l.split(';').next().unwrap_or("").trim().to_string()).unwrap_or_default();
                    let size = usize::from_str_radix(&line, 16).ok().filter(|n| *n <= MAX_ANSWER).ok_or_else(|| net("its answer is cut wrongly"))?;
                    if size == 0 { // the end, and trailers we do not read
                        if self.raw[i..].starts_with(b"\r\n\r\n") { self.raw.drain(..i + 4); self.frame = Frame::Done; continue }
                        if self.raw.windows(4).any(|w| w == b"\r\n\r\n") { self.raw.clear(); self.reuse = false; self.frame = Frame::Done; continue }
                    } else if self.raw.len() >= i + 2 + size + 2 {
                        if &self.raw[i + 2 + size..i + 4 + size] != b"\r\n" { return Err(net("its answer is cut wrongly")) }
                        self.body.extend_from_slice(&self.raw[i + 2..i + 2 + size]); self.raw.drain(..i + 4 + size);
                    }
                },
            }
            let came = self.body.len() - before;
            if came > 0 { self.got += came; if self.got > MAX_ANSWER { return Err(net("its answer is too large")) } return Ok(true) }
            if matches!(self.frame, Frame::Done) { continue }
            if read(&mut self.conn, &mut self.raw).await? == 0 {
                if matches!(self.frame, Frame::Close) { self.frame = Frame::Done; continue }
                return Err(net("the connection broke in the middle of its answer"))
            }
        }
    }
    /// The start of the body as text (an error's words).
    async fn text(&mut self, max: usize) -> String { while self.body.len() < max && matches!(self.fill().await, Ok(true)) {} String::from_utf8_lossy(&self.body[..self.body.len().min(max)]).trim().to_string() }

    /// The next message; None at the end. Safe to drop at any wait.
    pub async fn next(&mut self) -> Result<Option<Item>, Fail> {
        loop {
            if self.stream {
                while blank(&self.body[self.seen..]) {
                    let Some((ev, n)) = event(&self.body) else { break };
                    self.body.drain(..n); self.seen = 0;
                    if let Some(i) = ev? { return Ok(Some(i)) }
                }
                self.seen = self.body.len().saturating_sub(2); // a large message comes in many pieces: only what is new is looked through
            }
            if self.ended { return Ok(None) }
            if !self.fill().await? {
                self.ended = true;
                if self.stream { self.body.extend_from_slice(b"\n\n"); continue }
                if self.body.iter().all(u8::is_ascii_whitespace) { return Ok(None) }
                return serde_json::from_slice(&self.body).map(|m| Some(Item::Msg(m))).map_err(|_| net("its answer is not JSON"))
            }
        }
    }
}

fn blank(b: &[u8]) -> bool { b.first() == Some(&b'\n') || b.windows(2).any(|w| w == b"\n\n") || b.windows(3).any(|w| w == b"\n\r\n") }
/// The first whole event of a stream and its length: a message, a sign of life, or nothing to tell.
fn event(b: &[u8]) -> Option<(Result<Option<Item>, Fail>, usize)> {
    let (mut at, mut data, mut note) = (0, Vec::new(), false);
    while let Some(i) = b[at..].iter().position(|c| *c == b'\n') {
        let line = &b[at..at + i]; let line = line.strip_suffix(b"\r").unwrap_or(line); at += i + 1;
        if line.is_empty() {
            if data.is_empty() { return Some((Ok(note.then_some(Item::Alive)), at)) }
            return Some((serde_json::from_slice(&data).map(|m| Some(Item::Msg(m))).map_err(|_| net("a message of its answer is not JSON")), at))
        }
        if line[0] == b':' { note = true }
        if let Some(d) = line.strip_prefix(b"data:") { if !data.is_empty() { data.push(b'\n') } data.extend_from_slice(d.strip_prefix(b" ").unwrap_or(d)) }
    }
    None
}
