//! Whole files between two of the owner's machines, in pieces: what the design mirrors (remote KiCad, remote SolidCraft) move their bytes with.
//!
//! One `/far/rpc` request is at most 256 KB (`rpc.rs` `body_max`, `peerws.rs` `MAX_RPC_BODY`) and one answer at most 16 MiB, so a board or a
//! part sent whole inside a request is refused as soon as it is a real one. Here a file crosses as pieces of at most [`PIECE`] bytes, named by
//! the SHA-256 of the whole, over `Hub::far_raw` (the persistent `/far/ws` when it is open, signed HTTP otherwise: the same code either way).
//!
//! To the owner (`upload`): `stage.put {sha256, at, total, data}` appends each piece to `<home>/far-stage/<link>/<sha256>.part`; the last piece
//! is checked against the name and the file becomes `<sha256>`. Nothing of the project is touched: the editor's own push request then names the
//! file by its hash and the owner's handler takes the bytes with [`staged`], under its own lock and base-hash check. `stage.has` lets bytes the
//! owner already holds stay home. A staged file is one link's own (`<link>` is the signed sender, never a parameter) and is swept after
//! [`KEEP`].
//!
//! From the owner (`download`): the editor's own blob method is asked with `at`/`len` added until the file is whole, and the whole is checked
//! against the hash the manifest gave; the owner's handler answers each piece with [`piece`]. A file that changed between two pieces fails the
//! check and is asked again by the caller, never written torn.
use crate::hub::Hub;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// The most one JSON/base64 piece carries (raw bytes; base64 in JSON it is ~171 KiB, under the 256 KB request cap with room for the rest).
pub const PIECE: usize = 128 << 10;
/// The default raw binary chunk size over `/far/ws` v2 `TAG_BLOB` (zero base64, no 256 KB RPC cap).
pub const RAW_PIECE: usize = 1 << 20;
/// The largest single raw binary chunk accepted over `/far/ws` v2 `TAG_BLOB`.
pub const MAX_RAW_PIECE: usize = 4 << 20;
/// Blobs at or below this size skip the `stage.has` preflight RTT when `peerwsV2` is active.
const SMALL_DIRECT_UPLOAD: usize = 32 << 10;
/// Maximum concurrent chunk requests in flight during a multi-piece `download_with`.
const DOWNLOAD_PIPELINE: usize = 4;
/// The largest file moved this way.
pub const MAX_BLOB: u64 = 256 << 20;
/// How long a staged file (or a part of one) is kept for the request that names it.
pub const KEEP: Duration = Duration::from_secs(3600);

pub fn sha256_hex(bytes: &[u8]) -> String { hex::encode(Sha256::digest(bytes)) }
/// A whole SHA-256 in lowercase hex: the only name a staged file may have (so it is never a path).
pub fn is_sha(s: &str) -> bool { s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) }
fn b64() -> base64::engine::GeneralPurpose { base64::engine::general_purpose::STANDARD }

fn stage_dir(home: &Path, link: &str) -> Option<PathBuf> { super::botnet::safe(link).then(|| home.join("far-stage").join(link)) }

/// The bytes `link` staged under `sha`, checked against it once more; None when it staged no such file (or it was swept).
pub fn staged(home: &Path, link: &str, sha: &str) -> Option<Vec<u8>> {
    if !is_sha(sha) { return None }
    let bytes = std::fs::read(stage_dir(home, link)?.join(sha)).ok()?;
    (sha256_hex(&bytes) == sha).then_some(bytes)
}
/// Forget a staged file once its request used it.
pub fn unstage(home: &Path, link: &str, sha: &str) { if is_sha(sha) { if let Some(d) = stage_dir(home, link) { let _ = std::fs::remove_file(d.join(sha)); } } }

fn sweep(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d > KEEP);
        if old { let _ = std::fs::remove_file(e.path()); }
    }
}

