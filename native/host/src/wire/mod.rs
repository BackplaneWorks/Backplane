//! The edge of the hub: HTTP, the authenticated WebSocket, and the two streams over it (the view stream a native client
//! asks for with `?view=1`, the plain log stream otherwise). Lane parity-edge owns this directory; `main.rs` only starts
//! the listener and calls `serve`. Behaviour that is hub's at the edge lives here: junk frames get
//! `{id 0, "malformed request"}`, a view method on the plain stream gets STALE_CONNECTION, the changes a request committed go
//! out before its reply, `/hello`, pairing and header rules.
use crate::{auth::{AuthGrant, HttpAuth, Req}, cbor, hub::{self, Conn, Hub}};
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{protocol::WebSocketConfig, Message};

/// `/hello`: the version, the busy count and the commit; `"sideBySide": true` only on a copy that lets the person start a real agent
/// (`copy::person_turn_allowed()`, docs/SIDE-BY-SIDE.md), absent otherwise.
pub fn hello_body(version: &str, commit: &str, side_by_side: bool, busy: usize) -> Value {
    let mut v = json!({"backplane":version,"busy":busy,"commit":commit});
    if side_by_side { v["sideBySide"] = json!(true); }
    // a 0.14 home coming across: numbers only (this answer needs no credential), so a client can show progress the moment the hub answers
    if let Some(m) = crate::import014::migrating() { v["migrating"] = m; }
    v
}
/// The same fact in the hub info the views read (info values are text): `sideBySide` = "1" when on, no key when off.
pub fn side_by_side_info_with(o: &mut serde_json::Map<String, Value>, on: bool) { if on { o.insert("sideBySide".into(), json!("1")); } }
/// The view picture the client gets: `shown.sideBySide = true` (top level) on a copy that lets the person start a real agent; untouched otherwise
/// and when `shown` is not an object. The GPUI strip reads it from here.
pub fn shown_with_side_by_side(shown: Value) -> Value { shown_marked(shown, crate::copy::person_turn_allowed()) }
pub fn shown_marked(mut shown: Value, on: bool) -> Value { if on { if let Some(o) = shown.as_object_mut() { o.insert("sideBySide".into(), json!(true)); } } shown }
pub fn side_by_side_info(o: &mut serde_json::Map<String, Value>) { side_by_side_info_with(o, crate::copy::person_turn_allowed()) }

/// `Hub.origin`: the decimal `at` of the log's first change ("0" for an empty log or a first line without `at`).
/// A client resumes (`since`) only into the log it came from.
/// Read from the log at every join: a home that starts empty has "0" until its first commit.
pub fn origin(hub: &Hub) -> String { origin_of(hub.store.get(0).ok().as_deref()) }
pub fn origin_of(first_line: Option<&str>) -> String {
    first_line.and_then(|l| serde_json::from_str::<Value>(l).ok()).and_then(|v| v.get("at").and_then(Value::as_u64)).unwrap_or(0).to_string()
}

/// One inbound frame as a request, or the reply the hub gives for it: text is JSON, binary is CBOR;
/// a frame that does not parse is `malformed request` to id 0; a parsed value answers to its `id`, or 0 when it has none or is not an object.
/// None for frames that are not requests (ping, pong).
pub fn decode(m: &Message) -> Option<std::result::Result<Value, Value>> {
    let v = match m {
        Message::Binary(b) => cbor::decode(b).ok(),
        Message::Text(t) => serde_json::from_str::<Value>(t.as_str()).ok(),
        _ => return None,
    };
    Some(match v {
        Some(Value::Object(mut o)) => { if !o.contains_key("id") { o.insert("id".into(), json!(0)); } Ok(Value::Object(o)) }
        Some(_) => Ok(json!({"id":0})),
        None => Err(json!({"t":"reply","id":0,"ok":false,"error":"malformed request"})),
    })
}

/// A handler's reply: a header it names in `extra` (Cache-Control, Content-Type...) replaces the default of
/// the same name; Content-Length is always the body's.
pub fn response_for(status: &str, ctype: &str, extra: &str, body: &[u8]) -> Vec<u8> { reply(status, ctype, extra, body, false) }
/// `response_for`, saying whether the connection stays (`keep`) for another request.
pub fn reply(status: &str, ctype: &str, extra: &str, body: &[u8], keep: bool) -> Vec<u8> {
    let names: Vec<String> = extra.lines().filter_map(|l| l.split_once(':').map(|(k, _)| k.trim().to_ascii_lowercase())).collect();
    let mut head = format!("HTTP/1.1 {status}\r\n");
    if !names.contains(&"content-type".to_string()) { head.push_str(&format!("Content-Type: {ctype}\r\n")); }
    if !status.starts_with("304 ") && status != "304" { head.push_str(&format!("Content-Length: {}\r\n", body.len())); }
    if !names.contains(&"cache-control".to_string()) { head.push_str("Cache-Control: no-cache\r\n"); }
    head.push_str(if keep { "Connection: keep-alive\r\n" } else { "Connection: close\r\n" });
    for l in extra.split("\r\n").filter(|l| !l.is_empty() && !l.to_ascii_lowercase().starts_with("content-length")) { head.push_str(l); head.push_str("\r\n"); }
    head.push_str("\r\n");
    let mut v = head.into_bytes(); v.extend_from_slice(body); v
}

pub fn response(status: &str, ctype: &str, extra: &str, body: &[u8]) -> Vec<u8> {
    // core/http Http.response: the same header lines in the same order
    let mut v = format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n{extra}\r\n", body.len()).into_bytes();
    v.extend_from_slice(body); v
}

