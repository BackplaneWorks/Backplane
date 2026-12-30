//! A person's phone (or any plain HTTP/WebSocket client) reaching this hub
//! through the control plane: the hub's side of that channel.
//!
//! The desktop reaches a remote hub as a peer hub (`bridge`): signed
//! hub-to-hub requests. A phone is a view client instead: it speaks the hub's
//! own client surface (`/ws` and its HTTP paths). The control plane authorizes
//! the caller and frames each request onto a relay channel of its own
//! ([`RelayChannel::HubClient`]); this module is the agent beside the hub that
//! answers those frames.
//!
//! Security:
//! - The person's cloud token never reaches this side: the control plane drops
//!   it from the header and the query before a request is framed.
//! - The agent serves this channel only when it was started with the hub's
//!   token file, forwards to a loopback hub only, and refuses the hub-to-hub
//!   peer surface (`/far/*`, `/bots/link`, `/bots/pair/*`), which stays signed.
//! - Only allowlisted request and response headers cross; nothing the client
//!   sends can name another host.

use super::protocol::{RelayChannel, RelayFrame};
use futures::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Semaphore};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as TungMsg;
use uuid::Uuid;

/// The largest piece of a body or socket message in one relay frame.
pub const CHUNK_BYTES: usize = 256 * 1024;
/// The largest request body a client may send to the hub.
pub const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
/// The largest single WebSocket message, either way.
pub const MAX_WS_MESSAGE: usize = 16 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 8 * 1024;
const MAX_HEADERS: usize = 16;
const MAX_HEADER_VALUE: usize = 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the VM's reader waits on one slow phone before dropping that phone's stream.
const DELIVER_TIMEOUT: Duration = Duration::from_secs(5);
const BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// What one VM's agent sends for view clients, sustained and in a burst. The control plane
/// closes a VM tunnel that exceeds 64 MiB a minute in all; a phone fetching a large file must
/// never cost the desktop session (or the phone itself) that tunnel.
const PACE_BYTES_PER_SEC: f64 = 400.0 * 1024.0;
const PACE_BURST_BYTES: f64 = 8.0 * 1024.0 * 1024.0;
const MAX_HTTP_PER_VM: usize = 32;
const MAX_WS_PER_VM: usize = 16;

// ------------------------------------------------------------------ codec

const K_HTTP_REQ: u8 = 1;
const K_HTTP_BODY: u8 = 2;
const K_HTTP_REP: u8 = 3;
const K_HTTP_REP_BODY: u8 = 4;
const K_WS_OPEN: u8 = 5;
const K_WS_OPENED: u8 = 6;
const K_WS_DATA: u8 = 7;
const K_WS_CLOSE: u8 = 8;
const K_HTTP_CANCEL: u8 = 9;

const F_LAST: u8 = 1;
const F_TEXT: u8 = 2;
/// A reply body that ended early (the hub went away mid-stream).
const F_ABORT: u8 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Msg {
    HttpReq { id: Uuid, method: String, path: String, headers: Vec<(String, String)>, last: bool, body: Vec<u8> },
    HttpBody { id: Uuid, last: bool, data: Vec<u8> },
    HttpRep { id: Uuid, status: u16, headers: Vec<(String, String)>, last: bool, body: Vec<u8> },
    HttpRepBody { id: Uuid, last: bool, abort: bool, data: Vec<u8> },
    WsOpen { id: Uuid, path: String },
    WsOpened { id: Uuid, status: u16, message: String },
    WsData { id: Uuid, text: bool, last: bool, data: Vec<u8> },
    WsClose { id: Uuid },
    HttpCancel { id: Uuid },
}

fn put_s8(out: &mut Vec<u8>, s: &str) -> Option<()> {
    out.push(u8::try_from(s.len()).ok()?);
    out.extend_from_slice(s.as_bytes());
    Some(())
}
fn put_s16(out: &mut Vec<u8>, s: &str) -> Option<()> {
    out.extend_from_slice(&u16::try_from(s.len()).ok()?.to_be_bytes());
    out.extend_from_slice(s.as_bytes());
    Some(())
}
fn put_headers(out: &mut Vec<u8>, hs: &[(String, String)]) -> Option<()> {
    out.push(u8::try_from(hs.len()).ok()?);
    for (k, v) in hs {
        put_s8(out, k)?;
        put_s16(out, v)?;
    }
    Some(())
}
fn take<'a>(cur: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    if cur.len() < n {
        return None;
    }
    let (a, b) = cur.split_at(n);
    *cur = b;
    Some(a)
}
fn take_u8(cur: &mut &[u8]) -> Option<u8> {
    Some(take(cur, 1)?[0])
}
fn take_u16(cur: &mut &[u8]) -> Option<u16> {
    let b = take(cur, 2)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}