/// One `stage.put`, the file work: Ok(bytes held so far, whole). `at` must be where the part ends (0 starts it again), so a piece that comes
/// twice or out of order is refused and told where the part stands.
fn put(dir: &Path, sha: &str, at: u64, total: u64, data: &[u8]) -> Result<(u64, bool), (String, u64)> {
    put_with_max(dir, sha, at, total, data, PIECE)
}

/// Raw binary chunk staging (used by `/far/ws` v2 `TAG_BLOB`, accepting chunks up to [`MAX_RAW_PIECE`]).
pub fn put_raw(home: &Path, link: &str, sha: &str, at: u64, total: u64, data: &[u8]) -> Result<(u64, bool), (String, u64)> {
    if !is_sha(sha) { return Err(("sha256 is required".into(), 0)) }
    let Some(dir) = stage_dir(home, link) else { return Err(("invalid link".into(), 0)) };
    put_with_max(&dir, sha, at, total, data, MAX_RAW_PIECE)
}

fn put_with_max(dir: &Path, sha: &str, at: u64, total: u64, data: &[u8], max_piece: usize) -> Result<(u64, bool), (String, u64)> {
    let no = |e: &str| (e.to_string(), 0u64);
    if total > MAX_BLOB { return Err(no("file is too large")) }
    if data.len() > max_piece || at.checked_add(data.len() as u64).is_none_or(|end| end > total) { return Err(no("piece does not fit")) }
    std::fs::create_dir_all(dir).map_err(|e| no(&e.to_string()))?;
    let whole = dir.join(sha);
    if std::fs::metadata(&whole).is_ok_and(|m| m.len() == total) { return Ok((total, true)) }
    let part = dir.join(format!("{sha}.part"));
    if at == 0 { sweep(dir); let _ = std::fs::remove_file(&part); }
    let have = std::fs::metadata(&part).map_or(0, |m| m.len());
    if have != at { return Err(("piece out of order".to_string(), have)) }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&part).map_err(|e| no(&e.to_string()))?;
    f.write_all(data).map_err(|e| no(&e.to_string()))?;
    let now = at + data.len() as u64;
    if now < total { return Ok((now, false)) }
    f.sync_all().map_err(|e| no(&e.to_string()))?;
    drop(f);
    let bytes = std::fs::read(&part).map_err(|e| no(&e.to_string()))?;
    if sha256_hex(&bytes) != sha { let _ = std::fs::remove_file(&part); return Err(no("checksum mismatch")) }
    crate::plat::fs::rename(&part, &whole).map_err(|e| no(&e.to_string()))?;
    Ok((total, true))
}

/// Dispatch an authenticated binary `TAG_BLOB_RPC` request from `/far/ws`.
/// Enforces copy-guard, owner-only link check, and `Feed::allowed` before serving raw bytes (zero base64).
pub async fn dispatch_blob_rpc(
    sync: &Arc<super::farsync::FarSync>,
    hub: &Arc<Hub>,
    link: &str,
    meta: &Value,
    payload: Vec<u8>,
) -> (Value, Vec<u8>) {
    let fail = |e: &str| (json!({"ok": false, "error": e}), Vec::new());
    if crate::copy::on() {
        return fail("a hub on a copied log does not take /far/rpc");
    }
    if !sync.own(link) {
        return fail("threads are shared with the owner's own machines");
    }
    let m = meta["m"].as_str().unwrap_or("");
    let p = meta.get("p").cloned().unwrap_or(Value::Null);
    // As with TAG_BLOB, staging acts only on this authenticated link's
    // staging area. A staged hash confers no permission to read a project.
    if m=="stage.delta" && super::peerws::memo(&hub.cfg.home,link).is_some(){
        let home=hub.cfg.home.clone();
        let link=link.to_owned();
        let result=tokio::task::spawn_blocking(move||{
            let base=p["base"].as_str()?;
            let sha=p["sha256"].as_str()?;
            let len=usize::try_from(p["total"].as_u64()?).ok()?;
            if !is_sha(base) || !is_sha(sha) || len>MAX_RAW_PIECE{return None}
            if std::fs::metadata(stage_dir(&home,&link)?.join(base)).ok()?.len()>MAX_RAW_PIECE as u64{return None}
            let old=staged(&home,&link,base)?;
            let data=super::blob_delta::apply(&old,&payload,len)?;
            if sha256_hex(&data)!=sha{return None}
            let (_,done)=put_raw(&home,&link,sha,0,len as u64,&data).ok()?;
            done.then_some(())
        }).await;
        return if matches!(result,Ok(Some(()))){(json!({"ok":true,"done":true}),vec![])}else{fail("stage base or checksum mismatch")}
    }
    let Some(feed) = sync.feed.get() else {
        return fail("not ready");
    };
    if !feed.allowed(m, &p) {
        return fail("not something this machine shares");
    }
    match m {
        "file.piece" => crate::files::share::serve_blob_piece(hub, &p).await,
        "files.get" => super::farfiles::serve_blob_get(hub, &p).await,
        "git.diff" => serve_blob_git_diff(hub, &p).await,
        _ => fail("unknown blob rpc method"),
    }
}

