//! Where SolidCraft's programs are, and the install of the pinned release.
//!
//! Found, in order: `BACKPLANE_SOLIDCRAFT` (a folder holding the programs, or its `bin`: a rig's or a developer's), the managed installs
//! under [`parent`] newest first, the hub's PATH, the places the upstream packages put them, and last SolidCraft's Flatpak (the person's
//! own installation, the system's, then an administrator's others: `flatpak.rs`, which also runs it). Settings > Editors' `solidcraft.path`
//! stands for `BACKPLANE_SOLIDCRAFT` where that is not set; both also take a Flatpak's app ID or its exported command. A Flatpak that is
//! too old or lacks a program is not used, and [`Runtime::flatpak`] says why beside the install's offer. The window program (`solidcraft`) and
//! the command-line one (`solidcraft-cli`: renders, measurements, the MCP server) are looked for one by one, so a machine with only the
//! CLI (a Boat, a Mac with the CLI zip) still renders and serves the agent's tools.
//!
//! The install downloads the pinned release asset from GitHub with the system's own downloader (`kicad::install`'s tools, through
//! proc.rs), checks it against the digest pinned here and the release's SHA256SUMS, unpacks it into a stage beside the destination, checks
//! the archive's member names, its links and that the programs are there, and only then renames it into `<parent>/<version>`. Nothing
//! privileged runs and nothing outside that folder is written. `solidcraft.install` (info) says how it goes; `solidcraft.runtime` what
//! is found.
use super::flatpak;
use crate::{hub::Hub, files::kicad::install as ki};
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering}, Arc, OnceLock}};

/// The release this Backplane is tested with.
pub const VERSION: &str = "0.80.0";
/// Where the releases are (said in the consent note, and the download's base).
pub const FROM: &str = "github.com/tangency-labs/solidcraft";

/// One release asset: its platform, name, pinned digest, how it is packed, and where its programs are inside its root folder
/// ("" where the asset has none: macOS's zip holds the CLI only; its window program ships as a disk image the hub does not unpack).
#[derive(Debug, PartialEq)]
pub struct Pin { pub platform: &'static str, pub asset: &'static str, pub root: &'static str, pub sha256: &'static str, pub format: &'static str, pub gui: &'static str, pub cli: &'static str, pub size: u64 }

pub const LINUX_X64: Pin = Pin { platform: "linux-x86_64", asset: "solidcraft-0.80.0-linux-x86_64.tar.gz", root: "solidcraft-0.80.0-linux-x86_64", sha256: "a48ef15749f2df57cfca549b9ed5a9f7547a5b94bbb9633d5568683f3f85d272", format: "tar.gz", gui: "bin/solidcraft", cli: "bin/solidcraft-cli", size: 277863920 };
pub const LINUX_ARM64: Pin = Pin { platform: "linux-arm64", asset: "solidcraft-0.80.0-linux-aarch64.tar.gz", root: "solidcraft-0.80.0-linux-aarch64", sha256: "9511ea2f2afd86858f2712302675f13fb4d59f45e2ebbc86187a9559ae859f0d", format: "tar.gz", gui: "bin/solidcraft", cli: "bin/solidcraft-cli", size: 254742184 };
pub const WINDOWS_X64: Pin = Pin { platform: "windows-x86_64", asset: "solidcraft-0.80.0-windows-x64-portable.zip", root: "solidcraft-0.80.0-windows-x64-portable", sha256: "d6be89f6fd40c894f5217521dd6a065885fb4f2e98910da6bed6ff198ca84658", format: "zip", gui: "solidcraft.exe", cli: "solidcraft-cli.exe", size: 278758067 };
pub const WINDOWS_ARM64: Pin = Pin { platform: "windows-arm64", asset: "solidcraft-0.80.0-windows-arm64-portable.zip", root: "solidcraft-0.80.0-windows-arm64-portable", sha256: "6808b3192d9178c382cce109fb5c21212577587f4c742c0252c2d3c46267ab2c", format: "zip", gui: "solidcraft.exe", cli: "solidcraft-cli.exe", size: 252439576 };
pub const MAC_ARM64: Pin = Pin { platform: "darwin-arm64", asset: "solidcraft-cli-0.80.0-macos-aarch64.zip", root: "solidcraft-cli-0.80.0-macos-aarch64", sha256: "ffb828b5f15421ca83cb72ceeb1d7978a90ea81d36fa23c9d8e63eaff09cead4", format: "zip", gui: "", cli: "solidcraft-cli", size: 186214953 };
pub const MAC_X64: Pin = Pin { platform: "darwin-x86_64", asset: "solidcraft-cli-0.80.0-macos-x86_64.zip", root: "solidcraft-cli-0.80.0-macos-x86_64", sha256: "5b988e01e27b26b21a45b756d1f8de191e3507908d5145a8a15fbb65aefb61d0", format: "zip", gui: "", cli: "solidcraft-cli", size: 209416488 };

/// The asset for an OS and architecture (Rust's names or uname's); None where upstream publishes none the hub can unpack.
pub fn pick(os: &str, arch: &str) -> Option<&'static Pin> {
    let (os, arch) = (os.to_lowercase(), arch.to_lowercase());
    let arch = match arch.as_str() { "amd64" | "x64" => "x86_64", "arm64" => "aarch64", a => a };
    match (os.as_str(), arch) {
        ("linux", "x86_64") => Some(&LINUX_X64), ("linux", "aarch64") => Some(&LINUX_ARM64),
        ("windows", "x86_64") => Some(&WINDOWS_X64), ("windows", "aarch64") => Some(&WINDOWS_ARM64),
        ("macos" | "darwin", "aarch64") => Some(&MAC_ARM64), ("macos" | "darwin", "x86_64") => Some(&MAC_X64), _ => None,
    }
}
/// This hub's asset.
pub fn here() -> Option<&'static Pin> { pick(std::env::consts::OS, std::env::consts::ARCH) }
/// A pin's fields as the install trusts them: a one-line change is checked before anything is downloaded.
pub fn check_pin(p: &Pin) -> Result<(), String> {
    let name = |s: &str| !s.is_empty() && s.len() < 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_');
    if !name(p.asset) || !name(p.root) || !p.asset.contains(VERSION) || !p.asset.ends_with(&format!(".{}", p.format)) { return Err("Invalid SolidCraft archive name".into()) }
    if p.sha256.len() != 64 || !p.sha256.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) { return Err("Invalid pinned digest".into()) }
    if !matches!(p.format, "tar.gz" | "zip") || p.cli.is_empty() { return Err("Invalid SolidCraft package".into()) }
    Ok(())
}
/// Where the download comes from. `BACKPLANE_SOLIDCRAFT_FEED` (a rig's, never a setting a client can send): an http(s) folder holding the
/// pinned asset and SHA256SUMS.txt, used instead of the release's; the pin is checked against it as against the release.
pub fn base_url(feed: Option<&str>) -> String {
    match feed.map(str::trim).filter(|f| f.starts_with("http://") || f.starts_with("https://")) {
        Some(f) => format!("{}/", f.trim_end_matches('/')),
        None => format!("https://{FROM}/releases/download/v{VERSION}/"),
    }
}

