//! Setup's one-press installs of what lives outside Backplane: the agent CLIs with their vendors' own installers, Codex as its standalone release
//! binary checked against the digest GitHub publishes for it, Pi and DeepSeek Harness from npm with a pinned Node of their own (so neither needs Node
//! on the computer), and Tailscale and FreeCAD through winget on Windows. `plan` is pure: tool, system, what is
//! already there -> what a press does. `start` runs a plan detached and says how it goes in the info key `onboard.installs` (`{tool: {state, note}}`).
//! Nothing here asks for administrator rights itself. winget's own installers may show Windows' permission prompt once; the step says so beside the button.
//! `kicad.install` (kicad/install.rs) is the same for Backplane KiCad.
use crate::hub::Hub;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::{Path, PathBuf}, process::Stdio, sync::{Arc, Mutex}};

/// What a press on a tool's Install button does.
#[derive(Debug, PartialEq, Clone)]
pub enum Plan {
    /// `winget install --id <id>`
    Winget(&'static str),
    /// `sh -c <script> sh <args...>`
    Sh(&'static str, Vec<String>),
    /// `powershell -Command <command>`
    Ps(&'static str),
    /// `powershell -Command "& { <script> } '<arg>' ..."`
    PsScript(&'static str, Vec<String>),
    /// Nothing to run here: the page to open.
    Link(&'static str),
    /// A pinned Windows installer the hub downloads itself (resumable, checked against its pin) and runs silently for this user: FreeCAD on a
    /// Windows with no winget (Windows Server, LTSC/IoT, a fresh install before App Installer updates).
    Direct(&'static WinInstaller),
    /// A program run as it is, no shell: an agent CLI's own updater (`claude update`, `opencode upgrade`...).
    Run(String, Vec<String>),
}

/// A Windows installer pinned by version, address, size and sha256, run with `args` (silent, this user only: no administrator rights).
#[derive(Debug, PartialEq)]
pub struct WinInstaller { pub name: &'static str, pub version: &'static str, pub asset: &'static str, pub url: &'static str, pub sha256: &'static str, pub size: u64, pub args: &'static [&'static str] }
/// FreeCAD's Windows installer: the release winget's FreeCAD.FreeCAD gives (winget-pkgs manifests/f/FreeCAD/FreeCAD/1.1.4: the same
/// InstallerUrl and InstallerSha256; its user scope is NSIS `/CurrentUser`). `/S /CurrentUser` installs it silently into
/// %LOCALAPPDATA%\Programs (`install_dir`, given to it with `/D=`) (0.16.0 release check on Windows Server 2022: 133 s, 519 MB).
/// One line per pin; the tests check it.
pub const FREECAD_WIN: WinInstaller = WinInstaller { name: "FreeCAD", version: "1.1.4", asset: "FreeCAD_1.1.4-Windows-x86_64-py311-installer.exe", url: "https://github.com/FreeCAD/FreeCAD/releases/download/1.1.4/FreeCAD_1.1.4-Windows-x86_64-py311-installer.exe", sha256: "845f7101d33faf257a82a0cadc5f4f3804441f46ee493eb32b92fcf9c7147a24", size: 519314976, args: &["/S", "/CurrentUser"] };
/// Git for Windows' installer (its 64-bit release on GitHub; `git-for-windows/git` v2.56.1.windows.1, the digest GitHub publishes for the
/// asset): Inno Setup, run silently into %LOCALAPPDATA%\Programs\Git. Its install.iss has `PrivilegesRequired=none` and no override, so
/// `/CURRENTUSER` decides nothing: a hub that is not elevated installs for this user only (no administrator rights), an elevated one
/// installs for all users, so the hub then gives it Program Files and no `/DIR` (`elevated_line`); a Git already installed for all users
/// is never run over (`machine_git`: the installer would move it into one user's folder; bp-win, Nov 17).
/// (`install_dir`). For a Windows with no winget, as FreeCAD's. One line per pin; the tests check it.
pub const GIT_WIN: WinInstaller = WinInstaller { name: "Git", version: "2.56.1", asset: "Git-2.56.1-64-bit.exe", url: "https://github.com/git-for-windows/git/releases/download/v2.56.1.windows.1/Git-2.56.1-64-bit.exe", sha256: "c330c72e10b408cc39994bfefdb63542b0d93d21699325c3e0bd874af8a5a559", size: 66870448, args: &["/VERYSILENT", "/NORESTART", "/NOCANCEL", "/SP-", "/SUPPRESSMSGBOXES", "/CURRENTUSER"] };
/// Inno Setup (Git for Windows) rather than NSIS (FreeCAD): its switches, folder and registration differ.
fn inno(p: &WinInstaller) -> bool { p.name == "Git" }
/// A pin's fields agree with each other: a version of digits and dots, the asset FreeCAD names for that version, its release's address, a
/// lowercase sha256, a size, and silent per-user switches.
pub fn check_pin(p: &WinInstaller) -> Result<(), String> {
    if p.version.is_empty() || !p.version.chars().all(|c| c.is_ascii_digit() || c == '.') { return Err("Invalid installer version".into()) }
    if inno(p) {
        if p.asset != format!("Git-{}-64-bit.exe", p.version) { return Err("Invalid installer name".into()) }
        if p.url != format!("https://github.com/git-for-windows/git/releases/download/v{}.windows.1/{}", p.version, p.asset) { return Err("Invalid installer address".into()) }
        if p.sha256.len() != 64 || !p.sha256.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) { return Err("Invalid pinned digest".into()) }
        if p.size == 0 || !p.args.contains(&"/VERYSILENT") || !p.args.contains(&"/CURRENTUSER") { return Err("Invalid installer pin".into()) }
        return Ok(())
    }
    if !p.asset.starts_with(&format!("{}_{}-Windows-x86_64-", p.name, p.version)) || !p.asset.ends_with("-installer.exe") || p.asset.contains(['/', '\\']) { return Err("Invalid installer name".into()) }
    if p.url != format!("https://github.com/FreeCAD/FreeCAD/releases/download/{}/{}", p.version, p.asset) { return Err("Invalid installer address".into()) }
    if p.sha256.len() != 64 || !p.sha256.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) { return Err("Invalid pinned digest".into()) }
    if p.size == 0 || !p.args.contains(&"/S") || !p.args.contains(&"/CurrentUser") { return Err("Invalid installer pin".into()) }
    Ok(())
}
/// A downloaded installer is the pinned one: its size, its sha256 and a Windows program's header. Err says which, in the person's words.
pub fn verify(file: &Path, p: &WinInstaller) -> Result<(), String> {
    let len = std::fs::metadata(file).map_err(|e| format!("Could not read the {} installer: {e}", p.name))?.len();
    if len != p.size { return Err(format!("The {} installer is {len} bytes where {} were expected", p.name, p.size)) }
    let got = crate::files::kicad::install::sha256_file(file)?;
    if got != p.sha256 { return Err(format!("{} installer checksum mismatch", p.name)) }
    let mut mz = [0u8; 2]; let _ = std::io::Read::read(&mut std::fs::File::open(file).map_err(|e| e.to_string())?, &mut mz);
    if mz != *b"MZ" { return Err(format!("The {} installer is not a Windows program", p.name)) }
    Ok(())
}
/// Where the installer puts FreeCAD: `<LOCALAPPDATA>\Programs\FreeCAD <major.minor>` (its own per-user default), said to it with `/D=` so the
/// folder is the one this hub's environment names, and where the hub then finds `bin\freecadcmd.exe`.
pub fn install_dir(local_app_data: &Path, p: &WinInstaller) -> PathBuf {
    if inno(p) { return local_app_data.join("Programs").join("Git") } // Git for Windows' own per-user default
    let mm: Vec<&str> = p.version.split('.').take(2).collect();
    local_app_data.join("Programs").join(format!("{} {}", p.name, mm.join(".")))
}
/// The installer's command line after the program: its switches, then NSIS's `/D=<folder>`, which must come last and unquoted (spaces and all).
#[cfg(windows)]
pub fn installer_line(p: &WinInstaller, dest: &Path) -> String { if inno(p) { format!("{} /DIR=\"{}\"", p.args.join(" "), dest.display()) } else { format!("{} /D={}", p.args.join(" "), dest.display()) } }
/// The key FreeCAD's installer registers itself under (`Software\Microsoft\Windows\CurrentVersion\Uninstall\FreeCAD114` for 1.1.4).
pub fn uninstall_key(p: &WinInstaller) -> String { if inno(p) { "Git_is1".into() } else { format!("{}{}", p.name, p.version.replace('.', "")) } }
/// The program a pinned install leaves in its folder, which the hub then uses: FreeCAD's console program, Git's git.exe.
pub fn placed(p: &WinInstaller, dir: &Path) -> PathBuf { if inno(p) { dir.join("cmd").join("git.exe") } else { dir.join("bin").join("freecadcmd.exe") } }
/// macOS Homebrew bin dir holding a runnable `git` when no directory ahead of `/usr/bin` already provides one.
/// Preserves any user-selected `git` preceding `/usr/bin` and ignores non-executable files.
pub fn mac_git_dir_in_dirs(cur: &[PathBuf], dirs: &[&Path]) -> Option<PathBuf> {
    let usr_bin = cur.iter().position(|d| d == Path::new("/usr/bin"));
    let ahead = usr_bin.map_or(cur, |u| &cur[..u]);
    if ahead.iter().any(|d| is_runnable_file(&d.join("git"), "darwin")) { return None }
    dirs.iter().copied().find(|d| is_runnable_file(&d.join("git"), "darwin")).map(Path::to_path_buf)
}
/// Moves the macOS Homebrew bin dir holding a runnable `git` immediately ahead of `/usr/bin` (Apple's `xcrun` stub)
/// while keeping directories already ahead of `/usr/bin` (user overrides, managed tools) in front.
pub fn promote_mac_git_in(mut cur: Vec<PathBuf>, dirs: &[&Path]) -> Vec<PathBuf> {
    let Some(git_dir) = mac_git_dir_in_dirs(&cur, dirs) else { return cur };
    cur.retain(|d| d != &git_dir);
    let pos = cur.iter().position(|d| d == Path::new("/usr/bin")).unwrap_or(0);
    cur.insert(pos, git_dir);
    cur
}
/// On macOS, applies `promote_mac_git_in` for Homebrew's bin dirs; no-op elsewhere.
pub fn promote_mac_git(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") { return dirs }
    promote_mac_git_in(dirs, &[Path::new("/opt/homebrew/bin"), Path::new("/usr/local/bin")])
}
/// On macOS, returns the Homebrew `git` executable path when no runnable `git` precedes `/usr/bin` on `PATH`
/// (read-only, never mutates the process environment). Returns `None` on other platforms or when `PATH` already resolves a non-stub `git`.
pub fn mac_git_exe() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") { return None }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cur: Vec<PathBuf> = std::env::split_paths(&path).collect();
    mac_git_dir_in_dirs(&cur, &[Path::new("/opt/homebrew/bin"), Path::new("/usr/local/bin")]).map(|d| d.join("git"))
}
/// The `git` program to invoke: Homebrew's `git` on macOS when no runnable `git` precedes `/usr/bin` on `PATH`, else `"git"`.
pub fn git_program() -> PathBuf { mac_git_exe().unwrap_or_else(|| PathBuf::from("git")) }
/// On macOS, returns a `PATH` with Homebrew's `git` dir promoted immediately ahead of `/usr/bin` when needed; `None` otherwise (read-only).
pub fn mac_git_promoted_path() -> Option<std::ffi::OsString> {
    if !cfg!(target_os = "macos") { return None }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cur: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let cands = [Path::new("/opt/homebrew/bin"), Path::new("/usr/local/bin")];
    mac_git_dir_in_dirs(&cur, &cands)?;
    std::env::join_paths(promote_mac_git_in(cur, &cands)).ok()
}
/// After an install, or a hub started before one: Git for Windows' `cmd` folder put on this hub's PATH when no git is on it, so the hub and
/// the agents it starts find git without a restart (winget's and the installer's own PATH change reaches only new logins). Answers the folder.
/// Windows-only: Unix processes never call `std::env::set_var` while multithreaded; macOS resolves Homebrew git per-command via `mac_git_exe` / `promote_mac_git`.
pub fn git_pick_up() -> Option<PathBuf> {
    if !cfg!(windows) { return None }
    let path = std::env::var_os("PATH").unwrap_or_default();
    if std::env::split_paths(&path).any(|d| d.join("git.exe").is_file()) { return None }
    let dir = git_dirs(|k| std::env::var_os(k)).into_iter().find(|d| d.join("git.exe").is_file())?;
    let mut ps = vec![dir.clone()]; ps.extend(std::env::split_paths(&path));
    if let Ok(j) = std::env::join_paths(ps) { std::env::set_var("PATH", j) }
    Some(dir)
}
/// Where Git for Windows' `cmd` folder is when it is installed: for all users, then for this one.
pub fn git_dirs(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["ProgramW6432", "ProgramFiles"].iter().filter_map(|k| var(k)).map(|r| PathBuf::from(r).join("Git").join("cmd")).collect();
    if let Some(l) = var("LOCALAPPDATA") { v.push(PathBuf::from(l).join("Programs").join("Git").join("cmd")) }
    v.dedup(); v
}
/// The folder an uninstaller registration names (`reg query ... /v UninstallString`'s answer: `"C:\...\FreeCAD 1.1\Uninstall-FreeCAD.exe"`).
pub fn registered_dir(reg_out: &str) -> Option<PathBuf> {
    let l = reg_out.lines().find(|l| l.trim_start().starts_with("UninstallString"))?;
    let v = l.split_once("REG_SZ")?.1.trim().trim_matches('"');
    // a Windows path, read the same on any system the tests run on
    v.rsplit_once(['\\', '/']).map(|(d, _)| d).filter(|d| !d.is_empty()).map(PathBuf::from)
}
/// Where this version is registered for this user, if it is (Windows' own reg.exe; None elsewhere or when it is not).
async fn registered(p: &WinInstaller) -> Option<PathBuf> { registered_in("HKCU", p).await }
/// A Git for Windows installed for all users (its machine registration): its folder. The pinned installer is not run over it.
async fn machine_git() -> Option<PathBuf> {
    if let Some(d) = registered_in("HKLM", &GIT_WIN).await { return Some(d) }
    registered_in("HKLM\\Software\\WOW6432Node", &GIT_WIN).await
}
/// Whether this hub runs elevated (an administrator's full token): `fltmc` answers only then.
async fn elevated() -> bool {
    if !cfg!(windows) { return false }
    let Some(f) = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32").join("fltmc.exe")) else { return false };
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, f); c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    matches!(tokio::time::timeout(std::time::Duration::from_secs(20), c.status()).await, Ok(Ok(s)) if s.success())
}
/// Git for Windows' command line from an elevated hub: its switches less `/CURRENTUSER` and no `/DIR`, so the all-users install it makes stays in Program Files.
#[cfg(windows)]
pub fn elevated_line(p: &WinInstaller) -> String { p.args.iter().filter(|a| **a != "/CURRENTUSER").copied().collect::<Vec<_>>().join(" ") }
/// What the press says when Git is installed for all users already (too old, or not found on PATH).
pub fn machine_git_note(dir: &Path) -> String { format!("Git for all users is installed in {}, and Backplane does not move it. Update it there (Git for Windows' installer from https://git-scm.com/download/win, as an administrator), then press Check again", dir.display()) }
async fn registered_in(hive: &str, p: &WinInstaller) -> Option<PathBuf> {
    if !cfg!(windows) { return None }
    let reg = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32").join("reg.exe"))?;
    let key = if hive.contains('\\') { format!("{hive}\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}", uninstall_key(p)) } else { format!("{hive}\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}", uninstall_key(p)) };
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, reg); c.args(["query", &key, "/v", "UninstallString"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let o = tokio::time::timeout(std::time::Duration::from_secs(20), c.output()).await.ok()?.ok()?;
    registered_dir(&String::from_utf8_lossy(&o.stdout))
}
/// An installer's failure in the person's words. FreeCAD's quits silently (NSIS exit 2) when FreeCAD is running or this version is installed already.
pub fn installer_failed(p: &WinInstaller, code: Option<i32>) -> String {
    match code {
        Some(c) if inno(p) => format!("The {} installer stopped (exit {c}); close any Git Bash window, then Try again", p.name),
        Some(2) => format!("The {} installer stopped: close {} if it is open (agents' mechanical work uses it too), or remove an earlier {} {} in Windows' Installed apps, then Try again", p.name, p.name, p.name, p.version),
        Some(c) => format!("The {} installer stopped (exit {c})", p.name),
        None => format!("The {} installer was stopped", p.name),
    }
}
/// Where a pinned installer is downloaded and kept until it has run: it survives a failure and a hub restart, and the next try continues it.
/// Windows: `<BACKPLANE_PREFIX>\downloads` (or `<builds>\downloads`, else `%LOCALAPPDATA%\Backplane\downloads`, because the hub's home roams);
/// elsewhere `<home>/downloads`.
pub fn download_dir_in(windows: bool, env: crate::plat::dirs::Env, builds: Option<&str>, home: &Path) -> PathBuf {
    if windows {
        if let Some(root) = crate::plat::dirs::win_local_root_in(env, builds) {
            return PathBuf::from(root).join("downloads");
        }
    }
    home.join("downloads")
}
pub fn download_dir(home: &Path) -> PathBuf {
    #[cfg(test)] { return home.join("downloads") }
    #[cfg(not(test))]
    download_dir_in(cfg!(windows), &crate::plat::dirs::process_env, crate::plat::dirs::process_env("BACKPLANE_BUILDS").as_deref(), home)
}

pub const CLAUDE_SH: &str = "https://claude.ai/install.sh";
pub const CLAUDE_PS: &str = "irm https://claude.ai/install.ps1 | iex";
pub const AGY_SH: &str = "https://antigravity.google/cli/install.sh";
pub const AGY_PS: &str = "irm https://antigravity.google/cli/install.ps1 | iex";
pub const GROK_SH: &str = "https://x.ai/cli/install.sh";
pub const GROK_PS: &str = "irm https://x.ai/cli/install.ps1 | iex";
pub const OPENCODE_SH: &str = "https://opencode.ai/install";
pub const MUSE_SH: &str = "https://dev.meta.ai/install.sh";
pub const MUSE_PS: &str = "irm https://dev.meta.ai/install.ps1 | iex";
/// Oh My Pi's installer; `--binary` (`-Binary`) asks for its signed prebuilt program, which needs no Bun.
pub const OMP_SH: &str = "https://omp.sh/install";
pub const OMP_PS: &str = "& ([scriptblock]::Create((irm https://omp.sh/install.ps1))) -Binary";
pub const CODEX_RELEASES: &str = "https://github.com/openai/codex/releases/latest";

/// A vendor's own installer script: downloaded to a file (so a failed download stops here) and run with bash and the arguments after its address.
pub const VENDOR_SH: &str = r#"set -eu
# curl, else wget: a stock Ubuntu desktop has wget and no curl
if command -v curl >/dev/null 2>&1; then get() { curl --proto '=https' --tlsv1.2 -fsSL --connect-timeout 30 --speed-limit 1024 --speed-time 30 -o "$1" "$2"; }
elif command -v wget >/dev/null 2>&1; then get() { wget -q --https-only --connect-timeout=30 --read-timeout=30 -O "$1" "$2"; }
else get() { echo 'curl or wget is needed to download it, and neither was found' >&2; return 1; }; fi
t=$(mktemp); trap 'rm -f "$t"' 0
echo "Downloading the installer"
get "$t" "$1" || { echo "Could not download $1" >&2; exit 1; }
shift
echo "Running the installer"
bash "$t" "$@"
"#;

/// OpenCode has no Windows installer script: its latest release for this processor from GitHub, checked against the sha256 GitHub lists for it, into
/// `.opencode\bin` in the person's home, where its own Unix installer puts it. The baseline build runs on every x64 processor. Argument: x64-baseline or arm64.
pub const OPENCODE_PS: &str = r#"param($sys)
$ErrorActionPreference = 'Stop'; $global:ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
$name = 'opencode-windows-' + $sys + '.zip'
$dest = Join-Path $env:USERPROFILE '.opencode\bin'
$tmp = Join-Path $dest ('.opencode.' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$why = ''
try {
  New-Item -ItemType Directory -Force -Path $tmp | Out-Null
  Write-Output 'Looking up the latest OpenCode release'
  $rel = Invoke-RestMethod -UseBasicParsing -Uri 'https://api.github.com/repos/anomalyco/opencode/releases/latest'
  $asset = $rel.assets | Where-Object { $_.name -ceq $name } | Select-Object -First 1
  if (-not $asset) { throw ('The latest OpenCode release has no ' + $name) }
  if ([string]$asset.digest -notmatch '^sha256:[0-9a-f]{64}$') { throw ('The OpenCode release lists no checksum for ' + $name) }
  Write-Output ('Downloading OpenCode ' + $rel.tag_name)
  $zip = Join-Path $tmp 'opencode.zip'
  Invoke-WebRequest -UseBasicParsing -Uri ('https://github.com/anomalyco/opencode/releases/download/' + $rel.tag_name + '/' + $name) -OutFile $zip
  Write-Output 'Checking the checksum'
  if (('sha256:' + (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()) -cne $asset.digest) { throw 'OpenCode checksum mismatch' }
  $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
  if (Test-Path -LiteralPath $tar) { & $tar -xf $zip -C $tmp; if ($LASTEXITCODE -ne 0) { throw 'Could not unpack OpenCode' } }
  else { Expand-Archive -LiteralPath $zip -DestinationPath $tmp -Force }
  $exe = Join-Path $tmp 'opencode.exe'
  if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'The OpenCode archive holds no opencode.exe' }
  Move-Item -LiteralPath $exe -Destination (Join-Path $dest 'opencode.exe') -Force
  Write-Output ('Installed in ' + $dest)
} catch { $why = $_.Exception.Message }
Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
if ($why) { [Console]::Error.WriteLine($why); exit 1 }
"#;

/// The Node that Pi and DeepSeek Harness get: each its own copy, beside its package, so an older Node on the computer (or none) does not matter and
/// neither's update can break the other. DeepSeek Harness takes ^24.22.3 or >=26.13.1, Pi 22.19 and newer. Bump with `NODE_PINS`: the sizes and
/// the sha256 of https://nodejs.org/dist/v<version>/SHASUMS256.txt. The tests check the table's shape.
pub const NODE_VERSION: &str = "24.24.0";
/// (os, arch, Node's name for it, its archive, sha256, size)
pub const NODE_PINS: &[(&str, &str, &str, &str, &str, u64)] = &[
    ("linux", "x64", "linux-x64", "tar.gz", "dde10a3a9dc4b3a942ecd0aef322dd9ed3ad869eebe7988cfba8101efd6ea937", 58536341),
    ("linux", "arm64", "linux-arm64", "tar.gz", "b6f6681e3560e4d61ffbcd6686e25640624276f4b6b28015647bbeee0fb9a5a8", 58151492),
    ("darwin", "x64", "darwin-x64", "tar.gz", "584e8ea7a28ae61bd74d550c23883026b6febf7c0def35588a0ff62128875272", 54598457),
    ("darwin", "arm64", "darwin-arm64", "tar.gz", "a729e07b7a04780eaf657544ab0a6d6c25a64a06f835cbc4caf50d9fe4126e14", 53188409),
    ("windows", "x64", "win-x64", "zip", "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc", 37858374),
    ("windows", "arm64", "win-arm64", "zip", "e182bd1026a6811c5ef22d8380dcc0bbb78006f752ee911f830f9b418e0da22f", 33985219),
];
/// The agents npm is their maker's own way to ship, with no prebuilt program: (program, package).
pub const NPM_AGENTS: &[(&str, &str)] = &[("pi", "@earendil-works/pi-coding-agent"), ("dsh", "@deepseek-ai/dsh")];
pub fn npm_plan_for(tools: &Path, cmd: &str, pkg: &str, os: &str, arch: &str) -> Option<Plan> {
    let (_, _, sys, ext, sha, size) = NODE_PINS.iter().find(|p| p.0 == os && p.1 == arch)?;
    let url = format!("https://nodejs.org/dist/v{NODE_VERSION}/node-v{NODE_VERSION}-{sys}.{ext}");
    let args = vec![tools.to_string_lossy().into_owned(), cmd.into(), pkg.into(), url, sha.to_string(), size.to_string()];
    Some(if os == "windows" { Plan::PsScript(NPM_PS, args) } else { Plan::Sh(NPM_SH, args) })
}
/// An npm agent with its own pinned Node: both unpacked and installed in a folder beside the destination, started once, and only then moved to
/// `<tools>/<program>`, with a launcher in `<tools>/bin` (the hub's folder on its agents' PATH). A failure leaves what was there.
/// The launcher adds its Node after the PATH, so what the agent starts finds an npm even on a computer without one.
/// Arguments: the bin folder, the program, its package, Node's archive, its sha256 and size.
pub const NPM_SH: &str = r#"set -eu
bin=$1; cmd=$2; pkg=$3; url=$4; want=$5; size=$6
fail() { echo "$*" >&2; exit 1; }
if command -v curl >/dev/null 2>&1; then get() { curl --proto '=https' --tlsv1.2 -fsSL --connect-timeout 30 --speed-limit 1024 --speed-time 30 -o "$1" "$2"; }
elif command -v wget >/dev/null 2>&1; then get() { wget -q --https-only --connect-timeout=30 --read-timeout=30 -O "$1" "$2"; }
else fail 'curl or wget is needed to download it, and neither was found'; fi
root=${bin%/*}; dest="$root/$cmd"
mkdir -p "$bin"
tmp=$(mktemp -d "$root/.$cmd.XXXXXX")
trap '[ -e "$dest" ] || [ ! -e "$tmp/old" ] || mv "$tmp/old" "$dest"; rm -rf "$tmp"' 0
trap 'exit 1' HUP INT TERM
cd "$tmp"
echo 'Downloading Node.js for it'
get "$tmp/node" "$url" || fail 'Could not download Node.js'
echo 'Checking the checksum'
[ "$(wc -c < "$tmp/node" | tr -d ' \t\r\n')" = "$size" ] || fail 'Node.js size mismatch'
if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$tmp/node" | cut -d' ' -f1); else got=$(shasum -a 256 "$tmp/node" | cut -d' ' -f1); fi
[ "$want" = "$got" ] || fail 'Node.js checksum mismatch'
mkdir "$tmp/new"
tar -xzf "$tmp/node" -C "$tmp/new" --strip-components=1 || fail 'Could not unpack Node.js'
rm -f "$tmp/node"
echo "Installing $pkg from npm"
PATH="$tmp/new/bin:$PATH" "$tmp/new/bin/node" "$tmp/new/lib/node_modules/npm/bin/npm-cli.js" install -g --prefix "$tmp/new" --no-fund --no-audit --no-update-notifier --loglevel=error "$pkg@latest" || fail "npm could not install $pkg"
[ -e "$tmp/new/bin/$cmd" ] || fail "$pkg holds no $cmd"
echo 'Starting it once'
v=$("$tmp/new/bin/node" "$tmp/new/bin/$cmd" --version 2>&1) || { echo "$v" >&2; fail "$cmd was downloaded but does not start"; }
[ ! -e "$dest" ] || mv "$dest" "$tmp/old"
mv "$tmp/new" "$dest"
q=$(printf %s "$dest" | sed "s/'/'\\\\''/g")
printf '%s\n' '#!/bin/sh' "d='$q'" 'PATH="${PATH:+$PATH:}$d/bin"; export PATH' "exec \"\$d/bin/node\" \"\$d/bin/$cmd\" \"\$@\"" > "$tmp/launcher"
chmod 755 "$tmp/launcher"
mv -f "$tmp/launcher" "$bin/$cmd"
echo "Installed in $dest"
"#;
/// `NPM_SH` for Windows. Its launcher is a .cmd in the form `agents/proc.rs` `cmd_target` reads, so the hub starts node itself with no cmd.exe between.
pub const NPM_PS: &str = r#"param($bin, $cmd, $pkg, $url, $want, $size)
$ErrorActionPreference = 'Stop'; $global:ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
$root = Split-Path -Parent $bin; $dest = Join-Path $root $cmd
$tmp = Join-Path $root ('.' + $cmd + '.' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$old = Join-Path $tmp 'old'; $why = ''
try {
  New-Item -ItemType Directory -Force -Path $bin, $tmp, (Join-Path $tmp 'x') | Out-Null
  Write-Output 'Downloading Node.js for it'
  $zip = Join-Path $tmp 'node.zip'
  Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zip
  Write-Output 'Checking the checksum'
  if ((Get-Item -LiteralPath $zip).Length -ne [long]$size) { throw 'Node.js size mismatch' }
  if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant() -cne $want) { throw 'Node.js checksum mismatch' }
  Write-Output 'Unpacking Node.js'
  $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
  if (Test-Path -LiteralPath $tar) { & $tar -xf $zip -C (Join-Path $tmp 'x'); if ($LASTEXITCODE -ne 0) { throw 'Could not unpack Node.js' } }
  else { Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $tmp 'x') -Force }
  $new = (Get-ChildItem -LiteralPath (Join-Path $tmp 'x') -Directory | Select-Object -First 1).FullName
  $node = Join-Path $new 'node.exe'
  Write-Output ('Installing ' + $pkg + ' from npm')
  $env:PATH = $new + ';' + $env:PATH
  Set-Location -LiteralPath $tmp
  & $node (Join-Path $new 'node_modules\npm\bin\npm-cli.js') install -g --prefix $new --no-fund --no-audit --no-update-notifier --loglevel=error ($pkg + '@latest')
  if ($LASTEXITCODE -ne 0) { throw ('npm could not install ' + $pkg) }
  $at = 'node_modules\' + $pkg.Replace('/', '\')
  $about = Get-Content -Raw -LiteralPath (Join-Path $new (Join-Path $at 'package.json')) | ConvertFrom-Json
  $main = if ($about.bin -is [string]) { $about.bin } else { $about.bin.$cmd }
  if (-not $main) { throw ($pkg + ' holds no ' + $cmd) }
  $js = Join-Path $at ($main -replace '^\./', '').Replace('/', '\')
  Write-Output 'Starting it once'
  & $node (Join-Path $new $js) --version
  if ($LASTEXITCODE -ne 0) { throw ($cmd + ' was downloaded but does not start') }
  Set-Location -LiteralPath $root
  if (Test-Path -LiteralPath $dest) { try { Move-Item -LiteralPath $dest -Destination $old } catch { throw ('Close every running ' + $cmd + ' first, then try again') } }
  Move-Item -LiteralPath $new -Destination $dest
  $q = [string][char]34; $nl = [Environment]::NewLine; $up = '%~dp0..\' + $cmd + '\'
  [IO.File]::WriteAllText((Join-Path $bin ($cmd + '.cmd')), '@echo off' + $nl + $q + $up + 'node.exe' + $q + ' ' + $q + $up + $js + $q + ' %*' + $nl)
  Write-Output ('Installed in ' + $dest)
} catch { $why = $_.Exception.Message }
Set-Location -LiteralPath $root
if ((Test-Path -LiteralPath $old) -and -not (Test-Path -LiteralPath $dest)) { Move-Item -LiteralPath $old -Destination $dest }
Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
if ($why) { [Console]::Error.WriteLine($why); exit 1 }
"#;

/// Codex's standalone binaries at a pinned release: download one or more pinned assets (`CODEX_TAG`, `codex_bundle`), check each asset's size and
/// sha256 and extract it to a staging directory before atomically placing them into `$1` (a folder the hub puts on its PATH).
/// Arguments: folder, tag, followed by one or more 5-tuples `(asset, binary_name, kind, sha256, size)`.
/// Nothing is placed unless every asset passes verification.
pub const CODEX_SH: &str = r#"set -eu
dest=$1; tag=$2; shift 2
fail() { echo "$*" >&2; exit 1; }
command -v curl >/dev/null 2>&1 || command -v wget >/dev/null 2>&1 || fail 'curl or wget is needed to download Codex, and neither was found'
if command -v curl >/dev/null 2>&1; then get() { curl --proto '=https' --tlsv1.2 -fsSL --connect-timeout 30 --speed-limit 1024 --speed-time 30 -o "$1" "$2"; }
elif command -v wget >/dev/null 2>&1; then get() { wget -q --https-only --connect-timeout=30 --read-timeout=30 -O "$1" "$2"; }
else get() { echo 'curl or wget is needed to download it, and neither was found' >&2; return 1; }; fi
if command -v cygpath >/dev/null 2>&1; then dest=$(cygpath -u "$dest"); fi
[ $# -ge 5 ] && [ $(( $# % 5 )) -eq 0 ] || fail 'Invalid Codex arguments'
[ -n "$tag" ] || fail 'No pinned checksum'
case "$tag" in *[!A-Za-z0-9._-]*) fail 'Invalid Codex release' ;; esac
tmp=$(mktemp -d); trap 'rm -rf "$tmp"; [ -n "${dest:-}" ] && rm -f "$dest"/.codex-stage.$$.*' 0
mkdir -p "$tmp/stage"
: > "$tmp/names"
while [ $# -ge 5 ]; do
  asset=$1; name=$2; kind=$3; want=$4; size=$5; shift 5
  case "$asset" in codex-*) ;; *) fail 'Invalid Codex asset' ;; esac
  case "$name" in ''|*[!A-Za-z0-9._-]*|..|.) fail 'Invalid Codex binary name' ;; esac
  [ "${#want}" -eq 64 ] && [ -n "$size" ] || fail "No pinned checksum for $asset"
  echo "Downloading $asset"
  get "$tmp/pkg" "https://github.com/openai/codex/releases/download/$tag/$asset" || fail "Could not download $asset"
  echo 'Checking the checksum'
  len=$(wc -c < "$tmp/pkg" | tr -d ' \t\r\n')
  [ "$len" = "$size" ] || fail 'Codex size mismatch'
  if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$tmp/pkg" | cut -d' ' -f1); else got=$(shasum -a 256 "$tmp/pkg" | cut -d' ' -f1); fi
  [ "$want" = "$got" ] || fail 'Codex checksum mismatch'
  if [ "$kind" = tar.gz ]; then
    rm -rf "$tmp/x" && mkdir -p "$tmp/x"
    tar -xzf "$tmp/pkg" -C "$tmp/x"
    base=${name%.exe}
    f=$(find "$tmp/x" -type f -name "$base*" | head -n 1)
    [ -n "$f" ] || fail 'The Codex archive holds no program'
    mv "$f" "$tmp/stage/$name"
    rm -f "$tmp/pkg"
  else
    mv "$tmp/pkg" "$tmp/stage/$name"
  fi
  chmod +x "$tmp/stage/$name"
  printf '%s\n' "$name" >> "$tmp/names"
done
mkdir -p "$dest"
first=''
while IFS= read -r name; do
  [ ! -d "$dest/$name" ] || fail "$dest/$name is a directory"
  stage="$dest/.codex-stage.$$.$name"
  mv "$tmp/stage/$name" "$stage"
  chmod +x "$stage"
  mv -f "$stage" "$dest/$name"
  [ -n "$first" ] || first=$name
done < "$tmp/names"
echo "Installed in $dest/$first"
"#;

/// `CODEX_SH` for Windows: downloads one or more pinned Codex release assets from GitHub via curl.exe (or WebClient fallback),
/// verifies every asset's exact byte size and SHA-256 into a staging directory, and atomically moves them into `$dest` only after
/// every asset passes. Uses no POSIX shell (`sh.exe`) or Git Bash, and contains no double quotes (for `ps_call`).
pub const CODEX_PS: &str = r#"param($dest, $tag)
$ErrorActionPreference = 'Stop'; $global:ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
if ($args.Count -lt 5 -or ($args.Count % 5) -ne 0) { [Console]::Error.WriteLine('Invalid Codex arguments'); exit 1 }
if (-not $tag -or $tag -cnotmatch '^[A-Za-z0-9._-]+$') { [Console]::Error.WriteLine('Invalid Codex release'); exit 1 }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ('bp-codex-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$stage = Join-Path $tmp 'stage'
$curl = Join-Path $env:SystemRoot 'System32\curl.exe'
$hasCurl = Test-Path -LiteralPath $curl
$names = @(); $placed = @(); $keepBackups = @(); $why = ''
try {
  New-Item -ItemType Directory -Force -Path $stage | Out-Null
  for ($i = 0; $i -lt $args.Count; $i += 5) {
    $asset = [string]$args[$i]; $name = [string]$args[$i + 1]; $kind = [string]$args[$i + 2]; $want = [string]$args[$i + 3]; $size = [string]$args[$i + 4]
    if ($asset -cnotlike 'codex-*' -or $asset.Contains('/') -or $asset.Contains('\')) { throw 'Invalid Codex asset' }
    if (-not $name -or $name -eq '.' -or $name -eq '..' -or $name -cnotmatch '^[A-Za-z0-9._-]+$') { throw 'Invalid Codex binary name' }
    if ($want -cnotmatch '^[0-9a-f]{64}$' -or -not $size) { throw ('No pinned checksum for ' + $asset) }
    $wantSize = [long]$size
    Write-Output ('Downloading ' + $asset)
    $pkg = Join-Path $tmp 'pkg'
    if (Test-Path -LiteralPath $pkg) { Remove-Item -LiteralPath $pkg -Force }
    $url = 'https://github.com/openai/codex/releases/download/' + $tag + '/' + $asset
    if ($hasCurl) {
      & $curl --proto '=https' --tlsv1.2 -fsSL --connect-timeout 30 --speed-limit 1024 --speed-time 30 -o $pkg $url
      if ($LASTEXITCODE -ne 0) { throw ('Could not download ' + $asset) }
    } else {
      $wc = New-Object Net.WebClient
      try { $wc.DownloadFile($url, $pkg) } finally { $wc.Dispose() }
    }
    Write-Output 'Checking the checksum'
    if ((Get-Item -LiteralPath $pkg).Length -ne $wantSize) { throw 'Codex size mismatch' }
    if ((Get-FileHash -LiteralPath $pkg -Algorithm SHA256).Hash.ToLowerInvariant() -cne $want) { throw 'Codex checksum mismatch' }
    if ($kind -ceq 'tar.gz') {
      $x = Join-Path $tmp 'x'
      if (Test-Path -LiteralPath $x) { Remove-Item -LiteralPath $x -Recurse -Force }
      New-Item -ItemType Directory -Force -Path $x | Out-Null
      $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
      if (-not (Test-Path -LiteralPath $tar)) { throw 'Could not unpack Codex' }
      & $tar -xzf $pkg -C $x
      if ($LASTEXITCODE -ne 0) { throw 'Could not unpack Codex' }
      $base = $name -replace '\.exe$', ''
      $f = Get-ChildItem -LiteralPath $x -Recurse -File | Where-Object { $_.Name -like ($base + '*') } | Select-Object -First 1
      if (-not $f) { throw 'The Codex archive holds no program' }
      Move-Item -LiteralPath $f.FullName -Destination (Join-Path $stage $name) -Force
      Remove-Item -LiteralPath $pkg -Force
    } else {
      Move-Item -LiteralPath $pkg -Destination (Join-Path $stage $name) -Force
    }
    $names += $name
  }
  New-Item -ItemType Directory -Force -Path $dest | Out-Null
  $first = ''
  foreach ($name in $names) {
    $target = Join-Path $dest $name
    if (Test-Path -LiteralPath $target -PathType Container) { throw ($target + ' is a directory') }
    $st = Join-Path $dest ('.codex-stage.' + $PID + '.' + $name)
    Move-Item -LiteralPath (Join-Path $stage $name) -Destination $st -Force
    $bak = ''
    if (Test-Path -LiteralPath $target) {
      $bak = Join-Path $dest ('.codex-old.' + $PID + '.' + $name)
      try { Move-Item -LiteralPath $target -Destination $bak -Force } catch { throw ('Close every running ' + $name + ' first, then try again') }
    }
    try {
      Move-Item -LiteralPath $st -Destination $target -Force
      $placed += @{ target = $target; backup = $bak }
    } catch {
      if ($bak -and (Test-Path -LiteralPath $bak)) {
        if (-not (Test-Path -LiteralPath $target)) {
          try { Move-Item -LiteralPath $bak -Destination $target -Force } catch { $keepBackups += $bak }
        } else {
          $keepBackups += $bak
        }
      }
      throw ('Close every running ' + $name + ' first, then try again')
    }
    if (-not $first) { $first = $name }
  }
  foreach ($p in $placed) {
    if ($p.backup -and (Test-Path -LiteralPath $p.backup)) { Remove-Item -LiteralPath $p.backup -Force -ErrorAction SilentlyContinue }
  }
  Write-Output ('Installed in ' + (Join-Path $dest $first))
} catch {
  $why = $_.Exception.Message
  if ($placed) {
    for ($j = $placed.Count - 1; $j -ge 0; $j--) {
      $p = $placed[$j]
      $restored = $true
      try {
        if (Test-Path -LiteralPath $p.target) { Remove-Item -LiteralPath $p.target -Force }
        if ($p.backup -and (Test-Path -LiteralPath $p.backup)) { Move-Item -LiteralPath $p.backup -Destination $p.target -Force }
      } catch {
        $restored = $false
      }
      if (-not $restored -and $p.backup -and (Test-Path -LiteralPath $p.backup)) {
        $keepBackups += $p.backup
      }
    }
  }
  if ($keepBackups.Count -gt 0) {
    $why = $why + ' (rollback incomplete; previous binary preserved at ' + ($keepBackups -join ', ') + ')'
  }
}
Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
if ($dest -and (Test-Path -LiteralPath $dest -PathType Container)) {
  Get-ChildItem -LiteralPath $dest -File -Force -Filter ('.codex-stage.' + $PID + '.*') -ErrorAction SilentlyContinue | ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }
  $keepNames = @($keepBackups | ForEach-Object { [IO.Path]::GetFileName($_) })
  Get-ChildItem -LiteralPath $dest -File -Force -Filter ('.codex-old.' + $PID + '.*') -ErrorAction SilentlyContinue | Where-Object { $keepNames -notcontains $_.Name } | ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }
}
if ($why) { [Console]::Error.WriteLine($why); exit 1 }
"#;

/// FreeCAD's own release for Linux and macOS, from its GitHub releases, into `$2` (the hub's `freecad` folder, where `freecad/command` names
/// the console program the hub then finds: kicad/stepglb.rs `freecad_cmd`). `$1`: Linux-x86_64, Linux-aarch64, macOS-arm64 or macOS-x86_64.
/// The digest GitHub lists for the asset is checked before anything is placed. Linux: the AppImage is unpacked (`--appimage-extract`: no
/// FUSE is needed, and the console program runs from the unpacked tree). macOS: FreeCAD.app is copied out of the disk image. No
/// administrator password, and nothing outside that folder is changed.
pub const FREECAD_SH: &str = r#"set -eu
sys=$1; dest=$2
fail() { echo "$*" >&2; exit 1; }
if command -v curl >/dev/null 2>&1; then get() { curl --proto '=https' --tlsv1.2 -fsSL --connect-timeout 30 --speed-limit 1024 --speed-time 30 -o "$1" "$2"; }
elif command -v wget >/dev/null 2>&1; then get() { wget -q --https-only --connect-timeout=30 --read-timeout=30 -O "$1" "$2"; }
else fail 'curl or wget is needed to download FreeCAD, and neither was found'; fi
case "$sys" in Linux-*) ext=AppImage ;; macOS-*) ext=dmg ;; *) fail "No FreeCAD download for $sys" ;; esac
mkdir -p "$dest"
tmp=$(mktemp -d "$dest/.partial.XXXXXX"); mnt=
cleanup() { if [ -n "$mnt" ]; then hdiutil detach "$mnt" -quiet >/dev/null 2>&1 || true; fi; rm -rf "$tmp"; }
trap cleanup 0
echo 'Looking up the latest FreeCAD release'
get "$tmp/rel.json" https://api.github.com/repos/FreeCAD/FreeCAD/releases/latest || fail 'Could not read the FreeCAD release list'
# the API answers on one line: one field per line, then the tag, the asset's name and the digest that follows it
tr ',{}' '\n\n\n' < "$tmp/rel.json" | tr -d ' \r' > "$tmp/fields"
tag=$(sed -n 's/^"tag_name":"\([^"]*\)".*/\1/p' "$tmp/fields" | head -n 1)
# FreeCAD_<tag>-<system>[<oldest macOS it runs on>]-<arch>[-<more>].<ext>: newest stable build this macOS runs, any where the name gives no version
mac=; case "$sys" in macOS-*) mac=$(sw_vers -productVersion | cut -d. -f1) ;; esac
asset=$(sed -n 's/^"name":"\(FreeCAD_[^"]*\.'"$ext"'\)"$/\1/p' "$tmp/fields" | awk -v os="${sys%%-*}" -v arch="${sys#*-}" -v mac="$mac" '
  match($0, "-" os "[0-9]*-" arch "[-.]") {
    s = substr($0, RSTART + length(os) + 1); v = (s ~ /^[0-9]/) ? s + 0 : 0
    ex = (substr($0, RSTART + RLENGTH - 1, 1) == ".")
    st = ($0 !~ /-experimental[-.]/)
    if (v <= mac + 0 && (best == "" || st > best_st || (st == best_st && (v > top || (v == top && ex > best_ex))))) { best = $0; top = v; best_ex = ex; best_st = st }
  }
  END { print best }')
[ -n "$tag" ] && [ -n "$asset" ] || fail "The latest FreeCAD release has no download for $sys"
case "$tag$asset" in *[!A-Za-z0-9._-]*) fail 'Unexpected FreeCAD release name' ;; esac
want=$(awk -v n="\"name\":\"$asset\"" '$0==n { f=1 } f && index($0, "\"digest\":\"sha256:") == 1 { sub(/^"digest":"sha256:/, ""); sub(/".*/, ""); print; exit }' "$tmp/fields")
[ "${#want}" -eq 64 ] || fail "The FreeCAD release lists no checksum for $asset"
[ ! -e "$dest/$tag" ] || fail "$dest/$tag already exists; remove it and try again"
echo "Downloading FreeCAD $tag"
get "$tmp/pkg" "https://github.com/FreeCAD/FreeCAD/releases/download/$tag/$asset" || fail "Could not download $asset"
echo 'Checking the checksum'
if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$tmp/pkg" | cut -d' ' -f1); else got=$(shasum -a 256 "$tmp/pkg" | cut -d' ' -f1); fi
[ "$want" = "$got" ] || fail 'FreeCAD checksum mismatch'
echo 'Unpacking'
if [ "$ext" = AppImage ]; then
  chmod +x "$tmp/pkg"
  (cd "$tmp" && ./pkg --appimage-extract >/dev/null 2>&1) || fail 'Could not unpack the FreeCAD AppImage'
  [ -x "$tmp/squashfs-root/usr/bin/freecadcmd" ] || fail 'The FreeCAD AppImage holds no freecadcmd'
  mv "$tmp/squashfs-root" "$dest/$tag"
  cmd="$dest/$tag/usr/bin/freecadcmd"
else
  mnt="$tmp/mnt"; mkdir "$mnt"
  hdiutil attach "$tmp/pkg" -nobrowse -readonly -mountpoint "$mnt" -quiet || fail 'Could not open the FreeCAD disk image'
  [ -d "$mnt/FreeCAD.app" ] || fail 'The FreeCAD disk image holds no FreeCAD.app'
  mkdir "$tmp/out" && cp -R "$mnt/FreeCAD.app" "$tmp/out/" || fail 'Could not copy FreeCAD.app'
  mv "$tmp/out" "$dest/$tag"
  cmd="$dest/$tag/FreeCAD.app/Contents/Resources/bin/freecadcmd"
  [ -x "$cmd" ] || fail 'FreeCAD.app holds no freecadcmd'
fi
printf '%s\n' "$cmd" > "$tmp/command" && mv "$tmp/command" "$dest/command"
echo "Installed in $dest/$tag"
"#;
/// FreeCAD's release name for a system (`FREECAD_SH`'s first argument), None where it has none.
pub fn freecad_sys(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) { ("linux", "x64") => Some("Linux-x86_64"), ("linux", "arm64") => Some("Linux-aarch64"), ("darwin", "arm64") => Some("macOS-arm64"), ("darwin", "x64") => Some("macOS-x86_64"), _ => None }
}

/// The Codex release the installer is pinned to (github.com/openai/codex/releases/tag/rust-v0.170.0). Bump it with the table below: each
/// asset's size and the sha256 GitHub lists for it (`gh api repos/openai/codex/releases/tags/<tag>`). The tests check the table's shape.
pub const CODEX_TAG: &str = "rust-v0.170.0";
/// One pinned Codex release asset: (asset filename, installed binary name, kind ("tar.gz" or "raw"), sha256, size).
pub type CodexPin = (&'static str, &'static str, &'static str, &'static str, u64);
/// Codex's pinned release assets for one platform: the main `codex` CLI and its companion `codex-code-mode-host`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodexBundle {
    pub codex: CodexPin,
    pub code_mode_host: CodexPin,
}
pub const CODEX_PINS: &[(&str, &str, CodexBundle)] = &[
    ("linux", "x64", CodexBundle {
        codex: ("codex-x86_64-unknown-linux-musl.tar.gz", "codex", "tar.gz", "d054916ccd28a53820376b8d2f7c875184ca8f40fcd44bbabeb8ee240ce247f5", 119025052),
        code_mode_host: ("codex-code-mode-host-x86_64-unknown-linux-musl.tar.gz", "codex-code-mode-host", "tar.gz", "18ab29d970586890085c3eba1d55068fd66262154855e51a54f3708522fa4dc5", 27439149),
    }),
    ("linux", "arm64", CodexBundle {
        codex: ("codex-aarch64-unknown-linux-musl.tar.gz", "codex", "tar.gz", "0da6b061f6b5223901a5a73e841bd1466596e2ef620d68823360febed2ff7ebc", 121314071),
        code_mode_host: ("codex-code-mode-host-aarch64-unknown-linux-musl.tar.gz", "codex-code-mode-host", "tar.gz", "8ae871c5d494aa5842fff37adbbac9ca586b0c8af40d80d90feb8d1e10f86a59", 27615801),
    }),
    ("darwin", "arm64", CodexBundle {
        codex: ("codex-aarch64-apple-darwin.tar.gz", "codex", "tar.gz", "7c9f21d5cbae4860d14b379fdcf709ff399ce874fd714b58783e1b4199c2b9a9", 114545562),
        code_mode_host: ("codex-code-mode-host-aarch64-apple-darwin.tar.gz", "codex-code-mode-host", "tar.gz", "6fa48c023b445bfc52eb7f026a713f592a58e45d31e47d36a5498d75bbd6fbca", 25382409),
    }),
    ("darwin", "x64", CodexBundle {
        codex: ("codex-x86_64-apple-darwin.tar.gz", "codex", "tar.gz", "c858bb0149b003a8cf8840a1143c4d953f18bea23ba6ea861d5fdf0b5e29a5a3", 124603199),
        code_mode_host: ("codex-code-mode-host-x86_64-apple-darwin.tar.gz", "codex-code-mode-host", "tar.gz", "27092a235516773db88927c7413bbd54e7030cc5d96d66158851438ef905c741", 27399761),
    }),
    ("windows", "x64", CodexBundle {
        codex: ("codex-x86_64-pc-windows-msvc.exe", "codex.exe", "raw", "8d06dc231dba649c7d48d3eecab239c452a1ac498c41dd6492a6f301b90a22ce", 385571120),
        code_mode_host: ("codex-code-mode-host-x86_64-pc-windows-msvc.exe", "codex-code-mode-host.exe", "raw", "4dd22666894cbad119023ed64c973105050146f59847bacb8094dfe456efbb62", 80682800),
    }),
    ("windows", "arm64", CodexBundle {
        codex: ("codex-aarch64-pc-windows-msvc.exe", "codex.exe", "raw", "57e60c27714335aa05bfe64c65f11e874bf29633fe7515c1298faf9b5db1ac29", 326498096),
        code_mode_host: ("codex-code-mode-host-aarch64-pc-windows-msvc.exe", "codex-code-mode-host.exe", "raw", "dfc2b387a7f3fa70cac36d7ae4c6c22d455d9bb211ba7e4ef00e9b5cbad3d96c", 74984240),
    }),
];
/// Codex's pinned release bundle (`codex` + `codex-code-mode-host`) for a system. Hub `os` and `arch` words (linux, darwin, windows; x64, arm64).
pub fn codex_bundle(os: &str, arch: &str) -> Option<CodexBundle> { CODEX_PINS.iter().find(|(o, a, _)| *o == os && *a == arch).map(|(_, _, b)| *b) }
/// Codex's pinned `codex` CLI release asset for a system.
#[cfg(test)]
pub fn codex_asset(os: &str, arch: &str) -> Option<CodexPin> { codex_bundle(os, arch).map(|b| b.codex) }
pub fn codex_binary_name(os: &str) -> &'static str { if os == "windows" { "codex.exe" } else { "codex" } }
pub fn codex_code_mode_host_name(os: &str) -> &'static str { if os == "windows" { "codex-code-mode-host.exe" } else { "codex-code-mode-host" } }
pub fn codex_plan_for(tools: &Path, os: &str, tag: &str, pins: &[CodexPin]) -> Plan {
    let mut args = vec![tools.to_string_lossy().into_owned(), tag.to_string()];
    for &(asset, name, kind, sha, size) in pins {
        args.extend([asset.into(), name.into(), kind.into(), sha.into(), size.to_string()]);
    }
    if os == "windows" { Plan::PsScript(CODEX_PS, args) } else { Plan::Sh(CODEX_SH, args) }
}
/// What the Install button says before it runs: whether the install is checked against a pin, or runs the vendor's own script (named, with its address).
#[cfg(test)]
pub fn install_notice(tool: &str, os: &str) -> String {
    let script = match (tool, os) {
        ("claude", "windows") => Some("https://claude.ai/install.ps1"), ("claude", _) => Some(CLAUDE_SH),
        ("agy", "windows") => Some("https://antigravity.google/cli/install.ps1"), ("agy", _) => Some(AGY_SH),
        ("grok", "windows") => Some("https://x.ai/cli/install.ps1"), ("grok", _) => Some(GROK_SH),
        ("muse", "windows") => Some("https://dev.meta.ai/install.ps1"), ("muse", _) => Some(MUSE_SH),
        ("omp", "windows") => Some("https://omp.sh/install.ps1"), ("omp", _) => Some(OMP_SH),
        ("opencode", o) if o != "windows" => Some(OPENCODE_SH), _ => None };
    match (tool, script) {
        ("codex", _) => format!("Downloads Codex's release {CODEX_TAG} from GitHub and checks its size and sha256 against Backplane's pinned values before running anything."),
        ("opencode", None) => "Downloads OpenCode's latest release from GitHub and checks the sha256 GitHub lists for it.".into(),
        ("pi" | "dsh", _) => format!("Downloads Node.js {NODE_VERSION}, checked against Backplane's pinned sha256, and installs {} from npm with it.", NPM_AGENTS.iter().find(|a| a.0 == tool).unwrap().1),
        (_, Some(u)) => format!("Downloads and runs the vendor's own installer script from {u}. It is not checked against a pinned checksum: the vendor publishes none."),
        _ => "Downloads and runs its vendor's own installer.".into(),
    }
}

/// The folder the hub puts on the PATH of its agents, for what setup installs itself: Windows `<BACKPLANE_PREFIX>\tools\bin`
/// (or `<builds>\tools\bin`, else `%LOCALAPPDATA%\Backplane\tools\bin`), else `$XDG_DATA_HOME/backplane/tools/bin` or `~/.local/share/backplane/tools/bin`.
pub fn tools_dir_in(windows: bool, env: crate::plat::dirs::Env, builds: Option<&str>, home: &str) -> PathBuf {
    if windows {
        if let Some(root) = crate::plat::dirs::win_local_root_in(env, builds) {
            return PathBuf::from(root).join("tools").join("bin");
        }
    }
    let xdg = env("XDG_DATA_HOME");
    Path::new(xdg.as_deref().unwrap_or(&format!("{home}/.local/share"))).join("backplane/tools/bin")
}
pub fn tools_dir() -> PathBuf {
    let home = crate::plat::dirs::home_or_empty();
    #[cfg(test)]
    let env = |k: &str| {
        if k == "BACKPLANE_BUILDS" { return None }
        let val = crate::plat::dirs::process_env(k)?;
        if matches!(k, "BACKPLANE_PREFIX" | "LOCALAPPDATA") {
            let b = crate::plat::tmp::base();
            let p = Path::new(&val);
            if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) { return None }
            let b_canon = crate::plat::fs::canonicalize(&b).unwrap_or_else(|_| b.clone());
            if !p.starts_with(&b) && !p.starts_with(&b_canon) { return None }
            let mut anc = p;
            while !anc.exists() { anc = anc.parent()?; }
            if !crate::plat::fs::canonicalize(anc).is_ok_and(|c| c.starts_with(&b_canon)) { return None }
            return Some(val);
        }
        Some(val)
    };
    #[cfg(not(test))]
    let env = crate::plat::dirs::process_env;
    let builds = (!cfg!(test)).then(|| crate::plat::dirs::process_env("BACKPLANE_BUILDS")).flatten();
    tools_dir_in(cfg!(windows), &env, builds.as_deref(), &home)
}

/// What a press does for `tool` on this system, or None when the tool has no button (its guide is the way). `winget`/`node`: whether the checks found them.
pub fn plan(tool: &str, os: &str, arch: &str, winget: bool, node: bool) -> Option<Plan> {
    let unix = os == "linux" || os == "darwin";
    match tool {
        "tailscale" => match os { "windows" if winget => Some(Plan::Winget("Tailscale.Tailscale")), "windows" => Some(Plan::Link("https://tailscale.com/download/windows")), "darwin" => Some(Plan::Link("https://tailscale.com/download/mac")), _ => Some(Plan::Link("https://tailscale.com/download/linux")) },
        // Git for Windows: the hub's shell commands and (until the fetch in Rust reaches Windows) KiCad's download run in its sh
        "git" if os == "windows" && winget => Some(Plan::Winget("Git.Git")),
        "git" if os == "windows" && arch == "x64" => Some(Plan::Direct(&GIT_WIN)),
        "git" if os == "windows" => Some(Plan::Link("https://git-scm.com/download/win")),
        // macOS: Homebrew's git where Homebrew is, else Apple's Command Line Tools (its own window asks and installs; Check again after)
        "git" if os == "darwin" => Some(Plan::Sh(GIT_MAC_SH, vec![])),
        // Linux: the distribution's package, through pkexec (the desktop's own password prompt) where there is one; else the step's command to copy
        "git" if os == "linux" => Some(Plan::Sh(GIT_LINUX_SH, vec![])),
        // Linux and macOS: FreeCAD's own release into the hub's folder (`start` adds that folder); Windows: winget, else the same release's
        // installer, pinned, downloaded and run by the hub (x64 only: FreeCAD publishes no other Windows build)
        "freecad" => match (os, freecad_sys(os, arch)) {
            ("windows", _) if winget => Some(Plan::Winget("FreeCAD.FreeCAD")),
            ("windows", _) if arch == "x64" => Some(Plan::Direct(&FREECAD_WIN)),
            (_, Some(sys)) => Some(Plan::Sh(FREECAD_SH, vec![sys.into()])),
            _ => Some(Plan::Link("https://www.freecad.org/downloads.php")),
        },
        "claude" if unix => Some(Plan::Sh(VENDOR_SH, vec![CLAUDE_SH.into()])),
        "claude" if os == "windows" => Some(Plan::Ps(CLAUDE_PS)),
        "agy" if unix => Some(Plan::Sh(VENDOR_SH, vec![AGY_SH.into()])),
        "agy" if os == "windows" => Some(Plan::Ps(AGY_PS)),
        "grok" if unix => Some(Plan::Sh(VENDOR_SH, vec![GROK_SH.into()])),
        "grok" if os == "windows" => Some(Plan::Ps(GROK_PS)),
        "opencode" if unix => Some(Plan::Sh(VENDOR_SH, vec![OPENCODE_SH.into()])),
        "opencode" if os == "windows" => Some(Plan::PsScript(OPENCODE_PS, vec![if arch == "arm64" { "arm64" } else { "x64-baseline" }.into()])),
        "muse" if unix => Some(Plan::Sh(VENDOR_SH, vec![MUSE_SH.into()])),
        "muse" if os == "windows" => Some(Plan::Ps(MUSE_PS)),
        "omp" if unix => Some(Plan::Sh(VENDOR_SH, vec![OMP_SH.into(), "--binary".into()])),
        "omp" if os == "windows" => Some(Plan::Ps(OMP_PS)),
        _ if NPM_AGENTS.iter().any(|a| a.0 == tool) => { let a = NPM_AGENTS.iter().find(|a| a.0 == tool)?; npm_plan_for(&tools_dir(), a.0, a.1, os, arch) }
        "codex" => match codex_bundle(os, arch) {
            Some(b) => Some(codex_plan_for(&tools_dir(), os, CODEX_TAG, &[b.codex, b.code_mode_host])),
            // no standalone build for this system: npm only when Node is already there
            None if node => Some(if os == "windows" { Plan::Ps("npm install -g @openai/codex") } else { Plan::Sh("exec npm install -g @openai/codex", vec![]) }),
            None => Some(Plan::Link(CODEX_RELEASES)),
        },
        _ => None,
    }
}

/// macOS: `brew install git` with Homebrew, else Apple's Command Line Tools (`xcode-select --install` opens Apple's own installer window).
pub const GIT_MAC_SH: &str = "set -e; for b in /opt/homebrew/bin/brew /usr/local/bin/brew; do if [ -x \"$b\" ]; then exec \"$b\" install git; fi; done; xcode-select --install 2>&1 || true; echo 'The Apple installer window is open: finish it there, then press Check again.'";
/// Linux: the distribution's git through pkexec (a desktop password prompt) when there is one and a desktop to ask on; otherwise it stops
/// with the command to run in a terminal.
pub const GIT_LINUX_SH: &str = "for m in apt-get dnf pacman zypper apk; do command -v $m >/dev/null 2>&1 && break; m=; done
case $m in apt-get) a='apt-get install -y git';; dnf) a='dnf install -y git';; pacman) a='pacman -S --noconfirm git';; zypper) a='zypper --non-interactive install git';; apk) a='apk add git';; *) echo 'No package manager found: install git with the software tool of your system'; exit 1;; esac
if command -v pkexec >/dev/null 2>&1 && [ -n \"$DISPLAY$WAYLAND_DISPLAY\" ]; then exec pkexec $a; fi
echo \"Run in a terminal: sudo $a\"; exit 1";

/// Each tool's install: state, note and the share downloaded (0 to 1, a download with a known size only).
static STATE: Mutex<BTreeMap<String, (String, String, Option<f64>)>> = Mutex::new(BTreeMap::new());
static CODEX_REPAIR_FAIL_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
fn codex_busy(m: &BTreeMap<String, (String, String, Option<f64>)>) -> bool {
    ["codex", "update:codex", "repair:codex"].iter().any(|k| m.get(*k).map_or(false, |(s, _, _)| s == "running"))
}
fn is_runnable_file(p: &Path, os: &str) -> bool {
    let _ = os;
    let Ok(meta) = std::fs::metadata(p) else { return false };
    if !meta.is_file() { return false }
    #[cfg(unix)]
    if os != "windows" {
        use std::os::unix::fs::PermissionsExt;
        return meta.permissions().mode() & 0o111 != 0;
    }
    true
}
/// Whether Backplane's own `tools` directory has `codex` without a runnable companion `codex-code-mode-host`.
pub fn codex_needs_companion_repair(tools: &Path, os: &str) -> bool {
    tools.join(codex_binary_name(os)).is_file() && !is_runnable_file(&tools.join(codex_code_mode_host_name(os)), os)
}
/// Whether an installed `codex --version` line matches `tag` (e.g. `codex-cli 0.170.0` vs `rust-v0.170.0`).
pub fn codex_version_matches_tag(version_output: Option<&str>, tag: &str) -> bool {
    let Some(installed) = version_output.and_then(super::agent_versions::parse) else { return false };
    let Some(expected) = super::agent_versions::parse(tag.strip_prefix("rust-v").unwrap_or(tag)) else { return false };
    installed == expected
}
/// Plan to repair a Backplane-managed Codex install that is missing `codex-code-mode-host`.
/// Installs only `codex-code-mode-host` when the installed `codex` already matches `tag`, or both binaries from `tag` otherwise.
pub fn codex_repair_plan_for(tools: &Path, os: &str, tag: &str, bundle: CodexBundle, installed_version: Option<&str>) -> Option<Plan> {
    if !codex_needs_companion_repair(tools, os) { return None }
    if codex_version_matches_tag(installed_version, tag) {
        Some(codex_plan_for(tools, os, tag, &[bundle.code_mode_host]))
    } else {
        Some(codex_plan_for(tools, os, tag, &[bundle.codex, bundle.code_mode_host]))
    }
}
/// Repairs a Backplane-managed Codex install in `tools` when `codex` exists without `codex-code-mode-host`.
/// Returns `Ok(true)` if a repair ran and succeeded, `Ok(false)` if no repair was needed or allowed.
pub(crate) async fn repair_codex_in(hub: &Arc<Hub>, tools: &Path, os: &str, tag: &str, bundle: CodexBundle, path_override: Option<&std::ffi::OsStr>) -> Result<bool, String> {
    if crate::copy::on() || !codex_needs_companion_repair(tools, os) { return Ok(false) }
    let codex_path = tools.join(codex_binary_name(os));
    let mut ver_cmd = crate::proc::tokio_cmd_probe(crate::proc::Kind::Agent, &codex_path);
    ver_cmd.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let installed_version = match tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let child = crate::proc::spawn_off_worker(ver_cmd).await?;
        child.wait_with_output().await
    }).await {
        Ok(Ok(o)) if o.status.success() => {
            let out = String::from_utf8_lossy(&o.stdout);
            Some(if out.trim().is_empty() { String::from_utf8_lossy(&o.stderr).into_owned() } else { out.into_owned() })
        }
        _ => None,
    };
    let Some(plan) = codex_repair_plan_for(tools, os, tag, bundle, installed_version.as_deref()) else { return Ok(false) };
    let Some((prog, args)) = command(&plan) else { return Ok(false) };
    let log_dir = hub.cfg.home.join("installs");
    let _ = std::fs::create_dir_all(&log_dir);
    let log = log_dir.join("repair-codex.log");
    let res = run(hub, "repair:codex", &prog, &args, path_override, &log).await;
    STATE.lock().unwrap().remove("repair:codex");
    hub.set_info("onboard.installs", &snapshot()).await;
    hub.bump_views();
    res?;
    if codex_needs_companion_repair(tools, os) {
        return Err(format!("Codex repair finished, but {} is still missing", codex_code_mode_host_name(os)));
    }
    Ok(true)
}
/// Automatically repairs an existing Backplane-managed Codex install in the background if `codex-code-mode-host` is missing.
pub fn repair_codex_soon(hub: &Arc<Hub>) {
    if crate::copy::on() || crate::guard::safe() || cfg!(test) || crate::agents::proc::Cli::from_env().test_mode() { return }
    let tools = tools_dir();
    if !codex_needs_companion_repair(&tools, &hub.cfg.os) { return }
    let Some(bundle) = codex_bundle(&hub.cfg.os, &hub.cfg.arch) else { return };
    if CODEX_REPAIR_FAIL_AT.lock().unwrap().is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(300)) { return }
    {
        let mut state = STATE.lock().unwrap();
        if codex_busy(&state) { return }
        state.insert("repair:codex".into(), ("running".into(), format!("Repairing {}.", codex_code_mode_host_name(&hub.cfg.os)), None));
    }
    let h = hub.clone();
    let os = hub.cfg.os.clone();
    tokio::spawn(async move {
        let res = repair_codex_in(&h, &tools, &os, CODEX_TAG, bundle, None).await;
        STATE.lock().unwrap().remove("repair:codex");
        h.set_info("onboard.installs", &snapshot()).await;
        h.bump_views();
        match res {
            Ok(true) => {
                *CODEX_REPAIR_FAIL_AT.lock().unwrap() = None;
                eprintln!("tools_install: repaired {} in {}", codex_code_mode_host_name(&os), tools.display());
                super::models_probe::refresh_soon(&h);
            }
            Ok(false) => {}
            Err(why) => {
                *CODEX_REPAIR_FAIL_AT.lock().unwrap() = Some(std::time::Instant::now());
                eprintln!("tools_install: {} repair failed: {why}", codex_code_mode_host_name(&os));
            }
        }
    });
}
fn snapshot() -> String {
    let m = STATE.lock().unwrap();
    Value::Object(m.iter().map(|(k, (s, n, b))| { let mut v = json!({"state": s, "note": n}); if let Some(b) = b { v["progress"] = json!(b); } (k.clone(), v) }).collect()).to_string()
}
static MOVED: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// Waits for the end of the install of `tool` that runs now: whether it failed (false when none runs).
pub async fn failed(tool: &str) -> bool {
    loop {
        let moved = MOVED.notified(); tokio::pin!(moved); moved.as_mut().enable();
        match STATE.lock().unwrap().get(tool).map(|x| x.0.clone()).as_deref() { Some("running") => {} s => return s == Some("failed") }
        moved.await
    }
}
async fn say(hub: &Arc<Hub>, tool: &str, state: &str, note: &str) { say_bar(hub, tool, state, note, None).await }
async fn say_bar(hub: &Arc<Hub>, tool: &str, state: &str, note: &str, bar: Option<f64>) {
    STATE.lock().unwrap().insert(tool.into(), (state.into(), note.into(), bar)); MOVED.notify_waiters();
    hub.set_info("onboard.installs", &snapshot()).await; hub.bump_views();
}
/// The last line a program wrote ("" for none).
pub fn last_line(text: &str) -> String { text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect() }

