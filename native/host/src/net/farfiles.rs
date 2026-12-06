//! Files of a thread whose project is on another of the owner's machines: its Files page lists that machine's folder, and a file opened from it
//! is shown here from a copy.
//!
//! Owning side: the Files page's own `files.dir {thread, path}` lists a folder of the thread's folder (`files/mod.rs`, its `fmEntries`), and
//! `files.get {thread, path}` (here) gives one file of it (at most `GET_MAX`, base64). From another machine both come only through /far/rpc
//! (`far::METHODS`; `Feed::allowed`: a thread this hub shares). (`files.dir` stays files/mod.rs's: a second handler would replace it.)
//!
//! Asking side: the presenter is synchronous, so the Files page of such a thread is drawn from what that machine said last (`listing`); a folder not
//! asked yet, or asked more than `FRESH` ago, is asked for in the background and the views are told when the answer differs (`Hub::bump_views`).
//! A file opened is kept under `<home>/far-files/<link>/` (`copy`) and drawn from there, as a file of this machine is.
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, LazyLock, Mutex, Weak}, time::{Duration, Instant}};

/// The largest file another machine is given to show (an image, a PDF, a note).
pub const GET_MAX: u64 = 24 << 20;
/// Binary chunk size for `TAG_BLOB_RPC` `files.get` (zero base64, stays well below `MAX_DECODED`).
const BIN_CHUNK: u64 = 4 << 20;
const FRESH: Duration = Duration::from_secs(3);
const KEEP: usize = 64;

struct Seen { at: Instant, got: Option<Result<String, String>>, sig: String, asking: bool }
static COPY_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
type Key = (String, String);
static DIRS: LazyLock<Mutex<HashMap<Key, Seen>>> = LazyLock::new(Default::default);
static DOCUMENTS: LazyLock<Mutex<HashMap<Key, Seen>>> = LazyLock::new(Default::default);
static FILES: LazyLock<Mutex<HashMap<Key, Seen>>> = LazyLock::new(Default::default);
static BOUND: LazyLock<Mutex<Option<(Weak<Hub>, Arc<super::farsync::FarSync>)>>> = LazyLock::new(Default::default);

pub fn bind(hub: &Arc<Hub>, sync: Arc<super::farsync::FarSync>) {
    *BOUND.lock().unwrap() = Some((Arc::downgrade(hub), sync));
    hub.register_rpc(Arc::new(Own));
}

fn current_bound() -> Option<(Arc<Hub>, Arc<super::farsync::FarSync>)> {
    let g = BOUND.lock().unwrap();
    let (h, s) = g.as_ref()?;
    Some((h.upgrade()?, s.clone()))
}

/// Mark cached remote folder/file/document entries for `(link, local_thread)` stale so the next view immediately revalidates.
pub fn invalidate_thread(link: &str, local_thread: &str) {
    let target = format!("{link}~{local_thread}");
    let expired = Instant::now().checked_sub(FRESH + Duration::from_secs(1)).unwrap_or_else(Instant::now);
    for map in [&DIRS, &DOCUMENTS, &FILES] {
        let mut g = map.lock().unwrap();
        for ((th, _), e) in g.iter_mut() {
            if *th == target {
                e.at = expired;
            }
        }
    }
}

/// Mark cached remote folder/file/document entries for `link` stale (e.g. after `/far/ws` reconnect) so errors and edits refresh immediately.
pub fn invalidate_link(link: &str) {
    let prefix = format!("{link}~");
    let expired = Instant::now().checked_sub(FRESH + Duration::from_secs(1)).unwrap_or_else(Instant::now);
    for map in [&DIRS, &DOCUMENTS, &FILES] {
        let mut g = map.lock().unwrap();
        for ((th, _), e) in g.iter_mut() {
            if th.starts_with(&prefix) {
                e.at = expired;
            }
        }
    }
}

