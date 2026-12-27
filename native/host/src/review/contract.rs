//! Versioned milestone verification contracts (`.backplane/contract.json`):
//! lets an orchestrator record machine-verifiable assertions per milestone (including multi-board
//! `project` subpaths and SolidCraft `mechanical/` CAD checks), amend the contract with an audited
//! version bump (`v1` -> `v2` ...) without restarting the thread, and ask the hub to evaluate those
//! gates deterministically (`contract_check`) using `review`, `gerber_verify`, and `solidcraft::catalog`.
use super::{resolve_subproject, FILE as REVIEW_FILE};
use crate::hub::Hub;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

pub const CONTRACT_FILE: &str = ".backplane/contract.json";
pub const TOOL_AMEND: &str = "contract_amend";
pub const TOOL_CHECK: &str = "contract_check";

pub const ASSERTION_KINDS: &[&str] = &[
    "review_clean",
    "gerber_certified",
    "cad_catalog_clean",
    "files_exist",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Contract {
    pub version: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub milestones: Vec<Milestone>,
    #[serde(default)]
    pub history: Vec<Amendment>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Amendment {
    pub version: u32,
    pub reason: String,
    pub at: u64,
    #[serde(default)]
    pub milestones: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Milestone {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub stage: String,
    /// Optional relative subproject path (e.g. `hardware/wearable/native`) for multi-board repos.
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub assertions: Vec<Assertion>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Assertion {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub description: String,
    /// Overrides the milestone's `project` subpath when set.
    #[serde(default)]
    pub project: String,
    /// Optional relative path (e.g. Gerber folder, CAD subfolder, or required file).
    #[serde(default)]
    pub path: String,
    /// Required relative file paths for `files_exist`.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Optional source filter for `review_clean` (e.g. `["erc", "drc", "fab", "bom", "outputs"]`).
    #[serde(default)]
    pub sources: Vec<String>,
    /// Optional minimum valid CAD design count for `cad_catalog_clean` (default 1).
    #[serde(default)]
    pub min_designs: Option<usize>,
}

pub fn amend_def() -> Value {
    json!({
        "name": TOOL_AMEND,
        "description": "Create or amend the project's versioned milestone verification contract (.backplane/contract.json) without resetting the orchestration thread. Bumps the contract version (v1 -> v2 -> ...) and records an audited amendment entry. Supports multi-board subproject targeting (`project`) and deterministic hub-run assertions (`review_clean`, `gerber_certified`, `cad_catalog_clean`, `files_exist`).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": {"type": "string", "description": "Optional project/contract title."},
                "reason": {"type": "string", "description": "Required when amending an existing contract (v2+): why the contract changed."},
                "mode": {"type": "string", "enum": ["merge", "replace"], "description": "merge (default): upsert milestones by id; replace: replace the milestone list."},
                "milestones": {
                    "type": "array",
                    "description": "Milestones to create or update: [{id, title, stage?, project?, assertions: [{id, kind, description?, project?, path?, paths?, sources?, min_designs?}]}].",
                    "items": {"type": "object"}
                }
            },
            "required": ["milestones"]
        }
    })
}

pub fn check_def() -> Value {
    json!({
        "name": TOOL_CHECK,
        "description": "Deterministically evaluate the hub-verifiable assertions in .backplane/contract.json for one milestone or the whole contract, targeting each milestone's board/subproject (`project`) and CAD catalog (`mech/` or `mechanical/`).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "milestone": {"type": "string", "description": "Optional milestone id (e.g. M3) to check; omit to check all milestones."},
                "fresh": {"type": "boolean", "description": "When true, run a fresh design_review for each `review_clean` assertion instead of reading the latest saved .backplane/design-review.json (default false)."},
                "scope": {"type": "string", "enum": ["save", "full", "order"], "description": "design_review scope when `fresh` is true or no saved review exists (default save)."}
            },
            "required": []
        },
        "annotations": {"readOnlyHint": true, "destructiveHint": false}
    })
}

