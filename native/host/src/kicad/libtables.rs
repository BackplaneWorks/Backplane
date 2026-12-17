//! The Backplane library reaches a person who already has KiCad tables. A Backplane runtime's default global tables (`default_table`:
//! `<root>/share/kicad/` on Linux and Windows, `<root>/KiCad.app/Contents/SharedSupport/` on macOS) are copied only when the person has
//! none (Linux: its launcher; from bp.13 on every platform KiCad itself, `global-tables-seeded`); a table the person already has keeps
//! what is in it. So when the hub selects a Backplane runtime (`ipc::publish_cad`: at start, after an install, when the KiCad path
//! changes) it adds to the person's table, for that runtime's settings version, each Backplane library entry of the runtime's default
//! table (uri under `${BACKPLANE_KICAD_LIBRARY}`) that the person's lacks by name: Backplane's own libraries arrive on update without a
//! setup step.
//!
//! - Only the Backplane library's entries are added. KiCad's standard ones (the nested `KiCad` table, or a library listed on its own)
//!   are never added or rewritten: where the standard libraries are is the person's choice.
//! - An entry the person's table already names, whatever its path, is theirs and is left alone (no duplicate name, no rewrite).
//! - An entry the hub added once is never added again (`<hub home>/kicad-libtables.json`), so a library the person removed stays removed.
//!   One the hub finds already there (the runtime seeded the table with it, or the person added it) is recorded the same way: removed
//!   later, it is not put back either.
//! - Stock KiCad is never synced: its settings folder (10.0, 9.0) is the person's KiCad, not ours.
//! - A table the person does not have yet is not made here: the runtime copies the whole default at first launch.
//! - The table is replaced whole (written beside it, then renamed) after a copy of it goes to `<hub home>/backups/kicad-libtables/`.
//! KiCad reads its global tables when it starts and writes them only when the person saves a library dialog, so a running KiCad sees
//! the new entries at its next start and does not undo them unless they save that dialog before restarting.
use super::sexpr;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The tables merged, with the s-expression head each must have.
pub const TABLES: &[(&str, &str)] = &[("fp-lib-table", "fp_lib_table"), ("sym-lib-table", "sym_lib_table")];

/// Which library table kind (`sym-lib-table` vs `fp-lib-table`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableKind {
    Symbol,
    Footprint,
}

impl TableKind {
    pub fn filename(self) -> &'static str {
        match self {
            TableKind::Symbol => "sym-lib-table",
            TableKind::Footprint => "fp-lib-table",
        }
    }
    pub fn head(self) -> &'static str {
        match self {
            TableKind::Symbol => "sym_lib_table",
            TableKind::Footprint => "fp_lib_table",
        }
    }
    pub fn proto_type(self) -> &'static str {
        match self {
            TableKind::Symbol => "LT_SYMBOL",
            TableKind::Footprint => "LT_FOOTPRINT",
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            TableKind::Symbol => "symbol",
            TableKind::Footprint => "footprint",
        }
    }
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "symbol" | "sym" | "symbols" | "lt_symbol" | "sym-lib-table" => Ok(TableKind::Symbol),
            "footprint" | "fp" | "footprints" | "lt_footprint" | "fp-lib-table" => Ok(TableKind::Footprint),
            other => Err(format!(
                "invalid lib_table kind `{other}`; expected \"symbol\" or \"footprint\""
            )),
        }
    }
    /// Infer table kind from a library URI/path extension when omitted.
    pub fn infer_from_uri(uri: &str) -> Option<Self> {
        let lower = uri.trim().to_ascii_lowercase();
        if lower.ends_with(".kicad_sym")
            || lower.ends_with(".kicad_symdir")
            || lower.ends_with(".lib")
            || lower.ends_with(".esym")
            || lower.ends_with(".schlib")
            || lower.ends_with("sym-lib-table")
        {
            Some(TableKind::Symbol)
        } else if lower.ends_with(".pretty")
            || lower.ends_with(".pretty/")
            || lower.ends_with(".mod")
            || lower.ends_with(".efoo")
            || lower.ends_with(".pcblib")
            || lower.ends_with("fp-lib-table")
        {
            Some(TableKind::Footprint)
        } else {
            None
        }
    }
}

/// Which library table scope (`project` vs `global`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableScope {
    Project,
    Global,
}

impl TableScope {
    pub fn proto_scope(self) -> &'static str {
        match self {
            TableScope::Project => "LTS_PROJECT",
            TableScope::Global => "LTS_GLOBAL",
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            TableScope::Project => "project",
            TableScope::Global => "global",
        }
    }
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "project" | "lts_project" => Ok(TableScope::Project),
            "global" | "lts_global" => Ok(TableScope::Global),
            "both" | "lts_both" => Err(
                "lib_table mutation scope cannot be \"both\" (KiCad rejects LTS_BOTH on writes); choose \"project\" or \"global\"".into()
            ),
            other => Err(format!(
                "invalid lib_table scope `{other}`; expected \"project\" or \"global\""
            )),
        }
    }
}

/// Canonical KiCad plugin types for symbol library tables.
pub const SYM_PLUGIN_TYPES: &[&str] = &[
    "KiCad",
    "Legacy",
    "EasyEDA / JLCEDA Std",
    "EasyEDA / JLCEDA Pro",
    "Altium Designer",
    "Eagle",
    "CadStar",
    "Table",
    "Database",
    "HTTP",
];

