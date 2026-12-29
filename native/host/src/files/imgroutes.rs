//! The HTTP side of message images (mimg.rs) and attachments (attach.rs): GET /message-image, the subscriber that keeps a snapshot of each
//! image an assistant message names, and (once api::Body exists in the tree) POST /attach.
use super::{fm, mimg, serve};
use crate::{api::{Fut, HttpHandler, HttpReply}, auth::Req, hub::Hub};
use serde_json::Value;
use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};

fn snapshot_with_roots(home: &std::path::Path, roots: &[std::path::PathBuf], entry: &str, src: &str, thread: &str) -> Result<mimg::Snap, &'static str> {
    mimg::snapshot_with_link(home, entry, src, thread, || {
        super::share::open_checked(super::share::Who::Native, roots, home, src).map(|opened| opened.file)
    })
}

pub fn start(hub: &Arc<Hub>) {
    // `retained`: how many log lines the snapshot loop has read; a request waits for it to reach the log's length it saw on arrival
    let retained = Arc::new(AtomicUsize::new(hub.store.len()));
    hub.register_http(Arc::new(MessageImage { retained: retained.clone() }));
    hub.register_http(Arc::new(super::attach_http::Attach));
    let h = hub.clone();
    tokio::spawn(async move { retain_loop(h, retained).await });
    let home = hub.cfg.home.clone();
    tokio::spawn(async move { loop {
        let h = home.clone(); let _ = tokio::task::spawn_blocking(move || super::waiting::sweep(&h, super::waiting::KEEP)).await;
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    } });
}
/// The longest a request waits for the snapshot loop to catch up with the log (a message naming several 24 MiB images is read, hashed and written one at a time).
const CATCH_UP: std::time::Duration = std::time::Duration::from_secs(5);
const CHUNK: usize = 200;

/// The snapshot a message's image is served from (the same for /message-image and the phones' attachment.get): the ref hub kept, else the message looked up in the
/// recent log, its own text authorizing the path; None for anything else and for a deleted thread's.
#[cfg(test)]
pub async fn find_snapshot(hub: &Arc<Hub>, retained: Option<&Arc<AtomicUsize>>, entry: &str, path: &str) -> Option<mimg::Snap> {
    snapshot_state(hub, retained, entry, path).await?.ok()
}

pub(crate) struct Pending;

/// None is unavailable. Only an authorized message can report a transient failure.
pub(crate) async fn snapshot_state(hub: &Arc<Hub>, retained: Option<&Arc<AtomicUsize>>, entry: &str, path: &str) -> Option<Result<mimg::Snap, Pending>> {
    if entry.is_empty() || entry.contains('\0') || entry.len() > 1024 || path.len() > 1024 { return None }
    if let Some((thread, msg)) = entry.split_once('|').filter(|(t, _)| t.contains('~')) {
        return fetch_peer_image(hub, thread, msg, path).await
    }
    local_snapshot(hub, retained, entry, path, None).await
}