fn validate_rel_path(raw: &str, field: &str) -> Result<String, String> {
    let clean = raw.trim().replace('\\', "/");
    let clean = clean.trim_start_matches("./").trim_end_matches('/').to_string();
    if clean.is_empty() {
        return Ok(String::new());
    }
    if clean.contains('\0') || clean.starts_with('/') || clean.contains(':') {
        return Err(format!("{field} must be a relative path inside the project: {raw:?}"));
    }
    for comp in Path::new(&clean).components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            _ => return Err(format!("{field} must not traverse outside the project: {raw:?}")),
        }
    }
    Ok(clean)
}

fn validate_milestone(m: &mut Milestone) -> Result<(), String> {
    m.id = m.id.trim().to_string();
    m.title = m.title.trim().to_string();
    m.stage = m.stage.trim().to_ascii_lowercase();
    if m.id.is_empty() {
        return Err("each milestone needs a non-empty id".into());
    }
    if m.title.is_empty() {
        return Err(format!("milestone {} needs a non-empty title", m.id));
    }
    m.project = validate_rel_path(&m.project, "milestone.project")?;
    let mut seen = HashSet::new();
    for a in &mut m.assertions {
        a.id = a.id.trim().to_string();
        a.kind = a.kind.trim().to_ascii_lowercase();
        if a.id.is_empty() {
            return Err(format!("milestone {} has an assertion with an empty id", m.id));
        }
        if !seen.insert(a.id.clone()) {
            return Err(format!("milestone {} has duplicate assertion id {}", m.id, a.id));
        }
        if !ASSERTION_KINDS.contains(&a.kind.as_str()) {
            return Err(format!(
                "assertion {} has unsupported kind {:?} (expected one of: {})",
                a.id,
                a.kind,
                ASSERTION_KINDS.join(", ")
            ));
        }
        a.project = validate_rel_path(&a.project, "assertion.project")?;
        a.path = validate_rel_path(&a.path, "assertion.path")?;
        let mut clean_paths = Vec::with_capacity(a.paths.len());
        for p in &a.paths {
            let norm = validate_rel_path(p, "assertion.paths")?;
            if !norm.is_empty() {
                clean_paths.push(norm);
            }
        }
        a.paths = clean_paths;
        if a.kind == "files_exist" && a.path.is_empty() && a.paths.is_empty() {
            return Err(format!("files_exist assertion {} needs path or paths", a.id));
        }
        a.sources = a
            .sources
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
    }
    Ok(())
}

pub fn load(root: &Path) -> Result<Option<Contract>, String> {
    let f = root.join(CONTRACT_FILE);
    if !f.exists() {
        return Ok(None);
    }
    if std::fs::symlink_metadata(&f).is_ok_and(|md| md.file_type().is_symlink()) {
        return Err("refusing to read contract through a symlink".into());
    }
    let raw = std::fs::read_to_string(&f).map_err(|e| format!("could not read {CONTRACT_FILE}: {e}"))?;
    let c: Contract = serde_json::from_str(&raw).map_err(|e| format!("invalid {CONTRACT_FILE}: {e}"))?;
    Ok(Some(c))
}