fn take_id(cur: &mut &[u8]) -> Option<Uuid> {
    Uuid::from_slice(take(cur, 16)?).ok()
}
fn take_s8(cur: &mut &[u8]) -> Option<String> {
    let n = take_u8(cur)? as usize;
    String::from_utf8(take(cur, n)?.to_vec()).ok()
}
fn take_s16(cur: &mut &[u8]) -> Option<String> {
    let n = take_u16(cur)? as usize;
    String::from_utf8(take(cur, n)?.to_vec()).ok()
}
fn take_headers(cur: &mut &[u8]) -> Option<Vec<(String, String)>> {
    let n = take_u8(cur)? as usize;
    if n > MAX_HEADERS {
        return None;
    }
    (0..n).map(|_| Some((take_s8(cur)?, take_s16(cur)?))).collect()
}

impl Msg {
    fn encode(&self) -> Option<Vec<u8>> {
        let mut o = Vec::with_capacity(64);
        match self {
            Msg::HttpReq { id, method, path, headers, last, body } => {
                o.push(K_HTTP_REQ);
                o.extend_from_slice(id.as_bytes());
                put_s8(&mut o, method)?;
                put_s16(&mut o, path)?;
                put_headers(&mut o, headers)?;
                o.push(if *last { F_LAST } else { 0 });
                o.extend_from_slice(body);
            }
            Msg::HttpBody { id, last, data } => {
                o.push(K_HTTP_BODY);
                o.extend_from_slice(id.as_bytes());
                o.push(if *last { F_LAST } else { 0 });
                o.extend_from_slice(data);
            }
            Msg::HttpRep { id, status, headers, last, body } => {
                o.push(K_HTTP_REP);
                o.extend_from_slice(id.as_bytes());
                o.extend_from_slice(&status.to_be_bytes());
                put_headers(&mut o, headers)?;
                o.push(if *last { F_LAST } else { 0 });
                o.extend_from_slice(body);
            }
            Msg::HttpRepBody { id, last, abort, data } => {
                o.push(K_HTTP_REP_BODY);
                o.extend_from_slice(id.as_bytes());
                o.push(if *last { F_LAST } else { 0 } | if *abort { F_ABORT } else { 0 });
                o.extend_from_slice(data);
            }
            Msg::WsOpen { id, path } => {
                o.push(K_WS_OPEN);
                o.extend_from_slice(id.as_bytes());
                put_s16(&mut o, path)?;
            }
            Msg::WsOpened { id, status, message } => {
                o.push(K_WS_OPENED);
                o.extend_from_slice(id.as_bytes());
                o.extend_from_slice(&status.to_be_bytes());
                put_s8(&mut o, message)?;
            }
            Msg::WsData { id, text, last, data } => {
                o.push(K_WS_DATA);
                o.extend_from_slice(id.as_bytes());
                o.push(if *last { F_LAST } else { 0 } | if *text { F_TEXT } else { 0 });
                o.extend_from_slice(data);
            }
            Msg::WsClose { id } => {
                o.push(K_WS_CLOSE);
                o.extend_from_slice(id.as_bytes());
            }
            Msg::HttpCancel { id } => {
                o.push(K_HTTP_CANCEL);
                o.extend_from_slice(id.as_bytes());
            }
        }
        Some(o)
    }