async fn local_snapshot(hub: &Arc<Hub>, retained: Option<&Arc<AtomicUsize>>, entry: &str, path: &str, expected: Option<&str>) -> Option<Result<mimg::Snap, Pending>> {
    if !mimg::is_image(path) || !mimg::no_climb(path) { return None }
    let home = hub.cfg.home.clone();
    // snapshots before it announces the message; here the loop runs just after the commit. Wait (up to CATCH_UP) while the loop is
    // behind the log as it stood when this request arrived, then look once: an image the message named is there by then.
    let target = hub.store.len(); let t0 = std::time::Instant::now();
    if let Some(r) = retained { while r.load(Ordering::Acquire) < target && t0.elapsed() < CATCH_UP { tokio::time::sleep(std::time::Duration::from_millis(25)).await } }
    let (h, e, p) = (home, entry.to_string(), path.to_string());
    let looked = tokio::task::spawn_blocking(move || mimg::lookup(&h, &e, &p)).await;
    let (hub2, e, p) = (hub.clone(), entry.to_string(), path.to_string());
    let s = match looked {
        Ok(Ok(s)) => match tokio::task::spawn_blocking(move || adopt_ref(&hub2, s, &e, &p)).await { Ok(Some(s)) => s, _ => return None },
        _ => {
            if expected.is_none() && crate::net::far::is(entry) && std::path::Path::new(path).starts_with(hub.cfg.home.join("room-images")) {
                return crate::bots::api::mirrored_snapshot(hub, entry, path).await.map(Ok)
            }
            let key = (hub.cfg.home.clone(), mimg::ref_name(entry, path));
            let (owner, until) = match recent(&key) {
                Some(owner) => owner?,
                None => {
                    let found = tokio::task::spawn_blocking(move || find_message(&hub2, &e)).await.ok().flatten();
                    let owner = found.filter(|(_, text, _)| mimg::message_allowed(text, path))
                        .map(|(owner, text, at)| (owner, pending_until(&text, path, at)));
                    remember(key, owner.clone());
                    owner?
                }
            };
            if expected.is_some_and(|t| t != owner) || owner_deleted(hub, &owner).await { return None }
            let roots = super::share::ensure_roots(hub).await;
            let (h, e, p) = (hub.cfg.home.clone(), entry.to_string(), path.to_string());
            match tokio::task::spawn_blocking(move || snapshot_with_roots(&h, &roots, &e, &p, &owner)).await.ok()? {
                Ok(s) => s,
                Err("Image pending" | "Image changed" | "Image truncated") => return (crate::hub::now_ms() / 1000 < until).then_some(Err(Pending)),
                Err(_) => return None,
            }
        }
    };
    if expected.is_some() && expected != s.thread.as_deref() { return None }
    if let Some(owner) = &s.thread { if owner_deleted(hub, owner).await { return None } }
    Some(Ok(s))
}

// Scoped to an owned, shared thread by Feed::allowed. Never forward an
// incoming image request to a third hub. The owner verifies both the exact
// message grant and the owning thread before returning a pending status or bytes.
const PIECE: usize = 1 << 20;
pub(super) async fn image_piece(hub: &Arc<Hub>, p: &Value) -> Option<Value> {
    use base64::Engine;
    use serde_json::json;
    let thread = p["thread"].as_str()?;
    let entry = p["entry"].as_str()?;
    let path = p["path"].as_str()?;
    let at = usize::try_from(p["at"].as_u64()?).ok()?;
    if thread.is_empty() || thread.contains('~') || entry.is_empty() || entry.contains('\0') || entry.len() > 1024 || path.len() > 1024 { return None }
    let snap = match local_snapshot(hub, None, entry, path, Some(thread)).await? {
        Ok(snap) => snap,
        Err(_) => return Some(json!({"pending":true})),
    };
    tokio::task::spawn_blocking(move || {
        use std::io::{Read, Seek, SeekFrom};
        let hash = snap.path.file_stem()?.to_str()?;
        let mut f = std::fs::File::open(&snap.path).ok()?;
        let n = usize::try_from(f.metadata().ok()?.len()).ok()?;
        if n as u64 > mimg::MI_BYTES || at >= n { return None }
        f.seek(SeekFrom::Start(at as u64)).ok()?;
        let mut bytes = vec![0; PIECE.min(n-at)];
        f.read_exact(&mut bytes).ok()?;
        Some(json!({"sha":hash,"size":n,"data":base64::engine::general_purpose::STANDARD.encode(bytes)}))
    }).await.ok()?
}

