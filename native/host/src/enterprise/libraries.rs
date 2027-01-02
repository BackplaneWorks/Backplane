//! `libraries.*` of the `enterprise` RPC: the organization's shared part library, kept on this computer as a KiCad library.
//!
//! The server holds the parts (`/v1/librarian`); this file fetches the released ones and their files, `kicad/remote_libs.rs` makes the library of them.
//! It is a copy in one direction: parts are added and released in the portal, where approval and history are.
//!
//! What stays when:
//! - Offline, or a sign-in that ended: the library stays and works, with the time it was last read. Nobody's open project loses its parts to a
//!   network or an expired session.
//! - Signed out here, another organization, or the organization says no (403): the files and the rows in KiCad's tables go. Parts already placed
//!   stay in their schematics and boards, as with any KiCad library.
//!
//! A sync is all or nothing per library: when a file does not arrive, the library that was there stays as it was.
use super::client::{self, Answer, State};
use super::policy::{self, Capability, PolicyState};
use super::{read_secrets, Enterprise, Secrets};
use crate::files::kicad::remote_libs::{self, InKicad, Placed, RemotePart};
use crate::hub::now_ms;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tokio::sync::Mutex;

/// The server lists at most this many parts per question, so a list this long may not be all.
const SERVER_PAGE: usize = 500;
const MAX_TEXT: u64 = 4 * 1024 * 1024;
const MAX_MODEL: u64 = 32 * 1024 * 1024;
/// How many files are fetched at once.
const LANES: usize = 6;

/// What is known about the library on disk (`library.json` beside it).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    url: String,
    slug: String,
    org: String,
    nick: String,
    /// When the server last answered with the whole list, in ms.
    synced_at: u64,
    /// The server had more parts than it lists.
    partial: bool,
    /// The rows were in KiCad's tables once (so a missing one was taken out by the person).
    in_tables: bool,
    parts: Vec<SavedPart>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedPart {
    id: String,
    /// Changes with the part: its files are fetched again only then.
    stamp: String,
    part_number: String,
    mpn: String,
    manufacturer: String,
    category: String,
    value: String,
    package: String,
    description: String,
    datasheet: String,
    version: u64,
    symbol: String,
    footprint: String,
    has_model: bool,
    /// The 3D model's own file name, "" without one.
    model_file: String,
    problem: String,
}

fn lock() -> &'static Mutex<()> { static L: OnceLock<Mutex<()>> = OnceLock::new(); L.get_or_init(Default::default) }
fn root(home: &Path) -> PathBuf { home.join("enterprise").join("libraries") }
/// One folder per organization and server, so two servers' `acme` never share files.
fn dir_of(home: &Path, s: &Secrets) -> PathBuf {
    use sha2::Digest;
    let h: String = sha2::Sha256::digest(s.url.as_bytes()).iter().take(4).map(|b| format!("{b:02x}")).collect();
    root(home).join(format!("{}-{h}", remote_libs::plain_name(&s.org_slug)))
}
fn load(dir: &Path) -> Option<Saved> { serde_json::from_str(&std::fs::read_to_string(dir.join("library.json")).ok()?).ok() }
fn save(dir: &Path, s: &Saved) -> Result<(), String> {
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    crate::ckpt::write_atomic(&dir.join("library.json"), &[text.as_bytes()]).map_err(|e| format!("The library could not be saved: {e}"))
}
fn tables(ent: &Enterprise) -> Option<PathBuf> {
    let info = ent.hub.info_now();
    let version = info["kicad.version"].as_str().unwrap_or("").to_string();
    remote_libs::tables_dir(&crate::files::kicad::libtables::config_root()?, &version)
}

pub(super) async fn op(ent: &Arc<Enterprise>, verb: &str, p: &Value) -> Answer {
    match verb {
        "get" => view(ent, p).await,
        "sync" => { let a = sync(ent, false).await; shown(ent, p, a).await }
        // the person took the library out of KiCad and wants it back
        "add_to_kicad" => { let a = sync(ent, true).await; shown(ent, p, a).await }
        "use_model" => use_model(ent, p).await,
        _ => Answer::error(format!("unknown enterprise op \"libraries.{verb}\"")),
    }
}

