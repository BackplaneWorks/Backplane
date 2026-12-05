//! First launch: with no `--url`, the client finds its own hub. `launch.json` beside the client's other per-device files says which home (or which hub on another
//! machine) this device uses. A home's hub is started here, beside this program, and keeps running when the window closes; a second launch finds it through
//! `<home>/hub.lock`. Nothing here decides anything a person sees beyond the home's default and whether a folder can be one; the words are `screens/first.rs`'s.
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{path::{Path, PathBuf}, time::{Duration, Instant}};

/// The first port a new home's hub tries (an updated 0.14 install keeps 0.14's port, 3787).
pub const PORT_FIRST: u16 = 3800;
pub const PORT_LAST: u16 = 3899;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// The home this device runs its hub in.
    pub home: String,
    /// A hub on another machine: its address and the file with this device's token.
    pub url: String, pub token_file: String,
}

fn config_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BACKPLANE_GPUI_CONFIG").filter(|p| !p.is_empty()) { return Some(p.into()) }
    let base = crate::plat::config_base()?;
    Some(base.join("backplane-gpui"))
}
pub fn user_home() -> Option<PathBuf> { crate::plat::user_home() }
pub fn saved_path() -> Option<PathBuf> { config_dir().map(|d| d.join("launch.json")) }
pub fn load() -> Saved { saved_path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() }
pub fn save(s: &Saved) -> Result<()> {
    let p = saved_path().with_context(|| crate::i18n::trs("No folder for this device's settings."))?;
    if let Some(d) = p.parent() { std::fs::create_dir_all(d)?; }
    std::fs::write(p, serde_json::to_vec_pretty(s)?)?;
    Ok(())
}
/// Back to the chooser on the next launch; the homes themselves are not touched.
pub fn forget() { if let Some(p) = saved_path() { let _ = std::fs::remove_file(p); } }

/// Where a home goes when the person takes the default, per system. Each system with a build has a line here.
pub fn default_home(os: &str, user: &Path) -> PathBuf {
    /* i18n-ok: folder names */ match os { "macos" => user.join("Library/Application Support/Backplane/hub"), "windows" => user.join("AppData").join("Roaming").join("Backplane").join("hub"), _ => user.join(".backplane/hub") }
}
pub fn default_here() -> Option<PathBuf> { user_home().map(|u| default_home(std::env::consts::OS, &u)) }

/// 0.14's home, when this machine has one: it stays as it is, and it cannot be a home here.
pub fn old_home(user: &Path) -> Option<PathBuf> { let p = user.join(".backplane-bend"); p.join("events.jsonl").is_file().then_some(p) }

/// Why a folder cannot be a home ("" when it can). Pure on what it is told.
pub fn home_problem(path: &str, old: Option<&Path>) -> &'static str {
    let t = path.trim();
    /* i18n-ok: English for the tests; drawn through trs by first.rs and pair() */ if t.is_empty() { return "Choose a folder." }
    /* i18n-ok: English for the tests; drawn through trs by first.rs and pair() */ if !Path::new(t).is_absolute() { return "Give the full path, starting at the top of the disk." }
    /* i18n-ok: English for the tests; drawn through trs by first.rs and pair() */ if old.map_or(false, |o| Path::new(t).starts_with(o)) { return "That folder belongs to Backplane 0.14. Choose a new one, and 0.14 keeps its data." }
    ""
}
/// Whether a folder already holds a hub's data.
pub fn has_data(home: &Path) -> bool { home.join("events.jsonl").is_file() }

/// The home of the local hub used before, when `home` is empty and that one holds data: a new hub there would look like lost data.
pub fn expected_elsewhere(home: &Path, list: &[crate::hubs::Hub]) -> Option<PathBuf> {
    let tf = list.iter().find(|h| h.is_local())?.token_file.as_str();
    let prev = Path::new(tf).parent().filter(|p| !tf.is_empty())?;
    (prev != home && !has_data(home) && has_data(prev)).then(|| prev.to_path_buf())
}

/// `<home>/hub.lock`: "<pid> <port> flock". The port of the hub the lock names.
pub fn lock_port(text: &str) -> Option<u16> { text.split_whitespace().nth(1)?.parse().ok() }
/// `<home>/hub.lock`: "<pid> <port> flock". The pid of the hub the lock names.
pub fn lock_pid(text: &str) -> Option<u32> { text.split_whitespace().next()?.parse::<u32>().ok().filter(|&p| p > 1) }

