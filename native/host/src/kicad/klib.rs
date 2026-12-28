//! Structured KiCad library inspection and search (`lib_inspect` / `lib_search`, P1-7).
//!
//! Resolves project and global `sym-lib-table` / `fp-lib-table` files (including nested
//! `(type "Table")` entries and KiCad `${...}` path variables) and parses `.kicad_sym`,
//! `.kicad_symdir`, and `.pretty/*.kicad_mod` files directly with `sexpr`, returning
//! structured JSON for pins, fields, pads, courtyard bounding boxes, and 3D model paths.
//! Completely read-only: never opens or mutates any KiCad document.

use super::libtables;
use super::sexpr::{self, Sx};
use crate::hub::Hub;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const LIB_OPS: [&str; 2] = ["lib_inspect", "lib_search"];

/// Return the op verb if `op` is `lib_inspect` or `lib_search`.
pub fn lib_verb(op: &Value) -> Option<&'static str> {
    let o = op.as_object()?;
    LIB_OPS.iter().find(|v| o.contains_key(**v)).copied()
}

pub fn is_lib_op(op: &Value) -> bool {
    lib_verb(op).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibKind {
    Symbol,
    Footprint,
}

impl LibKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LibKind::Symbol => "symbol",
            LibKind::Footprint => "footprint",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibEntry {
    pub kind: LibKind,
    pub nickname: String,
    pub scope: &'static str, // "project" | "global"
    pub path: PathBuf,
}

/// Resolved KiCad symbol and footprint library index for a project + runtime.
#[derive(Clone, Debug)]
pub struct LibIndex {
    pub symbols: Vec<LibEntry>,
    pub footprints: Vec<LibEntry>,
    vars: HashMap<String, String>,
}

fn r4(v: f64) -> f64 {
    let q = (v * 1e4).round() / 1e4;
    if q == 0.0 { 0.0 } else { q }
}

fn fx(x: &Sx, i: usize) -> f64 {
    x.arg(i).trim().parse::<f64>().unwrap_or(0.0)
}

fn has_flag(x: &Sx, name: &str) -> bool {
    let k = x.get(name);
    if !matches!(k, Sx::End) {
        return k.args().is_empty() || k.arg(0) != "no";
    }
    x.args().iter().any(|a| matches!(a, Sx::Atom(s) if s == name))
}

fn share_kicad_dir(runtime_root: &Path) -> Option<PathBuf> {
    [
        runtime_root.join("share").join("kicad"),
        runtime_root.join("KiCad.app").join("Contents").join("SharedSupport"),
        runtime_root.join("Contents").join("SharedSupport"),
        runtime_root.join("SharedSupport"),
    ]
    .into_iter()
    .find(|p| p.is_dir())
}

fn expand_vars(raw: &str, vars: &HashMap<String, String>) -> String {
    let mut cur = raw.to_string();
    for _ in 0..8 {
        let mut out = String::with_capacity(cur.len());
        let mut rest = cur.as_str();
        let mut changed = false;
        while let Some(i) = rest.find("${") {
            out.push_str(&rest[..i]);
            let after = &rest[i + 2..];
            let Some(j) = after.find('}') else {
                out.push_str(&rest[i..]);
                rest = "";
                break;
            };
            let name = &after[..j];
            if let Some(val) = vars.get(name).filter(|v| !v.is_empty()) {
                out.push_str(val);
                changed = true;
            } else {
                // Unknown or non-allowlisted variable: keep literal text and advance past `}`
                out.push_str(&rest[i..i + 2 + j + 1]);
            }
            rest = &after[j + 1..];
        }
        out.push_str(rest);
        if !changed {
            return out;
        }
        cur = out;
    }
    cur
}

fn validate_item_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name == "."
        || name == ".."
    {
        return Err(format!("invalid library item name `{name}`"));
    }
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(()),
        _ => Err(format!("invalid library item name `{name}`")),
    }
}

fn build_vars(project_dir: Option<&Path>, runtime_root: Option<&Path>) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    if let Some(p) = project_dir {
        vars.insert("KIPRJMOD".into(), p.to_string_lossy().into_owned());
    }
    let share = runtime_root.and_then(share_kicad_dir);
    let set_dir = |vars: &mut HashMap<String, String>, keys: &[&str], sub: &str| {
        let candidate = share
            .as_ref()
            .map(|s| s.join(sub))
            .filter(|p| p.exists())
            .or_else(|| {
                keys.iter()
                    .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()).map(PathBuf::from))
            });
        if let Some(dir) = candidate {
            let s = dir.to_string_lossy().into_owned();
            for k in keys {
                vars.entry((*k).to_string()).or_insert_with(|| s.clone());
            }
        }
    };
    set_dir(&mut vars, &["KICAD10_SYMBOL_DIR", "KICAD9_SYMBOL_DIR", "KICAD_SYMBOL_DIR"], "symbols");
    set_dir(&mut vars, &["KICAD10_FOOTPRINT_DIR", "KICAD9_FOOTPRINT_DIR", "KICAD_FOOTPRINT_DIR"], "footprints");
    set_dir(&mut vars, &["KICAD10_3DMODEL_DIR", "KICAD9_3DMODEL_DIR", "KICAD_3DMODEL_DIR"], "3dmodels");
    set_dir(&mut vars, &["KICAD10_TEMPLATE_DIR", "KICAD9_TEMPLATE_DIR", "KICAD_TEMPLATE_DIR"], "template");
    set_dir(&mut vars, &["BACKPLANE_KICAD_LIBRARY"], "backplane-library");
    vars
}

fn read_lib_table_recursive(
    table_path: &Path,
    kind: LibKind,
    scope: &'static str,
    vars: &HashMap<String, String>,
    visited: &mut HashSet<PathBuf>,
    depth: u32,
    out: &mut Vec<LibEntry>,
) {
    if depth > 4 || !table_path.is_file() {
        return;
    }
    let canon = std::fs::canonicalize(table_path).unwrap_or_else(|_| table_path.to_path_buf());
    if !visited.insert(canon) {
        return;
    }
    let Ok(bytes) = std::fs::read(table_path) else { return };
    let root = sexpr::parse(&bytes);
    for lib in root.all("lib") {
        let name = lib.attr("name").trim();
        let ty = lib.attr("type").trim();
        let uri_raw = lib.attr("uri").trim();
        if uri_raw.is_empty() {
            continue;
        }
        let expanded = expand_vars(uri_raw, vars);
        let path = PathBuf::from(&expanded);
        let path = if path.is_relative() {
            table_path.parent().map(|d| d.join(&path)).unwrap_or(path)
        } else {
            path
        };
        if ty.eq_ignore_ascii_case("Table") {
            read_lib_table_recursive(&path, kind, scope, vars, visited, depth + 1, out);
        } else if !name.is_empty() && path.exists() {
            out.push(LibEntry {
                kind,
                nickname: name.to_string(),
                scope,
                path,
            });
        }
    }
}

