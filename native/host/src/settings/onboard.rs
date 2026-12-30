//! Setup's checks (`onboard.check`): what is installed, whether it runs, who is signed in. The answer is the info `onboard.checks`, which the pure step list
//! in `present/onboard.rs` reads, kept in the setting `onboard.checks`. `onboard.uber` makes the uberbot.
//! Agents are found where a terminal finds them (`agents::proc::search_dirs`: the hub's PATH, the login shell's, the usual install folders), so
//! one installed before Backplane shows as it is with nothing typed: its version, and its sign-in from its own status command (Claude, Codex,
//! Antigravity) or its sign-in store (`store_file`: Grok, Muse, OpenCode, Pi).
//! `onboard.view` and `onboard.act` are the phones' way in (data/1 has no presenter): phones have no setup, so the view is always empty and act
//! only carries out the 0.14 import card's buttons.
//! A check only reads: `--version`, `auth status`, `login status`, `account/read`. Nothing here signs in or installs.
use crate::{api::{Caller, Fut, RpcHandler}, hub::{now_ms, Hub}, proc::{self, Kind}};
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, sync::Arc, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(15);
/// FreeCAD's console imports its whole Python stack before it answers.
const SLOW: Duration = Duration::from_secs(45);

/// What a program said: its exit, its stdout and stderr; None when it could not start or ran out of time.
/// On Windows, agent CLI shims (`.cmd` or npm's extensionless `#!/bin/sh` beside `.cmd`) are unwrapped directly to their target executable or `node.exe <script>`.
async fn run_with_path(kind: Kind, cmd: &Path, args: &[&str], path: Option<&std::ffi::OsStr>, limit: Duration) -> Option<(i32, String, String)> {
    let (prog, pre) = if matches!(kind, Kind::Agent) { super::accounts_io::unshim_cmd_with(cmd, path) } else { (cmd.to_path_buf(), vec![]) };
    let mut c = proc::tokio_cmd(kind, &prog);
    if let Some(p) = path { c.env("PATH", p); }
    c.args(&pre).args(args);
    output_of(c, limit).await
}
async fn run(kind: Kind, cmd: &Path, args: &[&str], limit: Duration) -> Option<(i32, String, String)> {
    run_with_path(kind, cmd, args, None, limit).await
}

/// What the command `c` said within `limit`: stdin on /dev/null, killed when it runs over (kill-on-drop).
async fn output_of(c: tokio::process::Command, limit: Duration) -> Option<(i32, String, String)> { output_or_why(c, limit).await.ok() }
/// `output_of`, or why there is none: it did not start (the system's words), or it did not answer within `limit`.
/// "Text file busy" is waited out: a program written a moment ago (a test's stand-in, a KiCad an update is unpacking) can still be open for
/// writing in a child another thread just forked, for a few milliseconds (as kipc.rs and install.rs do).
async fn output_or_why(mut c: tokio::process::Command, limit: Duration) -> Result<(i32, String, String), String> {
    c.stdin(std::process::Stdio::null()).kill_on_drop(true);
    let end = tokio::time::Instant::now() + limit; let mut tries = 0;
    let out = loop {
        match tokio::time::timeout_at(end, c.output()).await {
            Err(_) => return Err(format!("it did not answer within {} s", limit.as_secs())),
            Ok(Err(e)) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY) && tries < 40 => { tries += 1; tokio::time::sleep(Duration::from_millis(25)).await }
            Ok(Err(e)) => return Err(format!("it did not start: {e}")),
            Ok(Ok(o)) => break o,
        }
    };
    Ok((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
}

/// run, for FreeCAD: with no display and Qt offscreen (stepglb::headless)
async fn run_headless(cmd: &Path, args: &[&str], limit: Duration) -> Option<(i32, String, String)> {
    let mut c = proc::tokio_cmd(Kind::Local, cmd);
    crate::files::kicad::stepglb::headless(c.as_std_mut());
    c.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(limit, c.output()).await.ok()?.ok()?;
    Some((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
}

/// The first line of a version's output, its version number if it has one, within reason.
pub fn version_of(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let word = line.split_whitespace().find(|w| w.chars().next().map_or(false, |c| c.is_ascii_digit()) && w.contains('.'));
    word.unwrap_or(line).trim_matches(|c: char| c == ',' || c == '(' || c == ')').chars().take(40).collect()
}

/// `claude auth status`'s JSON, or the words of `codex login status`: signed in or not, and who.
pub fn claude_signed(code: i32, out: &str) -> (&'static str, String) {
    let v: Value = serde_json::from_str(out).unwrap_or(Value::Null);
    if v["loggedIn"] == true { return ("yes", v["email"].as_str().unwrap_or("").chars().take(80).collect()) }
    if v["loggedIn"] == false || code != 0 { ("no", String::new()) } else { ("unknown", String::new()) }
}
pub fn codex_signed(code: i32, out: &str, err: &str) -> &'static str {
    let t = format!("{out}{err}").to_lowercase();
    if t.contains("not logged in") { "no" }
    else if code == 0 && (t.contains("logged in") || (t.contains("api key configured") && !t.contains("no api key"))) { "yes" }
    else if code != 0 { "no" }
    else { "unknown" }
}
/// Codex's `account/read`: an account (a ChatGPT login, an API key), or a provider of the person's own that needs none, is ready.
/// None when the response does not carry a recognized account or `requiresOpenaiAuth` shape.
fn codex_account_signed(a: &Value) -> Option<&'static str> {
    let obj = a.as_object()?;
    if obj.get("account").is_some_and(Value::is_object) || obj.get("requiresOpenaiAuth") == Some(&Value::Bool(false)) { Some("yes") }
    else if obj.contains_key("account") || obj.get("requiresOpenaiAuth") == Some(&Value::Bool(true)) { Some("no") }
    else { None }
}
/// Whether Codex is signed in or configured with a provider that needs no OpenAI sign-in. `codex login status` answers for a
/// ChatGPT login or an API key ("API key configured"); for a custom provider that needs no OpenAI login ("Not logged in") or
/// unrecognized status output, its app-server is asked with `account/read` within the remaining `limit` budget (plus up to 3 s
/// for process teardown). Both steps remove `STORE_ENV` so they inspect the same default login turns use. No usable answer
/// from `account/read` keeps the first result.
pub async fn probe_codex_signed(cmd: &Path, path: Option<&std::ffi::OsStr>, limit: Duration) -> &'static str {
    let deadline = tokio::time::Instant::now() + limit;
    let (prog, pre) = super::accounts_io::unshim_cmd_with(cmd, path);
    let mut c = proc::tokio_cmd(Kind::Agent, &prog);
    if let Some(p) = path { c.env("PATH", p); }
    for k in super::accounts_io::STORE_ENV { c.env_remove(k); }
    c.args(&pre).args(["login", "status"]);
    let said = output_of(c, limit).await
        .map_or("unknown", |r| codex_signed(r.0, &r.1, &r.2));
    if said == "yes" { return said }
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() { return said }
    super::accounts_io::codex_account(cmd, path, remaining).await
        .and_then(|a| codex_account_signed(&a))
        .unwrap_or(said)
}
pub fn agy_signed(code: i32, out: &str, err: &str) -> &'static str {
    if crate::agents::providers::agy_cli::says_signed_out(out, err) { "no" }
    else if code == 0 && !out.trim().is_empty() && !out.contains("Usage of agy") { "yes" }
    else { "unknown" }
}
/// Fallback sign-in check from `agy models` for versions prior to `agy usage` (e.g. 1.5.10–1.5.21)
/// or accounts where quota is not reported (GCP project / enterprise / API key).
pub fn agy_models_signed(code: i32, out: &str, err: &str) -> &'static str {
    if crate::agents::providers::agy_cli::says_signed_out(out, err) { "no" }
    else if code == 0 && !crate::agents::providers::agy::cli_models(out).is_empty() { "yes" }
    else { "unknown" }
}
fn agy_probe_cmd(cmd: &Path, path: Option<&std::ffi::OsStr>, home: &Path, args: &[&str]) -> tokio::process::Command {
    let (prog, pre) = super::accounts_io::unshim_cmd_with(cmd, path);
    let mut c = proc::tokio_cmd(Kind::Agent, &prog);
    if let Some(p) = path { c.env("PATH", p); }
    c.env("AGY_CLI_DISABLE_AUTO_UPDATE", "1");
    for k in crate::agents::providers::agy_cli::storage_unset_here(home) {
        c.env_remove(k);
    }
    if crate::agents::providers::agy_cli::storage_need_ssh_here(home) {
        c.env("SSH_CONNECTION", "backplane");
    }
    c.args(&pre).args(args);
    c
}
/// Run read-only `agy usage` (falling back to `agy models` for 1.5.10–1.5.21 or non-quota plans) within a single shared
/// `limit` budget, with auto-update disabled and the same keyring/file storage env adjustment turns use.
pub async fn probe_agy_signed(cmd: &Path, path: Option<&std::ffi::OsStr>, limit: Duration) -> &'static str {
    let home = PathBuf::from(crate::plat::dirs::home_or_empty());
    let deadline = tokio::time::Instant::now() + limit;
    let u = output_of(agy_probe_cmd(cmd, path, &home, &["usage"]), limit).await
        .map_or("unknown", |r| agy_signed(r.0, &r.1, &r.2));
    if u != "unknown" { return u }
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() { return "unknown" }
    output_of(agy_probe_cmd(cmd, path, &home, &["models"]), remaining).await
        .map_or("unknown", |r| agy_models_signed(r.0, &r.1, &r.2))
}

