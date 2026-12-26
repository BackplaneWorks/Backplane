//! Remote Native SolidCraft (zero-frame-streaming CAD across linked Backplane machines).
//!
//! Architecture:
//! - Owning hub serves `solidcraft.{project,manifest,blob,push,lock,unlock}` over the signed owner
//!   link (`/far/ws` / `/far/rpc`), sharing `net/farblob.rs` for chunked >256 KB transfer and
//!   `net/farwatch.rs` for stat-based design-change notices.
//! - Mirror hub pulls CAD designs and sidecars (`farwatch::follows("solidcraft", rel)`) into
//!   `<home>/far-solidcraft/<link>/<project>/`, tracks `baseSha256` in `.bp-sync.json`, runs local
//!   native SolidCraft on the mirror folder at full native GPU speed, debounces local saves via
//!   `syncsafe::Settle` + `syncsafe::signature`, pushes via `farblob::upload`, and pulls remote
//!   changes live via `farwatch::changed` + `embed::reload_file`.
//! - Co-editing safety: viewing remote SolidCraft never locks out remote agents' `solidcraft_*`
//!   tools. Instead, owner-side `solidcraft.push` holds strict lock order:
//!   `agents::solidcad::lock_external` (`Session::inner`) -> dirty-session check (`unsaved_for`) ->
//!   `syncsafe::folder_guard` -> `baseSha256` check -> `syncsafe::write_all_or_none` ->
//!   `farblob::unstage` -> `ExternalGuard::reload_written`.
use crate::{
    api::{Caller, Fut, RpcHandler},
    files::{kicad::canonical, syncsafe},
    hub::Hub,
    net::{botnet, farblob, farwatch},
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

pub const MAX_CAD_FILE: u64 = 64 << 20;
const MAX_MANIFEST_FILES: usize = 1024;
const MAX_CONCURRENT_BLOBS: usize = 6;
const SHA_CACHE_CAP: usize = 8192;
const META_FILE: &str = ".bp-sync.json";
const INLINE_FALLBACK_MAX: usize = 180 << 10;

/// Stat-keyed SHA-256 memo cache: avoids re-reading and re-hashing unchanged CAD files on every
/// mirror tick and remote `solidcraft.manifest` RPC while invalidating immediately on any
/// size, mtime, or ctime change.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    mtime_s: i64,
    mtime_ns: i64,
    ctime_s: i64,
    ctime_ns: i64,
}

fn file_stamp(meta: &std::fs::Metadata) -> FileStamp {
    use crate::plat::fs::MetadataExt;
    FileStamp {
        len: meta.len(),
        mtime_s: meta.mtime(),
        mtime_ns: meta.mtime_nsec(),
        ctime_s: meta.ctime(),
        ctime_ns: meta.ctime_nsec(),
    }
}