fn scan_dir_libs(dir: &Path, kind: LibKind, scope: &'static str, out: &mut Vec<LibEntry>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else { continue };
        match kind {
            LibKind::Symbol => {
                if p.is_dir() {
                    if let Some(nick) = fname.strip_suffix(".kicad_symdir") {
                        out.push(LibEntry { kind, nickname: nick.to_string(), scope, path: p });
                    }
                } else if p.is_file() {
                    if let Some(nick) = fname.strip_suffix(".kicad_sym") {
                        out.push(LibEntry { kind, nickname: nick.to_string(), scope, path: p });
                    }
                }
            }
            LibKind::Footprint => {
                if p.is_dir() {
                    if let Some(nick) = fname.strip_suffix(".pretty") {
                        out.push(LibEntry { kind, nickname: nick.to_string(), scope, path: p });
                    }
                }
            }
        }
    }
}

fn dedup_entries(entries: Vec<LibEntry>) -> Vec<LibEntry> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        if seen.insert(e.nickname.clone()) {
            out.push(e);
        }
    }
    out
}

impl LibIndex {
    /// Discover all project and global symbol & footprint libraries.
    pub fn discover(
        project_dir: Option<&Path>,
        runtime_root: Option<&Path>,
        config_root: Option<&Path>,
        settings_version: Option<&str>,
    ) -> Self {
        Self::discover_inner(project_dir, runtime_root, config_root, settings_version, true)
    }

    /// Discover libraries using only the explicitly supplied directories (no host `/usr/share/kicad` or env fallback).
    pub fn discover_isolated(
        project_dir: Option<&Path>,
        runtime_root: Option<&Path>,
        config_root: Option<&Path>,
        settings_version: Option<&str>,
    ) -> Self {
        Self::discover_inner(project_dir, runtime_root, config_root, settings_version, false)
    }

    fn discover_inner(
        project_dir: Option<&Path>,
        runtime_root: Option<&Path>,
        config_root: Option<&Path>,
        settings_version: Option<&str>,
        include_system: bool,
    ) -> Self {
        let vars = build_vars(project_dir, runtime_root);
        let mut sym_raw = Vec::new();
        let mut fp_raw = Vec::new();
        let mut vis_sym = HashSet::new();
        let mut vis_fp = HashSet::new();

        // 1. Project tables & local project directory libraries (highest priority)
        if let Some(proj) = project_dir {
            read_lib_table_recursive(&proj.join("sym-lib-table"), LibKind::Symbol, "project", &vars, &mut vis_sym, 0, &mut sym_raw);
            read_lib_table_recursive(&proj.join("fp-lib-table"), LibKind::Footprint, "project", &vars, &mut vis_fp, 0, &mut fp_raw);
            scan_dir_libs(proj, LibKind::Symbol, "project", &mut sym_raw);
            scan_dir_libs(proj, LibKind::Footprint, "project", &mut fp_raw);
        }

        // 2. Global user tables (for the runtime's settings version)
        if let (Some(cfg), Some(ver)) = (config_root, settings_version) {
            let dir = cfg.join(ver);
            read_lib_table_recursive(&dir.join("sym-lib-table"), LibKind::Symbol, "global", &vars, &mut vis_sym, 0, &mut sym_raw);
            read_lib_table_recursive(&dir.join("fp-lib-table"), LibKind::Footprint, "global", &vars, &mut vis_fp, 0, &mut fp_raw);
        }

        // 3. Runtime default tables (and their nested KiCad template tables)
        if let Some(rt) = runtime_root {
            if let Some(t) = libtables::default_table(rt, "sym-lib-table") {
                read_lib_table_recursive(&t, LibKind::Symbol, "global", &vars, &mut vis_sym, 0, &mut sym_raw);
            }
            if let Some(t) = libtables::default_table(rt, "fp-lib-table") {
                read_lib_table_recursive(&t, LibKind::Footprint, "global", &vars, &mut vis_fp, 0, &mut fp_raw);
            }
            if let Some(share) = share_kicad_dir(rt) {
                scan_dir_libs(&share.join("symbols"), LibKind::Symbol, "global", &mut sym_raw);
                scan_dir_libs(&share.join("footprints"), LibKind::Footprint, "global", &mut fp_raw);
                let bp_libs = share.join("backplane-library").join("libraries");
                scan_dir_libs(&bp_libs, LibKind::Symbol, "global", &mut sym_raw);
                scan_dir_libs(&bp_libs, LibKind::Footprint, "global", &mut fp_raw);
            }
        }

        // 4. Environment / standard system directories
        if include_system {
            for key in ["KICAD10_SYMBOL_DIR", "KICAD9_SYMBOL_DIR", "KICAD_SYMBOL_DIR"] {
                if let Ok(d) = std::env::var(key) {
                    if !d.is_empty() {
                        scan_dir_libs(Path::new(&d), LibKind::Symbol, "global", &mut sym_raw);
                    }
                }
            }
            for key in ["KICAD10_FOOTPRINT_DIR", "KICAD9_FOOTPRINT_DIR", "KICAD_FOOTPRINT_DIR"] {
                if let Ok(d) = std::env::var(key) {
                    if !d.is_empty() {
                        scan_dir_libs(Path::new(&d), LibKind::Footprint, "global", &mut fp_raw);
                    }
                }
            }
            for d in ["/usr/share/kicad/symbols", "/usr/local/share/kicad/symbols"] {
                scan_dir_libs(Path::new(d), LibKind::Symbol, "global", &mut sym_raw);
            }
            for d in ["/usr/share/kicad/footprints", "/usr/local/share/kicad/footprints"] {
                scan_dir_libs(Path::new(d), LibKind::Footprint, "global", &mut fp_raw);
            }
        }

        Self {
            symbols: dedup_entries(sym_raw),
            footprints: dedup_entries(fp_raw),
            vars,
        }
    }

    /// Convenience builder from a document path and the hub's KiCad runtime root/version.
    pub fn for_path(doc_path: &str, runtime_root: &str, runtime_version: &str) -> Self {
        let proj = Path::new(doc_path).parent();
        let rt = (!runtime_root.is_empty()).then(|| Path::new(runtime_root));
        let cfg = libtables::config_root();
        let ver = libtables::settings_version(runtime_version);
        Self::discover(proj, rt, cfg.as_deref(), ver.as_deref())
    }