/// One request to another machine's /far/rpc (`files::share`'s `file.piece`): None when this hub is not bound to its links.
pub async fn ask(hub: &Arc<Hub>, link: &str, body: &str) -> Option<(u16, String)> {
    let sync = BOUND.lock().unwrap().as_ref().map(|(_, s)| s.clone())?;
    Some(super::rpc::post(&sync, hub, link, body).await)
}
/// What a folder of a thread elsewhere (`<link>~<id>`) holds, as `files::dir::list` words it; None until that machine has answered once.
pub fn listing(thread: &str, dir: &str) -> Option<Result<String, String>> { seen(&DIRS, thread, dir, "files.dir", json!({"path": dir})) }
/// This machine's copy of a file of a thread elsewhere (its absolute path here); None while it is on its way, Err when that machine refused.
pub fn copy(thread: &str, rel: &str) -> Option<Result<String, String>> { seen(&FILES, thread, rel, "files.get", json!({"path": rel})) }

/// Relative canonical paths and existence as determined by the thread's owning machine.
pub fn documents(thread: &str) -> Option<Value> {
    let reply = seen(&DOCUMENTS, thread, "", "viewer.documents", json!({}))?.ok()?;
    serde_json::from_str(&reply).ok()
}

fn seen(map: &'static LazyLock<Mutex<HashMap<Key, Seen>>>, thread: &str, what: &str, m: &'static str, mut p: Value) -> Option<Result<String, String>> {
    let (link, local) = match thread.split_once('~') { Some((l, t)) if !l.is_empty() && !t.is_empty() => (l.to_string(), t.to_string()), _ => return Some(Err("not a thread of another machine".into())) };
    let key = (thread.to_string(), what.to_string());
    let mut g = map.lock().unwrap();
    if g.len() >= KEEP && !g.contains_key(&key) { if let Some(old) = g.iter().filter(|(_, s)| !s.asking).min_by_key(|(_, s)| s.at).map(|(k, _)| k.clone()) { g.remove(&old); } }
    let e = g.entry(key.clone()).or_insert(Seen { at: Instant::now(), got: None, sig: String::new(), asking: false });
    // Both folders and file copies revalidate after FRESH (file copies use lightweight `if_etag` over TAG_BLOB_RPC).
    let stale = e.got.is_none() || e.at.elapsed() > FRESH;
    if stale && !e.asking {
        if let Some((hub, sync)) = current_bound() {
            e.asking = true;
            if m == "files.get" {
                let rel = what.to_string();
                let prev_sig = e.sig.clone();
                let prev_path = e.got.as_ref().and_then(|r| r.as_ref().ok()).cloned();
                tokio::spawn(async move {
                    let (got, new_sig) = match fetch_file_bytes(&hub, &sync, &link, &local, &rel).await {
                        Ok((bytes, etag)) => {
                            let sig = if !etag.is_empty() { etag } else { super::farblob::sha256_hex(&bytes) };
                            // Skip disk rewrite when content signature is unchanged and local copy still exists.
                            if !prev_sig.is_empty() && prev_sig == sig {
                                if let Some(ref p) = prev_path {
                                    let p_chk = std::path::PathBuf::from(p);
                                    if tokio::task::spawn_blocking(move || p_chk.is_file()).await.unwrap_or(false) {
                                        (Ok(p.clone()), sig)
                                    } else {
                                        (write_copy_async(&hub.cfg.home, &key.0, &rel, bytes).await, sig)
                                    }
                                } else {
                                    (write_copy_async(&hub.cfg.home, &key.0, &rel, bytes).await, sig)
                                }
                            } else {
                                (write_copy_async(&hub.cfg.home, &key.0, &rel, bytes).await, sig)
                            }
                        }
                        Err(e) => (Err(e), String::new()),
                    };
                    let changed = {
                        let mut g = map.lock().unwrap();
                        match g.get_mut(&key) {
                            Some(e) => {
                                let sig_changed = !new_sig.is_empty() && e.sig != new_sig;
                                let ch = e.got.as_ref() != Some(&got) || sig_changed;
                                e.got = Some(got);
                                if !new_sig.is_empty() { e.sig = new_sig; }
                                e.at = Instant::now();
                                e.asking = false;
                                ch
                            }
                            None => false,
                        }
                    };
                    if changed { hub.bump_views(); }
                });
            } else {
                p["thread"] = json!(local);
                let body = json!({"id": 0, "m": m, "p": p}).to_string();
                tokio::spawn(async move {
                    let (code, text) = super::rpc::post(&sync, &hub, &link, &body).await;
                    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    let why = || v["error"].as_str().or_else(|| v["result"]["fmError"].as_str()).filter(|e| !e.is_empty()).map_or_else(|| "That machine did not answer.".to_string(), str::to_string);
                    let got = if code == 0 { Err("That machine is away.".to_string()) } else if code != 200 || v["ok"] != true { Err(why()) }
                        else if m == "viewer.documents" { Ok(v["result"].to_string()) }
                        else {
                            match v["result"]["fmEntries"].as_str() {
                                Some(entries) if v["result"]["fmError"].as_str().unwrap_or("").is_empty() => Ok(entries.to_string()),
                                _ => Err(why()),
                            }
                        };
                    let changed = { let mut g = map.lock().unwrap(); match g.get_mut(&key) { Some(e) => { let ch = e.got.as_ref() != Some(&got); e.got = Some(got); e.at = Instant::now(); e.asking = false; ch } None => false } };
                    if changed { hub.bump_views(); }
                });
            }
        }
    }
    e.got.clone()
}

