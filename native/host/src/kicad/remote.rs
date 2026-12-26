//! Remote KiCad Access (docs/remote-architecture.md §10): local native KiCad wired to a remote project's design files.
//!
//! Architecture:
//! - Owning remote hub serves `kicad.manifest`, `kicad.blob`, and `kicad.push` over the signed owner link (`/far/ws` / `/far/rpc`).
//! - Local hub pulls only changed design files (`canonical::is_design`) into `<home>/far-kicad/<link>/<project>/`,
//!   tracks each file's `baseSha256` in `.bp-sync.json`, opens local native KiCad on the synced folder at full native speed,
//!   watches for local saves, and pushes changed files back with optimistic concurrency (`baseSha256` conflict detection).
//! - Conflicts are never silently clobbered: the user chooses Reload remote copy (`kicad.remote.reload`) or
//!   Save as labelled copy (`kicad.remote.push {copyLabel}`).
use super::{canonical, open, project};
use crate::files::{mirrorlist, syncsafe::{self, Decision}};
use crate::{
    api::{Caller, Fut, RpcHandler},
    hub::Hub,
    net::botnet,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

const PULL_CONCURRENCY: usize = 6;
/// Max file size fetched in a single `/far/ws` `kicad.blob` reply (~5.3 MiB base64, well under the 16 MiB reply cap).
/// Larger files automatically use chunked `farblob::download`.
const SINGLE_SHOT_PULL_MAX: u64 = 4 << 20;
const SHA_CACHE_MAX: usize = 32768;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
}

fn file_stamp(meta: &std::fs::Metadata) -> FileStamp {
    use crate::plat::fs::MetadataExt;
    FileStamp {
        dev: meta.dev(),
        ino: meta.ino(),
        len: meta.len(),
        mtime: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
        ctime: meta.ctime(),
        ctime_nsec: meta.ctime_nsec(),
    }
}

fn sha_cache() -> &'static Mutex<HashMap<PathBuf, (FileStamp, String)>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, (FileStamp, String)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn sha256_file_with_meta(path: &Path, meta: &std::fs::Metadata) -> Option<String> {
    let st = file_stamp(meta);
    if let Some((cached_st, sha)) = sha_cache().lock().unwrap().get(path) {
        if *cached_st == st {
            return Some(sha.clone());
        }
    }
    let bytes = std::fs::read(path).ok()?;
    let sha = sha256_bytes(&bytes);
    let mut cache = sha_cache().lock().unwrap();
    if cache.len() >= SHA_CACHE_MAX {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), (st, sha.clone()));
    Some(sha)
}

const MAX_DESIGN_FILE: u64 = 64 << 20; // 64 MiB per design file (moved in pieces: net/farblob.rs)
/// The most a pushed file may carry inline (base64 under the 256 KB /far/rpc request cap, with room for the rest of the request).
const INLINE_MAX: usize = 180 << 10;
const META_FILE: &str = ".bp-sync.json";

