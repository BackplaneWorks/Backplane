//! First-class KiCad library-table management op (`lib_table`) for `kicad_edit`.
//!
//! Manages project and global `sym-lib-table` and `fp-lib-table` entries without
//! hand-writing S-expressions or `sed`-patching plugin types:
//! - `list`: inspect project/global symbol & footprint tables (IPC `GetLibraryTable` with disk fallback)
//! - `add` / `update` / `upsert`: add or update entries with canonical plugin-type normalization
//!   (`"KiCad"`, `"EasyEDA / JLCEDA Std"`, `"EasyEDA / JLCEDA Pro"`, `"Altium Designer"`, etc.),
//!   `${KIPRJMOD}` relative-path normalization, optional empty-library scaffolding (`create: true`),
//!   and IPC `AddLibraryTableEntry` / `UpdateLibraryTableEntry` with atomic S-expr + `ReloadLibrary` fallback
//! - `create_lib`: one-shot scaffold empty `.kicad_sym` / `.pretty`, register in project table, and reload
//! - `remove` / `delete`: remove an entry (IPC `DeleteLibraryTableEntry` with atomic S-expr fallback)

use super::super::libtables::{
    self, TableKind, TableRow, TableScope, UpsertMode, FP_PLUGIN_TYPES, SYM_PLUGIN_TYPES,
};
use super::{brief, json, Call, Value, C};
use std::path::{Path, PathBuf};

const VALID_ACTIONS: &[&str] = &["list", "plugin_types", "add", "update", "upsert", "remove", "delete", "create_lib"];
const B_BP: &str = "kiapi.backplane.";
const VALID_KEYS: &[&str] = &[
    "action",
    "kind",
    "scope",
    "name",
    "nickname",
    "uri",
    "path",
    "type",
    "plugin_type",
    "descr",
    "description",
    "options",
    "disabled",
    "hidden",
    "create",
    "reload",
    "optional",
    "substituted",
];

/// Whether a `lib_table` op mutates library table files on disk (false for `list`).
/// Note: even mutating `lib_table` ops never modify the `.kicad_pcb` / `.kicad_sch` document
/// and never require a KiCad document commit (`BeginCommit`) or document save.
pub fn is_mutating(spec: &Value) -> bool {
    match action_of(spec) {
        Ok("list" | "plugin_types") => false,
        Ok(_) => true,
        Err(_) => false,
    }
}

fn action_of(spec: &Value) -> Result<&str, String> {
    match spec {
        Value::Bool(true) => Ok("list"),
        Value::String(s) => {
            let a = s.trim();
            if VALID_ACTIONS.contains(&a) {
                Ok(VALID_ACTIONS.iter().copied().find(|v| *v == a).unwrap())
            } else {
                Err(format!(
                    "invalid lib_table action `{a}`; valid actions: {}. Example: {{\"lib_table\": {{\"action\": \"add\", \"kind\": \"footprint\", \"name\": \"Vendor\", \"uri\": \"vendor/part.json\"}}}}",
                    VALID_ACTIONS.join(", ")
                ))
            }
        }
        Value::Object(o) => {
            let a = o.get("action").and_then(Value::as_str).unwrap_or("list").trim();
            if let Some(&canon) = VALID_ACTIONS.iter().find(|v| v.eq_ignore_ascii_case(a)) {
                Ok(canon)
            } else {
                Err(format!(
                    "invalid lib_table action `{a}`; valid actions: {}. Example: {{\"lib_table\": {{\"action\": \"list\"}}}}",
                    VALID_ACTIONS.join(", ")
                ))
            }
        }
        _ => Err(format!(
            "lib_table expects \"list\" or an object with `action` ({})",
            VALID_ACTIONS.join(", ")
        )),
    }
}

fn str_field<'a>(spec: &'a Value, primary: &str, alias: Option<&str>) -> Option<&'a str> {
    spec.get(primary)
        .and_then(Value::as_str)
        .or_else(|| alias.and_then(|a| spec.get(a).and_then(Value::as_str)))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn str_field_allow_empty<'a>(spec: &'a Value, primary: &str, alias: Option<&str>) -> Option<&'a str> {
    spec.get(primary)
        .and_then(Value::as_str)
        .or_else(|| alias.and_then(|a| spec.get(a).and_then(Value::as_str)))
}

fn resolve_kind(spec: &Value, board: bool) -> Result<TableKind, String> {
    if let Some(k) = spec.get("kind").and_then(Value::as_str) {
        return TableKind::parse(k);
    }
    if let Some(uri) = str_field(spec, "uri", Some("path")) {
        if let Some(inferred) = TableKind::infer_from_uri(uri) {
            return Ok(inferred);
        }
    }
    Ok(if board { TableKind::Footprint } else { TableKind::Symbol })
}

/// Pure preflight validation for `lib_table` ops (runs before any KiCad RPC or disk write).
pub fn validate(spec: &Value, board: bool) -> Result<(), String> {
    let action = action_of(spec)?;
    if let Some(obj) = spec.as_object() {
        for k in obj.keys() {
            if !VALID_KEYS.contains(&k.as_str()) {
                return Err(format!(
                    "unknown lib_table key `{k}`; valid keys: {}",
                    VALID_KEYS.join(", ")
                ));
            }
        }
    }
    if matches!(action, "list" | "plugin_types") {
        if let Some(k) = spec.get("kind").and_then(Value::as_str) {
            if !k.eq_ignore_ascii_case("both") && !k.eq_ignore_ascii_case("all") {
                TableKind::parse(k)?;
            }
        }
        if let Some(s) = spec.get("scope").and_then(Value::as_str) {
            if !s.eq_ignore_ascii_case("both")
                && !s.eq_ignore_ascii_case("all")
                && !s.eq_ignore_ascii_case("lts_both")
            {
                TableScope::parse(s)?;
            }
        }
        return Ok(());
    }

    let kind = resolve_kind(spec, board)?;
    if let Some(s) = spec.get("scope").and_then(Value::as_str) {
        TableScope::parse(s)?;
    }
    let name = str_field(spec, "name", Some("nickname"));
    if name.is_none() {
        return Err(format!(
            "lib_table action `{action}` requires `name` (library nickname); example: {{\"lib_table\": {{\"action\": \"{action}\", \"kind\": \"{}\", \"name\": \"MyLib\"}}}}",
            kind.as_str()
        ));
    }
    if matches!(action, "add" | "upsert") && str_field(spec, "uri", Some("path")).is_none() {
        return Err(format!(
            "lib_table action `{action}` requires `uri` (e.g. \"Drive.kicad_sym\", \"MyLib.pretty\", or \"vendor/part.json\")"
        ));
    }
    if let Some(pt) = str_field(spec, "type", Some("plugin_type")) {
        libtables::normalize_plugin_type(kind, pt)?;
    }
    Ok(())
}


fn is_ipc_unsupported(err: &str) -> bool {
    err.contains("AS_UNHANDLED")
        || err.contains("AS_UNIMPLEMENTED")
        || err.contains("no handler available")
        || err.contains("unknown command")
        || err.contains("unknown message type")
        || err.contains("no API schema")
        || err.contains("NO_SCHEMA")
        || err.contains("not running")
        || err.contains("actor stopped")
        || err.contains("no KiCad")
}

fn is_unknown_plugin_type(err: &str) -> bool {
    err.contains("unknown field \"plugin_type\"")
}

fn is_ambiguous_outcome(err: &str) -> bool {
    super::begin_unknown(err) || err.contains("bad reply:")
}