    fn decode(raw: &[u8]) -> Option<Msg> {
        let mut c = raw;
        let kind = take_u8(&mut c)?;
        let id = take_id(&mut c)?;
        Some(match kind {
            K_HTTP_REQ => {
                let method = take_s8(&mut c)?;
                let path = take_s16(&mut c)?;
                let headers = take_headers(&mut c)?;
                let f = take_u8(&mut c)?;
                Msg::HttpReq { id, method, path, headers, last: f & F_LAST != 0, body: c.to_vec() }
            }
            K_HTTP_BODY => {
                let f = take_u8(&mut c)?;
                Msg::HttpBody { id, last: f & F_LAST != 0, data: c.to_vec() }
            }
            K_HTTP_REP => {
                let status = take_u16(&mut c)?;
                let headers = take_headers(&mut c)?;
                let f = take_u8(&mut c)?;
                Msg::HttpRep { id, status, headers, last: f & F_LAST != 0, body: c.to_vec() }
            }
            K_HTTP_REP_BODY => {
                let f = take_u8(&mut c)?;
                Msg::HttpRepBody { id, last: f & F_LAST != 0, abort: f & F_ABORT != 0, data: c.to_vec() }
            }
            K_WS_OPEN => Msg::WsOpen { id, path: take_s16(&mut c)? },
            K_WS_OPENED => {
                let status = take_u16(&mut c)?;
                Msg::WsOpened { id, status, message: take_s8(&mut c)? }
            }
            K_WS_DATA => {
                let f = take_u8(&mut c)?;
                Msg::WsData { id, text: f & F_TEXT != 0, last: f & F_LAST != 0, data: c.to_vec() }
            }
            K_WS_CLOSE => Msg::WsClose { id },
            K_HTTP_CANCEL => Msg::HttpCancel { id },
            _ => return None,
        })
    }

    fn frame(&self) -> Option<RelayFrame> {
        RelayFrame::new(RelayChannel::HubClient, self.encode()?).ok()
    }
}

// ------------------------------------------------------- shared rules

/// Request headers a client may pass to the hub. Never a credential, never a
/// peer signature, never anything that names a host.
pub fn request_header_allowed(name: &str) -> bool {
    matches!(
        name,
        "content-type"
            | "content-range"
            | "range"
            | "accept"
            | "etag"
            | "if-match"
            | "if-none-match"
            | "if-modified-since"
            | "x-backplane-client"
            | "x-backplane-name"
            | "x-backplane-device"
            | "x-backplane-scheme"
    )
}

/// Reply headers the hub may pass to a client.
pub fn reply_header_allowed(name: &str) -> bool {
    matches!(
        name,
        "content-type" | "content-length" | "content-range" | "accept-ranges" | "cache-control" | "etag" | "last-modified" | "content-disposition"
    )
}

fn value_safe(v: &str) -> bool {
    v.len() <= MAX_HEADER_VALUE && !v.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// The hub paths that are another hub's to call (signed, over the desktop bridge), never a view client's.
fn peer_surface(path_only: &str) -> bool {
    path_only == "/far" || path_only.starts_with("/far/") || path_only == "/bots/link" || path_only == "/bots/pair" || path_only.starts_with("/bots/pair/")
}

/// A hub path and query a client may ask for: absolute, plain, and not the peer surface.
pub fn client_path_allowed(path_and_query: &str) -> bool {
    if !path_and_query.starts_with('/') || path_and_query.starts_with("//") || path_and_query.len() > MAX_PATH_BYTES {
        return false;
    }
    if path_and_query.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b'\\' || b == b'#') {
        return false;
    }
    let path_only = path_and_query.split('?').next().unwrap_or("");
    // No dot segments, encoded or not: the path names what it says.
    let lower = path_only.to_ascii_lowercase();
    if lower.split('/').any(|seg| matches!(seg, "." | ".." | "%2e" | "%2e%2e" | ".%2e" | "%2e.")) || lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    !peer_surface(&lower)
}

fn method_allowed(m: &str) -> bool {
    matches!(m, "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE")
}

/// The query without any `token` parameter (the caller's credential never travels on).
pub fn strip_token(query: &str) -> String {
    query.split('&').filter(|kv| !kv.is_empty() && kv.split('=').next() != Some("token")).collect::<Vec<_>>().join("&")
}

// ------------------------------------------------------ the VM's agent

/// What the VM's agent needs to serve view clients: where the hub keeps its
/// own credential (`<home>/token`). Without it the channel is refused.
#[derive(Clone, Debug)]
pub struct HubAgentConfig {
    pub token_file: PathBuf,
}