    /// What a design check of a project may read of libraries, for the revision of a kept report (checkrun.rs): the project's and the
    /// person's tables, and the libraries' files (of the runtime's own libraries only the library itself: they are installed with it).
    /// None when a table names a place that cannot be told from here, or there is too much to look at.
    pub fn check_inputs(project_dir: &Path, runtime_root: &str, runtime_version: &str, config_root: Option<&Path>) -> Option<Vec<PathBuf>> {
        const MOST: usize = 20_000;
        let root = (!runtime_root.is_empty()).then(|| Path::new(runtime_root));
        let own = root.and_then(share_kicad_dir);
        let version = libtables::settings_version(runtime_version);
        let index = Self::discover_isolated(Some(project_dir), root, config_root, version.as_deref());
        let mut out = vec![];
        let mut tables: Vec<PathBuf> = vec![];
        for dir in [Some(project_dir.to_path_buf()), config_root.zip(version).map(|(c, v)| c.join(v))].into_iter().flatten() { tables.extend(["sym-lib-table", "fp-lib-table"].map(|n| dir.join(n))) }
        let mut at = 0;
        while let Some(table) = tables.get(at).cloned() {
            at += 1;
            if at > 64 { return None }
            if let Ok(bytes) = std::fs::read(&table) {
                for lib in sexpr::parse(&bytes).all("lib") {
                    let uri = expand_vars(lib.attr("uri").trim(), &index.vars);
                    if uri.contains("${") || uri.contains("://") { return None }
                    let place = table.parent()?.join(&uri);
                    if lib.attr("type").trim().eq_ignore_ascii_case("Table") { if !tables.contains(&place) { tables.push(place) } } else { out.push(place) }
                }
            }
            out.push(table);
        }
        out.extend(index.symbols.iter().chain(&index.footprints).map(|e| e.path.clone()));
        out.sort(); out.dedup();
        let mut files = vec![];
        for p in out {
            if p.is_dir() && !own.as_ref().is_some_and(|r| p.starts_with(r)) {
                for e in std::fs::read_dir(&p).ok()?.flatten() { files.push(e.path()) }
                if files.len() > MOST { return None }
            }
            files.push(p);
        }
        Some(files)
    }

    fn find_sym_entry(&self, nick: &str) -> Option<&LibEntry> {
        self.symbols.iter().find(|e| e.nickname == nick)
    }

    fn find_fp_entry(&self, nick: &str) -> Option<&LibEntry> {
        self.footprints.iter().find(|e| e.nickname == nick)
    }

    /// Inspect one or more symbols / footprints.
    pub fn inspect(&self, arg: &Value, prefer_footprint: bool) -> Result<Value, String> {
        // Multi-id batch: {ids: ["Device:R", ...], kind?}
        if let Some(ids) = arg.get("ids").and_then(Value::as_array) {
            let kind_opt = parse_kind(arg.get("kind").and_then(Value::as_str))?;
            let mut items = Vec::with_capacity(ids.len());
            for id_v in ids {
                let Some(id_s) = id_v.as_str() else {
                    items.push(json!({"error": "each entry in ids must be a \"Library:Name\" string"}));
                    continue;
                };
                match self.inspect_one(id_s, kind_opt, prefer_footprint) {
                    Ok(v) => items.push(v),
                    Err(e) => items.push(json!({"id": id_s, "error": e})),
                }
            }
            return Ok(json!({"items": items}));
        }

        let (id_str, kind_opt) = match arg {
            Value::String(s) => (s.clone(), None),
            Value::Object(o) => {
                let explicit_kind = parse_kind(o.get("kind").and_then(Value::as_str))?;
                if let Some(s) = o.get("symbol").and_then(Value::as_str) {
                    (s.to_string(), Some(LibKind::Symbol))
                } else if let Some(s) = o.get("footprint").and_then(Value::as_str) {
                    (s.to_string(), Some(LibKind::Footprint))
                } else if let Some(s) = o.get("id").and_then(Value::as_str) {
                    (s.to_string(), explicit_kind)
                } else if let (Some(lib), Some(name)) = (
                    o.get("library").and_then(Value::as_str),
                    o.get("name").and_then(Value::as_str),
                ) {
                    (format!("{lib}:{name}"), explicit_kind)
                } else {
                    return Err("lib_inspect: pass \"Library:Name\" or {id|symbol|footprint|ids, kind?, library?, name?}".into());
                }
            }
            _ => {
                return Err("lib_inspect: pass \"Library:Name\" or {id|symbol|footprint|ids, kind?, library?, name?}".into());
            }
        };

        self.inspect_one(&id_str, kind_opt, prefer_footprint)
    }

    fn inspect_one(
        &self,
        id: &str,
        kind_opt: Option<LibKind>,
        prefer_footprint: bool,
    ) -> Result<Value, String> {
        let Some((lib, name)) = id.split_once(':') else {
            return Err(format!("lib_inspect `{id}`: expected \"Library:Name\""));
        };
        if lib.is_empty() || name.is_empty() {
            return Err(format!("lib_inspect `{id}`: library and name must both be non-empty"));
        }

        let order = match kind_opt {
            Some(k) => vec![k],
            None if prefer_footprint => vec![LibKind::Footprint, LibKind::Symbol],
            None => vec![LibKind::Symbol, LibKind::Footprint],
        };

        let mut last_err = None;
        for kind in order {
            match kind {
                LibKind::Symbol => match self.inspect_symbol(lib, name) {
                    Ok(v) => return Ok(v),
                    Err(e) => last_err = Some(e),
                },
                LibKind::Footprint => match self.inspect_footprint(lib, name) {
                    Ok(v) => return Ok(v),
                    Err(e) => last_err = Some(e),
                },
            }
        }
        Err(last_err.unwrap_or_else(|| format!("`{id}` not found in project or global libraries")))
    }

    fn inspect_symbol(&self, lib: &str, name: &str) -> Result<Value, String> {
        let entry = self
            .find_sym_entry(lib)
            .ok_or_else(|| format!("symbol library `{lib}` not found in project or global sym-lib-table"))?;
        let (sym, file_path) = load_symbol_from_entry(entry, name, 0)?;
        let default_footprint = sym
            .fields
            .get("Footprint")
            .cloned()
            .unwrap_or_default();

        let pins_json: Vec<Value> = sym
            .pins
            .iter()
            .map(|p| {
                json!({
                    "number": p.number,
                    "name": p.name,
                    "electrical_type": p.electrical_type,
                    "pos": [r4(p.pos.0), r4(p.pos.1)],
                    "orientation": p.orientation,
                    "length": r4(p.length),
                    "unit": p.unit,
                    "hidden": p.hidden,
                })
            })
            .collect();

        let fields_map: Map<String, Value> = sym
            .fields
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();

        Ok(json!({
            "kind": "symbol",
            "id": format!("{lib}:{name}"),
            "library": lib,
            "name": name,
            "scope": entry.scope,
            "path": file_path.to_string_lossy(),
            "power": sym.power,
            "units": sym.units,
            "default_footprint": default_footprint,
            "fields": Value::Object(fields_map),
            "pins": pins_json,
            "body_bbox": sym.body_bbox.map(|b| json!([r4(b[0]), r4(b[1]), r4(b[2]), r4(b[3])])),
        }))
    }