/// A PowerShell script block called with these arguments, each a single-quoted literal.
/// PowerShell recognizes ASCII `'` and the four Unicode curly single quotes (`\u{2018}`..`\u{201B}`) as single-quote delimiters, so all five are doubled.
pub fn ps_call(script: &str, args: &[String]) -> String {
    args.iter().fold(format!("& {{ {script} }}"), |s, a| {
        let mut q = String::with_capacity(a.len());
        for c in a.chars() {
            q.push(c);
            if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') { q.push(c); }
        }
        format!("{s} '{q}'")
    })
}
/// Program and arguments for a plan (None for a link).
pub fn command(p: &Plan) -> Option<(String, Vec<String>)> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match p {
        Plan::Winget(id) => Some(("winget".into(), v(&["install", "--id", id, "-e", "--silent", "--accept-package-agreements", "--accept-source-agreements"]))),
        Plan::Sh(script, args) => { let mut a = v(&["-c", script, "sh"]); a.extend(args.iter().cloned()); Some(("sh".into(), a)) }
        Plan::Ps(c) => Some(("powershell".into(), v(&["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-ExecutionPolicy", "Bypass", "-Command", c]))),
        Plan::PsScript(script, args) => Some(("powershell".into(), v(&["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-ExecutionPolicy", "Bypass", "-Command", &ps_call(script, args)]))),
        Plan::Run(prog, args) => Some((prog.clone(), args.clone())),
        Plan::Link(_) | Plan::Direct(_) => None,
    }
}