/// Fetch a remote project file's bytes using content-addressed local cache + binary `TAG_BLOB_RPC` (`files.get`),
/// with `if_etag` revalidation and transparent fallback to legacy JSON `files.get` for older peers.
pub async fn fetch_file_bytes(
    hub: &Arc<Hub>,
    sync: &super::farsync::FarSync,
    link: &str,
    local: &str,
    rel: &str,
) -> Result<(Arc<Vec<u8>>, String), String> {
    if !crate::files::fm::files_safe(rel) || rel.is_empty() {
        return Err("not a file of the project".into());
    }
    let cached = super::farblob_cache::get_path(&hub.cfg.home, link, local, rel);
    if let Some(ref c) = cached {
        if c.checked_at.elapsed() <= FRESH {
            if let Some(bytes) = super::farblob_cache::get_sha(&hub.cfg.home, &c.sha256, Some(c.size)).await {
                return Ok((bytes, c.etag.clone()));
            }
        }
    }
    if super::peerws::supports_blob_rpc(&hub.cfg.home, link) {
        let mut q = json!({"thread": local, "path": rel, "at": 0, "len": BIN_CHUNK});
        if let Some(ref c) = cached {
            if !c.etag.is_empty() {
                q["if_etag"] = json!(c.etag);
            }
        }
        if let Some(res) = super::peerws::call_blob_rpc(&hub.cfg.home, link, "files.get", &q, &[]).await {
            let (meta, chunk0) = res?;
            let size = meta["size"].as_u64().unwrap_or(chunk0.len() as u64);
            let tag = meta["etag"].as_str().unwrap_or("").to_string();
            if meta["not_modified"] == true {
                if let Some(ref c) = cached {
                    if let Some(bytes) = super::farblob_cache::get_sha(&hub.cfg.home, &c.sha256, Some(c.size)).await {
                        super::farblob_cache::touch_path(&hub.cfg.home, link, local, rel);
                        return Ok((bytes, c.etag.clone()));
                    }
                }
                // Cache evicted between check and revalidation: re-fetch without `if_etag`.
                let q_full = json!({"thread": local, "path": rel, "at": 0, "len": BIN_CHUNK});
                if let Some(Ok((m2, c0))) = super::peerws::call_blob_rpc(&hub.cfg.home, link, "files.get", &q_full, &[]).await {
                    let s2 = m2["size"].as_u64().unwrap_or(c0.len() as u64);
                    let t2 = m2["etag"].as_str().unwrap_or("").to_string();
                    return assemble_and_cache_file(hub, link, local, rel, s2, t2, c0).await;
                }
            } else {
                return assemble_and_cache_file(hub, link, local, rel, size, tag, chunk0).await;
            }
        }
    }
    // Legacy fallback: base64-in-JSON `files.get` over `/far/rpc`.
    let body = json!({"id": 0, "m": "files.get", "p": {"thread": local, "path": rel}}).to_string();
    let (code, text) = super::rpc::post(sync, hub, link, &body).await;
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if code == 0 {
        return Err("That machine is away.".into());
    }
    if code != 200 || v["ok"] != true {
        return Err(v["error"].as_str().unwrap_or("That machine did not answer.").to_string());
    }
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(v["result"]["b64"].as_str().unwrap_or(""))
        .map_err(|_| "the file came back unreadable".to_string())?;
    let sha = super::farblob::sha256_hex(&bytes);
    let size = bytes.len() as u64;
    let arc = Arc::new(bytes);
    super::farblob_cache::put_sha_bg(&hub.cfg.home, &sha, arc.clone());
    super::farblob_cache::put_path(&hub.cfg.home, link, local, rel, String::new(), sha, size);
    Ok((arc, String::new()))
}