fn on_path(name: &str) -> Option<PathBuf> { std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|c| c.is_file())) }
fn first_of(typed: &str, setting: &str, env: &str, names: &[&str], places: Vec<PathBuf>) -> Option<PathBuf> {
    for given in [typed, setting] { if !given.is_empty() { return Some(given.into()) } }
    if let Ok(e) = std::env::var(env) { if !e.is_empty() { return Some(e.into()) } }
    names.iter().find_map(|n| on_path(n)).or_else(|| places.into_iter().find(|p| p.is_file()))
}

fn resolve_kicad_cli(given: &str) -> Option<PathBuf> {
    let cands = crate::files::kicad::ipc::candidates_for_setting(given);
    if cands.is_empty() { return None }
    cands.iter().find(|p| p.is_file()).cloned().or_else(|| Some(PathBuf::from(crate::files::kicad::ipc::clean_path_input(given))))
}
async fn kicad(hub: &Arc<Hub>, typed: &str) -> Value {
    let set = hub.setting("kicad.path").await.unwrap_or_default();
    for given in [typed, &set] {
        if let Some(cli) = resolve_kicad_cli(given) {
            return kicad_version(&cli, TIMEOUT).await;
        }
    }
    let pf = crate::present::onboard::platform(&hub.cfg.os);
    let system = std::env::var("BACKPLANE_KICAD_NO_SYSTEM").map_or(true, |v| v != "1");
    let mut places: Vec<PathBuf> = if system {
        let mut p: Vec<PathBuf> = pf.kicad_places.iter().map(PathBuf::from).collect();
        p.extend(crate::files::kicad::stepglb::windows_kicad_clis().into_iter().map(PathBuf::from));
        p
    } else { vec![] };
    let managed = crate::files::kicad::ipc::runtime(hub).await.cli; if !managed.is_empty() { places.insert(0, managed.into()); }
    let names: &[&str] = if system { pf.kicad_names } else { &[] };
    let Some(cli) = first_of("", "", "BACKPLANE_KICAD_CLI", names, places) else { return json!({"path": "", "runs": false}) };
    kicad_version(&cli, TIMEOUT).await
}
/// The KiCad at `cli` asked its version, via the shared single-flight probe cache (`ipc::cli_version_cached_path`) with pre-seeded
/// settings (`proc::ProbeHome`, #1204 / #1160) so it never writes the person's KiCad folders or triggers `FindPythonInterpreter`,
/// and any hung process group is killed and reaped on timeout.
async fn kicad_version(cli: &Path, limit: Duration) -> Value {
    use crate::files::kicad::ipc::{cli_version_cached_path, ProbeOutcome};
    let path = cli.to_string_lossy().into_owned();
    let probe_path = cli.to_path_buf();
    match tokio::task::spawn_blocking(move || cli_version_cached_path(&probe_path, limit, 1)).await {
        Ok(ProbeOutcome::Output(o)) if o.status.success() => json!({"path": path, "version": version_of(&String::from_utf8_lossy(&o.stdout)), "runs": true}),
        Ok(ProbeOutcome::Output(o)) => json!({"path": path, "runs": false, "why": why(o.status.code().unwrap_or(-1), &String::from_utf8_lossy(&o.stderr))}),
        Ok(ProbeOutcome::Timeout { limit: d, .. }) => json!({"path": path, "runs": false, "why": format!("it did not answer within {} s", d.as_secs())}),
        Ok(ProbeOutcome::SpawnErr(e)) => json!({"path": path, "runs": false, "why": format!("it did not start: {e}")}),
        Err(e) => json!({"path": path, "runs": false, "why": format!("it did not start: {e}")}),
    }
}
fn why(code: i32, err: &str) -> String { let l = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(120).collect::<String>(); if l.is_empty() { format!("exit code {code}") } else { format!("exit code {code}, {l}") } }

async fn freecad(hub: &Arc<Hub>, typed: &str) -> Value {
    let set = hub.setting("freecad.path").await.unwrap_or_default();
    let found = crate::files::kicad::stepglb::freecad_cmd(&hub.cfg.home);
    let places: Vec<PathBuf> = if found.is_empty() { vec![] } else { vec![found.into()] };
    let Some(cmd) = first_of(typed, &set, "BACKPLANE_FREECAD", crate::present::onboard::platform(&hub.cfg.os).freecad_names, places) else { return json!({"path": "", "runs": false}) };
    let path = cmd.to_string_lossy().into_owned();
    // headless, and the AppImage's console program: a GUI asked for --version shows a box on the person's screen
    let mut args: Vec<&str> = crate::files::kicad::stepglb::console_args(&path).to_vec(); args.push("--version");
    match run_headless(&cmd, &args, SLOW).await {
        Some((0, out, _)) => json!({"path": path, "version": version_of(&out), "runs": true}),
        Some((code, _, err)) => json!({"path": path, "runs": false, "why": why(code, &err)}),
        None => json!({"path": path, "runs": false, "why": "it did not start or did not answer"}),
    }
}