async fn fetch_peer_image(hub: &Arc<Hub>, thread: &str, entry: &str, path: &str) -> Option<Result<mimg::Snap, Pending>> {
    use base64::Engine;
    let (link, tid) = thread.split_once('~')?;
    if ![link, tid].iter().all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
        || entry.is_empty() || !mimg::peer_image(path) { return None }
    let mut bytes = Vec::new();
    let mut expected = None;
    loop {
        let q = serde_json::json!({"thread":thread,"entry":entry,"path":path,"at":bytes.len()});
        let reply = hub.far_ask(0, "files.messageImage", &q).await?;
        if reply["ok"] != true { return None }
        let r = &reply["result"];
        if r["pending"] == true { return Some(Err(Pending)) }
        let size = usize::try_from(r["size"].as_u64()?).ok()?;
        let hash = r["sha"].as_str()?;
        if size as u64 > mimg::MI_BYTES || size <= bytes.len() || hash.len() != 64 { return None }
        let identity = (size, hash.to_string());
        if expected.get_or_insert_with(|| identity.clone()) != &identity { return None }
        let data = r["data"].as_str()?;
        if data.len() > PIECE * 2 { return None }
        let piece = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
        if piece.len() != PIECE.min(size - bytes.len()) { return None }
        bytes.extend_from_slice(&piece);
        if bytes.len() == size {
            let (home, thread) = (hub.cfg.home.clone(), thread.to_string());
            return tokio::task::spawn_blocking(move || mimg::peer_snapshot(&home, &bytes, &identity.1, thread)).await.ok()?.map(Ok)
        }
    }
}

struct MessageImage { retained: Arc<AtomicUsize> }
impl HttpHandler for MessageImage {
    fn routes(&self) -> &'static [&'static str] { &["/message-image"] }
    /// Hub HTTP middleware (`wire::require_http_auth` / `webingress`) already authenticated the caller
    /// (hub root token, paired device token from `devices-v1.json`/`Registry`, or paired browser cookie).
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            snapshot_response(hub, req, Some(&self.retained)).await
        })
    }
}

/// Serve a snapshot already authorized by the native or browser HTTP boundary.
pub(crate) async fn snapshot_response(hub: &Arc<Hub>, req: &Req, retained: Option<&Arc<AtomicUsize>>) -> HttpReply {
    let (entry, path) = (super::fm::percent_decode(&req.param("entry")), super::fm::percent_decode(&req.param("path")));
    let unavailable = || HttpReply::text("404 Not Found", "Image unavailable");
    let s = match snapshot_state(hub, retained, &entry, &path).await {
        Some(Ok(s)) => s,
        Some(Err(_)) => {
            let mut reply = unavailable();
            reply.extra = "Cache-Control: no-store\r\nX-Backplane-Image: pending\r\n".into();
            return reply
        }
        None => return unavailable(),
    };
    let (p, ct) = (s.path.to_string_lossy().into_owned(), fm::ctype(&s.path.to_string_lossy()));
    tokio::task::spawn_blocking(move || serve::send(&p, ct, "")).await.unwrap_or_else(|_| unavailable())
}