fn norm_path(p: &Path, windows: bool) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/');
    if windows { s.to_ascii_lowercase() } else { s.to_string() }
}
/// Whether `path` is `dir` or inside `dir`, normalizing separators and ASCII case on Windows.
pub fn path_in_dir(path: &Path, dir: &Path, windows: bool) -> bool {
    let (p, d) = (norm_path(path, windows), norm_path(dir, windows));
    !d.is_empty() && (p == d || p.starts_with(&format!("{d}/")))
}
/// Whether `path` points to an external Codex bundle that cannot self-update via `codex update`
/// (Windows Codex Desktop `%LOCALAPPDATA%\OpenAI\Codex\bin\<build>\codex.exe` or Microsoft Store `WindowsApps\OpenAI.Codex_*`).
pub fn is_unupdatable_codex_path(path: &Path, windows: bool) -> bool {
    if !windows { return false }
    let p = norm_path(path, true);
    let local_desktop = std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|d| !d.is_empty())
        .map(|d| format!("{}/openai/codex/bin/", norm_path(Path::new(&d), true)))
        .is_some_and(|prefix| p.starts_with(&prefix));
    local_desktop
        || p.contains("/appdata/local/openai/codex/bin/")
        || p.contains("/windowsapps/openai.codex_")
}
/// Whether updating `codex` at `path` should install Backplane's pinned managed Codex bundle directly
/// instead of invoking `codex update`.
pub fn codex_uses_managed_install(path: &Path, tools: &Path, os: &str) -> bool {
    let windows = os == "windows";
    path_in_dir(path, tools, windows) || is_unupdatable_codex_path(path, windows)
}
/// Whether `codex update` output reports that the binary cannot detect its own installation method.
pub fn codex_update_unknown_method(output: &str) -> bool {
    let low = output.to_ascii_lowercase();
    low.contains("could not detect the codex installation method")
        || low.contains("could not determine the codex installation method")
}