    fn inspect_footprint(&self, lib: &str, name: &str) -> Result<Value, String> {
        validate_item_name(name)?;
        let entry = self
            .find_fp_entry(lib)
            .ok_or_else(|| format!("footprint library `{lib}` not found in project or global fp-lib-table"))?;
        let file_path = entry.path.join(format!("{name}.kicad_mod"));
        if !file_path.is_file() {
            let near = near_names(&list_fp_names(entry), name);
            let mut msg = format!("footprint `{lib}:{name}` not found in {}", entry.path.display());
            if !near.is_empty() {
                msg.push_str(&format!(" (did you mean: {}?)", near.join(", ")));
            }
            return Err(msg);
        }
        let bytes = std::fs::read(&file_path)
            .map_err(|e| format!("failed to read {}: {e}", file_path.display()))?;
        let parsed = parse_footprint(&bytes, &self.vars)
            .ok_or_else(|| format!("failed to parse footprint S-expression in {}", file_path.display()))?;

        let courtyard_size = parsed
            .courtyard_bbox
            .map(|b| json!([r4(b[2] - b[0]), r4(b[3] - b[1])]));

        Ok(json!({
            "kind": "footprint",
            "id": format!("{lib}:{name}"),
            "library": lib,
            "name": name,
            "scope": entry.scope,
            "path": file_path.to_string_lossy(),
            "layer": parsed.layer,
            "attr": parsed.attr,
            "descr": parsed.descr,
            "tags": parsed.tags,
            "pads": parsed.pads,
            "courtyard_bbox": parsed.courtyard_bbox.map(|b| json!([r4(b[0]), r4(b[1]), r4(b[2]), r4(b[3])])),
            "courtyard_size": courtyard_size,
            "models": parsed.models,
        }))
    }

    /// Search symbols and/or footprints by query, library, and scope.
    pub fn search(&self, arg: &Value) -> Result<Value, String> {
        let (query, kind_opt, lib_filter, scope_filter, limit) = match arg {
            Value::String(q) => (q.clone(), None, None, None, 30usize),
            Value::Object(o) => {
                let q = o.get("query").and_then(Value::as_str).unwrap_or("").to_string();
                let k = parse_kind(o.get("kind").and_then(Value::as_str))?;
                let lib = o.get("library").and_then(Value::as_str).map(str::to_string);
                let scope = match o.get("scope").and_then(Value::as_str) {
                    None | Some("") | Some("all") => None,
                    Some("project") => Some("project"),
                    Some("global") => Some("global"),
                    Some(other) => return Err(format!("lib_search.scope must be \"project\", \"global\", or \"all\", not `{other}`")),
                };
                let lim = o.get("limit").and_then(Value::as_u64).unwrap_or(30).clamp(1, 200) as usize;
                (q, k, lib, scope, lim)
            }
            Value::Null => (String::new(), None, None, None, 30usize),
            _ => return Err("lib_search: pass a query string or {query?, kind?, library?, scope?, limit?}".into()),
        };

        let lib_low = lib_filter.as_deref().map(str::to_lowercase);
        let tokens: Vec<String> = query
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        // If both query and library are empty, return the list of available libraries.
        if tokens.is_empty() && lib_low.is_none() {
            let mut libs = Vec::new();
            let include_sym = kind_opt.is_none() || kind_opt == Some(LibKind::Symbol);
            let include_fp = kind_opt.is_none() || kind_opt == Some(LibKind::Footprint);
            if include_sym {
                for e in &self.symbols {
                    if scope_filter.is_some_and(|s| s != e.scope) { continue }
                    libs.push(json!({"kind": "symbol", "library": e.nickname, "scope": e.scope, "path": e.path.to_string_lossy()}));
                }
            }
            if include_fp {
                for e in &self.footprints {
                    if scope_filter.is_some_and(|s| s != e.scope) { continue }
                    libs.push(json!({"kind": "footprint", "library": e.nickname, "scope": e.scope, "path": e.path.to_string_lossy()}));
                }
            }
            let total = libs.len();
            let truncated = total > limit;
            libs.truncate(limit);
            return Ok(json!({
                "query": query,
                "kind": kind_opt.map(LibKind::as_str).unwrap_or("all"),
                "total": total,
                "truncated": truncated,
                "libraries": libs,
            }));
        }

        // Collect scored matches: (score, scope_rank, id, entry_json)
        let mut hits: Vec<(u8, u8, String, Value)> = Vec::new();
        let include_sym = kind_opt.is_none() || kind_opt == Some(LibKind::Symbol);
        let include_fp = kind_opt.is_none() || kind_opt == Some(LibKind::Footprint);

        let mut check_lib = |entry: &LibEntry, names: Vec<String>| {
            let nick_low = entry.nickname.to_lowercase();
            let scope_rank = if entry.scope == "project" { 0u8 } else { 1u8 };
            for name in names {
                let name_low = name.to_lowercase();
                let id_low = format!("{nick_low}:{name_low}");
                if !tokens.iter().all(|t| id_low.contains(t.as_str())) {
                    continue;
                }
                let q_low = query.trim().to_lowercase();
                let score = if q_low.is_empty() {
                    2
                } else if name_low == q_low || id_low == q_low {
                    0
                } else if name_low.starts_with(&q_low) || id_low.starts_with(&q_low) {
                    1
                } else {
                    2
                };
                let id = format!("{}:{name}", entry.nickname);
                hits.push((
                    score,
                    scope_rank,
                    id.clone(),
                    json!({
                        "kind": entry.kind.as_str(),
                        "id": id,
                        "library": entry.nickname,
                        "name": name,
                        "scope": entry.scope,
                    }),
                ));
            }
        };

        if include_sym {
            for e in &self.symbols {
                if scope_filter.is_some_and(|s| s != e.scope) { continue }
                if let Some(lf) = &lib_low {
                    if !e.nickname.to_lowercase().contains(lf.as_str()) { continue }
                }
                check_lib(e, list_sym_names(e));
            }
        }
        if include_fp {
            for e in &self.footprints {
                if scope_filter.is_some_and(|s| s != e.scope) { continue }
                if let Some(lf) = &lib_low {
                    if !e.nickname.to_lowercase().contains(lf.as_str()) { continue }
                }
                check_lib(e, list_fp_names(e));
            }
        }

        hits.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let total = hits.len();
        let truncated = total > limit;
        let matches: Vec<Value> = hits.into_iter().take(limit).map(|h| h.3).collect();

        Ok(json!({
            "query": query,
            "kind": kind_opt.map(LibKind::as_str).unwrap_or("all"),
            "total": total,
            "truncated": truncated,
            "matches": matches,
        }))
    }
}

fn parse_kind(s: Option<&str>) -> Result<Option<LibKind>, String> {
    match s {
        None | Some("") | Some("all") => Ok(None),
        Some("symbol") | Some("sym") => Ok(Some(LibKind::Symbol)),
        Some("footprint") | Some("fp") => Ok(Some(LibKind::Footprint)),
        Some(other) => Err(format!("kind must be \"symbol\", \"footprint\", or \"all\", not `{other}`")),
    }
}