/// Canonical KiCad plugin types for footprint library tables.
pub const FP_PLUGIN_TYPES: &[&str] = &[
    "KiCad",
    "Legacy",
    "EasyEDA / JLCEDA Std",
    "EasyEDA / JLCEDA Pro",
    "Altium Designer",
    "Eagle",
    "GEDA/PCB",
    "Pcbnew",
    "Table",
    "GitLab",
    "HTTP",
];

/// Normalize a user-supplied plugin type string (accepting common aliases like `easyeda`,
/// `easyeda_std`, `jlceda`, `kicad`, `altium`, etc.) to KiCad's exact canonical plugin name.
pub fn normalize_plugin_type(kind: TableKind, raw: &str) -> Result<&'static str, String> {
    let valid = match kind {
        TableKind::Symbol => SYM_PLUGIN_TYPES,
        TableKind::Footprint => FP_PLUGIN_TYPES,
    };
    let trimmed = raw.trim();
    if let Some(&exact) = valid.iter().find(|v| v.eq_ignore_ascii_case(trimmed)) {
        return Ok(exact);
    }
    let canon = match trimmed.to_ascii_lowercase().as_str() {
        "kicad" | "kicad_sym" | "pretty" => "KiCad",
        "legacy" => "Legacy",
        "easyeda" | "easyeda_std" | "easyeda-std" | "easyeda std" | "jlceda" | "jlceda_std"
        | "jlceda-std" | "jlceda std" | "easyeda/jlceda std" | "easyeda (jlceda) std" => "EasyEDA / JLCEDA Std",
        "easyeda_pro" | "easyeda-pro" | "easyeda pro" | "jlceda_pro" | "jlceda-pro"
        | "jlceda pro" | "easyeda/jlceda pro" | "easyeda (jlceda) pro" => "EasyEDA / JLCEDA Pro",
        "altium" | "altium_designer" | "altium-designer" => "Altium Designer",
        "eagle" => "Eagle",
        "cadstar" => "CadStar",
        "geda" | "geda/pcb" => "GEDA/PCB",
        "pcbnew" => "Pcbnew",
        "table" | "nested" => "Table",
        "database" | "db" => "Database",
        "gitlab" => "GitLab",
        "http" | "httplib" => "HTTP",
        _ => {
            return Err(format!(
                "invalid {} library plugin type `{trimmed}`; valid types: {}",
                kind.as_str(),
                valid.join(", ")
            ));
        }
    };
    if valid.contains(&canon) {
        Ok(canon)
    } else {
        Err(format!(
            "plugin type `{canon}` is not valid for {} libraries; valid types: {}",
            kind.as_str(),
            valid.join(", ")
        ))
    }
}

/// Infer KiCad's canonical library plugin type from the library URI extension.
pub fn infer_plugin_type(kind: TableKind, uri: &str) -> &'static str {
    let lower = uri.trim().trim_end_matches(['/', '\\']).to_ascii_lowercase();
    if lower.ends_with(".json") {
        "EasyEDA / JLCEDA Std"
    } else if lower.ends_with(".esym") || lower.ends_with(".efoo") || lower.ends_with(".epro") {
        "EasyEDA / JLCEDA Pro"
    } else if lower.ends_with(".lib") || lower.ends_with(".mod") {
        "Legacy"
    } else if lower.ends_with(".lbr") {
        "Eagle"
    } else if lower.ends_with(".schlib") || lower.ends_with(".pcblib") || lower.ends_with(".intlib") {
        "Altium Designer"
    } else if lower.ends_with("sym-lib-table") || lower.ends_with("fp-lib-table") {
        "Table"
    } else if lower.ends_with(".kicad_dbl") && kind == TableKind::Symbol {
        "Database"
    } else if lower.ends_with(".kicad_httplib") {
        "HTTP"
    } else {
        "KiCad"
    }
}

/// One structured row of a `sym-lib-table` or `fp-lib-table`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableRow {
    pub name: String,
    pub plugin_type: String,
    pub uri: String,
    pub options: String,
    pub descr: String,
    pub disabled: bool,
    pub hidden: bool,
}

impl TableRow {
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "type": self.plugin_type,
            "uri": self.uri,
            "options": self.options,
            "descr": self.descr,
            "disabled": self.disabled,
            "hidden": self.hidden,
        })
    }
}

fn sexpr_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            _ => out.push(ch),
        }
    }
    out
}

/// Format one `(lib ...)` row in KiCad's canonical S-expression syntax.
pub fn format_row(row: &TableRow) -> String {
    let mut s = format!(
        "(lib (name \"{}\")(type \"{}\")(uri \"{}\")(options \"{}\")(descr \"{}\")",
        sexpr_escape(&row.name),
        sexpr_escape(&row.plugin_type),
        sexpr_escape(&row.uri),
        sexpr_escape(&row.options),
        sexpr_escape(&row.descr),
    );
    if row.disabled {
        s.push_str("(disabled)");
    }
    if row.hidden {
        s.push_str("(hidden)");
    }
    s.push(')');
    s
}

/// Minimal valid empty KiCad library table file for `head` (`"sym_lib_table"` or `"fp_lib_table"`).
pub fn empty_table(head: &str) -> String {
    format!("({head}\n  (version 7)\n)\n")
}