fn sha_cache() -> &'static Mutex<std::collections::HashMap<PathBuf, (FileStamp, String)>> {
    static C: OnceLock<Mutex<std::collections::HashMap<PathBuf, (FileStamp, String)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn sha256_cached(path: &Path, meta: &std::fs::Metadata) -> Option<String> {
    let stamp = file_stamp(meta);
    if let Some(hit) = sha_cache().lock().unwrap_or_else(|e| e.into_inner()).get(path).filter(|(s, _)| *s == stamp).map(|(_, h)| h.clone()) {
        return Some(hit);
    }
    let bytes = std::fs::read(path).ok()?;
    let sha = farblob::sha256_hex(&bytes);
    let mut g = sha_cache().lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= SHA_CACHE_CAP {
        g.clear();
    }
    g.insert(path.to_path_buf(), (stamp, sha.clone()));
    Some(sha)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullMode {
    /// Merge remote changes into the mirror: fast-forward untouched files, preserve unpushed local
    /// edits, and record conflicts when both sides changed differently.
    Merge,
    /// Explicit user "Reload" (discard local edits and overwrite with the remote version).
    Discard,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestEntry {
    pub rel: String,
    pub sha256: String,
    pub bytes: u64,
    pub mtime: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConflictEntry {
    pub rel: String,
    #[serde(rename = "baseSha256")]
    pub base_sha256: String,
    #[serde(rename = "remoteSha256")]
    pub remote_sha256: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SyncMeta {
    pub link: String,
    pub project: String,
    pub bases: BTreeMap<String, String>,
    #[serde(default)]
    pub conflicts: Vec<ConflictEntry>,
    /// What a pull is bringing (`syncsafe::Incoming`); empty when the last one ended whole.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub incoming: syncsafe::Incoming,
}

/// Safe relative path check: no leading `/`, no `..`, no null bytes, no backslashes.
pub fn safe_rel(rel: &str) -> bool {
    !rel.is_empty()
        && rel.len() <= 512
        && !rel.starts_with('/')
        && !rel.contains('\\')
        && !rel.contains('\0')
        && rel.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

/// Whether `rel` is a syncable SolidCraft CAD/sidecar file, matching `farwatch::follows("solidcraft", rel)`.
pub fn is_syncable(rel: &str) -> bool {
    if !safe_rel(rel) {
        return false;
    }
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if syncsafe::is_temp(name) {
        return false;
    }
    if rel
        .split('/')
        .any(|s| s == ".git" || s == "target" || s == "node_modules" || s == "copies" || s.ends_with("-backups"))
    {
        return false;
    }
    farwatch::follows("solidcraft", rel)
}

fn sha256_file(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    sha256_cached(path, &meta)
}

/// Walk `root` and build a deterministic manifest of all syncable SolidCraft design & sidecar files.
pub fn build_manifest(root: &Path) -> Vec<ManifestEntry> {
    let mut out = Vec::new();
    let Ok(canon_root) = crate::plat::fs::canonicalize(root) else {
        return out;
    };
    let mut stack = vec![(canon_root, String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for ent in entries {
            if out.len() >= MAX_MANIFEST_FILES {
                break;
            }
            let name = ent.file_name().to_string_lossy().into_owned();
            if name == ".git"
                || name == "target"
                || name == "node_modules"
                || name == "copies"
                || name.ends_with("-backups")
                || syncsafe::is_temp(&name)
            {
                continue;
            }
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let path = ent.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if !name.starts_with('.') && !crate::plat::tcc_protected_dir(&path) {
                    stack.push((path, rel));
                }
            } else if meta.is_file() && meta.len() <= MAX_CAD_FILE && is_syncable(&rel) {
                if let Some(sha256) = sha256_cached(&path, &meta) {
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_secs());
                    out.push(ManifestEntry {
                        rel,
                        sha256,
                        bytes: meta.len(),
                        mtime,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

async fn resolve_project_root(hub: &Arc<Hub>, project_id: &str) -> Option<PathBuf> {
    let root = {
        let m = hub.model().await;
        m.projects
            .get(project_id)
            .filter(|p| !p.removed && !p.root.is_empty())
            .map(|p| p.root.clone())
    }?;
    let design = canonical::design_root(&root);
    let p = PathBuf::from(design);
    p.is_dir().then_some(p)
}

fn push_bytes(home: &Path, link: &str, item: &Value) -> Option<Vec<u8>> {
    if let Some(b64) = item["data"].as_str().filter(|s| !s.is_empty()) {
        return base64::engine::general_purpose::STANDARD.decode(b64).ok();
    }
    let sha = item["sha256"].as_str().unwrap_or("");
    farblob::staged(home, link, sha)
}

fn manifest_sig(files: &[ManifestEntry]) -> u64 {
    syncsafe::signature(files.iter().map(|e| (e.rel.as_str(), e.sha256.as_str())))
}

fn peer_supports_staged(home: &Path, link: &str) -> bool {
    match crate::net::peerver::get(home, link) {
        Some(info) if !info.features.is_empty() => info.features.iter().any(|f| f == "stagedBlobs"),
        _ => true,
    }
}

// ---- Remote owning hub side (/far/rpc & /far/ws) ----

pub async fn serve(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Value {
    if m == "solidcraft.project" {
        let th = p["thread"].as_str().unwrap_or("");
        if th.is_empty() {
            return json!({"t":"reply","ok":false,"error":"thread is required"});
        }
        let proj = {
            let model = hub.model().await;
            model.threads.get(th).filter(|t| !t.deleted).map(|t| t.project.clone()).unwrap_or_default()
        };
        if proj.is_empty() {
            return json!({"t":"reply","ok":false,"error":"thread has no project here"});
        }
        return json!({"t":"reply","ok":true,"result":{"project":proj}});
    }
    let project_id = p["project"].as_str().unwrap_or("");
    if project_id.is_empty() {
        return json!({"t":"reply","ok":false,"error":"project is required"});
    }
    let Some(root) = resolve_project_root(hub, project_id).await else {
        return json!({"t":"reply","ok":false,"error":"no such project here"});
    };
    if m == "solidcraft.lock" || m == "solidcraft.unlock" {
        let lock_name = format!("solidcraft.{project_id}");
        let holder = syncsafe::remote_holder(link, p["holder"].as_str().unwrap_or(project_id));
        let Some(srv) = hub.far_mcp() else {
            return json!({"t":"reply","ok":true,"result":{"held":m == "solidcraft.lock","name":lock_name,"holder":holder}});
        };
        let tool = if m == "solidcraft.lock" { "lock_acquire" } else { "lock_release" };
        let args = json!({"name":lock_name,"holder":holder,"note":p["note"].as_str().unwrap_or("Remote SolidCraft edit")});
        let (ok, mut body) = srv.serve(link, &holder, tool, &args).await;
        if let Some(o) = body.as_object_mut() {
            o.insert("holder".into(), json!(holder));
        }
        return json!({"t":"reply","ok":ok,"result":body});
    }
    match m {
        "solidcraft.manifest" => {
            let r = root.clone();
            let files = tokio::task::spawn_blocking(move || build_manifest(&r))
                .await
                .unwrap_or_default();
            json!({"t":"reply","ok":true,"result":{"root":root.to_string_lossy(),"files":files}})
        }
        "solidcraft.blob" => {
            let rel = p["rel"].as_str().unwrap_or("").to_string();
            if !is_syncable(&rel) {
                return json!({"t":"reply","ok":false,"error":"file is not a syncable CAD file"});
            }
            let target = root.join(&rel);
            if let (Some(at), len) = (p["at"].as_u64(), p["len"].as_u64().unwrap_or(farblob::PIECE as u64)) {
                let res = tokio::task::spawn_blocking(move || farblob::piece(&target, at, len)).await;
                return match res {
                    Ok(Ok(piece)) => json!({"t":"reply","ok":true,"result":piece}),
                    Ok(Err(e)) => json!({"t":"reply","ok":false,"error":e}),
                    Err(_) => json!({"t":"reply","ok":false,"error":"blob read failed"}),
                };
            }
            let want_sha = p["sha256"].as_str().unwrap_or("").to_string();
            let res = tokio::task::spawn_blocking(move || -> Result<(String, Vec<u8>), String> {
                let meta = std::fs::metadata(&target).map_err(|_| "file not found".to_string())?;
                if !meta.is_file() || meta.len() > MAX_CAD_FILE {
                    return Err("file unavailable or too large".into());
                }
                let bytes = std::fs::read(&target).map_err(|e| e.to_string())?;
                let sha = farblob::sha256_hex(&bytes);
                if !want_sha.is_empty() && sha != want_sha {
                    return Err("file changed during sync".into());
                }
                Ok((sha, bytes))
            })
            .await;
            match res {
                Ok(Ok((sha, bytes))) => json!({
                    "t":"reply","ok":true,
                    "result":{"rel":rel,"sha256":sha,"data":base64::engine::general_purpose::STANDARD.encode(bytes)}
                }),
                Ok(Err(e)) => json!({"t":"reply","ok":false,"error":e}),
                Err(_) => json!({"t":"reply","ok":false,"error":"blob read failed"}),
            }
        }
        "solidcraft.push" => {
            let cad_guard = match crate::agents::solidcad::get() {
                Some(cad) => cad.lock_external(&root).await,
                None => None,
            };
            serve_push_with_guard(hub, link, &root, p, cad_guard).await
        }
        _ => json!({"t":"reply","ok":false,"error":"unknown solidcraft remote method"}),
    }
}

async fn serve_push_with_guard(
    hub: &Arc<Hub>,
    link: &str,
    root: &Path,
    p: &Value,
    cad_guard: Option<crate::agents::solidcad::session::ExternalGuard>,
) -> Value {
    let Some(arr) = p["files"].as_array() else {
        return json!({"t":"reply","ok":false,"error":"files array required"});
    };
    let copy_label = p["copyLabel"].as_str().unwrap_or("").trim().to_string();
    if !copy_label.is_empty() && !botnet::safe(&copy_label) {
        return json!({"t":"reply","ok":false,"error":"invalid copyLabel"});
    }
    let mut decoded: Vec<(String, String, String, Vec<u8>, bool)> = Vec::with_capacity(arr.len());
    for item in arr {
        let rel = item["rel"].as_str().unwrap_or("").to_string();
        let base_sha = item["baseSha256"].as_str().unwrap_or("").to_string();
        let sha = item["sha256"].as_str().unwrap_or("").to_string();
        let staged = item["data"].as_str().is_none_or(str::is_empty);
        if !is_syncable(&rel) {
            return json!({"t":"reply","ok":false,"error":format!("not syncable: {rel}")});
        }
        let Some(bytes) = push_bytes(&hub.cfg.home, link, item) else {
            return json!({"t":"reply","ok":false,"error":format!("no readable bytes for {rel}")});
        };
        if bytes.len() as u64 > MAX_CAD_FILE || farblob::sha256_hex(&bytes) != sha {
            return json!({"t":"reply","ok":false,"error":format!("checksum mismatch for {rel}")});
        }
        decoded.push((rel, base_sha, sha, bytes, staged));
    }

    // Strict lock order: Session::inner -> dirty check (agent + embedded SolidCraft pane) -> folder_guard -> baseSha check -> atomic write -> reload.
    let target_paths: Vec<PathBuf> = decoded.iter().map(|(rel, _, _, _, _)| root.join(rel)).collect();
    if copy_label.is_empty() {
        if let Some(ref g) = cad_guard {
            if let Some(block) = g.unsaved_for(&target_paths).await {
                let (reason, blk_path) = match block {
                    crate::agents::solidcad::session::ExternalBlock::Unsaved(p) => ("unsaved agent edit", p),
                    crate::agents::solidcad::session::ExternalBlock::Busy(p) => ("agent session busy", p),
                };
                let blk_norm = (!blk_path.is_empty()).then(|| canonical::same_file(&blk_path));
                let matched_rel = blk_norm.and_then(|bn| {
                    decoded
                        .iter()
                        .find(|(rel, _, _, _, _)| canonical::same_file(&root.join(rel).to_string_lossy()) == bn)
                        .map(|(rel, _, _, _, _)| rel.clone())
                });
                let conflicts: Vec<ConflictEntry> = decoded
                    .iter()
                    .filter(|(rel, _, _, _, _)| matched_rel.as_ref().map_or(true, |m| m == rel))
                    .map(|(rel, base_sha, _, _, _)| ConflictEntry {
                        rel: rel.clone(),
                        base_sha256: base_sha.clone(),
                        remote_sha256: sha256_file(&root.join(rel)).unwrap_or_default(),
                        reason: reason.into(),
                    })
                    .collect();
                return json!({
                    "t":"reply","ok":false,"error":"conflict",
                    "reason":reason,"conflict":conflicts
                });
            }
        }
        let root_str = root.to_string_lossy().into_owned();
        match super::embed::unsaved_docs_checked(&root_str).await {
            Err(_) => {
                let conflicts: Vec<ConflictEntry> = decoded
                    .iter()
                    .map(|(rel, base_sha, _, _, _)| ConflictEntry {
                        rel: rel.clone(),
                        base_sha256: base_sha.clone(),
                        remote_sha256: sha256_file(&root.join(rel)).unwrap_or_default(),
                        reason: "embedded editor busy".into(),
                    })
                    .collect();
                return json!({
                    "t":"reply","ok":false,"error":"conflict",
                    "reason":"embedded editor busy","conflict":conflicts
                });
            }
            Ok(unsaved) if !unsaved.is_empty() => {
                let unsaved_norm: HashSet<String> = unsaved.iter().map(|p| canonical::same_file(p)).collect();
                let conflicts: Vec<ConflictEntry> = decoded
                    .iter()
                    .filter(|(rel, _, _, _, _)| unsaved_norm.contains(&canonical::same_file(&root.join(rel).to_string_lossy())))
                    .map(|(rel, base_sha, _, _, _)| ConflictEntry {
                        rel: rel.clone(),
                        base_sha256: base_sha.clone(),
                        remote_sha256: sha256_file(&root.join(rel)).unwrap_or_default(),
                        reason: "unsaved local edit".into(),
                    })
                    .collect();
                if !conflicts.is_empty() {
                    return json!({
                        "t":"reply","ok":false,"error":"conflict",
                        "reason":"unsaved local edit","conflict":conflicts
                    });
                }
            }
            Ok(_) => {}
        }
    }

    let _folder_guard = syncsafe::folder_guard(root).await;
    let staged_shas: Vec<String> = decoded
        .iter()
        .filter(|(_, _, _, _, staged)| *staged)
        .map(|(_, _, sha, _, _)| sha.clone())
        .collect();
    let root_w = root.to_path_buf();
    let copy_w = copy_label.clone();
    let res = tokio::task::spawn_blocking(move || -> Value {
        if copy_w.is_empty() {
            let mut conflicts = Vec::new();
            for (rel, base_sha, _, _, _) in &decoded {
                let cur = sha256_file(&root_w.join(rel)).unwrap_or_default();
                if cur != *base_sha {
                    conflicts.push(ConflictEntry {
                        rel: rel.clone(),
                        base_sha256: base_sha.clone(),
                        remote_sha256: cur,
                        reason: String::new(),
                    });
                }
            }
            if !conflicts.is_empty() {
                return json!({"t":"reply","ok":false,"error":"conflict","conflict":conflicts});
            }
        }
        let dest_root = if copy_w.is_empty() {
            root_w
        } else {
            root_w.join("copies").join(&copy_w)
        };
        let pairs: Vec<(PathBuf, Vec<u8>)> = decoded
            .iter()
            .map(|(rel, _, _, bytes, _)| (dest_root.join(rel), bytes.clone()))
            .collect();
        if let Err(e) = syncsafe::write_all_or_none(&pairs) {
            return json!({"t":"reply","ok":false,"error":e});
        }
        let written: Vec<Value> = decoded
            .into_iter()
            .map(|(rel, _, sha, _, _)| json!({"rel": rel, "sha256": sha}))
            .collect();
        json!({"t":"reply","ok":true,"result":{"written":written,"copyLabel":copy_w}})
    })
    .await
    .unwrap_or_else(|_| json!({"t":"reply","ok":false,"error":"push failed"}));

    drop(_folder_guard);
    if res["ok"] == true {
        for sha in staged_shas {
            farblob::unstage(&hub.cfg.home, link, &sha);
        }
        if copy_label.is_empty() {
            if let Some(g) = cad_guard {
                g.reload_written(&target_paths).await;
            }
            let root_str = root.to_string_lossy().into_owned();
            if super::embed::is_live(&root_str) {
                let open_file = super::embed::open_file_of(&root_str);
                if !open_file.is_empty() {
                    let open_norm = canonical::same_file(&open_file);
                    if target_paths.iter().any(|p| canonical::same_file(&p.to_string_lossy()) == open_norm) {
                        if let Err(why) = super::embed::reload_file(hub, &root_str, &open_file).await {
                            super::embed::set_coedit_state(
                                hub,
                                &root_str,
                                json!({"state": "conflict", "file": open_file, "reason": why}),
                            ).await;
                        }
                    }
                }
            }
        }
    }
    res
}

// ---- Local hub side (synced mirror + bi-directional sync loop) ----

pub fn cache_dir(home: &Path, link: &str, project_id: &str) -> PathBuf {
    home.join("far-solidcraft").join(link).join(project_id)
}

fn load_meta(dir: &Path, link: &str, project_id: &str) -> SyncMeta {
    std::fs::read_to_string(dir.join(META_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| SyncMeta {
            link: link.to_string(),
            project: project_id.to_string(),
            bases: BTreeMap::new(),
            ..Default::default()
        })
}

fn save_meta(dir: &Path, meta: &SyncMeta) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(meta).unwrap_or_default();
    syncsafe::write_atomic(&dir.join(META_FILE), &bytes)
}

/// Pull remote CAD files into `<home>/far-solidcraft/<link>/<project>/` using 3-way `syncsafe::decide`
/// and chunked `farblob::download`. Never overwrites unpushed local saves in `PullMode::Merge`.
pub async fn sync_pull(
    hub: &Arc<Hub>,
    link: &str,
    project_id: &str,
    mode: PullMode,
) -> Result<Value, String> {
    sync_pull_with_unsaved(hub, link, project_id, mode, &[]).await
}

/// Put what a pull has ready on disk: removals (`None`) first, then the fetched files. In `PullMode::Merge` a file SolidCraft has unsaved now, or whose
/// bytes are no longer those of the last pull, stays as it is and becomes a conflict. If SolidCraft cannot answer nothing is touched, and the error
/// makes the caller pull again. The disk is looked at only when a file's turn comes: after a rename in upper/lower case only, a disk that ignores case
/// answers for the new name with the old file until that one is removed. The folders are not flushed here: the caller does that once, before it saves the record.
async fn put(dir: &Path, mode: PullMode, ready: Vec<(String, Option<Vec<u8>>)>, remote: &BTreeMap<String, ManifestEntry>, meta: &mut SyncMeta, conflicts: &mut Vec<ConflictEntry>, done: &mut Vec<String>) -> Result<(), String> {
    if ready.is_empty() { return Ok(()) }
    let merge = mode == PullMode::Merge;
    let unsaved = if merge { super::embed::unsaved_docs_checked(&dir.to_string_lossy()).await? } else { Vec::new() };
    let unsaved: HashSet<String> = unsaved.iter().map(|p| canonical::same_file(p)).collect();
    let (gone, mut new): (Vec<_>, Vec<_>) = ready.into_iter().partition(|(_, bytes)| bytes.is_none());
    let mut first_err = None;
    let mut turns: Vec<Vec<_>> = vec![gone];
    while !new.is_empty() { turns.push(new.drain(..new.len().min(MAX_CONCURRENT_BLOBS)).collect()) }
    for turn in turns {
        let writes: Vec<_> = turn.into_iter().map(|(rel, bytes)| {
            let (path, base) = (dir.join(&rel), meta.bases.get(&rel).cloned());
            let open = unsaved.contains(&canonical::same_file(&path.to_string_lossy()));
            (rel, tokio::task::spawn_blocking(move || {
                if open { return Ok(Some("unsaved local edit")) }
                if merge && std::fs::read(&path).is_ok_and(|b| Some(farblob::sha256_hex(&b)) != base) { return Ok(Some("")) }
                match bytes { Some(b) => syncsafe::write_unflushed(&path, &b)?, None => { let _ = std::fs::remove_file(&path); } }
                Ok::<_, std::io::Error>(None)
            }))
        }).collect();
        for (rel, write) in writes {
            let sha = remote.get(&rel).map(|e| e.sha256.clone());
            match write.await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string())) {
                Ok(None) => { match sha { Some(sha) => meta.bases.insert(rel.clone(), sha), None => meta.bases.remove(&rel) }; done.push(rel) }
                Ok(Some(why)) => conflicts.push(ConflictEntry { base_sha256: meta.bases.get(&rel).cloned().unwrap_or_default(), remote_sha256: sha.unwrap_or_default(), rel, reason: why.into() }),
                Err(e) => { first_err.get_or_insert(e); }
            }
        }
    }
    first_err.map_or(Ok(()), Err)
}

/// A pull that failed had replaced `files` already: when the open design is one of them its window reads it again. The next pull finds it in place and says
/// nothing of it, so the window would go on showing, and saving, the old one. In a task of its own: an open that pulls holds the window's lock.
fn reread_open(hub: &Arc<Hub>, dir: &Path, files: &[String]) {
    let root = dir.to_string_lossy().into_owned(); let open = super::embed::open_file_of(&root); let same = canonical::same_file(&open);
    if open.is_empty() || !Path::new(&open).is_file() || !files.iter().any(|rel| canonical::same_file(&dir.join(rel).to_string_lossy()) == same) { return }
    let hub = hub.clone();
    tokio::spawn(async move {
        if let Err(why) = super::embed::reload_file(&hub, &root, &open).await {
            super::embed::set_sync_state(&hub, &root, json!({"state": "conflict", "reason": why, "conflicts": [{"rel": open}]})).await;
        }
    });
}

/// Like `sync_pull`, but treats any path in `unsaved` as having unsaved local in-memory edits:
/// in `PullMode::Merge`, a remote update to such a file records a Conflict instead of rewriting disk underneath SolidCraft.
/// SolidCraft and the disk are asked again right before files are replaced or removed (`put`): an edit can begin, or be saved, while the pull runs.
pub async fn sync_pull_with_unsaved(
    hub: &Arc<Hub>,
    link: &str,
    project_id: &str,
    mode: PullMode,
    unsaved: &[String],
) -> Result<Value, String> {
    if !botnet::safe(link) || !botnet::safe(project_id) {
        return Err("invalid link or project id".into());
    }
    let res = farblob::ask(hub, link, "solidcraft.manifest", &json!({"project": project_id})).await?;
    let remote_entries: Vec<ManifestEntry> =
        serde_json::from_value(res["files"].clone()).map_err(|e| e.to_string())?;
    let dir = cache_dir(&hub.cfg.home, link, project_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let _fg = syncsafe::folder_guard(&dir).await;
    let mut meta = load_meta(&dir, link, project_id);
    let dir_scan = dir.clone();
    let local_entries = tokio::task::spawn_blocking(move || build_manifest(&dir_scan))
        .await
        .unwrap_or_default();

    let remote_map: BTreeMap<String, ManifestEntry> =
        remote_entries.into_iter().map(|e| (e.rel.clone(), e)).collect();
    let local_map: BTreeMap<String, ManifestEntry> =
        local_entries.into_iter().map(|e| (e.rel.clone(), e)).collect();
    let unsaved_norm: HashSet<String> = unsaved.iter().map(|p| canonical::same_file(p)).collect();
    if !meta.incoming.is_empty() { syncsafe::take_arrived(&dir, &mut meta.bases, &mut meta.incoming, &local_map.values().map(|e| (e.rel.clone(), e.sha256.clone())).collect()).await? }
    // the record as it is now: what the plan below adds to it is not flushed yet
    let mut note = meta.clone();

    let mut all_rels: BTreeSet<String> = BTreeSet::new();
    all_rels.extend(meta.bases.keys().cloned());
    all_rels.extend(local_map.keys().cloned());
    all_rels.extend(remote_map.keys().cloned());

    let mut unchanged = 0usize;
    let mut done = Vec::<String>::new();
    let mut ready = Vec::<(String, Option<Vec<u8>>)>::new();
    let mut conflicts = Vec::<ConflictEntry>::new();
    let mut to_download = Vec::<ManifestEntry>::new();
    let mut folders = syncsafe::Folders::default();

    for rel in all_rels {
        let base = meta.bases.get(&rel).map(String::as_str);
        let local_sha = local_map.get(&rel).map(|e| e.sha256.as_str());
        let remote_ent = remote_map.get(&rel);
        let remote_sha = remote_ent.map(|e| e.sha256.as_str());

        let decision = match mode {
            PullMode::Discard => {
                if local_sha == remote_sha {
                    syncsafe::Decision::InSync
                } else {
                    syncsafe::Decision::TakeRemote
                }
            }
            PullMode::Merge => syncsafe::decide(base, local_sha, remote_sha),
        };

        match decision {
            syncsafe::Decision::InSync => {
                if let Some(sha) = remote_sha {
                    if base != Some(sha) { folders.found(&dir, &rel) }
                    meta.bases.insert(rel, sha.to_string());
                } else {
                    meta.bases.remove(&rel);
                }
                unchanged += 1;
            }
            syncsafe::Decision::TakeRemote => {
                if matches!(mode, PullMode::Merge)
                    && !unsaved_norm.is_empty()
                    && unsaved_norm.contains(&canonical::same_file(&dir.join(&rel).to_string_lossy()))
                {
                    conflicts.push(ConflictEntry {
                        rel,
                        base_sha256: base.unwrap_or_default().to_string(),
                        remote_sha256: remote_sha.unwrap_or_default().to_string(),
                        reason: "unsaved local edit".into(),
                    });
                    continue;
                }
                if let Some(entry) = remote_ent {
                    folders.writes(&dir, &rel);
                    to_download.push(entry.clone());
                } else {
                    ready.push((rel, None));
                }
            }
            syncsafe::Decision::PushLocal => {
                // Keep unpushed local modification/addition intact; watcher will push it.
            }
            syncsafe::Decision::Conflict => {
                conflicts.push(ConflictEntry {
                    rel,
                    base_sha256: base.unwrap_or_default().to_string(),
                    remote_sha256: remote_sha.unwrap_or_default().to_string(),
                    reason: String::new(),
                });
            }
        }
    }

    note.incoming = to_download.iter().map(|e| (e.rel.clone(), Some(e.sha256.clone()))).chain(ready.iter().map(|(rel, _)| (rel.clone(), None))).collect();
    if !note.incoming.is_empty() { if let Err(e) = save_meta(&dir, &note) { eprintln!("solidcraft: a pull goes on without a note of what it brings: {e}") } }
    meta.incoming = note.incoming;

    let mut failed = None;
    if !to_download.is_empty() {
        let sem = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_BLOBS));
        let mut set = tokio::task::JoinSet::new();
        for entry in to_download {
            let permit = sem.clone();
            let hub_c = hub.clone();
            let link_c = link.to_string();
            let proj_c = project_id.to_string();
            set.spawn(async move {
                let p = permit.acquire_owned().await.map_err(|_| "download semaphore closed".to_string())?;
                let bytes = farblob::download(
                    &hub_c,
                    &link_c,
                    "solidcraft.blob",
                    &json!({"project": proj_c, "rel": entry.rel, "sha256": entry.sha256}),
                    &entry.sha256,
                    entry.bytes,
                )
                .await
                .map_err(|e| format!("fetch {} failed: {e}", entry.rel))?;
                // the permit goes along until the bytes are taken, so no more than these few wait during a `put`
                Ok::<_, String>((entry.rel, bytes, p))
            });
        }
        // one question to SolidCraft for all of them, or for each 64 MB of a large project
        let mut held = 0;
        while let Some(res) = set.join_next().await {
            match res {
                Ok(Ok((rel, bytes, _p))) => {
                    held += bytes.len() as u64;
                    ready.push((rel, Some(bytes)));
                }
                Ok(Err(e)) => failed = Some(e),
                Err(e) => failed = Some(format!("download task failed: {e}")),
            }
            if failed.is_none() && held >= MAX_CAD_FILE {
                held = 0;
                failed = put(&dir, mode, std::mem::take(&mut ready), &remote_map, &mut meta, &mut conflicts, &mut done).await.err();
            }
            if failed.is_some() { set.abort_all(); break }
        }
    }
    // what arrived before a failure is kept too
    let last = put(&dir, mode, ready, &remote_map, &mut meta, &mut conflicts, &mut done).await;
    if let Some(e) = failed.or(last.err()) {
        meta.incoming.retain(|rel, sha| meta.bases.get(rel) != sha.as_ref());
        match folders.flush().await { Ok(()) => { let _ = save_meta(&dir, &meta); } Err(why) => eprintln!("solidcraft: the record of a pull was not saved: {why}") }
        reread_open(hub, &dir, &done);
        return Err(e);
    }
    done.sort();
    let (updated, removed): (Vec<String>, Vec<String>) = done.into_iter().partition(|rel| remote_map.contains_key(rel));

    meta.conflicts = conflicts.clone();
    meta.incoming.clear();
    let saved = match folders.flush().await { Ok(()) => save_meta(&dir, &meta).map_err(|e| e.to_string()), Err(why) => Err(why) };
    if let Err(why) = saved { reread_open(hub, &dir, &updated); return Err(why) }
    Ok(json!({
        "dir": dir.to_string_lossy(),
        "pulled": updated.len(),
        "unchanged": unchanged,
        "updated": updated,
        "removed": removed,
        "total": remote_map.len(),
        "conflicts": conflicts,
    }))
}

/// Push locally modified CAD files back to the remote owning hub using chunked `farblob::upload`
/// and `baseSha256` optimistic concurrency checking.
pub async fn sync_push(
    hub: &Arc<Hub>,
    link: &str,
    project_id: &str,
    copy_label: &str,
) -> Result<Value, String> {
    if !botnet::safe(link) || !botnet::safe(project_id) {
        return Err("invalid link or project id".into());
    }
    let dir = cache_dir(&hub.cfg.home, link, project_id);
    if !dir.is_dir() {
        return Err("remote project is not synced locally yet".into());
    }
    let _fg = syncsafe::folder_guard(&dir).await;
    let mut meta = load_meta(&dir, link, project_id);
    let dir_scan = dir.clone();
    let current = tokio::task::spawn_blocking(move || build_manifest(&dir_scan))
        .await
        .unwrap_or_default();
    // what a killed pull brought is the owner's own, not an edit to send
    if !meta.incoming.is_empty() { syncsafe::take_arrived(&dir, &mut meta.bases, &mut meta.incoming, &current.iter().map(|e| (e.rel.clone(), e.sha256.clone())).collect()).await? }
    let mut changed = Vec::new();
    for entry in current {
        let base = meta.bases.get(&entry.rel).cloned().unwrap_or_default();
        if base == entry.sha256 {
            continue;
        }
        let bytes = std::fs::read(dir.join(&entry.rel)).map_err(|e| e.to_string())?;
        changed.push((entry.rel, base, entry.sha256, bytes));
    }
    if changed.is_empty() {
        return Ok(json!({"pushed": 0, "conflicts": meta.conflicts}));
    }

    let use_staged = peer_supports_staged(&hub.cfg.home, link);
    let mut payload = Vec::with_capacity(changed.len());
    if use_staged && changed.len() > 1 {
        let sem = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_BLOBS));
        let mut set = tokio::task::JoinSet::new();
        for (idx, (rel, base, sha, bytes)) in changed.into_iter().enumerate() {
            let permit = sem.clone();
            let hub_c = hub.clone();
            let link_c = link.to_string();
            set.spawn(async move {
                let _p = permit.acquire_owned().await.map_err(|_| "upload semaphore closed".to_string())?;
                let uploaded = farblob::upload(&hub_c, &link_c, &bytes).await?;
                if uploaded != sha {
                    return Err(format!("checksum mismatch staging {rel}"));
                }
                Ok::<(usize, Value), String>((
                    idx,
                    json!({
                        "rel": rel,
                        "baseSha256": base,
                        "sha256": sha,
                    }),
                ))
            });
        }
        let mut ordered = vec![Value::Null; set.len()];
        while let Some(res) = set.join_next().await {
            match res {
                Ok(Ok((idx, item))) => ordered[idx] = item,
                Ok(Err(e)) => { set.abort_all(); return Err(e); }
                Err(e) => { set.abort_all(); return Err(format!("upload task failed: {e}")); }
            }
        }
        payload = ordered;
    } else {
        for (rel, base, sha, bytes) in changed {
            if use_staged {
                let uploaded = farblob::upload(hub, link, &bytes).await?;
                if uploaded != sha {
                    return Err(format!("checksum mismatch staging {rel}"));
                }
                payload.push(json!({
                    "rel": rel,
                    "baseSha256": base,
                    "sha256": sha,
                }));
            } else if bytes.len() <= INLINE_FALLBACK_MAX {
                payload.push(json!({
                    "rel": rel,
                    "baseSha256": base,
                    "sha256": sha,
                    "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                }));
            } else {
                return Err("remote Backplane peer does not support stagedBlobs for files >180 KiB".into());
            }
        }
    }

    let (code, body) = hub
        .far_raw(
            link,
            "solidcraft.push",
            &json!({"project": project_id, "files": payload, "copyLabel": copy_label}),
        )
        .await;
    if code != 200 {
        return Err(format!("remote push failed ({code})"));
    }
    let reply: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if reply["ok"] != true {
        if let Ok(conflicts) = serde_json::from_value::<Vec<ConflictEntry>>(reply["conflict"].clone()) {
            if !conflicts.is_empty() {
                let transient = matches!(
                    reply["reason"].as_str(),
                    Some("unsaved agent edit" | "agent session busy" | "embedded editor busy")
                );
                if !transient {
                    meta.conflicts = conflicts.clone();
                    let _ = save_meta(&dir, &meta);
                }
                return Ok(json!({
                    "pushed": 0,
                    "retry": transient,
                    "conflict": true,
                    "reason": reply["reason"],
                    "conflicts": conflicts,
                }));
            }
        }
        return Err(reply["error"].as_str().unwrap_or("push refused").into());
    }
    if copy_label.is_empty() {
        for w in reply["result"]["written"].as_array().into_iter().flatten() {
            if let (Some(rel), Some(sha)) = (w["rel"].as_str(), w["sha256"].as_str()) {
                meta.bases.insert(rel.to_string(), sha.to_string());
            }
        }
        meta.conflicts.clear();
        let _ = save_meta(&dir, &meta);
    }
    Ok(json!({
        "pushed": reply["result"]["written"].as_array().map_or(0, Vec::len),
        "copyLabel": copy_label,
        "conflicts": [],
    }))
}

fn active_mirrors() -> &'static Mutex<HashSet<(PathBuf, String, String)>> {
    static M: OnceLock<Mutex<HashSet<(PathBuf, String, String)>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

async fn next_remote_change(hub: Arc<Hub>, link: String, project_id: String, have: String) -> Result<String, String> {
    farwatch::changed(&hub, &link, &project_id, "solidcraft", &have).await
}

/// Start the bi-directional mirror loop for a live remote SolidCraft session (idempotent).
/// - Watches local saves in `mirror_root`, waits for `syncsafe::Settle` (2 identical ticks),
///   and pushes via `farblob::upload`.
/// - Listens to `farwatch::changed(..., "solidcraft", &sig)` over `/far/ws` (or RPC poll fallback),
///   merges remote updates, and reloads the open file live in local SolidCraft.
pub fn start_mirror(hub: Arc<Hub>, link: String, project_id: String, mirror_root: String) {
    let key = (hub.cfg.home.clone(), link.clone(), project_id.clone());
    if !active_mirrors().lock().unwrap().insert(key.clone()) {
        return;
    }
    tokio::spawn(async move {
        let dir = PathBuf::from(&mirror_root);
        let mut settle = syncsafe::Settle::default();

        let mut remote_sig = String::new();
        let mut seen_alive = false;
        let mut startup_ticks = 0u32;
        let mut watch_fut = Box::pin(next_remote_change(
            hub.clone(),
            link.clone(),
            project_id.clone(),
            remote_sig.clone(),
        ));

        loop {
            let local_tick = tokio::time::sleep(Duration::from_millis(120));
            tokio::select! {
                _ = local_tick => {
                    let alive = super::embed::is_live(&mirror_root);
                    if alive {
                        seen_alive = true;
                        startup_ticks = 0;
                    } else if seen_alive {
                        if dir.is_dir() {
                            let _ = sync_push(&hub, &link, &project_id, "").await;
                        }
                        break;
                    } else {
                        startup_ticks += 1;
                        if startup_ticks > 500 {
                            if dir.is_dir() {
                                let _ = sync_push(&hub, &link, &project_id, "").await;
                            }
                            break;
                        }
                        continue;
                    }
                    if !dir.is_dir() {
                        break;
                    }
                    let dir_scan = dir.clone();
                    let entries = tokio::task::spawn_blocking(move || build_manifest(&dir_scan))
                        .await
                        .unwrap_or_default();
                    let sig = manifest_sig(&entries);
                    if settle.observe(sig) {
                        let meta = load_meta(&dir, &link, &project_id);
                        if !meta.conflicts.is_empty() {
                            settle.retry();
                            continue;
                        }
                        super::embed::set_sync_state(&hub, &mirror_root, json!({"state": "pushing"})).await;
                        match sync_push(&hub, &link, &project_id, "").await {
                            Ok(v) if v["retry"] == true => {
                                settle.retry();
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                            Ok(v) if v["conflict"] == true => {
                                super::embed::set_sync_state(
                                    &hub,
                                    &mirror_root,
                                    json!({"state": "conflict", "reason": v["reason"], "conflicts": v["conflicts"]}),
                                ).await;
                            }
                            Ok(_) => {
                                super::embed::set_sync_state(&hub, &mirror_root, json!({"state": "synced"})).await;
                            }
                            Err(why) => {
                                settle.retry();
                                super::embed::set_sync_state(
                                    &hub,
                                    &mirror_root,
                                    json!({"state": "offline", "reason": why}),
                                ).await;
                            }
                        }
                    }
                }
                watch_res = &mut watch_fut => {
                    if !super::embed::is_live(&mirror_root) && (seen_alive || startup_ticks > 150) {
                        if dir.is_dir() {
                            let _ = sync_push(&hub, &link, &project_id, "").await;
                        }
                        break;
                    }
                    match watch_res {
                        Ok(next_sig) => {
                            if super::embed::is_starting(&mirror_root) && !super::embed::wait_started(&mirror_root).await {
                                // Window exited while starting; flush any local edits and stop the mirror loop.
                                if dir.is_dir() {
                                    let _ = sync_push(&hub, &link, &project_id, "").await;
                                }
                                break;
                            }
                            let unsaved = match super::embed::unsaved_docs_checked(&mirror_root).await {
                                Ok(u) => u,
                                Err(why) => {
                                    // Fail closed: never pull over disk if we cannot verify whether SolidCraft has unsaved edits.
                                    super::embed::set_sync_state(
                                        &hub,
                                        &mirror_root,
                                        json!({"state": "conflict", "reason": why, "conflicts": []}),
                                    ).await;
                                    tokio::time::sleep(Duration::from_secs(1)).await;
                                    watch_fut = Box::pin(next_remote_change(
                                        hub.clone(),
                                        link.clone(),
                                        project_id.clone(),
                                        remote_sig.clone(),
                                    ));
                                    continue;
                                }
                            };
                            match sync_pull_with_unsaved(&hub, &link, &project_id, PullMode::Merge, &unsaved).await {
                                Ok(res) => {
                                    remote_sig = next_sig;

                                    let conflicts = res["conflicts"].as_array().map_or(0, Vec::len);
                                    if conflicts > 0 {
                                        super::embed::set_sync_state(
                                            &hub,
                                            &mirror_root,
                                            json!({"state": "conflict", "conflicts": res["conflicts"]}),
                                        ).await;
                                    } else {
                                        super::embed::set_sync_state(&hub, &mirror_root, json!({"state": "synced"})).await;
                                    }
                                    let open_file = super::embed::open_file_of(&mirror_root);
                                    if !open_file.is_empty() {
                                        let open_norm = canonical::same_file(&open_file);
                                        let hit = res["updated"]
                                            .as_array()
                                            .into_iter()
                                            .flatten()
                                            .filter_map(Value::as_str)
                                            .any(|rel| canonical::same_file(&dir.join(rel).to_string_lossy()) == open_norm);
                                        if hit {
                                            if let Err(why) = super::embed::reload_file(&hub, &mirror_root, &open_file).await {
                                                super::embed::set_sync_state(
                                                    &hub,
                                                    &mirror_root,
                                                    json!({"state": "conflict", "reason": why, "conflicts": [{"rel": open_file}]}),
                                                ).await;
                                            }
                                        }
                                    }
                                }
                                Err(why) => {
                                    super::embed::set_sync_state(
                                        &hub,
                                        &mirror_root,
                                        json!({"state": "offline", "reason": why}),
                                    ).await;
                                    tokio::time::sleep(Duration::from_secs(2)).await;
                                }
                            }
                        }
                        Err(_) => {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                    watch_fut = Box::pin(next_remote_change(
                        hub.clone(),
                        link.clone(),
                        project_id.clone(),
                        remote_sig.clone(),
                    ));
                }
            }
        }
        active_mirrors().lock().unwrap().remove(&key);
    });
}

fn parse_target(p: &Value) -> Option<(String, String)> {
    let link = p["link"].as_str().unwrap_or("");
    let project = p["project"].as_str().unwrap_or("");
    if !link.is_empty() && !project.is_empty() {
        return Some((link.to_string(), project.to_string()));
    }
    let raw = p["remote"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| p["project"].as_str())
        .or_else(|| p["thread"].as_str())
        .unwrap_or("");
    raw.split_once('~')
        .filter(|(l, id)| !l.is_empty() && !id.is_empty())
        .map(|(l, id)| (l.to_string(), id.to_string()))
}

pub struct RemoteSolidCraftRpc;

impl RpcHandler for RemoteSolidCraftRpc {
    fn methods(&self) -> &'static [&'static str] {
        &[
            "solidcraft.remote.sync",
            "solidcraft.remote.reload",
            "solidcraft.remote.push",
            "solidcraft.remote.status",
        ]
    }
    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _who: &'a Caller,
        id: &'a Value,
        method: &'a str,
        p: &'a Value,
    ) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let Some((link, project_id)) = parse_target(p) else {
                return vec![json!({"t":"reply","id":id,"ok":false,"error":"link and project are required"})];
            };
            let dir = cache_dir(&hub.cfg.home, &link, &project_id);
            let root = dir.to_string_lossy().into_owned();
            match method {
                "solidcraft.remote.sync" | "solidcraft.remote.reload" => {
                    let mode = if method == "solidcraft.remote.reload" || p["force"] == true {
                        PullMode::Discard
                    } else {
                        PullMode::Merge
                    };
                    let unsaved = if matches!(mode, PullMode::Merge) {
                        match super::embed::unsaved_docs_checked(&root).await {
                            Ok(u) => u,
                            Err(why) => {
                                super::embed::set_sync_state(
                                    hub,
                                    &root,
                                    json!({"state": "conflict", "reason": why, "conflicts": []}),
                                ).await;
                                return vec![json!({"t":"reply","id":id,"ok":false,"error":why})];
                            }
                        }
                    } else {
                        Vec::new()
                    };
                    match sync_pull_with_unsaved(hub, &link, &project_id, mode, &unsaved).await {
                        Ok(r) => {
                            let conflicts = r["conflicts"].as_array().map_or(0, Vec::len);
                            let sync = if conflicts > 0 {
                                json!({"state": "conflict", "conflicts": r["conflicts"]})
                            } else {
                                json!({"state": "synced"})
                            };
                            super::embed::set_sync_state(hub, &root, sync).await;
                            let open_file = super::embed::open_file_of(&root);
                            if !open_file.is_empty() {
                                let open_norm = canonical::same_file(&open_file);
                                let hit = r["updated"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(Value::as_str)
                                    .any(|rel| canonical::same_file(&dir.join(rel).to_string_lossy()) == open_norm);
                                if hit {
                                    let reload_res = if matches!(mode, PullMode::Discard) {
                                        super::embed::reload_file_discard(hub, &root, &open_file).await
                                    } else {
                                        super::embed::reload_file(hub, &root, &open_file).await
                                    };
                                    if let Err(why) = reload_res {
                                        super::embed::set_sync_state(
                                            hub,
                                            &root,
                                            json!({"state": "conflict", "reason": why, "conflicts": [{"rel": open_file}]}),
                                        ).await;
                                    }
                                }
                            }
                            vec![json!({"t":"reply","id":id,"ok":true,"result":r})]
                        }
                        Err(e) => {
                            super::embed::set_sync_state(hub, &root, json!({"state": "offline", "reason": e})).await;
                            vec![json!({"t":"reply","id":id,"ok":false,"error":e})]
                        }
                    }
                }
                "solidcraft.remote.push" => {
                    let label = p["copyLabel"].as_str().unwrap_or("");
                    match sync_push(hub, &link, &project_id, label).await {
                        Ok(r) => {
                            if r["conflict"] == true {
                                super::embed::set_sync_state(
                                    hub,
                                    &root,
                                    json!({"state": "conflict", "reason": r["reason"], "conflicts": r["conflicts"]}),
                                ).await;
                            } else if !label.is_empty() {
                                let mut meta = load_meta(&dir, &link, &project_id);
                                meta.conflicts.clear();
                                let _ = save_meta(&dir, &meta);
                                super::embed::set_sync_state(hub, &root, json!({"state": "synced"})).await;
                            } else {
                                super::embed::set_sync_state(hub, &root, json!({"state": "synced"})).await;
                            }
                            vec![json!({"t":"reply","id":id,"ok":true,"result":r})]
                        }
                        Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
                    }
                }
                "solidcraft.remote.status" => {
                    let meta = load_meta(&dir, &link, &project_id);
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{
                        "dir": root,
                        "synced": dir.is_dir(),
                        "tracked": meta.bases.len(),
                        "conflicts": meta.conflicts,
                    }})]
                }
                _ => vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})],
            }
        })
    }
}

pub fn start(hub: &Arc<Hub>) {
    hub.register_rpc(Arc::new(RemoteSolidCraftRpc));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn two_hubs_sync_pull_push_watch_conflict_and_dirty_agent_over_far_ws() {
        use crate::net::{
            farstore::FarStore,
            farsync::FarSync,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
            rpc::Router,
        };

        let owner = node_extra("sc-remote-owner", false, false, None).await;
        let viewer = node_extra("sc-remote-viewer", false, false, None).await;
        know(&owner, &viewer);
        know(&viewer, &owner);
        let link = link_by_code(&owner, &viewer).await;

        let proj = owner.home.join("proj");
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        // >300 KiB file to verify chunked farblob transfer bypasses the 256 KiB /far/rpc request cap.
        let big_step: Vec<u8> = (0..(320 * 1024 + 17)).map(|i| ((i * 13) % 251) as u8).collect();
        std::fs::write(proj.join("mech/case.sc"), b"sc-v1").unwrap();
        std::fs::write(proj.join("mech/big.step"), &big_step).unwrap();
        std::fs::write(proj.join("mech/other.sc"), b"other-v1").unwrap();
        owner
            .hub
            .commit(&json!({"$":"ProjectCreated","id":"p1","title":"Case","root":proj.to_string_lossy(),"at":1}))
            .await
            .unwrap();

        let s_owner = FarSync::new(FarStore::open(&owner.home).unwrap(), owner.p.clone());
        let s_viewer = FarSync::new(FarStore::open(&viewer.home).unwrap(), viewer.p.clone());
        viewer.hub.set_far_router(Arc::new(Router::with_copy(s_viewer.clone(), false)));
        peerws::start(&owner.hub, s_owner.clone());
        peerws::start(&viewer.hub, s_viewer.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let owner_url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let ho = owner.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = listener.accept().await else { break };
                let h = ho.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });
        let (hv, sv2, l2) = (viewer.hub.clone(), s_viewer.clone(), link.clone());
        let conn = tokio::spawn(async move { let _ = peerws::connect_outbound(hv, sv2, l2, owner_url).await; });

        for _ in 0..100 {
            if peerws::connected(&owner.home, &link) && peerws::connected(&viewer.home, &link) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(peerws::connected(&owner.home, &link) && peerws::connected(&viewer.home, &link));

        // 1. Initial pull (including >300 KiB STEP over farblob::download)
        let pulled = sync_pull(&viewer.hub, &link, "p1", PullMode::Merge).await.unwrap();
        assert_eq!(pulled["pulled"], 3, "{pulled}");
        let mirror = cache_dir(&viewer.home, &link, "p1");
        assert_eq!(std::fs::read(mirror.join("mech/big.step")).unwrap(), big_step);
        assert_eq!(std::fs::read(mirror.join("mech/case.sc")).unwrap(), b"sc-v1");

        // 2. Local edit >300 KiB -> sync_push via farblob::upload -> atomically lands on owner
        let big_sc_v2: Vec<u8> = (0..(310 * 1024 + 5)).map(|i| ((i * 7 + 3) % 251) as u8).collect();
        std::fs::write(mirror.join("mech/case.sc"), &big_sc_v2).unwrap();
        let pushed = sync_push(&viewer.hub, &link, "p1", "").await.unwrap();
        assert_eq!(pushed["pushed"], 1, "{pushed}");
        assert_eq!(std::fs::read(proj.join("mech/case.sc")).unwrap(), big_sc_v2);

        // 3. Remote edit on owner -> farwatch::changed over /far/ws -> PullMode::Merge fast-forwards
        // while preserving an unpushed local change on mech/other.sc.
        std::fs::write(mirror.join("mech/other.sc"), b"other-local-unpushed").unwrap();
        let sig0 = farwatch::changed(&viewer.hub, &link, "p1", "solidcraft", "").await.unwrap();
        let (hv3, l3, s0c) = (viewer.hub.clone(), link.clone(), sig0.clone());
        let watch_wait = tokio::spawn(async move { farwatch::changed(&hv3, &l3, "p1", "solidcraft", &s0c).await });
        tokio::time::sleep(Duration::from_millis(150)).await;
        std::fs::write(proj.join("mech/case.sc"), b"sc-v3-remote-agent").unwrap();
        let sig1 = tokio::time::timeout(Duration::from_secs(10), watch_wait).await.unwrap().unwrap().unwrap();
        assert_ne!(sig1, sig0);

        let merged = sync_pull(&viewer.hub, &link, "p1", PullMode::Merge).await.unwrap();
        assert_eq!(merged["updated"], json!(["mech/case.sc"]), "{merged}");
        assert_eq!(std::fs::read(mirror.join("mech/case.sc")).unwrap(), b"sc-v3-remote-agent");
        assert_eq!(std::fs::read(mirror.join("mech/other.sc")).unwrap(), b"other-local-unpushed");

        // Push the unpushed other.sc cleanly
        let pushed2 = sync_push(&viewer.hub, &link, "p1", "").await.unwrap();
        assert_eq!(pushed2["pushed"], 1, "{pushed2}");
        assert_eq!(std::fs::read(proj.join("mech/other.sc")).unwrap(), b"other-local-unpushed");

        // 4. Concurrent conflicting edit -> canonical untouched, local preserved -> copyLabel -> Discard reload
        std::fs::write(mirror.join("mech/case.sc"), b"sc-local-conflict").unwrap();
        std::fs::write(proj.join("mech/case.sc"), b"sc-remote-conflict").unwrap();
        let conf_push = sync_push(&viewer.hub, &link, "p1", "").await.unwrap();
        assert_eq!(conf_push["conflict"], true, "{conf_push}");
        assert_eq!(std::fs::read(proj.join("mech/case.sc")).unwrap(), b"sc-remote-conflict");
        assert_eq!(std::fs::read(mirror.join("mech/case.sc")).unwrap(), b"sc-local-conflict");

        let copy_push = sync_push(&viewer.hub, &link, "p1", "laptop-1").await.unwrap();
        assert_eq!(copy_push["pushed"], 1, "{copy_push}");
        assert_eq!(std::fs::read(proj.join("copies/laptop-1/mech/case.sc")).unwrap(), b"sc-local-conflict");
        assert_eq!(std::fs::read(proj.join("mech/case.sc")).unwrap(), b"sc-remote-conflict");

        let reloaded = sync_pull(&viewer.hub, &link, "p1", PullMode::Discard).await.unwrap();
        assert_eq!(reloaded["updated"], json!(["mech/case.sc"]), "{reloaded}");
        assert_eq!(std::fs::read(mirror.join("mech/case.sc")).unwrap(), b"sc-remote-conflict");

        // 5. Unsaved local in-memory edit on mirror conflicts instead of overwriting disk underneath SolidCraft
        let base_before = farblob::sha256_hex(b"sc-remote-conflict");
        std::fs::write(proj.join("mech/case.sc"), b"sc-remote-while-unsaved").unwrap();
        let unsaved_res = sync_pull_with_unsaved(
            &viewer.hub,
            &link,
            "p1",
            PullMode::Merge,
            &[mirror.join("mech/case.sc").to_string_lossy().into_owned()],
        )
        .await
        .unwrap();
        assert_eq!(unsaved_res["conflicts"].as_array().map(Vec::len), Some(1), "{unsaved_res}");
        assert_eq!(unsaved_res["conflicts"][0]["reason"], "unsaved local edit");
        assert_eq!(std::fs::read(mirror.join("mech/case.sc")).unwrap(), b"sc-remote-conflict");
        assert_eq!(load_meta(&mirror, &link, "p1").bases.get("mech/case.sc").map(String::as_str), Some(base_before.as_str()));

        // 6. Lock holder namespace isolation
        let lk = serve(&owner.hub, &link, "solidcraft.lock", &json!({"project":"p1","holder":"pid:agent-1"})).await;
        assert_eq!(lk["ok"], true, "{lk}");
        assert!(lk["result"]["holder"].as_str().unwrap().starts_with(&format!("pid:remote-{link}-")));

        conn.abort();
        srv.abort();
    }

    /// Two linked hubs, project p1 (`files` in mech/) on the first, pulled once: (keep, the viewer's hub, link, the owner's mech/, the mirror's).
    async fn pulled(tag: &str, files: &[&str]) -> (impl Sized, Arc<Hub>, String, PathBuf, PathBuf) {
        use crate::net::{farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra}, peerws, rpc::Router};
        let (owner, viewer) = (node_extra(&format!("{tag}-o"), false, false, None).await, node_extra(&format!("{tag}-v"), false, false, None).await);
        know(&owner, &viewer); know(&viewer, &owner);
        let link = link_by_code(&owner, &viewer).await;
        let mech = owner.home.join("proj/mech"); std::fs::create_dir_all(&mech).unwrap();
        for f in files { std::fs::write(mech.join(f), b"v1").unwrap() }
        owner.hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"Case","root":owner.home.join("proj").to_string_lossy(),"at":1})).await.unwrap();
        let so = FarSync::new(FarStore::open(&owner.home).unwrap(), owner.p.clone()); let sv = FarSync::new(FarStore::open(&viewer.home).unwrap(), viewer.p.clone());
        viewer.hub.set_far_router(Arc::new(Router::with_copy(sv.clone(), false)));
        peerws::start(&owner.hub, so.clone()); peerws::start(&viewer.hub, sv.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let ho = owner.hub.clone();
        tokio::spawn(async move { while let Ok((s, _)) = l.accept().await { let h = ho.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } });
        let (hv, sv2, l2) = (viewer.hub.clone(), sv.clone(), link.clone());
        tokio::spawn(async move { let _ = peerws::connect_outbound(hv, sv2, l2, url).await; });
        for _ in 0..250 { if peerws::connected(&owner.home, &link) && peerws::connected(&viewer.home, &link) { break } tokio::time::sleep(Duration::from_millis(40)).await }
        let first = sync_pull(&viewer.hub, &link, "p1", PullMode::Merge).await.unwrap(); assert_eq!(first["pulled"], files.len(), "{first}");
        let (hub, mirror) = (viewer.hub.clone(), cache_dir(&viewer.home, &link, "p1").join("mech"));
        ((owner, viewer, so, sv), hub, link, mech, mirror)
    }
    /// A SolidCraft window on the mirror whose `document.list` is what `answer` says (its documents, or None for an error); counts the questions.
    async fn window(root: &Path, answer: impl Fn(usize) -> Option<Value> + Send + Sync + 'static) -> Arc<std::sync::atomic::AtomicUsize> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0)); let n = asked.clone();
        tokio::spawn(async move { while let Ok((mut s, _)) = l.accept().await {
            let mut line = String::new(); if BufReader::new(&mut s).read_line(&mut line).await.unwrap_or(0) == 0 { continue }
            let id = serde_json::from_str::<Value>(line.trim()).unwrap_or_default()["id"].clone();
            let res = match answer(n.fetch_add(1, std::sync::atomic::Ordering::SeqCst)) {
                Some(docs) => json!({"ok": true, "id": id, "result": {"documents": docs}}), None => json!({"ok": false, "id": id, "error": "busy"}) };
            let _ = s.write_all(format!("{res}\n").as_bytes()).await;
        } });
        super::super::embed::set_control_for_test(&root.to_string_lossy(), port, "tok", &root.join("mech/a.sc").to_string_lossy());
        asked
    }

    /// The owner changed three designs and removed a fourth; when the bytes are here the person has begun an edit in one, saved another, and opened the
    /// removed one. Theirs stay, each a conflict on its old base. One question is asked for all, and a SolidCraft that cannot answer keeps every file.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_edit_begun_or_saved_while_the_pull_runs_is_not_replaced() {
        let (_keep, hub, link, own, here) = pulled("sc-mid", &["a.sc", "b.sc", "c.sc", "gone.sc"]).await;
        let root = here.parent().unwrap().to_path_buf(); let all = |d: &Path| ["a.sc", "b.sc", "c.sc", "gone.sc"].map(|f| std::fs::read_to_string(d.join(f)).unwrap_or_default());
        for f in ["a.sc", "b.sc", "c.sc"] { std::fs::write(own.join(f), b"owner v2").unwrap() }
        std::fs::remove_file(own.join("gone.sc")).unwrap();
        let bases = load_meta(&root, &link, "p1").bases;
        let h = here.clone();
        let asked = window(&root, move |n| (n > 0).then(|| {
            std::fs::write(h.join("b.sc"), b"saved in the pull").unwrap();
            json!([{"document_id": "1", "path": h.join("a.sc"), "active": true, "dirty": true}, {"document_id": "2", "path": h.join("gone.sc"), "active": false, "dirty": true}])
        })).await;
        let why = sync_pull(&hub, &link, "p1", PullMode::Merge).await.unwrap_err();
        assert!(why.contains("could not verify unsaved edits"), "{why}");
        assert_eq!((all(&here), load_meta(&root, &link, "p1").bases), (["v1"; 4].map(String::from), bases.clone()), "no answer: every file stays");
        let v = sync_pull(&hub, &link, "p1", PullMode::Merge).await.unwrap();
        assert_eq!(all(&here), ["v1", "saved in the pull", "owner v2", "v1"].map(String::from), "{v}");
        let mut c: Vec<(String, String)> = v["conflicts"].as_array().unwrap().iter().map(|c| (c["rel"].as_str().unwrap().into(), c["reason"].as_str().unwrap_or("").into())).collect(); c.sort();
        assert_eq!(c, [("mech/a.sc", "unsaved local edit"), ("mech/b.sc", ""), ("mech/gone.sc", "unsaved local edit")].map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!((v["updated"].clone(), v["removed"].clone()), (json!(["mech/c.sc"]), json!([])));
        let after = load_meta(&root, &link, "p1"); for f in ["mech/a.sc", "mech/b.sc", "mech/gone.sc"] { assert_eq!(after.bases.get(f), bases.get(f), "{f}: its base stays") }
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2, "one question a pull");
        let v = sync_pull(&hub, &link, "p1", PullMode::Discard).await.unwrap();
        assert_eq!((all(&here), v["conflicts"].clone()), (["owner v2", "owner v2", "owner v2", ""].map(String::from), json!([])), "Reload still takes the owner's");
        super::super::embed::set_live_for_test(&root.to_string_lossy(), false);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pull_killed_at_any_step_makes_no_conflict_and_sends_nothing_back() {
        let (_keep, hub, link, own, here) = pulled("sc-kill", &["x.sc"]).await;
        crate::files::syncsafe::tests::a_killed_pull(own.parent().unwrap(), here.parent().unwrap(), "sc", || sync_pull(&hub, &link, "p1", PullMode::Merge), || sync_push(&hub, &link, "p1", "")).await;
    }

    /// The folder flushes of a pull are counted by folder, not by file, and come before its record; a pull whose flush fails leaves the record as it was, says
    /// so, and the next one ends without a conflict.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pull_flushes_each_folder_once_before_its_record() {
        use crate::files::syncsafe::tests::{flushed, BAD};
        let (_keep, hub, link, own, here) = pulled("sc-flush", &["a.sc"]).await; let root = here.parent().unwrap();
        let pull = || sync_pull(&hub, &link, "p1", PullMode::Merge);
        assert_eq!(flushed(root), ["", "", "", "mech"], "the first pull made the folder");
        for i in 0..20 { std::fs::write(own.join(format!("f{i}.sc")), format!("{i}")).unwrap() }
        let v = pull().await.unwrap(); assert_eq!((v["pulled"].as_u64(), flushed(root)), (Some(20), ["", "", "mech"].map(String::from).to_vec()), "{v}");
        // what a killed pull left: the files are here, the record knows nothing of them
        std::fs::remove_file(root.join(META_FILE)).unwrap(); let v = pull().await.unwrap();
        assert_eq!((v["pulled"].as_u64(), v["conflicts"].clone(), flushed(root)), (Some(0), json!([]), ["", "", "mech"].map(String::from).to_vec()), "{v}");
        let before = load_meta(root, &link, "p1").bases; BAD.lock().unwrap().push(here.clone()); std::fs::write(own.join("a.sc"), b"v2").unwrap();
        let asked = window(root, |_| Some(json!([]))).await; let n = || asked.load(std::sync::atomic::Ordering::SeqCst); // (its open design is mech/a.sc)
        let why = pull().await.unwrap_err(); assert!(why.contains("could not flush"), "{why}");
        for _ in 0..200 { if n() > 1 { break } tokio::time::sleep(Duration::from_millis(20)).await }
        assert!(n() > 1, "one question before the files are replaced, and then the open design is read again"); super::super::embed::set_live_for_test(&root.to_string_lossy(), false);
        assert_eq!(load_meta(root, &link, "p1").bases, before, "the record stays");
        BAD.lock().unwrap().retain(|d| *d != here); let v = pull().await.unwrap();
        assert_eq!((v["conflicts"].clone(), std::fs::read(here.join("a.sc")).unwrap()), (json!([]), b"v2".to_vec()), "{v}");
        assert_ne!(load_meta(root, &link, "p1").bases, before);
    }

    /// A rename on the owner in upper/lower case only, both ways, leaves one file with the owner's bytes; with the old name open and unsaved the old file
    /// stays as it is. It says something only on a disk that ignores case (macOS, Windows): there the new name finds the old file.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rename_in_case_only_leaves_one_file() {
        let (_keep, hub, link, own, here) = pulled("sc-case", &["case.sc"]).await;
        let files = || { let mut v: Vec<(String, String)> = std::fs::read_dir(&here).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path()).unwrap())).collect(); v.sort(); v };
        let (low, up) = ("case.sc", "Case.sc");
        for (from, to, bytes) in [(low, up, None), (up, low, None), (low, up, Some("owner v2")), (up, low, Some("owner v3"))] {
            std::fs::rename(own.join(from), own.join(to)).unwrap();
            if let Some(b) = bytes { std::fs::write(own.join(to), b).unwrap() }
            let v = sync_pull(&hub, &link, "p1", PullMode::Merge).await.unwrap();
            assert_eq!((v["conflicts"].clone(), files()), (json!([]), vec![(to.to_string(), std::fs::read_to_string(own.join(to)).unwrap())]), "{from} to {to}: {v}");
        }
        std::fs::rename(own.join(low), own.join(up)).unwrap(); std::fs::write(own.join(up), b"owner v4").unwrap();
        let root = here.parent().unwrap().to_path_buf(); let doc = here.join(low);
        window(&root, move |_| Some(json!([{"document_id": "1", "path": doc, "active": true, "dirty": true}]))).await;
        let v = sync_pull(&hub, &link, "p1", PullMode::Merge).await.unwrap();
        assert!(files().contains(&(low.to_string(), "owner v3".to_string())), "open with unsaved edits, its file stays: {v}");
        assert!(v["conflicts"].as_array().unwrap().iter().any(|c| c["rel"] == "mech/case.sc"), "{v}");
        super::super::embed::set_live_for_test(&root.to_string_lossy(), false);
        let v = sync_pull(&hub, &link, "p1", PullMode::Merge).await.unwrap();
        assert_eq!((v["conflicts"].clone(), files()), (json!([]), vec![(up.to_string(), "owner v4".to_string())]), "closed without saving: {v}");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn push_refuses_when_owner_session_has_unsaved_agent_edit() {
        use crate::agents::solidcad::session::{Seam, Session};
        use std::os::unix::fs::PermissionsExt;

        let dir = crate::plat::tmp::dir("sc-dirty-push");
        let (proj, state, shome) = (dir.join("proj"), dir.join("state"), dir.join("shome"));
        for d in [&proj.join("mech"), &state, &shome] {
            std::fs::create_dir_all(d).unwrap();
        }
        let sc = proj.join("mech/part.sc");
        std::fs::write(&sc, b"v1").unwrap();
        let base_sha = farblob::sha256_hex(b"v1");

        let cli = dir.join("solidcraft-cli");
        let script = r#"#!/bin/sh
S="__STATE__"
ok() { printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$1" "$2"; }
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  [ -z "$id" ] && continue
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"instructions":"s","capabilities":{"tools":{}}}}\n' "$id"; continue;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[]}}\n' "$id"; continue;;
  esac
  name=$(printf '%s' "$line" | sed -n 's/.*"name":"\([a-z_]*\)".*/\1/p')
  path=$(printf '%s' "$line" | sed -n 's/.*"path":"\([^"]*\)".*/\1/p')
  case "$name" in
    open) printf '%s' "$path" > "$S/path"; rm -f "$S/dirty"; ok "$id" "{}";;
    inspect_design)
      p=null; [ -s "$S/path" ] && p="\\\"$(cat "$S/path")\\\""
      d=false; [ -f "$S/dirty" ] && d=true
      ok "$id" "{\\\"path\\\":$p,\\\"dirty\\\":$d}";;
    *) ok "$id" "{}";;
  esac