/// Dispatch one `lib_inspect` or `lib_search` op against an existing `LibIndex`.
pub fn run_op(index: &LibIndex, verb: &str, arg: &Value, prefer_footprint: bool) -> Result<Value, String> {
    match verb {
        "lib_inspect" => index.inspect(arg, prefer_footprint),
        "lib_search" => index.search(arg),
        _ => Err(format!("unknown library op `{verb}`")),
    }
}

/// Run a batch consisting solely of `lib_inspect` / `lib_search` ops offline (without opening KiCad).
pub async fn run_offline(hub: &Arc<Hub>, path: &str, ops: &[Value]) -> (bool, Value) {
    let rt = super::ipc::runtime(hub).await;
    let doc_path = path.to_string();
    let prefer_fp = doc_path.ends_with(".kicad_pcb");
    let ops_owned: Vec<Value> = ops.to_vec();
    let res = tokio::task::spawn_blocking(move || {
        let idx = LibIndex::for_path(&doc_path, &rt.root, &rt.version);
        let mut results = Vec::with_capacity(ops_owned.len());
        let mut ok = true;
        for op in &ops_owned {
            let verb = lib_verb(op).unwrap_or("");
            let arg = &op[verb];
            match run_op(&idx, verb, arg, prefer_fp) {
                Ok(v) => results.push(v),
                Err(e) => {
                    ok = false;
                    results.push(json!({"error": e}));
                }
            }
        }
        (ok, results)
    })
    .await;

    match res {
        Ok((ok, results)) => (
            ok,
            json!({
                "results": results,
                "saved": false,
                "served_by": Value::Null,
                "note": "read only: library inspection did not open or modify any document",
            }),
        ),
        Err(e) => (false, json!({"error": e.to_string()})),
    }
}

// ---------------------------------------------------------------------------
// Symbol parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct ParsedPin {
    number: String,
    name: String,
    electrical_type: String,
    pos: (f64, f64),
    orientation: i64,
    length: f64,
    unit: u32,
    hidden: bool,
}

#[derive(Clone, Debug)]
struct ParsedSym {
    power: bool,
    fields: HashMap<String, String>,
    pins: Vec<ParsedPin>,
    units: Vec<u32>,
    body_bbox: Option<[f64; 4]>,
    extends: String,
}

fn unit_style(name: &str) -> Option<(u32, u32)> {
    let (rest, s) = name.rsplit_once('_')?;
    let (_, u) = rest.rsplit_once('_')?;
    if u.is_empty() || s.is_empty() || !u.bytes().all(|b| b.is_ascii_digit()) || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((u.parse().ok()?, s.parse().ok()?))
}

