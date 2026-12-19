//! Agent processes: where the CLI is found (stand-in folder only in test mode), spawn in a process group of its
//! own, bounded stdin/stdout queues, a waiter that always reaps, group kill. No process is left behind:
//! the child gets SIGKILL when the hub dies (PDEATHSIG) and when its handle drops.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

pub const LINE_CAP: usize = 32 << 20;   // one stream-json line, at most
pub const IN_QUEUE: usize = 256;         // lines waiting for a process's stdin
pub const OUT_QUEUE: usize = 1024;       // lines read and not yet handled: the pipe backs up behind it
pub const STDERR_TAIL: usize = 2048;

/// Where agent CLIs may come from. `BACKPLANE_AGENTS=<dir>` is test mode: only `<dir>/<cli>` runs, a missing
/// or non-executable file fails the turn ("<dir> has no runnable <cli>", as the JS hub's stand-in block does), and a hub
/// on a copy of a real log (`BACKPLANE_COPY=1`) without a stand-in folder runs no agent at all.
#[derive(Clone, Debug)]
pub struct Cli { dir: Option<PathBuf>, copy: bool }

impl Cli {
    pub fn from_env() -> Cli {
        Cli { dir: std::env::var("BACKPLANE_AGENTS").ok().filter(|d| !d.is_empty()).map(PathBuf::from), copy: std::env::var("BACKPLANE_COPY").map_or(false, |v| v == "1") }
    }
    pub fn standin(dir: &Path) -> Cli { Cli { dir: Some(dir.to_path_buf()), copy: false } }
    pub fn test_mode(&self) -> bool { self.dir.is_some() }
    pub fn dir(&self) -> Option<&Path> { self.dir.as_deref() }

    pub fn resolve(&self, cli: &str) -> Result<PathBuf, String> {
        if cli.is_empty() || cli.contains('/') { return Err(format!("not an agent: {cli}")) }
        match &self.dir {
            Some(d) => {
                let p = find_in(&[d.clone()], cli, cfg!(windows)).unwrap_or_else(|| d.join(cli)); // Windows: `<cli>.exe` or `<cli>.cmd` as well
                let (cd, cp) = (crate::plat::fs::canonicalize(d).map_err(|_| format!("{} has no runnable {cli}", d.display()))?, crate::plat::fs::canonicalize(&p).map_err(|_| format!("{} has no runnable {cli}", d.display()))?);
                let exec = std::fs::metadata(&cp).map(|m| { use crate::plat::fs::PermissionsExt; m.is_file() && m.permissions().mode() & 0o111 != 0 }).unwrap_or(false);
                if exec && cp.starts_with(&cd) { Ok(cp) } else { Err(format!("{} has no runnable {cli}", d.display())) }
            }
            None if self.copy => Err(format!("a copy of a log runs agents only as stand-ins: {cli} refused")),
            None => {
                let tools = crate::settings::tools_install::tools_dir();
                resolve_in_with_managed(
                    search_dirs(),
                    cli,
                    cfg!(windows),
                    Some(tools.as_path()),
                    &windows_store_codex_dirs,
                    &|p| probe_cli_version(p, search_dirs(), cfg!(windows)),
                )
                .ok_or_else(|| format!("{cli} is not installed (looked in the hub's PATH, the login shell's and the usual install directories)"))
            }
        }
    }
    /// The PATH a probe of an agent CLI runs with (`--version`, its model list), the one a turn gets: the merged search directories, or in test mode the
    /// stand-in folder before the hub's own PATH. A CLI that is a launcher script (pi's `#!/bin/sh` that execs a `#!/usr/bin/env node` one) needs it to find
    /// its interpreter; with the hub's bare PATH (a desktop launcher's or a service's) `pi --version` failed and pi was shown as not installed.
    pub fn child_path(&self) -> Option<std::ffi::OsString> {
        match &self.dir {
            Some(d) => std::env::join_paths(std::iter::once(d.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()))).ok(),
            None if self.copy => None,
            None => {
                let extra = if cfg!(windows) { windows_store_codex_dirs() } else { vec![] };
                let front = codex_managed_front();
                if front.is_none() && extra.is_empty() {
                    std::env::join_paths(search_dirs()).ok()
                } else {
                    std::env::join_paths(effective_dirs_with_front(front, search_dirs(), extra)).ok()
                }
            }
        }
    }
    /// The CLI's identity for a process-reuse key: its resolved path and its file's mtime and size. A CLI updated while the hub runs (npm
    /// update, `claude update`) then starts again at the next turn, instead of a long-lived process of the old binary being reused for as
    /// long as the hub runs. Empty when the CLI cannot be resolved (the spawn fails later and says so).
    pub fn cli_stamp(&self, cli: &str) -> String {
        match self.resolve(cli) { Ok(p) => path_stamp(&p), Err(_) => String::new() }
    }
}
/// A file's identity as a key fragment: its path, and its mtime (seconds) and size when it can be read. A missing file's metadata stamps
/// only its path; the caller fails with a word of its own soon after.
pub fn path_stamp(p: &Path) -> String {
    match std::fs::metadata(p) {
        Ok(m) => {
            let mt = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
            format!("{}|{}|{}", p.display(), mt, m.len())
        }
        Err(_) => p.display().to_string(),
    }
}
/// The first of `dirs` that has `cli` as a file (a symlink to one counts), as named there (not canonicalized: a launcher script finds its own install from `$0`).
/// Windows: also `cli.exe` and npm's `cli.cmd`.
pub fn find_in(dirs: &[PathBuf], cli: &str, windows: bool) -> Option<PathBuf> {
    let names: Vec<String> = if windows { vec![cli.into(), format!("{cli}.exe"), format!("{cli}.cmd")] } else { vec![cli.into()] };
    dirs.iter().flat_map(|d| names.iter().map(move |n| d.join(n))).find(|c| c.is_file())
}

// ---- where the provider CLIs are: a hub started from a launcher or a service has a PATH without the login shell's additions (nvm, volta, ~/.local/bin...) ----
/// Each agent's own installer folder under the home (Unix and Windows alike).
pub const AGENT_DIRS: [&str; 9] = [".claude/local", ".local/bin", ".grok/bin", ".opencode/bin", ".pi/agent/bin", ".gemini/antigravity-cli/bin", ".agy/bin", ".omp/bin", ".muse/bin"];
/// CliPath.merge: each directory once, the first of each, in order, none empty.
pub fn merge_dirs(parts: &[Vec<PathBuf>]) -> Vec<PathBuf> { let mut out: Vec<PathBuf> = vec![]; for d in parts.iter().flatten() { if !d.as_os_str().is_empty() && !out.contains(d) { out.push(d.clone()) } } out }
fn semver_key(s: &str) -> (u64, u64, u64) { let mut p = s.trim_start_matches('v').split('.').map(|x| x.parse::<u64>().unwrap_or(0)); (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0)) }
const OPENAI_CODEX_STORE_FAMILY: &str = "OpenAI.Codex_2p2nqsd0c76g0";

/// Resources folder inside an installed Microsoft Store `OpenAI.Codex` package where `codex.exe` and `codex-code-mode-host.exe` live.
pub fn store_codex_resources_dir(package_root: &Path) -> PathBuf {
    package_root.join("app").join("resources")
}

#[cfg(windows)]
fn windows_store_package_roots(family: &str) -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
    use windows_sys::Win32::Storage::Packaging::Appx::{
        FindPackagesByPackageFamily, GetPackagePathByFullName, PACKAGE_FILTER_HEAD,
    };

    // Query AppModel package registration via user-mode kernel32 APIs so standard accounts never need WindowsApps directory listing or elevation.
    let fam_w: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
    let (mut count, mut buf_len) = (0u32, 0u32);
    let rc = unsafe {
        FindPackagesByPackageFamily(
            fam_w.as_ptr(),
            PACKAGE_FILTER_HEAD,
            &mut count,
            std::ptr::null_mut(),
            &mut buf_len,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_INSUFFICIENT_BUFFER || count == 0 || buf_len == 0 {
        return vec![];
    }
    let mut names: Vec<windows_sys::core::PWSTR> = vec![std::ptr::null_mut(); count as usize];
    let mut buf: Vec<u16> = vec![0u16; buf_len as usize];
    let rc = unsafe {
        FindPackagesByPackageFamily(
            fam_w.as_ptr(),
            PACKAGE_FILTER_HEAD,
            &mut count,
            names.as_mut_ptr(),
            &mut buf_len,
            buf.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS || count == 0 {
        return vec![];
    }
    let n = (count as usize).min(names.len());
    let mut roots = Vec::new();
    for &ptr in &names[..n] {
        if ptr.is_null() { continue }
        let mut path_len = 0u32;
        let rc = unsafe { GetPackagePathByFullName(ptr as *const u16, &mut path_len, std::ptr::null_mut()) };
        if rc != ERROR_INSUFFICIENT_BUFFER || path_len == 0 { continue }
        let mut path_buf = vec![0u16; path_len as usize];
        let rc = unsafe { GetPackagePathByFullName(ptr as *const u16, &mut path_len, path_buf.as_mut_ptr()) };
        if rc == ERROR_SUCCESS {
            let valid = &path_buf[..(path_len as usize).min(path_buf.len())];
            let end = valid.iter().position(|&c| c == 0).unwrap_or(valid.len());
            if end > 0 {
                roots.push(PathBuf::from(std::ffi::OsString::from_wide(&valid[..end])));
            }
        }
    }
    roots
}

#[cfg(not(windows))]
fn windows_store_package_roots(_: &str) -> Vec<PathBuf> { vec![] }

/// Existing `app/resources` directories of installed Microsoft Store `OpenAI.Codex` (ChatGPT/Codex Desktop) packages.
pub fn windows_store_codex_dirs() -> Vec<PathBuf> {
    windows_store_package_roots(OPENAI_CODEX_STORE_FAMILY)
        .into_iter()
        .map(|root| store_codex_resources_dir(&root))
        .filter(|d| d.is_dir())
        .collect()
}

static CLI_VERSION_CACHE: std::sync::Mutex<Option<std::collections::HashMap<String, Vec<u64>>>> = std::sync::Mutex::new(None);

fn probe_cli_version(p: &Path, base: &[PathBuf], windows: bool) -> Option<Vec<u64>> {
    let stamp = path_stamp(p);
    if let Ok(g) = CLI_VERSION_CACHE.lock() {
        if let Some(hit) = g.as_ref().and_then(|m| m.get(&stamp)) {
            return Some(hit.clone());
        }
    }
    let ver = run_cli_version(p, base, windows)?;
    if let Ok(mut g) = CLI_VERSION_CACHE.lock() {
        let map = g.get_or_insert_with(std::collections::HashMap::new);
        if map.len() >= 64 { map.clear(); }
        map.insert(stamp, ver.clone());
    }
    Some(ver)
}

fn run_cli_version(p: &Path, base: &[PathBuf], windows: bool) -> Option<Vec<u64>> {
    use std::io::Read;
    let args = vec!["--version".to_string()];
    let (prog, pre) = plan_for(p, &args, windows, &|| find_in(base, "node", true), false).ok()?;
    let mut c = crate::proc::std_cmd(crate::proc::Kind::Agent, &prog);
    c.args(&pre).args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Ok(joined) = std::env::join_paths(base) { c.env("PATH", joined); }
    crate::plat::proc::own_group(&mut c);
    let mut child = {
        let mut tries = 0;
        loop {
            match c.spawn() {
                Err(e) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY) && tries < 10 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Ok(ch) => break ch,
                Err(_) => return None,
            }
        }
    };
    let so = child.stdout.take();
    let se = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
    std::thread::spawn(move || {
        let se_handle = std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut r) = se { let _ = r.take(4096).read_to_string(&mut s); }
            s
        });
        let mut out = String::new();
        if let Some(mut r) = so { let _ = r.take(4096).read_to_string(&mut out); }
        let err = se_handle.join().unwrap_or_default();
        let _ = tx.send((out, err));
    });
    match rx.recv_timeout(std::time::Duration::from_secs(5)).ok() {
        Some((out, err)) => {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            let st = loop {
                match child.try_wait() {
                    Ok(Some(s)) => break Some(s),
                    Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(10)),
                    _ => {
                        crate::plat::proc::kill_group(child.id(), crate::plat::proc::KILL);
                        let _ = child.kill();
                        break child.wait().ok();
                    }
                }
            };
            if st.is_some_and(|s| s.success()) {
                let text = if out.trim().is_empty() { err } else { out };
                crate::settings::agent_versions::parse(&text)
            } else {
                None
            }
        }
        None => {
            crate::plat::proc::kill_group(child.id(), crate::plat::proc::KILL);
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// Decides between an external `codex` found on PATH/usual_dirs (`ext`) and Backplane's managed `codex`
/// in `tools_dir` (`managed`). Managed wins when it is newer, when `ext` has no readable version, or on
/// equal versions when `ext` is a known non-self-updatable bundle (Codex Desktop / Store on Windows).
/// When `ext` is strictly newer, `ext` wins so users who intentionally installed/updated a newer external
/// CLI keep using it.
fn pick_codex_binary(
    ext: PathBuf,
    managed: PathBuf,
    windows: bool,
    version_of: &dyn Fn(&Path) -> Option<Vec<u64>>,
) -> PathBuf {
    match (version_of(&managed), version_of(&ext)) {
        (Some(mv), Some(ev)) => match crate::settings::agent_versions::cmp(&mv, &ev) {
            std::cmp::Ordering::Greater => managed,
            std::cmp::Ordering::Less => ext,
            std::cmp::Ordering::Equal => {
                if crate::settings::tools_install::is_unupdatable_codex_path(&ext, windows) {
                    managed
                } else {
                    ext
                }
            }
        },
        (Some(_), None) => managed,
        (None, Some(_)) | (None, None) => ext,
    }
}

fn resolve_in_with_managed(
    base: &[PathBuf],
    cli: &str,
    windows: bool,
    tools: Option<&Path>,
    store_codex: &dyn Fn() -> Vec<PathBuf>,
    version_of: &dyn Fn(&Path) -> Option<Vec<u64>>,
) -> Option<PathBuf> {
    let ext = find_in(base, cli, windows);
    if cli == "codex" {
        if let Some(tools_dir) = tools {
            if let Some(managed) = find_in(&[tools_dir.to_path_buf()], cli, windows) {
                return Some(match ext {
                    None => managed,
                    Some(e) if crate::settings::tools_install::path_in_dir(&e, tools_dir, windows) => e,
                    Some(e) => pick_codex_binary(e, managed, windows, version_of),
                });
            }
        }
    }
    ext.or_else(|| (windows && cli == "codex").then(|| find_in(&store_codex(), cli, true)).flatten())
}

#[cfg(test)]
fn resolve_in(base: &[PathBuf], cli: &str, windows: bool, store_codex: &dyn Fn() -> Vec<PathBuf>) -> Option<PathBuf> {
    resolve_in_with_managed(base, cli, windows, None, store_codex, &|_| None)
}

fn codex_managed_front() -> Option<PathBuf> {
    let tools = crate::settings::tools_install::tools_dir();
    let resolved = resolve_in_with_managed(
        search_dirs(),
        "codex",
        cfg!(windows),
        Some(tools.as_path()),
        &windows_store_codex_dirs,
        &|p| probe_cli_version(p, search_dirs(), cfg!(windows)),
    )?;
    crate::settings::tools_install::path_in_dir(&resolved, &tools, cfg!(windows)).then_some(tools)
}

#[cfg(test)]
fn effective_dirs(base: &[PathBuf], extra: Vec<PathBuf>) -> Vec<PathBuf> {
    effective_dirs_with_front(None, base, extra)
}

fn effective_dirs_with_front(front: Option<PathBuf>, base: &[PathBuf], extra: Vec<PathBuf>) -> Vec<PathBuf> {
    match (front, extra.is_empty()) {
        (None, true) => base.to_vec(),
        (None, false) => merge_dirs(&[base.to_vec(), extra]),
        (Some(f), true) => merge_dirs(&[vec![f], base.to_vec()]),
        (Some(f), false) => merge_dirs(&[vec![f], base.to_vec(), extra]),
    }
}

/// CliPath.usual: the usual install directories that exist, for this platform (see [`usual_dirs_for`]).
pub fn usual_dirs(home: &Path) -> Vec<PathBuf> { usual_dirs_for(home, cfg!(windows), cfg!(target_os = "macos"), &|k| std::env::var_os(k).filter(|v| !v.is_empty())) }
/// Each node version folder under `root` (`v24.13.1`, `24.13.1`...), newest first, joined with `tail`.
fn node_versions(root: &Path, tail: &str) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root) else { return vec![] };
    let mut vs: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect(); vs.sort_by(|a, b| semver_key(b).cmp(&semver_key(a)));
    vs.into_iter().map(|n| root.join(n).join(tail)).collect()
}
/// Where agent CLIs and the node they run on are installed when no PATH says so: a hub started by a desktop launcher, a service or macOS's
/// Finder has a PATH without the login shell's additions, and an installer that only edits `~/.zshrc` (grok's, opencode's) is not in the login
/// shell's either when the shell reads no rc file. In order: node version managers (nvm, fnm; newest version first), JS tool folders (volta, bun,
/// deno, pnpm, yarn, npm's global prefix), version-manager shims (asdf, mise, nodenv), each agent's own installer folder (claude, grok, opencode,
/// pi and the node pi installs, antigravity), then the system's package folders. Windows has its own: npm's `%APPDATA%\npm`, nvm-windows'
/// `%NVM_SYMLINK%`, Program Files' node, scoop, winget, and the same per-user agent folders under `%USERPROFILE%`. Only those that exist.
/// `env` reads an environment variable (empty is unset).
pub fn usual_dirs_for(home: &Path, windows: bool, mac: bool, env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let h = |d: &str| home.join(d);
    let var = |k: &str| env(k).map(PathBuf::from);
    let agents = AGENT_DIRS;
    let mut v: Vec<PathBuf> = vec![];
    if windows {
        let appdata = var("APPDATA").unwrap_or_else(|| h("AppData/Roaming")); let local = var("LOCALAPPDATA").unwrap_or_else(|| h("AppData/Local"));
        if let Some(s) = var("NVM_SYMLINK") { v.push(s) }
        v.extend(node_versions(&var("NVM_HOME").unwrap_or_else(|| appdata.join("nvm")), ""));
        v.push(appdata.join("npm"));
        v.extend(node_versions(&var("FNM_DIR").unwrap_or_else(|| appdata.join("fnm")).join("node-versions"), "installation"));
        for d in [local.join("Volta/bin"), local.join("agy/bin"), h(".bun/bin"), h(".deno/bin"), local.join("pnpm"), local.join("Yarn/bin")] { v.push(d) }
        for d in agents { v.push(h(d)) }
        for d in [h("scoop/shims"), local.join("Microsoft/WinGet/Links"), h(".cargo/bin")] { v.push(d) }
        for k in ["ProgramFiles", "ProgramW6432"] { if let Some(p) = var(k) { v.push(p.join("nodejs")); v.push(p.join("Volta")) } }
        return v.into_iter().filter(|d| d.is_dir()).collect();
    }
    let data = var("XDG_DATA_HOME").unwrap_or_else(|| h(".local/share"));
    v.extend(node_versions(&var("NVM_DIR").unwrap_or_else(|| h(".nvm")).join("versions/node"), "bin"));
    let fnm = var("FNM_DIR").into_iter().chain([data.join("fnm"), h(".fnm")]).chain(mac.then(|| h("Library/Application Support/fnm")));
    for f in fnm { v.extend(node_versions(&f.join("node-versions"), "installation/bin")) }
    for d in [h(".volta/bin"), h(".bun/bin"), h(".deno/bin"), var("PNPM_HOME").unwrap_or_else(|| if mac { h("Library/pnpm") } else { data.join("pnpm") }), h(".yarn/bin"), h(".config/yarn/global/node_modules/.bin"), h(".npm-global/bin"), h(".npm/bin")] { v.push(d) }
    for d in [h(".asdf/shims"), data.join("mise/shims"), h(".nodenv/shims")] { v.push(d) }
    for d in agents { v.push(h(d)) }
    v.push(data.join("pi-node/current/bin")); // the node pi's installer puts there without adding it to any profile
    v.push(h(".cargo/bin"));
    for d in ["/opt/homebrew/bin", "/home/linuxbrew/.linuxbrew/bin", "/usr/local/bin", "/opt/local/bin", "/snap/bin"] { v.push(PathBuf::from(d)) }
    v.into_iter().filter(|d| d.is_dir()).collect()
}
/// The login shell's PATH ($SHELL, five seconds at most for each way of asking), as directories; empty when it cannot be read.
fn login_dirs() -> Vec<PathBuf> { login_dirs_with(None) }
const MARK: &str = "__BP_PATH__"; const MARK_END: &str = "__BP_END__";
/// The PATH between the marks a probe shell printed, past whatever its rc files printed before or after it.
pub fn marked_path(out: &str) -> Option<&str> { let a = out.rfind(MARK)? + MARK.len(); let b = out[a..].find(MARK_END)? + a; Some(&out[a..b]).filter(|p| !p.trim().is_empty()) }
/// The login shell's PATH; `home`: run it with that HOME (the person's real one in side-by-side mode, where the hub's own is a fake).
/// Asked of an interactive login shell (`-ilc`) first, as an editor reads it: zsh reads `~/.zshrc` and bash `~/.bashrc` only when interactive, and that is
/// where installers put their folders (grok's `~/.grok/bin`, opencode's `~/.opencode/bin`, nvm). It runs in a session of its own (no terminal to take) with
/// nothing on stdin, and its PATH is read between marks, so a greeting an rc file prints is not taken for it. A shell that cannot (an rc that fails or hangs)
/// is asked again as a plain login shell (`-lc`).
pub fn login_dirs_with(home: Option<&Path>) -> Vec<PathBuf> {
    if !probes_login_shell(cfg!(windows)) { return vec![] }
    let sh = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
    shell_path_dirs(&sh, home, 5)
}
/// login_dirs_with, of the shell `sh`, each try given `secs`.
pub fn shell_path_dirs(sh: &str, home: Option<&Path>, secs: u64) -> Vec<PathBuf> {
    let script = format!("printf '\\n{MARK}%s{MARK_END}\\n' \"$PATH\"");
    for flags in ["-ilc", "-lc"] {
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, sh); c.args([flags, &script]).stdin(Stdio::null()).stderr(Stdio::null()); if let Some(h) = home { c.env("HOME", h); }
        crate::plat::proc::own_group(&mut c);
        let Ok(mut child) = c.stdout(Stdio::piped()).spawn() else { return vec![] };
        // read until the end mark, not to the end of output: something an rc file started in the background may hold stdout open
        let (tx, rx) = std::sync::mpsc::channel::<Option<String>>(); let so = child.stdout.take();
        std::thread::spawn(move || { use std::io::Read; let Some(mut so) = so else { let _ = tx.send(None); return }; let (mut out, mut b) = (String::new(), [0u8; 4096]);
            loop { match so.read(&mut b) { Ok(0) | Err(_) => { let _ = tx.send(None); return } Ok(n) => { out.push_str(&String::from_utf8_lossy(&b[..n])); if let Some(p) = marked_path(&out) { let _ = tx.send(Some(p.to_string())); return } if out.len() > 1 << 20 { let _ = tx.send(None); return } } } } });
        let got = rx.recv_timeout(std::time::Duration::from_secs(secs)).ok().flatten();
        // the shell is not reaped yet, so its group is still its own: end it with whatever it left running, then reap it
        crate::plat::proc::kill_group(child.id(), crate::plat::proc::KILL); let _ = child.kill(); let _ = child.wait();
        if let Some(p) = got { return std::env::split_paths(p.trim()).collect() }
    }
    vec![]
}
/// Whether the login shell's PATH is asked for. Not on Windows: there is no login shell whose profile adds to PATH (the hub inherits the
/// person's PATH from the registry), `$SHELL` there can name PowerShell (it was handed `-lc "printf %s \"$PATH\""` at every hub start on
/// bp-win), and Git's sh would print an MSYS PATH (`/c/...:...`) that the Windows path list does not read.
pub fn probes_login_shell(windows: bool) -> bool { !windows }
static SEARCH: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
/// Where an agent CLI is looked for (and the PATH an agent runs with): the hub's own PATH first, then the login shell's, then the usual install directories. Worked out once.
pub fn search_dirs() -> &'static [PathBuf] {
    SEARCH.get_or_init(|| {
        let cur: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        let home = PathBuf::from(crate::plat::dirs::home_or_empty());
        // what setup installs itself comes last, and is listed whether or not it exists yet: the list is worked out once, before the first install
        // the same for each agent's own installer folder (grok's ~/.grok/bin...): one installed after the hub started is found without a restart
        let mut later: Vec<PathBuf> = std::iter::once(crate::settings::tools_install::tools_dir()).chain(AGENT_DIRS.iter().map(|d| home.join(d))).collect();
        if cfg!(windows) {
            let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Local"));
            later.push(local.join("agy/bin"));
        }
        merge_dirs(&[cur, login_dirs(), usual_dirs(&home), later])
    })
}