/// After a body handler refused before reading the body (an upload over its cap): the answer is written, the write side ends, and what the client
/// still sends is read and dropped until it stops (end of stream), goes quiet for 5 s, or 60 s have passed, never more than it declared. A socket
/// closed with unread input resets the connection (Windows always), and a client that sends its whole body before reading the answer, as most do,
/// then saw a broken upload instead of "too big".
pub async fn drain_refused(s: &mut TcpStream, declared: u64) {
    use tokio::io::AsyncReadExt;
    let _ = s.shutdown().await; let mut b = vec![0u8; 1 << 16]; let mut n = 0u64;
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while n <= declared {
        let left = end.saturating_duration_since(tokio::time::Instant::now()); if left.is_zero() { break }
        match tokio::time::timeout(left.min(std::time::Duration::from_secs(5)), s.read(&mut b)).await { Ok(Ok(k)) if k > 0 => n += k as u64, _ => break }
    }
}
fn esc(s: &str) -> String { s.chars().map(|c| match c { '&' => "&amp;".into(), '<' => "&lt;".into(), '>' => "&gt;".into(), '"' => "&quot;".into(), '\'' => "&#39;".into(), c => c.to_string() }).collect() }
/// What a browser sees at the hub's address: whose it is, its version and how to connect. Public: nothing on it is a secret.
pub fn landing_page(name: &str, version: &str) -> String {
    let (n, v) = (esc(if name.is_empty() { "this machine" } else { name }), esc(version));
    format!("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Backplane on {n}</title>\
<style>body{{font:16px/1.5 system-ui,sans-serif;max-width:36em;margin:3em auto;padding:0 1em;color:#222}}h1{{font-size:1.3em}}li{{margin:.5em 0}}small{{color:#666}}</style></head><body>\
<h1>This is Backplane on {n}</h1><p><small>Version {v}</small></p><p>To connect, open the Backplane app:</p><ul>\
<li>To link this machine's hub with yours: Settings &rarr; Machines.</li>\
<li>To use this hub from the computer you are on: Settings &rarr; Hubs &rarr; Add a hub.</li>\
<li>On a phone: scan the QR code from Settings &rarr; Devices.</li></ul></body></html>")
}
/// Response shape when the central HTTP auth gate denies a request.
#[derive(Clone, Copy)]
enum AuthReject {
    /// Plain text 401 (WebSocket upgrade, streaming uploads).
    Plain,
    /// Hardened media-header 401 for registered `HttpHandler` routes (`/message-image`, `/img`, `/webimg`, `/blob`, etc.).
    Media,
    /// Hardened file-route 401 (`/file`, `/files/get`, `/solidcraft-web`).
    File,
    /// JSON 401 (`/solidcraft-web/save`).
    Json,
    /// Capabilities 401 (`/client/capabilities`).
    Capabilities,
}

/// Single shared HTTP authentication gate for all hub-authenticated routes in `wire`.
/// Validates root (`<home>/token`) and paired device (`devices-v1.json` / `pairing::Registry`)
/// credentials uniformly through `hub.auth.authenticate`, returning a standard `401 Unauthorized`
/// with `WWW-Authenticate: Bearer` on failure.
fn require_http_auth(hub: &Hub, req: &Req, mode: HttpAuth, style: AuthReject) -> std::result::Result<AuthGrant, Vec<u8>> {
    if let Some(grant) = hub.auth.authenticate(req, mode) {
        return Ok(grant);
    }
    Err(match style {
        AuthReject::Plain => response(
            "401 Unauthorized",
            "text/plain; charset=utf-8",
            "WWW-Authenticate: Bearer\r\n",
            b"this Backplane needs its pairing token",
        ),
        AuthReject::Media => response_for(
            "401 Unauthorized",
            "text/plain; charset=utf-8",
            &format!("WWW-Authenticate: Bearer\r\nCache-Control: private, no-store\r\n{}", crate::files::serve::MEDIA_SECURITY_HEADERS),
            b"this Backplane needs its pairing token",
        ),
        AuthReject::File => crate::files::share::refusal_with(
            "401 Unauthorized",
            "this Backplane needs its pairing token",
            "WWW-Authenticate: Bearer\r\n",
        ),
        AuthReject::Json => response(
            "401 Unauthorized",
            "application/json",
            "WWW-Authenticate: Bearer\r\nCache-Control: private, no-store\r\n",
            b"{\"ok\":false,\"error\":\"this Backplane needs its pairing token\"}",
        ),
        AuthReject::Capabilities => response(
            "401 Unauthorized",
            "text/plain",
            "WWW-Authenticate: Bearer\r\nCache-Control: no-store\r\n",
            b"paired authentication required",
        ),
    })
}

/// The door of a registered media route for a request answered outside `http` (term/shots.rs): the same check, the same refusal.
pub(crate) fn media_auth(hub: &Hub, req: &Req) -> std::result::Result<(), Vec<u8>> { require_http_auth(hub, req, HttpAuth::Standard, AuthReject::Media).map(|_| ()) }