/// What an agent's Update button (`update:<agent>`) does: the CLI's own updater found where the hub finds the CLI (agent_versions.rs `TABLE`); Codex placed
/// by setup's own install (in the tools folder, where `codex update` cannot replace it) or a non-self-updatable external bundle (Codex Desktop / Store on
/// Windows) gets Backplane's pinned managed install; a CLI with no updater, its page. None: the CLI is not found here.
pub fn update_plan(id: &str, path: &Path, tools: &Path, os: &str, arch: &str, node: bool) -> Option<Plan> {
    let s = super::agent_versions::of(id)?;
    if id == "codex" && codex_uses_managed_install(path, tools, os) {
        return match codex_bundle(os, arch) {
            Some(b) => Some(codex_plan_for(tools, os, CODEX_TAG, &[b.codex, b.code_mode_host])),
            None => plan("codex", os, arch, false, node),
        };
    }
    // what setup installed from npm is installed anew, with its Node; OpenCode's own updater runs its Unix installer, which Windows has no bash for
    let program = super::agent_versions::program(id);
    let ours = NPM_AGENTS.iter().any(|a| a.0 == program) && path_in_dir(path, tools, os == "windows");
    if ours || (id == "opencode" && os == "windows" && norm_path(path, true).contains("/.opencode/bin/")) { return plan(program, os, arch, false, node) }
    if s.update.is_empty() { return Some(Plan::Link(s.page)) }
    Some(Plan::Run(path.to_string_lossy().into_owned(), s.update.iter().map(|a| a.to_string()).collect()))
}