/// Parse all `(lib ...)` rows of a table file into structured `TableRow`s.
pub fn parse_rows(text: &str, head: &str) -> Option<Vec<TableRow>> {
    let b = text.as_bytes();
    let first = b.iter().position(|c| *c == b'(')?;
    if !text[first + 1..].trim_start().starts_with(head) {
        return None;
    }
    let forms = sexpr::forms(b)?;
    Some(
        forms
            .into_iter()
            .filter_map(|f| {
                let x = sexpr::parse(f);
                if x.name() != "lib" {
                    return None;
                }
                let name = x.attr("name").to_string();
                if name.is_empty() {
                    return None;
                }
                let disabled = !matches!(x.get("disabled"), sexpr::Sx::End);
                let hidden = !matches!(x.get("hidden"), sexpr::Sx::End);
                Some(TableRow {
                    name,
                    plugin_type: x.attr("type").to_string(),
                    uri: x.attr("uri").to_string(),
                    options: x.attr("options").to_string(),
                    descr: x.attr("descr").to_string(),
                    disabled,
                    hidden,
                })
            })
            .collect(),
    )
}

/// Mutation mode for `upsert_row`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpsertMode {
    AddOnly,
    UpdateOnly,
    Upsert,
}

fn find_lib_span(text: &str, head: &str, nickname: &str) -> Result<Option<(usize, usize)>, String> {
    let b = text.as_bytes();
    let Some(first) = b.iter().position(|c| *c == b'(') else {
        return Err(format!("malformed {head}: missing opening parenthesis"));
    };
    if !text[first + 1..].trim_start().starts_with(head) {
        return Err(format!("malformed table: expected `({head} ...)`"));
    }
    let Some(forms) = sexpr::forms(b) else {
        return Err(format!("malformed {head}: unbalanced S-expression"));
    };
    for f in forms {
        let x = sexpr::parse(f);
        if x.name() == "lib" && x.attr("name") == nickname {
            let start = f.as_ptr() as usize - b.as_ptr() as usize;
            return Ok(Some((start, start + f.len())));
        }
    }
    Ok(None)
}

/// Insert or update a single `(lib ...)` row in `text` (creating an empty table if `text` is `None`),
/// preserving all other rows and formatting byte-for-byte. Returns `(updated_text, existed_before)`.
pub fn upsert_row(
    text: Option<&str>,
    head: &str,
    row: &TableRow,
    mode: UpsertMode,
) -> Result<(String, bool), String> {
    if row.name.trim().is_empty() {
        return Err("lib_table row `name` cannot be empty".into());
    }
    if row.uri.trim().is_empty() {
        return Err("lib_table row `uri` cannot be empty".into());
    }
    let base = match text {
        Some(t) if !t.trim().is_empty() => t.to_string(),
        _ => empty_table(head),
    };
    let span = find_lib_span(&base, head, &row.name)?;
    match (span, mode) {
        (Some(_), UpsertMode::AddOnly) => Err(format!(
            "library `{}` already exists in {head}; use action \"upsert\" or \"update\" to modify it",
            row.name
        )),
        (None, UpsertMode::UpdateOnly) => {
            let existing: Vec<String> = parse_rows(&base, head)
                .unwrap_or_default()
                .into_iter()
                .map(|r| r.name)
                .collect();
            let hint = if existing.is_empty() {
                "table is currently empty".to_string()
            } else {
                format!("existing entries: {}", existing.join(", "))
            };
            Err(format!(
                "library `{}` not found in {head} ({hint}); use action \"add\" or \"upsert\" to create it",
                row.name
            ))
        }
        (Some((start, end)), UpsertMode::UpdateOnly | UpsertMode::Upsert) => {
            let mut out = String::with_capacity(base.len() + 64);
            out.push_str(&base[..start]);
            out.push_str(&format_row(row));
            out.push_str(&base[end..]);
            Ok((out, true))
        }
        (None, UpsertMode::AddOnly | UpsertMode::Upsert) => {
            let entry = Entry { name: row.name.clone(), text: format_row(row) };
            Ok((appended(&base, &[entry]), false))
        }
    }
}

/// Remove a `(lib (name "<nickname>") ...)` row from `text`, preserving all other lines.
/// Returns `(updated_text, removed)`.
pub fn remove_row(
    text: &str,
    head: &str,
    nickname: &str,
    optional: bool,
) -> Result<(String, bool), String> {
    let span = find_lib_span(text, head, nickname)?;
    let Some((start, end)) = span else {
        if optional {
            return Ok((text.to_string(), false));
        }
        let existing: Vec<String> = parse_rows(text, head)
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.name)
            .collect();
        let hint = if existing.is_empty() {
            "table is currently empty".to_string()
        } else {
            format!("existing entries: {}", existing.join(", "))
        };
        return Err(format!("library `{nickname}` not found in {head} ({hint})"));
    };
    // Expand removal to swallow leading horizontal whitespace on the same line and the trailing newline.
    let bytes = text.as_bytes();
    let mut line_start = start;
    while line_start > 0 && matches!(bytes[line_start - 1], b' ' | b'\t') {
        line_start -= 1;
    }
    let mut line_end = end;
    while line_end < bytes.len() && matches!(bytes[line_end], b' ' | b'\t') {
        line_end += 1;
    }
    if line_end < bytes.len() && bytes[line_end] == b'\r' {
        line_end += 1;
    }
    if line_end < bytes.len() && bytes[line_end] == b'\n' {
        line_end += 1;
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..line_start]);
    out.push_str(&text[line_end..]);
    Ok((out, true))
}

