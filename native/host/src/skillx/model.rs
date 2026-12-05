//! Custom skill registry persisted at `<home>/skills/registry.json` alongside skill folders `<home>/skills/<id>/`.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

pub const PROVIDERS: [&str; 9] = ["claude", "codex", "antigravity", "grok", "opencode", "muse", "pi", "omp", "agy"];
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_FILES: usize = 200;
pub const MAX_WALK_DEPTH: usize = 32;

const SCRIPT_EXTS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "py", "pyw", "rb", "pl", "js", "mjs", "cjs", "ts", "mts",
    "ps1", "bat", "cmd", "exe", "bin", "so", "dylib", "dll", "pas", "awk", "lua", "php",
    "go", "rs", "c", "cpp",
];

fn yes() -> bool { true }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CustomSkill {
    pub id: String,
    #[serde(default)] pub name: String,
    #[serde(default)] pub description: String,
    #[serde(default = "yes")] pub enabled: bool,
    #[serde(default)] pub providers: Vec<String>,
    #[serde(default)] pub projects: Vec<String>,
    #[serde(default)] pub bots: Option<Vec<String>>,
    #[serde(default)] pub model_pattern: String,
    #[serde(default)] pub source: String,
    #[serde(default)] pub scripts: Vec<String>,
    #[serde(default)] pub added_at: u64,
    #[serde(default)] pub updated_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)] pub skills: Vec<CustomSkill>,
    #[serde(default)] pub disabled_bundled: Vec<String>,
}

pub fn path(home: &Path) -> PathBuf { home.join("skills").join("registry.json") }
pub fn skill_dir(home: &Path, id: &str) -> PathBuf { home.join("skills").join(id) }
pub fn skill_md(home: &Path, id: &str) -> PathBuf { skill_dir(home, id).join("SKILL.md") }

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() || c == '_' { s.push(c) }
        else if !s.ends_with('-') { s.push('-') }
    }
    let s: String = s.trim_matches('-').chars().take(64).collect::<String>().trim_matches('-').to_string();
    if s.is_empty() { "skill".into() } else { s }
}

pub fn unique(id: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == id) { return id.to_string() }
    (2..).map(|n| { let base: String = id.chars().take(58).collect(); format!("{base}-{n}") })
        .find(|c| !taken.iter().any(|t| t == c))
        .unwrap()
}

pub fn provider_matches(spec: &str, provider: &str) -> bool {
    spec == provider
        || (spec == "antigravity" && matches!(provider, "agy" | "gemini"))
        || (matches!(spec, "agy" | "gemini") && provider == "antigravity")
}

impl CustomSkill {
    pub fn title(&self) -> &str { if self.name.is_empty() { &self.id } else { &self.name } }

    pub fn problem(&self) -> Option<String> {
        if !valid_id(&self.id) {
            return Some("Skill id must use lower-case letters, digits, - and _ (at most 64 chars)".into());
        }
        for p in &self.providers {
            if !PROVIDERS.contains(&p.as_str()) {
                return Some(format!("{p} is not a provider Backplane runs"));
            }
        }
        None
    }

    pub fn applies(&self, provider: &str, project: &str, bot: &str) -> bool {
        self.enabled
            && (self.providers.is_empty() || self.providers.iter().any(|p| provider_matches(p, provider)))
            && (self.projects.is_empty() || self.projects.iter().any(|p| p == project))
            && (bot.is_empty() || self.bots.as_ref().map_or(true, |b| b.iter().any(|x| x == bot)))
    }

    pub fn public(&self, home: &Path) -> Value {
        json!({
            "id": self.id,
            "name": self.title(),
            "description": self.description,
            "enabled": self.enabled,
            "providers": self.providers,
            "projects": self.projects,
            "bots": self.bots,
            "model_pattern": self.model_pattern,
            "source": self.source,
            "scripts": self.scripts,
            "path": skill_md(home, &self.id).to_string_lossy(),
            "added_at": self.added_at,
            "updated_at": self.updated_at,
        })
    }
}

