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

/// Structured self-documentation for `describe` / `harness_guide`.
pub fn describe_spec() -> Value {
    json!({
        "verb": "lib_table",
        "summary": "List, add, update, upsert, remove, or scaffold project/global sym-lib-table and fp-lib-table entries.",
        "actions": VALID_ACTIONS,
        "keys": {
            "action": "list | add | update | upsert | remove | delete | create_lib (default: list)",
            "kind": "symbol | footprint | both (list defaults to both; writes infer from uri or document type)",
            "scope": "project | global | both (list defaults to both; writes default to project; both is invalid on writes)",
            "name": "Library nickname (alias: nickname); required for add/update/upsert/remove/create_lib",
            "uri": "Library path or ${VAR}/... URI (alias: path); relative paths auto-normalize to ${KIPRJMOD}/...",
            "type": "Canonical KiCad plugin type (alias: plugin_type); auto-inferred from extension (.json -> EasyEDA / JLCEDA Std)",
            "descr": "Description string (alias: description)",
            "options": "Plugin options string",
            "disabled": "bool (default false)",
            "hidden": "bool (default false)",
            "create": "bool (default false; true for create_lib) — scaffold empty .kicad_sym or .pretty if missing",
            "reload": "bool (default true) — call ReloadLibrary with LTS_PROJECT/LTS_GLOBAL after disk write",
            "optional": "bool (default false) — for remove/delete, succeed with removed:false if absent",
            "substituted": "bool (default false) — for list, expand ${KIPRJMOD} in returned URIs"
        },
        "plugin_types": {
            "symbol": SYM_PLUGIN_TYPES,
            "footprint": FP_PLUGIN_TYPES
        },
        "examples": [
            {"lib_table": "list"},
            {"lib_table": {"action": "create_lib", "kind": "symbol", "name": "Drive", "descr": "Project symbols"}},
            {"lib_table": {"action": "upsert", "kind": "footprint", "name": "JMicron", "uri": "vendor/bridge.json", "descr": "C9900110183"}},
            {"lib_table": {"action": "update", "kind": "footprint", "name": "LOTES", "type": "EasyEDA / JLCEDA Std"}},
            {"lib_table": {"action": "remove", "kind": "footprint", "name": "OldLib", "optional": true}}
        ]
    })
}