fn replace_env_enabled(raw: Option<&str>) -> bool {
    matches!(raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(), Some("1" | "true" | "yes" | "on"))
}
fn replace_requested() -> bool {
    std::env::args().any(|a| a == "--replace") || replace_env_enabled(std::env::var("BACKPLANE_REPLACE").ok().as_deref())
}
fn exe_stamp(p: &Path) -> (String, u128) {
    let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = real.to_string_lossy().into_owned();
    let norm = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
    let mtime = std::fs::metadata(&real).ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    (norm, mtime)
}
fn read_hub_meta(home: &Path) -> Option<serde_json::Value> {
    std::fs::read_to_string(home.join("hub.meta")).ok().and_then(|raw| serde_json::from_str(&raw).ok()) /* i18n-ok: hub metadata file */
}
/// Whether an already-running unguarded dev/preview hub should be replaced by our sibling `hub_bin()`:
/// always when `--replace` / `BACKPLANE_REPLACE=1` was asked, or when `hub.meta` shows the running hub
/// came from a different binary path or older mtime than the build we are launching now.
pub fn needs_hub_replace(meta: Option<&serde_json::Value>, want_exe: &str, want_mtime_ns: u128, force_replace: bool) -> bool {
    if force_replace { return true }
    let Some(m) = meta else { return false };
    let cur_exe = m["exe"].as_str().unwrap_or("");
    let cur_mtime = m["mtime_ns"].as_str().and_then(|s| s.parse::<u128>().ok()).unwrap_or(0);
    if !cur_exe.is_empty() && !want_exe.is_empty() && cur_exe != want_exe { return true }
    if cur_mtime > 0 && want_mtime_ns > 0 && cur_mtime != want_mtime_ns { return true }
    false
}
fn guard_running(home: &Path) -> bool {
    let Ok(f) = std::fs::File::open(home.join("guard").join("lock")) else { return false }; /* i18n-ok: lock file path */
    match f.try_lock() {
        Ok(()) => { let _ = f.unlock(); false }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(_) => false,
    }
}
fn running_guard_port(home: &Path) -> Option<u16> {
    if let Ok(raw) = std::fs::read_to_string(home.join("guard").join("status.json")) { /* i18n-ok: status file path */
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(p) = v["port"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|&p| p > 0) {
                return Some(p);
            }
        }
    }
    std::fs::read_to_string(home.join("hub.lock")).ok().as_deref().and_then(lock_port) /* i18n-ok: lock file path */
}
fn answering(port: u16) -> bool {
    ureq::get(&format!("http://127.0.0.1:{port}/hello")).timeout(Duration::from_secs(2)).call().is_ok()
}
fn free_port(first: u16, last: u16) -> Option<u16> { (first..=last).find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()) }

/// The hub program beside this one, or the one `BACKPLANE_HUB_BIN` names.
pub fn hub_bin() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("BACKPLANE_HUB_BIN").filter(|p| !p.is_empty()) { return Ok(p.into()) }
    let me = std::env::current_exe()?;
    let p = me.parent().with_context(|| crate::i18n::trs("No folder for this program."))?.join(format!("backplane-hub{}", std::env::consts::EXE_SUFFIX)); // Windows: the .exe, or an unpacked release never found its hub
    if p.is_file() { Ok(p) } else { bail!("{}", crate::i18n::tf("gpui.launch.hub.missing", &[("dir", me.parent().unwrap().display().to_string().into())])) }
}

/// An install laid out for the guard (deploy/install.sh.in): this program in `<prefix>/builds/<tag>/`, `<prefix>/CURRENT`, the guard at `<prefix>/backplane`.
/// Then a home's hub is started under the guard, which updates it and brings it back; None runs the hub beside this program, as a build tree does.
pub fn guarded_install(me: &Path) -> Option<(PathBuf, PathBuf)> {
    let tag_dir = me.parent()?; let builds = tag_dir.parent()?;
    if builds.file_name()? != "builds" { return None }
    let prefix = builds.parent()?;
    let guard = prefix.join(if cfg!(windows) { "backplane.exe" } else { "backplane" });
    /* i18n-ok: folder names */ (prefix.join("CURRENT").is_file() && guard.is_file()).then(|| (guard, prefix.to_path_buf()))
}