async fn assemble_and_cache_file(
    hub: &Arc<Hub>,
    link: &str,
    local: &str,
    rel: &str,
    size: u64,
    tag: String,
    chunk0: Vec<u8>,
) -> Result<(Arc<Vec<u8>>, String), String> {
    if size > GET_MAX {
        return Err("too large to show from another machine".into());
    }
    let mut out = chunk0;
    if (out.len() as u64) < size {
        let mut offsets = Vec::new();
        let mut at = out.len() as u64;
        while at < size {
            offsets.push(at);
            at += BIN_CHUNK;
        }
        for batch in offsets.chunks(4) {
            let futs = batch.iter().map(|&off| {
                let q = json!({"thread": local, "path": rel, "at": off, "len": BIN_CHUNK});
                async move {
                    super::peerws::call_blob_rpc(&hub.cfg.home, link, "files.get", &q, &[])
                        .await
                        .ok_or_else(|| "That machine is away.".to_string())?
                }
            });
            let replies = futures_util::future::try_join_all(futs).await?;
            for (m, data) in replies {
                let t = m["etag"].as_str().unwrap_or("");
                if (!tag.is_empty() && t != tag) || data.is_empty() {
                    return Err("file changed during sync".into());
                }
                out.extend_from_slice(&data);
            }
        }
    }
    let sha = super::farblob::sha256_hex(&out);
    let len = out.len() as u64;
    let arc = Arc::new(out);
    super::farblob_cache::put_sha_bg(&hub.cfg.home, &sha, arc.clone());
    super::farblob_cache::put_path(&hub.cfg.home, link, local, rel, tag.clone(), sha, len);
    Ok((arc, tag))
}

/// Fetch a remote thread's `git.diff` using the short-TTL cache + binary `TAG_BLOB_RPC` (adaptive DEFLATE, zero double-escaping).
/// Returns `None` when the peer does not support `binBlob` so callers fall back to JSON `/far/rpc`.
pub async fn fetch_git_diff(
    hub: &Arc<Hub>,
    link: &str,
    local_thread: &str,
    from: &str,
    to: &str,
) -> Option<Result<Value, String>> {
    if let Some(hit) = super::farblob_cache::get_diff(&hub.cfg.home, link, local_thread, from, to) {
        let mut res = json!({"diff": hit.diff, "thread": local_thread});
        if !hit.nogit.is_empty() {
            res["nogit"] = json!(hit.nogit);
        }
        return Some(Ok(res));
    }
    if !super::peerws::supports_blob_rpc(&hub.cfg.home, link) {
        return None;
    }
    let q = json!({"thread": local_thread, "from": from, "to": to});
    let res = super::peerws::call_blob_rpc(&hub.cfg.home, link, "git.diff", &q, &[]).await?;
    match res {
        Ok((meta, payload)) => {
            let nogit = meta["nogit"].as_str().unwrap_or("").to_string();
            let diff = String::from_utf8_lossy(&payload).into_owned();
            super::farblob_cache::put_diff(
                &hub.cfg.home,
                link,
                local_thread,
                from,
                to,
                diff.clone(),
                nogit.clone(),
            );
            let mut v = json!({"diff": diff, "thread": local_thread});
            if !nogit.is_empty() {
                v["nogit"] = json!(nogit);
            }
            Some(Ok(v))
        }
        Err(e) => Some(Err(e)),
    }
}

async fn write_copy_async(home: &std::path::Path, thread: &str, rel: &str, bytes: Arc<Vec<u8>>) -> Result<String, String> {
    if !crate::files::fm::files_safe(rel) || rel.is_empty() {
        return Err("not a file of the project".into());
    }
    let safe = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect::<String>();
    let p = home.join("far-files").join(safe(thread)).join(rel);
    let p_ret = p.to_string_lossy().into_owned();
    tokio::task::spawn_blocking(move || -> Result<String, String> {
        if let Some(d) = p.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
        // Atomic write via unique temp + rename so concurrent tasks never collide and readers never see torn copies.
        let seq = COPY_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = p.with_extension(format!("tmp.{}.{seq}", std::process::id()));
        std::fs::write(&tmp, &*bytes).map_err(|e| e.to_string())?;
        crate::plat::fs::rename(&tmp, &p).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
        Ok(p_ret)
    })
    .await
    .map_err(|_| "could not write file copy".to_string())?
}