/// The organization's own policy, as it was last read, says this account may not read parts. A policy that could not be read is no such word:
/// then the library that is here stays (the server's answer to the list decides).
fn refused(home: &Path) -> Option<Answer> {
    match policy::state_for(home) {
        p @ PolicyState::Active(_) => p.check_capability(Capability::PartsRead).err().map(|d| Answer::of(State::NotAllowed, d.message)),
        _ => None,
    }
}

/// What is on disk, without asking the server; the first time, or when it is a while ago, a sync first.
async fn view(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    const FRESH_MS: u64 = 60_000;
    let Some(s) = read_secrets(&ent.hub.cfg.home) else { return sync(ent, false).await };
    let at = load(&dir_of(&ent.hub.cfg.home, &s)).map_or(0, |l| l.synced_at);
    let a = if now_ms().saturating_sub(at) < FRESH_MS { Answer::ok(Value::Null) } else { sync(ent, false).await };
    shown(ent, p, a).await
}

/// `a` with the library on disk as its data: also offline and when the sign-in ended, which `a` then says. Not when the organization said no.
async fn shown(ent: &Arc<Enterprise>, p: &Value, mut a: Answer) -> Answer {
    if matches!(a.state, State::NotAllowed | State::NotOffered) { return a }
    if let Some(no) = refused(&ent.hub.cfg.home) { return no }
    let Some(s) = read_secrets(&ent.hub.cfg.home) else { return a };
    let dir = dir_of(&ent.hub.cfg.home, &s);
    let Some(l) = load(&dir) else { return a };
    let in_kicad = match tables(ent) {
        Some(t) => {
            let (h, d, l) = (ent.hub.cfg.home.clone(), dir.clone(), l.clone());
            // only asked, never changed: `added_before` without `again` adds nothing
            tokio::task::spawn_blocking(move || remote_libs::add_rows(&t, &h, &d, &l.nick, &l.org, true, false)).await.ok().and_then(Result::ok).unwrap_or(InKicad::NoKicad)
        }
        None => InKicad::NoKicad,
    };
    // never there yet is not "taken out": the next sync puts it in
    let in_kicad = if in_kicad == InKicad::Removed && !l.in_tables { InKicad::NoKicad } else { in_kicad };
    a.fetched_at = l.synced_at;
    a.data = data(&l, in_kicad, p);
    a
}

fn data(l: &Saved, in_kicad: InKicad, p: &Value) -> Value {
    let words: Vec<String> = p["q"].as_str().unwrap_or("").to_lowercase().split_whitespace().map(String::from).collect();
    let hit = |x: &SavedPart| {
        let all = [&x.part_number, &x.mpn, &x.manufacturer, &x.category, &x.value, &x.package, &x.description].map(|s| s.to_lowercase()).join(" ");
        words.iter().all(|w| all.contains(w.as_str()))
    };
    let models = p["models"].as_bool().unwrap_or(false);
    let limit = p["limit"].as_u64().unwrap_or(200).clamp(1, 1000) as usize;
    let found: Vec<&SavedPart> = l.parts.iter().filter(|x| hit(x) && (!models || !x.model_file.is_empty())).collect();
    let rows: Vec<Value> = found.iter().take(limit).map(|x| json!({
        "id": x.id, "part_number": x.part_number, "mpn": x.mpn, "manufacturer": x.manufacturer, "category": x.category, "value": x.value, "package": x.package,
        "description": x.description, "datasheet": x.datasheet, "version": x.version, "symbol": x.symbol, "footprint": x.footprint, "has_model": x.has_model,
        "model_file": x.model_file, "problem": x.problem,
    })).collect();
    json!({
        "org": l.org, "nick": l.nick, "in_kicad": in_kicad.as_str(), "partial": l.partial,
        "total": l.parts.len(), "found": found.len(), "problems": l.parts.iter().filter(|x| !x.problem.is_empty()).count(), "parts": rows,
    })
}

// ---- sync ----

/// Called every few minutes, and after a sign-in or a sign-out.
pub(super) async fn tick(ent: &Arc<Enterprise>) {
    if crate::copy::on() { return }
    let _ = sync(ent, false).await;
}

