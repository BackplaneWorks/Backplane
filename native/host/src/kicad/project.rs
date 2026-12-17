//! server/kicad's `Files.read`: a project's canonical design files. `.backplane.json` ("project", "pcb",
//! "schematic") wins; else the `.kicad_pro` in the root, else the shallowest found up to four folders down
//! (copies folders last, hidden folders, `*-backups` and node_modules skipped; a worktree under `.backplane` is not the project's).
use std::path::Path;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Files { pub pro: String, pub pcb: String, pub sch: String, pub all: Vec<String> }

/// Boards.copies on a lowercased folder name.
pub fn copies(l: &str) -> bool {
    l.starts_with("archive") || l.starts_with("build") || l.contains("backup") || matches!(l, "old" | "out" | "tmp" | "temp" | "staging" | "scratch" | "renders") || l.starts_with("output") || l.starts_with("export")
}
/// Files.found: every .kicad_pro, shallowest first after the copies flag, byte order, 50 at most.
pub fn found(root: &Path) -> Vec<String> { found_with_tcc(root, crate::plat::tcc_protected_dir) }
#[cfg(test)]
pub(crate) fn found_in(root: &Path, home: &str) -> Vec<String> {
    found_with_tcc(root, |p| crate::plat::tcc_protected_in(p, home))
}
/// Heavy build/VCS/cache/venv directories skipped during recursive CAD project scans.
#[inline]
fn skip_walk_dir(name: &str) -> bool {
    name.starts_with('.')
        || name.ends_with("-backups")
        || matches!(
            name,
            "node_modules" | "target" | "dist" | "build" | "out" | "__pycache__" | "venv" | "Pods" | "DerivedData"
        )
}

fn found_with_tcc(root: &Path, is_tcc: impl Fn(&Path) -> bool + Copy) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>, is_tcc: &impl Fn(&Path) -> bool) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
            let Ok(ft) = e.file_type() else { continue };
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ft.is_dir() { if depth < 4 && !skip_walk_dir(&name) && !is_tcc(&e.path()) { walk(&e.path(), &p, depth + 1, out, is_tcc) } }
            else if name.ends_with(".kicad_pro") { out.push(p) } // find -type f/other: a link to a file is not -type d, so it prints too
        }
    }
    let mut v = vec![]; walk(root, "", 1, &mut v, &is_tcc);
    let key = |p: &String| { let parts: Vec<&str> = p.split('/').collect(); let c = parts[..parts.len() - 1].iter().any(|d| copies(&d.to_lowercase())); (c as u8, parts.len(), p.clone()) };
    v.sort_by_key(key); v.truncate(50); v
}
fn names(dir: &Path) -> Vec<String> { let mut v: Vec<String> = std::fs::read_dir(dir).map(|r| r.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).collect()).unwrap_or_default(); v.sort(); v }
fn dir_of(p: &str) -> &str { p.rsplit_once('/').map(|(d, _)| d).unwrap_or("") }
fn last_of(p: &str) -> &str { p.rsplit('/').next().unwrap_or(p) }
fn abs(root: &str, rel: &str) -> String {
    if rel.is_empty() { return String::new() }
    if crate::plat::fs::is_abs(rel) { return rel.into() }
    if root.contains('\\') && !root.contains('/') {
        format!("{}\\{}", root.trim_end_matches('\\'), rel.replace('/', "\\"))
    } else {
        format!("{root}/{rel}")
    }
}
fn pick(ns: &[String], ext: &str) -> String { ns.iter().find(|n| n.ends_with(ext)).cloned().unwrap_or_default() }
fn named(ns: &[String], stem: &str, ext: &str) -> String { let w = format!("{stem}{ext}"); if ns.contains(&w) { w } else { pick(ns, ext) } }
fn in_dir(dir: &str, name: &str) -> String { if dir.is_empty() || name.is_empty() { name.into() } else { format!("{dir}/{name}") } }