fn is_ipc_unsupported(err: &str) -> bool {
    err.contains("AS_UNHANDLED")
        || err.contains("no handler available")
        || err.contains("unknown message type")
        || err.contains("schema")
        || err.contains("NO_SCHEMA")
        || err.contains("not running")
        || err.contains("actor stopped")
        || err.contains("no KiCad")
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
    let exists = path.is_file();
    let rows: Vec<Value> = if exists {
        match std::fs::read_to_string(path) {
            Ok(text) => libtables::parse_rows(&text, kind.head())
                .unwrap_or_default()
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
                .collect(),
            Err(_) => vec![],
        }
    } else {
        vec![]
    };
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
                    let b = brief(resp);
                    let rows: Vec<Value> = b["rows"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|r| {
                            let uri = r["uri"].as_str().unwrap_or("");
                            let resolved = libtables::resolve_project_uri(uri, project_dir);
                            json!({
                                "name": r["nickname"].as_str().unwrap_or(""),
                                "type": r["plugin_type"].as_str().unwrap_or("KiCad"),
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
                        "path": b["table"]["path"].as_str().unwrap_or(""),
                        "valid": b["table"]["valid"].as_bool().unwrap_or(true),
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
        if removed {
            crate::ckpt::write_atomic(&path, &[updated.as_bytes()])
                .map_err(|e| format!("could not write {}: {e}", path.display()))?;
        }
        return Ok(json!({
            "action": "remove",
            "kind": kind.as_str(),
            "scope": scope.as_str(),
            "name": name,
            "path": path.to_string_lossy(),
            "removed": removed,
            "via": "file",
        }));
    }

    // add / update / upsert / create_lib
    let existing_text = std::fs::read_to_string(&path).ok();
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

    let row = TableRow {
        name: name.clone(),
        plugin_type: plugin_type.clone(),
        uri: uri.clone(),
        options,
        descr,
        disabled,
        hidden,
    };

    // Prefer KiCad IPC (Wing 1 `AddLibraryTableEntry` / `UpdateLibraryTableEntry` with
    // `LibraryTableEntry.plugin_type` = field 100); gracefully fall back to atomic S-expr
    // table editing + `ReloadLibrary` when talking to an older runtime without those handlers.
    let ipc_entry = json!({
        "nickname": row.name,
        "uri": row.uri,
        "type": kind.proto_type(),
        "scope": scope.proto_scope(),
        "description": row.descr,
        "disabled": row.disabled,
        "hidden": row.hidden,
        "plugin_type": row.plugin_type,
    });
    let ipc_attempt: Option<Result<(&str, Value), String>> = match action {
        "add" => Some(
            c.call(
                &format!("{C}AddLibraryTableEntry"),
                json!({"entry": ipc_entry, "scope": scope.proto_scope()}),
            )
            .await
            .map(|r| ("AddLibraryTableEntry", r)),
        ),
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
                Err(e) => Some(Err(e)),
            }
        }
        _ => None,
    };
    if let Some(attempt) = ipc_attempt {
        match attempt {
            Ok((rpc, resp)) => {
                let b = brief(resp);
                check_lib_cmd_status(rpc, &row.name, &b)?;
                let (reloaded, reload_note) = if do_reload {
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
            Err(e) if is_ipc_unsupported(&e) => {}
            Err(e) => return Err(e),
        }
    }

    let mode = match action {
        "add" => UpsertMode::AddOnly,
        "update" => UpsertMode::UpdateOnly,
        _ => UpsertMode::Upsert,
    };
    let (updated, existed) = libtables::upsert_row(existing_text.as_deref(), kind.head(), &row, mode)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not create directory {}: {e}", parent.display()))?;
    }
    crate::ckpt::write_atomic(&path, &[updated.as_bytes()])
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;

    let (reloaded, reload_note) = if do_reload {
        try_reload(c, kind, scope, &row.name).await
    } else {
        (false, None)
    };
    let via = if reloaded { "file+reload" } else { "file" };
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

    struct MockCall {
        ipc_table_ops: bool,
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl MockCall {
        fn new(ipc_table_ops: bool) -> Self {
            Self { ipc_table_ops, calls: Mutex::new(vec![]) }
        }
        fn recorded(&self) -> Vec<(String, Value)> {
            self.calls.lock().unwrap().clone()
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

    #[test]
    fn validate_catches_bad_inputs_with_actionable_errors() {
        assert!(validate(&json!("list"), true).is_ok());
        assert!(!is_mutating(&json!("list")));
        assert!(is_mutating(&json!({"action": "create_lib", "name": "Drive"})));

        let e = validate(&json!({"action": "bogus"}), true).unwrap_err();
        assert!(e.contains("valid actions"), "{e}");

        let e = validate(&json!({"action": "add", "name": "X", "uri": "x.pretty", "bad_key": 1}), true).unwrap_err();
        assert!(e.contains("unknown lib_table key `bad_key`"), "{e}");

        let e = validate(&json!({"action": "add", "name": "X", "uri": "x.pretty", "scope": "both"}), true).unwrap_err();
        assert!(e.contains("LTS_BOTH"), "{e}");

        let e = validate(&json!({"action": "add", "name": "X", "uri": "x.pretty", "type": "NotAPlugin"}), true).unwrap_err();
        assert!(e.contains("EasyEDA / JLCEDA Std"), "{e}");

        let e = validate(&json!({"action": "add", "name": "X"}), true).unwrap_err();
        assert!(e.contains("requires `uri`"), "{e}");
    }

    #[tokio::test]
    async fn create_lib_scaffolds_library_writes_table_and_reloads() {
        let tmp = crate::plat::tmp::dir("libtable-create");
        let doc = tmp.path().join("NVMe.kicad_sch");
        let mock = MockCall::new(false);

        let res = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "create_lib", "name": "Drive", "descr": "Project symbols"}),
            false,
        )
        .await
        .unwrap();

        assert_eq!(res["created_library"], true);
        assert_eq!(res["reloaded"], true);
        assert_eq!(res["via"], "file+reload");
        assert_eq!(res["row"]["uri"], "${KIPRJMOD}/Drive.kicad_sym");
        assert_eq!(res["row"]["type"], "KiCad");
        assert!(tmp.path().join("Drive.kicad_sym").is_file());
        let table = std::fs::read_to_string(tmp.path().join("sym-lib-table")).unwrap();
        assert!(table.contains("(name \"Drive\")") && table.contains("${KIPRJMOD}/Drive.kicad_sym"), "{table}");

        let calls = mock.recorded();
        assert!(calls.iter().any(|(t, m)| t.ends_with("ReloadLibrary") && m["scope"] == "LTS_PROJECT" && m["type"] == "LT_SYMBOL"));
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

    #[tokio::test]
    async fn uses_wing1_ipc_handlers_when_runtime_supports_them() {
        let tmp = crate::plat::tmp::dir("libtable-ipc");
        let doc = tmp.path().join("Board.kicad_pcb");
        let mock = MockCall::new(true);

        let add = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "add", "name": "Custom", "uri": "Custom.pretty", "create": true}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(add["via"], "ipc");
        assert_eq!(add["created_library"], true);
        assert!(tmp.path().join("Custom.pretty").is_dir());

        let listed = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "list", "kind": "footprint", "scope": "project"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(listed["tables"][0]["via"], "ipc");
        assert_eq!(listed["tables"][0]["rows"][0]["name"], "IPC_Lib");

        let rem = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "remove", "name": "Custom"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(rem["via"], "ipc");
        assert_eq!(rem["removed"], true);

        let pts = run(
            &mock,
            &doc.to_string_lossy(),
            &json!({"action": "plugin_types", "kind": "footprint"}),
            true,
        )
        .await
        .unwrap();
        assert_eq!(pts["via"], "ipc");
        assert_eq!(pts["types"].as_array().unwrap().len(), 2);

        // Offline/older runtime falls back to static plugin types
        let old = MockCall::new(false);
        let pts_static = run(&old, &doc.to_string_lossy(), &json!("plugin_types"), true)
            .await
            .unwrap();
        assert_eq!(pts_static["via"], "static");
        assert!(pts_static["types"].as_array().unwrap().len() >= 10);
    }
}