/// MessageImage.changes: after a commit, each image an assistant message names gets its snapshot (a missing or rejected image never stops delivery).
/// Lines are read CHUNK at a time (a lagging receiver or a long gap never loads everything missed at once); `retained` follows the log.
async fn retain_loop(hub: Arc<Hub>, retained: Arc<AtomicUsize>) {
    let mut rx = hub.subscribe();
    let mut seen = retained.load(Ordering::Acquire);
    loop {
        match rx.recv().await { Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {} Err(_) => return }
        loop {
            let now = hub.store.len();
            if now <= seen { break }
            let to = (seen + CHUNK).min(now);
            let lines = hub.store.range(seen, to).unwrap_or_default(); seen = to;
            let home = hub.cfg.home.clone();
            let roots = super::share::ensure_roots(&hub).await;
            let _ = tokio::task::spawn_blocking(move || { for l in lines { retain_line_with_roots(&home, &roots, &l) } }).await;
            retained.store(seen, Ordering::Release);
        }
    }
}
/// How far back a request looks for a message with no ref: lines and time.
const SCAN_LINES: usize = 200_000;
const SCAN_TIME: std::time::Duration = std::time::Duration::from_secs(2);
fn pending_until(text: &str, path: &str, at: u64) -> u64 {
    let explicit = text.split("![pending").skip(1).any(|part| {
        part.split_once("](").and_then(|(_, after)| after.split_once(')'))
            .is_some_and(|(target, _)| mimg::message_allowed(target, path))
    });
    at.saturating_add(if explicit { 7 * 86400 } else { 86400 })
}
fn find_message(hub: &Hub, entry: &str) -> Option<(String, String, u64)> {
    let (mut to, floor, t0) = (hub.store.len(), hub.store.len().saturating_sub(SCAN_LINES), std::time::Instant::now());
    let needle = format!("\"{}\"", entry.replace('\\', "\\\\").replace('"', "\\\""));
    while to > floor && t0.elapsed() < SCAN_TIME {
        let from = to.saturating_sub(CHUNK * 5).max(floor);
        for l in hub.store.range(from, to).ok()?.iter().rev() {
            if !l.contains(&needle) { continue }
            if l.contains("\"MessagePosted\"") {
                let v: Value = serde_json::from_str(l).ok()?;
                if v["$"] == "MessagePosted" && v["role"] == "assistant" && v["msg"].as_str() == Some(entry) {
                    return Some((v["thread"].as_str().unwrap_or("").to_string(), v["text"].as_str().unwrap_or("").to_string(), v["at"].as_u64().unwrap_or(0)))
                }
            } else if l.contains("\"RoomPosted\"") {
                let v: Value = serde_json::from_str(l).ok()?;
                if v["$"] == "RoomPosted" && v["guard"] != true && v["id"].as_str() == Some(entry) {
                    let th = v["thread"].as_str().unwrap_or("");
                    let owner = if !th.is_empty() { th.to_string() } else { format!("room:{}", v["room"].as_str().unwrap_or("")) };
                    return Some((owner, v["text"].as_str().unwrap_or("").to_string(), v["at"].as_u64().unwrap_or(0)))
                }
            }
        }
        to = from;
    }
    None
}
async fn owner_deleted(hub: &Arc<Hub>, owner: &str) -> bool {
    if let Some(room) = owner.strip_prefix("room:") {
        if crate::net::far::is(room) { return crate::bots::api::room_link(hub, room).await.is_none() }
        let Some(b) = crate::bots::api::of_ptr(hub) else { return true };
        return b.world_read().await.room(room).map_or(true, |r| r.deleted);
    }
    hub.model().await.threads.get(owner).map_or(true, |t| t.deleted)
}
/// A ref hub wrote names no thread: look the message up, and write the owner (thread or room:<id>) into the ref (checked by `owner_deleted` after).
fn adopt_ref(hub: &Hub, s: mimg::Snap, entry: &str, path: &str) -> Option<mimg::Snap> {
    if s.thread.is_some() { return Some(s) }
    match find_message(hub, entry) {
        Some((owner, _, _)) => { mimg::set_thread(&hub.cfg.home, entry, path, &owner); Some(mimg::Snap { thread: Some(owner), ..s }) }
        None => Some(s), // older than the scan reaches: the ref proves a message named it; the thread cannot be checked
    }
}
// Cache only the immutable message grant, never file availability or owner liveness.
// A visible pending card can retry without scanning 200k log lines on every request.
type GrantKey = (std::path::PathBuf, String);
type Grant = (String, u64);
type Grants = std::collections::HashMap<GrantKey, (std::time::Instant, Option<Grant>)>;
static GRANTS: std::sync::LazyLock<std::sync::Mutex<Grants>> = std::sync::LazyLock::new(Default::default);
const GRANT_FOR: std::time::Duration = std::time::Duration::from_secs(60);
fn recent(key: &GrantKey) -> Option<Option<Grant>> {
    GRANTS.lock().unwrap().get(key).filter(|(t, _)| t.elapsed() < GRANT_FOR).map(|(_, owner)| owner.clone())
}
fn remember(key: GrantKey, owner: Option<Grant>) {
    let mut m = GRANTS.lock().unwrap();
    if m.len() >= 1024 {
        m.retain(|_, (t, _)| t.elapsed() < GRANT_FOR);
        if m.len() >= 1024 { m.clear() }
    }
    m.insert(key, (std::time::Instant::now(), owner));
}
pub fn retain_line_with_roots(home: &std::path::Path, roots: &[std::path::PathBuf], line: &str) {
    if line.contains("\"MessagePosted\"") && line.contains("assistant") {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        if v["$"] != "MessagePosted" || v["role"] != "assistant" { return }
        let (thread, msg, text) = (v["thread"].as_str().unwrap_or(""), v["msg"].as_str().unwrap_or(""), v["text"].as_str().unwrap_or(""));
        if msg.is_empty() || !mimg::may(text) { return }
        for p in mimg::paths(text) { let _ = snapshot_with_roots(home, roots, msg, &p, thread); }
    } else if line.contains("\"RoomPosted\"") {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        if v["$"] != "RoomPosted" || v["guard"] == true { return }
        let (id, text) = (v["id"].as_str().unwrap_or(""), v["text"].as_str().unwrap_or(""));
        if id.is_empty() || !mimg::may(text) { return }
        let th = v["thread"].as_str().unwrap_or("");
        let owner = if !th.is_empty() { th.to_string() } else { format!("room:{}", v["room"].as_str().unwrap_or("")) };
        for p in mimg::paths(text) { let _ = snapshot_with_roots(home, roots, id, &p, &owner); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn png() -> Vec<u8> { let mut p = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 4, 0, 0, 0, 4, 8, 6, 0, 0, 0]; p.extend([0u8; 16]); p.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82"); p }

    #[test]
    fn only_the_marked_path_gets_a_week() {
        let text = "![pending: view](file:///render%20one.png) /other.png";
        assert_eq!(pending_until(text, "/render one.png", 1), 1 + 7 * 86400);
        assert_eq!(pending_until(text, "/other.png", 1), 1 + 86400);
    }

    async fn serve_port(hub: &Arc<Hub>) -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let hub = hub.clone();
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = l.accept().await else { break };
                let h = hub.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });
        port
    }

    async fn raw_get(port: u16, target: &str, extra_headers: &str) -> (String, String, Vec<u8>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra_headers}Connection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.unwrap();
        let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&out[..split]).into_owned();
        let status = head.lines().next().unwrap_or("").strip_prefix("HTTP/1.1 ").unwrap_or("").to_string();
        (status, head, out[split + 4..].to_vec())
    }

    async fn get(port: u16, tok: &str, entry: &str, path: &str) -> (String, String, Vec<u8>) {
        let target = format!("/message-image?entry={entry}&path={}", path.replace('/', "%2F"));
        let auth = if tok.is_empty() { String::new() } else { format!("Authorization: Bearer {tok}\r\n") };
        raw_get(port, &target, &auth).await
    }

    #[tokio::test] async fn message_image_accepts_root_and_paired_device_tokens_and_rejects_revoked_or_missing() {
        use sha2::{Digest, Sha256};
        let home = crate::plat::tmp::canonical("mi-paired-auth");
        let a = home.join("src/render.png");
        std::fs::create_dir_all(a.parent().unwrap()).unwrap();

        let pa = a.to_string_lossy().into_owned();
        let ev = |v: Value| v.to_string();
        std::fs::write(home.join("events.jsonl"), [
            ev(json!({"$":"ProjectCreated","id":"p1","title":"p","root":"/x","at":1})),
            ev(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})),
            ev(json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"assistant","text":format!("render\n{pa}"),"at":crate::hub::now_ms()/1000})),
        ].join("\n") + "\n").unwrap();
        let root_tok = "0123456789abcdef-root-token";
        let dev_live = "0123456789abcdef0123456789abcdef";
        let dev_revoked = "fedcba9876543210fedcba9876543210";
        let dev_unknown = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let dev_live_id = "11111111111111111111111111111111";
        let dev_rev_id = "22222222222222222222222222222222";
        std::fs::write(home.join("token"), format!("{root_tok}\n")).unwrap();
        let hash = |s: &str| hex::encode(Sha256::digest(s.as_bytes()));
        std::fs::write(home.join("devices-v1.json"), json!({
            "version": 1,
            "owner": hash(root_tok),
            "devices": [
                {"id": dev_live_id, "name": "Remote Desktop", "hash": hash(dev_live), "revoked": false, "lastSeen": 1},
                {"id": dev_rev_id, "name": "Old Laptop", "hash": hash(dev_revoked), "revoked": true, "lastSeen": 1}
            ],
            "invitations": []
        }).to_string()).unwrap();

        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.17.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        start(&hub);
        let port = serve_port(&hub).await;
        let path_q = format!("/message-image?entry=m1&path={}", pa.replace('/', "%2F"));

        // Only the exact path named by this assistant message gets a retry signal.
        let other = format!("{pa}.png");
        let (_, head, _) = get(port, dev_live, "m1", &other).await;
        assert!(!head.contains("X-Backplane-Image"));
        for partial in [None, Some(0), Some(5), Some(24), Some(png().len()-1)] {
            if let Some(n) = partial { std::fs::write(&a, &png()[..n]).unwrap() }
            let (st, head, _) = get(port, dev_live, "m1", &pa).await;
            assert_eq!(st, "404 Not Found");
            assert!(head.contains("X-Backplane-Image: pending"), "{head}");
            assert!(head.contains("no-store"));
            assert!(mimg::lookup(&home, "m1", &pa).is_err());
        }
        std::fs::write(&a, b"<html>").unwrap();
        let (_, head, _) = get(port, dev_live, "m1", &pa).await;
        assert!(!head.contains("X-Backplane-Image"));
        std::fs::write(&a, png()).unwrap();

        // (a) Root token via Bearer, Cookie, and ?token=
        let (st, _, body) = raw_get(port, &path_q, &format!("Authorization: Bearer {root_tok}\r\n")).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice()), "root Bearer");
        let (st, _, body) = raw_get(port, &path_q, &format!("Cookie: bp_token={root_tok}\r\n")).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice()), "root Cookie");
        let (st, _, body) = raw_get(port, &format!("{path_q}&token={root_tok}"), "").await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice()), "root query");

        // (b) Paired device token from devices-v1.json via Bearer (including lowercase scheme), Cookie, and ?token=
        let (st, _, body) = raw_get(port, &path_q, &format!("Authorization: Bearer {dev_live}\r\n")).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice()), "paired device Bearer");
        let (st, _, body) = raw_get(port, &path_q, &format!("Authorization: bearer {dev_live}\r\n")).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice()), "paired device lowercase bearer");
        let (st, _, body) = raw_get(port, &path_q, &format!("Cookie: bp_token={dev_live}\r\n")).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice()), "paired device Cookie");
        let (st, _, body) = raw_get(port, &format!("{path_q}&token={dev_live}"), "").await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice()), "paired device query");

        // (c) Revoked and invalid/unknown tokens -> 401 with WWW-Authenticate: Bearer
        for (label, hdr) in [
            ("revoked", format!("Authorization: Bearer {dev_revoked}\r\n")),
            ("unknown-hex", format!("Authorization: Bearer {dev_unknown}\r\n")),
            ("wrong", "Authorization: Bearer wrong\r\n".to_string()),
        ] {
            let (st, head, _) = raw_get(port, &path_q, &hdr).await;
            assert_eq!(st, "401 Unauthorized", "{label}: {head}");
            assert!(head.contains("WWW-Authenticate: Bearer"), "{label}: {head}");
        }

        // (d) Missing token -> 401 with WWW-Authenticate: Bearer
        let (st, head, _) = raw_get(port, &path_q, "").await;
        assert_eq!(st, "401 Unauthorized", "missing: {head}");
        assert!(head.contains("WWW-Authenticate: Bearer"), "missing: {head}");

        // Live pairing::Registry integration: enrolling a fresh device works, and revoking it immediately returns 401.
        let reg = Arc::new(crate::net::pairing::Registry::open(&home, root_tok).unwrap());
        hub.auth.set_pairing(reg.clone());
        let (st, _, body) = raw_get(port, &path_q, &format!("Authorization: Bearer {dev_live}\r\n")).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice()), "registry-backed live device");
        assert_eq!(reg.revoke(dev_live_id)["ok"], true);
        let (st, _, _) = raw_get(port, &path_q, &format!("Authorization: Bearer {dev_live}\r\n")).await;
        assert_eq!(st, "401 Unauthorized", "immediately denied after live revoke");
    }

    #[tokio::test] async fn symlink_to_shared_project_image_serves_and_keeps_snapshot() {
        let home = crate::plat::tmp::canonical("misym");
        let proj = crate::plat::tmp::canonical("misym-proj");
        let old = crate::plat::tmp::canonical("misym-old");
        let outside = crate::plat::tmp::canonical("misym-out");
        let shared = proj.join("renders/board.png");
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        let v1 = png();
        let mut v2 = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 8, 0, 0, 0, 8, 8, 6, 0, 0, 0];
        v2.extend([1u8; 16]); v2.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
        std::fs::write(&shared, &v1).unwrap();
        let secret = outside.join("secret.png");
        std::fs::write(&secret, &v1).unwrap();
        let ok_link = old.join("preview.png");
        let bad_link = old.join("escape.png");
        crate::plat::fs::symlink(&shared, &ok_link).unwrap();
        crate::plat::fs::symlink(&secret, &bad_link).unwrap();
        let (ok_p, bad_p) = (ok_link.to_string_lossy().into_owned(), bad_link.to_string_lossy().into_owned());
        let ev = |v: Value| v.to_string();
        std::fs::write(home.join("events.jsonl"), [
            ev(json!({"$":"ProjectCreated","id":"p1","title":"p","root":proj.to_string_lossy(),"at":1})),
            ev(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})),
            ev(json!({"$":"MessagePosted","thread":"t1","msg":"sym-old","role":"assistant","text":format!("board\n{ok_p}"),"at":3})),
            ev(json!({"$":"MessagePosted","thread":"t1","msg":"sym-bad","role":"assistant","text":format!("bad\n{bad_p}"),"at":4})),
        ].join("\n") + "\n").unwrap();
        std::fs::write(home.join("token"), "0123456789abcdef-test-token\n").unwrap();
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.17.2".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        start(&hub);
        let port = serve_port(&hub).await;
        let tok = "0123456789abcdef-test-token";

        // Scanned message with symlink pointing into shared project serves 200 OK
        let (st, _, body) = get(port, tok, "sym-old", &ok_p).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", v1.as_slice()));
        // Updating the render later does not alter the earlier message's snapshot
        std::fs::write(&shared, &v2).unwrap();
        let (st, _, body) = get(port, tok, "sym-old", &ok_p).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", v1.as_slice()));
        // Live commit via retain_loop snapshots the updated render through the symlink
        hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"sym-live","role":"assistant","text":format!("updated\n{ok_p}"),"at":5})).await.unwrap();
        for _ in 0..100 { if mimg::lookup(&home, "sym-live", &ok_p).is_ok() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
        let (st, _, body) = get(port, tok, "sym-live", &ok_p).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", v2.as_slice()));
        // Symlink pointing outside shared roots is still refused
        let (st, _, _) = get(port, tok, "sym-bad", &bad_p).await;
        assert_eq!(st, "404 Not Found");
    }
}