// ---- Windows: what really runs for a CLI installed as a package manager's shim ----
/// npm installs a CLI on Windows as three shims beside each other: `claude.cmd`, `claude.ps1` and an extensionless `#!/bin/sh` one (`claude`).
/// `find_in` takes the extensionless one first, and a `#!` script runs through Git's sh (MSYS), which parses its arguments again: measured on
/// bp-win (Nov 16), `{"a":1}` arrived as an EMPTY argument (so `--mcp-config <JSON>` gave Claude no MCP servers at all), `a"b` as `a\b`, `/k` as
/// `K:/`, and a newline split an argument in two. The .cmd carries quotes but no newline, and no more than 8191 characters (cmd.exe). So an npm
/// shim, either form, is resolved to what it starts: its program (`claude.exe`) or node with its script (`codex.js`), with neither cmd.exe
/// nor sh between the hub and the agent. None: `p` is not an npm shim (it runs as it is, under [`carries`]' guard).
/// `node`: where node is when the shim has none beside it.
pub fn unshim(p: &Path, node: &dyn Fn() -> Option<PathBuf>) -> Option<(PathBuf, Vec<String>)> {
    let cmd = match p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()) {
        Some(x) if x == "cmd" || x == "bat" => p.to_path_buf(),
        _ if launcher(p) == Some(Launcher::Sh) => ["cmd", "CMD"].iter().map(|x| p.with_extension(x)).find(|c| c.is_file())?,
        _ => return None,
    };
    cmd_target(&std::fs::read_to_string(&cmd).ok()?, cmd.parent()?, node)
}
/// What an npm .cmd shim's text starts (see [`unshim`]): the last command that passes `%*` on, its `%dp0%` (the shim's folder) made real.
/// Both of npm's forms: `"%dp0%\node_modules\...\claude.exe" %*` and `"%_prog%" "%dp0%\node_modules\...\codex.js" %*` (`_prog` is node);
/// cmd-shim's older `"%~dp0\node.exe" "%~dp0\..\x.js" %*` too. Anything else (another variable, a program not there) is None.
pub fn cmd_target(text: &str, dir: &Path, node: &dyn Fn() -> Option<PathBuf>) -> Option<(PathBuf, Vec<String>)> {
    let line = text.lines().filter(|l| l.contains("%*")).last()?;
    let head = &line[..line.rfind("%*")?]; let seg = head.rsplit('&').next()?.trim().trim_start_matches(['(', '@']).trim();
    if !line[line.rfind("%*")? + 2..].trim().trim_end_matches(')').trim().is_empty() { return None } // something after %* (a redirection): not a plain shim
    let mut toks: Vec<String> = vec![]; let mut cur = String::new(); let mut q = false; let mut any = false;
    for c in seg.chars() { match c { '"' => { q = !q; any = true } c if c.is_whitespace() && !q => { if any || !cur.is_empty() { toks.push(std::mem::take(&mut cur)); any = false } } c => cur.push(c) } }
    if q { return None } if any || !cur.is_empty() { toks.push(cur) }
    let mut out: Vec<PathBuf> = vec![];
    for (i, t) in toks.iter().enumerate() {
        let low = t.to_ascii_lowercase();
        let rest = ["%dp0%", "%~dp0"].iter().find_map(|v| low.starts_with(v).then(|| &t[v.len()..]));
        let f = if let Some(rest) = rest {
            let mut f = dir.to_path_buf(); for c in rest.split(['\\', '/']).filter(|c| !c.is_empty()) { f.push(c) }
            if !f.is_file() { return None } f
        } else if i == 0 && (low == "%_prog%" || low == "node" || low == "node.exe") {
            let local = dir.join("node.exe"); if local.is_file() { local } else { node()? }
        } else { return None };
        out.push(f);
    }
    let mut it = out.into_iter(); let prog = it.next()?;
    Some((prog, it.map(|f| f.to_string_lossy().into_owned()).collect()))
}
/// How a program that is no Windows executable is started there: a batch file through cmd.exe, a `#!` script through Git's sh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Launcher { Batch, Sh }
pub fn launcher(p: &Path) -> Option<Launcher> {
    if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("cmd") || x.eq_ignore_ascii_case("bat")) { return Some(Launcher::Batch) }
    if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe") || x.eq_ignore_ascii_case("com")) { return None }
    let mut b = [0u8; 2]; let n = std::io::Read::read(&mut std::fs::File::open(p).ok()?, &mut b).ok()?;
    (n == 2 && &b == b"#!").then_some(Launcher::Sh)
}
/// The most a batch file's command line holds (cmd.exe), with room for `cmd.exe /e:ON /v:OFF /d /c "<script>"`.
pub const BATCH_LINE: usize = 8191 - 400;
/// Whether `args` reach a program started through `l` exactly as given (measured on bp-win, Nov 16): through sh (MSYS) an argument with a `"`
/// or a newline does not, nor one that starts with `/` (taken for a path); through cmd.exe a newline does not (Rust refuses it), nor a line past
/// [`BATCH_LINE`]. Err names the first that does not, without its contents (it may hold a token).
pub fn carries(l: Launcher, args: &[String]) -> Result<(), String> {
    for (i, a) in args.iter().enumerate() {
        let bad = a.contains(['\r', '\n']) || (l == Launcher::Sh && (a.contains('"') || a.starts_with('/')));
        if bad { return Err(format!("argument {} of {} ({} characters) would not reach the agent intact through {}", i + 1, args.len(), a.chars().count(), if l == Launcher::Sh { "Git's sh" } else { "cmd.exe" })) }
    }
    let n: usize = args.iter().map(|a| a.len() + 3).sum();
    if l == Launcher::Batch && n > BATCH_LINE { return Err(format!("its command line ({n} characters) is longer than cmd.exe takes ({BATCH_LINE})")) }
    Ok(())
}
/// What runs for `program` and the arguments before the caller's, on Windows rules (`windows`): an npm shim is resolved ([`unshim`]); anything else
/// that still goes through cmd.exe or sh must carry `args` ([`carries`]), else the start is refused with why, rather than an agent started without
/// what it was given (its MCP servers, its instructions).
pub fn plan(program: &Path, args: &[String], windows: bool, node: &dyn Fn() -> Option<PathBuf>) -> Result<(PathBuf, Vec<String>), String> { plan_for(program, args, windows, node, false) }
/// `plan`, for a test's stand-in when `standin`: a `#!/bin/sh` stand-in IS the agent (it execs no Windows program after sh), and bp-sh hands sh
/// every argument by Cygwin's rules, so what `carries` guards against (MSYS re-quoting on the way to a native program) cannot happen to it.
pub fn plan_for(program: &Path, args: &[String], windows: bool, node: &dyn Fn() -> Option<PathBuf>, standin: bool) -> Result<(PathBuf, Vec<String>), String> {
    if !windows { return Ok((program.to_path_buf(), vec![])) }
    if let Some(t) = unshim(program, node) { return Ok(t) }
    if let Some(l) = launcher(program) { if standin && l == Launcher::Sh { return Ok((program.to_path_buf(), vec![])) } carries(l, args).map_err(|e| format!("{} is a {} launcher: {e}; install the agent's own program (an .exe) or through npm", program.display(), if l == Launcher::Sh { "sh" } else { "batch" }))? }
    Ok((program.to_path_buf(), vec![]))
}