done
"#;
        std::fs::write(&cli, script.replace("__STATE__", &state.to_string_lossy())).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();

        let seam = Seam { cli: Box::new(move || Some(cli.clone())), control: Box::new(|_| None) };
        let sess = Session::new(proj.clone(), shome);
        let (ok, _) = sess.call(&seam, "open", &json!({"path": "mech/part.sc"}), &|_| Box::pin(async { Ok(()) })).await;
        assert!(ok);
        std::fs::write(state.join("dirty"), "").unwrap();

        let hub = Hub::start(
            crate::hub::Cfg {
                home: dir.to_path_buf(),
                version: "0.16.4".into(),
                commit: "test".into(),
                listen: "127.0.0.1:0".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        )
        .await
        .unwrap();

        let v2 = b"v2-remote-push";
        let payload = json!({
            "project": "p1",
            "files": [{
                "rel": "mech/part.sc",
                "baseSha256": base_sha,
                "sha256": farblob::sha256_hex(v2),
                "data": base64::engine::general_purpose::STANDARD.encode(v2),
            }]
        });
        let guard = sess.lock_external().await;
        let rep = serve_push_with_guard(&hub, "l1", &proj, &payload, Some(guard)).await;
        assert_eq!(rep["ok"], false, "{rep}");
        assert_eq!(rep["error"], "conflict", "{rep}");
        assert_eq!(rep["reason"], "unsaved agent edit", "{rep}");
        assert_eq!(std::fs::read(&sc).unwrap(), b"v1", "disk left untouched while agent has unsaved edit");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn push_refuses_fail_closed_when_inspect_design_errors() {
        use crate::agents::solidcad::session::{Seam, Session};
        use std::os::unix::fs::PermissionsExt;

        let dir = crate::plat::tmp::dir("sc-busy-push");
        let (proj, state, shome) = (dir.join("proj"), dir.join("state"), dir.join("shome"));
        for d in [&proj.join("mech"), &state, &shome] {
            std::fs::create_dir_all(d).unwrap();
        }
        let sc = proj.join("mech/part.sc");
        std::fs::write(&sc, b"v1").unwrap();
        let base_sha = farblob::sha256_hex(b"v1");

        let cli = dir.join("solidcraft-cli");
        let script = r#"#!/bin/sh
S="__STATE__"
ok() { printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$1" "$2"; }
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  [ -z "$id" ] && continue
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"instructions":"s","capabilities":{"tools":{}}}}\n' "$id"; continue;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[]}}\n' "$id"; continue;;
  esac
  name=$(printf '%s' "$line" | sed -n 's/.*"name":"\([a-z_]*\)".*/\1/p')
  path=$(printf '%s' "$line" | sed -n 's/.*"path":"\([^"]*\)".*/\1/p')
  case "$name" in
    open) printf '%s' "$path" >> "$S/opens"; printf '\n' >> "$S/opens"; ok "$id" "{}";;
    inspect_design) printf '{"jsonrpc":"2.0","id":%s,"result":{"isError":true,"content":[{"type":"text","text":"busy"}]}}\n' "$id";;
    *) ok "$id" "{}";;
  esac