fn save(root: &Path, c: &Contract) -> Result<(), String> {
    if crate::copy::on() {
        return Err(crate::copy::HOME_ONLY.into());
    }
    let dir = root.join(".backplane");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let f = root.join(CONTRACT_FILE);
    if std::fs::symlink_metadata(&f).is_ok_and(|md| md.file_type().is_symlink()) {
        return Err("refusing to write contract through a symlink".into());
    }
    let tmp = dir.join(format!("contract.{}.{}.tmp", std::process::id(), crate::hub::now_ms()));
    let txt = serde_json::to_string_pretty(c).map_err(|e| e.to_string())? + "\n";
    if let Err(e) = std::fs::write(&tmp, txt) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = crate::plat::fs::rename(&tmp, &f) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

/// Create (`v1`) or amend (`v2+`) `.backplane/contract.json` atomically with an audit trail.
pub fn amend(root: &Path, a: &Value, now: u64) -> Result<Value, String> {
    let incoming_val = a
        .get("milestones")
        .filter(|v| v.is_array())
        .ok_or_else(|| "milestones must be a JSON array".to_string())?;
    let mut incoming: Vec<Milestone> =
        serde_json::from_value(incoming_val.clone()).map_err(|e| format!("invalid milestones: {e}"))?;
    if incoming.is_empty() {
        return Err("milestones cannot be empty".into());
    }
    let mut seen_ms = HashSet::new();
    for m in &mut incoming {
        validate_milestone(m)?;
        if !seen_ms.insert(m.id.clone()) {
            return Err(format!("duplicate milestone id {}", m.id));
        }
    }
    let mut contract = load(root)?.unwrap_or_default();
    let reason = a.get("reason").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if contract.version > 0 && reason.is_empty() {
        return Err("reason is required when amending an existing contract (v2+)".into());
    }
    let mode = a.get("mode").and_then(Value::as_str).unwrap_or("merge");
    if !matches!(mode, "merge" | "replace") {
        return Err(format!("unsupported mode {mode:?} (expected merge or replace)"));
    }
    if let Some(title) = a.get("title").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        contract.title = title.to_string();
    }
    let touched: Vec<String> = incoming.iter().map(|m| m.id.clone()).collect();
    if mode == "replace" || contract.milestones.is_empty() {
        contract.milestones = incoming;
    } else {
        for m in incoming {
            if let Some(slot) = contract.milestones.iter_mut().find(|x| x.id == m.id) {
                *slot = m;
            } else {
                contract.milestones.push(m);
            }
        }
    }
    contract.version += 1;
    contract.history.push(Amendment {
        version: contract.version,
        reason: if reason.is_empty() { "initial contract".into() } else { reason },
        at: now,
        milestones: touched,
    });
    save(root, &contract)?;
    Ok(json!({
        "version": contract.version,
        "title": contract.title,
        "milestones": contract.milestones.iter().map(|m| json!({"id": m.id, "title": m.title, "project": m.project, "assertions": m.assertions.len()})).collect::<Vec<_>>(),
        "history_len": contract.history.len(),
        "written": CONTRACT_FILE,
    }))
}