pub async fn http(hub: &Hub, mut s: TcpStream, mut req: Req) -> Result<()> {
    // health first: it asks nothing of the views, the presenter, the log or the credentials
    if req.route() == "/healthz" {
        let (status, mut v) = crate::guard::health();
        // which build answers: the guard checks it against the update it asked for. Only to a caller the hub knows (its token, a paired device), never to the open network
        if hub.auth.allowed(&req) { v["version"] = hub.cfg.version.clone().into(); v["commit"] = hub.cfg.commit.clone().into(); }
        s.write_all(&response(status, "application/json", "Cache-Control: no-store\r\n", v.to_string().as_bytes())).await.ok(); s.shutdown().await.ok(); return Ok(());
    }
    // the body of a POST to a route that decides for itself (an own_auth handler, /auth/*): Content-Length only, capped; never buffered for the rest
    // a streaming upload: credential first (unless the handler decides itself), then the size, then the handler reads the body
    if let Some(h) = hub.http_for(req.route()).filter(|h| h.takes_body()) {
        if req.method != "POST" { s.write_all(&response("405 Method Not Allowed", "text/plain; charset=utf-8", "", b"POST only")).await.ok(); crate::plat::net::refused_close(&mut s).await; return Ok(()) }
        if !h.own_auth() {
            if let Err(deny) = require_http_auth(hub, &req, HttpAuth::Standard, AuthReject::Plain) {
                s.write_all(&deny).await.ok(); crate::plat::net::refused_close(&mut s).await; return Ok(());
            }
        }
        let len = req.header("content-length").trim().parse::<u64>().ok();
        // only the framing is the wire's: the handler refuses a size it will not take (with its own JSON answer) before `proceed()`
        let st = if !req.header("transfer-encoding").is_empty() || len.is_none() { Some("411 Length Required") } else { None };
        if let Some(st) = st { s.write_all(&response(st, "text/plain; charset=utf-8", "", st.as_bytes())).await.ok(); crate::plat::net::refused_close(&mut s).await; return Ok(()) }
        let expect = req.header("expect").eq_ignore_ascii_case("100-continue");
        let r = h.call_body(&hub.arc(), &req, crate::api::Body::new(&mut s, len.unwrap(), expect)).await;
        let out = response_for(r.status, &r.ctype, &r.extra, &r.body);
        s.write_all(&out).await?;
        if r.status.starts_with('2') { s.shutdown().await.ok(); } else { drain_refused(&mut s, len.unwrap()).await; }
        return Ok(());
    }
    // a project's file, and a share's: streamed off the disk, ranged (files/share.rs); never held whole in memory
    if req.route() == "/file" || req.route() == "/files/get" || req.route().starts_with("/s/") {
        let shared = req.route().starts_with("/s/");
        if !shared {
            if let Err(deny) = require_http_auth(hub, &req, HttpAuth::Standard, AuthReject::File) {
                s.write_all(&deny).await.ok(); s.shutdown().await.ok(); return Ok(());
            }
        }
        let h = hub.arc();
        let r = if shared { crate::files::share::serve_share(&h, &mut s, crate::files::share::Who::Share, &req.peer.map(|p| p.ip().to_string()).unwrap_or_default(), &req).await } else if req.route() == "/file" { crate::files::share::serve_file(&h, &mut s, crate::files::share::Who::Native, &req).await } else { crate::files::share::serve_files_get(&h, &mut s, crate::files::share::Who::Native, &req).await };
        if r.is_ok() { s.shutdown().await.ok(); }
        return Ok(());
    }
    if matches!(req.method.as_str(), "GET" | "HEAD") && (req.route() == "/solidcraft-web" || req.route().starts_with("/solidcraft-web/")) {
        if let Err(deny) = require_http_auth(hub, &req, HttpAuth::Standard, AuthReject::File) {
            s.write_all(&deny).await.ok();
            s.shutdown().await.ok();
            return Ok(());
        }
        let extra = crate::solidcraft::web::cookie_bootstrap_header(&req);
        if crate::solidcraft::web::serve_asset_with(&hub.arc(), &mut s, &req, &extra).await.is_ok() {
            s.shutdown().await.ok();
        }
        return Ok(());
    }
    if matches!(req.method.as_str(), "POST" | "PUT") && req.route() == "/solidcraft-web/save" {
        if let Err(deny) = require_http_auth(hub, &req, HttpAuth::Standard, AuthReject::Json) {
            s.write_all(&deny).await.ok();
            crate::plat::net::refused_close(&mut s).await;
            return Ok(());
        }
        let len = if req.header("content-length").trim().is_empty() && req.header("transfer-encoding").is_empty() {
            Some(0)
        } else {
            req.header("content-length").trim().parse::<usize>().ok()
        };
        let bad = if !req.header("transfer-encoding").is_empty() || len.is_none() {
            Some(("411 Length Required", 0u64))
        } else if len.unwrap() > crate::files::ops::MAX_WRITE {
            Some(("413 Payload Too Large", len.unwrap() as u64))
        } else {
            None
        };
        if let Some((st, declared)) = bad {
            s.write_all(&response(st, "application/json", "Cache-Control: private, no-store\r\n", &serde_json::json!({"ok":false,"error":st}).to_string().into_bytes())).await.ok();
            if declared > 0 { drain_refused(&mut s, declared).await; } else { crate::plat::net::refused_close(&mut s).await; }
            return Ok(());
        }
        let n = len.unwrap();
        if n > 0 && req.header("expect").eq_ignore_ascii_case("100-continue") {
            s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await.ok();
        }
        let mut body = vec![0u8; n];
        match tokio::time::timeout(Duration::from_secs(30), s.read_exact(&mut body)).await {
            Ok(Ok(_)) => {
                let r = crate::solidcraft::web::handle_save(&hub.arc(), &req, body).await;
                let out = response_for(r.status, &r.ctype, &r.extra, &r.body);
                s.write_all(&out).await?;
                s.shutdown().await.ok();
                return Ok(());
            }
            _ => {
                s.write_all(&response("408 Request Timeout", "text/plain; charset=utf-8", "", b"408 Request Timeout")).await.ok();
                crate::plat::net::refused_close(&mut s).await;
                return Ok(());
            }
        }
    }
    if req.method == "POST" && (req.route().starts_with("/auth/") || hub.http_for(req.route()).map_or(false, |h| h.own_auth())) {
        // no Content-Length and no Transfer-Encoding is an empty body; chunked is refused
        let len = if req.header("content-length").trim().is_empty() && req.header("transfer-encoding").is_empty() { Some(0) } else { req.header("content-length").trim().parse::<usize>().ok() };
        let status = if !req.header("transfer-encoding").is_empty() || len.is_none() { Some("411 Length Required") } else if len.unwrap() > hub.http_for(req.route()).map_or(crate::auth::BODY_MAX, |h| h.body_max()) { Some("413 Payload Too Large") } else { None };
        if let Some(st) = status { s.write_all(&response(st, "text/plain; charset=utf-8", "", st.as_bytes())).await.ok(); crate::plat::net::refused_close(&mut s).await; return Ok(()) }
        if len.unwrap() > 0 && req.header("expect").eq_ignore_ascii_case("100-continue") { s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await.ok(); }
        let mut body = vec![0u8; len.unwrap()];
        match tokio::time::timeout(Duration::from_secs(10), s.read_exact(&mut body)).await {
            Ok(Ok(_)) => req.body = body,
            _ => { s.write_all(&response("408 Request Timeout", "text/plain; charset=utf-8", "", b"408 Request Timeout")).await.ok(); crate::plat::net::refused_close(&mut s).await; return Ok(()) }
        }
    }
    // the /auth routes decide for themselves (enrollment proves itself with its invitation); nothing else does
    if let Some(ar) = hub.auth_route() {
        let client = hub.fresh_client();
        // the registry fsyncs now and then: off the async threads
        let (ar2, req2) = (ar.clone(), req.clone());
        if let Some(o) = tokio::task::spawn_blocking(move || ar2.handle(&req2, client)).await.ok().flatten() {
            hub.close_clients(&o.close);
            if let Some(link) = &o.unpeer { ar.unpeer(link) }
            let r = o.reply; let out = response_for(r.status, &r.ctype, &r.extra, &r.body);
            s.write_all(&out).await?; s.shutdown().await.ok(); return Ok(());
        }
    }
    let out = match req.route() {
        "/hello" => {
            // Same definition as the fleet update gate. The Enterprise idle reaper
            // reads this public aggregate without a pairing credential.
            // Use `Model::active_turns` (O(|active_turns|)) instead of scanning all 15k+ threads under `model.read()`.
            let busy = {
                let m = hub.model().await;
                m.active_turns
                    .iter()
                    .filter(|id| m.threads.get(*id).is_some_and(|t| t.turn == "running"))
                    .count()
            };
            let body = cbor::encode(&hello_body(&hub.cfg.version, &hub.cfg.commit, crate::copy::person_turn_allowed(), busy));
            response("200 OK", "application/cbor", "", &body)
        }
        "/client/capabilities" => if req.method == "GET" {
            match require_http_auth(hub, &req, HttpAuth::HeaderOrCookie, AuthReject::Capabilities) {
                Ok(_) => response("200 OK", "application/json", "Cache-Control: no-store\r\n", serde_json::to_string(&hub::capabilities())?.as_bytes()),
                Err(deny) => deny,
            }
        } else {
            response("401 Unauthorized", "text/plain", "WWW-Authenticate: Bearer\r\nCache-Control: no-store\r\n", b"paired authentication required")
        },
        // the address typed into a browser, and a pairing link (`/pair#invite=...`, whose invite stays in the fragment, which never reaches the hub): a plain page, nothing secret, no credential
        "/" | "/pair" if req.method == "GET" || req.method == "HEAD" => {
            let body = landing_page(&crate::net::botnet::name().await, &hub.cfg.version);
            response_for("200 OK", "text/html; charset=utf-8", "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n", if req.method == "HEAD" { b"" } else { body.as_bytes() })
        }
        other => match hub.http_for(other) {
            // DEFAULT-DENY: the credential is checked here through `require_http_auth` for every route unless its handler says `own_auth`
            Some(h) => {
                if !h.own_auth() {
                    if let Err(deny) = require_http_auth(hub, &req, HttpAuth::Standard, AuthReject::Media) {
                        s.write_all(&deny).await?; s.shutdown().await.ok(); return Ok(());
                    }
                }
                let mut r = h.call_with(&hub.arc(), &req, hub.fresh_client()).await;
                if matches!(other, "/far/log" | "/far/rpc" | "/far/push") {
                    crate::net::botnet::compress_reply(&mut r, req.header("accept-encoding"));
                } else {
                    crate::files::serve::compress_reply(&mut r, req.header("accept-encoding"));
                }
                response_for(r.status, &r.ctype, &r.extra, &r.body)
            }
            // The routes between the owner's machines (/far/rpc, /far/push, /far/log, /far/tunnel) are registered a moment after the hub
            // starts serving, once the mirrors are open (net::farhttp_start). A linked machine that asks in that moment is told "not yet",
            // which it tries again; "not found" would be the owner's answer, and a message held for this machine would be given up for good.
            None if other.starts_with("/far/") => response("503 Service Unavailable", "text/plain; charset=utf-8", "Retry-After: 2\r\nCache-Control: no-store\r\n", b"not ready yet"),
            None => response("404 Not Found", "text/plain; charset=utf-8", "", b"not found"),
        },
    };
    s.write_all(&out).await?; s.shutdown().await.ok(); Ok(())
}