async fn serve_blob_git_diff(hub: &Arc<Hub>, p: &Value) -> (Value, Vec<u8>) {
    let fail = |e: &str| (json!({"ok": false, "error": e}), Vec::new());
    let thread = p.get("thread").and_then(Value::as_str).unwrap_or("").to_string();
    let raw = |k: &str, d: &str| match p.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => d.to_string(),
    };
    let Some(cwd_p) = crate::files::root_of(hub, &thread).await else {
        return fail("This thread has no project folder.");
    };
    let cwd = cwd_p.to_string_lossy().into_owned();
    let (from, to) = (raw("from", "0"), raw("to", "-1"));
    let (c, t) = (cwd.clone(), thread.clone());
    let read = crate::files::reach::apart(&cwd, move || async move {
        Ok(if crate::files::git::is_repo(&c).await? { Some(crate::files::git::diff(&c, &t, &from, &to).await) } else { None })
    });
    let diff = match read.await.and_then(|r| r) {
        Ok(Some(d)) => d,
        Ok(None) => return (json!({"ok": true, "thread": thread, "nogit": cwd}), Vec::new()),
        Err(s) => return (json!({"ok": false, "error": s.to_string(), "code": crate::files::reach::CODE, "thread": thread}), Vec::new()),
    };
    if crate::files::git::failed(&diff) {
        return (json!({"ok": false, "error": diff, "thread": thread}), Vec::new());
    }
    (json!({"ok": true, "thread": thread}), diff.into_bytes())
}