struct PartialReq {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

enum WsIn {
    Data { text: bool, last: bool, data: Vec<u8> },
    Close,
}

#[derive(Default)]
struct AgentMaps {
    partial: HashMap<Uuid, PartialReq>,
    running: HashMap<Uuid, tokio::task::AbortHandle>,
    ws: HashMap<Uuid, mpsc::Sender<WsIn>>,
}

/// One relay session's hub-client side on the VM.
#[derive(Clone)]
pub struct HubAgent {
    cfg: Option<Arc<HubAgentConfig>>,
    /// `host:port` of the hub, loopback only (None: this agent's hub address cannot serve clients).
    hub: Option<String>,
    http: reqwest::Client,
    frame_tx: mpsc::Sender<RelayFrame>,
    maps: Arc<Mutex<AgentMaps>>,
    http_sem: Arc<Semaphore>,
    ws_sem: Arc<Semaphore>,
    pace: Arc<tokio::sync::Mutex<Pace>>,
}

/// A token bucket over the bytes this agent sends for view clients.
struct Pace {
    at: Instant,
    budget: f64,
}

impl Pace {
    /// How long to wait before `n` more bytes may go (the bucket may run a piece into debt).
    fn take(&mut self, n: usize, now: Instant) -> Duration {
        self.budget = (self.budget + now.duration_since(self.at).as_secs_f64() * PACE_BYTES_PER_SEC).min(PACE_BURST_BYTES);
        self.at = now;
        self.budget -= n as f64;
        if self.budget >= 0.0 { Duration::ZERO } else { Duration::from_secs_f64(-self.budget / PACE_BYTES_PER_SEC) }
    }
}

/// `host:port` when `local_hub` is a plain `http://` loopback address.
fn loopback_authority(local_hub: &str) -> Option<String> {
    let u = url::Url::parse(local_hub).ok()?;
    if u.scheme() != "http" || !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    let loopback = match u.host()? {
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
        url::Host::Domain(d) => d == "localhost",
    };
    loopback.then(|| format!("{}:{}", u.host_str().unwrap_or("127.0.0.1"), u.port_or_known_default().unwrap_or(80)))
}

impl HubAgent {
    pub fn new(cfg: Option<Arc<HubAgentConfig>>, local_hub: &str, frame_tx: mpsc::Sender<RelayFrame>) -> Self {
        Self {
            cfg,
            hub: loopback_authority(local_hub),
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .tcp_nodelay(true)
                .build()
                .expect("reqwest client"),
            frame_tx,
            maps: Arc::new(Mutex::new(AgentMaps::default())),
            http_sem: Arc::new(Semaphore::new(MAX_HTTP_PER_VM)),
            ws_sem: Arc::new(Semaphore::new(MAX_WS_PER_VM)),
            pace: Arc::new(tokio::sync::Mutex::new(Pace { at: Instant::now(), budget: PACE_BURST_BYTES })),
        }
    }

    /// The relay session ended: nothing it carried goes on.
    pub fn shutdown(&self) {
        let mut g = self.maps.lock().unwrap();
        g.partial.clear();
        for (_, h) in g.running.drain() {
            h.abort();
        }
        g.ws.clear();
    }

    async fn send(&self, msg: Msg) -> bool {
        let Some(f) = msg.frame() else { return false };
        let wait = self.pace.lock().await.take(f.payload.len(), Instant::now());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        self.frame_tx.send(f).await.is_ok()
    }