/// Files.altium_found: every Altium project (.PrjPcb, any case), as found() orders KiCad's.
pub fn altium_found(root: &Path) -> Vec<String> { altium_found_with_tcc(root, crate::plat::tcc_protected_dir) }
fn altium_found_with_tcc(root: &Path, is_tcc: impl Fn(&Path) -> bool + Copy) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>, is_tcc: &impl Fn(&Path) -> bool) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
            let Ok(ft) = e.file_type() else { continue };
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ft.is_dir() { if depth < 4 && !skip_walk_dir(&name) && !name.starts_with("__") && !copies(&name.to_lowercase()) && !is_tcc(&e.path()) { walk(&e.path(), &p, depth + 1, out, is_tcc) } }
            else if name.to_lowercase().ends_with(".prjpcb") { out.push(p) }
        }
    }
    let mut v = vec![]; walk(root, "", 1, &mut v, &is_tcc);
    v.sort_by_key(|p| (p.split('/').count(), p.clone())); v.truncate(50); v
}
/// Files.altium: an Altium project's board (its first .PcbDoc) and top sheet (the .SchDoc no other sheet of it places)
fn altium(root: &str, pro: &str, pcb: &str, sch: &str) -> Files {
    use crate::files::altium::{prj, Kind};
    let text = std::fs::read(abs(root, pro)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let d = dir_of(pro);
    let pcb = if pcb.is_empty() { prj::of_kind(&text, Kind::Board).first().map(|f| in_dir(d, f)).unwrap_or_default() } else { pcb.to_string() };
    let sch = if !sch.is_empty() { sch.to_string() } else {
        // the first of its top-level sheets (no other sheet places it), else its first sheet
        let full = abs(root, pro);
        let rs = prj::roots(&full);
        let first = rs.first().map(|r| r[full.len() - last_of(pro).len()..].replace('\\', "/")).map(|f| in_dir(d, &f));
        first.or_else(|| prj::of_kind(&text, Kind::Schematic).first().map(|f| in_dir(d, f))).unwrap_or_default()
    };
    Files { pro: abs(root, pro), pcb: abs(root, &pcb), sch: abs(root, &sch), all: vec![] }
}
/// Files.is_altium: the project is an Altium one (its files are read by altium/, edited through Altium)
pub fn is_altium(f: &Files) -> bool { f.pro.to_lowercase().ends_with(".prjpcb") }

fn tool_search_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path).filter(|d| !d.as_os_str().is_empty()));
    }
    if let Some(bun_install) = std::env::var_os("BUN_INSTALL").filter(|v| !v.is_empty()) {
        dirs.push(std::path::PathBuf::from(bun_install).join("bin"));
    }
    let home = crate::plat::dirs::home_or_empty();
    if !home.is_empty() {
        let h = std::path::PathBuf::from(&home);
        for rel in [".bun/bin", ".local/bin", ".volta/bin", ".npm-global/bin"] {
            dirs.push(h.join(rel));
        }
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            dirs.push(std::path::PathBuf::from(appdata).join("npm"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            let l = std::path::PathBuf::from(local);
            dirs.push(l.join("Volta").join("bin"));
            dirs.push(l.join("bun").join("bin"));
        }
    }
    #[cfg(unix)]
    {
        dirs.push(std::path::PathBuf::from("/opt/homebrew/bin"));
        dirs.push(std::path::PathBuf::from("/usr/local/bin"));
    }
    let mut out = Vec::with_capacity(dirs.len());
    for d in dirs {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

fn find_in_dirs(dirs: &[std::path::PathBuf], names: &[&str]) -> Option<std::path::PathBuf> {
    dirs.iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|p| p.is_file())
}

fn cli_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["tsci.exe", "tsci.cmd", "tscircuit.exe", "tscircuit.cmd"]
    } else {
        &["tsci", "tscircuit"]
    }
}

pub(crate) fn cli_path_in(root: &Path, configured: &str, dirs: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    if !configured.is_empty() {
        return Some(std::path::PathBuf::from(configured)).filter(|p| p.is_file());
    }
    let names = cli_names();
    if root.is_absolute() {
        let bin = root.join("node_modules/.bin");
        if let Some(local) = names.iter().map(|n| bin.join(n)).find(|p| p.is_file()) {
            return Some(local);
        }
    }
    find_in_dirs(dirs, names)
}