/// Runs an installer/updater command, falling back to Backplane's managed Codex bundle if `codex update`
/// fails because the external binary cannot detect its installation method.
async fn run_with_codex_fallback(
    hub: &Arc<Hub>,
    tool: &str,
    prog: &str,
    args: &[String],
    cli_path: Option<&std::ffi::OsStr>,
    fallback: Option<(String, Vec<String>, Option<std::ffi::OsString>)>,
    log: &Path,
) -> Result<(), String> {
    let r = run(hub, tool, prog, args, cli_path, log).await;
    if let (Err(_), Some((fb_prog, fb_args, fb_path))) = (&r, fallback) {
        let log_text = std::fs::read_to_string(log).unwrap_or_default();
        if codex_update_unknown_method(&log_text) {
            say(hub, tool, "running", "External Codex cannot self-update; installing Backplane's managed Codex.").await;
            return run(hub, tool, &fb_prog, &fb_args, fb_path.as_deref(), log).await;
        }
    }
    r
}

/// `onboard.install {tool}`: started, or refused with the reason. How it goes is the info key `onboard.installs`; `after` runs the checks again at the end.
pub async fn start(hub: &Arc<Hub>, tool: &str, winget: bool, node: bool, after: impl FnOnce(Arc<Hub>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + 'static) -> Result<String, String> {
    if crate::copy::on() { return Err("a copy of the log installs nothing".into()) }
    {
        let state = STATE.lock().unwrap();
        let busy = if tool == "codex" || tool == "update:codex" { codex_busy(&state) } else { state.get(tool).map_or(false, |(s, _, _)| s == "running") };
        if busy { return Err(format!("{tool} is being installed already")) }
    }
    if tool == "tscircuit" {
        use crate::update::tsci;
        if !tsci::installable() { return Err("Managed tscircuit downloads are unavailable".into()) }
        if !hub.setting("tscircuit.path").await.unwrap_or_default().is_empty() {
            return Err("Clear the custom tsci path in Settings first".into())
        }
        let h = hub.clone();
        say(hub, "tscircuit", "running", "Starting.").await;
        tokio::spawn(async move {
            match tsci::ensure_cli(&h, true, true).await {
                Ok(()) => say(&h, "tscircuit", "done", "Installed.").await,
                Err(why) => say(&h, "tscircuit", "failed", &why).await,
            }
            after(h).await;
        });
        return Ok("installing tscircuit".into())
    }
    let p = match tool.strip_prefix("update:") {
        Some(id) => { let path = crate::agents::proc::Cli::from_env().resolve(super::agent_versions::program(id)).map_err(|_| format!("{id} is not installed here"))?;
            update_plan(id, &path, &tools_dir(), &hub.cfg.os, &hub.cfg.arch, node) }
        None => plan(tool, &hub.cfg.os, &hub.cfg.arch, winget, node),
    };
    let Some(p) = p else { return Err(format!("{tool} has no install button; follow its guide")) };
    // FreeCAD's own release goes into the hub's folder, where the hub then finds it (freecad/command)
    let p = match p { Plan::Sh(s, mut a) if tool == "freecad" => { a.push(hub.cfg.home.join("freecad").to_string_lossy().into_owned()); Plan::Sh(s, a) } p => p };
    if let Plan::Direct(pin) = p {
        let tool = tool.to_string(); let name = tool.clone();
        say(hub, &tool, "running", "Starting.").await;
        let h = hub.clone();
        let log = hub.cfg.home.join("installs"); let _ = std::fs::create_dir_all(&log); let log = log.join(format!("{}.log", tool.replace(':', "-")));
        let dir = download_dir(&hub.cfg.home);
        tokio::spawn(async move {
            match direct(&h, &tool, pin, &dir, &log).await { Ok(()) => say(&h, &tool, "done", "Installed.").await, Err(why) => say(&h, &tool, "failed", &why).await }
            after(h).await;
        });
        return Ok(format!("installing {name}"))
    }
    // Agent updaters can invoke their package manager by name (Codex uses brew for a Homebrew cask).
    let cli_path = matches!(&p, Plan::Run(..)).then(|| crate::agents::proc::Cli::from_env().child_path()).flatten();
    // If an external `codex update` fails with an unknown installation method, fall back to Backplane's managed bundle.
    let codex_fallback = if tool == "update:codex" && matches!(&p, Plan::Run(..)) {
        codex_bundle(&hub.cfg.os, &hub.cfg.arch)
            .and_then(|b| command(&codex_plan_for(&tools_dir(), &hub.cfg.os, CODEX_TAG, &[b.codex, b.code_mode_host])))
            .map(|(fp, fa)| (fp, fa, None))
    } else {
        None
    };
    let Some((prog, args)) = command(&p) else { return Err("open its download page".into()) };
    let (prog, args) = if matches!(&p, Plan::Run(..)) {
        let (unwrapped, mut pre) = super::accounts_io::unshim_cmd_with(Path::new(&prog), cli_path.as_deref());
        pre.extend(args);
        (unwrapped.to_string_lossy().into_owned(), pre)
    } else {
        (prog, args)
    };
    let tool = tool.to_string(); let name = tool.clone();
    say(hub, &tool, "running", "Starting.").await;
    let h = hub.clone();
    let log = hub.cfg.home.join("installs"); let _ = std::fs::create_dir_all(&log); let log = log.join(format!("{}.log", tool.replace(':', "-")));
    tokio::spawn(async move {
        let r = run_with_codex_fallback(&h, &tool, &prog, &args, cli_path.as_deref(), codex_fallback, &log).await;
        match r { Ok(()) => say(&h, &tool, "done", "Installed.").await, Err(why) => {
            eprintln!("onboard: {tool} failed: {why}");
            say(&h, &tool, "failed", &why).await;
        } }
        super::models_probe::refresh_soon(&h); // the picker finds what was just installed (or updated) now, not at the next 15-minute round
        after(h).await;
    });
    Ok(format!("installing {name}"))
}
/// A pinned installer: downloaded into `dir` with the system's curl (Windows' own System32 curl.exe), continuing what an earlier try left there
/// and retrying a cut connection as KiCad's download does, then checked (`verify`), run with its silent per-user switches, and the console
/// program it placed written to `<home>/freecad/command` so the hub uses it at once.
async fn direct(hub: &Arc<Hub>, tool: &str, p: &'static WinInstaller, dir: &Path, log: &Path) -> Result<(), String> {
    use crate::files::kicad::install::{get_args, tools, Bytes, Meter, Getter};
    check_pin(p)?;
    let _ = std::fs::write(log, "");
    let t = tools()?;
    let gp = match &t.get { Getter::Curl(x) | Getter::Wget(x) => x.clone() };
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    let file = dir.join(p.asset);
    let have = |f: &Path| std::fs::metadata(f).map_or(0, |m| m.len());
    // more than the pin is never this file: start again
    if have(&file) > p.size { let _ = std::fs::remove_file(&file); }
    let before = have(&file);
    let mb = |b: u64| (b + (1 << 19)) >> 20;
    let head = format!("Downloading {} {}", p.name, p.version);
    if before < p.size {
        say(hub, tool, "running", &if before > 0 { format!("{head} (continuing from {} MB)", mb(before)) } else { head.clone() }).await;
        let mut meter = Meter::default();
        let tick = |meter: &mut Meter| {
            let b = meter.at(std::time::Instant::now(), have(&file), p.size);
            STATE.lock().unwrap().insert(tool.into(), ("running".into(), format!("{head}: {}", b.words()), Some((b.share() * 1000.).round() / 1000.)));
            let h = hub.clone(); tokio::spawn(async move { h.set_info("onboard.installs", &snapshot()).await; h.bump_views(); });
        };
        let mut ok = Err(String::new());
        for _ in 0..3 {
            ok = crate::files::kicad::install::tool(&gp, &get_args(&t.get, p.url, &file), log, || tick(&mut meter)).await;
            if ok.is_ok() { break }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        if let Err(why) = ok {
            let got = have(&file);
            let at = if got == 0 { String::new() } else { format!(" at {}", Bytes { done: got, total: p.size, rate: 0, eta: 0 }.words()) };
            return Err(format!("The download stopped{at} ({}); Try again continues it", if why.is_empty() { "no answer".to_string() } else { why }))
        }
    }
    say_bar(hub, tool, "running", "Checking the download", Some(1.)).await;
    let f = file.clone();
    if let Err(why) = tokio::task::spawn_blocking(move || verify(&f, p)).await.map_err(|e| e.to_string())? {
        let _ = std::fs::remove_file(&file);
        return Err(format!("{why} (the download was removed; Try again downloads it anew)"))
    }
    let lad = std::env::var_os("LOCALAPPDATA").filter(|d| !d.is_empty()).ok_or("LOCALAPPDATA is not set")?;
    let mut dest = install_dir(Path::new(&lad), p);
    // Git for Windows: never over a Git installed for all users; an elevated hub's install is an all-users one, into Program Files
    let all_users = inno(p) && elevated().await;
    if inno(p) {
        if let Some(d) = machine_git().await { if placed(p, &d).is_file() { git_pick_up(); } return Err(machine_git_note(&d)) }
        if all_users { if let Some(pf) = std::env::var_os("ProgramW6432").or_else(|| std::env::var_os("ProgramFiles")) { dest = Path::new(&pf).join("Git") } }
    }
    // this version installed for this user already (the installer then quits at once, silently): that one is used
    if let Some(dir) = registered(p).await.filter(|d| placed(p, d).is_file()) {
        let cmd = placed(p, &dir).to_string_lossy().into_owned();
        if inno(p) { git_pick_up(); } else { let d = hub.cfg.home.join("freecad"); let _ = std::fs::create_dir_all(&d); let _ = std::fs::write(d.join("command"), &cmd); }
        say(hub, tool, "running", &format!("{} {} is installed for this user already, in {}", p.name, p.version, dir.display())).await;
        return Ok(())
    }
    say(hub, tool, "running", &format!("Installing {} {} for this Windows user. This takes {}", p.name, p.version, if inno(p) { "about a minute" } else { "about two minutes" })).await;
    let out = std::fs::OpenOptions::new().append(true).create(true).open(log).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &file);
    // the whole line as is: NSIS reads `/D=` only unquoted, and the folder may hold spaces
    #[cfg(windows)] c.raw_arg(if all_users { elevated_line(p) } else { installer_line(p, &dest) });
    #[cfg(not(windows))] c.args(p.args).arg(format!("/D={}", dest.display()));
    c.stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::from(err)).kill_on_drop(false);
    crate::plat::proc::own_group_tokio(&mut c);
    let mut child = c.spawn().map_err(|e| format!("Could not start the {} installer: {e}", p.name))?;
    let status = match tokio::time::timeout(std::time::Duration::from_secs(30 * 60), child.wait()).await {
        Ok(r) => r.map_err(|e| e.to_string())?,
        Err(_) => return Err(format!("The {} installer did not finish in 30 minutes", p.name)),
    };
    if !status.success() { return Err(installer_failed(p, status.code())) }
    // the program it placed; the hub uses it from now on
    let cmd = placed(p, &dest);
    if !cmd.is_file() { return Err(format!("The {} installer finished, but {} is not there", p.name, cmd.display())) }
    let cmd = cmd.to_string_lossy().into_owned();
    if inno(p) { git_pick_up(); } else { let d = hub.cfg.home.join("freecad"); let _ = std::fs::create_dir_all(&d); let _ = std::fs::write(d.join("command"), &cmd); }
    let _ = std::fs::remove_file(&file);
    say(hub, tool, "running", &format!("Installed in {}", dest.display())).await;
    Ok(())
}
fn install_command(prog: &str, cli_path: Option<&std::ffi::OsStr>) -> tokio::process::Command {
    let program = std::env::var_os("BACKPLANE_TOOL_INSTALLER").filter(|s| !s.is_empty()).unwrap_or_else(|| prog.into());
    let mut command = crate::proc::tokio_cmd(crate::proc::Kind::Net, program);
    if let Some(path) = cli_path { command.env("PATH", path); }
    command
}
async fn run(hub: &Arc<Hub>, tool: &str, prog: &str, args: &[String], cli_path: Option<&std::ffi::OsStr>, log: &Path) -> Result<(), String> {
    let out = std::fs::File::create(log).map_err(|e| format!("could not write {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = install_command(prog, cli_path);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::from(err)).kill_on_drop(false);
    crate::plat::proc::own_group_tokio(&mut c);
    let mut child = c.spawn().map_err(|e| format!("could not start {prog}: {e}"))?;
    let mut said = String::new();
    let status = loop {
        let done = tokio::time::timeout(std::time::Duration::from_millis(400), child.wait()).await;
        let now = last_line(&std::fs::read_to_string(log).unwrap_or_default());
        if !now.is_empty() && now != said { said = now.clone(); say(hub, tool, "running", &now).await }
        if let Ok(r) = done { break r.map_err(|e| e.to_string())? }
    };
    if status.success() { Ok(()) } else { Err(if said.is_empty() { format!("the installer stopped ({status})") } else { said }) }
}

#[cfg(test)]
mod tests {
    /// What brings the thread's Install Git button back: the end of the install that runs, and whether it failed.
    #[tokio::test] async fn a_failed_install_is_told_to_who_waits_for_it() {
        let set = |s: &str| { super::STATE.lock().unwrap().insert("r168-tool".into(), (s.into(), String::new(), None)); super::MOVED.notify_waiters(); };
        assert!(!super::failed("r168-none").await, "nothing runs");
        for (end, want) in [("failed", true), ("done", false)] {
            set("running"); let w = tokio::spawn(super::failed("r168-tool"));
            tokio::time::sleep(std::time::Duration::from_millis(30)).await; set("running"); tokio::time::sleep(std::time::Duration::from_millis(30)).await; assert!(!w.is_finished());
            set(end); assert_eq!(tokio::time::timeout(std::time::Duration::from_secs(5), w).await.unwrap().unwrap(), want);
        }
    }
    use super::*;

    #[cfg(unix)] fn exe(p: &Path, body: &str) { crate::plat::tmp::exe(p, body) }
    #[test] fn powershell_installer_hides_window() {
        let (p, a) = command(&Plan::Ps(CLAUDE_PS)).unwrap();
        assert_eq!(p, "powershell");
        assert!(a.contains(&"-NonInteractive".to_string()) && a.windows(2).any(|w| w == ["-WindowStyle", "Hidden"]) && a.last().unwrap() == CLAUDE_PS);
    }
    #[cfg(unix)] fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("tools-{n}")) }
    #[cfg(unix)] fn tar_gz_fixture(serve: &Path, archive: &str, inner_name: &str, body: &str) -> (String, u64) {
        let pkg = serve.join(format!("pkg-{inner_name}"));
        std::fs::create_dir_all(&pkg).unwrap();
        exe(&pkg.join(inner_name), body);
        assert!(std::process::Command::new("tar").arg("-czf").arg(serve.join(archive)).arg("-C").arg(&pkg).arg(inner_name).status().unwrap().success());
        let sum = crate::files::kicad::install::sha256_file(&serve.join(archive)).unwrap();
        let size = std::fs::metadata(serve.join(archive)).unwrap().len();
        (sum, size)
    }
    #[cfg(unix)] fn serve_curl(r: &Path, serve: &Path) -> PathBuf {
        let bin = r.join("bin"); std::fs::create_dir_all(&bin).unwrap();
        exe(&bin.join("curl"), &format!("#!/bin/sh\nwhile [ $# -gt 1 ]; do [ \"$1\" = -o ] && out=$2; shift; done\nf={}/$(basename \"$1\")\n[ -f \"$f\" ] || exit 22\ncp \"$f\" \"$out\"\n", serve.display()));
        bin
    }
    /// The real Codex script against a stand-in `curl` serving both `codex` and `codex-code-mode-host` archives.
    #[cfg(unix)] fn codex_run(r: &Path, digest_ok: bool) -> (bool, String, PathBuf) { codex_run_with(r, digest_ok, 0) }
    /// `size_delta`: how far the pinned size is from the real one (applied to the second asset to test all-or-nothing staging).
    #[cfg(unix)] fn codex_run_with(r: &Path, digest_ok: bool, size_delta: u64) -> (bool, String, PathBuf) {
        let host_asset = "codex-code-mode-host-aarch64-apple-darwin.tar.gz";
        let codex_asset_name = "codex-aarch64-apple-darwin.tar.gz";
        let serve = r.join("serve"); std::fs::create_dir_all(&serve).unwrap();
        let (codex_sum, codex_size) = tar_gz_fixture(&serve, codex_asset_name, "codex-aarch64-apple-darwin", "#!/bin/sh\necho codex-cli 9.9.9\n");
        let (host_sum, host_size) = tar_gz_fixture(&serve, host_asset, "codex-code-mode-host-aarch64-apple-darwin", "#!/bin/sh\necho code-mode-host 9.9.9\n");
        let bad = "0".repeat(64);
        std::fs::write(serve.join("sentinel"), "x").unwrap();
        let bin = serve_curl(r, &serve);
        let dest = r.join("my tools/bin");
        let o = std::process::Command::new("sh")
            .arg("-c").arg(CODEX_SH).arg("sh")
            .arg(&dest).arg("rust-v9.9.9")
            .arg(codex_asset_name).arg("codex").arg("tar.gz").arg(&codex_sum).arg(codex_size.to_string())
            .arg(host_asset).arg("codex-code-mode-host").arg("tar.gz").arg(if digest_ok { &host_sum } else { &bad }).arg((host_size + size_delta).to_string())
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display())).output().unwrap();
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), dest)
    }
    #[cfg(unix)] #[test] fn the_codex_script_places_a_binary_whose_digest_matches_and_runs() {
        let r = tmp("ok"); let (ok, out, dest) = codex_run(&r, true);
        assert!(ok, "{out}");
        assert_eq!(out.lines().collect::<Vec<_>>(), [
            "Downloading codex-aarch64-apple-darwin.tar.gz",
            "Checking the checksum",
            "Downloading codex-code-mode-host-aarch64-apple-darwin.tar.gz",
            "Checking the checksum",
            &format!("Installed in {}/codex", dest.display()),
        ]);
        let v = std::process::Command::new(dest.join("codex")).arg("--version").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&v.stdout).trim(), "codex-cli 9.9.9", "codex runs");
        let hv = std::process::Command::new(dest.join("codex-code-mode-host")).arg("--version").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&hv.stdout).trim(), "code-mode-host 9.9.9", "codex-code-mode-host runs");
        let _ = std::fs::remove_dir_all(&r);
    }
    #[cfg(unix)] #[test] fn codex_script_installs_raw_windows_pair() {
        let r = tmp("raw");
        let serve = r.join("serve"); std::fs::create_dir_all(&serve).unwrap();
        let host_asset = "codex-code-mode-host-x86_64-pc-windows-msvc.exe";
        let codex_asset_name = "codex-x86_64-pc-windows-msvc.exe";
        std::fs::write(serve.join(codex_asset_name), b"MZcodex").unwrap();
        std::fs::write(serve.join(host_asset), b"MZhost").unwrap();
        let sha_of = |p: &Path| crate::files::kicad::install::sha256_file(p).unwrap();
        let (cs, cl) = (sha_of(&serve.join(codex_asset_name)), std::fs::metadata(serve.join(codex_asset_name)).unwrap().len());
        let (hs, hl) = (sha_of(&serve.join(host_asset)), std::fs::metadata(serve.join(host_asset)).unwrap().len());
        let bin = serve_curl(&r, &serve);
        let dest = r.join("win tools/bin");
        let o = std::process::Command::new("sh")
            .arg("-c").arg(CODEX_SH).arg("sh")
            .arg(&dest).arg("rust-v9.9.9")
            .arg(codex_asset_name).arg("codex.exe").arg("raw").arg(&cs).arg(cl.to_string())
            .arg(host_asset).arg("codex-code-mode-host.exe").arg("raw").arg(&hs).arg(hl.to_string())
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display())).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert_eq!(std::fs::read(dest.join("codex.exe")).unwrap(), b"MZcodex");
        assert_eq!(std::fs::read(dest.join("codex-code-mode-host.exe")).unwrap(), b"MZhost");
        let _ = std::fs::remove_dir_all(&r);
    }
    #[cfg(unix)] #[test] fn the_codex_script_places_nothing_when_the_digest_differs() {
        let r = tmp("bad"); let (ok, out, dest) = codex_run(&r, false);
        assert!(!ok && out.trim_end().ends_with("Codex checksum mismatch"), "{out}");
        assert!(!dest.join("codex").exists(), "nothing placed");
        assert!(!dest.join("codex-code-mode-host").exists(), "first asset also withheld on later mismatch");
        let _ = std::fs::remove_dir_all(&r);
    }
    #[cfg(unix)] #[test] fn the_codex_script_places_nothing_when_the_size_differs() {
        let r = tmp("size"); let (ok, out, dest) = codex_run_with(&r, true, 1);
        assert!(!ok && out.trim_end().ends_with("Codex size mismatch"), "{out}");
        assert!(!dest.join("codex").exists(), "nothing placed");
        assert!(!dest.join("codex-code-mode-host").exists(), "first asset also withheld on size mismatch");
        let _ = std::fs::remove_dir_all(&r);
    }
    /// The real FreeCAD script against a stand-in `curl`, release list and `sw_vers`: the asset it asked for (none is served, so it stops there).
    #[cfg(unix)] fn freecad_asset(r: &Path, bin: &Path, serve: &Path, sys: &str, macos: &str, names: &[&str]) -> Option<String> {
        let assets: Vec<Value> = names.iter().map(|n| json!({"name": n, "digest": format!("sha256:{}", "0".repeat(64))})).collect();
        std::fs::write(serve.join("latest"), json!({"tag_name": "9.9", "assets": assets}).to_string()).unwrap();
        std::fs::write(serve.join("macos"), format!("{macos}\n")).unwrap();
        let o = std::process::Command::new("sh").arg("-c").arg(FREECAD_SH).arg("sh").arg(sys).arg(r.join("freecad"))
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display())).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
        if err == format!("The latest FreeCAD release has no download for {sys}") { return None }
        Some(err.strip_prefix("Could not download ").unwrap_or_else(|| panic!("{err}")).to_string())
    }
    #[cfg(unix)] #[test] fn the_freecad_script_finds_the_build_for_this_system_in_old_and_new_release_names() {
        let r = tmp("freecad-names");
        let serve = r.join("serve"); std::fs::create_dir_all(&serve).unwrap();
        let bin = serve_curl(&r, &serve);
        // Write sw_vers once reading from a data file so parallel runs never hit ETXTBSY rewriting the stub.
        exe(&bin.join("sw_vers"), &format!("#!/bin/sh\ncat {}/macos\n", serve.display()));
        let old = ["FreeCAD_1.1.4-Linux-aarch64-py311.AppImage", "FreeCAD_1.1.4-Linux-x86_64-py311.AppImage",
            "FreeCAD_1.1.4-Linux-x86_64-py311.AppImage-SHA256.txt", "FreeCAD_1.1.4-Linux-x86_64-py311.AppImage.zsync",
            "FreeCAD_1.1.4-macOS-arm64-py311.dmg", "FreeCAD_1.1.4-macOS-arm64-py311.dmg-SHA256.txt", "FreeCAD_1.1.4-macOS-x86_64-py311.dmg"];
        let new = ["FreeCAD_26.3-Linux-aarch64.AppImage", "FreeCAD_26.3-Linux-x86_64.AppImage.zsync", "FreeCAD_26.3-Linux-x86_64.AppImage",
            "FreeCAD_26.3-macOS10-x86_64.dmg", "FreeCAD_26.3-macOS11-arm64.dmg", "FreeCAD_26.3-macOS15-arm64.dmg", "FreeCAD_26.3-Windows-x86_64.7z"];
        let pick = |sys: &str, macos: &str, names: &[&str]| freecad_asset(&r, &bin, &serve, sys, macos, names);
        for (sys, macos, a, b) in [("Linux-x86_64", "", old[1], new[2]), ("Linux-aarch64", "", old[0], new[0]), ("macOS-x86_64", "10.15", old[6], new[3]),
            ("macOS-x86_64", "13.6", old[6], new[3]), ("macOS-arm64", "14.7.1", old[4], new[4]), ("macOS-arm64", "15.0", old[4], new[5]), ("macOS-arm64", "26.1", old[4], new[5])] {
            assert_eq!(pick(sys, macos, &old).as_deref(), Some(a), "{sys} {macos}");
            assert_eq!(pick(sys, macos, &new).as_deref(), Some(b), "{sys} {macos}");
        }
        assert_eq!(pick("macOS-arm64", "14.7.1", &new[5..]), None, "a build for a later macOS only is not one for this Mac");
        // reverse order: newest compatible build still wins
        let rev = ["FreeCAD_26.3-macOS15-arm64.dmg", "FreeCAD_26.3-macOS11-arm64.dmg"];
        assert_eq!(pick("macOS-arm64", "14.7.1", &rev).as_deref(), Some(rev[1]));
        assert_eq!(pick("macOS-arm64", "15.0", &rev).as_deref(), Some(rev[0]));
        // plain build beats suffixed build at equal OS version, and stable beats -experimental even on a newer macOS target
        let exp = ["FreeCAD_26.3-Linux-x86_64-py312.AppImage", "FreeCAD_26.3-Linux-x86_64.AppImage",
            "FreeCAD_26.3-macOS15-arm64-experimental.dmg", "FreeCAD_26.3-macOS11-arm64.dmg"];
        assert_eq!(pick("Linux-x86_64", "", &exp).as_deref(), Some(exp[1]));
        assert_eq!(pick("macOS-arm64", "15.0", &exp).as_deref(), Some(exp[3]));
        let _ = std::fs::remove_dir_all(&r);
    }
    #[cfg(unix)] #[test] fn the_freecad_script_unpacks_a_linux_appimage_and_records_freecadcmd() {
        use sha2::{Digest, Sha256};
        let r = tmp("freecad-unpack");
        let serve = r.join("serve"); std::fs::create_dir_all(&serve).unwrap();
        let asset = "FreeCAD_26.3-Linux-x86_64.AppImage";
        let body = "#!/bin/sh\n[ \"$1\" = --appimage-extract ] || exit 2\nmkdir -p squashfs-root/usr/bin\nprintf '#!/bin/sh\\necho FreeCAD 26.3.0\\n' > squashfs-root/usr/bin/freecadcmd\nchmod +x squashfs-root/usr/bin/freecadcmd\n";
        std::fs::write(serve.join(asset), body).unwrap();
        let digest = hex::encode(Sha256::digest(body.as_bytes()));
        std::fs::write(serve.join("latest"), json!({"tag_name": "26.3", "assets": [{"name": asset, "digest": format!("sha256:{digest}")}]}).to_string()).unwrap();
        let bin = serve_curl(&r, &serve);
        let dest = r.join("freecad");
        let o = std::process::Command::new("sh").arg("-c").arg(FREECAD_SH).arg("sh").arg("Linux-x86_64").arg(&dest)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display())).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        let expected = dest.join("26.3/usr/bin/freecadcmd");
        assert_eq!(std::fs::read_to_string(dest.join("command")).unwrap().trim(), expected.to_string_lossy());
        let v = std::process::Command::new(&expected).arg("--version").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&v.stdout).trim(), "FreeCAD 26.3.0");
        let _ = std::fs::remove_dir_all(&r);
    }
    #[test] fn the_codex_pins_are_whole_and_the_notice_names_the_vendor_script() {
        assert_eq!(CODEX_PINS.len(), 6);
        for (os, arch, bundle) in CODEX_PINS {
            assert_eq!(codex_bundle(os, arch).unwrap(), *bundle);
            assert_eq!(codex_asset(os, arch).unwrap(), bundle.codex);
            let check = |(asset, name, kind, sha, size): CodexPin, prefix: &str, expected_name: &str| {
                assert!(asset.starts_with(prefix) && !asset.contains(['/', '\\']), "{asset}");
                assert_eq!(name, expected_name);
                assert!(kind == "tar.gz" || kind == "raw");
                assert!(sha.len() == 64 && sha.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)), "{asset}");
                assert!(size > 0);
            };
            check(bundle.codex, "codex-", codex_binary_name(os));
            check(bundle.code_mode_host, "codex-code-mode-host-", codex_code_mode_host_name(os));
        }
        assert!(CODEX_TAG.starts_with("rust-v"));
        let n = install_notice("claude", "linux"); assert!(n.contains("runs the vendor's own installer script from https://claude.ai/install.sh") && n.contains("not checked"), "{n}");
        assert!(install_notice("claude", "windows").contains("https://claude.ai/install.ps1"));
        assert!(install_notice("grok", "darwin").contains(GROK_SH) && install_notice("opencode", "linux").contains(OPENCODE_SH));
        assert!(install_notice("codex", "linux").contains(CODEX_TAG) && install_notice("codex", "linux").contains("sha256"));
    }
    #[test] fn every_agent_has_a_real_installer_on_every_system() {
        for (os, arch) in [("linux", "x64"), ("linux", "arm64"), ("darwin", "x64"), ("darwin", "arm64"), ("windows", "x64"), ("windows", "arm64")] {
            for a in ["claude", "codex", "agy", "grok", "muse", "opencode", "pi", "dsh", "omp"] {
                // no Node on the computer: none of them may need it
                let p = plan(a, os, arch, false, false).unwrap_or_else(|| panic!("{a} on {os} {arch}"));
                assert!(command(&p).is_some(), "{a} on {os} {arch} is a page, not an install");
                if os == "windows" {
                    assert!(!matches!(p, Plan::Sh(..)), "{a} on windows {arch} must not require sh/Git Bash: {p:?}");
                }
                assert!(!install_notice(a, os).ends_with("its vendor's own installer."), "{a} on {os} says where it comes from");
            }
        }
        let sh = |t: &str| match plan(t, "linux", "x64", false, false).unwrap() { Plan::Sh(s, a) => (s == VENDOR_SH, a), p => panic!("{p:?}") };
        assert_eq!(sh("muse"), (true, vec![MUSE_SH.to_string()]));
        assert_eq!(sh("omp"), (true, vec![OMP_SH.to_string(), "--binary".into()]));
        let win = |t: &str, arch: &str| command(&plan(t, "windows", arch, false, false).unwrap()).unwrap().1.pop().unwrap();
        assert!(win("muse", "x64").contains("https://dev.meta.ai/install.ps1") && win("omp", "x64").ends_with("-Binary"));
        assert!(win("opencode", "x64").ends_with(" 'x64-baseline'") && win("opencode", "arm64").ends_with(" 'arm64'"));
    }
    #[test] fn the_node_pins_are_whole_and_an_npm_agent_gets_the_one_for_its_system() {
        assert_eq!(NODE_PINS.len(), 6);
        for (os, arch, sys, ext, sha, size) in NODE_PINS {
            assert!(sha.len() == 64 && sha.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) && *size > 20_000_000, "{sys}");
            assert_eq!(*ext, if *os == "windows" { "zip" } else { "tar.gz" });
            for (cmd, pkg) in NPM_AGENTS {
                let (Plan::Sh(_, a) | Plan::PsScript(_, a)) = npm_plan_for(Path::new("/h/tools/bin"), cmd, pkg, os, arch).unwrap() else { panic!("{cmd} on {os}") };
                assert_eq!(a, ["/h/tools/bin", cmd, pkg, &format!("https://nodejs.org/dist/v{NODE_VERSION}/node-v{NODE_VERSION}-{sys}.{ext}"), sha, &size.to_string()]);
            }
        }
        assert!(npm_plan_for(Path::new("/h"), "pi", "p", "freebsd", "x64").is_none());
    }
    #[test] fn a_powershell_script_takes_its_arguments_as_plain_text() {
        assert_eq!(ps_call("param($a)", &["C:\\it's here".into(), "$env:X; exit".into()]), "& { param($a) } 'C:\\it''s here' '$env:X; exit'");
        assert_eq!(ps_call("param($a)", &["C:\\ann\u{2019}s tools".into()]), "& { param($a) } 'C:\\ann\u{2019}\u{2019}s tools'");
        // passed inside one command-line argument: a double quote in it would need escaping of its own
        for s in [NPM_PS, OPENCODE_PS, CODEX_PS] { assert!(!s.contains('"')) }
        #[cfg(windows)]
        {
            // Verify Windows PowerShell parses CODEX_PS with zero syntax errors.
            let check = format!(
                "$errs = $null; [void][System.Management.Automation.Language.Parser]::ParseInput(@'\n{}\n'@, [ref]$null, [ref]$errs); if ($errs.Count -gt 0) {{ $errs | ForEach-Object {{ [Console]::Error.WriteLine($_.Message) }}; exit 1 }}",
                CODEX_PS
            );
            let o = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &check])
                .output()
                .unwrap();
            assert!(o.status.success(), "CODEX_PS parse failed: {}", String::from_utf8_lossy(&o.stderr));
        }
    }
    #[cfg(windows)]
    #[test]
    fn codex_ps_installs_verifies_rolls_back_and_cleans_up() {
        use sha2::{Digest, Sha256};
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::os::windows::fs::OpenOptionsExt;

        let files: std::collections::HashMap<String, Vec<u8>> = [
            ("/rust-v9.9.9/codex-x86_64-pc-windows-msvc.exe".into(), b"MZ-new-codex-v2".to_vec()),
            ("/rust-v9.9.9/codex-code-mode-host-x86_64-pc-windows-msvc.exe".into(), b"MZ-new-host-v2".to_vec()),
        ]
        .into_iter()
        .collect();
        let codex_bytes = files["/rust-v9.9.9/codex-x86_64-pc-windows-msvc.exe"].clone();
        let host_bytes = files["/rust-v9.9.9/codex-code-mode-host-x86_64-pc-windows-msvc.exe"].clone();
        let codex_sha = hex::encode(Sha256::digest(&codex_bytes));
        let host_sha = hex::encode(Sha256::digest(&host_bytes));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop.clone();
        let srv = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_bg.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut sock, _)) => {
                        // On Windows (Winsock), accepted sockets inherit non-blocking mode from the listener.
                        if sock.set_nonblocking(false).is_err() { continue; }
                        let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                        let _ = sock.set_write_timeout(Some(std::time::Duration::from_secs(10)));
                        let mut req_buf = Vec::with_capacity(512);
                        let mut chunk = [0u8; 1024];
                        while !req_buf.windows(4).any(|w| w == b"\r\n\r\n") && req_buf.len() < 8192 {
                            match sock.read(&mut chunk) {
                                Ok(0) => break,
                                Ok(n) => req_buf.extend_from_slice(&chunk[..n]),
                                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                                Err(_) => break,
                            }
                        }
                        let req = String::from_utf8_lossy(&req_buf);
                        let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
                        if let Some(body) = files.get(path) {
                            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                            let _ = sock.write_all(hdr.as_bytes());
                            let _ = sock.write_all(body);
                        } else {
                            let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                        let _ = sock.flush();
                        let _ = sock.shutdown(std::net::Shutdown::Write);
                        let _ = sock.set_read_timeout(Some(std::time::Duration::from_millis(200)));
                        while matches!(sock.read(&mut chunk), Ok(n) if n > 0) {}
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(10)),
                    Err(_) => break,
                }
            }
        });

        // Test harness adapts only the base URL and curl --proto flag to hit the local loopback fixture server; CODEX_PS itself stays HTTPS-only.
        let test_script = CODEX_PS
            .replace("https://github.com/openai/codex/releases/download/", &format!("http://{addr}/"))
            .replace("--proto '=https' --tlsv1.2", "--proto '=http'");
        let run_ps = |dest: &Path, h_sha: &str, h_size: usize| {
            let args = vec![
                dest.to_string_lossy().into_owned(),
                "rust-v9.9.9".into(),
                "codex-x86_64-pc-windows-msvc.exe".into(), "codex.exe".into(), "raw".into(), codex_sha.clone(), codex_bytes.len().to_string(),
                "codex-code-mode-host-x86_64-pc-windows-msvc.exe".into(), "codex-code-mode-host.exe".into(), "raw".into(), h_sha.into(), h_size.to_string(),
            ];
            let call = ps_call(&test_script, &args);
            let o = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &call])
                .output()
                .unwrap();
            (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
        };

        let root = crate::plat::tmp::dir("codex-ps");
        // 1. Checksum mismatch places nothing
        let d_bad_sha = root.join("bad sha");
        let (ok, out) = run_ps(&d_bad_sha, &"0".repeat(64), host_bytes.len());
        assert!(!ok && out.contains("Codex checksum mismatch"), "{out}");
        assert!(!d_bad_sha.join("codex.exe").exists() && !d_bad_sha.join("codex-code-mode-host.exe").exists());

        // 2. Size mismatch places nothing
        let d_bad_size = root.join("bad size");
        let (ok, out) = run_ps(&d_bad_size, &host_sha, host_bytes.len() + 1);
        assert!(!ok && out.contains("Codex size mismatch"), "{out}");
        assert!(!d_bad_size.join("codex.exe").exists() && !d_bad_size.join("codex-code-mode-host.exe").exists());

        // 3. Fresh install into path with space and apostrophe succeeds and leaves no stage/old files
        let d_ok = root.join("it's my tools");
        let (ok, out) = run_ps(&d_ok, &host_sha, host_bytes.len());
        assert!(ok, "{out}");
        assert_eq!(std::fs::read(d_ok.join("codex.exe")).unwrap(), codex_bytes);
        assert_eq!(std::fs::read(d_ok.join("codex-code-mode-host.exe")).unwrap(), host_bytes);
        let leftovers: Vec<_> = std::fs::read_dir(&d_ok).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(leftovers.len(), 2, "no stage/backup leftovers: {leftovers:?}");

        // 4. Locked 2nd executable rolls back 1st executable to previous version and leaves no stage/backup files
        let d_lock = root.join("locked");
        std::fs::create_dir_all(&d_lock).unwrap();
        std::fs::write(d_lock.join("codex.exe"), b"MZ-old-codex-v1").unwrap();
        std::fs::write(d_lock.join("codex-code-mode-host.exe"), b"MZ-old-host-v1").unwrap();
        // Hold exclusive share_mode(0) lock on the 2nd executable so Move-Item fails on it after replacing codex.exe.
        let _lock = std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(d_lock.join("codex-code-mode-host.exe")).unwrap();
        let (ok, out) = run_ps(&d_lock, &host_sha, host_bytes.len());
        drop(_lock);
        assert!(!ok && out.contains("Close every running"), "{out}");
        assert_eq!(std::fs::read(d_lock.join("codex.exe")).unwrap(), b"MZ-old-codex-v1", "first binary rolled back");
        assert_eq!(std::fs::read(d_lock.join("codex-code-mode-host.exe")).unwrap(), b"MZ-old-host-v1", "second binary intact");
        let leftovers: Vec<_> = std::fs::read_dir(&d_lock).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(leftovers.len(), 2, "no stage/backup leftovers after rollback: {leftovers:?}");

        // 5. Failed restoration during rollback preserves the .codex-old backup and reports its recovery path,
        // even when $dest is non-canonical (e.g. contains 8.3 short names or "." segments) and differs from Get-ChildItem's FullName.
        let d_keep = root.join(".").join("rollback-keep");
        std::fs::create_dir_all(&d_keep).unwrap();
        std::fs::write(d_keep.join("codex.exe"), b"MZ-old-codex-v1").unwrap();
        std::fs::write(d_keep.join("codex-code-mode-host.exe"), b"MZ-old-host-v1").unwrap();
        // Hold exclusive lock on 2nd executable, AND simulate a failed rollback on 1st executable by making its Remove-Item throw in the test copy.
        let lock2 = std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(d_keep.join("codex-code-mode-host.exe")).unwrap();
        let rb_script = test_script.replace(
            "if (Test-Path -LiteralPath $p.target) { Remove-Item -LiteralPath $p.target -Force }",
            "if (Test-Path -LiteralPath $p.target) { throw 'target locked during rollback' }",
        );
        let rb_args = vec![
            d_keep.to_string_lossy().into_owned(),
            "rust-v9.9.9".into(),
            "codex-x86_64-pc-windows-msvc.exe".into(), "codex.exe".into(), "raw".into(), codex_sha.clone(), codex_bytes.len().to_string(),
            "codex-code-mode-host-x86_64-pc-windows-msvc.exe".into(), "codex-code-mode-host.exe".into(), "raw".into(), host_sha.clone(), host_bytes.len().to_string(),
        ];
        let rb_call = ps_call(&rb_script, &rb_args);
        let rb_out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &rb_call])
            .output()
            .unwrap();
        drop(lock2);
        let rb_text = format!("{}{}", String::from_utf8_lossy(&rb_out.stdout), String::from_utf8_lossy(&rb_out.stderr));
        assert!(!rb_out.status.success() && rb_text.contains("rollback incomplete; previous binary preserved at"), "{rb_text}");
        let kept_bak = std::fs::read_dir(&d_keep).unwrap().flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with(".codex-old.") && e.file_name().to_string_lossy().ends_with(".codex.exe"))
            .expect("backup preserved when rollback fails");
        assert_eq!(std::fs::read(kept_bak.path()).unwrap(), b"MZ-old-codex-v1");
        assert!(rb_text.contains(&kept_bak.path().to_string_lossy().into_owned()), "{rb_text}");

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = srv.join();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test] fn what_setup_installed_from_npm_is_updated_by_installing_it_again() {
        let tools = Path::new("/h/tools/bin"); let up = |id: &str, p: &str, os: &str| update_plan(id, Path::new(p), tools, os, "x64", false);
        for (id, cmd) in [("pi", "pi"), ("deepseek", "dsh")] {
            assert!(matches!(up(id, &format!("/h/tools/bin/{cmd}"), "linux"), Some(Plan::Sh(NPM_SH, a)) if a[1] == cmd), "{id}");
        }
        assert!(matches!(up("pi", "/usr/bin/pi", "linux"), Some(Plan::Run(_, a)) if a == ["update", "--self"]), "the person's own Pi updates itself");
        assert!(matches!(up("deepseek", "/usr/bin/dsh", "linux"), Some(Plan::Link(_))), "the person's own dsh is left to its page");
        assert!(matches!(up("opencode", "C:\\Users\\a\\.opencode\\bin\\opencode.exe", "windows"), Some(Plan::PsScript(OPENCODE_PS, _))));
        assert!(matches!(up("opencode", "/home/a/.opencode/bin/opencode", "linux"), Some(Plan::Run(..))));
    }
    /// The real npm script against a stand-in `curl` and a stand-in Node whose npm writes the program. `broken`: npm fails.
    #[cfg(unix)] fn npm_run(r: &Path, digest_ok: bool, says: &str, broken: bool) -> (bool, String) {
        let serve = r.join("serve"); let top = serve.join("pkg/node-v1"); std::fs::create_dir_all(top.join("bin")).unwrap();
        exe(&top.join("bin/node"), &format!("#!/bin/sh\ncase \"$1\" in\n*/npm-cli.js) {} while [ $# -gt 1 ]; do [ \"$1\" = --prefix ] && p=$2; shift; done; printf '#!/bin/sh\\necho {says} \"$@\"\\n' > \"$p/bin/pi\"; chmod 755 \"$p/bin/pi\";;\n*) exec sh \"$@\";;\nesac\n", if broken { "echo E404 >&2; exit 1;" } else { "" }));
        let gz = serve.join("node.tar.gz");
        assert!(std::process::Command::new("tar").arg("-czf").arg(&gz).arg("-C").arg(serve.join("pkg")).arg("node-v1").status().unwrap().success());
        let sum = crate::files::kicad::install::sha256_file(&gz).unwrap();
        let bin = serve_curl(r, &serve);
        let o = std::process::Command::new("sh").arg("-c").arg(NPM_SH).arg("sh").arg(r.join("it's my/tools/bin")).args(["pi", "@x/pi", "https://nodejs.org/node.tar.gz"])
            .arg(if digest_ok { sum } else { "0".repeat(64) }).arg(std::fs::metadata(&gz).unwrap().len().to_string())
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display())).output().unwrap();
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    }
    #[cfg(unix)] #[test] fn the_npm_script_installs_with_its_own_node_and_a_failure_keeps_what_was_there() {
        let r = tmp("npm"); let root = r.join("it's my/tools"); let pi = root.join("bin/pi");
        let runs = || { let o = std::process::Command::new(&pi).args(["--mode", "a b"]).output().unwrap(); String::from_utf8_lossy(&o.stdout).trim().to_string() };
        let left = || { let mut v: Vec<String> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(); v.sort(); v };
        let (ok, out) = npm_run(&r, false, "one", false);
        assert!(!ok && out.trim_end().ends_with("Node.js checksum mismatch") && !pi.exists(), "{out}"); assert_eq!(left(), ["bin"]);
        let (ok, out) = npm_run(&r, true, "one", false); assert!(ok, "{out}");
        assert_eq!(runs(), "one --mode a b"); assert_eq!(left(), ["bin", "pi"]);
        let (ok, out) = npm_run(&r, true, "two", true);
        assert!(!ok && out.trim_end().ends_with("npm could not install @x/pi"), "{out}"); assert_eq!((runs(), left()), ("one --mode a b".into(), vec!["bin".into(), "pi".into()]));
        let (ok, out) = npm_run(&r, true, "two", false); assert!(ok, "{out}"); assert_eq!((runs(), left()), ("two --mode a b".into(), vec!["bin".into(), "pi".into()]));
        let _ = std::fs::remove_dir_all(&r);
    }
    #[cfg(unix)] #[test] fn mac_git_dir_picks_homebrew_when_missing_or_after_usr_bin() {
        let r = tmp("mac-git-dir");
        let brew = r.join("homebrew/bin");
        let local = r.join("local/bin");
        let custom = r.join("custom/bin");
        for d in [&brew, &local, &custom] { std::fs::create_dir_all(d).unwrap(); }
        let cands = [brew.as_path(), local.as_path()];
        let finder = vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")];
        assert_eq!(mac_git_dir_in_dirs(&finder, &cands), None, "no git installed there yet");
        // Non-executable file is ignored
        std::fs::write(brew.join("git"), "").unwrap();
        assert_eq!(mac_git_dir_in_dirs(&finder, &cands), None, "non-executable git ignored");
        exe(&brew.join("git"), "#!/bin/sh\necho git version 2.49.0\n");
        assert_eq!(mac_git_dir_in_dirs(&finder, &cands), Some(brew.clone()), "Finder PATH picks up Homebrew git");
        assert_eq!(promote_mac_git_in(finder.clone(), &cands), vec![brew.clone(), PathBuf::from("/usr/bin"), PathBuf::from("/bin")]);
        // Homebrew behind /usr/bin is promoted immediately ahead of /usr/bin, preserving earlier user dirs
        let after_usr = vec![custom.clone(), PathBuf::from("/usr/bin"), brew.clone()];
        assert_eq!(promote_mac_git_in(after_usr, &cands), vec![custom.clone(), brew.clone(), PathBuf::from("/usr/bin")]);
        // Custom runnable git ahead of /usr/bin is preserved untouched
        exe(&custom.join("git"), "#!/bin/sh\necho git version 2.50.0\n");
        let custom_first = vec![custom.clone(), PathBuf::from("/usr/bin"), brew.clone()];
        assert_eq!(mac_git_dir_in_dirs(&custom_first, &cands), None, "user-selected git before /usr/bin wins");
        assert_eq!(promote_mac_git_in(custom_first.clone(), &cands), custom_first);
        let ahead = vec![brew.clone(), PathBuf::from("/usr/bin")];
        assert_eq!(mac_git_dir_in_dirs(&ahead, &cands), None, "already ahead of /usr/bin");
        let _ = std::fs::remove_dir_all(&r);
    }
    #[test] fn the_windows_launcher_of_an_npm_agent_starts_node_without_cmd_exe() {
        // what NPM_PS writes, in the form the hub reads
        assert!(NPM_PS.contains("'node.exe' + $q + ' ' + $q + $up + $js + $q + ' %*'") && NPM_PS.contains("$up = '%~dp0..\\' + $cmd + '\\'"));
        let r = crate::plat::tmp::dir("tools-npm-cmd"); let bin = r.join("bin"); let pkg = r.join("pi/node_modules/@x/pi/dist");
        std::fs::create_dir_all(&bin).unwrap(); std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(r.join("pi/node.exe"), "").unwrap(); std::fs::write(pkg.join("cli.js"), "").unwrap();
        let text = "@echo off\r\n\"%~dp0..\\pi\\node.exe\" \"%~dp0..\\pi\\node_modules\\@x\\pi\\dist\\cli.js\" %*\r\n";
        let (prog, args) = crate::agents::proc::cmd_target(text, &bin, &|| None).unwrap();
        assert!(prog.is_file() && prog.ends_with("pi/node.exe") && args.len() == 1 && args[0].ends_with("cli.js"), "{prog:?} {args:?}");
        let _ = std::fs::remove_dir_all(&r);
    }
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn codex_repair_installs_missing_code_mode_host_alongside_existing_codex() {
        let r = tmp("repair-run");
        let home = r.join("hub"); std::fs::create_dir_all(&home).unwrap();
        let hub = Hub::start(crate::hub::Cfg { home, version: "0.1.0-dev".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "darwin".into(), arch: "arm64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let serve = r.join("serve"); std::fs::create_dir_all(&serve).unwrap();
        let host_asset = "codex-code-mode-host-aarch64-apple-darwin.tar.gz";
        let codex_asset_name = "codex-aarch64-apple-darwin.tar.gz";
        let (host_sum, host_size) = tar_gz_fixture(&serve, host_asset, "codex-code-mode-host-aarch64-apple-darwin", "#!/bin/sh\necho code-mode-host 9.9.9\n");
        let (codex_sum, codex_size) = tar_gz_fixture(&serve, codex_asset_name, "codex-aarch64-apple-darwin", "#!/bin/sh\necho codex-cli 9.9.9\n");
        let bundle = CodexBundle {
            codex: (codex_asset_name, "codex", "tar.gz", Box::leak(codex_sum.into_boxed_str()), codex_size),
            code_mode_host: (host_asset, "codex-code-mode-host", "tar.gz", Box::leak(host_sum.into_boxed_str()), host_size),
        };
        let bin = serve_curl(&r, &serve);
        let path = std::ffi::OsString::from(format!("{}:/usr/bin:/bin", bin.display()));

        // Case A: existing codex matches tag version -> installs only missing codex-code-mode-host, leaves codex untouched
        let tools_a = r.join("tools-a"); std::fs::create_dir_all(&tools_a).unwrap();
        exe(&tools_a.join("codex"), "#!/bin/sh\n# existing-marker\necho codex-cli 9.9.9\n");
        assert!(repair_codex_in(&hub, &tools_a, "darwin", "rust-v9.9.9", bundle, Some(path.as_os_str())).await.unwrap());
        assert!(tools_a.join("codex-code-mode-host").is_file());
        assert!(std::fs::read_to_string(tools_a.join("codex")).unwrap().contains("existing-marker"), "matching codex was preserved");
        let hv = std::process::Command::new(tools_a.join("codex-code-mode-host")).arg("--version").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&hv.stdout).trim(), "code-mode-host 9.9.9");
        assert!(!repair_codex_in(&hub, &tools_a, "darwin", "rust-v9.9.9", bundle, Some(path.as_os_str())).await.unwrap(), "idempotent once repaired");

        // Case B: existing codex is older than tag -> installs both codex-code-mode-host and matching codex
        let tools_b = r.join("tools-b"); std::fs::create_dir_all(&tools_b).unwrap();
        exe(&tools_b.join("codex"), "#!/bin/sh\necho codex-cli 9.8.0\n");
        assert!(repair_codex_in(&hub, &tools_b, "darwin", "rust-v9.9.9", bundle, Some(path.as_os_str())).await.unwrap());
        let cv = std::process::Command::new(tools_b.join("codex")).arg("--version").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&cv.stdout).trim(), "codex-cli 9.9.9");
        assert!(tools_b.join("codex-code-mode-host").is_file());
        let _ = std::fs::remove_dir_all(&r);
    }
    #[test] fn a_download_is_used_only_when_its_size_digest_and_header_match_the_pin() {
        use sha2::{Digest, Sha256};
        let r = crate::plat::tmp::dir("tools-verify"); let f = r.join("i.exe");
        let body = b"MZ\x90\x00 a stand-in installer".to_vec();
        let sum: &'static str = Box::leak(hex::encode(Sha256::digest(&body)).into_boxed_str());
        let pin = WinInstaller { sha256: sum, size: body.len() as u64, ..FREECAD_WIN };
        std::fs::write(&f, &body).unwrap(); verify(&f, &pin).unwrap();
        std::fs::write(&f, &body[..body.len() - 1]).unwrap(); assert!(verify(&f, &pin).unwrap_err().contains("bytes where"), "a cut download");
        let mut other = body.clone(); other[5] ^= 1; std::fs::write(&f, &other).unwrap(); assert_eq!(verify(&f, &pin).unwrap_err(), "FreeCAD installer checksum mismatch");
        let mut nz = body.clone(); nz[0] = b'X'; let nsum: &'static str = Box::leak(hex::encode(Sha256::digest(&nz)).into_boxed_str());
        std::fs::write(&f, &nz).unwrap(); assert_eq!(verify(&f, &WinInstaller { sha256: nsum, ..pin }).unwrap_err(), "The FreeCAD installer is not a Windows program");
        let _ = std::fs::remove_dir_all(&r);
    }
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn codex_update_falls_back_to_managed_bundle_on_unknown_install_method() {
        let r = tmp("codex-fallback");
        let home = r.join("hub"); std::fs::create_dir_all(&home).unwrap();
        let hub = Hub::start(crate::hub::Cfg { home: home.clone(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "darwin".into(), arch: "arm64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let serve = r.join("serve"); std::fs::create_dir_all(&serve).unwrap();
        let codex_asset_name = "codex-aarch64-apple-darwin.tar.gz";
        let host_asset = "codex-code-mode-host-aarch64-apple-darwin.tar.gz";
        let (codex_sum, codex_size) = tar_gz_fixture(&serve, codex_asset_name, "codex-aarch64-apple-darwin", "#!/bin/sh\necho codex-cli 0.170.0\n");
        let (host_sum, host_size) = tar_gz_fixture(&serve, host_asset, "codex-code-mode-host-aarch64-apple-darwin", "#!/bin/sh\necho code-mode-host 0.170.0\n");
        let codex_sum: &'static str = Box::leak(codex_sum.into_boxed_str());
        let host_sum: &'static str = Box::leak(host_sum.into_boxed_str());
        let bin = serve_curl(&r, &serve);
        let fb_path = std::ffi::OsString::from(format!("{}:/usr/bin:/bin", bin.display()));

        let tools_ok = r.join("tools-ok");
        let fb_plan = codex_plan_for(&tools_ok, "darwin", "rust-v0.170.0", &[
            (codex_asset_name, "codex", "tar.gz", codex_sum, codex_size),
            (host_asset, "codex-code-mode-host", "tar.gz", host_sum, host_size),
        ]);
        let (fb_prog, fb_args) = command(&fb_plan).unwrap();

        // External codex fails with "Could not detect the Codex installation method" -> falls back to managed install
        let fake_ext = r.join("ext-codex");
        exe(&fake_ext, "#!/bin/sh\necho 'Error: Could not detect the Codex installation method. Please update manually: https://developers.openai.com/codex/cli/' >&2\nexit 1\n");
        let log1 = home.join("update-codex-1.log");
        run_with_codex_fallback(
            &hub,
            "update:codex",
            fake_ext.to_str().unwrap(),
            &["update".into()],
            None,
            Some((fb_prog.clone(), fb_args.clone(), Some(fb_path.clone()))),
            &log1,
        ).await.unwrap();
        assert!(tools_ok.join("codex").is_file(), "fallback installed managed codex");
        assert!(tools_ok.join("codex-code-mode-host").is_file(), "fallback installed managed codex-code-mode-host");

        // Unrelated update error does NOT trigger fallback
        let tools_no = r.join("tools-no");
        let fb_plan_no = codex_plan_for(&tools_no, "darwin", "rust-v0.170.0", &[
            (codex_asset_name, "codex", "tar.gz", codex_sum, codex_size),
            (host_asset, "codex-code-mode-host", "tar.gz", host_sum, host_size),
        ]);
        let (fb_prog_no, fb_args_no) = command(&fb_plan_no).unwrap();
        let fake_net = r.join("ext-codex-net");
        exe(&fake_net, "#!/bin/sh\necho 'Error: network unreachable' >&2\nexit 1\n");
        let log2 = home.join("update-codex-2.log");
        let err = run_with_codex_fallback(
            &hub,
            "update:codex",
            fake_net.to_str().unwrap(),
            &["update".into()],
            None,
            Some((fb_prog_no, fb_args_no, Some(fb_path))),
            &log2,
        ).await.unwrap_err();
        assert!(err.contains("network unreachable"), "{err}");
        assert!(!tools_no.join("codex").exists(), "unrelated failure must not silently install managed codex");
        let _ = std::fs::remove_dir_all(&r);
    }
    #[test] fn windows_tools_and_download_dirs_honor_prefix_and_builds() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| {
            pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string()).filter(|v| !v.is_empty())
        };
        let home = Path::new("/h/hub");
        let default_win = env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local")]);
        let with_pfx = env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local"), ("BACKPLANE_PREFIX", r"D:\Backplane")]);
        assert_eq!(download_dir_in(true, &default_win, None, home), PathBuf::from(r"C:\Users\Ann\AppData\Local\Backplane").join("downloads"));
        assert_eq!(download_dir_in(true, &default_win, Some(r"E:\BP"), home), PathBuf::from(r"E:\BP").join("downloads"));
        assert_eq!(download_dir_in(true, &with_pfx, Some(r"E:\BP"), home), PathBuf::from(r"D:\Backplane").join("downloads"));
        assert_eq!(download_dir_in(false, &with_pfx, Some(r"E:\BP"), home), home.join("downloads"));

        assert_eq!(tools_dir_in(true, &default_win, None, "/home/ann"), PathBuf::from(r"C:\Users\Ann\AppData\Local\Backplane").join("tools").join("bin"));
        assert_eq!(tools_dir_in(true, &default_win, Some(r"E:\BP"), "/home/ann"), PathBuf::from(r"E:\BP").join("tools").join("bin"));
        assert_eq!(tools_dir_in(true, &with_pfx, Some(r"E:\BP"), "/home/ann"), PathBuf::from(r"D:\Backplane").join("tools").join("bin"));
        assert_eq!(tools_dir_in(false, &with_pfx, None, "/home/ann"), PathBuf::from("/home/ann/.local/share/backplane/tools/bin"));
        assert_eq!(tools_dir_in(false, &env(&[("XDG_DATA_HOME", "/xdg/data")]), None, "/home/ann"), PathBuf::from("/xdg/data/backplane/tools/bin"));
    }
}