enum ExpectedSync<'a> {
    Present(&'a TableRow),
    Absent(&'a str),
}

enum SyncOutcome {
    Synced,
    Unsupported,
    StaleOrFailed(String),
}

/// Ask KiCad to check `DiskChanged()` on the table we just wrote to disk and verify
/// that the returned live table actually reflects the expected post-write state.
/// On `10.99.0-bp.17.3+`, `GetLibraryTable` calls `LIBRARY_MANAGER::ReloadChangedTables`,
/// whereas `ReloadLibrary` alone only looks up rows already in memory.
async fn sync_table_from_disk(
    c: &dyn Call,
    kind: TableKind,
    scope: TableScope,
    expected: ExpectedSync<'_>,
) -> SyncOutcome {
    let resp = match c
        .call(
            &format!("{C}GetLibraryTable"),
            json!({
                "type": kind.proto_type(),
                "scope": scope.proto_scope(),
                "substituted": false,
            }),
        )
        .await
    {
        Ok(r) => r,
        Err(e) if is_ipc_unsupported(&e) => return SyncOutcome::Unsupported,
        Err(e) => return SyncOutcome::StaleOrFailed(format!("GetLibraryTable failed: {e}")),
    };
    let Some(table) = resp.get("table").and_then(Value::as_object) else {
        return SyncOutcome::StaleOrFailed("GetLibraryTable returned no table metadata".into());
    };
    let table_err = table
        .get("error_message")
        .and_then(Value::as_str)
        .unwrap_or("");
    if table.get("valid").and_then(Value::as_bool) != Some(true) || !table_err.is_empty() {
        let msg = if table_err.is_empty() { "table marked invalid" } else { table_err };
        return SyncOutcome::StaleOrFailed(format!("KiCad reported invalid library table: {msg}"));
    }
    let empty = Vec::new();
    let rows: &[Value] = match resp.get("rows") {
        None | Some(Value::Null) => &empty,
        Some(Value::Array(a)) => a.as_slice(),
        Some(_) => return SyncOutcome::StaleOrFailed("GetLibraryTable returned malformed rows".into()),
    };
    match expected {
        ExpectedSync::Absent(name) => {
            if rows.iter().any(|r| r["nickname"].as_str() == Some(name)) {
                SyncOutcome::StaleOrFailed(format!(
                    "KiCad live table still lists `{name}` after disk removal"
                ))
            } else {
                SyncOutcome::Synced
            }
        }
        ExpectedSync::Present(row) => {
            let Some(live) = rows
                .iter()
                .find(|r| r["nickname"].as_str() == Some(row.name.as_str()))
            else {
                return SyncOutcome::StaleOrFailed(format!(
                    "KiCad live table does not list `{}` after disk write",
                    row.name
                ));
            };
            let uri_ok = live["uri"].as_str() == Some(row.uri.as_str());
            let type_ok = live["plugin_type"]
                .as_str()
                .filter(|s| !s.is_empty())
                .is_none_or(|pt| pt == row.plugin_type);
            let descr_ok = live["description"].as_str().unwrap_or("") == row.descr;
            let disabled_ok = live["disabled"].as_bool().unwrap_or(false) == row.disabled;
            let hidden_ok = live["hidden"].as_bool().unwrap_or(false) == row.hidden;
            if uri_ok && type_ok && descr_ok && disabled_ok && hidden_ok {
                SyncOutcome::Synced
            } else {
                SyncOutcome::StaleOrFailed(format!(
                    "KiCad live table still holds stale metadata for `{}` after disk write",
                    row.name
                ))
            }
        }
    }
}

/// Remove a library file or empty `.pretty` directory that this call freshly scaffolded
/// when table registration definitively fails. Never removes pre-existing libraries,
/// non-empty directories, or a symbol file modified after scaffolding.
fn rollback_created_library(kind: TableKind, target: &Path, scaffold_bytes: Option<&[u8]>) {
    match kind {
        TableKind::Symbol => {
            if let Some(orig) = scaffold_bytes {
                if std::fs::read(target).ok().as_deref() == Some(orig) {
                    let _ = std::fs::remove_file(target);
                }
            }
        }
        TableKind::Footprint => {
            let _ = std::fs::remove_dir(target);
        }
    }
}

fn make_ipc_entry(row: &TableRow, kind: TableKind, scope: TableScope, with_plugin_type: bool) -> Value {
    let mut entry = json!({
        "nickname": row.name,
        "uri": row.uri,
        "type": kind.proto_type(),
        "scope": scope.proto_scope(),
        "description": row.descr,
        "disabled": row.disabled,
        "hidden": row.hidden,
    });
    if with_plugin_type {
        entry["plugin_type"] = json!(row.plugin_type);
    }
    entry
}

fn project_dir_of(doc_path: &str) -> PathBuf {
    let p = Path::new(doc_path);
    if p.is_dir() {
        p.to_path_buf()
    } else {
        p.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
    }
}

fn global_table_path(c: &dyn Call, kind: TableKind) -> Result<PathBuf, String> {
    let (_rt_root, rt_ver) = c.kicad_runtime();
    let cfg = libtables::config_root()
        .ok_or_else(|| "could not locate KiCad global config directory".to_string())?;
    let ver = libtables::settings_version(&rt_ver)
        .unwrap_or_else(|| "10.99".to_string());
    Ok(cfg.join(ver).join(kind.filename()))
}

fn table_path(c: &dyn Call, project_dir: &Path, kind: TableKind, scope: TableScope) -> Result<PathBuf, String> {
    match scope {
        TableScope::Project => Ok(project_dir.join(kind.filename())),
        TableScope::Global => global_table_path(c, kind),
    }
}

async fn try_reload(c: &dyn Call, kind: TableKind, scope: TableScope, nickname: &str) -> (bool, Option<String>) {
    let msg = json!({
        "type": kind.proto_type(),
        "scope": scope.proto_scope(),
        "nickname": [nickname],
    });
    match c.call(&format!("{C}ReloadLibrary"), msg).await {
        Ok(r) => {
            let b = brief(r);
            let code = &b["code"];
            if code.is_null() || code == "LCS_OK" || code == 1 {
                (true, None)
            } else {
                (false, Some(format!("ReloadLibrary returned {code}: {}", b["error_message"].as_str().unwrap_or(""))))
            }
        }
        Err(e) => (false, Some(e)),
    }
}

fn list_table_disk(path: &Path, project_dir: &Path, kind: TableKind, scope: TableScope, substituted: bool) -> Value {
    let failed = |why: String| json!({
        "kind": kind.as_str(), "scope": scope.as_str(), "path": path.to_string_lossy(),
        "via": "disk", "exists": path.exists(), "valid": false, "rows": [],
        "error": format!("Could not list {}: {why}", path.display()),
    });
    // Never open a directory or special file as a library table.
    if std::fs::metadata(path).is_ok_and(|m| !m.is_file()) {
        return failed("expected a regular file".into());
    }
    let (exists, parsed) = match std::fs::read_to_string(path) {
        Ok(text) => match libtables::parse_rows(&text, kind.head()) {
            Some(rows) => (true, rows),
            None => return failed(format!("expected a complete {} table", kind.head())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, vec![]),
        Err(e) => return failed(e.to_string()),
    };
    let rows: Vec<Value> = parsed
        .into_iter()
        .map(|r| {
            let resolved = libtables::resolve_project_uri(&r.uri, project_dir);
            let target_exists = resolved.exists();
            let shown_uri = if substituted {
                resolved.to_string_lossy().into_owned()
            } else {
                r.uri.clone()
            };
            json!({
                "name": r.name,
                "type": r.plugin_type,
                "uri": shown_uri,
                "resolved_path": resolved.to_string_lossy(),
                "exists": target_exists,
                "options": r.options,
                "descr": r.descr,
                "disabled": r.disabled,
                "hidden": r.hidden,
                "kind": kind.as_str(),
                "scope": scope.as_str(),
            })
        })
        .collect();
    json!({
        "kind": kind.as_str(),
        "scope": scope.as_str(),
        "path": path.to_string_lossy(),
        "exists": exists,
        "via": "disk",
        "rows": rows,
    })
}

async fn execute_list(c: &dyn Call, project_dir: &Path, spec: &Value) -> Result<Value, String> {
    let kinds: Vec<TableKind> = match spec.get("kind").and_then(Value::as_str) {
        None => vec![TableKind::Symbol, TableKind::Footprint],
        Some(s) if s.eq_ignore_ascii_case("both") || s.eq_ignore_ascii_case("all") => {
            vec![TableKind::Symbol, TableKind::Footprint]
        }
        Some(s) => vec![TableKind::parse(s)?],
    };
    let scopes: Vec<TableScope> = match spec.get("scope").and_then(Value::as_str) {
        None => vec![TableScope::Project, TableScope::Global],
        Some(s)
            if s.eq_ignore_ascii_case("both")
                || s.eq_ignore_ascii_case("all")
                || s.eq_ignore_ascii_case("lts_both") =>
        {
            vec![TableScope::Project, TableScope::Global]
        }
        Some(s) => vec![TableScope::parse(s)?],
    };
    let substituted = spec.get("substituted").and_then(Value::as_bool).unwrap_or(false);

    let mut tables = Vec::new();
    for kind in kinds {
        for &scope in &scopes {
            let ipc_req = json!({
                "type": kind.proto_type(),
                "scope": scope.proto_scope(),
                "substituted": substituted,
            });
            match c.call(&format!("{C}GetLibraryTable"), ipc_req).await {
                Ok(resp) => {
                    let ipc_rows = resp["rows"].as_array().cloned().unwrap_or_default();
                    let needs_disk_types = ipc_rows
                        .iter()
                        .any(|r| r["plugin_type"].as_str().is_none_or(str::is_empty));
                    let disk_types: std::collections::HashMap<String, String> = if needs_disk_types {
                        let disk_path = resp["table"]["path"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(PathBuf::from)
                            .or_else(|| table_path(c, project_dir, kind, scope).ok());
                        disk_path
                            .and_then(|p| std::fs::read_to_string(p).ok())
                            .and_then(|t| libtables::parse_rows(&t, kind.head()))
                            .map(|rows| rows.into_iter().map(|r| (r.name, r.plugin_type)).collect())
                            .unwrap_or_default()
                    } else {
                        Default::default()
                    };
                    let rows: Vec<Value> = ipc_rows
                        .into_iter()
                        .map(|r| {
                            let nick = r["nickname"].as_str().unwrap_or("");
                            let uri = r["uri"].as_str().unwrap_or("");
                            let ptype = r["plugin_type"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .or_else(|| disk_types.get(nick).map(String::as_str))
                                .unwrap_or("KiCad");
                            let resolved = libtables::resolve_project_uri(uri, project_dir);
                            json!({
                                "name": nick,
                                "type": ptype,
                                "uri": uri,
                                "resolved_path": resolved.to_string_lossy(),
                                "exists": resolved.exists(),
                                "descr": r["description"].as_str().unwrap_or(""),
                                "disabled": r["disabled"].as_bool().unwrap_or(false),
                                "hidden": r["hidden"].as_bool().unwrap_or(false),
                                "writable": r["writable"].as_bool().unwrap_or(false),
                                "kind": kind.as_str(),
                                "scope": scope.as_str(),
                            })
                        })
                        .collect();
                    tables.push(json!({
                        "kind": kind.as_str(),
                        "scope": scope.as_str(),
                        "path": resp["table"]["path"].as_str().unwrap_or(""),
                        "valid": resp["table"]["valid"].as_bool().unwrap_or(true),
                        "via": "ipc",
                        "rows": rows,
                    }));
                }
                Err(e) if is_ipc_unsupported(&e) => {
                    if let Ok(path) = table_path(c, project_dir, kind, scope) {
                        tables.push(list_table_disk(&path, project_dir, kind, scope, substituted));
                    }
                }
                Err(e) => {
                    // Non-fatal fallback to disk while surfacing the IPC warning
                    if let Ok(path) = table_path(c, project_dir, kind, scope) {
                        let mut entry = list_table_disk(&path, project_dir, kind, scope, substituted);
                        entry["ipc_note"] = json!(e);
                        tables.push(entry);
                    }
                }
            }
        }
    }
    Ok(json!({"action": "list", "tables": tables}))
}

fn check_lib_cmd_status(action: &str, name: &str, reply: &Value) -> Result<(), String> {
    let code = &reply["code"];
    if code.is_null() || code == "LCS_OK" || code == 1 {
        return Ok(());
    }
    let msg = reply["error_message"].as_str().unwrap_or("");
    Err(format!("KiCad {action} `{name}` failed ({code}): {msg}"))
}

async fn execute_plugin_types(c: &dyn Call, spec: &Value) -> Result<Value, String> {
    let proto_ty = match spec.get("kind").and_then(Value::as_str) {
        None => "LT_UNKNOWN",
        Some(s) if s.eq_ignore_ascii_case("both") || s.eq_ignore_ascii_case("all") => "LT_UNKNOWN",
        Some(s) => TableKind::parse(s)?.proto_type(),
    };
    match c.call(&format!("{B_BP}GetLibraryPluginTypes"), json!({"type": proto_ty})).await {
        Ok(resp) => {
            let b = brief(resp);
            Ok(json!({
                "action": "plugin_types",
                "via": "ipc",
                "types": b.get("types").cloned().unwrap_or_else(|| json!([])),
            }))
        }
        Err(e) if is_ipc_unsupported(&e) => {
            let mut types = Vec::new();
            if matches!(proto_ty, "LT_UNKNOWN" | "LT_SYMBOL") {
                for name in SYM_PLUGIN_TYPES {
                    types.push(json!({"type": "LT_SYMBOL", "name": name, "can_read": true, "can_write": *name == "KiCad"}));
                }
            }
            if matches!(proto_ty, "LT_UNKNOWN" | "LT_FOOTPRINT") {
                for name in FP_PLUGIN_TYPES {
                    types.push(json!({"type": "LT_FOOTPRINT", "name": name, "can_read": true, "can_write": *name == "KiCad"}));
                }
            }
            Ok(json!({
                "action": "plugin_types",
                "via": "static",
                "types": types,
            }))
        }
        Err(e) => Err(e),
    }
}

/// Execute a `lib_table` op.
pub async fn run(c: &dyn Call, doc_path: &str, spec: &Value, board: bool) -> Result<Value, String> {
    validate(spec, board)?;
    let action = action_of(spec)?;
    let project_dir = project_dir_of(doc_path);

    if action == "list" {
        return execute_list(c, &project_dir, spec).await;
    }
    if action == "plugin_types" {
        return execute_plugin_types(c, spec).await;
    }

    let kind = resolve_kind(spec, board)?;
    let scope = match spec.get("scope").and_then(Value::as_str) {
        Some(s) => TableScope::parse(s)?,
        None => TableScope::Project,
    };
    let name = str_field(spec, "name", Some("nickname")).unwrap().to_string();
    let do_reload = spec.get("reload").and_then(Value::as_bool).unwrap_or(true);
    let path = table_path(c, &project_dir, kind, scope)?;

    if matches!(action, "remove" | "delete") {
        let optional = spec.get("optional").and_then(Value::as_bool).unwrap_or(false);
        let ipc_req = json!({
            "type": kind.proto_type(),
            "nickname": name,
            "scope": scope.proto_scope(),
        });
        match c.call(&format!("{C}DeleteLibraryTableEntry"), ipc_req).await {
            Ok(resp) => {
                let b = brief(resp);
                let not_found = b["code"] == "LCS_NOT_FOUND" || b["code"] == 2;
                if not_found && optional {
                    return Ok(json!({
                        "action": "remove",
                        "kind": kind.as_str(),
                        "scope": scope.as_str(),
                        "name": name,
                        "removed": false,
                        "via": "ipc",
                    }));
                }
                check_lib_cmd_status("DeleteLibraryTableEntry", &name, &b)?;
                return Ok(json!({
                    "action": "remove",
                    "kind": kind.as_str(),
                    "scope": scope.as_str(),
                    "name": name,
                    "removed": true,
                    "via": "ipc",
                }));
            }
            Err(e) if is_ipc_unsupported(&e) => {}
            Err(e) => return Err(e),
        }

        if !path.is_file() {
            if optional {
                return Ok(json!({
                    "action": "remove",
                    "kind": kind.as_str(),
                    "scope": scope.as_str(),
                    "name": name,
                    "path": path.to_string_lossy(),
                    "removed": false,
                    "via": "file",
                }));
            }
            return Err(format!(
                "library `{name}` not found: {} does not exist",
                path.display()
            ));
        }
        let existing = std::fs::read_to_string(&path)
            .map_err(|e| format!("could not read {}: {e}", path.display()))?;
        let (updated, removed) = libtables::remove_row(&existing, kind.head(), &name, optional)?;
        let mut table_synced = false;
        let mut reload_note: Option<String> = None;
        if removed {
            crate::ckpt::write_atomic(&path, &[updated.as_bytes()])
                .map_err(|e| format!("could not write {}: {e}", path.display()))?;
            if do_reload {
                match sync_table_from_disk(c, kind, scope, ExpectedSync::Absent(&name)).await {
                    SyncOutcome::Synced => table_synced = true,
                    SyncOutcome::Unsupported => {}
                    SyncOutcome::StaleOrFailed(reason) => reload_note = Some(reason),
                }
            }
        }
        let mut out = json!({
            "action": "remove",
            "kind": kind.as_str(),
            "scope": scope.as_str(),
            "name": name,
            "path": path.to_string_lossy(),
            "removed": removed,
            "via": if table_synced { "file+reload" } else { "file" },
        });
        if let Some(note) = reload_note {
            out["reload_note"] = json!(note);
        }
        return Ok(out);
    }

    // add / update / upsert / create_lib
    let existing_text = match std::fs::read_to_string(&path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("could not read {}: {e}", path.display())),
    };
    let existing_row = existing_text
        .as_deref()
        .and_then(|t| libtables::parse_rows(t, kind.head()))
        .and_then(|rows| rows.into_iter().find(|r| r.name == name));

    let raw_uri = match str_field(spec, "uri", Some("path")) {
        Some(u) => u.to_string(),
        None if action == "create_lib" => match kind {
            TableKind::Symbol => format!("{name}.kicad_sym"),
            TableKind::Footprint => format!("{name}.pretty"),
        },
        None if action == "update" => match &existing_row {
            Some(r) => r.uri.clone(),
            None => {
                return Err(format!(
                    "library `{name}` not found in {} (and no `uri` supplied); use action \"add\" or \"upsert\" with `uri`",
                    path.display()
                ));
            }
        },
        None => {
            return Err(format!("lib_table action `{action}` requires `uri`"));
        }
    };

    let uri = if scope == TableScope::Project {
        libtables::normalize_project_uri(&raw_uri, &project_dir)
    } else {
        raw_uri
    };

    let (plugin_type, type_inferred) = match str_field(spec, "type", Some("plugin_type")) {
        Some(pt) => (libtables::normalize_plugin_type(kind, pt)?.to_string(), false),
        None if action == "update" => (
            existing_row
                .as_ref()
                .map(|r| r.plugin_type.clone())
                .unwrap_or_else(|| libtables::infer_plugin_type(kind, &uri).to_string()),
            false,
        ),
        None => (libtables::infer_plugin_type(kind, &uri).to_string(), true),
    };

    let descr = match str_field_allow_empty(spec, "descr", Some("description")) {
        Some(d) => d.to_string(),
        None if action == "update" => existing_row.as_ref().map(|r| r.descr.clone()).unwrap_or_default(),
        None => String::new(),
    };
    let options = match str_field_allow_empty(spec, "options", None) {
        Some(o) => o.to_string(),
        None if action == "update" => existing_row.as_ref().map(|r| r.options.clone()).unwrap_or_default(),
        None => String::new(),
    };
    let disabled = spec
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| existing_row.as_ref().is_some_and(|r| r.disabled));
    let hidden = spec
        .get("hidden")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| existing_row.as_ref().is_some_and(|r| r.hidden));

    let should_create = spec
        .get("create")
        .and_then(Value::as_bool)
        .unwrap_or(action == "create_lib");
    let resolved_target = libtables::resolve_project_uri(&uri, &project_dir);
    let mut created_library = false;
    if should_create {
        created_library = libtables::ensure_library_exists(kind, &resolved_target)?;
    }
    let scaffold_bytes = if created_library && kind == TableKind::Symbol {
        std::fs::read(&resolved_target).ok()
    } else {
        None
    };

    let row = TableRow {
        name: name.clone(),
        plugin_type: plugin_type.clone(),
        uri: uri.clone(),
        options,
        descr,
        disabled,
        hidden,
    };

    let result = register_row(
        c,
        action,
        kind,
        scope,
        &path,
        existing_text.as_deref(),
        existing_row.as_ref(),
        &row,
        &resolved_target,
        created_library,
        type_inferred,
        do_reload,
    )
    .await;
    if let Err(ref err) = result {
        if created_library && !is_ambiguous_outcome(err) {
            rollback_created_library(kind, &resolved_target, scaffold_bytes.as_deref());
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn register_row(
    c: &dyn Call,
    action: &str,
    kind: TableKind,
    scope: TableScope,
    path: &Path,
    existing_text: Option<&str>,
    existing_row: Option<&TableRow>,
    row: &TableRow,
    resolved_target: &Path,
    created_library: bool,
    type_inferred: bool,
    do_reload: bool,
) -> Result<Value, String> {
    // Prefer KiCad IPC (Wing 1 `AddLibraryTableEntry` / `UpdateLibraryTableEntry` with
    // `LibraryTableEntry.plugin_type` = field 100) whenever the entry can be represented
    // faithfully. `make_ipc_entry` does not serialize S-expr `options`, so rows with non-empty
    // `options` use the atomic S-expr disk path + `GetLibraryTable` sync to avoid silently
    // dropping options. On `10.99.0-bp.17.3` (which implements `AddLibraryTableEntry` for
    // `"KiCad"` libraries without `plugin_type`), retry without `plugin_type` only when the
    // row is a plain `"KiCad"` library; otherwise fall back to disk + sync + reload.
    let ipc_attempt: Option<Result<(&str, Value), String>> = if !row.options.is_empty() {
        None
    } else {
        let ipc_entry = make_ipc_entry(row, kind, scope, true);
        let can_retry_legacy_kicad_add = row.plugin_type == "KiCad";
        match action {
            "add" => {
                match c
                    .call(
                        &format!("{C}AddLibraryTableEntry"),
                        json!({"entry": ipc_entry, "scope": scope.proto_scope()}),
                    )
                    .await
                {
                    Ok(r) => Some(Ok(("AddLibraryTableEntry", r))),
                    Err(e) if is_unknown_plugin_type(&e) && can_retry_legacy_kicad_add => Some(
                        c.call(
                            &format!("{C}AddLibraryTableEntry"),
                            json!({
                                "entry": make_ipc_entry(row, kind, scope, false),
                                "scope": scope.proto_scope()
                            }),
                        )
                        .await
                        .map(|r| ("AddLibraryTableEntry", r)),
                    ),
                    Err(e) => Some(Err(e)),
                }
            }
            "update" => Some(
                c.call(
                    &format!("{C}UpdateLibraryTableEntry"),
                    json!({"entry": ipc_entry, "scope": scope.proto_scope()}),
                )
                .await
                .map(|r| ("UpdateLibraryTableEntry", r)),
            ),
            "upsert" | "create_lib" => {
                match c
                    .call(
                        &format!("{C}AddLibraryTableEntry"),
                        json!({"entry": ipc_entry.clone(), "scope": scope.proto_scope()}),
                    )
                    .await
                {
                    Ok(resp) => {
                        let b = brief(resp.clone());
                        let already_exists = b["code"] == "LCS_ALREADY_EXISTS" || b["code"] == 4;
                        if already_exists {
                            Some(
                                c.call(
                                    &format!("{C}UpdateLibraryTableEntry"),
                                    json!({"entry": ipc_entry, "scope": scope.proto_scope()}),
                                )
                                .await
                                .map(|r| ("UpdateLibraryTableEntry", r)),
                            )
                        } else {
                            Some(Ok(("AddLibraryTableEntry", resp)))
                        }
                    }
                    Err(e) if is_unknown_plugin_type(&e) && can_retry_legacy_kicad_add => {
                        match c
                            .call(
                                &format!("{C}AddLibraryTableEntry"),
                                json!({
                                    "entry": make_ipc_entry(row, kind, scope, false),
                                    "scope": scope.proto_scope()
                                }),
                            )
                            .await
                        {
                            Ok(resp) => {
                                let b = brief(resp.clone());
                                let already_exists =
                                    b["code"] == "LCS_ALREADY_EXISTS" || b["code"] == 4;
                                if already_exists {
                                    // Runtimes without `plugin_type` (`<= bp.17.3`) also lack `UpdateLibraryTableEntry`;
                                    // fall through to atomic S-expr upsert + table sync.
                                    None
                                } else {
                                    Some(Ok(("AddLibraryTableEntry", resp)))
                                }
                            }
                            Err(err) => Some(Err(err)),
                        }
                    }
                    Err(e) => Some(Err(e)),
                }
            }
            _ => None,
        }
    };
    if let Some(attempt) = ipc_attempt {
        match attempt {
            Ok((rpc, resp)) => {
                let b = brief(resp);
                check_lib_cmd_status(rpc, &row.name, &b)?;
                let (reloaded, reload_note) = if do_reload && !row.disabled {
                    try_reload(c, kind, scope, &row.name).await
                } else {
                    (false, None)
                };
                let mut out = json!({
                    "action": action,
                    "kind": kind.as_str(),
                    "scope": scope.as_str(),
                    "row": row.to_json(),
                    "resolved_path": resolved_target.to_string_lossy(),
                    "target_exists": resolved_target.exists(),
                    "created_library": created_library,
                    "type_inferred": type_inferred,
                    "reloaded": reloaded,
                    "via": "ipc",
                });
                if let Some(note) = reload_note {
                    out["reload_note"] = json!(note);
                }
                return Ok(out);
            }
            // (a KiCad before 10.99.0-bp.17.4 has no `plugin_type` in the entry; non-KiCad types or runtimes without `AddLibraryTableEntry` fall back to disk)
            Err(e) if is_ipc_unsupported(&e) || is_unknown_plugin_type(&e) => {}
            Err(e) => return Err(e),
        }
    }

    let mode = match action {
        "add" => UpsertMode::AddOnly,
        "update" => UpsertMode::UpdateOnly,
        _ => UpsertMode::Upsert,
    };
    let (updated, existed) = libtables::upsert_row(existing_text, kind.head(), row, mode)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not create directory {}: {e}", parent.display()))?;
    }
    crate::ckpt::write_atomic(path, &[updated.as_bytes()])
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;

    let (reloaded, reload_note, table_synced) = if do_reload {
        match sync_table_from_disk(c, kind, scope, ExpectedSync::Present(row)).await {
            SyncOutcome::Synced => {
                if row.disabled {
                    (false, None, true)
                } else {
                    let (ok, note) = try_reload(c, kind, scope, &row.name).await;
                    (ok, note, true)
                }
            }
            SyncOutcome::Unsupported => {
                let definition_changed = existing_row.is_some_and(|old| {
                    old.uri != row.uri
                        || old.plugin_type != row.plugin_type
                        || old.options != row.options
                        || old.disabled != row.disabled
                });
                if row.disabled {
                    (false, None, false)
                } else if definition_changed {
                    (
                        false,
                        Some(format!(
                            "wrote {} on disk (persists across reload and is visible to kicad-cli), but table synchronization is unavailable in this KiCad runtime; reopen the project or update KiCad (10.99.0-bp.17.3+ for live KiCad registration and footprint write-back, 10.99.0-bp.17.4+ for plugin_type and full lib_save)",
                            path.display()
                        )),
                        false,
                    )
                } else {
                    let (ok, note) = try_reload(c, kind, scope, &row.name).await;
                    let note = match note {
                        Some(n) if n.contains("LCS_NOT_FOUND") => Some(format!(
                            "{n} — wrote {} on disk (persists across reload and is visible to kicad-cli), but this KiCad runtime cannot register new library table entries live over IPC; reopen the project or update KiCad (10.99.0-bp.17.3+ for live KiCad registration and footprint write-back, 10.99.0-bp.17.4+ for plugin_type and full lib_save)",
                            path.display()
                        )),
                        other => other,
                    };
                    (ok, note, false)
                }
            }
            SyncOutcome::StaleOrFailed(reason) => (false, Some(reason), false),
        }
    } else {
        (false, None, false)
    };
    let via = if reloaded || (row.disabled && table_synced) {
        "file+reload"
    } else {
        "file"
    };
    let mut out = json!({
        "action": action,
        "kind": kind.as_str(),
        "scope": scope.as_str(),
        "path": path.to_string_lossy(),
        "row": row.to_json(),
        "existed": existed,
        "resolved_path": resolved_target.to_string_lossy(),
        "target_exists": resolved_target.exists(),
        "created_library": created_library,
        "type_inferred": type_inferred,
        "reloaded": reloaded,
        "via": via,
    });
    if let Some(note) = reload_note {
        out["reload_note"] = json!(note);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::Fut;
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn disk_list_distinguishes_absent_empty_and_failed_tables() {
        let tmp = crate::plat::tmp::dir("list-table");
        let file = tmp.join("sym-lib-table");
        let list = || list_table_disk(&file, tmp.path(), TableKind::Symbol, TableScope::Project, false);
        assert_eq!(list()["exists"], false);
        for bad in [b"not a table".as_slice(), &[0xff]] {
            std::fs::write(&file, bad).unwrap();
            let reply = list();
            assert_eq!(reply["valid"], false);
            assert!(reply["error"].as_str().unwrap().contains("sym-lib-table"));
        }
        std::fs::write(&file, "(sym_lib_table (version 7))").unwrap();
        let reply = list();
        assert_eq!(reply["rows"], json!([]));
        assert!(reply["error"].is_null());
    }

    struct MockCall {
        ipc_table_ops: bool,
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl MockCall {
        fn new(ipc_table_ops: bool) -> Self {
            Self { ipc_table_ops, calls: Mutex::new(vec![]) }
        }
    }

    impl Call for MockCall {
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
            Box::pin(async move {
                self.calls.lock().unwrap().push((ty.to_owned(), msg.clone()));
                if ty.ends_with("ReloadLibrary") {
                    assert_ne!(msg["scope"], "LTS_BOTH", "ReloadLibrary must never send LTS_BOTH");
                    return Ok(json!({"code": "LCS_OK"}));
                }
                if !self.ipc_table_ops {
                    return Err("KiCad answered AS_UNHANDLED: no handler available".into());
                }
                if ty.ends_with("GetLibraryTable") {
                    return Ok(json!({
                        "table": {"path": "/proj/fp-lib-table", "scope": msg["scope"], "valid": true},
                        "rows": [{"nickname": "IPC_Lib", "uri": "${KIPRJMOD}/IPC.pretty", "description": "from ipc", "writable": true}]
                    }));
                }
                if ty.ends_with("GetLibraryPluginTypes") {
                    return Ok(json!({
                        "types": [
                            {"type": "LT_FOOTPRINT", "name": "KiCad", "library_extensions": ["pretty"], "can_read": true, "can_write": true},
                            {"type": "LT_FOOTPRINT", "name": "EasyEDA / JLCEDA Std", "library_extensions": ["json"], "can_read": true, "can_write": false}
                        ]
                    }));
                }
                if ty.ends_with("AddLibraryTableEntry")
                    || ty.ends_with("UpdateLibraryTableEntry")
                    || ty.ends_with("DeleteLibraryTableEntry")
                {
                    return Ok(json!({"code": "LCS_OK"}));
                }
                Err(format!("unexpected call {ty}"))
            })
        }
    }

    /// KiCad 10.99.0-bp.13.6 / bp.17.2: `LibraryTableEntry` has no `plugin_type`,
    /// `Add/Update/DeleteLibraryTableEntry` and `GetLibraryTable` are `AS_UNHANDLED`,
    /// `GetLibraryPluginTypes` is `unknown command`, and `ReloadLibrary` does not re-read disk tables.
    #[tokio::test]
    async fn an_entry_an_older_kicad_has_no_type_for_is_written_to_the_file() {
        struct Bp136 {
            calls: Mutex<Vec<(String, Value)>>,
        }
        impl Call for Bp136 {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    self.calls.lock().unwrap().push((ty.to_owned(), msg.clone()));
                    if ty.ends_with("GetLibraryPluginTypes") {
                        return Err(format!("KiCad answered AS_BAD_REQUEST: bad message for {ty}: unknown command {ty}"));
                    }
                    if !msg["entry"]["plugin_type"].is_null() {
                        return Err(format!("KiCad answered AS_BAD_REQUEST: bad message for {ty}: .kiapi.common.types.LibraryTableEntry: unknown field \"plugin_type\" (not in this KiCad API description; known: nickname, uri, type, scope, description, options, disabled, hidden, writable)"));
                    }
                    if ty.ends_with("ReloadLibrary") {
                        let nick = msg["nickname"][0].as_str().unwrap_or("");
                        return Ok(json!({"code": "LCS_NOT_FOUND", "error_message": format!("Library '{nick}' not found")}));
                    }
                    Err(format!("KiCad answered AS_UNHANDLED: no handler available for request of type {ty}"))
                })
            }
        }
        let tmp = crate::plat::tmp::dir("libtable-bp136");
        std::fs::create_dir_all(tmp.path().join("Ports.pretty")).unwrap();
        let doc = tmp.path().join("b.kicad_pcb").to_string_lossy().into_owned();
        let k = Bp136 { calls: Mutex::new(vec![]) };

        // Exact issue #3324 repro: add project footprint library on bp.13.6
        for (action, uri) in [
            ("add", "${KIPRJMOD}/Ports.pretty"),
            ("update", "${KIPRJMOD}/B.pretty"),
            ("upsert", "${KIPRJMOD}/C.pretty"),
        ] {
            let out = run(
                &k,
                &doc,
                &json!({"action": action, "kind": "footprint", "scope": "project", "name": "Ports", "uri": uri}),
                true,
            )
            .await
            .unwrap();
            assert_eq!(out["via"], "file", "{out}");
            assert_eq!(out["reloaded"], false, "{out}");
            let note = out["reload_note"].as_str().unwrap_or("");
            assert!(
                note.contains("10.99.0-bp.17.3+")
                    && (action != "add" || note.contains("LCS_NOT_FOUND")),
                "expected actionable reload_note for {action}: {note}"
            );
            let table = std::fs::read_to_string(tmp.path().join("fp-lib-table")).unwrap();
            assert!(table.contains(uri) && table.contains("KiCad"), "{table}");
        }

        // create_lib for symbol creates the file AND writes sym-lib-table (never leaves an orphan)
        let sym = run(
            &k,
            &doc,
            &json!({"action": "create_lib", "kind": "symbol", "scope": "project", "name": "ProjectSyms"}),
            false,
        )
        .await
        .unwrap();
        assert_eq!(sym["created_library"], true, "{sym}");
        assert!(tmp.path().join("ProjectSyms.kicad_sym").is_file());
        let sym_table = std::fs::read_to_string(tmp.path().join("sym-lib-table")).unwrap();
        assert!(sym_table.contains("ProjectSyms") && sym_table.contains("${KIPRJMOD}/ProjectSyms.kicad_sym"), "{sym_table}");

        // plugin_types falls back to static when GetLibraryPluginTypes returns `unknown command`
        let pts = run(&k, &doc, &json!("plugin_types"), true).await.unwrap();
        assert_eq!(pts["via"], "static", "{pts}");
        assert!(pts["types"].as_array().unwrap().len() >= 10);
    }

    /// KiCad 10.99.0-bp.17.3 (current regular pin): `LibraryTableEntry` has no `plugin_type`,
    /// `AddLibraryTableEntry` hardcodes `"KiCad"`, `GetLibraryTable` calls `ReloadChangedTables`,
    /// `Update/DeleteLibraryTableEntry` are `AS_UNHANDLED`, `GetLibraryPluginTypes` is `unknown command`,
    /// and `ReloadLibrary` only reloads rows already in memory.
    #[tokio::test]
    async fn bp17_3_retries_kicad_add_without_plugin_type_and_syncs_disk_fallback() {
        struct Bp173 {
            project_dir: PathBuf,
            loaded_rows: Mutex<Vec<String>>,
            calls: Mutex<Vec<(String, Value)>>,
        }
        impl Call for Bp173 {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    self.calls.lock().unwrap().push((ty.to_owned(), msg.clone()));
                    if ty.ends_with("GetLibraryPluginTypes") {
                        return Err(format!("KiCad answered AS_BAD_REQUEST: bad message for {ty}: unknown command {ty}"));
                    }
                    if !msg["entry"]["plugin_type"].is_null() {
                        return Err(format!("KiCad answered AS_BAD_REQUEST: bad message for {ty}: .kiapi.common.types.LibraryTableEntry: unknown field \"plugin_type\" (not in this KiCad API description; known: nickname, uri)"));
                    }
                    if ty.ends_with("AddLibraryTableEntry") {
                        let nick = msg["entry"]["nickname"].as_str().unwrap().to_string();
                        let mut loaded = self.loaded_rows.lock().unwrap();
                        if loaded.contains(&nick) {
                            return Ok(json!({"code": "LCS_ALREADY_EXISTS", "error_message": "already exists"}));
                        }
                        // Simulate KiCad bp.17.3 saving `"KiCad"` row to disk and loading it live.
                        let row = TableRow {
                            name: nick.clone(),
                            plugin_type: "KiCad".into(),
                            uri: msg["entry"]["uri"].as_str().unwrap().into(),
                            options: String::new(),
                            descr: msg["entry"]["description"].as_str().unwrap_or("").into(),
                            disabled: msg["entry"]["disabled"].as_bool().unwrap_or(false),
                            hidden: msg["entry"]["hidden"].as_bool().unwrap_or(false),
                        };
                        let p = self.project_dir.join("fp-lib-table");
                        let existing = std::fs::read_to_string(&p).ok();
                        let (txt, _) = libtables::upsert_row(existing.as_deref(), "fp_lib_table", &row, UpsertMode::AddOnly).unwrap();
                        std::fs::write(&p, txt).unwrap();
                        loaded.push(nick);
                        return Ok(json!({"code": "LCS_OK"}));
                    }
                    if ty.ends_with("GetLibraryTable") {
                        // Simulate `manager.ReloadChangedTables()` refreshing live rows from disk.
                        let p = self.project_dir.join("fp-lib-table");
                        let rows = std::fs::read_to_string(&p)
                            .ok()
                            .and_then(|t| libtables::parse_rows(&t, "fp_lib_table"))
                            .unwrap_or_default();
                        *self.loaded_rows.lock().unwrap() = rows.iter().map(|r| r.name.clone()).collect();
                        let json_rows: Vec<Value> = rows
                            .into_iter()
                            .map(|r| json!({
                                "nickname": r.name,
                                "uri": r.uri,
                                "description": r.descr,
                                "disabled": r.disabled,
                                "hidden": r.hidden,
                                "writable": true
                            }))
                            .collect();
                        return Ok(json!({
                            "table": {"path": p.to_string_lossy(), "scope": msg["scope"], "valid": true},
                            "rows": json_rows
                        }));
                    }
                    if ty.ends_with("ReloadLibrary") {
                        let nick = msg["nickname"][0].as_str().unwrap_or("");
                        if self.loaded_rows.lock().unwrap().iter().any(|n| n == nick) {
                            return Ok(json!({"code": "LCS_OK"}));
                        }
                        return Ok(json!({"code": "LCS_NOT_FOUND", "error_message": format!("Library '{nick}' not found")}));
                    }
                    Err(format!("KiCad answered AS_UNHANDLED: no handler available for request of type {ty}"))
                })
            }
        }

        let tmp = crate::plat::tmp::dir("libtable-bp173");
        std::fs::create_dir_all(tmp.path().join("Ports.pretty")).unwrap();
        std::fs::create_dir_all(tmp.path().join("vendor")).unwrap();
        std::fs::write(tmp.path().join("vendor/part.json"), "{}").unwrap();
        let doc = tmp.path().join("b.kicad_pcb").to_string_lossy().into_owned();
        let k = Bp173 { project_dir: tmp.path().to_path_buf(), loaded_rows: Mutex::new(vec![]), calls: Mutex::new(vec![]) };

        // 1. Plain KiCad library `add` retries AddLibraryTableEntry without `plugin_type` and succeeds via IPC.
        let add = run(
            &k,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Ports", "uri": "${KIPRJMOD}/Ports.pretty"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(add["via"], "ipc", "{add}");
        assert_eq!(add["reloaded"], true, "{add}");

        // 2. Non-KiCad plugin type (`EasyEDA / JLCEDA Std`) MUST NOT retry AddLibraryTableEntry without
        //    `plugin_type` (which would hardcode "KiCad"): it writes the exact type to disk, syncs via
        //    `GetLibraryTable`, and reloads live.
        let easy = run(
            &k,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Vendor", "uri": "vendor/part.json"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(easy["via"], "file+reload", "{easy}");
        assert_eq!(easy["reloaded"], true, "{easy}");
        let table = std::fs::read_to_string(tmp.path().join("fp-lib-table")).unwrap();
        assert!(table.contains("EasyEDA / JLCEDA Std"), "{table}");

        // 2b. `list` over IPC on bp.17.3 (which omits `plugin_type`) recovers the exact disk type.
        let listed = run(
            &k,
            &doc,
            &json!({"action": "list", "kind": "footprint", "scope": "project"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(listed["tables"][0]["via"], "ipc", "{listed}");
        let vendor_row = listed["tables"][0]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "Vendor")
            .unwrap();
        assert_eq!(vendor_row["type"], "EasyEDA / JLCEDA Std", "{vendor_row}");

        // 3. `upsert` on an existing KiCad entry hits LCS_ALREADY_EXISTS, falls through to disk, syncs via
        //    `GetLibraryTable`, and reloads live.
        let ups = run(
            &k,
            &doc,
            &json!({"action": "upsert", "kind": "footprint", "scope": "project", "name": "Ports", "uri": "${KIPRJMOD}/Ports.pretty", "descr": "updated"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(ups["via"], "file+reload", "{ups}");
        assert_eq!(ups["reloaded"], true, "{ups}");
        let table = std::fs::read_to_string(tmp.path().join("fp-lib-table")).unwrap();
        assert!(table.contains("updated"), "{table}");

        // 4. `remove` falls back to disk and syncs via `GetLibraryTable` so KiCad drops the row live.
        let rem = run(
            &k,
            &doc,
            &json!({"action": "remove", "kind": "footprint", "scope": "project", "name": "Vendor"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(rem["removed"], true, "{rem}");
        assert_eq!(rem["via"], "file+reload", "{rem}");
        assert!(!k.loaded_rows.lock().unwrap().iter().any(|n| n == "Vendor"));

        // 5. `plugin_types` falls back to static cleanly.
        let pts = run(&k, &doc, &json!("plugin_types"), true).await.unwrap();
        assert_eq!(pts["via"], "static", "{pts}");
    }

    #[tokio::test]
    async fn failed_registration_rolls_back_fresh_scaffold_without_deleting_existing() {
        struct RejectIpc;
        impl Call for RejectIpc {
            fn call<'a>(&'a self, ty: &'a str, _msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    if ty.ends_with("AddLibraryTableEntry") {
                        return Ok(json!({"code": "LCS_READ_ONLY", "error_message": "table is read-only"}));
                    }
                    Err("KiCad answered AS_UNHANDLED: no handler available".into())
                })
            }
        }
        let tmp = crate::plat::tmp::dir("libtable-rollback");
        let doc = tmp.path().join("b.kicad_pcb").to_string_lossy().into_owned();

        // 1. Freshly scaffolded .kicad_sym is removed when IPC rejects registration.
        let err = run(
            &RejectIpc,
            &doc,
            &json!({"action": "create_lib", "kind": "symbol", "scope": "project", "name": "OrphanSym"}),
            false,
        )
        .await
        .unwrap_err();
        assert!(err.contains("LCS_READ_ONLY"), "{err}");
        assert!(!tmp.path().join("OrphanSym.kicad_sym").exists(), "failed IPC must roll back freshly created symbol library");

        // 2. Pre-existing .pretty directory is NEVER deleted when registration fails.
        let existing_dir = tmp.path().join("KeepMe.pretty");
        std::fs::create_dir_all(&existing_dir).unwrap();
        let err = run(
            &RejectIpc,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "KeepMe", "uri": "KeepMe.pretty", "create": true}),
            true,
        )
        .await
        .unwrap_err();
        assert!(err.contains("LCS_READ_ONLY"), "{err}");
        assert!(existing_dir.is_dir(), "pre-existing library must never be deleted on rollback");

        // 3. Duplicate disk add and missing-row update with create:true roll back fresh .pretty directories.
        let mock = MockCall::new(false);
        run(
            &mock,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Ports", "uri": "Ports.pretty"}),
            true,
        )
        .await
        .unwrap();
        let err = run(
            &mock,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Ports", "uri": "NewDir.pretty", "create": true}),
            true,
        )
        .await
        .unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert!(!tmp.path().join("NewDir.pretty").exists(), "duplicate add must roll back freshly created directory");

        let err = run(
            &mock,
            &doc,
            &json!({"action": "update", "kind": "footprint", "scope": "project", "name": "Missing", "uri": "Ghost.pretty", "create": true}),
            true,
        )
        .await
        .unwrap_err();
        assert!(err.contains("not found"), "{err}");
        assert!(!tmp.path().join("Ghost.pretty").exists(), "missing-row update must roll back freshly created directory");
    }

    #[tokio::test]
    async fn non_empty_options_uses_disk_path_even_on_modern_ipc_runtime() {
        struct ModernWithDiskSync {
            project_dir: PathBuf,
            calls: Mutex<Vec<(String, Value)>>,
        }
        impl Call for ModernWithDiskSync {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    self.calls.lock().unwrap().push((ty.to_owned(), msg.clone()));
                    if ty.ends_with("AddLibraryTableEntry") || ty.ends_with("UpdateLibraryTableEntry") {
                        panic!("IPC write must not be called when options is non-empty (would silently drop options)");
                    }
                    if ty.ends_with("GetLibraryTable") {
                        let p = self.project_dir.join("fp-lib-table");
                        let rows = std::fs::read_to_string(&p)
                            .ok()
                            .and_then(|t| libtables::parse_rows(&t, "fp_lib_table"))
                            .unwrap_or_default();
                        let json_rows: Vec<Value> = rows
                            .into_iter()
                            .map(|r| json!({
                                "nickname": r.name,
                                "uri": r.uri,
                                "plugin_type": r.plugin_type,
                                "description": r.descr,
                                "disabled": r.disabled,
                                "hidden": r.hidden
                            }))
                            .collect();
                        return Ok(json!({"table": {"path": p.to_string_lossy(), "valid": true}, "rows": json_rows}));
                    }
                    if ty.ends_with("ReloadLibrary") {
                        return Ok(json!({"code": "LCS_OK"}));
                    }
                    Err(format!("unexpected call {ty}"))
                })
            }
        }
        let tmp = crate::plat::tmp::dir("libtable-options");
        let doc = tmp.path().join("b.kicad_pcb").to_string_lossy().into_owned();
        let k = ModernWithDiskSync { project_dir: tmp.path().to_path_buf(), calls: Mutex::new(vec![]) };

        let add = run(
            &k,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Opts", "uri": "Opts.pretty", "options": "foo=bar"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(add["via"], "file+reload", "{add}");
        let table = std::fs::read_to_string(tmp.path().join("fp-lib-table")).unwrap();
        assert!(table.contains("(options \"foo=bar\")"), "{table}");

        // Update preserving existing options also takes disk path and preserves options.
        let upd = run(
            &k,
            &doc,
            &json!({"action": "update", "kind": "footprint", "scope": "project", "name": "Opts", "descr": "kept"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(upd["via"], "file+reload", "{upd}");
        let table = std::fs::read_to_string(tmp.path().join("fp-lib-table")).unwrap();
        assert!(table.contains("(options \"foo=bar\")") && table.contains("kept"), "{table}");
    }

    #[tokio::test]
    async fn unreadable_table_file_is_not_overwritten_with_empty_table() {
        let tmp = crate::plat::tmp::dir("libtable-badutf8");
        let table_file = tmp.path().join("fp-lib-table");
        let raw = [0xff_u8, 0xfe, 0x00, 0x01];
        std::fs::write(&table_file, raw).unwrap();
        let doc = tmp.path().join("b.kicad_pcb").to_string_lossy().into_owned();
        let mock = MockCall::new(false);

        let err = run(
            &mock,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Ports", "uri": "Ports.pretty", "create": true}),
            true,
        )
        .await
        .unwrap_err();
        assert!(err.contains("could not read"), "{err}");
        assert_eq!(std::fs::read(&table_file).unwrap(), raw, "corrupt/non-UTF-8 table must not be overwritten");
        assert!(!tmp.path().join("Ports.pretty").exists(), "failed table read must happen before scaffolding");
    }

    #[tokio::test]
    async fn stale_or_invalid_table_sync_and_disabled_or_no_reload_behave_honestly() {
        struct StaleSync {
            mode: &'static str,
            calls: Mutex<Vec<String>>,
        }
        impl Call for StaleSync {
            fn call<'a>(&'a self, ty: &'a str, _msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    self.calls.lock().unwrap().push(ty.to_owned());
                    if ty.ends_with("GetLibraryTable") {
                        return match self.mode {
                            "invalid" => Ok(json!({"table": {"valid": false, "error_message": "parse failed"}, "rows": []})),
                            "empty_obj" => Ok(json!({})),
                            "stale_row" => Ok(json!({"table": {"valid": true}, "rows": [{"nickname": "Ports", "uri": "${KIPRJMOD}/Old.pretty"}]})),
                            "transient_err" => Err("IPC request timed out".into()),
                            _ => Ok(json!({"table": {"valid": true}, "rows": []})),
                        };
                    }
                    if ty.ends_with("ReloadLibrary") {
                        return Ok(json!({"code": "LCS_OK"}));
                    }
                    Err("KiCad answered AS_UNHANDLED: no handler available".into())
                })
            }
        }
        let tmp = crate::plat::tmp::dir("libtable-stale");
        let doc = tmp.path().join("b.kicad_pcb").to_string_lossy().into_owned();

        // 1. Stale GetLibraryTable response must NOT report file+reload on update or remove.
        let k_stale = StaleSync { mode: "stale_row", calls: Mutex::new(vec![]) };
        let add = run(
            &k_stale,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Ports", "uri": "${KIPRJMOD}/New.pretty"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(add["via"], "file", "{add}");
        assert_eq!(add["reloaded"], false, "{add}");
        assert!(add["reload_note"].as_str().unwrap_or("").contains("stale metadata"), "{add}");

        let rem = run(
            &k_stale,
            &doc,
            &json!({"action": "remove", "kind": "footprint", "scope": "project", "name": "Ports"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(rem["via"], "file", "{rem}");
        assert!(rem["reload_note"].as_str().unwrap_or("").contains("still lists"), "{rem}");

        // 2. Invalid table response surfaces error in reload_note and skips ReloadLibrary.
        let k_inv = StaleSync { mode: "invalid", calls: Mutex::new(vec![]) };
        let out = run(
            &k_inv,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Inv", "uri": "${KIPRJMOD}/Inv.pretty"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(out["via"], "file", "{out}");
        assert!(out["reload_note"].as_str().unwrap_or("").contains("parse failed"), "{out}");
        assert!(!k_inv.calls.lock().unwrap().iter().any(|c| c.ends_with("ReloadLibrary")));

        // 2b. Empty `{}` GetLibraryTable response (missing `table` metadata) must NOT confirm removal.
        let k_empty = StaleSync { mode: "empty_obj", calls: Mutex::new(vec![]) };
        run(
            &k_empty,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "EmptyMeta", "uri": "EmptyMeta.pretty", "reload": false}),
            true,
        )
        .await
        .unwrap();
        let rem_empty = run(
            &k_empty,
            &doc,
            &json!({"action": "remove", "kind": "footprint", "scope": "project", "name": "EmptyMeta"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(rem_empty["via"], "file", "{rem_empty}");
        assert!(rem_empty["reload_note"].as_str().unwrap_or("").contains("no table metadata"), "{rem_empty}");

        // 3. Transient GetLibraryTable error does NOT misdiagnose as missing runtime capability.
        let k_tr = StaleSync { mode: "transient_err", calls: Mutex::new(vec![]) };
        let out = run(
            &k_tr,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Tr", "uri": "${KIPRJMOD}/Tr.pretty"}),
            true,
        )
        .await
        .unwrap();
        let note = out["reload_note"].as_str().unwrap_or("");
        assert!(note.contains("timed out") && !note.contains("10.99.0-bp.17.3+"), "{note}");

        // 4. disabled:true skips ReloadLibrary (even on IPC runtime), and reload:false skips both sync and ReloadLibrary.
        let mock_ipc = MockCall::new(true);
        let dis = run(
            &mock_ipc,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Dis", "uri": "Dis.pretty", "disabled": true}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(dis["reloaded"], false, "{dis}");
        assert!(dis.get("reload_note").is_none(), "{dis}");
        assert!(!mock_ipc.calls.lock().unwrap().iter().any(|(c, _)| c.ends_with("ReloadLibrary")));

        let mock_off = MockCall::new(false);
        let no_rel = run(
            &mock_off,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "NoRel", "uri": "NoRel.pretty", "reload": false}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(no_rel["via"], "file", "{no_rel}");
        assert_eq!(no_rel["reloaded"], false, "{no_rel}");
        assert!(!mock_off.calls.lock().unwrap().iter().any(|(c, _)| c.ends_with("GetLibraryTable") || c.ends_with("ReloadLibrary")));
    }

    #[tokio::test]
    async fn large_ipc_tables_and_omitted_empty_rows_and_ambiguous_rollback_and_stale_reload() {
        // 1. Large IPC table (> 24 rows, > 8,000 chars) is never truncated by `brief()` in
        //    either `sync_table_from_disk` or `execute_list`.
        struct LargeTable {
            project_dir: PathBuf,
        }
        impl Call for LargeTable {
            fn call<'a>(&'a self, ty: &'a str, _msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    if ty.ends_with("GetLibraryTable") {
                        let p = self.project_dir.join("fp-lib-table");
                        let rows = std::fs::read_to_string(&p)
                            .ok()
                            .and_then(|t| libtables::parse_rows(&t, "fp_lib_table"))
                            .unwrap_or_default();
                        if rows.is_empty() {
                            // Protobuf omits empty repeated `rows` field.
                            return Ok(json!({"table": {"path": p.to_string_lossy(), "valid": true}}));
                        }
                        let mut json_rows: Vec<Value> = (0..40)
                            .map(|i| json!({
                                "nickname": format!("Filler_{i:02}"),
                                "uri": format!("${{KIPRJMOD}}/filler_{i:02}_{}.pretty", "x".repeat(180)),
                                "plugin_type": "KiCad",
                                "description": "filler row to push payload well past 8000 bytes"
                            }))
                            .collect();
                        for r in rows {
                            json_rows.push(json!({
                                "nickname": r.name,
                                "uri": r.uri,
                                "plugin_type": r.plugin_type,
                                "description": r.descr,
                                "disabled": r.disabled,
                                "hidden": r.hidden
                            }));
                        }
                        return Ok(json!({"table": {"path": p.to_string_lossy(), "valid": true}, "rows": json_rows}));
                    }
                    if ty.ends_with("ReloadLibrary") {
                        return Ok(json!({"code": "LCS_OK"}));
                    }
                    Err("KiCad answered AS_UNHANDLED: no handler available".into())
                })
            }
        }
        let tmp = crate::plat::tmp::dir("libtable-large");
        let doc = tmp.path().join("b.kicad_pcb").to_string_lossy().into_owned();
        let k_large = LargeTable { project_dir: tmp.path().to_path_buf() };

        let add = run(
            &k_large,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "TailLib", "uri": "TailLib.pretty"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(add["via"], "file+reload", "{add}");
        assert_eq!(add["reloaded"], true, "{add}");

        let listed = run(
            &k_large,
            &doc,
            &json!({"action": "list", "kind": "footprint", "scope": "project"}),
            true,
        )
        .await
        .unwrap();
        let rows = listed["tables"][0]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 41, "execute_list must not truncate large IPC tables");
        assert!(rows.iter().any(|r| r["name"] == "TailLib"));

        // 2. Removing the last entry where protobuf omits `rows` still reports `file+reload`.
        let rem = run(
            &k_large,
            &doc,
            &json!({"action": "remove", "kind": "footprint", "scope": "project", "name": "TailLib"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(rem["removed"], true, "{rem}");
        assert_eq!(rem["via"], "file+reload", "{rem}");

        // 3. Ambiguous IPC timeout or reply decode error must NOT delete freshly scaffolded library;
        //    modified symbol file must NOT be deleted on rejection.
        struct TimeoutOrMutate {
            sym_path: PathBuf,
            mode: &'static str,
        }
        impl Call for TimeoutOrMutate {
            fn call<'a>(&'a self, ty: &'a str, _msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    if ty.ends_with("AddLibraryTableEntry") {
                        return match self.mode {
                            "mutate_reject" => {
                                std::fs::write(&self.sym_path, "(kicad_symbol_lib (symbol \"UserWork\"))\n").unwrap();
                                Ok(json!({"code": "LCS_READ_ONLY", "error_message": "read only"}))
                            }
                            "bad_reply" => Err("bad reply: failed to decode protobuf message".into()),
                            _ => Err("IPC request timed out after 30s".into()),
                        };
                    }
                    Err("KiCad answered AS_UNHANDLED: no handler available".into())
                })
            }
        }
        let k_to = TimeoutOrMutate { sym_path: tmp.path().join("TimedOut.kicad_sym"), mode: "timeout" };
        let err = run(
            &k_to,
            &doc,
            &json!({"action": "create_lib", "kind": "symbol", "scope": "project", "name": "TimedOut"}),
            false,
        )
        .await
        .unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(tmp.path().join("TimedOut.kicad_sym").is_file(), "ambiguous timeout must not delete scaffolded library");

        let k_br = TimeoutOrMutate { sym_path: tmp.path().join("BadReply.kicad_sym"), mode: "bad_reply" };
        let err = run(
            &k_br,
            &doc,
            &json!({"action": "create_lib", "kind": "symbol", "scope": "project", "name": "BadReply"}),
            false,
        )
        .await
        .unwrap_err();
        assert!(err.contains("bad reply:"), "{err}");
        assert!(tmp.path().join("BadReply.kicad_sym").is_file(), "ambiguous bad reply must not delete scaffolded library");

        let mut_path = tmp.path().join("Mutated.kicad_sym");
        let k_mut = TimeoutOrMutate { sym_path: mut_path.clone(), mode: "mutate_reject" };
        let err = run(
            &k_mut,
            &doc,
            &json!({"action": "create_lib", "kind": "symbol", "scope": "project", "name": "Mutated"}),
            false,
        )
        .await
        .unwrap_err();
        assert!(err.contains("LCS_READ_ONLY"), "{err}");
        assert!(mut_path.is_file(), "symbol file modified during RPC must never be deleted on rollback");

        // 4. Older runtime (unsupported GetLibraryTable) updating an existing row's URI must NOT claim `file+reload`
        //    even if `ReloadLibrary` returns `LCS_OK` for the existing nickname.
        let mock_old = MockCall::new(false);
        run(
            &mock_old,
            &doc,
            &json!({"action": "add", "kind": "footprint", "scope": "project", "name": "Exist", "uri": "Old.pretty"}),
            true,
        )
        .await
        .unwrap();
        let upd = run(
            &mock_old,
            &doc,
            &json!({"action": "update", "kind": "footprint", "scope": "project", "name": "Exist", "uri": "New.pretty"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(upd["via"], "file", "{upd}");
        assert_eq!(upd["reloaded"], false, "{upd}");
        assert!(upd["reload_note"].as_str().unwrap_or("").contains("reopen the project"), "{upd}");
    }

    #[tokio::test]
    async fn easyeda_json_auto_infers_plugin_type_and_update_preserves_uri() {
        let tmp = crate::plat::tmp::dir("libtable-easyeda");
        let doc = tmp.path().join("NVMe.kicad_pcb");
        std::fs::create_dir_all(tmp.path().join("vendor")).unwrap();
        std::fs::write(tmp.path().join("vendor/bridge.json"), "{}").unwrap();
        let mock = MockCall::new(false);

        // Add EasyEDA JSON without specifying `type`: auto-inferred!
        let res = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "add", "name": "JMicron", "uri": "vendor/bridge.json", "descr": "C9900110183"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(res["row"]["type"], "EasyEDA / JLCEDA Std");
        assert_eq!(res["type_inferred"], true);
        assert_eq!(res["target_exists"], true);

        // Update only `descr` without re-specifying `uri` or `type`
        let upd = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "update", "name": "JMicron", "descr": "JMS583 bridge"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(upd["row"]["uri"], "${KIPRJMOD}/vendor/bridge.json");
        assert_eq!(upd["row"]["type"], "EasyEDA / JLCEDA Std");
        assert_eq!(upd["row"]["descr"], "JMS583 bridge");

        // List falls back to disk and reports exists: true
        let listed = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "list", "kind": "footprint", "scope": "project"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(listed["tables"][0]["via"], "disk");
        assert_eq!(listed["tables"][0]["rows"][0]["name"], "JMicron");
        assert_eq!(listed["tables"][0]["rows"][0]["exists"], true);

        // Remove entry
        let rem = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "remove", "name": "JMicron"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(rem["removed"], true);
        // Optional remove of missing succeeds
        let rem2 = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "remove", "name": "JMicron", "optional": true}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(rem2["removed"], false);
    }

}