/// hub_frames_cbor: every frame the hub sends is binary (opcode 2, final): CBOR, never text.
pub fn pack(_c: &Conn, v: &Value) -> Message { Message::Binary(cbor::encode(v).into()) }

/// Coalescing window for `view.changed` notices after a log/view change: 50 ms when pictures are cheap,
/// scaling up with the last picture's cost (capped at 500 ms) so heavy rooms/views do not starve clicks or GPU frames.
pub fn change_gap(cost: Duration) -> Duration { cost.clamp(Duration::from_millis(50), Duration::from_millis(500)) }
/// How often a window's connection is told that the hub is there.
fn beat_of(_hub: &Hub) -> Duration {
    #[cfg(test)] if let Some(d) = tests::BEATS.lock().unwrap().get(&_hub.cfg.home) { return *d }
    Duration::from_secs(15)
}
/// A request the loop runs that takes longer than this no longer holds back the heartbeat, nor what else is for its client if it is on `TELLS`.
const SLOW: Duration = Duration::from_secs(1);
/// How often the heartbeat then comes. The loop reads nothing meanwhile, so it answers no ping: without this a busy hub looks like a dead line, and a window
/// cannot tell when to connect anew. The greeting says that this hub does so (`busy`).
const BUSY: Duration = Duration::from_secs(3);
/// The requests during which what is queued for the client goes out too: a pane opens a project of another machine, and is told how far the fetch is.
/// Every other request's own frames (terminal output, voice, plots) come after its answer, as every client is used to. A request comes on the list
/// when it can take long and what it sends was read: these two send nothing to who asked but the answer, and tell all windows the editor's state.
const TELLS: &[&str] = &["editor.kicad.attach", "editor.solidcraft.attach"];
/// What a request that the loop runs says while it runs (hub.rs `folder.waits`): it goes out at once and not behind the answer, and past nothing but the
/// frames of `TELLS`' rule, which it is none of.
type Words = tokio::sync::mpsc::UnboundedSender<Value>;
tokio::task_local! { static WORDS: Words; }
/// Err: the request runs beside the connection, or not on one: what it says is queued like any other frame.
pub fn word(x: Value) -> std::result::Result<(), Value> { match WORDS.try_with(Clone::clone) { Ok(w) => w.send(x).map_err(|e| e.0), Err(_) => Err(x) } }
/// While a request of this connection runs past `SLOW`: the heartbeat goes out, and with `tells` what is queued, until `done`.
/// Some(end): the connection is over (the request itself still runs to its end, as before).
async fn meanwhile<S>(tells: bool, done: &tokio::sync::Notify, tx: &mut S, outbox: &mut hub::Outbox, words: &mut tokio::sync::mpsc::UnboundedReceiver<Value>, beat: &mut tokio::time::Interval, enc: impl Fn(&Value) -> Message) -> Option<Result<()>>
where S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin {
    tokio::select! { biased; _ = done.notified() => return None, _ = tokio::time::sleep(SLOW) => {} }
    let mut busy = tokio::time::interval(beat.period().min(BUSY));
    loop {
        let m = tokio::select! {
            biased;
            _ = done.notified() => return None,
            f = outbox.recv(), if tells => match f { Some(hub::Out::Value(v)) => enc(&v), Some(hub::Out::Raw(b)) => Message::Binary(b.into()), Some(hub::Out::Close) | None => return Some(Ok(())) },
            Some(x) = words.recv() => enc(&x),
            _ = busy.tick() => { beat.reset(); enc(&json!({"t":"hb"})) }
        };
        if let Err(e) = tx.send(m).await { return Some(Err(e.into())) }
    }
}
/// `token` is the verified credential from `require_http_auth` (`AuthGrant.token`).
/// `z`: the frame codec the request asked for and this hub has (wire/z.rs), None for frames as they are.
/// `term_text`: the window reads terminal output as a string (`tb=1`, term/frame.rs); one that does not say so gets numbers.
/// `late`: the window takes answers in another order than it asked (`late=1`, wire/beside.rs).
pub async fn socket_inner(hub: Arc<Hub>, s: TcpStream, cbor_wanted: bool, token: String, local_view_socket: bool, z: Option<&'static str>, up: bool, term_text: bool, late: bool) -> Result<()> {
    let _ = s.set_nodelay(true);
    let mut cfg = WebSocketConfig::default(); cfg.max_message_size = Some(524288); cfg.max_frame_size = Some(524288);
    let (tx, mut rx) = tokio_tungstenite::accept_async_with_config(s, Some(cfg)).await?.split();
    let mut tx = z::ZSink::new(tx, z);
    let (mut conn, mut greeting) = hub.connect(cbor_wanted);
    if let (Some(c), Some(o)) = (z, greeting.as_object_mut()) { o.insert("z".into(), json!(c)); }
    let mut uplink = up.then(uplink::Decoder::default);
    greeting["busy"] = json!(1);
    if up { greeting["up"] = json!(1); greeting["upv"] = json!(2); greeting["dict"]=json!(cbor::view_keys::version()); }
    conn.local_view_socket = local_view_socket;
    if local_view_socket { crate::settings::signin_remote::note_local(conn.client) }
    let mut outbox = hub.attach_as(conn.client, crate::term::frame::Form::Packed { view: up, text: term_text });
    struct Detach(Arc<Hub>, u64); impl Drop for Detach { fn drop(&mut self) { self.0.detach(self.1) } }
    let _detach = Detach(hub.clone(), conn.client);
    // attached first, then admitted: a revoke after this point finds the outbox and closes the stream; before it, the credential no longer holds
    if !hub.admit_blocking(conn.client, token.clone()).await { return Ok(()) }
    tx.send(pack(&conn, &greeting)).await?;
    tx.arm(); // the greeting went as it is: what follows is compressed (when a codec was chosen)
    let enc = |v: &Value| Message::Binary(if up { cbor::encode_view(v) } else { cbor::encode(v).into() });
    let pack = |_: &Conn, v: &Value| enc(v);
    if let Some(info) = hub.view_info_frame() { tx.send(pack(&conn, &info)).await?; }
    let mut changes = hub.changed.subscribe();
    let mut paras = hub.paras.grew.subscribe();
    // a new paragraph in the thread this view shows moves no revision (nothing is logged): it is told once, until the view asks again
    let (mut grew, mut grew_told) = (false, false);
    let mut beat = tokio::time::interval(beat_of(&hub)); beat.tick().await;
    let mut due: Option<tokio::time::Instant> = None;
    let mut cost = Duration::ZERO;
    // the highest revision we already notified this connection about since its last `view.*` reply: avoids spamming duplicate `view.changed` frames while a client has not yet fetched `view.update`
    let mut notified_rev: u64 = 0;
    let mut beside = beside::Beside::of(late);
    let mut heard = hub.news.posted();
    loop {
        tokio::select! {
            m = rx.next() => {
                let Some(m) = m else { return Ok(()) };
                let m = m?;
                if matches!(m, Message::Close(_)) { return Ok(()) }
                let m = match (uplink.as_mut(), m) {
                    (Some(z), Message::Binary(b)) if b.first()==Some(&0xff) => {
                        let Some(raw) = z.frame(&b) else { return Ok(()) };
                        Message::Binary(raw)
                    }
                    (_,m) => m,
                };
                let v = match decode(&m) { None => continue, Some(Err(reply)) => { tx.send(pack(&conn, &reply)).await?; continue } Some(Ok(v)) => v };
                let view_request = v.get("m").and_then(Value::as_str).is_some_and(|m| m.starts_with("view."));
                let asked = std::time::Instant::now();
                let ask = async { match beside.as_mut() { Some(b) => b.request(&hub, &mut conn, &v).await, None => hub.request(&mut conn, &v).await } };
                let out = {
                    let done = tokio::sync::Notify::new(); let tells = v["m"].as_str().is_some_and(|m| TELLS.contains(&m));
                    let (say, mut words) = tokio::sync::mpsc::unbounded_channel();
                    let (out, end) = tokio::join!(async { let out = if view_request { drop(say); ask.await } else { WORDS.scope(say, ask).await }; done.notify_one(); out }, meanwhile(tells, &done, &mut tx, &mut outbox, &mut words, &mut beat, enc));
                    if let Some(end) = end { return end }
                    while let Ok(x) = words.try_recv() { tx.send(pack(&conn, &x)).await?; }
                    out
                };
                for f in out { tx.send(pack(&conn, &f)).await?; }
                if view_request { cost = asked.elapsed(); notified_rev = conn.lastrev; due = None; (grew, grew_told) = (false, false); }
                else if !conn.view_id.is_empty() {
                    // A client's own mutating RPC (turn.start, bots.say, bots.post...) already committed: tell its open view right away instead of waiting `change_gap(cost)`.
                    let rev = hub.revision().await;
                    if rev != conn.lastrev && notified_rev <= conn.lastrev {
                        tx.send(pack(&conn, &hub.notice(&conn, rev))).await?;
                        notified_rev = rev;
                        due = None;
                    }
                }
            }
            n = changes.recv() => { match n { Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => if !conn.view_id.is_empty() { due = Some(gather::due(due, tokio::time::Instant::now(), change_gap(cost), hub.news.waits(&conn.target, &mut heard))) }, Err(_) => return Ok(()) } }
            _ = async { match due { Some(t) => tokio::time::sleep_until(t).await, None => std::future::pending().await } } => {
                due = None; let rev = hub.revision().await;
                if (rev != conn.lastrev || grew) && notified_rev <= conn.lastrev && !grew_told {
                    tx.send(pack(&conn, &hub.notice(&conn, rev))).await?;
                    notified_rev = rev; grew_told = grew;
                }
            }
            p = paras.recv() => {
                // (a receiver that fell behind may have missed this thread's)
                if !matches!(&p, Ok(t) if !hub.paras.watched_by(conn.client, t)) && !conn.view_id.is_empty() {
                    grew = true;
                    if due.is_none() { due = Some(tokio::time::Instant::now() + change_gap(cost)) }
                }
            }
            late = beside::late(&mut beside) => { for f in late { tx.send(pack(&conn, &f)).await?; } }
            f = outbox.recv() => { let Some(f) = f else { return Ok(()) }; tx.send(match f { hub::Out::Value(v) => pack(&conn, &v), hub::Out::Raw(b) => Message::Binary(b.into()), hub::Out::Close => return Ok(()) }).await?; }
            _ = beat.tick() => { tx.send(pack(&conn, &json!({"t":"hb"}))).await?; }
        }
    }
}