/// Whether `program` is a stand-in in the folder `dir` (both read through their real paths).
fn is_standin(program: &Path, dir: &Path) -> bool {
    match (crate::plat::fs::canonicalize(program), crate::plat::fs::canonicalize(dir)) { (Ok(p), Ok(d)) => p.starts_with(d), _ => false }
}

/// The Windows CreateProcessW lpCommandLine limit (32,767 UTF-16 code units including NUL) and our safe guard below it.
pub const WIN_CMDLINE_LIMIT: usize = 32_767;
pub const WIN_CMDLINE_GUARD: usize = 28_000;
/// Estimates the CreateProcessW command-line length in UTF-16 code units (program + pre + args, with quoting and spaces).
pub fn cmdline_len(program: &Path, pre: &[String], args: &[String]) -> usize {
    let one = |s: &str| {
        let u16s = s.encode_utf16().count();
        let quotes = s.chars().filter(|&c| c == '"').count();
        let needs_quote = s.is_empty() || s.chars().any(|c| c.is_whitespace() || c == '"');
        u16s + quotes + if needs_quote { 2 } else { 0 }
    };
    let mut total = one(&program.to_string_lossy());
    for a in pre.iter().chain(args.iter()) { total += 1 + one(a); }
    total
}
/// Linux's MAX_ARG_STRLEN: the most bytes one argument or one environment string (`K=V`) may hold (32 pages); execve refuses a longer one
/// with E2BIG ("Argument list too long", os error 7), whatever the stack limit.
pub const UNIX_ARG_LIMIT: usize = 128 * 1024;
/// Our guard below it for one argument or environment string, and for all the arguments together: ARG_MAX, which the environment shares,
/// is 1 MiB on macOS and a quarter of the stack limit (usually 2 MiB) on Linux.
pub const UNIX_ARG_GUARD: usize = 100 * 1024;
pub const UNIX_ARGV_GUARD: usize = 512 * 1024;
/// The words a start refused for its command line's size says (`check_cmdline`, `check_env`, `too_long`): settings/fallback.rs reads them
/// as a provider that cannot start here, and moves the turn down the fallback order.
pub const CMDLINE_TOO_LONG: &str = "is too long for this system";
/// Measures the final command line before spawning on every OS, and refuses one the OS would: on Windows past the safe share of
/// CreateProcess's 32K; on Unix an argument past the safe share of 128 KiB (Linux's limit for one) or all of them past 512 KiB.
pub fn check_cmdline(program: &Path, pre: &[String], args: &[String], windows: bool) -> Result<usize, String> {
    let len = cmdline_len(program, pre, args);
    if windows {
        if len > WIN_CMDLINE_GUARD {
            eprintln!("agents: command line for {} is {len} chars (Windows guard {WIN_CMDLINE_GUARD}, limit {WIN_CMDLINE_LIMIT})", program.display());
            return Err(format!("the command line for {} {CMDLINE_TOO_LONG}: {len} characters, past the safe Windows limit ({WIN_CMDLINE_GUARD} of {WIN_CMDLINE_LIMIT}); move instructions or prompt off argv", name_of(program)));
        }
        return Ok(len)
    }
    let all = || pre.iter().chain(args.iter());
    let longest = all().map(|a| a.len() + 1).max().unwrap_or(0);
    let total: usize = program.as_os_str().len() + 1 + all().map(|a| a.len() + 1).sum::<usize>();
    if longest > UNIX_ARG_GUARD || total > UNIX_ARGV_GUARD {
        eprintln!("agents: command line for {} has a {longest}-byte argument, {total} bytes in all (guards {UNIX_ARG_GUARD} and {UNIX_ARGV_GUARD})", program.display());
        return Err(format!("the command line for {} {CMDLINE_TOO_LONG}: its longest argument is {} KiB and all of them {} KiB (one may hold {} KiB here, all {} KiB safely); move instructions or prompt off argv",
            name_of(program), longest.div_ceil(1024), total.div_ceil(1024), UNIX_ARG_GUARD / 1024, UNIX_ARGV_GUARD / 1024));
    }
    Ok(len)
}
/// Each environment string an agent is given, checked as `check_cmdline` checks an argument: on Unix one `K=V` past the safe share of
/// Linux's 128 KiB; on Windows a value past the 32,767 characters one variable may hold.
pub fn check_env(program: &Path, env: &[(String, String)], windows: bool) -> Result<(), String> {
    let (limit, unit) = if windows { (WIN_CMDLINE_GUARD, "characters") } else { (UNIX_ARG_GUARD, "bytes") };
    match env.iter().find(|(k, v)| k.len() + v.len() + 2 > limit) {
        Some((k, v)) => Err(format!("the environment for {} {CMDLINE_TOO_LONG}: {k} holds {} {unit} (one may hold {limit} safely)", name_of(program), v.len())),
        None => Ok(()),
    }
}
fn name_of(program: &Path) -> String { program.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| program.display().to_string()) }
/// A start the OS refused for the size of what it was given (E2BIG, `Argument list too long`, os error 7 on Linux and macOS), said in the
/// words `check_cmdline` uses, so the turn moves down the fallback order with why. Any other error is as it was.
pub fn too_long(program: &Path, e: std::io::Error) -> std::io::Error {
    #[cfg(unix)] const E2BIG: i32 = 7;
    #[cfg(not(unix))] const E2BIG: i32 = -1;
    if e.raw_os_error() != Some(E2BIG) { return e }
    std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("the command line for {} {CMDLINE_TOO_LONG} ({e})", name_of(program)))
}

/// A file an agent reads when it starts, holding what must not be on its command line (Claude's MCP config on Windows: it can hold tokens).
/// Private (the folder 0700 and the file 0600 on Unix; on Windows under the hub's home in the person's profile, which only they, SYSTEM and
/// administrators may read), never logged, and removed when the process it was made for ends (it is held by the process's waiter).
pub struct RunFile(PathBuf);
impl RunFile {
    pub fn private(dir: &Path, name: &str, text: &str) -> std::io::Result<RunFile> {
        use crate::plat::fs::{DirBuilderExt, OpenOptionsExt}; use std::io::Write;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?; }
        let f = dir.join(name); let _ = std::fs::remove_file(&f);
        let r = RunFile(f.clone()); // removed again if the write fails
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&f)?.write_all(text.as_bytes())?;
        Ok(r)
    }
    /// Like [`private`], but does not change permissions on an existing directory (e.g. a user's `~/.codex`).
    pub fn private_in(dir: &Path, name: &str, text: &str) -> std::io::Result<RunFile> {
        use crate::plat::fs::{DirBuilderExt, OpenOptionsExt}; use std::io::Write;
        if !dir.exists() { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?; }
        let f = dir.join(name); let _ = std::fs::remove_file(&f);
        let r = RunFile(f.clone());
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&f)?.write_all(text.as_bytes())?;
        Ok(r)
    }
    pub fn path(&self) -> &Path { &self.0 }
}
impl Drop for RunFile { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
/// A name part no other run file of this hub has: two processes of one thread and generation (a restart over a process still ending) never share, or delete, a file.
pub fn unique() -> String { static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0); format!("{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) }
/// Where the hub keeps its agents' run files (`RunFile`), under its home.
pub fn run_dir(home: &Path) -> PathBuf { home.join("secrets").join("run") }
/// At the hub's start: the run files a hub that was killed (no waiter ran) left behind, removed; how many. Their processes were ended with it.
pub fn clear_run_files(home: &Path) -> usize { std::fs::read_dir(run_dir(home)).map(|rd| rd.flatten().filter(|e| e.path().is_file() && std::fs::remove_file(e.path()).is_ok()).count()).unwrap_or(0) }

#[derive(Debug, Clone, PartialEq)]
pub struct Exit { pub code: Option<i32>, pub signal: Option<i32>, pub stderr: String }

pub struct Proc {
    pub pid: u32,
    pub input: mpsc::Sender<String>,
    pub lines: mpsc::Receiver<String>,
    pub exit: oneshot::Receiver<Exit>,
}

/// One line, at most `cap` bytes kept (the rest of an over-long line is read and dropped). None at EOF.
pub async fn read_capped<R: AsyncBufReadExt + Unpin>(r: &mut R, cap: usize) -> std::io::Result<Option<String>> {
    let mut buf: Vec<u8> = Vec::new(); let mut over = false; let mut any = false;
    loop {
        let chunk = r.fill_buf().await?;
        if chunk.is_empty() { return Ok(if any { Some(String::from_utf8_lossy(&buf).into_owned()) } else { None }) }
        any = true;
        let (take, done) = match chunk.iter().position(|b| *b == b'\n') { Some(i) => (i + 1, true), None => (chunk.len(), false) };
        if !over { let room = cap.saturating_sub(buf.len()); buf.extend_from_slice(&chunk[..take.min(room + 1).min(take)]); if buf.len() > cap { over = true; buf.truncate(cap) } }
        r.consume(take);
        if done { while buf.last().map_or(false, |b| *b == b'\n' || *b == b'\r') { buf.pop(); } return Ok(Some(String::from_utf8_lossy(&buf).into_owned())) }
    }
}

static OWNER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
/// Every agent process carries BACKPLANE_AGENT_OWNER=<home>: after a hub is SIGKILLed (the kernel kills the agent itself, PDEATHSIG, but not what it
/// started), the next hub on that home ends what is left. One hub per home, so nothing live is taken.
pub fn set_owner(home: &str) { let _ = OWNER.set(home.to_string()); }
/// Whether `me` is an ancestor of `pid` (parent chain from /proc/<pid>/stat, bounded).
#[cfg(target_os = "linux")]
fn descends_from(pid: u32, me: u32) -> bool {
    let mut cur = pid;
    for _ in 0..16 {
        let Ok(s) = std::fs::read_to_string(format!("/proc/{cur}/stat")) else { return false };
        let Some(rest) = s.rsplit_once(')').map(|x| x.1) else { return false };
        let ppid: u32 = rest.split_whitespace().nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
        if ppid == me { return true } if ppid <= 1 { return false } cur = ppid;
    }
    false
}
/// Linux: the process table is /proc, each environment is /proc/<pid>/environ.
#[cfg(target_os = "linux")]
pub fn reap_orphans(home: &str) -> usize {
    let mark = format!("BACKPLANE_AGENT_OWNER={home}").into_bytes(); let me = std::process::id(); let mut n = 0;
    let Ok(rd) = std::fs::read_dir("/proc") else { return 0 };
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue }; if pid == me { continue }
        let Ok(env) = std::fs::read(format!("/proc/{pid}/environ")) else { continue };
        if !env.split(|b| *b == 0).any(|kv| kv == mark.as_slice()) { continue }
        if descends_from(pid, me) { continue } // this process's own agents are not orphans (only a previous hub's, reparented, are)
        crate::plat::proc::kill(pid, crate::plat::proc::KILL); n += 1
    }
    n
}
/// macOS, other Unix and Windows: no /proc, and no way to read another process's environment that is exact (`ps eww` joins argv and environment with spaces, so a
/// text match could end a process that only quotes the mark, or one whose home has a space). Until it reads KERN_PROCARGS2 entry by entry, or keeps a pid file with
/// start times, this ends nothing: an orphan left running is better than killing the wrong process.
#[cfg(not(target_os = "linux"))]
pub fn reap_orphans(_home: &str) -> usize { 0 }

