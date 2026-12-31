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
/// Heavy build/VCS/cache/venv directories skipped during recursive CAD project scans.
#[inline]
pub(crate) fn skip_walk_dir(name: &str) -> bool {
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
    let second: std::collections::HashSet<String> = { let ns = v.iter().map(String::as_str).collect(); v.iter().filter(|p| is_second(&ns, p, ".kicad_pro")).cloned().collect() };
    let key = |p: &String| { let parts: Vec<&str> = p.split('/').collect(); let c = parts[..parts.len() - 1].iter().any(|d| copies(&d.to_lowercase())); (c as u8, parts.len(), second.contains(p), p.clone()) };
    v.sort_by_key(key); v.truncate(50); v
}
/// Whether `n` is named as a copy of another of `ns`: a cloud folder that got two versions of `a.kicad_pcb` keeps one as `a 2.kicad_pcb` or
/// `a (somebody's conflicted copy).kicad_pcb`, and either comes before `a.kicad_pcb` in the order of bytes.
fn is_second(ns: &std::collections::HashSet<&str>, n: &str, ext: &str) -> bool {
    n.strip_suffix(ext).is_some_and(|stem| { let from = stem.rfind('/').map_or(0, |i| i + 1); stem[from..].match_indices(' ').any(|(i, _)| i > 0 && ns.contains(format!("{}{ext}", &stem[..from + i]).as_str())) })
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
fn pick(ns: &[String], ext: &str) -> String {
    let all: std::collections::HashSet<&str> = ns.iter().map(String::as_str).filter(|n| n.ends_with(ext)).collect();
    ns.iter().filter(|n| n.ends_with(ext)).min_by_key(|n| is_second(&all, n, ext)).cloned().unwrap_or_default()
}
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
    let text = crate::plat::read_file(abs(root, pro)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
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
    let bytes = crate::plat::read_file(pkg).ok()?;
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
    let version = cli_version(&path);
    format!("{}{}", path.display(), version.map(|v| format!(" · {v}")).unwrap_or_default())
}

/// Read package metadata without launching a project or global executable.
pub(crate) fn cli_version(path: &Path) -> Option<String> {
    crate::plat::fs::canonicalize(path).ok().and_then(|p| {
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
    })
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
        let package: serde_json::Value = serde_json::from_slice(&crate::plat::read_file(root.join("package.json")).ok()?).ok()?; // one read: from_reader on a bare File asks the system for each byte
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

pub fn read_with(root: &str, backend: &str) -> Files {
    read_with_tcc(root, backend, crate::plat::tcc_protected_dir)
}

fn read_with_tcc(root: &str, backend: &str, is_tcc: impl Fn(&Path) -> bool + Copy) -> Files {
    let cfg: serde_json::Value = crate::plat::read_text(format!("{root}/.backplane.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null);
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
    let cfg: serde_json::Value = crate::plat::read_text(format!("{root}/.backplane.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null);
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
    /// What a cloned repository's link to a device or a pipe did: every look at the project's boards waited for ever or filled the memory.
    #[cfg(unix)] #[test] fn a_settings_file_that_is_a_pipe_holds_up_no_look_at_the_project() {
        for name in [".backplane.json", "package.json", "x.PrjPcb"] {
            let d = tmp("pipe"); assert!(std::process::Command::new("mkfifo").arg(d.join(name)).status().unwrap().success());
            for f in ["a/a.kicad_pro", "a/a.kicad_sch", "a/a.kicad_pcb", "s.SchDoc"] { touch(d.join(f)) }
            let (root, sheet) = (d.to_string_lossy().into_owned(), d.join("s.SchDoc").to_string_lossy().into_owned()); let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || { let f = read_with(&root, "auto"); let _ = backends(&root); let _ = crate::files::altium::prj::find_for(&sheet); let _ = tx.send(f); });
            let f = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap_or_else(|_| panic!("{name}: the look never ended"));
            assert!(f.pcb.ends_with("a.kicad_pcb") || name == "x.PrjPcb", "{name}: {}", f.pcb);
        }
    }
    #[cfg(unix)] #[test] fn a_board_that_is_a_pipe_holds_up_no_look_at_the_fab() {
        let d = tmp("pipe-board"); touch(d.join("a.kicad_pro")); assert!(std::process::Command::new("mkfifo").arg(d.join("a.kicad_pcb")).status().unwrap().success());
        let (tx, rx) = std::sync::mpsc::channel(); let root = d.to_path_buf(); std::thread::spawn(move || { let _ = crate::fab::choice(&root); let _ = tx.send(()); });
        rx.recv_timeout(std::time::Duration::from_secs(20)).expect("the look never ended");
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
    #[test] fn a_package_that_uses_tscircuit_is_known_by_its_package_json_read_at_once() {
        let r = tmp("pkg"); touch(r.join("index.tsx"));
        let pkg = |deps: &str| std::fs::write(r.join("package.json"), format!(r#"{{"name":"web","description":"{}","devDependencies":{{{deps}}}}}"#, "x".repeat(8000))).unwrap();
        pkg(r#""react":"19""#); assert_eq!(circuit_entry(&r), None, "an ordinary React package");
        pkg(r#""@tscircuit/core":"1""#); assert_eq!(circuit_entry(&r).as_deref(), Some("index.tsx"));
        #[cfg(target_os = "linux")] { // this thread's own reads: every tool call of an agent comes through here, and one call a byte cost milliseconds
            let reads = || std::fs::read_to_string("/proc/thread-self/io").unwrap().lines().find_map(|l| l.strip_prefix("syscr: ")?.parse::<u64>().ok()).unwrap();
            let before = reads(); circuit_entry(&r); let n = reads() - before; assert!(n < 50, "{n} reads for one small file");
        }
        std::fs::write(r.join("package.json"), "{ not json").unwrap(); assert_eq!(circuit_entry(&r), None);
        std::fs::remove_file(r.join("package.json")).unwrap(); assert_eq!(circuit_entry(&r), None);
    }
    #[test] fn project_in_the_root_wins_and_prefers_the_matching_name() {
        let r = tmp("a"); for f in ["x.kicad_pro", "x.kicad_pcb", "other.kicad_pcb", "x.kicad_sch", "sub/y.kicad_pro", "sub/y.kicad_pcb"] { touch(r.join(f)) }
        let f = read(r.to_str().unwrap()); let root = crate::plat::tmp::sl(r.to_str().unwrap()); use crate::plat::tmp::sl;
        assert_eq!((sl(&f.pro), sl(&f.pcb), sl(&f.sch)), (format!("{root}/x.kicad_pro"), format!("{root}/x.kicad_pcb"), format!("{root}/x.kicad_sch")));
        assert_eq!(f.all, vec!["x.kicad_pro".to_string(), "sub/y.kicad_pro".to_string()]); // find lists the root level too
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
    #[test] fn a_cloud_folders_second_copy_is_not_the_projects_board() {
        for folder in ["", "board/"] {
            let d = tmp("conflict"); for n in ["amp", "amp 2", "amp (somebody's conflicted copy 2026-12-31)"] { for e in ["kicad_pro", "kicad_pcb", "kicad_sch"] { touch(d.join(format!("{folder}{n}.{e}"))) } }
            let f = read(&d.to_string_lossy()); for (p, e) in [(&f.pro, "pro"), (&f.pcb, "pcb"), (&f.sch, "sch")] { assert!(p.replace('\\', "/").ends_with(&format!("/{folder}amp.kicad_{e}")), "{p}") }
            assert_eq!(f.all.len(), 3, "they are listed all the same");
        }
        // a name with a space alone is a name
        let d = tmp("spaces"); for n in ["my amp", "psu"] { touch(d.join(format!("{n}.kicad_pro"))) } assert!(read(&d.to_string_lossy()).pro.ends_with("my amp.kicad_pro"));
    }
}