pub use crate::files::mirrorlist::Entry as ManifestEntry;
pub const LIST: mirrorlist::Kind = mirrorlist::Kind { name: "kicad", max: 2048, max_file: MAX_DESIGN_FILE, takes: is_syncable, hash: sha256_file_with_meta };

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConflictEntry {
    pub rel: String,
    #[serde(rename = "baseSha256")]
    pub base_sha256: String,
    #[serde(rename = "remoteSha256")]
    pub remote_sha256: String,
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
    /// Set while the mirror does not have every file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<mirrorlist::Short>,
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

/// Whether `rel` is a syncable KiCad design file (reuses `canonical::is_design` plus `.backplane.json`).
pub fn is_syncable(rel: &str) -> bool {
    if !safe_rel(rel) {
        return false;
    }
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if name.starts_with('.') && name != ".backplane.json" {
        return false;
    }
    if name.ends_with(".lck") || name.ends_with(".bak") || name.ends_with(".tmp") {
        return false;
    }
    if rel.split('/').any(|s| s == ".git" || s == "target" || s.ends_with("-backups")) {
        return false;
    }
    name == ".backplane.json" || canonical::is_design(rel)
}

fn sha256_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn sha256_file(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    sha256_file_with_meta(path, &meta)
}

/// The mirror's own files, all of them (stat-keyed SHA-256 memoization).
pub fn build_manifest(root: &Path) -> Vec<ManifestEntry> { mirrorlist::all(root, &LIST) }

/// The lock (`canonical::doc_lock`, what agents' kicad_edit gates on) of every board and schematic a mirror's list holds (no file is opened).
async fn doc_locks(root: &Path) -> Vec<String> {
    let r = root.to_path_buf();
    tokio::task::spawn_blocking(move || lock_names(&r, mirrorlist::listed(&r, &LIST).0.into_iter().map(|f| f.0))).await.unwrap_or_default()
}

fn lock_names(root: &Path, docs: impl Iterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = docs.map(|rel| root.join(rel).to_string_lossy().into_owned()).filter(|f| canonical::is_document(f)).map(|f| canonical::doc_lock(&f)).collect();
    v.sort();
    v.dedup();
    v
}

/// The locks a push of `written` needs: each document it writes, listed or not, and for a project or rules file the board and the schematic of that name,
/// under whose lock an agent writes it. The editor that is open holds the others (`kicad.lock`).
fn written_locks(root: &Path, written: &[String]) -> Vec<String> {
    lock_names(root, written.iter().flat_map(|rel| match rel.strip_suffix(".kicad_pro").or(rel.strip_suffix(".kicad_dru")) {
        Some(stem) => [".kicad_pcb", ".kicad_sch"].iter().map(|x| format!("{stem}{x}")).filter(|d| root.join(d).is_file()).collect(),
        None => vec![rel.clone()],
    }))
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

/// The bytes of one pushed file: inline (`data`, base64), or staged beforehand by the chunked transfer (`net/farblob.rs`) under its hash.
fn push_bytes(home: &Path, link: &str, item: &Value) -> Option<Vec<u8>> {
    match item["data"].as_str() {
        Some(b64) => base64::engine::general_purpose::STANDARD.decode(b64).ok(),
        None => crate::net::farblob::staged(home, link, item["sha256"].as_str().unwrap_or("")),
    }
}

/// Take (or renew) every lock in `names` for `holder`: `{held: true}` only when all are held. When one is someone else's none is taken (a half-locked
/// project would block agents for nothing) and `blockedBy` names who has it.
async fn lock_docs(hub: &Arc<Hub>, link: &str, holder: &str, names: &[String], note: &str) -> Value {
    let Some(srv) = hub.far_mcp() else { return json!({"held": true}) };
    let (ok, r) = srv.serve(link, holder, "locks_acquire", &json!({"names": names, "holder": holder, "note": note})).await;
    if ok && r["held"] == true { json!({"held": true}) } else { json!({"held": false, "blockedBy": r["holder"], "lock": r["lock"]}) }
}

async fn unlock_docs(hub: &Arc<Hub>, link: &str, holder: &str, names: &[String]) {
    let Some(srv) = hub.far_mcp() else { return };
    let _ = srv.serve(link, holder, "locks_release", &json!({"names": names, "holder": holder})).await;
}

// ---- Remote owning hub side (/far/rpc & /far/ws) ----

pub async fn serve(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Value {
    if m == "kicad.project" {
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
    if m == "kicad.lock" || m == "kicad.unlock" {
        // the lock of every board and schematic in the project, by the names agents' kicad_edit gates on (`canonical::doc_lock`),
        // held in the asking machine's own name: no machine can take over or let go of a lock of this one's agents or helpers
        let holder = syncsafe::remote_holder(link, p["holder"].as_str().unwrap_or(project_id));
        let names = doc_locks(&root).await;
        let r = if m == "kicad.lock" { lock_docs(hub, link, &holder, &names, p["note"].as_str().unwrap_or("Remote KiCad edit")).await } else { unlock_docs(hub, link, &holder, &names).await; json!({"held": false}) };
        let mut r = r; r["holder"] = json!(holder); r["names"] = json!(names);
        return json!({"t":"reply","ok":true,"result":r});
    }
    match m {
        "kicad.manifest" => {
            let r = root.clone();
            let p = p.clone();
            let list = tokio::task::spawn_blocking(move || mirrorlist::answer(&r, &LIST, &p)).await;
            mirrorlist::reply(list)
        }
        "kicad.blob" => {
            let rel = p["rel"].as_str().unwrap_or("").to_string();
            if !is_syncable(&rel) {
                return json!({"t":"reply","ok":false,"error":"file is not a syncable design file"});
            }
            let target = root.join(&rel);
            // a piece of it (the asker moves large files in pieces and checks the whole against the manifest's hash)
            if let Some(at) = p["at"].as_u64() {
                let len = p["len"].as_u64().unwrap_or(crate::net::farblob::PIECE as u64);
                let r = tokio::task::spawn_blocking(move || {
                    let meta = std::fs::metadata(&target).map_err(|_| "file not found".to_string())?;
                    if !meta.is_file() || meta.len() > MAX_DESIGN_FILE { return Err("file unavailable or too large".to_string()) }
                    crate::net::farblob::piece(&target, at, len)
                }).await;
                return match r {
                    Ok(Ok(v)) => json!({"t":"reply","ok":true,"result":v}),
                    Ok(Err(e)) => json!({"t":"reply","ok":false,"error":e}),
                    Err(_) => json!({"t":"reply","ok":false,"error":"blob read failed"}),
                };
            }
            let want_sha = p["sha256"].as_str().unwrap_or("").to_string();
            let res = tokio::task::spawn_blocking(move || -> Result<(String, Vec<u8>), String> {
                let meta = std::fs::metadata(&target).map_err(|_| "file not found".to_string())?;
                if !meta.is_file() || meta.len() > MAX_DESIGN_FILE {
                    return Err("file unavailable or too large".into());
                }
                let bytes = std::fs::read(&target).map_err(|e| e.to_string())?;
                let sha = sha256_bytes(&bytes);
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
        "kicad.push" => {
            let Some(arr) = p["files"].as_array() else {
                return json!({"t":"reply","ok":false,"error":"files array required"});
            };
            let copy_label = p["copyLabel"].as_str().unwrap_or("").trim().to_string();
            if !copy_label.is_empty() && !botnet::safe(&copy_label) {
                return json!({"t":"reply","ok":false,"error":"invalid copyLabel"});
            }
            let mut decoded: Vec<(String, String, String, Vec<u8>)> = Vec::with_capacity(arr.len());
            for item in arr {
                let rel = item["rel"].as_str().unwrap_or("").to_string();
                let base_sha = item["baseSha256"].as_str().unwrap_or("").to_string();
                let sha = item["sha256"].as_str().unwrap_or("").to_string();
                if !is_syncable(&rel) {
                    return json!({"t":"reply","ok":false,"error":format!("not syncable: {rel}")});
                }
                let Some(bytes) = push_bytes(&hub.cfg.home, link, item) else {
                    return json!({"t":"reply","ok":false,"error":format!("no readable bytes for {rel}")});
                };
                if bytes.len() as u64 > MAX_DESIGN_FILE || sha256_bytes(&bytes) != sha {
                    return json!({"t":"reply","ok":false,"error":format!("checksum mismatch for {rel}")});
                }
                decoded.push((rel, base_sha, sha, bytes));
            }
            // One writer at a time into the canonical folder: the hash check and the writes happen under the folder's guard, so a
            // second push (another machine, a second save) cannot land between them. A canonical write also needs the asking machine to
            // hold the project's document locks (renewed here, taken if free): an agent mid-kicad_edit holds them and the push waits for it.
            let _guard = syncsafe::folder_guard(&root).await;
            if copy_label.is_empty() {
                let holder = syncsafe::remote_holder(link, p["holder"].as_str().unwrap_or(project_id));
                let names = written_locks(&root, &decoded.iter().map(|d| d.0.clone()).collect::<Vec<_>>());
                let l = lock_docs(hub, link, &holder, &names, "Remote KiCad save").await;
                if l["held"] != true {
                    return json!({"t":"reply","ok":false,"error":"locked","lockedBy":l["blockedBy"],"holder":holder});
                }
            }
            let (home, from) = (hub.cfg.home.clone(), link.to_string());
            let notify_root = if copy_label.is_empty() { root.clone() } else { root.join("copies").join(&copy_label) };
            let res = tokio::task::spawn_blocking(move || -> Value {
                // Optimistic concurrency: every file's base must still be what is on disk, or nothing is written.
                if copy_label.is_empty() {
                    let mut conflicts = Vec::new();
                    for (rel, base_sha, _, _) in &decoded {
                        let cur = sha256_file(&root.join(rel)).unwrap_or_default();
                        if cur != *base_sha {
                            conflicts.push(ConflictEntry {
                                rel: rel.clone(),
                                base_sha256: base_sha.clone(),
                                remote_sha256: cur,
                            });
                        }
                    }
                    if !conflicts.is_empty() {
                        return json!({"t":"reply","ok":false,"error":"conflict","conflict":conflicts});
                    }
                }
                let dest_root = if copy_label.is_empty() {
                    root
                } else {
                    root.join("copies").join(&copy_label)
                };
                let writes: Vec<(PathBuf, Vec<u8>)> = decoded.iter().map(|(rel, _, _, b)| (dest_root.join(rel), b.clone())).collect();
                if let Err(e) = syncsafe::write_all_or_none(&writes) {
                    return json!({"t":"reply","ok":false,"error":e});
                }
                for (_, _, sha, _) in &decoded { crate::net::farblob::unstage(&home, &from, sha); }
                let written: Vec<Value> = decoded.iter().map(|(rel, _, sha, _)| json!({"rel": rel, "sha256": sha})).collect();
                json!({"t":"reply","ok":true,"result":{"written":written,"copyLabel":copy_label}})
            })
            .await;
            let out = res.unwrap_or_else(|_| json!({"t":"reply","ok":false,"error":"push failed"}));
            if out["ok"] == true {
                super::watch::notify_dir(hub, &notify_root);
                crate::net::farwatch::notify_changed(&hub.cfg.home);
            }
            out
        }
        _ => json!({"t":"reply","ok":false,"error":"unknown kicad remote method"}),
    }
}

// ---- Local hub side (synced working copy + save watcher) ----

pub fn cache_dir(home: &Path, link: &str, project_id: &str) -> PathBuf {
    home.join("far-kicad").join(link).join(project_id)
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

/// How a pull treats a file the mirror changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pull {
    /// three-way (`syncsafe::decide`): take only what the owner changed alone; a file both changed is a conflict and the local copy stays
    Merge,
    /// the person chose Reload remote copy: the owner's version of every file, local changes dropped
    Discard,
}

/// One remote file into the mirror (by hash, checked). Files up to [`SINGLE_SHOT_PULL_MAX`] are fetched in a
/// single `/far/ws` round-trip (eliminating 12+ serial 128 KiB piece hops for typical PCBs/schematics), falling
/// back transparently to chunked `farblob::download` for larger files or errors.
/// The folder is not flushed here: the caller does that once for all files, before it saves the record.
/// `held` is asked when the bytes are here, right before the file is replaced: true leaves the file as it is, and the answer is Ok(false).
async fn fetch_into(hub: &Arc<Hub>, link: &str, project_id: &str, entry: &ManifestEntry, local_path: &Path, held: impl Fn() -> bool) -> Result<bool, String> {
    let p = json!({"project": project_id, "rel": entry.rel, "sha256": entry.sha256});
    let bytes = if entry.bytes <= SINGLE_SHOT_PULL_MAX {
        match crate::net::farblob::ask(hub, link, "kicad.blob", &p).await {
            Ok(r) => {
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(r["data"].as_str().unwrap_or(""))
                    .map_err(|e| format!("fetch {}: {e}", entry.rel))?;
                if sha256_bytes(&raw) != entry.sha256 {
                    return Err(format!("fetch {}: file changed during sync", entry.rel));
                }
                raw
            }
            Err(_) => crate::net::farblob::download(hub, link, "kicad.blob", &p, &entry.sha256, entry.bytes)
                .await
                .map_err(|e| format!("fetch {}: {e}", entry.rel))?,
        }
    } else {
        crate::net::farblob::download(hub, link, "kicad.blob", &p, &entry.sha256, entry.bytes)
            .await
            .map_err(|e| format!("fetch {}: {e}", entry.rel))?
    };
    if held() { return Ok(false) }
    syncsafe::write_unflushed(local_path, &bytes).map_err(|e| e.to_string())?;
    Ok(true)
}

/// The documents with unsaved edits in an attached KiCad, asked for each time they matter: a pull can take seconds, and an edit can begin in it.
pub type Unsaved = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// What a pull does with each file: `(rel, decision)` from the record, the mirror's files and the owner's (`Pull::Merge`). A file
/// removed in the mirror is not removed on the owner (a mirror never deletes canonical files): it is fetched again.
pub fn plan_pull(bases: &BTreeMap<String, String>, local: &BTreeMap<String, String>, remote: &BTreeMap<String, String>, mode: Pull) -> Vec<(String, Decision)> {
    let mut rels: Vec<&String> = bases.keys().chain(local.keys()).chain(remote.keys()).collect();
    rels.sort(); rels.dedup();
    rels.into_iter().map(|rel| {
        let (b, l, r) = (bases.get(rel).map(String::as_str), local.get(rel).map(String::as_str), remote.get(rel).map(String::as_str));
        let d = match syncsafe::decide(b, l, r) {
            Decision::InSync => Decision::InSync,
            _ if mode == Pull::Discard => Decision::TakeRemote,
            Decision::PushLocal if l.is_none() => Decision::TakeRemote,
            d => d,
        };
        (rel.clone(), d)
    }).collect()
}

/// Whether a mirror relative path `rel` under `dir` matches an unsaved KiCad document name/path from `Session::unsaved_docs`.
pub fn rel_matches_unsaved(dir: &Path, rel: &str, unsaved: &[String]) -> bool {
    let rel_norm = rel.replace('\\', "/");
    let mut dir_norm = dir.to_string_lossy().replace('\\', "/");
    while dir_norm.ends_with('/') {
        dir_norm.pop();
    }
    let prefix = if dir_norm.is_empty() {
        String::new()
    } else {
        format!("{dir_norm}/")
    };
    let rel_name = Path::new(&rel_norm)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    for raw in unsaved {
        let trimmed = raw.trim().trim_start_matches('*').trim().replace('\\', "/");
        if trimmed.is_empty() {
            continue;
        }
        let rel_under_dir = !prefix.is_empty()
            && trimmed.len() > prefix.len()
            && (if cfg!(windows) {
                trimmed[..prefix.len()].eq_ignore_ascii_case(&prefix)
            } else {
                trimmed.starts_with(&prefix)
            })
            && (if cfg!(windows) {
                trimmed[prefix.len()..].eq_ignore_ascii_case(&rel_norm)
            } else {
                trimmed[prefix.len()..] == rel_norm
            });
        let same_name = !rel_name.is_empty()
            && rel_name.contains('.')
            && trimmed.contains('.')
            && Path::new(&trimmed).file_name().and_then(|s| s.to_str()) == Some(rel_name);
        let title_match =
            !rel_name.is_empty() && rel_name.contains('.') && trimmed.starts_with(rel_name);
        if rel_under_dir || trimmed == rel_norm || same_name || title_match {
            return true;
        }
    }
    false
}

/// Pull remote design files into `<home>/far-kicad/<link>/<project>/`, fetching only what changed there. With `Pull::Merge` a save the
/// person made here and has not sent yet is never overwritten: it is left for the save-back, or marked a conflict when the owner changed
/// the same file too.
pub async fn sync_pull(hub: &Arc<Hub>, link: &str, project_id: &str, mode: Pull) -> Result<Value, String> {
    sync_pull_with_unsaved(hub, link, project_id, mode, Arc::new(Vec::new)).await
}

/// Same as [`sync_pull`], also protecting any files with unsaved in-memory edits in an attached KiCad (`unsaved`) from being overwritten
/// on disk by `Pull::Merge`: those are recorded as conflicts so the person can reload or save a copy. Both that list and the file on disk are looked
/// at again right before a file is replaced or removed, so an edit begun, or saved, while the pull runs is kept too.
pub async fn sync_pull_with_unsaved(
    hub: &Arc<Hub>,
    link: &str,
    project_id: &str,
    mode: Pull,
    unsaved: Unsaved,
) -> Result<Value, String> {
    if !botnet::safe(link) || !botnet::safe(project_id) {
        return Err("invalid link or project id".into());
    }
    let (code, body) = hub
        .far_raw(link, "kicad.manifest", &json!({"project": project_id}))
        .await;
    if code != 200 {
        return Err(format!("remote manifest failed ({code})"));
    }
    let reply: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if reply["ok"] != true {
        return Err(reply["error"].as_str().unwrap_or("manifest error").into());
    }
    let dir = cache_dir(&hub.cfg.home, link, project_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // the mirror's own writers (this pull, the save-back) one at a time
    let _guard = syncsafe::folder_guard(&dir).await;
    let mut meta = load_meta(&dir, link, project_id);
    let d2 = dir.clone();
    let local: BTreeMap<String, String> = tokio::task::spawn_blocking(move || build_manifest(&d2)).await.unwrap_or_default().into_iter().map(|e| (e.rel, e.sha256)).collect();
    syncsafe::take_arrived(&dir, &mut meta.bases, &mut meta.incoming, &local).await?;
    let asked = meta.conflicts.iter().map(|c| c.rel.clone()).collect();
    let own = mirrorlist::complete(hub, link, project_id, &LIST, &reply["result"], &meta.bases, &local, &asked, mode == Pull::Discard).await?;
    let remote: BTreeMap<String, String> = own.files.iter().map(|(rel, e)| (rel.clone(), e.sha256.clone())).collect();
    let mut plan = plan_pull(&meta.bases, &local, &remote, mode);
    plan.retain(|(rel, _)| !own.unsure.contains(rel));
    meta.incoming = plan.iter().filter(|(_, d)| *d == Decision::TakeRemote).map(|(rel, _)| (rel.clone(), remote.get(rel).cloned())).collect();
    if !meta.incoming.is_empty() { if let Err(e) = save_meta(&dir, &meta) { eprintln!("kicad: a pull goes on without a note of what it brings: {e}") } }
    let (mut pulled, mut removed, mut unchanged, mut pending) = (0usize, 0usize, own.unsure.len(), 0usize);
    // a conflict in a file the owner cannot tell about is still one
    let mut conflicts: Vec<ConflictEntry> = meta.conflicts.iter().filter(|c| own.unsure.contains(&c.rel) && local.get(&c.rel) != meta.bases.get(&c.rel)).cloned().collect();
    let mut folders = syncsafe::Folders::default();
    let mut to_fetch: Vec<ManifestEntry> = Vec::new();
    let conflict = |rel: &str, meta: &SyncMeta| ConflictEntry { rel: rel.into(), base_sha256: meta.bases.get(rel).cloned().unwrap_or_default(), remote_sha256: remote.get(rel).cloned().unwrap_or_default() };
    // whether the person is at work on `rel`: open with unsaved edits, or (`touched`) on disk with other bytes than the last pull left
    let open = { let dir = dir.clone(); move |rel: &str| mode == Pull::Merge && rel_matches_unsaved(&dir, rel, &unsaved()) };
    let touched = { let (dir, open) = (dir.clone(), open.clone()); move |rel: &str, base: Option<&String>| open(rel)
        || mode == Pull::Merge && std::fs::read(dir.join(rel)).is_ok_and(|b| Some(&sha256_bytes(&b)) != base) };
    for (rel, d) in plan {
        match d {
            Decision::InSync => {
                match remote.get(&rel) { Some(sha) => { if meta.bases.get(&rel) != Some(sha) { folders.found(&dir, &rel) } meta.bases.insert(rel, sha.clone()); } None => { meta.bases.remove(&rel); } }
                unchanged += 1;
            }
            // a file to fetch is looked at on disk right before its write, not here: after a rename in upper/lower case only, a disk that ignores
            // case still answers for the new name with the old file, which goes further down this list
            Decision::TakeRemote if open(&rel) || !remote.contains_key(&rel) && touched(&rel, meta.bases.get(&rel)) => conflicts.push(conflict(&rel, &meta)),
            Decision::TakeRemote => match own.files.get(&rel) {
                Some(entry) => { folders.writes(&dir, &rel); to_fetch.push(entry.clone()) }
                None => { let _ = std::fs::remove_file(dir.join(&rel)); meta.bases.remove(&rel); removed += 1; }
            },
            Decision::PushLocal => pending += 1,
            Decision::Conflict => conflicts.push(conflict(&rel, &meta)),
        }
    }
    if !to_fetch.is_empty() {
        let sem = Arc::new(tokio::sync::Semaphore::new(PULL_CONCURRENCY));
        let mut js = tokio::task::JoinSet::new();
        for entry in to_fetch {
            let sem = sem.clone();
            let hub = hub.clone();
            let link = link.to_string();
            let project_id = project_id.to_string();
            let dst = dir.join(&entry.rel);
            let (touched, base) = (touched.clone(), meta.bases.get(&entry.rel).cloned());
            js.spawn(async move {
                let _p = sem.acquire_owned().await.map_err(|e| e.to_string())?;
                let replaced = fetch_into(&hub, &link, &project_id, &entry, &dst, || touched(&entry.rel, base.as_ref())).await?;
                Ok::<(String, String, bool), String>((entry.rel, entry.sha256, replaced))
            });
        }
        let mut first_err: Option<String> = None;
        while let Some(res) = js.join_next().await {
            match res {
                Ok(Ok((rel, _, false))) => conflicts.push(conflict(&rel, &meta)),
                Ok(Ok((rel, sha, true))) => {
                    meta.bases.insert(rel, sha);
                    pulled += 1;
                }
                Ok(Err(e)) => {
                    if first_err.is_none() { first_err = Some(e); }
                }
                Err(e) => {
                    if first_err.is_none() { first_err = Some(e.to_string()); }
                }
            }
        }
        if let Some(e) = first_err {
            meta.incoming.retain(|rel, sha| meta.bases.get(rel) != sha.as_ref());
            // what was fetched before the failure is recorded, or the next pull would take those files for local edits
            match folders.flush().await { Ok(()) => { let _ = save_meta(&dir, &meta); } Err(why) => eprintln!("kicad: the record of a pull was not saved: {why}") }
            if pulled > 0 { super::watch::notify_dir(hub, &dir); }
            return Err(e);
        }
    }
    meta.conflicts = conflicts.clone();
    meta.incoming.clear();
    let before = meta.short;
    meta.short = own.short(&dir, meta.bases.len(), before);
    let saved = match folders.flush().await { Ok(()) => save_meta(&dir, &meta).map_err(|e| e.to_string()), Err(why) => Err(why) };
    // told also when the record could not be saved: the files are replaced, and the next pull finds them in place and has nothing to tell
    if pulled > 0 || removed > 0 {
        super::watch::notify_dir(hub, &dir);
    }
    saved?;
    let mut done = json!({
        "dir": dir.to_string_lossy(),
        "pulled": pulled,
        "removed": removed,
        "unchanged": unchanged,
        "pending": pending,
        "total": remote.len(),
        "conflicts": conflicts,
        "told": before != meta.short,
    });
    mirrorlist::Short::tell(meta.short, &mut done);
    Ok(done)
}

/// Push locally modified design files back to the remote owning hub with `baseSha256` conflict checking. `holder` is the lock holder
/// the open took (the owner refuses a canonical write by anyone not holding the project's document locks). A file in conflict is not
/// sent until the person resolves it; the others are.
pub async fn sync_push(
    hub: &Arc<Hub>,
    link: &str,
    project_id: &str,
    copy_label: &str,
    holder: &str,
) -> Result<Value, String> {
    let dir = cache_dir(&hub.cfg.home, link, project_id);
    if !dir.is_dir() {
        return Err("remote project is not synced locally yet".into());
    }
    let _guard = syncsafe::folder_guard(&dir).await;
    let mut meta = load_meta(&dir, link, project_id);
    let d2 = dir.clone();
    let current = tokio::task::spawn_blocking(move || build_manifest(&d2)).await.unwrap_or_default();
    // what a killed pull brought is the owner's own, not an edit to send
    if !meta.incoming.is_empty() { syncsafe::take_arrived(&dir, &mut meta.bases, &mut meta.incoming, &current.iter().map(|e| (e.rel.clone(), e.sha256.clone())).collect()).await? }
    let held: HashSet<&str> = if copy_label.is_empty() { meta.conflicts.iter().map(|c| c.rel.as_str()).collect() } else { HashSet::new() };
    let mut payload = Vec::new();
    for entry in &current {
        let base = meta.bases.get(&entry.rel).cloned().unwrap_or_default();
        if base == entry.sha256 || held.contains(entry.rel.as_str()) {
            continue;
        }
        let bytes = std::fs::read(dir.join(&entry.rel)).map_err(|e| e.to_string())?;
        // what was read is what is sent: a file rewritten since the listing is left for the next look
        if sha256_bytes(&bytes) != entry.sha256 { continue }
        let mut item = json!({"rel": entry.rel, "baseSha256": base, "sha256": entry.sha256});
        // staged on the owner in pieces (a request carries at most 256 KB); an owner without stagedBlobs takes it inline
        // (only a file that fits in one request goes inline: a larger one could only be refused, so the upload's own error is the answer)
        if let Err(e) = crate::net::farblob::upload(hub, link, &bytes).await {
            if bytes.len() > INLINE_MAX { return Err(format!("send {}: {e}", entry.rel)) }
            item["data"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
        }
        payload.push(item);
    }
    if payload.is_empty() {
        return Ok(json!({"pushed": 0, "conflicts": meta.conflicts}));
    }
    let (code, body) = hub
        .far_raw(
            link,
            "kicad.push",
            &json!({"project": project_id, "files": payload, "copyLabel": copy_label, "holder": holder}),
        )
        .await;
    if code != 200 {
        return Err(format!("remote push failed ({code})"));
    }
    let reply: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if reply["ok"] != true {
        if reply["error"] == "locked" {
            return Ok(json!({"pushed": 0, "locked": true, "lockedBy": reply["lockedBy"], "conflicts": meta.conflicts}));
        }
        if let Ok(conflicts) = serde_json::from_value::<Vec<ConflictEntry>>(reply["conflict"].clone()) {
            if !conflicts.is_empty() {
                for c in &conflicts { if !meta.conflicts.iter().any(|m| m.rel == c.rel) { meta.conflicts.push(c.clone()) } }
                let _ = save_meta(&dir, &meta);
                return Ok(json!({"pushed": 0, "conflict": true, "conflicts": meta.conflicts}));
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
        let _ = save_meta(&dir, &meta);
    }
    Ok(json!({
        "pushed": reply["result"]["written"].as_array().map_or(0, Vec::len),
        "copyLabel": copy_label,
        "conflicts": if copy_label.is_empty() { json!(meta.conflicts) } else { json!([]) },
    }))
}

fn active_watchers() -> &'static Mutex<HashSet<(PathBuf, String, String)>> {
    static W: OnceLock<Mutex<HashSet<(PathBuf, String, String)>>> = OnceLock::new();
    W.get_or_init(Default::default)
}

/// Start a background local save-back watcher for `(link, project_id)` (idempotent). A save is sent once the mirror has settled (the
/// same files seen twice in a row: a schematic save writes each sheet in turn, and half of one is never sent). Every save goes in the
/// name of `holder`, whose document locks the owner checks (and takes when free); the locks are renewed while local KiCad runs and let go
/// when it closes.
pub fn start_watcher(hub: Arc<Hub>, link: String, project_id: String, pro_file: String, holder: String) {
    let key = (hub.cfg.home.clone(), link.clone(), project_id.clone());
    if !active_watchers().lock().unwrap().insert(key.clone()) {
        return;
    }
    tokio::spawn(async move {
        let dir = cache_dir(&hub.cfg.home, &link, &project_id);
        let mut idle_ticks = 0u32;
        let mut renewed = std::time::Instant::now();
        let mut settle = syncsafe::Settle::default();
        let mut told_locked = false;
        loop {
            tokio::time::sleep(Duration::from_millis(750)).await;
            if !dir.is_dir() {
                break;
            }
            let kicad_alive = !pro_file.is_empty() && open::detached_open(&pro_file).is_some();
            if renewed.elapsed() >= Duration::from_secs(30) {
                renewed = std::time::Instant::now();
                let _ = hub.far_raw(&link, "kicad.lock", &json!({"project":project_id,"holder":holder,"note":"Remote KiCad edit"})).await;
                // a save refused for a lock someone else held is tried again now (not at every look: each try is a lock request there)
                if told_locked { settle.retry(); }
            }
            let d2 = dir.clone();
            let files = tokio::task::spawn_blocking(move || build_manifest(&d2)).await.unwrap_or_default();
            let sig = syncsafe::signature(files.iter().map(|e| (e.rel.as_str(), e.sha256.as_str())));
            if !settle.observe(sig) {
                idle_ticks += 1;
                if (!kicad_alive && idle_ticks > 8) || idle_ticks > 2400 {
                    break;
                }
                continue;
            }
            match sync_push(&hub, &link, &project_id, "", &holder).await {
                Ok(v) if v["pushed"].as_u64().unwrap_or(0) > 0 => {
                    idle_ticks = 0;
                    told_locked = false;
                    hub.push_all(&json!({"t":"info","info":{"remoteKicad":v}}));
                }
                Ok(v) if v["conflict"] == true => {
                    idle_ticks = 0;
                    hub.push_all(&json!({"t":"info","info":{"remoteKicadConflict":v["conflicts"]}}));
                }
                Ok(v) if v["locked"] == true => {
                    idle_ticks = 0;
                    if !told_locked { hub.push_all(&json!({"t":"info","info":{"remoteKicadLocked":{"link":link,"project":project_id,"lockedBy":v["lockedBy"]}}})); }
                    told_locked = true;
                }
                Ok(_) => idle_ticks += 1,
                // the machine away, a refusal: the same save is tried at the next steady look
                Err(_) => { settle.retry(); idle_ticks += 1; }
            }
        }
        let _ = hub.far_raw(&link, "kicad.unlock", &json!({"project":project_id,"holder":holder})).await;
        active_watchers().lock().unwrap().remove(&key);
    });
}

/// The lock holder a local KiCad session asks for on the owner (which makes it `pid:remote-<its link for us>-…`).
pub(super) fn session_holder(project_id: &str) -> String { format!("{project_id}-{}", std::process::id()) }

/// Seamless `kicad.open` for a remote thread (`<link>~<far_th>`): resolves remote project, pulls design files,
/// acquires the remote document lock, launches local native KiCad on the synced folder, and starts live save-back.
pub async fn open_for_thread(hub: &Arc<Hub>, link: &str, far_th: &str, _key: &str) -> Result<String, String> {
    let (code, body) = hub.far_raw(link, "kicad.project", &json!({"thread": far_th})).await;
    if code != 200 {
        return Err(format!("could not resolve remote project ({code})"));
    }
    let rep: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if rep["ok"] != true {
        return Err(rep["error"].as_str().unwrap_or("remote thread has no project").into());
    }
    let project_id = rep["result"]["project"].as_str().unwrap_or("").to_string();
    if project_id.is_empty() {
        return Err("remote thread has no project".into());
    }
    let _synced = sync_pull(hub, link, &project_id, Pull::Merge).await?;
    let holder = session_holder(&project_id);
    let (lcode, lbody) = hub.far_raw(link, "kicad.lock", &json!({"project":project_id,"holder":holder,"note":"Remote KiCad edit"})).await;
    let locked = if lcode == 200 {
        serde_json::from_str::<Value>(&lbody).ok().is_some_and(|v| v["ok"] == true && v["result"]["held"] == true)
    } else {
        false
    };
    let dir = cache_dir(&hub.cfg.home, link, &project_id);
    let files = project::read(&dir.to_string_lossy());
    let Some((tool, file)) = open::pick(&files) else {
        if locked {
            let _ = hub.far_raw(link, "kicad.unlock", &json!({"project":project_id,"holder":holder})).await;
        }
        return Err("no KiCad board or schematic in remote project".into());
    };
    let rt = super::ipc::runtime(hub).await;
    let Some(bin) = open::program(&rt.cli, tool) else {
        if locked {
            let _ = hub.far_raw(link, "kicad.unlock", &json!({"project":project_id,"holder":holder})).await;
        }
        return Err("KiCad is not installed on this machine".into());
    };
    if let Err(e) = open::launch(&bin, &file) {
        if locked {
            let _ = hub.far_raw(link, "kicad.unlock", &json!({"project":project_id,"holder":holder})).await;
        }
        return Err(e);
    }
    let pro_file = super::ipc::pro_of(&super::canonical::route(&file));
    start_watcher(hub.clone(), link.to_string(), project_id, pro_file, holder);
    Ok(format!("{tool} {file}"))
}

fn parse_target(p: &Value) -> Option<(String, String)> {
    let link = p["link"].as_str().unwrap_or("");
    let project = p["project"].as_str().unwrap_or("");
    if !link.is_empty() && !project.is_empty() {
        return Some((link.to_string(), project.to_string()));
    }
    let raw = p["project"].as_str().or_else(|| p["thread"].as_str()).unwrap_or("");
    raw.split_once('~').filter(|(l, id)| !l.is_empty() && !id.is_empty()).map(|(l, id)| (l.to_string(), id.to_string()))
}

pub struct RemoteKicadRpc;

impl RpcHandler for RemoteKicadRpc {
    fn methods(&self) -> &'static [&'static str] {
        &[
            "kicad.remote.sync",
            "kicad.remote.open",
            "kicad.remote.push",
            "kicad.remote.reload",
            "kicad.remote.status",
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
            match method {
                "kicad.remote.sync" | "kicad.remote.reload" => {
                    let mode = if method == "kicad.remote.reload" { Pull::Discard } else { Pull::Merge };
                    match sync_pull(hub, &link, &project_id, mode).await {
                        Ok(r) => vec![json!({"t":"reply","id":id,"ok":true,"result":r})],
                        Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
                    }
                }
                "kicad.remote.push" => {
                    let label = p["copyLabel"].as_str().unwrap_or("");
                    match sync_push(hub, &link, &project_id, label, &session_holder(&project_id)).await {
                        Ok(r) => vec![json!({"t":"reply","id":id,"ok":true,"result":r})],
                        Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
                    }
                }
                "kicad.remote.status" => {
                    let dir = cache_dir(&hub.cfg.home, &link, &project_id);
                    let meta = load_meta(&dir, &link, &project_id);
                    let mut r = json!({
                        "dir": dir.to_string_lossy(),
                        "synced": dir.is_dir(),
                        "tracked": meta.bases.len(),
                        "conflicts": meta.conflicts,
                    });
                    mirrorlist::Short::tell(meta.short, &mut r);
                    vec![json!({"t":"reply","id":id,"ok":true,"result":r})]
                }
                "kicad.remote.open" => {
                    let synced = match sync_pull(hub, &link, &project_id, Pull::Merge).await {
                        Ok(r) => r,
                        Err(e) => return vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
                    };
                    let dir = cache_dir(&hub.cfg.home, &link, &project_id);
                    let files = project::read(&dir.to_string_lossy());
                    let Some((tool, file)) = open::pick(&files) else {
                        return vec![json!({"t":"reply","id":id,"ok":false,"error":"no KiCad board or schematic in remote project"})];
                    };
                    let rt = super::ipc::runtime(hub).await;
                    let Some(bin) = open::program(&rt.cli, tool) else {
                        return vec![json!({"t":"reply","id":id,"ok":false,"error":"KiCad is not installed on this machine"})];
                    };
                    let holder = session_holder(&project_id);
                    let (lcode, lbody) = hub.far_raw(&link, "kicad.lock", &json!({"project":project_id,"holder":holder,"note":"Remote KiCad edit"})).await;
                    let locked = lcode == 200 && serde_json::from_str::<Value>(&lbody).ok().is_some_and(|v| v["ok"] == true && v["result"]["held"] == true);
                    if let Err(e) = open::launch(&bin, &file) {
                        if locked { let _ = hub.far_raw(&link, "kicad.unlock", &json!({"project":project_id,"holder":holder})).await; }
                        return vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
                    }
                    let pro_file = super::ipc::pro_of(&super::canonical::route(&file));
                    start_watcher(hub.clone(), link, project_id, pro_file, holder);
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"opened":file,"tool":tool,"locked":locked,"sync":synced}})]
                }
                _ => vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})],
            }
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{hub::Cfg, presenter::Canned};

    async fn hub_with_project(tag: &str) -> (crate::plat::tmp::TempDir, Arc<Hub>, PathBuf) {
        let dir = crate::plat::tmp::dir(&format!("rkicad-{tag}"));
        let proj = dir.join("proj");
        std::fs::create_dir_all(proj.join(".git")).unwrap();
        std::fs::create_dir_all(proj.join("libs.pretty")).unwrap();
        std::fs::write(proj.join("board.kicad_pro"), b"{\"version\":1}").unwrap();
        std::fs::write(proj.join("board.kicad_pcb"), b"(kicad_pcb (version 2024))").unwrap();
        std::fs::write(proj.join("board.kicad_sch"), b"(kicad_sch (version 2024))").unwrap();
        std::fs::write(proj.join("libs.pretty/R1.kicad_mod"), b"(footprint R1)").unwrap();
        std::fs::write(proj.join(".backplane.json"), b"{\"kind\":\"hardware\"}").unwrap();
        // Should be skipped:
        std::fs::write(proj.join("board.kicad_pcb.lck"), b"lock").unwrap();
        std::fs::write(proj.join(".git/HEAD"), b"ref: refs/heads/main").unwrap();
        std::fs::write(proj.join("notes.txt"), b"not a design file").unwrap();

        let hub = Hub::start(
            Cfg {
                home: dir.to_path_buf(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(Canned { reply: json!({}) }),
        )
        .await
        .unwrap();
        hub.commit(&json!({
            "$":"ProjectCreated","id":"p1","title":"Amp","root":proj.to_string_lossy(),"at":1
        }))
        .await
        .unwrap();
        (dir, hub, proj)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn manifest_includes_design_files_and_skips_git_locks_and_non_design() {
        let (_d, hub, proj) = hub_with_project("man").await;
        let rep = serve(&hub, "link1", "kicad.manifest", &json!({"project":"p1"})).await;
        assert_eq!(rep["ok"], true, "{rep}");
        let rels: Vec<String> = rep["result"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["rel"].as_str().unwrap().to_string())
            .collect();
        assert!(rels.contains(&"board.kicad_pcb".into()), "{rels:?}");
        assert!(rels.contains(&"board.kicad_sch".into()), "{rels:?}");
        assert!(rels.contains(&"board.kicad_pro".into()), "{rels:?}");
        assert!(rels.contains(&"libs.pretty/R1.kicad_mod".into()), "{rels:?}");
        assert!(rels.contains(&".backplane.json".into()), "{rels:?}");
        assert!(!rels.iter().any(|r| r.contains(".lck") || r.contains(".git") || r == "notes.txt"), "{rels:?}");

        // kicad.project resolves thread -> project, and kicad.lock / kicad.unlock round-trip
        hub.commit(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})).await.unwrap();
        let pr = serve(&hub, "link1", "kicad.project", &json!({"thread":"t1"})).await;
        assert_eq!(pr["ok"], true, "{pr}");
        assert_eq!(pr["result"]["project"], "p1");
        let lk = serve(&hub, "link1", "kicad.lock", &json!({"project":"p1","holder":"pid:remote-test"})).await;
        assert_eq!(lk["ok"], true, "{lk}");
        assert_eq!(lk["result"]["holder"], "pid:remote-link1-pid-remote-test", "held in the asking machine's own name");
        let names: Vec<String> = serde_json::from_value(lk["result"]["names"].clone()).unwrap();
        let pcb = proj.join("board.kicad_pcb").to_string_lossy().into_owned();
        assert!(names.contains(&canonical::doc_lock(&pcb)), "the lock agents' kicad_edit gates on: {names:?}");
        let ul = serve(&hub, "link1", "kicad.unlock", &json!({"project":"p1","holder":"pid:remote-test"})).await;
        assert_eq!(ul["ok"], true, "{ul}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn push_applies_clean_save_detects_conflict_and_writes_labelled_copy() {
        let (_d, hub, proj) = hub_with_project("push").await;
        let base_sha = sha256_file(&proj.join("board.kicad_pcb")).unwrap();

        // 1. Clean save-back with matching baseSha256 succeeds
        let v2 = b"(kicad_pcb (version 2024) (track 1))";
        let v2_sha = sha256_bytes(v2);
        let r1 = serve(
            &hub,
            "link1",
            "kicad.push",
            &json!({
                "project":"p1",
                "files":[{"rel":"board.kicad_pcb","baseSha256":base_sha,"sha256":v2_sha,"data":base64::engine::general_purpose::STANDARD.encode(v2)}]
            }),
        )
        .await;
        assert_eq!(r1["ok"], true, "{r1}");
        assert_eq!(std::fs::read(proj.join("board.kicad_pcb")).unwrap(), v2);

        // 2. Concurrent edit with stale baseSha256 returns conflict and does NOT overwrite canonical file
        let v3 = b"(kicad_pcb (version 2024) (track 99))";
        let v3_sha = sha256_bytes(v3);
        let r2 = serve(
            &hub,
            "link1",
            "kicad.push",
            &json!({
                "project":"p1",
                "files":[{"rel":"board.kicad_pcb","baseSha256":base_sha,"sha256":v3_sha,"data":base64::engine::general_purpose::STANDARD.encode(v3)}]
            }),
        )
        .await;
        assert_eq!(r2["ok"], false, "{r2}");
        assert_eq!(r2["error"], "conflict");
        assert_eq!(r2["conflict"][0]["remoteSha256"], v2_sha);
        assert_eq!(std::fs::read(proj.join("board.kicad_pcb")).unwrap(), v2, "canonical file untouched");

        // 3. Explicit labelled copy saves conflict safely under copies/<label>/ without touching canonical
        let r3 = serve(
            &hub,
            "link1",
            "kicad.push",
            &json!({
                "project":"p1",
                "copyLabel":"laptop-edit-1",
                "files":[{"rel":"board.kicad_pcb","baseSha256":base_sha,"sha256":v3_sha,"data":base64::engine::general_purpose::STANDARD.encode(v3)}]
            }),
        )
        .await;
        assert_eq!(r3["ok"], true, "{r3}");
        assert_eq!(std::fs::read(proj.join("copies/laptop-edit-1/board.kicad_pcb")).unwrap(), v3);
        assert_eq!(std::fs::read(proj.join("board.kicad_pcb")).unwrap(), v2);
    }

    #[test]
    fn a_pull_never_overwrites_a_save_not_sent_yet() {
        let m = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<BTreeMap<_, _>>();
        let bases = m(&[("a.kicad_pcb", "1"), ("b.kicad_sch", "1"), ("c.kicad_sch", "1"), ("d.kicad_sym", "1"), ("gone.kicad_mod", "1")]);
        // a: the owner changed it; b: the person saved here; c: both; d: removed here; gone: removed there; new: made there
        let local = m(&[("a.kicad_pcb", "1"), ("b.kicad_sch", "2"), ("c.kicad_sch", "2"), ("gone.kicad_mod", "1")]);
        let remote = m(&[("a.kicad_pcb", "2"), ("b.kicad_sch", "1"), ("c.kicad_sch", "3"), ("d.kicad_sym", "1"), ("new.kicad_mod", "1")]);
        let plan: BTreeMap<String, Decision> = plan_pull(&bases, &local, &remote, Pull::Merge).into_iter().collect();
        assert_eq!(plan["a.kicad_pcb"], Decision::TakeRemote);
        assert_eq!(plan["b.kicad_sch"], Decision::PushLocal, "kept for the save-back");
        assert_eq!(plan["c.kicad_sch"], Decision::Conflict, "both changed: neither touched");
        assert_eq!(plan["d.kicad_sym"], Decision::TakeRemote, "a mirror never deletes canonical files: fetched again");
        assert_eq!(plan["gone.kicad_mod"], Decision::TakeRemote, "removed there, untouched here: removed here");
        assert_eq!(plan["new.kicad_mod"], Decision::TakeRemote);
        let reload: BTreeMap<String, Decision> = plan_pull(&bases, &local, &remote, Pull::Discard).into_iter().collect();
        assert!(reload.values().all(|d| *d == Decision::TakeRemote), "Reload remote copy takes the owner's every file: {reload:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_push_naming_a_base_that_moved_writes_nothing_even_for_its_other_files() {
        let (_d, hub, proj) = hub_with_project("allornone").await;
        let pcb0 = sha256_file(&proj.join("board.kicad_pcb")).unwrap();
        let enc = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let (pcb1, sch1) = (b"(kicad_pcb (version 2024) (x))".as_slice(), b"(kicad_sch (version 2024) (y))".as_slice());
        let r = serve(&hub, "link1", "kicad.push", &json!({"project":"p1","files":[
            {"rel":"board.kicad_pcb","baseSha256":pcb0,"sha256":sha256_bytes(pcb1),"data":enc(pcb1)},
            {"rel":"board.kicad_sch","baseSha256":"stale","sha256":sha256_bytes(sch1),"data":enc(sch1)}]})).await;
        assert_eq!(r["error"], "conflict", "{r}");
        assert_eq!(std::fs::read(proj.join("board.kicad_pcb")).unwrap(), b"(kicad_pcb (version 2024))", "the clean file was not written alone");
    }

    /// `locks_acquire` and `locks_release` on a table of one holder per name.
    pub fn all_or_none(g: &mut HashMap<String, String>, tool: &str, a: &Value) -> (bool, Value) {
        let (names, h) = (a["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()), a["holder"].as_str().unwrap().to_string());
        if tool == "locks_release" { for n in names { if g.get(&n) == Some(&h) { g.remove(&n); } } return (true, json!({"released": true})) }
        let names: Vec<String> = names.collect(); if let Some(n) = names.iter().find(|n| g.get(*n).is_some_and(|x| *x != h)) { return (true, json!({"held": false, "holder": g[n], "lock": n})) }
        for n in names { g.insert(n, h.clone()); } (true, json!({"held": true, "holder": h}))
    }
    /// A lock table with one holder per name, as agents' is: an agent holds the board's lock.
    struct Held(Mutex<std::collections::HashMap<String, String>>);
    impl crate::api::FarMcp for Held {
        fn serve<'a>(&'a self, _link: &'a str, _from: &'a str, tool: &'a str, a: &'a Value) -> Fut<'a, (bool, Value)> {
            Box::pin(async move {
                all_or_none(&mut self.0.lock().unwrap(), tool, a)
            })
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_save_from_another_machine_waits_for_the_agent_holding_the_board() {
        let (_d, hub, proj) = hub_with_project("locked").await;
        let pcb = proj.join("board.kicad_pcb");
        let held = Arc::new(Held(Default::default()));
        held.0.lock().unwrap().insert(canonical::doc_lock(&pcb.to_string_lossy()), "agent-t1".into());
        hub.set_far_mcp(held.clone());
        // the open: not held (the agent has the board), and nothing else is left taken
        let lk = serve(&hub, "link1", "kicad.lock", &json!({"project":"p1","holder":"p1-7"})).await;
        assert_eq!(lk["result"]["held"], false, "{lk}");
        assert_eq!(held.0.lock().unwrap().len(), 1, "a half-locked project is let go: {:?}", held.0.lock().unwrap());
        let v = b"(kicad_pcb (version 2024) (remote))";
        let push = json!({"project":"p1","holder":"p1-7","files":[{"rel":"board.kicad_pcb","baseSha256":sha256_file(&pcb).unwrap(),"sha256":sha256_bytes(v),"data":base64::engine::general_purpose::STANDARD.encode(v)}]});
        let r = serve(&hub, "link1", "kicad.push", &push).await;
        assert_eq!(r["error"], "locked", "{r}"); assert_eq!(r["lockedBy"], "agent-t1");
        assert_eq!(std::fs::read(&pcb).unwrap(), b"(kicad_pcb (version 2024))", "the agent's file is untouched");
        // the agent's turn ends: the same save lands, in the asking machine's name
        held.0.lock().unwrap().clear();
        let r = serve(&hub, "link1", "kicad.push", &push).await;
        assert_eq!(r["ok"], true, "{r}"); assert_eq!(std::fs::read(&pcb).unwrap(), v);
        assert!(held.0.lock().unwrap().values().all(|h| h == "pid:remote-link1-p1-7"), "{:?}", held.0.lock().unwrap());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_locked_board_is_not_replaced_however_many_files_there_are() {
        let (_d, hub, proj) = hub_with_project("manylocks").await;
        // more files beside the folder of the board than a list holds
        for i in 0..2100 { std::fs::write(proj.join(format!("f{i}.kicad_mod")), "x").unwrap() }
        std::fs::create_dir_all(proj.join("boards")).unwrap(); let pcb = proj.join("boards/main.kicad_pcb"); std::fs::write(&pcb, "agent's").unwrap();
        let held = Arc::new(Held(Default::default())); hub.set_far_mcp(held.clone());
        // and more boards than a list holds, all named before one more
        std::fs::create_dir_all(proj.join("a")).unwrap(); for i in 0..2100 { std::fs::write(proj.join(format!("a/{i}.kicad_sch")), "x").unwrap() }
        assert_eq!(doc_locks(&proj).await.len(), 2047, "with .backplane.json one list");
        // a board the list holds and one it does not, a sheet that agent is about to make, and the project file of a board that agent has
        std::fs::write(proj.join("boards/main.kicad_pro"), "agent's").unwrap(); let listed: Vec<String> = mirrorlist::listed(&proj, &LIST).0.into_iter().map(|f| f.0).collect();
        assert!(listed.contains(&"a/0.kicad_sch".to_string()) && !listed.contains(&"boards/main.kicad_pcb".to_string()));
        for (rel, base) in [("a/0.kicad_sch", sha256_bytes(b"x")), ("boards/main.kicad_pcb", sha256_bytes(b"agent's")), ("boards/new.kicad_sch", String::new()), ("boards/main.kicad_pro", sha256_bytes(b"agent's"))] {
            let doc = proj.join(rel); *held.0.lock().unwrap() = [(canonical::doc_lock(&proj.join(rel.replace("_pro", "_pcb")).to_string_lossy()), "agent-t1".to_string())].into();
            let before = std::fs::read(&doc).ok();
            let r = serve(&hub, "link1", "kicad.push", &json!({"project":"p1","holder":"p1-7","files":[{"rel":rel,"baseSha256":base,"sha256":sha256_bytes(b"remote"),"data":base64::engine::general_purpose::STANDARD.encode("remote")}]})).await;
            assert_eq!((r["error"].as_str(), r["lockedBy"].as_str(), std::fs::read(&doc).ok()), (Some("locked"), Some("agent-t1"), before), "{rel}: {r}");
        }
        // nobody has it: a push takes the lock of what it writes and no other
        held.0.lock().unwrap().clear(); let r = serve(&hub, "link1", "kicad.push", &json!({"project":"p1","holder":"p1-7","files":[{"rel":"a/0.kicad_sch","baseSha256":sha256_bytes(b"x"),"sha256":sha256_bytes(b"remote"),"data":base64::engine::general_purpose::STANDARD.encode("remote")}]})).await;
        assert_eq!((r["ok"].clone(), held.0.lock().unwrap().len()), (json!(true), 1), "{r}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_large_save_lands_from_staged_pieces_and_is_read_back_in_pieces() {
        let (_d, hub, proj) = hub_with_project("staged").await;
        let pcb = proj.join("board.kicad_pcb");
        let base = sha256_file(&pcb).unwrap();
        // larger than one /far/rpc request may carry
        let big: Vec<u8> = (0..700_000usize).map(|i| b"(kicad_pcb )"[i % 12]).collect();
        let sha = sha256_bytes(&big);
        let piece = crate::net::farblob::PIECE;
        let mut at = 0;
        while at < big.len() {
            let end = (at + piece).min(big.len());
            let r = crate::net::farblob::serve(&hub, "link1", "stage.put", &json!({"sha256": sha, "at": at, "total": big.len(), "data": base64::engine::general_purpose::STANDARD.encode(&big[at..end])})).await;
            assert_eq!(r["ok"], true, "{r}");
            at = end;
        }
        // staged by another link: not this push's bytes
        let other = serve(&hub, "link2", "kicad.push", &json!({"project":"p1","holder":"x","files":[{"rel":"board.kicad_pcb","baseSha256":base,"sha256":sha}]})).await;
        assert_eq!(other["ok"], false, "{other}");
        let r = serve(&hub, "link1", "kicad.push", &json!({"project":"p1","holder":"x","files":[{"rel":"board.kicad_pcb","baseSha256":base,"sha256":sha}]})).await;
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(std::fs::read(&pcb).unwrap(), big);
        assert!(crate::net::farblob::staged(&hub.cfg.home, "link1", &sha).is_none(), "used once, then let go");
        let got = crate::net::farblob::download_with(&json!({"project":"p1","rel":"board.kicad_pcb","sha256":sha}), &sha, big.len() as u64, |q| {
            let hub = hub.clone();
            async move { let v = serve(&hub, "link1", "kicad.blob", &q).await; if v["ok"] == true { Ok(v["result"].clone()) } else { Err(v["error"].to_string()) } }
        }).await.unwrap();
        assert_eq!(got, big);
    }

}