/// Off Linux nothing ends an agent when the hub is killed (no PDEATHSIG), so one small watcher process per hub does: the hub keeps the write end of a pipe to it
/// (close-on-exec, so no agent holds it), registers each agent's process group, and when the pipe closes because the hub is gone the watcher kills every group still registered.
/// The watcher is this binary with `--agent-reaper`; it is its own session, so the signal that killed the hub does not reach it.
#[cfg(all(unix, not(target_os = "linux")))]
mod reaper {
    use std::io::Write;
    static PIPE: std::sync::Mutex<Option<std::process::ChildStdin>> = std::sync::Mutex::new(None);
    fn send(line: &str) -> bool {
        let mut g = PIPE.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_none() {
            let Ok(exe) = std::env::current_exe() else { return false };
            let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, exe);
            #[cfg(not(test))] c.arg("--agent-reaper");
            #[cfg(test)] c.args(["agents::tests::reaper_child", "--exact", "--nocapture", "--test-threads=1"]).env("BP_REAPER_CHILD", "1"); // a test binary takes no such flag: its watcher is a test that only runs as that child
            c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            crate::plat::proc::own_group(&mut c);
            struct Reap(Option<std::process::Child>);
            impl Drop for Reap { fn drop(&mut self) { if let Some(mut c) = self.0.take() { let _ = c.kill(); let _ = c.wait(); } } }
            match c.spawn() {
                Ok(mut ch) => {
                    let stdin = ch.stdin.take();
                    let mut guard = Reap(Some(ch));
                    if std::thread::Builder::new().name("agent-reaper-wait".into()).spawn(move || { if let Some(mut c) = guard.0.take() { let _ = c.wait(); } }).is_ok() {
                        *g = stdin;
                    } else {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
        let ok = g.as_mut().map_or(false, |w| w.write_all(line.as_bytes()).and_then(|_| w.flush()).is_ok());
        if !ok { *g = None }
        ok
    }
    pub fn add(pid: u32) { if pid > 0 && !send(&format!("+{pid}\n")) { send(&format!("+{pid}\n")); } }
    pub fn remove(pid: u32) { if pid > 0 { let mut g = PIPE.lock().unwrap_or_else(|e| e.into_inner()); if let Some(w) = g.as_mut() { let _ = w.write_all(format!("-{pid}\n").as_bytes()).and_then(|_| w.flush()); } } }
}
/// Linux: PDEATHSIG; Windows: the agent's Job Object dies with the hub (plat::proc::adopt).
#[cfg(any(target_os = "linux", windows))]
mod reaper { pub fn add(_pid: u32) {} pub fn remove(_pid: u32) {} }

static LIVE_GROUPS: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<u32>>> = std::sync::OnceLock::new();
fn live_groups() -> &'static std::sync::Mutex<std::collections::BTreeSet<u32>> { LIVE_GROUPS.get_or_init(Default::default) }
fn is_watched(pid: u32) -> bool { pid > 0 && live_groups().lock().unwrap_or_else(|e| e.into_inner()).contains(&pid) }
pub(crate) fn watch_group(pid: u32) {
    if pid > 0 { live_groups().lock().unwrap_or_else(|e| e.into_inner()).insert(pid); }
    reaper::add(pid);
}
pub(crate) fn unwatch_group(pid: u32) {
    if pid > 0 { live_groups().lock().unwrap_or_else(|e| e.into_inner()).remove(&pid); }
    reaper::remove(pid);
}
/// Ends every live tracked child process group (agents, browser helper, embedded helpers) on hub shutdown (`SIGTERM`/`SIGINT`/Ctrl+C):
/// sends SIGTERM to all groups at once, waits up to `REAPER_GRACE`, then SIGKILLs any stragglers. Removes them from the out-of-process
/// reaper only AFTER termination finishes so a SIGKILL to the hub mid-grace still reaps stragglers on macOS. Returns how many groups were tracked.
pub fn shutdown_all() -> usize {
    let pids: Vec<u32> = {
        let mut g = live_groups().lock().unwrap_or_else(|e| e.into_inner());
        let v: Vec<u32> = g.iter().copied().collect();
        g.clear();
        v
    };
    if pids.is_empty() { return 0 }
    let i32_pids: Vec<i32> = pids.iter().filter_map(|&p| i32::try_from(p).ok()).collect();
    let killed = end_groups(&i32_pids, REAPER_GRACE);
    for &p in &pids { reaper::remove(p); }
    eprintln!("agents: shutdown ended {} managed process group(s) ({killed} needed SIGKILL)", pids.len());
    pids.len()
}

/// How long the reaper lets each agent group end on SIGTERM before SIGKILL (#1109: a Claude CLI killed outright in the middle of its OAuth refresh leaves its refresh lock behind,
/// and every later start in that account folder refuses to refresh).
pub const REAPER_GRACE: std::time::Duration = std::time::Duration::from_millis(2500);
/// End each listed process group: SIGTERM to all at once, then wait up to `grace` for them to go, then SIGKILL to each group (and its leader) still there.
/// Returns how many groups needed the SIGKILL.
pub fn end_groups(pids: &[i32], grace: std::time::Duration) -> usize {
    use crate::plat::proc::{group_alive, kill, kill_group, KILL, TERM};
    let pids: Vec<u32> = pids.iter().filter(|p| **p > 1).map(|p| *p as u32).collect();
    for &p in &pids { kill_group(p, TERM); kill(p, TERM); }
    let gone = |p: u32| !group_alive(p);
    let end = std::time::Instant::now() + grace;
    while std::time::Instant::now() < end && !pids.iter().all(|p| gone(*p)) { std::thread::sleep(std::time::Duration::from_millis(50)) }
    let mut n = 0;
    for &p in &pids { if !gone(p) { n += 1; kill_group(p, KILL); kill(p, KILL); } }
    n
}

/// `backplane-hub --agent-reaper`: read "+pid" / "-pid" lines from stdin; at end of input (the hub is gone) end each process group still listed (`end_groups`: TERM, a short grace, KILL). Returns the exit code.
pub fn reaper_main() -> i32 {
    use std::io::BufRead;
    let mut live = std::collections::BTreeSet::<i32>::new();
    for l in std::io::stdin().lock().lines() {
        let Ok(l) = l else { break };
        let (sign, n) = l.split_at(l.len().min(1));
        let Ok(pid) = n.trim().parse::<i32>() else { continue };
        match sign { "+" => { live.insert(pid); } "-" => { live.remove(&pid); } _ => {} }
    }
    end_groups(&live.into_iter().collect::<Vec<_>>(), REAPER_GRACE);
    0
}

/// What a person's real agent runs with (SIDE-BY-SIDE.md check 6): the real HOME and the PATH worked out from it; every `BACKPLANE_*` of this hub is removed from its environment.
pub struct PersonChild { pub home: PathBuf, pub path: std::ffi::OsString }
pub fn spawn(program: &Path, args: &[String], cwd: &Path, extra_path: Option<&Path>, env: &[(String, String)]) -> std::io::Result<Proc> { spawn_with(crate::proc::Kind::Agent, None, program, args, cwd, extra_path, env, vec![], None) }
/// `spawn`, holding `keep` (files the agent reads) until the process ends.
pub fn spawn_holding(program: &Path, args: &[String], cwd: &Path, extra_path: Option<&Path>, env: &[(String, String)], keep: Vec<RunFile>) -> std::io::Result<Proc> { spawn_with(crate::proc::Kind::Agent, None, program, args, cwd, extra_path, env, keep, None) }
/// An agent CLI for a thread's turn, inside the OS sandbox `sandbox` describes (agents/sandbox: None runs it as `spawn_holding` or `spawn_person_holding` would).
/// The launcher goes between the memory scope and the agent, below the copy guard; the agent's pipes, group, environment and exit are its own as before.
#[allow(clippy::too_many_arguments)]
pub fn spawn_boxed(sandbox: Option<&super::sandbox::Launch>, person: Option<&PersonChild>, program: &Path, args: &[String], cwd: &Path, extra_path: Option<&Path>, env: &[(String, String)], keep: Vec<RunFile>) -> std::io::Result<Proc> {
    spawn_with(if person.is_some() { crate::proc::Kind::PersonTurn } else { crate::proc::Kind::Agent }, person, program, args, cwd, if person.is_some() { None } else { extra_path }, env, keep, sandbox)
}
/// The only place a REAL agent CLI is made on a copy (`Kind::PersonTurn`, refused unless `copy::person_turn_allowed()`); the actor calls it only for a turn the person started.
pub fn spawn_person(person: &PersonChild, program: &Path, args: &[String], cwd: &Path, env: &[(String, String)]) -> std::io::Result<Proc> { spawn_with(crate::proc::Kind::PersonTurn, Some(person), program, args, cwd, None, env, vec![], None) }
/// `spawn_person`, holding `keep` until the process ends.
pub fn spawn_person_holding(person: &PersonChild, program: &Path, args: &[String], cwd: &Path, env: &[(String, String)], keep: Vec<RunFile>) -> std::io::Result<Proc> { spawn_with(crate::proc::Kind::PersonTurn, Some(person), program, args, cwd, None, env, keep, None) }
#[allow(clippy::too_many_arguments)]
/// TEST HUBS ONLY: the OpenAI key variables a Codex child of a hub running stand-in agents (`BACKPLANE_AGENTS`, the stand-in folder) must not
/// inherit from the shell that started the hub, so a lane's paid test key (the vault's `openai-test-api-key`) never reaches a Codex the hub
/// starts by itself on whatever model Codex defaults to (Nov 19, #1321). A test that means to run Codex on a key does it through
/// scripts/codex-apikey.sh, which sets them itself and pins the cheapest model. A person's or user's hub (no stand-in folder) changes nothing:
/// their ChatGPT sign-in, `codex login --with-api-key`, an OPENAI_API_KEY in their environment and their own provider or base URL reach
/// Codex as before (`a_users_openai_key_reaches_codex_in_a_normal_hub`). Variables the hub passes a child itself are never removed.
pub fn no_api_key(program: &Path, test_hub: bool) -> &'static [&'static str] {
    if !test_hub { return &[] }
    let stem = program.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    if stem == "codex" || stem.starts_with("codex-") { &["OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_BASE_URL", "OPENAI_ORG_ID", "OPENAI_ORGANIZATION", "OPENAI_PROJECT"] } else { &[] }
}
fn spawn_with(kind: crate::proc::Kind, person: Option<&PersonChild>, program: &Path, args: &[String], cwd: &Path, extra_path: Option<&Path>, env: &[(String, String)], keep: Vec<RunFile>, sandbox: Option<&super::sandbox::Launch>) -> std::io::Result<Proc> {
    let args: Vec<String> = args.iter().map(|a| crate::settings::mask::mask(a)).collect(); // settings lane: Spawn.agent masks every launch argument
    // Windows: an npm shim runs as what it starts, and nothing else goes through cmd.exe or sh with arguments they would change (`plan`)
    // a test's stand-in (a script in the stand-in folder `extra_path`, started through bp-sh) gets its arguments as given (`plan_for`)
    let standin = extra_path.is_some_and(|d| is_standin(program, d) && crate::plat::helper("bp-sh").is_some());
    let api_vars = no_api_key(program, extra_path.is_some()); // by the CLI asked for, before an npm shim or bp-sh stands in for it; test hubs only
    let (program, pre) = plan_for(program, &args, cfg!(windows), &|| find_in(search_dirs(), "node", true), standin).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    check_cmdline(&program, &pre, &args, cfg!(windows)).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    check_env(&program, env, cfg!(windows)).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let managed_front = if person.is_none() && extra_path.is_none() {
        let tools = crate::settings::tools_install::tools_dir();
        crate::settings::tools_install::path_in_dir(&program, &tools, cfg!(windows)).then_some(tools)
    } else {
        None
    };
    // its own memory scope (memscope.rs): a runaway it starts is killed alone, never the hub's scope with every agent in it
    // a launch that fails for its scope (an older systemd, no user manager) starts again unscoped (memscope::spawn), never failing the agent
    let make = |wrap: Option<Vec<String>>| {
    let mut c = crate::proc::tokio_cmd_boxed(kind, &program, wrap, sandbox.map_or(&[][..], |s| &s.prefix)); crate::memscope::raise_oom(&mut c);
    c.args(&pre).args(&args).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    // production: the agent runs with the merged PATH (its own children find node, git...); a test's stand-in folder comes first on the hub's own
    let mut path: Option<Vec<PathBuf>> = if person.is_none() && extra_path.is_none() {
        let extra = if cfg!(windows) { windows_store_codex_dirs() } else { vec![] };
        Some(effective_dirs_with_front(managed_front.clone(), search_dirs(), extra))
    } else {
        None
    };
    if let Some(d) = extra_path { let mut v = vec![d.to_path_buf()]; v.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())); path = Some(v) }
    // the selected KiCad's shims (kicadsel.rs) come before everything, so a `kicad-cli` on the agent's PATH is always the one Backplane selected
    if let (Some(v), Some((_, d))) = (path.as_mut(), env.iter().find(|(k, _)| k == super::kicadsel::SHIMS_KEY)) { v.insert(0, PathBuf::from(d)) }
    if let Some(j) = path.and_then(|v| std::env::join_paths(v).ok()) { c.env("PATH", j); }
    if person.is_none() { for k in crate::settings::accounts_io::STORE_ENV { c.env_remove(k); } } // the default login is ~/.claude, never a profile store the hub itself inherited; a named account puts its own back below
    for k in api_vars { c.env_remove(k); } // a test hub's Codex inherits no OpenAI key from the lane's shell (#1321); what `env` passes below is kept
    for k in crate::settings::accounts_io::scrub_for(env) { c.env_remove(k); } // a named account's child inherits no provider credential (a sync account's token is its own, below)
    for (k, v) in env.iter().filter(|(k, _)| k != super::kicadsel::SHIMS_KEY) { c.env(k, v); }
    match person {
        None => { if let Some(o) = OWNER.get() { c.env("BACKPLANE_AGENT_OWNER", o).env("BACKPLANE_LOCK_HOME", o); } } // scripts/bp-lock.sh finds its hub by it (never BACKPLANE_HOME: proc::HUB_ONLY)
        Some(p) => { let (remove, set) = super::person::child_env(&p.home, &p.path, std::env::vars_os()); for k in remove { c.env_remove(k); } for (k, v) in set { c.env(k, v); } } // no BACKPLANE_* (so no owner mark either: PDEATHSIG ends it with the hub)
    }
    // the sandbox's own variables last (Strict's private TMPDIR, the mark an agent can read to know where it runs)
    if let Some(sb) = sandbox { for (k, v) in &sb.env { c.env(k, v); } }
    // Linux: the kernel kills the agent when the hub dies (PDEATHSIG); Windows: its Job Object does. Elsewhere the `reaper` watcher does (the whole group, grandchildren included).
    crate::plat::proc::agent_group(&mut c);
    c };
    let mut child = crate::memscope::spawn(crate::memscope::wrap("agent"), crate::memscope::Evidence::Stderr, make).map_err(|e| too_long(&program, e))?;
    let pid = child.id().unwrap_or(0);
    crate::plat::proc::adopt(pid, true); crate::memscope::cap_job(pid, "agent"); // Windows: its Job Object's memory limit (Linux: its scope)
    watch_group(pid);
    // a child without its pipes (never seen: `make` asks for all three) is ended and the start fails, rather than a panic that leaves it running unwatched
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        crate::plat::proc::kill_group(pid, crate::plat::proc::KILL); let _ = child.start_kill(); unwatch_group(pid); return Err(std::io::Error::other("the agent started without its pipes")) };
    let (in_tx, mut in_rx) = mpsc::channel::<String>(IN_QUEUE);
    let (out_tx, out_rx) = mpsc::channel::<String>(OUT_QUEUE);
    let (exit_tx, exit_rx) = oneshot::channel();
    tokio::spawn(async move { while let Some(l) = in_rx.recv().await { let l = crate::settings::mask::mask_owned(l); /* Agent.write */ if stdin.write_all(l.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() || stdin.flush().await.is_err() { break } } });
    tokio::spawn(async move { let mut r = BufReader::with_capacity(64 << 10, stdout); while let Ok(Some(l)) = read_capped(&mut r, LINE_CAP).await { let l = crate::settings::mask::mask_owned(l); /* Hub.tagged */ if out_tx.send(l).await.is_err() { break } } });
    let tail = tokio::spawn(async move { let mut keep: Vec<u8> = Vec::new(); let mut b = [0u8; 4096]; loop { match stderr.read(&mut b).await { Ok(0) | Err(_) => break, Ok(n) => { keep.extend_from_slice(&b[..n]); if keep.len() > STDERR_TAIL { let cut = keep.len() - STDERR_TAIL; keep.drain(..cut); } } } } crate::settings::mask::mask(&String::from_utf8_lossy(&keep)) });
    tokio::spawn(async move {
        let st = child.wait().await; // always reaped
        drop(keep); // the files it read at its start
        if pid > 0 { crate::plat::proc::kill_group(pid, crate::plat::proc::KILL); } // the group: anything the agent left behind (also closes inherited stderr pipes so `tail` finishes promptly)
        unwatch_group(pid);
        let err = tail.await.unwrap_or_default();
        let e = match st { Ok(s) => Exit { code: s.code(), signal: crate::plat::proc::signal(&s), stderr: err }, Err(e) => Exit { code: None, signal: None, stderr: e.to_string() } };
        let _ = exit_tx.send(e);
    });
    Ok(Proc { pid, input: in_tx, lines: out_rx, exit: exit_rx })
}

/// Bounded wait after escalating to SIGKILL in [`Stopping::wait`] (guards against uninterruptible D-state).
pub const KILL_WAIT_CAP: std::time::Duration = std::time::Duration::from_secs(1);

/// In-flight termination of a spawned agent process group ([`begin_terminate`] -> [`Stopping::wait_mut`]).
/// If dropped before termination finishes, still schedules the SIGKILL fallback for the remaining grace window.
pub struct Stopping {
    pid: u32,
    exit: Option<oneshot::Receiver<Exit>>,
    grace_deadline: std::time::Instant,
    kill_deadline: Option<std::time::Instant>,
    watched: bool,
    armed: bool,
    exited: bool,
}

impl Stopping {
    /// Cancel-safe wait (bounded by `grace`, then SIGKILL + [`KILL_WAIT_CAP`], non-blocking to the async runtime)
    /// for the stopped child process to exit and be reaped.
    /// Returns `true` if the child exited (or was already gone), `false` if no exit handle was available
    /// for a live process or it was still not reaped within [`KILL_WAIT_CAP`] after SIGKILL.
    pub async fn wait_mut(&mut self) -> bool {
        let Some(ref mut exit) = self.exit else {
            return self.exited;
        };
        if self.kill_deadline.is_none() {
            let rem = self.grace_deadline.saturating_duration_since(std::time::Instant::now());
            if tokio::time::timeout(rem, &mut *exit).await.is_ok() {
                self.exit = None;
                self.armed = false;
                self.exited = true;
                return true;
            }
            if self.watched && is_watched(self.pid) {
                crate::plat::proc::kill_group(self.pid, crate::plat::proc::KILL);
            }
            self.armed = false;
            self.kill_deadline = Some(std::time::Instant::now() + KILL_WAIT_CAP);
        }
        let rem = self.kill_deadline.map_or(KILL_WAIT_CAP, |d| d.saturating_duration_since(std::time::Instant::now()));
        let ok = tokio::time::timeout(rem, &mut *exit).await.is_ok();
        self.exit = None;
        self.exited = ok;
        ok
    }

    #[cfg(test)]
    pub async fn wait(mut self) -> bool {
        self.wait_mut().await
    }
}

impl Drop for Stopping {
    fn drop(&mut self) {
        if !self.armed || !self.watched || self.pid == 0 { return }
        self.armed = false;
        let pid = self.pid;
        let rem = self.grace_deadline.saturating_duration_since(std::time::Instant::now());
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                if !rem.is_zero() { tokio::time::sleep(rem).await; }
                if is_watched(pid) {
                    crate::plat::proc::kill_group(pid, crate::plat::proc::KILL);
                }
            });
        } else if is_watched(pid) {
            crate::plat::proc::kill_group(pid, crate::plat::proc::KILL);
        }
    }
}

/// Starts terminating `pid`'s process group (SIGTERM) without waiting, returning a [`Stopping`] handle
/// whose [`Stopping::wait_mut`] waits cleanly for `exit` (bounded by `grace` + SIGKILL).
/// If `exit` has already resolved (process reaped) or `pid` is no longer watched in `LIVE_GROUPS`,
/// no signal is sent (avoiding PID-reuse kills); if `exit` is still `Some` while the waiter finishes
/// draining stderr, `wait_mut` still awaits `exit` without signaling.
pub fn begin_terminate(pid: u32, mut exit: Option<oneshot::Receiver<Exit>>, grace: std::time::Duration) -> Stopping {
    let now = std::time::Instant::now();
    if pid == 0 {
        return Stopping { pid: 0, exit: None, grace_deadline: now, kill_deadline: None, watched: false, armed: false, exited: true };
    }
    if let Some(ref mut rx) = exit {
        match rx.try_recv() {
            Ok(_) | Err(oneshot::error::TryRecvError::Closed) => {
                return Stopping { pid, exit: None, grace_deadline: now, kill_deadline: None, watched: false, armed: false, exited: true };
            }
            Err(oneshot::error::TryRecvError::Empty) => {}
        }
        let watched = is_watched(pid);
        if watched {
            crate::plat::proc::kill_group(pid, crate::plat::proc::TERM);
        }
        return Stopping { pid, exit, grace_deadline: now + grace, kill_deadline: None, watched, armed: watched, exited: false };
    }
    if is_watched(pid) {
        terminate(pid, grace);
        Stopping { pid, exit: None, grace_deadline: now + grace, kill_deadline: None, watched: true, armed: false, exited: false }
    } else {
        Stopping { pid, exit: None, grace_deadline: now, kill_deadline: None, watched: false, armed: false, exited: true }
    }
}