/// Normalize a URI for a project-scoped library table entry:
/// - Already `${...}` variable-prefixed URIs are kept as-is.
/// - Relative paths (`vendor/Catalog.kicad_sym`, `./Drive.kicad_sym`) become `${KIPRJMOD}/...`.
/// - Absolute paths inside `project_dir` become `${KIPRJMOD}/<rel>`.
pub fn normalize_project_uri(uri: &str, project_dir: &Path) -> String {
    let trimmed = uri.trim();
    if trimmed.starts_with("${") || trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    let p = Path::new(trimmed);
    if p.is_relative() {
        let cleaned = trimmed.trim_start_matches("./").trim_start_matches(".\\");
        let slash = cleaned.replace('\\', "/");
        return format!("${{KIPRJMOD}}/{slash}");
    }
    if let Ok(rel) = p.strip_prefix(project_dir) {
        let slash = rel.to_string_lossy().replace('\\', "/");
        return format!("${{KIPRJMOD}}/{slash}");
    }
    trimmed.to_string()
}

/// Resolve `${KIPRJMOD}` (if present) or a relative URI against `project_dir` to a filesystem path.
pub fn resolve_project_uri(uri: &str, project_dir: &Path) -> PathBuf {
    let trimmed = uri.trim();
    if let Some(rest) = trimmed.strip_prefix("${KIPRJMOD}/") {
        return project_dir.join(rest);
    }
    if let Some(rest) = trimmed.strip_prefix("${KIPRJMOD}\\") {
        return project_dir.join(rest);
    }
    let p = PathBuf::from(trimmed);
    if p.is_relative() {
        project_dir.join(p)
    } else {
        p
    }
}

/// Scaffold an empty KiCad symbol library (`.kicad_sym`) or footprint library directory (`.pretty`)
/// at `target` if it does not already exist. Returns `Ok(true)` if created, `Ok(false)` if it already existed.
pub fn ensure_library_exists(kind: TableKind, target: &Path) -> Result<bool, String> {
    match kind {
        TableKind::Symbol => {
            if target.exists() {
                return Ok(false);
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("could not create directory {}: {e}", parent.display()))?;
            }
            let empty_sym = "(kicad_symbol_lib\n\t(version 20241209)\n\t(generator \"backplane\")\n\t(generator_version \"10.0\")\n)\n";
            crate::ckpt::write_atomic(target, &[empty_sym.as_bytes()])
                .map_err(|e| format!("could not create symbol library {}: {e}", target.display()))?;
            Ok(true)
        }
        TableKind::Footprint => {
            if target.exists() {
                return Ok(false);
            }
            std::fs::create_dir_all(target)
                .map_err(|e| format!("could not create footprint library {}: {e}", target.display()))?;
            Ok(true)
        }
    }
}

/// One `(lib ...)` entry: its name and its text as the default table writes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry { pub name: String, pub text: String }

/// The entries of a table's text with their names (None when it is not a whole table with that head).
pub fn entries(text: &str, head: &str) -> Option<Vec<Entry>> {
    let b = text.as_bytes();
    let first = b.iter().position(|c| *c == b'(')?;
    if !text[first + 1..].trim_start().starts_with(head) { return None }
    let forms = sexpr::forms(b)?;
    Some(forms.into_iter().filter_map(|f| {
        let x = sexpr::parse(f);
        (x.name() == "lib").then(|| Entry { name: x.attr("name").to_string(), text: String::from_utf8_lossy(f).into_owned() })
    }).filter(|e| !e.name.is_empty()).collect())
}

/// The table's text with `add` appended before its closing parenthesis, one tab-indented line each, as KiCad writes them.
pub fn appended(text: &str, add: &[Entry]) -> String {
    let end = text.trim_end().len().saturating_sub(1);
    let mut out = text[..end].trim_end_matches(['\n', '\r', ' ', '\t']).to_string();
    out.push('\n');
    for e in add { out.push('\t'); out.push_str(&e.text); out.push('\n') }
    out.push_str(")\n");
    out
}

/// Where the Backplane library's entries point: the variable the runtime sets (Linux's launcher) or defaults (KiCad itself from bp.13).
pub const LIBRARY_VAR: &str = "${BACKPLANE_KICAD_LIBRARY}";
/// Whether an entry is one of the Backplane library's: its uri is under `${BACKPLANE_KICAD_LIBRARY}`.
pub fn backplane_entry(e: &Entry) -> bool { sexpr::parse(e.text.as_bytes()).attr("uri").starts_with(LIBRARY_VAR) }

/// What one table needs: the default's Backplane library entries the person's lacks and the hub has not added before. None: nothing to
/// do (no person's table, a table that is not whole, or nothing new).
pub fn plan(default: &str, mine: &str, head: &str, offered: &[String]) -> Option<Vec<Entry>> {
    let want = entries(default, head)?;
    let have: Vec<String> = entries(mine, head)?.into_iter().map(|e| e.name).collect();
    let add: Vec<Entry> = want.into_iter()
        .filter(|e| backplane_entry(e) && !have.contains(&e.name) && !offered.contains(&e.name)).collect();
    (!add.is_empty()).then_some(add)
}

/// The default's Backplane entries the person's table already names and the record does not have yet (None-safe: [] when either is not
/// a whole table).
pub fn seen_here(default: &str, mine: &str, head: &str, offered: &[String]) -> Vec<String> {
    let (Some(want), Some(have)) = (entries(default, head), entries(mine, head)) else { return vec![] };
    let have: Vec<String> = have.into_iter().map(|e| e.name).collect();
    want.into_iter().filter(|e| backplane_entry(e) && have.contains(&e.name) && !offered.contains(&e.name)).map(|e| e.name).collect()
}
/// The runtime's default global table `table` ("fp-lib-table"): `share/kicad/` in the package (Linux, Windows), else the macOS bundle's
/// `KiCad.app/Contents/SharedSupport/` (the package root holds KiCad.app; a root that is the bundle itself has `Contents/`).
pub fn default_table(root: &Path, table: &str) -> Option<PathBuf> {
    [root.join("share").join("kicad"), root.join("KiCad.app").join("Contents").join("SharedSupport"), root.join("Contents").join("SharedSupport")]
        .into_iter().map(|d| d.join(table)).find(|p| p.is_file())
}
/// Whether `version` is a Backplane runtime's ("10.99.0-bp.13"): only those are synced, never stock KiCad's settings.
pub fn backplane_version(version: &str) -> bool { version.contains("-bp.") }