/// Where managed installs go: `<home>/solidcraft`; on Windows `<BACKPLANE_PREFIX>\solidcraft` (or the active guarded install's
/// `<builds>\solidcraft`, else `%LOCALAPPDATA%\Backplane\solidcraft`, since the home is in the roaming profile and multi-GB programs
/// do not belong there). Machine-local on every system: never part of what homes share.
pub fn parent(home: &Path) -> PathBuf {
    #[cfg(test)] { return home.join("solidcraft") } // a test never touches the machine's own folder
    #[cfg(not(test))]
    managed_parent_in(cfg!(windows), &crate::plat::dirs::process_env, crate::plat::dirs::process_env("BACKPLANE_BUILDS").as_deref(), home)
}
pub fn managed_parent_in(windows: bool, env: crate::plat::dirs::Env, builds: Option<&str>, home: &Path) -> PathBuf {
    if windows {
        if let Some(root) = crate::plat::dirs::win_local_root_in(env, builds) {
            return PathBuf::from(root).join("solidcraft");
        }
    }
    home.join("solidcraft")
}

/// What is found on this machine.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Runtime {
    /// The window program, when there is one (the pane needs it).
    pub gui: Option<PathBuf>,
    /// The command-line program (renders, measurements, MCP).
    pub cli: Option<PathBuf>,
    /// "managed" (installed by Backplane), "env" (`BACKPLANE_SOLIDCRAFT`), "set" (Settings > Editors' folder), "system" (PATH or a package's
    /// place), "flatpak", "" when nothing is found.
    pub source: &'static str,
    /// The managed install's version, or the Flatpak's ("" for the others: no program is started to ask).
    pub version: String,
    /// The Flatpak these programs are of, or the one that was found and cannot be used (its `problem`) when nothing else was.
    pub flatpak: Option<flatpak::App>,
}
impl Runtime {
    pub fn found(&self) -> bool { self.gui.is_some() || self.cli.is_some() }
    /// Takes from a usable Flatpak what is still missing.
    fn take_flatpak(&mut self, a: &flatpak::App, source: &'static str) {
        flatpak::remember(a);
        if self.source.is_empty() { self.source = source; self.version = a.version.clone(); }
        self.gui.get_or_insert_with(|| a.gui()); self.cli.get_or_insert_with(|| a.cli());
        self.flatpak = Some(a.clone());
    }
    /// Why the only SolidCraft here cannot be used.
    pub fn problem(&self) -> Option<&str> { self.flatpak.as_ref().map(|a| a.problem.as_str()).filter(|p| !p.is_empty()) }
    pub fn to_json(&self) -> Value {
        let s = |p: &Option<PathBuf>| p.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        json!({"flatpak": self.flatpak.as_ref().map(flatpak::App::to_json), "measure_summary": self.cli.is_some() && version_key(&self.version).is_some_and(|v| v.as_slice() >= &[0, 77, 0][..]),
            "code_mode": self.cli.is_some() && !version_older(&self.version, "0.67.0"), "installed": self.found(), "gui": s(&self.gui), "cli": s(&self.cli), "path": s(&self.gui.clone().or(self.cli.clone())), "source": self.source, "version": self.version})
    }
}
fn exe(name: &str, windows: bool) -> String { if windows { format!("{name}.exe") } else { name.to_string() } }
/// A program in `dir` (as the Linux archive lays it out, `bin/`; as the portable zip and the CLI zip do, flat).
fn in_dir(dir: &Path, name: &str, windows: bool) -> Option<PathBuf> {
    [dir.join("bin").join(exe(name, windows)), dir.join(exe(name, windows))].into_iter().find(|f| f.is_file())
}
/// Numeric version tuple for ordering ("0.80.0" > "0.56.0" > "0.50.0" > "0.9.0").
pub fn version_key(n: &str) -> Option<Vec<u64>> {
    if n.is_empty() { return None }
    n.split(['.', '-']).map(|x| x.parse::<u64>().ok()).collect()
}
/// Whether version `have` is strictly older than `want`.
pub fn version_older(have: &str, want: &str) -> bool {
    match (version_key(have), version_key(want)) { (Some(a), Some(b)) => a < b, _ => false }
}
/// Whether a Backplane-managed install is older than `target` and should be upgraded.
pub fn needs_upgrade(found: &Runtime, target: &str) -> bool {
    found.source == "managed" && version_older(&found.version, target)
}
/// Version folder names, newest first ("0.80.0" over "0.50.0" over "0.9.0"; names that are not versions last, by name).
pub fn newest_first(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| match (version_key(a), version_key(b)) { (Some(x), Some(y)) => y.cmp(&x), (Some(_), None) => std::cmp::Ordering::Less, (None, Some(_)) => std::cmp::Ordering::Greater, _ => a.cmp(b) });
    names
}
/// The places upstream's packages put the programs, after PATH.
pub fn system_dirs(windows: bool, macos: bool, user_home: Option<&Path>, program_files: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if windows { if let Some(p) = program_files { v.push(p.join("SolidCraft")); } return v }
    if macos { v.push("/Applications/SolidCraft.app/Contents/MacOS".into()); if let Some(h) = user_home { v.push(h.join("Applications/SolidCraft.app/Contents/MacOS")); } v.push("/opt/homebrew/bin".into()); }
    v.extend(["/usr/local/bin", "/usr/bin", "/opt/solidcraft/bin"].map(PathBuf::from));
    if let Some(h) = user_home { v.push(h.join(".local/bin")); }
    v
}
/// The search, pure but for reading folders: `over` (`BACKPLANE_SOLIDCRAFT`), the managed `parent`, then `dirs` (PATH and the packages'
/// places). The first place holding a program gives it; the window program and the CLI may come from different places only when the
/// earlier place has just one of them.
pub fn find_in(over: Option<&Path>, parent: &Path, dirs: &[PathBuf], windows: bool) -> Runtime {
    let mut r = Runtime::default();
    let take = |r: &mut Runtime, dir: &Path, source: &'static str, version: &str| {
        let (g, c) = (in_dir(dir, "solidcraft", windows), in_dir(dir, "solidcraft-cli", windows));
        if (g.is_some() && r.gui.is_none()) || (c.is_some() && r.cli.is_none()) {
            if r.source.is_empty() { r.source = source; r.version = version.to_string(); }
            if r.gui.is_none() { r.gui = g; }
            if r.cli.is_none() { r.cli = c; }
        }
    };
    if let Some(o) = over { take(&mut r, o, "env", ""); }
    let versions: Vec<String> = std::fs::read_dir(parent).into_iter().flatten().flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect();
    for v in newest_first(versions) { if !crate::update::bundles::visible(&parent.join(&v)) { continue } take(&mut r, &parent.join(&v), "managed", &v); }
    for d in dirs { if r.gui.is_some() && r.cli.is_some() { break } take(&mut r, d, "system", ""); }
    r
}
static HOME: OnceLock<PathBuf> = OnceLock::new();
/// Settings > Editors' folder for a SolidCraft the person has (`solidcraft.path`, a setting of this machine alone), as last read.
fn path_setting() -> &'static std::sync::Mutex<String> { static P: OnceLock<std::sync::Mutex<String>> = OnceLock::new(); P.get_or_init(Default::default) }
/// The folder a path names: itself, or a program's folder when the person gave the program.
pub fn folder_of(set: &str) -> Option<PathBuf> {
    let t = set.trim(); if t.is_empty() { return None }
    let p = Path::new(t);
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    Some(if matches!(name.as_str(), "solidcraft" | "solidcraft-cli" | "solidcraft.exe" | "solidcraft-cli.exe") && !p.is_dir() { p.parent().unwrap_or(p).to_path_buf() } else { p.to_path_buf() })
}
/// The Flatpaks of a test's own home (its installations and `flatpak` program): never the developer's.
#[cfg(test)] pub(crate) fn test_flatpaks() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, (Vec<flatpak::Place>, PathBuf)>> { static O: OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, (Vec<flatpak::Place>, PathBuf)>>> = OnceLock::new(); O.get_or_init(Default::default) }
#[cfg(not(test))]
fn flatpaks(_home: &Path, dirs: &[PathBuf], user: Option<&Path>) -> Vec<flatpak::App> {
    if !cfg!(target_os = "linux") { return vec![] }
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    flatpak::find(&flatpak::places(&env, user), dirs.iter().map(|d| d.join("flatpak")).find(|f| f.is_file()).as_deref())
}
#[cfg(test)]
fn flatpaks(home: &Path, _dirs: &[PathBuf], _user: Option<&Path>) -> Vec<flatpak::App> {
    test_flatpaks().lock().unwrap().get(home).map(|(places, program)| flatpak::find(places, Some(program))).unwrap_or_default()
}
#[cfg(test)] pub(crate) fn test_over() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, PathBuf>> { static O: OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, PathBuf>>> = OnceLock::new(); O.get_or_init(Default::default) }
/// What this machine has, read now (a few folder reads; nothing is started).
pub fn find(home: &Path) -> Runtime {
    let env = std::env::var_os("BACKPLANE_SOLIDCRAFT").filter(|v| !v.is_empty()).map(PathBuf::from);
    let set = folder_of(&path_setting().lock().unwrap());
    let from_set = env.is_none() && set.is_some();
    #[cfg(not(test))]
    let over = env.or(set);
    // a test names its stand-in programs for its own home (the environment is every test's at once)
    #[cfg(test)]
    let over = test_over().lock().unwrap().get(home).cloned();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).filter(|d| !d.as_os_str().is_empty()).collect();
    let user = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    dirs.extend(system_dirs(cfg!(windows), cfg!(target_os = "macos"), user.as_deref(), std::env::var_os("ProgramFiles").map(PathBuf::from).as_deref()));
    // a test hub finds only what it is given (`BACKPLANE_SOLIDCRAFT`) or installs: never the developer's own SolidCraft
    #[cfg(test)] dirs.clear();
    let apps = flatpaks(home, &dirs, user.as_deref());
    let mut r = with_flatpaks(over.as_deref(), &apps, || find_in(over.as_deref(), &parent(home), &dirs, cfg!(windows)));
    if from_set && r.source == "env" { r.source = "set"; }
    r
}
/// The search with the Flatpaks found: the one `over` names goes first, any other after everything else (`rest`).
fn with_flatpaks(over: Option<&Path>, apps: &[flatpak::App], rest: impl FnOnce() -> Runtime) -> Runtime {
    let named = over.and_then(|o| flatpak::named(o, apps));
    if let Some(a) = named.as_ref().filter(|a| a.problem.is_empty()) { let mut r = Runtime::default(); r.take_flatpak(a, "env"); return r }
    let mut r = rest();
    match apps.iter().find(|a| a.problem.is_empty()) {
        Some(a) => if r.gui.is_none() || r.cli.is_none() { r.take_flatpak(a, "flatpak") },
        None => if !r.found() { r.flatpak = named.or_else(|| apps.first().cloned()) },
    }
    r
}
/// The running hub's runtime (None before `start`).
pub fn current() -> Option<Runtime> { HOME.get().map(|h| find(h)) }
/// Why this machine's only SolidCraft cannot be used, None when there is a usable one or none at all.
pub fn unusable() -> Option<String> { current().and_then(|r| r.problem().map(str::to_string)) }
/// `solidcraft-cli` on this machine: the agent's MCP server, renders and measurements.
pub fn cli_path() -> Option<PathBuf> { current().and_then(|r| r.cli) }