/// Where a CLI that has no status command keeps its sign-ins: Grok, Muse, OpenCode and Pi each write one JSON file under the person's folder
/// (measured Dec 2026: grok 1.0, muse 1.5, opencode 1.x, pi 1.9). None for a CLI with no such file (Oh My Pi keeps a database).
/// `env`: the hub's environment, for the folders a variable moves.
pub fn store_file(id: &str, home: &Path, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let or = |var: &str, under: &str| env(var).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(under));
    Some(match id {
        "grok" => home.join(".grok").join("auth.json"),
        "muse" => or("XDG_CONFIG_HOME", ".config").join("muse").join("auth.json"),
        "opencode" => or("XDG_DATA_HOME", ".local/share").join("opencode").join("auth.json"),
        "pi" => or("PI_CODING_AGENT_DIR", ".pi/agent").join("auth.json"),
        _ => return None,
    })
}
/// Whether a sign-in store's text holds a sign-in: a JSON object with an entry that is itself a filled object. Each CLI keys its entries by
/// provider or issuer; Muse nests them under `providers`. Only this yes or no leaves here: no name, no token.
pub fn store_signed(text: &str) -> bool {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let filled = |o: &Value| o.as_object().is_some_and(|m| m.values().any(|e| e.as_object().is_some_and(|e| !e.is_empty())));
    if v["providers"].is_object() { filled(&v["providers"]) } else { filled(&v) }
}
/// DeepSeek Harness' sign-in under its home: a key or an account in `.credentials.yaml` (each an indented entry under `refs` or `records`), or a key in `.env`.
fn dsh_says(dir: &Path) -> &'static str {
    let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap_or_default();
    let kept = read(".credentials.yaml").lines().any(|l| l.starts_with(' ') && l.contains(':') && !l.trim_start().starts_with('#'));
    let env = read(".env").lines().any(|l| l.trim().trim_start_matches("export ").strip_prefix("DEEPSEEK_API_KEY=").is_some_and(|v| !v.trim().is_empty()));
    if kept || env { "yes" } else { "unknown" }
}
/// The sign-in of a CLI with a store: "yes" when its store holds one, else "unknown" (never "no": a key in the environment signs these in
/// with no file). Stand-in agents (`BACKPLANE_AGENTS`) are never judged by the person's own folder.
fn store_says(cli: &crate::agents::proc::Cli, id: &str) -> &'static str {
    if cli.test_mode() { return "unknown" }
    let home = PathBuf::from(crate::plat::dirs::home_or_empty());
    if home.as_os_str().is_empty() { return "unknown" }
    if id == "dsh" { return dsh_says(&std::env::var_os("DSH_HOME").filter(|v| !v.is_empty()).map_or_else(|| home.join(".dsh"), PathBuf::from)) }
    let Some(file) = store_file(id, &home, &|k| std::env::var(k).ok()) else { return "unknown" };
    // a store is a few KB: a huge file is not one
    let small = std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= 1 << 20);
    if small && std::fs::read_to_string(&file).is_ok_and(|t| store_signed(&t)) { "yes" } else { "unknown" }
}

async fn agents(cli: &crate::agents::proc::Cli) -> Value {
    let child_path = cli.child_path();
    let cp = child_path.as_deref();
    let rows = futures_util::future::join_all(crate::present::onboard::AGENTS.iter().map(|a| async move {
        let Ok(found) = cli.resolve(a.id) else { return (a.id, json!({"path": ""})) };
        let (p, path) = (found.as_path(), found.to_string_lossy().into_owned());
        let v_fut = run_with_path(Kind::Agent, p, &["--version"], cp, TIMEOUT);
        let s_fut = async {
            match a.id {
                "claude" => run_with_path(Kind::Agent, p, &["auth", "status"], cp, TIMEOUT).await.map_or(("unknown", String::new()), |r| claude_signed(r.0, &r.1)),
                "codex" => (probe_codex_signed(p, cp, TIMEOUT).await, String::new()),
                "agy" => (probe_agy_signed(p, cp, TIMEOUT).await, String::new()),
                id => (store_says(cli, id), String::new()),
            }
        };
        let (v_res, (signed, who)) = tokio::join!(v_fut, s_fut);
        let runs = v_res.as_ref().is_some_and(|r| r.0 == 0);
        let version = v_res.filter(|r| r.0 == 0).map_or(String::new(), |r| version_of(&r.1));
        let support = super::agent_versions::verdict(super::agent_versions::agent(a.id), &version); // the same verdict the picker reads
        (a.id, json!({"path": path, "version": version, "runs": runs, "signed": signed, "who": who, "support": support}))
    })).await;
    let mut m = serde_json::Map::new();
    for (id, val) in rows { m.insert(id.into(), val); }
    Value::Object(m)
}