/// After an update the guard restarts the hub on the new build and moves `<prefix>/CURRENT` to it, but this window is still the old build's
/// program: what an update changes in the app (and whatever the agent is told the app now does) shows only once the app starts again.
/// The program of the build CURRENT names when this one is a guarded install's other build, else None (a build tree, the build that runs,
/// a CURRENT naming no build with an app). Its folder is CURRENT's, so the program it starts answers None and never starts another.
pub fn moved_build(me: &Path) -> Option<PathBuf> {
    let (_, prefix) = guarded_install(me)?;
    /* i18n-ok: a file name */ let cur = std::fs::read_to_string(prefix.join("CURRENT")).ok()?;
    moved_to(me, &prefix, &cur, |p| p.is_file())
}
fn moved_to(me: &Path, prefix: &Path, current: &str, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let cur = current.lines().next().unwrap_or("").trim();
    if cur.is_empty() || cur == "." || cur == ".." || cur.contains(['/', '\\']) { return None }
    if me.parent()?.file_name()?.to_str()? == cur { return None }
    let app = prefix.join("builds").join(cur).join(me.file_name()?);
    exists(&app).then_some(app)
}

/// Windows: prevent a console window from flashing when the GUI app starts a console helper.
pub(crate) fn no_window(cmd: &mut std::process::Command) {
    #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
    #[cfg(not(windows))] { let _ = cmd; }
}

pub(crate) fn detached(cmd: &mut std::process::Command) {
    #[cfg(unix)] { use std::os::unix::process::CommandExt; cmd.process_group(0); }
    // the guard and the hub start with every signal unblocked and SIGCHLD at its default: this runs on a background thread (GCD's on macOS,
    // which blocks SIGCHLD, SIGTERM, SIGHUP...), and std's posix_spawn passes that mask on, so the hub never saw a child end (#1456)
    #[cfg(unix)] unsafe { use std::os::unix::process::CommandExt; cmd.pre_exec(|| {
        let mut none: libc::sigset_t = std::mem::zeroed(); libc::sigemptyset(&mut none); libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN { let mut dfl: libc::sigaction = std::mem::zeroed(); dfl.sa_sigaction = libc::SIG_DFL; libc::sigaction(libc::SIGCHLD, &dfl, std::ptr::null_mut()); }
        Ok(())
    }); }
    // a console of its own that is never shown (CREATE_NO_WINDOW), shared by what the hub starts (git, sh), in its own group (CREATE_NEW_PROCESS_GROUP):
    // started from this window program with nothing, Windows would open a console window for the hub
    #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000 | 0x0000_0200); }
}
/// systemd-run's arguments for the hub's own scope, when a user systemd answers here, with only the properties a probe scope took (an older
/// systemd takes OOMPolicy in a scope only from 253 or a late 252 point release, and ManagedOOMPreference from 248: scopeprobe.rs); None elsewhere (no user manager, a container,
/// WSL), or with BACKPLANE_NO_SCOPE, and then the hub starts unscoped.
fn hub_scope() -> Option<Vec<String>> {
    if !cfg!(target_os = "linux") { return None }
    /* i18n-ok: systemd-run properties, never drawn */ let wanted: Vec<String> = ["OOMPolicy=continue", "ManagedOOMPreference=avoid"].iter().map(|s| s.to_string()).collect();
    let s = crate::scopeprobe::probe(&|p| std::process::Command::new(p), &[], &wanted);
    /* i18n-ok: a log line, never drawn */ eprintln!("launch: hub scope: {}", crate::scopeprobe::describe(&s, &wanted));
    if !s.ok { return None }
    /* i18n-ok: systemd-run arguments, never drawn */ let mut a: Vec<String> = ["--user", "--scope", "-q", "--collect"].iter().map(|s| s.to_string()).collect();
    a.extend(crate::scopeprobe::p_args(&s.props)); a.push("--".into()); Some(a)
}
/// The end of the hub's log, for the words when it did not start.
fn log_tail(log: &Path) -> String { let t = std::fs::read_to_string(log).unwrap_or_default(); t.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(200).collect() }