    /// The hub's own credential, read each time so a rotated token is picked up.
    fn credential(&self) -> Option<String> {
        let t = std::fs::read_to_string(&self.cfg.as_ref()?.token_file).ok()?.trim().to_string();
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic())).then_some(t)
    }

    async fn refuse_http(&self, id: Uuid, status: u16, msg: &str) {
        let body = serde_json::json!({ "error": { "code": "relay", "message": msg } }).to_string().into_bytes();
        let _ = self.send(Msg::HttpRep { id, status, headers: vec![("content-type".into(), "application/json".into())], last: true, body }).await;
    }

    /// A frame payload that arrived from the control plane on the hub-client channel.
    pub async fn on_frame(&self, payload: &[u8]) {
        let Some(msg) = Msg::decode(payload) else { return };
        match msg {
            Msg::HttpReq { id, method, path, headers, last, body } => {
                if self.cfg.is_none() || self.hub.is_none() {
                    return self.refuse_http(id, 503, "phone access is not enabled on this VM").await;
                }
                if !method_allowed(&method) || !client_path_allowed(&path) {
                    return self.refuse_http(id, 403, "not available through the relay").await;
                }
                let req = PartialReq { method, path, headers, body };
                if last {
                    self.start_http(id, req).await;
                } else {
                    let full = {
                        let mut g = self.maps.lock().unwrap();
                        if g.partial.len() >= MAX_HTTP_PER_VM { true } else {
                            g.partial.insert(id, req);
                            false
                        }
                    };
                    if full {
                        self.refuse_http(id, 429, "too many requests at once").await;
                    }
                }
            }
            Msg::HttpBody { id, last, data } => {
                let ready = {
                    let mut g = self.maps.lock().unwrap();
                    let Some(p) = g.partial.get_mut(&id) else { return };
                    if p.body.len() + data.len() > MAX_REQUEST_BYTES {
                        g.partial.remove(&id);
                        None
                    } else {
                        p.body.extend_from_slice(&data);
                        if last { g.partial.remove(&id).map(Ok) } else { Some(Err(())) }
                    }
                };
                match ready {
                    None => self.refuse_http(id, 413, "request body too large").await,
                    Some(Ok(req)) => self.start_http(id, req).await,
                    Some(Err(())) => {}
                }
            }
            Msg::HttpCancel { id } => {
                let mut g = self.maps.lock().unwrap();
                g.partial.remove(&id);
                if let Some(h) = g.running.remove(&id) {
                    h.abort();
                }
            }
            Msg::WsOpen { id, path } => {
                if self.cfg.is_none() || self.hub.is_none() {
                    let _ = self.send(Msg::WsOpened { id, status: 503, message: "phone access is not enabled on this VM".into() }).await;
                    return;
                }
                if !client_path_allowed(&path) {
                    let _ = self.send(Msg::WsOpened { id, status: 403, message: "not available through the relay".into() }).await;
                    return;
                }
                let Ok(permit) = self.ws_sem.clone().try_acquire_owned() else {
                    let _ = self.send(Msg::WsOpened { id, status: 429, message: "too many sockets".into() }).await;
                    return;
                };
                let me = self.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    me.run_ws(id, path).await;
                    me.maps.lock().unwrap().ws.remove(&id);
                });
            }
            Msg::WsData { id, text, last, data } => {
                let tx = self.maps.lock().unwrap().ws.get(&id).cloned();
                if let Some(tx) = tx {
                    if !matches!(tokio::time::timeout(DELIVER_TIMEOUT, tx.send(WsIn::Data { text, last, data })).await, Ok(Ok(()))) {
                        self.maps.lock().unwrap().ws.remove(&id);
                    }
                }
            }
            Msg::WsClose { id } => {
                let tx = self.maps.lock().unwrap().ws.remove(&id);
                if let Some(tx) = tx {
                    let _ = tx.try_send(WsIn::Close);
                }
            }
            // Replies travel to the control plane only.
            _ => {}
        }
    }

    async fn start_http(&self, id: Uuid, req: PartialReq) {
        let Ok(permit) = self.http_sem.clone().try_acquire_owned() else {
            return self.refuse_http(id, 429, "too many requests at once").await;
        };
        let me = self.clone();
        let task = tokio::spawn(async move {
            let _permit = permit;
            me.run_http(id, req).await;
            me.maps.lock().unwrap().running.remove(&id);
        });
        let mut g = self.maps.lock().unwrap();
        if !task.is_finished() {
            g.running.insert(id, task.abort_handle());
        }
    }

    /// `path?query` for the hub: the caller's `token` never, the rest as written.
    fn hub_target(path: &str) -> (String, String) {
        match path.split_once('?') {
            Some((p, q)) => (p.to_string(), strip_token(q)),
            None => (path.to_string(), String::new()),
        }
    }

    async fn run_http(&self, id: Uuid, req: PartialReq) {
        let (Some(hub), Some(token)) = (self.hub.as_deref(), self.credential()) else {
            return self.refuse_http(id, 503, "the hub's credential is not available on this VM").await;
        };
        let (path, query) = Self::hub_target(&req.path);
        let url = if query.is_empty() { format!("http://{hub}{path}") } else { format!("http://{hub}{path}?{query}") };
        // What was built must still name the hub and nothing else.
        if url::Url::parse(&url).ok().and_then(|u| loopback_authority(u.as_str())).as_deref() != Some(hub) {
            return self.refuse_http(id, 403, "not available through the relay").await;
        }
        let Ok(method) = reqwest::Method::from_bytes(req.method.as_bytes()) else {
            return self.refuse_http(id, 405, "method not allowed").await;
        };
        let mut rb = self.http.request(method, &url).header("authorization", format!("Bearer {token}"));
        for (k, v) in &req.headers {
            if request_header_allowed(k) && value_safe(v) {
                rb = rb.header(k.as_str(), v.as_str());
            }
        }
        if !req.body.is_empty() || matches!(req.method.as_str(), "POST" | "PUT" | "PATCH") {
            rb = rb.body(req.body);
        }
        let mut resp = match tokio::time::timeout(HEAD_TIMEOUT - Duration::from_secs(3), rb.send()).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => return self.refuse_http(id, 502, "the hub on this VM could not be reached").await,
            Err(_) => return self.refuse_http(id, 504, "the hub on this VM did not answer in time").await,
        };
        let status = resp.status().as_u16();
        let mut headers: Vec<(String, String)> = Vec::new();
        for (k, v) in resp.headers() {
            if reply_header_allowed(k.as_str()) && headers.len() < MAX_HEADERS && !headers.iter().any(|(n, _)| n == k.as_str()) {
                if let Ok(v) = v.to_str() {
                    if value_safe(v) {
                        headers.push((k.as_str().to_string(), v.to_string()));
                    }
                }
            }
        }
        // The head goes with the first piece; pieces are gathered up to CHUNK_BYTES.
        let mut head = Some((status, headers));
        let mut buf: Vec<u8> = Vec::new();
        loop {
            let next = match tokio::time::timeout(BODY_IDLE_TIMEOUT, resp.chunk()).await {
                Ok(Ok(c)) => c,
                _ => {
                    if head.is_some() {
                        // Nothing was sent yet: say it plainly instead of a truncated reply.
                        return self.refuse_http(id, 502, "the hub's reply ended early").await;
                    }
                    let _ = self.send(Msg::HttpRepBody { id, last: true, abort: true, data: Vec::new() }).await;
                    return;
                }
            };
            let done = next.is_none();
            if let Some(c) = next {
                buf.extend_from_slice(&c);
            }
            while buf.len() >= CHUNK_BYTES || done {
                let n = buf.len().min(CHUNK_BYTES);
                let piece: Vec<u8> = buf.drain(..n).collect();
                let fin = done && buf.is_empty();
                let msg = match head.take() {
                    Some((status, headers)) => Msg::HttpRep { id, status, headers, last: fin, body: piece },
                    None => Msg::HttpRepBody { id, last: fin, abort: false, data: piece },
                };
                if !self.send(msg).await || fin {
                    return;
                }
            }
        }
    }

    async fn run_ws(&self, id: Uuid, path: String) {
        let (Some(hub), Some(token)) = (self.hub.as_deref(), self.credential()) else {
            let _ = self.send(Msg::WsOpened { id, status: 503, message: "the hub's credential is not available on this VM".into() }).await;
            return;
        };
        let (p, q) = Self::hub_target(&path);
        let url = if q.is_empty() { format!("ws://{hub}{p}?token={token}") } else { format!("ws://{hub}{p}?{q}&token={token}") };
        let refuse = |status: u16, m: &'static str| self.send(Msg::WsOpened { id, status, message: m.into() });
        let Ok(req) = url.into_client_request() else {
            refuse(400, "bad socket address").await;
            return;
        };
        let Ok(Ok(tcp)) = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(hub)).await else {
            refuse(502, "the hub on this VM could not be reached").await;
            return;
        };
        let _ = tcp.set_nodelay(true);
        let mut cfg = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
        cfg.max_message_size = Some(MAX_WS_MESSAGE);
        cfg.max_frame_size = Some(MAX_WS_MESSAGE);
        let up = match tokio::time::timeout(Duration::from_secs(8), tokio_tungstenite::client_async_with_config(req, tcp, Some(cfg))).await {
            Ok(Ok((ws, _))) => ws,
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(r))) => {
                refuse(r.status().as_u16(), "the hub refused the socket").await;
                return;
            }
            Ok(Err(_)) => {
                refuse(502, "the hub's socket handshake failed").await;
                return;
            }
            Err(_) => {
                refuse(504, "the hub's socket handshake timed out").await;
                return;
            }
        };
        let (tx, mut rx) = mpsc::channel::<WsIn>(64);
        self.maps.lock().unwrap().ws.insert(id, tx);
        if !self.send(Msg::WsOpened { id, status: 101, message: String::new() }).await {
            return;
        }
        let (mut up_tx, mut up_rx) = up.split();
        let mut partial: Vec<u8> = Vec::new();
        loop {
            tokio::select! {
                inbound = rx.recv() => match inbound {
                    Some(WsIn::Data { text, last, data }) => {
                        if partial.len() + data.len() > MAX_WS_MESSAGE {
                            break;
                        }
                        let whole = if partial.is_empty() && last { data } else {
                            partial.extend_from_slice(&data);
                            if !last { continue; }
                            std::mem::take(&mut partial)
                        };
                        let msg = if text {
                            match String::from_utf8(whole) { Ok(s) => TungMsg::Text(s.into()), Err(_) => break }
                        } else {
                            TungMsg::Binary(whole.into())
                        };
                        if up_tx.send(msg).await.is_err() {
                            break;
                        }
                    }
                    Some(WsIn::Close) | None => {
                        let _ = up_tx.send(TungMsg::Close(None)).await;
                        return;
                    }
                },
                outbound = up_rx.next() => match outbound {
                    Some(Ok(TungMsg::Binary(d))) => {
                        if !self.send_ws(id, false, &d).await { return; }
                    }
                    Some(Ok(TungMsg::Text(t))) => {
                        if !self.send_ws(id, true, t.as_bytes()).await { return; }
                    }
                    Some(Ok(TungMsg::Ping(_))) | Some(Ok(TungMsg::Pong(_))) | Some(Ok(TungMsg::Frame(_))) => {}
                    Some(Ok(TungMsg::Close(_))) | Some(Err(_)) | None => break,
                },
            }
        }
        let _ = self.send(Msg::WsClose { id }).await;
    }

    async fn send_ws(&self, id: Uuid, text: bool, data: &[u8]) -> bool {
        if data.is_empty() {
            return self.send(Msg::WsData { id, text, last: true, data: Vec::new() }).await;
        }
        let n = data.len().div_ceil(CHUNK_BYTES);
        for (i, piece) in data.chunks(CHUNK_BYTES).enumerate() {
            if !self.send(Msg::WsData { id, text, last: i + 1 == n, data: piece.to_vec() }).await {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_round_trips() {
        let id = Uuid::new_v4();
        let hs = vec![("content-type".to_string(), "image/png".to_string())];
        for m in [
            Msg::HttpReq { id, method: "POST".into(), path: "/attach?x=1".into(), headers: hs.clone(), last: false, body: b"abc".to_vec() },
            Msg::HttpBody { id, last: true, data: vec![0, 1, 2] },
            Msg::HttpRep { id, status: 206, headers: hs.clone(), last: false, body: vec![9; 10] },
            Msg::HttpRepBody { id, last: true, abort: true, data: vec![] },
            Msg::WsOpen { id, path: "/ws?view=1".into() },
            Msg::WsOpened { id, status: 101, message: String::new() },
            Msg::WsData { id, text: true, last: false, data: b"{}".to_vec() },
            Msg::WsClose { id },
            Msg::HttpCancel { id },
        ] {
            assert_eq!(Msg::decode(&m.encode().unwrap()).as_ref(), Some(&m));
        }
        assert!(Msg::decode(&[]).is_none());
        assert!(Msg::decode(&[K_WS_CLOSE, 1, 2]).is_none(), "a short id is refused");
        assert!(Msg::decode(&[200; 40]).is_none(), "an unknown kind is refused");
    }

    #[test]
    fn the_callers_token_never_travels() {
        assert_eq!(strip_token("token=bpe_u_x&view=1&mobile=1"), "view=1&mobile=1");
        assert_eq!(strip_token("view=1&token=bpe_u_x"), "view=1");
        assert_eq!(strip_token("token=a&token=b"), "");
        assert_eq!(strip_token("tokens=1&xtoken=2"), "tokens=1&xtoken=2");
        assert_eq!(HubAgent::hub_target("/img?path=a.png&token=t"), ("/img".to_string(), "path=a.png".to_string()));
    }

    #[test]
    fn only_the_client_surface_is_reachable() {
        for ok in ["/", "/ws?since=0&view=1&mobile=1&enc=cbor", "/img?path=%2Fhome%2Fa.png", "/hello", "/healthz", "/attach", "/client/capabilities", "/solidcraft-web/index.html", "/farm"] {
            assert!(client_path_allowed(ok), "{ok}");
        }
        for bad in [
            "",
            "ws",
            "//evil.example/x",
            "/far/rpc",
            "/far",
            "/FAR/ws",
            "/bots/link",
            "/bots/pair/request",
            "/a/../far/rpc",
            "/a/%2e%2e/far/rpc",
            "/a/%2E%2e/x",
            "/a%2f..%2ffar/rpc",
            "/a\\b",
            "/a b",
            "/a\r\nHost: x",
            "/x#frag",
            "http://evil.example/",
        ] {
            assert!(!client_path_allowed(bad), "{bad:?}");
        }
        assert!(!client_path_allowed(&format!("/{}", "a".repeat(MAX_PATH_BYTES))));
    }

    #[test]
    fn no_credential_or_signature_header_crosses() {
        for ok in ["content-type", "range", "x-backplane-client", "x-backplane-name"] {
            assert!(request_header_allowed(ok), "{ok}");
        }
        for bad in ["authorization", "cookie", "host", "origin", "x-backplane-peer", "x-backplane-signature", "x-backplane-timestamp", "x-forwarded-for", "tailscale-user-login", "x-backplane-invitation"] {
            assert!(!request_header_allowed(bad), "{bad}");
        }
        for bad in ["set-cookie", "location", "www-authenticate", "access-control-allow-origin"] {
            assert!(!reply_header_allowed(bad), "{bad}");
        }
        assert!(!value_safe("a\r\nb"));
    }

    #[test]
    fn the_agent_forwards_to_loopback_only() {
        assert_eq!(loopback_authority("http://127.0.0.1:3797").as_deref(), Some("127.0.0.1:3797"));
        assert_eq!(loopback_authority("http://localhost:3797/").as_deref(), Some("localhost:3797"));
        assert_eq!(loopback_authority("http://[::1]:3797").as_deref(), Some("[::1]:3797"));
        for bad in ["https://127.0.0.1:3797", "http://10.0.0.5:3797", "http://example.com", "http://user@127.0.0.1:1", "ftp://127.0.0.1", "nope"] {
            assert!(loopback_authority(bad).is_none(), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_full_partial_request_table_replies_to_the_next_upload() {
        let (tx, mut rx) = mpsc::channel(8);
        let cfg = HubAgentConfig { token_file: PathBuf::new() };
        let agent = HubAgent::new(Some(Arc::new(cfg)), "http://127.0.0.1:1", tx);
        let upload = |id| Msg::HttpReq { id, method: "POST".into(), path: "/attach".into(),
            headers: vec![], last: false, body: vec![] }.encode().unwrap();
        for _ in 0..MAX_HTTP_PER_VM {
            agent.on_frame(&upload(Uuid::new_v4())).await;
        }
        assert!(rx.try_recv().is_err());
        let next = Uuid::new_v4();
        agent.on_frame(&upload(next)).await;
        let reply = rx.try_recv().expect("the extra upload needs a reply");
        assert!(matches!(Msg::decode(&reply.payload), Some(Msg::HttpRep { id, status: 429, last: true, .. }) if id == next));
        assert_eq!(agent.maps.lock().unwrap().partial.len(), MAX_HTTP_PER_VM);
    }

    #[tokio::test]
    async fn an_agent_without_the_hubs_token_refuses() {
        let (tx, mut rx) = mpsc::channel(8);
        let agent = HubAgent::new(None, "http://127.0.0.1:1", tx);
        let id = Uuid::new_v4();
        agent.on_frame(&Msg::HttpReq { id, method: "GET".into(), path: "/hello".into(), headers: vec![], last: true, body: vec![] }.encode().unwrap()).await;
        let f = rx.recv().await.unwrap();
        assert_eq!(f.channel, RelayChannel::HubClient);
        assert!(matches!(Msg::decode(&f.payload), Some(Msg::HttpRep { status: 503, last: true, .. })));
        agent.on_frame(&Msg::WsOpen { id, path: "/ws".into() }.encode().unwrap()).await;
        assert!(matches!(Msg::decode(&rx.recv().await.unwrap().payload), Some(Msg::WsOpened { status: 503, .. })));
    }
}