/// Evaluate a `review_clean` assertion against a saved or fresh `design-review.json`.
pub fn eval_review_json(run: &Value, sources: &[String]) -> (bool, String) {
    let not_run: Vec<&str> = run["not_run"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|line| {
            sources.is_empty()
                || sources.iter().any(|src| line.to_ascii_lowercase().starts_with(src))
        })
        .collect();
    if !not_run.is_empty() {
        return (false, format!("required checks did not run: {}", not_run.join("; ")));
    }
    let errors: Vec<String> = run["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["severity"] == "error")
        .filter(|f| {
            sources.is_empty()
                || f["source"]
                    .as_str()
                    .is_some_and(|s| sources.iter().any(|want| want == s))
        })
        .map(|f| {
            format!(
                "[{}] {}",
                f["source"].as_str().unwrap_or("review"),
                f["title"].as_str().unwrap_or("error")
            )
        })
        .collect();
    if errors.is_empty() {
        let scope = run["scope"].as_str().unwrap_or("unknown");
        let filter = if sources.is_empty() {
            "all sources".into()
        } else {
            sources.join(", ")
        };
        (true, format!("0 must-change errors across {filter} (scope: {scope})"))
    } else {
        let sample: Vec<&str> = errors.iter().take(5).map(String::as_str).collect();
        (
            false,
            format!("{} must-change error(s): {}", errors.len(), sample.join("; ")),
        )
    }
}

/// Evaluate a `cad_catalog_clean` assertion against `solidcraft::catalog::scan_with`.
pub fn eval_cad_catalog(target: &Path, path_prefix: &str, min_designs: usize) -> (bool, String) {
    let cat = crate::solidcraft::catalog::scan_with(target, true);
    let prefix = path_prefix.trim().trim_end_matches('/');
    let matching: Vec<_> = cat
        .entries
        .iter()
        .filter(|e| prefix.is_empty() || e.rel == prefix || e.rel.starts_with(&format!("{prefix}/")))
        .collect();
    let broken: Vec<String> = matching
        .iter()
        .filter(|e| e.role == crate::solidcraft::catalog::Role::Broken)
        .map(|e| format!("{} ({})", e.rel, e.error))
        .collect();
    let bad_links: Vec<String> = matching
        .iter()
        .filter(|e| e.missing() > 0 || e.stale() > 0)
        .map(|e| format!("{} ({} missing, {} stale)", e.rel, e.missing(), e.stale()))
        .collect();
    let valid_count = matching
        .iter()
        .filter(|e| {
            matches!(
                e.role,
                crate::solidcraft::catalog::Role::Assembly
                    | crate::solidcraft::catalog::Role::SubAssembly
                    | crate::solidcraft::catalog::Role::Part
                    | crate::solidcraft::catalog::Role::Model
            )
        })
        .count();
    if !broken.is_empty() {
        return (false, format!("broken CAD designs: {}", broken.join("; ")));
    }
    if !bad_links.is_empty() {
        return (false, format!("missing or stale CAD links: {}", bad_links.join("; ")));
    }
    if valid_count < min_designs {
        return (
            false,
            format!("found {valid_count} valid CAD design(s), expected at least {min_designs}"),
        );
    }
    (true, format!("{valid_count} valid CAD design(s), 0 broken, 0 missing/stale links"))
}

/// Evaluate a `files_exist` assertion safely inside `target`.
pub fn eval_files_exist(target: &Path, path: &str, paths: &[String]) -> (bool, String) {
    let Ok(canon_root) = crate::plat::fs::canonicalize(target) else {
        return (false, "target folder does not exist".into());
    };
    let mut want: Vec<&str> = paths.iter().map(String::as_str).collect();
    if !path.is_empty() && !want.contains(&path) {
        want.push(path);
    }
    let mut missing = Vec::new();
    for rel in &want {
        let Ok(clean) = validate_rel_path(rel, "files_exist") else {
            missing.push(format!("{rel} (invalid path)"));
            continue;
        };
        let p = target.join(&clean);
        match crate::plat::fs::canonicalize(&p) {
            Ok(c) if c.starts_with(&canon_root) && c.exists() => {}
            _ => missing.push(clean),
        }
    }
    if missing.is_empty() {
        (true, format!("all {} required file(s) present", want.len()))
    } else {
        (false, format!("missing: {}", missing.join(", ")))
    }
}

fn target_for(root: &Path, milestone_proj: &str, assertion_proj: &str) -> Result<(String, PathBuf), String> {
    let rel = if !assertion_proj.is_empty() {
        assertion_proj
    } else {
        milestone_proj
    };
    let path = resolve_subproject(root, (!rel.is_empty()).then_some(rel))?;
    Ok((rel.to_string(), path))
}

/// Evaluate one milestone (or every milestone) in `.backplane/contract.json`.
pub async fn check(
    hub: &Arc<Hub>,
    root: &Path,
    milestone: Option<&str>,
    fresh: bool,
    scope: &str,
) -> Result<Value, String> {
    let r_load = root.to_path_buf();
    let contract = tokio::task::spawn_blocking(move || load(&r_load))
        .await
        .map_err(|_| "failed to read contract".to_string())??
        .ok_or_else(|| format!("no contract found at {CONTRACT_FILE}; create one with {TOOL_AMEND}"))?;
    let selected: Vec<&Milestone> = match milestone.map(str::trim).filter(|s| !s.is_empty()) {
        Some(want) => {
            let m = contract
                .milestones
                .iter()
                .find(|m| m.id == want)
                .ok_or_else(|| format!("milestone {want:?} not found in contract v{}", contract.version))?;
            vec![m]
        }
        None => contract.milestones.iter().collect(),
    };
    let mut ms_results = Vec::with_capacity(selected.len());
    let mut failed_ids = Vec::new();
    for m in selected {
        let mut a_results = Vec::with_capacity(m.assertions.len());
        let mut m_passed = true;
        for a in &m.assertions {
            let (proj_rel, target) = match target_for(root, &m.project, &a.project) {
                Ok(v) => v,
                Err(e) => {
                    m_passed = false;
                    failed_ids.push(a.id.clone());
                    a_results.push(json!({"id": a.id, "kind": a.kind, "project": a.project, "passed": false, "detail": e}));
                    continue;
                }
            };
            let (passed, detail) = match a.kind.as_str() {
                "review_clean" => {
                    let saved = if fresh {
                        None
                    } else {
                        let t = target.clone();
                        tokio::task::spawn_blocking(move || {
                            std::fs::read_to_string(t.join(REVIEW_FILE))
                                .ok()
                                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                        })
                        .await
                        .ok()
                        .flatten()
                    };
                    let run = match saved {
                        Some(v) => Ok(v),
                        None => super::run(hub, &target, scope).await,
                    };
                    match run {
                        Ok(v) => eval_review_json(&v, &a.sources),
                        Err(e) => (false, format!("design review failed: {e}")),
                    }
                }
                "gerber_certified" => {
                    let p = (!a.path.is_empty()).then_some(a.path.as_str());
                    match super::verify_gerbers(hub, &target, p, None, None).await {
                        Ok(v) => {
                            let verdict = v["verdict"].as_str().unwrap_or("unknown");
                            let shorts = v["shorts"].as_array().map_or(0, Vec::len);
                            let opens = v["opens"].as_array().map_or(0, Vec::len);
                            if verdict == "certified" && shorts == 0 && opens == 0 {
                                (true, format!("certified ({})", v["set"].as_str().unwrap_or("")))
                            } else {
                                (
                                    false,
                                    format!(
                                        "verdict={verdict}, shorts={shorts}, opens={opens}{}",
                                        v["reason"]
                                            .as_str()
                                            .map(|r| format!(" ({r})"))
                                            .unwrap_or_default()
                                    ),
                                )
                            }
                        }
                        Err(e) => (false, e),
                    }
                }
                "cad_catalog_clean" => {
                    let t = target.clone();
                    let p = a.path.clone();
                    let min_d = a.min_designs.unwrap_or(1);
                    tokio::task::spawn_blocking(move || eval_cad_catalog(&t, &p, min_d))
                        .await
                        .unwrap_or_else(|_| (false, "CAD catalog scan failed".into()))
                }
                "files_exist" => {
                    let t = target.clone();
                    let p = a.path.clone();
                    let ps = a.paths.clone();
                    tokio::task::spawn_blocking(move || eval_files_exist(&t, &p, &ps))
                        .await
                        .unwrap_or_else(|_| (false, "file existence check failed".into()))
                }
                other => (false, format!("unsupported assertion kind {other:?}")),
            };
            if !passed {
                m_passed = false;
                failed_ids.push(a.id.clone());
            }
            a_results.push(json!({
                "id": a.id,
                "kind": a.kind,
                "project": proj_rel,
                "passed": passed,
                "detail": detail,
            }));
        }
        ms_results.push(json!({
            "id": m.id,
            "title": m.title,
            "stage": m.stage,
            "project": m.project,
            "passed": m_passed,
            "assertions": a_results,
        }));
    }
    Ok(json!({
        "version": contract.version,
        "title": contract.title,
        "passed": failed_ids.is_empty(),
        "failed_ids": failed_ids,
        "milestones": ms_results,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amend_creates_v1_and_audits_v2_amendment_without_losing_history() {
        let root = crate::plat::tmp::dir("contract-amend");
        let v1 = amend(
            &root,
            &json!({
                "title": "Dual-board wearable",
                "milestones": [
                    {
                        "id": "M1",
                        "title": "Wearable PCB",
                        "stage": "layout",
                        "project": "hardware/wearable/native",
                        "assertions": [
                            {"id": "VAL-PCB-001", "kind": "review_clean", "sources": ["erc", "drc"]}
                        ]
                    }
                ]
            }),
            100,
        )
        .unwrap();
        assert_eq!(v1["version"], 1);
        assert_eq!(v1["history_len"], 1);

        // v2 without reason is refused
        let missing_reason = amend(
            &root,
            &json!({
                "milestones": [
                    {"id": "M2", "title": "Dock PCB", "project": "hardware/dock/native", "assertions": []}
                ]
            }),
            200,
        );
        assert!(missing_reason.is_err());

        // v2 merge preserves M1 and appends M2 + audit history
        let v2 = amend(
            &root,
            &json!({
                "reason": "Add charging dock board milestone",
                "milestones": [
                    {
                        "id": "M2",
                        "title": "Dock PCB",
                        "stage": "layout",
                        "project": "hardware/dock/native",
                        "assertions": [
                            {"id": "VAL-DOCK-001", "kind": "review_clean", "sources": ["drc", "bom"]}
                        ]
                    }
                ]
            }),
            200,
        )
        .unwrap();
        assert_eq!(v2["version"], 2);
        assert_eq!(v2["history_len"], 2);

        let loaded = load(&root).unwrap().unwrap();
        assert_eq!(loaded.version, 2);
        assert_eq!(loaded.milestones.len(), 2);
        assert_eq!(loaded.milestones[0].id, "M1");
        assert_eq!(loaded.milestones[1].id, "M2");
        assert_eq!(loaded.history[1].reason, "Add charging dock board milestone");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn eval_review_json_filters_by_source_and_flags_not_run() {
        let run = json!({
            "scope": "full",
            "verdict": "issues",
            "not_run": [],
            "findings": [
                {"source": "bom", "severity": "error", "title": "R1 missing MPN"},
                {"source": "drc", "severity": "warning", "title": "silkscreen overlap"}
            ]
        });
        assert!(!eval_review_json(&run, &[]).0);
        assert!(eval_review_json(&run, &["drc".into(), "erc".into()]).0);
        assert!(!eval_review_json(&run, &["bom".into()]).0);

        let incomplete = json!({
            "scope": "full",
            "verdict": "ok",
            "not_run": ["DRC did not run on the saved board: no kicad-cli"],
            "findings": []
        });
        assert!(!eval_review_json(&incomplete, &["drc".into()]).0);
        assert!(eval_review_json(&incomplete, &["bom".into()]).0);
    }

    #[test]
    fn cad_catalog_clean_checks_mechanical_and_flags_broken_or_missing_links() {
        let root = crate::plat::tmp::dir("contract-cad");
        crate::solidcraft::catalog::tests::design(&root.join("mechanical/native/back.sc"), &[], 1);
        let (ok, msg) = eval_cad_catalog(&root, "mechanical", 1);
        assert!(ok, "{msg}");

        // Broken .sc file fails gate
        std::fs::write(root.join("mechanical/native/broken.sc"), b"not a zip").unwrap();
        let (ok_broken, msg_broken) = eval_cad_catalog(&root, "mechanical", 1);
        assert!(!ok_broken, "{msg_broken}");
        assert!(msg_broken.contains("broken"), "{msg_broken}");
        std::fs::remove_file(root.join("mechanical/native/broken.sc")).unwrap();

        // Missing assembly link fails gate
        crate::solidcraft::catalog::tests::design(
            &root.join("mechanical/native/asm.sc"),
            &[("nonexistent.sc", "abc")],
            1,
        );
        let (ok_missing, msg_missing) = eval_cad_catalog(&root, "mechanical", 1);
        assert!(!ok_missing, "{msg_missing}");
        assert!(msg_missing.contains("missing"), "{msg_missing}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn files_exist_and_path_traversal_guards() {
        let root = crate::plat::tmp::dir("contract-files");
        std::fs::create_dir_all(root.join("mfg/wearable")).unwrap();
        std::fs::write(root.join("mfg/wearable/bom.csv"), "Ref,MPN\n").unwrap();
        assert!(eval_files_exist(&root, "", &["mfg/wearable/bom.csv".into()]).0);
        assert!(!eval_files_exist(&root, "", &["mfg/wearable/missing.csv".into()]).0);
        assert!(validate_rel_path("../outside", "path").is_err());
        assert!(validate_rel_path("/etc/passwd", "path").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