pub fn cli_path(root: &Path, configured: &str) -> Option<std::path::PathBuf> {
    cli_path_in(root, configured, &tool_search_dirs())
}

pub fn bun_path() -> Option<std::path::PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["bun.exe", "bun.cmd"] } else { &["bun"] };
    find_in_dirs(&tool_search_dirs(), names)
}

pub fn bunx_path() -> Option<std::path::PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["bunx.exe", "bunx.cmd"] } else { &["bunx"] };
    find_in_dirs(&tool_search_dirs(), names)
}

fn read_tsci_pkg_version(pkg: &Path) -> Option<String> {
    let bytes = std::fs::read(pkg).ok()?;
    let package: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    matches!(package["name"].as_str(), Some("tscircuit" | "@tscircuit/cli"))
        .then(|| package["version"].as_str().map(str::to_owned))
        .flatten()
}

pub fn cli_status(home: &Path, root: &Path, configured: &str) -> String {
    let Some(path) = cli_path(root, configured) else {
        if configured.is_empty() {
            if let Some(dir) = crate::update::tsci::find(home) {
                return format!("{} · installed by Backplane", dir.file_name().unwrap_or_default().to_string_lossy())
            }
            return "No CLI found. With automatic updates on, Backplane installs a private copy on first use.".into()
        }
        return "Configured tsci executable was not found.".into()
    };
    let version = crate::plat::fs::canonicalize(&path).ok().and_then(|p| {
        p.ancestors().skip(1).take(4).find_map(|dir| read_tsci_pkg_version(&dir.join("package.json")))
    }).or_else(|| {
        // Windows .cmd/.exe shims in node_modules/.bin or global npm/bun dirs do not symlink into the package directory.
        let parent = path.parent()?;
        let mut cands = vec![
            parent.join("node_modules/tscircuit/package.json"),
            parent.join("node_modules/@tscircuit/cli/package.json"),
        ];
        if let Some(grand) = parent.parent() {
            cands.push(grand.join("tscircuit/package.json"));
            cands.push(grand.join("@tscircuit/cli/package.json"));
        }
        cands.iter().find_map(|p| read_tsci_pkg_version(p))
    });
    format!("{}{}", path.display(), version.map(|v| format!(" · {v}")).unwrap_or_default())
}

/// Select the entry deterministically. Ordinary React packages often have an index.tsx.
pub fn circuit_entry(root: &Path) -> Option<String> {
    let files = names(root);
    if let Some(entry) = files.iter().find(|name| name.ends_with(".circuit.tsx") && root.join(name).is_file()) {
        return Some(entry.clone())
    }
    if let Some(entry) = ["circuit.tsx", "circuit.json"].into_iter().find(|name| root.join(name).is_file()) {
        return Some(entry.to_owned())
    }
    let config = files.iter().any(|name| name.starts_with("tscircuit.config.") && root.join(name).is_file());
    let depends = || -> Option<bool> {
        let package: serde_json::Value = serde_json::from_reader(std::fs::File::open(root.join("package.json")).ok()?).ok()?;
        Some(["dependencies", "devDependencies", "peerDependencies"].iter().filter_map(|key| package[key].as_object())
            .any(|deps| deps.keys().any(|name| name == "tscircuit" || name.starts_with("@tscircuit/"))))
    };
    if config || depends() == Some(true) {
        if let Some(entry) = ["index.tsx", "circuit.tsx", "board.tsx", "src/index.tsx", "src/circuit.tsx", "lib/index.tsx"]
            .into_iter().find(|name| root.join(name).is_file()) {
            return Some(entry.to_owned())
        }
        for sub in ["src", "lib"] {
            let sub_dir = root.join(sub);
            if let Some(entry) = names(&sub_dir).into_iter().find(|name| name.ends_with(".circuit.tsx") && sub_dir.join(name).is_file()) {
                return Some(format!("{sub}/{entry}"))
            }
        }
    }
    None
}