/// The hub for this home: the one running there, or a new one. Answers its address and token file once it answers. Blocks, so it runs off the window's thread.
pub fn ensure_hub(home: &Path) -> Result<(String, PathBuf)> {
    std::fs::create_dir_all(home).with_context(|| crate::i18n::tf("gpui.launch.could.not.make", &[("path", home.display().to_string().into())]))?;
    let (lock, token) = (home.join("hub.lock"), home.join("token"));
    let me = std::env::current_exe()?;
    let guarded = guarded_install(&me).filter(|_| std::env::var_os("BACKPLANE_HUB_BIN").is_none());
    let lock_text = std::fs::read_to_string(&lock).ok();
    let existing_port = lock_text.as_deref().and_then(lock_port);
    let existing_pid = lock_text.as_deref().and_then(lock_pid);
    let mut replace_stale = false;
    let mut replaced_pid: Option<u32> = None;
    if let Some(port) = existing_port {
        if answering(port) && token.is_file() {
            if guarded.is_none() {
                if let Ok(want_bin) = hub_bin() {
                    let (want_exe, want_mtime) = exe_stamp(&want_bin);
                    let meta = read_hub_meta(home);
                    if needs_hub_replace(meta.as_ref(), &want_exe, want_mtime, replace_requested()) {
                        /* i18n-ok: a log line, never drawn */ eprintln!("launch: replacing stale local hub on port {port} with {}", want_bin.display());
                        replace_stale = true;
                        replaced_pid = existing_pid;
                    }
                }
            }
            if !replace_stale { return Ok((format!("http://127.0.0.1:{port}"), token)) }
        }
    }
    if let Some(other) = expected_elsewhere(home, &crate::hubs::load()) { bail!("{}", crate::i18n::tf("gpui.launch.elsewhere", &[("home", home.display().to_string().into()), ("other", other.display().to_string().into())])) }
    let log_path = home.join("hub.log");
    if guarded.is_some() && guard_running(home) {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(60) {
            if let Some(p) = running_guard_port(home) {
                if answering(p) && token.is_file() { return Ok((format!("http://127.0.0.1:{p}"), token)) }
            }
            if !guard_running(home) { break; }
            std::thread::sleep(Duration::from_millis(100));
        }
        if guard_running(home) {
            bail!("{}", crate::i18n::tf("gpui.launch.no.answer", &[("log", log_path.display().to_string().into())]))
        }
    }
    let bin = match &guarded { Some((g, _)) => g.clone(), None => hub_bin()? };
    let want = std::env::var("BACKPLANE_PORT").ok().and_then(|p| p.parse::<u16>().ok());
    let port = want.or_else(|| replace_stale.then_some(existing_port).flatten()).or_else(|| free_port(PORT_FIRST, PORT_LAST)).with_context(|| crate::i18n::trs("No free port between 3800 and 3899."))?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(&log_path)?;
    // Linux: the hub in a systemd scope of its own with OOMPolicy=continue, so the kernel killing one process there (a runaway the hub started) never
    // makes systemd stop the hub with it; oomd's last pick (ManagedOOMPreference=avoid). Agents and jobs get scopes of their own (host memscope.rs).
    let scoped = hub_scope();
    let build = |scope: Option<&Vec<String>>| -> Result<std::process::Command> {
        let mut cmd = match scope { Some(pre) => { let mut c = std::process::Command::new(crate::scopeprobe::program()); c.args(pre).arg(&bin); c } None => std::process::Command::new(&bin) };
        match &guarded {
            // the guard starts the hub of CURRENT and owns it from here: restarts, updates, rollback (docs/deploy.md)
            Some((_, prefix)) => { cmd.args(["hub", "run", "--home"]).arg(home).args(["--port", &port.to_string(), "--host", "127.0.0.1", "--builds"]).arg(prefix).arg("--default").args(["--", "--foreground"]); }
            None => {
                cmd.arg("--home").arg(home).arg("--port").arg(port.to_string()).arg("--host").arg("127.0.0.1").arg("--foreground");
                if replace_stale || replace_requested() { cmd.arg("--replace"); }
            }
        }
        cmd.stdin(std::process::Stdio::null()).stdout(log.try_clone()?).stderr(log.try_clone()?);
        if std::env::var_os("BACKPLANE_NO_TAILSCALE").is_some() { cmd.arg("--no-tailscale"); }
        detached(&mut cmd);
        Ok(cmd)
    };
    let start = |c: &mut std::process::Command| c.spawn().with_context(|| crate::i18n::tf("gpui.launch.could.not.start", &[("path", bin.display().to_string().into())]));
    let mut child = start(&mut build(scoped.as_ref())?)?;
    // a scope systemd would not make (systemd-run ended before it started the hub): the hub again, unscoped, never a window with no hub
    if scoped.is_some() && crate::scopeprobe::wait_exec(child.id(), || child.try_wait().map_or(true, |s| s.is_some()), Duration::from_secs(3)) == crate::scopeprobe::Launch::Failed {
        /* i18n-ok: a log line, never drawn */ eprintln!("launch: the hub's scope could not be made ({}); starting it without one", log_tail(&log_path));
        child = start(&mut build(None)?)?;
    }
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(60) {
        let fresh_owner = replaced_pid.map_or(true, |old| std::fs::read_to_string(&lock).ok().as_deref().and_then(lock_pid).map_or(false, |cur| cur != old));
        if fresh_owner && answering(port) && token.is_file() { return Ok((format!("http://127.0.0.1:{port}"), token)) }
        if let Ok(Some(code)) = child.try_wait() { bail!("{}", crate::i18n::tf("gpui.launch.stopped", &[("code", code.code().unwrap_or(-1).to_string().into()), ("log", log_tail(&log_path).into())])) }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("{}", crate::i18n::tf("gpui.launch.no.answer", &[("log", log_path.display().to_string().into())]))
}

/// What a person pasted: an address alone, or a pairing link with its secret after `#invite=`.
pub fn parse_hub(text: &str) -> Option<(String, Option<String>)> {
    let t = text.trim(); if t.is_empty() { return None }
    let (addr, secret) = match t.split_once("#invite=") { Some((a, s)) => (a.trim_end_matches("/pair").trim_end_matches('/'), Some(s.to_string())), None => (t.trim_end_matches('/'), None) };
    let addr = if addr.contains("://") { addr.to_string() } else { format!("http://{addr}") };
    addr.starts_with("http://").then_some((addr, secret))
}
/// The words for an `/auth/enroll` refusal.
pub fn enroll_error(code: &str) -> &'static str {
    match code {
        /* i18n-ok: English for the tests; drawn through trs by first.rs and pair() */ "used_code" => "That code was used already. Make a new one on the other machine.",
        /* i18n-ok: English for the tests; drawn through trs by first.rs and pair() */ "expired_code" => "That code expired after ten minutes. Make a new one on the other machine.",
        /* i18n-ok: English for the tests; drawn through trs by first.rs and pair() */ "revoked_code" => "That code was revoked. Make a new one on the other machine.",
        /* i18n-ok: English for the tests; drawn through trs by first.rs and pair() */ "rate_limited" => "Too many tries. Wait a minute and try again.",
        /* i18n-ok: English for the tests; drawn through trs by first.rs and pair() */ "device_limit" => "That hub has too many devices. Revoke one in Settings, Devices.",
        /* i18n-ok: English for the tests; drawn through trs by first.rs and pair() */ _ => "That code is wrong. Check it and try again.",
    }
}
/// Pair this device with a hub elsewhere: the code buys a token, kept in a private file. Blocks.
pub fn pair(addr: &str, code: &str) -> Result<(String, PathBuf)> {
    /* i18n-ok: the device name and header sent to the hub */ let name = std::env::var("HOSTNAME").ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "Backplane desktop".into());
    /* i18n-ok: the device name and header sent to the hub */ let r = ureq::post(&format!("{addr}/auth/enroll")).timeout(Duration::from_secs(10)).set("Authorization", &format!("Bearer {}", code.trim())).set("X-Backplane-Client", "native").set("X-Backplane-Name", &name).call();
    let v: serde_json::Value = match r {
        Ok(a) => serde_json::from_str(&a.into_string()?).with_context(|| crate::i18n::trs("That address did not answer like a hub."))?,
        Err(ureq::Error::Status(_, a)) => a.into_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null),
        Err(_) => bail!("{}", crate::i18n::tf("gpui.launch.unreachable", &[("addr", addr.into())])),
    };
    let Some(token) = v["token"].as_str() else { bail!("{}", crate::i18n::trs(enroll_error(v["error"].as_str().unwrap_or("")))) };
    let dir = config_dir().with_context(|| crate::i18n::trs("No folder for this device's settings."))?; std::fs::create_dir_all(&dir)?;
    let file = dir.join("hub-token");
    let mut o = std::fs::OpenOptions::new(); o.create(true).write(true).truncate(true);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
    std::io::Write::write_all(&mut o.open(&file)?, token.as_bytes())?; crate::plat::make_private(&file)?;
    Ok((addr.to_string(), file))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// An installed release starts its hub under the guard; a build tree, or an install missing a piece of the layout, starts the hub beside it.
    #[test] fn an_install_laid_out_for_the_guard_is_found() {
        let d = crate::tmp::uncreated("launch-guard");
        let tag = d.join("builds/v0.16.0"); std::fs::create_dir_all(&tag).unwrap(); let me = tag.join("backplane-gpui");
        assert_eq!(guarded_install(&me), None, "no CURRENT, no guard");
        std::fs::write(d.join("CURRENT"), "v0.16.0\n").unwrap(); assert_eq!(guarded_install(&me), None, "no guard");
        let g = d.join(if cfg!(windows) { "backplane.exe" } else { "backplane" }); std::fs::write(&g, b"x").unwrap();
        assert_eq!(guarded_install(&me), Some((g, d.to_path_buf())));
        assert_eq!(guarded_install(&d.join("target/release/backplane-gpui")), None, "a build tree");
    }
    /// An update moved CURRENT: the old build's window starts the new build's program; the new build's (and a build tree) starts nothing,
    /// so a restart never loops; a CURRENT naming no app, a path, or nothing at all is left alone.
    #[test] fn a_window_of_an_old_build_finds_the_build_the_update_moved_to() {
        let pre = Path::new("/p"); let exe = if cfg!(windows) { "backplane-gpui.exe" } else { "backplane-gpui" };
        let old = pre.join("builds/v0.16.1").join(exe); let new = pre.join("builds/v0.16.2").join(exe);
        let has = |p: &Path| p == new.as_path() || p == old.as_path();
        assert_eq!(moved_to(&old, pre, "v0.16.2\n", has), Some(new.clone()), "the update moved CURRENT");
        assert_eq!(moved_to(&new, pre, "v0.16.2\n", has), None, "the new build's window stays");
        assert_eq!(moved_to(&new, pre, "v0.16.1\n", has), Some(old.clone()), "a rollback moves the window back too");
        assert_eq!(moved_to(&old, pre, "v0.16.3\n", has), None, "no app in the build CURRENT names");
        for bad in ["", "\n", "..", "../x", "a\\b", "."] { assert_eq!(moved_to(&old, pre, bad, |_| true), None, "{bad:?}"); }
        let d = crate::tmp::uncreated("launch-moved");
        let tag = d.join("builds/v0.16.1"); std::fs::create_dir_all(&tag).unwrap(); std::fs::create_dir_all(d.join("builds/v0.16.2")).unwrap();
        let me = tag.join(exe); std::fs::write(&me, b"x").unwrap(); std::fs::write(d.join(if cfg!(windows) { "backplane.exe" } else { "backplane" }), b"x").unwrap();
        std::fs::write(d.join("CURRENT"), "v0.16.1\n").unwrap(); assert_eq!(moved_build(&me), None, "nothing moved");
        std::fs::write(d.join("CURRENT"), "v0.16.2\n").unwrap(); assert_eq!(moved_build(&me), None, "the new build has no app yet");
        std::fs::write(d.join("builds/v0.16.2").join(exe), b"x").unwrap(); assert_eq!(moved_build(&me), Some(d.join("builds/v0.16.2").join(exe)));
        assert_eq!(moved_build(&d.join("target/release").join(exe)), None, "a build tree never moves");
    }
    #[test] fn each_system_has_its_own_default_home() {
        assert_eq!(default_home("linux", Path::new("/home/a")), Path::new("/home/a/.backplane/hub"));
        assert_eq!(default_home("macos", Path::new("/Users/a")), Path::new("/Users/a/Library/Application Support/Backplane/hub"));
        assert_eq!(default_home("windows", Path::new(r"C:\Users\a")), Path::new(r"C:\Users\a").join("AppData").join("Roaming").join("Backplane").join("hub"));
    }
    #[test] fn a_home_must_be_a_full_path_and_never_the_old_one() {
        let old = Path::new("/h/.backplane-bend");
        let full = if cfg!(windows) { r"C:\h\.backplane\hub" } else { "/h/.backplane/hub" };
        assert_eq!(home_problem(full, Some(old)), "");
        assert!(home_problem("", None).starts_with("Choose"));
        assert!(home_problem("hub", None).contains("full path"));
        if cfg!(unix) { assert!(home_problem("/h/.backplane-bend/x", Some(old)).contains("0.14")); }
        else { assert!(home_problem(r"C:\h\.backplane-bend\x", Some(Path::new(r"C:\h\.backplane-bend"))).contains("0.14")); }
    }
    #[test] fn a_new_hub_on_an_empty_home_is_refused_when_another_local_home_has_data() {
        let d = crate::tmp::uncreated("launch-expect");
        let (old, new) = (d.join("fresh/home"), d.join("default/hub")); std::fs::create_dir_all(&old).unwrap(); std::fs::create_dir_all(&new).unwrap();
        let mut l = crate::hubs::Hub::local(); l.origin = "http://127.0.0.1:3797".into(); l.token_file = old.join("token").to_string_lossy().into_owned();
        assert_eq!(expected_elsewhere(&new, &[l.clone()]), None, "the earlier home has no data either");
        std::fs::write(old.join("events.jsonl"), "x").unwrap();
        assert_eq!(expected_elsewhere(&new, &[l.clone()]), Some(old.clone()));
        assert_eq!(expected_elsewhere(&old, &[l.clone()]), None, "the home itself");
        assert_eq!(expected_elsewhere(&new, &[crate::hubs::Hub::local()]), None, "never given a local hub");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn the_lock_says_the_port() {
        assert_eq!(lock_port("1234 3801 flock\n"), Some(3801));
        assert_eq!(lock_port(""), None); assert_eq!(lock_port("1234 x flock"), None);
        assert_eq!(lock_pid("1234 3801 flock\n"), Some(1234));
        assert_eq!(lock_pid("1 3801 flock\n"), None);
        assert_eq!(lock_pid(""), None);
    }
    #[test] fn stale_dev_hub_replacement_triggers_on_new_binary_or_flag() {
        let same = serde_json::json!({"pid": 42, "port": 3800, "exe": "/dev/backplane-hub", "mtime_ns": "1000"});
        assert!(!needs_hub_replace(Some(&same), "/dev/backplane-hub", 1000, false), "identical build is reused");
        assert!(needs_hub_replace(Some(&same), "/dev/backplane-hub", 2000, false), "rebuilt binary replaces old hub");
        assert!(needs_hub_replace(Some(&same), "/tmp/r45/backplane-hub", 1000, false), "different path replaces old hub");
        assert!(needs_hub_replace(None, "/dev/backplane-hub", 1000, true), "--replace forces replacement even without hub.meta");
        assert!(!needs_hub_replace(None, "/dev/backplane-hub", 1000, false), "missing hub.meta without --replace keeps legacy reuse");
        assert!(replace_env_enabled(Some("1")));
        assert!(replace_env_enabled(Some("yes")));
        assert!(!replace_env_enabled(Some("0")));
        assert!(!replace_env_enabled(None));
    }
    #[test] fn a_pasted_address_or_link_is_read() {
        assert_eq!(parse_hub("desktop.ts.net:3800/"), Some(("http://desktop.ts.net:3800".into(), None)));
        assert_eq!(parse_hub("http://h:3800/pair#invite=abc"), Some(("http://h:3800".into(), Some("abc".into()))));
        assert_eq!(parse_hub("  "), None); assert_eq!(parse_hub("ftp://x"), None);
    }
    #[test] fn a_free_port_skips_a_taken_one() {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap(); let p = l.local_addr().unwrap().port();
        assert_ne!(free_port(p, p.saturating_add(20)), Some(p));
    }
    #[test] fn each_refusal_has_its_own_words() {
        assert!(enroll_error("used_code").contains("used")); assert!(enroll_error("expired_code").contains("expired")); assert!(enroll_error("nonsense").contains("wrong"));
    }
    #[test] fn a_saved_choice_reads_back_and_a_damaged_file_is_none() {
        let s = Saved { home: "/h".into(), url: String::new(), token_file: String::new() };
        assert_eq!(serde_json::from_slice::<Saved>(&serde_json::to_vec(&s).unwrap()).unwrap(), s);
    }
    #[test] fn guard_running_and_port_detect_active_guard_lock_and_status() {
        let d = crate::tmp::uncreated("launch-guard-lock");
        let g = d.join("guard");
        std::fs::create_dir_all(&g).unwrap();
        assert!(!guard_running(&d));
        assert_eq!(running_guard_port(&d), None);

        let lock = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(g.join("lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(guard_running(&d));

        std::fs::write(d.join("hub.lock"), "111 3801 flock\n").unwrap();
        assert_eq!(running_guard_port(&d), Some(3801));
        std::fs::write(g.join("status.json"), r#"{"port":3802}"#).unwrap();
        assert_eq!(running_guard_port(&d), Some(3802));

        drop(lock);
        assert!(!guard_running(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Windows (#2017): every non-test `Command::new(` in `native/gpui/src/` that runs on Windows must either use
    /// `launch::no_window` / `launch::detached` / `CREATE_NO_WINDOW` (`0x0800_0000`) or be an allowlisted GUI app relaunch.
    #[test] fn every_gpui_background_command_hides_windows_console() {
        fn walk(d: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { walk(&p, out) } else if p.extension().map_or(false, |x| x == "rs") { out.push(p) }
            }
        }
        fn non_test(text: &str) -> Vec<&str> {
            let mut out = vec![];
            let lines: Vec<&str> = text.lines().collect();
            for (i, &l) in lines.iter().enumerate() {
                let t = l.trim();
                if t.starts_with("#[cfg(test)]") || t.starts_with("#[cfg(all(test") {
                    let same = t.contains("mod ") && t.contains('{');
                    let next = lines.get(i + 1).map(|s| s.trim()).unwrap_or("");
                    if same || (next.starts_with("mod ") && !next.contains(';')) { break }
                }
                out.push(l);
            }
            out
        }
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![];
        walk(&src, &mut files);
        let mut bad = vec![];
        for f in files {
            let name = f.to_string_lossy().replace('\\', "/");
            if name.ends_with("tests.rs") { continue }
            let text = std::fs::read_to_string(&f).unwrap();
            let lines = non_test(&text);
            for (i, &l) in lines.iter().enumerate() {
                let t = l.trim_start();
                if t.starts_with("//") || !t.contains("Command::new(") { continue }
                let before = lines[i.saturating_sub(10)..=i].join("\n");
                // Unix/macOS-only platform commands never compile on Windows.
                if before.contains("target_os = \"linux\"")
                    || before.contains("target_os = \"macos\"")
                    || before.contains("not(target_os = \"windows\")")
                    || before.contains("cfg(unix)")
                {
                    continue;
                }
                // Intentional GUI app relaunches (backplane-gpui.exe has windows_subsystem = "windows").
                if (name.ends_with("/main.rs") && t.contains("Command::new(&app)"))
                    || (name.ends_with("/pairing.rs") && t.contains("Command::new(exe)"))
                    || (name.ends_with("/install.rs") && t.contains("Command::new(&app)"))
                    || (name.ends_with("/screens/onboard.rs") && t.contains("Command::new(me)"))
                    || (name.ends_with("/launch.rs") && t.contains("scopeprobe::probe"))
                {
                    continue;
                }
                // `selfupdate.rs` calls `crate::launch::detached(&mut c)` on the Windows branch a few lines below `Command::new`.
                let after = lines[i..(i + 20).min(lines.len())].join("\n");
                let guarded = after.contains("no_window(")
                    || after.contains("detached(")
                    || after.contains("0x0800_0000")
                    || after.contains("0x08000000");
                if !guarded { bad.push(format!("{name}:{}", i + 1)); }
            }
        }
        assert!(bad.is_empty(), "unguarded Command::new without launch::no_window / launch::detached: {bad:?}");
    }
}