async fn sync(ent: &Arc<Enterprise>, again: bool) -> Answer {
    let _one = lock().lock().await;
    let home = ent.hub.cfg.home.clone();
    let Some(s) = read_secrets(&home) else {
        remove_others(ent, None).await;
        // the client's own words for it
        return client::get(ent, "/v1/librarian/parts").await;
    };
    if s.org_slug.is_empty() {
        // whose library this account may see is not known, so an earlier account's does not stay
        remove_others(ent, None).await;
        return Answer::error("Backplane does not know your organization yet. It tries again in a few minutes.");
    }
    let dir = dir_of(&home, &s);
    remove_others(ent, Some(&dir)).await;
    if let Some(no) = refused(&home) { remove(ent, &dir).await; return no }
    let old = load(&dir).unwrap_or_default();
    let (list, partial) = match list(ent).await {
        Ok(v) => v,
        Err(a) => {
            // no longer theirs to have; anything else keeps what is here
            if a.state == State::NotAllowed { remove(ent, &dir).await }
            return a;
        }
    };
    let (mut parts, saved) = match fetch_all(ent, &s, &dir, &list, &old).await { Ok(v) => v, Err(a) => return a };
    // the sign-in changed while files were on their way: they are the other account's, also within one organization
    if read_secrets(&home).map(|n| (n.url, n.token)) != Some((s.url.clone(), s.token.clone())) { return Answer::error("The account changed during the sync. Sync again.") }
    if let Some(no) = refused(&home) { remove(ent, &dir).await; return no }
    let tables = tables(ent);
    let org = if s.org_name.is_empty() { s.org_slug.clone() } else { s.org_name.clone() };
    let mut l = Saved { url: s.url.clone(), slug: s.org_slug.clone(), nick: remote_libs::nickname(&s.org_slug), org, synced_at: now_ms(), partial, in_tables: old.in_tables, parts: saved };
    let done = tokio::task::spawn_blocking(move || -> Result<(bool, Saved), String> {
        for (p, s) in parts.iter_mut().zip(&l.parts) { read_files(&dir, s, p) }
        let b = remote_libs::build(&l.nick, &parts);
        for (s, Placed { symbol, footprint, model, problem }) in l.parts.iter_mut().zip(b.placed.clone()) { (s.symbol, s.footprint, s.has_model, s.problem) = (symbol, footprint, model, problem) }
        let changed = remote_libs::write(&dir, &l.nick, &b).map_err(|e| format!("The library could not be saved: {e}"))?;
        // what is on disk is recorded before KiCad is told, so a failure there is mended at the next sync and never leaves rows nobody knows
        save(&dir, &l)?;
        prune(&dir, &l);
        if let Some(t) = tables {
            if remote_libs::add_rows(&t, &home, &dir, &l.nick, &format!("{} shared parts", l.org), l.in_tables, again)? == InKicad::Yes && !l.in_tables { l.in_tables = true; save(&dir, &l)? }
        }
        Ok((changed, l))
    }).await.unwrap_or_else(|_| Err("The sync stopped.".into()));
    match done {
        Ok((changed, _)) => {
            if changed || again { ent.hub.push_all(&json!({"t": "enterprise"})); }
            Answer::ok(Value::Null)
        }
        Err(e) => Answer::error(e),
    }
}

/// The released parts, and whether the server may have more.
async fn list(ent: &Arc<Enterprise>) -> Result<(Vec<Value>, bool), Answer> {
    const PARTS: &str = "/v1/librarian/parts?lifecycle=released";
    let a = client::get(ent, PARTS).await;
    if !a.is_ok() { return Err(a) }
    let Value::Array(first) = a.data else { return Err(Answer::error("The Enterprise server sent a part list that could not be read.")) };
    if first.len() < SERVER_PAGE { return Ok((first, false)) }
    // more than one answer holds: category by category
    let cats = client::get(ent, "/v1/librarian/categories").await;
    if !cats.is_ok() { return Err(cats) }
    let (mut all, mut partial): (BTreeMap<String, Value>, bool) = Default::default();
    for p in first { all.insert(p["id"].as_str().unwrap_or("").into(), p); }
    for c in cats.data.as_array().into_iter().flatten() {
        let Some(name) = c["name"].as_str() else { continue };
        // `item`, not `get`: hundreds of full lists are not worth remembering
        let a = client::item(ent, &format!("{PARTS}&{}", crate::google::oauth::pair("category", name))).await;
        if !a.is_ok() { return Err(a) }
        let some = a.data.as_array().cloned().unwrap_or_default();
        partial |= some.len() >= SERVER_PAGE;
        for p in some { all.insert(p["id"].as_str().unwrap_or("").into(), p); }
    }
    Ok((all.into_values().collect(), partial))
}