pub const PROJECT_SETTING_PREFIX: &str = "eda.project.";

static BACKEND: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static BACKEND_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static PROJECT_BACKENDS: std::sync::OnceLock<std::sync::RwLock<std::collections::HashMap<String, u8>>> = std::sync::OnceLock::new();

fn project_map() -> &'static std::sync::RwLock<std::collections::HashMap<String, u8>> {
    PROJECT_BACKENDS.get_or_init(Default::default)
}
fn norm_root(root: &str) -> String {
    let trimmed = root.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() { root.to_string() } else { trimmed.to_string() }
}
fn encode_backend(value: &str) -> u8 {
    match value { "kicad" => 1, "tscircuit" => 2, _ => 0 }
}
fn decode_backend(code: u8) -> &'static str {
    match code { 1 => "kicad", 2 => "tscircuit", _ => "auto" }
}
pub fn set_backend(value: &str) {
    BACKEND.store(encode_backend(value), std::sync::atomic::Ordering::Release);
    BACKEND_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
}
pub fn backend() -> &'static str {
    decode_backend(BACKEND.load(std::sync::atomic::Ordering::Acquire))
}
pub fn set_project_backend(root: &str, value: &str) {
    let key = norm_root(root);
    if key.is_empty() { return }
    let code = encode_backend(value);
    let mut map = project_map().write().unwrap();
    if code == 0 { map.remove(&key); } else { map.insert(key, code); }
    BACKEND_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
}
pub fn project_backend(root: &str) -> Option<&'static str> {
    let key = norm_root(root);
    if key.is_empty() { return None }
    let code = project_map().read().unwrap().get(&key).copied()?;
    match code { 1 => Some("kicad"), 2 => Some("tscircuit"), _ => None }
}
pub fn sync_project_backends<'a>(entries: impl Iterator<Item = (&'a str, &'a str)>) {
    let mut map = project_map().write().unwrap();
    map.clear();
    for (k, v) in entries {
        if let Some(root) = k.strip_prefix(PROJECT_SETTING_PREFIX) {
            let key = norm_root(root);
            let code = encode_backend(v);
            if !key.is_empty() && code != 0 { map.insert(key, code); }
        }
    }
    BACKEND_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
}
pub fn backend_gen() -> u64 {
    BACKEND_GEN.load(std::sync::atomic::Ordering::Acquire)
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Backends {
    pub available: Vec<&'static str>,
    pub active: &'static str,
}

fn has_any(f: &Files) -> bool { !f.pro.is_empty() || !f.pcb.is_empty() || !f.sch.is_empty() }

fn read_cad_files(root: &str, cfg: &serde_json::Value) -> Files {
    read_cad_files_with_tcc(root, cfg, crate::plat::tcc_protected_dir)
}

fn read_cad_files_with_tcc(root: &str, cfg: &serde_json::Value, is_tcc: impl Fn(&Path) -> bool + Copy) -> Files {
    let g = |k: &str| cfg.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let all = found_with_tcc(Path::new(root), is_tcc);
    let top = pick(&names(Path::new(root)), ".kicad_pro");
    let named_pro = g("project");
    // an Altium project: named, or the folder has no KiCad project (KiCad's wins when both are there)
    if named_pro.to_lowercase().ends_with(".prjpcb") { return altium(root, &named_pro, &g("pcb"), &g("schematic")) }
    if named_pro.is_empty() && top.is_empty() && all.is_empty() {
        let ns = names(Path::new(root));
        let atop = ns.iter().find(|n| n.to_lowercase().ends_with(".prjpcb")).cloned();
        if let Some(a) = atop.or_else(|| altium_found_with_tcc(Path::new(root), is_tcc).into_iter().next()) { return altium(root, &a, &g("pcb"), &g("schematic")) }
    }
    let pro = if !named_pro.is_empty() { named_pro } else if !top.is_empty() { top } else { all.first().cloned().unwrap_or_default() };
    let folder = if dir_of(&pro).is_empty() { root.to_string() } else { abs(root, dir_of(&pro)) };
    let ns = names(Path::new(&folder));
    let stem = last_of(&pro).strip_suffix(".kicad_pro").unwrap_or(last_of(&pro)).to_string();
    let (pcb, sch) = (g("pcb"), g("schematic"));
    Files { pro: abs(root, &pro),
        pcb: abs(root, &if pcb.is_empty() { in_dir(dir_of(&pro), &named(&ns, &stem, ".kicad_pcb")) } else { pcb }),
        sch: abs(root, &if sch.is_empty() { in_dir(dir_of(&pro), &named(&ns, &stem, ".kicad_sch")) } else { sch }), all }
}

fn read_circuit_files(root: &str) -> Option<Files> {
    circuit_entry(Path::new(root)).map(|entry| {
        let source = abs(root, &entry);
        Files { pro: source.clone(), pcb: source.clone(), sch: source, all: vec![] }
    })
}

fn effective_preference<'a>(root: &str, cfg: &'a serde_json::Value, global: &'a str) -> &'a str {
    if let Some(p) = project_backend(root) { return p }
    if let Some(p) = cfg.get("eda").and_then(|v| v.as_str()).filter(|v| matches!(*v, "kicad" | "tscircuit")) {
        return p
    }
    global
}

pub fn read(root: &str) -> Files { read_with(root, backend()) }

#[cfg(test)]
pub(crate) fn read_in(root: &str, home: &str) -> Files {
    read_with_tcc(root, backend(), |p| crate::plat::tcc_protected_in(p, home))
}

pub fn read_with(root: &str, backend: &str) -> Files {
    read_with_tcc(root, backend, crate::plat::tcc_protected_dir)
}

fn read_with_tcc(root: &str, backend: &str, is_tcc: impl Fn(&Path) -> bool + Copy) -> Files {
    let cfg: serde_json::Value = std::fs::read_to_string(format!("{root}/.backplane.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null);
    let cad = read_cad_files_with_tcc(root, &cfg, is_tcc);
    let circuit = read_circuit_files(root);
    let has_cad = has_any(&cad);
    match (has_cad, circuit) {
        (true, Some(c)) => {
            if effective_preference(root, &cfg, backend) == "tscircuit" { c } else { cad }
        }
        (false, Some(c)) => c,
        (true, None) => cad,
        (false, None) => Files::default(),
    }
}

pub fn backends(root: &str) -> Backends {
    if root.is_empty() { return Backends::default() }
    let cfg: serde_json::Value = std::fs::read_to_string(format!("{root}/.backplane.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null);
    let cad = read_cad_files(root, &cfg);
    let circuit = read_circuit_files(root);
    let has_cad = has_any(&cad);
    let alt = has_cad && is_altium(&cad);
    let has_kicad = has_cad && !alt;
    let has_tsci = circuit.is_some();
    let mut available = vec![];
    if has_kicad { available.push("kicad"); }
    if has_tsci { available.push("tscircuit"); }
    let active = match (has_cad, has_tsci) {
        (true, true) => {
            if effective_preference(root, &cfg, backend()) == "tscircuit" { "tscircuit" } else if alt { "altium" } else { "kicad" }
        }
        (false, true) => "tscircuit",
        (true, false) => if alt { "altium" } else { "kicad" },
        (false, false) => "",
    };
    Backends { available, active }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("kp-{n}")) }
    fn touch(p: std::path::PathBuf) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, "").unwrap() }
    #[test] fn circuit_entry_requires_evidence_and_preserves_existing_cad() {
        let dir = tmp("circuit");
        let root = dir.to_str().unwrap();
        touch(dir.join("index.tsx"));
        assert!(read(root).pcb.is_empty());
        std::fs::write(dir.join("package.json"), r#"{"devDependencies":{"tscircuit":"1"}}"#).unwrap();
        assert!(read(root).sch.ends_with("index.tsx"));
        touch(dir.join("board.circuit.tsx"));
        assert!(read(root).pcb.ends_with("board.circuit.tsx"));
        touch(dir.join("existing.kicad_pcb"));
        assert!(read(root).pcb.ends_with("existing.kicad_pcb"));
        touch(dir.join("existing.kicad_pro"));
        assert!(read(root).pro.ends_with("existing.kicad_pro"));
        assert!(read_with(root, "tscircuit").pcb.ends_with("board.circuit.tsx"));
        assert!(read_with(root, "kicad").pcb.ends_with("existing.kicad_pcb"));
    }
    #[test] fn either_backend_never_blocks_single_backend_projects_and_switches_dual() {
        let k_only = tmp("kicad-only");
        let kr = k_only.to_str().unwrap();
        touch(k_only.join("only.kicad_pro"));
        touch(k_only.join("only.kicad_pcb"));
        assert!(read_with(kr, "tscircuit").pcb.ends_with("only.kicad_pcb"), "KiCad-only project must still work when tscircuit is preferred");
        assert!(read_with(kr, "auto").pcb.ends_with("only.kicad_pcb"));
        assert_eq!(backends(kr), Backends { available: vec!["kicad"], active: "kicad" });

        let t_only = tmp("tsci-only");
        let tr = t_only.to_str().unwrap();
        touch(t_only.join("circuit.tsx"));
        assert!(read_with(tr, "kicad").pcb.ends_with("circuit.tsx"), "tscircuit-only project must still work when KiCad is preferred");
        assert!(read_with(tr, "auto").pcb.ends_with("circuit.tsx"));
        assert_eq!(backends(tr), Backends { available: vec!["tscircuit"], active: "tscircuit" });

        let cfg_only = tmp("tsci-cfg");
        touch(cfg_only.join("tscircuit.config.ts"));
        touch(cfg_only.join("src/index.tsx"));
        assert_eq!(circuit_entry(&cfg_only).as_deref(), Some("src/index.tsx"));

        let dual = tmp("dual");
        let dr = dual.to_str().unwrap();
        touch(dual.join("a.kicad_pro"));
        touch(dual.join("a.kicad_pcb"));
        touch(dual.join("a.circuit.tsx"));
        assert_eq!(backends(dr), Backends { available: vec!["kicad", "tscircuit"], active: "kicad" });
        assert!(read_with(dr, "auto").pcb.ends_with("a.kicad_pcb"));
        assert!(read_with(dr, "tscircuit").pcb.ends_with("a.circuit.tsx"));

        set_project_backend(dr, "tscircuit");
        assert!(read_with(dr, "auto").pcb.ends_with("a.circuit.tsx"));
        assert!(read_with(dr, "kicad").pcb.ends_with("a.circuit.tsx"));
        assert_eq!(backends(dr), Backends { available: vec!["kicad", "tscircuit"], active: "tscircuit" });

        set_project_backend(dr, "kicad");
        assert!(read_with(dr, "tscircuit").pcb.ends_with("a.kicad_pcb"));
        assert_eq!(backends(dr), Backends { available: vec!["kicad", "tscircuit"], active: "kicad" });

        set_project_backend(dr, "auto");
        std::fs::write(dual.join(".backplane.json"), r#"{"eda":"tscircuit"}"#).unwrap();
        assert!(read_with(dr, "auto").pcb.ends_with("a.circuit.tsx"));
        assert_eq!(backends(dr), Backends { available: vec!["kicad", "tscircuit"], active: "tscircuit" });
    }
    #[test] fn project_in_the_root_wins_and_prefers_the_matching_name() {
        let r = tmp("a"); for f in ["x.kicad_pro", "x.kicad_pcb", "other.kicad_pcb", "x.kicad_sch", "sub/y.kicad_pro", "sub/y.kicad_pcb"] { touch(r.join(f)) }
        let f = read(r.to_str().unwrap()); let root = crate::plat::tmp::sl(r.to_str().unwrap()); use crate::plat::tmp::sl;
        assert_eq!((sl(&f.pro), sl(&f.pcb), sl(&f.sch)), (format!("{root}/x.kicad_pro"), format!("{root}/x.kicad_pcb"), format!("{root}/x.kicad_sch")));
        assert_eq!(f.all, vec!["x.kicad_pro".to_string(), "sub/y.kicad_pro".to_string()]); // find lists the root level too
    }
    #[test] fn shallowest_below_with_copies_last_and_hidden_skipped() {
        let r = tmp("b"); for f in ["archive/a.kicad_pro", "deep/er/c.kicad_pro", "hw/m.kicad_pro", "hw/m.kicad_pcb", ".backplane/worktrees/w/h.kicad_pro", "node_modules/z.kicad_pro", "k-backups/z.kicad_pro", "a/b/c/d/e/too.kicad_pro"] { touch(r.join(f)) }
        let f = read(r.to_str().unwrap());
        assert_eq!(f.all, vec!["hw/m.kicad_pro", "deep/er/c.kicad_pro", "archive/a.kicad_pro"]);
        use crate::plat::tmp::sl; assert!(sl(&f.pro).ends_with("hw/m.kicad_pro") && sl(&f.pcb).ends_with("hw/m.kicad_pcb") && f.sch.is_empty());
    }
    #[test] fn altium_project_when_there_is_no_kicad_one() {
        let r = tmp("alt"); let root = r.to_str().unwrap().to_string(); use crate::plat::tmp::sl;
        touch(r.join("hw/Board.PcbDoc")); touch(r.join("hw/Top.SchDoc")); touch(r.join("Output/x.PrjPcb"));
        std::fs::write(r.join("hw/Thing.PrjPcb"), "[Design]\r\n[Document1]\r\nDocumentPath=Top.SchDoc\r\n[Document2]\r\nDocumentPath=Board.PcbDoc\r\n").unwrap();
        let f = read(&root);
        assert_eq!((sl(&f.pro), sl(&f.pcb), sl(&f.sch)), (sl(format!("{root}/hw/Thing.PrjPcb")), sl(format!("{root}/hw/Board.PcbDoc")), sl(format!("{root}/hw/Top.SchDoc"))));
        assert!(is_altium(&f));
        touch(r.join("k.kicad_pro")); let f = read(&root); assert!(f.pro.ends_with("k.kicad_pro") && !is_altium(&f), "KiCad's project wins");
    }
    #[test] fn backplane_json_names_win() {
        let r = tmp("c"); touch(r.join("x.kicad_pro")); touch(r.join("custom/b.kicad_pcb"));
        std::fs::write(r.join(".backplane.json"), r#"{"pcb":"custom/b.kicad_pcb","schematic":"s/top.kicad_sch"}"#).unwrap();
        let f = read(r.to_str().unwrap()); let root = r.to_str().unwrap(); use crate::plat::tmp::sl;
        assert_eq!(sl(&f.pcb), sl(format!("{root}/custom/b.kicad_pcb"))); assert_eq!(sl(&f.sch), sl(format!("{root}/s/top.kicad_sch")));
        let e = tmp("d"); let f = read(e.to_str().unwrap()); assert_eq!((f.pro.as_str(), f.pcb.as_str()), ("", ""));
        assert_eq!(abs(r"C:\bp\proj", "sub/a.kicad_pcb"), r"C:\bp\proj\sub\a.kicad_pcb");
        assert_eq!(abs(r"C:\bp\proj\", "ecc83-pp.kicad_pro"), r"C:\bp\proj\ecc83-pp.kicad_pro");
    }
    #[test] fn skips_macos_tcc_protected_dirs_and_bundles() {
        let r = tmp("tcc");
        for f in [
            "Library/Application Support/AddressBook/bad.kicad_pro",
            "Library/Application Support/AddressBook/bad.PrjPcb",
            "Pictures/Photos Library.photoslibrary/bad.kicad_pro",
            "Pictures/Photos Library.photoslibrary/bad.PrjPcb",
            "Pictures/Photo Booth Library/bad.kicad_pro",
            "hw/good.kicad_pro",
            "alt/good.PrjPcb",
        ] { touch(r.join(f)) }
        let k = found(&r);
        assert_eq!(k, vec!["hw/good.kicad_pro"], "must skip Library/AddressBook and Photos libraries: {k:?}");
        let a = altium_found(&r);
        assert_eq!(a, vec!["alt/good.PrjPcb"], "altium_found must skip TCC-protected dirs: {a:?}");
        // Keep a separate temp root for a legitimate project `library/` folder so case-insensitive filesystems (macOS APFS, Windows NTFS) do not merge it with `Library/`.
        let p = tmp("tcc-proj");
        touch(p.join("library/sub.kicad_pro"));
        assert_eq!(found(&p), vec!["library/sub.kicad_pro"], "must keep legitimate project library/");
    }
    #[test] fn finds_subfolder_project_in_macos_backplane_mirror_while_skipping_other_library_dirs() {
        let sim_home = tmp("tcc-mac-home");
        let h = sim_home.to_str().unwrap();
        let mirror = sim_home.join("Library/Application Support/Backplane/hub/far-kicad/desk/proj1");
        touch(mirror.join("main/board.kicad_pro"));
        touch(mirror.join("main/board.kicad_pcb"));
        touch(mirror.join("Photos Library.photoslibrary/bad.kicad_pro"));
        let other = sim_home.join("Library/Application Support/OtherApp/proj1");
        touch(other.join("main/other.kicad_pro"));

        assert_eq!(found_in(&mirror, h), vec!["main/board.kicad_pro"]);
        let f = read_in(mirror.to_str().unwrap(), h);
        use crate::plat::tmp::sl;
        assert_eq!(sl(&f.pro), sl(mirror.join("main/board.kicad_pro").to_string_lossy()));
        assert_eq!(sl(&f.pcb), sl(mirror.join("main/board.kicad_pcb").to_string_lossy()));
        // Scanning the simulated user home itself must still skip ~/Library completely.
        assert!(found_in(&sim_home, h).is_empty(), "scanning ~ must not descend into ~/Library");
        // Scanning another ~/Library app directory must still skip its subfolders.
        assert!(found_in(&other, h).is_empty(), "other ~/Library dirs must stay TCC-protected");
    }
    #[test] fn cli_path_discovers_local_and_fallback_dirs_and_windows_exe_first() {
        let root = tmp("tsci-cli-root");
        let extra = tmp("tsci-cli-extra");
        let name = if cfg!(windows) { "tsci.exe" } else { "tsci" };
        let alt = if cfg!(windows) { "tsci.cmd" } else { "tscircuit" };
        touch(extra.join(alt));
        assert_eq!(cli_path_in(&root, "", &[extra.to_path_buf()]), Some(extra.join(alt)));
        touch(extra.join(name));
        assert_eq!(cli_path_in(&root, "", &[extra.to_path_buf()]), Some(extra.join(name)));
        touch(root.join("node_modules/.bin").join(name));
        assert_eq!(cli_path_in(&root, "", &[extra.to_path_buf()]), Some(root.join("node_modules/.bin").join(name)));
        let custom = extra.join("custom-tsci");
        touch(custom.clone());
        assert_eq!(cli_path_in(&root, custom.to_str().unwrap(), &[extra.to_path_buf()]), Some(custom));
        assert_eq!(cli_path_in(&root, extra.join("missing").to_str().unwrap(), &[extra.to_path_buf()]), None);
    }
    #[test] fn cli_status_reads_package_version_beside_shim() {
        let root = tmp("tsci-status");
        let bin = root.join("node_modules/.bin");
        let shim = bin.join(if cfg!(windows) { "tsci.cmd" } else { "tsci" });
        touch(shim.clone());
        touch(root.join("node_modules/tscircuit/package.json"));
        std::fs::write(root.join("node_modules/tscircuit/package.json"), r#"{"name":"tscircuit","version":"0.1.99"}"#).unwrap();
        let status = cli_status(&root, &root, shim.to_str().unwrap());
        assert!(status.contains("0.1.99"), "status should include shim package version: {status}");
    }
}