/// The install's offer as the pane and Settings say it.
pub fn offer(p: Option<&Pin>, folder: &Path) -> Value {
    match p {
        Some(p) => json!({"available": true, "version": VERSION, "size": p.size, "from": FROM, "folder": folder.to_string_lossy(), "window": !p.gui.is_empty(),
            "note": format!("SolidCraft {VERSION} ({} MB) is downloaded from {FROM} into {}", (p.size + (1 << 19)) >> 20, folder.display())}),
        None => json!({"available": false, "version": VERSION, "note": format!("No SolidCraft download is published for this computer ({} {})", std::env::consts::OS, std::env::consts::ARCH)}),
    }
}
/// Info `solidcraft.runtime`: what is found, and the offer.
pub async fn publish(hub: &Arc<Hub>) -> Runtime {
    let home = hub.cfg.home.clone();
    let set = hub.setting("solidcraft.path").await.unwrap_or_default();
    *path_setting().lock().unwrap() = set.clone();
    let r = tokio::task::spawn_blocking(move || find(&home)).await.unwrap_or_default();
    let mut v = r.to_json(); v["offer"] = offer(here(), &parent(&hub.cfg.home)); v["set"] = json!(set);
    // A managed upgrade or a change in Settings can bring new MCP tools into a running hub.
    let old = hub.info_now()["solidcraft.runtime"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok());
    if old.as_ref().is_none_or(|prev| prev["cli"] != v["cli"]) {
        if let Some(cad) = crate::agents::solidcad::get() { cad.refresh(); }
    }
    hub.set_info("solidcraft.runtime", &v.to_string()).await; hub.bump_views();
    r
}
pub fn start(hub: &Arc<Hub>) {
    let _ = HOME.set(hub.cfg.home.clone());
    let hub = hub.clone();
    tokio::spawn(async move { publish(&hub).await; });
}