/// The plain wire stream: `log` from `since`
/// (honoured only for this log's `origin`), `live`, `info`, then every commit as `changes`, streamed text as
/// `delta`/`delta_end`. One cursor (`sent`) over the log: no commit is skipped or repeated, whatever the timing.
pub async fn wire(hub: Arc<Hub>, s: TcpStream, since: usize, origin_asked: String, token: String) -> Result<()> {
    let _ = s.set_nodelay(true);
    let mut cfg = WebSocketConfig::default(); cfg.max_message_size = Some(524288); cfg.max_frame_size = Some(524288);
    let (mut tx, mut rx) = tokio_tungstenite::accept_async_with_config(s, Some(cfg)).await?.split();
    let (mut conn, _) = hub.connect(true);
    let mut outbox = hub.attach(conn.client);
    struct Detach(Arc<Hub>, u64); impl Drop for Detach { fn drop(&mut self) { self.0.detach(self.1) } }
    let _detach = Detach(hub.clone(), conn.client);
    if !hub.admit_blocking(conn.client, token.clone()).await { return Ok(()) }
    // atomic join point: the length now, and a subscription taken under the same lock as commits
    let (mut changes, mut deltas) = (hub.changed.subscribe(), hub.frames.subscribe());
    let n0 = hub.store.len(); // subscribed first: a commit after this point is announced, and the cursor below reads from `sent`
    let mine = origin(&hub);
    let from = if origin_asked == mine && since <= n0 { since } else { 0 };
    let mut sent = from;
    let mut first = true;
    while sent < n0 || first {
        let to = (sent + 2000).min(n0);
        let lines = hub.store.range(sent, to)?;
        let items: Vec<Value> = lines.iter().filter_map(|l| Hub::wire_item(l)).collect();
        let frame = if first { json!({"t":"log","since":from,"origin":mine,"version":hub.cfg.version,"info":hub.log_info(),"items":items}) } else { json!({"t":"changes","items":items}) };
        tx.send(pack(&conn, &frame)).await?; sent = to; first = false;
    }
    tx.send(pack(&conn, &hub.live_frame())).await?;
    tx.send(pack(&conn, &hub.info_frame())).await?;
    let mut beat = tokio::time::interval(Duration::from_millis(15000)); beat.tick().await;
    loop {
        tokio::select! {
            m = rx.next() => {
                let Some(m) = m else { return Ok(()) };
                let m = m?;
                if matches!(m, Message::Close(_)) { return Ok(()) }
                let v = match decode(&m) { None => continue, Some(Err(reply)) => { tx.send(pack(&conn, &reply)).await?; continue } Some(Ok(v)) => v };
                // a plain stream has no views: hub answers a view method there STALE_CONNECTION
                if v.get("m").and_then(Value::as_str).map_or(false, |m| m.starts_with("view.")) { tx.send(pack(&conn, &hub::error(&v["id"], "STALE_CONNECTION"))).await?; continue }
                let frames = hub.request(&mut conn, &v).await;
                // events the request committed (project.add, turn.start...) reach this client before the reply that names them
                loop {
                    let upto = hub.store.len(); if sent >= upto { break }
                    let to = (sent + 500).min(upto);
                    let lines = hub.store.range(sent, to)?;
                    let items: Vec<Value> = lines.iter().filter_map(|l| Hub::wire_item(l)).collect();
                    sent = to; tx.send(pack(&conn, &json!({"t":"changes","items":items}))).await?;
                }
                for f in frames { tx.send(pack(&conn, &f)).await?; }
            }
            n = changes.recv() => {
                if let Err(tokio::sync::broadcast::error::RecvError::Closed) = n { return Ok(()) }
                // everything committed since the cursor, in order, in frames of bounded size
                loop {
                    let upto = hub.store.len(); if sent >= upto { break }
                    let to = (sent + 500).min(upto);
                    let lines = hub.store.range(sent, to)?;
                    let items: Vec<Value> = lines.iter().filter_map(|l| Hub::wire_item(l)).collect();
                    sent = to; tx.send(pack(&conn, &json!({"t":"changes","items":items}))).await?;
                }
            }
            d = deltas.recv() => { if let Ok(f) = d { tx.send(pack(&conn, &f)).await?; } }
            f = outbox.recv() => { let Some(f) = f else { return Ok(()) }; tx.send(match f { hub::Out::Value(v) => pack(&conn, &v), hub::Out::Raw(b) => Message::Binary(b.into()), hub::Out::Close => return Ok(()) }).await?; }
            _ = beat.tick() => { tx.send(pack(&conn, &json!({"t":"hb"}))).await?; }
        }
    }
}