/// The connected named accounts by provider, each its label, from what the accounts watch publishes.
fn accounts(info: &Value) -> Value {
    let live: Value = info["accounts.live"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
    let mut out = json!({"claude": [], "codex": []});
    for p in live["profiles"].as_array().into_iter().flatten().filter(|p| p["state"] == "connected") {
        if let (Some(k), Some(l)) = (p["provider"].as_str(), p["label"].as_str()) { if let Some(a) = out[k].as_array_mut() { a.push(json!(l)); } }
    }
    out
}


/// The name of the account the Agents step's Connect makes: the person is never asked for one there (Settings › Accounts adds more).
pub const DEFAULT: &str = "Default";

/// The oldest git Backplane's snapshots work with (`rev-parse --path-format=absolute`, 2.31).
pub const GIT_MIN: (u32, u32) = (2, 31);
/// `git version 2.43.0` (`.windows.1` and the like after it) -> "2.43.0".
pub fn git_version(out: &str) -> String { out.split_whitespace().nth(2).map(|v| v.split(".windows").next().unwrap_or(v).to_string()).unwrap_or_default() }
pub fn git_new_enough(v: &str) -> bool { let mut n = v.split('.').map(|x| x.parse::<u32>().unwrap_or(0)); (n.next().unwrap_or(0), n.next().unwrap_or(0)) >= GIT_MIN }

/// The Install press for `tool` from elsewhere than setup (a thread's "Install Git" when a project has no git: agents/snapguard.rs).
pub async fn install_tool(hub: &Arc<Hub>, tool: &str) -> Result<String, String> { OnboardRpc::check(hub, &json!({})).await; OnboardRpc::install(hub, tool).await }

/// Turn a `GitProbe` (plus any previously known-good git version from this hub session or prior `onboard.checks`)
/// into `(git_ok, git_version, git_old, git_error)` for `onboard.checks`.
pub(crate) fn resolve_git_check(
    probe: &crate::files::git::GitProbe,
    prior_version: Option<&str>,
) -> (bool, String, bool, String) {
    match probe {
        crate::files::git::GitProbe::Ok { version } => {
            let git_old = !version.is_empty() && !git_new_enough(version);
            let git = !version.is_empty() && !git_old;
            (git, version.clone(), git_old, String::new())
        }
        crate::files::git::GitProbe::NotInstalled => (false, String::new(), false, String::new()),
        crate::files::git::GitProbe::TransientError { reason, .. } => {
            if let Some(prev) = prior_version.filter(|v| !v.is_empty()) {
                let git_old = !git_new_enough(prev);
                let git = !git_old;
                (git, prev.to_string(), git_old, String::new())
            } else {
                (false, String::new(), false, reason.clone())
            }
        }
    }
}

/// Package-manager lookup for `gitFix`: checks PATH and, on macOS (where Finder launches omit Homebrew from PATH), `brew_bins` (`/opt/homebrew/bin/brew`, `/usr/local/bin/brew`) just like `GIT_MAC_SH`.
fn has_pkg_tool_in(os: &str, winget: bool, path: Option<&std::ffi::OsStr>, brew_bins: &[&Path], tool: &str) -> bool {
    if tool == "winget" && winget { return true }
    if path.is_some_and(|p| std::env::split_paths(p).any(|d| d.join(tool).is_file())) { return true }
    matches!(os, "darwin" | "macos") && tool == "brew" && brew_bins.iter().any(|p| p.is_file())
}
fn has_pkg_tool(os: &str, winget: bool, path: Option<&std::ffi::OsStr>, tool: &str) -> bool {
    has_pkg_tool_in(os, winget, path, &[Path::new("/opt/homebrew/bin/brew"), Path::new("/usr/local/bin/brew")], tool)
}

fn build_checks(hub: &Arc<Hub>, info: &Value, a: &Value, k: &Value, f: &Value, winget: bool, node: bool, git_probe: &crate::files::git::GitProbe, prior_git_v: Option<&str>) -> Value {
    let (git, git_v, git_old, git_err) = resolve_git_check(git_probe, prior_git_v);
    let devices = crate::net::start::routes().map_or(0, |r| r.reg.list()["devices"].as_array().map_or(0, |d| d.iter().filter(|x| x["revoked"] != true && x["revoked"] != "true").count()));
    let exe = std::env::current_exe().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let on_path = on_path(crate::present::onboard::platform(&hub.cfg.os).launcher).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let path_env = std::env::var_os("PATH");
    json!({"exe": exe, "onPath": on_path, "agents": a, "accounts": accounts(info), "kicad": k, "freecad": f, "devices": devices, "tailscale": info["tailscale"], "winget": winget, "node": node, "git": git, "gitVersion": git_v, "gitOld": git_old, "gitError": git_err,
        "gitFix": if git || !git_err.is_empty() { String::new() } else { crate::present::onboard::git_fix(&hub.cfg.os, |p| has_pkg_tool(&hub.cfg.os, winget, path_env.as_deref(), p)) }})
}

async fn commit_checks(hub: &Arc<Hub>, checks: &Value) {
    // a setting, not info: its log line redraws every client, and the answer outlives a restart. Only a change is logged.
    let text = checks.to_string();
    if hub.setting("onboard.checks").await.as_deref() != Some(text.as_str()) {
        let _ = hub.commit(&json!({"$":"SettingSet","key":"onboard.checks","value":text,"at":now_ms() / 1000})).await;
    }
}

/// The checks to commit when FreeCAD answers late: the ones committed now (another check may have run meanwhile) with this FreeCAD answer,
/// or this check's own when there are none yet.
fn late_freecad(current: Option<&str>, own: Value, f: Value) -> Value {
    let mut v = current.and_then(|t| serde_json::from_str::<Value>(t).ok()).filter(Value::is_object).unwrap_or(own);
    v["freecad"] = f; v
}

fn save_freecad_command(hub: &Arc<Hub>, typed_f: &str, f: &Value) {
    // a path typed here goes where FreeCAD is looked for, then Settings, CAD reads the same machine
    if f["runs"] == true && !typed_f.is_empty() {
        let d = hub.cfg.home.join("freecad");
        let _ = std::fs::create_dir_all(&d);
        let _ = std::fs::write(d.join("command"), typed_f);
    }
}

/// Pure decision for whether setup may auto-start the Backplane KiCad download.
/// Never auto-starts when a KiCad already exists (`action != Auto`), when a custom `kicad.path` is configured,
/// or after the person explicitly cancelled a download (`onboard.kicad.auto == "cancelled"`).
pub(crate) fn should_auto_kicad(
    step: Option<&str>,
    kicad_path: &str,
    auto_setting: &str,
    pkg_ver: &str,
    partial_bytes: u64,
    action: crate::files::kicad::install::Action,
) -> bool {
    if !matches!(step, Some("setup" | "tools")) { return false }
    if action != crate::files::kicad::install::Action::Auto { return false }
    if !crate::files::kicad::ipc::clean_path_input(kicad_path).is_empty() { return false }
    if auto_setting == "cancelled" || auto_setting.starts_with("cancelled:") { return false }
    if auto_setting == pkg_ver && partial_bytes == 0 { return false }
    true
}

pub struct OnboardRpc;
impl OnboardRpc {
    async fn publish_hardware(hub: &Arc<Hub>) {
        let configured = hub.setting("tscircuit.path").await.unwrap_or_default();
        let home = hub.cfg.home.clone();
        if let Ok(hw) = tokio::task::spawn_blocking(move || super::hardware_snapshot(&home, &configured)).await {
            hub.set_info("onboard.hardware", &hw).await;
        }
    }
    async fn check(hub: &Arc<Hub>, p: &Value) {
        let g = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let info = hub.info_now();
        let cli = crate::agents::proc::Cli::from_env();
        let child_path = cli.child_path();
        let (typed_k, typed_f) = (g("kicad"), g("freecad"));
        let (fc_hub, fc_typed) = (hub.clone(), typed_f.clone());
        let mut fc_task = tokio::spawn(async move { freecad(&fc_hub, &fc_typed).await });
        let (a, k, (winget, node, git_probe), _, _) = tokio::join!(
            agents(&cli),
            kicad(hub, &typed_k),
            Self::have(&hub.cfg.os, child_path.as_deref()),
            crate::solidcraft::runtime::publish(hub),
            Self::publish_hardware(hub),
        );
        let prior_checks = hub.setting("onboard.checks").await
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let prior_git_v = crate::files::git::known_git_version()
            .filter(|v| !v.is_empty())
            .or_else(|| {
                prior_checks.as_ref()
                    .filter(|c| c["git"] == true)
                    .and_then(|c| c["gitVersion"].as_str())
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            });
        let fc_done = tokio::time::timeout(Duration::from_millis(80), &mut fc_task).await;
        let initial_f = match fc_done {
            Ok(Ok(f)) => Some(f),
            Ok(Err(_)) => Some(json!({"path": "", "runs": false})),
            Err(_) => None,
        };
        if let Some(f) = initial_f {
            save_freecad_command(hub, &typed_f, &f);
            let checks = build_checks(hub, &info, &a, &k, &f, winget, node, &git_probe, prior_git_v.as_deref());
            crate::files::kicad::ipc::publish_cad(hub).await;
            super::tools_install::repair_codex_soon(hub);
            super::models_probe::refresh_soon(hub); // setup's check and the picker's agents are found the same way, at the same moment
            Self::auto_kicad(hub).await;
            commit_checks(hub, &checks).await;
            return;
        }
        // FreeCAD's Python stack can take seconds; publish the fast checks at once, then update once FreeCAD answers.
        let prior_fc = prior_checks
            .and_then(|v| v.get("freecad").cloned())
            .filter(|fc| typed_f.is_empty() && fc["runs"] == true);
        let provisional_f = prior_fc.unwrap_or_else(|| json!({"path": "", "runs": false, "checking": true}));
        let checks = build_checks(hub, &info, &a, &k, &provisional_f, winget, node, &git_probe, prior_git_v.as_deref());
        crate::files::kicad::ipc::publish_cad(hub).await;
        super::tools_install::repair_codex_soon(hub);
        super::models_probe::refresh_soon(hub);
        Self::auto_kicad(hub).await;
        commit_checks(hub, &checks).await;
        if let Ok(f) = fc_task.await {
            if f["runs"] == true && !typed_f.is_empty() {
                save_freecad_command(hub, &typed_f, &f);
                crate::files::kicad::ipc::publish_cad(hub).await;
            }
            // only FreeCAD's answer is this check's to give: a newer check (a sign-in, the next step) may have committed fresher agents since
            let now = late_freecad(hub.setting("onboard.checks").await.as_deref(), checks, f);
            commit_checks(hub, &now).await;
        }
    }
    /// Whether winget (Windows only), Node and git answer: Windows' buttons, the Codex fallback and the Git for Windows row read them.
    async fn have(os: &str, child_path: Option<&std::ffi::OsStr>) -> (bool, bool, crate::files::git::GitProbe) {
        let w = async { os == "windows" && run(Kind::Local, Path::new("winget"), &["--version"], TIMEOUT).await.map_or(false, |r| r.0 == 0) };
        let n = async { run_with_path(Kind::Local, Path::new("node"), &["--version"], child_path, TIMEOUT).await.map_or(false, |r| r.0 == 0) };
        let g = crate::files::git::probe_git(TIMEOUT);
        tokio::join!(w, n, g)
    }
    /// `onboard.install {tool}`: the press on a tool's Install button.
    async fn install(hub: &Arc<Hub>, tool: &str) -> Result<String, String> {
        let checks: Value = hub.setting("onboard.checks").await.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        super::tools_install::start(hub, tool, checks["winget"] == true, checks["node"] == true, |h| Box::pin(async move { OnboardRpc::check(&h, &json!({})).await; crate::files::kicad::ipc::publish_cad(&h).await; h.bump_views(); })).await
    }
    /// Proactive startup check on a fresh home so agents, accounts, KiCad, SolidCraft, FreeCAD and Git
    /// are already detected before the user even reaches Step 2.
    #[cfg(not(test))]
    pub fn check_soon(hub: &Arc<Hub>) {
        let h = hub.clone();
        tokio::spawn(async move {
            if h.setting("onboard.done").await.as_deref() == Some("1") { return }
            if h.setting("onboard.checks").await.is_some_and(|v| !v.is_empty()) { return }
            Self::check(&h, &json!({})).await;
        });
    }
    /// On the Agents & tools step with no KiCad found and a package for this computer, the install starts by itself, once per version (a failure shows Try again
    /// and is not retried): the person reached the step, the step says what is downloaded, and the install checks the digest and stages as before.
    async fn auto_kicad(hub: &Arc<Hub>) {
        use crate::files::kicad::install::{decide, package};
        let step = hub.setting("onboard.step").await;
        let info = hub.info_now();
        let state: Value = serde_json::from_str(info["kicad.install"].as_str().unwrap_or("")).unwrap_or_default();
        let Some(p) = package() else { return };
        let action = decide(Some(p), info["kicad.status"].as_str().unwrap_or(""), info["kicad.version"].as_str().unwrap_or(""), state["state"].as_str().unwrap_or(""));
        let kpath = hub.setting("kicad.path").await.unwrap_or_default();
        let auto_set = hub.setting("onboard.kicad.auto").await.unwrap_or_default();
        let partial = crate::files::kicad::install::partial_bytes(&hub.cfg.home, p);
        if !should_auto_kicad(step.as_deref(), &kpath, &auto_set, p.version, partial, action) { return }
        let _ = hub.commit(&json!({"$":"SettingSet","key":"onboard.kicad.auto","value":p.version,"at":now_ms() / 1000})).await;
        if let Err(why) = crate::files::kicad::install::install(hub, true).await { eprintln!("setup: KiCad install not started: {why}"); }
    }
    async fn inner(hub: &Arc<Hub>, who: &Caller, m: &'static str, p: Value) -> Value {
        let Some(h) = hub.rpc_for(m) else { return json!({"ok": false, "error": "not available on this hub"}) };
        h.call(hub, who, &json!(0), m, &p).await.into_iter().next().unwrap_or(Value::Null)
    }
    /// `onboard.connect {provider}`: the Agents step's Connect, in one press. The CLI's own login, when there is one, is used as it is
    /// (the checks run again so the step turns done, and the answer says `connected`, so the window moves on); else the account "Default"
    /// (made, or the one an earlier press made) starts its sign-in at once, and the window opens its link as soon as the CLI gives it.
    /// The answer is the accounts snapshot (the window's `acct` answer) with `onboard: {provider, connected}`.
    async fn connect(hub: &Arc<Hub>, who: &Caller, provider: &str) -> Value {
        if !matches!(provider, "claude" | "codex") { return json!({"error": "Only Claude and Codex connect from here."}) }
        let cli = crate::agents::proc::Cli::from_env();
        let cp = cli.child_path();
        let signed = match cli.resolve(provider) {
            Ok(p) if provider == "claude" => run_with_path(Kind::Agent, &p, &["auth", "status"], cp.as_deref(), TIMEOUT).await.map_or("unknown", |r| claude_signed(r.0, &r.1).0) == "yes",
            Ok(p) => probe_codex_signed(&p, cp.as_deref(), TIMEOUT).await == "yes",
            Err(_) => return json!({"error": "Install it first."}),
        };
        if signed {
            Self::check(hub, &json!({})).await;
            let mut snap = Self::inner(hub, who, "accounts", json!({"op": "list"})).await["result"].take();
            snap["onboard"] = json!({"provider": provider, "connected": true});
            return snap
        }
        let list = Self::inner(hub, who, "accounts", json!({"op": "list"})).await;
        let mine = |v: &Value| v["result"]["profiles"].as_array().into_iter().flatten()
            .find(|p| p["provider"] == provider && p["label"] == DEFAULT && p["kind"].as_str().unwrap_or("").is_empty()).cloned();
        let pid = match mine(&list) {
            Some(p) => p["id"].as_str().unwrap_or("").to_string(),
            None => { let made = Self::inner(hub, who, "accounts", json!({"op": "add", "provider": provider, "label": DEFAULT})).await; made["result"]["made"].as_str().unwrap_or("").to_string() }
        };
        if pid.is_empty() { return json!({"error": "The account could not be made here."}) }
        // a sign-in already going (a second press) is kept: its link opens again
        let r = Self::inner(hub, who, "accounts", json!({"op": "login", "profile": pid, "mode": "browser"})).await;
        let mut snap = if r["result"].is_object() { r["result"].clone() } else { Self::inner(hub, who, "accounts", json!({"op": "list"})).await["result"].take() };
        if snap["error"] == super::accounts_io::SIGNING_IN { snap["error"] = json!("") }
        snap["onboard"] = json!({"provider": provider, "connected": false, "profile": pid});
        snap
    }
    /// The uberbot for a home with no bots, made where nobody was asked for a name (a home move with none yet): the neutral default, or the
    /// next one that is free. The person renames it in its Settings tab.
    async fn uber(hub: &Arc<Hub>, who: &Caller) {
        for name in crate::present::onboard_uber::default_names().take(3) { if Self::inner(hub, who, "bots.create", json!({"name": name, "uber": true})).await["ok"] == true { break } }
    }
    /// `onboard.view` for Web desktop clients (`p["web"] == true`): returns the same hub-driven `tour` as GPUI,
    /// plus `resume` when setup was skipped for now so Web can show a Finish setup banner.
    /// Phones (`web != true`) keep D9 behavior (`tour: null`).
    async fn web_view(hub: &Arc<Hub>, p: &Value) -> Value {
        use crate::present::onboard as ob;
        if p["web"] != true { return json!({"tour": Value::Null}) }
        let Some(pol) = crate::statehost::policies() else { return json!({"tour": Value::Null}) };
        let drafts = p.get("drafts").filter(|d| d.is_object()).cloned().unwrap_or_else(|| json!({}));
        let session = json!({"rid": 1, "drafts": drafts, "open": {}});
        let info = hub.info_now();
        let c = ob::Client { phone: false, os: hub.cfg.os.clone(), launcher: false };
        let (tour, resume, needs_check) = pol.with_state(|st| {
            let tour = if p["force"] == true {
                Some(ob::page(st, &session, &info, &c, &ob::home_dir()))
            } else {
                ob::view(st, &session, &info, &c, &ob::home_dir())
            };
            let resume = ob::resume(st, &session);
            let needs_check = tour.is_some() && st.settings.get("onboard.checks").map_or(true, |v| v.is_empty());
            (tour, resume, needs_check)
        }).unwrap_or((None, Value::Null, false));
        if needs_check {
            let h = hub.clone();
            tokio::spawn(async move { OnboardRpc::check(&h, &json!({})).await });
        }
        json!({"tour": tour, "resume": resume})
    }

    /// `onboard.act` for Web desktop clients (`p["web"] == true`) or phone import card (`ob-import`).
    async fn handle_act(hub: &Arc<Hub>, who: &Caller, p: &Value) -> Value {
        use crate::present::onboard as ob;
        let is_web = p["web"] == true;
        let (a, v) = (p["action"].as_str().unwrap_or(""), p["value"].as_str().unwrap_or(""));
        if !is_web && a != "ob-import" { return json!({"tour": Value::Null}) }
        let Some(pol) = crate::statehost::policies() else { return json!({"tour": Value::Null}) };
        let mut drafts = p.get("drafts").filter(|d| d.is_object()).cloned().unwrap_or_else(|| json!({}));
        let session = json!({"rid": 1, "drafts": drafts.clone(), "open": {}});
        let info = hub.info_now();
        let c = ob::Client { phone: !is_web, os: if is_web { hub.cfg.os.clone() } else { String::new() }, launcher: false };
        let Some(Some(o)) = pol.with_state(|st| ob::act(st, "", &session, &info, &c, &ob::home_dir(), a, v)) else {
            return if is_web { Self::web_view(hub, p).await } else { json!({"tour": Value::Null}) };
        };
        if let Some(patch_drafts) = o.patch.get("drafts").and_then(Value::as_object) {
            if let Some(dm) = drafts.as_object_mut() {
                for (k, val) in patch_drafts {
                    if val.is_null() { dm.remove(k); } else { dm.insert(k.clone(), val.clone()); }
                }
            }
        }
        let mut made_thread = String::new();
        let mut made_bot = String::new();
        for cmd in &o.cmds {
            if let Ok(r) = serde_json::from_str::<Value>(cmd["text"].as_str().unwrap_or("")) {
                if let Some(h) = r["m"].as_str().and_then(|m| hub.rpc_for(m)) {
                    let m = r["m"].as_str().unwrap_or("");
                    // in a task of its own: a project whose first thread starts with a prompt goes through three commands, too deep for the
                    // stack of the one that is already running this (and a page closed meanwhile does not cut it short)
                    let (hub2, who2, r2) = (hub.clone(), Caller { gen: who.gen.clone(), client: who.client }, r.clone());
                    let replies = tokio::spawn(async move { h.call(&hub2, &who2, &r2["id"], r2["m"].as_str().unwrap_or(""), &r2["p"]).await }).await
                        .unwrap_or_else(|e| vec![json!({"ok": false, "error": format!("The hub could not do it: {e}")})]);
                    if let Some(rep) = replies.into_iter().next() {
                        if m == "project.new" && rep["ok"] == false {
                            let err = rep["error"].as_str()
                                .or_else(|| rep["result"]["error"].as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Could not create project.");
                            if let Some(dm) = drafts.as_object_mut() {
                                dm.insert("@ob.project.err".into(), json!(err));
                            }
                        } else if matches!(m, "project.new" | "project.start" | "thread.create") {
                            if m == "project.new" {
                                if let Some(dm) = drafts.as_object_mut() { dm.remove("@ob.project.err"); }
                            }
                            if let Some(th) = rep["thread"].as_str().or_else(|| rep["result"]["thread"].as_str()).filter(|s| !s.is_empty()) {
                                made_thread = th.to_string();
                            }
                        } else if m == "bots.create" {
                            if let Some(bid) = rep["bot"].as_str().or_else(|| rep["id"].as_str()).or_else(|| rep["result"]["bot"].as_str()).filter(|s| !s.is_empty()) {
                                made_bot = bid.to_string();
                            }
                        }
                    }
                }
            }
        }
        if !is_web { return json!({"tour": Value::Null}) }
        if let Some(dm) = drafts.as_object_mut() { dm.remove("@ob.leaving"); } // every request above is answered: what is saved says whether setup is done
        let is_ended = ob::ended(a, &o.patch);
        let info_after = hub.info_now();
        let session_after = json!({"rid": 1, "drafts": drafts.clone(), "open": {}});
        let (tour, resume, land) = pol.with_state(|st| {
            let tour = ob::view(st, &session_after, &info_after, &c, &ob::home_dir());
            let resume = ob::resume(st, &session_after);
            let land = if is_ended {
                if matches!(a, "ob-skip-project" | "ob-uber-open") {
                    ob::land_uber(st).or_else(|| (!made_bot.is_empty()).then(|| made_bot.clone())).map(|id| json!({"kind": "bot", "id": id})).unwrap_or(Value::Null)
                } else if !made_thread.is_empty() {
                    json!({"kind": "thread", "id": made_thread})
                } else if let Some(tid) = ob::land(st) {
                    json!({"kind": "thread", "id": tid})
                } else if let Some(bid) = ob::land_uber(st).or_else(|| (!made_bot.is_empty()).then(|| made_bot.clone())) {
                    json!({"kind": "bot", "id": bid})
                } else {
                    Value::Null
                }
            } else {
                Value::Null
            };
            (tour, resume, land)
        }).unwrap_or((None, Value::Null, Value::Null));
        json!({"tour": tour, "resume": resume, "drafts": drafts, "ended": is_ended, "land": land})
    }
}
impl RpcHandler for OnboardRpc {
    fn methods(&self) -> &'static [&'static str] { &["onboard.check", "onboard.install", "onboard.connect", "onboard.uber", "onboard.view", "onboard.act"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let ok = json!({"t":"reply","id":id,"ok":true});
            match method {
                "onboard.check" => { let (h, q) = (hub.clone(), p.clone()); tokio::spawn(async move { OnboardRpc::check(&h, &q).await }); vec![ok] }
                "onboard.install" => match OnboardRpc::install(hub, p["tool"].as_str().unwrap_or("")).await { Ok(m) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"message":m}})], Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})] },
                "onboard.uber" => { OnboardRpc::uber(hub, who).await; vec![ok] }
                "onboard.connect" => { let r = OnboardRpc::connect(hub, who, p["provider"].as_str().unwrap_or("")).await; vec![json!({"t":"reply","id":id,"ok":r["error"].as_str().unwrap_or("").is_empty(),"result":r})] }
                "onboard.act" => { let r = OnboardRpc::handle_act(hub, who, p).await; vec![json!({"t":"reply","id":id,"ok":true,"result":r})] }
                _ => { let r = OnboardRpc::web_view(hub, p).await; vec![json!({"t":"reply","id":id,"ok":true,"result":r})] }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn codex_status_recognizes_chatgpt_api_key_and_signed_out() {
        assert_eq!(codex_signed(0, "Logged in using ChatGPT\n", ""), "yes");
        assert_eq!(codex_signed(0, "", "API key configured - sk-test***0000\nAuthentication is checked when you send a request.\n"), "yes");
        assert_eq!(codex_signed(0, "API key configured - sk-test***0000\n", ""), "yes");
        assert_eq!(codex_signed(0, "", "No API key configured\n"), "unknown");
        assert_eq!(codex_signed(1, "", "API key configured - invalid\n"), "no");
        assert_eq!(codex_signed(1, "", "Not logged in\n"), "no");
        assert_eq!(codex_signed(0, "Not logged in\n", ""), "no");
        assert_eq!(codex_signed(0, "Unrecognized status\n", ""), "unknown");
        assert_eq!(codex_account_signed(&json!({"account":{"type":"chatgpt","email":"person@example.com"},"requiresOpenaiAuth":true})), Some("yes"));
        assert_eq!(codex_account_signed(&json!({"account":{"type":"apiKey"},"requiresOpenaiAuth":true})), Some("yes"));
        assert_eq!(codex_account_signed(&json!({"account":null,"requiresOpenaiAuth":false})), Some("yes"));
        assert_eq!(codex_account_signed(&json!({"account":null,"requiresOpenaiAuth":true})), Some("no"));
        assert_eq!(codex_account_signed(&json!({"account":null})), Some("no"));
        assert_eq!(codex_account_signed(&json!({})), None);
        assert_eq!(codex_account_signed(&Value::Null), None);
    }
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn codex_is_ready_with_chatgpt_api_key_or_custom_provider() {
        let d = crate::plat::tmp::dir("onboard-codex-signed"); let codex = d.join("codex");
        let chatgpt = "echo 'Logged in using ChatGPT'";
        let key = "echo 'API key configured - sk-test***0000' >&2";
        let weird = "echo 'Using custom credentials' >&2";
        let out = "echo 'Not logged in' >&2; exit 1";
        let args_log = d.join("args.log");
        for (status, account, want) in [
            // ChatGPT and API-key `login status` succeed immediately without needing app-server
            (chatgpt, "", "yes"),
            (key, "", "yes"),
            (key, r#"{"account":{"type":"apiKey"},"requiresOpenaiAuth":true}"#, "yes"),
            // Unrecognized exit-0 status falls back to account/read
            (weird, r#"{"account":{"type":"apiKey"},"requiresOpenaiAuth":true}"#, "yes"),
            (weird, r#"{}"#, "unknown"),
            (weird, "", "unknown"),
            // Custom provider requiring no OpenAI auth overrides `Not logged in`
            (out, r#"{"account":null,"requiresOpenaiAuth":false}"#, "yes"),
            // Truly signed out, or app-server unavailable / malformed, stays `no`
            (out, r#"{"account":null,"requiresOpenaiAuth":true}"#, "no"),
            (out, r#"{"account":null}"#, "no"),
            (out, r#"{}"#, "no"),
            (out, "", "no"),
        ] {
            let serve = if account.is_empty() { "exit 1".to_string() } else { format!("printf '%s\\n' \"$*\" >> '{}'; read -r l; echo '{{\"id\":1,\"result\":{{}}}}'; read -r l; read -r l; echo '{{\"id\":2,\"result\":{account}}}'; read -r l", args_log.display()) };
            crate::plat::tmp::exe(&codex, format!("#!/bin/sh\nif [ \"$1 $2\" = 'login status' ]; then {status}; exit 0; fi\n{serve}\n"));
            assert_eq!(probe_codex_signed(&codex, None, TIMEOUT).await, want, "{status} {account}");
        }
        let logged_args = std::fs::read_to_string(&args_log).unwrap_or_default();
        assert!(!logged_args.is_empty(), "app-server fallback should have been exercised");
        assert!(!logged_args.contains("cli_auth_credentials_store"), "default-login probe must not override credential store: {logged_args}");
        // Hung app-server is bounded by `limit` and falls back to `login status`'s result
        crate::plat::tmp::exe(&codex, "#!/bin/sh\nif [ \"$1 $2\" = 'login status' ]; then echo 'Not logged in' >&2; exit 1; fi\nexec sleep 30\n");
        let t0 = std::time::Instant::now();
        assert_eq!(probe_codex_signed(&codex, None, Duration::from_millis(1500)).await, "no");
        assert!(t0.elapsed() < Duration::from_secs(6), "hung app-server exceeded budget: {:?}", t0.elapsed());
        // Hung `login status` consumes the shared budget and skips app-server
        let marker = d.join("app-server-called");
        crate::plat::tmp::exe(&codex, format!("#!/bin/sh\nif [ \"$1 $2\" = 'login status' ]; then exec sleep 30; fi\necho called > '{}'\n", marker.display()));
        let t1 = std::time::Instant::now();
        assert_eq!(probe_codex_signed(&codex, None, Duration::from_millis(1500)).await, "unknown");
        assert!(t1.elapsed() < Duration::from_secs(6), "hung login status exceeded budget: {:?}", t1.elapsed());
        assert!(!marker.exists(), "app-server should not be spawned after login status exhausts budget");
    }
    /// A CLI with no status command is signed in when its own store holds a sign-in; an empty or broken store, or none, says nothing.
    #[test] fn a_sign_in_store_says_yes_only_when_it_holds_a_sign_in() {
        // the four shapes on disk (Dec 2026): keyed by issuer (grok), nested under providers (muse), keyed by provider (opencode, pi)
        assert!(store_signed(r#"{"https://auth.example.com::0000":{"key":"k","auth_mode":"oauth","email":"person@example.com"}}"#));
        assert!(store_signed(r#"{"schema_version":1,"providers":{"meta":{"access":"a"}}}"#));
        assert!(store_signed(r#"{"openai":{"type":"oauth","access":"a","refresh":"r","expires":1},"xai":{"type":"api","key":"k"}}"#));
        assert!(store_signed(r#"{"inference-net":{"type":"api_key","key":"k"}}"#));
        for none in ["", "{}", "[]", "null", "not json", r#"{"schema_version":1,"providers":{}}"#, r#"{"schema_version":1}"#, r#"{"openai":{}}"#, r#"{"version":"2"}"#] { assert!(!store_signed(none), "{none:?}"); }
        // where each store is, and the variables that move it
        let home = Path::new("/home/user");
        let none = |_: &str| None;
        assert_eq!(store_file("grok", home, &none), Some("/home/user/.grok/auth.json".into()));
        assert_eq!(store_file("muse", home, &none), Some("/home/user/.config/muse/auth.json".into()));
        assert_eq!(store_file("opencode", home, &none), Some("/home/user/.local/share/opencode/auth.json".into()));
        assert_eq!(store_file("pi", home, &none), Some("/home/user/.pi/agent/auth.json".into()));
        let moved = |k: &str| match k { "XDG_CONFIG_HOME" => Some("/c".to_string()), "XDG_DATA_HOME" => Some("/d".to_string()), "PI_CODING_AGENT_DIR" => Some("/p".to_string()), _ => None };
        assert_eq!((store_file("muse", home, &moved), store_file("opencode", home, &moved), store_file("pi", home, &moved)), (Some("/c/muse/auth.json".into()), Some("/d/opencode/auth.json".into()), Some("/p/auth.json".into())));
        let blank = |_: &str| Some(String::new());
        assert_eq!(store_file("opencode", home, &blank), Some("/home/user/.local/share/opencode/auth.json".into()), "an empty variable is no folder");
        for id in ["claude", "codex", "agy", "omp", ""] { assert_eq!(store_file(id, home, &none), None, "{id}: asked, or no store") }
        // stand-in agents are never judged by the person's own folder
        let d = crate::plat::tmp::dir("onboard-store");
        for id in ["grok", "muse", "opencode", "pi"] { assert_eq!(store_says(&crate::agents::proc::Cli::standin(&d), id), "unknown"); }
    }
    /// A stand-in kicad-cli that, like KiCad, writes at every start: its settings (an atomic save: a `.kicad-save-<pid>-0` temp, then the
    /// rename), its cache and its documents folder, each to its KICAD_*_HOME when set, else into `person` (the person's home); it logs
    /// the folders it was given. With `hang`, it hangs mid-save as a stuck probe does (#1160): the temp written, SIGTERM ignored.
    #[cfg(unix)] fn writing_kicad(dir: &Path, person: &Path, hang: bool) -> (PathBuf, PathBuf) {
        let (cli, log) = (dir.join("kicad-cli"), dir.join("given.log"));
        let p = person.display();
        crate::plat::tmp::exe(&cli, format!(r#"#!/bin/sh
echo "$$ ${{KICAD_CONFIG_HOME:-}} ${{KICAD_CACHE_HOME:-}} ${{KICAD_DOCUMENTS_HOME:-}}" >> '{log}'
C="${{KICAD_CONFIG_HOME:-{p}/.config/kicad}}/10.99"; mkdir -p "$C" "${{KICAD_CACHE_HOME:-{p}/.cache/kicad}}/10.99" "${{KICAD_DOCUMENTS_HOME:-{p}/.local/share/kicad}}/10.99"
echo '{{"rewritten": true}}' > "$C/kicad_common.json.kicad-save-$$-0"
{hang}
mv "$C/kicad_common.json.kicad-save-$$-0" "$C/kicad_common.json"
echo 10.99.0
"#, log = log.display(), hang = if hang { "trap '' TERM; exec sleep 60" } else { "" }));
        (cli, log)
    }
    /// Every file under `d` with its bytes (the person's home as a probe found it).
    #[cfg(unix)]
    fn tree(d: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut v = vec![];
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() { let p = e.path(); if p.is_dir() { v.push((p.clone(), vec![])); v.extend(tree(&p)) } else { v.push((p.clone(), std::fs::read(&p).unwrap_or_default())) } }
        v.sort(); v
    }
    #[cfg(unix)] fn person_home(t: &Path) -> PathBuf {
        let h = t.join("person"); std::fs::create_dir_all(h.join(".config/kicad/10.99")).unwrap();
        std::fs::write(h.join(".config/kicad/10.99/kicad_common.json"), "{\"mine\": 1}").unwrap(); h
    }
    /// #1204: Setup's and Settings' KiCad check (`kicad-cli --version`) leaves the person's KiCad folders exactly as they were: its
    /// settings, cache and documents go to a throwaway folder of its own, gone once it has answered.
    #[cfg(unix)] #[tokio::test] async fn the_kicad_check_leaves_the_persons_kicad_folders_untouched() {
        let t = crate::plat::tmp::dir("onboard-kprobe");
        let home = person_home(t.path()); let before = tree(&home);
        let (cli, log) = writing_kicad(t.path(), &home, false);
        let v = kicad_version(&cli, TIMEOUT).await;
        assert_eq!((v["runs"].clone(), v["version"].clone()), (json!(true), json!("10.99.0")), "{v}");
        assert_eq!(tree(&home), before, "the person's home is byte-identical, and nothing new in it");
        let given = std::fs::read_to_string(&log).unwrap(); let f: Vec<&str> = given.split_whitespace().collect();
        assert_eq!(f.len(), 4, "{given:?}");
        let probe = PathBuf::from(f[1]); assert!(probe.to_string_lossy().contains("bp-kicad-probe-"), "{given:?}");
        assert!(f[2].starts_with(f[1]) && f[3].starts_with(f[1]), "cache and documents in the probe's folder: {given:?}");
        assert!(!probe.exists(), "the probe's folder is removed after: {}", probe.display());
    }
    /// A check that hangs mid-save (#1160 on macOS) is killed at its limit: the answer says so in bounded time, the process is gone, and
    /// its half-saved settings (the `.kicad-save-<pid>-0` temp #1204 found in the person's 10.99) went with the throwaway folder.
    #[cfg(unix)] #[tokio::test] async fn a_hung_kicad_check_is_killed_at_its_limit_and_leaves_nothing() {
        let t = crate::plat::tmp::dir("onboard-kprobe-hang");
        let home = person_home(t.path()); let before = tree(&home);
        let (cli, log) = writing_kicad(t.path(), &home, true);
        let start = std::time::Instant::now();
        let v = kicad_version(&cli, Duration::from_secs(2)).await;
        assert!(start.elapsed() < Duration::from_secs(8), "bounded: {:?}", start.elapsed());
        assert_eq!((v["runs"].clone(), v["why"].clone()), (json!(false), json!("it did not answer within 2 s")), "{v}");
        let given = std::fs::read_to_string(&log).unwrap(); let f: Vec<&str> = given.split_whitespace().collect();
        let pid = f[0];
        // (reaped by the runtime: it has to run between the looks)
        let mut gone = false;
        for _ in 0..60 { if !std::process::Command::new("kill").args(["-0", pid]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success()) { gone = true; break } tokio::time::sleep(Duration::from_millis(50)).await }
        assert!(gone, "the hung probe (pid {pid}) is killed");
        assert_eq!(tree(&home), before, "no half-saved settings in the person's home");
        assert!(!Path::new(f[1]).exists(), "the probe's folder, with its temp, is removed");
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn npm_shim_agent_probe_runs_without_git_bash() {
        let d = crate::plat::tmp::dir("onboard-npm-shim");
        let pkg = d.join("node_modules").join("fake-claude");
        std::fs::create_dir_all(&pkg).unwrap();
        // Direct .exe npm shim (no node required): extensionless #!/bin/sh beside .cmd unwraps directly to the target .exe.
        let dummy_exe = pkg.join("fake.exe");
        std::fs::write(&dummy_exe, b"MZ").unwrap();
        let extless_exe = d.join("fake-exe-cli");
        std::fs::write(&extless_exe, "#!/bin/sh\nexit 99\n").unwrap();
        std::fs::write(
            d.join("fake-exe-cli.cmd"),
            "@echo off\r\n\"%dp0%\\node_modules\\fake-claude\\fake.exe\" %*\r\n",
        )
        .unwrap();
        let (unwrapped, pre) = crate::settings::accounts_io::unshim_cmd_with(&extless_exe, None);
        assert_eq!(unwrapped, dummy_exe);
        assert!(pre.is_empty());

        let Some(node) = crate::agents::proc::find_in(crate::agents::proc::search_dirs(), "node", true) else {
            return;
        };
        std::fs::write(
            pkg.join("cli.js"),
            "const a = process.argv.slice(2).join(' '); if (a === '--version') console.log('2.1.300 (Claude Code)'); else if (a === 'auth status') console.log(JSON.stringify({loggedIn:true,email:'win@example.com'}));\n",
        )
        .unwrap();
        // npm writes an extensionless #!/bin/sh shim beside the .cmd shim; onboarding probes must unwrap via .cmd -> node.exe without invoking sh.exe.
        let extless = d.join("claude");
        std::fs::write(&extless, "#!/bin/sh\nexit 99\n").unwrap();
        std::fs::write(
            d.join("claude.cmd"),
            "@echo off\r\n\"%_prog%\" \"%dp0%\\node_modules\\fake-claude\\cli.js\" %*\r\n",
        )
        .unwrap();
        let node_dir = node.parent().unwrap();
        let (code, out, err) = run_with_path(Kind::Agent, &extless, &["--version"], Some(node_dir.as_os_str()), TIMEOUT)
            .await
            .expect("unshimmed --version should run");
        assert_eq!(code, 0, "stderr={err}");
        assert_eq!(version_of(&out), "2.1.300");
        let (code2, out2, err2) = run_with_path(Kind::Agent, &extless, &["auth", "status"], Some(node_dir.as_os_str()), TIMEOUT)
            .await
            .expect("unshimmed auth status should run");
        assert_eq!(code2, 0, "stderr={err2}");
        assert_eq!(claude_signed(code2, &out2), ("yes", "win@example.com".to_string()));
    }
    #[test] fn has_pkg_tool_finds_winget_path_and_homebrew_on_macos() {
        let t = crate::plat::tmp::dir("onboard-pkg-tool");
        std::fs::write(t.join("apt-get"), "").unwrap();
        let brew = t.join("brew");
        let missing = t.join("missing-brew");
        let p = std::ffi::OsString::from(t.as_os_str());
        assert!(has_pkg_tool_in("windows", true, None, &[], "winget"));
        assert!(!has_pkg_tool_in("windows", false, None, &[], "winget"));
        assert!(has_pkg_tool_in("linux", false, Some(&p), &[], "apt-get"));
        assert!(!has_pkg_tool_in("linux", false, Some(&p), &[brew.as_path()], "brew"));
        assert!(!has_pkg_tool_in("darwin", false, None, &[missing.as_path()], "brew"));
        std::fs::write(&brew, "").unwrap();
        assert!(has_pkg_tool_in("darwin", false, None, &[missing.as_path(), brew.as_path()], "brew"));
        assert!(!has_pkg_tool_in("linux", false, None, &[brew.as_path()], "brew"));
    }
    #[test] fn auto_kicad_respects_cancel_existing_path_and_stock_status() {
        use crate::files::kicad::install::{decide, Action, WINDOWS};
        let v = WINDOWS.version;
        assert!(should_auto_kicad(Some("setup"), "", "", v, 0, Action::Auto));
        // Stock KiCad 10.0.9 -> Offer, never Auto
        assert!(!should_auto_kicad(Some("setup"), "", "", v, 0, decide(Some(&WINDOWS), "stock", "10.0.9", "")));
        // User cancelled download: never auto-restarts, even if partial bytes remain
        assert!(!should_auto_kicad(Some("setup"), "", "cancelled", v, 50_000_000, Action::Auto));
        assert!(!should_auto_kicad(Some("setup"), "", "", v, 50_000_000, decide(Some(&WINDOWS), "missing", "", "cancelled")));
        // User configured an existing KiCad path: never auto-downloads
        assert!(!should_auto_kicad(Some("setup"), r"C:\Program Files\KiCad\10.0", "", v, 0, Action::Auto));
        // Uninterrupted hub restart with partial bytes can still resume if not cancelled
        assert!(should_auto_kicad(Some("setup"), "", v, v, 50_000_000, Action::Auto));
        assert!(!should_auto_kicad(Some("setup"), "", v, v, 0, Action::Auto));
    }
    #[test] fn resolve_kicad_cli_accepts_windows_install_folder_and_quotes() {
        let t = crate::plat::tmp::dir("onboard-kicad-dir");
        let dir = t.join("KiCad/10.0");
        let cli = dir.join("bin/kicad-cli.exe");
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, b"MZ").unwrap();
        assert_eq!(resolve_kicad_cli(&dir.to_string_lossy()), Some(cli.clone()));
        assert_eq!(resolve_kicad_cli(&format!("\"{}\"", dir.display())), Some(cli));
        assert_eq!(resolve_kicad_cli(""), None);
    }
}