/// The owning side of `stage.has` and `stage.put` (`rpc.rs`: only from one of the owner's own machines, `link` the signed sender).
pub async fn serve(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Value {
    let err = |e: &str| json!({"t":"reply","ok":false,"error":e});
    let sha = p["sha256"].as_str().unwrap_or("").to_string();
    if !is_sha(&sha) { return err("sha256 is required") }
    let Some(dir) = stage_dir(&hub.cfg.home, link) else { return err("invalid link") };
    match m {
        "stage.has" => json!({"t":"reply","ok":true,"result":{"have": staged(&hub.cfg.home, link, &sha).is_some()}}),
        "stage.put" => {
            let (at, total) = (p["at"].as_u64().unwrap_or(0), p["total"].as_u64().unwrap_or(0));
            let Ok(data) = b64().decode(p["data"].as_str().unwrap_or("")) else { return err("invalid base64") };
            match tokio::task::spawn_blocking(move || put(&dir, &sha, at, total, &data)).await {
                Ok(Ok((have, done))) => json!({"t":"reply","ok":true,"result":{"at":have,"done":done}}),
                Ok(Err((e, have))) => json!({"t":"reply","ok":false,"error":e,"at":have}),
                Err(_) => err("stage failed"),
            }
        }
        _ => err("unknown stage method"),
    }
}

/// One piece of the file at `path` for an editor's blob method: `{data, at, size}` (`size` the file's length now).
pub fn piece(path: &Path, at: u64, len: u64) -> Result<Value, String> {
    let mut f = std::fs::File::open(path).map_err(|_| "file not found".to_string())?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    if size > MAX_BLOB { return Err("file is too large".into()) }
    if at > size { return Err("file changed during sync".into()) }
    let want = len.min(PIECE as u64).min(size - at) as usize;
    let mut buf = vec![0u8; want];
    f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
    f.read_exact(&mut buf).map_err(|_| "file changed during sync".to_string())?;
    Ok(json!({"data": b64().encode(&buf), "at": at, "size": size}))
}

/// One request to `link` whose answer is a reply frame: its `result`, or why not.
pub async fn ask(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Result<Value, String> {
    let (code, body) = hub.far_raw(link, m, p).await;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if code != 200 { return Err(format!("{m} failed ({code})")) }
    if v["ok"] != true { return Err(v["error"].as_str().unwrap_or("refused").to_string()) }
    Ok(v["result"].clone())
}

/// Stage `bytes` on `link`: Ok(their SHA-256), which the push request then names. Bytes the owner holds already are not sent.
/// Uses raw binary `/far/ws` v2 `TAG_BLOB` frames (zero base64, 1 MiB chunks) when the peer supports `peerwsV2`,
/// falling back transparently to JSON/base64 `stage.put` over `/far/rpc` for v1 peers or HTTP fallback.
pub async fn upload(hub: &Arc<Hub>, link: &str, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() as u64 > MAX_BLOB { return Err("file is too large".into()) }
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    let sha = hex::encode(digest);
    // Warm our own content-addressed cache so any subsequent read/download of this SHA is a 0-RTT hit.
    super::farblob_cache::put_sha_bg(&hub.cfg.home, &sha, Arc::new(bytes.to_vec()));
    let v2 = super::peerws::supports_v2(&hub.cfg.home, link);
    // Small blobs over v2 skip the extra `stage.has` RTT and send directly in 1 binary frame.
    let skip_has = v2 && bytes.len() <= SMALL_DIRECT_UPLOAD;
    if !skip_has && ask(hub, link, "stage.has", &json!({"sha256": sha})).await?["have"] == true {
        super::peerws::completed(&hub.cfg.home,link,&sha);
        return Ok(sha)
    }
    if v2 && !skip_has && bytes.len()<=MAX_RAW_PIECE {
        for (base,old) in super::peerws::uploads(&hub.cfg.home,link){
            if base==sha{continue}
            if let Some(patch)=super::blob_delta::diff(&old,bytes){
                let p=json!({"base":base,"sha256":sha,"total":bytes.len()});
                if let Some(Ok((v,_)))=super::peerws::call_blob_rpc(&hub.cfg.home,link,"stage.delta",&p,&patch).await{
                    if v["done"]==true{
                        super::peerws::completed(&hub.cfg.home,link,&sha);
                        return Ok(sha)
                    }
                }
                break
            }
        }
    }
    let total = bytes.len() as u64;
    if v2 {
        let mut at = 0usize;
        let mut fell_back = false;
        loop {
            let end = (at + RAW_PIECE).min(bytes.len());
            match super::peerws::send_blob_chunk(&hub.cfg.home, link, digest, at as u64, total, &bytes[at..end]).await {
                Some(Ok((_have, true))) => return Ok(sha),
                Some(Ok((_have, false))) => {
                    if end >= bytes.len() { return Err("the other machine did not take the whole file".into()) }
                    at = end;
                }
                Some(Err(e)) => return Err(e),
                None => {
                    // Socket dropped mid-upload: fall back cleanly to HTTP/JSON stage.put from offset 0.
                    fell_back = true;
                    break;
                }
            }
        }
        if !fell_back { return Ok(sha) }
    }
    let mut at = 0usize;
    loop {
        let end = (at + PIECE).min(bytes.len());
        let r = ask(hub, link, "stage.put", &json!({"sha256": sha, "at": at, "total": total, "data": b64().encode(&bytes[at..end])})).await?;
        if r["done"] == true { return Ok(sha) }
        if end >= bytes.len() { return Err("the other machine did not take the whole file".into()) }
        at = end;
    }
}

/// `download` over any asker (`ask(params) -> result`): the pieces of a file of `size` bytes whose whole hashes to `sha`.
/// Pipelines up to [`DOWNLOAD_PIPELINE`] concurrent piece fetches once chunk 0 confirms chunked transfer.
pub async fn download_with<F, Fut>(p: &Value, sha: &str, size: u64, ask: F) -> Result<Vec<u8>, String>
where F: Fn(Value) -> Fut, Fut: Future<Output = Result<Value, String>> {
    if size > MAX_BLOB { return Err("file is too large".into()) }
    let mut out: Vec<u8> = Vec::with_capacity(size.min(4 << 20) as usize); // (what a manifest says is not yet what is there)
    // Chunk 0: confirms whether an older owner returns the whole file at once or supports chunked reads.
    let mut q0 = p.clone();
    if !q0.is_object() { q0 = json!({}) }
    q0["at"] = json!(0);
    q0["len"] = json!(PIECE);
    let r0 = ask(q0).await?;
    let got0 = b64().decode(r0["data"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
    if r0["size"].as_u64().is_some_and(|s| s != size) || got0.len() as u64 > size {
        return Err("file changed during sync".into());
    }
    out.extend_from_slice(&got0);
    if (out.len() as u64) < size {
        if got0.is_empty() {
            return Err("file changed during sync".into());
        }
        let step = got0.len();
        let mut offsets: Vec<usize> = Vec::new();
        let mut cursor = out.len();
        while (cursor as u64) < size {
            offsets.push(cursor);
            cursor += step;
        }
        for batch in offsets.chunks(DOWNLOAD_PIPELINE) {
            let futs = batch.iter().map(|&at| {
                let mut q = p.clone();
                if !q.is_object() { q = json!({}) }
                q["at"] = json!(at);
                q["len"] = json!(step);
                ask(q)
            });
            let replies = futures_util::future::try_join_all(futs).await?;
            for r in replies {
                let got = b64().decode(r["data"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
                if r["size"].as_u64().is_some_and(|s| s != size) || out.len() + got.len() > size as usize || got.is_empty() {
                    return Err("file changed during sync".into());
                }
                out.extend_from_slice(&got);
            }
        }
    }
    if out.len() as u64 != size || sha256_hex(&out) != sha { return Err("file changed during sync".into()) }
    Ok(out)
}

/// Fetch from `link` the file its blob method `m` gives for `p` (`at`/`len` are added): `size` bytes hashing to `sha`, as the manifest said.
/// Checks the local content-addressed cache first for a 0-RTT hit before touching the network.
pub async fn download(hub: &Arc<Hub>, link: &str, m: &str, p: &Value, sha: &str, size: u64) -> Result<Vec<u8>, String> {
    if let Some(hit) = super::farblob_cache::get_sha(&hub.cfg.home, sha, Some(size)).await {
        return Ok((*hit).clone());
    }
    let out = download_with(p, sha, size, |q| async move { ask(hub, link, m, &q).await }).await?;
    super::farblob_cache::put_sha_bg(&hub.cfg.home, sha, Arc::new(out.clone()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(n: usize) -> Vec<u8> { (0..n).map(|i| (i * 31 % 251) as u8).collect() }

    #[test]
    fn a_file_is_staged_in_pieces_checked_whole_and_only_its_own_link_reads_it() {
        let d = crate::plat::tmp::dir("farblob-stage");
        let data = bytes(PIECE * 2 + 777);
        let sha = sha256_hex(&data);
        let dir = stage_dir(&d, "l1").unwrap();
        let total = data.len() as u64;
        assert_eq!(put(&dir, &sha, 0, total, &data[..PIECE]), Ok((PIECE as u64, false)));
        // a piece again, or one ahead, is refused and told where the part stands
        assert_eq!(put(&dir, &sha, 0, total, &data[..10]).map(|x| x.0), Ok(10), "at 0 starts again");
        assert_eq!(put(&dir, &sha, PIECE as u64, total, &data[PIECE..2 * PIECE]), Err(("piece out of order".into(), 10)));
        assert!(staged(&d, "l1", &sha).is_none(), "a part is not a file");
        let mut at = 0;
        while at < data.len() { let end = (at + PIECE).min(data.len()); put(&dir, &sha, at as u64, total, &data[at..end]).unwrap(); at = end; }
        assert_eq!(staged(&d, "l1", &sha).as_deref(), Some(&data[..]));
        assert!(staged(&d, "l2", &sha).is_none(), "another link's stage is its own");
        assert!(staged(&d, "../l1", &sha).is_none() && staged(&d, "l1", "../x").is_none());
        assert_eq!(put(&dir, &sha, 0, total, &data[..PIECE]), Ok((total, true)), "held already: nothing more to send");
        // bytes that are not what the name says never become a file
        let bad = sha256_hex(b"other");
        assert_eq!(put(&dir, &bad, 0, 3, b"abc"), Err(("checksum mismatch".into(), 0)));
        assert!(staged(&d, "l1", &bad).is_none());
        assert!(put(&dir, &sha, 0, MAX_BLOB + 1, b"").is_err() && put(&dir, &sha, 5, 6, b"ab").is_err());
        assert!(put(&dir, &sha, u64::MAX, total, b"ab").is_err(), "an offset that would wrap is refused, not added");
        unstage(&d, "l1", &sha);
        assert!(staged(&d, "l1", &sha).is_none());
    }

    #[tokio::test]
    async fn a_download_is_assembled_from_pieces_and_a_file_that_changed_is_refused() {
        let d = crate::plat::tmp::dir("farblob-down");
        let f = d.join("board.kicad_pcb");
        let data = bytes(PIECE * 3 + 5);
        std::fs::write(&f, &data).unwrap();
        let sha = sha256_hex(&data);
        let asks = std::sync::atomic::AtomicUsize::new(0);
        let got = download_with(&json!({"rel":"board.kicad_pcb"}), &sha, data.len() as u64, |q| { asks.fetch_add(1, std::sync::atomic::Ordering::SeqCst); let f = f.clone(); async move {
            assert_eq!(q["rel"], "board.kicad_pcb"); piece(&f, q["at"].as_u64().unwrap(), q["len"].as_u64().unwrap()) } }).await.unwrap();
        assert_eq!(got, data);
        assert_eq!(asks.load(std::sync::atomic::Ordering::SeqCst), 4);
        // an empty file is one ask
        std::fs::write(&f, b"").unwrap();
        assert_eq!(download_with(&json!({}), &sha256_hex(b""), 0, |q| { let f = f.clone(); async move { piece(&f, q["at"].as_u64().unwrap(), q["len"].as_u64().unwrap()) } }).await.unwrap(), Vec::<u8>::new());
        // the file grew, shrank or changed under the same length while it was fetched: an error, never torn bytes
        let mut other = data.clone(); other[PIECE + 1] ^= 1;
        std::fs::write(&f, &other).unwrap();
        let e = download_with(&json!({}), &sha, data.len() as u64, |q| { let f = f.clone(); async move { piece(&f, q["at"].as_u64().unwrap(), q["len"].as_u64().unwrap()) } }).await;
        assert_eq!(e, Err("file changed during sync".into()));
        std::fs::write(&f, &data[..PIECE]).unwrap();
        let e = download_with(&json!({}), &sha, data.len() as u64, |q| { let f = f.clone(); async move { piece(&f, q["at"].as_u64().unwrap(), q["len"].as_u64().unwrap()) } }).await;
        assert_eq!(e, Err("file changed during sync".into()));
        // an older owner answering the whole file at once is taken too
        let small = b"(kicad_sch)".to_vec();
        let whole = json!({"data": b64().encode(&small)});
        assert_eq!(download_with(&json!({}), &sha256_hex(&small), small.len() as u64, |_| { let w = whole.clone(); async move { Ok(w) } }).await.unwrap(), small);
    }

}