pub(crate) async fn upgrade(hub: &Arc<Hub>) {
    if !running() {
        if let Err(why) = start_install(hub, true, true).await {
            if !running() { say_state(hub, "failed", &why, 0, 0).await; }
        }
    }
}

// ---- The install ----------------------------------------------------------------------------------------------------------------

static RUNNING: AtomicBool = AtomicBool::new(false);
pub fn running() -> bool { RUNNING.load(Ordering::SeqCst) }
struct Run;
impl Drop for Run { fn drop(&mut self) { RUNNING.store(false, Ordering::SeqCst) } }

/// Why an install is refused, None when it may start.
pub fn refusal(consent: bool, running: bool, found: &Runtime, p: Option<&Pin>, copy: bool) -> Option<String> {
    if copy { return Some("This is a copy of a hub: it installs nothing".into()) }
    if !consent { return Some("Installing SolidCraft needs the person's consent".into()) }
    if running { return Some("SolidCraft is already being installed".into()) }
    let Some(p) = p else { return Some(offer(None, Path::new(""))["note"].as_str().unwrap_or("").to_string()) };
    // what the package brings is already there: nothing to do (a system CLI without the window program still gets the package's window;
    // a Backplane-managed install older than VERSION is allowed to upgrade cleanly)
    if found.cli.is_some() && (found.gui.is_some() || p.gui.is_empty()) && !needs_upgrade(found, VERSION) { return Some("SolidCraft is already installed".into()) }
    None
}
fn sc(e: String) -> String { e.replace("Backplane KiCad", "SolidCraft").replace("KiCad", "SolidCraft") }
/// The stage's unpacked root checked and moved to `<parent>/<version>`: every link inside it, the programs there and runnable.
pub fn place(unpack: &Path, parent: &Path, p: &Pin) -> Result<PathBuf, String> {
    let root = unpack.join(p.root);
    if !root.is_dir() { return Err("SolidCraft archive layout is not the expected one".into()) }
    ki::links_inside(unpack, &root).map_err(sc)?;
    for rel in [p.cli, p.gui].into_iter().filter(|r| !r.is_empty()) {
        let f = root.join(rel);
        if !std::fs::metadata(&f).is_ok_and(|m| m.is_file() && m.len() > 0) { return Err(format!("SolidCraft archive is incomplete: {rel} is missing")) }
        if p.platform.starts_with("windows") {
            let mut mz = [0u8; 2]; let _ = std::io::Read::read(&mut std::fs::File::open(&f).map_err(|e| e.to_string())?, &mut mz);
            if mz != *b"MZ" { return Err(format!("SolidCraft's {rel} is not a Windows program")) }
        } else {
            #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let m = std::fs::metadata(&f).map_err(|e| e.to_string())?.permissions().mode(); let _ = std::fs::set_permissions(&f, std::fs::Permissions::from_mode(m | 0o755)); }
        }
    }
    let dir = parent.join(VERSION);
    if !crate::update::bundles::visible(&dir) {
        let mut cmd = crate::proc::std_cmd(crate::proc::Kind::Local, root.join(p.cli));
        cmd.arg("--version").env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
        if !crate::proc::probe_output(cmd, std::time::Duration::from_secs(30)).is_some_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains(VERSION)) {
            return Err("SolidCraft failed its startup check. Keeping the previous version".into())
        }
    }
    if dir.symlink_metadata().is_ok() { return Err(format!("{} already exists; the installation there is kept", dir.display())) }
    std::fs::rename(&root, &dir).map_err(|e| format!("Could not move SolidCraft into {}: {e}", dir.display()))?;
    Ok(dir)
}
/// The archive checked against the pin and the release's sums, then unpacked into `stage/unpack`.
async fn unpack(t: &ki::Tools, pkg: &Path, sums: &str, stage: &Path, p: &Pin, log: &Path) -> Result<PathBuf, String> {
    let want = ki::sum_for(sums, p.asset).unwrap_or_default();
    let pk = pkg.to_path_buf(); let got = tokio::task::spawn_blocking(move || ki::sha256_file(&pk)).await.map_err(|e| e.to_string())??;
    if want != got || got != p.sha256 { let _ = std::fs::remove_file(pkg); return Err("SolidCraft archive checksum mismatch (the download was removed; Try again downloads it anew)".into()) }
    let unpack = stage.join("unpack"); std::fs::create_dir(&unpack).map_err(|e| e.to_string())?;
    if p.format == "zip" {
        let (z, r, u) = (pkg.to_path_buf(), p.root.to_string(), unpack.clone());
        tokio::task::spawn_blocking(move || ki::unzip(&z, &r, &u)).await.map_err(|e| e.to_string())?.map_err(sc)?;
    } else {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let members = ki::tool(&t.tar, &s(&["-tzf", &pkg.to_string_lossy()]), log, || {}).await.map_err(|e| format!("Could not read the SolidCraft archive: {e}"))?;
        ki::members_ok(&members, p.root, false).map_err(sc)?;
        ki::tool(&t.tar, &s(&["-xzf", &pkg.to_string_lossy(), "-C", &unpack.to_string_lossy()]), log, || {}).await.map_err(|e| format!("Could not unpack SolidCraft: {e}"))?;
    }
    Ok(unpack)
}
struct Stage(PathBuf);
impl Drop for Stage { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
/// Download, check, unpack, place. `say(state words, bytes done, bytes in all)` as it goes. Ok(the installed folder).
pub async fn fetch(base: &str, parent: &Path, p: &'static Pin, mut say: impl FnMut(&str, u64, u64)) -> Result<PathBuf, String> {
    check_pin(p)?;
    let _lock = crate::update::bundles::lock(parent)?;
    let t = ki::tools().map_err(sc)?;
    std::fs::create_dir_all(parent.join(".partial")).map_err(|e| format!("Could not make {}: {e}", parent.display()))?;
    let log = parent.join(".install.log");
    let stage = Stage(parent.join(format!(".install-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()))));
    std::fs::create_dir(&stage.0).map_err(|e| e.to_string())?;
    let pkg = parent.join(".partial").join(p.asset);
    let gp = match &t.get { ki::Getter::Curl(x) | ki::Getter::Wget(x) => x.clone() };
    let have = |f: &Path| std::fs::metadata(f).map_or(0, |m| m.len());
    // an http feed is a rig's on loopback: the downloader's https-only arguments are for the release
    let args = |url: &str, to: &Path| { let a = ki::get_args(&t.get, url, to); if url.starts_with("http://") { a.into_iter().filter(|x| !matches!(x.as_str(), "--proto" | "=https" | "--tlsv1.2" | "--https-only")).collect() } else { a } };
    say("Downloading", have(&pkg), p.size);
    if have(&pkg) != p.size {
        if have(&pkg) > p.size { let _ = std::fs::remove_file(&pkg); }
        let mut ok = Err(String::new());
        for _ in 0..3 {
            ok = ki::tool(&gp, &args(&format!("{base}{}", p.asset), &pkg), &log, || say("Downloading", have(&pkg), p.size)).await;
            if ok.is_ok() { break }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        if let Err(why) = ok { return Err(format!("The download stopped ({})", if why.is_empty() { "no answer".to_string() } else { why })) }
    }
    let sums = stage.0.join("SUMS");
    ki::tool(&gp, &args(&format!("{base}SHA256SUMS.txt"), &sums), &log, || {}).await.map_err(|_| format!("Could not download {base}SHA256SUMS.txt"))?;
    say("Checking", p.size, p.size);
    let un = unpack(&t, &pkg, &std::fs::read_to_string(&sums).unwrap_or_default(), &stage.0, p, &log).await?;
    say("Unpacking", p.size, p.size);
    let (u, par) = (un.clone(), parent.to_path_buf());
    let dir = tokio::task::spawn_blocking(move || place(&u, &par, p)).await.map_err(|e| e.to_string())??;
    let _ = std::fs::remove_file(&pkg); let _ = std::fs::remove_dir(parent.join(".partial"));
    Ok(dir)
}
/// Info `solidcraft.install` as it moves. An info key is not in the log, so open views are told to ask again (`bump_views`), as KiCad's install
/// does: setup's Design tools row and Settings follow each step to `done` or `failed`, and never wait on something else to redraw them (they stayed on
/// "Downloading: 44 of 166 MB" minutes after SolidCraft was in place, until the KiCad install moved the page).
async fn say_state(hub: &Arc<Hub>, state: &str, note: &str, done: u64, total: u64) {
    hub.set_info("solidcraft.install", &json!({"state": state, "note": note, "version": VERSION, "done": done, "total": total}).to_string()).await;
    hub.bump_views();
}
/// `editor.solidcraft.install {consent:true}`: starts the install and returns at once; info `solidcraft.install` follows it
/// (`running` with bytes, then `done` or `failed` with why), and `solidcraft.runtime` says the programs when it is done.
pub async fn install(hub: &Arc<Hub>, consent: bool) -> Result<String, String> {
    start_install(hub, consent, false).await
}

async fn start_install(hub: &Arc<Hub>, consent: bool, automatic: bool) -> Result<String, String> {
    let found = publish(hub).await;
    let p = here();
    if automatic && (p.is_none() || !needs_upgrade(&found, VERSION)
        || !path_setting().lock().unwrap().trim().is_empty()
        || std::env::var_os("BACKPLANE_SOLIDCRAFT").is_some_and(|v| !v.is_empty())) { return Ok(String::new()) }
    if let Some(why) = refusal(consent, running(), &found, p, crate::copy::on()) { return Err(why) }
    let p = p.ok_or("no package")?;
    let hold = automatic.then(|| crate::update::bundles::Hold::new(parent(&hub.cfg.home).join(VERSION))).transpose()?;
    if RUNNING.swap(true, Ordering::SeqCst) { return Err("SolidCraft is already being installed".into()) }
    let run = Run;
    say_state(hub, "running", "Downloading", 0, p.size).await;
    let hub = hub.clone();
    tokio::spawn(async move {
        let _run = run;
        let par = parent(&hub.cfg.home);
        let base = base_url(std::env::var("BACKPLANE_SOLIDCRAFT_FEED").ok().as_deref());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, u64, u64)>();
        let h2 = hub.clone();
        let teller = tokio::spawn(async move {
            let mut last = (String::new(), 0u64, std::time::Instant::now());
            while let Some((s, d, t)) = rx.recv().await {
                // a line a second while bytes move, and every change of step
                if s != last.0 || (d != last.1 && last.2.elapsed().as_millis() >= 900) { say_state(&h2, "running", &s, d, t).await; last = (s, d, std::time::Instant::now()); }
            }
        });
        let r = fetch(&base, &par, p, |s, d, t| { let _ = tx.send((s.to_string(), d, t)); }).await;
        drop(tx); let _ = teller.await;
        if r.is_ok() && super::embed::any_session_live() {
            if let Some(gate) = &hold {
                say_state(&hub, "running", "Verified. Waiting for SolidCraft sessions to close or Backplane to restart", p.size, p.size).await;
                gate.wait(async || super::embed::any_session_live()).await;
            }
        }
        drop(hold);
        match r {
            Ok(dir) => { eprintln!("solidcraft: installed in {}", dir.display()); publish(&hub).await; say_state(&hub, "done", "", p.size, p.size).await; }
            Err(why) => { eprintln!("solidcraft: install failed: {why}"); say_state(&hub, "failed", &why, 0, p.size).await; }
        }
    });
    Ok(format!("Installing SolidCraft {VERSION}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn touch(f: &Path) { std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f, "#!/bin/sh\n").unwrap(); }

    #[test]
    fn refusals() {
        let none = Runtime::default();
        let both = Runtime { gui: Some("g".into()), cli: Some("c".into()), source: "system", ..Default::default() };
        let old_managed = Runtime { gui: Some("g".into()), cli: Some("c".into()), source: "managed", version: "0.50.0".into(), ..Default::default() };
        let cur_managed = Runtime { gui: Some("g".into()), cli: Some("c".into()), source: "managed", version: VERSION.into(), ..Default::default() };
        let cli = Runtime { cli: Some("c".into()), source: "system", ..Default::default() };
        let previous = Runtime { version: "0.79.0".into(), ..cur_managed.clone() };
        assert!(needs_upgrade(&previous, VERSION));
        assert_eq!(refusal(true, false, &previous, Some(&LINUX_X64), false), None);
        assert_eq!(cur_managed.to_json()["measure_summary"], true);
        assert_eq!(old_managed.to_json()["measure_summary"], false);
        assert_eq!(both.to_json()["measure_summary"], false);
        assert!(refusal(false, false, &none, Some(&LINUX_X64), false).unwrap().contains("consent"));
        assert!(refusal(true, true, &none, Some(&LINUX_X64), false).unwrap().contains("already being"));
        assert!(refusal(true, false, &none, None, false).unwrap().contains("No SolidCraft download"));
        assert!(refusal(true, false, &none, Some(&LINUX_X64), true).unwrap().contains("copy"));
        assert!(refusal(true, false, &both, Some(&LINUX_X64), false).unwrap().contains("already installed"));
        assert!(refusal(true, false, &cur_managed, Some(&LINUX_X64), false).unwrap().contains("already installed"));
        assert_eq!(refusal(true, false, &old_managed, Some(&LINUX_X64), false), None, "older managed install may upgrade cleanly");
        assert_eq!(refusal(true, false, &none, Some(&LINUX_X64), false), None);
        assert_eq!(refusal(true, false, &cli, Some(&LINUX_X64), false), None, "the package brings the window program a CLI-only machine lacks");
        assert!(refusal(true, false, &cli, Some(&MAC_ARM64), false).is_some(), "macOS's package is the CLI alone");
    }
    #[test]
    fn placed_only_when_whole() {
        let t = crate::plat::tmp::dir("sc-place"); let d = t.to_path_buf();
        let (un, parent) = (d.join("unpack"), d.join("managed")); std::fs::create_dir_all(&parent).unwrap();
        assert!(place(&un, &parent, &LINUX_X64).is_err(), "no root");
        touch(&un.join(LINUX_X64.root).join("bin/solidcraft-cli"));
        assert!(place(&un, &parent, &LINUX_X64).unwrap_err().contains("bin/solidcraft is missing"));
        touch(&un.join(LINUX_X64.root).join("bin/solidcraft"));
        let dir = place(&un, &parent, &LINUX_X64).unwrap();
        assert_eq!(dir, parent.join(VERSION));
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(dir.join("bin/solidcraft-cli")).unwrap().permissions().mode() & 0o111, 0o111); }
        assert_eq!(find_in(None, &parent, &[], false).version, VERSION);
        // a second install never lands over the first
        touch(&un.join(LINUX_X64.root).join("bin/solidcraft-cli")); touch(&un.join(LINUX_X64.root).join("bin/solidcraft"));
        assert!(place(&un, &parent, &LINUX_X64).unwrap_err().contains("already exists"));
        // a link out of the runtime is refused
        #[cfg(unix)] {
            let un2 = d.join("unpack2"); touch(&un2.join(LINUX_ARM64.root).join("bin/solidcraft-cli")); touch(&un2.join(LINUX_ARM64.root).join("bin/solidcraft"));
            std::os::unix::fs::symlink("/etc/passwd", un2.join(LINUX_ARM64.root).join("bin/out")).unwrap();
            assert!(place(&un2, &d.join("m2"), &LINUX_ARM64).is_err());
        }
        // Windows' programs must be programs
        let un3 = d.join("unpack3"); touch(&un3.join(WINDOWS_X64.root).join("solidcraft-cli.exe")); touch(&un3.join(WINDOWS_X64.root).join("solidcraft.exe"));
        std::fs::create_dir_all(d.join("m3")).unwrap();
        assert!(place(&un3, &d.join("m3"), &WINDOWS_X64).unwrap_err().contains("not a Windows program"));
    }
    #[cfg(unix)] #[test]
    fn failed_upgrade_probe_never_exposes_or_replaces_a_runtime() {
        let t = crate::plat::tmp::dir("sc-failed-upgrade");
        let (un, parent) = (t.join("unpack"), t.join("managed"));
        touch(&parent.join("0.9.0/bin/solidcraft-cli"));
        touch(&un.join(LINUX_X64.root).join(LINUX_X64.cli));
        touch(&un.join(LINUX_X64.root).join(LINUX_X64.gui));
        let gate = crate::update::bundles::Hold::new(parent.join(VERSION)).unwrap();
        assert!(place(&un, &parent, &LINUX_X64).unwrap_err().contains("startup check"));
        drop(gate);
        assert!(!parent.join(VERSION).exists());
        assert_eq!(find_in(None, &parent, &[], false).version, "0.9.0");
    }

    #[test]
    fn managed_parent_honors_windows_prefix_and_builds() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| {
            pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string()).filter(|v| !v.is_empty())
        };
        let home = Path::new("/h/hub");
        let default_win = env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local")]);
        let with_pfx = env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local"), ("BACKPLANE_PREFIX", r"D:\Backplane")]);
        assert_eq!(managed_parent_in(true, &default_win, None, home), PathBuf::from(r"C:\Users\Ann\AppData\Local\Backplane").join("solidcraft"));
        assert_eq!(managed_parent_in(true, &default_win, Some(r"E:\Guarded"), home), PathBuf::from(r"E:\Guarded").join("solidcraft"));
        let pfx = managed_parent_in(true, &with_pfx, Some(r"E:\Guarded"), home);
        assert_eq!(pfx, PathBuf::from(r"D:\Backplane").join("solidcraft"));
        // solidcraft/web and tscircuit both derive from this parent
        assert_eq!(pfx.join("web"), PathBuf::from(r"D:\Backplane").join("solidcraft").join("web"));
        assert_eq!(pfx.with_file_name("tscircuit"), PathBuf::from(r"D:\Backplane").join("tscircuit"));
        assert_eq!(managed_parent_in(false, &with_pfx, Some(r"E:\Guarded"), home), home.join("solidcraft"));
    }
    #[cfg(unix)]
    #[test]
    fn a_flatpak_is_used_last_unless_it_is_named() {
        let d = crate::plat::tmp::dir("sc-rt-flatpak"); let (home, fp) = (d.join("home"), d.join("flatpak")); let id = flatpak::IDS[0];
        let place = |n: &str| flatpak::Place { dir: d.join(n), option: format!("--{n}"), name: n.into() };
        test_flatpaks().lock().unwrap().insert(home.clone(), (vec![place("user"), place("system")], fp.clone()));
        let over = |p: Option<PathBuf>| { let mut m = test_over().lock().unwrap(); match p { Some(p) => m.insert(home.clone(), p), None => m.remove(&home) }; };
        assert_eq!(find(&home), Runtime::default());
        // too old: not used, and the reason stands beside the install's offer
        flatpak::stand_in(&d.join("user"), flatpak::IDS[1], "0.49.1", "#!/bin/sh\n", "#!/bin/sh\n");
        let r = find(&home); let j = r.to_json();
        assert!(!r.found() && r.problem().unwrap().contains("too old") && j["installed"] == false && j["flatpak"]["version"] == "0.49.1", "{j}");
        assert_eq!(refusal(true, false, &r, Some(&LINUX_X64), false), None, "the managed install may start");
        // one that can be used
        flatpak::stand_in(&d.join("system"), id, "0.80.0", "#!/bin/sh\n", "#!/bin/sh\n");
        let r = find(&home); let j = r.to_json(); let bin = d.join("system/app").join(id).join("current/active/files/bin");
        assert_eq!((r.gui.clone(), r.cli.clone(), r.source, r.version.as_str(), r.problem()), (Some(bin.join("solidcraft")), Some(bin.join("solidcraft-cli")), "flatpak", "0.80.0", None));
        assert_eq!((&j["flatpak"]["id"], &j["flatpak"]["installation"], &j["installed"], &j["measure_summary"]), (&json!(id), &json!("system"), &json!(true), &json!(true)));
        // a managed install goes first, as before
        let managed = parent(&home).join("0.78.0/bin"); touch(&managed.join("solidcraft")); touch(&managed.join("solidcraft-cli"));
        let r = find(&home); assert_eq!((r.source, r.gui, r.flatpak), ("managed", Some(managed.join("solidcraft")), None));
        // and so does whatever a setting names: a Flatpak by its ID or its exported command, or a folder
        for p in [PathBuf::from(id), d.join("system/exports/bin").join(id)] { over(Some(p)); let r = find(&home); assert_eq!((r.source, r.cli), ("env", Some(bin.join("solidcraft-cli")))); }
        let own = d.join("own"); touch(&own.join("solidcraft")); touch(&own.join("solidcraft-cli")); over(Some(own.clone()));
        assert_eq!(find(&home).gui, Some(own.join("solidcraft")));
        // the one named cannot be used: what else is here is
        over(Some(flatpak::IDS[1].into())); assert_eq!(find(&home).source, "managed");
        over(None); test_flatpaks().lock().unwrap().remove(&home);
    }
}