/// Binary `TAG_BLOB_RPC` handler for `files.get` (zero base64, supports `if_etag` and chunked reads up to `GET_MAX`).
pub async fn serve_blob_get(hub: &Arc<Hub>, p: &Value) -> (Value, Vec<u8>) {
    let fail = |e: &str| (json!({"ok": false, "error": e}), Vec::new());
    let th = p["thread"].as_str().unwrap_or("");
    let root = {
        let m = hub.model().await;
        m.threads
            .get(th)
            .filter(|t| !t.deleted)
            .map(|t| {
                if !t.worktree.is_empty() {
                    t.worktree.clone()
                } else {
                    m.projects.get(&t.project).map_or(String::new(), |x| x.root.clone())
                }
            })
            .unwrap_or_default()
    };
    if root.is_empty() {
        return fail("This thread has no project folder.");
    }
    let root = std::path::PathBuf::from(root);
    let rel = p["path"].as_str().unwrap_or("").to_string();
    if rel.is_empty() || !crate::files::fm::files_safe(&rel) {
        return fail("not a file of the project");
    }
    let if_etag = p["if_etag"].as_str().map(str::to_string);
    let at = p["at"].as_u64().unwrap_or(0);
    let len = p["len"].as_u64().unwrap_or(BIN_CHUNK).min(BIN_CHUNK);
    let read = tokio::task::spawn_blocking(move || -> Result<(u64, String, bool, Vec<u8>), &'static str> {
        use std::io::{Read, Seek};
        let fm = crate::files::fm::parent(&rel);
        let abs = crate::files::fm::contained(&root, &fm)
            .ok_or("not a file of the project")?
            .join(crate::files::fm::last(&rel));
        let md = std::fs::symlink_metadata(&abs).map_err(|_| "no such file")?;
        if !md.is_file() {
            return Err("not a file");
        }
        let size = md.len();
        if size > GET_MAX {
            return Err("too large to show from another machine");
        }
        let tag = crate::files::share::etag(&md);
        if if_etag.as_deref() == Some(tag.as_str()) {
            return Ok((size, tag, true, Vec::new()));
        }
        let n = len.min(size.saturating_sub(at)) as usize;
        let mut buf = vec![0u8; n];
        let mut f = std::fs::File::open(&abs).map_err(|_| "could not read it")?;
        if n > 0 {
            f.seek(std::io::SeekFrom::Start(at)).map_err(|_| "could not read it")?;
            f.read_exact(&mut buf).map_err(|_| "file changed during sync")?;
        }
        Ok((size, tag, false, buf))
    })
    .await;
    match read {
        Ok(Ok((size, tag, true, _))) => (
            json!({"ok": true, "not_modified": true, "size": size, "etag": tag}),
            Vec::new(),
        ),
        Ok(Ok((size, tag, false, bytes))) => (
            json!({"ok": true, "size": size, "etag": tag, "at": at}),
            bytes,
        ),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("could not read it"),
    }
}

/// The bytes another machine gave, written under `<home>/far-files/<link>/<thread>/<path>` (its folders made safe), returned as that path.
fn keep_copy(home: &std::path::Path, thread: &str, rel: &str, r: &Value) -> Result<String, String> {
    use base64::Engine;
    if !crate::files::fm::files_safe(rel) || rel.is_empty() { return Err("not a file of the project".into()) }
    let bytes = base64::engine::general_purpose::STANDARD.decode(r["b64"].as_str().unwrap_or("")).map_err(|_| "the file came back unreadable".to_string())?;
    let safe = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect::<String>();
    let p = home.join("far-files").join(safe(thread)).join(rel);
    if let Some(d) = p.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
    std::fs::write(&p, bytes).map_err(|e| e.to_string())?;
    Ok(p.to_string_lossy().into_owned())
}