/// Ask the process group to end (SIGTERM) and wait cleanly for it to exit (bounded by `grace` + SIGKILL).
#[cfg(test)]
pub async fn terminate_and_wait(pid: u32, exit: Option<oneshot::Receiver<Exit>>, grace: std::time::Duration) -> bool {
    begin_terminate(pid, exit, grace).wait().await
}

/// Ask the process group to end; SIGKILL follows after `grace` if it is still there.
/// When `pid` was tracked in `LIVE_GROUPS`, skips the delayed SIGKILL if the waiter already reaped and unwatched it (avoiding PID-reuse kills).
pub fn terminate(pid: u32, grace: std::time::Duration) {
    if pid == 0 { return }
    let watched = is_watched(pid);
    crate::plat::proc::kill_group(pid, crate::plat::proc::TERM);
    tokio::spawn(async move {
        tokio::time::sleep(grace).await;
        if !watched || is_watched(pid) {
            crate::plat::proc::kill_group(pid, crate::plat::proc::KILL);
        }
    });
}

/// Whether a process is still there (kill 0): for tests that check nothing is left.
pub fn alive(pid: u32) -> bool { crate::plat::proc::alive(pid) }

#[cfg(test)]
mod tests {
    #[test] fn only_a_test_hubs_codex_loses_an_inherited_api_key() {
        for p in ["/usr/bin/codex", "/x/codex.cmd", "C:/npm/codex.exe", "/x/Codex", "/x/codex-aarch64-apple-darwin"] {
            assert!(no_api_key(Path::new(p), true).contains(&"OPENAI_API_KEY") && no_api_key(Path::new(p), true).contains(&"CODEX_API_KEY"), "{p}");
            assert!(no_api_key(Path::new(p), false).is_empty(), "a user's hub keeps their key: {p}");
        }
        for p in ["/usr/bin/claude", "/x/node", "/x/opencode", "/x/grok", "/x/codexy"] { assert!(no_api_key(Path::new(p), true).is_empty(), "{p}") }
    }
    /// Windows has no login shell's PATH to read: nothing is started for it (PowerShell was handed sh's -lc at every hub start).
    #[test] fn the_login_shell_is_asked_for_its_path_only_where_there_is_one() {
        assert!(probes_login_shell(false) && !probes_login_shell(true));
        #[cfg(windows)] { std::env::set_var("SHELL", "powershell.exe"); assert!(super::login_dirs_with(None).is_empty()); }
    }
    #[test] fn the_usual_directories_are_merged_once_with_the_newest_node_first() {
        let h = dir("usual"); for v in ["v20.1.0", "v24.13.1", "v9.0.0"] { std::fs::create_dir_all(h.join(".nvm/versions/node").join(v).join("bin")).unwrap() } std::fs::create_dir_all(h.join(".local/bin")).unwrap();
        let u = usual_dirs_for(&h, false, cfg!(target_os = "macos"), &none); /* not the machine's own NVM_DIR (a test box sets it); the Unix layout on every system (Windows has its own: nvm-windows, fnm's node-versions) */ assert_eq!(u[0], h.join(".nvm/versions/node/v24.13.1/bin"), "{u:?}"); assert_eq!(u[1], h.join(".nvm/versions/node/v20.1.0/bin")); assert_eq!(u[2], h.join(".nvm/versions/node/v9.0.0/bin")); assert!(u.contains(&h.join(".local/bin")) && !u.contains(&h.join(".volta/bin")), "only those that exist");
        let m = merge_dirs(&[vec![PathBuf::from("/a"), PathBuf::from("/b")], vec![PathBuf::from("/b"), PathBuf::from("/c"), PathBuf::new()], vec![PathBuf::from("/a"), PathBuf::from("/d")]]); assert_eq!(m, vec![PathBuf::from("/a"), PathBuf::from("/b"), PathBuf::from("/c"), PathBuf::from("/d")]);
    }
    #[cfg(target_os = "linux")]
    #[test] fn reaping_leftovers_never_takes_this_processs_own_agents() { // two hubs' tests in one binary: a marked child of ours is not a dead hub's orphan
        // the mark names this process: another test binary running at once reaps by its own mark, never ours
        let owner = format!("reap-own-test-home-{}", std::process::id());
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, "sleep"); c.arg("30").env("BACKPLANE_AGENT_OWNER", &owner);
        let mut child = c.spawn().unwrap(); let pid = child.id();
        assert_eq!(reap_orphans(&owner), 0, "our own child is left alone"); assert!(alive(pid));
        let _ = child.kill(); let _ = child.wait();
    }
    use super::*;
    /// Runs `f` (no arguments, no environment, output dropped) until its exec is no longer "Text file busy" (at most 120 s): a script written a moment ago can
    /// still be open for writing in a child another test thread just forked, until that child execs.
    #[cfg(unix)]
    fn wait_execs(f: &Path) { let t = std::time::Instant::now();
        while matches!(std::process::Command::new(f).env_clear().stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status(), Err(ref e) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY)) && t.elapsed() < std::time::Duration::from_secs(120) { std::thread::sleep(std::time::Duration::from_millis(25)) } }
    fn dir(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("agents-{name}")) }
    fn script(d: &Path, name: &str, body: &str) -> PathBuf { use crate::plat::fs::PermissionsExt; let p = d.join(name); std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap(); std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap(); p }

    #[test] fn test_mode_runs_only_the_standin_folder() {
        let d = dir("res"); script(&d, "claude", "exit 0"); let a = Cli::standin(&d);
        assert!(a.resolve("claude").is_ok());
        assert_eq!(a.resolve("codex").unwrap_err(), format!("{} has no runnable codex", d.display()));
        assert!(a.resolve("../claude").is_err()); assert!(a.resolve("/bin/sh").is_err());
        std::fs::write(d.join("grok"), "x").unwrap(); assert!(a.resolve("grok").is_err()); // not executable
        let outside = dir("res-out"); script(&outside, "muse", "exit 0"); crate::plat::fs::symlink(outside.join("muse"), d.join("muse")).unwrap();
        assert!(a.resolve("muse").is_err()); // a link out of the folder is refused
    }
    /// The CLI stamp in a process-reuse key: the file named with its size and mtime, changing when the CLI is updated, empty for a CLI there is not.
    #[test] fn a_cli_stamp_changes_when_the_cli_is_updated() {
        let d = dir("stamp"); let a = Cli::standin(&d);
        assert_eq!(a.cli_stamp("grok"), "", "a CLI that cannot be resolved stamps nothing (the spawn fails and says so)");
        let cli = script(&d, "claude", "exit 0");
        // A temp directory can have a different spelling from the path the OS resolves (e.g. a Windows short name).
        let resolved = crate::plat::fs::canonicalize(&cli).unwrap();
        let expected = || {
            let meta = cli.metadata().unwrap();
            let mt = meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
            format!("{}|{mt}|{}", resolved.display(), meta.len())
        };
        let s1 = a.cli_stamp("claude");
        assert_eq!(s1, expected());
        assert_eq!(a.cli_stamp("claude"), s1, "an unchanged CLI stamps the same, so a live process is reused");
        std::fs::write(&cli, "#!/bin/sh\nexit 1 # updated in place by its installer\n").unwrap(); // an update: a different size (mtime may keep its second)
        let s2 = a.cli_stamp("claude");
        assert_ne!(s2, s1, "{s1} -> {s2}");
        assert_eq!(s2, expected());
        assert!(path_stamp(&d.join("nothing-here")).contains("nothing-here"), "a missing file still names its path");
    }
    #[test] fn a_cli_stamp_is_shared_by_two_spellings_of_the_standin_folder() {
        let d = dir("stamp-alias"); script(&d, "claude", "exit 0");
        let stamp = Cli::standin(&d).cli_stamp("claude");
        assert!(!stamp.is_empty());
        assert_eq!(Cli::standin(&d.join(".")).cli_stamp("claude"), stamp);
    }
    /// Windows: a stand-in folder with `claude.exe` (or `claude.cmd`) alone runs it, as a real install would be found.
    #[cfg(windows)]
    #[test] fn a_standin_exe_alone_is_runnable_on_windows() {
        let d = dir("res-exe"); std::fs::write(d.join("claude.exe"), "MZ").unwrap(); std::fs::write(d.join("codex.cmd"), "@echo off").unwrap(); let a = Cli::standin(&d);
        assert!(a.resolve("claude").unwrap().ends_with("claude.exe")); assert!(a.resolve("codex").unwrap().ends_with("codex.cmd")); assert!(a.resolve("grok").is_err());
    }
    fn mk(d: &Path) -> PathBuf { std::fs::create_dir_all(d).unwrap(); d.to_path_buf() }
    fn none(_: &str) -> Option<std::ffi::OsString> { None }
    /// Each agent's installer folder is looked in without any PATH naming it: grok's and opencode's (their installers only edit ~/.zshrc), pi's own
    /// and the node pi installs, bun's, nvm's and fnm's node bins.
    #[test] fn agents_in_their_installers_folders_are_found_without_a_path() {
        let h = dir("inst");
        for d in [".grok/bin", ".opencode/bin", ".pi/agent/bin", ".bun/bin", ".nvm/versions/node/v22.0.0/bin", ".local/share/fnm/node-versions/v23.1.0/installation/bin", ".local/share/pi-node/current/bin", ".local/bin", ".gemini/antigravity-cli/bin", ".claude/local"] { mk(&h.join(d)); }
        let u = usual_dirs_for(&h, false, false, &none);
        for d in [".grok/bin", ".opencode/bin", ".pi/agent/bin", ".bun/bin", ".nvm/versions/node/v22.0.0/bin", ".local/share/fnm/node-versions/v23.1.0/installation/bin", ".local/share/pi-node/current/bin", ".gemini/antigravity-cli/bin", ".claude/local"] { assert!(u.contains(&h.join(d)), "{d} in {u:?}") }
        assert!(u.iter().position(|d| d.ends_with("v22.0.0/bin")) < u.iter().position(|d| d.ends_with(".grok/bin")), "node before the agents");
        script(&h.join(".grok/bin"), "grok", "echo grok 1.0.77"); script(&h.join(".opencode/bin"), "opencode", "echo 2.3.0"); script(&h.join(".bun/bin"), "omp", "echo omp");
        // pi as its installer leaves it: ~/.local/bin/pi a relative symlink to ~/.pi/agent/bin/pi
        script(&h.join(".pi/agent/bin"), "pi", "echo 1.4.0"); crate::plat::fs::symlink("../../.pi/agent/bin/pi", h.join(".local/bin/pi")).unwrap();
        assert_eq!(find_in(&u, "grok", false), Some(h.join(".grok/bin/grok"))); assert_eq!(find_in(&u, "opencode", false), Some(h.join(".opencode/bin/opencode"))); assert_eq!(find_in(&u, "omp", false), Some(h.join(".bun/bin/omp")));
        let pi = find_in(&u, "pi", false).unwrap(); assert!(pi == h.join(".local/bin/pi") || pi == h.join(".pi/agent/bin/pi"), "{pi:?}");
        let mine: Vec<PathBuf> = u.iter().filter(|d| d.starts_with(&*h)).cloned().collect(); assert_eq!(find_in(&mine, "codex", false), None, "(a machine with codex in /usr/local/bin has it there)");
        // a version manager's own variables move its folder
        let alt = dir("inst-alt"); mk(&alt.join("versions/node/v20.0.0/bin")); mk(&alt.join("pnpm"));
        let env = |k: &str| match k { "NVM_DIR" => Some(alt.as_os_str().to_owned()), "PNPM_HOME" => Some(alt.join("pnpm").into_os_string()), _ => None };
        let u = usual_dirs_for(&h, false, false, &env); assert_eq!(u[0], alt.join("versions/node/v20.0.0/bin")); assert!(u.contains(&alt.join("pnpm")));
    }
    /// macOS: an app started from the Finder or the Dock has PATH /usr/bin:/bin:/usr/sbin:/sbin; homebrew's and the Library folders are looked in.
    #[test] fn macos_folders_are_looked_in() {
        let h = dir("mac"); for d in ["Library/pnpm", "Library/Application Support/fnm/node-versions/v24.1.0/installation/bin", ".grok/bin"] { mk(&h.join(d)); }
        let u = usual_dirs_for(&h, false, true, &none);
        for d in ["Library/pnpm", "Library/Application Support/fnm/node-versions/v24.1.0/installation/bin", ".grok/bin"] { assert!(u.contains(&h.join(d)), "{d} in {u:?}") }
        assert!(!usual_dirs_for(&h, false, false, &none).contains(&h.join("Library/pnpm")), "Library is macOS's");
    }
    /// Windows: npm's %APPDATA%\npm (its .cmd shims), nvm-windows' symlink, Program Files' node, scoop, winget, and the per-user agent folders.
    #[test] fn windows_folders_and_cmd_shims_are_found() {
        let h = dir("win"); let (roam, local, pf, nvm) = (h.join("AppData/Roaming"), h.join("AppData/Local"), h.join("PF"), h.join("nvm4w/nodejs"));
        for d in [roam.join("npm"), local.join("agy/bin"), local.join("Microsoft/WinGet/Links"), pf.join("nodejs"), nvm.clone(), h.join("scoop/shims"), h.join(".grok/bin"), h.join(".opencode/bin"), h.join(".pi/agent/bin"), h.join(".bun/bin"), h.join(".local/bin")] { mk(&d); }
        let env = |k: &str| match k { "APPDATA" => Some(roam.as_os_str().to_owned()), "LOCALAPPDATA" => Some(local.as_os_str().to_owned()), "ProgramFiles" => Some(pf.as_os_str().to_owned()), "NVM_SYMLINK" => Some(nvm.as_os_str().to_owned()), _ => None };
        let u = usual_dirs_for(&h, true, false, &env);
        for d in [roam.join("npm"), local.join("agy/bin"), local.join("Microsoft/WinGet/Links"), pf.join("nodejs"), nvm.clone(), h.join("scoop/shims"), h.join(".grok/bin"), h.join(".opencode/bin"), h.join(".pi/agent/bin"), h.join(".bun/bin")] { assert!(u.contains(&d), "{d:?} in {u:?}") }
        assert!(!u.iter().any(|d| d.starts_with("/usr") || d.starts_with("/opt")), "no Unix folders: {u:?}");
        std::fs::write(roam.join("npm/opencode.cmd"), "@echo off").unwrap(); std::fs::write(local.join("agy/bin/agy.exe"), "MZ").unwrap(); std::fs::write(h.join(".grok/bin/grok.exe"), "MZ").unwrap(); std::fs::write(h.join(".pi/agent/bin/pi.cmd"), "@echo off").unwrap();
        assert_eq!(find_in(&u, "opencode", true), Some(roam.join("npm/opencode.cmd"))); assert_eq!(find_in(&u, "agy", true), Some(local.join("agy/bin/agy.exe"))); assert_eq!(find_in(&u, "grok", true), Some(h.join(".grok/bin/grok.exe"))); assert_eq!(find_in(&u, "pi", true), Some(h.join(".pi/agent/bin/pi.cmd")));
        assert_eq!(find_in(&u, "opencode", false), None, "a .cmd is a program only on Windows");
    }
    #[test] fn windows_store_codex_resources_dir_points_to_app_resources() {
        let root = Path::new("C:/Program Files/WindowsApps/OpenAI.Codex_26.1120.6357.0_x64__2p2nqsd0c76g0");
        assert_eq!(store_codex_resources_dir(root), root.join("app").join("resources"));
    }
    #[test] fn windows_store_codex_fallback_respects_precedence_and_updates() {
        let h = dir("win-store");
        let npm = mk(&h.join("AppData/Roaming/npm"));
        let scoop = mk(&h.join("scoop/shims"));
        let agent_bin = mk(&h.join(".local/bin"));
        let store_v1 = mk(&store_codex_resources_dir(&h.join("WindowsApps/OpenAI.Codex_1.0.0.0_x64__2p2nqsd0c76g0")));
        let store_v2 = mk(&store_codex_resources_dir(&h.join("WindowsApps/OpenAI.Codex_2.0.0.0_x64__2p2nqsd0c76g0")));
        std::fs::write(store_v1.join("codex.exe"), "MZ").unwrap();
        std::fs::write(store_v2.join("codex.exe"), "MZ").unwrap();
        std::fs::write(store_v2.join("codex-code-mode-host.exe"), "MZ").unwrap();
        std::fs::write(store_v2.join("claude.exe"), "MZ").unwrap();

        // Store dirs are never baked into usual_dirs (keeping PATH, npm, scoop, winget, tools_dir and per-user agent dirs ahead of Store)
        assert!(!usual_dirs(&h).iter().any(|d| d.ends_with(Path::new("app").join("resources"))));

        // Explicit npm/scoop/per-user installs take precedence over Store fallback
        let npm_codex = npm.join("codex.cmd");
        std::fs::write(&npm_codex, "@echo off").unwrap();
        let base = vec![npm.clone(), scoop.clone(), agent_bin.clone()];
        assert_eq!(resolve_in(&base, "codex", true, &|| vec![store_v1.clone()]), Some(npm_codex.clone()));

        // Without an explicit install, Store fallback finds codex.exe dynamically (including after a version bump)
        std::fs::remove_file(&npm_codex).unwrap();
        assert_eq!(resolve_in(&base, "codex", true, &|| vec![store_v1.clone()]), Some(store_v1.join("codex.exe")));
        assert_eq!(resolve_in(&base, "codex", true, &|| vec![store_v2.clone()]), Some(store_v2.join("codex.exe")));
        // A later per-user install still beats the Store fallback
        let user_codex = agent_bin.join("codex.exe");
        std::fs::write(&user_codex, "MZ").unwrap();
        assert_eq!(resolve_in(&base, "codex", true, &|| vec![store_v2.clone()]), Some(user_codex));
        // Non-codex CLIs and non-Windows never use the Store codex fallback
        assert_eq!(resolve_in(&[npm.clone()], "claude", true, &|| vec![store_v2.clone()]), None);
        assert_eq!(resolve_in(&[npm.clone()], "codex", false, &|| vec![store_v2.clone()]), None);

        // effective_dirs appends updated Store dirs without duplicating existing ones so codex-code-mode-host.exe is on PATH
        let merged = effective_dirs(&base, vec![store_v2.clone(), store_v2.clone()]);
        assert_eq!(merged, vec![npm, scoop, agent_bin, store_v2.clone()]);
        assert_eq!(find_in(&merged, "codex-code-mode-host", true), Some(store_v2.join("codex-code-mode-host.exe")));
    }
    #[test] fn managed_codex_beats_older_external_path_and_preserves_newer_external() {
        let h = dir("win-managed-codex");
        let desktop = mk(&h.join("AppData/Local/OpenAI/Codex/bin/build123"));
        let npm = mk(&h.join("AppData/Roaming/npm"));
        let tools = mk(&h.join("AppData/Local/Backplane/tools/bin"));
        let desktop_codex = desktop.join("codex.exe");
        let npm_codex = npm.join("codex.cmd");
        let managed_codex = tools.join("codex.exe");
        std::fs::write(&desktop_codex, "MZ").unwrap();
        std::fs::write(desktop.join("codex-code-mode-host.exe"), "MZ").unwrap();
        std::fs::write(&npm_codex, "@echo off").unwrap();

        // Before Backplane installs managed Codex, external PATH entry wins as before
        let base_desktop = vec![desktop.clone(), tools.clone()];
        assert_eq!(
            resolve_in_with_managed(&base_desktop, "codex", true, Some(&tools), &|| vec![], &|_| None),
            Some(desktop_codex.clone()),
        );

        // Once Backplane installs managed Codex (0.170.0) while outdated Codex Desktop (0.167.0) stays on PATH,
        // managed Codex wins without requiring the user to edit Windows PATH.
        std::fs::write(&managed_codex, "MZ").unwrap();
        std::fs::write(tools.join("codex-code-mode-host.exe"), "MZ").unwrap();
        let ver_older_desktop = |p: &Path| {
            if p == managed_codex { Some(vec![0, 170, 0]) }
            else if p == desktop_codex { Some(vec![0, 167, 0]) }
            else { None }
        };
        assert_eq!(
            resolve_in_with_managed(&base_desktop, "codex", true, Some(&tools), &|| vec![], &ver_older_desktop),
            Some(managed_codex.clone()),
        );

        // Promoting tools_dir to the front of effective PATH ensures managed codex-code-mode-host.exe wins too
        let promoted = effective_dirs_with_front(Some(tools.clone()), &base_desktop, vec![]);
        assert_eq!(promoted, vec![tools.clone(), desktop.clone()]);
        assert_eq!(find_in(&promoted, "codex-code-mode-host", true), Some(tools.join("codex-code-mode-host.exe")));

        // Equal versions: Codex Desktop and Store (unupdatable) still yield to managed; normal npm stays on PATH
        let ver_equal = |_: &Path| Some(vec![0, 170, 0]);
        assert_eq!(
            resolve_in_with_managed(&base_desktop, "codex", true, Some(&tools), &|| vec![], &ver_equal),
            Some(managed_codex.clone()),
        );
        let store = mk(&store_codex_resources_dir(&h.join("WindowsApps/OpenAI.Codex_26.1120.6357.0_x64__2p2nqsd0c76g0")));
        std::fs::write(store.join("codex.exe"), "MZ").unwrap();
        let base_store = vec![store.clone(), tools.clone()];
        assert_eq!(
            resolve_in_with_managed(&base_store, "codex", true, Some(&tools), &|| vec![], &ver_equal),
            Some(managed_codex.clone()),
        );
        let base_npm = vec![npm.clone(), tools.clone()];
        assert_eq!(
            resolve_in_with_managed(&base_npm, "codex", true, Some(&tools), &|| vec![], &ver_equal),
            Some(npm_codex.clone()),
        );

        // If the user intentionally installs/updates an external CLI to a newer version, external wins
        let ver_newer_npm = |p: &Path| {
            if p == managed_codex { Some(vec![0, 170, 0]) }
            else if p == npm_codex { Some(vec![0, 180, 0]) }
            else { None }
        };
        assert_eq!(
            resolve_in_with_managed(&base_npm, "codex", true, Some(&tools), &|| vec![], &ver_newer_npm),
            Some(npm_codex.clone()),
        );

        // Unreadable external binary yields to readable managed binary; unreadable managed yields to readable external
        assert_eq!(
            resolve_in_with_managed(&base_npm, "codex", true, Some(&tools), &|| vec![], &|p| (p == managed_codex).then(|| vec![0, 170, 0])),
            Some(managed_codex.clone()),
        );
        assert_eq!(
            resolve_in_with_managed(&base_npm, "codex", true, Some(&tools), &|| vec![], &|p| (p == npm_codex).then(|| vec![0, 167, 0])),
            Some(npm_codex.clone()),
        );

        // Non-codex CLIs never prefer tools_dir over PATH
        std::fs::write(npm.join("claude.exe"), "MZ").unwrap();
        std::fs::write(tools.join("claude.exe"), "MZ").unwrap();
        assert_eq!(
            resolve_in_with_managed(&base_npm, "claude", true, Some(&tools), &|| vec![], &|_| Some(vec![9, 9, 9])),
            Some(npm.join("claude.exe")),
        );
    }
    #[cfg(unix)]
    #[test] fn probe_cli_version_reads_and_refreshes_when_binary_changes() {
        let d = dir("probe-ver");
        let bin = script(&d, "codex", "echo 'codex-cli 0.167.0-alpha.4.1'");
        wait_execs(&bin);
        assert_eq!(probe_cli_version(&bin, &[d.to_path_buf()], false), Some(vec![0, 167, 0]));
        // Updating the binary changes path_stamp (size) and invalidates the cached version
        script(&d, "codex", "echo 'codex-cli 0.170.0' # updated binary");
        wait_execs(&bin);
        assert_eq!(probe_cli_version(&bin, &[d.to_path_buf()], false), Some(vec![0, 170, 0]));
        // A transient probe failure must not be cached permanently
        let ready = d.join("ready");
        let flaky = script(&d, "codex-flaky", &format!("[ -f '{}' ] && echo 'codex-cli 0.180.0' || exit 1", ready.display()));
        wait_execs(&flaky);
        assert_eq!(probe_cli_version(&flaky, &[d.to_path_buf()], false), None);
        std::fs::write(&ready, "1").unwrap();
        assert_eq!(probe_cli_version(&flaky, &[d.to_path_buf()], false), Some(vec![0, 180, 0]));
    }
    #[cfg(windows)]
    #[test] fn windows_store_package_lookup_runs_unprivileged() {
        assert!(windows_store_package_roots("NonExistent.BackplaneTest_0000000000000").is_empty());
        for d in windows_store_codex_dirs() {
            assert!(d.ends_with(Path::new("app").join("resources")), "{d:?}");
            assert!(d.is_dir(), "{d:?}");
        }
    }
    #[test] fn the_path_is_read_between_its_marks() {
        assert_eq!(marked_path("Welcome!\n__BP_PATH__/a:/b__BP_END__\nbye\n"), Some("/a:/b"));
        assert_eq!(marked_path("__BP_PATH__/a"), None, "not finished yet"); assert_eq!(marked_path("__BP_PATH____BP_END__"), None); assert_eq!(marked_path("nothing"), None);
    }
    /// The PATH an installer adds in the interactive rc file (zsh's ~/.zshrc) is read; a shell whose interactive start hangs is asked again as a plain login shell.
    #[cfg(unix)]
    #[test] fn the_login_shells_path_includes_what_its_interactive_rc_adds() {
        let h = dir("shell");
        // a stand-in shell: interactive (-ilc) it reads "rc" (prints a greeting, adds .grok/bin, or hangs when told to), then runs the command
        let sh = script(&h, "fakesh", "case \"$1\" in -ilc) echo hello from rc; [ -f \"$HOME/hang\" ] && sleep 30; PATH=\"$HOME/.grok/bin:$PATH\";; esac\nPATH=\"$HOME/.login/bin:$PATH\"\nexport PATH\neval \"$2\"");
        // "Text file busy": the script written a moment ago can still be open for writing in a child another test thread just forked, and then the probe gets no PATH
        // at all (a full --all-targets run under load, once). Wait until it execs, as a_launcher_that_needs_node_answers_with_the_agents_path does.
        wait_execs(&sh);
        let got = shell_path_dirs(sh.to_str().unwrap(), Some(&h), 5);
        assert_eq!(got[..2], [h.join(".login/bin"), h.join(".grok/bin")], "{got:?}");
        std::fs::write(h.join("hang"), "").unwrap(); let t = std::time::Instant::now();
        let got = shell_path_dirs(sh.to_str().unwrap(), Some(&h), 1);
        assert_eq!(got[0], h.join(".login/bin"), "{got:?}"); assert!(!got.contains(&h.join(".grok/bin"))); assert!(t.elapsed() < std::time::Duration::from_secs(5), "the hung shell was ended: {:?}", t.elapsed());
        assert!(shell_path_dirs(h.join("no-such-shell").to_str().unwrap(), None, 1).is_empty());
    }
    /// A probe runs with the turn's PATH: pi's launcher (a sh script that execs a `#!/usr/bin/env node` one) answers --version only when node is on it.
    #[cfg(unix)]
    #[test] fn a_launcher_that_needs_node_answers_with_the_agents_path() {
        let d = dir("pi-node"); script(&d, "fakenode-bp", "echo 1.4.0"); let real = d.join("pi-real"); std::fs::write(&real, "#!/usr/bin/env fakenode-bp\n").unwrap();
        { use crate::plat::fs::PermissionsExt; std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        let pi = script(&d, "pi", &format!("exec {} \"$@\"", real.display()));
        // "Text file busy": a script written a moment ago is still open for writing in a child another test thread just forked (until that child's exec); the launcher chain would
        // fail with 126 instead of the 127 or the version this test is about. Wait until each one execs (whatever it then answers), as stepglb.rs and kipc.rs do.
        for f in [d.join("fakenode-bp"), real.clone(), pi.clone()] { wait_execs(&f) }
        let run = |path: Option<std::ffi::OsString>| { let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, &pi); c.arg("--version").env_clear(); if let Some(p) = path { c.env("PATH", p); } else { c.env("PATH", "/usr/bin:/bin"); }
            c.output().ok().map(|o| (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())) };
        let bare = run(None); assert_ne!(bare.as_ref().unwrap().0, 0, "without node: {bare:?}");
        assert!(crate::settings::models_probe::version_or_why(&pi, bare).contains("--version failed: exit 127"), "found but failing is said, not taken for not installed");
        let with = run(Cli::standin(&d).child_path()); assert_eq!(crate::settings::models_probe::version_or_why(&pi, with), "1.4.0");
    }
    #[test] fn a_version_is_its_first_line_or_why_there_is_none() {
        use crate::settings::models_probe::version_or_why; let p = Path::new("/x/pi");
        assert_eq!(version_or_why(p, Some((0, "\npi 1.4.0\nmore".into(), String::new()))), "pi 1.4.0");
        assert_eq!(version_or_why(p, Some((0, String::new(), "1.4.0\n".into()))), "1.4.0", "on stderr");
        assert_eq!(version_or_why(p, Some((127, String::new(), "env: 'node': No such file or directory\n".into()))), "/x/pi (--version failed: exit 127: env: 'node': No such file or directory)");
        assert_eq!(version_or_why(p, None), "/x/pi (--version failed: it did not start or answer in time)");
    }
    #[test] fn a_copy_of_a_log_without_standins_runs_nothing() { let a = Cli { dir: None, copy: true }; assert!(a.resolve("claude").unwrap_err().contains("refused")); }

    #[tokio::test] async fn what_the_hub_passes_a_codex_child_is_kept() {
        let d = dir("passkey"); script(&d, "codex", "echo \"key=${OPENAI_API_KEY:-none} base=${OPENAI_BASE_URL:-none}\"");
        let env = [("OPENAI_API_KEY".to_string(), "sk-x".to_string()), ("OPENAI_BASE_URL".to_string(), "https://proxy.example.invalid/v1".to_string())];
        for standin in [None, Some(d.path())] {
            let mut p = spawn(&d.join("codex"), &[], &d, standin, &env).unwrap(); drop(p.input);
            assert_eq!(p.lines.recv().await.unwrap(), "key=sk-x base=https://proxy.example.invalid/v1", "passed by the hub: kept ({standin:?})");
        }
    }
    /// The child half of the two tests below: a hub process with an OPENAI_API_KEY and a base URL in its own environment (a user's, or a
    /// lane's shell) starts a Codex, as a person's hub (`BP_KEY_PROBE=user`, no stand-in folder) or a test hub (`test`, the stand-in folder).
    #[tokio::test] async fn key_probe() {
        let Ok(mode) = std::env::var("BP_KEY_PROBE") else { return };
        let d = dir("keyprobe"); script(&d, "codex", "echo \"key=${OPENAI_API_KEY:-none} cx=${CODEX_API_KEY:-none} base=${OPENAI_BASE_URL:-none}\"");
        let standin = if mode == "test" { Some(d.path()) } else { None };
        let mut p = spawn(&d.join("codex"), &[], &d, standin, &[]).unwrap(); drop(p.input);
        println!("KEYPROBE {}", p.lines.recv().await.unwrap());
    }
    fn key_probe_run(mode: &str) -> String {
        let me = std::env::current_exe().unwrap();
        let o = std::process::Command::new(me).args(["agents::proc::tests::key_probe", "--exact", "--nocapture", "--test-threads=1"]).env("BP_KEY_PROBE", mode)
            .env("OPENAI_API_KEY", "sk-users-own").env("CODEX_API_KEY", "sk-users-own").env("OPENAI_BASE_URL", "https://my-azure.example.invalid/openai").env_remove("BACKPLANE_AGENTS").output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).to_string();
        assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
        out.lines().find_map(|l| l.split_once("KEYPROBE ").map(|(_, r)| r)).unwrap_or_else(|| panic!("the probe ran: {out}")).to_string()
    }
    #[test] fn a_users_openai_key_reaches_codex_in_a_normal_hub() {
        assert_eq!(key_probe_run("user"), "key=sk-users-own cx=sk-users-own base=https://my-azure.example.invalid/openai", "a user's own key and base URL reach their Codex as before");
    }
    #[test] fn a_test_hubs_codex_does_not_inherit_the_lanes_key() {
        assert_eq!(key_probe_run("test"), "key=none cx=none base=none", "a hub on stand-in agents: the shell's paid key stays out of Codex (#1321)");
    }
    #[tokio::test] async fn lines_in_lines_out_and_the_exit_is_reaped() {
        let d = dir("io"); script(&d, "echoer", "while read l; do echo \"got:$l\"; done; exit 3");
        let mut p = spawn(&d.join("echoer"), &[], &d, None, &[]).unwrap();
        p.input.send("a".into()).await.unwrap(); p.input.send("b".into()).await.unwrap();
        assert_eq!(p.lines.recv().await.unwrap(), "got:a"); assert_eq!(p.lines.recv().await.unwrap(), "got:b");
        drop(p.input);
        let e = tokio::time::timeout(std::time::Duration::from_secs(5), p.exit).await.unwrap().unwrap();
        assert_eq!(e.code, Some(3)); assert!(p.lines.recv().await.is_none());
        assert!(!alive(p.pid));
    }
    #[tokio::test] async fn terminate_kills_the_whole_group_and_leaves_no_zombie() {
        let d = dir("grp"); script(&d, "tree", "sleep 60 &\necho $!\nwait");
        let mut p = spawn(&d.join("tree"), &[], &d, None, &[]).unwrap();
        let kid: u32 = p.lines.recv().await.unwrap().trim().parse().unwrap(); assert!(alive(kid));
        terminate(p.pid, std::time::Duration::from_secs(1));
        let e = tokio::time::timeout(std::time::Duration::from_secs(5), p.exit).await.unwrap().unwrap();
        assert!(e.signal.is_some() || e.code.is_some());
        for _ in 0..50 { if !alive(kid) { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
        assert!(!alive(kid), "the child's own child outlived it"); assert!(!alive(p.pid));
    }
    #[cfg(unix)]
    #[tokio::test] async fn terminate_and_wait_waits_for_clean_sigterm_exit() {
        let d = dir("wait-term");
        let cleaned = d.join("cleaned");
        let sh = script(
            &d,
            "polite",
            &format!(
                "trap 'sleep 0.15; echo done > \"{}\"; exit 0' TERM\necho ready\nwhile :; do sleep 0.05; done",
                cleaned.display()
            ),
        );
        let mut p = spawn(&sh, &[], &d, None, &[]).unwrap();
        assert_eq!(p.lines.recv().await.unwrap(), "ready");
        let t0 = std::time::Instant::now();
        let exited = terminate_and_wait(p.pid, Some(p.exit), std::time::Duration::from_secs(2)).await;
        assert!(exited, "expected clean exit before grace");
        assert_eq!(std::fs::read_to_string(&cleaned).unwrap_or_default().trim(), "done", "SIGTERM cleanup must finish before terminate_and_wait returns");
        assert!(!alive(p.pid), "process must be reaped");
        assert!(t0.elapsed() < std::time::Duration::from_millis(1500), "must return promptly once reaped, not wait out full grace: {:?}", t0.elapsed());
    }
    #[cfg(unix)]
    #[tokio::test] async fn terminate_and_wait_escalates_to_sigkill_after_grace() {
        let d = dir("wait-kill");
        let sh = script(&d, "stubborn", "trap '' TERM\necho ready\nwhile :; do sleep 0.05; done");
        let mut p = spawn(&sh, &[], &d, None, &[]).unwrap();
        assert_eq!(p.lines.recv().await.unwrap(), "ready");
        let t0 = std::time::Instant::now();
        let exited = terminate_and_wait(p.pid, Some(p.exit), std::time::Duration::from_millis(250)).await;
        assert!(exited, "expected SIGKILL escalation and reap");
        assert!(t0.elapsed() >= std::time::Duration::from_millis(200), "must observe grace window before SIGKILL: {:?}", t0.elapsed());
        assert!(t0.elapsed() < std::time::Duration::from_secs(2), "must not hang past SIGKILL: {:?}", t0.elapsed());
        assert!(!alive(p.pid), "process must be gone");
    }
    #[tokio::test] async fn begin_terminate_skips_signaling_already_exited_process() {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Exit { code: Some(0), signal: None, stderr: String::new() });
        let t0 = std::time::Instant::now();
        let exited = begin_terminate(u32::MAX - 9, Some(rx), std::time::Duration::from_secs(2)).wait().await;
        assert!(exited, "already-resolved exit returns true immediately");
        assert!(t0.elapsed() < std::time::Duration::from_millis(100));
        // Unwatched PID with no exit receiver returns immediately without signaling
        assert!(begin_terminate(u32::MAX - 9, None, std::time::Duration::from_secs(2)).wait().await);
    }
    #[cfg(unix)]
    #[tokio::test] async fn stopping_drop_still_escalates_to_sigkill_after_grace() {
        let d = dir("wait-drop");
        let sh = script(&d, "stubborn", "trap '' TERM\necho ready\nwhile :; do sleep 0.05; done");
        let mut p = spawn(&sh, &[], &d, None, &[]).unwrap();
        assert_eq!(p.lines.recv().await.unwrap(), "ready");
        let pid = p.pid;
        // Dropping `Stopping` without calling `wait` must still schedule the SIGKILL fallback.
        drop(begin_terminate(pid, Some(p.exit), std::time::Duration::from_millis(200)));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while alive(pid) && std::time::Instant::now() < end {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(!alive(pid), "dropped Stopping handle failed to SIGKILL stubborn child");
    }
    /// A group whose leader prints "ready" once its TERM trap is set; a thread reaps it (in the hub the reaper is never the agents' parent, so it never holds a zombie).
    #[cfg(unix)]
    fn group(d: &Path, name: &str, body: &str) -> u32 {
        use std::io::BufRead;
        let p = script(d, name, body);
        // the script written a moment ago can still be open for writing in a child another test thread forked (Text file busy, #1391): its spawn is tried again
        // until that child execs, as the other stand-ins here do (5954ec0e17, c0c2a259f9)
        let t = std::time::Instant::now();
        let mut ch = loop {
            let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, &p); c.stdout(Stdio::piped()).stdin(Stdio::null()); crate::plat::proc::own_group(&mut c);
            match c.spawn() {
                Err(e) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY) && t.elapsed() < std::time::Duration::from_secs(120) => std::thread::sleep(std::time::Duration::from_millis(25)),
                r => break r.unwrap(),
            }
        };
        let pid = ch.id();
        let mut l = String::new(); std::io::BufReader::new(ch.stdout.take().unwrap()).read_line(&mut l).unwrap(); assert_eq!(l.trim(), "ready");
        std::thread::spawn(move || { let _ = ch.wait(); });
        pid
    }
    #[cfg(unix)]
    #[test] fn the_reaper_asks_with_term_first_so_an_agent_can_clean_up() { // #1109: a CLI mid-refresh gets to remove its lock
        let d = dir("reap-term"); let out = d.join("cleaned");
        let pid = group(&d, "polite", &format!("trap 'echo done > \"{}\"; exit 0' TERM\necho ready\nwhile :; do sleep 0.05; done", out.display()));
        let t = std::time::Instant::now();
        assert_eq!(end_groups(&[pid as i32], std::time::Duration::from_secs(5)), 0, "it ended on TERM, no KILL was needed");
        assert!(t.elapsed() < std::time::Duration::from_secs(4), "the reaper does not sit out the whole grace once the group is gone");
        assert_eq!(std::fs::read_to_string(&out).unwrap_or_default().trim(), "done", "its TERM handler ran");
        assert!(!crate::plat::proc::group_alive(pid));
    }
    #[cfg(unix)]
    #[test] fn the_reaper_kills_what_is_left_after_the_grace() {
        let d = dir("reap-kill");
        let pid = group(&d, "stubborn", "trap '' TERM\necho ready\nwhile :; do sleep 0.05; done");
        let t = std::time::Instant::now();
        assert_eq!(end_groups(&[pid as i32, 0, 1, -5], std::time::Duration::from_millis(300)), 1, "one group needed the KILL; 0, 1 and negatives are never signalled");
        assert!(t.elapsed() >= std::time::Duration::from_millis(300), "it waited the grace");
        for _ in 0..50 { if !crate::plat::proc::group_alive(pid) { break } std::thread::sleep(std::time::Duration::from_millis(50)) }
        assert!(!crate::plat::proc::group_alive(pid), "nothing of the group is left");
    }
    #[tokio::test] async fn an_overlong_line_is_cut_not_buffered_whole() {
        let data = format!("{}\nshort\n", "x".repeat(5000)); let mut r = BufReader::new(data.as_bytes());
        assert_eq!(read_capped(&mut r, 100).await.unwrap().unwrap().len(), 100); assert_eq!(read_capped(&mut r, 100).await.unwrap().unwrap(), "short"); assert!(read_capped(&mut r, 100).await.unwrap().is_none());
    }
    #[tokio::test] async fn a_full_stdin_queue_is_a_refusal_not_a_stall() {
        let d = dir("full"); script(&d, "deaf", "sleep 30"); let p = spawn(&d.join("deaf"), &[], &d, None, &[]).unwrap();
        let mut refused = false; for i in 0..(IN_QUEUE * 4) { if p.input.try_send("y".repeat(60_000) + &i.to_string()).is_err() { refused = true; break } }
        assert!(refused); terminate(p.pid, std::time::Duration::from_millis(100));
    }

    // ---- Windows: npm shims, launchers and the files an agent reads (the --mcp-config loss, Nov 16) ----
    /// npm 11's shims, as `npm i -g @anthropic-ai/claude-code` and `@openai/codex` write them on Windows (bp-win, Nov 16).
    pub const NPM_CLAUDE_CMD: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe\"   %*\r\n";
    pub const NPM_CODEX_CMD: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n";
    pub const NPM_SH: &str = "#!/bin/sh\nbasedir=$(dirname \"$(echo \"$0\" | sed -e 's,\\\\,/,g')\")\n\ncase `uname` in\n    *CYGWIN*|*MINGW*|*MSYS*)\n        if command -v cygpath > /dev/null 2>&1; then\n            basedir=`cygpath -w \"$basedir\"`\n        fi\n    ;;\nesac\n\nexec \"$basedir/node_modules/@anthropic-ai/claude-code/bin/claude.exe\"   \"$@\"\n";
    fn touch(f: &Path) { std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f, "x").unwrap() }
    /// An npm install of `cli` in `d`: its three shims and what they start.
    pub fn npm_install(d: &Path, cli: &str) -> PathBuf {
        let (cmd, target) = match cli { "codex" => (NPM_CODEX_CMD.to_string(), "node_modules/@openai/codex/bin/codex.js".to_string()), "claude" => (NPM_CLAUDE_CMD.to_string(), "node_modules/@anthropic-ai/claude-code/bin/claude.exe".to_string()),
            other => (NPM_CODEX_CMD.replace("@openai\\codex\\bin\\codex.js", &format!("{other}\\bin\\{other}.js")), format!("node_modules/{other}/bin/{other}.js")) };
        std::fs::create_dir_all(d).unwrap(); std::fs::write(d.join(format!("{cli}.cmd")), cmd).unwrap(); std::fs::write(d.join(cli), NPM_SH.replace("@anthropic-ai/claude-code/bin/claude.exe", &target["node_modules/".len()..])).unwrap(); std::fs::write(d.join(format!("{cli}.ps1")), "#").unwrap();
        // joined a part at a time: the path `unshim` gives is the .cmd's, "\\" between every part on Windows
        let t = target.split('/').fold(d.to_path_buf(), |p, c| p.join(c)); touch(&t); t
    }
    #[test] fn an_npm_shim_is_resolved_to_what_it_starts() {
        let d = dir("npm"); let node = d.join("bin/node.exe"); touch(&node); let n = || Some(node.clone());
        let claude = npm_install(&d, "claude"); let codex = npm_install(&d, "codex");
        // both of npm's forms, from the .cmd and from the extensionless sh shim `find_in` takes first
        for p in [d.join("claude.cmd"), d.join("claude")] { assert_eq!(unshim(&p, &n), Some((claude.clone(), vec![])), "{p:?}") }
        for p in [d.join("codex.cmd"), d.join("codex")] { assert_eq!(unshim(&p, &n), Some((node.clone(), vec![codex.to_string_lossy().into_owned()])), "{p:?}") }
        assert_eq!(find_in(&[d.to_path_buf()], "claude", true), Some(d.join("claude")), "the sh shim is what is found");
        // node beside the shim comes first
        touch(&d.join("node.exe")); assert_eq!(unshim(&d.join("codex.cmd"), &n).unwrap().0, d.join("node.exe")); std::fs::remove_file(d.join("node.exe")).unwrap();
        // cmd-shim's older form
        let old = "@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n) ELSE (\r\n  @SETLOCAL\r\n  @SET PATHEXT=%PATHEXT:;.JS;=;%\r\n  node  \"%~dp0\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n)\r\n";
        assert_eq!(cmd_target(old, &d, &n), Some((node.clone(), vec![codex.to_string_lossy().into_owned()])));
        // not npm's: another program, another variable, a target not there, output redirected, no node
        assert_eq!(cmd_target("@echo off\r\nbun \"%~dp0\\standin.ts\" %*\r\n", &d, &n), None);
        assert_eq!(cmd_target("\"%MYTOOL%\\x.exe\" %*", &d, &n), None);
        assert_eq!(cmd_target("\"%dp0%\\nothing\\here.exe\" %*", &d, &n), None);
        assert_eq!(cmd_target("\"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe\" %* > log.txt", &d, &n), None);
        assert_eq!(cmd_target(NPM_CODEX_CMD, &d, &|| None), None);
        assert_eq!(unshim(&claude, &n), None, "an exe is itself");
        let lone = dir("npm-lone"); std::fs::write(lone.join("pi"), "#!/bin/sh\nexec node x \"$@\"\n").unwrap(); assert_eq!(unshim(&lone.join("pi"), &n), None, "a sh script with no .cmd beside it");
    }
    #[test] fn what_a_launcher_cannot_carry_is_refused_not_mangled() {
        let json = r#"{"mcpServers":{"backplane":{"type":"http","url":"http://127.0.0.1:1/mcp?t=a&g=b"}}}"#.to_string();
        assert!(carries(Launcher::Batch, &["--mcp-config".into(), json.clone(), "a%b".into(), "x&y".into(), "C:\\x\\".into(), "".into()]).is_ok(), "cmd.exe carries quotes, %, & and the rest (bp-win)");
        let e = carries(Launcher::Sh, &["--mcp-config".into(), json.clone()]).unwrap_err(); assert!(e.contains("argument 2 of 2") && e.contains("Git's sh") && !e.contains("127.0.0.1"), "{e}");
        assert!(carries(Launcher::Sh, &["/k".into()]).is_err() && carries(Launcher::Batch, &["a\nb".into()]).is_err());
        assert!(carries(Launcher::Batch, &["x".repeat(BATCH_LINE)]).unwrap_err().contains("longer than cmd.exe takes"));
        let d = dir("plan"); let bat = d.join("mine.cmd"); std::fs::write(&bat, "@echo off\r\nbun \"%~dp0\\s.ts\" %*\r\n").unwrap();
        let e = plan(&bat, &["a\nb".into()], true, &|| None).unwrap_err(); assert!(e.contains("mine.cmd is a batch launcher") && e.contains("argument 1"), "{e}");
        assert_eq!(plan(&bat, &["--mcp-config".into(), json.clone()], true, &|| None).unwrap(), (bat.clone(), vec![]));
        assert_eq!(plan(&bat, &["a\nb".into()], false, &|| None).unwrap(), (bat.clone(), vec![]), "elsewhere nothing changes");
        // a stand-in that is a sh script is the agent itself: started through bp-sh it gets a `"` or a leading `/` as given; a real sh launcher is still refused
        let sh = d.join("standin"); std::fs::write(&sh, "#!/bin/sh\n").unwrap(); let hard: Vec<String> = vec!["-c".into(), "k=\"v\"".into(), "/omp/s".into()];
        assert!(plan(&sh, &hard, true, &|| None).is_err()); assert_eq!(plan_for(&sh, &hard, true, &|| None, true).unwrap(), (sh.clone(), vec![]));
        assert!(is_standin(&sh, &d) && !is_standin(&sh, &d.join("nope")));
    }
    #[test] fn a_run_file_is_private_and_goes_with_its_process() {
        let d = dir("runfile"); let r = RunFile::private(&d.join("secrets/run"), "t-1.mcp.json", "{\"k\":1}").unwrap(); let f = r.path().to_path_buf();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{\"k\":1}");
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600); assert_eq!(std::fs::metadata(d.join("secrets/run")).unwrap().permissions().mode() & 0o777, 0o700); }
        drop(r); assert!(!f.exists());
        // a hub killed with its agent leaves its file: the next hub's start removes it
        let left = RunFile::private(&run_dir(&d), "t-2.mcp.json", "{}").unwrap(); let lf = left.path().to_path_buf(); std::mem::forget(left);
        assert!(lf.exists()); assert_eq!(clear_run_files(&d), 1); assert!(!lf.exists()); assert_eq!(clear_run_files(&d.join("none")), 0);
    }
    /// Every provider's command line on Windows rules, its CLI installed through npm: what runs is the CLI's own program (or node with its script),
    /// never cmd.exe or sh; and Claude's, Grok's, Muse's, OpenCode's, Pi's and Oh My Pi's carry through any launcher (a person's own .cmd). Codex's
    /// cannot (its instructions are ~20k characters of `-c developer_instructions=...` and the message is an argument): through a launcher that is
    /// not npm's it is refused with why (`plan`), never started without them.
    #[tokio::test] async fn every_providers_command_line_reaches_its_agent_on_windows() {
        use crate::agents::{providers, rules};
        let d = dir("argv-win"); let home = d.join("home"); std::fs::create_dir_all(&home).unwrap(); let node = d.join("node/node.exe"); touch(&node); let n = || Some(node.clone());
        let prompt = "You are in Backplane.\nUse \"kicad_edit\" for 100% of edits & keep C:\\Users\\x\\.\n".repeat(200);
        let text = "Route \"VBUS\"\nthen 50% & <check>";
        let url = "http://127.0.0.1:41231/mcp/t1-2?token=abc&gen=1";
        let mcp = crate::mcpx::svc::Launch { claude: rules::mcp_config(url), acp: serde_json::json!([{"name":"backplane","type":"http","url":url,"headers":[]}]), ..Default::default() };
        let a = providers::TurnIn { thread: "t1-2".into(), cwd: d.to_string_lossy().into(), home: home.to_string_lossy().into(), model: "m".into(), session: "s-1".into(), runtime: "auto".into(), interaction: "default".into(), effort: "high".into(), think: true,
            text: text.into(), images: vec![], prompt: prompt.clone(), mcp_url: url.into(), pcbparts_url: crate::mcpx::gen::PCBPARTS.into(), gen: "1".into(), settings: vec![], mcp, ..Default::default() };
        // Claude: inline instructions and MCP config go to files, as the actor does on Windows
        let dirs = vec!["C:\\Users\\x\\kistack".to_string()];
        let mut ca = rules::claude_args(&rules::ArgsIn { model: "opus", session: "s", runtime: "auto", interaction: "default", prompt: &prompt, dirs: &dirs, effort: "high", think: true, plugins: &dirs, mcp_url: url, mcp_json: &a.mcp.claude, disallowed: &["mcp__x__y".to_string()], speed: "" });
        rules::prompt_to_file(&mut ca, &home.join("prompts/t1-2.md")).unwrap();
        let f = rules::mcp_to_file(&mut ca, &home.join("secrets/run"), "t1-2-1.mcp.json").unwrap().expect("moved");
        let i = ca.iter().position(|x| x == "--mcp-config").unwrap(); assert_eq!(ca[i + 1], f.path().to_string_lossy());
        let g = rules::json_to_file(&mut ca, "--settings", &home.join("secrets/run"), "t1-2-1.settings.json").unwrap().expect("moved");
        assert_eq!(std::fs::read_to_string(g.path()).unwrap(), r#"{"fastMode":false}"#, "Claude's settings go to a file too");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(f.path()).unwrap()).unwrap()["mcpServers"]["backplane"]["url"], url, "Claude reads the same config from the file");
        let mut lines: Vec<(&str, Vec<String>)> = vec![("claude", ca)];
        for p in ["codex", "grok", "muse", "opencode", "pi", "omp"] {
            let mut made = providers::driver(p).unwrap_or_else(|| panic!("{p}"));
            made.driver.prepare(&a).unwrap_or_else(|e| panic!("{p} prepare: {e}"));
            let v = made.driver.argv(&a);
            lines.push((made.cli, v));
        }
        for (cli, v) in &lines {
            let bin = d.join(format!("npm-{cli}")); let target = npm_install(&bin, cli);
            for found in [bin.join(cli), bin.join(format!("{cli}.cmd"))] {
                let (prog, pre) = plan(&found, v, true, &n).unwrap_or_else(|e| panic!("{cli}: {e}"));
                assert!(launcher(&prog).is_none(), "{cli} runs {prog:?}, not through cmd.exe or sh");
                assert!(prog == target || (prog == node && pre == vec![target.to_string_lossy().into_owned()]), "{cli}: {prog:?} {pre:?}");
            }
            let own = d.join(format!("own-{cli}.cmd")); std::fs::write(&own, "@echo off\r\nbun \"%~dp0\\s.ts\" %*\r\n").unwrap();
            plan(&own, v, true, &n).unwrap_or_else(|e| panic!("{cli}: {e}"));
            let win: Vec<String> = v.iter().map(|x| x.replace(&*d.to_string_lossy(), "C:\\Users\\x")).collect(); // this test's folders as Windows has them (a `/` path is Unix's)
            for l in [Launcher::Batch, Launcher::Sh] { carries(l, &win).unwrap_or_else(|e| panic!("{cli} through {l:?}: {e}")) }
            check_cmdline(&own, &[], &win, true).unwrap_or_else(|e| panic!("{cli} cmdline guard: {e}"));
        }
        // Guard refuses oversized command lines before CreateProcess on Windows
        let huge = vec!["x".repeat(WIN_CMDLINE_GUARD + 100)];
        assert!(check_cmdline(&d.join("codex.exe"), &[], &huge, true).is_err(), "oversized argv refused on Windows");
        assert!(check_cmdline(&d.join("codex"), &[], &huge, false).is_ok(), "non-Windows logs and allows");
    }
    /// Every provider (claude, codex, antigravity CLI & pinned, grok, muse, opencode, pi, omp) and one-shot runner
    /// stays far below Windows' 32,767-char CreateProcess limit even with a 200K-char handoff and 40K system prompt,
    /// preserves the full context intact, and cleans up every private per-turn RunFile on exit.
    #[test] fn all_providers_stay_off_argv_for_200k_handoff_on_windows() {
        use crate::agents::{providers::{self, Driver}, rules, textgen};
        let d = dir("argv-200k-all"); let home = d.join("home"); std::fs::create_dir_all(&home).unwrap();
        let prompt = format!("SYS_CANARY_START\n{}\nSYS_CANARY_END", "System rule line for Backplane.\n".repeat(1300));
        let text = format!("HANDOFF_CANARY_START\n{}\nHANDOFF_CANARY_END", "Conversation turn detail line.\n".repeat(6600));
        assert!(prompt.len() > 40_000 && text.len() > 200_000, "prompt={} text={}", prompt.len(), text.len());
        let url = "http://127.0.0.1:41231/mcp/t1.1?k=SECRETTOKEN";
        let mcp = crate::mcpx::svc::Launch { claude: rules::mcp_config(url), acp: serde_json::json!([{"name":"backplane","type":"http","url":url,"headers":[]}]), ..Default::default() };
        let a = providers::TurnIn { thread: "t1".into(), cwd: d.to_string_lossy().into(), home: home.to_string_lossy().into(), model: "m".into(), session: "s-1".into(), runtime: "auto".into(), interaction: "default".into(), effort: "high".into(), think: true,
            text: text.clone(), images: vec![], prompt: prompt.clone(), mcp_url: url.into(), pcbparts_url: crate::mcpx::gen::PCBPARTS.into(), gen: "1".into(), settings: vec![], mcp, codex_home: d.join("codex-home").to_string_lossy().into(), ..Default::default() };
        let check = |name: &str, prog: &str, argv: &[String]| {
            let len = check_cmdline(Path::new(prog), &[], argv, true).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(len < 2000, "{name}: argv unexpectedly long ({len} chars): {argv:?}");
            assert!(!argv.iter().any(|x| x.contains("SYS_CANARY_START") || x.contains("HANDOFF_CANARY_START") || x.contains("SECRETTOKEN")), "{name}: variable/secret content leaked onto argv");
        };
        // 1. Claude (live session + one-shot)
        let dirs = vec!["C:\\Users\\x\\kistack".to_string()];
        let mut ca = rules::claude_args(&rules::ArgsIn { model: "opus", session: "s", runtime: "auto", interaction: "default", prompt: &prompt, dirs: &dirs, effort: "high", think: true, plugins: &dirs, mcp_url: url, mcp_json: &a.mcp.claude, disallowed: &[], speed: "" });
        let rdir = run_dir(&home);
        let cf_mcp = rules::mcp_to_file(&mut ca, &rdir, "c.mcp.json").unwrap().unwrap();
        let cf_prompt = rules::prompt_to_run_file(&mut ca, &rdir, "c.prompt.md").unwrap().unwrap();
        let cf_set = rules::json_to_file(&mut ca, "--settings", &rdir, "c.settings.json").unwrap().unwrap();
        check("claude", "C:\\Users\\x\\claude.exe", &ca);
        assert_eq!(std::fs::read_to_string(cf_prompt.path()).unwrap(), prompt, "claude prompt intact");
        let (p1, p2, p3) = (cf_mcp.path().to_path_buf(), cf_prompt.path().to_path_buf(), cf_set.path().to_path_buf());
        drop((cf_mcp, cf_prompt, cf_set));
        assert!(!p1.exists() && !p2.exists() && !p3.exists(), "claude run files removed on drop");
        let mut os_c = textgen::args("claude", "haiku", &prompt);
        let os_cf = rules::system_prompt_to_run_file(&mut os_c, &rdir, "os.system.md").unwrap().unwrap();
        check("claude-oneshot", "C:\\Users\\x\\claude.exe", &os_c);
        assert_eq!(std::fs::read_to_string(os_cf.path()).unwrap(), prompt);
        let osp = os_cf.path().to_path_buf(); drop(os_cf); assert!(!osp.exists());
        // 2. Codex (turn + one-shot)
        let mut cx = providers::codex::CodexDriver::new();
        cx.prepare(&a).unwrap();
        let cx_argv = cx.argv(&a);
        check("codex", "C:\\Users\\x\\codex.exe", &cx_argv);
        assert_eq!(cx.start(&a), vec![text.clone()], "codex full 200K handoff on stdin");
        let cx_files = cx.take_files(); assert_eq!(cx_files.len(), 1);
        let cx_p = cx_files[0].path().to_path_buf();
        assert!(std::fs::read_to_string(&cx_p).unwrap().contains("SYS_CANARY_START"));
        drop(cx_files); assert!(!cx_p.exists(), "codex profile file removed on exit");
        let os_x = textgen::args("codex", "gpt-5-nano", &prompt);
        check("codex-oneshot", "C:\\Users\\x\\codex.exe", &os_x);
        assert_eq!(os_x.last().map(String::as_str), Some("-"));
        // 3. Pi (private RunFile cleaned up on exit + full 200K handoff via RPC stdin)
        let mut pi = providers::pi::PiDriver::new();
        pi.prepare(&a).unwrap();
        let pi_argv = pi.argv(&a);
        check("pi", "C:\\Users\\x\\pi.exe", &pi_argv);
        let pi_files = pi.take_files(); assert_eq!(pi_files.len(), 1);
        let pi_p = pi_files[0].path().to_path_buf();
        assert_eq!(std::fs::read_to_string(&pi_p).unwrap(), prompt, "pi prompt intact in private RunFile");
        drop(pi_files); assert!(!pi_p.exists(), "pi prompt file removed on exit");
        // 4. Oh My Pi (private 0700 launch folder + full 200K handoff via RPC stdin)
        let mut omp = providers::omp::OmpDriver::new();
        omp.prepare(&a).unwrap();
        check("omp", "C:\\Users\\x\\omp.exe", &omp.argv(&a));
        // 5. Grok, Muse, OpenCode (short fixed argv; full prompt + 200K handoff over ACP/MSP stdin)
        for p in ["grok", "muse", "opencode"] {
            let mut m = providers::driver(p).unwrap();
            m.driver.prepare(&a).unwrap();
            check(p, &format!("C:\\Users\\x\\{p}.exe"), &m.driver.argv(&a));
        }
        // 6. Antigravity (both agy CLI mode and pinned agy_acp_server mode)
        let agy_cli_argv = providers::agy_cli::args(&a, &[]);
        check("antigravity-cli", "C:\\Users\\x\\agy.exe", &agy_cli_argv);
        let agy_in = providers::agy_cli::input(&a);
        assert!(agy_in.contains("HANDOFF_CANARY_START") && agy_in.contains("HANDOFF_CANARY_END"), "agy CLI keeps full 200K handoff on stdin");
        let agy_pinned_argv = providers::agy::args(&providers::agy::root(&a.home), &format!("{}/secrets/api.env", a.home), "", "", "", "");
        check("antigravity-pinned", "C:\\Users\\x\\sh.exe", &agy_pinned_argv);
    }
    /// A real run through npm's own claude.cmd and its sh shim on Windows: the argv the agent logs is the argv the hub gave it, with the MCP config
    /// read from its file. Uses node as the agent (a copy named claude.exe); skipped where there is none.
    #[cfg(windows)]
    #[tokio::test] async fn npm_claude_cmd_hands_the_agent_its_argv_on_windows() {
        let Some(node) = find_in(search_dirs(), "node", true) else { eprintln!("no node: skipped"); return };
        let d = dir("npm-real"); let target = npm_install(&d, "claude"); std::fs::copy(&node, &target).unwrap();
        let home = d.join("home"); let mcp = crate::agents::rules::mcp_config("http://127.0.0.1:9/mcp/t?a=1&b=2");
        // node's own `--` (the end of its options) is in process.argv on some versions and not on others (the runner's 24 leaves it out): not compared
        let mut args: Vec<String> = vec!["-e".into(), "const a=process.argv.slice(1).filter(x=>x!=='--');const i=a.indexOf('--mcp-config');console.log(JSON.stringify({a,m:require('fs').readFileSync(a[i+1],'utf8')}))".into(), "--".into(), "--mcp-config".into(), mcp.clone(), "--add-dir".into(), "C:\\Program Files\\x\\".into(), "/k".into()];
        let f = crate::agents::rules::mcp_to_file(&mut args, &home.join("secrets/run"), "t.mcp.json").unwrap().unwrap(); let path = f.path().to_path_buf();
        for found in [d.join("claude"), d.join("claude.cmd")] {
            let mut p = spawn(&found, &args, &d, None, &[]).unwrap();
            let l = tokio::time::timeout(std::time::Duration::from_secs(30), p.lines.recv()).await.unwrap().unwrap();
            let v: serde_json::Value = serde_json::from_str(&l).unwrap_or_else(|_| panic!("{l}"));
            assert_eq!(v["m"], mcp.as_str(), "{found:?}"); assert_eq!(v["a"], serde_json::json!(["--mcp-config", path.to_string_lossy(), "--add-dir", "C:\\Program Files\\x\\", "/k"]), "{found:?}");
        }
        drop(f); assert!(!path.exists());
    }
    #[test] fn watch_group_tracks_and_removes_live_pids() {
        // Use a high sentinel PID that never collides with real processes
        let fake_pid = u32::MAX - 7;
        watch_group(fake_pid);
        assert!(is_watched(fake_pid));
        unwatch_group(fake_pid);
        assert!(!is_watched(fake_pid));
        // Zero PID is ignored
        watch_group(0);
        assert!(!is_watched(0));
    }
}