fn st(v: &Value, k: &str) -> String { v[k].as_str().unwrap_or("").to_string() }
fn stamp(v: &Value) -> String { format!("{}|{}", v["version"], st(v, "updatedAt")) }
fn file(dir: &Path, id: &str, kind: &str) -> PathBuf { dir.join("files").join(id).join(kind) }

/// The files of every part that changed, fetched into `dir/files/<id>/`; the parts' own facts beside them.
async fn fetch_all(ent: &Arc<Enterprise>, s: &Secrets, dir: &Path, list: &[Value], old: &Saved) -> Result<(Vec<RemotePart>, Vec<SavedPart>), Answer> {
    use futures_util::StreamExt;
    let known: BTreeMap<&str, &SavedPart> = old.parts.iter().map(|p| (p.id.as_str(), p)).collect();
    let (mut parts, mut saved) = (vec![], vec![]);
    for v in list {
        let id = match client::id(v, "id") { Ok(id) => id.to_string(), Err(_) => continue };
        // the model's name is in the part's file list (servers without one have no model files)
        let model_file = v["files"].as_array().into_iter().flatten().find(|f| f["kind"] == "model_3d").map(|f| remote_libs::plain_name(&st(f, "name"))).unwrap_or_default();
        saved.push(SavedPart {
            stamp: stamp(v), part_number: st(v, "partNumber"), mpn: st(v, "mpn"), manufacturer: st(v, "manufacturer"), category: st(v, "category"), value: st(v, "value"),
            package: st(v, "packageName"), description: st(v, "description"), datasheet: st(v, "datasheetUrl"), version: v["version"].as_u64().unwrap_or(0), model_file, id, ..Default::default()
        });
        parts.push(RemotePart {
            part_number: st(v, "partNumber"), mpn: st(v, "mpn"), manufacturer: st(v, "manufacturer"), category: st(v, "category"), value: st(v, "value"), description: st(v, "description"),
            datasheet: st(v, "datasheetUrl"), lifecycle: st(v, "lifecycle"), version: v["version"].as_u64().unwrap_or(0), footprint_ref: st(v, "footprintRef"),
            in_bom: !v["excludeFromBom"].as_bool().unwrap_or(false), on_board: !v["excludeFromBoard"].as_bool().unwrap_or(false),
            attributes: v["attributes"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect(),
            ..Default::default()
        });
    }
    let mut want = vec![];
    for p in &saved {
        if known.get(p.id.as_str()).is_some_and(|k| k.stamp == p.stamp) && file(dir, &p.id, "done").is_file() { continue }
        want.push((p.id.clone(), !p.model_file.is_empty()));
    }
    let slug = s.org_slug.clone();
    let got: Vec<Result<(), Answer>> = futures_util::stream::iter(want.into_iter().map(|(id, model)| {
        let (ent, slug, dir) = (ent.clone(), slug.clone(), dir.to_path_buf());
        async move { fetch_part(&ent, &slug, &dir, &id, model).await }
    })).buffer_unordered(LANES).collect().await;
    for r in got { r? }
    Ok((parts, saved))
}

async fn fetch_part(ent: &Arc<Enterprise>, slug: &str, dir: &Path, id: &str, model: bool) -> Result<(), Answer> {
    let at = file(dir, id, "");
    let disk = |e: std::io::Error| Answer::error(format!("The library could not be saved: {e}"));
    use crate::plat::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&at).map_err(disk)?;
    // gone first: a fetch that stops halfway is done again, never taken for whole
    let _ = std::fs::remove_file(at.join("done"));
    let slug = remote_libs::plain_name(slug);
    for (kind, max) in [("symbol_kicad", MAX_TEXT), ("footprint_kicad", MAX_TEXT), ("model_3d", MAX_MODEL)] {
        let to = at.join(kind);
        if kind == "model_3d" && !model { let _ = std::fs::remove_file(&to); continue }
        let a = client::file(ent, &format!("/v1/httplib/{slug}/artifacts/{id}/{kind}"), &to, max).await;
        match (a.state, a.http) {
            (State::Ok, _) => {}
            // this part has no such file
            (_, 404) => { let _ = std::fs::remove_file(&to); }
            _ => return Err(a),
        }
    }
    std::fs::write(at.join("done"), "").map_err(disk)
}

