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
}
/// The longest a request waits for the snapshot loop to catch up with the log (a message naming several 24 MiB images is read, hashed and written one at a time).
const CATCH_UP: std::time::Duration = std::time::Duration::from_secs(5);
const CHUNK: usize = 200;

fn pct(s: &str) -> String { // Att.unpct: percent-decoded, `+` stays, a bad escape stays
    let b = s.as_bytes(); let mut o = Vec::with_capacity(b.len()); let mut i = 0;
    let hx = |c: u8| (c as char).to_digit(16);
    while i < b.len() { match (b[i], b.get(i + 1).and_then(|c| hx(*c)), b.get(i + 2).and_then(|c| hx(*c))) { (b'%', Some(h), Some(l)) => { o.push((h * 16 + l) as u8); i += 3 } _ => { o.push(b[i]); i += 1 } } }
    String::from_utf8_lossy(&o).into_owned()
}

/// The snapshot a message's image is served from (the same for /message-image and the phones' attachment.get): the ref hub kept, else the message looked up in the
/// recent log, its own text authorizing the path; None for anything else and for a deleted thread's.
pub async fn find_snapshot(hub: &Arc<Hub>, retained: Option<&Arc<AtomicUsize>>, entry: &str, path: &str) -> Option<mimg::Snap> {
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
            if crate::net::far::is(entry) && std::path::Path::new(path).starts_with(hub.cfg.home.join("room-images")) {
                return crate::bots::api::mirrored_snapshot(hub, entry, path).await
            }
            if missed(entry, path) { return None }
            let found = tokio::task::spawn_blocking(move || find_message(&hub2, &e)).await.ok().flatten();
            let Some((owner, text)) = found else { remember_miss(entry, path); return None };
            if owner_deleted(hub, &owner).await || !mimg::message_allowed(&text, path) { remember_miss(entry, path); return None }
            let roots = super::share::ensure_roots(hub).await;
            let (h, e, p) = (hub.cfg.home.clone(), entry.to_string(), path.to_string());
            match tokio::task::spawn_blocking(move || snapshot_with_roots(&h, &roots, &e, &p, &owner).ok()).await { Ok(Some(s)) => s, _ => { remember_miss(entry, path); return None } }
        }
    };
    if let Some(owner) = &s.thread { if owner_deleted(hub, owner).await { return None } }
    Some(s)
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
    let (entry, path) = (pct(&req.param("entry")), pct(&req.param("path")));
    let unavailable = || HttpReply::text("404 Not Found", "Image unavailable");
    if !mimg::is_image(&path) || !mimg::no_climb(&path) { return unavailable() }
    let s = match find_snapshot(hub, retained, &entry, &path).await { Some(s) => s, None => return unavailable() };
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
fn find_message(hub: &Hub, entry: &str) -> Option<(String, String)> {
    let (mut to, floor, t0) = (hub.store.len(), hub.store.len().saturating_sub(SCAN_LINES), std::time::Instant::now());
    let needle = format!("\"{}\"", entry.replace('\\', "\\\\").replace('"', "\\\""));
    while to > floor && t0.elapsed() < SCAN_TIME {
        let from = to.saturating_sub(CHUNK * 5).max(floor);
        for l in hub.store.range(from, to).ok()?.iter().rev() {
            if !l.contains(&needle) { continue }
            if l.contains("\"MessagePosted\"") {
                let v: Value = serde_json::from_str(l).ok()?;
                if v["$"] == "MessagePosted" && v["role"] == "assistant" && v["msg"].as_str() == Some(entry) {
                    return Some((v["thread"].as_str().unwrap_or("").to_string(), v["text"].as_str().unwrap_or("").to_string()))
                }
            } else if l.contains("\"RoomPosted\"") {
                let v: Value = serde_json::from_str(l).ok()?;
                if v["$"] == "RoomPosted" && v["guard"] != true && v["id"].as_str() == Some(entry) {
                    let th = v["thread"].as_str().unwrap_or("");
                    let owner = if !th.is_empty() { th.to_string() } else { format!("room:{}", v["room"].as_str().unwrap_or("")) };
                    return Some((owner, v["text"].as_str().unwrap_or("").to_string()))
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
        Some((owner, _)) => { mimg::set_thread(&hub.cfg.home, entry, path, &owner); Some(mimg::Snap { thread: Some(owner), ..s }) }
        None => Some(s), // older than the scan reaches: the ref proves a message named it; the thread cannot be checked
    }
}
/// A miss that cost a scan is remembered for a minute (a page of old images must not cost a scan each).
static MISSES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(String, String), std::time::Instant>>> = std::sync::LazyLock::new(Default::default);
const MISS_FOR: std::time::Duration = std::time::Duration::from_secs(60);
fn missed(entry: &str, path: &str) -> bool { MISSES.lock().unwrap().get(&(entry.to_string(), path.to_string())).map_or(false, |t| t.elapsed() < MISS_FOR) }
fn remember_miss(entry: &str, path: &str) { let mut m = MISSES.lock().unwrap(); if m.len() >= 1024 { m.retain(|_, t| t.elapsed() < MISS_FOR); if m.len() >= 1024 { m.clear() } } m.insert((entry.to_string(), path.to_string()), std::time::Instant::now()); }
pub fn retain_line(home: &std::path::Path, line: &str) {
    retain_line_with_roots(home, &[], line);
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
    #[test] fn only_assistant_messages_make_snapshots() {
        let home = crate::plat::tmp::canonical("ir");
        let src = home.join("src"); std::fs::create_dir_all(&src).unwrap();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 4, 0, 0, 0, 4, 8, 6, 0, 0, 0]; png.extend([0u8; 16]);
        std::fs::write(src.join("a.png"), &png).unwrap(); let p = src.join("a.png").to_string_lossy().into_owned();
        let line = |role: &str, msg: &str| serde_json::json!({"$":"MessagePosted","thread":"t1","msg":msg,"role":role,"text":format!("here {p} ok"),"at":1}).to_string();
        retain_line(&home, &line("user", "m1")); assert!(mimg::lookup(&home, "m1", &p).is_err());
        retain_line(&home, &line("assistant", "m2")); let s = mimg::lookup(&home, "m2", &p).unwrap(); assert_eq!(s.thread.as_deref(), Some("t1")); assert_eq!(std::fs::read(&s.path).unwrap(), png);
        assert!(mimg::lookup(&home, "m2", "/other.png").is_err()); // only the exact spelling the message used
        assert_eq!(pct("%2Fa%20b+c%zz"), "/a b+c%zz");
    }

    fn png() -> Vec<u8> { let mut p = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 4, 0, 0, 0, 4, 8, 6, 0, 0, 0]; p.extend([0u8; 16]); p }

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

    // Hub.thread: a message committed live is snapshotted by the loop; one that is only in the log (no ref) is found by the bounded scan;
    // deleted threads, other entries, other spellings and a wrong credential get nothing
    #[tokio::test] async fn message_images_live_scanned_and_refused() {
        let home = crate::plat::tmp::canonical("mih");
        let (a, b) = (home.join("src/a.png"), home.join("src/b.png")); std::fs::create_dir_all(a.parent().unwrap()).unwrap(); std::fs::write(&a, png()).unwrap(); std::fs::write(&b, png()).unwrap();
        let (pa, pb) = (a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned());
        let ev = |v: Value| v.to_string();
        std::fs::write(home.join("events.jsonl"), [ev(json!({"$":"ProjectCreated","id":"p1","title":"p","root":"/x","at":1})), ev(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})),
            ev(json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"D","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3})), ev(json!({"$":"ThreadDeleted","id":"t2","at":4})),
            ev(json!({"$":"MessagePosted","thread":"t1","msg":"old1","role":"assistant","text":format!("older {pb}"),"at":5})), ev(json!({"$":"MessagePosted","thread":"t2","msg":"gone1","role":"assistant","text":format!("gone {pb}"),"at":6}))].join("\n") + "\n").unwrap();
        std::fs::write(home.join("token"), "0123456789abcdef-test-token\n").unwrap(); // the hub token file (main.rs makes it at start)
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        start(&hub);
        let port = serve_port(&hub).await;
        let tok = std::fs::read_to_string(home.join("token")).unwrap().trim().to_string();
        // live: committed after start, snapshotted by the loop
        hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"live1","role":"assistant","text":format!("see {pa} please"),"at":7})).await.unwrap();
        for _ in 0..100 { if mimg::lookup(&home, "live1", &pa).is_ok() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
        let (st, head, body) = get(port, &tok, "live1", &pa).await; assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice())); assert!(head.contains("Accept-Ranges: bytes") && head.contains("Content-Type: image/png"), "{head}");
        // an older message: no ref, found in the log, authorised by its own text
        let (st, _, _) = get(port, &tok, "old1", &pb).await; assert_eq!(st, "200 OK");
        // a ref hub wrote (no thread) of a deleted thread's message: the scan finds the thread and refuses; a live thread's gets its thread written
        let dir = home.join("message-images"); let snap = mimg::snapshot(&home, "gone1", &pb, "t2").unwrap(); let nm = snap.path.file_name().unwrap().to_string_lossy().into_owned();
        std::fs::write(dir.join(mimg::ref_name("gone1", &pb)), format!("{{\"image\":\"{nm}\"}}")).unwrap(); assert!(mimg::lookup(&home, "gone1", &pb).unwrap().thread.is_none());
        assert_eq!(get(port, &tok, "gone1", &pb).await.0, "404 Not Found");
        let snap = mimg::snapshot(&home, "old1", &pb, "t1").unwrap(); let nm = snap.path.file_name().unwrap().to_string_lossy().into_owned();
        std::fs::write(dir.join(mimg::ref_name("old1", &pb)), format!("{{\"image\":\"{nm}\"}}")).unwrap();
        assert_eq!(get(port, &tok, "old1", &pb).await.0, "200 OK"); assert_eq!(mimg::lookup(&home, "old1", &pb).unwrap().thread.as_deref(), Some("t1"));
        // refusals: a deleted thread's message, a path the message did not name, an unknown entry, a wrong or missing credential, a non-image path
        for (e, p) in [("gone1", pb.as_str()), ("old1", pa.as_str()), ("live1", pb.as_str()), ("nope", pa.as_str()), ("live1", "/etc/passwd"), ("live1", "/x/../a.png")] { assert_eq!(get(port, &tok, e, p).await.0, "404 Not Found", "{e} {p}") }
        assert_eq!(get(port, "wrong", "live1", &pa).await.0, "401 Unauthorized"); assert_eq!(get(port, "", "live1", &pa).await.0, "401 Unauthorized");
    }

    #[tokio::test] async fn message_image_accepts_root_and_paired_device_tokens_and_rejects_revoked_or_missing() {
        use sha2::{Digest, Sha256};
        let home = crate::plat::tmp::canonical("mi-paired-auth");
        let a = home.join("src/render.png");
        std::fs::create_dir_all(a.parent().unwrap()).unwrap();
        std::fs::write(&a, png()).unwrap();
        let pa = a.to_string_lossy().into_owned();
        let ev = |v: Value| v.to_string();
        std::fs::write(home.join("events.jsonl"), [
            ev(json!({"$":"ProjectCreated","id":"p1","title":"p","root":"/x","at":1})),
            ev(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})),
            ev(json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"assistant","text":format!("render\n{pa}"),"at":3})),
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

    /// Minimal valid 2-frame animated GIF89a (2x2) with NETSCAPE2.0 loop extension and two image descriptors.
    fn animated_gif() -> Vec<u8> {
        vec![
            b'G', b'I', b'F', b'8', b'9', b'a', // Header
            2, 0, 2, 0, 0x80, 0, 0,             // Logical Screen Descriptor: 2x2, GCT(2 colors)
            0xff, 0x00, 0x00, 0x00, 0x00, 0xff, // Global Color Table: red, blue
            0x21, 0xff, 11, b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0', 3, 1, 0, 0, 0, // Loop forever
            0x21, 0xf9, 4, 0x00, 10, 0, 0, 0,   // GCE frame 1: 100ms
            0x2c, 0, 0, 0, 0, 2, 0, 2, 0, 0,    // Image Descriptor 1
            2, 2, 0x44, 0x01, 0,                // LZW data (all color 0)
            0x21, 0xf9, 4, 0x00, 15, 0, 0, 0,   // GCE frame 2: 150ms
            0x2c, 0, 0, 0, 0, 2, 0, 2, 0, 0,    // Image Descriptor 2
            2, 2, 0x4c, 0x01, 0,                // LZW data (all color 1)
            0x3b,                               // Trailer
        ]
    }

    #[tokio::test] async fn message_image_serves_animated_gif_raw_without_flattening() {
        let home = crate::plat::tmp::canonical("migif");
        let g = home.join("src/anim.gif"); std::fs::create_dir_all(g.parent().unwrap()).unwrap();
        let raw = animated_gif(); std::fs::write(&g, &raw).unwrap();
        let pg = g.to_string_lossy().into_owned();
        let ev = |v: Value| v.to_string();
        std::fs::write(home.join("events.jsonl"), [
            ev(json!({"$":"ProjectCreated","id":"p1","title":"p","root":"/x","at":1})),
            ev(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})),
            ev(json!({"$":"MessagePosted","thread":"t1","msg":"g1","role":"assistant","text":format!("look {pg}"),"at":3})),
        ].join("\n") + "\n").unwrap();
        std::fs::write(home.join("token"), "0123456789abcdef-test-token\n").unwrap();
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        start(&hub);
        let port = serve_port(&hub).await;
        let (st, head, body) = get(port, "0123456789abcdef-test-token", "g1", &pg).await;
        assert_eq!(st, "200 OK");
        assert!(head.contains("Content-Type: image/gif"), "{head}");
        assert_eq!(body, raw, "animated GIF bytes must be served verbatim without flattening");
    }

    #[tokio::test] async fn room_post_images_are_snapshotted_and_served() {
        let home = crate::plat::tmp::canonical("miroom");
        let a = home.join("src/plot.png");
        std::fs::create_dir_all(a.parent().unwrap()).unwrap();
        std::fs::write(&a, png()).unwrap();
        let pa = a.to_string_lossy().into_owned();
        let ev = |v: Value| v.to_string();
        std::fs::write(home.join("events.jsonl"), [
            ev(json!({"$":"ProjectCreated","id":"p1","title":"p","root":"/x","at":1})),
            ev(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})),
            ev(json!({"$":"RoomSet","id":"r1","name":"s","members":"thread:t1","ephemeral":false,"closed":false,"kind":"swarm","project":"p1","at":3})),
            ev(json!({"$":"RoomPosted","id":"rp1","room":"r1","from":"opus","thread":"t1","text":format!("render {pa}"),"at":4})),
            ev(json!({"$":"RoomPosted","id":"rp-guard","room":"r1","from":"hub","guard":true,"text":format!("guard {pa}"),"at":5})),
        ].join("\n") + "\n").unwrap();
        std::fs::write(home.join("token"), "0123456789abcdef-test-token\n").unwrap();
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        start(&hub);
        let port = serve_port(&hub).await;
        let (st, _, body) = get(port, "0123456789abcdef-test-token", "rp1", &pa).await;
        assert_eq!((st.as_str(), body.as_slice()), ("200 OK", png().as_slice()));
        let (st, _, _) = get(port, "0123456789abcdef-test-token", "rp-guard", &pa).await;
        assert_eq!(st, "404 Not Found");
        // Live commit via retain_line
        hub.commit(&json!({"$":"RoomPosted","id":"rp2","room":"r1","from":"opus","thread":"t1","text":format!("live {pa}"),"at":6})).await.unwrap();
        for _ in 0..100 { if mimg::lookup(&home, "rp2", &pa).is_ok() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
        assert!(mimg::lookup(&home, "rp2", &pa).is_ok(), "live RoomPosted should snapshot");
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
        v2.extend([1u8; 16]);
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
    #[test]
    fn snapshot_with_roots_allows_symlink_to_shared_project_and_preserves_snapshot() {
        let home = crate::plat::tmp::canonical("sym-home");
        let proj = crate::plat::tmp::canonical("sym-proj");
        let outside = crate::plat::tmp::canonical("sym-out");
        let old_dir = crate::plat::tmp::canonical("sym-old");

        let shared_img = proj.join("renders/board.png");
        let hidden_img = proj.join(".git/hidden.png");
        let svg_img = proj.join("renders/fake.png");
        let outside_img = outside.join("secret.png");
        std::fs::create_dir_all(shared_img.parent().unwrap()).unwrap();
        std::fs::create_dir_all(hidden_img.parent().unwrap()).unwrap();
        let v1 = png();
        let mut v2 = png(); v2[19] = 12;
        std::fs::write(&shared_img, &v1).unwrap();
        std::fs::write(&hidden_img, &v1).unwrap();
        std::fs::write(&svg_img, b"<svg/>").unwrap();
        std::fs::write(&outside_img, &v1).unwrap();

        let ok_link = old_dir.join("preview.png");
        let hidden_link = old_dir.join("hidden.png");
        let svg_link = old_dir.join("fake.png");
        let out_link = old_dir.join("outside.png");
        crate::plat::fs::symlink(&shared_img, &ok_link).unwrap();
        crate::plat::fs::symlink(&hidden_img, &hidden_link).unwrap();
        crate::plat::fs::symlink(&svg_img, &svg_link).unwrap();
        crate::plat::fs::symlink(&outside_img, &out_link).unwrap();

        let roots = vec![proj.to_path_buf()];
        let ok_s = ok_link.to_string_lossy().into_owned();
        // Without shared roots, symlinks are still refused.
        assert!(mimg::snapshot(&home, "m-no-roots", &ok_s, "t1").is_err());
        // With shared roots, a symlink targeting a shared project image snapshots cleanly under the symlink spelling.
        let s = snapshot_with_roots(&home, &roots, "m1", &ok_s, "t1").unwrap();
        assert_eq!(std::fs::read(&s.path).unwrap(), v1);
        assert_eq!(mimg::lookup(&home, "m1", &ok_s).unwrap().path, s.path);
        // Updating the underlying render later does not change earlier messages' snapshots.
        std::fs::write(&shared_img, &v2).unwrap();
        assert_eq!(std::fs::read(&mimg::lookup(&home, "m1", &ok_s).unwrap().path).unwrap(), v1);
        let s2 = snapshot_with_roots(&home, &roots, "m2", &ok_s, "t1").unwrap();
        assert_eq!(std::fs::read(&s2.path).unwrap(), v2);
        assert_ne!(s.path, s2.path);
        // Symlinks outside shared roots, into closed dirs, or to non-raster files remain refused.
        for bad in [&out_link, &hidden_link, &svg_link] {
            assert!(snapshot_with_roots(&home, &roots, "m-bad", &bad.to_string_lossy(), "t1").is_err(), "{bad:?}");
        }
    }
}