/// KiCad's settings folder name for a runtime version: "10.99.0-bp.13" -> "10.99" (None for one that is not major.minor).
pub fn settings_version(version: &str) -> Option<String> {
    let mut it = version.split(['-', '+']).next()?.split('.');
    let (a, b) = (it.next()?, it.next()?);
    (!a.is_empty() && !b.is_empty() && a.chars().chain(b.chars()).all(|c| c.is_ascii_digit())).then(|| format!("{a}.{b}"))
}

/// The settings root the runtime's launcher writes: `KICAD_CONFIG_HOME`, else `$XDG_CONFIG_HOME/kicad`, else the system's (dirs.rs).
pub fn config_root() -> Option<PathBuf> { crate::plat::dirs::kicad_config_roots().into_iter().next().map(PathBuf::from) }

/// Merge every table of the runtime at `root` (version `version`) into the person's under `config_root`; `hub_home` keeps the record of
/// what was added and the backups. Returns one line per table changed ("fp-lib-table: Backplane_Logo, ..."); errors are said, not raised.
pub fn sync(root: &Path, version: &str, config_root: &Path, hub_home: &Path) -> Vec<String> {
    if !backplane_version(version) { return vec![] }
    let Some(ver) = settings_version(version) else { return vec![] };
    let dir = config_root.join(&ver);
    let record_path = hub_home.join("kicad-libtables.json");
    let mut record: Value = std::fs::read_to_string(&record_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}));
    let (mut said, mut dirty) = (vec![], false);
    for (table, head) in TABLES {
        let Some(default_path) = default_table(root, table) else { continue };
        let mine_path = dir.join(table);
        let (Ok(default), Ok(mine)) = (std::fs::read_to_string(&default_path), std::fs::read_to_string(&mine_path)) else { continue };
        let key = mine_path.to_string_lossy().to_string();
        let mut offered: Vec<String> = record[&key].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        // the Backplane entries the person's table already has count as offered (a seeded table has all of them), so removing one sticks
        let seen = seen_here(&default, &mine, head, &offered);
        if !seen.is_empty() { offered.extend(seen); record[&key] = json!(offered.clone()); dirty = true; }
        let Some(add) = plan(&default, &mine, head, &offered) else { continue };
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let backup = hub_home.join("backups/kicad-libtables").join(format!("{stamp}-{ver}-{table}"));
        if let Err(e) = std::fs::create_dir_all(backup.parent().unwrap_or(hub_home)).and_then(|_| std::fs::write(&backup, &mine)) {
            said.push(format!("{table}: not changed, its backup failed: {e}")); continue
        }
        // read again just before replacing: a table the person saved meanwhile is left for the next time
        if std::fs::read_to_string(&mine_path).ok().as_deref() != Some(mine.as_str()) { continue }
        if let Err(e) = crate::ckpt::write_atomic(&mine_path, &[appended(&mine, &add).as_bytes()]) { said.push(format!("{table}: could not write {}: {e}", mine_path.display())); continue }
        let names: Vec<String> = add.iter().map(|e| e.name.clone()).collect();
        let mut all = offered; all.extend(names.iter().cloned());
        record[&key] = json!(all);
        said.push(format!("{table} {ver}: added {} (backup {})", names.join(", "), backup.display()));
    }
    if dirty || !said.is_empty() { let _ = crate::ckpt::write_atomic(&record_path, &[serde_json::to_string_pretty(&record).unwrap_or_default().as_bytes()]); }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    const DEFAULT: &str = "(fp_lib_table\n  (version 7)\n  (lib (name \"KiCad\")(type \"Table\")(uri \"${KICAD10_TEMPLATE_DIR}/fp-lib-table\")(options \"\")(descr \"Official\"))\n  (lib (name \"Backplane_Logo\")(type \"KiCad\")(uri \"${BACKPLANE_KICAD_LIBRARY}/libraries/Backplane_Logo.pretty\")(options \"\")(descr \"Backplane\"))\n  (lib (name \"Backplane_Shoggoth\")(type \"KiCad\")(uri \"${BACKPLANE_KICAD_LIBRARY}/libraries/Backplane_Shoggoth.pretty\")(options \"\")(descr \"Backplane\"))\n)\n";
    const MINE: &str = "(fp_lib_table\n\t(version 7)\n\t(lib (name \"KiCad\") (type \"Table\") (uri \"/usr/local/share/kicad/template/fp-lib-table\") (options \"\") (descr \"KiCad Default Libraries\"))\n\t(lib (name \"mylib\") (type \"Table\") (uri \"/home/h/lib/fp-lib-table\") (options \"\") (descr \"\"))\n\t(lib (name \"Backplane_Shoggoth\") (type \"KiCad\") (uri \"/mine/Shoggoth.pretty\") (options \"\") (descr \"\"))\n)\n";

    #[test] fn adds_only_what_the_person_lacks_and_keeps_their_own() {
        let add = plan(DEFAULT, MINE, "fp_lib_table", &[]).unwrap();
        assert_eq!(add.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Backplane_Logo"], "KiCad and their own Shoggoth stay theirs");
        let out = appended(MINE, &add);
        assert!(out.starts_with(&MINE[..MINE.len() - 2]), "every line they had is kept as it was: {out}");
        assert!(out.ends_with("\t(lib (name \"Backplane_Logo\")(type \"KiCad\")(uri \"${BACKPLANE_KICAD_LIBRARY}/libraries/Backplane_Logo.pretty\")(options \"\")(descr \"Backplane\"))\n)\n"));
        let names: Vec<String> = entries(&out, "fp_lib_table").unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["KiCad", "mylib", "Backplane_Shoggoth", "Backplane_Logo"]);
        assert_eq!(plan(DEFAULT, &out, "fp_lib_table", &[]), None, "a second pass adds nothing");
    }
    #[test] fn a_name_added_once_is_not_added_again_after_the_person_removes_it() {
        assert_eq!(plan(DEFAULT, MINE, "fp_lib_table", &["Backplane_Logo".into()]), None);
    }
    #[test] fn a_table_that_is_not_whole_or_not_that_kind_is_left_alone() {
        assert_eq!(plan(DEFAULT, "(fp_lib_table\n\t(version 7)\n\t(lib (name \"x\")", "fp_lib_table", &[]), None, "cut short (being written)");
        assert_eq!(plan(DEFAULT, "(sym_lib_table\n\t(version 7)\n)\n", "fp_lib_table", &[]), None, "another table's head");
        assert_eq!(plan("(fp_lib_table (version 7))", MINE, "fp_lib_table", &[]), None, "a default with nothing to add");
    }
    #[test] fn only_the_backplane_librarys_entries_are_added_never_a_standard_one() {
        // a default that lists standard libraries on their own (not only the nested KiCad table): none of them reach the person's table
        let default = "(fp_lib_table\n  (version 7)\n  (lib (name \"KiCad\")(type \"Table\")(uri \"${KICAD10_TEMPLATE_DIR}/fp-lib-table\")(options \"\")(descr \"\"))\n  (lib (name \"Connector_PinHeader_2.54mm\")(type \"KiCad\")(uri \"${KICAD10_FOOTPRINT_DIR}/Connector_PinHeader_2.54mm.pretty\")(options \"\")(descr \"\"))\n  (lib (name \"Backplane_MountingHole\")(type \"KiCad\")(uri \"${BACKPLANE_KICAD_LIBRARY}/libraries/Backplane_MountingHole.pretty\")(options \"\")(descr \"\"))\n)\n";
        let mine = "(fp_lib_table\n\t(version 7)\n\t(lib (name \"mine\") (type \"KiCad\") (uri \"/home/p/mine.pretty\") (options \"\") (descr \"\"))\n)\n";
        let add = plan(default, mine, "fp_lib_table", &[]).unwrap();
        assert_eq!(add.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Backplane_MountingHole"]);
        // the person's bytes are kept: the new table is theirs with one line before the closing parenthesis
        let out = appended(mine, &add);
        assert_eq!(out, format!("{}\t{}\n)\n", &mine[..mine.len() - 2], add[0].text));
        // a default with standard entries only adds nothing
        assert_eq!(plan(&default.replace("${BACKPLANE_KICAD_LIBRARY}", "${KICAD10_FOOTPRINT_DIR}"), mine, "fp_lib_table", &[]), None);
    }
    #[test] fn stock_kicad_is_never_synced_and_macos_tables_are_found_in_the_bundle() {
        let t = crate::plat::tmp::dir("libtables-os");
        let (cfg, home) = (t.path().join("cfg"), t.path().join("hub"));
        std::fs::create_dir_all(cfg.join("10.0")).unwrap(); std::fs::create_dir_all(cfg.join("10.99")).unwrap();
        // stock KiCad: its share/kicad has tables, the person's 10.0 table lacks their entries; nothing happens
        let stock = t.path().join("usr");
        std::fs::create_dir_all(stock.join("share/kicad")).unwrap(); std::fs::write(stock.join("share/kicad/fp-lib-table"), DEFAULT).unwrap();
        std::fs::write(cfg.join("10.0/fp-lib-table"), MINE).unwrap();
        assert!(sync(&stock, "10.0.7", &cfg, &home).is_empty());
        assert_eq!(std::fs::read_to_string(cfg.join("10.0/fp-lib-table")).unwrap(), MINE);
        // a macOS package: the default tables sit in KiCad.app/Contents/SharedSupport
        let mac = t.path().join("backplane-kicad-darwin-arm64-10.99.0-bp.13");
        let ss = mac.join("KiCad.app/Contents/SharedSupport");
        std::fs::create_dir_all(&ss).unwrap(); std::fs::write(ss.join("fp-lib-table"), DEFAULT).unwrap();
        assert_eq!(default_table(&mac, "fp-lib-table"), Some(ss.join("fp-lib-table")));
        assert_eq!(default_table(&mac, "sym-lib-table"), None);
        std::fs::write(cfg.join("10.99/fp-lib-table"), MINE).unwrap();
        let said = sync(&mac, "10.99.0-bp.13", &cfg, &home);
        assert_eq!(said.len(), 1, "{said:?}"); assert!(said[0].starts_with("fp-lib-table 10.99: added Backplane_Logo"), "{said:?}");
        assert!(sync(&mac, "10.99.0-bp.13", &cfg, &home).is_empty(), "a second pass adds nothing");
    }
    #[test] fn a_seeded_entry_the_person_removes_later_is_not_put_back() {
        let t = crate::plat::tmp::dir("libtables-seeded");
        let (root, cfg, home) = (t.path().join("rt"), t.path().join("cfg"), t.path().join("hub"));
        std::fs::create_dir_all(root.join("share/kicad")).unwrap(); std::fs::create_dir_all(cfg.join("10.99")).unwrap();
        std::fs::write(root.join("share/kicad/fp-lib-table"), DEFAULT).unwrap();
        // KiCad seeded the person's table with the whole default: nothing to add, but its Backplane entries are recorded
        std::fs::write(cfg.join("10.99/fp-lib-table"), DEFAULT).unwrap();
        assert!(sync(&root, "10.99.0-bp.13", &cfg, &home).is_empty());
        let rec: Value = serde_json::from_str(&std::fs::read_to_string(home.join("kicad-libtables.json")).unwrap()).unwrap();
        let key = cfg.join("10.99").join("fp-lib-table").to_string_lossy().to_string(); // the record's key is the table's path as the hub joins it
        assert_eq!(rec[&key], json!(["Backplane_Logo", "Backplane_Shoggoth"]), "{rec}");
        assert_eq!(std::fs::read_to_string(cfg.join("10.99/fp-lib-table")).unwrap(), DEFAULT, "the table is not written");
        // the person removes Backplane_Logo: it stays removed
        let without: String = DEFAULT.lines().filter(|l| !l.contains("Backplane_Logo")).map(|l| format!("{l}\n")).collect();
        std::fs::write(cfg.join("10.99/fp-lib-table"), &without).unwrap();
        assert!(sync(&root, "10.99.0-bp.13", &cfg, &home).is_empty());
        assert_eq!(std::fs::read_to_string(cfg.join("10.99/fp-lib-table")).unwrap(), without);
    }
    #[test] fn settings_versions() {
        assert_eq!(settings_version("10.99.0-bp.13").as_deref(), Some("10.99"));
        assert_eq!(settings_version("10.0.7").as_deref(), Some("10.0"));
        assert_eq!(settings_version(""), None); assert_eq!(settings_version("bp"), None);
    }
    #[test] fn sync_merges_once_records_it_and_backs_the_table_up() {
        let t = crate::plat::tmp::dir("libtables-sync");
        let (root, cfg, home) = (t.path().join("rt"), t.path().join("cfg"), t.path().join("hub"));
        std::fs::create_dir_all(root.join("share/kicad")).unwrap(); std::fs::create_dir_all(cfg.join("10.99")).unwrap();
        std::fs::write(root.join("share/kicad/fp-lib-table"), DEFAULT).unwrap();
        std::fs::write(root.join("share/kicad/sym-lib-table"), "(sym_lib_table\n  (version 7)\n  (lib (name \"KiCad\")(type \"Table\")(uri \"x\")(options \"\")(descr \"\"))\n)\n").unwrap();
        std::fs::write(cfg.join("10.99/fp-lib-table"), MINE).unwrap();
        // the 10.0 folder (stock KiCad) has no table of this runtime's version: untouched
        std::fs::create_dir_all(cfg.join("10.0")).unwrap(); std::fs::write(cfg.join("10.0/fp-lib-table"), MINE).unwrap();
        let said = sync(&root, "10.99.0-bp.13", &cfg, &home);
        assert_eq!(said.len(), 1, "{said:?}"); assert!(said[0].starts_with("fp-lib-table 10.99: added Backplane_Logo"), "{said:?}");
        let now = std::fs::read_to_string(cfg.join("10.99/fp-lib-table")).unwrap();
        assert!(now.contains("(name \"Backplane_Logo\")") && now.contains("(name \"mylib\")"));
        assert_eq!(std::fs::read_to_string(cfg.join("10.0/fp-lib-table")).unwrap(), MINE);
        let backups: Vec<_> = std::fs::read_dir(home.join("backups/kicad-libtables")).unwrap().flatten().collect();
        assert_eq!(backups.len(), 1); assert_eq!(std::fs::read_to_string(backups[0].path()).unwrap(), MINE);
        // the person removes it: it is not put back
        std::fs::write(cfg.join("10.99/fp-lib-table"), MINE).unwrap();
        assert!(sync(&root, "10.99.0-bp.13", &cfg, &home).is_empty());
        assert_eq!(std::fs::read_to_string(cfg.join("10.99/fp-lib-table")).unwrap(), MINE);
        // no table of their own yet: the launcher makes it at first launch, not the hub
        std::fs::remove_file(cfg.join("10.99/fp-lib-table")).unwrap();
        assert!(sync(&root, "10.99.0-bp.13", &cfg, &home).is_empty()); assert!(!cfg.join("10.99/fp-lib-table").exists());
    }

    #[test]
    fn plugin_type_normalization_and_inference() {
        assert_eq!(normalize_plugin_type(TableKind::Footprint, "easyeda").unwrap(), "EasyEDA / JLCEDA Std");
        assert_eq!(normalize_plugin_type(TableKind::Footprint, "JLCEDA_STD").unwrap(), "EasyEDA / JLCEDA Std");
        assert_eq!(normalize_plugin_type(TableKind::Footprint, "easyeda_pro").unwrap(), "EasyEDA / JLCEDA Pro");
        assert_eq!(normalize_plugin_type(TableKind::Symbol, "kicad").unwrap(), "KiCad");
        assert_eq!(normalize_plugin_type(TableKind::Symbol, "altium").unwrap(), "Altium Designer");
        let err = normalize_plugin_type(TableKind::Footprint, "BogusPlugin").unwrap_err();
        assert!(err.contains("EasyEDA / JLCEDA Std") && err.contains("KiCad"), "{err}");
        // Database is symbol-only
        assert!(normalize_plugin_type(TableKind::Symbol, "db").is_ok());
        assert!(normalize_plugin_type(TableKind::Footprint, "db").is_err());

        assert_eq!(infer_plugin_type(TableKind::Footprint, "${KIPRJMOD}/vendor/bridge.json"), "EasyEDA / JLCEDA Std");
        assert_eq!(infer_plugin_type(TableKind::Footprint, "${KIPRJMOD}/MyLib.pretty"), "KiCad");
        assert_eq!(infer_plugin_type(TableKind::Symbol, "${KIPRJMOD}/Drive.kicad_sym"), "KiCad");
        assert_eq!(infer_plugin_type(TableKind::Symbol, "vendor/part.esym"), "EasyEDA / JLCEDA Pro");
        assert_eq!(infer_plugin_type(TableKind::Footprint, "vendor/part.PcbLib"), "Altium Designer");
    }

    #[test]
    fn upsert_and_remove_rows_preserve_existing_entries() {
        let r1 = TableRow {
            name: "JMicron".into(),
            plugin_type: "EasyEDA / JLCEDA Std".into(),
            uri: "${KIPRJMOD}/vendor/bridge.json".into(),
            options: String::new(),
            descr: "C9900110183".into(),
            disabled: false,
            hidden: false,
        };
        let (t1, existed) = upsert_row(None, "fp_lib_table", &r1, UpsertMode::AddOnly).unwrap();
        assert!(!existed);
        let rows = parse_rows(&t1, "fp_lib_table").unwrap();
        assert_eq!(rows, vec![r1.clone()]);

        // Duplicate AddOnly fails with helpful message
        let err = upsert_row(Some(&t1), "fp_lib_table", &r1, UpsertMode::AddOnly).unwrap_err();
        assert!(err.contains("already exists") && err.contains("upsert"), "{err}");

        // Add second row
        let r2 = TableRow {
            name: "LOTES".into(),
            plugin_type: "KiCad".into(),
            uri: "${KIPRJMOD}/vendor/socket.json".into(),
            options: String::new(),
            descr: "C841669".into(),
            disabled: false,
            hidden: false,
        };
        let (t2, _) = upsert_row(Some(&t1), "fp_lib_table", &r2, UpsertMode::AddOnly).unwrap();
        assert_eq!(parse_rows(&t2, "fp_lib_table").unwrap().len(), 2);

        // Update LOTES plugin type in place without touching JMicron
        let mut r2_fixed = r2.clone();
        r2_fixed.plugin_type = "EasyEDA / JLCEDA Std".into();
        r2_fixed.hidden = true;
        let (t3, existed) = upsert_row(Some(&t2), "fp_lib_table", &r2_fixed, UpsertMode::UpdateOnly).unwrap();
        assert!(existed);
        let rows3 = parse_rows(&t3, "fp_lib_table").unwrap();
        assert_eq!(rows3, vec![r1.clone(), r2_fixed.clone()]);

        // Remove JMicron
        let (t4, removed) = remove_row(&t3, "fp_lib_table", "JMicron", false).unwrap();
        assert!(removed);
        assert_eq!(parse_rows(&t4, "fp_lib_table").unwrap(), vec![r2_fixed]);

        // Removing missing fails unless optional
        let err = remove_row(&t4, "fp_lib_table", "Missing", false).unwrap_err();
        assert!(err.contains("LOTES"), "{err}");
        let (t5, removed) = remove_row(&t4, "fp_lib_table", "Missing", true).unwrap();
        assert!(!removed);
        assert_eq!(t5, t4);
    }

    #[test]
    fn project_uri_normalization_and_library_scaffolding() {
        let tmp = crate::plat::tmp::dir("libtables-scaffold");
        let proj = tmp.path();
        assert_eq!(normalize_project_uri("vendor/Catalog.kicad_sym", proj), "${KIPRJMOD}/vendor/Catalog.kicad_sym");
        assert_eq!(normalize_project_uri("./Drive.kicad_sym", proj), "${KIPRJMOD}/Drive.kicad_sym");
        assert_eq!(normalize_project_uri(&proj.join("My.pretty").to_string_lossy(), proj), "${KIPRJMOD}/My.pretty");
        assert_eq!(normalize_project_uri("${KICAD10_SYMBOL_DIR}/Device.kicad_sym", proj), "${KICAD10_SYMBOL_DIR}/Device.kicad_sym");

        let sym_path = resolve_project_uri("${KIPRJMOD}/vendor/Drive.kicad_sym", proj);
        assert!(ensure_library_exists(TableKind::Symbol, &sym_path).unwrap());
        assert!(sym_path.is_file());
        let body = std::fs::read_to_string(&sym_path).unwrap();
        assert!(body.contains("(kicad_symbol_lib"), "{body}");
        // Second call does not overwrite
        std::fs::write(&sym_path, "custom-sentinel").unwrap();
        assert!(!ensure_library_exists(TableKind::Symbol, &sym_path).unwrap());
        assert_eq!(std::fs::read_to_string(&sym_path).unwrap(), "custom-sentinel");

        let fp_path = resolve_project_uri("${KIPRJMOD}/Custom.pretty", proj);
        assert!(ensure_library_exists(TableKind::Footprint, &fp_path).unwrap());
        assert!(fp_path.is_dir());
        assert!(!ensure_library_exists(TableKind::Footprint, &fp_path).unwrap());
    }
}