/// The owning side's file for another machine. Only another machine's /far/rpc reaches it (it names the thread by this hub's own id).
struct Own;
impl RpcHandler for Own {
    fn methods(&self) -> &'static [&'static str] { &["files.get", "viewer.documents"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let fail = |e: &str| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
            let th = p["thread"].as_str().unwrap_or("");
            let root = { let m = hub.model().await; m.threads.get(th).filter(|t| !t.deleted).map(|t| if !t.worktree.is_empty() { t.worktree.clone() } else { m.projects.get(&t.project).map_or(String::new(), |x| x.root.clone()) }).unwrap_or_default() };
            if root.is_empty() { return fail("This thread has no project folder.") }
            if method == "viewer.documents" {
                let docs = tokio::task::spawn_blocking(move || {
                    let root = crate::files::kicad::canonical::design_root(&root);
                    crate::present::identity_context::local_documents(&root)
                }).await;
                return match docs {
                    Ok(result) => vec![json!({"t":"reply","id":id,"ok":true,"result":result})],
                    Err(_) => fail("Could not read project documents."),
                }
            }
            let root = std::path::PathBuf::from(root);
            use base64::Engine;
            let rel = p["path"].as_str().unwrap_or("").to_string();
            if rel.is_empty() || !crate::files::fm::files_safe(&rel) { return fail("not a file of the project") }
            let read = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, &'static str> {
                let fm = crate::files::fm::parent(&rel);
                let abs = crate::files::fm::contained(&root, &fm).ok_or("not a file of the project")?.join(crate::files::fm::last(&rel));
                let md = std::fs::symlink_metadata(&abs).map_err(|_| "no such file")?;
                if !md.is_file() { return Err("not a file") }
                if md.len() > GET_MAX { return Err("too large to show from another machine") }
                std::fs::read(&abs).map_err(|_| "could not read it")
            }).await;
            match read { Ok(Ok(b)) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"b64": base64::engine::general_purpose::STANDARD.encode(b)}})], Ok(Err(e)) => fail(e), Err(_) => fail("could not read it") }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_copy_is_kept_under_the_home_and_never_outside_it() {
        use base64::Engine;
        let home = crate::plat::tmp::uncreated("farfiles");
        let r = json!({"b64": base64::engine::general_purpose::STANDARD.encode(b"hello")});
        let p = keep_copy(&home, "L~t1", "docs/a.md", &r).unwrap();
        assert!(p.starts_with(&home.join("far-files").to_string_lossy().into_owned()) && p.ends_with("docs/a.md")); assert_eq!(std::fs::read(&p).unwrap(), b"hello");
        for bad in ["../x", "/etc/passwd", "", "a/../../b"] { assert!(keep_copy(&home, "L~t1", bad, &r).is_err(), "{bad}"); }
    }
    #[test] fn a_thread_of_this_machine_is_not_asked_elsewhere() {
        assert!(matches!(listing("t1", ""), Some(Err(_)))); assert!(matches!(copy("~t1", "a"), Some(Err(_))));
        assert_eq!(listing("L~t1", ""), None, "not answered yet (nothing is bound in a test: nothing is asked)");
    }
    #[test] fn invalidate_thread_and_link_expire_cached_entries_immediately() {
        let now = Instant::now();
        {
            let mut g = FILES.lock().unwrap();
            g.insert(("Linv~t1".into(), "a.md".into()), Seen { at: now, got: Some(Ok("/tmp/a.md".into())), sig: "s1".into(), asking: false });
            g.insert(("Linv~t2".into(), "b.md".into()), Seen { at: now, got: Some(Ok("/tmp/b.md".into())), sig: "s2".into(), asking: false });
            g.insert(("Lother~t1".into(), "c.md".into()), Seen { at: now, got: Some(Ok("/tmp/c.md".into())), sig: "s3".into(), asking: false });
        }
        invalidate_thread("Linv", "t1");
        {
            let g = FILES.lock().unwrap();
            assert!(g[&("Linv~t1".into(), "a.md".into())].at.elapsed() > FRESH, "t1 expired");
            assert!(g[&("Linv~t2".into(), "b.md".into())].at.elapsed() <= FRESH, "t2 untouched");
        }
        invalidate_link("Linv");
        {
            let g = FILES.lock().unwrap();
            assert!(g[&("Linv~t2".into(), "b.md".into())].at.elapsed() > FRESH, "Linv~t2 expired on link invalidation");
            assert!(g[&("Lother~t1".into(), "c.md".into())].at.elapsed() <= FRESH, "other link untouched");
        }
    }
}