fn parse_symbol_sx(s: &Sx) -> ParsedSym {
    let mut fields = HashMap::new();
    for p in s.all("property") {
        let k = p.arg(0);
        if !k.is_empty() {
            fields.insert(k.to_string(), p.arg(1).to_string());
        }
    }
    let mut pins = Vec::new();
    let mut sub_units = Vec::new();
    let mut pts: Vec<(f64, f64)> = Vec::new();

    for sub in s.all("symbol") {
        let Some((u, _st)) = unit_style(sub.arg(0)) else { continue };
        if u > 0 && !sub_units.contains(&u) {
            sub_units.push(u);
        }
        for g in sub.args() {
            match g.name() {
                "pin" => {
                    let at = g.get("at");
                    let x = fx(at, 0);
                    let y = fx(at, 1);
                    let orient = (fx(at, 2).round() as i64).rem_euclid(360);
                    let len = fx(g.get("length"), 0);
                    let (dx, dy) = match orient {
                        90 => (0.0, 1.0),
                        180 => (-1.0, 0.0),
                        270 => (0.0, -1.0),
                        _ => (1.0, 0.0),
                    };
                    let hidden = has_flag(g, "hide");
                    if !hidden {
                        pts.push((x + dx * len, y + dy * len));
                    }
                    pins.push(ParsedPin {
                        number: g.get("number").arg(0).to_string(),
                        name: g.get("name").arg(0).to_string(),
                        electrical_type: g.arg(0).to_string(),
                        pos: (x, y),
                        orientation: orient,
                        length: len,
                        unit: u,
                        hidden,
                    });
                }
                "rectangle" => {
                    pts.push((fx(g.get("start"), 0), fx(g.get("start"), 1)));
                    pts.push((fx(g.get("end"), 0), fx(g.get("end"), 1)));
                }
                "polyline" | "bezier" => {
                    for p in g.get("pts").all("xy") {
                        pts.push((fx(p, 0), fx(p, 1)));
                    }
                }
                "circle" => {
                    let c = g.get("center");
                    let r = fx(g.get("radius"), 0);
                    pts.push((fx(c, 0) - r, fx(c, 1) - r));
                    pts.push((fx(c, 0) + r, fx(c, 1) + r));
                }
                "arc" => {
                    for k in ["start", "mid", "end"] {
                        let p = g.get(k);
                        if !matches!(p, Sx::End) {
                            pts.push((fx(p, 0), fx(p, 1)));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    sub_units.sort();
    let units = if sub_units.is_empty() { vec![1] } else { sub_units };
    let body_bbox = bbox_of_pts(&pts);
    ParsedSym {
        power: !matches!(s.get("power"), Sx::End),
        fields,
        pins,
        units,
        body_bbox,
        extends: s.attr("extends").to_string(),
    }
}

fn find_symbol_in_bytes(bytes: &[u8], name: &str) -> Option<(ParsedSym, Option<ParsedSym>)> {
    let forms = sexpr::forms(bytes)?;
    let find_named = |want: &str| -> Option<ParsedSym> {
        let head = format!("(symbol \"{}\"", want.replace('\\', "\\\\").replace('"', "\\\""));
        forms
            .iter()
            .find(|f| f.starts_with(head.as_bytes()))
            .map(|f| parse_symbol_sx(&sexpr::parse(f)))
            .or_else(|| {
                forms
                    .iter()
                    .map(|f| sexpr::parse(f))
                    .find(|x| x.name() == "symbol" && x.arg(0) == want)
                    .map(|x| parse_symbol_sx(&x))
            })
    };
    let s = find_named(name)?;
    let parent = if s.extends.is_empty() { None } else { find_named(&s.extends) };
    Some((s, parent))
}

fn load_symbol_from_entry(entry: &LibEntry, name: &str, depth: u32) -> Result<(ParsedSym, PathBuf), String> {
    if depth > 8 {
        return Err(format!("symbol `{}:{name}` exceeds extends inheritance depth", entry.nickname));
    }
    if entry.path.is_dir() {
        validate_item_name(name)?;
    }
    let file_path = if entry.path.is_dir() {
        entry.path.join(format!("{name}.kicad_sym"))
    } else {
        entry.path.clone()
    };
    if !file_path.is_file() {
        let near = near_names(&list_sym_names(entry), name);
        let mut msg = format!("symbol `{}:{name}` not found in {}", entry.nickname, entry.path.display());
        if !near.is_empty() {
            msg.push_str(&format!(" (did you mean: {}?)", near.join(", ")));
        }
        return Err(msg);
    }
    let bytes = std::fs::read(&file_path)
        .map_err(|e| format!("failed to read {}: {e}", file_path.display()))?;
    let Some((mut sym, sib_parent)) = find_symbol_in_bytes(&bytes, name) else {
        let near = near_names(&list_sym_names(entry), name);
        let mut msg = format!("symbol `{}:{name}` not found in {}", entry.nickname, file_path.display());
        if !near.is_empty() {
            msg.push_str(&format!(" (did you mean: {}?)", near.join(", ")));
        }
        return Err(msg);
    };
    if !sym.extends.is_empty() {
        let parent_name = std::mem::take(&mut sym.extends);
        if entry.path.is_dir() {
            validate_item_name(&parent_name)?;
        }
        let parent = match sib_parent {
            Some(p) => p,
            None => load_symbol_from_entry(entry, &parent_name, depth + 1)?.0,
        };
        let mut merged_fields = parent.fields;
        for (k, v) in sym.fields {
            merged_fields.insert(k, v);
        }
        sym = ParsedSym {
            power: sym.power || parent.power,
            fields: merged_fields,
            pins: parent.pins,
            units: parent.units,
            body_bbox: parent.body_bbox,
            extends: String::new(),
        };
    }
    Ok((sym, file_path))
}

// ---------------------------------------------------------------------------
// Footprint parsing
// ---------------------------------------------------------------------------

struct ParsedFp {
    layer: String,
    attr: Vec<String>,
    descr: String,
    tags: String,
    pads: Vec<Value>,
    courtyard_bbox: Option<[f64; 4]>,
    models: Vec<Value>,
}

fn is_courtyard_layer(layer: &str) -> bool {
    matches!(layer, "F.CrtYd" | "B.CrtYd" | "*.CrtYd")
}

fn parse_footprint(bytes: &[u8], vars: &HashMap<String, String>) -> Option<ParsedFp> {
    let root = sexpr::parse(bytes);
    if !matches!(root.name(), "footprint" | "module") {
        return None;
    }
    let layer = root.attr("layer").to_string();
    let attr: Vec<String> = root
        .get("attr")
        .args()
        .iter()
        .map(|a| a.text().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let mut descr = root.attr("descr").to_string();
    if descr.is_empty() {
        for p in root.all("property") {
            if p.arg(0) == "Description" {
                descr = p.arg(1).to_string();
                break;
            }
        }
    }
    let tags = root.attr("tags").to_string();

    let mut pads = Vec::new();
    for pad in root.all("pad") {
        let number = pad.arg(0).to_string();
        let pad_type = pad.arg(1).to_string();
        let shape = pad.arg(2).to_string();
        let at = pad.get("at");
        let (ax, ay) = (r4(fx(at, 0)), r4(fx(at, 1)));
        let rot = r4(fx(at, 2));
        let sz = pad.get("size");
        let (sw, sh) = (r4(fx(sz, 0)), r4(fx(sz, 1)));

        let drill_sx = pad.get("drill");
        let drill = if matches!(drill_sx, Sx::End) {
            Value::Null
        } else if drill_sx.arg(0) == "oval" {
            json!({"shape": "oval", "size": [r4(fx(drill_sx, 1)), r4(fx(drill_sx, 2))]})
        } else if drill_sx.args().len() >= 2 && drill_sx.arg(1).trim().parse::<f64>().is_ok() {
            json!({"shape": "oval", "size": [r4(fx(drill_sx, 0)), r4(fx(drill_sx, 1))]})
        } else {
            json!(r4(fx(drill_sx, 0)))
        };

        let layers: Vec<String> = pad
            .get("layers")
            .args()
            .iter()
            .map(|a| a.text().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        pads.push(json!({
            "number": number,
            "type": pad_type,
            "shape": shape,
            "at": [ax, ay],
            "rot": rot,
            "size": [sw, sh],
            "drill": drill,
            "layers": layers,
        }));
    }

    let mut crtyd_pts: Vec<(f64, f64)> = Vec::new();
    for g in root.args() {
        let gname = g.name();
        if !matches!(
            gname,
            "fp_line" | "fp_rect" | "fp_circle" | "fp_arc" | "fp_poly"
                | "gr_line" | "gr_rect" | "gr_circle" | "gr_arc" | "gr_poly"
        ) {
            continue;
        }
        if !is_courtyard_layer(g.attr("layer")) {
            continue;
        }
        match gname {
            "fp_line" | "gr_line" | "fp_rect" | "gr_rect" => {
                crtyd_pts.push((fx(g.get("start"), 0), fx(g.get("start"), 1)));
                crtyd_pts.push((fx(g.get("end"), 0), fx(g.get("end"), 1)));
            }
            "fp_circle" | "gr_circle" => {
                let c = g.get("center");
                let e = g.get("end");
                let (cx, cy) = (fx(c, 0), fx(c, 1));
                let r = (fx(e, 0) - cx).hypot(fx(e, 1) - cy);
                crtyd_pts.push((cx - r, cy - r));
                crtyd_pts.push((cx + r, cy + r));
            }
            "fp_arc" | "gr_arc" => {
                for k in ["start", "mid", "end"] {
                    let p = g.get(k);
                    if !matches!(p, Sx::End) {
                        crtyd_pts.push((fx(p, 0), fx(p, 1)));
                    }
                }
            }
            "fp_poly" | "gr_poly" => {
                for p in g.get("pts").all("xy") {
                    crtyd_pts.push((fx(p, 0), fx(p, 1)));
                }
            }
            _ => {}
        }
    }

    let mut models = Vec::new();
    for m in root.all("model") {
        let raw_path = m.arg(0).to_string();
        if raw_path.is_empty() {
            continue;
        }
        let resolved = expand_vars(&raw_path, vars);
        let exists = Path::new(&resolved).is_file();
        models.push(json!({
            "path": raw_path,
            "resolved_path": resolved,
            "exists": exists,
        }));
    }

    Some(ParsedFp {
        layer,
        attr,
        descr,
        tags,
        pads,
        courtyard_bbox: bbox_of_pts(&crtyd_pts),
        models,
    })
}

fn bbox_of_pts(pts: &[(f64, f64)]) -> Option<[f64; 4]> {
    let first = *pts.first()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first.0, first.1, first.0, first.1);
    for &(x, y) in &pts[1..] {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    Some([x0, y0, x1, y1])
}

// ---------------------------------------------------------------------------
// Fast name listing & fuzzy suggestions
// ---------------------------------------------------------------------------

fn list_fp_names(entry: &LibEntry) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(&entry.path) else { return vec![] };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|s| s.strip_suffix(".kicad_mod"))
                .map(str::to_string)
        })
        .collect();
    names.sort();
    names
}

fn list_sym_names(entry: &LibEntry) -> Vec<String> {
    if entry.path.is_dir() {
        let Ok(rd) = std::fs::read_dir(&entry.path) else { return vec![] };
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                e.file_name()
                    .to_str()
                    .and_then(|s| s.strip_suffix(".kicad_sym"))
                    .map(str::to_string)
            })
            .collect();
        names.sort();
        return names;
    }
    let Ok(bytes) = std::fs::read(&entry.path) else { return vec![] };
    let Some(forms) = sexpr::forms(&bytes) else { return vec![] };
    let mut names = Vec::new();
    for f in forms {
        if let Some(name) = extract_top_symbol_name(f) {
            names.push(name);
        }
    }
    names.sort();
    names
}

fn extract_top_symbol_name(form: &[u8]) -> Option<String> {
    let rest = form.strip_prefix(b"(symbol")?;
    let first = *rest.first()?;
    if first > b' ' {
        return None;
    }
    let trimmed = rest.iter().position(|b| *b > b' ').map(|i| &rest[i..])?;
    if trimmed.first() == Some(&b'"') {
        let mut out = Vec::new();
        let mut i = 1;
        while i < trimmed.len() {
            let b = trimmed[i];
            if b == b'\\' && i + 1 < trimmed.len() {
                out.push(trimmed[i + 1]);
                i += 2;
            } else if b == b'"' {
                return String::from_utf8(out).ok();
            } else {
                out.push(b);
                i += 1;
            }
        }
        None
    } else {
        let end = trimmed
            .iter()
            .position(|b| *b <= b' ' || *b == b')' || *b == b'(')
            .unwrap_or(trimmed.len());
        std::str::from_utf8(&trimmed[..end]).ok().map(str::to_string)
    }
}

fn near_names(all: &[String], want: &str) -> Vec<String> {
    let low = want.to_lowercase();
    let mut scored: Vec<(usize, &String)> = all
        .iter()
        .map(|n| (edit_distance(&n.to_lowercase(), &low), n))
        .filter(|(d, n)| *d <= n.len().max(want.len()) / 2 + 1)
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(b.1)));
    scored.into_iter().take(5).map(|(_, n)| n.clone()).collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1)
                .min(cur[j - 1] + 1)
                .min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYM_DEVICE: &str = r#"(kicad_symbol_lib
  (version 20241209)
  (symbol "R_Base"
    (property "Reference" "R" (at 0 0 0))
    (property "Value" "R_Base" (at 0 -1 0))
    (property "Footprint" "Resistor_SMD:R_0402_1005Metric" (at 0 0 0))
    (property "Datasheet" "https://example.com/r.pdf" (at 0 0 0))
    (symbol "R_Base_0_1"
      (rectangle (start -1.016 -2.54) (end 1.016 2.54))
    )
    (symbol "R_Base_1_1"
      (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))
      (pin passive line (at 0 -3.81 90) (length 1.27) (name "~") (number "2"))
    )
  )
  (symbol "R_Derived" (extends "R_Base")
    (property "Value" "10k" (at 0 -1 0))
    (property "MPN" "RC0402FR-0710KL" (at 0 0 0))
  )
  (symbol "Dual_OpAmp"
    (property "Reference" "U" (at 0 0 0))
    (property "Value" "Dual_OpAmp" (at 0 0 0))
    (symbol "Dual_OpAmp_1_1"
      (pin input line (at -5.08 2.54 0) (length 2.54) (name "+") (number "3"))
      (pin output line (at 5.08 0 180) (length 2.54) (name "OUT") (number "1"))
    )
    (symbol "Dual_OpAmp_2_1"
      (pin input line (at -5.08 2.54 0) (length 2.54) (name "+") (number "5"))
      (pin output line (at 5.08 0 180) (length 2.54) (name "OUT") (number "7"))
    )
    (symbol "Dual_OpAmp_3_1"
      (pin power_in line (at 0 5.08 270) (length 2.54) (name "V+") (number "8"))
      (pin power_in line (at 0 -5.08 90) (length 2.54) (name "V-") (number "4"))
    )
  )
)"#;

    const FP_0402: &str = r#"(footprint "R_0402_1005Metric"
  (layer "F.Cu")
  (descr "Resistor SMD 0402")
  (tags "resistor smd")
  (attr smd)
  (fp_rect (start -0.93 -0.47) (end 0.93 0.47) (layer "F.CrtYd"))
  (pad "1" smd roundrect (at -0.51 0) (size 0.54 0.64) (layers "F.Cu" "F.Mask" "F.Paste"))
  (pad "2" smd roundrect (at 0.51 0 90) (size 0.54 0.64) (layers "F.Cu" "F.Mask" "F.Paste"))
  (model "${KICAD10_3DMODEL_DIR}/Resistor_SMD.3dshapes/R_0402_1005Metric.step")
)"#;

    const FP_HEADER: &str = r#"(footprint "Conn_Slot"
  (layer "F.Cu")
  (attr through_hole)
  (fp_line (start -2.0 -1.5) (end 2.0 -1.5) (layer "F.CrtYd"))
  (fp_line (start 2.0 -1.5) (end 2.0 4.0) (layer "F.CrtYd"))
  (fp_circle (center 0 0) (end 1.0 0) (layer "B.CrtYd"))
  (pad "1" thru_hole circle (at 0 0) (size 1.7 1.7) (drill 1.0) (layers "*.Cu" "*.Mask"))
  (pad "2" thru_hole oval (at 0 2.54) (size 2.0 3.0) (drill oval 1.2 2.2) (layers "*.Cu" "*.Mask"))
)"#;

    fn make_fixture() -> (crate::plat::tmp::TempDir, LibIndex) {
        let t = crate::plat::tmp::dir("klib-test");
        let proj = t.path().join("proj");
        let rt = t.path().join("rt");
        let share = rt.join("share/kicad");
        let cfg = t.path().join("cfg");
        std::fs::create_dir_all(proj.join("Local.pretty")).unwrap();
        std::fs::create_dir_all(share.join("symbols")).unwrap();
        std::fs::create_dir_all(share.join("footprints/Resistor_SMD.pretty")).unwrap();
        std::fs::create_dir_all(share.join("footprints/Connector.pretty")).unwrap();
        std::fs::create_dir_all(share.join("template")).unwrap();
        std::fs::create_dir_all(share.join("3dmodels/Resistor_SMD.3dshapes")).unwrap();
        std::fs::create_dir_all(cfg.join("10.99")).unwrap();

        // Global template tables (nested via type "Table")
        std::fs::write(
            share.join("template/sym-lib-table"),
            "(sym_lib_table (version 7)\n  (lib (name \"Device\") (type \"KiCad\") (uri \"${KICAD10_SYMBOL_DIR}/Device.kicad_sym\") (options \"\") (descr \"\"))\n)\n",
        ).unwrap();
        std::fs::write(
            share.join("template/fp-lib-table"),
            "(fp_lib_table (version 7)\n  (lib (name \"Resistor_SMD\") (type \"KiCad\") (uri \"${KICAD10_FOOTPRINT_DIR}/Resistor_SMD.pretty\") (options \"\") (descr \"\"))\n  (lib (name \"Connector\") (type \"KiCad\") (uri \"${KICAD10_FOOTPRINT_DIR}/Connector.pretty\") (options \"\") (descr \"\"))\n)\n",
        ).unwrap();

        // User global tables referencing the nested template tables
        std::fs::write(
            cfg.join("10.99/sym-lib-table"),
            "(sym_lib_table (version 7)\n  (lib (name \"KiCad\") (type \"Table\") (uri \"${KICAD10_TEMPLATE_DIR}/sym-lib-table\") (options \"\") (descr \"\"))\n)\n",
        ).unwrap();
        std::fs::write(
            cfg.join("10.99/fp-lib-table"),
            "(fp_lib_table (version 7)\n  (lib (name \"KiCad\") (type \"Table\") (uri \"${KICAD10_TEMPLATE_DIR}/fp-lib-table\") (options \"\") (descr \"\"))\n)\n",
        ).unwrap();

        // Global libraries + 3D model
        std::fs::write(share.join("symbols/Device.kicad_sym"), SYM_DEVICE).unwrap();
        std::fs::write(share.join("footprints/Resistor_SMD.pretty/R_0402_1005Metric.kicad_mod"), FP_0402).unwrap();
        std::fs::write(share.join("footprints/Connector.pretty/Conn_Slot.kicad_mod"), FP_HEADER).unwrap();
        std::fs::write(share.join("3dmodels/Resistor_SMD.3dshapes/R_0402_1005Metric.step"), "ISO-10303-21;").unwrap();

        // Project library overriding "Local" + shadowing nothing yet
        std::fs::write(
            proj.join("fp-lib-table"),
            "(fp_lib_table (version 7)\n  (lib (name \"Local\") (type \"KiCad\") (uri \"${KIPRJMOD}/Local.pretty\") (options \"\") (descr \"\"))\n)\n",
        ).unwrap();
        std::fs::write(proj.join("Local.pretty/MyPart.kicad_mod"), FP_0402).unwrap();

        let idx = LibIndex::discover_isolated(Some(&proj), Some(&rt), Some(&cfg), Some("10.99"));
        (t, idx)
    }

    #[test]
    fn inspects_symbol_with_extends_and_multi_unit() {
        let (_t, idx) = make_fixture();

        // Derived symbol inherits pins + default_footprint from R_Base, overrides Value and adds MPN
        let v = idx.inspect(&json!("Device:R_Derived"), false).unwrap();
        assert_eq!(v["kind"], "symbol");
        assert_eq!(v["scope"], "global");
        assert_eq!(v["default_footprint"], "Resistor_SMD:R_0402_1005Metric");
        assert_eq!(v["fields"]["Value"], "10k");
        assert_eq!(v["fields"]["MPN"], "RC0402FR-0710KL");
        assert_eq!(v["fields"]["Reference"], "R");
        let pins = v["pins"].as_array().unwrap();
        assert_eq!(pins.len(), 2);
        assert_eq!(pins[0]["number"], "1");
        assert_eq!(pins[0]["electrical_type"], "passive");
        assert_eq!(pins[0]["pos"], json!([0.0, 3.81]));
        assert_eq!(pins[0]["orientation"], 270);
        assert_eq!(pins[0]["unit"], 1);

        // Multi-unit symbol reports all units and per-pin unit numbers
        let op = idx.inspect(&json!({"symbol": "Device:Dual_OpAmp"}), false).unwrap();
        assert_eq!(op["units"], json!([1, 2, 3]));
        assert_eq!(op["pins"].as_array().unwrap().len(), 6);
        assert_eq!(op["pins"][4]["electrical_type"], "power_in");
        assert_eq!(op["pins"][4]["unit"], 3);
    }

    #[test]
    fn inspects_footprints_pads_drills_courtyard_and_models() {
        let (_t, idx) = make_fixture();

        let smd = idx.inspect(&json!("Resistor_SMD:R_0402_1005Metric"), true).unwrap();
        assert_eq!(smd["kind"], "footprint");
        assert_eq!(smd["layer"], "F.Cu");
        assert_eq!(smd["attr"], json!(["smd"]));
        assert_eq!(smd["courtyard_bbox"], json!([-0.93, -0.47, 0.93, 0.47]));
        assert_eq!(smd["courtyard_size"], json!([1.86, 0.94]));
        let pads = smd["pads"].as_array().unwrap();
        assert_eq!(pads.len(), 2);
        assert_eq!(pads[0]["type"], "smd");
        assert_eq!(pads[0]["shape"], "roundrect");
        assert_eq!(pads[0]["at"], json!([-0.51, 0.0]));
        assert_eq!(pads[0]["size"], json!([0.54, 0.64]));
        assert!(pads[0]["drill"].is_null());
        assert_eq!(pads[1]["rot"], 90.0);
        let models = smd["models"].as_array().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["exists"], true);

        let th = idx.inspect(&json!({"footprint": "Connector:Conn_Slot"}), true).unwrap();
        assert_eq!(th["courtyard_bbox"], json!([-2.0, -1.5, 2.0, 4.0]));
        let tpads = th["pads"].as_array().unwrap();
        assert_eq!(tpads[0]["drill"], 1.0);
        assert_eq!(tpads[1]["drill"], json!({"shape": "oval", "size": [1.2, 2.2]}));
    }

    #[test]
    fn expand_vars_never_reads_arbitrary_env_and_rejects_path_traversal() {
        // Arbitrary env vars (like PATH or HOME) must NOT be expanded
        let vars = HashMap::new();
        assert_eq!(expand_vars("${PATH}/secret.step", &vars), "${PATH}/secret.step");
        assert_eq!(expand_vars("${UNKNOWN_A}/${UNKNOWN_B}/x", &vars), "${UNKNOWN_A}/${UNKNOWN_B}/x");

        // Path traversal / separators in item names are rejected
        assert!(validate_item_name("R_0402_1005Metric").is_ok());
        assert!(validate_item_name("../secret").is_err());
        assert!(validate_item_name("a/b").is_err());
        assert!(validate_item_name(r"a\b").is_err());
        assert!(validate_item_name("/etc/passwd").is_err());
        assert!(validate_item_name("..").is_err());

        let (_t, idx) = make_fixture();
        assert!(idx.inspect(&json!({"footprint": "Resistor_SMD:../secret"}), true).is_err());
    }
}
