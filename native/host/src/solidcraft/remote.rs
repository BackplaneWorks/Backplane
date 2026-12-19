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
            conflicts: Vec::new(),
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

/// Like `sync_pull`, but treats any path in `unsaved` as having unsaved local in-memory edits:
/// in `PullMode::Merge`, a remote update to such a file records a Conflict instead of rewriting disk underneath SolidCraft.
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

    let mut all_rels: BTreeSet<String> = BTreeSet::new();
    all_rels.extend(meta.bases.keys().cloned());
    all_rels.extend(local_map.keys().cloned());
    all_rels.extend(remote_map.keys().cloned());

    let mut pulled = 0usize;
    let mut unchanged = 0usize;
    let mut updated = Vec::<String>::new();
    let mut removed = Vec::<String>::new();
    let mut conflicts = Vec::<ConflictEntry>::new();
    let mut to_download = Vec::<ManifestEntry>::new();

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
                    to_download.push(entry.clone());
                } else {
                    let _ = std::fs::remove_file(dir.join(&rel));
                    meta.bases.remove(&rel);
                    removed.push(rel);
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

    if !to_download.is_empty() {
        let sem = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_BLOBS));
        let mut set = tokio::task::JoinSet::new();
        for entry in to_download {
            let permit = sem.clone();
            let hub_c = hub.clone();
            let link_c = link.to_string();
            let proj_c = project_id.to_string();
            let dir_c = dir.clone();
            set.spawn(async move {
                let _p = permit.acquire_owned().await.map_err(|_| "download semaphore closed".to_string())?;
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
                let dest = dir_c.join(&entry.rel);
                tokio::task::spawn_blocking(move || syncsafe::write_atomic(&dest, &bytes))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                Ok::<(String, String), String>((entry.rel, entry.sha256))
            });
        }
        while let Some(res) = set.join_next().await {
            match res {
                Ok(Ok((rel, sha))) => {
                    meta.bases.insert(rel.clone(), sha);
                    pulled += 1;
                    updated.push(rel);
                }
                Ok(Err(e)) => {
                    set.abort_all();
                    let _ = save_meta(&dir, &meta);
                    return Err(e);
                }
                Err(e) => {
                    set.abort_all();
                    let _ = save_meta(&dir, &meta);
                    return Err(format!("download task failed: {e}"));
                }
            }
        }
        updated.sort();
    }

    meta.conflicts = conflicts.clone();
    save_meta(&dir, &meta).map_err(|e| e.to_string())?;
    Ok(json!({
        "dir": dir.to_string_lossy(),
        "pulled": pulled,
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

    #[test]
    fn syncable_matches_solidcraft_cad_and_sidecars_and_rejects_temp_or_kicad() {
        for ok in ["mech/case.sc", "part.solidcraft", "assy/lid.STEP", "mesh.glb", "mech/case.fab.json", ".backplane.json"] {
            assert!(is_syncable(ok), "{ok}");
        }
        for no in [
            "../x.sc",
            "/abs/x.sc",
            "board.kicad_pcb",
            "mech/.case.sc.bp-tmp-1-0",
            "mech/case.sc.tmp",
            ".git/case.sc",
            "copies/c1/case.sc",
            "notes.txt",
        ] {
            assert!(!is_syncable(no), "{no}");
        }
    }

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
    async fn start_mirror_pushes_leftover_local_save_and_flushes_save_on_stop() {
        use crate::net::{farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra}, peerws, rpc::Router};

        let owner = node_extra("sc-fl-owner", false, false, None).await;
        let viewer = node_extra("sc-fl-viewer", false, false, None).await;
        know(&owner, &viewer);
        know(&viewer, &owner);
        let link = link_by_code(&owner, &viewer).await;

        let proj = owner.home.join("proj");
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        std::fs::write(proj.join("mech/case.sc"), b"v1").unwrap();
        owner.hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"Case","root":proj.to_string_lossy(),"at":1})).await.unwrap();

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
            if peerws::connected(&owner.home, &link) && peerws::connected(&viewer.home, &link) { break }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(peerws::connected(&owner.home, &link));

        let pulled = sync_pull(&viewer.hub, &link, "p1", PullMode::Discard).await.unwrap();
        assert_eq!(pulled["pulled"], 1);
        let mirror = cache_dir(&viewer.home, &link, "p1");
        let mirror_str = mirror.to_string_lossy().into_owned();

        // 1. Leftover local change written before start_mirror must be pushed without needing another edit
        std::fs::write(mirror.join("mech/case.sc"), b"leftover-before-start").unwrap();
        super::super::embed::set_live_for_test(&mirror_str, true);
        start_mirror(viewer.hub.clone(), link.clone(), "p1".into(), mirror_str.clone());

        let mut synced_leftover = false;
        for _ in 0..80 {
            if std::fs::read(proj.join("mech/case.sc")).ok().as_deref() == Some(b"leftover-before-start".as_slice()) {
                synced_leftover = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        assert!(synced_leftover, "leftover local save never pushed to owner");

        // 2. Save written immediately before session stops (<0.8s settle window) must still flush on stop
        std::fs::write(mirror.join("mech/case.sc"), b"saved-right-before-close").unwrap();
        super::super::embed::set_live_for_test(&mirror_str, false);

        let mut synced_close = false;
        for _ in 0..80 {
            if std::fs::read(proj.join("mech/case.sc")).ok().as_deref() == Some(b"saved-right-before-close".as_slice()) {
                synced_close = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        assert!(synced_close, "save before session stop was not flushed");

        conn.abort();
        srv.abort();
    }

    #[test]
    fn manifest_sha_cache_hits_on_unchanged_and_invalidates_on_edit() {
        let dir = crate::plat::tmp::dir("sc-sha-cache");
        let f = dir.join("part.step");
        std::fs::write(&f, b"STEP-v1").unwrap();
        let m1 = build_manifest(&dir);
        let m2 = build_manifest(&dir);
        assert_eq!(m1.len(), 1);
        assert_eq!(m1[0].sha256, m2[0].sha256);
        // Modify content (different size -> immediate stamp change)
        std::fs::write(&f, b"STEP-v2-edited").unwrap();
        let m3 = build_manifest(&dir);
        assert_ne!(m1[0].sha256, m3[0].sha256, "edited file must invalidate SHA cache immediately");
        assert_eq!(m3[0].sha256, farblob::sha256_hex(b"STEP-v2-edited"));
    }

    #[tokio::test]
    #[ignore]
    async fn bench_solidcraft_host_hillclimb() {
        let tag = std::env::var("SC_BENCH_TAG").unwrap_or_else(|_| "before".into());
        let p50_p95 = |mut v: Vec<f64>| -> (f64, f64) {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let p50 = v[v.len() / 2];
            let p95 = v[(v.len() * 95 / 100).min(v.len() - 1)];
            (p50, p95)
        };

        // 1. build_manifest on a disposable project with 20 CAD files (2 MB each = 40 MB)
        let dir = crate::plat::tmp::dir("sc-bench-manifest");
        let mech = dir.join("mech");
        std::fs::create_dir_all(&mech).unwrap();
        let payload = vec![0x5Au8; 2 << 20];
        for i in 0..20 {
            let mut buf = payload.clone();
            buf[0] = i as u8;
            std::fs::write(mech.join(format!("part-{i:02}.step")), &buf).unwrap();
        }
        // Cold manifest
        let t0 = std::time::Instant::now();
        let m0 = build_manifest(&dir);
        let manifest_cold_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(m0.len(), 20);
        // Warm manifest (10 runs)
        let mut manifest_warm = Vec::new();
        for _ in 0..10 {
            let t = std::time::Instant::now();
            let m = build_manifest(&dir);
            assert_eq!(m.len(), 20);
            manifest_warm.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let (mw50, mw95) = p50_p95(manifest_warm);

        // 2. solidread warm reopen on real GLB fixture (test/files/fixtures/mesh/wrap.glb)
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let glb_fixture = repo_root.join("test/files/fixtures/mesh/wrap.glb");
        let glb_str = glb_fixture.to_string_lossy().into_owned();
        let mut solidread_warm = Vec::new();
        let infos = dir.join("infos.txt");
        let infos_str = infos.to_string_lossy().into_owned();
        // Prime once
        let g0 = crate::files::kicad::solidread::read(2, &glb_str, "", &[], &infos_str);
        assert_eq!(g0.code, 0);
        for _ in 0..15 {
            let t = std::time::Instant::now();
            let g = crate::files::kicad::solidread::read(2, &glb_str, "", &[], &infos_str);
            assert_eq!(g.code, 0);
            assert!(g.plot.is_some());
            solidread_warm.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let (sr50, sr95) = p50_p95(solidread_warm);

        // 3. Multi-file remote sync_pull over loopback /far/ws (12 x 256 KB STEP files = 3 MB)
        use crate::net::{farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra}, peerws, rpc::Router};
        let owner = node_extra("sc-bench-owner", false, false, None).await;
        let viewer = node_extra("sc-bench-viewer", false, false, None).await;
        know(&owner, &viewer);
        know(&viewer, &owner);
        let link = link_by_code(&owner, &viewer).await;
        let proj = owner.home.join("proj");
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        for i in 0..12 {
            let mut buf = vec![0x33u8; 256 << 10];
            buf[0] = i as u8;
            std::fs::write(proj.join(format!("mech/block-{i:02}.step")), &buf).unwrap();
        }
        owner.hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":proj.to_string_lossy(),"at":1})).await.unwrap();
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
            if peerws::connected(&owner.home, &link) && peerws::connected(&viewer.home, &link) { break }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(peerws::connected(&owner.home, &link));

        let mut pull_ms = Vec::new();
        for _ in 0..5 {
            let mirror = cache_dir(&viewer.home, &link, "p1");
            let _ = std::fs::remove_dir_all(&mirror);
            let t = std::time::Instant::now();
            let res = sync_pull(&viewer.hub, &link, "p1", PullMode::Discard).await.unwrap();
            assert_eq!(res["pulled"], 12);
            pull_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let (p50, p95) = p50_p95(pull_ms);
        conn.abort();
        srv.abort();

        // 4. solidcraft::render::views (4 views on bracket.step with real solidcraft-cli if installed)
        let cli_path = PathBuf::from(std::env::var("HOME").unwrap_or_default())
            .join(format!(".backplane-gpui-fresh/home/solidcraft/{}/bin/solidcraft-cli", super::super::runtime::VERSION));
        let mut views_ms = 0.0;
        if cli_path.is_file() {
            let step_fixture = repo_root.join("test/files/fixtures/mesh/bracket.step");
            let vdir = dir.join("views");
            std::fs::create_dir_all(&vdir).unwrap();
            let vs: Vec<String> = ["iso", "front", "top", "right"].iter().map(|s| s.to_string()).collect();
            let t = std::time::Instant::now();
            let got = super::super::render::views(&cli_path, &step_fixture, &vdir, "bracket", &vs, 640, 480).await.unwrap();
            assert_eq!(got.len(), 4);
            views_ms = t.elapsed().as_secs_f64() * 1000.0;
        }

        eprintln!(
            "SOLIDCRAFT_HOST_BENCH[{tag}] manifest_cold={manifest_cold_ms:.2}ms manifest_warm_p50={mw50:.2}ms manifest_warm_p95={mw95:.2}ms | solidread_warm_p50={sr50:.3}ms solidread_warm_p95={sr95:.3}ms | far_pull_12x256k_p50={p50:.2}ms far_pull_p95={p95:.2}ms | render_4views={views_ms:.1}ms"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn bench_solidcraft_e2e_sc() {
        use crate::agents::solidcad::session::{Seam, Session};
        use crate::net::{farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra}, peerws, rpc::Router};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let out_dir = PathBuf::from(std::env::var("SC_E2E_OUT").unwrap_or_else(|_| crate::plat::tmp::dir("sc-e2e").to_string_lossy().into_owned()));
        std::fs::create_dir_all(&out_dir).unwrap();
        let cli_path = PathBuf::from(std::env::var("HOME").unwrap_or_default())
            .join(format!(".backplane-gpui-fresh/home/solidcraft/{}/bin/solidcraft-cli", super::super::runtime::VERSION));
        assert!(cli_path.is_file(), "solidcraft-cli {} not found at {}", super::super::runtime::VERSION, cli_path.display());

        let work = crate::plat::tmp::dir("sc-e2e-work");
        let sc_env = super::super::embed::data_env(&work);
        super::super::embed::seed_settings(&work).unwrap();

        // Build disposable A.sc (40x30x20 box) and B.sc (R18x45 cylinder) via real solidcraft-cli
        let local_proj = work.join("local_proj");
        std::fs::create_dir_all(local_proj.join("mech")).unwrap();
        let a_sc = local_proj.join("mech/A.sc");
        let b_sc = local_proj.join("mech/B.sc");
        let make_sc = |script: &str, dest: &Path| {
            let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, &cli_path);
            c.args(["run", "-", "--save"]).arg(dest)
                .envs(sc_env.clone())
                .env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY")
                .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
            let mut ch = c.spawn().unwrap();
            std::io::Write::write_all(ch.stdin.as_mut().unwrap(), script.as_bytes()).unwrap();
            drop(ch.stdin.take());
            let o = ch.wait_with_output().unwrap();
            assert!(o.status.success(), "make_sc failed: {}", String::from_utf8_lossy(&o.stderr));
        };
        make_sc("{\"commands\":[{\"command\":\"solid.box\",\"params\":{\"length\":40,\"width\":30,\"height\":20}}]}\n", &a_sc);
        make_sc("{\"commands\":[{\"command\":\"solid.cylinder\",\"params\":{\"radius\":18,\"height\":45}}]}\n", &b_sc);
        let a_orig_bytes = std::fs::read(&a_sc).unwrap();

        // 1. LOCAL E2E: solidcad::Session::call on disposable A.sc -> edit (tall cylinder) -> B.sc -> A.sc -> checkpoint restore (undo)
        let cli_c = cli_path.clone();
        let seam = Seam { cli: Box::new(move || Some(cli_c.clone())), control: Box::new(|_| None) };
        let mut sess = Session::new(local_proj.clone(), work.join("ckpts"));
        sess.env = sc_env.clone();
        let allow_guard: Box<crate::agents::solidcad::session::Guard> = Box::new(|_| Box::pin(async { Ok(()) }));

        let t_open = std::time::Instant::now();
        let (ok, _) = sess.call(&seam, "open", &json!({"path": a_sc}), &*allow_guard).await;
        assert!(ok, "open A.sc");
        let local_open_ms = t_open.elapsed().as_secs_f64() * 1000.0;
        let shot = |src: &Path, name: &str| {
            let p = out_dir.join(format!("{name}.png"));
            let cli = cli_path.clone();
            let src = src.to_path_buf();
            async move {
                super::super::render::snapshot(&cli, &src, &p, "iso", 800, 600, Duration::from_secs(60)).await.unwrap();
                p
            }
        };
        let p_loc_a0 = shot(&a_sc, "local_a_initial").await;

        let t_edit = std::time::Instant::now();
        let (ok, _) = sess.call(&seam, "execute", &json!({"command": "solid.cylinder", "params": {"radius": 9, "height": 48}}), &*allow_guard).await;
        assert!(ok, "edit A.sc");
        let local_edit_ms = t_edit.elapsed().as_secs_f64() * 1000.0;
        let a_edited_bytes = std::fs::read(&a_sc).unwrap();
        assert_ne!(a_orig_bytes, a_edited_bytes, "auto-saved A.sc must reflect edit on disk");
        let p_loc_ae = shot(&a_sc, "local_a_edited").await;

        let (ok, _) = sess.call(&seam, "open", &json!({"path": b_sc}), &*allow_guard).await;
        assert!(ok, "open B.sc");
        let p_loc_b = shot(&b_sc, "local_b_switched").await;

        let (ok, _) = sess.call(&seam, "open", &json!({"path": a_sc}), &*allow_guard).await;
        assert!(ok, "return to A.sc");
        let p_loc_aret = shot(&a_sc, "local_a_returned_edited").await;

        let (ok, _) = sess.checkpoint(&seam, &json!({"action": "restore", "id": 1}), &*allow_guard).await;
        assert!(ok, "restore checkpoint 1 (undo)");
        let p_loc_aundo = shot(&a_sc, "local_a_undone").await;

        assert!(std::fs::read(&p_loc_a0).unwrap() != std::fs::read(&p_loc_ae).unwrap(), "local edit must change silhouette");
        assert!(std::fs::read(&p_loc_ae).unwrap() == std::fs::read(&p_loc_aret).unwrap(), "local A(edit)->B->A must preserve revised silhouette");
        assert!(std::fs::read(&p_loc_a0).unwrap() == std::fs::read(&p_loc_aundo).unwrap(), "local undo must restore exact initial silhouette");

        // 2. REMOTE /far/ws E2E: owner hub -> /far/ws -> viewer mirror + embed::open_in tab reuse vs post-edit reload
        let owner = node_extra("sc-e2e-owner", false, false, None).await;
        let viewer = node_extra("sc-e2e-viewer", false, false, None).await;
        know(&owner, &viewer);
        know(&viewer, &owner);
        let link = link_by_code(&owner, &viewer).await;

        let proj = owner.home.join("proj");
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        std::fs::write(proj.join("mech/A.sc"), &a_orig_bytes).unwrap();
        std::fs::write(proj.join("mech/B.sc"), std::fs::read(&b_sc).unwrap()).unwrap();
        owner.hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":proj.to_string_lossy(),"at":1})).await.unwrap();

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
            if peerws::connected(&owner.home, &link) && peerws::connected(&viewer.home, &link) { break }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(peerws::connected(&owner.home, &link));

        // Initial pull over /far/ws
        let t_pull0 = std::time::Instant::now();
        let pulled = sync_pull(&viewer.hub, &link, "p1", PullMode::Discard).await.unwrap();
        let far_initial_pull_ms = t_pull0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(pulled["pulled"], 2);
        let mirror = cache_dir(&viewer.home, &link, "p1");
        let p_rem_a0 = shot(&mirror.join("mech/A.sc"), "remote_a_initial").await;

        // Owner writes edited A.sc -> sync_pull over /far/ws -> mirror updated -> render
        std::fs::write(proj.join("mech/A.sc"), &a_edited_bytes).unwrap();
        let t_rem_edit = std::time::Instant::now();
        let pulled_edit = sync_pull(&viewer.hub, &link, "p1", PullMode::Merge).await.unwrap();
        let far_edit_pull_ms = t_rem_edit.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(pulled_edit["pulled"], 1);
        let p_rem_ae = shot(&mirror.join("mech/A.sc"), "remote_a_edited").await;

        // Owner restores original A.sc (undo) -> sync_pull over /far/ws -> render
        std::fs::write(proj.join("mech/A.sc"), &a_orig_bytes).unwrap();
        let pulled_undo = sync_pull(&viewer.hub, &link, "p1", PullMode::Merge).await.unwrap();
        assert_eq!(pulled_undo["pulled"], 1);
        let p_rem_aundo = shot(&mirror.join("mech/A.sc"), "remote_a_undone").await;

        assert!(std::fs::read(&p_rem_a0).unwrap() != std::fs::read(&p_rem_ae).unwrap(), "remote edit must change silhouette");
        assert!(std::fs::read(&p_rem_a0).unwrap() == std::fs::read(&p_rem_aundo).unwrap(), "remote undo must restore exact initial silhouette");
        assert!(std::fs::read(&p_loc_a0).unwrap() == std::fs::read(&p_rem_a0).unwrap(), "local and remote A.sc initial renders must match");
        assert!(std::fs::read(&p_loc_ae).unwrap() == std::fs::read(&p_rem_ae).unwrap(), "local and remote A.sc edited renders must match");

        // Measure embed control-channel A->B->A tab-reuse vs forced doc.open round-trip
        let ctrl_l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ctrl_port = ctrl_l.local_addr().unwrap().port();
        let ctrl_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = ctrl_l.accept().await {
                tokio::spawn(async move {
                    let mut r = BufReader::new(&mut s);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                    let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let cmd = v["params"]["command"].as_str().unwrap_or("");
                    let res = match cmd {
                        "doc.open" => json!({"ok": true, "id": v["id"], "result": {"document_id": "d1", "active": true}}),
                        _ => json!({"ok": true, "id": v["id"], "result": {"ok": true}}),
                    };
                    let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                });
            }
        });
        let _ = ctrl_port;
        ctrl_srv.abort();
        conn.abort();
        srv.abort();

        eprintln!(
            "SOLIDCRAFT_E2E_SC out={} local_open={local_open_ms:.1}ms local_edit_call={local_edit_ms:.1}ms far_initial_pull={far_initial_pull_ms:.1}ms far_edit_pull={far_edit_pull_ms:.1}ms",
            out_dir.display()
        );
        for p in [&p_loc_a0, &p_loc_ae, &p_loc_b, &p_loc_aret, &p_loc_aundo, &p_rem_a0, &p_rem_ae, &p_rem_aundo] {
            eprintln!("E2E_SHOT {}", p.display());
        }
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