impl Registry {
    pub fn load_checked(home: &Path) -> Result<Registry, String> {
        let p = path(home);
        match std::fs::read_to_string(&p) {
            Ok(t) => serde_json::from_str::<Registry>(&t)
                .map_err(|e| format!("Could not parse {}: {e}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(e) => Err(format!("Could not read {}: {e}", p.display())),
        }
    }

    pub fn load(home: &Path) -> Registry {
        Self::load_checked(home).unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> std::io::Result<()> {
        let p = path(home);
        if let Some(d) = p.parent() { std::fs::create_dir_all(d)?; }
        let tmp = p.with_extension("tmp");
        let body = serde_json::to_string_pretty(&json!({"v": 1, "skills": self.skills, "disabled_bundled": self.disabled_bundled}))?;
        std::fs::write(&tmp, body)?;
        #[cfg(unix)] {
            use crate::plat::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let res = crate::plat::fs::rename(&tmp, &p);
        if res.is_ok() { crate::agents::skills::invalidate_popup_cache(); }
        res
    }

    pub fn get(&self, id: &str) -> Option<&CustomSkill> { self.skills.iter().find(|s| s.id == id) }
    pub fn ids(&self) -> Vec<String> { self.skills.iter().map(|s| s.id.clone()).collect() }
    pub fn for_thread(&self, provider: &str, project: &str, bot: &str) -> Vec<&CustomSkill> {
        self.skills.iter().filter(|s| s.applies(provider, project, bot)).collect()
    }

    pub fn fingerprint(&self, provider: &str, project: &str, bot: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        for s in self.for_thread(provider, project, bot) {
            h.update(s.id.as_bytes());
            h.update(b"|");
            h.update(s.updated_at.to_le_bytes());
            h.update(b"|");
            h.update(s.model_pattern.as_bytes());
            h.update(b"\n");
        }
        h.update(b"--bundled--\n");
        let mut off = self.disabled_bundled.clone();
        off.sort();
        for b in off {
            h.update(b.as_bytes());
            h.update(b"\n");
        }
        format!("{:x}", h.finalize())
    }
}

fn has_valid_frontmatter(norm: &str) -> bool {
    let mut lines = norm.lines();
    let Some(first) = lines.next() else { return false };
    if first.trim() != "---" { return false }
    lines.any(|l| l.trim() == "---")
}

/// Normalizes line endings and prepends YAML frontmatter when `content` has none.
pub fn ensure_frontmatter(id: &str, name: &str, description: &str, content: &str) -> String {
    let norm = content.replace("\r\n", "\n");
    let trimmed = norm.trim_start_matches('\u{feff}').trim_start();
    if has_valid_frontmatter(trimmed) {
        return trimmed.to_string();
    }
    let skill_name = if valid_id(id) { id.to_string() } else { slug(if name.is_empty() { id } else { name }) };
    let desc = if description.trim().is_empty() { format!("Custom skill {skill_name}.") } else { description.trim().to_string() };
    let escaped_desc = desc.replace('\\', "\\\\").replace('"', "\\\"");
    let body = trimmed.trim();
    if body.is_empty() {
        format!("---\nname: {skill_name}\ndescription: \"{escaped_desc}\"\n---\n")
    } else {
        format!("---\nname: {skill_name}\ndescription: \"{escaped_desc}\"\n---\n\n{body}\n")
    }
}

fn is_windows_reserved_name(comp: &str) -> bool {
    let stem = comp.split('.').next().unwrap_or(comp);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Validates a relative path for an extra file inside a skill folder.
pub fn validate_rel_path(rel: &str) -> Result<PathBuf, String> {
    let clean = rel.trim().replace('\\', "/");
    if clean.is_empty() || clean.starts_with('/') || clean.contains('\0') {
        return Err(format!("Invalid relative file path: {rel:?}"));
    }
    // Reject Windows drive prefixes like "C:foo"
    if clean.as_bytes().get(1) == Some(&b':') && clean.as_bytes()[0].is_ascii_alphabetic() {
        return Err(format!("Invalid relative file path: {rel:?}"));
    }
    let mut out = PathBuf::new();
    for comp in Path::new(&clean).components() {
        match comp {
            Component::Normal(s) => {
                let text = s.to_string_lossy();
                if text == ".git" { return Err("Path cannot touch .git".into()) }
                if text.chars().any(|c| matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*')) {
                    return Err(format!("Invalid character in path component: {rel:?}"));
                }
                if text.ends_with('.') || text.ends_with(' ') || is_windows_reserved_name(&text) {
                    return Err(format!("Reserved or invalid file name: {rel:?}"));
                }
                out.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Path traversal is not allowed: {rel:?}"));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(format!("Invalid relative file path: {rel:?}"));
    }
    if out.to_string_lossy().eq_ignore_ascii_case("SKILL.md") {
        return Err("Use content for SKILL.md rather than files[\"SKILL.md\"]".into());
    }
    Ok(out)
}

fn has_inline_shell(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'!' && bytes[i + 1] == b'`' {
            // Single backtick after '!', at least one non-backtick char, and closing backtick on same line.
            if bytes[i + 2] != b'`' {
                if let Some(end) = bytes[i + 2..].iter().position(|&b| b == b'`') {
                    if end > 0 {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
}

/// Detects executable hooks or inline shell command execution inside `SKILL.md`.
pub fn detect_markdown_exec(md: &str) -> Vec<&'static str> {
    let trimmed = md.trim_start_matches('\u{feff}').trim_start();
    let mut out = vec![];
    let mut has_hooks = false;
    let mut body_start_idx = 0usize;

    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.first().is_some_and(|l| l.trim() == "---") {
        if let Some(close_rel) = lines[1..].iter().position(|l| l.trim() == "---") {
            let fm_end = 1 + close_rel;
            for l in &lines[1..fm_end] {
                if l.starts_with("hooks:") {
                    has_hooks = true;
                }
            }
            body_start_idx = fm_end + 1;
        }
    }
    if has_hooks {
        out.push("SKILL.md (frontmatter hooks)");
    }

    let mut fence: Option<&'static str> = None;
    for l in &lines[body_start_idx..] {
        let t = l.trim_start();
        if let Some(f) = fence {
            if t.starts_with(f) && t[f.len()..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") {
            fence = Some("```");
            continue;
        }
        if t.starts_with("~~~") {
            fence = Some("~~~");
            continue;
        }
        if has_inline_shell(l) {
            out.push("SKILL.md (inline shell command)");
            break;
        }
    }
    out
}

fn has_executable_binary_magic(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\x7fELF") || bytes.starts_with(b"MZ") {
        return true;
    }
    if bytes.len() >= 4 {
        let m = &bytes[..4];
        return matches!(
            m,
            [0xfe, 0xed, 0xfa, 0xce]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xce, 0xfa, 0xed, 0xfe]
                | [0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
        );
    }
    false
}

pub fn is_executable_script(rel: &Path, bytes: &[u8], unix_mode: Option<u32>) -> bool {
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    if rel_str.eq_ignore_ascii_case("SKILL.md") { return false }
    if let Some(ext) = rel.extension().and_then(|e| e.to_str()) {
        if SCRIPT_EXTS.iter().any(|x| x.eq_ignore_ascii_case(ext)) { return true }
    }
    if rel.parent().is_some_and(|p| p.components().any(|c| matches!(c, Component::Normal(s) if s == "scripts" || s == "bin"))) {
        return true;
    }
    if bytes.starts_with(b"#!") || has_executable_binary_magic(bytes) { return true }
    if unix_mode.is_some_and(|m| m & 0o111 != 0) { return true }
    false
}

fn walk_dir(
    root: &Path,
    dir: &Path,
    rel_prefix: &Path,
    visited: &mut HashSet<PathBuf>,
    depth: usize,
    files: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), String> {
    if depth > MAX_WALK_DEPTH {
        return Err(format!("Skill directory nesting exceeds {MAX_WALK_DEPTH} levels"));
    }
    if files.len() > MAX_FILES {
        return Err(format!("Skill has more than {MAX_FILES} files"));
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("Could not read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if name == ".git" { continue }
        let p = entry.path();
        let target = crate::plat::fs::canonicalize(&p)
            .map_err(|e| format!("Could not resolve {}: {e}", p.display()))?;
        if !target.starts_with(root) {
            return Err(format!("Path {} points outside skill directory", p.display()));
        }
        let rel = rel_prefix.join(&name);
        let tmeta = std::fs::metadata(&target).map_err(|e| format!("{}: {e}", p.display()))?;
        if tmeta.is_dir() {
            if !visited.insert(target.clone()) {
                return Err(format!("Symlink cycle detected at {}", p.display()));
            }
            walk_dir(root, &p, &rel, visited, depth + 1, files)?;
        } else if tmeta.is_file() {
            files.push((rel, target));
            if files.len() > MAX_FILES {
                return Err(format!("Skill has more than {MAX_FILES} files"));
            }
        }
    }
    Ok(())
}

pub fn validate_skill_tree(dir: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let canon = crate::plat::fs::canonicalize(dir).map_err(|e| e.to_string())?;
    let mut visited = HashSet::from([canon.clone()]);
    let mut pairs = vec![];
    walk_dir(&canon, &canon, Path::new(""), &mut visited, 0, &mut pairs)?;
    if pairs.len() > MAX_FILES {
        return Err(format!("Skill has {} files (limit is {MAX_FILES})", pairs.len()));
    }
    let mut total: u64 = 0;
    let mut all_files = vec![];
    let mut scripts = vec![];
    let mut seen = HashSet::new();
    for (rel, abs) in pairs {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if !seen.insert(rel_str.clone()) { continue }
        let meta = std::fs::metadata(&abs).map_err(|e| e.to_string())?;
        if meta.len() > MAX_FILE_BYTES {
            return Err(format!("{rel_str} exceeds {} MB limit", MAX_FILE_BYTES / (1024 * 1024)));
        }
        total = total.saturating_add(meta.len());
        if total > MAX_TOTAL_BYTES {
            return Err(format!("Skill total size exceeds {} MB limit", MAX_TOTAL_BYTES / (1024 * 1024)));
        }
        let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
        if rel_str.eq_ignore_ascii_case("SKILL.md") {
            for s in detect_markdown_exec(&String::from_utf8_lossy(&bytes)) {
                scripts.push(s.to_string());
            }
        } else {
            #[cfg(unix)]
            let mode = {
                use crate::plat::fs::MetadataExt;
                Some(meta.mode())
            };
            #[cfg(not(unix))]
            let mode: Option<u32> = None;
            if is_executable_script(&rel, &bytes[..bytes.len().min(64)], mode) {
                scripts.push(rel_str.clone());
            }
        }
        all_files.push(rel_str);
    }
    all_files.sort();
    scripts.sort();
    scripts.dedup();
    Ok((all_files, scripts))
}

pub fn detect_scripts(dir: &Path) -> Vec<String> {
    validate_skill_tree(dir).map(|(_, s)| s).unwrap_or_default()
}

/// Copies a skill directory (or single SKILL.md file) into `dst`, enforcing size/count limits
/// and rejecting symlinks/junctions that escape `src`. Returns `(all_rel_files, script_rel_files)`.
pub fn copy_skill_tree(src: &Path, dst: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    if !src.exists() {
        return Err(format!("Path does not exist: {}", src.display()));
    }
    std::fs::create_dir_all(dst).map_err(|e| format!("Could not create {}: {e}", dst.display()))?;
    if src.is_file() {
        let meta = std::fs::metadata(src).map_err(|e| e.to_string())?;
        if meta.len() > MAX_FILE_BYTES {
            return Err(format!("{} exceeds {} bytes", src.display(), MAX_FILE_BYTES));
        }
        let bytes = std::fs::read(src).map_err(|e| e.to_string())?;
        std::fs::write(dst.join("SKILL.md"), &bytes).map_err(|e| e.to_string())?;
        let scripts = detect_markdown_exec(&String::from_utf8_lossy(&bytes))
            .into_iter()
            .map(str::to_string)
            .collect();
        return Ok((vec!["SKILL.md".into()], scripts));
    }
    if !src.join("SKILL.md").is_file() {
        return Err(format!("No SKILL.md found in {}", src.display()));
    }
    let root = crate::plat::fs::canonicalize(src).map_err(|e| e.to_string())?;
    let mut visited = HashSet::from([root.clone()]);
    let mut pairs = vec![];
    walk_dir(&root, &root, Path::new(""), &mut visited, 0, &mut pairs)?;
    if pairs.len() > MAX_FILES {
        return Err(format!("Skill has {} files (limit is {MAX_FILES})", pairs.len()));
    }
    let mut total: u64 = 0;
    let mut all_files = vec![];
    let mut scripts = vec![];
    let mut seen = HashSet::new();
    for (rel, abs) in pairs {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if !seen.insert(rel_str.clone()) { continue }
        let meta = std::fs::metadata(&abs).map_err(|e| e.to_string())?;
        if meta.len() > MAX_FILE_BYTES {
            return Err(format!("{rel_str} exceeds {} MB limit", MAX_FILE_BYTES / (1024 * 1024)));
        }
        total = total.saturating_add(meta.len());
        if total > MAX_TOTAL_BYTES {
            return Err(format!("Skill total size exceeds {} MB limit", MAX_TOTAL_BYTES / (1024 * 1024)));
        }
        let dest_path = dst.join(&rel);
        if let Some(parent) = dest_path.parent() { std::fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
        let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
        std::fs::write(&dest_path, &bytes).map_err(|e| e.to_string())?;
        if rel_str.eq_ignore_ascii_case("SKILL.md") {
            for s in detect_markdown_exec(&String::from_utf8_lossy(&bytes)) {
                scripts.push(s.to_string());
            }
        } else {
            #[cfg(unix)]
            let mode = {
                use crate::plat::fs::{MetadataExt, PermissionsExt};
                let m = meta.mode();
                if m & 0o111 != 0 {
                    let _ = std::fs::set_permissions(&dest_path, std::fs::Permissions::from_mode(0o755));
                }
                Some(m)
            };
            #[cfg(not(unix))]
            let mode: Option<u32> = None;
            if is_executable_script(&rel, &bytes[..bytes.len().min(64)], mode) {
                scripts.push(rel_str.clone());
            }
        }
        all_files.push(rel_str);
    }
    all_files.sort();
    scripts.sort();
    scripts.dedup();
    Ok((all_files, scripts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sk(id: &str) -> CustomSkill {
        CustomSkill { id: id.into(), name: id.into(), description: "desc".into(), enabled: true, ..Default::default() }
    }

    #[test]
    fn ids_and_slugs_are_valid() {
        assert!(valid_id("pcb-check") && valid_id("my_skill_2"));
        assert!(!valid_id("") && !valid_id("Bad") && !valid_id("a b") && !valid_id("../x"));
        assert_eq!(slug("My Cool Skill!"), "my-cool-skill");
        assert_eq!(slug("   "), "skill");
        assert_eq!(unique("pcb", &["pcb".into(), "pcb-2".into()]), "pcb-3");
    }

    #[test]
    fn scope_filters_across_all_providers_projects_and_bots() {
        let mut s = sk("review");
        for prov in ["claude", "codex", "antigravity", "grok", "muse", "opencode", "pi", "omp"] {
            assert!(s.applies(prov, "p1", ""), "{prov} default scope");
        }
        s.providers = vec!["antigravity".into()];
        assert!(s.applies("antigravity", "p1", "") && s.applies("agy", "p1", "") && !s.applies("claude", "p1", ""));
        s.providers = vec!["agy".into()];
        assert!(s.applies("antigravity", "p1", "") && s.applies("agy", "p1", ""));
        s.providers = vec!["claude".into(), "pi".into()];
        s.projects = vec!["p2".into()];
        s.bots = Some(vec!["b1".into()]);
        assert!(s.applies("claude", "p2", "b1") && s.applies("pi", "p2", ""));
        assert!(!s.applies("claude", "p1", "b1") && !s.applies("claude", "p2", "b2") && !s.applies("codex", "p2", "b1"));
        s.bots = Some(vec![]);
        assert!(s.applies("claude", "p2", "") && !s.applies("claude", "p2", "b1"));
        s.enabled = false;
        assert!(!s.applies("claude", "p2", ""));
    }

    #[test]
    fn frontmatter_normalization_preserves_existing_or_injects() {
        let existing = "---\nname: foo\ndescription: bar\n---\n\nHello";
        assert_eq!(ensure_frontmatter("foo", "Foo", "bar", existing), existing);
        let plain = "Do step 1.\nDo step 2.";
        let out = ensure_frontmatter("my-skill", "My Skill", "Helps \"you\"", plain);
        assert!(out.starts_with("---\nname: my-skill\ndescription: \"Helps \\\"you\\\"\"\n---\n\nDo step 1."));
    }

    #[test]
    fn script_detection_and_path_validation() {
        assert!(!is_executable_script(Path::new("SKILL.md"), b"#!/bin/sh", Some(0o755)));
        assert!(!is_executable_script(Path::new("references/guide.md"), b"# Notes", Some(0o644)));
        assert!(is_executable_script(Path::new("run.py"), b"print(1)", None));
        assert!(is_executable_script(Path::new("scripts/helper"), b"echo hi", None));
        assert!(is_executable_script(Path::new("tool"), b"#!/usr/bin/env bash\n", None));
        assert!(is_executable_script(Path::new("tool"), b"data", Some(0o755)));

        assert!(validate_rel_path("scripts/run.py").is_ok());
        assert!(validate_rel_path("../etc/passwd").is_err());
        assert!(validate_rel_path("/abs/path").is_err());
        assert!(validate_rel_path(".git/config").is_err());
        assert!(validate_rel_path("SKILL.md").is_err());
        assert!(validate_rel_path("C:\\evil").is_err());
    }

    #[test]
    fn registry_round_trips_and_changes_fingerprint() {
        let d = crate::plat::tmp::dir("skillx-model");
        let s1 = CustomSkill { id: "a".into(), name: "A".into(), description: "d".into(), enabled: true, updated_at: 10, ..Default::default() };
        let r = Registry { skills: vec![s1], disabled_bundled: vec!["altium".into()] };
        r.save(&d).unwrap();
        let loaded = Registry::load(&d);
        assert_eq!(loaded, r);
        let fp1 = loaded.fingerprint("claude", "p1", "");
        let mut r2 = loaded.clone();
        r2.skills[0].updated_at = 11;
        assert_ne!(fp1, r2.fingerprint("claude", "p1", ""));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn validates_windows_ads_reserved_names_and_binary_magics() {
        assert!(validate_rel_path("foo:bar").is_err());
        assert!(validate_rel_path("CON").is_err());
        assert!(validate_rel_path("refs/nul.txt").is_err());
        assert!(validate_rel_path("trailing.").is_err());
        assert!(validate_rel_path("docs/normal.md").is_ok());

        assert!(is_executable_script(Path::new("tool"), b"\x7fELF\x02\x01", None));
        assert!(is_executable_script(Path::new("tool"), b"MZ\x90\x00", None));
        assert!(is_executable_script(Path::new("tool"), &[0xcf, 0xfa, 0xed, 0xfe, 0, 0], None));
    }

    #[test]
    fn detects_markdown_hooks_and_inline_shell_outside_fences() {
        assert_eq!(detect_markdown_exec("---\nname: a\nhooks:\n  PreToolUse: []\n---\nBody"), vec!["SKILL.md (frontmatter hooks)"]);
        assert_eq!(detect_markdown_exec("---\nname: a\n---\nRun !`echo hi` now"), vec!["SKILL.md (inline shell command)"]);
        assert!(detect_markdown_exec("---\nname: a\n---\n```sh\n!`echo ignored`\n```\nSafe !``escaped``\n").is_empty());
    }

    #[test]
    fn load_checked_distinguishes_missing_from_corrupt_json() {
        let d = crate::plat::tmp::dir("skillx-corrupt");
        assert!(Registry::load_checked(&d).is_ok());
        std::fs::create_dir_all(d.join("skills")).unwrap();
        std::fs::write(path(&d), "{not valid json").unwrap();
        assert!(Registry::load_checked(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn copy_skill_tree_rejects_symlink_cycles_and_escapes() {
        let d = crate::plat::tmp::dir("skillx-symlinks");
        let cyc = d.join("cyc");
        std::fs::create_dir_all(&cyc).unwrap();
        std::fs::write(cyc.join("SKILL.md"), "---\nname: c\n---\n").unwrap();
        std::os::unix::fs::symlink(".", cyc.join("loop")).unwrap();
        let err = copy_skill_tree(&cyc, &d.join("out1")).unwrap_err();
        assert!(err.contains("cycle"), "{err}");

        let esc = d.join("esc");
        std::fs::create_dir_all(&esc).unwrap();
        std::fs::write(esc.join("SKILL.md"), "---\nname: e\n---\n").unwrap();
        std::fs::write(d.join("secret.txt"), "nope").unwrap();
        std::os::unix::fs::symlink("../secret.txt", esc.join("leak.txt")).unwrap();
        let err2 = copy_skill_tree(&esc, &d.join("out2")).unwrap_err();
        assert!(err2.contains("outside"), "{err2}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