fn local_view_socket(loopback: bool, headers: &[(String, String)]) -> bool {
    crate::net::owner::trusted(loopback, headers) && !headers.iter().any(|(name, _)| {
        let name = name.to_ascii_lowercase();
        name == "origin" || name == "forwarded" || name.starts_with("x-forwarded-")
    })
}

#[cfg(test)]
#[test]
fn only_a_direct_local_view_socket_can_host_a_desktop_frame() {
    let host = ("Host".to_owned(), "localhost".to_owned());
    assert!(local_view_socket(true, std::slice::from_ref(&host)));
    assert!(!local_view_socket(false, std::slice::from_ref(&host)));
    assert!(!local_view_socket(true, &[("Host".into(), "remote.example".into())]));
    for header in ["Origin", "Forwarded", "X-Forwarded-Port", "X-Forwarded-Host", "X-Forwarded-For", "Tailscale-User-Login"] {
        assert!(!local_view_socket(true, &[host.clone(), (header.into(), "value".into())]));
    }
}

/// A connection from a listener that has no opinion on its peer: untrusted.
#[cfg(test)]
pub async fn serve(hub: Arc<Hub>, s: TcpStream) -> Result<()> { serve_with(hub, s, false).await }
/// `trusted`: the listener decided this socket's peer is the owner's own device (the tailnet listener, after whois) or loopback
/// (Accept.local). It reaches handlers as `Req.trusted`; it is never a credential.
pub async fn serve_with(hub: Arc<Hub>, s: TcpStream, trusted: bool) -> Result<()> {
    let mut s = s;
    // a connection kept after a picture (term/shots.rs) comes back here: its next request is any request, through the same door
    let mut seat: Option<crate::term::shots::Seat> = None;
    let mut kept = false;
    loop {
    let mut buf = vec![0u8; 16384];
    let mut tries = 0;
    let (head_len, req) = loop {
        let n = if kept && tries == 0 { match tokio::time::timeout(crate::term::shots::KEPT_IDLE, s.peek(&mut buf)).await { Ok(n) => n?, Err(_) => { s.shutdown().await.ok(); return Ok(()) } } } else { s.peek(&mut buf).await? };
        if n == 0 { return Ok(()) }
        let mut hs = [httparse::EMPTY_HEADER; 64];
        let mut r = httparse::Request::new(&mut hs);
        match r.parse(&buf[..n]) {
            Ok(httparse::Status::Complete(len)) => break (len, { let mut q = Req::new(r.method.unwrap_or(""), r.path.unwrap_or("/"),
                r.headers.iter().map(|h| (h.name.to_string(), String::from_utf8_lossy(h.value).into_owned())).collect()); q.peer = s.peer_addr().ok(); q.trusted = trusted; q }),
            Ok(httparse::Status::Partial) if n < buf.len() && tries < 200 => { tries += 1; tokio::time::sleep(Duration::from_millis(10)).await }
            _ => { s.write_all(&response("400 Bad Request", "text/plain; charset=utf-8", "", b"bad request")).await.ok(); return Ok(()) }
        }
    };
    if req.route() == "/far/ws" && req.header("upgrade").eq_ignore_ascii_case("websocket") {
        return Box::pin(crate::net::peerws::accept(hub, s, req, head_len)).await;
    }
    if req.route() == "/ws" && req.header("upgrade").eq_ignore_ascii_case("websocket") {
        let grant = match require_http_auth(&hub, &req, HttpAuth::Standard, AuthReject::Plain) {
            Ok(g) => g,
            Err(deny) => {
                let mut sink = vec![0u8; head_len]; s.read_exact(&mut sink).await?;
                s.write_all(&deny).await?; s.shutdown().await.ok(); return Ok(());
            }
        };
        let local = local_view_socket(req.peer.is_some_and(|p| p.ip().is_loopback()), &req.headers);
        if req.param("data") == "1" { return Box::pin(crate::data::socket(hub, s, req.param("enc") == "json", grant.token, req.header("host").to_string(), z::choose(&req.param("z")), local)).await } // the phone data API (docs/PHONE-DATA.md)
        let (view, mobile) = (req.param("view") == "1", req.param("mobile") == "1");
        // BACKPLANE_WS_DEBUG=1: what the client offers on the upgrade (does it ask for permessage-deflate?), once per connection, to stderr
        if std::env::var("BACKPLANE_WS_DEBUG").map_or(false, |v| v == "1") { eprintln!("ws upgrade: extensions={:?} user-agent={:?}", req.header("sec-websocket-extensions"), req.header("user-agent")) }
        if !view { // the plain wire stream: log, live, changes, deltas
            return Box::pin(wire(hub, s, req.param("since").parse().unwrap_or(0), req.param("origin"), grant.token)).await;
        }
        if !mobile { // renderer web is dropped
            let mut sink = vec![0u8; head_len]; s.read_exact(&mut sink).await?;
            s.write_all(&response("400 Bad Request", "text/plain; charset=utf-8", "", b"this hub serves renderer mobile only")).await?; s.shutdown().await.ok(); return Ok(());
        }
        return Box::pin(socket_inner(hub, s, req.param("enc") == "cbor", grant.token, local, z::choose(&req.param("z")), req.param("up") == "1" && req.param("upv") == "2" && req.param("dict")==cbor::view_keys::version(), req.param("tb") == "1", req.param("late") == "1")).await;
    }
    let mut sink = vec![0u8; head_len]; s.read_exact(&mut sink).await?;
    match crate::term::shots::answer(&hub, &mut s, &req, &mut seat).await? {
        crate::term::shots::Answered::Kept => { kept = true; continue }
        crate::term::shots::Answered::Closed => { s.shutdown().await.ok(); return Ok(()) }
        crate::term::shots::Answered::No => { drop(seat); return Box::pin(http(&hub, s, req)).await }
    }
    }
}



#[cfg(test)]
mod tests;
pub(crate) mod json_patch;
pub mod bytepatch;
pub mod z;
pub mod beside;
pub mod gather;
#[path = "../../../view_uplink.rs"]
#[allow(dead_code)] // shared with native/gpui: host uses the decoder side
mod uplink;
fn uplink_value(b:&[u8])->Option<Value>{cbor::decode(b).ok()}