fn read_files(dir: &Path, s: &SavedPart, p: &mut RemotePart) {
    p.symbol = std::fs::read_to_string(file(dir, &s.id, "symbol_kicad")).ok();
    p.footprint = std::fs::read_to_string(file(dir, &s.id, "footprint_kicad")).ok();
    if !s.model_file.is_empty() { p.model = std::fs::read(file(dir, &s.id, "model_3d")).ok().map(|b| (s.model_file.clone(), b)); }
}

/// The files of parts that are not in the library any more.
fn prune(dir: &Path, l: &Saved) {
    for e in std::fs::read_dir(dir.join("files")).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if !l.parts.iter().any(|p| p.id == n) { let _ = std::fs::remove_dir_all(e.path()); }
    }
}

// ---- gone ----

/// Every library here but `keep`'s: the account that could read it is not signed in any more.
async fn remove_others(ent: &Arc<Enterprise>, keep: Option<&Path>) {
    let all: Vec<PathBuf> = std::fs::read_dir(root(&ent.hub.cfg.home)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| Some(p.as_path()) != keep).collect();
    for d in all { remove(ent, &d).await }
}

async fn remove(ent: &Arc<Enterprise>, dir: &Path) {
    // without the record it is not a library this file made
    let Some(l) = load(dir) else { return };
    let (tables, home, dir) = (tables(ent), ent.hub.cfg.home.clone(), dir.to_path_buf());
    let r = tokio::task::spawn_blocking(move || -> Result<(), String> {
        // the rows first: while the folder is there the next try still knows them
        if let Some(t) = tables { remote_libs::remove_rows(&t, &home, &dir, &l.nick)? }
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())
    }).await;
    if let Ok(Err(e)) = r { eprintln!("enterprise: a shared library could not be taken off this computer yet: {e}"); }
    ent.hub.push_all(&json!({"t": "enterprise"}));
}

// ---- mechanical ----

/// Put a part's 3D model in a project's `mech/library/`, where the Mechanical tab and its picker find it: a copy, so the project stays whole for
/// someone without the library. `data` is `{file}`, relative to the project.
async fn use_model(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    let id = match client::id(p, "id") { Ok(i) => i.to_string(), Err(a) => return a };
    let home = ent.hub.cfg.home.clone();
    let Some(s) = read_secrets(&home) else { return client::get(ent, "/v1/librarian/parts").await };
    // the `enterprise` RPC itself is open (signing in goes through it), so what writes here asks the policy itself
    for c in [Capability::PartsRead, Capability::ToolsFilesWrite] {
        if let Err(d) = policy::check_capability(&home, c) { return Answer::of(State::NotAllowed, d.message) }
    }
    let dir = dir_of(&home, &s);
    let Some(part) = load(&dir).and_then(|l| l.parts.into_iter().find(|x| x.id == id)) else { return Answer::error("This part is not in the library on this computer.") };
    if part.model_file.is_empty() { return Answer::error("This part has no 3D model.") }
    let Some(to) = crate::files::pane_root(&ent.hub, p["thread"].as_str().unwrap_or("")).await else { return Answer::error("Open a project first.") };
    let ext = part.model_file.rsplit('.').next().unwrap_or("step").to_ascii_lowercase();
    let rel = format!("mech/library/{}.{ext}", remote_libs::plain_name(&part.part_number));
    let from = file(&dir, &id, "model_3d");
    let dest = to.join(&rel);
    let r = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let bytes = std::fs::read(from).map_err(|_| "The 3D model is not on this computer yet. Sync the library.".to_string())?;
        match std::fs::read(&dest) {
            Ok(have) if have == bytes => return Ok(()),
            // the same part's newer model replaces the older; the project's history keeps that one
            _ => {}
        }
        crate::ckpt::write_atomic(&dest, &[&bytes]).map_err(|e| format!("The 3D model could not be saved in the project: {e}"))
    }).await.unwrap_or_else(|_| Err("The copy stopped.".into()));
    match r { Ok(()) => Answer::ok(json!({"file": rel})), Err(e) => Answer::error(e) }
}

#[cfg(test)]
#[path = "libraries_tests.rs"]
mod tests;