done
"#;
        std::fs::write(&cli, script.replace("__STATE__", &state.to_string_lossy())).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();

        let seam = Seam { cli: Box::new(move || Some(cli.clone())), control: Box::new(|_| None) };
        let sess = Session::new(proj.clone(), shome);
        let (ok, _) = sess.call(&seam, "open", &json!({"path": "mech/part.sc"}), &|_| Box::pin(async { Ok(()) })).await;
        assert!(ok);

        let hub = Hub::start(
            crate::hub::Cfg {
                home: dir.to_path_buf(),
                version: "0.16.4".into(),
                commit: "test".into(),
                listen: "127.0.0.1:0".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        )
        .await
        .unwrap();

        let v2 = b"v2-remote-push";
        let payload = json!({
            "project": "p1",
            "files": [{
                "rel": "mech/part.sc",
                "baseSha256": base_sha,
                "sha256": farblob::sha256_hex(v2),
                "data": base64::engine::general_purpose::STANDARD.encode(v2),
            }]
        });
        let guard = sess.lock_external().await;
        let rep = serve_push_with_guard(&hub, "l1", &proj, &payload, Some(guard)).await;
        assert_eq!(rep["ok"], false, "{rep}");
        assert_eq!(rep["error"], "conflict", "{rep}");
        assert_eq!(rep["reason"], "agent session busy", "{rep}");
        assert!(!rep["conflict"].as_array().unwrap().is_empty(), "{rep}");
        assert_eq!(std::fs::read(&sc).unwrap(), b"v1", "disk left untouched when inspect_design errors");

        // reload_written also fails closed without reopening or killing the live session
        let guard2 = sess.lock_external().await;
        guard2.reload_written(&[sc.clone()]).await;
        assert_eq!(std::fs::read_to_string(state.join("opens")).unwrap().lines().count(), 1);
        assert_eq!(sess.status(&seam).await["running"], true);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn owner_push_guards_embedded_dirty_busy_and_reloads_or_surfaces_conflict() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let base = crate::plat::tmp::short_dir("sc-owng");
        let (home, proj) = (base.join("home"), base.join("proj"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        let sc_path = proj.join("mech/case.sc");
        std::fs::write(&sc_path, b"v1").unwrap();
        let v1_sha = farblob::sha256_hex(b"v1");
        let v2_bytes = b"v2-from-remote";
        let v2_sha = farblob::sha256_hex(v2_bytes);
        let v3_bytes = b"v3-from-remote";
        let v3_sha = farblob::sha256_hex(v3_bytes);

        let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();

        // Mode: 0 = busy (error), 1 = dirty, 2 = clean + reload ok, 3 = clean + revert fails
        let mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let mode_c = mode.clone();
        let cmds = Arc::new(Mutex::new(Vec::<String>::new()));
        let cmds_c = cmds.clone();
        let sc_str = sc_path.to_string_lossy().into_owned();
        let sc_str_c = sc_str.clone();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let (mode_c, cmds_c, sc_str_c) = (mode_c.clone(), cmds_c.clone(), sc_str_c.clone());
                tokio::spawn(async move {
                    let mut r = BufReader::new(&mut s);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                    let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let m = mode_c.load(std::sync::atomic::Ordering::SeqCst);
                    let method = v["method"].as_str().unwrap_or("");
                    if method == "ui.camera" {
                        cmds_c.lock().unwrap().push("ui.camera".into());
                        let res = json!({"ok": true, "id": v["id"], "result": {"camera": {"target": [0.0, 0.0, 0.0], "yaw": 0.5, "pitch": 0.4, "distance": 150.0, "up": "z"}}});
                        let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                        return;
                    }
                    let cmd = v["params"]["command"].as_str().unwrap_or("").to_string();
                    cmds_c.lock().unwrap().push(cmd.clone());
                    let res = match cmd.as_str() {
                        "document.list" => if m == 0 {
                            json!({"ok": false, "id": v["id"], "error": "control channel busy"})
                        } else {
                            json!({"ok": true, "id": v["id"], "result": {"documents": [
                                {"document_id": "d1", "path": sc_str_c, "active": true, "dirty": m == 1}
                            ]}})
                        },
                        "file.revert_saved" => if m == 3 {
                            json!({"ok": false, "id": v["id"], "error": "dirty race during revert"})
                        } else {
                            json!({"ok": true, "id": v["id"], "result": {"document_id": "d1", "active": true}})
                        },
                        _ => json!({"ok": true, "id": v["id"], "result": {"ok": true}}),
                    };
                    let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                });
            }
        });

        let root_str = proj.to_string_lossy().into_owned();
        super::super::embed::set_control_for_test(&root_str, port, "tok", &sc_str);

        let push_payload = |base_sha: &str, bytes: &[u8], sha: &str| {
            json!({"files": [{"rel": "mech/case.sc", "baseSha256": base_sha, "sha256": sha, "data": base64::engine::general_purpose::STANDARD.encode(bytes)}]})
        };

        // 1. Embedded editor busy -> fail closed ("embedded editor busy")
        mode.store(0, std::sync::atomic::Ordering::SeqCst);
        let r0 = serve_push_with_guard(&hub, "link1", &proj, &push_payload(&v1_sha, v2_bytes, &v2_sha), None).await;
        assert_eq!(r0["ok"], false, "{r0}");
        assert_eq!(r0["reason"], "embedded editor busy", "{r0}");
        assert_eq!(std::fs::read(&sc_path).unwrap(), b"v1");

        // 2. Embedded editor dirty -> refused ("unsaved local edit")
        mode.store(1, std::sync::atomic::Ordering::SeqCst);
        let r1 = serve_push_with_guard(&hub, "link1", &proj, &push_payload(&v1_sha, v2_bytes, &v2_sha), None).await;
        assert_eq!(r1["ok"], false, "{r1}");
        assert_eq!(r1["reason"], "unsaved local edit", "{r1}");
        assert_eq!(std::fs::read(&sc_path).unwrap(), b"v1");

        // 3. Embedded editor clean -> writes atomically and reloads with camera preservation
        mode.store(2, std::sync::atomic::Ordering::SeqCst);
        cmds.lock().unwrap().clear();
        let r2 = serve_push_with_guard(&hub, "link1", &proj, &push_payload(&v1_sha, v2_bytes, &v2_sha), None).await;
        assert_eq!(r2["ok"], true, "{r2}");
        assert_eq!(std::fs::read(&sc_path).unwrap(), v2_bytes);
        let log2 = cmds.lock().unwrap().clone();
        assert!(log2.contains(&"ui.camera".to_string()) && log2.contains(&"file.revert_saved".to_string()) && log2.contains(&"view.apply".to_string()), "{log2:?}");
        assert!(super::super::embed::coedit_state_for_test(&root_str).is_null());

        // 4. Post-push reload failure -> surfaced as coedit conflict state instead of swallowed
        mode.store(3, std::sync::atomic::Ordering::SeqCst);
        let r3 = serve_push_with_guard(&hub, "link1", &proj, &push_payload(&v2_sha, v3_bytes, &v3_sha), None).await;
        assert_eq!(r3["ok"], true, "{r3}");
        let ce = super::super::embed::coedit_state_for_test(&root_str);
        assert_eq!(ce["state"], "conflict", "reload error must surface coedit conflict: {ce}");
        assert!(ce["reason"].as_str().unwrap_or("").contains("dirty race during revert"), "{ce}");

        super::super::embed::set_live_for_test(&root_str, false);
        srv.abort();
    }
}
